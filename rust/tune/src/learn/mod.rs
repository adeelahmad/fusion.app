//! The learning loop (ADR-103, plan unit LL): the owner's corrections teach Fusion, one turn at a time, and Fusion
//! only uses what it learnt when it is better than what it uses now.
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
//! `learn_runs` with its numbers. Nothing here starts by itself: [`tick`] runs the loops the owner turned on, and the
//! app calls it now and then.

pub mod api;
pub mod demo;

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

/// The kinds with a loop now. The speech model and search by meaning learn on their own pages for now (ADR-103).
pub const KINDS: [Kind; 3] = [Kind::Face, Kind::Voice, Kind::Picture];

/// What a kind's dataset is called (the Same or not? one).
pub fn dataset_of(kind: Kind) -> &'static str {
    kind.dataset()
}

/// Where the owner makes corrections for a kind (the web page).
pub fn correct_at(kind: Kind) -> String {
    format!("/same?kind={}", kind.name())
}

/// Whether a better adapter is used at once or waits for the owner.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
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

/// A loop's settings (defaults: off by itself, 20 new corrections, ask before switching, 0.01 better, 4 a day).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Settings {
    pub auto: bool,
    pub every: i64,
    pub switch: Switch,
    pub min_gain: f64,
    pub runs_a_day: i64,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            auto: false,
            every: 20,
            switch: Switch::Ask,
            min_gain: 0.01,
            runs_a_day: 4,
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

/// A kind's settings (the defaults when it has none).
pub fn settings(st: &Store, kind: Kind) -> Result<Settings> {
    if !here(st)? {
        return Ok(Settings::default());
    }
    let r = st.with(|db| {
        db.first(
            "SELECT auto, every, switch, min_gain, runs_a_day FROM learn_loops WHERE kind = ?",
            &[t(kind.name())],
        )
    })?;
    let d = Settings::default();
    Ok(match r {
        None => d,
        Some(r) => Settings {
            auto: int_of(at(&r, "auto")).unwrap_or(0) != 0,
            every: int_of(at(&r, "every")).unwrap_or(d.every),
            switch: str_of(at(&r, "switch"))
                .and_then(|s| Switch::parse(&s))
                .unwrap_or(d.switch),
            min_gain: float_of(at(&r, "min_gain")).unwrap_or(d.min_gain),
            runs_a_day: int_of(at(&r, "runs_a_day")).unwrap_or(d.runs_a_day),
        },
    })
}

/// A kind's settings changed by the fields given (the others kept): the settings now.
pub fn set_settings(
    st: &Store,
    kind: Kind,
    changes: &serde_json::Map<String, Value>,
) -> Result<Settings> {
    let mut s = settings(st, kind)?;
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
            other => return Err(value_error(format!("{other}: not a setting of the loop"))),
        }
    }
    schema::ensure(st)?;
    in_txn(st, |db| {
        db.execute(
            "INSERT INTO learn_loops(kind, auto, every, switch, min_gain, runs_a_day, updated) \
             VALUES (?, ?, ?, ?, ?, ?, ?) ON CONFLICT(kind) DO UPDATE SET auto = excluded.auto, \
             every = excluded.every, switch = excluded.switch, min_gain = excluded.min_gain, \
             runs_a_day = excluded.runs_a_day, updated = excluded.updated",
            &[
                t(kind.name()),
                i(i64::from(s.auto)),
                i(s.every),
                t(s.switch.name()),
                Py::Float(s.min_gain),
                i(s.runs_a_day),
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

/// A kind's runs, newest first.
pub fn runs(st: &Store, kind: Kind, limit: i64) -> Result<Vec<Run>> {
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

/// The newest run of a kind that trained an adapter (its start is where "new" corrections count from).
pub fn last_trained(st: &Store, kind: Kind) -> Result<Option<Run>> {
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

/// Trainings of a kind in the last 24 hours.
fn trained_today(st: &Store, kind: Kind) -> Result<i64> {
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
}

impl Why {
    pub fn name(self) -> &'static str {
        match self {
            Why::Manual => "manual",
            Why::Auto => "auto",
            Why::Flow => "flow",
        }
    }
}

/// The adapter in use for a kind (None: the model as it is).
pub fn in_use(home: &Path, kind: Kind) -> Option<String> {
    view::active(home, kind).map(|(_, name)| name)
}

/// The answers put in the kind's dataset and its draft frozen: (dataset, the frozen version's number). The newest
/// frozen version when nothing changed since.
fn curate(st: &Store, kind: Kind) -> Result<(String, Option<i64>)> {
    use fusion_datasets::store as ds;
    same::to_dataset(st, kind)?;
    let slug = dataset_of(kind).to_string();
    let Some(d) = ds::find(st, &slug)? else {
        return Ok((slug, None));
    };
    let versions = ds::versions(st, d.id)?;
    if let Some(v) = versions.iter().find(|v| !v.frozen()) {
        match ds::freeze(st, v, true)? {
            ds::Freeze::Frozen { .. } => return Ok((slug, Some(v.version))),
            ds::Freeze::Waiting(n) => {
                return Err(value_error(format!(
                    "{n} rows of {slug} wait for a decision; the version couldn't be frozen"
                )));
            }
        }
    }
    Ok((
        slug,
        versions.iter().find(|v| v.frozen()).map(|v| v.version),
    ))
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
}

/// One turn of a kind's loop (see the module's doc): the run as it ended. `api` groups faces again after a switch.
pub fn turn(
    st: &Store,
    home: &Path,
    kind: Kind,
    why: Why,
    opts: &TurnOptions,
    api: Option<&std::sync::Arc<fusion_reads::api::Api>>,
) -> Result<Run> {
    let _one = turn_lock().lock().unwrap_or_else(|e| e.into_inner());
    schema::ensure(st)?;
    let s = settings(st, kind)?;
    let last = last_trained(st, kind)?;
    let (total, fresh) = corrections(st, kind, last.as_ref().map(|r| r.started))?;
    let current = in_use(home, kind);
    let mut r = Run {
        id: 0,
        kind: kind.name().into(),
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
    let end = |mut r: Run, state: &str, note: String| -> Result<Run> {
        r.state = state.into();
        r.note = Some(note);
        r.ended = Some(now());
        r.id = put(st, &r)?;
        Ok(r)
    };
    // the budget
    let today = trained_today(st, kind)?;
    if today >= s.runs_a_day {
        return end(
            r,
            "stopped",
            format!(
                "the loop's budget is used up: {today} of {} trainings a day; it goes on tomorrow, or raise the \
                 limit",
                s.runs_a_day
            ),
        );
    }
    // enough new corrections
    let need = match why {
        Why::Auto => s.every,
        _ if opts.again || last.is_none() => 0,
        _ => 1,
    };
    if total == 0 {
        return end(
            r,
            "needs_corrections",
            format!(
                "no corrections yet: answer some pairs on Same or not? ({})",
                correct_at(kind)
            ),
        );
    }
    if fresh < need {
        return end(
            r,
            "no_new",
            format!(
                "{fresh} new corrections since the last run (it waits for {need}); answer more on Same or not? ({})",
                correct_at(kind)
            ),
        );
    }
    r.id = put(st, &r)?;
    // curate
    let (dataset, version) = match curate(st, kind) {
        Ok(x) => x,
        Err(e) => return end(r, "failed", format!("the dataset: {}", e.message)),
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
        loaded.as_ref().map(|(n, a)| (n.as_str(), a)),
    );
    let fitted = match fitted {
        Ok(v) => v,
        Err(e) if e.message.starts_with("not enough answers") => {
            return end(r, "needs_corrections", e.message);
        }
        Err(e) => return end(r, "failed", format!("training: {}", e.message)),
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
    r.gain = cand.zip(cur).map(|(c, u)| c - u);
    r.report = json!({
        "report": report, "current": fitted.get("current"), "answers": fitted.get("answers"),
        "dataset": fitted.get("dataset"), "steps": fitted.get("steps"), "best_step": fitted.get("best_step"),
    });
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
        return end(r, "kept", note);
    }
    let note = format!(
        "better than what is in use: {} against {} ({:+.3})",
        fmt(cand),
        fmt(cur),
        gain
    );
    if s.switch == Switch::Auto {
        let name = r.candidate.clone().unwrap_or_default();
        view::switch(st, home, kind, Some(&name))?;
        after_switch(api, kind);
        r.decided_by = Some("auto".into());
        return end(r, "switched", format!("{note}; switched to it by itself"));
    }
    end(
        r,
        "waiting",
        format!("{note}; waiting for your OK to use it"),
    )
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
    let kind = Kind::parse(&r.kind).ok_or_else(|| value_error("the run's kind isn't known"))?;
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
    view::switch(st, home, kind, Some(&name))?;
    after_switch(api, kind);
    r.state = "switched".into();
    r.decided_by = Some("owner".into());
    r.note = Some(format!(
        "{}; you switched to it",
        r.note.unwrap_or_default()
    ));
    put(st, &r)?;
    Ok(r)
}

/// What was in use before the newest switch of a kind put back: the run switched from, now `rolled_back`.
pub fn rollback(
    st: &Store,
    home: &Path,
    kind: Kind,
    api: Option<&std::sync::Arc<fusion_reads::api::Api>>,
) -> Result<Run> {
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
            "what is in use ({}) isn't what run {} switched to ({}): switch on the Same or not? page instead",
            now_using.as_deref().unwrap_or("the model as it is"),
            r.id,
            r.candidate.as_deref().unwrap_or("?")
        )));
    }
    let back = r.current.clone().filter(|c| !c.is_empty());
    view::switch(st, home, kind, back.as_deref())?;
    after_switch(api, kind);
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

/// A kind's loop now: settings, the model in use, corrections, the last run and what comes next.
pub fn status(st: &Store, home: &Path, kind: Kind) -> Result<Value> {
    let s = settings(st, kind)?;
    let last_trained = last_trained(st, kind)?;
    let (total, fresh) = corrections(st, kind, last_trained.as_ref().map(|r| r.started))?;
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
    let next = if s.runs_a_day == 0 {
        "stopped: its budget is 0 trainings a day".to_string()
    } else if !s.auto {
        "by hand: press Run now (or turn on Run by itself)".to_string()
    } else if fresh >= s.every {
        "soon: enough new corrections are in".to_string()
    } else {
        format!("after {} more corrections", s.every - fresh)
    };
    Ok(json!({
        "kind": kind.name(),
        "title": format!("{}s", capital(kind.name())),
        "question": kind.question(),
        "settings": s,
        "in_use": in_use(home, kind),
        "in_use_score": in_use_score,
        "corrections": total,
        "new": fresh,
        "dataset": dataset_of(kind),
        "correct_at": correct_at(kind),
        "last": recent.first().map(Run::to_json),
        "waiting": waiting,
        "can_roll_back": can_roll_back,
        "next": next,
    }))
}

/// The held-out score of what is in use, as the newest run that judged it found.
fn last_in_use_score(st: &Store, home: &Path, kind: Kind) -> Result<Option<f64>> {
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

/// Every loop now, and the kinds that learn elsewhere for now.
pub fn overview(st: &Store, home: &Path) -> Result<Value> {
    let mut loops = Vec::new();
    for k in KINDS {
        loops.push(status(st, home, k)?);
    }
    Ok(json!({
        "loops": loops,
        "elsewhere": [
            {"kind": "speech", "title": "Speech model", "at": "/datasets?tab=finetune",
             "note": "trained from the lines you corrected on its own page; not in the loop yet (planned)"},
            {"kind": "meaning", "title": "Search by meaning", "at": "/datasets?tab=finetune",
             "note": "trained from your similar? answers on its own page; not in the loop yet (planned)"},
        ],
    }))
}

/// The loops the owner turned on, each given a turn when enough new corrections are in (the app calls this now and
/// then): the runs that trained.
pub fn tick(
    st: &Store,
    home: &Path,
    api: Option<&std::sync::Arc<fusion_reads::api::Api>>,
) -> Result<Vec<Run>> {
    if !here(st)? {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    for kind in KINDS {
        let s = settings(st, kind)?;
        if !s.auto || s.runs_a_day == 0 {
            continue;
        }
        let last = last_trained(st, kind)?;
        let (_, fresh) = corrections(st, kind, last.as_ref().map(|r| r.started))?;
        if fresh < s.every {
            continue;
        }
        let r = turn(st, home, kind, Why::Auto, &TurnOptions::default(), api)?;
        out.push(r);
    }
    Ok(out)
}

/// A kind by its name, or why not.
pub fn kind_of(s: Option<&str>) -> Result<Kind> {
    s.and_then(Kind::parse)
        .filter(|k| KINDS.contains(k))
        .ok_or_else(|| PyError::new("ValueError", "kind: face, voice or picture"))
}

/// How often the loops the owner turned on look for new corrections.
pub const LOOK_EVERY: std::time::Duration = std::time::Duration::from_secs(10 * 60);

/// The loops the owner turned on, given a turn now and then for as long as Fusion runs ([`tick`] every
/// [`LOOK_EVERY`]); a loop nobody turned on is never run.
pub fn keep_learning(api: std::sync::Arc<fusion_reads::api::Api>) {
    let spawned = std::thread::Builder::new()
        .name("learning".into())
        .spawn(move || {
            loop {
                std::thread::sleep(LOOK_EVERY);
                let home = fusion_reads::api::home(&api);
                let ran = api.store().and_then(|st| tick(&st, &home, Some(&api)));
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
