//! Moving Fusion's home to another folder or drive, and back (ADR-188; where it is: `fusion_config::homeplace`).
//!
//! - **To another disk** it's a copy in two passes. The first runs while Fusion does ([`copy`]): every file but the
//!   databases, each read back from the drive and compared before it counts as copied, and written down in a list in the
//!   new folder (`.moving.jsonl`), so a stopped copy goes on where it was. The last ([`finish`]) runs as Fusion starts, with
//!   nothing open: what changed since, and the databases. Only then is the new folder marked as the home and the address
//!   turned into a link to it.
//! - **On the same disk** the folder is renamed. Nothing is copied.
//! - **The old folder stays** as it was, renamed to `<address>.before-move-<time>`, with a note in it saying where the
//!   home went. It's deleted when the person says so ([`forget_old`]).
//! - **At every moment one of the two is whole.** A crash, a full disk or a drive pulled out leaves the home where it was;
//!   once the switch has begun, `homeplace::settle` finishes it at the next start.

use std::collections::{BTreeMap, HashMap};
use std::fs::{File, Metadata};
use std::io::{self, BufRead as _, Read, Seek as _, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use fusion_config::homeplace::{self as H, LEFT, MARK, MOVING, Place, State};
use fusion_reads::storage::disk_free;
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};

use crate::repository::size_text;

/// The list of what's copied, in the new folder until the move is done.
const LIST: &str = ".moving.jsonl";
/// The end of the name of a file that's still being copied.
const PART: &str = ".fusion-moving";
/// The folders homes left behind, in the home.
const OLD: &str = "old-homes.json";
/// The folder made in a folder that has other things in it.
const NAME: &str = "Fusion";
/// Left free on the drive beside the copy.
const SPARE: u64 = 500 << 20;
const BLOCK: usize = 1 << 20;
/// Fusion's own names at the top of the home that aren't copied: how a move is, and the lock held while it ends (empty, made
/// again where it's needed; Windows lets nobody read it while it's held).
const APART: [&str; 4] = [MOVING, MARK, LEFT, fusion_db::TURN];

type Result<T> = std::result::Result<T, String>;

/// Told how many bytes are done, of how many.
pub type Progress<'a> = &'a dyn Fn(u64, u64);

fn at_path(p: &Path) -> impl Fn(io::Error) -> String + '_ {
    move |e| said(&e, p)
}

fn said(e: &io::Error, p: &Path) -> String {
    match e.kind() {
        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => {
            "the drive is full. Free some room on it, or choose another folder".into()
        }
        _ => format!("{}: {e}", p.display()),
    }
}

fn now() -> f64 {
    fusion_catalogue::clock::time()
}

/// Where a move is, in the home.
#[derive(Debug, Clone, PartialEq)]
pub struct Moving {
    pub id: String,
    /// The folder the home goes to.
    pub to: PathBuf,
    /// Only renamed: it's on the same disk.
    pub rename: bool,
    /// `copying`, `ready` (the last of it waits for a restart) or `stopped`.
    pub stage: String,
    /// Why it stopped.
    pub error: String,
    pub done: u64,
    pub total: u64,
}

impl Moving {
    pub fn load(home: &Path) -> Option<Moving> {
        let v = H::read(&home.join(MOVING)).ok()??;
        let text = |k: &str| v[k].as_str().unwrap_or_default().to_string();
        Some(Moving {
            id: v["id"].as_str()?.into(),
            to: PathBuf::from(v["to"].as_str()?),
            rename: v["rename"].as_bool().unwrap_or(false),
            stage: text("stage"),
            error: text("error"),
            done: v["done"].as_u64().unwrap_or(0),
            total: v["total"].as_u64().unwrap_or(0),
        })
    }

    pub fn save(&self, home: &Path) -> Result<()> {
        let p = home.join(MOVING);
        H::write(
            &p,
            &json!({
                "id": self.id, "to": self.to.to_string_lossy(), "rename": self.rename, "stage": self.stage,
                "error": self.error, "done": self.done, "total": self.total,
            }),
        )
        .map_err(at_path(&p))
    }

    /// The folder the copy is made in: the new one, or one beside the address when the home comes back to it.
    fn folder(&self, address: &Path) -> PathBuf {
        if self.to == address {
            H::arriving(address)
        } else {
            self.to.clone()
        }
    }
}

/// A new id for a home.
fn new_id() -> Result<String> {
    let mut b = [0u8; 12];
    getrandom::fill(&mut b).map_err(|e| format!("no random numbers from the system: {e}"))?;
    Ok(hex(&b))
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}

/// What a move would do, for the person to say yes to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    pub to: PathBuf,
    pub rename: bool,
    /// What the home takes.
    pub bytes: u64,
    /// Free on the drive now.
    pub free: Option<u64>,
}

impl Plan {
    pub fn to_json(&self) -> Value {
        json!({
            "to": self.to.to_string_lossy(), "rename": self.rename, "bytes": self.bytes, "free": self.free,
            "drive": H::called(&self.to),
        })
    }
}

fn real(p: &Path) -> io::Result<PathBuf> {
    let p = std::fs::canonicalize(p)?;
    #[cfg(windows)]
    let p = fusion_config::win::plain(&p);
    Ok(p)
}

/// The home's folder as it is now, and its address. An error when it isn't there.
fn places(home: &Path) -> Result<(PathBuf, PathBuf)> {
    let address = H::address(home);
    match H::look(home).map_err(at_path(home))? {
        State::Missing { to } => Err(H::missing(&to)),
        _ => Ok((real(&address).map_err(at_path(&address))?, address)),
    }
}

/// Things a system keeps at the top of a drive or a folder: with only these, it's empty.
fn is_systems(name: &str) -> bool {
    matches!(
        name,
        ".DS_Store" | ".localized" | "desktop.ini" | "Thumbs.db" | "lost+found"
    ) || name.starts_with(".Trash")
        || name.starts_with(".Spotlight")
        || name.starts_with(".fseventsd")
        || name.starts_with(".TemporaryItems")
        || name == "System Volume Information"
        || name == "$RECYCLE.BIN"
}

fn names(dir: &Path) -> io::Result<Vec<String>> {
    std::fs::read_dir(dir)?
        .map(|e| Ok(e?.file_name().to_string_lossy().into_owned()))
        .collect()
}

#[cfg(unix)]
pub(crate) fn device(p: &Path) -> Option<u64> {
    use std::os::unix::fs::MetadataExt as _;
    std::fs::metadata(p).ok().map(|m| m.dev())
}

#[cfg(not(unix))]
pub(crate) fn device(p: &Path) -> Option<u64> {
    fusion_config::win::file_ids(p, true)
        .map(|(dev, _, _)| dev)
        .ok()
}

/// Whether the drive a folder is on can hold a home: private files, links and locks. The folder must be there.
fn fits(dir: &Path) -> Result<()> {
    if let Ok(Some(_)) = fusion_catalogue::dbcare::risky_place(&dir.join("x.db").to_string_lossy())
    {
        return Err(format!(
            "{} is in a synced folder or on a network drive, where databases get damaged. Choose a folder on a disk \
             that's connected to this computer",
            dir.display()
        ));
    }
    let t = dir.join(format!(".fusion-try-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&t);
    std::fs::create_dir(&t).map_err(|e| format!("Fusion can't write in {}: {e}", dir.display()))?;
    let ok = tried(&t);
    let _ = std::fs::remove_dir_all(&t);
    match ok {
        Ok(true) => Ok(()),
        Ok(false) => Err(format!(
            "the drive {} is on can't keep files private or can't hold links (exFAT and FAT can't). Erase it as APFS on \
             a Mac, NTFS on Windows or ext4 on Linux, or choose another",
            dir.display()
        )),
        Err(e) => Err(format!("Fusion can't use {}: {e}", dir.display())),
    }
}

fn tried(t: &Path) -> io::Result<bool> {
    let f = t.join("file");
    let file = File::create(&f)?;
    let locks = file.try_lock().is_ok();
    #[cfg(unix)]
    if locks {
        use std::os::unix::fs::PermissionsExt as _;
        for mode in [0o600, 0o644] {
            std::fs::set_permissions(&f, std::fs::Permissions::from_mode(mode))?;
            if std::fs::metadata(&f)?.permissions().mode() & 0o777 != mode {
                return Ok(false);
            }
        }
        if std::os::unix::fs::symlink("file", t.join("link")).is_err() {
            return Ok(false);
        }
    }
    Ok(locks)
}

/// What it takes to move the home to `folder`: checked, nothing changed. A folder with other things in it gets one called
/// Fusion in it.
pub fn plan(home: &Path, folder: &Path) -> Result<Plan> {
    let (from, address) = places(home)?;
    if !folder.is_absolute() {
        return Err(format!(
            "give the folder's whole path ({} isn't one)",
            folder.display()
        ));
    }
    let moved = from != address;
    // (the address by its own name: it's a link while the home is away)
    let named = match (folder.parent().map(real), folder.file_name()) {
        (Some(Ok(up)), Some(name)) => up.join(name),
        _ => folder.to_path_buf(),
    };
    let to = if named == address {
        if !moved {
            return Err("Fusion's folder is there already".into());
        }
        address.clone()
    } else {
        target(&from, folder)?
    };
    let up = to.parent().ok_or("that isn't a folder")?;
    let up = real(up).map_err(|_| {
        format!(
            "{} isn't there. Make it first, or choose another folder",
            up.display()
        )
    })?;
    if to != address && (up.starts_with(&from) || up.starts_with(&address)) {
        return Err("that folder is inside Fusion's own. Choose one outside it".into());
    }
    // (in an old folder it would be in the way of deleting that)
    if to != address
        && let Some(old) = up
            .ancestors()
            .find(|a| a.join(LEFT).exists() || H::id_of(a).is_some())
    {
        return Err(format!(
            "{} is an old Fusion folder. Delete it in Settings › Storage first, or choose another folder",
            old.display()
        ));
    }
    fits(&up)?;
    let rename = device(&up).is_some() && device(&up) == device(&from);
    let bytes = weigh(&from);
    let free = disk_free(&up);
    if !rename && free.is_some_and(|f| f < bytes + SPARE) {
        return Err(format!(
            "Fusion's folder takes {} and there's {} free there. It needs {}",
            size_text(bytes),
            size_text(free.unwrap_or(0)),
            size_text(bytes + SPARE)
        ));
    }
    Ok(Plan {
        to,
        rename,
        bytes,
        free,
    })
}

fn target(from: &Path, folder: &Path) -> Result<PathBuf> {
    if !folder.exists() {
        let (Some(up), Some(name)) = (folder.parent(), folder.file_name()) else {
            return Err("that isn't a folder".into());
        };
        return Ok(real(up).unwrap_or_else(|_| up.to_path_buf()).join(name));
    }
    let folder = real(folder).map_err(at_path(folder))?;
    if !folder.is_dir() {
        return Err(format!("{} isn't a folder", folder.display()));
    }
    if folder == from {
        return Err("Fusion's folder is there already".into());
    }
    let left = |d: &Path| -> Result<Vec<String>> {
        Ok(names(d)
            .map_err(at_path(d))?
            .into_iter()
            .filter(|n| !is_systems(n))
            .collect())
    };
    let top = folder
        .parent()
        .is_none_or(|up| device(up) != device(&folder));
    if !top && left(&folder)?.is_empty() {
        return Ok(folder);
    }
    let inner = folder.join(NAME);
    if inner.exists() {
        let there = left(&inner)?;
        if inner == *from {
            return Err("Fusion's folder is there already".into());
        }
        if !there.is_empty() {
            return Err(format!(
                "{} is there already, with things in it. Choose another folder, or to use a Fusion folder that's already \
                 there, run: fusion home use FOLDER",
                inner.display()
            ));
        }
    }
    Ok(inner)
}

/// Begin a move: it's only written down. [`copy`] does the first of it, [`finish`] the last.
pub fn begin(home: &Path, folder: &Path) -> Result<Moving> {
    if let Some(m) = Moving::load(home) {
        return Err(format!(
            "a move to {} has begun. Let it finish, or stop it first",
            m.to.display()
        ));
    }
    let p = plan(home, folder)?;
    let (from, _) = places(home)?;
    let id = match H::id_of(&from).filter(|_| p.rename) {
        Some(id) => id,
        None => new_id()?,
    };
    let m = Moving {
        id,
        to: p.to,
        rename: p.rename,
        stage: if p.rename { "ready" } else { "copying" }.into(),
        error: String::new(),
        done: 0,
        total: p.bytes,
    };
    m.save(home)?;
    Ok(m)
}

/// The new folder of a copy, with the list in it. Made now, or a stopped move's own.
fn open_folder(m: &Moving, address: &Path) -> Result<PathBuf> {
    let to = m.folder(address);
    let list = to.join(LIST);
    let id = File::open(&list)
        .ok()
        .and_then(|f| io::BufReader::new(f).lines().next()?.ok())
        .and_then(|l| serde_json::from_str::<Value>(&l).ok())
        .and_then(|v| v["id"].as_str().map(str::to_string));
    if id.as_deref() == Some(&m.id) {
        return Ok(to);
    }
    let up = to.parent().unwrap_or(&to);
    if !up.is_dir() {
        return Err(format!(
            "{} isn't there. Connect it, then go on",
            H::called(&to)
        ));
    }
    if to.exists()
        && names(&to)
            .map_err(at_path(&to))?
            .iter()
            .any(|n| !is_systems(n))
    {
        return Err(format!(
            "{} has other things in it now. Stop the move and choose another folder",
            to.display()
        ));
    }
    std::fs::create_dir_all(&to).map_err(at_path(&to))?;
    private(&to);
    std::fs::write(&list, format!("{}\n", json!({"id": m.id}))).map_err(at_path(&list))?;
    Ok(to)
}

fn private(dir: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    }
    #[cfg(not(unix))]
    let _ = dir;
}

/// A file as it was when it was copied: its size and times.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Look {
    size: u64,
    written: u128,
    /// When anything about it changed (its content, though its time was set back).
    changed: i128,
}

fn look(m: &Metadata) -> Look {
    #[cfg(unix)]
    let changed = {
        use std::os::unix::fs::MetadataExt as _;
        i128::from(m.ctime()) * 1_000_000_000 + i128::from(m.ctime_nsec())
    };
    #[cfg(not(unix))]
    let changed = 0;
    Look {
        size: m.len(),
        written: m
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_nanos()),
        changed,
    }
}

/// What a file takes on its disk (a file with holes takes less than its size).
fn taken(m: &Metadata) -> u64 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        (m.blocks() * 512).min(m.len())
    }
    #[cfg(not(unix))]
    m.len()
}

enum Kind {
    Folder,
    File,
    Link,
}

struct Found {
    /// Its path in the home.
    rel: PathBuf,
    kind: Kind,
    meta: Metadata,
}

/// Everything in a home, folders before what's in them. Links are links; sockets and pipes are left out.
fn walk(root: &Path, each: &mut dyn FnMut(Found) -> Result<()>) -> Result<()> {
    let mut left = vec![PathBuf::new()];
    while let Some(dir) = left.pop() {
        let at = root.join(&dir);
        let list = match std::fs::read_dir(&at) {
            Ok(l) => l,
            // (gone since it was seen: Fusion is at work in the first pass)
            Err(e) if e.kind() == io::ErrorKind::NotFound && !dir.as_os_str().is_empty() => {
                continue;
            }
            Err(e) => return Err(said(&e, &at)),
        };
        for e in list {
            let e = e.map_err(at_path(&at))?;
            let name = e.file_name();
            let text = name.to_string_lossy();
            if dir.as_os_str().is_empty() && APART.contains(&text.as_ref()) {
                continue;
            }
            let rel = dir.join(&name);
            let meta = match std::fs::symlink_metadata(e.path()) {
                Ok(m) => m,
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(x) => return Err(said(&x, &e.path())),
            };
            let kind = if meta.file_type().is_symlink() {
                Kind::Link
            } else if meta.is_dir() {
                left.push(rel.clone());
                Kind::Folder
            } else if meta.is_file() {
                Kind::File
            } else {
                continue;
            };
            each(Found { rel, kind, meta })?;
        }
    }
    Ok(())
}

/// What a home takes on its disk.
pub fn weigh(home: &Path) -> u64 {
    let mut all = 0;
    let _ = walk(home, &mut |f| {
        if matches!(f.kind, Kind::File) {
            all += taken(&f.meta);
        }
        Ok(())
    });
    all
}

/// A database Fusion may have open, or a file SQLite keeps beside one. These wait for the last pass; in the first they
/// mustn't even be opened: closing one here would drop SQLite's own locks on it.
fn is_database(rel: &Path) -> bool {
    if rel.components().any(|c| c.as_os_str() == "before-updates") {
        return false;
    }
    let name = rel.file_name().unwrap_or_default().to_string_lossy();
    let name = ["-wal", "-shm", "-journal"]
        .iter()
        .find_map(|e| name.strip_suffix(e))
        .unwrap_or(&name)
        .to_lowercase();
    [".db", ".sqlite", ".sqlite3", ".db3"]
        .iter()
        .any(|e| name.ends_with(e))
}

/// What's copied and checked: each file's look when it was, by its path in the home.
struct Copied {
    done: HashMap<PathBuf, Look>,
    list: File,
}

/// A path as text that gives the same path back, UTF-8 or not.
fn written(rel: &Path) -> String {
    hex(rel.as_os_str().as_encoded_bytes())
}

fn unwritten(t: &str) -> Option<PathBuf> {
    let bytes: Option<Vec<u8>> = (0..t.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(t.get(i..i + 2)?, 16).ok())
        .collect();
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt as _;
        Some(PathBuf::from(std::ffi::OsString::from_vec(bytes?)))
    }
    #[cfg(not(unix))]
    String::from_utf8(bytes?).ok().map(PathBuf::from)
}

impl Copied {
    fn open(folder: &Path) -> Result<Copied> {
        let p = folder.join(LIST);
        let mut done = HashMap::new();
        let mut ends = true;
        for line in std::fs::read(&p)
            .map_err(at_path(&p))?
            .split_inclusive(|b| *b == b'\n')
        {
            ends = line.ends_with(b"\n");
            // (a line cut short by a crash is a file that's copied again)
            let Ok(v) = serde_json::from_slice::<Value>(line) else {
                continue;
            };
            let Some(rel) = v["f"].as_str().and_then(unwritten) else {
                continue;
            };
            let n = |k: &str| v[k].as_str().and_then(|t| t.parse::<i128>().ok());
            if let (Some(size), Some(w), Some(c)) = (v["s"].as_u64(), n("w"), n("c")) {
                done.insert(
                    rel,
                    Look {
                        size,
                        written: u128::try_from(w).unwrap_or(0),
                        changed: c,
                    },
                );
            } else {
                done.remove(&rel);
            }
        }
        let mut list = File::options().append(true).open(&p).map_err(at_path(&p))?;
        if !ends {
            list.write_all(b"\n").map_err(at_path(&p))?;
        }
        Ok(Copied { done, list })
    }

    /// Whether the file is there as it is now.
    fn has(&self, folder: &Path, f: &Found) -> bool {
        self.done.get(&f.rel) == Some(&look(&f.meta))
            && std::fs::symlink_metadata(folder.join(&f.rel))
                .is_ok_and(|m| m.is_file() && m.len() == f.meta.len())
    }

    fn note(&mut self, rel: &Path, l: Look) -> io::Result<()> {
        let v = json!({
            "f": written(rel), "s": l.size, "w": l.written.to_string(), "c": l.changed.to_string(),
        });
        self.list.write_all(format!("{v}\n").as_bytes())?;
        self.done.insert(rel.to_path_buf(), l);
        Ok(())
    }

    fn gone(&mut self, rel: &Path) -> io::Result<()> {
        self.list
            .write_all(format!("{}\n", json!({"f": written(rel)})).as_bytes())?;
        self.done.remove(rel);
        Ok(())
    }
}

/// What's read from this file comes from the disk, and what's written isn't kept in memory.
fn past_memory(f: &File) {
    #[cfg(target_vendor = "apple")]
    let _ = rustix::fs::fcntl_nocache(f, true);
    #[cfg(any(target_os = "linux", target_os = "android"))]
    let _ = rustix::fs::fadvise(f, 0, None, rustix::fs::Advice::DontNeed);
    #[cfg(not(any(target_vendor = "apple", target_os = "linux", target_os = "android")))]
    let _ = f;
}

/// On the disk. (On a Mac `sync_all` also empties the drive's own memory, which takes too long for each of many files:
/// that's done once, at the end.)
fn on_disk(f: &File) -> io::Result<()> {
    #[cfg(unix)]
    return rustix::fs::fsync(f).map_err(io::Error::from);
    #[cfg(not(unix))]
    f.sync_all()
}

/// The bytes of a file, one block after another; their sum.
fn summed(f: &mut File, mut each: impl FnMut(&[u8]) -> io::Result<()>) -> io::Result<[u8; 32]> {
    let mut sum = Sha256::new();
    let mut block = vec![0u8; BLOCK];
    loop {
        // (whole blocks, so that holes are found in the same places)
        let mut n = 0;
        while n < block.len() {
            match f.read(&mut block[n..]) {
                Ok(0) => break,
                Ok(more) => n += more,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        if n == 0 {
            return Ok(sum.finalize().into());
        }
        sum.update(&block[..n]);
        each(&block[..n])?;
    }
}

/// Copy a file, then read the copy back from its disk and compare. None: it changed while it was read.
fn copy_file(from: &Path, to: &Path, stop: &dyn Fn() -> bool) -> io::Result<Option<Look>> {
    let mut part = to.as_os_str().to_os_string();
    part.push(PART);
    let part = PathBuf::from(part);
    let mut source = File::open(from)?;
    let before = source.metadata()?;
    let made = (|| {
        let mut out = File::create(&part)?;
        #[cfg(target_vendor = "apple")]
        past_memory(&out);
        let first = summed(&mut source, |b| {
            if stop() {
                return Err(io::ErrorKind::Interrupted.into());
            }
            if b.len() == BLOCK && b.iter().all(|x| *x == 0) {
                // (a hole stays a hole)
                return out.seek_relative(b.len().cast_signed() as i64);
            }
            out.write_all(b)
        })?;
        let size = out.stream_position()?;
        out.set_len(size)?;
        out.set_permissions(before.permissions())?;
        if let Ok(t) = before.modified() {
            out.set_times(std::fs::FileTimes::new().set_modified(t))?;
        }
        on_disk(&out)?;
        past_memory(&out);
        let mut again = File::open(&part)?;
        past_memory(&again);
        if summed(&mut again, |_| Ok(()))? != first {
            return Err(io::Error::other(
                "what was written isn't what the drive gives back. The drive may be failing",
            ));
        }
        std::fs::rename(&part, to)
    })();
    if let Err(e) = made {
        let _ = std::fs::remove_file(&part);
        return Err(e);
    }
    let l = look(&before);
    Ok((look(&std::fs::metadata(from)?) == l).then_some(l))
}

fn copy_link(from: &Path, to: &Path) -> io::Result<()> {
    let target = std::fs::read_link(from)?;
    if std::fs::read_link(to).is_ok_and(|t| t == target) {
        return Ok(());
    }
    clear(to)?;
    H::link(to, &target)
}

/// Take away what's at a path in the new folder.
fn clear(p: &Path) -> io::Result<()> {
    match std::fs::symlink_metadata(p) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
        Ok(m) if m.file_type().is_symlink() => H::unlink(p),
        Ok(m) if m.is_dir() => std::fs::remove_dir_all(p),
        Ok(_) => std::fs::remove_file(p),
    }
}

/// One pass over the home. `last`: nothing else is at work in it, so everything must come out whole.
fn pass(
    from: &Path,
    folder: &Path,
    last: bool,
    total: u64,
    stop: &dyn Fn() -> bool,
    progress: Progress,
) -> Result<u64> {
    let mut copied = Copied::open(folder)?;
    let mut done = 0;
    let mut folders: Vec<(PathBuf, Metadata)> = Vec::new();
    let mut seen: BTreeMap<PathBuf, bool> = BTreeMap::new();
    walk(from, &mut |f| {
        if stop() {
            return Err(String::new());
        }
        let (a, b) = (from.join(&f.rel), folder.join(&f.rel));
        if last {
            seen.insert(f.rel.clone(), true);
        }
        match f.kind {
            Kind::Folder => {
                if std::fs::symlink_metadata(&b).is_ok_and(|m| !m.is_dir()) {
                    clear(&b).map_err(at_path(&b))?;
                }
                std::fs::create_dir_all(&b).map_err(at_path(&b))?;
                folders.push((b, f.meta));
            }
            Kind::Link => match copy_link(&a, &b) {
                Err(e) if !last && e.kind() == io::ErrorKind::NotFound => {}
                r => r.map_err(at_path(&b))?,
            },
            Kind::File if !last && is_database(&f.rel) => {}
            Kind::File => {
                let weight = taken(&f.meta);
                if !copied.has(folder, &f) {
                    if std::fs::symlink_metadata(&b).is_ok_and(|m| !m.is_file()) {
                        clear(&b).map_err(at_path(&b))?;
                    }
                    match copy_file(&a, &b, stop) {
                        Ok(Some(l)) => copied.note(&f.rel, l).map_err(at_path(folder))?,
                        // (it's being written: the last pass has it)
                        Ok(None) if !last => return Ok(()),
                        Ok(None) => {
                            return Err(format!(
                                "{} changed while it was copied. Close whatever is using it and try again",
                                a.display()
                            ));
                        }
                        Err(e) if e.kind() == io::ErrorKind::NotFound && !last && !a.exists() => {
                            return Ok(());
                        }
                        Err(e) => return Err(said(&e, &a)),
                    }
                }
                done += weight;
                progress(done, total.max(done));
            }
        }
        Ok(())
    })?;
    if last {
        // what was deleted from the home since the first pass
        let gone: Vec<PathBuf> = copied
            .done
            .keys()
            .filter(|rel| !seen.contains_key(*rel))
            .cloned()
            .collect();
        for rel in gone {
            let p = folder.join(&rel);
            clear(&p).map_err(at_path(&p))?;
            copied.gone(&rel).map_err(at_path(folder))?;
        }
        extra(folder, &seen)?;
        // (the deepest first: a folder may be one that can't be written in)
        for (p, m) in folders.iter().rev() {
            std::fs::set_permissions(p, m.permissions()).map_err(at_path(p))?;
        }
        copied.list.sync_all().map_err(at_path(folder))?;
        H::sync_folder(Some(folder));
    }
    Ok(done)
}

/// Links and folders of the new folder that the home doesn't have any more.
fn extra(folder: &Path, seen: &BTreeMap<PathBuf, bool>) -> Result<()> {
    let mut gone = Vec::new();
    walk(folder, &mut |f| {
        if !seen.contains_key(&f.rel) && f.rel != Path::new(LIST) {
            gone.push(f.rel);
        }
        Ok(())
    })?;
    for rel in gone {
        let p = folder.join(rel);
        clear(&p).map_err(at_path(&p))?;
    }
    Ok(())
}

/// The first pass, while Fusion works: everything but the databases. It ends with the move `ready` for the last one, or
/// `stopped` with why. `Ok(false)`: `stop` was asked for.
pub fn copy(home: &Path, stop: &AtomicBool, progress: Progress) -> Result<bool> {
    let Some(mut m) = Moving::load(home) else {
        return Err("no move has begun".into());
    };
    if m.stage == "ready" {
        return Ok(true);
    }
    m.stage = "copying".into();
    m.error.clear();
    m.save(home)?;
    let stopped = || stop.load(Ordering::Relaxed);
    let done = places(home).and_then(|(from, address)| {
        let folder = open_folder(&m, &address)?;
        m.total = weigh(&from);
        let r = pass(&from, &folder, false, m.total, &stopped, progress);
        // (an error of the drive's own words, when it's the drive that went)
        if r.is_err() && !stopped() && !folder.join(LIST).exists() {
            return Err(format!(
                "{} isn't connected any more. Connect it, then go on: what was copied stays",
                H::called(&folder)
            ));
        }
        r
    });
    // (stopped by the person: `cancel` has taken it away, or will)
    if stopped() || Moving::load(home).is_none() {
        return Ok(false);
    }
    match done {
        Ok(n) => {
            m.done = n;
            m.stage = "ready".into();
            m.save(home)?;
            Ok(true)
        }
        Err(e) => {
            m.stage = "stopped".into();
            m.error.clone_from(&e);
            m.save(home)?;
            Err(e)
        }
    }
}

/// The databases of a home (of every namespace in it), to see whether something has one open.
fn databases(home: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let _ = walk(home, &mut |f| {
        let name = f.rel.to_string_lossy();
        if matches!(f.kind, Kind::File)
            && is_database(&f.rel)
            && !name.ends_with("-shm")
            && !name.ends_with("-wal")
        {
            out.push(home.join(&f.rel).to_string_lossy().into_owned());
        }
        Ok(())
    });
    out
}

/// The last of a move: what changed since the first pass, the databases, and the switch. For a program that's starting,
/// before it opens anything. `Ok(Some(_))`: what was done. An error: the home is where it was, and goes on being used.
pub fn finish(home: &Path) -> Result<Option<String>> {
    let Some(mut m) = Moving::load(home).filter(|m| m.stage == "ready") else {
        return Ok(None);
    };
    let (from, address) = places(home)?;
    if from == m.to {
        // (switched, and stopped before it was noted)
        tidy(home);
        let _ = std::fs::remove_file(from.join(MOVING));
        return Ok(Some(format!(
            "Fusion's folder is in {} now",
            from.display()
        )));
    }
    // (another program of Fusion's at work here: a transcription in a terminal, say. The copy waits for the next start)
    let mut users = fusion_catalogue::dbcare::any_in_use(&databases(&from));
    users.sort();
    users.dedup();
    if !users.is_empty() {
        m.error = format!(
            "something else is using Fusion's databases ({}). Close it, then finish the move",
            users.join("; ")
        );
        m.save(home)?;
        return Err(m.error);
    }
    let lock = H::lock_file(&address);
    let held = File::create(&lock).map_err(at_path(&lock))?;
    held.lock().map_err(at_path(&lock))?;
    let out = last(home, &from, &address, &mut m);
    if let Err(e) = &out
        && Moving::load(home).is_some()
    {
        m.stage = "stopped".into();
        m.error.clone_from(e);
        let _ = m.save(home);
    }
    drop(held);
    let _ = std::fs::remove_file(&lock);
    out.map(Some)
}

/// What tells that a database was written to: its size and time, and its log's.
fn stamps(dbs: &[String]) -> Vec<Option<(u64, SystemTime)>> {
    dbs.iter()
        .flat_map(|db| [db.clone(), format!("{db}-wal")])
        .map(|p| {
            let m = std::fs::metadata(p).ok().filter(|m| m.len() > 0)?;
            Some((m.len(), m.modified().ok()?))
        })
        .collect()
}

fn last(home: &Path, from: &Path, address: &Path, m: &mut Moving) -> Result<String> {
    let mut alone = Some(
        fusion_db::turn(from, true, Duration::from_secs(30))
            .map_err(|e| format!("the clipboard history is being written: {e}"))?,
    );
    // (Windows doesn't rename a folder while a file in it is open: the lock is let go just before the switch)
    let mut let_go = || {
        if cfg!(windows) {
            drop(alone.take());
        }
    };
    let was = H::id_of(from);
    let mut p = Place {
        id: m.id.clone(),
        to: m.to.clone(),
        from: from.to_path_buf(),
        from_id: was.clone(),
        kept: None,
        done: false,
    };
    let old = if m.rename {
        let mark = from.join(MARK);
        H::write(&mark, &json!({"id": m.id})).map_err(at_path(&mark))?;
        p.save(address).map_err(at_path(address))?;
        let_go();
        if from != address && m.to != address {
            let moved = (|| {
                if m.to.is_dir() {
                    std::fs::remove_dir(&m.to)?;
                }
                std::fs::rename(from, &m.to)
            })();
            if let Err(e) = moved {
                // (still where it was: `settle` says so)
                H::settle(home).map_err(at_path(address))?;
                return Err(said(&e, &m.to));
            }
        }
        None
    } else {
        let folder = open_folder(m, address)?;
        let shown = std::cell::Cell::new(Instant::now());
        let total = weigh(from);
        let (state, at) = (m.clone(), home.to_path_buf());
        let dbs = databases(from);
        let mut tries = 0;
        loop {
            let before = stamps(&dbs);
            pass(from, &folder, true, total, &|| false, &|done, total| {
                // (read by the web app's service, which says how far it is)
                if shown.get().elapsed() > Duration::from_secs(1) {
                    shown.set(Instant::now());
                    let _ = Moving {
                        done,
                        total,
                        ..state.clone()
                    }
                    .save(&at);
                }
            })?;
            // (a program that began just before the lock was taken may have written meanwhile)
            if stamps(&dbs) == before {
                break;
            }
            tries += 1;
            if tries == 10 {
                return Err("something else keeps writing to Fusion's databases. Close it, then go on with the move".into());
            }
            std::thread::sleep(Duration::from_millis(300));
        }
        let old = if from == address {
            let stamp = crate::backup::stamp_name(now());
            let name = address.file_name().unwrap_or_default().to_string_lossy();
            let kept = address.with_file_name(format!("{name}.before-move-{stamp}"));
            p.kept = Some(kept.clone());
            kept
        } else {
            from.to_path_buf()
        };
        let mut olds = old_homes(from);
        olds.retain(|o| o["path"] != json!(old.to_string_lossy()));
        olds.push(json!({"path": old.to_string_lossy(), "at": now(), "bytes": total}));
        let list = folder.join(OLD);
        H::write(&list, &json!(olds)).map_err(at_path(&list))?;
        // from here on the new folder is the home
        let mark = folder.join(MARK);
        H::write(&mark, &json!({"id": m.id})).map_err(at_path(&mark))?;
        p.save(address).map_err(at_path(address))?;
        Some(old)
    };
    let_go();
    H::settle(home).map_err(|e| {
        if !m.rename {
            // (the copy isn't the home)
            let _ = std::fs::remove_file(m.folder(address).join(MARK));
        }
        format!(
            "Fusion's folder couldn't be put there, so it stays where it was: {}",
            said(&e, address)
        )
    })?;
    tidy(home);
    let real = real(address).map_err(at_path(address))?;
    let _ = std::fs::remove_file(real.join(LIST));
    let _ = std::fs::remove_file(real.join(MOVING));
    Ok(match old {
        Some(old) => format!(
            "Fusion's folder is in {} now, every file checked. The old one is kept in {} until you delete it",
            real.display(),
            old.display()
        ),
        None => format!("Fusion's folder is in {} now", real.display()),
    })
}

fn old_homes(home: &Path) -> Vec<Value> {
    H::read(&home.join(OLD))
        .ok()
        .flatten()
        .and_then(|v| v.as_array().cloned())
        .unwrap_or_default()
}

/// Say in each folder the home left that it isn't the home any more. (Also after a switch that `settle` finished.)
pub fn tidy(home: &Path) {
    let Ok(here) = real(home) else {
        return;
    };
    for o in old_homes(home) {
        let old = PathBuf::from(o["path"].as_str().unwrap_or_default());
        if !old.is_dir() || real(&old).is_ok_and(|r| r == here) || old.join(LEFT).exists() {
            continue;
        }
        let note = json!({"to": here.to_string_lossy(), "at": o["at"]});
        if H::write(&old.join(LEFT), &note).is_ok() {
            let _ = std::fs::remove_file(old.join(MARK));
            let _ = std::fs::remove_file(old.join(MOVING));
        }
    }
    let _ = std::fs::remove_file(here.join(LIST));
}

/// Stop a move that hasn't switched, and take away what it copied. The home stays where it is.
pub fn cancel(home: &Path) -> Result<()> {
    let Some(m) = Moving::load(home) else {
        return Ok(());
    };
    let (_, address) = places(home)?;
    let p = home.join(MOVING);
    std::fs::remove_file(&p).map_err(at_path(&p))?;
    let folder = m.folder(&address);
    // (only a folder this move made or found empty: its list says so)
    let ours = File::open(folder.join(LIST))
        .ok()
        .and_then(|f| io::BufReader::new(f).lines().next()?.ok())
        .is_some_and(|l| l.contains(&m.id));
    if !m.rename && ours && H::id_of(&folder).is_none() {
        std::fs::remove_dir_all(&folder).map_err(at_path(&folder))?;
    }
    Ok(())
}

/// Delete a folder the home left. Only one that's in the list, isn't the home, and says itself that it was left.
pub fn forget_old(home: &Path, path: &str) -> Result<()> {
    let (here, _) = places(home)?;
    let mut olds = old_homes(home);
    let Some(i) = olds.iter().position(|o| o["path"] == path) else {
        return Err("that isn't one of Fusion's old folders".into());
    };
    let old = PathBuf::from(path);
    if old.exists() {
        let r = real(&old).map_err(at_path(&old))?;
        if r == here || here.starts_with(&r) || H::id_of(&r).is_some() || !r.join(LEFT).exists() {
            return Err(format!(
                "{} looks like it's in use, so it wasn't deleted",
                old.display()
            ));
        }
        std::fs::remove_dir_all(&r).map_err(at_path(&r))?;
    }
    olds.remove(i);
    let p = here.join(OLD);
    H::write(&p, &json!(olds)).map_err(at_path(&p))
}

/// Use a Fusion folder that's already there: the home on a drive that's now somewhere else, or an old copy when the drive is
/// gone for good. For a program that has nothing open.
pub fn use_folder(home: &Path, folder: &Path) -> Result<String> {
    let address = H::address(home);
    let to = real(folder).map_err(at_path(folder))?;
    let looks = ["config.yml", "pytts.db", "fusion.db", MARK, LEFT]
        .iter()
        .any(|f| to.join(f).exists());
    if !looks {
        return Err(format!("{} isn't a Fusion folder", to.display()));
    }
    if real(&address).is_ok_and(|r| r == to) {
        return Err("that's the folder Fusion uses already".into());
    }
    if address.is_dir() && std::fs::read_link(&address).is_err() {
        return Err(format!(
            "there's a Fusion folder at {} already. Move that one first, or rename it",
            address.display()
        ));
    }
    let left = H::read(&to.join(LEFT)).ok().flatten();
    let id = match H::id_of(&to) {
        Some(id) => id,
        None => {
            let id = new_id()?;
            let mark = to.join(MARK);
            H::write(&mark, &json!({"id": id})).map_err(at_path(&mark))?;
            id
        }
    };
    let p = Place {
        id: id.clone(),
        to: to.clone(),
        from: to.clone(),
        from_id: Some(id),
        kept: None,
        done: true,
    };
    p.save(&address).map_err(at_path(&address))?;
    H::link(&address, &to).map_err(at_path(&address))?;
    let _ = std::fs::remove_file(to.join(LEFT));
    // (it isn't an old copy now)
    let olds: Vec<Value> = old_homes(&to)
        .into_iter()
        .filter(|o| o["path"] != json!(to.to_string_lossy()))
        .collect();
    if to.join(OLD).exists() {
        let _ = H::write(&to.join(OLD), &json!(olds));
    }
    Ok(match left {
        Some(_) => format!(
            "Fusion uses {} now. It's a copy from before a move: what came in after that isn't in it",
            to.display()
        ),
        None => format!("Fusion uses {} now", to.display()),
    })
}

/// Everything there is to say about where the home is.
pub fn status(home: &Path) -> Result<Value> {
    let address = H::address(home);
    let state = H::look(home).map_err(at_path(home))?;
    let folder = match &state {
        State::Missing { to } => to.clone(),
        _ => real(&address).unwrap_or_else(|_| address.clone()),
    };
    let moving = Moving::load(home).map(|m| {
        json!({
            "to": m.to.to_string_lossy(), "drive": H::called(&m.to), "rename": m.rename, "stage": m.stage,
            "error": m.error, "done": m.done, "total": m.total,
        })
    });
    let old: Vec<Value> = old_homes(home)
        .into_iter()
        .filter_map(|o| {
            let p = PathBuf::from(o["path"].as_str()?);
            // (one on a drive that isn't connected is still there)
            let there = p.is_dir();
            (there || !p.parent()?.exists()).then(
                || json!({"path": o["path"], "at": o["at"], "bytes": o["bytes"], "there": there}),
            )
        })
        .collect();
    Ok(json!({
        "address": address.to_string_lossy(),
        "folder": folder.to_string_lossy(),
        "moved": folder != address,
        "missing": matches!(state, State::Missing { .. }),
        "free": disk_free(&folder),
        "moving": moving,
        "old": old,
    }))
}

#[cfg(test)]
#[path = "home_move/tests.rs"]
mod tests;
