//! store.py's speakers and voices: naming, merging and taking back out, and grouping each new
//! speaker under the voice it matches (or a new "Unknown N") by its voiceprint.

use fusion_config::path::PurePath;
use fusion_config::{Env, PyError, Result};
use pycompat::{Dict, Py};

use crate::clock;
use crate::store::{Db, Store, as_i64, at, int, loads, text};
use crate::vec::{self, blob, dot32, dot64, unit32, unit64, weighted_sum};

/// A print being worked on: float32 as read, float64 once a mean was taken (numpy's types).
#[derive(Clone)]
enum Print {
    F32(Vec<f32>),
    F64(Vec<f64>),
}

impl Print {
    fn dot(&self, c: &[f32]) -> Result<f64> {
        match self {
            Print::F32(v) => dot32(v, c).map(f64::from),
            Print::F64(v) => dot64(v, c),
        }
    }
}

/// A voice a speaker could join: its key (an id, or ("new", n)), its print, and its speakers' prints
/// with their seconds.
type Candidate = (Py, Print, Vec<(Vec<f32>, f64)>);

/// Each voice's speakers, for its new print: (raw print, seconds, model).
type Members = Vec<(Py, Vec<(Vec<f32>, f64, Py)>)>;

fn marks(n: usize) -> String {
    vec!["?"; n].join(",")
}

fn seconds_or(v: &Py, default: f64) -> Py {
    if v.truthy() {
        v.clone()
    } else {
        Py::Float(default)
    }
}

fn num(v: &Py) -> f64 {
    vec::number(v).unwrap_or(f64::NAN)
}

/// A speaker as it was before an answer moved it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpeakerWas {
    pub id: i64,
    /// Its voice: (id, name, made by Fusion).
    pub voice: Option<(i64, String, i64)>,
    pub grouped: i64,
}

/// `_refresh_voice`: a voice's print is the seconds-weighted mean of its speakers'; a voice left
/// with none is removed.
fn refresh_voice(db: &mut Db, voice_id: &Py) -> Result<()> {
    let rows = db.dicts(
        "SELECT centroid, seconds, model FROM speakers WHERE voice_id = ?",
        std::slice::from_ref(voice_id),
    )?;
    if rows.is_empty() {
        if crate::people::held(db, voice_id)? {
            // someone with documents or family (ADR-148) is still someone without a recording
            db.execute(
                "UPDATE voices SET centroid = NULL, model = NULL WHERE id = ?",
                std::slice::from_ref(voice_id),
            )?;
            return Ok(());
        }
        db.execute(
            "DELETE FROM voices WHERE id = ?",
            std::slice::from_ref(voice_id),
        )?;
        crate::people::forget_gone(db)?;
        return Ok(());
    }
    let w: Vec<f64> = rows
        .iter()
        .map(|r| num(&seconds_or(at(r, "seconds"), 1.0)).max(1.0))
        .collect();
    let prints: Vec<Vec<f32>> = rows
        .iter()
        .map(|r| vec::vec(at(r, "centroid")))
        .collect::<Result<_>>()?;
    let refs: Vec<&[f32]> = prints.iter().map(Vec::as_slice).collect();
    let c = unit64(&weighted_sum(&refs, &w)?);
    let params = [
        Py::Bytes(blob(&c)),
        at(&rows[0], "model").clone(),
        Py::Float(clock::time()),
        voice_id.clone(),
    ];
    db.execute(
        "UPDATE voices SET centroid = ?, model = ?, updated = ? WHERE id = ?",
        &params,
    )?;
    Ok(())
}

fn voice_ids_of(db: &Db, speaker_ids: &[i64]) -> Result<Vec<Py>> {
    if speaker_ids.is_empty() {
        return Ok(Vec::new());
    }
    let sql = format!(
        "SELECT DISTINCT voice_id FROM speakers WHERE id IN ({}) AND voice_id IS NOT NULL",
        marks(speaker_ids.len())
    );
    let params: Vec<Py> = speaker_ids.iter().map(|i| int(*i)).collect();
    Ok(db
        .dicts(&sql, &params)?
        .iter()
        .map(|r| at(r, "voice_id").clone())
        .collect())
}

fn voice(db: &Db, name: &Py) -> Result<Option<Dict>> {
    db.one(
        "SELECT * FROM voices WHERE name = ?",
        std::slice::from_ref(name),
    )
}

/// `round(x, 1)` of a sum that stays an int while it adds only ints (Python's `sum`).
fn round1(total: &Py) -> Py {
    match total {
        Py::Float(f) => Py::Float(pycompat::round_float(*f, 1)),
        other => other.clone(),
    }
}

fn py_add(a: Py, b: &Py) -> Py {
    match (&a, b) {
        (Py::Int(x), Py::Int(y)) => Py::Int(x + y),
        (Py::Int(x), Py::Bool(y)) => Py::Int(x + u8::from(*y)),
        _ => Py::Float(num(&a) + num(b)),
    }
}

impl Store {
    /// `known_voices_in`: named voices (not "Unknown N") among a recording's speakers.
    pub fn known_voices_in(&self, media_id: &Py) -> Result<Vec<Py>> {
        self.with(|db| {
            Ok(db
                .dicts(
                    "SELECT DISTINCT v.name FROM speakers sp JOIN voices v ON v.id = sp.voice_id \
                     WHERE sp.media_id = ? AND COALESCE(v.auto, 0) = 0",
                    std::slice::from_ref(media_id),
                )?
                .iter()
                .map(|r| at(r, "name").clone())
                .collect())
        })
    }

    /// `named_voice_vectors`: (name, print, its speakers' prints) of each named voice with a print.
    #[expect(clippy::type_complexity, reason = "the original's tuple")]
    pub fn named_voice_vectors(&self) -> Result<Vec<(Py, Vec<f32>, Vec<Vec<f32>>)>> {
        self.with(|db| {
            let mut out = Vec::new();
            for v in db.dicts(
                "SELECT id, name, centroid FROM voices WHERE COALESCE(auto, 0) = 0 AND centroid IS NOT NULL",
                &[],
            )? {
                let members = db.dicts(
                    "SELECT centroid FROM speakers WHERE voice_id = ? AND centroid IS NOT NULL",
                    &[at(&v, "id").clone()],
                )?;
                let print = vec::vec(at(&v, "centroid"))?;
                let prints = members
                    .iter()
                    .map(|m| vec::vec(at(m, "centroid")))
                    .collect::<Result<Vec<_>>>()?;
                out.push((at(&v, "name").clone(), print, prints));
            }
            Ok(out)
        })
    }

    /// `voice_vectors(ids)`: (id, name, print, speakers' prints) of these voices.
    #[expect(clippy::type_complexity, reason = "the original's tuple")]
    pub fn voice_vectors(&self, ids: &[i64]) -> Result<Vec<(Py, Py, Vec<f32>, Vec<Vec<f32>>)>> {
        let mut ids = ids.to_vec();
        ids.sort_unstable();
        ids.dedup();
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        self.with(|db| {
            let params: Vec<Py> = ids.iter().map(|i| int(*i)).collect();
            let mut members: Vec<(Py, Vec<Vec<f32>>)> = Vec::new();
            for m in db.dicts(
                &format!(
                    "SELECT voice_id, centroid FROM speakers WHERE voice_id IN ({}) AND centroid IS NOT NULL",
                    marks(ids.len())
                ),
                &params,
            )? {
                let id = at(&m, "voice_id").clone();
                let print = vec::vec(at(&m, "centroid"))?;
                match members.iter_mut().find(|(k, _)| *k == id) {
                    Some((_, list)) => list.push(print),
                    None => members.push((id, vec![print])),
                }
            }
            let mut out = Vec::new();
            for v in db.dicts(
                &format!(
                    "SELECT id, name, centroid FROM voices WHERE id IN ({}) AND centroid IS NOT NULL",
                    marks(ids.len())
                ),
                &params,
            )? {
                let id = at(&v, "id").clone();
                let mine = members
                    .iter()
                    .find(|(k, _)| *k == id)
                    .map(|(_, l)| l.clone())
                    .unwrap_or_default();
                out.push((id, at(&v, "name").clone(), vec::vec(at(&v, "centroid"))?, mine));
            }
            Ok(out)
        })
    }

    /// `voices_of`: the voices among a recording's speakers.
    pub fn voices_of(&self, media_id: &Py) -> Result<Vec<Dict>> {
        self.with(|db| {
            db.dicts(
                "SELECT DISTINCT v.id, v.name, COALESCE(v.auto, 0) AS auto FROM speakers sp \
                 JOIN voices v ON v.id = sp.voice_id WHERE sp.media_id = ?",
                std::slice::from_ref(media_id),
            )
        })
    }

    pub fn speakers(&self, path: &Py, unnamed: &Py, voice: &Py) -> Result<Vec<Dict>> {
        self.with(|db| {
            let mut sql = String::from(
                "SELECT sp.id, m.path, sp.label, sp.seconds, sp.turns, v.name AS voice FROM speakers sp \
                 JOIN media m ON m.id = sp.media_id LEFT JOIN voices v ON v.id = sp.voice_id",
            );
            let (mut wheres, mut args): (Vec<&str>, Vec<Py>) = (Vec::new(), Vec::new());
            if path.truthy() {
                wheres.push("m.path = ?");
                args.push(path.clone());
            }
            if unnamed.truthy() {
                wheres.push("sp.voice_id IS NULL");
            }
            if voice.truthy() {
                wheres.push("v.name = ?");
                args.push(voice.clone());
            }
            if !wheres.is_empty() {
                sql.push_str(&format!(" WHERE {}", wheres.join(" AND ")));
            }
            sql.push_str(" ORDER BY m.path, sp.label");
            db.dicts(&sql, &args)
        })
    }

    /// `voices()`: each voice with how much of it the catalogue holds.
    pub fn voices(&self) -> Result<Vec<Dict>> {
        self.with(|db| {
            db.dicts(
                "SELECT v.id, v.name, COALESCE(v.auto, 0) AS auto, COUNT(sp.id) AS speakers, \
                 COUNT(DISTINCT sp.media_id) AS files, ROUND(COALESCE(SUM(sp.seconds), 0) / 60.0, 1) AS minutes \
                 FROM voices v LEFT JOIN speakers sp ON sp.voice_id = v.id AND sp.media_id NOT IN \
                 (SELECT media_id FROM media_class WHERE COALESCE(chosen, auto) = 'music') GROUP BY v.id \
                 ORDER BY COALESCE(v.auto, 0), CASE WHEN v.auto THEN CAST(substr(v.name, 9) AS INTEGER) END, \
                 v.name COLLATE NOCASE",
                &[],
            )
        })
    }

    pub fn speaker_by_id(&self, speaker_id: &Py) -> Result<Option<Dict>> {
        self.with(|db| {
            db.one(
                "SELECT sp.id, sp.media_id, sp.label, sp.seconds, sp.turns, sp.centroid, m.path, \
                 v.name AS voice FROM speakers sp JOIN media m ON m.id = sp.media_id \
                 LEFT JOIN voices v ON v.id = sp.voice_id WHERE sp.id = ?",
                std::slice::from_ref(speaker_id),
            )
        })
    }

    /// `unname_speakers(ids)`: these speakers without a voice (and kept so); prints recomputed.
    pub fn unname_speakers(&self, ids: &[i64]) -> Result<i64> {
        self.with(|db| {
            let before = voice_ids_of(db, ids)?;
            let rows: Vec<Vec<Py>> = ids.iter().map(|i| vec![int(*i)]).collect();
            db.executemany(
                "UPDATE speakers SET voice_id = NULL, grouped = 1 WHERE id = ?",
                &rows,
            )?;
            for vid in &before {
                refresh_voice(db, vid)?;
            }
            db.commit()?;
            Ok(ids.len() as i64)
        })
    }

    /// These speakers' `(id, voice, grouped)`, for [`Store::put_speakers_back`].
    pub fn speakers_as_they_are(&self, ids: &[i64]) -> Result<Vec<SpeakerWas>> {
        self.with(|db| {
            let mut out = Vec::new();
            for id in ids {
                let Some(r) = db.one(
                    "SELECT sp.grouped, sp.voice_id, v.name, v.auto FROM speakers sp LEFT JOIN voices v ON v.id = \
                     sp.voice_id WHERE sp.id = ?",
                    &[int(*id)],
                )?
                else {
                    continue;
                };
                let n = |k: &str| match at(&r, k) {
                    Py::Int(i) => i64::try_from(i.clone()).ok(),
                    _ => None,
                };
                out.push(SpeakerWas {
                    id: *id,
                    voice: n("voice_id").map(|v| (v, at(&r, "name").to_str(), n("auto").unwrap_or(0))),
                    grouped: n("grouped").unwrap_or(0),
                });
            }
            Ok(out)
        })
    }

    /// Speakers back under the voices they had (made again when it went with its last speaker), prints recomputed.
    pub fn put_speakers_back(&self, was: &[SpeakerWas]) -> Result<()> {
        self.with(|db| {
            let ids: Vec<i64> = was.iter().map(|w| w.id).collect();
            let mut touched = voice_ids_of(db, &ids)?;
            for w in was {
                if let Some((id, name, auto)) = &w.voice {
                    let now = Py::Float(clock::time());
                    db.execute(
                        "INSERT OR IGNORE INTO voices(id, name, auto, created, updated) VALUES (?, ?, ?, ?, ?)",
                        &[int(*id), text(name), int(*auto), now.clone(), now],
                    )?;
                    if !touched.contains(&int(*id)) {
                        touched.push(int(*id));
                    }
                }
                db.execute(
                    "UPDATE speakers SET voice_id = (SELECT id FROM voices WHERE id = ?), grouped = ? WHERE id = ?",
                    &[w.voice.as_ref().map_or(Py::None, |v| int(v.0)), int(w.grouped), int(w.id)],
                )?;
            }
            for v in &touched {
                refresh_voice(db, v)?;
            }
            db.commit()
        })
    }

    /// `rename_voice(old, new)`: renaming onto an existing name merges the two ("merged", kept to
    /// be undone, its id in `last_merge`), else "renamed".
    pub fn rename_voice(&self, old: &str, new: &str) -> Result<String> {
        // a merge writes down what else it moved (ADR-093): the table first, outside the transaction
        crate::people::prepare(self, old, new)?;
        self.with(|db| {
            let src = voice(db, &text(old))?
                .ok_or_else(|| PyError::new("KeyError", pycompat::str_repr(old)))?;
            let new = pycompat::strip(new).to_string();
            let dst = voice(db, &text(&new))?;
            if let Some(dst) = dst.filter(|d| at(d, "id") != at(&src, "id")) {
                let moved: Vec<Py> = db
                    .dicts("SELECT id FROM speakers WHERE voice_id = ?", &[at(&src, "id").clone()])?
                    .iter()
                    .map(|r| at(r, "id").clone())
                    .collect();
                let or0 = |v: &Py| if v.truthy() { v.clone() } else { int(0) };
                let params = [
                    at(&dst, "id").clone(),
                    at(&dst, "name").clone(),
                    or0(at(&dst, "auto")),
                    at(&src, "name").clone(),
                    or0(at(&src, "auto")),
                    at(&src, "centroid").clone(),
                    at(&src, "model").clone(),
                    at(&src, "created").clone(),
                    Py::Str(pycompat::json_dumps(&Py::List(moved), true).unwrap_or_default()),
                    Py::Float(clock::time()),
                ];
                let done = db.execute(
                    "INSERT INTO voice_merges(into_id, into_name, into_auto, name, auto, centroid, model, created, \
                     speakers, at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                    &params,
                )?;
                *self.last_merge.lock().unwrap_or_else(|e| e.into_inner()) = Some(done.lastrowid);
                db.execute(
                    "UPDATE speakers SET voice_id = ? WHERE voice_id = ?",
                    &[at(&dst, "id").clone(), at(&src, "id").clone()],
                )?;
                // their faces, prints, tags, addresses and graph entity go too, not lost with the row (ADR-093)
                crate::people::move_links(db, done.lastrowid, at(&src, "id"), at(&dst, "id"))?;
                if !at(&src, "auto").truthy() {
                    db.execute("UPDATE voices SET auto = 0 WHERE id = ?", &[at(&dst, "id").clone()])?;
                }
                db.execute("DELETE FROM voices WHERE id = ?", &[at(&src, "id").clone()])?;
                crate::people::forget_gone(db)?;
                refresh_voice(db, at(&dst, "id"))?;
                policies_follow(db, at(&src, "id"), at(&dst, "id"))?;
                db.commit()?;
                return Ok("merged".into());
            }
            let params = [text(&new), Py::Float(clock::time()), at(&src, "id").clone()];
            db.execute("UPDATE voices SET name = ?, auto = 0, updated = ? WHERE id = ?", &params)?;
            db.commit()?;
            Ok("renamed".into())
        })
    }

    /// `merges(into, include_undone)`: voices merged into others, newest first, with how much of what
    /// each brought is still there.
    pub fn merges(&self, into: &Py, include_undone: bool) -> Result<Vec<Dict>> {
        self.with(|db| {
            let (mut wheres, mut args): (Vec<&str>, Vec<Py>) = (Vec::new(), Vec::new());
            if !include_undone {
                wheres.push("vm.undone IS NULL");
            }
            if into.truthy() {
                let v = voice(db, into)?
                    .ok_or_else(|| PyError::new("KeyError", into.repr()))?;
                wheres.push("vm.into_id = ?");
                args.push(at(&v, "id").clone());
            }
            let sql = format!(
                "SELECT vm.id, vm.name, vm.auto, vm.into_id, COALESCE(v.name, vm.into_name) AS into_name, vm.speakers, \
                 vm.at, vm.undone FROM voice_merges vm LEFT JOIN voices v ON v.id = vm.into_id{} ORDER BY vm.at DESC",
                if wheres.is_empty() { String::new() } else { format!(" WHERE {}", wheres.join(" AND ")) }
            );
            let mut out = Vec::new();
            for mut r in db.dicts(&sql, &args)? {
                let speakers = r.remove_str("speakers").unwrap_or(Py::None);
                let ids = match loads(&if speakers.truthy() { speakers } else { text("[]") })? {
                    Py::List(ids) => ids,
                    other => fusion_config::py::iterate(&other)?,
                };
                let mut still = Vec::new();
                if !ids.is_empty() {
                    let mut params = ids.clone();
                    params.push(at(&r, "into_id").clone());
                    still = db.dicts(
                        &format!(
                            "SELECT sp.id, sp.media_id, sp.seconds, m.name AS file FROM speakers sp JOIN media m ON \
                             m.id = sp.media_id WHERE sp.id IN ({}) AND (sp.voice_id = ? OR sp.voice_id IS NULL)",
                            marks(ids.len())
                        ),
                        &params,
                    )?;
                }
                let mut media: Vec<Py> = Vec::new();
                let mut total = int(0);
                for x in &still {
                    let m = at(x, "media_id").clone();
                    if !media.contains(&m) {
                        media.push(m);
                    }
                    let s = at(x, "seconds");
                    let zero = int(0);
                    total = py_add(total, if s.truthy() { s } else { &zero });
                }
                let auto = at(&r, "auto").truthy();
                r.insert(text("auto"), Py::Bool(auto));
                r.insert(text("speakers"), int(ids.len() as i64));
                r.insert(text("still"), int(still.len() as i64));
                r.insert(text("recordings"), int(media.len() as i64));
                // what else it brought (ADR-093): only when it brought something, so older answers keep their shape
                let links = crate::people::counts(db, at(&r, "id"))?;
                if links > 0 {
                    r.insert(text("links"), int(links));
                    let back = crate::people::restorable(db, at(&r, "id"), at(&r, "into_id"))?;
                    r.insert(text("links_still"), int(back));
                }
                r.insert(text("seconds"), round1(&total));
                out.push(r);
            }
            Ok(out)
        })
    }

    /// `unmerge(merge_id, name)`: the voice comes back (its name, or `name`) with the speakers it
    /// brought that are still in the one it went into (or unnamed since); both prints recomputed.
    pub fn unmerge(&self, merge_id: &Py, name: &Py) -> Result<Dict> {
        self.with(|db| {
            let m = db
                .one("SELECT * FROM voice_merges WHERE id = ?", std::slice::from_ref(merge_id))?
                .ok_or_else(|| PyError::new("KeyError", format!("'no merge #{}'", merge_id.to_str())))?;
            if at(&m, "undone").truthy() {
                return Err(PyError::new(
                    "ValueError",
                    format!("{} was already taken back out", at(&m, "name").to_str()),
                ));
            }
            let raw = at(&m, "speakers");
            let ids = match loads(&if raw.truthy() { raw.clone() } else { text("[]") })? {
                Py::List(ids) => ids,
                other => fusion_config::py::iterate(&other)?,
            };
            let marks_ids = if ids.is_empty() { "NULL".to_string() } else { marks(ids.len()) };
            let mut params = ids.clone();
            params.push(at(&m, "into_id").clone());
            let still: Vec<Py> = db
                .dicts(
                    &format!("SELECT id FROM speakers WHERE id IN ({marks_ids}) AND (voice_id = ? OR voice_id IS NULL)"),
                    &params,
                )?
                .iter()
                .map(|r| at(r, "id").clone())
                .collect();
            if still.is_empty() && crate::people::restorable(db, merge_id, at(&m, "into_id"))? == 0 {
                return Err(PyError::new(
                    "ValueError",
                    format!(
                        "none of {}'s speakers are in {} any more",
                        at(&m, "name").to_str(),
                        at(&m, "into_name").to_str()
                    ),
                ));
            }
            let want_v = if name.truthy() { name.clone() } else { at(&m, "name").clone() };
            let want = fusion_config::py::strip(&want_v)?;
            let (mut new, mut n) = (want.clone(), 2);
            while voice(db, &text(&new))?.is_some() {
                new = format!("{want} ({n})");
                n += 1;
            }
            let now = clock::time();
            let auto = if name.truthy() {
                int(0)
            } else if at(&m, "auto").truthy() {
                at(&m, "auto").clone()
            } else {
                int(0)
            };
            let created = if at(&m, "created").truthy() { at(&m, "created").clone() } else { Py::Float(now) };
            let done = db.execute(
                "INSERT INTO voices(name, centroid, model, auto, created, updated) VALUES (?, ?, ?, ?, ?, ?)",
                &[text(&new), at(&m, "centroid").clone(), at(&m, "model").clone(), auto, created, Py::Float(now)],
            )?;
            let vid = int(done.lastrowid);
            let rows: Vec<Vec<Py>> = still.iter().map(|i| vec![vid.clone(), i.clone()]).collect();
            db.executemany("UPDATE speakers SET voice_id = ?, grouped = 1 WHERE id = ?", &rows)?;
            let links = crate::people::move_back(db, merge_id, at(&m, "into_id"), &vid)?;
            let into = db.one("SELECT id, name FROM voices WHERE id = ?", &[at(&m, "into_id").clone()])?;
            if let Some(into) = &into
                && at(into, "name") == at(&m, "into_name")
                && at(&m, "into_auto").truthy()
            {
                db.execute("UPDATE voices SET auto = 1 WHERE id = ?", &[at(into, "id").clone()])?;
            }
            refresh_voice(db, &vid)?;
            if let Some(into) = &into {
                refresh_voice(db, at(into, "id"))?;
            }
            db.execute("UPDATE voice_merges SET undone = ? WHERE id = ?", &[Py::Float(now), merge_id.clone()])?;
            db.commit()?;
            let into_name = match &into {
                Some(i) => at(i, "name").clone(),
                None => at(&m, "into_name").clone(),
            };
            let media_ids: Vec<Py> = if still.is_empty() {
                Vec::new()
            } else {
                db.dicts(
                    &format!("SELECT DISTINCT media_id FROM speakers WHERE id IN ({})", marks(still.len())),
                    &still,
                )?
                .iter()
                .map(|r| at(r, "media_id").clone())
                .collect()
            };
            let mut out = crate::dict! {
                "name" => text(&new), "into" => into_name, "speakers" => int(still.len() as i64),
                "media_ids" => Py::List(media_ids),
            };
            if links > 0 {
                out.insert(text("links"), int(links));
            }
            Ok(out)
        })
    }

    /// `delete_voice(name)`: the name forgotten, its speakers kept unnamed; how many it had.
    pub fn delete_voice(&self, name: &str) -> Result<Py> {
        self.with(|db| {
            let v = voice(db, &text(name))?
                .ok_or_else(|| PyError::new("KeyError", pycompat::str_repr(name)))?;
            let n = db
                .one(
                    "SELECT COUNT(*) AS n FROM speakers WHERE voice_id = ?",
                    &[at(&v, "id").clone()],
                )?
                .map(|r| at(&r, "n").clone())
                .unwrap_or(Py::None);
            db.execute(
                "UPDATE speakers SET voice_id = NULL WHERE voice_id = ?",
                &[at(&v, "id").clone()],
            )?;
            crate::people::unsay(db, at(&v, "id"))?;
            db.execute("DELETE FROM voices WHERE id = ?", &[at(&v, "id").clone()])?;
            crate::people::forget_gone(db)?;
            db.commit()?;
            Ok(n)
        })
    }

    /// `centroids()`: every speaker, and their prints as a matrix.
    pub fn centroids(&self) -> Result<(Vec<Dict>, Vec<Vec<f32>>)> {
        self.with(|db| {
            let mut rows = db.dicts(
                "SELECT sp.id, m.path, sp.label, sp.seconds, sp.turns, sp.model, sp.centroid, \
                 v.name AS voice FROM speakers sp JOIN media m ON m.id = sp.media_id \
                 LEFT JOIN voices v ON v.id = sp.voice_id",
                &[],
            )?;
            let mut mat = Vec::with_capacity(rows.len());
            for r in rows.iter_mut() {
                let c = r.remove_str("centroid").unwrap_or(Py::None);
                mat.push(vec::vec(&c)?);
            }
            if let Some(n) = mat.first().map(Vec::len)
                && mat.iter().any(|v| v.len() != n)
            {
                return Err(PyError::new(
                    "ValueError",
                    "all input arrays must have the same shape",
                ));
            }
            Ok((rows, mat))
        })
    }

    /// `windows(speaker_id)`: the speaker's voiceprint windows: their times, and the prints.
    #[expect(clippy::type_complexity, reason = "the original's tuple")]
    pub fn windows(&self, speaker_id: &Py) -> Result<(Vec<(Py, Py)>, Vec<Vec<f32>>)> {
        self.with(|db| {
            let rows = db.dicts(
                "SELECT t0, t1, emb FROM windows WHERE speaker_id = ? ORDER BY t0",
                std::slice::from_ref(speaker_id),
            )?;
            let times = rows
                .iter()
                .map(|r| (at(r, "t0").clone(), at(r, "t1").clone()))
                .collect();
            let prints = rows
                .iter()
                .map(|r| vec::vec(at(r, "emb")))
                .collect::<Result<Vec<_>>>()?;
            if let Some(n) = prints.first().map(Vec::len)
                && prints.iter().any(|v| v.len() != n)
            {
                return Err(PyError::new(
                    "ValueError",
                    "all input arrays must have the same shape",
                ));
            }
            Ok((times, prints))
        })
    }

    /// `speaker(ref)`: a speaker by id (`12`) or by `path:S1`.
    pub fn speaker(&self, reference: &str) -> Result<Option<Dict>> {
        if pycompat::str_is_digit(reference) {
            let id =
                pycompat::int_from_str(reference).map_err(|e| PyError::new("ValueError", e))?;
            return self.with(|db| {
                db.one(
                    "SELECT sp.*, m.path FROM speakers sp JOIN media m ON m.id = sp.media_id WHERE sp.id = ?",
                    &[Py::Int(id)],
                )
            });
        }
        let (path, label) = match reference.rfind(':') {
            Some(i) => (&reference[..i], &reference[i + 1..]),
            None => ("", reference),
        };
        let p = PurePath::new(path).expanduser(&Env::only(&["HOME"]))?;
        let resolved = fusion_config::path::resolve(&p.to_string())?;
        self.with(|db| {
            db.one(
                "SELECT sp.*, m.path FROM speakers sp JOIN media m ON m.id = sp.media_id \
                 WHERE m.path = ? AND sp.label = ?",
                &[text(&resolved), text(label)],
            )
        })
    }

    pub fn voice(&self, name: &Py) -> Result<Option<Dict>> {
        self.with(|db| voice(db, name))
    }

    /// `name_speakers(name, ids)`: these speakers under a named voice (moved from any other); each
    /// voice touched gets its print recomputed. The voice's id. `grouped` is 2 for these: a person said who they are
    /// (1: Fusion put them there by how alike they sound; ADR-222).
    pub fn name_speakers(&self, name: &str, ids: &[i64]) -> Result<Py> {
        let name = pycompat::strip(name).to_string();
        if name.is_empty() {
            return Err(PyError::new("ValueError", "empty name"));
        }
        self.with(|db| {
            let now = clock::time();
            db.execute(
                "INSERT INTO voices(name, created, updated) VALUES (?, ?, ?) \
                 ON CONFLICT(name) DO UPDATE SET updated = excluded.updated",
                &[text(&name), Py::Float(now), Py::Float(now)],
            )?;
            let vid = db
                .one("SELECT id FROM voices WHERE name = ?", &[text(&name)])?
                .map(|r| at(&r, "id").clone())
                .ok_or_else(|| {
                    PyError::new("TypeError", "'NoneType' object is not subscriptable")
                })?;
            let before: Vec<Py> = voice_ids_of(db, ids)?
                .into_iter()
                .filter(|v| *v != vid)
                .collect();
            let rows: Vec<Vec<Py>> = ids.iter().map(|i| vec![vid.clone(), int(*i)]).collect();
            db.executemany(
                "UPDATE speakers SET voice_id = ?, grouped = 2 WHERE id = ?",
                &rows,
            )?;
            for v in std::iter::once(&vid).chain(before.iter()) {
                refresh_voice(db, v)?;
            }
            db.commit()?;
            Ok(vid)
        })
    }

    /// `group_speakers(media_id, sim, min_seconds, regroup)`: each new speaker under the voice it
    /// matches (similarity >= sim to the voice and to one of its speakers; never two speakers of one
    /// file in one voice), or a new "Unknown N"; under min_seconds of speech stays unnamed. regroup
    /// first dissolves every Unknown you haven't renamed. Worked out first, written in one short
    /// transaction at the end.
    pub fn group_speakers(
        &self,
        media_id: Option<i64>,
        sim: f64,
        min_seconds: f64,
        regroup: bool,
    ) -> Result<Dict> {
        self.with(|db| {
            let auto: Vec<Py> = if regroup {
                db.dicts("SELECT id FROM voices WHERE auto = 1", &[])?
                    .iter()
                    .map(|r| at(r, "id").clone())
                    .collect()
            } else {
                Vec::new()
            };
            let mut wheres = String::from(if regroup {
                "(sp.grouped = 0 OR sp.voice_id IS NULL OR sp.voice_id IN (SELECT id FROM voices WHERE auto = 1))"
            } else {
                "sp.grouped = 0"
            });
            if media_id.is_some() {
                wheres.push_str(" AND sp.media_id = ?");
            }
            let args: Vec<Py> = media_id.map(int).into_iter().collect();
            let mut todo = db.dicts(
                &format!(
                    "SELECT sp.id, sp.media_id, sp.seconds, sp.voice_id, sp.centroid, sp.model \
                     FROM speakers sp WHERE {wheres} ORDER BY sp.media_id, sp.seconds DESC"
                ),
                &args,
            )?;
            let (mut linked, mut new_n, mut short) = (0i64, 0i64, 0i64);
            let out = |l, n, s| crate::dict! {"linked" => int(l), "new" => int(n), "short" => int(s)};
            if todo.is_empty() && !regroup {
                return Ok(out(0, 0, 0));
            }
            for sp in todo.iter_mut() {
                if auto.contains(at(sp, "voice_id")) {
                    sp.insert(text("voice_id"), Py::None);
                }
            }
            let secs = |sp: &Dict| num(fusion_config::py::or(at(sp, "seconds"), &int(0)));
            let mut vecs = Vec::new();
            for sp in &todo {
                if matches!(at(sp, "voice_id"), Py::None) && secs(sp) >= min_seconds {
                    vecs.push(vec::vec(at(sp, "centroid"))?);
                }
            }
            // the voices a speaker here could join (the others' prints stay below sim)
            let mut voices: Vec<Candidate> = Vec::new();
            if let Some(dim) = vecs.first().map(Vec::len) {
                let mat: Vec<Vec<f32>> = vecs.iter().filter(|v| v.len() == dim).map(|v| unit32(v)).collect();
                for v in db.dicts("SELECT id, centroid FROM voices WHERE centroid IS NOT NULL", &[])? {
                    let c = vec::vec(at(&v, "centroid"))?;
                    if auto.contains(at(&v, "id")) || c.len() != dim {
                        continue;
                    }
                    let mut best = f32::NEG_INFINITY;
                    for row in &mat {
                        best = best.max(dot32(row, &c)?);
                    }
                    if f64::from(best) < sim {
                        continue;
                    }
                    voices.push((at(&v, "id").clone(), Print::F32(c), Vec::new()));
                }
            }
            // voice -> (raw print, seconds, model), for its new print
            let mut members: Members = Vec::new();
            if !voices.is_empty() {
                let ids: Vec<Py> = voices.iter().map(|(k, _, _)| k.clone()).collect();
                for m in db.dicts(
                    &format!(
                        "SELECT voice_id, centroid, seconds, model FROM speakers WHERE voice_id IN ({}) ORDER BY id",
                        marks(ids.len())
                    ),
                    &ids,
                )? {
                    let raw = vec::vec(at(&m, "centroid"))?;
                    let s = num(&seconds_or(at(&m, "seconds"), 1.0));
                    let key = at(&m, "voice_id").clone();
                    if let Some(v) = voices.iter_mut().find(|(k, _, _)| *k == key) {
                        v.2.push((raw.clone(), s));
                    }
                    match members.iter_mut().find(|(k, _)| *k == key) {
                        Some((_, l)) => l.push((raw, s, at(&m, "model").clone())),
                        None => members.push((key, vec![(raw, s, at(&m, "model").clone())])),
                    }
                }
            }
            // the plan: worked out away from the connection in the original
            let mut mark: Vec<Py> = Vec::new();
            let mut assign: Vec<(Py, Py)> = Vec::new();
            let mut new: Vec<Py> = Vec::new();
            let mut touched: Vec<Py> = Vec::new();
            let mut used: Vec<(Py, Vec<Py>)> = Vec::new();
            for sp in &todo {
                if !matches!(at(sp, "voice_id"), Py::None) || secs(sp) < min_seconds {
                    short += i64::from(matches!(at(sp, "voice_id"), Py::None));
                    mark.push(at(sp, "id").clone());
                    continue;
                }
                let raw = vec::vec(at(sp, "centroid"))?;
                let c = unit32(&raw);
                let media = at(sp, "media_id").clone();
                if !used.iter().any(|(k, _)| *k == media) {
                    used.push((media.clone(), Vec::new()));
                }
                let taken: Vec<Py> = used.iter().find(|(k, _)| *k == media).map(|(_, t)| t.clone()).unwrap_or_default();
                let mut order: Vec<(f64, usize)> = Vec::with_capacity(voices.len());
                for (i, v) in voices.iter().enumerate() {
                    order.push((-v.1.dot(&c)?, i));
                }
                order.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
                let mut best: Option<usize> = None;
                for (_, i) in &order {
                    let v = &voices[*i];
                    if v.1.dot(&c)? < sim {
                        break;
                    }
                    if taken.contains(&v.0) {
                        continue;
                    }
                    if !v.2.is_empty() {
                        let mut top = f32::NEG_INFINITY;
                        for (m, _) in &v.2 {
                            top = top.max(dot32(m, &c)?);
                        }
                        if f64::from(top) < sim {
                            continue;
                        }
                    }
                    best = Some(*i);
                    break;
                }
                let s = num(&seconds_or(at(sp, "seconds"), 1.0));
                let i = match best {
                    Some(i) => {
                        linked += 1;
                        i
                    }
                    None => {
                        let key = Py::Tuple(vec![text("new"), int(new.len() as i64)]);
                        new.push(key.clone());
                        voices.push((key, Print::F32(c.clone()), Vec::new()));
                        new_n += 1;
                        voices.len() - 1
                    }
                };
                let key = voices[i].0.clone();
                assign.push((at(sp, "id").clone(), key.clone()));
                match members.iter_mut().find(|(k, _)| *k == key) {
                    Some((_, l)) => l.push((raw.clone(), s, at(sp, "model").clone())),
                    None => members.push((key.clone(), vec![(raw.clone(), s, at(sp, "model").clone())])),
                }
                let v = &mut voices[i];
                v.2.push((c.clone(), s));
                let w: Vec<f64> = v.2.iter().map(|(_, s)| *s).collect();
                let rows: Vec<&[f32]> = v.2.iter().map(|(m, _)| m.as_slice()).collect();
                v.1 = Print::F64(unit64(&weighted_sum(&rows, &w)?));
                if let Some((_, t)) = used.iter_mut().find(|(k, _)| *k == media) {
                    t.push(key.clone());
                }
                if !touched.contains(&key) {
                    touched.push(key);
                }
            }
            let mut prints: Vec<(Py, Vec<u8>, Py)> = Vec::new();
            for vid in &touched {
                let rows = members.iter().find(|(k, _)| k == vid).map(|(_, l)| l.as_slice()).unwrap_or(&[]);
                let w: Vec<f64> = rows.iter().map(|(_, s, _)| s.max(1.0)).collect();
                let raws: Vec<&[f32]> = rows.iter().map(|(r, _, _)| r.as_slice()).collect();
                let p = unit64(&weighted_sum(&raws, &w)?);
                prints.push((vid.clone(), blob(&p), rows[0].2.clone()));
            }
            // the writes
            let now = clock::time();
            if regroup {
                db.execute(
                    "UPDATE speakers SET voice_id = NULL, grouped = 0 WHERE voice_id IN \
                     (SELECT id FROM voices WHERE auto = 1)",
                    &[],
                )?;
                db.execute("DELETE FROM voices WHERE auto = 1", &[])?;
                crate::people::forget_gone(db)?;
                db.execute("UPDATE speakers SET grouped = 0 WHERE voice_id IS NULL", &[])?;
            }
            let top = db.one(
                "SELECT MAX(CAST(substr(name, 9) AS INTEGER)) AS n FROM voices WHERE auto = 1",
                &[],
            )?;
            let first = match &top {
                Some(t) => as_i64(at(t, "n")).unwrap_or(0) + 1,
                None => 1,
            };
            let mut ids: Vec<(Py, Py)> = Vec::new();
            for (k, key) in new.iter().enumerate() {
                let n = first + k as i64;
                let done = db.execute(
                    "INSERT INTO voices(name, auto, created, updated) VALUES (?, 1, ?, ?)",
                    &[text(&format!("Unknown {n}")), Py::Float(now), Py::Float(now)],
                )?;
                ids.push((key.clone(), int(done.lastrowid)));
            }
            let id_of = |k: &Py| ids.iter().find(|(key, _)| key == k).map_or(k.clone(), |(_, v)| v.clone());
            let alive: Vec<Py> = db.dicts("SELECT id FROM voices", &[])?.iter().map(|r| at(r, "id").clone()).collect();
            let marks_rows: Vec<Vec<Py>> = mark.iter().map(|i| vec![i.clone()]).collect();
            db.executemany("UPDATE speakers SET grouped = 1 WHERE id = ?", &marks_rows)?;
            let assign_rows: Vec<Vec<Py>> = assign
                .iter()
                .filter(|(_, k)| alive.contains(&id_of(k)))
                .map(|(sid, k)| vec![id_of(k), sid.clone()])
                .collect();
            // "Unknown N" isn't a name: recordings whose speakers only got one of those keep the time their names
            // last changed (a trigger sets it), so the page doesn't say their files have old names
            let named: Vec<Py> = db
                .dicts("SELECT id FROM voices WHERE COALESCE(auto, 0) = 0", &[])?
                .iter()
                .map(|r| at(r, "id").clone())
                .collect();
            let mut only_auto: Vec<(Py, bool)> = Vec::new();
            for (sid, k) in &assign {
                let Some(sp) = todo.iter().find(|sp| at(sp, "id") == sid) else {
                    continue;
                };
                let auto = !named.contains(&id_of(k));
                match only_auto.iter_mut().find(|(m, _)| m == at(sp, "media_id")) {
                    Some((_, all)) => *all &= auto,
                    None => only_auto.push((at(sp, "media_id").clone(), auto)),
                }
            }
            let mut before: Vec<Vec<Py>> = Vec::new();
            for (media, _) in only_auto.iter().filter(|(_, auto)| *auto) {
                if let Some(r) = db.one("SELECT names_at FROM results WHERE media_id = ?", std::slice::from_ref(media))? {
                    before.push(vec![at(&r, "names_at").clone(), media.clone()]);
                }
            }
            db.executemany("UPDATE speakers SET voice_id = ?, grouped = 1 WHERE id = ?", &assign_rows)?;
            db.executemany("UPDATE results SET names_at = ? WHERE media_id = ?", &before)?;
            let print_rows: Vec<Vec<Py>> = prints
                .iter()
                .filter(|(k, _, _)| alive.contains(&id_of(k)))
                .map(|(k, b, model)| vec![Py::Bytes(b.clone()), model.clone(), Py::Float(now), id_of(k)])
                .collect();
            db.executemany("UPDATE voices SET centroid = ?, model = ?, updated = ? WHERE id = ?", &print_rows)?;
            db.commit()?;
            Ok(out(linked, new_n, short))
        })
    }
}

/// `_policies_follow`: a merged voice's place in collections' voice rules goes to the voice it was
/// merged into.
fn policies_follow(db: &mut Db, gone: &Py, into: &Py) -> Result<()> {
    let found = db.dicts(
        "SELECT id, voice_policy FROM collections WHERE voice_policy LIKE ?",
        &[text(&format!("%{}%", gone.to_str()))],
    )?;
    for c in found {
        let Ok(p) = loads(at(&c, "voice_policy")) else {
            continue;
        };
        let Py::Dict(mut p) = p else {
            return Err(fusion_config::py::attribute_error(&p, "get"));
        };
        let chosen_raw = p.get_str("chosen").cloned().unwrap_or(Py::None);
        let chosen_list = if chosen_raw.truthy() {
            fusion_config::py::iterate(&chosen_raw)?
        } else {
            Vec::new()
        };
        let chosen: Vec<Py> = chosen_list
            .iter()
            .map(|v| if v == gone { into.clone() } else { v.clone() })
            .collect();
        if Py::List(chosen.clone()) != Py::List(chosen_list) {
            let mut unique: Vec<Py> = Vec::new();
            for v in chosen {
                fusion_config::py::hashable(&v)?;
                if !unique.contains(&v) {
                    unique.push(v);
                }
            }
            p.insert(text("chosen"), Py::List(unique));
            let json = pycompat::json_dumps(&Py::Dict(p), true)
                .map_err(|e| PyError::parse(&e, "TypeError"))?;
            db.execute(
                "UPDATE collections SET voice_policy = ? WHERE id = ?",
                &[text(&json), at(&c, "id").clone()],
            )?;
        }
    }
    Ok(())
}
