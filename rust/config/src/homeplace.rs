//! Where the home really is (ADR-188). The home keeps its address for good (`~/.config/fusion`, `~/.config/pytts`, or what
//! FUSION_HOME says): every path in the databases, the names of the keys in the Keychain, the services and the backups go
//! by it. When the person moves it, a link takes its place there and points to the folder it's in now.
//!
//! - Beside the address, `<address>.place.json`: the folder the home is in ([`Place`]). It's there only for a home that
//!   was moved, and it's what tells a drive that isn't connected from a home that was never made.
//! - In the home, `place.json` ([`MARK`]): the same `id`, so that another folder in its place (an empty mount point, another
//!   drive with the same name, an older copy) is never taken for it.
//! - [`look`] says how it is; [`settle`] finishes or undoes a switch that was cut short; [`back`] turns a path that was
//!   followed through the link back into the one the databases have.
//!
//! The move itself is `fusion_stores::home_move`.

use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::OnceLock;

use serde_json::{Value, json};

use crate::Env;

/// Which home this is, in a home that was moved.
pub const MARK: &str = "place.json";
/// Where the home went, in a copy it left behind.
pub const LEFT: &str = "moved-to.json";
/// How far a move is, in the home.
pub const MOVING: &str = "moving.json";
/// The end of the name of the lock held while the last of a move is done.
const LOCK: &str = ".move-lock";

/// Where a home is, as it's written beside its address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    pub id: String,
    /// The folder it's in.
    pub to: PathBuf,
    /// The folder it was in before the last switch (the address: it was a folder there).
    pub from: PathBuf,
    /// The `id` the home had in `from` (none: it had never been moved).
    pub from_id: Option<String>,
    /// What the folder at the address is renamed to when the link takes its place; none: it goes to `to` itself (the same
    /// disk), or there's no folder at the address.
    pub kept: Option<PathBuf>,
    /// The switch is done.
    pub done: bool,
}

/// How a home is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    /// At its address (or not made yet).
    Here,
    /// In another folder, which is there.
    Moved(Place),
    /// In a folder that isn't there now: a drive that isn't connected, most often.
    Missing { to: PathBuf },
}

fn beside(address: &Path, end: &str) -> PathBuf {
    let mut name = address.file_name().unwrap_or_default().to_os_string();
    name.push(end);
    address.with_file_name(name)
}

/// The file that says where the home of an address is.
pub fn place_file(address: &Path) -> PathBuf {
    beside(address, ".place.json")
}

/// The lock held while the last of a move is done.
pub fn lock_file(address: &Path) -> PathBuf {
    beside(address, LOCK)
}

fn is_link(p: &Path) -> bool {
    std::fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink())
}

fn made_absolute(link: &Path, to: PathBuf) -> PathBuf {
    if to.is_absolute() {
        return to;
    }
    let mut at = link.parent().map(Path::to_path_buf).unwrap_or_default();
    for c in to.components() {
        match c {
            Component::ParentDir => {
                at.pop();
            }
            Component::CurDir => {}
            c => at.push(c),
        }
    }
    at
}

/// A home's address: its own path with the folders above it followed. Links the person made to it are followed too, up to
/// the first that Fusion made.
pub fn address(home: &Path) -> PathBuf {
    let mut at = home.to_path_buf();
    for _ in 0..32 {
        if let (Some(up), Some(name)) = (at.parent(), at.file_name())
            && let Ok(up) = plain(up)
        {
            at = up.join(name);
        }
        if place_file(&at).exists() || !is_link(&at) {
            return at;
        }
        match std::fs::read_link(&at) {
            Ok(to) => at = made_absolute(&at, to),
            Err(_) => return at,
        }
    }
    at
}

/// `canonicalize`, without the `\\?\` Windows puts first.
fn plain(p: &Path) -> io::Result<PathBuf> {
    let real = std::fs::canonicalize(p)?;
    #[cfg(windows)]
    let real = crate::win::plain(&real);
    Ok(real)
}

/// A JSON file; none when there isn't one. Written by [`write`], so it's whole or it isn't there.
pub fn read(path: &Path) -> io::Result<Option<Value>> {
    match std::fs::read(path) {
        Ok(b) => serde_json::from_slice(&b)
            .map(Some)
            .map_err(|e| io::Error::other(format!("{} can't be read: {e}", path.display()))),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// A JSON file written whole: beside it first, on the disk, then in place.
pub fn write(path: &Path, v: &Value) -> io::Result<()> {
    let part = beside(path, ".part");
    {
        let mut f = std::fs::File::create(&part)?;
        io::Write::write_all(&mut f, v.to_string().as_bytes())?;
        f.sync_all()?;
    }
    std::fs::rename(&part, path)?;
    sync_folder(path.parent());
    Ok(())
}

/// The names in a folder on the disk too (nothing where a system has no such thing).
pub fn sync_folder(dir: Option<&Path>) {
    #[cfg(unix)]
    if let Some(d) = dir.and_then(|d| std::fs::File::open(d).ok()) {
        let _ = d.sync_all();
    }
    #[cfg(not(unix))]
    let _ = dir;
}

impl Place {
    pub fn load(address: &Path) -> io::Result<Option<Place>> {
        let Some(v) = read(&place_file(address))? else {
            return Ok(None);
        };
        let path = |k: &str| v[k].as_str().filter(|s| !s.is_empty()).map(PathBuf::from);
        let (Some(id), Some(to)) = (v["id"].as_str(), path("to")) else {
            return Err(io::Error::other(format!(
                "{} doesn't say where Fusion's folder is",
                place_file(address).display()
            )));
        };
        Ok(Some(Place {
            id: id.into(),
            to,
            from: path("from").unwrap_or_else(|| address.to_path_buf()),
            from_id: v["from_id"].as_str().map(str::to_string),
            kept: path("kept"),
            done: v["done"].as_bool().unwrap_or(false),
        }))
    }

    pub fn save(&self, address: &Path) -> io::Result<()> {
        write(
            &place_file(address),
            &json!({
                "format": 1,
                "id": self.id,
                "to": self.to.to_string_lossy(),
                "from": self.from.to_string_lossy(),
                "from_id": self.from_id,
                "kept": self.kept.as_ref().map(|k| k.to_string_lossy()),
                "done": self.done,
            }),
        )
    }
}

/// Which home a folder is (none: it isn't one that was moved, or it isn't there).
pub fn id_of(home: &Path) -> Option<String> {
    let v = read(&home.join(MARK)).ok()??;
    v["id"].as_str().map(str::to_string)
}

/// The first folder of a path where drives are put, when that's where the path goes: `/Volumes/Work`, `/media/me/Work`.
fn drive_of(p: &Path) -> Option<PathBuf> {
    let parts: Vec<_> = p.components().collect();
    for (under, deep) in [
        ("/Volumes", 1),
        ("/run/media", 2),
        ("/media", 2),
        ("/mnt", 1),
    ] {
        let n = Path::new(under).components().count();
        if p.starts_with(under) && parts.len() >= n + deep {
            return Some(parts[..n + deep].iter().collect());
        }
    }
    #[cfg(windows)]
    if let Some(Component::Prefix(d)) = parts.first() {
        let mut root = PathBuf::from(d.as_os_str());
        root.push("\\");
        return Some(root);
    }
    None
}

/// What to call the place a folder is in, for people: `the drive “Work”`, or the folder.
pub fn called(to: &Path) -> String {
    match drive_of(to) {
        Some(d) if !cfg!(windows) => {
            let name = d.file_name().unwrap_or_default().to_string_lossy();
            format!("the drive “{name}”")
        }
        Some(d) => format!("the drive {}", d.display()),
        None => format!("the folder {}", to.display()),
    }
}

/// How the home is. Nothing is changed.
pub fn look(home: &Path) -> io::Result<State> {
    let at = address(home);
    if let Some(p) = Place::load(&at)? {
        let there = id_of(&p.to).is_some_and(|id| id == p.id);
        return Ok(if there && is_link(&at) {
            State::Moved(p)
        } else if at.is_dir() && !is_link(&at) && !p.done {
            // (a switch that hadn't begun: `settle` puts it right)
            State::Here
        } else {
            State::Missing { to: p.to }
        });
    }
    if is_link(&at) || is_link(home) && !home.is_dir() {
        // (a link the person made, to a folder that isn't there)
        return Ok(State::Missing { to: at });
    }
    if !at.exists()
        && let Some(d) = drive_of(&at)
        && !d.exists()
        && !cfg!(windows)
    {
        return Ok(State::Missing { to: at });
    }
    Ok(State::Here)
}

/// Whether there's a home at this path, there now or not: a new one must never be made in its place.
pub fn held(path: &Path) -> bool {
    is_link(path) || place_file(path).exists()
}

/// A link at `at` to the folder `to`, in place of a link that's there (never of a folder).
pub fn link(at: &Path, to: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        let part = beside(at, ".link");
        let _ = std::fs::remove_file(&part);
        std::os::unix::fs::symlink(to, &part)?;
        // (renaming a link over a folder fails, so a folder is never lost here)
        std::fs::rename(&part, at)?;
    }
    #[cfg(windows)]
    {
        unlink(at)?;
        if std::os::windows::fs::symlink_dir(to, at).is_err() {
            // (without the right to make links, a junction does the same for a folder)
            let made = std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(at)
                .arg(to)
                .output()?;
            if !made.status.success() {
                return Err(io::Error::other(format!(
                    "Windows couldn't make a link from {} to {}: {}",
                    at.display(),
                    to.display(),
                    String::from_utf8_lossy(&made.stderr).trim()
                )));
            }
        }
    }
    sync_folder(at.parent());
    Ok(())
}

/// Take a link away (nothing when there's none; a folder stays).
pub fn unlink(at: &Path) -> io::Result<()> {
    if !is_link(at) {
        return Ok(());
    }
    #[cfg(unix)]
    std::fs::remove_file(at)?;
    #[cfg(windows)]
    std::fs::remove_dir(at)?;
    sync_folder(at.parent());
    Ok(())
}

/// Finish a switch that was cut short, or undo it when its folder isn't there. Nothing used either folder in between, so
/// both are the same home. Also after a drive came back under another name.
pub fn settle(home: &Path) -> io::Result<()> {
    let at = address(home);
    let Some(mut p) = Place::load(&at)? else {
        return Ok(());
    };
    let there = |f: &Path| id_of(f).is_some_and(|id| id == p.id);
    if p.done {
        if !there(&p.to)
            && let Some(found) = elsewhere(&p.to).into_iter().find(|f| there(f))
        {
            p.from = p.to.clone();
            p.to = found;
            p.save(&at)?;
            return link(&at, &p.to);
        }
        // (the link itself gone, by hand say: the folder is still known)
        if there(&p.to) && !at.exists() {
            link(&at, &p.to)?;
        }
        return Ok(());
    }
    if p.to == at {
        return arrive(&at, &p);
    }
    let folder = at.is_dir() && !is_link(&at);
    if let Some(kept) = &p.kept {
        // the copy is in `to`; the folder at the address steps aside for the link
        if there(&p.to) {
            if folder && let Err(e) = std::fs::rename(&at, kept) {
                // (it can't step aside: it stays the home, and the copy mustn't be taken for it later)
                forget(&at)?;
                return Err(e);
            }
            if let Err(e) = link(&at, &p.to) {
                if !at.exists() && kept.is_dir() {
                    std::fs::rename(kept, &at)?;
                    forget(&at)?;
                }
                return Err(e);
            }
        } else {
            if !folder && kept.is_dir() {
                unlink(&at)?;
                std::fs::rename(kept, &at)?;
            }
            return forget(&at);
        }
    } else if p.from == at {
        // the folder itself goes there (the same disk)
        if folder {
            if p.to.is_dir() {
                // (an empty folder the person chose: only an empty one can be removed)
                std::fs::remove_dir(&p.to)?;
            }
            if let Err(e) = std::fs::rename(&at, &p.to) {
                forget(&at)?;
                return Err(e);
            }
        }
        if let Err(e) = link(&at, &p.to) {
            if !at.exists() && there(&p.to) {
                std::fs::rename(&p.to, &at)?;
                forget(&at)?;
            }
            return Err(e);
        }
    } else if there(&p.to) {
        // from one folder to another: only the link changes
        link(&at, &p.to)?;
    } else {
        // back to where it was
        std::mem::swap(&mut p.to, &mut p.from);
        if let Some(id) = p.from_id.take() {
            p.id = id;
        }
        link(&at, &p.to)?;
        p.done = true;
        return p.save(&at);
    }
    p.done = true;
    p.save(&at)
}

/// The folder a home comes back through to its address.
pub fn arriving(address: &Path) -> PathBuf {
    beside(address, ".arriving")
}

/// Back to a folder at the address: from [`arriving`] (a copy), else the folder itself (the same disk).
fn arrive(at: &Path, p: &Place) -> io::Result<()> {
    let came = arriving(at);
    let whole = |f: &Path| id_of(f).is_some_and(|id| id == p.id);
    if !(at.is_dir() && !is_link(at)) {
        let source = if whole(&came) { came } else { p.from.clone() };
        if !whole(&source) {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("Fusion's folder isn't in {}", source.display()),
            ));
        }
        unlink(at)?;
        std::fs::rename(&source, at)?;
        sync_folder(at.parent());
    }
    // (the copy left on the drive isn't the home any more: `fusion_stores::home_move` writes that in it)
    forget(at)
}

/// The home is a folder at its address again: nothing says otherwise.
fn forget(at: &Path) -> io::Result<()> {
    for f in [place_file(at), at.join(MARK)] {
        match std::fs::remove_file(f) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
    }
    sync_folder(at.parent());
    Ok(())
}

/// Where the same folder would be when its drive is connected under another name.
fn elsewhere(to: &Path) -> Vec<PathBuf> {
    let Some(d) = drive_of(to) else {
        return Vec::new();
    };
    let Ok(rest) = to.strip_prefix(&d) else {
        return Vec::new();
    };
    #[cfg(windows)]
    let drives: Vec<PathBuf> = ('A'..='Z')
        .map(|c| PathBuf::from(format!("{c}:\\")))
        .filter(|r| r.exists())
        .collect();
    #[cfg(not(windows))]
    let drives: Vec<PathBuf> = d
        .parent()
        .and_then(|up| std::fs::read_dir(up).ok())
        .map(|l| l.flatten().map(|e| e.path()).collect())
        .unwrap_or_default();
    drives.into_iter().map(|r| r.join(rest)).collect()
}

/// The folder the home is in and its address, for a process that works in a home that was moved.
static MOVED: OnceLock<(PathBuf, PathBuf)> = OnceLock::new();

/// Remember where the home is, for [`back`]: once, before anything is opened.
pub fn remember(home: &Path) -> io::Result<()> {
    let at = address(home);
    if Place::load(&at)?.is_some()
        && let Ok(real) = plain(&at)
        && real != at
    {
        let _ = MOVED.set((real, at));
    }
    Ok(())
}

/// A path in the folder the home is in, as the path at the home's address that the databases have. Any other as it is.
pub fn back(real: PathBuf) -> PathBuf {
    match MOVED.get() {
        Some((folder, at)) => swapped(real, folder, at),
        None => real,
    }
}

fn swapped(real: PathBuf, folder: &Path, at: &Path) -> PathBuf {
    match real.strip_prefix(folder) {
        Ok(rest) if rest.as_os_str().is_empty() => at.to_path_buf(),
        Ok(rest) => at.join(rest),
        Err(_) => real,
    }
}

/// `canonicalize`, but a path in a home that was moved stays at the home's address: what a file is called in the databases.
pub fn real(p: &Path) -> io::Result<PathBuf> {
    std::fs::canonicalize(p).map(back)
}

/// What to say while the folder of the home isn't there.
pub fn missing(to: &Path) -> String {
    format!(
        "Fusion's folder isn't there: it's in {} ({}). Connect it and Fusion goes on by itself. Nothing was changed, and no \
         new folder was made. If it's somewhere else now, run: fusion home use FOLDER",
        called(to),
        to.display()
    )
}

/// The home the program works from (the top one), as a path.
pub fn home(env: &Env) -> PathBuf {
    PathBuf::from(crate::brand::root_home(env).to_string())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    type R = Result<(), Box<dyn std::error::Error>>;

    struct At(PathBuf);

    impl At {
        fn new(name: &str) -> io::Result<At> {
            let d =
                std::env::temp_dir().join(format!("fusion-place-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            std::fs::create_dir_all(d.join("drive"))?;
            std::fs::create_dir_all(d.join("config/home"))?;
            std::fs::write(d.join("config/home/notes"), "mine")?;
            Ok(At(std::fs::canonicalize(d)?))
        }
        fn home(&self) -> PathBuf {
            self.0.join("config/home")
        }
        fn drive(&self) -> PathBuf {
            self.0.join("drive/Fusion")
        }
        /// A checked copy on the drive, and the switch written down.
        fn copied(&self) -> io::Result<Place> {
            std::fs::create_dir_all(self.drive())?;
            std::fs::write(self.drive().join("notes"), "mine")?;
            write(&self.drive().join(MARK), &json!({"id": "a1"}))?;
            let p = Place {
                id: "a1".into(),
                to: self.drive(),
                from: self.home(),
                from_id: None,
                kept: Some(self.0.join("config/home.before")),
                done: false,
            };
            p.save(&self.home())?;
            Ok(p)
        }
    }

    impl Drop for At {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn notes(p: &Path) -> String {
        std::fs::read_to_string(p.join("notes")).unwrap_or_default()
    }

    #[test]
    fn a_switch_is_finished_from_wherever_it_stopped() -> R {
        for stopped in 0..4 {
            let a = At::new(&format!("finish{stopped}"))?;
            let p = a.copied()?;
            let kept = p.kept.clone().ok_or("kept")?;
            if stopped > 0 {
                std::fs::rename(a.home(), &kept)?;
            }
            if stopped > 1 {
                link(&a.home(), &p.to)?;
            }
            settle(&a.home())?;
            settle(&a.home())?;
            assert!(matches!(look(&a.home())?, State::Moved(_)), "{stopped}");
            assert_eq!(notes(&a.home()), "mine");
            assert_eq!(notes(&kept), "mine");
            assert_eq!(address(&a.home()), a.home());
        }
        Ok(())
    }

    #[test]
    fn a_switch_whose_drive_went_is_undone() -> R {
        for stopped in 0..3 {
            let a = At::new(&format!("undo{stopped}"))?;
            let p = a.copied()?;
            let kept = p.kept.clone().ok_or("kept")?;
            if stopped > 0 {
                std::fs::rename(a.home(), &kept)?;
            }
            if stopped > 1 {
                link(&a.home(), &p.to)?;
            }
            std::fs::rename(&p.to, a.0.join("away"))?;
            settle(&a.home())?;
            assert_eq!(look(&a.home())?, State::Here, "{stopped}");
            assert_eq!(notes(&a.home()), "mine");
            assert!(!kept.exists() && !place_file(&a.home()).exists());
        }
        Ok(())
    }

    #[test]
    fn a_drive_that_is_not_there_is_never_an_empty_home() -> R {
        let a = At::new("missing")?;
        let p = a.copied()?;
        settle(&a.home())?;
        let away = a.0.join("away");
        std::fs::rename(&p.to, &away)?;
        let gone = State::Missing { to: p.to.clone() };
        assert_eq!(look(&a.home())?, gone);
        assert!(held(&a.home()));
        // an empty mount point, and another home in its place
        std::fs::create_dir_all(&p.to)?;
        assert_eq!(look(&a.home())?, gone);
        write(&p.to.join(MARK), &json!({"id": "other"}))?;
        settle(&a.home())?;
        assert_eq!(look(&a.home())?, gone);
        std::fs::remove_dir_all(&p.to)?;
        std::fs::rename(&away, &p.to)?;
        assert!(matches!(look(&a.home())?, State::Moved(_)));
        Ok(())
    }

    #[test]
    fn the_same_disk_and_back() -> R {
        let a = At::new("same")?;
        write(&a.home().join(MARK), &json!({"id": "a1"}))?;
        std::fs::create_dir_all(a.drive())?;
        let mut p = Place {
            id: "a1".into(),
            to: a.drive(),
            from: a.home(),
            from_id: None,
            kept: None,
            done: false,
        };
        p.save(&a.home())?;
        settle(&a.home())?;
        assert!(is_link(&a.home()) && notes(&a.drive()) == "mine");
        // cut short after the rename
        p.to = a.home();
        p.from = a.drive();
        p.save(&a.home())?;
        unlink(&a.home())?;
        settle(&a.home())?;
        assert_eq!(look(&a.home())?, State::Here);
        assert!(notes(&a.home()) == "mine" && !a.drive().exists());
        assert!(!a.home().join(MARK).exists());
        Ok(())
    }

    #[test]
    fn a_link_the_person_made_keeps_the_address_the_files_have() -> R {
        let a = At::new("linked")?;
        let own = a.0.join("own");
        std::os::unix::fs::symlink(a.home(), &own)?;
        assert_eq!(address(&own), a.home());
        a.copied()?;
        settle(&own)?;
        assert_eq!(address(&own), a.home());
        assert!(matches!(look(&own)?, State::Moved(_)));
        Ok(())
    }

    #[test]
    fn paths_come_back_to_the_address() {
        let (f, at) = (
            Path::new("/Volumes/W/Fusion"),
            Path::new("/Users/a/.config/pytts"),
        );
        let b = |p: &str| swapped(p.into(), f, at);
        assert_eq!(b("/Volumes/W/Fusion/inbox/a.wav"), at.join("inbox/a.wav"));
        assert_eq!(b("/Volumes/W/Fusion"), at);
        assert_eq!(b("/Volumes/W/Fusion2/a"), Path::new("/Volumes/W/Fusion2/a"));
        assert_eq!(called(f), "the drive “W”");
        assert_eq!(called(Path::new("/srv/x")), "the folder /srv/x");
    }
}
