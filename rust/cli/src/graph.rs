//! `pytts graph` (commands.py): the knowledge graph from the command line, through the same graph code
//! the API uses (fusion-reads); `dbpedia-import` loads DBpedia's label dumps (dbpedia_import.rs).

use std::sync::Arc;

use fusion_config::PyError;
use fusion_config::settings::Settings;
use fusion_reads::llm::Client;
use fusion_reads::{
    dbpedia, graph as G, graph_ai as GA, graph_build as GB, graph_edit as GE, graph_groups as GG,
    graph_review as GR,
};
use pycompat::argparse::{Kind, Nargs, Opts};
use pycompat::{Dict, Py};

use crate::common::{self as C, Ctx, Done, Fail, arg, d, get, int, s, text};

/// `client()`: the AI client the settings describe, or why there's none.
fn client(cfg: &Settings) -> Result<Client, Fail> {
    let c = Client::from_settings(cfg).map_err(PyError::from)?;
    let problem = c.problem();
    if !problem.is_empty() {
        return Err(Fail::System(format!(
            "this needs an AI provider: {problem}"
        )));
    }
    Ok(c)
}

/// `note(ev)`: a build's or refinement's progress on stderr.
fn note(ev: Py) {
    if let Py::Dict(ev) = &ev
        && matches!(ev.get_str("type"), Some(Py::Str(t)) if t == "progress" || t == "file")
    {
        let part = |k: &str| match ev.get_str(k) {
            Some(v) => v.to_str(),
            None => String::new(),
        };
        eprint!("\r  {}/{}", part("done"), part("total"));
    }
}

pub fn graph(ctx: &Ctx, argv: &[String]) -> Done {
    let mut p = C::parser(
        "graph",
        "The knowledge graph: who talks with whom, what they mention, linked to DBpedia; refined with AI for the \
         recordings you choose; asked questions.",
    );
    p.add(
        &["action"],
        Opts::new().str_choices(&[
            "status",
            "build",
            "refine",
            "link",
            "groups",
            "pairs",
            "ask",
            "show",
            "export",
            "dbpedia-import",
            "review",
        ]),
    );
    p.add(
        &["args"],
        Opts::new().nargs(Nargs::ZeroOrMore).help(
            "recording numbers (build, refine), a question (ask), a name (show), files (dbpedia-import: labels [types])",
        ),
    );
    p.add(
        &["--all"],
        Opts::new()
            .kind(Kind::StoreTrue)
            .help("build: every recording"),
    );
    p.add(
        &["--force"],
        Opts::new()
            .kind(Kind::StoreTrue)
            .help("build: again even when nothing changed"),
    );
    p.add(
        &["--collection"],
        Opts::new().help("refine / ask / export: a collection (name or number)"),
    );
    p.add(
        &["--mode"],
        Opts::new()
            .default_value(s("auto"))
            .help("ask: auto | passages | local | global | drift"),
    );
    p.add(
        &["--format"],
        Opts::new()
            .default_value(s("json"))
            .help("export: json | graphml"),
    );
    p.add(&["-o", "--output"], Opts::new().help("export: write here"));
    p.add(
        &["--no-ai"],
        Opts::new()
            .kind(Kind::StoreTrue)
            .help("review: only the free word lists, no AI model"),
    );
    p.add(
        &["--find"],
        Opts::new()
            .kind(Kind::StoreTrue)
            .help("pairs: look for more first"),
    );
    let ns = C::parse(&p, argv, ctx)?;
    let action = text(&ns, "action");
    let cfg = C::settings(ctx, &ns, &[])?;
    fusion_reads::stopwords::configure(&cfg);
    let st = C::open_store(&cfg, true)?;
    let done = run(&ns, &cfg, &st, &action);
    let _ = st.close();
    let Some(res) = done? else {
        return Ok(0);
    };
    let text = pycompat::json_dumps_opts(
        &res,
        &pycompat::JsonOpts {
            ensure_ascii: false,
            indent: Some(1),
            separators: None,
            sort_keys: false,
        },
    )
    .unwrap_or_default();
    C::out(&ns, &res, &text);
    Ok(0)
}

fn run(
    ns: &pycompat::argparse::Namespace,
    cfg: &Settings,
    st: &Arc<fusion_catalogue::Store>,
    action: &str,
) -> Result<Option<Py>, Fail> {
    let words: Vec<String> = match arg(ns, "args") {
        Py::List(v) => v.iter().map(Py::to_str).collect(),
        _ => Vec::new(),
    };
    let mut ids: Vec<i64> = Vec::new();
    for w in &words {
        if pycompat::str_is_digit(w) {
            let n = pycompat::int_from_str(w).map_err(|e| PyError::new("ValueError", e))?;
            ids.push(n.to_string().parse().unwrap_or(i64::MAX));
        }
    }
    // the DBpedia cache, for what may look things up (made beside the catalogue when it isn't there)
    let dbp = if matches!(
        action,
        "build" | "refine" | "link" | "status" | "dbpedia-import"
    ) {
        Some((dbpedia::DBpedia::new(cfg)?, Arc::new(cfg.clone())))
    } else {
        None
    };
    let settings = dbp.as_ref().map(|(_, c)| c.clone());
    let progress: &dyn Fn(Py) = &note;
    let collection = arg(ns, "collection").clone();
    let res: Py = match action {
        "status" => {
            let mut out = G::status(st)?;
            if let Some((db, _)) = &dbp {
                out.insert(s("dbpedia"), db.counts()?);
            }
            Py::Dict(out)
        }
        "build" => {
            let force = arg(ns, "force").truthy();
            if arg(ns, "all").truthy() {
                st.with(|db| {
                    db.execute("UPDATE kg_files SET dirty = 1", &[])?;
                    db.commit()
                })?;
                let mut total = Dict::new();
                loop {
                    let r = GB::catch_up(st, settings.clone(), 200, None, force, None)?;
                    let Py::Dict(r) = r else { break };
                    for (k, v) in r.iter() {
                        if let Py::Int(n) = v {
                            let before = match total.get(k) {
                                Some(Py::Int(b)) => b.clone(),
                                _ => 0.into(),
                            };
                            total.insert(k.clone(), Py::Int(before + n));
                        }
                    }
                    let n = |k: &str| match get(&r, k) {
                        Py::Int(n) => n.to_string().parse::<i64>().unwrap_or(0),
                        _ => 0,
                    };
                    if n("built") + n("unchanged") + n("failed") < 200 {
                        break;
                    }
                }
                Py::Dict(total)
            } else {
                GB::catch_up(
                    st,
                    settings.clone(),
                    25,
                    (!ids.is_empty()).then(|| ids.clone()),
                    force,
                    Some(progress),
                )?
            }
        }
        "refine" => {
            if collection.truthy() {
                ids =
                    G::scope_media(st, "collection", &collection, None, None)?.unwrap_or_default();
            }
            if ids.is_empty() {
                return Err(Fail::System(
                    "fusion graph refine: which recordings? (numbers, or --collection)".into(),
                ));
            }
            let mut c = client(cfg)?;
            GA::refine(st, cfg, &mut c, &ids, Some(progress), settings.clone())?
        }
        "link" => {
            let mut gctx = GB::context(st, settings.clone())?;
            Py::Dict(d(vec![(
                "linked",
                int(GB::link_pending(st, &mut gctx, None, 1000)?),
            )]))
        }
        "review" => {
            // the name review (ADR-096): everyday words hidden, then AI batches and duplicate pairs
            let t = if arg(ns, "no_ai").truthy() {
                GR::round(st, None, "words", 0, None)?
            } else {
                let mut c = client(cfg)?;
                if !GR::trusted(&c) {
                    return Err(Fail::System(
                        "Fusion's own model is too small to tell names from words. Choose a larger one in \
                         Settings › AI, or use --no-ai for the word lists only"
                            .into(),
                    ));
                }
                let owners: Vec<String> = match cfg.get("graph_owner_names") {
                    Py::List(v) | Py::Tuple(v) => v.iter().map(Py::to_str).collect(),
                    _ => Vec::new(),
                };
                GR::refresh_pairs(st, &owners)?;
                let by = GR::model_of(cfg);
                let mut ask = GR::client_ask(&mut c);
                GR::round(st, Some(&mut ask), &by, 1000, None)?
            };
            t.to_py()
        }
        "groups" => {
            GG::build(st, &GG::Options::default())?;
            GG::listing(st, 0, None)?
        }
        "pairs" => {
            if arg(ns, "find").truthy() {
                GE::find_pairs(st, 5000)?;
            }
            GE::pairs(st, "open", 200)?
        }
        "ask" => {
            let q = pycompat::strip(&words.join(" ")).to_string();
            if q.is_empty() {
                return Err(Fail::System("fusion graph ask: the question".into()));
            }
            let mut c = client(cfg)?;
            let scope = if collection.truthy() {
                "collection"
            } else {
                "all"
            };
            GA::ask(
                st,
                &mut c,
                &q,
                &text(ns, "mode"),
                scope,
                &collection,
                8,
                2,
                None,
            )?
        }
        "show" => {
            let hits = G::search(st, &words.join(" "), 1)?;
            let first = match &hits {
                Py::List(v) => v.first().cloned(),
                _ => None,
            };
            let Some(Py::Dict(hit)) = first else {
                return Err(Fail::System("nothing in the graph is called that".into()));
            };
            let id = match get(&hit, "id") {
                Py::Int(n) => n.to_string().parse::<i64>().unwrap_or(0),
                _ => 0,
            };
            Py::Dict(G::entity(st, id, 50)?)
        }
        "dbpedia-import" => {
            let Some((db, _)) = &dbp else {
                return Ok(None);
            };
            let Some(labels) = words.first() else {
                return Err(Fail::System(
                    "fusion graph dbpedia-import LABELS.ttl[.bz2] [TYPES.ttl[.bz2]]".into(),
                ));
            };
            let types = words.get(1).map(String::as_str);
            let n = crate::dbpedia_import::import_labels(
                db,
                labels,
                types,
                &crate::dbpedia_import::note,
            )?;
            Py::Dict(d(vec![("labels", int(n)), ("cache", s(&db.path))]))
        }
        _ => {
            // export
            let o = G::ViewOpts {
                scope: if collection.truthy() {
                    "collection".into()
                } else {
                    "all".into()
                },
                ref_: collection.clone(),
                min_links: Some(1),
                limit: 1_000_000_000,
                ..G::ViewOpts::default()
            };
            let g = G::view(st, &o)?;
            let text = if text(ns, "format") == "graphml" {
                G::graphml(&g)
            } else {
                pycompat::json_dumps_opts(
                    &g.to_py(),
                    &pycompat::JsonOpts {
                        ensure_ascii: false,
                        indent: Some(1),
                        separators: None,
                        sort_keys: false,
                    },
                )
                .unwrap_or_default()
            };
            let out = text_or_none(arg(ns, "output"));
            if let Some(out) = out {
                std::fs::write(&out, &text).map_err(|e| fusion_config::path::os_error(&e, &out))?;
                return Ok(Some(Py::Dict(d(vec![
                    ("written", s(&out)),
                    ("nodes", int(g.nodes.len() as i64)),
                    ("edges", int(g.edges.len() as i64)),
                ]))));
            }
            println!("{text}");
            return Ok(None);
        }
    };
    drop(dbp);
    Ok(Some(res))
}

fn text_or_none(v: &Py) -> Option<String> {
    if v.truthy() { Some(v.to_str()) } else { None }
}
