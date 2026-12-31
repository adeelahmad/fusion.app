//! What your agent learns from, and its teacher: a small model that is asked what comes next in a task and answers
//! with one step (fusion-pilot's words), taught on this computer.
//!
//! - It learns from tasks a person showed Fusion, from what they put right, and from what went through; and from
//!   practice on an invented Mac ([`fusion_routines::practice`]), so there's something to begin with.
//! - Those are rows of the dataset `your-agent`: the lesson with the screen as words, and the right step. The words a
//!   model is asked with are made from the lesson at each training, so an update may change them.
//! - The learning loop (ADR-184) says when, freezes, judges on what was held out and switches: [`Agent`] is its
//!   teacher. A taught one is a folder, `<home>/tune/agent/<name>/`, like Ask's own.

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use fusion_candle::chat::Own;
use fusion_candle::teach::{Example, Place};
use fusion_catalogue::Store;
use fusion_config::PyError;
use fusion_datasets::rows::Row;
use fusion_datasets::{edit, store as datasets};
use fusion_pilot::run::{MOST_SHOWN, Mind};
use fusion_pilot::screen::plain;
use fusion_pilot::step::{self, Said};
use fusion_reads::api::Api;
use fusion_routines::lesson::{From, Lesson};
use fusion_routines::{Step, Target, practice};
use fusion_tune::learn::teacher::{self, Job, Taught, Teacher};
use fusion_tune::learn::{self, Loop};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::ask_model::{digest, spread, taught};
use crate::dictionary::now;
use crate::local_ai::{self, Kept};

/// What a taught one's name starts with wherever a model is named.
const PREFIX: &str = "agent/";
const DATASET: &str = "your-agent";
const KIND: &str = "next_step";
/// Which words the model is asked with (fusion-pilot's `run::system` and `run::prompt`). A model that learned others
/// isn't used.
const WORDING: u32 = 2;
/// Practice lessons in one training, how many are held aside to find the best round, and how many it's judged by
/// next to the person's own. The person's own are learned three times.
const PRACTICE: usize = 420;
const TO_CHECK: usize = 40;
const TO_JUDGE: usize = 36;
const TIMES: usize = 3;
const MOST_OWN: usize = 160;
/// The most tokens of one lesson: a screen of seventy things with what's in them.
const LONGEST: usize = 2048;
const WAIT: Duration = Duration::from_secs(10 * 60);
/// The most lessons kept. Past that, no more are added until some are forgotten.
const MOST: usize = 5000;

static HOME: OnceLock<PathBuf> = OnceLock::new();

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Made {
    at: i64,
    base: String,
    wording: u32,
    /// Lessons it learned from, and how many of them were the person's.
    examples: usize,
    own: usize,
    version: Option<i64>,
    of: String,
    done: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Using {
    name: String,
}

fn wrong(m: impl Into<String>) -> PyError {
    PyError::new("ValueError", m.into())
}

fn root(home: &Path) -> PathBuf {
    home.join("tune").join("agent")
}

fn folder(home: &Path, name: &str) -> Option<PathBuf> {
    super::id_ok(name).then(|| root(home).join(name))
}

fn read<T: serde::de::DeserializeOwned>(p: &Path) -> Option<T> {
    serde_json::from_slice(&fusion_crypt::door::read(p).ok()?).ok()
}

fn write(p: &Path, v: &impl Serialize) -> fusion_config::Result<()> {
    let b = serde_json::to_vec_pretty(v).map_err(|e| wrong(e.to_string()))?;
    fusion_tune::adapter::write_atomic(p, &b)
}

fn made(home: &Path, name: &str) -> Option<Made> {
    read(&folder(home, name)?.join("made.json"))
}

fn usable(home: &Path, name: &str) -> Option<Made> {
    made(home, name).filter(|m| m.done && m.wording == WORDING)
}

fn using(home: &Path) -> Option<String> {
    read::<Using>(&root(home).join("using.json"))
        .map(|u| u.name)
        .filter(|n| usable(home, n).is_some())
}

/// The taught model that uses the computer now, by the name it's asked for under.
pub fn in_use(home: &Path) -> Option<String> {
    using(home).map(|n| format!("{PREFIX}{n}"))
}

pub fn start(home: PathBuf) {
    let _ = HOME.set(home);
    if let Err(e) = teacher::set(Loop::Agent, Some(Arc::new(Agent))) {
        eprintln!("fusion: your agent can't learn: {}", e.message);
    }
}

/// Where a taught one's weights are, by its name. None: not a name of ours.
pub fn weights(name: &str) -> Option<Result<Kept, String>> {
    let id = name.strip_prefix(PREFIX)?;
    let home = HOME.get()?;
    Some(
        usable(home, id)
            .and_then(|_| folder(home, id))
            .map(Kept::Folder)
            .ok_or_else(|| "That version of your agent isn't there any more.".into()),
    )
}

pub fn taught_on(name: &str) -> Option<&'static Own> {
    let m = made(HOME.get()?, name.strip_prefix(PREFIX)?)?;
    Some(Own::of_base(&m.base))
}

// ---------------------------------------------------------------------------------------------- what it learns from

/// The kept rows of a version (None: the newest, a draft too).
fn kept(st: &Store, version: Option<i64>) -> fusion_config::Result<Vec<Value>> {
    let Some(d) = datasets::find(st, DATASET)? else {
        return Ok(Vec::new());
    };
    let v = match version {
        Some(n) => datasets::version(st, d.id, n)?,
        None => datasets::versions(st, d.id)?.into_iter().next(),
    };
    match v {
        Some(v) => datasets::members(st, v.id, Some(datasets::KEPT), None, 0, 100_000),
        None => Ok(Vec::new()),
    }
}

fn dataset(st: &Store) -> fusion_config::Result<datasets::Dataset> {
    match datasets::find(st, DATASET)? {
        Some(d) => Ok(d),
        None => datasets::create(
            st,
            DATASET,
            "Your agent",
            Some(
                "Steps of the tasks you showed Fusion, with what was on the screen before each one. Your agent learns from them on this computer.",
            ),
            Some(KIND),
            None,
        ),
    }
}

/// A lesson as a row: readable, with all of it in `data`. None: a model can't be asked it (a password, a thing with
/// no name).
fn row(l: &Lesson) -> Option<(Row, Option<String>)> {
    let right = l.messages(&[])?.pop()?["content"].as_str()?.to_string();
    let mut asked = format!("{}\n\nIn {}", l.task, l.screen.app);
    if !l.screen.window.is_empty() {
        asked = format!("{asked}, {}", l.screen.window);
    }
    if let Some(last) = l.did.last() {
        asked = format!("{asked}. Done before: {}", last.said());
    }
    let said = l
        .step
        .as_ref()
        .map_or_else(|| right.clone(), fusion_routines::Step::said);
    let mut r = Row::new(KIND, asked, said);
    r.data = json!({"lesson": l, "key": key(l)});
    // (the same moment of the same task is always on the same side, so what it's judged by was never learned)
    let side = edit::split_for(&fusion_flow::memo::sha256_hex(
        format!("{} {}", l.routine, l.did.len()).as_bytes(),
    ));
    Some((r, Some(side.to_string())))
}

/// What makes two lessons the same one: the task, how far it was, what was on the screen and the right step. What the
/// person put right is one more, even when they had shown it before: it's worth learning twice.
fn key(l: &Lesson) -> String {
    let names: Vec<&str> = l.screen.elements.iter().map(|e| e.name.as_str()).collect();
    let k = json!([
        l.routine,
        l.did.len(),
        l.screen.id,
        l.screen.window,
        names,
        l.step,
        l.from == From::Corrected
    ]);
    fusion_flow::memo::sha256_hex(k.to_string().as_bytes())
}

fn lesson_of(r: &Value) -> Option<Lesson> {
    serde_json::from_value(r["data"]["lesson"].clone()).ok()
}

/// Adds what isn't there yet: how many.
pub fn learn(api: &Arc<Api>, lessons: Vec<Lesson>) -> Result<usize, String> {
    let st = api.store().map_err(|e| e.message)?;
    keep(&st, &lessons).map_err(|e| e.message)
}

fn keep(st: &Store, lessons: &[Lesson]) -> fusion_config::Result<usize> {
    let rows = kept(st, None)?;
    let mut have: Vec<String> = rows
        .iter()
        .filter_map(|r| r["data"]["key"].as_str().map(str::to_string))
        .collect();
    let mut new = Vec::new();
    for l in lessons {
        let Some(r) = row(l) else { continue };
        let k = key(l);
        if have.len() < MOST && !have.contains(&k) {
            have.push(k);
            new.push(r);
        }
    }
    let n = new.len();
    if n > 0 {
        edit::add(st, &dataset(st)?, new, "shown", None, datasets::KEPT)?;
    }
    Ok(n)
}

/// Forgets what was learned from: all of it, or one task's. Really gone, from every version of the dataset, since
/// what was on the person's screen is in it. A model taught before stays as it is.
pub fn forget_lessons(api: &Arc<Api>, routine: Option<&str>) -> Result<usize, String> {
    let st = api.store().map_err(|e| e.message)?;
    forget(&st, routine).map_err(|e| e.message)
}

fn forget(st: &Store, routine: Option<&str>) -> fusion_config::Result<usize> {
    let Some(d) = datasets::find(st, DATASET)? else {
        return Ok(0);
    };
    let all = kept(st, None)?;
    let of = |r: &Value| r["data"]["lesson"]["routine"].as_str().map(str::to_string);
    let stay: Vec<(Row, Option<String>)> = all
        .iter()
        .filter(|r| routine.is_some_and(|id| of(r).as_deref() != Some(id)))
        .filter_map(|r| {
            Some((
                Row::from_value(r).ok()?,
                r["split"].as_str().map(str::to_string),
            ))
        })
        .collect();
    let gone = all.len() - stay.len();
    if routine.is_some() && gone == 0 {
        return Ok(0);
    }
    // (what's deleted is written over, not only let go of)
    st.with(|db| db.executescript("PRAGMA secure_delete = ON"))?;
    let done = datasets::delete(st, d.id);
    st.with(|db| db.executescript("PRAGMA secure_delete = OFF; PRAGMA wal_checkpoint(TRUNCATE)"))?;
    done?;
    if !stay.is_empty() {
        edit::add(st, &dataset(st)?, stay, "shown", None, datasets::KEPT)?;
    }
    Ok(gone)
}

/// How your agent does: what it can learn from, what it learned, before and after.
pub fn state(api: &Arc<Api>, home: &Path) -> Value {
    let Ok(st) = api.store() else {
        return Value::Null;
    };
    let mut v = learn::status(&st, home, Loop::Agent).unwrap_or_default();
    let rows = kept(&st, None).unwrap_or_default();
    let from = |w: &str| {
        rows.iter()
            .filter(|r| r["data"]["lesson"]["from"] == w)
            .count()
    };
    v["lessons"] = json!({"all": rows.len(), "corrected": from("corrected")});
    v["dataset"] = json!(DATASET);
    v
}

// ---------------------------------------------------------------------------------------------- the model at work

/// A model of Fusion's own finding the next step.
pub struct Thinks {
    name: String,
}

impl Thinks {
    /// The taught one if there is one, else Fusion's own as it is.
    pub fn new(home: &Path) -> Result<Thinks, String> {
        let name =
            in_use(home).unwrap_or_else(|| crate::ask_model::asks_with(home).name.to_string());
        Ok(Thinks { name })
    }
}

impl Mind for Thinks {
    fn reply(&mut self, system: &str, prompt: &str) -> Result<String, String> {
        let m = [
            json!({"role": "system", "content": system}),
            json!({"role": "user", "content": prompt}),
        ];
        local_ai::line_as(&self.name, &m, WAIT)
    }
}

/// Which of `there` was meant, when the thing of a step isn't where it was: one that's called nearly the same, else
/// what the taught model picks. Only a guess: the person says.
pub fn guess(home: &Path, l: &Lesson, there: &[Target]) -> Option<usize> {
    if let Some(Step::Press { on, .. } | Step::Type { on: Some(on), .. }) = &l.step
        && let Some(i) = nearly(on, there)
    {
        return Some(i);
    }
    let name = in_use(home)?;
    let said = local_ai::line_as(&name, &l.question(&[]), WAIT).ok()?;
    let shown = l.screen.shown(&l.task, MOST_SHOWN);
    match step::read(&said, &l.screen, &shown) {
        Ok(Said::Step(Step::Press { on, .. } | Step::Type { on: Some(on), .. })) => {
            there.iter().position(|t| *t == on)
        }
        _ => None,
    }
}

/// The one thing of the same sort that shares most words with it; None when two do as well, or none does.
fn nearly(on: &Target, there: &[Target]) -> Option<usize> {
    let words = |t: &str| -> Vec<String> {
        plain(t)
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .map(str::to_string)
            .collect()
    };
    let want = words(&on.name);
    let mut best: Vec<(f64, usize)> = there
        .iter()
        .enumerate()
        .filter(|(_, t)| t.role == on.role)
        .map(|(i, t)| {
            let has = words(&t.name);
            let same = want.iter().filter(|w| has.contains(w)).count() as f64;
            (2.0 * same / (want.len() + has.len()).max(1) as f64, i)
        })
        .filter(|x| x.0 >= 0.4)
        .collect();
    best.sort_by(|a, b| b.0.total_cmp(&a.0));
    match best[..] {
        [one] => Some(one.1),
        [one, two, ..] if one.0 > two.0 => Some(one.1),
        _ => None,
    }
}

// ---------------------------------------------------------------------------------------------- the teacher

struct Agent;

fn in_split(rows: &[Value], split: &str) -> Vec<Lesson> {
    rows.iter()
        .filter(|r| r["split"] == split)
        .filter_map(lesson_of)
        .collect()
}

fn apps() -> Vec<String> {
    fusion_pilot::here()
        .map(|mut d| d.apps())
        .unwrap_or_default()
}

fn examples(of: &[Lesson], apps: &[String]) -> Vec<Example> {
    of.iter()
        .filter_map(|l| Example::of(&l.messages(apps)?))
        .collect()
}

/// What a version teaches: what to learn, what finds the best round, and how many of the first are the person's.
fn lessons(rows: &[Value], apps: &[String]) -> (Vec<Example>, Vec<Example>, usize) {
    let mine = in_split(rows, "train");
    let own = mine.len();
    let mine = spread(mine, MOST_OWN);
    let mut all = practice::to_learn(1, PRACTICE);
    for _ in 0..TIMES {
        all.extend(mine.iter().cloned());
    }
    let mut check = practice::to_learn(2, TO_CHECK);
    check.extend(in_split(rows, "validation"));
    (examples(&all, apps), examples(&check, apps), own)
}

impl Teacher for Agent {
    fn dataset(&self) -> &'static str {
        DATASET
    }

    fn corrections(&self, st: &Store, _: &Path) -> fusion_config::Result<i64> {
        Ok(i64::try_from(kept(st, None)?.len()).unwrap_or(i64::MAX))
    }

    fn ready(&self, _: &Store, home: &Path) -> Option<String> {
        (!local_ai::is_here(crate::ask_model::asks_with(home))).then(|| {
            "Fusion's own model isn't on this computer yet. Ask a question with it once, and it's downloaded.".into()
        })
    }

    fn practises(&self) -> bool {
        true
    }

    fn train(&self, st: &Store, home: &Path, job: &Job) -> fusion_config::Result<Taught> {
        if let Some(name) = &job.going_on
            && usable(home, name).is_some()
        {
            return Ok(Taught::Done(name.clone()));
        }
        let going_on = job
            .going_on
            .as_deref()
            .and_then(|n| Some((n.to_string(), made(home, n)?)));
        let own = match &going_on {
            Some((_, m)) => Own::of_base(&m.base),
            None => crate::ask_model::asks_with(home),
        };
        let (examples, check, mine) = lessons(&kept(st, job.version)?, &apps());
        let of = digest(&examples);
        let name = going_on
            .as_ref()
            .map_or_else(|| format!("a{}", now()), |g| g.0.clone());
        let dir = folder(home, &name).ok_or_else(|| wrong(format!("{name} isn't a name")))?;
        let at = dir.join("learning");
        let mut place = going_on
            .filter(|g| g.1.of == of)
            .and_then(|_| Place::load(&at));
        let mut m = Made {
            at: now(),
            base: own.base.into(),
            wording: WORDING,
            examples: examples.len(),
            own: mine,
            version: job.version,
            of,
            done: false,
        };
        std::fs::create_dir_all(&dir).map_err(|e| wrong(format!("{}: {e}", dir.display())))?;
        write(&dir.join("made.json"), &m)?;
        let mut far = String::from("reading the tasks");
        let what = ("Teaching your agent", LONGEST);
        match taught(own, what, &examples, &check, &mut place, job, &mut far)? {
            Some(lora) => {
                lora.save(&dir).map_err(|e| wrong(e.0))?;
                (m.at, m.done) = (now(), true);
                write(&dir.join("made.json"), &m)?;
                if at.is_dir() {
                    std::fs::remove_dir_all(&at)
                        .map_err(|e| wrong(format!("{}: {e}", at.display())))?;
                }
                Ok(Taught::Done(name))
            }
            None => {
                if let Some(p) = &place {
                    p.save(&at).map_err(|e| wrong(e.0))?;
                }
                Ok(Taught::Paused { name, note: far })
            }
        }
    }

    fn score(
        &self,
        st: &Store,
        home: &Path,
        name: Option<&str>,
        version: Option<i64>,
        stop: &dyn Fn() -> bool,
    ) -> fusion_config::Result<Vec<f64>> {
        let model = match name {
            Some(n) => format!("{PREFIX}{n}"),
            None => crate::ask_model::asks_with(home).name.to_string(),
        };
        let mut all = spread(in_split(&kept(st, version)?, "test"), TO_JUDGE);
        all.extend(practice::held_out(TO_JUDGE));
        let apps = apps();
        let mut out = Vec::new();
        for l in &all {
            if stop() {
                break;
            }
            let said = local_ai::line_as(&model, &l.question(&apps), WAIT).map_err(wrong)?;
            out.push(f64::from(u8::from(l.right(&said))));
        }
        Ok(out)
    }

    fn in_use(&self, home: &Path) -> Option<String> {
        using(home)
    }

    fn switch(&self, _: &Store, home: &Path, name: Option<&str>) -> fusion_config::Result<()> {
        if let Some(n) = name
            && usable(home, n).is_none()
        {
            return Err(wrong(
                "That version of your agent isn't there any more, or an update of Fusion asks it another way. Press Teach it now for a new one.",
            ));
        }
        let name = name.unwrap_or_default().to_string();
        std::fs::create_dir_all(root(home)).map_err(|e| wrong(e.to_string()))?;
        write(&root(home).join("using.json"), &Using { name })
    }
}

#[cfg(test)]
pub(super) use tested::*;

#[cfg(test)]
mod tested {
    use super::*;
    pub(crate) fn keep_these(st: &Store, l: &[Lesson]) -> usize {
        keep(st, l).unwrap_or_default()
    }
    pub(crate) fn rows(st: &Store) -> Vec<Value> {
        kept(st, None).unwrap_or_default()
    }
    pub(crate) fn drop_these(st: &Store, id: Option<&str>) -> usize {
        forget(st, id).unwrap_or_default()
    }
    pub(crate) fn near(on: &Target, there: &[Target]) -> Option<usize> {
        nearly(on, there)
    }
    /// Every held-out step of the practice asked of `model`: the task, the right step, what it said, and whether that's right.
    pub(crate) fn each(home: &Path, name: Option<&str>) -> Result<Vec<Value>, String> {
        let _ = HOME.set(home.to_path_buf());
        let model = match name {
            Some(n) => format!("{PREFIX}{n}"),
            None => crate::ask_model::asks_with(home).name.to_string(),
        };
        let apps = apps();
        let mut out = Vec::new();
        for l in practice::held_out(TO_JUDGE) {
            let said = local_ai::line_as(&model, &l.question(&apps), WAIT)?;
            let want = l
                .step
                .as_ref()
                .map_or_else(|| "done".to_string(), fusion_routines::Step::said);
            out.push(json!({"task": l.task, "did": l.did.len(), "right": l.right(&said), "want": want, "said": said}));
        }
        Ok(out)
    }
    pub(crate) fn to_teach(rows: &[Value]) -> (Vec<Example>, Vec<Example>, usize) {
        lessons(rows, &[])
    }
}
