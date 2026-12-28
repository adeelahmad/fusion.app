//! Locking a readable database, and making a locked one readable again (ADR-150, 6). The new file is made beside the old
//! one, compared with it row by row, and only then takes its place, in one rename: stopped at any moment, the database is
//! either as it was or changed whole. Nothing else may have it open.

use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{Connection, OpenFlags, Result, types::ValueRef};

use crate::{Kind, hex, kind_of, said, set_key};

/// Ends the name of a file being made.
const MAKING: &str = ".changing";

/// `<file><end>`.
pub fn beside(p: &Path, end: &str) -> PathBuf {
    let mut n = p.as_os_str().to_owned();
    n.push(end);
    PathBuf::from(n)
}

fn io(p: &Path) -> impl Fn(std::io::Error) -> rusqlite::Error + '_ {
    move |e| said(format!("{}: {e}", p.display()))
}

fn remove(p: &Path) -> Result<()> {
    match std::fs::remove_file(p) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(io(p)(e)),
        _ => Ok(()),
    }
}

fn clear(p: &Path) -> Result<()> {
    for end in ["", "-journal", "-wal", "-shm"] {
        remove(&beside(p, end))?;
    }
    Ok(())
}

fn journal(c: &Connection) -> Result<String> {
    c.query_row("PRAGMA journal_mode", [], |r| r.get(0))
}

/// Opens `db` as it is: with the key when it's locked.
fn unlocked(db: &Path, key: &[u8; 32]) -> Result<(Connection, Kind)> {
    let c = Connection::open_with_flags(
        db,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    c.busy_timeout(Duration::from_secs(10))?;
    let kind = kind_of(&c)?;
    if kind == Kind::Locked {
        set_key(&c, key)?;
    }
    Ok((c, kind))
}

/// Locks `db` with `key` (`lock`), or makes it readable. The one it was is kept as `keep`, when given. False: it's that
/// way already, or empty.
pub fn change(db: &Path, key: &[u8; 32], lock: bool, keep: Option<&Path>) -> Result<bool> {
    let want = if lock { Kind::Locked } else { Kind::Plain };
    let new = beside(db, MAKING);
    clear(&new)?;
    let (old, kind) = unlocked(db, key)?;
    if kind == want || kind == Kind::New {
        return Ok(false);
    }
    // everything into the file itself, and nobody else writing to it (another connection's lock: a copy can't be taken
    // from the one that holds it)
    let mode = journal(&old)?;
    old.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)")?;
    let (guard, _) = unlocked(db, key)?;
    guard.execute_batch("BEGIN IMMEDIATE")?;
    let was = std::fs::metadata(db).map_err(io(db))?;
    let made = make(&old, &new, key, kind, &mode);
    if let Err(e) = made.and_then(|()| same(&old, &unlocked(&new, key)?.0)) {
        drop((guard, old));
        clear(&new)?;
        return Err(e);
    }
    guard.execute_batch("ROLLBACK")?;
    guard.close().map_err(|(_, e)| e)?;
    old.close().map_err(|(_, e)| e)?;
    let log = beside(db, "-wal");
    let now = std::fs::metadata(db).map_err(io(db))?;
    if now.len() != was.len()
        || now.modified().ok() != was.modified().ok()
        || std::fs::metadata(&log).is_ok_and(|m| m.len() > 0)
    {
        clear(&new)?;
        return Err(said(
            "something wrote to it meanwhile. Quit whatever else uses it and try again",
        ));
    }
    for end in ["-wal", "-shm", "-journal"] {
        remove(&beside(db, end))?;
        remove(&beside(&new, end))?;
    }
    std::fs::File::options()
        .write(true)
        .open(&new)
        .and_then(|f| f.sync_all())
        .map_err(io(&new))?;
    if let Some(keep) = keep {
        // (a second name for the same file, or on a disk without those a copy: the database is never missing)
        remove(keep)?;
        if std::fs::hard_link(db, keep).is_err() {
            std::fs::copy(db, keep).map_err(io(keep))?;
        }
    }
    if let Ok(m) = std::fs::metadata(db) {
        let _ = std::fs::set_permissions(&new, m.permissions());
    }
    std::fs::rename(&new, db).map_err(io(db))?;
    Ok(true)
}

/// The other kind of copy of `old`, at `new`.
fn make(old: &Connection, new: &Path, key: &[u8; 32], kind: Kind, mode: &str) -> Result<()> {
    let mut c = Connection::open(new)?;
    if kind == Kind::Locked {
        set_key(&c, key)?;
    }
    // (page by page: every row keeps its number, which VACUUM INTO would give out again)
    copy_pages(old, &mut c)?;
    // (a new key isn't taken while there's a write-ahead log)
    c.query_row("PRAGMA journal_mode = DELETE", [], |_| Ok(()))?;
    if kind == Kind::Locked {
        c.execute_batch("PRAGMA rekey = ''")?;
    } else {
        crate::set_format(&c)?;
        c.execute_batch(&format!("PRAGMA rekey = \"x'{}'\"", hex(key)))?;
    }
    c.close().map_err(|(_, e)| e)?;
    let (c, now) = unlocked(new, key)?;
    if now == kind {
        return Err(said("it couldn't be changed"));
    }
    if mode.eq_ignore_ascii_case("wal") {
        c.query_row("PRAGMA journal_mode = WAL", [], |_| Ok(()))?;
    }
    let whole: String = c.query_row("PRAGMA integrity_check(1)", [], |r| r.get(0))?;
    if whole != "ok" {
        return Err(said(format!(
            "it's damaged, so it stays as it is ({whole})"
        )));
    }
    c.close().map_err(|(_, e)| e)
}

fn copy_pages(from: &Connection, to: &mut Connection) -> Result<()> {
    use rusqlite::backup::StepResult;
    let b = rusqlite::backup::Backup::new(from, to)?;
    let mut waits = 0;
    loop {
        match b.step(4096)? {
            StepResult::Done => return Ok(()),
            StepResult::More => waits = 0,
            _ if waits < 40 => {
                waits += 1;
                std::thread::sleep(Duration::from_millis(250));
            }
            _ => return Err(said("something else is using it")),
        }
    }
}

/// Gives a locked database another key: one that came from another computer's backup.
pub fn rekey(db: &Path, from: &[u8; 32], to: &[u8; 32]) -> Result<()> {
    let (c, kind) = unlocked(db, from)?;
    if kind != Kind::Locked {
        return Ok(());
    }
    let mode = journal(&c)?;
    c.query_row("PRAGMA journal_mode = DELETE", [], |_| Ok(()))?;
    c.execute_batch(&format!("PRAGMA rekey = \"x'{}'\"", hex(to)))?;
    if mode.eq_ignore_ascii_case("wal") {
        c.query_row("PRAGMA journal_mode = WAL", [], |_| Ok(()))?;
    }
    c.close().map_err(|(_, e)| e)
}

/// Whether both hold the same: the schema, and every row of every table, its number too.
fn same(a: &Connection, b: &Connection) -> Result<()> {
    let differs = |what: &str| Err(said(format!("the copy differs from it ({what})")));
    for p in ["user_version", "application_id", "auto_vacuum", "encoding"] {
        let get = |c: &Connection| {
            c.query_row(&format!("PRAGMA {p}"), [], |r| {
                r.get::<_, rusqlite::types::Value>(0)
            })
        };
        if get(a)? != get(b)? {
            return differs(p);
        }
    }
    let schema = |c: &Connection| -> Result<Vec<(String, String, String)>> {
        c.prepare("SELECT type, name, coalesce(sql, '') FROM sqlite_master ORDER BY type, name")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect()
    };
    let there = schema(a)?;
    if there != schema(b)? {
        return differs("its tables");
    }
    for (kind, name, sql) in &there {
        // (a virtual table's rows are in the tables beside it)
        if kind != "table" || sql.to_uppercase().starts_with("CREATE VIRTUAL") {
            continue;
        }
        if !same_rows(a, b, name)? {
            return differs(name);
        }
    }
    Ok(())
}

fn same_rows(a: &Connection, b: &Connection, table: &str) -> Result<bool> {
    let t = table.replace('"', "\"\"");
    let numbered = format!("SELECT _rowid_, * FROM \"{t}\" NOT INDEXED");
    let sql = if a.prepare(&numbered).is_ok() {
        numbered
    } else {
        format!("SELECT * FROM \"{t}\" NOT INDEXED")
    };
    let (mut a, mut b) = (a.prepare(&sql)?, b.prepare(&sql)?);
    let n = a.column_count();
    let (mut a, mut b) = (a.query([])?, b.query([])?);
    loop {
        match (a.next()?, b.next()?) {
            (None, None) => return Ok(true),
            (Some(x), Some(y)) => {
                for i in 0..n {
                    let one = match (x.get_ref(i)?, y.get_ref(i)?) {
                        (ValueRef::Real(p), ValueRef::Real(q)) => p.to_bits() == q.to_bits(),
                        (p, q) => p == q,
                    };
                    if !one {
                        return Ok(false);
                    }
                }
            }
            _ => return Ok(false),
        }
    }
}
