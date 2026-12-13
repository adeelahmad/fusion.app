//! `pytts rag` (commands.py): a collection's semantic index - how far it's built, building it, searching
//! it by meaning, and an answer from its closest passages. The index is fusion-reads' (rag.rs: the vectors
//! in `<home>/lancedb/vectors.db`, local embeddings in this process through fusion-ml), as the API's.

use std::io::Write as _;
use std::sync::Arc;

use fusion_config::PyError;
use fusion_reads::rag as G;
use fusion_reads::text::hms;
use pycompat::Py;
use pycompat::argparse::{Kind, Nargs, Opts, Type};

use crate::common::{self as C, Ctx, Done, Fail, arg, d, get, int, s, text};

/// `format(value, spec)`, as an f-string's `{value:spec}`.
fn pf(v: &Py, spec: &str) -> Result<String, Fail> {
    fusion_reads::pyfmt::format(v, spec).map_err(|e| {
        Fail::Error(match e {
            fusion_reads::pyfmt::FmtError::Hard(kind, m) => PyError::new(kind, m),
            fusion_reads::pyfmt::FmtError::Soft(m) => PyError::new("ValueError", m),
        })
    })
}

/// An LLMError the command doesn't catch: Python names its class with the module.
fn llm(e: PyError) -> Fail {
    if e.kind == "LLMError" {
        Fail::Error(PyError::new("pytts.llm.LLMError", e.message))
    } else {
        Fail::from(e)
    }
}

/// The embedder the settings choose (local models run in this process; no outside Python).
fn embedder(ctx: &Ctx, cfg: &fusion_config::settings::Settings) -> Result<G::Embedder, Fail> {
    Ok(G::Embedder::new(cfg, &ctx.home())?)
}

pub fn rag(ctx: &Ctx, argv: &[String]) -> Done {
    let mut p = C::parser(
        "rag",
        "A collection's semantic index: build it, search it by meaning, answer from it.",
    );
    p.add(
        &["action"],
        Opts::new().str_choices(&["status", "build", "search", "ask"]),
    );
    p.add(&["collection"], Opts::new().help("its name or number"));
    p.add(
        &["text"],
        Opts::new()
            .nargs(Nargs::ZeroOrMore)
            .help("what to look for / the question"),
    );
    p.add(
        &["--force"],
        Opts::new()
            .kind(Kind::StoreTrue)
            .help("build: index every recording again"),
    );
    p.add(
        &["-n", "--limit"],
        Opts::new().typ(Type::Int).default_value(int(8)),
    );
    let ns = C::parse(&p, argv, ctx)?;
    let cfg = C::settings(ctx, &ns, &[])?;
    let action = text(&ns, "action");
    let collection = arg(&ns, "collection").clone();
    let st = C::open_store(&cfg, true)?;
    let done = (|| -> Result<Py, Fail> {
        match action.as_str() {
            "status" => Ok(G::status(&st, &collection, &cfg, Some(&ctx.home()))?),
            "build" => {
                // (a collection that isn't there is said before the embeddings are set up, as the original)
                G::ensure_schema(&st)?;
                let cid = fusion_reads::collect::resolve(&st, &collection)?;
                fusion_reads::collect::member_ids(&st, cid)?;
                let emb = embedder(ctx, &cfg)?;
                let progress = |ev: Py| {
                    let g = |k: &str| match &ev {
                        Py::Dict(e) => e.get_str(k).cloned().unwrap_or(Py::None),
                        _ => Py::None,
                    };
                    eprint!("\r  {}/{}", g("done").to_str(), g("total").to_str());
                    let _ = std::io::stderr().flush();
                };
                Ok(G::build(
                    &st,
                    &collection,
                    &cfg,
                    &emb,
                    Some(&progress),
                    arg(&ns, "force").truthy(),
                )?)
            }
            _ => {
                let words: Vec<String> = match arg(&ns, "text") {
                    Py::List(v) => v.iter().map(Py::to_str).collect(),
                    _ => Vec::new(),
                };
                let question = pycompat::strip(&words.join(" ")).to_string();
                if question.is_empty() {
                    return Err(Fail::System(format!(
                        "fusion rag {action}: say what to look for"
                    )));
                }
                let limit = fusion_reads::py::py_int(arg(&ns, "limit"))
                    .map_err(|e| PyError::new("ValueError", e))?;
                // (a limit under one takes nothing; Python's slicing would make that "all but the last")
                let k = usize::try_from(limit).unwrap_or(0);
                // (an empty collection finds nothing before any embeddings are set up, as the original)
                let cid = fusion_reads::collect::resolve(&st, &collection)?;
                let hits = if fusion_reads::collect::member_ids(&st, cid)?.is_empty() {
                    Py::List(Vec::new())
                } else {
                    G::search(&st, &collection, &embedder(ctx, &cfg)?, &question, k, 3)?
                };
                if action == "search" {
                    return Ok(hits);
                }
                let client =
                    fusion_reads::llm::Client::from_settings(&cfg).map_err(|e| llm(e.into()))?;
                let problem = client.problem();
                if !problem.is_empty() {
                    return Err(Fail::System(format!(
                        "answering needs an AI provider: {problem}"
                    )));
                }
                let cid = fusion_reads::collect::resolve(&st, &collection)?;
                let name = get(&fusion_reads::collect::get(&st, cid)?, "name").to_str();
                let event: fusion_reads::ai::Event = Arc::new(|ev: Py| {
                    if let Py::Dict(e) = &ev
                        && get(e, "type") == &s("text")
                    {
                        print!("{}", get(e, "text").to_str());
                        let _ = std::io::stdout().flush();
                    }
                });
                let mut runner =
                    fusion_reads::ai::Runner::new(client, Arc::new(cfg.clone()), Some(event));
                let passages = match &hits {
                    Py::List(v) => v.clone(),
                    _ => Vec::new(),
                };
                let messages =
                    G::answer_messages(&name, &passages, &[], &question, fusion_reads::ai::SYSTEM);
                let answer = runner.call(&messages, &s("answer"), true).map_err(llm)?;
                println!();
                Ok(Py::Dict(d(vec![("answer", s(answer)), ("passages", hits)])))
            }
        }
    })();
    let _ = st.close();
    let res = done?;
    let g = |k: &str| match &res {
        Py::Dict(r) => get(r, k).clone(),
        _ => Py::None,
    };
    let shown = match action.as_str() {
        "status" => {
            let model = if g("model").truthy() {
                g("model")
            } else {
                g("problem")
            };
            format!(
                "{} of {} recordings indexed ({} passages, {} changed since); embeddings: {}",
                g("indexed").to_str(),
                g("recordings").to_str(),
                g("passages").to_str(),
                g("stale").to_str(),
                model.to_str()
            )
        }
        "build" => {
            eprintln!();
            format!(
                "indexed {}, unchanged {}, {} passages ({})",
                g("indexed").to_str(),
                g("unchanged").to_str(),
                g("passages").to_str(),
                g("model").to_str()
            )
        }
        "search" => {
            let mut parts = Vec::new();
            if let Py::List(hits) = &res {
                for h in hits {
                    let Py::Dict(h) = h else { continue };
                    let title = if get(h, "title").truthy() {
                        get(h, "title")
                    } else {
                        get(h, "name")
                    };
                    let said: String = get(h, "text").to_str().chars().take(200).collect();
                    parts.push(format!(
                        "{}  {}  {}\n      {said}",
                        pf(get(h, "score"), ".2f")?,
                        title.to_str(),
                        hms(fusion_reads::py::number(get(h, "t0")), false)
                    ));
                }
            }
            if parts.is_empty() {
                "nothing close".into()
            } else {
                parts.join("\n")
            }
        }
        _ => String::new(),
    };
    C::out(&ns, &res, &shown);
    Ok(0)
}
