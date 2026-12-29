//! The notes written into a folder of the person's own, and the list that knows what came.
//!
//! ```text
//! Trips.md                  a note
//! Trips/Lisbon.md           a note under it
//! Trips/Lisbon/ticket.pdf   a file that came with that one
//! ```
//!
//! The list (`notes.jsonl`, kept in Fusion's home, not among the notes) has a line a note: where it is, what it was made
//! of, what it says of itself and what it links to. Every place is given out and written down before the first note is, so
//! links are right whatever comes first, a stopped run goes on where it was, and the same export again finds nothing to
//! do. A note the person has changed since is never written over.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::files::Files;
use crate::plain::scheme;
use crate::{About, Item, Plan, Reader, Trouble, Words, md, when};

/// Room left on the disk whatever happens.
pub const ROOM: u64 = 1024 * 1024 * 1024;
/// What notes are made of here: another number makes every one of them again when its export comes back.
const MADE: u32 = 1;
/// The most words one note may have.
const LONG: u64 = 128 << 20;
/// A file changed less than this long ago is left alone by the folder's watch, in case it's still being written.
const SETTLED: i64 = 300;
/// Of a picture that's in its note's own words: it isn't written a second time.
pub const DRAWN: &str = "drawn";

pub fn cannot_write(e: &std::io::Error) -> Trouble {
    Trouble::End(if e.kind() == std::io::ErrorKind::StorageFull {
        "The disk is full. Free some room, then carry on: it goes on from here.".into()
    } else {
        format!("Fusion can't write there: {e}.")
    })
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

/// What a note is part of.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Group {
    pub key: String,
    pub name: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub table: bool,
}

/// A line of the list. A later line of the same key replaces the one before.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Line {
    pub key: String,
    /// Under the app's folder, with `/`. A folder ends in one.
    pub path: String,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    /// SHA-256 of what was written; empty while it's only a place kept for it.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub sha: String,
    /// What it was made from.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub from: String,
    /// A file that came with a note, not a note.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub file: bool,
    /// The folders above it, under its top one.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub folder: Vec<String>,
    #[serde(skip_serializing_if = "is_zero")]
    pub position: usize,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<Group>,
    pub about: About,
    /// The notes and files it links to, by key.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub links: Vec<String>,
    /// Links to what hasn't come: mended when it does.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub loose: Vec<String>,
    /// Where it was in the export, kept while it has loose links.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub place: String,
}

/// How far it is.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Going {
    pub done: usize,
    pub of: usize,
    pub name: String,
    pub bytes: u64,
}

/// What came of it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Report {
    pub notes: usize,
    pub files: usize,
    /// Databases.
    pub tables: usize,
    pub new: usize,
    pub changed: usize,
    /// Here already, and the same.
    pub same: usize,
    /// Changed by the person since: theirs stays.
    pub kept: usize,
    pub links: usize,
    pub loose: usize,
    pub bytes: u64,
    /// (name, why)
    pub failed: Vec<(String, String)>,
    /// What's in the export and can't come, or isn't there.
    pub left: Vec<(String, String)>,
}

impl Report {
    pub fn add(&mut self, o: Report) {
        self.notes += o.notes;
        self.files += o.files;
        self.tables += o.tables;
        self.new += o.new;
        self.changed += o.changed;
        self.same += o.same;
        self.kept += o.kept;
        self.links += o.links;
        self.loose += o.loose;
        self.bytes += o.bytes;
        self.failed.extend(o.failed);
        self.left.extend(o.left);
    }
}

/// What an export has, before anything is brought.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Look {
    pub notes: usize,
    pub files: usize,
    pub tables: usize,
    pub bytes: u64,
    /// Of those, here already.
    pub here: usize,
    /// The notes and folders at the top.
    pub tops: Vec<String>,
    pub left: Vec<(String, String)>,
}

/// The list of an app's notes.
pub struct List {
    path: PathBuf,
    pub lines: HashMap<String, Line>,
    log: Option<File>,
    written: usize,
    read: usize,
}

impl List {
    pub fn open(path: &Path) -> std::io::Result<List> {
        let mut l = List {
            path: path.into(),
            lines: HashMap::new(),
            log: None,
            written: 0,
            read: 0,
        };
        match File::open(path) {
            Ok(f) => {
                for b in BufReader::new(f).split(b'\n') {
                    // (the last line may have been cut when the computer went off)
                    if let Ok(line) = serde_json::from_slice::<Line>(&b?) {
                        l.read += 1;
                        l.lines.insert(line.key.clone(), line);
                    }
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        Ok(l)
    }

    fn put(&mut self, line: Line) -> Result<(), Trouble> {
        let log = match &mut self.log {
            Some(l) => l,
            none => {
                if let Some(d) = self.path.parent() {
                    std::fs::create_dir_all(d).map_err(|e| cannot_write(&e))?;
                }
                let mut l = File::options()
                    .create(true)
                    .append(true)
                    .open(&self.path)
                    .map_err(|e| cannot_write(&e))?;
                // (after a line that was cut)
                if l.metadata().is_ok_and(|m| m.len() > 0) {
                    l.write_all(b"\n").map_err(|e| cannot_write(&e))?;
                }
                none.insert(l)
            }
        };
        let mut t = serde_json::to_vec(&line).map_err(|e| Trouble::End(e.to_string()))?;
        t.push(b'\n');
        log.write_all(&t).map_err(|e| cannot_write(&e))?;
        self.written += 1;
        if self.written.is_multiple_of(500) {
            log.sync_data().map_err(|e| cannot_write(&e))?;
        }
        self.lines.insert(line.key.clone(), line);
        Ok(())
    }

    /// Safe on the disk, and short again once most of it is old lines.
    fn close(&mut self) -> Result<(), Trouble> {
        if let Some(l) = &self.log {
            l.sync_data().map_err(|e| cannot_write(&e))?;
        }
        if self.read + self.written > self.lines.len() * 2 + 1000 {
            let part = self.path.with_extension("part");
            let mut keys: Vec<&String> = self.lines.keys().collect();
            keys.sort_unstable();
            let mut f = std::io::BufWriter::new(File::create(&part).map_err(|e| cannot_write(&e))?);
            for k in keys {
                serde_json::to_writer(&mut f, &self.lines[k])
                    .map_err(|e| Trouble::End(e.to_string()))?;
                f.write_all(b"\n").map_err(|e| cannot_write(&e))?;
            }
            f.flush()
                .and_then(|()| f.get_ref().sync_data())
                .map_err(|e| cannot_write(&e))?;
            self.log = None;
            std::fs::rename(&part, &self.path).map_err(|e| cannot_write(&e))?;
            self.read = self.lines.len();
            self.written = 0;
        }
        Ok(())
    }
}

/// A name a file can have on every computer.
pub fn safe(name: &str) -> String {
    let t: String = name
        .chars()
        .map(|c| {
            if c.is_control() || "<>:\"/\\|?*".contains(c) {
                ' '
            } else {
                c
            }
        })
        .collect();
    let mut t = t.split_whitespace().collect::<Vec<_>>().join(" ");
    if t.chars().count() > 60 {
        t = t.chars().take(60).collect();
    }
    let t = t.trim_matches([' ', '.']);
    let up = t.to_uppercase();
    let taken = ["CON", "PRN", "AUX", "NUL"].contains(&up.as_str())
        || (up.len() == 4
            && (up.starts_with("COM") || up.starts_with("LPT"))
            && up.ends_with(|c: char| c.is_ascii_digit()));
    match t {
        "" => "Untitled".into(),
        t if taken => format!("{t} note"),
        t => t.into(),
    }
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}

fn sha_of(p: &Path) -> std::io::Result<String> {
    let mut f = File::open(p)?;
    let mut h = Sha256::new();
    std::io::copy(&mut f, &mut h)?;
    Ok(hex(&h.finalize()))
}

/// Where each item is among the others.
#[derive(Debug, Clone, Default)]
struct Place {
    folder: Vec<String>,
    position: usize,
    groups: Vec<Group>,
    files: Vec<usize>,
}

fn places(plan: &Plan) -> Vec<Place> {
    let n = plan.items.len();
    let mut under: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut tops = Vec::new();
    for (i, it) in plan.items.iter().enumerate() {
        match it.parent.as_ref().and_then(|p| plan.keys.get(p)) {
            Some(p) if *p != i => under[*p].push(i),
            _ => tops.push(i),
        }
    }
    let mut out = vec![Place::default(); n];
    for t in tops {
        let group = |i: usize| Group {
            key: plan.items[i].key.clone(),
            name: plan.items[i].title.clone(),
            table: plan.items[i].table,
        };
        // (what's in it besides its own files)
        let holds = under[t].iter().any(|c| !is_file(&plan.items[*c]));
        let first = Place {
            groups: if holds && !plan.items[t].table {
                vec![group(t)]
            } else {
                Vec::new()
            },
            ..Place::default()
        };
        let mut at = 0;
        let mut todo = vec![(t, first)];
        while let Some((i, mut p)) = todo.pop() {
            at += 1;
            p.position = at;
            for c in under[i].iter().rev() {
                let mut q = Place {
                    folder: p.folder.clone(),
                    groups: p.groups.clone(),
                    ..Place::default()
                };
                if i != t {
                    q.folder.push(plan.items[i].title.clone());
                }
                // (a database's rows are its collection, not the page it's on)
                if plan.items[i].table {
                    q.groups.push(group(i));
                }
                todo.push((*c, q));
            }
            p.files = under[i]
                .iter()
                .copied()
                .filter(|c| is_file(&plan.items[*c]))
                .collect();
            out[i] = p;
        }
    }
    out
}

fn is_file(i: &Item) -> bool {
    i.words.is_none() && i.at.is_some()
}

fn is_folder(i: &Item) -> bool {
    i.words.is_none() && i.at.is_none()
}

/// The folder the notes under a path are in.
fn under(path: &str) -> &str {
    if let Some(d) = path.strip_suffix('/') {
        return d;
    }
    let name = path.rfind('/').map_or(0, |i| i + 1);
    match path[name..].rfind('.') {
        Some(d) if d > 0 => &path[..name + d],
        _ => path,
    }
}

/// A folder notes are brought to, with their list.
pub struct Folder {
    root: PathBuf,
    pub list: List,
}

impl Folder {
    pub fn open(root: &Path, list: &Path) -> std::io::Result<Folder> {
        Ok(Folder {
            root: root.into(),
            list: List::open(list)?,
        })
    }

    pub fn path(&self, rel: &str) -> PathBuf {
        rel.split('/')
            .filter(|p| !p.is_empty())
            .fold(self.root.clone(), |p, part| p.join(part))
    }

    pub fn look(&self, files: &Files, plan: &Plan) -> Look {
        let mut l = Look {
            left: plan.left.clone(),
            ..Look::default()
        };
        for i in &plan.items {
            l.notes += usize::from(i.words.is_some());
            l.files += usize::from(is_file(i));
            l.tables += usize::from(i.table);
            l.bytes += i.at.map_or(0, |a| files.all[a].size);
            l.here += usize::from(
                i.words.is_some()
                    && self
                        .list
                        .lines
                        .get(&i.key)
                        .is_some_and(|x| !x.sha.is_empty()),
            );
            if i.parent.is_none() && !is_file(i) && l.tops.len() < 50 {
                l.tops.push(i.title.clone());
            }
        }
        l
    }

    /// A place for everything that has none yet, written down before anything is brought.
    fn reserve(&mut self, plan: &Plan, places: &[Place]) -> Result<(), Trouble> {
        let mut taken: HashSet<String> = self
            .list
            .lines
            .values()
            .map(|l| l.path.to_lowercase())
            .collect();
        for (i, it) in plan.items.iter().enumerate() {
            if self.list.lines.contains_key(&it.key) {
                continue;
            }
            let dir = it
                .parent
                .as_ref()
                .and_then(|p| self.list.lines.get(p))
                .map(|l| under(&l.path).to_string())
                .unwrap_or_default();
            let name = safe(&it.title);
            let end = if is_folder(it) {
                "/".to_string()
            } else if is_file(it) {
                it.ext
                    .chars()
                    .filter(|c| c.is_alphanumeric() || *c == '.')
                    .take(16)
                    .collect()
            } else {
                ".md".into()
            };
            // Windows and some disks can't have long paths
            let dir = if dir.len() + name.len() > 180 {
                let top = dir.split('/').next().unwrap_or_default();
                format!("{top}/More")
            } else {
                dir
            };
            let dir = if dir.is_empty() {
                dir
            } else {
                format!("{dir}/")
            };
            let mut n = 1;
            let path = loop {
                let p = if n == 1 {
                    format!("{dir}{name}{end}")
                } else {
                    format!("{dir}{name} ({n}){end}")
                };
                // (a folder may be there already: its things go in it; a file that's on no list is the person's own)
                let free = taken.insert(p.to_lowercase());
                if free && (is_folder(it) || !self.path(&p).exists()) {
                    break p;
                }
                n += 1;
            };
            let p = &places[i];
            self.list.put(Line {
                key: it.key.clone(),
                path,
                title: it.title.clone(),
                parent: it.parent.clone(),
                file: is_file(it),
                folder: p.folder.clone(),
                position: p.position,
                groups: p.groups.clone(),
                ..Line::default()
            })?;
        }
        if let Some(l) = &self.list.log {
            l.sync_data().map_err(|e| cannot_write(&e))?;
        }
        Ok(())
    }

    /// Everything in `plan` brought here. `free` says how much room the disk has.
    pub fn bring(
        &mut self,
        files: &mut Files,
        reader: &dyn Reader,
        plan: &Plan,
        free: &dyn Fn(&Path) -> Option<u64>,
        going: &mut dyn FnMut(&Going) -> bool,
    ) -> Result<Report, Trouble> {
        std::fs::create_dir_all(&self.root).map_err(|e| cannot_write(&e))?;
        let places = places(plan);
        self.reserve(plan, &places)?;
        let mut r = Report {
            left: plan.left.clone(),
            ..Report::default()
        };
        let to_come: u64 = plan
            .items
            .iter()
            .filter(|i| {
                self.list
                    .lines
                    .get(&i.key)
                    .is_none_or(|l| l.sha.is_empty() && l.from != DRAWN)
            })
            .filter_map(|i| i.at.map(|a| files.all[a].size))
            .sum();
        if let Some(f) = free(&self.root).filter(|f| *f < to_come.saturating_add(ROOM)) {
            let mb = |n: u64| n.div_ceil(1 << 20);
            return Err(Trouble::End(format!(
                "There isn't room for them: they need {} MB, with 1 GB left free after, and the disk has {} MB. Free \
                 some room, then start again.",
                mb(to_come),
                mb(f)
            )));
        }
        let mut at = Going {
            of: plan.items.len(),
            ..Going::default()
        };
        let mut said = 0;
        for (i, it) in plan.items.iter().enumerate() {
            at.done = i;
            if at.name != it.title {
                at.name.clone_from(&it.title);
            }
            if !going(&at) {
                self.list.close()?;
                return Err(Trouble::Stopped);
            }
            // (every few hundred MB is often enough)
            if at.bytes - said > 200 << 20 {
                said = at.bytes;
                if free(&self.root).is_some_and(|f| f < ROOM / 2) {
                    self.list.close()?;
                    return Err(cannot_write(&std::io::ErrorKind::StorageFull.into()));
                }
            }
            let one = if is_folder(it) {
                self.place(it, &places[i])
            } else if is_file(it) {
                self.file(files, it, &places[i], &mut at, going)
            } else {
                self.note(files, reader, plan, i, &places, &mut at)
            };
            let came = match one {
                Ok(c) => c,
                Err(Trouble::This(why)) => {
                    r.failed.push((it.title.clone(), why));
                    continue;
                }
                Err(e) => {
                    self.list.close()?;
                    return Err(e);
                }
            };
            match came {
                Came::Folder => continue,
                Came::New => r.new += 1,
                Came::Changed => r.changed += 1,
                Came::Same => r.same += 1,
                Came::Kept => r.kept += 1,
            }
            if is_file(it) {
                r.files += 1;
            } else {
                r.notes += 1;
                r.tables += usize::from(it.table);
                if let Some(l) = self.list.lines.get(&it.key) {
                    r.links += l.links.len();
                    r.loose += l.loose.len();
                }
            }
        }
        self.mend(reader, plan, &mut r)?;
        r.bytes = at.bytes;
        self.list.close()?;
        Ok(r)
    }

    /// Notes that came before with links to what has come now.
    fn mend(&mut self, reader: &dyn Reader, plan: &Plan, r: &mut Report) -> Result<(), Trouble> {
        let loose: Vec<Line> = self
            .list
            .lines
            .values()
            .filter(|l| !l.loose.is_empty() && !plan.keys.contains_key(&l.key))
            .cloned()
            .collect();
        for mut l in loose {
            let to = self.path(&l.path);
            let dir = l.path.rfind('/').map_or("", |i| &l.path[..i]).to_string();
            let mut text: Option<String> = None;
            let mut left = Vec::new();
            for link in std::mem::take(&mut l.loose) {
                let there = reader
                    .find(plan, &l.place, &link)
                    .and_then(|k| self.list.lines.get(&k));
                let Some(there) = there else {
                    left.push(link);
                    continue;
                };
                if text.is_none() {
                    // (the person's own words now: theirs to mend)
                    match std::fs::read_to_string(&to) {
                        Ok(t) if hex(&Sha256::digest(t.as_bytes())) == l.sha => text = Some(t),
                        _ => {
                            left.push(link);
                            continue;
                        }
                    }
                }
                let new = format!("]({})", md::encode(&relative(&dir, &there.path)));
                if let Some(t) = &mut text {
                    *t = t
                        .replace(&format!("]({link})"), &new)
                        .replace(&format!("]({})", md::dest(&link)), &new);
                }
                l.links.push(there.key.clone());
            }
            l.loose = left;
            let Some(text) = text else { continue };
            let part = self.root.join(".coming.part");
            std::fs::write(&part, &text).map_err(|e| cannot_write(&e))?;
            let sha = hex(&Sha256::digest(text.as_bytes()));
            if self.settle(&part, &to, &mut l, sha, None)? == Came::Changed {
                r.changed += 1;
            }
            self.say(l)?;
        }
        Ok(())
    }

    /// A line as it is now, kept only when it says something new.
    fn say(&mut self, line: Line) -> Result<(), Trouble> {
        if self.list.lines.get(&line.key) == Some(&line) {
            return Ok(());
        }
        self.list.put(line)
    }

    fn line(&self, it: &Item, p: &Place) -> Line {
        let had = self.list.lines.get(&it.key).cloned().unwrap_or_default();
        Line {
            key: it.key.clone(),
            title: it.title.clone(),
            parent: it.parent.clone(),
            folder: p.folder.clone(),
            position: p.position,
            groups: p.groups.clone(),
            file: is_file(it),
            ..had
        }
    }

    fn place(&mut self, it: &Item, p: &Place) -> Result<Came, Trouble> {
        let line = self.line(it, p);
        self.say(line)?;
        Ok(Came::Folder)
    }

    fn file(
        &mut self,
        files: &mut Files,
        it: &Item,
        p: &Place,
        at: &mut Going,
        going: &mut dyn FnMut(&Going) -> bool,
    ) -> Result<Came, Trouble> {
        let Some(i) = it.at else {
            return Ok(Came::Folder);
        };
        let from = format!("{}-{}", files.all[i].size, files.all[i].mark);
        let mut line = self.line(it, p);
        if line.from == DRAWN {
            return Ok(Came::Folder);
        }
        let to = self.path(&line.path);
        let here = std::fs::metadata(&to).ok();
        if !line.sha.is_empty() && line.from == from && here.is_some() {
            self.say(line)?;
            return Ok(Came::Same);
        }
        let part = self.root.join(".coming.part");
        let before = at.bytes;
        let sha = files.read(i, |r| {
            let mut out = File::create(&part).map_err(|e| cannot_write(&e))?;
            let mut h = Sha256::new();
            let mut buf = vec![0; 256 * 1024];
            loop {
                let n = r
                    .read(&mut buf)
                    .map_err(|e| Trouble::This(format!("it can't be read: {e}")))?;
                if n == 0 {
                    break;
                }
                h.update(&buf[..n]);
                out.write_all(&buf[..n]).map_err(|e| cannot_write(&e))?;
                at.bytes += n as u64;
                if !going(at) {
                    return Err(Trouble::Stopped);
                }
            }
            Ok(hex(&h.finalize()))
        });
        let sha = match sha {
            Ok(s) => s,
            Err(e) => {
                at.bytes = before;
                let _ = std::fs::remove_file(&part);
                return Err(e);
            }
        };
        let came = self.settle(&part, &to, &mut line, sha, it.about.changed)?;
        line.from = from;
        self.say(line)?;
        Ok(came)
    }

    /// What was just written put where it belongs, unless the person changed what's there.
    fn settle(
        &self,
        part: &Path,
        to: &Path,
        line: &mut Line,
        sha: String,
        changed: Option<i64>,
    ) -> Result<Came, Trouble> {
        let there = sha_of(to).ok();
        let came = match &there {
            Some(h) if *h == sha => Came::Same,
            Some(h) if !line.sha.is_empty() && *h != line.sha => Came::Kept,
            Some(_) => Came::Changed,
            None => Came::New,
        };
        match came {
            Came::Same => {
                // (a run that was cut off had written it and not yet said so)
                let new = line.sha.is_empty();
                line.sha = sha;
                let _ = std::fs::remove_file(part);
                return Ok(if new { Came::New } else { Came::Same });
            }
            Came::Kept => {
                let _ = std::fs::remove_file(part);
                return Ok(Came::Kept);
            }
            _ => {}
        }
        if let Some(d) = to.parent() {
            std::fs::create_dir_all(d).map_err(|e| cannot_write(&e))?;
        }
        let secs = |t: SystemTime| {
            t.duration_since(UNIX_EPOCH)
                .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
        };
        let now = secs(SystemTime::now()) - SETTLED;
        let mut when = changed.unwrap_or(now).clamp(1, now.max(1));
        // (Fusion sees that a file changed by its date and size)
        if let Some(old) = std::fs::metadata(to).ok().and_then(|m| m.modified().ok())
            && secs(old) >= when
        {
            when = (secs(old) + 1).min(now.max(1));
        }
        if let Ok(f) = File::options().write(true).open(part) {
            let t = UNIX_EPOCH + Duration::from_secs(u64::try_from(when).unwrap_or(1));
            // (a disk that keeps no dates keeps the file all the same)
            let _ = f.set_times(std::fs::FileTimes::new().set_modified(t));
        }
        std::fs::rename(part, to).map_err(|e| cannot_write(&e))?;
        line.sha = sha;
        Ok(came)
    }

    fn note(
        &mut self,
        files: &mut Files,
        reader: &dyn Reader,
        plan: &Plan,
        i: usize,
        places: &[Place],
        at: &mut Going,
    ) -> Result<Came, Trouble> {
        let it = &plan.items[i];
        let from = {
            let mut h = Sha256::new();
            h.update(MADE.to_le_bytes());
            let own = it.at.map(|a| (files.all[a].size, files.all[a].mark));
            let kids: Vec<&String> = places[i]
                .files
                .iter()
                .map(|f| &plan.items[*f].key)
                .collect();
            let all = serde_json::to_vec(&(
                own,
                &it.about,
                &it.about.relations,
                &it.title,
                &it.also,
                kids,
            ));
            h.update(all.map_err(|e| Trouble::End(e.to_string()))?);
            hex(&h.finalize()[..12])
        };
        let place = it.at.map(|a| files.all[a].path.clone()).unwrap_or_default();
        let had = self.line(it, &places[i]);
        let to = self.path(&had.path);
        let mended = had
            .loose
            .iter()
            .any(|l| reader.find(plan, &place, l).is_some());
        if !had.sha.is_empty() && had.from == from && !mended && to.exists() {
            self.say(had)?;
            return Ok(Came::Same);
        }
        let text = match it.at {
            Some(a) if it.words != Some(Words::None) => files.text(a, LONG)?,
            _ => String::new(),
        };
        at.bytes += text.len() as u64;
        let mut about = it.about.clone();
        about.relations.clear();
        let mut said = About {
            relations: it.about.relations.clone(),
            ..about
        };
        let looked = reader.look(it, text, &mut said);
        let title = looked
            .title
            .filter(|t| !t.trim().is_empty())
            .unwrap_or_else(|| it.title.clone());
        let mut line = Line {
            title: title.clone(),
            links: Vec::new(),
            loose: Vec::new(),
            ..had
        };
        let dir = line
            .path
            .rfind('/')
            .map_or("", |i| &line.path[..i])
            .to_string();
        let own = under(&line.path).to_string();
        let lines = &self.list.lines;
        let (mut links, mut loose) = (Vec::<String>::new(), Vec::<String>::new());
        let mut drawn: Vec<(String, Vec<u8>)> = Vec::new();
        let mut go = |link: &str, image: bool| -> Option<String> {
            if let Some(data) = link.strip_prefix("data:") {
                let (ext, bytes) = picture(data)?;
                let sha = hex(&Sha256::digest(&bytes)[..6]);
                let rel = format!("{own}/picture {sha}{ext}");
                if !drawn.iter().any(|(p, _)| *p == rel) {
                    drawn.push((rel.clone(), bytes));
                }
                return Some(md::encode(&relative(&dir, &rel)));
            }
            match reader.find(plan, &place, link) {
                Some(k) => {
                    let l = lines.get(&k)?;
                    if !links.contains(&k) {
                        links.push(k);
                    }
                    let part = link
                        .split_once('#')
                        .filter(|(a, _)| !a.is_empty() && !link.contains("#root"))
                        .map(|(_, p)| format!("#{p}"))
                        .unwrap_or_default();
                    Some(format!(
                        "{}{}",
                        md::encode(&relative(&dir, &l.path)),
                        md::dest(&part)
                    ))
                }
                None => {
                    if !scheme(link)
                        && !link.starts_with("//")
                        && (!link.starts_with('#') || link.starts_with("#root"))
                        && !loose.iter().any(|l| l == link)
                    {
                        loose.push(link.to_string());
                    }
                    let _ = image;
                    None
                }
            }
        };
        let body = match &it.words {
            Some(Words::Html) => md::html(&looked.text, &mut go),
            Some(Words::Markdown) => md::markdown(&looked.text, &mut go),
            Some(Words::Code(l)) if !looked.text.trim().is_empty() => {
                md::fence(looked.text.trim_end_matches('\n'), l)
            }
            Some(Words::Text) => plain_words(&looked.text),
            _ => String::new(),
        };
        let mut related: Vec<(String, String)> = Vec::new();
        let relations = std::mem::take(&mut said.relations);
        for (name, r) in &relations {
            let (words, link) = match r.split_once('\n') {
                Some((w, l)) => (Some(w.trim()).filter(|w| !w.is_empty()), l),
                None => (None, r.as_str()),
            };
            let dest = go(link, false);
            let key = reader.find(plan, &place, link);
            let words = words
                .map(str::to_string)
                .or_else(|| key.and_then(|k| lines.get(&k)).map(|l| l.title.clone()));
            // (a relation to a note that isn't in the export has nothing to say)
            let Some(words) = words else { continue };
            let shown = match dest {
                Some(d) => format!("[{}]({d})", md::escape(&words)),
                None if scheme(link) && !link.starts_with("trilium:") => {
                    format!("[{}]({})", md::escape(&words), md::dest(link))
                }
                None => md::escape(&words),
            };
            related.push((name.clone(), shown));
            // (several of a name make a list)
            if said.fields.contains_key(name) && !said.types.contains_key(name) {
                said.field(name, words.into());
            } else if !said.fields.contains_key(name) {
                said.fields.insert(name.clone(), words.into());
            }
        }
        for a in &it.also {
            if let Some(l) = lines.get(a) {
                let d = md::encode(&relative(&dir, &l.path));
                related.push(("Also in".into(), format!("[{}]({d})", md::escape(&l.title))));
                if !links.contains(a) {
                    links.push(a.clone());
                }
            }
        }
        // files nothing in its words leads to
        let drawn_shas: Vec<String> = drawn.iter().map(|(_, b)| hex(&Sha256::digest(b))).collect();
        let (mut rest, mut twice) = (Vec::new(), Vec::new());
        for f in &places[i].files {
            let k = &plan.items[*f].key;
            if links.contains(k) {
                continue;
            }
            let Some(l) = lines.get(k) else { continue };
            // (a picture that's in the note's words and beside it)
            if let Some(a) = plan.items[*f].at.filter(|_| !drawn_shas.is_empty()) {
                let sha = files.read(a, |r| {
                    let mut h = Sha256::new();
                    std::io::copy(r, &mut h)
                        .map_err(|e| Trouble::This(format!("it can't be read: {e}")))?;
                    Ok(hex(&h.finalize()))
                });
                if sha.is_ok_and(|s| drawn_shas.contains(&s)) {
                    twice.push(k.clone());
                    continue;
                }
            }
            let name = l.path.rsplit('/').next().unwrap_or(&l.path);
            rest.push(format!(
                "- [{}]({})",
                md::escape(name),
                md::encode(&relative(&dir, &l.path))
            ));
            links.push(k.clone());
        }
        for k in twice {
            if let Some(l) = self.list.lines.get(&k).cloned() {
                self.say(Line {
                    from: DRAWN.into(),
                    ..l
                })?;
            }
        }
        let text = compose(&title, &said, &related, &body, &rest);
        for (rel, bytes) in drawn {
            let p = self.path(&rel);
            if std::fs::metadata(&p).is_ok_and(|m| m.len() == bytes.len() as u64) {
                continue;
            }
            if let Some(d) = p.parent() {
                std::fs::create_dir_all(d).map_err(|e| cannot_write(&e))?;
            }
            let part = self.root.join(".coming.part");
            let mut n = Line::default();
            std::fs::write(&part, &bytes).map_err(|e| cannot_write(&e))?;
            self.settle(
                &part,
                &p,
                &mut n,
                hex(&Sha256::digest(&bytes)),
                said.changed.or(said.created),
            )?;
        }
        let part = self.root.join(".coming.part");
        std::fs::write(&part, &text).map_err(|e| cannot_write(&e))?;
        let sha = hex(&Sha256::digest(text.as_bytes()));
        let when = said.changed.or(said.created);
        let came = self.settle(&part, &to, &mut line, sha, when)?;
        line.from = from;
        line.links = links;
        line.place = if loose.is_empty() {
            String::new()
        } else {
            place
        };
        line.loose = loose;
        line.about = said;
        self.say(line)?;
        Ok(came)
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Came {
    Folder,
    New,
    Changed,
    Same,
    Kept,
}

/// `image/png;base64,…` as a file.
fn picture(data: &str) -> Option<(&'static str, Vec<u8>)> {
    let (kind, body) = data.split_once(',')?;
    let ext = match kind.split(';').next()? {
        "image/png" => ".png",
        "image/jpeg" | "image/jpg" => ".jpg",
        "image/gif" => ".gif",
        "image/webp" => ".webp",
        "image/heic" => ".heic",
        "image/tiff" => ".tiff",
        "image/bmp" => ".bmp",
        "image/svg+xml" => ".svg",
        _ => return None,
    };
    let bytes = if kind.contains("base64") {
        let b: String = body.chars().filter(|c| !c.is_whitespace()).collect();
        base64::engine::general_purpose::STANDARD.decode(b).ok()?
    } else {
        md::decode(body).into_bytes()
    };
    (!bytes.is_empty()).then_some((ext, bytes))
}

/// The way from a folder to a file, both under the same one.
pub fn relative(dir: &str, to: &str) -> String {
    let a: Vec<&str> = dir.split('/').filter(|p| !p.is_empty()).collect();
    let b: Vec<&str> = to.split('/').filter(|p| !p.is_empty()).collect();
    let same = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    // (a link to a folder it's in)
    let same = same.min(b.len().saturating_sub(1));
    let mut out = vec![".."; a.len() - same];
    out.extend(&b[same..]);
    out.join("/")
}

/// Plain words, a line a line.
fn plain_words(t: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    for l in t.lines() {
        let l = l.trim_end();
        let words = l.trim_start();
        let task = [
            ("◦", "- [ ]"),
            ("☐", "- [ ]"),
            ("☑", "- [x]"),
            ("✓", "- [x]"),
            ("•", "-"),
        ]
        .iter()
        .find_map(|(a, b)| {
            words
                .strip_prefix(a)
                .map(|r| format!("{b} {}", md::escape(r.trim())))
        });
        out.push(match task {
            Some(t) => t,
            None if words.is_empty() => String::new(),
            None => format!("{}  ", md::escape(words)),
        });
    }
    out.join("\n").trim().to_string()
}

fn yaml(t: &str) -> String {
    if t.contains('"') && !t.contains('\'') {
        format!("'{t}'")
    } else {
        let t: String = t.replace('"', "\u{201d}").replace('\\', "\u{2216}");
        format!("\"{t}\"")
    }
}

fn shown(v: &Value) -> String {
    match v {
        Value::Bool(b) => if *b { "Yes" } else { "No" }.into(),
        Value::String(s) if scheme(s) && s.contains("//") && !s.contains(' ') => format!("<{s}>"),
        Value::String(s) => md::escape(s).replace('\n', "  \n  "),
        Value::Array(a) => a.iter().map(shown).collect::<Vec<_>>().join(", "),
        Value::Null => String::new(),
        v => v.to_string(),
    }
}

/// The file as it's written.
fn compose(
    title: &str,
    a: &About,
    related: &[(String, String)],
    body: &str,
    rest: &[String],
) -> String {
    let title = title.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut t = format!("---\ntitle: {}\n", yaml(&title));
    if let Some(c) = a.created {
        t.push_str(&format!("created: {}\n", when::iso(c)));
    }
    if let Some(c) = a.changed {
        t.push_str(&format!("updated: {}\n", when::iso(c)));
    }
    if !a.tags.is_empty() {
        t.push_str("tags:\n");
        for x in &a.tags {
            t.push_str(&format!("- {}\n", yaml(x)));
        }
    }
    if !a.fields.is_empty() {
        t.push_str("fields:\n");
        for (k, v) in &a.fields {
            t.push_str(&format!("  {}: {v}\n", Value::String(k.clone())));
        }
    }
    t.push_str("---\n\n# ");
    t.push_str(&md::escape(&title));
    t.push('\n');
    let mut lines = Vec::new();
    let named: HashSet<&String> = related.iter().map(|(n, _)| n).collect();
    for (k, v) in &a.fields {
        if !named.contains(k) {
            lines.push(format!("- **{}:** {}", md::escape(k), shown(v)));
        }
    }
    let mut done = HashSet::new();
    for (k, _) in related {
        if done.insert(k) {
            let all: Vec<&str> = related
                .iter()
                .filter(|(n, _)| n == k)
                .map(|(_, v)| v.as_str())
                .collect();
            lines.push(format!("- **{}:** {}", md::escape(k), all.join(", ")));
        }
    }
    if !lines.is_empty() {
        t.push('\n');
        t.push_str(&lines.join("\n"));
        t.push('\n');
    }
    // (many apps say the title again as the first line)
    let body = body.trim();
    let (first, after) = body.split_once('\n').unwrap_or((body, ""));
    let plain = |s: &str| {
        s.trim_start_matches('#')
            .chars()
            .filter(|c| c.is_alphanumeric())
            .collect::<String>()
    };
    let body = if !first.contains("](") && !plain(first).is_empty() && plain(first) == plain(&title)
    {
        after.trim()
    } else {
        body
    };
    if !body.is_empty() {
        t.push('\n');
        t.push_str(body);
        t.push('\n');
    }
    if !rest.is_empty() {
        t.push_str("\n**Files**\n\n");
        t.push_str(&rest.join("\n"));
        t.push('\n');
    }
    t
}
