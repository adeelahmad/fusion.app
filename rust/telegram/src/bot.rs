//! The Telegram Bot API (https://core.telegram.org/bots/api): the few methods the bot uses, each a JSON POST to
//! `<base>/bot<token>/<method>`. The token is in every address, so nothing said here carries one: reqwest's
//! errors are taken without their URL, and every text goes through `mask`.

use std::time::Duration;

use serde::Deserialize;
use serde_json::{Value, json};

use crate::settings::mask;

/// Where the Bot API answers unless PYTTS_TELEGRAM_API says otherwise.
pub const DEFAULT_API: &str = "https://api.telegram.org";

/// A user or a bot, as getMe and messages give them.
#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct User {
    pub id: i64,
    #[serde(default)]
    pub is_bot: bool,
    #[serde(default)]
    pub first_name: String,
    #[serde(default)]
    pub username: Option<String>,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct Chat {
    pub id: i64,
    /// private, group, supergroup or channel
    #[serde(rename = "type", default)]
    pub kind: String,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct Message {
    pub message_id: i64,
    #[serde(default)]
    pub from: Option<User>,
    pub chat: Chat,
    #[serde(default)]
    pub text: Option<String>,
}

/// A press of one of a message's buttons (an approval's Approve or Reject).
#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct CallbackQuery {
    pub id: String,
    pub from: User,
    /// The message the button was on (None: too old for Telegram to say).
    #[serde(default)]
    pub message: Option<Message>,
    /// What the button carries (`ap:<id>:y`).
    #[serde(default)]
    pub data: Option<String>,
}

/// One of getUpdates' updates (messages and button presses are asked for).
#[derive(Debug, Clone, PartialEq)]
pub struct Update {
    pub update_id: i64,
    /// None: something else, or a message that didn't read.
    pub message: Option<Message>,
    /// A button pressed.
    pub callback: Option<CallbackQuery>,
}

/// Why a call didn't work.
#[derive(Debug, Clone, PartialEq)]
pub struct BotError {
    /// Telegram's error code (its HTTP status); 0: no answer at all.
    pub status: u16,
    /// Telegram's description, or why there was no answer (never the token).
    pub text: String,
    /// With 429: how many seconds to wait.
    pub retry_after: Option<u64>,
}

impl BotError {
    /// The token isn't taken (any more): 401, or 404 for one that isn't a token at all.
    pub fn refused(&self) -> bool {
        matches!(self.status, 401 | 404)
    }

    /// Another program takes this bot's updates (getUpdates), or a webhook does.
    pub fn conflict(&self) -> bool {
        self.status == 409
    }

    pub fn too_many(&self) -> bool {
        self.status == 429
    }

    /// Telegram couldn't read the message's HTML (it can go as plain text instead).
    pub fn bad_html(&self) -> bool {
        self.status == 400 && self.text.contains("can't parse entities")
    }

    /// An edit that changes nothing.
    pub fn not_modified(&self) -> bool {
        self.status == 400 && self.text.contains("message is not modified")
    }
}

impl std::fmt::Display for BotError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.status == 0 {
            write!(f, "Telegram can't be reached: {}", self.text)
        } else {
            write!(f, "Telegram said: {}", self.text)
        }
    }
}

/// A bot: where the Bot API is and the bot's token. (No Debug: it would show the token.)
/// What leaves a message before it's sent: the numbers the owner keeps hidden (ADR-148). The app gives it as it starts.
pub static SCREEN: std::sync::OnceLock<fn(&str) -> Option<String>> = std::sync::OnceLock::new();

pub struct Bot {
    base: String,
    token: String,
    client: reqwest::Client,
}

/// reqwest's error and its causes, without the address (which holds the token).
fn plain(e: reqwest::Error, token: &str) -> String {
    let timeout = e.is_timeout();
    let e = e.without_url();
    let mut text = e.to_string();
    let mut source = std::error::Error::source(&e);
    while let Some(cause) = source {
        let said = cause.to_string();
        if !text.contains(&said) {
            text.push_str(": ");
            text.push_str(&said);
        }
        source = cause.source();
    }
    if timeout && !text.contains("timed out") {
        text.push_str(" (timed out)");
    }
    mask(&text, token)
}

impl Bot {
    pub fn new(base: &str, token: &str) -> Result<Bot, String> {
        let client = reqwest::Client::builder()
            .use_rustls_tls()
            .connect_timeout(Duration::from_secs(10))
            .build()
            .map_err(|e| format!("an HTTP client: {}", plain(e, token)))?;
        Ok(Bot {
            base: base.trim().trim_end_matches('/').to_string(),
            token: token.to_string(),
            client,
        })
    }

    pub fn token(&self) -> &str {
        &self.token
    }

    /// A method's answer (`result`), or why there's none.
    async fn call(&self, method: &str, body: &Value, wait: Duration) -> Result<Value, BotError> {
        let url = format!("{}/bot{}/{method}", self.base, self.token);
        let mut body = body.clone();
        if let (Some(f), Some(Value::String(t))) = (SCREEN.get(), body.get_mut("text"))
            && let Some(clean) = f(t)
        {
            *t = clean;
        }
        let answer = self
            .client
            .post(url)
            .json(&body)
            .timeout(wait)
            .send()
            .await
            .map_err(|e| BotError {
                status: 0,
                text: plain(e, &self.token),
                retry_after: None,
            })?;
        let status = answer.status();
        let text = answer.text().await.map_err(|e| BotError {
            status: 0,
            text: plain(e, &self.token),
            retry_after: None,
        })?;
        let mut v: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        if v.get("ok").and_then(Value::as_bool) == Some(true) {
            return Ok(v.get_mut("result").map(Value::take).unwrap_or(Value::Null));
        }
        let code = v
            .get("error_code")
            .and_then(Value::as_u64)
            .and_then(|c| u16::try_from(c).ok())
            .unwrap_or(status.as_u16());
        let said = v
            .get("description")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| {
                let short: String = text.chars().take(200).collect();
                if short.trim().is_empty() {
                    status.to_string()
                } else {
                    short
                }
            });
        Err(BotError {
            status: code,
            text: mask(&said, &self.token),
            retry_after: v.pointer("/parameters/retry_after").and_then(Value::as_u64),
        })
    }

    /// The bot itself (the token checked).
    pub async fn get_me(&self) -> Result<User, BotError> {
        let v = self
            .call("getMe", &json!({}), Duration::from_secs(30))
            .await?;
        serde_json::from_value(v).map_err(|e| BotError {
            status: 0,
            text: format!("getMe's answer didn't read: {e}"),
            retry_after: None,
        })
    }

    /// The messages since `offset` (those before it are confirmed, so Telegram forgets them), waiting up to
    /// `timeout` seconds for one when there are none (a long poll).
    pub async fn get_updates(
        &self,
        offset: Option<i64>,
        timeout: u64,
    ) -> Result<Vec<Update>, BotError> {
        let mut body =
            json!({"timeout": timeout, "allowed_updates": ["message", "callback_query"]});
        if let Some(o) = offset {
            body["offset"] = json!(o);
        }
        let v = self
            .call("getUpdates", &body, Duration::from_secs(timeout + 15))
            .await?;
        let Value::Array(list) = v else {
            return Ok(Vec::new());
        };
        Ok(list
            .into_iter()
            .filter_map(|mut u| {
                let update_id = u.get("update_id").and_then(Value::as_i64)?;
                let message = u
                    .get_mut("message")
                    .map(Value::take)
                    .and_then(|m| serde_json::from_value::<Message>(m).ok());
                let callback = u
                    .get_mut("callback_query")
                    .map(Value::take)
                    .and_then(|c| serde_json::from_value::<CallbackQuery>(c).ok());
                Some(Update {
                    update_id,
                    message,
                    callback,
                })
            })
            .collect())
    }

    /// A message (HTML, or plain text) to a chat, links without previews; its id.
    pub async fn send_message(&self, chat: i64, text: &str, html: bool) -> Result<i64, BotError> {
        let mut body =
            json!({"chat_id": chat, "text": text, "link_preview_options": {"is_disabled": true}});
        if html {
            body["parse_mode"] = json!("HTML");
        }
        let v = self
            .call("sendMessage", &body, Duration::from_secs(30))
            .await?;
        Ok(v.get("message_id").and_then(Value::as_i64).unwrap_or(0))
    }

    /// An HTML message with one row of buttons under it (`(label, data)`); its id.
    pub async fn send_buttons(
        &self,
        chat: i64,
        text: &str,
        html: bool,
        buttons: &[(&str, &str)],
    ) -> Result<i64, BotError> {
        let row: Vec<Value> = buttons
            .iter()
            .map(|(label, data)| json!({"text": label, "callback_data": data}))
            .collect();
        let mut body = json!({"chat_id": chat, "text": text, "link_preview_options": {"is_disabled": true},
                              "reply_markup": {"inline_keyboard": [row]}});
        if html {
            body["parse_mode"] = json!("HTML");
        }
        let v = self
            .call("sendMessage", &body, Duration::from_secs(30))
            .await?;
        Ok(v.get("message_id").and_then(Value::as_i64).unwrap_or(0))
    }

    /// A button press answered: Telegram stops its spinner and shows `text` briefly.
    pub async fn answer_callback(&self, id: &str, text: &str) -> Result<(), BotError> {
        self.call(
            "answerCallbackQuery",
            &json!({"callback_query_id": id, "text": text}),
            Duration::from_secs(15),
        )
        .await
        .map(|_| ())
    }

    /// A message sent before, its text replaced (and its buttons gone).
    pub async fn edit_message(
        &self,
        chat: i64,
        message: i64,
        text: &str,
        html: bool,
    ) -> Result<(), BotError> {
        let mut body = json!({"chat_id": chat, "message_id": message, "text": text,
                              "link_preview_options": {"is_disabled": true}});
        if html {
            body["parse_mode"] = json!("HTML");
        }
        self.call("editMessageText", &body, Duration::from_secs(30))
            .await
            .map(|_| ())
    }

    /// "typing…" in the chat (for about five seconds, or until a message is sent).
    pub async fn typing(&self, chat: i64) -> Result<(), BotError> {
        self.call(
            "sendChatAction",
            &json!({"chat_id": chat, "action": "typing"}),
            Duration::from_secs(15),
        )
        .await
        .map(|_| ())
    }

    /// The commands Telegram's menu offers.
    pub async fn set_commands(&self, commands: &[(&str, &str)]) -> Result<(), BotError> {
        let list: Vec<Value> = commands
            .iter()
            .map(|(c, d)| json!({"command": c, "description": d}))
            .collect();
        self.call(
            "setMyCommands",
            &json!({"commands": list}),
            Duration::from_secs(30),
        )
        .await
        .map(|_| ())
    }
}
