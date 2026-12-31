//! The batch (pipeline.py's `Batch`): find media -> decide (skip / backup / redo) -> prepare (decode,
//! measure, restore, denoise, silence removal, level) -> speech check (inaVAMOS + Silero, one pass) ->
//! whisper.cpp (language probe first; English deferred or, with only_urdu, left for later) +
//! voiceprints in parallel -> cleanup -> outputs (txt, srt, dialog, json) -> translation, with
//! everything recorded in the catalogue.
//!
//! Runtime: one thread runs the batch's event loop (a tokio current-thread runtime, as the original's
//! asyncio loop), driving ffmpeg as async subprocesses and whisper.cpp (at most `workers` at once).
//! At most workers + cpu_workers files are in flight. VAD, classification, voiceprints, restoration and
//! translation run on worker threads, a free one always going to the most urgent call. Ctrl-C once:
//! finish what's on the GPU; twice: kill everything and exit at once.

mod files;
mod gaps;
mod prints;
pub mod stages;
mod voices;

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use fusion_audio as A;
use fusion_catalogue::Store;
use fusion_config::{PyError, Settings};
use pycompat::{Dict, Py};

use crate::markers::Resume;
use crate::report::{Reporter, State, now};
use crate::sched::{Gate, Item, Resizable, WorkQueue};
use crate::tools::{Children, ToolError};
use crate::work::{Models, Voiceprints, number, text};

pub const EXIT_INTERRUPTED: i32 = 130;
/// Silero must keep at least this share of inaVAMOS's speech, else VAD is skipped.
pub const VAD_AGREEMENT_MIN: f64 = 0.5;
/// Where Silero hears less than this many seconds of speech in a file, a line has to be sure to be kept: a voice is
/// heard by Silero even where the noise is six times as strong, and what Whisper makes up over waves or a machine is less
/// sure, or the same line again and again.
pub const HARDLY_ANY_SPEECH_S: f64 = 1.0;
/// How sure Whisper has to be of a line, on average over its words, in such a file.
pub const SURE_OVER_NOISE: f32 = 0.75;
/// Files the catalogue is asked about at once (scan).
pub const SCAN_BATCH: usize = 500;
/// Files probed for their length (scan); the rest are estimated from their size...
pub const PROBE_MAX: usize = 400;
/// ...the first of them in list order, so the ETA has numbers early.
pub const PROBE_FIRST: usize = 24;

fn s(v: &str) -> Py {
    Py::Str(v.into())
}

fn int(v: i64) -> Py {
    Py::Int(v.into())
}

fn round(x: f64, n: usize) -> f64 {
    pycompat::round_float(x, n)
}

/// `_fmt`: "1h05m" or "4m09s".
pub fn fmt(seconds: f64) -> String {
    let total = seconds.round_ties_even() as i64;
    let (m, s) = (total.div_euclid(60), total.rem_euclid(60));
    let (h, m) = (m.div_euclid(60), m.rem_euclid(60));
    if h != 0 {
        format!("{h}h{m:02}m")
    } else {
        format!("{m}m{s:02}s")
    }
}

/// A failure: what Python would have raised (its type and message), and what the tool said.
#[derive(Debug, Clone)]
pub struct Fail {
    pub kind: String,
    pub message: String,
    pub detail: String,
}

impl Fail {
    /// `str(e) if isinstance(e, RuntimeError) else f"{type(e).__name__}: {e}"`.
    pub fn text(&self) -> String {
        if matches!(
            self.kind.as_str(),
            "RuntimeError" | "ToolError" | "PoolDead"
        ) {
            self.message.clone()
        } else {
            format!("{}: {}", self.kind, self.message)
        }
    }

    /// What the catalogue keeps of it (the original's traceback, with the tool's own words).
    pub fn trace(&self) -> String {
        let mut t = format!("{}: {}", self.kind, self.message);
        if !self.detail.trim().is_empty() {
            t.push('\n');
            t.push_str(&self.detail);
        }
        let chars: Vec<char> = t.chars().collect();
        chars[chars.len().saturating_sub(8000)..].iter().collect()
    }
}

/// Why a file's work stops short (pipeline.py's exceptions).
#[derive(Debug, Clone)]
pub enum Stop {
    /// Nothing to transcribe (silent, no speech, music only, no audio). Recorded, not an error.
    Skip(String),
    /// The language probe read English: requeued behind everything else (final: left for a later run).
    Deferred {
        reason: String,
        last: bool,
    },
    /// Stopping, and this file hadn't reached the GPU yet: dropped (a rerun redoes it).
    Abandoned(String),
    /// only_known_voices: no named voice speaks in it. Its voices are indexed and it's catalogued.
    VoicesOnly {
        reason: String,
        vp: Option<Box<Voiceprints>>,
        audio_s: f64,
    },
    /// The same recording was done before as another file (found by its sound, once decoded).
    Reuse {
        dup: Dict,
        audio_key: Option<String>,
    },
    /// Another lane is transcribing the same recording right now: this copy waits for it.
    Park(String),
    Failed(Fail),
}

impl Stop {
    pub fn failed(kind: &str, message: impl Into<String>) -> Stop {
        Stop::Failed(Fail {
            kind: kind.into(),
            message: message.into(),
            detail: String::new(),
        })
    }
}

impl From<PyError> for Stop {
    fn from(e: PyError) -> Stop {
        Stop::failed(e.kind, e.message)
    }
}

impl From<ToolError> for Stop {
    fn from(e: ToolError) -> Stop {
        Stop::Failed(Fail {
            kind: "ToolError".into(),
            message: e.message,
            detail: e.stderr,
        })
    }
}

impl From<std::io::Error> for Stop {
    fn from(e: std::io::Error) -> Stop {
        Stop::failed("OSError", e.to_string())
    }
}

pub type Res<T> = Result<T, Stop>;

/// What came of a file.
#[derive(Debug, Clone)]
pub struct Outcome {
    pub src: PathBuf,
    /// ok | skipped | no speech | english | deferred | voices | failed | not run (| background | parked)
    pub kind: String,
    pub status: String,
    pub secs: f64,
    /// Media seconds transcribed in this run.
    pub audio_s: f64,
    /// A failure's details (kept with the result: the recording page shows them).
    pub trace: String,
    /// The transcript of the same recording, done as another file (nothing transcribed).
    pub reused: bool,
    /// Its length (no longer work to do: taken off the run's total).
    pub media_s: f64,
}

impl Outcome {
    pub fn new(src: &Path, kind: &str, status: impl Into<String>) -> Outcome {
        Outcome {
            src: src.to_path_buf(),
            kind: kind.into(),
            status: status.into(),
            secs: 0.0,
            audio_s: 0.0,
            trace: String::new(),
            reused: false,
            media_s: 0.0,
        }
    }

    pub fn timed(mut self, secs: f64, audio_s: f64) -> Outcome {
        self.secs = secs;
        self.audio_s = audio_s;
        self
    }
}

/// A file on its way through the stages (in its temp dir). Shared by the stages that run side by side
/// (the pieces on the GPU, the voiceprints), so what changes is in cells.
pub struct Job {
    pub src: PathBuf,
    pub tmp: PathBuf,
    pub lane: i64,
    /// Worker priority (2 = background).
    pub prio: i64,
    /// Look for the same sound once decoded.
    pub dedup: bool,
    /// Print its sound (prints).
    pub prints: bool,
    /// Everything worth keeping in the catalogue (the file's `info`, shared with its caller).
    pub info: Rc<RefCell<Dict>>,
    pub st: RefCell<JobState>,
}

#[derive(Default)]
pub struct JobState {
    pub prepared: Option<PathBuf>,
    pub samples: i64,
    pub to_original: A::TimeMap,
    pub junctions: Vec<i64>,
    pub spans: Option<Vec<(i64, i64)>>,
    pub use_vad: bool,
    pub note: String,
    pub audio_s: f64,
    pub on_gpu: bool,
    /// Prepared samples transcribed so far.
    pub done_samples: i64,
    /// Piece -> (fraction, samples) of the pieces on the GPU.
    pub running: HashMap<String, (f64, i64)>,
}

impl Job {
    pub fn new(src: &Path, tmp: &Path, lane: i64, info: Rc<RefCell<Dict>>) -> Job {
        Job {
            src: src.to_path_buf(),
            tmp: tmp.to_path_buf(),
            lane,
            prio: 0,
            dedup: false,
            prints: false,
            info,
            st: RefCell::new(JobState {
                use_vad: true,
                ..JobState::default()
            }),
        }
    }

    pub fn cut_points(&self) -> Vec<i64> {
        let st = self.st.borrow();
        let mut cuts = st.junctions.clone();
        if st.use_vad
            && let Some(spans) = st.spans.as_ref().filter(|s| !s.is_empty())
        {
            cuts.extend(spans.windows(2).map(|w| (w[0].1 + w[1].0) / 2));
        }
        cuts
    }

    /// `info.setdefault("timings", {})[stage] = round(seconds, 2)`.
    pub fn timed(&self, stage: &str, seconds: f64) {
        let mut info = self.info.borrow_mut();
        let mut timings = match info.get_str("timings") {
            Some(Py::Dict(d)) => d.clone(),
            _ => Dict::new(),
        };
        timings.insert(s(stage), Py::Float(round(seconds, 2)));
        info.insert(s("timings"), Py::Dict(timings));
    }

    pub fn name(&self) -> String {
        file_name(&self.src)
    }
}

pub fn file_name(p: &Path) -> String {
    p.file_name().map_or_else(
        || p.to_string_lossy().into_owned(),
        |n| n.to_string_lossy().into_owned(),
    )
}

/// Which optional stages can run: "" when one can, else why not.
#[derive(Debug, Clone, Default)]
pub struct Features {
    pub vad: String,
    pub classify: String,
    pub voice: String,
    pub translate: String,
    /// Restoration steps: step -> "" or why it can't run.
    pub restore: Vec<(String, String)>,
}

impl Features {
    pub fn off(&self, stage: &str) -> bool {
        !match stage {
            "vad" => &self.vad,
            "classify" => &self.classify,
            "voice" => &self.voice,
            "translate" => &self.translate,
            _ => "",
        }
        .is_empty()
    }

    pub fn why(&self, stage: &str) -> &str {
        match stage {
            "vad" => &self.vad,
            "classify" => &self.classify,
            "voice" => &self.voice,
            "translate" => &self.translate,
            _ => "",
        }
    }
}

/// The settings the batch reads, typed.
pub struct Conf {
    pub existing: String,
    pub skip_min_bytes: u64,
    pub same_recording: String,
    pub reuse_parts: bool,
    pub model: String,
    pub language: String,
    pub threads: i64,
    pub beam_size: i64,
    pub with_context: bool,
    pub whisper_args: String,
    pub whisper_bin: String,
    pub only_urdu: bool,
    pub only_known_voices: bool,
    /// Transcribe only what the catalogue's lines don't cover and merge it in (ADR-133).
    pub fill_gaps: bool,
    pub known_voices: String,
    pub language_probe_seconds: f64,
    pub checkpoint_minutes: f64,
    pub cleanup: bool,
    pub prepare: bool,
    pub enhance: String,
    pub denoise: String,
    pub level: String,
    pub silence: String,
    pub denoiser: String,
    pub save_restored: bool,
    pub classify: bool,
    pub vad: bool,
    pub diarize: String,
    pub group_voices: bool,
    pub group_sim: f64,
    pub translate: bool,
    pub outputs: Py,
    pub db: String,
    pub report: String,
    pub workers: i64,
    pub device: String,
    pub audiosep_dir: String,
    pub backfill_voices: bool,
    pub ffmpeg_path: String,
}

impl Conf {
    pub fn new(cfg: &Settings) -> Conf {
        let t = |k: &str| text(cfg.get(k));
        let b = |k: &str| cfg.get(k).truthy();
        let n = |k: &str| number(cfg.get(k));
        Conf {
            existing: t("existing"),
            skip_min_bytes: n("skip_min_bytes").max(0.0) as u64,
            same_recording: t("same_recording"),
            reuse_parts: b("reuse_parts"),
            model: t("model"),
            language: t("language"),
            threads: n("threads") as i64,
            beam_size: n("beam_size") as i64,
            with_context: b("with_context"),
            whisper_args: t("whisper_args"),
            whisper_bin: t("whisper_bin"),
            only_urdu: b("only_urdu"),
            only_known_voices: b("only_known_voices"),
            fill_gaps: b("fill_gaps"),
            known_voices: t("known_voices"),
            language_probe_seconds: n("language_probe_seconds"),
            checkpoint_minutes: n("checkpoint_minutes"),
            cleanup: b("cleanup"),
            prepare: b("prepare"),
            enhance: t("enhance"),
            denoise: t("denoise"),
            level: t("level"),
            silence: t("silence"),
            denoiser: t("denoiser"),
            save_restored: b("save_restored"),
            classify: b("classify"),
            vad: b("vad"),
            diarize: t("diarize"),
            group_voices: b("group_voices"),
            group_sim: n("group_sim"),
            translate: b("translate"),
            outputs: cfg.get("outputs").clone(),
            db: t("db"),
            report: t("report"),
            workers: n("workers") as i64,
            device: t("device"),
            audiosep_dir: t("audiosep_dir"),
            backfill_voices: b("backfill_voices"),
            ffmpeg_path: t("ffmpeg_path"),
        }
    }

    /// `name in c.outputs` (a list of names, or a comma-separated string).
    pub fn has_output(&self, name: &str) -> bool {
        match &self.outputs {
            Py::List(v) | Py::Tuple(v) => v.iter().any(|x| x.str_value() == Some(name)),
            Py::Str(t) => t.contains(name),
            _ => false,
        }
    }
}

/// A pool of worker threads (pipeline.py's process pools): `size` calls at once, the most urgent first
/// (prio 0 = on the way to the GPU, 1 = alongside it (voiceprints), 2 = background).
pub struct Pool {
    pub name: &'static str,
    pub size: i64,
    gate: Rc<Gate>,
    allowed: Cell<i64>,
    models: Arc<Models>,
}

impl Pool {
    fn new(name: &'static str, size: i64, models: Arc<Models>) -> Pool {
        Pool {
            name,
            size,
            gate: Gate::new(size),
            allowed: Cell::new(size),
            models,
        }
    }

    pub async fn call<T: Send + 'static>(
        &self,
        prio: i64,
        f: impl FnOnce(&Models) -> fusion_config::Result<T> + Send + 'static,
    ) -> Res<T> {
        let _slot = self.gate.acquire(prio).await;
        let models = self.models.clone();
        match tokio::task::spawn_blocking(move || f(&models)).await {
            Ok(r) => r.map_err(Stop::from),
            Err(e) => Err(Stop::failed(
                "RuntimeError",
                format!("{} worker crashed ({e})", self.name),
            )),
        }
    }
}

pub struct Batch {
    pub cfg: Settings,
    pub c: Conf,
    pub files: Vec<PathBuf>,
    pub features: Features,
    pub state: Arc<Mutex<State>>,
    pub ui: Arc<Reporter>,
    pub models: Arc<Models>,
    gpu: Rc<Resizable>,
    tsem: Rc<Resizable>,
    lanes_sem: Rc<Resizable>,
    pub stopping: Cell<bool>,
    aborting: Cell<bool>,
    pub halted: RefCell<String>,
    children: Rc<Children>,
    tmpdirs: RefCell<HashSet<PathBuf>>,
    capacity: Dict,
    eff_now: RefCell<Dict>,
    cpu_pool: Pool,
    tr_pool: Pool,
    finishers: Cell<i64>,
    finished: tokio::sync::Notify,
    resume: RefCell<HashMap<PathBuf, Resume>>,
    waiting: RefCell<HashSet<PathBuf>>,
    failures: RefCell<Vec<(PathBuf, String)>>,
    audio_s: Cell<f64>,
    pub store: RefCell<Option<Arc<Store>>>,
    run_id: Cell<Option<i64>>,
    report: RefCell<Option<std::fs::File>>,
    pub voice_model: String,
    voices_indexed: Cell<i64>,
    voice_rules: RefCell<Vec<Py>>,
    private: RefCell<HashSet<PathBuf>>,
    grouping: RefCell<Vec<(String, i64)>>,
    last_signal: Cell<f64>,
    partial_saved: Cell<i64>,
    gpu_busy_s: Cell<f64>,
    pub filtered: RefCell<Vec<(String, i64)>>,
    stage_s: RefCell<Vec<(String, f64)>>,
    started_at: Cell<f64>,
    pub known_durations: RefCell<HashMap<PathBuf, f64>>,
    work: RefCell<Option<Rc<WorkQueue>>>,
    keys: RefCell<HashMap<PathBuf, String>>,
    same: RefCell<HashMap<PathBuf, Dict>>,
    holding: RefCell<HashMap<String, PathBuf>>,
    held: RefCell<HashMap<PathBuf, HashSet<String>>>,
    parked: RefCell<HashMap<String, Vec<Item>>>,
    park_key: RefCell<HashMap<PathBuf, String>>,
    reused_parts: Cell<i64>,
    ffmpeg_bin: RefCell<String>,
    /// What transcribed recordings sound like (prints), when parts heard before are looked for.
    prints: RefCell<Option<Arc<fusion_prints::Prints>>>,
    /// The prints' runs being merged in the background.
    compacting: RefCell<Option<tokio::task::JoinHandle<()>>>,
}

impl Batch {
    pub fn new(
        cfg: Settings,
        files: Vec<PathBuf>,
        json_mode: bool,
        quiet: bool,
        features: Features,
        voice_model: &str,
    ) -> Rc<Batch> {
        let c = Conf::new(&cfg);
        let state = Arc::new(Mutex::new(State::new(files.len())));
        let ui = Reporter::new(state.clone(), json_mode, quiet);
        let env = fusion_config::Env::process();
        // the most the settings or any schedule row asks (capped at the CPUs)
        let capacity = fusion_reads::limit::capacity(&cfg, &env).unwrap_or_else(|_| {
            let mut d = Dict::new();
            for k in ["workers", "cpu_workers", "translate_workers", "lanes"] {
                d.insert(s(k), int(1));
            }
            d
        });
        let cap =
            |k: &str| fusion_reads::db::i(capacity.get_str(k).unwrap_or(&Py::None)).unwrap_or(1);
        let models = Arc::new(Models::new(&cfg, voice_model));
        Rc::new(Batch {
            cpu_pool: Pool::new("cpu", cap("cpu_workers").max(1), models.clone()),
            tr_pool: Pool::new("translate", cap("translate_workers"), models.clone()),
            tsem: if cap("translate_workers") > 0 {
                Resizable::new(1)
            } else {
                Resizable::closed()
            },
            gpu: Resizable::new(1),
            lanes_sem: Resizable::new(1),
            report: RefCell::new(if c.report.is_empty() {
                None
            } else {
                std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&c.report)
                    .ok()
            }),
            c,
            cfg,
            files,
            features,
            state,
            ui,
            models,
            stopping: Cell::new(false),
            aborting: Cell::new(false),
            halted: RefCell::new(String::new()),
            children: Rc::new(Children::default()),
            tmpdirs: RefCell::new(HashSet::new()),
            capacity,
            eff_now: RefCell::new(Dict::new()),
            finishers: Cell::new(0),
            finished: tokio::sync::Notify::new(),
            resume: RefCell::new(HashMap::new()),
            waiting: RefCell::new(HashSet::new()),
            failures: RefCell::new(Vec::new()),
            audio_s: Cell::new(0.0),
            store: RefCell::new(None),
            run_id: Cell::new(None),
            voice_model: voice_model.to_string(),
            voices_indexed: Cell::new(0),
            voice_rules: RefCell::new(Vec::new()),
            private: RefCell::new(HashSet::new()),
            grouping: RefCell::new(Vec::new()),
            last_signal: Cell::new(0.0),
            partial_saved: Cell::new(0),
            gpu_busy_s: Cell::new(0.0),
            filtered: RefCell::new(Vec::new()),
            stage_s: RefCell::new(Vec::new()),
            started_at: Cell::new(0.0),
            known_durations: RefCell::new(HashMap::new()),
            work: RefCell::new(None),
            keys: RefCell::new(HashMap::new()),
            same: RefCell::new(HashMap::new()),
            holding: RefCell::new(HashMap::new()),
            held: RefCell::new(HashMap::new()),
            parked: RefCell::new(HashMap::new()),
            park_key: RefCell::new(HashMap::new()),
            reused_parts: Cell::new(0),
            ffmpeg_bin: RefCell::new("ffmpeg".into()),
            prints: RefCell::new(None),
            compacting: RefCell::new(None),
        })
    }

    pub fn store(&self) -> Option<Arc<Store>> {
        self.store.borrow().clone()
    }

    // -- messages ------------------------------------------------------------ //
    pub fn say(&self, msg: &str) {
        self.ui.log(msg);
    }

    pub fn halt(&self, message: &str) {
        if self.halted.borrow().is_empty() {
            *self.halted.borrow_mut() = message.to_string();
            self.say(message);
        }
        self.stopping.set(true);
    }

    // -- signals ------------------------------------------------------------- //
    pub fn on_signal(&self, signame: &str) {
        if !self.stopping.get() {
            self.stopping.set(true);
            self.last_signal.set(now());
            let msg = format!(
                "{signame}: finishing the files already on the GPU, starting nothing new (press again to quit now)"
            );
            self.state().stopping = msg.clone();
            self.say(&msg);
            return;
        }
        self.hard_exit(signame);
    }

    /// Second signal: kill every child, drop temp dirs, exit now (finished outputs are already safe).
    pub fn hard_exit(&self, signame: &str) -> ! {
        self.aborting.set(true);
        self.children.kill_all();
        for d in self.tmpdirs.borrow().iter() {
            let _ = std::fs::remove_dir_all(d);
        }
        self.ui.stop();
        let mut err = std::io::stderr().lock();
        let _ = write!(err, "\n{signame}: aborted\n");
        let _ = err.flush();
        drop(err);
        let _ = std::io::stdout().flush();
        // Not process::exit: its exit handlers free whisper.cpp's Metal device while the GPU is still
        // working on a file, and ggml aborts there, so a stopped run ended with -6 and a crash report.
        #[cfg(unix)]
        // SAFETY: _exit ends the process at once; the children are killed and stderr is flushed above,
        // and nothing else this run writes needs the exit handlers.
        unsafe {
            libc::_exit(EXIT_INTERRUPTED)
        }
        #[cfg(not(unix))]
        std::process::exit(EXIT_INTERRUPTED);
    }

    /// Within the local storage limit before a file is taken (room made when it can be); when not, the run stops
    /// taking files with the reason said, and the files left stay for the next run.
    async fn room_for_more(&self) {
        let cfg = self.cfg.clone();
        let full = tokio::task::spawn_blocking(move || fusion_reads::budget::check_here(&cfg, 0))
            .await
            .ok()
            .and_then(Result::err);
        if let Some(e) = full {
            self.halt(&e.message);
        }
    }

    pub fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    // -- subprocesses -------------------------------------------------------- //
    pub async fn run_tool(
        &self,
        cmd: &[String],
        on_line: Option<&mut dyn FnMut(&str)>,
    ) -> Result<(String, String), ToolError> {
        crate::tools::run_tool(&self.children, cmd, on_line).await
    }

    pub async fn ffmpeg(&self, args: &[&str]) -> Result<(String, String), ToolError> {
        let mut cmd = vec![
            self.ffmpeg_bin.borrow().clone(),
            "-nostdin".into(),
            "-hide_banner".into(),
            "-y".into(),
        ];
        cmd.extend(args.iter().map(|a| a.to_string()));
        self.run_tool(&cmd, None).await
    }

    pub fn ffmpeg_bin(&self) -> String {
        self.ffmpeg_bin.borrow().clone()
    }

    /// After the first signal, a file that hasn't reached the GPU yet is dropped.
    pub fn checkpoint(&self, job: &Job) -> Res<()> {
        if self.stopping.get() && !job.st.borrow().on_gpu {
            return Err(Stop::Abandoned(String::new()));
        }
        Ok(())
    }

    pub fn stage(&self, job: &Job, name: &str, frac: Option<f64>) {
        let audio = job.st.borrow().audio_s;
        self.state().lane(
            job.lane,
            &job.name(),
            name,
            frac,
            (audio != 0.0).then_some(audio),
        );
    }

    /// A temporary folder for a file's work, removed when dropped (and at a hard exit).
    pub fn tempdir(&self) -> Res<TempDir<'_>> {
        let path = fusion_reads::files_api::mkdtemp("pytts_")?;
        let path = PathBuf::from(path.to_string_lossy().into_owned());
        self.tmpdirs.borrow_mut().insert(path.clone());
        Ok(TempDir { batch: self, path })
    }

    // -- the run ---------------------------------------------------------------- //
    pub async fn run(self: &Rc<Batch>) -> i32 {
        let c = &self.c;
        *self.ffmpeg_bin.borrow_mut() =
            A::ffmpeg_exe(&c.ffmpeg_path).unwrap_or_else(|| "ffmpeg".into());
        self.apply_limit(); // sized as the settings, the schedule and the app's limit say now
        let signals = tokio::task::spawn_local(listen(self.clone()));
        if !c.db.is_empty() {
            match Store::new(&c.db).and_then(Store::open) {
                Ok(store) => {
                    let store = Arc::new(store);
                    *self.store.borrow_mut() = Some(store.clone());
                    let settings = Py::Dict(self.cfg.as_dict());
                    self.run_id.set(store.begin_run(&settings).ok());
                    self.group(None); // speakers indexed before grouping existed (or by older versions)
                    if self.voices_wanted() {
                        match fusion_reads::voicerules::active(&store, true) {
                            Ok(rules) => *self.voice_rules.borrow_mut() = rules,
                            Err(e) => self.say(&format!(
                                "voice rules: couldn't read them ({}: {})",
                                e.kind, e.message
                            )),
                        }
                        let rules = self.voice_rules.borrow().clone();
                        if !rules.is_empty() {
                            let parts: Vec<String> = rules
                                .iter()
                                .map(|r| {
                                    let n = match fusion_reads::py::get_or_none(r, "voices") {
                                        Py::List(v) => v.len(),
                                        _ => 0,
                                    };
                                    format!(
                                        "{} ({n} voice{})",
                                        fusion_reads::voicerules::describe(r),
                                        if n != 1 { "s" } else { "" }
                                    )
                                })
                                .collect();
                            self.say(&format!("voice rules: {}", parts.join("; ")));
                        }
                    } else if fusion_reads::voicerules::active(&store, false)
                        .is_ok_and(|r| !r.is_empty())
                    {
                        self.say("voice rules: can't tell who speaks (voices are off), so they don't apply in this run");
                    }
                }
                Err(e) => {
                    self.say(&format!(
                        "db: can't open {} ({}: {})",
                        c.db, e.kind, e.message
                    ));
                }
            }
        }
        if c.only_known_voices {
            if !self.gating() {
                let why = if self.store().is_none() {
                    "no catalogue (db is off)".to_string()
                } else if c.diarize == "off" {
                    "voices are off (diarize: off)".to_string()
                } else {
                    format!("voices are off ({})", self.features.voice)
                };
                self.say(&format!(
                    "only_known_voices: can't tell who speaks ({why}), so every file is transcribed"
                ));
            } else if self
                .store()
                .is_some_and(|st| st.named_voice_vectors().is_ok_and(|v| v.is_empty()))
            {
                self.say("only_known_voices: no voice has a name yet, so files are only catalogued with their voices indexed. Name voices (fusion voices, or People in the web app); their recordings get transcribed by the next run");
            }
        }
        if self.dedup() && c.reuse_parts {
            match fusion_prints::path_for(&c.db) {
                Ok(dir) => {
                    *self.prints.borrow_mut() = Some(Arc::new(fusion_prints::Prints::new(dir)));
                    self.tidy_prints().await;
                }
                Err(e) => self.say(&format!(
                    "prints: {}: {} (parts heard before aren't looked for in this run)",
                    fusion_prints::class_name(&e),
                    e.message
                )),
            }
        }
        let work = Rc::new(WorkQueue::default());
        *self.work.borrow_mut() = Some(work.clone());
        for (i, f) in self.files.iter().enumerate() {
            work.put((0, i as i64, f.clone()), false);
        }
        self.ui.start();
        let aux = vec![
            tokio::task::spawn_local({
                let b = self.clone();
                async move { b.scan().await }
            }),
            tokio::task::spawn_local({
                let b = self.clone();
                async move { b.ticker().await }
            }),
        ];
        // (the lanes a schedule row may open later; the semaphore holds the rest back)
        let n = fusion_reads::db::i(self.capacity.get_str("lanes").unwrap_or(&Py::None))
            .unwrap_or(1)
            .max(1);
        let mut lanes = Vec::new();
        for i in 0..n {
            lanes.push(tokio::task::spawn_local(self.clone().lane(
                work.clone(),
                i + 1,
                false,
            )));
        }
        lanes.push(tokio::task::spawn_local(self.clone().lane(
            work.clone(),
            n + 1,
            true,
        )));
        self.started_at.set(now());
        work.join().await;
        while self.finishers.get() > 0 {
            let notified = self.finished.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self.finishers.get() == 0 {
                break;
            }
            notified.await;
        }
        for t in lanes.iter().chain(&aux) {
            t.abort();
        }
        for t in lanes.into_iter().chain(aux) {
            let _ = t.await;
        }
        signals.abort();
        self.ui.stop();
        if let Some(f) = self.report.borrow_mut().as_mut() {
            let _ = f.flush();
        }
        self.close_prints().await;
        if let Some(store) = self.store() {
            let summary = Py::Dict(self.summary());
            let run = self.run_id.get().map_or(Py::None, int);
            let _ = store.end_run(&run, &summary);
            let _ = store.close();
        }
        if !self.halted.borrow().is_empty() {
            return 1;
        }
        if self.stopping.get() {
            EXIT_INTERRUPTED
        } else {
            0
        }
    }

    /// One in-flight slot: takes the next file (first-pass items before deferred ones, then background
    /// work); the background lane only takes background work.
    async fn lane(self: Rc<Batch>, work: Rc<WorkQueue>, lane: i64, background: bool) {
        loop {
            let (prio, seq, src) = work.get(background).await;
            if !self.stopping.get() && !background {
                self.room_for_more().await; // (when full: halted, so nothing more is taken)
            }
            if !self.stopping.get() {
                let outcome = if background {
                    self.process(&src, prio == 1, lane, prio == 2).await
                } else {
                    // (one at a time when the workers are limited to one)
                    let _held = self.lanes_sem.acquire().await;
                    self.process(&src, prio == 1, lane, prio == 2).await
                };
                match outcome {
                    Some(o) if o.kind == "background" => work.put((2, seq, src), true),
                    Some(o) if o.kind == "parked" => {
                        // back in line once the copy it waits for is done (let_go)
                        let key = self.park_key.borrow_mut().remove(&src);
                        match key.filter(|k| self.holding.borrow().contains_key(k)) {
                            Some(key) => {
                                work.keep();
                                self.parked
                                    .borrow_mut()
                                    .entry(key)
                                    .or_default()
                                    .push((prio, seq, src));
                            }
                            None => work.put((prio, seq, src), false),
                        }
                    }
                    Some(o) => {
                        self.record(&o);
                        if o.kind == "deferred" && !self.stopping.get() {
                            work.put((1, seq, src), false);
                        }
                    }
                    None => {}
                }
            }
            work.done();
        }
    }

    pub fn record(&self, o: &Outcome) {
        if o.kind == "not run" {
            return;
        }
        {
            let mut st = self.state();
            if o.kind == "deferred" {
                self.waiting.borrow_mut().insert(o.src.clone());
            } else if self.waiting.borrow_mut().remove(&o.src) {
                st.add("deferred", -1);
            }
            st.add(&o.kind, 1);
            if o.reused {
                st.reused += 1;
            }
            if o.media_s != 0.0 {
                // heard before: not work any more
                st.audio_total = (st.audio_total - o.media_s).max(0.0);
            }
            st.audio_done += o.audio_s;
            if o.kind != "deferred" {
                st.finished += 1;
            }
        }
        self.audio_s.set(self.audio_s.get() + o.audio_s);
        if o.kind == "failed" {
            self.failures
                .borrow_mut()
                .push((o.src.clone(), o.status.clone()));
        }
        let mut rec = Dict::new();
        rec.insert(s("file"), s(&o.src.to_string_lossy()));
        rec.insert(s("kind"), s(&o.kind));
        rec.insert(s("status"), s(&o.status));
        rec.insert(s("seconds"), Py::Float(round(o.secs, 2)));
        rec.insert(s("audio_seconds"), Py::Float(round(o.audio_s, 2)));
        rec.insert(s("at"), s(&local_time(now())));
        if o.reused {
            rec.insert(s("reused"), Py::Bool(true));
        }
        self.ui.file(&rec);
        let mut report = self.report.borrow_mut();
        if let Some(f) = report.as_mut() {
            let line = pycompat::json_dumps(&Py::Dict(rec), true).unwrap_or_default();
            if let Err(e) = writeln!(f, "{line}").and_then(|()| f.flush()) {
                drop(report);
                self.say(&format!("report write failed: {e}"));
            }
        }
    }

    /// Translation outside the lanes: spawned, and waited for before the run ends.
    pub fn spawn(self: &Rc<Batch>, fut: impl std::future::Future<Output = ()> + 'static) {
        self.finishers.set(self.finishers.get() + 1);
        let b = self.clone();
        tokio::task::spawn_local(async move {
            fut.await;
            b.finishers.set(b.finishers.get() - 1);
            b.finished.notify_waiters();
        });
    }

    /// Durations of the files that need work, so progress and ETA are in hours of audio. Built for huge
    /// lists: the catalogue is asked about SCAN_BATCH files at a time, and only a sample of the files it
    /// doesn't know (PROBE_MAX, spread through the list) is probed with ffprobe - the others are estimated
    /// from their size, at the seconds a byte the probed ones of their kind came to.
    async fn scan(self: Rc<Batch>) {
        let sem = Resizable::new(6);
        let rate: RefCell<Vec<(String, f64, f64)>> = RefCell::new(Vec::new()); // suffix, seconds, bytes probed
        let guess: RefCell<Vec<(String, u64)>> = RefCell::new(Vec::new());
        let probed = Cell::new(0usize);
        let every = (self.files.len() / PROBE_MAX).max(1);
        let one = |i: usize, src: PathBuf, row: Option<Dict>| {
            let (sem, rate, guess, probed, b) = (&sem, &rate, &guess, &probed, &self);
            async move {
                let out = crate::outputs::outputs(&src);
                let skip_min = b.c.skip_min_bytes.max(2);
                if b.c.existing == "skip"
                    && (out.skipped.is_file()
                        || (crate::outputs::size(&out.transcript) >= skip_min
                            && !b.backfill_wanted(row.as_ref())))
                {
                    b.state().audio_known += 1;
                    return;
                }
                let n = crate::outputs::size(&src);
                let mut secs = b.known_durations.borrow().get(&src).copied();
                if secs.is_none()
                    && let Some(row) = &row
                {
                    let size_matches =
                        fusion_reads::db::i(row.get_str("size").unwrap_or(&Py::None))
                            == Some(n as i64);
                    let d = number(row.get_str("duration").unwrap_or(&Py::None));
                    if d != 0.0 && size_matches {
                        secs = Some(d);
                    }
                }
                let suffix = pycompat::lower(
                    fusion_config::path::PurePath::new(&src.to_string_lossy()).suffix(),
                );
                if secs.is_none() {
                    let cmd = A::probe_cmd(&src.to_string_lossy(), &b.c.ffmpeg_path);
                    match cmd {
                        Some(cmd) if suffix != ".whisper" => {
                            if probed.get() >= PROBE_MAX
                                || (!i.is_multiple_of(every) && probed.get() >= PROBE_FIRST)
                            {
                                guess.borrow_mut().push((suffix, n)); // estimated below
                                return;
                            }
                            probed.set(probed.get() + 1);
                            let got = {
                                let _held = sem.acquire().await;
                                b.run_tool(&cmd, None).await
                            };
                            secs = got.ok().and_then(|(out, _)| {
                                let doc =
                                    pycompat::json_loads(if out.is_empty() { "{}" } else { &out })
                                        .ok()?;
                                let info = A::media_info(&doc).ok()?;
                                match info.get_str("duration") {
                                    Some(Py::None) | None => None,
                                    Some(v) => Some(number(v)),
                                }
                            });
                            if let Some(x) = secs.filter(|x| *x != 0.0 && n != 0) {
                                let mut r = rate.borrow_mut();
                                match r.iter_mut().find(|(k, _, _)| *k == suffix) {
                                    Some(e) => {
                                        e.1 += x;
                                        e.2 += n as f64;
                                    }
                                    None => r.push((suffix.clone(), x, n as f64)),
                                }
                            }
                        }
                        _ => secs = Some(0.0),
                    }
                }
                let mut st = b.state();
                st.audio_total += secs.unwrap_or(0.0);
                st.audio_known += 1;
            }
        };
        let store = self.store();
        for (start, batch) in self
            .files
            .chunks(SCAN_BATCH)
            .enumerate()
            .map(|(k, b)| (k * SCAN_BATCH, b))
        {
            let paths: Vec<String> = batch.iter().map(|f| resolve(f)).collect();
            let rows = store
                .as_ref()
                .and_then(|st| {
                    st.media_many(&paths.iter().map(|p| s(p)).collect::<Vec<_>>())
                        .ok()
                })
                .unwrap_or_default();
            let futs = batch.iter().zip(&paths).enumerate().map(|(k, (f, p))| {
                let row = match rows.get_str(p) {
                    Some(Py::Dict(d)) => Some(d.clone()),
                    _ => None,
                };
                one(start + k, f.clone(), row)
            });
            futures_join_all(futs).await;
        }
        let r = rate.borrow();
        let every_s =
            r.iter().map(|x| x.1).sum::<f64>() / r.iter().map(|x| x.2).sum::<f64>().max(1.0);
        let mut st = self.state();
        for (suffix, n) in guess.borrow().iter() {
            let per = r
                .iter()
                .find(|x| &x.0 == suffix)
                .filter(|x| x.2 != 0.0)
                .map_or(every_s, |x| x.1 / x.2);
            st.audio_total += *n as f64 * per;
            st.audio_known += 1;
        }
    }

    /// The schedule and the limit set from the app (workers.json): narrow or widen what runs at once - up
    /// to what the run was sized for at its start.
    fn apply_limit(&self) {
        let env = fusion_config::Env::process();
        let lim = fusion_reads::limit::limit(&self.cfg, &env);
        let Ok(eff) = fusion_reads::limit::effective(&self.cfg, &env, lim, None) else {
            return;
        };
        let mut eff = fusion_reads::limit::eased(eff, &env);
        let get =
            |d: &Dict, k: &str| fusion_reads::db::i(d.get_str(k).unwrap_or(&Py::None)).unwrap_or(0);
        for k in ["workers", "cpu_workers", "translate_workers", "lanes"] {
            let cap = get(&self.capacity, k);
            let v = if k != "translate_workers" || cap != 0 {
                get(&eff, k).min(cap)
            } else {
                0
            };
            eff.insert(s(k), int(v));
        }
        let keys = ["workers", "cpu_workers", "translate_workers", "lanes"];
        let first = self.eff_now.borrow().is_empty();
        if !first
            && keys
                .iter()
                .all(|k| get(&eff, k) == get(&self.eff_now.borrow(), k))
        {
            return;
        }
        *self.eff_now.borrow_mut() = eff.clone();
        self.gpu.resize(get(&eff, "workers"));
        if get(&self.capacity, "translate_workers") > 0 {
            self.tsem.resize(get(&eff, "translate_workers"));
        }
        self.lanes_sem.resize(get(&eff, "lanes"));
        for (pool, key) in [
            (&self.cpu_pool, "cpu_workers"),
            (&self.tr_pool, "translate_workers"),
        ] {
            let want = if pool.size != 0 {
                get(&eff, key).max(1)
            } else {
                0
            };
            let have = pool.allowed.get();
            if pool.size == 0 || want == have {
                continue;
            }
            pool.gate.resize(have, want);
            pool.allowed.set(want);
        }
        let why = eff.get_str("why").map(Py::to_str).unwrap_or_default();
        let capped = eff.get_str("capped").is_some_and(Py::truthy);
        if first && why == "settings" && !capped {
            return;
        }
        let at_most = if capped {
            format!("; at most {} here, one a CPU", get(&eff, "cpus"))
        } else {
            String::new()
        };
        self.say(&format!(
            "workers: {} on the GPU, {} on the CPU ({why}{at_most})",
            get(&eff, "workers"),
            get(&eff, "cpu_workers")
        ));
    }

    async fn ticker(self: Rc<Batch>) {
        let (mut last_db, mut vitals) =
            (0.0, Some(fusion_vitals::Vitals::new(&std::env::temp_dir())));
        loop {
            self.apply_limit();
            if let Some(v) = vitals.take() {
                let got = tokio::task::spawn_blocking(move || {
                    let mut v = v;
                    let d = v.sample();
                    (v, d)
                })
                .await;
                if let Ok((v, sample)) = got {
                    vitals = Some(v);
                    self.ui.vitals(sample.clone());
                    if let Some(store) = self.store()
                        && now() - last_db >= 30.0
                    {
                        last_db = now();
                        let run = self.run_id.get().map_or(Py::None, int);
                        let _ = store.add_vitals(&run, &Py::Dict(sample));
                    }
                }
            }
            self.ui.tick();
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        }
    }

    pub fn summary(&self) -> Dict {
        let st = self.state();
        let c = |k: &str| st.count(k);
        let left = self.files.len() as i64
            - c("ok")
            - c("skipped")
            - c("no speech")
            - c("failed")
            - c(fusion_catalogue::invalid::KIND)
            - c("english")
            - c("voices");
        let elapsed = now() - st.started;
        let audio_s = self.audio_s.get();
        let mut d = Dict::new();
        let mut put = |k: &str, v: Py| d.insert(s(k), v);
        put("files", int(self.files.len() as i64));
        for (k, n) in &st.counts {
            put(k, int(*n));
        }
        put("reused", int(st.reused));
        put("reused_parts", int(self.reused_parts.get()));
        put("not_run", int(left));
        put("seconds", int(elapsed.round_ties_even() as i64));
        put("audio_hours", Py::Float(round(audio_s / 3600.0, 3)));
        put(
            "x_realtime",
            if elapsed > 0.0 && audio_s != 0.0 {
                Py::Float(round(audio_s / elapsed, 2))
            } else {
                Py::None
            },
        );
        let failures = self
            .failures
            .borrow()
            .iter()
            .map(|(p, status)| {
                let mut f = Dict::new();
                f.insert(s("file"), s(&p.to_string_lossy()));
                f.insert(s("status"), s(status));
                Py::Dict(f)
            })
            .collect();
        put("failures", Py::List(failures));
        let halted = self.halted.borrow().clone();
        put(
            "halted",
            if halted.is_empty() {
                Py::None
            } else {
                s(&halted)
            },
        );
        put(
            "db",
            if self.c.db.is_empty() {
                Py::None
            } else {
                s(&self.c.db)
            },
        );
        put("voices_indexed", int(self.voices_indexed.get()));
        let mut grouping = Dict::new();
        for (k, n) in self.grouping.borrow().iter() {
            grouping.insert(s(k), int(*n));
        }
        put("grouping", Py::Dict(grouping));
        put(
            "voices_off",
            if self.c.diarize == "off" {
                s("off")
            } else if self.features.voice.is_empty() {
                Py::None
            } else {
                s(&self.features.voice)
            },
        );
        let mut left_out = Dict::new();
        for (k, n) in self.filtered.borrow().iter() {
            left_out.insert(s(k), int(*n));
        }
        put("left_out", Py::Dict(left_out));
        put("stopped_part_way", int(self.partial_saved.get()));
        put(
            "gpu_busy_pct",
            self.gpu_busy_pct().map_or(Py::None, Py::Float),
        );
        let mut stages = Dict::new();
        for (k, v) in self.stage_s.borrow().iter() {
            stages.insert(s(k), Py::Float(round(*v, 1)));
        }
        put("stage_seconds", Py::Dict(stages));
        d
    }

    /// Share of the GPU slots' time whisper was running (low = the GPU waited on the CPU side).
    pub fn gpu_busy_pct(&self) -> Option<f64> {
        if self.gpu_busy_s.get() == 0.0 || self.started_at.get() == 0.0 {
            return None;
        }
        let wall = (now() - self.started_at.get()).max(1e-6);
        let workers = fusion_reads::db::i(
            self.eff_now
                .borrow()
                .get_str("workers")
                .unwrap_or(&Py::None),
        )
        .filter(|w| *w != 0)
        .unwrap_or(self.c.workers)
        .max(1);
        Some(round(
            (100.0 * self.gpu_busy_s.get() / (wall * workers as f64)).min(100.0),
            1,
        ))
    }
}

/// `time.strftime("%Y-%m-%dT%H:%M:%S%z")`.
pub fn local_time(t: f64) -> String {
    use chrono::TimeZone;
    match chrono::Local.timestamp_opt(t.floor() as i64, 0).single() {
        Some(when) => when.format("%Y-%m-%dT%H:%M:%S%z").to_string(),
        None => String::new(),
    }
}

/// A file's temporary folder: removed when dropped.
pub struct TempDir<'a> {
    batch: &'a Batch,
    pub path: PathBuf,
}

impl Drop for TempDir<'_> {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
        self.batch.tmpdirs.borrow_mut().remove(&self.path);
    }
}

/// `str(path.resolve())`.
pub fn resolve(p: &Path) -> String {
    fusion_config::path::resolve(&p.to_string_lossy())
        .unwrap_or_else(|_| p.to_string_lossy().into_owned())
}

/// Waits for every future (polled together on this thread).
pub async fn futures_join_all<F: std::future::Future>(
    futs: impl IntoIterator<Item = F>,
) -> Vec<F::Output> {
    let futs: Vec<F> = futs.into_iter().collect();
    let mut pinned: Vec<std::pin::Pin<Box<F>>> = futs.into_iter().map(Box::pin).collect();
    let mut out: Vec<Option<F::Output>> = (0..pinned.len()).map(|_| None).collect();
    std::future::poll_fn(|cx| {
        let mut pending = false;
        for (i, f) in pinned.iter_mut().enumerate() {
            if out[i].is_none() {
                match f.as_mut().poll(cx) {
                    std::task::Poll::Ready(v) => out[i] = Some(v),
                    std::task::Poll::Pending => pending = true,
                }
            }
        }
        if pending {
            std::task::Poll::Pending
        } else {
            std::task::Poll::Ready(())
        }
    })
    .await;
    out.into_iter().flatten().collect()
}

/// Whether SIGHUP is ignored now (as nohup leaves it, on purpose: the original keeps it that way).
#[cfg(unix)]
#[expect(
    unsafe_code,
    reason = "a signal's disposition is only in libc's sigaction"
)]
fn hangup_ignored() -> bool {
    // SAFETY: sigaction with no new action only reads SIGHUP's current one into `old`, a zeroed local of the
    // right type; nothing is installed or changed.
    unsafe {
        let mut old: libc::sigaction = std::mem::zeroed();
        libc::sigaction(libc::SIGHUP, std::ptr::null(), &raw mut old) == 0
            && old.sa_sigaction == libc::SIG_IGN
    }
}

/// Ctrl-C (and the like: SIGTERM, SIGHUP when the terminal closes unless it's ignored): the first stops
/// gracefully, the second at once.
async fn listen(b: Rc<Batch>) {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let (Ok(mut int), Ok(mut term)) = (
            signal(SignalKind::interrupt()),
            signal(SignalKind::terminate()),
        ) else {
            return;
        };
        let mut hup = if hangup_ignored() {
            None
        } else {
            signal(SignalKind::hangup()).ok()
        };
        loop {
            tokio::select! {
                _ = int.recv() => b.on_signal("SIGINT"),
                _ = term.recv() => b.on_signal("SIGTERM"),
                Some(()) = async { match hup.as_mut() { Some(h) => h.recv().await, None => std::future::pending().await } } => {
                    b.on_signal("SIGHUP");
                }
            }
        }
    }
    #[cfg(windows)]
    {
        let (Ok(mut c), Ok(mut brk)) = (
            tokio::signal::windows::ctrl_c(),
            tokio::signal::windows::ctrl_break(),
        ) else {
            return;
        };
        loop {
            tokio::select! {
                _ = c.recv() => b.on_signal("SIGINT"),
                _ = brk.recv() => b.on_signal("SIGBREAK"),
            }
        }
    }
}
