//! Going on while this computer, or another, is away (ADR-156): what the nodes' side (fusion-nodes `handed`, `kept`
//! and `turn`) needs of the rest of Fusion.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use fusion_reads::api::Api;
use fusion_stores::{backup, backup_api};
use serde_json::json;

use crate::place;

fn api() -> Arc<Api> {
    let p = place::get();
    Arc::new(Api::new(p.env.clone(), p.config.clone(), p.db.clone()))
}

/// Nodes keep an answer until a backup made after it was saved has finished.
pub fn start() {
    let last: Mutex<Option<(Instant, Option<f64>)>> = Mutex::new(None);
    fusion_nodes::handed::set_backups(Arc::new(move || {
        let mut last = last.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((at, v)) = *last
            && at.elapsed() < Duration::from_secs(60)
        {
            return v;
        }
        let v = backup_api::here(&api())
            .ok()
            .filter(backup::on)
            .map(|h| backup::last_good(&h).unwrap_or(0.0));
        *last = Some((Instant::now(), v));
        v
    }));
}

/// A home that a whole backup was just restored into takes the place of the computer it came from, once.
pub fn restored() {
    let home = fusion_reads::api::home(&api());
    let said = home.join("restored-from.json");
    if !said.is_file() {
        return;
    }
    let done = fusion_nodes::turn::take_over(&home)
        .and_then(|_| std::fs::rename(&said, home.join("restored-from.done.json")));
    match done {
        Ok(()) => eprintln!("fusion: this computer took over from the one its backup came from"),
        // (asked again at the next start)
        Err(e) => {
            eprintln!("fusion: couldn't take over from the computer the backup came from: {e}")
        }
    }
}

/// POST /api/nodes/take-over: this computer is in charge again; nodes refuse the other one from now on.
pub async fn take_over() -> Response {
    let home = fusion_reads::api::home(&api());
    match fusion_nodes::turn::take_over(&home) {
        Ok(_) => Json(json!({"replaced": false})).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": format!("Couldn't take over: {e}")})),
        )
            .into_response(),
    }
}
