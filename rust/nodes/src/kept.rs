//! Work this machine keeps for another one (ADR-156). A machine that sends a step here and asks for it to be kept
//! may go away at any time: the task, its files and its answer stay here, locked ([`crate::sealed`]), through
//! restarts of this Fusion too. The tasks are worked through one after another, and each goes when the machine that
//! sent it says it has the answer, or no longer wants it.
//!
//! On the wire, beside [`crate::steps`]' own requests (`keeps` in `step.hello` says this Fusion knows them):
//! - `step.begin {run, order}`: a task to keep. Answers how much of each file is here already (`have`), and
//!   `state`; asking again changes nothing.
//! - `step.piece {run, name, offset, data}`: a piece of a file (1 MiB; `offset` from `have`).
//! - `step.ready {run}`: every file is here. Their sizes and checksums are looked at, and the task joins the queue.
//! - `step.tasks {rev, hold, held}`: this machine's tasks from the one that asks: `{run, state, before, note}`, with
//!   a number (`rev`) that changes when they do. With the last `rev`, the answer waits up to `hold` seconds for a
//!   change. `held` names the tasks not to start now (their run is paused).
//! - `step.wait` gives a task's answer, `step.done` deletes the task, as for the ones not kept.
//!
//! When another computer takes the place of the one that sent a task ([`crate::turn`]), it may know nothing of it:
//! its backup was older. The task stays, and when the new one sends the same work, the work done already is its
//! answer. In the list such tasks are `left: true`, so the new one doesn't delete what it doesn't know.
//!
//! No date of either machine is compared with the other's: the queue goes by a number, and a task nobody came back
//! for is deleted after this Fusion has run for [`QUIET_HOURS`] without hearing from the machine that sent it.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use fusion_config::Result;
use fusion_crypt::Key;
use fusion_reads::py::{int, s};
use fusion_sandbox::native::{self, Fault, Order, TaskError};
use pycompat::{Dict, Py};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::{Notify, watch};

use crate::sandboxes::{bad, cache_dir, d, hex_id, lock, number, root, text, touch, unb64};
use crate::sealed::{self, PIECE};
use crate::steps::{Answer, WireOrder, fault, gate};
use crate::turn::{Turn, Turns};

/// A task whose machine hasn't been heard from is kept this long, counted in hours this Fusion ran.
const QUIET_HOURS: u32 = 30 * 24;
/// Room left on the disk beside a task's files.
const ROOM: u64 = 512 * 1024 * 1024;
/// A task that ended this Fusion this many times is given up on.
const CRASHES: u32 = 3;
/// What a computer left here before another took its place waits this many hours to be asked for again.
const LEFT_HOURS: u32 = 7 * 24;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    /// Its files are on their way.
    Arriving,
    Waiting,
    Working,
    /// Its answer is here.
    Done,
}

/// What's written of a task (`task`, locked).
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Record {
    run: String,
    /// The machine that sent it.
    peer: String,
    /// Its place in the queue.
    n: u64,
    order: WireOrder,
    state: State,
    /// Times it was started and never came to an end (this Fusion stopped meanwhile).
    started: u32,
    /// Who was in charge there when it was sent.
    #[serde(default)]
    turn: Turn,
}

struct Task {
    rec: Record,
    /// Stops the work on it.
    cancel: Arc<AtomicBool>,
    /// Why it stands still, for the machine that sent it.
    note: String,
}

/// This machine's kept tasks.
pub struct Kept {
    home: PathBuf,
    key: Key,
    tasks: Mutex<BTreeMap<String, Task>>,
    /// Not to start now, by the machine that says so.
    held: Mutex<HashMap<String, HashSet<String>>>,
    /// Hours run without hearing from each machine.
    quiet: Mutex<BTreeMap<String, u32>>,
    rev: watch::Sender<u64>,
    poke: Notify,
}

type Trusts = Arc<dyn Fn(&str) -> bool + Send + Sync>;

fn trusts() -> &'static Mutex<Option<Trusts>> {
    static T: Mutex<Option<Trusts>> = Mutex::new(None);
    &T
}

/// How to know whether a machine is still one of this one's nodes: when it isn't, its tasks go.
pub fn set_trusts(f: Trusts) {
    *lock(trusts()) = Some(f);
}

fn os(e: std::io::Error, what: &str) -> TaskError {
    TaskError::away(format!("{what}: {e}"))
}

/// Whether this machine is paused, and whether what's going should stop too (`paused.json`, fusion-server's pause).
fn paused(home: &Path) -> Option<bool> {
    let t = std::fs::read(home.join("paused.json")).ok()?;
    let v: Value = serde_json::from_slice(&t).unwrap_or(Value::Null);
    Some(v.get("mode").and_then(Value::as_str) == Some("now"))
}

impl Kept {
    /// The home's tasks: read from the disk, and worked on, from the first time anyone asks.
    pub fn of(home: &Path) -> std::io::Result<Arc<Kept>> {
        static ALL: OnceLock<Mutex<HashMap<PathBuf, Arc<Kept>>>> = OnceLock::new();
        let mut all = lock(ALL.get_or_init(Mutex::default));
        if let Some(k) = all.get(home) {
            return Ok(k.clone());
        }
        let me = Arc::new(Kept::read(home)?);
        all.insert(home.to_path_buf(), me.clone());
        drop(all);
        let k = me.clone();
        tokio::spawn(async move { k.work_through().await });
        let k = me.clone();
        tokio::spawn(async move { k.count_quiet().await });
        Ok(me)
    }

    /// As Fusion starts: only when tasks were left here.
    pub fn start(home: &Path) {
        if Kept::any(home)
            && let Err(e) = Kept::of(home)
        {
            eprintln!("node: the tasks kept for other machines can't be read: {e}");
        }
    }

    pub fn any(home: &Path) -> bool {
        std::fs::read_dir(dir(home)).is_ok_and(|mut d| d.next().is_some())
    }

    fn read(home: &Path) -> std::io::Result<Kept> {
        let key = sealed::key(home)?;
        let top = dir(home);
        std::fs::create_dir_all(&top)?;
        let mut tasks = BTreeMap::new();
        for e in std::fs::read_dir(&top)?.flatten() {
            let run = e.file_name().to_string_lossy().into_owned();
            if !hex_id(&run, 16) {
                continue;
            }
            // what was open while it was worked on
            let _ = std::fs::remove_dir_all(e.path().join("work"));
            let rec = sealed::read(&key, &e.path().join("task"))
                .ok()
                .and_then(|b| serde_json::from_slice::<Record>(&b).ok());
            let Some(mut rec) = rec else {
                // never got as far as its record, or it can't be opened any more: the other machine sends it again
                let _ = std::fs::remove_dir_all(e.path());
                continue;
            };
            if e.path().join("answer").is_file() {
                rec.state = State::Done;
            } else if rec.state == State::Working || rec.state == State::Done {
                rec.state = State::Waiting;
            }
            // (one taken over may have stopped between its folder's new name and its record)
            rec.run.clone_from(&run);
            tasks.insert(run, Task::new(rec));
        }
        let quiet = std::fs::read(top.join("quiet.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        Ok(Kept {
            home: home.to_path_buf(),
            key,
            tasks: Mutex::new(tasks),
            held: Mutex::default(),
            quiet: Mutex::new(quiet),
            // another start is another count: a number from before never matches
            rev: watch::channel(random()).0,
            poke: Notify::new(),
        })
    }

    fn at(&self, run: &str) -> PathBuf {
        dir(&self.home).join(run)
    }

    fn changed(&self) {
        self.rev.send_modify(|r| *r += 1);
        self.poke.notify_one();
    }

    fn save(&self, rec: &Record) -> std::io::Result<()> {
        let b = serde_json::to_vec(rec).map_err(std::io::Error::other)?;
        sealed::write(&self.key, &self.at(&rec.run).join("task"), &b)
    }

    /// Hours without a word from each machine, counted while this Fusion runs; the tasks of one gone for good go.
    async fn count_quiet(&self) {
        let mut last = Instant::now();
        loop {
            tokio::time::sleep(Duration::from_secs(60)).await;
            let hour = last.elapsed() >= Duration::from_secs(3600);
            if hour {
                last = Instant::now();
            }
            self.forget_gone(u32::from(hour));
        }
    }

    fn forget_gone(&self, hours: u32) {
        let peers: HashSet<String> = lock(&self.tasks)
            .values()
            .map(|t| t.rec.peer.clone())
            .collect();
        let trusted = lock(trusts()).clone();
        let turns = Turns::of(&self.home);
        let left: Vec<(String, String)> = lock(&self.tasks)
            .values()
            .filter(|t| t.rec.turn < turns.of_node(&t.rec.peer))
            .map(|t| (t.rec.peer.clone(), t.rec.run.clone()))
            .collect();
        let late: Vec<(String, String)> = {
            let mut q = lock(&self.quiet);
            q.retain(|p, _| peers.contains(p) || left.iter().any(|(_, r)| r == p));
            for (_, r) in left.iter().filter(|_| hours > 0) {
                *q.entry(r.clone()).or_default() += hours;
            }
            left.into_iter()
                .filter(|(_, r)| q.get(r).is_some_and(|h| *h >= LEFT_HOURS))
                .collect()
        };
        for (p, r) in late {
            self.done(&p, &r);
        }
        let gone: Vec<String> = {
            let mut q = lock(&self.quiet);
            if hours > 0 {
                for p in &peers {
                    *q.entry(p.clone()).or_default() += hours;
                }
                if let Ok(b) = serde_json::to_vec(&*q) {
                    let _ = std::fs::write(dir(&self.home).join("quiet.json"), b);
                }
            }
            peers
                .into_iter()
                .filter(|p| {
                    q.get(p).is_some_and(|h| *h >= QUIET_HOURS)
                        || trusted.as_ref().is_some_and(|f| !f(p))
                })
                .collect()
        };
        for p in gone {
            eprintln!("node: the tasks kept for {p} are deleted: it's gone");
            let runs: Vec<String> = lock(&self.tasks)
                .values()
                .filter(|t| t.rec.peer == p)
                .map(|t| t.rec.run.clone())
                .collect();
            for r in runs {
                self.done(&p, &r);
            }
        }
    }

    /// The machine was heard from.
    fn heard(&self, peer: &str) {
        let mut q = lock(&self.quiet);
        if q.remove(peer).is_some_and(|h| h > 0)
            && let Ok(b) = serde_json::to_vec(&*q)
        {
            let _ = std::fs::write(dir(&self.home).join("quiet.json"), b);
        }
    }

    pub(crate) fn has(&self, peer: &str, run: &str) -> bool {
        lock(&self.tasks)
            .get(run)
            .is_some_and(|t| t.rec.peer == peer)
    }

    /// How many tasks wait or are worked on (`tasks`), and how many answers wait to be fetched (`answers`).
    pub fn said(home: &Path) -> Py {
        let (mut tasks, mut answers) = (0, 0);
        if Kept::any(home)
            && let Ok(k) = Kept::of(home)
        {
            for t in lock(&k.tasks).values() {
                if t.rec.state == State::Done {
                    answers += 1;
                } else {
                    tasks += 1;
                }
            }
        }
        Py::Dict(d(vec![("tasks", int(tasks)), ("answers", int(answers))]))
    }

    /// The answers to the machine that sent the tasks. None: not a request of this file.
    pub(crate) async fn answer(
        self: &Arc<Self>,
        peer: &str,
        t: &str,
        msg: &Dict,
    ) -> Option<Result<Dict>> {
        self.heard(peer);
        Some(match t {
            "step.begin" => Ok(self.begin(peer, msg).unwrap_or_else(|e| fault(&e))),
            "step.piece" => self.piece(peer, msg).await,
            "step.ready" => {
                let (me, peer, run) = (self.clone(), peer.to_string(), text(msg, "run"));
                let out = tokio::task::spawn_blocking(move || me.ready(&peer, &run)).await;
                Ok(match out {
                    Ok(Ok(())) => Dict::new(),
                    Ok(Err(e)) => fault(&e),
                    Err(e) => fault(&TaskError::away(e.to_string())),
                })
            }
            "step.tasks" => Ok(self.tasks(peer, msg).await),
            "step.wait" => {
                let run = text(msg, "run");
                if !self.has(peer, &run) {
                    return None;
                }
                Ok(match self.answer_of(&run) {
                    Some(Ok(v)) => d(vec![("result", s(v))]),
                    Some(Err(e)) => fault(&e),
                    None => d(vec![("state", s("running"))]),
                })
            }
            _ => return None,
        })
    }

    fn begin(&self, peer: &str, msg: &Dict) -> std::result::Result<Dict, TaskError> {
        let run = text(msg, "run");
        if !hex_id(&run, 16) {
            return Err(TaskError::cant("a bad run id"));
        }
        let old = lock(&self.tasks)
            .get(&run)
            .map(|t| (t.rec.peer.clone(), t.rec.state, t.rec.order.clone()));
        if let Some((p, state, order)) = old {
            if p != peer {
                return Err(TaskError::cant("a bad run id"));
            }
            return Ok(self.begun(&run, state, &order));
        }
        let order: WireOrder = serde_json::from_str(&text(msg, "order"))
            .map_err(|e| TaskError::cant(format!("a bad order: {e}")))?;
        let turn = Turns::of(&self.home).of_node(peer);
        if let Some(state) = self.adopt(peer, &run, &order, &turn) {
            return Ok(self.begun(&run, state, &order));
        }
        let mut names = HashSet::new();
        for f in &order.files {
            if f.name.is_empty() || !names.insert(&f.name) {
                return Err(TaskError::cant("a bad order: its files' names"));
            }
        }
        // the files, and each once more while it's open
        let need: u64 = order
            .files
            .iter()
            .filter(|f| !f.keep)
            .map(|f| f.size.saturating_mul(2))
            .sum::<u64>()
            + ROOM;
        let top = dir(&self.home);
        std::fs::create_dir_all(&top).map_err(|e| os(e, "its disk"))?;
        let free = fusion_reads::storage::disk_free(&top).unwrap_or(u64::MAX);
        if free < need {
            return Err(TaskError::away(format!(
                "its disk is full ({} MB free, {} MB needed): this goes on by itself once there's room",
                free >> 20,
                need >> 20
            )));
        }
        let n = lock(&self.tasks)
            .values()
            .map(|t| t.rec.n + 1)
            .max()
            .unwrap_or(1);
        let rec = Record {
            run: run.clone(),
            peer: peer.to_string(),
            n,
            order: order.clone(),
            state: State::Arriving,
            started: 0,
            turn,
        };
        std::fs::create_dir_all(self.at(&run)).map_err(|e| os(e, "its disk"))?;
        self.save(&rec).map_err(|e| os(e, "its disk"))?;
        lock(&self.tasks).insert(run.clone(), Task::new(rec));
        self.changed();
        Ok(self.begun(&run, State::Arriving, &order))
    }

    /// The same work, sent by the computer whose place this one took: it goes on under its new id.
    fn adopt(&self, peer: &str, run: &str, order: &WireOrder, turn: &Turn) -> Option<State> {
        let want = serde_json::to_value(order).ok()?;
        let mut all = lock(&self.tasks);
        let old = all
            .values()
            .filter(|t| t.rec.peer == peer && t.rec.turn < *turn)
            // (one being worked on has files open under its old name)
            .filter(|t| t.rec.state != State::Working)
            .filter(|t| serde_json::to_value(&t.rec.order).is_ok_and(|o| o == want))
            .max_by_key(|t| t.rec.state == State::Done)
            .map(|t| t.rec.run.clone())?;
        std::fs::rename(self.at(&old), self.at(run)).ok()?;
        let mut t = all.remove(&old)?;
        t.rec.run = run.to_string();
        t.rec.turn = turn.clone();
        let (rec, state) = (t.rec.clone(), t.rec.state);
        all.insert(run.to_string(), t);
        drop(all);
        if let Err(e) = self.save(&rec) {
            // (after a restart it's another one's again, and adopted again)
            eprintln!("node: a task taken over: {e}");
        }
        self.changed();
        Some(state)
    }

    fn begun(&self, run: &str, state: State, order: &WireOrder) -> Dict {
        let mut have = Dict::new();
        for (i, f) in order.files.iter().enumerate().filter(|(_, f)| !f.keep) {
            let held = sealed::held(&self.file(run, i));
            // (a short piece that isn't the end comes again)
            let held = if held < f.size {
                held / PIECE * PIECE
            } else {
                f.size
            };
            have.insert(s(&f.name), int(held as i64));
        }
        d(vec![("have", Py::Dict(have)), ("state", s(state.said()))])
    }

    /// Where a file's pieces are.
    fn file(&self, run: &str, i: usize) -> PathBuf {
        self.at(run).join(format!("file-{i}"))
    }

    async fn piece(self: &Arc<Self>, peer: &str, msg: &Dict) -> Result<Dict> {
        let (run, name) = (text(msg, "run"), text(msg, "name"));
        let i = lock(&self.tasks)
            .get(&run)
            .filter(|t| t.rec.peer == peer && t.rec.state == State::Arriving)
            .and_then(|t| {
                t.rec
                    .order
                    .files
                    .iter()
                    .position(|f| f.name == name && !f.keep)
            });
        let Some(i) = i else {
            return Err(bad("no such task is waiting for a file"));
        };
        let data = unb64(msg, "data")?;
        let offset = number(msg, "offset").max(0) as u64;
        let me = self.clone();
        crate::replicate::blocking(move || {
            sealed::put(&me.key, &me.file(&run, i), offset, &data).map_err(|e| bad(e.to_string()))
        })
        .await?;
        Ok(Dict::new())
    }

    fn ready(&self, peer: &str, run: &str) -> std::result::Result<(), TaskError> {
        let Some((mut rec, state)) = lock(&self.tasks)
            .get(run)
            .filter(|t| t.rec.peer == peer)
            .map(|t| (t.rec.clone(), t.rec.state))
        else {
            return Err(TaskError::away("it doesn't know this task"));
        };
        if state != State::Arriving {
            return Ok(());
        }
        for (i, f) in rec.order.files.iter().enumerate().filter(|(_, f)| !f.keep) {
            let p = self.file(run, i);
            let got = sealed::open(&self.key, &p, f.size, &mut std::io::sink());
            if got.is_err() || got.is_ok_and(|sha| sha != f.sha256) {
                // from the start again
                let _ = std::fs::remove_dir_all(&p);
                return Err(TaskError::away(format!(
                    "the {} didn't arrive whole",
                    f.name
                )));
            }
        }
        rec.state = State::Waiting;
        self.save(&rec).map_err(|e| os(e, "its disk"))?;
        if let Some(t) = lock(&self.tasks).get_mut(run) {
            t.rec = rec;
        }
        self.changed();
        Ok(())
    }

    async fn tasks(&self, peer: &str, msg: &Dict) -> Dict {
        let held: HashSet<String> = match msg.get_str("held") {
            Some(Py::List(l)) => l.iter().map(Py::to_str).collect(),
            _ => HashSet::new(),
        };
        let was = lock(&self.held).insert(peer.to_string(), held.clone());
        if was.unwrap_or_default() != held {
            self.poke.notify_one();
        }
        let mut rx = self.rev.subscribe();
        let last = number(msg, "rev") as u64;
        if *rx.borrow_and_update() == last {
            let hold = Duration::from_secs(number(msg, "hold").clamp(0, 60) as u64);
            let _ = tokio::time::timeout(hold, rx.changed()).await;
        }
        let rev = *rx.borrow();
        let turn = Turns::of(&self.home).of_node(peer);
        let all = lock(&self.tasks);
        let mut line: Vec<(u64, &String)> = all
            .values()
            .filter(|t| matches!(t.rec.state, State::Waiting | State::Working))
            .map(|t| (t.rec.n, &t.rec.run))
            .collect();
        line.sort_unstable();
        let mine: Vec<Value> = all
            .values()
            .filter(|t| t.rec.peer == peer)
            .map(|t| {
                let before = line.iter().position(|(_, r)| **r == t.rec.run).unwrap_or(0);
                json!({
                    "run": t.rec.run,
                    "state": t.rec.state,
                    "before": before,
                    "note": t.note,
                    "left": t.rec.turn < turn,
                })
            })
            .collect();
        d(vec![
            ("tasks", s(Value::Array(mine).to_string())),
            ("rev", int(rev as i64)),
            ("paused", Py::Bool(paused(&self.home).is_some())),
        ])
    }

    fn answer_of(&self, run: &str) -> Option<Answer> {
        if !self.at(run).join("answer").is_file() {
            return None;
        }
        let got = sealed::read(&self.key, &self.at(run).join("answer"))
            .map_err(|e| os(e, "its answer"))
            .and_then(|b| {
                serde_json::from_slice::<std::result::Result<Value, TaskError>>(&b)
                    .map_err(|e| TaskError::away(format!("its answer: {e}")))
            });
        Some(match got {
            Ok(a) => a.map(|v| v.to_string()),
            Err(e) => Err(e),
        })
    }

    /// The task is no longer wanted, or its answer was fetched: it goes, with everything of it.
    pub(crate) fn done(&self, peer: &str, run: &str) -> bool {
        let mut all = lock(&self.tasks);
        if all.get(run).is_none_or(|t| t.rec.peer != peer) {
            return false;
        }
        if let Some(t) = all.remove(run) {
            t.cancel.store(true, Ordering::SeqCst);
        }
        drop(all);
        let _ = std::fs::remove_dir_all(self.at(run));
        self.changed();
        true
    }

    // -------------------------------------------------------------------------------------------- the work

    fn next(&self) -> Option<(Record, Arc<AtomicBool>)> {
        let held = lock(&self.held);
        lock(&self.tasks)
            .values()
            .filter(|t| t.rec.state == State::Waiting)
            .filter(|t| {
                held.get(&t.rec.peer)
                    .is_none_or(|h| !h.contains(&t.rec.run))
            })
            .min_by_key(|t| t.rec.n)
            .map(|t| (t.rec.clone(), t.cancel.clone()))
    }

    fn note(&self, run: &str, note: &str) {
        let mut all = lock(&self.tasks);
        let Some(t) = all.get_mut(run) else {
            return;
        };
        if t.note == note {
            return;
        }
        t.note = note.to_string();
        drop(all);
        self.changed();
    }

    async fn work_through(self: Arc<Self>) {
        loop {
            let ready = native::worker().is_some()
                && crate::sandboxes::serves_others(&self.home)
                && paused(&self.home).is_none();
            let next = if ready { self.next() } else { None };
            let Some((rec, cancel)) = next else {
                // a pause ending and a setting changed aren't told: looked at every two seconds
                let _ = tokio::time::timeout(Duration::from_secs(2), self.poke.notified()).await;
                continue;
            };
            let Ok(permit) = gate().acquire_owned().await else {
                return;
            };
            // it may have been called off, or this machine paused, while another task had the machine
            if paused(&self.home).is_some() || self.next().is_none_or(|(r, _)| r.run != rec.run) {
                drop(permit);
                continue;
            }
            if self.one(rec, cancel, permit).await.is_err() {
                tokio::time::sleep(Duration::from_secs(20)).await;
            }
        }
    }

    /// One task, to its answer. Err: it couldn't start now (a full disk), and waits.
    async fn one(
        self: &Arc<Self>,
        mut rec: Record,
        cancel: Arc<AtomicBool>,
        permit: tokio::sync::OwnedSemaphorePermit,
    ) -> std::result::Result<(), ()> {
        let run = rec.run.clone();
        if rec.started >= CRASHES {
            let out = Err(TaskError::failed(format!(
                "this machine's Fusion stopped {CRASHES} times while working on it"
            )));
            self.finish(&run, &out).await;
            return Ok(());
        }
        rec.started += 1;
        rec.state = State::Working;
        if let Err(e) = self.save(&rec) {
            self.note(&run, &format!("its disk: {e}"));
            return Err(());
        }
        if let Some(t) = lock(&self.tasks).get_mut(&run) {
            t.rec = rec.clone();
            t.note.clear();
        }
        self.changed();
        let (me, r2) = (self.clone(), rec.clone());
        let opened = tokio::task::spawn_blocking(move || me.open(&r2)).await;
        let files = match opened {
            Ok(Ok(f)) => f,
            other => {
                let e = match other {
                    Ok(Err(e)) => e,
                    _ => TaskError::away("its files couldn't be opened"),
                };
                let _ = std::fs::remove_dir_all(self.at(&run).join("work"));
                if e.fault == Fault::Away {
                    self.back(&run, &e.message);
                    return Err(());
                }
                self.finish(&run, &Err(e)).await;
                return Ok(());
            }
        };
        let order = Order {
            kind: rec.order.kind.clone(),
            params: rec.order.params.clone(),
            files,
        };
        let timeout = Duration::from_secs(rec.order.timeout_s.max(1));
        let stop = cancel.clone();
        let doing = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            match native::worker() {
                Some(w) => w.run(&order, &stop),
                None => Err(TaskError::away("its Fusion can't run this now")),
            }
        });
        tokio::pin!(doing);
        let begun = Instant::now();
        let (mut halted, mut late) = (false, false);
        let out = loop {
            tokio::select! {
                r = &mut doing => break r.unwrap_or_else(|e| {
                    Err(TaskError::failed(format!("the work stopped: {e}")))
                }),
                () = tokio::time::sleep(Duration::from_millis(500)) => {
                    if !late && begun.elapsed() > timeout {
                        late = true;
                        cancel.store(true, Ordering::SeqCst);
                    }
                    if !halted && !late && paused(&self.home) == Some(true) {
                        halted = true;
                        cancel.store(true, Ordering::SeqCst);
                    }
                }
            }
        };
        let _ = std::fs::remove_dir_all(self.at(&run).join("work"));
        match out {
            Err(e) if e.fault == Fault::Cancelled && halted => self.back(&run, "paused there"),
            Err(e) if e.fault == Fault::Cancelled && !late => {
                // called off: `done` took it away already
            }
            Err(_) if late => {
                let e = TaskError::failed(format!(
                    "it took over {} minutes",
                    timeout.as_secs().div_ceil(60)
                ));
                self.finish(&run, &Err(e)).await;
            }
            out => self.finish(&run, &out).await,
        }
        Ok(())
    }

    /// Back into the queue: it didn't come to an end, and that was nobody's fault.
    fn back(&self, run: &str, note: &str) {
        let mut all = lock(&self.tasks);
        let Some(t) = all.get_mut(run) else {
            return;
        };
        t.rec.state = State::Waiting;
        t.rec.started = t.rec.started.saturating_sub(1);
        t.note = note.to_string();
        t.cancel = Arc::new(AtomicBool::new(false));
        let rec = t.rec.clone();
        drop(all);
        let _ = self.save(&rec);
        self.changed();
    }

    /// The task's files, open in its `work` folder; the ones kept for every task where they are.
    fn open(&self, rec: &Record) -> std::result::Result<BTreeMap<String, PathBuf>, TaskError> {
        let work = self.at(&rec.run).join("work");
        std::fs::create_dir_all(&work).map_err(|e| os(e, "its disk"))?;
        let mut out = BTreeMap::new();
        for (i, f) in rec.order.files.iter().enumerate() {
            if f.keep {
                let dir = cache_dir(&self.home, &f.fp);
                if !hex_id(&f.fp, 32) || !plain(&f.file) || !dir.join(".fusion-ok").is_file() {
                    // it was cleaned away: the other machine sends the task, and this file, again
                    return Err(TaskError::cant(format!(
                        "the {} is no longer there",
                        f.name
                    )));
                }
                touch(&dir);
                out.insert(f.name.clone(), dir.join(&f.file));
                continue;
            }
            let ext = Path::new(&f.file)
                .extension()
                .and_then(|e| e.to_str())
                .filter(|e| e.len() < 8 && e.bytes().all(|b| b.is_ascii_alphanumeric()))
                .unwrap_or("bin");
            let to = work.join(format!("file-{i}.{ext}"));
            let mut w = std::fs::File::create(&to).map_err(|e| os(e, "its disk"))?;
            sealed::open(&self.key, &self.file(&rec.run, i), f.size, &mut w)
                .map_err(|e| os(e, "its disk"))?;
            out.insert(f.name.clone(), to);
        }
        Ok(out)
    }

    /// The answer, kept until it's fetched. The files that came along go once it's on the disk; a disk with no room
    /// is tried again until there is some.
    async fn finish(&self, run: &str, out: &std::result::Result<Value, TaskError>) {
        let b = serde_json::to_vec(out).unwrap_or_default();
        while lock(&self.tasks).contains_key(run) {
            match sealed::write(&self.key, &self.at(run).join("answer"), &b) {
                Ok(()) => break,
                Err(e) => {
                    self.note(
                        run,
                        &format!("done, but its answer can't be written there: {e}"),
                    );
                    tokio::time::sleep(Duration::from_secs(10)).await;
                }
            }
        }
        let mut all = lock(&self.tasks);
        let Some(t) = all.get_mut(run) else {
            drop(all);
            let _ = std::fs::remove_dir_all(self.at(run));
            return;
        };
        t.rec.state = State::Done;
        t.note.clear();
        let files = t.rec.order.files.len();
        eprintln!(
            "node: {} {} for {}: its result is kept here until it's fetched",
            t.rec.order.kind,
            if out.is_ok() { "done" } else { "ended" },
            crate::replicate::head(&t.rec.peer, 7)
        );
        drop(all);
        for i in 0..files {
            let _ = std::fs::remove_dir_all(self.file(run, i));
        }
        self.changed();
    }
}

impl Task {
    fn new(rec: Record) -> Task {
        Task {
            rec,
            cancel: Arc::new(AtomicBool::new(false)),
            note: String::new(),
        }
    }
}

impl State {
    fn said(self) -> &'static str {
        match self {
            State::Arriving => "arriving",
            State::Waiting => "waiting",
            State::Working => "working",
            State::Done => "done",
        }
    }
}

/// A file's name that is only a name.
pub(crate) fn plain(file: &str) -> bool {
    !file.is_empty() && file != ".." && file != "." && !file.contains(['/', '\\'])
}

fn dir(home: &Path) -> PathBuf {
    root(home).join("kept")
}

fn random() -> u64 {
    let mut b = [0u8; 8];
    let _ = getrandom::fill(&mut b);
    u64::from_le_bytes(b) >> 2
}

#[cfg(test)]
#[path = "kept_tests.rs"]
mod tests;
