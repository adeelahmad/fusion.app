//! The learning loop (ADR-103, plan unit LL): the owner's corrections teach Fusion, one turn at a time, and Fusion
//! only uses what it learnt when it is better than what it uses now.
//!
//! There is a loop for every model Fusion can train ([`LOOPS`], ADR-126): faces, voices and pictures (Same or not?
//! answers), search by meaning (passage answers, similarity sets included), reranking (Which passage answers? picks),
//! the speech model (corrected and picked lines) and the cheap model (Better answer? picks). The last four are in
//! [`more`]; they keep the same six steps, with the speech model and the cheap model training away from this process
//! (a VM, a compute plugin), so their turn starts a training (`training`) that a later look finishes.
//!
//! A turn of a kind's loop (faces, voices, pictures: the "Same or not?" answers are the corrections):
//!
//! 1. **Corrections.** The owner's answers so far, and how many are new since the last turn that trained. A turn the
//!    loop starts by itself waits for `every` new ones; one started by hand needs at least one new answer (or none
//!    trained before).
//! 2. **Curate.** The answers are put in the kind's dataset (`same-faces`, `same-voices`, `same-pictures`) and its
//!    draft is frozen: the run names the frozen version it learnt from, so every adapter can be traced to its rows.
//! 3. **Train.** A linear adapter on the model's own prints, in this process on the CPU ([`crate::train`]), as the
//!    Same or not? page trains one.
//! 4. **Evaluate.** On answers held out of training (split by anchor, the same rule every turn): the model as it is,
//!    the adapter in use now, and the new one, scored alike (the area under the ROC curve: how often a pair that is
//!    the same scores above one that is not).
//! 5. **Decide.** Better by at least `min_gain` than what is in use: used at once when the owner chose `switch:
//!    auto`, otherwise the run waits for the owner (`switch` or `keep`). Not better: kept out, said why.
//! 6. **Roll back.** One call puts back what was in use before the last switch.
//!
//! A budget stops a loop: at most `runs_a_day` trainings a day per kind. Every turn, whatever it ends in, is a row of
//! `learn_runs` with its numbers. [`tick`] runs the loops that are on (the local ones are on unless the owner turned
//! them off; the cheap model's, which costs money, only when the owner turns it on), and the app calls it every
//! [`LOOK_EVERY`]: a loop runs when `every` new corrections are in, or when any are and it hasn't trained for `days`.

pub mod api;
pub mod demo;
pub mod made;
pub mod more;
pub mod night;
pub mod teacher;
pub mod terms;

use std::path::Path;
use std::sync::{Mutex, OnceLock};

use fusion_catalogue::Store;
use fusion_catalogue::sql::Row;
use fusion_config::{PyError, Result};
use pycompat::Py;
use serde::Serialize;
use serde_json::{Value, json};

use crate::same::{self, Kind, view};
use crate::schema;
use crate::store::{in_txn, lookup_error, now, value_error};
use crate::train::Options;

/// A learning loop: one per model Fusion can train (ADR-103, ADR-126).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Loop {
    /// Faces, voices, pictures: adapters trained from Same or not? answers.
    Same(Kind),
    /// Search by meaning's embedding adapter, from the owner's passage answers (similarity sets' too).
    Meaning,
    /// Which passage answers a question: the same kind of adapter, from the owner's reranking picks.
    Rerank,
    /// The speech model (whisper), from the lines the owner corrected or picked.
    Speech,
    /// The cheap model for bulk work, fine-tuned on the owner's Better answer? picks.
    Cheap,
    /// The model behind Ask, taught by the part of the app that runs it ([`teacher`]; ADR-184).
    Ask,
    /// The model that uses the computer, taught by what a person showed it and put right (ADR-216).
    Agent,
}

/// The loops another part of the app teaches.
const TAUGHT: [Loop; 2] = [Loop::Ask, Loop::Agent];

/// Every loop this Fusion has, in the order the Learning page shows them: the built-in ones, and those a
/// [`teacher`] was given for.
pub fn loops() -> Vec<Loop> {
    let mut all = LOOPS.to_vec();
    all.extend(TAUGHT.into_iter().filter(|l| teacher::of(*l).is_some()));
    all
}

/// The loops that are always there.
pub const LOOPS: [Loop; 7] = [
    Loop::Same(Kind::Face),
    Loop::Same(Kind::Voice),
    Loop::Same(Kind::Picture),
    Loop::Meaning,
    Loop::Rerank,
    Loop::Speech,
    Loop::Cheap,
];

impl From<Kind> for Loop {
    fn from(k: Kind) -> Loop {
        Loop::Same(k)
    }
}

impl Loop {
    /// Its name in `learn_loops.kind`, `learn_runs.kind` and the routes.
    pub fn name(self) -> &'static str {
        match self {
            Loop::Same(k) => k.name(),
            Loop::Meaning => "meaning",
            Loop::Rerank => "rerank",
            Loop::Speech => "speech",
            Loop::Cheap => "cheap",
            Loop::Ask => "ask",
            Loop::Agent => "agent",
        }
    }

    pub fn parse(s: &str) -> Option<Loop> {
        match s.trim().to_ascii_lowercase().as_str() {
            "meaning" | "embed" | "embedding" | "embeddings" | "similar" | "similarity" => {
                Some(Loop::Meaning)
            }
            "rerank" | "reranking" | "rank" => Some(Loop::Rerank),
            "speech" | "whisper" => Some(Loop::Speech),
            "cheap" | "cheap-model" | "cheap_model" => Some(Loop::Cheap),
            "ask" => teacher::of(Loop::Ask).map(|_| Loop::Ask),
            "agent" => teacher::of(Loop::Agent).map(|_| Loop::Agent),
            other => Kind::parse(other).map(Loop::Same),
        }
    }

    pub fn title(self) -> String {
        match self {
            Loop::Same(k) => format!("{}s", capital(k.name())),
            Loop::Meaning => "Search by meaning".into(),
            Loop::Rerank => "Reranking".into(),
            Loop::Speech => "Speech model".into(),
            Loop::Cheap => "Cheap model".into(),
            Loop::Ask => "Chats".into(),
            Loop::Agent => "Your agent".into(),
        }
    }

    /// The question the owner's corrections answer.
    pub fn question(self) -> &'static str {
        match self {
            Loop::Same(k) => k.question(),
            Loop::Meaning => "Similar?",
            Loop::Rerank => "Which passage answers?",
            Loop::Speech => "What was said?",
            Loop::Cheap => "Better answer?",
            Loop::Ask => "Was that a good answer?",
            Loop::Agent => "What comes next?",
        }
    }

    /// The page where the corrections are made, and its name.
    pub fn correct_at(self) -> (String, &'static str) {
        match self {
            Loop::Same(k) => (format!("/same?kind={}", k.name()), "Same or not?"),
            Loop::Meaning => ("/same?kind=passage".into(), "Same or not? › Passages"),
            Loop::Rerank => ("/rank".into(), "Which passage answers?"),
            Loop::Speech => ("/datasets?tab=finetune".into(), "Datasets › Fine-tune"),
            Loop::Cheap => ("/prefer".into(), "Better answer?"),
            Loop::Ask => ("/chats".into(), "Chats"),
            Loop::Agent => ("/train-agent".into(), "Train your own agent"),
        }
    }

    /// The dataset whose frozen version a turn learns from.
    pub fn dataset(self) -> &'static str {
        match self {
            Loop::Same(k) => k.dataset(),
            Loop::Meaning => "similar-passages",
            Loop::Rerank => "reranking",
            Loop::Speech => "speech",
            Loop::Cheap => crate::prefer::SFT,
            Loop::Ask | Loop::Agent => teacher::of(self).map_or(self.name(), |t| t.dataset()),
        }
    }

    /// What a turn scores on held-out corrections (higher is better for each).
    pub fn metric(self) -> &'static str {
        match self {
            Loop::Same(_) | Loop::Meaning => "pairs AUC",
            Loop::Rerank => "right passage first",
            Loop::Speech => "word accuracy (1 - WER)",
            Loop::Cheap => "answer overlap (F1)",
            Loop::Ask => "requests done right",
            Loop::Agent => "right next steps",
        }
    }

    /// Whether a turn trains away from this process (a VM, a plugin): it starts, and a later look finishes it.
    pub fn trains_away(self) -> bool {
        matches!(self, Loop::Speech | Loop::Cheap)
    }

    /// Whether another part of the app teaches it, on this computer ([`teacher`]).
    pub fn has_teacher(self) -> bool {
        TAUGHT.contains(&self)
    }

    /// Whether a run may stay `training` between two looks (away from here, or a long one carried on here).
    fn carries_on(self) -> bool {
        self.trains_away() || self.has_teacher()
    }
}

/// What a loop's dataset is called.
pub fn dataset_of(lp: impl Into<Loop>) -> &'static str {
    lp.into().dataset()
}

/// Where the owner makes corrections for a loop (the web page).
pub fn correct_at(lp: impl Into<Loop>) -> String {
    lp.into().correct_at().0
}

/// How sure a model must be better (of a thousand draws of the held-out examples) to be used without asking.
pub const SURE: f64 = 0.9;

/// Whether a better adapter is used at once or waits for the owner.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Switch {
    Ask,
    Auto,
}

impl Switch {
    pub fn parse(s: &str) -> Option<Switch> {
        match s.trim().to_ascii_lowercase().as_str() {
            "ask" => Some(Switch::Ask),
            "auto" => Some(Switch::Auto),
            _ => None,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Switch::Ask => "ask",
            Switch::Auto => "auto",
        }
    }
}

/// A loop's settings. Defaults ([`Settings::of`]): on by itself (the cheap model's off: it costs money), 20 new
/// corrections (the speech model 50), or any new ones after 7 days; ask before switching; 0.01 better; 4 trainings a
/// day (the speech model and the cheap model 1); the speech model trains in Fusion's VM, the cheap model on the first
/// fine-tuning plugin.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Settings {
    pub auto: bool,
    pub every: i64,
    pub switch: Switch,
    pub min_gain: f64,
    pub runs_a_day: i64,
    /// With any new corrections, a turn after this many days without training (0: only `every`).
    pub days: i64,
    /// Where the speech model and the cheap model train (`sandbox`, `node:<id>`, `plugin:<id>`; '' the default).
    #[serde(rename = "where")]
    pub place: String,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            auto: true,
            every: 20,
            switch: Switch::Ask,
            min_gain: 0.01,
            runs_a_day: 4,
            days: 7,
            place: String::new(),
        }
    }
}

impl Settings {
    /// A loop's defaults.
    pub fn of(lp: Loop) -> Settings {
        let d = Settings::default();
        match lp {
            Loop::Speech => Settings {
                every: 50,
                runs_a_day: 1,
                ..d
            },
            Loop::Cheap => Settings {
                auto: false,
                every: 50,
                runs_a_day: 1,
                ..d
            },
            Loop::Ask | Loop::Agent => Settings { runs_a_day: 1, ..d },
            _ => d,
        }
    }
}

// ------------------------------------------------------------------------------------------------ rows

fn at<'a>(r: &'a Row, name: &str) -> &'a Py {
    r.names
        .iter()
        .position(|n| n == name)
        .and_then(|i| r.values.get(i))
        .unwrap_or(&Py::None)
}

fn int_of(v: &Py) -> Option<i64> {
    fusion_catalogue::store::as_i64(v)
}

fn float_of(v: &Py) -> Option<f64> {
    match v {
        Py::None => None,
        other => fusion_catalogue::vec::number(other).ok(),
    }
}

fn str_of(v: &Py) -> Option<String> {
    match v {
        Py::None => None,
        Py::Str(s) => Some(s.clone()),
        other => Some(other.to_str()),
    }
}

fn i(v: i64) -> Py {
    Py::Int(v.into())
}

fn t(s: &str) -> Py {
    Py::Str(s.to_string())
}

fn opt_t(s: Option<&str>) -> Py {
    s.map_or(Py::None, t)
}

fn opt_f(v: Option<f64>) -> Py {
    v.map_or(Py::None, Py::Float)
}

/// Whether the loop's tables are there (creates nothing).
fn here(st: &Store) -> Result<bool> {
    Ok(schema::here(st)? && schema::version(st)? >= 5)
}

// ------------------------------------------------------------------------------------------------ settings

/// A loop's settings (its defaults when it has none).
pub fn settings(st: &Store, lp: impl Into<Loop>) -> Result<Settings> {
    let lp = lp.into();
    let d = Settings::of(lp);
    if !here(st)? {
        return Ok(d);
    }
    // `SELECT *`: `options` came with step 7, and a catalogue not written since has none
    let r = st.with(|db| db.first("SELECT * FROM learn_loops WHERE kind = ?", &[t(lp.name())]))?;
    Ok(match r {
        None => d,
        Some(r) => {
            let options: Value = str_of(at(&r, "options"))
                .and_then(|s| serde_json::from_str(&s).ok())
                .unwrap_or(Value::Null);
            Settings {
                auto: int_of(at(&r, "auto")).unwrap_or(0) != 0,
                every: int_of(at(&r, "every")).unwrap_or(d.every),
                switch: str_of(at(&r, "switch"))
                    .and_then(|s| Switch::parse(&s))
                    .unwrap_or(d.switch),
                min_gain: float_of(at(&r, "min_gain")).unwrap_or(d.min_gain),
                runs_a_day: int_of(at(&r, "runs_a_day")).unwrap_or(d.runs_a_day),
                days: options
                    .get("days")
                    .and_then(Value::as_i64)
                    .unwrap_or(d.days),
                place: options
                    .get("where")
                    .and_then(Value::as_str)
                    .map_or(d.place, str::to_string),
            }
        }
    })
}

/// A kind's settings changed by the fields given (the others kept): the settings now.
pub fn set_settings(
    st: &Store,
    lp: impl Into<Loop>,
    changes: &serde_json::Map<String, Value>,
) -> Result<Settings> {
    let lp = lp.into();
    let mut s = settings(st, lp)?;
    for (k, v) in changes {
        match k.as_str() {
            "auto" => {
                s.auto = v
                    .as_bool()
                    .ok_or_else(|| value_error("auto: true or false"))?;
            }
            "every" => {
                let n = v
                    .as_i64()
                    .filter(|n| (1..=100_000).contains(n))
                    .ok_or_else(|| {
                        value_error("every: how many new corrections start a run, 1 or more")
                    })?;
                s.every = n;
            }
            "switch" => {
                s.switch = v.as_str().and_then(Switch::parse).ok_or_else(|| {
                    value_error("switch: ask (wait for you) or auto (use a better one at once)")
                })?;
            }
            "min_gain" => {
                let g = v
                    .as_f64()
                    .filter(|g| (0.0..=1.0).contains(g))
                    .ok_or_else(|| value_error("min_gain: between 0 and 1"))?;
                s.min_gain = g;
            }
            "runs_a_day" => {
                let n = v
                    .as_i64()
                    .filter(|n| (0..=1000).contains(n))
                    .ok_or_else(|| value_error("runs_a_day: 0 or more (0 stops the loop)"))?;
                s.runs_a_day = n;
            }
            "days" => {
                let n = v
                    .as_i64()
                    .filter(|n| (0..=365).contains(n))
                    .ok_or_else(|| {
                        value_error("days: 0 to 365 (0: only when enough new corrections are in)")
                    })?;
                s.days = n;
            }
            "where" => {
                let w = v
                    .as_str()
                    .map(str::trim)
                    .filter(|w| {
                        w.is_empty()
                            || *w == "sandbox"
                            || w.starts_with("node:")
                            || w.starts_with("plugin:")
                    })
                    .ok_or_else(|| {
                        value_error(
                            "where: sandbox (Fusion's VM), node:<id> (a node's VM) or plugin:<id> (a compute or \
                             fine-tuning plugin); '' for the default",
                        )
                    })?;
                s.place = w.to_string();
            }
            other => return Err(value_error(format!("{other}: not a setting of the loop"))),
        }
    }
    schema::ensure(st)?;
    in_txn(st, |db| {
        db.execute(
            "INSERT INTO learn_loops(kind, auto, every, switch, min_gain, runs_a_day, options, updated) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?) ON CONFLICT(kind) DO UPDATE SET auto = excluded.auto, \
             every = excluded.every, switch = excluded.switch, min_gain = excluded.min_gain, \
             runs_a_day = excluded.runs_a_day, options = excluded.options, updated = excluded.updated",
            &[
                t(lp.name()),
                i(i64::from(s.auto)),
                i(s.every),
                t(s.switch.name()),
                Py::Float(s.min_gain),
                i(s.runs_a_day),
                t(&json!({"days": s.days, "where": s.place}).to_string()),
                Py::Float(now()),
            ],
        )?;
        Ok(())
    })?;
    Ok(s)
}

// ------------------------------------------------------------------------------------------------ runs

/// A turn of a loop, as kept.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Run {
    pub id: i64,
    pub kind: String,
    pub why: String,
    pub state: String,
    pub corrections: i64,
    pub new: i64,
    pub dataset: Option<String>,
    pub version: Option<i64>,
    pub candidate: Option<String>,
    pub current: Option<String>,
    pub base_score: Option<f64>,
    pub current_score: Option<f64>,
    pub candidate_score: Option<f64>,
    pub gain: Option<f64>,
    pub report: Value,
    pub note: Option<String>,
    pub decided_by: Option<String>,
    pub started: f64,
    pub ended: Option<f64>,
}

impl Run {
    fn of(r: &Row) -> Run {
        Run {
            id: int_of(at(r, "id")).unwrap_or(0),
            kind: str_of(at(r, "kind")).unwrap_or_default(),
            why: str_of(at(r, "why")).unwrap_or_default(),
            state: str_of(at(r, "state")).unwrap_or_default(),
            corrections: int_of(at(r, "corrections")).unwrap_or(0),
            new: int_of(at(r, "new")).unwrap_or(0),
            dataset: str_of(at(r, "dataset")),
            version: int_of(at(r, "version")),
            candidate: str_of(at(r, "candidate")),
            current: str_of(at(r, "current")),
            base_score: float_of(at(r, "base_score")),
            current_score: float_of(at(r, "current_score")),
            candidate_score: float_of(at(r, "candidate_score")),
            gain: float_of(at(r, "gain")),
            report: str_of(at(r, "report"))
                .and_then(|s| serde_json::from_str(&s).ok())
                .unwrap_or(Value::Null),
            note: str_of(at(r, "note")),
            decided_by: str_of(at(r, "decided_by")),
            started: float_of(at(r, "started")).unwrap_or(0.0),
            ended: float_of(at(r, "ended")),
        }
    }

    /// The run as the API gives it, with what the owner can do now.
    pub fn to_json(&self) -> Value {
        let mut v = json!(self);
        if let Some(o) = v.as_object_mut() {
            let can: Vec<&str> = match self.state.as_str() {
                "waiting" => vec!["switch", "keep"],
                "kept" if self.gain.is_some_and(|g| g > 0.0) => vec!["switch"],
                _ => vec![],
            };
            o.insert("can".into(), json!(can));
        }
        v
    }
}

/// One run.
pub fn run(st: &Store, id: i64) -> Result<Option<Run>> {
    if !here(st)? {
        return Ok(None);
    }
    Ok(st
        .with(|db| db.first("SELECT * FROM learn_runs WHERE id = ?", &[i(id)]))?
        .map(|r| Run::of(&r)))
}

/// A loop's runs, newest first.
pub fn runs(st: &Store, lp: impl Into<Loop>, limit: i64) -> Result<Vec<Run>> {
    let kind = lp.into();
    if !here(st)? {
        return Ok(Vec::new());
    }
    Ok(st
        .with(|db| {
            db.all(
                "SELECT * FROM learn_runs WHERE kind = ? ORDER BY id DESC LIMIT ?",
                &[t(kind.name()), i(limit.clamp(1, 1000))],
            )
        })?
        .iter()
        .map(Run::of)
        .collect())
}

/// What a run is, written: a new row (`id` 0) or the row updated.
fn put(st: &Store, r: &Run) -> Result<i64> {
    schema::ensure(st)?;
    let report = if r.report.is_null() {
        Py::None
    } else {
        t(&r.report.to_string())
    };
    in_txn(st, |db| {
        let args = vec![
            t(&r.kind),
            t(&r.why),
            t(&r.state),
            i(r.corrections),
            i(r.new),
            opt_t(r.dataset.as_deref()),
            r.version.map_or(Py::None, i),
            opt_t(r.candidate.as_deref()),
            opt_t(r.current.as_deref()),
            opt_f(r.base_score),
            opt_f(r.current_score),
            opt_f(r.candidate_score),
            opt_f(r.gain),
            report,
            opt_t(r.note.as_deref()),
            opt_t(r.decided_by.as_deref()),
            Py::Float(r.started),
            opt_f(r.ended),
        ];
        if r.id == 0 {
            db.execute(
                "INSERT INTO learn_runs(kind, why, state, corrections, new, dataset, version, candidate, current, \
                 base_score, current_score, candidate_score, gain, report, note, decided_by, started, ended) \
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                &args,
            )?;
            Ok(db
                .first("SELECT last_insert_rowid() AS id", &[])?
                .and_then(|row| int_of(at(&row, "id")))
                .unwrap_or(0))
        } else {
            let mut args = args;
            args.push(i(r.id));
            db.execute(
                "UPDATE learn_runs SET kind = ?, why = ?, state = ?, corrections = ?, new = ?, dataset = ?, \
                 version = ?, candidate = ?, current = ?, base_score = ?, current_score = ?, candidate_score = ?, \
                 gain = ?, report = ?, note = ?, decided_by = ?, started = ?, ended = ? WHERE id = ?",
                &args,
            )?;
            Ok(r.id)
        }
    })
}

// ------------------------------------------------------------------------------------------------ corrections

/// The owner's answers for a kind (skips left out) and, of them, those given after `since` (a time).
pub fn corrections(st: &Store, kind: Kind, since: Option<f64>) -> Result<(i64, i64)> {
    same::take_in(st, kind)?;
    if !schema::here(st)? || !same::has_table(st, "same_labels")? {
        return Ok((0, 0));
    }
    let r = st.with(|db| {
        db.first(
            "SELECT COUNT(*) AS n, SUM(l.at > ?) AS fresh FROM same_labels l JOIN same_pairs p ON p.id = l.pair_id \
             WHERE p.kind = ? AND l.label IN (0, 1)",
            &[Py::Float(since.unwrap_or(f64::MIN)), t(kind.name())],
        )
    })?;
    let n = r.as_ref().and_then(|r| int_of(at(r, "n"))).unwrap_or(0);
    let fresh = r.as_ref().and_then(|r| int_of(at(r, "fresh"))).unwrap_or(0);
    Ok((n, fresh))
}

/// The corrections a loop has, and how many are new since `last` (the newest run that trained): the Same or not?
/// loops count answers given after it started, the others count up from the corrections it was given.
pub fn counts(st: &Store, home: &Path, lp: Loop, last: Option<&Run>) -> Result<(i64, i64)> {
    match lp {
        Loop::Same(k) => corrections(st, k, last.map(|r| r.started)),
        other => {
            let total = more::corrections(st, home, other)?;
            Ok((total, (total - last.map_or(0, |r| r.corrections)).max(0)))
        }
    }
}

/// The newest run of a loop that trained (or started training) something: its start is where "new" corrections
/// count from.
pub fn last_trained(st: &Store, lp: impl Into<Loop>) -> Result<Option<Run>> {
    let kind = lp.into();
    if !here(st)? {
        return Ok(None);
    }
    Ok(st
        .with(|db| {
            db.first(
                "SELECT * FROM learn_runs WHERE kind = ? AND candidate IS NOT NULL ORDER BY id DESC LIMIT 1",
                &[t(kind.name())],
            )
        })?
        .map(|r| Run::of(&r)))
}

/// Trainings of a loop in the last 24 hours.
fn trained_today(st: &Store, kind: Loop) -> Result<i64> {
    if !here(st)? {
        return Ok(0);
    }
    Ok(st
        .with(|db| {
            db.first(
                "SELECT COUNT(*) AS n FROM learn_runs WHERE kind = ? AND candidate IS NOT NULL AND started > ?",
                &[t(kind.name()), Py::Float(now() - 86_400.0)],
            )
        })?
        .and_then(|r| int_of(at(&r, "n")))
        .unwrap_or(0))
}

// ------------------------------------------------------------------------------------------------ a turn

/// One loop's turn at a time (two at once would freeze and train over each other).
fn turn_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

/// Why a turn was started.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// The owner (the Learning page, the API, an agent).
    Manual,
    /// The loop by itself ([`tick`]).
    Auto,
    /// A workflow's node.
    Flow,
    /// The night's learning ([`night`]).
    Night,
}

impl Why {
    pub fn name(self) -> &'static str {
        match self {
            Why::Manual => "manual",
            Why::Auto => "auto",
            Why::Flow => "flow",
            Why::Night => "night",
        }
    }
}

/// The answers put in the kind's dataset and its draft frozen: (dataset, the frozen version's number). The newest
/// frozen version when nothing changed since.
fn curate(st: &Store, kind: Kind) -> Result<(String, Option<i64>)> {
    same::to_dataset(st, kind)?;
    let slug = dataset_of(kind).to_string();
    let v = freeze(st, &slug)?;
    Ok((slug, v))
}

/// A dataset's draft frozen: the frozen version's number (the newest frozen one when nothing changed since; None
/// when there's no such dataset or no version yet).
pub(crate) fn freeze(st: &Store, slug: &str) -> Result<Option<i64>> {
    use fusion_datasets::store as ds;
    let Some(d) = ds::find(st, slug)? else {
        return Ok(None);
    };
    let versions = ds::versions(st, d.id)?;
    if let Some(v) = versions.iter().find(|v| !v.frozen()) {
        match ds::freeze(st, v, true)? {
            ds::Freeze::Frozen { .. } => return Ok(Some(v.version)),
            ds::Freeze::Waiting(n) => {
                return Err(value_error(format!(
                    "{n} rows of {slug} wait for a decision; the version couldn't be frozen"
                )));
            }
        }
    }
    Ok(versions.iter().find(|v| v.frozen()).map(|v| v.version))
}

/// The pairs' area under the ROC curve on a report's side.
fn auc(side: &Value) -> Option<f64> {
    side.get("pairs")
        .and_then(|p| p.get("auc"))
        .and_then(Value::as_f64)
}

/// Options for a turn: training steps, for tests and the API (`None`: the trainer's defaults).
#[derive(Debug, Clone, Default)]
pub struct TurnOptions {
    pub train: Options,
    /// Train even with no new corrections (the owner asked for it again).
    pub again: bool,
    /// Part of the night's learning: it stops when the night does.
    pub by_night: bool,
}

/// Whether a long training must put its work away now: Fusion is paused, or the night it's part of is over.
fn stopping(by_night: bool) -> bool {
    if by_night {
        return night::over();
    }
    fusion_reads::rest::state().is_some()
}

/// One turn of a loop (see the module's doc): the run as it ended (or, for a loop that trains away, as it started).
/// `api` reaches what the app holds: the embedding model, the speech model's settings, and faces grouped again after
/// a switch.
pub fn turn(
    st: &Store,
    home: &Path,
    lp: impl Into<Loop>,
    why: Why,
    opts: &TurnOptions,
    api: Option<&std::sync::Arc<fusion_reads::api::Api>>,
) -> Result<Run> {
    let lp = lp.into();
    let one = turn_lock().lock().unwrap_or_else(|e| e.into_inner());
    schema::ensure(st)?;
    // a person's press doesn't wait for a long training; the night and a workflow do
    let apart = !opts.by_night && matches!(why, Why::Manual | Why::Auto);
    // a training still going on: looked at (or carried on), never a second one beside it
    if let Some(r) = training(st, lp)? {
        if lp.has_teacher() {
            drop(one);
            return teacher::go(st, home, lp, r, opts.by_night, apart, api);
        }
        return look(st, home, lp, r, opts.by_night, api);
    }
    let s = settings(st, lp)?;
    let last = last_trained(st, lp)?;
    let (total, fresh) = counts(st, home, lp, last.as_ref())?;
    let current = in_use(home, lp);
    let (at_url, at_name) = lp.correct_at();
    let mut r = Run {
        id: 0,
        kind: lp.name().into(),
        why: why.name().into(),
        state: "running".into(),
        corrections: total,
        new: fresh,
        dataset: None,
        version: None,
        candidate: None,
        current: Some(current.clone().unwrap_or_default()),
        base_score: None,
        current_score: None,
        candidate_score: None,
        gain: None,
        report: Value::Null,
        note: None,
        decided_by: None,
        started: now(),
        ended: None,
    };
    // the budget
    let today = trained_today(st, lp)?;
    if today >= s.runs_a_day {
        return end(
            st,
            r,
            "stopped",
            format!(
                "the loop's budget is used up: {today} of {} trainings a day; it goes on tomorrow, or raise the \
                 limit",
                s.runs_a_day
            ),
        );
    }
    // enough new corrections (a turn by itself was already counted by `tick`: `every` new, or any after `days`)
    // examples Fusion made itself ([`made`]) stand for corrections at night
    let own = made::count(st, lp)?;
    r.report = json!({"made": own});
    let by_itself = opts.by_night && own > 0;
    let need = match why {
        _ if by_itself => 0,
        Why::Auto => 1,
        _ if opts.again || last.is_none() => 0,
        _ => 1,
    };
    let practises = matches!(why, Why::Manual) && teacher::of(lp).is_some_and(|t| t.practises());
    if total == 0 && !by_itself && !practises {
        return end(
            st,
            r,
            "needs_corrections",
            format!("no corrections yet: make some on {at_name} ({at_url})"),
        );
    }
    if fresh < need {
        return end(
            st,
            r,
            "no_new",
            format!(
                "{fresh} new corrections since the last run (it waits for {need}); make more on {at_name} ({at_url})"
            ),
        );
    }
    if lp.has_teacher() {
        let t = teacher::needed(lp)?;
        if let Some(why_not) = t.ready(st, home) {
            return end(st, r, "needs_setup", why_not);
        }
        r.version = match freeze(st, t.dataset()) {
            Ok(v) => v,
            Err(_) if total == 0 && practises => None,
            Err(e) => return end(st, r, "failed", format!("the dataset: {}", e.message)),
        };
        r.dataset = Some(t.dataset().to_string());
        r.state = "training".into();
        r.note = Some("training here".into());
        r.id = put(st, &r)?;
        drop(one);
        return teacher::go(st, home, lp, r, opts.by_night, apart, api);
    }
    r.id = put(st, &r)?;
    let kind = match lp {
        Loop::Same(k) => k,
        other => {
            return match more::train(st, home, other, &s, opts, current.as_deref(), api) {
                Ok(more::Outcome::Judged(j)) => {
                    let r = with_made(j.into_run(r), own);
                    decide_on(st, home, lp, &s, r, opts.by_night, api)
                }
                Ok(more::Outcome::Started(j)) => {
                    let mut r = with_made(j.into_run(r), own);
                    r.state = "training".into();
                    r.id = put(st, &r)?;
                    Ok(r)
                }
                Ok(more::Outcome::Needs(state, note)) => end(st, r, state, note),
                Err(e) => end(st, r, "failed", e.message),
            };
        }
    };
    // curate
    let (dataset, version) = match curate(st, kind) {
        Ok(x) => x,
        Err(e) => return end(st, r, "failed", format!("the dataset: {}", e.message)),
    };
    r.dataset = Some(dataset);
    r.version = version;
    // train, and judge with what is in use
    let loaded = match &current {
        Some(name) => crate::adapter::load(home, name)
            .ok()
            .map(|a| (name.clone(), a)),
        None => None,
    };
    let fitted = same::fit_against(
        st,
        home,
        kind,
        None,
        &opts.train,
        opts.by_night,
        loaded.as_ref().map(|(n, a)| (n.as_str(), a)),
    );
    let fitted = match fitted {
        Ok(v) => v,
        Err(e) if e.message.starts_with("not enough answers") => {
            return end(st, r, "needs_corrections", e.message);
        }
        Err(e) => return end(st, r, "failed", format!("training: {}", e.message)),
    };
    let report = fitted.get("report").cloned().unwrap_or(Value::Null);
    let base = report.get("before").and_then(auc);
    let cand = report.get("after").and_then(auc);
    let cur = match (&current, fitted.get("current").filter(|c| !c.is_null())) {
        (None, _) => base,
        (Some(_), Some(c)) => c.get("side").and_then(auc),
        // an adapter in use that can't be judged (another model's, unreadable): the model as it is stands for it
        (Some(_), None) => base,
    };
    r.candidate = fitted
        .get("name")
        .and_then(Value::as_str)
        .map(str::to_string);
    r.base_score = base;
    r.current_score = cur;
    r.candidate_score = cand;
    r.report = json!({
        "report": report, "current": fitted.get("current"), "answers": fitted.get("answers"),
        "sure": fitted.get("sure"), "dataset": fitted.get("dataset"), "steps": fitted.get("steps"), "best_step": fitted.get("best_step"),
        "made": own,
    });
    decide_on(st, home, lp, &s, r, opts.by_night, api)
}

/// A run with how many examples of Fusion's own there were when it learned: new ones are counted from there.
fn with_made(mut r: Run, own: i64) -> Run {
    if r.report.is_null() {
        r.report = json!({});
    }
    if let Some(o) = r.report.as_object_mut() {
        o.insert("made".into(), json!(own));
    }
    r
}

/// A run's end written: its state and why.
fn end(st: &Store, mut r: Run, state: &str, note: String) -> Result<Run> {
    r.state = state.into();
    r.note = Some(note);
    r.ended = Some(now());
    r.id = put(st, &r)?;
    Ok(r)
}

/// A judged run decided: kept out when it isn't better than what is in use by `min_gain`, used at once with `switch:
/// auto`, else waiting for the owner.
fn decide_on(
    st: &Store,
    home: &Path,
    lp: Loop,
    s: &Settings,
    mut r: Run,
    by_night: bool,
    api: Option<&std::sync::Arc<fusion_reads::api::Api>>,
) -> Result<Run> {
    // the night has its own word on using a better one at once
    let switch = if by_night {
        night::load(home).switch
    } else {
        s.switch
    };
    let (cand, cur) = (r.candidate_score, r.current_score);
    r.gain = cand.zip(cur).map(|(c, u)| c - u);
    let gain = r.gain.unwrap_or(f64::NEG_INFINITY);
    let fmt = |x: Option<f64>| x.map_or("?".to_string(), |x| format!("{x:.3}"));
    if gain < s.min_gain {
        r.decided_by = Some("loop".into());
        let note = format!(
            "not better than what is in use ({} against {}; it needs {:+.3}): kept out",
            fmt(cand),
            fmt(cur),
            s.min_gain
        );
        return end(st, r, "kept", note);
    }
    let note = format!(
        "better than what is in use: {} against {} ({:+.3})",
        fmt(cand),
        fmt(cur),
        gain
    );
    // a gain that chance could give isn't used by itself: the person decides
    let sure = r.report.get("sure").and_then(Value::as_f64);
    if switch == Switch::Auto && sure.is_some_and(|p| p < SURE) {
        r.decided_by = Some("loop".into());
        return end(
            st,
            r,
            "waiting",
            format!(
                "{note}; that could be luck with so few held-out examples, so it waits for your OK"
            ),
        );
    }
    if switch == Switch::Auto
        && let Some(harm) = r.report.get("harms").and_then(Value::as_str)
    {
        let note = format!("{note}; but {harm}, so it waits for your OK");
        r.decided_by = Some("loop".into());
        return end(st, r, "waiting", note);
    }
    if switch == Switch::Auto {
        let name = r.candidate.clone().unwrap_or_default();
        if let Err(e) = use_model(st, home, lp, Some(&name), api) {
            r.decided_by = Some("loop".into());
            return end(
                st,
                r,
                "waiting",
                format!(
                    "{note}; it couldn't be switched to by itself ({}): use it from the Learning page",
                    e.message
                ),
            );
        }
        r.decided_by = Some("auto".into());
        return end(
            st,
            r,
            "switched",
            format!("{note}; switched to it by itself"),
        );
    }
    end(
        st,
        r,
        "waiting",
        format!("{note}; waiting for your OK to use it"),
    )
}

/// A loop's training still going on away from here (`training`), if any.
fn training(st: &Store, lp: Loop) -> Result<Option<Run>> {
    if !lp.carries_on() || !here(st)? {
        return Ok(None);
    }
    Ok(st
        .with(|db| {
            db.first(
                "SELECT * FROM learn_runs WHERE kind = ? AND state = 'training' ORDER BY id DESC LIMIT 1",
                &[t(lp.name())],
            )
        })?
        .map(|r| Run::of(&r)))
}

/// A training away from here looked at: still going (the run as it is, its note brought up to date), finished and
/// judged, or failed.
fn look(
    st: &Store,
    home: &Path,
    lp: Loop,
    mut r: Run,
    by_night: bool,
    api: Option<&std::sync::Arc<fusion_reads::api::Api>>,
) -> Result<Run> {
    match more::look(st, home, lp, &r, api) {
        Ok(more::Look::Going(note)) => {
            if r.note.as_deref() != Some(note.as_str()) {
                r.note = Some(note);
                put(st, &r)?;
            }
            Ok(r)
        }
        Ok(more::Look::Judged(j)) => {
            let s = settings(st, lp)?;
            decide_on(st, home, lp, &s, j.into_run(r), by_night, api)
        }
        Ok(more::Look::Failed(note)) => end(st, r, "failed", note),
        Err(e) => end(st, r, "failed", e.message),
    }
}

/// A training looked at once more, now.
fn look_now(
    st: &Store,
    home: &Path,
    lp: Loop,
    r: Run,
    api: Option<&std::sync::Arc<fusion_reads::api::Api>>,
) -> Result<Run> {
    let _one = turn_lock().lock().unwrap_or_else(|e| e.into_inner());
    look(st, home, lp, r, true, api)
}

/// The trainings going on away from here looked at ([`tick`] does this every look): the runs that ended.
pub fn look_all(
    st: &Store,
    home: &Path,
    api: Option<&std::sync::Arc<fusion_reads::api::Api>>,
) -> Result<Vec<Run>> {
    let mut out = Vec::new();
    for lp in loops() {
        let one = turn_lock().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(r) = training(st, lp)? {
            // the night's own long training carries on at night
            if lp.has_teacher() && r.why == Why::Night.name() {
                continue;
            }
            let after = if lp.has_teacher() {
                drop(one);
                teacher::go(st, home, lp, r, false, true, api)?
            } else {
                let by_night = r.why == Why::Night.name();
                look(st, home, lp, r, by_night, api)?
            };
            if after.state != "training" {
                out.push(after);
            }
        }
    }
    Ok(out)
}

/// What a loop uses now (its name; None: the model as it is).
pub fn in_use(home: &Path, lp: impl Into<Loop>) -> Option<String> {
    match lp.into() {
        Loop::Same(k) => view::active(home, k).map(|(_, name)| name),
        other => more::in_use(home, other),
    }
}

/// A loop switched to `name` (None: the model as it is).
fn use_model(
    st: &Store,
    home: &Path,
    lp: Loop,
    name: Option<&str>,
    api: Option<&std::sync::Arc<fusion_reads::api::Api>>,
) -> Result<()> {
    match lp {
        Loop::Same(k) => {
            view::switch(st, home, k, name)?;
            after_switch(api, k);
            Ok(())
        }
        other => more::switch(st, home, other, name, api),
    }
}

/// Faces grouped again after their adapter changed (the reads' own route); nothing for the other kinds.
fn after_switch(api: Option<&std::sync::Arc<fusion_reads::api::Api>>, kind: Kind) {
    if kind != Kind::Face {
        return;
    }
    let Some(api) = api else { return };
    let req = fusion_reads::api::Request {
        method: "POST".into(),
        ..fusion_reads::api::Request::default()
    };
    if let Err(e) = fusion_reads::api::handle(api, "POST /api/faces/regroup", &req) {
        log::info!(
            "learning: faces not grouped again after the switch: {}",
            e.message
        );
    }
}

/// The owner's answer to a run: `true` uses its adapter, `false` keeps what is in use. The run as it is now.
pub fn decide(
    st: &Store,
    home: &Path,
    id: i64,
    use_it: bool,
    api: Option<&std::sync::Arc<fusion_reads::api::Api>>,
) -> Result<Run> {
    let _one = turn_lock().lock().unwrap_or_else(|e| e.into_inner());
    let mut r =
        run(st, id)?.ok_or_else(|| lookup_error(format!("there's no learning run {id}")))?;
    let kind = Loop::parse(&r.kind).ok_or_else(|| value_error("the run's kind isn't known"))?;
    let Some(name) = r.candidate.clone() else {
        return Err(value_error(format!("run {id} trained nothing to use")));
    };
    if !use_it {
        if r.state != "waiting" {
            return Err(value_error(format!(
                "run {id} is {}, not waiting for you",
                r.state
            )));
        }
        r.state = "kept".into();
        r.decided_by = Some("owner".into());
        r.note = Some(format!(
            "{}; you kept what is in use",
            r.note.unwrap_or_default()
        ));
        put(st, &r)?;
        return Ok(r);
    }
    if !(r.state == "waiting" || r.state == "kept") {
        return Err(value_error(format!(
            "run {id} is {}: nothing to switch",
            r.state
        )));
    }
    // what is in use now (it may have changed since the run) is what a roll back goes back to
    r.current = Some(in_use(home, kind).unwrap_or_default());
    use_model(st, home, kind, Some(&name), api)?;
    r.state = "switched".into();
    r.decided_by = Some("owner".into());
    r.note = Some(format!(
        "{}; you switched to it",
        r.note.unwrap_or_default()
    ));
    put(st, &r)?;
    Ok(r)
}

/// What was in use before the newest switch of a loop put back: the run switched from, now `rolled_back`.
pub fn rollback(
    st: &Store,
    home: &Path,
    lp: impl Into<Loop>,
    api: Option<&std::sync::Arc<fusion_reads::api::Api>>,
) -> Result<Run> {
    let kind = lp.into();
    let _one = turn_lock().lock().unwrap_or_else(|e| e.into_inner());
    let now_using = in_use(home, kind);
    let found = if here(st)? {
        st.with(|db| {
            db.first(
                "SELECT * FROM learn_runs WHERE kind = ? AND state = 'switched' ORDER BY id DESC LIMIT 1",
                &[t(kind.name())],
            )
        })?
        .map(|r| Run::of(&r))
    } else {
        None
    };
    let mut r = found.ok_or_else(|| {
        value_error(format!(
            "nothing to roll back: the {} loop never switched",
            kind.name()
        ))
    })?;
    if r.candidate != now_using {
        return Err(value_error(format!(
            "what is in use ({}) isn't what run {} switched to ({}): switch on {} instead",
            now_using.as_deref().unwrap_or("the model as it is"),
            r.id,
            r.candidate.as_deref().unwrap_or("?"),
            kind.correct_at().1
        )));
    }
    let back = r.current.clone().filter(|c| !c.is_empty());
    use_model(st, home, kind, back.as_deref(), api)?;
    r.state = "rolled_back".into();
    r.decided_by = Some("owner".into());
    r.note = Some(format!(
        "{}; rolled back to {}",
        r.note.unwrap_or_default(),
        back.as_deref().unwrap_or("the model as it is")
    ));
    put(st, &r)?;
    Ok(r)
}

// ------------------------------------------------------------------------------------------------ status

/// A loop now: settings, the model in use, corrections, the last run and what comes next.
pub fn status(st: &Store, home: &Path, lp: impl Into<Loop>) -> Result<Value> {
    let kind = lp.into();
    let s = settings(st, kind)?;
    let last_trained = last_trained(st, kind)?;
    let (total, fresh) = counts(st, home, kind, last_trained.as_ref())?;
    let recent = runs(st, kind, 1)?;
    let waiting = if here(st)? {
        st.with(|db| {
            db.first(
                "SELECT id FROM learn_runs WHERE kind = ? AND state = 'waiting' ORDER BY id DESC LIMIT 1",
                &[t(kind.name())],
            )
        })?
        .and_then(|r| int_of(at(&r, "id")))
    } else {
        None
    };
    let can_roll_back = if here(st)? {
        st.with(|db| {
            db.first(
                "SELECT candidate FROM learn_runs WHERE kind = ? AND state = 'switched' ORDER BY id DESC LIMIT 1",
                &[t(kind.name())],
            )
        })?
        .and_then(|r| str_of(at(&r, "candidate")))
        .is_some_and(|c| Some(c) == in_use(home, kind))
    } else {
        false
    };
    let in_use_score = last_in_use_score(st, home, kind)?;
    let training = training(st, kind)?;
    let next = if let Some(t) = &training {
        format!(
            "training now ({}): {}",
            t.candidate.as_deref().unwrap_or("?"),
            t.note.as_deref().unwrap_or("")
        )
    } else if s.runs_a_day == 0 {
        "stopped: its budget is 0 trainings a day".to_string()
    } else if !s.auto {
        "by hand: press Run now (or turn on Run by itself)".to_string()
    } else if fresh >= s.every {
        "soon: enough new corrections are in".to_string()
    } else if s.days > 0 && fresh > 0 {
        format!(
            "after {} more corrections, or within {} days of the last training",
            s.every - fresh,
            s.days
        )
    } else {
        format!("after {} more corrections", s.every - fresh)
    };
    let (at_url, at_name) = kind.correct_at();
    Ok(json!({
        "kind": kind.name(),
        "title": kind.title(),
        "question": kind.question(),
        "metric": kind.metric(),
        "correct_where": at_name,
        "training": training.map(|t| t.id),
        "made": made::count(st, kind)?,
        "settings": s,
        "in_use": in_use(home, kind),
        "in_use_score": in_use_score,
        "corrections": total,
        "new": fresh,
        "dataset": dataset_of(kind),
        "correct_at": at_url,
        "last": recent.first().map(Run::to_json),
        "waiting": waiting,
        "can_roll_back": can_roll_back,
        "next": next,
    }))
}

/// The held-out score of what is in use, as the newest run that judged it found.
fn last_in_use_score(st: &Store, home: &Path, kind: Loop) -> Result<Option<f64>> {
    let using = in_use(home, kind);
    for r in runs(st, kind, 50)? {
        if r.candidate.is_none() {
            continue;
        }
        if r.state == "switched" && r.candidate == using {
            return Ok(r.candidate_score);
        }
        if r.current.clone().filter(|c| !c.is_empty()) == using {
            return Ok(r.current_score);
        }
    }
    Ok(None)
}

fn capital(s: &str) -> String {
    let mut c = s.chars();
    c.next()
        .map(|f| f.to_uppercase().collect::<String>() + c.as_str())
        .unwrap_or_default()
}

/// Every loop now.
pub fn overview(st: &Store, home: &Path) -> Result<Value> {
    let mut out = Vec::new();
    for lp in loops() {
        out.push(status(st, home, lp)?);
    }
    Ok(json!({"loops": out, "elsewhere": [], "night": night::view(st, home)?}))
}

/// Whether a loop that is on is due a turn by itself: `every` new corrections, or (once it has trained) any new one
/// `days` after its last training. A loop whose newest turn found nothing to do with these same corrections
/// (failed, needed more or a setup, stopped by its budget) waits a day before trying again.
fn due(st: &Store, home: &Path, lp: Loop, s: &Settings) -> Result<bool> {
    if !s.auto || s.runs_a_day == 0 || training(st, lp)?.is_some() {
        return Ok(false);
    }
    let last = last_trained(st, lp)?;
    let (total, fresh) = counts(st, home, lp, last.as_ref())?;
    let stale = |r: &Run| s.days > 0 && now() - r.started >= s.days as f64 * 86_400.0;
    if !(fresh >= s.every || (fresh > 0 && last.as_ref().is_some_and(stale))) {
        return Ok(false);
    }
    let newest = runs(st, lp, 1)?;
    let resting = newest.first().is_some_and(|r| {
        matches!(
            r.state.as_str(),
            "failed" | "needs_corrections" | "needs_setup" | "stopped"
        ) && r.corrections == total
            && now() - r.started < 86_400.0
    });
    Ok(!resting)
}

/// One look of the loops that are on (the app calls this every [`LOOK_EVERY`]): trainings away from here finished
/// and judged, then each loop that is due given a turn. The runs that ended or started; a loop that can't run is
/// logged and the others go on.
pub fn tick(
    st: &Store,
    home: &Path,
    api: Option<&std::sync::Arc<fusion_reads::api::Api>>,
) -> Result<Vec<Run>> {
    if !here(st)? {
        return Ok(Vec::new());
    }
    let mut out = look_all(st, home, api)?;
    // with nights on, nothing starts by day
    if night::load(home).on {
        return Ok(out);
    }
    for lp in loops() {
        let s = settings(st, lp)?;
        if !due(st, home, lp, &s)? {
            continue;
        }
        match turn(st, home, lp, Why::Auto, &TurnOptions::default(), api) {
            Ok(r) => out.push(r),
            Err(e) => log::warn!(
                "learning: the {} loop couldn't run: {}",
                lp.name(),
                e.message
            ),
        }
    }
    Ok(out)
}

/// A loop by its name, or why not.
pub fn kind_of(s: Option<&str>) -> Result<Loop> {
    s.and_then(Loop::parse).ok_or_else(|| {
        PyError::new(
            "ValueError",
            "kind: face, voice, picture, meaning, rerank, speech, cheap or ask (where Ask's model can be taught)",
        )
    })
}

/// How often the loops look for new corrections and at trainings going on away from here.
pub const LOOK_EVERY: std::time::Duration = std::time::Duration::from_secs(10 * 60);

/// The loops that are on, given a turn now and then for as long as Fusion runs ([`tick`] every [`LOOK_EVERY`]); a
/// loop turned off is never run by itself.
pub fn keep_learning(api: std::sync::Arc<fusion_reads::api::Api>) {
    let spawned = std::thread::Builder::new()
        .name("learning".into())
        .spawn(move || {
            loop {
                std::thread::sleep(LOOK_EVERY);
                let home = fusion_reads::api::home(&api);
                let work = fusion_reads::rest::begin("learning from your corrections");
                let ran = api.store().and_then(|st| {
                    let runs = tick(&st, &home, Some(&api))?;
                    if let Some(k) = night::tick(&st, &home, Some(&api))? {
                        log::info!("learning: the night: {}", k.headline());
                    }
                    Ok(runs)
                });
                drop(work);
                match ran {
                    Ok(runs) => {
                        for r in runs {
                            log::info!(
                                "learning: the {} loop ran by itself: {}",
                                r.kind,
                                r.note.unwrap_or_default()
                            );
                        }
                    }
                    Err(e) => log::warn!(
                        "learning: the loops couldn't look for new corrections: {}",
                        e.message
                    ),
                }
            }
        });
    if let Err(e) = spawned {
        log::warn!("learning: can't start the loops: {e}");
    }
}
