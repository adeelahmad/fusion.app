//! The assistant (ADR-129): the chat docked on every page, where every app action is a tool for the AI.
//!
//! - Its tools: fusion-actions' named actions, plus `fusion_routes` and `fusion_api` over every route. They're
//!   called in-process: the request goes through the whole app (`set_app`), with the app's own token, as the web
//!   app's would, so the same checks, jobs, costs and budgets apply.
//! - Its permissions: before each step, the mode (Settings › Assistant, and the dock) says whether it runs now or
//!   asks; a question waits for the person's answer in the chat (Allow once, Allow for this conversation, Don't
//!   allow). Files and commands on this computer ask the first time in a conversation; paid steps ask each time;
//!   in Allow everything nothing asks (budgets still stop what goes over them).
//! - Its steps: each change is logged (`assistant-steps.jsonl` in the home) with Undo where the action has one.
//!
//! Routes: `GET/PUT /api/assistant` (the mode), `GET /api/assistant/tools`, `GET /api/assistant/permissions`,
//! `POST /api/assistant/permissions/{id}`, `GET /api/assistant/steps`, `POST /api/assistant/steps/{id}/undo`.
//! No agent can call these (fusion_actions::never).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::{Path as UrlPath, Query, State};
use axum::http::{HeaderMap, Method, Request, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use fusion_actions::{self as actions, Mode, Need, Risk};
use fusion_ask::assist::{Assist, Turn};
use fusion_config::Env;
use fusion_steps::approve;
use futures_util::future::BoxFuture;
use serde_json::{Value, json};
use tokio::sync::oneshot;
use tower::ServiceExt;

use crate::guard::{Guard, fail};
use crate::original::Original;

/// The routes this module serves (the action catalogue reads them).
#[expect(
    dead_code,
    reason = "read by rust/tools/actions_routes.py, not by the app"
)]
pub const ROUTES: [&str; 10] = [
    "GET /api/assistant",
    "PUT /api/assistant",
    "GET /api/assistant/tools",
    "GET /api/assistant/permissions",
    "POST /api/assistant/permissions/{id}",
    "GET /api/assistant/steps",
    "POST /api/assistant/steps/{id}/undo",
    "POST /api/pii/find",
    "POST /api/pii/mask",
    "POST /api/pii/credentials",
];

const SETTINGS: &str = "assistant.json";
const STEPS: &str = "assistant-steps.jsonl";
/// How long a question waits for the person before the step is left out.
const WAIT: Duration = Duration::from_secs(30 * 60);
/// The most of an answer the model gets.
const MOST: usize = 12_000;

static APP: OnceLock<axum::Router> = OnceLock::new();

/// The whole app, once it's built: the assistant's calls go through it.
pub fn set_app(app: axum::Router) {
    let _ = APP.set(app);
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The person's answer to a question.
#[derive(Debug, Clone, PartialEq)]
pub enum Answer {
    Once,
    Chat,
    No(String),
}

/// A question waiting for the person.
struct Pending {
    view: Value,
    tx: Option<oneshot::Sender<Answer>>,
}

/// A step the assistant took that changed something.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, Default)]
#[serde(default)]
pub struct Step {
    pub id: String,
    pub chat: Option<i64>,
    pub tool: String,
    pub label: String,
    pub args: Value,
    pub answer: Value,
    pub risk: String,
    pub at: f64,
    /// The action that undoes it, when there is one.
    pub undo: Option<String>,
    pub undone: bool,
}

/// The assistant's state: the mode, questions waiting, what each conversation allowed, the steps.
pub struct Assistant {
    home: PathBuf,
    pending: Mutex<HashMap<String, Pending>>,
    grants: Mutex<HashMap<i64, HashSet<String>>>,
    steps: Mutex<Vec<Step>>,
    seq: Mutex<u64>,
}

static SHARED: OnceLock<Arc<Assistant>> = OnceLock::new();

/// The one assistant of this process.
pub fn shared(home: &Path) -> Arc<Assistant> {
    SHARED
        .get_or_init(|| {
            Arc::new(Assistant {
                home: home.to_path_buf(),
                pending: Mutex::new(HashMap::new()),
                grants: Mutex::new(HashMap::new()),
                steps: Mutex::new(load_steps(home)),
                seq: Mutex::new(0),
            })
        })
        .clone()
}

fn now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}

fn load_steps(home: &Path) -> Vec<Step> {
    let text = std::fs::read_to_string(home.join(STEPS)).unwrap_or_default();
    let mut out: Vec<Step> = Vec::new();
    for line in text.lines() {
        if let Ok(s) = serde_json::from_str::<Step>(line) {
            // a later line for the same step (undone) wins
            match out.iter_mut().find(|x| x.id == s.id) {
                Some(x) => *x = s,
                None => out.push(s),
            }
        }
    }
    let keep = out.len().saturating_sub(2000);
    out.split_off(keep)
}

/// The mode saved in the home, else Autopilot.
pub fn mode(home: &Path) -> Mode {
    std::fs::read_to_string(home.join(SETTINGS))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v["mode"].as_str().and_then(Mode::from_word))
        .unwrap_or_default()
}

fn save_mode(home: &Path, m: Mode) -> Result<(), String> {
    let path = home.join(SETTINGS);
    let tmp = home.join(format!("{SETTINGS}.tmp"));
    std::fs::write(&tmp, json!({"mode": m.word()}).to_string())
        .and_then(|()| std::fs::rename(&tmp, &path))
        .map_err(|e| format!("the mode wasn't saved: {e}"))
}

/// What a tool call is, for the permission and the person.
struct Sizing {
    risk: Risk,
    key: String,
    label: String,
}

fn label_of(name: &str, args: &Value) -> String {
    match name {
        "fusion_api" => format!(
            "{} {}",
            args["method"]
                .as_str()
                .unwrap_or("GET")
                .to_ascii_uppercase(),
            args["path"].as_str().unwrap_or_default()
        ),
        "fusion_routes" => format!("Find routes: {}", args["find"].as_str().unwrap_or_default()),
        _ => match actions::action(name) {
            Some(a) => a.summary.trim_end_matches('.').to_string(),
            None => name.replace('_', " "),
        },
    }
}

fn size(name: &str, args: &Value) -> Result<Sizing, String> {
    let label = label_of(name, args);
    if name == "fusion_api" {
        let m = args["method"]
            .as_str()
            .unwrap_or("GET")
            .to_ascii_uppercase();
        let p = args["path"].as_str().unwrap_or_default();
        if let Some(why) = actions::never(&m, p) {
            return Err(format!("{m} {p} can't be called: {why}"));
        }
        let route = actions::route_of(&m, p).map_or(p, |r| r.path.as_str());
        let risk = actions::route_risk(&m, p);
        return Ok(Sizing {
            risk,
            key: actions::grant_key(name, risk, Some((&m, route))),
            label,
        });
    }
    let risk = match actions::action(name) {
        Some(a) => a.risk,
        None if name == "fusion_routes" => Risk::Read,
        None => actions::builtin_risk(name),
    };
    Ok(Sizing {
        risk,
        key: actions::grant_key(name, risk, None),
        label,
    })
}

impl Assistant {
    fn next_id(&self, prefix: &str) -> String {
        let mut n = lock(&self.seq);
        *n += 1;
        format!("{prefix}{:x}{:x}", (now() * 1000.0) as u64, *n)
    }

    fn allowed(&self, chat: Option<i64>, key: &str) -> bool {
        chat.is_some_and(|c| lock(&self.grants).get(&c).is_some_and(|g| g.contains(key)))
    }

    /// A plan shown before it runs: in Allow everything it's only shown; otherwise the person answers it. Run it
    /// all allows every step but paid ones for the conversation; step by step leaves each to the mode.
    async fn show_plan(&self, turn: &Turn<'_>, args: &Value) -> Result<(), String> {
        let steps = plan_steps(args);
        if steps.is_empty() {
            return Err("a plan needs its steps".into());
        }
        let goal = args["goal"]
            .as_str()
            .unwrap_or("the plan")
            .trim()
            .to_string();
        let views: Vec<Value> = steps.iter().map(|(v, _)| v.clone()).collect();
        let id = self.next_id("q");
        let paid = views.iter().any(|v| v["risk"] == "paid");
        let view = json!({"type": "permission", "kind": "plan", "id": id, "chat": turn.chat, "tool": PLAN,
                          "label": format!("Run this plan: {goal}"), "goal": goal, "steps": views, "args": {},
                          "risk": if paid { "paid" } else { "change" },
                          "says": if paid { "a step costs money and still asks" } else { "steps run one after another" },
                          "at": now(), "for_chat": true, "local": false});
        if mode(&self.home) == Mode::Everything {
            (turn.note)(
                json!({"type": "plan", "id": id, "items": views.iter().map(|v| v["does"].clone()).collect::<Vec<_>>()}),
            );
            return Ok(());
        }
        let answer = self.wait_for(turn, &id, view).await;
        match answer {
            Answer::Once => Ok(()),
            Answer::Chat => {
                for key in steps.iter().filter_map(|(_, k)| k.as_deref()) {
                    self.allow(turn.chat, key);
                }
                Ok(())
            }
            Answer::No(why) if why.is_empty() => {
                Err("the person didn't want this plan: ask what to change".into())
            }
            Answer::No(why) => Err(format!("the person didn't want this plan: {why}")),
        }
    }

    /// A question put to the person: in the chat, and on the Approvals page and Telegram (an approval no flow
    /// waits on), whichever answers first. Telegram and the Approvals page allow once.
    async fn wait_for(&self, turn: &Turn<'_>, id: &str, view: Value) -> Answer {
        let (tx, rx) = oneshot::channel();
        lock(&self.pending).insert(
            id.to_string(),
            Pending {
                view: view.clone(),
                tx: Some(tx),
            },
        );
        let mirrored = mirror(&self.home, id, &view);
        (turn.note)(view);
        let poll = async {
            let Some(aid) = mirrored else {
                return std::future::pending::<Answer>().await;
            };
            loop {
                tokio::time::sleep(Duration::from_secs(2)).await;
                match approve::get(&self.home, aid) {
                    Ok(Some(a)) if a.state == approve::State::Approved => return Answer::Once,
                    Ok(Some(a)) if a.state != approve::State::Pending => {
                        return Answer::No(a.note.unwrap_or_default());
                    }
                    _ => {}
                }
            }
        };
        let (answer, from_chat) = tokio::select! {
            a = rx => (a.unwrap_or(Answer::No(String::new())), true),
            a = poll => (a, false),
            () = turn.cancel.cancelled() => (Answer::No("the conversation was stopped".into()), true),
            () = tokio::time::sleep(WAIT) => (Answer::No("no answer came in 30 minutes".into()), true),
        };
        lock(&self.pending).remove(id);
        let ok = !matches!(answer, Answer::No(_));
        if from_chat && let Some(aid) = mirrored {
            let note = match &answer {
                Answer::No(n) => Some(n.as_str()),
                _ => None,
            };
            let _ = approve::answer(&self.home, aid, ok, "you", "assistant chat", note);
        }
        (turn.note)(json!({"type": "permission.done", "id": id, "allowed": ok}));
        answer
    }

    fn allow(&self, chat: Option<i64>, key: &str) {
        if let Some(c) = chat {
            lock(&self.grants)
                .entry(c)
                .or_default()
                .insert(key.to_string());
        }
    }

    /// The questions waiting for the person.
    pub fn pending(&self) -> Vec<Value> {
        let mut v: Vec<Value> = lock(&self.pending)
            .values()
            .map(|p| p.view.clone())
            .collect();
        v.sort_by(|a, b| {
            a["at"]
                .as_f64()
                .partial_cmp(&b["at"].as_f64())
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        v
    }

    /// The person answers a question.
    pub fn answer(&self, id: &str, a: Answer) -> Result<(), String> {
        let p = lock(&self.pending)
            .remove(id)
            .ok_or("that question was already answered, or its conversation stopped")?;
        if let Some(tx) = p.tx {
            let _ = tx.send(a);
        }
        Ok(())
    }

    fn log(&self, s: &Step) {
        use std::io::Write;
        if let Ok(line) = serde_json::to_string(s)
            && let Ok(mut f) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(self.home.join(STEPS))
        {
            let _ = writeln!(f, "{line}");
        }
        let mut steps = lock(&self.steps);
        match steps.iter_mut().find(|x| x.id == s.id) {
            Some(x) => *x = s.clone(),
            None => steps.push(s.clone()),
        }
    }

    /// The steps of a conversation (every conversation's when None), newest last.
    pub fn steps(&self, chat: Option<i64>) -> Vec<Step> {
        lock(&self.steps)
            .iter()
            .filter(|s| chat.is_none() || s.chat == chat)
            .cloned()
            .collect()
    }

    /// Puts a step back with its undo action.
    pub async fn undo(&self, id: &str) -> Result<Value, String> {
        let step = lock(&self.steps)
            .iter()
            .find(|s| s.id == id)
            .cloned()
            .ok_or("no step with that id")?;
        if step.undone {
            return Err("that step was already undone".into());
        }
        let undo = actions::action(&step.tool)
            .and_then(|a| a.undo)
            .ok_or("that step can't be undone from here")?;
        let back = actions::action(undo.action).ok_or("its undo action is gone")?;
        let args = actions::undo_args(&undo, &step.args, &step.answer);
        let answer = send(&back.request(&args)?).await?;
        let mut done = step;
        done.undone = true;
        self.log(&done);
        Ok(answer)
    }
}

/// A request through the whole app, signed in with the app's token; its JSON answer, or why it failed.
async fn send(call: &actions::Call) -> Result<Value, String> {
    let app = APP
        .get()
        .cloned()
        .ok_or("Fusion is still starting: try again in a moment")?;
    let home = PathBuf::from(
        fusion_config::settings::Paths::from_env(&crate::place::get().env)
            .home
            .to_string(),
    );
    let token = std::fs::read_to_string(home.join("web.token"))
        .map(|t| t.trim().to_string())
        .unwrap_or_default();
    let body = match &call.body {
        Some(b) => Body::from(b.to_string()),
        None => Body::empty(),
    };
    let req = Request::builder()
        .method(call.method.as_str())
        .uri(call.uri())
        .header(header::HOST, "127.0.0.1")
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .header(header::CONTENT_TYPE, "application/json")
        .header(fusion_config::brand::HEADER, "1")
        .header("X-Fusion-Agent", "assistant")
        .body(body)
        .map_err(|e| format!("a request Fusion can't make: {e}"))?;
    let resp = app
        .oneshot(req)
        .await
        .map_err(|e| format!("Fusion didn't answer: {e}"))?;
    let status = resp.status();
    let bytes = axum::body::to_bytes(resp.into_body(), 32 * 1024 * 1024)
        .await
        .map_err(|e| format!("Fusion's answer couldn't be read: {e}"))?;
    let v = serde_json::from_slice::<Value>(&bytes).unwrap_or_else(|_| {
        Value::String(String::from_utf8_lossy(&bytes).chars().take(MOST).collect())
    });
    if status.is_success() {
        Ok(v)
    } else {
        let why = v["error"]
            .as_str()
            .map(str::to_string)
            .unwrap_or_else(|| v.to_string().chars().take(400).collect());
        Err(format!("Fusion said no ({}): {why}", status.as_u16()))
    }
}

/// An answer as text for the model, cut to fit.
fn text_of(v: &Value) -> String {
    let t = match v {
        Value::String(s) => s.clone(),
        v => v.to_string(),
    };
    if t.chars().count() <= MOST {
        return t;
    }
    let cut: String = t.chars().take(MOST).collect();
    format!("{cut}\n… (cut: ask for less, with a filter or a limit)")
}

/// A question also made an approval no flow waits on, so the Approvals page and Telegram show it; None when it
/// couldn't be (the chat still asks).
fn mirror(home: &Path, id: &str, view: &Value) -> Option<i64> {
    let mut message = view["says"].as_str().unwrap_or_default().to_string();
    if let Some(steps) = view["steps"].as_array() {
        for (i, st) in steps.iter().enumerate() {
            message.push_str(&format!(
                "\n{}. {}",
                i + 1,
                st["does"].as_str().unwrap_or_default()
            ));
        }
    }
    let ask = approve::Ask {
        title: format!(
            "The assistant asks: {}",
            view["label"].as_str().unwrap_or_default()
        ),
        message,
        flow: "assistant".into(),
        run: id.to_string(),
        node: "assistant".into(),
        item: 0,
        resource: 0,
        resource_name: None,
        context: view.clone(),
        timeout_s: Some(WAIT.as_secs_f64()),
        on_timeout_approve: false,
        telegram: true,
    };
    match approve::request(None, home, ask) {
        Ok(a) => Some(a.id),
        Err(e) => {
            fusion_reads::logs::warning(&format!(
                "assistant: the question isn't on the Approvals page: {e}"
            ));
            None
        }
    }
}

/// The tool that shows a plan before multi-step work (ADR-129, part 2).
const PLAN: &str = "show_plan";

fn plan_spec() -> Value {
    json!({"type": "function", "function": {
        "name": PLAN,
        "description": "Show the person your plan before work of three or more steps that change things (or any plan with a delete or a paid step), and wait for their answer: run it all, step by step, or don't. steps: each tool you will call, in order, with what it does in a few words and its arguments when you know them. Call it once per piece of work, before the first change.",
        "parameters": {"type": "object", "properties": {
            "goal": {"type": "string", "description": "what the plan gets done, in one sentence"},
            "steps": {"type": "array", "items": {"type": "object", "properties": {
                "tool": {"type": "string"}, "does": {"type": "string"}, "args": {"type": "object"}},
                "required": ["tool", "does"]}}
        }, "required": ["goal", "steps"], "additionalProperties": false}
    }})
}

/// A plan's steps as the person sees them, each with its risk and the grant it needs.
fn plan_steps(args: &Value) -> Vec<(Value, Option<String>)> {
    args["steps"]
        .as_array()
        .into_iter()
        .flatten()
        .take(40)
        .map(|st| {
            let tool = st["tool"].as_str().unwrap_or_default();
            let a = st.get("args").cloned().unwrap_or_else(|| json!({}));
            let sized = size(tool, &a).ok();
            let risk = sized.as_ref().map_or(Risk::Change, |z| z.risk);
            let view = json!({"tool": tool, "does": st["does"].as_str().unwrap_or_default(),
                              "risk": risk.word(), "known": sized.is_some()});
            // run-it-all covers what a conversation grant may cover: never a paid step
            let key = sized
                .filter(|z| z.risk != Risk::Paid && z.risk != Risk::Read)
                .map(|z| z.key);
            (view, key)
        })
        .collect()
}

const INSTRUCTIONS: &str = "You are Fusion's assistant: you do things in Fusion for the person who owns it, with the tools. \
Fusion is their own AI factory: it takes in their recordings, documents, pictures, video and email, builds a graph with \
people at the hub, runs workflows, and makes datasets and models they own (local first). Every action of the app is a \
tool: the named ones for what's done often, and fusion_routes (find a route by words) with fusion_api (call it) for the \
rest. Work like an engineer on their team: look before you change (list or read first, to learn the ids and names), do \
one step at a time, check what each step returned, and say plainly what you did and what's left. Some steps ask the \
person first (files and commands on this computer, deletes, publishing, anything that costs money): if they don't \
allow one, don't look for a way around it; say what you would need. Prefer local models; say when something would \
use a paid or remote service. Personal data: find PII before sharing or training (pii and secrets tools), and mask it \
in datasets. Never try to change permissions, approvals, budgets, secrets or the assistant's own settings: they're the \
person's. When asked what models they'd need, look at their data first (dashboard, resource_kinds, datasets, models) \
and recommend the smallest local models that fit, with why. Before work of three or more steps that change things, \
call show_plan first and follow the answer.";

impl Assist for Assistant {
    fn specs(&self) -> Vec<Value> {
        let mut out: Vec<Value> = actions::registry::ACTIONS
            .iter()
            .map(actions::Action::spec)
            .collect();
        out.extend(actions::generic_specs());
        out.push(plan_spec());
        out
    }

    fn instructions(&self) -> String {
        let m = mode(&self.home);
        format!(
            "{INSTRUCTIONS}\nThe permission mode now: {} ({}).",
            m.label(),
            match m {
                Mode::Ask =>
                    "every step asks the person first, unless they allowed it for this conversation",
                Mode::Autopilot =>
                    "reads and changes that can be undone go ahead; files and commands on this computer, deletes and paid steps ask",
                Mode::Everything => "nothing asks; budgets still stop what goes over them",
            }
        )
    }

    fn owns(&self, name: &str) -> bool {
        name == PLAN
            || name == "fusion_api"
            || name == "fusion_routes"
            || actions::action(name).is_some()
    }

    fn permit<'a>(
        &'a self,
        turn: &'a Turn<'a>,
        name: &'a str,
        args: &'a Value,
    ) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async move {
            if name == PLAN {
                return self.show_plan(turn, args).await;
            }
            let s = size(name, args)?;
            let mode = mode(&self.home);
            if actions::decide(mode, s.risk, self.allowed(turn.chat, &s.key)) == Need::Run {
                return Ok(());
            }
            let id = self.next_id("q");
            let view = json!({"type": "permission", "id": id, "chat": turn.chat, "tool": name, "label": s.label,
                              "args": args, "risk": s.risk.word(), "says": s.risk.says(), "at": now(),
                              // a paid step asks each time: "for this conversation" isn't offered
                              "for_chat": s.risk != Risk::Paid,
                              "local": s.risk == Risk::Local});
            let answer = self.wait_for(turn, &id, view).await;
            match answer {
                Answer::Once => Ok(()),
                Answer::Chat => {
                    self.allow(turn.chat, &s.key);
                    Ok(())
                }
                Answer::No(why) if why.is_empty() => {
                    Err(format!("the person didn't allow this step ({})", s.label))
                }
                Answer::No(why) => Err(format!(
                    "the person didn't allow this step ({}): {why}",
                    s.label
                )),
            }
        })
    }

    fn call<'a>(
        &'a self,
        turn: &'a Turn<'a>,
        name: &'a str,
        args: &'a Value,
    ) -> BoxFuture<'a, Result<String, String>> {
        Box::pin(async move {
            if name == PLAN {
                return Ok("The person saw the plan and said go ahead. Do the steps in order; a step they didn't \
                           allow for this conversation may still ask."
                    .into());
            }
            if name == "fusion_routes" {
                let found = actions::find_routes(
                    args["find"].as_str().unwrap_or_default(),
                    args["method"].as_str().unwrap_or_default(),
                    40,
                );
                if found.is_empty() {
                    return Ok("No route has those words: try fewer or other words (a page's name, like datasets, flows, graph).".into());
                }
                return Ok(found
                    .into_iter()
                    .map(actions::route_line)
                    .collect::<Vec<_>>()
                    .join("\n"));
            }
            let (call, undo) = if name == "fusion_api" {
                let method = args["method"]
                    .as_str()
                    .unwrap_or("GET")
                    .to_ascii_uppercase();
                let path = args["path"].as_str().unwrap_or_default().trim().to_string();
                if let Some(why) = actions::never(&method, &path) {
                    return Err(format!("{method} {path} can't be called: {why}"));
                }
                let (path, inline) = match path.split_once('?') {
                    Some((p, q)) => (p.to_string(), q.to_string()),
                    None => (path, String::new()),
                };
                let mut query: Vec<(String, String)> = inline
                    .split('&')
                    .filter_map(|kv| {
                        kv.split_once('=')
                            .map(|(k, v)| (k.to_string(), v.replace('+', " ")))
                    })
                    .collect();
                if let Some(q) = args["query"].as_object() {
                    for (k, v) in q {
                        query.push((
                            k.clone(),
                            match v {
                                Value::String(s) => s.clone(),
                                v => v.to_string(),
                            },
                        ));
                    }
                }
                let body = (method != "GET" && method != "DELETE")
                    .then(|| args.get("body").cloned().unwrap_or_else(|| json!({})));
                (
                    actions::Call {
                        method,
                        path,
                        query,
                        body,
                    },
                    None,
                )
            } else {
                let a = actions::action(name).ok_or_else(|| format!("{name} isn't an action"))?;
                (a.request(args)?, a.undo.map(|u| u.action.to_string()))
            };
            let risk = size(name, args).map_or(Risk::Change, |s| s.risk);
            let answer = send(&call).await?;
            if risk != Risk::Read {
                let step = Step {
                    id: self.next_id("s"),
                    chat: turn.chat,
                    tool: name.to_string(),
                    label: label_of(name, args),
                    args: args.clone(),
                    answer: answer.clone(),
                    risk: risk.word().into(),
                    at: now(),
                    undo,
                    undone: false,
                };
                self.log(&step);
                (turn.note)(
                    json!({"type": "step", "id": step.id, "tool": name, "label": step.label,
                                   "risk": step.risk, "undo": step.undo.is_some()}),
                );
            }
            Ok(text_of(&answer))
        })
    }
}

// ------------------------------------------------------------------------------------------------ routes

#[derive(Clone)]
struct St {
    assistant: Arc<Assistant>,
    guard: Guard,
}

macro_rules! guarded {
    ($s:expr, $m:expr, $h:expr) => {
        if let Err(r) = $s.guard.check(&$m, &$h) {
            return r.into_response();
        }
    };
}

fn ok(v: Value) -> Response {
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "application/json; charset=utf-8")],
        v.to_string(),
    )
        .into_response()
}

fn modes() -> Value {
    json!([
        {"id": "ask", "label": Mode::Ask.label(), "about": "The assistant asks before every step. Allow one for the whole conversation and it won't ask about that one again."},
        {"id": "autopilot", "label": Mode::Autopilot.label(), "about": "Reads and changes that can be undone go ahead. It asks the first time it reaches files or runs commands on this computer in a conversation, and before deleting, publishing or spending money."},
        {"id": "everything", "label": Mode::Everything.label(), "about": "Nothing asks, not even deletes or paid steps. Budgets still stop what goes over them. Use it only when you're watching."}
    ])
}

async fn overview(State(s): State<St>, m: Method, h: HeaderMap) -> Response {
    guarded!(s, m, h);
    ok(
        json!({"mode": mode(&s.assistant.home).word(), "modes": modes(), "pending": s.assistant.pending(),
              "actions": actions::registry::ACTIONS.len(), "routes": actions::routes().len()}),
    )
}

async fn set_mode(State(s): State<St>, m: Method, h: HeaderMap, b: Bytes) -> Response {
    guarded!(s, m, h);
    let v: Value = serde_json::from_slice(&b).unwrap_or_default();
    let Some(next) = v["mode"].as_str().and_then(Mode::from_word) else {
        return fail(
            StatusCode::BAD_REQUEST,
            "mode is ask, autopilot or everything",
        );
    };
    match save_mode(&s.assistant.home, next) {
        Ok(()) => ok(json!({"mode": next.word()})),
        Err(e) => fail(StatusCode::INTERNAL_SERVER_ERROR, &e),
    }
}

async fn tools(State(s): State<St>, m: Method, h: HeaderMap) -> Response {
    guarded!(s, m, h);
    let list: Vec<Value> = actions::registry::ACTIONS
        .iter()
        .map(|a| json!({"name": a.name, "area": a.area, "summary": a.summary, "method": a.method, "path": a.path,
                        "risk": a.risk.word(), "undo": a.undo.map(|u| u.action)}))
        .collect();
    ok(json!({"actions": list, "routes": actions::routes().len(),
              "generic": ["fusion_routes", "fusion_api"]}))
}

async fn permissions(State(s): State<St>, m: Method, h: HeaderMap) -> Response {
    guarded!(s, m, h);
    ok(json!({"pending": s.assistant.pending()}))
}

async fn decide(
    State(s): State<St>,
    UrlPath(id): UrlPath<String>,
    m: Method,
    h: HeaderMap,
    b: Bytes,
) -> Response {
    guarded!(s, m, h);
    let v: Value = serde_json::from_slice(&b).unwrap_or_default();
    let a = match v["answer"].as_str().unwrap_or_default() {
        "once" => Answer::Once,
        "chat" => Answer::Chat,
        "no" => Answer::No(v["note"].as_str().unwrap_or_default().trim().to_string()),
        _ => return fail(StatusCode::BAD_REQUEST, "answer is once, chat or no"),
    };
    match s.assistant.answer(&id, a) {
        Ok(()) => ok(json!({"ok": true})),
        Err(e) => fail(StatusCode::NOT_FOUND, &e),
    }
}

#[derive(serde::Deserialize, Default)]
struct StepsQuery {
    chat: Option<i64>,
}

async fn steps(
    State(s): State<St>,
    Query(q): Query<StepsQuery>,
    m: Method,
    h: HeaderMap,
) -> Response {
    guarded!(s, m, h);
    ok(json!({"steps": s.assistant.steps(q.chat)}))
}

async fn undo(
    State(s): State<St>,
    UrlPath(id): UrlPath<String>,
    m: Method,
    h: HeaderMap,
) -> Response {
    guarded!(s, m, h);
    match s.assistant.undo(&id).await {
        Ok(v) => ok(json!({"ok": true, "answer": v})),
        Err(e) => fail(StatusCode::BAD_REQUEST, &e),
    }
}

/// The text a PII call is given (`text`), at most 2 MB.
fn text_of_body(b: &Bytes) -> Result<(String, Value), (StatusCode, &'static str)> {
    let v: Value = serde_json::from_slice(b).unwrap_or_default();
    match v["text"].as_str() {
        Some(t) if t.len() <= 2 << 20 => Ok((t.to_string(), v)),
        Some(_) => Err((
            StatusCode::PAYLOAD_TOO_LARGE,
            "the text is over 2 MB: send it in parts",
        )),
        None => Err((StatusCode::BAD_REQUEST, "send the text to look at as text")),
    }
}

/// Built-in rules with this install's key, so pseudonyms stay the same across calls.
fn text_masker(home: &Path) -> Result<fusion_datasets::mask::Masker, String> {
    let key = fusion_datasets::keys::install_key(home)?;
    Ok(fusion_datasets::mask::Masker::new(
        fusion_datasets::mask::Names::new(),
        Vec::new(),
        key.dataset("_text"),
    ))
}

async fn pii_find(State(s): State<St>, m: Method, h: HeaderMap, b: Bytes) -> Response {
    guarded!(s, m, h);
    let (text, _) = match text_of_body(&b) {
        Ok(t) => t,
        Err((c, why)) => return fail(c, why),
    };
    match text_masker(&s.assistant.home) {
        Ok(mk) => {
            let (spans, counts) = fusion_steps::pii::find_pii(&text, &mk);
            ok(json!({"spans": spans, "counts": counts, "found": spans.len()}))
        }
        Err(e) => fail(StatusCode::INTERNAL_SERVER_ERROR, &e),
    }
}

async fn pii_mask(State(s): State<St>, m: Method, h: HeaderMap, b: Bytes) -> Response {
    guarded!(s, m, h);
    let (text, v) = match text_of_body(&b) {
        Ok(t) => t,
        Err((c, why)) => return fail(c, why),
    };
    let how = v["how"]
        .as_str()
        .and_then(fusion_datasets::mask::How::parse);
    match text_masker(&s.assistant.home) {
        Ok(mut mk) => {
            let (masked, spans) = fusion_steps::pii::redact(&text, &mut mk, how);
            ok(json!({"text": masked, "spans": spans}))
        }
        Err(e) => fail(StatusCode::INTERNAL_SERVER_ERROR, &e),
    }
}

async fn secrets_find(State(s): State<St>, m: Method, h: HeaderMap, b: Bytes) -> Response {
    guarded!(s, m, h);
    match text_of_body(&b) {
        Ok((text, _)) => {
            let spans = fusion_steps::pii::find_secrets(&text);
            ok(json!({"found": spans.len(), "spans": spans}))
        }
        Err((c, why)) => fail(c, why),
    }
}

async fn other(req: axum::extract::Request) -> Response {
    crate::original::missing(&req)
}

pub fn router(env: &Env, host: &str) -> Router<Original> {
    let home = PathBuf::from(
        fusion_config::settings::Paths::from_env(env)
            .home
            .to_string(),
    );
    let st = St {
        assistant: shared(&home),
        guard: Guard::new(host, &home),
    };
    Router::new()
        .route(
            "/api/assistant",
            get(overview).put(set_mode).fallback(other),
        )
        .route("/api/assistant/tools", get(tools).fallback(other))
        .route(
            "/api/assistant/permissions",
            get(permissions).fallback(other),
        )
        .route(
            "/api/assistant/permissions/{id}",
            post(decide).fallback(other),
        )
        .route("/api/assistant/steps", get(steps).fallback(other))
        .route("/api/assistant/steps/{id}/undo", post(undo).fallback(other))
        .route("/api/pii/find", post(pii_find).fallback(other))
        .route("/api/pii/mask", post(pii_mask).fallback(other))
        .route("/api/pii/credentials", post(secrets_find).fallback(other))
        .with_state(st)
}

#[cfg(test)]
mod tests;
