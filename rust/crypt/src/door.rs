//! The one door the files Fusion makes are read and written through (ADR-150): locked or not, a reader gets their
//! contents. The key belongs to the whole process, as the databases' does (`fusion_db::use_key`); without one, files
//! are written as they are, and a locked one says that its key isn't here.

use std::fs::File;
use std::io::{self, Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError, RwLock};
use std::time::{Duration, Instant, SystemTime};

use crate::{Key, MAGIC, Opened, VAULT_MAGIC, Writer, bad};
use fusion_secret::Secret;

struct Held {
    key: Key,
    /// New files are locked. (Off while an archive is made readable again: the locked ones still open.)
    lock: bool,
}

static KEY: RwLock<Option<Held>> = RwLock::new(None);

#[cfg(feature = "test-locked")]
static TESTED: std::sync::Once = std::sync::Once::new();

/// In tests of a locked archive, a key from the start.
fn tested() {
    #[cfg(feature = "test-locked")]
    TESTED.call_once(|| use_key(&[5; 32], true));
}

/// The key this process opens Fusion's files with; `lock`: and locks new ones with.
pub fn use_key(raw: &[u8; 32], lock: bool) {
    *KEY.write().unwrap_or_else(PoisonError::into_inner) = Some(Held {
        key: Key::new(raw),
        lock,
    });
}

pub fn forget_key() {
    *KEY.write().unwrap_or_else(PoisonError::into_inner) = None;
}

fn key() -> Option<Key> {
    tested();
    let held = KEY.read().unwrap_or_else(PoisonError::into_inner);
    held.as_ref().map(|h| h.key.clone())
}

/// Whether new files are locked.
pub fn locking() -> bool {
    tested();
    let held = KEY.read().unwrap_or_else(PoisonError::into_inner);
    held.as_ref().is_some_and(|h| h.lock)
}

/// Whether there's a key at all, so a file may be a locked one.
pub fn has_key() -> bool {
    tested();
    KEY.read().unwrap_or_else(PoisonError::into_inner).is_some()
}

/// The vault's own key, while it's open (ADR-226), and when it was last used.
struct Open {
    key: Key,
    raw: Secret,
    used: Instant,
    /// The clock when [`vault_idle`] last looked. The computer slept if it's far behind.
    seen: SystemTime,
}

static VAULT: Mutex<Option<Open>> = Mutex::new(None);
/// The clock may go on this much further than was looked for before the computer is taken to have slept.
const NAP: Duration = Duration::from_secs(30);

fn vault_held() -> std::sync::MutexGuard<'static, Option<Open>> {
    let mut held = VAULT.lock().unwrap_or_else(PoisonError::into_inner);
    // (after a sleep, nothing is read with it again, even before whoever watches has closed the vault)
    if held
        .as_ref()
        .is_some_and(|o| o.seen.elapsed().is_ok_and(|gone| gone > NAP))
    {
        *held = None;
    }
    held
}

/// Opens the vault with its own key. Whoever does looks at [`vault_idle`] every few seconds: without that, it's taken
/// for a computer that slept, and the key is gone.
pub fn open_vault(raw: &[u8; 32]) {
    *VAULT.lock().unwrap_or_else(PoisonError::into_inner) = Some(Open {
        key: Key::new(raw),
        raw: Secret::new(raw),
        used: Instant::now(),
        seen: SystemTime::now(),
    });
}

pub fn close_vault() {
    *VAULT.lock().unwrap_or_else(PoisonError::into_inner) = None;
}

pub fn vault_is_open() -> bool {
    vault_held().is_some()
}

/// The vault's key itself, to lock it with another passphrase.
pub fn vault_key() -> Option<Secret> {
    vault_held().as_ref().map(|o| o.raw.clone())
}

/// How long nothing in the vault was opened; None: it's closed.
pub fn vault_idle() -> Option<Duration> {
    vault_held().as_mut().map(|o| {
        o.seen = SystemTime::now();
        o.used.elapsed()
    })
}

/// The vault is being worked on.
pub fn use_vault() {
    if let Some(o) = vault_held().as_mut() {
        o.used = Instant::now();
    }
}

/// What a file that needs the vault's key says while the vault is closed.
pub const CLOSED: &str =
    "it's in the vault, and the vault is locked. Open it in Settings › Backups";

fn vault_lock() -> io::Result<Key> {
    let mut held = vault_held();
    let Some(o) = held.as_mut() else {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, CLOSED));
    };
    o.used = Instant::now();
    Ok(o.key.clone())
}

/// Whether a file is locked with the vault's own key, open or not.
pub fn in_vault(p: &Path) -> bool {
    File::open(p).is_ok_and(|mut f| matches!(locked_by(&mut f), Ok(By::Vault)))
}

enum By {
    Nobody,
    Fusion,
    Vault,
}

fn looks_sealed(f: &mut File) -> io::Result<bool> {
    Ok(matches!(locked_by(f)?, By::Fusion))
}

fn locked_by(f: &mut File) -> io::Result<By> {
    let mut start = [0u8; MAGIC.len()];
    let mut n = 0;
    while n < start.len() {
        match f.read(&mut start[n..])? {
            0 => break,
            more => n += more,
        }
    }
    f.rewind()?;
    Ok(match &start[..n] {
        s if s == MAGIC => By::Fusion,
        s if s == VAULT_MAGIC => By::Vault,
        _ => By::Nobody,
    })
}

/// Whether a file starts as a locked one does, whoever's it is.
pub fn looks_locked(p: &Path) -> bool {
    File::open(p).is_ok_and(|mut f| looks_sealed(&mut f).unwrap_or(false))
}

/// A file's contents, from its start or from anywhere in it.
pub enum Contents {
    Plain(File),
    Locked(Box<Opened<File>>),
}

impl Contents {
    pub fn len(&self) -> io::Result<u64> {
        match self {
            Contents::Plain(f) => f.metadata().map(|m| m.len()),
            Contents::Locked(o) => Ok(o.len()),
        }
    }

    pub fn is_empty(&self) -> io::Result<bool> {
        self.len().map(|n| n == 0)
    }

    pub fn is_locked(&self) -> bool {
        matches!(self, Contents::Locked(_))
    }
}

impl Read for Contents {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Contents::Plain(f) => f.read(buf),
            Contents::Locked(o) => o.read(buf),
        }
    }
}

impl Seek for Contents {
    fn seek(&mut self, to: io::SeekFrom) -> io::Result<u64> {
        match self {
            Contents::Plain(f) => f.seek(to),
            Contents::Locked(o) => o.seek(to),
        }
    }
}

/// Opens one of Fusion's files. A locked one needs the key; a process with none reads a file that only looks locked as
/// it is, since an archive that was never locked may hold somebody's rclone file (an attachment).
pub fn open(p: &Path) -> io::Result<Contents> {
    let mut f = File::open(p)?;
    let Some(k) = key() else {
        return Ok(Contents::Plain(f));
    };
    let k = match locked_by(&mut f)? {
        By::Nobody => return Ok(Contents::Plain(f)),
        By::Fusion => k,
        By::Vault => vault_lock()?,
    };
    Opened::new(f, &k).map(|o| Contents::Locked(Box::new(o)))
}

/// Whether this file is locked with this process's key, or with the vault's.
pub fn is_ours(p: &Path) -> bool {
    has_key() && (in_vault(p) || open(p).is_ok_and(|c| c.is_locked()))
}

/// Writes a file with the vault's own key. The vault must be open.
pub fn write_in_vault(to: &Path, mut from: impl Read) -> io::Result<u64> {
    let k = vault_lock()?;
    let mut w = Writer::vault(io::BufWriter::new(private(to)?), &k)?;
    let n = io::copy(&mut from, &mut w)?;
    w.finish()?
        .into_inner()
        .map_err(|e| e.into_error())?
        .sync_all()?;
    Ok(n)
}

/// Locks a file with the vault's own key (`into`), or with the key of the files Fusion makes again, in its place: read
/// back and compared before it takes the old one's name. The vault must be open. False: it was so already.
pub fn change_vault(p: &Path, into: bool) -> io::Result<bool> {
    if in_vault(p) == into {
        return Ok(false);
    }
    vault_lock()?;
    let part = beside(p);
    let done = (|| {
        if into {
            write_in_vault(&part, open(p)?)?;
        } else {
            fill(open(p)?, &part, true)?;
        }
        if !same(open(p)?, open(&part)?)? {
            return Err(bad(format!("{} changed while it was read", p.display())));
        }
        in_place_of(p, &part)
    })();
    if done.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    done.map(|()| true)
}

/// `part` takes the place of `p`, with its time.
fn in_place_of(p: &Path, part: &Path) -> io::Result<()> {
    let f = File::options().write(true).open(part)?;
    if let Ok(at) = std::fs::metadata(p)?.modified() {
        f.set_modified(at)?;
    }
    f.sync_all()?;
    std::fs::rename(part, p)
}

/// Everything in one of Fusion's files.
pub fn read(p: impl AsRef<Path>) -> io::Result<Vec<u8>> {
    let mut out = Vec::new();
    open(p.as_ref())?.read_to_end(&mut out)?;
    Ok(out)
}

/// `from`'s contents in the new file `to`, locked when `lock` says so and there's a key. How many bytes of contents.
fn fill(mut from: impl Read, to: &Path, lock: bool) -> io::Result<u64> {
    let mut f = private(to)?;
    let n = match key().filter(|_| lock) {
        Some(k) => {
            let mut w = Writer::new(io::BufWriter::new(f), &k)?;
            let n = io::copy(&mut from, &mut w)?;
            w.finish()?;
            n
        }
        None => io::copy(&mut from, &mut f)?,
    };
    Ok(n)
}

/// Writes one of Fusion's files, locked when new files are.
pub fn write(to: &Path, from: impl Read) -> io::Result<u64> {
    fill(from, to, locks(to))
}

/// Everything in one of Fusion's text files.
pub fn read_to_string(p: impl AsRef<Path>) -> io::Result<String> {
    let mut out = String::new();
    open(p.as_ref())?.read_to_string(&mut out)?;
    Ok(out)
}

/// A whole file written at once, as `std::fs::write` does; locked when new files are.
pub fn put(to: impl AsRef<Path>, bytes: impl AsRef<[u8]>) -> io::Result<()> {
    let to = to.as_ref();
    if locks(to) {
        write(to, bytes.as_ref()).map(drop)
    } else {
        std::fs::write(to, bytes)
    }
}

/// `from`'s contents in `to`, locked when new files are.
pub fn copy(from: &Path, to: &Path) -> io::Result<u64> {
    write(to, open(from)?)
}

/// A new file of Fusion's, written bit by bit; whole only after [`Making::finish`].
pub enum Making {
    Plain(io::BufWriter<File>),
    Locked(Box<Writer<io::BufWriter<File>>>),
}

pub fn create(to: &Path) -> io::Result<Making> {
    match key().filter(|_| locks(to)) {
        Some(k) => Writer::new(io::BufWriter::with_capacity(1 << 20, private(to)?), &k)
            .map(|w| Making::Locked(Box::new(w))),
        None => File::create(to).map(|f| Making::Plain(io::BufWriter::with_capacity(1 << 20, f))),
    }
}

/// [`create`], locked with a key that isn't this computer's yet (an archive put back on an empty one).
pub fn create_with(to: &Path, key: &[u8; 32]) -> io::Result<Making> {
    Writer::new(
        io::BufWriter::with_capacity(1 << 20, private(to)?),
        &Key::new(key),
    )
    .map(|w| Making::Locked(Box::new(w)))
}

impl Making {
    pub fn finish(self) -> io::Result<()> {
        let mut w = match self {
            Making::Plain(w) => w,
            Making::Locked(w) => w.finish()?,
        };
        w.flush()
    }
}

impl Write for Making {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        match self {
            Making::Plain(w) => w.write(b),
            Making::Locked(w) => w.write(b),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Making::Plain(w) => w.flush(),
            Making::Locked(w) => w.flush(),
        }
    }
}

/// Locks a file another program just wrote (`part`, not in its place yet), when new files are locked.
pub fn keep(part: &Path) -> io::Result<()> {
    if locks(part) {
        change(part, true)?;
    }
    Ok(())
}

/// In a folder whose files another program works on: they stay readable until [`lock_up`].
const LEFT_OPEN: &str = ".left-open";

/// Whether a new file here is locked: new ones are, and no folder it's in was left open.
fn locks(p: &Path) -> bool {
    locking()
        && !p
            .ancestors()
            .skip(1)
            .take(6)
            .any(|d| d.join(LEFT_OPEN).exists())
}

/// Every file below `dir`, and below its folders that weren't left open.
pub fn below(dir: &Path) -> Vec<PathBuf> {
    let (mut out, mut dirs) = (Vec::new(), vec![dir.to_path_buf()]);
    while let Some(d) = dirs.pop() {
        if d.join(LEFT_OPEN).exists() {
            continue;
        }
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            match e.file_type() {
                Ok(t) if t.is_dir() => dirs.push(e.path()),
                Ok(t) if t.is_file() => out.push(e.path()),
                _ => {}
            }
        }
    }
    out
}

/// Makes a folder's files readable for a program that works on them (a trainer, a sandbox), and keeps new ones there
/// readable, until [`lock_up`].
pub fn leave_open(dir: &Path) -> io::Result<()> {
    std::fs::create_dir_all(dir)?;
    if has_key() {
        for p in below(dir) {
            change(&p, false)?;
        }
    }
    std::fs::write(dir.join(LEFT_OPEN), "")
}

/// The other program is done with a folder: its files are locked again, when new ones are.
pub fn lock_up(dir: &Path) -> io::Result<()> {
    match std::fs::remove_file(dir.join(LEFT_OPEN)) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    if locking() {
        for p in below(dir) {
            change(&p, true)?;
        }
    }
    Ok(())
}

/// A new file that only this person can read.
fn private(p: &Path) -> io::Result<File> {
    let mut o = File::options();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        o.mode(0o600);
    }
    o.open(p)
}

/// The path to read a file by, for a program or a library that takes only paths: the file itself, or when it's locked
/// a readable copy below `room`, under its own name. Whoever gives `room` deletes it when the work is done.
pub fn readable(p: &Path, room: &Path) -> io::Result<PathBuf> {
    let mut c = open(p)?;
    if !c.is_locked() {
        return Ok(p.to_path_buf());
    }
    let name = p.file_name().ok_or_else(|| bad("a file without a name"))?;
    // (two files of one name, from two folders, mustn't meet)
    let from = p.parent().and_then(Path::file_name).unwrap_or(name);
    let dir = room.join(".open").join(from);
    let to = dir.join(name);
    if std::fs::metadata(&to).is_ok_and(|m| m.len() == c.len().unwrap_or(u64::MAX)) {
        return Ok(to);
    }
    std::fs::create_dir_all(&dir)?;
    let part = beside(&to);
    let done = fill(&mut c, &part, false).and_then(|_| std::fs::rename(&part, &to));
    if done.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    done.map(|()| to)
}

/// A name of its own beside a file, hidden.
fn beside(p: &Path) -> PathBuf {
    let mut r = [0u8; 8];
    let _ = getrandom::fill(&mut r); // (without it the process id alone tells them apart)
    let name = p.file_name().unwrap_or_default().to_string_lossy();
    p.with_file_name(format!(
        ".{name}.{}-{:016x}.tmp",
        std::process::id(),
        u64::from_le_bytes(r)
    ))
}

/// A readable copy that's deleted with this value; or the file itself, when it isn't locked.
pub struct Readable {
    path: PathBuf,
    room: Option<PathBuf>,
}

impl Readable {
    /// `below`: the folder the copy's own folder is made in.
    pub fn new(p: &Path, below: &Path) -> io::Result<Readable> {
        if !open(p)?.is_locked() {
            return Ok(Readable {
                path: p.to_path_buf(),
                room: None,
            });
        }
        let room = beside(&below.join("copy"));
        let mut out = Readable {
            path: PathBuf::new(),
            room: Some(room.clone()),
        };
        out.path = readable(p, &room)?;
        Ok(out)
    }

    /// A file that isn't Fusion's to lock (a person's own), as it is.
    pub fn plain(p: PathBuf) -> Readable {
        Readable {
            path: p,
            room: None,
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for Readable {
    fn drop(&mut self) {
        if let Some(r) = &self.room {
            let _ = std::fs::remove_dir_all(r);
        }
    }
}

/// Locks a file, or makes it readable again (`lock`), in its place: the new one is read back and compared before it
/// takes the old one's name. False: it was so already.
pub fn change(p: &Path, lock: bool) -> io::Result<bool> {
    if !has_key() {
        return Err(bad("the key for Fusion's files isn't here"));
    }
    // (what has the vault's own key stays as it is)
    if in_vault(p) {
        return Ok(false);
    }
    // (one that looks locked but doesn't open with this key is somebody's own, and gets locked like any other)
    let ours = is_ours(p);
    if ours == lock {
        return Ok(false);
    }
    let from = || -> io::Result<Contents> {
        if ours {
            open(p)
        } else {
            File::open(p).map(Contents::Plain)
        }
    };
    let part = beside(p);
    let done = (|| {
        fill(from()?, &part, lock)?;
        let back = if lock {
            open(&part)?
        } else {
            Contents::Plain(File::open(&part)?)
        };
        if !same(from()?, back)? {
            return Err(bad(format!("{} changed while it was read", p.display())));
        }
        in_place_of(p, &part)
    })();
    if done.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    done.map(|()| true)
}

/// A file locked with `from`, locked with `to` instead, in its place (it came out of another computer's backup). False:
/// `from` doesn't open it, and it's left as it is.
pub fn change_key(p: &Path, from: &[u8; 32], to: &[u8; 32]) -> io::Result<bool> {
    let (from, to) = (Key::new(from), Key::new(to));
    let mut f = File::open(p)?;
    if !looks_sealed(&mut f)? {
        return Ok(false);
    }
    let Ok(mut was) = Opened::new(f, &from) else {
        return Ok(false);
    };
    let part = beside(p);
    let done = (|| {
        let mut w = Writer::new(io::BufWriter::new(private(&part)?), &to)?;
        io::copy(&mut was, &mut w)?;
        w.finish()?;
        was.rewind()?;
        if !same(&mut was, Opened::new(File::open(&part)?, &to)?)? {
            return Err(bad("the locked copy isn't the same"));
        }
        in_place_of(p, &part)
    })();
    if done.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    done.map(|()| true)
}

fn same(a: impl Read, b: impl Read) -> io::Result<bool> {
    let (mut a, mut b) = (io::BufReader::new(a), io::BufReader::new(b));
    let (mut x, mut y) = (vec![0u8; 1 << 16], vec![0u8; 1 << 16]);
    loop {
        let n = a.read(&mut x)?;
        if n == 0 {
            return Ok(b.read(&mut y)? == 0);
        }
        if b.read_exact(&mut y[..n]).is_err() || x[..n] != y[..n] {
            return Ok(false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::SeekFrom;

    // (one test: the key is the whole process's)
    #[test]
    fn files_go_through_locked_or_not() -> io::Result<()> {
        let dir = std::env::temp_dir().join(format!("fusion-door-{}", std::process::id()));
        std::fs::create_dir_all(&dir)?;
        let words: Vec<u8> = b"PASSPORT-ZX0000001 ".repeat(9000);
        let has = |p: &Path| std::fs::read(p).map(|b| b.windows(8).any(|w| w == b"PASSPORT"));
        let (a, b, theirs) = (dir.join("a.txt"), dir.join("b.txt"), dir.join("theirs.bin"));

        // no key: as it is
        forget_key();
        write(&a, &words[..])?;
        assert!(has(&a)?);
        assert!(!open(&a)?.is_locked());
        crate::seal(&words[..], File::create(&theirs)?, &Key::new(&[9; 32]))?;
        let sealed_by_them = std::fs::read(&theirs)?;
        assert_eq!(read(&theirs)?, sealed_by_them);

        // with the key, new ones are locked, and both kinds are read
        use_key(&[7; 32], true);
        write(&b, &words[..])?;
        assert!(!has(&b)?);
        assert_eq!(read(&a)?, words);
        assert_eq!(read(&b)?, words);
        let mut c = open(&b)?;
        assert_eq!(c.len()?, words.len() as u64);
        c.seek(SeekFrom::Start(70_000))?;
        let mut some = [0u8; 100];
        c.read_exact(&mut some)?;
        assert_eq!(some, words[70_000..70_100]);

        // a readable copy for a program, gone afterwards; none for a file that's readable already
        let copy = Readable::new(&b, &dir)?;
        assert_eq!(std::fs::read(copy.path())?, words);
        assert_eq!(copy.path().file_name(), b.file_name());
        let was = copy.path().to_path_buf();
        drop(copy);
        assert!(!was.exists());
        assert_eq!(Readable::new(&a, &dir)?.path(), a);

        // or an address, for a program that reads those; it's gone afterwards
        let served = crate::serve::Served::new(&b)?;
        let url = served.source().to_string();
        assert!(served.is_locked() && url.ends_with(".txt"));
        let (head, all) = crate::serve::tests::get(&url, "")?;
        assert!(head.starts_with("HTTP/1.1 200") && all == words);
        let (head, some) = crate::serve::tests::get(&url, "Range: bytes=65000-66999\r\n")?;
        assert!(
            head.contains("Content-Range: bytes 65000-66999/") && some == words[65_000..67_000]
        );
        let port = url.split('/').nth(2).unwrap_or_default();
        let guess = format!("http://{port}/{}.txt", "0".repeat(64));
        assert!(
            crate::serve::tests::get(&guess, "")?
                .0
                .starts_with("HTTP/1.1 404")
        );
        drop(served);
        assert!(
            crate::serve::tests::get(&url, "")?
                .0
                .starts_with("HTTP/1.1 404")
        );
        assert_eq!(crate::serve::Served::new(&a)?.source(), a.to_string_lossy());

        // one from before is locked in its place, somebody's own locked file too; and back
        let at = std::fs::metadata(&a)?.modified()?;
        assert!(change(&a, true)?);
        assert!(!change(&a, true)?);
        assert!(!has(&a)?);
        assert_eq!(std::fs::metadata(&a)?.modified()?, at);
        assert!(change(&theirs, true)?);
        assert_eq!(read(&theirs)?, sealed_by_them);
        use_key(&[7; 32], false);
        for p in [&a, &b, &theirs] {
            assert!(change(p, false)?);
        }
        assert_eq!(std::fs::read(&a)?, words);
        assert_eq!(std::fs::read(&b)?, words);
        assert_eq!(std::fs::read(&theirs)?, sealed_by_them);
        write(&b, &words[..])?;
        assert!(has(&b)?);

        // a folder another program works in is readable until it's done, then locked with what was written there
        use_key(&[7; 32], true);
        let work = dir.join("work");
        std::fs::create_dir_all(work.join("data"))?;
        put(work.join("data").join("a"), &words)?;
        assert!(!has(&work.join("data").join("a"))?);
        leave_open(&work)?;
        assert!(has(&work.join("data").join("a"))?);
        put(work.join("data").join("b"), &words)?;
        assert!(has(&work.join("data").join("b"))?);
        assert!(below(&dir).iter().all(|p| !p.starts_with(&work)));
        lock_up(&work)?;
        for n in ["a", "b"] {
            assert!(!has(&work.join("data").join(n))?);
            assert_eq!(read(work.join("data").join(n))?, words);
        }
        let mut w = create(&work.join("c"))?;
        w.write_all(&words[..1000])?;
        w.write_all(&words[1000..])?;
        w.finish()?;
        assert!(!has(&work.join("c"))?);
        assert_eq!(read(work.join("c"))?, words);
        assert_eq!(
            super::copy(&work.join("c"), &work.join("d"))?,
            words.len() as u64
        );
        assert_eq!(read(work.join("d"))?, words);

        // the vault's own key: only while it's open, and nothing else changes such a file
        write(&b, &words[..])?;
        assert!(change_vault(&b, true).is_err() && read(&b)? == words);
        open_vault(&[3; 32]);
        assert!(change_vault(&b, true)? && !change_vault(&b, true)?);
        assert!(in_vault(&b) && !has(&b)?);
        assert_eq!(read(&b)?, words);
        assert!(!change(&b, false)?);
        close_vault();
        assert!(is_ours(&b) && in_vault(&b));
        assert_eq!(
            read(&b).map_err(|e| e.kind()),
            Err(io::ErrorKind::PermissionDenied)
        );
        assert!(write_in_vault(&a, &words[..]).is_err());
        open_vault(&[4; 32]);
        assert!(read(&b).is_err());
        open_vault(&[3; 32]);
        assert!(vault_idle().is_some_and(|d| d < NAP));
        assert!(change_vault(&b, false)?);
        assert!(!in_vault(&b) && read(&b)? == words);
        // (a clock that ran on: the computer slept)
        if let Some(o) = VAULT
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_mut()
        {
            o.seen -= NAP * 2;
        }
        assert!(!vault_is_open() && vault_key().is_none());

        // another key: said, never handed over as if it were the contents
        use_key(&[7; 32], true);
        write(&b, &words[..])?;
        use_key(&[8; 32], true);
        assert!(read(&b).is_err());
        forget_key();
        std::fs::remove_dir_all(&dir)
    }
}
