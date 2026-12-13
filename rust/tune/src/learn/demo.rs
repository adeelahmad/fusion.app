//! Invented data for the learning loop (ADR-103): face prints of six invented people, and answers to pairs of them
//! as the truth says, so a home with no faces of its own (the demo home, the tests) can show the loop learning.
//!
//! The prints are numbers, not faces: every one sits near its person's centre, pushed along a shared "light"
//! direction that makes two people's faces under the same light look alike to the model as it is. An adapter can learn
//! to look past the light, which is what the loop shows. Their pictures are invented resources with no file (the
//! Same or not? page shows them without a picture). Nothing here touches a home that already has faces.

use std::collections::HashMap;
use std::path::Path;

use fusion_catalogue::Store;
use fusion_config::Result;
use pycompat::Py;
use serde_json::{Value, json};

use crate::same::{self, Answer, Kind};
use crate::store::{blob, in_txn, now, value_error};

/// The model name the invented prints carry (never one a real face model gives, so they are never compared with real
/// prints).
pub const MODEL: &str = "demo-face-print";
/// Numbers in an invented print.
pub const DIM: usize = 32;
/// How far the light pushes a face, the noise on each, and how far apart people's centres are: chosen so the model as
/// it is mixes up some faces in the pairs the page asks about (held-out AUC about 0.85) and an adapter trained on 100
/// answers doesn't (about 1.0).
pub const LIGHT: f32 = 0.6;
pub const NOISE: f32 = 0.8;
pub const SPREAD: f32 = 1.0;

/// The faces table as the faces extension makes it (rust/steps faces.rs, v1), for a home that has none yet.
const FACE_PRINTS: &str = r#"
CREATE TABLE IF NOT EXISTS face_prints (
  id INTEGER PRIMARY KEY,
  resource_id INTEGER NOT NULL REFERENCES resources(id) ON DELETE CASCADE,
  face TEXT NOT NULL, derivative_id INTEGER, box TEXT, quality TEXT,
  model TEXT NOT NULL, emb BLOB NOT NULL,
  voice_id INTEGER REFERENCES voices(id) ON DELETE SET NULL,
  how TEXT, score REAL, example INTEGER NOT NULL DEFAULT 0, grp INTEGER,
  created REAL, updated REAL,
  UNIQUE(resource_id, face, model));
CREATE INDEX IF NOT EXISTS face_prints_voice ON face_prints(voice_id);
CREATE INDEX IF NOT EXISTS face_prints_grp ON face_prints(grp);
"#;

fn unit(mut v: Vec<f32>) -> Vec<f32> {
    let n = v.iter().map(|x| x * x).sum::<f32>().sqrt().max(1e-12);
    v.iter_mut().for_each(|x| *x /= n);
    v
}

/// Who each invented face print is: print id -> person (0..people).
pub type Truth = HashMap<i64, usize>;

/// `people` invented people, `per` faces each, one invented picture a face: their prints put in, and who is who.
/// The first two people are named on their first two faces (with the home's first two people, when it has them).
pub fn invent_faces(st: &Store, people: usize, per: usize, seed: u64) -> Result<Truth> {
    invent_faces_lit(st, people, per, seed, LIGHT, NOISE)
}

/// [`invent_faces`] with the light and noise given.
pub fn invent_faces_lit(
    st: &Store,
    people: usize,
    per: usize,
    seed: u64,
    light_by: f32,
    noise: f32,
) -> Result<Truth> {
    fusion_resources::schema::ensure(st)?;
    let mut rng = fastrand::Rng::with_seed(seed);
    let centres: Vec<Vec<f32>> = (0..people)
        .map(|_| (0..DIM).map(|_| SPREAD * (rng.f32() - 0.5)).collect())
        .collect();
    let light: Vec<f32> = (0..DIM).map(|_| rng.f32() - 0.5).collect();
    let named: Vec<i64> = if same::has_table(st, "voices")? {
        st.with(|db| db.all("SELECT id FROM voices ORDER BY id LIMIT 2", &[]))?
            .iter()
            .filter_map(|r| r.values.first().and_then(fusion_catalogue::store::as_i64))
            .collect()
    } else {
        Vec::new()
    };
    let mut truth = Truth::new();
    in_txn(st, |db| {
        db.executescript(FACE_PRINTS)?;
        for (p, centre) in centres.iter().enumerate().take(people) {
            for k in 0..per {
                let lit = if k % 2 == 0 { light_by } else { -light_by };
                let v: Vec<f32> = (0..DIM)
                    .map(|d| centre[d] + lit * light[d] + noise * (rng.f32() - 0.5))
                    .collect();
                db.execute(
                    "INSERT INTO resources(uid, kind, origin, name, first_seen, updated) \
                     VALUES (?, 'image', 'imported', ?, ?, ?)",
                    &[
                        Py::Str(format!("{:016x}", rng.u64(..))),
                        Py::Str(format!("invented-face-{}-{}.jpg", p + 1, k + 1)),
                        Py::Float(now()),
                        Py::Float(now()),
                    ],
                )?;
                let rid = db
                    .first("SELECT last_insert_rowid()", &[])?
                    .and_then(|r| r.values.first().and_then(fusion_catalogue::store::as_i64))
                    .unwrap_or(0);
                let (voice, how) = match (named.get(p), k) {
                    (Some(v), 0 | 1) => (Py::Int((*v).into()), Py::Str("named".into())),
                    _ => (Py::None, Py::None),
                };
                db.execute(
                    "INSERT INTO face_prints(resource_id, face, model, emb, voice_id, how, created, updated) \
                     VALUES (?, 'face=000', ?, ?, ?, ?, ?, ?)",
                    &[
                        Py::Int(rid.into()),
                        Py::Str(MODEL.into()),
                        Py::Bytes(blob(&unit(v))),
                        voice,
                        how,
                        Py::Float(now()),
                        Py::Float(now()),
                    ],
                )?;
                let id = db
                    .first("SELECT last_insert_rowid()", &[])?
                    .and_then(|r| r.values.first().and_then(fusion_catalogue::store::as_i64))
                    .unwrap_or(0);
                truth.insert(id, p);
            }
        }
        Ok(())
    })?;
    Ok(truth)
}

/// Whether two sides (`f12`, `f40`) are one person, as the truth says (None: a side it doesn't know).
pub fn same_person(truth: &Truth, a: &str, b: &str) -> Option<bool> {
    let p = |r: &str| {
        r.strip_prefix('f')?
            .parse::<i64>()
            .ok()
            .and_then(|id| truth.get(&id).copied())
    };
    Some(p(a)? == p(b)?)
}

/// `n` more pairs picked as the Same or not? page picks them (through the adapter in use, if any): their ids.
pub fn pick(st: &Store, kind: Kind, n: usize, seed: u64) -> Result<Vec<i64>> {
    let mut rng = fastrand::Rng::with_seed(seed);
    let (base, items) = same::items(st, kind, &mut rng)?;
    if items.len() < 2 {
        return Ok(Vec::new());
    }
    let adapter = fusion_reads::rag::view(&base);
    let seen: Vec<Vec<f32>> = items
        .iter()
        .map(|x| match &adapter {
            Some(a) => a.apply(&x.vec).unwrap_or_else(|| x.vec.clone()),
            None => x.vec.clone(),
        })
        .collect();
    let threshold = same::threshold(st, kind, &base)?;
    let asked = same::asked(st, kind)?;
    let picked = same::pick(kind, &items, &seen, &asked, n, threshold, &mut rng);
    same::put_picked(
        st,
        kind,
        &base,
        adapter.as_ref().map_or("", |a| a.name.as_str()),
        &items,
        &picked,
    )
}

/// The waiting pairs answered by `judge` (true: the same; None: left waiting), at most `n`: how many were answered.
pub fn answer_waiting(
    st: &Store,
    kind: Kind,
    n: usize,
    judge: &dyn Fn(&str, &str) -> Option<bool>,
) -> Result<usize> {
    let waiting = same::pairs(st, kind, false, 100_000)?;
    let mut done = 0usize;
    for p in waiting {
        if done >= n {
            break;
        }
        let (Some(id), Some(a), Some(b)) = (
            p.get("id").and_then(Value::as_i64),
            p.pointer("/a/ref").and_then(Value::as_str),
            p.pointer("/b/ref").and_then(Value::as_str),
        ) else {
            continue;
        };
        let Some(yes) = judge(a, b) else { continue };
        same::answer(
            st,
            id,
            Some(if yes { Answer::Same } else { Answer::NotSame }),
            "demo",
        )?;
        done += 1;
    }
    Ok(done)
}

/// A kind given invented prints and answers, for a home with no prints of it (refused otherwise): what was put in.
pub fn seed_kind(st: &Store, kind: Kind) -> Result<Value> {
    if kind != Kind::Face {
        return Err(value_error(
            "invented data is made for faces only: voices and pictures learn from your own recordings and pictures",
        ));
    }
    if same::has_table(st, "face_prints")? {
        let real = st
            .with(|db| {
                db.first(
                    "SELECT COUNT(*) FROM face_prints WHERE model != ?",
                    &[Py::Str(MODEL.into())],
                )
            })?
            .and_then(|r| r.values.first().and_then(fusion_catalogue::store::as_i64))
            .unwrap_or(0);
        let invented = st
            .with(|db| {
                db.first(
                    "SELECT COUNT(*) FROM face_prints WHERE model = ?",
                    &[Py::Str(MODEL.into())],
                )
            })?
            .and_then(|r| r.values.first().and_then(fusion_catalogue::store::as_i64))
            .unwrap_or(0);
        if real > 0 || invented > 0 {
            return Err(value_error(
                "this home already has faces: invented ones are only put in a home with none (the demo home)",
            ));
        }
    }
    let truth = invent_faces(st, 6, 8, 7)?;
    let picked = pick(st, kind, 250, 11)?;
    let answered = answer_waiting(st, kind, 100, &|a, b| same_person(&truth, a, b))?;
    Ok(json!({
        "kind": kind.name(), "people": 6, "faces": truth.len(), "pairs": picked.len(), "answered": answered,
        "model": MODEL, "note": "invented prints and answers, for showing the learning loop",
    }))
}

/// The demo home's seeder (the app's `demo::SEEDERS`): invented faces and answers in the home's catalogue, when it
/// has no faces yet; nothing otherwise.
pub fn seed(home: &Path) -> Result<()> {
    let db = home.join("pytts.db");
    let st = Store::new(&db.to_string_lossy())?.open()?;
    let out = match seed_kind(&st, Kind::Face) {
        Ok(_) => Ok(()),
        Err(e) if e.message.starts_with("this home already has faces") => Ok(()),
        Err(e) => Err(e),
    };
    let _ = st.close();
    out
}
