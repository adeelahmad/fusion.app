//! The storage routes that need the server's own parts (web/storage_api.py): installing rclone and
//! copying between remotes (jobs), sharing a remote with the nodes (the node service), the default
//! store's copier and the snapshots (the server's Copier and Snapshotter), uploads (multipart). The
//! server makes one `StorageMore` with the lift (unit 14) and sends these routes here; the other 15
//! are fusion_reads::storage_api.

use std::io::Write as _;
use std::sync::{Arc, Mutex};

use fusion_catalogue::Store;
use fusion_config::{PyError, Result};
use fusion_nodes::nodes_api::NodesApi;
use fusion_reads::api::{Api, Reply, Request};
use fusion_reads::jobs::{self, Job};
use fusion_reads::py::{int, s};
use fusion_reads::storage as ST;
use pycompat::{Dict, Py};

use crate::copies::{self as CP, Copier};
use crate::offsite::{self as O, Snapshotter};

pub const ROUTES: [&str; 9] = [
    "POST /api/storage/rclone/install",
    "POST /api/storage/remotes/{name}/share",
    "GET /api/storage/copies",
    "POST /api/storage/copies/run",
    "GET /api/storage/snapshots",
    "POST /api/storage/snapshots/now",
    "POST /api/storage/stores/lock",
    "POST /api/storage/upload",
    "POST /api/storage/copy",
];

fn d(pairs: Vec<(&str, Py)>) -> Dict {
    let mut out = Dict::new();
    for (k, v) in pairs {
        out.insert(s(k), v);
    }
    out
}

fn get<'a>(m: &'a Dict, k: &str) -> &'a Py {
    m.get_str(k).unwrap_or(&Py::None)
}

/// `call(fn)`: what rclone says when it fails, as a ValueError (shown to the person).
fn call<T>(r: Result<T>) -> Result<T> {
    r.map_err(|e| {
        if e.kind == "RcloneError" {
            PyError::new("ValueError", e.message)
        } else {
            e
        }
    })
}

fn value_error(m: impl Into<String>) -> PyError {
    PyError::new("ValueError", m.into())
}

/// The server's side of these routes.
pub struct StorageMore {
    api: Arc<Api>,
    rt: tokio::runtime::Handle,
    pub copier: Mutex<Option<Arc<Copier>>>,
    pub snapshots: Mutex<Option<Arc<Snapshotter>>>,
    nodes: Option<Arc<NodesApi>>,
}

impl StorageMore {
    pub fn new(api: Arc<Api>, nodes: Option<Arc<NodesApi>>) -> Arc<StorageMore> {
        Arc::new(StorageMore {
            api,
            rt: tokio::runtime::Handle::current(),
            copier: Mutex::new(None),
            snapshots: Mutex::new(None),
            nodes,
        })
    }

    fn here(&self) -> Result<O::Here> {
        Ok(O::Here::new(
            (*self.api.cfg()?).clone(),
            self.api.env.clone(),
            fusion_reads::api::home(&self.api),
        ))
    }

    fn job(
        self: &Arc<Self>,
        kind: &str,
        title: &str,
        work: impl Fn(&Arc<StorageMore>, &Arc<Job>) -> Result<Py> + Send + Sync + 'static,
    ) -> Reply {
        let me = self.clone();
        let job = jobs::new_job(&self.api, kind, title, Arc::new(move |job| work(&me, job)));
        Reply::ok(Py::Dict(d(vec![("job", s(&job.id))])))
    }

    pub async fn handle(
        self: &Arc<Self>,
        st: &Arc<Store>,
        route: &str,
        req: &Request,
    ) -> Option<Result<Reply>> {
        if !ROUTES.contains(&route) {
            return None;
        }
        Some(match route {
            "POST /api/storage/remotes/{name}/share" => self.share(st, req).await,
            _ => self.plain(st, route, req),
        })
    }

    fn plain(self: &Arc<Self>, st: &Arc<Store>, route: &str, req: &Request) -> Result<Reply> {
        let here = self.here()?;
        let c = ST::Ctx {
            cfg: &here.cfg,
            env: &here.env,
            home: &here.home,
        };
        Ok(match route {
            "POST /api/storage/rclone/install" => {
                self.job("rclone", "Installing rclone", |me, job| {
                    let here = me.here()?;
                    let path = ST::install(&here.home, &|m: &str| job.add(Py::Dict(note(m))))?;
                    let c = ST::Ctx {
                        cfg: &here.cfg,
                        env: &here.env,
                        home: &here.home,
                    };
                    Ok(Py::Dict(d(vec![
                        ("path", s(&path)),
                        ("version", s(ST::version(&c))),
                    ])))
                })
            }
            "GET /api/storage/copies" => {
                // the default store: what's copied there, what's failing, and the copier's last round
                let mut out = CP::status(st, &here.cfg)?;
                // whether a place can be locked (there's a key), and what is in places that were the default before
                out.insert(s("key"), Py::Bool(crate::backup::local(&here).is_some()));
                out.insert(s("elsewhere"), Py::List(CP::elsewhere(st, &here.cfg)?));
                let copier = self
                    .copier
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .clone();
                out.insert(s("layout"), here.cfg.get("archive_layout").clone());
                out.insert(
                    s("outputs"),
                    Py::Bool(here.cfg.get("archive_outputs").truthy()),
                );
                out.insert(
                    s("running"),
                    Py::Bool(copier.as_ref().is_some_and(|x| x.running())),
                );
                out.insert(
                    s("last"),
                    Py::Dict(copier.map(|x| x.last()).unwrap_or_default()),
                );
                Reply::ok(Py::Dict(out))
            }
            "POST /api/storage/copies/run" => {
                CP::store_of(&here.cfg)?; // (a bad setting says so before anything starts)
                let set = pycompat::strip(&fusion_reads::py::str_or_empty(
                    here.cfg.get("archive_store"),
                ))
                .to_string();
                if set.is_empty() {
                    return Err(value_error("no default store yet: pick one first"));
                }
                self.job("copies", &format!("Copying to {set}"), |me, job| {
                    me.copy_all(job)
                })
            }
            "POST /api/storage/stores/lock" => {
                let at = fusion_reads::py::str_or_empty(get(&req.json()?, "place"));
                let store = call(crate::locked_store::lock(&here, &at))?;
                Reply::ok(Py::Dict(d(vec![("store", s(store))])))
            }
            "GET /api/storage/snapshots" => {
                // where snapshots go, the last one (or what went wrong), and this machine's there (?all=1: all)
                let mut out = O::status(&here)?;
                let taking = self
                    .snapshots
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .as_ref()
                    .is_some_and(|x| x.taking());
                out.insert(s("taking"), Py::Bool(taking));
                // whether the next one leaves locked (with this computer's key, or by the store itself)
                let locks = crate::backup::local(&here).is_some()
                    || O::store_is_locked(&here, &get(&out, "place").to_str()).unwrap_or(false);
                out.insert(s("locked"), Py::Bool(locks));
                out.insert(s("list"), Py::List(Vec::new()));
                if get(&out, "place").truthy() && !ST::exe(&c).is_empty() {
                    let listed = call(if req.q("all").is_some_and(|x| !x.is_empty()) {
                        O::everywhere(&here)
                    } else {
                        O::listing(&here, None)
                    });
                    match listed {
                        Ok(rows) => out.insert(
                            s("list"),
                            Py::List(rows.into_iter().map(Py::Dict).collect()),
                        ),
                        Err(e) if e.kind == "ValueError" => {
                            out.insert(s("list_error"), s(&e.message))
                        }
                        Err(e) => return Err(e),
                    }
                }
                Reply::ok(Py::Dict(out))
            }
            "POST /api/storage/snapshots/now" => {
                if O::place(&here).is_empty() {
                    return Err(value_error(
                        "no place for snapshots yet: pick a default store first (or set snapshot_store)",
                    ));
                }
                if let Some(why) = call(O::held_back(&here))? {
                    return Err(value_error(why));
                }
                let Some(snap) = self
                    .snapshots
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .clone()
                else {
                    return Err(value_error("snapshots aren't running in this app"));
                };
                self.job("snapshot", "Snapshot of the catalogue", move |me, job| {
                    job.add(Py::Dict(progress(int(0), Py::None)));
                    let (j1, j2) = (job.clone(), job.clone());
                    let got = me.rt.block_on(snap.now(
                        true,
                        Some(Arc::new(move |m: &str| j1.add(Py::Dict(note(m))))),
                        Some(Arc::new(move |a: u64, b: u64| {
                            j2.add(Py::Dict(progress(int(a as i64), int(b as i64))))
                        })),
                    ));
                    match got {
                        Ok(r) => Ok(Py::Dict(r)),
                        Err(e) if e.is(&["OffsiteError", "RcloneError"]) => {
                            Err(value_error(e.message))
                        }
                        Err(e) => Err(e),
                    }
                })
            }
            "POST /api/storage/upload" => {
                fusion_reads::rest::asked();
                Reply::ok(Py::Dict(upload(&c, req)?))
            }
            "POST /api/storage/copy" => {
                let body = req.json()?;
                let mut srcs = Vec::new();
                for p in fusion_reads::py::iter_or_empty(body.get_str("paths"))? {
                    srcs.push(remote_path(&c, &p.to_str(), false)?);
                }
                let to = remote_path(&c, &fusion_reads::py::str_or_empty(get(&body, "to")), true)?;
                if srcs.is_empty() {
                    return Err(value_error("nothing to copy"));
                }
                let n = srcs.len();
                let title = format!("Copying {n} item{} to {to}", if n != 1 { "s" } else { "" });
                self.job("storage", &title, move |me, job| {
                    let here = me.here()?;
                    let c = ST::Ctx {
                        cfg: &here.cfg,
                        env: &here.env,
                        home: &here.home,
                    };
                    let mut done = Vec::new();
                    for (i, src) in srcs.iter().enumerate() {
                        job.add(Py::Dict(progress(int(i as i64), int(n as i64))));
                        let name = base_name(src);
                        let dest = join(&to, &name);
                        let st = ST::run_json(
                            &c,
                            &["lsjson", "--stat", "--no-mimetype", src],
                            60.0,
                            None,
                        )?;
                        let is_dir = matches!(&st, Py::Dict(x) if get(x, "IsDir").truthy());
                        job.add(Py::Dict(note(&format!("{src} -> {dest}"))));
                        ST::run(
                            &c,
                            &[if is_dir { "copy" } else { "copyto" }, src, &dest],
                            86400.0,
                            true,
                            None,
                        )?;
                        done.push(s(&dest));
                    }
                    job.add(Py::Dict(progress(int(n as i64), int(n as i64))));
                    Ok(Py::Dict(d(vec![("copied", Py::List(done))])))
                })
            }
            _ => return Err(PyError::new("KeyError", route.to_string())),
        })
    }

    /// Copy everything that's missing to the default store now (the job's work).
    fn copy_all(&self, job: &Arc<Job>) -> Result<Py> {
        let here = self.here()?;
        let c = ST::Ctx {
            cfg: &here.cfg,
            env: &here.env,
            home: &here.home,
        };
        // its own connection: waiting to write holds up nothing else
        let st = Store::new(&here.cfg.get("db").to_str())?.open()?;
        let went = (|| -> Result<Py> {
            let (mut copied, mut updated, mut failed) = (0i64, 0i64, 0i64);
            let mut errors: Vec<Py> = Vec::new();
            let todo = match CP::pending(&st, &here.cfg, 1_000_000)?.len() {
                0 => Py::None,
                n => int(n as i64),
            };
            job.add(Py::Dict(progress(int(0), todo.clone())));
            loop {
                let base = copied + updated + failed;
                let log = |m: &str| job.add(Py::Dict(note(m)));
                let tick = |done: usize, _: usize| {
                    job.add(Py::Dict(progress(int(base + done as i64), todo.clone())))
                };
                let hooks = CP::Hooks {
                    log: Some(&log),
                    progress: Some(&tick),
                    ..CP::Hooks::default()
                };
                let res = CP::run(&st, &c, &hooks, 50)?;
                let n = |k: &str| fusion_reads::db::i(get(&res, k)).unwrap_or(0);
                copied += n("copied");
                updated += n("updated");
                failed += n("failed");
                if let Py::List(e) = get(&res, "errors") {
                    errors.extend(e.iter().take(20).cloned());
                }
                if n("copied") == 0 && n("updated") == 0 {
                    break;
                }
            }
            let mut out = d(vec![
                ("copied", int(copied)),
                ("updated", int(updated)),
                ("failed", int(failed)),
                ("errors", Py::List(errors)),
            ]);
            for (k, v) in CP::status(&st, &here.cfg)?.iter() {
                out.insert(k.clone(), v.clone());
            }
            Ok(Py::Dict(out))
        })();
        let _ = st.close();
        went
    }

    /// Set this remote (and the ones it's built on) up on every node, or those given, over the nodes'
    /// encrypted link: {nodes: [{id, name, results | error}]}.
    async fn share(self: &Arc<Self>, st: &Arc<Store>, req: &Request) -> Result<Reply> {
        let here = self.here()?;
        let c = ST::Ctx {
            cfg: &here.cfg,
            env: &here.env,
            home: &here.home,
        };
        let body = req.json()?;
        let sections = call(ST::export_remote(&c, req.param("name")))?;
        let want: Vec<String> = fusion_reads::py::iter_or_empty(body.get_str("nodes"))?
            .iter()
            .map(Py::to_str)
            .collect();
        let peers: Vec<Dict> = fusion_nodes::nodes::peers(st)?
            .into_iter()
            .filter(|p| want.is_empty() || want.contains(&get(p, "id").to_str()))
            .collect();
        if peers.is_empty() {
            return Err(value_error("no nodes to share it with (Nodes adds them)"));
        }
        let Some(nodes) = &self.nodes else {
            return Err(value_error("nodes aren't running in this app"));
        };
        let svc = nodes.ready().await?;
        let mut out = Vec::new();
        for p in peers {
            let id = get(&p, "id").to_str();
            let name = match get(&p, "name") {
                v if v.truthy() => v.clone(),
                _ => s(id.chars().take(7).collect::<String>()),
            };
            let mut row = d(vec![("id", s(&id)), ("name", name)]);
            let msg = d(vec![
                ("t", s("remotes")),
                ("sections", Py::List(sections.clone())),
                ("replace", Py::Bool(get(&body, "replace").truthy())),
            ]);
            match svc.ask(&id, msg, 120.0).await {
                Ok(got) if get(&got, "error").truthy() => {
                    row.insert(s("error"), s(get(&got, "error").to_str()))
                }
                Ok(got) => row.insert(
                    s("results"),
                    match get(&got, "results") {
                        v if v.truthy() => v.clone(),
                        _ => Py::Dict(Dict::new()),
                    },
                ),
                // offline, or an older pytts there
                Err(e) => row.insert(s("error"), s(fusion_nodes::peer::described(&e))),
            }
            out.push(Py::Dict(row));
        }
        Ok(Reply::ok(Py::Dict(d(vec![("nodes", Py::List(out))]))))
    }
}

fn note(m: &str) -> Dict {
    d(vec![("type", s("note")), ("text", s(m))])
}

fn progress(done: Py, total: Py) -> Dict {
    d(vec![
        ("type", s("progress")),
        ("done", done),
        ("total", total),
    ])
}

fn join(folder: &str, name: &str) -> String {
    if folder.ends_with(':') || folder.ends_with('/') {
        format!("{folder}{name}")
    } else {
        format!("{folder}/{name}")
    }
}

/// `src.rsplit("/", 1)[-1].split(":", 1)[-1]`.
fn base_name(src: &str) -> String {
    let last = src.rsplit('/').next().unwrap_or(src);
    last.split_once(':')
        .map_or(last, |(_, rest)| rest)
        .to_string()
}

/// A path in one of the remotes set up here (remote:path), nothing else.
fn remote_path(c: &ST::Ctx, path: &str, folder: bool) -> Result<String> {
    let path = pycompat::strip(path).to_string();
    let names: Vec<String> = ST::remotes(c)?
        .iter()
        .map(|r| fusion_reads::py::get_or_none(r, "name").to_str())
        .collect();
    if !ST::is_remote(&path, Some(&names)) {
        return Err(value_error(format!(
            "not a path in a remote set up here (remote:path): {path}"
        )));
    }
    let (_, rest) = ST::split(&path)?;
    if rest.split('/').any(|p| p == "..") {
        return Err(value_error("no .. in paths"));
    }
    if !folder && rest.is_empty() {
        return Err(value_error("a file, not the remote itself"));
    }
    Ok(path)
}

/// Files from the browser into a remote folder (?path=remote:folder), each through rclone rcat.
fn upload(c: &ST::Ctx, req: &Request) -> Result<Dict> {
    upload_from(
        c,
        req.q("path").unwrap_or_default(),
        req.header("content-type"),
        &mut req.body.as_slice(),
    )
}

/// `upload`, the body read as it comes (the front door streams it here): each file streamed to rclone rcat as
/// its part arrives, so a file of any size never sits in memory.
pub fn upload_from(
    c: &ST::Ctx,
    path: &str,
    content_type: Option<&str>,
    body: &mut dyn std::io::Read,
) -> Result<Dict> {
    let folder = remote_path(c, path, true)?;
    let rc = ST::exe(c);
    if rc.is_empty() {
        return Err(value_error(
            "rclone isn't installed (Storage > Install rclone)",
        ));
    }
    let content_type =
        content_type.ok_or_else(|| fusion_config::PyError::new("KeyError", "Content-Type"))?;
    let mut parts = crate::multipart::PartReader::new(content_type, body)?;
    let mut done = Vec::new();
    while let Some(filename) = parts.next_part()? {
        let name = filename.map(|f| {
            let unquoted = crate::multipart::unquote(&f).replace('\\', "/");
            pycompat::strip(unquoted.rsplit('/').next().unwrap_or("")).to_string()
        });
        let Some(name) = name.filter(|n| !n.is_empty() && n != "." && n != "..") else {
            parts.body(&mut |_| {})?; // (not a file: read past)
            continue;
        };
        let dest = join(&folder, &name);
        let conf = ST::conf(c).to_string_lossy().to_string();
        let mut child = std::process::Command::new(&rc)
            .args(["--config", &conf, "rcat", &dest])
            .envs(ST::env(c))
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .map_err(|e| fusion_config::path::os_error(&e, &rc))?;
        let drain = |p: Option<Box<dyn std::io::Read + Send>>| {
            std::thread::spawn(move || {
                let mut buf = Vec::new();
                if let Some(mut p) = p {
                    let _ = p.read_to_end(&mut buf);
                }
                buf
            })
        };
        let out = drain(
            child
                .stdout
                .take()
                .map(|x| Box::new(x) as Box<dyn std::io::Read + Send>),
        );
        let err = drain(
            child
                .stderr
                .take()
                .map(|x| Box::new(x) as Box<dyn std::io::Read + Send>),
        );
        let mut stdin = child.stdin.take();
        let sent = parts.body(&mut |chunk| {
            if let Some(i) = stdin.as_mut()
                && i.write_all(chunk).is_err()
            {
                stdin = None; // rclone stopped: what it said comes below
            }
        });
        drop(stdin);
        let size = match sent {
            Ok(n) => n,
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(e);
            }
        };
        let status = child
            .wait()
            .map_err(|e| fusion_config::path::os_error(&e, &rc))?;
        let _ = out.join();
        let err = err.join().unwrap_or_default();
        if !status.success() {
            let err = String::from_utf8_lossy(&err).to_string();
            let err = pycompat::strip(&err);
            let tail: String = err
                .chars()
                .rev()
                .take(300)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect();
            return Err(value_error(format!("rclone rcat {dest}: {tail}")));
        }
        done.push(Py::Dict(d(vec![
            ("path", s(&dest)),
            ("size", int(i64::try_from(size).unwrap_or(i64::MAX))),
        ])));
    }
    parts.drain();
    fusion_reads::logs::info(&format!(
        "storage: uploaded {} file(s) to {folder}",
        done.len()
    ));
    Ok(d(vec![("uploaded", Py::List(done))]))
}
