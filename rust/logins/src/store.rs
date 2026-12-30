//! What's kept, in `<home>/logins.db`: which managers are connected, what the person allowed, and what was used. Names
//! and sites, so it's opened through `fusion_db` and locked with the rest of the library; never a secret.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::Result;
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::Serialize;

pub const FILE: &str = "logins.db";
/// Uses kept, the newest.
const KEPT: i64 = 1000;

/// A password manager the person connected.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Manager {
    pub id: String,
    /// keepass | bitwarden | 1password
    pub kind: String,
    pub name: String,
    /// The KeePass file, or the manager's program.
    pub path: PathBuf,
    /// A KeePass file's key file.
    pub key_file: Option<PathBuf>,
    /// 1Password's account.
    pub account: String,
}

/// A login somebody may use from now on, in one place.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Allowed {
    pub id: i64,
    pub asker: String,
    pub asker_name: String,
    pub manager: String,
    pub login: String,
    pub login_name: String,
    pub user: String,
    pub place: String,
    pub since: f64,
    pub last: Option<f64>,
}

/// A time a login was asked for.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Used {
    pub at: f64,
    pub asker_name: String,
    pub login_name: String,
    /// username | password | code
    pub what: String,
    pub place: String,
    pub ok: bool,
    /// Why not.
    pub why: Option<String>,
}

pub(crate) fn now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}

const TABLES: &str = "
CREATE TABLE IF NOT EXISTS managers(id TEXT PRIMARY KEY, kind TEXT NOT NULL, name TEXT NOT NULL, path TEXT NOT NULL,
    key_file TEXT, account TEXT NOT NULL DEFAULT '', added REAL NOT NULL);
CREATE TABLE IF NOT EXISTS allowed(id INTEGER PRIMARY KEY, asker TEXT NOT NULL, asker_name TEXT NOT NULL,
    manager TEXT NOT NULL REFERENCES managers(id) ON DELETE CASCADE, login TEXT NOT NULL, login_name TEXT NOT NULL,
    user TEXT NOT NULL, place TEXT NOT NULL, since REAL NOT NULL, last REAL,
    UNIQUE(asker, manager, login, place));
CREATE TABLE IF NOT EXISTS used(id INTEGER PRIMARY KEY, at REAL NOT NULL, asker_name TEXT NOT NULL,
    login_name TEXT NOT NULL, what TEXT NOT NULL, place TEXT NOT NULL, ok INTEGER NOT NULL, why TEXT);
CREATE TABLE IF NOT EXISTS choices(name TEXT PRIMARY KEY, value TEXT NOT NULL);
";

pub(crate) fn db(home: &Path) -> Result<Connection> {
    let c = fusion_db::open(home.join(FILE))?;
    c.busy_timeout(std::time::Duration::from_secs(10))?;
    c.execute_batch("PRAGMA foreign_keys = ON;")?;
    c.execute_batch(TABLES)?;
    Ok(c)
}

fn manager(r: &Row<'_>) -> Result<Manager> {
    Ok(Manager {
        id: r.get(0)?,
        kind: r.get(1)?,
        name: r.get(2)?,
        path: r.get::<_, String>(3)?.into(),
        key_file: r.get::<_, Option<String>>(4)?.map(Into::into),
        account: r.get(5)?,
    })
}

pub(crate) fn managers(c: &Connection) -> Result<Vec<Manager>> {
    c.prepare("SELECT id, kind, name, path, key_file, account FROM managers ORDER BY added, id")?
        .query_map([], manager)?
        .collect()
}

pub(crate) fn add(c: &Connection, m: &Manager) -> Result<()> {
    c.execute(
        "INSERT INTO managers(id, kind, name, path, key_file, account, added) VALUES(?, ?, ?, ?, ?, ?, ?)",
        params![
            m.id,
            m.kind,
            m.name,
            m.path.to_string_lossy(),
            m.key_file.as_ref().map(|k| k.to_string_lossy()),
            m.account,
            now()
        ],
    )
    .map(|_| ())
}

pub(crate) fn remove(c: &Connection, id: &str) -> Result<bool> {
    Ok(c.execute("DELETE FROM managers WHERE id = ?", [id])? > 0)
}

const ALLOWED: &str = "SELECT id, asker, asker_name, manager, login, login_name, user, place, since, last FROM allowed";

fn allowed_row(r: &Row<'_>) -> Result<Allowed> {
    Ok(Allowed {
        id: r.get(0)?,
        asker: r.get(1)?,
        asker_name: r.get(2)?,
        manager: r.get(3)?,
        login: r.get(4)?,
        login_name: r.get(5)?,
        user: r.get(6)?,
        place: r.get(7)?,
        since: r.get(8)?,
        last: r.get(9)?,
    })
}

pub(crate) fn allowed(c: &Connection) -> Result<Vec<Allowed>> {
    c.prepare(&format!("{ALLOWED} ORDER BY asker_name, login_name, place"))?
        .query_map([], allowed_row)?
        .collect()
}

pub(crate) fn may(
    c: &Connection,
    asker: &str,
    manager: &str,
    login: &str,
    place: &str,
) -> Result<Option<Allowed>> {
    c.query_row(
        &format!("{ALLOWED} WHERE asker = ? AND manager = ? AND login = ? AND place = ?"),
        [asker, manager, login, place],
        allowed_row,
    )
    .optional()
}

pub(crate) fn allow(c: &Connection, a: &Allowed) -> Result<()> {
    c.execute(
        "INSERT INTO allowed(asker, asker_name, manager, login, login_name, user, place, since)
         VALUES(?, ?, ?, ?, ?, ?, ?, ?) ON CONFLICT DO NOTHING",
        params![
            a.asker,
            a.asker_name,
            a.manager,
            a.login,
            a.login_name,
            a.user,
            a.place,
            now()
        ],
    )
    .map(|_| ())
}

pub(crate) fn disallow(c: &Connection, id: i64) -> Result<bool> {
    Ok(c.execute("DELETE FROM allowed WHERE id = ?", [id])? > 0)
}

/// Everything a routine was allowed, when it's deleted.
pub(crate) fn forget(c: &Connection, asker: &str) -> Result<usize> {
    c.execute("DELETE FROM allowed WHERE asker = ?", [asker])
}

pub(crate) fn note(c: &Connection, u: &Used, allowed: Option<i64>) -> Result<()> {
    c.execute(
        "INSERT INTO used(at, asker_name, login_name, what, place, ok, why) VALUES(?, ?, ?, ?, ?, ?, ?)",
        params![u.at, u.asker_name, u.login_name, u.what, u.place, u.ok, u.why],
    )?;
    c.execute(
        "DELETE FROM used WHERE id <= (SELECT max(id) FROM used) - ?",
        [KEPT],
    )?;
    if let (true, Some(id)) = (u.ok, allowed) {
        c.execute(
            "UPDATE allowed SET last = ? WHERE id = ?",
            params![u.at, id],
        )?;
    }
    Ok(())
}

pub(crate) fn used(c: &Connection, most: usize) -> Result<Vec<Used>> {
    c.prepare("SELECT at, asker_name, login_name, what, place, ok, why FROM used ORDER BY id DESC LIMIT ?")?
        .query_map([i64::try_from(most).unwrap_or(KEPT)], |r| {
            Ok(Used {
                at: r.get(0)?,
                asker_name: r.get(1)?,
                login_name: r.get(2)?,
                what: r.get(3)?,
                place: r.get(4)?,
                ok: r.get(5)?,
                why: r.get(6)?,
            })
        })?
        .collect()
}

pub(crate) fn clear_used(c: &Connection) -> Result<usize> {
    c.execute("DELETE FROM used", [])
}

pub(crate) fn choice(c: &Connection, name: &str) -> Result<Option<String>> {
    c.query_row("SELECT value FROM choices WHERE name = ?", [name], |r| {
        r.get(0)
    })
    .optional()
}

pub(crate) fn choose(c: &Connection, name: &str, value: &str) -> Result<()> {
    c.execute(
        "INSERT INTO choices(name, value) VALUES(?, ?) ON CONFLICT(name) DO UPDATE SET value = excluded.value",
        [name, value],
    )
    .map(|_| ())
}
