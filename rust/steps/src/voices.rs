//! The voice index as nodes (ADR-066). Voices are already indexed for recordings the watcher transcribes: each
//! recording's speakers keep their voiceprint (`speakers.centroid`) and the people are the `voices` they are named
//! as. Flows that find speakers with their own nodes (`voice.prints`) keep theirs here, beside them, without touching
//! the watcher's rows:
//!
//! - the catalogue extension `fusion_voices`: `voice_prints`, one voiceprint per speaker of a resource, with the
//!   person it was taken for (a `voices` row: people are the hub) and how alike;
//! - `voice.index` (extract): a resource's speakers' voiceprints kept, each named after the closest person when it is
//!   close enough (the transcription's own `group_sim`, else 0.70);
//! - `voice.search` (query): the recordings, resources and people whose voices are most like these voiceprints, or
//!   like a person's voice.

use std::sync::Arc;

use fusion_catalogue::Store;
use fusion_catalogue::extend::{Column, Extension, Schema, Step as SchemaStep};
use fusion_catalogue::vec as v;
use fusion_config::{PyError, Result};
use fusion_flow::step::{Class, Inputs, Step, StepCtx, StepOutputs, StepSpec};
use fusion_flow::{Port, PortType, Role, StepError};
use fusion_reads::db;
use pycompat::Py;
use serde_json::{Value, json};

use crate::app_of;
use crate::meta::blocking;

// ------------------------------------------------------------------------------------------------ the extension

pub const KEY: &str = "fusion_voices";

const V1: &str = r#"
CREATE TABLE IF NOT EXISTS voice_prints (
  id INTEGER PRIMARY KEY,
  resource_id INTEGER NOT NULL REFERENCES resources(id) ON DELETE CASCADE,
  speaker TEXT NOT NULL,              -- the label the node gave (S1, S2, ...)
  model TEXT NOT NULL,                -- prints of another model are never compared
  emb BLOB NOT NULL,                  -- the voiceprint: float16, as speakers.centroid keeps it
  seconds REAL,                       -- how long they speak
  voice_id INTEGER REFERENCES voices(id) ON DELETE SET NULL,  -- the person
  score REAL,                         -- how alike to the person's voice
  created REAL, updated REAL,
  UNIQUE(resource_id, speaker, model));
CREATE INDEX IF NOT EXISTS voice_prints_voice ON voice_prints(voice_id);
"#;

/// v2: "this speaker isn't this person", said on the person's Voices tab: never suggested for them again.
const V2: &str = r#"
CREATE TABLE IF NOT EXISTS speaker_rejects (
  speaker_id INTEGER NOT NULL REFERENCES speakers(id) ON DELETE CASCADE,
  voice_id INTEGER NOT NULL REFERENCES voices(id) ON DELETE CASCADE,  -- the person they aren't
  created REAL,
  PRIMARY KEY (speaker_id, voice_id));
"#;

/// v3: the same answers for the speakers workflows found: "isn't this person" for their prints, whether the person said
/// who it is themselves (a workflow run again keeps that), and a clip to listen to (their longest turn).
const V3: &str = r#"
CREATE TABLE IF NOT EXISTS voice_print_rejects (
  print_id INTEGER NOT NULL REFERENCES voice_prints(id) ON DELETE CASCADE,
  voice_id INTEGER NOT NULL REFERENCES voices(id) ON DELETE CASCADE,  -- the person they aren't
  created REAL,
  PRIMARY KEY (print_id, voice_id));
"#;

const STEPS: &[SchemaStep] = &[
    SchemaStep {
        version: 1,
        sql: V1,
        tolerate: false,
    },
    SchemaStep {
        version: 2,
        sql: V2,
        tolerate: false,
    },
    SchemaStep {
        version: 3,
        sql: V3,
        tolerate: false,
    },
];

const COLUMNS: &[Column] = &[
    (3, "voice_prints", "confirmed", "INTEGER"),
    (3, "voice_prints", "t0", "REAL"),
    (3, "voice_prints", "t1", "REAL"),
];

pub const SCHEMA: Schema = Schema {
    key: KEY,
    steps: STEPS,
    columns: COLUMNS,
};

pub const TABLES: [&str; 3] = ["voice_prints", "speaker_rejects", "voice_print_rejects"];

pub const EXTENSION: Extension = Extension {
    name: "fusion_voices",
    marker: KEY,
    ensure: ensure_for_salvage,
};

/// What the program does as it starts: salvage learns the extension. Touches no file.
pub fn register() {
    fusion_catalogue::extend::register(EXTENSION);
}

fn ensure_for_salvage(st: &Store) -> Result<()> {
    ensure(st).map(|_| ())
}

/// The table made (after fusion-resources', whose `resources` it points at): the version.
pub fn ensure(st: &Store) -> Result<i64> {
    fusion_resources::schema::ensure(st)?;
    Ok(SCHEMA.ensure(st)?.version)
}

/// When the settings don't say: as alike as a speaker must be to join a voice.
pub const NAME_AT: f64 = 0.70;

fn int(i: i64) -> Py {
    Py::Int(i.into())
}

fn text(s: &str) -> Py {
    Py::Str(s.into())
}

fn now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}

/// `v` at unit length (zeros stay zeros).
pub fn unit(v: &[f32]) -> Vec<f32> {
    let n = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if n > 0.0 {
        v.iter().map(|x| x / n).collect()
    } else {
        v.to_vec()
    }
}

/// How alike two voiceprints are (cosine; 0 when their lengths differ).
pub fn cosine(a: &[f32], b: &[f32]) -> f64 {
    if a.len() != b.len() || a.is_empty() {
        return 0.0;
    }
    let (a, b) = (unit(a), unit(b));
    f64::from(a.iter().zip(&b).map(|(x, y)| x * y).sum::<f32>())
}

/// A print's model as its row has it ("" when the row has none).
fn model_name(v: &Py) -> String {
    match v {
        Py::None => String::new(),
        m => m.to_str(),
    }
}

/// How alike two voiceprints of `model` are as voices are compared now: through the "same or not" adapter the owner
/// picked for that model (fusion-tune's `same`, ADR-082), else as they are.
pub fn alike_as(model: &str, a: &[f32], b: &[f32]) -> f64 {
    if a.len() != b.len() || fusion_reads::rag::view(model).is_none() {
        return cosine(a, b);
    }
    cosine(
        &fusion_reads::rag::viewed(model, unit(a)),
        &fusion_reads::rag::viewed(model, unit(b)),
    )
}

/// A voiceprint as a port carries it (`voice.prints`' `voiceprints`): `[{speaker, model, vector}]`.
#[derive(Clone, Debug, PartialEq)]
pub struct Print {
    pub speaker: String,
    pub model: String,
    pub vector: Vec<f32>,
}

/// The voiceprints in a port's value.
pub fn prints_of(v: Option<&Value>) -> Vec<Print> {
    v.and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|p| {
            let vector: Vec<f32> = p["vector"]
                .as_array()?
                .iter()
                .filter_map(Value::as_f64)
                .map(|x| x as f32)
                .collect();
            (!vector.is_empty()).then(|| Print {
                speaker: p["speaker"].as_str().unwrap_or("S1").to_string(),
                model: p["model"].as_str().unwrap_or_default().to_string(),
                vector,
            })
        })
        .collect()
}

/// Seconds each speaker speaks, from `voice.prints`' turns.
fn seconds_of(speakers: Option<&Value>, who: &str) -> Option<f64> {
    let turns = speakers?.get("turns")?.as_array()?;
    let s: f64 = turns
        .iter()
        .filter(|t| t["speaker"] == who)
        .map(|t| t["t1"].as_f64().unwrap_or(0.0) - t["t0"].as_f64().unwrap_or(0.0))
        .sum();
    (s > 0.0).then_some(s)
}

/// A clip of a speaker to listen to, from `voice.prints`' turns: the start of their longest one, at most
/// [`CLIP_SECONDS`].
fn clip_of(speakers: Option<&Value>, who: &str) -> Option<(f64, f64)> {
    speakers?
        .get("turns")?
        .as_array()?
        .iter()
        .filter(|t| t["speaker"] == who)
        .filter_map(|t| Some((t["t0"].as_f64()?, t["t1"].as_f64()?)))
        .filter(|(a, b)| b > a)
        .max_by(|x, y| (x.1 - x.0).total_cmp(&(y.1 - y.0)))
        .map(|(a, b)| (a, b.min(a + CLIP_SECONDS)))
}

/// A print kept again is still the same voice when it's at least this alike; under it, what the person said about the
/// old one (it's them, it isn't) no longer holds.
const SAME_VOICE: f64 = 0.9;

/// What a person said about the print `(rid, speaker, model)` before it's kept again as `now`: who they confirmed it
/// is, and who it isn't. Dropped when the voice under that label is another one now.
fn said_before(st: &Store, rid: i64, p: &Print) -> Result<(Option<i64>, Vec<i64>)> {
    let Some(r) = db::one(
        st,
        "SELECT id, emb, voice_id, confirmed FROM voice_prints WHERE resource_id = ? AND speaker = ? AND model = ?",
        &[int(rid), text(&p.speaker), text(&p.model)],
    )?
    else {
        return Ok((None, Vec::new()));
    };
    let id = db::at(&r, "id").clone();
    if !v::vec(db::at(&r, "emb")).is_ok_and(|old| cosine(&old, &p.vector) >= SAME_VOICE) {
        db::exec(
            st,
            "DELETE FROM voice_print_rejects WHERE print_id = ?",
            std::slice::from_ref(&id),
        )?;
        return Ok((None, Vec::new()));
    }
    let not = db::all(
        st,
        "SELECT voice_id FROM voice_print_rejects WHERE print_id = ?",
        &[id],
    )?
    .iter()
    .filter_map(|x| db::i(db::at(x, "voice_id")))
    .collect();
    let is = (db::i(db::at(&r, "confirmed")) == Some(1))
        .then(|| db::i(db::at(&r, "voice_id")))
        .flatten();
    Ok((is, not))
}

/// The named people with a voice of this length: (id, name, print).
fn people(st: &Store, dim: usize) -> Result<Vec<(i64, String, Vec<f32>)>> {
    Ok(db::all(
        st,
        "SELECT id, name, centroid FROM voices WHERE COALESCE(auto, 0) = 0 AND centroid IS NOT NULL",
        &[],
    )?
    .iter()
    .filter_map(|r| {
        let print = v::vec(db::at(r, "centroid")).ok()?;
        let id = db::i(db::at(r, "id"))?;
        (print.len() == dim).then(|| (id, db::at(r, "name").to_str(), print))
    })
    .collect())
}

/// One speaker indexed: (print id, speaker, the person it was named after, how alike).
pub type Indexed = (i64, String, Option<String>, Option<f64>);

/// Keeps a resource's voiceprints in the index, each named after the closest person at least `name_at` alike (one
/// person per resource once): what was kept, a speaker each `(print id, speaker, person, similarity)`. What the
/// person said themselves stands: a speaker they named keeps that name, and one they said isn't someone isn't named
/// after them. `clips`: where to listen to each, if known.
pub fn index(
    st: &Store,
    rid: i64,
    prints: &[Print],
    seconds: &[Option<f64>],
    clips: &[Option<(f64, f64)>],
    name_at: f64,
) -> Result<Vec<Indexed>> {
    ensure(st)?;
    let t = now();
    let mut out = Vec::new();
    let dim = prints.first().map_or(0, |p| p.vector.len());
    let ps = people(st, dim)?;
    let said: Vec<(Option<i64>, Vec<i64>)> = prints
        .iter()
        .map(|p| said_before(st, rid, p))
        .collect::<Result<_>>()?;
    // the people already said to be someone here are taken before any guess
    let mut taken: Vec<i64> = said.iter().filter_map(|(is, _)| *is).collect();
    for ((i, p), (is, not)) in prints.iter().enumerate().zip(&said) {
        let mut near = ps
            .iter()
            .map(|(id, name, print)| (cosine(&p.vector, print), *id, name.clone()));
        let best = match is {
            Some(is) => match near.find(|(_, id, _)| id == is) {
                Some(x) => Some(x),
                // someone with no voice of their own yet: the name alone
                None => name_of(st, *is)?.map(|n| (1.0, *is, n)),
            },
            None => near
                .filter(|(_, id, _)| !taken.contains(id) && !not.contains(id))
                .max_by(|a, b| a.0.total_cmp(&b.0))
                .filter(|(s, _, _)| *s >= name_at),
        };
        if let Some((_, id, _)) = &best {
            taken.push(*id);
        }
        let clip = clips.get(i).copied().flatten();
        let f64s: Vec<f64> = unit(&p.vector).iter().map(|x| f64::from(*x)).collect();
        db::exec(
            st,
            "INSERT INTO voice_prints(resource_id, speaker, model, emb, seconds, voice_id, score, created, updated, \
             confirmed, t0, t1) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) ON CONFLICT(resource_id, speaker, model) \
             DO UPDATE SET emb = excluded.emb, seconds = excluded.seconds, voice_id = excluded.voice_id, score = \
             excluded.score, updated = excluded.updated, confirmed = excluded.confirmed, t0 = excluded.t0, t1 = \
             excluded.t1",
            &[
                int(rid),
                text(&p.speaker),
                text(&p.model),
                Py::Bytes(v::blob(&f64s)),
                seconds
                    .get(i)
                    .copied()
                    .flatten()
                    .map_or(Py::None, Py::Float),
                best.as_ref().map_or(Py::None, |b| int(b.1)),
                best.as_ref().map_or(Py::None, |b| Py::Float(b.0)),
                Py::Float(t),
                Py::Float(t),
                int(i64::from(is.is_some() && best.is_some())),
                clip.map_or(Py::None, |c| Py::Float(c.0)),
                clip.map_or(Py::None, |c| Py::Float(c.1)),
            ],
        )?;
        let id = db::i(&db::scalar(
            st,
            "SELECT id FROM voice_prints WHERE resource_id = ? AND speaker = ? AND model = ?",
            &[int(rid), text(&p.speaker), text(&p.model)],
        )?)
        .unwrap_or(0);
        out.push((
            id,
            p.speaker.clone(),
            best.as_ref().map(|b| b.2.clone()),
            best.map(|b| b.0),
        ));
    }
    // speakers an earlier run found and this one didn't, unless someone said whose voice it is or isn't
    if let Some(p) = prints.first() {
        let mut args = vec![int(rid), text(&p.model)];
        args.extend(out.iter().map(|(id, ..)| int(*id)));
        db::exec(
            st,
            &format!(
                "DELETE FROM voice_prints WHERE resource_id = ? AND model = ? AND id NOT IN ({}) AND \
                 COALESCE(confirmed, 0) = 0 AND NOT EXISTS (SELECT 1 FROM voice_print_rejects r WHERE r.print_id = \
                 voice_prints.id)",
                vec!["?"; out.len()].join(", ")
            ),
            &args,
        )?;
    }
    db::commit(st)?;
    Ok(out)
}

fn name_of(st: &Store, voice: i64) -> Result<Option<String>> {
    Ok(
        db::one(st, "SELECT name FROM voices WHERE id = ?", &[int(voice)])?
            .map(|r| db::at(&r, "name").to_str()),
    )
}

/// A person's voiceprint (their voice's), if they have one.
pub fn person_print(st: &Store, name: &str) -> Result<Option<Vec<f32>>> {
    Ok(db::one(
        st,
        "SELECT centroid FROM voices WHERE name = ? COLLATE NOCASE AND centroid IS NOT NULL ORDER BY COALESCE(auto, 0) LIMIT 1",
        &[text(name.trim())],
    )?
    .and_then(|r| v::vec(db::at(&r, "centroid")).ok()))
}

/// What sounds most like `q`, at least `min` alike, most alike first: the people (`person`), the recordings' speakers
/// (`recording`) and the speakers flows indexed (`resource`).
pub fn search(
    st: &Store,
    q: &[f32],
    min: f64,
    limit: usize,
    people_too: bool,
) -> Result<Vec<Value>> {
    let mut found: Vec<(f64, Value)> = Vec::new();
    let dim = q.len();
    // compared through the "same or not" adapter in use for the prints' model (fusion-tune's `same`), if any
    let mut qs: std::collections::HashMap<String, Vec<f32>> = std::collections::HashMap::new();
    let mut alike = |model: &Py, print: &[f32]| -> f64 {
        let m = model_name(model);
        if fusion_reads::rag::view(&m).is_none() {
            return cosine(q, print);
        }
        let qv = qs
            .entry(m.clone())
            .or_insert_with(|| fusion_reads::rag::viewed(&m, unit(q)))
            .clone();
        cosine(&qv, &fusion_reads::rag::viewed(&m, unit(print)))
    };
    if people_too {
        for r in db::all(
            st,
            "SELECT id, name, COALESCE(auto, 0) AS auto, centroid, model FROM voices WHERE centroid IS NOT NULL",
            &[],
        )? {
            let Ok(print) = v::vec(db::at(&r, "centroid")) else {
                continue;
            };
            let s = alike(db::at(&r, "model"), &print);
            if print.len() == dim && s >= min {
                found.push((
                    s,
                    json!({"kind": "person", "person": db::at(&r, "name").to_str(),
                    "named": db::i(db::at(&r, "auto")) == Some(0)}),
                ));
            }
        }
    }
    for r in db::all(
        st,
        "SELECT sp.media_id, sp.label, sp.seconds, sp.centroid, sp.model, v.name AS person FROM speakers sp \
         LEFT JOIN voices v ON v.id = sp.voice_id WHERE sp.centroid IS NOT NULL",
        &[],
    )? {
        let Ok(print) = v::vec(db::at(&r, "centroid")) else {
            continue;
        };
        let s = alike(db::at(&r, "model"), &print);
        if print.len() == dim && s >= min {
            let mid = db::i(db::at(&r, "media_id")).unwrap_or(0);
            found.push((s, json!({"kind": "recording", "ref": format!("m{mid}"), "speaker": db::at(&r, "label").to_str(),
                "seconds": fusion_reads::py::number(db::at(&r, "seconds")),
                "person": match db::at(&r, "person") { Py::None => Value::Null, p => Value::String(p.to_str()) }})));
        }
    }
    if SCHEMA.present(st)? {
        for r in db::all(
            st,
            "SELECT vp.resource_id, vp.speaker, vp.seconds, vp.emb, vp.model, v.name AS person FROM voice_prints vp \
             LEFT JOIN voices v ON v.id = vp.voice_id",
            &[],
        )? {
            let Ok(print) = v::vec(db::at(&r, "emb")) else {
                continue;
            };
            let s = alike(db::at(&r, "model"), &print);
            if print.len() == dim && s >= min {
                let rid = db::i(db::at(&r, "resource_id")).unwrap_or(0);
                found.push((s, json!({"kind": "resource", "ref": format!("x{rid}"), "speaker": db::at(&r, "speaker").to_str(),
                    "seconds": fusion_reads::py::number(db::at(&r, "seconds")),
                    "person": match db::at(&r, "person") { Py::None => Value::Null, p => Value::String(p.to_str()) }})));
            }
        }
    }
    found.sort_by(|a, b| b.0.total_cmp(&a.0));
    Ok(found
        .into_iter()
        .take(limit)
        .map(|(s, mut x)| {
            x["similarity"] = json!((s * 1000.0).round() / 1000.0);
            x
        })
        .collect())
}

// ------------------------------------------------------------------------------------------------ a person's voices

/// When the caller doesn't say: as alike as a recording's speaker must be to be suggested for a person (the unnamed
/// speakers' own suggestions use the same).
pub const SUGGEST_AT: f64 = 0.45;

/// A clip no longer than this (seconds) is enough to tell a voice.
const CLIP_SECONDS: f64 = 8.0;

/// The person called `name`: their `voices` id (a named person before an unnamed voice of the same name).
fn voice_of(st: &Store, name: &str) -> Result<Option<i64>> {
    Ok(db::one(
        st,
        "SELECT id FROM voices WHERE name = ? COLLATE NOCASE ORDER BY COALESCE(auto, 0) LIMIT 1",
        &[text(name.trim())],
    )?
    .and_then(|r| db::i(db::at(&r, "id"))))
}

/// A short clip of a speaker to listen to: their longest turn in the recording, from its start, at most
/// [`CLIP_SECONDS`]; else their first voiceprint window. `(t0, t1)`.
pub fn clip(st: &Store, media_id: i64, label: &str, speaker_id: i64) -> Result<Option<(f64, f64)>> {
    let num = |r: &pycompat::Dict, k: &str| fusion_reads::py::number(db::at(r, k));
    let row = db::one(
        st,
        "SELECT t0, t1 FROM turns WHERE media_id = ? AND label = ? AND t1 > t0 ORDER BY (t1 - t0) DESC, t0 LIMIT 1",
        &[int(media_id), text(label)],
    )?;
    let row = match row {
        Some(r) => Some(r),
        None => db::one(
            st,
            "SELECT t0, t1 FROM windows WHERE speaker_id = ? ORDER BY t0 LIMIT 1",
            &[int(speaker_id)],
        )?,
    };
    Ok(row.and_then(|r| {
        let t0 = num(&r, "t0")?;
        let t1 = num(&r, "t1").unwrap_or(t0 + CLIP_SECONDS);
        Some((t0, t1.min(t0 + CLIP_SECONDS).max(t0)))
    }))
}

fn speaker_json(st: &Store, r: &pycompat::Dict) -> Result<Value> {
    let id = db::i(db::at(r, "id")).unwrap_or(0);
    let media = db::i(db::at(r, "media_id")).unwrap_or(0);
    let label = db::at(r, "label").to_str();
    let file = db::at(r, "file").to_str();
    let c = clip(st, media, &label, id)?;
    Ok(json!({
        "id": id,
        "media_id": media,
        "file": file,
        "duration": fusion_reads::py::number(db::at(r, "duration")),
        "dated": fusion_reads::py::number(db::at(r, "dated")),
        "label": label,
        "seconds": fusion_reads::py::number(db::at(r, "seconds")),
        "person": match db::at(r, "person") { Py::None => Value::Null, p => Value::String(p.to_str()) },
        "named": db::i(db::at(r, "auto")) == Some(0),
        "clip": c.map(|(a, b)| json!({"t0": a, "t1": b})),
    }))
}

const SPEAKER_COLS: &str = "sp.id, sp.media_id, sp.label, sp.seconds, sp.centroid, sp.model, m.duration, \
                            m.dated, m.name AS file, v.name AS person, COALESCE(v.auto, 0) AS auto";

/// The speakers workflows found (`voice.index`) that may be suggested for the person `vid`: not theirs, not said not to
/// be them, and not the sound of a recording whose own speakers are suggested already.
fn found_by_flows(st: &Store, vid: i64) -> Result<Vec<pycompat::Dict>> {
    db::all(
        st,
        "SELECT vp.id, vp.resource_id, vp.speaker AS label, vp.seconds, vp.emb AS centroid, vp.model, vp.t0, vp.t1, \
         r.name AS file, r.dated, v.name AS person, COALESCE(v.auto, 0) AS auto \
         FROM voice_prints vp JOIN resources r ON r.id = vp.resource_id LEFT JOIN voices v ON v.id = vp.voice_id \
         WHERE (vp.voice_id IS NULL OR vp.voice_id != ?1) \
         AND vp.id NOT IN (SELECT print_id FROM voice_print_rejects WHERE voice_id = ?1) \
         AND (r.media_id IS NULL OR NOT EXISTS (SELECT 1 FROM speakers sp WHERE sp.media_id = r.media_id AND \
         sp.centroid IS NOT NULL))",
        &[int(vid)],
    )
}

fn print_json(r: &pycompat::Dict) -> Value {
    let num = |k: &str| fusion_reads::py::number(db::at(r, k));
    json!({
        "print": db::i(db::at(r, "id")),
        "ref": format!("x{}", db::i(db::at(r, "resource_id")).unwrap_or(0)),
        "file": match db::at(r, "file") { Py::None => Value::Null, n => Value::String(n.to_str()) },
        "dated": num("dated"),
        "label": db::at(r, "label").to_str(),
        "seconds": num("seconds"),
        "person": match db::at(r, "person") { Py::None => Value::Null, p => Value::String(p.to_str()) },
        "named": db::i(db::at(r, "auto")) == Some(0),
        "clip": num("t0").zip(num("t1")).map(|(a, b)| json!({"t0": a, "t1": b})),
    })
}

/// The speakers whose voices sound most like this person's, and aren't theirs: unnamed speakers and other people's, in
/// the recordings (`id`, `media_id`) and in the files workflows listened to (`print`, `ref`), at least `min` alike,
/// most alike first, each with a clip to listen to. A speaker said not to be them is never suggested again.
pub fn suggestions(st: &Store, name: &str, min: f64, limit: usize) -> Result<Value> {
    let Some(vid) = voice_of(st, name)? else {
        return Err(PyError::new(
            "LookupError",
            format!("no one is called {name}"),
        ));
    };
    let Some(q) = person_print(st, name)? else {
        return Ok(json!({"person": name.trim(), "suggestions": []}));
    };
    ensure(st)?;
    // music is left out (it has its own page), as the person's own list leaves it out
    let music = fusion_reads::audioclass::not_music("sp.media_id");
    let rows = db::all(
        st,
        &format!(
            "SELECT {SPEAKER_COLS} FROM speakers sp JOIN media m ON m.id = sp.media_id \
             LEFT JOIN voices v ON v.id = sp.voice_id \
             WHERE sp.centroid IS NOT NULL AND (sp.voice_id IS NULL OR sp.voice_id != ?) \
             AND sp.id NOT IN (SELECT speaker_id FROM speaker_rejects WHERE voice_id = ?) AND {music}"
        ),
        &[int(vid), int(vid)],
    )?;
    let prints = found_by_flows(st, vid)?;
    let mut scored: Vec<(f64, bool, &pycompat::Dict)> = rows
        .iter()
        .map(|r| (false, r))
        .chain(prints.iter().map(|r| (true, r)))
        .filter_map(|(flow, r)| {
            let p = v::vec(db::at(r, "centroid")).ok()?;
            (p.len() == q.len())
                .then(|| (alike_as(&model_name(db::at(r, "model")), &q, &p), flow, r))
        })
        .filter(|(s, _, _)| *s >= min)
        .collect();
    scored.sort_by(|a, b| b.0.total_cmp(&a.0));
    let mut out = Vec::new();
    for (s, flow, r) in scored.into_iter().take(limit) {
        let mut x = if flow {
            print_json(r)
        } else {
            speaker_json(st, r)?
        };
        x["similarity"] = json!((s * 1000.0).round() / 1000.0);
        out.push(x);
    }
    Ok(json!({"person": name.trim(), "suggestions": out}))
}

/// The voiceprints `prints` (found by workflows) are this person, said by the user: a workflow run again keeps it.
/// With `undo`, no longer: back to `was` (who Fusion took them for, not confirmed), or to nobody.
pub fn confirm(
    st: &Store,
    name: &str,
    prints: &[i64],
    undo: bool,
    was: Option<&str>,
) -> Result<Value> {
    let who = |n: &str| -> Result<i64> {
        voice_of(st, n)?.ok_or_else(|| PyError::new("LookupError", format!("no one is called {n}")))
    };
    let vid = who(name)?;
    let to = match (undo, was) {
        (false, _) => Some(vid),
        (true, Some(w)) => Some(who(w)?),
        (true, None) => None,
    };
    ensure(st)?;
    let t = now();
    let mut n = 0;
    for p in prints {
        // an undo touches only what is still theirs
        let mine = if undo { " AND voice_id = ?5" } else { "" };
        let mut args = vec![
            to.map_or(Py::None, int),
            int(i64::from(!undo)),
            Py::Float(t),
            int(*p),
        ];
        if undo {
            args.push(int(vid));
        }
        n += db::exec(
            st,
            &format!(
                "UPDATE voice_prints SET voice_id = ?1, confirmed = ?2, updated = ?3 WHERE id = ?4{mine}"
            ),
            &args,
        )?
        .rowcount;
        if !undo {
            db::exec(
                st,
                "DELETE FROM voice_print_rejects WHERE print_id = ? AND voice_id = ?",
                &[int(*p), int(vid)],
            )?;
        }
    }
    db::commit(st)?;
    Ok(json!({"person": name.trim(), "changed": n}))
}

/// A clip to listen to for each of this person's own speakers: `{clips: {speaker id: {t0, t1}}}`.
pub fn clips(st: &Store, name: &str) -> Result<Value> {
    let rows = db::all(
        st,
        "SELECT sp.id, sp.media_id, sp.label FROM speakers sp JOIN voices v ON v.id = sp.voice_id \
         WHERE v.name = ? COLLATE NOCASE",
        &[text(name.trim())],
    )?;
    let mut out = serde_json::Map::new();
    for r in &rows {
        let id = db::i(db::at(r, "id")).unwrap_or(0);
        let media = db::i(db::at(r, "media_id")).unwrap_or(0);
        if let Some((a, b)) = clip(st, media, &db::at(r, "label").to_str(), id)? {
            out.insert(id.to_string(), json!({"t0": a, "t1": b}));
        }
    }
    Ok(json!({"person": name.trim(), "clips": out}))
}

/// These speakers aren't this person: never suggested for them again (and, if they were theirs, theirs no longer).
pub fn reject(st: &Store, name: &str, ids: &[i64]) -> Result<Value> {
    let Some(vid) = voice_of(st, name)? else {
        return Err(PyError::new(
            "LookupError",
            format!("no one is called {name}"),
        ));
    };
    ensure(st)?;
    let t = now();
    let rows: Vec<Vec<Py>> = ids
        .iter()
        .map(|i| vec![int(*i), int(vid), Py::Float(t)])
        .collect();
    db::many(
        st,
        "INSERT OR IGNORE INTO speaker_rejects(speaker_id, voice_id, created) \
         SELECT ?1, ?2, ?3 WHERE EXISTS (SELECT 1 FROM speakers WHERE id = ?1)",
        &rows,
    )?;
    db::commit(st)?;
    Ok(json!({"person": name.trim(), "rejected": ids.len()}))
}

/// Takes back "isn't this person" for these speakers (an undo).
pub fn unreject(st: &Store, name: &str, ids: &[i64]) -> Result<Value> {
    let Some(vid) = voice_of(st, name)? else {
        return Err(PyError::new(
            "LookupError",
            format!("no one is called {name}"),
        ));
    };
    ensure(st)?;
    let rows: Vec<Vec<Py>> = ids.iter().map(|i| vec![int(*i), int(vid)]).collect();
    db::many(
        st,
        "DELETE FROM speaker_rejects WHERE speaker_id = ? AND voice_id = ?",
        &rows,
    )?;
    db::commit(st)?;
    Ok(json!({"person": name.trim(), "restored": ids.len()}))
}

/// The voiceprints `prints` (found by workflows) aren't this person: as [`reject`]. `back`: takes that back.
pub fn reject_prints(st: &Store, name: &str, prints: &[i64], back: bool) -> Result<()> {
    if prints.is_empty() {
        return Ok(());
    }
    let Some(vid) = voice_of(st, name)? else {
        return Err(PyError::new(
            "LookupError",
            format!("no one is called {name}"),
        ));
    };
    ensure(st)?;
    for p in prints {
        if back {
            db::exec(
                st,
                "DELETE FROM voice_print_rejects WHERE print_id = ? AND voice_id = ?",
                &[int(*p), int(vid)],
            )?;
            continue;
        }
        db::exec(
            st,
            "INSERT OR IGNORE INTO voice_print_rejects(print_id, voice_id, created) \
             SELECT ?1, ?2, ?3 WHERE EXISTS (SELECT 1 FROM voice_prints WHERE id = ?1)",
            &[int(*p), int(vid), Py::Float(now())],
        )?;
        db::exec(
            st,
            "UPDATE voice_prints SET voice_id = NULL, score = NULL, confirmed = 0 WHERE id = ? AND voice_id = ?",
            &[int(*p), int(vid)],
        )?;
    }
    db::commit(st)
}

// ------------------------------------------------------------------------------------------------ /api/voices/{name}/…

pub const ROUTES: [&str; 5] = [
    "GET /api/voices/{name}/suggestions",
    "GET /api/voices/{name}/clips",
    "POST /api/voices/{name}/reject",
    "POST /api/voices/{name}/unreject",
    "POST /api/voices/{name}/prints",
];

/// A route of these, answered; None for any other (`fusion_reads::api::Extra`).
pub fn route(
    api: &Arc<fusion_reads::api::Api>,
    route: &str,
    req: &fusion_reads::api::Request,
) -> Option<Result<fusion_reads::api::Reply>> {
    if !ROUTES.contains(&route) {
        return None;
    }
    Some(answer(api, route, req))
}

fn body_of(req: &fusion_reads::api::Request) -> Result<Value> {
    if req.body.is_empty() {
        return Ok(json!({}));
    }
    serde_json::from_slice(&req.body)
        .map_err(|e| PyError::new("ValueError", format!("the body isn't JSON: {e}")))
}

/// The body's `ids` (recordings' speakers) and `prints` (speakers workflows found): at least one of either.
fn ids_of(b: &Value) -> Result<(Vec<i64>, Vec<i64>)> {
    let list = |k: &str| -> Vec<i64> {
        b[k].as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_i64)
            .collect()
    };
    let (ids, prints) = (list("ids"), list("prints"));
    if ids.is_empty() && prints.is_empty() {
        return Err(PyError::new(
            "ValueError",
            "ids: the speakers, as a list of their ids (prints: the ones workflows found)",
        ));
    }
    Ok((ids, prints))
}

fn answer(
    api: &Arc<fusion_reads::api::Api>,
    route: &str,
    req: &fusion_reads::api::Request,
) -> Result<fusion_reads::api::Reply> {
    let st = api.store()?;
    let name = req.param("name").to_string();
    let v = match route {
        "GET /api/voices/{name}/suggestions" => {
            let min = match req.q("min") {
                Some(m) => m
                    .parse::<f64>()
                    .map_err(|_| PyError::new("ValueError", "min: a number from 0 to 1"))?,
                None => SUGGEST_AT,
            };
            let limit = req.int_query("limit", 24)?.clamp(1, 200) as usize;
            suggestions(&st, &name, min, limit)?
        }
        "GET /api/voices/{name}/clips" => clips(&st, &name)?,
        "POST /api/voices/{name}/reject" => {
            let (ids, prints) = ids_of(&body_of(req)?)?;
            reject_prints(&st, &name, &prints, false)?;
            let mut v = reject(&st, &name, &ids)?;
            v["rejected"] = json!(ids.len() + prints.len());
            v
        }
        "POST /api/voices/{name}/unreject" => {
            let (ids, prints) = ids_of(&body_of(req)?)?;
            reject_prints(&st, &name, &prints, true)?;
            let mut v = unreject(&st, &name, &ids)?;
            v["restored"] = json!(ids.len() + prints.len());
            v
        }
        "POST /api/voices/{name}/prints" => {
            let b = body_of(req)?;
            let (_, prints) = ids_of(&b)?;
            confirm(
                &st,
                &name,
                &prints,
                b["undo"].as_bool().unwrap_or(false),
                b["was"].as_str(),
            )?
        }
        _ => return Err(PyError::new("LookupError", route.to_string())),
    };
    Ok(fusion_reads::api::Reply::ok(
        fusion_resources::model::py_of_json(&v),
    ))
}

// ------------------------------------------------------------------------------------------------ the nodes

pub fn steps() -> Vec<Arc<dyn Step>> {
    vec![Arc::new(VoiceIndex::new()), Arc::new(VoiceSearch::new())]
}

fn the_store(ctx: &StepCtx<'_>, kind: &str) -> std::result::Result<(Arc<Store>, f64), StepError> {
    let app = app_of(ctx.env)
        .ok_or_else(|| StepError::permanent(format!("{kind} runs only in the app")))?;
    let group_sim = app
        .api
        .cfg()
        .ok()
        .and_then(|c| fusion_reads::py::number(c.get("group_sim")))
        .filter(|x| *x > 0.0 && *x <= 1.0)
        .unwrap_or(NAME_AT);
    let st = app
        .api
        .store()
        .map_err(|e| StepError::transient(e.to_string()))?;
    Ok((st, group_sim))
}

/// `voice.index`: a resource's voiceprints kept and named.
pub struct VoiceIndex {
    spec: StepSpec,
}

impl VoiceIndex {
    fn new() -> VoiceIndex {
        VoiceIndex {
            spec: StepSpec::new("voice.index", 1, Class::Cpu)
                .title("Index voices")
                .doc(
                    "Keeps each speaker's voiceprint (from Speakers) in the voice index, so Voice search finds them, \
                     and names each after the person whose voice is closest when it is close enough (the setting \
                     transcription groups speakers by, else 0.70; 0 here: that). Recordings the watcher \
                     transcribes are indexed already; this is for flows' own speakers.",
                )
                .group("take-in/people")
                .role(Role::Extract)
                .input(Port::new("voiceprints", PortType::Voiceprints).doc("from Speakers (voice.prints)"))
                .input(Port::new("speakers", PortType::Speakers).optional().doc("their turns, for how long each speaks"))
                .output(Port::new("entities", PortType::Entities).doc("the people found: [{name, type, speaker, similarity}]"))
                .output(Port::new("voices", PortType::Json).doc("[{print, speaker, person, similarity}]"))
                .params(json!({"type": "object", "properties": {
                    "name_at": {"type": "number", "minimum": 0, "maximum": 1, "default": 0, "title": "Name when at least this alike", "description": "0: the transcription's setting"}
                }}))
                .memo(false),
        }
    }
}

#[async_trait::async_trait]
impl Step for VoiceIndex {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(
        &self,
        ctx: StepCtx<'_>,
        inputs: Inputs,
    ) -> std::result::Result<StepOutputs, StepError> {
        let prints = prints_of(inputs.get("voiceprints"));
        if prints.is_empty() {
            return Ok(StepOutputs::default()
                .value("entities", json!([]))
                .value("voices", json!([])));
        }
        let (st, group_sim) = the_store(&ctx, "voice.index")?;
        let name_at = ctx.params["name_at"]
            .as_f64()
            .filter(|x| *x > 0.0)
            .unwrap_or(group_sim);
        let seconds: Vec<Option<f64>> = prints
            .iter()
            .map(|p| seconds_of(inputs.get("speakers"), &p.speaker))
            .collect();
        let clips: Vec<Option<(f64, f64)>> = prints
            .iter()
            .map(|p| clip_of(inputs.get("speakers"), &p.speaker))
            .collect();
        let rid = ctx.resource.id;
        let done = blocking(&ctx, move || {
            index(&st, rid, &prints, &seconds, &clips, name_at)
                .map_err(|e| StepError::transient(format!("voice prints: {e}")))
        })
        .await?;
        let entities: Vec<Value> = done
            .iter()
            .filter_map(|(_, sp, person, s)| {
                person
                    .as_ref()
                    .map(|n| json!({"name": n, "type": "person", "speaker": sp, "similarity": s}))
            })
            .collect();
        let voices: Vec<Value> = done
            .iter()
            .map(|(id, sp, person, s)| json!({"print": id, "speaker": sp, "person": person, "similarity": s}))
            .collect();
        Ok(StepOutputs::default()
            .value("entities", Value::Array(entities))
            .value("voices", Value::Array(voices)))
    }
}

/// `voice.search`: what sounds like these voices.
pub struct VoiceSearch {
    spec: StepSpec,
}

impl VoiceSearch {
    fn new() -> VoiceSearch {
        VoiceSearch {
            spec: StepSpec::new("voice.search", 1, Class::Cpu)
                .title("Voice search")
                .doc(
                    "Finds the voices most like these voiceprints (from Speakers), or like a person's voice (Who): \
                     the people, the recordings' speakers and the speakers flows indexed, with how alike (0 to 1), \
                     most alike first.",
                )
                .group("take-in/people")
                .role(Role::Query)
                .input(Port::new("voiceprints", PortType::Voiceprints).optional().doc("from Speakers (none: Who's voice)"))
                .input(Port::new("name", PortType::Text).optional().doc("whose voice (else the node's Who)"))
                .output(Port::new("matches", PortType::Json).doc("[{query, kind, ref, speaker, person, similarity}]"))
                .output(Port::new("people", PortType::Entities).doc("the people found: [{name, type, similarity}]"))
                .params(json!({"type": "object", "properties": {
                    "name": {"type": "string", "default": "", "title": "Who"},
                    "min_similarity": {"type": "number", "minimum": 0, "maximum": 1, "default": 0.6, "title": "At least this alike"},
                    "limit": {"type": "integer", "minimum": 1, "maximum": 1000, "default": 50, "title": "At most, for each voice"}
                }}))
                .memo(false),
        }
    }
}

#[async_trait::async_trait]
impl Step for VoiceSearch {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(
        &self,
        ctx: StepCtx<'_>,
        inputs: Inputs,
    ) -> std::result::Result<StepOutputs, StepError> {
        let (st, _) = the_store(&ctx, "voice.search")?;
        let prints = prints_of(inputs.get("voiceprints"));
        let who = inputs
            .get("name")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .or_else(|| ctx.params["name"].as_str())
            .unwrap_or_default()
            .trim()
            .to_string();
        if prints.is_empty() && who.is_empty() {
            return Err(
                StepError::permanent("give voiceprints (from Speakers) or say Who")
                    .with_kind("params"),
            );
        }
        let min = ctx.params["min_similarity"].as_f64().unwrap_or(0.6);
        let limit = ctx.params["limit"].as_u64().unwrap_or(50).clamp(1, 1000) as usize;
        let rid = ctx.resource.id;
        let matches = blocking(&ctx, move || {
            let e = |e: fusion_config::PyError| StepError::transient(e.to_string());
            let mut queries: Vec<(String, Vec<f32>)> =
                prints.into_iter().map(|p| (p.speaker, p.vector)).collect();
            if queries.is_empty() {
                let Some(v) = person_print(&st, &who).map_err(e)? else {
                    return Err(StepError::permanent(format!(
                        "{who} has no voice yet: name a speaker after them first"
                    ))
                    .with_kind("no voice"));
                };
                queries.push((who.clone(), v));
            }
            let mut out = Vec::new();
            for (q, vec) in queries {
                for mut m in search(&st, &vec, min, limit, true).map_err(e)? {
                    // (the resource's own speakers aren't news)
                    if m["ref"] == format!("x{rid}") {
                        continue;
                    }
                    m["query"] = json!(q);
                    out.push(m);
                }
            }
            Ok(out)
        })
        .await?;
        let mut people: Vec<Value> = Vec::new();
        for m in &matches {
            if let Some(p) = m["person"].as_str()
                && !people.iter().any(|x| x["name"] == p)
            {
                people.push(json!({"name": p, "type": "person", "similarity": m["similarity"]}));
            }
        }
        Ok(StepOutputs::default()
            .value("matches", Value::Array(matches))
            .value("people", Value::Array(people)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Voices are compared through the "same or not" adapter in use for their model (ADR-082), and as they are again
    /// once it's switched off; other models are untouched.
    #[test]
    fn compared_through_the_adapter_in_use() {
        let (a, b) = ([1.0f32, 0.0], [0.6f32, 0.8]);
        let model = "test-same-voice";
        assert!((alike_as(model, &a, &b) - 0.6).abs() < 1e-6);
        // an adapter that keeps only the first number: the two sound the same
        fusion_reads::rag::set_view(
            model,
            Some(Arc::new(fusion_reads::rag::Adapter {
                name: "voices-1".into(),
                dim: 2,
                weight: vec![1.0, 0.0, 0.0, 0.0],
            })),
        );
        assert!((alike_as(model, &a, &b) - 1.0).abs() < 1e-6);
        assert!((alike_as("another-model", &a, &b) - 0.6).abs() < 1e-6);
        assert_eq!(model_name(&Py::None), "");
        fusion_reads::rag::set_view(model, None);
        assert!((alike_as(model, &a, &b) - 0.6).abs() < 1e-6);
    }

    #[test]
    fn voiceprints_from_a_port() {
        let v = json!([{"speaker": "S1", "model": "campp", "vector": [1.0, 0.0]}, {"speaker": "S2", "vector": []}]);
        let p = prints_of(Some(&v));
        assert_eq!(p.len(), 1);
        assert_eq!((p[0].speaker.as_str(), p[0].vector.len()), ("S1", 2));
        assert!((cosine(&[1.0, 0.0], &[2.0, 0.0]) - 1.0).abs() < 1e-6);
        assert_eq!(cosine(&[1.0], &[1.0, 0.0]), 0.0);
        let turns = json!({"turns": [{"t0": 0, "t1": 2.5, "speaker": "S1"}, {"t0": 3, "t1": 4, "speaker": "S1"}]});
        assert_eq!(seconds_of(Some(&turns), "S1"), Some(3.5));
        assert_eq!(seconds_of(Some(&turns), "S2"), None);
    }
}
