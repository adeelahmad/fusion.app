//! The watched folders' page (pytts/web/server.py `watch_status`, `_progress`, `_recent`) and Sonic's place,
//! until spelled-otherwise search is built in (ADR-019: `sonic_status`, `sonic_act`, `suggest`).

use std::path::Path;

use fusion_config::{PyError, Result};
use fusion_nodes::nodes as N;
use fusion_nodes::sends as SN;
use fusion_reads::api::{Reply, Request};
use fusion_reads::db;
use fusion_reads::py::{dict, get_or_none as at, int, list, s};
use pycompat::{Dict, Py};

use crate::runtime::Runtime;

fn esc(x: &str) -> String {
    x.replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}

/// A folder on a remote (remote:path), not one here.
fn remote(p: &str) -> bool {
    p.contains(':') && !Path::new(p).is_dir()
}

/// The LIKE that finds a folder's recordings: (column, pattern).
fn like(p: &str) -> (&'static str, String) {
    if remote(p) {
        (
            "m.remote",
            format!("{}%", esc(&format!("{}/", p.trim_end_matches('/')))),
        )
    } else {
        let sep = std::path::MAIN_SEPARATOR;
        (
            "m.path",
            format!(
                "{}%",
                esc(&format!("{}{sep}", p.trim_end_matches(['/', '\\'])))
            ),
        )
    }
}

/// How far each folder is, from the catalogue: transcribed (or no speech in it), failed, voices indexed only,
/// and the rest it set aside.
fn progress(st: &fusion_catalogue::Store, folders: &[String]) -> Result<Dict> {
    let mut keyed: Vec<&String> = folders.iter().collect();
    keyed.sort();
    keyed.dedup();
    let mut out = Dict::new();
    for p in keyed {
        let (col, pattern) = like(p);
        let rows = db::all(
            st,
            &format!(
                "SELECT r.kind AS kind, COUNT(*) AS n FROM media m JOIN results r ON r.media_id = m.id WHERE {col} \
                 LIKE ? ESCAPE '\\' GROUP BY r.kind"
            ),
            &[s(pattern)],
        )?;
        let count = |k: &str| {
            rows.iter()
                .filter(|r| r.get_str("kind").is_some_and(|x| x.to_str() == k))
                .map(|r| {
                    r.get_str("n")
                        .and_then(|n| fusion_reads::py::py_int(n).ok())
                        .unwrap_or(0)
                })
                .sum::<i64>()
        };
        let all: i64 = rows
            .iter()
            .map(|r| {
                r.get_str("n")
                    .and_then(|n| fusion_reads::py::py_int(n).ok())
                    .unwrap_or(0)
            })
            .sum();
        let (done, failed, voices) = (
            count("ok") + count("no speech"),
            count("failed"),
            count("voices"),
        );
        // pictures, documents and the rest that came in as they are (ADR-060)
        let taken = if fusion_resources::schema::here(st)?.present() {
            db::one(
                st,
                "SELECT COUNT(*) AS n FROM resources WHERE watch_path = ? AND media_id IS NULL AND parent_id IS NULL \
                 AND state != 'gone'",
                &[s(p.as_str())],
            )?
            .and_then(|r| fusion_reads::py::py_int(r.get_str("n").unwrap_or(&Py::None)).ok())
            .unwrap_or(0)
        } else {
            0
        };
        let mut row = Dict::new();
        for (k, v) in [
            ("done", int(done)),
            ("failed", int(failed)),
            ("voices", int(voices)),
            ("other", int(all - done - failed - voices)),
            ("waiting", int(0)),
        ] {
            row.insert(s(k), v);
        }
        if taken > 0 {
            row.insert(s("taken"), int(taken));
        }
        out.insert(s(p.as_str()), Py::Dict(row));
    }
    Ok(out)
}

/// What was done lately with recordings in these folders, from the catalogue (and what was sent).
fn recent(st: &fusion_catalogue::Store, folders: &[String], n: usize, skip: &[String]) -> Vec<Py> {
    let mut out: Vec<Dict> = Vec::new();
    let mut likes = Vec::new();
    let mut args = Vec::new();
    for p in folders {
        let (col, pattern) = like(p);
        likes.push(format!("{col} LIKE ? ESCAPE '\\'"));
        args.push(s(pattern));
    }
    if !likes.is_empty() {
        args.push(int(i64::try_from(n + skip.len()).unwrap_or(0)));
        let sql = format!(
            "SELECT m.path AS file, r.kind, r.status, r.updated AS at FROM results r JOIN media m ON m.id = r.media_id \
             WHERE r.updated IS NOT NULL AND ({}) ORDER BY r.updated DESC LIMIT ?",
            likes.join(" OR ")
        );
        out = db::all(st, &sql, &args).unwrap_or_default();
    }
    let sent = (|| -> Result<Vec<Dict>> {
        SN::ensure(st)?;
        let names = db::all(st, "SELECT id, name FROM peers", &[])?;
        let name_of = |id: &str| {
            names
                .iter()
                .find(|p| p.get_str("id").is_some_and(|x| x.to_str() == id))
                .and_then(|p| p.get_str("name").filter(|x| x.truthy()).map(Py::to_str))
                .unwrap_or_else(|| id.chars().take(7).collect())
        };
        let rows = db::all(
            st,
            "SELECT path, peer, status, error, at FROM node_sends WHERE at IS NOT NULL ORDER BY at DESC LIMIT ?",
            &[int(i64::try_from(n).unwrap_or(0))],
        )?;
        Ok(rows
            .into_iter()
            .map(|r| {
                let r = Py::Dict(r);
                let status = at(&r, "status").to_str();
                let (kind, said) = if status == "sent" {
                    (
                        "sent".to_string(),
                        format!("sent to {}", name_of(&at(&r, "peer").to_str())),
                    )
                } else {
                    let err = match at(&r, "error") {
                        v if v.truthy() => v.to_str(),
                        _ => String::new(),
                    };
                    (
                        status.clone(),
                        format!("{status}: {err}")
                            .trim_matches([':', ' '])
                            .to_string(),
                    )
                };
                let Py::Dict(d) = dict([
                    ("file", at(&r, "path").clone()),
                    ("kind", s(kind)),
                    ("status", s(said)),
                    ("at", at(&r, "at").clone()),
                ]) else {
                    return Dict::new();
                };
                d
            })
            .collect())
    })();
    out.extend(sent.unwrap_or_default());
    let mut out: Vec<Dict> = out
        .into_iter()
        .filter(|r| !skip.contains(&r.get_str("file").map(Py::to_str).unwrap_or_default()))
        .collect();
    let when = |r: &Dict| {
        r.get_str("at")
            .and_then(fusion_reads::py::number)
            .unwrap_or(0.0)
    };
    out.sort_by(|a, b| when(b).total_cmp(&when(a)));
    out.into_iter().take(n).map(Py::Dict).collect()
}

fn status(me: &Runtime) -> Result<Reply> {
    let cfg = me.api.cfg()?;
    let st = me.api.store()?;
    let mut rows = fusion_reads::catalog::watches(&st)?;
    let cfg_dirs: Vec<Py> = fusion_reads::py::iter_or_empty(Some(cfg.get("watch_dirs")))?
        .iter()
        .map(|d| {
            let e = fusion_config::path::expanduser(&d.to_str(), &me.api.env);
            s(fusion_config::path::resolve(&e).unwrap_or(e))
        })
        .collect();
    let w = me.watcher.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let wst = w.as_ref().map(|w| w.status());
    let sending = SN::status(&st, None).unwrap_or_default();
    let remote_view = match wst.as_ref().and_then(|x| x.get_str("remote")) {
        Some(Py::Dict(d)) => d.clone(),
        _ => Dict::new(),
    };
    let seen_all = match wst.as_ref().and_then(|x| x.get_str("folders")) {
        Some(Py::Dict(d)) => d.clone(),
        _ => Dict::new(),
    };
    let left_all = match wst.as_ref().and_then(|x| x.get_str("left_kinds")) {
        Some(Py::Dict(d)) => d.clone(),
        _ => Dict::new(),
    };
    let paths: Vec<String> = rows
        .iter()
        .map(|r| r.get_str("path").map(Py::to_str).unwrap_or_default())
        .collect();
    let prog = progress(&st, &paths)?;
    for r in &mut rows {
        let path = r.get_str("path").map(Py::to_str).unwrap_or_default();
        let uid = r
            .get_str("uid")
            .filter(|u| u.truthy())
            .map(Py::to_str)
            .unwrap_or_default();
        let sent = sending
            .get_str(&uid)
            .filter(|v| v.truthy())
            .or_else(|| sending.get_str(&path))
            .cloned();
        r.insert(s("sending"), sent.unwrap_or(Py::None));
        let seen = seen_all.get_str(&path).cloned().unwrap_or(Py::None);
        r.insert(s("seen"), seen.clone());
        let kind = if fusion_reads::storage::looks_remote(&path, &me.api.env) {
            "remote"
        } else {
            "local"
        };
        r.insert(s("kind"), s(kind));
        if let Some(v) = remote_view.get_str(&path) {
            r.insert(s("remote"), v.clone());
        }
        let mut p = prog.get_str(&path).cloned().unwrap_or(Py::None);
        if let (Py::Dict(pd), Py::Int(n)) = (&mut p, &seen) {
            let n = fusion_reads::py::py_int(&Py::Int(n.clone())).unwrap_or(0);
            if n >= 0 {
                let g = |k: &str| {
                    pd.get_str(k)
                        .and_then(|x| fusion_reads::py::py_int(x).ok())
                        .unwrap_or(0)
                };
                let waiting =
                    (n - g("done") - g("taken") - g("failed") - g("voices") - g("other")).max(0);
                pd.insert(s("waiting"), int(waiting));
            }
        }
        r.insert(s("progress"), p);
        if let Some(left) = left_all.get_str(&path) {
            r.insert(s("left_kinds"), left.clone());
        }
    }
    let inbox = SN::inbox_folders(&cfg, &me.api.env);
    let mut rec: Vec<Py> = match wst.as_ref().and_then(|x| x.get_str("recent")) {
        Some(Py::List(v)) => v.clone(),
        _ => Vec::new(),
    };
    if rec.len() < 25 {
        // (the watcher keeps only what it did since it started)
        let skip: Vec<String> = rec.iter().map(|r| at(r, "file").to_str()).collect();
        let mut folders = paths.clone();
        folders.extend(
            inbox
                .iter()
                .map(|f| f.get_str("path").map(Py::to_str).unwrap_or_default()),
        );
        rec.extend(recent(&st, &folders, 25 - rec.len(), &skip));
    }
    let (mut me_node, mut nodes) = (Py::None, Vec::new());
    if N::has_peers(&st)? {
        let ctx = N::Ctx {
            cfg: (*cfg).clone(),
            env: me.api.env.clone(),
            paths: me.api.paths.clone(),
        };
        let ident = N::identity(&ctx)?;
        me_node = dict([
            ("id", s(ident.id.as_str())),
            (
                "name",
                N::hello_info(&ctx)
                    .get_str("name")
                    .cloned()
                    .unwrap_or(Py::None),
            ),
        ]);
        for p in N::peers(&st)? {
            let p = Py::Dict(p);
            let id = at(&p, "id").to_str();
            let name = if at(&p, "name").truthy() {
                at(&p, "name").clone()
            } else {
                s(id.chars().take(7).collect::<String>())
            };
            nodes.push(dict([
                ("id", s(id)),
                ("name", name),
                ("status", at(&p, "status").clone()),
                ("last_seen", at(&p, "last_seen").clone()),
            ]));
        }
    }
    let status = wst.map_or(Py::None, |mut x| {
        x.insert(s("recent"), list(rec.clone()));
        Py::Dict(x)
    });
    let sending_now = me
        .sender
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
        .and_then(|snd| {
            snd.current
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone()
        })
        .map_or(Py::None, Py::Dict);
    let skip = match cfg.get("watch_skip") {
        Py::List(v) => list(v.clone()),
        _ => list(Vec::new()),
    };
    Ok(Reply::ok(dict([
        ("active", Py::Bool(w.is_some())),
        ("folders", list(rows.into_iter().map(Py::Dict).collect())),
        ("config_folders", list(cfg_dirs)),
        ("status", status),
        ("recent", list(rec)),
        ("nodes", list(nodes)),
        ("me", me_node),
        ("inbox", list(inbox.into_iter().map(Py::Dict).collect())),
        (
            "inbox_root",
            s(SN::inbox_root(&cfg, &me.api.env).to_string_lossy()),
        ),
        ("sending_now", sending_now),
        ("skip", skip),
    ])))
}

// ------------------------------------------------------------------------- Sonic's place

/// The Sonic server there would be (the sonic_bin setting, PYTTS_SONIC, pytts's own, on PATH, Homebrew's,
/// the Debian package's): '' when there's none.
fn sonic_exe(me: &Runtime) -> String {
    let cfg = me.api.cfg().ok();
    let mut out: Vec<String> = vec![
        cfg.as_ref()
            .map(|c| fusion_reads::py::str_or_empty(c.get("sonic_bin")))
            .unwrap_or_default(),
        me.api
            .env
            .get("PYTTS_SONIC")
            .unwrap_or_default()
            .to_string(),
        fusion_reads::api::home(&me.api)
            .join("bin")
            .join("sonic")
            .to_string_lossy()
            .into_owned(),
        path_which("sonic", &me.api.env),
    ];
    for p in [
        "/opt/homebrew/bin/sonic",
        "/usr/local/bin/sonic",
        "/home/linuxbrew/.linuxbrew/bin/sonic",
        "/usr/bin/sonic",
    ] {
        out.push(p.to_string());
    }
    for c in out.into_iter().filter(|c| !c.is_empty()) {
        let p = std::path::PathBuf::from(fusion_config::path::expanduser(&c, &me.api.env));
        if is_executable(&p) {
            return p.to_string_lossy().into_owned();
        }
    }
    String::new()
}

/// `shutil.which(name)`: on PATH.
fn path_which(name: &str, env: &fusion_config::Env) -> String {
    let path = env.get("PATH").unwrap_or_default().to_string();
    std::env::split_paths(&path)
        .map(|d| d.join(name))
        .find(|p| is_executable(p))
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn is_executable(p: &Path) -> bool {
    let Ok(m) = std::fs::metadata(p) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        m.is_file() && m.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    m.is_file()
}

pub fn sonic_status(me: &Runtime) -> Result<Py> {
    let cfg = me.api.cfg()?;
    let db = fusion_reads::py::str_or_empty(cfg.get("db"));
    let db = Path::new(&fusion_config::path::expanduser(&db, &me.api.env)).to_path_buf();
    let stem = db
        .file_stem()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let folder = db.with_file_name(format!("{stem}.sonic"));
    let indexed = rusqlite::Connection::open_with_flags(
        folder.join("state.db"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .ok()
    .and_then(|c| {
        c.query_row("SELECT COUNT(*) FROM docs", [], |r| r.get::<_, i64>(0))
            .ok()
    })
    .unwrap_or(0);
    Ok(dict([
        ("state", s("off")),
        ("ready", Py::Bool(false)),
        ("error", s("")),
        ("version", s("")),
        ("path", s(sonic_exe(me))),
        ("port", Py::None),
        ("folder", s(folder.to_string_lossy())),
        ("pid", Py::None),
        ("indexed", int(indexed)),
        ("progress", Py::None),
        ("last", Py::None),
        ("restarts", int(0)),
        ("log", s("sonic.log")),
        ("engine", cfg.get("search_engine").clone()),
    ]))
}

/// The search engine's state for the System page and GET /api/sonic: the built-in spelling index's when search
/// uses it (search_engine auto or sonic), else Sonic's (off).
pub fn search_status(me: &Runtime) -> Result<Py> {
    let cfg = me.api.cfg()?;
    if fusion_reads::near::wanted(&cfg) {
        near_status(me, &cfg)
    } else {
        sonic_status(me)
    }
}

/// The spelling index's state, in Sonic's status (`near.rs` stands in for Sonic, ADR-019).
fn near_status(me: &Runtime, cfg: &fusion_config::Settings) -> Result<Py> {
    let st = me.api.store()?;
    let idx = fusion_reads::near::active();
    let count = |q: &str| {
        fusion_reads::db::scalar(&st, q, &[])
            .ok()
            .and_then(|v| fusion_reads::db::i(&v))
            .unwrap_or(0)
    };
    let mut out = Dict::new();
    for (k, v) in [
        (
            "state",
            s(if idx.is_some() { "running" } else { "starting" }),
        ),
        ("ready", Py::Bool(idx.is_some())),
        ("error", s("")),
        ("version", s("built in (fst)")),
        ("path", s("")),
        ("port", Py::None),
        ("folder", s("")),
        ("pid", Py::None),
        (
            "indexed",
            int(count("SELECT COUNT(DISTINCT media_id) FROM segments")),
        ),
        ("progress", Py::None),
        (
            "last",
            idx.as_ref().map_or(Py::None, |i| {
                dict([
                    ("at", Py::Float(i.built)),
                    ("pushed", int(i64::try_from(i.words).unwrap_or(0))),
                    ("removed", int(0)),
                    ("seconds", Py::Float(pycompat::round_float(i.seconds, 2))),
                    ("words", int(i64::try_from(i.words).unwrap_or(0))),
                ])
            }),
        ),
        ("restarts", int(0)),
        ("log", s("api.log")),
        ("engine", cfg.get("search_engine").clone()),
    ] {
        out.insert(s(k), v);
    }
    if idx.is_some() {
        out.insert(
            s("objects"),
            dict([
                ("lines", int(count("SELECT COUNT(*) FROM segments"))),
                ("recs", int(count("SELECT COUNT(*) FROM media"))),
            ]),
        );
    }
    Ok(Py::Dict(out))
}

fn sonic_act(me: &Runtime, req: &Request) -> Result<Reply> {
    let cfg = me.api.cfg()?;
    if fusion_reads::near::wanted(&cfg) {
        // (built in: nothing to install, start or stop; the index is built again on request)
        return match req.param("action") {
            "install" => Err(PyError::new(
                "ValueError",
                "spelled-otherwise search is built into fusion: nothing to install",
            )),
            "start" | "restart" | "reindex" => {
                fusion_reads::near::rebuild(&me.api.store()?)?;
                near_status(me, &cfg).map(Reply::ok)
            }
            "stop" => near_status(me, &cfg).map(Reply::ok),
            _ => Err(PyError::new(
                "ValueError",
                "Sonic can install, start, stop, restart or reindex",
            )),
        };
    }
    match req.param("action") {
        "install" | "start" | "restart" => Err(PyError::new(
            "ValueError",
            "spelled-otherwise search is being built into fusion: Sonic doesn't run with this one",
        )),
        "stop" => sonic_status(me).map(Reply::ok),
        "reindex" => Err(PyError::new("ValueError", "Sonic isn't running")),
        _ => Err(PyError::new(
            "ValueError",
            "Sonic can install, start, stop, restart or reindex",
        )),
    }
}

/// Words in the transcripts that begin like the last word typed (the spelling index), for the search box.
fn suggest(req: &Request) -> Result<Reply> {
    let q = req.q("q").unwrap_or_default();
    let last = pycompat::re!(r"([^\W_][\w'’]*)$")
        .search(q)
        .and_then(|m| m.group(1).map(str::to_string));
    let idx = fusion_reads::near::active();
    let Some((word, idx)) = last.filter(|w| w.chars().count() >= 2).zip(idx.clone()) else {
        return Ok(Reply::ok(dict([
            ("words", list(Vec::new())),
            ("engine", s(if idx.is_some() { "sonic" } else { "sqlite" })),
        ])));
    };
    let limit = req.int_query("limit", 8)?;
    let words = fusion_reads::near::suggest(&idx, &word, usize::try_from(limit).unwrap_or(1));
    Ok(Reply::ok(dict([
        ("words", fusion_reads::py::strs(&words)),
        ("word", s(word)),
        ("engine", s("sonic")),
    ])))
}

pub fn route(me: &Runtime, route: &str, req: &Request) -> Option<Result<Reply>> {
    Some(match route {
        "GET /api/watch" => status(me),
        "GET /api/sonic" => search_status(me).map(Reply::ok),
        "POST /api/sonic/{action}" => sonic_act(me, req),
        "GET /api/search/suggest" => suggest(req),
        _ => return None,
    })
}
