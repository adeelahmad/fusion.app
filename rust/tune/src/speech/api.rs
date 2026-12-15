//! `/api/tune/speech…` (ADR-038), answered through [`crate::api::route`] like the rest of `/api/tune`.
//!
//! - `GET /api/tune/speech`: the model transcription uses (the base), the corrected lines so far, whether this
//!   build can train in its own VM, the runs and the models, the one in use.
//! - `POST /api/tune/speech/train` (`{name, epochs, lr, batch, rank, alpha, targets, keep, max_steps, where,
//!   memory_gb}`, all optional): the dataset and the job's folder made, then trained in Fusion's VM (`where:
//!   sandbox`, the default), on a compute plugin's GPU (`where: plugin:<id>`, ADR-041: RunPod, AWS SageMaker; the
//!   ones installed are listed as `places`), or left as a folder for a computer with a GPU (`where: bundle`).
//!   Nothing switches. A plugin's run starts only when the most it may cost fits the AI budgets; with `quote:
//!   true` nothing is made and the answer is the plugin's price (`{quote: {usd_per_hour, max_hours, max_usd,
//!   estimated, what}}`); `confirmed: true` is the yes given in the price box (the cost layer's grant, ADR-112). A
//!   run's `cost` says what it costs an hour and has cost so far.
//! - `GET /api/tune/speech/picked`: the passages picked for the dataset (newest first, with their recordings'
//!   names). `POST /api/tune/speech/picked` (`{passages: [{media_id, idx, text?, t0?, t1?}], fix_transcript}`):
//!   lines picked (from Search); the words default to the line's own, and with `fix_transcript` the transcript gets
//!   the words given. `PATCH /api/tune/speech/picked/{id}` (`{text?, t0?, t1?, fix_transcript?}`): the cleaning
//!   step. `DELETE /api/tune/speech/picked/{id}`: left out again (the answer holds it, to put back).
//! - `GET /api/tune/speech/runs/{name}`: a run and its trainer's latest progress; `POST …/stop`; `POST …/import`:
//!   the adapter in `out/adapter` merged and measured (after training elsewhere).
//! - `POST /api/tune/speech/models/{name}/use` (`none`: back to the model it replaced), `DELETE
//!   /api/tune/speech/models/{name}`, `POST /api/tune/speech/models/{name}/publish` (`{repo, private, with_model}`:
//!   private, the adapter only, unless the owner says otherwise).

use std::path::PathBuf;
use std::sync::Arc;

use fusion_config::Result;
use fusion_reads::api::{Api, Reply, Request};
use serde_json::{Map, Value, json};

use super::data::{self, Kind};
use super::{ggml, job, models, picked};
use crate::store::{lookup_error, value_error};

pub const ROUTES: [&str; 12] = [
    "GET /api/tune/speech",
    "GET /api/tune/speech/picked",
    "POST /api/tune/speech/picked",
    "PATCH /api/tune/speech/picked/{id}",
    "DELETE /api/tune/speech/picked/{id}",
    "POST /api/tune/speech/train",
    "GET /api/tune/speech/runs/{name}",
    "POST /api/tune/speech/runs/{name}/stop",
    "POST /api/tune/speech/runs/{name}/import",
    "POST /api/tune/speech/models/{name}/use",
    "DELETE /api/tune/speech/models/{name}",
    "POST /api/tune/speech/models/{name}/publish",
];

fn ok(v: Value) -> Reply {
    Reply::ok(fusion_resources::model::py_of_json(&v))
}

fn body(req: &Request) -> Result<Map<String, Value>> {
    if req.body.iter().all(u8::is_ascii_whitespace) {
        return Ok(Map::new());
    }
    match serde_json::from_slice(&req.body) {
        Ok(Value::Object(m)) => Ok(m),
        Ok(_) => Err(value_error("the body is a JSON object")),
        Err(e) => Err(value_error(format!("the body isn't JSON: {e}"))),
    }
}

fn home(api: &Api) -> PathBuf {
    fusion_reads::api::home(api)
}

fn run_json(h: &std::path::Path, name: &str, s: &job::State) -> Value {
    json!({
        "name": name,
        "state": s.state,
        "message": s.message,
        "base": s.base,
        "counts": s.counts,
        "options": s.options,
        "updated": s.updated,
        "progress": job::progress(h, name),
        "folder": job::run_dir(h, name).to_string_lossy(),
        "cost": super::remote::cost(h, name),
    })
}

/// A transcript line changed from here, in the activity log as the recording page's own edits are.
fn log_edit(api: &Api, st: &Arc<fusion_catalogue::Store>, id: &str) {
    let Some((m, i)) = id
        .split_once('-')
        .and_then(|(m, i)| Some((m.parse::<i64>().ok()?, i.parse::<i64>().ok()?)))
    else {
        return;
    };
    api.log(
        st,
        fusion_reads::activity::Entry::new("edit")
            .media(m)
            .detail(pycompat::Py::Dict(pycompat::Dict(vec![
                (
                    pycompat::Py::Str("line".into()),
                    pycompat::Py::Int(i.into()),
                ),
                (
                    pycompat::Py::Str("fields".into()),
                    pycompat::Py::List(vec![pycompat::Py::Str("text".into())]),
                ),
                (
                    pycompat::Py::Str("from".into()),
                    pycompat::Py::Str("speech dataset".into()),
                ),
            ]))),
    );
}

pub fn answer(api: &Arc<Api>, route: &str, req: &Request) -> Result<Reply> {
    let h = home(api);
    match route {
        "GET /api/tune/speech" => {
            let cfg = api.cfg()?;
            super::remote::resume(&h, &cfg);
            let (base, problem) = match super::base_model(&cfg, &h).and_then(|p| ggml::open(&p)) {
                Ok(m) => (
                    json!({"file": m.path.to_string_lossy(), "hparams": m.hparams, "processor_repo": m.hparams.processor_repo()}),
                    String::new(),
                ),
                Err(e) => (Value::Null, e.message),
            };
            let st = api.store()?;
            let lines = data::all_lines(&st, &h, 0.0)?;
            let corrected = lines.iter().filter(|l| l.kind == Kind::Corrected).count();
            let picked_n = lines.iter().filter(|l| l.kind == Kind::Picked).count();
            let recordings: std::collections::HashSet<i64> =
                lines.iter().map(|l| l.media_id).collect();
            let runs: Vec<Value> = job::list(&h)
                .iter()
                .map(|(n, s)| run_json(&h, n, s))
                .collect();
            Ok(ok(json!({
                "base": base,
                "problem": problem,
                "corrected": corrected,
                "picked": picked_n,
                "recordings": recordings.len(),
                "least": {"train": data::MIN_TRAIN, "test": data::MIN_TEST},
                "can_run": job::can_run(),
                "places": super::remote::places(),
                "runs": runs,
                "models": models::list(&h),
                "in_use": models::in_use(&cfg, &h),
            })))
        }
        "POST /api/tune/speech/train" => {
            let mut b = body(req)?;
            // check: true tries the plugin's settings (keys, storage, GPU, price), spending (almost) nothing
            if b.remove("check").and_then(|q| q.as_bool()) == Some(true) {
                let place = b.get("where").and_then(Value::as_str).unwrap_or("");
                if !place.starts_with("plugin:") {
                    return Err(value_error(
                        "check: true tries a compute plugin's settings: give where: plugin:<id>",
                    ));
                }
                let (plugin, node) = super::remote::place(place)?;
                let work = super::dir(&h).join("check");
                let _ = std::fs::create_dir_all(&work);
                let c = super::remote::check(&plugin, &node, &work)
                    .map_err(|e| value_error(format!("{plugin}'s check: {e}")))?;
                return Ok(ok(json!({"check": c})));
            }
            if b.remove("quote").and_then(|q| q.as_bool()) == Some(true) {
                let place = b.get("where").and_then(Value::as_str).unwrap_or("");
                if !place.starts_with("plugin:") {
                    return Err(value_error(
                        "quote: true asks a compute plugin its price: give where: plugin:<id>",
                    ));
                }
                let (plugin, node) = super::remote::place(place)?;
                let work = super::dir(&h).join("quote");
                let _ = std::fs::create_dir_all(&work);
                let mut q = super::remote::quote(&plugin, &node, &work)
                    .map_err(|e| value_error(format!("{plugin}'s price: {e}")))?;
                let max = q["usd_per_hour"]
                    .as_f64()
                    .zip(q["max_hours"].as_f64())
                    .map(|(r, h)| r * h);
                q["max_usd"] = json!(max);
                return Ok(ok(json!({"quote": q})));
            }
            // pressed Start in the price box (or the API said so): the cost layer's grant for this training (ADR-112)
            if b.remove("confirmed").and_then(|c| c.as_bool()) == Some(true)
                && b.get("where")
                    .and_then(Value::as_str)
                    .is_some_and(|w| w.starts_with("plugin:"))
            {
                fusion_spend::cost::confirm(
                    fusion_spend::Kind::Training,
                    "training:*",
                    "price box",
                );
            }
            let mut opts: job::Options = serde_json::from_value(Value::Object(b))
                .map_err(|e| value_error(format!("the options: {e}")))?;
            opts.check()?;
            if opts.place == "sandbox"
                && let Err(e) =
                    fusion_sandbox::exec_for(&fusion_sandbox::Place::parse(&opts.run_on))
            {
                return Err(value_error(format!(
                    "the speech model can't train in a VM ({e}): ask for where: bundle, and train the folder on a \
                     computer with a GPU"
                )));
            }
            let remote = if opts.place.starts_with("plugin:") {
                Some(super::remote::place(&opts.place)?)
            } else {
                None
            };
            let cfg = api.cfg()?;
            let st = api.store()?;
            let made = job::prepare(&st, &cfg, &h, &opts)?;
            let s = if let Some((plugin, node)) = remote {
                super::remote::start(&h, &made.name, cfg, &plugin, &node)?
            } else if opts.place == "sandbox" {
                job::start(&h, &made.name, cfg, opts.memory_gb, &opts.run_on)?
            } else {
                job::state(&h, &made.name).unwrap_or_default()
            };
            api.publish(&fusion_resources::model::py_of_json(
                &json!({"type": "tune", "what": "speech", "run": made.name, "state": s.state}),
            ));
            Ok(ok(json!({
                "run": run_json(&h, &made.name, &s),
                "data": made.export,
                "base": made.base.to_string_lossy(),
            })))
        }
        "GET /api/tune/speech/picked" => {
            let st = api.store()?;
            Ok(ok(json!({"passages": picked::listed(&st, &h)?})))
        }
        "POST /api/tune/speech/picked" => {
            let b = body(req)?;
            let picks: Vec<picked::Pick> =
                serde_json::from_value(b.get("passages").cloned().unwrap_or(Value::Null)).map_err(
                    |e| value_error(format!("passages: a list of {{media_id, idx, text?}}: {e}")),
                )?;
            if picks.is_empty() {
                return Err(value_error("no passages given"));
            }
            let fix = b
                .get("fix_transcript")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let st = api.store()?;
            let done = picked::add(&st, &h, &picks, fix)?;
            for id in &done.fixed {
                log_edit(api, &st, id);
            }
            api.publish(&fusion_resources::model::py_of_json(
                &json!({"type": "tune", "what": "speech-picked", "count": done.added.len() + done.updated.len()}),
            ));
            let want: std::collections::HashSet<&String> =
                done.added.iter().chain(&done.updated).collect();
            let passages: Vec<Value> = picked::listed(&st, &h)?
                .into_iter()
                .filter(|p| {
                    p["id"]
                        .as_str()
                        .is_some_and(|i| want.contains(&i.to_string()))
                })
                .collect();
            Ok(ok(json!({
                "added": done.added,
                "updated": done.updated,
                "fixed": done.fixed,
                "skipped": done.skipped,
                "passages": passages,
            })))
        }
        "PATCH /api/tune/speech/picked/{id}" => {
            let id = req.param("id");
            let c: picked::Change = serde_json::from_value(Value::Object(body(req)?))
                .map_err(|e| value_error(format!("the change: {e}")))?;
            let st = api.store()?;
            let (p, fixed) = picked::change(&st, &h, id, &c)?;
            if fixed {
                log_edit(api, &st, id);
            }
            api.publish(&fusion_resources::model::py_of_json(
                &json!({"type": "tune", "what": "speech-picked", "count": 1}),
            ));
            Ok(ok(json!({"passage": p, "fixed": fixed})))
        }
        "DELETE /api/tune/speech/picked/{id}" => {
            let gone = picked::remove(&h, req.param("id"))?;
            api.publish(&fusion_resources::model::py_of_json(
                &json!({"type": "tune", "what": "speech-picked", "count": 0}),
            ));
            Ok(ok(json!({"removed": gone})))
        }
        "GET /api/tune/speech/runs/{name}" => {
            let name = req.param("name");
            let s = job::state(&h, name)
                .ok_or_else(|| lookup_error(format!("there's no run {name}")))?;
            Ok(ok(json!({"run": run_json(&h, name, &s)})))
        }
        "POST /api/tune/speech/runs/{name}/stop" => {
            let name = req.param("name");
            let s = job::stop(&h, name)?;
            Ok(ok(json!({"run": run_json(&h, name, &s)})))
        }
        "POST /api/tune/speech/runs/{name}/import" => {
            let name = req.param("name");
            job::state(&h, name).ok_or_else(|| lookup_error(format!("there's no run {name}")))?;
            let cfg = api.cfg()?;
            let report = models::import(&h, name, &cfg)?;
            api.publish(&fusion_resources::model::py_of_json(
                &json!({"type": "tune", "what": "speech", "model": name, "state": "imported"}),
            ));
            Ok(ok(json!({"model": report})))
        }
        "POST /api/tune/speech/models/{name}/use" => {
            let name = req.param("name");
            let which = (name != "none").then_some(name);
            let done = models::switch(api, &h, which)?;
            api.publish(&fusion_resources::model::py_of_json(
                &json!({"type": "tune", "what": "speech-switched", "model": which}),
            ));
            Ok(ok(json!({"switched": done})))
        }
        "DELETE /api/tune/speech/models/{name}" => {
            let name = req.param("name");
            models::delete(api, &h, name)?;
            Ok(ok(json!({"deleted": name})))
        }
        "POST /api/tune/speech/models/{name}/publish" => {
            let name = req.param("name");
            models::report(&h, name)
                .ok_or_else(|| lookup_error(format!("there's no speech model {name}")))?;
            let b = body(req)?;
            let repo = match b.get("repo").and_then(Value::as_str).map(str::trim) {
                Some(r) if !r.is_empty() => r.to_string(),
                _ => {
                    let s = crate::hub::setup(&h);
                    let user = if s.user.is_empty() {
                        crate::hub::Hub::new(&s)?.whoami()?
                    } else {
                        s.user
                    };
                    format!("{user}/fusion-{name}")
                }
            };
            let private = b.get("private").and_then(Value::as_bool).unwrap_or(true);
            let with_model = b
                .get("with_model")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let (url, commit) = models::publish(&h, name, &repo, private, with_model)?;
            Ok(ok(
                json!({"repo": repo, "url": url, "commit": commit, "private": private, "with_model": with_model}),
            ))
        }
        _ => Err(lookup_error(route)),
    }
}
