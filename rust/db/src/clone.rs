//! A database copied by the disk itself (APFS on a Mac): the copy shares what the original has until one of them changes,
//! so gigabytes are copied in an instant, and nothing of them is written.
//!
//! What makes it whole is a read held meanwhile. With a write-ahead log, that keeps the log from starting over: a page
//! of the database that a checkpoint is just writing is in the log too, and the log is copied after the database. What
//! was being added to the log at that moment has no end mark, and is left out when the copy is opened. Without a log,
//! nobody can write while somebody reads.

use std::io;
use std::path::Path;
use std::time::Duration;

use rusqlite::{OpenFlags, Result};

use crate::{beside, open_with_flags, said};

/// How a file is copied: `to` isn't there yet.
pub(crate) type By = fn(&Path, &Path) -> io::Result<()>;

/// `to` made from `from`, with `clone`. False: it couldn't be, nothing is left of it, and it has to be copied another
/// way.
pub(crate) fn copy(from: &Path, to: &Path, clone: By) -> bool {
    let log = beside(to, "-wal");
    if to.exists() || log.exists() {
        return false;
    }
    let made = both(from, to, &log, clone).and_then(|()| settle(to, &log));
    if made.is_err() {
        for end in ["", "-wal", "-shm", "-journal"] {
            let _ = std::fs::remove_file(beside(to, end));
        }
    }
    made.is_ok()
}

fn both(from: &Path, to: &Path, log: &Path, clone: By) -> Result<()> {
    let src = open_with_flags(
        from,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    src.busy_timeout(Duration::from_secs(60))?;
    src.execute_batch("BEGIN; SELECT count(*) FROM sqlite_master")?;
    let one = |a: &Path, b: &Path| clone(a, b).map_err(|e| said(format!("{}: {e}", a.display())));
    one(from, to)?;
    let had = beside(from, "-wal");
    if had.exists() {
        one(&had, log)?;
    }
    Ok(())
}

/// The log's pages put into the copy, so it's one file.
fn settle(to: &Path, log: &Path) -> Result<()> {
    let c = open_with_flags(
        to,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    c.query_row("SELECT count(*) FROM sqlite_master", [], |_| Ok(()))?;
    let busy: i64 = c.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| r.get(0))?;
    c.close().map_err(|(_, e)| e)?;
    if busy != 0 || log.metadata().is_ok_and(|m| m.len() > 0) {
        return Err(said("the copy's log wasn't put into it"));
    }
    Ok(())
}

/// By name, never by opening the file: closing it again would drop the locks this process holds on it.
#[cfg(target_os = "macos")]
pub(crate) fn file(from: &Path, to: &Path) -> io::Result<()> {
    use std::ffi::{CString, c_char, c_int};
    use std::os::unix::ffi::OsStrExt as _;
    unsafe extern "C" {
        fn clonefile(src: *const c_char, dst: *const c_char, flags: u32) -> c_int;
    }
    // (a link stands for the file it leads to)
    let from = CString::new(from.canonicalize()?.as_os_str().as_bytes())?;
    let to = CString::new(to.as_os_str().as_bytes())?;
    // SAFETY: both are strings with an end that live through the call, which keeps neither
    if unsafe { clonefile(from.as_ptr(), to.as_ptr(), 0) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn file(_: &Path, _: &Path) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}
