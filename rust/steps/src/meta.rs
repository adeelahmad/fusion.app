//! Small take-in steps any flow can use: what ffprobe says of a file (`meta.probe`), what the file system says
//! (`meta.fs`), and triage's look at it (`files.inspect`). Each writes facts with its source: the file's own word is
//! `embedded`, the file system's `fs`.
//!
//! A resource's file is its path, or for a part (an attachment, a message) the `content` derivative its parent's step
//! kept in the derived store.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use fusion_flow::step::{
    Class, Inputs, NewFacts, Readiness, Step, StepCtx, StepEnv, StepOutputs, StepSpec,
};
use fusion_flow::{FactSource, Port, PortType, Role, StepError};
use fusion_reads::db;
use fusion_resources::DerivedStore;
use pycompat::Py;
use serde_json::{Map, Value, json};

use crate::app_of;

pub fn steps() -> Vec<Arc<dyn Step>> {
    vec![
        Arc::new(Probe::new()),
        Arc::new(FsFacts::new()),
        Arc::new(Inspect::new()),
    ]
}

/// The file a step reads for a resource: its own path, else its `content` derivative's file (None: it has neither).
/// In a locked archive, and for a file in the vault, that's a readable copy in the step's work folder, which goes when the step is done.
pub fn file_of(ctx: &StepCtx<'_>) -> Option<PathBuf> {
    if let Some(p) = ctx.resource.path.as_deref().filter(|p| !p.is_empty()) {
        let p = PathBuf::from(p);
        // (a file in the vault: the step gets a readable copy too)
        if fusion_crypt::door::is_ours(&p) {
            return fusion_crypt::door::readable(&p, &ctx.work_dir)
                .map_err(|e| log::warn!("x{}: {e}", ctx.resource.id))
                .ok();
        }
        return Some(p);
    }
    let app = app_of(ctx.env)?;
    let st = app.api.store().ok()?;
    let row = db::one(
        &st,
        "SELECT file FROM derivatives WHERE resource_id = ? AND kind = 'content' AND file IS NOT NULL ORDER BY id DESC \
         LIMIT 1",
        &[Py::Int(ctx.resource.id.into())],
    )
    .ok()??;
    let file = db::at(&row, "file").to_str();
    let home = fusion_reads::api::home(&app.api);
    DerivedStore::for_home(&home, &app.api.env)
        .readable(&file, &ctx.work_dir)
        .map_err(|e| log::warn!("x{}: {}", ctx.resource.id, e.message))
        .ok()
}

fn no_file() -> StepError {
    StepError::permanent("this resource has no file to read").with_kind("no file")
}

/// Runs blocking work off the async threads, stopping early (its result dropped) when the item is cancelled.
pub(crate) async fn blocking<T: Send + 'static>(
    ctx: &StepCtx<'_>,
    f: impl FnOnce() -> Result<T, StepError> + Send + 'static,
) -> Result<T, StepError> {
    let task = tokio::task::spawn_blocking(move || {
        // (a model on its way: the step comes back for it, and its place is free for others meanwhile)
        match fusion_ml::fetch::not_waiting(f) {
            (_, Some(waits)) => Err(StepError::pending(10, waits)),
            (r, None) => r,
        }
    });
    tokio::select! {
        () = ctx.cancel.cancelled() => Err(StepError::cancelled()),
        done = task => match done {
            Ok(r) => r,
            Err(e) => Err(StepError::crash(format!("the step's work stopped: {e}"))),
        },
    }
}

// ------------------------------------------------------------------------------------------------ meta.probe

/// `meta.probe`: ffprobe's word on a file (its format, streams and tags) as the file's own facts.
pub struct Probe {
    spec: StepSpec,
}

/// ffprobe gets this long for a file.
const PROBE_TIMEOUT: Duration = Duration::from_secs(120);

impl Probe {
    fn new() -> Probe {
        Probe {
            spec: StepSpec::new("meta.probe", 1, Class::Io)
                .title("Probe (ffprobe)")
                .doc(
                    "What ffprobe reads of a file: its container and duration, its sound (codec, rate, channels) and \
                     picture (codec, size, frame rate, rotation), bit rate and every tag, kept as the file's own \
                     facts.",
                )
                .group("take-in/metadata")
                .role(Role::Meta)
                .input(Port::new("file", PortType::File).doc("the resource's file"))
                .output(Port::new("facts", PortType::Facts))
                .accepts(fusion_flow::Predicate::Kind {
                    any: vec!["audio".into(), "video".into(), "image".into()],
                }),
        }
    }
}

fn ffprobe() -> Option<String> {
    fusion_reads::tools::find("ffprobe", "")
}

/// ffprobe's JSON of a file (format and streams).
fn probe_json(exe: &str, path: &Path) -> Result<Value, StepError> {
    let mut child = Command::new(exe)
        .args([
            "-v",
            "error",
            "-print_format",
            "json",
            "-show_format",
            "-show_streams",
        ])
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| StepError::blocked("ffprobe", format!("ffprobe can't be started: {e}")))?;
    let mut out = child.stdout.take();
    let mut err = child.stderr.take();
    let reader = std::thread::spawn(move || {
        let mut text = Vec::new();
        if let Some(o) = out.as_mut() {
            let _ = o.read_to_end(&mut text);
        }
        text
    });
    let err_reader = std::thread::spawn(move || {
        let mut text = Vec::new();
        if let Some(e) = err.as_mut() {
            let _ = e.read_to_end(&mut text);
        }
        text
    });
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if started.elapsed() > PROBE_TIMEOUT => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(
                    StepError::transient("ffprobe took over 2 minutes").with_kind("timeout")
                );
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(e) => return Err(StepError::transient(format!("ffprobe: {e}"))),
        }
    };
    let text = reader.join().unwrap_or_default();
    let said = String::from_utf8_lossy(&err_reader.join().unwrap_or_default())
        .trim()
        .to_string();
    if !status.success() {
        let why = if said.is_empty() {
            format!("ffprobe ended with {status}")
        } else {
            said
        };
        return Err(StepError::permanent(why).with_kind("unreadable"));
    }
    serde_json::from_slice(&text)
        .map_err(|e| StepError::permanent(format!("ffprobe's answer: {e}")).with_kind("unreadable"))
}

fn num(v: Option<&Value>) -> Option<f64> {
    match v? {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

fn whole(v: Option<&Value>) -> Option<i64> {
    match v? {
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

/// `30000/1001` as 29.97.
fn rate(v: Option<&Value>) -> Option<f64> {
    let (a, b) = v?.as_str()?.split_once('/')?;
    let (a, b): (f64, f64) = (a.trim().parse().ok()?, b.trim().parse().ok()?);
    (b != 0.0 && a > 0.0).then(|| (a / b * 1000.0).round() / 1000.0)
}

/// The facts of ffprobe's JSON: duration, format, bit rate, the first sound and picture streams, tags (lower-case
/// keys; the container's, then each stream's not already there).
pub fn probe_facts(doc: &Value) -> Value {
    let empty = Map::new();
    let format = doc
        .get("format")
        .and_then(Value::as_object)
        .unwrap_or(&empty);
    let streams: Vec<&Map<String, Value>> = doc
        .get("streams")
        .and_then(Value::as_array)
        .map(|s| s.iter().filter_map(Value::as_object).collect())
        .unwrap_or_default();
    let audio = streams
        .iter()
        .find(|s| s.get("codec_type").and_then(Value::as_str) == Some("audio"));
    let video = streams.iter().find(|s| {
        s.get("codec_type").and_then(Value::as_str) == Some("video")
            && s.get("disposition")
                .and_then(|d| d.get("attached_pic"))
                .and_then(Value::as_i64)
                != Some(1)
    });
    let mut tags = Map::new();
    let mut take = |from: Option<&Value>| {
        if let Some(t) = from.and_then(Value::as_object) {
            for (k, v) in t {
                tags.entry(k.to_lowercase()).or_insert_with(|| v.clone());
            }
        }
    };
    take(format.get("tags"));
    for s in &streams {
        take(s.get("tags"));
    }
    let mut out = Map::new();
    let mut put = |k: &str, v: Option<Value>| {
        if let Some(v) = v.filter(|v| !v.is_null()) {
            out.insert(k.to_string(), v);
        }
    };
    put(
        "duration",
        num(format.get("duration"))
            .or_else(|| audio.and_then(|a| num(a.get("duration"))))
            .map(Value::from),
    );
    put("format_name", format.get("format_name").cloned());
    put("bit_rate", whole(format.get("bit_rate")).map(Value::from));
    put("has_audio", Some(Value::Bool(audio.is_some())));
    put("has_video", Some(Value::Bool(video.is_some())));
    if let Some(a) = audio {
        put("codec", a.get("codec_name").cloned());
        put("sample_rate", whole(a.get("sample_rate")).map(Value::from));
        put("channels", whole(a.get("channels")).map(Value::from));
    }
    if let Some(v) = video {
        put("video_codec", v.get("codec_name").cloned());
        put("width", whole(v.get("width")).map(Value::from));
        put("height", whole(v.get("height")).map(Value::from));
        put(
            "fps",
            rate(v.get("avg_frame_rate"))
                .or_else(|| rate(v.get("r_frame_rate")))
                .map(Value::from),
        );
        let rotation = v
            .get("tags")
            .and_then(|t| t.get("rotate"))
            .and_then(|r| whole(Some(r)))
            .or_else(|| {
                v.get("side_data_list")
                    .and_then(Value::as_array)
                    .and_then(|l| l.iter().find_map(|d| whole(d.get("rotation"))))
            });
        put("rotation", rotation.map(Value::from));
    }
    put("created", tags.get("creation_time").cloned());
    put("title", tags.get("title").cloned());
    if !tags.is_empty() {
        out.insert("tags".into(), Value::Object(tags));
    }
    Value::Object(out)
}

#[async_trait::async_trait]
impl Step for Probe {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    fn ready(&self, _env: &StepEnv) -> Readiness {
        if ffprobe().is_some() {
            Readiness::Ready
        } else {
            Readiness::Blocked("ffprobe".into())
        }
    }

    async fn run(&self, ctx: StepCtx<'_>, _inputs: Inputs) -> Result<StepOutputs, StepError> {
        let path = file_of(&ctx).ok_or_else(no_file)?;
        let Some(exe) = ffprobe() else {
            return Err(StepError::blocked(
                "ffprobe",
                "ffprobe isn't installed (it comes with ffmpeg)",
            ));
        };
        let doc = blocking(&ctx, move || probe_json(&exe, &path)).await?;
        let facts = probe_facts(&doc);
        Ok(StepOutputs {
            facts: vec![NewFacts {
                source: FactSource::Embedded,
                data: facts.clone(),
                confidence: None,
            }],
            ..StepOutputs::default()
        }
        .value("facts", facts))
    }
}

// ------------------------------------------------------------------------------------------------ meta.fs

/// `meta.fs`: what the file system says of a file (its times, owner, mode, inode, extended attributes, Finder tags
/// and Spotlight's comment), as `fs` facts.
pub struct FsFacts {
    spec: StepSpec,
}

impl FsFacts {
    fn new() -> FsFacts {
        FsFacts {
            spec: StepSpec::new("meta.fs", 1, Class::Io)
                .title("File system facts")
                .doc(
                    "What the file system says of a file: its times (created, changed, opened), size, owner, mode, \
                     inode, extended attributes, Finder tags and Spotlight's comment where there are any.",
                )
                .group("take-in/metadata")
                .role(Role::Meta)
                .input(Port::new("file", PortType::File).doc("the resource's file"))
                .output(Port::new("facts", PortType::Facts))
                .memo(false),
        }
    }
}

#[async_trait::async_trait]
impl Step for FsFacts {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, _inputs: Inputs) -> Result<StepOutputs, StepError> {
        let path = file_of(&ctx).ok_or_else(no_file)?;
        let state = ctx.env.host.file_state(&path);
        if state != fusion_flow::FileState::Ok {
            return Err(StepError::from_file(state));
        }
        let shown = path.to_string_lossy().into_owned();
        let got = blocking(&ctx, move || {
            fusion_reads::fsmeta::capture(&shown).map_err(|e| {
                StepError::from_python(e.kind, &e.message, fusion_reads::jobs::passing(&e))
            })
        })
        .await?;
        let facts = match pycompat::to_json(&got) {
            Value::Object(m) => Value::Object(m),
            other => json!({"fs": other}),
        };
        Ok(StepOutputs {
            facts: vec![NewFacts {
                source: FactSource::Fs,
                data: facts.clone(),
                confidence: None,
            }],
            ..StepOutputs::default()
        }
        .value("facts", facts))
    }
}

// ------------------------------------------------------------------------------------------------ files.inspect

/// `files.inspect`: triage's look at a file (readable, empty, gone, an iCloud placeholder, no permission,
/// unreadable), as an `fs` fact `state`; it doesn't fail on what it finds.
pub struct Inspect {
    spec: StepSpec,
}

impl Inspect {
    fn new() -> Inspect {
        Inspect {
            spec: StepSpec::new("files.inspect", 1, Class::Io)
                .title("Inspect the file")
                .doc(
                    "Triage's look at a file, without reading it: readable, empty (0 bytes), gone, in iCloud only, no \
                     permission, or unreadable. The answer is the fact `state`, so a flow can route on it.",
                )
                .group("take-in/files")
                .role(Role::Meta)
                .input(Port::new("file", PortType::File).doc("the resource's file"))
                .output(Port::new("facts", PortType::Facts))
                .memo(false),
        }
    }
}

#[async_trait::async_trait]
impl Step for Inspect {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, _inputs: Inputs) -> Result<StepOutputs, StepError> {
        let state = match file_of(&ctx) {
            Some(path) => ctx.env.host.file_state(&path),
            None => fusion_flow::FileState::Gone,
        };
        let facts = json!({"state": state.id()});
        Ok(StepOutputs {
            facts: vec![NewFacts {
                source: FactSource::Fs,
                data: facts.clone(),
                confidence: None,
            }],
            ..StepOutputs::default()
        }
        .value("facts", facts))
    }
}
