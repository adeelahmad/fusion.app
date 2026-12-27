//! Search sounds by what they are (ADR-088): CLAP vectors and zero-shot sound tags, every 10 seconds of a recording
//! or a video's sound.
//!
//! - The catalogue extension `fusion_sounds`: `sound_vectors`, one CLAP vector per window (its start and end, in
//!   seconds of the recording).
//! - `sound.embed` (extract): each window's vector, kept for search, and its sound tags from a fixed list of everyday
//!   sounds (`dog barking`, `applause`, `rain`, `traffic`, `music`...) as results at their times and as words, so
//!   a keyword search for "applause" finds the moment too.
//! - `sound.classify` (extract, ADR-135): the sounds heard second by second, of YAMNet's 521 kinds.
//! - `search.sounds` (query), `GET /api/sounds/search?q=`: the recordings whose sound is closest to words ("a
//!   crowd cheering", "rain on a window"), each at its closest moment; `GET /api/sounds/similar?resource=&t=`:
//!   the recordings that sound like one moment of another.
//!
//! The tags name sounds, never a person: no one's voice, mood, age or gender (rule 6). Who is speaking stays with
//! the voiceprints (`voice.prints`).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use fusion_catalogue::Store;
use fusion_catalogue::extend::{Column, Extension, Schema, Step as SchemaStep};
use fusion_config::{PyError, Result};
use fusion_flow::step::{
    Class, Inputs, NewDerivative, NewFacts, NewText, Step, StepCtx, StepOutputs, StepSpec,
};
use fusion_flow::{FactSource, Port, PortType, Predicate, Role, StepError};
use fusion_ml::{clap, yamnet};
use fusion_reads::api::{Api, Reply, Request};
use fusion_reads::db;
use fusion_resources::model::py_of_json;
use pycompat::Py;
use serde_json::{Value, json};

use crate::app_of;
use crate::meta::blocking;

// ------------------------------------------------------------------------------------------------ the extension

pub const KEY: &str = "fusion_sounds";

const V1: &str = r#"
CREATE TABLE IF NOT EXISTS sound_vectors (
  id INTEGER PRIMARY KEY,
  resource_id INTEGER NOT NULL REFERENCES resources(id) ON DELETE CASCADE,
  t0 REAL NOT NULL,                   -- the window's start, seconds of the recording
  t1 REAL NOT NULL,                   -- and its end
  model TEXT NOT NULL,                -- clap-htsat-unfused-q: vectors of another model are never compared
  emb BLOB NOT NULL,                  -- little-endian f32, unit length
  created REAL,
  UNIQUE(resource_id, t0, model));
CREATE INDEX IF NOT EXISTS sound_vectors_model ON sound_vectors(model);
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

pub const TABLES: [&str; 1] = ["sound_vectors"];

pub const EXTENSION: Extension = Extension {
    name: "fusion_sounds",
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

// ------------------------------------------------------------------------------------------------ the tags

/// A tag is kept on a window when it takes at least this share of the window among all tags (a softmax of the
/// cosines at [`SCALE`]), and CLAP puts it at least [`TAG_FLOOR`] close: three at most. CLAP's cosines bunch
/// together and differ from sound to sound, so the share decides and the floor drops what is near nothing.
pub const TAG_AT: f32 = 0.25;
/// The cosine below which no tag is kept.
pub const TAG_FLOOR: f32 = 0.10;
/// The cosine below which a sound other than [`COMMON`] isn't kept. Speech CLAP doesn't recognise lands near "glass
/// breaking" or "call to prayer" (0.11 to 0.21 on real and made voices, with a share of up to 0.85), a real dog's
/// bark at 0.45 and more: a sound nobody would expect needs to be close, not only closest.
pub const RARE_FLOOR: f32 = 0.22;
/// What most recordings hold: kept from [`TAG_FLOOR`] on.
pub const COMMON: &[&str] = &["speech", "music", "beep"];
/// The softmax's scale over cosines.
pub const SCALE: f32 = 30.0;
/// A window quieter than this (RMS, about −50 dBFS) is tagged `quiet` and nothing else: CLAP guesses wildly on
/// near-silence.
pub const QUIET_RMS: f32 = 0.003;

/// How loud samples are (RMS).
pub fn rms(x: &[f32]) -> f32 {
    if x.is_empty() {
        return 0.0;
    }
    (x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32).sqrt()
}

/// A window's tags given its samples: `quiet` alone when it is near-silent, else [`tags`].
pub fn tags_heard(x: &[f32], v: &[f32], tag_vectors: &[Vec<f32>]) -> Vec<(&'static str, f32)> {
    if rms(x) < QUIET_RMS {
        return vec![("quiet", 1.0)];
    }
    tags(v, tag_vectors)
}

/// The tags: (label, what CLAP is asked; several prompts split by `|` are averaged). Sounds only: nothing about a
/// person's voice, mood, age or gender (speech is asked as a man, a woman and a person speaking together, and is only
/// ever `speech`).
pub const TAGS: &[(&str, &str)] = &[
    (
        "speech",
        "a man speaking|a woman speaking|a person speaking",
    ),
    ("music", "music playing"),
    ("singing", "someone singing"),
    ("guitar", "a guitar playing"),
    ("piano", "a piano playing"),
    ("drums", "drums playing"),
    ("applause", "applause and clapping"),
    ("cheering", "a crowd cheering"),
    ("crowd", "the noise of a crowd"),
    ("dog barking", "a dog barking"),
    ("cat", "a cat meowing"),
    ("birds", "birds singing"),
    ("rooster", "a rooster crowing"),
    ("traffic", "road traffic noise"),
    ("car horn", "a car horn honking"),
    ("siren", "a siren wailing"),
    ("train", "a train passing"),
    ("aeroplane", "an aeroplane flying over"),
    ("engine", "an engine running"),
    ("rain", "rain falling"),
    ("thunder", "thunder"),
    ("wind", "wind blowing"),
    ("water", "running water"),
    ("waves", "ocean waves"),
    ("footsteps", "footsteps"),
    ("door", "a door opening and closing"),
    ("knocking", "knocking on a door"),
    ("typing", "typing on a keyboard"),
    ("phone ringing", "a phone ringing"),
    ("alarm", "an alarm going off"),
    ("beep", "an electronic beep or tone"),
    ("clock", "a clock ticking"),
    ("vacuum cleaner", "a vacuum cleaner"),
    ("cooking", "food sizzling in a pan"),
    ("dishes", "dishes and cutlery clattering"),
    ("glass breaking", "glass breaking"),
    ("fireworks", "fireworks exploding"),
    ("call to prayer", "the call to prayer from a mosque"),
];

/// The tags' vectors, worked out once.
fn tag_vectors() -> std::result::Result<Vec<Vec<f32>>, fusion_ml::MlError> {
    static T: Mutex<Option<Vec<Vec<f32>>>> = Mutex::new(None);
    let mut got = T.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(v) = got.as_ref() {
        return Ok(v.clone());
    }
    let mut v = Vec::with_capacity(TAGS.len());
    for (_, prompts) in TAGS {
        let each: Vec<String> = prompts.split('|').map(str::to_string).collect();
        let vs = clap::embed_texts(&each)?;
        v.push(mean_unit(&vs));
    }
    *got = Some(v.clone());
    Ok(v)
}

/// The vectors' mean, unit length.
pub fn mean_unit(vs: &[Vec<f32>]) -> Vec<f32> {
    let mut m = vec![0.0f32; vs.first().map_or(0, Vec::len)];
    for v in vs {
        for (a, b) in m.iter_mut().zip(v) {
            *a += b;
        }
    }
    let n = m.iter().map(|x| x * x).sum::<f32>().sqrt();
    if n > 0.0 {
        for a in &mut m {
            *a /= n;
        }
    }
    m
}

/// The tags' vectors for the real-model tests (each tag's prompts averaged).
pub fn tag_vectors_for_tests() -> std::result::Result<Vec<Vec<f32>>, fusion_ml::MlError> {
    tag_vectors()
}

fn dot(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

/// A window's tags: each tag's share among all ([`SCALE`] softmax), those at [`TAG_AT`] or more whose cosine is at
/// least [`TAG_FLOOR`] ([`RARE_FLOOR`] for all but [`COMMON`]), three at most, surest first; the share is the confidence.
pub fn tags(v: &[f32], tag_vectors: &[Vec<f32>]) -> Vec<(&'static str, f32)> {
    let cos: Vec<f32> = tag_vectors.iter().map(|t| dot(v, t)).collect();
    let top = cos.iter().copied().fold(f32::MIN, f32::max);
    let exp: Vec<f32> = cos.iter().map(|c| (SCALE * (c - top)).exp()).collect();
    let sum: f32 = exp.iter().sum::<f32>().max(f32::EPSILON);
    let mut out: Vec<(&'static str, f32)> = TAGS
        .iter()
        .zip(cos.iter().zip(&exp))
        .map(|((label, _), (c, e))| (*label, *c, e / sum))
        .filter(|(l, c, p)| {
            let floor = if COMMON.contains(l) {
                TAG_FLOOR
            } else {
                RARE_FLOOR
            };
            *c >= floor && *p >= TAG_AT
        })
        .map(|(l, _, p)| (l, p))
        .collect();
    out.sort_by(|a, b| b.1.total_cmp(&a.1));
    out.truncate(3);
    out
}

/// One stretch where a tag holds: its label, from, to (seconds), its best closeness.
#[derive(Debug, Clone, PartialEq)]
pub struct Stretch {
    pub label: &'static str,
    pub t0: f64,
    pub t1: f64,
    pub confidence: f32,
}

/// A window's start and end (seconds) and the tags heard in it.
pub type Tagged = (f64, f64, Vec<(&'static str, f32)>);

/// Windows' tags (each window's from, to and tags, in order) as stretches: a tag on windows that touch is one
/// stretch, as sure as its surest window.
pub fn stretches(windows: &[Tagged]) -> Vec<Stretch> {
    let mut open: HashMap<&'static str, Stretch> = HashMap::new();
    let mut out = Vec::new();
    for (t0, t1, tags) in windows {
        let here: HashMap<&str, f32> = tags.iter().copied().collect();
        // a tag missing here closes its stretch
        let gone: Vec<&'static str> = open
            .keys()
            .filter(|k| !here.contains_key(*k))
            .copied()
            .collect();
        for k in gone {
            if let Some(s) = open.remove(k) {
                out.push(s);
            }
        }
        for (label, c) in tags {
            match open.get_mut(label) {
                Some(s) if (s.t1 - t0).abs() < 0.5 => {
                    s.t1 = *t1;
                    s.confidence = s.confidence.max(*c);
                }
                _ => {
                    if let Some(s) = open.insert(
                        label,
                        Stretch {
                            label,
                            t0: *t0,
                            t1: *t1,
                            confidence: *c,
                        },
                    ) {
                        out.push(s);
                    }
                }
            }
        }
    }
    out.extend(open.into_values());
    out.sort_by(|a, b| a.t0.total_cmp(&b.t0).then_with(|| a.label.cmp(b.label)));
    out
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

fn num(p: &Py) -> Option<f64> {
    match p {
        Py::Float(f) => Some(*f),
        Py::Int(_) => db::i(p).map(|i| i as f64),
        _ => None,
    }
}

/// Keeps a recording's windows (replacing every one it had from the same model).
pub fn keep(st: &Store, resource_id: i64, windows: &[(f64, f64, Vec<f32>)]) -> Result<()> {
    ensure(st)?;
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64());
    db::exec(
        st,
        "DELETE FROM sound_vectors WHERE resource_id = ? AND model = ?",
        &[
            Py::Int(resource_id.into()),
            Py::Str(clap::MODEL_NAME.into()),
        ],
    )?;
    for (t0, t1, v) in windows {
        db::exec(
            st,
            "INSERT INTO sound_vectors(resource_id, t0, t1, model, emb, created) VALUES (?, ?, ?, ?, ?, ?) \
             ON CONFLICT(resource_id, t0, model) DO UPDATE SET t1 = excluded.t1, emb = excluded.emb, \
             created = excluded.created",
            &[
                Py::Int(resource_id.into()),
                Py::Float(*t0),
                Py::Float(*t1),
                Py::Str(clap::MODEL_NAME.into()),
                blob(v),
                Py::Float(t),
            ],
        )?;
    }
    db::commit(st)
}

/// The recordings closest to a vector, each once at its closest moment, most similar first, leaving out `skip`.
pub fn nearest(st: &Store, v: &[f32], limit: usize, skip: Option<i64>) -> Result<Value> {
    if !SCHEMA.present(st)? {
        return Ok(json!({"sounds": []}));
    }
    let rows = db::all(
        st,
        "SELECT sv.resource_id, sv.t0, sv.t1, sv.emb, r.title, \
         COALESCE(r.name, (SELECT m.name FROM media m WHERE m.id = r.media_id)) AS name, r.kind, r.media_id \
         FROM sound_vectors sv LEFT JOIN resources r ON r.id = sv.resource_id WHERE sv.model = ?",
        &[Py::Str(clap::MODEL_NAME.into())],
    )?;
    let text = |p: &Py| match p {
        Py::None => String::new(),
        t => t.to_str(),
    };
    let mut best: HashMap<i64, (f32, Value)> = HashMap::new();
    for r in &rows {
        let Some(rid) = db::i(db::at(r, "resource_id")) else {
            continue;
        };
        if Some(rid) == skip {
            continue;
        }
        let s = dot(v, &floats(db::at(r, "emb")));
        if best.get(&rid).is_some_and(|(b, _)| *b >= s) {
            continue;
        }
        best.insert(
            rid,
            (
                s,
                json!({
                    "resource": format!("x{rid}"),
                    "media_id": db::i(db::at(r, "media_id")),
                    "title": text(db::at(r, "title")),
                    "name": text(db::at(r, "name")),
                    "kind": text(db::at(r, "kind")),
                    "t0": num(db::at(r, "t0")),
                    "t1": num(db::at(r, "t1")),
                    "similarity": (f64::from(s) * 1000.0).round() / 1000.0,
                }),
            ),
        );
    }
    let mut found: Vec<(i64, (f32, Value))> = best.into_iter().collect();
    found.sort_by(|a, b| b.1.0.total_cmp(&a.1.0).then(a.0.cmp(&b.0)));
    Ok(
        json!({"sounds": found.into_iter().take(limit).map(|(_, (_, hit))| hit).collect::<Vec<_>>()}),
    )
}

/// The recordings whose sound is closest to words.
pub fn search(st: &Store, q: &str, limit: usize) -> std::result::Result<Value, String> {
    let v = clap::embed_texts(&[q.to_string()])
        .map_err(|e| format!("the sound model didn't run: {}", e.0))?
        .into_iter()
        .next()
        .ok_or_else(|| "the sound model gave nothing back".to_string())?;
    let mut out = nearest(st, &v, limit, None).map_err(|e| e.to_string())?;
    out["q"] = json!(q);
    Ok(out)
}

// ------------------------------------------------------------------------------------------------ /api/sounds

pub const ROUTES: [&str; 2] = ["GET /api/sounds/search", "GET /api/sounds/similar"];

/// A route of these, answered; None for any other (`fusion_reads::api::Extra`).
pub fn route(api: &Arc<Api>, route: &str, req: &Request) -> Option<Result<Reply>> {
    if !ROUTES.contains(&route) {
        return None;
    }
    Some(answer(api, route, req))
}

fn answer(api: &Arc<Api>, route: &str, req: &Request) -> Result<Reply> {
    let st = api.store()?;
    let limit = req.int_query("limit", 50)?.clamp(1, 500) as usize;
    let found = if route == "GET /api/sounds/search" {
        let q = req.q("q").unwrap_or_default().trim().to_string();
        if q.is_empty() {
            return Err(PyError::new("ValueError", "q: the words to look for"));
        }
        search(&st, &q, limit).map_err(|e| PyError::new("RuntimeError", e))?
    } else {
        let r = fusion_resources::Ref::parse(req.q("resource").unwrap_or_default())?;
        let fusion_resources::Ref::Resource(rid) = r else {
            return Err(PyError::new("ValueError", "resource: a recording's x<id>"));
        };
        ensure(&st)?;
        let t: f64 = req
            .q("t")
            .and_then(|t| t.trim().parse().ok())
            .unwrap_or(0.0);
        // the window holding t (or the nearest one)
        let Some(row) = db::one(
            &st,
            "SELECT emb FROM sound_vectors WHERE resource_id = ? AND model = ? \
             ORDER BY CASE WHEN ? >= t0 AND ? < t1 THEN 0 ELSE 1 END, ABS(t0 - ?) LIMIT 1",
            &[
                Py::Int(rid.into()),
                Py::Str(clap::MODEL_NAME.into()),
                Py::Float(t),
                Py::Float(t),
                Py::Float(t),
            ],
        )?
        else {
            return Err(PyError::new(
                "LookupError",
                format!(
                    "x{rid} has no sound vectors yet: run sound.embed over it (the sounds workflow)"
                ),
            ));
        };
        nearest(&st, &floats(db::at(&row, "emb")), limit, Some(rid))?
    };
    Ok(Reply::ok(py_of_json(&found)))
}

// ------------------------------------------------------------------------------------------------ the nodes

pub fn steps() -> Vec<Arc<dyn Step>> {
    vec![
        Arc::new(Embed::new()),
        Arc::new(Classify::new()),
        Arc::new(SearchSounds::new()),
    ]
}

fn model_error(e: &fusion_ml::MlError) -> StepError {
    StepError::blocked("models", format!("the sound model didn't run: {}", e.0))
}

/// `sound.embed`: each 10 seconds' CLAP vector and sound tags.
pub struct Embed {
    spec: StepSpec,
}

impl Embed {
    fn new() -> Embed {
        Embed {
            spec: StepSpec::new("sound.embed", 1, Class::Cpu)
                .title("What it sounds like")
                .doc(
                    "Listens to the sound every 10 seconds with CLAP (on this computer; its models, 161 MB, \
                     download once): keeps a vector of each stretch, so words find the moment (\"applause\", \
                     \"rain on a window\", \"a dog barking\") and so do sounds like it, and tags it from a list of \
                     everyday sounds (music, applause, traffic, rain, typing, call to prayer...) as results at their \
                     times and as words. The tags name sounds, never anything about a person.",
                )
                .group("take-in/audio")
                .role(Role::Extract)
                .input(Port::new("audio", PortType::Pcm).doc("16 kHz mono audio (audio.decode's)"))
                .output(
                    Port::new("embedding", PortType::Embedding)
                        .doc("the sound's CLAP vector (the windows' mean, unit length)"),
                )
                .output(
                    Port::new("detections", PortType::Detections)
                        .doc("its sound tags: [{label, confidence, t0, t1}]"),
                )
                .params(json!({
                    "type": "object",
                    "properties": {
                        "every": {"type": "number", "minimum": 2, "maximum": 600, "default": 10,
                                  "title": "A window every (seconds)",
                                  "description": "10: back to back; more listens to less of a long recording"}
                    }
                }))
                .accepts(Predicate::Kind {
                    any: vec!["audio".into(), "video".into()],
                }),
        }
    }
}

/// One window heard: from, to (seconds of the recording), its vector, its tags.
type Heard = (f64, f64, Vec<f32>, Vec<(&'static str, f32)>);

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
            .ok_or_else(|| StepError::permanent("sound.embed runs only in the app"))?;
        let pcm = crate::audio::read_pcm(&ctx, &inputs)?;
        let every = ctx.params["every"]
            .as_f64()
            .unwrap_or(clap::WINDOW_SECONDS)
            .clamp(2.0, 600.0);
        let cancel = ctx.cancel.clone();
        let heard: Vec<Heard> = blocking(&ctx, move || {
            let (x, sr) = fusion_pipeline::work::read_mono(&pcm.file)
                .map_err(|e| StepError::permanent(format!("the audio: {}", e.message)))?;
            let sr = sr.max(1);
            let tv = tag_vectors().map_err(|e| model_error(&e))?;
            let per = (clap::WINDOW_SECONDS * f64::from(sr)) as usize;
            let step = (every * f64::from(sr)) as usize;
            let mut starts = vec![0usize];
            while starts
                .last()
                .is_some_and(|s| s + step + sr as usize <= x.len())
            {
                if let Some(s) = starts.last().copied() {
                    starts.push(s + step);
                }
            }
            let mut out = Vec::with_capacity(starts.len());
            for s in &starts {
                if cancel.is_cancelled() {
                    return Err(StepError::cancelled());
                }
                let e = (s + per).min(x.len());
                let piece = &x[*s..e];
                let wide = fusion_audio::resample::resample(piece, sr, clap::RATE)
                    .map_err(|e| StepError::permanent(format!("resampling: {}", e.message)))?;
                let v = clap::embed_audio(&wide).map_err(|e| model_error(&e))?;
                let t0 = crate::audio::to_original(&pcm.map, *s as f64 / f64::from(sr));
                let t1 = crate::audio::to_original(&pcm.map, e as f64 / f64::from(sr));
                let tags = tags_heard(piece, &v, &tv);
                out.push((t0, t1, v, tags));
            }
            Ok(out)
        })
        .await?;
        (ctx.progress)(1.0);
        let st = app
            .api
            .store()
            .map_err(|e| StepError::transient(e.to_string()))?;
        let kept: Vec<(f64, f64, Vec<f32>)> = heard
            .iter()
            .map(|(a, b, v, _)| (*a, *b, v.clone()))
            .collect();
        keep(&st, ctx.resource.id, &kept)
            .map_err(|e| StepError::transient(format!("sound vectors: {e}")))?;
        Ok(outputs(&heard))
    }
}

/// `sound.classify`: what is heard, second by second.
pub struct Classify {
    spec: StepSpec,
}

impl Classify {
    fn new() -> Classify {
        Classify {
            spec: StepSpec::new("sound.classify", 1, Class::Cpu)
                .title("Which sounds")
                .doc(
                    "Names the sounds heard, second by second, from 521 kinds (speech, music, dog, doorbell, siren, \
                     keyboard, rain...) with Google's YAMNet on this computer (its model, 4 MB, downloads once): \
                     each stretch of a sound with its times and how sure it is, as results and words. Quicker and \
                     finer in time than What it sounds like, which also finds sounds by any words. A voice is only \
                     ever Speech or Singing: whose voice it is, how old they are or how they feel is never said.",
                )
                .group("take-in/audio")
                .role(Role::Extract)
                .input(Port::new("audio", PortType::Pcm).doc("16 kHz mono audio (audio.decode's)"))
                .output(
                    Port::new("detections", PortType::Detections)
                        .doc("[{label, confidence, t0, t1}]: each stretch of each sound"),
                )
                .output(
                    Port::new("facts", PortType::Facts).doc("sounds: {label: seconds heard}"),
                )
                .params(json!({
                    "type": "object",
                    "properties": {
                        "min_confidence": {"type": "number", "minimum": 0.01, "maximum": 1, "default": 0.3,
                                           "title": "At least this sure"},
                        "max": {"type": "integer", "minimum": 1, "maximum": 20, "default": 3,
                                "title": "At most this many sounds at once"},
                        "only": {"type": "array", "items": {"type": "string"}, "default": [],
                                 "title": "Only these sounds", "description": "Empty: all of them"},
                        "never": {"type": "array", "items": {"type": "string"}, "default": ["Silence"],
                                  "title": "Never these sounds"}
                    }
                }))
                .accepts(Predicate::Kind {
                    any: vec!["audio".into(), "video".into()],
                }),
        }
    }
}

#[async_trait::async_trait]
impl Step for Classify {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(
        &self,
        ctx: StepCtx<'_>,
        inputs: Inputs,
    ) -> std::result::Result<StepOutputs, StepError> {
        let pcm = crate::audio::read_pcm(&ctx, &inputs)?;
        let at = crate::objects::certainty(ctx.params, 0.3);
        let most = crate::bodies::most(ctx.params, 3).min(20);
        let only = crate::mediapipe::names(ctx.params, "only");
        let never = match ctx.params.get("never") {
            None => vec!["silence".to_string()],
            Some(_) => crate::mediapipe::names(ctx.params, "never"),
        };
        let cancel = ctx.cancel.clone();
        let windows: Vec<Tagged> = blocking(&ctx, move || {
            let (x, sr) = fusion_pipeline::work::read_mono(&pcm.file)
                .map_err(|e| StepError::permanent(format!("the audio: {}", e.message)))?;
            let x = if sr == yamnet::RATE {
                x
            } else {
                fusion_audio::resample::resample(&x, sr.max(1), yamnet::RATE)
                    .map_err(|e| StepError::permanent(format!("resampling: {}", e.message)))?
            };
            let time =
                |i: usize| crate::audio::to_original(&pcm.map, i as f64 / f64::from(yamnet::RATE));
            let mut out = Vec::new();
            for (n, piece) in x.chunks(yamnet::WINDOW).enumerate() {
                if cancel.is_cancelled() {
                    return Err(StepError::cancelled());
                }
                // (a last bit shorter than a third of a second says little)
                if n > 0 && piece.len() < yamnet::WINDOW / 3 {
                    break;
                }
                let mut heard =
                    yamnet::classify(piece, at, usize::MAX).map_err(|e| model_error(&e))?;
                heard.retain(|(l, _)| crate::mediapipe::wanted(l, &only, &never));
                heard.truncate(most);
                let from = n * yamnet::WINDOW;
                out.push((time(from), time(from + piece.len()), heard));
            }
            Ok(out)
        })
        .await?;
        (ctx.progress)(1.0);
        Ok(classified(&windows))
    }
}

/// `sound.classify`'s outputs: the stretches as results at their times and as words, and how long each was heard.
fn classified(windows: &[Tagged]) -> StepOutputs {
    let mut out = StepOutputs::default();
    let found = stretches(windows);
    let items = stretch_items(&found);
    let mut long: std::collections::BTreeMap<&str, f64> = std::collections::BTreeMap::new();
    for s in &found {
        *long.entry(s.label).or_default() += s.t1 - s.t0;
    }
    let seconds: serde_json::Map<String, Value> = long
        .into_iter()
        .map(|(l, s)| (l.to_string(), json!((s * 10.0).round() / 10.0)))
        .collect();
    keep_stretches(
        &mut out,
        "sound_classes",
        yamnet::MODEL_NAME,
        &found,
        &items,
    );
    let facts = json!({"sounds": seconds});
    out.facts.push(NewFacts {
        source: FactSource::Derived,
        data: facts.clone(),
        confidence: None,
    });
    out.value("detections", Value::Array(items))
        .value("facts", facts)
}

/// Stretches as result items.
fn stretch_items(found: &[Stretch]) -> Vec<Value> {
    let r3 = |x: f64| (x * 1000.0).round() / 1000.0;
    found
        .iter()
        .map(|s| {
            json!({"label": s.label, "confidence": r3(f64::from(s.confidence)), "t0": r3(s.t0), "t1": r3(s.t1)})
        })
        .collect()
}

/// Stretches kept as a derivative of `kind`, and as words at each one's start, so a keyword search lands on the
/// moment.
fn keep_stretches(
    out: &mut StepOutputs,
    kind: &str,
    model: &str,
    found: &[Stretch],
    items: &[Value],
) {
    if items.is_empty() {
        return;
    }
    out.derivatives.push(NewDerivative {
        kind: kind.into(),
        key: String::new(),
        data: Some(json!({"items": items, "model": model})),
        ..NewDerivative::default()
    });
    let mut at: std::collections::BTreeMap<i64, Vec<&str>> = std::collections::BTreeMap::new();
    for s in found {
        at.entry((s.t0 * 1000.0) as i64).or_default().push(s.label);
    }
    for (ms, labels) in at {
        out.texts.push(NewText {
            kind: "sound".into(),
            text: labels.join(", "),
            t0: Some(ms as f64 / 1000.0),
            derivative: Some(format!("{kind}:")),
            ..NewText::default()
        });
    }
}

/// The step's outputs: a `sounds` derivative of the tags' stretches (their times), words per stretch at its time,
/// every stretch in `detections`, and the windows' mean vector as `embedding`.
fn outputs(heard: &[Heard]) -> StepOutputs {
    let mut out = StepOutputs::default();
    let windows: Vec<Tagged> = heard
        .iter()
        .map(|(a, b, _, t)| (*a, *b, t.clone()))
        .collect();
    let found = stretches(&windows);
    let items = stretch_items(&found);
    keep_stretches(&mut out, "sounds", clap::MODEL_NAME, &found, &items);
    let mut mean: Vec<f32> = Vec::new();
    for (_, _, v, _) in heard {
        if mean.is_empty() {
            mean = vec![0.0; v.len()];
        }
        for (m, x) in mean.iter_mut().zip(v) {
            *m += x;
        }
    }
    let norm = mean.iter().map(|x| x * x).sum::<f32>().sqrt();
    if norm > 0.0 {
        for m in &mut mean {
            *m /= norm;
        }
    }
    out.value("embedding", json!(mean))
        .value("detections", Value::Array(items))
}

/// `search.sounds`: the recordings whose sound is closest to words.
pub struct SearchSounds {
    spec: StepSpec,
}

impl SearchSounds {
    fn new() -> SearchSounds {
        SearchSounds {
            spec: StepSpec::new("search.sounds", 1, Class::Cpu)
                .title("Find sounds by words")
                .doc(
                    "The recordings and videos whose sound is most like what the words say (\"a crowd cheering\", \
                     \"rain on a window\"), each at its closest moment, among those \"What it sounds like\" has \
                     heard, most similar first.",
                )
                .group(crate::search::GROUP)
                .role(Role::Query)
                .input(
                    Port::new("q", PortType::Text)
                        .optional()
                        .doc("the words (else the param)"),
                )
                .output(
                    Port::new("sounds", PortType::Json)
                        .doc("[{resource, title, t0, t1, similarity}]"),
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
impl Step for SearchSounds {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(
        &self,
        ctx: StepCtx<'_>,
        inputs: Inputs,
    ) -> std::result::Result<StepOutputs, StepError> {
        let app = app_of(ctx.env)
            .ok_or_else(|| StepError::permanent("search.sounds runs only in the app"))?;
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
                "say what to listen for: the q input or the node's param",
            )
            .with_kind("no words"));
        }
        let limit = ctx.params["limit"].as_u64().unwrap_or(50) as usize;
        let api = app.api.clone();
        let found = blocking(&ctx, move || {
            let st = api
                .store()
                .map_err(|e| StepError::transient(e.to_string()))?;
            search(&st, &q, limit).map_err(|e| StepError::blocked("models", e))
        })
        .await?;
        Ok(StepOutputs::default().value("sounds", found["sounds"].clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn touching_windows_with_a_tag_are_one_stretch() {
        let w = vec![
            (0.0, 10.0, vec![("music", 0.4), ("speech", 0.32)]),
            (10.0, 20.0, vec![("music", 0.5)]),
            (20.0, 30.0, vec![("applause", 0.45)]),
            (30.0, 40.0, vec![("music", 0.35)]),
        ];
        let s = stretches(&w);
        let got: Vec<(&str, f64, f64)> = s.iter().map(|s| (s.label, s.t0, s.t1)).collect();
        assert_eq!(
            got,
            vec![
                ("music", 0.0, 20.0),
                ("speech", 0.0, 10.0),
                ("applause", 20.0, 30.0),
                ("music", 30.0, 40.0)
            ]
        );
        assert!((s[0].confidence - 0.5).abs() < 1e-6);
    }

    #[test]
    fn tags_are_the_closest_sounds_over_the_bar() {
        let n = TAGS.len();
        let one = |i: usize| {
            (0..n)
                .map(|k| if k == i { 1.0 } else { 0.0 })
                .collect::<Vec<f32>>()
        };
        let vectors: Vec<Vec<f32>> = (0..n).map(one).collect();
        let at = TAGS.iter().position(|t| t.0 == "applause").unwrap_or(0);
        let got = tags(&one(at), &vectors);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].0, "applause");
        assert!(got[0].1 > 0.99);
        // closest of all but not close: speech is kept, a sound nobody would expect isn't
        let far = |label: &str| {
            let i = TAGS.iter().position(|t| t.0 == label).unwrap_or(0);
            let v: Vec<f32> = one(i).iter().map(|x| x * 0.15).collect();
            tags(&v, &vectors)
        };
        assert_eq!(far("speech").len(), 1);
        assert!(far("glass breaking").is_empty());
        // nothing near any tag: no tag
        assert!(tags(&vec![0.0; n], &vectors).is_empty());
        let labels: std::collections::BTreeSet<&str> = TAGS.iter().map(|t| t.0).collect();
        assert_eq!(labels.len(), n, "a tag twice");
    }
}
