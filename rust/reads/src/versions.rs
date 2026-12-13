//! pytts/versions.py: transcript history. Single edits and batches (an AI fix, a revert) live in
//! the edits table; whole-transcript versions are snapshots (zlib-compressed JSON). Any version can
//! be restored and any batch reverted; both are changes themselves, so they can be undone too.

use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::sync::Arc;

use fusion_catalogue::Store;
use fusion_config::{PyError, Result};
use pycompat::{Dict, Py};
use sha1::{Digest, Sha1};

use crate::db::{self, at, i, set};
use crate::py::{dict, int, s};

pub const FIELDS: [&str; 6] = ["idx", "t0", "t1", "speaker", "text", "translation"];

fn lines(st: &Store, media_id: i64) -> Result<Vec<Dict>> {
    db::all(
        st,
        "SELECT idx, t0, t1, speaker, text, translation FROM segments WHERE media_id = ? ORDER BY idx",
        &[int(media_id)],
    )
}

/// `_pack(rows)`: (zlib data, sha1 of the JSON).
pub fn pack(rows: &[Dict]) -> (Vec<u8>, String) {
    let list = Py::List(
        rows.iter()
            .map(|r| Py::List(FIELDS.iter().map(|k| at(r, k).clone()).collect()))
            .collect(),
    );
    let raw = db::dumps_u(&list).into_bytes();
    let mut enc = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::new(6));
    // INFALLIBLE: writing to a Vec doesn't fail
    let _ = enc.write_all(&raw);
    let data = enc.finish().unwrap_or_default();
    let digest = Sha1::digest(&raw);
    (data, digest.iter().map(|b| format!("{b:02x}")).collect())
}

/// `_unpack(blob)`: the rows of a snapshot.
pub fn unpack(blob: &Py) -> Result<Vec<Py>> {
    let bytes = match blob {
        Py::Bytes(b) => b.clone(),
        Py::Str(t) => t.clone().into_bytes(),
        other => {
            return Err(PyError::new(
                "TypeError",
                format!(
                    "a bytes-like object is required, not '{}'",
                    other.type_name()
                ),
            ));
        }
    };
    let mut raw = Vec::new();
    flate2::read::ZlibDecoder::new(&bytes[..])
        .read_to_end(&mut raw)
        .map_err(|e| {
            PyError::new(
                "zlib.error",
                format!("Error -3 while decompressing data: {e}"),
            )
        })?;
    let text = String::from_utf8_lossy(&raw).into_owned();
    let v =
        pycompat::json_loads(&text).map_err(|e| PyError::new("json.decoder.JSONDecodeError", e))?;
    let Py::List(rows) = v else {
        return Err(PyError::new("TypeError", "a snapshot is a list of rows"));
    };
    Ok(rows
        .into_iter()
        .map(|row| {
            let vals = match row {
                Py::List(v) | Py::Tuple(v) => v,
                _ => Vec::new(),
            };
            let mut d = Dict::new();
            for (k, v) in FIELDS.iter().zip(vals) {
                d.insert(s(*k), v);
            }
            Py::Dict(d)
        })
        .collect())
}

/// Keep the transcript as it is now (or `rows`); nothing new is kept if it's the same as the latest.
pub fn snapshot(
    st: &Store,
    media_id: i64,
    label: &str,
    source: &str,
    rows: Option<Vec<Dict>>,
    at_: Option<f64>,
) -> Result<Option<i64>> {
    let rows = match rows {
        Some(r) => r,
        None => lines(st, media_id)?,
    };
    if rows.is_empty() {
        return Ok(None);
    }
    let (data, digest) = pack(&rows);
    let last = db::one(
        st,
        "SELECT id, digest FROM versions WHERE media_id = ? ORDER BY at DESC, id DESC LIMIT 1",
        &[int(media_id)],
    )?;
    if let Some(l) = &last
        && *at(l, "digest") == s(digest.clone())
    {
        return Ok(i(at(l, "id")));
    }
    let n_lines = rows.iter().filter(|r| at(r, "text").truthy()).count() as i64;
    let chars: i64 = rows
        .iter()
        .map(|r| {
            let t = at(r, "text");
            if t.truthy() {
                t.to_str().chars().count() as i64
            } else {
                0
            }
        })
        .sum();
    let when = at_
        .filter(|&t| t != 0.0)
        .unwrap_or_else(fusion_catalogue::clock::time);
    let done = db::exec(
        st,
        "INSERT INTO versions(media_id, at, label, source, lines, chars, digest, data) VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
        &[
            int(media_id),
            Py::Float(when),
            s(label),
            s(source),
            int(n_lines),
            int(chars),
            s(digest),
            Py::Bytes(data),
        ],
    )?;
    db::commit(st)?;
    Ok(Some(done.lastrowid))
}

/// The first time a transcript changes: keep it as transcribed (rebuilt from older edits if there
/// are any).
pub fn ensure_original(st: &Store, media_id: i64) -> Result<()> {
    if db::one(
        st,
        "SELECT 1 FROM versions WHERE media_id = ? LIMIT 1",
        &[int(media_id)],
    )?
    .is_some()
    {
        return Ok(());
    }
    let mut rows = lines(st, media_id)?;
    if rows.is_empty() {
        return Ok(());
    }
    let mut first: HashMap<(String, String), Py> = HashMap::new();
    for e in db::all(
        st,
        "SELECT idx, field, old FROM edits WHERE media_id = ? ORDER BY id",
        &[int(media_id)],
    )? {
        first
            .entry((at(&e, "idx").repr(), at(&e, "field").to_str()))
            .or_insert_with(|| at(&e, "old").clone());
    }
    for r in &mut rows {
        for field in ["text", "speaker"] {
            if let Some(v) = first.get(&(at(r, "idx").repr(), field.to_string())) {
                set(r, field, v.clone());
            }
        }
    }
    let res = db::one(
        st,
        "SELECT updated FROM results WHERE media_id = ?",
        &[int(media_id)],
    )?;
    let when = res.and_then(|r| crate::py::number(at(&r, "updated")));
    snapshot(
        st,
        media_id,
        "As transcribed",
        "transcribed",
        Some(rows),
        when,
    )?;
    Ok(())
}

/// Versions (snapshots) and changes (batches of edits), newest first.
pub fn history(st: &Store, media_id: i64) -> Result<Py> {
    let versions = db::all(
        st,
        "SELECT id, at, label, source, lines, chars FROM versions WHERE media_id = ? ORDER BY at DESC, id DESC",
        &[int(media_id)],
    )?;
    let mut batches = db::all(
        st,
        "SELECT COALESCE(batch, 'e' || id) AS batch, MIN(at) AS at, MAX(source) AS source, COUNT(*) AS edits, COUNT(DISTINCT idx) AS lines, MAX(undone) AS undone, GROUP_CONCAT(DISTINCT field) AS fields FROM edits WHERE media_id = ? GROUP BY COALESCE(batch, 'e' || id) ORDER BY MIN(at) DESC, MAX(id) DESC",
        &[int(media_id)],
    )?;
    for b in &mut batches {
        let sample = db::all(
            st,
            "SELECT idx, field, old, new FROM edits WHERE media_id = ? AND COALESCE(batch, 'e' || id) = ? ORDER BY idx LIMIT 3",
            &[int(media_id), at(b, "batch").clone()],
        )?;
        set(
            b,
            "sample",
            Py::List(sample.into_iter().map(Py::Dict).collect()),
        );
    }
    Ok(dict([
        (
            "versions",
            Py::List(versions.into_iter().map(Py::Dict).collect()),
        ),
        (
            "changes",
            Py::List(batches.into_iter().map(Py::Dict).collect()),
        ),
    ]))
}

pub fn version(st: &Store, version_id: i64) -> Result<Dict> {
    let Some(mut row) = db::one(
        st,
        "SELECT * FROM versions WHERE id = ?",
        &[int(version_id)],
    )?
    else {
        return Err(db::lookup_error(format!("no version #{version_id}")));
    };
    let data = row.remove_str("data").unwrap_or(Py::None);
    set(&mut row, "segments", Py::List(unpack(&data)?));
    Ok(row)
}

fn text_of(v: &Py) -> String {
    if v.truthy() {
        v.to_str()
    } else {
        String::new()
    }
}

/// Lines that differ between a version and the transcript now.
pub fn compare(st: &Store, media_id: i64, version_id: i64) -> Result<Vec<Py>> {
    let v = version(st, version_id)?;
    if i(at(&v, "media_id")) != Some(media_id) {
        return Err(db::lookup_error(
            "that version belongs to another recording",
        ));
    }
    let now: HashMap<i64, Dict> = lines(st, media_id)?
        .into_iter()
        .map(|r| (i(at(&r, "idx")).unwrap_or(0), r))
        .collect();
    let segs = match at(&v, "segments") {
        Py::List(l) => l.clone(),
        _ => Vec::new(),
    };
    let mut out: Vec<(i64, Py)> = Vec::new();
    for r in &segs {
        let idx = i(crate::py::get_or_none(r, "idx")).unwrap_or(0);
        let cur = now.get(&idx);
        let rt = crate::py::get_or_none(r, "text");
        let rs = crate::py::get_or_none(r, "speaker");
        let differs = cur.is_none_or(|c| {
            text_of(at(c, "text")) != text_of(rt) || text_of(at(c, "speaker")) != text_of(rs)
        });
        if differs {
            out.push((
                idx,
                dict([
                    ("idx", crate::py::get_or_none(r, "idx").clone()),
                    ("t0", crate::py::get_or_none(r, "t0").clone()),
                    ("then", rt.clone()),
                    ("now", cur.map_or(Py::None, |c| at(c, "text").clone())),
                    ("speaker_then", rs.clone()),
                    (
                        "speaker_now",
                        cur.map_or(Py::None, |c| at(c, "speaker").clone()),
                    ),
                ]),
            ));
        }
    }
    let then: HashSet<i64> = segs
        .iter()
        .filter_map(|r| i(crate::py::get_or_none(r, "idx")))
        .collect();
    let mut keys: Vec<&i64> = now.keys().collect();
    keys.sort_unstable();
    for idx in keys {
        if !then.contains(idx) {
            let cur = &now[idx];
            out.push((
                *idx,
                dict([
                    ("idx", int(*idx)),
                    ("t0", at(cur, "t0").clone()),
                    ("then", Py::None),
                    ("now", at(cur, "text").clone()),
                ]),
            ));
        }
    }
    out.sort_by_key(|(k, _)| *k);
    Ok(out.into_iter().map(|(_, v)| v).collect())
}

/// Change several lines as one batch (kept as a version first, so it can be undone or reverted).
pub fn apply_changes(
    st: &Arc<Store>,
    media_id: i64,
    changes: &[Dict],
    source: &str,
    label: &str,
) -> Result<Py> {
    ensure_original(st, media_id)?;
    if !label.is_empty() {
        snapshot(st, media_id, &format!("Before {label}"), "auto", None, None)?;
    }
    let batch = crate::catalog::new_batch();
    let mut changed = 0;
    for ch in changes {
        let text = at(ch, "text");
        if !matches!(text, Py::None) && pycompat::split_words(&text.to_str()).is_empty() {
            continue;
        }
        let idx = crate::py::py_int(at(ch, "idx")).map_err(|e| PyError::new("ValueError", e))?;
        let res = crate::catalog::edit_segment(
            st,
            media_id,
            idx,
            if matches!(text, Py::None) {
                None
            } else {
                Some(text.to_str())
            },
            match at(ch, "speaker") {
                Py::None => None,
                v => Some(v.to_str()),
            },
            Some(&batch),
            source,
            false,
        )?;
        if crate::py::get(&res, "changed").is_some_and(Py::truthy) {
            changed += 1;
        }
    }
    if changed > 0 {
        let now = fusion_catalogue::clock::time();
        crate::catalog::touch(st, media_id, Some(now))?;
        db::commit(st)?;
        crate::catalog::write_sidecars(st, media_id)?;
    }
    Ok(dict([("batch", s(batch)), ("changed", int(changed))]))
}

/// Put back what a batch changed, as a new change (so the revert itself can be undone).
pub fn revert_batch(st: &Arc<Store>, media_id: i64, batch: &str) -> Result<Py> {
    let edits = db::all(
        st,
        "SELECT idx, field, old FROM edits WHERE media_id = ? AND COALESCE(batch, 'e' || id) = ? ORDER BY id DESC",
        &[int(media_id), s(batch)],
    )?;
    if edits.is_empty() {
        return Err(db::lookup_error("no such change"));
    }
    // oldest value per line and field
    let mut first_old: Vec<((Py, String), Py)> = Vec::new();
    for e in &edits {
        let key = (at(e, "idx").clone(), at(e, "field").to_str());
        match first_old.iter_mut().find(|(k, _)| *k == key) {
            Some(slot) => slot.1 = at(e, "old").clone(),
            None => first_old.push((key, at(e, "old").clone())),
        }
    }
    let mut changes: Vec<(Py, Dict)> = Vec::new();
    for ((idx, field), old) in first_old {
        let value = if field != "text" || old.truthy() {
            old
        } else {
            Py::None
        };
        match changes.iter_mut().find(|(k, _)| *k == idx) {
            Some((_, d)) => set(d, &field, value),
            None => {
                let mut d = Dict::new();
                set(&mut d, "idx", idx.clone());
                set(&mut d, &field, value);
                changes.push((idx, d));
            }
        }
    }
    let list: Vec<Dict> = changes.into_iter().map(|(_, d)| d).collect();
    apply_changes(st, media_id, &list, "revert", "reverting a change")
}

/// Make the transcript what it was in a version (kept first as it is now).
pub fn restore(st: &Arc<Store>, media_id: i64, version_id: i64) -> Result<Py> {
    let v = version(st, version_id)?;
    if i(at(&v, "media_id")) != Some(media_id) {
        return Err(db::lookup_error(
            "that version belongs to another recording",
        ));
    }
    let now = lines(st, media_id)?;
    let segs: Vec<Py> = match at(&v, "segments") {
        Py::List(l) => l.clone(),
        _ => Vec::new(),
    };
    let same_lines = now.iter().map(|r| at(r, "idx").clone()).collect::<Vec<_>>()
        == segs
            .iter()
            .map(|r| crate::py::get_or_none(r, "idx").clone())
            .collect::<Vec<_>>();
    ensure_original(st, media_id)?;
    snapshot(
        st,
        media_id,
        &format!("Before restoring “{}”", at(&v, "label").to_str()),
        "auto",
        None,
        None,
    )?;
    if same_lines {
        let cur: HashMap<String, &Dict> = now.iter().map(|r| (at(r, "idx").repr(), r)).collect();
        let mut changes: Vec<Dict> = Vec::new();
        for r in &segs {
            let idx = crate::py::get_or_none(r, "idx");
            let Some(c) = cur.get(&idx.repr()) else {
                continue;
            };
            let mut ch = Dict::new();
            set(&mut ch, "idx", idx.clone());
            let rt = crate::py::get_or_none(r, "text");
            if text_of(at(c, "text")) != text_of(rt) && rt.truthy() {
                set(&mut ch, "text", rt.clone());
            }
            let rs = crate::py::get_or_none(r, "speaker");
            if text_of(at(c, "speaker")) != text_of(rs) {
                set(&mut ch, "speaker", s(text_of(rs)));
            }
            if ch.len() > 1 {
                changes.push(ch);
            }
        }
        let res = apply_changes(st, media_id, &changes, "restore", "")?;
        let blanks: Vec<i64> = segs
            .iter()
            .filter(|r| {
                !crate::py::get_or_none(r, "text").truthy()
                    && cur
                        .get(&crate::py::get_or_none(r, "idx").repr())
                        .is_some_and(|c| at(c, "text").truthy())
            })
            .filter_map(|r| i(crate::py::get_or_none(r, "idx")))
            .collect();
        for idx in &blanks {
            crate::catalog::delete_segment(st, media_id, *idx)?;
        }
        let mut out = match res {
            Py::Dict(d) => d,
            _ => Dict::new(),
        };
        let n = i(at(&out, "changed")).unwrap_or(0) + blanks.len() as i64;
        set(&mut out, "changed", int(n));
        return Ok(Py::Dict(out));
    }
    // a different segmentation (it was transcribed again since): put the whole version back
    let seg_rows: Vec<Py> = segs
        .iter()
        .map(|r| {
            Py::Tuple(vec![
                crate::py::get_or_none(r, "t0").clone(),
                crate::py::get_or_none(r, "t1").clone(),
                crate::py::get_or_none(r, "text").clone(),
            ])
        })
        .collect();
    let speakers: Vec<Py> = segs
        .iter()
        .map(|r| crate::py::get_or_none(r, "speaker").clone())
        .collect();
    let languages: Vec<Py> = vec![Py::None; segs.len()];
    let translations: Vec<Py> = segs
        .iter()
        .map(|r| crate::py::get_or_none(r, "translation").clone())
        .collect();
    st.save_segments(
        &int(media_id),
        &seg_rows,
        &speakers,
        &languages,
        Some(&translations),
    )?;
    let when = fusion_catalogue::clock::time();
    db::exec(
        st,
        "INSERT INTO edits(media_id, idx, field, old, new, at, batch, source) VALUES (?, NULL, 'restore', NULL, ?, ?, ?, 'restore')",
        &[
            int(media_id),
            at(&v, "label").clone(),
            Py::Float(when),
            s(crate::catalog::new_batch()),
        ],
    )?;
    crate::catalog::touch(st, media_id, Some(fusion_catalogue::clock::time()))?;
    db::commit(st)?;
    crate::catalog::write_sidecars(st, media_id)?;
    Ok(dict([
        ("changed", int(segs.len() as i64)),
        ("replaced", Py::Bool(true)),
    ]))
}

/// Undo the most recent change still in effect (it stays in the history, marked undone).
pub fn undo(st: &Arc<Store>, media_id: i64) -> Result<Py> {
    let Some(last) = db::one(
        st,
        "SELECT COALESCE(batch, 'e' || id) AS batch FROM edits WHERE media_id = ? AND undone IS NULL AND field != 'restore' ORDER BY id DESC LIMIT 1",
        &[int(media_id)],
    )?
    else {
        return Ok(Py::None);
    };
    let batch = at(&last, "batch").clone();
    let edits = db::all(
        st,
        "SELECT id, idx, field, old FROM edits WHERE media_id = ? AND COALESCE(batch, 'e' || id) = ? ORDER BY id DESC",
        &[int(media_id), batch.clone()],
    )?;
    for e in &edits {
        // newest first, so each line ends at its oldest value
        let col = if *at(e, "field") == s("text") {
            "text"
        } else {
            "speaker"
        };
        let old = at(e, "old");
        let value = if col == "speaker" || old.truthy() {
            old.clone()
        } else {
            s("")
        };
        db::exec(
            st,
            &format!("UPDATE segments SET {col} = ? WHERE media_id = ? AND idx = ?"),
            &[value, int(media_id), at(e, "idx").clone()],
        )?;
    }
    let now = fusion_catalogue::clock::time();
    db::exec(
        st,
        "UPDATE edits SET undone = ? WHERE media_id = ? AND COALESCE(batch, 'e' || id) = ?",
        &[Py::Float(now), int(media_id), batch.clone()],
    )?;
    let left = db::scalar(
        st,
        "SELECT COUNT(*) FROM edits WHERE media_id = ? AND undone IS NULL",
        &[int(media_id)],
    )?;
    crate::catalog::touch(st, media_id, if left.truthy() { Some(now) } else { None })?;
    db::commit(st)?;
    crate::catalog::write_sidecars(st, media_id)?;
    let n: HashSet<String> = edits.iter().map(|e| at(e, "idx").repr()).collect();
    Ok(dict([("batch", batch), ("lines", int(n.len() as i64))]))
}
