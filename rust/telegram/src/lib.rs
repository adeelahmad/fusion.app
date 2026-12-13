//! pytts's Telegram bot (fusion-telegram): alerts and failed-file warnings sent to the owner's own bot, and
//! questions asked of pytts from Telegram.
//!
//! The bot is the user's own (made with @BotFather; its token in secrets.yml). pytts reads its messages by long
//! polling (`getUpdates`), so it needs no public address and opens no port. It's locked to one account: the
//! first private chat that sends `/start <code>` while a code from the settings page is valid becomes the owner
//! (`chat.rs`); everyone else gets at most one short reply an hour and nothing else. Alerts come from the app's
//! notifications (its hook calls `Telegram::alert`, which only queues); questions go to Ask through the app's
//! own API (`app_api.rs`) and the answer comes back in the chat. Everything sent passes through Telegram's
//! servers.

#![deny(unsafe_code)]

pub mod app_api;
pub mod bot;
mod chat;
pub mod format;
pub mod settings;

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::app_api::AppApi;
use crate::bot::{Bot, BotError, User};
use crate::settings::{
    Alerts, Files, Pairing, SecretStore, TelegramSettings, bot_id, looks_like_token, mask, now,
    pairing_code,
};

/// The API's routes for the settings page, behind the app's own sign-in.
pub const ROUTES: [&str; 6] = [
    "GET /api/telegram",
    "POST /api/telegram",
    "POST /api/telegram/pair",
    "POST /api/telegram/test",
    "POST /api/telegram/unlink",
    "DELETE /api/telegram/token",
];

/// The commands Telegram's menu offers (setMyCommands, as the bot starts).
pub const COMMANDS: [(&str, &str); 5] = [
    (
        "start",
        "Link this chat to Fusion (the code comes from its settings)",
    ),
    ("help", "What this bot does"),
    (
        "search",
        "Find recordings by their words: /search budget meeting",
    ),
    ("status", "What Fusion is doing now"),
    ("new", "Start a new conversation with Ask"),
];

/// Alerts waiting to be sent, at most (more are left out, and that's said in the log).
const QUEUED_ALERTS: usize = 64;
/// Questions waiting their turn, at most.
const QUEUED_QUESTIONS: usize = 8;
/// Alerts whose message can be edited when their notification grows (a like one grouped into it).
const EDITABLE: usize = 200;

pub type Log = Arc<dyn Fn(&str) + Send + Sync>;

/// How long things take (the tests make them short).
#[derive(Debug, Clone)]
pub struct Timing {
    /// getUpdates' long poll, in seconds.
    pub long_poll: u64,
    /// Between two messages to one chat.
    pub pace: Duration,
    /// Between "typing…" notices while a question runs.
    pub typing: Duration,
    /// Between looks at a question's job.
    pub job_look: Duration,
    /// How long a question may take before the bot stops waiting for it.
    pub job_limit: Duration,
    /// The first wait after an error, and the longest.
    pub backoff: (Duration, Duration),
    /// Between tries while another program takes the bot's messages.
    pub conflict: Duration,
    /// Between two replies to someone who isn't the owner.
    pub stranger: Duration,
    /// How long a pairing code is valid.
    pub pairing: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Timing {
            long_poll: 50,
            pace: Duration::from_secs(1),
            typing: Duration::from_secs(4),
            job_look: Duration::from_secs(1),
            job_limit: Duration::from_secs(30 * 60),
            backoff: (Duration::from_secs(1), Duration::from_secs(60)),
            conflict: Duration::from_secs(60),
            stranger: Duration::from_secs(3600),
            pairing: Duration::from_secs(600),
        }
    }
}

/// What the app gives the bot.
pub struct Setup {
    /// pytts's home (telegram.json, web.token).
    pub home: PathBuf,
    /// Where the token is kept (the app: secrets.yml).
    pub secrets: Arc<dyn SecretStore>,
    /// Where the app's API answers on this machine (`app_api::base_for`).
    pub api_base: String,
    /// The Bot API (`bot::DEFAULT_API`, or PYTTS_TELEGRAM_API's).
    pub telegram_api: String,
    /// This computer's name, in the linked message.
    pub hostname: String,
    pub log: Log,
    pub timing: Timing,
}

/// A notification, as the app's hook gives it.
#[derive(Debug, Clone, PartialEq)]
pub struct Alert {
    /// The notification's id (its message is edited when it grows).
    pub id: i64,
    pub title: String,
    pub body: String,
    /// A new one (else a like one grouped into one made before).
    pub fresh: bool,
    pub popup: bool,
    pub listed: bool,
}

/// What the outbox sends: notifications, and approval requests with their buttons.
enum Out {
    Alert(Alert),
    /// A request (its id in the app's approvals), with Approve and Reject buttons.
    Ask {
        id: i64,
        title: String,
        body: String,
    },
    /// A request decided: its message says how, its buttons gone.
    Settle {
        id: i64,
        outcome: String,
    },
}

/// What an approval button carries: `ap:<id>:y` (approve) or `ap:<id>:n` (reject).
pub fn approval_data(id: i64, approve: bool) -> String {
    format!("ap:{id}:{}", if approve { "y" } else { "n" })
}

/// An approval button's request and answer; None: not one of them.
pub fn approval_of(data: &str) -> Option<(i64, bool)> {
    let rest = data.strip_prefix("ap:")?;
    let (id, yes) = rest.split_once(':')?;
    let approve = match yes {
        "y" => true,
        "n" => false,
        _ => return None,
    };
    Some((id.parse().ok()?, approve))
}

/// What the poller is doing, for the settings page.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Polling {
    /// off, starting, polling, retrying, conflict, refused
    pub state: String,
    pub error: String,
    /// Since when (seconds since 1970).
    pub since: f64,
}

/// What one run of the bot shares (a token, turned on): from the token's check to a stop or a new token.
struct RunCtx {
    bot: Arc<Bot>,
    questions: mpsc::Sender<chat::Question>,
    stop: CancellationToken,
}

struct Run {
    stop: CancellationToken,
    tasks: Vec<JoinHandle<()>>,
}

#[derive(Default)]
struct Control {
    run: Option<Run>,
    outbox: Option<(CancellationToken, JoinHandle<()>)>,
}

/// Messages to a chat at least `gap` apart (Telegram allows about one a second per chat).
struct Pacer {
    gap: Duration,
    next: Mutex<HashMap<i64, Instant>>,
}

impl Pacer {
    async fn wait(&self, chat: i64) {
        let at = {
            let mut next = lock(&self.next);
            let now = Instant::now();
            if next.len() > 1000 {
                next.retain(|_, t| *t > now);
            }
            let slot = next.get(&chat).copied().filter(|t| *t > now).unwrap_or(now);
            next.insert(chat, slot + self.gap);
            slot
        };
        tokio::time::sleep_until(at.into()).await;
    }
}

/// The alerts sent lately: a notification's id to its chat and message.
#[derive(Default)]
struct Sent {
    order: VecDeque<i64>,
    map: HashMap<i64, (i64, i64)>,
}

impl Sent {
    fn keep(&mut self, note: i64, chat: i64, message: i64) {
        if self.map.insert(note, (chat, message)).is_none() {
            self.order.push_back(note);
        }
        while self.order.len() > EDITABLE {
            if let Some(old) = self.order.pop_front() {
                self.map.remove(&old);
            }
        }
    }

    fn message(&self, note: i64, chat: i64) -> Option<i64> {
        self.map
            .get(&note)
            .filter(|(c, _)| *c == chat)
            .map(|(_, m)| *m)
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The bot service.
pub struct Telegram {
    files: Files,
    api: AppApi,
    telegram_api: String,
    hostname: String,
    log: Log,
    timing: Timing,
    /// The settings as saved.
    settings: Mutex<TelegramSettings>,
    /// Why telegram.json didn't read, when it didn't.
    problem: Mutex<Option<String>>,
    /// The bot while it runs (a token, turned on).
    bot: Mutex<Option<Arc<Bot>>>,
    /// The bot itself, once Telegram said (getMe).
    me: Mutex<Option<User>>,
    polling: Mutex<Polling>,
    alerts: mpsc::Sender<Out>,
    alerts_rx: Mutex<Option<mpsc::Receiver<Out>>>,
    /// Approval requests sent: the request's id to its chat, message and text (for the edit once answered).
    asked: Mutex<HashMap<i64, (i64, i64, String)>>,
    /// Alerts were left out (a full queue) since the last one taken: said once.
    overflow: AtomicBool,
    pacer: Pacer,
    /// When each chat that isn't the owner's was last answered.
    strangers: Mutex<HashMap<i64, Instant>>,
    /// Moves on with /new, a link and an unlink: an answer keeps its Ask conversation only if it didn't move.
    conversation: AtomicU64,
    control: tokio::sync::Mutex<Control>,
}

impl Telegram {
    pub fn new(setup: Setup) -> Result<Arc<Telegram>, String> {
        let files = Files {
            home: setup.home.clone(),
            secrets: setup.secrets,
        };
        let api = AppApi::new(&setup.api_base, setup.home.join("web.token"))?;
        let (settings, problem) = files.load();
        let (alerts, alerts_rx) = mpsc::channel(QUEUED_ALERTS);
        let pace = setup.timing.pace;
        Ok(Arc::new(Telegram {
            files,
            api,
            telegram_api: setup.telegram_api,
            hostname: setup.hostname,
            log: setup.log,
            timing: setup.timing,
            settings: Mutex::new(settings),
            problem: Mutex::new(problem),
            bot: Mutex::new(None),
            me: Mutex::new(None),
            polling: Mutex::new(Polling {
                state: "off".into(),
                ..Polling::default()
            }),
            alerts,
            alerts_rx: Mutex::new(Some(alerts_rx)),
            asked: Mutex::new(HashMap::new()),
            overflow: AtomicBool::new(false),
            pacer: Pacer {
                gap: pace,
                next: Mutex::new(HashMap::new()),
            },
            strangers: Mutex::new(HashMap::new()),
            conversation: AtomicU64::new(0),
            control: tokio::sync::Mutex::new(Control::default()),
        }))
    }

    /// As the app starts: the alerts' sender, and the bot when a token is saved and it's turned on.
    pub async fn start(self: &Arc<Self>) {
        if let Some(p) = lock(&self.problem).as_ref() {
            self.say(&format!("Telegram: {p}"));
        }
        let mut c = self.control.lock().await;
        if c.outbox.is_none()
            && let Some(rx) = lock(&self.alerts_rx).take()
        {
            let stop = CancellationToken::new();
            c.outbox = Some((stop.clone(), tokio::spawn(self.clone().outbox(rx, stop))));
        }
        drop(c);
        self.apply().await;
    }

    /// As the app stops: the bot stopped (what it handled confirmed to Telegram), the alerts' sender too.
    pub async fn stop(&self) {
        let mut c = self.control.lock().await;
        self.stop_run(&mut c).await;
        if let Some((stop, mut task)) = c.outbox.take() {
            stop.cancel();
            if tokio::time::timeout(Duration::from_secs(5), &mut task)
                .await
                .is_err()
            {
                task.abort();
            }
        }
        self.set_polling("off", "");
    }

    /// Said in the app's log, never with the token.
    fn say(&self, text: &str) {
        let token = self.files.token().unwrap_or_default();
        let current = lock(&self.bot)
            .as_ref()
            .map(|b| b.token().to_string())
            .unwrap_or_default();
        (self.log)(&mask(&mask(text, &token), &current));
    }

    fn settings_now(&self) -> TelegramSettings {
        lock(&self.settings).clone()
    }

    /// The settings changed by `f` and saved (unchanged if they can't be saved).
    fn update<R>(&self, f: impl FnOnce(&mut TelegramSettings) -> R) -> Result<R, String> {
        let mut saved = lock(&self.settings);
        let mut s = saved.clone();
        let r = f(&mut s);
        self.files.save(&s)?;
        *saved = s;
        *lock(&self.problem) = None;
        Ok(r)
    }

    fn set_polling(&self, state: &str, error: &str) {
        let mut p = lock(&self.polling);
        if p.state != state {
            p.since = now();
        }
        p.state = state.into();
        p.error = error.into();
    }

    fn current_bot(&self) -> Option<Arc<Bot>> {
        lock(&self.bot).clone()
    }

    /// The bot's @username, once Telegram said.
    fn username(&self) -> Option<String> {
        lock(&self.me).as_ref().and_then(|m| m.username.clone())
    }

    /// Wait `d`, or less when the run is stopped meanwhile (then true).
    async fn pause(stop: &CancellationToken, d: Duration) -> bool {
        tokio::select! {
            () = stop.cancelled() => true,
            () = tokio::time::sleep(d) => false,
        }
    }

    // ------------------------------------------------------------------ the run

    /// Stop the bot, and start it again when a token is saved and it's turned on.
    async fn apply(self: &Arc<Self>) {
        let mut c = self.control.lock().await;
        self.stop_run(&mut c).await;
        let enabled = lock(&self.settings).enabled;
        let token = match self.files.token() {
            Ok(t) => t,
            Err(e) => {
                self.set_polling("off", &format!("the token can't be read: {e}"));
                return;
            }
        };
        if token.is_empty() || !enabled {
            self.set_polling("off", "");
            return;
        }
        let bot = match Bot::new(&self.telegram_api, &token) {
            Ok(b) => Arc::new(b),
            Err(e) => {
                self.set_polling("off", &e);
                return;
            }
        };
        *lock(&self.bot) = Some(bot.clone());
        let stop = CancellationToken::new();
        let (questions, asked) = mpsc::channel(QUEUED_QUESTIONS);
        let run = Arc::new(RunCtx {
            bot,
            questions,
            stop: stop.clone(),
        });
        self.set_polling("starting", "");
        let poller = tokio::spawn(self.clone().poll(run.clone()));
        let asker = tokio::spawn(self.clone().questions(run, asked));
        c.run = Some(Run {
            stop,
            tasks: vec![poller, asker],
        });
    }

    async fn stop_run(&self, c: &mut Control) {
        if let Some(run) = c.run.take() {
            run.stop.cancel();
            for mut task in run.tasks {
                if tokio::time::timeout(Duration::from_secs(8), &mut task)
                    .await
                    .is_err()
                {
                    task.abort();
                }
            }
        }
        *lock(&self.bot) = None;
    }

    /// The token was refused: polling stops until a new one is saved.
    fn refused(&self, e: &BotError) {
        let why = format!(
            "Telegram refused the bot's token ({}): it may have been revoked in @BotFather. Paste the current one.",
            e.text
        );
        self.set_polling("refused", &why);
        self.say(&format!("Telegram: {why} Polling stopped."));
        // (alerts wait for a token that works, rather than each being refused)
        *lock(&self.bot) = None;
    }

    /// The bot's messages, by long polling, for as long as the run goes on.
    async fn poll(self: Arc<Self>, run: Arc<RunCtx>) {
        let t = self.timing.clone();
        let stop = run.stop.clone();
        let mut wait = t.backoff.0;
        // the bot itself first: the token checked, and its @username for the pairing link
        let me = loop {
            let got = tokio::select! {
                () = stop.cancelled() => return,
                r = run.bot.get_me() => r,
            };
            match got {
                Ok(me) => break me,
                Err(e) if e.refused() => {
                    self.refused(&e);
                    return;
                }
                Err(e) => {
                    self.set_polling("retrying", &e.to_string());
                    if Self::pause(&stop, wait).await {
                        return;
                    }
                    wait = (wait * 2).min(t.backoff.1);
                }
            }
        };
        let name = me.username.clone().unwrap_or_default();
        *lock(&self.me) = Some(me);
        if let Err(e) = run.bot.set_commands(&COMMANDS).await {
            self.say(&format!("Telegram: the bot's commands weren't set: {e}"));
        }
        self.say(&format!("Telegram: @{name} is listening for messages"));
        self.set_polling("polling", "");
        let mut offset: Option<i64> = None;
        let mut wait = t.backoff.0;
        let mut said = String::new();
        // after an error the next poll answers at once (timeout 0), so the page sees it work again without
        // waiting out a long poll
        let mut quick = false;
        loop {
            let got = tokio::select! {
                () = stop.cancelled() => break,
                r = run.bot.get_updates(offset, if quick { 0 } else { t.long_poll }) => r,
            };
            quick = got.is_err();
            match got {
                Ok(updates) => {
                    wait = t.backoff.0;
                    said.clear();
                    self.set_polling("polling", "");
                    for u in updates {
                        offset = Some(offset.map_or(u.update_id + 1, |o| o.max(u.update_id + 1)));
                        if let Some(m) = u.message {
                            self.on_message(&run, m).await;
                        }
                        if let Some(c) = u.callback {
                            let (me, run) = (self.clone(), run.clone());
                            tokio::spawn(async move { me.on_button(&run, c).await });
                        }
                    }
                }
                Err(e) if e.refused() => {
                    self.refused(&e);
                    break;
                }
                Err(e) if e.conflict() => {
                    let why = if e.text.to_lowercase().contains("webhook") {
                        "A webhook is set for this bot, so its messages go to another program: remove the webhook \
                         (or make another bot) and Fusion takes over."
                            .to_string()
                    } else {
                        "Another program is taking this bot's messages (only one can): stop it, or make another \
                         bot for Fusion. Fusion tries again every minute."
                            .to_string()
                    };
                    if said != why {
                        self.say(&format!("Telegram: {why}"));
                        said.clone_from(&why);
                    }
                    self.set_polling("conflict", &why);
                    if Self::pause(&stop, t.conflict).await {
                        break;
                    }
                }
                Err(e) if e.too_many() => {
                    let secs = e.retry_after.unwrap_or(1).clamp(1, 600);
                    self.set_polling(
                        "retrying",
                        &format!("Telegram asked Fusion to wait {secs} s ({})", e.text),
                    );
                    if Self::pause(&stop, Duration::from_secs(secs)).await {
                        break;
                    }
                }
                Err(e) => {
                    self.set_polling("retrying", &e.to_string());
                    if Self::pause(&stop, wait).await {
                        break;
                    }
                    wait = (wait * 2).min(t.backoff.1);
                }
            }
        }
        // what was handled is confirmed to Telegram, so it isn't given again after a restart
        if let Some(o) = offset {
            let _ =
                tokio::time::timeout(Duration::from_secs(3), run.bot.get_updates(Some(o), 0)).await;
        }
    }

    // ------------------------------------------------------------------ sending

    /// A call that sends, paced per chat; tried again after Telegram's 429 (as long as it asks) and after a
    /// failed connection or a server error.
    async fn deliver<T, F, Fut>(&self, chat: i64, call: F) -> Result<T, BotError>
    where
        F: Fn() -> Fut,
        Fut: std::future::Future<Output = Result<T, BotError>>,
    {
        let mut tries = 0u32;
        loop {
            self.pacer.wait(chat).await;
            match call().await {
                Err(e) if tries < 3 && e.too_many() => {
                    tries += 1;
                    tokio::time::sleep(Duration::from_secs(
                        e.retry_after.unwrap_or(1).clamp(1, 300),
                    ))
                    .await;
                }
                Err(e) if tries < 2 && (e.status == 0 || e.status >= 500) => {
                    tries += 1;
                    tokio::time::sleep(self.timing.backoff.0 * 2u32.pow(tries)).await;
                }
                r => return r,
            }
        }
    }

    /// HTML to a chat (`plain` instead if Telegram can't read the HTML); the message's id.
    async fn send_html(
        &self,
        bot: &Bot,
        chat: i64,
        html: &str,
        plain: &str,
    ) -> Result<i64, BotError> {
        match self
            .deliver(chat, || bot.send_message(chat, html, true))
            .await
        {
            Err(e) if e.bad_html() => {
                self.deliver(chat, || bot.send_message(chat, plain, false))
                    .await
            }
            r => r,
        }
    }

    /// Plain text to a chat.
    async fn send_text(&self, bot: &Bot, chat: i64, text: &str) -> Result<i64, BotError> {
        self.deliver(chat, || bot.send_message(chat, text, false))
            .await
    }

    async fn edit_html(
        &self,
        bot: &Bot,
        chat: i64,
        message: i64,
        html: &str,
        plain: &str,
    ) -> Result<(), BotError> {
        match self
            .deliver(chat, || bot.edit_message(chat, message, html, true))
            .await
        {
            Err(e) if e.bad_html() => {
                self.deliver(chat, || bot.edit_message(chat, message, plain, false))
                    .await
            }
            r => r,
        }
    }

    // ------------------------------------------------------------------ alerts

    /// A notification made or grown (the app's hook): queued for the owner's chat when the settings want it.
    /// Cheap and never waits: a full queue leaves it out.
    pub fn alert(&self, a: Alert) {
        {
            let s = lock(&self.settings);
            if !s.enabled
                || s.chat.is_none()
                || s.send == Alerts::Off
                || (a.fresh && !s.send.wants(a.popup, a.listed))
            {
                return;
            }
        }
        if self.alerts.try_send(Out::Alert(a)).is_err()
            && !self.overflow.swap(true, Ordering::SeqCst)
        {
            (self.log)("Telegram: alerts come faster than they can be sent; some are left out");
        }
    }

    /// An approval request (the app's `flow.approve`), sent to the owner's chat with Approve and Reject buttons
    /// whatever the alerts setting, as long as the bot is on and linked. Cheap and never waits.
    pub fn ask_approval(&self, id: i64, title: &str, body: &str) {
        {
            let s = lock(&self.settings);
            if !s.enabled || s.chat.is_none() {
                return;
            }
        }
        let out = Out::Ask {
            id,
            title: title.to_string(),
            body: body.to_string(),
        };
        if self.alerts.try_send(out).is_err() {
            self.say(&format!(
                "Telegram: approval request {id} wasn't sent (too much waiting to be sent); answer it on the Approvals page"
            ));
        }
    }

    /// An approval request decided (or withdrawn): its message, when it was sent, says `outcome`, the buttons gone.
    pub fn settle_approval(&self, id: i64, outcome: &str) {
        if !lock(&self.asked).contains_key(&id) {
            return;
        }
        let _ = self.alerts.try_send(Out::Settle {
            id,
            outcome: outcome.to_string(),
        });
    }

    /// Sends the queued alerts: a new one as a message, a grown one by editing the message it had.
    async fn outbox(self: Arc<Self>, mut rx: mpsc::Receiver<Out>, stop: CancellationToken) {
        let mut sent = Sent::default();
        loop {
            let out = tokio::select! {
                () = stop.cancelled() => break,
                a = rx.recv() => match a {
                    Some(a) => a,
                    None => break,
                },
            };
            let a = match out {
                Out::Alert(a) => a,
                Out::Ask { id, title, body } => {
                    self.send_ask(id, &title, &body).await;
                    continue;
                }
                Out::Settle { id, outcome } => {
                    self.send_settle(id, &outcome).await;
                    continue;
                }
            };
            self.overflow.store(false, Ordering::SeqCst);
            let Some(bot) = self.current_bot() else {
                continue;
            };
            let s = self.settings_now();
            let Some(owner) = s.chat.filter(|_| s.enabled) else {
                continue;
            };
            let html = format::alert_html(&a.title, &a.body);
            let plain = format!("{}\n{}", a.title.trim(), a.body.trim())
                .trim()
                .to_string();
            if a.fresh {
                if !s.send.wants(a.popup, a.listed) {
                    continue;
                }
                match self.send_html(&bot, owner.id, &html, &plain).await {
                    Ok(message) => sent.keep(a.id, owner.id, message),
                    Err(e) => self.say(&format!("Telegram: an alert wasn't sent: {e}")),
                }
            } else if let Some(message) = sent.message(a.id, owner.id) {
                match self.edit_html(&bot, owner.id, message, &html, &plain).await {
                    Ok(()) => {}
                    Err(e) if e.not_modified() => {}
                    Err(e) => self.say(&format!("Telegram: an alert wasn't updated: {e}")),
                }
            }
        }
        // (kept for a start after a stop)
        *lock(&self.alerts_rx) = Some(rx);
    }

    async fn send_ask(&self, id: i64, title: &str, body: &str) {
        let Some(bot) = self.current_bot() else {
            return;
        };
        let s = self.settings_now();
        let Some(owner) = s.chat.filter(|_| s.enabled) else {
            return;
        };
        let html = format::approval_html(title, body);
        let (yes, no) = (approval_data(id, true), approval_data(id, false));
        let buttons = [("✅ Approve", yes.as_str()), ("❌ Reject", no.as_str())];
        let sent = match self
            .deliver(owner.id, || {
                bot.send_buttons(owner.id, &html, true, &buttons)
            })
            .await
        {
            Err(e) if e.bad_html() => {
                let plain = format!("{}\n{}", title.trim(), body.trim());
                self.deliver(owner.id, || {
                    bot.send_buttons(owner.id, &plain, false, &buttons)
                })
                .await
            }
            r => r,
        };
        match sent {
            Ok(message) => {
                let mut asked = lock(&self.asked);
                if asked.len() > EDITABLE {
                    asked.clear();
                }
                asked.insert(id, (owner.id, message, html));
            }
            Err(e) => self.say(&format!(
                "Telegram: approval request {id} wasn't sent: {e}; answer it on the Approvals page"
            )),
        }
    }

    async fn send_settle(&self, id: i64, outcome: &str) {
        let Some((chat, message, html)) = lock(&self.asked).remove(&id) else {
            return;
        };
        let Some(bot) = self.current_bot() else {
            return;
        };
        let text = format!("{html}\n\n<b>{}</b>", format::escape(outcome));
        match self.edit_html(&bot, chat, message, &text, outcome).await {
            Ok(()) => {}
            Err(e) if e.not_modified() => {}
            Err(e) => self.say(&format!(
                "Telegram: approval request {id}'s message wasn't updated: {e}"
            )),
        }
    }

    // ------------------------------------------------------------------ the settings page

    /// What the settings page shows: whether a token is saved (never the token), the bot, the owner, what's
    /// sent, the poller's state and the pairing link while a code is valid.
    pub fn view(&self) -> Value {
        let s = self.settings_now();
        let token = self.files.token();
        let me = lock(&self.me).clone();
        let polling = lock(&self.polling).clone();
        let pairing = match (
            s.pairing_at(now()),
            me.as_ref().and_then(|m| m.username.as_deref()),
        ) {
            (Some(p), Some(user)) => {
                json!({"link": format!("https://t.me/{user}?start={}", p.code), "until": p.until})
            }
            _ => Value::Null,
        };
        let problem = lock(&self.problem)
            .clone()
            .or_else(|| token.as_ref().err().cloned())
            .unwrap_or_default();
        json!({
            "token": token.as_ref().is_ok_and(|t| !t.is_empty()),
            "bot": me.map(|m| json!({"username": m.username.unwrap_or_default(), "name": m.first_name})),
            "owner": s.chat,
            "send": s.send,
            "enabled": s.enabled,
            "polling": polling,
            "pairing": pairing,
            "host": self.hostname,
            "problem": problem,
        })
    }

    /// `{token?, send?, enabled?}`: a new token is checked with Telegram (getMe) before it's saved; another
    /// bot's token forgets the linked owner (they start the new bot and link again).
    pub async fn set(self: &Arc<Self>, body: &Value) -> Result<Value, String> {
        let token = match body.get("token") {
            None | Some(Value::Null) => None,
            Some(Value::String(t)) => Some(t.trim().to_string()).filter(|t| !t.is_empty()),
            Some(_) => return Err("token: the bot's token, as text".into()),
        };
        let send = match body.get("send") {
            None | Some(Value::Null) => None,
            Some(Value::String(t)) => Some(Alerts::parse(t).ok_or("send: popups, all or off")?),
            Some(_) => return Err("send: popups, all or off".into()),
        };
        let enabled = match body.get("enabled") {
            None | Some(Value::Null) => None,
            Some(Value::Bool(b)) => Some(*b),
            Some(_) => return Err("enabled: true or false".into()),
        };
        let mut restart = false;
        if let Some(t) = token {
            if !looks_like_token(&t) {
                return Err("That isn't a bot token: BotFather's look like 123456789:AA… (the bot's number, a colon, \
                            then letters and digits)"
                    .into());
            }
            let bot = Bot::new(&self.telegram_api, &t)?;
            let me = bot.get_me().await.map_err(|e| {
                if e.refused() {
                    "Telegram didn't take that token: copy it again from @BotFather (/mybots, then API Token)"
                        .to_string()
                } else {
                    format!("The token couldn't be checked: {e}")
                }
            })?;
            let old = self.files.token()?;
            self.files.set_token(&t)?;
            if bot_id(&old) != Some(me.id) && !old.is_empty() {
                // another bot: its chats are other chats
                self.update(|s| {
                    s.chat = None;
                    s.pairing = None;
                    s.ask_chat = None;
                })?;
                self.conversation.fetch_add(1, Ordering::SeqCst);
            }
            self.say(&format!(
                "Telegram: the token of @{} is saved",
                me.username.as_deref().unwrap_or("?")
            ));
            *lock(&self.me) = Some(me);
            restart = true;
        }
        if send.is_some() || enabled.is_some() {
            let was = self.settings_now().enabled;
            self.update(|s| {
                if let Some(x) = send {
                    s.send = x;
                }
                if let Some(e) = enabled {
                    s.enabled = e;
                }
            })?;
            restart |= enabled.is_some_and(|e| e != was);
        }
        if restart {
            self.apply().await;
        }
        Ok(self.view())
    }

    /// A pairing code, valid for a while (10 minutes): the page shows its deep link.
    pub fn pair(&self) -> Result<Value, String> {
        if self.files.token()?.is_empty() {
            return Err("Save the bot's token first".into());
        }
        if !self.settings_now().enabled {
            return Err("Turn the bot on first".into());
        }
        let polling = lock(&self.polling).clone();
        if polling.state == "refused" {
            return Err(polling.error);
        }
        if self.username().is_none() {
            let why = if polling.error.is_empty() {
                String::new()
            } else {
                format!(" ({})", polling.error)
            };
            return Err(format!(
                "Telegram hasn't answered yet{why}: try again in a moment"
            ));
        }
        let code = pairing_code()?;
        let until = now() + self.timing.pairing.as_secs_f64();
        self.update(|s| s.pairing = Some(Pairing { code, until }))?;
        Ok(self.view())
    }

    /// "pytts is connected." to the linked chat.
    pub async fn test(&self) -> Result<Value, String> {
        let owner = self
            .settings_now()
            .chat
            .ok_or("No Telegram account is linked yet")?;
        let bot = self.current_bot().ok_or_else(|| {
            let polling = lock(&self.polling).clone();
            if polling.state == "refused" {
                polling.error
            } else {
                "The bot isn't running: save its token and turn it on".to_string()
            }
        })?;
        self.send_text(&bot, owner.id, "Fusion is connected.")
            .await
            .map_err(|e| e.to_string())?;
        Ok(self.view())
    }

    /// The owner forgotten (and the Ask conversation and any pairing code with them).
    pub fn unlink(&self) -> Result<Value, String> {
        let was = self.update(|s| {
            s.pairing = None;
            s.ask_chat = None;
            s.chat.take()
        })?;
        self.conversation.fetch_add(1, Ordering::SeqCst);
        if let Some(o) = was {
            self.say(&format!("Telegram: unlinked from {}", o.first_name));
        }
        Ok(self.view())
    }

    /// The token forgotten and the bot stopped (with the owner, since they'd link again to a new bot).
    pub async fn forget_token(self: &Arc<Self>) -> Result<Value, String> {
        self.files.set_token("")?;
        self.update(|s| {
            s.chat = None;
            s.pairing = None;
            s.ask_chat = None;
        })?;
        self.conversation.fetch_add(1, Ordering::SeqCst);
        *lock(&self.me) = None;
        self.apply().await;
        self.say("Telegram: the bot's token is removed");
        Ok(self.view())
    }
}
