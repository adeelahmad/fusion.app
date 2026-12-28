//! The AI routes of web/server.py (ai_status, ai_workflows, ai_models, ai_test, ai_run, ai_chat,
//! ai_ask), archive_api.py (ai_fix, person_profile) and meta_api.py (the collection index).
//!
//! The routes that start a job check what they're given here and, while the original owns the
//! jobs (until the lift), hand the request to it; `JOBS_HERE` switches them to this side's jobs.

use std::sync::Arc;

use fusion_catalogue::Store;
use fusion_config::{PyError, Result};
use pycompat::{Dict, Py};

use crate::activity::Entry;
use crate::ai::{self, Agent, Event, Recording, Runner};
use crate::api::{Api, Reply, Request, fail};
use crate::catalog as C;
use crate::db::{self, at};
use crate::jobs::{self, Job};
use crate::llm::Client;
use crate::py::{dict, int, s};

/// The jobs are this side's (the lift) or the original's (the transition).
pub const JOBS_HERE: bool = true;

pub const ROUTES: [&str; 12] = [
    "GET /api/ai/status",
    "GET /api/ai/workflows",
    "GET /api/ai/models",
    "POST /api/ai/test",
    "POST /api/ai/run",
    "POST /api/ai/chat",
    "POST /api/ai/ask",
    "POST /api/files/{id}/ai-fix",
    "POST /api/people/{name}/profile",
    "GET /api/collections/{id}/rag",
    "POST /api/collections/{id}/rag/build",
    "POST /api/collections/{id}/rag/search",
];

pub fn handle(
    api: &Arc<Api>,
    st: &Arc<Store>,
    route: &str,
    req: &Request,
) -> Option<Result<Reply>> {
    if !ROUTES.contains(&route) {
        return None;
    }
    Some(match route {
        "GET /api/ai/status" => status(api, req),
        "GET /api/ai/workflows" => Ok(Reply::ok(Py::List(
            ai::workflows(&crate::api::home(api))
                .values()
                .map(ai::Workflow::summary)
                .collect(),
        ))),
        "GET /api/ai/models" => Ok(models(api)),
        "POST /api/ai/test" => test(api),
        "POST /api/ai/run" => run(api, st, req),
        "POST /api/ai/chat" => chat(api, st, req),
        "POST /api/ai/ask" => ask(api, st, req),
        "POST /api/files/{id}/ai-fix" => fix(api, st, req),
        "POST /api/people/{name}/profile" => profile(api, st, req),
        "GET /api/collections/{id}/rag" => {
            let home = (!crate::jobs_api::original_running()).then(|| crate::api::home(api));
            api.cfg()
                .and_then(|cfg| crate::rag::status(st, &s(req.param("id")), &cfg, home.as_deref()))
                .map(Reply::ok)
        }
        // the original's LanceDB index while it runs; the vectors kept here once it doesn't
        _ if crate::jobs_api::original_running() => Ok(Reply::Original),
        "POST /api/collections/{id}/rag/build" => rag_build(api, req),
        "POST /api/collections/{id}/rag/search" => rag_search(api, st, req),
        _ => Ok(Reply::Original),
    })
}

fn client(api: &Api) -> Result<Client> {
    Ok(Client::from_settings(&*api.cfg()?)?)
}

/// `need_ai()`: the client, or why it can't be used yet (a ValueError: 400).
pub fn need_ai(api: &Api) -> Result<Client> {
    let c = client(api)?;
    let problem = c.problem();
    if !problem.is_empty() {
        return Err(db::value_error(format!(
            "AI isn't set up: {problem} (Settings)"
        )));
    }
    Ok(c)
}

fn status(api: &Api, req: &Request) -> Result<Reply> {
    let mut c = client(api)?;
    let problem = c.problem();
    let mut out = Dict::new();
    for (k, v) in [
        ("ready", Py::Bool(problem.is_empty())),
        ("problem", s(problem.clone())),
        ("describe", s(c.describe())),
        ("provider", s(c.provider.clone())),
        ("model", s(c.model.clone())),
        (
            "thinking",
            s(c.effort().unwrap_or_else(|| "model default".into())),
        ),
    ] {
        out.insert(s(k), v);
    }
    if req.q("server").is_some_and(|v| !v.is_empty()) && problem.is_empty() {
        let sc = c.server_context();
        out.insert(s("server_context"), sc.map_or(Py::None, int));
        let cfg = api.cfg()?;
        let configured = db::i(cfg.get("ai_context_tokens")).unwrap_or(0);
        out.insert(s("context"), int(c.context_tokens(configured)));
    }
    Ok(Reply::ok(Py::Dict(out)))
}

fn models(api: &Api) -> Reply {
    match client(api).and_then(|c| c.models().map_err(PyError::from)) {
        Ok(m) => Reply::ok(dict([("models", crate::py::strs(&m))])),
        Err(e) => fail(&py_str(&e), 502),
    }
}

/// `str(e)`.
fn py_str(e: &PyError) -> String {
    if e.kind == "KeyError" {
        pycompat::str_repr(&e.message)
    } else {
        e.message.clone()
    }
}

fn test(api: &Api) -> Result<Reply> {
    let mut c = client(api)?;
    let problem = c.problem();
    if !problem.is_empty() {
        return Ok(fail(&problem, 400));
    }
    let t = fusion_catalogue::clock::time();
    let before = crate::llmgate::caller();
    crate::llmgate::set_caller(Some(Arc::new(crate::llmgate::Caller {
        what: std::sync::Mutex::new("a test of the connection".into()),
        priority: "interactive".into(), // an answer now
        retries: Some(0),
        ..crate::llmgate::Caller::default()
    })));
    let ask = [dict([
        ("role", s("user")),
        ("content", s("Reply with the single word: ready")),
    ])];
    let got = c.chat(&ask, None, None, Some(20), None, "");
    crate::llmgate::set_caller(before);
    Ok(match got {
        Ok(r) => {
            let seconds = pycompat::round_float(fusion_catalogue::clock::time() - t, 2);
            let reply: String = pycompat::strip(&r.content).chars().take(200).collect();
            let sc = c.server_context();
            Reply::ok(dict([
                ("reply", s(reply)),
                ("model", s(r.model)),
                ("seconds", Py::Float(seconds)),
                ("server_context", sc.map_or(Py::None, int)),
            ]))
        }
        Err(e) => fail(&e.message, 502),
    })
}

/// A job's events (`server.threadsafe(job)`).
pub fn events_of(job: &Arc<Job>) -> Event {
    let j = job.clone();
    Arc::new(move |ev: Py| j.add(ev))
}

fn to_int(v: &Py) -> Result<i64> {
    crate::py::py_int(v).map_err(|e| PyError::parse(&e, "ValueError"))
}

/// `data[k]`.
fn item<'a>(d: &'a Dict, k: &str) -> Result<&'a Py> {
    d.get_str(k).ok_or_else(|| db::key_error(k))
}

fn get<'a>(d: &'a Dict, k: &str) -> &'a Py {
    d.get_str(k).unwrap_or(&Py::None)
}

fn text_of(v: &Py) -> String {
    if v.truthy() {
        v.to_str()
    } else {
        String::new()
    }
}

fn run(api: &Arc<Api>, st: &Arc<Store>, req: &Request) -> Result<Reply> {
    let data = req.json()?;
    let client = need_ai(api)?;
    let cid = get(&data, "collection_id").clone();
    let mid = match get(&data, "file_id") {
        Py::None => None,
        _ => Some(to_int(item(&data, "file_id")?)?),
    };
    if mid.is_none() && matches!(cid, Py::None) {
        return Err(db::value_error("file_id or collection_id"));
    }
    let default = if matches!(cid, Py::None) {
        "summary"
    } else {
        "collection_summary"
    };
    let wanted = {
        let w = get(&data, "workflow");
        let p = get(&data, "prompt");
        if w.truthy() {
            w.to_str()
        } else if p.truthy() {
            p.to_str()
        } else {
            default.to_string()
        }
    };
    let wf = ai::get_workflow(&crate::api::home(api), &wanted)?;
    if !JOBS_HERE {
        return Ok(Reply::Original);
    }
    let (a, st2) = (api.clone(), st.clone());
    let save = data.get_str("save").is_none_or(Py::truthy);
    let use_summaries = data.get_str("use_summaries").is_none_or(Py::truthy);
    let prompt = text_of(get(&data, "prompt"));
    let wf2 = wf.clone();
    let work: jobs::Work = Arc::new(move |job: &Arc<Job>| {
        let (col, rec) = if matches!(cid, Py::None) {
            (None, Recording::load(&st2, mid.unwrap_or(0))?)
        } else {
            let col = crate::collect::resolve(&st2, &cid)?;
            let rec = Recording::collection(&st2, col, use_summaries)?;
            let count = get(&rec.extra, "count").to_str();
            let used = get(&rec.extra, "summaries_used");
            job.add(dict([
                ("type", s("note")),
                (
                    "text",
                    s(format!(
                        "{count} recordings{}",
                        if used.truthy() {
                            format!(", {} by their summaries", used.to_str())
                        } else {
                            String::new()
                        }
                    )),
                ),
            ]));
            (Some(col), rec)
        };
        let title = format!("{} - {}", wf2.title.to_str(), rec.title);
        if let Some(c) = crate::llmgate::caller() {
            c.set_what(&title); // (its AI calls, as the System page lists them)
        }
        let model = client.model.clone();
        let mut runner = Runner::new(client.clone(), a.cfg()?, Some(events_of(job)));
        let res = runner.run(&wf2, &rec)?;
        let content = crate::py::get_or_none(&res, "content").to_str();
        let calls = crate::py::get_or_none(&res, "calls").clone();
        let chunks = crate::py::get_or_none(&res, "chunks").clone();
        let mut doc_id = Py::None;
        if save {
            let meta = dict([("calls", calls.clone()), ("chunks", chunks.clone())]);
            doc_id = int(C::save_doc(
                &st2,
                &C::NewDoc {
                    media_id: mid,
                    kind: if col.is_some_and(|c| c != 0) {
                        "collection"
                    } else {
                        "workflow"
                    },
                    title: &title,
                    content: &content,
                    workflow: &wf2.name,
                    prompt: &prompt,
                    model: &model,
                    meta: Some(&meta),
                    collection_id: col,
                    voice: None,
                },
            )?);
        }
        let mut e = Entry::new("ai");
        e.media_id = mid.map_or(Py::None, int);
        e.collection_id = col;
        e.detail = Some(dict([("workflow", s(wf2.name.clone()))]));
        a.log(&st2, e);
        Ok(dict([
            ("content", s(content)),
            ("doc_id", doc_id),
            ("calls", calls),
            ("chunks", chunks),
        ]))
    });
    let job = jobs::new_job(api, "workflow", &wf.title.to_str(), work);
    Ok(Reply::ok(dict([("job", s(job.id.clone()))])))
}

/// The embedder the settings choose (local models run in this process; no outside Python).
pub fn embedder(api: &Api) -> Result<crate::rag::Embedder> {
    crate::rag::Embedder::new(&*api.cfg()?, &crate::api::home(api))
}

/// POST /api/collections/{id}/rag/build: a job indexes the collection (meta_api.py `rag_build`).
fn rag_build(api: &Arc<Api>, req: &Request) -> Result<Reply> {
    let d = req.json()?;
    let cid = s(req.param("id"));
    let force = get(&d, "force").truthy();
    let a = api.clone();
    let work: jobs::Work = Arc::new(move |job: &Arc<Job>| {
        let st = a.store()?;
        let cfg = a.cfg()?;
        let emb = embedder(&a)?;
        let j = job.clone();
        // (told after each recording, its passages saved: a pause holds it there)
        let step = move |ev| {
            j.add(ev);
            j.go_on();
        };
        let res = crate::rag::build(&st, &cid, &cfg, &emb, Some(&step), force)?;
        let mut detail = Dict::new();
        detail.insert(s("index"), cid.clone());
        for k in ["indexed", "passages"] {
            detail.insert(s(k), crate::py::get_or_none(&res, k).clone());
        }
        let mut e = Entry::new("ai");
        e.detail = Some(Py::Dict(detail));
        a.log(&st, e);
        Ok(res)
    });
    let job = jobs::new_job(api, "index", "Indexing the collection", work);
    Ok(Reply::ok(dict([("job", s(job.id.clone()))])))
}

/// POST /api/collections/{id}/rag/search: {q, k} - the closest passages.
fn rag_search(api: &Arc<Api>, st: &Arc<Store>, req: &Request) -> Result<Reply> {
    let d = req.json()?;
    let q = pycompat::strip(&match d.get_str("q") {
        Some(v) if v.truthy() => crate::graph::pstr(v),
        _ => String::new(),
    })
    .to_string();
    if q.is_empty() {
        return Err(db::value_error("what to look for?"));
    }
    let k = match d.get_str("k") {
        Some(v) if v.truthy() => to_int(v)?,
        _ => 10,
    };
    let emb = embedder(api)?;
    Ok(Reply::ok(crate::rag::search(
        st,
        &s(req.param("id")),
        &emb,
        &q,
        usize::try_from(k).unwrap_or(0),
        3,
    )?))
}

/// `rag_answer`: the answer from a collection's index - its closest passages, then one call that cites them.
#[expect(
    clippy::too_many_arguments,
    reason = "server.py's rag_answer and the job's own state"
)]
fn rag_answer(
    api: &Arc<Api>,
    st: &Arc<Store>,
    client: &Client,
    cid: i64,
    name: &str,
    question: &str,
    history: &[Py],
    emit: &Event,
) -> Result<Dict> {
    emit(dict([
        ("type", s("tool")),
        ("name", s("semantic_search")),
        ("args", dict([("query", s(question))])),
    ]));
    let cfg = api.cfg()?;
    let k = match cfg.get("rag_passages") {
        v if v.truthy() => to_int(v)?,
        _ => 12,
    };
    let emb = embedder(api)?;
    let passages = match crate::rag::search(
        st,
        &int(cid),
        &emb,
        question,
        usize::try_from(k).unwrap_or(0),
        3,
    )? {
        Py::List(v) => v,
        _ => Vec::new(),
    };
    let mut recs: Vec<String> = passages
        .iter()
        .map(|p| crate::py::get_or_none(p, "media_id").to_str())
        .collect();
    recs.sort();
    recs.dedup();
    emit(dict([
        ("type", s("result")),
        ("name", s("semantic_search")),
        (
            "text",
            s(format!(
                "{} passages from {} recordings",
                passages.len(),
                recs.len()
            )),
        ),
    ]));
    let mut out = Dict::new();
    if passages.is_empty() {
        out.insert(
            s("answer"),
            s("Nothing in this collection's index is close to that question."),
        );
        out.insert(s("sources"), Py::List(Vec::new()));
        out.insert(s("passages"), Py::List(Vec::new()));
        out.insert(s("tool_calls"), int(1));
        return Ok(out);
    }
    let mut runner = Runner::new(client.clone(), cfg, Some(emit.clone()));
    let messages = crate::rag::answer_messages(name, &passages, history, question, ai::SYSTEM);
    let answer = runner.call(&messages, &s("answer"), true)?;
    let sources: Vec<Py> = passages
        .iter()
        .map(|p| {
            let g = |k: &str| crate::py::get_or_none(p, k).clone();
            let title = if g("title").truthy() {
                g("title")
            } else {
                g("name")
            };
            dict([
                ("file_id", g("media_id")),
                ("name", title),
                ("t", g("t0")),
                (
                    "text",
                    s(g("text").to_str().chars().take(300).collect::<String>()),
                ),
                ("score", g("score")),
            ])
        })
        .collect();
    out.insert(s("answer"), s(answer));
    out.insert(s("sources"), Py::List(sources));
    out.insert(s("passages"), int(passages.len() as i64));
    out.insert(s("tool_calls"), int(1));
    Ok(out)
}

fn history_of(st: &Store, chat_id: i64) -> Result<Vec<Py>> {
    Ok(C::chat_messages(st, chat_id)?
        .iter()
        .map(|m| {
            dict([
                ("role", at(m, "role").clone()),
                ("content", at(m, "content").clone()),
            ])
        })
        .collect())
}

fn chat(api: &Arc<Api>, st: &Arc<Store>, req: &Request) -> Result<Reply> {
    let data = req.json()?;
    let client = need_ai(api)?;
    let mid = to_int(item(&data, "file_id")?)?;
    let question =
        pycompat::strip(&data.get_str("message").map_or_else(String::new, Py::to_str)).to_string();
    if question.is_empty() {
        return Err(db::value_error("empty message"));
    }
    if !JOBS_HERE {
        return Ok(Reply::Original);
    }
    let given = get(&data, "chat_id").clone();
    let (a, st2, q) = (api.clone(), st.clone(), question.clone());
    let work: jobs::Work = Arc::new(move |job: &Arc<Job>| {
        let rec = Recording::load(&st2, mid)?;
        let chat_id = if given.truthy() {
            to_int(&given)?
        } else {
            C::new_chat(&st2, Some(mid), &q, None)?
        };
        let history = history_of(&st2, chat_id)?;
        C::add_message(&st2, chat_id, "user", &q, None)?;
        let summary = db::one(
            &st2,
            "SELECT content FROM ai_docs WHERE media_id = ? AND workflow = 'summary' ORDER BY created DESC LIMIT 1",
            &[int(mid)],
        )?
        .map(|r| text_of(at(&r, "content")))
        .unwrap_or_default();
        let model = client.model.clone();
        let mut runner = Runner::new(client.clone(), a.cfg()?, Some(events_of(job)));
        let answer = ai::chat_answer(&mut runner, &rec, &history, &q, &summary, true)?;
        C::add_message(
            &st2,
            chat_id,
            "assistant",
            &answer,
            Some(&dict([("model", s(model))])),
        )?;
        Ok(dict([("chat_id", int(chat_id)), ("answer", s(answer))]))
    });
    let title: String = question.chars().take(80).collect();
    let job = jobs::new_job(api, "chat", &title, work);
    Ok(Reply::ok(dict([("job", s(job.id.clone()))])))
}

/// `_title(md, fallback)`: a report's # heading.
fn report_title(md: &str, fallback: &str) -> String {
    for line in pycompat::splitlines(md) {
        if let Some(rest) = line.strip_prefix("# ") {
            return pycompat::strip(rest).chars().take(200).collect();
        }
    }
    fallback.chars().take(200).collect()
}

fn ask(api: &Arc<Api>, st: &Arc<Store>, req: &Request) -> Result<Reply> {
    let data = req.json()?;
    let client = need_ai(api)?;
    let question = pycompat::strip(
        &data
            .get_str("question")
            .map_or_else(String::new, Py::to_str),
    )
    .to_string();
    if question.is_empty() {
        return Err(db::value_error("empty question"));
    }
    let deep = get(&data, "deep").truthy();
    let cfg = api.cfg()?;
    let given = get(&data, "max_calls");
    let max_calls = if given.truthy() {
        to_int(given)?
    } else {
        to_int(cfg.get(if deep {
            "ai_deep_tool_calls"
        } else {
            "ai_tool_calls"
        }))?
    };
    let rag = get(&data, "rag").truthy();
    if !JOBS_HERE || (rag && crate::jobs_api::original_running()) {
        // (answers from a collection's index: the original's LanceDB while it runs)
        return Ok(Reply::Original);
    }
    let want_report = get(&data, "report").truthy();
    let chat_given = get(&data, "chat_id").clone();
    let col = get(&data, "collection_id").clone();
    let (a, st2, q) = (api.clone(), st.clone(), question.clone());
    let work: jobs::Work = Arc::new(move |job: &Arc<Job>| {
        let (mut scope, mut scope_name, mut cid) = (None, String::new(), None);
        if !matches!(col, Py::None) {
            let c = crate::collect::resolve(&st2, &col)?;
            scope = Some(crate::collect::member_ids(&st2, c)?);
            scope_name = at(&crate::collect::get(&st2, c)?, "name").to_str();
            cid = Some(c);
        }
        let chat_id = if chat_given.truthy() {
            to_int(&chat_given)?
        } else {
            C::new_chat(&st2, None, &q, cid)?
        };
        let history = history_of(&st2, chat_id)?;
        C::add_message(
            &st2,
            chat_id,
            "user",
            &q,
            Some(&dict([("deep", Py::Bool(deep))])),
        )?;
        let steps = Arc::new(std::sync::Mutex::new(Vec::<Py>::new()));
        let (j, kept) = (job.clone(), steps.clone());
        let keep: Event = Arc::new(move |ev: Py| {
            let typ = crate::py::get_or_none(&ev, "type").to_str();
            if matches!(typ.as_str(), "tool" | "result" | "thinking" | "note")
                && let Py::Dict(d) = &ev
            {
                let mut short = Dict::new();
                for (k, v) in d.iter() {
                    short.insert(
                        k.clone(),
                        match v {
                            Py::Str(t) => s(t.chars().take(1500).collect::<String>()),
                            other => other.clone(),
                        },
                    );
                }
                kept.lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push(Py::Dict(short));
            }
            j.add(ev);
        });
        if rag && let Some(c) = cid {
            let res = rag_answer(&a, &st2, &client, c, &scope_name, &q, &history, &keep)?;
            let meta = dict([
                (
                    "sources",
                    res.get_str("sources").cloned().unwrap_or(Py::None),
                ),
                ("rag", Py::Bool(true)),
                (
                    "passages",
                    res.get_str("passages").cloned().unwrap_or(Py::None),
                ),
            ]);
            C::add_message(
                &st2,
                chat_id,
                "assistant",
                &res.get_str("answer").map(Py::to_str).unwrap_or_default(),
                Some(&meta),
            )?;
            let mut e = Entry::new("ask");
            e.detail = Some(dict([
                ("q", s(q.chars().take(200).collect::<String>())),
                ("rag", Py::Bool(true)),
            ]));
            a.log(&st2, e);
            let mut out = res;
            out.insert(s("chat_id"), int(chat_id));
            return Ok(Py::Dict(out));
        }
        let model = client.model.clone();
        let mut agent = Agent::new(
            st2.clone(),
            client.clone(),
            a.cfg()?,
            Some(keep),
            max_calls,
            deep,
            scope.as_deref(),
            &scope_name,
        );
        let res = agent.run(&q, &history)?;
        let g = |k: &str| crate::py::get_or_none(&res, k).clone();
        let all_steps = steps.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let last80 = all_steps[all_steps.len().saturating_sub(80)..].to_vec();
        C::add_message(
            &st2,
            chat_id,
            "assistant",
            &g("answer").to_str(),
            Some(&dict([
                ("tool_calls", g("tool_calls")),
                ("sources", g("sources")),
                ("steps", Py::List(last80)),
                ("deep", Py::Bool(deep)),
            ])),
        )?;
        let mut e = Entry::new("ask");
        e.detail = Some(dict([
            ("q", s(q.chars().take(200).collect::<String>())),
            ("tool_calls", g("tool_calls")),
        ]));
        a.log(&st2, e);
        let mut out = match res.clone() {
            Py::Dict(d) => d,
            _ => Dict::new(),
        };
        out.insert(s("chat_id"), int(chat_id));
        if want_report {
            let md = agent.report(&q, &res)?;
            let meta = dict([
                ("question", s(q.clone())),
                ("tool_calls", g("tool_calls")),
                ("sources", g("sources")),
                ("deep", Py::Bool(deep)),
            ]);
            let id = C::save_doc(
                &st2,
                &C::NewDoc {
                    media_id: None,
                    kind: "report",
                    title: &report_title(&md, &q),
                    content: &md,
                    workflow: "",
                    prompt: &q,
                    model: &model,
                    meta: Some(&meta),
                    collection_id: None,
                    voice: None,
                },
            )?;
            out.insert(s("report_id"), int(id));
            out.insert(s("report"), s(md));
        }
        Ok(Py::Dict(out))
    });
    let title: String = question.chars().take(80).collect();
    let job = jobs::new_job(api, "ask", &title, work);
    Ok(Reply::ok(dict([("job", s(job.id.clone()))])))
}

fn fix(api: &Arc<Api>, st: &Arc<Store>, req: &Request) -> Result<Reply> {
    let mid = req.int_param("id")?;
    let d = req.json()?;
    let client = need_ai(api)?;
    let wanted = get(&d, "lines");
    let mut rows = db::all(
        st,
        "SELECT s.idx, s.t0, COALESCE(v.name, s.speaker) AS speaker, s.text FROM segments s LEFT JOIN speakers sp ON \
         sp.media_id = s.media_id AND sp.label = s.speaker LEFT JOIN voices v ON v.id = sp.voice_id \
         WHERE s.media_id = ? AND s.text != '' ORDER BY s.idx",
        &[int(mid)],
    )?;
    if wanted.truthy() {
        let mut keep = Vec::new();
        for i in crate::py::iter_or_empty(Some(wanted))? {
            keep.push(to_int(&i)?);
        }
        rows.retain(|r| db::i(at(r, "idx")).is_some_and(|x| keep.contains(&x)));
    }
    if rows.is_empty() {
        return Err(db::value_error("no lines to fix"));
    }
    if !JOBS_HERE {
        return Ok(Reply::Original);
    }
    let mut names: Vec<String> = rows
        .iter()
        .map(|r| at(r, "speaker"))
        .filter(|v| v.truthy())
        .map(Py::to_str)
        .collect();
    names.sort();
    names.dedup();
    let names = names.join(", ");
    let lang = {
        let l = get(&d, "language");
        if l.truthy() {
            l.to_str()
        } else {
            "same".into()
        }
    };
    let instructions = text_of(get(&d, "instructions"));
    let a = api.clone();
    let n = rows.len();
    let work: jobs::Work = Arc::new(move |job: &Arc<Job>| {
        let mut c = client.clone();
        let props = ai::fix_lines(
            &mut c,
            &*a.cfg()?,
            &rows,
            &lang,
            &instructions,
            &names,
            Some(events_of(job)),
            40,
            3,
        )?;
        Ok(dict([
            ("proposals", Py::List(props)),
            ("lines", int(rows.len() as i64)),
            ("language", s(lang.clone())),
            ("model", s(c.model.clone())),
        ]))
    });
    let job = jobs::new_job(
        api,
        "ai_fix",
        &format!("Fix {n} line{} with AI", if n != 1 { "s" } else { "" }),
        work,
    );
    Ok(Reply::ok(dict([("job", s(job.id.clone()))])))
}

fn profile(api: &Arc<Api>, st: &Arc<Store>, req: &Request) -> Result<Reply> {
    let name = req.param("name").to_string();
    let client = need_ai(api)?;
    if !JOBS_HERE {
        return Ok(Reply::Original);
    }
    let (a, st2) = (api.clone(), st.clone());
    let home = crate::api::home(api);
    let who = name.clone();
    let work: jobs::Work = Arc::new(move |job: &Arc<Job>| {
        let rec = Recording::person(&st2, &who)?;
        let wf = ai::get_workflow(&home, "person_profile")?;
        let model = client.model.clone();
        let mut runner = Runner::new(client.clone(), a.cfg()?, Some(events_of(job)));
        let res = runner.run(&wf, &rec)?;
        let content = crate::py::get_or_none(&res, "content").to_str();
        let meta = dict([("calls", crate::py::get_or_none(&res, "calls").clone())]);
        let doc_id = C::save_doc(
            &st2,
            &C::NewDoc {
                media_id: None,
                kind: "profile",
                title: &format!("Profile - {}", rec.title),
                content: &content,
                workflow: "person_profile",
                prompt: "",
                model: &model,
                meta: Some(&meta),
                collection_id: None,
                voice: Some(&rec.title),
            },
        )?;
        let mut e = Entry::new("ai");
        e.detail = Some(dict([
            ("workflow", s("person_profile")),
            ("voice", s(rec.title.clone())),
        ]));
        a.log(&st2, e);
        Ok(dict([
            ("content", s(content)),
            ("doc_id", int(doc_id)),
            ("calls", crate::py::get_or_none(&res, "calls").clone()),
        ]))
    });
    let job = jobs::new_job(api, "profile", &format!("Profile of {name}"), work);
    Ok(Reply::ok(dict([("job", s(job.id.clone()))])))
}
