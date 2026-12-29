//! The folders the Files page opens, and the one check everything else goes through: a path is taken only when it is,
//! by its real path, inside one of them.

use std::path::{Component, Path, PathBuf};

use fusion_catalogue::Store;
use fusion_config::{PyError, Result};
use fusion_reads::api::Api;
use fusion_reads::db;
use fusion_reads::py::str_or_empty;

/// The folder in Fusion's home for what's added by hand: "My files".
pub const MINE: &str = "added";
/// The one for what phones and other devices send.
pub const DEVICES: &str = "from-devices";
/// Hidden folders of Fusion's own inside a root (the watcher passes over names that begin with a dot).
pub const TRASH: &str = ".fusion-trash";
pub const VERSIONS: &str = ".fusion-versions";

pub(crate) fn err(m: impl Into<String>) -> PyError {
    db::value_error(m)
}

pub(crate) fn os(e: &std::io::Error, what: &str) -> PyError {
    use std::io::ErrorKind as K;
    let why = match e.kind() {
        K::PermissionDenied => "Fusion isn't allowed to change it".to_string(),
        K::NotFound => "it isn't there any more".to_string(),
        K::StorageFull | K::QuotaExceeded => "the disk is full".to_string(),
        K::ReadOnlyFilesystem => "that disk can only be read".to_string(),
        K::AlreadyExists => "there's already something with that name".to_string(),
        _ => e.to_string(),
    };
    err(format!("{what}: {why}"))
}

pub(crate) fn name_of(p: &Path) -> String {
    p.file_name().map_or_else(
        || p.to_string_lossy().into_owned(),
        |n| n.to_string_lossy().into_owned(),
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Root {
    /// As the catalogue writes it: the paths of its files begin with this.
    pub path: PathBuf,
    /// Where that really is (None: its disk isn't connected).
    pub real: Option<PathBuf>,
    pub name: String,
    /// `mine`, `devices` or `folder`.
    pub kind: &'static str,
}

#[derive(Debug, Clone)]
pub struct Roots {
    pub all: Vec<Root>,
    /// Watched folders inside another one: shown there, and not moved or renamed.
    pub pinned: Vec<PathBuf>,
    /// Watched folders on a cloud drive or another computer, which this page doesn't open yet.
    pub away: Vec<String>,
    home: PathBuf,
}

/// A path inside a root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    pub root: Root,
    pub path: PathBuf,
}

impl Place {
    pub fn is_root(&self) -> bool {
        self.path == self.root.path
    }
}

pub fn roots(api: &Api, st: &Store) -> Result<Roots> {
    let home = fusion_reads::api::home(api);
    // (what phones send is written under the home as it's named, and isn't a watched folder)
    let sent = home.join(DEVICES);
    let home = std::fs::canonicalize(&home).unwrap_or(home);
    let mine = home.join(MINE);
    std::fs::create_dir_all(&mine).map_err(|e| os(&e, "Fusion's own folder"))?;
    let mut found = vec![Root {
        real: std::fs::canonicalize(&mine).ok(),
        path: mine.clone(),
        name: "My files".into(),
        kind: "mine",
    }];
    let mut away = Vec::new();
    for w in fusion_reads::catalog::watches(st)? {
        let path = str_or_empty(db::at(&w, "path"));
        if path.is_empty() {
            continue;
        }
        if fusion_reads::storage::looks_remote(&path, &api.env) {
            away.push(path);
            continue;
        }
        let path = PathBuf::from(path);
        let real = std::fs::canonicalize(&path).ok();
        if path == mine || (real.is_some() && real == found[0].real) {
            // (the catalogue's own spelling of it)
            found[0].path = path;
            continue;
        }
        let devices = path == sent || path == home.join(DEVICES);
        found.push(Root {
            name: if devices {
                "From your devices".into()
            } else {
                name_of(&path)
            },
            kind: if devices { "devices" } else { "folder" },
            real,
            path,
        });
    }
    if sent.is_dir() && !found.iter().any(|r| r.kind == "devices") {
        found.insert(
            1,
            Root {
                real: std::fs::canonicalize(&sent).ok(),
                path: sent,
                name: "From your devices".into(),
                kind: "devices",
            },
        );
    }
    let inside = |a: &Root, b: &Root| {
        a.path != b.path
            && match (&a.real, &b.real) {
                (Some(x), Some(y)) => x != y && x.starts_with(y),
                _ => a.path.starts_with(&b.path),
            }
    };
    let (pinned, all): (Vec<Root>, Vec<Root>) = found
        .iter()
        .cloned()
        // (Fusion's home inside a watched folder stays a place of its own)
        .partition(|a| a.kind == "folder" && found.iter().any(|b| inside(a, b)));
    Ok(Roots {
        all,
        pinned: pinned.into_iter().map(|r| r.path).collect(),
        away,
        home,
    })
}

impl Roots {
    /// The path as a place in one of the folders, or why it isn't one. What's named must be there.
    pub fn place(&self, path: &str) -> Result<Place> {
        let p = Path::new(path);
        let name = name_of(p);
        if !p.is_absolute()
            || p.components()
                .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
        {
            return Err(err("That isn't a file or folder's full path."));
        }
        if let Some(r) = self
            .all
            .iter()
            .find(|r| r.path == p || r.real.as_deref() == Some(p))
        {
            if r.real.is_none() {
                return Err(err(format!(
                    "{} isn't there. Is its disk connected?",
                    r.name
                )));
            }
            return Ok(Place {
                root: r.clone(),
                path: r.path.clone(),
            });
        }
        let real = p
            .parent()
            .and_then(|d| std::fs::canonicalize(d).ok())
            .zip(p.file_name())
            .map(|(d, n)| d.join(n))
            .ok_or_else(|| {
                err(format!(
                    "{name} isn't there any more, or its disk isn't connected."
                ))
            })?;
        let (root, rest) = self
            .all
            .iter()
            .filter_map(|r| {
                let rest = real.strip_prefix(r.real.as_deref()?).ok()?;
                Some((r, rest.to_path_buf()))
            })
            .min_by_key(|(_, rest)| rest.components().count())
            .ok_or_else(|| err(format!("{name} isn't in one of your folders in Fusion.")))?;
        if root.kind == "folder" && real.starts_with(&self.home) {
            return Err(err(format!(
                "{name} is in Fusion's own folder, which keeps itself in order."
            )));
        }
        if rest
            .components()
            .any(|c| c.as_os_str().to_string_lossy().starts_with('.'))
        {
            return Err(err(format!("{name} is hidden, so Fusion leaves it alone.")));
        }
        let meta = std::fs::symlink_metadata(&real).map_err(|e| os(&e, &name))?;
        if meta.file_type().is_symlink() {
            return Err(err(format!(
                "{name} is a link to something kept somewhere else."
            )));
        }
        Ok(Place {
            root: root.clone(),
            path: root.path.join(rest),
        })
    }

    /// The folder at a path.
    pub fn folder(&self, path: &str) -> Result<Place> {
        let p = self.place(path)?;
        if !p.path.is_dir() {
            return Err(err(format!("{} isn't a folder.", name_of(&p.path))));
        }
        Ok(p)
    }

    /// The same, for something about to be moved, renamed or put in the trash.
    pub fn movable(&self, path: &str) -> Result<Place> {
        let p = self.place(path)?;
        let name = name_of(&p.path);
        if p.is_root() {
            return Err(err(format!(
                "{} is one of the folders Fusion looks in. Take it off in Sources instead.",
                p.root.name
            )));
        }
        if self.pinned.iter().any(|w| w.starts_with(&p.path)) {
            return Err(err(format!(
                "{name} is, or holds, a folder Fusion looks in by itself. Take that one off in Sources first."
            )));
        }
        Ok(p)
    }

    /// Fusion's home, which a watched folder may hold and the page doesn't show.
    pub fn is_home(&self, p: &Path) -> bool {
        p == self.home || std::fs::canonicalize(p).is_ok_and(|r| r == self.home)
    }
}
