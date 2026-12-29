//! Copies in the default store that nothing here points to any more (ADR-039, amended): a derived file is thrown away
//! with its memo folder, a dataset's export or a fine-tuned model is deleted, a recording leaves the catalogue, and
//! the copy that was moved to the store stays behind. [`find`] lists those; [`remove`] deletes them, only when asked.
//!
//! A copy is a leftover only when all of these hold:
//! - this home put it there: it's in `<home>/offloaded.txt`, which [`note`] writes at every upload. The store can hold
//!   other computers' copies in the same folders, and nothing in a copy says whose it is, so a copy without a record
//!   is counted (`unknown`) and never deleted;
//! - its file isn't here, nor the `.<name>.remote` that says it moved;
//! - no row of the catalogue names the file it's a copy of, nor (for a derived file) the step result it's part of;
//! - for a dataset or a fine-tuned model, its folder is gone too.
//!
//! When the store or the catalogue can't be read, nothing is listed and nothing is deleted.

use std::collections::{BTreeMap, HashSet};
use std::io::Write;

use super::*;
use crate::db;
use fusion_catalogue::Store;

/// The copies this home made in stores, one address a line.
pub const RECORD: &str = "offloaded.txt";

/// One copy nothing points to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Copy {
    pub part: &'static str,
    /// Where it is in the store (`remote:path`).
    pub remote: String,
    /// Its path below the part.
    pub rel: String,
    pub bytes: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Leftovers {
    pub store: Option<String>,
    pub copies: Vec<Copy>,
    /// Copies this computer has no record of making: another computer's, or made before the record was kept.
    pub unknown: u64,
    pub unknown_bytes: u64,
}

impl Leftovers {
    pub fn bytes(&self) -> u64 {
        self.copies.iter().map(|c| c.bytes).sum()
    }

    pub fn to_py(&self) -> Py {
        let mut by: BTreeMap<&'static str, (i64, u64)> = BTreeMap::new();
        for c in &self.copies {
            let e = by.entry(c.part).or_default();
            e.0 += 1;
            e.1 += c.bytes;
        }
        dict([
            ("store", self.store.as_deref().map_or(Py::None, s)),
            ("files", int(self.copies.len() as i64)),
            ("bytes", int(self.bytes() as i64)),
            (
                "parts",
                Py::List(
                    by.into_iter()
                        .map(|(p, (n, b))| {
                            dict([("name", s(p)), ("files", int(n)), ("bytes", int(b as i64))])
                        })
                        .collect(),
                ),
            ),
            (
                "items",
                Py::List(
                    self.copies
                        .iter()
                        .take(200)
                        .map(|c| {
                            dict([
                                ("part", s(c.part)),
                                ("path", s(c.rel.as_str())),
                                ("bytes", int(c.bytes as i64)),
                            ])
                        })
                        .collect(),
                ),
            ),
            ("unknown", int(self.unknown as i64)),
            ("unknown_bytes", int(self.unknown_bytes as i64)),
        ])
    }
}

/// Written before an upload, so a copy can always be found again (a line for a copy that failed does no harm).
pub(super) fn note(home: &Path, remote: &str) -> Result<()> {
    let p = home.join(RECORD);
    let mut f = std::fs::File::options()
        .create(true)
        .append(true)
        .open(&p)
        .map_err(|e| os_error(&e, &p))?;
    writeln!(f, "{remote}").map_err(|e| os_error(&e, &p))
}

/// The copies this home made: the record, and what the files moved from here say (from before the record was kept).
fn made_here(c: &ST::Ctx, ps: &[Part]) -> HashSet<String> {
    let mut out: HashSet<String> = std::fs::read_to_string(c.home.join(RECORD))
        .unwrap_or_default()
        .lines()
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect();
    let mut old = Vec::new();
    for f in ps
        .iter()
        .filter(|p| p.how == How::Offload)
        .flat_map(|p| files(&p.dir))
    {
        let name = f
            .path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        if let Some(real) = name
            .strip_prefix('.')
            .and_then(|n| n.strip_suffix(".remote"))
            && let Some((remote, _, _)) = read_sidecar(&f.path.with_file_name(real))
            && remote.contains(&format!("{PREFIX}/"))
            && !out.contains(&remote)
        {
            old.push(remote.clone());
            out.insert(remote);
        }
    }
    for r in old {
        // (not written down: found again from the same file next time)
        let _ = note(c.home, &r);
    }
    out
}

/// Whether a row of the catalogue names this file, or the step result it belongs to.
fn has_row(st: &Store, path: &Path, rel: &str) -> Result<bool> {
    let p = path.to_string_lossy();
    if db::one(
        st,
        "SELECT 1 AS x FROM media WHERE path = ? LIMIT 1",
        &[s(p.as_ref())],
    )?
    .is_some()
    {
        return Ok(true);
    }
    let resources = db::one(
        st,
        "SELECT 1 AS x FROM sqlite_master WHERE type = 'table' AND name = 'derivatives'",
        &[],
    )?;
    if resources.is_none() {
        return Ok(false);
    }
    let memo = memo_of(path).unwrap_or_default();
    Ok(db::one(
        st,
        "SELECT 1 AS x WHERE EXISTS (SELECT 1 FROM resources WHERE path = ?) OR EXISTS (SELECT 1 FROM derivatives \
         WHERE file IN (?, ?)) OR (? != '' AND EXISTS (SELECT 1 FROM derivatives WHERE memo = ?))",
        &[s(p.as_ref()), s(p.as_ref()), s(rel), s(memo.as_str()), s(memo.as_str())],
    )?
    .is_some())
}

/// The path below its part, when it's one: plain parts only (nothing absolute, no `..`).
fn plain(rel: &str) -> bool {
    !rel.is_empty()
        && Path::new(rel)
            .components()
            .all(|c| matches!(c, std::path::Component::Normal(_)))
}

fn wanted(st: &Store, part: &Part, rel: &str) -> Result<bool> {
    let path = part.dir.join(rel);
    if path.exists() {
        return Ok(true);
    }
    match part.name {
        // the row says whether the recording is still in the catalogue; the file here is gone either way
        "inbox" => {
            let real = fusion_config::homeplace::real(&part.dir).map(|d| d.join(rel));
            Ok(has_row(st, &path, rel)?
                || match real {
                    Ok(r) => has_row(st, &r, rel)?,
                    Err(_) => sidecar(&path).is_some_and(|p| p.exists()),
                })
        }
        "derived" | "made" => {
            Ok(sidecar(&path).is_some_and(|p| p.exists()) || has_row(st, &path, rel)?)
        }
        _ => Ok(path.parent().is_none_or(Path::exists)),
    }
}

/// The copies in the default store that nothing here points to.
pub fn find(c: &ST::Ctx, st: &Store) -> Result<Leftovers> {
    // (listed also with moving switched off: what was moved before is still there)
    let set = crate::py::str_or_empty(c.cfg.get("archive_store"));
    let set = set.trim();
    if !ST::is_remote(set, None) {
        return Ok(Leftovers::default());
    }
    let mut out = Leftovers {
        store: Some(set.to_string()),
        ..Leftovers::default()
    };
    let ps = parts(c);
    let ours = made_here(c, &ps);
    for part in ps.iter().filter(|p| p.how == How::Offload) {
        let root = under(set, &format!("{PREFIX}/{}", part.name));
        let ran = ST::run(
            c,
            &["lsjson", "-R", "--files-only", "--no-mimetype", &root],
            3600.0,
            false,
            Some("leftovers"),
        )?;
        if ran.code != Some(0) {
            // rclone's own code for a folder that isn't there: nothing was ever moved to this part
            if ran.code == Some(3) {
                continue;
            }
            return Err(ST::rclone_error(format!(
                "{set} couldn't be listed, so nothing was looked at: {}",
                ran.stderr.lines().last().unwrap_or_default().trim()
            )));
        }
        let listed: Value = serde_json::from_str(ran.stdout.trim())
            .map_err(|e| value_error(format!("{set}'s listing couldn't be read: {e}")))?;
        for f in listed.as_array().into_iter().flatten() {
            let Some(rel) = f.get("Path").and_then(Value::as_str).filter(|r| plain(r)) else {
                continue;
            };
            let bytes = f.get("Size").and_then(Value::as_u64).unwrap_or(0);
            let remote = format!("{root}/{rel}");
            if !ours.contains(&remote) {
                out.unknown += 1;
                out.unknown_bytes += bytes;
            } else if !wanted(st, part, rel)? {
                out.copies.push(Copy {
                    part: part.name,
                    remote,
                    rel: rel.to_string(),
                    bytes,
                });
            }
        }
    }
    Ok(out)
}

/// The leftovers found now, deleted from the store. Looked for again first, so a file that came back since the list was
/// shown keeps its copy.
pub fn remove(c: &ST::Ctx, st: &Store) -> Result<Leftovers> {
    let mut found = find(c, st)?;
    let Some(store) = found.store.clone() else {
        return Ok(found);
    };
    let root = under(&store, PREFIX);
    let all = std::mem::take(&mut found.copies);
    for some in all.chunks(500) {
        let list = c
            .home
            .join(format!(".leftovers-{}.txt", std::process::id()));
        let text: String = some
            .iter()
            .map(|x| format!("{}/{}\n", x.part, x.rel))
            .collect();
        std::fs::write(&list, text).map_err(|e| os_error(&e, &list))?;
        let done = ST::run(
            c,
            &["delete", &root, "--files-from-raw", &list.to_string_lossy()],
            24.0 * 3600.0,
            true,
            Some("leftovers"),
        );
        let _ = std::fs::remove_file(&list);
        done?;
        for x in some {
            // (a recording that left the catalogue leaves its note here)
            if let Some(p) = parts(c).iter().find(|p| p.name == x.part)
                && let Some(side) = sidecar(&p.dir.join(&x.rel))
            {
                let _ = std::fs::remove_file(side);
            }
            found.copies.push(x.clone());
        }
    }
    if !found.copies.is_empty() {
        let gone: HashSet<&str> = found.copies.iter().map(|x| x.remote.as_str()).collect();
        let p = c.home.join(RECORD);
        let left: String = std::fs::read_to_string(&p)
            .unwrap_or_default()
            .lines()
            .filter(|l| !gone.contains(l))
            .map(|l| format!("{l}\n"))
            .collect();
        std::fs::write(&p, left).map_err(|e| os_error(&e, &p))?;
        crate::logs::info(&format!(
            "storage: {} leftover copies deleted from {store}, {}",
            found.copies.len(),
            gb(found.bytes())
        ));
    }
    Ok(found)
}
