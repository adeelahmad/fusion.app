//! The folder: this device's part of it, written, and the others', read.

use std::collections::{HashMap, HashSet};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use crate::seal::{Header, Key};
use crate::wire::{Device, Index, Part};
use crate::{Result, VERSION, unhex};

const KEY: &str = "key.json";
const INDEX: &str = "index";
const PARTS: &str = "parts";
const EXT: &str = "fsy";

fn disk(what: &str, at: &Path, e: &std::io::Error) -> String {
    if e.kind() == ErrorKind::PermissionDenied {
        return format!(
            "Fusion isn't allowed to use {}. On a Mac, open System Settings › Privacy & Security › Files and Folders \
             and let Fusion use iCloud Drive.",
            at.display()
        );
    }
    format!("{what} ({}): {e}", at.display())
}

fn clean(id: &str) -> bool {
    id.len() == 32 && unhex(id).is_some()
}

/// The keys of one passphrase, each made once (making one is slow on purpose).
pub struct Keys {
    passphrase: String,
    made: HashMap<String, Key>,
}

impl Keys {
    pub fn new(passphrase: &str) -> Keys {
        Keys {
            passphrase: passphrase.to_string(),
            made: HashMap::new(),
        }
    }

    pub fn passphrase(&self) -> &str {
        &self.passphrase
    }

    fn of(&mut self, h: &Header) -> Result<Key> {
        let at = format!("{}/{}/{}/{}", h.salt, h.m, h.t, h.p);
        if let Some(k) = self.made.get(&at) {
            return Ok(k.clone());
        }
        let k = Key::new(&self.passphrase, h)?;
        self.made.insert(at, k.clone());
        Ok(k)
    }
}

/// The names in a folder; one that was sent to the cloud and is only a stand-in here (`.x.icloud`, before macOS 14)
/// counts as there.
fn names(dir: &Path) -> Result<HashSet<String>> {
    let read = match std::fs::read_dir(dir) {
        Ok(r) => r,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(HashSet::new()),
        Err(e) => return Err(disk("The sync folder couldn't be read", dir, &e)),
    };
    Ok(read
        .flatten()
        .filter_map(|f| f.file_name().into_string().ok())
        .map(|n| {
            n.strip_prefix('.')
                .and_then(|x| x.strip_suffix(".icloud"))
                .map_or(n.clone(), str::to_string)
        })
        .collect())
}

/// A file's bytes. None: it isn't here (yet).
fn read(at: &Path) -> Result<Option<Vec<u8>>> {
    match std::fs::read(at) {
        Ok(b) => Ok(Some(b)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(disk("A synced file couldn't be read", at, &e)),
    }
}

fn write(at: &Path, bytes: &[u8]) -> Result<()> {
    let fail = |e: std::io::Error| disk("A file couldn't be written to the sync folder", at, &e);
    if let Some(d) = at.parent() {
        std::fs::create_dir_all(d).map_err(fail)?;
    }
    let name = at.file_name().unwrap_or_default().to_string_lossy();
    // (iCloud leaves names that end in .tmp where they are)
    let part = at.with_file_name(format!(".{name}.tmp"));
    std::fs::write(&part, bytes).map_err(fail)?;
    std::fs::rename(&part, at).map_err(fail)
}

fn remove(at: &Path) -> Result<()> {
    match std::fs::remove_file(at) {
        Err(e) if e.kind() != ErrorKind::NotFound => {
            Err(disk("A synced file couldn't be deleted", at, &e))
        }
        _ => Ok(()),
    }
}

/// This device's folder.
pub struct Mine {
    dir: PathBuf,
    key: Key,
    index: Index,
    /// Its name or space is another one since: the list is written again though no part changed.
    renamed: bool,
}

impl Mine {
    /// Opens this device's folder in `root`, made when it isn't there. With another passphrase than it was sealed with,
    /// it starts over: all of it is made again from what's on this device.
    pub fn open(root: &Path, device: Device, keys: &mut Keys) -> Result<Mine> {
        if !clean(&device.id) {
            return Err("This device's id in the sync settings isn't one Fusion made.".into());
        }
        let dir = root.join(&device.id);
        if let Some(b) = read(&dir.join(KEY))? {
            let header = Header::read(&b)?;
            let key = keys.of(&header)?;
            let Some(sealed) = read(&dir.join(format!("{INDEX}.{EXT}")))? else {
                return Ok(Mine {
                    index: Index {
                        device,
                        ..Index::default()
                    },
                    dir,
                    key,
                    renamed: false,
                });
            };
            if let Some(open) = key.open(&device.id, INDEX, &sealed) {
                let mut index: Index = serde_json::from_slice(&open)
                    .map_err(|e| format!("This device's sync list can't be read: {e}"))?;
                let renamed = index.device != device;
                index.device = device;
                return Ok(Mine {
                    dir,
                    key,
                    index,
                    renamed,
                });
            }
            Mine::erase(root, &device.id)?;
        }
        let header = Header::fresh()?;
        let key = keys.of(&header)?;
        let text = serde_json::to_vec(&header).map_err(|e| e.to_string())?;
        write(&dir.join(KEY), &text)?;
        Ok(Mine {
            index: Index {
                device,
                ..Index::default()
            },
            dir,
            key,
            renamed: false,
        })
    }

    /// Takes this device's files out of the folder.
    pub fn erase(root: &Path, id: &str) -> Result<()> {
        remove_device(root, id)
    }

    pub fn index(&self) -> &Index {
        &self.index
    }

    /// Starts a new list of parts.
    pub fn begin(self) -> Result<Outgoing> {
        let there = names(&self.dir.join(PARTS))?;
        let old = self
            .index
            .parts
            .iter()
            .filter(|p| there.contains(&format!("{}.{EXT}", p.name)))
            .map(|p| ((p.kind.clone(), p.key.clone()), p.clone()))
            .collect();
        Ok(Outgoing {
            mine: self,
            there,
            old,
            next: Vec::new(),
            wrote: 0,
        })
    }
}

/// A device's folder, on its way to say something new.
pub struct Outgoing {
    mine: Mine,
    there: HashSet<String>,
    old: HashMap<(String, String), Part>,
    next: Vec<Part>,
    wrote: u64,
}

impl Outgoing {
    /// A part with this content. Written only when it isn't there as it is.
    pub fn put(&mut self, kind: &str, key: &str, content: &[u8]) -> Result<()> {
        let name = self.mine.key.name(kind, key, content);
        if self
            .old
            .get(&(kind.to_string(), key.to_string()))
            .is_some_and(|p| p.name == name)
        {
            self.keep(kind, key);
            return Ok(());
        }
        let sealed = self
            .mine
            .key
            .seal(&self.mine.index.device.id, &name, content)?;
        write(
            &self.mine.dir.join(PARTS).join(format!("{name}.{EXT}")),
            &sealed,
        )?;
        self.there.insert(format!("{name}.{EXT}"));
        self.wrote += sealed.len() as u64;
        self.next.push(Part {
            kind: kind.into(),
            key: key.into(),
            name,
            bytes: sealed.len() as u64,
        });
        Ok(())
    }

    /// The part as it was last time. False: there's none, so [`Outgoing::put`] it.
    pub fn keep(&mut self, kind: &str, key: &str) -> bool {
        match self.old.get(&(kind.to_string(), key.to_string())) {
            Some(p) => {
                self.next.push(p.clone());
                true
            }
            None => false,
        }
    }

    /// Every part of a kind as it was last time.
    pub fn keep_all(&mut self, kind: &str) {
        let mut all: Vec<Part> = self
            .old
            .values()
            .filter(|p| p.kind == kind)
            .cloned()
            .collect();
        all.sort_by(|a, b| a.key.cmp(&b.key));
        self.next.extend(all);
    }

    /// Bytes written so far.
    pub fn wrote(&self) -> u64 {
        self.wrote
    }

    /// Whether the list will say something new.
    pub fn changed(&self) -> bool {
        self.mine.index.parts != self.next || self.mine.index.n == 0 || self.mine.renamed
    }

    /// Writes the list, when it says something new, then takes away what it no longer names.
    pub fn finish(self, now: i64) -> Result<Index> {
        let changed = self.changed();
        let Outgoing {
            mut mine,
            there,
            next,
            ..
        } = self;
        if changed {
            mine.index.parts = next;
            mine.index.n += 1;
            mine.index.at = now;
            let text = serde_json::to_vec(&mine.index).map_err(|e| e.to_string())?;
            let sealed = mine.key.seal(&mine.index.device.id, INDEX, &text)?;
            write(&mine.dir.join(format!("{INDEX}.{EXT}")), &sealed)?;
        }
        let named: HashSet<String> = mine
            .index
            .parts
            .iter()
            .map(|p| format!("{}.{EXT}", p.name))
            .collect();
        for n in there.difference(&named) {
            remove(&mine.dir.join(PARTS).join(n))?;
            remove(&mine.dir.join(PARTS).join(format!(".{n}.icloud")))?;
        }
        Ok(mine.index)
    }
}

/// How another device's folder is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    Ready,
    /// Its files are still on their way.
    Waiting,
    /// It was sealed with another passphrase.
    Locked,
    /// It can't be read, and why.
    Odd(String),
}

/// Another device's folder.
#[derive(Debug)]
pub struct Other {
    pub id: String,
    pub state: State,
    pub index: Index,
    dir: PathBuf,
    key: Option<Key>,
}

impl Other {
    fn read(root: &Path, id: &str, keys: &mut Keys) -> Result<Other> {
        let dir = root.join(id);
        let mut o = Other {
            id: id.to_string(),
            state: State::Waiting,
            index: Index::default(),
            dir,
            key: None,
        };
        let Some(b) = read(&o.dir.join(KEY))? else {
            return Ok(o);
        };
        let header = match Header::read(&b) {
            Ok(h) => h,
            Err(why) => {
                o.state = State::Odd(why);
                return Ok(o);
            }
        };
        let Some(sealed) = read(&o.dir.join(format!("{INDEX}.{EXT}")))? else {
            return Ok(o);
        };
        let key = keys.of(&header)?;
        let Some(open) = key.open(id, INDEX, &sealed) else {
            o.state = match sealed.get(4) {
                Some(v) if u32::from(*v) > VERSION => State::Odd(
                    "It was written by a newer Fusion. Update this one to read it.".into(),
                ),
                _ => State::Locked,
            };
            return Ok(o);
        };
        match serde_json::from_slice::<Index>(&open) {
            Ok(i) if i.device.id == id => {
                o.index = i;
                o.key = Some(key);
                o.state = State::Ready;
            }
            _ => o.state = State::Odd("Its list can't be read.".into()),
        }
        Ok(o)
    }

    /// What a part holds. None: it isn't here whole yet.
    pub fn part(&self, p: &Part) -> Result<Option<Vec<u8>>> {
        let Some(key) = self.key.as_ref().filter(|_| clean(&p.name)) else {
            return Ok(None);
        };
        let at = self.dir.join(PARTS).join(format!("{}.{EXT}", p.name));
        Ok(read(&at)?.and_then(|b| key.open(&self.id, &p.name, &b)))
    }
}

/// The other devices in `root`, this one (`me`) left out.
pub fn others(root: &Path, me: &str, keys: &mut Keys) -> Result<Vec<Other>> {
    let mut ids: Vec<String> = names(root)?
        .into_iter()
        .filter(|n| clean(n) && n != me && root.join(n).is_dir())
        .collect();
    ids.sort();
    ids.iter().map(|id| Other::read(root, id, keys)).collect()
}

/// Takes a device's folder out of `root`: this one's when sync is turned off, or one that's gone for good.
pub fn remove_device(root: &Path, id: &str) -> Result<()> {
    if !clean(id) {
        return Err("There's no such device.".into());
    }
    let dir = root.join(id);
    match std::fs::remove_dir_all(&dir) {
        Err(e) if e.kind() != ErrorKind::NotFound => {
            Err(disk("The device's folder couldn't be deleted", &dir, &e))
        }
        _ => Ok(()),
    }
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "tests")]
mod tests {
    use super::*;

    struct Root(PathBuf);
    impl Root {
        fn new(name: &str) -> Root {
            let d = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("target/test-folders")
                .join(format!("{name}-{}", crate::fresh_id().unwrap()));
            std::fs::create_dir_all(&d).unwrap();
            Root(d)
        }
        fn mine(&self, id: &str, pass: &str) -> Mine {
            let device = Device {
                id: id.repeat(32),
                name: format!("Mac {id}"),
                space: "default".into(),
            };
            Mine::open(&self.0, device, &mut Keys::new(pass)).unwrap()
        }
        fn send(&self, id: &str, pass: &str, parts: &[(&str, &str)]) -> Index {
            let mut o = self.mine(id, pass).begin().unwrap();
            for (key, text) in parts {
                o.put("clips", key, text.as_bytes()).unwrap();
            }
            o.finish(1).unwrap()
        }
        fn seen(&self, me: &str, pass: &str) -> Vec<Other> {
            others(&self.0, &me.repeat(32), &mut Keys::new(pass)).unwrap()
        }
    }
    impl Drop for Root {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    const PASS: &str = "four plain words here";

    #[test]
    fn one_writes_and_another_reads() {
        let r = Root::new("two");
        let i = r.send("a", PASS, &[("1", "one"), ("2", "two")]);
        assert_eq!(i.n, 1);
        // nothing new: nothing written
        assert_eq!(r.send("a", PASS, &[("1", "one"), ("2", "two")]).n, 1);
        let o = r.seen("b", PASS);
        assert_eq!((o.len(), &o[0].state), (1, &State::Ready));
        assert_eq!(o[0].index.device.name, "Mac a");
        let texts: Vec<_> = o[0]
            .index
            .parts
            .iter()
            .map(|p| o[0].part(p).unwrap().unwrap())
            .collect();
        assert_eq!(texts, [b"one", b"two"]);
        assert!(r.seen("a", PASS).is_empty());
        // one changed, one gone: the old files go too
        let i = r.send("a", PASS, &[("1", "uno")]);
        assert_eq!((i.n, i.parts.len()), (2, 1));
        assert_eq!(
            names(&r.0.join("a".repeat(32)).join(PARTS)).unwrap().len(),
            1
        );
        // the reader that still has the old list waits
        assert_eq!(o[0].part(&o[0].index.parts[0]).unwrap(), None);
    }

    #[test]
    fn another_passphrase_is_locked_and_a_new_one_starts_over() {
        let r = Root::new("locked");
        r.send("a", PASS, &[("1", "one")]);
        assert_eq!(r.seen("b", "another passphrase")[0].state, State::Locked);
        let i = r.send("a", "another passphrase", &[("1", "one")]);
        assert_eq!(i.n, 1);
        assert_eq!(r.seen("b", "another passphrase")[0].state, State::Ready);
        assert_eq!(r.seen("b", PASS)[0].state, State::Locked);
    }

    #[test]
    fn what_hasnt_arrived_is_waited_for_and_what_isnt_ours_left_alone() {
        let r = Root::new("half");
        r.send("a", PASS, &[("1", "one")]);
        let dir = r.0.join("a".repeat(32));
        std::fs::create_dir_all(r.0.join("Holiday photos")).unwrap();
        std::fs::write(r.0.join("note.txt"), "x").unwrap();
        // half a part, then an index that's only a stand-in
        let part = &r.seen("b", PASS)[0].index.parts[0].clone();
        let at = dir.join(PARTS).join(format!("{}.{EXT}", part.name));
        let whole = std::fs::read(&at).unwrap();
        std::fs::write(&at, &whole[..whole.len() / 2]).unwrap();
        let o = r.seen("b", PASS);
        assert_eq!(o.len(), 1);
        assert_eq!(o[0].part(part).unwrap(), None);
        std::fs::rename(dir.join("index.fsy"), dir.join(".index.fsy.icloud")).unwrap();
        assert_eq!(r.seen("b", PASS)[0].state, State::Waiting);
        // a part named to reach outside the folder isn't read
        let mut odd = part.clone();
        odd.name = "../../note".into();
        assert_eq!(o[0].part(&odd).unwrap(), None);
        assert!(remove_device(&r.0, "../x").is_err());
        remove_device(&r.0, &"a".repeat(32)).unwrap();
        assert!(!dir.exists() && r.0.join("note.txt").exists());
    }

    #[test]
    fn a_part_that_vanished_is_written_again() {
        let r = Root::new("vanished");
        let i = r.send("a", PASS, &[("1", "one")]);
        let at =
            r.0.join("a".repeat(32))
                .join(PARTS)
                .join(format!("{}.{EXT}", i.parts[0].name));
        std::fs::remove_file(&at).unwrap();
        r.send("a", PASS, &[("1", "one")]);
        assert!(at.exists());
    }
}
