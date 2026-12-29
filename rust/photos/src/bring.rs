//! The files brought into a folder of the person's own, and the list that proves they came.
//!
//! ```text
//! 2024/2024-07/IMG_0412.HEIC        the picture as they see it (edited, when they edited it)
//! 2024/2024-07/IMG_0412.HEIC.xmp    its albums, favourite, date and place, where its own file doesn't say
//! Live Photo videos/2024/2024-07/IMG_0412.MOV
//! Before editing/…  RAW/…  Hidden/…  Recently deleted/…  Other files/…
//! What came over.jsonl              a line a picture: its files, sizes and SHA-256
//! Not in the download.txt           what's listed and wasn't sent, when there's any
//! ```
//!
//! A file is written under a name of its own, flushed, renamed, then put on the list: stopped anywhere, the next run
//! finds what's whole and goes on. The same file twice is kept once.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};

use base64::Engine as _;
use serde::{Deserialize, Serialize};
use sha1::Sha1;
use sha2::{Digest, Sha256};

use crate::export::cannot_write;
use crate::xmp::Note;
use crate::{Fetch, Part, Role, Thing, Trouble, safe_name, split, when};

pub const LIST: &str = "What came over.jsonl";
pub const MISSING: &str = "Not in the download.txt";
/// Folders beside the years that Fusion doesn't read by itself: they'd show every picture twice, or what the person
/// put out of sight.
pub const APART: [&str; 6] = [
    "Live Photo videos",
    "Before editing",
    "RAW",
    "Hidden",
    "Recently deleted",
    "Other files",
];
/// Room left on the disk whatever happens.
pub const ROOM: u64 = 2 * 1024 * 1024 * 1024;
/// A picture's own date and Apple's are the same moment told in two time zones when they're this near.
const NEAR: i64 = 15 * 3600;

/// A file that came.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Kept {
    pub role: Role,
    /// Under the folder, with `/`.
    pub path: String,
    pub sha256: String,
    pub size: u64,
}

/// A line of the list. A later line about the same picture (`files[0].path`) replaces the one before.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Line {
    pub key: String,
    pub files: Vec<Kept>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub taken: Option<String>,
    #[serde(skip_serializing_if = "Note::is_empty")]
    pub note: Note,
    /// Its bytes give the checksum Apple listed for it.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub as_listed: bool,
    /// The same picture as one that was here already.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub again: bool,
}

/// What to bring.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Want {
    pub hidden: bool,
    pub deleted: bool,
}

impl Want {
    fn takes(self, t: &Thing) -> bool {
        (!t.hidden || self.hidden) && (!t.deleted || self.deleted)
    }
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
    /// Pictures and videos there are to bring, and how many are in the folder.
    pub of: usize,
    pub here: usize,
    pub new: usize,
    /// The same file as another one: kept once.
    pub twice: usize,
    pub live: usize,
    pub before: usize,
    pub favourites: usize,
    pub albums: usize,
    pub undated: usize,
    pub bytes: u64,
    pub left_hidden: usize,
    pub left_deleted: usize,
    pub others: usize,
    /// Whose bytes give the checksum Apple listed, of those with one.
    pub as_listed: usize,
    /// (name, why)
    pub failed: Vec<(String, String)>,
    /// Named in Apple's lists and not in what was given.
    pub missing: usize,
}

impl Report {
    /// Everything there was to bring is here.
    pub fn whole(&self) -> bool {
        self.failed.is_empty() && self.missing == 0 && self.here == self.of
    }
}

/// A folder pictures are brought to, with its list.
pub struct Folder {
    root: PathBuf,
    lines: Vec<Line>,
    keys: HashMap<String, usize>,
    /// A picture's first path to its newest line, and its SHA-256 ([`alike`]) to its first path.
    paths: HashMap<String, usize>,
    sums: HashMap<String, String>,
    list: Option<File>,
}

impl Folder {
    pub fn open(root: &Path) -> std::io::Result<Folder> {
        let mut f = Folder {
            root: root.into(),
            lines: Vec::new(),
            keys: HashMap::new(),
            paths: HashMap::new(),
            sums: HashMap::new(),
            list: None,
        };
        match File::open(root.join(LIST)) {
            Ok(list) => {
                for l in BufReader::new(list).split(b'\n') {
                    // (the last line may have been cut when the computer went off: that picture is looked at again)
                    if let Ok(line) = serde_json::from_slice(&l?) {
                        f.know(line);
                    }
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        Ok(f)
    }

    fn know(&mut self, line: Line) {
        let i = self.lines.len();
        self.keys.insert(line.key.clone(), i);
        if let Some(first) = line.files.first() {
            self.sums
                .entry(alike(&first.path, &first.sha256))
                .or_insert_with(|| first.path.clone());
            self.paths.insert(first.path.clone(), i);
        }
        self.lines.push(line);
    }

    /// Every picture here once, as last told.
    pub fn pictures(&self) -> impl Iterator<Item = &Line> {
        let mut at: Vec<usize> = self.paths.values().copied().collect();
        at.sort_unstable();
        at.into_iter().map(|i| &self.lines[i])
    }

    pub fn path(&self, k: &Kept) -> PathBuf {
        k.path
            .split('/')
            .fold(self.root.clone(), |p, part| p.join(part))
    }

    fn write(&mut self, line: Line) -> Result<(), Trouble> {
        let list = match &mut self.list {
            Some(l) => l,
            none => {
                let p = self.root.join(LIST);
                let cut = std::fs::read(&p).is_ok_and(|b| b.last().is_some_and(|c| *c != b'\n'));
                let mut l = File::options()
                    .create(true)
                    .append(true)
                    .open(p)
                    .map_err(|e| cannot_write(&e))?;
                if cut {
                    l.write_all(b"\n").map_err(|e| cannot_write(&e))?;
                }
                none.insert(l)
            }
        };
        let mut text = serde_json::to_vec(&line).map_err(|e| Trouble::End(e.to_string()))?;
        text.push(b'\n');
        list.write_all(&text)
            .and_then(|()| list.sync_data())
            .map_err(|e| cannot_write(&e))?;
        self.know(line);
        Ok(())
    }

    /// Whether a thing is here: on the list, and its files still there at their size.
    fn has(&self, key: &str) -> bool {
        self.keys
            .get(key)
            .is_some_and(|i| self.stands(&self.lines[*i]))
    }

    fn stands(&self, l: &Line) -> bool {
        !l.files.is_empty()
            && l.files
                .iter()
                .all(|k| std::fs::metadata(self.path(k)).is_ok_and(|m| m.len() == k.size))
    }

    /// Bytes still to come, of those whose size is known.
    pub fn to_come(&self, things: &[Thing], want: Want) -> u64 {
        things
            .iter()
            .filter(|t| want.takes(t) && !self.has(&t.key))
            .flat_map(|t| &t.parts)
            .filter_map(|p| p.size)
            .sum()
    }

    /// Every file read again and compared with the list: the names of those that changed or went, and how many are
    /// right. For before the person deletes anything at Apple.
    pub fn check(
        &self,
        going: &mut dyn FnMut(&Going) -> bool,
    ) -> Result<(usize, Vec<String>), Trouble> {
        let all: Vec<&Kept> = self.pictures().flat_map(|l| &l.files).collect();
        let (mut right, mut wrong) = (0, Vec::new());
        for (i, k) in all.iter().enumerate() {
            if !going(&Going {
                done: i,
                of: all.len(),
                name: k.path.clone(),
                bytes: 0,
            }) {
                return Err(Trouble::Stopped);
            }
            match sums(&self.path(k), false) {
                Ok((sha, size, _)) if sha == k.sha256 && size == k.size => right += 1,
                _ => wrong.push(k.path.clone()),
            }
        }
        Ok((right, wrong))
    }

    /// Everything in `things` brought here. `free` says how much room the disk has.
    pub fn bring(
        &mut self,
        things: &[Thing],
        missing: &[String],
        want: Want,
        from: &mut dyn Fetch,
        free: &dyn Fn(&Path) -> Option<u64>,
        going: &mut dyn FnMut(&Going) -> bool,
    ) -> Result<Report, Trouble> {
        std::fs::create_dir_all(&self.root).map_err(|e| cannot_write(&e))?;
        self.sweep();
        let listed = self.root.join(MISSING);
        if missing.is_empty() {
            let _ = std::fs::remove_file(&listed);
        } else {
            let text = format!(
                "The lists in the download name these {} files, and they weren't in what you gave Fusion.\n\
                 Look for them at icloud.com/photos or photos.google.com, or ask for your photos again.\n\n{}\n",
                missing.len(),
                missing.join("\n")
            );
            std::fs::write(&listed, text).map_err(|e| cannot_write(&e))?;
        }
        let mut r = Report {
            missing: missing.len(),
            ..Report::default()
        };
        let todo: Vec<&Thing> = things.iter().filter(|t| want.takes(t)).collect();
        for t in things {
            r.left_deleted += usize::from(t.deleted && !want.deleted);
            r.left_hidden += usize::from(t.hidden && !want.hidden && !(t.deleted && !want.deleted));
        }
        r.of = todo.len();
        let mut came = 0;
        for (i, t) in todo.iter().enumerate() {
            let mut at = Going {
                done: i,
                of: todo.len(),
                name: t.parts.first().map(|p| p.name.clone()).unwrap_or_default(),
                bytes: came,
            };
            if !going(&at) {
                return Err(Trouble::Stopped);
            }
            if self.has(&t.key) {
                continue;
            }
            let needs = t.parts.iter().filter_map(|p| p.size).sum::<u64>();
            if free(&self.root).is_some_and(|f| f < needs.saturating_add(ROOM)) {
                return Err(Trouble::End(
                    "The disk is nearly full. Free some room, then carry on: it goes on from here."
                        .into(),
                ));
            }
            let mut tick = |n: u64| {
                at.bytes = came + n;
                going(&at)
            };
            match self.one(t, from, "a", &mut tick) {
                Ok(bytes) => {
                    came += bytes;
                    r.new += 1;
                }
                Err(Trouble::This(why)) => r.failed.push((at.name.clone(), why)),
                Err(e) => return Err(e),
            }
        }
        self.sweep();
        self.tell(&todo, &mut r);
        Ok(r)
    }

    /// The numbers, from the list and the files themselves rather than from what this run thinks it did.
    fn tell(&self, todo: &[&Thing], r: &mut Report) {
        let mut albums = HashSet::new();
        let mut seen = HashSet::new();
        for t in todo {
            let Some(l) = self.keys.get(&t.key).map(|i| &self.lines[*i]) else {
                continue;
            };
            if !self.stands(l) {
                continue;
            }
            r.here += 1;
            r.as_listed += usize::from(l.as_listed);
            r.others += usize::from(t.other);
            let first = &l.files[0].path;
            if !seen.insert(first.clone()) {
                r.twice += 1;
                continue;
            }
            let l = self.paths.get(first).map_or(l, |i| &self.lines[*i]);
            r.bytes += l.files.iter().map(|k| k.size).sum::<u64>();
            r.live += usize::from(l.files.iter().any(|k| k.role == Role::Live));
            r.before += usize::from(l.files.iter().any(|k| k.role == Role::Before));
            r.favourites += usize::from(l.note.favourite);
            r.undated += usize::from(l.taken.is_none() && !t.other);
            albums.extend(l.note.albums.iter().cloned());
        }
        r.albums = albums.len();
    }

    /// Unfinished files of a run that was stopped.
    fn sweep(&self) {
        for e in std::fs::read_dir(&self.root)
            .into_iter()
            .flatten()
            .flatten()
        {
            let n = e.file_name();
            let n = n.to_string_lossy();
            if n.starts_with(".coming-") && n.ends_with(".part") {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }

    fn one(
        &mut self,
        t: &Thing,
        from: &mut dyn Fetch,
        // (told apart, since a video that turns out to be on its own is brought in the middle of a picture)
        turn: &str,
        going: &mut dyn FnMut(u64) -> bool,
    ) -> Result<u64, Trouble> {
        struct Here<'a> {
            part: &'a Part,
            at: PathBuf,
            sha: String,
            size: u64,
        }
        let mut here: Vec<Here> = Vec::new();
        let (mut row, mut as_listed, mut bytes) = (None, false, 0);
        for (i, part) in t.parts.iter().enumerate() {
            let at = self.root.join(format!(".coming-{turn}{i}.part"));
            from.fetch(part, &at, &mut |n| going(bytes + n))?;
            let (sha, size, apple) =
                sums(&at, i == 0 && t.rows.iter().any(|r| !r.checksum.is_empty()))
                    .map_err(|e| Trouble::This(format!("it couldn't be read back: {e}")))?;
            bytes += size;
            if let Some(a) = apple {
                row = t.rows.iter().find(|r| same_sum(&r.checksum, &a));
                as_listed = row.is_some();
            }
            if part.unsure && !when::own(&at, &part.name).live {
                // a video that only shares the picture's name
                let own = Thing {
                    key: format!("{} (video)", t.key),
                    taken: t.taken,
                    hidden: t.hidden,
                    deleted: t.deleted,
                    albums: Vec::new(),
                    parts: vec![Part {
                        role: Role::Main,
                        unsure: false,
                        ..part.clone()
                    }],
                    ..Thing::default()
                };
                if !self.has(&own.key) {
                    self.one(&own, &mut Again(&at), "b", &mut |_| true)?;
                }
                let _ = std::fs::remove_file(&at);
                continue;
            }
            here.push(Here {
                part,
                at,
                sha,
                size,
            });
        }
        let Some(main) = here.first() else {
            return Err(Trouble::This("there's no file in it".into()));
        };
        let mut t = t.clone();
        if let Some(r) = row.cloned() {
            t.take(&r);
        } else if t.rows.len() > 1 {
            // which row is its own can't be told: only what all of them say
            t.favourite |= t.rows.iter().all(|r| r.favourite);
            t.hidden |= t.rows.iter().any(|r| r.hidden);
        }
        let own = when::own(&main.at, &main.part.name);
        let (taken, month, note) = note_of(&t, &own);

        // the same picture is here already: what this one adds is added to it
        let before = self
            .sums
            .get(&alike(&place(&t, Role::Main, None), &main.sha))
            .and_then(|p| self.paths.get(p))
            .map(|i| self.lines[*i].clone())
            .filter(|l| self.stands(l) && l.files[0].sha256 == main.sha);
        let mut line = match &before {
            Some(l) => Line {
                key: t.key.clone(),
                as_listed,
                again: true,
                ..l.clone()
            },
            None => Line {
                key: t.key.clone(),
                taken: taken.map(when::iso),
                as_listed,
                ..Line::default()
            },
        };
        line.note.add(&note);
        let stem = match &before {
            Some(l) => split(l.files[0].path.rsplit('/').next().unwrap_or_default())
                .0
                .to_string(),
            None => {
                let parts: Vec<_> = here
                    .iter()
                    .map(|h| (h.part.role, h.part.name.as_str(), h.sha.as_str()))
                    .collect();
                self.stem(&t, month, &parts)
            }
        };
        // what's known about it first, so nothing reads the picture without it
        for h in &here {
            if line.files.iter().any(|k| k.sha256 == h.sha) {
                let _ = std::fs::remove_file(&h.at);
                continue;
            }
            let mut kept = Kept {
                role: h.part.role,
                sha256: h.sha.clone(),
                size: h.size,
                ..Kept::default()
            };
            let mut n = 1;
            let to = loop {
                let name = if n == 1 {
                    named(&stem, &h.part.name)
                } else {
                    named(&format!("{stem} ({n})"), &h.part.name)
                };
                kept.path = format!("{}/{name}", place(&t, h.part.role, month));
                // (only when a picture that was here gets a part it hadn't: nothing is ever written over)
                if self.may(&kept.path, &h.sha) {
                    break self.path(&kept);
                }
                n += 1;
            };
            if let Some(dir) = to.parent() {
                std::fs::create_dir_all(dir).map_err(|e| cannot_write(&e))?;
            }
            if h.part.role == Role::Main {
                self.beside(&to, &line.note)?;
            }
            if let Some(at) = taken.and_then(|t| u64::try_from(t).ok())
                && let Ok(f) = File::options().write(true).open(&h.at)
            {
                let at = std::time::UNIX_EPOCH + std::time::Duration::from_secs(at);
                // (a disk that keeps no dates keeps the file all the same)
                let _ = f.set_times(std::fs::FileTimes::new().set_modified(at));
            }
            std::fs::rename(&h.at, &to).map_err(|e| cannot_write(&e))?;
            line.files.push(kept);
        }
        if before.is_some() {
            self.beside(&self.path(&line.files[0]), &line.note)?;
        }
        self.write(line)?;
        Ok(bytes)
    }

    fn beside(&self, picture: &Path, note: &Note) -> Result<(), Trouble> {
        // (archived is only on the list: a file that says nothing isn't written)
        if note.is_empty()
            || *note
                == (Note {
                    archived: true,
                    ..Note::default()
                })
        {
            return Ok(());
        }
        let mut name = picture.as_os_str().to_owned();
        name.push(".xmp");
        let to = PathBuf::from(name);
        let part = self.root.join(".coming-xmp.part");
        std::fs::write(&part, note.packet())
            .and_then(|()| std::fs::rename(&part, &to))
            .map_err(|e| cannot_write(&e))
    }

    /// A name none of its files share with another picture's: `IMG_0001`, else `IMG_0001 (2)`.
    fn stem(&self, t: &Thing, month: Option<(i64, i64)>, parts: &[(Role, &str, &str)]) -> String {
        let first = safe_name(parts.first().map_or("", |p| p.1));
        let stem = split(&first).0;
        let mut n = 1;
        loop {
            let name = if n == 1 {
                stem.to_string()
            } else {
                format!("{stem} ({n})")
            };
            let free = parts.iter().all(|(role, file, sha)| {
                self.may(
                    &format!("{}/{}", place(t, *role, month), named(&name, file)),
                    sha,
                )
            });
            if free {
                return name;
            }
            n += 1;
        }
    }

    /// Whether a file may go to `rel`: nothing's there, or itself, from a run that was cut off before it was listed.
    fn may(&self, rel: &str, sha: &str) -> bool {
        let to = self.path(&Kept {
            path: rel.into(),
            ..Kept::default()
        });
        !to.exists()
            || (!self.paths.contains_key(rel) && sums(&to, false).is_ok_and(|(s, _, _)| s == sha))
    }
}

/// What makes two pictures one: the same bytes, both in sight, both hidden or both deleted. (One in sight is never left
/// to a copy that isn't.)
fn alike(path: &str, sha: &str) -> String {
    let apart = path
        .split('/')
        .next()
        .filter(|d| ["Hidden", "Recently deleted"].contains(d))
        .unwrap_or_default();
    format!("{apart}/{sha}")
}

/// A file that's here already, given to a thing of its own.
struct Again<'a>(&'a Path);

impl Fetch for Again<'_> {
    fn fetch(
        &mut self,
        _: &Part,
        to: &Path,
        _: &mut dyn FnMut(u64) -> bool,
    ) -> Result<(), Trouble> {
        std::fs::rename(self.0, to).map_err(|e| cannot_write(&e))
    }
}

fn named(stem: &str, file: &str) -> String {
    let safe = safe_name(file);
    match safe.rsplit_once('.') {
        Some((_, ext)) => format!("{stem}.{ext}"),
        None => stem.to_string(),
    }
}

/// The folder a file goes to.
fn place(t: &Thing, role: Role, month: Option<(i64, i64)>) -> String {
    let mut out = Vec::new();
    if t.deleted {
        out.push("Recently deleted".to_string());
    } else if t.hidden {
        out.push("Hidden".into());
    }
    if t.other {
        out.push("Other files".into());
        return out.join("/");
    }
    match role {
        Role::Main => {}
        Role::Live => out.push("Live Photo videos".into()),
        Role::Before => out.push("Before editing".into()),
        Role::Raw => out.push("RAW".into()),
    }
    match month {
        Some((y, m)) => {
            out.push(format!("{y:04}"));
            out.push(format!("{y:04}-{m:02}"));
        }
        None => out.push("No date".into()),
    }
    out.join("/")
}

/// When it was taken, and what goes in the `.xmp`: only what the file doesn't say itself. Apple's date is written
/// when the file has none, or a different day's (a scan the person dated by hand).
fn note_of(t: &Thing, own: &when::Own) -> (Option<i64>, Option<(i64, i64)>, Note) {
    let same = matches!((t.taken, own.taken), (Some(a), Some(b)) if (a - b).abs() <= NEAR);
    let taken = if same {
        own.taken
    } else {
        t.taken.or(own.taken)
    };
    // (the month where it was taken, which its own file knows best)
    let month = own
        .month
        .filter(|_| same || t.taken.is_none())
        .or(taken.map(when::month));
    (
        taken,
        month,
        Note {
            taken: t.taken.filter(|_| !same).map(when::iso),
            favourite: t.favourite,
            albums: t.albums.clone(),
            gps: t.gps.filter(|_| !own.gps),
            description: t.description.clone(),
            people: t.people.clone(),
            archived: t.archived,
        },
    )
}

/// A file's SHA-256 and size, and the checksum Apple would list for it.
fn sums(path: &Path, apple: bool) -> std::io::Result<(String, u64, Option<[u8; 20]>)> {
    let mut f = File::open(path)?;
    let mut sha = Sha256::new();
    // Apple's: SHA-1 of these words and then the file. Not documented; people worked it out. It is only ever used to
    // say that a file is what Apple listed, never that it isn't.
    let mut own = apple
        .then(|| Sha1::new_with_prefix(b"com.apple.XattrObjectSalt\0com.apple.DataObjectSalt\0"));
    let mut buf = vec![0; 256 * 1024];
    let mut size = 0;
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        size += n as u64;
        sha.update(&buf[..n]);
        if let Some(o) = &mut own {
            o.update(&buf[..n]);
        }
    }
    let hex = sha
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    Ok((hex, size, own.map(|o| o.finalize().into())))
}

/// Apple writes a checksum as base64 of one byte (the kind) and the 20 of the SHA-1.
fn same_sum(listed: &str, sha1: &[u8; 20]) -> bool {
    base64::engine::general_purpose::STANDARD
        .decode(listed.trim())
        .is_ok_and(|b| b.len() == 21 && b[1..] == sha1[..])
}
