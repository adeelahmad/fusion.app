//! The local storage limit (unit ST, ADR-039): the most room Fusion's own files may take on this computer, not
//! counting the databases, the search indexes, the models or the programs.
//!
//! What counts, in the parts below, each with what may be done to make room:
//! - the mirror (remote recordings fetched to transcribe or play) and the streaming cache (while no `rclone serve`
//!   has it open): dropped, least recently used first, and fetched again from their remote when needed;
//! - derived and made files, and the big files (1 MB and up) of datasets' exports and fine-tuning (models, adapters,
//!   runs): with a default store set and offloading on, copied there (rclone checks each copy) and dropped here,
//!   least recently used first. Each leaves `.<name>.remote` beside it, which says where; it's fetched back when it's
//!   read (`bring_back`, `ensure`). The whisper model the settings name and the adapter and speech model in use stay;
//! - the node inbox (recordings other nodes sent): the same, but only recordings the catalogue has transcribed. One that
//!   already has the same copy in the default store isn't copied again.
//!
//! The limit and the switch are in `<home>/storage.json` (`local_gb`, 0 or missing: no limit; `offload`, default
//! true; `total_gb`, the limit on everything together: [`whole`]; `pinned`, memo keys and datasets/ or tune/ folders never offloaded), set from Storage › Local storage. With no file nothing changes.
//! When room can't be made, [`check`] says so plainly and new work stops there: a run takes no more files, the
//! watcher leaves recordings for later, a flow's step that writes files fails.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant, SystemTime};

use fusion_config::{PyError, Result};
use pycompat::Py;
use serde_json::{Value, json};

use crate::py::{dict, float, int, s};
use crate::storage as ST;

pub mod features;
pub mod leftovers;
pub mod whole;

pub const FILE: &str = "storage.json";
/// Where offloaded files go below the default store.
pub const PREFIX: &str = ".fusion/offload";
/// Files used this recently are never dropped (a run or a player has them).
const IN_USE: Duration = Duration::from_secs(600);
const GB: f64 = 1024.0 * 1024.0 * 1024.0;

/// What `storage.json` holds.
#[derive(Debug, Clone, PartialEq)]
pub struct Limit {
    /// GB; 0: no limit.
    pub local_gb: f64,
    /// GB everything together may take ([`whole`]); 0: no limit.
    pub total_gb: f64,
    /// Offload derived and made files to the default store when room is needed.
    pub offload: bool,
    /// Memo keys whose files stay here.
    pub pinned: Vec<String>,
}

impl Default for Limit {
    fn default() -> Limit {
        Limit {
            local_gb: 0.0,
            total_gb: 0.0,
            offload: true,
            pinned: Vec::new(),
        }
    }
}

impl Limit {
    pub fn bytes(&self) -> Option<u64> {
        (self.local_gb > 0.0).then_some((self.local_gb * GB) as u64)
    }

    /// The limit on everything together.
    pub fn total(&self) -> Option<u64> {
        (self.total_gb > 0.0).then_some((self.total_gb * GB) as u64)
    }

    pub fn to_json(&self) -> Value {
        json!({"local_gb": self.local_gb, "total_gb": self.total_gb, "offload": self.offload, "pinned": self.pinned})
    }
}

fn value_error(m: impl Into<String>) -> PyError {
    PyError::new("ValueError", m.into())
}

fn os_error(e: &std::io::Error, p: &Path) -> PyError {
    fusion_config::path::os_error(e, &p.to_string_lossy())
}

/// The limit as set (the default when there's no file or it can't be read).
pub fn load(home: &Path) -> Limit {
    let Ok(text) = std::fs::read_to_string(home.join(FILE)) else {
        return Limit::default();
    };
    let Ok(v) = serde_json::from_str::<Value>(&text) else {
        return Limit::default();
    };
    let d = Limit::default();
    let gb = |k: &str| {
        v.get(k)
            .and_then(Value::as_f64)
            .filter(|g| g.is_finite() && *g >= 0.0)
            .unwrap_or(0.0)
    };
    Limit {
        local_gb: gb("local_gb"),
        total_gb: gb("total_gb"),
        offload: v
            .get("offload")
            .and_then(Value::as_bool)
            .unwrap_or(d.offload),
        pinned: v
            .get("pinned")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default(),
    }
}

/// What can be pinned: a memo key (a derived or made folder), or a folder below the home in datasets/ or tune/
/// (`datasets/<slug>/v<N>`, `tune/speech/models/<name>`...), as `items` names them.
pub fn pin_of(k: &str) -> Result<String> {
    let k = k.trim().trim_end_matches('/');
    if is_memo(&k.to_lowercase()) {
        return Ok(k.to_lowercase());
    }
    let p = Path::new(k);
    let plain = !k.is_empty()
        && p.components()
            .all(|c| matches!(c, std::path::Component::Normal(_)))
        && (k.starts_with("datasets/") || k.starts_with("tune/"));
    if plain {
        Ok(k.to_string())
    } else {
        Err(value_error(format!(
            "pinned: {k:?} isn't a memo key (64 hex digits) or a folder in datasets/ or tune/"
        )))
    }
}

fn is_memo(k: &str) -> bool {
    k.len() == 64
        && k.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// The settings changed by `patch` (`local_gb`, `offload`, `pinned`), checked, written (a temporary file renamed
/// into place) and returned.
pub fn save(home: &Path, patch: &Value) -> Result<Limit> {
    let mut l = load(home);
    for (k, to) in [("local_gb", &mut l.local_gb), ("total_gb", &mut l.total_gb)] {
        let Some(g) = patch.get(k) else { continue };
        let g = match g {
            Value::Null => 0.0,
            v => v
                .as_f64()
                .ok_or_else(|| value_error(format!("{k}: a number of GB (0: no limit)")))?,
        };
        if !g.is_finite() || g < 0.0 {
            return Err(value_error(format!("{k}: 0 (no limit) or more")));
        }
        *to = g;
    }
    if let Some(o) = patch.get("offload") {
        l.offload = o
            .as_bool()
            .ok_or_else(|| value_error("offload: true or false"))?;
    }
    if let Some(p) = patch.get("pinned") {
        let a = p
            .as_array()
            .ok_or_else(|| value_error("pinned: a list of items (memo keys or folders)"))?;
        let mut keys = Vec::new();
        for k in a {
            let k = pin_of(k.as_str().unwrap_or_default())?;
            if !keys.contains(&k) {
                keys.push(k);
            }
        }
        l.pinned = keys;
    }
    std::fs::create_dir_all(home).map_err(|e| os_error(&e, home))?;
    let path = home.join(FILE);
    let tmp = home.join(format!(".{FILE}.{}.tmp", std::process::id()));
    let text = serde_json::to_string_pretty(&l.to_json()).unwrap_or_default();
    if let Err(e) = std::fs::write(&tmp, text + "\n").and_then(|()| std::fs::rename(&tmp, &path)) {
        let _ = std::fs::remove_file(&tmp);
        return Err(os_error(&e, &path));
    }
    forget();
    Ok(l)
}

// --------------------------------------------------------------------------- the parts

/// What may be done to a part's files to make room.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum How {
    /// Dropped: its remote still has it.
    Drop,
    /// Copied to the default store, then dropped; fetched back when read.
    Offload,
}

impl How {
    fn name(self) -> &'static str {
        match self {
            How::Drop => "cache",
            How::Offload => "offload",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Part {
    pub name: &'static str,
    pub label: &'static str,
    pub dir: PathBuf,
    pub how: How,
    /// Smaller files stay (a part's lists and settings, which its pages read).
    pub min_size: u64,
}

/// flows.json's `<key>` folder (`~` expanded, relative to the home), else `<home>/<default>`.
fn flows_dir(c: &ST::Ctx, key: &str, default: &str) -> PathBuf {
    let set = std::fs::read_to_string(c.home.join("flows.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v.get(key).and_then(Value::as_str).map(str::to_string))
        .filter(|d| !d.trim().is_empty());
    match set {
        Some(d) => {
            let p = PathBuf::from(fusion_config::path::expanduser(d.trim(), c.env));
            if p.is_absolute() { p } else { c.home.join(p) }
        }
        None => c.home.join(default),
    }
}

/// The node inbox (other nodes' recordings sent here): node_inbox, else ~/pytts-inbox.
fn inbox(c: &ST::Ctx) -> PathBuf {
    let v = c.cfg.get("node_inbox");
    let raw = if v.truthy() {
        v.to_str()
    } else {
        "~/pytts-inbox".into()
    };
    PathBuf::from(fusion_config::path::expanduser(&raw, c.env))
}

/// The parts that count, in the order room is made from them.
pub fn parts(c: &ST::Ctx) -> Vec<Part> {
    let part = |name, label, dir, how, min_size| Part {
        name,
        label,
        dir,
        how,
        min_size,
    };
    vec![
        part(
            "mirror",
            "Mirror (remote recordings fetched here)",
            ST::mirror_dir(c),
            How::Drop,
            0,
        ),
        part(
            "stream",
            "Streaming cache",
            ST::vfs_dir(c.home),
            How::Drop,
            0,
        ),
        part(
            "derived",
            "Derived files (frames, thumbnails, pages)",
            flows_dir(c, "derived_dir", "derived"),
            How::Offload,
            0,
        ),
        part(
            "made",
            "Made things",
            flows_dir(c, "made_dir", "made"),
            How::Offload,
            0,
        ),
        part(
            "tune",
            "Fine-tuning (models, adapters, runs)",
            c.home.join("tune"),
            How::Offload,
            BIG,
        ),
        part(
            "datasets",
            "Datasets (exports)",
            c.home.join("datasets"),
            How::Offload,
            BIG,
        ),
        part("inbox", "Node inbox", inbox(c), How::Offload, 0),
    ]
}

/// Files in datasets/ and tune/ smaller than this stay here.
const BIG: u64 = 1024 * 1024;

/// What's in use and never moved: the whisper model the settings name, the embedding adapter and the speech model
/// in use (tune/active.json, tune/speech/active.json).
fn in_use(c: &ST::Ctx) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let model = crate::py::str_or_empty(c.cfg.get("model"));
    if !model.trim().is_empty() {
        let set = fusion_config::path::expanduser(model.trim(), c.env);
        // the default model's downloaded copy, where that's what is used
        out.extend(fusion_config::speech_model::here(
            &set,
            &fusion_config::speech_model::cache_dir(),
        ));
        out.push(PathBuf::from(set));
    }
    let tune = c.home.join("tune");
    let read = |p: PathBuf, k: &str| -> Option<String> {
        let v: Value = serde_json::from_str(&std::fs::read_to_string(p).ok()?).ok()?;
        v.get(k)?.as_str().map(str::to_string)
    };
    if let Some(a) = read(tune.join("active.json"), "adapter").filter(|a| !a.is_empty()) {
        out.push(tune.join("adapters").join(a));
    }
    if let Some(m) = read(tune.join("speech").join("active.json"), "name").filter(|a| !a.is_empty())
    {
        out.push(tune.join("speech").join("models").join(m));
    }
    out
}

/// Pinned: its memo folder is, or it's below a pinned folder.
fn is_pinned(home: &Path, pins: &[String], p: &Path) -> bool {
    let memo = memo_of(p);
    pins.iter().any(|k| {
        if is_memo(k) {
            memo.as_deref() == Some(k.as_str())
        } else {
            p.starts_with(home.join(k))
        }
    })
}

struct File {
    path: PathBuf,
    size: u64,
    used: SystemTime,
}

fn walk(dir: &Path, out: &mut Vec<File>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let Ok(t) = e.file_type() else { continue };
        let p = e.path();
        if t.is_dir() {
            walk(&p, out);
        } else if t.is_file()
            && let Ok(m) = e.metadata()
        {
            let used = match (m.accessed(), m.modified()) {
                (Ok(a), Ok(w)) => a.max(w),
                (Ok(a), Err(_)) => a,
                (Err(_), Ok(w)) => w,
                _ => SystemTime::UNIX_EPOCH,
            };
            out.push(File {
                path: p,
                size: m.len(),
                used,
            });
        }
    }
}

fn files(dir: &Path) -> Vec<File> {
    let mut out = Vec::new();
    walk(dir, &mut out);
    out
}

/// Sizes are walked at most this often (each write point asks).
const FRESH: Duration = Duration::from_secs(30);

type Sizes = Vec<(PathBuf, u64)>;

static SIZES: LazyLock<Mutex<Option<(Instant, PathBuf, Sizes)>>> =
    LazyLock::new(|| Mutex::new(None));

/// Forget the sizes walked (after files were dropped or fetched).
pub fn forget() {
    if let Ok(mut g) = SIZES.lock() {
        *g = None;
    }
    whole::forget();
    features::forget();
}

/// Each part's bytes (folders shared by two parts are counted once).
fn sizes(c: &ST::Ctx, ps: &[Part]) -> Sizes {
    if let Ok(g) = SIZES.lock()
        && let Some((at, home, v)) = g.as_ref()
        && at.elapsed() < FRESH
        && home == c.home
        && v.len() == ps.len()
        && v.iter().zip(ps).all(|(a, b)| a.0 == b.dir)
    {
        return v.clone();
    }
    let mut seen: HashSet<PathBuf> = HashSet::new();
    let v: Sizes = ps
        .iter()
        .map(|p| {
            let key = p.dir.canonicalize().unwrap_or_else(|_| p.dir.clone());
            let n = if seen.insert(key) {
                files(&p.dir).iter().map(|f| f.size).sum()
            } else {
                0
            };
            (p.dir.clone(), n)
        })
        .collect();
    if let Ok(mut g) = SIZES.lock() {
        *g = Some((Instant::now(), c.home.to_path_buf(), v.clone()));
    }
    v
}

/// The default store, when one is set and offloading may use it.
fn store(c: &ST::Ctx, l: &Limit) -> Option<String> {
    if !l.offload {
        return None;
    }
    let st = crate::py::str_or_empty(c.cfg.get("archive_store"));
    let st = st.trim();
    ST::is_remote(st, None).then(|| st.to_string())
}

fn gb(n: u64) -> String {
    format!("{:.1} GB", n as f64 / GB)
}

/// `GET /api/storage/local`: the limit, what's used, by part.
pub fn usage(c: &ST::Ctx) -> Py {
    let l = load(c.home);
    let ps = parts(c);
    let sz = sizes(c, &ps);
    let used: u64 = sz.iter().map(|x| x.1).sum();
    let store = store(c, &l);
    let rows: Vec<Py> = ps
        .iter()
        .zip(&sz)
        .map(|(p, (_, n))| {
            dict([
                ("name", s(p.name)),
                ("label", s(p.label)),
                ("dir", s(p.dir.to_string_lossy())),
                ("bytes", int(*n as i64)),
                (
                    "how",
                    s(match p.how {
                        How::Offload if store.is_none() => "kept",
                        h => h.name(),
                    }),
                ),
            ])
        })
        .collect();
    let limit = l.bytes();
    dict([
        ("local_gb", float(l.local_gb)),
        ("offload", Py::Bool(l.offload)),
        (
            "pinned",
            Py::List(l.pinned.iter().map(|k| s(k.as_str())).collect()),
        ),
        ("limit", limit.map_or(Py::None, |b| int(b as i64))),
        ("used", int(used as i64)),
        ("full", Py::Bool(limit.is_some_and(|b| used >= b))),
        ("store", store.map_or(Py::None, s)),
        ("parts", Py::List(rows)),
        ("total", whole::to_py(c)),
    ])
}

// --------------------------------------------------------------------------- making room

/// What making room did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Room {
    pub dropped: u64,
    pub offloaded: u64,
    pub freed: u64,
    pub used: u64,
    pub limit: Option<u64>,
}

impl Room {
    pub fn to_py(&self) -> Py {
        dict([
            ("dropped", int(self.dropped as i64)),
            ("offloaded", int(self.offloaded as i64)),
            ("freed", int(self.freed as i64)),
            ("used", int(self.used as i64)),
            ("limit", self.limit.map_or(Py::None, |b| int(b as i64))),
        ])
    }
}

fn sidecar(p: &Path) -> Option<PathBuf> {
    let name = p.file_name()?.to_string_lossy().to_string();
    Some(p.with_file_name(format!(".{name}.remote")))
}

fn is_ours(p: &Path) -> bool {
    p.file_name()
        .map(|n| n.to_string_lossy().starts_with('.'))
        .unwrap_or(true)
}

fn mtime(p: &Path) -> i64 {
    std::fs::metadata(p)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs() as i64)
}

/// The memo key a derived file's folder is named for (`<fan>/<memo>/<name>`), if it is one.
fn memo_of(p: &Path) -> Option<String> {
    let m = p.parent()?.file_name()?.to_string_lossy().to_string();
    is_memo(&m).then_some(m)
}

/// Where a file of a part goes in the store.
fn remote_for(store: &str, part: &str, root: &Path, p: &Path) -> Option<String> {
    let rel = p.strip_prefix(root).ok()?;
    let rel: Vec<String> = rel
        .components()
        .map(|c| c.as_os_str().to_string_lossy().to_string())
        .collect();
    Some(under(store, &format!("{PREFIX}/{part}/{}", rel.join("/"))))
}

/// `rel` below the store.
fn under(store: &str, rel: &str) -> String {
    if store.ends_with(':') || store.ends_with('/') {
        format!("{store}{rel}")
    } else {
        format!("{store}/{rel}")
    }
}

/// The inbox's recordings that may move: transcribed (one still waiting must be here for its run), each with the copy
/// the default store already has of it, if it has one. Empty when the catalogue can't be read: nothing moves then.
fn heard(c: &ST::Ctx, store: &str) -> HashMap<PathBuf, Option<(String, u64)>> {
    let db = c.cfg.get("db").to_str();
    if !Path::new(&fusion_config::path::expanduser(&db, c.env)).is_file() {
        return HashMap::new();
    }
    let rows = fusion_catalogue::Store::new(&db).and_then(fusion_catalogue::Store::open).and_then(|st| {
        crate::db::all(
            &st,
            "SELECT m.path, c.path AS copy, c.size FROM media m JOIN results r ON r.media_id = m.id AND \
             r.kind = 'ok' LEFT JOIN copies c ON c.media_id = m.id AND c.store = ? AND c.error IS NULL",
            &[s(store)],
        )
    });
    match rows {
        Ok(rows) => rows
            .iter()
            .map(|r| {
                let at = |k: &str| crate::db::at(r, k);
                let copy = match (at("copy"), crate::db::i(at("size"))) {
                    (Py::Str(p), Some(n)) if n > 0 => Some((p.clone(), n as u64)),
                    _ => None,
                };
                (PathBuf::from(at("path").to_str()), copy)
            })
            .collect(),
        Err(e) => {
            crate::logs::warning(&format!("storage: the inbox stays here: {}", e.message));
            HashMap::new()
        }
    }
}

/// Whether the store has a file of this size there now.
fn stored(c: &ST::Ctx, remote: &str, size: u64) -> bool {
    ST::run(
        c,
        &["lsjson", "--stat", remote],
        300.0,
        true,
        Some("offload"),
    )
    .ok()
    .and_then(|r| serde_json::from_str::<Value>(r.stdout.trim()).ok())
    .and_then(|v| v.get("Size")?.as_u64())
        == Some(size)
}

/// What `.<name>.remote` says: where the copy is, and the size and time of the file it is a copy of.
fn read_sidecar(p: &Path) -> Option<(String, u64, i64)> {
    let v: Value = serde_json::from_str(&std::fs::read_to_string(sidecar(p)?).ok()?).ok()?;
    Some((
        v.get("remote")?.as_str()?.to_string(),
        v.get("size")?.as_u64()?,
        v.get("mtime")?.as_i64()?,
    ))
}

fn write_sidecar(p: &Path, remote: &str, size: u64, mtime: i64) -> Result<()> {
    let side = sidecar(p).ok_or_else(|| value_error("no file name"))?;
    let text = json!({"remote": remote, "size": size, "mtime": mtime}).to_string();
    std::fs::write(&side, text).map_err(|e| os_error(&e, &side))
}

/// One file copied to the store (unless the copy there is of this very file) and dropped here. `copy`: a copy of it
/// the store may have already, with its size.
fn offload_one(
    c: &ST::Ctx,
    store: &str,
    part: &Part,
    f: &File,
    copy: Option<&(String, u64)>,
) -> Result<()> {
    let remote = remote_for(store, part.name, &part.dir, &f.path)
        .ok_or_else(|| value_error("not in its part"))?;
    let t = mtime(&f.path);
    let same =
        read_sidecar(&f.path).is_some_and(|(r, sz, mt)| r == remote && sz == f.size && mt == t);
    if let Some((there, size)) = copy
        && *size == f.size
        && stored(c, there, f.size)
    {
        write_sidecar(&f.path, there, f.size, t)?;
    } else if !same {
        leftovers::note(c.home, &remote)?;
        ST::run(
            c,
            &["copyto", &f.path.to_string_lossy(), &remote],
            24.0 * 3600.0,
            true,
            Some("offload"),
        )?;
        write_sidecar(&f.path, &remote, f.size, t)?;
    }
    std::fs::remove_file(&f.path).map_err(|e| os_error(&e, &f.path))
}

fn limit_error(used: u64, limit: u64, need: u64, why: &str) -> PyError {
    PyError::new(
        "StorageFull",
        format!(
            "Local storage is full: {} used of the {} limit{}. Fusion has stopped taking in new work. {why}",
            gb(used),
            gb(limit),
            if need > 0 {
                format!(", and {} more is needed", gb(need))
            } else {
                String::new()
            }
        ),
    )
}

/// Room for `need` more bytes within the limit: the mirror's least recently used recordings dropped, then (with a
/// default store and offloading on) derived and made files offloaded, least recently used first. Files in `keep`,
/// pinned memo folders and files used in the last ten minutes stay. Err (StorageFull) when that's still not
/// enough; Ok with nothing done when there's no limit.
pub fn make_room(c: &ST::Ctx, need: u64, keep: &[PathBuf]) -> Result<Room> {
    let l = load(c.home);
    let (own, total) = (l.bytes(), l.total());
    if own.is_none() && total.is_none() {
        return Ok(Room::default());
    }
    let ps = parts(c);
    let mut used: u64 = if own.is_some() {
        sizes(c, &ps).iter().map(|x| x.1).sum()
    } else {
        0
    };
    let mut all = if total.is_some() { whole::used(c) } else { 0 };
    let fits = |used: u64, all: u64| {
        own.is_none_or(|b| used + need <= b) && total.is_none_or(|b| all + need <= b)
    };
    // (what a page says was used: against the limit that's set, Fusion's own files' when both are)
    let mut room = Room {
        used: if own.is_some() { used } else { all },
        limit: own.or(total),
        ..Room::default()
    };
    if fits(used, all) {
        return Ok(room);
    }
    if let Some(b) = total
        && all + need > b
    {
        let (n, freed) = whole::drop_working_copies(c, all + need - b);
        all = all.saturating_sub(freed);
        room.dropped += n;
        room.freed += freed;
    }
    let store = store(c, &l);
    let busy = in_use(c);
    let keep: HashSet<&Path> = keep.iter().map(PathBuf::as_path).collect();
    let now = SystemTime::now();
    let mut failed = String::new();
    'parts: for part in &ps {
        let how = match part.how {
            How::Offload if store.is_none() => continue,
            // (rclone serve has it open: rclone holds it within its own size meanwhile)
            How::Drop if part.name == "stream" && ST::serving() => continue,
            h => h,
        };
        let heard = if part.name == "inbox" {
            heard(c, store.as_deref().unwrap_or_default())
        } else {
            HashMap::new()
        };
        // (the catalogue has a watched folder's real path)
        let real = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
        let mut fs: Vec<File> = files(&part.dir)
            .into_iter()
            .filter(|f| {
                !is_ours(&f.path)
                    && f.size >= part.min_size
                    && !keep.contains(f.path.as_path())
                    && now.duration_since(f.used).is_ok_and(|age| age >= IN_USE)
                    && !is_pinned(c.home, &l.pinned, &f.path)
                    && !busy.iter().any(|b| f.path.starts_with(b))
                    && (part.name != "inbox" || heard.contains_key(&real(&f.path)))
            })
            .collect();
        fs.sort_by(|a, b| a.used.cmp(&b.used).then(b.size.cmp(&a.size)));
        for f in fs {
            if fits(used, all) {
                break 'parts;
            }
            // (its row is with the vault while that's locked. Asked only here: looking into a file counts as using it)
            if fusion_crypt::door::in_vault(&f.path) {
                continue;
            }
            let done = match how {
                How::Drop => std::fs::remove_file(&f.path).map_err(|e| os_error(&e, &f.path)),
                _ => offload_one(
                    c,
                    store.as_deref().unwrap_or_default(),
                    part,
                    &f,
                    heard.get(&real(&f.path)).and_then(Option::as_ref),
                ),
            };
            match done {
                Ok(()) => {
                    used = used.saturating_sub(f.size);
                    all = all.saturating_sub(f.size);
                    room.freed += f.size;
                    if how == How::Drop {
                        room.dropped += 1;
                    } else {
                        room.offloaded += 1;
                    }
                }
                Err(e) => {
                    failed = format!("Copying to the default store failed: {}", e.message);
                    if how == How::Offload {
                        break 'parts; // (the store is down: don't try every file)
                    }
                }
            }
        }
    }
    if room.freed > 0 {
        forget();
        crate::logs::info(&format!(
            "storage: made room: {} dropped, {} offloaded, {} freed; {} of {} used",
            room.dropped,
            room.offloaded,
            gb(room.freed),
            gb(if own.is_some() { used } else { all }),
            gb(room.limit.unwrap_or_default())
        ));
    }
    room.used = if own.is_some() { used } else { all };
    if fits(used, all) {
        return Ok(room);
    }
    if let Some(b) = total
        && all + need > b
    {
        let why = if failed.is_empty() {
            String::new()
        } else {
            format!("{failed}. ")
        };
        return Err(whole::full(c, all, b, need, &why));
    }
    let limit = own.unwrap_or_default();
    let why = if !failed.is_empty() {
        format!(
            "{failed}. Check the store under Storage, or raise the limit under Storage › Local storage."
        )
    } else if store.is_none() {
        "Raise the limit under Storage › Local storage, or set a default store there so older files move to it."
            .to_string()
    } else {
        "What's left is kept here (recordings not transcribed yet, the models in use, pinned or just-used files). Raise the limit under \
         Storage › Local storage, or unpin something there."
            .to_string()
    };
    Err(limit_error(used, limit, need, &why))
}

/// Ok when `need` more bytes fit within the limit (room made if it can be); the StorageFull error, which says
/// what to do, when not.
pub fn check(c: &ST::Ctx, need: u64) -> Result<()> {
    make_room(c, need, &[]).map(|_| ())
}

/// [`check`] with the API's settings and home: what a page, a phone or an import asks before it keeps something new.
pub fn check_api(api: &crate::api::Api, need: u64) -> Result<()> {
    let home = crate::api::home(api);
    if load(&home) == Limit::default() {
        return Ok(());
    }
    let cfg = api.cfg()?;
    check(
        &ST::Ctx {
            cfg: &cfg,
            env: &api.env,
            home: &home,
        },
        need,
    )
}

/// [`check`] for this process's home (FUSION_HOME, else the usual one): what a transcription run asks before it
/// starts and before each file.
pub fn check_here(cfg: &fusion_config::Settings, need: u64) -> Result<()> {
    let env = fusion_config::Env::process();
    let home = PathBuf::from(fusion_config::settings::PATHS.home.to_string());
    check(
        &ST::Ctx {
            cfg,
            env: &env,
            home: &home,
        },
        need,
    )
}

/// A file offloaded from here, fetched back (room made for it first): true when it was. False when it isn't one
/// (no `.<name>.remote` beside it) or it's here already.
pub fn bring_back(c: &ST::Ctx, path: &Path) -> Result<bool> {
    if path.is_file() {
        return Ok(false);
    }
    let Some((remote, size, _)) = read_sidecar(path) else {
        return Ok(false);
    };
    make_room(c, size, &[])?;
    ST::run(
        c,
        &["copyto", &remote, &path.to_string_lossy()],
        24.0 * 3600.0,
        true,
        Some("offload"),
    )?;
    let got = std::fs::metadata(path).map_err(|e| os_error(&e, path))?;
    if got.len() != size {
        let _ = std::fs::remove_file(path);
        return Err(value_error(format!(
            "the copy of {} in the default store is {} bytes, not {size}",
            path.display(),
            got.len()
        )));
    }
    // the sidecar now names this file's copy: offloading it again needs no upload
    write_sidecar(path, &remote, size, mtime(path))?;
    touch(path);
    forget();
    Ok(true)
}

/// Marked as just used (so it's the last to go).
pub fn touch(path: &Path) {
    if let Ok(f) = std::fs::File::options().write(true).open(path)
        && let Ok(m) = f.metadata()
        && let Ok(w) = m.modified()
    {
        let _ = f.set_times(
            std::fs::FileTimes::new()
                .set_accessed(SystemTime::now())
                .set_modified(w),
        );
    }
}

/// Every file offloaded from below `path` (a folder, or one file) fetched back, room made first: how many were.
/// What a page or a run calls before it opens a dataset's export or a fine-tuned model.
pub fn ensure(c: &ST::Ctx, path: &Path) -> Result<usize> {
    let mut back = 0;
    if path.is_dir() {
        let mut found = Vec::new();
        walk(path, &mut found);
        for f in found {
            let name = f
                .path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            if let Some(real) = name
                .strip_prefix('.')
                .and_then(|n| n.strip_suffix(".remote"))
                .filter(|n| !n.is_empty())
                && bring_back(c, &f.path.with_file_name(real))?
            {
                back += 1;
            }
        }
    } else if bring_back(c, path)? {
        back += 1;
    }
    Ok(back)
}

/// [`ensure`] with the API's settings and home (a page about to open a dataset's export or a model).
pub fn ensure_api(api: &crate::api::Api, path: &Path) -> Result<usize> {
    let cfg = api.cfg()?;
    let home = crate::api::home(api);
    ensure(
        &ST::Ctx {
            cfg: &cfg,
            env: &api.env,
            home: &home,
        },
        path,
    )
}

/// [`ensure`] for this process's home.
pub fn ensure_here(cfg: &fusion_config::Settings, path: &Path) -> Result<usize> {
    let env = fusion_config::Env::process();
    let home = PathBuf::from(fusion_config::settings::PATHS.home.to_string());
    ensure(
        &ST::Ctx {
            cfg,
            env: &env,
            home: &home,
        },
        path,
    )
}

/// An item that can be pinned: a derived or made memo folder, a dataset version's exports, a fine-tuned model, an
/// adapter or a training run.
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    /// What `pinned` holds for it: the memo key, or the folder below the home.
    pub id: String,
    pub part: &'static str,
    pub dir: PathBuf,
    /// Bytes here, and files moved to the store.
    pub bytes: u64,
    pub away: usize,
    pub used: SystemTime,
}

fn item_of(id: String, part: &'static str, dir: PathBuf) -> Item {
    let mut fs = Vec::new();
    walk(&dir, &mut fs);
    let mut it = Item {
        id,
        part,
        dir,
        bytes: 0,
        away: 0,
        used: SystemTime::UNIX_EPOCH,
    };
    for f in fs {
        let name = f
            .path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        if let Some(real) = name
            .strip_prefix('.')
            .and_then(|n| n.strip_suffix(".remote"))
        {
            if !f.path.with_file_name(real).exists() {
                it.away += 1;
            }
        } else {
            it.bytes += f.size;
            it.used = it.used.max(f.used);
        }
    }
    it
}

fn subdirs(d: &Path) -> Vec<(String, PathBuf)> {
    let mut out: Vec<(String, PathBuf)> = std::fs::read_dir(d)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| (e.file_name().to_string_lossy().to_string(), e.path()))
        .filter(|(n, _)| !n.starts_with('.'))
        .collect();
    out.sort();
    out
}

/// Every item that can be pinned, biggest first (`limit` of them).
pub fn items(c: &ST::Ctx, limit: usize) -> Vec<Item> {
    let mut out = Vec::new();
    for p in parts(c) {
        match p.name {
            "derived" | "made" => {
                for (_, fan) in subdirs(&p.dir) {
                    for (memo, d) in subdirs(&fan) {
                        if is_memo(&memo) {
                            out.push(item_of(memo, p.name, d));
                        }
                    }
                }
            }
            "datasets" => {
                for (slug, d) in subdirs(&p.dir) {
                    for (v, vd) in subdirs(&d) {
                        out.push(item_of(format!("datasets/{slug}/{v}"), p.name, vd));
                    }
                }
            }
            "tune" => {
                for sub in ["adapters", "speech/models", "speech/runs"] {
                    for (n, d) in subdirs(&p.dir.join(sub)) {
                        out.push(item_of(format!("tune/{sub}/{n}"), p.name, d));
                    }
                }
            }
            _ => {}
        }
    }
    out.retain(|i| i.bytes > 0 || i.away > 0);
    out.sort_by(|a, b| b.bytes.cmp(&a.bytes).then(a.id.cmp(&b.id)));
    out.truncate(limit);
    out
}

/// `GET /api/storage/local/items`: [`items`], each with whether it's pinned and in use; `label` names a memo key's
/// item when it can (its resource).
pub fn items_py(c: &ST::Ctx, limit: usize, label: &dyn Fn(&str) -> Option<String>) -> Py {
    let l = load(c.home);
    let busy = in_use(c);
    Py::List(
        items(c, limit)
            .into_iter()
            .map(|i| {
                let used = i
                    .used
                    .duration_since(SystemTime::UNIX_EPOCH)
                    .map_or(0.0, |d| d.as_secs_f64());
                dict([
                    ("id", s(i.id.as_str())),
                    ("part", s(i.part)),
                    ("label", label(&i.id).map_or(Py::None, s)),
                    ("bytes", int(i.bytes as i64)),
                    ("away", int(i.away as i64)),
                    ("used", float(used)),
                    ("pinned", Py::Bool(l.pinned.contains(&i.id))),
                    (
                        "in_use",
                        Py::Bool(
                            busy.iter()
                                .any(|b| b.starts_with(&i.dir) || i.dir.starts_with(b)),
                        ),
                    ),
                ])
            })
            .collect(),
    )
}

/// `PUT /api/storage/local/pin`: an item pinned (kept here, and fetched back now if it was moved) or unpinned.
pub fn pin(c: &ST::Ctx, id: &str, on: bool) -> Result<Limit> {
    let id = pin_of(id)?;
    let mut pins = load(c.home).pinned;
    pins.retain(|k| *k != id);
    if on {
        pins.push(id.clone());
    }
    let l = save(c.home, &json!({"pinned": pins}))?;
    if on {
        let dir = if is_memo(&id) {
            items(c, usize::MAX)
                .into_iter()
                .find(|i| i.id == id)
                .map(|i| i.dir)
        } else {
            Some(c.home.join(&id))
        };
        if let Some(d) = dir {
            ensure(c, &d)?;
        }
    }
    Ok(l)
}

/// The streaming cache's size for rclone. With no local limit: vfs_cache_gb. With one: what the limit leaves after
/// everything else counted here (at least a tenth of it), so whatever is played or opened stays cached until the
/// limit is reached, and then the least recently used goes.
pub fn stream_cap_gb(c: &ST::Ctx, set: f64) -> f64 {
    let l = load(c.home);
    let within = l.total().map(|b| {
        let others =
            whole::used(c).saturating_sub(files(&ST::vfs_dir(c.home)).iter().map(|f| f.size).sum());
        (b.saturating_sub(others) as f64 / GB).max(b as f64 / GB / 10.0)
    });
    let Some(limit) = l.bytes() else {
        return within.unwrap_or(set);
    };
    let ps = parts(c);
    let others: u64 = ps
        .iter()
        .zip(sizes(c, &ps))
        .filter(|(p, _)| p.name != "stream")
        .map(|(_, (_, n))| n)
        .sum();
    let left = limit.saturating_sub(others) as f64 / GB;
    let left = left.max(limit as f64 / GB / 10.0);
    within.map_or(left, |w| w.min(left))
}

/// How long rclone keeps what was streamed: vfs_cache_hours, or (with a local limit) a year, so only the limit
/// makes it go.
pub fn stream_hours(c: &ST::Ctx, set: f64) -> f64 {
    let l = load(c.home);
    if l.bytes().is_some() || l.total().is_some() {
        set.max(24.0 * 365.0)
    } else {
        set
    }
}

/// Where a file moved to the default store is (its `.<name>.remote`), when it's not here: it can be streamed from
/// there (rclone serve, whose cache keeps what's read).
pub fn remote_of(path: &Path) -> Option<String> {
    if path.is_file() {
        return None;
    }
    read_sidecar(path).map(|(r, _, _)| r)
}

#[cfg(test)]
mod tests;
