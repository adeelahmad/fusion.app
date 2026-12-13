//! User flows on disk (research/fusion-plan-2026-12-02.md §7): `<home>/flows/<id>.json`, one file per flow (it can be
//! written by hand), each earlier version kept as `<home>/flows/.history/<id>/<version>.json`. A save keeps the file it
//! replaces in the history first; a delete moves the file there too, so nothing a person wrote is lost. Files are
//! written under a temporary name and renamed into place. The folder is backed up with the settings.

use std::path::{Path, PathBuf};

use fusion_flow::{Flow, Problem};
use serde::Serialize;

/// The flows of a home.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FlowFiles {
    pub dir: PathBuf,
}

/// A flow file as read: its id (the file's name), where it is, and the flow or what's wrong with it.
#[derive(Debug)]
pub struct Listed {
    pub id: String,
    pub path: PathBuf,
    pub flow: Result<Flow, Vec<Problem>>,
}

/// An earlier version.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Version {
    pub version: u32,
    /// When it was replaced (the file's time).
    pub at: f64,
    pub title: String,
    pub file: String,
}

fn io(e: &std::io::Error, p: &Path) -> String {
    format!("{}: {e}", p.display())
}

fn mtime(p: &Path) -> f64 {
    std::fs::metadata(p)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0.0, |d| d.as_secs_f64())
}

/// Writes `text` to `path` whole or not at all (a temporary name beside it, then renamed).
fn write_whole(path: &Path, text: &str) -> Result<(), String> {
    let dir = path
        .parent()
        .ok_or_else(|| format!("{}: no folder", path.display()))?;
    std::fs::create_dir_all(dir).map_err(|e| io(&e, dir))?;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tmp = dir.join(format!(
        ".{name}.{}-{:08x}.tmp",
        std::process::id(),
        fastrand::u32(..)
    ));
    let done = std::fs::write(&tmp, text).and_then(|()| std::fs::rename(&tmp, path));
    if let Err(e) = done {
        let _ = std::fs::remove_file(&tmp);
        return Err(io(&e, path));
    }
    Ok(())
}

/// The flow without what doesn't change its meaning for a save (its version), to tell whether a save changes it.
fn sameness(f: &Flow) -> String {
    let mut g = f.clone();
    g.version = 0;
    g.to_json()
}

impl FlowFiles {
    pub fn for_home(home: &Path) -> FlowFiles {
        FlowFiles {
            dir: home.join("flows"),
        }
    }

    pub fn path(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{id}.json"))
    }

    fn history_dir(&self, id: &str) -> PathBuf {
        self.dir.join(".history").join(id)
    }

    /// Every flow file (`<id>.json`, not hidden), by id.
    pub fn list(&self) -> Vec<Listed> {
        let mut out: Vec<Listed> = std::fs::read_dir(&self.dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                let id = name.strip_suffix(".json")?.to_string();
                if id.starts_with('.') || !e.path().is_file() {
                    return None;
                }
                let path = e.path();
                Some(Listed {
                    flow: self.read_at(&id, &path),
                    id,
                    path,
                })
            })
            .collect();
        out.sort_by(|a, b| a.id.cmp(&b.id));
        out
    }

    fn read_at(&self, id: &str, path: &Path) -> Result<Flow, Vec<Problem>> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| vec![Problem::new("file", "file", io(&e, path))])?;
        let flow = Flow::from_json(&text)?;
        if flow.id != id {
            return Err(vec![Problem::new(
                "id",
                "file_name",
                format!(
                    "the file {} holds the flow '{}': a flow's file is <id>.json",
                    path.display(),
                    flow.id
                ),
            )]);
        }
        Ok(flow)
    }

    /// The flow `id` as it is now (None: no such file).
    pub fn read(&self, id: &str) -> Option<Result<Flow, Vec<Problem>>> {
        let path = self.path(id);
        path.is_file().then(|| self.read_at(id, &path))
    }

    /// Saves a flow: the file it replaces goes into the history first, and the flow is numbered one past it (an
    /// unchanged flow isn't saved again). Returns the flow as saved.
    pub fn save(&self, flow: &Flow) -> Result<Flow, String> {
        let path = self.path(&flow.id);
        let mut saved = flow.clone();
        match self.read(&flow.id) {
            Some(Ok(now)) => {
                if sameness(&now) == sameness(flow) {
                    return Ok(now);
                }
                self.keep(&flow.id, &path, now.version)?;
                saved.version = now.version.saturating_add(1).max(flow.version);
            }
            Some(Err(_)) => {
                // (a file that doesn't read: kept as it was, numbered after the history's last)
                let last = self.history(&flow.id).first().map_or(0, |v| v.version);
                self.keep(&flow.id, &path, last.saturating_add(1))?;
                saved.version = saved.version.max(last.saturating_add(2));
            }
            // (new, or made again after a delete: numbered past its history)
            None => {
                let last = self.history(&flow.id).first().map_or(0, |v| v.version);
                saved.version = saved.version.max(last.saturating_add(1));
            }
        }
        write_whole(&path, &saved.to_json())?;
        Ok(saved)
    }

    /// The current file, into the history as `version`.
    fn keep(&self, id: &str, path: &Path, version: u32) -> Result<(), String> {
        let dir = self.history_dir(id);
        std::fs::create_dir_all(&dir).map_err(|e| io(&e, &dir))?;
        let mut dest = dir.join(format!("{version}.json"));
        if dest.exists() {
            dest = dir.join(format!(
                "{version}-{}.json",
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_millis())
            ));
        }
        std::fs::rename(path, &dest)
            .or_else(|_| std::fs::copy(path, &dest).map(|_| ()))
            .map_err(|e| io(&e, path))
    }

    /// Deletes a flow's file (it goes into the history). False when there was none.
    pub fn remove(&self, id: &str) -> Result<bool, String> {
        let path = self.path(id);
        if !path.is_file() {
            return Ok(false);
        }
        let version = match self.read(id) {
            Some(Ok(f)) => f.version,
            _ => self
                .history(id)
                .first()
                .map_or(0, |v| v.version)
                .saturating_add(1),
        };
        self.keep(id, &path, version)?;
        Ok(true)
    }

    /// The earlier versions, the latest first.
    pub fn history(&self, id: &str) -> Vec<Version> {
        let mut out: Vec<Version> = std::fs::read_dir(self.history_dir(id))
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                let stem = name.strip_suffix(".json")?;
                let version: u32 = stem.split('-').next()?.parse().ok()?;
                let title = std::fs::read_to_string(e.path())
                    .ok()
                    .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
                    .and_then(|v| v.get("title").and_then(|t| t.as_str()).map(str::to_string))
                    .unwrap_or_default();
                Some(Version {
                    version,
                    at: mtime(&e.path()),
                    title,
                    file: name,
                })
            })
            .collect();
        out.sort_by(|a, b| b.version.cmp(&a.version).then(b.at.total_cmp(&a.at)));
        out
    }

    /// An earlier version (the last kept of that number).
    pub fn version(&self, id: &str, version: u32) -> Option<Result<Flow, Vec<Problem>>> {
        let v = self
            .history(id)
            .into_iter()
            .find(|v| v.version == version)?;
        let path = self.history_dir(id).join(&v.file);
        Some(
            std::fs::read_to_string(&path)
                .map_err(|e| vec![Problem::new("file", "file", io(&e, &path))])
                .and_then(|t| Flow::from_json(&t)),
        )
    }
}
