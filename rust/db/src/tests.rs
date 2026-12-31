use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};

use super::*;

const KEY: [u8; 32] = [0x2b; 32];
const WORDS: &str = "PASSPORT-ZX0000001";

/// The key is the process's: one test at a time.
static ONE: Mutex<()> = Mutex::new(());

struct Dir(
    PathBuf,
    #[expect(dead_code, reason = "held until the test ends")] MutexGuard<'static, ()>,
);

impl Dir {
    fn new(name: &str) -> Dir {
        let one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        forget_key();
        let d = std::env::temp_dir().join(format!("fusion-db-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Dir(d, one)
    }
    fn at(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        forget_key();
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn fill(c: &Connection) {
    c.execute_batch("PRAGMA journal_mode = WAL; CREATE TABLE t(x TEXT)")
        .unwrap();
    c.execute("INSERT INTO t VALUES (?)", [WORDS]).unwrap();
}

fn rows(c: &Connection) -> Result<i64> {
    c.query_row("SELECT COUNT(*) FROM t", [], |r| r.get(0))
}

fn has_words(p: &Path) -> bool {
    std::fs::read(p).is_ok_and(|b| b.windows(WORDS.len()).any(|w| w == WORDS.as_bytes()))
}

#[test]
fn plain_ones_stay_plain_with_a_key() {
    let d = Dir::new("plain");
    let p = d.at("a.db");
    assert_eq!(kind(&p).unwrap(), Kind::New);
    fill(&open(&p).unwrap());
    assert_eq!(kind(&p).unwrap(), Kind::Plain);
    use_key(&KEY, true);
    let c = open(&p).unwrap();
    assert_eq!(rows(&c).unwrap(), 1);
    fill_more(&c);
    drop(c);
    assert_eq!(kind(&p).unwrap(), Kind::Plain);
    forget_key();
    assert_eq!(rows(&open(&p).unwrap()).unwrap(), 2);
}

fn fill_more(c: &Connection) {
    c.execute("INSERT INTO t VALUES (?)", [WORDS]).unwrap();
}

#[test]
fn new_ones_are_locked_and_need_the_key() {
    let d = Dir::new("locked");
    let p = d.at("a.db");
    use_key(&KEY, false);
    fill(&open(d.at("plain.db")).unwrap());
    assert_eq!(kind(d.at("plain.db")).unwrap(), Kind::Plain);
    use_key(&KEY, true);
    let c = open(&p).unwrap();
    fill(&c);
    assert_eq!(kind(&p).unwrap(), Kind::Locked);
    assert!(beside(&p, "-wal").exists());
    for f in [p.clone(), beside(&p, "-wal"), beside(&p, "-shm")] {
        assert!(!has_words(&f), "{} is readable", f.display());
    }
    // a second connection, read only, while the first is open
    let ro = open_with_flags(&p, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    assert_eq!(rows(&ro).unwrap(), 1);
    drop((ro, c));
    use_key(&[1; 32], true);
    assert!(rows(&open(&p).unwrap()).is_err(), "another key");
    forget_key();
    assert!(rows(&open(&p).unwrap()).is_err(), "no key");
    no_key("the Keychain said no");
    assert!(open(&p).unwrap_err().to_string().contains("Keychain"));
    assert!(open(d.at("another.db")).is_err(), "no second archive");
    assert_eq!(rows(&open(d.at("plain.db")).unwrap()).unwrap(), 1);
    use_key(&KEY, true);
    assert_eq!(rows(&open(&p).unwrap()).unwrap(), 1);
}

#[test]
fn memory_and_exports_are_plain() {
    let d = Dir::new("memory");
    use_key(&KEY, true);
    fill(&open(":memory:").unwrap());
    let p = d.at("out.db");
    fill(&open_plain(&p).unwrap());
    assert_eq!(kind(&p).unwrap(), Kind::Plain);
}

/// What an interrupted write leaves is put back rightly, whichever kind the file is, and looking at the kind first
/// touches none of it.
#[test]
fn an_interrupted_write_is_undone() {
    for new_ones in [false, true] {
        for journal in ["DELETE", "WAL"] {
            let d = Dir::new("cut");
            use_key(&KEY, new_ones);
            let p = d.at("a.db");
            let c = open(&p).unwrap();
            c.execute_batch(&format!(
                "PRAGMA journal_mode = {journal}; PRAGMA cache_size = 5; PRAGMA wal_autocheckpoint = 0; \
                 CREATE TABLE t(x TEXT);"
            ))
            .unwrap();
            for _ in 0..500 {
                c.execute("INSERT INTO t VALUES (?)", [WORDS.repeat(20)])
                    .unwrap();
            }
            c.execute_batch("BEGIN").unwrap();
            c.execute("UPDATE t SET x = 'half'", []).unwrap();
            // the files as a power cut would leave them
            let cut = d.at("cut.db");
            for end in ["", "-journal", "-wal"] {
                let from = beside(&p, end);
                if from.exists() {
                    std::fs::copy(from, beside(&cut, end)).unwrap();
                }
            }
            let after = open(&cut).unwrap();
            let ok: String = after
                .query_row("PRAGMA integrity_check", [], |r| r.get(0))
                .unwrap();
            let half: i64 = after
                .query_row("SELECT COUNT(*) FROM t WHERE x = 'half'", [], |r| r.get(0))
                .unwrap();
            assert_eq!(
                (ok.as_str(), half, rows(&after).unwrap()),
                ("ok", 0, 500),
                "{journal}, locked: {new_ones}"
            );
        }
    }
}

#[test]
fn a_copy_is_whole_and_of_the_same_kind() {
    for new_ones in [false, true] {
        let d = Dir::new("copy");
        use_key(&KEY, new_ones);
        let p = d.at("a.db");
        let c = open(&p).unwrap();
        fill(&c);
        let to = d.at("b.db");
        // someone else goes on writing
        let stop = std::sync::atomic::AtomicBool::new(false);
        std::thread::scope(|s| {
            s.spawn(|| {
                while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                    fill_more(&c2(&p));
                }
            });
            let went = copy(&p, &to);
            stop.store(true, std::sync::atomic::Ordering::Relaxed);
            went.unwrap();
        });
        assert_eq!(kind(&to).unwrap(), kind(&p).unwrap());
        assert!(rows(&open(&to).unwrap()).unwrap() >= 1);
        assert_eq!(has_words(&to), !new_ones);
    }
}

#[test]
fn a_readable_copy_opens_without_the_key() {
    for new_ones in [false, true] {
        let d = Dir::new("readable");
        use_key(&KEY, new_ones);
        let p = d.at("a.db");
        fill(&open(&p).unwrap());
        let to = d.at("out.db");
        copy_readable(&p, &to).unwrap();
        assert_eq!(kind(&to).unwrap(), Kind::Plain);
        assert!(has_words(&to));
        let n = rows(&open_plain(&to).unwrap()).unwrap();
        assert_eq!(n, rows(&open(&p).unwrap()).unwrap());
        let left: Vec<_> = std::fs::read_dir(to.parent().unwrap())
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.contains(".copying"))
            .collect();
        assert!(left.is_empty(), "{left:?}");
    }
}

fn c2(p: &Path) -> Connection {
    open(p).unwrap()
}

/// Looking at a file doesn't let go of a lock this process has on it.
#[test]
fn looking_keeps_the_locks() {
    let d = Dir::new("locks");
    use_key(&KEY, true);
    let p = d.at("a.db");
    let c = open(&p).unwrap();
    c.execute_batch("CREATE TABLE t(x TEXT); BEGIN EXCLUSIVE")
        .unwrap();
    assert_eq!(kind(&p).unwrap(), Kind::Locked);
    let other = open(&p).unwrap();
    other.busy_timeout(Duration::ZERO).unwrap();
    assert!(rows(&other).is_err());
    // (another process asks the system, not SQLite's list in this one)
    if let Ok(out) = std::process::Command::new("python3")
        .args(["-I", "-c", "import fcntl,sys\nf=open(sys.argv[1],'r+b')\ntry:\n fcntl.lockf(f,fcntl.LOCK_EX|fcntl.LOCK_NB,510,1073741826)\n print('free')\nexcept OSError:\n print('held')"])
        .arg(&p)
        .output()
        && cfg!(target_os = "linux")
    {
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "held");
    }
}

#[test]
fn one_of_the_other_kind_can_be_attached() {
    let d = Dir::new("attach");
    let (plain, locked) = (d.at("plain.db"), d.at("locked.db"));
    fill(&open(&plain).unwrap());
    use_key(&KEY, true);
    fill(&open(&locked).unwrap());
    for main in [&plain, &locked] {
        for (n, other) in [&plain, &locked].into_iter().enumerate() {
            let c = open(main).unwrap();
            let path = d.at(&format!("copy-{n}.db"));
            copy(other, &path).unwrap();
            attach(&c, path.to_str().unwrap(), "old").unwrap();
            let there: i64 = c
                .query_row("SELECT count(*) FROM old.t", [], |r| r.get(0))
                .unwrap();
            assert_eq!(there, rows(&c).unwrap());
            assert!(there > 0);
            drop(c);
            std::fs::remove_file(&path).unwrap();
        }
    }
}

/// A database with what a change could lose: gaps in the row numbers, a search index, a table without row numbers.
fn rich(p: &Path) {
    let c = open(p).unwrap();
    c.execute_batch(
        "PRAGMA journal_mode = WAL; PRAGMA user_version = 7;
         CREATE TABLE a(x TEXT, y REAL, z BLOB); CREATE INDEX ax ON a(x);
         WITH RECURSIVE c(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM c WHERE n<5000)
         INSERT INTO a SELECT 'PASSPORT-ZX0000001 ' || n, n / 7.0, randomblob(40) FROM c;
         DELETE FROM a WHERE rowid % 3 = 0;
         CREATE TABLE w(k TEXT PRIMARY KEY, v) WITHOUT ROWID; INSERT INTO w VALUES ('k', NULL);
         CREATE TABLE s(id INTEGER PRIMARY KEY AUTOINCREMENT, t); INSERT INTO s(t) VALUES (1), (2);
         CREATE VIEW v AS SELECT x FROM a;
         CREATE TRIGGER tr AFTER INSERT ON s BEGIN SELECT 1; END;",
    )
    .unwrap();
}

fn rowids(p: &Path) -> Vec<i64> {
    let c = open(p).unwrap();
    let mut s = c.prepare("SELECT rowid FROM a ORDER BY rowid").unwrap();
    s.query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_>>()
        .unwrap()
}

#[test]
fn a_database_is_locked_and_opened_again_whole() {
    let d = Dir::new("change");
    let (db, kept) = (d.at("a.db"), d.at("a.db.readable"));
    rich(&db);
    let before = rowids(&db);
    use_key(&KEY, true);
    assert!(change(&db, &KEY, true, Some(&kept)).unwrap());
    assert_eq!(kind(&db).unwrap(), Kind::Locked);
    assert_eq!(kind(&kept).unwrap(), Kind::Plain);
    assert!(!has_words(&db) && has_words(&kept));
    assert_eq!(
        (rowids(&db), rowids(&kept)),
        (before.clone(), before.clone())
    );
    let mode: String = open(&db)
        .unwrap()
        .query_row("PRAGMA journal_mode", [], |r| r.get(0))
        .unwrap();
    assert_eq!(mode, "wal");
    // again: nothing to do
    assert!(!change(&db, &KEY, true, None).unwrap());
    // another key, and back to a readable one
    let other = [9u8; 32];
    rekey(&db, &KEY, &other).unwrap();
    assert!(
        open(&db)
            .and_then(|c| c.execute_batch("SELECT * FROM a"))
            .is_err()
    );
    assert!(change(&db, &other, false, None).unwrap());
    assert_eq!(kind(&db).unwrap(), Kind::Plain);
    assert_eq!(rowids(&db), before);
    for end in [".changing", "-wal", ".changing-wal", ".changing-shm"] {
        assert!(!std::fs::metadata(beside(&db, end)).is_ok_and(|m| m.len() > 0));
    }
}

#[test]
fn one_in_use_or_damaged_stays_as_it_is() {
    let d = Dir::new("change-not");
    let db = d.at("a.db");
    rich(&db);
    // someone writing
    let c = open(&db).unwrap();
    c.execute_batch("BEGIN IMMEDIATE; INSERT INTO w VALUES ('m', 1)")
        .unwrap();
    assert!(change(&db, &KEY, true, None).is_err());
    c.execute_batch("COMMIT; PRAGMA wal_checkpoint(TRUNCATE)")
        .unwrap();
    drop(c);
    assert_eq!(kind(&db).unwrap(), Kind::Plain);
    // a page of rubbish in the middle
    let mut b = std::fs::read(&db).unwrap();
    let at = b.len() / 2 / 4096 * 4096;
    b[at..at + 4096].fill(0xaa);
    std::fs::write(&db, &b).unwrap();
    assert!(change(&db, &KEY, true, None).is_err());
    assert_eq!(std::fs::read(&db).unwrap(), b);
    assert!(!beside(&db, ".changing").exists());
}

/// A copy the disk makes while somebody else writes and the log is put into the database: always whole, and as it was at
/// one moment.
#[cfg(unix)]
#[test]
fn a_copy_the_disk_makes_is_whole() {
    use std::sync::atomic::{AtomicBool, Ordering};
    // (another program copies: opening the file here and closing it would drop this process's locks on it)
    fn by_cp(a: &Path, b: &Path) -> std::io::Result<()> {
        let done = std::process::Command::new("cp").arg(a).arg(b).status()?;
        done.success()
            .then_some(())
            .ok_or_else(|| std::io::Error::other("cp"))
    }
    // (on a Mac, the disk's own way)
    let by: clone::By = if cfg!(target_os = "macos") {
        clone::file
    } else {
        by_cp
    };
    for (mode, new_ones) in [("WAL", false), ("WAL", true), ("DELETE", false)] {
        let d = Dir::new("clone");
        use_key(&KEY, new_ones);
        let p = d.at("a.db");
        open(&p)
            .unwrap()
            .execute_batch(&format!(
                "PRAGMA journal_mode = {mode}; CREATE TABLE a(n INTEGER, x TEXT); CREATE TABLE b(n INTEGER)"
            ))
            .unwrap();
        let stop = AtomicBool::new(false);
        std::thread::scope(|s| {
            s.spawn(|| {
                let c = open(&p).unwrap();
                c.busy_timeout(Duration::from_secs(20)).unwrap();
                c.execute_batch("PRAGMA synchronous = OFF; PRAGMA wal_autocheckpoint = 20")
                    .unwrap();
                let mut n = 0;
                while !stop.load(Ordering::Relaxed) {
                    n += 1;
                    c.execute_batch(&format!(
                        "BEGIN; INSERT INTO a VALUES ({n}, hex(randomblob(3000))); INSERT INTO b VALUES ({n}); \
                         UPDATE a SET x = hex(randomblob(2000)) WHERE n = {n} / 2; DELETE FROM a WHERE n < {n} - 300; COMMIT"
                    ))
                    .unwrap();
                }
            });
            for k in 0..40 {
                let to = d.at(&format!("b{k}.db"));
                let went = clone::copy(&p, &to, by);
                if !went {
                    stop.store(true, Ordering::Relaxed);
                }
                assert!(went, "{mode} {k}");
                assert!(!beside(&to, "-wal").exists());
                let c = open(&to).unwrap();
                let fine: String = c
                    .query_row("PRAGMA integrity_check", [], |r| r.get(0))
                    .unwrap();
                assert_eq!(fine, "ok");
                let (a, b): (Option<i64>, Option<i64>) = c
                    .query_row(
                        "SELECT (SELECT max(n) FROM a), (SELECT max(n) FROM b)",
                        [],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .unwrap();
                assert_eq!(a, b);
            }
            stop.store(true, Ordering::Relaxed);
        });
        // one that can't be made leaves nothing, and an older copy is never touched
        let to = d.at("c.db");
        assert!(!clone::copy(&p, &to, |_, _| Err(std::io::Error::other(
            "no"
        ))));
        assert!(!to.exists());
        assert!(!clone::copy(&p, &d.at("b1.db"), by) && d.at("b1.db").exists());
    }
}
