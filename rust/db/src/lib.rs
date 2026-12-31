//! How Fusion opens its databases (ADR-150). Each file is either plain, or locked in the SQLCipher 4 format with the
//! archive's key; which one it is shows in its first 16 bytes. Whatever opens a database goes through [`open`] or
//! [`open_with_flags`], never `rusqlite::Connection::open`: then a plain and a locked one are used the same way.
//!
//! The key belongs to the process: `fusion` gives it once, at its start ([`use_key`]). Without one, everything here
//! does what rusqlite does.

mod change;
mod clone;
pub use change::{beside, change, rekey};

use std::path::Path;
use std::sync::{LazyLock, RwLock};
use std::time::Duration;

use fusion_secret::{Secret, Zeroizing, hex};
use rusqlite::backup::Backup;
use rusqlite::{Connection, OpenFlags, Result, ffi};

/// What a plain database starts with.
const PLAIN: &[u8; 16] = b"SQLite format 3\0";

#[derive(Clone)]
enum Held {
    /// Nothing here is locked, as far as anyone said.
    Nothing,
    Key {
        key: Secret,
        /// Whether a database made from now on is locked.
        new_ones: bool,
    },
    /// The archive is locked and its key couldn't be had: why.
    Missing(String),
}

#[cfg(not(feature = "test-locked"))]
static HELD: LazyLock<RwLock<Held>> = LazyLock::new(|| RwLock::new(Held::Nothing));
/// For running a crate's own tests on locked databases: `cargo test --features fusion-db/test-locked`.
#[cfg(feature = "test-locked")]
static HELD: LazyLock<RwLock<Held>> = LazyLock::new(|| {
    RwLock::new(Held::Key {
        key: Secret::new(&[0x2b; 32]),
        new_ones: true,
    })
});

fn hold(what: Held) {
    *HELD.write().unwrap_or_else(|e| e.into_inner()) = what;
}

/// The key for locked databases, for this whole process; `new_ones`: databases made from now on are locked too.
pub fn use_key(key: &[u8; 32], new_ones: bool) {
    hold(Held::Key {
        key: Secret::new(key),
        new_ones,
    });
}

/// The archive is locked and its key can't be had (`why`, for the person): locked databases say so, and nothing touches
/// them.
pub fn no_key(why: impl Into<String>) {
    hold(Held::Missing(why.into()));
}

/// Forgets the key (those open already stay open).
pub fn forget_key() {
    hold(Held::Nothing);
}

fn held() -> Held {
    HELD.read().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Whether this process has the key for locked databases.
pub fn has_key() -> bool {
    matches!(held(), Held::Key { .. })
}

/// What a file is, by how it starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Not there yet, or nothing in it.
    New,
    Plain,
    /// Locked (or damaged where it starts).
    Locked,
}

/// `Connection::open`, for a plain or a locked database.
pub fn open(path: impl AsRef<Path>) -> Result<Connection> {
    open_with_flags(path, OpenFlags::default())
}

/// `Connection::open_with_flags`, for a plain or a locked database.
pub fn open_with_flags(path: impl AsRef<Path>, flags: OpenFlags) -> Result<Connection> {
    let conn = Connection::open_with_flags(path, flags)?;
    let held = held();
    if matches!(held, Held::Nothing) || in_memory(&conn) {
        return Ok(conn);
    }
    match (kind_of(&conn)?, held) {
        (Kind::Locked, Held::Missing(why)) => return Err(said(why)),
        (Kind::Locked, Held::Key { key, .. })
        | (
            Kind::New,
            Held::Key {
                key,
                new_ones: true,
            },
        ) => set_key(&conn, key.bytes())?,
        // (a new one while the key is missing would be a second, readable archive)
        (Kind::New, Held::Missing(why)) => return Err(said(why)),
        _ => {}
    }
    Ok(conn)
}

/// A database of its own that is never locked: one the person takes away (an export).
pub fn open_plain(path: impl AsRef<Path>) -> Result<Connection> {
    Connection::open(path)
}

fn in_memory(conn: &Connection) -> bool {
    conn.path().is_none_or(str::is_empty)
}

/// What the file of a database is.
pub fn kind(path: impl AsRef<Path>) -> Result<Kind> {
    if !path.as_ref().exists() {
        return Ok(Kind::New);
    }
    kind_of(&Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?)
}

/// The first bytes of a connection's file, read through SQLite's own handle on it. Not with `File::open`: on Unix, closing
/// any handle on a file drops every lock this process has on it, SQLite's too. And not by trying a query with the key and
/// then without: SQLite would first put back what an interrupted write left, reading it the wrong way.
fn kind_of(conn: &Connection) -> Result<Kind> {
    let mut start = [0u8; 16];
    // SAFETY: the connection is open and used by this thread only, for as long as this block runs. FILE_POINTER writes
    // one sqlite3_file pointer, which stays valid while the connection is open; xRead fills at most the 16 bytes given.
    let code = unsafe {
        let mut file: *mut ffi::sqlite3_file = std::ptr::null_mut();
        let code = ffi::sqlite3_file_control(
            conn.handle(),
            c"main".as_ptr(),
            ffi::SQLITE_FCNTL_FILE_POINTER,
            std::ptr::from_mut(&mut file).cast(),
        );
        if code != ffi::SQLITE_OK {
            return Err(rusqlite::Error::SqliteFailure(ffi::Error::new(code), None));
        }
        let read = file
            .as_ref()
            .and_then(|f| f.pMethods.as_ref())
            .and_then(|m| m.xRead);
        match read {
            Some(read) => read(file, start.as_mut_ptr().cast(), 16, 0),
            None => return Ok(Kind::New),
        }
    };
    match code {
        ffi::SQLITE_OK if &start == PLAIN => Ok(Kind::Plain),
        ffi::SQLITE_OK => Ok(Kind::Locked),
        // (SQLite's answer for a file shorter than what was asked)
        ffi::SQLITE_IOERR_SHORT_READ => Ok(Kind::New),
        code => Err(rusqlite::Error::SqliteFailure(ffi::Error::new(code), None)),
    }
}

/// The format of locked databases, for this connection.
fn set_format(conn: &Connection) -> Result<()> {
    // (plain SQLite takes these and does nothing with them: it doesn't say the cipher back)
    conn.query_row("PRAGMA cipher = 'sqlcipher'", [], |_| Ok(()))
        .map_err(|_| said("this build of Fusion can't open locked databases"))?;
    conn.execute_batch("PRAGMA legacy = 4")
}

/// KiB of pages, at most, that one connection to a locked database keeps open in memory (SQLite's own: 2 MiB, and the
/// system keeps the rest of a plain file). A page read again is otherwise unlocked again, which a search of every word
/// notices.
const CACHE: u32 = 64 * 1024;
/// How long rusqlite waits for a lock until it's told otherwise.
const WAIT: Duration = Duration::from_secs(5);

/// Gives a connection the key, before anything is read through it.
fn set_key(conn: &Connection, key: &[u8]) -> Result<()> {
    set_format(conn)?;
    conn.execute_batch(&with_key(
        "PRAGMA key = ",
        key,
        "; PRAGMA temp_store = MEMORY;",
    ))?;
    // (this looks at the file, so it can fail for another key or a lock: then the first read says so, as ever)
    conn.busy_timeout(Duration::ZERO)?;
    let _ = conn.execute_batch(&format!("PRAGMA cache_size = -{CACHE}"));
    conn.busy_timeout(WAIT)
}

/// SQL with a key in it, wiped after use.
fn with_key(before: &str, key: &[u8], after: &str) -> Zeroizing<String> {
    let key = hex(key);
    let mut s = Zeroizing::new(String::with_capacity(
        before.len() + key.len() + after.len() + 5,
    ));
    for part in [before, "\"x'", key.as_str(), "'\"", after] {
        s.push_str(part);
    }
    s
}

fn said(text: impl Into<String>) -> rusqlite::Error {
    rusqlite::Error::SqliteFailure(ffi::Error::new(ffi::SQLITE_ERROR), Some(text.into()))
}

/// Attaches another database to a connection as `name`, plain or locked, whichever of the two this one is.
pub fn attach(conn: &Connection, path: &str, name: &str) -> Result<()> {
    let sql = match (kind(path)?, held()) {
        // (without a key of its own, an attached database is opened with the key of the main one)
        (Kind::Plain, Held::Key { .. }) => {
            Zeroizing::new(format!("ATTACH DATABASE ? AS \"{name}\" KEY ''"))
        }
        (Kind::Locked, Held::Key { key, .. }) => {
            set_format(conn)?;
            with_key(
                &format!("ATTACH DATABASE ? AS \"{name}\" KEY "),
                key.bytes(),
                "",
            )
        }
        (Kind::Locked, Held::Missing(why)) => return Err(said(why)),
        _ => Zeroizing::new(format!("ATTACH DATABASE ? AS \"{name}\"")),
    };
    conn.execute(&sql, [path]).map(|_| ())
}

/// A whole copy of a database in use, as it is at one moment; locked when the original is. On a Mac's own disk it takes
/// no room and writes next to nothing ([`clone`]): a backup every few hours copies every database.
pub fn copy(from: &Path, to: &Path) -> Result<()> {
    if clone::copy(from, to, clone::file) {
        return Ok(());
    }
    let src = open_with_flags(
        from,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    src.busy_timeout(Duration::from_secs(60))?;
    let mut dest = Connection::open(to)?;
    if kind_of(&src)? == Kind::Locked
        && let Held::Key { key, .. } = held()
    {
        set_key(&dest, key.bytes())?;
    }
    // The backup API starts over whenever another connection writes, so a big database in use would never be copied. A
    // read held for the whole copy sees it as it was when it began, and with a write-ahead log it holds up no writer.
    let mode: String = src.query_row("PRAGMA journal_mode", [], |r| r.get(0))?;
    let wal = mode.eq_ignore_ascii_case("wal");
    if wal {
        src.execute_batch("BEGIN; SELECT count(*) FROM sqlite_master")?;
    }
    let pause = Duration::from_millis(if wal { 0 } else { 250 });
    Backup::new(&src, &mut dest)?.run_to_completion(4096, pause, None)
}

/// [`copy`], but one any program opens: a locked database's copy is made readable. It isn't at `to` before it is.
pub fn copy_readable(from: &Path, to: &Path) -> Result<()> {
    let part = change::beside(to, ".copying");
    let clear = || {
        for end in ["", "-wal", "-shm", "-journal"] {
            let _ = std::fs::remove_file(change::beside(&part, end));
        }
    };
    clear();
    let made = (|| {
        copy(from, &part)?;
        if let Held::Key { key, .. } = held() {
            let key = key
                .bytes()
                .try_into()
                .map_err(|_| said("a key has 32 bytes"))?;
            change(&part, key, false, None)?;
        }
        let c = open_plain(&part)?;
        // (one file, with no log beside it)
        c.query_row("PRAGMA journal_mode = DELETE", [], |_| Ok(()))?;
        c.close().map_err(|(_, e)| e)?;
        std::fs::rename(&part, to).map_err(|e| said(format!("{}: {e}", to.display())))
    })();
    if made.is_err() {
        clear();
    }
    made
}

/// The file two programs of one home settle whose turn it is with ([`turn`]).
pub const TURN: &str = "databases.turn";

/// A turn with the databases of `home`, until the file is dropped. `alone`: a program that puts other files in their
/// place (locking them, going back to a copy); otherwise one that writes to them beside a running Fusion (what you copy
/// while it's closed). An error after `wait`: somebody else still has it.
pub fn turn(
    home: &std::path::Path,
    alone: bool,
    wait: std::time::Duration,
) -> std::io::Result<std::fs::File> {
    let f = std::fs::File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(home.join(TURN))?;
    let until = std::time::Instant::now() + wait;
    loop {
        let got = if alone {
            f.try_lock()
        } else {
            f.try_lock_shared()
        };
        match got {
            Ok(()) => return Ok(f),
            Err(std::fs::TryLockError::WouldBlock) if std::time::Instant::now() < until => {
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            Err(e) => return Err(e.into()),
        }
    }
}

#[cfg(test)]
mod tests;
