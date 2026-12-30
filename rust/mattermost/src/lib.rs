//! Mattermost (ADR-207): the channels somebody picks come into Fusion, and Fusion answers from Mattermost.
//!
//! - **Reading** ([`reading`]): a channel is a folder with a file for each day ([`days`]), in a folder Fusion watches,
//!   so what happens to a new document happens to these. Messages are asked for over REST, and a day's file is written
//!   again when its messages changed; nothing depends on having been connected when something was said.
//! - **Talking** ([`talking`]): a bot account answers its owner's direct messages, whoever else they let in, and (when
//!   they turn that on) a mention in a channel. Questions go through `/api/talk`, which only reads the library.
//!
//! A server is connected with the owner's own account (every channel they're in can be read), a bot (it answers, and
//! can read the channels it was added to), or both. Fusion calls the server; nothing calls Fusion.

#![deny(unsafe_code)]

pub mod client;
pub mod days;
pub mod reading;
pub mod settings;
pub mod talking;

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use fusion_chatapp::Strangers;
use fusion_chatapp::app_api::AppApi;
use fusion_chatapp::keep::{Pairing, SecretStore, now, pairing_code};
use serde::Serialize;
use serde_json::{Value, json};
use tokio::sync::Notify;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::client::{Channel, Client, User};
use crate::settings::{Chosen, FILE, FOLDER, Files, Person, STATE, Server, Servers, State, Whose};

/// The API's routes for the settings page.
pub const ROUTES: [&str; 8] = [
    "GET /api/mattermost",
    "POST /api/mattermost",
    "PATCH /api/mattermost/{id}",
    "DELETE /api/mattermost/{id}",
    "GET /api/mattermost/{id}/channels",
    "PUT /api/mattermost/{id}/channels",
    "POST /api/mattermost/{id}/check",
    "POST /api/mattermost/{id}/pair",
];

/// What the app does for it.
pub trait Host: Send + Sync {
    /// Fusion is paused: nothing is read meanwhile.
    fn paused(&self) -> bool;
    /// Whether `bytes` more fit within the storage limit, or why not.
    fn room(&self, bytes: u64) -> Result<(), String>;
    /// A file is written whole, so there's nothing to wait for before it's read (one that's gone is no matter).
    fn whole(&self, _file: &Path) {}
    /// Whether a file somebody sent is kept locked, when Fusion's own files are.
    fn locks(&self, _name: &str) -> bool {
        true
    }
    /// The folder is watched, and looked at now.
    fn take_in(&self, folder: &Path) -> Result<(), String>;
    /// What may go out: a document's hidden numbers hidden.
    fn screen(&self, text: &str) -> String;
}

/// How long things take (the tests make them short).
#[derive(Clone, Debug)]
pub struct Timing {
    /// Between looks at the channels.
    pub look: Duration,
    /// A channel is read once it has been quiet for this long...
    pub quiet: Duration,
    /// ...or this long after the last time.
    pub longest: Duration,
    /// Between looks for messages to the bot while the live connection is down.
    pub poll: Duration,
    /// The first wait after an error, and the longest.
    pub backoff: (Duration, Duration),
    pub typing: Duration,
    /// How long a question may take.
    pub answer: Duration,
    /// Between two replies to somebody who isn't let in.
    pub stranger: Duration,
    pub pairing: Duration,
}

impl Default for Timing {
    fn default() -> Timing {
        Timing {
            look: Duration::from_secs(5 * 60),
            quiet: Duration::from_secs(10 * 60),
            longest: Duration::from_secs(3600),
            poll: Duration::from_secs(10),
            backoff: (Duration::from_secs(2), Duration::from_secs(120)),
            typing: Duration::from_secs(4),
            answer: Duration::from_secs(30 * 60),
            stranger: Duration::from_secs(3600),
            pairing: Duration::from_secs(600),
        }
    }
}

pub type Log = Arc<dyn Fn(&str) + Send + Sync>;

pub struct Setup {
    pub home: PathBuf,
    pub secrets: Arc<dyn SecretStore>,
    /// Where the app's API answers (`fusion_chatapp::app_api::base_for`).
    pub api_base: String,
    /// This computer's name, for what the bot says of itself.
    pub hostname: String,
    pub host: Arc<dyn Host>,
    pub log: Log,
    pub timing: Timing,
}

/// What a server's work is doing, for the settings page.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Live {
    /// off, on, retrying, refused
    pub account: String,
    pub account_error: String,
    pub bot: String,
    pub bot_error: String,
    /// The channel being read.
    pub reading: Option<String>,
}

struct Run {
    stop: CancellationToken,
    tasks: Vec<JoinHandle<()>>,
    look: Arc<Notify>,
}

pub struct Mattermost {
    pub(crate) files: Files,
    pub(crate) api: AppApi,
    pub(crate) host: Arc<dyn Host>,
    pub(crate) hostname: String,
    log: Log,
    pub(crate) timing: Timing,
    /// The servers as saved; why the file didn't read, when it didn't (then nothing is changed in it).
    servers: Mutex<Result<Servers, String>>,
    state: Mutex<State>,
    pub(crate) live: Mutex<HashMap<String, Live>>,
    pub(crate) strangers: Strangers,
    runs: tokio::sync::Mutex<HashMap<String, Run>>,
}

pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

pub(crate) fn ms() -> i64 {
    (now() * 1000.0) as i64
}

fn person(u: &User) -> Person {
    Person {
        id: u.id.clone(),
        username: u.username.clone(),
        name: u.name(),
    }
}

fn text<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().map(str::trim).unwrap_or_default()
}

/// Who signed in, and what with: a token, or a name and password (then `true`: a session).
async fn account(url: &str, body: &Value) -> Result<Option<(String, Person, bool)>, String> {
    let (token, login) = (text(body, "token"), text(body, "login"));
    let (token, user, session) = if !token.is_empty() {
        let c = Client::new(url, token).map_err(|e| e.said)?;
        let u = c.me().await.map_err(|e| {
            if e.refused() {
                "The server doesn't take that token. Copy it again: it's the long “Access Token”, not the “Token ID”."
                    .into()
            } else {
                e.said
            }
        })?;
        (token.to_string(), u, false)
    } else if !login.is_empty() {
        // (a password may start or end with a space)
        let password = body["password"].as_str().unwrap_or_default();
        let (t, u) = client::sign_in(url, login, password, text(body, "code"))
            .await
            .map_err(|e| e.said)?;
        (t, u, true)
    } else {
        return Ok(None);
    };
    if user.is_bot {
        return Err(format!(
            "@{} is a bot: put its token under Bot, not under your own account.",
            user.username
        ));
    }
    Ok(Some((token, person(&user), session)))
}

async fn bot(url: &str, body: &Value) -> Result<Option<(String, Person)>, String> {
    let token = text(body, "bot_token");
    if token.is_empty() {
        return Ok(None);
    }
    let c = Client::new(url, token).map_err(|e| e.said)?;
    let u = c.me().await.map_err(|e| {
        if e.refused() {
            "The server doesn't take the bot's token. Copy it again from Integrations › Bot Accounts.".into()
        } else {
            e.said
        }
    })?;
    if !u.is_bot {
        return Err(format!(
            "That token is @{}'s own, not a bot's: Fusion would answer in their name. Make a bot under Integrations › Bot Accounts.",
            u.username
        ));
    }
    Ok(Some((token.to_string(), person(&u))))
}

impl Mattermost {
    pub fn new(setup: Setup) -> Result<Arc<Mattermost>, String> {
        let files = Files {
            home: setup.home.clone(),
            secrets: setup.secrets,
        };
        let api = AppApi::new(&setup.api_base, setup.home.join("web.token"))?;
        let servers = files.load::<Servers>(FILE);
        // (without it a channel is only read again: the same messages change nothing)
        let state = files.load::<State>(STATE).unwrap_or_default();
        Ok(Arc::new(Mattermost {
            files,
            api,
            host: setup.host,
            hostname: setup.hostname,
            log: setup.log,
            strangers: Strangers::new(setup.timing.stranger),
            timing: setup.timing,
            servers: Mutex::new(servers),
            state: Mutex::new(state),
            live: Mutex::new(HashMap::new()),
            runs: tokio::sync::Mutex::new(HashMap::new()),
        }))
    }

    pub async fn start(self: &Arc<Self>) {
        let ids: Vec<String> = match &*lock(&self.servers) {
            Ok(s) => s.servers.iter().map(|s| s.id.clone()).collect(),
            Err(e) => {
                self.say(e);
                return;
            }
        };
        for id in ids {
            self.apply(&id).await;
        }
    }

    pub async fn stop(&self) {
        let mut runs = self.runs.lock().await;
        for (_, r) in runs.drain() {
            end(r).await;
        }
    }

    pub(crate) fn say(&self, text: &str) {
        (self.log)(&format!("Mattermost: {text}"));
    }

    pub(crate) fn server(&self, id: &str) -> Result<Server, String> {
        lock(&self.servers)
            .as_ref()
            .map_err(Clone::clone)?
            .servers
            .iter()
            .find(|s| s.id == id)
            .cloned()
            .ok_or_else(|| "That server isn't connected any more.".into())
    }

    /// The servers changed by `f` and saved; as they were if they can't be.
    fn change<R>(&self, f: impl FnOnce(&mut Servers) -> Result<R, String>) -> Result<R, String> {
        let mut held = lock(&self.servers);
        let mut s = held.as_ref().map_err(Clone::clone)?.clone();
        let r = f(&mut s)?;
        self.files.save(FILE, &s)?;
        *held = Ok(s);
        Ok(r)
    }

    pub(crate) fn change_server<R>(
        &self,
        id: &str,
        f: impl FnOnce(&mut Server) -> Result<R, String>,
    ) -> Result<R, String> {
        self.change(|all| {
            f(all
                .servers
                .iter_mut()
                .find(|s| s.id == id)
                .ok_or("That server isn't connected any more.")?)
        })
    }

    pub(crate) fn with_state<R>(&self, f: impl FnOnce(&mut State) -> R) -> Result<R, String> {
        let mut held = lock(&self.state);
        let mut s = held.clone();
        let r = f(&mut s);
        if s != *held {
            self.files.save(STATE, &s)?;
            *held = s;
        }
        Ok(r)
    }

    pub(crate) fn set_live(&self, id: &str, f: impl FnOnce(&mut Live)) {
        f(lock(&self.live).entry(id.to_string()).or_default());
    }

    pub(crate) fn client(&self, s: &Server, whose: Whose) -> Result<Client, String> {
        let token = self.files.token(&s.id, whose)?;
        if token.is_empty() {
            return Err("Its token isn't here any more: connect it again.".into());
        }
        Client::new(&s.url, &token).map_err(|e| e.said)
    }

    // ------------------------------------------------------------------ the work

    /// The server's work stopped, and started as its settings say now.
    async fn apply(self: &Arc<Self>, id: &str) {
        let mut runs = self.runs.lock().await;
        if let Some(r) = runs.remove(id) {
            end(r).await;
        }
        let Ok(s) = self.server(id) else {
            lock(&self.live).remove(id);
            return;
        };
        self.set_live(id, |l| {
            *l = Live {
                account: "off".into(),
                bot: "off".into(),
                ..Live::default()
            }
        });
        if !s.on {
            return;
        }
        let (stop, look) = (CancellationToken::new(), Arc::new(Notify::new()));
        let mut tasks = vec![tokio::spawn(self.clone().read_on(
            id.to_string(),
            stop.clone(),
            look.clone(),
        ))];
        if s.bot.is_some() {
            tasks.push(tokio::spawn(
                self.clone().talk(id.to_string(), stop.clone()),
            ));
        }
        runs.insert(id.to_string(), Run { stop, tasks, look });
    }

    // ------------------------------------------------------------------ the settings page

    /// Everything the page shows; never a token.
    pub fn view(&self) -> Value {
        let folder = self.files.home.join(FOLDER);
        let held = lock(&self.servers);
        let servers = match &*held {
            Ok(s) => s,
            Err(e) => return json!({"servers": [], "folder": folder, "error": e}),
        };
        let state = lock(&self.state).clone();
        let live = lock(&self.live).clone();
        let list: Vec<Value> = servers
            .servers
            .iter()
            .map(|s| {
                let read = state.servers.get(&s.id).cloned().unwrap_or_default();
                let l = live.get(&s.id).cloned().unwrap_or_default();
                let channels: Vec<Value> = s
                    .channels
                    .iter()
                    .map(|c| {
                        let r = read.channels.get(&c.id).cloned().unwrap_or_default();
                        json!({"id": c.id, "name": c.name, "team": c.team, "kind": c.kind, "files": c.files, "from": c.from,
                               "bot": c.bot, "taken": r.taken, "last": r.last, "looked": r.looked,
                               "filling": r.upto.is_some() && !r.filled, "error": r.error})
                    })
                    .collect();
                let code = s.pairing.as_ref().filter(|p| now() < p.until);
                json!({"id": s.id, "url": s.url, "name": s.name, "on": s.on, "account": s.account, "session": s.session,
                       "bot": s.bot, "owner": s.owner, "allowed": s.allowed, "mentions": s.mentions, "pairing": code,
                       "channels": channels, "live": l, "open": s.url.starts_with("http://")})
            })
            .collect();
        json!({"servers": list, "folder": folder})
    }

    fn view_of(&self, id: &str) -> Value {
        self.view()["servers"]
            .as_array()
            .and_then(|a| a.iter().find(|s| s["id"] == id))
            .map_or(Value::Null, |s| json!({"server": s}))
    }

    /// `{url, name?, token | login + password + code?, bot_token?}`: a server connected.
    pub async fn add(self: &Arc<Self>, body: &Value) -> Result<Value, String> {
        if text(body, "url").is_empty() {
            return Err("Type the server's address: the one you open Mattermost at.".into());
        }
        if ["token", "login", "bot_token"]
            .iter()
            .all(|k| text(body, k).is_empty())
        {
            return Err("Sign in, paste an access token, or paste a bot's token.".into());
        }
        let url = client::find(text(body, "url")).await?;
        if let Ok(all) = &*lock(&self.servers)
            && let Some(s) = all.servers.iter().find(|s| s.url == url)
        {
            return Err(format!("{} is connected already.", s.name));
        }
        let me = account(&url, body).await?;
        let its_bot = bot(&url, body).await?;
        let mut raw = [0u8; 4];
        getrandom::fill(&mut raw).map_err(|e| format!("no random bytes: {e}"))?;
        let id: String = raw.iter().map(|b| format!("{b:02x}")).collect();
        let host = url
            .split_once("://")
            .map_or(url.as_str(), |(_, h)| h)
            .to_string();
        let mut s = Server {
            id: id.clone(),
            name: Some(text(body, "name"))
                .filter(|n| !n.is_empty())
                .map_or(host, str::to_string),
            url,
            ..Server::default()
        };
        if let Some((token, p, session)) = me {
            self.files.set_token(&id, Whose::Account, &token)?;
            s.owner = Some(p.clone());
            s.account = Some(p);
            s.session = session;
        }
        if let Some((token, p)) = its_bot {
            self.files.set_token(&id, Whose::Bot, &token)?;
            s.bot = Some(p);
        }
        self.with_state(|st| {
            st.servers.entry(id.clone()).or_default().heard = ms();
        })?;
        self.change(|all| {
            all.servers.push(s);
            Ok(())
        })?;
        self.apply(&id).await;
        Ok(self.view_of(&id))
    }

    /// `{name, on, mentions, token | login…, bot_token, forget: account|bot, allow: username, disallow: id}`.
    pub async fn set(self: &Arc<Self>, id: &str, body: &Value) -> Result<Value, String> {
        let s = self.server(id)?;
        let me = account(&s.url, body).await?;
        let its_bot = bot(&s.url, body).await?;
        let allow = match text(body, "allow").trim_start_matches('@') {
            "" => None,
            who => Some(self.found(&s, who).await?),
        };
        if let Some((token, p, _)) = &me {
            if s.account.as_ref().is_some_and(|a| a.id != p.id) && !s.channels.is_empty() {
                return Err(format!(
                    "That's @{}, not the account connected here. Stop reading its channels first.",
                    p.username
                ));
            }
            self.files.set_token(id, Whose::Account, token)?;
        }
        if let Some((token, _)) = &its_bot {
            self.files.set_token(id, Whose::Bot, token)?;
        }
        let forget = match text(body, "forget") {
            "account" => Some(Whose::Account),
            "bot" => Some(Whose::Bot),
            _ => None,
        };
        if let Some(whose) = forget {
            if whose == Whose::Account && s.session {
                self.sign_out(&s).await;
            }
            self.files.set_token(id, whose, "")?;
        }
        // (what was said before the bot listened there isn't answered now)
        let new_ears = its_bot.is_some() || (body["mentions"] == true && !s.mentions);
        self.change_server(id, |s| {
            if let Some(n) = Some(text(body, "name")).filter(|n| !n.is_empty()) {
                s.name = n.to_string();
            }
            if let Some(on) = body["on"].as_bool() {
                s.on = on;
            }
            if let Some(m) = body["mentions"].as_bool() {
                s.mentions = m;
            }
            if let Some((_, p, session)) = me {
                if s.owner.as_ref().is_none_or(|o| o.id == p.id) {
                    s.owner = Some(p.clone());
                }
                s.account = Some(p);
                s.session = session;
            }
            if let Some((_, p)) = its_bot {
                s.bot = Some(p);
            }
            if let Some(whose) = forget {
                let bots = whose == Whose::Bot;
                s.channels.retain(|c| c.bot != bots);
                if bots {
                    s.bot = None;
                    s.pairing = None;
                } else {
                    s.account = None;
                    s.session = false;
                }
            }
            if let Some(p) = allow
                && !s.answers(&p.id)
            {
                s.allowed.push(p);
            }
            let out = text(body, "disallow");
            if !out.is_empty() {
                s.allowed.retain(|p| p.id != out);
                if s.owner.as_ref().is_some_and(|o| o.id == out) {
                    s.owner = None;
                }
                s.chats.retain(|k, _| !k.starts_with(out));
            }
            Ok(())
        })?;
        if new_ears {
            self.with_state(|st| {
                st.servers.entry(id.to_string()).or_default().heard = ms();
            })?;
        }
        self.apply(id).await;
        Ok(self.view_of(id))
    }

    /// Somebody on the server by their username, to let them in.
    async fn found(&self, s: &Server, username: &str) -> Result<Person, String> {
        let whose = if s.bot.is_some() {
            Whose::Bot
        } else {
            Whose::Account
        };
        let u = self
            .client(s, whose)?
            .user_called(&username.to_lowercase())
            .await
            .map_err(|e| {
                if e.status == 404 {
                    format!("There's nobody called @{username} on this server.")
                } else {
                    e.said
                }
            })?;
        if u.is_bot {
            return Err(format!("@{username} is a bot: Fusion answers people only."));
        }
        Ok(person(&u))
    }

    /// Ends a session made with a password; the server's no is only logged.
    async fn sign_out(&self, s: &Server) {
        if let Ok(c) = self.client(s, Whose::Account)
            && let Err(e) = c.sign_out().await
        {
            self.say(&format!("signing out of {}: {e}", s.url));
        }
    }

    /// The server left: its tokens forgotten. What its channels brought stays.
    pub async fn remove(self: &Arc<Self>, id: &str) -> Result<Value, String> {
        let s = self.server(id)?;
        if s.session {
            self.sign_out(&s).await;
        }
        self.files.set_token(id, Whose::Account, "")?;
        self.files.set_token(id, Whose::Bot, "")?;
        self.change(|all| {
            all.servers.retain(|s| s.id != id);
            Ok(())
        })?;
        self.apply(id).await;
        self.with_state(|st| st.servers.remove(id))?;
        Ok(json!({"ok": true}))
    }

    /// The channels that can be read here: the account's, then the ones only the bot is in.
    pub async fn channels(&self, id: &str) -> Result<Value, String> {
        let s = self.server(id)?;
        let mut out: Vec<Value> = Vec::new();
        for c in self.known(&s).await? {
            let chosen = s.channels.iter().find(|x| x.id == c.id);
            out.push(json!({"id": c.id, "name": c.name, "team": c.team, "kind": c.kind, "bot": c.bot,
                            "newest": c.from, "chosen": chosen.is_some(), "files": chosen.is_none_or(|x| x.files)}));
        }
        Ok(json!({"channels": out}))
    }

    /// Every channel in reach, named; `from`: its newest message.
    async fn known(&self, s: &Server) -> Result<Vec<Chosen>, String> {
        let mut out: Vec<Chosen> = Vec::new();
        for (whose, me) in [(Whose::Account, &s.account), (Whose::Bot, &s.bot)] {
            let Some(me) = me else { continue };
            let c = self.client(s, whose)?;
            let all = c.channels().await.map_err(|e| e.said)?;
            let teams: BTreeMap<String, String> = c
                .teams()
                .await
                .map_err(|e| e.said)?
                .into_iter()
                .map(|t| (t.id, t.display_name))
                .collect();
            let other = |ch: &Channel| {
                ch.name
                    .split("__")
                    .find(|i| *i != me.id)
                    .unwrap_or(&me.id)
                    .to_string()
            };
            let mut with: Vec<String> = all.iter().filter(|c| c.kind == "D").map(&other).collect();
            with.sort();
            with.dedup();
            let people: HashMap<String, String> = c
                .users(&with)
                .await
                .map_err(|e| e.said)?
                .into_iter()
                .map(|u| (u.id.clone(), u.name()))
                .collect();
            for ch in all {
                if out.iter().any(|x| x.id == ch.id) {
                    continue;
                }
                let direct = ch.kind == "D";
                // (what's said with the bot itself is Ask's, which keeps it)
                if direct
                    && s.bot
                        .as_ref()
                        .is_some_and(|b| ch.name.split("__").any(|i| i == b.id))
                {
                    continue;
                }
                let name = if direct {
                    let who = other(&ch);
                    people.get(&who).cloned().unwrap_or(who)
                } else if ch.display_name.is_empty() {
                    ch.name.clone()
                } else {
                    ch.display_name.clone()
                };
                out.push(Chosen {
                    folder: days::safe(&format!("{name} ({})", days::short(&ch.id))),
                    team: teams.get(&ch.team_id).cloned().unwrap_or_default(),
                    id: ch.id,
                    name,
                    kind: ch.kind,
                    from: ch.last_post_at,
                    files: true,
                    bot: whose == Whose::Bot,
                });
            }
        }
        out.sort_by_key(|c| (c.team.to_lowercase(), c.kind.clone(), c.name.to_lowercase()));
        Ok(out)
    }

    /// `{channels: [{id, from: now|month|all, files}]}`: exactly these are read from now on (`{add: id, from, files}`:
    /// this one too; `{remove: id}`: not this one). One read already keeps its place unless it asks for more of its past.
    pub async fn choose(self: &Arc<Self>, id: &str, body: &Value) -> Result<Value, String> {
        let s = self.server(id)?;
        let (more, less) = (text(body, "add"), text(body, "remove"));
        let list: Vec<Value> = if more.is_empty() && less.is_empty() {
            body["channels"]
                .as_array()
                .ok_or("channels: a list of the channels to read")?
                .clone()
        } else {
            let kept = s.channels.iter().map(|c| c.id.as_str());
            let mut l: Vec<Value> = kept
                .filter(|c| *c != less && *c != more)
                .map(|c| json!({"id": c}))
                .collect();
            if !more.is_empty() {
                l.push(json!({"id": more, "from": body["from"], "files": body["files"]}));
            }
            l
        };
        let mut known = None;
        let mut next: Vec<Chosen> = Vec::new();
        let mut again: Vec<String> = Vec::new();
        for want in &list {
            let cid = text(want, "id");
            let old = s.channels.iter().find(|c| c.id == cid).cloned();
            let start = match text(want, "from") {
                "all" => Some(0),
                "month" => Some(ms() - 30 * 86_400_000),
                _ => None,
            };
            let mut c = match old {
                Some(mut c) => {
                    if let Some(at) = start
                        && at < c.from
                    {
                        c.from = at;
                        again.push(c.id.clone());
                    }
                    c
                }
                None => {
                    if known.is_none() {
                        known = Some(self.known(&s).await?);
                    }
                    let mut c = known
                        .iter()
                        .flatten()
                        .find(|c| c.id == cid)
                        .cloned()
                        .ok_or(
                            "One of these channels isn't there any more. Look at the list again.",
                        )?;
                    // (the server's clock, so nothing said meanwhile falls between)
                    c.from = start.unwrap_or(c.from + 1);
                    again.push(c.id.clone());
                    c
                }
            };
            if let Some(f) = want["files"].as_bool() {
                c.files = f;
            }
            if !next.iter().any(|x| x.id == c.id) {
                next.push(c);
            }
        }
        // (stopped first: what's being read now is not written over the new start)
        if let Some(r) = self.runs.lock().await.remove(id) {
            end(r).await;
        }
        self.with_state(|st| {
            let mine = &mut st.servers.entry(id.to_string()).or_default().channels;
            mine.retain(|k, _| next.iter().any(|c| &c.id == k));
            for k in &again {
                let taken = mine.get(k).map_or(0, |r| r.taken);
                mine.insert(
                    k.clone(),
                    settings::Read {
                        taken,
                        ..Default::default()
                    },
                );
            }
        })?;
        self.change_server(id, |s| {
            s.channels = next;
            Ok(())
        })?;
        self.apply(id).await;
        Ok(self.view_of(id))
    }

    /// Look at the channels now.
    pub async fn check(&self, id: &str) -> Result<Value, String> {
        let s = self.server(id)?;
        if !s.on {
            return Err(format!("{} is turned off here. Turn it on first.", s.name));
        }
        match self.runs.lock().await.get(id) {
            Some(r) => r.look.notify_one(),
            None => return Err(format!("{} isn't connected now.", s.name)),
        }
        Ok(json!({"ok": true}))
    }

    /// A code to send the bot: whoever sends it in a direct message is the owner.
    pub fn pair(&self, id: &str) -> Result<Value, String> {
        let p = Pairing {
            code: pairing_code()?,
            until: now() + self.timing.pairing.as_secs_f64(),
        };
        self.change_server(id, |s| {
            if s.bot.is_none() {
                return Err("Connect a bot first.".into());
            }
            s.pairing = Some(p);
            Ok(())
        })?;
        Ok(self.view_of(id))
    }
}

async fn end(r: Run) {
    r.stop.cancel();
    for mut t in r.tasks {
        if tokio::time::timeout(Duration::from_secs(5), &mut t)
            .await
            .is_err()
        {
            t.abort();
        }
    }
}

/// Waits `d`, or less when it's stopped meanwhile (then true).
pub(crate) async fn pause(stop: &CancellationToken, d: Duration) -> bool {
    tokio::select! {
        () = stop.cancelled() => true,
        () = tokio::time::sleep(d) => false,
    }
}
