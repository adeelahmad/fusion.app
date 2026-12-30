//! The MCP server (rust/mcp, pytts-mcp), run with the API: its settings page's routes, /api/mcp/..., behind the
//! app's own guard (signed in, X-Pytts on changes, this machine's Host). The MCP server itself listens on its own
//! port; only it is ever behind a tunnel.

use std::sync::Arc;

use axum::Router;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use fusion_config::Env;
use fusion_mcp::Mcp;
use serde_json::Value;

use crate::guard::{Guard, fail};
use crate::original::Original;

#[derive(Clone)]
pub struct McpState {
    pub mcp: Arc<Mcp>,
    pub guard: Guard,
}

pub(crate) fn home(env: &Env) -> std::path::PathBuf {
    std::path::PathBuf::from(
        fusion_config::settings::Paths::from_env(env)
            .home
            .to_string(),
    )
}

/// The MCP server's secrets (and the Telegram bot's token) in secrets.yml, beside the AI key (readable by the
/// owner only; the settings and `write_secret` leave them alone).
pub(crate) struct SecretsYml(pub(crate) fusion_config::settings::Paths);

impl fusion_mcp::settings::SecretStore for SecretsYml {
    fn get(&self, name: &str) -> Result<String, String> {
        let doc = fusion_config::settings::secrets_doc(&self.0).map_err(|e| e.message)?;
        Ok(doc
            .get_str(name)
            .map(pycompat::Py::to_str)
            .unwrap_or_default())
    }

    fn set(&self, values: &[(&str, &str)]) -> Result<(), String> {
        fusion_config::settings::write_other_secrets(values, &self.0).map_err(|e| e.message)
    }
}

/// The catalogue as Ask opens it, and how it may be searched: by meaning when something is indexed, the graph
/// when it holds something.
#[derive(Clone)]
struct Reach {
    recordings: Arc<fusion_ask::recordings::Recordings>,
    meaning: Option<Arc<fusion_ask::meaning::Meaning>>,
    graph: bool,
}

/// Ask's tools for the recordings (rust/ask), for MCP clients: searched by their words, their meaning and the
/// knowledge graph, read and listed, with the same results and citations Ask's model gets. Never the web, the
/// folders on this computer or earlier conversations. With several namespaces (ADR-076) each tool takes
/// `namespace`: an id (or name) searches that one, `all` every one; a recording elsewhere is cited `[#work/42 ...]`.
struct AskTools {
    env: Env,
    /// What's in reach in each namespace, worked out again at most every half minute (an index or the graph may
    /// be built meanwhile).
    reach: Arc<std::sync::Mutex<Vec<(String, std::time::Instant, Reach)>>>,
}

type ReachCache = std::sync::Mutex<Vec<(String, std::time::Instant, Reach)>>;

/// The argument that picks a namespace.
const NS_ARG: &str = "namespace";

impl AskTools {
    fn reach_now(env: &Env, ns_id: &str, cache: &ReachCache) -> Result<Reach, String> {
        let mut cached = cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, at, r)) = cached.iter().find(|(id, _, _)| id == ns_id)
            && at.elapsed() < std::time::Duration::from_secs(30)
        {
            return Ok(r.clone());
        }
        // the catalogue Ask opens: the settings' db, else the one beside the settings
        let ai = fusion_ask::settings::ai(env)?;
        let db = if ai.db.is_empty() {
            fusion_config::settings::Paths::from_env(env)
                .default_db()
                .to_string()
        } else {
            ai.db
        };
        let recordings = Arc::new(fusion_ask::recordings::Recordings::open(&db)?);
        let meaning = fusion_ask::meaning::Meaning::from_env(env)
            .ok()
            .filter(|m| m.coverage(recordings.store(), None).is_ok_and(|c| c.any()))
            .map(Arc::new);
        let graph = recordings.graph_size(None).unwrap_or(0) > 0;
        let r = Reach {
            recordings,
            meaning,
            graph,
        };
        cached.retain(|(id, _, _)| id != ns_id);
        cached.push((ns_id.to_string(), std::time::Instant::now(), r.clone()));
        Ok(r)
    }

    /// The namespaces, in the switcher's order, and the one open here.
    fn spaces(&self) -> (Vec<fusion_config::namespaces::Space>, String) {
        let root = crate::namespaces::root(&self.env);
        let open = fusion_config::namespaces::current(&self.env, &root);
        let spaces = fusion_config::namespaces::Registry::load(&root)
            .map(|r| r.spaces().to_vec())
            .unwrap_or_default();
        (spaces, open)
    }

    /// The environment that reads namespace `id` (this process's own for the open one).
    fn env_of(&self, id: &str, open: &str) -> Env {
        if id == open {
            self.env.clone()
        } else {
            fusion_config::namespaces::env_for(&self.env, &crate::namespaces::root(&self.env), id)
        }
    }

    async fn sources(&self, id: &str, env: Env) -> Result<fusion_ask::tools::Sources, String> {
        let (cache, id) = (self.reach.clone(), id.to_string());
        let r = tokio::task::spawn_blocking(move || Self::reach_now(&env, &id, &cache))
            .await
            .map_err(|e| format!("the catalogue: {e}"))??;
        let mut s = fusion_ask::tools::Sources::only(Some(r.recordings));
        s.meaning = r.meaning;
        s.graph = r.graph;
        Ok(s)
    }

    async fn run_in(
        &self,
        id: &str,
        open: &str,
        name: &str,
        args: &Value,
    ) -> Result<String, String> {
        let sources = self.sources(id, self.env_of(id, open)).await?;
        let cancel = tokio_util::sync::CancellationToken::new();
        let note = |_: Value| {};
        let cx = fusion_ask::tools::ToolCtx {
            sources: &sources,
            model: None,
            cancel: &cancel,
            note: &note,
            pages_left: 0,
            wide: false,
            wary: false,
        };
        let mut cited = fusion_ask::tools::Cited::default();
        let (text, _) = fusion_ask::tools::run(&cx, &mut cited, name, args).await;
        match text.strip_prefix("error: ") {
            Some(why) => Err(why.to_string()),
            None if id == open => Ok(text),
            // cited with its namespace, so the citation still opens the right recording
            None => Ok(text.replace("[#", &format!("[#{id}/"))),
        }
    }
}

/// The namespace `args` pick, and the arguments without it: `namespace` (an id or a name, or `all`), or an id
/// written `work/42` or `#work/42` (which also becomes `42`). None: the open one.
pub(crate) fn namespace_of(
    args: &Value,
    spaces: &[fusion_config::namespaces::Space],
) -> (Option<String>, Value) {
    let mut args = args.clone();
    let mut picked = args
        .as_object_mut()
        .and_then(|o| o.remove(NS_ARG))
        .and_then(|v| v.as_str().map(|s| s.trim().to_string()))
        .filter(|s| !s.is_empty());
    if let Some(o) = args.as_object_mut() {
        for v in o.values_mut() {
            let Some(t) = v.as_str() else { continue };
            let t = t.trim().trim_start_matches('#');
            if let Some((ns_id, rest)) = t.split_once('/')
                && !rest.is_empty()
                && rest.bytes().all(|b| b.is_ascii_digit())
                && spaces.iter().any(|s| s.id == ns_id)
            {
                picked.get_or_insert_with(|| ns_id.to_string());
                *v = Value::String(rest.to_string());
            }
        }
    }
    let picked = picked.map(|p| {
        if p.eq_ignore_ascii_case("all") {
            "all".to_string()
        } else {
            spaces
                .iter()
                .find(|s| s.id == p || s.name.eq_ignore_ascii_case(&p))
                .map(|s| s.id.clone())
                .unwrap_or(p)
        }
    });
    (picked, args)
}

#[async_trait::async_trait]
impl fusion_mcp::tools::RecordingTools for AskTools {
    async fn specs(&self) -> Vec<Value> {
        let (spaces, open) = self.spaces();
        let mut specs = match self.sources(&open, self.env.clone()).await {
            Ok(s) => fusion_ask::tools::specs(&s),
            Err(e) => {
                fusion_reads::logs::info(&format!(
                    "MCP: the recordings' tools aren't available: {e}"
                ));
                Vec::new()
            }
        };
        if spaces.len() > 1 {
            let ids: Vec<&str> = spaces.iter().map(|s| s.id.as_str()).collect();
            let about = format!(
                "the namespace to search: one of {}, or \"all\" for every one (left out: the open one, {open})",
                ids.join(", ")
            );
            for spec in &mut specs {
                if let Some(props) = spec
                    .pointer_mut("/function/parameters/properties")
                    .and_then(Value::as_object_mut)
                {
                    props.insert(
                        NS_ARG.into(),
                        serde_json::json!({"type": "string", "description": about}),
                    );
                }
            }
        }
        specs
    }

    fn using(&self, name: &str) {
        // (an action is marked where it's done, under the app's name)
        if !fusion_mcp::actions::is_action(name) {
            crate::marks::outside(name);
        }
    }

    async fn call(&self, name: &str, args: &Value) -> Result<String, String> {
        let (spaces, open) = self.spaces();
        let (picked, args) = namespace_of(args, &spaces);
        match picked.as_deref() {
            None => self.run_in(&open, &open, name, &args).await,
            Some("all") => {
                let mut out = Vec::new();
                for s in &spaces {
                    let text = match self.run_in(&s.id, &open, name, &args).await {
                        Ok(t) => t,
                        Err(e) => format!("({e})"),
                    };
                    out.push(format!("## {} (namespace {})\n{text}", s.name, s.id));
                }
                Ok(out.join("\n\n"))
            }
            Some(id) if spaces.iter().any(|s| s.id == id) || id == open => {
                self.run_in(id, &open, name, &args).await
            }
            Some(other) => Err(format!(
                "there's no namespace {other}: list_namespaces gives them"
            )),
        }
    }
}

/// The MCP service for this API (listening at `host`:`port`; `env`: the units' environment, so its home is the
/// API's), started as its settings say. None when it can't be made (said on stderr): the API runs without it.
pub async fn start(env: &Env, host: &str, port: u16) -> Option<Arc<Mcp>> {
    let home = home(env);
    let setup = fusion_mcp::Setup {
        home,
        secrets: Arc::new(SecretsYml(fusion_config::settings::Paths::from_env(env))),
        api_base: fusion_mcp::app_api::base_for(host, port),
        recordings: Some(Arc::new(AskTools {
            env: env.clone(),
            reach: Arc::default(),
        })),
        actions: Some(Arc::new(crate::assistant::apps::Apps::new(
            crate::assistant::shared(&crate::assistant::home()),
        ))),
        version: fusion_config::VERSION.to_string(),
        log: Arc::new(|m: &str| fusion_reads::logs::info(m)),
        find: Arc::new(|name: &str| {
            fusion_reads::tools::find(name, "").map(std::path::PathBuf::from)
        }),
        // stand-ins for Cloudflare, for tests
        cloudflare_api: env.non_empty("PYTTS_CLOUDFLARE_API").map(str::to_string),
        quick_service: env.non_empty("PYTTS_QUICK_TUNNEL_API").map(str::to_string),
        cloudflare: None,
        connector: None,
        quick: None,
        // cloudflared ends with this process, however it ends
        watch: None,
        oauth_fetch: None,
        github: None,
    };
    match Mcp::new(setup) {
        Ok(mcp) => {
            mcp.start().await;
            Some(mcp)
        }
        Err(e) => {
            eprintln!("fusion: the MCP server isn't available ({e})");
            None
        }
    }
}

pub(crate) fn ok(v: Value) -> Response {
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "application/json; charset=utf-8")],
        v.to_string(),
    )
        .into_response()
}

pub(crate) fn answer(r: Result<Value, String>) -> Response {
    match r {
        Ok(v) => ok(v),
        Err(e) => fail(StatusCode::BAD_REQUEST, &e),
    }
}

macro_rules! guarded {
    ($s:expr, $m:expr, $h:expr) => {
        if let Err(r) = $s.guard.check(&$m, &$h) {
            return r.into_response();
        }
    };
}

async fn view(State(s): State<McpState>, m: Method, h: HeaderMap) -> Response {
    guarded!(s, m, h);
    ok(s.mcp.view().await)
}

async fn put_settings(State(s): State<McpState>, m: Method, h: HeaderMap, b: Bytes) -> Response {
    guarded!(s, m, h);
    match serde_json::from_slice::<Value>(&b) {
        Ok(v @ Value::Object(_)) => answer(s.mcp.put_settings(&v).await),
        _ => fail(StatusCode::BAD_REQUEST, "expected a JSON object"),
    }
}

async fn token(State(s): State<McpState>, m: Method, h: HeaderMap) -> Response {
    guarded!(s, m, h);
    answer(s.mcp.token())
}

async fn new_token(State(s): State<McpState>, m: Method, h: HeaderMap) -> Response {
    guarded!(s, m, h);
    answer(s.mcp.new_token())
}

async fn quick_start(State(s): State<McpState>, m: Method, h: HeaderMap) -> Response {
    guarded!(s, m, h);
    answer(s.mcp.quick_start().await)
}

/// A way in for links someone shares (ADR-194), pressed on the Files page.
async fn links_open(State(s): State<McpState>, m: Method, h: HeaderMap) -> Response {
    guarded!(s, m, h);
    answer(s.mcp.open_for_links(true).await)
}

async fn quick_stop(State(s): State<McpState>, m: Method, h: HeaderMap) -> Response {
    guarded!(s, m, h);
    answer(s.mcp.quick_stop().await)
}

async fn oauth_answer(State(s): State<McpState>, m: Method, h: HeaderMap, b: Bytes) -> Response {
    guarded!(s, m, h);
    match serde_json::from_slice::<Value>(&b) {
        Ok(v @ Value::Object(_)) => answer(s.mcp.oauth_answer(&v).await),
        _ => fail(StatusCode::BAD_REQUEST, "expected a JSON object"),
    }
}

async fn oauth_act(State(s): State<McpState>, m: Method, h: HeaderMap, b: Bytes) -> Response {
    guarded!(s, m, h);
    match serde_json::from_slice::<Value>(&b) {
        Ok(v @ Value::Object(_)) => answer(s.mcp.oauth_act(&v).await),
        _ => fail(StatusCode::BAD_REQUEST, "expected a JSON object"),
    }
}

async fn oauth_disconnect(
    State(s): State<McpState>,
    m: Method,
    h: HeaderMap,
    b: Bytes,
) -> Response {
    guarded!(s, m, h);
    match serde_json::from_slice::<Value>(&b) {
        Ok(v @ Value::Object(_)) => answer(s.mcp.oauth_disconnect(&v).await),
        _ => fail(StatusCode::BAD_REQUEST, "expected a JSON object"),
    }
}

async fn named_retry(State(s): State<McpState>, m: Method, h: HeaderMap) -> Response {
    guarded!(s, m, h);
    answer(s.mcp.named_retry().await)
}

/// The settings page's routes (none without the MCP service: the paths answer 404 as any unknown one).
pub fn routes(env: &Env, host: &str, mcp: Option<Arc<Mcp>>) -> Router<Original> {
    match mcp {
        Some(mcp) => router(McpState {
            mcp,
            guard: Guard::new(host, &home(env)),
        }),
        None => Router::new(),
    }
}

/// Another method on these paths: as the API answers it (after its guard: 401, else 405 with what they take).
pub(crate) async fn other_method(req: axum::extract::Request) -> Response {
    crate::original::missing(&req)
}

pub fn router(state: McpState) -> Router<Original> {
    Router::new()
        .route("/api/mcp", get(view).fallback(other_method))
        .route(
            "/api/mcp/settings",
            put(put_settings).fallback(other_method),
        )
        .route(
            "/api/mcp/token",
            get(token).post(new_token).fallback(other_method),
        )
        .route("/api/mcp/links", post(links_open).fallback(other_method))
        .route(
            "/api/mcp/quick/start",
            post(quick_start).fallback(other_method),
        )
        .route(
            "/api/mcp/quick/stop",
            post(quick_stop).fallback(other_method),
        )
        .route(
            "/api/mcp/named/retry",
            post(named_retry).fallback(other_method),
        )
        .route(
            "/api/mcp/oauth/answer",
            post(oauth_answer).fallback(other_method),
        )
        .route("/api/mcp/oauth/act", post(oauth_act).fallback(other_method))
        .route(
            "/api/mcp/oauth/disconnect",
            post(oauth_disconnect).fallback(other_method),
        )
        .with_state(state)
}

#[cfg(test)]
mod namespace_tests {
    use super::*;
    use fusion_config::namespaces::Space;
    use serde_json::json;

    fn spaces() -> Vec<Space> {
        ["default", "work"]
            .iter()
            .map(|id| Space {
                id: (*id).into(),
                name: if *id == "work" {
                    "Work".into()
                } else {
                    "Home".into()
                },
                color: String::new(),
            })
            .collect()
    }

    #[test]
    fn the_namespace_an_mcp_call_picks() {
        let (p, a) = namespace_of(&json!({"query": "x", "namespace": "WORK"}), &spaces());
        assert_eq!(p.as_deref(), Some("work"));
        assert_eq!(a, json!({"query": "x"}));
        let (p, _) = namespace_of(&json!({"namespace": "All"}), &spaces());
        assert_eq!(p.as_deref(), Some("all"));
        let (p, a) = namespace_of(&json!({"id": "#work/42"}), &spaces());
        assert_eq!(p.as_deref(), Some("work"));
        assert_eq!(a, json!({"id": "42"}));
        // a path isn't a citation; nothing given is the open one
        let (p, a) = namespace_of(&json!({"query": "path:a/12"}), &spaces());
        assert_eq!(p, None);
        assert_eq!(a, json!({"query": "path:a/12"}));
    }
}
