//! `/api/prefer…` (ADR-084), behind the API's guard as every route is: the "Better answer?" page, and agents.
//!
//! - `GET /api/prefer`: how far things are, the models to pick from, the jobs writing prompts and answers.
//! - `GET /api/prefer/topics` (`q` words in it, `limit`): topics from the graph with their prompts so far.
//! - `POST /api/prefer/generate` (`{topic, writers, answerers, n, passages, each, wait}`): prompts written about a
//!   topic by each writer (default: every model that can be used), then answered by each answerer `each` times (2
//!   when there is only one answerer); a job unless `wait`.
//! - `GET /api/prefer/next` (`topic`, `limit`): prompts waiting for a pick, answers shuffled.
//! - `GET /api/prefer/prompts/{id}`: a prompt, every answer and its picks.
//! - `POST /api/prefer/prompts/{id}/pick` (`{chosen, rejected, edited, feedback, rewrite}`): the best (edited or
//!   not) and the worst; SFT and DPO rows at once; feedback sends the worst back to its model (`rewrite: false`
//!   keeps it only as a note).
//! - `POST /api/prefer/prompts/{id}/skip` (`{skipped}`), `POST /api/prefer/picks/{id}/undo`.
//! - `POST /api/prefer/answers/{id}/rewrite` (`{feedback, model}`): an answer written again, told what's wrong.
//! - `GET /api/prefer/leaderboard`: the arena: models ranked by the blind picks (wins, losses, win rate, Elo).
//! - `POST /api/prefer/dpo-files` (`{version, system}`): a frozen `prefer-dpo` version written as TRL and OpenAI
//!   preference JSON Lines.

use std::sync::Arc;

use fusion_config::Result;
use fusion_reads::api::{Api, Reply, Request};
use serde_json::{Map, Value, json};

use super::{DPO, PASSAGES, PROMPTS_EACH, Pick, SFT, models};
use crate::api::{body, number, ok};
use crate::store::{lookup_error, value_error};

pub const ROUTES: [&str; 11] = [
    "GET /api/prefer/leaderboard",
    "GET /api/prefer",
    "GET /api/prefer/topics",
    "POST /api/prefer/generate",
    "GET /api/prefer/next",
    "GET /api/prefer/prompts/{id}",
    "POST /api/prefer/prompts/{id}/pick",
    "POST /api/prefer/prompts/{id}/skip",
    "POST /api/prefer/picks/{id}/undo",
    "POST /api/prefer/answers/{id}/rewrite",
    "POST /api/prefer/dpo-files",
];

fn query<'a>(req: &'a Request, k: &str) -> Option<&'a str> {
    req.query
        .iter()
        .find(|(n, _)| n == k)
        .map(|(_, v)| v.as_str())
}

fn id_of(req: &Request, what: &str) -> Result<i64> {
    req.param("id")
        .parse::<i64>()
        .map_err(|_| value_error(format!("{what} is its number")))
}

fn texts(b: &Map<String, Value>, k: &str) -> Result<Option<Vec<String>>> {
    match b.get(k) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(
            s.split(',')
                .map(|x| x.trim().to_string())
                .filter(|x| !x.is_empty())
                .collect(),
        )),
        Some(Value::Array(a)) => Ok(Some(
            a.iter()
                .filter_map(Value::as_str)
                .map(|x| x.trim().to_string())
                .filter(|x| !x.is_empty())
                .collect(),
        )),
        Some(_) => Err(value_error(format!("{k}: a list of model endpoints"))),
    }
}

fn opt_text(b: &Map<String, Value>, k: &str) -> Option<String> {
    b.get(k)
        .and_then(Value::as_str)
        .map(str::to_string)
        .filter(|s| !s.trim().is_empty())
}

fn opt_int(b: &Map<String, Value>, k: &str) -> Result<Option<i64>> {
    match b.get(k) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v
            .as_i64()
            .map(Some)
            .ok_or_else(|| value_error(format!("{k}: an answer's number"))),
    }
}

fn publish(api: &Api, v: &Value) {
    let mut ev = json!({"type": "prefer"});
    if let (Some(o), Some(extra)) = (ev.as_object_mut(), v.as_object()) {
        for (k, x) in extra {
            o.insert(k.clone(), x.clone());
        }
    }
    api.publish(&fusion_resources::model::py_of_json(&ev));
}

pub fn answer(api: &Arc<Api>, route: &str, req: &Request) -> Result<Reply> {
    let st = api.store()?;
    let home = fusion_reads::api::home(api);
    match route {
        "GET /api/prefer" => {
            let cfg = api.cfg()?;
            Ok(ok(json!({
                "counts": super::counts(&st)?,
                "models": models::list(&cfg, &home),
                "jobs": super::job_list(),
                "running": super::running(),
                "datasets": {"sft": SFT, "dpo": DPO},
                "defaults": {"n": PROMPTS_EACH, "passages": PASSAGES},
            })))
        }
        "GET /api/prefer/leaderboard" => Ok(ok(super::leaderboard(&st)?)),
        "GET /api/prefer/topics" => {
            let limit = req.int_query("limit", 60)?.clamp(1, 1000) as usize;
            Ok(ok(json!({
                "topics": super::topics(&st, query(req, "q").unwrap_or(""), limit)?,
            })))
        }
        "POST /api/prefer/generate" => {
            let b = body(req)?;
            let topic = opt_text(&b, "topic")
                .ok_or_else(|| value_error("topic: a topic's key (e12, t3, g4) or w:<words>"))?;
            let cfg = api.cfg()?;
            let usable: Vec<String> = models::list(&cfg, &home)
                .iter()
                .filter(|m| m["problem"].as_str().is_none_or(str::is_empty))
                .filter_map(|m| m["id"].as_str().map(str::to_string))
                .collect();
            let writers = texts(&b, "writers")?.unwrap_or_else(|| usable.clone());
            let answerers = texts(&b, "answerers")?.unwrap_or_else(|| usable.clone());
            if writers.is_empty() || answerers.is_empty() {
                return Err(value_error(
                    "no model can be used yet: set one up in Settings › AI (or add endpoints in Settings › Ask › Models)",
                ));
            }
            let n = number(&b, "n", PROMPTS_EACH as i64, 1, 20)? as usize;
            let k = number(&b, "passages", PASSAGES as i64, 1, 20)? as usize;
            let each = number(&b, "each", if answerers.len() < 2 { 2 } else { 1 }, 1, 5)? as usize;
            let wait = b.get("wait").and_then(Value::as_bool).unwrap_or(false);
            let (st2, home2) = (st.clone(), home.clone());
            let work = move |progress: &dyn Fn(usize, usize)| -> Result<Value> {
                let written = super::write_prompts(&st2, &cfg, &home2, &topic, &writers, n, k)?;
                let ids: Vec<i64> = written["prompts"]
                    .as_array()
                    .map(|a| a.iter().filter_map(Value::as_i64).collect())
                    .unwrap_or_default();
                let answered =
                    super::write_answers(&st2, &cfg, &home2, &ids, &answerers, each, progress)?;
                Ok(json!({"prompts": written, "answers": answered}))
            };
            if wait {
                let out = work(&|_, _| {})?;
                publish(api, &json!({"what": "generated"}));
                return Ok(ok(json!({"done": out, "counts": super::counts(&st)?})));
            }
            let api2 = api.clone();
            let id = super::start(
                "prompts and answers",
                work,
                Arc::new(move |ev: &Value| publish(&api2, &json!({"what": "job", "job": ev}))),
            );
            Ok(ok(json!({"job": id, "jobs": super::job_list()})))
        }
        "GET /api/prefer/next" => {
            let limit = req.int_query("limit", 10)?.clamp(1, 200) as usize;
            Ok(ok(json!({
                "prompts": super::waiting(&st, query(req, "topic"), limit)?,
                "counts": super::counts(&st)?,
                "running": super::running(),
            })))
        }
        "GET /api/prefer/prompts/{id}" => {
            let id = id_of(req, "a prompt")?;
            Ok(ok(super::prompt(&st, id)?))
        }
        "POST /api/prefer/prompts/{id}/pick" => {
            let id = id_of(req, "a prompt")?;
            let b = body(req)?;
            let chosen = opt_int(&b, "chosen")?
                .ok_or_else(|| value_error("chosen: the best answer's number"))?;
            let p = Pick {
                chosen,
                rejected: opt_int(&b, "rejected")?,
                edited: opt_text(&b, "edited"),
                feedback: opt_text(&b, "feedback"),
                via: b
                    .get("via")
                    .and_then(Value::as_str)
                    .unwrap_or("api")
                    .to_string(),
            };
            let mut out = super::pick(&st, id, &p)?;
            let rewrite = b.get("rewrite").and_then(Value::as_bool).unwrap_or(true);
            if rewrite && let (Some(r), Some(f)) = (out["rewrite"].as_i64(), p.feedback.clone()) {
                let cfg = api.cfg()?;
                let (st2, home2, api2) = (st.clone(), home.clone(), api.clone());
                let job = super::start(
                    "an answer written again",
                    move |_| {
                        let a = super::rewrite(&st2, &cfg, &home2, r, &f, None)?;
                        Ok(json!({"answer": a, "from": r}))
                    },
                    Arc::new(move |ev: &Value| publish(&api2, &json!({"what": "job", "job": ev}))),
                );
                out["job"] = json!(job);
            }
            publish(api, &json!({"what": "pick", "prompt": id}));
            out["counts"] = super::counts(&st)?;
            Ok(ok(out))
        }
        "POST /api/prefer/prompts/{id}/skip" => {
            let id = id_of(req, "a prompt")?;
            let b = body(req)?;
            let skipped = b.get("skipped").and_then(Value::as_bool).unwrap_or(true);
            super::skip(&st, id, skipped)?;
            Ok(ok(
                json!({"prompt": id, "skipped": skipped, "counts": super::counts(&st)?}),
            ))
        }
        "POST /api/prefer/picks/{id}/undo" => {
            let id = id_of(req, "a pick")?;
            let mut out = super::undo(&st, id)?;
            publish(api, &json!({"what": "undo", "pick": id}));
            out["counts"] = super::counts(&st)?;
            Ok(ok(out))
        }
        "POST /api/prefer/answers/{id}/rewrite" => {
            let id = id_of(req, "an answer")?;
            let b = body(req)?;
            let feedback = opt_text(&b, "feedback")
                .ok_or_else(|| value_error("feedback: what's wrong with the answer"))?;
            let cfg = api.cfg()?;
            let a = super::rewrite(
                &st,
                &cfg,
                &home,
                id,
                &feedback,
                opt_text(&b, "model").as_deref(),
            )?;
            publish(api, &json!({"what": "rewritten", "answer": a}));
            Ok(ok(json!({"answer": a, "from": id})))
        }
        "POST /api/prefer/dpo-files" => {
            let b = body(req)?;
            let version = opt_int(&b, "version")?
                .ok_or_else(|| value_error("version: a frozen version's number"))?;
            let system = opt_text(&b, "system").unwrap_or_default();
            Ok(ok(dpo_files(&st, &home, version, &system)?))
        }
        _ => Err(lookup_error(route)),
    }
}

/// A frozen `prefer-dpo` version's rows written as `<split>.trl.jsonl` and `<split>.openai.jsonl` beside its
/// export (`<home>/datasets/prefer-dpo/v<N>/`): where they are and how many rows each has.
pub fn dpo_files(
    st: &fusion_catalogue::Store,
    home: &std::path::Path,
    version: i64,
    system: &str,
) -> Result<Value> {
    use fusion_datasets::{export, store};
    let d = store::find(st, DPO)?
        .ok_or_else(|| lookup_error("there are no preference rows yet: pick some answers first"))?;
    let v = store::version(st, d.id, version)?
        .ok_or_else(|| lookup_error(format!("{DPO} has no version {version}")))?;
    if !v.frozen() {
        return Err(value_error(format!(
            "version {version} isn't frozen yet: freeze it on the Datasets page first"
        )));
    }
    let e = export::export(st, home, &d, &v, "jsonl")?;
    let jsonl = export::exporter("jsonl").ok_or_else(|| value_error("no JSON Lines exporter"))?;
    let mut files = Vec::new();
    for f in &e.files {
        let rows = jsonl.read(&e.dir.join(&f.name)).map_err(value_error)?;
        let (mut trl, mut oai) = (String::new(), String::new());
        let mut n = 0;
        for r in &rows {
            if let Some((a, b)) = super::dpo_lines(r, system) {
                trl.push_str(&a.to_string());
                trl.push('\n');
                oai.push_str(&b.to_string());
                oai.push('\n');
                n += 1;
            }
        }
        for (suffix, body) in [("trl", &trl), ("openai", &oai)] {
            let p = e.dir.join(format!("{}.{suffix}.jsonl", f.split));
            std::fs::write(&p, body)
                .map_err(|x| fusion_config::path::os_error(&x, &p.to_string_lossy()))?;
            files.push(
                json!({"split": f.split, "format": suffix, "path": p.to_string_lossy(), "rows": n}),
            );
        }
    }
    Ok(json!({"dataset": DPO, "version": version, "files": files}))
}
