//! The Rust side of rust/tools/stores_parity.py: the default store's copier and the snapshots, a
//! step at a time. The first line on stdin is {"home", "flags"}; each line after is a step
//! ({"do": ...}) and gets one line back: {"ok": result} or {"error": "Type: msg"}.

use std::io::BufRead;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use fusion_catalogue::Store;
use fusion_config::settings::Settings;
use fusion_config::{Env, Paths, PyError, Result};
use fusion_nodes::peer;
use fusion_reads::storage as ST;
use fusion_stores::{copies as CP, offsite as O};
use pycompat::{Dict, Py};

fn s(t: &str) -> Py {
    Py::Str(t.into())
}

fn get<'a>(d: &'a Dict, k: &str) -> &'a Py {
    d.get_str(k).unwrap_or(&Py::None)
}

fn dict_of(v: &Py) -> Dict {
    match v {
        Py::Dict(d) => d.clone(),
        _ => Dict::new(),
    }
}

struct Probe {
    cfg: Settings,
    env: Env,
    home: PathBuf,
    logs: Arc<Mutex<Vec<Py>>>,
    copier: Option<Arc<CP::Copier>>,
    snaps: Option<Arc<O::Snapshotter>>,
}

impl Probe {
    fn here(&self) -> O::Here {
        O::Here::new(self.cfg.clone(), self.env.clone(), self.home.clone())
    }

    fn store(&self) -> Result<Store> {
        Store::new(&self.cfg.get("db").to_str())?.open()
    }
}

fn list(rows: Vec<Dict>) -> Py {
    Py::List(rows.into_iter().map(Py::Dict).collect())
}

async fn step(p: &mut Probe, st: &Dict) -> Result<Py> {
    let ctx = ST::Ctx {
        cfg: &p.cfg,
        env: &p.env,
        home: &p.home,
    };
    let logs = p.logs.clone();
    let note = move |m: &str| logs.lock().unwrap_or_else(|e| e.into_inner()).push(s(m));
    Ok(match get(st, "do").to_str().as_str() {
        "store_of" => s(&CP::store_of(&p.cfg)?),
        "relative" => {
            let mut out = Vec::new();
            for layout in match get(st, "layouts") {
                Py::List(x) => x.clone(),
                _ => Vec::new(),
            } {
                let mut cfg = p.cfg.clone();
                cfg.set("archive_layout", layout.clone());
                for row in match get(st, "rows") {
                    Py::List(x) => x.clone(),
                    _ => Vec::new(),
                } {
                    out.push(match CP::relative(&cfg, &dict_of(&row)) {
                        Ok(r) => s(&r),
                        Err(e) => s(&format!("error {}", peer::described(&e))),
                    });
                }
            }
            Py::List(out)
        }
        "pending" => {
            let store = p.store()?;
            let got = CP::pending(
                &store,
                &p.cfg,
                fusion_reads::py::py_int(get(st, "limit")).unwrap_or(100),
            );
            let _ = store.close();
            list(got?)
        }
        "status" => {
            let store = p.store()?;
            let got = CP::status(&store, &p.cfg);
            let _ = store.close();
            Py::Dict(got?)
        }
        "run" => {
            let store = p.store()?;
            let seen: Mutex<Vec<Py>> = Mutex::default();
            let progress = |a: usize, b: usize| {
                seen.lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push(Py::List(vec![
                        Py::Int((a as i64).into()),
                        Py::Int((b as i64).into()),
                    ]))
            };
            let doing = |n: Option<&str>| {
                seen.lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push(n.map_or(Py::None, s));
            };
            let hooks = CP::Hooks {
                log: Some(&note),
                progress: Some(&progress),
                doing: Some(&doing),
                ..CP::Hooks::default()
            };
            let got = CP::run(
                &store,
                &ctx,
                &hooks,
                fusion_reads::py::py_int(get(st, "limit")).unwrap_or(100),
            );
            let _ = store.close();
            let seen = std::mem::take(&mut *seen.lock().unwrap_or_else(|e| e.into_inner()));
            Py::List(vec![Py::Dict(got?), Py::List(seen)])
        }
        "copier_poke" => {
            let c = p.copier.get_or_insert_with(|| {
                let logs = p.logs.clone();
                CP::Copier::new(
                    p.cfg.clone(),
                    p.env.clone(),
                    p.home.clone(),
                    Arc::new(move |m: &str| {
                        logs.lock().unwrap_or_else(|e| e.into_inner()).push(s(m))
                    }),
                    fusion_reads::py::py_float(get(st, "every")).unwrap_or(300.0),
                )
            });
            c.poke();
            Py::None
        }
        "copier_wait" => {
            if let Some(c) = &p.copier {
                for _ in 0..600 {
                    let last = c.last();
                    if !last.is_empty() && c.copying().is_none() {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            }
            Py::None
        }
        "copier_pause" => {
            if let Some(c) = &p.copier {
                c.pause(get(st, "now").truthy());
            }
            Py::None
        }
        "copier_resume" => {
            if let Some(c) = &p.copier {
                c.resume();
            }
            Py::None
        }
        "copier_stop" => {
            if let Some(c) = p.copier.take() {
                c.stop().await;
            }
            Py::None
        }
        "copier_status" => match &p.copier {
            Some(c) => {
                let mut out = Dict::new();
                out.insert(s("last"), Py::Dict(c.last()));
                out.insert(s("copying"), c.copying().map_or(Py::None, |x| s(&x)));
                out.insert(s("paused"), Py::Bool(c.paused()));
                Py::Dict(out)
            }
            None => Py::None,
        },
        "place" => s(&O::place(&p.here())),
        "machine" => s(&O::machine(&p.here())),
        "mine" => s(&O::mine(&p.here())),
        "parts" => Py::List(
            O::parts(&p.here())
                .into_iter()
                .map(|(n, f)| Py::List(vec![s(&n), s(&f.to_string_lossy())]))
                .collect(),
        ),
        "signature" => s(&O::signature(&p.here())),
        "take" => {
            let here = p.here();
            let logs = p.logs.clone();
            let force = get(st, "force").truthy();
            tokio::task::spawn_blocking(move || {
                let note = |m: &str| logs.lock().unwrap_or_else(|e| e.into_inner()).push(s(m));
                O::take(&here, &note, None, None, force)
            })
            .await
            .map_err(|e| PyError::new("RuntimeError", e.to_string()))?
            .map(Py::Dict)?
        }
        "listing" => {
            let at = get(st, "where").to_str();
            list(O::listing(
                &p.here(),
                if get(st, "where").truthy() {
                    Some(at.as_str())
                } else {
                    None
                },
            )?)
        }
        "everywhere" => list(O::everywhere(&p.here())?),
        "manifest" => {
            let at = get(st, "where").to_str();
            Py::Dict(O::manifest(
                &p.here(),
                &get(st, "name").to_str(),
                if get(st, "where").truthy() {
                    Some(at.as_str())
                } else {
                    None
                },
            )?)
        }
        "offsite_status" => Py::Dict(O::status(&p.here())?),
        "due" => Py::Bool(O::due(&p.here())?),
        "restore" => {
            let name = if get(st, "name").truthy() {
                get(st, "name").to_str()
            } else {
                String::new()
            };
            let source = if get(st, "source").truthy() {
                get(st, "source").to_str()
            } else {
                String::new()
            };
            Py::Dict(O::restore(
                &p.here(),
                &name,
                &source,
                get(st, "force").truthy(),
                &|| Ok(Default::default()),
                &note,
            )?)
        }
        "in_use" => Py::List(
            O::in_use(Path::new(&get(st, "db").to_str()))
                .into_iter()
                .map(|x| s(&x))
                .collect(),
        ),
        "snap_now" => {
            let snap = p
                .snaps
                .get_or_insert_with(|| {
                    let logs = p.logs.clone();
                    O::Snapshotter::new(
                        O::Here::new(p.cfg.clone(), p.env.clone(), p.home.clone()),
                        Arc::new(move |m: &str| {
                            logs.lock().unwrap_or_else(|e| e.into_inner()).push(s(m))
                        }),
                        None,
                        None,
                        60.0,
                    )
                })
                .clone();
            Py::Dict(snap.now(get(st, "force").truthy(), None, None).await?)
        }
        "logs" => Py::List(std::mem::take(
            &mut *p.logs.lock().unwrap_or_else(|e| e.into_inner()),
        )),
        other => return Err(PyError::new("ValueError", format!("unknown step {other}"))),
    })
}

#[tokio::main]
async fn main() {
    let mut lines = std::io::stdin().lock().lines();
    let first = lines.next().and_then(|l| l.ok()).unwrap_or_default();
    let Ok(Py::Dict(conf)) = pycompat::json_loads(&first) else {
        println!("{{\"error\": \"ValueError: no setup\"}}");
        return;
    };
    let mut env = Env::process();
    env.set("PYTTS_HOME", &get(&conf, "home").to_str());
    let paths = Paths::from_env(&env);
    let cfg = match fusion_config::settings::load(get(&conf, "flags"), None, &paths, &env) {
        Ok((cfg, _)) => cfg,
        Err(e) => {
            println!("{}", reply(Err(e)));
            return;
        }
    };
    let home = PathBuf::from(paths.home.to_string());
    let mut probe = Probe {
        cfg,
        env,
        home,
        logs: Arc::default(),
        copier: None,
        snaps: None,
    };
    for line in lines {
        let Ok(line) = line else { break };
        let answer = match pycompat::json_loads(&line) {
            Ok(Py::Dict(st)) => step(&mut probe, &st).await,
            _ => Err(PyError::new("ValueError", "not a step")),
        };
        println!("{}", reply(answer));
    }
}

fn reply(r: Result<Py>) -> String {
    let mut out = Dict::new();
    match r {
        Ok(v) => out.insert(s("ok"), v),
        Err(e) => out.insert(s("error"), s(&peer::described(&e))),
    };
    peer::wire_json(&Py::Dict(out)).unwrap_or_default()
}
