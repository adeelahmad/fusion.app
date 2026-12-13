//! `pytts ai ...` (manage.py): AI from the command line: is it set up, set it up, the provider's models,
//! a round trip, the workflows, a workflow or a prompt on a recording, a chat about one, a question to
//! the whole archive (the agent and its tools), and the notes and reports kept in the catalogue. The
//! work is fusion-reads' (ai.rs, llm.rs: unit 9), as the API's.

use std::io::{BufRead, IsTerminal, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use fusion_config::PyError;
use fusion_config::settings::Settings;
use fusion_reads::ai::{self as A, Recording, Runner};
use fusion_reads::catalog as CAT;
use fusion_reads::llm::{self as L, Client};
use fusion_reads::llmgate::{Caller, set_caller};
use pycompat::argparse::{Kind, Opts, Type};
use pycompat::{Dict, Py};

use crate::common::{self as C, Ctx, Done, Fail, arg, d, get, int, s, text};

const AI_HELP: &str = "fusion ai COMMAND ...
  status                         is it set up, and with what
  setup [--provider P] [--model M] [--base-url U] [--key]   configure (the key is asked for, kept in the system's secret store)
  models                         the models the provider offers
  test                           a one-word round trip
  workflows                      built-in and your prompt workflows (~/.config/pytts/prompts/*.yml)
  summary FILE                   = run summary FILE
  run WORKFLOW|\"prompt\" FILE     run a workflow or your own prompt on a recording (FILE: path or #id)
  chat FILE [-m MESSAGE]         ask about one recording (interactive without -m)
  ask \"question\" [--deep] [--max-tools N] [--report out.md]   ask the whole archive (AI searches it)
  docs [FILE]                    AI notes and reports saved in the catalogue;  doc ID  prints one
Settings: ai_provider, ai_model, ai_base_url, ai_context_tokens, ai_output_language (fusion config).";

/// `_PROGRESS`: 'writing... 120 words' on one line of a terminal while a reply nobody reads live arrives.
static SHOWN: AtomicBool = AtomicBool::new(false);

fn writing(words: &Py) {
    if std::io::stderr().is_terminal() {
        eprint!("\rpytts: the model is writing... {} words ", words.to_str());
        let _ = std::io::stderr().flush();
        SHOWN.store(true, Ordering::SeqCst);
    }
}

fn clear() {
    if SHOWN.swap(false, Ordering::SeqCst) {
        eprint!("\r\x1b[K");
        let _ = std::io::stderr().flush();
    }
}

/// `_say(msg)`.
fn say(m: &str) {
    clear();
    eprintln!("fusion: {m}");
}

fn dumps(v: &Py, ensure_ascii: bool) -> String {
    pycompat::json_dumps(v, ensure_ascii).unwrap_or_default()
}

fn ev_str(ev: &Py, k: &str) -> Py {
    match ev {
        Py::Dict(e) => e.get_str(k).cloned().unwrap_or(Py::None),
        _ => Py::None,
    }
}

/// An LLMError ends the command with its message; anything else as it is.
fn llm(e: PyError) -> Fail {
    if e.kind == "LLMError" {
        Fail::System(e.message)
    } else {
        Fail::from(e)
    }
}

pub fn ai(ctx: &Ctx, argv: &[String]) -> Done {
    if argv.is_empty() || matches!(argv[0].as_str(), "-h" | "--help" | "help") {
        println!("{AI_HELP}");
        return Ok(0);
    }
    let (sub, rest) = (argv[0].as_str(), &argv[1..]);
    if !matches!(
        sub,
        "status"
            | "setup"
            | "models"
            | "test"
            | "workflows"
            | "summary"
            | "run"
            | "chat"
            | "ask"
            | "docs"
            | "doc"
    ) {
        return Err(Fail::System(format!("unknown: fusion ai {sub}\n{AI_HELP}")));
    }
    // waits and tries again, said on stderr (the answer is on stdout)
    let tell = |ev: Py| match ev_str(&ev, "type").to_str().as_str() {
        "ai.retry" => {
            let of = match ev_str(&ev, "of") {
                v if v.truthy() => format!(" of {}", v.to_str()),
                _ => String::new(),
            };
            eprintln!(
                "\npytts: the AI server didn't answer properly ({}): trying again in {} s (try {}{of})",
                ev_str(&ev, "why").to_str(),
                ev_str(&ev, "in").to_str(),
                ev_str(&ev, "try").to_str()
            );
        }
        "restart" => eprintln!("\npytts: writing the answer again from the start\n"),
        _ => {}
    };
    set_caller(Some(Arc::new(Caller {
        what: Mutex::new(format!("fusion ai {sub}")),
        priority: if matches!(sub, "chat" | "ask") {
            "interactive".into()
        } else {
            "normal".into()
        },
        note: Some(Box::new(tell)),
        ..Caller::default()
    })));
    match sub {
        "status" => status(ctx, rest),
        "setup" => setup(ctx, rest),
        "models" => models(ctx, rest),
        "test" => test(ctx, rest),
        "workflows" => workflows(ctx, rest),
        "summary" => {
            let mut a = vec!["summary".to_string()];
            a.extend(rest.iter().cloned());
            run(ctx, &a)
        }
        "run" => run(ctx, rest),
        "chat" => chat(ctx, rest),
        "ask" => ask(ctx, rest),
        "docs" => docs(ctx, rest),
        _ => doc(ctx, rest),
    }
}

/// `_client(cfg)`.
fn client(cfg: &Settings) -> Result<Client, Fail> {
    let c = Client::from_settings(cfg).map_err(|e| llm(e.into()))?;
    let problem = c.problem();
    if !problem.is_empty() {
        return Err(Fail::System(format!(
            "AI isn't set up: {problem}\n  fusion ai setup --provider openai --model <model> --key"
        )));
    }
    Ok(c)
}

fn status(ctx: &Ctx, argv: &[String]) -> Done {
    let p = C::parser("ai status", "Is AI set up?");
    let ns = C::parse(&p, argv, ctx)?;
    let cfg = C::settings(ctx, &ns, &[])?;
    let mut c = Client::from_settings(&cfg).map_err(|e| llm(e.into()))?;
    println!("{}", c.describe());
    let problem = c.problem();
    if !problem.is_empty() {
        println!("not ready: {problem}");
        return Ok(1);
    }
    let server = c.server_context();
    let configured = match cfg.get("ai_context_tokens") {
        Py::Int(n) => n.to_string().parse::<i64>().unwrap_or(0),
        _ => 0,
    };
    let used = c.context_tokens(configured);
    let more = match server {
        Some(n) if n != 0 && n < configured => {
            format!(" (the server runs it with {n}; ai_context_tokens is {configured})")
        }
        Some(n) if n != 0 => format!(" (server: {n})"),
        _ => String::new(),
    };
    println!("context: {used} tokens{more}");
    if c.provider == "ollama" && server.is_none_or(|n| n == 0) {
        println!(
            "  the server didn't say its context size for this model: Ollama cuts longer prompts silently. Set \
             OLLAMA_CONTEXT_LENGTH on the server (or PARAMETER num_ctx in the model's Modelfile), or lower \
             ai_context_tokens to match."
        );
    }
    println!(
        "thinking: {}",
        c.effort().unwrap_or_else(|| "model default".into())
    );
    println!("ready");
    Ok(0)
}

/// `getpass.getpass(prompt)`: the terminal's echo off while the line is typed; without a terminal, the
/// line from stdin after Python's warning.
fn getpass(prompt: &str) -> String {
    let mut line = String::new();
    if std::io::stdin().is_terminal() {
        eprint!("{prompt}");
        let _ = std::io::stderr().flush();
        let quiet = |on: bool| {
            let _ = std::process::Command::new("stty")
                .arg(if on { "-echo" } else { "echo" })
                .status();
        };
        quiet(true);
        let _ = std::io::stdin().lock().read_line(&mut line);
        quiet(false);
        eprintln!();
    } else {
        eprintln!("Warning: Password input may be echoed.");
        eprint!("{prompt}");
        let _ = std::io::stdin().lock().read_line(&mut line);
    }
    line.trim_end_matches(['\n', '\r']).to_string()
}

fn setup(ctx: &Ctx, argv: &[String]) -> Done {
    let mut p = C::parser(
        "ai setup",
        "Configure the AI provider (written to config.yml; the key to the system's secret store, or secrets.yml (0600)).",
    );
    let presets: Vec<&str> = L::PRESETS.iter().map(|(n, _, _)| *n).collect();
    p.add(&["--provider"], Opts::new().str_choices(&presets));
    p.add(&["--model"], Opts::new());
    p.add(&["--base-url"], Opts::new());
    p.add(
        &["--key"],
        Opts::new()
            .kind(Kind::StoreTrue)
            .help("ask for the API key (input hidden)"),
    );
    p.add(&["--context-tokens"], Opts::new().typ(Type::Int));
    p.add(
        &["--reasoning"],
        Opts::new()
            .str_choices(&["auto", "none", "low", "medium", "high"])
            .help("thinking models: how hard to think (auto: none on ollama / lmstudio)"),
    );
    p.add(
        &["--language"],
        Opts::new().help("language AI writes in (default English)"),
    );
    let ns = C::parse(&p, argv, ctx)?;
    let mut base_url = arg(&ns, "base_url").clone();
    if base_url.truthy() {
        let provider = match arg(&ns, "provider") {
            v if v.truthy() => v.to_str(),
            _ => C::settings(ctx, &ns, &[])?.get("ai_provider").to_str(),
        };
        base_url = s(L::normalize_url(&provider, &base_url.to_str()));
    }
    let mut values = Dict::new();
    for (k, v) in [
        ("ai_provider", arg(&ns, "provider").clone()),
        ("ai_model", arg(&ns, "model").clone()),
        ("ai_base_url", base_url),
        ("ai_context_tokens", arg(&ns, "context_tokens").clone()),
        ("ai_reasoning", arg(&ns, "reasoning").clone()),
        ("ai_output_language", arg(&ns, "language").clone()),
    ] {
        if !matches!(v, Py::None) {
            values.insert(s(k), v);
        }
    }
    if !values.is_empty() {
        let names: Vec<String> = values.iter().map(|(k, _)| k.to_str()).collect();
        let file = fusion_config::settings::set_config_values(&Py::Dict(values), &ctx.paths)?;
        println!("wrote {file}: {}", names.join(", "));
    }
    if arg(&ns, "key").truthy() {
        let key = pycompat::strip(&getpass("API key (input hidden): ")).to_string();
        fusion_config::settings::write_secret("ai_api_key", &key, &ctx.paths)?;
        let home = std::path::PathBuf::from(ctx.paths.home.to_string());
        let place = if fusion_config::vault::active(&home) {
            fusion_config::vault::store_name().to_string()
        } else {
            format!("{} (readable by you only)", ctx.paths.secrets_file())
        };
        println!(
            "{} the key in {place}",
            if key.is_empty() { "removed" } else { "saved" }
        );
    }
    let mut again = Vec::new();
    if arg(&ns, "config").truthy() {
        again.extend(["--config".to_string(), text(&ns, "config")]);
    }
    status(ctx, &again)
}

fn models(ctx: &Ctx, argv: &[String]) -> Done {
    let p = C::parser("ai models", "Models the provider offers.");
    let ns = C::parse(&p, argv, ctx)?;
    let cfg = C::settings(ctx, &ns, &[])?;
    let found = Client::from_settings(&cfg)
        .and_then(|c| c.models())
        .map_err(|e| Fail::System(e.message))?;
    if arg(&ns, "json").truthy() {
        println!(
            "{}",
            dumps(&Py::List(found.into_iter().map(Py::Str).collect()), true)
        );
    } else if found.is_empty() {
        println!("(none listed)");
    } else {
        println!("{}", found.join("\n"));
    }
    Ok(0)
}

fn test(ctx: &Ctx, argv: &[String]) -> Done {
    let p = C::parser("ai test", "A one-word round trip.");
    let ns = C::parse(&p, argv, ctx)?;
    let mut c = client(&C::settings(ctx, &ns, &[])?)?;
    let t = std::time::Instant::now();
    // an answer now, or why not
    set_caller(Some(Arc::new(Caller {
        what: Mutex::new("a test of the connection".into()),
        priority: "interactive".into(),
        retries: Some(0),
        ..Caller::default()
    })));
    let msg = Py::Dict(d(vec![
        ("role", s("user")),
        ("content", s("Reply with the single word: ready")),
    ]));
    let r = c
        .chat(&[msg], None, None, Some(20), None, "")
        .map_err(|e| Fail::System(e.message))?;
    println!(
        "{}: {} in {}s",
        c.describe(),
        pycompat::str_repr(pycompat::strip(&r.content)),
        fusion_reads::pyfmt::format(&Py::Float(t.elapsed().as_secs_f64()), ".1f")
            .unwrap_or_default()
    );
    Ok(0)
}

fn workflows(ctx: &Ctx, argv: &[String]) -> Done {
    let p = C::parser("ai workflows", "Prompt workflows.");
    let ns = C::parse(&p, argv, ctx)?;
    let home = ctx.home();
    let wfs = A::workflows(&home);
    if arg(&ns, "json").truthy() {
        println!(
            "{}",
            dumps(&Py::List(wfs.values().map(|w| w.summary()).collect()), true)
        );
        return Ok(0);
    }
    for w in wfs.values() {
        let kinds: Vec<String> = w.steps.iter().map(|st| get(st, "kind").to_str()).collect();
        println!(
            "{} {} - {} [{}; {}]",
            fusion_reads::pyfmt::format(&s(&w.name), "14s").unwrap_or_default(),
            w.title.to_str(),
            w.description.to_str(),
            w.source,
            kinds.join(" > ")
        );
    }
    println!(
        "\nyours go in {}/<name>.yml (same layout as pytts/prompts/*.yml)",
        fusion_config::path::PurePath::new(&home.join("prompts").to_string_lossy())
    );
    Ok(0)
}

/// `_resolve(store, ref)`: a recording by #id or by its path.
fn resolve(ctx: &Ctx, st: &fusion_catalogue::Store, reference: &str) -> Result<i64, Fail> {
    let r = pycompat::strip(reference).to_string();
    let bare = r.trim_start_matches('#');
    if pycompat::str_is_digit(bare) {
        let n = pycompat::int_from_str(bare).map_err(|e| PyError::new("ValueError", e))?;
        return Ok(n.to_string().parse().unwrap_or(i64::MAX));
    }
    let p = fusion_config::path::PurePath::new(&r)
        .expanduser(&ctx.env)?
        .to_string();
    let path = fusion_config::path::resolve(&p)?;
    match st.media_id(&s(path))? {
        Some(id) => Ok(id),
        None => Err(Fail::System(format!(
            "{r}: not in the catalogue (transcribe it first)"
        ))),
    }
}

fn run(ctx: &Ctx, argv: &[String]) -> Done {
    let mut p = C::parser(
        "ai run",
        "Run a workflow (or your own prompt in quotes) on a recording.",
    );
    p.add(&["workflow"], Opts::new());
    p.add(&["file"], Opts::new().help("path or #id"));
    p.add(
        &["--out"],
        Opts::new().help("also write the result to this Markdown file"),
    );
    p.add(
        &["--no-save"],
        Opts::new()
            .kind(Kind::StoreTrue)
            .help("don't keep it in the catalogue"),
    );
    let ns = C::parse(&p, argv, ctx)?;
    let cfg = C::settings(ctx, &ns, &[])?;
    let c = client(&cfg)?;
    let name = text(&ns, "workflow");
    let wf = match A::get_workflow(&ctx.home(), &name) {
        Ok(wf) => wf,
        Err(e) if e.is_a("ValueError") => return Err(Fail::System(e.message)),
        Err(e) => return Err(e.into()),
    };
    let json = arg(&ns, "json").truthy();
    let streamed = Arc::new(AtomicBool::new(false));
    let seen = streamed.clone();
    let event: A::Event = Arc::new(move |ev: Py| match ev_str(&ev, "type").to_str().as_str() {
        "text" if !json => {
            clear();
            seen.store(true, Ordering::SeqCst);
            print!("{}", ev_str(&ev, "text").to_str());
            let _ = std::io::stdout().flush();
        }
        "call" => say(&format!(
            "model call {}: {}",
            ev_str(&ev, "n").to_str(),
            ev_str(&ev, "label").to_str()
        )),
        "writing" if !json => writing(&ev_str(&ev, "words")),
        _ => {}
    });
    let st = C::open_store(&cfg, false)?;
    let model = c.model.clone();
    let done = (|| -> Result<Py, Fail> {
        let mid = resolve(ctx, &st, &text(&ns, "file"))?;
        let rec = Recording::load(&st, mid).map_err(llm)?;
        let mut runner = Runner::new(c, Arc::new(cfg.clone()), Some(event));
        let mut res = runner.run(&wf, &rec).map_err(llm)?;
        if !arg(&ns, "no_save").truthy()
            && let Py::Dict(r) = &mut res
        {
            let meta = Py::Dict(d(vec![
                ("calls", get(r, "calls").clone()),
                ("chunks", get(r, "chunks").clone()),
            ]));
            let title = format!("{} - {}", wf.title.to_str(), rec.title);
            let content = get(r, "content").to_str();
            let prompt = if wf.name == "custom" {
                name.clone()
            } else {
                String::new()
            };
            let id = CAT::save_doc(
                &st,
                &CAT::NewDoc {
                    media_id: Some(mid),
                    kind: "workflow",
                    title: &title,
                    content: &content,
                    workflow: &wf.name,
                    prompt: &prompt,
                    model: &model,
                    meta: Some(&meta),
                    collection_id: None,
                    voice: None,
                },
            )?;
            r.insert(s("doc_id"), int(id));
        }
        Ok(res)
    })();
    let _ = st.close();
    let res = done?;
    let content = match &res {
        Py::Dict(r) => get(r, "content").to_str(),
        _ => String::new(),
    };
    if json {
        println!("{}", dumps(&res, false));
    } else if !streamed.load(Ordering::SeqCst) {
        println!("{content}");
    } else {
        println!();
    }
    if arg(&ns, "out").truthy() {
        let out = text(&ns, "out");
        std::fs::write(&out, format!("{content}\n"))
            .map_err(|e| fusion_config::path::os_error(&e, &out))?;
        say(&format!("wrote {out}"));
    }
    Ok(0)
}

fn chat(ctx: &Ctx, argv: &[String]) -> Done {
    let mut p = C::parser(
        "ai chat",
        "Ask about one recording; follow-ups keep the conversation.",
    );
    p.add(&["file"], Opts::new().help("path or #id"));
    p.add(
        &["-m", "--message"],
        Opts::new()
            .kind(Kind::Append)
            .help("ask this (repeat for follow-ups); none = interactive"),
    );
    let ns = C::parse(&p, argv, ctx)?;
    let cfg = C::settings(ctx, &ns, &[])?;
    let c = client(&cfg)?;
    let model = c.model.clone();
    let event: A::Event = Arc::new(|ev: Py| {
        if ev_str(&ev, "type").to_str() == "text" {
            print!("{}", ev_str(&ev, "text").to_str());
            let _ = std::io::stdout().flush();
        }
    });
    let st = C::open_store(&cfg, false)?;
    let done = (|| -> Result<(), Fail> {
        let mid = resolve(ctx, &st, &text(&ns, "file"))?;
        let rec = Recording::load(&st, mid).map_err(llm)?;
        let summary = st
            .with(|db| {
                db.one(
                    "SELECT content FROM ai_docs WHERE media_id = ? AND workflow = 'summary' ORDER BY created DESC LIMIT 1",
                    &[int(mid)],
                )
            })?
            .map(|r| get(&r, "content").to_str())
            .unwrap_or_default();
        let mut runner = Runner::new(c, Arc::new(cfg.clone()), Some(event));
        let mut history: Vec<Py> = Vec::new();
        let mut chat_id: Option<i64> = None;
        let given: Option<Vec<String>> = match arg(&ns, "message") {
            Py::List(v) => Some(v.iter().map(Py::to_str).collect()),
            _ => None,
        };
        let mut questions = given.clone().unwrap_or_default().into_iter();
        if given.is_none() {
            say(&format!(
                "#{mid} {} ({}); empty line or Ctrl-D ends",
                rec.title, rec.duration
            ));
        }
        let stdin = std::io::stdin();
        loop {
            let q = if given.is_some() {
                match questions.next() {
                    Some(q) => q,
                    None => break,
                }
            } else {
                print!("\n? ");
                let _ = std::io::stdout().flush();
                let mut line = String::new();
                match stdin.lock().read_line(&mut line) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => pycompat::strip(&line).to_string(),
                }
            };
            if q.is_empty() {
                break;
            }
            let id = match chat_id {
                Some(id) => id,
                None => {
                    let title: String = q.chars().take(200).collect();
                    let id = CAT::new_chat(&st, Some(mid), &title, None)?;
                    chat_id = Some(id);
                    id
                }
            };
            CAT::add_message(&st, id, "user", &q, None)?;
            let answer =
                A::chat_answer(&mut runner, &rec, &history, &q, &summary, true).map_err(llm)?;
            println!();
            history.push(Py::Dict(d(vec![("role", s("user")), ("content", s(&q))])));
            history.push(Py::Dict(d(vec![
                ("role", s("assistant")),
                ("content", s(&answer)),
            ])));
            let meta = Py::Dict(d(vec![("model", s(&model))]));
            CAT::add_message(&st, id, "assistant", &answer, Some(&meta))?;
        }
        Ok(())
    })();
    let _ = st.close();
    done.map(|()| 0)
}

fn ask(ctx: &Ctx, argv: &[String]) -> Done {
    let mut p = C::parser(
        "ai ask",
        "Ask the whole archive: the AI searches, counts and reads transcripts with tools (up to a limit), then \
         answers with citations [#file @ hh:mm:ss].",
    );
    p.add(&["question"], Opts::new());
    p.add(
        &["--deep"],
        Opts::new()
            .kind(Kind::StoreTrue)
            .help("search broadly and keep digging (more tool calls)"),
    );
    p.add(
        &["--max-tools"],
        Opts::new()
            .typ(Type::Int)
            .help("tool calls before it must answer (default ai_tool_calls / ai_deep_tool_calls)"),
    );
    p.add(
        &["--report"],
        Opts::new()
            .metavar("FILE.md")
            .help("also write a report (kept in the catalogue too)"),
    );
    p.add(
        &["--quiet"],
        Opts::new()
            .kind(Kind::StoreTrue)
            .help("don't show the tool calls"),
    );
    let ns = C::parse(&p, argv, ctx)?;
    let cfg = C::settings(ctx, &ns, &[])?;
    let c = client(&cfg)?;
    let model = c.model.clone();
    let deep = arg(&ns, "deep").truthy();
    let limit = match arg(&ns, "max_tools") {
        v if v.truthy() => v.clone(),
        _ => cfg
            .get(if deep {
                "ai_deep_tool_calls"
            } else {
                "ai_tool_calls"
            })
            .clone(),
    };
    let limit = match limit {
        Py::Int(n) => n.to_string().parse::<i64>().unwrap_or(i64::MAX),
        _ => 8,
    };
    let quiet = arg(&ns, "quiet").truthy() || arg(&ns, "json").truthy();
    let event: A::Event = Arc::new(move |ev: Py| {
        if quiet {
            return;
        }
        match ev_str(&ev, "type").to_str().as_str() {
            "tool" => say(&format!(
                "[{}/{}] {} {}",
                ev_str(&ev, "n").to_str(),
                ev_str(&ev, "of").to_str(),
                ev_str(&ev, "name").to_str(),
                dumps(&ev_str(&ev, "args"), false)
            )),
            "note" => say(&ev_str(&ev, "text").to_str()),
            "writing" => writing(&ev_str(&ev, "words")),
            "call" if ev_str(&ev, "label") == s("report") => say("writing the report"),
            _ => {}
        }
    });
    let question = text(&ns, "question");
    let st = C::open_store(&cfg, false)?;
    let done = (|| -> Result<Py, Fail> {
        let mut agent = A::Agent::new(
            st.clone(),
            c,
            Arc::new(cfg.clone()),
            Some(event),
            limit,
            deep,
            None,
            "",
        );
        let mut res = agent.run(&question, &[]).map_err(llm)?;
        if arg(&ns, "report").truthy()
            && let Py::Dict(r) = &mut res
        {
            let file = text(&ns, "report");
            let md = agent.report(&question, &Py::Dict(r.clone())).map_err(llm)?;
            std::fs::write(&file, format!("{md}\n"))
                .map_err(|e| fusion_config::path::os_error(&e, &file))?;
            let meta = Py::Dict(d(vec![
                ("question", s(&question)),
                ("tool_calls", get(r, "tool_calls").clone()),
                ("sources", get(r, "sources").clone()),
                ("deep", Py::Bool(deep)),
            ]));
            let title: String = question.chars().take(200).collect();
            let id = CAT::save_doc(
                &st,
                &CAT::NewDoc {
                    media_id: None,
                    kind: "report",
                    title: &title,
                    content: &md,
                    workflow: "",
                    prompt: &question,
                    model: &model,
                    meta: Some(&meta),
                    collection_id: None,
                    voice: None,
                },
            )?;
            r.insert(s("report_id"), int(id));
            r.insert(s("report_file"), s(&file));
        }
        Ok(res)
    })();
    let _ = st.close();
    let res = done?;
    let Py::Dict(r) = &res else {
        return Ok(0);
    };
    if arg(&ns, "json").truthy() {
        println!("{}", dumps(&res, false));
        return Ok(0);
    }
    println!("{}", get(r, "answer").to_str());
    if let Py::List(sources) = get(r, "sources")
        && !sources.is_empty()
    {
        let named: Vec<String> = sources
            .iter()
            .map(|x| {
                format!(
                    "#{} {}",
                    ev_str(x, "id").to_str(),
                    ev_str(x, "name").to_str()
                )
            })
            .collect();
        println!("\nsources: {}", named.join(", "));
    }
    if get(r, "report_file").truthy() {
        say(&format!(
            "report written to {}",
            get(r, "report_file").to_str()
        ));
    }
    let n = get(r, "tool_calls");
    let one = matches!(n, Py::Int(i) if i == &1.into());
    say(&format!(
        "{} tool call{}",
        n.to_str(),
        if one { "" } else { "s" }
    ));
    Ok(0)
}

fn docs(ctx: &Ctx, argv: &[String]) -> Done {
    let mut p = C::parser("ai docs", "AI notes and reports kept in the catalogue.");
    p.add(
        &["file"],
        Opts::new().nargs(pycompat::argparse::Nargs::Optional),
    );
    let ns = C::parse(&p, argv, ctx)?;
    let cfg = C::settings(ctx, &ns, &[])?;
    let st = C::open_store(&cfg, false)?;
    let done = (|| -> Result<Vec<Dict>, Fail> {
        let mid = match arg(&ns, "file") {
            v if v.truthy() => Some(resolve(ctx, &st, &v.to_str())?),
            _ => None,
        };
        Ok(CAT::docs(&st, mid, None, 100, None, None)?)
    })();
    let _ = st.close();
    let rows = done?;
    if arg(&ns, "json").truthy() {
        println!(
            "{}",
            dumps(&Py::List(rows.into_iter().map(Py::Dict).collect()), true)
        );
        return Ok(0);
    }
    for r in &rows {
        let created = match get(r, "created") {
            Py::Int(n) => pycompat::int_to_f64(n),
            Py::Float(x) => *x,
            other => {
                return Err(Fail::Error(PyError::new(
                    "TypeError",
                    format!(
                        "'{}' object cannot be interpreted as an integer",
                        other.type_name()
                    ),
                )));
            }
        };
        let when = pycompat::datetime::local_strftime("%Y-%m-%d %H:%M", created);
        let media = match get(r, "media_id") {
            v if v.truthy() => format!("  (#{})", v.to_str()),
            _ => String::new(),
        };
        println!(
            "{} {when} {} {}{media}",
            fusion_reads::pyfmt::format(get(r, "id"), "4d")
                .map_err(|_| PyError::new("ValueError", "id"))?,
            fusion_reads::pyfmt::format(get(r, "kind"), "8s")
                .map_err(|_| PyError::new("ValueError", "kind"))?,
            get(r, "title").to_str()
        );
    }
    Ok(0)
}

fn doc(ctx: &Ctx, argv: &[String]) -> Done {
    let mut p = C::parser("ai doc", "Print one saved AI note or report.");
    p.add(&["id"], Opts::new().typ(Type::Int));
    let ns = C::parse(&p, argv, ctx)?;
    let cfg = C::settings(ctx, &ns, &[])?;
    let id = match arg(&ns, "id") {
        Py::Int(n) => n.to_string().parse::<i64>().unwrap_or(i64::MAX),
        _ => 0,
    };
    let st = C::open_store(&cfg, false)?;
    let found = CAT::doc(&st, id);
    let _ = st.close();
    let Some(found) = found? else {
        return Err(Fail::System(format!(
            "no document {}",
            arg(&ns, "id").to_str()
        )));
    };
    if arg(&ns, "json").truthy() {
        println!("{}", dumps(&Py::Dict(found), false));
    } else {
        println!("{}", get(&found, "content").to_str());
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    #[test]
    fn help_lists_every_command() {
        for c in [
            "status",
            "setup",
            "models",
            "test",
            "workflows",
            "summary",
            "run",
            "chat",
            "ask",
            "docs",
        ] {
            assert!(super::AI_HELP.contains(&format!("\n  {c} ")), "{c}");
        }
    }

    #[test]
    fn llm_errors_end_with_their_message() {
        let e = fusion_config::PyError::new("LLMError", "the server said no");
        assert!(
            matches!(super::llm(e), crate::common::Fail::System(m) if m == "the server said no")
        );
    }
}
