//! Fusion's clipboard history (ADR-138), made to hold years of it: `<home>/clips/`.
//!
//! - `clips.db` holds the text, where each clip came from and the search index. Nothing big is in it.
//! - `<2 letters>/<hash>.<ext>` hold pictures, and texts too long for the database: ordinary files, each kept
//!   once however often it's copied (they're named by what's in them). Once the databases are locked, new ones are
//!   locked too (`fusion_crypt::door`, ADR-150).
//!
//! A clip's row number is its place in the history, so the newest clips and the newest matches are read off the end
//! of the table without sorting. Copying the same thing again moves it to the end. Its id is the start of its
//! content's SHA-256, which stays.
//!
//! Capture is the Mac app's (it alone sees the clipboard); what may be kept is decided here ([`Settings::refuses`]).

mod settings;
mod shared;

use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::Serialize;
use sha2::{Digest, Sha256};

pub use settings::{App, FOR_GOOD, FORBIDDEN, SETTINGS, Settings};
pub use shared::Shared;

/// The history's folder in Fusion's home.
pub const DIR: &str = "clips";
const DB: &str = "clips.db";
/// The most text (bytes) kept, and searched, in the database; a longer one is a file.
const INLINE: usize = 64 * 1024;
/// The most one clip holds.
pub const MAX_BYTES: usize = 64 * 1024 * 1024;
/// How much of a text a list carries.
pub const CUT: usize = 2_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Text,
    Link,
    Picture,
    /// Files copied in the Finder: their paths, one a line.
    Files,
}

impl Kind {
    fn code(self) -> i64 {
        self as i64
    }

    fn of(code: i64) -> Kind {
        match code {
            1 => Kind::Link,
            2 => Kind::Picture,
            3 => Kind::Files,
            _ => Kind::Text,
        }
    }

    pub fn named(name: &str) -> Option<Kind> {
        [Kind::Text, Kind::Link, Kind::Picture, Kind::Files]
            .into_iter()
            .find(|k| k.name() == name)
    }

    pub fn name(self) -> &'static str {
        match self {
            Kind::Text => "text",
            Kind::Link => "link",
            Kind::Picture => "picture",
            Kind::Files => "files",
        }
    }
}

/// Something copied, to keep.
pub struct New<'a> {
    pub kind: Kind,
    /// The text, or the picture's bytes.
    pub content: &'a [u8],
    /// A picture's type (`image/png`); text's is `text/plain`.
    pub mime: &'a str,
    pub app: App,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Clip {
    pub id: String,
    pub kind: Kind,
    /// A picture's: the words read in it, when they were.
    pub text: String,
    /// There's more of it: [`Clips::content`].
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub cut: bool,
    pub app: String,
    pub app_name: String,
    /// When it was first copied, and last (milliseconds since 1970).
    pub made: i64,
    pub last: i64,
    pub uses: u64,
    pub bytes: u64,
    pub mime: String,
    /// Its place: the list before it is asked for with this.
    #[serde(skip)]
    place: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Page {
    pub items: Vec<Clip>,
    /// Ask for the next page `before` this; none: that was all.
    pub next: Option<i64>,
}

/// What to list.
#[derive(Debug, Clone, Default)]
pub struct Ask<'a> {
    /// Words the clip has (the start of each will do); empty: every clip.
    pub q: &'a str,
    pub kind: Option<Kind>,
    /// Only clips copied from this app (its bundle id).
    pub app: &'a str,
    pub before: Option<i64>,
    pub limit: usize,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize)]
pub struct Size {
    pub clips: u64,
    pub bytes: u64,
}

pub type Result<T> = std::result::Result<T, String>;

fn sql(e: rusqlite::Error) -> String {
    format!("The clipboard history couldn't be read or written: {e}")
}

fn disk(e: std::io::Error) -> String {
    format!("The clipboard history couldn't be read or written: {e}")
}

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS apps (id INTEGER PRIMARY KEY, bundle TEXT NOT NULL UNIQUE, name TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS clips (
  place INTEGER PRIMARY KEY AUTOINCREMENT,
  hash BLOB NOT NULL UNIQUE,
  kind INTEGER NOT NULL,
  text TEXT NOT NULL,
  app INTEGER REFERENCES apps(id),
  made INTEGER NOT NULL,
  last INTEGER NOT NULL,
  uses INTEGER NOT NULL DEFAULT 0,
  bytes INTEGER NOT NULL,
  mime TEXT NOT NULL,
  file INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS clips_kind ON clips(kind, place) WHERE kind <> 0;
CREATE INDEX IF NOT EXISTS clips_app ON clips(app, place);
CREATE VIRTUAL TABLE IF NOT EXISTS clips_fts USING fts5(
  text, content='clips', content_rowid='place', prefix='2 3', tokenize='unicode61 remove_diacritics 2'
);
CREATE TABLE IF NOT EXISTS totals (one INTEGER PRIMARY KEY CHECK (one = 1), clips INTEGER NOT NULL, bytes INTEGER NOT NULL);
INSERT OR IGNORE INTO totals VALUES (1, 0, 0);
CREATE TRIGGER IF NOT EXISTS clips_in AFTER INSERT ON clips BEGIN
  INSERT INTO clips_fts(rowid, text) VALUES (new.place, new.text);
  UPDATE totals SET clips = clips + 1, bytes = bytes + new.bytes;
END;
CREATE TRIGGER IF NOT EXISTS clips_out AFTER DELETE ON clips BEGIN
  INSERT INTO clips_fts(clips_fts, rowid, text) VALUES ('delete', old.place, old.text);
  UPDATE totals SET clips = clips - 1, bytes = bytes - old.bytes;
END;
CREATE TRIGGER IF NOT EXISTS clips_words AFTER UPDATE OF text ON clips BEGIN
  INSERT INTO clips_fts(clips_fts, rowid, text) VALUES ('delete', old.place, old.text);
  INSERT INTO clips_fts(rowid, text) VALUES (new.place, new.text);
END;
INSERT INTO clips_fts(clips_fts, rank) VALUES ('secure-delete', 1);
PRAGMA user_version = 1;
";

/// The clipboard history.
pub struct Clips {
    dir: PathBuf,
    db: Connection,
}

const FIELDS: &str = "c.place, c.hash, c.kind, substr(c.text, 1, 2001), c.app, a.bundle, a.name, c.made, c.last, \
     c.uses, c.bytes, c.mime, c.file";

fn clip(r: &Row<'_>) -> rusqlite::Result<Clip> {
    let hash: Vec<u8> = r.get(1)?;
    let kind = Kind::of(r.get(2)?);
    let mut text: String = r.get(3)?;
    let in_file: bool = r.get(12)?;
    let long = text.char_indices().nth(CUT).map(|(i, _)| i);
    if let Some(i) = long {
        text.truncate(i);
    }
    Ok(Clip {
        id: hex(&hash),
        kind,
        text,
        cut: long.is_some() || (in_file && kind != Kind::Picture),
        app: r.get::<_, Option<String>>(5)?.unwrap_or_default(),
        app_name: r.get::<_, Option<String>>(6)?.unwrap_or_default(),
        made: r.get(7)?,
        last: r.get(8)?,
        uses: r.get::<_, i64>(9)?.max(0) as u64,
        bytes: r.get::<_, i64>(10)?.max(0) as u64,
        mime: r.get(11)?,
        place: r.get(0)?,
    })
}

fn digest(content: &[u8]) -> [u8; 32] {
    Sha256::digest(content).into()
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn unhex(id: &str) -> Option<Vec<u8>> {
    if id.len() != 32 || !id.is_ascii() {
        return None;
    }
    (0..16)
        .map(|i| u8::from_str_radix(&id[i * 2..i * 2 + 2], 16).ok())
        .collect()
}

fn extension(kind: Kind, mime: &str) -> &'static str {
    match (kind, mime) {
        (Kind::Picture, "image/jpeg") => "jpg",
        (Kind::Picture, "image/gif") => "gif",
        (Kind::Picture, "image/tiff") => "tiff",
        (Kind::Picture, _) => "png",
        _ => "txt",
    }
}

/// `words "in quotes"` as FTS5 takes them: every word, each its start.
fn matching(q: &str) -> Option<String> {
    let words: Vec<String> = q
        .split(|c: char| !(c.is_alphanumeric() || !c.is_ascii()))
        .filter(|w| !w.is_empty())
        .take(12)
        .map(|w| format!("\"{w}\"*"))
        .collect();
    (!words.is_empty()).then(|| words.join(" "))
}

impl Clips {
    /// The history of `home`, made (readable by you only) when missing.
    pub fn open(home: &Path) -> Result<Clips> {
        let dir = home.join(DIR);
        std::fs::create_dir_all(&dir).map_err(disk)?;
        private(&dir, 0o700)?;
        let path = dir.join(DB);
        let db = fusion_db::open(&path).map_err(sql)?;
        db.busy_timeout(std::time::Duration::from_secs(10))
            .map_err(sql)?;
        private(&path, 0o600)?;
        let version: i64 = db
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .map_err(sql)?;
        if version > 1 {
            return Err(
                "Your clipboard history was saved by a newer Fusion. Update this one to open it."
                    .into(),
            );
        }
        // what's deleted is overwritten, and the file shrinks a little at a time
        db.execute_batch(
            "PRAGMA auto_vacuum = INCREMENTAL; PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL; \
             PRAGMA secure_delete = ON; PRAGMA cache_size = -16000;",
        )
        .map_err(sql)?;
        if version == 0 {
            db.execute_batch(&format!("BEGIN IMMEDIATE; {SCHEMA} COMMIT;"))
                .map_err(sql)?;
        }
        Ok(Clips { dir, db })
    }

    fn file(&self, hash: &str, kind: Kind, mime: &str) -> PathBuf {
        self.dir
            .join(&hash[..2])
            .join(format!("{hash}.{}", extension(kind, mime)))
    }

    /// Keeps a clip. The same content again moves to the end of the history.
    pub fn add(&mut self, new: &New<'_>, now: i64) -> Result<Clip> {
        if new.content.is_empty() {
            return Err("There's nothing in that clip.".into());
        }
        if new.content.len() > MAX_BYTES {
            return Err("That clip is over 64 MB, so it isn't kept.".into());
        }
        let digest = Sha256::digest(new.content);
        let hash = &digest[..16];
        let id = hex(hash);
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(sql)?;
        let app = app_id(&tx, &new.app)?;
        let old: Option<(i64, i64, i64, String)> = tx
            .query_row(
                "SELECT place, made, uses, text FROM clips WHERE hash = ?",
                [hash],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()
            .map_err(sql)?;
        let (made, uses, text, in_file) = match &old {
            Some((place, made, uses, text)) => {
                let in_file: bool = tx
                    .query_row("SELECT file FROM clips WHERE place = ?", [place], |r| {
                        r.get(0)
                    })
                    .map_err(sql)?;
                tx.execute("DELETE FROM clips WHERE place = ?", [place])
                    .map_err(sql)?;
                (*made, *uses, text.clone(), in_file)
            }
            None => {
                let text = if new.kind == Kind::Picture {
                    String::new()
                } else {
                    head(new.content)?
                };
                (
                    now,
                    0,
                    text,
                    new.kind == Kind::Picture || new.content.len() > INLINE,
                )
            }
        };
        if in_file {
            let at = self
                .dir
                .join(&id[..2])
                .join(format!("{id}.{}", extension(new.kind, new.mime)));
            write_once(&at, new.content)?;
        }
        tx.execute(
            "INSERT INTO clips(hash, kind, text, app, made, last, uses, bytes, mime, file) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            params![
                hash,
                new.kind.code(),
                text,
                app,
                made,
                now,
                uses,
                new.content.len() as i64,
                new.mime,
                in_file
            ],
        )
        .map_err(sql)?;
        tx.commit().map_err(sql)?;
        self.get(&id)?.ok_or_else(|| "That clip is gone.".into())
    }

    pub fn get(&self, id: &str) -> Result<Option<Clip>> {
        let Some(hash) = unhex(id) else {
            return Ok(None);
        };
        self.db
            .prepare(&format!(
                "SELECT {FIELDS} FROM clips c LEFT JOIN apps a ON a.id = c.app WHERE c.hash = ?"
            ))
            .and_then(|mut s| s.query_row([hash], clip).optional())
            .map_err(sql)
    }

    /// A picture's file.
    pub fn picture(&self, id: &str) -> Result<Option<PathBuf>> {
        Ok(self
            .get(id)?
            .filter(|c| c.kind == Kind::Picture)
            .map(|c| self.file(&c.id, c.kind, &c.mime)))
    }

    /// All of a clip: its type and its bytes.
    pub fn content(&self, id: &str) -> Result<Option<(String, Vec<u8>)>> {
        let Some(c) = self.get(id)? else {
            return Ok(None);
        };
        let at = self.file(&c.id, c.kind, &c.mime);
        if c.kind == Kind::Picture || at.is_file() {
            return fusion_crypt::door::read(&at)
                .map(|b| Some((c.mime, b)))
                .map_err(disk);
        }
        let text: String = self
            .db
            .query_row("SELECT text FROM clips WHERE place = ?", [c.place], |r| {
                r.get(0)
            })
            .map_err(sql)?;
        Ok(Some((c.mime, text.into_bytes())))
    }

    /// The newest clips that match, a page at a time.
    pub fn list(&self, ask: &Ask<'_>) -> Result<Page> {
        let limit = ask.limit.clamp(1, 200);
        let before = ask.before.unwrap_or(i64::MAX);
        let words = matching(ask.q);
        if words.is_none() && !ask.q.trim().is_empty() {
            return Ok(Page::default()); // only signs: nothing to look for
        }
        let kind = ask.kind.map(Kind::code);
        let app: Option<i64> = if ask.app.is_empty() {
            None
        } else {
            match self
                .db
                .query_row("SELECT id FROM apps WHERE bundle = ?", [ask.app], |r| {
                    r.get(0)
                })
                .optional()
                .map_err(sql)?
            {
                Some(id) => Some(id),
                None => return Ok(Page::default()),
            }
        };
        // each clause only when asked for, so the table is read off its end (or off the kind's or app's index)
        let mut wheres = vec![];
        if words.is_some() {
            wheres.push("clips_fts MATCH ?1 AND f.rowid < ?2");
        } else {
            wheres.push("?1 IS NULL AND c.place < ?2");
        }
        if kind.is_some() {
            wheres.push("c.kind = ?4");
        }
        if app.is_some() {
            wheres.push("c.app = ?5");
        }
        let (from, order) = if words.is_some() {
            (
                "clips_fts f CROSS JOIN clips c ON c.place = f.rowid",
                "f.rowid",
            )
        } else {
            ("clips c", "c.place")
        };
        let mut st = self
            .db
            .prepare(&format!(
                "SELECT {FIELDS} FROM {from} LEFT JOIN apps a ON a.id = c.app WHERE {} \
                 AND (?4 IS NULL OR 1) AND (?5 IS NULL OR 1) ORDER BY {order} DESC LIMIT ?3",
                wheres.join(" AND ")
            ))
            .map_err(sql)?;
        let mut items = st
            .query_map(params![words, before, limit as i64 + 1, kind, app], clip)
            .and_then(Iterator::collect::<rusqlite::Result<Vec<_>>>)
            .map_err(sql)?;
        let more = items.len() > limit;
        items.truncate(limit);
        Ok(Page {
            next: if more {
                items.last().map(|c| c.place)
            } else {
                None
            },
            items,
        })
    }

    /// Counts a use.
    pub fn used(&self, id: &str) -> Result<bool> {
        let Some(hash) = unhex(id) else {
            return Ok(false);
        };
        self.db
            .execute("UPDATE clips SET uses = uses + 1 WHERE hash = ?", [hash])
            .map(|n| n > 0)
            .map_err(sql)
    }

    /// The words read in a picture, so it's found by them.
    pub fn set_words(&self, id: &str, words: &str) -> Result<bool> {
        let Some(hash) = unhex(id) else {
            return Ok(false);
        };
        self.db
            .execute(
                "UPDATE clips SET text = ? WHERE hash = ? AND kind = ?",
                params![head(words.as_bytes())?, hash, Kind::Picture.code()],
            )
            .map(|n| n > 0)
            .map_err(sql)
    }

    pub fn delete(&mut self, id: &str) -> Result<bool> {
        let Some(c) = self.get(id)? else {
            return Ok(false);
        };
        self.remove(&[c])?;
        self.tidy()?;
        Ok(true)
    }

    /// Everything goes, files too.
    pub fn clear(&mut self) -> Result<()> {
        self.db
            .execute_batch(
                "BEGIN IMMEDIATE; DROP TRIGGER clips_out; DELETE FROM clips; DELETE FROM apps; \
                 INSERT INTO clips_fts(clips_fts) VALUES ('rebuild'); UPDATE totals SET clips = 0, bytes = 0;",
            )
            .map_err(sql)?;
        self.db
            .execute_batch(&format!("{SCHEMA} COMMIT; VACUUM;"))
            .map_err(sql)?;
        for d in std::fs::read_dir(&self.dir).map_err(disk)?.flatten() {
            if is_shard(&d.file_name()) && d.file_type().is_ok_and(|t| t.is_dir()) {
                std::fs::remove_dir_all(d.path()).map_err(disk)?;
            }
        }
        self.checkpoint()
    }

    pub fn size(&self) -> Result<Size> {
        self.db
            .query_row("SELECT clips, bytes FROM totals", [], |r| {
                Ok(Size {
                    clips: r.get::<_, i64>(0)?.max(0) as u64,
                    bytes: r.get::<_, i64>(1)?.max(0) as u64,
                })
            })
            .map_err(sql)
    }

    /// The apps clips came from.
    pub fn apps(&self) -> Result<Vec<App>> {
        self.db
            .prepare("SELECT bundle, name FROM apps ORDER BY name COLLATE NOCASE")
            .and_then(|mut s| {
                s.query_map([], |r| {
                    Ok(App {
                        id: r.get(0)?,
                        name: r.get(1)?,
                    })
                })?
                .collect()
            })
            .map_err(sql)
    }

    /// Lets the oldest go, past the limits (none: nothing goes). At most `most` at once; true: there may be more.
    pub fn prune(&mut self, s: &Settings, now: i64, most: usize) -> Result<bool> {
        let cut = (s.days > 0).then(|| now - i64::from(s.days) * 86_400_000);
        let over = if s.gb > 0.0 {
            (self.size()?.bytes as i64 - (s.gb * 1e9) as i64).max(0)
        } else {
            0
        };
        if cut.is_none() && over == 0 {
            return Ok(false);
        }
        let oldest: Vec<Clip> = self
            .db
            .prepare(&format!(
                "SELECT {FIELDS} FROM clips c LEFT JOIN apps a ON a.id = c.app ORDER BY c.place LIMIT ?"
            ))
            .and_then(|mut st| st.query_map([most as i64], clip)?.collect())
            .map_err(sql)?;
        let mut freed = 0;
        let gone: Vec<Clip> = oldest
            .into_iter()
            .take_while(|c| {
                let go = cut.is_some_and(|t| c.last < t) || freed < over;
                freed += c.bytes as i64;
                go
            })
            .collect();
        self.remove(&gone)?;
        if !gone.is_empty() {
            self.tidy()?;
        }
        Ok(gone.len() == most)
    }

    fn remove(&mut self, clips: &[Clip]) -> Result<()> {
        let tx = self.db.transaction().map_err(sql)?;
        for c in clips {
            tx.execute("DELETE FROM clips WHERE place = ?", [c.place])
                .map_err(sql)?;
        }
        tx.commit().map_err(sql)?;
        for c in clips {
            match std::fs::remove_file(self.file(&c.id, c.kind, &c.mime)) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(disk(e)),
            }
        }
        Ok(())
    }

    /// Hands freed space back to the disk, and leaves nothing deleted behind in the journal.
    fn tidy(&self) -> Result<()> {
        self.db
            .prepare("PRAGMA incremental_vacuum(2000)")
            .and_then(|mut s| {
                let mut rows = s.query([])?;
                while rows.next()?.is_some() {}
                Ok(())
            })
            .map_err(sql)?;
        self.checkpoint()
    }

    fn checkpoint(&self) -> Result<()> {
        self.db
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
            .map_err(sql)
    }
}

fn app_id(db: &Connection, app: &App) -> Result<Option<i64>> {
    if app.id.is_empty() {
        return Ok(None);
    }
    db.prepare("SELECT id FROM apps WHERE bundle = ?")
        .and_then(|mut s| s.query_row([&app.id], |r| r.get(0)).optional())
        .and_then(|there| match there {
            Some(id) => Ok(Some(id)),
            None => {
                db.execute(
                    "INSERT INTO apps(bundle, name) VALUES (?, ?)",
                    [&app.id, &app.name],
                )?;
                Ok(Some(db.last_insert_rowid()))
            }
        })
        .map_err(sql)
}

/// The text's start, as much as the database keeps.
fn head(content: &[u8]) -> Result<String> {
    let text = std::str::from_utf8(content).map_err(|_| "That clip isn't text.".to_string())?;
    let mut end = text.len().min(INLINE);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    Ok(text[..end].to_string())
}

fn write_once(at: &Path, content: &[u8]) -> Result<()> {
    let there = fusion_crypt::door::open(at).and_then(|c| Ok((c.len()?, c.is_locked())));
    // (one from before the databases were locked is written again, locked)
    if there.is_ok_and(|(len, locked)| {
        len == content.len() as u64 && (locked || !fusion_crypt::door::locking())
    }) {
        return Ok(());
    }
    if let Some(d) = at.parent() {
        std::fs::create_dir_all(d).map_err(disk)?;
    }
    // (a name of its own: the program that keeps clips while Fusion is closed may write the same one)
    let part = at.with_extension(format!("{}.part", std::process::id()));
    let done = fusion_crypt::door::write(&part, content)
        .and_then(|_| private(&part, 0o600).map_err(std::io::Error::other))
        .and_then(|()| std::fs::rename(&part, at));
    if done.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    done.map_err(disk)
}

/// Every clip that's a file of its own, below Fusion's home (ADR-150 locks them with the files Fusion makes).
pub fn files(home: &Path) -> Vec<PathBuf> {
    let folders = std::fs::read_dir(home.join(DIR))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|d| is_shard(&d.file_name()) && d.file_type().is_ok_and(|t| t.is_dir()));
    folders
        .filter_map(|d| std::fs::read_dir(d.path()).ok())
        .flatten()
        .flatten()
        .map(|f| f.path())
        .filter(|p| {
            let name = p.file_name().unwrap_or_default().to_string_lossy();
            !name.starts_with('.') && !name.ends_with(".part")
        })
        .collect()
}

fn is_shard(name: &std::ffi::OsStr) -> bool {
    name.len() == 2
        && name
            .to_string_lossy()
            .chars()
            .all(|c| c.is_ascii_hexdigit())
}

fn private(path: &Path, mode: u32) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).map_err(disk)?;
    }
    #[cfg(not(unix))]
    let _ = (path, mode);
    Ok(())
}

#[cfg(test)]
mod tests;
