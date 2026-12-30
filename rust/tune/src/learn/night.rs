//! The night's learning (ADR-184): when nobody is using this computer, Fusion looks at what is new for each model it
//! can teach, makes the examples, teaches the ones it is worth it for, and says in the morning what it learned or why
//! it didn't.
//!
//! Off until the person turns it on ([`Night::on`]). While it's off nothing here runs and the loops go on as they did
//! (a look every ten minutes, by day). While it's on they don't start by day any more: only a training that is still
//! going is looked at.
//!
//! A pass is owed from the night's start ([`Night::from`]) and runs at the first moment the computer is free: nobody
//! has touched it for [`Night::away`] minutes, it's on mains power, cool, not low on room, no backup is running and
//! Fusion isn't paused. The app says so ([`Host::free`]). A computer that slept through the night learns the next time
//! it is left alone. The pass stops, between two steps, when any of that ends, and goes on later where it was.
//!
//! In a pass:
//!
//! 1. **Examples.** Questions about files that have none yet ([`Host::write_questions`]), by the models here, or by
//!    the person's connected AI when they chose that, agreed to that provider by name, and up to a monthly limit.
//! 2. **Worth it?** Each loop that is on: enough new corrections or examples since it last learned ([`worth`]).
//! 3. **Teach, judge, use** ([`super::turn`]): on this computer, or for the speech model on one of the person's own
//!    computers when this one can't. Never on a rented one unless the person set the loop to it.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::time::{Duration, Instant};

use chrono::{Local, NaiveDateTime, NaiveTime, TimeZone};
use fusion_catalogue::Store;
use fusion_config::Result;
use fusion_reads::api::Api;
use pycompat::Py;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{Loop, Run, Settings, Switch, TurnOptions, Why, at, i, int_of, made, str_of, t, terms};
use crate::schema;
use crate::store::{in_txn, now, value_error};

/// New corrections or examples that make a night's training worth it (fewer wait for the loop's `days`).
pub const ENOUGH: i64 = 10;
/// Files questions are written about in one night, at most.
pub const FILES: usize = 40;
/// How long the computer must have been left alone by day, when the night was missed.
const CATCH_UP_AWAY: u32 = 60;
/// The workflow name the connected AI's spending is counted under.
pub const SPEND_FLOW: &str = "learning-night";

/// Who writes the examples.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Writer {
    /// Models on this computer.
    Here,
    /// The AI in Settings › AI.
    Connected,
}

/// The night's settings (`<home>/tune/night.json`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Night {
    pub on: bool,
    /// `HH:MM`, this computer's time.
    pub from: String,
    pub to: String,
    /// Minutes nobody has used the computer.
    pub away: u32,
    /// A surely better model is used at once, or waits for the person.
    pub switch: Switch,
    pub writer: Writer,
    /// The provider the person agreed to send passages to ([`Connected::name`]); another one asks again.
    pub agreed: String,
    /// What the connected AI may cost a month, in USD.
    pub budget: f64,
}

impl Default for Night {
    fn default() -> Night {
        Night {
            on: false,
            from: "01:00".into(),
            to: "06:00".into(),
            away: 30,
            switch: Switch::Auto,
            writer: Writer::Here,
            agreed: String::new(),
            budget: 1.0,
        }
    }
}

/// The AI in Settings › AI.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Connected {
    pub provider: String,
    pub base_url: String,
    pub model: String,
}

impl Connected {
    /// What the person agrees to: the provider and its address.
    pub fn name(&self) -> String {
        format!("{} {}", self.provider, self.base_url)
            .trim()
            .to_string()
    }
}

/// What writing questions came to.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Wrote {
    pub files: usize,
    pub questions: usize,
    /// Why it stopped early or did nothing, for the person.
    pub note: String,
}

/// What the app does for the night.
pub trait Host: Send + Sync {
    /// Whether learning may use the computer now: nobody has touched it for `away` and nothing else needs it. Else
    /// why not, in words for the person.
    fn free(&self, home: &Path, away: Duration) -> std::result::Result<(), String>;
    /// The computer kept from falling asleep until what this gives is dropped.
    fn awake(&self) -> Box<dyn std::any::Any + Send> {
        Box::new(())
    }
    /// The AI in Settings › AI (None: none set up).
    fn connected(&self) -> Option<Connected> {
        None
    }
    /// Questions written about files that have none, `files` at most.
    fn write_questions(
        &self,
        st: &Store,
        home: &Path,
        writer: Writer,
        budget: f64,
        files: usize,
        stop: &dyn Fn() -> bool,
    ) -> Result<Wrote>;
}

static HOST: RwLock<Option<Arc<dyn Host>>> = RwLock::new(None);

/// The app's part (None: taken away, for tests).
pub fn set_host(h: Option<Arc<dyn Host>>) {
    *HOST.write().unwrap_or_else(PoisonError::into_inner) = h;
}

fn host() -> Option<Arc<dyn Host>> {
    HOST.read().unwrap_or_else(PoisonError::into_inner).clone()
}

// ------------------------------------------------------------------------------------------------ settings

fn file(home: &Path) -> PathBuf {
    home.join("tune").join("night.json")
}

/// The settings (off when there are none, or they can't be read).
pub fn load(home: &Path) -> Night {
    fusion_crypt::door::read(file(home))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn clock(s: &str) -> Option<NaiveTime> {
    NaiveTime::parse_from_str(s.trim(), "%H:%M").ok()
}

/// The settings changed by the fields given.
pub fn set(home: &Path, changes: &serde_json::Map<String, Value>) -> Result<Night> {
    let mut n = load(home);
    for (k, v) in changes {
        match k.as_str() {
            "on" => {
                n.on = v
                    .as_bool()
                    .ok_or_else(|| value_error("on: true or false"))?
            }
            "from" | "to" => {
                let s = v
                    .as_str()
                    .filter(|s| clock(s).is_some())
                    .ok_or_else(|| value_error(format!("{k}: a time such as 01:00")))?
                    .trim()
                    .to_string();
                if k == "from" { n.from = s } else { n.to = s }
            }
            "away" => {
                n.away = v
                    .as_u64()
                    .filter(|m| (5..=480).contains(m))
                    .ok_or_else(|| value_error("away: minutes nobody has used it, 5 to 480"))?
                    as u32;
            }
            "switch" => {
                n.switch = v.as_str().and_then(Switch::parse).ok_or_else(|| {
                    value_error("switch: auto (use a better one at once) or ask (wait for you)")
                })?;
            }
            "writer" => {
                n.writer = match v.as_str() {
                    Some("here") => Writer::Here,
                    Some("connected") => Writer::Connected,
                    _ => {
                        return Err(value_error(
                            "writer: here (models on this computer) or connected (the AI in Settings › AI)",
                        ));
                    }
                };
            }
            // `agree: true` is a yes to the AI set up now, by name; it doesn't carry over to another one
            "agree" => {
                let yes = v
                    .as_bool()
                    .ok_or_else(|| value_error("agree: true or false"))?;
                n.agreed = if yes {
                    host()
                        .and_then(|h| h.connected())
                        .ok_or_else(|| {
                            value_error("no AI is connected: set one up in Settings › AI first")
                        })?
                        .name()
                } else {
                    String::new()
                };
            }
            "budget" => {
                n.budget = v
                    .as_f64()
                    .filter(|b| (0.0..=1000.0).contains(b))
                    .ok_or_else(|| value_error("budget: USD a month, 0 to 1000"))?;
            }
            other => {
                return Err(value_error(format!(
                    "{other}: not a setting of the night's learning"
                )));
            }
        }
    }
    if n.from == n.to {
        return Err(value_error(
            "from and to are the same time: leave some time to learn",
        ));
    }
    // asked for when this is chosen, not on every change: a provider changed later is refused by `writer` instead
    if changes.contains_key("writer")
        && n.writer == Writer::Connected
        && let c = host()
            .and_then(|h| h.connected())
            .ok_or_else(|| value_error("no AI is connected: set one up in Settings › AI first"))?
        && !fusion_spend::prices::is_local(&c.provider, &c.base_url)
        && n.agreed != c.name()
    {
        return Err(value_error(format!(
            "{} would be sent passages of your files: send agree: true with writer: connected to say yes to that",
            c.provider
        )));
    }
    let p = file(home);
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d)
            .map_err(|e| value_error(format!("can't make {}: {e}", d.display())))?;
    }
    crate::adapter::write_atomic(&p, &serde_json::to_vec_pretty(&n).unwrap_or_default())?;
    Ok(n)
}

/// Who writes tonight, and why it isn't the one chosen when it isn't.
fn writer(n: &Night, c: Option<&Connected>) -> (Writer, Option<String>) {
    if n.writer == Writer::Here {
        return (Writer::Here, None);
    }
    match c {
        None => (
            Writer::Here,
            Some("no AI is connected, so it was left to the models here".into()),
        ),
        Some(c) if fusion_spend::prices::is_local(&c.provider, &c.base_url) => {
            (Writer::Connected, None)
        }
        Some(c) if n.agreed == c.name() => (Writer::Connected, None),
        Some(c) => (
            Writer::Here,
            Some(format!(
                "the AI in Settings › AI is {} now and you haven't agreed to that one, so it was left to the \
                 models here",
                c.provider
            )),
        ),
    }
}

// ------------------------------------------------------------------------------------------------ when

/// The newest start of a night at or before `at`, and whether `at` is still in that night.
pub fn window(n: &Night, at: NaiveDateTime) -> (NaiveDateTime, bool) {
    let from = clock(&n.from).unwrap_or_default();
    let to = clock(&n.to).unwrap_or_default();
    let mut start = at.date().and_time(from);
    if start > at {
        start -= chrono::Duration::days(1);
    }
    let mut end = start.date().and_time(to);
    if end <= start {
        end += chrono::Duration::days(1);
    }
    (start, at < end)
}

fn epoch(t: NaiveDateTime) -> f64 {
    Local
        .from_local_datetime(&t)
        .earliest()
        .map_or_else(|| t.and_utc().timestamp() as f64, |x| x.timestamp() as f64)
}

// ------------------------------------------------------------------------------------------------ the nights kept

/// What a night did with one model.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Did {
    pub kind: String,
    pub title: String,
    /// The run's state, or `nothing` when it wasn't worth a training.
    pub state: String,
    /// In words for the person.
    pub text: String,
    pub run: Option<i64>,
}

/// A night, as kept.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Kept {
    pub id: i64,
    /// going | done | stopped
    pub state: String,
    pub started: f64,
    pub ended: Option<f64>,
    /// Why it stopped early.
    pub note: String,
    pub wrote: Wrote,
    pub models: Vec<Did>,
    pub told: bool,
}

impl Kept {
    /// One line for the person: what the night came to.
    pub fn headline(&self) -> String {
        let of = |states: &[&str]| -> Vec<&str> {
            self.models
                .iter()
                .filter(|d| states.contains(&d.state.as_str()))
                .map(|d| d.title.as_str())
                .collect()
        };
        let better = of(&["switched"]);
        let waiting = of(&["waiting"]);
        if !better.is_empty() {
            format!("Better now: {}", better.join(", ").to_lowercase())
        } else if !waiting.is_empty() {
            format!(
                "Better, if you say so: {}",
                waiting.join(", ").to_lowercase()
            )
        } else if !of(&["training"]).is_empty() {
            "Still learning: it goes on tonight".into()
        } else if !of(&["failed"]).is_empty() {
            "Something couldn't be taught".into()
        } else if !of(&["kept"]).is_empty() {
            "Tried, but what is in use is still best".into()
        } else if self.state == "stopped" && self.models.is_empty() {
            "Didn't get to learn".into()
        } else {
            "Nothing new to learn".into()
        }
    }

    /// Whether the morning needs a notification: something changed, waits or went wrong. The rest is on the page.
    fn worth_telling(&self) -> bool {
        self.models
            .iter()
            .any(|d| matches!(d.state.as_str(), "switched" | "waiting" | "failed"))
    }

    pub fn to_json(&self) -> Value {
        let mut v = json!(self);
        if let Some(o) = v.as_object_mut() {
            o.insert("headline".into(), json!(self.headline()));
        }
        v
    }
}

fn here(st: &Store) -> Result<bool> {
    Ok(schema::here(st)? && schema::version(st)? >= schema::NIGHTS_STEP)
}

fn read(r: &fusion_catalogue::sql::Row) -> Kept {
    let detail: Value = str_of(at(r, "detail"))
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or(Value::Null);
    let part = |k: &str| detail.get(k).cloned().unwrap_or(Value::Null);
    Kept {
        id: int_of(at(r, "id")).unwrap_or(0),
        state: str_of(at(r, "state")).unwrap_or_default(),
        started: super::float_of(at(r, "started")).unwrap_or(0.0),
        ended: super::float_of(at(r, "ended")),
        note: str_of(at(r, "note")).unwrap_or_default(),
        wrote: serde_json::from_value(part("wrote")).unwrap_or_default(),
        models: serde_json::from_value(part("models")).unwrap_or_default(),
        told: int_of(at(r, "told")).unwrap_or(0) != 0,
    }
}

/// The nights, newest first.
pub fn nights(st: &Store, limit: i64) -> Result<Vec<Kept>> {
    if !here(st)? {
        return Ok(Vec::new());
    }
    Ok(st
        .with(|db| {
            db.all(
                "SELECT * FROM learn_nights ORDER BY id DESC LIMIT ?",
                &[i(limit.clamp(1, 400))],
            )
        })?
        .iter()
        .map(read)
        .collect())
}

fn keep(st: &Store, k: &Kept) -> Result<i64> {
    schema::ensure(st)?;
    let args = [
        t(&k.state),
        Py::Float(k.started),
        k.ended.map_or(Py::None, Py::Float),
        t(&k.note),
        t(&json!({"wrote": k.wrote, "models": k.models}).to_string()),
        i(i64::from(k.told)),
    ];
    in_txn(st, |db| {
        if k.id == 0 {
            db.execute(
                "INSERT INTO learn_nights(state, started, ended, note, detail, told) VALUES (?, ?, ?, ?, ?, ?)",
                &args,
            )?;
            Ok(db
                .first("SELECT last_insert_rowid() AS id", &[])?
                .and_then(|r| int_of(at(&r, "id")))
                .unwrap_or(0))
        } else {
            let mut args = args.to_vec();
            args.push(i(k.id));
            db.execute(
                "UPDATE learn_nights SET state = ?, started = ?, ended = ?, note = ?, detail = ?, told = ? WHERE id = ?",
                &args,
            )?;
            Ok(k.id)
        }
    })
}

// ------------------------------------------------------------------------------------------------ the pass going on

struct Going {
    home: PathBuf,
    /// The person asked for it now: only a stop, or a pause, ends it.
    asked: bool,
    away: Duration,
    until: Option<f64>,
    stop: Arc<dyn Fn() -> bool + Send + Sync>,
    over: Option<String>,
    looked: Option<Instant>,
    doing: String,
}

static GOING: Mutex<Option<Going>> = Mutex::new(None);

fn going() -> std::sync::MutexGuard<'static, Option<Going>> {
    GOING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// How often the computer is looked at while a pass goes on.
const LOOK: Duration = Duration::from_secs(5);

/// Whether the pass going on must stop (true when there is none).
pub(super) fn over() -> bool {
    if let Some(why) = fusion_reads::rest::state().map(|_| "Fusion was paused") {
        if let Some(g) = going().as_mut() {
            g.over.get_or_insert_with(|| why.into());
        }
        return true;
    }
    let (home, away) = {
        let mut held = going();
        let Some(g) = held.as_mut() else { return true };
        if g.over.is_none() {
            if (g.stop)() {
                g.over = Some("you stopped it".into());
            } else if g.until.is_some_and(|u| now() >= u) {
                g.over = Some("the night was over".into());
            }
        }
        if g.over.is_some() {
            return true;
        }
        if g.asked || g.looked.is_some_and(|l| l.elapsed() < LOOK) {
            return false;
        }
        g.looked = Some(Instant::now());
        (g.home.clone(), g.away)
    };
    let Some(Err(why)) = host().map(|h| h.free(&home, away)) else {
        return false;
    };
    if let Some(g) = going().as_mut() {
        g.over = Some(why);
    }
    true
}

fn doing(what: &str) {
    if let Some(g) = going().as_mut() {
        g.doing = what.to_string();
    }
}

/// What the pass going on is doing now.
pub fn now_doing() -> Option<String> {
    going().as_ref().map(|g| g.doing.clone())
}

struct End;

impl Drop for End {
    fn drop(&mut self) {
        *going() = None;
    }
}

// ------------------------------------------------------------------------------------------------ worth it?

/// Whether a night's training of a loop is worth it: Ok, or why not in words for the person.
pub fn worth(
    st: &Store,
    home: &Path,
    lp: Loop,
    s: &Settings,
) -> Result<std::result::Result<(), String>> {
    if !s.auto || s.runs_a_day == 0 {
        return Ok(Err("turned off".into()));
    }
    if super::training(st, lp)?.is_some() {
        return Ok(Ok(()));
    }
    let last = super::last_trained(st, lp)?;
    let (total, fresh) = super::counts(st, home, lp, last.as_ref())?;
    let own = made::count(st, lp)?;
    let own_of = |r: &Run| r.report.get("made").and_then(Value::as_i64).unwrap_or(0);
    let new = fresh + (own - last.as_ref().map_or(0, own_of)).max(0);
    let days = |r: &Run, d: f64| now() - r.started >= d * 86_400.0;
    if new == 0 {
        return Ok(Err("nothing new to learn from".into()));
    }
    let late = s.days > 0 && last.as_ref().is_some_and(|r| days(r, s.days as f64));
    if new < ENOUGH.min(s.every) && !late {
        return Ok(Err(format!(
            "only {new} new to learn from, it waits for {}",
            ENOUGH.min(s.every)
        )));
    }
    // the same corrections and examples didn't do last time: not again before a week, unless there's more
    if let Some(r) = super::runs(st, lp, 1)?.first()
        && matches!(
            r.state.as_str(),
            "failed" | "needs_corrections" | "needs_setup" | "stopped"
        )
        && r.corrections == total
        && own_of(r) == own
        && r.report.get("cut").and_then(Value::as_bool) != Some(true)
        && !days(r, 7.0)
    {
        return Ok(Err(r.note.clone().unwrap_or_else(|| "waiting".into())));
    }
    Ok(Ok(()))
}

/// The speech model's place when the person set none: this computer's VM, else one of their own computers that can.
/// A rented one is never picked here.
pub(super) fn own_place() -> Option<String> {
    use fusion_sandbox::Place;
    if fusion_sandbox::exec_for(&Place::Here).is_ok() {
        return Some("sandbox".into());
    }
    fusion_sandbox::machines()
        .into_iter()
        .find(|m| m.ready && matches!(Place::parse(&m.place), Place::Node(_)))
        .map(|m| m.place)
}

/// A turn in words for the person.
fn words(lp: Loop, r: &Run) -> String {
    let of = |x: Option<f64>| x.map_or("?".into(), |x| format!("{:.0}", x * 100.0));
    let (mut new, mut old) = (of(r.candidate_score), of(r.current_score));
    if new == old {
        let fine = |x: Option<f64>| x.map_or("?".into(), |x| format!("{:.1}", x * 100.0));
        (new, old) = (fine(r.candidate_score), fine(r.current_score));
    }
    let scores = format!(
        "it scores {new} of 100 on examples it had never seen, the one before scored {old}"
    );
    let note = r.note.clone().unwrap_or_default();
    match r.state.as_str() {
        "switched" => format!("Learned something and is in use: {scores}."),
        "waiting" => {
            let why = if note.contains("could be luck") {
                " That could be luck with so few examples, so it isn't used by itself.".to_string()
            } else if let Some(harm) = r.report.get("harms").and_then(Value::as_str) {
                format!(" But {harm}.")
            } else {
                String::new()
            };
            format!("A better one waits for your OK: {scores}.{why}")
        }
        "kept" => format!(
            "Tried, but it didn't get better: {new} of 100 on examples it had never seen, the one in use {old}. \
             Nothing changed."
        ),
        "training" => format!("Still learning: {note}."),
        "stopped" | "failed" | "needs_setup" | "needs_corrections" | "no_new" => {
            let mut c = note.chars();
            let first = c.next().map(|f| f.to_uppercase().collect::<String>());
            format!(
                "{}{}.",
                first.unwrap_or_default(),
                c.as_str().trim_end_matches('.')
            )
        }
        _ => format!("{}: {note}", lp.title()),
    }
}

// ------------------------------------------------------------------------------------------------ a pass

/// The order models learn in: the quick ones first, those that take hours last.
fn order() -> Vec<Loop> {
    let mut all = super::loops();
    all.sort_by_key(|l| match l {
        Loop::Ask | Loop::Agent => 1,
        Loop::Cheap => 2,
        Loop::Speech => 3,
        _ => 0,
    });
    all
}

/// Who wants a pass, and what ends it.
struct How {
    asked: bool,
    until: Option<f64>,
    away: Duration,
}

/// One pass: the night's, or one the person wants now. `kept` is tonight's when it was stopped before.
fn pass(
    st: &Store,
    home: &Path,
    n: &Night,
    how: How,
    kept: Option<Kept>,
    stop: Arc<dyn Fn() -> bool + Send + Sync>,
    api: Option<&Arc<Api>>,
) -> Result<Option<Kept>> {
    {
        let mut held = going();
        if held.is_some() {
            return Ok(None);
        }
        *held = Some(Going {
            home: home.to_path_buf(),
            asked: how.asked,
            away: how.away,
            until: how.until,
            stop,
            over: None,
            looked: None,
            doing: "looking for what is new".into(),
        });
    }
    let _end = End;
    let host = host();
    let _awake = host.as_ref().map(|h| h.awake());
    let mut k = kept.unwrap_or(Kept {
        id: 0,
        state: String::new(),
        started: now(),
        ended: None,
        note: String::new(),
        wrote: Wrote::default(),
        models: Vec::new(),
        told: false,
    });
    k.state = "going".into();
    k.ended = None;
    k.note = String::new();
    k.id = keep(st, &k)?;
    let done = teach_all(st, home, n, host.as_ref(), &mut k, api);
    let over = going().as_ref().and_then(|g| g.over.clone());
    k.ended = Some(now());
    k.state = if over.is_some() { "stopped" } else { "done" }.into();
    k.note = match (&done, over) {
        (Err(e), _) => e.message.clone(),
        (_, Some(why)) => why,
        _ => String::new(),
    };
    keep(st, &k)?;
    done.map(|()| Some(k))
}

fn teach_all(
    st: &Store,
    home: &Path,
    n: &Night,
    host: Option<&Arc<dyn Host>>,
    k: &mut Kept,
    api: Option<&Arc<Api>>,
) -> Result<()> {
    if let Some(h) = host
        && k.wrote.files < FILES
        && super::settings(st, Loop::Meaning)?.auto
        && !over()
    {
        doing("writing questions about your new files");
        let (who, instead) = writer(n, h.connected().as_ref());
        match h.write_questions(st, home, who, n.budget, FILES - k.wrote.files, &over) {
            Ok(w) => {
                k.wrote.files += w.files;
                k.wrote.questions += w.questions;
                k.wrote.note = [instead.unwrap_or_default(), w.note]
                    .into_iter()
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join("; ");
            }
            // no questions tonight isn't the end of the night
            Err(e) => k.wrote.note = e.message,
        }
        keep(st, k)?;
    }
    for lp in order() {
        if over() {
            return Ok(());
        }
        let s = super::settings(st, lp)?;
        let put = |k: &mut Kept, d: Did| {
            k.models.retain(|x| x.kind != d.kind);
            k.models.push(d);
        };
        let nothing = |text: String| Did {
            kind: lp.name().into(),
            title: lp.title(),
            state: "nothing".into(),
            text,
            run: None,
        };
        if lp.has_teacher()
            && s.auto
            && let Some(teacher) = super::teacher::of(lp)
        {
            doing(&format!("making examples: {}", lp.title().to_lowercase()));
            if let Err(e) = teacher.gather(st, home, &over) {
                log::info!(
                    "learning: no new examples for the {} loop: {}",
                    lp.name(),
                    e.message
                );
            }
        }
        if let Err(why) = worth(st, home, lp, &s)? {
            // what an earlier part of this night did with it stays
            if !k
                .models
                .iter()
                .any(|d| d.kind == lp.name() && d.run.is_some())
            {
                put(k, nothing(format!("{}.", super::capital(&why))));
            }
            continue;
        }
        doing(&format!("teaching: {}", lp.title().to_lowercase()));
        let opts = TurnOptions {
            by_night: true,
            ..TurnOptions::default()
        };
        let r = match super::turn(st, home, lp, Why::Night, &opts, api) {
            Ok(r) => wait_here(st, home, lp, r, api)?,
            Err(e) => {
                put(
                    k,
                    Did {
                        state: "failed".into(),
                        ..nothing(format!("It couldn't be taught: {}.", e.message))
                    },
                );
                continue;
            }
        };
        put(
            k,
            Did {
                kind: lp.name().into(),
                title: lp.title(),
                state: r.state.clone(),
                text: words(lp, &r),
                run: Some(r.id),
            },
        );
        keep(st, k)?;
    }
    Ok(())
}

/// A training in this computer's VM is waited for: it's part of the night, and ends with it. One on another computer
/// goes on by itself and is judged when it's done.
fn wait_here(st: &Store, home: &Path, lp: Loop, mut r: Run, api: Option<&Arc<Api>>) -> Result<Run> {
    let local = |r: &Run| {
        lp == Loop::Speech
            && r.state == "training"
            && r.report.get("here").and_then(Value::as_bool) == Some(true)
    };
    while local(&r) {
        if over() {
            let name = r.candidate.clone().unwrap_or_default();
            crate::speech::job::stop(home, &name)?;
            if let Some(o) = r.report.as_object_mut() {
                o.insert("cut".into(), json!(true));
            }
            return super::end(
                st,
                r,
                "stopped",
                "the training needed longer than this computer was free".into(),
            );
        }
        std::thread::sleep(Duration::from_secs(5));
        r = super::look_now(st, home, lp, r, api)?;
    }
    Ok(r)
}

/// How many of the speech model's newest trainings here ran out of night, one after the other.
pub(super) fn cut_short(st: &Store) -> Result<usize> {
    Ok(super::runs(st, Loop::Speech, 5)?
        .iter()
        .take_while(|r| r.report.get("cut").and_then(Value::as_bool) == Some(true))
        .count())
}

/// Tonight's pass, when one is owed and the computer is free (the learning thread calls this at every look): the night
/// as it ended, or None when there was nothing to do now.
pub fn tick(st: &Store, home: &Path, api: Option<&Arc<Api>>) -> Result<Option<Kept>> {
    let n = load(home);
    let (start, in_night) = window(&n, Local::now().naive_local());
    let newest = nights(st, 1)?.into_iter().next();
    if n.on && !in_night {
        tell(st, home, newest.as_ref())?;
    }
    if !n.on {
        return Ok(None);
    }
    let since = epoch(start);
    let tonight = newest.filter(|k| k.started >= since);
    if tonight.as_ref().is_some_and(|k| k.state == "done") {
        return Ok(None);
    }
    let away = Duration::from_secs(
        60 * u64::from(if in_night {
            n.away
        } else {
            n.away.max(CATCH_UP_AWAY)
        }),
    );
    if fusion_reads::rest::state().is_some() {
        return Ok(None);
    }
    if let Some(h) = host()
        && let Err(why) = h.free(home, away)
    {
        log::debug!("learning: not now: {why}");
        return Ok(None);
    }
    let until = in_night.then(|| {
        let mut end = start.date().and_time(clock(&n.to).unwrap_or_default());
        if end <= start {
            end += chrono::Duration::days(1);
        }
        epoch(end)
    });
    pass(
        st,
        home,
        &n,
        How {
            asked: false,
            until,
            away,
        },
        tonight,
        Arc::new(|| false),
        api,
    )
}

/// A pass now, because the person asked: whatever the hour, and whether or not nights are on.
pub fn now_please(
    st: &Store,
    home: &Path,
    stop: Arc<dyn Fn() -> bool + Send + Sync>,
    api: Option<&Arc<Api>>,
) -> Result<Kept> {
    let n = load(home);
    let how = How {
        asked: true,
        until: None,
        away: Duration::ZERO,
    };
    pass(st, home, &n, how, None, stop, api)?
        .ok_or_else(|| value_error("Fusion is learning already"))
}

/// The morning's notification, once a night, when something came of it.
fn tell(st: &Store, home: &Path, newest: Option<&Kept>) -> Result<()> {
    let Some(k) = newest.filter(|k| !k.told && k.ended.is_some()) else {
        return Ok(());
    };
    if k.worth_telling() {
        let body: Vec<String> = k
            .models
            .iter()
            .filter(|d| matches!(d.state.as_str(), "switched" | "waiting" | "failed"))
            .map(|d| format!("{}: {}", d.title, d.text))
            .collect();
        let data = json!({"title": k.headline(), "body": body.join("\n"), "link": "/learning",
                          "key": format!("learned:{}", k.id)});
        fusion_reads::notify::post(home, "learned", &data.to_string());
    }
    let told = Kept {
        told: true,
        ..k.clone()
    };
    keep(st, &told).map(|_| ())
}

/// The night as the pages show it.
pub fn view(st: &Store, home: &Path) -> Result<Value> {
    let n = load(home);
    let connected = host().and_then(|h| h.connected());
    let doing = now_doing();
    let (_, in_night) = window(&n, Local::now().naive_local());
    let next = if let Some(d) = &doing {
        format!("Going on now: {d}")
    } else if !n.on {
        "Off".to_string()
    } else if in_night {
        "Tonight, as soon as this computer is free".to_string()
    } else {
        format!(
            "From {}, once nobody has used this computer for {} minutes",
            n.from, n.away
        )
    };
    Ok(json!({
        "settings": n,
        "doing": doing,
        "next": next,
        "connected": connected.map(|c| json!({
            "provider": c.provider, "model": c.model, "agreed": n.agreed == c.name(),
            "here": fusion_spend::prices::is_local(&c.provider, &c.base_url),
            "terms": terms::of(&c.provider, &c.base_url, terms::Teaches::Finding),
        })),
        "nights": nights(st, 14)?.iter().map(Kept::to_json).collect::<Vec<_>>(),
    }))
}
