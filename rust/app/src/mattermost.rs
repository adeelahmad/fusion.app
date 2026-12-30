//! Mattermost (rust/mattermost, ADR-207), run with the API: what its channels bring goes to `<home>/mattermost`, a
//! watched folder like `added`; its bot asks the API's own `/api/talk`. The settings page's routes are behind the app's
//! own guard. Nothing listens for Mattermost: Fusion calls the server.

use std::path::Path;
use std::sync::Arc;

use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path as UrlPath, Request, State};
use axum::http::{HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch, post};
use fusion_config::Env;
use fusion_mattermost::Mattermost;
use serde_json::{Value, json};

use crate::added;
use crate::guard::{Guard, fail};
use crate::mcp::{SecretsYml, answer, ok};
use crate::original::Original;

struct App;

impl fusion_mattermost::Host for App {
    fn paused(&self) -> bool {
        fusion_reads::rest::state().is_some()
    }

    fn room(&self, bytes: u64) -> Result<(), String> {
        added::room(bytes)
    }

    fn whole(&self, file: &Path) {
        added::date(file, None, added::settle(&added::api()));
    }

    fn locks(&self, name: &str) -> bool {
        !fusion_stores::locked::a_recording(name)
    }

    fn take_in(&self, folder: &Path) -> Result<(), String> {
        added::take_in(&added::api(), folder, &json!({"kinds": added::KINDS}))
    }

    fn screen(&self, text: &str) -> String {
        fusion_papers::hidden::mask(text).unwrap_or_else(|| text.to_string())
    }
}

/// The servers connected, at work as their settings say. None when it can't be made (said on stderr): the API runs
/// without it.
pub async fn start(env: &Env, host: &str, port: u16) -> Option<Arc<Mattermost>> {
    let paths = fusion_config::settings::Paths::from_env(env);
    let made = Mattermost::new(fusion_mattermost::Setup {
        home: crate::mcp::home(env),
        secrets: Arc::new(SecretsYml(paths)),
        api_base: fusion_telegram::app_api::base_for(host, port),
        hostname: fusion_nodes::nodes::hostname(),
        host: Arc::new(App),
        log: Arc::new(|m: &str| fusion_reads::logs::info(m)),
        timing: fusion_mattermost::Timing::default(),
    });
    match made {
        Ok(m) => {
            m.start().await;
            Some(m)
        }
        Err(e) => {
            eprintln!("fusion: Mattermost isn't available ({e})");
            None
        }
    }
}

#[derive(Clone)]
pub struct MattermostState {
    mattermost: Arc<Mattermost>,
    guard: Guard,
}

type S = State<MattermostState>;

fn denied(s: &MattermostState, m: &Method, h: &HeaderMap) -> Option<Response> {
    s.guard.check(m, h).err().map(IntoResponse::into_response)
}

fn object(b: &Bytes) -> Result<Value, Response> {
    match serde_json::from_slice::<Value>(b) {
        Ok(v @ Value::Object(_)) => Ok(v),
        _ => Err(fail(StatusCode::BAD_REQUEST, "expected a JSON object")),
    }
}

/// `GET /api/mattermost`: `{servers: [{id, url, name, on, account, bot, owner, allowed, mentions, channels, live}],
/// folder}`, never a token.
async fn view(State(s): S, m: Method, h: HeaderMap) -> Response {
    denied(&s, &m, &h).unwrap_or_else(|| ok(s.mattermost.view()))
}

/// `POST /api/mattermost` `{url, name?, token | login, password, code?, bot_token?}`: connect a server.
async fn add(State(s): S, m: Method, h: HeaderMap, b: Bytes) -> Response {
    if let Some(r) = denied(&s, &m, &h) {
        return r;
    }
    match object(&b) {
        Ok(v) => answer(s.mattermost.add(&v).await),
        Err(r) => r,
    }
}

/// `PATCH /api/mattermost/{id}` `{name, on, mentions, allow, disallow, forget, token | login…, bot_token}`.
async fn set(
    State(s): S,
    m: Method,
    h: HeaderMap,
    UrlPath(id): UrlPath<String>,
    b: Bytes,
) -> Response {
    if let Some(r) = denied(&s, &m, &h) {
        return r;
    }
    match object(&b) {
        Ok(v) => answer(s.mattermost.set(&id, &v).await),
        Err(r) => r,
    }
}

/// `DELETE /api/mattermost/{id}`: leave a server; what its channels brought stays.
async fn remove(State(s): S, m: Method, h: HeaderMap, UrlPath(id): UrlPath<String>) -> Response {
    if let Some(r) = denied(&s, &m, &h) {
        return r;
    }
    answer(s.mattermost.remove(&id).await)
}

/// `GET /api/mattermost/{id}/channels`: the channels that can be read.
async fn channels(State(s): S, m: Method, h: HeaderMap, UrlPath(id): UrlPath<String>) -> Response {
    if let Some(r) = denied(&s, &m, &h) {
        return r;
    }
    answer(s.mattermost.channels(&id).await)
}

/// `PUT /api/mattermost/{id}/channels` `{channels: [{id, from: now|month|all, files}]}`: read exactly these.
async fn choose(
    State(s): S,
    m: Method,
    h: HeaderMap,
    UrlPath(id): UrlPath<String>,
    b: Bytes,
) -> Response {
    if let Some(r) = denied(&s, &m, &h) {
        return r;
    }
    match object(&b) {
        Ok(v) => answer(s.mattermost.choose(&id, &v).await),
        Err(r) => r,
    }
}

/// `POST /api/mattermost/{id}/check`: look at its channels now.
async fn check(State(s): S, m: Method, h: HeaderMap, UrlPath(id): UrlPath<String>) -> Response {
    if let Some(r) = denied(&s, &m, &h) {
        return r;
    }
    answer(s.mattermost.check(&id).await)
}

/// `POST /api/mattermost/{id}/pair`: a code to send the bot, which makes its sender the owner.
async fn pair(State(s): S, m: Method, h: HeaderMap, UrlPath(id): UrlPath<String>) -> Response {
    if let Some(r) = denied(&s, &m, &h) {
        return r;
    }
    answer(s.mattermost.pair(&id))
}

async fn other_method(req: Request) -> Response {
    crate::original::missing(&req)
}

/// The settings page's routes (none without it: the paths answer 404 as any unknown one).
pub fn routes(env: &Env, host: &str, mattermost: Option<Arc<Mattermost>>) -> Router<Original> {
    let Some(mattermost) = mattermost else {
        return Router::new();
    };
    Router::new()
        .route(
            "/api/mattermost",
            get(view).post(add).fallback(other_method),
        )
        .route(
            "/api/mattermost/{id}",
            patch(set).delete(remove).fallback(other_method),
        )
        .route(
            "/api/mattermost/{id}/channels",
            get(channels).put(choose).fallback(other_method),
        )
        .route(
            "/api/mattermost/{id}/check",
            post(check).fallback(other_method),
        )
        .route(
            "/api/mattermost/{id}/pair",
            post(pair).fallback(other_method),
        )
        .with_state(MattermostState {
            mattermost,
            guard: Guard::new(host, &crate::mcp::home(env)),
        })
}
