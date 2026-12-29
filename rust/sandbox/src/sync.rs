//! Moving a sandbox's folders to a node and back (ADR-100): a folder goes as a tar (only the files the plan needs
//! when it names them), kept on the node by a fingerprint of its names, sizes and times so an unchanged folder is
//! sent once; after the run, what the VM wrote in a writable folder (new, changed and deleted files) comes back.
//! Paths in an archive are checked when unpacked (no `..`, no absolute paths), and symbolic links are left out.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::time::UNIX_EPOCH;

use fusion_crypt::door;
use sha2::{Digest, Sha256};

/// A file's size and modified time (ns), by its path under the folder (`/`-separated).
pub type Manifest = BTreeMap<String, (u64, u128)>;

fn rel_text(p: &Path) -> Option<String> {
    let mut parts = Vec::new();
    for c in p.components() {
        match c {
            Component::Normal(s) => parts.push(s.to_str()?.to_string()),
            _ => return None,
        }
    }
    Some(parts.join("/"))
}

/// The files under `dir` (regular files only; links are left out), skipping top-level names in `skip`; with
/// `only`, just those paths.
pub fn manifest(dir: &Path, only: &[String], skip: &[&str]) -> Manifest {
    let mut out = Manifest::new();
    if !only.is_empty() {
        for name in only {
            let Some(rel) = rel_text(Path::new(name)) else {
                continue;
            };
            if let Ok(m) = std::fs::symlink_metadata(dir.join(&rel))
                && m.is_file()
            {
                out.insert(rel.clone(), stamp(&dir.join(rel), &m));
            }
        }
        return out;
    }
    let mut stack = vec![PathBuf::new()];
    while let Some(sub) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(dir.join(&sub)) else {
            continue;
        };
        for e in rd.flatten() {
            let name = e.file_name();
            if sub.as_os_str().is_empty() && skip.iter().any(|s| name == **s) {
                continue;
            }
            let rel = sub.join(&name);
            let Ok(m) = std::fs::symlink_metadata(e.path()) else {
                continue;
            };
            if m.is_dir() {
                stack.push(rel);
            } else if m.is_file()
                && let Some(t) = rel_text(&rel)
            {
                out.insert(t, stamp(&e.path(), &m));
            }
        }
    }
    out
}

/// (a file of Fusion's that's locked goes as its contents: the other machine has no key for it)
fn stamp(p: &Path, m: &std::fs::Metadata) -> (u64, u128) {
    let t = m
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos());
    let size = if door::has_key() {
        door::open(p).and_then(|c| c.len()).unwrap_or(m.len())
    } else {
        m.len()
    };
    (size, t)
}

/// A folder's fingerprint: its files' names, sizes and times (not their bytes: fast on big folders).
pub fn fingerprint(m: &Manifest) -> String {
    let mut h = Sha256::new();
    for (k, (size, t)) in m {
        h.update(k.as_bytes());
        h.update([0]);
        h.update(size.to_le_bytes());
        h.update(t.to_le_bytes());
    }
    let d = h.finalize();
    d.iter().take(16).map(|b| format!("{b:02x}")).collect()
}

/// The total size of a manifest's files.
pub fn size(m: &Manifest) -> u64 {
    m.values().map(|(s, _)| *s).sum()
}

/// Writes `files` (paths under `dir`) as a tar. Executable bits are kept.
pub fn pack<'a, W: Write>(
    dir: &Path,
    files: impl IntoIterator<Item = &'a String>,
    out: W,
) -> Result<W, String> {
    let mut b = tar::Builder::new(out);
    b.follow_symlinks(false);
    for rel in files {
        let p = dir.join(rel);
        let said = |e: std::io::Error| format!("{}: {e}", p.display());
        match door::open(&p).map_err(said)? {
            door::Contents::Plain(mut f) => b.append_file(rel, &mut f).map_err(said)?,
            mut locked => {
                let mut h = tar::Header::new_gnu();
                h.set_metadata(&std::fs::metadata(&p).map_err(said)?);
                h.set_size(locked.len().map_err(said)?);
                b.append_data(&mut h, rel, &mut locked).map_err(said)?;
            }
        }
    }
    b.into_inner().map_err(|e| e.to_string())
}

/// Unpacks a tar into `dir` (made if needed): only plain files and folders, only under `dir`. Returns the paths
/// written.
pub fn unpack<R: Read>(input: R, dir: &Path) -> Result<Vec<String>, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let mut a = tar::Archive::new(input);
    a.set_preserve_permissions(true);
    a.set_preserve_mtime(true);
    let mut wrote = Vec::new();
    for e in a.entries().map_err(|e| e.to_string())? {
        let mut e = e.map_err(|e| e.to_string())?;
        let kind = e.header().entry_type();
        if !(kind.is_file() || kind.is_dir()) {
            continue;
        }
        let path = e.path().map_err(|e| e.to_string())?.to_path_buf();
        let Some(rel) = rel_text(&path) else {
            return Err(format!(
                "a path in the archive isn't allowed: {}",
                path.display()
            ));
        };
        if rel.is_empty() {
            continue;
        }
        let to = dir.join(&rel);
        if kind.is_dir() {
            std::fs::create_dir_all(&to).map_err(|e| format!("{}: {e}", to.display()))?;
            continue;
        }
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        }
        // a link put there by someone else is replaced, never followed
        if std::fs::symlink_metadata(&to).is_ok_and(|m| m.file_type().is_symlink()) {
            let _ = std::fs::remove_file(&to);
        }
        e.unpack(&to)
            .map_err(|err| format!("{}: {err}", to.display()))?;
        wrote.push(rel);
    }
    Ok(wrote)
}

/// What changed between two manifests: written (new or changed) and deleted paths.
pub fn changes(before: &Manifest, after: &Manifest) -> (Vec<String>, Vec<String>) {
    let written = after
        .iter()
        .filter(|(k, v)| before.get(*k) != Some(*v))
        .map(|(k, _)| k.clone())
        .collect();
    let deleted = before
        .keys()
        .filter(|k| !after.contains_key(*k))
        .cloned()
        .collect();
    (written, deleted)
}

/// Removes paths under `dir` (checked to stay under it).
pub fn delete(dir: &Path, paths: &[String]) {
    for p in paths {
        if let Some(rel) = rel_text(Path::new(p))
            && !rel.is_empty()
        {
            let _ = std::fs::remove_file(dir.join(rel));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("fsb-sync-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let _ = std::fs::create_dir_all(&d);
        d
    }

    #[test]
    fn a_folder_goes_and_its_changes_come_back() {
        let src = scratch("src");
        let _ = std::fs::create_dir_all(src.join("sub"));
        let _ = std::fs::write(src.join("a.txt"), "a");
        let _ = std::fs::write(src.join("sub/b.txt"), "bb");
        let _ = std::fs::create_dir_all(src.join("rpc"));
        let _ = std::fs::write(src.join("rpc/1.req"), "x");
        let m = manifest(&src, &[], &["rpc"]);
        assert_eq!(
            m.keys().cloned().collect::<Vec<_>>(),
            vec!["a.txt", "sub/b.txt"]
        );
        assert_eq!(size(&m), 3);
        let fp = fingerprint(&m);
        assert_eq!(fp, fingerprint(&manifest(&src, &[], &["rpc"])));
        let tar = pack(&src, m.keys(), Vec::new()).unwrap_or_default();
        let dst = scratch("dst");
        let wrote = unpack(&tar[..], &dst).unwrap_or_default();
        assert_eq!(wrote.len(), 2);
        assert_eq!(
            std::fs::read_to_string(dst.join("sub/b.txt"))
                .ok()
                .as_deref(),
            Some("bb")
        );
        // the VM writes there
        let before = manifest(&dst, &[], &[]);
        let _ = std::fs::write(dst.join("c.txt"), "new");
        let _ = std::fs::remove_file(dst.join("a.txt"));
        let after = manifest(&dst, &[], &[]);
        let (w, d) = changes(&before, &after);
        assert_eq!(
            (w, d.clone()),
            (vec!["c.txt".to_string()], vec!["a.txt".to_string()])
        );
        delete(&src, &d);
        assert!(!src.join("a.txt").exists());
        // only some files
        let m = manifest(
            &src,
            &["sub/b.txt".to_string(), "../etc/passwd".to_string()],
            &[],
        );
        assert_eq!(m.len(), 1);
        let _ = std::fs::remove_dir_all(&src);
        let _ = std::fs::remove_dir_all(&dst);
    }

    #[test]
    fn archives_cant_write_outside_the_folder() {
        let mut b = tar::Builder::new(Vec::new());
        let mut h = tar::Header::new_gnu();
        h.set_size(1);
        h.set_mode(0o644);
        h.set_entry_type(tar::EntryType::Regular);
        // set the name by hand: the builder refuses `..` itself
        let name = b"../evil.txt";
        if let Some(gnu) = h.as_gnu_mut() {
            gnu.name[..name.len()].copy_from_slice(name);
        }
        h.set_cksum();
        let _ = b.append(&h, &b"x"[..]);
        let bytes = b.into_inner().unwrap_or_default();
        let dst = scratch("evil");
        assert!(unpack(&bytes[..], &dst).is_err());
        assert!(!dst.parent().is_some_and(|p| p.join("evil.txt").exists()));
        let _ = std::fs::remove_dir_all(&dst);
    }
}
