//! Scene search (ADR-089): a video's shots as vectors, found by words or by a picture.
//!
//! - The catalogue extension `fusion_scenes`: `shot_vectors`, one vector per shot of a video (`shots.embed` writes
//!   them: the mean of the CLIP vectors of the shot's frames, unit length), with the shot's start, end and the frame
//!   that stands for it.
//! - `GET /api/scenes/search?q=` (words) or `?resource=&key=` (like a picture or a video's frame);
//!   `POST /api/scenes/search {image: "<data URL or base64>"}` (like a still sent with the request). The shots closest
//!   first, each with its video, number, start and end, keyframe, caption (`shots.describe`), labels
//!   (`shots.classify`) and clip (`shots.clips`) when those ran; `indexed` says how many videos and shots are in.
//! - `search.scenes` (query): the same search from a flow.

use std::sync::Arc;

use base64::Engine;
use fusion_catalogue::Store;
use fusion_catalogue::extend::{Column, Extension, Schema, Step as SchemaStep};
use fusion_config::{PyError, Result};
use fusion_flow::step::{Class, Inputs, Step, StepCtx, StepOutputs, StepSpec};
use fusion_flow::{Port, PortType, Role, StepError};
use fusion_images::{ErrorKind, clip, faces};
use fusion_reads::api::{Api, Reply, Request};
use fusion_reads::db;
use fusion_resources::model::py_of_json;
use pycompat::Py;
use serde_json::{Value, json};

use crate::app_of;
use crate::meta::blocking;

pub const KEY: &str = "fusion_scenes";

const V1: &str = r#"
CREATE TABLE IF NOT EXISTS shot_vectors (
  id INTEGER PRIMARY KEY,
  resource_id INTEGER NOT NULL REFERENCES resources(id) ON DELETE CASCADE,
  shot INTEGER NOT NULL,              -- 1, 2, 3... in the video's order
  t0 REAL NOT NULL,                   -- the shot's start (s)
  t1 REAL,                            -- its end (s); NULL: the video's end
  key TEXT NOT NULL DEFAULT '',       -- the frame that stands for it (a keyframe's key, t=000012.345)
  model TEXT NOT NULL,                -- clip-vit-b32-q: vectors of another model are never compared
  emb BLOB NOT NULL,                  -- little-endian f32, unit length
  created REAL,
  UNIQUE(resource_id, shot, model));
CREATE INDEX IF NOT EXISTS shot_vectors_model ON shot_vectors(model);
"#;

const STEPS: &[SchemaStep] = &[SchemaStep {
    version: 1,
    sql: V1,
    tolerate: false,
}];

const COLUMNS: &[Column] = &[];

pub const SCHEMA: Schema = Schema {
    key: KEY,
    steps: STEPS,
    columns: COLUMNS,
};

pub const TABLES: [&str; 1] = ["shot_vectors"];

pub const EXTENSION: Extension = Extension {
    name: "fusion_scenes",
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

fn blob(v: &[f32]) -> Py {
    Py::Bytes(v.iter().flat_map(|x| x.to_le_bytes()).collect())
}

pub(crate) fn floats(v: &Py) -> Vec<f32> {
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

/// One shot's vector, as `shots.embed` keeps it.
#[derive(Debug, Clone, PartialEq)]
pub struct ShotVector {
    pub shot: i64,
    pub t0: f64,
    pub t1: Option<f64>,
    pub key: String,
    pub emb: Vec<f32>,
}

/// A video's shots, replacing those it had (from the same model): a video is cut one way at a time.
pub fn keep_shots(st: &Store, resource_id: i64, shots: &[ShotVector]) -> Result<()> {
    ensure(st)?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64());
    db::exec(
        st,
        "DELETE FROM shot_vectors WHERE resource_id = ? AND model = ?",
        &[
            Py::Int(resource_id.into()),
            Py::Str(clip::MODEL_NAME.into()),
        ],
    )?;
    for s in shots {
        db::exec(
            st,
            "INSERT INTO shot_vectors(resource_id, shot, t0, t1, key, model, emb, created) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
            &[
                Py::Int(resource_id.into()),
                Py::Int(s.shot.into()),
                Py::Float(s.t0),
                s.t1.map_or(Py::None, Py::Float),
                Py::Str(s.key.clone()),
                Py::Str(clip::MODEL_NAME.into()),
                blob(&s.emb),
                Py::Float(now),
            ],
        )?;
    }
    db::commit(st)
}

fn real(p: &Py) -> Option<f64> {
    match p {
        Py::Float(f) => Some(*f),
        Py::Int(_) => db::i(p).map(|i| i as f64),
        _ => None,
    }
}

fn text(p: &Py) -> String {
    match p {
        Py::None => String::new(),
        t => t.to_str(),
    }
}

/// How many videos and shots are in the index.
pub fn indexed(st: &Store) -> Result<Value> {
    if !SCHEMA.present(st)? {
        return Ok(json!({"videos": 0, "shots": 0}));
    }
    let row = db::one(
        st,
        "SELECT COUNT(DISTINCT resource_id) AS videos, COUNT(*) AS shots FROM shot_vectors WHERE model = ?",
        &[Py::Str(clip::MODEL_NAME.into())],
    )?;
    let n = |k: &str| row.as_ref().and_then(|r| db::i(db::at(r, k))).unwrap_or(0);
    Ok(json!({"videos": n("videos"), "shots": n("shots")}))
}

/// A derivative of the shot (`kind`, key `shot=NNN`): its id and data, the newest.
fn shot_derivative(st: &Store, rid: i64, kind: &str, shot: i64) -> Result<Option<(i64, Value)>> {
    let row = db::one(
        st,
        "SELECT id, data FROM derivatives WHERE resource_id = ? AND kind = ? AND key = ? ORDER BY id DESC LIMIT 1",
        &[
            Py::Int(rid.into()),
            Py::Str(kind.into()),
            Py::Str(crate::shots::shot_key(shot)),
        ],
    )?;
    Ok(row.and_then(|r| {
        let id = db::i(db::at(&r, "id"))?;
        let data = match db::at(&r, "data") {
            Py::Str(s) => serde_json::from_str(s).unwrap_or(Value::Null),
            _ => Value::Null,
        };
        Some((id, data))
    }))
}

/// The shots closest to a vector, most similar first (`min`: leave out those under it), each with what was found
/// about it.
pub fn nearest(st: &Store, v: &[f32], limit: usize, min: f32) -> Result<Value> {
    if !SCHEMA.present(st)? {
        return Ok(json!({"scenes": [], "indexed": {"videos": 0, "shots": 0}}));
    }
    let rows = db::all(
        st,
        "SELECT sv.resource_id, sv.shot, sv.t0, sv.t1, sv.key, sv.emb, r.title, \
         COALESCE(r.name, (SELECT m.name FROM media m WHERE m.id = r.media_id)) AS name, \
         (SELECT d.id FROM derivatives d WHERE d.resource_id = sv.resource_id AND d.kind = 'keyframe' \
          AND d.key = sv.key AND sv.key != '' ORDER BY d.id DESC LIMIT 1) AS frame \
         FROM shot_vectors sv LEFT JOIN resources r ON r.id = sv.resource_id WHERE sv.model = ?",
        &[Py::Str(clip::MODEL_NAME.into())],
    )?;
    let mut scored: Vec<(f32, &pycompat::Dict)> = rows
        .iter()
        .map(|r| (faces::cosine(v, &floats(db::at(r, "emb"))), r))
        .filter(|(s, _)| *s >= min)
        .collect();
    scored.sort_by(|a, b| b.0.total_cmp(&a.0));
    let mut out = Vec::new();
    for (s, d) in scored.into_iter().take(limit) {
        let r = d;
        let Some(rid) = db::i(db::at(r, "resource_id")) else {
            continue;
        };
        let shot = db::i(db::at(r, "shot")).unwrap_or(0);
        let frame = db::i(db::at(r, "frame"));
        let caption = shot_derivative(st, rid, "shot-caption", shot)?
            .and_then(|(_, d)| d.get("caption").and_then(Value::as_str).map(String::from));
        let labels = shot_derivative(st, rid, "shot-labels", shot)?
            .and_then(|(_, d)| d.get("labels").cloned())
            .unwrap_or(json!([]));
        let clip = shot_derivative(st, rid, "clip", shot)?
            .map(|(id, _)| format!("/api/resources/x{rid}/derivatives/{id}/file"));
        out.push(json!({
            "resource": format!("x{rid}"),
            "title": text(db::at(r, "title")),
            "name": text(db::at(r, "name")),
            "shot": shot,
            "start": real(db::at(r, "t0")),
            "end": real(db::at(r, "t1")),
            "key": text(db::at(r, "key")),
            "image": frame.map(|d| format!("/api/resources/x{rid}/derivatives/{d}/file")),
            "caption": caption,
            "labels": labels,
            "clip": clip,
            "similarity": (f64::from(s) * 1000.0).round() / 1000.0,
        }));
    }
    Ok(json!({"scenes": out, "indexed": indexed(st)?}))
}

/// The shots closest to words.
pub fn by_words(
    st: &Store,
    q: &str,
    limit: usize,
    min: f32,
) -> std::result::Result<Value, fusion_images::Error> {
    let v = clip::embed_texts(&[q.to_string()])?
        .into_iter()
        .next()
        .ok_or_else(|| fusion_images::Error::unreadable("the text model gave nothing back"))?;
    let mut out =
        nearest(st, &v, limit, min).map_err(|e| fusion_images::Error::io(e.to_string()))?;
    out["q"] = json!(q);
    Ok(out)
}

/// A picture's bytes (a data URL, or plain base64).
pub fn image_bytes(s: &str) -> std::result::Result<Vec<u8>, String> {
    let b64 = match s.split_once(";base64,") {
        Some((head, rest)) if head.starts_with("data:") => rest,
        _ => s,
    };
    base64::engine::general_purpose::STANDARD
        .decode(b64.trim().as_bytes())
        .map_err(|e| format!("image: not base64 ({e})"))
}

/// The shots closest to a picture sent as bytes.
pub fn by_image(
    st: &Store,
    bytes: &[u8],
    limit: usize,
    min: f32,
) -> std::result::Result<Value, fusion_images::Error> {
    let img = fusion_images::image::load_from_memory(bytes)
        .map_err(|e| fusion_images::Error::unreadable(format!("the picture can't be read: {e}")))?;
    let v = clip::embed_image(&img)?;
    nearest(st, &v, limit, min).map_err(|e| fusion_images::Error::io(e.to_string()))
}

// ------------------------------------------------------------------------------------------------ /api/scenes

pub const ROUTES: [&str; 2] = ["GET /api/scenes/search", "POST /api/scenes/search"];

/// A route of these, answered; None for any other (`fusion_reads::api::Extra`).
pub fn route(api: &Arc<Api>, route: &str, req: &Request) -> Option<Result<Reply>> {
    if !ROUTES.contains(&route) {
        return None;
    }
    Some(answer(api, route, req))
}

fn model_failure(e: fusion_images::Error) -> PyError {
    match e.kind {
        ErrorKind::Needs => PyError::new("RuntimeError", e.message),
        _ => PyError::new("ValueError", e.message),
    }
}

fn answer(api: &Arc<Api>, route: &str, req: &Request) -> Result<Reply> {
    let st = api.store()?;
    let limit = req.int_query("limit", 24)?.clamp(1, 500) as usize;
    let min = req
        .q("min")
        .and_then(|m| m.trim().parse::<f32>().ok())
        .unwrap_or(-1.0);
    let found = if route == "POST /api/scenes/search" {
        let body = req.json()?;
        let image = body
            .get(&Py::Str("image".into()))
            .map(Py::to_str)
            .unwrap_or_default();
        if image.trim().is_empty() {
            return Err(PyError::new(
                "ValueError",
                "image: the picture to look for, as a data URL",
            ));
        }
        let bytes = image_bytes(&image).map_err(|m| PyError::new("ValueError", m))?;
        by_image(&st, &bytes, limit, min).map_err(model_failure)?
    } else if let Some(q) = req.q_given("q").map(str::trim).filter(|q| !q.is_empty()) {
        by_words(&st, q, limit, min).map_err(model_failure)?
    } else if let Some(r) = req.q_given("resource") {
        let fusion_resources::Ref::Resource(rid) = fusion_resources::Ref::parse(r)? else {
            return Err(PyError::new(
                "ValueError",
                "resource: a picture's or video's x<id>",
            ));
        };
        crate::pictures::ensure(&st)?;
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
                format!(
                    "x{rid} has no picture vector yet: run What it shows (image.embed) over it"
                ),
            ));
        };
        nearest(&st, &floats(db::at(&row, "emb")), limit, min)?
    } else {
        // nothing asked: what's indexed, for the page's empty state
        json!({"scenes": [], "indexed": indexed(&st)?})
    };
    Ok(Reply::ok(py_of_json(&found)))
}

// ------------------------------------------------------------------------------------------------ search.scenes

pub fn steps() -> Vec<Arc<dyn Step>> {
    vec![Arc::new(SearchScenes::new())]
}

/// `search.scenes`: the shots closest to words, from a flow.
pub struct SearchScenes {
    spec: StepSpec,
}

impl SearchScenes {
    fn new() -> SearchScenes {
        SearchScenes {
            spec: StepSpec::new("search.scenes", 1, Class::Cpu)
                .title("Search scenes")
                .doc(
                    "Finds the shots of your videos closest to words (\"a dog running on a beach\"), from the scene \
                     index Shot vectors keeps (CLIP, on this computer). Each comes with its video, number, start and \
                     end, and its caption, labels and clip when those ran.",
                )
                .group("search")
                .role(Role::Query)
                .input(Port::new("query", PortType::Text).optional().doc("the words; without them, the node's own"))
                .output(Port::new("scenes", PortType::Json).doc("[{resource, shot, start, end, similarity, ...}]"))
                .params(json!({
                    "type": "object",
                    "properties": {
                        "query": {"type": "string", "default": "", "title": "Words"},
                        "limit": {"type": "integer", "minimum": 1, "maximum": 500, "default": 20, "title": "At most"},
                        "min": {"type": "number", "minimum": 0, "maximum": 1, "default": 0.2, "title": "At least this close"}
                    }
                })),
        }
    }
}

#[async_trait::async_trait]
impl Step for SearchScenes {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(
        &self,
        ctx: StepCtx<'_>,
        inputs: Inputs,
    ) -> std::result::Result<StepOutputs, StepError> {
        let app = app_of(ctx.env)
            .ok_or_else(|| StepError::permanent("search.scenes runs only in the app"))?;
        let q = inputs
            .get("query")
            .and_then(Value::as_str)
            .or_else(|| ctx.params.get("query").and_then(Value::as_str))
            .unwrap_or("")
            .trim()
            .to_string();
        if q.is_empty() {
            return Err(
                StepError::permanent("search.scenes: no words to look for").with_kind("params")
            );
        }
        let limit = ctx
            .params
            .get("limit")
            .and_then(Value::as_u64)
            .unwrap_or(20)
            .clamp(1, 500) as usize;
        let min = ctx.params.get("min").and_then(Value::as_f64).unwrap_or(0.2) as f32;
        let api = app.api.clone();
        let found = blocking(&ctx, move || {
            let st = api
                .store()
                .map_err(|e| StepError::transient(e.to_string()))?;
            by_words(&st, &q, limit, min).map_err(|e| match e.kind {
                ErrorKind::Needs => StepError::blocked("models", e.message),
                ErrorKind::Io => StepError::transient(e.message),
                ErrorKind::Unreadable => StepError::permanent(e.message),
            })
        })
        .await?;
        Ok(StepOutputs::default().value("scenes", found["scenes"].clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_urls_and_plain_base64_both_read() {
        assert_eq!(
            image_bytes("data:image/png;base64,AAEC").unwrap_or_default(),
            vec![0, 1, 2]
        );
        assert_eq!(image_bytes("AAEC").unwrap_or_default(), vec![0, 1, 2]);
        assert!(image_bytes("not base64!").is_err());
    }
}
