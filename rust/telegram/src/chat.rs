//! Messages to the bot: linking (`/start <code>` from a private chat while the code is valid), the owner's
//! commands and questions, and the one short reply anyone else gets (at most once an hour per chat). Nothing a
//! stranger sends is acted on.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Instant;

use serde_json::{Value, json};
use tokio::sync::mpsc;

use crate::bot::{CallbackQuery, Message};
use crate::format::{self, escape};
use crate::settings::{Owner, now, same};
use crate::{RunCtx, Telegram, lock};

/// A question from the owner, waiting its turn.
pub(crate) struct Question {
    pub chat: i64,
    pub text: String,
}

pub(crate) const STRANGER: &str = "This is a private Fusion bot.";

/// A command and what follows it (`/search@pytts_bot budget` is ("search", "budget")); None: not a command.
pub(crate) fn command(text: &str) -> Option<(String, String)> {
    let rest = text.trim().strip_prefix('/')?;
    let (word, arg) = rest
        .split_once(char::is_whitespace)
        .map_or((rest, ""), |(w, a)| (w, a.trim()));
    let name = word.split_once('@').map_or(word, |(n, _)| n);
    Some((name.to_ascii_lowercase(), arg.to_string()))
}

/// An error as one plain sentence, pointing at /search.
fn couldnt(why: &str) -> String {
    let why = why.trim().trim_end_matches('.');
    format!("Fusion couldn't answer that: {why}. Try /search with a few words instead.")
}

fn trim_dot(text: &str) -> &str {
    text.trim().trim_end_matches('.')
}

/// The answer, with the recordings it cites (Ask's citations read [#12 @ 00:03:21]).
fn with_sources(answer: &str, sources: Option<&Value>) -> String {
    let list: Vec<String> = sources
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|s| {
                    let id = s.get("id")?.as_i64()?;
                    let name = s.get("name").and_then(Value::as_str).unwrap_or("").trim();
                    Some(format!("- #{id} {name}").trim_end().to_string())
                })
                .collect()
        })
        .unwrap_or_default();
    if list.is_empty() {
        answer.to_string()
    } else {
        format!("{answer}\n\n**Sources**\n{}", list.join("\n"))
    }
}

fn num(v: &Value, k: &str) -> i64 {
    v.get(k).and_then(Value::as_i64).unwrap_or(0)
}

/// /search's answer: how many recordings match and the first five, each with its name, date, the time of the
/// line found and the line (its words in bold).
pub(crate) fn search_html(v: &Value, words: &str) -> String {
    let results: &[Value] = v
        .get("results")
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice);
    let shown = results.len().min(5);
    let total = v
        .get("total")
        .and_then(Value::as_u64)
        .and_then(|t| usize::try_from(t).ok())
        .unwrap_or(results.len());
    let quoted = format!("“{}”", escape(words));
    if shown == 0 {
        return format!("Nothing found for {quoted}.");
    }
    let mut out = if total > shown {
        format!("{total} recordings match {quoted}; the first {shown}:")
    } else if total == 1 {
        format!("1 recording matches {quoted}:")
    } else {
        format!("{total} recordings match {quoted}:")
    };
    for (i, r) in results.iter().take(shown).enumerate() {
        let title = r
            .get("title")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|t| !t.is_empty());
        let name = title
            .or_else(|| r.get("name").and_then(Value::as_str))
            .unwrap_or("?");
        let mut head = format!("{}. <b>{}</b>", i + 1, escape(name));
        if let Some(d) = r
            .get("dated")
            .and_then(Value::as_f64)
            .map(format::date)
            .filter(|d| !d.is_empty())
        {
            head.push_str(&format!(" · {d}"));
        }
        let snip = r
            .get("snippets")
            .and_then(Value::as_array)
            .and_then(|s| s.first());
        if let Some(t0) = snip.and_then(|s| s.get("t0")).and_then(Value::as_f64) {
            head.push_str(&format!(" · at {}", format::clock(t0)));
        }
        out.push_str("\n\n");
        out.push_str(&head);
        if let Some(s) = snip {
            out.push('\n');
            if let Some(who) = s
                .get("speaker")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|w| !w.is_empty())
            {
                out.push_str(&format!("{}: ", escape(who)));
            }
            out.push_str(&format::snippet_html(
                s.get("html").and_then(Value::as_str).unwrap_or(""),
            ));
        }
    }
    out
}

/// /status's answer: the transcription (paused, the run going on, what waits) and the jobs running, from the
/// watched folders' route and the jobs' route.
pub(crate) fn status_html(watch: &Result<Value, String>, jobs: &Result<Value, String>) -> String {
    let mut lines: Vec<String> = Vec::new();
    match watch {
        Ok(w) => match w.get("status").filter(|s| s.is_object()) {
            None => lines.push("Watching folders is off: nothing is transcribed by itself.".into()),
            Some(st) => {
                if st.get("paused").and_then(Value::as_bool) == Some(true) {
                    lines.push("<b>Transcription is paused.</b>".into());
                }
                match st.get("running").filter(|r| r.is_object()) {
                    Some(r) => {
                        let current = r
                            .get("current")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .trim();
                        let name = current.rsplit(['/', '\\']).next().unwrap_or(current);
                        let mut line = format!(
                            "Transcribing: {} of {} done in this run",
                            num(r, "done"),
                            num(r, "files")
                        );
                        if !name.is_empty() {
                            line.push_str(&format!(", now {}", escape(name)));
                        }
                        lines.push(format!("{line}."));
                    }
                    None => lines.push("Not transcribing now.".into()),
                }
                let waiting: Vec<String> = [
                    ("queued", "queued"),
                    ("settling", "still being written"),
                    ("waiting", "waiting to be fetched"),
                ]
                .iter()
                .filter(|(k, _)| num(st, k) > 0)
                .map(|(k, what)| format!("{} {what}", num(st, k)))
                .collect();
                if !waiting.is_empty() {
                    lines.push(format!("Recordings: {}.", waiting.join(", ")));
                }
            }
        },
        Err(e) => lines.push(format!(
            "The transcription's state isn't available: {}.",
            escape(trim_dot(e))
        )),
    }
    match jobs {
        Ok(Value::Array(list)) => {
            let running: Vec<String> = list
                .iter()
                .filter(|j| j.get("status").and_then(Value::as_str) == Some("running"))
                .map(|j| {
                    let kind = j.get("kind").and_then(Value::as_str).unwrap_or("job");
                    let title = j
                        .get("title")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|t| !t.is_empty());
                    match title {
                        Some(t) => format!("• {} ({})", escape(t), escape(kind)),
                        None => format!("• {}", escape(kind)),
                    }
                })
                .collect();
            if running.is_empty() {
                lines.push("No jobs are running.".into());
            } else {
                lines.push(format!("Jobs running: {}", running.len()));
                lines.extend(running);
            }
        }
        Ok(_) => {}
        Err(e) => lines.push(format!(
            "The jobs aren't available: {}.",
            escape(trim_dot(e))
        )),
    }
    lines.join("\n")
}

impl Telegram {
    /// What the bot does, for /help (and the owner's /start).
    fn help(&self) -> String {
        format!(
            "This bot is Fusion on {}. Send a question and Fusion answers from your recordings, as its Ask page \
             does; another question continues the conversation.\n\n\
             /search words: recordings with those words\n\
             /status: what Fusion is doing now\n\
             /new: start a new conversation\n\
             /help: this message\n\n\
             Fusion's alerts come here too: which ones is set in Fusion's Settings, under Telegram.",
            self.hostname
        )
    }

    /// A button pressed: an approval's Approve or Reject, from the owner only, recorded through the app's own API
    /// (which wakes the run and updates this message). Anyone else's press is refused and changes nothing.
    pub(crate) async fn on_button(self: &Arc<Self>, run: &Arc<RunCtx>, c: CallbackQuery) {
        let owner = lock(&self.settings).chat.as_ref().map(|o| o.id);
        let mine = owner
            .is_some_and(|o| c.from.id == o && c.message.as_ref().is_none_or(|m| m.chat.id == o));
        let said = if !mine {
            STRANGER.to_string()
        } else if let Some((id, approve)) = c.data.as_deref().and_then(crate::approval_of) {
            let who = match c.from.username.as_deref() {
                Some(u) if !u.is_empty() => format!("@{u} (Telegram)"),
                _ if !c.from.first_name.is_empty() => format!("{} (Telegram)", c.from.first_name),
                _ => "you (Telegram)".to_string(),
            };
            let body = json!({"approve": approve, "via": "telegram", "by": who});
            match self
                .api
                .post(&format!("/api/approvals/{id}/answer"), &body)
                .await
            {
                Ok(v) if v["approval"]["flow"] == "assistant" && approve => {
                    "Allowed: the assistant goes on.".to_string()
                }
                Ok(v) if v["approval"]["flow"] == "assistant" => {
                    "Not allowed: the assistant won't do it.".to_string()
                }
                Ok(v) if v["approval"]["state"] == "pending" => {
                    "Recorded. More people have to answer before the flow goes on.".to_string()
                }
                Ok(_) if approve => "Approved: the flow goes on.".to_string(),
                Ok(_) => "Rejected: the flow takes the rejected branch.".to_string(),
                Err(e) => format!("Not recorded: {}", trim_dot(&e)),
            }
        } else {
            "This button isn't one Fusion knows.".to_string()
        };
        if let Err(e) = run.bot.answer_callback(&c.id, &said).await {
            self.say(&format!("Telegram: a button press wasn't answered: {e}"));
        }
    }

    fn is_owner(&self, m: &Message) -> bool {
        let s = lock(&self.settings);
        s.chat.as_ref().is_some_and(|o| {
            m.chat.kind == "private"
                && m.chat.id == o.id
                && m.from.as_ref().is_some_and(|f| f.id == o.id)
        })
    }

    /// Plain text to a chat (a failure is only logged).
    async fn reply(&self, run: &RunCtx, chat: i64, text: &str) {
        if let Err(e) = self.send_text(&run.bot, chat, text).await {
            self.say(&format!("Telegram: a reply wasn't sent: {e}"));
        }
    }

    async fn reply_html(&self, run: &RunCtx, chat: i64, html: &str) {
        if let Err(e) = self
            .send_html(&run.bot, chat, html, &format::strip(html))
            .await
        {
            self.say(&format!("Telegram: a reply wasn't sent: {e}"));
        }
    }

    /// One message from Telegram.
    pub(crate) async fn on_message(self: &Arc<Self>, run: &Arc<RunCtx>, m: Message) {
        let text = m.text.clone().unwrap_or_default();
        let cmd = command(&text);
        if let Some((name, code)) = &cmd
            && name == "start"
            && !code.is_empty()
            && self.link(run, &m, code).await
        {
            return;
        }
        if !self.is_owner(&m) {
            self.stranger(run, m.chat.id).await;
            return;
        }
        let chat = m.chat.id;
        match cmd {
            Some((name, _)) if name == "start" || name == "help" => {
                self.reply(run, chat, &self.help()).await
            }
            Some((name, _)) if name == "new" => {
                self.conversation.fetch_add(1, Ordering::SeqCst);
                match self.update(|s| s.ask_chat = None) {
                    Ok(()) => {
                        self.reply(
                            run,
                            chat,
                            "A new conversation: your next question starts it.",
                        )
                        .await
                    }
                    Err(e) => {
                        self.reply(run, chat, &format!("That didn't work: {}.", trim_dot(&e)))
                            .await
                    }
                }
            }
            Some((name, words)) if name == "search" => {
                let (me, run) = (self.clone(), run.clone());
                tokio::spawn(async move { me.search(&run, chat, &words).await });
            }
            Some((name, _)) if name == "status" => {
                let (me, run) = (self.clone(), run.clone());
                tokio::spawn(async move { me.status(&run, chat).await });
            }
            Some((name, _)) => {
                self.reply(
                    run,
                    chat,
                    &format!("Fusion has no /{name}. /help lists what it does."),
                )
                .await;
            }
            None if text.trim().is_empty() => {
                self.reply(
                    run,
                    chat,
                    "Fusion reads text messages: send a question, or /help.",
                )
                .await;
            }
            None => {
                let q = Question {
                    chat,
                    text: text.trim().to_string(),
                };
                if run.questions.try_send(q).is_err() {
                    self.reply(run, chat, "Fusion is still working on your earlier questions: send this one again in a while.")
                        .await;
                }
            }
        }
    }

    /// `/start <code>` from a private chat while the code is valid: that chat becomes the owner (the code is
    /// used up). False when it doesn't link.
    async fn link(&self, run: &RunCtx, m: &Message, code: &str) -> bool {
        if m.chat.kind != "private" {
            return false;
        }
        let Some(from) = m.from.as_ref().filter(|u| !u.is_bot && u.id == m.chat.id) else {
            return false;
        };
        let at = now();
        let linked = self.update(|s| {
            let ok = s.pairing_at(at).is_some_and(|p| same(&p.code, code));
            if ok {
                s.chat = Some(Owner {
                    id: m.chat.id,
                    first_name: from.first_name.clone(),
                    username: from.username.clone().unwrap_or_default(),
                    linked_at: at,
                });
                s.pairing = None;
                s.ask_chat = None;
            }
            ok
        });
        match linked {
            Ok(true) => {
                self.conversation.fetch_add(1, Ordering::SeqCst);
                lock(&self.strangers).remove(&m.chat.id);
                self.say(&format!(
                    "Telegram: linked to {} (chat {})",
                    from.first_name, m.chat.id
                ));
                let hello = format!(
                    "Linked to Fusion on {}. You'll get alerts here; send a question to ask Fusion.",
                    self.hostname
                );
                self.reply(run, m.chat.id, &hello).await;
                true
            }
            Ok(false) => false,
            Err(e) => {
                self.say(&format!("Telegram: a chat couldn't be linked: {e}"));
                false
            }
        }
    }

    /// Someone who isn't the owner: one short reply, at most once an hour per chat (and none to new chats while a
    /// thousand were answered within the hour).
    async fn stranger(&self, run: &RunCtx, chat: i64) {
        let now = Instant::now();
        let quiet = self.timing.stranger;
        let answer = {
            let mut seen = lock(&self.strangers);
            if seen.len() >= 1000 {
                seen.retain(|_, at| now.duration_since(*at) < quiet);
            }
            match seen.get(&chat) {
                Some(at) if now.duration_since(*at) < quiet => false,
                None if seen.len() >= 1000 => false,
                _ => {
                    seen.insert(chat, now);
                    true
                }
            }
        };
        if answer {
            self.reply(run, chat, STRANGER).await;
        }
    }

    /// The owner's questions, one at a time, in the order sent.
    pub(crate) async fn questions(
        self: Arc<Self>,
        run: Arc<RunCtx>,
        mut asked: mpsc::Receiver<Question>,
    ) {
        loop {
            let q = tokio::select! {
                () = run.stop.cancelled() => return,
                q = asked.recv() => match q {
                    Some(q) => q,
                    None => return,
                },
            };
            self.answer(&run, q).await;
        }
    }

    /// A question to Ask (POST /api/ai/ask, continuing the conversation), "typing…" while its job runs, then the
    /// answer, cut to Telegram's length; an error as one sentence.
    async fn answer(&self, run: &RunCtx, q: Question) {
        let t = self.timing.clone();
        let conversation = self.conversation.load(Ordering::SeqCst);
        let mut body = json!({"question": q.text});
        if let Some(c) = self.settings_now().ask_chat {
            body["chat_id"] = json!(c);
        }
        let _ = run.bot.typing(q.chat).await;
        let job = match self.api.post("/api/ai/ask", &body).await {
            Ok(v) => match v.get("job").and_then(Value::as_str) {
                Some(j) => j.to_string(),
                None => {
                    return self
                        .reply(run, q.chat, &couldnt("Fusion didn't start the question"))
                        .await;
                }
            },
            Err(e) => return self.reply(run, q.chat, &couldnt(&e)).await,
        };
        let started = Instant::now();
        let mut typed = Instant::now();
        let mut misses = 0u32;
        let outcome: Result<Value, String> = loop {
            if Self::pause(&run.stop, t.job_look).await {
                return;
            }
            if typed.elapsed() >= t.typing {
                let _ = run.bot.typing(q.chat).await;
                typed = Instant::now();
            }
            match self.api.get(&format!("/api/jobs/{job}"), &[]).await {
                Ok(v) => {
                    misses = 0;
                    match v.get("status").and_then(Value::as_str) {
                        Some("done") => break Ok(v.get("result").cloned().unwrap_or(Value::Null)),
                        Some("failed") => {
                            let why = v
                                .get("error")
                                .and_then(Value::as_str)
                                .filter(|e| !e.trim().is_empty());
                            break Err(why.unwrap_or("the question failed").to_string());
                        }
                        Some("cancelled") => break Err("it was stopped in Fusion".into()),
                        _ => {}
                    }
                }
                Err(e) => {
                    misses += 1;
                    if misses >= 30 {
                        break Err(e);
                    }
                }
            }
            if started.elapsed() >= t.job_limit {
                return self
                    .reply(run, q.chat, "This is taking long: Fusion stopped waiting here, and the answer will be in its Ask history.")
                    .await;
            }
        };
        let result = match outcome {
            Ok(r) => r,
            Err(e) => return self.reply(run, q.chat, &couldnt(&e)).await,
        };
        // the conversation goes on from here (unless /new, or a new link, came meanwhile)
        if let Some(c) = result.get("chat_id").and_then(Value::as_i64)
            && self.conversation.load(Ordering::SeqCst) == conversation
            && let Err(e) = self.update(|s| s.ask_chat = Some(c))
        {
            self.say(&format!("Telegram: the conversation wasn't kept: {e}"));
        }
        let answer = result
            .get("answer")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        if answer.is_empty() {
            return self
                .reply(run, q.chat, "Fusion had no answer to that.")
                .await;
        }
        let md = with_sources(answer, result.get("sources"));
        for piece in format::pieces(&md) {
            let html = format::markdown_html(&piece);
            if let Err(e) = self.send_html(&run.bot, q.chat, &html, &piece).await {
                self.say(&format!("Telegram: an answer wasn't sent: {e}"));
                break;
            }
        }
    }

    /// /search: the Search page's search, its first five.
    async fn search(&self, run: &RunCtx, chat: i64, words: &str) {
        let words = words.trim();
        if words.is_empty() {
            return self
                .reply(
                    run,
                    chat,
                    "Send /search and some words, like /search budget meeting.",
                )
                .await;
        }
        match self
            .api
            .get("/api/search", &[("q", words), ("per", "5")])
            .await
        {
            Ok(v) => self.reply_html(run, chat, &search_html(&v, words)).await,
            Err(e) => {
                self.reply(
                    run,
                    chat,
                    &format!("The search didn't work: {}.", trim_dot(&e)),
                )
                .await
            }
        }
    }

    /// /status: what pytts is doing.
    async fn status(&self, run: &RunCtx, chat: i64) {
        let watch = self.api.get("/api/watch", &[]).await;
        let jobs = self.api.get("/api/jobs", &[]).await;
        self.reply_html(run, chat, &status_html(&watch, &jobs))
            .await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_are_read() {
        assert_eq!(
            command("/start abcDEF12"),
            Some(("start".into(), "abcDEF12".into()))
        );
        assert_eq!(
            command("  /Search@pytts_bot   budget  meeting "),
            Some(("search".into(), "budget  meeting".into()))
        );
        assert_eq!(command("/status"), Some(("status".into(), String::new())));
        assert_eq!(command("what about /search?"), None);
        assert_eq!(command("plain question"), None);
    }

    #[test]
    fn errors_are_one_sentence_pointing_at_search() {
        assert_eq!(
            couldnt("AI isn't set up: no API key (Settings)."),
            "Fusion couldn't answer that: AI isn't set up: no API key (Settings). Try /search with a few words instead."
        );
    }

    #[test]
    fn sources_follow_the_answer() {
        let s = json!([{"id": 5, "name": "2023-11-11 Budget review.wav"}, {"id": 7}]);
        assert_eq!(
            with_sources("It was [#5 @ 00:00:02].", Some(&s)),
            "It was [#5 @ 00:00:02].\n\n**Sources**\n- #5 2023-11-11 Budget review.wav\n- #7"
        );
        assert_eq!(with_sources("No sources.", Some(&json!([]))), "No sources.");
    }

    #[test]
    fn search_answers_name_time_and_line() {
        let v = json!({"total": 7, "results": [
            {"id": 5, "name": "2023-11-11 Budget review.wav", "title": null, "dated": 1699693200.0,
             "snippets": [{"idx": 0, "t0": 62.5, "speaker": "Ali", "html": "go through the <mark>budget</mark> &amp; more"}]},
            {"id": 6, "name": "b.wav", "title": "Planning <draft>", "dated": null, "snippets": []}]});
        let html = search_html(&v, "budget");
        assert!(
            html.starts_with("7 recordings match “budget”; the first 2:"),
            "{html}"
        );
        assert!(
            html.contains("1. <b>2023-11-11 Budget review.wav</b> · "),
            "{html}"
        );
        assert!(
            html.contains(" · at 1:02\nAli: go through the <b>budget</b> &amp; more"),
            "{html}"
        );
        assert!(html.contains("2. <b>Planning &lt;draft&gt;</b>"), "{html}");
        assert_eq!(
            search_html(&json!({"total": 0, "results": []}), "x<y"),
            "Nothing found for “x&lt;y”."
        );
    }

    #[test]
    fn status_says_what_runs() {
        let watch = Ok(
            json!({"active": true, "status": {"paused": true, "queued": 5, "settling": 0, "waiting": 2,
            "running": {"files": 10, "done": 3, "current": "/rec/2024/call one.m4a"}}}),
        );
        let jobs = Ok(
            json!([{"kind": "ask", "title": "Who went to Lahore?", "status": "running"},
                             {"kind": "workflow", "title": "Summary", "status": "done"}]),
        );
        let html = status_html(&watch, &jobs);
        assert_eq!(
            html,
            "<b>Transcription is paused.</b>\nTranscribing: 3 of 10 done in this run, now call one.m4a.\n\
             Recordings: 5 queued, 2 waiting to be fetched.\nJobs running: 1\n• Who went to Lahore? (ask)"
        );
        let html = status_html(
            &Ok(json!({"active": false, "status": null})),
            &Err("Fusion didn't answer".into()),
        );
        assert_eq!(
            html,
            "Watching folders is off: nothing is transcribed by itself.\nThe jobs aren't available: Fusion didn't answer."
        );
    }
}
