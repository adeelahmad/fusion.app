//! The vault's own lock (ADR-226): a key of its own that this computer doesn't keep, opened with a passphrase of its
//! own or with the recovery key. It's off until the person turns it on.
//!
//! `<home>/vault/lock.json` has the key, locked twice (Argon2id over the passphrase; HKDF over the recovery key). While
//! the vault is locked, its files and what Fusion made from them have that key ([`door::change_vault`]), and what Fusion
//! found in them is out of the databases ([`crate::vault_words`]), in each folder's `found.json`.
//!
//! Open, it locks itself once nothing used it for [`MINUTES`], when the computer slept, and when Fusion closes. If
//! Fusion is stopped before that, it does so as it starts next: until then the key is in `open.key`, locked with the
//! key of the files Fusion makes.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use argon2::{Algorithm, Argon2, Params, Version};
use fusion_config::{PyError, Result};
use fusion_crypt::door;
use fusion_secret::Zeroizing;
use rusqlite::{Connection, TransactionBehavior};
use serde_json::{Value, json};

use crate::backup;
use crate::offsite::{self, Here};
use crate::vault;
use crate::vault_words::{self as words, Roots};

/// It locks itself after this long without use.
pub const MINUTES: u64 = 10;
const LOCK: &str = "lock.json";
const OPEN: &str = "open.key";
const FOUND: &str = "found.json";
/// How often it's looked at while it's open.
const LOOK: Duration = Duration::from_secs(5);
/// Argon2id: 256 MB for each guess, three times over.
const MEMORY: u32 = 256 << 10;
const PASSES: u32 = 3;

fn err(m: impl Into<String>) -> PyError {
    PyError::new("LockError", m)
}

fn os(e: &std::io::Error, p: &Path) -> PyError {
    fusion_config::path::os_error(e, &p.to_string_lossy())
}

fn sql(e: rusqlite::Error) -> PyError {
    PyError::new("OperationalError", e.to_string())
}

fn at(h: &Here, name: &str) -> PathBuf {
    vault::root(&h.home).join(name)
}

/// Whether the vault has a lock of its own.
pub fn on(h: &Here) -> bool {
    at(h, LOCK).is_file()
}

/// One thing at a time: moving a file in or out, opening, locking.
pub(crate) fn turn() -> MutexGuard<'static, ()> {
    static TURN: Mutex<()> = Mutex::new(());
    TURN.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The vault can be worked in: it has no lock of its own, or it's open.
pub(crate) fn needs_open(h: &Here) -> Result<()> {
    if on(h) && !door::vault_is_open() {
        return Err(err(
            "the vault is locked. Open it first (Settings › Backups)",
        ));
    }
    Ok(())
}

fn way(name: &str, id: &str) -> Vec<u8> {
    format!("fusion-vault {name} {id}").into_bytes()
}

fn from_passphrase(passphrase: &str, salt: &[u8], m: u32, t: u32) -> Result<Zeroizing<[u8; 32]>> {
    // (a changed file mustn't take all the memory, or make guessing cheap)
    if !(64 << 10..=2 << 20).contains(&m) || !(1..=20).contains(&t) {
        return Err(err(
            "the vault's lock is damaged. Put it back from a backup",
        ));
    }
    let bad = |e: argon2::Error| err(e.to_string());
    let params = Params::new(m, t, 1, Some(32)).map_err(bad)?;
    let mut out = Zeroizing::new([0u8; 32]);
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(passphrase.trim().as_bytes(), salt, &mut *out)
        .map_err(bad)?;
    Ok(out)
}

/// The two ways in, for a key.
fn sealed_with_passphrase(doc: &mut Value, key: &[u8; 32], passphrase: &str) -> Result<()> {
    let id = doc["id"].as_str().unwrap_or_default().to_string();
    let salt = backup::random_bytes(16)?;
    let kek = from_passphrase(passphrase, &salt, MEMORY, PASSES)?;
    doc["argon2id"] = json!({"salt": backup::b64(&salt), "m": MEMORY, "t": PASSES, "p": 1});
    doc["passphrase"] = json!(backup::b64(&backup::seal(
        &*kek,
        key,
        &way("passphrase", &id)
    )?));
    Ok(())
}

fn sealed_with_recovery(doc: &mut Value, key: &[u8; 32], raw: &[u8]) -> Result<()> {
    let id = doc["id"].as_str().unwrap_or_default().to_string();
    let kek = backup::hkdf(raw, b"fusion-vault recovery");
    doc["recovery"] = json!(backup::b64(&backup::seal(
        &*kek,
        key,
        &way("recovery", &id)
    )?));
    Ok(())
}

fn doc(h: &Here) -> Result<Value> {
    let p = at(h, LOCK);
    let text = std::fs::read_to_string(&p).map_err(|e| os(&e, &p))?;
    serde_json::from_str(&text)
        .map_err(|_| err("the vault's lock is damaged. Put it back from a backup"))
}

fn keep(h: &Here, doc: &Value) -> Result<()> {
    backup::write_private(&at(h, LOCK), &doc.to_string())
}

/// After five wrong ones, each next try waits longer.
struct Tries {
    wrong: u32,
    last: Option<Instant>,
}

static TRIES: Mutex<Tries> = Mutex::new(Tries {
    wrong: 0,
    last: None,
});

fn wait_for(wrong: u32) -> Duration {
    match wrong {
        0..5 => Duration::ZERO,
        n => Duration::from_secs((5u64 << (n - 5).min(6)).min(300)),
    }
}

/// The vault's key, with its passphrase or the recovery key.
fn unlocked(h: &Here, secret: &str) -> Result<Zeroizing<[u8; 32]>> {
    let doc = doc(h)?;
    let mut tries = TRIES.lock().unwrap_or_else(PoisonError::into_inner);
    let wait = wait_for(tries.wrong);
    if let Some(left) = tries
        .last
        .and_then(|l| wait.checked_sub(l.elapsed()))
        .filter(|d| !d.is_zero())
    {
        return Err(err(format!(
            "too many wrong tries. Try again in {} seconds",
            left.as_secs() + 1
        )));
    }
    let id = doc["id"].as_str().unwrap_or_default();
    let blob = |k: &str| backup::unb64(doc[k].as_str().unwrap_or_default());
    let mut got = None;
    if let Ok(raw) = backup::recovery_bytes(secret).map(Zeroizing::new) {
        got = backup::open(
            &*backup::hkdf(&raw, b"fusion-vault recovery"),
            &blob("recovery")?,
            &way("recovery", id),
        )
        .ok();
    }
    if got.is_none() && !secret.trim().is_empty() {
        let k = &doc["argon2id"];
        let n = |v: &Value| v.as_u64().and_then(|n| u32::try_from(n).ok()).unwrap_or(0);
        let salt = backup::unb64(k["salt"].as_str().unwrap_or_default())?;
        let kek = from_passphrase(secret, &salt, n(&k["m"]), n(&k["t"]))?;
        got = backup::open(&*kek, &blob("passphrase")?, &way("passphrase", id)).ok();
    }
    let got = got
        .map(Zeroizing::new)
        .and_then(|g| <[u8; 32]>::try_from(g.as_slice()).ok());
    match got {
        Some(k) => {
            tries.wrong = 0;
            Ok(Zeroizing::new(k))
        }
        None => {
            tries.wrong += 1;
            tries.last = Some(Instant::now());
            Err(err(
                "that isn't the vault's passphrase, nor your recovery key",
            ))
        }
    }
}

/// Kept while the vault is open, so a Fusion that was stopped can lock it when it starts next.
fn note_open(h: &Here, key: &[u8; 32]) -> Result<()> {
    let Some(files) = backup::local_keys_of(h, crate::locked::FILES) else {
        return Ok(());
    };
    let p = at(h, OPEN);
    let write = || -> std::io::Result<()> {
        use std::io::Write as _;
        let mut w = door::create_with(&p, files.secret())?;
        w.write_all(key)?;
        w.finish()
    };
    write().map_err(|e| os(&e, &p))
}

fn noted(h: &Here) -> Option<Zeroizing<[u8; 32]>> {
    let raw = Zeroizing::new(door::read(at(h, OPEN)).ok()?);
    <[u8; 32]>::try_from(raw.as_slice())
        .ok()
        .map(Zeroizing::new)
}

fn gone(p: &Path) -> Result<()> {
    match std::fs::remove_file(p) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(os(&e, p)),
        _ => Ok(()),
    }
}

/// A database the vault's rows leave: what's deleted is written over.
fn database(p: &Path) -> Result<Connection> {
    let con = fusion_db::open(p).map_err(sql)?;
    con.busy_timeout(Duration::from_secs(60)).map_err(sql)?;
    con.execute_batch("PRAGMA foreign_keys = ON; PRAGMA secure_delete = ON;")
        .map_err(sql)?;
    Ok(con)
}

/// What's in the vault, by its folder.
struct Inside {
    folder: String,
    roots: Roots,
    /// Its words are out of the databases.
    sealed: bool,
}

fn catalogue(h: &Here) -> Result<Connection> {
    let p = offsite::catalogue(h).unwrap_or_else(|| h.home.join("pytts.db"));
    // (its table, brought up to date)
    let st = fusion_catalogue::Store::new(&p.to_string_lossy())?.open()?;
    vault::SCHEMA.ensure(&st)?;
    database(&p)
}

fn inside(con: &Connection) -> Result<Vec<Inside>> {
    let mut st = con
        .prepare("SELECT folder, media_id, resource_id, sealed FROM vault ORDER BY at")
        .map_err(sql)?;
    let rows = st
        .query_map([], |r| {
            Ok(Inside {
                folder: r.get(0)?,
                roots: Roots {
                    media: r.get::<_, Option<i64>>(1)?.into_iter().collect(),
                    resources: r.get::<_, Option<i64>>(2)?.into_iter().collect(),
                },
                sealed: r.get::<_, i64>(3)? != 0,
            })
        })
        .map_err(sql)?;
    rows.collect::<rusqlite::Result<_>>().map_err(sql)
}

/// What Fusion made from a file, on the disk.
fn made(h: &Here, con: &Connection, roots: &Roots) -> Result<Vec<PathBuf>> {
    let store = fusion_resources::DerivedStore::for_home(&h.home, &h.env);
    let mut out = Vec::new();
    for f in words::made(con, roots)? {
        let p = store.path_of(&f)?;
        if p.is_file() {
            out.push(p);
        }
    }
    Ok(out)
}

fn vectors(h: &Here) -> Option<PathBuf> {
    Some(fusion_reads::rag::vectors_path(&h.home)).filter(|p| p.is_file())
}

fn runs(h: &Here) -> Option<PathBuf> {
    Some(h.home.join("flows.db")).filter(|p| p.is_file())
}

/// What Fusion made from a file that's taken out has the key of the other files it makes again.
pub(crate) fn made_readable(
    h: &Here,
    st: &fusion_catalogue::Store,
    what: vault::What,
) -> Result<()> {
    if !on(h) {
        return Ok(());
    }
    let roots = match what {
        vault::What::Recording(n) => Roots {
            media: vec![n],
            ..Roots::default()
        },
        vault::What::File(n) => Roots {
            resources: vec![n],
            ..Roots::default()
        },
    };
    for p in made(h, &database(Path::new(&st.path))?, &roots)? {
        door::change_vault(&p, false).map_err(|e| os(&e, &p))?;
    }
    Ok(())
}

/// The columns of the workflows' record that hold what was read, for runs that are over.
const RUNS: [(&str, &[&str], &str); 2] = [
    (
        "items",
        &["inputs", "outputs", "checkpoint", "error", "failure"],
        "state NOT IN ('ready', 'running', 'retry', 'blocked')",
    ),
    ("logs", &["msg", "fields"], "1"),
];

/// What the record of runs says about these files. `out`: and it's emptied.
fn runs_of(con: &Connection, roots: &Roots, out: bool) -> rusqlite::Result<Vec<Value>> {
    let mut all = Vec::new();
    let ids = json!(roots.resources).to_string();
    for (table, columns, over) in RUNS {
        let there: i64 = con.query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?",
            [table],
            |r| r.get(0),
        )?;
        if there == 0 {
            continue;
        }
        let which = format!("resource_id IN (SELECT value FROM json_each(?)) AND {over}");
        let mut st = con.prepare(&format!(
            "SELECT id, {} FROM {table} WHERE {which}",
            columns.join(", ")
        ))?;
        let rows = st.query_map([&ids], |r| {
            let mut had = Vec::new();
            for i in 0..columns.len() {
                had.push(r.get::<_, Option<String>>(i + 1)?);
            }
            Ok(json!({"table": table, "id": r.get::<_, i64>(0)?, "had": had}))
        })?;
        for r in rows {
            let r = r?;
            if r["had"]
                .as_array()
                .is_some_and(|h| h.iter().any(|v| v.as_str().is_some_and(|t| !t.is_empty())))
            {
                all.push(r);
            }
        }
        if out {
            let set: Vec<String> = columns
                .iter()
                .map(|c| format!("{c} = {}", if *c == "msg" { "''" } else { "NULL" }))
                .collect();
            con.execute(
                &format!("UPDATE {table} SET {} WHERE {which}", set.join(", ")),
                [&ids],
            )?;
        }
    }
    Ok(all)
}

fn runs_back(con: &Connection, from: &Value) -> rusqlite::Result<()> {
    for r in from.as_array().into_iter().flatten() {
        let Some((table, columns, _)) = RUNS.iter().find(|t| r["table"] == t.0) else {
            continue;
        };
        let set: Vec<String> = columns.iter().map(|c| format!("{c} = ?")).collect();
        let mut had: Vec<rusqlite::types::Value> = r["had"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|v| {
                v.as_str()
                    .map_or(rusqlite::types::Value::Null, |t| t.to_string().into())
            })
            .collect();
        had.push(r["id"].as_i64().unwrap_or(0).into());
        con.execute(
            &format!("UPDATE {table} SET {} WHERE id = ?", set.join(", ")),
            rusqlite::params_from_iter(had),
        )?;
    }
    Ok(())
}

/// A folder's words taken out of the databases, and its files locked with the vault's key.
fn seal(h: &Here, con: &mut Connection, i: &Inside) -> Result<()> {
    let dir = vault::root(&h.home).join(&i.folder);
    let found = dir.join(FOUND);
    let saved = || -> Result<Value> {
        let b = door::read(&found).map_err(|e| os(&e, &found))?;
        serde_json::from_slice(&b).map_err(|e| err(format!("{}: {e}", found.display())))
    };
    let whole = if i.sealed {
        // (stopped after the catalogue, before the rest)
        let v = saved()?;
        let ids = |k: &str| {
            v["whole"][k]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_i64)
                .collect()
        };
        Roots {
            media: ids("media"),
            resources: ids("resources"),
        }
    } else {
        for p in made(h, con, &i.roots)? {
            door::change_vault(&p, true).map_err(|e| os(&e, &p))?;
        }
        for e in std::fs::read_dir(&dir).map_err(|e| os(&e, &dir))?.flatten() {
            if e.path().is_file() {
                door::change_vault(&e.path(), true).map_err(|x| os(&x, &e.path()))?;
            }
        }
        // (from here on nothing else writes in the catalogue, so nothing is found between keeping it and taking it)
        let tx = con
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sql)?;
        let whole = words::whole(&tx, &i.roots)?;
        let all = json!({
            "format": 1,
            "whole": {"media": whole.media, "resources": whole.resources},
            "catalogue": words::read(&tx, &i.roots)?,
            "vectors": vectors(h).map(|p| words::read(&database(&p)?, &whole)).transpose()?,
            "runs": runs(h).map(|p| runs_of(&database(&p)?, &whole, false).map_err(sql)).transpose()?,
        });
        let part = dir.join("found.part");
        let text = Zeroizing::new(all.to_string());
        door::write_in_vault(&part, text.as_bytes())
            .and_then(|_| std::fs::rename(&part, &found))
            .map_err(|e| os(&e, &found))?;
        if saved()? != all {
            return Err(err(
                "what was found in a file of the vault didn't come back as it was written",
            ));
        }
        words::take(&tx, &i.roots)?;
        tx.execute(
            "UPDATE vault SET sealed = 1, was = '' WHERE folder = ?",
            [&i.folder],
        )
        .map_err(sql)?;
        tx.commit().map_err(sql)?;
        whole
    };
    if let Some(p) = vectors(h) {
        let mut v = database(&p)?;
        let tx = v
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sql)?;
        words::take(&tx, &whole)?;
        tx.commit().map_err(sql)?;
    }
    if let Some(p) = runs(h) {
        runs_of(&database(&p)?, &whole, true).map_err(sql)?;
    }
    Ok(())
}

/// A folder's words put back in the databases.
fn unseal(h: &Here, con: &mut Connection, i: &Inside) -> Result<()> {
    let found = vault::root(&h.home).join(&i.folder).join(FOUND);
    if !i.sealed {
        return Ok(());
    }
    let raw = Zeroizing::new(door::read(&found).map_err(|e| os(&e, &found))?);
    let all: Value =
        serde_json::from_slice(&raw).map_err(|e| err(format!("{}: {e}", found.display())))?;
    // (the catalogue last: once it has them back, the rest is there too)
    if let Some(p) = vectors(h).filter(|_| all["vectors"].is_object()) {
        let mut v = database(&p)?;
        let tx = v
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sql)?;
        words::give(&tx, &all["vectors"])?;
        tx.commit().map_err(sql)?;
    }
    if let Some(p) = runs(h) {
        runs_back(&database(&p)?, &all["runs"]).map_err(sql)?;
    }
    let was = vault::about(h, &i.folder)?
        .files()
        .first()
        .map(|f| f.1.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tx = con
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(sql)?;
    words::give(&tx, &all["catalogue"])?;
    tx.execute(
        "UPDATE vault SET sealed = 0, was = ? WHERE folder = ?",
        (was, &i.folder),
    )
    .map_err(sql)?;
    tx.commit().map_err(sql)
}

/// Copies Fusion made for the browser: made again when they're asked for.
fn clear_copies(h: &Here, since: Option<SystemTime>) {
    for d in ["web", "gallery", "tracks"] {
        for p in door::below(&h.cache.join(d)) {
            let new = std::fs::metadata(&p)
                .and_then(|m| m.modified())
                .is_ok_and(|t| since.is_none_or(|s| t >= s));
            if new {
                let _ = std::fs::remove_file(p);
            }
        }
    }
}

static OPENED: Mutex<Option<SystemTime>> = Mutex::new(None);
/// Something moved in since: copies of it may be older than that.
static MOVED: AtomicBool = AtomicBool::new(false);

pub(crate) fn moved_in() {
    MOVED.store(true, Ordering::SeqCst);
}

/// The vault's key forgotten, and the pieces of videos kept in memory to play.
fn shut() {
    door::close_vault();
    fusion_reads::pieces::forget();
}

/// Everything in the vault locked away, and its key forgotten.
fn close_now(h: &Here) -> Result<()> {
    fusion_reads::pieces::forget();
    let mut con = catalogue(h)?;
    let mut failed = None;
    for i in inside(&con)? {
        // (one that fails doesn't keep the others open)
        if let Err(e) = seal(h, &mut con, &i) {
            failed.get_or_insert(e);
        }
    }
    let since = OPENED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .filter(|_| !MOVED.load(Ordering::SeqCst));
    clear_copies(h, since);
    if let Some(e) = failed {
        return Err(e);
    }
    // (what was deleted leaves the log of changes too)
    let _ = con.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()));
    gone(&at(h, OPEN))?;
    MOVED.store(false, Ordering::SeqCst);
    shut();
    Ok(())
}

/// Locks the vault now.
pub fn close(h: &Here) -> Result<()> {
    let _turn = turn();
    close_held(h)
}

fn close_held(h: &Here) -> Result<()> {
    if !on(h) {
        return Ok(());
    }
    if !door::vault_is_open() {
        // (the computer slept, and the key went with that)
        let Some(k) = noted(h) else { return Ok(()) };
        door::open_vault(&k);
    }
    let went = close_now(h);
    if went.is_err() {
        // (it's tried again: until then its files are locked, though Fusion may still have their words)
        shut();
    }
    went
}

fn opened(h: &Here, key: &[u8; 32]) -> Result<()> {
    note_open(h, key)?;
    door::open_vault(key);
    OPENED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .replace(SystemTime::now());
    watch(h);
    let mut con = catalogue(h)?;
    for i in inside(&con)? {
        door::vault_idle();
        unseal(h, &mut con, &i)?;
    }
    Ok(())
}

/// Opens the vault with its passphrase, or with the recovery key.
pub fn open(h: &Here, secret: &str) -> Result<()> {
    if !on(h) {
        return Err(err("the vault has no passphrase of its own"));
    }
    let _turn = turn();
    if door::vault_is_open() {
        return Ok(());
    }
    if !door::has_key() {
        return Err(err(
            "Fusion's own files are locked, and their key isn't on this computer",
        ));
    }
    let key = unlocked(h, secret)?;
    if at(h, OPEN).is_file() {
        // (what a stop left half done is finished first)
        close_held(h)?;
    }
    opened(h, &key)
}

/// Locks the vault once nothing used it for a while, or the computer slept.
fn watch(h: &Here) {
    static WATCHING: AtomicBool = AtomicBool::new(false);
    if WATCHING.swap(true, Ordering::SeqCst) {
        return;
    }
    let h = Here::new(h.cfg.clone(), h.env.clone(), h.home.clone());
    let started = std::thread::Builder::new()
        .name("vault".into())
        .spawn(move || {
            let mut said = false;
            loop {
                std::thread::sleep(LOOK);
                if door::vault_idle().is_some_and(|d| d < Duration::from_secs(MINUTES * 60)) {
                    continue;
                }
                if !at(&h, OPEN).is_file() {
                    shut();
                    WATCHING.store(false, Ordering::SeqCst);
                    // (opened again in between: that one found this still watching)
                    if door::vault_is_open() && !WATCHING.swap(true, Ordering::SeqCst) {
                        continue;
                    }
                    return;
                }
                if let Err(e) = close(&h)
                    && !std::mem::replace(&mut said, true)
                {
                    eprintln!(
                        "fusion: the vault couldn't be locked: {}. Fusion goes on trying",
                        e.message
                    );
                }
            }
        });
    if started.is_err() {
        WATCHING.store(false, Ordering::SeqCst);
    }
}

/// Gives the vault its own key and passphrase. The recovery key is asked for because it opens the vault too.
pub fn turn_on(h: &Here, passphrase: &str, recovery: &str) -> Result<()> {
    if !vault::ready(h) {
        return Err(err("lock the databases first (Settings › Backups)"));
    }
    backup::good_enough(passphrase).map_err(|e| err(e.message))?;
    crate::locked::recovery_typed(h, recovery)?;
    let raw = Zeroizing::new(backup::recovery_bytes(recovery)?);
    let _turn = turn();
    if on(h) {
        return Err(err("the vault has a passphrase already"));
    }
    let key = Zeroizing::new(backup::random_bytes(32)?);
    let key: Zeroizing<[u8; 32]> = Zeroizing::new(
        key.as_slice()
            .try_into()
            .map_err(|_| err("this computer gave no secure random numbers"))?,
    );
    let mut doc = json!({"format": 1, "id": backup::hex(&backup::random_bytes(8)?)});
    sealed_with_passphrase(&mut doc, &key, passphrase)?;
    sealed_with_recovery(&mut doc, &key, &raw)?;
    let dir = vault::root(&h.home);
    std::fs::create_dir_all(&dir).map_err(|e| os(&e, &dir))?;
    note_open(h, &key)?;
    keep(h, &doc)?;
    // (nothing is locked with it before it's sure that the passphrase and the recovery key both open it)
    let same = |secret: &str| unlocked(h, secret).is_ok_and(|k| *k == *key);
    if !same(passphrase) || !same(recovery) {
        gone(&at(h, LOCK))?;
        gone(&at(h, OPEN))?;
        return Err(err(
            "the vault's key didn't open again after it was locked. Nothing was changed",
        ));
    }
    moved_in();
    door::open_vault(&key);
    watch(h);
    close_now(h)
}

/// Takes the vault's own lock away: its files have the key of the ones Fusion makes again.
pub fn turn_off(h: &Here, secret: &str) -> Result<()> {
    if !on(h) {
        return Ok(());
    }
    // (asked for even while it's open)
    unlocked(h, secret)?;
    open(h, secret)?;
    let _turn = turn();
    let con = catalogue(h)?;
    for i in inside(&con)? {
        if i.sealed {
            return Err(err("the vault locked itself meanwhile. Try again"));
        }
        for p in made(h, &con, &i.roots)? {
            door::change_vault(&p, false).map_err(|e| os(&e, &p))?;
        }
    }
    for p in door::below(&vault::root(&h.home)) {
        door::change_vault(&p, false).map_err(|e| os(&e, &p))?;
        if p.file_name().is_some_and(|n| n == FOUND) {
            gone(&p)?;
        }
    }
    gone(&at(h, LOCK))?;
    gone(&at(h, OPEN))?;
    door::close_vault();
    Ok(())
}

/// Another passphrase, with the one it has or the recovery key.
pub fn change_passphrase(h: &Here, secret: &str, passphrase: &str) -> Result<()> {
    backup::good_enough(passphrase).map_err(|e| err(e.message))?;
    let _turn = turn();
    let key = unlocked(h, secret)?;
    let mut doc = doc(h)?;
    sealed_with_passphrase(&mut doc, &key, passphrase)?;
    keep(h, &doc)
}

/// Whether a new recovery key can be made: the vault takes it too, so it must be open.
pub(crate) fn can_renew(h: &Here) -> Result<()> {
    needs_open(h).map_err(|_| err("open the vault first, so the new recovery key opens it too"))
}

pub(crate) fn recovery_renewed(h: &Here, raw: &[u8]) -> Result<()> {
    if !on(h) {
        return Ok(());
    }
    let key = door::vault_key()
        .ok_or_else(|| err("open the vault first, so the new recovery key opens it too"))?;
    let key: &[u8; 32] = key
        .bytes()
        .try_into()
        .map_err(|_| err("the vault's key isn't whole"))?;
    let mut doc = doc(h)?;
    sealed_with_recovery(&mut doc, key, raw)?;
    keep(h, &doc)
}

/// Fusion starts, and it was stopped while the vault was open: it's open again for `first`, then locked.
pub(crate) fn started(h: &Here, first: impl FnOnce() -> Result<()>) -> Result<()> {
    if let Some(k) = noted(h).filter(|_| door::has_key() && on(h)) {
        moved_in();
        door::open_vault(&k);
        let went = first();
        return close(h).and(went);
    }
    if on(h) { Ok(()) } else { first() }
}

/// The vault's files alone, for a command that copies one out: the databases aren't touched.
pub fn open_files(h: &Here, secret: &str) -> Result<()> {
    if on(h) {
        door::open_vault(&*unlocked(h, secret)?);
        // (so it isn't taken for a computer that slept)
        std::thread::spawn(|| {
            while door::vault_idle().is_some() {
                std::thread::sleep(LOOK);
            }
        });
    }
    Ok(())
}

/// For Settings: whether it has a lock of its own, and whether it's open.
pub fn status(h: &Here) -> Value {
    json!({"on": on(h), "open": on(h) && door::vault_is_open(), "minutes": MINUTES})
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use fusion_catalogue::Store;

    use super::*;
    use crate::locked::tests::{a_home, alone};
    use crate::vault::What;

    const WORDS: &str = "PASSPORT-ZX0000001";
    const PASS: &str = "seven grey herons";

    fn io(e: std::io::Error) -> PyError {
        err(e.to_string())
    }

    /// Every row there is, but for counters.
    fn everything(con: &Connection) -> Result<BTreeMap<String, Vec<String>>> {
        let go = || -> rusqlite::Result<BTreeMap<String, Vec<String>>> {
            let names: Vec<String> = con
                .prepare("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE '%\\_fts\\_%' ESCAPE '\\' AND name NOT IN ('meta', 'sqlite_sequence')")?
                .query_map([], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            let mut out = BTreeMap::new();
            for n in names {
                let mut st = con.prepare(&format!("SELECT * FROM {n}"))?;
                let many = st.column_count();
                let mut rows: Vec<String> = st
                    .query_map([], |r| {
                        let all: Vec<String> = (0..many)
                            .map(|i| {
                                r.get_ref(i).map(|v| {
                                    v.as_str().map_or_else(|_| format!("{v:?}"), str::to_string)
                                })
                            })
                            .collect::<rusqlite::Result<_>>()?;
                        Ok(all.join("|"))
                    })?
                    .collect::<rusqlite::Result<_>>()?;
                rows.sort();
                out.insert(n, rows);
            }
            Ok(out)
        };
        go().map_err(sql)
    }

    fn finds(con: &Connection, table: &str, word: &str) -> i64 {
        con.query_row(
            &format!("SELECT COUNT(*) FROM {table} WHERE {table} MATCH ?"),
            [word],
            |r| r.get(0),
        )
        .unwrap_or(-1)
    }

    fn telling(all: &BTreeMap<String, Vec<String>>) -> Vec<&String> {
        all.iter()
            .filter(|(_, rows)| {
                rows.iter()
                    .any(|r| r.contains("PASSPORT") || r.contains("heron") || r.contains("Zelda"))
            })
            .map(|(n, _)| n)
            .collect()
    }

    #[test]
    fn waiting_grows_with_wrong_tries() {
        assert_eq!(wait_for(4), Duration::ZERO);
        assert_eq!(wait_for(5), Duration::from_secs(5));
        assert!(wait_for(7) > wait_for(6));
        assert_eq!(wait_for(4000), Duration::from_secs(300));
    }

    #[test]
    fn a_locked_vault_tells_nothing_and_gives_everything_back() -> Result<()> {
        if alone("vault_lock::tests::a_locked_vault_tells_nothing_and_gives_everything_back")? {
            return Ok(());
        }
        let root = std::env::temp_dir().join(format!("fusion-vault-lock-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let h = a_home(&root, "home");
        let own = root.join("mine");
        std::fs::create_dir_all(&own).map_err(io)?;
        let made_key = crate::locked::plain(&backup::set_passphrase(
            &h,
            "correct horse battery",
            "",
            "",
        )?);
        let recovery = made_key["recovery_key"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        let files = backup::local_keys_of(&h, crate::locked::FILES).ok_or_else(|| err("no key"))?;
        door::use_key(files.secret(), true);
        std::fs::write(h.home.join(crate::locked::MARKER), "{}").map_err(io)?;

        let st = Store::new(&h.home.join("pytts.db").to_string_lossy())?.open()?;
        fusion_resources::schema::SCHEMA.ensure(&st)?;
        vault::SCHEMA.ensure(&st)?;
        let con = database(&h.home.join("pytts.db"))?;
        let (call, scan) = (own.join("Visit to Zelda.m4a"), own.join("scan.pdf"));
        std::fs::write(&call, WORDS).map_err(io)?;
        std::fs::write(&scan, WORDS).map_err(io)?;
        let derived = fusion_resources::DerivedStore::for_home(&h.home, &h.env);
        let memo = fusion_resources::memo::parse(&"ab".repeat(32))?;
        let page = derived.put(&memo, "page.txt", WORDS.as_bytes())?;
        let (file, page) = (page.file, page.path);
        con.execute_batch(&format!(
            "INSERT INTO media(id, path, name, dir, title, notes, tags) VALUES
               (1, 'x', 'other.m4a', 'd', 'other', NULL, NULL),
               (2, '{}', 'Visit to Zelda.m4a', 'd', 'the heron', 'a heron', 'heron');
             INSERT INTO results(media_id, kind, status, transcript, outputs, speech) VALUES
               (1, 'ok', 'done', 'plain', NULL, NULL), (2, 'ok', 'done', '{WORDS}', NULL, '{{\"segments\": 2}}');
             INSERT INTO voices(id, name) VALUES (1, 'Omar');
             INSERT INTO speakers(id, media_id, label, voice_id) VALUES (1, 1, 'A', 1), (2, 2, 'A', 1);
             INSERT INTO windows(id, speaker_id, t0, t1, emb) VALUES (1, 2, 0.1, 2.5, x'00ff10');
             INSERT INTO segments(id, media_id, idx, t0, t1, text) VALUES (1, 1, 0, 0, 1, 'plain words'),
               (2, 2, 0, 0.1, 1.7, 'a heron {WORDS}'), (3, 2, 1, 2, 3, 'heron again');
             INSERT INTO highlights(id, media_id, idx0, off0, idx1, off1, quote, created, updated) VALUES (1, 2, 0, 0, 0, 3, 'heron', 1, 1);
             INSERT INTO notes(id, media_id, idx, t, text, created, updated, highlight_id) VALUES (1, 2, 0, 0.5, 'my heron', 1, 1, 1);
             INSERT INTO chats(id, media_id, title, created, updated) VALUES (1, 2, 'heron?', 1, 1);
             INSERT INTO chat_messages(id, chat_id, role, content, at) VALUES (1, 1, 'user', 'which heron', 1);
             INSERT INTO kg_entities(id, name, type, key, origin, created, updated) VALUES
               (1, 'Oslo', 'Location', 'oslo', 'ai', 1, 1), (2, 'Zelda', 'Person', 'zelda', 'ai', 1, 1),
               (3, 'Zelda Kept', 'Person', 'kept', 'user', 1, 1);
             UPDATE kg_entities SET name = 'Kept' WHERE id = 3;
             INSERT INTO kg_relations(id, src, dst, type, origin, created, updated) VALUES (1, 2, 1, 'lives_in', 'ai', 1, 1);
             INSERT INTO kg_evidence(id, media_id, entity_id, relation_id, idx, quote, origin, created) VALUES
               (1, 1, 1, NULL, 0, 'plain', 'ai', 1), (2, 2, 1, NULL, 0, 'heron', 'ai', 1), (3, 2, 2, NULL, 0, 'heron', 'ai', 1),
               (4, 2, NULL, 1, 0, 'heron', 'ai', 1), (5, 2, 3, NULL, 0, 'heron', 'ai', 1);
             INSERT INTO kg_files(media_id, digest, dirty) VALUES (2, 'd', 0);
             INSERT INTO extra_fts(text, kind, ref, label, media_id) VALUES ('the heron', 'title', '', 't', 2);
             INSERT INTO resources(id, uid, kind, media_id, path, name, first_seen, updated) VALUES
               (5, 'u5', 'audio', 2, NULL, 'Zelda', 1, 1), (7, 'u7', 'document', NULL, '{}', 'heron.pdf', 1, 1);
             INSERT INTO derivatives(id, resource_id, kind, key, producer, file, memo, created) VALUES (1, 7, 'page', 'k', 'p', '{file}', 'mm', 1);
             INSERT INTO derivatives(id, resource_id, kind, key, producer, data, parent_id, created) VALUES (2, 7, 'text', 'k2', 'p', 'heron', 1, 1);
             INSERT INTO resource_text(id, resource_id, derivative_id, kind, text) VALUES (1, 7, 2, 'page', 'a heron {WORDS}');
             INSERT INTO flow_memo(key, step, version, inputs, outputs, at) VALUES ('mm', 's', 1, '', 'heron', 1);",
            call.display(),
            scan.display()
        ))
        .map_err(sql)?;
        let vectors_at = fusion_reads::rag::vectors_path(&h.home);
        std::fs::create_dir_all(vectors_at.parent().unwrap_or(&root)).map_err(io)?;
        let vec = database(&vectors_at)?;
        vec.execute_batch(
            "CREATE TABLE chunks(model TEXT, media_id INTEGER, text TEXT, vector BLOB);
             CREATE TABLE text_index(model TEXT, resource_id INTEGER, digest TEXT, PRIMARY KEY(model, resource_id));
             INSERT INTO chunks VALUES ('m', 1, 'plain', x'01'), ('m', 2, 'heron', x'02');
             INSERT INTO text_index VALUES ('m', 7, 'heron');",
        )
        .map_err(sql)?;
        let flows = database(&h.home.join("flows.db"))?;
        flows
            .execute_batch(
                "CREATE TABLE items(id INTEGER PRIMARY KEY, resource_id INTEGER, state TEXT, inputs TEXT, outputs TEXT,
                   checkpoint TEXT, error TEXT, failure TEXT);
                 INSERT INTO items VALUES (1, 7, 'done', NULL, 'heron', NULL, NULL, NULL), (2, 9, 'done', NULL, 'plain', NULL, NULL, NULL);",
            )
            .map_err(sql)?;

        vault::put_in(&h, &st, What::Recording(2))?;
        vault::put_in(&h, &st, What::File(7))?;
        let before = (everything(&con)?, everything(&vec)?, everything(&flows)?);
        assert_eq!(
            (
                finds(&con, "segments_fts", "heron"),
                finds(&con, "resource_fts", "heron")
            ),
            (2, 1)
        );
        let titles = |b: &(BTreeMap<_, _>, BTreeMap<_, _>, BTreeMap<_, _>)| {
            (
                telling(&b.0).len(),
                telling(&b.1).len(),
                telling(&b.2).len(),
            )
        };
        assert!(titles(&before).0 > 12);

        // on: it takes a good passphrase and the recovery key, and is locked at once
        assert!(turn_on(&h, "short", &recovery).is_err());
        assert!(turn_on(&h, PASS, "ABCD").is_err());
        assert!(!on(&h));
        turn_on(&h, PASS, &recovery)?;
        assert!(on(&h) && !door::vault_is_open() && !at(&h, OPEN).exists());
        let shut = (everything(&con)?, everything(&vec)?, everything(&flows)?);
        assert_eq!(
            titles(&shut),
            (0, 0, 0),
            "{:?} {:?}",
            telling(&shut.0),
            telling(&shut.1)
        );
        assert_eq!(
            (
                finds(&con, "segments_fts", "heron"),
                finds(&con, "resource_fts", "heron")
            ),
            (0, 0)
        );
        assert_eq!(finds(&con, "extra_fts", "heron"), 0);
        assert!(door::in_vault(&page) && door::read(&page).is_err());
        let v = vault::list(&h, &st)?;
        assert_eq!(
            (v["items"].as_array().map(Vec::len), &v["hidden"]),
            (Some(0), &json!(["m2", "x7"]))
        );
        assert!(vault::folders(&h).is_empty());
        assert!(vault::take_out(&h, &st, What::Recording(2), None).is_err());
        // (other people's things are as they were)
        assert!(
            shut.0["segments"].iter().any(|r| r.contains("plain words"))
                || shut.0["segments"].len() == 1
        );
        assert_eq!(shut.0["kg_entities"].len(), 2);

        // open: every row as it was
        assert!(open(&h, "seven grey hero").is_err());
        open(&h, PASS)?;
        assert!(door::vault_is_open());
        assert_eq!(everything(&con)?, before.0);
        assert_eq!(everything(&vec)?, before.1);
        assert_eq!(everything(&flows)?, before.2);
        assert_eq!(finds(&con, "segments_fts", "heron"), 2);
        assert_eq!(door::read(&page).map_err(io)?, WORDS.as_bytes());
        assert_eq!(vault::folders(&h).len(), 2);

        // locked again; newer rows take the numbers, the graph finds a name again, and the recovery key opens it
        close(&h)?;
        con.execute_batch(
            "INSERT INTO segments(media_id, idx, t0, t1, text) VALUES (1, 1, 1, 2, 'newer');
             INSERT INTO speakers(media_id, label) VALUES (1, 'B');
             INSERT INTO kg_entities(name, type, key, origin, created, updated) VALUES ('Zelda', 'Person', 'zelda', 'ai', 2, 2);
             INSERT INTO kg_evidence(media_id, entity_id, idx, quote, origin, created) SELECT 1, id, 1, 'newer', 'ai', 2 FROM kg_entities WHERE key = 'zelda';",
        )
        .map_err(sql)?;
        open(&h, &recovery.to_lowercase())?;
        let count = |q: &str| con.query_row(q, [], |r| r.get::<_, i64>(0)).map_err(sql);
        assert_eq!(count("SELECT COUNT(*) FROM segments")?, 4);
        assert_eq!(
            count(
                "SELECT COUNT(*) FROM windows w JOIN speakers s ON s.id = w.speaker_id WHERE s.media_id = 2"
            )?,
            1
        );
        assert_eq!(
            count("SELECT COUNT(*) FROM kg_entities WHERE key = 'zelda'")?,
            1
        );
        assert_eq!(
            count(
                "SELECT COUNT(*) FROM kg_evidence e JOIN kg_entities k ON k.id = e.entity_id WHERE k.key = 'zelda'"
            )?,
            2
        );
        assert_eq!(
            count(
                "SELECT COUNT(*) FROM kg_relations r JOIN kg_entities k ON k.id = r.src WHERE k.key = 'zelda'"
            )?,
            1
        );
        assert_eq!(count("SELECT COUNT(*) FROM pragma_foreign_key_check")?, 0);

        // Fusion was stopped while it was open: it's locked as it starts
        door::close_vault();
        assert!(at(&h, OPEN).exists());
        started(&h, || Ok(()))?;
        assert!(!at(&h, OPEN).exists() && !door::vault_is_open());
        assert!(
            telling(&everything(&con)?)
                .iter()
                .all(|t| *t == "kg_entities")
        );

        // another passphrase; taken out; and the lock taken away
        assert!(change_passphrase(&h, "wrong one, this is", "another good one").is_err());
        change_passphrase(&h, PASS, "another good one")?;
        assert!(open(&h, PASS).is_err());
        open(&h, "another good one")?;
        assert_eq!(vault::take_out(&h, &st, What::File(7), None)?, scan);
        assert_eq!(std::fs::read(&scan).map_err(io)?, WORDS.as_bytes());
        assert!(!door::in_vault(&page) && door::is_ours(&page));
        turn_off(&h, "another good one")?;
        assert!(!on(&h) && !door::vault_is_open());
        assert_eq!(vault::take_out(&h, &st, What::Recording(2), None)?, call);
        assert_eq!(
            count("SELECT COUNT(*) FROM segments WHERE media_id = 2")?,
            2
        );
        door::forget_key();
        let _ = std::fs::remove_dir_all(&root);
        Ok(())
    }
}
