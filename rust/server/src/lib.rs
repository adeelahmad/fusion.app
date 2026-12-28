//! The API's own runtime: what pytts/web/server.py runs besides the routes the other crates answer - its
//! own routes (info, settings, signing in, the watched folders), pause_api.py, the rest of system_api.py, the
//! services (the watcher, the node service and its sends, the copier and snapshots), the event stream.
//!
//! The front door answers these routes itself when it runs without the original (ADR-019, the lift;
//! `PYTTS_STANDALONE=1` until that is the default); while the original runs they are handed to it.

#![forbid(unsafe_code)]

pub mod archive;
pub mod capture;
pub mod downloads;
pub mod folders;
pub mod graph;
pub mod memory;
pub mod pause;
pub mod repair;
pub mod runs;
pub mod runtime;
pub mod sensevoice;
pub mod server_api;
pub mod system;
pub mod triage;
pub mod watch;

use std::sync::Arc;

use fusion_config::Result;
use fusion_reads::api::{Api, Reply, Request};

/// The original's routes this crate takes over.
pub const ROUTES: [&str; 73] = [
    "GET /api/exports/{name}",
    "POST /api/export",
    "POST /api/forget",
    "POST /api/reprocess",
    "POST /api/backups/apply",
    "POST /api/backups/install",
    "POST /api/downloads/reveal",
    "POST /api/downloads/save",
    "POST /api/files/{id}/listen",
    "POST /api/files/{id}/repair",
    "POST /api/repair/tools/install",
    "GET /api/nodes",
    "POST /api/nodes",
    "POST /api/nodes/install",
    "POST /api/nodes/trust",
    "PATCH /api/nodes/{id}",
    "DELETE /api/nodes/{id}",
    "POST /api/nodes/{id}/sync",
    "POST /api/nodes/{id}/update",
    "POST /api/nodes/sync",
    "GET /api/pause",
    "POST /api/pause",
    "POST /api/pause/resume",
    "GET /api/workers",
    "POST /api/workers",
    "POST /api/login",
    "POST /api/logout",
    "GET /api/info",
    "GET /api/sonic",
    "POST /api/sonic/{action}",
    "POST /api/files/{id}/retranscribe",
    "POST /api/files/{id}/transcribe-rest",
    "POST /api/files/transcribe-rest",
    "GET /api/files/partial",
    "GET /api/settings",
    "POST /api/settings",
    "POST /api/settings/secret",
    "GET /api/settings/secret-store",
    "PUT /api/settings/secret-store",
    "GET /api/settings/store",
    "PUT /api/settings/store",
    "GET /api/memory",
    "PUT /api/memory",
    "POST /api/memory/unload",
    "GET /api/watch",
    "POST /api/watch",
    "PATCH /api/watch/{id}",
    "DELETE /api/watch/{id}",
    "POST /api/watch/scan",
    "POST /api/watch/stop",
    "POST /api/watch/{id}/send",
    "POST /api/watch/retry",
    "POST /api/storage/rclone/install",
    "POST /api/storage/remotes/{name}/share",
    "GET /api/storage/copies",
    "POST /api/storage/copies/run",
    "GET /api/storage/snapshots",
    "POST /api/storage/snapshots/now",
    "POST /api/storage/stores/lock",
    "POST /api/storage/upload",
    "POST /api/storage/copy",
    "GET /api/failed",
    "GET /api/failed/{id}",
    "POST /api/failed/retry",
    "GET /api/system",
    "GET /api/system/performance",
    "POST /api/system/{worker}/{action}",
    "PUT /api/logs/level",
    "GET /api/logs/bundle",
    "POST /api/tools/find",
    "POST /api/catalogue/repair",
    "POST /api/watch/add",
    "POST /api/watch/queue",
];

/// While the original runs: these routes are its.
pub fn handle_original(_api: &Arc<Api>, route: &str, _req: &Request) -> Option<Result<Reply>> {
    ROUTES.contains(&route).then_some(Ok(Reply::Original))
}

/// Routes the reads crate answers but would hand to the original for what lives in its memory: taken here
/// once they're answered here (those not yet go on to the reads crate).
pub const TAKEN: [&str; 5] = [
    "GET /api/search/suggest",
    "GET /api/repair/tools",
    "GET /api/graph/status",
    "GET /api/graph/reading",
    "PUT /api/stopwords",
];

/// Without the original: answered here.
pub fn handle(api: &Arc<Api>, route: &str, req: &Request) -> Option<Result<Reply>> {
    if route == "PUT /api/files/{id}/class" {
        return runs::set_class(api, req);
    }
    if TAKEN.contains(&route) {
        return graph::route(api, route, req)
            .or_else(|| repair::route(api, route))
            .or_else(|| runtime::handle(route, req));
    }
    if !ROUTES.contains(&route) {
        return None;
    }
    server_api::handle(api, route, req)
        .or_else(|| memory::handle(api, route, req))
        .or_else(|| runtime::handle(route, req))
        .or(Some(Ok(Reply::Original)))
}

static RESTART: tokio::sync::Notify = tokio::sync::Notify::const_new();

/// pytts api to start again (settings that take effect then, a restored catalogue): the front door stops
/// with status 75, and pytts serve (or the desktop app) starts it again.
pub fn ask_restart() {
    RESTART.notify_one();
}

/// Resolves once a restart is asked for.
pub async fn restart_asked() {
    RESTART.notified().await;
}

#[cfg(test)]
mod tests {
    #[test]
    fn every_storage_route_is_taken() {
        // one left out answers "no route", though the code for it is there
        let left: Vec<_> = fusion_stores::storage_api::ROUTES
            .iter()
            .filter(|r| !super::ROUTES.contains(r))
            .collect();
        assert!(left.is_empty(), "{left:?}");
    }
}
