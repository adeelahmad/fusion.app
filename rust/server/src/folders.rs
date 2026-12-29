//! The watched folders' actions (pytts/web/server.py `_watch_options`, `watch_add`, `watch_change`,
//! `watch_remove`, `watch_scan`, `watch_retry`, `watch_stop`): a folder's options checked (its filters, what's
//! done before transcribing, the nodes that watch it), added, changed, forgotten; looking now, taking files
//! again, stopping the run.

use fusion_config::{PyError, Result};
use fusion_nodes::nodes as N;
use fusion_reads::api::{Reply, Request};
use fusion_reads::db;
use fusion_reads::py::{dict, get_or_none as at, int, list, s};
use fusion_reads::storage as ST;
use pycompat::{Dict, Py};

use crate::runtime::Runtime;

fn value_error(m: impl Into<String>) -> PyError {
    PyError::new("ValueError", m)
}

const DSP_STEPS: [&str; 3] = ["declick", "declip", "dehum"];
const MODEL_STEPS: [&str; 5] = ["gtcrn", "isolate", "lavasr", "vocals", "audiosep"];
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
const PRESETS: [&str; 5] = ["standard", "quiet", "whispers", "noisy", "as_recorded"];

fn choices(k: &str) -> &'static [&'static str] {
    match k {
        "denoise" => &["light", "off"],
        "denoiser" => &["gtcrn", "isolate"],
        "level" => &["auto", "normal", "strong", "whisper", "off"],
        "silence" => &["auto", "normal", "gentle", "off"],
        _ => &[],
    }
}

/// audio.py `parse_steps`: 'declip, gtcrn, audiosep:a woman speaking' checked.
fn parse_steps(spec: &str) -> Result<()> {
    for raw in spec.split(',') {
        let raw = raw.trim();
        if raw.is_empty() || ["off", "none", "auto"].contains(&raw.to_lowercase().as_str()) {
            continue;
        }
        let name = raw.split(':').next().unwrap_or("").trim().to_lowercase();
        let name = match name.as_str() {
            "denoise" | "nr" => "gtcrn".to_string(),
            "superres" | "sr" | "bwe" => "lavasr".to_string(),
            "demucs" | "voice" => "vocals".to_string(),
            "isolator" | "voice-isolator" | "inworld" => "isolate".to_string(),
            _ => name,
        };
        if !DSP_STEPS.contains(&name.as_str()) && !MODEL_STEPS.contains(&name.as_str()) {
            let all: Vec<&str> = DSP_STEPS
                .iter()
                .chain(MODEL_STEPS.iter())
                .copied()
                .collect();
            return Err(value_error(format!(
                "unknown enhance step {}; choose from {} or auto",
                pycompat::str_repr(&name),
                all.join(", ")
            )));
        }
    }
    Ok(())
}

/// prep.py `clean`: what's done before transcribing, checked.
pub fn prep_clean(prep: &Py) -> Result<Dict> {
    let mut out = Dict::new();
    let Py::Dict(p) = prep else {
        return if matches!(prep, Py::None) || matches!(prep, Py::Str(t) if t.is_empty()) {
            Ok(out)
        } else {
            Err(value_error("before transcribing: a set of options"))
        };
    };
    let preset = pycompat::strip(
        &p.get_str("preset")
            .filter(|v| v.truthy())
            .map(Py::to_str)
            .unwrap_or_default(),
    )
    .to_lowercase();
    if !preset.is_empty() {
        if !PRESETS.contains(&preset.as_str()) && preset != "custom" {
            return Err(value_error(format!(
                "before transcribing: no preset called {preset} ({}, custom)",
                PRESETS.join(", ")
            )));
        }
        out.insert(s("preset"), s(preset));
    }
    for k in PREP_KEYS {
        let Some(v) = p
            .get_str(k)
            .filter(|v| !matches!(v, Py::None) && !matches!(v, Py::Str(t) if t.is_empty()))
        else {
            continue;
        };
        let value = match k {
            "prepare" | "vad" => Py::Bool(v.truthy()),
            "vad_threshold" => {
                let bad = || value_error("speech detection: a number between 0.05 and 0.95");
                let x = fusion_reads::py::py_float(v).map_err(|_| bad())?;
                if !(0.05..=0.95).contains(&x) {
                    return Err(bad());
                }
                Py::Float(pycompat::round_float(x, 3))
            }
            "enhance" => {
                let spec = pycompat::strip(&v.to_str()).to_string();
                if !["off", "auto"].contains(&spec.to_lowercase().as_str()) {
                    parse_steps(&spec)?;
                }
                s(spec)
            }
            _ => {
                let x = pycompat::strip(&v.to_str()).to_lowercase();
                if !choices(k).contains(&x.as_str()) {
                    return Err(value_error(format!(
                        "{k}: one of {}",
                        choices(k).join(", ")
                    )));
                }
                s(x)
            }
        };
        out.insert(s(k), value);
    }
    Ok(out)
}

/// watchfilter.py `clean_options`: a folder's filter options, checked.
fn clean_options(opts: &Dict) -> Result<Dict> {
    let mut out = opts.clone();
    for k in ["ignore", "only"] {
        if let Some(v) = out.get_str(k).cloned() {
            let pats = fusion_reads::watchfilter::clean_patterns(&v);
            if pats.is_empty() {
                out.remove_str(k);
            } else {
                out.insert(s(k), list(pats.into_iter().map(s).collect()));
            }
        }
    }
    for k in ["min_size", "max_size"] {
        if let Some(v) = out.get_str(k).cloned() {
            let text = if v.truthy() {
                pycompat::strip(&v.to_str()).to_string()
            } else {
                String::new()
            };
            if text.is_empty() {
                out.remove_str(k);
            } else {
                fusion_config::filters::parse_size(&s(text.as_str()))?; // (says what's wrong, with an example)
                out.insert(s(k), s(text));
            }
        }
    }
    if let Some(v) = out.get_str("poll_minutes").cloned() {
        let x = fusion_reads::py::py_float(&v)
            .map_err(|_| value_error("check every: a number of minutes"))?;
        if !(1.0..=24.0 * 60.0).contains(&x) {
            return Err(value_error("check every: between 1 minute and a day"));
        }
        out.insert(s("poll_minutes"), Py::Float(x));
    }
    if let Some(v) = out.get_str("max_depth").cloned() {
        let x = fusion_reads::py::py_int(&v)
            .map_err(|_| value_error("folders deep: a whole number"))?;
        if !(1..=64).contains(&x) {
            return Err(value_error("folders deep: between 1 and 64"));
        }
        out.insert(s("max_depth"), Py::Int(x.into()));
    }
    for k in ["global_ignore", "upload_outputs"] {
        if let Some(v) = out.get_str(k).cloned() {
            out.insert(s(k), Py::Bool(v.truthy()));
        }
    }
    // the kinds it takes and the flows that run on them (ADR-060)
    fusion_reads::sources::clean(&mut out)?;
    Ok(out)
}

/// A folder's options, checked (its filters, and the node ones): (options, whether the folder is on another
/// node only).
fn watch_options(me: &Runtime, raw_path: &str, given: &Py) -> Result<(Dict, bool)> {
    let mut given_d = Dict::new();
    if let Py::Dict(g) = given {
        for (k, v) in g.iter().filter(|(_, v)| !matches!(v, Py::None)) {
            given_d.insert(k.clone(), v.clone());
        }
    }
    let mut opts = clean_options(&given_d)?;
    if let Some(p) = opts.get_str("prep").cloned() {
        let cleaned = prep_clean(&p)?;
        if cleaned.iter().next().is_none() {
            opts.remove_str("prep");
        } else {
            opts.insert(s("prep"), Py::Dict(cleaned));
        }
    }
    let on_remote = ST::looks_remote(raw_path, &me.api.env);
    if on_remote && opts.get_str("send_to").is_some_and(Py::truthy) {
        return Err(value_error(
            "a folder on a remote isn't sent: a node with room fetches each new recording itself (with the same \
             remote set up there); Send to is for folders on this computer",
        ));
    }
    if !on_remote {
        opts.remove_str("poll_minutes");
        opts.remove_str("max_depth");
        opts.remove_str("upload_outputs");
    }
    let nodes: Vec<String> = match opts.get_str("nodes") {
        Some(Py::List(v)) => v.iter().filter(|x| x.truthy()).map(Py::to_str).collect(),
        _ => Vec::new(),
    };
    let send_to = opts
        .get_str("send_to")
        .filter(|v| v.truthy())
        .map(Py::to_str)
        .unwrap_or_default();
    if nodes.is_empty() {
        opts.remove_str("nodes");
    } else {
        opts.insert(
            s("nodes"),
            list(nodes.iter().map(|n| s(n.as_str())).collect()),
        );
    }
    if send_to.is_empty() {
        opts.remove_str("send_to");
    }
    if nodes.is_empty() && send_to.is_empty() {
        return Ok((opts, false));
    }
    let st = me.api.store()?;
    let known: Vec<String> = N::peers(&st)?
        .into_iter()
        .map(|p| p.get_str("id").map(Py::to_str).unwrap_or_default())
        .collect();
    let cfg = me.api.cfg()?;
    let ctx = N::Ctx {
        cfg: (*cfg).clone(),
        env: me.api.env.clone(),
        paths: me.api.paths.clone(),
    };
    let mine = N::identity(&ctx)?.id;
    for x in nodes
        .iter()
        .chain(std::iter::once(&send_to).filter(|x| !x.is_empty()))
    {
        if *x != mine && !known.contains(x) {
            return Err(value_error(format!("no such node: {x}")));
        }
    }
    let elsewhere = !nodes.is_empty() && !nodes.contains(&mine);
    if !send_to.is_empty() && elsewhere {
        return Err(value_error(
            "a folder watched on another node can't send from here: send from that node, or watch it here",
        ));
    }
    Ok((opts, elsewhere))
}

fn add(me: &Runtime, req: &Request) -> Result<Reply> {
    let data = Py::Dict(req.json()?);
    let raw = pycompat::strip(&at(&data, "path").to_str()).to_string();
    let raw = if matches!(at(&data, "path"), Py::None) {
        String::new()
    } else {
        raw
    };
    let given = match at(&data, "options") {
        v if v.truthy() => v.clone(),
        _ => Py::Dict(Dict::new()),
    };
    let (opts, elsewhere) = watch_options(me, &raw, &given)?;
    let st = me.api.store()?;
    let mut note = String::new();
    let opts_py = Py::Dict(opts.clone());
    let wid = if elsewhere {
        // a folder on another node: it should be there
        let full = raw.starts_with('/')
            || raw.starts_with('~')
            || (raw.chars().count() > 2 && raw.chars().nth(1) == Some(':'));
        if !full {
            return Err(value_error(
                "give the folder's full path on that node (/Volumes/..., ~/Recordings, D:\\Calls)",
            ));
        }
        let node = match opts.get_str("nodes") {
            Some(Py::List(v)) => v.first().map(Py::to_str).unwrap_or_default(),
            _ => String::new(),
        };
        let asked = me.rt.block_on(async {
            let svc = me.nodes.ready().await?;
            let Py::Dict(msg) = dict([("t", s("folder")), ("path", s(raw.as_str()))]) else {
                return Err(value_error("folder"));
            };
            svc.ask(&node, msg, 15.0).await
        });
        match asked {
            Ok(got) if !got.get_str("exists").is_some_and(Py::truthy) => {
                return Err(value_error(format!("that node has no folder {raw}")));
            }
            Ok(_) => {}
            Err(e) if e.kind == "ValueError" => return Err(e),
            Err(e) => note = format!("not checked: {}: {}", e.kind, e.message), // offline: watched there once it's back
        }
        fusion_reads::catalog::add_watch(&st, &raw, Some(&opts_py), true)?
    } else {
        let mut path = fusion_config::path::expanduser(&raw, &me.api.env);
        if !std::path::Path::new(&path).is_dir() {
            let cfg = me.api.cfg()?;
            let home = fusion_reads::api::home(&me.api);
            let c = ST::Ctx {
                cfg: &cfg,
                env: &me.api.env,
                home: &home,
            };
            let names: Vec<String> = if raw.contains(':') {
                ST::remotes(&c)?
                    .iter()
                    .map(|r| at(r, "name").to_str())
                    .collect()
            } else {
                Vec::new()
            };
            if !ST::is_remote(&raw, Some(&names)) {
                return Err(value_error(format!(
                    "not a folder here, nor a remote's (remote:path): {raw}"
                )));
            }
            let test = ST::test(&c, &raw, false)?;
            if !at(&test, "ok").truthy() {
                return Err(value_error(format!(
                    "{raw}: {}",
                    at(&test, "error").to_str()
                )));
            }
            path.clone_from(&raw);
        }
        fusion_reads::catalog::add_watch(&st, &path, Some(&opts_py), false)?
    };
    if data_start(&data) {
        me_start(me)?;
    }
    poke(me);
    Ok(Reply::ok(dict([("id", int(wid)), ("note", s(note))])))
}

fn data_start(data: &Py) -> bool {
    match data {
        Py::Dict(d) => d.get_str("start").is_none_or(Py::truthy),
        _ => true,
    }
}

fn me_start(me: &Runtime) -> Result<()> {
    crate::runtime::get()
        .map_or(Ok(()), |rt| rt.start_watch())
        .or_else(|e| {
            me.note(&format!("watching: {}: {}", e.kind, e.message));
            Ok(())
        })
}

fn watcher(me: &Runtime) -> Option<std::sync::Arc<fusion_watch::Watcher>> {
    me.watcher.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

fn poke(me: &Runtime) {
    if let Some(w) = watcher(me) {
        w.poke();
    }
}

fn change(me: &Runtime, req: &Request) -> Result<Reply> {
    let mut data = req.json()?;
    let wid = req.int_param("id")?;
    let st = me.api.store()?;
    if data.get_str("options").is_some() {
        let Some(w) = db::one(&st, "SELECT path FROM watches WHERE id = ?", &[int(wid)])? else {
            return Err(PyError::new("KeyError", "no such folder"));
        };
        let given = data
            .get_str("options")
            .filter(|v| v.truthy())
            .cloned()
            .unwrap_or(Py::Dict(Dict::new()));
        let (opts, _) = watch_options(
            me,
            &w.get_str("path").map(Py::to_str).unwrap_or_default(),
            &given,
        )?;
        data.insert(s("options"), Py::Dict(opts));
    }
    let mut fields = Dict::new();
    for k in ["enabled", "options"] {
        if let Some(v) = data.get_str(k) {
            fields.insert(s(k), v.clone());
        }
    }
    fusion_reads::catalog::set_watch(&st, wid, &fields)?;
    poke(me);
    Ok(Reply::done())
}

fn remove(me: &Runtime, req: &Request) -> Result<Reply> {
    let wid = req.int_param("id")?;
    let st = me.api.store()?;
    let w = db::one(&st, "SELECT path FROM watches WHERE id = ?", &[int(wid)])?;
    fusion_reads::catalog::remove_watch(&st, wid)?;
    if let (Some(watcher), Some(w)) = (watcher(me), w) {
        // what it had queued from there isn't transcribed now
        watcher.forget_folder(&w.get_str("path").map(Py::to_str).unwrap_or_default());
    }
    Ok(Reply::done())
}

fn paused(w: &fusion_watch::Watcher) -> Py {
    Py::Bool(w.status().get_str("paused").is_some_and(Py::truthy))
}

/// POST /api/watch/{id}/send (server.py `watch_send`): what's in a folder now, sent to a node (its send_to, or
/// the one given) - copies, kept here too.
fn send(me: &Runtime, req: &Request) -> Result<Reply> {
    let wid = req.int_param("id")?;
    let st = me.api.store()?;
    let Some(w) = db::one(&st, "SELECT * FROM watches WHERE id = ?", &[int(wid)])? else {
        return Err(PyError::new("KeyError", "no such folder"));
    };
    let data = req.json().map(Py::Dict).unwrap_or(Py::None);
    let opts = match w.get_str("options") {
        Some(o) if o.truthy() => pycompat::json_loads(&o.to_str())
            .map_err(|e| PyError::parse(&e, "json.JSONDecodeError"))?,
        _ => Py::Dict(Dict::new()),
    };
    let to = [at(&data, "to"), at(&opts, "send_to")]
        .into_iter()
        .find(|v| v.truthy())
        .map(fusion_reads::graph::pstr)
        .unwrap_or_default();
    if to.is_empty() {
        return Err(value_error("choose the node to send to first (Send to)"));
    }
    let path = w.get_str("path").map(Py::to_str).unwrap_or_default();
    watch_options(me, &path, &dict([("send_to", s(to.as_str()))]))?;
    if !std::path::Path::new(&path).is_dir() {
        return Err(value_error(format!("{path} isn't a folder here")));
    }
    fusion_nodes::replicate::ensure(&st)?;
    let uid = match w.get_str("uid") {
        Some(u) if u.truthy() => u.clone(),
        _ => s(fusion_nodes::replicate::uid(&st, "watches", &int(wid))?),
    };
    let cfg = me.api.cfg()?;
    let mut ignore: Vec<String> = fusion_reads::py::iter_or_empty(Some(cfg.get("ignore")))?
        .iter()
        .map(Py::to_str)
        .collect();
    for x in fusion_reads::py::iter_or_empty(Some(cfg.get("watch_skip")))? {
        ignore.push(fusion_config::path::expanduser(
            &fusion_reads::graph::pstr(&x),
            &me.api.env,
        ));
    }
    let found = fusion_reads::select::discover(
        &fusion_reads::select::Discovery {
            inputs: vec![path.clone()],
            ignore,
            extensions: fusion_reads::py::iter_or_empty(Some(cfg.get("extensions")))?
                .iter()
                .map(Py::to_str)
                .collect(),
            include_hidden: cfg.get("include_hidden").truthy(),
            filters: fusion_reads::select::Filters::new(&cfg, None)?,
            output_suffixes: &fusion_reads::outputs::OUTPUT_SUFFIXES,
            own_dirs: &fusion_reads::outputs::OWN_DIRS,
        },
        &mut Vec::new(),
    )?;
    let mut items = Vec::new();
    for p in &found {
        let Ok(m) = std::fs::metadata(p) else {
            continue;
        };
        let mtime_ns = m
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |d| i64::try_from(d.as_nanos()).unwrap_or(i64::MAX));
        items.push(fusion_nodes::sends::Item {
            path: p.to_string_lossy().into_owned(),
            peer: to.clone(),
            uid: uid.clone(),
            folder: s(path.as_str()),
            size: i64::try_from(m.len()).unwrap_or(i64::MAX),
            mtime_ns,
        });
    }
    let n = fusion_nodes::sends::enqueue(&st, &items, at(&data, "again").truthy())?;
    if n > 0
        && let Some(sender) = me.sender.lock().unwrap_or_else(|e| e.into_inner()).clone()
    {
        sender.poke();
    }
    let total = i64::try_from(found.len()).unwrap_or(0);
    me.note(&format!(
        "{n} recording{} of {path} queued to be sent ({} sent before)",
        if n == 1 { "" } else { "s" },
        total - n
    ));
    Ok(Reply::ok(dict([("queued", int(n)), ("files", int(total))])))
}

pub fn route(me: &Runtime, route: &str, req: &Request) -> Option<Result<Reply>> {
    Some(match route {
        "POST /api/watch/{id}/send" => send(me, req),
        "POST /api/watch" => add(me, req),
        "PATCH /api/watch/{id}" => change(me, req),
        "DELETE /api/watch/{id}" => remove(me, req),
        "POST /api/watch/scan" => me_start(me).map(|()| {
            // look now (remote folders are listed again too)
            if let Some(w) = watcher(me) {
                w.list_now();
                w.poke();
            }
            Reply::done()
        }),
        "POST /api/watch/retry" => (|| {
            let data = Py::Dict(req.json()?);
            let files: Vec<String> = match at(&data, "files") {
                Py::List(v) => v
                    .iter()
                    .map(Py::to_str)
                    .filter(|x| !pycompat::strip(x).is_empty())
                    .collect(),
                _ => Vec::new(),
            };
            if files.is_empty() {
                return Err(value_error("files: which ones"));
            }
            me_start(me)?;
            let Some(w) = watcher(me) else {
                return Err(value_error("not watching"));
            };
            fusion_reads::rest::asked();
            let n = w.by_hand(&files);
            w.poke();
            Ok(Reply::ok(dict([
                ("queued", int(i64::try_from(n).unwrap_or(0))),
                ("paused", paused(&w)),
            ])))
        })(),
        "POST /api/watch/stop" => {
            if let Some(w) = watcher(me) {
                w.drain_run(true);
            }
            Ok(Reply::done())
        }
        _ => return None,
    })
}
