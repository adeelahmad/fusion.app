//! Fusion answering in Mattermost, as its bot. Whoever isn't the owner, or let in by them, gets one short reply an
//! hour in a direct message and nothing else; nothing they send is acted on.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{Duration, Instant};

use fusion_chatapp::keep::{now, same};
use fusion_chatapp::{ask, format, plain, words};
use futures_util::{SinkExt, StreamExt};
use serde_json::Value;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message as Frame;
use tokio_util::sync::CancellationToken;

use crate::client::{Client, Post, Socket};
use crate::settings::{Person, Server, Whose};
use crate::{Mattermost, ms, pause};

/// Questions waiting their turn, at most.
const QUEUED: usize = 8;
/// Messages dealt with lately, by id.
const REMEMBERED: usize = 500;
/// A message sent while Fusion was off is answered when it's at most this old.
const OLDEST: i64 = 86_400_000;
/// A message's length that every server takes.
const LONGEST: usize = 3_800;
const STRANGER: &str = "This is a private Fusion bot.";

/// A question waiting its turn.
struct Question {
    channel: String,
    root: String,
    /// The conversation it belongs to.
    key: String,
    text: String,
}

struct Talk<'a> {
    fusion: &'a Arc<Mattermost>,
    id: &'a str,
    client: &'a Client,
    bot: Person,
    questions: mpsc::Sender<Question>,
    seen: VecDeque<String>,
    stop: &'a CancellationToken,
}

/// Whether a message names the bot, and what else it says.
fn mentioned(text: &str, bot: &str) -> Option<String> {
    let name = format!("@{bot}").to_lowercase();
    let low = text.to_lowercase();
    // (lower case can change a text's length: then the places found don't fit it)
    if low.len() != text.len() {
        return low
            .contains(&name)
            .then(|| low.replace(&name, " ").trim().to_string());
    }
    let at = low.match_indices(&name).find(|(i, _)| {
        let before = low[..*i].chars().next_back();
        let after = low[i + name.len()..].trim_start_matches('.').chars().next();
        before.is_none_or(|c| !c.is_alphanumeric())
            && (after.is_none_or(|c| !c.is_alphanumeric() && c != '_' && c != '-')
                || low[i + name.len()..].starts_with(". "))
    })?;
    let i = at.0;
    let rest = format!(
        "{} {}",
        text[..i].trim_end(),
        text[i + name.len()..].trim_start()
    );
    Some(
        rest.trim()
            .trim_start_matches([',', ':'])
            .trim()
            .to_string(),
    )
}

/// `!search budget`, or a lone word that's a command: its name and what follows.
fn command(text: &str) -> Option<(String, String)> {
    let t = text.trim();
    if let Some(rest) = t.strip_prefix('!') {
        return words::command(&format!("/{rest}")).filter(|(n, _)| !n.is_empty());
    }
    let low = t.to_lowercase();
    matches!(low.as_str(), "help" | "status" | "new" | "hi" | "hello").then(|| {
        let name = if low.starts_with('h') {
            "help".into()
        } else {
            low
        };
        (name, String::new())
    })
}

impl Mattermost {
    /// The bot's work until it's stopped: the live connection, and a look for messages while there's none.
    pub(crate) async fn talk(self: Arc<Self>, id: String, stop: CancellationToken) {
        let (Ok(s), tell) = (self.server(&id), |state: &str, why: &str| {
            self.set_live(&id, |l| {
                l.bot = state.into();
                l.bot_error = why.into();
            });
        }) else {
            return;
        };
        let Some(bot) = s.bot.clone() else { return };
        let client = match self.client(&s, Whose::Bot) {
            Ok(c) => c,
            Err(e) => return tell("refused", &e),
        };
        let (questions, waiting) = mpsc::channel(QUEUED);
        let mut t = Talk {
            fusion: &self,
            id: &id,
            client: &client,
            bot: bot.clone(),
            questions,
            seen: VecDeque::new(),
            stop: &stop,
        };
        let work = async {
            let mut wait = self.timing.backoff.0;
            let mut told = String::new();
            loop {
                let began = Instant::now();
                let why = match client.socket().await {
                    Ok(mut live) => {
                        // (what came while there was no connection)
                        let caught = t.catch_up().await;
                        if caught.is_ok() {
                            tell("on", "");
                        }
                        match caught {
                            Ok(()) => t.listen(&mut live).await,
                            Err(e) => e,
                        }
                    }
                    Err(e) => match t.catch_up().await {
                        // answered all the same, only a little later
                        Ok(()) => {
                            tell("on", "");
                            e.said
                        }
                        Err(why) => why,
                    },
                };
                if stop.is_cancelled() {
                    return;
                }
                if client.me().await.is_err_and(|e| e.refused()) {
                    return tell(
                        "refused",
                        "The server doesn't take the bot's token any more. Paste a new one.",
                    );
                }
                // (a server behind a proxy that takes no live connections says so each time)
                if told != why {
                    self.say(&format!("{}'s live connection: {why}", s.name));
                    told = why;
                }
                if began.elapsed() > Duration::from_secs(60) {
                    wait = self.timing.backoff.0;
                }
                let until = Instant::now() + wait;
                while Instant::now() < until {
                    let left = until.saturating_duration_since(Instant::now());
                    if pause(&stop, left.min(self.timing.poll)).await {
                        return;
                    }
                    match t.catch_up().await {
                        Ok(()) => tell("on", ""),
                        Err(e) => tell("retrying", &e),
                    }
                }
                wait = (wait * 2).min(self.timing.backoff.1);
            }
        };
        tokio::select! {
            () = work => {}
            () = self.answers(&id, &client, &bot, waiting, &stop) => {}
        }
    }

    /// Questions, one at a time, in the order they came.
    async fn answers(
        &self,
        id: &str,
        client: &Client,
        bot: &Person,
        mut waiting: mpsc::Receiver<Question>,
        stop: &CancellationToken,
    ) {
        loop {
            let q = tokio::select! {
                () = stop.cancelled() => return,
                q = waiting.recv() => match q { Some(q) => q, None => return },
            };
            let chat = self
                .server(id)
                .ok()
                .and_then(|s| s.chats.get(&q.key).copied());
            let typing = || async {
                let _ = client.typing(&bot.id, &q.channel, &q.root).await;
            };
            let got = ask::ask(
                &self.api,
                &q.text,
                chat,
                self.timing.answer,
                self.timing.typing,
                stop,
                typing,
            )
            .await;
            let said = match got {
                Ok(None) => return,
                Ok(Some(a)) => {
                    // (`!new` while it was being answered: the conversation stays ended)
                    let kept = self.change_server(id, |s| {
                        if s.chats.get(&q.key).copied() == chat
                            && let Some(c) = a.chat
                        {
                            if s.chats.len() >= 1000 {
                                s.chats.pop_first();
                            }
                            s.chats.insert(q.key.clone(), c);
                        }
                        Ok(())
                    });
                    if let Err(e) = kept {
                        self.say(&e);
                    }
                    if a.text.is_empty() {
                        "Fusion had no answer to that.".to_string()
                    } else {
                        words::with_sources(&a.text, Some(&a.sources))
                    }
                }
                Err(e) => format!(
                    "Fusion couldn't answer that: {}. Try `!search` with a few words instead.",
                    words::trim_dot(&e)
                ),
            };
            self.reply(client, &q.channel, &q.root, &said).await;
        }
    }

    /// Markdown to a channel, in as many messages as it takes.
    async fn reply(&self, client: &Client, channel: &str, root: &str, markdown: &str) {
        let safe = plain::quiet(&self.host.screen(markdown));
        for piece in format::pieces_of(&safe, LONGEST) {
            if let Err(e) = client.post(channel, root, &piece).await {
                self.say(&format!("a reply wasn't sent: {e}"));
                return;
            }
        }
    }
}

impl Talk<'_> {
    /// Events as they come, until the connection ends: why it did.
    async fn listen(&mut self, live: &mut Socket) -> String {
        if let Err(e) = live.send(Frame::text(self.client.hello())).await {
            return e.to_string();
        }
        let mut heard = Instant::now();
        loop {
            let next = tokio::select! {
                () = self.stop.cancelled() => {
                    let _ = live.close(None).await;
                    return String::new();
                }
                n = tokio::time::timeout(Duration::from_secs(30), live.next()) => n,
            };
            let frame = match next {
                // (a connection that died without saying so)
                Err(_) if heard.elapsed() > Duration::from_secs(100) => {
                    return "it went quiet".into();
                }
                Err(_) => {
                    if let Err(e) = live.send(Frame::Ping(Vec::new().into())).await {
                        return e.to_string();
                    }
                    continue;
                }
                Ok(None) => return "the server closed it".into(),
                Ok(Some(Err(e))) => return e.to_string(),
                Ok(Some(Ok(f))) => f,
            };
            heard = Instant::now();
            let Frame::Text(t) = frame else { continue };
            let Ok(v) = serde_json::from_str::<Value>(&t) else {
                continue;
            };
            if v["event"] != "posted" {
                continue;
            }
            let kind = v["data"]["channel_type"].as_str().unwrap_or_default();
            // (the message is JSON inside the JSON)
            if let Some(Ok(p)) = v["data"]["post"].as_str().map(serde_json::from_str::<Post>) {
                self.hear(&p, kind).await;
            }
        }
    }

    /// What was said to the bot while there was no live connection.
    async fn catch_up(&mut self) -> Result<(), String> {
        let s = self.fusion.server(self.id)?;
        let heard = crate::lock(&self.fusion.state)
            .servers
            .get(self.id)
            .map_or(0, |h| h.heard)
            .max(ms() - OLDEST);
        let mut missed: Vec<(Post, String)> = Vec::new();
        for c in self.client.channels().await.map_err(|e| e.said)? {
            if c.last_post_at <= heard || !(c.kind == "D" || s.mentions) {
                continue;
            }
            let posts = self.client.since(&c.id, heard).await.map_err(|e| e.said)?;
            missed.extend(
                posts
                    .into_iter()
                    .filter(|p| p.create_at > heard)
                    .map(|p| (p, c.kind.clone())),
            );
        }
        missed.sort_by_key(|(p, _)| p.create_at);
        for (p, kind) in &missed {
            self.hear(p, kind).await;
        }
        Ok(())
    }

    /// One message, once.
    async fn hear(&mut self, p: &Post, kind: &str) {
        let Ok(s) = self.fusion.server(self.id) else {
            return;
        };
        // (every channel the bot is in tells it everything: only what may be for it is looked at)
        if kind != "D" && !s.mentions {
            return;
        }
        if self.seen.contains(&p.id) {
            return;
        }
        self.seen.push_back(p.id.clone());
        if self.seen.len() > REMEMBERED {
            self.seen.pop_front();
        }
        let kept = self.fusion.with_state(|st| {
            let h = st.servers.entry(self.id.to_string()).or_default();
            h.heard = h.heard.max(p.create_at);
        });
        if let Err(e) = kept {
            self.fusion.say(&e);
        }
        if p.user_id == self.bot.id || p.delete_at != 0 || !p.kind.is_empty() || p.by_program() {
            return;
        }
        if kind == "D" {
            self.direct(&s, p).await;
        } else if s.answers(&p.user_id)
            && let Some(text) = mentioned(&p.message, &self.bot.username)
        {
            // in a thread of its own, or the one it was said in
            let root = if p.root_id.is_empty() {
                &p.id
            } else {
                &p.root_id
            };
            self.allowed(p, root, &format!("{}:{root}", p.user_id), &text)
                .await;
        }
    }

    async fn direct(&self, s: &Server, p: &Post) {
        if self.paired(s, p).await {
            return;
        }
        if !s.answers(&p.user_id) {
            if self
                .fusion
                .strangers
                .answer(&format!("{}:{}", self.id, p.user_id))
            {
                self.say(p, &p.root_id, STRANGER).await;
            }
            return;
        }
        self.allowed(p, &p.root_id, &p.user_id, &p.message).await;
    }

    async fn say(&self, p: &Post, root: &str, text: &str) {
        self.fusion
            .reply(self.client, &p.channel_id, root, text)
            .await;
    }

    /// The settings page's code, sent to the bot: this is the owner.
    async fn paired(&self, s: &Server, p: &Post) -> bool {
        let code = p.message.trim();
        let valid = |s: &Server| {
            s.pairing
                .as_ref()
                .is_some_and(|c| now() < c.until && same(&c.code, code))
        };
        if !valid(s) {
            return false;
        }
        let who = match self.client.users(std::slice::from_ref(&p.user_id)).await {
            Ok(u) if u.first().is_some_and(|u| !u.is_bot) => crate::person(&u[0]),
            _ => return false,
        };
        let name = who.name.clone();
        let linked = self.fusion.change_server(self.id, |s| {
            // (looked at again: a code works once)
            let ok = valid(s);
            if ok {
                s.owner = Some(who);
                s.pairing = None;
            }
            Ok(ok)
        });
        match linked {
            Ok(true) => {
                self.fusion.say(&format!("{name} is linked"));
                let hello = format!(
                    "Linked to Fusion on {}. Ask me anything that's in your library, or type `help`.",
                    self.fusion.hostname
                );
                self.say(p, &p.root_id, &hello).await;
                true
            }
            Ok(false) => false,
            Err(e) => {
                self.fusion.say(&e);
                false
            }
        }
    }

    /// A message from somebody the bot answers.
    async fn allowed(&self, p: &Post, root: &str, key: &str, text: &str) {
        let help = format!(
            "I'm Fusion on {}. Ask me a question and I answer from the library there; another question goes on from the last.\n\n\
             - `!search words`: recordings with those words\n\
             - `!status`: what Fusion is doing now\n\
             - `!new`: start a new conversation\n\
             - `help`: this message\n\n\
             I only read: nothing in the library is changed from here.",
            self.fusion.hostname
        );
        let said = match command(text) {
            Some((n, _)) if n == "help" => help,
            Some((n, _)) if n == "new" => {
                match self.fusion.change_server(self.id, |s| {
                    s.chats.remove(key);
                    Ok(())
                }) {
                    Ok(()) => "A new conversation: your next question starts it.".into(),
                    Err(e) => e,
                }
            }
            Some((n, w)) if n == "search" => {
                if w.is_empty() {
                    "Say what to look for: `!search budget meeting`".into()
                } else {
                    let q = [("q", w.as_str()), ("per", "5")];
                    match self.fusion.api.get("/api/search/all", &q).await {
                        Ok(v) => plain::from_html(&words::search_html(&v, &w)),
                        Err(e) => format!("The search didn't work: {}.", words::trim_dot(&e)),
                    }
                }
            }
            Some((n, _)) if n == "status" => {
                let watch = self.fusion.api.get("/api/watch", &[]).await;
                let jobs = self.fusion.api.get("/api/jobs", &[]).await;
                plain::from_html(&words::status_html(&watch, &jobs))
            }
            Some((n, _)) => format!(
                "There's no `!{}`. Type `help` for what there is.",
                n.replace('`', "")
            ),
            None if text.trim().is_empty() => {
                if p.file_ids.iter().flatten().next().is_some() {
                    "I read words, not files. To bring a file into Fusion, add it there, or choose the channel it's in."
                        .into()
                } else {
                    help
                }
            }
            None => {
                let q = Question {
                    channel: p.channel_id.clone(),
                    root: root.to_string(),
                    key: key.to_string(),
                    text: text.trim().to_string(),
                };
                if self.questions.try_send(q).is_ok() {
                    return;
                }
                "Still working on earlier questions: send this one again in a while.".into()
            }
        };
        self.say(p, root, &said).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mention_is_the_whole_name() {
        let m = |t: &str| mentioned(t, "fusion");
        assert_eq!(m("@fusion who called?").as_deref(), Some("who called?"));
        assert_eq!(
            m("Hey @Fusion, who called?").as_deref(),
            Some("Hey , who called?")
        );
        assert_eq!(m("@fusion: who").as_deref(), Some("who"));
        assert_eq!(m("ask @fusion.").as_deref(), Some("ask ."));
        assert_eq!(m("@fusionist hello"), None);
        assert_eq!(m("me@fusion.example"), None);
        assert_eq!(m("@fusion.test hello"), None);
        assert_eq!(m("fusion"), None);
        assert!(m("İ @fusion hi").is_some());
    }

    #[test]
    fn commands() {
        assert_eq!(
            command("!search my lease"),
            Some(("search".into(), "my lease".into()))
        );
        assert_eq!(command(" Help "), Some(("help".into(), String::new())));
        assert_eq!(command("hello"), Some(("help".into(), String::new())));
        assert_eq!(command("help me find the lease"), None);
        assert_eq!(command("search for my lease"), None);
        assert_eq!(command("!"), None);
    }
}
