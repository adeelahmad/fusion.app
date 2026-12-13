//! The failed files' routes (fusion-server's `triage`: failed recordings looked into, archived to a remote, deleted
//! from their folders after two confirmations). New in the Rust app, with no original to hand them to: served here
//! beside the units' routes, behind the same guard, each request on a blocking thread as theirs are.

use std::collections::HashMap;

use axum::Router;
use axum::body::Body;
use axum::extract::{Path, Request};
use axum::http::{HeaderName, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{MethodRouter, get, post};
use fusion_reads::api::{self, Reply};

use crate::original::Original;

/// aiohttp's `client_max_size` (4 MiB), as the other routes take.
const MAX_BODY: usize = 4 * 1024 * 1024;

fn post_to(route: &'static str) -> MethodRouter<Original> {
    post(move |req: Request| serve(route, HashMap::new(), req)).fallback(other_method)
}

/// Another method on these paths: as the API answers it (after its guard: 401, else 405 with what they take).
async fn other_method(req: Request) -> Response {
    crate::original::missing(&req)
}

pub fn router() -> Router<Original> {
    Router::new()
        .route(
            "/api/triage",
            get(|req: Request| serve("GET /api/triage", HashMap::new(), req))
                .fallback(other_method),
        )
        .route(
            "/api/triage/files/{id}",
            get(|Path(id): Path<String>, req: Request| {
                serve(
                    "GET /api/triage/files/{id}",
                    HashMap::from([("id".to_string(), id)]),
                    req,
                )
            })
            .fallback(other_method),
        )
        .route("/api/triage/check", post_to("POST /api/triage/check"))
        .route("/api/triage/archive", post_to("POST /api/triage/archive"))
        .route(
            "/api/triage/delete/prepare",
            post_to("POST /api/triage/delete/prepare"),
        )
        .route(
            "/api/triage/delete/confirm",
            post_to("POST /api/triage/delete/confirm"),
        )
        .route(
            "/api/triage/delete/cancel",
            post_to("POST /api/triage/delete/cancel"),
        )
}

fn reply(r: Reply) -> Response {
    let status = StatusCode::from_u16(r.status()).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    let mut response = Response::builder().status(status);
    if let Ok(v) = HeaderValue::from_str(&r.content_type()) {
        response = response.header(header::CONTENT_TYPE, v);
    }
    for (k, v) in r.headers() {
        if let (Ok(k), Ok(v)) = (
            HeaderName::from_bytes(k.as_bytes()),
            HeaderValue::from_str(&v),
        ) {
            response = response.header(k, v);
        }
    }
    response
        .body(Body::from(r.bytes()))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

async fn serve(route: &'static str, params: HashMap<String, String>, req: Request) -> Response {
    let place = crate::place::get();
    let a = api::shared(place.env.clone(), place.config.clone(), place.db.clone());
    let guard = crate::guard::Guard::new(&place.host, &api::home(&a));
    if let Err(r) = guard.check_at(req.method(), req.headers(), req.uri().path()) {
        return r.into_response();
    }
    let (parts, body) = req.into_parts();
    let Ok(bytes) = axum::body::to_bytes(body, MAX_BODY).await else {
        return reply(api::fail(
            &format!("Maximum request body size {MAX_BODY} exceeded"),
            413,
        ));
    };
    let query: Vec<(String, String)> = parts
        .uri
        .query()
        .map(|q| form_urlencoded::parse(q.as_bytes()).into_owned().collect())
        .unwrap_or_default();
    let headers: Vec<(String, String)> = parts
        .headers
        .iter()
        .filter_map(|(k, v)| {
            v.to_str()
                .ok()
                .map(|v| (k.as_str().to_ascii_lowercase(), v.to_string()))
        })
        .collect();
    let method = parts.method.to_string();
    let path = parts.uri.path().to_string();
    let path_qs = parts
        .uri
        .path_and_query()
        .map_or_else(|| path.clone(), ToString::to_string);
    let request = api::Request {
        method: method.clone(),
        params,
        query,
        headers,
        body: bytes.to_vec(),
        scheme: "http".into(),
    };
    let started = std::time::Instant::now();
    let done = tokio::task::spawn_blocking(move || {
        let r = fusion_server::triage::route(&a, route, &request)
            .unwrap_or_else(|| Err(fusion_config::PyError::new("LookupError", "no such route")));
        let ms = started.elapsed().as_secs_f64() * 1000.0;
        let outcome = r.as_ref().map(Reply::status).map_err(Clone::clone);
        api::log_outcome(&method, &path, &path_qs, &outcome, ms);
        match r {
            Ok(r) => r,
            Err(e) => api::failure(&e, &a.db_path()),
        }
    })
    .await;
    match done {
        Ok(r) => reply(r),
        Err(e) => reply(api::fail(
            &format!("{e} (the details are in System > Logs > api.log)"),
            500,
        )),
    }
}
