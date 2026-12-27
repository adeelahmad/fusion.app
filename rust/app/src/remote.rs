//! The whole app through a Cloudflare tunnel (ADR-140). The tunnel reaches fusion-mcp's port, whose sign-in
//! (`signin.rs` there) lets a person in; what they ask for comes here and is answered as `fusion ui` and this API
//! answer on this computer: the API's paths by the app itself, in this process, everything else from the web app's
//! files. The app's token is added here and never goes out.

use std::path::PathBuf;
use std::sync::Arc;

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Router, body::Bytes};
use fusion_mcp::Mcp;
use serde_json::Value;
use tower::ServiceExt;

use crate::guard::{Guard, fail};
use crate::mcp::{answer, ok};
use crate::original::Original;

/// What the tunnel's sign-in hands a signed-in person's requests to.
pub fn handler(app: Router, home: PathBuf, dist: PathBuf) -> fusion_mcp::server::HookHandler {
    Arc::new(move |req| {
        let (app, home, dist) = (app.clone(), home.clone(), dist.clone());
        Box::pin(async move { inside(app, &home, &dist, req).await })
    })
}

async fn inside(
    app: Router,
    home: &std::path::Path,
    dist: &std::path::Path,
    mut req: Request,
) -> Response {
    if !crate::ui::FORWARDED
        .iter()
        .any(|p| req.uri().path().starts_with(p))
    {
        return crate::ui::files(dist, req).await;
    }
    // (a tunnel's host isn't one the app answers to: the sign-in has looked at it)
    let token = std::fs::read_to_string(home.join("web.token")).unwrap_or_default();
    let Ok(bearer) = HeaderValue::from_str(&format!("Bearer {}", token.trim())) else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    let h = req.headers_mut();
    h.insert(header::HOST, HeaderValue::from_static("localhost"));
    h.insert(header::AUTHORIZATION, bearer);
    match app.oneshot(req.map(Body::new)).await {
        Ok(r) => r,
        Err(never) => match never {},
    }
}

#[derive(Clone)]
struct RemoteState {
    mcp: Arc<Mcp>,
    guard: Guard,
}

async fn view(State(s): State<RemoteState>, m: Method, h: HeaderMap) -> Response {
    if let Err(r) = s.guard.check(&m, &h) {
        return r.into_response();
    }
    let mut v = s.mcp.app_view().await;
    // a page open through the tunnel can look, not change
    v["via_tunnel"] = Value::Bool(h.contains_key("x-fusion-via"));
    ok(v)
}

async fn save(State(s): State<RemoteState>, m: Method, h: HeaderMap, b: Bytes) -> Response {
    if let Err(r) = s.guard.check(&m, &h) {
        return r.into_response();
    }
    match serde_json::from_slice::<Value>(&b) {
        Ok(v @ Value::Object(_)) => answer(s.mcp.put_app(&v).await),
        _ => fail(StatusCode::BAD_REQUEST, "expected a JSON object"),
    }
}

async fn sign_out(State(s): State<RemoteState>, m: Method, h: HeaderMap, b: Bytes) -> Response {
    if let Err(r) = s.guard.check(&m, &h) {
        return r.into_response();
    }
    match serde_json::from_slice::<Value>(&b) {
        Ok(v @ Value::Object(_)) => answer(s.mcp.app_sign_out(&v).await),
        _ => fail(StatusCode::BAD_REQUEST, "expected a JSON object"),
    }
}

/// `/api/remote-app`: who may sign in from elsewhere, and who is signed in.
pub fn routes(env: &fusion_config::Env, host: &str, mcp: Option<Arc<Mcp>>) -> Router<Original> {
    let Some(mcp) = mcp else {
        return Router::new();
    };
    let state = RemoteState {
        mcp,
        guard: Guard::new(host, &crate::mcp::home(env)),
    };
    Router::new()
        .route(
            "/api/remote-app",
            get(view).put(save).fallback(crate::mcp::other_method),
        )
        .route(
            "/api/remote-app/signout",
            post(sign_out).fallback(crate::mcp::other_method),
        )
        .with_state(state)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asked(path: &str) -> Request {
        Request::builder()
            .uri(path)
            .header("host", "fusion.example.com")
            .body(Body::empty())
            .unwrap()
    }

    #[tokio::test]
    async fn the_apps_paths_get_its_token_and_the_rest_are_files() {
        let dir = std::env::temp_dir().join(format!("fusion-remote-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let dist = dir.join("dist");
        std::fs::create_dir_all(dist.join("assets")).unwrap();
        std::fs::write(dir.join("web.token"), "tok\n").unwrap();
        std::fs::write(dist.join("index.html"), "<p>the app</p>").unwrap();
        std::fs::write(dist.join("assets/a.js"), "1").unwrap();
        let echo = Router::new().fallback(|h: HeaderMap| async move {
            format!(
                "{} {}",
                h["host"].to_str().unwrap(),
                h["authorization"].to_str().unwrap()
            )
        });
        let text = async |r: Response| {
            let b = axum::body::to_bytes(r.into_body(), 1 << 20).await.unwrap();
            String::from_utf8(b.to_vec()).unwrap()
        };
        let ask = |p: &str| inside(echo.clone(), &dir, &dist, asked(p));
        assert_eq!(text(ask("/api/status").await).await, "localhost Bearer tok");
        assert_eq!(text(ask("/media/1").await).await, "localhost Bearer tok");
        assert_eq!(text(ask("/file/12").await).await, "<p>the app</p>");
        // (nothing of the home beside the web app's files)
        assert_eq!(text(ask("/..%2fweb.token").await).await, "<p>the app</p>");
        let js = ask("/assets/a.js").await;
        // (where the system has no mime.types, the built-in table's application/javascript: a browser runs both)
        let kind = js.headers()["content-type"].to_str().unwrap();
        assert!(
            ["text/javascript", "application/javascript"].contains(&kind),
            "{kind}"
        );
        assert_eq!(ask("/assets/none.js").await.status(), 404);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
