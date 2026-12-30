//! What a mail client does on the server (ADR-196), an account at a time, on a thread and a connection of its own
//! beside the one that waits for new mail ([`crate::watch`]): it tells the server what the person did
//! (`mail_ops`), and brings every folder here and keeps it in step: marks made elsewhere, messages moved or
//! deleted elsewhere, and, for an account whose whole mailbox is here, older mail, newest first, a few at a time.
//!
//! Nothing here is told to a person as new mail: that's the watcher's.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, LazyLock, Mutex, MutexGuard};
use std::time::Duration;

use fusion_catalogue::Store;
use fusion_config::PyError;
use fusion_reads::api::Api;
use fusion_reads::db;
use fusion_reads::py::{dict, s};
use pycompat::{Dict, Py};

use crate::imap::{self, Seen, Server, SpooledMessage, message_stem};
use crate::settings::{self, Account};
use crate::watch::{self, Status};
use crate::{boxes, inbox, parse, relevance};

/// Messages asked about at once.
const AT_ONCE: usize = 25;
/// How many new messages a folder brings before the next folder has its turn.
const A_TURN: usize = 200;
/// Every folder is looked through whole this often, for marks a server doesn't count (stars).
const WHOLE_LOOK: f64 = 3600.0;
/// A folder up to this big has all its marks read each time it changed; in a bigger one, the newest this many.
const RECENT: u32 = 3000;
/// Told this many times in vain, an act is given up, and the server's own state shown again.
const MOST_TRIES: i64 = 5;

type Bell = Arc<(Mutex<bool>, Condvar)>;
static BELLS: LazyLock<Mutex<HashMap<String, Bell>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn bell(id: &str) -> Bell {
    lock(&BELLS).entry(id.to_string()).or_default().clone()
}

/// There's something to tell the account's server, or to look at there.
pub fn wake(id: &str) {
    let b = bell(id);
    *lock(&b.0) = true;
    b.1.notify_all();
}

/// Waits for [`wake`], or this long.
fn rest(b: &Bell, long: Duration) {
    let mut woken = lock(&b.0);
    if !*woken {
        woken =
            b.1.wait_timeout(woken, long)
                .map(|(g, _)| g)
                .unwrap_or_else(|e| e.into_inner().0);
    }
    *woken = false;
}

/// Says to open pages that mail changed.
pub fn changed(api: &Api, account: &str) {
    api.publish(&dict([
        ("type", s("mail.changed")),
        ("account", s(account)),
    ]));
}

fn text(t: &str) -> Py {
    Py::Str(t.into())
}

fn int(i: impl Into<i64>) -> Py {
    Py::Int(i.into().into())
}

fn now() -> f64 {
    fusion_catalogue::clock::time()
}

fn said(e: PyError) -> anyhow::Error {
    anyhow::anyhow!("the catalogue: {}", e.message)
}

fn get_i(r: &Dict, k: &str) -> Option<i64> {
    db::i(db::at(r, k))
}

fn get_s(r: &Dict, k: &str) -> Option<String> {
    match db::at(r, k) {
        Py::Str(t) if !t.is_empty() => Some(t.to_string()),
        _ => None,
    }
}

/// The account's thread, until `stop`.
pub fn start(
    api: &Arc<Api>,
    a: &Account,
    secret: &str,
    stop: &Arc<AtomicBool>,
    status: &Arc<Mutex<Status>>,
) {
    let (api, acc, secret, stop) = (api.clone(), a.clone(), secret.to_string(), stop.clone());
    let spawned = std::thread::Builder::new()
        .name(format!("mail hands {}", a.id))
        .spawn(move || run(&api, &acc, &secret, &stop));
    if let Err(e) = spawned {
        lock(status).error = Some(format!("can't start: {e}"));
    }
}

fn run(api: &Arc<Api>, a: &Account, secret: &str, stop: &AtomicBool) {
    let home = fusion_reads::api::home(api);
    let bell = bell(&a.id);
    let often = Duration::from_secs(a.poll_minutes.clamp(1, 25) * 60);
    let mut server: Option<imap::ImapMailbox> = None;
    let mut pause = Duration::from_secs(5);
    if let Ok(st) = api.store() {
        // (what was being told when Fusion closed is told again)
        let _ = db::exec(
            &st,
            "UPDATE mail_ops SET doing = 0 WHERE account = ?",
            &[text(&a.id)],
        )
        .and_then(|_| db::commit(&st));
    }
    while !stop.load(Ordering::SeqCst) {
        if !fusion_reads::rest::wait(&|| stop.load(Ordering::SeqCst)) {
            break;
        }
        let done = (|| -> anyhow::Result<Turn> {
            let st = api.store().map_err(said)?;
            let mut there = match server.take() {
                Some(m) => m,
                None => imap::connect(&a.config(secret).map_err(anyhow::Error::msg)?)?,
            };
            let mut round = Round {
                api,
                st: &st,
                a,
                home: &home,
                stop,
                opened: None,
            };
            let turn = round.go(&mut there)?;
            server = Some(there);
            Ok(turn)
        })();
        match done {
            Ok(turn) => {
                pause = Duration::from_secs(5);
                match turn {
                    Turn::More => {}
                    Turn::Busy => rest(&bell, Duration::from_secs(5)),
                    Turn::Done => rest(&bell, often),
                }
            }
            Err(e) => {
                server = None;
                if !imap::is_dropped(&e) {
                    fusion_reads::logs::warning(&format!("mail: {}: {e:#}", a.label()));
                }
                rest(&bell, pause);
                pause = (pause * 2).min(Duration::from_secs(300));
            }
        }
    }
}

/// How a round ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Turn {
    Done,
    /// There's more to bring.
    More,
    /// The watcher is taking mail in: this waits for it.
    Busy,
}

/// One round: what's to be told, then every folder looked at.
pub(crate) struct Round<'a> {
    pub api: &'a Arc<Api>,
    pub st: &'a Store,
    pub a: &'a Account,
    pub home: &'a Path,
    pub stop: &'a AtomicBool,
    /// The folder that's open, and its UIDVALIDITY.
    pub opened: Option<(String, u32)>,
}

struct FolderRow {
    name: String,
    role: Option<String>,
    uid_validity: Option<i64>,
    uid_next: Option<i64>,
    messages: Option<i64>,
    unseen: Option<i64>,
    waiting: i64,
    looked_all: f64,
}

impl Round<'_> {
    pub(crate) fn go(&mut self, there: &mut dyn Server) -> anyhow::Result<Turn> {
        self.tell(there)?;
        let listed = db::one(
            self.st,
            "SELECT MAX(looked_all) AS at FROM mail_folders WHERE account = ? AND role = 'inbox'",
            &[text(&self.a.id)],
        )
        .map_err(said)?
        .and_then(|r| fusion_reads::py::number(db::at(&r, "at")))
        .unwrap_or(0.0);
        if now() - listed > WHOLE_LOOK {
            let list = there.list()?;
            boxes::keep_folders(self.st, &self.a.id, &list).map_err(said)?;
        }
        let mut turn = Turn::Done;
        for f in self.folders()? {
            if self.stop.load(Ordering::SeqCst) {
                break;
            }
            match self.folder(there, &f) {
                Ok(Turn::Done) => {}
                Ok(Turn::Busy) => return Ok(Turn::Busy),
                Ok(Turn::More) => turn = Turn::More,
                Err(e) if imap::is_dropped(&e) => return Err(e),
                // (a folder that can't be opened doesn't keep the others from being)
                Err(e) => {
                    self.opened = None;
                    fusion_reads::logs::warning(&format!(
                        "mail: {}: {}: {e:#}",
                        self.a.label(),
                        imap::utf7(&f.name)
                    ));
                }
            }
            self.tell(there)?;
        }
        Ok(turn)
    }

    /// The folders kept in step, the ones people look at first.
    fn folders(&self) -> anyhow::Result<Vec<FolderRow>> {
        let rows = db::all(
            self.st,
            "SELECT * FROM mail_folders WHERE account = ?",
            &[text(&self.a.id)],
        )
        .map_err(said)?;
        let mut out: Vec<FolderRow> = rows
            .iter()
            .map(|r| FolderRow {
                name: db::at(r, "name").to_str(),
                role: get_s(r, "role"),
                uid_validity: get_i(r, "uid_validity"),
                uid_next: get_i(r, "uid_next"),
                messages: get_i(r, "messages"),
                unseen: get_i(r, "unseen"),
                waiting: get_i(r, "waiting").unwrap_or(0),
                looked_all: fusion_reads::py::number(db::at(r, "looked_all")).unwrap_or(0.0),
            })
            .collect();
        let gmail = out.iter().any(|f| f.role.as_deref() == Some("all"));
        out.retain(|f| {
            if !self.a.whole {
                return self.watched(&f.name);
            }
            // (Gmail's Starred and Important are its other folders' messages again)
            f.role.as_deref() != Some("flagged")
                && !(gmail && f.name.starts_with('[') && f.name.ends_with("/Important"))
        });
        out.sort_by_key(|f| {
            let place = match f.role.as_deref() {
                Some("inbox") => 0,
                Some("sent") => 1,
                Some("drafts") => 2,
                Some("all") => 3,
                Some("archive") => 4,
                None => 5,
                _ => 6,
            };
            (place, f.name.clone())
        });
        Ok(out)
    }

    fn watched(&self, folder: &str) -> bool {
        let same = |f: &str| {
            f == folder || (f.eq_ignore_ascii_case("INBOX") && folder.eq_ignore_ascii_case("INBOX"))
        };
        same(&self.a.mailbox) || self.a.more_folders().iter().any(|f| same(f))
    }

    fn open(&mut self, there: &mut dyn Server, folder: &str) -> anyhow::Result<u32> {
        if let Some((f, v)) = &self.opened
            && f == folder
        {
            return Ok(*v);
        }
        self.opened = None;
        let o = there.open(folder)?;
        self.opened = Some((folder.to_string(), o.uid_validity));
        Ok(o.uid_validity)
    }

    // -------------------------------------------------------------------------------------------- telling

    /// Everything the person did, told to the server in the order it was done.
    pub(crate) fn tell(&mut self, there: &mut dyn Server) -> anyhow::Result<usize> {
        let mut told = 0;
        loop {
            let Some(op) = db::one(
                self.st,
                "SELECT o.*, i.message_id AS mid, i.path FROM mail_ops o LEFT JOIN mail_inbox i ON i.id = o.inbox_id \
                 WHERE o.account = ? AND o.doing = 0 ORDER BY o.id LIMIT 1",
                &[text(&self.a.id)],
            )
            .map_err(said)?
            else {
                break;
            };
            let id = db::at(&op, "id").clone();
            self.write(
                "UPDATE mail_ops SET doing = 1 WHERE id = ?",
                std::slice::from_ref(&id),
            )?;
            match self.one(there, &op) {
                Ok(()) => {
                    self.write("DELETE FROM mail_ops WHERE id = ?", &[id])?;
                    told += 1;
                }
                Err(e) if imap::is_dropped(&e) => {
                    self.write("UPDATE mail_ops SET doing = 0 WHERE id = ?", &[id])?;
                    return Err(e);
                }
                Err(e) => {
                    self.opened = None;
                    let tries = get_i(&op, "tries").unwrap_or(0) + 1;
                    fusion_reads::logs::warning(&format!(
                        "mail: {}: {} on the server: {e:#}",
                        self.a.label(),
                        db::at(&op, "what").to_str()
                    ));
                    if tries >= MOST_TRIES {
                        self.give_up(&op)?;
                    } else {
                        // (after the others, so one refusal holds nothing up; `doing` is set back at the next round)
                        self.write(
                            "UPDATE mail_ops SET tries = ?, error = ?, doing = 2 WHERE id = ?",
                            &[int(tries), text(&format!("{e:#}")), id],
                        )?;
                    }
                }
            }
        }
        self.write(
            "UPDATE mail_ops SET doing = 0 WHERE account = ? AND doing = 2",
            &[text(&self.a.id)],
        )?;
        Ok(told)
    }

    fn write(&self, sql: &str, args: &[Py]) -> anyhow::Result<()> {
        db::exec(self.st, sql, args)
            .and_then(|_| db::commit(self.st))
            .map_err(said)
    }

    /// The act forgotten: the next look puts the message back where the server has it.
    fn give_up(&self, op: &Dict) -> anyhow::Result<()> {
        let (id, folder) = (get_i(op, "inbox_id").unwrap_or(0), get_s(op, "target"));
        if db::at(op, "what").to_str() == "move"
            && let Some(f) = folder
        {
            self.write(
                "DELETE FROM mail_places WHERE inbox_id = ? AND account = ? AND folder = ? AND uid < 0",
                &[int(id), text(&self.a.id), text(&f)],
            )?;
        }
        self.write(
            "DELETE FROM mail_ops WHERE id = ?",
            &[db::at(op, "id").clone()],
        )?;
        self.write(
            "UPDATE mail_folders SET looked_all = 0 WHERE account = ? AND name = ?",
            &[text(&self.a.id), db::at(op, "folder").clone()],
        )?;
        changed(self.api, &self.a.id);
        Ok(())
    }

    fn one(&mut self, there: &mut dyn Server, op: &Dict) -> anyhow::Result<()> {
        let (what, folder) = (db::at(op, "what").to_str(), db::at(op, "folder").to_str());
        if what == "append" {
            let raw = fusion_crypt::door::read(db::at(op, "path").to_str())?;
            return there.keep(&folder, &raw);
        }
        let validity = self.open(there, &folder)?;
        let known = match (get_i(op, "uid_validity"), get_i(op, "uid")) {
            (Some(v), Some(u)) if v == i64::from(validity) => u32::try_from(u).ok(),
            _ => None,
        };
        let uid = match known {
            Some(u) => Some(u),
            None => {
                let mid = if what == "delete" {
                    get_s(op, "target")
                } else {
                    get_s(op, "mid")
                };
                match mid {
                    Some(m) => there.find(&m)?,
                    None => None,
                }
            }
        };
        // (no longer there: someone else did it)
        let Some(uid) = uid else { return Ok(()) };
        match what.as_str() {
            "read" => there.mark(uid, "\\Seen", true),
            "unread" => there.mark(uid, "\\Seen", false),
            "star" => there.mark(uid, "\\Flagged", true),
            "unstar" => there.mark(uid, "\\Flagged", false),
            "delete" => there.remove(uid),
            "move" => match get_s(op, "target") {
                Some(to) => there.put_in(uid, &to),
                None => Ok(()),
            },
            _ => Ok(()),
        }
    }

    // -------------------------------------------------------------------------------------------- looking

    /// One folder brought in step.
    fn folder(&mut self, there: &mut dyn Server, f: &FolderRow) -> anyhow::Result<Turn> {
        // (a folder that's open can't be asked how it stands on some servers: it's opened again, which says)
        let full = now() - f.looked_all > WHOLE_LOOK;
        let o = there.look(&f.name)?;
        let same = f.uid_validity == Some(o.uid_validity.into())
            && f.uid_next == o.uid_next.map(i64::from)
            && f.messages == Some(o.messages.into())
            && f.unseen == o.unseen.map(i64::from)
            && o.unseen.is_some();
        let settled = self.settled(&f.name)?;
        if same && !full && f.waiting == 0 && settled.is_empty() {
            return Ok(Turn::Done);
        }
        self.opened = None;
        let validity = self.open(there, &f.name)?;
        let first = match o.uid_next {
            Some(n) if !full && o.messages > RECENT => n.saturating_sub(RECENT).max(1),
            _ => 1,
        };
        let mut marks: Vec<Seen> = if o.messages == 0 {
            Vec::new()
        } else {
            there.marks(first)?
        };
        marks.retain(|m| !m.deleted);
        let (new, moved) = self.in_step(f, validity, first, &marks)?;
        let at = self.watcher_at(&f.name, validity).unwrap_or(0);
        let held = self.watched(&f.name) && new.iter().any(|m| m.uid > at);
        let (left, busy) = self.bring(there, f, validity, new)?;
        let left_since = left == 0 && !busy && !held && self.not_there(&f.name, &settled)?;
        db::exec(
            self.st,
            "UPDATE mail_folders SET uid_validity = ?, uid_next = ?, messages = ?, unseen = ?, waiting = ?, \
             looked = ?, looked_all = CASE WHEN ? THEN ? ELSE looked_all END WHERE account = ? AND name = ?",
            &[
                int(validity),
                o.uid_next.map_or(Py::None, int),
                int(o.messages),
                o.unseen.map_or(Py::None, int),
                int(i64::try_from(left).unwrap_or(0)),
                Py::Float(now()),
                int(i64::from(first == 1)),
                Py::Float(now()),
                text(&self.a.id),
                text(&f.name),
            ],
        )
        .and_then(|_| db::commit(self.st))
        .map_err(said)?;
        if moved || left_since || left < f.waiting.max(0) as usize || (f.waiting == 0 && !same) {
            changed(self.api, &self.a.id);
            // (who they write to is known once what they sent is here: judged again by it)
            if f.role.as_deref() == Some("sent")
                && left == 0
                && (f.uid_validity.is_none() || f.waiting > 0)
            {
                crate::important::judge_again(self.api, self.st).map_err(said)?;
            }
            crate::important::look_back(self.api);
        }
        Ok(match (busy, left) {
            (true, _) => Turn::Busy,
            (false, 0) => Turn::Done,
            _ => Turn::More,
        })
    }

    /// The messages put in this folder here whose move the server has done, and that haven't been seen there yet.
    fn settled(&self, folder: &str) -> anyhow::Result<Vec<i64>> {
        Ok(db::all(
            self.st,
            "SELECT inbox_id FROM mail_places p WHERE account = ? AND folder = ? AND uid < 0 AND inbox_id IS NOT NULL \
             AND NOT EXISTS (SELECT 1 FROM mail_ops o WHERE o.inbox_id = p.inbox_id)",
            &[text(&self.a.id), text(folder)],
        )
        .map_err(said)?
        .iter()
        .filter_map(|r| get_i(r, "inbox_id"))
        .collect())
    }

    /// Those of them the folder didn't have when all of it was looked at: another app took them away in between.
    /// Whether there were any.
    fn not_there(&self, folder: &str, settled: &[i64]) -> anyhow::Result<bool> {
        let mut any = false;
        for id in settled {
            let out = db::exec(
                self.st,
                "DELETE FROM mail_places WHERE account = ? AND folder = ? AND inbox_id = ? AND uid < 0",
                &[text(&self.a.id), text(folder), int(*id)],
            )
            .map_err(said)?;
            if out.rowcount > 0 {
                any = true;
                db::exec(
                    self.st,
                    "UPDATE mail_inbox SET gone = ? WHERE id = ? AND NOT EXISTS \
                     (SELECT 1 FROM mail_places WHERE inbox_id = ?)",
                    &[Py::Float(now()), int(*id), int(*id)],
                )
                .map_err(said)?;
            }
        }
        db::commit(self.st).map_err(said)?;
        Ok(any)
    }

    /// The marks taken over, and what left the folder; the uids that aren't known here, and whether anything changed.
    fn in_step(
        &self,
        f: &FolderRow,
        validity: u32,
        first: u32,
        marks: &[Seen],
    ) -> anyhow::Result<(Vec<Seen>, bool)> {
        let here = [text(&self.a.id), text(&f.name)];
        let mut moved = db::exec(
            self.st,
            "DELETE FROM mail_places WHERE account = ? AND folder = ? AND uid > 0 AND uid_validity <> ?",
            &[here[0].clone(), here[1].clone(), int(validity)],
        )
        .map_err(said)?
        .rowcount
            > 0;
        let rows = db::all(
            self.st,
            "SELECT p.uid, p.inbox_id, i.seen, i.starred, \
             (SELECT COUNT(*) FROM mail_places q WHERE q.inbox_id = p.inbox_id) AS places, \
             (SELECT group_concat(what) FROM mail_ops o WHERE o.inbox_id = p.inbox_id) AS doing \
             FROM mail_places p LEFT JOIN mail_inbox i ON i.id = p.inbox_id \
             WHERE p.account = ? AND p.folder = ? AND p.uid >= ?",
            &[here[0].clone(), here[1].clone(), int(first)],
        )
        .map_err(said)?;
        let on_server: HashMap<u32, &Seen> = marks.iter().map(|m| (m.uid, m)).collect();
        let mut known: HashSet<u32> = HashSet::new();
        for r in &rows {
            let Some(uid) = get_i(r, "uid").and_then(|u| u32::try_from(u).ok()) else {
                continue;
            };
            let id = get_i(r, "inbox_id");
            let Some(m) = on_server.get(&uid) else {
                db::exec(
                    self.st,
                    "DELETE FROM mail_places WHERE account = ? AND folder = ? AND uid_validity = ? AND uid = ?",
                    &[here[0].clone(), here[1].clone(), int(validity), int(uid)],
                )
                .map_err(said)?;
                if let Some(id) = id
                    && self.a.whole
                {
                    // (nowhere on the server now; the folder it went to brings it back when it's looked at)
                    db::exec(
                        self.st,
                        "UPDATE mail_inbox SET gone = ? WHERE id = ? AND NOT EXISTS \
                         (SELECT 1 FROM mail_places WHERE inbox_id = ?)",
                        &[Py::Float(now()), int(id), int(id)],
                    )
                    .map_err(said)?;
                }
                moved = true;
                continue;
            };
            known.insert(uid);
            let Some(id) = id else { continue };
            let doing = get_s(r, "doing").unwrap_or_default();
            let (read, star) = (get_i(r, "seen") != Some(0), get_i(r, "starred") == Some(1));
            if (read, star) == (m.read, m.starred) || !self.speaks_for(id, &f.name, r)? {
                continue;
            }
            for (column, was, is, word) in [
                ("seen", read, m.read, "read"),
                ("starred", star, m.starred, "star"),
            ] {
                // (what the person did just now, and the server doesn't know yet, stays)
                if was != is && !doing.split(',').any(|d| d.ends_with(word)) {
                    db::exec(
                        self.st,
                        &format!("UPDATE mail_inbox SET {column} = ? WHERE id = ?"),
                        &[int(i64::from(is)), int(id)],
                    )
                    .map_err(said)?;
                    moved = true;
                }
            }
        }
        db::commit(self.st).map_err(said)?;
        let mut new: Vec<Seen> = marks
            .iter()
            .filter(|m| !known.contains(&m.uid))
            .copied()
            .collect();
        new.sort_by_key(|m| std::cmp::Reverse(m.uid));
        Ok((new, moved))
    }

    /// A message that's in two folders as two copies has two sets of marks: the first folder's count.
    fn speaks_for(&self, id: i64, folder: &str, r: &Dict) -> anyhow::Result<bool> {
        if get_i(r, "places").unwrap_or(1) < 2 {
            return Ok(true);
        }
        let first = db::one(
            self.st,
            "SELECT p.folder FROM mail_places p LEFT JOIN mail_folders f ON f.account = p.account \
             AND f.name = p.folder WHERE p.inbox_id = ? AND p.account = ? AND p.uid > 0 \
             ORDER BY COALESCE(f.role, '') = 'inbox' DESC, p.folder LIMIT 1",
            &[int(id), text(&self.a.id)],
        )
        .map_err(said)?;
        Ok(first.is_some_and(|x| db::at(&x, "folder").to_str() == folder))
    }

    /// Where the folder's messages and state are kept.
    fn dir(&self, folder: &str) -> PathBuf {
        if folder == self.a.mailbox {
            self.a.dir(self.home)
        } else {
            self.a.folder_dir(self.home, folder)
        }
    }

    /// The last message the watcher saw in a folder it watches: what's newer is its to take. None: it hasn't looked
    /// yet.
    fn watcher_at(&self, folder: &str, validity: u32) -> Option<u32> {
        let state = imap::WatchState::load(&self.dir(folder).join("state.json")).ok()??;
        (state.uid_validity == validity).then_some(state.last_uid)
    }

    /// Messages that aren't known here brought in: how many are left for another turn, and whether this has to wait.
    fn bring(
        &mut self,
        there: &mut dyn Server,
        f: &FolderRow,
        validity: u32,
        mut new: Vec<Seen>,
    ) -> anyhow::Result<(usize, bool)> {
        if self.watched(&f.name) {
            let at = self.watcher_at(&f.name, validity).unwrap_or(0);
            new.retain(|m| m.uid <= at);
        }
        let whole = self.a.whole && self.a.search.as_deref().is_none_or(|s| s.trim().is_empty());
        // (without the whole mailbox, only the folders watched are here: their older mail isn't asked for)
        if new.is_empty() || !whole {
            return Ok((0, false));
        }
        let turn = pass_or_wait(&self.a.id);
        let mut done = 0;
        for some in new.chunks(AT_ONCE) {
            if done >= A_TURN || self.stop.load(Ordering::SeqCst) {
                return Ok((new.len() - done, false));
            }
            if fusion_reads::budget::check_api(self.api, 0).is_err()
                || !fusion_reads::rest::wait(&|| self.stop.load(Ordering::SeqCst))
            {
                // (no room, or stopped: the rest waits)
                return Ok((new.len() - done, true));
            }
            let Ok(_turn) = turn.try_lock() else {
                return Ok((new.len() - done, true));
            };
            let uids: Vec<u32> = some.iter().map(|m| m.uid).collect();
            let heads = there.heads(&uids)?;
            for m in some {
                if let Some(h) = heads.iter().find(|h| h.uid == m.uid) {
                    self.take(there, f, validity, m, h)?;
                }
                done += 1;
            }
            drop(_turn);
            // (what the person does meanwhile is told at once)
            if self.tell(there)? > 0 || self.opened.is_none() {
                self.open(there, &f.name)?;
            }
        }
        Ok((0, false))
    }

    fn take(
        &self,
        there: &mut dyn Server,
        f: &FolderRow,
        validity: u32,
        m: &Seen,
        h: &imap::Head,
    ) -> anyhow::Result<()> {
        let a = self.a;
        let place = |id: i64| {
            boxes::place(self.st, id, &a.id, &f.name, validity, m.uid)
                .and_then(|()| db::commit(self.st))
                .map_err(said)
        };
        let leave = || {
            boxes::leave_there(self.st, &a.id, &f.name, validity, m.uid)
                .and_then(|()| db::commit(self.st))
                .map_err(said)
        };
        let head = parse::parse(&h.headers).ok();
        if let Some(mid) = head.as_ref().and_then(|e| e.message_id.as_deref())
            && self.leaving(&f.name, mid)?
        {
            return Ok(());
        }
        if let Some(e) = &head
            && let Some(id) = inbox::elsewhere(self.st, "", e).map_err(said)?
        {
            place(id)?;
            return self.marks_of_new(id, &f.name, m);
        }
        let most = a.max_message_mb.saturating_mul(1 << 20);
        if h.size > most {
            return leave();
        }
        let Some(raw) = there.message(m.uid)? else {
            return Ok(());
        };
        let opts = a.options(self.home).map_err(anyhow::Error::msg)?;
        let sent = matches!(f.role.as_deref(), Some("sent" | "drafts"));
        if raw.len() as u64 > most || (!sent && opts.senders.check(&raw).is_err()) {
            return leave();
        }
        let stem = message_stem(&f.name, validity, m.uid);
        let path = self.dir(&f.name).join("spool").join(format!("{stem}.eml"));
        imap::write_atomic(&path, &raw)?;
        let msg = SpooledMessage {
            mailbox: f.name.clone(),
            uid_validity: validity,
            uid: m.uid,
            stem,
            path,
            size: raw.len() as u64,
        };
        let id = keep(self.api, self.st, a, &msg, &raw, f.role.as_deref())?;
        self.marks_of_new(id, &f.name, m)
    }

    fn marks_of_new(&self, id: i64, folder: &str, m: &Seen) -> anyhow::Result<()> {
        let r = db::one(
            self.st,
            "SELECT (SELECT COUNT(*) FROM mail_places WHERE inbox_id = ?1) AS places, \
             (SELECT COUNT(*) FROM mail_ops WHERE inbox_id = ?1 AND what IN ('read', 'unread', 'star', 'unstar')) \
             AS doing",
            &[int(id)],
        )
        .map_err(said)?
        .unwrap_or_default();
        if get_i(&r, "doing").unwrap_or(0) > 0 || !self.speaks_for(id, folder, &r)? {
            return Ok(());
        }
        self.write(
            "UPDATE mail_inbox SET seen = ?, starred = ? WHERE id = ?",
            &[int(i64::from(m.read)), int(i64::from(m.starred)), int(id)],
        )
    }

    /// Whether the person moved or deleted this one out of the folder, and the server doesn't know yet.
    fn leaving(&self, folder: &str, message_id: &str) -> anyhow::Result<bool> {
        Ok(db::one(
            self.st,
            "SELECT 1 FROM mail_ops o LEFT JOIN mail_inbox i ON i.id = o.inbox_id WHERE o.account = ?1 \
             AND o.folder = ?2 AND ((o.what = 'move' AND i.message_id = ?3) OR (o.what = 'delete' AND o.target = ?3))",
            &[text(&self.a.id), text(folder), text(message_id)],
        )
        .map_err(said)?
        .is_some())
    }
}

fn pass_or_wait(id: &str) -> Arc<Mutex<()>> {
    watch::pass_lock(id)
}

/// A message brought from a folder kept: its row. The rules judge it as they judge new mail, but spam, the bin and
/// drafts never go to the library, and nothing old asks to be reviewed.
fn keep(
    api: &Arc<Api>,
    st: &Store,
    a: &Account,
    m: &SpooledMessage,
    raw: &[u8],
    role: Option<&str>,
) -> anyhow::Result<i64> {
    let email = parse::parse(raw).ok();
    let known = relevance::Known::cached(st).map_err(said)?;
    let aside = matches!(role, Some("junk" | "trash" | "drafts"));
    let verdict = match &email {
        Some(_) if aside => relevance::Verdict {
            relevant: false,
            reasons: vec!["it's in spam, the bin or your drafts".into()],
        },
        Some(e) => relevance::judge(e, &known, &a.user),
        None => relevance::Verdict {
            relevant: false,
            reasons: vec!["it can't be read as an email".into()],
        },
    };
    let url = watch::url_of(a, m);
    let into_library = !aside && (verdict.relevant || a.filter == settings::FILTER_ALL);
    let rid = if into_library {
        Some(watch::catalogue_file(api, a, &m.path, &url).map_err(anyhow::Error::msg)?)
    } else {
        None
    };
    let id = inbox::record(
        st,
        &inbox::Row {
            account: &a.id,
            path: &m.path.to_string_lossy(),
            url: Some(&url),
            size: i64::try_from(m.size).ok(),
            email: email.as_ref(),
            verdict: &verdict,
            resource_id: rid,
        },
    )
    .map_err(said)?;
    match rid {
        Some(r) => api.publish(&dict([
            ("type", s("resource.added")),
            ("resource_id", int(r)),
        ])),
        None => inbox::leave_out(st, id, true)
            .and_then(|()| db::commit(st))
            .map_err(said)?,
    }
    Ok(id)
}
