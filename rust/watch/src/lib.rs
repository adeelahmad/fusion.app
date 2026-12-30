//! pytts/watch.py: watched folders, whose new recordings are transcribed on their own.
//!
//! Folders are polled; a file is taken once unchanged for `watch_settle` seconds. Ready files go to an
//! ordinary pytts run in a child process (`pytts --json --files-from LIST`), one run at a time; the
//! watcher keeps looking while it goes. A folder can take only recordings where a named voice speaks,
//! be watched on one node only, or send its recordings to another node. A folder on an rclone remote is
//! listed every remote_poll_minutes; a new recording there is taken by a node with room, fetched to the
//! mirror as its run starts, its outputs copied back. Each run writes its own log
//! (logs/runs/watch-*.log).

#![forbid(unsafe_code)]

use std::collections::{HashMap, HashSet};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use fusion_catalogue::Store;
use fusion_catalogue::clock;
use fusion_config::{PyError, Result};
use fusion_nodes::nodes::{self as N, Ctx};
use fusion_nodes::peer::{Event, described};
use fusion_reads::db::{self, at};
use fusion_reads::py::{int, s};
use fusion_reads::select::{Discovery, Filters, Ignore};
use fusion_reads::sources::{self as SRC, SourceRules};
use fusion_reads::storage as ST;
use indexmap::IndexMap;
use pycompat::{Dict, Py};
use tokio::io::{AsyncBufReadExt, BufReader};

pub type Log = Arc<dyn Fn(&str) + Send + Sync>;
pub type OnEvent = Arc<dyn Fn(Dict) + Send + Sync>;
/// The command a run is: (the list file, known voices only) -> argv.
pub type Command = Arc<dyn Fn(&Watcher, &str, bool, &[String]) -> Vec<String> + Send + Sync>;

fn d(pairs: Vec<(&str, Py)>) -> Dict {
    let mut out = Dict::new();
    for (k, v) in pairs {
        out.insert(s(k), v);
    }
    out
}

fn get<'a>(d: &'a Dict, k: &str) -> &'a Py {
    d.get_str(k).unwrap_or(&Py::None)
}

fn opts(f: &Dict) -> Dict {
    match get(f, "options") {
        Py::Dict(o) => o.clone(),
        _ => Dict::new(),
    }
}

fn path_of(f: &Dict) -> String {
    get(f, "path").to_str()
}

fn plural(n: usize) -> &'static str {
    if n != 1 { "s" } else { "" }
}

fn now() -> f64 {
    clock::time()
}

fn py_float(v: &Py, default: f64) -> f64 {
    fusion_reads::py::py_float(v).unwrap_or(default)
}

fn py_int(v: &Py) -> i64 {
    fusion_reads::py::py_int(v).unwrap_or(0)
}

/// `remote:path`, not a folder here.
fn is_remote_like(p: &str) -> bool {
    p.contains(':') && !Path::new(p).is_dir()
}

/// `len(Path(p).parts)`.
fn depth(p: &str) -> usize {
    let mut n = usize::from(p.starts_with('/'));
    n += p.split('/').filter(|x| !x.is_empty() && *x != ".").count();
    n
}

/// `_inside(child, parent)`: child is parent or under it.
fn inside(child: &str, parent: &str) -> bool {
    let (Ok(c), Ok(p)) = (
        fusion_config::path::resolve(child),
        fusion_config::path::resolve(parent),
    ) else {
        return false;
    };
    c == p || c.starts_with(&format!("{}/", p.trim_end_matches('/')))
}

/// `_rel(p, root)`: the path under the folder, / separated.
fn rel_to(p: &Path, root: &Path) -> String {
    if let Ok(r) = p.strip_prefix(root) {
        return r.to_string_lossy().to_string();
    }
    if let (Ok(a), Ok(b)) = (std::fs::canonicalize(p), std::fs::canonicalize(root))
        && let Ok(r) = a.strip_prefix(&b)
    {
        return r.to_string_lossy().to_string();
    }
    p.file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default()
}

/// A remote folder's last listing.
#[derive(Clone, Debug, Default)]
struct Listing {
    rows: IndexMap<String, (i64, f64)>,
    skipped: Dict,
    listed: f64,
    error: String,
    note: String,
    seen: i64,
    ok: bool,
    task: bool,
    listing: Option<f64>,
    poll: f64,
}

/// What a run knows of a remote recording it fetches.
#[derive(Clone, Debug)]
struct RemoteFile {
    size: Option<i64>,
    modified: f64,
    back: bool,
}

#[derive(Clone, Debug)]
struct Failure {
    error: String,
    tries: i64,
    sig: (i64, i64),
    at: f64,
    next: f64,
}

#[derive(Default)]
struct State {
    seen: HashMap<String, (i64, i64, f64)>,
    handled: HashMap<String, (i64, i64)>,
    /// Files the last run had nothing to do for ("skipped": done before), with their size and modified
    /// time then: not handed to a run again by the voices-only look until they change, the voices change
    /// (`voices_stamp`) or you Retry them. Without it a file the look and the run disagree on went to a
    /// run on every look, each one ending "0 transcribed".
    idle: HashMap<String, (i64, i64)>,
    voices_stamp: String,
    queue: Vec<String>,
    in_run: HashSet<String>,
    pid: Option<i32>,
    proc_done: bool,
    running: Option<Dict>,
    finished: Vec<String>,
    recent: Vec<Py>,
    run_logs: Vec<Dict>,
    run_log: Option<std::fs::File>,
    last_scan: f64,
    scanning: f64,
    settling: usize,
    settling_files: Vec<Dict>,
    elsewhere: IndexMap<String, Dict>,
    per_folder: IndexMap<String, i64>,
    /// folder -> how many files of each kind it holds but doesn't take in (local folders without `kinds`).
    left_kinds: IndexMap<String, IndexMap<String, i64>>,
    /// path -> (size, mtime) of a recording that failed then.
    failed_sig: HashMap<String, (i64, i64)>,
    stopping: bool,
    runs: i64,
    errors: Vec<String>,
    gated: HashMap<String, bool>,
    /// path -> its folder's before-transcribing flags
    prep_of: HashMap<String, Vec<String>>,
    remote_of: HashMap<String, (String, bool)>,
    me: Option<String>,
    bad: HashMap<String, String>,
    file_logs: IndexMap<String, String>,
    paused: bool,
    /// The computer is busy with something else ([`Watcher::ease`]): only files asked for by hand are taken.
    eased: bool,
    /// Files a person asked for ([`Watcher::by_hand`]), until a run has done them.
    by_hand: HashSet<String>,
    draining: bool,
    suspended: bool,
    /// The run is on its way to a stop ([`Watcher::put_down`]), asked again after this long.
    put_down: Option<Duration>,
    front: Vec<String>,
    series: Vec<Py>,
    last_series: Vec<Py>,
    remote_state: IndexMap<String, Listing>,
    remote_files: IndexMap<String, RemoteFile>,
    local_of: HashMap<String, String>,
    uri_of: IndexMap<String, String>,
    waiting: Vec<String>,
    fetching: Option<Dict>,
    fetch_failures: IndexMap<String, Failure>,
    list_now: bool,
    inline_lists: bool,
    /// A long-running watch: a remote folder's first listing is made in the background too, so a
    /// slow remote (a whole Google Drive) doesn't hold up the queue.
    first_in_background: bool,
    peers: Option<bool>,
}

/// Papers in a remote folder that asks for them: (`remote:path`, size: -1 when the remote can't say, modified).
pub type Papers = Vec<(String, i64, f64)>;

/// Who copies them here (the app): called with every one of a settled listing, and works out itself what it has.
pub static TAKE_PAPERS: std::sync::OnceLock<fn(Papers)> = std::sync::OnceLock::new();

/// The watcher.
pub struct Watcher {
    pub ctx: Ctx,
    fixed_dirs: Vec<String>,
    log: Log,
    on_event: OnEvent,
    use_db: bool,
    st: Mutex<State>,
    wake: Arc<Event>,
    run_task: Mutex<Option<tokio::task::JoinHandle<()>>>,
    /// Files were queued to be sent to a node (the sender is poked).
    pub on_send: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
    pub command: Mutex<Command>,
    /// Files no run transcribes (not recordings, a folder with transcription off, or no speech model set up) are
    /// catalogued as resources of their own (ADR-060). Off unless the app turns it on, so the parity probe sees the
    /// original's watcher.
    catalogue_rest: AtomicBool,
}

/// One file a look queued to be sent: (its path, its folder, (size, mtime_ns)).
type ToSend = (String, Dict, (i64, i64));

/// The look's one catalogue connection for claims (opened when first needed).
#[derive(Default)]
struct Claims {
    store: Option<Arc<Store>>,
}

/// Whether a run's `file` event is its last word on the file. One put off (`deferred`: English, heard after the rest)
/// comes again; a run stopped before that hasn't finished it, so it must be taken again.
fn ended(ev: &Dict) -> bool {
    get(ev, "kind").str_value() != Some("deferred")
}

/// Whether a run downloads this (resolved) `model` itself when it isn't here yet, as `preflight::speech_model` does.
fn fetched_by_the_run(model: &str) -> bool {
    model.starts_with("hf:") || fusion_config::speech_model::own(model).is_some()
}

/// Whether the run going still has a file a person asked for.
fn asked_for(st: &State) -> bool {
    st.in_run.iter().any(|p| {
        st.by_hand.contains(p)
            && !st
                .finished
                .iter()
                .any(|f| f == p || st.uri_of.get(f) == Some(p))
    })
}

impl Watcher {
    pub fn new(
        ctx: Ctx,
        dirs: &[String],
        log: Log,
        on_event: Option<OnEvent>,
        use_db: bool,
    ) -> Arc<Watcher> {
        let fixed_dirs = dirs
            .iter()
            .map(|dd| {
                if ST::looks_remote(dd, &ctx.env) {
                    dd.clone()
                } else {
                    let e = fusion_config::path::expanduser(dd, &ctx.env);
                    fusion_config::path::resolve(&e).unwrap_or(e)
                }
            })
            .collect();
        let use_db = use_db && ctx.cfg.get("db").truthy();
        Arc::new(Watcher {
            ctx,
            fixed_dirs,
            log,
            on_event: on_event.unwrap_or_else(|| Arc::new(|_| {})),
            use_db,
            st: Mutex::new(State::default()),
            wake: Arc::default(),
            run_task: Mutex::new(None),
            on_send: Mutex::new(None),
            command: Mutex::new(Arc::new(
                |w: &Watcher, list: &str, known: bool, prep: &[String]| {
                    w.default_command(list, known, prep)
                },
            )),
            catalogue_rest: AtomicBool::new(false),
        })
    }

    /// Files no run would transcribe are catalogued as they're found (the app's watcher; ADR-060).
    pub fn set_catalogue_rest(&self, on: bool) {
        self.catalogue_rest.store(on, Ordering::SeqCst);
    }

    /// The settings' own list of recording types (lower case, without the dot).
    fn recordings(&self) -> Vec<String> {
        fusion_reads::py::iter_or_empty(Some(self.ctx.cfg.get("extensions")))
            .unwrap_or_default()
            .iter()
            .map(|e| {
                pycompat::lower(&e.to_str())
                    .trim_start_matches('.')
                    .to_string()
            })
            .collect()
    }

    /// Whether a speech model is set up for a run: a file, an `hf:` model or one Fusion names itself (`large-v3`,
    /// `turbo`, `light`; the run fetches either), or one under Fusion's home (a tuned model moved to the store comes
    /// back as the run starts).
    pub fn can_transcribe(&self) -> bool {
        let model = self.text("model");
        if model.trim().is_empty() {
            return false;
        }
        if fetched_by_the_run(&model) {
            return true;
        }
        let p = PathBuf::from(fusion_config::path::expanduser(&model, &self.ctx.env));
        p.is_file() || p.starts_with(self.ctx.home())
    }

    /// The kind a found file is catalogued as instead of going to a run, or None when a run takes it.
    fn catalogued_instead(&self, rules: &SourceRules, key: &str) -> Option<&'static str> {
        if !self.use_db || !self.catalogue_rest.load(Ordering::SeqCst) {
            return None;
        }
        let ext = SRC::ext_of(key);
        let kind = SRC::kind_of_ext(&ext);
        let recording = SRC::is_recording(kind) || self.recordings().contains(&ext);
        if recording && rules.transcribes() && self.can_transcribe() {
            return None;
        }
        Some(if recording && !SRC::is_recording(kind) {
            "audio"
        } else {
            kind
        })
    }

    /// A file catalogued as a resource of its own (origin found, its folder as `watch_path`): `resource.added`
    /// when it's new or changed, so the flows that take its kind see it.
    fn catalogue_file(
        &self,
        p: &Path,
        key: &str,
        folder: &str,
        kind: &str,
        sig: (i64, i64),
    ) -> Result<()> {
        use fusion_resources::model::{self, Kind, NewResource, Origin};
        // a chat exported as JSON is a document, though its name doesn't say; a program's own files are left alone
        let kind = match kind {
            "other" if SRC::ext_of(key) == "json" => {
                if model::kind_of_path(p) != Kind::Document {
                    self.st().handled.insert(key.to_string(), sig);
                    return Ok(());
                }
                "document"
            }
            k => k,
        };
        let store = self.open()?;
        let went = (|| -> Result<Option<(i64, &'static str, bool)>> {
            let before = if fusion_resources::schema::here(&store)?.present() {
                db::one(
                    &store,
                    "SELECT size, mtime_ns FROM resources WHERE path = ?",
                    &[s(key)],
                )?
                .map(|r| (py_int(at(&r, "size")), py_int(at(&r, "mtime_ns"))))
            } else {
                None
            };
            let name = p.file_name().map(|n| n.to_string_lossy().into_owned());
            // a mailbox is many emails, not one (Apple Mail's export is a file called just "mbox")
            let mailbox = name.as_deref().is_some_and(|n| {
                n.eq_ignore_ascii_case("mbox") || model::kind_of_file(n, None) == Kind::Mailbox
            });
            let kind = if mailbox {
                Kind::Mailbox
            } else {
                Kind::parse(kind).unwrap_or(Kind::Other)
            };
            let mut r = NewResource::new(kind, Origin::Found);
            r.path = Some(key.to_string());
            r.name = name;
            let ext = SRC::ext_of(key);
            r.ext = (!ext.is_empty()).then_some(ext);
            r.mime = fusion_reads::mime::guess_type(key);
            r.size = Some(sig.0);
            r.mtime_ns = Some(sig.1);
            r.watch_path = Some(folder.to_string());
            let (id, _) = model::add(&store, &r)?;
            Ok((before != Some(sig)).then_some((id, r.kind.as_str(), before.is_some())))
        })();
        let _ = store.close();
        if let Some((id, kind, changed)) = went? {
            fusion_reads::logs::debug(&format!("watch: catalogued {key} as {kind} (x{id})"));
            (self.on_event)(d(vec![
                ("type", s("resource.added")),
                ("resource_id", int(id)),
                ("path", s(key)),
                ("kind", s(kind)),
                // (known already, with other contents now: the flows take it again)
                ("changed", Py::Bool(changed)),
            ]));
        }
        self.st().handled.insert(key.to_string(), sig);
        Ok(())
    }

    fn st(&self) -> MutexGuard<'_, State> {
        self.st.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn text(&self, name: &str) -> String {
        fusion_reads::py::str_or_empty(self.ctx.cfg.get(name))
    }

    fn db(&self) -> String {
        self.text("db")
    }

    fn open(&self) -> Result<Arc<Store>> {
        Ok(Arc::new(Store::new(&self.db())?.open()?))
    }

    fn storage<T>(&self, f: impl FnOnce(&ST::Ctx) -> T) -> T {
        let home = self.ctx.home();
        f(&ST::Ctx {
            cfg: &self.ctx.cfg,
            env: &self.ctx.env,
            home: &home,
        })
    }

    /// This node's id ('' when it can't be had).
    pub fn me(&self) -> String {
        if let Some(me) = self.st().me.clone() {
            return me;
        }
        let me = N::identity(&self.ctx).map(|i| i.id).unwrap_or_default();
        self.st().me = Some(me.clone());
        me
    }

    pub fn error(&self, msg: &str) {
        fusion_reads::logs::warning(&format!("watch: {msg}"));
        {
            let mut st = self.st();
            st.errors
                .push(format!("{} {msg}", clock::strftime("%H:%M:%S")));
            let n = st.errors.len();
            if n > 20 {
                st.errors.drain(..n - 20);
            }
        }
        (self.on_event)(d(vec![("type", s("watch.error")), ("message", s(msg))]));
    }

    // ------------------------------------------------------------------------- folders

    /// Watched folders: the ones given, else config watch_dirs + the catalogue's, and the inbox's.
    pub fn folders(&self) -> Result<Vec<Dict>> {
        if !self.fixed_dirs.is_empty() {
            return Ok(self
                .fixed_dirs
                .iter()
                .map(|p| {
                    d(vec![
                        ("id", Py::None),
                        ("path", s(p)),
                        ("enabled", int(1)),
                        ("options", Py::Dict(Dict::new())),
                    ])
                })
                .collect());
        }
        let mut out: IndexMap<String, Dict> = IndexMap::new();
        for dd in fusion_reads::py::iter_or_empty(Some(self.ctx.cfg.get("watch_dirs")))? {
            let e = fusion_config::path::expanduser(&dd.to_str(), &self.ctx.env);
            let p = fusion_config::path::resolve(&e)?;
            out.insert(
                p.clone(),
                d(vec![
                    ("id", Py::None),
                    ("path", s(&p)),
                    ("enabled", int(1)),
                    ("options", Py::Dict(Dict::new())),
                    ("source", s("config")),
                ]),
            );
        }
        if self.use_db {
            let store = self.open()?;
            let rows = fusion_reads::catalog::watches(&store);
            let _ = store.close();
            for mut w in rows? {
                w.insert(s("source"), s("catalogue"));
                out.insert(path_of(&w), w);
            }
        }
        for f in fusion_nodes::sends::inbox_folders(&self.ctx.cfg, &self.ctx.env) {
            out.entry(path_of(&f)).or_insert(f);
        }
        Ok(out.into_values().collect())
    }

    pub fn known_only(&self, folder: &Dict) -> bool {
        match opts(folder).get_str("only_known_voices") {
            Some(Py::None) | None => {
                self.ctx.cfg.get("watch_only_known_voices").truthy()
                    || self.ctx.cfg.get("only_known_voices").truthy()
            }
            Some(v) => v.truthy(),
        }
    }

    /// Never looked in: watch_skip, and pytts' own folders (its settings, the remote mirror, logs).
    pub fn skip_patterns(&self) -> Vec<String> {
        let mut out: Vec<String> =
            fusion_reads::py::iter_or_empty(Some(self.ctx.cfg.get("watch_skip")))
                .unwrap_or_default()
                .iter()
                .map(|p| fusion_config::path::expanduser(&p.to_str(), &self.ctx.env))
                .collect();
        let home = self.ctx.home().to_string_lossy().to_string();
        let cache = match self.text("remote_cache_dir") {
            c if c.is_empty() => format!("{home}/remote_cache"),
            c => c,
        };
        for own in [home, cache] {
            let e = fusion_config::path::expanduser(&own, &self.ctx.env);
            if let Ok(r) = fusion_config::path::resolve(&e) {
                out.push(r);
            }
        }
        out
    }

    pub fn assigned_elsewhere(&self, folder: &Dict) -> bool {
        let nodes = get(&opts(folder), "nodes").clone();
        if !nodes.truthy() {
            return false;
        }
        let me = self.me();
        !me.is_empty() && !in_py(&nodes, &me)
    }

    pub fn sends_to(&self, folder: &Dict) -> String {
        let to = match get(&opts(folder), "send_to") {
            v if v.truthy() => v.to_str(),
            _ => String::new(),
        };
        if !to.is_empty() && to != self.me() {
            to
        } else {
            String::new()
        }
    }

    // ------------------------------------------------------------------------- scanning

    /// One pass: the files that just became ready (stable, not handed to a run before).
    pub fn scan(self: &Arc<Self>) -> Result<Vec<String>> {
        self.st().scanning = now();
        let mut claims = Claims::default();
        let out = self.scan_now(&mut claims);
        self.st().scanning = 0.0;
        if let Some(store) = claims.store.take() {
            let _ = store.close();
        }
        out
    }

    /// The settings a look at a folder goes by: the global rules (or not: global_ignore false) and
    /// its own.
    fn discovery(&self, f: &Dict, never: &[String]) -> Result<Discovery<'static>> {
        let o = opts(f);
        let mut ignore: Vec<String> = Vec::new();
        if o.get_str("global_ignore").is_none_or(Py::truthy) {
            ignore.extend(
                fusion_reads::py::iter_or_empty(Some(self.ctx.cfg.get("ignore")))?
                    .iter()
                    .map(Py::to_str),
            );
            let presets =
                fusion_reads::py::iter_or_empty(Some(self.ctx.cfg.get("watch_ignore_presets")))?;
            ignore.extend(fusion_reads::watchfilter::preset_patterns(&presets));
        }
        ignore.extend(fusion_reads::watchfilter::clean_patterns(get(&o, "ignore")));
        ignore.extend(never.iter().cloned());
        let mut cfg = self.ctx.cfg.clone();
        let size = |k: &str| -> Py {
            let v = get(&o, k);
            if v.truthy() {
                s(v.to_str())
            } else {
                s(self.text(k))
            }
        };
        cfg.set("min_size", size("min_size"));
        cfg.set("max_size", size("max_size"));
        Ok(Discovery {
            inputs: vec![path_of(f)],
            ignore,
            // (the folder's kinds add their types, ADR-060; none named: the settings' list as before)
            extensions: SRC::SourceRules::from_options(&o).extensions(
                &fusion_reads::py::iter_or_empty(Some(self.ctx.cfg.get("extensions")))?
                    .iter()
                    .map(Py::to_str)
                    .collect::<Vec<_>>(),
            ),
            include_hidden: self.ctx.cfg.get("include_hidden").truthy(),
            filters: Filters::new(&cfg, None)?,
            output_suffixes: &fusion_reads::outputs::OUTPUT_SUFFIXES,
            own_dirs: &fusion_reads::outputs::OWN_DIRS,
        })
    }

    fn scan_now(self: &Arc<Self>, claims: &mut Claims) -> Result<Vec<String>> {
        let now = now();
        self.st().peers = None;
        let mut waiting: Vec<String> = Vec::new();
        let settle = py_float(self.ctx.cfg.get("watch_settle"), 120.0);
        let mut ready: Vec<String> = Vec::new();
        let mut found_any: HashSet<String> = HashSet::new();
        let every: Vec<Dict> = self
            .folders()?
            .into_iter()
            .filter(|f| f.get_str("enabled").is_none_or(Py::truthy))
            .collect();
        let folders: Vec<Dict> = every
            .iter()
            .filter(|f| !self.assigned_elsewhere(f))
            .cloned()
            .collect();
        let known = if self.use_db {
            self.catalogued(&folders.iter().map(path_of).collect::<Vec<_>>())?
        } else {
            HashSet::new()
        };
        let failed_sig = if self.use_db {
            self.failed_here(&folders.iter().map(path_of).collect::<Vec<_>>())?
        } else {
            HashMap::new()
        };
        self.st().failed_sig = failed_sig;
        let mut per_folder: IndexMap<String, i64> = every
            .iter()
            .filter(|f| self.assigned_elsewhere(f))
            .map(|f| (path_of(f), -2))
            .collect();
        let local: Vec<String> = every
            .iter()
            .map(path_of)
            .filter(|p| !p.contains(':') || Path::new(p).is_dir())
            .collect();
        let skip = self.skip_patterns();
        let home = fusion_config::path::resolve(&self.ctx.home().to_string_lossy()).ok();
        let mut settling: Vec<Dict> = Vec::new();
        let mut to_send: Vec<ToSend> = Vec::new();
        let mut elsewhere: IndexMap<String, Dict> = IndexMap::new();
        let mut remote_names: Option<Vec<String>> = None;
        let mut left_kinds: IndexMap<String, IndexMap<String, i64>> = IndexMap::new();
        let mut order = folders.clone();
        // deepest first: a folder inside another is looked at once, with its own settings
        order.sort_by_key(|f| std::cmp::Reverse(depth(&path_of(f))));
        for f in &order {
            let path = path_of(f);
            if is_remote_like(&path) {
                if remote_names.is_none() {
                    remote_names = Some(match self.storage(ST::remotes) {
                        Ok(rows) => rows
                            .iter()
                            .map(|r| fusion_reads::py::get_or_none(r, "name").to_str())
                            .collect(),
                        Err(e) => {
                            self.error(&format!("rclone: {}", e.message));
                            Vec::new()
                        }
                    });
                }
                if ST::is_remote(&path, remote_names.as_deref()) {
                    let pending = ready.len();
                    let got = self.scan_remote(
                        f,
                        now,
                        &known,
                        &mut found_any,
                        claims,
                        &mut elsewhere,
                        &mut waiting,
                        pending,
                    )?;
                    per_folder.insert(path.clone(), got.0);
                    ready.extend(got.1);
                    continue;
                }
                if ST::looks_remote(&path, &self.ctx.env) {
                    // (a remote another node has, not set up here)
                    per_folder.insert(path.clone(), -3);
                    continue;
                }
            }
            if !Path::new(&path).is_dir() {
                per_folder.insert(path.clone(), -1);
                continue;
            }
            let inner: Vec<String> = local
                .iter()
                .filter(|dd| **dd != path && inside(dd, &path))
                .cloned()
                .collect();
            // a folder watched inside Fusion's own (files added by hand are kept there) is looked in all the same
            let own = |p: &String| Some(p) == home.as_ref() && path != *p && inside(&path, p);
            let never: Vec<String> = (skip.iter().filter(|p| !own(p)).cloned())
                .chain(inner)
                .collect();
            let mut disc = self.discovery(f, &never)?;
            let rules = SRC::rules_of(f);
            let listed = disc.extensions.clone();
            if rules.kinds.is_empty() {
                // looked for as well, so the page can say what's there and isn't taken in
                for k in SRC::OTHER_KINDS {
                    disc.extensions
                        .extend(SRC::exts_of(k).iter().map(|e| (*e).to_string()));
                }
            }
            let mut counts = Vec::new();
            let mut files = fusion_reads::select::discover(&disc, &mut counts)?;
            let only = fusion_reads::watchfilter::clean_patterns(get(&opts(f), "only"));
            if !only.is_empty() {
                // "take only": the rest of the folder is left alone
                let take = Ignore::new(&only).map_err(|e| PyError::new("re.error", e))?;
                let root = PathBuf::from(&path);
                files.retain(|p| take.matches(&rel_to(p, &root), false, ""));
            }
            if rules.kinds.is_empty() {
                let mut left: IndexMap<String, i64> = IndexMap::new();
                files.retain(|p| {
                    let ext = SRC::ext_of(&p.to_string_lossy());
                    if listed.contains(&ext) {
                        return true;
                    }
                    *left.entry(SRC::kind_of_ext(&ext).to_string()).or_default() += 1;
                    false
                });
                if !left.is_empty() {
                    left_kinds.insert(path.clone(), left);
                }
            } else {
                // "take only these kinds" (ADR-060)
                let recs = self.recordings();
                files.retain(|p| rules.takes_ext(&SRC::ext_of(&p.to_string_lossy()), &recs));
            }
            per_folder.insert(path.clone(), files.len() as i64);
            let gated = self.known_only(f);
            let send = self.sends_to(f);
            let inbox = get(f, "source").to_str() == "inbox";
            for p in files {
                let key = p.to_string_lossy().to_string();
                if !found_any.insert(key.clone()) {
                    continue;
                }
                let look = self.look_at(
                    &p,
                    &key,
                    f,
                    now,
                    settle,
                    &known,
                    gated,
                    &send,
                    inbox,
                    claims,
                    &mut settling,
                    &mut to_send,
                    &mut elsewhere,
                );
                let look = match look {
                    Ok(true) => match self.catalogued_instead(&rules, &key) {
                        // not for a run: catalogued as it is, so its kind's flows see it (ADR-060)
                        Some(kind) => std::fs::metadata(&p)
                            .map_err(|e| strerror(&e))
                            .map(|m| (m.len() as i64, fusion_reads::select::mtime_ns(&m)))
                            .and_then(|sig| {
                                self.catalogue_file(&p, &key, &path, kind, sig)
                                    .map_err(|e| format!("{}: {}", e.kind, e.message))
                            })
                            .map(|()| false),
                        None => Ok(true),
                    },
                    other => other,
                };
                match look {
                    Ok(true) => ready.push(key),
                    Ok(false) => {}
                    Err(e) => {
                        // one odd file (a name too long, gone meanwhile) doesn't stop the look
                        let name = p
                            .file_name()
                            .map(|n| n.to_string_lossy().to_string())
                            .unwrap_or_default();
                        let msg = format!("{name}: {e}");
                        let said = self.st().bad.get(&key) == Some(&msg);
                        if !said {
                            self.st().bad.insert(key.clone(), msg.clone());
                            self.error(&msg);
                        }
                    }
                }
            }
        }
        if !to_send.is_empty() {
            self.queue_sends(&to_send)?;
        }
        if self.use_db {
            // files only indexed that would be transcribed now: again
            let dirs: Vec<(String, bool)> = folders
                .iter()
                .filter(|f| self.sends_to(f).is_empty())
                .map(|f| (path_of(f), self.known_only(f)))
                .collect();
            let (again, stamp) = self.newly_known(&dirs)?;
            {
                let mut st = self.st();
                if st.voices_stamp != stamp {
                    // who speaks, or the voice rules, changed: what a run skipped may be wanted now
                    st.idle.clear();
                    st.voices_stamp = stamp;
                }
            }
            for key in again {
                let mut st = self.st();
                let idle = st
                    .idle
                    .get(&key)
                    .is_some_and(|sig| st.seen.get(&key).is_some_and(|x| (x.0, x.1) == *sig));
                if found_any.contains(&key)
                    && !idle
                    && !st.queue.contains(&key)
                    && !ready.contains(&key)
                    && st.handled.contains_key(&key)
                    && !st.in_run.contains(&key)
                {
                    st.handled.remove(&key);
                    if let Some(info) = remote_info(&st, &key) {
                        st.remote_files.insert(key.clone(), info);
                    }
                    ready.push(key);
                }
            }
        }
        {
            let mut st = self.st();
            st.waiting = waiting.clone();
            st.left_kinds = left_kinds;
            st.list_now = false;
        }
        self.finish_scan(
            &found_any,
            &settling,
            elsewhere.clone(),
            per_folder.clone(),
            now,
            &folders,
        );
        if self.use_db {
            self.record(&folders, &per_folder)?;
        }
        self.publish_load(ready.len());
        let settling_n = self.st().settling;
        let folders_py: Dict =
            per_folder
                .iter()
                .map(|(k, v)| (s(k), int(*v)))
                .fold(Dict::new(), |mut acc, (k, v)| {
                    acc.insert(k, v);
                    acc
                });
        (self.on_event)(d(vec![
            ("type", s("watch.scan")),
            ("ready", int(ready.len() as i64)),
            ("settling", int(settling_n as i64)),
            ("folders", Py::Dict(folders_py)),
            ("elsewhere", int(elsewhere.len() as i64)),
            ("sent", int(to_send.len() as i64)),
            ("waiting", int(waiting.len() as i64)),
            ("at", Py::Float(now)),
        ]));
        let (queued, running) = {
            let st = self.st();
            (st.queue.len(), !st.in_run.is_empty())
        };
        fusion_reads::logs::debug(&format!(
            "watch: looked at {} folders: {} ready, {} settling, {} with another node, {} to send, {} queued, {}",
            folders.len(),
            ready.len(),
            settling.len(),
            elsewhere.len(),
            to_send.len(),
            queued,
            if running {
                "a run going"
            } else {
                "no run going"
            }
        ));
        Ok(ready)
    }

    /// One file of a look: true when it's ready for a run.
    #[expect(
        clippy::too_many_arguments,
        reason = "the look's state, as the original passes it"
    )]
    fn look_at(
        &self,
        p: &Path,
        key: &str,
        f: &Dict,
        now: f64,
        settle: f64,
        known: &HashSet<String>,
        gated: bool,
        send: &str,
        inbox: bool,
        claims: &mut Claims,
        settling: &mut Vec<Dict>,
        to_send: &mut Vec<ToSend>,
        elsewhere: &mut IndexMap<String, Dict>,
    ) -> std::result::Result<bool, String> {
        {
            let mut st = self.st();
            st.gated.insert(key.to_string(), gated);
            st.prep_of.insert(key.to_string(), prep_for(f));
        }
        let meta = match std::fs::metadata(p) {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(strerror(&e)),
        };
        let mtime = fusion_reads::select::mtime(&meta);
        let sig = (meta.len() as i64, fusion_reads::select::mtime_ns(&meta));
        let prev = {
            let mut st = self.st();
            let prev = st.seen.get(key).copied();
            let prev = match prev {
                Some(pv) if (pv.0, pv.1) == sig => pv,
                // new or changed: settled already if it was last written long enough ago
                Some(_) => (sig.0, sig.1, now),
                None => (sig.0, sig.1, now.min(mtime)),
            };
            st.seen.insert(key.to_string(), prev);
            if st.handled.get(key) == Some(&sig)
                || st.queue.iter().any(|q| q == key)
                || st.in_run.contains(key)
            {
                return Ok(false);
            }
            prev
        };
        if let Some(left) = still_settling(prev.2, now, mtime, settle) {
            settling.push(d(vec![
                ("file", s(key)),
                ("size", int(meta.len() as i64)),
                ("left", int(left.round_ties_even() as i64)),
            ]));
            return Ok(false);
        }
        if !send.is_empty() {
            // transcribed on another node: copied there (and kept here)
            if self.done(p) || known.contains(key) {
                self.st().handled.insert(key.to_string(), sig);
            } else {
                to_send.push((key.to_string(), f.clone(), sig));
            }
            return Ok(false);
        }
        if self.done(p) {
            let resolved = fusion_config::path::resolve(key).unwrap_or_default();
            if !self.use_db || known.contains(key) || known.contains(&resolved) {
                self.st().handled.insert(key.to_string(), sig); // transcribed before: nothing to run
                return Ok(false);
            }
        }
        {
            let mut st = self.st();
            if !st.failed_sig.is_empty() {
                let resolved = fusion_config::path::resolve(key).unwrap_or_default();
                if st.failed_sig.get(key) == Some(&sig)
                    || st.failed_sig.get(&resolved) == Some(&sig)
                {
                    // failed before, and unchanged since: tried again only when you ask (Retry)
                    st.handled.insert(key.to_string(), sig);
                    return Ok(false);
                }
            }
        }
        if self.use_db && !inbox {
            let mut why = Dict::new();
            if !self.claimed_here(p, prev.2, claims, &mut why) {
                elsewhere.insert(key.to_string(), why);
                return Ok(false); // another node transcribes it (or is given first go)
            }
        }
        Ok(true)
    }

    fn finish_scan(
        &self,
        found_any: &HashSet<String>,
        settling: &[Dict],
        elsewhere: IndexMap<String, Dict>,
        per_folder: IndexMap<String, i64>,
        now: f64,
        folders: &[Dict],
    ) {
        let mut st = self.st();
        let gone: Vec<String> = st
            .seen
            .keys()
            .filter(|k| !found_any.contains(*k))
            .cloned()
            .collect();
        for g in gone {
            st.seen.remove(&g);
            if !st.queue.contains(&g) && !st.in_run.contains(&g) && !st.front.contains(&g) {
                st.gated.remove(&g);
                st.prep_of.remove(&g);
            }
        }
        let keep: HashSet<String> = st
            .queue
            .iter()
            .chain(st.in_run.iter())
            .chain(st.front.iter())
            .chain(found_any.iter())
            .cloned()
            .collect();
        st.remote_files.retain(|k, _| keep.contains(k));
        st.fetch_failures.retain(|k, _| keep.contains(k)); // (no longer there: nothing to try again)
        let live: HashSet<String> = folders.iter().map(path_of).collect();
        st.remote_state.retain(|k, _| live.contains(k));
        st.settling = settling.len();
        let mut files = settling.to_vec();
        files.sort_by_key(|x| py_int(get(x, "left")));
        files.truncate(20);
        st.settling_files = files;
        st.elsewhere = elsewhere;
        st.per_folder = per_folder;
        st.last_scan = now;
    }

    /// With other nodes about: a claim, so a file both can see is transcribed once.
    fn claimed_here(&self, p: &Path, first_seen: f64, claims: &mut Claims, why: &mut Dict) -> bool {
        if !self.ctx.cfg.get("node_enabled").truthy() {
            return true;
        }
        let tried = (|| -> Result<bool> {
            if claims.store.is_none() {
                claims.store = Some(self.open()?); // one connection for the whole look
            }
            let store = claims
                .store
                .clone()
                .ok_or_else(|| PyError::new("RuntimeError", "no catalogue"))?;
            N::may_transcribe(&store, &self.ctx, p, first_seen, Some(why))
        })();
        match tried {
            Ok(b) => b,
            Err(e) => {
                // nodes trouble never stops a watch
                self.error(&format!("claim: {}", described(&e)));
                true
            }
        }
    }

    /// Recordings of folders sent to another node: queued for the sender (in the API).
    fn queue_sends(&self, items: &[ToSend]) -> Result<()> {
        let store = self.open()?;
        let list: Vec<fusion_nodes::sends::Item> = items
            .iter()
            .map(|(key, f, sig)| fusion_nodes::sends::Item {
                path: key.clone(),
                peer: self.sends_to(f),
                uid: match get(f, "uid") {
                    u if u.truthy() => u.clone(),
                    _ => get(f, "path").clone(),
                },
                folder: get(f, "path").clone(),
                size: sig.0,
                mtime_ns: sig.1,
            })
            .collect();
        let n = fusion_nodes::sends::enqueue(&store, &list, false);
        let _ = store.close();
        let n = n?;
        {
            let mut st = self.st();
            for (key, _, sig) in items {
                st.handled.insert(key.clone(), *sig);
            }
        }
        if n > 0 {
            (self.log)(&format!(
                "watch: {n} recording{} queued to be sent to another node",
                plural(n as usize)
            ));
            let hook = self
                .on_send
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone();
            if let Some(h) = hook {
                h();
            }
        }
        Ok(())
    }

    // ------------------------------------------------------------------------- remote folders

    fn poll_seconds(&self, f: &Dict) -> f64 {
        let o = opts(f);
        let minutes = match get(&o, "poll_minutes") {
            v if v.truthy() => py_float(v, 5.0),
            _ => match self.ctx.cfg.get("remote_poll_minutes") {
                v if v.truthy() => py_float(v, 5.0),
                _ => 5.0,
            },
        };
        (minutes * 60.0).max(60.0)
    }

    /// A remote folder's listing: the one from its last poll; a new one when it's due is made in the
    /// background, except the first (which a long-running watch also makes in the background).
    fn list_remote(self: &Arc<Self>, f: &Dict, now: f64) -> Listing {
        let path = path_of(f);
        let poll = self.poll_seconds(f);
        let (due, first, inline) = {
            let mut st = self.st();
            let list_now = st.list_now;
            let inline = st.inline_lists;
            let first_in_background = st.first_in_background;
            let l = st.remote_state.entry(path.clone()).or_default();
            l.poll = poll;
            let due = list_now || l.listed == 0.0 || now - l.listed >= l.poll;
            (
                due && !l.task,
                l.listed == 0.0 && !first_in_background,
                inline,
            )
        };
        if due {
            if first || inline {
                self.list_one(f);
            } else {
                self.st().remote_state.entry(path.clone()).or_default().task = true;
                let (me, f) = (self.clone(), f.clone());
                std::thread::spawn(move || {
                    me.list_one(&f);
                    if !me.st().stopping {
                        me.wake.set(); // a look now goes by the new listing
                    }
                });
            }
        }
        self.st()
            .remote_state
            .get(&path)
            .cloned()
            .unwrap_or_default()
    }

    fn list_one(&self, f: &Dict) {
        let path = path_of(f);
        self.st()
            .remote_state
            .entry(path.clone())
            .or_default()
            .listing = Some(now());
        let got = fusion_reads::watchfilter::FolderFilter::of(&self.ctx.cfg, &opts(f), &[])
            .and_then(|flt| {
                let depth = max_depth(f);
                self.storage(|c| {
                    ST::list_folder(c, &path, Some(&flt), Some("watch-list"), Some(depth))
                })
            });
        match got {
            Err(e) => {
                // unreachable for now: what it listed last stays (no new claims from it)
                let msg = e.message.clone();
                let said =
                    self.st().remote_state.get(&path).map(|l| l.error.clone()) == Some(msg.clone());
                if !said {
                    self.error(&format!("{path}: {msg}"));
                }
                let mut st = self.st();
                let l = st.remote_state.entry(path).or_default();
                l.error = msg;
                l.listed = now();
                l.ok = false;
                l.listing = None;
                l.task = false;
            }
            Ok(got) => {
                let note =
                    fusion_reads::py::str_or_empty(fusion_reads::py::get_or_none(&got, "note"));
                let old_note = self
                    .st()
                    .remote_state
                    .get(&path)
                    .map(|l| l.note.clone())
                    .unwrap_or_default();
                if !note.is_empty() && old_note != note {
                    // (some of its folders couldn't be read: said once, the rest is watched)
                    self.error(&format!("{path}: {note}"));
                }
                let mut rows = IndexMap::new();
                for it in fusion_reads::py::iter_or_empty(Some(fusion_reads::py::get_or_none(
                    &got, "files",
                )))
                .unwrap_or_default()
                {
                    rows.insert(
                        fusion_reads::py::get_or_none(&it, "uri").to_str(),
                        (
                            py_int(fusion_reads::py::get_or_none(&it, "size")),
                            py_float(fusion_reads::py::get_or_none(&it, "modified"), 0.0),
                        ),
                    );
                }
                let mut st = self.st();
                let l = st.remote_state.entry(path).or_default();
                l.rows = rows;
                l.skipped = match fusion_reads::py::get_or_none(&got, "skipped") {
                    Py::Dict(x) => x.clone(),
                    _ => Dict::new(),
                };
                l.seen = py_int(fusion_reads::py::get_or_none(&got, "listed"));
                l.listed = now();
                l.error = String::new();
                l.note = note;
                l.ok = true;
                l.listing = None;
                l.task = false;
            }
        }
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "the look's state, as the original passes it"
    )]
    fn scan_remote(
        self: &Arc<Self>,
        f: &Dict,
        now: f64,
        known: &HashSet<String>,
        found_any: &mut HashSet<String>,
        claims: &mut Claims,
        elsewhere: &mut IndexMap<String, Dict>,
        waiting: &mut Vec<String>,
        pending: usize,
    ) -> Result<(i64, Vec<String>)> {
        let l = self.list_remote(f, now);
        let at_ = l.listed; // what's known of a remote file is as of its last listing
        let back = opts(f).get_str("upload_outputs").is_none_or(Py::truthy);
        let gated = self.known_only(f);
        let settle = py_float(self.ctx.cfg.get("watch_settle"), 120.0);
        let mut ready = Vec::new();
        let mut due: Vec<(f64, String, (i64, f64))> = Vec::new();
        let mut papers = Papers::new();
        {
            let mut st = self.st();
            let rules = SRC::rules_of(f);
            let recs = self.recordings();
            for (key, (size, modified)) in &l.rows {
                let sig = (*size, (modified * 1e9) as i64);
                found_any.insert(key.clone());
                let ext = SRC::ext_of(key);
                if !rules.is_default()
                    && (!rules.transcribes()
                        || !rules.takes_ext(&ext, &recs)
                        || !(recs.contains(&ext) || SRC::is_recording(SRC::kind_of_ext(&ext))))
                {
                    // a remote folder's files are fetched for a run only: kinds that aren't recordings, and
                    // recordings with transcription off, stay where they are for now (ADR-060); papers are
                    // copied here when the folder asks for them (ADR-176)
                    if matches!(SRC::kind_of_ext(&ext), "document" | "webpage" | "email")
                        && rules.takes_ext(&ext, &recs)
                    {
                        let since = match st.seen.get(key) {
                            Some(pv) if (pv.0, pv.1) == sig => pv.2,
                            Some(_) => at_,
                            None => at_.min(*modified),
                        };
                        st.seen.insert(key.clone(), (sig.0, sig.1, since));
                        if still_settling(since, at_, *modified, settle).is_some() {
                            continue;
                        }
                        papers.push((key.clone(), *size, *modified));
                    }
                    continue;
                }
                let prev = match st.seen.get(key).copied() {
                    Some(pv) if (pv.0, pv.1) == sig => pv,
                    Some(_) => (sig.0, sig.1, at_),
                    None => (sig.0, sig.1, at_.min(*modified)),
                };
                st.seen.insert(key.clone(), prev);
                if st.handled.get(key) == Some(&sig) || known.contains(key) {
                    st.handled.insert(key.clone(), sig);
                    continue;
                }
                if st.queue.contains(key) || st.in_run.contains(key) || st.front.contains(key) {
                    continue;
                }
                if still_settling(prev.2, at_, *modified, settle).is_some() {
                    continue; // changed lately: another listing tells whether it's still changing
                }
                if let Some(fail) = st.fetch_failures.get(key)
                    && fail.sig == sig
                    && now < fail.next
                {
                    continue;
                }
                due.push((prev.2, key.clone(), (*size, *modified)));
            }
        }
        if l.ok
            && !papers.is_empty()
            && let Some(take) = TAKE_PAPERS.get()
        {
            take(papers);
        }
        if due.is_empty() || !l.ok {
            return Ok((l.rows.len() as i64, ready));
        }
        let peers = self.with_peers(claims);
        let mut room = if peers {
            self.room(pending)
        } else {
            due.len() as i64
        };
        due.sort_by(|a, b| {
            a.0.total_cmp(&b.0)
                .then_with(|| a.1.cmp(&b.1))
                .then_with(|| a.2.0.cmp(&b.2.0))
        });
        for (since, key, (size, modified)) in due {
            if room <= 0 {
                // busy: left for a node with room (unless another node has it already)
                let held = if peers {
                    self.held_remote(&key, size, modified, claims)
                } else {
                    None
                };
                match held {
                    Some(h) if !h.is_empty() => {
                        elsewhere.insert(key, h);
                    }
                    _ => waiting.push(key),
                }
                continue;
            }
            if peers {
                let mut why = Dict::new();
                if !self.claim_remote(&key, size, modified, since, claims, &mut why) {
                    elsewhere.insert(key, why);
                    continue;
                }
            }
            let mut st = self.st();
            st.remote_files.insert(
                key.clone(),
                RemoteFile {
                    size: Some(size),
                    modified,
                    back,
                },
            );
            st.gated.insert(key.clone(), gated);
            st.prep_of.insert(key.clone(), prep_for(f));
            ready.push(key);
            room -= 1;
        }
        Ok((l.rows.len() as i64, ready))
    }

    /// Other nodes to share remote recordings with (asked once a look).
    fn with_peers(&self, claims: &mut Claims) -> bool {
        if let Some(p) = self.st().peers {
            return p;
        }
        self.st().peers = Some(false);
        if self.use_db && self.ctx.cfg.get("node_enabled").truthy() {
            let tried = (|| -> Result<bool> {
                if claims.store.is_none() {
                    claims.store = Some(self.open()?);
                }
                let store = claims
                    .store
                    .clone()
                    .ok_or_else(|| PyError::new("RuntimeError", "no catalogue"))?;
                N::has_peers(&store)
            })();
            match tried {
                Ok(b) => self.st().peers = Some(b),
                Err(e) => self.error(&format!("nodes: {}", described(&e))),
            }
        }
        self.st().peers.unwrap_or(false)
    }

    fn claim_remote(
        &self,
        uri: &str,
        size: i64,
        modified: f64,
        since: f64,
        claims: &mut Claims,
        why: &mut Dict,
    ) -> bool {
        let tried = (|| -> Result<bool> {
            if claims.store.is_none() {
                claims.store = Some(self.open()?);
            }
            let store = claims
                .store
                .clone()
                .ok_or_else(|| PyError::new("RuntimeError", "no catalogue"))?;
            N::may_take(
                &store,
                &self.ctx,
                &N::remote_fp(uri, size as f64, modified),
                since,
                Some(why),
                24.0,
            )
        })();
        match tried {
            Ok(b) => b,
            Err(e) => {
                self.error(&format!("claim: {}", described(&e)));
                true
            }
        }
    }

    fn held_remote(
        &self,
        uri: &str,
        size: i64,
        modified: f64,
        claims: &mut Claims,
    ) -> Option<Dict> {
        if claims.store.is_none() {
            claims.store = self.open().ok();
        }
        let store = claims.store.clone()?;
        N::held_elsewhere(&store, &self.ctx, &N::remote_fp(uri, size as f64, modified))
            .ok()
            .flatten()
    }

    /// How many more remote recordings this node takes now, with other nodes about.
    pub fn room(&self, pending: usize) -> i64 {
        let busy = {
            let st = self.st();
            st.paused || st.draining || st.stopping
        };
        if busy || self.run_going() {
            return 0;
        }
        let n = match py_int(self.ctx.cfg.get("watch_batch_files")) {
            0 => 20,
            n => n,
        };
        (n - self.st().queue.len() as i64 - pending as i64).max(0)
    }

    /// How busy this node is, in its hello to the others.
    pub fn publish_load(&self, pending: usize) {
        let free = self.room(pending) > 0;
        let queued = self.st().queue.len() + pending;
        let running = self.run_going();
        let mut load = N::LOAD.lock().unwrap_or_else(|e| e.into_inner());
        for (k, v) in [
            ("free", Py::Bool(free)),
            ("queued", int(queued as i64)),
            ("running", Py::Bool(running)),
            ("at", Py::Float(now())),
        ] {
            load.insert(s(k), v);
        }
    }

    fn key_of(&self, path: &str) -> String {
        self.st()
            .uri_of
            .get(path)
            .cloned()
            .unwrap_or_else(|| path.to_string())
    }

    /// Remote recordings of a run, fetched to the mirror now (within its size): (the run's files,
    /// the ones left for later).
    pub async fn fetch_remote(self: &Arc<Self>, part: &[String]) -> (Vec<String>, Vec<String>) {
        let mut out = Vec::new();
        let mut later = Vec::new();
        let cap = py_float(self.ctx.cfg.get("remote_cache_gb"), 20.0);
        let cap = if cap == 0.0 { 20.0 } else { cap } * 1024f64.powi(3);
        let mut used = 0f64;
        let mut fetched: Vec<String> = Vec::new();
        let mut full_said = false;
        let remote: Vec<String> = {
            let st = self.st();
            part.iter()
                .filter(|k| {
                    remote_info(&st, k).is_some()
                        || (ST::is_remote(k, None) && !Path::new(k).exists())
                })
                .cloned()
                .collect()
        };
        for key in part {
            if !remote.contains(key) {
                out.push(key.clone());
                continue;
            }
            let info = remote_info(&self.st(), key).unwrap_or(RemoteFile {
                size: None,
                modified: 0.0,
                back: true,
            });
            let size = info.size.unwrap_or(0) as f64;
            let stop = {
                let st = self.st();
                st.stopping || st.paused || st.draining
            };
            if stop || (!fetched.is_empty() && used + size > cap) {
                later.push(key.clone());
                continue;
            }
            let me = self.clone();
            let kept = fetched.clone();
            let room = tokio::task::spawn_blocking(move || {
                me.storage(|c| {
                    let _ = ST::evict(c, &kept, size as u64);
                    // the local storage limit (no limit set: nothing done)
                    let keep: Vec<std::path::PathBuf> =
                        kept.iter().map(std::path::PathBuf::from).collect();
                    let full = fusion_reads::budget::make_room(c, size as u64, &keep)
                        .err()
                        .map(|e| e.message);
                    (ST::mirror_free(c), ST::mirror_dir(c), full)
                })
            })
            .await;
            let Ok((free, dir, full)) = room else {
                later.push(key.clone());
                continue;
            };
            if let Some(full) = full {
                // left for later: it's fetched once there's room
                if !full_said {
                    self.error(&full);
                    full_said = true;
                }
                later.push(key.clone());
                continue;
            }
            if (free as f64) < size + 256.0 * 1024f64.powi(2) {
                let full = format!(
                    "no room on the mirror's disk ({}) for {:.1} GB: free some space there, or set Storage > \
                     Caches > Mirror folder to a bigger disk",
                    dir.to_string_lossy(),
                    size / 1024f64.powi(3)
                );
                self.fetch_failed(key, &info, &full, false);
                continue;
            }
            match self
                .fetch_one(key, &info, fetched.len(), remote.len())
                .await
            {
                Ok(local) => {
                    let mut st = self.st();
                    st.fetch_failures.shift_remove(key);
                    st.local_of.insert(key.clone(), local.clone());
                    st.uri_of.insert(local.clone(), key.clone());
                    if st.uri_of.len() > 5000 {
                        st.uri_of.shift_remove_index(0);
                    }
                    st.remote_of.insert(local.clone(), (key.clone(), info.back));
                    let gated = st.gated.get(key).copied().unwrap_or(false);
                    st.gated.insert(local.clone(), gated);
                    let prep = st.prep_of.get(key).cloned().unwrap_or_default();
                    st.prep_of.insert(local.clone(), prep);
                    drop(st);
                    fetched.push(local.clone());
                    used += size;
                    out.push(local);
                }
                Err(e) => {
                    self.storage(|c| ST::drop_partial(c, key));
                    let stop = {
                        let st = self.st();
                        st.stopping || st.paused || st.draining
                    };
                    if stop {
                        later.push(key.clone()); // stopped meanwhile: not a failure
                        continue;
                    }
                    self.fetch_failed(key, &info, &e.message, true);
                }
            }
        }
        (out, later)
    }

    /// One recording to the mirror, its progress told as it comes (watch.fetch).
    async fn fetch_one(
        self: &Arc<Self>,
        uri: &str,
        info: &RemoteFile,
        i: usize,
        n: usize,
    ) -> Result<String> {
        let size = info.size.map_or(Py::None, int);
        let fetching = d(vec![
            ("file", s(uri)),
            ("size", size.clone()),
            ("bytes", int(0)),
            ("index", int(i as i64 + 1)),
            ("count", int(n as i64)),
            ("started", Py::Float(now())),
        ]);
        self.st().fetching = Some(fetching.clone());
        self.runlog(&format!(
            "fetching {uri}{}",
            info.size
                .filter(|z| *z != 0)
                .map(|z| format!(" ({:.1} MB)", z as f64 / 1024f64.powi(2)))
                .unwrap_or_default()
        ));
        self.event_with("watch.fetch", &fetching);
        let me = self.clone();
        let (u, z) = (uri.to_string(), info.size.map(|z| z as u64));
        let mut task = tokio::task::spawn_blocking(move || {
            me.storage(|c| ST::fetch(c, &u, z, Some("watch-fetch")))
        });
        let (mut told, t0) = (now(), now());
        let local = loop {
            match tokio::time::timeout(Duration::from_secs(1), &mut task).await {
                Ok(done) => break done,
                Err(_) => {
                    let arrived = self.storage(|c| ST::arrived(c, uri));
                    if let Some(fx) = self.st().fetching.as_mut() {
                        fx.insert(s("bytes"), int(arrived as i64));
                    }
                    if now() - told >= 2.0 {
                        told = now();
                        let fx = self.st().fetching.clone().unwrap_or_default();
                        self.event_with("watch.fetch", &fx);
                    }
                }
            }
        };
        self.st().fetching = None;
        let local = local.map_err(|e| PyError::new("RuntimeError", e.to_string()))??;
        let took = now() - t0;
        fusion_reads::logs::info(&format!("watch: fetched {uri} ({} bytes)", size.to_str()));
        (self.on_event)(d(vec![
            ("type", s("watch.fetched")),
            ("file", s(uri)),
            ("local", s(local.to_string_lossy())),
            ("seconds", Py::Float(pycompat::round_float(took, 1))),
        ]));
        Ok(local.to_string_lossy().to_string())
    }

    fn event_with(&self, kind: &str, extra: &Dict) {
        let mut ev = d(vec![("type", s(kind))]);
        for (k, v) in extra.iter() {
            ev.insert(k.clone(), v.clone());
        }
        (self.on_event)(ev);
    }

    /// A download that failed: tried again after 5, 10, 20, 40 minutes; after 5 tries, left.
    /// count false: not the download's fault (no room): tried again in 10 minutes.
    fn fetch_failed(&self, uri: &str, info: &RemoteFile, error: &str, count: bool) {
        let (tries, before) = {
            let st = self.st();
            let f = st.fetch_failures.get(uri);
            (
                f.map_or(0, |f| f.tries) + i64::from(count),
                f.map(|f| f.error.clone()),
            )
        };
        let sig = (info.size.unwrap_or(0), (info.modified * 1e9) as i64);
        let stripped = pycompat::strip(error);
        let msg = if stripped.is_empty() {
            "RuntimeError".to_string()
        } else {
            pycompat::splitlines(stripped)
                .last()
                .map(|l| l.to_string())
                .unwrap_or_default()
        };
        let wait = if count {
            300 * 2i64.pow((tries - 1).max(0) as u32)
        } else {
            600
        };
        let at_ = now();
        {
            let mut st = self.st();
            st.fetch_failures.insert(
                uri.to_string(),
                Failure {
                    error: msg.clone(),
                    tries,
                    sig,
                    at: at_,
                    next: at_ + wait as f64,
                },
            );
            if st.fetch_failures.len() > 2000 {
                st.fetch_failures.shift_remove_index(0);
            }
        }
        if count && tries >= 5 {
            self.st().handled.insert(uri.to_string(), sig);
            self.error(&format!(
                "gave up fetching {uri} after {tries} tries: {msg} (Retry takes it again)"
            ));
        } else if count || before.as_deref() != Some(&msg) {
            self.error(&format!(
                "fetching {uri}: {msg}; tried again in {} minutes",
                wait / 60
            ));
        }
    }

    /// Mirrored recordings just transcribed: the catalogue knows where they live; outputs go back.
    fn after_remote(&self, files: &[String]) -> Result<()> {
        let mine: Vec<(String, String, bool)> = {
            let mut st = self.st();
            let mine: Vec<(String, String, bool)> = files
                .iter()
                .filter_map(|p| st.remote_of.remove(p).map(|(u, b)| (p.clone(), u, b)))
                .collect();
            for (_, uri, _) in &mine {
                st.local_of.remove(uri);
            }
            mine
        };
        if mine.is_empty() {
            return Ok(());
        }
        let store = if self.use_db {
            Some(self.open()?)
        } else {
            None
        };
        for (local, uri, back) in &mine {
            let mut outs: Vec<String> = Vec::new();
            if let Some(st) = &store {
                let source = self.storage(|c| fusion_reads::fsmeta::remote_stat(c, uri));
                let resolved =
                    fusion_config::path::resolve(local).unwrap_or_else(|_| local.clone());
                db::exec(
                    st,
                    "UPDATE media SET remote = ? WHERE path = ?",
                    &[s(uri), s(&resolved)],
                )?;
                let got = db::one(st, "SELECT id FROM media WHERE path = ?", &[s(&resolved)])?;
                if let Some(g) = got
                    && source.truthy()
                    && let Some(id) = db::i(at(&g, "id"))
                    && let Err(e) = fusion_reads::fsmeta::save_source(st, id, &source, false)
                {
                    fusion_reads::logs::debug(&format!("remote metadata of {uri}: {}", e.message));
                }
                let row = db::one(
                    st,
                    "SELECT r.outputs FROM media m JOIN results r ON r.media_id = m.id WHERE m.path = ?",
                    &[s(&resolved)],
                )?;
                db::commit(st)?; // before any upload: a write lock held over the network holds up everyone
                if let Some(r) = row
                    && at(&r, "outputs").truthy()
                {
                    match db::loads(at(&r, "outputs")) {
                        Some(Py::List(x)) => outs = x.iter().map(Py::to_str).collect(),
                        Some(Py::Dict(m)) => {
                            for (_, v) in m.iter() {
                                match v {
                                    Py::List(x) => outs.extend(x.iter().map(Py::to_str)),
                                    other => outs.push(other.to_str()),
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            if *back {
                let lp = PathBuf::from(local);
                if outs.is_empty() {
                    let stem = lp
                        .file_stem()
                        .map(|x| x.to_string_lossy().to_string())
                        .unwrap_or_default();
                    let mut found: Vec<String> =
                        std::fs::read_dir(lp.parent().unwrap_or(Path::new(".")))
                            .into_iter()
                            .flatten()
                            .flatten()
                            .map(|e| e.path())
                            .filter(|p| {
                                *p != lp
                                    && p.file_name().is_some_and(|n| {
                                        n.to_string_lossy().starts_with(&format!("{stem}."))
                                    })
                            })
                            .map(|p| p.to_string_lossy().to_string())
                            .collect();
                    found.sort();
                    outs = found;
                }
                if let Err(e) = self.storage(|c| ST::upload_outputs(c, &lp, uri, &outs)) {
                    self.error(&format!("copy back {uri}: {}", e.message));
                }
            }
        }
        if let Some(st) = &store {
            db::commit(st)?;
            let _ = st.close();
        }
        let locals: Vec<String> = mine.iter().map(|m| m.0.clone()).collect();
        self.storage(|c| ST::evict(c, &locals, 0));
        Ok(())
    }

    /// Transcribed (or set aside) by an earlier run: what a run itself would skip.
    pub fn done(&self, p: &Path) -> bool {
        if self.text("existing") != "skip" {
            return false;
        }
        let skipped = fusion_reads::outputs::output(p, "skipped");
        let transcript = fusion_reads::outputs::output(p, "transcript");
        let min = py_int(self.ctx.cfg.get("skip_min_bytes")).max(2) as u64;
        skipped.is_file() || fusion_reads::outputs::size(&transcript) >= min
    }

    /// Paths under these folders the catalogue has a result for (and every remote recording it knows).
    fn catalogued(&self, dirs: &[String]) -> Result<HashSet<String>> {
        let store = self.open()?;
        let mut out = HashSet::new();
        let mut run = || -> Result<()> {
            for dd in dirs {
                let prefix = format!("{}/", dd.trim_end_matches(['/', '\\']));
                let like = format!("{}%", like_escape(&prefix));
                for r in db::all(
                    &store,
                    "SELECT m.path FROM media m JOIN results r ON r.media_id = m.id WHERE m.path LIKE ? ESCAPE '\\'",
                    &[s(like)],
                )? {
                    out.insert(at(&r, "path").to_str());
                }
            }
            if dirs.iter().any(|dd| is_remote_like(dd)) {
                for r in db::all(
                    &store,
                    "SELECT m.remote FROM media m JOIN results r ON r.media_id = m.id WHERE m.remote IS NOT NULL",
                    &[],
                )? {
                    out.insert(at(&r, "remote").to_str());
                }
            }
            Ok(())
        };
        let went = run();
        let _ = store.close();
        went.map(|_| out)
    }

    /// Recordings under these (local) folders whose last run failed, or found them invalid source files
    /// (ADR-104): their size and modified time then. One that hasn't changed since isn't taken again by
    /// itself (Retry takes it), except one that only lacked a model that couldn't be downloaded: that's tried again
    /// once an hour.
    fn failed_here(&self, dirs: &[String]) -> Result<HashMap<String, (i64, i64)>> {
        let local: Vec<&String> = dirs.iter().filter(|dd| !is_remote_like(dd)).collect();
        if local.is_empty() {
            return Ok(HashMap::new());
        }
        let store = self.open()?;
        let hour_ago = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0.0, |d| d.as_secs_f64())
            - 3600.0;
        let mut out = HashMap::new();
        let mut run = || -> Result<()> {
            for dd in &local {
                let prefix = format!("{}/", dd.trim_end_matches(['/', '\\']));
                let like = format!("{}%", like_escape(&prefix));
                for r in db::all(
                    &store,
                    "SELECT m.path, m.size, m.mtime_ns FROM media m JOIN results r ON r.media_id = m.id \
                     WHERE r.kind IN ('failed', 'invalid') AND m.path LIKE ? ESCAPE '\\' \
                     AND NOT (r.status LIKE 'FAILED: download failed%' AND COALESCE(r.updated, 0) < ?)",
                    &[s(like), Py::Float(hour_ago)],
                )? {
                    let size = py_int(at(&r, "size"));
                    let mtime = py_int(at(&r, "mtime_ns"));
                    out.insert(at(&r, "path").to_str(), (size, mtime));
                }
            }
            Ok(())
        };
        let went = run();
        let _ = store.close();
        went.map(|_| out)
    }

    /// Catalogued-but-not-transcribed files (voices only) under these folders that would be
    /// transcribed now.
    fn newly_known(&self, dirs: &[(String, bool)]) -> Result<(Vec<String>, String)> {
        if dirs.is_empty() {
            return Ok((Vec::new(), String::new()));
        }
        let store = self.open()?;
        let run = || -> Result<(Vec<String>, String)> {
            let stamp = voices_stamp(&store)?;
            let rules = fusion_reads::voicerules::active(&store, true)?;
            let named = match self.text("known_voices") {
                k if k.is_empty() => "named".to_string(),
                k => k,
            } != "collections";
            let mut out = Vec::new();
            for (dd, known_only) in dirs {
                let remote = is_remote_like(dd);
                let prefix = if remote {
                    if dd.ends_with(':') || dd.ends_with('/') {
                        dd.clone()
                    } else {
                        format!("{dd}/")
                    }
                } else {
                    format!("{}/", dd.trim_end_matches(['/', '\\']))
                };
                let like = format!("{}%", like_escape(&prefix));
                let col = if remote { "remote" } else { "path" };
                let rows = db::all(
                    &store,
                    &format!(
                        "SELECT DISTINCT m.id, m.{col} AS key FROM media m JOIN results r ON r.media_id = m.id JOIN speakers \
                         sp ON sp.media_id = m.id WHERE r.kind = 'voices' AND sp.voice_id IS NOT NULL AND \
                         m.{col} LIKE ? ESCAPE '\\'"
                    ),
                    &[s(like)],
                )?;
                for r in rows {
                    let id = db::i(at(&r, "id")).unwrap_or(0);
                    if fusion_reads::voicerules::waiting(&store, id, &rules, *known_only, named)?
                        .is_empty()
                    {
                        out.push(at(&r, "key").to_str());
                    }
                }
            }
            Ok((out, stamp))
        };
        let went = run();
        let _ = store.close();
        went
    }

    fn record(&self, folders: &[Dict], per_folder: &IndexMap<String, i64>) -> Result<()> {
        let store = self.open()?;
        let last_scan = self.st().last_scan;
        let run = || -> Result<()> {
            for f in folders {
                let Some(id) = db::i(get(f, "id")) else {
                    continue;
                };
                if id == 0 {
                    continue;
                }
                let path = path_of(f);
                let n = per_folder.get(&path).copied().unwrap_or(0);
                let err = self
                    .st()
                    .remote_state
                    .get(&path)
                    .map(|l| l.error.clone())
                    .unwrap_or_default();
                let note = if !err.is_empty() {
                    format!("can't be listed: {err}")
                        .chars()
                        .take(500)
                        .collect()
                } else if n == -3 {
                    "its remote isn't set up on this node (Storage)".to_string()
                } else if n < 0 {
                    "folder not found".to_string()
                } else {
                    String::new()
                };
                fusion_reads::catalog::set_watch(
                    &store,
                    id,
                    &d(vec![
                        ("last_scan", Py::Float(last_scan)),
                        ("files", int(n.max(0))),
                        ("note", s(note)),
                    ]),
                )?;
            }
            Ok(())
        };
        let went = run();
        let _ = store.close();
        went
    }

    // ------------------------------------------------------------------------- runs

    /// The run's command: this node's pytts (the Python original's, through the transition).
    pub fn default_command(
        &self,
        list_file: &str,
        known_only: bool,
        prep: &[String],
    ) -> Vec<String> {
        // the transcription run is this program's own (`fusion --json --files-from LIST ...`); only the
        // parity probe, built with the python-original feature, runs the original's with
        // PYTTS_RUN_WITH=python (`python3 -m pytts ...`): the fusion binary runs no Python (unit SB)
        let exe = std::env::current_exe()
            .ok()
            .map(|p| p.to_string_lossy().into_owned());
        #[cfg(feature = "python-original")]
        let exe = exe.filter(|_| self.ctx.env.get("PYTTS_RUN_WITH") != Some("python"));
        let mut cmd = match exe {
            Some(exe) => vec![exe],
            #[cfg(feature = "python-original")]
            None => vec![
                self.ctx
                    .env
                    .get("PYTTS_PYTHON")
                    .unwrap_or("python3")
                    .to_string(),
                "-m".into(),
                "pytts".into(),
            ],
            // this program's path couldn't be read: the name it's installed under
            #[cfg(not(feature = "python-original"))]
            None => vec![fusion_config::brand::BIN.to_string()],
        };
        cmd.extend(["--json".into(), "--files-from".into(), list_file.into()]);
        if !self.db().is_empty() {
            cmd.push("--db".into());
            cmd.push(self.db());
        }
        let extra = self.text("watch_args");
        if !extra.is_empty() {
            cmd.extend(shlex_split(&extra));
        }
        if let Some(c) = self.ctx.env.get("PYTTS_CONFIG").filter(|c| !c.is_empty()) {
            cmd.push("--config".into());
            cmd.push(c.to_string());
        }
        cmd.extend(prep.iter().cloned()); // the folder's before-transcribing options (over the settings' own)
        cmd.push(
            if known_only {
                "--only-known-voices"
            } else {
                "--no-only-known-voices"
            }
            .into(),
        );
        cmd
    }

    fn runlog(&self, line: &str) {
        let mut st = self.st();
        if let Some(f) = st.run_log.as_mut() {
            let _ = writeln!(f, "{} {line}", clock::strftime("%Y-%m-%d %H:%M:%S"));
        }
    }

    fn runs_dir(&self) -> PathBuf {
        fusion_reads::logs::folder_for(
            &self.text("log_dir"),
            &self.ctx.home().to_string_lossy(),
            &self.ctx.env,
        )
        .join("runs")
    }

    /// Transcribe files in a child pytts run; its exit code. Its errors and what it did with each
    /// file go to logs/runs/watch-<when>.log. (An error: copying a mirrored recording's outputs back.)
    pub async fn run_batch(
        self: &Arc<Self>,
        files: &[String],
        known_only: bool,
        prep: &[String],
    ) -> Result<i64> {
        let list_file = std::env::temp_dir().join(format!("pytts_watch_{}.txt", token()));
        let _ = std::fs::write(&list_file, format!("{}\n", files.join("\n")));
        let list_str = list_file.to_string_lossy().to_string();
        let runs = {
            let mut st = self.st();
            st.runs += 1;
            st.runs
        };
        let builder = self
            .command
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let cmd = builder(self, &list_str, known_only, prep);
        let runs_dir = self.runs_dir();
        let name = format!("{}-{runs}.log", clock::strftime("watch-%Y%m%d-%H%M%S"));
        let log_path = runs_dir.join(&name);
        let mut err_file: Option<std::fs::File> = None;
        let at_text = log_path.to_string_lossy().to_string();
        let opened = std::fs::create_dir_all(&runs_dir)
            .map_err(|e| fusion_config::path::os_error(&e, &runs_dir.to_string_lossy()))
            .and_then(|_| {
                let open = || {
                    std::fs::OpenOptions::new()
                        .create(true)
                        .append(true)
                        .open(&log_path)
                        .map_err(|e| fusion_config::path::os_error(&e, &at_text))
                };
                Ok((open()?, open()?))
            });
        match opened {
            Ok((e, l)) => {
                err_file = Some(e);
                self.st().run_log = Some(l);
                let n = files.len();
                self.runlog(&format!(
                    "Fusion {}: transcribing {n} file{}{}",
                    fusion_config::VERSION,
                    plural(n),
                    if known_only {
                        " (only those with a known voice; the others get their voices indexed)"
                    } else {
                        ""
                    }
                ));
                self.runlog(&format!(
                    "command: {}",
                    fusion_reads::logs::command_line(&cmd)
                ));
                for p in files.iter().take(500) {
                    let from = self.st().uri_of.get(p).cloned();
                    self.runlog(&format!(
                        "  {p}{}",
                        from.map(|u| format!("  (fetched from {u})"))
                            .unwrap_or_default()
                    ));
                }
                if files.len() > 500 {
                    self.runlog(&format!("  ... and {} more", files.len() - 500));
                }
            }
            Err(e) => self.error(&format!(
                "can't write the run's log in {}: {}",
                runs_dir.to_string_lossy(),
                e.message
            )),
        }
        let log_name = if err_file.is_some() {
            s(&name)
        } else {
            Py::None
        };
        let started = now();
        let info = d(vec![
            ("log", log_name.clone()),
            ("started", Py::Float(started)),
            ("finished", Py::None),
            ("files", int(files.len() as i64)),
            ("done", int(0)),
            ("failed", int(0)),
            ("code", Py::None),
            ("known_only", Py::Bool(known_only)),
        ]);
        {
            let mut st = self.st();
            st.run_logs.insert(0, info);
            st.run_logs.truncate(30);
            st.running = Some(d(vec![
                ("files", int(files.len() as i64)),
                ("started", Py::Float(now())),
                ("done", int(0)),
                ("current", s("")),
                ("progress", Py::None),
                ("pid", Py::None),
                ("log", log_name.clone()),
                ("known_only", Py::Bool(known_only)),
                ("list", Py::List(files.iter().take(500).map(s).collect())),
            ]));
            st.finished = Vec::new();
            st.series = Vec::new();
            st.suspended = false;
        }
        (self.on_event)(d(vec![
            ("type", s("watch.run")),
            ("files", int(files.len() as i64)),
            ("known_only", Py::Bool(known_only)),
            ("log", log_name.clone()),
        ]));
        (self.log)(&format!(
            "watch: transcribing {} file{}{}",
            files.len(),
            plural(files.len()),
            if known_only {
                " (those with a named voice; the others get their voices indexed)"
            } else {
                ""
            }
        ));
        // (a run that couldn't start: its bookkeeping all the same, then the error)
        let ran = self.spawn_run(&cmd, err_file).await;
        let code = *ran.as_ref().unwrap_or(&-1);
        let _ = std::fs::remove_file(&list_file);
        let finished: HashSet<String> = self.st().finished.iter().cloned().collect();
        // stopped or killed: what it didn't get to is taken again
        let stopped = [130, -2, -9, -15, 137, 143].contains(&code);
        {
            let mut st = self.st();
            if stopped {
                let mut front: Vec<String> = files
                    .iter()
                    .filter(|p| !finished.contains(*p))
                    .cloned()
                    .collect();
                let rest: Vec<String> = st
                    .front
                    .iter()
                    .filter(|p| !files.contains(p))
                    .cloned()
                    .collect();
                front.extend(rest);
                st.front = front;
            }
            st.last_series = std::mem::take(&mut st.series);
            st.suspended = false;
            for p in files {
                if stopped && !finished.contains(p) {
                    continue;
                }
                let sig = std::fs::metadata(p)
                    .map(|m| (m.len() as i64, fusion_reads::select::mtime_ns(&m)))
                    .unwrap_or((-1, -1));
                st.handled.insert(p.clone(), sig);
            }
        }
        let fin = now();
        let done = self
            .st()
            .running
            .as_ref()
            .map_or(0, |r| py_int(get(r, "done")));
        {
            let mut st = self.st();
            if let Some(i) = st
                .run_logs
                .iter_mut()
                .find(|r| *get(r, "started") == Py::Float(started))
            {
                i.insert(s("code"), int(code));
                i.insert(s("finished"), Py::Float(fin));
                i.insert(s("done"), int(done));
            }
        }
        let took = fin - started;
        self.runlog(&format!(
            "finished: exit {code} after {}h{:02}m{:02}s, {done} of {} files",
            (took / 3600.0).floor() as i64,
            ((took % 3600.0) / 60.0).floor() as i64,
            (took % 60.0).floor() as i64,
            files.len()
        ));
        self.st().run_log = None;
        prune(&runs_dir, 40);
        self.st().running = None;
        fusion_reads::logs::info(&format!(
            "watch run: {} files -> exit {code} in {:.0} s (log: runs/{name})",
            files.len(),
            took
        ));
        (self.on_event)(d(vec![
            ("type", s("watch.done")),
            ("code", int(code)),
            ("log", log_name),
        ]));
        ran?;
        let me = self.clone();
        let fl = files.to_vec();
        tokio::task::spawn_blocking(move || me.after_remote(&fl))
            .await
            .map_err(|e| PyError::new("RuntimeError", e.to_string()))??;
        if ![0, 1, 130].contains(&code) {
            self.error(&format!("run exited {code} (its log: runs/{name})"));
        }
        Ok(code)
    }

    async fn spawn_run(
        self: &Arc<Self>,
        cmd: &[String],
        err: Option<std::fs::File>,
    ) -> Result<i64> {
        let mut c = tokio::process::Command::new(&cmd[0]);
        c.args(&cmd[1..]);
        c.env("PYTHONUNBUFFERED", "1");
        c.envs(N::node_env());
        // under Fusion's memory limit (ADR-053) the run gets what's free now as its own limit (its models wait
        // or say so); no limit, nothing set
        if let Some(share) = fusion_memory::share_for_child() {
            c.env(fusion_memory::ENV, (share / fusion_memory::MIB).to_string());
        }
        // how far it slows down while the computer is busy with something else, unless a person waits for it
        if let Some(p) = fusion_reads::limit::ease_file()
            && !asked_for(&self.st())
        {
            c.env(fusion_reads::limit::EASE_ENV, p);
        }
        c.stdin(std::process::Stdio::null());
        c.stdout(std::process::Stdio::piped());
        c.stderr(match err {
            Some(f) => std::process::Stdio::from(f),
            None => std::process::Stdio::null(),
        });
        #[cfg(unix)]
        c.process_group(0);
        // (watch.py there: its own process group too, for a Ctrl-Break meant for it alone)
        #[cfg(windows)]
        {
            const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
            c.creation_flags(CREATE_NEW_PROCESS_GROUP);
        }
        let mut child = c
            .spawn()
            .map_err(|e| fusion_config::path::os_error(&e, &cmd[0]))?;
        let pid = child.id().and_then(|p| i32::try_from(p).ok());
        {
            let mut st = self.st();
            st.pid = pid;
            st.proc_done = false;
            if let Some(r) = st.running.as_mut() {
                r.insert(s("pid"), pid.map_or(Py::None, |p| int(i64::from(p))));
            }
        }
        if let Some(p) = pid {
            self.runlog(&format!("started: pid {p}"));
        }
        if let Some(out) = child.stdout.take() {
            let mut lines = BufReader::new(out).split(b'\n');
            while let Ok(Some(raw)) = lines.next_segment().await {
                let text = String::from_utf8_lossy(&raw).to_string();
                match pycompat::json_loads(&text) {
                    Ok(Py::Dict(ev)) => self.event(&ev),
                    Ok(_) => {}
                    Err(_) => self.runlog(text.trim_end_matches(pycompat::is_space)),
                }
            }
        }
        let status = child.wait().await;
        {
            let mut st = self.st();
            st.pid = None;
            st.proc_done = true;
        }
        Ok(match status {
            Ok(st) => st.code().map_or_else(
                || {
                    #[cfg(unix)]
                    {
                        use std::os::unix::process::ExitStatusExt;
                        -i64::from(st.signal().unwrap_or(0))
                    }
                    #[cfg(not(unix))]
                    {
                        -1
                    }
                },
                i64::from,
            ),
            Err(_) => -1,
        })
    }

    fn event(&self, ev: &Dict) {
        let kind = get(ev, "event").to_str();
        match kind.as_str() {
            "file" => {
                // `str(ev.get("file"))`, and `ev.get("file", "")` where the original says so
                let file = get(ev, "file").to_str();
                let given = ev.get_str("file").cloned().unwrap_or_else(|| s(""));
                let from = {
                    let mut st = self.st();
                    if st.running.is_some() && ended(ev) {
                        st.finished.push(given.to_str());
                        if let Some(r) = st.running.as_mut() {
                            let done = py_int(get(r, "done")) + 1;
                            r.insert(s("done"), int(done));
                            r.insert(s("current"), given.clone());
                        }
                    }
                    st.uri_of.get(&file).cloned()
                };
                let mut rec = Dict::new();
                for k in ["file", "kind", "status", "seconds", "audio_seconds"] {
                    rec.insert(s(k), get(ev, k).clone());
                }
                rec.insert(s("at"), Py::Float(now())); // (the run says when as text; the app wants a number)
                if let Some(u) = from {
                    rec.insert(s("remote"), s(u));
                }
                {
                    let mut st = self.st();
                    st.recent.insert(0, Py::Dict(rec.clone()));
                    st.recent.truncate(50);
                }
                let secs = get(ev, "seconds");
                let secs_text = match secs {
                    Py::Int(_) | Py::Float(_) => format!(" ({:.0} s)", py_float(secs, 0.0)),
                    Py::Bool(b) => format!(" ({} s)", i64::from(*b)),
                    _ => String::new(),
                };
                let kind_text = match get(ev, "kind") {
                    k if k.truthy() => k.to_str(),
                    _ => "done".into(),
                };
                let status = match get(ev, "status") {
                    v if v.truthy() => v.to_str(),
                    _ => String::new(),
                };
                self.runlog(&format!(
                    "{kind_text}: {status}{secs_text} - {}",
                    get(ev, "file").to_str()
                ));
                if get(ev, "kind").to_str() == "skipped" {
                    // nothing to do for it: remembered, so the voices-only look doesn't send it back
                    let local = get(ev, "file").to_str();
                    let sig = std::fs::metadata(&local)
                        .map(|m| (m.len() as i64, fusion_reads::select::mtime_ns(&m)));
                    let mut st = self.st();
                    let key = st
                        .uri_of
                        .get(&file)
                        .cloned()
                        .unwrap_or_else(|| file.clone());
                    let sig = sig.ok().or_else(|| st.seen.get(&key).map(|x| (x.0, x.1)));
                    if let Some(sig) = sig {
                        st.idle.insert(key, sig);
                    }
                }
                if get(ev, "kind").to_str() == "failed" {
                    let mut st = self.st();
                    if let Some(first) = st.run_logs.first_mut() {
                        let failed = py_int(get(first, "failed")) + 1;
                        first.insert(s("failed"), int(failed));
                        let log = get(first, "log").clone();
                        if log.truthy() {
                            // where its error is told in full
                            st.file_logs.insert(file.clone(), log.to_str());
                            if st.file_logs.len() > 1000 {
                                st.file_logs.shift_remove_index(0);
                            }
                        }
                    }
                }
                self.event_with("watch.file", &rec);
            }
            "progress" => {
                let progress = {
                    let mut st = self.st();
                    if st.running.is_none() {
                        return;
                    }
                    let mut progress = Dict::new();
                    for (k, v) in ev.iter() {
                        if !matches!(k.str_value(), Some("event") | Some("vitals")) {
                            progress.insert(k.clone(), v.clone());
                        }
                    }
                    let lanes_n = match get(ev, "lanes") {
                        Py::List(x) | Py::Tuple(x) => x.len(),
                        Py::Dict(x) => x.len(),
                        Py::Str(x) => x.chars().count(),
                        _ => 0,
                    };
                    // `ev.get("vitals") or {}`: none told is none kept
                    let vit = match get(ev, "vitals") {
                        Py::Dict(v) => Some(v.clone()),
                        v if !v.truthy() => Some(Dict::new()),
                        _ => None,
                    };
                    let mut point = d(vec![
                        ("t", Py::Float(pycompat::round_float(now(), 1))),
                        ("files", get(ev, "files_done").clone()),
                        ("hours", get(ev, "audio_done_h").clone()),
                        ("speed", get(ev, "x_realtime").clone()),
                        ("lanes", int(lanes_n as i64)),
                    ]);
                    let r = st.running.as_mut().map(|r| {
                        r.insert(s("progress"), Py::Dict(progress.clone()));
                        if let Some(vit) = &vit {
                            let keep = [
                                "cpu_pct",
                                "ram_used_gb",
                                "ram_total_gb",
                                "rss_gb",
                                "swap_used_gb",
                                "gpu_pct",
                                "gpu_mem_gb",
                                "gpu_mem_total_gb",
                                "load1",
                                "cpu_temp_c",
                                "gpu_temp_c",
                            ];
                            let mut vitals = Dict::new();
                            for k in keep {
                                if let Some(v) = vit.get_str(k)
                                    && *v != Py::None
                                {
                                    vitals.insert(s(k), v.clone());
                                }
                            }
                            for (k, v) in vitals.iter() {
                                point.insert(k.clone(), v.clone());
                            }
                            r.insert(s("vitals"), Py::Dict(vitals));
                        }
                        let logged = py_float(get(r, "logged"), 0.0);
                        let t = now();
                        let mut line = None;
                        if t - logged >= 300.0 {
                            // what each lane does, every 5 minutes
                            r.insert(s("logged"), Py::Float(t));
                            let lanes: Vec<String> = match get(&progress, "lanes") {
                                Py::List(x) => x
                                    .iter()
                                    .map(|l| {
                                        let ld = match l {
                                            Py::Dict(ld) => ld.clone(),
                                            _ => Dict::new(),
                                        };
                                        let file = match get(&ld, "file") {
                                            v if v.truthy() => v.to_str(),
                                            _ => String::new(),
                                        };
                                        let name = Path::new(&file)
                                            .file_name()
                                            .map(|n| n.to_string_lossy().to_string())
                                            .unwrap_or_default();
                                        let pct = match get(&ld, "pct") {
                                            Py::None => String::new(),
                                            v => format!(" {}%", v.to_str()),
                                        };
                                        format!("{name}: {}{pct}", get(&ld, "stage").to_str())
                                    })
                                    .collect(),
                                _ => Vec::new(),
                            };
                            let lanes = lanes.join(", ");
                            line = Some(format!(
                                "progress: {}/{} files{}",
                                get(&progress, "files_done").to_str(),
                                get(&progress, "files_total").to_str(),
                                if lanes.is_empty() {
                                    String::new()
                                } else {
                                    format!(" - {lanes}")
                                }
                            ));
                        }
                        line
                    });
                    st.series.push(Py::Dict(point));
                    let n = st.series.len();
                    if n > 1440 {
                        st.series.drain(..n - 1440); // 4 h at one point every 10 s
                    }
                    (progress, r.flatten())
                };
                if let Some(line) = progress.1 {
                    self.runlog(&line);
                }
                self.event_with("watch.progress", &progress.0);
            }
            "log" => {
                self.runlog(&get(ev, "message").to_str());
                (self.on_event)(d(vec![
                    ("type", s("watch.log")),
                    ("message", get(ev, "message").clone()),
                ]));
            }
            "summary" => {
                let mut rest = Dict::new();
                for (k, v) in ev.iter() {
                    if k.str_value() != Some("event") {
                        rest.insert(k.clone(), v.clone());
                    }
                }
                let text = pycompat::json_dumps(&Py::Dict(rest), true).unwrap_or_default();
                self.runlog(&format!(
                    "summary: {}",
                    text.chars().take(2000).collect::<String>()
                ));
                (self.on_event)(d(vec![
                    ("type", s("watch.summary")),
                    ("summary", Py::Dict(ev.clone())),
                ]));
            }
            _ => {}
        }
    }

    #[cfg(unix)]
    fn signal(&self, sig: nix::sys::signal::Signal) -> bool {
        let pid = self.st().pid;
        let Some(pid) = pid else {
            return false;
        };
        nix::sys::signal::killpg(nix::unistd::Pid::from_raw(pid), sig).is_ok()
    }

    /// Windows: the run's pid (the process group it leads).
    #[cfg(not(unix))]
    fn run_pid(&self) -> Option<u32> {
        self.st().pid.and_then(|p| u32::try_from(p).ok())
    }

    /// Windows: watch.py's `interrupt` there: Ctrl-Break to the run's group (the run takes it as a
    /// Ctrl-C), else it's terminated.
    #[cfg(not(unix))]
    fn interrupt(&self) {
        let Some(pid) = self.run_pid() else {
            return;
        };
        if !fusion_vitals::winproc::ctrl_break(pid) {
            fusion_config::win::kill(pid);
        }
    }

    /// Windows: watch.py's pause (resume) there: psutil's suspend() of the run and its descendants,
    /// the last found first (resume(): the run first). False when there is no run to do it to.
    #[cfg(not(unix))]
    fn suspend_tree(&self, resume: bool) -> bool {
        let Some(pid) = self.run_pid() else {
            return false;
        };
        let mut tree = fusion_vitals::winproc::tree(pid);
        if tree.is_empty() {
            return false;
        }
        if !resume {
            tree.reverse();
        }
        for p in tree {
            fusion_vitals::winproc::suspend(p, resume);
        }
        true
    }

    pub fn stop_run(&self) {
        if self.st().suspended {
            self.resume_run(); // a stopped process can't take the Ctrl-C
        }
        #[cfg(unix)]
        self.signal(nix::sys::signal::Signal::SIGINT);
        #[cfg(not(unix))]
        self.interrupt();
        if self.st().fetching.is_some() {
            // a download going for the run: stopped too (it goes back to the queue)
            ST::stop_running("watch-fetch");
        }
    }

    /// Pause the run: it and its worker processes stop where they are until resumed.
    pub fn suspend_run(&self) -> bool {
        #[cfg(unix)]
        if self.st().pid.is_none() || !self.signal(nix::sys::signal::Signal::SIGSTOP) {
            return false;
        }
        #[cfg(not(unix))]
        if self.st().pid.is_none() || !self.suspend_tree(false) {
            return false;
        }
        self.st().suspended = true;
        self.runlog("paused (from the app)");
        true
    }

    /// Stop the run going within seconds and keep what it has done (a pause that gives the memory back): asked to
    /// stop as Ctrl-C asks (the pieces being transcribed finish and are saved), asked again after `soon` (saved
    /// pieces are kept, the one going is done again later), killed when it still doesn't. Its files go back to the
    /// front of the queue, and no run starts until [`Watcher::resume`].
    pub fn put_down(self: &Arc<Self>, soon: Duration) {
        {
            let mut st = self.st();
            st.paused = true;
            st.draining = false;
            let going = st.put_down;
            st.put_down = Some(going.map_or(soon, |g| g.min(soon)));
            if going.is_some() {
                return; // on its way down already (sooner, if this asks for it)
            }
        }
        if self.at_work() {
            self.runlog("paused: the run stops, and carries on from what's saved after Resume");
        }
        self.bring_down(soon);
    }

    /// The computer is busy with something else, or (`still` false) it isn't any more (ADR-185): meanwhile only files
    /// a person asked for are transcribed, and a run with none of those left stops as a pause stops it, keeping what it
    /// has done. Asked again and again (every few seconds), so a run stops once the last such file is done.
    pub fn ease(self: &Arc<Self>, still: bool, soon: Duration) {
        let stop = {
            let mut st = self.st();
            let was = std::mem::replace(&mut st.eased, still);
            if was && !still {
                drop(st);
                self.wake.set();
                return;
            }
            let stop = still && !st.paused && st.put_down.is_none() && !asked_for(&st);
            if stop && (st.running.is_some() || !st.in_run.is_empty()) {
                st.put_down = Some(soon);
                true
            } else {
                false
            }
        };
        if stop {
            self.runlog(
                "this computer is busy: the run stops, and carries on later from what's saved",
            );
            self.bring_down(soon);
        }
    }

    /// Whether only files asked for by hand are taken now ([`Watcher::ease`]).
    pub fn eased(&self) -> bool {
        self.st().eased
    }

    /// Asks the run going to stop until it has ([`Watcher::put_down`], [`Watcher::ease`]).
    fn bring_down(self: &Arc<Self>, soon: Duration) {
        let me = self.clone();
        let started = std::thread::Builder::new()
            .name("watch-put-down".into())
            .spawn(move || {
                let mut asked: Option<(i32, std::time::Instant, u8)> = None;
                // (one asked for just before the pause may not have begun yet)
                let began = std::time::Instant::now();
                while me.at_work() || began.elapsed() < Duration::from_secs(2) {
                    let pid = me.st().pid;
                    match (pid, asked) {
                        // (a run may be between its files and its program: asked as soon as there's one)
                        (Some(p), a) if a.is_none_or(|(was, ..)| was != p) => {
                            // a program just begun may not hear a Ctrl-C yet: it ends all the same
                            me.stop_run();
                            asked = Some((p, std::time::Instant::now(), 1));
                        }
                        (Some(p), Some((_, at, 1)))
                            if at.elapsed() >= me.st().put_down.unwrap_or(soon) =>
                        {
                            me.stop_run();
                            asked = Some((p, std::time::Instant::now(), 2));
                        }
                        (Some(p), Some((_, at, 2))) if at.elapsed() >= Duration::from_secs(5) => {
                            me.kill_run();
                            asked = Some((p, std::time::Instant::now(), 3));
                        }
                        (None, None) if me.st().fetching.is_some() => {
                            ST::stop_running("watch-fetch");
                        }
                        _ => {}
                    }
                    if !(me.st().paused || me.st().eased) {
                        break; // resumed meanwhile: the run ends, and the next one starts from what's saved
                    }
                    std::thread::sleep(Duration::from_millis(200));
                }
                me.st().put_down = None;
            });
        if let Err(e) = started {
            self.error(&format!("pause: {e}"));
            self.st().put_down = None;
            self.kill_run();
        }
    }

    /// A run going: the watcher's, or one of its own ([`Watcher::run_batch`]).
    pub fn at_work(&self) -> bool {
        self.run_going() || self.st().running.is_some()
    }

    pub fn is_paused(&self) -> bool {
        self.st().paused
    }

    /// Files a run was asked for but didn't begin.
    pub fn put_back(&self, files: &[String]) {
        self.st().front = files.to_vec();
    }

    /// The files a stopped run didn't finish, taken from the front of the queue.
    pub fn take_unfinished(&self) -> Vec<String> {
        std::mem::take(&mut self.st().front)
    }

    pub fn resume_run(&self) -> bool {
        if self.st().pid.is_none() {
            return false;
        }
        #[cfg(unix)]
        self.signal(nix::sys::signal::Signal::SIGCONT);
        #[cfg(not(unix))]
        self.suspend_tree(true);
        self.st().suspended = false;
        self.runlog("resumed (from the app)");
        true
    }

    /// Finish the files on the GPU now, then end the run; the rest go back to the front of the
    /// queue (and with then_pause, no new run until Resume).
    pub fn drain_run(&self, then_pause: bool) {
        if then_pause {
            self.st().draining = true;
        }
        self.stop_run();
    }

    /// The run going finishes; then no new run until Resume (the System page's Drain).
    pub fn drain(&self) {
        self.st().draining = true;
        self.poke();
    }

    pub fn pause(&self) {
        {
            let mut st = self.st();
            st.paused = true;
            st.draining = false;
        }
        self.runlog("watcher paused: no new runs until resumed");
    }

    pub fn resume(&self) {
        let suspended = {
            let mut st = self.st();
            st.paused = false;
            st.draining = false;
            st.suspended
        };
        if suspended {
            self.resume_run();
        }
        self.wake.set();
    }

    // ------------------------------------------------------------------------- the queue

    /// Files for the queue as they are (`w.queue += files`).
    pub fn queue_add(&self, files: &[String]) {
        self.st().queue.extend(files.iter().cloned());
    }

    /// The next look lists the remote folders again (Look now).
    pub fn list_now(&self) {
        self.st().list_now = true;
    }

    /// Listings within the look (one pass), or in the background.
    pub fn set_inline_lists(&self, on: bool) {
        self.st().inline_lists = on;
    }

    /// A remote folder being listed in the background.
    pub fn listings_going(&self) -> bool {
        self.st().remote_state.values().any(|l| l.task)
    }

    /// A failed download's next try (the tests make it due).
    pub fn set_fetch_next(&self, uri: &str, next: f64) {
        if let Some(f) = self.st().fetch_failures.get_mut(uri) {
            f.next = next;
        }
    }

    /// The files given to a run (`_runs`): a run of each kind, the rest back to the queue.
    pub async fn run_batches(self: &Arc<Self>, batch: Vec<String>) {
        self.in_run(&batch);
        self.clone().runs(batch).await;
    }

    fn in_run(&self, batch: &[String]) {
        self.st().in_run = batch.iter().cloned().collect();
    }

    /// A folder no longer watched: what it had queued isn't transcribed now (`watch_remove`).
    pub fn forget_folder(&self, root: &str) {
        let sep = std::path::MAIN_SEPARATOR;
        let a = if root.ends_with(':') || root.ends_with('/') {
            root.to_string()
        } else {
            format!("{root}/")
        };
        let b = format!("{}{sep}", root.trim_end_matches(['/', '\\']));
        let mut st = self.st();
        let keep = |p: &String| !p.starts_with(&a) && !p.starts_with(&b);
        st.queue.retain(keep);
        st.front.retain(keep);
        st.waiting.retain(keep);
        st.remote_state.shift_remove(root);
    }

    /// The runs' logs, newest first (the System page).
    pub fn run_logs(&self) -> Vec<Dict> {
        self.st().run_logs.clone()
    }

    /// What's queued (the queue, and what goes first) and what the run has now: (path, queued | running),
    /// as the server's `in_progress` reads them.
    pub fn in_progress(&self) -> Vec<(String, &'static str)> {
        let st = self.st();
        let mut out: Vec<(String, &'static str)> = st
            .queue
            .iter()
            .chain(st.front.iter())
            .map(|p| (p.clone(), "queued"))
            .collect();
        out.extend(st.in_run.iter().map(|p| (p.clone(), "running")));
        out
    }

    pub fn queue_view(&self) -> Vec<Py> {
        let st = self.st();
        st.queue
            .iter()
            .take(500)
            .map(|p| {
                Py::Dict(d(vec![
                    ("file", s(p)),
                    ("size", st.seen.get(p).map_or(Py::None, |x| int(x.0))),
                    (
                        "known_only",
                        Py::Bool(st.gated.get(p).copied().unwrap_or(false)),
                    ),
                ]))
            })
            .collect()
    }

    /// [`Watcher::retry`] for a person who asked for these: they're transcribed on a busy computer too.
    pub fn by_hand(&self, files: &[String]) -> usize {
        {
            let keys: Vec<String> = files.iter().map(|f| self.key_of(f)).collect();
            self.st().by_hand.extend(keys);
        }
        self.retry(files)
    }

    /// Take these again, first in the queue.
    pub fn retry(&self, files: &[String]) -> usize {
        let keys: Vec<String> = files.iter().map(|f| self.key_of(f)).collect();
        let mut front: Vec<String> = Vec::new();
        {
            let mut st = self.st();
            let mut seen_keys = HashSet::new();
            for p in keys {
                if !seen_keys.insert(p.clone()) {
                    continue;
                }
                st.handled.remove(&p);
                st.idle.remove(&p);
                st.bad.remove(&p);
                st.fetch_failures.shift_remove(&p);
                if let Some(info) = remote_info(&st, &p) {
                    st.remote_files.insert(p.clone(), info);
                }
                if !st.in_run.contains(&p) {
                    front.push(p);
                }
            }
            let rest: Vec<String> = st
                .queue
                .iter()
                .filter(|q| !front.contains(q))
                .cloned()
                .collect();
            st.queue = front.iter().cloned().chain(rest).collect();
        }
        self.wake.set();
        front.len()
    }

    /// These first, in this order; the rest after, as they were.
    pub fn reorder(&self, order: &[String]) {
        let mut st = self.st();
        let mut first: Vec<String> = Vec::new();
        for p in order {
            if st.queue.contains(p) && !first.contains(p) {
                first.push(p.clone());
            }
        }
        let rest: Vec<String> = st
            .queue
            .iter()
            .filter(|p| !first.contains(p))
            .cloned()
            .collect();
        st.queue = first.into_iter().chain(rest).collect();
    }

    /// Out of the queue, and not taken again unless they change (or the watcher restarts).
    pub fn skip(&self, files: &[String]) -> usize {
        let mut st = self.st();
        let mut n = 0;
        for p in files {
            st.by_hand.remove(p);
            if let Some(i) = st.queue.iter().position(|q| q == p) {
                st.queue.remove(i);
                let sig = st.seen.get(p).map_or((-1, -1), |x| (x.0, x.1));
                st.handled.insert(p.clone(), sig);
                n += 1;
            }
        }
        n
    }

    /// Stop the run now: it and its worker processes.
    pub fn kill_run(&self) {
        if self.st().pid.is_none() {
            return;
        }
        self.runlog("killed (from the app)");
        self.st().suspended = false;
        #[cfg(unix)]
        self.signal(nix::sys::signal::Signal::SIGKILL);
        // (watch.py there: p.kill(), TerminateProcess of the run itself)
        #[cfg(not(unix))]
        if let Some(pid) = self.run_pid() {
            fusion_config::win::kill(pid);
        }
    }

    // ------------------------------------------------------------------------- the loop

    async fn runs(self: Arc<Self>, batch: Vec<String>) {
        let mut left = batch.clone();
        self.publish_load(0);
        // folders that transcribe known voices only, then the rest; each set of before-transcribing
        // options in a run of its own
        let groups: Vec<(bool, Vec<String>)> = {
            let st = self.st();
            let mut out: Vec<(bool, Vec<String>)> = Vec::new();
            for known_only in [true, false] {
                for f in &batch {
                    if st.gated.get(f).copied().unwrap_or(false) != known_only {
                        continue;
                    }
                    let prep = st.prep_of.get(f).cloned().unwrap_or_default();
                    if !out.iter().any(|(k, p)| *k == known_only && *p == prep) {
                        out.push((known_only, prep));
                    }
                }
            }
            out
        };
        let went: Result<()> = async {
            for (known_only, prep) in groups {
                let part: Vec<String> = {
                    let st = self.st();
                    batch
                        .iter()
                        .filter(|f| {
                            st.gated.get(*f).copied().unwrap_or(false) == known_only
                                && st.prep_of.get(*f).map_or(prep.is_empty(), |p| *p == prep)
                        })
                        .cloned()
                        .collect()
                };
                if part.is_empty() {
                    continue;
                }
                let stop = {
                    let st = self.st();
                    st.stopping
                        || st.paused
                        || st.draining
                        || !st.front.is_empty()
                        || (st.eased && !part.iter().any(|f| st.by_hand.contains(f)))
                };
                if stop {
                    break; // stopped: this part goes back to the queue
                }
                left.retain(|f| !part.contains(f));
                let (files, later) = self.fetch_remote(&part).await;
                left = later.into_iter().chain(std::mem::take(&mut left)).collect();
                if files.is_empty() {
                    continue;
                }
                let copies: Vec<(String, String)> = {
                    let st = self.st();
                    part.iter()
                        .filter_map(|k| st.local_of.get(k).map(|l| (k.clone(), l.clone())))
                        .collect()
                };
                let ran = self.run_batch(&files, known_only, &prep).await;
                let mut st = self.st();
                let stopped: HashSet<String> = st.front.iter().cloned().collect();
                for (key, local) in copies {
                    // a remote recording the run had: done (or failed) unless stopped
                    if files.contains(&local)
                        && !stopped.contains(&local)
                        && let Some(x) = st.seen.get(&key).copied()
                    {
                        st.handled.insert(key, (x.0, x.1));
                    }
                }
                let front: Vec<String> = st
                    .front
                    .iter()
                    .map(|p| st.uri_of.get(p).cloned().unwrap_or_else(|| p.clone()))
                    .collect();
                st.front = front;
                drop(st);
                ran?;
            }
            Ok(())
        }
        .await;
        if let Err(e) = went {
            self.error(&format!("run: {}", described(&e)));
        }
        {
            let mut st = self.st();
            st.in_run = HashSet::new();
            let mut back: Vec<String> = Vec::new();
            for p in st.front.iter().chain(left.iter()) {
                if !back.contains(p) {
                    back.push(p.clone());
                }
            }
            for p in batch.iter().filter(|p| !back.contains(p)) {
                st.by_hand.remove(p); // done
            }
            let rest: Vec<String> = st
                .queue
                .iter()
                .filter(|p| !back.contains(p))
                .cloned()
                .collect();
            st.queue = back.into_iter().chain(rest).collect();
            st.front = Vec::new();
        }
        self.publish_load(0);
        self.wake.set(); // look again right away: more may have arrived meanwhile
    }

    pub fn run_going(&self) -> bool {
        self.run_task
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .is_some_and(|t| !t.is_finished())
    }

    async fn wait_wake(&self) {
        let every = py_float(self.ctx.cfg.get("watch_interval"), 60.0);
        self.wake.clear();
        let _ =
            tokio::time::timeout(Duration::from_secs_f64(every.max(0.0)), self.wake.wait()).await;
    }

    pub async fn run_forever(self: &Arc<Self>, once: bool) {
        {
            let mut st = self.st();
            st.inline_lists = once;
            st.first_in_background = !once;
        }
        while !self.st().stopping {
            if self.st().paused && !once {
                self.wait_wake().await;
                continue;
            }
            let me = self.clone();
            let ready = match tokio::task::spawn_blocking(move || me.scan()).await {
                Ok(Ok(r)) => r,
                Ok(Err(e)) => {
                    // a vanished share shouldn't end the watch
                    self.error(&format!("scan failed: {}", described(&e)));
                    Vec::new()
                }
                Err(e) => {
                    self.error(&format!("scan failed: {e}"));
                    Vec::new()
                }
            };
            {
                let mut st = self.st();
                for r in ready {
                    if !st.queue.contains(&r) {
                        st.queue.push(r);
                    }
                }
            }
            let going = self.run_going();
            {
                let mut st = self.st();
                if st.draining && !going {
                    st.paused = true;
                    st.draining = false;
                }
            }
            // (Recordings turned off under Storage, ADR-213: they wait in the queue; `--once` was asked for by hand)
            let off =
                !once && fusion_reads::budget::features::is_off(&self.ctx.home(), "recordings");
            let start = {
                let st = self.st();
                let any = if st.eased {
                    st.queue.iter().any(|p| st.by_hand.contains(p))
                } else {
                    !st.queue.is_empty()
                };
                any && !st.stopping && !going && !st.paused && !off
            };
            if start {
                let n = py_int(self.ctx.cfg.get("watch_batch_files"));
                let batch = {
                    let mut st = self.st();
                    let batch: Vec<String> = if st.eased {
                        let (mine, rest): (Vec<String>, Vec<String>) =
                            std::mem::take(&mut st.queue)
                                .into_iter()
                                .partition(|p| st.by_hand.contains(p));
                        st.queue = rest;
                        mine
                    } else if n > 0 {
                        let k = (n as usize).min(st.queue.len());
                        st.queue.drain(..k).collect()
                    } else {
                        std::mem::take(&mut st.queue)
                    };
                    st.in_run = batch.iter().cloned().collect();
                    batch
                };
                let me = self.clone();
                *self.run_task.lock().unwrap_or_else(|e| e.into_inner()) =
                    Some(tokio::spawn(me.runs(batch)));
            }
            if once {
                if self.run_going() {
                    let task = self
                        .run_task
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .take();
                    if let Some(t) = task {
                        let _ = t.await;
                    }
                    continue;
                }
                let settling = self.st().settling;
                if settling > 0 {
                    // one pass: what's still being copied or recorded waits for the next one
                    let settle = py_float(self.ctx.cfg.get("watch_settle"), 120.0);
                    (self.log)(&format!(
                        "watch: {settling} file{} still changing (taken once unchanged for {settle:.0}s)",
                        plural(settling)
                    ));
                }
                break;
            }
            self.wait_wake().await;
        }
        let task = self
            .run_task
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some(t) = task {
            // stopping: the run was asked to stop; wait for it
            let _ = t.await;
        }
    }

    pub fn poke(&self) {
        self.wake.set();
    }

    pub fn stop(&self) {
        self.st().stopping = true;
        self.wake.set();
        self.stop_run();
        if self.st().remote_state.values().any(|l| l.task) {
            ST::stop_running("watch-list");
        }
    }

    pub fn status(&self) -> Dict {
        let batch = py_int(self.ctx.cfg.get("watch_batch_files"));
        let interval = self.ctx.cfg.get("watch_interval").clone();
        let settle = self.ctx.cfg.get("watch_settle").clone();
        let queue = self.queue_view();
        let remote = self.remote_view();
        let st = self.st();
        let run = st.running.as_ref().map(|r| {
            let mut out = Dict::new();
            for (k, v) in r.iter() {
                if !matches!(k.str_value(), Some("finished") | Some("list")) {
                    out.insert(k.clone(), v.clone());
                }
            }
            out.insert(s("suspended"), Py::Bool(st.suspended));
            Py::Dict(out)
        });
        let or_none = |x: f64| if x != 0.0 { Py::Float(x) } else { Py::None };
        let elsewhere: Vec<Py> = st
            .elsewhere
            .iter()
            .take(20)
            .map(|(k, v)| {
                let mut e = d(vec![("file", s(k))]);
                for (kk, vv) in v.iter() {
                    e.insert(kk.clone(), vv.clone());
                }
                Py::Dict(e)
            })
            .collect();
        let folders: Dict = st.per_folder.iter().fold(Dict::new(), |mut acc, (k, v)| {
            acc.insert(s(k), int(*v));
            acc
        });
        let failed: Vec<Py> = {
            let n = st.fetch_failures.len();
            st.fetch_failures
                .iter()
                .skip(n.saturating_sub(20))
                .map(|(k, f)| {
                    Py::Dict(d(vec![
                        ("file", s(k)),
                        ("error", s(&f.error)),
                        ("tries", int(f.tries)),
                        ("next", Py::Float(f.next)),
                        ("at", Py::Float(f.at)),
                    ]))
                })
                .collect()
        };
        let errors: Vec<Py> = st
            .errors
            .iter()
            .skip(st.errors.len().saturating_sub(8))
            .map(s)
            .collect();
        let mut out = d(vec![
            ("paused", Py::Bool(st.paused)),
            ("draining", Py::Bool(st.draining)),
            ("batch", int(batch)),
            ("last_scan", or_none(st.last_scan)),
            ("scanning", or_none(st.scanning)),
            ("settling", int(st.settling as i64)),
            (
                "settling_files",
                Py::List(st.settling_files.iter().cloned().map(Py::Dict).collect()),
            ),
            ("queued", int(st.queue.len() as i64)),
            (
                "queued_files",
                Py::List(st.queue.iter().take(20).map(s).collect()),
            ),
            ("queue", Py::List(queue)),
            ("running", run.unwrap_or(Py::None)),
            (
                "recent",
                Py::List(st.recent.iter().take(20).cloned().collect()),
            ),
            ("runs", int(st.runs)),
            (
                "run_logs",
                Py::List(st.run_logs.iter().take(10).cloned().map(Py::Dict).collect()),
            ),
            ("errors", Py::List(errors)),
            ("interval", interval.clone()),
            ("settle", settle),
            ("elsewhere", Py::List(elsewhere)),
            ("elsewhere_count", int(st.elsewhere.len() as i64)),
            ("folders", Py::Dict(folders)),
            (
                "next_scan",
                if st.last_scan != 0.0 {
                    Py::Float(st.last_scan + py_float(&interval, 60.0))
                } else {
                    Py::None
                },
            ),
            ("fetching", st.fetching.clone().map_or(Py::None, Py::Dict)),
            ("waiting", int(st.waiting.len() as i64)),
            (
                "waiting_files",
                Py::List(st.waiting.iter().take(20).map(s).collect()),
            ),
            ("fetch_failed", Py::List(failed)),
            ("remote", Py::Dict(remote)),
        ]);
        if !st.left_kinds.is_empty() {
            let left = st.left_kinds.iter().fold(Dict::new(), |mut acc, (k, v)| {
                let mut row = Dict::new();
                for (kind, n) in v {
                    row.insert(s(kind), int(*n));
                }
                acc.insert(s(k), Py::Dict(row));
                acc
            });
            out.insert(s("left_kinds"), Py::Dict(left));
        }
        out
    }

    /// Each remote folder: when it was listed and will be again, what it has, what its rules left out.
    pub fn remote_view(&self) -> Dict {
        let st = self.st();
        let mut out = Dict::new();
        for (path, l) in &st.remote_state {
            let skipped = Py::Dict(l.skipped.clone());
            out.insert(
                s(path),
                Py::Dict(d(vec![
                    (
                        "listed",
                        if l.listed != 0.0 {
                            Py::Float(l.listed)
                        } else {
                            Py::None
                        },
                    ),
                    ("listing", l.listing.map_or(Py::None, Py::Float)),
                    ("files", int(l.rows.len() as i64)),
                    ("seen", int(l.seen)),
                    ("skipped", skipped),
                    ("error", s(&l.error)),
                    (
                        "next",
                        if l.listed != 0.0 {
                            Py::Float(l.listed + if l.poll != 0.0 { l.poll } else { 300.0 })
                        } else {
                            Py::None
                        },
                    ),
                ])),
            );
        }
        out
    }

    /// The file a failed run's log tells about.
    pub fn file_log(&self, file: &str) -> Option<String> {
        self.st().file_logs.get(file).cloned()
    }

    /// The last run's progress over time (the charts).
    pub fn series(&self) -> (Vec<Py>, Vec<Py>) {
        let st = self.st();
        (st.series.clone(), st.last_series.clone())
    }
}

fn remote_info(st: &State, uri: &str) -> Option<RemoteFile> {
    if let Some(r) = st.remote_files.get(uri) {
        return Some(r.clone());
    }
    for l in st.remote_state.values() {
        if let Some((size, modified)) = l.rows.get(uri) {
            return Some(RemoteFile {
                size: Some(*size),
                modified: *modified,
                back: true,
            });
        }
    }
    None
}

/// `x in nodes` of a JSON value: membership of a list, a key of a dict, a substring of text.
/// Who speaks where, and the voice rules, in one line: it changes when a voice is named, merged or
/// assigned, or a collection's voice rule changes - when a file a run skipped may be wanted again.
fn voices_stamp(store: &Store) -> Result<String> {
    let row = db::all(
        store,
        "SELECT (SELECT COUNT(*) FROM voices) AS v, (SELECT MAX(updated) FROM voices) AS vu, \
         (SELECT COUNT(*) FROM voices WHERE auto = 0) AS named, \
         (SELECT COUNT(*) FROM speakers WHERE voice_id IS NOT NULL) AS sp, \
         (SELECT group_concat(id || ':' || voice_policy, ';') FROM collections WHERE voice_policy IS NOT NULL) AS rules",
        &[],
    )?;
    Ok(row
        .first()
        .map(|r| {
            ["v", "vu", "named", "sp", "rules"]
                .iter()
                .map(|k| at(r, k).to_str())
                .collect::<Vec<_>>()
                .join("|")
        })
        .unwrap_or_default())
}

fn in_py(v: &Py, x: &str) -> bool {
    match v {
        Py::Str(t) => t.contains(x),
        Py::Dict(m) => m.get_str(x).is_some(),
        Py::List(items) | Py::Tuple(items) => items.iter().any(|i| *i == s(x)),
        _ => false,
    }
}

fn like_escape(t: &str) -> String {
    t.replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}

fn strerror(e: &std::io::Error) -> String {
    let text = e.to_string();
    match text.rfind(" (os error ") {
        Some(i) => text[..i].to_string(),
        None => text,
    }
}

fn token() -> String {
    let mut b = [0u8; 6];
    let _ = getrandom::fill(&mut b);
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// `shlex.split(text)`.
pub fn shlex_split(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut have = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                have = true;
                for q in chars.by_ref() {
                    if q == '\'' {
                        break;
                    }
                    cur.push(q);
                }
            }
            '"' => {
                have = true;
                while let Some(q) = chars.next() {
                    match q {
                        '"' => break,
                        '\\' if matches!(chars.peek(), Some('"' | '\\' | '$' | '`' | '\n')) => {
                            if let Some(n) = chars.next() {
                                cur.push(n);
                            }
                        }
                        _ => cur.push(q),
                    }
                }
            }
            '\\' => {
                have = true;
                if let Some(n) = chars.next() {
                    cur.push(n);
                }
            }
            c if c.is_whitespace() => {
                if have {
                    out.push(std::mem::take(&mut cur));
                    have = false;
                }
            }
            c => {
                have = true;
                cur.push(c);
            }
        }
    }
    if have {
        out.push(cur);
    }
    out
}

/// The newest `keep` run logs stay.
fn prune(folder: &Path, keep: usize) {
    let mut logs: Vec<(f64, PathBuf)> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .map(|n| n.to_string_lossy().to_string())
                .is_some_and(|n| n.starts_with("watch-") && n.ends_with(".log"))
        })
        .filter_map(|p| {
            std::fs::metadata(&p)
                .ok()
                .map(|m| (fusion_reads::select::mtime(&m), p))
        })
        .collect();
    logs.sort_by(|a, b| b.0.total_cmp(&a.0));
    for (_, old) in logs.into_iter().skip(keep) {
        let _ = std::fs::remove_file(old);
    }
}

/// How long a file still waits, in seconds; none once it hasn't changed for `settle`. `since`: from when it's known as it is.
/// A date later than now (a camera's clock set ahead) says nothing about when it was written, so then only `since` counts:
/// the file would otherwise stay out until that day.
fn still_settling(since: f64, now: f64, written: f64, settle: f64) -> Option<f64> {
    let mut left = settle - (now - since);
    if written <= now {
        left = left.max(settle - (now - written));
    }
    (left > 0.0).then_some(left)
}

/// `prep.py`'s presets: the before-transcribing options each fills in.
const PREP_PRESETS: [(&str, &[(&str, &str)]); 5] = [
    (
        "standard",
        &[
            ("prepare", "true"),
            ("denoise", "light"),
            ("enhance", "off"),
            ("level", "auto"),
            ("silence", "auto"),
            ("vad", "true"),
            ("vad_threshold", "0.5"),
        ],
    ),
    (
        "quiet",
        &[
            ("enhance", "gtcrn"),
            ("level", "strong"),
            ("silence", "gentle"),
            ("vad_threshold", "0.4"),
        ],
    ),
    (
        "whispers",
        &[
            ("enhance", "gtcrn"),
            ("level", "whisper"),
            ("silence", "gentle"),
            ("vad_threshold", "0.3"),
        ],
    ),
    ("noisy", &[("enhance", "auto"), ("level", "normal")]),
    ("as_recorded", &[("prepare", "false"), ("enhance", "off")]),
];
const PREP_KEYS: [&str; 8] = [
    "prepare",
    "denoise",
    "enhance",
    "denoiser",
    "level",
    "silence",
    "vad",
    "vad_threshold",
];

/// `Watcher.prep_for(f)` (`prep.flags`): a folder's before-transcribing options as a run's flags (none
/// for an empty set, or one that doesn't check out: the settings' own then).
fn prep_for(f: &Dict) -> Vec<String> {
    let o = opts(f);
    let Some(Py::Dict(prep)) = o.get_str("prep") else {
        return Vec::new();
    };
    prep_flags(prep).unwrap_or_default()
}

fn prep_flags(prep: &Dict) -> Option<Vec<String>> {
    let mut vals: IndexMap<&str, String> = IndexMap::new();
    let preset = prep
        .get_str("preset")
        .map(|v| v.to_str().trim().to_lowercase())
        .unwrap_or_default();
    if !preset.is_empty() {
        match PREP_PRESETS.iter().find(|(n, _)| *n == preset) {
            Some((_, values)) => {
                for (k, v) in values.iter() {
                    vals.insert(k, (*v).to_string());
                }
            }
            None if preset == "custom" => {}
            None => return None,
        }
    }
    for k in PREP_KEYS {
        let Some(v) = prep.get_str(k) else {
            continue;
        };
        if matches!(v, Py::None) || (matches!(v, Py::Str(_)) && v.to_str().is_empty()) {
            continue;
        }
        let text = match k {
            "prepare" | "vad" => if v.truthy() { "true" } else { "false" }.to_string(),
            "vad_threshold" => {
                let x = fusion_reads::py::py_float(v).ok()?;
                if !(0.05..=0.95).contains(&x) {
                    return None;
                }
                format!("{}", (x * 1000.0).round() / 1000.0)
            }
            "enhance" => v.to_str().trim().to_string(),
            _ => {
                let t = v.to_str().trim().to_lowercase();
                let ok: &[&str] = match k {
                    "denoise" => &["light", "off"],
                    "denoiser" => &["gtcrn", "isolate"],
                    "level" => &["auto", "normal", "strong", "whisper", "off"],
                    _ => &["auto", "normal", "gentle", "off"],
                };
                if !ok.contains(&t.as_str()) {
                    return None;
                }
                t
            }
        };
        vals.insert(k, text);
    }
    let mut out = Vec::new();
    for k in PREP_KEYS {
        let Some(v) = vals.get(k) else {
            continue;
        };
        let flag = format!("--{}", k.replace('_', "-"));
        if k == "prepare" || k == "vad" {
            out.push(if v == "true" {
                flag
            } else {
                format!("--no-{}", k.replace('_', "-"))
            });
        } else {
            out.push(flag);
            out.push(v.clone());
        }
    }
    Some(out)
}

/// How many folders down a remote watched folder is listed when its options don't say.
pub const DEFAULT_REMOTE_DEPTH: i64 = 8;

/// A remote folder's `max_depth` option, else [`DEFAULT_REMOTE_DEPTH`].
fn max_depth(f: &Dict) -> i64 {
    match get(&opts(f), "max_depth") {
        v if v.truthy() => py_int(v).max(1),
        _ => DEFAULT_REMOTE_DEPTH,
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_file_dated_later_than_now_waits_only_until_it_stays_as_it_is() {
        let (now, ahead) = (1_000_000.0, 1_000_000.0 + 9.0 * 3600.0);
        // seen just now, then 119 and 120 seconds ago
        assert_eq!(still_settling(now, now, ahead, 120.0), Some(120.0));
        assert_eq!(still_settling(now - 119.0, now, ahead, 120.0), Some(1.0));
        assert_eq!(still_settling(now - 120.0, now, ahead, 120.0), None);
        // any other: by its date as well
        assert_eq!(
            still_settling(now - 200.0, now, now - 20.0, 120.0),
            Some(100.0)
        );
        assert_eq!(still_settling(now - 200.0, now, now - 200.0, 120.0), None);
    }

    #[test]
    fn a_model_fusion_names_itself_is_one_a_run_can_use() {
        // what `large-v3` resolves to
        assert!(super::fetched_by_the_run(
            "/opt/app/runs/large-v3-clean/ggml/ggml-model-whisper-large-v3-roman-urdu-v2-q5_0.bin"
        ));
        assert!(super::fetched_by_the_run("/opt/app/light"));
        assert!(super::fetched_by_the_run("hf:someone/whisper"));
        assert!(!super::fetched_by_the_run("/models/my-own.bin"));
    }

    #[test]
    fn a_recording_put_off_has_not_ended() {
        let said = |kind: &str| d(vec![("kind", s(kind))]);
        assert!(!ended(&said("deferred")));
        assert!(ended(&said("ok")) && ended(&said("failed")) && ended(&Dict::new()));
    }

    #[test]
    fn folder_options_as_flags() {
        let mut prep = Dict::new();
        prep.insert(s("preset"), s("whispers"));
        prep.insert(s("vad_threshold"), Py::Float(0.35));
        assert_eq!(
            prep_flags(&prep).unwrap_or_default(),
            [
                "--enhance",
                "gtcrn",
                "--level",
                "whisper",
                "--silence",
                "gentle",
                "--vad-threshold",
                "0.35"
            ]
        );
        let mut bad = Dict::new();
        bad.insert(s("level"), s("loud"));
        assert!(prep_flags(&bad).is_none());
        let mut raw = Dict::new();
        raw.insert(s("preset"), s("as_recorded"));
        assert_eq!(
            prep_flags(&raw).unwrap_or_default(),
            ["--no-prepare", "--enhance", "off"]
        );
    }

    use super::*;

    #[test]
    fn shell_words() {
        assert_eq!(
            shlex_split("--only-urdu  --x 'a b' \"c\\\"d\""),
            vec!["--only-urdu", "--x", "a b", "c\"d"]
        );
        assert_eq!(shlex_split(""), Vec::<String>::new());
    }

    #[test]
    fn depths_and_insides() {
        assert_eq!(depth("/a/b"), 3);
        assert_eq!(depth("gdrive:x/y"), 2);
        assert!(in_py(&Py::List(vec![s("A")]), "A"));
        assert!(!in_py(&Py::List(vec![s("AB")]), "A"));
    }
}
