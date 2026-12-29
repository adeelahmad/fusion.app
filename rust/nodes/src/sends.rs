//! pytts/sends.py: sending a watched folder's recordings to another node, to be transcribed there
//! (Watched folders > Send to). The recordings are copied, never moved; each goes over the nodes'
//! Noise link in pieces (resumed where it stopped), and is checked on arrival (its size and SHA-256)
//! before it's put in the other node's inbox: `<node_inbox>/<this node's name>/<folder>/<path in the
//! folder>`. What's been sent is kept in the catalogue (node_sends).

use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use base64::Engine;
use fusion_catalogue::Store;
use fusion_catalogue::clock;
use fusion_config::{Env, PyError, Result, Settings};
use fusion_reads::db::{self, at};
use fusion_reads::py::{int, s};
use pycompat::{Dict, Py};
use sha2::{Digest, Sha256};

use crate::peer::{Event, Session, described, hex};
use crate::replicate::{blocking, content_key, head};

pub const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS node_sends (
  id INTEGER PRIMARY KEY, path TEXT NOT NULL, peer TEXT NOT NULL, watch_uid TEXT, folder TEXT,
  size INTEGER, mtime_ns INTEGER, fp TEXT, sha256 TEXT, status TEXT DEFAULT 'queued', error TEXT,
  tries INTEGER DEFAULT 0, sent_bytes INTEGER DEFAULT 0, remote_path TEXT, queued REAL, at REAL, sent_at REAL,
  UNIQUE(path, peer));
CREATE INDEX IF NOT EXISTS node_sends_fp ON node_sends(fp);
CREATE INDEX IF NOT EXISTS node_sends_status ON node_sends(status);
";
pub const CHUNK: usize = 1024 * 1024;
pub const MARKER: &str = ".pytts-from.json";

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn value_error(m: impl Into<String>) -> PyError {
    PyError::new("ValueError", m)
}

fn os(e: &std::io::Error, p: &Path) -> PyError {
    fusion_config::path::os_error(e, &p.to_string_lossy())
}

fn get<'a>(d: &'a Dict, k: &str) -> &'a Py {
    d.get_str(k).unwrap_or(&Py::None)
}

fn d(pairs: Vec<(&str, Py)>) -> Dict {
    let mut out = Dict::new();
    for (k, v) in pairs {
        out.insert(s(k), v);
    }
    out
}

fn py_int(v: &Py) -> Result<i64> {
    fusion_reads::py::py_int(v).map_err(|e| PyError::parse(&e, "ValueError"))
}

static READY: Mutex<Vec<u64>> = Mutex::new(Vec::new());

pub fn ensure(st: &Store) -> Result<()> {
    if lock(&READY).contains(&st.id) {
        return Ok(());
    }
    // (making the table commits what is open)
    let _turn = crate::replicate::turn(st);
    if db::one(
        st,
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'node_sends'",
        &[],
    )?
    .is_none()
    {
        st.with(|d| d.executescript(SCHEMA))?;
    }
    lock(&READY).push(st.id);
    Ok(())
}

/// One recording to send: (path, peer, watch uid, folder, (size, mtime_ns)).
pub struct Item {
    pub path: String,
    pub peer: String,
    pub uid: Py,
    pub folder: Py,
    pub size: i64,
    pub mtime_ns: i64,
}

/// What to send; one sent before goes again only if it changed (or `again`). How many were queued.
pub fn enqueue(st: &Store, items: &[Item], again: bool) -> Result<i64> {
    ensure(st)?;
    let _turn = crate::replicate::turn(st);
    let (mut n, now) = (0, clock::time());
    for it in items {
        if it.peer.is_empty() {
            continue;
        }
        let row = db::one(
            st,
            "SELECT id, size, mtime_ns, status FROM node_sends WHERE path = ? AND peer = ?",
            &[s(&it.path), s(&it.peer)],
        )?;
        if let Some(r) = &row {
            let status = at(r, "status").to_str();
            if status == "queued" || status == "sending" {
                continue;
            }
            if status == "sent"
                && !again
                && *at(r, "size") == int(it.size)
                && *at(r, "mtime_ns") == int(it.mtime_ns)
            {
                continue;
            }
            db::exec(
                st,
                "UPDATE node_sends SET status = 'queued', size = ?, mtime_ns = ?, error = NULL, \
                 tries = 0, sent_bytes = 0, watch_uid = ?, folder = ?, queued = ? WHERE id = ?",
                &[
                    int(it.size),
                    int(it.mtime_ns),
                    it.uid.clone(),
                    it.folder.clone(),
                    Py::Float(now),
                    at(r, "id").clone(),
                ],
            )?;
        } else {
            db::exec(
                st,
                "INSERT INTO node_sends(path, peer, watch_uid, folder, size, mtime_ns, status, queued) \
                 VALUES (?, ?, ?, ?, ?, ?, 'queued', ?)",
                &[
                    s(&it.path),
                    s(&it.peer),
                    it.uid.clone(),
                    it.folder.clone(),
                    int(it.size),
                    int(it.mtime_ns),
                    Py::Float(now),
                ],
            )?;
        }
        n += 1;
    }
    db::commit(st)?;
    Ok(n)
}

/// Queued, and failed ones whose wait is over (a minute, doubling, at most a day).
pub fn pending(st: &Store, limit: usize) -> Result<Vec<Dict>> {
    ensure(st)?;
    let now = clock::time();
    let rows = db::all(
        st,
        // (so many for each node: a long queue for one that's away holds up no other)
        "SELECT * FROM (SELECT *, ROW_NUMBER() OVER (PARTITION BY peer ORDER BY status = 'failed', queued) AS nth \
         FROM node_sends WHERE status IN ('queued', 'sending', 'failed')) \
         WHERE nth <= ? ORDER BY status = 'failed', queued",
        &[int(limit as i64)],
    )?;
    let mut out = Vec::new();
    for mut r in rows {
        r.remove_str("nth");
        if at(&r, "status").to_str() == "failed" {
            let tries = py_int(at(&r, "tries")).unwrap_or(0).min(11);
            let wait = (60.0 * 2f64.powi(tries as i32)).min(86400.0);
            let since = fusion_reads::py::number(at(&r, "at")).unwrap_or(0.0);
            if since + wait > now {
                continue;
            }
        }
        out.push(r);
    }
    Ok(out)
}

/// Counts by folder (watch uid): queued, sending, sent, failed; and the last errors.
pub fn status(st: &Store, uid: Option<&str>) -> Result<Dict> {
    ensure(st)?;
    let (cond, args) = match uid {
        Some(u) if !u.is_empty() => ("WHERE watch_uid = ?", vec![s(u)]),
        _ => ("", Vec::new()),
    };
    let mut out = Dict::new();
    for r in db::all(
        st,
        &format!(
            "SELECT watch_uid, peer, status, COUNT(*) AS n, MAX(at) AS at FROM node_sends {cond} \
             GROUP BY watch_uid, peer, status"
        ),
        &args,
    )? {
        let key = match at(&r, "watch_uid") {
            x if x.truthy() => x.clone(),
            _ => s(""),
        };
        if out.get(&key).is_none() {
            out.insert(
                key.clone(),
                Py::Dict(d(vec![
                    ("peer", at(&r, "peer").clone()),
                    ("queued", int(0)),
                    ("sending", int(0)),
                    ("sent", int(0)),
                    ("failed", int(0)),
                ])),
            );
        }
        if let Some((_, Py::Dict(e))) = out.0.iter_mut().find(|(k, _)| *k == key) {
            e.insert(at(&r, "status").clone(), at(&r, "n").clone());
        }
    }
    let keys: Vec<Py> = out.iter().map(|(k, _)| k.clone()).collect();
    for k in keys {
        let bad = db::all(
            st,
            "SELECT path, error, at FROM node_sends WHERE watch_uid = ? AND status = 'failed' \
             ORDER BY at DESC LIMIT 3",
            std::slice::from_ref(&k),
        )?;
        let errors: Vec<Py> = bad
            .iter()
            .map(|b| {
                Py::Dict(d(vec![
                    (
                        "file",
                        s(fusion_config::path::PurePath::new(&at(b, "path").to_str()).name()),
                    ),
                    ("error", at(b, "error").clone()),
                    ("at", at(b, "at").clone()),
                ]))
            })
            .collect();
        if let Some((_, Py::Dict(e))) = out.0.iter_mut().find(|(x, _)| *x == k) {
            e.insert(s("errors"), Py::List(errors));
        }
    }
    Ok(out)
}

/// The recording here that was sent elsewhere with this fingerprint (its transcript joins it).
pub fn sent_path(st: &Store, fp: &str) -> Result<Option<String>> {
    if db::one(
        st,
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'node_sends'",
        &[],
    )?
    .is_none()
    {
        return Ok(None);
    }
    for r in db::all(
        st,
        "SELECT path FROM node_sends WHERE fp = ? AND status = 'sent' ORDER BY sent_at DESC",
        &[s(fp)],
    )? {
        let p = at(&r, "path").to_str();
        if Path::new(&p).is_file() {
            return Ok(Some(p));
        }
    }
    Ok(None)
}

pub fn sha256_file(path: &Path) -> std::io::Result<String> {
    let mut f = std::fs::File::open(path)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 4 * 1024 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(hex(&h.finalize()))
}

// --------------------------------------------------------------------------------- the inbox

/// Where recordings other nodes send land (`node_inbox`, default ~/pytts-inbox).
pub fn inbox_root(cfg: &Settings, env: &Env) -> PathBuf {
    let v = cfg.get("node_inbox");
    let raw = if v.truthy() {
        v.to_str()
    } else {
        "~/pytts-inbox".into()
    };
    PathBuf::from(fusion_config::path::expanduser(&raw, env))
}

fn safe(part: &str) -> String {
    let swapped = pycompat::re!(r"[^\w .()+,@&'#=-]")
        .sub("_", pycompat::strip(part), 0)
        .unwrap_or_else(|_| part.to_string());
    let trimmed = swapped.trim_matches(|c| c == ' ' || c == '.');
    let out: String = trimmed.chars().take(120).collect();
    if out.is_empty() { "_".into() } else { out }
}

/// A path the other node gave, made safe: no absolute parts, no .., every part plain.
pub fn safe_relative(rel: &str) -> PathBuf {
    let mut parts: Vec<String> = pycompat::re!(r"[\\/]+")
        .split_plain(rel)
        .into_iter()
        .filter(|p| !p.is_empty() && p != "." && p != "..")
        .collect();
    if parts
        .first()
        .is_some_and(|p| pycompat::re!(r"[A-Za-z]:").fullmatch(p).is_some())
    {
        parts.remove(0);
    }
    if parts.is_empty() {
        return PathBuf::from("recording");
    }
    parts.iter().map(|p| safe(p)).collect()
}

/// The folders other nodes have sent recordings to, as watched folders (with the sending folder's
/// settings).
pub fn inbox_folders(cfg: &Settings, env: &Env) -> Vec<Dict> {
    let root = inbox_root(cfg, env);
    let mut markers: Vec<PathBuf> = Vec::new();
    for a in std::fs::read_dir(&root).into_iter().flatten().flatten() {
        for b in std::fs::read_dir(a.path()).into_iter().flatten().flatten() {
            let m = b.path().join(MARKER);
            if m.exists() {
                markers.push(m);
            }
        }
    }
    // sorted as Paths sort: part by part
    markers.sort_by(|x, y| x.components().cmp(y.components()));
    let mut out = Vec::new();
    for marker in markers {
        let info = match std::fs::read_to_string(&marker)
            .ok()
            .and_then(|t| pycompat::json_loads(&t).ok())
        {
            Some(Py::Dict(i)) => i,
            _ => Dict::new(),
        };
        let mut opts = Dict::new();
        if let Some(v) = info.get_str("only_known_voices")
            && *v != Py::None
        {
            opts.insert(s("only_known_voices"), v.clone());
        }
        let parent = marker
            .parent()
            .unwrap_or(&root)
            .to_string_lossy()
            .to_string();
        let path = fusion_config::path::resolve(&parent).unwrap_or(parent);
        let from = match get(&info, "from_name") {
            x if x.truthy() => x.clone(),
            _ => get(&info, "from").clone(),
        };
        out.push(d(vec![
            ("id", Py::None),
            ("path", s(path)),
            ("enabled", int(1)),
            ("options", Py::Dict(opts)),
            ("source", s("inbox")),
            ("from", from),
            ("folder", get(&info, "folder").clone()),
        ]));
    }
    out
}

struct Transfer {
    part: PathBuf,
    dest: PathBuf,
    size: i64,
    sha256: String,
    fp: Py,
    mtime_ns: Py,
}

/// The receiving side (in the node service): put.begin / put.chunk / put.end from a trusted node.
pub struct Inbox {
    cfg: Settings,
    env: Env,
    store: Option<Arc<Store>>,
    on_event: Arc<dyn Fn(Dict) + Send + Sync>,
    open: Mutex<HashMap<String, Transfer>>,
}

fn ancestors_contain(root: &str, path: &str) -> bool {
    let mut p = fusion_config::path::PurePath::new(path);
    loop {
        let parent = p.parent();
        if parent.to_string() == p.to_string() {
            return false;
        }
        if parent.to_string() == root {
            return true;
        }
        p = parent;
    }
}

impl Inbox {
    pub fn new(
        cfg: Settings,
        env: Env,
        store: Option<Arc<Store>>,
        on_event: Arc<dyn Fn(Dict) + Send + Sync>,
    ) -> Inbox {
        Inbox {
            cfg,
            env,
            store,
            on_event,
            open: Mutex::new(HashMap::new()),
        }
    }

    fn place(&self, msg: &Dict, peer_id: &str) -> Result<(PathBuf, PathBuf)> {
        let root = inbox_root(&self.cfg, &self.env);
        std::fs::create_dir_all(&root).map_err(|e| os(&e, &root))?;
        let from = match get(msg, "from_name") {
            x if x.truthy() => x.to_str(),
            _ => head(peer_id, 7),
        };
        let folder_name = match get(msg, "folder") {
            x if x.truthy() => x.to_str(),
            _ => "recordings".into(),
        };
        let folder = root.join(safe(&from)).join(safe(&folder_name));
        let name = match get(msg, "name") {
            x if x.truthy() => x.to_str(),
            _ => String::new(),
        };
        let dest = folder.join(safe_relative(&name));
        let r = fusion_config::path::resolve(&root.to_string_lossy())?;
        let dr = fusion_config::path::resolve(&dest.to_string_lossy())?;
        if !ancestors_contain(&r, &dr) {
            return Err(value_error("that name leaves the inbox"));
        }
        Ok((folder, dest))
    }

    pub async fn handle(self: &Arc<Self>, msg: Dict, peer_id: String) -> Result<Dict> {
        let t = get(&msg, "t").clone();
        let me = self.clone();
        match t.str_value() {
            Some("put.begin") => blocking(move || me.begin(&msg, &peer_id)).await,
            Some("put.chunk") => blocking(move || me.chunk(&msg)).await,
            Some("put.end") => blocking(move || me.end(&msg, &peer_id)).await,
            Some("put.abort") => {
                if let Some(tr) = lock(&self.open).remove(&get(&msg, "token").to_str()) {
                    let _ = std::fs::remove_file(&tr.part);
                }
                Ok(d(vec![("ok", Py::Bool(true))]))
            }
            _ => Ok(d(vec![(
                "error",
                s(format!("unknown request {}", t.repr())),
            )])),
        }
    }

    pub fn begin(&self, msg: &Dict, peer_id: &str) -> Result<Dict> {
        let size = py_int(&if get(msg, "size").truthy() {
            get(msg, "size").clone()
        } else {
            int(0)
        })?;
        let sha = match get(msg, "sha256") {
            x if x.truthy() => x.to_str(),
            _ => String::new(),
        };
        if pycompat::re!(r"[0-9a-f]{64}").fullmatch(&sha).is_none() {
            return Err(value_error("a SHA-256 is needed"));
        }
        // (the limit on what Fusion takes here: the other machine keeps it and sends it later)
        fusion_reads::budget::check_here(&self.cfg, size.max(0) as u64)?;
        let (folder, dest) = self.place(msg, peer_id)?;
        std::fs::create_dir_all(&folder).map_err(|e| os(&e, &folder))?;
        let options = match get(msg, "options") {
            Py::Dict(o) => get(o, "only_known_voices").clone(),
            _ => Py::None,
        };
        let marker = d(vec![
            ("from", s(peer_id)),
            ("from_name", get(msg, "from_name").clone()),
            ("uid", get(msg, "uid").clone()),
            ("folder", get(msg, "path").clone()),
            ("only_known_voices", options),
        ]);
        let text = pycompat::json_dumps_opts(
            &Py::Dict(marker),
            &pycompat::JsonOpts {
                indent: Some(1),
                ..pycompat::JsonOpts::default()
            },
        )
        .map_err(|e| PyError::parse(&e, "TypeError"))?;
        let mpath = folder.join(MARKER);
        std::fs::write(&mpath, text).map_err(|e| os(&e, &mpath))?;
        if dest.is_file()
            && std::fs::metadata(&dest).map(|m| m.len() as i64).ok() == Some(size)
            && sha256_file(&dest).map_err(|e| os(&e, &dest))? == sha
        {
            return Ok(d(vec![
                ("done", Py::Bool(true)),
                ("path", s(dest.to_string_lossy())),
                ("have", int(size)),
            ]));
        }
        let free = fusion_reads::storage::disk_free(&folder).unwrap_or(u64::MAX) as i128;
        if free < i128::from(size) + 512 * 1024 * 1024 {
            return Err(value_error(format!(
                "not enough room in {} ({} MB free, {} MB needed)",
                folder.to_string_lossy(),
                free.div_euclid(1 << 20),
                i128::from(size).div_euclid(1 << 20)
            )));
        }
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent).map_err(|e| os(&e, parent))?;
        }
        let name = dest
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        let part = dest.with_file_name(format!("{name}.pytts-part"));
        let token = head(
            &hex(&Sha256::digest(
                format!("{peer_id}|{}|{sha}", dest.to_string_lossy()).as_bytes(),
            )),
            32,
        );
        let mut have = std::fs::metadata(&part)
            .ok()
            .filter(|m| m.is_file())
            .map_or(0, |m| m.len() as i64);
        if have > size {
            std::fs::remove_file(&part).map_err(|e| os(&e, &part))?;
            have = 0;
        }
        lock(&self.open).insert(
            token.clone(),
            Transfer {
                part,
                dest,
                size,
                sha256: sha,
                fp: get(msg, "fp").clone(),
                mtime_ns: get(msg, "mtime_ns").clone(),
            },
        );
        Ok(d(vec![("token", s(token)), ("have", int(have))]))
    }

    pub fn chunk(&self, msg: &Dict) -> Result<Dict> {
        let open = lock(&self.open);
        let Some(tr) = open.get(&get(msg, "token").to_str()) else {
            return Err(value_error("no such transfer (begin again)"));
        };
        let data = match get(msg, "data") {
            Py::Str(t) if !t.is_empty() => base64::engine::general_purpose::STANDARD
                .decode(t.as_bytes())
                .map_err(|e| PyError::new("binascii.Error", e.to_string()))?,
            _ => Vec::new(),
        };
        let at_ = py_int(&if get(msg, "at").truthy() {
            get(msg, "at").clone()
        } else {
            int(0)
        })?;
        let have = std::fs::metadata(&tr.part)
            .ok()
            .filter(|m| m.is_file())
            .map_or(0, |m| m.len() as i64);
        if at_ != have {
            return Ok(d(vec![("have", int(have))])); // the sender carries on from what's here
        }
        if have + data.len() as i64 > tr.size {
            return Err(value_error("more than the size it said"));
        }
        let mut f = std::fs::OpenOptions::new()
            .append(true)
            .create(true)
            .open(&tr.part)
            .map_err(|e| os(&e, &tr.part))?;
        f.write_all(&data).map_err(|e| os(&e, &tr.part))?;
        Ok(d(vec![("have", int(have + data.len() as i64))]))
    }

    pub fn end(&self, msg: &Dict, peer_id: &str) -> Result<Dict> {
        let token = get(msg, "token").to_str();
        let (part, dest, want, sha, fp, mtime_ns) = {
            let open = lock(&self.open);
            let Some(tr) = open.get(&token) else {
                return Err(value_error("no such transfer (begin again)"));
            };
            (
                tr.part.clone(),
                tr.dest.clone(),
                tr.size,
                tr.sha256.clone(),
                tr.fp.clone(),
                tr.mtime_ns.clone(),
            )
        };
        let size = std::fs::metadata(&part)
            .ok()
            .filter(|m| m.is_file())
            .map_or(0, |m| m.len() as i64);
        if size != want {
            return Ok(d(vec![
                ("have", int(size)),
                ("error", s(format!("has {size} of {want} bytes"))),
            ]));
        }
        let got = sha256_file(&part).map_err(|e| os(&e, &part))?;
        if got != sha {
            std::fs::remove_file(&part).map_err(|e| os(&e, &part))?;
            lock(&self.open).remove(&token);
            return Err(value_error(
                "the copy didn't match the original (SHA-256): sent again from the start",
            ));
        }
        std::fs::rename(&part, &dest).map_err(|e| os(&e, &dest))?;
        if mtime_ns.truthy()
            && let Ok(ns) = py_int(&mtime_ns)
        {
            let t = std::time::UNIX_EPOCH + std::time::Duration::from_nanos(ns.max(0) as u64);
            if let Ok(f) = std::fs::File::options().write(true).open(&dest) {
                let _ = f.set_times(std::fs::FileTimes::new().set_accessed(t).set_modified(t));
            }
        }
        lock(&self.open).remove(&token);
        self.joined(&dest, &fp);
        fusion_reads::logs::info(&format!(
            "inbox: received {} ({size} bytes) from {}",
            dest.to_string_lossy(),
            head(peer_id, 7)
        ));
        (self.on_event)(d(vec![
            ("type", s("node.received")),
            ("path", s(dest.to_string_lossy())),
            ("from", s(peer_id)),
            ("size", int(size)),
        ]));
        Ok(d(vec![
            ("path", s(dest.to_string_lossy())),
            ("have", int(size)),
        ]))
    }

    /// A recording this node knew only from another's catalogue (node:...): now it's here, so it
    /// plays here.
    fn joined(&self, dest: &Path, fp: &Py) {
        let Some(st) = &self.store else {
            return;
        };
        if !fp.truthy() {
            return;
        }
        let run = || -> Result<()> {
            let Some(row) = db::one(
                st,
                "SELECT id, path FROM media WHERE content_key = ?",
                std::slice::from_ref(fp),
            )?
            else {
                return Ok(());
            };
            if !at(&row, "path").to_str().starts_with("node:") {
                return Ok(());
            }
            let meta = std::fs::metadata(dest).map_err(|e| os(&e, dest))?;
            let full = fusion_config::path::resolve(&dest.to_string_lossy())?;
            let dir =
                fusion_config::path::resolve(&dest.parent().unwrap_or(dest).to_string_lossy())?;
            #[cfg(unix)]
            let mtime_ns = {
                use std::os::unix::fs::MetadataExt;
                meta.mtime() as i128 * 1_000_000_000 + i128::from(meta.mtime_nsec())
            };
            #[cfg(not(unix))]
            let mtime_ns = fusion_config::win::mtime_ns(&meta);
            let _turn = crate::replicate::turn(st);
            db::exec(
                st,
                "UPDATE media SET path = ?, dir = ?, size = ?, mtime_ns = ? WHERE id = ?",
                &[
                    s(full),
                    s(dir),
                    int(meta.len() as i64),
                    Py::Int(mtime_ns.into()),
                    at(&row, "id").clone(),
                ],
            )?;
            db::commit(st)
        };
        if let Err(e) = run() {
            // the file is here either way
            fusion_reads::logs::warning(&format!(
                "inbox: couldn't join {} to the catalogue: {}",
                dest.to_string_lossy(),
                e.message
            ));
        }
    }
}

// --------------------------------------------------------------------------------- the sender

/// What the sender needs of the node service: a session with a node, its peers and its name.
pub trait Nodes: Send + Sync {
    fn session_to(&self, peer: Dict) -> crate::peer::BoxFuture<Result<Arc<Session>>>;
    fn name(&self) -> String;
}

/// How the sender reaches the node service (made when first needed, as `nodes_api.ready()`).
pub type GetNodes = Arc<dyn Fn() -> crate::peer::BoxFuture<Result<Arc<dyn Nodes>>> + Send + Sync>;

/// Sends what's queued, node by node, a piece at a time; poked when the watcher queues more.
pub struct Sender {
    st: Arc<Store>,
    nodes: GetNodes,
    log: Arc<dyn Fn(&str) + Send + Sync>,
    every: f64,
    task: Mutex<Option<tokio::task::JoinHandle<()>>>,
    wake: Arc<Event>,
    /// The file going now: path, peer, size, sent.
    pub current: Mutex<Option<Dict>>,
    pub last: Mutex<Dict>,
    /// (a pause of this node's work) no new recording is sent
    paused: std::sync::atomic::AtomicBool,
}

impl Sender {
    pub fn new(
        st: Arc<Store>,
        nodes: GetNodes,
        log: Arc<dyn Fn(&str) + Send + Sync>,
        every: f64,
    ) -> Arc<Sender> {
        Arc::new(Sender {
            st,
            nodes,
            log,
            every,
            task: Mutex::new(None),
            wake: Arc::default(),
            current: Mutex::new(None),
            last: Mutex::new(Dict::new()),
            paused: false.into(),
        })
    }

    fn is_paused(&self) -> bool {
        self.paused.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Its loop is going (the System page's "on").
    pub fn running(&self) -> bool {
        lock(&self.task).as_ref().is_some_and(|t| !t.is_finished())
    }

    pub fn poke(self: &Arc<Self>) {
        self.wake.set();
        if self.is_paused() {
            return;
        }
        let mut task = lock(&self.task);
        if task.as_ref().is_none_or(|t| t.is_finished()) {
            let me = self.clone();
            *task = Some(tokio::spawn(async move { me.run().await }));
        }
    }

    /// No new recording goes; `now`: the one going stops too.
    pub fn pause(&self, now: bool) {
        self.paused.store(true, std::sync::atomic::Ordering::SeqCst);
        if now && let Some(t) = lock(&self.task).as_ref() {
            t.abort();
        }
    }

    pub fn resume(self: &Arc<Self>) {
        self.paused
            .store(false, std::sync::atomic::Ordering::SeqCst);
        self.poke();
    }

    pub async fn stop(&self) {
        let task = lock(&self.task).take();
        if let Some(t) = task {
            t.abort();
            let _ = t.await;
        }
    }

    async fn run(self: Arc<Self>) {
        while !self.is_paused() {
            let st = self.st.clone();
            let rows = blocking(move || pending(&st, 100))
                .await
                .unwrap_or_default();
            if !rows.is_empty() {
                let last = self.send_all(rows).await;
                let sent = last.get_str("sent").is_some_and(Py::truthy);
                *lock(&self.last) = last;
                if self.is_paused() {
                    break;
                }
                if sent {
                    continue;
                }
            }
            self.wake.clear();
            let _ = tokio::time::timeout(
                std::time::Duration::from_secs_f64(self.every),
                self.wake.wait(),
            )
            .await;
        }
    }

    async fn fail(&self, row: &Dict, error: &str) {
        let (st, id, error) = (self.st.clone(), at(row, "id").clone(), head(error, 500));
        let _ = blocking(move || {
            let _turn = crate::replicate::turn(&st);
            db::exec(
                &st,
                "UPDATE node_sends SET status = 'failed', error = ?, tries = tries + 1, at = ? WHERE id = ?",
                &[s(error), Py::Float(clock::time()), id],
            )?;
            db::commit(&st)
        })
        .await;
    }

    /// The node can't be reached: these go as soon as it can, and it counts as no try.
    async fn wait(&self, peer: &str, error: &str) {
        let (st, peer, error) = (self.st.clone(), peer.to_string(), head(error, 500));
        let _ = blocking(move || {
            let _turn = crate::replicate::turn(&st);
            db::exec(
                &st,
                "UPDATE node_sends SET status = 'queued', error = ? WHERE peer = ? AND status IN ('queued', 'sending')",
                &[s(error), s(peer)],
            )?;
            db::commit(&st)
        })
        .await;
    }

    pub async fn send_all(&self, rows: Vec<Dict>) -> Dict {
        let (mut sent, mut failed) = (0, 0);
        let mut by_peer: Vec<(String, Vec<Dict>)> = Vec::new();
        for r in rows {
            let peer = at(&r, "peer").to_str();
            match by_peer.iter_mut().find(|(p, _)| *p == peer) {
                Some((_, v)) => v.push(r),
                None => by_peer.push((peer, vec![r])),
            }
        }
        for (peer_id, items) in by_peer {
            if self.is_paused() {
                break;
            }
            let st = self.st.clone();
            let all = blocking(move || crate::nodes::peers(&st))
                .await
                .unwrap_or_default();
            let Some(p) = all.into_iter().find(|x| at(x, "id").to_str() == peer_id) else {
                for r in &items {
                    self.fail(r, "that node isn't one of this node's any more")
                        .await;
                }
                failed += items.len() as i64;
                continue;
            };
            let name = match at(&p, "name") {
                x if x.truthy() => x.to_str(),
                _ => head(&peer_id, 7),
            };
            let session = match (self.nodes)().await {
                Ok(n) => n.session_to(p.clone()).await.map(|s| (n, s)),
                Err(e) => Err(e),
            };
            let (nodes, session) = match session {
                Ok(x) => x,
                Err(e) => {
                    self.wait(&peer_id, &format!("can't reach {name}: {}", e.message))
                        .await;
                    failed += items.len() as i64;
                    continue;
                }
            };
            for mut r in items {
                if self.is_paused() {
                    break; // the one sent finished; the rest wait for Resume
                }
                match self.send_one(&session, &mut r, &p, &nodes.name()).await {
                    Ok(()) => sent += 1,
                    Err(e) => {
                        failed += 1;
                        if session.closed.is_set() {
                            self.wait(&peer_id, &format!("lost touch with {name}: {}", e.message))
                                .await;
                            break;
                        }
                        self.fail(&r, &described(&e)).await;
                    }
                }
            }
            session.close().await;
        }
        d(vec![("sent", int(sent)), ("failed", int(failed))])
    }

    async fn send_one(
        &self,
        session: &Session,
        row: &mut Dict,
        peer: &Dict,
        from_name: &str,
    ) -> Result<()> {
        let path = PathBuf::from(at(row, "path").to_str());
        if !path.is_file() {
            return Err(PyError::new(
                "FileNotFoundError",
                format!("{} isn't there any more", path.to_string_lossy()),
            ));
        }
        let meta = std::fs::metadata(&path).map_err(|e| os(&e, &path))?;
        let size = meta.len() as i64;
        #[cfg(unix)]
        let mtime_ns = {
            use std::os::unix::fs::MetadataExt;
            meta.mtime() * 1_000_000_000 + meta.mtime_nsec()
        };
        #[cfg(not(unix))]
        let mtime_ns = fusion_config::win::mtime_ns(&meta) as i64;
        let p2 = path.clone();
        let (sha, fp) = blocking(move || {
            let sha = sha256_file(&p2).map_err(|e| os(&e, &p2))?;
            let fp = content_key(&p2, Some(size as u64)).map_err(|e| os(&e, &p2))?;
            Ok((sha, fp))
        })
        .await?;
        let (st, id) = (self.st.clone(), at(row, "id").clone());
        let (sha2, fp2) = (sha.clone(), fp.clone());
        blocking(move || {
            let _turn = crate::replicate::turn(&st);
            db::exec(
                &st,
                "UPDATE node_sends SET status = 'sending', size = ?, mtime_ns = ?, fp = ?, sha256 = ?, at = ? \
                 WHERE id = ?",
                &[int(size), int(mtime_ns), s(fp2), s(sha2), Py::Float(clock::time()), id],
            )?;
            db::commit(&st)
        })
        .await?;
        let folder = match at(row, "folder") {
            x if x.truthy() => x.to_str(),
            _ => path
                .parent()
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or_default(),
        };
        let rel = match path.strip_prefix(&folder) {
            Ok(r) if !folder.is_empty() => r.to_string_lossy().to_string(),
            _ => path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default(),
        };
        let (st, uid, fold) = (
            self.st.clone(),
            at(row, "watch_uid").clone(),
            at(row, "folder").clone(),
        );
        let opts = blocking(move || {
            let uid = if uid.truthy() { uid } else { s("") };
            let fold = if fold.truthy() { fold } else { s("") };
            let w = db::one(
                &st,
                "SELECT options FROM watches WHERE uid = ? OR path = ? LIMIT 1",
                &[uid, fold],
            )?;
            let mut opts = Dict::new();
            if let Some(w) = w
                && at(&w, "options").truthy()
                && let Some(Py::Dict(o)) = db::loads(at(&w, "options"))
            {
                for (k, v) in o.iter() {
                    if k.str_value() == Some("only_known_voices") {
                        opts.insert(k.clone(), v.clone());
                    }
                }
            }
            Ok(opts)
        })
        .await?;
        let peer_name = match at(peer, "name") {
            x if x.truthy() => x.to_str(),
            _ => head(&at(peer, "id").to_str(), 7),
        };
        *lock(&self.current) = Some(d(vec![
            ("path", s(path.to_string_lossy())),
            ("peer", s(&peer_name)),
            ("size", int(size)),
            ("sent", int(0)),
        ]));
        let went = self
            .transfer(
                session, row, &path, &folder, &rel, size, mtime_ns, &sha, &fp, opts, from_name,
            )
            .await;
        *lock(&self.current) = None;
        let place = went?;
        let (st, id) = (self.st.clone(), at(row, "id").clone());
        blocking(move || {
            let _turn = crate::replicate::turn(&st);
            db::exec(
                &st,
                "UPDATE node_sends SET status = 'sent', error = NULL, sent_bytes = ?, remote_path = ?, \
                 sent_at = ?, at = ? WHERE id = ?",
                &[int(size), place, Py::Float(clock::time()), Py::Float(clock::time()), id],
            )?;
            db::commit(&st)
        })
        .await?;
        fusion_reads::logs::info(&format!(
            "sent {} to {peer_name} ({size} bytes)",
            path.to_string_lossy()
        ));
        let file = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        (self.log)(&format!("sent {file} to {peer_name}"));
        Ok(())
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "the original's locals, passed on as they are"
    )]
    async fn transfer(
        &self,
        session: &Session,
        row: &mut Dict,
        path: &Path,
        folder: &str,
        rel: &str,
        size: i64,
        mtime_ns: i64,
        sha: &str,
        fp: &str,
        opts: Dict,
        from_name: &str,
    ) -> Result<Py> {
        let folder_name = fusion_config::path::PurePath::new(folder)
            .name()
            .to_string();
        let begin = session
            .request(
                d(vec![
                    ("t", s("put.begin")),
                    ("from_name", s(from_name)),
                    ("uid", at(row, "watch_uid").clone()),
                    ("folder", s(folder_name)),
                    ("path", s(folder)),
                    ("name", s(rel)),
                    ("size", int(size)),
                    ("sha256", s(sha)),
                    ("fp", s(fp)),
                    ("mtime_ns", int(mtime_ns)),
                    ("options", Py::Dict(opts)),
                ]),
                120.0,
            )
            .await?;
        if begin.get_str("done").is_some_and(Py::truthy) {
            return Ok(get(&begin, "path").clone());
        }
        let token = get(&begin, "token").clone();
        let mut pos = py_int(&if get(&begin, "have").truthy() {
            get(&begin, "have").clone()
        } else {
            int(0)
        })?;
        let mut f = std::fs::File::open(path).map_err(|e| os(&e, path))?;
        f.seek(SeekFrom::Start(pos.max(0) as u64))
            .map_err(|e| os(&e, path))?;
        let mut buf = vec![0u8; CHUNK];
        while pos < size {
            let n = f.read(&mut buf).map_err(|e| os(&e, path))?;
            if n == 0 {
                break;
            }
            let data = base64::engine::general_purpose::STANDARD.encode(&buf[..n]);
            let got = session
                .request(
                    d(vec![
                        ("t", s("put.chunk")),
                        ("token", token.clone()),
                        ("at", int(pos)),
                        ("data", s(data)),
                    ]),
                    300.0,
                )
                .await?;
            let new = py_int(&if get(&got, "have").truthy() {
                get(&got, "have").clone()
            } else {
                int(0)
            })?;
            if new != pos + n as i64 {
                f.seek(SeekFrom::Start(new.max(0) as u64))
                    .map_err(|e| os(&e, path))?; // the other side has something else: go on from there
            }
            pos = new;
            if let Some(c) = lock(&self.current).as_mut() {
                c.insert(s("sent"), int(pos));
            }
            let already = py_int(at(row, "sent_bytes")).unwrap_or(0);
            if pos - already > 64 * CHUNK as i64 {
                let (st, id) = (self.st.clone(), at(row, "id").clone());
                blocking(move || {
                    let _turn = crate::replicate::turn(&st);
                    db::exec(
                        &st,
                        "UPDATE node_sends SET sent_bytes = ? WHERE id = ?",
                        &[int(pos), id],
                    )?;
                    db::commit(&st)
                })
                .await?;
                row.insert(s("sent_bytes"), int(pos));
            }
        }
        let end = session
            .request(d(vec![("t", s("put.end")), ("token", token)]), 3600.0)
            .await?;
        if let Some(e) = end.get_str("error")
            && e.truthy()
        {
            return Err(PyError::new("RuntimeError", e.to_str()));
        }
        Ok(get(&end, "path").clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safe_names() {
        assert_eq!(
            safe_relative("../../etc/passwd"),
            PathBuf::from("etc/passwd")
        );
        assert_eq!(
            safe_relative("C:\\calls\\a b.m4a"),
            PathBuf::from("calls/a b.m4a")
        );
        assert_eq!(safe_relative(""), PathBuf::from("recording"));
        assert_eq!(safe(" .x*y?. "), "x_y_");
        assert_eq!(safe("..."), "_");
        assert_eq!(safe("Hina دفتر.m4a"), "Hina دفتر.m4a");
    }

    #[test]
    fn a_node_that_is_away_holds_up_no_other() {
        let h = std::env::temp_dir().join(format!("fusion-sends-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&h);
        std::fs::create_dir_all(&h).unwrap();
        let db = h.join("a.db").to_string_lossy().into_owned();
        let st = Store::new(&db).unwrap().open().unwrap();
        let item = |n: i64, peer: &str| Item {
            path: format!("/x/{peer}{n}.m4a"),
            peer: peer.into(),
            size: n,
            uid: Py::None,
            folder: Py::None,
            mtime_ns: 1,
        };
        let mut items: Vec<Item> = (0..30).map(|n| item(n, "AWAY")).collect();
        items.push(item(1, "HERE"));
        assert_eq!(enqueue(&st, &items, false).unwrap(), 31);
        let next = pending(&st, 5).unwrap();
        let of = |p: &str| next.iter().filter(|r| at(r, "peer").to_str() == p).count();
        assert_eq!((of("AWAY"), of("HERE")), (5, 1));
        let _ = std::fs::remove_dir_all(&h);
    }
}
