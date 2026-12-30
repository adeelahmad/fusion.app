//! A Mattermost server's own API (`/api/v4`), as one account or one bot: REST, and the WebSocket that says a message
//! came. A token goes to the server it was given for and nowhere else: no redirect is followed. The server may be on a
//! private network: it's often somebody's own.

use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

use base64::Engine;
use fusion_crypt::door;
use reqwest::{Method, StatusCode, Url, header};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::protocol::Role;

/// The largest answer read into memory.
const MOST: usize = 64 << 20;
/// Messages asked for at once (the most the server gives).
pub const PAGE: usize = 200;
/// The most messages the server gives for "what changed since": more than this and some are missing.
pub const SINCE: usize = 1000;

/// What went wrong.
#[derive(Clone, Debug, PartialEq)]
pub struct ApiError {
    /// The server's status, or 0 when it wasn't reached.
    pub status: u16,
    /// Mattermost's own name for it (`api.user.login.…`).
    pub id: String,
    pub said: String,
}

impl ApiError {
    fn new(status: u16, said: impl Into<String>) -> ApiError {
        ApiError {
            status,
            id: String::new(),
            said: said.into(),
        }
    }

    /// The token isn't taken (any more).
    pub fn refused(&self) -> bool {
        self.status == 401
    }

    /// Trying again won't help.
    pub fn for_good(&self) -> bool {
        matches!(self.status, 400 | 403 | 404 | 410 | 413 | 501)
    }
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.said)
    }
}

pub type Result<T> = std::result::Result<T, ApiError>;

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct User {
    pub id: String,
    pub username: String,
    pub first_name: String,
    pub last_name: String,
    pub nickname: String,
    pub email: String,
    pub is_bot: bool,
}

impl User {
    /// The name they go by: first and last, else their nickname, else their username.
    pub fn name(&self) -> String {
        let full = format!("{} {}", self.first_name.trim(), self.last_name.trim());
        [full.trim(), self.nickname.trim(), self.username.trim()]
            .into_iter()
            .find(|n| !n.is_empty())
            .unwrap_or("Someone")
            .to_string()
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Channel {
    pub id: String,
    /// O (public), P (private), D (direct message), G (group message).
    #[serde(rename = "type")]
    pub kind: String,
    pub display_name: String,
    /// A direct message's is its two people's ids: `a__b`.
    pub name: String,
    pub team_id: String,
    pub last_post_at: i64,
    pub delete_at: i64,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Team {
    pub id: String,
    pub display_name: String,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct FileInfo {
    pub id: String,
    pub name: String,
    pub size: u64,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Metadata {
    pub files: Option<Vec<FileInfo>>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Post {
    pub id: String,
    pub create_at: i64,
    pub update_at: i64,
    pub delete_at: i64,
    pub user_id: String,
    pub channel_id: String,
    pub root_id: String,
    /// Set on the copy an edit leaves behind.
    pub original_id: String,
    pub message: String,
    /// "" for a person's message, `system_…` for the server's own.
    #[serde(rename = "type")]
    pub kind: String,
    pub props: Value,
    pub file_ids: Option<Vec<String>>,
    pub metadata: Metadata,
}

impl Post {
    /// A program wrote it: a webhook or a bot.
    pub fn by_program(&self) -> bool {
        ["from_webhook", "from_bot", "from_plugin"]
            .iter()
            .any(|k| self.props[*k] == "true" || self.props[*k] == true)
    }

    /// Somebody's (or a program's) message, not the server's own line or an edit's old copy.
    pub fn is_message(&self) -> bool {
        self.original_id.is_empty()
            && (self.kind.is_empty()
                || self.kind == "slack_attachment"
                || self.kind == "me"
                || self.kind.starts_with("custom_"))
    }
}

/// Messages, in the server's order (newest first).
#[derive(Default, Deserialize)]
#[serde(default)]
struct Posts {
    order: Vec<String>,
    posts: HashMap<String, Post>,
}

impl Posts {
    fn list(mut self) -> Vec<Post> {
        self.order
            .iter()
            .filter_map(|id| self.posts.remove(id))
            .collect()
    }
}

pub type Socket = WebSocketStream<reqwest::Upgraded>;

#[derive(Clone)]
pub struct Client {
    /// Without a slash at its end.
    base: String,
    token: String,
    http: reqwest::Client,
}

fn http() -> std::result::Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .user_agent("Fusion")
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(15))
        // (a WebSocket is asked for over HTTP/1.1)
        .http1_only()
        .build()
        .map_err(|e| format!("an HTTP client: {e}"))
}

/// The addresses a typed one may mean: as it is (a server may live in a folder), then its host alone (a channel's own
/// address was pasted).
fn meant(typed: &str) -> std::result::Result<Vec<String>, String> {
    let t = typed.trim().trim_end_matches('/');
    let t = t.strip_prefix("mattermost://").unwrap_or(t);
    let full = if t.contains("://") {
        t.to_string()
    } else {
        format!("https://{t}")
    };
    let bad = || format!("“{typed}” isn't a web address. It looks like https://chat.example.com");
    let mut u = Url::parse(&full).map_err(|_| bad())?;
    if !matches!(u.scheme(), "https" | "http") || u.host_str().is_none_or(str::is_empty) {
        return Err(bad());
    }
    if !u.username().is_empty() || u.password().is_some() {
        return Err("Leave the name and password out of the address.".into());
    }
    u.set_query(None);
    u.set_fragment(None);
    let whole = u.as_str().trim_end_matches('/').to_string();
    u.set_path("");
    let host = u.as_str().trim_end_matches('/').to_string();
    Ok(if whole == host {
        vec![host]
    } else {
        vec![whole, host]
    })
}

/// The server at a typed address.
pub async fn find(typed: &str) -> std::result::Result<String, String> {
    let http = http()?;
    let mut why = String::new();
    for base in meant(typed)? {
        let got = http
            .get(format!("{base}/api/v4/system/ping"))
            .timeout(Duration::from_secs(20))
            .send()
            .await;
        match got {
            Ok(r) if r.status().is_redirection() => {
                let to = r
                    .headers()
                    .get(header::LOCATION)
                    .and_then(|l| l.to_str().ok())
                    .and_then(|l| r.url().join(l).ok())
                    .map(|l| {
                        l.as_str()
                            .trim_end_matches("/api/v4/system/ping")
                            .to_string()
                    });
                why = match to {
                    Some(to) => format!("{base} sends its visitors on to {to}: use that address."),
                    None => format!("{base} sends its visitors somewhere else."),
                };
            }
            Ok(r) => {
                let status = r.status();
                let is_ours = read(r)
                    .await
                    .ok()
                    .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
                    .is_some_and(|v| v["status"].is_string());
                if status.is_success() && is_ours {
                    return Ok(base);
                }
                why = format!("There's no Mattermost server at {base}.");
            }
            Err(e) => why = format!("{base} can't be reached ({}).", told(&e)),
        }
    }
    Err(why)
}

/// A connection's error in words, without its address.
fn told(e: &reqwest::Error) -> String {
    use std::error::Error;
    if e.is_timeout() {
        return "it took too long to answer".into();
    }
    let mut deepest: &dyn Error = e;
    while let Some(s) = deepest.source() {
        deepest = s;
    }
    if std::ptr::eq(
        deepest as *const dyn Error as *const (),
        e as *const _ as *const (),
    ) {
        return "no connection".into();
    }
    deepest.to_string()
}

async fn read(mut r: reqwest::Response) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    while let Some(c) = r
        .chunk()
        .await
        .map_err(|e| ApiError::new(0, format!("the answer was cut off: {}", told(&e))))?
    {
        if out.len() + c.len() > MOST {
            return Err(ApiError::new(0, "the server's answer is too large"));
        }
        out.extend_from_slice(&c);
    }
    Ok(out)
}

/// Signs in with a name and a password: the session's token and who it is. Neither is kept here.
pub async fn sign_in(
    base: &str,
    login: &str,
    password: &str,
    code: &str,
) -> Result<(String, User)> {
    let c = Client::new(base, "")?;
    let r = c
        .send(
            c.http
                .post(c.at("/users/login"))
                .json(&json!({"login_id": login, "password": password, "token": code})),
        )
        .await
        .map_err(|mut e| {
            if e.id.contains("mfa") {
                e.said = if code.is_empty() {
                    "This account asks for a code too: type the one your authenticator app shows."
                        .into()
                } else {
                    "That code isn't right (or it has run out): type the new one.".into()
                };
            } else if e.status == 401 {
                e.said = "The name or the password isn't right.".into();
            }
            e
        })?;
    let token = r
        .headers()
        .get("Token")
        .and_then(|t| t.to_str().ok())
        .unwrap_or_default()
        .to_string();
    let user = parsed(&read(r).await?)?;
    if token.is_empty() {
        return Err(ApiError::new(0, "the server signed in without a token"));
    }
    Ok((token, user))
}

fn parsed<T: for<'a> Deserialize<'a>>(b: &[u8]) -> Result<T> {
    serde_json::from_slice(b)
        .map_err(|e| ApiError::new(0, format!("the server's answer doesn't read: {e}")))
}

/// Part of an address: only what an id or a username is made of.
fn part(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        .collect()
}

impl Client {
    pub fn new(base: &str, token: &str) -> Result<Client> {
        Ok(Client {
            base: base.trim_end_matches('/').to_string(),
            token: token.trim().to_string(),
            http: http().map_err(|e| ApiError::new(0, e))?,
        })
    }

    fn at(&self, path: &str) -> String {
        format!("{}/api/v4{path}", self.base)
    }

    /// Sends it, waiting when the server says it's asked too much. An answer that isn't a success is an error.
    async fn send(&self, req: reqwest::RequestBuilder) -> Result<reqwest::Response> {
        let mut tries = 0;
        loop {
            let mut one = req
                .try_clone()
                .ok_or_else(|| ApiError::new(0, "this can't be sent twice"))?;
            if !self.token.is_empty() {
                one = one.bearer_auth(&self.token);
            }
            let r = one.send().await.map_err(|e| {
                ApiError::new(0, format!("The server can't be reached ({}).", told(&e)))
            })?;
            let status = r.status();
            if status.is_success() {
                return Ok(r);
            }
            if status == StatusCode::TOO_MANY_REQUESTS && tries < 5 {
                let secs = ["Retry-After", "X-Ratelimit-Reset"]
                    .iter()
                    .find_map(|h| r.headers().get(*h)?.to_str().ok()?.parse::<u64>().ok())
                    .unwrap_or(1);
                tries += 1;
                tokio::time::sleep(Duration::from_secs(secs.clamp(1, 60))).await;
                continue;
            }
            let code = status.as_u16();
            let v: Value = read(r)
                .await
                .ok()
                .and_then(|b| serde_json::from_slice(&b).ok())
                .unwrap_or_default();
            let said = v["message"].as_str().map(str::trim).unwrap_or_default();
            return Err(ApiError {
                status: code,
                id: v["id"].as_str().unwrap_or_default().to_string(),
                said: match code {
                    401 => "The server doesn't take this token (any more).".into(),
                    _ if said.is_empty() => format!("The server answered {status}."),
                    _ => said.chars().take(300).collect(),
                },
            });
        }
    }

    async fn call<T: for<'a> Deserialize<'a>>(
        &self,
        method: Method,
        path: &str,
        query: &[(&str, String)],
        body: Option<&Value>,
    ) -> Result<T> {
        let mut req = self
            .http
            .request(method, self.at(path))
            .query(query)
            .timeout(Duration::from_secs(60));
        if let Some(b) = body {
            req = req.json(b);
        }
        parsed(&read(self.send(req).await?).await?)
    }

    async fn get<T: for<'a> Deserialize<'a>>(&self, path: &str) -> Result<T> {
        self.call(Method::GET, path, &[], None).await
    }

    pub async fn me(&self) -> Result<User> {
        self.get("/users/me").await
    }

    /// Ends the session (one made with a password).
    pub async fn sign_out(&self) -> Result<()> {
        self.call::<Value>(Method::POST, "/users/logout", &[], None)
            .await
            .map(|_| ())
    }

    pub async fn teams(&self) -> Result<Vec<Team>> {
        self.get("/users/me/teams").await
    }

    /// Every channel this account or bot is in.
    pub async fn channels(&self) -> Result<Vec<Channel>> {
        let all: Vec<Channel> = match self.get("/users/me/channels").await {
            // (servers before 6.1 give them a team at a time)
            Err(ApiError { status: 404, .. }) => {
                let mut all: Vec<Channel> = Vec::new();
                for t in self.teams().await? {
                    let some: Vec<Channel> = self
                        .get(&format!("/users/me/teams/{}/channels", part(&t.id)))
                        .await?;
                    for c in some {
                        if !all.iter().any(|x| x.id == c.id) {
                            all.push(c);
                        }
                    }
                }
                all
            }
            got => got?,
        };
        Ok(all.into_iter().filter(|c| c.delete_at == 0).collect())
    }

    pub async fn users(&self, ids: &[String]) -> Result<Vec<User>> {
        let mut out = Vec::new();
        for some in ids.chunks(100) {
            let mut got: Vec<User> = self
                .call(Method::POST, "/users/ids", &[], Some(&json!(some)))
                .await?;
            out.append(&mut got);
        }
        Ok(out)
    }

    pub async fn user_called(&self, username: &str) -> Result<User> {
        self.get(&format!("/users/username/{}", part(username)))
            .await
    }

    async fn posts(&self, channel: &str, query: &[(&str, String)]) -> Result<Vec<Post>> {
        let p: Posts = self
            .call(
                Method::GET,
                &format!("/channels/{}/posts", part(channel)),
                query,
                None,
            )
            .await?;
        Ok(p.list())
    }

    /// The channel's newest messages, or the ones just before a message, newest first.
    pub async fn page(&self, channel: &str, before: Option<&str>) -> Result<Vec<Post>> {
        let mut q = vec![("per_page", PAGE.to_string())];
        if let Some(b) = before {
            q.push(("before", b.to_string()));
        }
        self.posts(channel, &q).await
    }

    /// Everything that came, changed or was deleted (`delete_at`) after `ms`; at most [`SINCE`].
    pub async fn since(&self, channel: &str, ms: i64) -> Result<Vec<Post>> {
        self.posts(channel, &[("since", ms.to_string())]).await
    }

    /// A message's file, written to `to` (`lock`: locked when Fusion's own files are); its size. An error past `most`
    /// bytes.
    pub async fn file(&self, id: &str, to: &Path, most: u64, lock: bool) -> Result<u64> {
        use std::io::Write;
        let mut r = self
            .send(
                self.http
                    .get(self.at(&format!("/files/{}", part(id))))
                    .timeout(Duration::from_secs(3600)),
            )
            .await?;
        let io = |e: std::io::Error| ApiError::new(0, format!("{}: {e}", to.display()));
        let mut f = if lock {
            door::create(to).map_err(io)?
        } else {
            door::Making::Plain(std::io::BufWriter::new(
                std::fs::File::create(to).map_err(io)?,
            ))
        };
        let mut n = 0;
        while let Some(c) = r
            .chunk()
            .await
            .map_err(|e| ApiError::new(0, format!("the file was cut off: {}", told(&e))))?
        {
            n += c.len() as u64;
            if n > most {
                return Err(ApiError::new(413, "the file is too large"));
            }
            f.write_all(&c).map_err(io)?;
        }
        f.finish().map_err(io)?;
        std::fs::File::options()
            .write(true)
            .open(to)
            .and_then(|f| f.sync_all())
            .map_err(io)?;
        Ok(n)
    }

    /// Posts a message (in the thread of `root`, if any).
    pub async fn post(&self, channel: &str, root: &str, text: &str) -> Result<()> {
        self.call::<Value>(
            Method::POST,
            "/posts",
            &[],
            Some(&json!({"channel_id": channel, "root_id": root, "message": text})),
        )
        .await
        .map(|_| ())
    }

    /// Says it's typing.
    pub async fn typing(&self, me: &str, channel: &str, root: &str) -> Result<()> {
        self.call::<Value>(
            Method::POST,
            &format!("/users/{}/typing", part(me)),
            &[],
            Some(&json!({"channel_id": channel, "parent_id": root})),
        )
        .await
        .map(|_| ())
    }

    /// The server's events as they happen.
    pub async fn socket(&self) -> Result<Socket> {
        let mut key = [0u8; 16];
        getrandom::fill(&mut key).map_err(|e| ApiError::new(0, format!("no random bytes: {e}")))?;
        let r = tokio::time::timeout(
            Duration::from_secs(30),
            self.http
                .get(self.at("/websocket"))
                .bearer_auth(&self.token)
                .header(header::CONNECTION, "Upgrade")
                .header(header::UPGRADE, "websocket")
                .header(header::SEC_WEBSOCKET_VERSION, "13")
                .header(
                    header::SEC_WEBSOCKET_KEY,
                    base64::engine::general_purpose::STANDARD.encode(key),
                )
                .send(),
        )
        .await
        .map_err(|_| ApiError::new(0, "the server took too long to answer"))?
        .map_err(|e| ApiError::new(0, told(&e)))?;
        if r.status() != StatusCode::SWITCHING_PROTOCOLS {
            return Err(ApiError::new(
                r.status().as_u16(),
                format!("the server gives no live connection ({})", r.status()),
            ));
        }
        let up = r.upgrade().await.map_err(|e| ApiError::new(0, told(&e)))?;
        Ok(WebSocketStream::from_raw_socket(up, Role::Client, None).await)
    }

    /// The first thing said on a socket, for a proxy that took the header off.
    pub fn hello(&self) -> String {
        json!({"seq": 1, "action": "authentication_challenge", "data": {"token": self.token}})
            .to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_typed_address() {
        assert_eq!(
            meant("chat.example.com/").unwrap(),
            ["https://chat.example.com"]
        );
        assert_eq!(
            meant("http://10.0.0.5:8065").unwrap(),
            ["http://10.0.0.5:8065"]
        );
        assert_eq!(
            meant("https://a.example/team/channels/town-square?x=1").unwrap(),
            [
                "https://a.example/team/channels/town-square",
                "https://a.example"
            ]
        );
        for bad in ["", "ftp://a.example", "https://me:pw@a.example", "a b"] {
            assert!(meant(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn names_and_kinds_of_message() {
        let u = |f: &str, l: &str, n: &str| User {
            username: "ada".into(),
            first_name: f.into(),
            last_name: l.into(),
            nickname: n.into(),
            ..User::default()
        };
        assert_eq!(u("Ada", "Lovelace", "Countess").name(), "Ada Lovelace");
        assert_eq!(u("", "", "Countess").name(), "Countess");
        assert_eq!(u("", "", "").name(), "ada");
        let p = |kind: &str, props: Value| Post {
            kind: kind.into(),
            props,
            ..Post::default()
        };
        assert!(p("", json!({})).is_message() && !p("system_join_channel", json!({})).is_message());
        assert!(p("", json!({"from_webhook": "true"})).by_program());
        assert!(!p("", Value::Null).by_program());
        assert_eq!(part("../a/b?c"), "..abc");
    }
}
