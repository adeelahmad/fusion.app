//! Search pictures by what they show (P10 pass 2, ADR-051): CLIP vectors and zero-shot tags.
//!
//! - The catalogue extension `fusion_pictures`: `picture_vectors`, one CLIP vector per picture (or frame).
//! - `image.embed` (extract): the picture's vector, kept for search, and its tags from a fixed list of everyday
//!   subjects (`beach`, `receipt`, `screenshot`...) as results and words. Given a video's keyframes, each keyframe's
//!   vector (keyed by the keyframe) and tags at its time, so words find the moment in the video.
//! - `search.images` (query) and `GET /api/pictures/search?q=`: the pictures closest to words, most similar first;
//!   `GET /api/pictures/similar?resource=&key=`: the pictures and video moments closest to one picture or keyframe
//!   (`by=copies`: near-copies by perceptual hash instead, in `lookalike`); `sort=date|name` reorders either.

use std::sync::{Arc, Mutex};

use fusion_catalogue::Store;
use fusion_catalogue::extend::{Column, Extension, Schema, Step as SchemaStep};
use fusion_config::{PyError, Result};
use fusion_crypt::door::Readable;
use fusion_flow::step::{
    Class, Inputs, NewDerivative, NewText, Step, StepCtx, StepOutputs, StepSpec,
};
use fusion_flow::{Port, PortType, Predicate, Role, StepError};
use fusion_images::{ErrorKind, clip, decode, faces, objects};
use fusion_reads::api::{Api, Reply, Request};
use fusion_reads::db;
use fusion_resources::model::py_of_json;
use pycompat::Py;
use serde_json::{Value, json};

use crate::app_of;
use crate::image::{GROUP, first_frame, image_in, picture};
use crate::meta::blocking;

// ------------------------------------------------------------------------------------------------ the extension

pub const KEY: &str = "fusion_pictures";

const V1: &str = r#"
CREATE TABLE IF NOT EXISTS picture_vectors (
  id INTEGER PRIMARY KEY,
  resource_id INTEGER NOT NULL REFERENCES resources(id) ON DELETE CASCADE,
  key TEXT NOT NULL DEFAULT '',       -- '' for the picture itself; a frame's derivative key (frame=002)
  model TEXT NOT NULL,                -- clip-vit-b32-q: vectors of another model are never compared
  emb BLOB NOT NULL,                  -- little-endian f32, unit length
  created REAL,
  UNIQUE(resource_id, key, model));
CREATE INDEX IF NOT EXISTS picture_vectors_model ON picture_vectors(model);
"#;

/// Version 2 (ADR-078): every picture's and keyframe's perceptual hash, for lookalikes and Find duplicates, and the
/// pairs the person said are not duplicates.
const V2: &str = r#"
CREATE TABLE IF NOT EXISTS picture_hashes (
  resource_id INTEGER NOT NULL REFERENCES resources(id) ON DELETE CASCADE,
  key TEXT NOT NULL DEFAULT '',       -- '' for the picture itself; a keyframe's key (t=000012.345)
  hash INTEGER NOT NULL,              -- image.phash's 64-bit difference hash, stored as a signed integer
  PRIMARY KEY(resource_id, key));
CREATE TABLE IF NOT EXISTS lookalike_distinct (
  a INTEGER NOT NULL REFERENCES resources(id) ON DELETE CASCADE,
  b INTEGER NOT NULL REFERENCES resources(id) ON DELETE CASCADE,  -- a < b
  PRIMARY KEY(a, b));
"#;

/// Version 3: Find duplicates without waiting. A file's sha256 worked out once (kept by path, size and modified
/// time, so an unchanged file isn't read again) and the last look's groups, shown at once when the page opens.
const V3: &str = r#"
CREATE TABLE IF NOT EXISTS lookalike_file_keys (
  path TEXT PRIMARY KEY,
  size INTEGER NOT NULL,
  mtime_ns INTEGER NOT NULL,
  key TEXT NOT NULL);                 -- 'sha256:<hex>' or 'ends:<hex>' (file_key)
CREATE TABLE IF NOT EXISTS lookalike_found (
  kind TEXT PRIMARY KEY,              -- '' for everything, else image|video|audio|document
  at REAL NOT NULL,                   -- when it was looked for (seconds since 1970)
  seconds REAL,                       -- how long the look took
  result TEXT NOT NULL);              -- the groups, as GET /api/library/duplicates answers them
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

const COLUMNS: &[Column] = &[];

pub const SCHEMA: Schema = Schema {
    key: KEY,
    steps: STEPS,
    columns: COLUMNS,
};

pub const TABLES: [&str; 5] = [
    "picture_vectors",
    "picture_hashes",
    "lookalike_distinct",
    "lookalike_file_keys",
    "lookalike_found",
];

pub use crate::lookalike::keep_hash;

pub const EXTENSION: Extension = Extension {
    name: "fusion_pictures",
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

// ------------------------------------------------------------------------------------------------ the vectors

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

/// Keeps a picture's vector (replacing the one it had from the same model).
pub fn keep(st: &Store, resource_id: i64, key: &str, v: &[f32]) -> Result<()> {
    ensure(st)?;
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64());
    db::exec(
        st,
        "INSERT INTO picture_vectors(resource_id, key, model, emb, created) VALUES (?, ?, ?, ?, ?) \
         ON CONFLICT(resource_id, key, model) DO UPDATE SET emb = excluded.emb, created = excluded.created",
        &[
            Py::Int(resource_id.into()),
            Py::Str(key.into()),
            Py::Str(clip::MODEL_NAME.into()),
            blob(v),
            Py::Float(t),
        ],
    )?;
    db::commit(st)
}

/// The pictures closest to a vector (a picture once, at its best key), most similar first, leaving out `skip`. A
/// video is found at its best keyframe: `t` (seconds) and `image` (the keyframe's file) say which.
/// `like`: `v` is a picture's own vector (pictures like this one), so both sides go through the "same or not"
/// adapter in use for CLIP, if the owner picked one; words (CLIP's text side) are compared as they are.
pub fn nearest(
    st: &Store,
    v: &[f32],
    limit: usize,
    skip: Option<i64>,
    like: bool,
) -> Result<Value> {
    let seen = |x: Vec<f32>| {
        if like {
            fusion_reads::rag::viewed(clip::MODEL_NAME, x)
        } else {
            x
        }
    };
    let q = seen(v.to_vec());
    let v = q.as_slice();
    if !SCHEMA.present(st)? {
        return Ok(json!({"pictures": []}));
    }
    let rows = db::all(
        st,
        "SELECT pv.resource_id, pv.key, pv.emb, r.title, \
         COALESCE(r.name, (SELECT m.name FROM media m WHERE m.id = r.media_id)) AS name, r.kind, \
         (SELECT d.id FROM derivatives d WHERE d.resource_id = pv.resource_id AND d.kind = 'keyframe' \
          AND d.key = pv.key AND pv.key != '' ORDER BY d.id DESC LIMIT 1) AS frame, \
         (SELECT d.t0 FROM derivatives d WHERE d.resource_id = pv.resource_id AND d.kind = 'keyframe' \
          AND d.key = pv.key AND pv.key != '' ORDER BY d.id DESC LIMIT 1) AS t \
         FROM picture_vectors pv LEFT JOIN resources r ON r.id = pv.resource_id WHERE pv.model = ?",
        &[Py::Str(clip::MODEL_NAME.into())],
    )?;
    let text = |p: &Py| match p {
        Py::None => String::new(),
        t => t.to_str(),
    };
    let mut best: std::collections::HashMap<i64, (f32, Value)> = std::collections::HashMap::new();
    for r in &rows {
        let Some(rid) = db::i(db::at(r, "resource_id")) else {
            continue;
        };
        if Some(rid) == skip {
            continue;
        }
        let s = faces::cosine(v, &seen(floats(db::at(r, "emb"))));
        if best.get(&rid).is_some_and(|(b, _)| *b >= s) {
            continue;
        }
        let frame = db::i(db::at(r, "frame"));
        let t = match db::at(r, "t") {
            Py::Float(f) => Some(*f),
            Py::Int(_) => db::i(db::at(r, "t")).map(|i| i as f64),
            _ => None,
        };
        best.insert(
            rid,
            (
                s,
                json!({
                    "resource": format!("x{rid}"),
                    "key": text(db::at(r, "key")),
                    "title": text(db::at(r, "title")),
                    "name": text(db::at(r, "name")),
                    "kind": text(db::at(r, "kind")),
                    "t": t,
                    "image": frame.map(|d| format!("/api/resources/x{rid}/derivatives/{d}/file")),
                    "similarity": (f64::from(s) * 1000.0).round() / 1000.0,
                }),
            ),
        );
    }
    let mut found: Vec<(i64, (f32, Value))> = best.into_iter().collect();
    found.sort_by(|a, b| b.1.0.total_cmp(&a.1.0).then(a.0.cmp(&b.0)));
    Ok(
        json!({"pictures": found.into_iter().take(limit).map(|(_, (_, hit))| hit).collect::<Vec<_>>()}),
    )
}

/// Each hit's date (`dated`), for sorting by date.
fn with_dates(st: &Store, hits: &mut [Value]) -> Result<()> {
    for h in hits.iter_mut() {
        if h.get("dated").is_some() {
            continue;
        }
        let Some(rid) = h["resource"]
            .as_str()
            .and_then(|r| r.strip_prefix('x'))
            .and_then(|r| r.parse::<i64>().ok())
        else {
            continue;
        };
        let row = db::one(
            st,
            "SELECT dated FROM resources WHERE id = ?",
            &[Py::Int(rid.into())],
        )?;
        h["dated"] = match row.as_ref().map(|r| db::at(r, "dated")) {
            Some(Py::Float(f)) => json!(f),
            Some(v @ Py::Int(_)) => json!(db::i(v)),
            _ => Value::Null,
        };
    }
    Ok(())
}

/// The pictures closest to words.
pub fn search(
    st: &Store,
    q: &str,
    limit: usize,
) -> std::result::Result<Value, fusion_images::Error> {
    let v = clip::embed_texts(&[q.to_string()])?
        .into_iter()
        .next()
        .ok_or_else(|| fusion_images::Error::unreadable("the text model gave nothing back"))?;
    let mut out =
        nearest(st, &v, limit, None, false).map_err(|e| fusion_images::Error::io(e.to_string()))?;
    out["q"] = json!(q);
    Ok(out)
}

/// The tags' vectors, worked out once.
fn tag_vectors() -> std::result::Result<Vec<Vec<f32>>, fusion_images::Error> {
    static TAGS: Mutex<Option<Vec<Vec<f32>>>> = Mutex::new(None);
    let mut got = TAGS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(v) = got.as_ref() {
        return Ok(v.clone());
    }
    let prompts: Vec<String> = clip::TAGS.iter().map(|(_, p)| (*p).to_string()).collect();
    let v = clip::embed_texts(&prompts)?;
    *got = Some(v.clone());
    Ok(v)
}

// ------------------------------------------------------------------------------------------------ /api/pictures

pub const ROUTES: [&str; 3] = [
    "GET /api/pictures/search",
    "GET /api/pictures/similar",
    "POST /api/pictures/cutout",
];

/// A route of these, answered; None for any other (`fusion_reads::api::Extra`).
pub fn route(api: &Arc<Api>, route: &str, req: &Request) -> Option<Result<Reply>> {
    if !ROUTES.contains(&route) {
        return None;
    }
    Some(answer(api, route, req))
}

fn answer(api: &Arc<Api>, route: &str, req: &Request) -> Result<Reply> {
    let st = api.store()?;
    if route == "POST /api/pictures/cutout" {
        return cutout(api, &st, req);
    }
    let limit = req.int_query("limit", 50)?.clamp(1, 500) as usize;
    let sort = req.q("sort").unwrap_or_default().trim().to_string();
    let mut found = match route {
        "GET /api/pictures/search" => {
            let q = req.q("q").unwrap_or_default().trim().to_string();
            if q.is_empty() {
                return Err(PyError::new("ValueError", "q: the words to look for"));
            }
            search(&st, &q, limit).map_err(|e| match e.kind {
                ErrorKind::Needs => PyError::new("RuntimeError", e.message),
                _ => PyError::new("ValueError", e.message),
            })?
        }
        _ if req.q("by").map(str::trim) == Some("copies") => {
            crate::lookalike::similar_copies(&st, req, limit)?
        }
        _ => {
            let r = fusion_resources::Ref::parse(req.q("resource").unwrap_or_default())?;
            let fusion_resources::Ref::Resource(rid) = r else {
                return Err(PyError::new("ValueError", "resource: a picture's x<id>"));
            };
            ensure(&st)?;
            let key = req.q("key").map(str::trim).unwrap_or_default();
            let Some(row) = db::one(
                &st,
                "SELECT emb FROM picture_vectors WHERE resource_id = ? AND model = ? AND (? = '' OR key = ?) \
                 ORDER BY key LIMIT 1",
                &[
                    Py::Int(rid.into()),
                    Py::Str(clip::MODEL_NAME.into()),
                    Py::Str(key.into()),
                    Py::Str(key.into()),
                ],
            )?
            else {
                return Err(PyError::new(
                    "LookupError",
                    format!("x{rid} has no picture vector yet: run image.embed over it"),
                ));
            };
            nearest(&st, &floats(db::at(&row, "emb")), limit, Some(rid), true)?
        }
    };
    let boxes = route == "GET /api/pictures/search"
        && matches!(req.q("boxes").map(str::trim), Some("1" | "true" | "yes"));
    if let Some(hits) = found.get_mut("pictures").and_then(Value::as_array_mut) {
        if matches!(sort.as_str(), "date" | "name") {
            with_dates(&st, hits)?;
        }
        crate::lookalike::sort_hits(hits, &sort);
    }
    if boxes {
        let q = req.q("q").unwrap_or_default().trim().to_string();
        let n = req.int_query("boxes_top", BOXES_TOP as i64)?.clamp(1, 50) as usize;
        if let Some(e) = show_where(api, &st, &q, &mut found, n) {
            found["boxes_error"] = json!(e);
        }
    }
    Ok(Reply::ok(py_of_json(&found)))
}

/// `POST /api/pictures/cutout {resource, key, strokes: [{on, places: [[x, y], ...]}]}`: the thing under the strokes
/// drawn on a picture (or a video's keyframe, `key`) cut out, as `image.touch` does it: `{cutout: {confidence, box,
/// area, mask}}`, null when there's nothing there. Nothing is kept.
fn cutout(api: &Arc<Api>, st: &Store, req: &Request) -> Result<Reply> {
    let body: Value = serde_json::from_slice(&req.body)
        .map_err(|e| PyError::new("ValueError", format!("the body isn't JSON: {e}")))?;
    let given = body
        .get("resource")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let fusion_resources::Ref::Resource(rid) = fusion_resources::Ref::parse(given)? else {
        return Err(PyError::new("ValueError", "resource: a picture's x<id>"));
    };
    let strokes = crate::mediapipe::strokes(body.get("strokes"));
    if !strokes.iter().any(|s| s.on) {
        return Err(PyError::new(
            "ValueError",
            "strokes: at least one place on the thing to cut out",
        ));
    }
    let key = body.get("key").and_then(Value::as_str).unwrap_or_default();
    let path = file_for(api, st, rid, key).ok_or_else(|| {
        PyError::new(
            "LookupError",
            format!("x{rid}'s picture isn't on this computer"),
        )
    })?;
    let ffmpeg = decode::needs_ffmpeg(path.path())
        .then(|| fusion_reads::tools::need_ffmpeg(""))
        .transpose()?
        .map(std::path::PathBuf::from);
    let said = |e: fusion_images::Error| {
        let kind = match e.kind {
            ErrorKind::Needs => "RuntimeError",
            _ => "ValueError",
        };
        PyError::new(kind, e.message)
    };
    let img = decode::first(path.path(), ffmpeg.as_deref()).map_err(said)?;
    let found =
        fusion_images::mediapipe::cutouts::touched(&img, &strokes, "thing").map_err(said)?;
    let item = found.map_or(Value::Null, |m| m.item());
    Ok(Reply::ok(py_of_json(&json!({"cutout": item}))))
}

/// How many of the closest pictures `boxes=1` looks in by default: OWLv2 takes about a second a picture on a CPU.
pub const BOXES_TOP: usize = 12;

/// `boxes=1`: where the words are in each of the `n` closest pictures and video moments (OWLv2, the model
/// `image.find` uses; 155 MB, downloads once): `found: [{label, confidence, box}]` on each hit looked in, boxes as
/// fractions of the picture. Nothing is kept. The first error that stops it (the model won't load) is returned, and
/// the hits stay as they were.
fn show_where(api: &Arc<Api>, st: &Store, q: &str, found: &mut Value, n: usize) -> Option<String> {
    let words = find_words(q);
    if words.is_empty() {
        return None;
    }
    let hits = found.get_mut("pictures").and_then(Value::as_array_mut)?;
    for hit in hits.iter_mut().take(n) {
        let rid = hit
            .get("resource")
            .and_then(Value::as_str)
            .and_then(|r| r.strip_prefix('x'))
            .and_then(|r| r.parse::<i64>().ok());
        let key = hit
            .get("key")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let Some(path) = rid.and_then(|rid| file_for(api, st, rid, &key)) else {
            continue;
        };
        let ffmpeg = if decode::needs_ffmpeg(path.path()) {
            match fusion_reads::tools::need_ffmpeg("") {
                Ok(p) => Some(std::path::PathBuf::from(p)),
                Err(_) => continue,
            }
        } else {
            None
        };
        let Ok(img) = decode::first(path.path(), ffmpeg.as_deref()) else {
            continue;
        };
        match objects::find(&img, &words, objects::FIND_AT) {
            Ok(objs) => {
                let (w, h) = (img.width(), img.height());
                hit["found"] = Value::Array(objs.iter().map(|o| o.item(w, h)).collect());
            }
            Err(e) if e.kind == ErrorKind::Unreadable => {}
            Err(e) => return Some(e.message),
        }
    }
    None
}

/// The words to look for, split like `image.find`'s: on lines and commas, at most 16.
pub fn find_words(q: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for w in q.split(['\n', ',']) {
        let w = w.trim();
        if !w.is_empty() && !out.iter().any(|o| o == w) {
            out.push(w.to_string());
        }
    }
    out.truncate(16);
    out
}

/// A resource's own file, or its recording's, when it's on this computer; a readable copy of a locked one, for as long
/// as it's held.
pub fn file_of(api: &Arc<Api>, st: &Store, rid: i64) -> Option<Readable> {
    file_for(api, st, rid, "")
}

/// Whether that file is on this computer.
pub fn is_here(api: &Arc<Api>, st: &Store, rid: i64) -> bool {
    path_for(api, st, rid, "").is_some()
}

/// The file a hit is: a video's keyframe (`key`), else the picture's own file (its path, or its stored copy).
pub(crate) fn file_for(api: &Arc<Api>, st: &Store, rid: i64, key: &str) -> Option<Readable> {
    let p = path_for(api, st, rid, key)?;
    // (a person's own file is only opened here when it's one of the vault's)
    if !fusion_crypt::door::is_ours(&p) {
        return Some(Readable::plain(p));
    }
    Readable::new(&p, &fusion_reads::api::home(api).join("cache"))
        .map_err(|e| log::warn!("{}: {e}", p.display()))
        .ok()
}

fn path_for(api: &Arc<Api>, st: &Store, rid: i64, key: &str) -> Option<std::path::PathBuf> {
    let stored = |kind: &str, key: &str| -> Option<std::path::PathBuf> {
        let row = db::one(
            st,
            "SELECT file FROM derivatives WHERE resource_id = ? AND kind = ? AND key = ? AND file IS NOT NULL \
             ORDER BY id DESC LIMIT 1",
            &[Py::Int(rid.into()), Py::Str(kind.into()), Py::Str(key.into())],
        )
        .ok()??;
        let home = fusion_reads::api::home(api);
        fusion_resources::DerivedStore::for_home(&home, &api.env)
            .path_of(&db::at(&row, "file").to_str())
            .ok()
            .filter(|p| p.is_file())
    };
    if !key.is_empty() {
        return stored("keyframe", key);
    }
    let own = db::one(
        st,
        "SELECT COALESCE(r.path, m.path) AS p FROM resources r LEFT JOIN media m ON m.id = r.media_id WHERE r.id = ?",
        &[Py::Int(rid.into())],
    )
    .ok()
    .flatten()
    .map(|r| db::at(&r, "p").clone())
    .filter(|p| !matches!(p, Py::None))
    .map(|p| std::path::PathBuf::from(p.to_str()))
    .filter(|p| p.is_file());
    own.or_else(|| stored("content", ""))
}

// ------------------------------------------------------------------------------------------------ the nodes

pub fn steps() -> Vec<Arc<dyn Step>> {
    vec![Arc::new(Embed::new()), Arc::new(SearchImages::new())]
}

pub(crate) fn model_error(e: fusion_images::Error) -> StepError {
    match e.kind {
        ErrorKind::Needs => StepError::blocked("models", e.message),
        ErrorKind::Io => StepError::transient(e.message),
        ErrorKind::Unreadable => StepError::permanent(e.message).with_kind("unreadable"),
    }
}

/// `image.embed`: a picture's CLIP vector and tags.
pub struct Embed {
    spec: StepSpec,
}

impl Embed {
    fn new() -> Embed {
        Embed {
            spec: StepSpec::new("image.embed", 1, Class::Cpu)
                .title("What it shows")
                .doc(
                    "Reads what the picture shows with CLIP (run on this computer; its models, 154 MB, download \
                     once): keeps a vector of it, so words find it (\"a beach at sunset\") and so do pictures like \
                     it, and tags it from a list of everyday subjects (people, beach, receipt, screenshot...). Given a \
                     video's keyframes, does the same for each one, so words find the moment in the video. The \
                     tags say what a picture is of, never anything about a person in it.",
                )
                .group(GROUP)
                .role(Role::Extract)
                .input(image_in().optional())
                .input(
                    Port::new("frames", PortType::FrameSet)
                        .optional()
                        .doc("a video's keyframes (from Keyframes): each one read; without them, the picture"),
                )
                .output(
                    Port::new("embedding", PortType::Embedding)
                        .doc("the picture's CLIP vector (for keyframes: their mean, unit length)"),
                )
                .output(
                    Port::new("detections", PortType::Detections)
                        .doc("its tags: [{label, confidence}] (for keyframes: each with its key and t)"),
                )
                .accepts(Predicate::Kind {
                    any: vec!["image".into(), "video".into()],
                }),
        }
    }
}

#[async_trait::async_trait]
impl Step for Embed {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(
        &self,
        ctx: StepCtx<'_>,
        inputs: Inputs,
    ) -> std::result::Result<StepOutputs, StepError> {
        let app = app_of(ctx.env)
            .ok_or_else(|| StepError::permanent("image.embed runs only in the app"))?;
        let frames = inputs
            .get("frames")
            .and_then(Value::as_array)
            .filter(|f| !f.is_empty())
            .cloned();
        if frames.is_some() || ctx.resource.kind == "video" {
            // a video is read on its keyframes: without them there's no picture to look at
            let pictures = match frames {
                Some(f) => crate::vision::keyframes(&ctx, &f)?,
                None => Vec::new(),
            };
            let cancel = ctx.cancel.clone();
            let read = blocking(&ctx, move || {
                let tv = tag_vectors().map_err(model_error)?;
                let mut out = Vec::new();
                for p in pictures {
                    if cancel.is_cancelled() {
                        return Err(StepError::cancelled());
                    }
                    let img = match decode::first(&p.file, None) {
                        Ok(img) => img,
                        Err(e) => {
                            log::warn!("image.embed: {}: {}", p.file.display(), e.message);
                            continue;
                        }
                    };
                    let v = clip::embed_image(&img).map_err(model_error)?;
                    let tags = clip::tags(&v, &tv);
                    out.push((p, v, tags));
                }
                Ok(out)
            })
            .await?;
            let st = app
                .api
                .store()
                .map_err(|e| StepError::transient(e.to_string()))?;
            for (p, v, _) in &read {
                keep(&st, ctx.resource.id, &p.key, v)
                    .map_err(|e| StepError::transient(format!("picture vectors: {e}")))?;
            }
            (ctx.progress)(1.0);
            return Ok(frames_outputs(&read));
        }
        let key = inputs
            .get("image")
            .and_then(|v| v.get("derivative"))
            .and_then(|d| d.get("key"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let path = picture(&ctx, &inputs)?;
        let img = first_frame(&ctx, path).await?;
        let (v, tags) = blocking(&ctx, move || {
            let v = clip::embed_image(&img).map_err(model_error)?;
            let tags = clip::tags(&v, &tag_vectors().map_err(model_error)?);
            Ok((v, tags))
        })
        .await?;
        let st = app
            .api
            .store()
            .map_err(|e| StepError::transient(e.to_string()))?;
        keep(&st, ctx.resource.id, &key, &v)
            .map_err(|e| StepError::transient(format!("picture vectors: {e}")))?;
        let items: Vec<Value> = tags
            .iter()
            .map(|(label, p)| json!({"label": label, "confidence": (f64::from(*p) * 1000.0).round() / 1000.0}))
            .collect();
        let mut out = StepOutputs::default();
        if !items.is_empty() {
            out.derivatives.push(NewDerivative {
                kind: "tags".into(),
                key: key.clone(),
                data: Some(json!({"items": items, "model": clip::MODEL_NAME})),
                ..NewDerivative::default()
            });
            out.texts.push(NewText {
                kind: "tag".into(),
                text: tags.iter().map(|(l, _)| *l).collect::<Vec<_>>().join(", "),
                derivative: Some(format!("tags:{key}")),
                ..NewText::default()
            });
        }
        Ok(out
            .value("embedding", json!(v))
            .value("detections", Value::Array(items)))
    }
}

/// One keyframe read: the keyframe, its vector, its tags.
type FrameRead = (crate::vision::Picture, Vec<f32>, Vec<(&'static str, f32)>);

/// The step's outputs for keyframes: a `tags` derivative and words per keyframe (at its time, under the keyframe),
/// every tag in `detections` with its keyframe, and the keyframes' mean vector as `embedding`.
fn frames_outputs(read: &[FrameRead]) -> StepOutputs {
    let mut out = StepOutputs::default();
    let mut all = Vec::new();
    let mut mean: Vec<f32> = Vec::new();
    for (p, v, tags) in read {
        if mean.is_empty() {
            mean = vec![0.0; v.len()];
        }
        for (m, x) in mean.iter_mut().zip(v) {
            *m += x;
        }
        if tags.is_empty() {
            continue;
        }
        let items: Vec<Value> = tags
            .iter()
            .map(|(label, c)| json!({"label": label, "confidence": (f64::from(*c) * 1000.0).round() / 1000.0}))
            .collect();
        out.derivatives.push(NewDerivative {
            kind: "tags".into(),
            key: p.key.clone(),
            t0: p.t,
            parent: p.keyframe.then(|| format!("keyframe:{}", p.key)),
            data: Some(json!({"items": items, "model": clip::MODEL_NAME})),
            ..NewDerivative::default()
        });
        out.texts.push(NewText {
            kind: "tag".into(),
            text: tags.iter().map(|(l, _)| *l).collect::<Vec<_>>().join(", "),
            t0: p.t,
            derivative: Some(format!("tags:{}", p.key)),
            ..NewText::default()
        });
        for mut i in items {
            if let Some(o) = i.as_object_mut() {
                o.insert("key".into(), json!(p.key));
                o.insert("t".into(), json!(p.t));
            }
            all.push(i);
        }
    }
    let norm = mean.iter().map(|x| x * x).sum::<f32>().sqrt();
    if norm > 0.0 {
        for m in &mut mean {
            *m /= norm;
        }
    }
    out.value("embedding", json!(mean))
        .value("detections", Value::Array(all))
}

/// `search.images`: the pictures closest to words.
pub struct SearchImages {
    spec: StepSpec,
}

impl SearchImages {
    fn new() -> SearchImages {
        SearchImages {
            spec: StepSpec::new("search.images", 1, Class::Cpu)
                .title("Find pictures by words")
                .doc(
                    "The pictures that look most like what the words say (\"a whiteboard with a diagram\"), among \
                     those \"What it shows\" has read, most similar first.",
                )
                .group(GROUP)
                .role(Role::Query)
                .input(
                    Port::new("q", PortType::Text)
                        .optional()
                        .doc("the words (else the param)"),
                )
                .output(
                    Port::new("pictures", PortType::Json)
                        .doc("[{resource, key, title, similarity}]"),
                )
                .params(json!({
                    "type": "object",
                    "properties": {
                        "q": {"type": "string", "default": "", "title": "Words"},
                        "limit": {"type": "integer", "minimum": 1, "maximum": 500, "default": 50, "title": "At most"}
                    }
                }))
                .memo(false),
        }
    }
}

#[async_trait::async_trait]
impl Step for SearchImages {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(
        &self,
        ctx: StepCtx<'_>,
        inputs: Inputs,
    ) -> std::result::Result<StepOutputs, StepError> {
        let app = app_of(ctx.env)
            .ok_or_else(|| StepError::permanent("search.images runs only in the app"))?;
        let q = inputs
            .get("q")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .or_else(|| ctx.params["q"].as_str())
            .unwrap_or_default()
            .trim()
            .to_string();
        if q.is_empty() {
            return Err(StepError::permanent(
                "say what to look for: the q input or the node's param",
            )
            .with_kind("no words"));
        }
        let limit = ctx.params["limit"].as_u64().unwrap_or(50) as usize;
        let api = app.api.clone();
        let found = blocking(&ctx, move || {
            let st = api
                .store()
                .map_err(|e| StepError::transient(e.to_string()))?;
            search(&st, &q, limit).map_err(model_error)
        })
        .await?;
        Ok(StepOutputs::default().value("pictures", found["pictures"].clone()))
    }
}
