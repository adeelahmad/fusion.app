//! The one door the files Fusion makes are read and written through (ADR-150): locked or not, a reader gets their
//! contents. The key belongs to the whole process, as the databases' does (`fusion_db::use_key`); without one, files
//! are written as they are, and a locked one says that its key isn't here.

use std::fs::File;
use std::io::{self, Read, Seek};
use std::path::{Path, PathBuf};
use std::sync::{PoisonError, RwLock};

use crate::{Key, MAGIC, Opened, Writer, bad};

struct Held {
    key: Key,
    /// New files are locked. (Off while an archive is made readable again: the locked ones still open.)
    lock: bool,
}

static KEY: RwLock<Option<Held>> = RwLock::new(None);

/// The key this process opens Fusion's files with; `lock`: and locks new ones with.
pub fn use_key(raw: [u8; 32], lock: bool) {
    *KEY.write().unwrap_or_else(PoisonError::into_inner) = Some(Held {
        key: Key::new(raw),
        lock,
    });
}

pub fn forget_key() {
    *KEY.write().unwrap_or_else(PoisonError::into_inner) = None;
}

fn key() -> Option<Key> {
    let held = KEY.read().unwrap_or_else(PoisonError::into_inner);
    held.as_ref().map(|h| h.key.clone())
}

/// Whether new files are locked.
pub fn locking() -> bool {
    let held = KEY.read().unwrap_or_else(PoisonError::into_inner);
    held.as_ref().is_some_and(|h| h.lock)
}

/// Whether there's a key at all, so a file may be a locked one.
pub fn has_key() -> bool {
    KEY.read().unwrap_or_else(PoisonError::into_inner).is_some()
}

fn looks_sealed(f: &mut File) -> io::Result<bool> {
    let mut start = [0u8; MAGIC.len()];
    let mut n = 0;
    while n < start.len() {
        match f.read(&mut start[n..])? {
            0 => break,
            more => n += more,
        }
    }
    f.rewind()?;
    Ok(&start[..n] == MAGIC)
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
    match key() {
        Some(k) if looks_sealed(&mut f)? => {
            Opened::new(f, &k).map(|o| Contents::Locked(Box::new(o)))
        }
        _ => Ok(Contents::Plain(f)),
    }
}

/// Whether this file is locked with this process's key.
pub fn is_ours(p: &Path) -> bool {
    has_key() && open(p).is_ok_and(|c| c.is_locked())
}

/// Everything in one of Fusion's files.
pub fn read(p: &Path) -> io::Result<Vec<u8>> {
    let mut out = Vec::new();
    open(p)?.read_to_end(&mut out)?;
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
    fill(from, to, locking())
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
        let was = std::fs::metadata(p)?;
        let f = File::options().write(true).open(&part)?;
        if let Ok(at) = was.modified() {
            f.set_modified(at)?;
        }
        f.sync_all()?;
        std::fs::rename(&part, p)
    })();
    if done.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    done.map(|()| true)
}

/// A file locked with `from`, locked with `to` instead, in its place (it came out of another computer's backup). False:
/// `from` doesn't open it, and it's left as it is.
pub fn change_key(p: &Path, from: [u8; 32], to: [u8; 32]) -> io::Result<bool> {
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
        let f = File::options().write(true).open(&part)?;
        if let Ok(at) = std::fs::metadata(p)?.modified() {
            f.set_modified(at)?;
        }
        f.sync_all()?;
        std::fs::rename(&part, p)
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
        crate::seal(&words[..], File::create(&theirs)?, &Key::new([9; 32]))?;
        let sealed_by_them = std::fs::read(&theirs)?;
        assert_eq!(read(&theirs)?, sealed_by_them);

        // with the key, new ones are locked, and both kinds are read
        use_key([7; 32], true);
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
        use_key([7; 32], false);
        for p in [&a, &b, &theirs] {
            assert!(change(p, false)?);
        }
        assert_eq!(std::fs::read(&a)?, words);
        assert_eq!(std::fs::read(&b)?, words);
        assert_eq!(std::fs::read(&theirs)?, sealed_by_them);
        write(&b, &words[..])?;
        assert!(has(&b)?);

        // another key: said, never handed over as if it were the contents
        use_key([7; 32], true);
        write(&b, &words[..])?;
        use_key([8; 32], true);
        assert!(read(&b).is_err());
        forget_key();
        std::fs::remove_dir_all(&dir)
    }
}
