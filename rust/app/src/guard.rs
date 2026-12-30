//! The original's guard (web/server.py's middleware) for the routes the front door answers itself:
//! when the API listens on this machine, requests must name it as their Host (no DNS rebinding);
//! changes need the X-Fusion header, or X-Pytts as before (no cross-site forms); and every request
//! carries the token (web.token in the home) as a Bearer header or the cookie the web app's sign-in
//! sets (pytts_token; fusion_token is taken too, ADR-026). The answers are the original's own, the
//! refusal's text included.

use std::path::{Path, PathBuf};

use axum::http::{HeaderMap, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};

pub const LOCAL_HOSTS: [&str; 4] = ["127.0.0.1", "localhost", "::1", "[::1]"];

/// The headers that mark a change (`X-Fusion: 1`, or the old `X-Pytts: 1`), as `HeaderMap` names them.
fn marks_a_change(headers: &HeaderMap) -> bool {
    std::iter::once(fusion_config::brand::HEADER)
        .chain(fusion_config::brand::LEGACY_HEADERS.iter().copied())
        .any(|h| headers.get(h).and_then(|v| v.to_str().ok()) == Some("1"))
}

/// `/hooks/<id>`: one segment after the prefix, nothing more.
pub fn is_hook_call(path: &str) -> bool {
    path.strip_prefix("/hooks/")
        .is_some_and(|id| !id.is_empty() && !id.contains('/'))
}

/// A state machine Task's token coming back (`POST /api/states`, `/api/states/task-*`, ADR-106): the task token is
/// the check, as Step Functions' own SendTask* calls carry no other (an AWS SDK can't send Fusion's sign-in).
pub fn is_task_token_call(path: &str) -> bool {
    matches!(
        path,
        "/api/states"
            | "/api/states/task-success"
            | "/api/states/task-failure"
            | "/api/states/task-heartbeat"
    )
}

#[derive(Clone)]
pub struct Guard {
    local: bool,
    token_file: PathBuf,
}

/// `fail(message, status)`: `{"error": message}`.
pub fn fail(status: StatusCode, message: &str) -> Response {
    (
        status,
        [(header::CONTENT_TYPE, "application/json; charset=utf-8")],
        // as json.dumps writes it: a space after the colon
        format!(
            "{{\"error\": {}}}",
            serde_json::Value::String(message.to_string())
        ),
    )
        .into_response()
}

/// A refusal: the status and the message the original sends, as `{"error": message}` once it's sent.
#[derive(Debug)]
pub struct Denied {
    pub status: StatusCode,
    pub message: &'static str,
}

impl IntoResponse for Denied {
    fn into_response(self) -> Response {
        fail(self.status, self.message)
    }
}

/// The Host header as the original reads it: without the port; an IPv6 address keeps its brackets.
pub fn host_of(h: &str) -> String {
    if h.starts_with('[') {
        format!("{}]", h.split(']').next().unwrap_or_default())
    } else {
        h.rsplit_once(':').map_or(h, |(a, _)| a).to_string()
    }
}

/// The tokens a request carries: the Bearer header; else the sign-in cookies (of each name, the last
/// one: fusion_token and pytts_token).
fn given(headers: &HeaderMap) -> Vec<String> {
    if let Some(auth) = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        && let Some(t) = auth.strip_prefix("Bearer ")
    {
        return vec![pycompat::strip(t).to_string()];
    }
    let names: Vec<&str> = std::iter::once(fusion_config::brand::COOKIE)
        .chain(fusion_config::brand::LEGACY_COOKIES.iter().copied())
        .collect();
    let mut found = vec![String::new(); names.len()];
    if let Some(c) = headers.get(header::COOKIE).and_then(|v| v.to_str().ok()) {
        for part in c.split(';') {
            if let Some((k, v)) = part.trim().split_once('=')
                && let Some(i) = names.iter().position(|n| *n == k.trim())
            {
                found[i] = v.trim().trim_matches('"').to_string();
            }
        }
    }
    found.retain(|t| !t.is_empty());
    found
}

/// Equal, in time that doesn't depend on where they differ.
fn same(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

impl Guard {
    pub fn new(listen_host: &str, home: &Path) -> Guard {
        Guard {
            local: LOCAL_HOSTS.contains(&listen_host),
            token_file: home.join("web.token"),
        }
    }

    pub fn check(&self, method: &Method, headers: &HeaderMap) -> Result<(), Denied> {
        self.check_at(method, headers, "")
    }

    /// `check`, knowing the path: IIIF manifests and published media (`/iiif/...`, `/public/...`)
    /// are read without signing in.
    pub fn check_at(&self, method: &Method, headers: &HeaderMap, path: &str) -> Result<(), Denied> {
        // a webhook's call (ADR-062) comes from outside, through a tunnel or another program: its own token is the
        // check (fusion-steps' hooks answer 401 without it), not the sign-in, the Host or X-Fusion
        if *method == Method::POST && (is_hook_call(path) || is_task_token_call(path)) {
            return Ok(());
        }
        // a paired phone's calls (ADR-139): its own token is the check, in phones.rs
        if crate::phones::is_phone_call(path) {
            return Ok(());
        }
        // what someone shared by a link (ADR-194): its 32 random bytes are the check, and its password when it has one
        if (*method == Method::GET || *method == Method::HEAD || *method == Method::POST)
            && fusion_files::links::is_visit(path)
        {
            return Ok(());
        }
        // the functions' invoke address (ADR-128) is Lambda's own API for programs elsewhere: it checks its own
        // invoke keys (AWS's signature or a Bearer secret) and refuses anything but a private or mesh route itself
        if *method == Method::POST && fusion_functions::outside::is_invoke_path(path) {
            return Ok(());
        }
        let host = headers
            .get(header::HOST)
            .and_then(|v| v.to_str().ok())
            .map(host_of)
            .unwrap_or_default();
        if self.local
            && !LOCAL_HOSTS.contains(&host.as_str())
            && !fusion_mesh::tunnel::is_mesh_address(self.token_file.parent(), &host)
        {
            return Err(Denied {
                status: StatusCode::FORBIDDEN,
                message: "fusion: this server only answers to localhost",
            });
        }
        // another app asking the library (ADR-211): its own key is the check, in askers.rs. A web page can't send a key
        // to another address without being let to first, and it isn't.
        if crate::askers::is_call(path) {
            return Ok(());
        }
        if *method != Method::GET && *method != Method::HEAD && !marks_a_change(headers) {
            return Err(Denied {
                status: StatusCode::FORBIDDEN,
                message: "missing X-Pytts header",
            });
        }
        let public =
            (*method == Method::GET || *method == Method::HEAD || *method == Method::OPTIONS)
                && (path.starts_with("/iiif/") || path.starts_with("/public/"));
        if public || path == "/api/login" {
            return Ok(());
        }
        // the browser extension's (ADR-208): its own key is the check, in browsers.rs. The Host and X-Fusion were looked
        // at above, so no web page can make these calls.
        if crate::browsers::is_call(path) {
            return Ok(());
        }
        let token = std::fs::read_to_string(&self.token_file)
            .map(|t| pycompat::strip(&t).to_string())
            .unwrap_or_default();
        if token.is_empty() || !given(headers).iter().any(|g| same(g, &token)) {
            return Err(Denied {
                status: StatusCode::UNAUTHORIZED,
                message: "not signed in: open the link fusion serve printed, or send the token",
            });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosts_tokens_and_headers_as_the_original_checks_them() {
        assert_eq!(host_of("localhost:8767"), "localhost");
        assert_eq!(host_of("[::1]:8767"), "[::1]");
        assert_eq!(host_of("127.0.0.1"), "127.0.0.1");
        let dir = std::env::temp_dir().join(format!("pytts-guard-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("web.token"), "tok\n").unwrap();
        let g = Guard::new("127.0.0.1", &dir);
        let mut h = HeaderMap::new();
        h.insert(header::HOST, "127.0.0.1:8767".parse().unwrap());
        assert_eq!(
            g.check(&Method::GET, &h).unwrap_err().status,
            StatusCode::UNAUTHORIZED
        );
        h.insert(header::AUTHORIZATION, "Bearer tok".parse().unwrap());
        assert!(g.check(&Method::GET, &h).is_ok());
        assert_eq!(
            g.check(&Method::POST, &h).unwrap_err().status,
            StatusCode::FORBIDDEN
        );
        h.insert("x-pytts", "1".parse().unwrap());
        assert!(g.check(&Method::POST, &h).is_ok());
        h.insert(header::HOST, "evil.example:8767".parse().unwrap());
        assert_eq!(
            g.check(&Method::GET, &h).unwrap_err().status,
            StatusCode::FORBIDDEN
        );
        assert!(Guard::new("0.0.0.0", &dir).check(&Method::GET, &h).is_ok());
        let mut c = HeaderMap::new();
        c.insert(header::HOST, "localhost".parse().unwrap());
        c.insert(
            header::COOKIE,
            "theme=dark; pytts_token=tok".parse().unwrap(),
        );
        assert!(g.check(&Method::GET, &c).is_ok());
        c.insert(header::COOKIE, "pytts_token=nope".parse().unwrap());
        assert!(g.check(&Method::GET, &c).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn hook_calls_bring_their_own_token() {
        let g = Guard::new("127.0.0.1", Path::new("/nonexistent-home"));
        let mut h = HeaderMap::new();
        h.insert(header::HOST, "abc.trycloudflare.com".parse().unwrap());
        assert!(
            g.check_at(&Method::POST, &h, "/hooks/h0123456789ab")
                .is_ok()
        );
        for (m, p) in [
            (Method::GET, "/phone/v1/files"),
            (Method::GET, "/api/dictionary/changes"),
            (Method::GET, "/hooks/h1"),
            (Method::POST, "/hooks/"),
            (Method::POST, "/hooks/h1/x"),
            (Method::POST, "/api/hooks/h1/test"),
            (Method::GET, "/api/states/tasks"),
            (Method::GET, "/api/states"),
            (Method::POST, "/api/states/other"),
        ] {
            assert!(g.check_at(&m, &h, p).is_err(), "{m} {p}");
        }
        assert!(g.check_at(&Method::GET, &h, "/phone/v1/hello").is_ok());
        // the browser extension brings its own key, for its own calls on this computer only (ADR-208)
        assert!(g.check_at(&Method::GET, &h, "/browser/v1/me").is_err());
        let mut b = HeaderMap::new();
        b.insert(header::HOST, "127.0.0.1:8767".parse().unwrap());
        assert!(g.check_at(&Method::GET, &b, "/browser/v1/me").is_ok());
        assert!(g.check_at(&Method::POST, &b, "/browser/v1/send").is_err());
        for p in [
            "/browser/v1/",
            "/browser/v1/send/x",
            "/browser/v2/me",
            "/api/files",
        ] {
            assert!(g.check_at(&Method::GET, &b, p).is_err(), "{p}");
        }
        b.insert("x-fusion", "1".parse().unwrap());
        assert!(g.check_at(&Method::POST, &b, "/browser/v1/send").is_ok());
        // so does another app that asks the library, by this computer's own name only (ADR-211)
        assert!(
            g.check_at(&Method::POST, &h, "/library/v1/chat/completions")
                .is_err()
        );
        let mut a = HeaderMap::new();
        a.insert(header::HOST, "localhost:8767".parse().unwrap());
        assert!(
            g.check_at(&Method::POST, &a, "/library/v1/chat/completions")
                .is_ok()
        );
        assert!(g.check_at(&Method::POST, &a, "/library/v1/other").is_err());
        // a Task's token coming back is its own check
        for p in [
            "/api/states",
            "/api/states/task-success",
            "/api/states/task-heartbeat",
        ] {
            assert!(g.check_at(&Method::POST, &h, p).is_ok(), "{p}");
        }
    }

    #[test]
    fn the_new_names_are_taken_too() -> Result<(), String> {
        let dir = std::env::temp_dir().join(format!("fusion-guard-{}", std::process::id()));
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        std::fs::write(dir.join("web.token"), "tok\n").map_err(|e| e.to_string())?;
        let g = Guard::new("127.0.0.1", &dir);
        let headers = |pairs: &[(&str, &str)]| -> Result<HeaderMap, String> {
            let mut h = HeaderMap::new();
            h.insert(
                header::HOST,
                header::HeaderValue::from_static("127.0.0.1:8767"),
            );
            for (k, v) in pairs {
                let name =
                    header::HeaderName::from_bytes(k.as_bytes()).map_err(|e| e.to_string())?;
                h.insert(name, v.parse().map_err(|_| format!("bad header {v}"))?);
            }
            Ok(h)
        };
        let signed = ("authorization", "Bearer tok");
        // a change: X-Fusion or X-Pytts; without either, the original's refusal word for word
        assert!(
            g.check(&Method::POST, &headers(&[signed, ("x-fusion", "1")])?)
                .is_ok()
        );
        assert!(
            g.check(&Method::POST, &headers(&[signed, ("X-Fusion", "1")])?)
                .is_ok()
        );
        assert!(
            g.check(&Method::POST, &headers(&[signed, ("x-pytts", "1")])?)
                .is_ok()
        );
        let refused = g.check(&Method::POST, &headers(&[signed, ("x-fusion", "0")])?);
        let refused = refused.err().ok_or("a change without the header")?;
        assert_eq!(
            (refused.status, refused.message),
            (StatusCode::FORBIDDEN, "missing X-Pytts header")
        );
        // signed in by either cookie; a wrong one beside a right one doesn't count against it
        for cookie in [
            "fusion_token=tok",
            "pytts_token=tok",
            "fusion_token=old; pytts_token=tok",
            "pytts_token=old; fusion_token=tok",
        ] {
            assert!(
                g.check(&Method::GET, &headers(&[("cookie", cookie)])?)
                    .is_ok(),
                "{cookie}"
            );
        }
        for cookie in [
            "fusion_token=nope",
            "fusion_token=; pytts_token=",
            "other_token=tok",
        ] {
            let no = g.check(&Method::GET, &headers(&[("cookie", cookie)])?);
            assert_eq!(
                no.err().map(|d| d.status),
                Some(StatusCode::UNAUTHORIZED),
                "{cookie}"
            );
        }
        // a Bearer header decides alone, as before
        let wrong = headers(&[
            ("authorization", "Bearer nope"),
            ("cookie", "fusion_token=tok"),
        ])?;
        assert!(g.check(&Method::GET, &wrong).is_err());
        let _ = std::fs::remove_dir_all(dir);
        Ok(())
    }

    #[test]
    fn the_mesh_address_is_answered_as_localhost_is() {
        let dir = std::env::temp_dir().join(format!("fusion-guard-mesh-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("web.token"), "tok\n").unwrap();
        let g = Guard::new("127.0.0.1", &dir);
        let mut h = HeaderMap::new();
        h.insert(header::HOST, "10.73.0.1:8765".parse().unwrap());
        // the mesh is off: refused as any other name
        assert_eq!(
            g.check(&Method::GET, &h).unwrap_err().status,
            StatusCode::FORBIDDEN
        );
        fusion_mesh::mesh::enable(&dir, true, 1_765_000_000).unwrap();
        // on: past the Host check, and still asks for the token
        assert_eq!(
            g.check(&Method::GET, &h).unwrap_err().status,
            StatusCode::UNAUTHORIZED
        );
        h.insert(header::AUTHORIZATION, "Bearer tok".parse().unwrap());
        assert!(g.check(&Method::GET, &h).is_ok());
        h.insert(header::HOST, "10.73.0.2:8765".parse().unwrap());
        assert_eq!(
            g.check(&Method::GET, &h).unwrap_err().status,
            StatusCode::FORBIDDEN
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
