use std::collections::HashMap;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::entry::{Entry, Kind};
use crate::index::Index;

/// The dictionary's file in Fusion's home.
pub const FILE: &str = "dictionary.json";
const VERSION: u32 = 1;
/// An edit dated further ahead than this comes from a wrong clock, and would win over every later one.
const AHEAD: i64 = 24 * 3600 * 1000;

#[derive(Debug, Default, Serialize, Deserialize)]
struct Doc {
    version: u32,
    /// Which file this is: a copy taken from another one starts over.
    store: String,
    /// Counts every change.
    rev: u64,
    entries: Vec<Entry>,
    #[serde(flatten)]
    more: Map<String, Value>,
}

/// Why something wasn't done, in words for the person.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Problem {
    /// There's no such entry.
    Missing,
    /// What was asked can't be: the words say why.
    Bad(String),
    /// The file couldn't be read or written.
    File(String),
}

impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Problem::Missing => f.write_str("That entry isn't in your dictionary any more."),
            Problem::Bad(m) | Problem::File(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for Problem {}

/// What changed since a copy was taken.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Changes {
    /// New, edited and deleted entries (`deleted`).
    pub entries: Vec<Entry>,
    /// Send this next time.
    pub cursor: String,
    /// The copy is of another file (or an older backup of this one): `entries` is all there is, so start over.
    pub reset: bool,
}

/// What a push did.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Pushed {
    /// How many entries changed here.
    pub changed: usize,
    /// The entries not taken, by id, with why.
    pub refused: Vec<(String, String)>,
    pub cursor: String,
}

/// The dictionary, in its file.
#[derive(Debug)]
/// How the dictionary's file is read and written: a program that locks its files brings its own way.
#[derive(Clone, Copy)]
pub struct Disk {
    pub read: fn(&Path) -> std::io::Result<Vec<u8>>,
    pub write: fn(&Path, &[u8]) -> std::io::Result<()>,
}

impl Disk {
    const PLAIN: Disk = Disk {
        read: |p| std::fs::read(p),
        write: |p, b| std::fs::write(p, b),
    };
}

pub struct Store {
    path: PathBuf,
    disk: Disk,
    doc: Doc,
}

impl Store {
    /// The dictionary at `path`; an empty one when there's no file (made at the first change). A file that can't
    /// be read is an error and stays as it is.
    pub fn open(path: &Path) -> Result<Store, Problem> {
        Store::open_with(path, Disk::PLAIN)
    }

    /// [`Store::open`], reading and writing the file this way.
    pub fn open_with(path: &Path, disk: Disk) -> Result<Store, Problem> {
        let doc = match (disk.read)(path) {
            Ok(b) => {
                let d: Doc = serde_json::from_slice(&b).map_err(|e| {
                    Problem::File(format!(
                        "Fusion couldn't read your dictionary ({}): {e}. The file was left as it is.",
                        path.display()
                    ))
                })?;
                if d.version > VERSION {
                    return Err(Problem::File(
                        "Your dictionary was saved by a newer Fusion. Update this one to open it."
                            .into(),
                    ));
                }
                d
            }
            Err(e) if e.kind() == ErrorKind::NotFound => Doc {
                version: VERSION,
                store: fresh_id(),
                ..Doc::default()
            },
            Err(e) => {
                return Err(Problem::File(format!(
                    "Fusion couldn't read your dictionary ({}): {e}",
                    path.display()
                )));
            }
        };
        Ok(Store {
            path: path.into(),
            disk,
            doc,
        })
    }

    /// Every entry, the deleted ones too.
    pub fn all(&self) -> &[Entry] {
        &self.doc.entries
    }

    /// The entries you have.
    pub fn entries(&self) -> impl Iterator<Item = &Entry> {
        self.doc.entries.iter().filter(|e| !e.deleted)
    }

    pub fn get(&self, id: &str) -> Option<&Entry> {
        self.entries().find(|e| e.id == id)
    }

    pub fn index(&self) -> Index {
        Index::new(&self.doc.entries)
    }

    pub fn cursor(&self) -> String {
        format!("{}.{}", self.doc.store, self.doc.rev)
    }

    /// Adds an entry. The same word or snippet twice stays one: the one there comes back, with `false`.
    pub fn add(&mut self, entry: Entry) -> Result<(Entry, bool), Problem> {
        let e = entry.checked().map_err(Problem::Bad)?;
        if let Some(there) = self
            .entries()
            .find(|o| o.kind == e.kind && o.text == e.text && o.shortcut == e.shortcut)
        {
            return Ok((there.clone(), false));
        }
        if self.doc.entries.iter().any(|o| o.id == e.id) {
            return Err(Problem::Bad("That id is taken.".into()));
        }
        self.free(&e)?;
        let e = self.put(e);
        self.save()?;
        Ok((e, true))
    }

    /// Changes the fields `change` names (`text`, `kind`, `shortcut`, `note`, `lang`).
    pub fn edit(
        &mut self,
        id: &str,
        change: &Map<String, Value>,
        now: i64,
    ) -> Result<Entry, Problem> {
        let old = self.get(id).ok_or(Problem::Missing)?.clone();
        let mut e = old.clone();
        for (k, v) in change {
            let word = || {
                v.as_str()
                    .map(str::to_string)
                    .ok_or_else(|| Problem::Bad(format!("{k} is text.")))
            };
            match k.as_str() {
                "text" => e.text = word()?,
                "shortcut" => e.shortcut = word()?,
                "note" => e.note = word()?,
                "lang" => e.lang = word()?,
                "kind" => {
                    e.kind = serde_json::from_value::<Kind>(v.clone())
                        .map_err(|_| Problem::Bad("The kind is word or snippet.".into()))?;
                }
                _ => return Err(Problem::Bad(format!("{k} can't be changed."))),
            }
        }
        let mut e = e.checked().map_err(Problem::Bad)?;
        if e.same(&old) {
            return Ok(old);
        }
        self.free(&e)?;
        // later than the edit before it, whatever this machine's clock says
        e.updated = now.max(old.updated + 1);
        let e = self.put(e);
        self.save()?;
        Ok(e)
    }

    pub fn delete(&mut self, id: &str, now: i64) -> Result<(), Problem> {
        let mut e = self.get(id).ok_or(Problem::Missing)?.clone();
        e.deleted = true;
        e.updated = now.max(e.updated + 1);
        let e = e.checked().map_err(Problem::Bad)?;
        self.put(e);
        self.save()
    }

    /// Counts a use of the entry.
    pub fn used(&mut self, id: &str) -> Result<u64, Problem> {
        let mut e = self.get(id).ok_or(Problem::Missing)?.clone();
        e.uses += 1;
        let n = self.put(e).uses;
        self.save()?;
        Ok(n)
    }

    /// What changed since `cursor` (empty: everything).
    pub fn changes(&self, cursor: &str) -> Changes {
        let since = cursor
            .rsplit_once('.')
            .filter(|(store, _)| *store == self.doc.store)
            .and_then(|(_, rev)| rev.parse::<u64>().ok())
            .filter(|rev| *rev <= self.doc.rev);
        Changes {
            entries: match since {
                Some(rev) => self
                    .doc
                    .entries
                    .iter()
                    .filter(|e| e.rev > rev)
                    .cloned()
                    .collect(),
                // a new copy needs no word of what's gone
                None => self.entries().cloned().collect(),
            },
            cursor: self.cursor(),
            reset: since.is_none(),
        }
    }

    /// Takes edits made in a copy. For each entry the newest edit wins (two at the same moment: a delete, then the
    /// greater text, so every copy picks the same), and the larger count of uses. The same push again does nothing.
    pub fn push(&mut self, entries: Vec<Entry>, now: i64) -> Result<Pushed, Problem> {
        let mut out = Pushed::default();
        let at: HashMap<String, usize> = self
            .doc
            .entries
            .iter()
            .enumerate()
            .map(|(i, e)| (e.id.clone(), i))
            .collect();
        for e in entries {
            let id = e.id.clone();
            let e = match e.checked() {
                Ok(e) if e.updated > now.saturating_add(AHEAD) => {
                    out.refused.push((
                        e.id,
                        "it's dated in the future: check that device's clock".into(),
                    ));
                    continue;
                }
                Ok(e) => e,
                Err(why) => {
                    out.refused.push((id, why));
                    continue;
                }
            };
            let old = at.get(&e.id).map(|i| self.doc.entries[*i].clone());
            let Some(old) = old else {
                self.put(e);
                out.changed += 1;
                continue;
            };
            let key = |x: &Entry| (x.updated, x.deleted, x.text.clone(), x.shortcut.clone());
            let uses = if old.deleted && e.updated <= old.updated {
                old.uses
            } else {
                old.uses.max(e.uses)
            };
            let mut won = if key(&e) > key(&old) { e } else { old.clone() };
            won.uses = if won.deleted { 0 } else { uses };
            if !won.same(&old) || won.uses != old.uses {
                self.put(won);
                out.changed += 1;
            }
        }
        if out.changed > 0 {
            self.save()?;
        }
        out.cursor = self.cursor();
        Ok(out)
    }

    /// Refuses a shortcut another entry has.
    fn free(&self, e: &Entry) -> Result<(), Problem> {
        if e.shortcut.is_empty() {
            return Ok(());
        }
        let key = e.shortcut.to_lowercase();
        match self
            .entries()
            .find(|o| o.id != e.id && o.shortcut.to_lowercase() == key)
        {
            Some(o) => {
                let text: String = o.text.chars().take(40).collect();
                Err(Problem::Bad(format!(
                    "{} already types “{text}”. Pick another shortcut.",
                    o.shortcut
                )))
            }
            None => Ok(()),
        }
    }

    fn put(&mut self, mut e: Entry) -> Entry {
        self.doc.rev += 1;
        e.rev = self.doc.rev;
        match self.doc.entries.iter_mut().find(|o| o.id == e.id) {
            Some(o) => *o = e.clone(),
            None => self.doc.entries.push(e.clone()),
        }
        e
    }

    fn save(&self) -> Result<(), Problem> {
        let fail =
            |e: &dyn std::fmt::Display| Problem::File(format!("Your dictionary wasn't saved: {e}"));
        let text = serde_json::to_vec_pretty(&self.doc).map_err(|e| fail(&e))?;
        let tmp = self.path.with_extension("json.part");
        (self.disk.write)(&tmp, &text).map_err(|e| fail(&e))?;
        std::fs::rename(&tmp, &self.path).map_err(|e| fail(&e))
    }
}

/// A new file's id: the moment and the process, enough to tell two files apart.
fn fresh_id() -> String {
    let n = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as u64);
    format!("{n:x}{:x}", std::process::id())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    struct Dir(PathBuf);
    impl Dir {
        fn new(name: &str) -> Dir {
            let d = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("target/test-homes")
                .join(format!("{name}-{}", fresh_id()));
            std::fs::create_dir_all(&d).unwrap();
            Dir(d)
        }
        fn open(&self) -> Store {
            Store::open(&self.0.join(FILE)).unwrap()
        }
    }
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn obj(v: Value) -> Map<String, Value> {
        v.as_object().cloned().unwrap_or_default()
    }

    #[test]
    fn added_edited_deleted_and_read_back() {
        let d = Dir::new("crud");
        let mut s = d.open();
        let mut e = Entry::new("a", Kind::Snippet, "12 Example Street", 10);
        e.shortcut = " ;addr ".into();
        assert!(s.add(e.clone()).unwrap().1);
        e.id = "b".into();
        assert_eq!(s.add(e.clone()).unwrap().0.id, "a"); // the same one: not twice
        e.text = "another".into();
        assert!(matches!(s.add(e), Err(Problem::Bad(m)) if m.contains("already types")));
        let changed = s
            .edit("a", &obj(json!({"text": "14 Example Street"})), 5)
            .unwrap();
        assert_eq!(changed.updated, 11); // the clock went back: still later than the edit before
        assert_eq!(s.used("a").unwrap(), 1);
        let s = d.open();
        assert_eq!(s.get("a").unwrap().shortcut, ";addr");
        assert_eq!(s.get("a").unwrap().uses, 1);
        let mut s = d.open();
        s.delete("a", 20).unwrap();
        assert_eq!(s.delete("a", 21), Err(Problem::Missing));
        let raw = std::fs::read_to_string(d.0.join(FILE)).unwrap();
        assert!(!raw.contains("Example Street"));
        assert!(raw.contains("\"deleted\": true"));
    }

    #[test]
    fn what_cant_be_kept_says_why() {
        let d = Dir::new("bad");
        let mut s = d.open();
        for (id, text, shortcut) in [
            ("a b", "x", ""),
            ("a", "  ", ""),
            ("a", "x", "a b"),
            ("a", "x", ";;x"),
        ] {
            let mut e = Entry::new(id, Kind::Snippet, text, 1);
            e.shortcut = shortcut.into();
            assert!(
                matches!(s.add(e), Err(Problem::Bad(_))),
                "{id} {text} {shortcut}"
            );
        }
        assert!(!d.0.join(FILE).exists());
    }

    #[test]
    fn a_broken_or_newer_file_is_left_alone() {
        let d = Dir::new("broken");
        let p = d.0.join(FILE);
        for text in [
            "{not json",
            r#"{"version": 9, "store": "x", "rev": 1, "entries": []}"#,
        ] {
            std::fs::write(&p, text).unwrap();
            assert!(matches!(Store::open(&p), Err(Problem::File(_))));
            assert_eq!(std::fs::read_to_string(&p).unwrap(), text);
        }
    }

    #[test]
    fn a_field_from_a_newer_version_is_kept() {
        let d = Dir::new("more");
        std::fs::write(
            d.0.join(FILE),
            r#"{"version":1,"store":"x","rev":1,"theme":"blue","entries":[{"id":"a","text":"T","rev":1,"color":"red"}]}"#,
        )
        .unwrap();
        d.open().used("a").unwrap();
        let raw = std::fs::read_to_string(d.0.join(FILE)).unwrap();
        assert!(raw.contains("\"color\": \"red\"") && raw.contains("\"theme\": \"blue\""));
    }

    #[test]
    fn a_copy_hears_what_changed_and_starts_over_from_another_file() {
        let d = Dir::new("changes");
        let mut s = d.open();
        s.add(Entry::new("a", Kind::Word, "Alpha", 1)).unwrap();
        s.add(Entry::new("b", Kind::Word, "Beta", 1)).unwrap();
        let all = s.changes("");
        assert!(all.reset && all.entries.len() == 2);
        assert_eq!(s.changes(&all.cursor).entries, []);
        s.delete("a", 5).unwrap();
        let c = s.changes(&all.cursor);
        assert!(!c.reset && c.entries.len() == 1 && c.entries[0].deleted);
        assert_eq!(s.changes("other.1").entries.len(), 1);
        for odd in ["other.1", "nonsense", &format!("{}9", s.cursor())] {
            assert!(s.changes(odd).reset, "{odd}");
        }
    }

    #[test]
    fn the_newest_edit_wins_and_a_repeat_changes_nothing() {
        let d = Dir::new("push");
        let mut s = d.open();
        s.add(Entry::new("a", Kind::Word, "Alpha", 100)).unwrap();
        s.used("a").unwrap();
        let mut older = Entry::new("a", Kind::Word, "Older", 50);
        older.uses = 4;
        let edits = vec![
            older,
            Entry::new("n", Kind::Word, "New", 60),
            Entry::new("f", Kind::Word, "Future", AHEAD + 1000),
            Entry::new("bad id", Kind::Word, "x", 1),
        ];
        let p = s.push(edits.clone(), 200).unwrap();
        assert_eq!((p.changed, p.refused.len()), (2, 2));
        assert_eq!(
            s.get("a").map(|e| (e.text.as_str(), e.uses)),
            Some(("Alpha", 4))
        );
        let again = s.push(edits, 200).unwrap();
        assert_eq!((again.changed, &again.cursor), (0, &p.cursor));
        // a delete on the phone, then an older edit from elsewhere: it stays deleted
        let mut gone = Entry::new("a", Kind::Word, "", 150);
        gone.deleted = true;
        assert_eq!(s.push(vec![gone.clone()], 200).unwrap().changed, 1);
        assert_eq!(
            s.push(vec![gone, Entry::new("a", Kind::Word, "Back", 120)], 200)
                .unwrap()
                .changed,
            0
        );
        assert!(s.get("a").is_none());
    }

    #[test]
    fn two_copies_that_edit_at_once_end_the_same() {
        let (x, y) = (
            Entry::new("a", Kind::Word, "X", 9),
            Entry::new("a", Kind::Word, "Y", 9),
        );
        let end = |edits: Vec<Entry>, name: &str| {
            let d = Dir::new(name);
            let mut s = d.open();
            for e in edits {
                s.push(vec![e], 10).unwrap();
            }
            s.get("a").unwrap().text.clone()
        };
        assert_eq!(end(vec![x.clone(), y.clone()], "xy"), end(vec![y, x], "yx"));
    }
}
