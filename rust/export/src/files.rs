//! The files themselves: which there are, where each goes in the export, and the copies.
//!
//! A file keeps its folder's name and its place in it. What Fusion made from a file (small copies, frames, an index)
//! isn't here: it can be made again. Fusion's tags and people go in an `.xmp` file beside it, as Lightroom, darktable and
//! digiKam read them; the file itself isn't changed.

use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::time::SystemTime;

use fusion_catalogue::Store;
use fusion_crypt::door;
use fusion_files::roots::{DEVICES, MINE};
use fusion_reads::py::int;
use fusion_stores::offsite::Here;
use fusion_stores::{archive, vault};
use serde_json::{Value, json};

use crate::out::{Go, slashed};
use crate::{Ctx, PARTS, Wanted, sql};

const FOLDER: &str = "Files";

/// One file the library has.
#[derive(Debug, Clone, Default)]
pub struct Found {
    pub media: Option<i64>,
    pub resource: Option<i64>,
    pub path: PathBuf,
    pub size: u64,
    /// Kept in Fusion's own folder: nobody has another copy.
    pub kept: bool,
    /// In a folder on a cloud drive or another computer.
    pub away: bool,
    /// The library knows that it was deleted.
    gone: bool,
}

#[derive(Default)]
pub struct Plan {
    /// A file, where it's read from (a copy, when it isn't in its own place any more) and its name in the export.
    all: Vec<(Found, PathBuf, PathBuf)>,
    /// Files of the person's own folders that stay where they are: where that is.
    pub elsewhere: HashMap<String, String>,
}

/// What an export takes, by part, in bytes. The small parts count as nothing.
#[derive(Debug, Clone, Default)]
pub struct Sizes {
    pub kept: u64,
    pub kept_files: usize,
    pub own: u64,
    pub own_files: usize,
    pub email: u64,
    pub models: u64,
    pub databases: u64,
}

impl Sizes {
    pub fn total(&self, w: &Wanted) -> u64 {
        let on = |id: &str| PARTS.iter().any(|p| p.id == id && w.has(p));
        let of = |id: &str, n: u64| if on(id) { n } else { 0 };
        of("files", self.kept)
            + of("files", if w.own_files { self.own } else { 0 })
            + of("email", self.email)
            + of("models", self.models)
            + of("databases", self.databases)
    }

    pub fn json(&self) -> Value {
        json!({
            "kept": self.kept, "kept_files": self.kept_files, "own": self.own, "own_files": self.own_files,
            "email": self.email, "models": self.models, "databases": self.databases,
        })
    }
}

fn size_of(p: &Path) -> u64 {
    std::fs::metadata(p).map_or(0, |m| m.len())
}

pub fn sizes(h: &Here, st: &Store, want: &Wanted) -> Go<Sizes> {
    let mut s = Sizes::default();
    for f in found(h, st)? {
        if f.kept {
            s.kept += f.size;
            s.kept_files += 1;
        } else if !f.away {
            s.own += f.size;
            s.own_files += 1;
        }
    }
    if sql::has(st, "mail_inbox") {
        let r = sql::all(
            st,
            "SELECT COALESCE(SUM(size), 0) AS n FROM mail_inbox",
            &[],
        )?;
        s.email = r
            .first()
            .and_then(|r| sql::int(r, "n"))
            .and_then(|n| u64::try_from(n).ok())
            .unwrap_or(0);
    }
    s.models = crate::parts::data::model_files(&h.home)
        .iter()
        .map(|(p, _)| size_of(p))
        .sum();
    s.databases = crate::parts::data::database_files(h, want)
        .iter()
        .map(|p| size_of(p))
        .sum();
    Ok(s)
}

/// Every file of the library that isn't a note, an email, or something Fusion can make again.
fn found(h: &Here, st: &Store) -> Go<Vec<Found>> {
    let home = &h.home;
    let real = fusion_config::homeplace::real(home).unwrap_or_else(|_| home.clone());
    let under = |p: &Path, of: &str| p.starts_with(home.join(of)) || p.starts_with(real.join(of));
    let resources = sql::has(st, "resources_all");
    let trashed = if sql::has(st, "media_class") {
        "AND (media_id IS NULL OR media_id NOT IN (SELECT media_id FROM media_class WHERE chosen = 'trashed'))"
    } else {
        ""
    };
    let rows = sql::all(
        st,
        &if resources {
            format!(
                "SELECT resource_id, media_id, path, size, state FROM resources_all WHERE path IS NOT NULL \
                 AND COALESCE(state, 'ok') != 'trashed' {trashed} ORDER BY path"
            )
        } else {
            "SELECT NULL AS resource_id, id AS media_id, path, size, NULL AS state FROM media ORDER BY path".into()
        },
        &[],
    )?;
    let mut others: HashSet<String> = HashSet::new();
    let mut paths = |q: &str| -> Go<()> {
        others.extend(sql::all(st, q, &[])?.iter().map(|r| sql::text(r, "path")));
        Ok(())
    };
    if resources && sql::has(st, "note_tree") {
        paths(
            "SELECT r.path FROM note_tree n JOIN resources r ON r.id = n.resource_id WHERE r.path IS NOT NULL",
        )?;
    }
    let mails = sql::has(st, "mail_inbox");
    let mut out: Vec<Found> = Vec::new();
    let mut seen: HashSet<PathBuf> = HashSet::new();
    for r in rows {
        let path = sql::text(&r, "path");
        let p = PathBuf::from(&path);
        let made = ["derived", "cache", "capture/.live"]
            .iter()
            .any(|d| under(&p, d));
        if others.contains(&path) || made || (mails && under(&p, "mail")) {
            continue;
        }
        seen.insert(p.clone());
        out.push(Found {
            media: sql::int(&r, "media_id"),
            resource: sql::int(&r, "resource_id"),
            size: sql::int(&r, "size")
                .and_then(|n| u64::try_from(n).ok())
                .unwrap_or(0),
            kept: p.starts_with(home) || p.starts_with(&real),
            gone: sql::text(&r, "state") == "gone",
            away: fusion_reads::storage::looks_remote(&path, &h.env),
            path: p,
        });
    }
    // what was put in Fusion's folder that the library has no use for is the person's all the same
    for dir in [MINE, DEVICES] {
        let mut dirs = vec![real.join(dir)];
        while let Some(d) = dirs.pop() {
            for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
                let p = e.path();
                if e.file_name().to_string_lossy().starts_with('.') {
                    continue;
                }
                match e.file_type() {
                    Ok(t) if t.is_dir() => dirs.push(p),
                    Ok(t) if t.is_file() => {
                        let as_home = p.strip_prefix(&real).map(|r| home.join(r));
                        let known =
                            |p: &Path| seen.contains(p) || others.contains(&*p.to_string_lossy());
                        if !known(&p) && !as_home.is_ok_and(|q| known(&q)) {
                            out.push(Found {
                                size: size_of(&p),
                                path: p,
                                kept: true,
                                ..Found::default()
                            });
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    out.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(out)
}

/// A name every system takes: nothing Windows refuses.
pub fn tame(name: &str) -> String {
    let t: String = name
        .chars()
        .map(|c| {
            if c.is_control() || "<>:\"|?*\\".contains(c) {
                '_'
            } else {
                c
            }
        })
        .collect();
    match t.trim_end_matches([' ', '.']) {
        "" => "_".into(),
        t => t.into(),
    }
}

fn tamed(p: &Path) -> PathBuf {
    p.components()
        .filter_map(|c| match c {
            Component::Normal(n) => Some(tame(&n.to_string_lossy())),
            // (the drive's letter)
            Component::Prefix(d) => {
                Some(tame(d.as_os_str().to_string_lossy().trim_end_matches(':')))
            }
            _ => None,
        })
        .collect()
}

/// How many files the vault holds that can't be exported: it has a passphrase of its own, and is locked.
pub fn in_shut_vault(h: &Here, st: &Store) -> Go<usize> {
    Ok(vault::list(h, st)?["hidden"].as_array().map_or(0, Vec::len))
}

pub fn plan(c: &mut Ctx) -> Go<()> {
    let home = c.home.clone();
    let real = fusion_config::homeplace::real(&home).unwrap_or_else(|_| home.clone());
    // the watched folders by their names; two called the same are told apart
    let mut roots: Vec<(PathBuf, String)> = Vec::new();
    for w in fusion_reads::catalog::watches(&c.st)? {
        let p = PathBuf::from(sql::text(&w, "path"));
        if p.starts_with(&home) || p.starts_with(&real) {
            continue;
        }
        let name = p
            .file_name()
            .map_or("Folder".into(), |n| tame(&n.to_string_lossy()));
        let mut n = 1;
        let free = loop {
            let t = if n == 1 {
                name.clone()
            } else {
                format!("{name} ({n})")
            };
            if !roots.iter().any(|(_, r)| r.eq_ignore_ascii_case(&t)) {
                break t;
            }
            n += 1;
        };
        roots.push((p, free));
    }
    roots.sort_by_key(|(p, _)| std::cmp::Reverse(p.components().count()));
    let mut vaulted: HashMap<String, String> = HashMap::new();
    if c.has_table("vault") {
        for r in sql::all(&c.st, "SELECT folder, was FROM vault", &[])? {
            vaulted.insert(sql::text(&r, "folder"), sql::text(&r, "was"));
        }
    }
    let on = PARTS.iter().any(|p| p.id == "files" && c.want.has(p));
    // (Fusion knows nothing of what's in a locked vault, so it's said here or nowhere)
    let shut = if on {
        in_shut_vault(&c.here, &c.st)?
    } else {
        0
    };
    if shut > 0 {
        c.out.miss(
            format!("Your private vault ({shut} in it)"),
            "The vault was locked. Open it in Settings › Backups, then export again.",
        );
    }
    for f in found(&c.here, &c.st)? {
        if shut > 0
            && [&home, &real]
                .iter()
                .any(|h| f.path.starts_with(vault::root(h)))
        {
            continue;
        }
        let refs = [
            f.media.map(|m| format!("m{m}")),
            f.resource.map(|r| format!("x{r}")),
        ];
        if !on || (!f.kept && (!c.want.own_files || f.away)) {
            let at = f.path.to_string_lossy().into_owned();
            for r in refs.into_iter().flatten() {
                c.files.elsewhere.insert(r, at.clone());
            }
            continue;
        }
        let from = if f.path.is_file() {
            f.path.clone()
        } else if let Some(p) = spare(c, &f) {
            p
        } else {
            if !f.gone {
                let why = "The file isn't there. Is its drive connected?";
                c.out.miss(f.path.to_string_lossy(), why);
            }
            continue;
        };
        let below = f
            .path
            .strip_prefix(&home)
            .or_else(|_| f.path.strip_prefix(&real))
            .ok();
        let rel = if let Some(b) = below {
            let first = b.iter().next().map(|n| n.to_string_lossy().into_owned());
            let rest: PathBuf = b.iter().skip(1).collect();
            match first.as_deref() {
                Some(MINE) => Path::new("My files").join(tamed(&rest)),
                Some(DEVICES) => Path::new("From your devices").join(tamed(&rest)),
                Some(vault::DIR) => {
                    let folder = rest.iter().next().map(|n| n.to_string_lossy().into_owned());
                    let was = folder.and_then(|f| vaulted.get(&f));
                    let name = was
                        .and_then(|w| w.rsplit(['/', '\\']).next())
                        .map_or_else(|| tame(&f.path.to_string_lossy()), tame);
                    Path::new("Private vault").join(name)
                }
                Some("made") => Path::new("Made with Fusion").join(tamed(&rest)),
                Some("capture") => Path::new("Captured").join(tamed(&rest)),
                _ => Path::new("Fusion").join(tamed(b)),
            }
        } else if let Some((root, name)) = roots.iter().find(|(r, _)| f.path.starts_with(r)) {
            Path::new(name).join(tamed(f.path.strip_prefix(root).unwrap_or(&f.path)))
        } else {
            Path::new("Other places").join(tamed(&f.path))
        };
        let rel = c.out.free(&Path::new(FOLDER).join(rel));
        for r in refs.into_iter().flatten() {
            c.went.insert(r, rel.clone());
        }
        c.files.all.push((f, from, rel));
    }
    Ok(())
}

/// A copy of a file that isn't here any more, on this computer or a drive that's connected.
fn spare(c: &Ctx, f: &Found) -> Option<PathBuf> {
    let mut at: Vec<String> = Vec::new();
    if let Some(m) = f.media {
        at.extend(fusion_reads::copies::where_(&c.st, m, &c.here.cfg).ok()?);
    }
    if let Some(r) = f.resource
        && c.has_table("archive_copies")
    {
        let rows = sql::all(
            &c.st,
            "SELECT path FROM archive_copies WHERE resource_id = ? AND path IS NOT NULL AND error IS NULL",
            &[int(r)],
        )
        .ok()?;
        at.extend(rows.iter().map(|r| sql::text(r, "path")));
    }
    at.into_iter()
        .map(PathBuf::from)
        .find(|p| p.is_absolute() && p.is_file())
}

pub fn copy(c: &mut Ctx) -> Go<usize> {
    let all = std::mem::take(&mut c.files.all);
    let mut n = 0;
    for (f, from, rel) in &all {
        c.go()?;
        // (only what Fusion keeps can be locked with Fusion's key: a person's own file is copied as it is)
        let opened = if f.kept {
            door::open(from)
        } else {
            std::fs::File::open(from).map(door::Contents::Plain)
        };
        let mut data = match opened.and_then(|d| d.len().map(|n| (d, n))) {
            Ok(d) => d,
            Err(e) => {
                c.out.miss(
                    from.to_string_lossy(),
                    format!("It couldn't be opened: {e}"),
                );
                c.step(f.size);
                continue;
            }
        };
        let when: Option<SystemTime> = std::fs::metadata(from).and_then(|m| m.modified()).ok();
        let meter = c.meter.clone();
        let went = c.out.copy(rel, &mut data.0, data.1, when, &|n| {
            meter.step(n);
            meter.watch.go_on()
        })?;
        if went {
            n += 1;
            if f.media.is_some() || f.resource.is_some() {
                sidecar(c, f, rel)?;
            }
        }
    }
    Ok(n)
}

/// What Fusion knows about a file, beside it, when it knows anything a person said.
fn sidecar(c: &mut Ctx, f: &Found, rel: &Path) -> Go<()> {
    let rec = match archive::record_of(&c.st, f.media, f.resource, &f.path) {
        Ok(r) => r,
        Err(e) => {
            c.out.miss(format!("{}.xmp", slashed(rel)), e.message);
            return Ok(());
        }
    };
    if rec.tags.is_empty()
        && rec.people.is_empty()
        && rec.homes.is_empty()
        && rec.collections.is_empty()
    {
        return Ok(());
    }
    let mut name = rel.as_os_str().to_owned();
    name.push(".xmp");
    c.out.put(PathBuf::from(name), fusion_xmp::packet(&rec))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_any_system_takes() {
        assert_eq!(tame("a:b?.txt"), "a_b_.txt");
        assert_eq!(tame("Trip. "), "Trip");
        assert_eq!(
            tamed(Path::new("/Users/sam/a:b/c.txt")),
            Path::new("Users/sam/a_b/c.txt")
        );
    }
}
