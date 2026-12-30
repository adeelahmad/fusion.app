//! What's sent to Fusion from other apps (ADR-152): files, folders, links and words, from a right-click, a Share menu,
//! the command line or a web page.
//!
//! There's one way in, and it's a folder: `<home>/sent`. Each thing sent is a folder of its own in it, with
//! `what.json` ([`Sent`]) and copies of the files (`files/`). It's written under a hidden name and renamed when it's
//! whole, so whoever sends never has to reach Fusion, and never waits for it: Fusion takes in what it finds, now if
//! it's open, else when it opens.
//!
//! What's sent is copied, never moved or changed. (On a Mac's own disk a copy takes no room until one of the two
//! changes: APFS clones it.) Links to elsewhere (symbolic links), hidden files and programs are left out.
//!
//! ```
//! use fusion_send::{Outbox, Sent, With};
//!
//! let home = std::env::temp_dir().join(format!("fusion-send-doc-{}", std::process::id()));
//! let outbox = Outbox::of(&home);
//! let id = outbox.send(Sent {
//!     url: "https://example.org/kitchen".into(),
//!     with: With { tags: vec!["house".into()], ..With::default() },
//!     ..Sent::from("cli")
//! }, &[]).unwrap();
//! assert_eq!(outbox.get(&id).unwrap().with.tags, ["house"]);
//! std::fs::remove_dir_all(&home).unwrap();
//! ```

use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

/// The folder in Fusion's home.
pub const DIR: &str = "sent";
/// Each sent thing's own words.
const WHAT: &str = "what.json";
/// Its copies.
const FILES: &str = "files";
/// The people, tags and collections last known, for a Share window that opens while Fusion is closed.
pub const CHOICES: &str = "choices.json";
/// The longest words that are taken (a book is a file).
pub const MOST_TEXT: usize = 4 * 1024 * 1024;

/// Folders that are really programs or another app's library: not something to copy piece by piece.
const NOT_FOLDERS: [&str; 14] = [
    "app",
    "appex",
    "bundle",
    "framework",
    "kext",
    "plugin",
    "photoslibrary",
    "musiclibrary",
    "tvlibrary",
    "aplibrary",
    "fcpbundle",
    "imovielibrary",
    "vmwarevm",
    "pvm",
];

/// What goes with something sent, in the order it's asked. All of it may be empty; a name that's new is made.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct With {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub note: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub people: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub collection: String,
}

impl With {
    pub fn is_empty(&self) -> bool {
        self.clean() == With::default()
    }

    /// Without spaces around, empty names or the same name twice.
    pub fn clean(&self) -> With {
        let names = |v: &[String]| {
            let mut out: Vec<String> = Vec::new();
            for n in v {
                let n = n.split_whitespace().collect::<Vec<_>>().join(" ");
                if !n.is_empty()
                    && !out
                        .iter()
                        .any(|o: &String| o.to_lowercase() == n.to_lowercase())
                {
                    out.push(n);
                }
            }
            out
        };
        With {
            note: self.note.trim().to_string(),
            people: names(&self.people),
            tags: names(&self.tags),
            collection: self
                .collection
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" "),
        }
    }
}

/// Where something sent has got to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    /// Kept, and not taken in yet.
    #[default]
    Waiting,
    /// Its files are in the library's folder, and being read.
    Reading,
    /// All of it is in the library.
    Done,
    /// It wasn't taken in ([`Sent::error`] says why).
    Failed,
}

/// One file or folder that was sent.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Item {
    /// Its name in `files/`, which is its own.
    pub name: String,
    /// Where it was.
    pub from: PathBuf,
    #[serde(default)]
    pub folder: bool,
}

/// One file once it's taken in.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Went {
    /// Where Fusion keeps it (or where it already was).
    pub path: PathBuf,
    /// The library's name for it (`m12`, `x34`); empty until it has one.
    #[serde(default, rename = "ref", skip_serializing_if = "String::is_empty")]
    pub reference: String,
    /// Its people and tags are on it (a recording's come before it has been listened to).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub marked: bool,
    /// Everything sent with it is on it.
    #[serde(default)]
    pub told: bool,
}

/// Something sent: `what.json`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Sent {
    /// The version of this file.
    pub v: u32,
    /// Its folder's name.
    pub id: String,
    /// When, in seconds since 1970.
    pub at: f64,
    /// Which door it came through: `finder`, `share`, `cli`, `web`, …
    pub by: String,
    pub files: Vec<Item>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub url: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub text: String,
    /// The page's or the message's title, when the app that sent it knew one.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub title: String,
    #[serde(flatten)]
    pub with: With,
    /// The sender is still writing what goes with it: it isn't taken in before that's done.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub hold: bool,
    pub state: State,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub error: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub went: Vec<Went>,
}

impl Sent {
    /// Something sent through `by`, now, with nothing in it yet.
    pub fn from(by: &str) -> Sent {
        Sent {
            v: 1,
            by: by.into(),
            at: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0.0, |d| d.as_secs_f64()),
            ..Sent::default()
        }
    }

    /// What to call it in a list: its file's name, the page's title, the link, or the first words.
    pub fn name(&self) -> String {
        if let Some(f) = self.files.first() {
            return match self.files.len() {
                1 => f.name.clone(),
                n => format!("{} and {} more", f.name, n - 1),
            };
        }
        if !self.title.trim().is_empty() {
            return self.title.trim().to_string();
        }
        if !self.url.is_empty() {
            return self.url.clone();
        }
        first_words(&self.text)
    }
}

/// The first line's first words, to name some text with.
pub fn first_words(text: &str) -> String {
    let line = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or_default();
    let mut out = String::new();
    for w in line.split_whitespace() {
        if !out.is_empty() && out.chars().count() + w.chars().count() > 60 {
            break;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(w);
    }
    let out: String = out.chars().take(80).collect();
    if out.is_empty() {
        "Text".into()
    } else {
        out
    }
}

/// The people, tags and collections there are, the last used first.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Choices {
    pub people: Vec<String>,
    pub tags: Vec<String>,
    pub collections: Vec<String>,
}

/// `<home>/sent`.
#[derive(Clone, Debug)]
pub struct Outbox {
    dir: PathBuf,
}

impl Outbox {
    /// The one of this home (the namespace in use's).
    pub fn of(home: &Path) -> Outbox {
        Outbox {
            dir: home.join(DIR),
        }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Puts something in, copying `files`: its id. An error says what wasn't sent and why, for a person to read; then
    /// nothing was.
    pub fn send(&self, mut what: Sent, files: &[PathBuf]) -> Result<String, String> {
        what.v = 1;
        what.with = what.with.clean();
        what.url = what.url.trim().to_string();
        if files.is_empty() && what.url.is_empty() && what.text.trim().is_empty() {
            return Err("There was nothing to send.".into());
        }
        if what.text.len() > MOST_TEXT {
            return Err(
                "That text is too long to send. Save it as a file, then send the file.".into(),
            );
        }
        for f in files {
            sendable(f)?;
        }
        what.id = new_id();
        let whole = self.dir.join(&what.id);
        let part = self.dir.join(format!(".{}", what.id));
        let put = || -> Result<(), String> {
            private_dir(&self.dir).map_err(|e| room(&e, "Fusion's folder"))?;
            private_dir(&part).map_err(|e| room(&e, "Fusion's folder"))?;
            if !files.is_empty() {
                let to = part.join(FILES);
                std::fs::create_dir_all(&to).map_err(|e| room(&e, "Fusion's folder"))?;
                for f in files {
                    let name = free_name(&to, &name_of(f));
                    let folder = f.is_dir();
                    copy(f, &to.join(&name)).map_err(|e| room(&e, &name_of(f)))?;
                    what.files.push(Item {
                        name,
                        from: std::path::absolute(f).unwrap_or_else(|_| f.clone()),
                        folder,
                    });
                }
            }
            write_whole(&part.join(WHAT), &what).map_err(|e| room(&e, "Fusion's folder"))?;
            std::fs::rename(&part, &whole).map_err(|e| room(&e, "Fusion's folder"))
        };
        let mut put = put;
        if let Err(e) = put() {
            let _ = std::fs::remove_dir_all(&part);
            return Err(e);
        }
        Ok(what.id)
    }

    /// Puts in a file that's made here and is nowhere on disk yet (a page saved in a browser): its id.
    pub fn send_made(&self, mut what: Sent, name: &str, bytes: &[u8]) -> Result<String, String> {
        what.v = 1;
        what.with = what.with.clean();
        what.id = new_id();
        let whole = self.dir.join(&what.id);
        let part = self.dir.join(format!(".{}", what.id));
        let name = Path::new(name)
            .file_name()
            .map_or("File".into(), |n| n.to_string_lossy().into_owned());
        what.files = vec![Item {
            from: whole.join(FILES).join(&name),
            name,
            folder: false,
        }];
        private_dir(&self.dir)
            .and_then(|()| private_dir(&part))
            .and_then(|()| std::fs::create_dir_all(part.join(FILES)))
            .and_then(|()| std::fs::write(part.join(FILES).join(&what.files[0].name), bytes))
            .and_then(|()| write_whole(&part.join(WHAT), &what))
            .and_then(|()| std::fs::rename(&part, &whole))
            .map_err(|e| {
                let _ = std::fs::remove_dir_all(&part);
                room(&e, "Fusion's folder")
            })?;
        Ok(what.id)
    }

    /// Says what goes with a file that's in Fusion's folder already (a phone sent it there): it's put on once the
    /// library has the file.
    pub fn kept(&self, mut what: Sent, at: &Path) -> Result<String, String> {
        what.v = 1;
        what.id = new_id();
        what.with = what.with.clean();
        what.files = vec![Item {
            name: name_of(at),
            from: at.to_path_buf(),
            folder: false,
        }];
        what.went = vec![Went {
            path: at.to_path_buf(),
            ..Went::default()
        }];
        what.state = State::Reading;
        let part = self.dir.join(format!(".{}", what.id));
        private_dir(&self.dir)
            .and_then(|()| private_dir(&part))
            .and_then(|()| write_whole(&part.join(WHAT), &what))
            .and_then(|()| std::fs::rename(&part, self.dir.join(&what.id)))
            .map_err(|e| {
                let _ = std::fs::remove_dir_all(&part);
                room(&e, "Fusion's folder")
            })?;
        Ok(what.id)
    }

    /// Everything here, the newest first.
    pub fn list(&self) -> Vec<Sent> {
        let mut out: Vec<Sent> = std::fs::read_dir(&self.dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| self.get(&e.file_name().to_string_lossy()))
            .collect();
        out.sort_by(|a, b| b.id.cmp(&a.id));
        out
    }

    pub fn get(&self, id: &str) -> Option<Sent> {
        if !is_id(id) {
            return None;
        }
        let read = std::fs::read(self.dir.join(id).join(WHAT)).ok()?;
        let mut s: Sent = serde_json::from_slice(&read).ok()?;
        s.id = id.to_string();
        // (a name written by hand can't lead out of the folder)
        s.files.retain(|f| is_name(&f.name));
        Some(s)
    }

    /// Writes down what changed.
    pub fn put(&self, what: &Sent) -> io::Result<()> {
        if !is_id(&what.id) {
            return Err(io::Error::other("not something sent"));
        }
        write_whole(&self.dir.join(&what.id).join(WHAT), what)
    }

    /// A sent file's or folder's copy.
    pub fn copy_of(&self, what: &Sent, item: &Item) -> PathBuf {
        self.dir.join(&what.id).join(FILES).join(&item.name)
    }

    /// The copies, once they've been moved on (or aren't wanted).
    pub fn drop_files(&self, what: &Sent) {
        if is_id(&what.id) {
            let _ = std::fs::remove_dir_all(self.dir.join(&what.id).join(FILES));
        }
    }

    /// Takes one out, copies and all.
    pub fn remove(&self, id: &str) -> io::Result<()> {
        if !is_id(id) {
            return Err(io::Error::other("not something sent"));
        }
        std::fs::remove_dir_all(self.dir.join(id))
    }

    /// The people, tags and collections last written down here.
    pub fn choices(&self) -> Choices {
        std::fs::read(self.dir.join(CHOICES))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    pub fn put_choices(&self, c: &Choices) -> io::Result<()> {
        if self.choices() == *c {
            return Ok(());
        }
        private_dir(&self.dir)?;
        write_whole(&self.dir.join(CHOICES), c)
    }

    /// What a sender that stopped halfway left behind, once it's older than a day.
    pub fn sweep(&self) {
        for e in std::fs::read_dir(&self.dir).into_iter().flatten().flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let old = e
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|m| m.elapsed().ok())
                .is_some_and(|d| d.as_secs() > 86_400);
            if old && name.strip_prefix('.').is_some_and(is_id) {
                let _ = std::fs::remove_dir_all(e.path());
            }
        }
    }
}

/// Whether this can be sent, else why not.
pub fn sendable(path: &Path) -> Result<(), String> {
    let name = name_of(path);
    let m = std::fs::metadata(path).map_err(|e| match e.kind() {
        io::ErrorKind::NotFound => format!("{name} isn't there."),
        _ => room(&e, &name),
    })?;
    if m.is_dir() {
        let ext = path
            .extension()
            .map(|e| e.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        if NOT_FOLDERS.contains(&ext.as_str()) {
            return Err(format!(
                "{name} is an app or another app's library, so it wasn't sent. Send the files you want from it."
            ));
        }
        if path.file_name().is_none() {
            return Err("That's a whole disk. Send the folders you want from it.".into());
        }
        return Ok(());
    }
    if !m.is_file() {
        return Err(format!("{name} isn't a file or a folder."));
    }
    Ok(())
}

/// Whether a name in a sent folder is left out: hidden, or a mark another system leaves.
fn left_out(name: &str) -> bool {
    name.starts_with('.')
        || matches!(
            name.to_lowercase().as_str(),
            "thumbs.db" | "desktop.ini" | "icon\r"
        )
}

/// Every file in a folder, without links, hidden files and programs.
pub fn files_in(dir: &Path) -> io::Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    let mut to_do = vec![dir.to_path_buf()];
    while let Some(d) = to_do.pop() {
        for e in std::fs::read_dir(&d)? {
            let e = e?;
            let name = e.file_name().to_string_lossy().into_owned();
            let kind = e.file_type()?;
            if left_out(&name) || kind.is_symlink() {
                continue;
            }
            if kind.is_dir() {
                if sendable(&e.path()).is_ok() {
                    to_do.push(e.path());
                }
            } else if kind.is_file() {
                out.push(e.path());
            }
        }
    }
    out.sort();
    Ok(out)
}

fn copy(from: &Path, to: &Path) -> io::Result<()> {
    if from.is_dir() {
        std::fs::create_dir_all(to)?;
        for f in files_in(from)? {
            let Ok(rest) = f.strip_prefix(from) else {
                continue;
            };
            let there = to.join(rest);
            if let Some(d) = there.parent() {
                std::fs::create_dir_all(d)?;
            }
            copy_file(&f, &there)?;
        }
        return Ok(());
    }
    copy_file(from, to)
}

fn copy_file(from: &Path, to: &Path) -> io::Result<()> {
    // (a clone on a Mac's own disk, and on Linux where the file system can)
    std::fs::copy(from, to)?;
    let written = std::fs::metadata(from).and_then(|m| m.modified()).ok();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(to, std::fs::Permissions::from_mode(0o600))?;
    }
    #[cfg(not(unix))]
    {
        let mut p = std::fs::metadata(to)?.permissions();
        if p.readonly() {
            #[expect(
                clippy::permissions_set_readonly_false,
                reason = "this is Windows, where it only takes the read-only mark off the copy"
            )]
            p.set_readonly(false);
            std::fs::set_permissions(to, p)?;
        }
    }
    if let Some(w) = written {
        // (a file system without dates keeps the file all the same)
        let _ = std::fs::File::options()
            .write(true)
            .open(to)
            .and_then(|f| f.set_times(std::fs::FileTimes::new().set_modified(w)));
    }
    Ok(())
}

fn name_of(path: &Path) -> String {
    let named = path
        .components()
        .next_back()
        .and_then(|c| match c {
            Component::Normal(n) => Some(n.to_string_lossy().into_owned()),
            // `.` and `..`: the folder's own name
            _ => path
                .canonicalize()
                .ok()?
                .file_name()
                .map(|n| n.to_string_lossy().into_owned()),
        })
        .unwrap_or_else(|| path.to_string_lossy().into_owned());
    let safe: String = named
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    // (never hidden, so that what's sent on purpose is seen)
    let safe = safe.trim_start_matches('.').trim().to_string();
    if safe.is_empty() {
        "File".into()
    } else {
        safe
    }
}

/// The name, or `name 2.pdf` when another file sent with it has that one.
fn free_name(dir: &Path, name: &str) -> String {
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s, format!(".{e}")),
        _ => (name, String::new()),
    };
    let mut out = name.to_string();
    let mut n = 1;
    while dir.join(&out).exists() {
        n += 1;
        out = format!("{stem} {n}{ext}");
    }
    out
}

fn is_name(n: &str) -> bool {
    !n.is_empty() && n != "." && n != ".." && !n.contains(['/', '\\', '\0'])
}

/// `0019b60e2f3a1-4d2-0`: when (so names sort by it), who, which.
fn new_id() -> String {
    static N: AtomicU64 = AtomicU64::new(0);
    let ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    format!(
        "{ms:013x}-{:x}-{:x}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    )
}

fn is_id(id: &str) -> bool {
    id.len() >= 17
        && id.len() <= 64
        && id.contains('-')
        && id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b) || b == b'-')
}

fn private_dir(dir: &Path) -> io::Result<()> {
    std::fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

fn write_whole<T: Serialize>(path: &Path, v: &T) -> io::Result<()> {
    let part = path.with_extension(format!("{}.part", std::process::id()));
    let mut f = std::fs::File::create(&part)?;
    f.write_all(&serde_json::to_vec_pretty(v)?)?;
    f.sync_all()?;
    drop(f);
    std::fs::rename(&part, path)
}

/// An error a person can do something about.
fn room(e: &io::Error, what: &str) -> String {
    match e.kind() {
        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => {
            "There isn't enough room on the disk, so nothing was sent. Free some space, then send it again."
                .into()
        }
        io::ErrorKind::PermissionDenied => format!(
            "Fusion isn't allowed to read or write {what}, so nothing was sent. Allow it in your system's privacy settings, \
             or copy the file somewhere else first."
        ),
        _ => format!("{what} couldn't be copied, so nothing was sent: {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn home(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("fusion-send-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn files_and_folders_go_in_whole_and_stay_where_they_were() {
        let h = home("files");
        let docs = h.join("docs");
        std::fs::create_dir_all(docs.join("inner/deep")).unwrap();
        std::fs::create_dir_all(docs.join("Tool.app/Contents")).unwrap();
        std::fs::write(docs.join("lease.txt"), "one").unwrap();
        std::fs::write(docs.join("inner/deep/plan.txt"), "two").unwrap();
        std::fs::write(docs.join(".DS_Store"), "x").unwrap();
        std::fs::write(docs.join("Tool.app/Contents/run"), "x").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(h.join("docs/lease.txt"), docs.join("link.txt")).unwrap();
        let old = UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
        std::fs::File::options()
            .write(true)
            .open(docs.join("lease.txt"))
            .unwrap()
            .set_modified(old)
            .unwrap();

        let out = Outbox::of(&h.join("home"));
        let id = out
            .send(
                Sent::from("cli"),
                &[docs.join("lease.txt"), docs.clone(), docs.join("lease.txt")],
            )
            .unwrap();
        let s = out.get(&id).unwrap();
        assert_eq!(s.name(), "lease.txt and 2 more");
        assert_eq!(
            s.files.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(),
            ["lease.txt", "docs", "lease 2.txt"]
        );
        let copy = out.copy_of(&s, &s.files[0]);
        assert_eq!(std::fs::read(&copy).unwrap(), b"one");
        assert_eq!(
            std::fs::metadata(&copy).unwrap().modified().unwrap(),
            old,
            "its own date"
        );
        let tree = out.copy_of(&s, &s.files[1]);
        let names: Vec<_> = files_in(&tree)
            .unwrap()
            .iter()
            .map(|p| p.strip_prefix(&tree).unwrap().to_path_buf())
            .collect();
        assert_eq!(
            names,
            [Path::new("inner/deep/plan.txt"), Path::new("lease.txt")],
            "no links, hidden files or programs"
        );
        assert_eq!(std::fs::read(docs.join("lease.txt")).unwrap(), b"one");
        assert_eq!(
            std::fs::read_dir(out.dir()).unwrap().count(),
            1,
            "nothing half done"
        );

        out.drop_files(&s);
        assert!(!copy.exists() && out.get(&id).is_some());
        out.remove(&id).unwrap();
        assert!(out.list().is_empty());
        std::fs::remove_dir_all(&h).unwrap();
    }

    #[test]
    fn what_goes_with_a_file_that_is_here_already() {
        let h = home("kept");
        let out = Outbox::of(&h);
        let at = h.join("added/photo.jpg");
        let with = With {
            tags: vec!["trip".into()],
            ..With::default()
        };
        let id = out
            .kept(
                Sent {
                    with,
                    ..Sent::from("phone")
                },
                &at,
            )
            .unwrap();
        let s = out.get(&id).unwrap();
        assert_eq!((s.state, s.name().as_str()), (State::Reading, "photo.jpg"));
        assert_eq!((s.went[0].path.as_path(), s.went[0].told), (&*at, false));
        assert_eq!(s.with.tags, ["trip"]);
        std::fs::remove_dir_all(&h).unwrap();
    }

    #[test]
    fn what_cant_be_sent_says_why_and_leaves_nothing() {
        let h = home("cant");
        let out = Outbox::of(&h);
        std::fs::create_dir_all(h.join("Photos.photoslibrary")).unwrap();
        std::fs::write(h.join("a.txt"), "a").unwrap();
        for (files, why) in [
            (vec![], "nothing to send"),
            (vec![h.join("gone.txt")], "gone.txt isn't there"),
            (
                vec![h.join("a.txt"), h.join("Photos.photoslibrary")],
                "another app's library",
            ),
        ] {
            let e = out.send(Sent::from("cli"), &files).unwrap_err();
            assert!(e.contains(why), "{e}");
        }
        assert!(out.list().is_empty() && !out.dir().exists());
        std::fs::remove_dir_all(&h).unwrap();
    }

    #[test]
    fn an_id_or_a_name_never_leads_out_of_the_folder() {
        let h = home("ids");
        let out = Outbox::of(&h);
        for id in ["", "..", "../../x", ".0019b60e2f3a1-1-1", "choices.json"] {
            assert!(out.get(id).is_none() && out.remove(id).is_err(), "{id}");
        }
        let id = out
            .send(
                Sent {
                    text: "Hello there".into(),
                    ..Sent::from("share")
                },
                &[],
            )
            .unwrap();
        let mut s = out.get(&id).unwrap();
        s.files.push(Item {
            name: "../../web.token".into(),
            ..Item::default()
        });
        out.put(&s).unwrap();
        assert!(out.get(&id).unwrap().files.is_empty());
        std::fs::remove_dir_all(&h).unwrap();
    }

    #[test]
    fn names_are_clean_and_said_once() {
        let w = With {
            note: "  Call back \n".into(),
            people: vec![" Ayesha  Khan ".into(), "ayesha khan".into(), "".into()],
            tags: vec!["house".into()],
            collection: " The  move ".into(),
        }
        .clean();
        assert_eq!(
            (w.note.as_str(), w.collection.as_str()),
            ("Call back", "The move")
        );
        assert_eq!(w.people, ["Ayesha Khan"]);
        assert!(With {
            people: vec![" ".into()],
            ..With::default()
        }
        .is_empty());
        assert_eq!(
            first_words("\n  Bring the red folder on Monday\nand"),
            "Bring the red folder on Monday"
        );
        assert_eq!(first_words(" "), "Text");
    }

    #[test]
    fn choices_are_kept_for_when_fusion_is_closed() {
        let h = home("choices");
        let out = Outbox::of(&h);
        assert_eq!(out.choices(), Choices::default());
        let c = Choices {
            people: vec!["Ayesha".into()],
            ..Choices::default()
        };
        out.put_choices(&c).unwrap();
        assert_eq!(out.choices(), c);
        assert!(out.list().is_empty());
        std::fs::remove_dir_all(&h).unwrap();
    }
}
