//! Today's pipeline as steps (research/fusion-plan-2026-12-02.md §8). The watcher and the batch run exactly as they
//! do without Fusion's engine: `source.watched_folders` is the watcher, `pipeline.transcribe` is the whole batch
//! (`<exe> --json --files-from LIST`), never split into steps of its own, because its single-threaded runtime, GPU
//! lanes, deferral, parking and checkpoints are where its speed comes from. The five after it run by themselves after
//! each transcription (the copier poked when the watcher finishes, the catalogue's upkeep, the graph keeper, the
//! notifier); as nodes they ask the service to look now where there is one to ask.
//!
//! In a flow run by hand, `pipeline.transcribe` hands each recording to the watcher's queue (as `POST /api/watch/add`)
//! and waits while the watcher has it; then the recording's `results` row says how it went. Cancelled while queued, the
//! recording is taken out of the queue; one already running finishes in the watcher.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use fusion_flow::step::{
    Class, FileState, Inputs, Readiness, Role, Step, StepCtx, StepEnv, StepOutputs, StepSpec,
};
use fusion_flow::{Port, PortType, Predicate, StepError};
use fusion_reads::api::Api;
use fusion_reads::db;
use pycompat::Py;
use serde_json::{Value, json};

use crate::app_of;

/// The steps of today's pipeline.
pub fn steps() -> Vec<Arc<dyn Step>> {
    vec![
        Arc::new(WatchedFolders::new()),
        Arc::new(Transcribe::new()),
        Arc::new(ByItself::archive_store()),
        Arc::new(ByItself::index_extra()),
        Arc::new(ByItself::index_spelling()),
        Arc::new(ByItself::graph_build()),
        Arc::new(ByItself::notify()),
    ]
}

fn recordings() -> Predicate {
    Predicate::Kind {
        any: vec!["audio".into(), "video".into()],
    }
}

/// A recording's file: its path, or None (a resource without one).
fn path_of(ctx: &StepCtx<'_>) -> Option<PathBuf> {
    ctx.resource
        .path
        .as_deref()
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
}

/// `source.watched_folders`: the watcher. In a flow run by hand it passes on the recordings of the run's scope whose
/// files can be read (an iCloud placeholder waits for its download; empty, gone and unreadable files fail).
pub struct WatchedFolders {
    spec: StepSpec,
}

impl WatchedFolders {
    fn new() -> WatchedFolders {
        WatchedFolders {
            spec: StepSpec::new("source.watched_folders", 1, Class::Io)
                .title("Watched folders")
                .doc(
                    "Today's watcher: it finds recordings in the watched folders (local ones and remotes), waits for \
                     them to settle, claims them among this node's peers and fetches remote ones, then hands them to \
                     transcription. In a flow run by hand it passes on the recordings of the run whose files can be \
                     read.",
                )
                .group("take-in/sources")
                .role(Role::Source)
                .output(Port::new("resource", PortType::Resource).doc("the recording"))
                .accepts(recordings())
                .memo(false),
        }
    }
}

#[async_trait::async_trait]
impl Step for WatchedFolders {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, _inputs: Inputs) -> Result<StepOutputs, StepError> {
        let Some(path) = path_of(&ctx) else {
            return Err(StepError::permanent("this recording has no file").with_kind("gone"));
        };
        let state = ctx.env.host.file_state(&path);
        if state != FileState::Ok {
            return Err(StepError::from_file(state));
        }
        let view = serde_json::to_value(ctx.resource).unwrap_or(Value::Null);
        Ok(StepOutputs::default().value("resource", view))
    }
}

/// How a recording's transcription stands in the catalogue (its `results` row).
#[derive(Clone, Debug, PartialEq)]
struct Outcome {
    kind: Option<String>,
    status: Option<String>,
    language: Option<String>,
    updated: Option<f64>,
    segments: i64,
    speakers: i64,
    voices: Vec<String>,
    duration: Option<f64>,
}

fn text(v: &Py) -> Option<String> {
    match v {
        Py::None => None,
        v => Some(v.to_str()),
    }
}

/// The recording's outcome now (None: no row for it yet).
fn outcome(api: &Api, media_id: i64) -> fusion_config::Result<Option<Outcome>> {
    let st = api.store()?;
    let Some(r) = db::one(
        &st,
        "SELECT r.kind, r.status, r.language, r.updated, m.duration, \
         (SELECT COUNT(*) FROM segments WHERE media_id = r.media_id) AS segments, \
         (SELECT COUNT(*) FROM speakers WHERE media_id = r.media_id) AS speakers \
         FROM results r JOIN media m ON m.id = r.media_id WHERE r.media_id = ?",
        &[Py::Int(media_id.into())],
    )?
    else {
        return Ok(None);
    };
    let voices = db::all(
        &st,
        "SELECT DISTINCT v.name FROM speakers s JOIN voices v ON v.id = s.voice_id WHERE s.media_id = ? ORDER BY v.name",
        &[Py::Int(media_id.into())],
    )?
    .iter()
    .filter_map(|v| text(db::at(v, "name")))
    .collect();
    Ok(Some(Outcome {
        kind: text(db::at(&r, "kind")),
        status: text(db::at(&r, "status")),
        language: text(db::at(&r, "language")),
        updated: fusion_reads::py::number(db::at(&r, "updated")),
        segments: db::i(db::at(&r, "segments")).unwrap_or(0),
        speakers: db::i(db::at(&r, "speakers")).unwrap_or(0),
        voices,
        duration: fusion_reads::py::number(db::at(&r, "duration")),
    }))
}

async fn outcome_now(api: &Arc<Api>, media_id: i64) -> Result<Option<Outcome>, StepError> {
    let api = api.clone();
    match tokio::task::spawn_blocking(move || outcome(&api, media_id)).await {
        Ok(Ok(o)) => Ok(o),
        Ok(Err(e)) => Err(StepError::from_python(
            e.kind,
            &e.message,
            fusion_reads::jobs::passing(&e),
        )),
        Err(e) => Err(StepError::crash(format!(
            "reading the recording's result: {e}"
        ))),
    }
}

/// `pipeline.transcribe`: the whole batch, through the watcher.
pub struct Transcribe {
    spec: StepSpec,
}

impl Transcribe {
    fn new() -> Transcribe {
        Transcribe {
            spec: StepSpec::new("pipeline.transcribe", 1, Class::Remote)
                .title("Transcribe (the batch)")
                .doc(
                    "The whole transcription as one step: decide, metadata, prepare (decode, level, restore, silence), the \
                     same sound, parts heard before, the speech check, voiceprints and speakers, the language probe, \
                     whisper in pieces with checkpoints, the outputs (txt, srt, dialog, json), the catalogue's rows and \
                     the listening copy, the print, the translation. It runs as it always has: the recording goes into \
                     the watcher's queue (as Add to queue does) and the step waits while the watcher has it.",
                )
                .group("take-in/pipeline")
                .role(Role::Extract)
                .remote("watcher")
                .input(Port::new("audio", PortType::Audio).doc("the recording"))
                .output(Port::new("transcript", PortType::Transcript).doc("how it went: kind, status, language, lines"))
                .output(Port::new("speakers", PortType::Speakers).doc("its speakers and the voices named"))
                .output(Port::new("facts", PortType::Facts).doc("duration and language"))
                .accepts(recordings())
                .memo(false),
        }
    }

    fn values(media_id: i64, o: &Outcome) -> StepOutputs {
        StepOutputs::default()
            .value(
                "transcript",
                json!({"media": media_id, "kind": o.kind, "status": o.status, "language": o.language,
                       "lines": o.segments, "updated": o.updated}),
            )
            .value(
                "speakers",
                json!({"media": media_id, "speakers": o.speakers, "voices": o.voices}),
            )
            .value(
                "facts",
                json!({"media": media_id, "duration": o.duration, "language": o.language, "kind": o.kind}),
            )
    }
}

/// How often the watcher is asked about a recording: often at first, then every 2 s.
fn poll_after(since: Duration) -> Duration {
    if since < Duration::from_secs(5) {
        Duration::from_millis(200)
    } else {
        Duration::from_secs(2)
    }
}

/// How long a recording handed over may stay out of the watcher's sight before its result is taken as it is.
const UNSEEN: Duration = Duration::from_secs(30);

#[async_trait::async_trait]
impl Step for Transcribe {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    fn ready(&self, env: &StepEnv) -> Readiness {
        if app_of(env).is_some() {
            Readiness::Ready
        } else {
            Readiness::Blocked("watcher".into())
        }
    }

    async fn run(&self, ctx: StepCtx<'_>, _inputs: Inputs) -> Result<StepOutputs, StepError> {
        let Some(app) = app_of(ctx.env) else {
            return Err(StepError::blocked(
                "watcher",
                "the app's watcher isn't here",
            ));
        };
        let Some(media_id) = ctx.resource.media_id else {
            return Err(StepError::permanent("only recordings are transcribed").with_kind("kind"));
        };
        let Some(path) = path_of(&ctx) else {
            return Err(StepError::permanent("this recording has no file").with_kind("gone"));
        };
        if fusion_crypt::door::is_ours(&path) {
            return Err(StepError::permanent(
                "this recording is in the vault. Take it out to transcribe it",
            )
            .with_kind("vault"));
        }
        let host = &ctx.env.host;
        let state = host.file_state(&path);
        if state != FileState::Ok {
            return Err(StepError::from_file(state));
        }
        let shown = path.to_string_lossy().into_owned();
        let before = outcome_now(&app.api, media_id)
            .await?
            .and_then(|o| o.updated);
        host.transcribe(&shown)
            .map_err(|e| StepError::transient(e).with_kind("watcher"))?;
        let handed = Instant::now();
        let mut seen = false;
        loop {
            tokio::select! {
                () = ctx.cancel.cancelled() => {
                    // (still queued: out of the queue; running: it finishes in the watcher)
                    host.unqueue(&shown);
                    return Err(StepError::cancelled());
                }
                () = tokio::time::sleep(poll_after(handed.elapsed())) => {}
            }
            if let Some(state) = (app.progress)(&shown) {
                seen = true;
                (ctx.progress)(if state == "running" { 0.5 } else { 0.05 });
                continue;
            }
            let now = outcome_now(&app.api, media_id).await?;
            let changed = now.as_ref().and_then(|o| o.updated) != before;
            if !(changed || seen || handed.elapsed() > UNSEEN) {
                continue;
            }
            return match now {
                None => Err(StepError::permanent(
                    "the watcher let it go without a result (System › Logs › runs says why)",
                )
                .with_kind("no result")),
                Some(o) if o.kind.as_deref() == Some("failed") => Err(StepError::permanent(
                    o.status
                        .clone()
                        .unwrap_or_else(|| "the transcription failed".into()),
                )
                .with_kind("failed")),
                Some(o) => Ok(Self::values(media_id, &o)),
            };
        }
    }
}

/// A step of today's pipeline that runs by itself after each transcription; as a node it asks its service to look now
/// (when there's one to ask) and says it's done.
pub struct ByItself {
    spec: StepSpec,
    poke: Option<&'static str>,
}

impl ByItself {
    fn new(
        kind: &str,
        title: &str,
        doc: &str,
        group: &str,
        input: Port,
        poke: Option<&'static str>,
    ) -> ByItself {
        let mut spec = StepSpec::new(kind, 1, Class::Io)
            .title(title)
            .doc(doc)
            .group(group)
            // (the copier and the notifier send; the indexes and the graph read the recording's meaning)
            .role(if kind.starts_with("out.") {
                Role::Output
            } else {
                Role::Extract
            })
            .input(input)
            .output(Port::new("done", PortType::Signal))
            .memo(false);
        if kind.starts_with("out.") || kind == "index.extra" {
            spec = spec.input(Port::new("resource", PortType::Resource).doc("the recording"));
        }
        ByItself { spec, poke }
    }

    fn archive_store() -> ByItself {
        ByItself::new(
            "out.archive_store",
            "Archive store",
            "The copier: when the watcher finishes a run it is asked to look, and it copies new recordings and their \
             transcripts to the archive store (Settings › Storage). As a node it asks the copier to look now.",
            "outputs",
            Port::new("after", PortType::Signal).doc("after the transcription"),
            Some("copier"),
        )
    }

    fn index_extra() -> ByItself {
        ByItself::new(
            "index.extra",
            "Search index",
            "The catalogue's upkeep indexes a recording's notes, fields, AI notes and versions whenever they change, by \
             itself. As a node it has nothing to add.",
            "take-in/index",
            Port::new("after", PortType::Signal).doc("after the transcription"),
            None,
        )
    }

    fn index_spelling() -> ByItself {
        ByItself::new(
            "index.spelling",
            "Spelling index",
            "Words spelled otherwise (the search's near words) follow the catalogue by themselves. As a node it has \
             nothing to add.",
            "take-in/index",
            Port::new("transcript", PortType::Transcript),
            None,
        )
    }

    fn graph_build() -> ByItself {
        ByItself::new(
            "graph.build",
            "Knowledge graph",
            "The graph keeper reads new and changed recordings by itself (people, places and things, DBpedia links) \
             unless it's turned off. As a node it asks the keeper to look now.",
            "take-in/graph",
            Port::new("transcript", PortType::Transcript),
            Some("graph"),
        )
    }

    fn notify() -> ByItself {
        ByItself::new(
            "out.notify",
            "Notifications",
            "The notifier tells of finished and failed recordings by itself (and Telegram, when it's set up). As a \
             node it has nothing to add.",
            "outputs",
            Port::new("event", PortType::Json),
            None,
        )
    }
}

#[async_trait::async_trait]
impl Step for ByItself {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, _inputs: Inputs) -> Result<StepOutputs, StepError> {
        if let (Some(name), Some(app)) = (self.poke, app_of(ctx.env)) {
            (app.poke)(name);
        }
        Ok(StepOutputs::default().value("done", Value::Bool(true)))
    }
}
