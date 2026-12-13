//! Catalogue extensions (ADR-025): tables a crate keeps in the catalogue file beside store.py's, made the first time
//! something writes them and never as the catalogue opens.
//!
//! Store::open makes only the original's schema (`schema.rs`, generated from store.py). The SQL console lists every
//! table and view, and recorded answers hold that list, so an extension's tables appear only once a writer needs them.
//! An extension is a [`Schema`]: numbered, forward-only [`Step`]s, its version in `meta(<key>)`, bumped after each step
//! (a crash halfway re-runs that step: every statement in a step is idempotent). Writers call [`Schema::ensure`];
//! readers ask [`Schema::present`] or [`Schema::version`], which never create anything. A catalogue at a version above
//! the binary's own is left alone (a newer build wrote it).
//!
//! What a step may hold: `CREATE TABLE`, `INDEX` or `TRIGGER … IF NOT EXISTS` (triggers on the extension's own tables
//! only); `DROP VIEW IF EXISTS` then `CREATE VIEW`; nothing else. A column comes later through the schema's `columns`
//! list (SQLite has no ADD COLUMN IF NOT EXISTS). Never: dropping or renaming a table or column, changing what a
//! column means, a trigger on store.py's tables, or an app-registered SQL function (`pytts_re`) in a trigger or view.
//! Data backfills are resumable jobs, never a step.
//!
//! Salvage copies a damaged catalogue row by row into a file Store::open made (dbcare `copy_rows`), which would leave
//! an extension's tables behind: a crate [`register`]s its extension, and `copy_rows` runs its `ensure` on the copy
//! when the damaged file carries its marker. With nothing registered (the bridges, the parity builds) salvage is as
//! before.

use std::sync::{Mutex, PoisonError};

use fusion_config::{PyError, Result};
use pycompat::Py;

use crate::sql::Conn;
use crate::store::{Db, Store, as_i64, int, is_busy, text};

/// One numbered step of an extension's schema.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Step {
    /// 1, 2, 3, …: each step once, in order.
    pub version: i64,
    /// Run with `executescript` (what was open is committed first).
    pub sql: &'static str,
    /// A failure is noted (see [`Ensured::skipped`]) and the next steps still run: for what a SQLite build may lack
    /// (FTS5). A "database is locked" is never tolerated: it is passing.
    pub tolerate: bool,
}

/// A column added after its table was made: (version, table, column, declaration).
pub type Column = (i64, &'static str, &'static str, &'static str);

/// An extension's schema: the meta key holding its version, its steps, its later columns.
#[derive(Debug, Clone, Copy)]
pub struct Schema {
    pub key: &'static str,
    pub steps: &'static [Step],
    pub columns: &'static [Column],
}

/// What [`Schema::ensure`] found and did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Ensured {
    /// The catalogue's version now.
    pub version: i64,
    /// The steps run this time.
    pub ran: Vec<i64>,
    /// Tolerated steps that failed: (version, SQLite's words).
    pub skipped: Vec<(i64, String)>,
    /// The catalogue was at a version this binary doesn't know, and was left as it was.
    pub newer: bool,
}

/// (store id, meta key, the version it was left at): connections this process brought up to date.
static READY: Mutex<Vec<(u64, &'static str, i64)>> = Mutex::new(Vec::new());
/// (store id, meta key): connections known to have the extension.
static PRESENT: Mutex<Vec<(u64, &'static str)>> = Mutex::new(Vec::new());

fn ready_at(id: u64, key: &'static str) -> Option<i64> {
    READY
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .find(|(i, k, _)| *i == id && *k == key)
        .map(|(_, _, v)| *v)
}

fn known(cache: &Mutex<Vec<(u64, &'static str)>>, id: u64, key: &'static str) -> bool {
    cache
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .contains(&(id, key))
}

fn remember(cache: &Mutex<Vec<(u64, &'static str)>>, id: u64, key: &'static str) {
    let mut c = cache.lock().unwrap_or_else(PoisonError::into_inner);
    if !c.contains(&(id, key)) {
        c.push((id, key));
    }
}

/// The version a meta value says: 0 when there is none; one that isn't a whole number counts as newer than any this
/// binary knows (left alone, read as present).
fn version_of(value: Option<&Py>) -> i64 {
    match value {
        None | Some(Py::None) => 0,
        Some(Py::Str(t)) => t.trim().parse::<i64>().unwrap_or(i64::MAX),
        Some(v) => as_i64(v).unwrap_or(i64::MAX),
    }
}

fn read_version(db: &Db, key: &str) -> Result<i64> {
    let row = db.first("SELECT value FROM meta WHERE key = ?", &[text(key)])?;
    Ok(match row {
        None => 0,
        Some(r) => version_of(r.values.first()),
    })
}

impl Schema {
    /// The newest step this binary has.
    pub fn latest(&self) -> i64 {
        self.steps.iter().map(|s| s.version).max().unwrap_or(0)
    }

    /// The catalogue's version of this extension (0: not there). Reads only.
    pub fn version(&self, st: &Store) -> Result<i64> {
        st.with(|db| read_version(db, self.key))
    }

    /// Whether the extension is in this catalogue (its key in meta). Reads only; remembered once true.
    pub fn present(&self, st: &Store) -> Result<bool> {
        if known(&PRESENT, st.id, self.key) {
            return Ok(true);
        }
        let there = st.with(|db| {
            Ok(db
                .first("SELECT 1 FROM meta WHERE key = ?", &[text(self.key)])?
                .is_some())
        })?;
        if there {
            remember(&PRESENT, st.id, self.key);
        }
        Ok(there)
    }

    /// The catalogue brought up to this binary's newest step (writers, before they write). Once per connection.
    pub fn ensure(&self, st: &Store) -> Result<Ensured> {
        if let Some(version) = ready_at(st.id, self.key) {
            return Ok(Ensured {
                version,
                newer: version > self.latest(),
                ..Ensured::default()
            });
        }
        let done = self.upgrade(st, self.latest())?;
        {
            let mut r = READY.lock().unwrap_or_else(PoisonError::into_inner);
            r.retain(|(i, k, _)| !(*i == st.id && *k == self.key));
            r.push((st.id, self.key, done.version));
        }
        remember(&PRESENT, st.id, self.key);
        Ok(done)
    }

    /// The steps up to `upto` (not past this binary's newest), whatever this process knows of the connection.
    pub fn upgrade(&self, st: &Store, upto: i64) -> Result<Ensured> {
        if self.steps.windows(2).any(|w| w[0].version >= w[1].version)
            || self.steps.first().is_some_and(|s| s.version < 1)
        {
            return Err(PyError::new(
                "RuntimeError",
                format!(
                    "extension {}: its steps aren't numbered 1, 2, 3, … in order",
                    self.key
                ),
            ));
        }
        st.with(|db| {
            let have = read_version(db, self.key)?;
            let mut out = Ensured {
                version: have,
                ..Ensured::default()
            };
            if have > self.latest() {
                out.newer = true;
                return Ok(out);
            }
            for step in self.steps {
                if step.version <= have {
                    continue;
                }
                if step.version > upto {
                    break;
                }
                match db.executescript(step.sql) {
                    Ok(()) => out.ran.push(step.version),
                    Err(e) if step.tolerate && !is_busy(&e.message) => {
                        out.skipped.push((step.version, e.message));
                    }
                    Err(e) => return Err(e),
                }
                for (_, table, column, decl) in
                    self.columns.iter().filter(|c| c.0 == step.version)
                {
                    let have_cols = db.all(&format!("PRAGMA table_info({table})"), &[])?;
                    // (a table a tolerated step didn't make has no columns to add)
                    if !have_cols.is_empty()
                        && !have_cols.iter().any(|r| r.values.get(1) == Some(&text(column)))
                    {
                        db.execute(&format!("ALTER TABLE {table} ADD COLUMN {column} {decl}"), &[])?;
                    }
                }
                db.execute(
                    "INSERT INTO meta(key, value) VALUES (?, ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                    &[text(self.key), text(&step.version.to_string())],
                )?;
                db.commit()?;
                out.version = step.version;
            }
            Ok(out)
        })
    }

    /// What this process knows of the connection forgotten (the file was put back from a backup, a test).
    pub fn forget(&self, st: &Store) {
        READY
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|(id, key, _)| !(*id == st.id && *key == self.key));
        PRESENT
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|(id, key)| !(*id == st.id && *key == self.key));
    }
}

/// An extension as salvage knows it.
#[derive(Debug, Clone, Copy)]
pub struct Extension {
    /// For the log.
    pub name: &'static str,
    /// The meta key a catalogue with the extension has (its schema's key).
    pub marker: &'static str,
    /// Makes its tables (its schema's ensure).
    pub ensure: fn(&Store) -> Result<()>,
}

static REGISTERED: Mutex<Vec<Extension>> = Mutex::new(Vec::new());

/// An extension this binary has, for salvage (once, as the program starts; again with the same name replaces it).
pub fn register(e: Extension) {
    let mut r = REGISTERED.lock().unwrap_or_else(PoisonError::into_inner);
    r.retain(|x| x.name != e.name);
    r.push(e);
}

/// The extensions registered, in the order they were.
pub fn registered() -> Vec<Extension> {
    REGISTERED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
}

/// The registered extensions whose marker the catalogue at `path` carries; none when its meta can't be read. With
/// nothing registered the file isn't opened.
pub fn marked_in(path: &str) -> Vec<Extension> {
    let all = registered();
    if all.is_empty() {
        return all;
    }
    let Ok(con) = Conn::open(path, 5.0, false) else {
        return Vec::new();
    };
    all.into_iter()
        .filter(|e| {
            con.first("SELECT 1 FROM meta WHERE key = ?", &[text(e.marker)])
                .is_ok_and(|r| r.is_some())
        })
        .collect()
}

/// The meta values of these extensions' markers in a catalogue (to put back after a copy overwrote them).
pub(crate) fn markers(con: &Conn, schema: &str, exts: &[Extension]) -> Vec<(&'static str, Py)> {
    exts.iter()
        .filter_map(|e| {
            con.first(
                &format!("SELECT value FROM {schema}.meta WHERE key = ?"),
                &[text(e.marker)],
            )
            .ok()
            .flatten()
            .and_then(|r| r.values.into_iter().next())
            .map(|v| (e.marker, v))
        })
        .collect()
}

/// `INSERT … ON CONFLICT DO UPDATE` of one meta value, in `schema` (main, or an attached one).
pub(crate) fn put_meta(con: &Conn, schema: &str, key: &str, value: &Py) -> Result<()> {
    con.execute(
        &format!(
            "INSERT INTO {schema}.meta(key, value) VALUES (?, ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value"
        ),
        &[text(key), value.clone()],
    )?;
    Ok(())
}

/// AUTOINCREMENT tables' counters carried from the old file (ids an extension promises never to reuse, deleted ones
/// included), for the tables both have; a counter only goes up.
pub(crate) fn carry_sequences(con: &Conn, tables: &[String]) -> Result<()> {
    let Ok(old) = con.all("SELECT name, seq FROM old.sqlite_sequence", &[]) else {
        return Ok(()); // (no AUTOINCREMENT table there)
    };
    for r in old {
        let (name, seq) = (r.values[0].to_str(), r.values[1].clone());
        let Some(n) = as_i64(&seq) else { continue };
        if !tables.contains(&name) {
            continue;
        }
        let have = con
            .first(
                "SELECT seq FROM main.sqlite_sequence WHERE name = ?",
                &[text(&name)],
            )
            .ok()
            .flatten();
        match have {
            Some(h) if as_i64(&h.values[0]).is_some_and(|m| m >= n) => {}
            Some(_) => {
                con.execute(
                    "UPDATE main.sqlite_sequence SET seq = ? WHERE name = ?",
                    &[int(n), text(&name)],
                )?;
            }
            None => {
                // (no row yet: the table is empty in the copy, or there is no sqlite_sequence at all)
                let _ = con.execute(
                    "INSERT INTO main.sqlite_sequence(name, seq) VALUES (?, ?)",
                    &[text(&name), int(n)],
                );
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const STEPS: &[Step] = &[
        Step {
            version: 1,
            sql: "CREATE TABLE IF NOT EXISTS xt_a (id INTEGER PRIMARY KEY AUTOINCREMENT, \
                  media_id INTEGER REFERENCES media(id) ON DELETE CASCADE, note TEXT);
                  DROP VIEW IF EXISTS xt_v; CREATE VIEW xt_v AS SELECT id, note FROM xt_a;",
            tolerate: false,
        },
        Step {
            version: 2,
            sql: "CREATE VIRTUAL TABLE IF NOT EXISTS xt_x USING no_such_module(a);",
            tolerate: true,
        },
        Step {
            version: 3,
            sql: "CREATE TABLE IF NOT EXISTS xt_b (a_id INTEGER NOT NULL REFERENCES xt_a(id) ON DELETE CASCADE, \
                  word TEXT);",
            tolerate: false,
        },
    ];
    const COLUMNS: &[Column] = &[(3, "xt_a", "extra", "TEXT")];
    const SCHEMA: Schema = Schema {
        key: "test_ext_schema",
        steps: STEPS,
        columns: COLUMNS,
    };

    struct Dir(std::path::PathBuf);
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn fresh(name: &str) -> Result<(Dir, Store)> {
        let dir = std::env::temp_dir().join(format!(
            "pytts-extend-{name}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).map_err(|e| PyError::new("OSError", e.to_string()))?;
        let db = dir.join("pytts.db");
        let st = Store::new(&db.to_string_lossy())?.open()?;
        Ok((Dir(dir), st))
    }

    fn names(st: &Store) -> Result<Vec<String>> {
        st.with(|db| {
            Ok(db
                .all("SELECT name FROM sqlite_master WHERE name LIKE 'xt\\_%' ESCAPE '\\' ORDER BY name", &[])?
                .into_iter()
                .map(|r| r.values[0].to_str())
                .collect())
        })
    }

    fn columns(st: &Store, table: &str) -> Result<Vec<String>> {
        st.with(|db| {
            Ok(db
                .all(&format!("PRAGMA table_info({table})"), &[])?
                .into_iter()
                .map(|r| r.values[1].to_str())
                .collect())
        })
    }

    #[test]
    fn steps_run_once_in_order_and_readers_create_nothing() -> Result<()> {
        let (_dir, st) = fresh("steps")?;
        // readers first: nothing there, nothing made
        assert_eq!(SCHEMA.version(&st)?, 0);
        assert!(!SCHEMA.present(&st)?);
        assert!(names(&st)?.is_empty());
        // a writer: every step, the tolerated one noted, the version bumped to the newest
        let done = SCHEMA.ensure(&st)?;
        assert_eq!(done.version, 3);
        assert_eq!(done.ran, vec![1, 3]);
        assert_eq!(done.skipped.len(), 1);
        assert_eq!(done.skipped[0].0, 2);
        assert!(
            done.skipped[0].1.contains("no_such_module"),
            "{:?}",
            done.skipped
        );
        assert!(!done.newer);
        assert_eq!(names(&st)?, vec!["xt_a", "xt_b", "xt_v"]);
        assert_eq!(
            columns(&st, "xt_a")?,
            vec!["id", "media_id", "note", "extra"]
        );
        assert!(SCHEMA.present(&st)?);
        // again: nothing to do (remembered), and with the memory gone too
        assert_eq!(SCHEMA.ensure(&st)?.ran, Vec::<i64>::new());
        SCHEMA.forget(&st);
        let again = SCHEMA.ensure(&st)?;
        assert_eq!((again.version, again.ran.len()), (3, 0));
        Ok(())
    }

    #[test]
    fn each_earlier_version_comes_up_to_the_same_schema() -> Result<()> {
        let (_d0, whole) = fresh("whole")?;
        SCHEMA.ensure(&whole)?;
        let want = whole.with(|db| {
            Ok(db
                .all("SELECT type, name, sql FROM sqlite_master WHERE name LIKE 'xt\\_%' ESCAPE '\\' ORDER BY name", &[])?
                .into_iter()
                .map(|r| r.values)
                .collect::<Vec<_>>())
        })?;
        for start in 1..=3 {
            let (_d, st) = fresh(&format!("from{start}"))?;
            let first = SCHEMA.upgrade(&st, start)?;
            assert_eq!(first.version, start);
            let done = SCHEMA.ensure(&st)?;
            assert_eq!(done.version, 3);
            assert_eq!(
                done.ran,
                (start + 1..=3).filter(|v| *v != 2).collect::<Vec<_>>()
            );
            let got = st.with(|db| {
                Ok(db
                    .all("SELECT type, name, sql FROM sqlite_master WHERE name LIKE 'xt\\_%' ESCAPE '\\' ORDER BY name", &[])?
                    .into_iter()
                    .map(|r| r.values)
                    .collect::<Vec<_>>())
            })?;
            assert_eq!(got, want, "from v{start}");
        }
        Ok(())
    }

    #[test]
    fn a_step_cut_short_runs_again_and_a_newer_catalogue_is_left_alone() -> Result<()> {
        // a crash after step 1's SQL but before its version was written: it runs again, without error
        let (_d, st) = fresh("crash")?;
        st.with(|db| db.executescript(STEPS[0].sql))?;
        let done = SCHEMA.ensure(&st)?;
        assert_eq!((done.version, done.ran.clone()), (3, vec![1, 3]));
        // a catalogue a newer build brought to v4: untouched, its tables as they were
        let (_d2, newer) = fresh("newer")?;
        newer.with(|db| {
            db.execute(
                "INSERT INTO meta(key, value) VALUES ('test_ext_schema', '4')",
                &[],
            )?;
            db.commit()
        })?;
        let left = SCHEMA.ensure(&newer)?;
        assert!(left.newer);
        assert_eq!(left.version, 4);
        assert!(names(&newer)?.is_empty());
        assert_eq!(SCHEMA.version(&newer)?, 4);
        assert!(SCHEMA.present(&newer)?);
        // a value that isn't a number: as newer
        assert_eq!(version_of(Some(&text("v7"))), i64::MAX);
        assert_eq!(version_of(Some(&text(" 2 "))), 2);
        Ok(())
    }

    #[test]
    fn steps_out_of_order_are_refused() -> Result<()> {
        let (_d, st) = fresh("order")?;
        const BAD: &[Step] = &[
            Step {
                version: 2,
                sql: "SELECT 1",
                tolerate: false,
            },
            Step {
                version: 1,
                sql: "SELECT 1",
                tolerate: false,
            },
        ];
        let bad = Schema {
            key: "test_bad_schema",
            steps: BAD,
            columns: &[],
        };
        let e = bad
            .ensure(&st)
            .err()
            .ok_or_else(|| PyError::new("AssertionError", "accepted"))?;
        assert_eq!(e.kind, "RuntimeError");
        assert_eq!(bad.version(&st)?, 0);
        Ok(())
    }

    #[test]
    fn registering_twice_keeps_one() {
        fn none(_: &Store) -> Result<()> {
            Ok(())
        }
        register(Extension {
            name: "test-twice",
            marker: "test_twice_schema",
            ensure: none,
        });
        register(Extension {
            name: "test-twice",
            marker: "test_twice_schema",
            ensure: none,
        });
        assert_eq!(
            registered()
                .iter()
                .filter(|e| e.name == "test-twice")
                .count(),
            1
        );
    }
}
