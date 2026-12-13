//! The jobs' routes (pytts/web/server.py `job_list`, `job`, `job_events`, `job_cancel`, `job_retry`): this
//! side's jobs are answered here. While the original still runs jobs of its own (until the lift, ADR-019),
//! its list is merged into this one and a job of its is handed to it.

use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use fusion_config::{PyError, Result};
use pycompat::Py;

use crate::api::{Api, Reply, Request};
use crate::jobs;

pub const ROUTES: [&str; 5] = [
    "GET /api/jobs",
    "GET /api/jobs/{id}",
    "GET /api/jobs/{id}/events",
    "POST /api/jobs/{id}/cancel",
    "POST /api/jobs/{id}/retry",
];

static ORIGINAL: OnceLock<String> = OnceLock::new();

/// Where the original listens (the front door sets it when the original has started).
/// Whether an original runs beside this side (its jobs, its memory); none once the lift is done.
pub fn original_running() -> bool {
    ORIGINAL.get().is_some()
}

pub fn set_original(base: &str) {
    let _ = ORIGINAL.set(base.trim_end_matches('/').to_string());
}

/// The original's jobs, as its `/api/jobs` lists them (none when it can't be asked).
fn original_jobs(api: &Api) -> Vec<Py> {
    let Some(base) = ORIGINAL.get() else {
        return Vec::new();
    };
    let token =
        std::fs::read_to_string(crate::api::home(api).join("web.token")).unwrap_or_default();
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(5)))
        .build()
        .into();
    let got = agent
        .get(&format!("{base}/api/jobs"))
        .header("Authorization", &format!("Bearer {}", token.trim()))
        .call()
        .ok()
        .and_then(|mut r| r.body_mut().read_to_string().ok());
    match got.and_then(|t| pycompat::json_loads(&t).ok()) {
        Some(Py::List(items)) => items,
        _ => Vec::new(),
    }
}

fn created(v: &Py) -> f64 {
    crate::py::number(crate::py::get_or_none(v, "created")).unwrap_or(0.0)
}

pub fn handle(api: &Arc<Api>, route: &str, req: &Request) -> Option<Result<Reply>> {
    if route == "GET /api/jobs" {
        let mut all = match jobs::listing() {
            Py::List(v) => v,
            _ => Vec::new(),
        };
        all.extend(original_jobs(api));
        all.sort_by(|a, b| created(b).total_cmp(&created(a)));
        all.truncate(50);
        return Some(Ok(Reply::ok(Py::List(all))));
    }
    if !ROUTES.contains(&route) {
        return None;
    }
    let Some(job) = jobs::get(req.param("id")) else {
        if ORIGINAL.get().is_none() {
            return Some(Err(PyError::new("KeyError", "no such job")));
        }
        return Some(Ok(Reply::Original)); // one of the original's, or none (it says so)
    };
    Some(match route {
        "GET /api/jobs/{id}" => Ok(Reply::ok(job.view(true))),
        "GET /api/jobs/{id}/events" => Ok(Reply::Stream {
            headers: vec![
                ("Content-Type".into(), "text/event-stream".into()),
                ("Cache-Control".into(), "no-cache".into()),
                ("X-Accel-Buffering".into(), "no".into()),
            ],
            rx: Arc::new(Mutex::new(Some(jobs::event_stream(job)))),
        }),
        "POST /api/jobs/{id}/cancel" => {
            job.cancel(api);
            Ok(Reply::done())
        }
        _ => jobs::retry(api, &job.id).map(Reply::ok),
    })
}
