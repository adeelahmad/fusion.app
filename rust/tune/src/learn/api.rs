//! `/api/learning…` (ADR-103), behind the API's guard as every route is: the Learning page, and agents.
//!
//! - `GET /api/learning`: every loop (faces, voices, pictures, meaning, rerank, speech, cheap): its settings, the model in use and its score, the
//!   corrections so far and new since the last training, the last run, a run waiting for the owner, whether it can
//!   roll back, what comes next, a training going on away from here.
//! - `GET /api/learning/{kind}`: one loop, and its runs (`limit`, 50 by default).
//! - `PUT /api/learning/{kind}` (`{auto, every, switch, min_gain, runs_a_day, days, where}`, any of them): its
//!   settings.
//! - `POST /api/learning/{kind}/run` (`{again, steps}`): one turn now: corrections frozen in a dataset version, an
//!   adapter trained, judged against the model in use on held-out answers, then used (`switch: auto`), waiting for
//!   the owner, or kept out. Always 200 with the run: its `state` and `note` say how it ended.
//! - `POST /api/learning/runs/{id}/switch`: the run's adapter used (a waiting run, or one kept out).
//! - `POST /api/learning/runs/{id}/keep`: a waiting run's adapter not used.
//! - `POST /api/learning/{kind}/rollback`: what was in use before the newest switch, put back.
//! - `GET /api/learning/night` ([`super::night`], ADR-184): the night's learning: its settings, what comes next, the
//!   nights so far and what each came to, and the AI connected, with what its terms say about learning from it.
//! - `PUT /api/learning/night` (`{on, from, to, away, switch, writer, agree, budget}`, any of them): its settings.
//! - `POST /api/learning/night/run`: a pass now, as a job (`{job}`).
//! - `POST /api/learning/demo` (`{kind}`): invented prints and answers for a home with none (the demo home only:
//!   refused when the kind already has prints).

use std::sync::Arc;

use fusion_config::Result;
use fusion_reads::api::{Api, Reply, Request};
use fusion_reads::jobs;
use serde_json::{Value, json};

use super::{TurnOptions, Why, kind_of};
use crate::api::{body, number, ok};
use crate::store::value_error;

pub const ROUTES: [&str; 11] = [
    "GET /api/learning",
    "GET /api/learning/night",
    "PUT /api/learning/night",
    "POST /api/learning/night/run",
    "GET /api/learning/{kind}",
    "PUT /api/learning/{kind}",
    "POST /api/learning/{kind}/run",
    "POST /api/learning/runs/{id}/switch",
    "POST /api/learning/runs/{id}/keep",
    "POST /api/learning/{kind}/rollback",
    "POST /api/learning/demo",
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
        .map_err(|_| value_error("the run's id is a number"))
}

pub fn answer(api: &Arc<Api>, route: &str, req: &Request) -> Result<Reply> {
    let st = api.store()?;
    let home = fusion_reads::api::home(api);
    match route {
        "GET /api/learning" => Ok(ok(super::overview(&st, &home)?)),
        "GET /api/learning/night" => Ok(ok(super::night::view(&st, &home)?)),
        "PUT /api/learning/night" => {
            super::night::set(&home, &body(req)?)?;
            Ok(ok(super::night::view(&st, &home)?))
        }
        "POST /api/learning/night/run" => {
            if super::night::now_doing().is_some() {
                return Err(value_error("Fusion is learning already"));
            }
            let a = api.clone();
            let work: jobs::Work = Arc::new(move |job: &Arc<jobs::Job>| {
                let j = job.clone();
                let k = super::night::now_please(
                    &*a.store()?,
                    &fusion_reads::api::home(&a),
                    Arc::new(move || j.is_cancelled()),
                    Some(&a),
                )?;
                Ok(fusion_resources::model::py_of_json(&k.to_json()))
            });
            let job = jobs::new_job(api, "learning", "Learning from what's new", work);
            Ok(ok(json!({"job": job.id})))
        }
        "GET /api/learning/{kind}" => {
            let kind = kind_of(Some(req.param("kind")))?;
            let limit = query(req, "limit")
                .and_then(|l| l.parse::<i64>().ok())
                .unwrap_or(50);
            let mut v = super::status(&st, &home, kind)?;
            let runs: Vec<Value> = super::runs(&st, kind, limit)?
                .iter()
                .map(super::Run::to_json)
                .collect();
            if let Some(o) = v.as_object_mut() {
                o.insert("runs".into(), json!(runs));
            }
            Ok(ok(v))
        }
        "PUT /api/learning/{kind}" => {
            let kind = kind_of(Some(req.param("kind")))?;
            let b = body(req)?;
            let s = super::set_settings(&st, kind, &b)?;
            Ok(ok(json!({"kind": kind.name(), "settings": s})))
        }
        "POST /api/learning/{kind}/run" => {
            let kind = kind_of(Some(req.param("kind")))?;
            let b = body(req)?;
            let mut opts = TurnOptions {
                again: b.get("again").and_then(Value::as_bool).unwrap_or(false),
                ..TurnOptions::default()
            };
            if b.contains_key("steps") {
                opts.train.steps = number(&b, "steps", opts.train.steps as i64, 1, 5000)? as usize;
            }
            let r = super::turn(&st, &home, kind, Why::Manual, &opts, Some(api))?;
            Ok(ok(r.to_json()))
        }
        "POST /api/learning/runs/{id}/switch" => {
            let r = super::decide(&st, &home, id_of(req)?, true, Some(api))?;
            Ok(ok(r.to_json()))
        }
        "POST /api/learning/runs/{id}/keep" => {
            let r = super::decide(&st, &home, id_of(req)?, false, Some(api))?;
            Ok(ok(r.to_json()))
        }
        "POST /api/learning/{kind}/rollback" => {
            let kind = kind_of(Some(req.param("kind")))?;
            let r = super::rollback(&st, &home, kind, Some(api))?;
            Ok(ok(r.to_json()))
        }
        "POST /api/learning/demo" => {
            let b = body(req)?;
            let kind = match kind_of(b.get("kind").and_then(Value::as_str).or(Some("face")))? {
                super::Loop::Same(k) => k,
                other => {
                    return Err(value_error(format!(
                        "kind: face, voice or picture (the {} loop has no invented data)",
                        other.name()
                    )));
                }
            };
            Ok(ok(super::demo::seed_kind(&st, kind)?))
        }
        _ => Err(value_error(format!("{route}: not a learning route"))),
    }
}
