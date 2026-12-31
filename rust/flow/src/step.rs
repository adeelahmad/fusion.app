//! The node contract: what a step says about itself ([`StepSpec`]), the [`Step`] trait built-in steps
//! and plugin executors implement, what a run gets ([`StepCtx`], [`Inputs`]) and gives back
//! ([`StepOutputs`]), and the [`Host`] the app provides.

use std::any::Any;
use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::error::{Problem, StepError};
use crate::flow::Flow;
use crate::predicate::{FactSource, Predicate, ResourceView};
use crate::retry::RetryPolicy;
use crate::types::Port;

/// Values by port name: a step's inputs, or the values it put out.
pub type Values = BTreeMap<String, Value>;

/// A step's inputs by port. Edges fill the ports they end at (a `List` port gets an array of what each
/// open edge carried); a resource port nothing ends at gets the resource (its [`ResourceView`] as JSON).
pub type Inputs = Values;

/// The lane a step's items wait in. Each lane has its own width (flows.json `classes`): one GPU item
/// at a time by default, CPU items up to the worker limit, 8 IO items, one call per remote server.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Class {
    Gpu,
    Cpu,
    Io,
    Remote,
}

/// What a node is for (unit RL, plan §0 2026-12-03). The core handles each role's output the same way
/// for built-in steps and plugin nodes, so a new node needs no core change: facts are shown and
/// filterable, derived files are stored and found resources routed on, extracted text and entities are
/// indexed, made things are kept with their provenance, outputs are sent with an idempotency key, and
/// a query reads and writes nothing. "Derive changes the form; extract reads the meaning."
///
/// Only the canvas's palette and the API name it: saved flows name a step's kind, never its role.
/// `step` and `sink` (the names before RL) are still read, as `derive` and `output`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    /// Brings resources in (a watched folder, a feed, a mailbox): found resources enter the run.
    Source,
    /// Reads what a resource says about itself (tags, container, file system): facts.
    Meta,
    /// Changes the form (frames, thumbnails, a proxy, parts of a mailbox): files and found resources.
    #[serde(alias = "step")]
    Derive,
    /// Reads the meaning (speech, OCR, captions, entities, embeddings): text and facts, indexed.
    Extract,
    /// Makes something new (speech, an image, an answer from a model): kept with its provenance.
    Make,
    /// Builds a dataset (select, mask, pairs, split, freeze, export).
    Dataset,
    /// Sends something out of Fusion (a notification, a copy, a request): idempotency key, no memo.
    #[serde(alias = "sink")]
    Output,
    /// Steers the run (a review gate, a branch): values only.
    Control,
    /// Search and ask: reads, writes nothing.
    Query,
}

/// What a step's outputs write to the catalogue besides values (see [`Role::allows`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Writes {
    Facts,
    Derivatives,
    Texts,
    Children,
    Made,
}

impl Writes {
    /// In the app's words.
    pub fn words(self) -> &'static str {
        match self {
            Writes::Facts => "facts",
            Writes::Derivatives => "derived files",
            Writes::Texts => "text to index",
            Writes::Children => "found resources",
            Writes::Made => "made things",
        }
    }
}

impl Role {
    /// Every role, in the palette's order.
    pub const ALL: [Role; 9] = [
        Role::Source,
        Role::Meta,
        Role::Derive,
        Role::Extract,
        Role::Make,
        Role::Dataset,
        Role::Output,
        Role::Control,
        Role::Query,
    ];

    /// Its name, as the API, plugin manifests and `fusion plugin new --role` spell it.
    pub fn as_str(self) -> &'static str {
        match self {
            Role::Source => "source",
            Role::Meta => "meta",
            Role::Derive => "derive",
            Role::Extract => "extract",
            Role::Make => "make",
            Role::Dataset => "dataset",
            Role::Output => "output",
            Role::Control => "control",
            Role::Query => "query",
        }
    }

    /// A role by name (the old `step` and `sink` too).
    pub fn parse(s: &str) -> Option<Role> {
        match s.trim().to_ascii_lowercase().as_str() {
            "step" => Some(Role::Derive),
            "sink" => Some(Role::Output),
            other => Role::ALL.into_iter().find(|r| r.as_str() == other),
        }
    }

    /// What the catalogue may take from a node of this role besides values (and cost).
    pub fn writes(self) -> &'static [Writes] {
        use Writes::*;
        match self {
            Role::Source => &[Facts, Derivatives, Texts, Children],
            Role::Meta => &[Facts],
            Role::Derive => &[Facts, Derivatives, Children],
            Role::Extract => &[Facts, Derivatives, Texts],
            Role::Make => &[Facts, Derivatives, Made],
            // (a row's picture is kept beside it: `data.image_qa`)
            Role::Dataset => &[Facts, Derivatives],
            Role::Output | Role::Control | Role::Query => &[],
        }
    }

    /// Whether a node of this role may give back these outputs; if not, what it wrote that it may not.
    pub fn allows(self, out: &StepOutputs) -> Result<(), String> {
        let has = [
            (
                Writes::Facts,
                !out.facts.is_empty() || out.meta.as_ref().is_some_and(|m| !m.is_empty()),
            ),
            (Writes::Derivatives, !out.derivatives.is_empty()),
            (Writes::Texts, !out.texts.is_empty()),
            (Writes::Children, !out.children.is_empty()),
            (Writes::Made, !out.made.is_empty()),
        ];
        let bad: Vec<&str> = has
            .into_iter()
            .filter(|(w, on)| *on && !self.writes().contains(w))
            .map(|(w, _)| w.words())
            .collect();
        if bad.is_empty() {
            return Ok(());
        }
        let may = match self.writes() {
            [] => "only values".to_string(),
            ws => {
                let words: Vec<&str> = ws.iter().map(|w| w.words()).collect();
                format!("values and {}", words.join(", "))
            }
        };
        Err(format!(
            "a {} node gave back {}, but a {} node keeps {may}",
            self.as_str(),
            bad.join(" and "),
            self.as_str()
        ))
    }
}

impl fmt::Display for Role {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// What a step says about itself. Built-in steps make theirs once; a plugin node's comes from its
/// manifest, so every field is owned.
#[derive(Clone, Debug, Serialize)]
pub struct StepSpec {
    /// Its kind: `image.ocr`, `plugin.hello.greet`. Saved flows name it, so it never changes.
    pub kind: String,
    /// Bumped when its outputs change for the same inputs and params: part of the memo key.
    pub version: u32,
    pub title: String,
    pub doc: String,
    /// Where the canvas lists it: `take-in/audio`, `make/image`, `datasets/mask`.
    pub group: String,
    pub role: Role,
    pub inputs: Vec<Port>,
    pub outputs: Vec<Port>,
    /// Its parameters as a JSON Schema (an object's properties); the canvas builds its form from it.
    pub params: Value,
    pub class: Class,
    /// For the remote class: the server its calls go to (`comfyui:main`); it names the lane.
    pub remote: Option<String>,
    /// Which resources it takes (kinds, mimes); others are skipped.
    pub accepts: Option<Predicate>,
    /// An input it fans out over in shards: an array value is cut into shards of [`MAP_CHUNK`] elements,
    /// each an item of its own, and the shards' outputs are merged.
    pub map_over: Option<String>,
    /// Items per call on the GPU (the step's own batching).
    pub batch: Option<usize>,
    /// A fact key: the step is skipped when a source better than a model already has it.
    pub source_first: Option<String>,
    pub retry: RetryPolicy,
    /// Its outputs depend only on its inputs and params, so they're kept under a memo key and never
    /// worked out twice. Off for steps that look elsewhere (the file system, the clock) or act (send).
    pub memo: bool,
    /// The owner looks at each item before it runs (a review node): its items wait for `approve`.
    pub gate: bool,
    /// What an item holds in memory while it runs, in MiB (a plugin's `memory_mb`): it starts only when the
    /// app's memory budget has room (ADR-053). None: it asks for nothing here (a model it loads asks itself).
    pub memory_mb: Option<u64>,
    /// Slow work that can wait: every run's other items go first, whatever came in when, so a new document is read
    /// (and found by its words) before the thousands before it have all their facts. 0: it doesn't wait; the higher,
    /// the later it goes.
    pub waits: u8,
}

/// The last [`StepSpec::waits`].
pub const LAST: u8 = 2;

/// Elements per shard when a step maps over an input.
pub const MAP_CHUNK: usize = 256;

fn ident_ok(s: &str, dots: bool) -> bool {
    let mut parts = s.split('.');
    let ok = |p: &str| {
        !p.is_empty()
            && p.chars()
                .next()
                .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
            && p.chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
    };
    if dots {
        parts.all(ok)
    } else {
        !s.contains('.') && ok(s)
    }
}

/// Whether `s` can be a step kind (`image.ocr`, `plugin.hello.greet`): lower-case words of letters,
/// digits, `_` and `-`, joined by dots.
pub fn kind_ok(s: &str) -> bool {
    ident_ok(s, true)
}

/// Whether `s` can be a port name: a lower-case word of letters, digits and `_` (no dots).
pub fn port_name_ok(s: &str) -> bool {
    ident_ok(s, false) && !s.contains('-')
}

impl StepSpec {
    /// A spec with the defaults: a step of role `Derive`, no ports, no params, memoized, not a gate.
    pub fn new(kind: &str, version: u32, class: Class) -> StepSpec {
        StepSpec {
            kind: kind.to_string(),
            version,
            title: kind.to_string(),
            doc: String::new(),
            group: String::new(),
            role: Role::Derive,
            inputs: Vec::new(),
            outputs: Vec::new(),
            params: json!({"type": "object", "properties": {}}),
            class,
            remote: None,
            accepts: None,
            map_over: None,
            batch: None,
            source_first: None,
            retry: RetryPolicy::default(),
            memo: true,
            gate: false,
            memory_mb: None,
            waits: 0,
        }
    }

    /// Slow work that lets every run's other items go first.
    pub fn can_wait(mut self) -> StepSpec {
        self.waits = LAST;
        self
    }

    /// Work that makes a file better found: it lets the reading of every file go first, and goes before what can wait.
    pub fn after_reading(mut self) -> StepSpec {
        self.waits = 1;
        self
    }

    /// What an item holds in memory while it runs, in MiB.
    pub fn memory_mb(mut self, mb: u64) -> StepSpec {
        self.memory_mb = Some(mb);
        self
    }

    pub fn title(mut self, title: &str) -> StepSpec {
        self.title = title.to_string();
        self
    }

    pub fn doc(mut self, doc: &str) -> StepSpec {
        self.doc = doc.to_string();
        self
    }

    pub fn group(mut self, group: &str) -> StepSpec {
        self.group = group.to_string();
        self
    }

    pub fn role(mut self, role: Role) -> StepSpec {
        self.role = role;
        self
    }

    pub fn input(mut self, port: Port) -> StepSpec {
        self.inputs.push(port);
        self
    }

    pub fn output(mut self, port: Port) -> StepSpec {
        self.outputs.push(port);
        self
    }

    pub fn params(mut self, schema: Value) -> StepSpec {
        self.params = schema;
        self
    }

    pub fn remote(mut self, server: &str) -> StepSpec {
        self.remote = Some(server.to_string());
        self
    }

    pub fn accepts(mut self, p: Predicate) -> StepSpec {
        self.accepts = Some(p);
        self
    }

    pub fn map_over(mut self, port: &str) -> StepSpec {
        self.map_over = Some(port.to_string());
        self
    }

    pub fn batch(mut self, n: usize) -> StepSpec {
        self.batch = Some(n);
        self
    }

    pub fn source_first(mut self, fact: &str) -> StepSpec {
        self.source_first = Some(fact.to_string());
        self
    }

    pub fn retry(mut self, policy: RetryPolicy) -> StepSpec {
        self.retry = policy;
        self
    }

    pub fn memo(mut self, on: bool) -> StepSpec {
        self.memo = on;
        self
    }

    pub fn gate(mut self, on: bool) -> StepSpec {
        self.gate = on;
        self
    }

    pub fn find_input(&self, name: &str) -> Option<&Port> {
        self.inputs.iter().find(|p| p.name == name)
    }

    pub fn find_output(&self, name: &str) -> Option<&Port> {
        self.outputs.iter().find(|p| p.name == name)
    }

    /// The lane its items wait in: `gpu`, `cpu`, `io`, or `remote:<server>`.
    pub fn lane(&self) -> String {
        match self.class {
            Class::Gpu => "gpu".into(),
            Class::Cpu => "cpu".into(),
            Class::Io => "io".into(),
            Class::Remote => format!("remote:{}", self.remote.as_deref().unwrap_or("default")),
        }
    }

    /// What's wrong with it, if anything (plugin manifests are checked with this when registered).
    pub fn check(&self) -> Vec<Problem> {
        let at = format!("steps.{}", self.kind);
        let mut out = Vec::new();
        if !kind_ok(&self.kind) {
            out.push(Problem::new(
                &at,
                "kind",
                format!(
                    "`{}` isn't a step kind (lower-case words joined by dots)",
                    self.kind
                ),
            ));
        }
        if self.version == 0 {
            out.push(Problem::new(&at, "version", "a step's version starts at 1"));
        }
        for (side, ports) in [("inputs", &self.inputs), ("outputs", &self.outputs)] {
            let mut seen = std::collections::BTreeSet::new();
            for p in ports {
                if !port_name_ok(&p.name) {
                    out.push(Problem::new(
                        format!("{at}.{side}"),
                        "port",
                        format!("`{}` isn't a port name", p.name),
                    ));
                }
                if !seen.insert(p.name.as_str()) {
                    out.push(Problem::new(
                        format!("{at}.{side}"),
                        "port",
                        format!("port `{}` is there twice", p.name),
                    ));
                }
            }
        }
        if let Some(m) = &self.map_over
            && self.find_input(m).is_none()
        {
            out.push(Problem::new(
                &at,
                "map_over",
                format!("map_over names `{m}`, which isn't one of its inputs"),
            ));
        }
        if self.batch == Some(0) {
            out.push(Problem::new(&at, "batch", "batch must be at least 1"));
        }
        if !(self.params.is_object()
            && matches!(self.params.get("type"), None | Some(Value::String(_))))
        {
            out.push(Problem::new(
                &at,
                "params",
                "params must be a JSON Schema object",
            ));
        }
        if self.role == Role::Output && self.memo {
            out.push(Problem::new(
                &at,
                "memo",
                "an output node sends something each time it runs, so it can't be memoized (memo: false)",
            ));
        }
        if let Some(p) = &self.accepts
            && p.tests_outputs()
        {
            out.push(Problem::new(
                &at,
                "accepts",
                "accepts looks at resources only, not outputs",
            ));
        }
        out
    }
}

/// A run's id.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct RunId(pub String);

impl fmt::Display for RunId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl RunId {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// A part of a node's work on one resource. Its key is kept in the item (and the memo key): frame
/// ranges `frames=000000-000255`, a time `t=000123.456`, a page `page=3`; `""` is the whole.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Shard {
    pub key: String,
}

impl Shard {
    pub fn whole() -> Shard {
        Shard { key: String::new() }
    }

    pub fn new(key: impl Into<String>) -> Shard {
        Shard { key: key.into() }
    }

    /// `<name>=<start>-<end>`, zero-padded to `width` digits, so keys sort as the ranges do.
    pub fn range(name: &str, start: u64, end: u64, width: usize) -> Shard {
        Shard::new(format!("{name}={start:0width$}-{end:0width$}"))
    }

    /// The range of a key made by [`range`](Self::range).
    pub fn parse_range(&self) -> Option<(u64, u64)> {
        let (_, r) = self.key.split_once('=')?;
        let (a, b) = r.split_once('-')?;
        Some((a.parse().ok()?, b.parse().ok()?))
    }

    pub fn is_whole(&self) -> bool {
        self.key.is_empty()
    }
}

/// Whether a step can run here now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Readiness {
    Ready,
    /// It needs something that isn't there (`ffmpeg`, `comfyui:main`): its items wait, blocked on it.
    Blocked(String),
}

/// Where a long step keeps its place: what it saved last time (after a crash, a pause or a retry), and
/// a way to save more. While its run pauses, `save` keeps the state and answers [`StepError::paused`],
/// so a step that passes the error on (`?`) stops there.
pub trait Checkpoint: Send + Sync {
    fn load(&self) -> Option<Value>;
    fn save(&self, state: &Value) -> Result<(), StepError>;
    /// Keeps a log line with the item's trace (ADR-079 part 2); by default it goes nowhere.
    fn log(&self, _level: &str, _msg: &str, _fields: Value) {}
}

/// The node pause (paused.json): `Finish` lets running items end and starts no more; `Now` also stops
/// the running ones (back to ready, not counted as a crash).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Pause {
    None,
    Finish,
    Now,
}

/// What triage makes of a file (`server::triage::inspect::look`): readable, or why not.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FileState {
    Ok,
    Empty,
    ICloud,
    Gone,
    Permission,
    Unreadable,
}

impl FileState {
    /// triage's Reason id.
    pub fn id(self) -> &'static str {
        match self {
            FileState::Ok => "ok",
            FileState::Empty => "empty",
            FileState::ICloud => "icloud",
            FileState::Gone => "gone",
            FileState::Permission => "permission",
            FileState::Unreadable => "unreadable",
        }
    }
}

/// What the app gives the engine (P4's `AppHost`, over `fusion_server::runtime` and `triage`). The
/// engine itself only asks the first four; steps may ask the rest, and reach the app's own services
/// through [`as_any`](Host::as_any) (fusion-flow can't name them: it doesn't depend on the app).
pub trait Host: Send + Sync + 'static {
    /// The node pause (`fusion_server::runtime::pause_state`).
    fn paused(&self) -> Pause {
        Pause::None
    }

    /// A transcription run is going (`watcher.run_going()`): the GPU lane waits for it.
    fn transcribing(&self) -> bool {
        false
    }

    /// The worker limit in force now (`fusion_reads::limit::effective`: CPU count, schedule, the app's
    /// limit): the CPU lane is never wider.
    fn cpu_limit(&self) -> Option<usize> {
        None
    }

    /// How many steps at once the runs nobody waits for may have on the CPU lane now, the computer being busy with
    /// something else (ADR-185): those a flow starts by itself and backfills, a priority of at most
    /// [`crate::runner::priority::LIVE`]. None: no such limit; 0: they start nothing at all, and what they have going
    /// stops as a paused run's does.
    fn own_limit(&self) -> Option<usize> {
        None
    }

    /// How far ahead of UTC the clock on the wall is at a moment, in seconds: what a schedule at a time of day goes by
    /// (ADR-205).
    fn utc_offset(&self, _at: f64) -> i64 {
        0
    }

    /// Whether a flow whose schedule is due has anything to do (ADR-205): one that waits for something new to come in
    /// starts no run, and so leaves no line in the history, until there is something. Asked on the scheduler's thread,
    /// so it answers at once.
    fn worth_starting(&self, _flow: &Flow) -> bool {
        true
    }

    /// Sends an event to the app's bus (`Api::publish`): `flow.run`, `flow.progress`, `flow.item`.
    fn publish(&self, _event: &Value) {}

    /// Hands a recording to the watcher (as `POST /api/watch/add`).
    fn transcribe(&self, _path: &str) -> Result<(), String> {
        Err("transcribing isn't available here".to_string())
    }

    /// Takes a recording out of the watcher's queue (`watcher.skip`).
    fn unqueue(&self, _path: &str) -> bool {
        false
    }

    /// What triage makes of a file.
    fn file_state(&self, _path: &Path) -> FileState {
        FileState::Ok
    }

    /// Whether a flow's automatic run takes this resource, as far as its source says (ADR-060: a watched folder's
    /// `flows: {"<id>": false}`). Runs started by hand aren't asked.
    fn admits(&self, _flow: &str, _resource: &ResourceView) -> bool {
        true
    }

    /// Why a step doesn't run now, whoever asked: the feature it is, is off (ADR-213). It's skipped with this said, and
    /// the steps after it get nothing from it.
    fn off(&self, _step: &str) -> Option<String> {
        None
    }

    /// The host itself, for steps that know its type (`env.host.as_any().downcast_ref::<AppHost>()`).
    fn as_any(&self) -> &dyn Any;
}

/// What every step of a runner shares.
#[derive(Clone)]
pub struct StepEnv {
    pub host: Arc<dyn Host>,
    /// Items' work folders are made under it (`<work_root>/<run>/<item>`).
    pub work_root: PathBuf,
}

/// What one run of a step gets.
pub struct StepCtx<'a> {
    pub resource: &'a ResourceView,
    /// The node's params, with the schema's defaults filled in.
    pub params: &'a Value,
    pub shard: &'a Shard,
    pub run: &'a RunId,
    pub node: &'a str,
    /// The item's id in flows.db (for logs).
    pub item: i64,
    /// 1 on the first try.
    pub attempt: u32,
    /// Fired when the run is cancelled, on a pause "now" and when the app stops; steps check it.
    pub cancel: CancellationToken,
    /// This item's own folder; the step makes it when it needs it (`create_dir_all`). Files it names in
    /// its outputs are moved out by the output store; the folder goes when the item is finished.
    pub work_dir: PathBuf,
    pub env: &'a StepEnv,
    /// 0..1, shown on the item.
    pub progress: &'a (dyn Fn(f64) + Send + Sync),
    pub checkpoint: &'a dyn Checkpoint,
}

impl StepCtx<'_> {
    /// The key an output node sends with what it sends (an `Idempotency-Key` header, a message id), so
    /// the far side can drop a repeat: the same for every attempt of this item (its run, node, item
    /// and shard), different for any other.
    pub fn idempotency_key(&self) -> String {
        idempotency_key(self.run, self.node, self.item, &self.shard.key)
    }

    /// A structured log line on this item's trace (level `debug`, `info`, `warn` or `error`; `fields` any JSON, cut
    /// past 4 KB), shown under the run's timeline and at `GET /api/flows/runs/{run}/trace` (ADR-079 part 2).
    pub fn log(&self, level: &str, msg: &str, fields: Value) {
        self.checkpoint.log(level, msg, fields);
    }
}

/// [`StepCtx::idempotency_key`]: 32 hex digits of a SHA-256 over the run, node, item and shard.
pub fn idempotency_key(run: &RunId, node: &str, item: i64, shard: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    for part in [
        "fusion-idempotency-1",
        run.as_str(),
        node,
        &item.to_string(),
        shard,
    ] {
        h.update(part.as_bytes());
        h.update([0u8]);
    }
    h.finalize()
        .iter()
        .take(16)
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// A derivative to keep (§3 `derivatives`): a frame, a thumbnail, OCR blocks, detections.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct NewDerivative {
    /// keyframe|frame|thumb|page_image|scenes|ocr|caption|detections|faces|body|attachment|proxy
    pub kind: String,
    /// `t=000123.456`, `page=3`, `shard=000000-000255`
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub t0: Option<f64>,
    #[serde(default)]
    pub t1: Option<f64>,
    #[serde(default)]
    pub page: Option<i64>,
    /// [x, y, w, h] in 0..1
    #[serde(default)]
    pub r#box: Option<[f64; 4]>,
    #[serde(default)]
    pub mime: Option<String>,
    /// A file in the item's work folder, moved into the derived store.
    #[serde(default)]
    pub file: Option<PathBuf>,
    /// Inline JSON or text (OCR blocks, detections).
    #[serde(default)]
    pub data: Option<Value>,
    /// The key of another derivative in the same outputs it belongs to (the OCR of a frame).
    #[serde(default)]
    pub parent: Option<String>,
}

/// Facts from one source (§3 `resource_facts`); the producer is the step's `kind@version`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NewFacts {
    pub source: FactSource,
    pub data: Value,
    #[serde(default)]
    pub confidence: Option<f64>,
}

/// Changes to the resource's own metadata (ADR-066): the person's facts (source and producer `user`), which the core
/// changes in place, so one key or one tag is the same whoever set it (the person, a flow's node, a plugin). `set`
/// takes dot paths (`exif.make`: a key inside an object), `remove` the same; `tag` and `untag` change the `tags` list
/// (trimmed, lower case, each once). A tag new to the resource is published as `tag.added`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MetaChange {
    #[serde(default, skip_serializing_if = "serde_json::Map::is_empty")]
    pub set: serde_json::Map<String, Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub remove: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tag: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub untag: Vec<String>,
}

impl MetaChange {
    pub fn is_empty(&self) -> bool {
        self.set.is_empty()
            && self.remove.is_empty()
            && self.tag.is_empty()
            && self.untag.is_empty()
    }
}

/// A tag as it is kept: trimmed, inner runs of white space one space, lower case; None when nothing is left or it is
/// longer than 100 characters.
pub fn tag_norm(tag: &str) -> Option<String> {
    let t = tag
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    (!t.is_empty() && t.chars().count() <= 100).then_some(t)
}

/// Text to index (§3 `resource_text`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct NewText {
    /// ocr|caption|page|cell|body|subject|label
    pub kind: String,
    pub text: String,
    #[serde(default)]
    pub t0: Option<f64>,
    #[serde(default)]
    pub page: Option<i64>,
    #[serde(default)]
    pub lang: Option<String>,
    /// The key of the derivative it was read from.
    #[serde(default)]
    pub derivative: Option<String>,
}

/// A resource found inside this one (a mailbox's message, an email's attachment): it is catalogued and
/// enters the same run.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct NewResource {
    pub kind: String,
    /// `msg:<n>@<offset>+<len>`, `att:<n>`, `page:<n>`
    #[serde(default)]
    pub part: Option<String>,
    /// A file in the work folder, moved into the derived store.
    #[serde(default)]
    pub path: Option<PathBuf>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub mime: Option<String>,
    #[serde(default)]
    pub facts: Option<Value>,
}

/// Something made (§3 `generations`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct NewMade {
    pub kind: String,
    pub file: PathBuf,
    /// builtin:kokoro | comfyui:<server> | llm:<endpoint>/<model> | plugin:<id>/<node>
    pub executor: String,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub prompt: Option<String>,
    #[serde(default)]
    pub params: Option<Value>,
    #[serde(default)]
    pub seed: Option<i64>,
    #[serde(default)]
    pub cost: Option<f64>,
    #[serde(default)]
    pub consent: Option<String>,
}

/// What a step gives back: values on its output ports, and what the output store writes to the
/// catalogue with the memo, in one transaction.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct StepOutputs {
    #[serde(default)]
    pub values: Values,
    #[serde(default)]
    pub derivatives: Vec<NewDerivative>,
    #[serde(default)]
    pub facts: Vec<NewFacts>,
    #[serde(default)]
    pub texts: Vec<NewText>,
    #[serde(default)]
    pub children: Vec<NewResource>,
    #[serde(default)]
    pub made: Vec<NewMade>,
    /// What paid calls cost; counted against the run's budget.
    #[serde(default)]
    pub cost: Option<f64>,
    /// Changes to the resource's own metadata and tags (counted as facts for what a role may write).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meta: Option<MetaChange>,
}

impl StepOutputs {
    pub fn values(values: Values) -> StepOutputs {
        StepOutputs {
            values,
            ..StepOutputs::default()
        }
    }

    pub fn value(mut self, port: &str, v: Value) -> StepOutputs {
        self.values.insert(port.to_string(), v);
        self
    }

    /// Nothing but values: no catalogue write is needed beyond the memo.
    pub fn values_only(&self) -> bool {
        self.derivatives.is_empty()
            && self.facts.is_empty()
            && self.texts.is_empty()
            && self.children.is_empty()
            && self.made.is_empty()
            && self.meta.as_ref().is_none_or(MetaChange::is_empty)
    }
}

/// The values of a node run for each element (ADR-061): per port, one value per element in shard order (null where
/// an element put out nothing on it), never flattened.
pub fn each_values(parts: Vec<(Shard, Values)>) -> Values {
    let mut ports: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    let n = parts.len();
    for (i, (_, values)) in parts.into_iter().enumerate() {
        for (port, v) in values {
            ports.entry(port).or_insert_with(|| vec![Value::Null; n])[i] = v;
        }
    }
    ports
        .into_iter()
        .map(|(port, vs)| (port, Value::Array(vs)))
        .collect()
}

/// The default merge of a sharded node's values: per port, in shard order, the arrays put end to end,
/// or the values in an array when they aren't all arrays.
pub fn merge_values(parts: Vec<(Shard, Values)>) -> Values {
    let mut ports: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    for (_, values) in parts {
        for (port, v) in values {
            ports.entry(port).or_default().push(v);
        }
    }
    ports
        .into_iter()
        .map(|(port, vs)| {
            let merged = if vs.iter().all(Value::is_array) {
                Value::Array(
                    vs.into_iter()
                        .flat_map(|v| match v {
                            Value::Array(xs) => xs,
                            other => vec![other],
                        })
                        .collect(),
                )
            } else {
                Value::Array(vs)
            };
            (port, merged)
        })
        .collect()
}

/// A step. Built-in steps implement it directly; plugin nodes through [`crate::contract::ExecStep`].
#[async_trait::async_trait]
pub trait Step: Send + Sync + 'static {
    fn spec(&self) -> &StepSpec;

    /// This step as a node with these params has it, when they change its spec: the Python node's own ports, or its
    /// outputs not kept because its code calls out. None (the default): it's the same for every node.
    fn fitted(&self, _params: &Value) -> Option<std::sync::Arc<dyn Step>> {
        None
    }

    /// Whether it can run here now; looked at before each item is started.
    fn ready(&self, _env: &StepEnv) -> Readiness {
        Readiness::Ready
    }

    /// What an item of a node with these params holds in memory while it runs, in MiB: the spec's by
    /// default. A step whose size is a param (the Python node's `memory_mb`) says so here.
    fn memory_mb(&self, _params: &Value) -> Option<u64> {
        self.spec().memory_mb
    }

    /// The lane a node of this step waits in, given the node's params (defaults filled in): the spec's
    /// by default. A step whose server is a param (an LLM endpoint, a URL's host) names it here, so each
    /// server gets a lane of its own (`remote:<server>`, sized in flows.json).
    fn lane(&self, _params: &Value) -> String {
        self.spec().lane()
    }

    /// What its outputs depend on beyond its params and the values its edges bring, worked out as an
    /// item starts: an LLM step's model and settings when the node leaves them to the app's, the
    /// revision of the text it reads off the resource (a recording's transcript changes under the same
    /// file). It goes into the memo key as the input `@extra`, so a change of it is new work; None (the
    /// default) leaves the key as it was.
    fn memo_extra(
        &self,
        _params: &Value,
        _resource: &ResourceView,
        _inputs: &Values,
        _env: &StepEnv,
    ) -> Option<Value> {
        None
    }

    /// The shards of one resource's work, worked out when its item is started (without
    /// `map_over`: one, the whole). Each shard is an item of its own, so finished shards stay finished.
    fn shards(&self, _ctx: &StepCtx<'_>, _inputs: &Inputs) -> Result<Vec<Shard>, StepError> {
        Ok(vec![Shard::whole()])
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError>;

    /// The node's values from its shards' (in shard order).
    fn merge(&self, parts: Vec<(Shard, Values)>) -> Result<Values, StepError> {
        Ok(merge_values(parts))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::PortType;

    #[test]
    fn roles() {
        for r in Role::ALL {
            assert_eq!(Role::parse(r.as_str()), Some(r));
            assert_eq!(serde_json::to_value(r).unwrap(), json!(r.as_str()));
            assert_eq!(
                serde_json::from_value::<Role>(json!(r.as_str())).unwrap(),
                r
            );
        }
        // the names before RL are still read
        assert_eq!(
            serde_json::from_value::<Role>(json!("step")).unwrap(),
            Role::Derive
        );
        assert_eq!(
            serde_json::from_value::<Role>(json!("sink")).unwrap(),
            Role::Output
        );
        assert_eq!(Role::parse("Sink"), Some(Role::Output));
        assert_eq!(Role::parse("nope"), None);

        let facts = StepOutputs {
            facts: vec![NewFacts {
                source: FactSource::Derived,
                data: json!({"a": 1}),
                confidence: None,
            }],
            ..StepOutputs::default()
        };
        let made = StepOutputs {
            made: vec![NewMade::default()],
            ..StepOutputs::default()
        };
        assert!(Role::Meta.allows(&facts).is_ok());
        assert!(Role::Make.allows(&made).is_ok());
        assert!(Role::Derive.allows(&made).is_err());
        assert_eq!(
            Role::Query.allows(&facts).unwrap_err(),
            "a query node gave back facts, but a query node keeps only values"
        );
        for r in Role::ALL {
            assert!(r.allows(&StepOutputs::default()).is_ok());
        }
        // metadata and tags are facts: a meta node may change them, a query node may not
        let tagged = StepOutputs {
            meta: Some(MetaChange {
                tag: vec!["x".into()],
                ..MetaChange::default()
            }),
            ..StepOutputs::default()
        };
        assert!(Role::Meta.allows(&tagged).is_ok());
        assert!(Role::Query.allows(&tagged).is_err());
        assert_eq!(tag_norm("  Big   Trip "), Some("big trip".into()));
        assert_eq!(tag_norm("   "), None);

        let out = StepSpec::new("x.send", 1, Class::Io).role(Role::Output);
        assert!(out.check().iter().any(|p| p.code == "memo"));
        assert!(out.memo(false).check().is_empty());
    }

    #[test]
    fn idempotency_keys() {
        let run = RunId("r1".into());
        let k = idempotency_key(&run, "send", 7, "");
        assert_eq!(k.len(), 32);
        assert_eq!(k, idempotency_key(&run, "send", 7, ""));
        assert_ne!(k, idempotency_key(&run, "send", 8, ""));
        assert_ne!(k, idempotency_key(&run, "send", 7, "page=1"));
        assert_ne!(k, idempotency_key(&RunId("r2".into()), "send", 7, ""));
    }

    #[test]
    fn names() {
        assert!(
            kind_ok("image.ocr") && kind_ok("plugin.hello.greet") && kind_ok("data.pairs.turns")
        );
        assert!(
            !kind_ok("Image.ocr") && !kind_ok("image..ocr") && !kind_ok(".x") && !kind_ok("a|b")
        );
        assert!(port_name_ok("text_blocks") && !port_name_ok("a.b") && !port_name_ok("a-b"));
        let spec = StepSpec::new("x.y", 0, Class::Remote)
            .input(Port::new("a", PortType::Text))
            .input(Port::new("a", PortType::Text))
            .map_over("b");
        let codes: Vec<String> = spec.check().into_iter().map(|p| p.code).collect();
        assert_eq!(codes, ["version", "port", "map_over"]);
        assert_eq!(spec.lane(), "remote:default");
    }

    #[test]
    fn shards_and_merge() {
        let s = Shard::range("frames", 0, 255, 6);
        assert_eq!(s.key, "frames=000000-000255");
        assert_eq!(s.parse_range(), Some((0, 255)));
        let parts = vec![
            (
                Shard::new("a"),
                Values::from([
                    ("x".to_string(), json!([1, 2])),
                    ("y".to_string(), json!(1)),
                ]),
            ),
            (
                Shard::new("b"),
                Values::from([("x".to_string(), json!([3])), ("y".to_string(), json!(2))]),
            ),
        ];
        let m = merge_values(parts);
        assert_eq!(m["x"], json!([1, 2, 3]));
        assert_eq!(m["y"], json!([1, 2]));
    }
}
