//! What's in a folder, as it is on the disk, with what Fusion knows of each file.

use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use fusion_catalogue::Store;
use fusion_config::Result;
use fusion_reads::db;
use fusion_reads::outputs::outputs;
use fusion_reads::py::{int, s, str_or_empty};
use fusion_reads::sources::{ext_of, kind_of_ext};
use pycompat::Dict;
use serde_json::{Value, json};

use crate::roots::{Place, Roots, name_of, os};
use crate::{schema, star, versions};

/// The most entries of a folder in one answer.
pub const PAGE: usize = 500;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Sort {
    #[default]
    Name,
    /// The last changed first.
    Changed,
    /// The largest first.
    Size,
}

impl Sort {
    pub fn parse(t: &str) -> Sort {
        match t {
            "changed" => Sort::Changed,
            "size" => Sort::Size,
            _ => Sort::Name,
        }
    }
}

#[derive(Debug, Clone)]
struct Here {
    path: PathBuf,
    name: String,
    dir: bool,
    size: Option<u64>,
    changed: Option<f64>,
}

fn stat(h: &mut Here) {
    if let Ok(m) = std::fs::metadata(&h.path) {
        h.size = (!h.dir).then_some(m.len());
        h.changed = m
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs_f64());
    }
}

/// Names as people order them: case aside, and `Scan 9` before `Scan 10`.
fn order(name: &str) -> Vec<(u8, u64, String)> {
    let mut out: Vec<(u8, u64, String)> = Vec::new();
    for c in name.to_lowercase().chars() {
        match (c.to_digit(10), out.last_mut()) {
            (Some(d), Some((0, n, _))) => *n = n.saturating_mul(10).saturating_add(u64::from(d)),
            (Some(d), _) => out.push((0, u64::from(d), String::new())),
            (None, Some((1, _, t))) => t.push(c),
            (None, _) => out.push((1, 0, c.to_string())),
        }
    }
    out
}

/// What Fusion knows of the file at a path: its row, as a recording or as any other file.
fn known(st: &Store, resources: bool, path: &str) -> Result<Option<(String, Dict)>> {
    if let Some(r) = db::one(
        st,
        "SELECT id, COALESCE(NULLIF(title, ''), '') AS title, duration, has_video FROM media WHERE path = ?",
        &[s(path)],
    )? {
        return Ok(Some((format!("m{}", db::at(&r, "id").to_str()), r)));
    }
    if !resources {
        return Ok(None);
    }
    Ok(db::one(
        st,
        "SELECT id, COALESCE(title, '') AS title, kind, (SELECT d.id FROM derivatives d WHERE d.resource_id = resources.id \
         AND d.kind IN ('thumb', 'keyframe', 'page_image') AND d.file IS NOT NULL ORDER BY CASE d.kind WHEN 'thumb' THEN 0 \
         WHEN 'page_image' THEN 1 ELSE 2 END, d.t0, d.page, d.id LIMIT 1) AS shot FROM resources WHERE path = ?",
        &[s(path)],
    )?
    .map(|r| (format!("x{}", db::at(&r, "id").to_str()), r)))
}

fn show(st: &Store, resources: bool, h: &Here) -> Result<Value> {
    let path = h.path.to_string_lossy();
    let mut v = json!({
        "path": path, "name": h.name, "folder": h.dir, "size": h.size, "changed": h.changed,
        "kind": if h.dir { "folder" } else { kind_of_ext(&ext_of(&h.name)) },
        "ref": Value::Null, "title": "", "starred": false, "image": Value::Null,
    });
    let which = if h.dir {
        if schema::here(st)? {
            db::one(
                st,
                "SELECT id FROM files_folders WHERE path = ?",
                &[s(&*path)],
            )?
            .map(|r| format!("folder:{}", db::at(&r, "id").to_str()))
        } else {
            None
        }
    } else if let Some((which, r)) = known(st, resources, &path)? {
        v["title"] = json!(str_or_empty(db::at(&r, "title")));
        if let Some(id) = which.strip_prefix('m') {
            v["duration"] = pycompat::to_json(db::at(&r, "duration"));
            if db::i(db::at(&r, "has_video")) == Some(1) {
                v["kind"] = json!("video");
                v["image"] = json!(format!("/api/files/{id}/poster.jpg"));
            }
        } else if v["kind"] == "image" {
            v["image"] = json!(format!("/api/resources/{which}/file"));
        } else if let Some(d) = db::i(db::at(&r, "shot")) {
            v["image"] = json!(format!("/api/resources/{which}/derivatives/{d}/file"));
        }
        Some(which)
    } else {
        None
    };
    if let Some(w) = which {
        v["starred"] = json!(star::is(st, &w)?);
        v["ref"] = json!(w);
    }
    Ok(v)
}

/// A folder's own row: what the page's title and path are made of.
fn trail(p: &Place) -> Vec<Value> {
    let mut out = vec![json!({"name": p.root.name, "path": p.root.path})];
    let mut at = p.root.path.clone();
    for c in p
        .path
        .strip_prefix(&p.root.path)
        .unwrap_or(Path::new(""))
        .components()
    {
        at.push(c);
        out.push(json!({"name": name_of(&at), "path": at}));
    }
    out
}

/// What's in a folder: folders first, then files. Hidden files and links aren't shown, nor the transcripts Fusion wrote
/// beside a recording (they go where it goes, and `transcripts` says how many there are).
pub fn folder(st: &Store, roots: &Roots, p: &Place, sort: Sort, from: usize) -> Result<Value> {
    let read = std::fs::read_dir(&p.path).map_err(|e| os(&e, &name_of(&p.path)))?;
    let mut all: Vec<Here> = Vec::new();
    for e in read.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let Ok(t) = e.file_type() else { continue };
        if name.starts_with('.') || t.is_symlink() || !(t.is_dir() || t.is_file()) {
            continue;
        }
        let path = p.path.join(&name);
        if t.is_dir() && roots.is_home(&path) {
            continue;
        }
        all.push(Here {
            path,
            name,
            dir: t.is_dir(),
            size: None,
            changed: None,
        });
    }
    let ours: std::collections::HashSet<PathBuf> = all
        .iter()
        .filter(|h| !h.dir && matches!(kind_of_ext(&ext_of(&h.name)), "audio" | "video"))
        .flat_map(|h| outputs(&h.path).into_iter().map(|(_, o)| o))
        .collect();
    let before = all.len();
    all.retain(|h| !ours.contains(&h.path));
    let hidden = before - all.len();
    if sort != Sort::Name {
        all.iter_mut().for_each(stat);
    }
    all.sort_by_cached_key(|h| (!h.dir, order(&h.name), h.name.clone()));
    match sort {
        Sort::Name => {}
        Sort::Changed => all.sort_by(|a, b| {
            b.dir.cmp(&a.dir).then(
                b.changed
                    .unwrap_or(0.0)
                    .total_cmp(&a.changed.unwrap_or(0.0)),
            )
        }),
        Sort::Size => all.sort_by(|a, b| b.dir.cmp(&a.dir).then(b.size.cmp(&a.size))),
    }
    let total = all.len();
    let resources = fusion_resources::schema::here(st)?.present();
    let mut items = Vec::new();
    for h in all.iter_mut().skip(from).take(PAGE) {
        if sort == Sort::Name {
            stat(h);
        }
        items.push(show(st, resources, h)?);
    }
    let me = show(
        st,
        resources,
        &Here {
            name: name_of(&p.path),
            path: p.path.clone(),
            dir: true,
            size: None,
            changed: None,
        },
    )?;
    Ok(json!({
        "path": p.path, "name": if p.is_root() { p.root.name.clone() } else { name_of(&p.path) },
        "ref": me["ref"], "starred": me["starred"], "root": p.is_root(), "trail": trail(p),
        "items": items, "total": total, "from": from, "transcripts": hidden,
    }))
}

/// The most folders [`every`] answers with, and how deep it looks: enough to pick from, whatever is watched.
const FOLDERS: usize = 2_000;
const DEEP: usize = 6;

/// The folders to pick one from, nearest the top first: `{path, name, in}` (`in`: the folders it's in, `Trip › May`).
pub fn every(roots: &Roots) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::new();
    let mut next: Vec<(PathBuf, String, String)> = roots
        .all
        .iter()
        .filter(|r| r.real.is_some())
        .map(|r| (r.path.clone(), r.name.clone(), String::new()))
        .collect();
    for _ in 0..=DEEP {
        let mut below = Vec::new();
        for (path, name, inside) in next {
            if out.len() >= FOLDERS {
                return out;
            }
            let under = if inside.is_empty() {
                name.clone()
            } else {
                format!("{inside} › {name}")
            };
            let mut here: Vec<(PathBuf, String)> = std::fs::read_dir(&path)
                .into_iter()
                .flatten()
                .flatten()
                .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
                .map(|e| (e.path(), e.file_name().to_string_lossy().into_owned()))
                .filter(|(p, n)| !n.starts_with('.') && !roots.is_home(p))
                .collect();
            here.sort_by_cached_key(|(_, n)| order(n));
            below.extend(here.into_iter().map(|(p, n)| (p, n, under.clone())));
            out.push(json!({"path": path, "name": name, "in": inside}));
        }
        next = below;
    }
    out
}

/// One file or folder, with its earlier versions.
pub fn one(st: &Store, p: &Place) -> Result<Value> {
    let mut h = Here {
        name: name_of(&p.path),
        path: p.path.clone(),
        dir: p.path.is_dir(),
        size: None,
        changed: None,
    };
    stat(&mut h);
    let mut v = show(st, fusion_resources::schema::here(st)?.present(), &h)?;
    if h.dir {
        // (what's linked with it is asked for by its id, and it can be linked)
        v["ref"] = json!(format!("folder:{}", crate::star::folder_id(st, &p.path)?));
    }
    v["trail"] = json!(trail(p));
    v["versions"] = json!(versions::list(st, &p.path)?);
    Ok(v)
}

/// The path of a file in the library.
pub fn path_of(st: &Store, which: &str) -> Result<Option<PathBuf>> {
    let id = |t: &str| t.parse::<i64>().ok();
    if let Some(n) = which.strip_prefix("folder:").and_then(id) {
        return star::folder_path(st, n);
    }
    let sql = match which.get(..1) {
        Some("m") => "SELECT path FROM media WHERE id = ?",
        Some("x") if fusion_resources::schema::here(st)?.present() => {
            "SELECT COALESCE(m.path, r.path) AS path FROM resources r LEFT JOIN media m ON m.id = r.media_id WHERE r.id = ?"
        }
        _ => return Ok(None),
    };
    let Some(n) = which.get(1..).and_then(id) else {
        return Ok(None);
    };
    Ok(db::one(st, sql, &[int(n)])?
        .map(|r| str_or_empty(db::at(&r, "path")))
        .filter(|p| !p.is_empty())
        .map(PathBuf::from))
}

/// Everything starred that's still there, the newest star first. What isn't in one of the folders (a letter in a
/// mailbox, a file on a cloud drive) is here too, without its path to act on.
pub fn starred(st: &Store, roots: &Roots) -> Result<Vec<Value>> {
    let resources = fusion_resources::schema::here(st)?.present();
    let mut out = Vec::new();
    for w in star::all(st)? {
        if crate::trash::is(st, &w)? {
            continue;
        }
        let path = path_of(st, &w)?;
        if let Some(Ok(p)) = path.as_ref().map(|p| roots.place(&p.to_string_lossy())) {
            let mut h = Here {
                name: name_of(&p.path),
                path: p.path.clone(),
                dir: p.path.is_dir(),
                size: None,
                changed: None,
            };
            stat(&mut h);
            let mut v = show(st, resources, &h)?;
            v["ref"] = json!(w);
            v["starred"] = json!(true);
            v["in"] = json!(
                p.path
                    .parent()
                    .filter(|d| *d != p.root.path)
                    .map_or(p.root.name.clone(), name_of)
            );
            out.push(v);
        } else if !w.starts_with("folder:") {
            let r = match w.strip_prefix('x') {
                Some(n) => db::one(
                    st,
                    "SELECT COALESCE(NULLIF(title, ''), name, '') AS name, kind, size FROM resources WHERE id = ? AND state != 'trashed'",
                    &[s(n)],
                )?,
                None => db::one(
                    st,
                    "SELECT COALESCE(NULLIF(title, ''), name, '') AS name, 'audio' AS kind, size FROM media WHERE id = ?",
                    &[s(w.trim_start_matches('m'))],
                )?,
            };
            if let Some(r) = r {
                out.push(json!({
                    "path": Value::Null, "name": str_or_empty(db::at(&r, "name")), "folder": false,
                    "kind": str_or_empty(db::at(&r, "kind")), "size": db::i(db::at(&r, "size")), "changed": Value::Null,
                    "ref": w, "title": "", "starred": true, "image": Value::Null,
                }));
            }
        }
    }
    Ok(out)
}
