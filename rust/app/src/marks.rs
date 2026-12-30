//! The marks on the bar's buttons (`GET /api/marks`): for each part of the app, what waits for the person (red), what
//! waits for an agent, and which agents are at work there now.
//!
//! - What waits for the person is only what's new or due: unread email, an invitation without an answer, a to-do due
//!   today, a step that needs a yes, a recording that failed. What could be sorted some day (voices without a name,
//!   pairs to judge) isn't counted, or the mark would never go away; To review has it all.
//! - An agent at work is the assistant or Ask doing something, an app connected over MCP, or a job of the AI's. The
//!   part is worked out from the route it calls (`part_of`), so a new route of a part needs nothing here.
//!
//! The parts are the places of `web/src/shell/places.ts`, by their ids. Open pages hear `{"type": "marks"}` on
//! `/api/events` when an agent starts, and ask again.

use std::collections::BTreeMap;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use axum::Router;
use axum::extract::State;
use axum::http::{HeaderMap, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use fusion_actions::Call;
use fusion_config::Env;
use serde::Serialize;
use serde_json::{Value, json};

use crate::guard::Guard;
use crate::original::Original;

/// The route this module serves (the action catalogue reads it).
#[expect(
    dead_code,
    reason = "read by rust/tools/actions_routes.py, not by the app"
)]
pub const ROUTES: [&str; 1] = ["GET /api/marks"];

/// How long an agent is still shown after its step: most take a few milliseconds, too short to see.
const LINGER: Duration = Duration::from_secs(5);
/// What waits for the person is counted again after this long, or after twenty times as long as counting took.
const FRESH: Duration = Duration::from_secs(3);

/// Something that waits: how much, in words, and the page that shows it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Wait {
    pub n: u64,
    pub what: String,
    pub href: &'static str,
}

/// One part's marks.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Marks {
    /// What waits for the person.
    pub you: Vec<Wait>,
    /// What came in and waits for an agent to look at.
    pub agent: Vec<Wait>,
    /// The agents at work.
    pub working: Vec<String>,
}

type Parts = BTreeMap<&'static str, Marks>;

/// The part of the app a route belongs to; none for what is the app's own (settings, storage, the computer).
pub fn part_of(path: &str) -> Option<&'static str> {
    let mut words = path
        .trim_start_matches('/')
        .split(['/', '?'])
        .skip_while(|w| *w == "api");
    let first = words.next()?;
    Some(match first {
        "mail" => "email",
        "people" | "voices" | "voice" | "voice-rules" | "speakers" | "faces" | "family"
        | "papers" | "contacts" | "catch-up" | "dates" | "graph" | "ontology" => "people",
        "calendar" | "day" => "calendar",
        "todos" => "todos",
        "gallery" | "photo" | "photos" | "pictures" | "scenes" => "photos",
        "collections" => "collections",
        "files"
        | "folders"
        | "resources"
        | "my-notes"
        | "notes"
        | "highlights"
        | "resource-highlights"
        | "resource-comments"
        | "pages"
        | "docs"
        | "homes"
        | "kinds"
        | "tags"
        | "fields"
        | "data"
        | "library"
        | "feeds"
        | "links"
        | "sql" => "docs",
        "watch" | "recorder" | "capture" | "clips" | "dictionary" | "import" | "failed"
        | "sent" | "phones" | "triage" => "capture",
        "flows" | "approvals" | "hooks" | "functions" | "marketplace" | "plugins" | "agents" => {
            "automate"
        }
        "datasets" | "same" | "prefer" | "chunks" | "topic-data" | "bench" | "evals"
        | "learning" | "tune" | "mine" | "playground" | "prompts" | "refine" => "teach",
        "ask" | "chats" => "chats",
        "search" | "find" | "noticed" | "briefing" | "made" | "write" | "decide" | "compare"
        | "tone" | "talk" => "home",
        _ => return None,
    })
}

/// The part a job of the AI's works in, and what it's called there; none for other jobs.
fn part_of_job(kind: &str) -> Option<&'static str> {
    Some(match kind {
        "graph" | "profile" | "catchup" | "papers" => "people",
        "workflow" | "ai_fix" | "facts" | "homes" | "kinds" => "docs",
        "ask" | "research" | "chats" => "chats",
        "noticed" => "home",
        "learning" | "your_model" => "teach",
        _ => return None,
    })
}

/// The part an outside app's tool looks at.
fn part_of_tool(tool: &str) -> &'static str {
    let has = |words: &[&str]| words.iter().any(|w| tool.contains(w));
    if has(&["dataset", "example", "learning"]) {
        "teach"
    } else if has(&["chat"]) {
        "chats"
    } else if has(&[
        "person",
        "speaker",
        "graph",
        "family",
        "catch_up",
        "dossier",
        "face",
        "list_documents",
    ]) {
        "people"
    } else if has(&["picture", "scene", "video"]) {
        "photos"
    } else if has(&["collection"]) {
        "collections"
    } else if has(&["conversation"]) {
        "email"
    } else if has(&["get_day"]) {
        "calendar"
    } else {
        "docs"
    }
}

// -------------------------------------------------------------------------------------------- agents at work

struct AtWork {
    id: u64,
    part: &'static str,
    who: String,
    /// When it stopped being at work; none while it is.
    gone: Option<Instant>,
}

#[derive(Default)]
struct Board {
    next: u64,
    all: Vec<AtWork>,
}

impl Board {
    /// Its number, and whether that's news: this agent wasn't shown there yet.
    fn start(&mut self, part: &'static str, who: &str, now: Instant) -> (u64, bool) {
        self.sweep(now);
        let news = !self.all.iter().any(|a| a.part == part && a.who == who);
        self.next += 1;
        self.all.push(AtWork {
            id: self.next,
            part,
            who: who.to_string(),
            gone: None,
        });
        (self.next, news)
    }

    fn stop(&mut self, id: u64, now: Instant) {
        if let Some(a) = self.all.iter_mut().find(|a| a.id == id) {
            a.gone = Some(now + LINGER);
        }
    }

    fn sweep(&mut self, now: Instant) {
        self.all.retain(|a| a.gone.is_none_or(|t| t > now));
    }

    fn shown(&mut self, now: Instant) -> Vec<(&'static str, String)> {
        self.sweep(now);
        self.all.iter().map(|a| (a.part, a.who.clone())).collect()
    }
}

static BOARD: Mutex<Board> = Mutex::new(Board {
    next: 0,
    all: Vec::new(),
});

fn board() -> std::sync::MutexGuard<'static, Board> {
    BOARD.lock().unwrap_or_else(PoisonError::into_inner)
}

/// An agent at work in a part of the app, until this is dropped.
pub struct Working(u64);

impl Drop for Working {
    fn drop(&mut self) {
        board().stop(self.0, Instant::now());
    }
}

/// Says that an agent is at work in a part of the app while what's returned is kept.
pub fn working(part: &'static str, who: &str) -> Working {
    let (id, news) = board().start(part, who, Instant::now());
    if news {
        tell();
    }
    Working(id)
}

/// An outside app used a tool.
pub fn outside(tool: &str) {
    drop(working(part_of_tool(tool), "A connected app"));
}

/// Tells the open pages to ask again.
pub fn tell() {
    if crate::units::fusion_reads::someone_listens() {
        let p = crate::place::get();
        fusion_reads::api::shared(p.env.clone(), p.config.clone(), p.db.clone()).publish(
            &fusion_reads::py::dict([("type", pycompat::Py::Str("marks".into()))]),
        );
    }
}

// ----------------------------------------------------------------------------------- what waits for the person

fn said(n: u64, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

fn len(v: &Value) -> u64 {
    v.as_array().map_or(0, |a| a.len() as u64)
}

/// The answers of the app's own routes, as `answers` asks for them.
struct Answers {
    mail: Value,
    papers: Value,
    due: Value,
    calendar: Value,
    todos: Value,
    collections: Value,
    approvals: Value,
    datasets: Value,
    alerts: Value,
    jobs: Value,
    /// The owner's agents: `areas`, by the part each looks at.
    agents: Value,
}

/// The parts an agent can say it looks at.
const PARTS: [&str; 12] = [
    "home",
    "people",
    "email",
    "docs",
    "chats",
    "calendar",
    "todos",
    "photos",
    "collections",
    "capture",
    "automate",
    "teach",
];

fn waits(a: &Answers) -> Parts {
    let mut out = Parts::new();
    let mut add = |part: &'static str, n: u64, one: &str, many: &str, href: &'static str| {
        if n > 0 {
            out.entry(part).or_default().you.push(Wait {
                n,
                what: said(n, one, many),
                href,
            });
        }
    };
    let unread = a.mail["unread"]["primary"].as_u64().unwrap_or(0);
    add("email", unread, "unread email", "unread emails", "/inbox");
    add(
        "people",
        len(&a.papers["items"]),
        "document to file",
        "documents to file",
        "/papers",
    );
    add(
        "people",
        len(&a.due["items"]),
        "document running out",
        "documents running out",
        "/papers",
    );
    add(
        "calendar",
        len(&a.calendar["invitations"]),
        "invitation to answer",
        "invitations to answer",
        "/calendar",
    );
    let today = a.todos["today"].as_str().unwrap_or_default();
    let (mut now, mut late) = (0, 0);
    for t in a.todos["todos"].as_array().into_iter().flatten() {
        match t["due"].as_str().filter(|d| !d.is_empty()) {
            Some(d) if d == today => now += 1,
            Some(d) if d < today => late += 1,
            _ => {}
        }
    }
    add("todos", late, "overdue", "overdue", "/todos");
    add("todos", now, "due today", "due today", "/todos");
    let rows = a.collections["collections"]
        .as_array()
        .or(a.collections.as_array());
    let fresh = rows
        .into_iter()
        .flatten()
        .filter(|c| c["new"].as_i64().unwrap_or(0) > 0)
        .count() as u64;
    add(
        "collections",
        fresh,
        "with something new",
        "with something new",
        "/collections",
    );
    add(
        "automate",
        a.approvals["pending"].as_u64().unwrap_or(0),
        "step that needs your OK",
        "steps that need your OK",
        "/approvals",
    );
    let check: u64 = a.datasets["datasets"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|d| d["latest"]["state"] == "draft")
        .filter_map(|d| d["latest"]["counts"]["review"].as_u64())
        .sum();
    add(
        "teach",
        check,
        "example to check",
        "examples to check",
        "/datasets",
    );
    let failed = |kind: &str| -> u64 {
        a.alerts["items"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|n| n["kind"] == kind && n["read"] != true)
            .map(|n| n["count"].as_u64().unwrap_or(1).max(1))
            .sum()
    };
    add(
        "capture",
        failed("failed"),
        "recording that failed",
        "recordings that failed",
        "/watch",
    );
    add(
        "automate",
        failed("ai_failed"),
        "piece of AI work that failed",
        "pieces of AI work that failed",
        "/workflows/runs",
    );
    for j in a.jobs.as_array().into_iter().flatten() {
        if j["status"] == "running"
            && j["paused"] != true
            && let Some(part) = j["kind"].as_str().and_then(part_of_job)
        {
            out.entry(part)
                .or_default()
                .working
                .push(j["title"].as_str().unwrap_or("AI work").to_string());
        }
    }
    for part in PARTS {
        let a = &a.agents["areas"][part];
        let n = a["waiting"].as_u64().unwrap_or(0);
        let working: Vec<String> = a["working"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|w| w.as_str().map(str::to_string))
            .collect();
        if n > 0 || !working.is_empty() {
            let m = out.entry(part).or_default();
            m.working.extend(working);
            if n > 0 {
                m.agent.push(Wait {
                    n,
                    what: said(n, "new thing for your agents", "new things for your agents"),
                    href: "/agents",
                });
            }
        }
    }
    out
}

/// A route's answer; nothing when it can't be had (a part this Fusion is built without, a file that can't be read):
/// that part has no mark then.
async fn ask(path: &str, query: &[(&str, &str)]) -> Value {
    crate::assistant::send(&Call {
        method: "GET".into(),
        path: path.into(),
        query: query
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect(),
        body: None,
    })
    .await
    .unwrap_or(Value::Null)
}

async fn answers() -> Answers {
    let (
        mail,
        papers,
        due,
        calendar,
        todos,
        collections,
        approvals,
        datasets,
        alerts,
        jobs,
        agents,
    ) = tokio::join!(
        ask("/api/mail/boxes", &[]),
        ask("/api/papers", &[("state", "waiting")]),
        ask("/api/papers", &[("due", "1")]),
        ask("/api/calendar", &[]),
        ask("/api/todos/all", &[]),
        ask("/api/collections", &[]),
        ask("/api/approvals", &[("state", "pending"), ("limit", "1")]),
        ask("/api/datasets", &[]),
        ask("/api/notifications", &[("unread", "1"), ("limit", "200")]),
        ask("/api/jobs", &[]),
        ask("/api/agents", &[]),
    );
    Answers {
        mail,
        papers,
        due,
        calendar,
        todos,
        collections,
        approvals,
        datasets,
        alerts,
        jobs,
        agents,
    }
}

struct Kept {
    parts: Parts,
    until: Instant,
}
/// (held while counting, so several windows asking at once count once)
static KEPT: tokio::sync::Mutex<Option<Kept>> = tokio::sync::Mutex::const_new(None);

async fn counted() -> Parts {
    let mut kept = KEPT.lock().await;
    let began = Instant::now();
    if let Some(k) = kept.as_ref().filter(|k| k.until > began) {
        return k.parts.clone();
    }
    let parts = waits(&answers().await);
    let done = Instant::now();
    *kept = Some(Kept {
        parts: parts.clone(),
        until: done + FRESH.max((done - began) * 20),
    });
    parts
}

fn with(mut parts: Parts, now: Vec<(&'static str, String)>) -> Parts {
    for (part, who) in now {
        parts.entry(part).or_default().working.push(who);
    }
    for m in parts.values_mut() {
        m.working.sort();
        m.working.dedup();
    }
    parts
}

async fn all(State(g): State<Guard>, m: Method, h: HeaderMap) -> Response {
    if let Err(r) = g.check(&m, &h) {
        return r.into_response();
    }
    let parts = with(counted().await, board().shown(Instant::now()));
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "application/json; charset=utf-8")],
        json!({"parts": parts}).to_string(),
    )
        .into_response()
}

pub fn router(env: &Env, host: &str) -> Router<Original> {
    let home = std::path::PathBuf::from(
        fusion_config::settings::Paths::from_env(env)
            .home
            .to_string(),
    );
    Router::new()
        .route("/api/marks", get(all))
        .with_state(Guard::new(host, &home))
}

#[cfg(test)]
mod tests;
