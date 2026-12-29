//! Passages the owner picked for the speech dataset (from Search, or through the API): each a line of a recording,
//! its clip times and the words it should be heard as. The owner can change the words (the cleaning step) before
//! anything trains, and, when asked, the transcript itself too (an ordinary edit, kept in the edit history).
//!
//! Kept in `<home>/tune/speech/picked.json`, one entry a line (`<media_id>-<idx>`): picking a line again updates it.
//! The times and words are kept as they were picked, so a recording transcribed again later still gives the same
//! clip. A recording that's gone is left out when the dataset is made.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use fusion_catalogue::Store;
use fusion_config::Result;
use pycompat::Py;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::data::{self, Kind, Line};
use crate::store::{lookup_error, now, value_error};

/// One read-change-write of the file at a time.
static LOCK: Mutex<()> = Mutex::new(());

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Passage {
    pub id: String,
    pub media_id: i64,
    pub idx: i64,
    pub t0: f64,
    pub t1: f64,
    /// The words it should be heard as (what the model learns).
    pub text: String,
    /// What whisper wrote first.
    pub heard: String,
    pub added: f64,
    #[serde(default)]
    pub edited: Option<f64>,
}

/// A line to pick: its recording and index; the words and times when the owner gave them (else the line's own).
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Pick {
    pub media_id: i64,
    pub idx: i64,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub t0: Option<f64>,
    #[serde(default)]
    pub t1: Option<f64>,
}

/// A change to a picked passage.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Change {
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub t0: Option<f64>,
    #[serde(default)]
    pub t1: Option<f64>,
    /// The transcript's line gets the same words (an edit in its history).
    #[serde(default)]
    pub fix_transcript: bool,
}

pub fn path(home: &Path) -> PathBuf {
    super::dir(home).join("picked.json")
}

pub fn id_of(media_id: i64, idx: i64) -> String {
    format!("{media_id}-{idx}")
}

/// The passages, oldest first (none when the file isn't there or can't be read).
pub fn load(home: &Path) -> Vec<Passage> {
    let Ok(b) = fusion_crypt::door::read(path(home)) else {
        return Vec::new();
    };
    match serde_json::from_slice::<Value>(&b) {
        Ok(v) => serde_json::from_value(v["passages"].clone()).unwrap_or_default(),
        Err(e) => {
            log::warn!("speech: {} can't be read: {e}", path(home).display());
            Vec::new()
        }
    }
}

fn save(home: &Path, all: &[Passage]) -> Result<()> {
    let body = json!({"format": "fusion-speech-picked/1", "passages": all});
    crate::adapter::write_atomic(
        &path(home),
        serde_json::to_vec_pretty(&body)
            .unwrap_or_default()
            .as_slice(),
    )
}

/// Words with their spaces evened out.
fn tidy(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn num(v: &Py) -> Option<f64> {
    match v {
        Py::Float(f) => Some(*f),
        Py::Int(i) => i.to_string().parse().ok(),
        _ => None,
    }
}

/// A line as it is now: `(t0, t1, text, heard)`, heard being what whisper wrote first.
fn line_now(st: &Store, media_id: i64, idx: i64) -> Result<Option<(f64, f64, String, String)>> {
    let at = fusion_reads::db::at;
    let Some(r) = fusion_reads::db::one(
        st,
        "SELECT s.t0 AS t0, s.t1 AS t1, s.text AS text, \
           (SELECT e.old FROM edits e WHERE e.media_id = s.media_id AND e.idx = s.idx AND e.field = 'text' \
            ORDER BY e.id LIMIT 1) AS heard \
         FROM segments s WHERE s.media_id = ? AND s.idx = ?",
        &[Py::Int(media_id.into()), Py::Int(idx.into())],
    )?
    else {
        return Ok(None);
    };
    let text = fusion_reads::py::str_or_empty(at(&r, "text"));
    let heard = match at(&r, "heard") {
        Py::Str(h) => h.trim().to_string(),
        _ => text.clone(),
    };
    Ok(Some((
        num(at(&r, "t0")).unwrap_or(0.0),
        num(at(&r, "t1")).unwrap_or(0.0),
        text,
        heard,
    )))
}

/// Times that make a clip whisper can learn from, or why not.
fn check_times(t0: f64, t1: f64) -> std::result::Result<(), String> {
    if !(t0.is_finite() && t1.is_finite()) || t0 < 0.0 || t1 <= t0 {
        return Err(format!("the times {t0:.2} to {t1:.2} s don't make a clip"));
    }
    let d = t1 - t0;
    if d > data::MAX_SECONDS {
        return Err(format!(
            "{d:.1} s long: whisper hears {} s at a time",
            data::MAX_SECONDS
        ));
    }
    if d < data::MIN_SECONDS {
        return Err(format!("{d:.2} s long: too short to learn from"));
    }
    Ok(())
}

/// The transcript's line given the words (an ordinary edit, `source` hand).
fn fix(st: &Store, media_id: i64, idx: i64, text: &str) -> Result<bool> {
    let r = fusion_reads::catalog::edit_segment(
        st,
        media_id,
        idx,
        Some(text.to_string()),
        None,
        None,
        "hand",
        true,
    )?;
    Ok(match r {
        Py::Dict(d) => {
            matches!(d.get(&Py::Str("changed".into())), Some(Py::List(l)) if !l.is_empty())
        }
        _ => false,
    })
}

/// What [`add`] did.
#[derive(Debug, Default, Serialize)]
pub struct Added {
    pub added: Vec<String>,
    pub updated: Vec<String>,
    /// Lines whose transcript got the new words.
    pub fixed: Vec<String>,
    /// Lines left out, and why.
    pub skipped: Vec<Value>,
}

/// Lines picked (again: updated); with `fix_transcript` the transcript gets the words given where they differ.
pub fn add(st: &Store, home: &Path, picks: &[Pick], fix_transcript: bool) -> Result<Added> {
    let _g = LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let mut all = load(home);
    let mut out = Added::default();
    for p in picks {
        let id = id_of(p.media_id, p.idx);
        let Some((t0, t1, now_text, heard)) = line_now(st, p.media_id, p.idx)? else {
            out.skipped.push(json!({"id": id, "why": format!("there's no line {} in recording {}", p.idx, p.media_id)}));
            continue;
        };
        let text = p
            .text
            .as_deref()
            .map(tidy)
            .unwrap_or_else(|| tidy(&now_text));
        if text.is_empty() {
            out.skipped.push(json!({"id": id, "why": "no words"}));
            continue;
        }
        let (t0, t1) = (p.t0.unwrap_or(t0), p.t1.unwrap_or(t1));
        if let Err(why) = check_times(t0, t1) {
            out.skipped.push(json!({"id": id, "why": why}));
            continue;
        }
        if fix_transcript && tidy(&now_text) != text && fix(st, p.media_id, p.idx, &text)? {
            out.fixed.push(id.clone());
        }
        let stamp = now();
        if let Some(e) = all.iter_mut().find(|e| e.id == id) {
            let changed = e.text != text || e.t0 != t0 || e.t1 != t1;
            e.text = text;
            e.t0 = t0;
            e.t1 = t1;
            if changed {
                e.edited = Some(stamp);
            }
            out.updated.push(id);
        } else {
            let edited = (text != tidy(&now_text)).then_some(stamp);
            all.push(Passage {
                id: id.clone(),
                media_id: p.media_id,
                idx: p.idx,
                t0,
                t1,
                text,
                heard,
                added: stamp,
                edited,
            });
            out.added.push(id);
        }
    }
    if !out.added.is_empty() || !out.updated.is_empty() {
        save(home, &all)?;
    }
    Ok(out)
}

/// A passage changed: its words, its clip's times; with `fix_transcript` the transcript's line too.
pub fn change(st: &Store, home: &Path, id: &str, c: &Change) -> Result<(Passage, bool)> {
    let _g = LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let mut all = load(home);
    let Some(e) = all.iter_mut().find(|e| e.id == id) else {
        return Err(lookup_error(format!("no picked passage {id}")));
    };
    let mut next = e.clone();
    if let Some(t) = &c.text {
        next.text = tidy(t);
        if next.text.is_empty() {
            return Err(value_error(
                "a passage needs words (remove it instead to leave it out)",
            ));
        }
    }
    next.t0 = c.t0.unwrap_or(next.t0);
    next.t1 = c.t1.unwrap_or(next.t1);
    check_times(next.t0, next.t1).map_err(value_error)?;
    let mut fixed = false;
    if c.fix_transcript {
        fixed = match line_now(st, next.media_id, next.idx)? {
            Some((_, _, now_text, _)) if tidy(&now_text) != next.text => {
                fix(st, next.media_id, next.idx, &next.text)?
            }
            Some(_) => false,
            None => {
                return Err(lookup_error(format!(
                    "line {} of recording {} isn't in the transcript any more",
                    next.idx, next.media_id
                )));
            }
        };
    }
    if next != *e {
        next.edited = Some(now());
        *e = next.clone();
        save(home, &all)?;
    }
    Ok((next, fixed))
}

/// A passage left out of the dataset (the transcript is untouched); returned, so it can be put back.
pub fn remove(home: &Path, id: &str) -> Result<Passage> {
    let _g = LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let mut all = load(home);
    let Some(k) = all.iter().position(|e| e.id == id) else {
        return Err(lookup_error(format!("no picked passage {id}")));
    };
    let gone = all.remove(k);
    save(home, &all)?;
    Ok(gone)
}

/// The passages with their recordings' names, newest first, for the page.
pub fn listed(st: &Store, home: &Path) -> Result<Vec<Value>> {
    let all = load(home);
    let names = names(st, &all)?;
    Ok(all
        .iter()
        .rev()
        .map(|p| {
            let mut v = serde_json::to_value(p).unwrap_or(Value::Null);
            let (name, _, _) = names.get(&p.media_id).cloned().unwrap_or_default();
            v["recording"] = json!(if name.is_empty() {
                Value::Null
            } else {
                json!(name)
            });
            v
        })
        .collect())
}

/// `media_id` to `(name, path, content key)`, for the recordings still in the catalogue.
fn names(
    st: &Store,
    all: &[Passage],
) -> Result<std::collections::HashMap<i64, (String, String, String)>> {
    let mut ids: Vec<i64> = all.iter().map(|p| p.media_id).collect();
    ids.sort_unstable();
    ids.dedup();
    let mut out = std::collections::HashMap::new();
    let at = fusion_reads::db::at;
    for chunk in ids.chunks(500) {
        let marks = vec!["?"; chunk.len()].join(", ");
        let args: Vec<Py> = chunk.iter().map(|m| Py::Int((*m).into())).collect();
        for r in fusion_reads::db::all(
            st,
            &format!(
                "SELECT id, COALESCE(name, '') AS name, path, COALESCE(content_key, '') AS key \
                 FROM media WHERE id IN ({marks})"
            ),
            &args,
        )? {
            if let Some(id) = fusion_reads::db::i(at(&r, "id")) {
                let s = fusion_reads::py::str_or_empty;
                out.insert(id, (s(at(&r, "name")), s(at(&r, "path")), s(at(&r, "key"))));
            }
        }
    }
    Ok(out)
}

/// The passages as dataset lines (recordings no longer in the catalogue left out).
pub fn lines(st: &Store, home: &Path) -> Result<Vec<Line>> {
    let all = load(home);
    let names = names(st, &all)?;
    Ok(all
        .into_iter()
        .filter_map(|p| {
            let (_, path, key) = names.get(&p.media_id)?.clone();
            Some(Line {
                media_id: p.media_id,
                idx: p.idx,
                t0: p.t0,
                t1: p.t1,
                text: p.text,
                heard: p.heard,
                kind: Kind::Picked,
                key: if key.is_empty() { path.clone() } else { key },
                path,
            })
        })
        .collect())
}
