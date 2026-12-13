//! `/api/topic-data…` (ADR-092), behind the API's guard as every route is: the Topics page, a topic's page and
//! Generate, for the page and for agents.
//!
//! - `GET /api/topic-data`: the models to pick from, the defaults (samples, passages, the prompt), the jobs.
//! - `GET /api/topic-data/topics` (`q` words in it, `limit`): every topic of the open namespace, weighed, with how
//!   many runs made datasets about it (the word cloud and the grid).
//! - `GET /api/topic-data/topic?ref=`: a topic's page: the topic and every run about it with its datasets.
//! - `GET /api/topic-data/runs` (`limit`): the runs, newest first.
//! - `POST /api/topic-data/runs` (`{topics, passages}`): a run started: the topics' passages, masked, in a dataset of
//!   their own to look over (and change in OpenRefine or Label Studio).
//! - `GET /api/topic-data/runs/{id}`: a run, with the passages it's grounded in now, by topic.
//! - `POST /api/topic-data/runs/{id}/sources` (`{passages}`): the passages found again; new ones added, old ones not
//!   found now dropped (`{added, dropped, run}`).
//! - `POST /api/topic-data/runs/{id}/generate` (`{models, samples, grounded, prompt, wait}`): the models write samples
//!   about each topic; a job unless `wait`.

use std::sync::Arc;

use fusion_config::{PyError, Result};
use fusion_datasets::mask::Masker;
use fusion_datasets::{keys, source};
use fusion_reads::api::{Api, Reply, Request};
use serde_json::{Map, Value, json};

use super::{Ask, PASSAGES, PROMPT, SAMPLES};
use crate::api::{body, number, ok};
use crate::prefer::models;
use crate::store::{lookup_error, value_error};

pub const ROUTES: [&str; 8] = [
    "GET /api/topic-data",
    "GET /api/topic-data/topics",
    "GET /api/topic-data/topic",
    "GET /api/topic-data/runs",
    "POST /api/topic-data/runs",
    "GET /api/topic-data/runs/{id}",
    "POST /api/topic-data/runs/{id}/generate",
    "POST /api/topic-data/runs/{id}/sources",
];

fn query<'a>(req: &'a Request, k: &str) -> Option<&'a str> {
    req.query
        .iter()
        .find(|(n, _)| n == k)
        .map(|(_, v)| v.as_str())
}

fn id_of(req: &Request) -> Result<i64> {
    req.param("id")
        .parse::<i64>()
        .map_err(|_| value_error("a run is its number"))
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
        Some(_) => Err(value_error(format!("{k}: a list"))),
    }
}

/// The masker for a dataset's rows: the graph's names, the owner's rules, the dataset's key.
pub fn masker(api: &Api, slug: &str) -> Result<Masker> {
    let st = api.store()?;
    let cfg = api.cfg()?;
    let owner = source::owner_names(&cfg);
    let (names, rules, problems) = source::names(&st, &owner)?;
    for p in problems {
        fusion_reads::logs::warning(&format!("topic-data: {p} (left out)"));
    }
    let key = keys::install_key(&fusion_reads::api::home(api))
        .map_err(|e| PyError::new("RuntimeError", e))?;
    Ok(Masker::new(names, rules, key.dataset(slug)))
}

fn publish(api: &Api, v: &Value) {
    let mut ev = json!({"type": "topic-data"});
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
        "GET /api/topic-data" => {
            let cfg = api.cfg()?;
            Ok(ok(json!({
                "models": models::list(&cfg, &home),
                "jobs": crate::prefer::job_list(),
                "defaults": {"samples": SAMPLES, "passages": PASSAGES, "prompt": PROMPT, "grounded": true},
            })))
        }
        "GET /api/topic-data/topics" => {
            let limit = req.int_query("limit", 300)?.clamp(1, 5000) as usize;
            Ok(ok(json!({
                "topics": super::cloud(&st, query(req, "q").unwrap_or(""), limit)?,
            })))
        }
        "GET /api/topic-data/topic" => {
            let r = query(req, "ref")
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| value_error("ref: a topic's key (e12, t3, g4) or w:<words>"))?;
            Ok(ok(super::topic(&st, r)?))
        }
        "GET /api/topic-data/runs" => {
            let limit = req.int_query("limit", 50)?.clamp(1, 500) as usize;
            Ok(ok(json!({"runs": super::runs(&st, limit)?})))
        }
        "POST /api/topic-data/runs" => {
            let b = body(req)?;
            let topics = texts(&b, "topics")?.unwrap_or_default();
            let k = number(&b, "passages", PASSAGES as i64, 1, 50)? as usize;
            // the run's number isn't known yet: the passages are masked with the sources dataset's key once it is
            let next = next_run(&st)?;
            let m = masker(api, &super::sources_slug(next))?;
            let run = super::begin(&st, &topics, k, &|f, t| m.mask(f, t))?;
            publish(api, &json!({"what": "run", "run": run["id"]}));
            let ev = json!({"type": "dataset", "dataset": run["sources"]["slug"], "what": "made"});
            api.publish(&fusion_resources::model::py_of_json(&ev));
            Ok(ok(json!({"run": run})))
        }
        "POST /api/topic-data/runs/{id}/sources" => {
            let id = id_of(req)?;
            let b = body(req)?;
            let k = number(&b, "passages", PASSAGES as i64, 1, 50)? as usize;
            let m = masker(api, &super::sources_slug(id))?;
            let out = super::find_again(&st, id, k, &|f, t| m.mask(f, t))?;
            publish(api, &json!({"what": "run", "run": id}));
            let ev =
                json!({"type": "dataset", "dataset": super::sources_slug(id), "what": "changed"});
            api.publish(&fusion_resources::model::py_of_json(&ev));
            Ok(ok(out))
        }
        "GET /api/topic-data/runs/{id}" => {
            let id = id_of(req)?;
            let mut run = super::run_json(&st, id)?;
            let ground = super::grounding(&st, id)?;
            run["grounding"] = json!(ground);
            Ok(ok(json!({"run": run, "jobs": crate::prefer::job_list()})))
        }
        "POST /api/topic-data/runs/{id}/generate" => {
            let id = id_of(req)?;
            let b = body(req)?;
            let cfg = api.cfg()?;
            let usable: Vec<String> = models::list(&cfg, &home)
                .iter()
                .filter(|m| m["problem"].as_str().is_none_or(str::is_empty))
                .filter_map(|m| m["id"].as_str().map(str::to_string))
                .collect();
            let chosen =
                texts(&b, "models")?.unwrap_or_else(|| usable.iter().take(1).cloned().collect());
            if chosen.is_empty() {
                return Err(value_error(
                    "no model can be used yet: set one up in Settings › AI (or add one in Settings › Ask › Models)",
                ));
            }
            let ask = Ask {
                models: chosen,
                samples: number(&b, "samples", SAMPLES as i64, 1, 500)? as usize,
                grounded: b.get("grounded").and_then(Value::as_bool).unwrap_or(true),
                prompt: b
                    .get("prompt")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
            };
            // checked now, so a wrong run number answers at once rather than in a job
            super::run_json(&st, id)?;
            let wait = b.get("wait").and_then(Value::as_bool).unwrap_or(false);
            let m = masker(api, &super::data_slug(id))?;
            let (st2, home2) = (st.clone(), home.clone());
            let api_ev = api.clone();
            let work = move |progress: &dyn Fn(usize, usize)| -> Result<Value> {
                let out =
                    super::generate(&st2, &cfg, &home2, id, &ask, &|f, t| m.mask(f, t), progress);
                let ev =
                    json!({"type": "dataset", "dataset": super::data_slug(id), "what": "made"});
                api_ev.publish(&fusion_resources::model::py_of_json(&ev));
                out
            };
            if wait {
                let out = work(&|_, _| {})?;
                publish(api, &json!({"what": "made", "run": id}));
                return Ok(ok(json!({"run": out})));
            }
            let api2 = api.clone();
            let job = crate::prefer::start(
                "samples about topics",
                work,
                Arc::new(move |ev: &Value| {
                    publish(&api2, &json!({"what": "job", "run": id, "job": ev}))
                }),
            );
            Ok(ok(json!({"job": job, "jobs": crate::prefer::job_list()})))
        }
        _ => Err(lookup_error(route)),
    }
}

/// The number the next run will have.
fn next_run(st: &fusion_catalogue::Store) -> Result<i64> {
    crate::schema::ensure(st)?;
    st.with(|db| {
        let r = db.first(
            "SELECT COALESCE((SELECT seq FROM sqlite_sequence WHERE name = 'topic_runs'), 0) + 1",
            &[],
        )?;
        Ok(r.and_then(|r| r.values.into_iter().next())
            .and_then(|v| fusion_catalogue::store::as_i64(&v))
            .unwrap_or(1))
    })
}
