//! Face recognition (P10 pass 2, ADR-049): who is in a picture, for the people the user names, and only once the user
//! turns it on (`<home>/faces.json`, off by default). People are the hub: a face is named with a person the voice side
//! already has (a `voices` row, which the graph's person entities point to), never a second identity system.
//!
//! - The catalogue extension `fusion_faces`: `face_prints` (one SFace print per face `image.faces` cropped, with the
//!   person it is, how, and its group of unnamed lookalikes) and `face_rejects` ("not this person").
//! - `faces.match` (extract): prints this picture's faces, names each one that is close enough to a person's examples
//!   (cosine 0.40; at 0.60 it becomes an example too), else puts it with its lookalikes; two faces in one picture are
//!   never the same person, and a face the user said isn't someone is never matched to them again.
//! - `search.face` (query): the pictures a person is in: their faces, and the pictures they were tagged in.
//! - `tagged_people` (ADR-069): the people an app or Takeout tagged in a picture (`meta.sidecar`), each linked to
//!   the person by name, so a tagged name and a named face or voice are one person.
//! - `/api/faces…`: the switch and thresholds, people and groups, a face's lookalikes; name, unname, merge, regroup and
//!   forget.

use std::path::Path;
use std::sync::Arc;

use fusion_catalogue::Store;
use fusion_catalogue::extend::{Column, Extension, Schema, Step as SchemaStep};
use fusion_config::{PyError, Result};
use fusion_flow::step::{Class, Inputs, NewFacts, Step, StepCtx, StepOutputs, StepSpec};
use fusion_flow::{FactSource, Port, PortType, Predicate, Role, StepError};
use fusion_images::faces;
use fusion_images::image;
use fusion_reads::api::{Api, Reply, Request};
use fusion_reads::db;
use fusion_resources::DerivedStore;
use fusion_resources::model::py_of_json;
use pycompat::Py;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::app_of;
use crate::meta::blocking;

// ------------------------------------------------------------------------------------------------ the extension

pub const KEY: &str = "fusion_faces";

const V1: &str = r#"
CREATE TABLE IF NOT EXISTS face_prints (
  id INTEGER PRIMARY KEY,
  resource_id INTEGER NOT NULL REFERENCES resources(id) ON DELETE CASCADE,
  face TEXT NOT NULL,                 -- the `face` derivative's key image.faces made (face=000)
  derivative_id INTEGER,              -- that derivative (its crop is the face's picture); no reference
  box TEXT,                           -- [x, y, w, h] in 0..1 of the picture
  quality TEXT,                       -- image.faces' quality and pose (JSON)
  model TEXT NOT NULL,                -- sface-2021dec: prints of another model are never compared
  emb BLOB NOT NULL,                  -- the print: little-endian f32, unit length
  voice_id INTEGER REFERENCES voices(id) ON DELETE SET NULL,  -- the person
  how TEXT,                           -- named (by the user) | matched (by Fusion)
  score REAL,                         -- the match's cosine similarity
  example INTEGER NOT NULL DEFAULT 0, -- 1: compared with new faces as the person's example
  grp INTEGER,                        -- unnamed lookalikes share a group
  created REAL, updated REAL,
  UNIQUE(resource_id, face, model));
CREATE INDEX IF NOT EXISTS face_prints_voice ON face_prints(voice_id);
CREATE INDEX IF NOT EXISTS face_prints_grp ON face_prints(grp);
CREATE TABLE IF NOT EXISTS face_rejects (
  print_id INTEGER NOT NULL REFERENCES face_prints(id) ON DELETE CASCADE,
  voice_id INTEGER NOT NULL REFERENCES voices(id) ON DELETE CASCADE,
  created REAL,
  PRIMARY KEY (print_id, voice_id));
"#;

/// v2 (ADR-069): the people a person or their app tagged in a picture (XMP face regions, Takeout's people),
/// linked to the same `voices` rows as faces and voices.
const V2: &str = r#"
CREATE TABLE IF NOT EXISTS tagged_people (
  resource_id INTEGER NOT NULL REFERENCES resources(id) ON DELETE CASCADE,
  voice_id INTEGER NOT NULL REFERENCES voices(id) ON DELETE CASCADE,  -- the person
  source TEXT NOT NULL,               -- who tagged them: sidecar (XMP, Takeout)
  name TEXT,                          -- the name as written
  created REAL,
  PRIMARY KEY (resource_id, voice_id, source));
CREATE INDEX IF NOT EXISTS tagged_people_voice ON tagged_people(voice_id);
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
];

const COLUMNS: &[Column] = &[];

pub const SCHEMA: Schema = Schema {
    key: KEY,
    steps: STEPS,
    columns: COLUMNS,
};

pub const TABLES: [&str; 3] = ["face_prints", "face_rejects", "tagged_people"];

pub const EXTENSION: Extension = Extension {
    name: "fusion_faces",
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

/// Whether the face index is there; creates nothing.
pub(crate) fn here(st: &Store) -> Result<bool> {
    SCHEMA.present(st)
}

/// The tables made (after fusion-resources', whose `resources` they point at): the version.
pub fn ensure(st: &Store) -> Result<i64> {
    fusion_resources::schema::ensure(st)?;
    Ok(SCHEMA.ensure(st)?.version)
}

// ------------------------------------------------------------------------------------------------ the switch

pub const FILE: &str = "faces.json";

/// `faces.json`: face recognition's switch and thresholds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FaceSettings {
    /// Off until the user turns it on: no face is printed or matched before.
    pub recognize: bool,
    pub name_at: f32,
    pub learn_at: f32,
    pub group_at: f32,
    /// The matching rules the faces were last matched by: 1 (nearest example, every face, before Dec 2026) or
    /// [`RULES`] (a person's closest examples, good faces only, ADR-091). A file without it is from before.
    #[serde(default = "old_rules")]
    pub rules: u32,
}

/// The matching rules in use (ADR-091): see [`FaceSettings::rules`].
pub const RULES: u32 = 2;

fn old_rules() -> u32 {
    1
}

impl Default for FaceSettings {
    fn default() -> FaceSettings {
        FaceSettings {
            recognize: false,
            name_at: faces::NAME_AT,
            learn_at: faces::LEARN_AT,
            group_at: faces::GROUP_AT,
            rules: RULES,
        }
    }
}

pub fn load(home: &Path) -> FaceSettings {
    std::fs::read_to_string(home.join(FILE))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

/// The settings with `changes` over them, checked, then written.
pub fn save(home: &Path, changes: &Value) -> std::result::Result<FaceSettings, String> {
    let mut v = serde_json::to_value(load(home)).map_err(|e| e.to_string())?;
    if let (Some(m), Some(c)) = (v.as_object_mut(), changes.as_object()) {
        for (k, x) in c {
            if !m.contains_key(k) {
                return Err(format!(
                    "{k}: not a face setting (recognize, name_at, learn_at, group_at, rules)"
                ));
            }
            m.insert(k.clone(), x.clone());
        }
    }
    let s: FaceSettings = serde_json::from_value(v).map_err(|e| format!("faces.json: {e}"))?;
    for (k, x) in [
        ("name_at", s.name_at),
        ("learn_at", s.learn_at),
        ("group_at", s.group_at),
    ] {
        if !(0.0..=1.0).contains(&x) {
            return Err(format!("{k}: a similarity from 0 to 1"));
        }
    }
    if s.learn_at < s.name_at {
        return Err("learn_at: at least name_at (an example must be a sure match)".into());
    }
    let text = serde_json::to_string_pretty(&s).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(home).map_err(|e| format!("{}: {e}", home.display()))?;
    let tmp = home.join(format!(".{FILE}.{}.tmp", std::process::id()));
    let done =
        std::fs::write(&tmp, text + "\n").and_then(|()| std::fs::rename(&tmp, home.join(FILE)));
    if let Err(e) = done {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("{}: {e}", home.join(FILE).display()));
    }
    Ok(s)
}

// ------------------------------------------------------------------------------------------------ the prints

fn now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}

fn blob(v: &[f32]) -> Py {
    Py::Bytes(v.iter().flat_map(|x| x.to_le_bytes()).collect())
}

fn floats(v: &Py) -> Vec<f32> {
    match v {
        Py::Bytes(b) => b
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| f32::from_le_bytes(*c))
            .collect(),
        _ => Vec::new(),
    }
}

/// A stored print as faces are compared now: through the "same or not" adapter in use for the face model, if the
/// owner picked one (fusion-tune's `same`), else as it is. The stored print never changes.
pub(crate) fn seen(v: &Py) -> Vec<f32> {
    fusion_reads::rag::viewed(faces::EMBED_MODEL_NAME, floats(v))
}

fn int(i: i64) -> Py {
    Py::Int(i.into())
}

fn text(s: &str) -> Py {
    Py::Str(s.into())
}

/// One face to print and match.
pub struct NewPrint {
    pub face: String,
    pub derivative_id: Option<i64>,
    pub r#box: Value,
    pub quality: Value,
    pub emb: Vec<f32>,
}

/// What matching one picture did, a face each: (print id, person's name or None, similarity, group).
pub type Matched = Vec<(i64, Option<String>, Option<f32>, Option<i64>)>;

/// The prints of one picture stored, then each named after the closest person (not one already taken in the picture,
/// not one the user said it isn't), else grouped with its closest unnamed lookalikes.
pub fn match_picture(
    st: &Store,
    resource_id: i64,
    new: &[NewPrint],
    s: &FaceSettings,
) -> Result<Matched> {
    index_picture(st, resource_id, new, s, true)
}

/// The keyframe a face is on (`t=000012.500` for `t=000012.500/face=000`), or "" for a picture's own faces.
pub fn frame_of(face: &str) -> &str {
    face.rsplit_once('/').map_or("", |(frame, _)| frame)
}

/// [`index_picture`] for each frame on its own: on a video's keyframes, two faces on one frame are never the same
/// person, but the same person is found on frame after frame (and grouped with their faces on the frames before).
/// A picture's faces are one frame.
pub fn index_frames(
    st: &Store,
    resource_id: i64,
    new: &[NewPrint],
    s: &FaceSettings,
    name_people: bool,
) -> Result<Matched> {
    let mut out = Vec::new();
    let mut start = 0;
    while start < new.len() {
        let frame = frame_of(&new[start].face);
        let end = new[start..]
            .iter()
            .position(|p| frame_of(&p.face) != frame)
            .map_or(new.len(), |n| start + n);
        out.extend(index_picture(
            st,
            resource_id,
            &new[start..end],
            s,
            name_people,
        )?);
        start = end;
    }
    Ok(out)
}

/// [`match_picture`], or with `name_people` false only kept and grouped (`face.index`): a face already someone's
/// stays theirs, the rest go with their lookalikes, and nobody is named.
pub fn index_picture(
    st: &Store,
    resource_id: i64,
    new: &[NewPrint],
    s: &FaceSettings,
    name_people: bool,
) -> Result<Matched> {
    ensure(st)?;
    let model = faces::EMBED_MODEL_NAME;
    let t = now();
    let mut ids = Vec::new();
    for p in new {
        db::exec(
            st,
            "INSERT INTO face_prints(resource_id, face, derivative_id, box, quality, model, emb, created, updated) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?) ON CONFLICT(resource_id, face, model) DO UPDATE SET \
             derivative_id = excluded.derivative_id, box = excluded.box, quality = excluded.quality, \
             emb = excluded.emb, updated = excluded.updated",
            &[
                int(resource_id),
                text(&p.face),
                p.derivative_id.map_or(Py::None, int),
                text(&p.r#box.to_string()),
                text(&p.quality.to_string()),
                text(model),
                blob(&p.emb),
                Py::Float(t),
                Py::Float(t),
            ],
        )?;
        let id = db::i(&db::scalar(
            st,
            "SELECT id FROM face_prints WHERE resource_id = ? AND face = ? AND model = ?",
            &[int(resource_id), text(&p.face), text(model)],
        )?)
        .ok_or_else(|| PyError::new("RuntimeError", "a face print wasn't stored"))?;
        ids.push(id);
    }
    // the people's examples and the unnamed groups, leaving out this picture's own prints
    let marks = db::marks(ids.len().max(1));
    let mut args = vec![text(model)];
    args.extend(ids.iter().map(|i| int(*i)));
    if ids.is_empty() {
        args.push(int(-1));
    }
    // a person's examples are their good faces only (a rough print sits close to many people's)
    let people: Vec<(i64, Vec<f32>)> = db::all(
        st,
        &format!(
            "SELECT voice_id, emb, quality FROM face_prints WHERE model = ? AND voice_id IS NOT NULL \
             AND example = 1 AND id NOT IN ({marks})"
        ),
        &args,
    )?
    .iter()
    .filter(|r| good(r))
    .filter_map(|r| Some((db::i(db::at(r, "voice_id"))?, seen(db::at(r, "emb")))))
    .collect();
    // each group of lookalikes by its mean print: a face joins the group it's like as a whole, not a chain of them
    let groups: Vec<(i64, Vec<f32>)> = {
        let mut members: std::collections::BTreeMap<i64, Vec<Vec<f32>>> =
            std::collections::BTreeMap::new();
        for r in db::all(
            st,
            &format!(
                "SELECT grp, emb, quality FROM face_prints WHERE model = ? AND voice_id IS NULL \
                 AND grp IS NOT NULL AND id NOT IN ({marks})"
            ),
            &args,
        )?
        .iter()
        .filter(|r| good(r))
        {
            if let Some(g) = db::i(db::at(r, "grp")) {
                members.entry(g).or_default().push(seen(db::at(r, "emb")));
            }
        }
        members
            .into_iter()
            .filter_map(|(g, prints)| Some((g, faces::mean(&prints)?)))
            .collect()
    };
    let mut next_group = db::i(&db::scalar(
        st,
        "SELECT COALESCE(MAX(grp), 0) + 1 FROM face_prints",
        &[],
    )?)
    .unwrap_or(1);
    let (mut taken, mut taken_groups) = (Vec::new(), Vec::new());
    let mut out = Vec::new();
    for (id, p) in ids.iter().zip(new) {
        let emb = fusion_reads::rag::viewed(model, p.emb.clone());
        // a face the user already named or unnamed keeps what they said
        let row = db::one(
            st,
            "SELECT voice_id, how FROM face_prints WHERE id = ?",
            &[int(*id)],
        )?;
        if let Some(r) = &row
            && (db::at(r, "how").to_str() == "named"
                || (!name_people && db::i(db::at(r, "voice_id")).is_some()))
        {
            let vid = db::i(db::at(r, "voice_id"));
            if let Some(v) = vid {
                taken.push(v);
            }
            out.push((
                *id,
                vid.map(|v| name_of(st, v)).transpose()?.flatten(),
                None,
                None,
            ));
            continue;
        }
        let rejected: Vec<i64> = db::all(
            st,
            "SELECT voice_id FROM face_rejects WHERE print_id = ?",
            &[int(*id)],
        )?
        .iter()
        .filter_map(|r| db::i(db::at(r, "voice_id")))
        .collect();
        if !faces::good_enough(&p.quality) {
            // too small, blurred or turned to tell who it is: kept (and can be named by hand), not guessed at
            db::exec(
                st,
                "UPDATE face_prints SET voice_id = NULL, how = NULL, score = NULL, example = 0, grp = NULL, \
                 updated = ? WHERE id = ?",
                &[Py::Float(t), int(*id)],
            )?;
            out.push((*id, None, None, None));
            continue;
        }
        let mut skip = taken.clone();
        skip.extend(rejected);
        let found = if name_people {
            faces::best_person(
                people.iter().map(|(v, e)| (*v, e.as_slice())),
                &emb,
                &skip,
                s.name_at,
            )
        } else {
            None
        };
        if let Some((vid, score)) = found {
            taken.push(vid);
            db::exec(
                st,
                "UPDATE face_prints SET voice_id = ?, how = 'matched', score = ?, example = ?, grp = NULL, \
                 updated = ? WHERE id = ?",
                &[
                    int(vid),
                    Py::Float(f64::from(score)),
                    int(i64::from(score >= s.learn_at)),
                    Py::Float(t),
                    int(*id),
                ],
            )?;
            out.push((*id, name_of(st, vid)?, Some(score), None));
            continue;
        }
        let g = match groups
            .iter()
            .filter(|(g, _)| !taken_groups.contains(g))
            .map(|(g, m)| (*g, faces::cosine(m, &emb)))
            .filter(|(_, sim)| *sim >= s.group_at)
            .max_by(|a, b| a.1.total_cmp(&b.1))
        {
            Some((g, _)) => g,
            None => {
                next_group += 1;
                next_group - 1
            }
        };
        taken_groups.push(g);
        db::exec(
            st,
            "UPDATE face_prints SET voice_id = NULL, how = NULL, score = NULL, example = 0, grp = ?, updated = ? \
             WHERE id = ?",
            &[int(g), Py::Float(t), int(*id)],
        )?;
        out.push((*id, None, None, Some(g)));
    }
    db::commit(st)?;
    Ok(out)
}

fn name_of(st: &Store, voice_id: i64) -> Result<Option<String>> {
    Ok(
        db::one(st, "SELECT name FROM voices WHERE id = ?", &[int(voice_id)])?
            .map(|r| db::at(&r, "name").to_str()),
    )
}

/// The person called `name` (the voice side's, whatever its case), made when there's none yet: their id.
fn person(st: &Store, name: &str) -> Result<i64> {
    let name = name.trim();
    if name.is_empty() {
        return Err(PyError::new("ValueError", "a name is needed"));
    }
    if let Some(r) = db::one(
        st,
        "SELECT id FROM voices WHERE name = ? COLLATE NOCASE ORDER BY id LIMIT 1",
        &[text(name)],
    )? && let Some(id) = db::i(db::at(&r, "id"))
    {
        return Ok(id);
    }
    let t = now();
    db::exec(
        st,
        "INSERT INTO voices(name, created, updated) VALUES (?, ?, ?)",
        &[text(name), Py::Float(t), Py::Float(t)],
    )?;
    db::i(&db::scalar(
        st,
        "SELECT id FROM voices WHERE name = ?",
        &[text(name)],
    )?)
    .ok_or_else(|| PyError::new("RuntimeError", "the person wasn't made"))
}

fn ids_of(v: &Value, key: &str) -> Vec<i64> {
    v.get(key)
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_i64).collect())
        .unwrap_or_default()
}

/// The prints a request names: `prints` (ids), or every print of `group`.
fn chosen(st: &Store, body: &Value) -> Result<Vec<i64>> {
    let mut ids = ids_of(body, "prints");
    if let Some(g) = body.get("group").and_then(Value::as_i64) {
        for r in db::all(
            st,
            "SELECT id FROM face_prints WHERE grp = ? AND voice_id IS NULL",
            &[int(g)],
        )? {
            ids.extend(db::i(db::at(&r, "id")));
        }
    }
    if ids.is_empty() {
        return Err(PyError::new(
            "ValueError",
            "say which faces: prints (ids) or group",
        ));
    }
    Ok(ids)
}

/// Names these faces: they become the person's examples (the person is made when there's none by that name).
pub fn name(st: &Store, ids: &[i64], name: &str) -> Result<Value> {
    ensure(st)?;
    let vid = person(st, name)?;
    let mut rows: Vec<Vec<Py>> = Vec::new();
    for i in ids {
        // a face too rough to compare with stays theirs, but isn't one of the examples new faces are matched by
        let example = db::one(
            st,
            "SELECT quality FROM face_prints WHERE id = ?",
            &[int(*i)],
        )?
        .is_none_or(|r| good(&r));
        rows.push(vec![
            int(vid),
            int(i64::from(example)),
            Py::Float(now()),
            int(*i),
        ]);
    }
    db::many(
        st,
        "UPDATE face_prints SET voice_id = ?, how = 'named', score = NULL, example = ?, grp = NULL, updated = ? \
         WHERE id = ?",
        &rows,
    )?;
    db::exec(
        st,
        &format!(
            "DELETE FROM face_rejects WHERE voice_id = ? AND print_id IN ({})",
            db::marks(ids.len())
        ),
        &{
            let mut a = vec![int(vid)];
            a.extend(ids.iter().map(|i| int(*i)));
            a
        },
    )?;
    db::commit(st)?;
    Ok(json!({"person": name.trim(), "voice_id": vid, "faces": ids.len()}))
}

/// Takes the name off these faces, remembering the person they aren't (never matched to them again).
pub fn unname(st: &Store, ids: &[i64]) -> Result<Value> {
    ensure(st)?;
    let t = now();
    for id in ids {
        if let Some(r) = db::one(
            st,
            "SELECT voice_id FROM face_prints WHERE id = ?",
            &[int(*id)],
        )? && let Some(v) = db::i(db::at(&r, "voice_id"))
        {
            db::exec(
                st,
                "INSERT OR IGNORE INTO face_rejects(print_id, voice_id, created) VALUES (?, ?, ?)",
                &[int(*id), int(v), Py::Float(t)],
            )?;
        }
        db::exec(
            st,
            "UPDATE face_prints SET voice_id = NULL, how = NULL, score = NULL, example = 0, updated = ? WHERE id = ?",
            &[Py::Float(t), int(*id)],
        )?;
    }
    db::commit(st)?;
    Ok(json!({"faces": ids.len()}))
}

/// Every face of `from` becomes `into`'s (the people themselves are left as they are: a voice merge is the voice
/// side's).
pub fn merge(st: &Store, from: &str, into: &str) -> Result<Value> {
    ensure(st)?;
    let a = person(st, from)?;
    let b = person(st, into)?;
    if a == b {
        return Err(PyError::new("ValueError", "that's the same person"));
    }
    let n = db::exec(
        st,
        "UPDATE face_prints SET voice_id = ?, updated = ? WHERE voice_id = ?",
        &[int(b), Py::Float(now()), int(a)],
    )?
    .rowcount;
    db::exec(st, "DELETE FROM face_rejects WHERE voice_id = ?", &[int(a)])?;
    // their tags too (a tag both already had stays once)
    db::exec(
        st,
        "UPDATE OR IGNORE tagged_people SET voice_id = ? WHERE voice_id = ?",
        &[int(b), int(a)],
    )?;
    db::exec(
        st,
        "DELETE FROM tagged_people WHERE voice_id = ?",
        &[int(a)],
    )?;
    db::commit(st)?;
    Ok(json!({"from": from.trim(), "into": into.trim(), "faces": n}))
}

/// Forgets face prints: these, a person's (`person`), or all of them (`all`). The pictures and their face crops stay.
pub fn forget(st: &Store, body: &Value) -> Result<Value> {
    ensure(st)?;
    let n = if body.get("all").and_then(Value::as_bool) == Some(true) {
        db::exec(st, "DELETE FROM face_prints", &[])?.rowcount
    } else if let Some(p) = body.get("person").and_then(Value::as_str) {
        let Some(r) = db::one(
            st,
            "SELECT id FROM voices WHERE name = ? COLLATE NOCASE",
            &[text(p)],
        )?
        else {
            return Err(PyError::new("LookupError", format!("no one is called {p}")));
        };
        db::exec(
            st,
            "DELETE FROM face_prints WHERE voice_id = ?",
            &[db::at(&r, "id").clone()],
        )?
        .rowcount
    } else {
        let ids = chosen(st, body)?;
        db::exec(
            st,
            &format!(
                "DELETE FROM face_prints WHERE id IN ({})",
                db::marks(ids.len())
            ),
            &db::ints(&ids),
        )?
        .rowcount
    };
    db::commit(st)?;
    Ok(json!({"forgotten": n}))
}

/// The unnamed faces grouped again from scratch (after a threshold changed): how many groups.
pub fn regroup(st: &Store, s: &FaceSettings) -> Result<Value> {
    ensure(st)?;
    let all = db::all(
        st,
        "SELECT id, resource_id, emb, quality FROM face_prints WHERE voice_id IS NULL AND model = ? ORDER BY id",
        &[text(faces::EMBED_MODEL_NAME)],
    )?;
    // a face too rough to tell who it is joins no group (one would pull unlike faces together)
    let (rows, rough): (Vec<_>, Vec<_>) = all.into_iter().partition(good);
    db::many(
        st,
        "UPDATE face_prints SET grp = NULL WHERE id = ?",
        &rough
            .iter()
            .map(|r| vec![db::at(r, "id").clone()])
            .collect::<Vec<_>>(),
    )?;
    let prints: Vec<(i64, Vec<f32>)> = rows
        .iter()
        .map(|r| {
            (
                db::i(db::at(r, "resource_id")).unwrap_or(0),
                seen(db::at(r, "emb")),
            )
        })
        .collect();
    let groups = faces::group(&prints, s.group_at);
    let updates: Vec<Vec<Py>> = rows
        .iter()
        .zip(&groups)
        .map(|(r, g)| vec![int(*g), db::at(r, "id").clone()])
        .collect();
    db::many(st, "UPDATE face_prints SET grp = ? WHERE id = ?", &updates)?;
    db::commit(st)?;
    Ok(json!({
        "faces": rows.len(),
        "groups": groups.iter().max().copied().unwrap_or(0),
        "unsure": rough.len(),
    }))
}

/// Whether a stored print's face (its `quality` column) is good enough to compare ([`faces::good_enough`]).
pub(crate) fn good(r: &pycompat::Dict) -> bool {
    let q = serde_json::from_str::<Value>(&db::at(r, "quality").to_str()).unwrap_or(Value::Null);
    faces::good_enough(&q)
}

/// Every face Fusion matched or left unnamed, matched again from scratch by the rules in use (ADR-091): each
/// person by their good faces the user named, a face by the mean of its closest few of them, good faces only, the
/// surest face in a picture first; then the unnamed ones grouped again. What the user named, and every "not this
/// person", stays as it is. What changed.
pub fn rematch(st: &Store, s: &FaceSettings) -> Result<Value> {
    ensure(st)?;
    let rows = db::all(
        st,
        "SELECT id, resource_id, face, voice_id, how, quality, emb FROM face_prints WHERE model = ? ORDER BY id",
        &[text(faces::EMBED_MODEL_NAME)],
    )?;
    let named = |r: &pycompat::Dict| {
        db::at(r, "how").to_str() == "named" && db::i(db::at(r, "voice_id")).is_some()
    };
    let people: Vec<(i64, Vec<f32>)> = rows
        .iter()
        .filter(|r| named(r) && good(r))
        .filter_map(|r| Some((db::i(db::at(r, "voice_id"))?, seen(db::at(r, "emb")))))
        .collect();
    let mut rejects: std::collections::HashMap<i64, Vec<i64>> = std::collections::HashMap::new();
    for r in db::all(st, "SELECT print_id, voice_id FROM face_rejects", &[])? {
        if let (Some(p), Some(v)) = (db::i(db::at(&r, "print_id")), db::i(db::at(&r, "voice_id"))) {
            rejects.entry(p).or_default().push(v);
        }
    }
    // the people already in each picture (a video's keyframe is a picture of its own)
    let place = |r: &pycompat::Dict| {
        (
            db::i(db::at(r, "resource_id")).unwrap_or(0),
            frame_of(&db::at(r, "face").to_str()).to_string(),
        )
    };
    let mut taken: std::collections::HashMap<(i64, String), Vec<i64>> =
        std::collections::HashMap::new();
    for r in rows.iter().filter(|r| named(r)) {
        if let Some(v) = db::i(db::at(r, "voice_id")) {
            taken.entry(place(r)).or_default().push(v);
        }
    }
    // the rest, each with its best score, surest first
    let mut open: Vec<(f32, &pycompat::Dict, Vec<f32>)> = rows
        .iter()
        .filter(|r| !named(r))
        .map(|r| {
            let emb = seen(db::at(r, "emb"));
            let best = if good(r) {
                faces::scores(people.iter().map(|(v, e)| (*v, e.as_slice())), &emb)
                    .first()
                    .map_or(f32::MIN, |b| b.1)
            } else {
                f32::MIN
            };
            (best, r, emb)
        })
        .collect();
    open.sort_by(|a, b| b.0.total_cmp(&a.0));
    let t = now();
    let (mut matched, mut changed) = (0usize, 0usize);
    let mut updates = Vec::new();
    for (best, r, emb) in &open {
        let id = db::i(db::at(r, "id")).unwrap_or(0);
        let before = db::i(db::at(r, "voice_id"));
        let found = if *best > f32::MIN {
            let here = taken.entry(place(r)).or_default();
            let mut skip = here.clone();
            skip.extend(rejects.get(&id).into_iter().flatten());
            let found = faces::best_person(
                people.iter().map(|(v, e)| (*v, e.as_slice())),
                emb,
                &skip,
                s.name_at,
            );
            if let Some((v, _)) = found {
                here.push(v);
            }
            found
        } else {
            None
        };
        if found.map(|f| f.0) != before {
            changed += 1;
        }
        updates.push(match found {
            Some((v, score)) => {
                matched += 1;
                vec![
                    int(v),
                    text("matched"),
                    Py::Float(f64::from(score)),
                    int(i64::from(score >= s.learn_at)),
                    Py::Float(t),
                    int(id),
                ]
            }
            None => vec![Py::None, Py::None, Py::None, int(0), Py::Float(t), int(id)],
        });
    }
    db::many(
        st,
        "UPDATE face_prints SET voice_id = ?, how = ?, score = ?, example = ?, grp = NULL, updated = ? WHERE id = ?",
        &updates,
    )?;
    db::commit(st)?;
    let grouped = regroup(st, s)?;
    Ok(json!({
        "faces": open.len(),
        "matched": matched,
        "changed": changed,
        "groups": grouped["groups"],
        "unsure": grouped["unsure"],
    }))
}

/// These faces put in group `into` of unnamed lookalikes (a face Fusion matched to someone loses that name; one the
/// user named is left as it is), or, with no group, taken out of theirs: each starts a group of its own.
pub fn regroup_prints(st: &Store, ids: &[i64], into: Option<i64>) -> Result<Value> {
    ensure(st)?;
    let mut next = db::i(&db::scalar(
        st,
        "SELECT COALESCE(MAX(grp), 0) + 1 FROM face_prints",
        &[],
    )?)
    .unwrap_or(1);
    let t = now();
    let mut n = 0;
    for id in ids {
        let g = into.unwrap_or_else(|| {
            next += 1;
            next - 1
        });
        n += db::exec(
            st,
            "UPDATE face_prints SET grp = ?, voice_id = NULL, how = NULL, score = NULL, example = 0, updated = ? \
             WHERE id = ? AND (how IS NULL OR how != 'named')",
            &[int(g), Py::Float(t), int(*id)],
        )?
        .rowcount;
    }
    db::commit(st)?;
    Ok(json!({"faces": n, "group": into}))
}

const PRINT_COLS: &str = "fp.id, fp.resource_id, fp.face, fp.derivative_id, fp.box, fp.quality, fp.how, fp.score, \
                          fp.example, fp.grp, v.name AS person";

fn print_json(r: &pycompat::Dict) -> Value {
    let rid = db::i(db::at(r, "resource_id")).unwrap_or(0);
    let did = db::i(db::at(r, "derivative_id"));
    let parse =
        |k: &str| serde_json::from_str::<Value>(&db::at(r, k).to_str()).unwrap_or(Value::Null);
    json!({
        "id": db::i(db::at(r, "id")),
        "resource": format!("x{rid}"),
        "face": db::at(r, "face").to_str(),
        "image": did.map(|d| format!("/api/resources/x{rid}/derivatives/{d}/file")),
        "box": parse("box"),
        "quality": parse("quality"),
        "person": match db::at(r, "person") { Py::None => Value::Null, p => Value::String(p.to_str()) },
        "how": match db::at(r, "how") { Py::None => Value::Null, h => Value::String(h.to_str()) },
        "score": match db::at(r, "score") { Py::Float(f) => json!(f), _ => Value::Null },
        "example": db::i(db::at(r, "example")) == Some(1),
        "group": db::i(db::at(r, "grp")),
        "good": faces::good_enough(&parse("quality")),
    })
}

/// The prints of a person, a group or a picture (newest first).
pub fn prints(
    st: &Store,
    person: Option<&str>,
    group: Option<i64>,
    resource: Option<i64>,
    limit: i64,
) -> Result<Value> {
    if !SCHEMA.present(st)? {
        return Ok(json!({"prints": []}));
    }
    let (filter, arg) = match (person, group, resource) {
        (Some(p), _, _) => ("v.name = ? COLLATE NOCASE", text(p)),
        (None, Some(g), _) => ("fp.grp = ? AND fp.voice_id IS NULL", int(g)),
        (None, None, Some(r)) => ("fp.resource_id = ?", int(r)),
        _ => ("1 = ?", int(1)),
    };
    let rows = db::all(
        st,
        &format!(
            "SELECT {PRINT_COLS} FROM face_prints fp LEFT JOIN voices v ON v.id = fp.voice_id WHERE {filter} \
             ORDER BY fp.id DESC LIMIT ?"
        ),
        &[arg, int(limit.clamp(1, 1000))],
    )?;
    Ok(json!({"prints": rows.iter().map(print_json).collect::<Vec<_>>()}))
}

/// The people with faces, and the groups of unnamed lookalikes (biggest first), each with a face to show.
pub fn overview(st: &Store, s: &FaceSettings) -> Result<Value> {
    let settings = serde_json::to_value(s).unwrap_or(Value::Null);
    if !SCHEMA.present(st)? {
        return Ok(
            json!({"settings": settings, "people": [], "groups": [], "faces": 0, "unsure": 0}),
        );
    }
    let people = db::all(
        st,
        "SELECT v.id AS voice_id, v.name, COUNT(*) AS faces, COUNT(DISTINCT fp.resource_id) AS pictures, \
         MAX(fp.id) AS cover FROM face_prints fp JOIN voices v ON v.id = fp.voice_id GROUP BY v.id \
         ORDER BY faces DESC, v.name COLLATE NOCASE",
        &[],
    )?;
    let groups = db::all(
        st,
        "SELECT grp, COUNT(*) AS faces, COUNT(DISTINCT resource_id) AS pictures, MAX(id) AS cover FROM face_prints \
         WHERE voice_id IS NULL AND grp IS NOT NULL GROUP BY grp ORDER BY faces DESC, grp LIMIT 200",
        &[],
    )?;
    let cover = |id: &Py| -> Result<Value> {
        Ok(db::one(
            st,
            &format!("SELECT {PRINT_COLS} FROM face_prints fp LEFT JOIN voices v ON v.id = fp.voice_id WHERE fp.id = ?"),
            std::slice::from_ref(id),
        )?
        .map_or(Value::Null, |r| print_json(&r)))
    };
    let mut ps = Vec::new();
    for r in &people {
        ps.push(json!({
            "name": db::at(r, "name").to_str(),
            "voice_id": db::i(db::at(r, "voice_id")),
            "faces": db::i(db::at(r, "faces")),
            "pictures": db::i(db::at(r, "pictures")),
            "cover": cover(db::at(r, "cover"))?,
        }));
    }
    let mut gs = Vec::new();
    for r in &groups {
        gs.push(json!({
            "group": db::i(db::at(r, "grp")),
            "faces": db::i(db::at(r, "faces")),
            "pictures": db::i(db::at(r, "pictures")),
            "cover": cover(db::at(r, "cover"))?,
        }));
    }
    let total = db::i(&db::scalar(st, "SELECT COUNT(*) FROM face_prints", &[])?).unwrap_or(0);
    // faces too rough to tell who they are: in no group and nobody's (each picture's page still shows them)
    let unsure = db::i(&db::scalar(
        st,
        "SELECT COUNT(*) FROM face_prints WHERE voice_id IS NULL AND grp IS NULL",
        &[],
    )?)
    .unwrap_or(0);
    Ok(json!({"settings": settings, "people": ps, "groups": gs, "faces": total, "unsure": unsure}))
}

/// The time of a keyframe's face in its video (12.5 for `t=000012.500/face=000`); None for a picture's own.
pub fn time_of(face: &str) -> Option<f64> {
    frame_of(face)
        .strip_prefix("t=")
        .and_then(|t| t.parse::<f64>().ok())
        .filter(|t| t.is_finite() && *t >= 0.0)
}

/// Who is in a recording and when, for the people on its player's timeline: the faces found on its video's
/// keyframes (time, person or lookalike group, the face's picture), and a face picture for each named person
/// whose voice speaks in it (the speakers' voices; their best face from anywhere, or none).
pub fn on_timeline(st: &Store, media_id: i64) -> Result<Value> {
    let mut voices = serde_json::Map::new();
    let speaking = db::all(
        st,
        "SELECT DISTINCT v.id, v.name FROM speakers s JOIN voices v ON v.id = s.voice_id \
         WHERE s.media_id = ? AND v.name IS NOT NULL AND v.name != ''",
        &[int(media_id)],
    )?;
    let present = SCHEMA.present(st)?;
    for r in &speaking {
        let name = db::at(r, "name").to_str();
        let image = if present {
            db::one(
                st,
                &format!(
                    "SELECT {PRINT_COLS} FROM face_prints fp LEFT JOIN voices v ON v.id = fp.voice_id \
                     WHERE fp.voice_id = ? AND fp.derivative_id IS NOT NULL \
                     ORDER BY fp.example DESC, fp.how = 'named' DESC, fp.score DESC, fp.id DESC LIMIT 1"
                ),
                std::slice::from_ref(db::at(r, "id")),
            )?
            .map(|p| print_json(&p)["image"].clone())
            .unwrap_or(Value::Null)
        } else {
            Value::Null
        };
        voices.insert(name, image);
    }
    let mut faces = Vec::new();
    if present && let Some(rid) = fusion_resources::model::link_of(st, media_id)? {
        let rows = db::all(
            st,
            &format!(
                "SELECT {PRINT_COLS} FROM face_prints fp LEFT JOIN voices v ON v.id = fp.voice_id \
                 WHERE fp.resource_id = ? ORDER BY fp.face LIMIT 5000"
            ),
            &[int(rid)],
        )?;
        for r in &rows {
            let p = print_json(r);
            let Some(t) = p["face"].as_str().and_then(time_of) else {
                continue;
            };
            faces.push(json!({
                "t": t,
                "person": p["person"],
                "group": p["group"],
                "image": p["image"],
                "id": p["id"],
            }));
        }
        faces.sort_by(|a, b| {
            a["t"]
                .as_f64()
                .unwrap_or(0.0)
                .total_cmp(&b["t"].as_f64().unwrap_or(0.0))
        });
    }
    Ok(json!({"faces": faces, "voices": voices}))
}

/// The faces most like this one (any person), most similar first.
pub fn similar(st: &Store, print: i64, limit: usize) -> Result<Value> {
    ensure(st)?;
    let Some(me) = db::one(
        st,
        "SELECT emb, model, resource_id FROM face_prints WHERE id = ?",
        &[int(print)],
    )?
    else {
        return Err(PyError::new(
            "LookupError",
            format!("no face print {print}"),
        ));
    };
    let v = seen(db::at(&me, "emb"));
    let found = similar_vec(
        st,
        &v,
        &db::at(&me, "model").to_str(),
        &[print],
        None,
        limit,
        -1.0,
    )?;
    Ok(json!({ "prints": found }))
}

/// The faces most like a print `v` (of `model`), leaving out these prints and this picture's, at least `min` alike,
/// most similar first.
pub fn similar_vec(
    st: &Store,
    v: &[f32],
    model: &str,
    not: &[i64],
    not_resource: Option<i64>,
    limit: usize,
    min: f32,
) -> Result<Vec<Value>> {
    if !SCHEMA.present(st)? {
        return Ok(Vec::new());
    }
    let rows = db::all(
        st,
        &format!(
            "SELECT {PRINT_COLS}, fp.emb FROM face_prints fp LEFT JOIN voices v ON v.id = fp.voice_id \
             WHERE fp.model = ? AND fp.resource_id != ?"
        ),
        &[text(model), int(not_resource.unwrap_or(-1))],
    )?;
    let mut scored: Vec<(f32, Value)> = rows
        .iter()
        .filter(|r| db::i(db::at(r, "id")).is_none_or(|id| !not.contains(&id)))
        .map(|r| (faces::cosine(v, &seen(db::at(r, "emb"))), print_json(r)))
        .filter(|(s, _)| *s >= min)
        .collect();
    scored.sort_by(|a, b| b.0.total_cmp(&a.0));
    Ok(scored
        .into_iter()
        .take(limit)
        .map(|(s, mut p)| {
            p["similarity"] = json!((f64::from(s) * 1000.0).round() / 1000.0);
            p
        })
        .collect())
}

/// Faces that look like this person and aren't theirs: unnamed faces and faces Fusion matched to someone else, good
/// enough to compare, scored as matching scores them (the mean similarity of their closest few of the person's
/// examples, ADR-091) and at least `min`, most alike first. A face the user named for someone else, or said isn't
/// this person, is never suggested. Confirm one with [`name`], turn it down with [`reject`].
pub fn suggestions(st: &Store, person_name: &str, min: f32, limit: usize) -> Result<Value> {
    let name = person_name.trim();
    if !SCHEMA.present(st)? {
        return Ok(json!({"person": name, "suggestions": []}));
    }
    let vid = db::one(
        st,
        "SELECT id FROM voices WHERE name = ? COLLATE NOCASE ORDER BY id LIMIT 1",
        &[text(name)],
    )?
    .and_then(|r| db::i(db::at(&r, "id")))
    .unwrap_or(-1);
    let examples = person_examples(st, vid)?;
    if examples.is_empty() {
        return Ok(json!({"person": name, "suggestions": []}));
    }
    let not: Vec<i64> = db::all(
        st,
        "SELECT id FROM face_prints WHERE voice_id = ? OR (voice_id IS NOT NULL AND how = 'named') \
         UNION SELECT print_id FROM face_rejects WHERE voice_id = ?",
        &[int(vid), int(vid)],
    )?
    .iter()
    .filter_map(|r| db::i(db::at(r, "id")))
    .collect();
    let found = scored(st, &not, limit, min, |v| {
        faces::scores(examples.iter().map(|e| (0, e.as_slice())), v)
            .first()
            .map_or(-1.0, |b| b.1)
    })?;
    Ok(json!({"person": name, "suggestions": found}))
}

/// Faces that look like a group of unnamed lookalikes as a whole (its mean print) and aren't in it: unnamed faces
/// and faces Fusion matched to someone, good enough to compare, at least `min` alike, most alike first.
pub fn group_suggestions(st: &Store, group: i64, min: f32, limit: usize) -> Result<Value> {
    if !SCHEMA.present(st)? {
        return Ok(json!({"group": group, "suggestions": []}));
    }
    let rows = db::all(
        st,
        "SELECT id, emb, quality FROM face_prints WHERE grp = ? AND voice_id IS NULL AND model = ?",
        &[int(group), text(faces::EMBED_MODEL_NAME)],
    )?;
    let members: Vec<Vec<f32>> = rows.iter().map(|r| seen(db::at(r, "emb"))).collect();
    let Some(mean) = faces::mean(&members) else {
        return Ok(json!({"group": group, "suggestions": []}));
    };
    let mut not: Vec<i64> = rows.iter().filter_map(|r| db::i(db::at(r, "id"))).collect();
    not.extend(
        db::all(
            st,
            "SELECT id FROM face_prints WHERE voice_id IS NOT NULL AND how = 'named'",
            &[],
        )?
        .iter()
        .filter_map(|r| db::i(db::at(r, "id"))),
    );
    let found = scored(st, &not, limit, min, |v| faces::cosine(&mean, v))?;
    Ok(json!({"group": group, "suggestions": found}))
}

/// Every good face but `not`, scored by `score`, at least `min`, the best `limit` first (each with its `similarity`).
fn scored(
    st: &Store,
    not: &[i64],
    limit: usize,
    min: f32,
    score: impl Fn(&[f32]) -> f32,
) -> Result<Vec<Value>> {
    let rows = db::all(
        st,
        &format!(
            "SELECT {PRINT_COLS}, fp.emb FROM face_prints fp LEFT JOIN voices v ON v.id = fp.voice_id \
             WHERE fp.model = ?"
        ),
        &[text(faces::EMBED_MODEL_NAME)],
    )?;
    let mut found: Vec<(f32, Value)> = rows
        .iter()
        .filter(|r| db::i(db::at(r, "id")).is_none_or(|id| !not.contains(&id)) && good(r))
        .map(|r| (score(&seen(db::at(r, "emb"))), r))
        .filter(|(sim, _)| *sim >= min)
        .map(|(sim, r)| (sim, print_json(r)))
        .collect();
    found.sort_by(|a, b| b.0.total_cmp(&a.0));
    Ok(found
        .into_iter()
        .take(limit)
        .map(|(sim, mut p)| {
            p["similarity"] = json!((f64::from(sim) * 1000.0).round() / 1000.0);
            p
        })
        .collect())
}

/// A person's examples (the faces new ones are compared with): their good named faces and the sure matches learnt
/// from; when they have none of those, every face named for them.
pub(crate) fn person_examples(st: &Store, vid: i64) -> Result<Vec<Vec<f32>>> {
    let rows = db::all(
        st,
        "SELECT emb, quality, example, how FROM face_prints WHERE voice_id = ? AND model = ? \
         AND (example = 1 OR how = 'named') ORDER BY example DESC, id DESC LIMIT 200",
        &[int(vid), text(faces::EMBED_MODEL_NAME)],
    )?;
    let sure: Vec<Vec<f32>> = rows
        .iter()
        .filter(|r| db::i(db::at(r, "example")) == Some(1) && good(r))
        .map(|r| seen(db::at(r, "emb")))
        .filter(|v| !v.is_empty())
        .collect();
    if !sure.is_empty() {
        return Ok(sure);
    }
    Ok(rows
        .iter()
        .map(|r| seen(db::at(r, "emb")))
        .filter(|v| !v.is_empty())
        .collect())
}

/// These faces aren't this person: never matched to or suggested for them again; a face Fusion had matched to them
/// loses the name.
pub fn reject(st: &Store, ids: &[i64], person_name: &str) -> Result<Value> {
    ensure(st)?;
    let vid = person(st, person_name)?;
    let t = now();
    for id in ids {
        db::exec(
            st,
            "INSERT OR IGNORE INTO face_rejects(print_id, voice_id, created) SELECT ?1, ?2, ?3 \
             WHERE EXISTS (SELECT 1 FROM face_prints WHERE id = ?1)",
            &[int(*id), int(vid), Py::Float(t)],
        )?;
        db::exec(
            st,
            "UPDATE face_prints SET voice_id = NULL, how = NULL, score = NULL, example = 0, updated = ? \
             WHERE id = ? AND voice_id = ?",
            &[Py::Float(t), int(*id), int(vid)],
        )?;
    }
    db::commit(st)?;
    Ok(json!({"person": person_name.trim(), "faces": ids.len()}))
}

/// Takes back "isn't this person" for these faces (an undo).
pub fn unreject(st: &Store, ids: &[i64], person_name: &str) -> Result<Value> {
    ensure(st)?;
    let vid = person(st, person_name)?;
    let rows: Vec<Vec<Py>> = ids.iter().map(|i| vec![int(*i), int(vid)]).collect();
    db::many(
        st,
        "DELETE FROM face_rejects WHERE print_id = ? AND voice_id = ?",
        &rows,
    )?;
    db::commit(st)?;
    Ok(json!({"person": person_name.trim(), "faces": ids.len()}))
}

/// The mean of a person's examples (unit length, [`person_examples`]), for looking for them: None when they have
/// none.
pub fn person_print(st: &Store, name: &str) -> Result<Option<Vec<f32>>> {
    if !SCHEMA.present(st)? {
        return Ok(None);
    }
    let Some(vid) = db::one(
        st,
        "SELECT id FROM voices WHERE name = ? COLLATE NOCASE ORDER BY id LIMIT 1",
        &[text(name.trim())],
    )?
    .and_then(|r| db::i(db::at(&r, "id"))) else {
        return Ok(None);
    };
    Ok(faces::mean(&person_examples(st, vid)?))
}

/// The pictures a person is in (newest face first).
pub fn search(st: &Store, name: &str, limit: i64) -> Result<Value> {
    let found = prints(st, Some(name), None, None, limit)?;
    let mut seen = std::collections::BTreeSet::new();
    let mut pictures: Vec<Value> = found["prints"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|p| seen.insert(p["resource"].as_str().unwrap_or_default().to_string()))
        .cloned()
        .collect();
    for t in tagged(st, name, limit)? {
        if pictures.len() as i64 >= limit {
            break;
        }
        if seen.insert(t["resource"].as_str().unwrap_or_default().to_string()) {
            pictures.push(t);
        }
    }
    Ok(json!({"person": name, "pictures": pictures}))
}

/// The people tagged in a resource by `source`, from now on these `names` (each linked to the person of that name,
/// made when there's none): their ids. No names takes that source's tags away.
pub fn tag_people(
    st: &Store,
    resource_id: i64,
    names: &[String],
    source: &str,
) -> Result<Vec<i64>> {
    ensure(st)?;
    db::exec(
        st,
        "DELETE FROM tagged_people WHERE resource_id = ? AND source = ?",
        &[int(resource_id), text(source)],
    )?;
    let mut ids = Vec::new();
    for n in names {
        let n = n.trim();
        if n.is_empty() {
            continue;
        }
        let vid = person(st, n)?;
        db::exec(
            st,
            "INSERT OR IGNORE INTO tagged_people(resource_id, voice_id, source, name, created) VALUES (?, ?, ?, ?, ?)",
            &[
                int(resource_id),
                int(vid),
                text(source),
                text(n),
                Py::Float(now()),
            ],
        )?;
        if !ids.contains(&vid) {
            ids.push(vid);
        }
    }
    db::commit(st)?;
    Ok(ids)
}

/// The pictures a person was tagged in: `{resource, title, how: "tagged", source}`.
pub fn tagged(st: &Store, name: &str, limit: i64) -> Result<Vec<Value>> {
    ensure(st)?;
    let rows = db::all(
        st,
        "SELECT t.resource_id, t.source, COALESCE(NULLIF(r.title, ''), r.name, '') AS title FROM tagged_people t JOIN voices v ON v.id = t.voice_id \
         LEFT JOIN resources r ON r.id = t.resource_id WHERE v.name = ? COLLATE NOCASE \
         ORDER BY t.created DESC, t.resource_id LIMIT ?",
        &[text(name.trim()), int(limit)],
    )?;
    Ok(rows
        .iter()
        .map(|r| {
            json!({
                "resource": format!("x{}", db::i(db::at(r, "resource_id")).unwrap_or(0)),
                "title": db::at(r, "title").to_str(),
                "person": name.trim(),
                "how": "tagged",
                "source": db::at(r, "source").to_str(),
            })
        })
        .collect())
}

// ------------------------------------------------------------------------------------------------ /api/faces

pub const ROUTES: [&str; 16] = [
    "GET /api/files/{id}/people",
    "GET /api/faces",
    "GET /api/faces/suggestions",
    "POST /api/faces/reject",
    "POST /api/faces/unreject",
    "GET /api/faces/settings",
    "PUT /api/faces/settings",
    "GET /api/faces/prints",
    "GET /api/faces/prints/{id}/similar",
    "POST /api/faces/name",
    "POST /api/faces/unname",
    "POST /api/faces/merge",
    "POST /api/faces/forget",
    "POST /api/faces/regroup",
    "POST /api/faces/rematch",
    "POST /api/faces/group",
];

/// A route of these, answered; None for any other (`fusion_reads::api::Extra`).
pub fn route(api: &Arc<Api>, route: &str, req: &Request) -> Option<Result<Reply>> {
    if !ROUTES.contains(&route) {
        return None;
    }
    Some(answer(api, route, req))
}

fn ok(v: Value) -> Result<Reply> {
    Ok(Reply::ok(py_of_json(&v)))
}

fn body(req: &Request) -> Result<Value> {
    if req.body.is_empty() {
        return Ok(json!({}));
    }
    serde_json::from_slice(&req.body)
        .map_err(|e| PyError::new("ValueError", format!("the body isn't JSON: {e}")))
}

fn answer(api: &Arc<Api>, route: &str, req: &Request) -> Result<Reply> {
    let home = fusion_reads::api::home(api);
    if route == "GET /api/faces/settings" {
        return ok(json!({"settings": load(&home), "file": home.join(FILE).to_string_lossy()}));
    }
    if route == "GET /api/files/{id}/people" {
        let st = api.store()?;
        return ok(on_timeline(&st, req.int_param("id")?)?);
    }
    if route == "PUT /api/faces/settings" {
        let s = save(&home, &body(req)?).map_err(|e| PyError::new("ValueError", e))?;
        return ok(json!({"settings": s}));
    }
    let st = api.store()?;
    let limit = req.int_query("limit", 200)?;
    match route {
        "GET /api/faces" => ok(overview(&st, &load(&home))?),
        "GET /api/faces/prints" => {
            let group = req.q("group").map(fusion_reads::api::to_int).transpose()?;
            let resource = match req
                .q("resource")
                .map(fusion_resources::Ref::parse)
                .transpose()?
            {
                Some(fusion_resources::Ref::Resource(id)) => Some(id),
                Some(fusion_resources::Ref::Media(_)) => {
                    return Err(PyError::new("ValueError", "resource: a picture's x<id>"));
                }
                None => None,
            };
            let mut found = prints(&st, req.q("person"), group, resource, limit)?;
            // a person's pictures that a sidecar or Takeout tagged them in, beside their faces (ADR-069)
            if let (Some(p), Some(o)) = (req.q("person"), found.as_object_mut()) {
                o.insert("tagged".into(), Value::Array(tagged(&st, p, limit)?));
            }
            ok(found)
        }
        "GET /api/faces/prints/{id}/similar" => ok(similar(
            &st,
            req.int_param("id")?,
            limit.clamp(1, 500) as usize,
        )?),
        "POST /api/faces/name" => {
            let b = body(req)?;
            let n = b
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let ids = chosen(&st, &b)?;
            ok(name(&st, &ids, &n)?)
        }
        "POST /api/faces/unname" => {
            let ids = chosen(&st, &body(req)?)?;
            ok(unname(&st, &ids)?)
        }
        "GET /api/faces/suggestions" => {
            let group = req.q("group").map(fusion_reads::api::to_int).transpose()?;
            let p = req.q("person");
            let min = match req.q("min") {
                Some(m) => m
                    .parse::<f32>()
                    .map_err(|_| PyError::new("ValueError", "min: a number from 0 to 1"))?,
                // as alike as unnamed faces must be to be put together
                None => load(&home).group_at,
            };
            if !(0.0..=1.0).contains(&min) {
                return Err(PyError::new("ValueError", "min: a number from 0 to 1"));
            }
            let limit = req.int_query("limit", 24)?.clamp(1, 500) as usize;
            match (p, group) {
                (Some(p), _) => ok(suggestions(&st, p, min, limit)?),
                (None, Some(g)) => ok(group_suggestions(&st, g, min, limit)?),
                (None, None) => Err(PyError::new(
                    "ValueError",
                    "person or group: whose lookalikes",
                )),
            }
        }
        "POST /api/faces/reject" | "POST /api/faces/unreject" => {
            let b = body(req)?;
            let n = b
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            if n.trim().is_empty() {
                return Err(PyError::new("ValueError", "name: the person they aren't"));
            }
            let ids = chosen(&st, &b)?;
            if route == "POST /api/faces/reject" {
                ok(reject(&st, &ids, &n)?)
            } else {
                ok(unreject(&st, &ids, &n)?)
            }
        }
        "POST /api/faces/merge" => {
            let b = body(req)?;
            let get = |k: &str| {
                b.get(k)
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string()
            };
            ok(merge(&st, &get("from"), &get("into"))?)
        }
        "POST /api/faces/forget" => ok(forget(&st, &body(req)?)?),
        "POST /api/faces/regroup" => ok(regroup(&st, &load(&home))?),
        "POST /api/faces/rematch" => {
            let done = rematch(&st, &load(&home))?;
            save(&home, &json!({"rules": RULES})).map_err(|e| PyError::new("ValueError", e))?;
            ok(done)
        }
        "POST /api/faces/group" => {
            let b = body(req)?;
            let ids = ids_of(&b, "prints");
            if ids.is_empty() {
                return Err(PyError::new("ValueError", "prints: which faces (ids)"));
            }
            ok(regroup_prints(
                &st,
                &ids,
                b.get("group").and_then(Value::as_i64),
            )?)
        }
        _ => Err(PyError::new("LookupError", route.to_string())),
    }
}

// ------------------------------------------------------------------------------------------------ the nodes

pub fn steps() -> Vec<Arc<dyn Step>> {
    vec![
        Arc::new(Match::new()),
        Arc::new(SearchFace::new()),
        Arc::new(Index::new()),
        Arc::new(FaceSearch::new()),
        Arc::new(Tag::new()),
    ]
}

/// `faces.match`: the faces of a picture named after the people the user named.
pub struct Match {
    spec: StepSpec,
}

impl Match {
    fn new() -> Match {
        Match {
            spec: StepSpec::new("faces.match", 1, Class::Cpu)
                .title("Who is in it")
                .doc(
                    "Names the faces Faces found after the people you've named (on the Faces page): a face close \
                     enough to someone's is taken for them, two faces in one picture are never the same person, and a \
                     face you said isn't someone is never taken for them again. Faces nobody is named for are put with \
                     their lookalikes, for you to name once. Runs only when face recognition is on (Settings › Faces); \
                     the face prints stay on this computer.",
                )
                .group("take-in/people")
                .role(Role::Extract)
                .input(Port::new("detections", PortType::Detections).doc("the faces, from Faces (image.faces)"))
                .output(Port::new("entities", PortType::Entities).doc("the people found: [{name, face, similarity}]"))
                .output(Port::new("facts", PortType::Facts).doc("people: their names"))
                .memo(false)
                .accepts(Predicate::Kind {
                    any: vec!["image".into(), "video".into()],
                }),
        }
    }
}

#[async_trait::async_trait]
impl Step for Match {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(
        &self,
        ctx: StepCtx<'_>,
        inputs: Inputs,
    ) -> std::result::Result<StepOutputs, StepError> {
        let Some((st, rid, made, s)) = print_faces(&ctx, &inputs, "faces.match").await? else {
            return Ok(StepOutputs::default()
                .value("entities", json!([]))
                .value("facts", json!({"people": []})));
        };
        let matched = index_frames(&st, rid, &made, &s, true)
            .map_err(|e| StepError::transient(format!("face prints: {e}")))?;
        let entities: Vec<Value> = matched
            .iter()
            .zip(&made)
            .filter_map(|((_, name, score, _), p)| {
                name.as_ref().map(|n| {
                    json!({"name": n, "type": "person", "face": p.face, "similarity": score.map(f64::from)})
                })
            })
            .collect();
        // (a video's people once each, however many frames they're on)
        let mut names: Vec<&Value> = Vec::new();
        for e in &entities {
            if !names.contains(&&e["name"]) {
                names.push(&e["name"]);
            }
        }
        let facts = json!({"people": names});
        Ok(StepOutputs {
            facts: vec![NewFacts {
                source: FactSource::Derived,
                data: facts.clone(),
                confidence: None,
            }],
            ..StepOutputs::default()
        }
        .value("entities", Value::Array(entities))
        .value("facts", facts))
    }
}

/// This picture's faces (the crops `image.faces` made) printed: the store, the picture, the prints and the settings;
/// None when recognition is off or there are no faces.
async fn print_faces(
    ctx: &StepCtx<'_>,
    inputs: &Inputs,
    kind: &str,
) -> std::result::Result<Option<(Arc<Store>, i64, Vec<NewPrint>, FaceSettings)>, StepError> {
    let app = app_of(ctx.env)
        .ok_or_else(|| StepError::permanent(format!("{kind} runs only in the app")))?;
    let home = fusion_reads::api::home(&app.api);
    let s = load(&home);
    if !s.recognize {
        // nothing printed, nothing stored: the user hasn't turned recognition on
        return Ok(None);
    }
    // each face's crop: the key the item names (a keyframe's face, `t=…/face=000`), else face=000, face=001, ...
    let keys: Vec<String> = inputs
        .get("detections")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .enumerate()
                .map(|(i, item)| {
                    item.get("key")
                        .and_then(Value::as_str)
                        .map_or_else(|| format!("face={i:03}"), str::to_string)
                })
                .collect()
        })
        .unwrap_or_default();
    if keys.is_empty() {
        return Ok(None);
    }
    let st = app
        .api
        .store()
        .map_err(|e| StepError::transient(e.to_string()))?;
    let rid = ctx.resource.id;
    let store = DerivedStore::for_home(&home, &app.api.env);
    let mut crops = Vec::new();
    for key in keys {
        let row = db::one(
                &st,
                "SELECT id, file, box, data FROM derivatives WHERE resource_id = ? AND kind = 'face' AND key = ? \
                 AND file IS NOT NULL ORDER BY id DESC LIMIT 1",
                &[int(rid), text(&key)],
            )
            .map_err(|e| StepError::transient(e.to_string()))?;
        let Some(row) = row else { continue };
        let Ok(path) = store.readable(&db::at(&row, "file").to_str(), &ctx.work_dir) else {
            continue;
        };
        let data: Value =
            serde_json::from_str(&db::at(&row, "data").to_str()).unwrap_or(Value::Null);
        crops.push((key, db::i(db::at(&row, "id")), path, data));
    }
    let made = blocking(ctx, move || {
        let mut out = Vec::new();
        for (key, did, path, data) in crops {
            let img = image::open(&path)
                .map_err(|e| {
                    StepError::permanent(format!(
                        "the face crop {} doesn't open: {e}",
                        path.display()
                    ))
                })?
                .to_rgb8();
            let emb = faces::embed(&img).map_err(|e| match e.kind {
                fusion_images::ErrorKind::Needs => StepError::blocked("models", e.message),
                fusion_images::ErrorKind::Io => StepError::transient(e.message),
                fusion_images::ErrorKind::Unreadable => StepError::permanent(e.message),
            })?;
            out.push(NewPrint {
                face: key,
                derivative_id: did,
                r#box: data.get("box").cloned().unwrap_or(Value::Null),
                quality: json!({"quality": data.get("quality"), "pose": data.get("pose")}),
                emb,
            });
        }
        Ok(out)
    })
    .await?;
    Ok(Some((st, rid, made, s)))
}

/// The faces of this picture as the index has them (their prints): `(id, face, emb)`.
fn picture_prints(st: &Store, rid: i64) -> Result<Vec<(i64, String, Vec<f32>)>> {
    if !SCHEMA.present(st)? {
        return Ok(Vec::new());
    }
    Ok(db::all(
        st,
        "SELECT id, face, emb FROM face_prints WHERE resource_id = ? AND model = ? ORDER BY face",
        &[int(rid), text(faces::EMBED_MODEL_NAME)],
    )?
    .iter()
    .filter_map(|r| {
        Some((
            db::i(db::at(r, "id"))?,
            db::at(r, "face").to_str(),
            seen(db::at(r, "emb")),
        ))
    })
    .collect())
}

fn recognition_off() -> StepError {
    StepError::permanent(
        "Face recognition is off: turn it on on the Faces page (or Settings › Faces), then index the faces again",
    )
    .with_kind("off")
}

/// `face.index`: this picture's faces kept in the face index, grouped with their lookalikes, nobody named.
pub struct Index {
    spec: StepSpec,
}

impl Index {
    fn new() -> Index {
        Index {
            spec: StepSpec::new("face.index", 1, Class::Cpu)
                .title("Index faces")
                .doc(
                    "Keeps a print of each face Faces found, so Face search and the Faces page find it, and puts it \
                     with its lookalikes for you to name once. It names nobody (Who is in it does that); a face \
                     already someone's stays theirs. Runs only when face recognition is on (Faces page); the prints \
                     stay on this computer.",
                )
                .group("take-in/people")
                .role(Role::Extract)
                .input(Port::new("detections", PortType::Detections).doc("the faces, from Faces (image.faces)"))
                .output(Port::new("faces", PortType::Json).doc("[{print, face, person, group}]"))
                .output(Port::new("count", PortType::Json))
                .memo(false)
                .accepts(Predicate::Kind {
                    any: vec!["image".into(), "video".into()],
                }),
        }
    }
}

#[async_trait::async_trait]
impl Step for Index {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(
        &self,
        ctx: StepCtx<'_>,
        inputs: Inputs,
    ) -> std::result::Result<StepOutputs, StepError> {
        let Some((st, rid, made, s)) = print_faces(&ctx, &inputs, "face.index").await? else {
            return Ok(StepOutputs::default()
                .value("faces", json!([]))
                .value("count", json!(0)));
        };
        let done = index_frames(&st, rid, &made, &s, false)
            .map_err(|e| StepError::transient(format!("face prints: {e}")))?;
        let faces: Vec<Value> = done
            .iter()
            .zip(&made)
            .map(|((id, person, _, group), p)| json!({"print": id, "face": p.face, "person": person, "group": group}))
            .collect();
        let n = faces.len();
        Ok(StepOutputs::default()
            .value("faces", Value::Array(faces))
            .value("count", json!(n)))
    }
}

/// `face.search`: the faces in the index most like these.
pub struct FaceSearch {
    spec: StepSpec,
}

impl FaceSearch {
    fn new() -> FaceSearch {
        FaceSearch {
            spec: StepSpec::new("face.search", 1, Class::Cpu)
                .title("Face search")
                .doc(
                    "Finds the faces in the index most like a person's (Who: their named faces), or like the faces \
                     of this picture (indexed first by Index faces or Who is in it): in other pictures and frames, \
                     with who each is and how alike (0 to 1). Needs face recognition on.",
                )
                .group("take-in/people")
                .role(Role::Query)
                .input(Port::new("name", PortType::Text).optional().doc("whose face (else the node's Who; none: this picture's faces)"))
                .output(Port::new("faces", PortType::Json).doc("[{query, resource, face, image, person, similarity}]"))
                .output(Port::new("resources", PortType::Json).doc("the pictures found, once each"))
                .params(json!({"type": "object", "properties": {
                    "name": {"type": "string", "default": "", "title": "Who", "description": "empty: this picture's faces"},
                    "min_similarity": {"type": "number", "minimum": 0, "maximum": 1, "default": 0.4, "title": "At least this alike"},
                    "limit": {"type": "integer", "minimum": 1, "maximum": 1000, "default": 50, "title": "At most, for each face"}
                }}))
                .memo(false),
        }
    }
}

#[async_trait::async_trait]
impl Step for FaceSearch {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(
        &self,
        ctx: StepCtx<'_>,
        inputs: Inputs,
    ) -> std::result::Result<StepOutputs, StepError> {
        let app = app_of(ctx.env)
            .ok_or_else(|| StepError::permanent("face.search runs only in the app"))?;
        if !load(&fusion_reads::api::home(&app.api)).recognize {
            return Err(recognition_off());
        }
        let st = app
            .api
            .store()
            .map_err(|e| StepError::transient(e.to_string()))?;
        let who = inputs
            .get("name")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .or_else(|| ctx.params["name"].as_str())
            .unwrap_or_default()
            .trim()
            .to_string();
        let min = ctx.params["min_similarity"].as_f64().unwrap_or(0.4) as f32;
        let limit = ctx.params["limit"].as_u64().unwrap_or(50).clamp(1, 1000) as usize;
        let rid = ctx.resource.id;
        let found = blocking(&ctx, move || {
            let e = |e: PyError| StepError::transient(e.to_string());
            let mut out = Vec::new();
            if who.is_empty() {
                let mine = picture_prints(&st, rid).map_err(e)?;
                if mine.is_empty() {
                    return Err(StepError::permanent(
                        "this picture's faces aren't in the index yet: run Index faces (or Who is in it) before this node, or say Who",
                    )
                    .with_kind("not indexed"));
                }
                let ids: Vec<i64> = mine.iter().map(|m| m.0).collect();
                for (_, face, emb) in &mine {
                    for mut f in similar_vec(&st, emb, faces::EMBED_MODEL_NAME, &ids, Some(rid), limit, min).map_err(e)? {
                        f["query"] = json!(face);
                        out.push(f);
                    }
                }
            } else {
                let Some(v) = person_print(&st, &who).map_err(e)? else {
                    return Err(StepError::permanent(format!(
                        "no faces are named {who} yet: name some on the Faces page or a picture's page"
                    ))
                    .with_kind("no faces"));
                };
                for mut f in similar_vec(&st, &v, faces::EMBED_MODEL_NAME, &[], None, limit, min).map_err(e)? {
                    f["query"] = json!(who);
                    out.push(f);
                }
            }
            Ok(out)
        })
        .await?;
        let mut refs: Vec<String> = Vec::new();
        for f in &found {
            if let Some(r) = f["resource"].as_str()
                && !refs.iter().any(|x| x == r)
            {
                refs.push(r.to_string());
            }
        }
        Ok(StepOutputs::default()
            .value("faces", Value::Array(found))
            .value("resources", json!(refs)))
    }
}

/// `face.tag`: this picture's faces named after a person.
pub struct Tag {
    spec: StepSpec,
}

impl Tag {
    fn new() -> Tag {
        Tag {
            spec: StepSpec::new("face.tag", 1, Class::Io)
                .title("Tag a person's face")
                .doc(
                    "Names faces of this picture after a person, as naming them on its page does: the one person the \
                     voice side has by that name (made when there's none). Which: the biggest face, every face, or \
                     one by its number (face=000 is 0). Named faces become the person's examples, so Who is in it \
                     recognises them from then on. Needs the faces indexed (Index faces or Who is in it) first.",
                )
                .group("take-in/people")
                .role(Role::Extract)
                .input(Port::new("name", PortType::Text).optional().doc("who (else the node's Who)"))
                .output(Port::new("entities", PortType::Entities).doc("[{name, type, face}]"))
                .params(json!({"type": "object", "properties": {
                    "name": {"type": "string", "default": "", "title": "Who"},
                    "which": {"type": "string", "enum": ["biggest", "all", "number"], "default": "biggest", "title": "Which faces"},
                    "number": {"type": "integer", "minimum": 0, "default": 0, "title": "Face number"}
                }}))
                .memo(false),
        }
    }
}

#[async_trait::async_trait]
impl Step for Tag {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(
        &self,
        ctx: StepCtx<'_>,
        inputs: Inputs,
    ) -> std::result::Result<StepOutputs, StepError> {
        let app =
            app_of(ctx.env).ok_or_else(|| StepError::permanent("face.tag runs only in the app"))?;
        if !load(&fusion_reads::api::home(&app.api)).recognize {
            return Err(recognition_off());
        }
        let who = inputs
            .get("name")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .or_else(|| ctx.params["name"].as_str())
            .unwrap_or_default()
            .trim()
            .to_string();
        if who.is_empty() {
            return Err(
                StepError::permanent("say who: the name input or the node's Who")
                    .with_kind("no name"),
            );
        }
        let st = app
            .api
            .store()
            .map_err(|e| StepError::transient(e.to_string()))?;
        let rid = ctx.resource.id;
        let found = prints(&st, None, None, Some(rid), 1000)
            .map_err(|e| StepError::transient(e.to_string()))?;
        let all: Vec<&Value> = found["prints"].as_array().into_iter().flatten().collect();
        if all.is_empty() {
            return Err(StepError::permanent(
                "this picture's faces aren't in the index yet: run Index faces (or Who is in it) before this node",
            )
            .with_kind("not indexed"));
        }
        let area = |p: &Value| {
            let b = &p["box"];
            b[2].as_f64().unwrap_or(0.0) * b[3].as_f64().unwrap_or(0.0)
        };
        let chosen: Vec<&Value> = match ctx.params["which"].as_str().unwrap_or("biggest") {
            "all" => all,
            "number" => {
                let key = format!("face={:03}", ctx.params["number"].as_u64().unwrap_or(0));
                all.into_iter()
                    .filter(|p| p["face"] == key.as_str())
                    .collect()
            }
            _ => all
                .into_iter()
                .max_by(|a, b| area(a).total_cmp(&area(b)))
                .into_iter()
                .collect(),
        };
        if chosen.is_empty() {
            return Err(
                StepError::permanent("this picture has no face by that number").with_kind("params"),
            );
        }
        let ids: Vec<i64> = chosen.iter().filter_map(|p| p["id"].as_i64()).collect();
        name(&st, &ids, &who).map_err(|e| StepError::transient(e.to_string()))?;
        let entities: Vec<Value> = chosen
            .iter()
            .map(|p| json!({"name": who, "type": "person", "face": p["face"]}))
            .collect();
        Ok(StepOutputs::default().value("entities", Value::Array(entities)))
    }
}

/// `search.face`: the pictures a person is in.
pub struct SearchFace {
    spec: StepSpec,
}

impl SearchFace {
    fn new() -> SearchFace {
        SearchFace {
            spec: StepSpec::new("search.face", 1, Class::Io)
                .title("Pictures of someone")
                .doc("The pictures a person you've named is in, from the faces recognised so far (newest first).")
                .group("take-in/people")
                .role(Role::Query)
                .input(Port::new("name", PortType::Text).optional().doc("who (else the param)"))
                .output(Port::new("pictures", PortType::Json).doc("[{resource, face, box, image, score}]"))
                .params(json!({
                    "type": "object",
                    "properties": {
                        "name": {"type": "string", "default": "", "title": "Who"},
                        "limit": {"type": "integer", "minimum": 1, "maximum": 1000, "default": 100, "title": "At most"}
                    }
                }))
                .memo(false),
        }
    }
}

#[async_trait::async_trait]
impl Step for SearchFace {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(
        &self,
        ctx: StepCtx<'_>,
        inputs: Inputs,
    ) -> std::result::Result<StepOutputs, StepError> {
        let app = app_of(ctx.env)
            .ok_or_else(|| StepError::permanent("search.face runs only in the app"))?;
        let who = inputs
            .get("name")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .or_else(|| ctx.params["name"].as_str())
            .unwrap_or_default()
            .trim()
            .to_string();
        if who.is_empty() {
            return Err(
                StepError::permanent("say who: the name input or the node's param")
                    .with_kind("no name"),
            );
        }
        let st = app
            .api
            .store()
            .map_err(|e| StepError::transient(e.to_string()))?;
        let found = search(&st, &who, ctx.params["limit"].as_i64().unwrap_or(100))
            .map_err(|e| StepError::transient(e.to_string()))?;
        Ok(StepOutputs::default().value("pictures", found["pictures"].clone()))
    }
}

#[cfg(test)]
mod timeline_tests {
    #[test]
    fn a_keyframe_face_has_its_time() {
        assert_eq!(super::time_of("t=000012.500/face=000"), Some(12.5));
        assert_eq!(super::time_of("t=000000.000/face=003"), Some(0.0));
        assert_eq!(super::time_of("face=000"), None);
        assert_eq!(super::time_of("t=nope/face=000"), None);
    }
}
