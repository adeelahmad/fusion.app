//! The steps this machine handed to others (ADR-156): the other side of [`crate::kept`].
//!
//! A step that runs on a node, or on a rented machine, is handed over whole: its settings and its files. From then on
//! that machine needs nothing from this one. This Fusion may stop, sleep or lose its network; it asks again when
//! it's back, fetches the answers that are ready, and tells the other machine to delete what it kept.
//!
//! What was handed over is written down first, one file for each task (`<home>/sandbox-remote/handed/<run>.json`:
//! ids only), so no task is ever sent twice or forgotten, wherever either machine stopped:
//! - `going`: its files may be half sent; the same task is carried on.
//! - `there`: the other machine has it all.
//! - `back`: its answer is here, locked, and stays until its item has come to an end.
//! - `safe`: the item ended, with everything of it in the archive. Where backups are on, the other machine keeps the
//!   answer until one that began after that has finished: this computer may be lost before.
//! - `drop`: nobody wants it any more; the other machine is told as soon as it can be reached.
//!
//! One watcher for each machine asks for its list of tasks and brings the two together: answers are fetched, tasks
//! nobody here knows are deleted there, tasks it doesn't know are handed over again.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};

use fusion_crypt::Key;
use fusion_reads::py::{int, s};
use fusion_sandbox::native::{self, Fault, Handed, Task, TaskError, Want};
use fusion_sandbox::{Lease, Place, pools};
use pycompat::{Dict, Py};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::kept::State;
use crate::nodes_api::NodesApi;
use crate::peer::Session;
use crate::sandboxes::{Outgoing, b64, connect, d, hex_id, lock, new_id, number, root, text};
use crate::sealed::{self, PIECE};
use crate::steps::{
    There, WireFile, WireOrder, faulted, greet, look_up, send_shared, stopped, wire_file,
};
use crate::turn::Turns;

/// How long one look at the other machine's list may wait for a change.
const HOLD: u64 = 5;
/// The longest wait between two tries of a machine that can't be reached.
const BACKOFF: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Stage {
    Going,
    There,
    Back,
    Safe,
    Drop,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Row {
    run: String,
    /// The item's own key, the same on every try of it.
    key: String,
    item: i64,
    node: String,
    name: String,
    /// The pool the machine is of, for a rented one.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pool: String,
    stage: Stage,
    /// When its item came to an end, by this computer's clock (`safe`).
    #[serde(default, skip_serializing_if = "nil")]
    at: f64,
}

#[expect(clippy::trivially_copy_pass_by_ref, reason = "serde asks for it so")]
fn nil(at: &f64) -> bool {
    *at == 0.0
}

/// When the newest finished backup of the archive began (seconds since 1970; 0: none yet). None: nothing is backed up
/// by itself.
pub type Backups = Arc<dyn Fn() -> Option<f64> + Send + Sync>;

fn backups() -> &'static Mutex<Option<Backups>> {
    static B: Mutex<Option<Backups>> = Mutex::new(None);
    &B
}

pub fn set_backups(f: Backups) {
    *lock(backups()) = Some(f);
}

/// How a task stands there, as the machine said last.
#[derive(Debug, Clone, Default)]
struct Seen {
    working: bool,
    before: u64,
    note: String,
}

#[derive(Default)]
struct Books {
    rows: BTreeMap<String, Row>,
    seen: HashMap<String, Seen>,
    /// Rented machines are held for as long as they have a task of this one.
    leases: HashMap<String, Lease>,
    watched: HashSet<String>,
    /// Since when each machine can't be reached.
    away: HashMap<String, Instant>,
    paused: HashSet<String>,
    /// Items to wake, until the engine says it did.
    wake: HashSet<i64>,
}

pub struct Ledger {
    home: PathBuf,
    api: Weak<NodesApi>,
    key: Key,
    books: Mutex<Books>,
}

type Res<T> = std::result::Result<T, TaskError>;

fn here(e: impl std::fmt::Display) -> TaskError {
    TaskError::away(format!("this machine's disk: {e}"))
}

fn dir(home: &Path) -> PathBuf {
    root(home).join("handed")
}

impl Ledger {
    fn all() -> &'static Mutex<HashMap<PathBuf, Arc<Ledger>>> {
        static ALL: OnceLock<Mutex<HashMap<PathBuf, Arc<Ledger>>>> = OnceLock::new();
        ALL.get_or_init(Mutex::default)
    }

    /// How many tasks each machine has of this one, by its id.
    pub fn counts(home: &Path) -> Py {
        let mut out: BTreeMap<String, i64> = BTreeMap::new();
        if let Some(l) = lock(Ledger::all()).get(home) {
            for r in lock(&l.books).rows.values() {
                if matches!(r.stage, Stage::Going | Stage::There) {
                    *out.entry(r.node.clone()).or_default() += 1;
                }
            }
        }
        Py::Dict(d(out.iter().map(|(k, n)| (k.as_str(), int(*n))).collect()))
    }

    /// The home's, read once.
    pub fn of(api: &Arc<NodesApi>, home: &Path) -> std::io::Result<Arc<Ledger>> {
        let mut all = lock(Ledger::all());
        if let Some(l) = all.get(home).filter(|l| l.api.strong_count() > 0) {
            return Ok(l.clone());
        }
        let top = dir(home);
        std::fs::create_dir_all(&top)?;
        let mut rows = BTreeMap::new();
        for e in std::fs::read_dir(&top)?.flatten() {
            let row = std::fs::read(e.path())
                .ok()
                .filter(|_| e.path().extension().is_some_and(|x| x == "json"))
                .and_then(|b| serde_json::from_slice::<Row>(&b).ok());
            if let Some(r) = row {
                rows.insert(r.run.clone(), r);
            }
        }
        let me = Arc::new(Ledger {
            home: home.to_path_buf(),
            api: Arc::downgrade(api),
            key: sealed::key(home)?,
            books: Mutex::new(Books {
                rows,
                ..Books::default()
            }),
        });
        all.insert(home.to_path_buf(), me.clone());
        Ok(me)
    }

    /// As Fusion starts: asks after the tasks that were handed over before.
    pub fn start(api: &Arc<NodesApi>, home: &Path) {
        if !std::fs::read_dir(dir(home)).is_ok_and(|mut d| d.next().is_some()) {
            return;
        }
        match Ledger::of(api, home) {
            Ok(me) => {
                let nodes: HashSet<String> = lock(&me.books)
                    .rows
                    .values()
                    .map(|r| r.node.clone())
                    .collect();
                for n in nodes {
                    me.watch(&n);
                }
            }
            Err(e) => eprintln!("node: what other machines do for this one can't be read: {e}"),
        }
    }

    fn file(&self, run: &str) -> PathBuf {
        dir(&self.home).join(format!("{run}.json"))
    }

    fn answer(&self, run: &str) -> PathBuf {
        dir(&self.home).join(format!("{run}.answer"))
    }

    fn save(&self, r: Row) -> std::io::Result<()> {
        let b = serde_json::to_vec(&r).map_err(std::io::Error::other)?;
        fusion_config::vault::write_disk(&self.file(&r.run), &b, true)?;
        lock(&self.books).rows.insert(r.run.clone(), r);
        Ok(())
    }

    fn stage(&self, run: &str, stage: Stage) -> std::io::Result<()> {
        let row = lock(&self.books).rows.get(run).cloned();
        match row {
            Some(r) if r.stage != stage => self.save(Row { stage, ..r }),
            _ => Ok(()),
        }
    }

    /// Nobody wants it any more: its machine is told, and then it's forgotten.
    fn drop_it(&self, run: &str) {
        if let Err(e) = self.stage(run, Stage::Drop) {
            eprintln!("node: {}: {e}", self.file(run).display());
        }
        let _ = std::fs::remove_file(self.answer(run));
    }

    fn remove(&self, run: &str) {
        let _ = std::fs::remove_file(self.answer(run));
        let _ = std::fs::remove_file(self.file(run));
        let lease = {
            let mut b = lock(&self.books);
            b.rows.remove(run);
            b.seen.remove(run);
            b.leases.remove(run)
        };
        drop(lease);
    }

    fn rows(&self, node: &str) -> Vec<Row> {
        lock(&self.books)
            .rows
            .values()
            .filter(|r| r.node == node)
            .cloned()
            .collect()
    }

    // ------------------------------------------------------------------------------------- the step's side

    /// Hands a task over, or says how the one handed over before stands ([`native::hand`]).
    pub async fn hand(
        self: &Arc<Self>,
        place: &Place,
        key: &str,
        item: i64,
        task: &Task,
    ) -> Res<Handed> {
        if let Err(e) = Turns::of(&self.home).in_charge() {
            return Ok(waiting(e.message, 600));
        }
        let row = lock(&self.books)
            .rows
            .values()
            .find(|r| r.key == key && !matches!(r.stage, Stage::Safe | Stage::Drop))
            .cloned();
        let Some(row) = row else {
            return self.send_new(place, key, item, task).await;
        };
        match row.stage {
            Stage::Back => {
                let got = sealed::read(&self.key, &self.answer(&row.run))
                    .ok()
                    .and_then(|b| serde_json::from_slice::<Res<Value>>(&b).ok());
                match got {
                    Some(Ok(v)) => Ok(Handed::Done(v)),
                    // the work failed: another try is another task
                    Some(Err(e)) if e.fault == Fault::Failed => {
                        self.drop_it(&row.run);
                        Err(e)
                    }
                    Some(Err(e)) => {
                        self.drop_it(&row.run);
                        Ok(waiting(format!("{e}. It's sent again"), 5))
                    }
                    // the other machine has it still
                    None => {
                        self.stage(&row.run, Stage::There).map_err(here)?;
                        self.watch(&row.node);
                        Ok(waiting(
                            "its answer couldn't be read. It's fetched again".into(),
                            5,
                        ))
                    }
                }
            }
            Stage::Going => {
                let went = self.send(&row, task).await;
                self.went(&row, went)
            }
            Stage::There | Stage::Safe | Stage::Drop => {
                self.watch(&row.node);
                Ok(self.said(&row))
            }
        }
    }

    async fn send_new(
        self: &Arc<Self>,
        place: &Place,
        key: &str,
        item: i64,
        task: &Task,
    ) -> Res<Handed> {
        let api = self.api()?;
        let (node, pool, lease) = match place {
            Place::Node(n) => (n.clone(), String::new(), None),
            Place::Pool(p) => {
                let Some(all) = pools() else {
                    // (says why)
                    return Ok(Handed::Old);
                };
                let l = all
                    .acquire_step(p, &task.what, &task.kind)
                    .await
                    .map_err(TaskError::cant)?;
                (l.node.clone(), p.clone(), Some(l))
            }
            Place::Default | Place::Here => return Ok(Handed::Old),
        };
        let there = look_up(&api, &self.home, &node)?;
        let session = match connect(&api, &self.home, &there.id).await {
            Ok(s) => s,
            Err(e) => {
                let row = Row {
                    run: String::new(),
                    key: String::new(),
                    item,
                    node: there.id,
                    name: there.name,
                    pool,
                    stage: Stage::Going,
                    at: 0.0,
                };
                log(&row, &e);
                return Ok(self.unreached(&row));
            }
        };
        let keeps = greet(&session, &there, task).await;
        session.close().await;
        match keeps {
            Ok(true) => {}
            Ok(false) => return Ok(Handed::Old),
            Err(e) if e.fault == Fault::Away => return Ok(waiting(e.message, 15)),
            Err(e) => return Err(e),
        }
        let row = Row {
            run: new_id(),
            key: key.to_string(),
            item,
            node: there.id.clone(),
            name: there.name.clone(),
            pool,
            stage: Stage::Going,
            at: 0.0,
        };
        self.save(row.clone()).map_err(here)?;
        if let Some(l) = lease {
            lock(&self.books).leases.insert(row.run.clone(), l);
        }
        self.watch(&row.node);
        let went = self.send(&row, task).await;
        self.went(&row, went)
    }

    /// What sending came to: a machine that went away meanwhile is waited for.
    fn went(self: &Arc<Self>, row: &Row, went: Res<()>) -> Res<Handed> {
        match went {
            Ok(()) => {
                self.stage(&row.run, Stage::There).map_err(here)?;
                self.watch(&row.node);
                Ok(self.said(row))
            }
            Err(e) if e.fault == Fault::Away => Ok(waiting(e.message, 15)),
            Err(e) => {
                // it can't be done there: nothing of it stays
                let _ = self.stage(&row.run, Stage::Drop);
                Err(e)
            }
        }
    }

    async fn send(&self, row: &Row, task: &Task) -> Res<()> {
        let api = self.api()?;
        let there = There {
            id: row.node.clone(),
            name: row.name.clone(),
            rented: !row.pool.is_empty(),
        };
        let session = connect(&api, &self.home, &row.node)
            .await
            .map_err(TaskError::away)?;
        let out = self.send_on(&session, &there, row, task).await;
        session.close().await;
        out
    }

    async fn send_on(&self, session: &Session, there: &There, row: &Row, task: &Task) -> Res<()> {
        let name = there.name.as_str();
        let (mut shared, mut own, mut files) = (Vec::new(), Vec::new(), Vec::new());
        for f in &task.files {
            let (mut w, o) = wire_file(f)?;
            if f.keep {
                shared.push((w.clone(), o));
            } else {
                let path = o.dir.join(&w.file);
                (w.size, w.sha256) = blocking(move || size_and_sha(&path)).await?;
                w.fp.clear();
                own.push((w.clone(), o));
            }
            files.push(w);
        }
        if !shared.is_empty() {
            send_shared(session, &self.home, there, &row.run, &shared).await?;
        }
        let order = WireOrder {
            kind: task.kind.clone(),
            version: task.version,
            params: task.params.clone(),
            files,
            timeout_s: task.timeout.as_secs().max(1),
        };
        let order = serde_json::to_string(&order).map_err(|e| TaskError::failed(e.to_string()))?;
        let ask = async |t: &str, mut more: Vec<(&str, Py)>, wait: f64| -> Res<Dict> {
            more.push(("t", s(t)));
            more.push(("run", s(&row.run)));
            let got = session.request(d(more), wait).await;
            faulted(got.map_err(|e| stopped(name, &e))?, name)
        };
        let begun = ask("step.begin", vec![("order", s(order))], 60.0).await?;
        if text(&begun, "state") != "arriving" {
            return Ok(());
        }
        let have = match begun.get_str("have") {
            Some(Py::Dict(h)) => h.clone(),
            _ => Dict::new(),
        };
        for (w, o) in &own {
            let mut at = number(&have, &w.name).max(0) as u64;
            while at < w.size {
                let data = piece(w, o, at).await?;
                let n = data.len() as u64;
                let more = vec![
                    ("name", s(&w.name)),
                    ("offset", int(at as i64)),
                    ("data", b64(&data)),
                ];
                ask("step.piece", more, 300.0).await?;
                at += n;
            }
        }
        match ask("step.ready", Vec::new(), 600.0).await {
            Err(e) if session.closed.is_set() => Err(e),
            // what arrived isn't what was sent (or the file changed since): another task, from the start
            Err(e) => {
                self.stage(&row.run, Stage::Drop).map_err(here)?;
                Err(e)
            }
            Ok(_) => Ok(()),
        }
    }

    fn api(&self) -> Res<Arc<NodesApi>> {
        self.api
            .upgrade()
            .ok_or_else(|| TaskError::away("the nodes aren't running"))
    }

    fn unreached(&self, row: &Row) -> Handed {
        waiting(
            format!(
                "{} can't be reached now. This goes on by itself once it can",
                row.name
            ),
            30,
        )
    }

    fn said(&self, row: &Row) -> Handed {
        let b = lock(&self.books);
        let seen = b.seen.get(&row.run).cloned().unwrap_or_default();
        let name = &row.name;
        if b.away.contains_key(&row.node) {
            return waiting(
                format!(
                    "{name} has it and carries on by itself. It can't be reached now; its answer comes once it can"
                ),
                60,
            );
        }
        let how = if !seen.note.is_empty() {
            format!("on {name}: {}", seen.note)
        } else if seen.working {
            format!("{name} is working on it")
        } else if b.paused.contains(&row.node) {
            format!("{name} is paused; this waits there")
        } else if seen.before > 0 {
            format!("waiting its turn on {name}, {} before it", seen.before)
        } else {
            format!("waiting its turn on {name}")
        };
        waiting(how, (30 + 2 * seen.before).min(600))
    }

    // ---------------------------------------------------------------------------------- the machines' side

    /// Asks after the tasks a machine has, for as long as it has any.
    fn watch(self: &Arc<Self>, node: &str) {
        if !lock(&self.books).watched.insert(node.to_string()) {
            return;
        }
        let (me, node) = (self.clone(), node.to_string());
        tokio::spawn(async move { me.look_after(&node).await });
    }

    async fn look_after(&self, node: &str) {
        let mut session: Option<Arc<Session>> = None;
        let mut rev = 0;
        let mut wait = Duration::from_secs(1);
        loop {
            self.wanted(node);
            self.wake();
            let rows = self.rows(node);
            if rows.is_empty() {
                let mut b = lock(&self.books);
                // (one may have come in since)
                if b.rows.values().all(|r| r.node != node) {
                    b.watched.remove(node);
                    b.away.remove(node);
                    break;
                }
                continue;
            }
            // nothing to ask or tell it: the answers are here, or wait for a backup
            if rows
                .iter()
                .all(|r| matches!(r.stage, Stage::Back | Stage::Safe))
            {
                if let Some(s) = session.take() {
                    s.close().await;
                    rev = 0;
                }
                lock(&self.books).away.remove(node);
                tokio::time::sleep(Duration::from_secs(HOLD)).await;
                continue;
            }
            let Ok(api) = self.api() else {
                break;
            };
            self.hold_rented(&rows);
            let s = match &session {
                Some(s) => s.clone(),
                None => match look_up(&api, &self.home, node) {
                    // it's no longer one of this one's nodes: its tasks go elsewhere, or say so
                    Err(_) => {
                        self.gone(&rows);
                        continue;
                    }
                    Ok(_) => match connect(&api, &self.home, node).await {
                        Ok(s) => {
                            session = Some(s.clone());
                            s
                        }
                        Err(e) => {
                            self.lost_touch(node, &rows, &e).await;
                            tokio::time::sleep(wait).await;
                            wait = (wait * 2).min(BACKOFF);
                            continue;
                        }
                    },
                },
            };
            match self.look(&s, node, rev).await {
                Ok(r) => {
                    rev = r;
                    wait = Duration::from_secs(1);
                    lock(&self.books).away.remove(node);
                }
                Err(e) => {
                    s.close().await;
                    session = None;
                    rev = 0;
                    self.lost_touch(node, &rows, &e.message).await;
                    tokio::time::sleep(wait).await;
                    wait = (wait * 2).min(BACKOFF);
                }
            }
        }
        if let Some(s) = session {
            s.close().await;
        }
    }

    /// What the items want now: cancelled ones are dropped, ones that came to an end are forgotten.
    fn wanted(&self, node: &str) {
        let Some(items) = native::items() else {
            return;
        };
        let backup = lock(backups()).clone().and_then(|f| f());
        let now = fusion_catalogue::clock::time();
        for r in self.rows(node) {
            match r.stage {
                Stage::Drop => {}
                Stage::Safe => {
                    if backup.is_none_or(|b| b > r.at) || r.at > now {
                        self.drop_it(&r.run);
                    }
                }
                _ if items.want(r.item) != Some(Want::Drop) => {}
                // (a rented machine costs money for as long as it's kept)
                Stage::Back if backup.is_some() && r.pool.is_empty() => {
                    let safe = Row {
                        stage: Stage::Safe,
                        at: now,
                        ..r
                    };
                    let answer = self.answer(&safe.run);
                    if self.save(safe).is_ok() {
                        let _ = std::fs::remove_file(answer);
                    }
                }
                _ => self.drop_it(&r.run),
            }
        }
    }

    fn wake(&self) {
        let Some(items) = native::items() else {
            return;
        };
        let all: Vec<i64> = lock(&self.books).wake.iter().copied().collect();
        for i in all {
            if items.wake(i) || items.want(i) == Some(Want::Drop) {
                lock(&self.books).wake.remove(&i);
            }
        }
    }

    /// After a restart the rented machines still at work are held again, so they aren't stopped as idle.
    fn hold_rented(&self, rows: &[Row]) {
        let Some(all) = pools() else {
            return;
        };
        for r in rows
            .iter()
            .filter(|r| !r.pool.is_empty() && matches!(r.stage, Stage::Going | Stage::There))
        {
            if lock(&self.books).leases.contains_key(&r.run) {
                continue;
            }
            if let Some(l) = all.hold(&r.node) {
                lock(&self.books).leases.insert(r.run.clone(), l);
            }
        }
    }

    async fn lost_touch(&self, node: &str, rows: &[Row], why: &str) {
        let first = lock(&self.books)
            .away
            .insert(node.to_string(), Instant::now())
            .is_none();
        if first && let Some(r) = rows.first() {
            log(r, why);
        }
        // a rented machine its provider took back never answers again
        if rows.iter().any(|r| !r.pool.is_empty())
            && let Some(p) = pools()
            && p.lost(node).await
        {
            self.gone(rows);
        }
    }

    /// The machine is no more: what it had is handed over again, elsewhere if there's elsewhere. (The answers that
    /// are here stay for their items.)
    fn gone(&self, rows: &[Row]) {
        for r in rows.iter().filter(|r| r.stage != Stage::Back) {
            self.remove(&r.run);
            if matches!(r.stage, Stage::Going | Stage::There) {
                lock(&self.books).wake.insert(r.item);
            }
        }
    }

    /// One look at the machine's list, and what follows from it. The list's number.
    async fn look(&self, session: &Session, node: &str, rev: i64) -> Res<i64> {
        let rows = self.rows(node);
        let items = native::items();
        let held: Vec<Py> = rows
            .iter()
            .filter(|r| {
                r.stage == Stage::There
                    && items
                        .as_ref()
                        .is_some_and(|i| i.want(r.item) == Some(Want::Hold))
            })
            .map(|r| s(&r.run))
            .collect();
        for r in rows.iter().filter(|r| r.stage == Stage::Drop) {
            self.end(session, node, &r.run).await?;
            self.remove(&r.run);
        }
        let msg = d(vec![
            ("t", s("step.tasks")),
            ("rev", int(rev)),
            ("hold", int(HOLD as i64)),
            ("held", Py::List(held)),
        ]);
        let got = session
            .request(msg, HOLD as f64 + 20.0)
            .await
            .map_err(|e| stopped(node, &e))?;
        let got = faulted(got, node)?;
        let list: Vec<Value> = serde_json::from_str(&text(&got, "tasks")).map_err(here)?;
        {
            let mut b = lock(&self.books);
            if got.get_str("paused").is_some_and(Py::truthy) {
                b.paused.insert(node.to_string());
            } else {
                b.paused.remove(node);
            }
        }
        let mut told = HashSet::new();
        for t in &list {
            let run = t["run"].as_str().unwrap_or_default().to_string();
            if !hex_id(&run, 16) {
                continue;
            }
            told.insert(run.clone());
            let state: State = match serde_json::from_value(t["state"].clone()) {
                Ok(s) => s,
                Err(_) => continue,
            };
            let row = lock(&self.books).rows.get(&run).cloned();
            match row.as_ref().map(|r| r.stage) {
                // nobody here knows it (another process of this home may)
                // (`left`: sent by the computer this one replaced, and wanted again soon, it may be)
                None if t["left"] != true && !self.file(&run).exists() => {
                    self.end(session, node, &run).await?;
                }
                Some(Stage::There) if state == State::Done => {
                    self.fetch(session, node, &run).await?;
                }
                Some(Stage::There) => {
                    lock(&self.books).seen.insert(
                        run,
                        Seen {
                            working: state == State::Working,
                            before: t["before"].as_u64().unwrap_or(0),
                            note: t["note"].as_str().unwrap_or_default().to_string(),
                        },
                    );
                }
                _ => {}
            }
        }
        // it had them and has them no more (its disk was replaced, its Fusion made anew)
        for r in rows
            .iter()
            .filter(|r| r.stage == Stage::There && !told.contains(&r.run))
        {
            let still = lock(&self.books)
                .rows
                .get(&r.run)
                .is_some_and(|x| x.stage == Stage::There);
            if still {
                log(r, "it no longer has a task it was given; it's sent again");
                self.remove(&r.run);
                lock(&self.books).wake.insert(r.item);
            }
        }
        Ok(number(&got, "rev"))
    }

    async fn end(&self, session: &Session, node: &str, run: &str) -> Res<()> {
        session
            .request(d(vec![("t", s("step.done")), ("run", s(run))]), 30.0)
            .await
            .map(|_| ())
            .map_err(|e| stopped(node, &e))
    }

    /// Fetches an answer onto this disk. The other machine keeps it until the item's results are in the archive.
    async fn fetch(&self, session: &Session, node: &str, run: &str) -> Res<()> {
        let msg = d(vec![
            ("t", s("step.wait")),
            ("run", s(run)),
            ("hold", int(0)),
        ]);
        let got = session
            .request(msg, 120.0)
            .await
            .map_err(|e| stopped(node, &e))?;
        let name = lock(&self.books)
            .rows
            .get(run)
            .map(|r| (r.name.clone(), r.item));
        let Some((name, item)) = name else {
            return Ok(());
        };
        let out: Res<Value> = match faulted(got, &name) {
            Err(e) => Err(e),
            Ok(m) => match m.get_str("result") {
                Some(Py::Str(v)) => serde_json::from_str(v)
                    .map_err(|e| TaskError::failed(format!("{name}'s answer can't be read: {e}"))),
                _ => return Ok(()),
            },
        };
        let b = serde_json::to_vec(&out).map_err(here)?;
        sealed::write(&self.key, &self.answer(run), &b).map_err(here)?;
        self.stage(run, Stage::Back).map_err(here)?;
        let lease = {
            let mut b = lock(&self.books);
            b.wake.insert(item);
            b.seen.remove(run);
            b.leases.remove(run)
        };
        drop(lease);
        self.wake();
        Ok(())
    }
}

fn waiting(said: String, look_s: u64) -> Handed {
    Handed::Waiting { said, look_s }
}

fn log(r: &Row, why: &str) {
    eprintln!("node: {}: {why}", r.name);
}

async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> std::io::Result<T> + Send + 'static,
) -> Res<T> {
    match tokio::task::spawn_blocking(f).await {
        Ok(Ok(v)) => Ok(v),
        Ok(Err(e)) => Err(TaskError::failed(format!("a file to send: {e}"))),
        Err(e) => Err(TaskError::away(e.to_string())),
    }
}

fn size_and_sha(p: &Path) -> std::io::Result<(u64, String)> {
    let mut f = std::fs::File::open(p)?;
    let (mut h, mut size) = (Sha256::new(), 0);
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            return Ok((size, crate::peer::hex(&h.finalize())));
        }
        size += n as u64;
        h.update(&buf[..n]);
    }
}

async fn piece(w: &WireFile, o: &Outgoing, at: u64) -> Res<Vec<u8>> {
    let (path, n) = (o.dir.join(&w.file), PIECE.min(w.size - at));
    blocking(move || {
        use std::io::Seek;
        let mut f = std::fs::File::open(path)?;
        f.seek(std::io::SeekFrom::Start(at))?;
        let mut out = vec![0u8; n as usize];
        f.read_exact(&mut out)?;
        Ok(out)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Ended;

    impl native::Items for Ended {
        fn want(&self, item: i64) -> Option<Want> {
            Some(if item == 1 { Want::Drop } else { Want::Go })
        }
        fn wake(&self, _: i64) -> bool {
            true
        }
    }

    fn row(run: &str, item: i64, pool: &str) -> Row {
        Row {
            run: run.into(),
            key: format!("k{run}"),
            item,
            node: "NODE".into(),
            name: "gpu".into(),
            pool: pool.into(),
            stage: Stage::Back,
            at: 0.0,
        }
    }

    /// The other machine keeps an answer until a backup that began after its item ended holds it.
    #[test]
    fn an_answer_is_let_go_only_once_a_backup_holds_it() {
        let h = std::env::temp_dir().join(format!("fusion-handed-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&h);
        std::fs::create_dir_all(dir(&h)).unwrap();
        let l = Ledger {
            home: h.clone(),
            api: Weak::new(),
            key: sealed::key(&h).unwrap(),
            books: Mutex::default(),
        };
        let began = Arc::new(Mutex::new(Some(0.0)));
        let b = began.clone();
        set_backups(Arc::new(move || *lock(&b)));
        native::set_items(Some(Arc::new(Ended)));
        let stage = |run: &str| lock(&l.books).rows[run].stage;
        for r in [row("a", 1, ""), row("b", 2, ""), row("c", 1, "gpus")] {
            l.save(r).unwrap();
        }
        l.wanted("NODE");
        assert_eq!(stage("a"), Stage::Safe, "its item ended");
        assert_eq!(stage("b"), Stage::Back, "its item goes on");
        assert_eq!(
            stage("c"),
            Stage::Drop,
            "a rented machine isn't kept for it"
        );
        // a backup that began before the item ended doesn't hold it
        let at = lock(&l.books).rows["a"].at;
        *lock(&began) = Some(at - 1.0);
        l.wanted("NODE");
        assert_eq!(stage("a"), Stage::Safe);
        *lock(&began) = Some(at + 1.0);
        l.wanted("NODE");
        assert_eq!(stage("a"), Stage::Drop);
        // backups are off: the archive on this disk is all there is
        l.save(row("d", 1, "")).unwrap();
        *lock(&began) = None;
        l.wanted("NODE");
        assert_eq!(stage("d"), Stage::Drop);
        native::set_items(None);
        *lock(backups()) = None;
        let _ = std::fs::remove_dir_all(&h);
    }
}
