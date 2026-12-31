//! fusion-steps: Fusion's built-in flow steps and what the app needs around the flow engine (plan P4;
//! research/fusion-plan-2026-12-02.md §6, §8, §10; ADR-025).
//!
//! - [`pipeline`]: today's pipeline as steps. `source.watched_folders` (the watcher) and `pipeline.transcribe` (the
//!   whole batch, handed to the watcher's queue and waited for, never split up), and the five that run by themselves
//!   after each transcription (`out.archive_store`, `index.extra`, `index.spelling`, `graph.build`, `out.notify`).
//! - [`meta`]: small take-in steps usable in any flow: `meta.probe` (ffprobe's facts), `meta.fs` (what the file
//!   system says), `files.inspect` (triage's look: readable, empty, gone, iCloud, no permission).
//! - [`image`]: the picture nodes (P10, fusion-images): `image.decode`, `image.flatten`, `image.colors`,
//!   `image.codes`, `image.phash`, `image.meta` (EXIF) and `meta.place` (a GPS fix named offline).
//! - [`llm`]: the LLM executors (P7): `llm.prompt` (one call; text, or JSON checked against a schema), `llm.map` and
//!   `llm.reduce` (the AI workflows' map and reduce, through ai.rs), `llm.ask` (an answer citing numbered passages);
//!   through the app's client and its gate, a lane per server (`remote:llm:<server>`), tokens as the run's cost.
//! - [`http`]: the HTTP executor (P7): `http.request`, to the addresses flows.json's `http_allow` lets flows call.
//! - [`data`]: the dataset steps (P8): `data.select`, `data.topics`, `data.window`, `data.mask`, `data.pairs.llm`,
//!   `data.judge`, `data.filter`, `data.split`, `data.review` (the owner's gate), `data.version`, `data.export.jsonl`
//!   (fusion-datasets does the work).
//! - [`video`]: video's picture (P11, SC): `video.keyframes`, the frames worth keeping from a video (interval,
//!   scene changes, near-repeats dropped), at their time in it; who was speaking then is read from the transcript;
//!   `video.scenes`, the video cut into scenes from its keyframes (ADR-078).
//! - [`lookalike`]: near-copies, nearby and Find duplicates over pictures and video keyframes (ADR-078).
//! - [`screen_data`]: screen datasets (SC part 3; ADR-052): `data.frames`, a video's keyframes and their OCR text as
//!   examples for vision models (a picture, a prompt, the text on it), the pictures copied beside the export.
//! - [`vision`]: pictures (P10, P11; ADR-046): `image.ocr`, the text on keyframes or a picture (fusion-vision, pure Rust),
//!   kept as `ocr` results and searchable text at the frame's time.
//! - [`language`]: `lang.detect` and `text.names` (ADR-121): a file's language as a BCP-47 tag, and the names a
//!   document says read into the graph.
//! - [`meaning`]: `text.embed` (ADR-075): the text found in a file (pages, emails, OCR, captions) kept for search by
//!   meaning, beside the recordings' passages; in the default `document`, `email` and `video-frames` flows.
//! - [`audio`]: transcription as atomic nodes (ADR-061): `audio.decode`, `audio.measure`, `audio.restore`,
//!   `audio.denoise`, `audio.silence`, `audio.vad`, `audio.level`, `audio.cut`, `audio.speech_check`, `audio.print`,
//!   `asr.whisper`, `asr.sensevoice`, `voice.prints`; the audio between them is a `pcm` derivative.
//! - [`away`]: the steps that can run on a node or a rented machine instead of here (`run_on`; ADR-134).
//! - [`control`]: control flow (ADR-061): `control.if`, `control.switch`, `control.by_kind`, `control.merge`,
//!   `control.pick` and `flow.call` (another flow as a sub-flow); with the engine's `each` and `go`.
//! - [`approve`]: a person's approval (`flow.approve`): the run waits until someone approves or rejects (the
//!   Approvals page, Telegram's buttons, the API), with an optional timeout; every answer kept in approvals.json.
//! - [`restore`]: restoring and upscaling (ADR-059): `image.upscale` (Real-ESRGAN, pictures and keyframes),
//!   `image.restore_faces` (GFPGAN, or CodeFormer when picked) and `audio.restore_file` (the pipeline's repair chain,
//!   kept as a FLAC).
//! - [`making`]: a video ready to share or to work with (ADR-166): `video.subtitles`, `video.add_subtitles`,
//!   `media.parts`, `media.split`, `video.transcode`, `video.cues`; [`blur`]: `video.redact`, faces and private text
//!   blurred along a video; [`pressed`]: `video.spotlight`, the things pressed on blurred, or kept alone; [`cut`]: `media.cut`, a copy without
//!   the lines left out of the transcript.
//! - [`checks`]: quick checks by hand, for the Check page: how alike two things are, a text's tone, a passport photo.
//! - [`agent`]: `agent.run` ("AI agent"): an objective worked on with the chat's tools and sandboxed shell, under its
//!   own limits (turns, minutes, tokens, context, compaction), giving a structured answer (tags, items, metadata).
//! - [`evals`]: `eval.set` (a frozen version's held-out rows as a fixed eval set) and `eval.compare` (a base and a
//!   fine-tuned model asked the set's questions, scored against its answers, once per set and models).
//! - [`bench`]: benchmarks (ADR-083): `bench.simulate`, `bench.judge`, `bench.improve`, `bench.run`, the loop that
//!   makes trusted evaluation data for an agent (real and simulated conversations, expert labels, a calibrated judge,
//!   replies written again from feedback), and `/api/bench`.
//! - [`bodies`]: `image.pose` (17 points per person, ViTPose), `image.gaze` (where each face looks, who at whom;
//!   MobileGaze), `image.masks` (cut-outs, Segment Anything); [`sounds`]: `sound.embed` (CLAP vectors and sound
//!   tags every 10 seconds), `search.sounds` and `/api/sounds…` (ADR-088).
//! - [`mediapipe`] (ADR-135): Google's MediaPipe models: `image.hands`, `image.face_boxes`, `image.face_mesh`,
//!   `image.pose3d`, `image.whole_body`, `image.classify`, `image.look`, `image.cutout`, `image.touch`,
//!   `image.background` and `objects.follow`; [`sounds`] has `sound.classify`.
//! - [`judge`]: `llm.judge` ("Judge with a model"): each item scored 0 to 1 against the text, the doubtful ones on `low`.
//! - [`builtin`]: the built-in flows: `transcription`, today's pipeline as the engine shows it (read-only, cloneable,
//!   run by the watcher; the engine runs it only when asked, over a scope, by handing recordings to the watcher), and
//!   `dataset-work-tech`, the first dataset (work and tech Q&A from the owner's own voice), run when asked.
//! - [`files`]: user flows as `<home>/flows/<id>.json`, earlier versions in `<home>/flows/.history/<id>/`.
//! - [`settings`]: flows.json (the runner on or off, the lanes, `gpu_with_whisper`, `keep_done_days`, the derived and
//!   made stores).
//! - [`hooks`]: webhooks (ADR-062): `POST /hooks/<id>` starts a workflow or lets items waiting at `hook.wait` go on;
//!   the hooks in `<home>/hooks.json`, their tokens in the system's secret store; `/api/hooks…`.
//! - [`api`]: the `/api/flows…` routes over the process's runner (a handler for `fusion_reads::api::add_handler`).
//!
//! - [`chunk`], [`makedata`], [`prompts`] (ADR-090): datasets from documents, topics and pictures: `text.chunk`
//!   (markdown, recursive, fixed, code; cuts made by hand), `data.questions`, `data.answers` (with reasoning),
//!   `data.dialogue`, `data.ga`, `data.labels`, `data.tag`, `data.distill`, `eval.questions`, `data.image_qa`,
//!   `text.clean.llm`, and the home's prompt templates (`/api/prompts`, `/api/chunks`, `/api/labels`).
//!
//! Steps reach the app through `Host::as_any`, which the app's host answers with an [`App`].

#![forbid(unsafe_code)]
#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::todo,
        clippy::unimplemented
    )
)]

pub mod actions;
pub mod agent;
pub mod api;
pub mod approve;
pub mod audio;
pub mod away;
pub mod bench;
pub mod blur;
pub mod bodies;
pub mod budget;
pub mod builtin;
pub mod catchup;
pub mod checks;
pub mod chunk;
pub mod cli;
pub mod clips;
pub mod control;
pub mod cut;
pub mod data;
pub mod decide;
pub mod enlarge;
pub mod evals;
pub mod events;
pub mod everything;
pub mod export;
pub mod faces;
pub mod facts;
pub mod files;
pub mod film;
pub mod finder;
pub mod functions;
pub mod gemma;
pub mod gemma4;
pub mod happening;
pub mod hooks;
pub mod http;
pub mod image;
pub mod judge;
pub mod language;
pub mod listen;
pub mod live;
pub mod live_words;
pub mod llm;
pub mod lookalike;
pub mod loops;
pub mod make;
pub mod makedata;
pub mod making;
mod material;
pub mod meaning;
pub mod mediapipe;
pub mod meta;
pub mod metadata;
pub mod objects;
pub mod papers;
pub mod picture_ops;
pub mod pictures;
pub mod pii;
pub mod pipeline;
pub mod pressed;
pub mod prompts;
pub mod restore;
pub mod said;
pub mod scenes;
pub mod screen_data;
pub mod script;
pub mod search;
pub mod settings;
pub mod shelf;
pub mod shots;
pub mod sidecar;
pub mod sound;
pub mod sounds;
pub mod speak;
pub mod states;
pub mod task_tokens;
pub mod tune;
pub mod video;
pub mod vision;
pub mod voices;
pub mod who;
pub mod words;
pub mod writing;

use std::sync::Arc;

use fusion_flow::{Catalog, Problem, StepEnv};
use fusion_reads::api::Api;
use serde_json::Value;

/// The watcher's word on a recording (by its path) now: `queued`, `running`, or None (not in its hands).
pub type Progress = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;
/// What the watcher is doing, as `GET /api/watch` says it (None: not watching).
pub type Watching = Arc<dyn Fn() -> Option<Value> + Send + Sync>;
/// Asks a service that runs by itself to look now, by its name.
pub type Poke = Arc<dyn Fn(&str) + Send + Sync>;

/// What the app's host gives the built-in steps (and the flows API) through `Host::as_any`.
#[derive(Clone)]
pub struct App {
    pub api: Arc<Api>,
    pub progress: Progress,
    /// The built-in flow's numbers.
    pub watching: Watching,
    /// `copier`, `graph`.
    pub poke: Poke,
}

impl App {
    /// An app with no watcher (tests, a node without one): nothing in progress, nothing watched, pokes ignored.
    pub fn bare(api: Arc<Api>) -> App {
        App {
            api,
            progress: Arc::new(|_: &str| None),
            watching: Arc::new(|| None),
            poke: Arc::new(|_: &str| {}),
        }
    }
}

/// The app, from a step's environment (None: the host isn't the app's).
pub fn app_of(env: &StepEnv) -> Option<&App> {
    env.host.as_any().downcast_ref::<App>()
}

/// Every built-in step.
pub fn steps() -> Vec<Arc<dyn fusion_flow::Step>> {
    let mut out = pipeline::steps();
    out.extend(meta::steps());
    out.extend(image::steps());
    out.extend(faces::steps());
    out.extend(pictures::steps());
    out.extend(pii::steps());
    out.extend(objects::steps());
    out.extend(sidecar::steps());
    out.extend(llm::steps());
    out.extend(http::steps());
    out.extend(data::steps());
    out.extend(video::steps());
    out.extend(vision::steps());
    out.extend(screen_data::steps());
    out.extend(actions::steps());
    out.extend(control::steps());
    out.extend(loops::steps());
    out.push(Arc::new(approve::Approve::new()));
    out.extend(audio::steps());
    out.extend(cli::steps());
    // functions: Lambda handlers in sandboxes (ADR-106, ADR-114)
    out.extend(functions::steps());
    out.extend(restore::steps());
    out.extend(making::steps());
    out.extend(cut::steps());
    out.extend(blur::steps());
    out.extend(pressed::steps());
    out.extend(enlarge::steps());
    out.extend(listen::steps());
    out.extend(metadata::steps());
    out.extend(meaning::steps());
    // facts and questions in a file's text (ADR-118)
    out.extend(facts::steps());
    // what people said they would do for each other (ADR-144)
    out.extend(catchup::steps());
    out.extend(happening::steps());
    out.extend(said::steps());
    // whose document it is, suggested (ADR-148)
    out.extend(papers::steps());
    out.extend(language::steps());
    out.extend(search::steps());
    out.extend(voices::steps());
    out.extend(budget::steps());
    out.extend(agent::steps());
    out.extend(judge::steps());
    out.extend(evals::steps());
    out.extend(bench::nodes::steps());
    out.extend(hooks::steps());
    // the atomic nodes from the owner's analysis scripts (ADR-087)
    out.extend(clips::steps());
    out.extend(picture_ops::steps());
    out.extend(sound::steps());
    out.extend(words::steps());
    out.extend(writing::steps());
    out.extend(speak::steps());
    // making texts, recordings and pictures (P12, ADR-167)
    out.extend(make::steps());
    out.extend(film::steps());
    out.extend(tune::steps());
    out.extend(export::steps());
    // pose, gaze, cut-outs and sound search (ADR-088)
    out.extend(bodies::steps());
    out.extend(sounds::steps());
    out.extend(everything::steps());
    out.extend(decide::steps());
    out.push(Arc::new(gemma4::Ask::new()));
    // Google's MediaPipe models (ADR-135)
    out.extend(mediapipe::steps());
    out.extend(shots::steps());
    out.extend(scenes::steps());
    // making datasets from documents, topics and pictures (ADR-090)
    out.extend(chunk::steps());
    out.extend(makedata::steps());
    out.extend(states::steps());
    // the steps that wait (ADR-079): fusion-flow's own, as the engine wakes them
    out.push(Arc::new(fusion_flow::waits::Sleep::new()));
    out.push(Arc::new(fusion_flow::waits::WaitEvent::new()));
    out
}

/// The catalogue of built-in steps (the app adds the plugins' to it).
pub fn catalog() -> Result<Catalog, Vec<Problem>> {
    let mut cat = Catalog::new();
    for s in steps() {
        cat.register(s)?;
    }
    Ok(cat)
}

#[cfg(test)]
mod tests;
