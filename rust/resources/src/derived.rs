//! The derived store (ADR-025): the files steps make from resources (frames, thumbnails, page images, attachments),
//! by memo key, so copies and moved files share them: `<root>/<memo[0:2]>/<memo>/<name>`. The root is
//! `<home>/derived`, or flows.json's `derived_dir`. Each file is written under a temporary name in its folder and
//! renamed into place, so a reader sees the whole file or none. The catalogue's `derivatives` rows hold their
//! metadata (`file` is the path below the root). Rebuildable, so not backed up.

use std::path::{Component, Path, PathBuf};
use std::time::{Duration, SystemTime};

use fusion_catalogue::Store;
use fusion_config::{Env, PyError, Result};
use pycompat::Py;

use crate::memo::{self, MemoKey, file_sha256, sha256_hex};

/// Where derived files are kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DerivedStore {
    pub root: PathBuf,
}

/// A file put in the store: what its derivative row holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stored {
    /// Below the root: `<memo[0:2]>/<memo>/<name>` (`derivatives.file`).
    pub file: String,
    pub path: PathBuf,
    pub size: u64,
    /// Its SHA-256, in hex.
    pub digest: String,
}

/// What the janitor did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Swept {
    /// Memo folders removed, and their bytes.
    pub removed: u64,
    pub bytes: u64,
    /// Memo folders kept (a row names them, or they're newer than the grace period).
    pub kept: u64,
}

fn os_error(e: &std::io::Error, p: &Path) -> PyError {
    fusion_config::path::os_error(e, &p.to_string_lossy())
}

fn value_error(message: impl Into<String>) -> PyError {
    PyError::new("ValueError", message)
}

/// A file's name in a memo folder: one plain name, no folders, not hidden (temporary files start with a dot).
fn plain_name(name: &str) -> Result<&str> {
    let ok = !name.is_empty()
        && name.len() <= 200
        && !name.starts_with('.')
        && !name.contains(['/', '\\', '\0', ':'])
        && Path::new(name).components().count() == 1;
    if ok {
        Ok(name)
    } else {
        Err(value_error(format!(
            "not a file name for the derived store: {name:?}"
        )))
    }
}

fn is_hex(s: &str, n: usize) -> bool {
    s.len() == n
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

impl DerivedStore {
    pub fn new(root: impl Into<PathBuf>) -> DerivedStore {
        DerivedStore { root: root.into() }
    }

    /// The store for a home: flows.json's `derived_dir` when it names one (`~` expanded, relative to the home),
    /// else `<home>/derived`.
    pub fn for_home(home: &Path, env: &Env) -> DerivedStore {
        let set = std::fs::read_to_string(home.join("flows.json"))
            .ok()
            .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
            .and_then(|v| {
                v.get("derived_dir")
                    .and_then(|d| d.as_str())
                    .map(str::to_string)
            })
            .filter(|d| !d.trim().is_empty());
        match set {
            Some(d) => {
                let p = PathBuf::from(fusion_config::path::expanduser(d.trim(), env));
                DerivedStore::new(if p.is_absolute() { p } else { home.join(p) })
            }
            None => DerivedStore::new(home.join("derived")),
        }
    }

    /// A memo key's folder (refused unless the key is 64 lower-case hex digits: a key names a folder).
    pub fn dir_for(&self, m: &MemoKey) -> Result<PathBuf> {
        let key = memo::parse(m.as_str())?;
        Ok(self.root.join(memo::fan(&key)).join(key.as_str()))
    }

    /// What `derivatives.file` holds for a file of this memo: `<memo[0:2]>/<memo>/<name>`.
    pub fn relative(m: &MemoKey, name: &str) -> Result<String> {
        let key = memo::parse(m.as_str())?;
        Ok(format!(
            "{}/{}/{}",
            memo::fan(&key),
            key.as_str(),
            plain_name(name)?
        ))
    }

    /// A temporary name beside the file's final one.
    fn temporary(dir: &Path, name: &str) -> PathBuf {
        dir.join(format!(
            ".{name}.{}-{:08x}.tmp",
            std::process::id(),
            fastrand::u32(..)
        ))
    }

    fn folder(&self, m: &MemoKey) -> Result<PathBuf> {
        let dir = self.dir_for(m)?;
        std::fs::create_dir_all(&dir).map_err(|e| os_error(&e, &dir))?;
        Ok(dir)
    }

    /// These bytes as the memo's file `name`: written to a temporary name, then renamed into place.
    pub fn put(&self, m: &MemoKey, name: &str, bytes: &[u8]) -> Result<Stored> {
        let file = Self::relative(m, name)?;
        let dir = self.folder(m)?;
        let tmp = Self::temporary(&dir, name);
        let path = dir.join(name);
        let written = std::fs::write(&tmp, bytes).and_then(|()| std::fs::rename(&tmp, &path));
        if let Err(e) = written {
            let _ = std::fs::remove_file(&tmp);
            return Err(os_error(&e, &path));
        }
        Ok(Stored {
            file,
            path,
            size: bytes.len() as u64,
            digest: sha256_hex(bytes),
        })
    }

    /// A finished file (a step's work folder) taken into the store as the memo's file `name`: renamed when it's on
    /// the same volume, else copied to a temporary name there and renamed; the source is gone after.
    pub fn adopt(&self, m: &MemoKey, name: &str, from: &Path) -> Result<Stored> {
        let file = Self::relative(m, name)?;
        let dir = self.folder(m)?;
        let path = dir.join(name);
        if std::fs::rename(from, &path).is_err() {
            let tmp = Self::temporary(&dir, name);
            let copied = std::fs::copy(from, &tmp).and_then(|_| std::fs::rename(&tmp, &path));
            if let Err(e) = copied {
                let _ = std::fs::remove_file(&tmp);
                return Err(os_error(&e, from));
            }
            let _ = std::fs::remove_file(from);
        }
        let size = std::fs::metadata(&path)
            .map_err(|e| os_error(&e, &path))?
            .len();
        let digest = file_sha256(&path).map_err(|e| os_error(&e, &path))?;
        Ok(Stored {
            file,
            path,
            size,
            digest,
        })
    }

    /// [`adopt`](Self::adopt), safe to do again: when the work file is gone and the store already has the memo's file
    /// `name` (a commit tried again after it had moved the file), the stored file is taken as it is.
    pub fn adopt_again(&self, m: &MemoKey, name: &str, from: &Path) -> Result<Stored> {
        if !from.exists() {
            let file = Self::relative(m, name)?;
            let path = self.dir_for(m)?.join(name);
            if path.is_file() {
                let size = std::fs::metadata(&path)
                    .map_err(|e| os_error(&e, &path))?
                    .len();
                let digest = file_sha256(&path).map_err(|e| os_error(&e, &path))?;
                return Ok(Stored {
                    file,
                    path,
                    size,
                    digest,
                });
            }
        }
        self.adopt(m, name, from)
    }

    /// The file a derivative row names, refused unless it is `<2 hex>/<64 hex>/<plain name>` below the root (a row
    /// can't point a reader anywhere else).
    pub fn path_of(&self, file: &str) -> Result<PathBuf> {
        let parts: Vec<&str> = file.split('/').collect();
        let ok = parts.len() == 3
            && is_hex(parts[0], 2)
            && is_hex(parts[1], 64)
            && parts[1].starts_with(parts[0])
            && plain_name(parts[2]).is_ok()
            && Path::new(file)
                .components()
                .all(|c| matches!(c, Component::Normal(_)));
        if ok {
            Ok(self.root.join(parts[0]).join(parts[1]).join(parts[2]))
        } else {
            Err(value_error(format!("not a derived file: {file:?}")))
        }
    }

    /// Memo folders no derivative names, older than `grace` (a step writes its files before it commits its rows),
    /// removed. Refused (nothing removed) when the catalogue doesn't have the extension: then no row could name one.
    pub fn janitor(&self, st: &Store, grace: Duration) -> Result<Swept> {
        let mut out = Swept::default();
        if !crate::schema::here(st)?.present() {
            return Ok(out);
        }
        let now = SystemTime::now();
        let mut found: Vec<(String, PathBuf, bool)> = Vec::new();
        let Ok(fans) = std::fs::read_dir(&self.root) else {
            return Ok(out); // (no store yet)
        };
        for fan in fans.flatten() {
            let fan_name = fan.file_name().to_string_lossy().into_owned();
            if !is_hex(&fan_name, 2) || !fan.path().is_dir() {
                continue;
            }
            for memo in std::fs::read_dir(fan.path())
                .into_iter()
                .flatten()
                .flatten()
            {
                let name = memo.file_name().to_string_lossy().into_owned();
                if !is_hex(&name, 64) || !name.starts_with(&fan_name) || !memo.path().is_dir() {
                    continue;
                }
                let young = memo
                    .metadata()
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|t| now.duration_since(t).ok())
                    .is_none_or(|age| age < grace);
                found.push((name, memo.path(), young));
            }
        }
        for part in found.chunks(500) {
            let marks = vec!["?"; part.len()].join(", ");
            let keys: Vec<Py> = part.iter().map(|(k, _, _)| Py::Str(k.clone())).collect();
            let named: Vec<String> = fusion_reads::db::rows(
                st,
                &format!("SELECT DISTINCT memo FROM derivatives WHERE memo IN ({marks})"),
                &keys,
            )?
            .into_iter()
            .filter_map(|r| r.into_iter().next().map(|v| v.to_str()))
            .collect();
            for (key, path, young) in part {
                if *young || named.contains(key) {
                    out.kept += 1;
                    continue;
                }
                let bytes: u64 = std::fs::read_dir(path)
                    .into_iter()
                    .flatten()
                    .flatten()
                    .filter_map(|f| f.metadata().ok())
                    .map(|m| m.len())
                    .sum();
                if std::fs::remove_dir_all(path).is_ok() {
                    out.removed += 1;
                    out.bytes += bytes;
                }
            }
        }
        // empty fan folders go too
        for fan in std::fs::read_dir(&self.root)
            .into_iter()
            .flatten()
            .flatten()
        {
            if is_hex(&fan.file_name().to_string_lossy(), 2) {
                let _ = std::fs::remove_dir(fan.path());
            }
        }
        Ok(out)
    }
}
