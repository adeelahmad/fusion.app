//! `/api/bench…`: benchmarks for the Benchmarks page and agents (ADR-083). Model work (simulating, judging,
//! improving, running) starts as a job on a thread of its own; `GET /api/bench/{slug}` shows its progress.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};

use fusion_config::PyError;
use fusion_flow::StepError;
use fusion_reads::api::{Api, Reply, Request};
use serde_json::{Value, json};

use super::agent::{self, Run};
use super::{
    Agent, Bench, Criterion, Item, Review, Turn, calibration, guide_digest, inter_annotator,
    item_row, not_found, now, summary, value_error,
};
use crate::llm::Model;

pub const ROUTES: [&str; 11] = [
    "GET /api/bench",
    "POST /api/bench",
    "GET /api/bench/{slug}",
    "POST /api/bench/{slug}",
    "POST /api/bench/{slug}/import",
    "POST /api/bench/{slug}/review",
    "POST /api/bench/{slug}/jobs",
    "POST /api/bench/{slug}/split",
    "GET /api/bench/{slug}/items/{id}",
    "POST /api/bench/{slug}/items/{id}",
    "GET /api/bench/{slug}/runs/{key}",
];

/// The jobs started here, by `slug:job`: their progress.
static JOBS: LazyLock<Mutex<BTreeMap<String, Value>>> =
    LazyLock::new(|| Mutex::new(BTreeMap::new()));

fn jobs() -> MutexGuard<'static, BTreeMap<String, Value>> {
    JOBS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Jobs a node or the page can ask for.
pub const JOB_KINDS: [&str; 6] = [
    "simulate", "targeted", "judge", "improve", "run", "coverage",
];

fn ok(v: Value) -> Reply {
    Reply::ok(fusion_resources::model::py_of_json(&v))
}

fn body_of(req: &Request) -> Result<Value, PyError> {
    if req.body.iter().all(u8::is_ascii_whitespace) {
        return Ok(json!({}));
    }
    let v: Value = serde_json::from_slice(&req.body)
        .map_err(|e| value_error(format!("the body isn't JSON: {e}")))?;
    if v.is_object() {
        Ok(v)
    } else {
        Err(value_error("the body isn't a JSON object"))
    }
}

fn of_step(e: StepError) -> PyError {
    PyError::new("ValueError", e.message)
}

fn text(b: &Value, k: &str) -> String {
    b.get(k)
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("")
        .to_string()
}

fn int(b: &Value, k: &str, d: i64) -> i64 {
    b.get(k).and_then(Value::as_i64).unwrap_or(d)
}

/// A route of these, answered; None for any other (`fusion_reads::api::Extra`).
pub fn route(api: &Arc<Api>, route: &str, req: &Request) -> Option<Result<Reply, PyError>> {
    if !ROUTES.contains(&route) {
        return None;
    }
    Some(answer(api, route, req))
}

/// Everything the page shows of a benchmark.
pub fn detail(home: &Path, b: &Bench, req: Option<&Request>) -> Result<Value, PyError> {
    let items = super::items(home, &b.slug)?;
    let q = |k: &str| req.and_then(|r| r.q(k)).unwrap_or("").to_string();
    let (state, source) = (q("state"), q("source"));
    let rows: Vec<Value> = items
        .iter()
        .rev()
        .filter(|i| state.is_empty() || i.state().word() == state)
        .filter(|i| source.is_empty() || i.source == source)
        .map(item_row)
        .collect();
    let guide = guide_digest(b);
    let mut judges: Vec<String> = items
        .iter()
        .flat_map(|i| i.judged.iter())
        .filter(|j| j.guide == guide)
        .map(|j| j.model.clone())
        .collect();
    judges.sort();
    judges.dedup();
    let calibrations: Vec<Value> = judges
        .iter()
        .map(|m| {
            json!({"model": m,
                   "calibration_dev": calibration(&items, b, m, &|i| i.pool == "calibration" && i.portion == "dev"),
                   "calibration_heldout": calibration(&items, b, m, &|i| i.pool == "calibration" && i.portion == "heldout"),
                   "all": calibration(&items, b, m, &|_| true)})
        })
        .collect();
    let coverage: Value = fusion_crypt::door::read(super::dir(home, &b.slug).join("coverage.json"))
        .ok()
        .and_then(|x| serde_json::from_slice(&x).ok())
        .unwrap_or(Value::Null);
    let prefix = format!("{}:", b.slug);
    let running: Vec<Value> = jobs()
        .iter()
        .filter(|(k, _)| k.starts_with(&prefix))
        .map(|(_, v)| v.clone())
        .collect();
    Ok(
        json!({"bench": b, "guide_digest": guide, "summary": summary(&items), "items": rows,
              "agreement": inter_annotator(&items, &b.criteria), "calibrations": calibrations,
              "coverage": coverage, "runs": agent::runs(home, &b.slug), "jobs": running}),
    )
}

fn turns_of(v: &Value) -> Vec<Turn> {
    let list = v
        .get("turns")
        .or_else(|| v.get("messages"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    list.iter()
        .filter_map(|t| {
            let role = match t["role"].as_str().unwrap_or("") {
                "user" | "customer" | "human" => "user",
                "assistant" | "agent" | "ai" | "bot" => "assistant",
                "tool_call" => "tool_call",
                "tool" | "function" => "tool",
                _ => return None,
            };
            let content = match &t["content"] {
                Value::String(s) => s.clone(),
                Value::Null => String::new(),
                other => other.to_string(),
            };
            Some(Turn {
                role: role.into(),
                content,
                tool: t["tool"]
                    .as_str()
                    .or_else(|| t["name"].as_str())
                    .unwrap_or("")
                    .to_string(),
                args: t.get("args").cloned().unwrap_or(Value::Null),
            })
        })
        .collect()
}

/// Real conversations: given (`conversations`, or `jsonl` text with one per line), or `from: "ask"` (the newest
/// `limit` Ask chats). Each is masked as a dataset's rows are (names from the people graph, emails, numbers…) unless
/// `mask` is false. Only conversations where the agent replied after a customer message are kept.
fn import(api: &Arc<Api>, home: &Path, b: &Bench, body: &Value) -> Result<Value, PyError> {
    let mut convs: Vec<Value> = body
        .get("conversations")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    for line in text(body, "jsonl").lines() {
        if line.trim().is_empty() {
            continue;
        }
        convs.push(
            serde_json::from_str(line)
                .map_err(|e| value_error(format!("jsonl: a line isn't JSON: {e}")))?,
        );
    }
    if text(body, "from") == "ask" {
        let st = api.store()?;
        let limit = int(body, "limit", 50).clamp(1, 1000);
        let chats = fusion_reads::db::all(
            &st,
            "SELECT id FROM chats ORDER BY id DESC LIMIT ?",
            &[fusion_reads::py::int(limit)],
        )?;
        for c in chats {
            let id = pycompat::to_json(&pycompat::Py::Dict(c))["id"]
                .as_i64()
                .unwrap_or(0);
            let msgs = fusion_reads::catalog::chat_messages(&st, id)?;
            let msgs: Vec<Value> = msgs
                .into_iter()
                .map(|m| pycompat::to_json(&pycompat::Py::Dict(m)))
                .map(|m| json!({"role": m["role"], "content": m["content"]}))
                .collect();
            convs.push(json!({"id": format!("ask-{id}"), "turns": msgs}));
        }
    }
    let mask = body.get("mask").and_then(Value::as_bool).unwrap_or(true);
    let masker = if mask {
        Some(
            crate::data::masker_for(&crate::App::bare(api.clone()), &format!("bench-{}", b.slug))
                .map_err(of_step)?,
        )
    } else {
        None
    };
    let mut new = Vec::new();
    let mut skipped = 0usize;
    for c in &convs {
        let mut turns = turns_of(c);
        let mut masked = 0usize;
        if let Some(m) = &masker {
            for t in &mut turns {
                let (text, spans) = m.mask("content", &t.content);
                masked += spans.iter().filter(|s| s.rule != "mask").count();
                t.content = text;
            }
        }
        if super::reply(&turns).iter().all(|t| t.role != "assistant") {
            skipped += 1;
            continue;
        }
        new.push(Item {
            id: c["id"].as_str().unwrap_or("").to_string(),
            source: match c["source"].as_str() {
                Some(s) if super::SOURCES.contains(&s) => s.to_string(),
                _ => "real".into(),
            },
            category: c["category"].as_str().unwrap_or("").to_string(),
            turns,
            masked,
            ..Item::default()
        });
    }
    let n = super::add_items(home, &b.slug, new)?;
    Ok(json!({"added": n, "skipped": skipped, "masked": mask}))
}

/// The settings a body may change: title, agent, models, guide, criteria, categories, seed, trust.
fn edit(b: &mut Bench, body: &Value) -> Result<(), PyError> {
    let t = text(body, "title");
    if !t.is_empty() {
        b.title = t;
    }
    if let Some(a) = body.get("agent") {
        b.agent = serde_json::from_value::<Agent>(a.clone())
            .map_err(|e| value_error(format!("agent: {e}")))?;
        for tool in &b.agent.tools {
            if tool.name.trim().is_empty() || tool.name.contains(char::is_whitespace) {
                return Err(value_error(format!(
                    "agent: a tool needs a name without spaces, not `{}`",
                    tool.name
                )));
            }
        }
    }
    for (k, slot) in [
        ("agent_model", &mut b.agent_model),
        ("simulator_model", &mut b.simulator_model),
        ("judge_model", &mut b.judge_model),
    ] {
        if let Some(v) = body.get(k) {
            if !v.is_object() {
                return Err(value_error(format!(
                    "{k}: an object of model params (endpoint, provider, model)"
                )));
            }
            *slot = v.clone();
        }
    }
    if let Some(g) = body.get("guide").and_then(Value::as_str) {
        b.guide = g.to_string();
    }
    if let Some(c) = body.get("criteria") {
        let c: Vec<Criterion> =
            serde_json::from_value(c.clone()).map_err(|e| value_error(format!("criteria: {e}")))?;
        super::check_criteria(&c)?;
        b.criteria = c;
    }
    if let Some(c) = body.get("categories") {
        b.categories = serde_json::from_value(c.clone())
            .map_err(|e| value_error(format!("categories: {e}")))?;
    }
    let seed = text(body, "seed");
    if !seed.is_empty() {
        b.seed = seed;
    }
    if let Some(k) = body.get("trust_kappa").and_then(Value::as_f64) {
        b.trust_kappa = k.clamp(0.0, 1.0);
    }
    Ok(())
}

/// Starts a job on its own thread (one of each kind per benchmark at a time).
pub fn start_job(api: &Arc<Api>, b: Bench, body: &Value) -> Result<Value, PyError> {
    let job = text(body, "job");
    if !JOB_KINDS.contains(&job.as_str()) {
        return Err(value_error(format!("job: one of {}", JOB_KINDS.join(", "))));
    }
    let key = format!("{}:{job}", b.slug);
    {
        let mut j = jobs();
        if j.get(&key).is_some_and(|x| x["state"] == "running") {
            return Ok(json!({"key": key, "state": "running"}));
        }
        j.insert(
            key.clone(),
            json!({"key": key, "job": job, "state": "running", "message": "starting", "started": now()}),
        );
    }
    let api = api.clone();
    let body = body.clone();
    let k2 = key.clone();
    std::thread::spawn(move || {
        let said = |m: &str| {
            if let Some(x) = jobs().get_mut(&k2) {
                x["message"] = json!(m);
            }
        };
        let stopped = || jobs().get(&k2).is_some_and(|x| x["state"] == "stopping");
        let got = run_job(&api, &b, &job, &body, &said, &stopped, None);
        let mut j = jobs();
        if let Some(x) = j.get_mut(&k2) {
            match got {
                Ok(v) => {
                    x["state"] = json!("done");
                    x["message"] = json!("done");
                    x["result"] = v;
                }
                Err(e) => {
                    x["state"] = json!("failed");
                    x["message"] = json!(e.message);
                }
            }
            x["finished"] = json!(now());
        }
    });
    Ok(json!({"key": key, "state": "running"}))
}

/// A job, on this thread: the result (with the tokens it took).
pub fn run_job(
    api: &Arc<Api>,
    b: &Bench,
    job: &str,
    body: &Value,
    said: &dyn Fn(&str),
    stop: &dyn Fn() -> bool,
    scope: Option<fusion_spend::Scope>,
) -> Result<Value, StepError> {
    let home = fusion_reads::api::home(api);
    if job == "coverage" {
        said("embedding the customer messages");
        return coverage_job(api, &home, b, body);
    }
    let scope = scope.unwrap_or_else(|| fusion_spend::Scope::chat().with_source("benchmark"));
    let bare = crate::App::bare(api.clone());
    let make = |params: &Value| -> Result<Model, StepError> {
        let mut m = Model::for_node(&bare, params)?;
        m.runner.client.spend = Some(scope.clone());
        Ok(m)
    };
    let what = format!("Benchmarks › {}", b.title);
    let r = Run {
        stop,
        said,
        what: &what,
    };
    let max = int(body, "max", 200).clamp(1, 5000) as usize;
    let (mut v, tokens) = match job {
        "simulate" | "targeted" => agent::job_simulate(
            &home,
            b,
            &make,
            int(body, "count", 10).clamp(1, 200) as usize,
            job == "targeted",
            &text(body, "category"),
            int(body, "max_turns", 4).clamp(1, 12) as usize,
            &r,
        )?,
        "judge" => agent::job_judge(
            &home,
            b,
            &make,
            body.get("all").and_then(Value::as_bool).unwrap_or(false),
            max,
            &r,
        )?,
        "improve" => agent::job_improve(&home, b, &make, max, &r)?,
        "run" => {
            let portion = match text(body, "portion").as_str() {
                "" => "heldout".to_string(),
                p @ ("dev" | "heldout" | "all") => p.to_string(),
                other => {
                    return Err(StepError::permanent(format!(
                        "portion: dev, heldout or all, not `{other}`"
                    )));
                }
            };
            agent::job_run(
                &home,
                b,
                &make,
                body.get("model").unwrap_or(&Value::Null),
                &portion,
                max,
                &text(body, "label"),
                &r,
            )?
        }
        other => {
            return Err(StepError::permanent(format!("no job `{other}`")));
        }
    };
    v["tokens"] = json!(tokens);
    Ok(v)
}

fn coverage_job(api: &Arc<Api>, home: &Path, b: &Bench, body: &Value) -> Result<Value, StepError> {
    let items = super::items(home, &b.slug).map_err(|e| StepError::permanent(e.message))?;
    let (who, texts) = agent::customer_messages(&items);
    if texts.is_empty() {
        return Err(StepError::permanent(
            "there are no customer messages yet: import or simulate conversations first",
        ));
    }
    let cfg = api
        .cfg()
        .map_err(|e| StepError::transient(e.message.clone()))?;
    let emb = fusion_reads::rag::Embedder::new(&cfg, home)
        .map_err(|e| StepError::permanent(e.message).with_kind("no model"))?;
    let paid = body.get("paid").and_then(Value::as_bool).unwrap_or(false);
    if !paid && !fusion_reads::rag_texts::free(&emb.id) {
        return Err(StepError::permanent(format!(
            "the embeddings come from an AI provider ({}), which may charge: ask again with paid on",
            emb.id
        ))
        .with_kind("paid"));
    }
    let mut vectors = Vec::with_capacity(texts.len());
    for chunk in texts.chunks(64) {
        vectors.extend(
            emb.embed(chunk)
                .map_err(|e| StepError::transient(e.message))?,
        );
    }
    let far = body.get("far").and_then(Value::as_f64).unwrap_or(0.8);
    let mut c = super::coverage(&who, &vectors, far);
    c["model"] = json!(emb.id);
    c["made"] = json!(now());
    super::write_json(&super::dir(home, &b.slug).join("coverage.json"), &c)
        .map_err(|e| StepError::transient(e.message))?;
    let mut out = c.clone();
    if let Some(o) = out.as_object_mut() {
        o.remove("points");
    }
    Ok(json!({"job": "coverage", "coverage": out}))
}

fn answer(api: &Arc<Api>, route: &str, req: &Request) -> Result<Reply, PyError> {
    let home = fusion_reads::api::home(api);
    let slug = req.param("slug").to_string();
    match route {
        "GET /api/bench" => {
            let list: Vec<Value> = super::list(&home)
                .iter()
                .map(|b| {
                    let items = super::items(&home, &b.slug).unwrap_or_default();
                    json!({"slug": b.slug, "title": b.title, "created": b.created, "summary": summary(&items)})
                })
                .collect();
            Ok(ok(json!({"benchmarks": list, "jobs": JOB_KINDS})))
        }
        "POST /api/bench" => {
            let body = body_of(req)?;
            let agent = match body.get("agent") {
                Some(a) => serde_json::from_value(a.clone())
                    .map_err(|e| value_error(format!("agent: {e}")))?,
                None => Agent::default(),
            };
            let mut b = super::create(&home, &text(&body, "title"), agent)?;
            let mut rest = body.clone();
            if let Some(o) = rest.as_object_mut() {
                o.remove("title");
            }
            if rest.as_object().is_some_and(|o| !o.is_empty()) {
                edit(&mut b, &rest)?;
                super::save(&home, &b)?;
            }
            Ok(ok(detail(&home, &b, None)?))
        }
        "GET /api/bench/{slug}" => {
            let b = super::load(&home, &slug)?;
            Ok(ok(detail(&home, &b, Some(req))?))
        }
        "POST /api/bench/{slug}" => {
            let body = body_of(req)?;
            let b = {
                let _l = super::files_lock();
                let mut b = super::load(&home, &slug)?;
                edit(&mut b, &body)?;
                super::save(&home, &b)?;
                b
            };
            Ok(ok(detail(&home, &b, None)?))
        }
        "POST /api/bench/{slug}/import" => {
            let b = super::load(&home, &slug)?;
            Ok(ok(import(api, &home, &b, &body_of(req)?)?))
        }
        "POST /api/bench/{slug}/review" => {
            let b = super::load(&home, &slug)?;
            let body = body_of(req)?;
            let id = text(&body, "item");
            let labels: BTreeMap<String, String> =
                serde_json::from_value(body.get("labels").cloned().unwrap_or(json!({})))
                    .map_err(|e| value_error(format!("labels: an object of answers ({e})")))?;
            let r = Review {
                annotator: text(&body, "annotator"),
                target: 0,
                labels,
                feedback: text(&body, "feedback"),
                at: 0.0,
            };
            let target_given = body.get("target").and_then(Value::as_u64);
            let (state, item) = super::update_item(&home, &slug, &id, |it| {
                let mut r = r;
                r.target = target_given.map_or(it.newest(), |t| t as usize);
                let s = super::review(&b, it, r)?;
                Ok((s, it.clone()))
            })?;
            Ok(ok(
                json!({"state": state.word(), "item": item_json(&b, &item)}),
            ))
        }
        "POST /api/bench/{slug}/jobs" => {
            let b = super::load(&home, &slug)?;
            let body = body_of(req)?;
            if body.get("stop").and_then(Value::as_bool).unwrap_or(false) {
                let key = format!("{slug}:{}", text(&body, "job"));
                if let Some(x) = jobs().get_mut(&key)
                    && x["state"] == "running"
                {
                    x["state"] = json!("stopping");
                }
                return Ok(ok(json!({"key": key, "state": "stopping"})));
            }
            Ok(ok(start_job(api, b, &body)?))
        }
        "POST /api/bench/{slug}/split" => {
            let body = body_of(req)?;
            let _l = super::files_lock();
            let b = super::load(&home, &slug)?;
            let mut items = super::items(&home, &slug)?;
            let cal = body
                .get("calibration_share")
                .and_then(Value::as_f64)
                .unwrap_or(0.5)
                .clamp(0.0, 1.0);
            let held = body
                .get("heldout_share")
                .and_then(Value::as_f64)
                .unwrap_or(0.3)
                .clamp(0.0, 1.0);
            let counts = super::split(&mut items, cal, held, &b.seed);
            super::save_items(&home, &slug, &items)?;
            let files = super::export(&home, &b, &items)?;
            Ok(ok(json!({"counts": counts, "files": files})))
        }
        "GET /api/bench/{slug}/items/{id}" => {
            let b = super::load(&home, &slug)?;
            let id = req.param("id");
            let it = super::items(&home, &slug)?
                .into_iter()
                .find(|i| i.id == id)
                .ok_or_else(|| not_found(format!("benchmark '{slug}' has no item {id}")))?;
            Ok(ok(item_json(&b, &it)))
        }
        "POST /api/bench/{slug}/items/{id}" => {
            // an expert's own edit of the newest reply (it becomes a candidate to review), or the item dropped
            let b = super::load(&home, &slug)?;
            let body = body_of(req)?;
            let id = req.param("id").to_string();
            if body.get("drop").and_then(Value::as_bool).unwrap_or(false) {
                let _l = super::files_lock();
                let mut all = super::items(&home, &slug)?;
                let before = all.len();
                all.retain(|i| i.id != id);
                if all.len() == before {
                    return Err(not_found(format!("benchmark '{slug}' has no item {id}")));
                }
                super::save_items(&home, &slug, &all)?;
                return Ok(ok(json!({"dropped": id})));
            }
            let answer_text = text(&body, "answer");
            if answer_text.is_empty() {
                return Err(value_error(
                    "answer: the reply as it should be (or drop: true)",
                ));
            }
            let by = text(&body, "annotator");
            let it = super::update_item(&home, &slug, &id, |it| {
                let mut turns: Vec<Turn> = it
                    .reply_of(it.newest())
                    .into_iter()
                    .filter(|t| t.role != "assistant")
                    .collect();
                turns.push(Turn::new("assistant", answer_text.clone()));
                it.candidates.push(super::Candidate {
                    turns,
                    feedback: String::new(),
                    model: if by.is_empty() {
                        "expert".into()
                    } else {
                        format!("expert:{by}")
                    },
                    at: now(),
                });
                it.reference = None;
                Ok(it.clone())
            })?;
            Ok(ok(item_json(&b, &it)))
        }
        "GET /api/bench/{slug}/runs/{key}" => {
            let key = req.param("key");
            if key.is_empty() || !key.chars().all(|c| c.is_ascii_hexdigit()) {
                return Err(not_found(format!("there's no run {key}")));
            }
            fusion_crypt::door::read(
                super::dir(&home, &slug)
                    .join("runs")
                    .join(format!("{key}.json")),
            )
            .ok()
            .and_then(|x| serde_json::from_slice::<Value>(&x).ok())
            .map(ok)
            .ok_or_else(|| not_found(format!("there's no run {key}")))
        }
        _ => Err(not_found(format!("no route {route}"))),
    }
}

/// One item with everything: its turns, replies, reviews, the judge's labels and its state.
pub fn item_json(b: &Bench, it: &Item) -> Value {
    let mut v = serde_json::to_value(it).unwrap_or(Value::Null);
    v["state"] = json!(it.state().word());
    v["newest"] = json!(it.newest());
    v["prefix"] = json!(super::prefix(&it.turns).len());
    v["experts"] = json!(it.expert_labels(0));
    v["good"] = json!(super::is_good(&it.expert_labels(0), &b.criteria));
    v
}
