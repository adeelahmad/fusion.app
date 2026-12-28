//! The commands whose work is in Rust: config, node, store, logs (commands.py), watch, service and
//! update (manage.py). Each parses as the original does, says what it says, and exits as it does.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use fusion_config::PyError;
use fusion_nodes::nodes::{self as N, Ctx as NodeCtx};
use fusion_reads::storage as ST;
use fusion_stores::{copies as CP, offsite as O};
use pycompat::Py;
use pycompat::argparse::{Kind, Namespace, Nargs, Opts, Parser, Type};

use crate::common::{self as C, Ctx, Done, Fail, arg, d, get, int, s, text};

fn node_ctx(ctx: &Ctx, cfg: &fusion_config::settings::Settings) -> NodeCtx {
    NodeCtx {
        cfg: cfg.clone(),
        env: ctx.env.clone(),
        paths: ctx.paths.clone(),
    }
}

fn dumps_ascii(v: &Py) -> String {
    let o = pycompat::JsonOpts {
        ensure_ascii: true,
        indent: Some(1),
        separators: None,
        sort_keys: false,
    };
    pycompat::json_dumps_opts(v, &o).unwrap_or_default()
}

/// `{x:20}`: a text padded to `n` characters.
fn pad(t: &str, n: usize) -> String {
    let len = t.chars().count();
    if len >= n {
        t.to_string()
    } else {
        format!("{t}{}", " ".repeat(n - len))
    }
}

// ------------------------------------------------------------------------------------- config

pub fn config(ctx: &Ctx, argv: &[String]) -> Done {
    let file = ctx.paths.config_file().to_string();
    let mut p = C::parser(
        "config",
        &format!("Show the effective settings, or create {file}."),
    );
    p.add(
        &["--init"],
        Opts::new()
            .kind(Kind::StoreTrue)
            .help("write a commented config.yml (if there isn't one)"),
    );
    p.add(
        &["--path"],
        Opts::new()
            .kind(Kind::StoreTrue)
            .help("print the config file's path"),
    );
    let ns = C::parse(&p, argv, ctx)?;
    if arg(&ns, "path").truthy() {
        println!("{file}");
        return Ok(0);
    }
    if arg(&ns, "init").truthy() {
        if Path::new(&file).exists() {
            println!("{file} exists; edit it directly");
            return Ok(0);
        }
        if let Some(dir) = Path::new(&file).parent() {
            std::fs::create_dir_all(dir)
                .map_err(|e| fusion_config::path::os_error(&e, &dir.to_string_lossy()))?;
        }
        let root = ctx.paths.root.to_string();
        let db = ctx.paths.default_db().to_string();
        // (filled in by name: the template's examples have braces of their own - {name}, {in}, {out})
        let filled = include_str!("config_template.txt")
            .replace("{path}", &file)
            .replace("{root}", &root)
            .replace("{db}", &db);
        std::fs::write(&file, filled).map_err(|e| fusion_config::path::os_error(&e, &file))?;
        println!("wrote {file}");
        return Ok(0);
    }
    let cfg = C::settings(ctx, &ns, &[])?;
    let all = cfg.as_dict();
    let lines: Vec<String> = all
        .iter()
        .map(|(k, v)| {
            format!(
                "{}: {}",
                k.to_str(),
                pycompat::json_dumps(v, false).unwrap_or_default()
            )
        })
        .collect();
    C::out(
        &ns,
        &Py::Dict(all.clone()),
        &format!(
            "# effective settings (defaults < {file} < env PYTTS_* < flags)\n{}",
            lines.join("\n")
        ),
    );
    Ok(0)
}

// ------------------------------------------------------------------------------------- node

pub fn node(ctx: &Ctx, argv: &[String]) -> Done {
    let mut p = C::parser(
        "node",
        "This machine as a node: its id, the nodes it trusts, syncing now. Add nodes in the app (Nodes).",
    );
    p.add(
        &["action"],
        Opts::new().str_choices(&["id", "init", "peers", "trust", "forget", "sync"]),
    );
    p.add(&["--name"], Opts::new().default_value(s("")));
    p.add(
        &["--port"],
        Opts::new().typ(Type::Int).default_value(int(0)),
    );
    p.add(
        &["--device"],
        Opts::new()
            .str_choices(&["", "auto", "cuda", "mps", "cpu"])
            .default_value(s("")),
    );
    p.add(
        &["--env"],
        Opts::new()
            .kind(Kind::Append)
            .default_value(Py::List(Vec::new()))
            .metavar("KEY=VALUE")
            .help("environment override (repeat)"),
    );
    p.add(
        &["--trust-pubkey"],
        Opts::new()
            .default_value(s(""))
            .help("trust: the other node's key (fusion node id shows it)"),
    );
    p.add(&["--trust-name"], Opts::new().default_value(s("")));
    p.add(
        &["--trust-address"],
        Opts::new()
            .default_value(s(""))
            .help("host:port where it answers"),
    );
    p.add(
        &["--paths"],
        Opts::new()
            .default_value(s("[]"))
            .help(r#"JSON [{"there": "/its/path", "here": "/my/path"}]"#),
    );
    p.add(
        &["--peer"],
        Opts::new()
            .default_value(s(""))
            .help("forget: the node's id"),
    );
    let ns = C::parse(&p, argv, ctx)?;
    let cfg = C::settings(ctx, &ns, &[])?;
    let nctx = node_ctx(ctx, &cfg);
    let action = text(&ns, "action");
    let paths = || -> Result<Py, Fail> {
        pycompat::json_loads(&text(&ns, "paths"))
            .map_err(|e| Fail::Error(PyError::parse(&e, "json.JSONDecodeError")))
    };
    let store = C::open_store(&cfg, false)?;
    let res: Py = match action.as_str() {
        "id" => {
            let me = N::identity(&nctx)?;
            let mut out = d(vec![
                ("id", s(&me.id)),
                ("pubkey", s(fusion_nodes::peer::hex(&me.public))),
            ]);
            for (k, v) in N::hello_info(&nctx).iter() {
                out.insert(k.clone(), v.clone());
            }
            Py::Dict(out)
        }
        "init" => {
            let env: Vec<(String, String)> = match arg(&ns, "env") {
                Py::List(x) => x
                    .iter()
                    .filter_map(|e| {
                        e.to_str()
                            .split_once('=')
                            .map(|(a, b)| (a.to_string(), b.to_string()))
                    })
                    .collect(),
                _ => Vec::new(),
            };
            let name = match text(&ns, "name") {
                n if n.is_empty() => fusion_nodes::nodes::hostname(),
                n => n,
            };
            let port = fusion_reads::py::py_int(arg(&ns, "port")).unwrap_or(0);
            let port = if port == 0 { N::DEFAULT_PORT } else { port };
            Py::Dict(N::init_here(
                &nctx,
                &store,
                &name,
                port,
                &text(&ns, "device"),
                &env,
                &text(&ns, "trust_pubkey"),
                &text(&ns, "trust_name"),
                &text(&ns, "trust_address"),
                &paths()?,
            )?)
        }
        "trust" => {
            let address = text(&ns, "trust_address");
            let addresses = Py::List(if address.is_empty() {
                Vec::new()
            } else {
                vec![s(address)]
            });
            let options = Py::Dict(d(vec![("paths", paths()?)]));
            let pid = N::add_peer(
                &store,
                &nctx,
                &text(&ns, "trust_pubkey"),
                &text(&ns, "trust_name"),
                &addresses,
                &options,
            )?;
            Py::Dict(d(vec![("trusted", s(pid))]))
        }
        "forget" => {
            N::remove_peer(&store, &text(&ns, "peer"))?;
            Py::Dict(d(vec![("forgot", arg(&ns, "peer").clone())]))
        }
        "sync" => {
            let rt = C::runtime()?;
            let st = store.clone();
            let got = rt.block_on(async move {
                let svc = N::NodeService::new(
                    nctx,
                    st,
                    Arc::new(|m: &str| eprintln!("{m}")),
                    None,
                    None,
                )?;
                svc.sync_all().await
            })?;
            Py::Dict(got)
        }
        _ => Py::List(N::peers(&store)?.into_iter().map(Py::Dict).collect()),
    };
    let _ = store.close();
    let shown = match action.as_str() {
        "peers" => {
            let rows: Vec<String> = match &res {
                Py::List(x) => x
                    .iter()
                    .filter_map(|r| if let Py::Dict(r) = r { Some(r) } else { None })
                    .map(|r| {
                        let id: String = get(r, "id").to_str().chars().take(15).collect();
                        let status = match get(r, "status") {
                            v if v.truthy() => v.to_str(),
                            _ => String::new(),
                        };
                        let addresses: Vec<String> = match get(r, "addresses") {
                            Py::List(a) => a.iter().map(Py::to_str).collect(),
                            _ => Vec::new(),
                        };
                        format!(
                            "{id}  {} {} {}",
                            pad(&get(r, "name").to_str(), 20),
                            pad(&status, 8),
                            addresses.join(", ")
                        )
                    })
                    .collect(),
                _ => Vec::new(),
            };
            if rows.is_empty() {
                "no nodes yet: add one in the app (Nodes), or pytts node trust".to_string()
            } else {
                rows.join("\n")
            }
        }
        "id" | "init" => {
            let Py::Dict(r) = &res else {
                unreachable_text()
            };
            let gpu = match get(r, "gpu") {
                v if v.truthy() => format!("\n{}", v.to_str()),
                _ => String::new(),
            };
            format!(
                "{}\nkey {}{gpu}",
                get(r, "id").to_str(),
                get(r, "pubkey").to_str()
            )
        }
        _ => dumps_ascii(&res),
    };
    C::out(&ns, &res, &shown);
    Ok(0)
}

#[expect(clippy::panic, reason = "INFALLIBLE: id and init answer a dict")]
fn unreachable_text() -> ! {
    panic!("a node's id is a dict")
}

// ------------------------------------------------------------------------------------- store

pub fn store(ctx: &Ctx, argv: &[String]) -> Done {
    let mut p = C::parser(
        "store",
        "The default store (archive_store in the settings, or Storage in the app): how many recordings are copied \
         there, and copy what's missing now; snapshots of the catalogue and its indexes there (taken by the web app \
         every snapshot_minutes when something changed): take one now, list them, restore one (on a new machine, \
         or after a disk died).",
    );
    p.add(
        &["action"],
        Opts::new().str_choices(&[
            "status",
            "copy",
            "snapshot",
            "snapshots",
            "restore",
            "forget-readable",
            "lock",
            "open",
        ]),
    );
    p.add(
        &["name"],
        Opts::new()
            .nargs(Nargs::Optional)
            .default_value(s(""))
            .help("restore: the snapshot (default: the newest); lock, open: the place, like gdrive:fusion"),
    );
    p.add(
        &["--limit"],
        Opts::new()
            .typ(Type::Int)
            .default_value(int(0))
            .help("copy: at most this many recordings (0: all)"),
    );
    p.add(
        &["--from"],
        Opts::new().dest("source").default_value(s("")).help(
            "restore / snapshots: another machine's snapshots (as fusion store snapshots --all names it)",
        ),
    );
    p.add(
        &["--all"],
        Opts::new()
            .kind(Kind::StoreTrue)
            .help("snapshots: every machine's"),
    );
    p.add(
        &["--force"],
        Opts::new()
            .kind(Kind::StoreTrue)
            .help("restore: over a catalogue that's here (moved aside first)"),
    );
    p.add(
        &["--recovery-key"],
        Opts::new()
            .kind(Kind::StoreTrue)
            .help("restore: ask for the recovery key instead of the passphrase, when the snapshot is locked"),
    );
    let ns = C::parse(&p, argv, ctx)?;
    let cfg = C::settings(ctx, &ns, &[])?;
    let action = text(&ns, "action");
    if matches!(
        action.as_str(),
        "snapshot" | "snapshots" | "restore" | "forget-readable"
    ) {
        return snapshots(ctx, &ns, cfg);
    }
    if matches!(action.as_str(), "lock" | "open") {
        return locked_store(ctx, &ns, cfg);
    }
    let home = ctx.home();
    let c = ST::Ctx {
        cfg: &cfg,
        env: &ctx.env,
        home: &home,
    };
    let st = C::open_store(&cfg, true)?;
    let res = (|| -> Result<pycompat::Dict, Fail> {
        if action == "copy" {
            let (mut copied, mut updated, mut failed) = (0i64, 0i64, 0i64);
            let mut errors: Vec<Py> = Vec::new();
            let limit = fusion_reads::py::py_int(arg(&ns, "limit")).unwrap_or(0);
            let mut left = if limit == 0 { 1_000_000_000 } else { limit };
            while left > 0 {
                let log = |m: &str| C::say(m);
                let hooks = CP::Hooks {
                    log: Some(&log),
                    ..CP::Hooks::default()
                };
                let res = CP::run(&st, &c, &hooks, left.min(100))?;
                let n = |k: &str| fusion_reads::db::i(get(&res, k)).unwrap_or(0);
                copied += n("copied");
                updated += n("updated");
                failed += n("failed");
                if let Py::List(e) = get(&res, "errors") {
                    errors.extend(e.iter().cloned());
                }
                let done = n("copied") + n("updated");
                if done == 0 {
                    break;
                }
                left -= done;
            }
            let mut out = d(vec![
                ("copied", int(copied)),
                ("updated", int(updated)),
                ("failed", int(failed)),
                ("errors", Py::List(errors)),
            ]);
            for (k, v) in CP::status(&st, &cfg)?.iter() {
                out.insert(k.clone(), v.clone());
            }
            return Ok(out);
        }
        Ok(CP::status(&st, &cfg)?)
    })();
    let _ = st.close();
    let res = res?;
    let shown = if !get(&res, "store").truthy() {
        "no default store: set archive_store (Settings, or Storage in the app), e.g. vault:pytts"
            .to_string()
    } else {
        let failing = match get(&res, "failing") {
            v if v.truthy() => {
                let first = match get(&res, "errors") {
                    Py::List(e) => match e.first() {
                        Some(Py::Dict(x)) => (get(x, "name").to_str(), get(x, "error").to_str()),
                        _ => (String::new(), String::new()),
                    },
                    _ => (String::new(), String::new()),
                };
                format!(", {} failing (last: {}: {})", v.to_str(), first.0, first.1)
            }
            _ => String::new(),
        };
        format!(
            "{}: {} of {} transcribed recordings copied{failing}",
            get(&res, "store").to_str(),
            get(&res, "copied").to_str(),
            get(&res, "transcribed").to_str()
        )
    };
    C::out(&ns, &Py::Dict(res.clone()), &shown);
    Ok(if get(&res, "failed").truthy() { 1 } else { 0 })
}

/// `fusion store lock|open PLACE`: a default store that leaves here locked with the archive's key (ADR-150).
fn locked_store(ctx: &Ctx, ns: &Namespace, cfg: fusion_config::settings::Settings) -> Done {
    let h = O::Here::new(cfg, ctx.env.clone(), ctx.home());
    let at = text(ns, "name");
    let went = if text(ns, "action") == "lock" {
        fusion_stores::locked_store::lock(&h, &at)
    } else {
        let ask = |p: &str| {
            crate::backup::hidden(p).map_err(|e| fusion_config::PyError::new("ValueError", e))
        };
        ask("Passphrase (Enter to use the recovery key): ").and_then(|pass| {
            let key = if pass.is_empty() {
                ask("Recovery key: ")?
            } else {
                String::new()
            };
            fusion_stores::locked_store::open(&h, &at, &pass, &key)
        })
    };
    Ok(match went {
        Ok(store) => {
            let shown = format!(
                "{store} is ready: what goes there is locked. Choose it in Settings, Storage, Default store (archive_store)"
            );
            C::out(ns, &Py::Dict(d(vec![("store", s(&store))])), &shown);
            0
        }
        Err(e) => {
            C::say(&format!("fusion store: {}", e.message));
            1
        }
    })
}

fn snapshots(ctx: &Ctx, ns: &Namespace, cfg: fusion_config::settings::Settings) -> Done {
    let h = O::Here::new(cfg, ctx.env.clone(), ctx.home());
    let note = |m: &str| C::say(m);
    let action = text(ns, "action");
    let went = (|| -> fusion_config::Result<(Py, String)> {
        Ok(match action.as_str() {
            "snapshot" => {
                if let Some(why) = O::held_back(&h)? {
                    return Err(fusion_config::PyError::new("OffsiteError", why));
                }
                let r = O::take(&h, &note, None, None, true)?;
                let n = |k: &str| fusion_reads::py::number(get(&r, k)).unwrap_or(0.0);
                let pruned = fusion_reads::db::i(get(&r, "pruned")).unwrap_or(0);
                let text = format!(
                    "snapshot {} in {}: {:.1} MB, {:.1} MB sent ({} s){}",
                    get(&r, "name").to_str(),
                    get(&r, "place").to_str(),
                    n("bytes") / 1e6,
                    n("sent") / 1e6,
                    get(&r, "seconds").to_str(),
                    if pruned != 0 {
                        format!(
                            "; {pruned} old one{} removed",
                            if pruned != 1 { "s" } else { "" }
                        )
                    } else {
                        String::new()
                    }
                );
                (Py::Dict(r), text)
            }
            "forget-readable" => {
                let n = O::forget_readable(&h)?;
                let text = format!(
                    "{n} readable snapshot{} deleted; the newest locked one is there and opens",
                    if n == 1 { "" } else { "s" }
                );
                (Py::Dict(d(vec![("deleted", int(n as i64))])), text)
            }
            "snapshots" => {
                let place = O::place(&h);
                let source = text(ns, "source");
                let rows: Vec<pycompat::Dict> = if arg(ns, "all").truthy() {
                    O::everywhere(&h)?
                } else {
                    let at = format!("{}/{source}", place.trim_end_matches('/'));
                    let machine = if source.is_empty() {
                        O::machine(&h)
                    } else {
                        source.clone()
                    };
                    O::listing(&h, if source.is_empty() { None } else { Some(&at) })?
                        .into_iter()
                        .map(|r| {
                            let mut row = d(vec![("machine", s(&machine))]);
                            for (k, v) in r.iter() {
                                row.insert(k.clone(), v.clone());
                            }
                            row
                        })
                        .collect()
                };
                let lines: Vec<String> = rows
                    .iter()
                    .map(|r| {
                        let name = get(r, "name").to_str();
                        let stem = name.split('.').next().unwrap_or("");
                        let size = fusion_reads::py::number(get(r, "size")).unwrap_or(0.0);
                        format!(
                            "{}  {stem}  {:.0} kB manifest{}",
                            get(r, "machine").to_str(),
                            size / 1e3,
                            if get(r, "locked").truthy() {
                                "  locked"
                            } else {
                                ""
                            }
                        )
                    })
                    .collect();
                let text = if lines.is_empty() {
                    format!(
                        "no snapshots in {}",
                        if place.is_empty() {
                            "(no place: set archive_store)"
                        } else {
                            &place
                        }
                    )
                } else {
                    lines.join("\n")
                };
                let res = d(vec![
                    ("place", s(&place)),
                    ("machine", s(O::machine(&h))),
                    (
                        "snapshots",
                        Py::List(rows.into_iter().map(Py::Dict).collect()),
                    ),
                    ("status", Py::Dict(O::status(&h)?)),
                ]);
                (Py::Dict(res), text)
            }
            _ => {
                let r = O::restore(
                    &h,
                    &text(ns, "name"),
                    &text(ns, "source"),
                    arg(ns, "force").truthy(),
                    &|| {
                        crate::backup::secret(ns, "Passphrase").map_err(|e| {
                            fusion_config::PyError::new("OffsiteError", crate::backup::said(e))
                        })
                    },
                    &note,
                )?;
                let bytes = fusion_reads::py::number(get(&r, "bytes")).unwrap_or(0.0);
                let aside: Vec<String> = match get(&r, "moved_aside") {
                    Py::List(x) => x.iter().map(Py::to_str).collect(),
                    _ => Vec::new(),
                };
                let text = format!(
                    "restored {}/{} ({:.1} MB) from {}{}",
                    get(&r, "machine").to_str(),
                    get(&r, "restored").to_str(),
                    bytes / 1e6,
                    get(&r, "place").to_str(),
                    if aside.is_empty() {
                        String::new()
                    } else {
                        format!("; what was here is in {}", aside.join(", "))
                    }
                );
                (Py::Dict(r), text)
            }
        })
    })();
    match went {
        Ok((res, shown)) => {
            C::out(ns, &res, &shown);
            Ok(0)
        }
        Err(e) if e.is(&["OffsiteError", "RcloneError"]) => {
            C::say(&e.message);
            Ok(1)
        }
        Err(e) => Err(e.into()),
    }
}

// ------------------------------------------------------------------------------------- logs

pub fn logs(ctx: &Ctx, argv: &[String]) -> Done {
    let mut p = C::parser(
        "logs",
        "What Fusion wrote to its logs (~/.config/pytts/logs): api, ui, serve, watch, run (each transcription run), \
         cli, crash; runs/<name> for one watched run. --zip makes the file to send when asking for help (logs + \
         versions + settings, keys and tokens left out). Debug logging: --debug on any command, or log_level: debug.",
    );
    p.add(
        &["name"],
        Opts::new()
            .nargs(Nargs::Optional)
            .default_value(s(""))
            .help("which log (default: list them; 'all' = every one, newest lines)"),
    );
    p.add(
        &["-n", "--lines"],
        Opts::new()
            .typ(Type::Int)
            .default_value(int(100))
            .help("the last N entries (default 100)"),
    );
    p.add(
        &["-f", "--follow"],
        Opts::new()
            .kind(Kind::StoreTrue)
            .help("keep printing what's added (Ctrl-C stops)"),
    );
    p.add(
        &["--level"],
        Opts::new()
            .default_value(s(""))
            .str_choices(&["", "debug", "info", "warning", "error"])
            .help("this level and up"),
    );
    p.add(
        &["--grep"],
        Opts::new()
            .default_value(s(""))
            .help("only entries containing this (case ignored)"),
    );
    p.add(
        &["--zip"],
        Opts::new()
            .metavar("FILE")
            .help("write everything to send as a zip"),
    );
    p.add(
        &["--where"],
        Opts::new()
            .kind(Kind::StoreTrue)
            .help("just print the folder"),
    );
    let ns = C::parse(&p, argv, ctx)?;
    let cfg = C::settings(ctx, &ns, &[])?;
    let dir = fusion_reads::logs::folder_for(
        &fusion_reads::py::str_or_empty(cfg.get("log_dir")),
        &ctx.paths.home.to_string(),
        &ctx.env,
    );
    if arg(&ns, "where").truthy() {
        println!("{}", dir.to_string_lossy());
        return Ok(0);
    }
    if arg(&ns, "zip").truthy() {
        let file = text(&ns, "zip");
        let about = fusion_reads::logs::about(&dir);
        let data = fusion_reads::logs::bundle(&dir, about, &cfg.as_dict(), pycompat::Dict::new())?;
        let dest = fusion_config::path::expanduser(&file, &ctx.env);
        std::fs::write(&dest, &data).map_err(|e| fusion_config::path::os_error(&e, &dest))?;
        eprintln!(
            "fusion: wrote {file} ({} KB): logs, versions, settings (keys and tokens left out)",
            data.len() / 1024
        );
        return Ok(0);
    }
    let name = text(&ns, "name");
    if name.is_empty() {
        let mut found = fusion_reads::logs::files(&dir, "");
        for mut f in fusion_reads::logs::files(&dir, "runs") {
            let n = format!("runs/{}", get(&f, "name").to_str());
            f.insert(s("name"), s(n));
            found.push(f);
        }
        if arg(&ns, "json").truthy() {
            let data = Py::Dict(d(vec![
                ("folder", s(dir.to_string_lossy())),
                ("files", Py::List(found.into_iter().map(Py::Dict).collect())),
            ]));
            println!("{}", pycompat::json_dumps(&data, true).unwrap_or_default());
        } else {
            let level = fusion_reads::logs::wanted_level(
                &ctx.env,
                &fusion_reads::py::str_or_empty(cfg.get("log_level")),
            );
            println!(
                "{}  (level {}; fusion logs NAME to read one)",
                dir.to_string_lossy(),
                level.name()
            );
            for f in &found {
                let size = fusion_reads::db::i(get(f, "size")).unwrap_or(0);
                let when = fusion_reads::py::number(get(f, "modified")).unwrap_or(0.0);
                println!(
                    "  {} {:7} KB  {}",
                    pad(&get(f, "name").to_str(), 34),
                    size / 1024,
                    pycompat::datetime::local_strftime("%Y-%m-%d %H:%M", when)
                );
            }
        }
        return Ok(0);
    }
    let names: Vec<String> = if name == "all" {
        fusion_reads::logs::files(&dir, "")
            .iter()
            .map(|f| get(f, "name").to_str())
            .filter(|n| n.ends_with(".log"))
            .collect()
    } else {
        vec![name.clone()]
    };
    let lines = fusion_reads::py::py_int(arg(&ns, "lines")).unwrap_or(100);
    let (level, grep) = (text(&ns, "level"), text(&ns, "grep"));
    let read = |n: &str, count: i64| -> Result<Vec<String>, Fail> {
        let (sub, base) = match n.rsplit_once('/') {
            Some((a, b)) => (a.to_string(), b.to_string()),
            None => (String::new(), n.to_string()),
        };
        let got = fusion_reads::logs::read(&dir, &base, count, &level, &grep, &sub)?;
        Ok(match fusion_reads::py::get_or_none(&got, "entries") {
            Py::List(es) => es
                .iter()
                .map(|e| fusion_reads::py::get_or_none(e, "text").to_str())
                .collect(),
            _ => Vec::new(),
        })
    };
    let many = names.len() > 1;
    let mut seen: Vec<usize> = Vec::new();
    for n in &names {
        let entries = read(n, lines)?;
        seen.push(entries.len());
        for e in entries {
            println!(
                "{}{e}",
                if many {
                    format!("[{n}] ")
                } else {
                    String::new()
                }
            );
        }
    }
    if arg(&ns, "follow").truthy() {
        let mut sizes: Vec<i64> = vec![-1; names.len()];
        loop {
            std::thread::sleep(std::time::Duration::from_secs(1));
            for (k, n) in names.iter().enumerate() {
                let (sub, base) = match n.rsplit_once('/') {
                    Some((a, b)) => (a.to_string(), b.to_string()),
                    None => (String::new(), n.to_string()),
                };
                let file = if base.ends_with(".log") {
                    base.clone()
                } else {
                    format!("{base}.log")
                };
                let path: PathBuf = if sub.is_empty() {
                    dir.join(&file)
                } else {
                    dir.join(&sub).join(&file)
                };
                let size = std::fs::metadata(&path)
                    .map(|m| if m.is_file() { m.len() as i64 } else { 0 })
                    .unwrap_or(0);
                if size != sizes[k] {
                    sizes[k] = size;
                    let entries = read(n, 5000)?;
                    let last = if entries.len() < seen[k] { 0 } else { seen[k] }; // (rotated)
                    for e in entries.iter().skip(last) {
                        println!(
                            "{}{e}",
                            if many {
                                format!("[{n}] ")
                            } else {
                                String::new()
                            }
                        );
                    }
                    seen[k] = entries.len();
                }
            }
        }
    }
    Ok(0)
}

// ------------------------------------------------------------------------------------- watch

pub fn watch(ctx: &Ctx, argv: &[String]) -> Done {
    let mut p = C::parser(
        "watch",
        "Transcribe new recordings in folders as they arrive (polling; works on network shares). With no folders: \
         the ones in config (watch_dirs) and those added with --add.",
    );
    p.add(
        &["dirs"],
        Opts::new()
            .nargs(Nargs::ZeroOrMore)
            .help("watch just these (not saved)"),
    );
    p.add(
        &["--add"],
        Opts::new()
            .kind(Kind::Append)
            .metavar("DIR")
            .help("remember a folder to watch"),
    );
    p.add(
        &["--remove"],
        Opts::new()
            .kind(Kind::Append)
            .metavar("DIR")
            .help("stop watching a folder"),
    );
    p.add(
        &["--list"],
        Opts::new()
            .kind(Kind::StoreTrue)
            .help("the folders being watched"),
    );
    p.add(
        &["--once"],
        Opts::new()
            .kind(Kind::StoreTrue)
            .help("one pass: transcribe what's ready, then exit"),
    );
    p.add(
        &["--interval"],
        Opts::new()
            .typ(Type::Float)
            .help("seconds between scans (default 60)"),
    );
    p.add(
        &["--settle"],
        Opts::new()
            .typ(Type::Float)
            .help("a file must be unchanged this long (default 120 s)"),
    );
    p.add(
        &["--only-known-voices"],
        Opts::new().kind(Kind::BooleanOptional).help(
            "with --add: transcribe only recordings where a named voice speaks; just index the voices of the others \
             (default: watch_only_known_voices in config, off)",
        ),
    );
    let ns = C::parse(&p, argv, ctx)?;
    let cfg = C::settings(
        ctx,
        &ns,
        &[
            ("watch_interval", arg(&ns, "interval").clone()),
            ("watch_settle", arg(&ns, "settle").clone()),
        ],
    )?;
    let list = |k: &str| -> Vec<String> {
        match arg(&ns, k) {
            Py::List(x) => x.iter().map(Py::to_str).collect(),
            _ => Vec::new(),
        }
    };
    let (adds, removes, dirs) = (list("add"), list("remove"), list("dirs"));
    let (listing, once) = (arg(&ns, "list").truthy(), arg(&ns, "once").truthy());
    if !adds.is_empty() || !removes.is_empty() || listing {
        if !cfg.get("db").truthy() {
            return Err(Fail::System(
                "watching needs the catalogue (db is off)".into(),
            ));
        }
        let st = Arc::new(fusion_catalogue::Store::new(&cfg.get("db").to_str())?.open()?);
        let home = ctx.home();
        let c = ST::Ctx {
            cfg: &cfg,
            env: &ctx.env,
            home: &home,
        };
        let rows = (|| -> Result<Vec<pycompat::Dict>, Fail> {
            for dd in &adds {
                if !Path::new(&fusion_config::path::expanduser(dd, &ctx.env)).is_dir() {
                    // a folder on a remote (remote:path), set up with pytts storage
                    let names: Vec<String> = if dd.contains(':') && !ST::exe(&c).is_empty() {
                        ST::remotes(&c)?
                            .iter()
                            .map(|r| fusion_reads::py::get_or_none(r, "name").to_str())
                            .collect()
                    } else {
                        Vec::new()
                    };
                    if !ST::is_remote(dd, Some(&names)) {
                        return Err(Fail::System(format!(
                            "not a folder here, nor on a remote set up in Storage (remote:path): {dd}"
                        )));
                    }
                    let t = ST::test(&c, dd, false)?;
                    if !fusion_reads::py::get_or_none(&t, "ok").truthy() {
                        return Err(Fail::System(format!(
                            "{dd}: {}",
                            fusion_reads::py::get_or_none(&t, "error").to_str()
                        )));
                    }
                }
                let opts = match arg(&ns, "only_known_voices") {
                    Py::None => pycompat::Dict::new(),
                    v => d(vec![("only_known_voices", v.clone())]),
                };
                fusion_reads::catalog::add_watch(&st, dd, Some(&Py::Dict(opts)), false)?;
            }
            for dd in &removes {
                let target =
                    fusion_config::path::resolve(&fusion_config::path::expanduser(dd, &ctx.env))?;
                for w in fusion_reads::catalog::watches(&st)? {
                    if get(&w, "path").to_str() == target || get(&w, "id").to_str() == *dd {
                        let id = fusion_reads::db::i(get(&w, "id")).unwrap_or(0);
                        fusion_reads::catalog::remove_watch(&st, id)?;
                    }
                }
            }
            Ok(fusion_reads::catalog::watches(&st)?)
        })();
        let _ = st.close();
        let rows = rows?;
        let mut cfg_dirs = Vec::new();
        for dd in fusion_reads::py::iter_or_empty(Some(cfg.get("watch_dirs")))? {
            cfg_dirs.push(fusion_config::path::resolve(
                &fusion_config::path::expanduser(&dd.to_str(), &ctx.env),
            )?);
        }
        if arg(&ns, "json").truthy() {
            let data = Py::Dict(d(vec![
                (
                    "folders",
                    Py::List(rows.iter().cloned().map(Py::Dict).collect()),
                ),
                ("config", Py::List(cfg_dirs.iter().map(s).collect())),
            ]));
            println!("{}", pycompat::json_dumps(&data, true).unwrap_or_default());
        } else {
            for w in &rows {
                let known = match get(w, "options") {
                    Py::Dict(o) => o.get_str("only_known_voices").cloned().unwrap_or(Py::None),
                    _ => Py::None,
                };
                let known = match known {
                    Py::None => {
                        cfg.get("watch_only_known_voices").truthy()
                            || cfg.get("only_known_voices").truthy()
                    }
                    v => v.truthy(),
                };
                let id = fusion_reads::db::i(get(w, "id")).unwrap_or(0);
                println!(
                    "{id:3} {} {}{}{}{}",
                    if get(w, "enabled").truthy() {
                        "on "
                    } else {
                        "off"
                    },
                    get(w, "path").to_str(),
                    if known { "  [known voices only]" } else { "" },
                    match get(w, "files") {
                        Py::None => String::new(),
                        v => format!("  ({} files)", v.to_str()),
                    },
                    match get(w, "note") {
                        v if v.truthy() => format!("  {}", v.to_str()),
                        _ => String::new(),
                    }
                );
            }
            for dd in &cfg_dirs {
                println!("  - on  {dd}  (config)");
            }
            if rows.is_empty() && cfg_dirs.is_empty() {
                println!("no folders watched (fusion watch --add DIR)");
            }
        }
        if !(once || !dirs.is_empty()) || listing {
            return Ok(0);
        }
    }
    let json_mode = arg(&ns, "json").truthy();
    let w = fusion_watch::Watcher::new(
        node_ctx(ctx, &cfg),
        &dirs,
        Arc::new(|m: &str| C::say(m)),
        Some(Arc::new(move |ev: pycompat::Dict| {
            if json_mode {
                println!(
                    "{}",
                    pycompat::json_dumps(&Py::Dict(ev), true).unwrap_or_default()
                );
            } else if get(&ev, "type").to_str() == "watch.file" {
                let status: String = match ev.get_str("status") {
                    Some(v) => v.to_str(),
                    None => String::new(),
                }
                .chars()
                .take(70)
                .collect();
                println!("{} {}", pad(&status, 70), get(&ev, "file").to_str());
            }
        })),
        true,
    );
    let rt = C::runtime()?;
    let interval = fusion_reads::py::number(cfg.get("watch_interval")).unwrap_or(60.0);
    let settle = fusion_reads::py::number(cfg.get("watch_settle")).unwrap_or(120.0);
    rt.block_on(async move {
        let me = w.clone();
        let folders = tokio::task::spawn_blocking(move || me.folders())
            .await
            .map_err(|e| Fail::Error(PyError::new("RuntimeError", e.to_string())))??;
        if folders.is_empty() {
            return Err(Fail::System(
                "no folders to watch: fusion watch DIR, fusion watch --add DIR, or watch_dirs in config".into(),
            ));
        }
        let n = folders.len();
        C::say(&format!(
            "watching {n} folder{} every {interval:.0}s (files are taken once unchanged for {settle:.0}s); Ctrl-C stops",
            if n != 1 { "s" } else { "" }
        ));
        tokio::select! {
            _ = w.run_forever(once) => Ok(0),
            _ = tokio::signal::ctrl_c() => {
                w.stop_run(); // the run mustn't carry on on its own
                Ok(130)
            }
        }
    })
}

// ------------------------------------------------------------------------------------- service, update

fn place(ctx: &Ctx) -> fusion_nodes::service::Place {
    fusion_nodes::service::Place {
        root: PathBuf::from(ctx.paths.root.to_string()),
        home: ctx.home(),
        env: ctx.env.clone(),
    }
}

fn runtime_exit(e: PyError) -> Fail {
    if e.is_a("RuntimeError") {
        Fail::System(e.message)
    } else {
        Fail::Error(e)
    }
}

pub fn service(ctx: &Ctx, argv: &[String]) -> Done {
    let mut p = Parser::new(&crate::common::prog("service")).description(
        "Run `fusion serve --watch` at login (launchd on macOS, systemd --user on Linux).",
    );
    p.add(
        &["action"],
        Opts::new().str_choices(&["install", "uninstall", "status"]),
    );
    p.add(
        &["--no-watch"],
        Opts::new().kind(Kind::StoreTrue).help("web UI only"),
    );
    p.add(&["--port"], Opts::new().typ(Type::Int));
    let ns = C::parse(&p, argv, ctx)?;
    let pl = place(ctx);
    let said = match text(&ns, "action").as_str() {
        "install" => {
            let extra: Vec<String> = match arg(&ns, "port") {
                v if v.truthy() => vec!["--port".into(), v.to_str()],
                _ => Vec::new(),
            };
            pl.install_service(!arg(&ns, "no_watch").truthy(), &extra)
                .map_err(runtime_exit)?
        }
        "uninstall" => pl.uninstall_service().map_err(runtime_exit)?,
        _ => pl.service_status(),
    };
    println!("{said}");
    Ok(0)
}

pub fn update(ctx: &Ctx, argv: &[String]) -> Done {
    let mut p = Parser::new(&crate::common::prog("update")).description(
        "Update this copy of Fusion in place (the old one is kept in ~/.config/pytts/backups), then top up its packages.",
    );
    p.add(
        &["--from"],
        Opts::new().dest("source").default_value(s("")).help(
            "a pytts.zip, a folder, or an https:// URL of a zip (default: git pull, in a git checkout)",
        ),
    );
    p.add(
        &["--check"],
        Opts::new()
            .kind(Kind::StoreTrue)
            .help("just show this copy's version and where it lives"),
    );
    let ns = C::parse(&p, argv, ctx)?;
    let pl = place(ctx);
    if arg(&ns, "check").truthy() {
        let kind = if pl.root.join(".git").exists() {
            " (git checkout)"
        } else if pl.checkout() {
            ""
        } else {
            " (installed package)"
        };
        println!(
            "Fusion {} in {}{kind}",
            fusion_config::VERSION,
            pl.root.to_string_lossy()
        );
        return Ok(0);
    }
    let said = pl
        .update(&text(&ns, "source"), &|m: &str| C::say(m))
        .map_err(runtime_exit)?;
    println!("{said}");
    Ok(0)
}
