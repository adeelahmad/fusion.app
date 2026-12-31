//! Fusion uses the apps on this Mac when told to in plain words (`/api/pilot…`, ADR-218): fusion-pilot's routes, the
//! model that picks each step, and the questions a person is asked before anything is sent, bought or deleted.
//!
//! Off until it's turned on at this computer, and only something asked for at this computer is done: a page open
//! through the tunnel or on a phone sees what's going on, answers its questions and can stop it. An AI may ask for a
//! task (Ask asks the person first, each time); it can't turn this on, answer a question or give a permission.
//!
//! What was on the screen is never kept: the last tasks' steps stay in memory until Fusion is closed.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::Router;
use axum::extract::Request as Call;
use axum::routing::{get, post, put};
use fusion_config::Result;
use fusion_pilot::Turn;
use fusion_pilot::run::{self, End, Event, Mind, Person};
use fusion_reads::api::{Api, Reply, Request, fail};
use fusion_reads::llm::Client;
use fusion_steps::approve;
use pycompat::Py;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::original::Original;
use crate::units::fusion_reads::handle;

pub const ROUTES: [&str; 5] = [
    "GET /api/pilot",
    "PUT /api/pilot/settings",
    "POST /api/pilot/allow",
    "POST /api/pilot/do",
    "POST /api/pilot/stop",
];

pub fn router() -> Router<Original> {
    fn to(route: &'static str) -> impl Fn(Call) -> Answered + Clone + Send + Sync + 'static {
        move |req| Box::pin(handle(route, HashMap::new(), req))
    }
    Router::new()
        .route("/api/pilot", get(to("GET /api/pilot")))
        .route("/api/pilot/settings", put(to("PUT /api/pilot/settings")))
        .route("/api/pilot/allow", post(to("POST /api/pilot/allow")))
        .route("/api/pilot/do", post(to("POST /api/pilot/do")))
        .route("/api/pilot/stop", post(to("POST /api/pilot/stop")))
}

type Answered = std::pin::Pin<Box<dyn Future<Output = axum::response::Response> + Send>>;

/// What's chosen, in the app's home.
const FILE: &str = "pilot.json";
/// How many tasks are remembered, and how long a question waits for its answer (then it's no).
const KEPT: usize = 20;
const ANSWER_S: f64 = 600.0;
/// The longest a task may be, in letters.
const LONGEST: usize = 2000;

/// Said to an app over MCP while the person hasn't let those in.
const NOT_OVER_MCP: &str = "The owner hasn't let connected AI apps use this Mac's apps. They can turn it on in Fusion, \
under Automate › Use my apps.";

/// What picks the steps.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Picks {
    /// Fusion's own model, on this computer.
    #[default]
    Own,
    /// Gemma 4, on this computer.
    Gemma,
    /// The AI connected in Settings › AI: it reads the names of what's on the screen.
    Connected,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub on: bool,
    pub picks: Picks,
    /// Whether apps connected over MCP may ask for a task (each one still waits for a yes first).
    pub mcp: bool,
}

impl Settings {
    pub fn load(home: &Path) -> Settings {
        std::fs::read(home.join(FILE))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    fn save(&self, home: &Path) -> std::result::Result<(), String> {
        let to = home.join(FILE);
        let part = home.join(format!("{FILE}.part"));
        serde_json::to_vec_pretty(self)
            .map_err(|e| e.to_string())
            .and_then(|b| std::fs::write(&part, b).map_err(|e| e.to_string()))
            .and_then(|()| std::fs::rename(&part, &to).map_err(|e| e.to_string()))
            .map_err(|e| format!("The choice couldn't be saved: {e}"))
    }
}

/// One line of what was done.
#[derive(Debug, Clone, Serialize)]
struct Line {
    said: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    failed: Option<String>,
}

/// A task, as the page shows it.
#[derive(Debug, Clone, Serialize)]
struct Job {
    id: u64,
    task: String,
    /// getting ready | working | asking | done | unsure | stuck | refused | stopped
    state: &'static str,
    app: String,
    lines: Vec<Line>,
    /// The answer to a question, or why it ended.
    #[serde(skip_serializing_if = "String::is_empty")]
    says: String,
    /// What it asks now: an approval's number and its words.
    #[serde(skip_serializing_if = "Option::is_none")]
    question: Option<(i64, String)>,
    began: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    took: Option<f64>,
}

static JOBS: Mutex<VecDeque<Job>> = Mutex::new(VecDeque::new());

fn jobs() -> std::sync::MutexGuard<'static, VecDeque<Job>> {
    JOBS.lock().unwrap_or_else(|e| e.into_inner())
}

fn change(id: u64, f: impl FnOnce(&mut Job)) {
    if let Some(j) = jobs().iter_mut().find(|j| j.id == id) {
        f(j);
    }
}

fn now() -> f64 {
    fusion_catalogue::clock::time()
}

/// Who asked, reached through the app: the page hears what's done, and a question goes to the page, the bell, the
/// phone and Telegram, as every other approval does.
struct Asker {
    api: Arc<Api>,
    home: PathBuf,
    job: u64,
    turn: Turn,
    asked: u32,
}

impl Asker {
    fn told(&self) {
        self.api
            .publish(&fusion_reads::py::dict([("type", Py::Str("pilot".into()))]));
    }
}

impl Person for Asker {
    fn hear(&mut self, what: Event) {
        change(self.job, |j| match what {
            Event::Looked { app, .. } => {
                j.app = app;
                j.state = "working";
            }
            Event::Doing { said, .. } | Event::Reading { said } => {
                j.lines.push(Line { said, failed: None })
            }
            Event::Failed { why, .. } => {
                if let Some(l) = j.lines.last_mut() {
                    l.failed = Some(why);
                }
            }
        });
        self.told();
    }

    fn allows(&mut self, question: &str) -> bool {
        self.asked += 1;
        let task = jobs()
            .iter()
            .find(|j| j.id == self.job)
            .map(|j| j.task.clone())
            .unwrap_or_default();
        let made = approve::request(
            Some(&self.api),
            &self.home,
            approve::Ask {
                title: question.to_string(),
                message: format!("For: {task}"),
                flow: "Using apps".into(),
                run: format!("pilot-{}-{}", self.job, now()),
                node: format!("step-{}", self.asked),
                item: 0,
                resource: 0,
                resource_name: None,
                context: Value::Null,
                timeout_s: Some(ANSWER_S),
                on_timeout_approve: false,
                telegram: true,
                people: 1,
                who: Vec::new(),
            },
        );
        let Ok(a) = made else {
            return false; // (nobody could be asked)
        };
        change(self.job, |j| {
            j.state = "asking";
            j.question = Some((a.id, question.to_string()));
        });
        self.told();
        let until = Instant::now() + Duration::from_secs_f64(ANSWER_S);
        let yes = loop {
            if self.turn.stopped() || Instant::now() > until {
                // (so that it can't be answered once nobody waits for it)
                let _ = approve::answer(&self.home, a.id, false, "Fusion", "timeout", None);
                break false;
            }
            match approve::get(&self.home, a.id) {
                Ok(Some(a)) if a.state == approve::State::Pending => {
                    std::thread::sleep(Duration::from_millis(300));
                }
                Ok(Some(a)) => break a.state == approve::State::Approved,
                _ => break false,
            }
        };
        change(self.job, |j| {
            j.state = "working";
            j.question = None;
        });
        self.told();
        yes
    }

    fn stopped(&self) -> bool {
        self.turn.stopped()
    }
}

/// The model that picks the steps.
enum Model {
    Own,
    Gemma,
    Connected(Box<Client>),
}

/// How long a first step waits for the model to download and load.
const READY: Duration = Duration::from_secs(60 * 60);

impl Mind for Model {
    fn reply(&mut self, system: &str, prompt: &str) -> std::result::Result<String, String> {
        let said = [
            json!({"role": "system", "content": system}),
            json!({"role": "user", "content": prompt}),
        ];
        match self {
            Model::Own => crate::local_ai::line(false, &said, READY),
            Model::Gemma => crate::local_ai::line(true, &said, READY),
            Model::Connected(c) => {
                let said: Vec<Py> = said
                    .iter()
                    .map(fusion_resources::model::py_of_json)
                    .collect();
                c.chat(
                    &said,
                    None,
                    None,
                    Some(400),
                    Some(0.0),
                    "using apps: the next step",
                )
                .map(|r| r.content)
                .map_err(|e| e.message)
            }
        }
    }
}

/// Start a task. The answer is the job, which goes on by itself.
/// `mcp`: an app connected over MCP asks. The person says yes to the task itself before anything is touched.
fn start(api: &Arc<Api>, task: &str, mcp: bool) -> std::result::Result<u64, String> {
    let task = task.trim();
    if task.is_empty() {
        return Err("Say what to do, such as: Turn on dark mode.".into());
    }
    if task.chars().count() > LONGEST {
        return Err("That's too long for one task. Say it in a few sentences.".into());
    }
    let home = fusion_reads::api::home(api);
    let set = Settings::load(&home);
    if !set.on {
        return Err("Using apps is off. Turn it on in Automate › Use my apps.".into());
    }
    if mcp && !set.mcp {
        return Err(NOT_OVER_MCP.into());
    }
    let mut model = match set.picks {
        Picks::Own => Model::Own,
        Picks::Gemma => Model::Gemma,
        Picks::Connected => {
            let cfg = api.cfg().map_err(|e| e.message)?;
            Model::Connected(Box::new(
                Client::from_settings(&cfg).map_err(|e| e.message)?,
            ))
        }
    };
    // (tried here so that what's missing is said at once)
    drop(here()?);
    let turn = fusion_pilot::turn()
        .ok_or("Something is using this computer's apps already. Stop it first.".to_string())?;
    let id = {
        let mut all = jobs();
        let id = all.back().map_or(1, |j| j.id + 1);
        all.push_back(Job {
            id,
            task: task.to_string(),
            state: "getting ready",
            app: String::new(),
            lines: Vec::new(),
            says: String::new(),
            question: None,
            began: now(),
            took: None,
        });
        while all.len() > KEPT {
            all.pop_front();
        }
        id
    };
    let mut who = Asker {
        api: api.clone(),
        home,
        job: id,
        turn,
        asked: 0,
    };
    let task = task.to_string();
    let started = std::thread::Builder::new()
        .name("pilot".into())
        .spawn(move || {
            let end = match here() {
                _ if mcp
                    && !who.allows(&format!(
                        "An app connected over MCP asks to use your apps: “{task}”. Let it?"
                    )) =>
                {
                    if who.stopped() {
                        End::Stopped
                    } else {
                        End::Refused {
                            step: "letting it use your apps".into(),
                        }
                    }
                }
                Ok(mut desk) => run::run(&task, desk.as_mut(), &mut model, &mut who).0,
                Err(why) => End::Stuck { why },
            };
            change(id, |j| {
                (j.state, j.says) = match end {
                    End::Done { answer } => ("done", answer),
                    End::Unsure { answer, why } => (
                        "unsure",
                        if answer.is_empty() {
                            why
                        } else {
                            format!("{answer} ({why})")
                        },
                    ),
                    End::Stuck { why } => ("stuck", why),
                    End::Refused { step } => ("refused", format!("You said no to: {step}.")),
                    End::Stopped => ("stopped", String::new()),
                };
                j.question = None;
                j.took = Some(now() - j.began);
            });
            who.told();
        });
    if let Err(e) = started {
        change(id, |j| {
            j.state = "stuck";
            j.says = format!("It couldn't start: {e}");
        });
    }
    Ok(id)
}

/// This computer's desktop, with what names the buttons an app doesn't.
pub fn here() -> std::result::Result<Box<dyn fusion_pilot::Desk>, String> {
    #[cfg(target_os = "macos")]
    if !fusion_pilot::eyes::has_eyes() {
        fusion_pilot::eyes::use_eyes(Some(Box::<crate::pilot_eyes::Sight>::default()));
    }
    fusion_pilot::here()
}

fn allowed() -> bool {
    let invented = std::env::var_os(fusion_pilot::INVENTED).is_some();
    #[cfg(target_os = "macos")]
    return invented || fusion_pilot::mac::allowed();
    #[cfg(not(target_os = "macos"))]
    invented
}

/// Whether it may see the screen, for what an app doesn't name (not needed for the rest).
fn sees() -> bool {
    #[cfg(target_os = "macos")]
    return fusion_recorder::source::mac::may_see();
    #[cfg(not(target_os = "macos"))]
    std::env::var_os(fusion_pilot::INVENTED).is_some()
}

fn status(api: &Arc<Api>, here: bool) -> Value {
    let set = Settings::load(&fusion_reads::api::home(api));
    let mut all: Vec<Job> = jobs().iter().rev().cloned().collect();
    if !here {
        // (what was typed on this computer stays on it: elsewhere only the task and how it goes)
        for j in &mut all {
            j.lines.clear();
        }
    }
    json!({
        "on": set.on,
        "picks": set.picks,
        "mcp": set.mcp,
        "works_here": cfg!(target_os = "macos") || std::env::var_os(fusion_pilot::INVENTED).is_some(),
        "allowed": allowed(),
        "sees": sees(),
        "here": here,
        "busy": fusion_pilot::taken(),
        "own_ready": crate::local_ai::step_model_here(false),
        "gemma_ready": crate::local_ai::step_model_here(true),
        "jobs": all,
    })
}

pub fn route(api: &Arc<Api>, route: &str, req: &Request) -> Option<Result<Reply>> {
    if !ROUTES.contains(&route) {
        return None;
    }
    Some(match answer(api, route, req) {
        Ok(v) => Ok(Reply::ok(fusion_resources::model::py_of_json(&v))),
        Err(e) => Ok(fail(&e, 400)),
    })
}

fn answer(api: &Arc<Api>, route: &str, req: &Request) -> std::result::Result<Value, String> {
    let here = !req.headers.iter().any(|(k, _)| k == "x-fusion-via");
    if !here && !matches!(route, "GET /api/pilot" | "POST /api/pilot/stop") {
        return Err(
            "This computer's apps are used only when it's asked for at the computer itself.".into(),
        );
    }
    let body: Value = if req.body.is_empty() {
        json!({})
    } else {
        serde_json::from_slice(&req.body).map_err(|_| "Send a JSON object.".to_string())?
    };
    match route {
        "PUT /api/pilot/settings" => {
            let home = fusion_reads::api::home(api);
            let mut set = Settings::load(&home);
            if let Some(on) = body["on"].as_bool() {
                set.on = on;
                if !on {
                    fusion_pilot::stop();
                }
            }
            if let Some(mcp) = body["mcp"].as_bool() {
                set.mcp = mcp;
            }
            if !body["picks"].is_null() {
                set.picks = serde_json::from_value(body["picks"].clone())
                    .map_err(|_| "picks: own, gemma or connected".to_string())?;
            }
            set.save(&home)?;
        }
        "POST /api/pilot/allow" => {
            #[cfg(target_os = "macos")]
            fusion_pilot::mac::ask();
        }
        "POST /api/pilot/do" => {
            let id = start(
                api,
                body["task"].as_str().unwrap_or_default(),
                body["from"] == "mcp",
            )?;
            let mut v = status(api, here);
            v["started"] = json!(id);
            return Ok(v);
        }
        "GET /api/pilot"
            if req.q("from") == Some("mcp")
                && !Settings::load(&fusion_reads::api::home(api)).mcp =>
        {
            return Err(NOT_OVER_MCP.into());
        }
        "POST /api/pilot/stop" => fusion_pilot::stop(),
        _ => {}
    }
    Ok(status(api, here))
}
