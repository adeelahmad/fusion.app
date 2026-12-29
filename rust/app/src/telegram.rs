//! The Telegram bot (rust/telegram, fusion-telegram), run with the API: the notifications' alerts (through
//! `fusion_reads::notify::add_forward`, registered as it starts), questions to Ask through the API itself, and its
//! settings page's routes, /api/telegram/..., behind the app's own guard (signed in, X-Pytts on changes, this
//! machine's Host). The bot opens no port: it asks Telegram for its messages (long polling).

use std::path::PathBuf;
use std::sync::Arc;

use axum::Router;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use fusion_config::Env;
use fusion_reads::notify::{Forward, Forwarded};
use fusion_telegram::{Alert, Telegram};
use pycompat::Py;
use serde_json::Value;

use crate::guard::{Guard, fail};
use crate::mcp::{SecretsYml, answer, ok};
use crate::original::Original;

#[derive(Clone)]
pub struct TelegramState {
    pub telegram: Arc<Telegram>,
    pub guard: Guard,
}

fn home(env: &Env) -> PathBuf {
    PathBuf::from(
        fusion_config::settings::Paths::from_env(env)
            .home
            .to_string(),
    )
}

/// The bot's token in secrets.yml, kept as the MCP server keeps its tokens (beside the AI key, readable by the
/// owner only).
impl fusion_telegram::settings::SecretStore for SecretsYml {
    fn get(&self, name: &str) -> Result<String, String> {
        fusion_mcp::settings::SecretStore::get(self, name)
    }

    fn set(&self, values: &[(&str, &str)]) -> Result<(), String> {
        fusion_mcp::settings::SecretStore::set(self, values)
    }
}

/// The bot for this API (listening at `host`:`port`; `env`: the units' environment, so its home is the API's),
/// started as its settings say, and told of every notification from now on. None when it can't be made (said on
/// stderr): the API runs without it.
pub async fn start(env: &Env, host: &str, port: u16) -> Option<Arc<Telegram>> {
    let setup = fusion_telegram::Setup {
        home: home(env),
        secrets: Arc::new(SecretsYml(fusion_config::settings::Paths::from_env(env))),
        api_base: fusion_telegram::app_api::base_for(host, port),
        // a stand-in Bot API, for tests
        telegram_api: env
            .non_empty("PYTTS_TELEGRAM_API")
            .unwrap_or(fusion_telegram::bot::DEFAULT_API)
            .to_string(),
        hostname: fusion_nodes::nodes::hostname(),
        log: Arc::new(|m: &str| fusion_reads::logs::info(m)),
        timing: fusion_telegram::Timing::default(),
    };
    match Telegram::new(setup) {
        Ok(telegram) => {
            fusion_reads::notify::add_forward(forward(&telegram));
            fusion_steps::approve::set_messenger(Arc::new(Approvals(Arc::downgrade(&telegram))));
            telegram.start().await;
            Some(telegram)
        }
        Err(e) => {
            eprintln!("fusion: the Telegram bot isn't available ({e})");
            None
        }
    }
}

/// The notifications' hook: each one made or grown goes to the bot, which only queues it.
pub fn forward(telegram: &Arc<Telegram>) -> Forward {
    let bot = Arc::downgrade(telegram);
    Box::new(move |f: &Forwarded<'_>| {
        // an approval request goes to Telegram on its own, with its buttons (`Approvals`)
        if matches!(f.note, Py::Dict(d) if d.get_str("kind") == Some(&Py::Str("approval".into()))) {
            return;
        }
        if let Some(bot) = bot.upgrade() {
            bot.alert(alert_of(f));
        }
    })
}

/// Approval requests (`flow.approve`) sent to the owner's chat with Approve and Reject buttons; the message says how
/// each was decided once it is.
struct Approvals(std::sync::Weak<Telegram>);

impl fusion_steps::approve::Messenger for Approvals {
    fn ask(&self, a: &fusion_steps::approve::Approval) {
        if let Some(bot) = self.0.upgrade() {
            bot.ask_approval(a.id, &a.title, &approval_body(a));
        }
    }

    fn settled(&self, a: &fusion_steps::approve::Approval) {
        if let Some(bot) = self.0.upgrade() {
            bot.settle_approval(a.id, &outcome(a));
        }
    }
}

/// What a request's Telegram message says under the question.
fn approval_body(a: &fusion_steps::approve::Approval) -> String {
    let mut lines = Vec::new();
    if !a.message.trim().is_empty() {
        lines.push(a.message.trim().to_string());
    }
    let mut on = format!("Flow: {}", a.flow);
    if let Some(name) = &a.resource_name {
        on.push_str(&format!(" · File: {name}"));
    }
    lines.push(on);
    if a.people > 1 {
        lines.push(format!("{} people must approve.", a.people));
    }
    if let Some(d) = a.deadline {
        let mins = ((d - a.created) / 60.0).round().max(1.0);
        lines.push(format!(
            "No answer in {mins:.0} min: {}.",
            if a.on_timeout_approve {
                "approved"
            } else {
                "rejected"
            }
        ));
    }
    lines.join("\n")
}

/// How a request was decided, in a line.
fn outcome(a: &fusion_steps::approve::Approval) -> String {
    use fusion_steps::approve::State;
    let by = a.answered_by.as_deref().unwrap_or("someone");
    match a.state {
        State::Approved if by == "timeout" => "Approved: nobody answered in time".to_string(),
        State::Rejected if by == "timeout" => "Rejected: nobody answered in time".to_string(),
        State::Approved => format!("Approved by {by}"),
        State::Rejected => format!("Rejected by {by}"),
        State::Withdrawn => "Withdrawn: the run ended first".to_string(),
        State::Pending => "Waiting".to_string(),
    }
}

/// A notification as the bot takes it: its id, title and body, and how it was made.
fn alert_of(f: &Forwarded<'_>) -> Alert {
    let field = |k: &str| match f.note {
        Py::Dict(d) => d.get_str(k).cloned().unwrap_or(Py::None),
        _ => Py::None,
    };
    let text = |k: &str| match field(k) {
        Py::None => String::new(),
        Py::Str(t) => t,
        other => other.to_str(),
    };
    Alert {
        id: fusion_reads::py::py_int(&field("id")).unwrap_or(0),
        title: text("title"),
        body: text("body"),
        fresh: f.fresh,
        popup: f.popup,
        listed: f.listed,
    }
}

fn guarded(s: &TelegramState, m: &Method, h: &HeaderMap) -> Option<Response> {
    s.guard.check(m, h).err().map(IntoResponse::into_response)
}

async fn view(State(s): State<TelegramState>, m: Method, h: HeaderMap) -> Response {
    if let Some(denied) = guarded(&s, &m, &h) {
        return denied;
    }
    ok(s.telegram.view())
}

async fn set(State(s): State<TelegramState>, m: Method, h: HeaderMap, b: Bytes) -> Response {
    if let Some(denied) = guarded(&s, &m, &h) {
        return denied;
    }
    match serde_json::from_slice::<Value>(&b) {
        Ok(v @ Value::Object(_)) => answer(s.telegram.set(&v).await),
        _ => fail(StatusCode::BAD_REQUEST, "expected a JSON object"),
    }
}

async fn pair(State(s): State<TelegramState>, m: Method, h: HeaderMap) -> Response {
    if let Some(denied) = guarded(&s, &m, &h) {
        return denied;
    }
    answer(s.telegram.pair())
}

async fn test(State(s): State<TelegramState>, m: Method, h: HeaderMap) -> Response {
    if let Some(denied) = guarded(&s, &m, &h) {
        return denied;
    }
    answer(s.telegram.test().await)
}

async fn unlink(State(s): State<TelegramState>, m: Method, h: HeaderMap) -> Response {
    if let Some(denied) = guarded(&s, &m, &h) {
        return denied;
    }
    answer(s.telegram.unlink())
}

async fn forget_token(State(s): State<TelegramState>, m: Method, h: HeaderMap) -> Response {
    if let Some(denied) = guarded(&s, &m, &h) {
        return denied;
    }
    answer(s.telegram.forget_token().await)
}

/// Another method on these paths: as the API answers it (after its guard: 401, else 405 with what they take).
async fn other_method(req: axum::extract::Request) -> Response {
    crate::original::missing(&req)
}

/// The settings page's routes (none without the bot: the paths answer 404 as any unknown one).
pub fn routes(env: &Env, host: &str, telegram: Option<Arc<Telegram>>) -> Router<Original> {
    match telegram {
        Some(telegram) => router(TelegramState {
            telegram,
            guard: Guard::new(host, &home(env)),
        }),
        None => Router::new(),
    }
}

pub fn router(state: TelegramState) -> Router<Original> {
    Router::new()
        .route("/api/telegram", get(view).post(set).fallback(other_method))
        .route("/api/telegram/pair", post(pair).fallback(other_method))
        .route("/api/telegram/test", post(test).fallback(other_method))
        .route("/api/telegram/unlink", post(unlink).fallback(other_method))
        .route(
            "/api/telegram/token",
            delete(forget_token).fallback(other_method),
        )
        .with_state(state)
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    use axum::extract::Path;
    use fusion_telegram::settings::{MemorySecrets, SecretStore, TOKEN};
    use serde_json::json;

    use super::*;

    #[derive(Default)]
    struct Seen(Mutex<Vec<(String, Value)>>);

    /// Telegram's Bot API, as far as the bot asks it here.
    async fn bot_api(
        State(seen): State<Arc<Seen>>,
        Path((_bot, method)): Path<(String, String)>,
        body: Bytes,
    ) -> String {
        let body: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
        seen.0.lock().unwrap().push((method.clone(), body));
        let result = match method.as_str() {
            "getMe" => {
                json!({"id": 1, "is_bot": true, "first_name": "pytts", "username": "pytts_test_bot"})
            }
            "getUpdates" => {
                tokio::time::sleep(Duration::from_millis(200)).await;
                json!([])
            }
            "sendMessage" => json!({"message_id": 7}),
            _ => json!(true),
        };
        json!({"ok": true, "result": result}).to_string()
    }

    /// The notifier's hook to the bot, end to end: a recording that fails to transcribe, told as the notifications'
    /// look tells it, with notify.json's and telegram.json's defaults (a pop-up; pop-ups are sent), is a message
    /// in the linked chat.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_failed_recording_reaches_the_bot_with_default_settings() {
        let seen = Arc::new(Seen::default());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let api = Router::new()
            .route("/{bot}/{method}", post(bot_api))
            .with_state(seen.clone());
        tokio::spawn(async move {
            let _ = axum::serve(listener, api).await;
        });
        // (a fresh name each run: a folder left by another run, or another user, under the same pid is never reused)
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos());
        let home = std::env::temp_dir().join(format!(
            "pytts-app-telegram-{}-{nanos:09}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        // linked to chat 42; the rest as it comes
        std::fs::write(
            home.join("telegram.json"),
            r#"{"chat": {"id": 42, "first_name": "Owner"}}"#,
        )
        .unwrap();
        let secrets = Arc::new(MemorySecrets::default());
        secrets
            .set(&[(TOKEN, "1:AAFakeTokenForTheAppsOwnTest_0123")])
            .unwrap();
        let telegram = Telegram::new(fusion_telegram::Setup {
            home: home.clone(),
            secrets,
            api_base: "http://127.0.0.1:9".into(),
            telegram_api: url,
            hostname: "testhost".into(),
            log: Arc::new(|_: &str| {}),
            timing: fusion_telegram::Timing::default(),
        })
        .unwrap();
        telegram.start().await;
        fusion_reads::notify::add_forward(forward(&telegram));

        let notifier = fusion_reads::notify::Notifier::open(&home, Box::new(|_| {})).unwrap();
        let s = |t: &str| Py::Str(t.to_string());
        let mut data = pycompat::Dict::new();
        data.insert(s("names"), Py::List(vec![s("call")]));
        data.insert(s("folder"), s("/rec/"));
        data.insert(s("where"), s("rec"));
        data.insert(s("why"), s("ffmpeg: <no audio> & no video"));
        let at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs_f64();
        let note = notifier
            .tell_failed("5", data, "/rec/", vec![Some("/rec/call.m4a".into())], at)
            .unwrap();
        assert!(matches!(&note, Py::Dict(d) if d.get_str("popup") == Some(&Py::Bool(true))));

        let end = Instant::now() + Duration::from_secs(10);
        let sent = loop {
            let found = seen
                .0
                .lock()
                .unwrap()
                .iter()
                .find(|(m, _)| m == "sendMessage")
                .map(|(_, b)| b.clone());
            if let Some(b) = found {
                break b;
            }
            assert!(
                Instant::now() < end,
                "no message reached the bot: {:?}",
                seen.0.lock().unwrap()
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        };
        assert_eq!(sent["chat_id"], 42);
        assert_eq!(sent["parse_mode"], "HTML");
        assert_eq!(
            sent["text"],
            "<b>call failed to transcribe</b>\nffmpeg: &lt;no audio&gt; &amp; no video"
        );
        telegram.stop().await;
        let _ = std::fs::remove_dir_all(&home);
    }
}
