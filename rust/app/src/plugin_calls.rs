//! A plugin's calls of Fusion's own API (ADR-162), answered by the app's own routes once `fusion_plugins::access`
//! says the plugin may make them.
//!
//! - `/api/plugins/{id}/as/...`: a screen's, made by the app around it for the person signed in there. The plugin is
//!   in the address, so a call that lost it on the way is refused, never made as the person.
//! - `/as-plugin/api/...`: a program's, with the plugin's token (`Authorization: Bearer fpl_...`).

use std::path::PathBuf;
use std::sync::OnceLock;

use axum::Router;
use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::any;
use fusion_plugins::access;
use tower::ServiceExt;

use crate::guard::{Guard, fail};
use crate::original::Original;

static APP: OnceLock<Router> = OnceLock::new();

/// The whole app, once it's built: the calls go through it. `port`: where its API answers on this computer.
pub fn set_app(app: Router, port: u16) {
    let _ = APP.set(app);
    access::set_server(&format!("http://127.0.0.1:{port}/as-plugin"));
}

#[derive(Clone)]
struct Calls {
    guard: Guard,
    home: PathBuf,
}

pub fn router(host: &str, home: PathBuf) -> Router<Original> {
    Router::new()
        .route("/api/plugins/{id}/as/{*rest}", any(by_screen))
        .route("/as-plugin/{*rest}", any(by_token))
        .with_state(Calls {
            guard: Guard::new(host, &home),
            home,
        })
}

async fn by_screen(State(s): State<Calls>, req: Request) -> Response {
    if let Err(r) = s.guard.check(req.method(), req.headers()) {
        return r.into_response();
    }
    let path = req.uri().path().to_string();
    let named = path
        .strip_prefix("/api/plugins/")
        .and_then(|p| p.split_once("/as/"));
    let Some((id, rest)) = named else {
        return fail(StatusCode::NOT_FOUND, "that isn't a call");
    };
    let rest = format!("/{rest}");
    make(&s.home, id, &rest, req).await
}

async fn by_token(State(s): State<Calls>, req: Request) -> Response {
    let token = bearer(req.headers());
    let Some(id) = token.and_then(|t| access::plugin_of(&s.home, t)) else {
        return fail(
            StatusCode::UNAUTHORIZED,
            "this needs a plugin's token (fusion plugin token <id>)",
        );
    };
    let path = req.uri().path().to_string();
    let rest = path.strip_prefix("/as-plugin").unwrap_or("");
    make(&s.home, &id, rest, req).await
}

fn bearer(h: &HeaderMap) -> Option<&str> {
    h.get(header::AUTHORIZATION)?
        .to_str()
        .ok()?
        .strip_prefix("Bearer ")
        .map(str::trim)
}

/// The call `path` made for plugin `id`, when it may make it.
async fn make(home: &std::path::Path, id: &str, path: &str, req: Request) -> Response {
    let method = req.method().clone();
    if !access::plugin_may(id, method.as_str(), path) {
        return fail(
            StatusCode::FORBIDDEN,
            &format!(
                "the plugin `{id}` may not call {method} {path}: its permissions.api must name it, and you must \
                 have allowed it (Settings › Plugins)"
            ),
        );
    }
    let Some(app) = APP.get() else {
        return fail(StatusCode::SERVICE_UNAVAILABLE, "Fusion is still starting");
    };
    let to = match req.uri().query() {
        Some(q) => format!("{path}?{q}"),
        None => path.to_string(),
    };
    let token = std::fs::read_to_string(home.join("web.token")).unwrap_or_default();
    let signed = HeaderValue::from_str(&format!("Bearer {}", token.trim()));
    let kind = req.headers().get(header::CONTENT_TYPE).cloned();
    let made = axum::http::Request::builder()
        .method(method)
        .uri(to)
        .body(req.into_body());
    let (Ok(signed), Ok(mut made)) = (signed, made) else {
        return fail(StatusCode::BAD_REQUEST, "that address doesn't read");
    };
    // only what the call itself needs goes on: no cookie, no other header the screen or program sent
    let h = made.headers_mut();
    h.insert(header::HOST, HeaderValue::from_static("localhost"));
    h.insert(header::AUTHORIZATION, signed);
    h.insert("x-fusion", HeaderValue::from_static("1"));
    if let Some(k) = kind {
        h.insert(header::CONTENT_TYPE, k);
    }
    match app.clone().oneshot(made.map(Body::new)).await {
        Ok(r) => r,
        Err(never) => match never {},
    }
}
