//! What a device keeps of the others: `<home>/sync/theirs.db`. Their files' words and meaning, to search, and which
//! clips came from where. All but the clips' marks is made again from the folder when it's lost.

use std::path::Path;

use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;

use crate::Result;
use crate::wire::{Device, File, Gone, Meaning, Part};

pub const DIR: &str = "sync";
const DB: &str = "theirs.db";

fn sql(e: rusqlite::Error) -> String {
    format!("What came from your other devices couldn't be read or written: {e}")
}

const SCHEMA: &str = "
CREATE TABLE devices (id TEXT PRIMARY KEY, name TEXT NOT NULL, n INTEGER NOT NULL, at INTEGER NOT NULL);
CREATE TABLE parts (device TEXT NOT NULL, kind TEXT NOT NULL, key TEXT NOT NULL, name TEXT NOT NULL,
  bytes INTEGER NOT NULL, PRIMARY KEY (device, kind, key)) WITHOUT ROWID;
CREATE TABLE files (id INTEGER PRIMARY KEY, device TEXT NOT NULL, part TEXT NOT NULL, ref TEXT NOT NULL,
  kind TEXT NOT NULL, title TEXT NOT NULL, dated REAL, data TEXT NOT NULL, UNIQUE (device, ref));
CREATE INDEX files_part ON files(device, part);
CREATE TABLE texts (id INTEGER PRIMARY KEY, file INTEGER NOT NULL, t0 REAL, page INTEGER, who TEXT NOT NULL,
  text TEXT NOT NULL);
CREATE INDEX texts_file ON texts(file);
CREATE VIRTUAL TABLE texts_fts USING fts5(text, content='texts', content_rowid='id',
  tokenize='unicode61 remove_diacritics 2');
CREATE TRIGGER texts_in AFTER INSERT ON texts BEGIN
  INSERT INTO texts_fts(rowid, text) VALUES (new.id, new.text);
END;
CREATE TRIGGER texts_out AFTER DELETE ON texts BEGIN
  INSERT INTO texts_fts(texts_fts, rowid, text) VALUES ('delete', old.id, old.text);
END;
CREATE TABLE meaning (device TEXT NOT NULL, part TEXT NOT NULL, model TEXT NOT NULL, dims INTEGER NOT NULL,
  rows TEXT NOT NULL, vectors BLOB NOT NULL, PRIMARY KEY (device, part));
CREATE TABLE clips (id TEXT PRIMARY KEY, last INTEGER NOT NULL) WITHOUT ROWID;
CREATE TABLE gone (id TEXT PRIMARY KEY, at INTEGER NOT NULL, mine INTEGER NOT NULL) WITHOUT ROWID;
PRAGMA user_version = 1;
";

pub struct Kept {
    db: Connection,
}

/// A file found on another device.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Hit {
    /// Its number here ([`Kept::file`]).
    pub id: i64,
    pub device: String,
    /// The device's name.
    pub on: String,
    #[serde(flatten)]
    pub file: File,
    pub passages: Vec<Found>,
    /// Found by what it means, not by its words.
    pub meaning: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Found {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub t0: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub page: Option<i64>,
    pub who: String,
    pub text: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Counts {
    pub files: u64,
    pub bytes: u64,
}

fn matching(q: &str, joint: &str) -> Option<String> {
    let words: Vec<String> = q
        .split(|c: char| !(c.is_alphanumeric() || !c.is_ascii()))
        .filter(|w| !w.is_empty())
        .take(12)
        .map(|w| format!("\"{}\"", w.replace('"', "")))
        .collect();
    (!words.is_empty()).then(|| words.join(joint))
}

impl Kept {
    pub fn open(home: &Path) -> Result<Kept> {
        let dir = home.join(DIR);
        let disk = |e: std::io::Error| format!("{} couldn't be made: {e}", dir.display());
        std::fs::create_dir_all(&dir).map_err(disk)?;
        let at = dir.join(DB);
        let db = Connection::open(&at).map_err(sql)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for (p, mode) in [(&dir, 0o700), (&at, 0o600)] {
                std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode)).map_err(disk)?;
            }
        }
        db.busy_timeout(std::time::Duration::from_secs(30))
            .map_err(sql)?;
        db.execute_batch(
            "PRAGMA auto_vacuum = INCREMENTAL; PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL; \
             PRAGMA secure_delete = ON;",
        )
        .map_err(sql)?;
        let version: i64 = db
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .map_err(sql)?;
        match version {
            0 => db
                .execute_batch(&format!("BEGIN IMMEDIATE; {SCHEMA} COMMIT;"))
                .map_err(sql)?,
            1 => {}
            _ => {
                return Err(
                    "What came from your other devices was saved by a newer Fusion. Update this one to open it."
                        .into(),
                );
            }
        }
        Ok(Kept { db })
    }

    /// The newest list seen of a device, by its number (0: none).
    pub fn seen(&self, device: &str) -> Result<u64> {
        self.db
            .query_row("SELECT n FROM devices WHERE id = ?", [device], |r| {
                r.get::<_, i64>(0)
            })
            .optional()
            .map(|n| n.unwrap_or(0).max(0) as u64)
            .map_err(sql)
    }

    pub fn saw(&self, d: &Device, n: u64, at: i64) -> Result<()> {
        self.db
            .execute(
                "INSERT INTO devices(id, name, n, at) VALUES (?1, ?2, ?3, ?4) \
                 ON CONFLICT(id) DO UPDATE SET name = ?2, n = ?3, at = ?4",
                params![d.id, d.name, n as i64, at],
            )
            .map(|_| ())
            .map_err(sql)
    }

    /// Whether this very part was taken in before.
    pub fn has(&self, device: &str, p: &Part) -> Result<bool> {
        self.db
            .query_row(
                "SELECT name FROM parts WHERE device = ? AND kind = ? AND key = ?",
                [device, &p.kind, &p.key],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .map(|n| n.as_deref() == Some(p.name.as_str()))
            .map_err(sql)
    }

    /// The part was taken in.
    pub fn took(&self, device: &str, p: &Part) -> Result<()> {
        self.db
            .execute(
                "INSERT OR REPLACE INTO parts(device, kind, key, name, bytes) VALUES (?, ?, ?, ?, ?)",
                params![device, p.kind, p.key, p.name, p.bytes as i64],
            )
            .map(|_| ())
            .map_err(sql)
    }

    fn drop_part(&self, device: &str, kind: &str, key: &str) -> Result<()> {
        let part = [device, key];
        let run = |q: &str| self.db.execute(q, part).map(|_| ()).map_err(sql);
        if kind == crate::wire::FILES {
            run(
                "DELETE FROM texts WHERE file IN (SELECT id FROM files WHERE device = ? AND part = ?)",
            )?;
            run("DELETE FROM files WHERE device = ? AND part = ?")?;
        }
        if kind == crate::wire::MEANING {
            run("DELETE FROM meaning WHERE device = ? AND part = ?")?;
        }
        self.db
            .execute(
                "DELETE FROM parts WHERE device = ? AND kind = ? AND key = ?",
                [device, kind, key],
            )
            .map(|_| ())
            .map_err(sql)
    }

    fn whole<T>(&self, f: impl FnOnce() -> Result<T>) -> Result<T> {
        self.db.execute_batch("BEGIN IMMEDIATE").map_err(sql)?;
        match f() {
            Ok(v) => self.db.execute_batch("COMMIT").map_err(sql).map(|()| v),
            Err(e) => {
                let _ = self.db.execute_batch("ROLLBACK");
                Err(e)
            }
        }
    }

    /// Lets go of what a device no longer lists, of the kinds searched here.
    pub fn only(&self, device: &str, parts: &[Part]) -> Result<()> {
        let mine: Vec<(String, String)> = self
            .db
            .prepare("SELECT kind, key FROM parts WHERE device = ?")
            .and_then(|mut s| {
                s.query_map([device], |r| Ok((r.get(0)?, r.get(1)?)))?
                    .collect()
            })
            .map_err(sql)?;
        let listed: std::collections::HashSet<(&str, &str)> = parts
            .iter()
            .map(|p| (p.kind.as_str(), p.key.as_str()))
            .collect();
        self.whole(|| {
            for (kind, key) in &mine {
                if !listed.contains(&(kind.as_str(), key.as_str())) {
                    self.drop_part(device, kind, key)?;
                }
            }
            Ok(())
        })?;
        self.tidy()
    }

    /// The devices kept here that aren't in the folder any more go, with their files. Their clips stay.
    pub fn only_devices(&self, ids: &[String]) -> Result<()> {
        let there: Vec<String> = self
            .db
            .prepare("SELECT id FROM devices")
            .and_then(|mut s| s.query_map([], |r| r.get(0))?.collect())
            .map_err(sql)?;
        for d in there.iter().filter(|d| !ids.contains(d)) {
            self.forget(d)?;
        }
        Ok(())
    }

    pub fn forget(&self, device: &str) -> Result<()> {
        self.only(device, &[])?;
        self.db
            .execute("DELETE FROM devices WHERE id = ?", [device])
            .map(|_| ())
            .map_err(sql)
    }

    fn tidy(&self) -> Result<()> {
        self.db
            .prepare("PRAGMA incremental_vacuum(4000)")
            .and_then(|mut s| {
                let mut rows = s.query([])?;
                while rows.next()?.is_some() {}
                Ok(())
            })
            .map_err(sql)
    }

    /// A part of a device's files, in place of the one before it.
    pub fn take_files(&self, device: &str, p: &Part, files: &[File]) -> Result<()> {
        self.whole(|| {
            self.drop_part(device, &p.kind, &p.key)?;
            for f in files {
                let bare = File {
                    text: Vec::new(),
                    ..f.clone()
                };
                let data = serde_json::to_string(&bare).map_err(|e| e.to_string())?;
                // (a file that moved to another part: the newest one counts)
                self.db
                    .execute(
                        "DELETE FROM texts WHERE file IN (SELECT id FROM files WHERE device = ? AND ref = ?)",
                        [device, &f.id],
                    )
                    .map_err(sql)?;
                self.db
                    .execute(
                        "INSERT OR REPLACE INTO files(device, part, ref, kind, title, dated, data) \
                         VALUES (?, ?, ?, ?, ?, ?, ?)",
                        params![device, p.key, f.id, f.kind, f.title, f.dated, data],
                    )
                    .map_err(sql)?;
                let id = self.db.last_insert_rowid();
                let mut put = self
                    .db
                    .prepare("INSERT INTO texts(file, t0, page, who, text) VALUES (?, ?, ?, ?, ?)")
                    .map_err(sql)?;
                // its title, name and people are found too
                let head = [f.title.as_str(), f.name.as_str(), &f.people.join(", ")].join("\n");
                put.execute(params![id, None::<f64>, None::<i64>, "\u{1}", head])
                    .map_err(sql)?;
                for t in &f.text {
                    put.execute(params![id, t.t0, t.page, t.who, t.text])
                        .map_err(sql)?;
                }
            }
            self.took(device, p)
        })
    }

    pub fn take_meaning(&self, device: &str, p: &Part, m: &Meaning) -> Result<()> {
        let rows = serde_json::to_string(&m.rows).map_err(|e| e.to_string())?;
        let v: Vec<u8> = m.vectors.iter().map(|x| x.cast_unsigned()).collect();
        self.whole(|| {
            self.drop_part(device, &p.kind, &p.key)?;
            self.db
                .execute(
                    "INSERT INTO meaning(device, part, model, dims, rows, vectors) VALUES (?, ?, ?, ?, ?, ?)",
                    params![device, p.key, m.model, m.dims as i64, rows, v],
                )
                .map_err(sql)?;
            self.took(device, p)
        })
    }

    fn hit(&self, id: i64, meaning: bool) -> Result<Option<Hit>> {
        self.db
            .query_row(
                "SELECT f.device, COALESCE(d.name, ''), f.data FROM files f LEFT JOIN devices d ON d.id = f.device \
                 WHERE f.id = ?",
                [id],
                |r| Ok((r.get::<_, String>(0)?, r.get(1)?, r.get::<_, String>(2)?)),
            )
            .optional()
            .map_err(sql)?
            .map(|(device, on, data)| {
                Ok(Hit {
                    id,
                    device,
                    on,
                    file: serde_json::from_str(&data).map_err(|e| e.to_string())?,
                    passages: Vec::new(),
                    meaning,
                })
            })
            .transpose()
    }

    /// The files with the words, the best first: every word in one passage, else any of them.
    pub fn search(&self, q: &str, limit: usize) -> Result<Vec<Hit>> {
        for joint in [" ", " OR "] {
            let Some(m) = matching(q, joint) else {
                return Ok(Vec::new());
            };
            let got = self.found(&m, limit)?;
            if !got.is_empty() {
                return Ok(got);
            }
        }
        Ok(Vec::new())
    }

    fn found(&self, m: &str, limit: usize) -> Result<Vec<Hit>> {
        let rows: Vec<(i64, Found)> = self
            .db
            .prepare(
                "SELECT t.file, t.t0, t.page, t.who, t.text FROM texts_fts JOIN texts t ON t.id = texts_fts.rowid \
                 WHERE texts_fts MATCH ? ORDER BY texts_fts.rank LIMIT 600",
            )
            .and_then(|mut s| {
                s.query_map([m], |r| {
                    Ok((
                        r.get(0)?,
                        Found {
                            t0: r.get(1)?,
                            page: r.get(2)?,
                            who: r.get(3)?,
                            text: r.get(4)?,
                        },
                    ))
                })?
                .collect()
            })
            .map_err(sql)?;
        let mut out: Vec<Hit> = Vec::new();
        for (file, f) in rows {
            let at = match out.iter().position(|h| h.id == file) {
                Some(at) => at,
                None if out.len() < limit => match self.hit(file, false)? {
                    Some(h) => {
                        out.push(h);
                        out.len() - 1
                    }
                    None => continue,
                },
                None => continue,
            };
            if f.who != "\u{1}" && out[at].passages.len() < 3 {
                out[at].passages.push(f);
            }
        }
        Ok(out)
    }

    /// The embedding models the others' vectors are of.
    pub fn models(&self) -> Result<Vec<String>> {
        self.db
            .prepare("SELECT DISTINCT model FROM meaning ORDER BY model")
            .and_then(|mut s| s.query_map([], |r| r.get(0))?.collect())
            .map_err(sql)
    }

    /// The files closest to `v` (a vector `model` made): at least `least` close, and `best_of` times as close as the closest.
    pub fn near(
        &self,
        model: &str,
        v: &[f32],
        least: f32,
        best_of: f32,
        limit: usize,
    ) -> Result<Vec<Hit>> {
        let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
        if v.is_empty() || !(norm.is_finite() && norm > 0.0) {
            return Ok(Vec::new());
        }
        let mut best: std::collections::HashMap<(String, String), (f32, crate::wire::Place)> =
            std::collections::HashMap::new();
        let mut st = self
            .db
            .prepare("SELECT device, rows, vectors FROM meaning WHERE model = ? AND dims = ?")
            .map_err(sql)?;
        let mut rows = st.query(params![model, v.len() as i64]).map_err(sql)?;
        while let Some(r) = rows.next().map_err(sql)? {
            let device: String = r.get(0).map_err(sql)?;
            let places: Vec<crate::wire::Place> =
                serde_json::from_str(&r.get::<_, String>(1).map_err(sql)?)
                    .map_err(|e| e.to_string())?;
            let blob = r.get_ref(2).map_err(sql)?;
            let bytes = blob.as_blob().map_err(|e| e.to_string())?;
            for (p, x) in places.into_iter().zip(bytes.chunks_exact(v.len())) {
                let (mut dot, mut len) = (0f32, 0f32);
                for (a, b) in x.iter().zip(v) {
                    let a = f32::from(a.cast_signed());
                    dot += a * b;
                    len += a * a;
                }
                let score = dot / (len.sqrt() * norm).max(1e-9);
                if score < least {
                    continue;
                }
                let e = best
                    .entry((device.clone(), p.id.clone()))
                    .or_insert_with(|| (score, p.clone()));
                if score > e.0 {
                    *e = (score, p);
                }
            }
        }
        let mut order: Vec<_> = best.into_iter().collect();
        order.sort_by(|a, b| b.1.0.total_cmp(&a.1.0).then_with(|| a.0.cmp(&b.0)));
        let cut = order.first().map_or(0.0, |x| x.1.0 * best_of);
        let mut out = Vec::new();
        for ((device, id), (_, p)) in order.into_iter().take_while(|x| x.1.0 >= cut).take(limit) {
            let file: Option<i64> = self
                .db
                .query_row(
                    "SELECT id FROM files WHERE device = ? AND ref = ?",
                    [&device, &id],
                    |r| r.get(0),
                )
                .optional()
                .map_err(sql)?;
            let Some(mut h) = file.map(|f| self.hit(f, true)).transpose()?.flatten() else {
                continue;
            };
            // the passage the vector was of: the last to start by then
            let text = self
                .db
                .query_row(
                    "SELECT t0, page, who, text FROM texts WHERE file = ?1 AND who <> char(1) \
                     AND (?2 IS NULL OR t0 <= ?2 + 0.01) AND (?3 IS NULL OR page = ?3) \
                     ORDER BY CASE WHEN ?2 IS NULL THEN id ELSE -id END LIMIT 1",
                    params![h.id, p.t0, p.page],
                    |r| {
                        Ok(Found {
                            t0: r.get(0)?,
                            page: r.get(1)?,
                            who: r.get(2)?,
                            text: r.get(3)?,
                        })
                    },
                )
                .optional()
                .map_err(sql)?;
            h.passages.extend(text);
            out.push(h);
        }
        Ok(out)
    }

    /// A file and all its words.
    pub fn file(&self, id: i64) -> Result<Option<Hit>> {
        let Some(mut h) = self.hit(id, false)? else {
            return Ok(None);
        };
        h.passages = self
            .db
            .prepare("SELECT t0, page, who, text FROM texts WHERE file = ? AND who <> char(1) ORDER BY id")
            .and_then(|mut s| {
                s.query_map([id], |r| {
                    Ok(Found {
                        t0: r.get(0)?,
                        page: r.get(1)?,
                        who: r.get(2)?,
                        text: r.get(3)?,
                    })
                })?
                .collect()
            })
            .map_err(sql)?;
        Ok(Some(h))
    }

    pub fn counts(&self, device: &str) -> Result<Counts> {
        self.db
            .query_row(
                "SELECT (SELECT count(*) FROM files WHERE device = ?1), \
                 (SELECT COALESCE(sum(bytes), 0) FROM parts WHERE device = ?1)",
                [device],
                |r| {
                    Ok(Counts {
                        files: r.get::<_, i64>(0)?.max(0) as u64,
                        bytes: r.get::<_, i64>(1)?.max(0) as u64,
                    })
                },
            )
            .map_err(sql)
    }

    // ------------------------------------------------------------------ clips

    /// A clip came from another device, last copied then: it isn't sent on, and isn't taken in twice.
    pub fn theirs(&self, id: &str, last: i64) -> Result<()> {
        self.db
            .execute(
                "INSERT INTO clips(id, last) VALUES (?1, ?2) ON CONFLICT(id) DO UPDATE SET last = max(last, ?2)",
                params![id, last],
            )
            .map(|_| ())
            .map_err(sql)
    }

    /// When another device last copied it, of the times seen here.
    pub fn theirs_last(&self, id: &str) -> Result<Option<i64>> {
        self.db
            .query_row("SELECT last FROM clips WHERE id = ?", [id], |r| r.get(0))
            .optional()
            .map_err(sql)
    }

    /// A clip was deleted by hand, here (`mine`) or on another device.
    pub fn deleted(&self, id: &str, at: i64, mine: bool) -> Result<()> {
        self.db
            .execute(
                "INSERT INTO gone(id, at, mine) VALUES (?1, ?2, ?3) ON CONFLICT(id) DO UPDATE SET \
                 at = max(at, ?2), mine = max(mine, ?3)",
                params![id, at, mine],
            )
            .map(|_| ())
            .map_err(sql)
    }

    pub fn deleted_at(&self, id: &str) -> Result<Option<i64>> {
        self.db
            .query_row("SELECT at FROM gone WHERE id = ?", [id], |r| r.get(0))
            .optional()
            .map_err(sql)
    }

    /// What was deleted on this device since then, to tell the others.
    pub fn deleted_here(&self, since: i64) -> Result<Vec<Gone>> {
        self.db
            .prepare("SELECT id, at FROM gone WHERE mine = 1 AND at >= ? ORDER BY at, id")
            .and_then(|mut s| {
                s.query_map([since], |r| {
                    Ok(Gone {
                        id: r.get(0)?,
                        at: r.get(1)?,
                    })
                })?
                .collect()
            })
            .map_err(sql)
    }
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "tests")]
mod tests {
    use super::*;
    use crate::wire::{FILES, MEANING, Passage, Place};
    use std::path::PathBuf;

    struct Home(PathBuf);
    impl Home {
        fn new() -> Home {
            Home(
                Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("target/test-homes")
                    .join(crate::fresh_id().unwrap()),
            )
        }
    }
    impl Drop for Home {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn part(kind: &str, key: &str, name: &str) -> Part {
        Part {
            kind: kind.into(),
            key: key.into(),
            name: name.into(),
            bytes: 10,
        }
    }

    fn file(id: &str, title: &str, texts: &[&str]) -> File {
        File {
            id: id.into(),
            kind: "recording".into(),
            title: title.into(),
            people: vec!["Sara".into()],
            text: texts
                .iter()
                .enumerate()
                .map(|(i, t)| Passage {
                    t0: Some(i as f64 * 30.0),
                    text: (*t).into(),
                    ..Passage::default()
                })
                .collect(),
            ..File::default()
        }
    }

    #[test]
    fn files_are_found_by_words_and_meaning_and_go_with_their_part() {
        let h = Home::new();
        let k = Kept::open(&h.0).unwrap();
        let d = Device {
            id: "d".into(),
            name: "Study Mac".into(),
            space: "default".into(),
        };
        k.saw(&d, 1, 5).unwrap();
        let p = part(FILES, "m0", "one");
        k.take_files(
            "d",
            &p,
            &[
                file(
                    "m1",
                    "Garden plans",
                    &["Plant the café roses", "Water them in May"],
                ),
                file("m2", "Choir", &["Sing twice"]),
            ],
        )
        .unwrap();
        assert!(k.has("d", &p).unwrap());
        assert!(!k.has("d", &part(FILES, "m0", "two")).unwrap());
        let got = k.search("cafe roses", 10).unwrap();
        assert_eq!(
            (got.len(), got[0].on.as_str(), got[0].file.id.as_str()),
            (1, "Study Mac", "m1")
        );
        assert_eq!(got[0].passages[0].text, "Plant the café roses");
        assert_eq!(k.search("sara", 10).unwrap().len(), 2);
        assert!(k.search("garden", 10).unwrap()[0].passages.is_empty());
        assert_eq!(k.search("roses unicorn", 10).unwrap().len(), 1); // some of the words
        assert!(k.search("\" ) (", 10).unwrap().is_empty());
        let mut m = Meaning {
            model: "x".into(),
            ..Meaning::default()
        };
        let place = |t0| Place {
            id: "m1".into(),
            t0: Some(t0),
            page: None,
        };
        m.push(place(0.0), &[1.0, 0.0]);
        m.push(place(30.0), &[0.0, 1.0]);
        k.take_meaning("d", &part(MEANING, "m0", "v"), &m).unwrap();
        let near = k.near("x", &[0.1, 0.9], 0.5, 0.8, 5).unwrap();
        assert_eq!(
            (
                near.len(),
                near[0].passages[0].text.as_str(),
                near[0].meaning
            ),
            (1, "Water them in May", true)
        );
        assert!(k.near("y", &[0.1, 0.9], 0.5, 0.8, 5).unwrap().is_empty());
        assert_eq!(k.file(near[0].id).unwrap().unwrap().passages.len(), 2);
        // the part again with one file fewer
        k.take_files(
            "d",
            &part(FILES, "m0", "two"),
            &[file("m2", "Choir", &["Sing thrice"])],
        )
        .unwrap();
        assert!(k.search("roses", 10).unwrap().is_empty());
        assert_eq!(k.counts("d").unwrap().files, 1);
        k.only_devices(&[]).unwrap();
        assert!(k.search("sing", 10).unwrap().is_empty() && k.models().unwrap().is_empty());
        assert_eq!(k.seen("d").unwrap(), 0);
    }

    #[test]
    fn deletes_are_told_and_clips_marked_once() {
        let h = Home::new();
        let k = Kept::open(&h.0).unwrap();
        k.deleted("a", 10, true).unwrap();
        k.deleted("b", 11, false).unwrap();
        k.deleted("a", 5, false).unwrap();
        assert_eq!(
            k.deleted_here(0).unwrap(),
            [Gone {
                id: "a".into(),
                at: 10
            }]
        );
        assert_eq!(k.deleted_at("b").unwrap(), Some(11));
        k.theirs("c", 7).unwrap();
        k.theirs("c", 3).unwrap();
        assert_eq!(k.theirs_last("c").unwrap(), Some(7));
    }
}
