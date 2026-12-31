//! Backups in restic's format (ADR-164): each place holds `<place>/<machine>/repository/`, an ordinary restic repository
//! (version 2), written and read by rustic_core, a library in this program. restic itself opens it too, with the
//! recovery key, the passphrase or `fusion backup password`, so a backup never depends on Fusion being here.
//!
//! - **Only what changed is sent.** A file whose size and times are as they were isn't read; what's read is cut where its
//!   contents say, so the same bytes are stored once, and packed into files of 32 MB and up (a cloud drive takes a few
//!   files a second, whatever their size).
//! - **Stopped is not lost.** A lot to send goes in parts, newest recordings last but the catalogue, settings and small
//!   files first; each part ends in a backup of everything sent so far (tagged `partial`), which the next one starts
//!   from. The finished backup replaces them.
//! - **Checked.** Each backup is read back in part; [`verify`] goes round all of it over time, and puts some files back
//!   to a scratch folder to see that they come back. What's damaged at the place is moved aside there (never deleted),
//!   and the next backup sends it again.
//! - **Files that aren't here now** (a drive that's unplugged, one that can't be read) stay in the backup as they were
//!   the last time, as long as the catalogue has them.
//!
//! In a backup, files are where they are on the computer (`/Users/me/a.wav`; `C:\a.wav` as `/C/a.wav`), and what Fusion
//! keeps is in `/fusion-backup`: `catalogue/`, `settings/`, `email/`, and `files.jsonl`, saying which file is what.

use std::cmp::Ordering as Order;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use bytes::Bytes;
use fusion_catalogue::clock;
use fusion_config::{PyError, Result};
use fusion_crypt::door;
use fusion_reads::py::{dict, float, get_or_none as at, int, list, number, py_int, s, set};
use fusion_reads::storage as ST;
use pycompat::{Dict, Py};
use rusqlite::Connection;
use rustic_core::jiff::{Timestamp, ZonedDateTime, tz::TimeZone};
use rustic_core::repofile::{MasterKey, Metadata, Node, NodeType, SnapshotFile, SnapshotId};
use rustic_core::{
    BackupOptions, BytesList, CheckOptions, ConfigOptions, Credentials, ErrorKind, FileType, Id,
    IndexedTree, KeyOptions, LsOptions, OpenStatus, ParentOptions, PruneOptions, ReadBackend,
    ReadSource, ReadSourceEntry, ReadSourceOpen, ReadSubsetOption, RepairIndexOptions, Repository,
    RepositoryBackends, RepositoryOptions, RusticError, RusticResult, SnapshotOptions,
    WriteBackend,
};
use sha2::{Digest as _, Sha256};

use crate::backup::{self as BK, Log, PlaceKey, Progress, Restore, Target, err, text_of};
use crate::offsite::{self, Here};

/// The repository's folder in a computer's folder at a place.
pub const DIR: &str = "repository";
/// What Fusion keeps, in a backup.
const TOP: &str = "fusion-backup";
const FILES: &str = "files.jsonl";
/// What the keys are made for ([`BK::Keys::of`]).
pub const PURPOSE: &str = "restic repository";
const FULL: &str = "fusion";
const PARTIAL: &str = "partial";
/// More than this to send goes in parts.
const PART: u64 = 1_000_000_000;
/// A part is about this long at the speed the last one went.
const PART_SECS: f64 = 1800.0;
/// The catalogue copied again when a long backup's copy is this old.
const STALE: f64 = 12.0 * 3600.0;
/// Left free on a disk here.
const SPARE: u64 = 1 << 30;
/// Read back after each backup.
const SAMPLE: u64 = 128_000_000;
/// The most one scheduled check reads, at a remote and here.
const CHECK_REMOTE: u64 = 10_000_000_000;
const CHECK_HERE: u64 = 200_000_000_000;
/// The most put back to try it.
const TRY_BYTES: u64 = 1_000_000_000;
/// Packs on their way to a remote at once: a cloud drive takes a while to answer for each, and the line stood idle
/// meanwhile. (Each is in memory until it's there, 30 to 60 MB.)
const AT_ONCE: usize = 4;
const GC_EVERY: f64 = 7.0 * 86400.0;

static QUITTING: AtomicBool = AtomicBool::new(false);

/// Fusion quits: a backup under way ends, and goes on when Fusion next starts.
pub fn quit() {
    QUITTING.store(true, Ordering::SeqCst);
    ST::stop_running("backup");
}

/// Whether to stop now (a job cancelled).
pub type Stop<'a> = &'a (dyn Fn() -> bool + Sync);

fn os(e: &std::io::Error, p: &Path) -> PyError {
    err(format!("{}: {e}", p.display()))
}

fn n64(n: usize) -> i64 {
    i64::try_from(n).unwrap_or(i64::MAX)
}

fn i(n: u64) -> Py {
    int(i64::try_from(n).unwrap_or(i64::MAX))
}

/// `1.4 GB`, for a message.
pub fn size_text(n: u64) -> String {
    #[expect(clippy::cast_precision_loss, reason = "shown to one decimal")]
    let x = n as f64;
    match n {
        1_000_000_000_000.. => format!("{:.1} TB", x / 1e12),
        1_000_000_000.. => format!("{:.1} GB", x / 1e9),
        1_000_000.. => format!("{:.0} MB", x / 1e6),
        _ => format!("{:.0} KB", (x / 1e3).ceil()),
    }
}

// ------------------------------------------------------------------------- the place

/// What everything read from and written to a place goes through: it counts, stops when asked, and doesn't fill the
/// disk it's on.
#[derive(Debug)]
struct Gate {
    inner: Arc<dyn WriteBackend>,
    stop: AtomicBool,
    /// Something couldn't be written, after trying again: the rest isn't tried (each would take as long to fail).
    broken: Arc<AtomicBool>,
    sent: Arc<AtomicU64>,
    /// Packs on their way, for a remote.
    flight: Arc<Flight>,
    /// The packs whose contents a check read back.
    packs_read: Mutex<HashSet<Id>>,
    /// The folder, when it's on a disk here.
    here: Option<PathBuf>,
    /// What Fusion does by itself stands still here while Fusion is paused.
    work: Option<Work>,
}

/// Work Fusion does by itself, which a pause holds (None: the person asked for it).
pub type Work = Arc<fusion_reads::rest::Work>;

/// Who a backup or a check is for: how it's told to stop, and the work a pause holds.
#[derive(Clone, Default)]
pub struct For<'a> {
    pub stop: Option<Stop<'a>>,
    pub work: Option<Work>,
}

impl Gate {
    fn pass(&self) -> RusticResult<()> {
        let stop = || self.stop.load(Ordering::Relaxed);
        if self.work.as_ref().is_some_and(|w| !w.hold_unless(&stop)) || stop() {
            return Err(stopped());
        }
        Ok(())
    }

    /// Waits until no more than `most` packs are on their way. An error when one of them didn't get there.
    fn landed(&self, most: usize) -> RusticResult<()> {
        self.wait(|a| a.failed.is_some() || a.ids.len() <= most)?;
        match &self.flight.air().failed {
            Some(why) => Err(RusticError::new(ErrorKind::Backend, why.clone())),
            None => Ok(()),
        }
    }

    /// Waits for one pack, if it's on its way.
    fn landed_one(&self, tpe: FileType, id: &Id) -> RusticResult<()> {
        if tpe == FileType::Pack {
            self.wait(|a| !a.ids.contains(id))?;
        }
        Ok(())
    }

    fn wait(&self, enough: impl Fn(&Air) -> bool) -> RusticResult<()> {
        let mut air = self.flight.air();
        loop {
            if enough(&air) {
                return Ok(());
            }
            if self.stop.load(Ordering::Relaxed) {
                return Err(stopped());
            }
            air = self
                .flight
                .landed
                .wait_timeout(air, Duration::from_millis(300))
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    /// Sends a pack while the next one is made. Whether it got there is known at the next write: what says that a pack
    /// is there (the index, a backup) is written only once all of them are.
    fn send(&self, id: &Id, cacheable: bool, content: BytesList) -> RusticResult<()> {
        self.landed(AT_ONCE - 1)?;
        self.flight.air().ids.insert(*id);
        // (made here, so that a thread that can't be started also counts as one that failed)
        let landing = Landing {
            flight: self.flight.clone(),
            broken: self.broken.clone(),
            id: *id,
            failed: Some("a part of the backup couldn't be sent".into()),
        };
        let (inner, sent) = (self.inner.clone(), self.sent.clone());
        let n = content.size() as u64;
        let go = move || {
            let done = inner.write_bytes(FileType::Pack, &landing.id, cacheable, content);
            if done.is_ok() {
                sent.fetch_add(n, Ordering::Relaxed);
            }
            landing.ended(done);
        };
        std::thread::Builder::new()
            .name("backup-send".into())
            .spawn(go)
            .map_err(|e| {
                RusticError::with_source(ErrorKind::Backend, "couldn't start sending", e)
            })?;
        Ok(())
    }
}

/// The packs on their way to a remote.
#[derive(Debug, Default)]
struct Flight {
    air: Mutex<Air>,
    landed: Condvar,
}

#[derive(Debug, Default)]
struct Air {
    ids: HashSet<Id>,
    /// Why the first that didn't get there didn't.
    failed: Option<String>,
}

impl Flight {
    fn air(&self) -> MutexGuard<'_, Air> {
        self.air.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// One pack's end, however it ends.
struct Landing {
    flight: Arc<Flight>,
    broken: Arc<AtomicBool>,
    id: Id,
    failed: Option<String>,
}

impl Landing {
    fn ended(mut self, how: RusticResult<()>) {
        self.failed = how.err().map(|e| e.display_log());
    }
}

impl Drop for Landing {
    fn drop(&mut self) {
        let mut air = self.flight.air();
        air.ids.remove(&self.id);
        if let Some(why) = self.failed.take() {
            self.broken.store(true, Ordering::Relaxed);
            air.failed.get_or_insert(why);
        }
        drop(air);
        self.flight.landed.notify_all();
    }
}

fn stopped() -> Box<RusticError> {
    RusticError::new(ErrorKind::Backend, "stopped")
}

impl Gate {
    fn read_back(&self) -> MutexGuard<'_, HashSet<Id>> {
        self.packs_read
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

impl ReadBackend for Gate {
    fn location(&self) -> String {
        self.inner.location()
    }
    fn list_with_size(&self, tpe: FileType) -> RusticResult<Vec<(Id, u32)>> {
        self.wait(|a| a.ids.is_empty())?;
        self.inner.list_with_size(tpe)
    }
    fn read_full(&self, tpe: FileType, id: &Id) -> RusticResult<Bytes> {
        self.pass()?;
        self.landed_one(tpe, id)?;
        self.inner.read_full(tpe, id)
    }
    fn read_partial(
        &self,
        tpe: FileType,
        id: &Id,
        cacheable: bool,
        offset: u32,
        length: u32,
    ) -> RusticResult<Bytes> {
        self.pass()?;
        self.landed_one(tpe, id)?;
        // (a check reads a pack's contents piece by piece; the folders' packs may come from the cache)
        if tpe == FileType::Pack && !cacheable {
            self.read_back().insert(*id);
        }
        self.inner.read_partial(tpe, id, cacheable, offset, length)
    }
    fn warmup_path(&self, tpe: FileType, id: &Id) -> String {
        self.inner.warmup_path(tpe, id)
    }
}

impl WriteBackend for Gate {
    fn create(&self) -> RusticResult<()> {
        self.inner.create()
    }
    fn write_bytes(
        &self,
        tpe: FileType,
        id: &Id,
        cacheable: bool,
        content: BytesList,
    ) -> RusticResult<()> {
        self.pass()?;
        if self.here.is_none() && tpe == FileType::Pack {
            return self.send(id, cacheable, content);
        }
        self.landed(0)?;
        if self.broken.load(Ordering::Relaxed) {
            return Err(RusticError::new(ErrorKind::Backend, "nothing gets through"));
        }
        let n = content.size() as u64;
        if let Some(d) = &self.here
            && ST::disk_free(d).is_some_and(|free| free < n + SPARE)
        {
            return Err(RusticError::new(ErrorKind::InputOutput, "disk nearly full"));
        }
        self.inner
            .write_bytes(tpe, id, cacheable, content)
            .inspect_err(|_| self.broken.store(true, Ordering::Relaxed))?;
        self.sent.fetch_add(n, Ordering::Relaxed);
        Ok(())
    }
    fn remove(&self, tpe: FileType, id: &Id, cacheable: bool) -> RusticResult<()> {
        self.wait(|a| a.ids.is_empty())?;
        self.inner.remove(tpe, id, cacheable)
    }
}

/// A repository in memory: only to make key files in ([`key_file`]).
#[derive(Debug, Default)]
struct Memory(Mutex<Vec<(FileType, Id, Bytes)>>);

impl Memory {
    fn all(&self) -> std::sync::MutexGuard<'_, Vec<(FileType, Id, Bytes)>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl ReadBackend for Memory {
    fn location(&self) -> String {
        "memory".into()
    }
    fn list_with_size(&self, tpe: FileType) -> RusticResult<Vec<(Id, u32)>> {
        Ok(self
            .all()
            .iter()
            .filter(|x| x.0 == tpe)
            .map(|x| (x.1, u32::try_from(x.2.len()).unwrap_or(u32::MAX)))
            .collect())
    }
    fn read_full(&self, tpe: FileType, id: &Id) -> RusticResult<Bytes> {
        self.all()
            .iter()
            .find(|x| x.0 == tpe && (tpe == FileType::Config || x.1 == *id))
            .map(|x| x.2.clone())
            .ok_or_else(|| RusticError::new(ErrorKind::Backend, "not there"))
    }
    fn read_partial(
        &self,
        tpe: FileType,
        id: &Id,
        _cacheable: bool,
        offset: u32,
        length: u32,
    ) -> RusticResult<Bytes> {
        let all = self.read_full(tpe, id)?;
        let from = usize::try_from(offset).unwrap_or(usize::MAX);
        let to = from.saturating_add(usize::try_from(length).unwrap_or(usize::MAX));
        if to > all.len() {
            return Err(RusticError::new(ErrorKind::Backend, "too short"));
        }
        Ok(all.slice(from..to))
    }
    fn warmup_path(&self, _tpe: FileType, _id: &Id) -> String {
        String::new()
    }
}

impl WriteBackend for Memory {
    fn write_bytes(
        &self,
        tpe: FileType,
        id: &Id,
        _cacheable: bool,
        content: BytesList,
    ) -> RusticResult<()> {
        let whole: Vec<u8> = content.into_vec().concat();
        self.all().push((tpe, *id, whole.into()));
        Ok(())
    }
    fn remove(&self, tpe: FileType, id: &Id, _cacheable: bool) -> RusticResult<()> {
        self.all().retain(|x| !(x.0 == tpe && x.1 == *id));
        Ok(())
    }
}

/// The repository's own key, made from the backups' key.
pub(crate) fn master_key(master: &[u8], key_id: &str) -> MasterKey {
    let keys = BK::Keys::of(master, key_id, PURPOSE);
    let (enc, ids) = keys.raw();
    let mut k = MasterKey {
        encrypt: enc.to_vec(),
        ..MasterKey::default()
    };
    k.mac.k = ids[..16].to_vec();
    k.mac.r = ids[16..].to_vec();
    k
}

/// The password that always opens the repository in restic itself, made from the backups' key.
pub fn password(master: &[u8], key_id: &str) -> String {
    BK::hex(BK::Keys::of(master, key_id, "restic password").secret())
}

/// A key file that opens the repository with this password: `{who, id, file}`. It's made without the place, so the
/// recovery key and the passphrase open the repository in restic though Fusion keeps neither.
pub fn key_file(master: &[u8], key_id: &str, password: &str, who: &str) -> Result<Py> {
    let bad = |e: Box<RusticError>| err(format!("a key for the backups: {e}"));
    let mem = Arc::new(Memory::default());
    let repo = Repository::new(
        &RepositoryOptions::default().no_cache(true),
        &RepositoryBackends::new(mem.clone(), None),
    )
    .and_then(|r| {
        r.init(
            &Credentials::Masterkey(master_key(master, key_id)),
            &KeyOptions::default(),
            &ConfigOptions::default(),
        )
    })
    .map_err(bad)?;
    let opts = KeyOptions::default()
        .hostname("fusion".to_string())
        .username(who.to_string());
    let id = repo.add_key(password, &opts).map_err(bad)?;
    let id = id.into_inner();
    let file = mem.read_full(FileType::Key, &id).map_err(bad)?;
    Ok(dict([
        ("who", s(who)),
        ("id", s(id.to_hex().as_str())),
        ("file", s(String::from_utf8_lossy(&file).into_owned())),
    ]))
}

/// A computer's repository at a place, reached.
struct Place<'a> {
    t: &'a Target<'a>,
    folder: String,
    gate: Arc<Gate>,
    served: Option<ST::ServedRestic>,
    cache: Option<PathBuf>,
    tally: Arc<Tally>,
}

fn target_name<'a>(t: &'a Target) -> &'a str {
    &t.where_
}

impl<'a> Place<'a> {
    fn reach(h: &Here, t: &'a Target<'a>, folder: &str, work: Option<Work>) -> Result<Place<'a>> {
        let where_ = t.at(&format!("{folder}/{DIR}"));
        let (inner, served, cache): (Arc<dyn WriteBackend>, _, _) = if t.remote {
            let c = ST::Ctx {
                cfg: &h.cfg,
                env: &h.env,
                home: &h.home,
            };
            let served = ST::serve_restic(&c, &where_, "backup")
                .map_err(|e| said(&e.message, target_name(t)))?;
            let opts = BTreeMap::from([("retry".to_string(), "4".to_string())]);
            let be = rustic_backend::RestBackend::new(&served.url, opts)
                .map_err(|e| err(format!("the backups at {}: {e}", t.at(folder))))?;
            (
                Arc::new(be),
                Some(served),
                Some(h.cache.join("backup").join("repositories")),
            )
        } else {
            let be = rustic_backend::LocalBackend::new(&where_, [])
                .map_err(|e| err(format!("the backups at {where_}: {e}")))?;
            (Arc::new(be), None, None)
        };
        Ok(Place {
            t,
            folder: folder.to_string(),
            gate: Arc::new(Gate {
                inner,
                stop: AtomicBool::new(false),
                broken: Arc::default(),
                work,
                sent: Arc::default(),
                flight: Arc::default(),
                packs_read: Mutex::default(),
                here: (!t.remote).then(|| PathBuf::from(&t.where_)),
            }),
            served,
            cache,
            tally: Arc::new(Tally::default()),
        })
    }

    /// What went wrong, in words: rclone's own when the place is a remote.
    fn say(&self, e: &RusticError) -> PyError {
        if self.gate.stop.load(Ordering::Relaxed) {
            return PyError::new(
                "Cancelled",
                "stopped: what was sent stays, the next goes on",
            );
        }
        let mut text = e.display_log();
        if let Some(why) = self.served.as_ref().and_then(|s| s.errors().pop()) {
            text = format!("{why} ({text})");
        }
        let there = &self.t.where_;
        if text.contains("disk nearly full") || no_room(&text) {
            return err(format!(
                "there's no room left at {there}: free some, or keep fewer backups there"
            ));
        }
        said(&text, there)
    }

    fn there(&self) -> Result<bool> {
        // (asked of the gate, not the repository: a place that can't be reached is an error, never "nothing there")
        self.t
            .read(&format!("{}/{DIR}/config", self.folder))
            .map(|c| c.is_some())
    }

    fn open(&self, key: &MasterKey) -> Result<Repository<OpenStatus>> {
        let mut opts = RepositoryOptions::default().no_cache(self.cache.is_none());
        if let Some(d) = &self.cache {
            std::fs::create_dir_all(d).map_err(|e| os(&e, d))?;
            opts = opts.cache_dir(d.clone());
        }
        let repo = Repository::new_with_progress(
            &opts,
            &RepositoryBackends::new(self.gate.clone(), None),
            Reports(self.tally.clone()),
        )
        .map_err(|e| self.say(&e))?;
        let cred = Credentials::Masterkey(key.clone());
        if self.there()? {
            return repo.open(&cred).map_err(|e| self.say(&e));
        }
        let size = |mib: u64| bytesize::ByteSize::mib(mib);
        let config = ConfigOptions::default()
            .set_version(2u32)
            .set_chunk_size(size(4))
            .set_chunk_min_size(size(1))
            .set_chunk_max_size(size(8));
        repo.init(&cred, &KeyOptions::default(), &config)
            .map_err(|e| self.say(&e))
    }

    /// The key files at the place are the ones there should be: ours, and the recovery key's and passphrase's.
    fn keys(&self, key: &PlaceKey, doc: &Py) -> Result<()> {
        let rel = format!("{}/{DIR}/keys", self.folder);
        let have = self.t.files(&rel)?;
        let mut want: Vec<Py> = match at(doc, "restic") {
            Py::List(v) => v.clone(),
            _ => Vec::new(),
        };
        let mut ours = false;
        let mut old = Vec::new();
        for id in &have {
            if want.iter().any(|w| text_of(w, "id") == *id) {
                continue;
            }
            let who = self
                .t
                .read(&format!("{rel}/{id}"))?
                .and_then(|b| String::from_utf8(b).ok())
                .and_then(|x| pycompat::json_loads(&x).ok())
                .map(|x| (text_of(&x, "hostname"), text_of(&x, "username")));
            match who {
                Some((host, who)) if host == "fusion" && who == "fusion" => ours = true,
                // (a passphrase or a recovery key that was changed; keys a person added with restic stay)
                Some((host, _)) if host == "fusion" => old.push(id.clone()),
                _ => {}
            }
        }
        if !ours {
            want.push(key_file(
                &key.master,
                &key.old.key_id,
                &password(&key.master, &key.old.key_id),
                "fusion",
            )?);
        }
        for w in &want {
            let id = text_of(w, "id");
            if !have.contains(&id) {
                self.t
                    .write(&format!("{rel}/{id}"), text_of(w, "file").as_bytes())?;
            }
        }
        self.t.delete(&rel, &old)
    }
}

/// An error at a place as a sentence; one that passes by itself is `Away`.
fn said(text: &str, there: &str) -> PyError {
    let why = plain(text);
    let kind = if why.ends_with("by itself later") || why.ends_with("by itself when it can") {
        "Away"
    } else {
        "BackupError"
    };
    PyError::new(kind, format!("{there}: {why}"))
}

fn no_room(text: &str) -> bool {
    let low = text.to_lowercase();
    [
        "no space left",
        "os error 28",
        "os error 112",
        "storagequotaexceeded",
        "insufficient storage",
        "not enough space",
        "quota exceeded",
    ]
    .iter()
    .any(|w| low.contains(w))
}

/// rclone's and the network's errors, as what to do where that's known.
fn plain(text: &str) -> String {
    let low = text.to_lowercase();
    if no_room(text) {
        return "there's no room left there: free some, or keep fewer backups there".into();
    }
    if low.contains("upload limit")
        || low.contains("userratelimitexceeded")
        || low.contains("dailylimitexceeded")
    {
        return "the cloud drive takes no more today. What was sent is kept, and the backup goes on by itself later"
            .into();
    }
    if low.contains("invalid_grant") || low.contains("token expired") || low.contains("401 unauth")
    {
        return "the sign-in to the cloud drive has ended: sign in again in Storage".into();
    }
    if low.contains("didn't find section") {
        return "that remote isn't set up here any more: add it again in Storage".into();
    }
    if low.contains("no such host")
        || low.contains("connection refused")
        || low.contains("network is unreachable")
        || low.contains("i/o timeout")
    {
        return "it can't be reached now. The backup goes on by itself when it can".into();
    }
    let t: String = text.chars().take(400).collect();
    t.trim().to_string()
}

// ------------------------------------------------------------------------- what goes in

/// Where a file's bytes come from.
#[derive(Debug, Clone)]
enum Src {
    File(PathBuf),
    /// A file of Fusion's own that may be locked: its contents go in. An email has what Fusion knows about it at its top
    /// (ADR-122).
    Ours(String, PathBuf),
}

/// One file for the backup, where it goes in it (`Users/me/a.wav`), and what it is.
#[derive(Debug, Clone)]
struct Item {
    key: String,
    kind: &'static str,
    path: Option<String>,
    src: Src,
    meta: Metadata,
}

/// A path as it is in a backup: `Users/me/a.wav`, `C/a.wav`.
fn key_of(path: &str) -> String {
    let p = if cfg!(windows) {
        let p = path.replace('\\', "/");
        let p = p.trim_start_matches("//?/").to_string();
        match p.split_once(":/") {
            Some((drive, rest)) if drive.len() == 1 => format!("{drive}/{rest}"),
            _ => p,
        }
    } else {
        path.to_string()
    };
    p.split('/')
        .filter(|x| !x.is_empty() && *x != ".")
        .collect::<Vec<_>>()
        .join("/")
}

/// The order a repository's folders are in: name by name, not letter by letter.
fn tree_order(a: &str, b: &str) -> Order {
    a.split('/').cmp(b.split('/'))
}

fn ts(ns: i128) -> Option<Timestamp> {
    Timestamp::from_nanosecond(ns).ok()
}

fn meta_of(p: &Path) -> std::io::Result<Metadata> {
    let m = std::fs::metadata(p)?;
    let mut out = Metadata {
        size: m.len(),
        ..Metadata::default()
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        let ns = |s: i64, n: i64| ts(i128::from(s) * 1_000_000_000 + i128::from(n));
        out.mode = Some(m.mode() & 0o7777);
        out.mtime = ns(m.mtime(), m.mtime_nsec());
        out.ctime = ns(m.ctime(), m.ctime_nsec());
        out.uid = Some(m.uid());
        out.gid = Some(m.gid());
        out.inode = m.ino();
        out.links = m.nlink();
    }
    #[cfg(not(unix))]
    {
        out.mode = Some(0o644);
        out.mtime = m
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .and_then(|d| ts(i128::try_from(d.as_nanos()).ok()?));
    }
    Ok(out)
}

/// What isn't kept of Fusion's home: what it downloads, what it can make again, what's only about this run, and what has
/// its own part of a backup (the catalogue, email, recordings). Everything else is, so what a new version of Fusion keeps
/// there is backed up without being listed here.
fn made_again(rel: &str) -> bool {
    const FOLDERS: [&str; 37] = [
        "models",
        "cache",
        "derived",
        "logs",
        "lancedb",
        "remote_cache",
        "vfs-cache",
        "runtimes",
        "tools",
        "python",
        "whisper.cpp",
        "audiosep",
        "node-builds",
        "webapp",
        "web",
        "refine",
        "sandbox-check",
        "exports",
        "sync",
        "marketplace/cache",
        "tune/speech/base",
        "tune/speech/trial",
        "functions/.layers",
        "before-updates",
        "archive-staging",
        // notes on their way in from another app: their export, not what came of it (ADR-176)
        "imports/in",
        "imports/work",
        "imports/apple-notes",
        BK::PENDING,
        // (files the catalogue has: they go in as recordings)
        "inbox",
        "added",
        "capture",
        "mail",
        // what you copied is never kept anywhere else (ADR-138)
        "clips",
        // a namespace is a home of its own, with its own backups (ADR-076)
        "spaces",
        // work kept for other machines, but for which task is where
        "sandbox-remote",
        "ask-sandbox",
    ];
    const FILES: [&str; 19] = [
        // (where this home is and was, on this computer: ADR-188)
        "place.json",
        "moving.json",
        "moved-to.json",
        "old-homes.json",
        // (which key this home's databases have is about this computer: ADR-150)
        "databases-locked.json",
        "databases-asked.json",
        "backup.db",
        "offsite.db",
        "monitor.db",
        "backup-key.json",
        "paused.json",
        "running.json",
        "state.json",
        "restore.json",
        "restored-from.json",
        "secret-store.json",
        "remote-app-sessions.json",
        "web.token",
        "config.tmp",
    ];
    let inside = |d: &str| rel.strip_prefix(d).is_some_and(|r| r.starts_with('/'));
    if inside("sandbox-remote/handed") {
        return false;
    }
    let name = rel.rsplit('/').next().unwrap_or(rel);
    FOLDERS.iter().any(|d| inside(d))
        || FILES.contains(&rel)
        || name.starts_with(".DS_Store")
        || name.contains(".before-restore-")
        || name.contains(".changing")
        || [
            ".readable",
            ".lock",
            ".tmp",
            ".partial",
            ".pid",
            ".sock",
            "-wal",
            "-shm",
            "-journal",
        ]
        .iter()
        .any(|e| name.ends_with(e))
}

/// Who this computer is to the others (its keys, the mesh it runs, the tasks it handed out). They go back to the
/// computer they came from, and to one that starts empty and takes its place; never to one in use, or two computers
/// would act as one.
fn identity(rel: &str) -> bool {
    rel.starts_with("sandbox-remote/")
        || [
            "node.key",
            "node-task-key.json",
            "node.env",
            "coordinator.json",
            "mesh.json",
            "mesh-ca.key",
            "mesh-host.key",
            "phones.json",
            "phones.key",
            "push.json",
            "push-key.json",
            "sandboxes.json",
            "pools-state.json",
            "remote-app.json",
            "sync.json",
            "sync-secret.json",
        ]
        .contains(&rel)
}

/// Whether nothing was kept on this computer yet: its catalogue has no recording and no document.
fn starts_empty(h: &Here) -> bool {
    let Some(db) = offsite::catalogue(h).filter(|d| d.is_file()) else {
        return true;
    };
    let Ok(c) = fusion_db::open_with_flags(&db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY) else {
        return false;
    };
    ["media", "resources"].iter().all(|t| {
        !matches!(
            c.query_row(&format!("SELECT 1 FROM {t} LIMIT 1"), [], |_| Ok(())),
            Ok(())
        )
    })
}

/// Everything the place takes: `now` is what's here, `away` what the catalogue has that isn't.
struct Found {
    now: Vec<Item>,
    away: Vec<(String, &'static str, String)>,
}

/// The files of Fusion's home that are kept. A folder that can't be read is said, and doesn't stop the rest.
fn home_files(home: &Path, log: Log) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut todo = vec![home.to_path_buf()];
    while let Some(d) = todo.pop() {
        let all = match std::fs::read_dir(&d) {
            Ok(all) => all,
            Err(e) => {
                log(&format!("backup: {} can't be read ({e})", d.display()));
                continue;
            }
        };
        for e in all.flatten() {
            let p = e.path();
            if !e.file_type().is_ok_and(|t| t.is_dir()) {
                out.push(p);
                continue;
            }
            let rel = p
                .strip_prefix(home)
                .map(|r| r.to_string_lossy().replace('\\', "/"))
                .unwrap_or_default();
            if rel == "sandbox-remote" || !made_again(&format!("{rel}/x")) {
                todo.push(p);
            }
        }
    }
    out.sort();
    out
}

/// The catalogue and Fusion's home as they are at this moment: databases, and the secrets the system keeps for Fusion,
/// copied to `work`; other files from where they are.
fn copies(h: &Here, contents: &[String], work: &Path, log: Log) -> Result<Vec<Item>> {
    let _ = std::fs::remove_dir_all(work);
    std::fs::create_dir_all(work).map_err(|e| os(&e, work))?;
    let has = |k: &str| contents.iter().any(|c| c == k);
    let mut files: Vec<(String, &'static str, PathBuf)> = Vec::new();
    let db = offsite::catalogue(h).filter(|d| d.is_file());
    if has("catalogue") && db.is_some() {
        for (name, f) in offsite::freeze(h, &work.join("catalogue"), None, log)? {
            files.push((format!("catalogue/{name}"), "catalogue", f));
        }
    }
    if has("settings") {
        let own = db.and_then(|p| std::fs::canonicalize(p).ok());
        let copy = work.join("settings");
        let mut names: HashSet<String> = HashSet::new();
        for f in home_files(&h.home, log) {
            let Ok(rel) = f.strip_prefix(&h.home) else {
                continue;
            };
            let rel = rel.to_string_lossy().replace('\\', "/");
            let real = std::fs::canonicalize(&f).ok();
            if made_again(&rel) || !f.is_file() || (own.is_some() && real == own) {
                continue;
            }
            // what's kept beside the catalogue is of the catalogue
            if let (Some(own), Some(real)) = (&own, &real)
                && let (Some(o), Some(r)) = (own.to_str(), real.to_str())
                && r.strip_prefix(o).is_some_and(|x| x.starts_with(['.', '-']))
            {
                continue;
            }
            let from = if is_database(&f) {
                let to = copy.join(&rel);
                if let Some(d) = to.parent() {
                    std::fs::create_dir_all(d).map_err(|e| os(&e, d))?;
                }
                if let Err(e) = offsite::sqlite_copy(&f, &to) {
                    // (one that can't be copied doesn't keep the rest from being backed up)
                    log(&format!("backup: {rel} left out ({})", e.message));
                    continue;
                }
                to
            } else {
                f
            };
            names.insert(rel.clone());
            files.push((format!("settings/{rel}"), "settings", from));
        }
        // secrets kept in the system's own store go in as the files they'd be
        for rel in fusion_config::vault::FILES {
            if made_again(rel) || names.contains(rel) {
                continue;
            }
            if let Ok(Some(data)) = fusion_config::vault::read(&h.home, rel) {
                let to = copy.join(rel);
                BK::write_private(&to, &String::from_utf8_lossy(&data))?;
                files.push((format!("settings/{rel}"), "settings", to));
            }
        }
        if let Some(f) = BK::config_copy(h, &copy, names.contains("config.yml"))? {
            files.push(("settings/config.yml".into(), "settings", f));
        }
    }
    files
        .into_iter()
        .map(|(name, kind, src)| {
            // (one Fusion locked goes in as itself, as made things do; what's in the vault goes as it is)
            let contents = Some(&src)
                .filter(|p| kind == "settings" && crate::locked::follows(h, p))
                .and_then(|p| door::open(p).ok())
                .filter(|c| c.is_locked())
                .and_then(|c| c.len().ok());
            Ok(Item {
                key: format!("{TOP}/{name}"),
                kind,
                path: None,
                meta: {
                    let mut meta = meta_of(&src).map_err(|e| os(&e, &src))?;
                    meta.size = contents.unwrap_or(meta.size);
                    meta
                },
                src: match contents {
                    Some(_) => Src::Ours(String::new(), src),
                    None => Src::File(src),
                },
            })
        })
        .collect()
}

/// Whether a file of the home is a database, plain or locked. Asked through SQLite: opening the file here and closing it
/// again would drop the locks Fusion's own connections hold on it.
pub(crate) fn is_database(f: &Path) -> bool {
    match fusion_db::kind(f) {
        Ok(fusion_db::Kind::Plain) => true,
        // (a locked one starts with nothing that says so)
        Ok(fusion_db::Kind::Locked) => f.extension().is_some_and(|x| x == "db"),
        _ => false,
    }
}

/// The files the catalogue has: recordings, pictures, documents and the rest as `recordings`, the transcript files next
/// to them, and email.
fn files(h: &Here, contents: &[String]) -> Result<Found> {
    let mut out = Found {
        now: Vec::new(),
        away: Vec::new(),
    };
    let has = |k: &str| contents.iter().any(|c| c == k);
    let sql = |e: rusqlite::Error| PyError::new("OperationalError", e.to_string());
    let con = match offsite::catalogue(h).filter(|d| d.is_file()) {
        Some(db) => {
            let c = fusion_db::open_with_flags(&db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
                .map_err(sql)?;
            c.busy_timeout(Duration::from_secs(60)).map_err(sql)?;
            Some(c)
        }
        None => None,
    };
    let mut seen: HashSet<String> = HashSet::new();
    let mail = h.home.join("mail");
    if has("email") || has("recordings") {
        for (account, f) in crate::mail_archive::messages(&h.home) {
            let path = f.to_string_lossy().into_owned();
            seen.insert(path.clone());
            let (Ok(rel), Ok(mut meta)) = (f.strip_prefix(&mail), meta_of(&f)) else {
                continue;
            };
            let known = con
                .as_ref()
                .map(|c| crate::mail_archive::known(c, &path))
                .unwrap_or_default();
            let head = crate::mail_archive::headers(&account, &known);
            // (a locked message goes in as itself: the backup is locked already, and any mail program opens what comes back)
            if let Ok(n) = door::open(&f).and_then(|c| c.len()) {
                meta.size = n;
            }
            meta.size += head.len() as u64;
            // the time it changed says when Fusion's own lines at its top did too
            let mark = Sha256::digest(head.as_bytes());
            let mark = i128::from(u32::from_be_bytes([mark[0], mark[1], mark[2], mark[3]]));
            meta.ctime = meta.mtime.and_then(|t| {
                ts(t.as_nanosecond() / 1_000_000_000 * 1_000_000_000 + mark % 1_000_000_000)
            });
            let rel = rel.to_string_lossy().replace('\\', "/");
            out.now.push(Item {
                key: format!("{TOP}/email/{rel}"),
                kind: "email",
                path: Some(rel),
                src: Src::Ours(head, f),
                meta,
            });
        }
    }
    let Some(con) = con else {
        return Ok(out);
    };
    let there = |table: &str| {
        con.query_row(
            "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1",
            [table],
            |_| Ok(()),
        )
        .is_ok()
    };
    let vault = crate::vault::root(&h.home);
    let made = fusion_resources::DerivedStore::made(&h.home, &h.env).root;
    let mut wanted: Vec<(&'static str, String)> = Vec::new();
    let mut column = |kind: &'static str, q: &str, outputs: bool| -> Result<()> {
        let mut st = con.prepare(q).map_err(sql)?;
        let rows = st
            .query_map([], |r| r.get::<_, Option<String>>(0))
            .map_err(sql)?;
        for r in rows {
            let Some(text) = r.map_err(sql)? else {
                continue;
            };
            if !outputs {
                wanted.push((kind, text));
            } else if let Ok(Py::List(v)) = pycompat::json_loads(&text) {
                wanted.extend(v.iter().map(|p| (kind, p.to_str())));
            }
        }
        Ok(())
    };
    if has("transcripts") {
        column(
            "transcripts",
            "SELECT outputs FROM results WHERE outputs IS NOT NULL AND outputs != ''",
            true,
        )?;
    }
    if has("recordings") {
        if there("resources") {
            // (a page or an attachment inside another file has no file of its own)
            column(
                "recordings",
                "SELECT path FROM resources WHERE path IS NOT NULL AND media_id IS NULL ORDER BY id DESC",
                false,
            )?;
        }
        column(
            "recordings",
            "SELECT path FROM media ORDER BY id DESC",
            false,
        )?;
    }
    for (kind, path) in wanted {
        let p = Path::new(&path);
        // (what's in the vault goes with the settings, its folder whole)
        if has("settings") && p.starts_with(&vault) {
            continue;
        }
        if !p.is_absolute() || !seen.insert(path.clone()) {
            continue;
        }
        let key = key_of(&path);
        match meta_of(p) {
            Ok(mut meta) if p.is_file() => {
                // (what has the vault's own key goes as it is)
                let ours = Some(p).filter(|p| p.starts_with(&made) && !door::in_vault(p));
                let src = match ours.and_then(|p| door::open(p).ok()) {
                    // (made here, and locked: it goes in as itself, so it comes back anywhere)
                    Some(c) if c.is_locked() => {
                        meta.size = c.len().unwrap_or(meta.size);
                        Src::Ours(String::new(), p.to_path_buf())
                    }
                    _ => Src::File(p.to_path_buf()),
                };
                out.now.push(Item {
                    key,
                    kind,
                    path: Some(path.clone()),
                    src,
                    meta,
                });
            }
            _ => out.away.push((key, kind, path)),
        }
    }
    Ok(out)
}

/// How many of its largest files a backup names.
const LARGEST: usize = 10;

/// Bytes read so far, and what couldn't be.
#[derive(Debug, Default)]
struct Tally {
    read: AtomicU64,
    failed: Mutex<Vec<String>>,
}

#[derive(Debug)]
struct Opening {
    src: Src,
    /// Counted: what's shown is new files, not the catalogue again.
    tally: Arc<Tally>,
}

struct Counted {
    inner: Box<dyn Read + Send>,
    tally: Arc<Tally>,
}

impl Read for Counted {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.tally.read.fetch_add(n as u64, Ordering::Relaxed);
        Ok(n)
    }
}

impl ReadSourceOpen for Opening {
    type Reader = Counted;
    fn open(self) -> RusticResult<Counted> {
        let path = match &self.src {
            Src::File(p) | Src::Ours(_, p) => p.clone(),
        };
        let wrong = |e| RusticError::with_source(ErrorKind::InputOutput, "it can't be opened", e);
        let inner: Box<dyn Read + Send> = match self.src {
            Src::File(_) => Box::new(std::fs::File::open(&path).map_err(wrong)?),
            Src::Ours(head, _) => Box::new(
                std::io::Cursor::new(head.into_bytes()).chain(door::open(&path).map_err(wrong)?),
            ),
        };
        Ok(Counted {
            inner,
            tally: self.tally,
        })
    }
}

/// The files of one part, in the repository's order.
struct Source {
    entries: Arc<Vec<(PathBuf, Node, Option<Src>)>>,
    tally: Arc<Tally>,
}

struct Entries {
    entries: Arc<Vec<(PathBuf, Node, Option<Src>)>>,
    next: usize,
    tally: Arc<Tally>,
}

impl Iterator for Entries {
    type Item = RusticResult<ReadSourceEntry<Opening>>;
    fn next(&mut self) -> Option<Self::Item> {
        let (path, node, src) = self.entries.get(self.next)?.clone();
        self.next += 1;
        Some(Ok(ReadSourceEntry {
            path,
            node,
            open: src.map(|src| Opening {
                src,
                tally: self.tally.clone(),
            }),
        }))
    }
}

impl ReadSource for Source {
    type Open = Opening;
    type Iter = Entries;
    fn size(&self) -> RusticResult<Option<u64>> {
        Ok(None)
    }
    fn entries(&self) -> Entries {
        Entries {
            entries: self.entries.clone(),
            next: 0,
            tally: self.tally.clone(),
        }
    }
}

/// rustic's own report of a file it couldn't read, kept for the backup's.
#[derive(Debug)]
struct Reports(Arc<Tally>);

impl rustic_core::ProgressBars for Reports {
    fn progress(&self, _t: rustic_core::ProgressType, _prefix: &str) -> rustic_core::Progress {
        rustic_core::Progress::new(Report(self.0.clone()))
    }
}

#[derive(Debug)]
struct Report(Arc<Tally>);

impl rustic_core::RusticProgress for Report {
    fn is_hidden(&self) -> bool {
        true
    }
    fn set_length(&self, _len: u64) {}
    fn set_title(&self, _title: &str) {}
    fn inc(&self, _n: u64) {}
    fn finish(&self) {}
    fn error(&self, item: Option<&str>, _during: &str, message: &str) {
        self.0
            .failed
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(item.unwrap_or(message).to_string());
    }
}

// ------------------------------------------------------------------------- the backups there

/// One backup of the repository.
struct Snap {
    name: String,
    file: SnapshotFile,
    partial: bool,
    about: Py,
}

/// Fusion's backups in a repository, newest first (ones made with restic itself aren't Fusion's).
fn snaps<S: rustic_core::Open>(place: &Place, repo: &Repository<S>) -> Result<Vec<Snap>> {
    let mut out: Vec<Snap> = repo
        .get_all_snapshots()
        .map_err(|e| place.say(&e))?
        .into_iter()
        .filter(|x| x.tags.contains(FULL))
        .map(|file| Snap {
            name: BK::stamp_name(file.time.timestamp().as_second() as f64),
            partial: file.tags.contains(PARTIAL),
            about: file
                .description
                .as_deref()
                .and_then(|t| pycompat::json_loads(t).ok())
                .unwrap_or(Py::None),
            file,
        })
        .collect();
    out.sort_by(|a, b| {
        b.file
            .time
            .cmp(&a.file.time)
            .then(a.partial.cmp(&b.partial))
    });
    Ok(out)
}

fn root_of(snap: &SnapshotFile) -> Node {
    let mut n = Node::new_node(std::ffi::OsStr::new(""), NodeType::Dir, Metadata::default());
    n.subtree = Some(snap.tree);
    n
}

fn key_from(p: &Path) -> String {
    p.components()
        .filter_map(|c| match c {
            std::path::Component::Normal(x) => Some(x.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/")
}

/// Each file of a backup: where it is in it, and what it is.
fn nodes<S: IndexedTree>(
    place: &Place,
    repo: &Repository<S>,
    snap: &SnapshotFile,
    mut each: impl FnMut(String, Node),
) -> Result<()> {
    let root = root_of(snap);
    for x in repo
        .ls(&root, &LsOptions::default())
        .map_err(|e| place.say(&e))?
    {
        let (p, node) = x.map_err(|e| place.say(&e))?;
        if matches!(node.node_type, NodeType::File) {
            each(key_from(&p), node);
        }
    }
    Ok(())
}

/// A backup's files as the last one had them.
#[derive(Default)]
struct Before {
    id: Option<String>,
    files: HashMap<String, (u64, Option<Timestamp>)>,
    /// Of the files that aren't here now, all of it: they stay in the backup.
    away: HashMap<String, Node>,
}

/// How many backups a computer has in its repository at a place, without its key.
pub fn count(t: &Target, folder: &str) -> Result<usize> {
    Ok(t.files(&format!("{folder}/{DIR}/snapshots"))?.len())
}

/// The backups there with what each holds, newest first.
pub fn listed(h: &Here, target: &str, folder: &str, key: &PlaceKey) -> Result<Vec<Py>> {
    let t = Target::new(h, target);
    if count(&t, folder)? == 0 {
        return Ok(Vec::new());
    }
    let place = Place::reach(h, &t, folder, None)?;
    let repo = place.open(&key.repository())?;
    Ok(snaps(&place, &repo)?.iter().map(row).collect())
}

fn row(x: &Snap) -> Py {
    let mut out = dict([
        ("name", s(x.name.as_str())),
        ("made", float(x.file.time.timestamp().as_second() as f64)),
        ("host", s(x.file.hostname.as_str())),
        ("partial", Py::Bool(x.partial)),
        ("format", s("restic")),
    ]);
    for k in ["bytes", "counts", "sizes", "contents", "fusion"] {
        set(&mut out, k, at(&x.about, k).clone());
    }
    out
}

// ------------------------------------------------------------------------- making one

/// A backup to this place now. What stopped the last one doesn't matter: it goes on from there.
pub fn take(h: &Here, dest: &Py, log: Log, progress: Option<Progress>, whose: &For) -> Result<Py> {
    take_in_parts(h, dest, log, progress, whose, PART)
}

fn take_in_parts(
    h: &Here,
    dest: &Py,
    log: Log,
    progress: Option<Progress>,
    whose: &For,
    part: u64,
) -> Result<Py> {
    let stop = whose.stop;
    let Some((key, doc)) = BK::local_place_key(h) else {
        return Err(err(
            "there's no key for the backups yet: add a place in Backups, and keep the recovery key it shows",
        ));
    };
    let _busy = BK::Busy::take(h)?;
    let con = BK::state(h)?;
    let did = text_of(dest, "id");
    let t = Target::new(h, &text_of(dest, "target"));
    let folder = offsite::machine(h);
    let work = h.cache.join("backup").join(&did).join("work");
    let done = (|| {
        if BK::meta_get(&con, &did, "last").truthy()
            && !t.remote
            && !Path::new(&t.at(&folder)).is_dir()
        {
            return Err(PyError::new(
                "Away",
                format!(
                    "{} isn't connected. The backup goes on by itself when it is",
                    t.where_
                ),
            ));
        }
        BK::ensure_place(&t, &doc, &key.old.key_id, &folder)?;
        let place = Place::reach(h, &t, &folder, whose.work.clone())?;
        BK::meta_put(&con, &did, "stopped", &Py::None)?;
        BK::meta_put(&con, &did, "going", &float(clock::time()))?;
        let run = Run {
            h,
            dest,
            con: &con,
            did: &did,
            place: &place,
            key: &key,
            work: &work,
            log,
            part,
            stop,
        };
        // (the same thread that shows how far it is looks whether to stop)
        let over = AtomicBool::new(false);
        let tally = &place.tally;
        let total = AtomicU64::new(0);
        std::thread::scope(|sc| {
            sc.spawn(|| {
                while !over.load(Ordering::Relaxed) {
                    if stop.is_some_and(|f| f()) {
                        place.gate.stop.store(true, Ordering::Relaxed);
                    }
                    let all = total.load(Ordering::Relaxed);
                    if let Some(p) = progress.filter(|_| all > 0) {
                        p(tally.read.load(Ordering::Relaxed).min(all), all);
                    }
                    std::thread::sleep(Duration::from_millis(300));
                }
            });
            let r = place.keys(&key, &doc).and_then(|()| run.go(tally, &total));
            over.store(true, Ordering::Relaxed);
            r
        })
    })();
    let _ = std::fs::remove_dir_all(&work);
    if QUITTING.load(Ordering::SeqCst) {
        return done;
    }
    // (still there when Fusion next starts, if this one quit or was killed: then it goes on at once)
    let _ = BK::meta_put(&con, &did, "going", &Py::None);
    if done.as_ref().is_err_and(|e| e.kind == "Cancelled") {
        let _ = BK::meta_put(&con, &did, "stopped", &float(clock::time()));
    }
    if let Err(e) = &done
        && e.kind != "Cancelled"
    {
        let text: String = e.message.chars().take(500).collect();
        let before = BK::meta_get(&con, &did, "error");
        let count = py_int(at(&before, "count")).unwrap_or(0) + 1;
        let now = clock::time();
        let since = number(at(&before, "since")).unwrap_or(now);
        let _ = BK::meta_put(
            &con,
            &did,
            "error",
            &dict([
                ("at", float(now)),
                ("since", float(since)),
                ("error", s(text)),
                ("count", int(count)),
                ("away", Py::Bool(e.kind == "Away")),
            ]),
        );
    }
    done
}

struct Run<'a> {
    h: &'a Here,
    dest: &'a Py,
    con: &'a Connection,
    did: &'a str,
    place: &'a Place<'a>,
    key: &'a PlaceKey,
    work: &'a Path,
    log: Log<'a>,
    /// More than this to send goes in parts.
    part: u64,
    stop: Option<Stop<'a>>,
}

impl Run<'_> {
    fn say(&self, e: &RusticError) -> PyError {
        self.place.say(e)
    }

    fn go(&self, tally: &Arc<Tally>, total: &AtomicU64) -> Result<Py> {
        let t0 = clock::time();
        let contents: Vec<String> = match at(self.dest, "contents") {
            Py::List(v) => v.iter().map(Py::to_str).collect(),
            _ => Vec::new(),
        };
        let mut repo = self
            .place
            .open(&self.key.repository())?
            .to_indexed_ids()
            .map_err(|e| self.say(&e))?;
        let mut found = files(self.h, &contents)?;
        let old = snaps(self.place, &repo)?;
        let last_name = old.first().map(|x| x.name.clone());
        // (a file whose contents can't be opened is as good as not here: what the last backup has of it stays)
        let mut before = Before::default();
        if let Some(x) = old.first() {
            let away: HashSet<&str> = found.away.iter().map(|x| x.0.as_str()).collect();
            let read = nodes(self.place, &repo, &x.file, |k, node| {
                before
                    .files
                    .insert(k.clone(), (node.meta.size, node.meta.mtime));
                if away.contains(k.as_str()) {
                    before.away.insert(k, node);
                }
            });
            match read {
                Ok(()) => before.id = Some(x.file.id.to_hex().as_str().to_string()),
                Err(e) => {
                    (self.log)(&format!(
                        "backup: the last backup can't be read, so every file is read again ({})",
                        e.message
                    ));
                    before = Before::default();
                }
            }
        }
        let is_new = |x: &Item| before.files.get(&x.key) != Some(&(x.meta.size, x.meta.mtime));
        let (mut fresh, mut same): (Vec<Item>, Vec<Item>) = found.now.into_iter().partition(is_new);
        let mut unread: Vec<String> = Vec::new();
        fresh.retain(|x| {
            let (Src::File(p) | Src::Ours(_, p)) = &x.src;
            let Err(e) = std::fs::File::open(p) else {
                return true;
            };
            unread.push(p.display().to_string());
            (self.log)(&format!("backup: {} can't be read ({e})", p.display()));
            if let Some(path) = &x.path
                && before.files.contains_key(&x.key)
            {
                found.away.push((x.key.clone(), x.kind, path.clone()));
                if let Some(n) = old
                    .first()
                    .and_then(|s| repo.node_from_path(s.file.tree, Path::new(&x.key)).ok())
                {
                    before.away.insert(x.key.clone(), n);
                }
            }
            false
        });
        // small and hard to find again first, then the newest recordings
        let rank = |x: &Item| u8::from(x.kind == "recordings");
        fresh.sort_by_key(rank);
        let mut fixed = copies(self.h, &contents, self.work, self.log)?;
        let mut frozen = clock::time();
        let sum = |v: &[Item]| v.iter().map(|x| x.meta.size).sum::<u64>();
        let to_read = sum(&fresh);
        total.store(to_read + sum(&fixed), Ordering::Relaxed);
        let everything = to_read + sum(&same);
        let (mut part, mut left) = (self.part, fresh.into_iter().peekable());
        let mut read = 0u64;
        let mut last_id: Option<SnapshotId> = None;
        let (snap, about, name) = loop {
            let t1 = clock::time();
            if t1 - frozen > STALE {
                fixed = copies(self.h, &contents, self.work, self.log)?;
                frozen = t1;
            }
            let mut n = 0u64;
            while n < part {
                let Some(x) = left.next() else { break };
                n += x.meta.size;
                same.push(x);
            }
            let partial = left.peek().is_some();
            read += n;
            let (snap, about, name) = self.part(
                &repo,
                &Part {
                    fixed: &fixed,
                    files: &same,
                    away: &found.away,
                    before: &before,
                    contents: &contents,
                    unread: unread.len(),
                    partial: partial.then_some((read, to_read)),
                    after: last_name.as_deref(),
                },
                tally,
            )?;
            if let Some(id) = last_id.take() {
                repo.delete_snapshots(&[id]).map_err(|e| self.say(&e))?;
            }
            if !partial {
                break (snap, about, name);
            }
            last_id = Some(snap.id);
            let _ = BK::meta_put(
                self.con,
                self.did,
                "partial",
                &dict([
                    ("at", float(clock::time())),
                    ("bytes", i(everything - (to_read - read))),
                    ("total", i(everything)),
                    ("name", s(name.as_str())),
                ]),
            );
            if self.stop.is_some_and(|f| f()) {
                self.place.gate.stop.store(true, Ordering::Relaxed);
                return Err(self.say(&stopped()));
            }
            let took = (clock::time() - t1).max(1.0);
            #[expect(
                clippy::cast_precision_loss,
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "a rough size for the next part"
            )]
            let next = (n as f64 / took * PART_SECS) as u64;
            part = next.clamp(self.part / 4, self.part * 25);
            before.id = Some(snap.id.to_hex().as_str().to_string());
            repo = repo
                .drop_index()
                .to_indexed_ids()
                .map_err(|e| self.say(&e))?;
        };
        let failed = {
            let mut f = tally.failed.lock().unwrap_or_else(|e| e.into_inner());
            std::mem::take(&mut *f)
        };
        for f in &failed {
            (self.log)(&format!("backup: {f} couldn't be read, left out"));
        }
        let last = dict([
            ("name", s(name.as_str())),
            ("began", float(t0)),
            (
                "at",
                float(t0.max(snap.time.timestamp().as_second() as f64)),
            ),
            ("bytes", at(&about, "bytes").clone()),
            ("sent", i(self.place.gate.sent.load(Ordering::Relaxed))),
            ("new", i(snap.summary.as_ref().map_or(0, |x| x.data_added))),
            (
                "files",
                i(snap.summary.as_ref().map_or(0, |x| x.total_files_processed)),
            ),
            ("counts", at(&about, "counts").clone()),
            ("sizes", at(&about, "sizes").clone()),
            ("largest", at(&about, "largest").clone()),
            ("away", at(&about, "away").clone()),
            ("unread", int(n64(unread.len() + failed.len()))),
            (
                "seconds",
                float(pycompat::round_float(clock::time() - t0, 1)),
            ),
        ]);
        BK::meta_put(self.con, self.did, "last", &last)?;
        for k in ["error", "partial", "again"] {
            BK::meta_put(self.con, self.did, k, &Py::None)?;
        }
        // the last one's parts, and old backups as the place keeps them; the backup is made whatever comes of this
        let pruned = self.prune(repo.drop_index(), &snap).unwrap_or_else(|e| {
            (self.log)(&format!(
                "backup: old backups weren't removed ({})",
                e.message
            ));
            0
        });
        let look = Look {
            part: ReadSubsetOption::Size(SAMPLE),
            full: false,
            try_it: false,
        };
        let seen = check(self.h, self.place, self.key, &look, self.log)?;
        keep_check(self.con, self.did, &seen, true)?;
        seen.told(self.place)?;
        let mut out = dict([
            ("taken", Py::Bool(true)),
            ("place", s(self.place.t.at(&self.place.folder))),
        ]);
        if let (Py::Dict(o), Py::Dict(l)) = (&mut out, &last) {
            for (k, v) in l.iter() {
                o.insert(k.clone(), v.clone());
            }
        }
        set(&mut out, "pruned", int(pruned));
        Ok(out)
    }

    fn part(
        &self,
        repo: &Repository<impl rustic_core::IndexedIds>,
        p: &Part,
        tally: &Arc<Tally>,
    ) -> Result<(SnapshotFile, Py, String)> {
        let mut counts: BTreeMap<&str, i64> = BK::CONTENTS.iter().map(|k| (*k, 0)).collect();
        let mut sizes: BTreeMap<&str, u64> = BTreeMap::new();
        let mut big: Vec<(u64, &str)> = Vec::new();
        let mut lines = String::new();
        let mut rows: Vec<(&str, Node, Option<Src>)> = Vec::new();
        let node = |key: &str, meta: &Metadata| {
            let name = key.rsplit('/').next().unwrap_or(key);
            Node::new_node(std::ffi::OsStr::new(name), NodeType::File, meta.clone())
        };
        let mut line = |kind: &str, path: &str| {
            let l = pycompat::json_dumps(&list(vec![s(kind), s(path)]), true).unwrap_or_default();
            lines.push_str(&l);
            lines.push('\n');
        };
        let mut away = 0i64;
        let mut listed: Vec<(&str, &str, &str)> = Vec::new();
        for x in p.fixed.iter().chain(p.files) {
            *sizes.entry(x.kind).or_default() += x.meta.size;
            *counts.entry(x.kind).or_default() += 1;
            big.push((x.meta.size, x.path.as_deref().unwrap_or(&x.key)));
            if let Some(path) = &x.path {
                listed.push((x.key.as_str(), x.kind, path.as_str()));
            }
            rows.push((x.key.as_str(), node(&x.key, &x.meta), Some(x.src.clone())));
        }
        for (key, kind, path) in p.away {
            if let Some(n) = p.before.away.get(key) {
                *sizes.entry(kind).or_default() += n.meta.size;
                *counts.entry(kind).or_default() += 1;
                big.push((n.meta.size, path.as_str()));
                listed.push((key.as_str(), kind, path.as_str()));
                rows.push((key.as_str(), n.clone(), None));
            } else {
                away += 1;
            }
        }
        listed.sort_unstable();
        big.sort_unstable_by(|a, b| b.cmp(a));
        for (_, kind, path) in listed {
            line(kind, path);
        }
        let list_at = self.work.join(FILES);
        std::fs::write(&list_at, lines).map_err(|e| os(&e, &list_at))?;
        let list_key = format!("{TOP}/{FILES}");
        let meta = meta_of(&list_at).map_err(|e| os(&e, &list_at))?;
        rows.push((
            list_key.as_str(),
            node(&list_key, &meta),
            Some(Src::File(list_at)),
        ));
        rows.sort_by(|a, b| tree_order(a.0, b.0));
        rows.dedup_by(|a, b| a.0 == b.0);
        let mut c = Dict::new();
        for (k, v) in &counts {
            c.insert(s(*k), int(*v));
        }
        let mut about = dict([
            ("format", int(1)),
            ("fusion", s(fusion_config::VERSION)),
            ("machine", s(self.place.folder.as_str())),
            (
                "contents",
                list(p.contents.iter().map(|c| s(c.as_str())).collect()),
            ),
            ("counts", Py::Dict(c)),
            ("bytes", i(sizes.values().sum())),
            // (what takes the space: each kind of thing, and the largest files)
            (
                "sizes",
                Py::Dict(Dict(sizes.iter().map(|(k, v)| (s(*k), i(*v))).collect())),
            ),
            (
                "largest",
                list(
                    big.iter()
                        .take(LARGEST)
                        .map(|(n, path)| dict([("path", s(*path)), ("bytes", i(*n))]))
                        .collect(),
                ),
            ),
            ("away", int(away)),
            ("unread", int(n64(p.unread))),
        ]);
        if let Some((read, total)) = p.partial {
            set(&mut about, "sent_of", list(vec![i(read), i(total)]));
        }
        // two backups never have one name
        let mut when = clock::time().floor();
        while p.after.is_some_and(|n| BK::stamp_name(when).as_str() <= n) && p.partial.is_none() {
            when += 1.0;
        }
        let entries: Vec<_> = rows
            .into_iter()
            .map(|(k, n, src)| (Path::new("/").join(k), n, src))
            .collect();
        #[expect(clippy::cast_possible_truncation, reason = "seconds since 1970")]
        let time = Timestamp::from_second(when as i64)
            .map_err(|e| err(e.to_string()))
            .map(|t| ZonedDateTime::new(t, TimeZone::UTC))?;
        let mut opts = SnapshotOptions::default()
            .time(time)
            .host(BK::hostname())
            .description(pycompat::json_dumps(&about, true).unwrap_or_default())
            .add_tags(FULL)
            .map_err(|e| self.say(&e))?;
        if p.partial.is_some() {
            opts = opts.add_tags(PARTIAL).map_err(|e| self.say(&e))?;
        }
        let mut snap = opts.to_snapshot().map_err(|e| self.say(&e))?;
        snap.program_version = format!("Fusion {}", fusion_config::VERSION);
        let parent = ParentOptions::default()
            .ignore_inode(true)
            .force(p.before.id.is_none())
            .parents(p.before.id.iter().cloned().collect::<Vec<_>>());
        let opts = BackupOptions::default().parent_opts(parent).no_scan(true);
        let source = Source {
            entries: Arc::new(entries),
            tally: tally.clone(),
        };
        let snap = repo
            .archive(&opts, &source, snap, &[PathBuf::from("/")])
            .map_err(|e| self.say(&e))?;
        Ok((snap, about, BK::stamp_name(when)))
    }

    /// Parts of a backup that's whole now go, then old backups as the place keeps them, then what no backup uses.
    fn prune(&self, repo: Repository<OpenStatus>, newest: &SnapshotFile) -> Result<i64> {
        let all = snaps(self.place, &repo)?;
        let whole: Vec<String> = all
            .iter()
            .filter(|x| !x.partial)
            .map(|x| x.name.clone())
            .collect();
        let stay = BK::kept(&whole, at(self.dest, "keep"));
        let old: Vec<SnapshotId> = all
            .iter()
            .filter(|x| x.file.id != newest.id && !x.partial && !stay.contains(&x.name))
            .map(|x| x.file.id)
            .collect();
        let mut gone = old.clone();
        gone.extend(all.iter().filter(|x| x.partial).map(|x| x.file.id));
        if !gone.is_empty() {
            repo.delete_snapshots(&gone).map_err(|e| self.say(&e))?;
        }
        let gc_at = number(&BK::meta_get(self.con, self.did, "gc_at")).unwrap_or(0.0);
        if gc_at == 0.0 {
            BK::meta_put(self.con, self.did, "gc_at", &float(clock::time()))?;
        } else if clock::time() - gc_at > GC_EVERY {
            // (what's no longer used is marked now and removed a day later at the earliest, as restic does it)
            let opts = PruneOptions::default();
            let plan = repo.prune_plan(&opts).map_err(|e| self.say(&e))?;
            repo.prune(&opts, plan).map_err(|e| self.say(&e))?;
            BK::meta_put(self.con, self.did, "gc_at", &float(clock::time()))?;
        }
        Ok(n64(old.len()))
    }
}

/// What goes into one part.
struct Part<'a> {
    fixed: &'a [Item],
    files: &'a [Item],
    away: &'a [(String, &'static str, String)],
    before: &'a Before,
    contents: &'a [String],
    unread: usize,
    /// Read so far, of how much.
    partial: Option<(u64, u64)>,
    /// The newest backup's name before this.
    after: Option<&'a str>,
}

// ------------------------------------------------------------------------- checking

struct Look {
    part: ReadSubsetOption,
    full: bool,
    /// Put some files back to a scratch folder.
    try_it: bool,
}

struct Seen {
    backup: String,
    packs: usize,
    read: u64,
    damaged: usize,
    missing: usize,
    lost: usize,
    tried: Option<usize>,
    full: bool,
}

impl Seen {
    fn ok(&self) -> bool {
        self.damaged + self.missing + self.lost == 0
    }

    fn doc(&self) -> Py {
        dict([
            ("at", float(clock::time())),
            ("backup", s(self.backup.as_str())),
            ("pieces", int(n64(self.packs))),
            ("checked", i(self.read)),
            ("missing", int(n64(self.missing.max(self.lost)))),
            ("damaged", int(n64(self.damaged))),
            ("restored", self.tried.map_or(Py::None, |n| int(n64(n)))),
            ("full", Py::Bool(self.full)),
            ("ok", Py::Bool(self.ok())),
        ])
    }

    fn told(&self, place: &Place) -> Result<()> {
        if self.ok() {
            return Ok(());
        }
        let n = self.damaged + self.missing.max(self.lost);
        Err(err(format!(
            "{n} of the {} files the backups are packed in at {} {} missing or damaged. The next backup sends again \
             what's still on this computer",
            self.packs,
            place.t.where_,
            if n == 1 { "is" } else { "are" }
        )))
    }
}

fn keep_check(con: &Connection, did: &str, seen: &Seen, quick: bool) -> Result<()> {
    if !quick || !seen.ok() {
        BK::meta_put(con, did, "verify", &seen.doc())?;
    } else {
        BK::meta_put(con, did, "glance", &seen.doc())?;
    }
    if !seen.ok() {
        BK::meta_put(con, did, "again", &Py::Bool(true))?;
    }
    Ok(())
}

/// The newest backup: its folders whole, and some of its contents read. A pack whose contents don't match its name is
/// moved aside at the place, and what's gone is taken off the index, so the next backup sends both again.
fn check(h: &Here, place: &Place, key: &PlaceKey, look: &Look, log: Log) -> Result<Seen> {
    let repo = place.open(&key.repository())?;
    let all = snaps(place, &repo)?;
    let Some(newest) = all.iter().find(|x| !x.partial).or(all.first()) else {
        return Err(err("no backups there yet"));
    };
    let packs = place
        .gate
        .list_with_size(FileType::Pack)
        .map_err(|e| place.say(&e))?;
    place.gate.read_back().clear();
    let opts = CheckOptions::default()
        .read_data(true)
        .read_data_subset(look.part)
        .trust_cache(true);
    let results = repo
        .check_with_trees(opts, vec![newest.file.tree])
        .map_err(|e| place.say(&e))?;
    let mut seen = Seen {
        backup: newest.name.clone(),
        packs: packs.len(),
        read: n64(place.gate.read_back().len()).unsigned_abs(),
        damaged: 0,
        missing: 0,
        lost: 0,
        tried: None,
        full: look.full,
    };
    let mut suspects: HashSet<Id> = HashSet::new();
    let mut unreadable = 0;
    for (level, e) in &results.0 {
        // (its type can't be named from here)
        if format!("{level:?}") != "Error" {
            continue;
        }
        let text = e.to_string();
        if text.contains("not present") {
            seen.missing += 1;
        } else if text.contains("is missing in index") || text.starts_with("error checking trees") {
            seen.lost += 1;
        } else {
            let named = text
                .split_whitespace()
                .map(|w| w.trim_end_matches(':'))
                .filter(|w| w.len() >= 8 && w.bytes().all(|b| b.is_ascii_hexdigit()))
                .find_map(|w| {
                    packs
                        .iter()
                        .find(|(id, _)| id.to_hex().as_str().starts_with(w))
                });
            match named {
                Some((id, _)) => {
                    suspects.insert(*id);
                }
                None => unreadable += 1,
            }
        }
    }
    for id in suspects {
        // read again: a slip on the way isn't damage
        let Ok(raw) = place.gate.read_full(FileType::Pack, &id) else {
            unreadable += 1;
            continue;
        };
        let name = id.to_hex();
        if BK::hex(&Sha256::digest(&raw)) == name.as_str() {
            continue;
        }
        seen.damaged += 1;
        let aside = format!("{}/damaged/{}", place.folder, name.as_str());
        place.t.write(&aside, &raw)?;
        place
            .gate
            .remove(FileType::Pack, &id, false)
            .map_err(|e| place.say(&e))?;
        log(&format!(
            "backup: a damaged file at the place was moved to {}",
            place.t.at(&aside)
        ));
    }
    if unreadable > 0 && seen.ok() {
        return Err(err(format!(
            "{unreadable} of the files at {} couldn't be read this time: the check is tried again later",
            place.t.where_
        )));
    }
    if seen.damaged + seen.missing > 0 {
        repo.repair_index(&RepairIndexOptions::default(), false)
            .map_err(|e| place.say(&e))?;
    }
    if look.try_it && seen.ok() {
        let tree = newest.file.clone();
        let repo = repo.to_indexed().map_err(|e| place.say(&e))?;
        seen.tried = Some(try_back(h, place, &repo, &tree)?);
    }
    Ok(seen)
}

/// Some of a backup put back into a scratch folder: the catalogue, which must open and be whole, and files picked at
/// random, which must be as they are on this computer when they haven't changed since.
fn try_back<S: rustic_core::IndexedFull>(
    h: &Here,
    place: &Place,
    repo: &Repository<S>,
    snap: &SnapshotFile,
) -> Result<usize> {
    let mut pool: Vec<(String, Node)> = Vec::new();
    let mut seen = 0usize;
    let mut db: Option<Node> = None;
    nodes(place, repo, snap, |k, n| {
        if k == format!("{TOP}/catalogue/catalog.db") {
            db = Some(n);
        } else if n.meta.size <= TRY_BYTES / 10 {
            // ten at random of however many there are
            seen += 1;
            if pool.len() < 10 {
                pool.push((k, n));
            } else {
                let i = fastrand::usize(..seen);
                if let Some(slot) = pool.get_mut(i) {
                    *slot = (k, n);
                }
            }
        }
    })?;
    let dir = h.cache.join("backup").join("try");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).map_err(|e| os(&e, &dir))?;
    let room = ST::disk_free(&dir).unwrap_or(u64::MAX);
    let tried = (|| {
        let mut done = 0;
        if let Some(n) = db.filter(|n| n.meta.size <= TRY_BYTES && n.meta.size + SPARE < room) {
            let to = dir.join("catalog.db");
            write_node(place, repo, &n, &to, "the catalogue", None)?;
            let whole = fusion_db::open_with_flags(&to, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
                .and_then(|c| c.query_row("PRAGMA quick_check(1)", [], |r| r.get::<_, String>(0)));
            if !matches!(whole.as_deref(), Ok("ok")) {
                return Err(err(
                    "the catalogue in the newest backup doesn't open whole: check the catalogue in System, then back up \
                     again",
                ));
            }
            done += 1;
        }
        for (k, n) in &pool {
            if n.meta.size + SPARE > room {
                continue;
            }
            let to = dir.join("file");
            write_node(place, repo, n, &to, k, None)?;
            let here = PathBuf::from("/").join(k);
            if cfg!(unix)
                && let Ok(m) = meta_of(&here)
                && m.size == n.meta.size
                && m.mtime == n.meta.mtime
                && m.ctime == n.meta.ctime
                && digest(&here).ok() != digest(&to).ok()
            {
                return Err(err(format!(
                    "{} came back from the backup different from the one here",
                    here.display()
                )));
            }
            done += 1;
        }
        Ok(done)
    })();
    let _ = std::fs::remove_dir_all(&dir);
    tried
}

fn digest(p: &Path) -> std::io::Result<Vec<u8>> {
    let mut f = std::fs::File::open(p)?;
    let mut d = Sha256::new();
    std::io::copy(&mut f, &mut d)?;
    Ok(d.finalize().to_vec())
}

/// The scheduled check, or the whole of it when asked (`full`): the next part of the contents, going round all of it.
pub fn verify(h: &Here, dest: &Py, full: bool, log: Log, whose: &For) -> Result<Py> {
    let stop = whose.stop;
    let Some((key, _)) = BK::local_place_key(h) else {
        return Err(err("there are no backups yet"));
    };
    let _busy = BK::Busy::take(h)?;
    let con = BK::state(h)?;
    let did = text_of(dest, "id");
    let t = Target::new(h, &text_of(dest, "target"));
    let folder = offsite::machine(h);
    if count(&t, &folder)? == 0 {
        return Err(err("no backups there yet"));
    }
    let place = Place::reach(h, &t, &folder, whose.work.clone())?;
    let all: u64 = place
        .gate
        .list_with_size(FileType::Pack)
        .map_err(|e| place.say(&e))?
        .iter()
        .map(|x| u64::from(x.1))
        .sum();
    let most = if t.remote { CHECK_REMOTE } else { CHECK_HERE };
    let of = u32::try_from(all.div_ceil(most)).unwrap_or(u32::MAX).max(1);
    let turn = py_int(&BK::meta_get(&con, &did, "turn"))
        .ok()
        .and_then(|n| u32::try_from(n).ok())
        .unwrap_or(0);
    let look = Look {
        part: if full {
            ReadSubsetOption::All
        } else {
            ReadSubsetOption::IdSubSet((turn % of, of))
        },
        full: full || of == 1,
        try_it: true,
    };
    let over = AtomicBool::new(false);
    let seen = std::thread::scope(|sc| {
        sc.spawn(|| {
            while !over.load(Ordering::Relaxed) {
                if stop.is_some_and(|f| f()) {
                    place.gate.stop.store(true, Ordering::Relaxed);
                }
                std::thread::sleep(Duration::from_millis(300));
            }
        });
        let r = check(h, &place, &key, &look, log);
        over.store(true, Ordering::Relaxed);
        r
    })?;
    keep_check(&con, &did, &seen, false)?;
    if !full {
        BK::meta_put(&con, &did, "turn", &int(i64::from((turn % of) + 1)))?;
    }
    seen.told(&place)?;
    Ok(seen.doc())
}

// ------------------------------------------------------------------------- putting back

/// What was written, counted.
struct Told {
    to: door::Making,
    bytes: u64,
}

impl std::io::Write for Told {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        let n = self.to.write(b)?;
        self.bytes += n as u64;
        Ok(n)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.to.flush()
    }
}

fn write_node<S: rustic_core::IndexedFull>(
    place: &Place,
    repo: &Repository<S>,
    node: &Node,
    dest: &Path,
    label: &str,
    lock: Option<&[u8; 32]>,
) -> Result<()> {
    if let Some(d) = dest.parent() {
        std::fs::create_dir_all(d).map_err(|e| os(&e, d))?;
    }
    let mut part = dest.as_os_str().to_owned();
    part.push(".restoring");
    let part = PathBuf::from(part);
    let out = match lock {
        Some(key) => door::create_with(&part, key),
        None => std::fs::File::create(&part)
            .map(|f| door::Making::Plain(std::io::BufWriter::with_capacity(1 << 20, f))),
    }
    .map_err(|e| os(&e, &part))?;
    let mut out = Told { to: out, bytes: 0 };
    let written = repo
        .dump(node, &mut out)
        .map_err(|e| {
            let e = place.say(&e);
            PyError::new(e.kind, format!("{label} can't be put back: {}", e.message))
        })
        .and_then(|()| {
            let got = out.bytes;
            out.to.finish().map_err(|e| os(&e, &part)).map(|()| got)
        })
        .and_then(|got| {
            if got == node.meta.size {
                Ok(())
            } else {
                Err(err(format!(
                    "{label} came back {got} bytes, not {}",
                    node.meta.size
                )))
            }
        });
    if let Err(e) = written {
        let _ = std::fs::remove_file(&part);
        return Err(e);
    }
    std::fs::rename(&part, dest).map_err(|e| os(&e, dest))?;
    #[cfg(unix)]
    if let Some(mode) = node.meta.mode {
        use std::os::unix::fs::PermissionsExt as _;
        let _ = std::fs::set_permissions(dest, std::fs::Permissions::from_mode(mode | 0o600));
    }
    if let Some(when) = node
        .meta
        .mtime
        .and_then(|t| u64::try_from(t.as_nanosecond()).ok())
        && let Ok(f) = std::fs::File::options().write(true).open(dest)
    {
        let when = std::time::UNIX_EPOCH + Duration::from_nanos(when);
        let _ = f.set_times(
            std::fs::FileTimes::new()
                .set_accessed(when)
                .set_modified(when),
        );
    }
    Ok(())
}

/// Whether this repository has the backup named (empty: any).
pub fn has(h: &Here, target: &str, folder: &str, key: &PlaceKey, name: &str) -> Result<bool> {
    Ok(listed(h, target, folder, key)?
        .iter()
        .any(|r| name.is_empty() || text_of(r, "name") == name))
}

/// A backup put back, as [`BK::restore`] says. A file that's there already is left, so one that was stopped goes on.
pub fn restore(
    h: &Here,
    target: &str,
    key: &PlaceKey,
    r: &Restore,
    log: Log,
    progress: Option<Progress>,
    stop: Option<Stop>,
) -> Result<Py> {
    let folder = r.folder;
    let t = Target::new(h, target);
    let place = Place::reach(h, &t, folder, None)?;
    let repo = place.open(&key.repository())?;
    let all = snaps(&place, &repo)?;
    let whole = all.iter().find(|x| !x.partial).or(all.first());
    let pick = if r.name.is_empty() {
        whole
    } else {
        all.iter().find(|x| x.name == r.name)
    };
    let Some(pick) = pick else {
        return Err(err(format!("no backup {} at {}", r.name, t.at(folder))));
    };
    let _busy = BK::Busy::take(h)?;
    let repo = repo.to_indexed().map_err(|e| place.say(&e))?;
    let wants = |k: &str| {
        r.what.iter().any(|w| w == k) || (k == "email" && r.what.iter().any(|w| w == "recordings"))
    };
    let mut found: HashMap<String, Node> = HashMap::new();
    nodes(&place, &repo, &pick.file, |k, n| {
        found.insert(k, n);
    })?;
    let staging = h.home.join(BK::PENDING);
    let takes_over = folder == offsite::machine(h) || starts_empty(h);
    // what goes where: (the file in the backup, its place, whether it waits for the next start)
    let mut jobs: Vec<(String, PathBuf, bool)> = Vec::new();
    let mut staged: Vec<String> = Vec::new();
    for k in found.keys() {
        let Some(rel) = k.strip_prefix(TOP).and_then(|x| x.strip_prefix('/')) else {
            continue;
        };
        let kind = rel.split('/').next().unwrap_or("");
        if !matches!(kind, "catalogue" | "settings") || !wants(kind) {
            continue;
        }
        if !takes_over && rel.strip_prefix("settings/").is_some_and(identity) {
            continue;
        }
        staged.push(rel.to_string());
        jobs.push((k.clone(), staging.join(rel), true));
    }
    let to =
        (!r.to.is_empty()).then(|| PathBuf::from(fusion_config::path::expanduser(r.to, &h.env)));
    if let Some(n) = found.get(&format!("{TOP}/{FILES}")) {
        let mut raw = Vec::new();
        repo.dump(n, &mut raw).map_err(|e| place.say(&e))?;
        for line in String::from_utf8_lossy(&raw).lines() {
            let Ok(Py::List(l)) = pycompat::json_loads(line) else {
                continue;
            };
            let [kind, path] = &l[..] else { continue };
            let (kind, path) = (kind.to_str(), path.to_str());
            if !wants(&kind) {
                continue;
            }
            let (k, home) = if kind == "email" {
                (
                    format!("{TOP}/email/{path}"),
                    h.home.join("mail").join(&path),
                )
            } else {
                (key_of(&path), PathBuf::from(&path))
            };
            let dest = match &to {
                Some(d) if kind == "email" => d.join("email").join(&path),
                Some(d) => d.join(&k),
                None => home,
            };
            jobs.push((k, dest, false));
        }
    }
    // (the databases first: they say whether the archive was locked)
    let first = |j: &(String, PathBuf, bool)| !(j.2 && j.0.ends_with(".db"));
    jobs.sort_by(|a, b| first(a).cmp(&first(b)).then_with(|| tree_order(&a.0, &b.0)));
    let size = |k: &str| found.get(k).map_or(0, |n| n.meta.size);
    let total: u64 = jobs.iter().map(|j| size(&j.0)).sum();
    let need: u64 = jobs
        .iter()
        .filter(|j| j.2 || r.overwrite || !j.1.exists())
        .map(|j| size(&j.0))
        .sum();
    // (only where one disk takes it all can it be said before)
    let first = to.clone().unwrap_or_else(|| h.home.clone());
    let near = first.ancestors().find(|p| p.is_dir());
    if let Some(free) = near.and_then(ST::disk_free)
        && (to.is_some() || jobs.iter().all(|j| j.2))
        && free < need + SPARE / 2
    {
        return Err(err(format!(
            "it needs {} at {} and there is {}: free some room, or put it back somewhere else",
            size_text(need + SPARE / 2),
            first.display(),
            size_text(free)
        )));
    }
    if jobs.iter().any(|j| j.2) {
        let _ = std::fs::remove_dir_all(&staging);
        BK::private_dir(&staging)?;
    }
    // the key of what Fusion locks: this computer's, or the archive's own where there's none yet
    let secret = || {
        BK::local_keys_of(h, crate::locked::FILES).or_else(|| key.old.for_use(crate::locked::FILES))
    };
    let mut lock_with = door::locking().then(secret).flatten();
    let (mut put, mut skipped, mut done) = (0i64, 0i64, 0u64);
    let mut failed: Vec<String> = Vec::new();
    for (k, dest, waits) in &jobs {
        if stop.is_some_and(|f| f()) {
            return Err(PyError::new(
                "Cancelled",
                "stopped: what's back stays, and starting again goes on",
            ));
        }
        let Some(n) = found.get(k) else { continue };
        if !waits && !r.overwrite && dest.exists() {
            skipped += 1;
            if door::open(dest).and_then(|c| c.len()).unwrap_or(0) != n.meta.size {
                log(&format!(
                    "restore: {} is there already, left as it is",
                    dest.display()
                ));
            }
        } else {
            // (what Fusion locks comes back locked; put back anywhere else, it's an ordinary file)
            let follows = match k.strip_prefix(&format!("{TOP}/settings/")) {
                Some(rel) if *waits => crate::locked::follows(h, &h.home.join(rel)),
                _ => !waits && crate::locked::follows(h, dest),
            };
            let lock = lock_with.as_ref().filter(|_| follows).map(BK::Keys::secret);
            match write_node(&place, &repo, n, dest, &dest.display().to_string(), lock) {
                Ok(()) => {
                    if *waits && dest.extension().is_some_and(|x| x == "db") {
                        // (an archive that was locked: what Fusion made comes after, and is locked too)
                        if lock_with.is_none()
                            && matches!(fusion_db::kind(dest), Ok(fusion_db::Kind::Locked))
                        {
                            lock_with = secret();
                        }
                        crate::locked::settle(h, dest, &key.old)?;
                    } else if *waits && k.starts_with(&format!("{TOP}/settings/vault/")) {
                        crate::locked::settle_file(h, dest, &key.old)?;
                    }
                    put += 1;
                }
                // one recording that can't come back doesn't keep the others
                Err(e) if !waits && e.kind == "BackupError" && !no_room(&e.message) => {
                    log(&format!("restore: {}", e.message));
                    failed.push(dest.display().to_string());
                    if failed.len() >= 100 && put == 0 {
                        return Err(e);
                    }
                }
                Err(e) => {
                    return Err(if no_room(&e.message) {
                        err(format!(
                            "there's no room left for {}: free some and start again, it goes on from here",
                            dest.display()
                        ))
                    } else {
                        e
                    });
                }
            }
        }
        done += n.meta.size;
        if let Some(p) = progress {
            p(done, total);
        }
    }
    if !staged.is_empty() {
        BK::write_pending(&staging, &pick.name, folder, target, &staged)?;
    }
    Ok(dict([
        ("restored", s(pick.name.as_str())),
        ("machine", s(folder)),
        ("files", int(put)),
        ("skipped", int(skipped)),
        ("failed", int(n64(failed.len()))),
        ("bytes", i(total)),
        ("pending", Py::Bool(!staged.is_empty())),
        ("made", float(pick.file.time.timestamp().as_second() as f64)),
        ("host", s(pick.file.hostname.as_str())),
    ]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn told(stop: Stop) -> For {
        For {
            stop: Some(stop),
            work: None,
        }
    }

    struct Lab {
        dir: PathBuf,
        h: Here,
        dest: Py,
        recovery: String,
    }

    impl Drop for Lab {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn home(dir: &Path, name: &str) -> Here {
        let home = dir.join(name);
        std::fs::create_dir_all(&home).unwrap();
        let mut env = fusion_config::Env::default();
        env.set("HOME", &dir.to_string_lossy());
        env.set("PYTTS_HOME", &home.to_string_lossy());
        env.set("PYTTS_DB", &home.join("pytts.db").to_string_lossy());
        let paths = fusion_config::Paths::from_env(&env);
        let (cfg, _) =
            fusion_config::settings::load(&Py::Dict(Dict::new()), None, &paths, &env).unwrap();
        Here::new(cfg, env, home)
    }

    fn quiet(_: &str) {}

    fn bytes(n: usize, seed: u64) -> Vec<u8> {
        let mut r = fastrand::Rng::with_seed(seed);
        (0..n).map(|_| r.u8(..)).collect()
    }

    impl Lab {
        fn new(name: &str) -> Lab {
            let dir =
                std::env::temp_dir().join(format!("repository-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            let h = home(&dir, "home");
            let audio = dir.join("audio");
            std::fs::create_dir_all(&audio).unwrap();
            let c = fusion_db::open(h.home.join("pytts.db")).unwrap();
            c.execute_batch(
                "CREATE TABLE media (id INTEGER PRIMARY KEY, path TEXT, size INTEGER);
                 CREATE TABLE results (media_id INTEGER PRIMARY KEY, outputs TEXT);
                 CREATE TABLE resources (id INTEGER PRIMARY KEY, path TEXT, media_id INTEGER);",
            )
            .unwrap();
            for n in 0..6 {
                let p = audio.join(format!("rec-{n}.wav"));
                std::fs::write(&p, bytes(300_000 + n * 1000, n as u64)).unwrap();
                let p = p.to_string_lossy();
                c.execute("INSERT INTO media (path, size) VALUES (?1, 1)", [&p])
                    .unwrap();
            }
            let txt = audio.join("rec-0.txt");
            std::fs::write(&txt, "hello").unwrap();
            let l = pycompat::json_dumps(&list(vec![s(txt.to_string_lossy())]), true).unwrap();
            c.execute("INSERT INTO results VALUES (1, ?1)", [l])
                .unwrap();
            let doc = dir.join("letter.pdf");
            std::fs::write(&doc, bytes(9000, 77)).unwrap();
            c.execute(
                "INSERT INTO resources (path) VALUES (?1)",
                [doc.to_string_lossy()],
            )
            .unwrap();
            for (f, text) in [
                ("config.yml", "graph_auto: false\n"),
                ("flows/look.json", "{}"),
                ("flows/.history/look/1.json", "{}"),
                ("node.key", "who I am"),
                ("ask-secrets.json", "{}"),
                ("sandbox-remote/handed/t1.json", "{}"),
                ("sandbox-remote/runs/r1/out", "x"),
                ("models/big.onnx", "x"),
                ("derived/ab/frame.png", "y"),
                ("clips/clips.db", "copied"),
                ("web.token", "t"),
                (
                    "mail/me@example.com/spool/1.eml",
                    "Subject: hi\r\n\r\nhello",
                ),
            ] {
                let p = h.home.join(f);
                std::fs::create_dir_all(p.parent().unwrap()).unwrap();
                std::fs::write(p, text).unwrap();
            }
            let f = fusion_db::open(h.home.join("flows.db")).unwrap();
            f.execute_batch(
                "PRAGMA journal_mode=WAL; CREATE TABLE jobs (id); INSERT INTO jobs VALUES (7);",
            )
            .unwrap();
            let place = dir.join("drive");
            std::fs::create_dir_all(&place).unwrap();
            let given = dict([("target", s(place.to_string_lossy()))]);
            let (dest, key) = crate::places::add(&h, &given).unwrap();
            Lab {
                dir,
                h,
                dest,
                recovery: key.unwrap(),
            }
        }

        fn take(&self) -> Result<Py> {
            take(&self.h, &self.dest, &quiet, None, &For::default())
        }

        fn n(v: &Py, k: &str) -> i64 {
            py_int(at(v, k)).unwrap()
        }

        fn packs(&self) -> Vec<PathBuf> {
            let d = self
                .dir
                .join("drive")
                .join(offsite::machine(&self.h))
                .join(DIR)
                .join("data");
            BK::walk(&d).unwrap()
        }

        fn state(&self) -> String {
            let st = BK::status(&self.h).unwrap();
            let Py::List(d) = at(&st, "destinations") else {
                return String::new();
            };
            text_of(&d[0], "state")
        }

        fn restore(&self, h: &Here, what: &[&str], to: &str) -> Result<Py> {
            let target = text_of(&self.dest, "target");
            let folder = offsite::machine(&self.h);
            let key = BK::open_place(h, &target, &folder, "", &self.recovery)?;
            let what: Vec<String> = what.iter().map(|w| (*w).to_string()).collect();
            let r = Restore {
                name: "",
                folder: &folder,
                what: &what,
                to,
                overwrite: false,
            };
            BK::restore(h, &target, &key, &r, &quiet, None, None)
        }
    }

    #[test]
    fn a_new_computer_gets_everything_back() {
        let lab = Lab::new("new");
        let r = lab.take().unwrap();
        assert_eq!(Lab::n(at(&r, "counts"), "recordings"), 7);
        // what takes the space adds up, and the largest files come first
        let Py::Dict(sizes) = at(&r, "sizes") else {
            panic!("no sizes: {r:?}");
        };
        let all: i64 = sizes
            .iter()
            .map(|(k, _)| Lab::n(at(&r, "sizes"), &k.to_str()))
            .sum();
        assert_eq!(all, Lab::n(&r, "bytes"));
        let Py::List(largest) = at(&r, "largest") else {
            panic!("no largest: {r:?}");
        };
        let of: Vec<i64> = largest.iter().map(|x| Lab::n(x, "bytes")).collect();
        assert!(!of.is_empty() && of.is_sorted_by(|a, b| a >= b), "{of:?}");
        assert_eq!(lab.state(), "good");
        assert!(BK::last_good(&lab.h).is_some() && BK::on(&lab.h));
        // nothing changed: next to nothing is sent
        let r = lab.take().unwrap();
        assert!(Lab::n(&r, "sent") < 60_000, "{}", Lab::n(&r, "sent"));
        // the recordings are lost with the computer; only the recovery key is left
        let original = std::fs::read(lab.dir.join("audio/rec-3.wav")).unwrap();
        std::fs::remove_dir_all(lab.dir.join("audio")).unwrap();
        std::fs::remove_file(lab.dir.join("letter.pdf")).unwrap();
        let new = home(&lab.dir, "new-home");
        let all = ["catalogue", "settings", "transcripts", "recordings"];
        let r = lab.restore(&new, &all, "").unwrap();
        assert_eq!(Lab::n(&r, "failed"), 0);
        assert_eq!(
            std::fs::read(lab.dir.join("audio/rec-3.wav")).unwrap(),
            original
        );
        assert!(lab.dir.join("letter.pdf").is_file());
        assert!(lab.dir.join("audio/rec-0.txt").is_file());
        BK::apply_pending(&new, &quiet).unwrap().unwrap();
        for f in [
            "config.yml",
            "flows/look.json",
            "flows/.history/look/1.json",
            "node.key",
            "ask-secrets.json",
            "sandbox-remote/handed/t1.json",
            "mail/me@example.com/spool/1.eml",
            "restored-from.json",
        ] {
            assert!(new.home.join(f).is_file(), "{f}");
        }
        for f in [
            "models",
            "derived",
            "clips",
            "web.token",
            "sandbox-remote/runs",
        ] {
            assert!(!new.home.join(f).exists(), "{f}");
        }
        let count = |db: &str, q: &str| -> i64 {
            fusion_db::open(new.home.join(db))
                .unwrap()
                .query_row(q, [], |r| r.get(0))
                .unwrap()
        };
        assert_eq!(count("pytts.db", "SELECT COUNT(*) FROM media"), 6);
        assert_eq!(count("flows.db", "SELECT id FROM jobs"), 7);
        // again: what's there stays
        let r = lab.restore(&new, &["recordings"], "").unwrap();
        assert_eq!((Lab::n(&r, "files"), Lab::n(&r, "skipped")), (0, 8));
    }

    /// Fusion stopped while a restored catalogue went in place: the next start does what's left, and undoes nothing.
    #[test]
    fn a_restore_stopped_going_in_place_goes_on() {
        let lab = Lab::new("halfway");
        let h = home(&lab.dir, "clean");
        let staging = h.home.join(BK::PENDING);
        let from = staging.join("catalogue");
        let so = offsite::sonic_folder(&h);
        for p in [
            from.join("catalog.db"),
            from.join("prints/1.bin"),
            from.join("sonic/part"),
            // (this one went in before it stopped)
            so.join("state.db"),
        ] {
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, "back").unwrap();
        }
        let files = ["catalog.db", "prints/1.bin", "sonic/state.db", "sonic/part"];
        let files: Vec<String> = files.iter().map(|f| format!("catalogue/{f}")).collect();
        BK::write_pending(&staging, "b", "m", "t", &files).unwrap();
        BK::apply_pending(&h, &quiet).unwrap().unwrap();
        let db = offsite::catalogue(&h).unwrap();
        for p in [
            db.clone(),
            offsite::prints_folder(&db).join("1.bin"),
            so.join("state.db"),
            so.join("restore/part"),
        ] {
            assert_eq!(
                std::fs::read(&p).ok(),
                Some(b"back".into()),
                "{}",
                p.display()
            );
        }
        assert!(!staging.exists());
    }

    /// Locking what Fusion made sends nothing again, and it comes back readable anywhere, and locked at home.
    #[test]
    fn what_is_locked_goes_in_as_itself() {
        // (the files' key is the whole process's)
        if crate::locked::tests::alone("repository::tests::what_is_locked_goes_in_as_itself")
            .unwrap()
        {
            return;
        }
        door::forget_key();
        let lab = Lab::new("locked");
        let words = bytes(3_000_000, 5);
        let there = [
            "datasets/a/v1/train.jsonl",
            "shared/One.zip",
            "tune/mine/a/m.bin",
        ];
        for (n, f) in there.iter().enumerate() {
            let p = lab.h.home.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, &words[n * 1_000_000..][..1_000_000]).unwrap();
        }
        let mail = lab.h.home.join("mail/me@example.com/spool/1.eml");
        lab.take().unwrap();
        // locked where they are
        door::use_key(BK::local_keys_of(&lab.h, "files").unwrap().secret(), true);
        for f in there {
            assert!(door::change(&lab.h.home.join(f), true).unwrap());
        }
        assert!(door::change(&mail, true).unwrap());
        let r = lab.take().unwrap();
        assert!(Lab::n(&r, "sent") < 60_000, "{}", Lab::n(&r, "sent"));
        // one that changed is sent, and only that
        let new = bytes(200_000, 6);
        door::put(lab.h.home.join(there[0]), &new).unwrap();
        let r = lab.take().unwrap();
        let sent = Lab::n(&r, "sent");
        assert!((200_000..300_000).contains(&sent), "{sent}");
        // on a computer that locks nothing they're ordinary files
        let what = ["settings", "email"];
        door::use_key(&[1; 32], false);
        let plain = home(&lab.dir, "plain");
        lab.restore(&plain, &what, "").unwrap();
        BK::apply_pending(&plain, &quiet).unwrap().unwrap();
        assert_eq!(std::fs::read(plain.home.join(there[0])).unwrap(), new);
        assert_eq!(
            std::fs::read(plain.home.join(there[2])).unwrap(),
            words[2_000_000..]
        );
        // on one that does, they're never readable on its disk; what's put elsewhere is
        door::use_key(BK::local_keys_of(&lab.h, "files").unwrap().secret(), true);
        let other = home(&lab.dir, "other");
        lab.restore(&other, &what, "").unwrap();
        BK::apply_pending(&other, &quiet).unwrap().unwrap();
        let mails = other.home.join("mail/me@example.com/spool/1.eml");
        for f in there.map(|f| other.home.join(f)).iter().chain([&mails]) {
            assert!(door::is_ours(f), "{}", f.display());
        }
        assert_eq!(door::read(other.home.join(there[0])).unwrap(), new);
        assert!(
            door::read_to_string(&mails)
                .unwrap()
                .contains("Subject: hi")
        );
        let out = lab.dir.join("out");
        lab.restore(&other, &["email"], &out.to_string_lossy())
            .unwrap();
        let mail = std::fs::read_to_string(out.join("email/me@example.com/spool/1.eml"));
        assert!(mail.unwrap().contains("Subject: hi"));
    }

    #[test]
    fn a_computer_in_use_stays_itself() {
        use std::io::Write as _;
        let lab = Lab::new("other");
        let k = *BK::local_keys_of(&lab.h, "files").unwrap().secret();
        let mut w = fusion_crypt::Writer::new(Vec::new(), &fusion_crypt::Key::new(&k)).unwrap();
        w.write_all(b"a passport").unwrap();
        let sealed = w.finish().unwrap();
        std::fs::create_dir_all(lab.h.home.join("vault/0a")).unwrap();
        std::fs::write(lab.h.home.join("vault/0a/file.pdf"), sealed).unwrap();
        lab.take().unwrap();
        let other = home(&lab.dir, "other-home");
        BK::start(&other).unwrap().unwrap();
        let c = fusion_db::open(other.home.join("pytts.db")).unwrap();
        c.execute_batch("CREATE TABLE media (path); INSERT INTO media VALUES ('/x.wav');")
            .unwrap();
        // (the same computer's name in this test: another one's folder)
        let from = lab.dir.join("drive").join(offsite::machine(&lab.h));
        std::fs::rename(from, lab.dir.join("drive/elsewhere")).unwrap();
        let target = text_of(&lab.dest, "target");
        let key = BK::open_place(&other, &target, "elsewhere", "", &lab.recovery).unwrap();
        let r = Restore {
            name: "",
            folder: "elsewhere",
            what: &["settings".to_string()],
            to: "",
            overwrite: false,
        };
        BK::restore(&other, &target, &key, &r, &quiet, None, None).unwrap();
        BK::apply_pending(&other, &quiet).unwrap();
        assert!(other.home.join("flows/look.json").is_file());
        // what's in the vault is locked with this computer's own key now
        let there = other.home.join("vault/0a/file.pdf");
        let opens = |h: &Here| {
            let k = *BK::local_keys_of(h, "files").unwrap().secret();
            let f = std::fs::File::open(&there).unwrap();
            let mut out = Vec::new();
            fusion_crypt::Opened::new(f, &fusion_crypt::Key::new(&k))
                .and_then(|mut o| o.read_to_end(&mut out))
                .map(|_| out)
        };
        assert_eq!(opens(&other).unwrap(), b"a passport");
        assert!(opens(&lab.h).is_err());
        let key = std::fs::read(other.home.join("node.key")).unwrap_or_default();
        assert_ne!(key, b"who I am");
    }

    #[test]
    fn files_that_went_stay_in_the_backup() {
        let lab = Lab::new("went");
        lab.take().unwrap();
        std::fs::remove_file(lab.dir.join("audio/rec-1.wav")).unwrap();
        let r = lab.take().unwrap();
        assert_eq!(Lab::n(at(&r, "counts"), "recordings"), 7);
        let out = lab.dir.join("out");
        lab.restore(&lab.h, &["recordings"], &out.to_string_lossy())
            .unwrap();
        let back = out.join(key_of(&lab.dir.join("audio/rec-1.wav").to_string_lossy()));
        assert_eq!(std::fs::read(back).unwrap(), bytes(301_000, 1));
    }

    #[test]
    fn damage_is_found_and_sent_again() {
        let lab = Lab::new("damage");
        lab.take().unwrap();
        let seen = verify(&lab.h, &lab.dest, true, &quiet, &For::default()).unwrap();
        assert!(Lab::n(&seen, "checked") > 0, "{seen:?}");
        assert_eq!(Lab::n(&seen, "checked"), Lab::n(&seen, "pieces"));
        let big = |lab: &Lab| {
            lab.packs()
                .into_iter()
                .max_by_key(|p| std::fs::metadata(p).unwrap().len())
                .unwrap()
        };
        // one byte turned
        let p = big(&lab);
        let mut b = std::fs::read(&p).unwrap();
        b[5000] ^= 1;
        std::fs::remove_file(&p).unwrap();
        std::fs::write(&p, &b).unwrap();
        let e = verify(&lab.h, &lab.dest, true, &quiet, &For::default()).unwrap_err();
        assert!(e.message.contains("damaged"), "{}", e.message);
        assert!(!p.exists() && BK::due(&lab.h, &lab.dest, None));
        lab.take().unwrap();
        verify(&lab.h, &lab.dest, true, &quiet, &For::default()).unwrap();
        assert_eq!(lab.state(), "good");
        // one gone altogether
        std::fs::remove_file(big(&lab)).unwrap();
        assert!(verify(&lab.h, &lab.dest, true, &quiet, &For::default()).is_err());
        lab.take().unwrap();
        verify(&lab.h, &lab.dest, true, &quiet, &For::default()).unwrap();
        let out = lab.dir.join("out");
        let r = lab
            .restore(&lab.h, &["recordings"], &out.to_string_lossy())
            .unwrap();
        assert_eq!(Lab::n(&r, "failed"), 0);
    }

    #[test]
    fn a_place_that_is_away_is_waited_for() {
        let lab = Lab::new("away");
        lab.take().unwrap();
        let drive = lab.dir.join("drive");
        std::fs::rename(&drive, lab.dir.join("unplugged")).unwrap();
        let e = lab.take().unwrap_err();
        assert_eq!(e.kind, "Away");
        assert!(!drive.exists());
        assert_eq!(lab.state(), "waiting");
        assert!(!BK::tell_now(&lab.h, &lab.dest));
        std::fs::rename(lab.dir.join("unplugged"), &drive).unwrap();
        lab.take().unwrap();
        assert_eq!(lab.state(), "good");
    }

    #[test]
    fn stopping_keeps_what_was_sent() {
        let lab = Lab::new("stop");
        let e = take(&lab.h, &lab.dest, &quiet, None, &told(&|| true));
        // (it may be done before the first look)
        if let Err(e) = e {
            assert_eq!(e.kind, "Cancelled", "{}", e.message);
        }
        lab.take().unwrap();
        verify(&lab.h, &lab.dest, true, &quiet, &For::default()).unwrap();
    }

    #[test]
    fn a_lot_goes_in_parts() {
        let lab = Lab::new("parts");
        // stopped once a first part is there
        let con = BK::state(&lab.h).unwrap();
        let did = text_of(&lab.dest, "id");
        let some = || BK::meta_get(&con, &did, "partial").truthy();
        let seen = Mutex::new(0u64);
        let tell = |read: u64, _of: u64| {
            *seen.lock().unwrap() = read;
        };
        let place = lab.dir.join("drive");
        let snapshots = || {
            let d = place
                .join(offsite::machine(&lab.h))
                .join(DIR)
                .join("snapshots");
            BK::walk(&d).unwrap().len()
        };
        let stop = || snapshots() > 0;
        let r = take_in_parts(
            &lab.h,
            &lab.dest,
            &quiet,
            Some(&tell),
            &told(&stop),
            300_000,
        );
        assert_eq!(r.unwrap_err().kind, "Cancelled");
        assert!(some());
        assert_eq!(lab.state(), "first");
        // the person stopped it: not again at once, and by itself later
        assert!(!BK::due(&lab.h, &lab.dest, None));
        assert!(BK::due(
            &lab.h,
            &lab.dest,
            Some(clock::time() + 7.0 * 3600.0)
        ));
        take_in_parts(&lab.h, &lab.dest, &quiet, None, &For::default(), 300_000).unwrap();
        // its parts are gone, the whole one is there and good
        assert_eq!(snapshots(), 1);
        assert!(!some());
        // one whose program was killed goes on at once
        assert!(!BK::due(&lab.h, &lab.dest, None));
        BK::meta_put(&con, &did, "going", &float(clock::time())).unwrap();
        assert!(BK::due(&lab.h, &lab.dest, None));
        verify(&lab.h, &lab.dest, true, &quiet, &For::default()).unwrap();
        let out = lab.dir.join("out");
        let r = lab
            .restore(&lab.h, &["recordings"], &out.to_string_lossy())
            .unwrap();
        assert_eq!((Lab::n(&r, "files"), Lab::n(&r, "failed")), (8, 0));
    }

    #[test]
    fn a_file_that_cannot_be_read_is_left_out() {
        let lab = Lab::new("unread");
        let p = lab.dir.join("audio/rec-2.wav");
        std::fs::remove_file(&p).unwrap();
        // (root reads anything: a link to nothing stands in for a file that can't be opened)
        #[cfg(unix)]
        std::os::unix::fs::symlink(lab.dir.join("nowhere"), &p).unwrap();
        let r = lab.take().unwrap();
        assert_eq!(Lab::n(at(&r, "counts"), "recordings"), 6);
        assert_eq!(Lab::n(&r, "away"), 1);
    }

    #[test]
    fn a_recovery_key_that_was_shown_stays() {
        let dir = std::env::temp_dir().join(format!("fusion-shown-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let h = home(&dir, "one");
        let place = |name: &str| {
            let target = dir.join(name).to_string_lossy().into_owned();
            crate::places::add(&h, &dict([("name", s(name)), ("target", s(target))]))
        };
        let opens = |text: &str| {
            let doc = at(&BK::local(&h).unwrap(), "doc").clone();
            BK::unlock_master(&doc, "", text).is_ok()
        };
        // a place that can't be used: the recovery key nobody saw is made again for the next
        std::fs::write(dir.join("file"), b"in the way").unwrap();
        assert!(place("file/drive").is_err());
        assert!(BK::unshown(&h));
        let made = BK::set_passphrase(&h, "correct horse", "", "").unwrap();
        let shown = text_of(&made, "recovery_key");
        assert!(opens(&shown));
        // shown with the passphrase: the first place keeps it
        assert_eq!(place("drive").unwrap().1, None);
        assert!(opens(&shown));
        crate::locked::recovery_typed(&h, &shown).unwrap();
        assert!(!crate::locked::missing(&h).contains(&"recovery"));
        // a new one is to be typed back again
        let new = BK::renew_recovery(&h).unwrap();
        assert!(opens(&new) && !opens(&shown));
        assert!(crate::locked::missing(&h).contains(&"recovery"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_new_recovery_key_ends_the_old_one() {
        let lab = Lab::new("renew");
        lab.take().unwrap();
        let new = BK::renew_recovery(&lab.h).unwrap();
        BK::set_passphrase(&lab.h, "correct horse", "", "").unwrap();
        lab.take().unwrap();
        let target = text_of(&lab.dest, "target");
        let folder = offsite::machine(&lab.h);
        let other = home(&lab.dir, "third");
        assert!(BK::open_place(&other, &target, &folder, "", &lab.recovery).is_err());
        assert!(BK::open_place(&other, &target, &folder, "", &new).is_ok());
        assert!(BK::open_place(&other, &target, &folder, "correct horse", "").is_ok());
        let t = Target::new(&lab.h, &target);
        let keys = t.files(&format!("{folder}/{DIR}/keys")).unwrap();
        assert_eq!(keys.len(), 3);
    }

    /// A drive that takes a while to answer, and refuses one pack.
    #[derive(Debug, Default)]
    struct Slow {
        kept: Memory,
        now: AtomicU64,
        most: AtomicU64,
        refused: Option<Id>,
    }

    impl ReadBackend for Slow {
        fn location(&self) -> String {
            "slow".into()
        }
        fn list_with_size(&self, tpe: FileType) -> RusticResult<Vec<(Id, u32)>> {
            self.kept.list_with_size(tpe)
        }
        fn read_full(&self, tpe: FileType, id: &Id) -> RusticResult<Bytes> {
            self.kept.read_full(tpe, id)
        }
        fn read_partial(
            &self,
            tpe: FileType,
            id: &Id,
            cacheable: bool,
            offset: u32,
            length: u32,
        ) -> RusticResult<Bytes> {
            self.kept.read_partial(tpe, id, cacheable, offset, length)
        }
        fn warmup_path(&self, _tpe: FileType, _id: &Id) -> String {
            String::new()
        }
    }

    impl WriteBackend for Slow {
        fn write_bytes(
            &self,
            tpe: FileType,
            id: &Id,
            cacheable: bool,
            content: BytesList,
        ) -> RusticResult<()> {
            let now = self.now.fetch_add(1, Ordering::SeqCst) + 1;
            self.most.fetch_max(now, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(100));
            self.now.fetch_sub(1, Ordering::SeqCst);
            if self.refused == Some(*id) {
                return Err(RusticError::new(ErrorKind::Backend, "storageQuotaExceeded"));
            }
            self.kept.write_bytes(tpe, id, cacheable, content)
        }
        fn remove(&self, tpe: FileType, id: &Id, cacheable: bool) -> RusticResult<()> {
            self.kept.remove(tpe, id, cacheable)
        }
    }

    fn gate(inner: Arc<Slow>) -> Gate {
        Gate {
            inner,
            stop: AtomicBool::new(false),
            broken: Arc::default(),
            sent: Arc::default(),
            flight: Arc::default(),
            packs_read: Mutex::default(),
            here: None,
            work: None,
        }
    }

    fn id(n: u8) -> Id {
        Id::new([n; 32])
    }

    #[test]
    fn a_remote_gets_several_packs_at_once() {
        let slow = Arc::new(Slow::default());
        let g = gate(slow.clone());
        for n in 0..10 {
            g.write_bytes(FileType::Pack, &id(n), false, vec![n; 100].into())
                .unwrap();
        }
        // one still on its way is waited for
        assert_eq!(g.read_full(FileType::Pack, &id(9)).unwrap().len(), 100);
        g.write_bytes(FileType::Index, &id(99), false, vec![1].into())
            .unwrap();
        assert_eq!(slow.most.load(Ordering::SeqCst), AT_ONCE as u64);
        assert_eq!(g.sent.load(Ordering::SeqCst), 1001);
        // the index came after every pack it's about
        let all = slow.kept.all();
        assert_eq!(all.len(), 11);
        assert_eq!(all.last().map(|x| x.0), Some(FileType::Index));
    }

    #[test]
    fn a_pack_that_did_not_get_there_is_in_no_index() {
        let slow = Arc::new(Slow {
            refused: Some(id(2)),
            ..Slow::default()
        });
        let g = gate(slow.clone());
        for n in 0..3 {
            g.write_bytes(FileType::Pack, &id(n), false, vec![n; 100].into())
                .unwrap();
        }
        for tpe in [FileType::Index, FileType::Snapshot, FileType::Pack] {
            let e = g
                .write_bytes(tpe, &id(99), false, vec![1].into())
                .unwrap_err();
            assert!(no_room(&e.display_log()), "{e}");
        }
        assert!(slow.kept.all().iter().all(|x| x.0 == FileType::Pack));
        assert_eq!(g.list_with_size(FileType::Pack).unwrap().len(), 2);
    }

    #[test]
    fn errors_say_what_to_do() {
        for (text, kind, part) in [
            (
                "write: No space left on device (os error 28)",
                "BackupError",
                "no room",
            ),
            (
                "googleapi: Error 403: storageQuotaExceeded",
                "BackupError",
                "no room",
            ),
            (
                "dial tcp: lookup x: no such host",
                "Away",
                "can't be reached",
            ),
            ("userRateLimitExceeded", "Away", "no more today"),
            ("oauth2: invalid_grant", "BackupError", "sign in again"),
        ] {
            let e = said(text, "Drive");
            assert_eq!(e.kind, kind, "{text}");
            assert!(e.message.contains(part), "{}", e.message);
        }
    }

    #[test]
    fn folders_are_in_tree_order() {
        let mut v = vec!["a.b/x", "a/x", "a-b/x", "a/b/c"];
        v.sort_by(|a, b| tree_order(a, b));
        assert_eq!(v, ["a/b/c", "a/x", "a-b/x", "a.b/x"]);
    }
}
