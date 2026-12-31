//! Morning and evening briefings (`/api/briefing…`, ADR-200): told on their page, read aloud there at once, and, when
//! the owner asks for it, made into a podcast episode by themselves and told in the bell and on the phone.
//!
//! What's in one and its words are the crate fusion-briefing's. An episode is made by the built-in workflow
//! `make-briefing` (the node `make.briefing`, then Read it aloud), or, as a conversation, by `make-episode`, whose
//! hosts are written by the owner's AI from the same words. Here's the clock that starts them.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, Method};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use fusion_briefing::choices::{Choices, PARTS, When, minutes};
use fusion_briefing::words::{Briefing, tell};
use fusion_calendar::zone;
use fusion_flow::step::{Class, Inputs, Role, Step, StepCtx, StepOutputs, StepSpec};
use fusion_flow::{Flow, Port, PortType, RunId, RunOptions, Scope, StepError};
use fusion_reads::api::Api;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::added;
use crate::ask::AskState;
use crate::calendar::{aside, mine};
use crate::made;
use crate::original::Original;

pub const ROUTES: [&str; 4] = [
    "GET /api/briefing",
    "GET /api/briefing/choices",
    "PATCH /api/briefing/choices",
    "POST /api/briefing/episode",
];

pub const FLOW_ID: &str = "make-briefing";
/// What was made and told, so nothing is made or told twice.
const STATE: &str = "briefings-made.json";
/// Minutes before its time that one is started, so it's ready then; a conversation is written first.
const EARLY: u32 = 10;
const EARLY_TALK: u32 = 30;
/// Minutes after its time that a morning one is still worth making (the computer slept).
const LATE: u32 = 6 * 60;
/// Seconds after which one that isn't done is given up.
const TOO_LONG: f64 = 3.0 * 3600.0;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Making {
    day: String,
    run: String,
    started: f64,
    /// A conversation the owner's AI writes; when that fails, the plain one is made instead.
    talk: bool,
    /// Asked for on the page: told as soon as it's ready.
    asked: bool,
    /// The episode.
    made: Option<i64>,
    seconds: f64,
    told: bool,
    error: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Kept {
    morning: Making,
    evening: Making,
    /// Everything made here: its id and when, to delete it when its days are up.
    all: Vec<(i64, f64)>,
}

impl Kept {
    fn of(&mut self, w: When) -> &mut Making {
        match w {
            When::Morning => &mut self.morning,
            When::Evening => &mut self.evening,
        }
    }
}

static FILES: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn load(home: &Path) -> Kept {
    std::fs::read(home.join(STATE))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

/// Changes what's kept, under its lock.
fn change<T>(home: &Path, f: impl FnOnce(&mut Kept) -> T) -> Result<T, String> {
    let _held = FILES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut k = load(home);
    let out = f(&mut k);
    let text = serde_json::to_string_pretty(&k).map_err(|e| e.to_string())?;
    fusion_reads::sidecars::write_atomic(&home.join(STATE), &text)
        .map_err(|e| format!("Fusion's folder can't be written: {e}"))?;
    Ok(out)
}

fn home() -> PathBuf {
    fusion_reads::api::home(&added::api())
}

/// The one asked for, or the hour's.
fn which(s: &str) -> Result<When, String> {
    match s.trim() {
        "" | "now" => {
            use chrono::Timelike;
            Ok(When::at(zone::local(zone::here(), zone::now()).hour()))
        }
        s => When::parse(s).ok_or_else(|| "when: morning or evening".into()),
    }
}

/// A briefing, from what Fusion knows now.
fn brief(api: &Arc<Api>, when: When, c: &Choices) -> Result<(Briefing, bool), String> {
    let home = fusion_reads::api::home(api);
    let f =
        fusion_briefing::gather::facts(api, &home, when, c, &mine(&home)).map_err(|e| e.message)?;
    Ok((tell(&f, when, c), f.calendars))
}

/// Who reads it: the names, and their voices as Read it aloud takes them.
fn hosts(c: &Choices, n: usize) -> Vec<Value> {
    ["Sam", "Alex"]
        .iter()
        .take(n)
        .enumerate()
        .map(|(i, or)| {
            let h = c.hosts.get(i).cloned().unwrap_or_default();
            // (a name is what its lines start with, so it can't have a colon in it)
            let name = h.name.replace([':', '\n'], " ");
            let name = name.trim();
            json!({"name": if name.is_empty() { or } else { name }, "voice": h.voice})
        })
        .collect()
}

/// Its words to read aloud, and how: what Read it aloud is asked for.
fn spoken(b: &Briefing, c: &Choices) -> (String, Value) {
    let two = c.voices != "one";
    let mut h = hosts(c, if two { 2 } else { 1 });
    if two && h[0]["name"] == h[1]["name"] {
        h[1]["name"] = json!(format!("{} 2", h[1]["name"].as_str().unwrap_or("Alex")));
    }
    let name = |i: usize| h[i]["name"].as_str().unwrap_or("Sam").to_string();
    let text = if two {
        b.script(&name(0), &name(1))
    } else {
        b.text()
    };
    let ask =
        json!({"title": b.title, "hosts": h, "pace": c.pace, "episode": true, "style": "briefing"});
    (text, ask)
}

// ------------------------------------------------------------------------------------------- the node

/// `make.briefing`.
pub struct MakeBriefing {
    spec: StepSpec,
}

/// The node, for the app's catalogue.
pub fn steps() -> Vec<Arc<dyn Step>> {
    vec![Arc::new(MakeBriefing {
        spec: StepSpec::new("make.briefing", 1, Class::Io)
            .title("Write a briefing")
            .doc(
                "Your morning or evening briefing in words: what's on, what's to do, who wrote, whose birthday it is and \
                 what's new, as you chose on the Briefing page. No AI writes it: it says what Fusion knows, and works on \
                 any computer. Read it aloud makes it a podcast episode; or send the text on to any other node.",
            )
            .group("make")
            .role(Role::Make)
            .input(Port::new("ask", PortType::Any).optional().doc("settings for this run, by name; each wins over the node's own"))
            .output(Port::new("text", PortType::Text).doc("the briefing; with two voices, a script"))
            .output(Port::new("title", PortType::Text).doc("its title"))
            .output(Port::new("ask", PortType::Json).doc("how to read it aloud: hosts, pace and title, for Read it aloud"))
            .params(json!({"type": "object", "properties": {
                "when": {"type": "string", "enum": ["now", "morning", "evening"], "default": "now", "title": "Which one",
                         "x-names": {"now": "The one for the time of day", "morning": "Morning", "evening": "Evening"}},
                "length": {"type": "string", "enum": ["", "short", "usual", "long"], "default": "", "title": "Length",
                           "x-names": {"": "As on the Briefing page", "short": "Short", "usual": "Usual", "long": "Long"}},
                "voices": {"type": "string", "enum": ["", "one", "two"], "default": "", "title": "Voices",
                           "x-names": {"": "As on the Briefing page", "one": "One voice", "two": "Two voices taking turns"}}
            }}))
            .memo(false),
    })]
}

#[async_trait::async_trait]
impl Step for MakeBriefing {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let app = fusion_steps::app_of(ctx.env).ok_or_else(|| {
            StepError::permanent("a briefing is made in the app").with_kind("host")
        })?;
        let api = app.api.clone();
        let pick = |k: &str| {
            inputs
                .get("ask")
                .and_then(|a| a.get(k))
                .and_then(Value::as_str)
                .filter(|v| !v.is_empty())
                .or_else(|| ctx.params.get(k).and_then(Value::as_str))
                .unwrap_or("")
                .to_string()
        };
        let (when, length, voices) = (pick("when"), pick("length"), pick("voices"));
        let done =
            tokio::task::spawn_blocking(move || -> Result<(String, String, Value), String> {
                let when = which(&when)?;
                let mut over = json!({});
                for (k, v) in [("length", length), ("voices", voices)] {
                    if !v.is_empty() {
                        over[k] = json!(v);
                    }
                }
                let c = Choices::load(&fusion_reads::api::home(&api))?.with(&over)?;
                let (b, _) = brief(&api, when, &c)?;
                let (text, ask) = spoken(&b, &c);
                Ok((b.title, text, ask))
            })
            .await
            .map_err(|e| StepError::crash(format!("the step's work stopped: {e}")))?;
        let (title, text, ask) = done.map_err(|e| StepError::transient(e).with_kind("briefing"))?;
        Ok(StepOutputs::default()
            .value("text", json!(text))
            .value("title", json!(title))
            .value("ask", ask))
    }
}

pub fn flow_json() -> Value {
    json!({
        "format": 1, "id": FLOW_ID, "version": 1, "title": "Make a briefing",
        "description": "Your morning or evening briefing, read aloud into a podcast episode. The Briefing page runs it.",
        "enabled": true, "triggers": ["manual"],
        "nodes": [
            {"id": "asked", "step": "flow.input", "title": "Which one"},
            {"id": "brief", "step": "make.briefing", "title": "Write the briefing"},
            {"id": "say", "step": "make.speech", "title": "Read it aloud"}
        ],
        "edges": [
            {"from": "asked.value", "to": "brief.ask"},
            {"from": "brief.text", "to": "say.text"},
            {"from": "brief.title", "to": "say.title"},
            {"from": "brief.ask", "to": "say.ask"}
        ]
    })
}

/// The built-in workflow (the app puts it in beside the others).
pub fn flows() -> Vec<Flow> {
    match Flow::from_json(&flow_json().to_string()) {
        Ok(f) => vec![f],
        Err(p) => {
            eprintln!("briefings: their workflow doesn't read: {p:?}");
            Vec::new()
        }
    }
}

// ------------------------------------------------------------------------------------------- making one

/// Starts one: the run's id. `talk`: the conversation the owner's AI writes.
fn start(api: &Arc<Api>, when: When, c: &Choices, talk: bool) -> Result<String, String> {
    let r = fusion_flow::runner()
        .ok_or("Fusion's workflows aren't running yet. Try again in a minute.")?;
    let (flow, input) = if talk {
        let (b, _) = brief(api, when, c)?;
        let long = (b.seconds(1.0) as f64 / 60.0 * 1.3).ceil().clamp(2.0, 20.0) as u64;
        let (_, mut ask) = spoken(&b, c);
        ask["style"] = json!("conversation");
        ask["text"] = json!(b.text());
        ask["minutes"] = json!(long);
        ask["about"] = json!(format!(
            "This is my {} briefing. Tell it to me, in this order. Say every time, day, name and number exactly as it \
             is here, and add nothing that isn't here.",
            when.name()
        ));
        ("make-episode", ask)
    } else {
        (FLOW_ID, json!({"when": when.name()}))
    };
    let opts = RunOptions {
        input: Some(json!({"value": input})),
        ..RunOptions::default()
    };
    r.start_run(flow, Scope::None, opts)
        .map(|id| id.0)
        .map_err(|p| {
            p.iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("; ")
        })
}

fn begin(api: &Arc<Api>, when: When, c: &Choices, talk: bool, asked: bool) -> Result<(), String> {
    let home = fusion_reads::api::home(api);
    let started = fusion_catalogue::clock::time();
    let run = start(api, when, c, talk);
    change(&home, |k| {
        *k.of(when) = Making {
            day: zone::today(zone::here()).to_string(),
            run: run.clone().unwrap_or_default(),
            started,
            talk,
            asked,
            error: run.clone().err(),
            // (what couldn't be started is said at once on the page, and in the log for the clock's)
            told: run.is_err(),
            ..Making::default()
        };
    })?;
    run.map(|_| ())
}

/// Whether one is due to be started now. `day` 0 is Monday.
fn due(c: &Choices, when: When, m: &Making, today: &str, day: u32, now: u32) -> bool {
    let r = c.ready(when);
    let Some(at) = minutes(&r.at) else {
        return false;
    };
    let early = if c.voices == "talk" {
        EARLY_TALK
    } else {
        EARLY
    };
    // (one asked for earlier in the day isn't the day's: that comes at its time all the same)
    let made = m.day == today
        && !(m.asked && m.told && {
            use chrono::Timelike;
            let t = zone::local(zone::here(), m.started as i64);
            t.hour() * 60 + t.minute() + early < at
        });
    r.on && r.days.contains(&day) && !made && now + early >= at && now <= at + LATE
}

/// How the one that's being made stands, and whether it's time to say it's ready.
fn follow(api: &Arc<Api>, when: When, c: &Choices, now: u32) -> Result<(), String> {
    let home = fusion_reads::api::home(api);
    let m = load(&home).of(when).clone();
    if m.told || m.day.is_empty() {
        return Ok(());
    }
    let mut m = m;
    if m.made.is_none() {
        let start = if when == When::Morning {
            "Morning briefing, "
        } else {
            "Evening briefing, "
        };
        // (how the run stands is read first: one that's done has put what it made in the list by then)
        let info = fusion_flow::runner().and_then(|r| r.run_info(&RunId(m.run.clone())).ok());
        let new = made::since(m.started, start)?;
        if let Some((id, seconds)) = new.iter().find(|x| x.2).map(|x| (x.0, x.1)) {
            m.made = Some(id);
            m.seconds = seconds;
            let at = fusion_catalogue::clock::time();
            let set = m.clone();
            change(&home, |k| {
                k.all.extend(new.iter().map(|x| (x.0, at)));
                *k.of(when) = set;
            })?;
        } else {
            let state = info.map(|i| i.state);
            let old = fusion_catalogue::clock::time() - m.started > TOO_LONG;
            let over = matches!(state.as_deref(), Some("done" | "failed" | "cancelled"));
            if !over && !old {
                return Ok(());
            }
            if m.talk && state.as_deref() != Some("cancelled") {
                // the AI couldn't write it: the plain one, read by the same two voices
                fusion_reads::logs::warning(
                    "briefing: the conversation couldn't be made, so it's read as it is",
                );
                return begin(api, when, c, false, m.asked);
            }
            let stopped = state.as_deref() == Some("cancelled");
            change(&home, |k| {
                let m = k.of(when);
                m.told = true;
                m.error = Some(if stopped {
                    "It was stopped.".into()
                } else {
                    "The recording couldn't be made. Activity says why.".into()
                });
            })?;
            if !stopped {
                note(
                    &home,
                    when,
                    &m.day,
                    "Its recording couldn't be made, but you can read it.",
                    None,
                );
            }
            return Ok(());
        }
    }
    let at = minutes(&c.ready(when).at).unwrap_or(0);
    let today = zone::today(zone::here()).to_string();
    if m.asked || now >= at || m.day != today {
        change(&home, |k| k.of(when).told = true)?;
        // (asked for on the page, where it's seen; told too, since it takes a while)
        let short = brief(api, when, c).map(|(b, _)| b.short())?;
        note(&home, when, &m.day, &short, Some(m.seconds));
    }
    Ok(())
}

fn note(home: &Path, when: When, day: &str, body: &str, seconds: Option<f64>) {
    let title = match seconds {
        Some(s) => {
            let n = (s / 60.0).round().max(1.0) as u64;
            format!(
                "Your {} briefing is ready: {n} {}",
                when.name(),
                if n == 1 { "minute" } else { "minutes" }
            )
        }
        None => format!("Your {} briefing is there to read", when.name()),
    };
    let data = json!({
        "title": title, "body": body, "link": format!("/briefing?when={}", when.name()),
        "key": format!("briefing:{}:{day}", when.name()),
    });
    fusion_reads::notify::post(home, "briefing", &data.to_string());
}

/// Those whose days are up, deleted; only what was made here.
fn tidy(home: &Path, keep: u32) -> Result<(), String> {
    if keep == 0 {
        return Ok(());
    }
    let before = fusion_catalogue::clock::time() - f64::from(keep) * 86_400.0;
    let old: Vec<i64> = load(home)
        .all
        .iter()
        .filter(|(_, at)| *at < before)
        .map(|(id, _)| *id)
        .collect();
    if old.is_empty() {
        return Ok(());
    }
    for id in &old {
        // (deleted by hand already: nothing to do)
        if let Err(e) = made::delete_one(&format!("x{id}")) {
            fusion_reads::logs::info(&format!("briefing: x{id}: {e}"));
        }
    }
    change(home, |k| k.all.retain(|(id, _)| !old.contains(id)))
}

/// One look at the clock; whether something is being made.
fn tick() -> Result<bool, String> {
    use chrono::{Datelike, Timelike};
    let api = added::api();
    let home = fusion_reads::api::home(&api);
    let c = Choices::load(&home)?;
    let t = zone::local(zone::here(), zone::now());
    let (now, day) = (
        t.hour() * 60 + t.minute(),
        t.weekday().num_days_from_monday(),
    );
    let today = t.date().to_string();
    let mut going = false;
    for w in When::BOTH {
        let m = load(&home).of(w).clone();
        if due(&c, w, &m, &today, day, now) && fusion_flow::runner().is_some() {
            begin(&api, w, &c, c.voices == "talk", false)?;
        }
        follow(&api, w, &c, now)?;
        let m = load(&home).of(w).clone();
        going |= !m.told && !m.day.is_empty();
    }
    tidy(&home, c.keep)?;
    Ok(going)
}

pub fn router(state: AskState) -> Router<Original> {
    // (the router is also built without a runtime, to look at its routes)
    if let Ok(now) = tokio::runtime::Handle::try_current() {
        now.spawn(async {
            tokio::time::sleep(Duration::from_secs(20)).await;
            loop {
                let mut wait = 30;
                if fusion_reads::rest::state().is_none() {
                    match tokio::task::spawn_blocking(tick).await {
                        Ok(Ok(true)) => wait = 5,
                        Ok(Ok(false)) => {}
                        Ok(Err(e)) => {
                            fusion_reads::logs::warning(&format!("briefing: {e}"));
                            wait = 300;
                        }
                        Err(e) => {
                            fusion_reads::logs::warning(&format!("briefing: {e}"));
                            wait = 300;
                        }
                    }
                }
                tokio::time::sleep(Duration::from_secs(wait)).await;
            }
        });
    }
    Router::new()
        .route("/api/briefing", get(told))
        .route("/api/briefing/choices", get(chosen).patch(choose))
        .route("/api/briefing/episode", post(episode))
        .with_state(state)
}

// ------------------------------------------------------------------------------------------- the routes

#[derive(Deserialize)]
struct Which {
    #[serde(default)]
    when: String,
}

fn making(m: &Making, today: &str) -> Value {
    let on = m.day == today;
    json!({
        "making": on && m.made.is_none() && m.error.is_none(),
        "made": m.made.filter(|_| on).map(|id| json!({
            "id": id, "file": format!("/api/resources/x{id}/file"), "seconds": m.seconds,
        })),
        "error": m.error.as_ref().filter(|_| on),
    })
}

/// `GET /api/briefing?when=morning|evening`: `{when, day, title, hello, sections, bye, short, text, script, seconds,
/// calendars, episode, ready}`.
async fn told(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    Query(q): Query<Which>,
) -> Response {
    if let Err(r) = s.guard.check(&m, &h) {
        return r.into_response();
    }
    aside(move || {
        let when = which(&q.when)?;
        let api = added::api();
        let home = fusion_reads::api::home(&api);
        let c = Choices::load(&home)?;
        let (b, calendars) = brief(&api, when, &c)?;
        let mut v = b.json();
        let (script, _) = spoken(&b, &c);
        let mut kept = load(&home);
        let mut ep = making(kept.of(when), &b.day.text());
        // (deleted since: there's none)
        if let Some(id) = ep["made"]["id"].as_i64()
            && !made::here(id)
        {
            ep["made"] = Value::Null;
        }
        v["script"] = json!(script);
        v["seconds"] = json!(b.seconds(c.pace));
        v["calendars"] = json!(calendars);
        v["episode"] = ep;
        v["ready"] = json!(c.ready(when));
        Ok(v)
    })
    .await
}

fn choices_json(c: &Choices) -> Value {
    let mut v = json!(c);
    if let Some(o) = v.as_object_mut() {
        o.remove("without");
    }
    v["parts"] = PARTS
        .iter()
        .map(|(id, name, about)| json!({"id": id, "name": name, "about": about, "on": c.has(id)}))
        .collect();
    v["speakers"] = fusion_ml::speech::Voice::here()
        .filter(|x| x.language.starts_with("en") || x.id == fusion_ml::speech::OWN)
        .map(|x| json!({"id": x.id, "name": x.name(), "language": x.language}))
        .collect();
    v
}

/// `GET /api/briefing/choices`.
async fn chosen(State(s): State<AskState>, m: Method, h: HeaderMap) -> Response {
    if let Err(r) = s.guard.check(&m, &h) {
        return r.into_response();
    }
    aside(|| Ok(choices_json(&Choices::load(&home())?))).await
}

/// `PATCH /api/briefing/choices` `{morning: {on, at, days}, evening, parts: {email: false}, length, voices, hosts, pace,
/// keep}`: what isn't said stays.
async fn choose(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> Response {
    if let Err(r) = s.guard.check(&m, &h) {
        return r.into_response();
    }
    aside(move || {
        let home = home();
        let _held = FILES
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let was = Choices::load(&home)?;
        let c = was.clone().with(&body)?;
        c.save(&home)?;
        drop(_held);
        // turned on after its time today: it starts tomorrow, not at once
        for w in When::BOTH {
            if c.ready(w).on && (!was.ready(w).on || was.ready(w).at != c.ready(w).at) {
                use chrono::Timelike;
                let t = zone::local(zone::here(), zone::now());
                if minutes(&c.ready(w).at).is_some_and(|at| t.hour() * 60 + t.minute() > at) {
                    let today = t.date().to_string();
                    change(&home, |k| {
                        let m = k.of(w);
                        if m.day != today {
                            *m = Making {
                                day: today,
                                told: true,
                                error: None,
                                ..Making::default()
                            };
                        }
                    })?;
                }
            }
        }
        Ok(choices_json(&c))
    })
    .await
}

/// `POST /api/briefing/episode` `{when}`: made into an episode now, for the podcast feed or another app.
async fn episode(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> Response {
    if let Err(r) = s.guard.check(&m, &h) {
        return r.into_response();
    }
    aside(move || {
        let when = which(body["when"].as_str().unwrap_or(""))?;
        let api = added::api();
        let c = Choices::load(&home())?;
        begin(&api, when, &c, c.voices == "talk", true)?;
        Ok(json!({"when": when.name(), "making": true}))
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_workflow_reads_and_its_nodes_are_known() {
        let mut cat = fusion_steps::catalog().unwrap();
        for s in steps() {
            cat.register(s).unwrap();
        }
        let flows = flows();
        assert_eq!(flows.len(), 1);
        let problems = flows[0].validate(&cat);
        assert!(problems.is_empty(), "{problems:?}");
    }

    #[test]
    fn one_is_started_a_little_early_once_a_day_and_not_long_after() {
        let c = Choices::default()
            .with(&json!({"morning": {"on": true, "at": "07:00", "days": [0, 1]}}))
            .unwrap();
        let none = Making::default();
        let at = |m: &Making, day, now| due(&c, When::Morning, m, "2026-12-29", day, now);
        assert!(!at(&none, 1, 6 * 60 + 45));
        assert!(at(&none, 1, 6 * 60 + 50));
        // (the computer slept until nine; until the evening)
        assert!(at(&none, 1, 9 * 60));
        assert!(!at(&none, 1, 18 * 60));
        assert!(!at(&none, 2, 7 * 60));
        let done = Making {
            day: "2026-12-29".into(),
            ..Making::default()
        };
        assert!(!at(&done, 1, 7 * 60));
        // (one asked for before that isn't it, one asked for since is)
        let asked = |hour: u32| {
            use chrono::Timelike;
            let started = (0..24)
                .map(|h| 1_798_500_000 + h * 3600)
                .find(|t| zone::local(zone::here(), *t).hour() == hour)
                .unwrap() as f64;
            Making {
                asked: true,
                told: true,
                started,
                ..done.clone()
            }
        };
        assert!(at(&asked(3), 1, 7 * 60));
        assert!(!at(&asked(8), 1, 9 * 60));
        assert!(!due(&c, When::Evening, &none, "2026-12-29", 1, 19 * 60));
    }

    #[test]
    fn two_hosts_never_share_a_name() {
        let c = Choices::default()
            .with(&json!({"voices": "two", "hosts": [{"name": "Kit: a"}, {"name": "Kit: a"}]}))
            .unwrap();
        let b = tell(&Default::default(), When::Morning, &c);
        let (text, ask) = spoken(&b, &c);
        assert_eq!(ask["hosts"][1]["name"], "Kit  a 2");
        assert!(text.contains("Kit  a 2: "), "{text}");
    }
}
