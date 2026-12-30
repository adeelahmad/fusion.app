//! Folders on this computer that Ask may read, and only those: searched with ripgrep's own crates (its
//! regex engine, smart case, its .gitignore and hidden-file rules, binary files skipped), files read in
//! pages of lines. Every path is resolved (links followed) before it's checked against the allowlist, so
//! nothing outside it can be reached; secret-looking files and pytts's own home are never read.

use std::path::{Component, Path, PathBuf};

use grep_regex::RegexMatcherBuilder;
use grep_searcher::sinks::UTF8;
use grep_searcher::{BinaryDetection, SearcherBuilder};
use ignore::WalkBuilder;
use serde::Serialize;

use crate::settings::{FileCaps, FolderSetting};

/// The allowlist, resolved.
#[derive(Debug, Clone)]
pub struct Folders {
    pub list: Vec<(FolderSetting, PathBuf)>,
    pub caps: FileCaps,
    /// pytts's home: never read, even inside an allowed folder.
    pub pytts_home: PathBuf,
    /// Folders inside pytts's home that may be read all the same: a conversation's own attachments.
    pub exempt: Vec<PathBuf>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct FileHit {
    pub folder: String,
    /// The path inside its folder.
    pub path: String,
    pub line: u64,
    pub text: String,
}

/// Names that hold keys and passwords: never read.
pub fn secret_name(path: &Path) -> bool {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    name == ".env"
        || name.starts_with(".env.")
        || name.starts_with("id_rsa")
        || name.starts_with("id_ed25519")
        || name.starts_with("id_ecdsa")
        || name.starts_with("id_dsa")
        || [".netrc", ".pgpass", ".npmrc", ".pypirc", ".git-credentials", "credentials", "credentials.json", "secrets.yml", "secrets.yaml", "secrets.json", "web.token", "ask-secrets.json"].contains(&name.as_str())
        || ["pem", "key", "p12", "pfx", "kdbx", "keychain", "keychain-db", "gpg", "asc", "jks", "keystore"].contains(&ext.as_str())
        || path.components().any(|c| matches!(c, Component::Normal(n) if [".ssh", ".gnupg", ".aws", ".kube", ".docker"].contains(&n.to_string_lossy().as_ref())))
}

/// A file's contents: an attachment is locked when the library is. A file of the person's own that only looks locked is
/// read as it is.
pub(crate) fn opened(p: &Path) -> std::io::Result<fusion_crypt::door::Contents> {
    fusion_crypt::door::open(p)
        .or_else(|_| std::fs::File::open(p).map(fusion_crypt::door::Contents::Plain))
}

/// How long its contents are.
pub(crate) fn length(p: &Path) -> u64 {
    opened(p).and_then(|c| c.len()).unwrap_or(0)
}

impl Folders {
    pub fn new(list: &[FolderSetting], caps: &FileCaps, pytts_home: &Path) -> Folders {
        let resolved = list
            .iter()
            .filter_map(|f| std::fs::canonicalize(&f.path).ok().map(|p| (f.clone(), p)))
            .collect();
        Folders {
            list: resolved,
            caps: caps.clone(),
            pytts_home: std::fs::canonicalize(pytts_home)
                .unwrap_or_else(|_| pytts_home.to_path_buf()),
            exempt: Vec::new(),
        }
    }

    /// The same folders, plus a conversation's own: folders the person added to it (absolute paths), and
    /// its attachments (inside pytts's home, readable as `attachments`). A folder that's gone, or that
    /// is the whole disk, is left out.
    pub fn with_chat(mut self, dirs: &[String], attachments: Option<&Path>) -> Folders {
        let mut taken: Vec<String> = self.list.iter().map(|(f, _)| f.label.clone()).collect();
        for (i, d) in dirs.iter().enumerate() {
            let Ok(real) = std::fs::canonicalize(d) else {
                continue;
            };
            if !real.is_dir()
                || real.parent().is_none()
                || self.list.iter().any(|(_, p)| *p == real)
            {
                continue;
            }
            let base = real
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| format!("folder{}", i + 1));
            let mut label = base.clone();
            let mut k = 2;
            while taken.contains(&label) {
                label = format!("{base}-{k}");
                k += 1;
            }
            taken.push(label.clone());
            self.list.push((
                FolderSetting {
                    id: format!("chat{}", i + 1),
                    path: real.to_string_lossy().into(),
                    label,
                },
                real,
            ));
        }
        if let Some(a) = attachments
            && let Ok(real) = std::fs::canonicalize(a)
            && real.is_dir()
        {
            self.exempt.push(real.clone());
            self.list.push((
                FolderSetting {
                    id: "attachments".into(),
                    path: real.to_string_lossy().into(),
                    label: "attachments".into(),
                },
                real,
            ));
        }
        self
    }

    /// Inside pytts's home and not one of the exempt folders: never read.
    pub fn private(&self, real: &Path) -> bool {
        real.starts_with(&self.pytts_home) && !self.exempt.iter().any(|e| real.starts_with(e))
    }

    /// Only the folders a question chose (by id).
    pub fn only(&self, ids: &[String]) -> Folders {
        Folders {
            list: self
                .list
                .iter()
                .filter(|(f, _)| ids.contains(&f.id))
                .cloned()
                .collect(),
            caps: self.caps.clone(),
            pytts_home: self.pytts_home.clone(),
            exempt: self.exempt.clone(),
        }
    }

    pub fn describe(&self) -> String {
        self.list
            .iter()
            .map(|(f, p)| format!("{} ({}: {})", f.label, f.id, p.display()))
            .collect::<Vec<_>>()
            .join("; ")
    }

    fn by_name(&self, which: &str) -> Option<&(FolderSetting, PathBuf)> {
        let w = which.trim();
        self.list
            .iter()
            .find(|(f, p)| f.id == w || f.label.eq_ignore_ascii_case(w) || p.to_string_lossy() == w)
    }

    /// A path as given (absolute, or inside a folder: "folder/inside" or just "inside" when there's one
    /// folder), resolved, and the folder it is in. An error when it is outside every folder.
    pub fn resolve(&self, given: &str) -> Result<(PathBuf, &(FolderSetting, PathBuf)), String> {
        let given = given.trim();
        if given.is_empty() {
            return Err("no path".into());
        }
        let candidates: Vec<PathBuf> = if Path::new(given).is_absolute() {
            vec![PathBuf::from(given)]
        } else {
            let mut c = Vec::new();
            if let Some((head, rest)) = given.split_once('/')
                && let Some((_, root)) = self.by_name(head)
            {
                c.push(root.join(rest));
            }
            if let Some((_, root)) = self.by_name(given) {
                c.push(root.clone());
            }
            for (_, root) in &self.list {
                c.push(root.join(given));
            }
            c
        };
        for c in candidates {
            let Ok(real) = std::fs::canonicalize(&c) else {
                continue;
            };
            if let Some(f) = self.list.iter().find(|(_, root)| real.starts_with(root)) {
                if self.private(&real) {
                    return Err("Fusion's own files aren't read".into());
                }
                if secret_name(&real) {
                    return Err(format!(
                        "{given} looks like it holds keys or passwords: not read"
                    ));
                }
                return Ok((real, f));
            }
        }
        Err(format!(
            "{given} isn't in the folders this question may read ({})",
            self.list
                .iter()
                .map(|(f, _)| f.label.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ))
    }

    pub fn inside(&self, real: &Path) -> String {
        self.list
            .iter()
            .find(|(_, root)| real.starts_with(root))
            .map(|(f, root)| {
                format!(
                    "{}/{}",
                    f.label,
                    real.strip_prefix(root).unwrap_or(real).display()
                )
            })
            .unwrap_or_else(|| real.display().to_string())
    }

    pub(crate) fn walker(&self, root: &Path) -> ignore::Walk {
        WalkBuilder::new(root)
            .follow_links(false)
            .max_filesize(Some(self.caps.max_file_kb * 1024))
            .build()
    }

    /// Each file that may be read in the folders (or one of them, or a subfolder) and that a glob takes, with its folder's
    /// name, until `f` says false: how many there were, and whether it stopped before the end.
    pub fn each(
        &self,
        glob: Option<&str>,
        within: Option<&str>,
        mut f: impl FnMut(&str, &Path) -> bool,
    ) -> Result<(usize, bool), String> {
        let roots: Vec<(String, PathBuf)> = match within.map(str::trim).filter(|w| !w.is_empty()) {
            Some(w) => {
                let (real, f) = self.resolve(w)?;
                vec![(f.0.label.clone(), real)]
            }
            None => self
                .list
                .iter()
                .map(|(f, p)| (f.label.clone(), p.clone()))
                .collect(),
        };
        let glob = glob.map(str::trim).filter(|g| !g.is_empty());
        let mut files = 0;
        for (label, root) in roots {
            let globber = match glob {
                Some(g) => Some(
                    ignore::overrides::OverrideBuilder::new(&root)
                        .add(g)
                        .and_then(|b| b.build())
                        .map_err(|e| format!("bad glob {g}: {e}"))?,
                ),
                None => None,
            };
            for entry in self.walker(&root) {
                let Ok(entry) = entry else { continue };
                if !entry.file_type().is_some_and(|t| t.is_file()) {
                    continue;
                }
                let path = entry.path();
                if secret_name(path) || self.private(path) {
                    continue;
                }
                if let Some(g) = &globber
                    && !g.matched(path, false).is_whitelist()
                {
                    continue;
                }
                if files == self.caps.max_files {
                    return Ok((files, true));
                }
                files += 1;
                if !f(&label, path) {
                    return Ok((files, true));
                }
            }
        }
        Ok((files, false))
    }

    /// Lines that match `pattern` (a regex, or plain text with `literal`), in the chosen folders (or one
    /// of them, or a subfolder), files filtered by a glob (`*.md`): at most the caps' results, three a file.
    pub fn search(
        &self,
        pattern: &str,
        literal: bool,
        glob: Option<&str>,
        within: Option<&str>,
    ) -> Result<(Vec<FileHit>, String), String> {
        if self.list.is_empty() {
            return Err("no folders were chosen for this question".into());
        }
        if pattern.trim().is_empty() {
            return Err("nothing to look for".into());
        }
        let matcher = RegexMatcherBuilder::new()
            .case_smart(true)
            .fixed_strings(literal)
            .build(pattern)
            .map_err(|e| format!("bad pattern: {e}"))?;
        let mut searcher = SearcherBuilder::new()
            .binary_detection(BinaryDetection::quit(b'\x00'))
            .line_number(true)
            .build();
        let mut hits = Vec::new();
        let (files, capped) = self.each(glob, within, |label, path| {
            let mut per_file = 0;
            let _ = searcher.search_path(
                &matcher,
                path,
                UTF8(|line, text| {
                    per_file += 1;
                    hits.push(FileHit {
                        folder: label.to_string(),
                        path: self.inside(path),
                        line,
                        text: crate::retry::short(text.trim_end(), 300),
                    });
                    Ok(per_file < 3 && hits.len() < self.caps.max_results)
                }),
            );
            hits.len() < self.caps.max_results
        })?;
        let note = if capped {
            format!(
                "(stopped at {} matches / {} files: narrow it with a glob or a subfolder)",
                hits.len(),
                files.min(self.caps.max_files)
            )
        } else {
            format!("({files} files looked at)")
        };
        Ok((hits, note))
    }

    /// Lines `start`.. of a file (1-based), at most the caps' lines.
    pub fn read(
        &self,
        given: &str,
        start: u64,
        lines: Option<usize>,
    ) -> Result<(String, String, bool), String> {
        let (real, _) = self.resolve(given)?;
        if !real.is_file() {
            return Err(format!(
                "{given} isn't a file (list_folder shows what's there)"
            ));
        }
        let size = length(&real);
        let cap = self.caps.max_file_kb * 1024;
        let bytes = {
            use std::io::Read;
            let mut f = opened(&real).map_err(|e| format!("can't open {given}: {e}"))?;
            let mut buf = Vec::new();
            f.by_ref()
                .take(cap)
                .read_to_end(&mut buf)
                .map_err(|e| format!("can't read {given}: {e}"))?;
            buf
        };
        if bytes.iter().take(8192).any(|b| *b == 0) {
            return Err(format!("{given} isn't text"));
        }
        let text = String::from_utf8_lossy(&bytes);
        let want = lines
            .unwrap_or(self.caps.max_read_lines)
            .clamp(1, self.caps.max_read_lines);
        let start = start.max(1);
        let mut out = Vec::new();
        let mut more = size > cap;
        for (i, l) in text.lines().enumerate() {
            let n = i as u64 + 1;
            if n < start {
                continue;
            }
            if out.len() >= want {
                more = true;
                break;
            }
            out.push(format!("{n}: {}", crate::retry::short(l, 1000)));
        }
        Ok((self.inside(&real), out.join("\n"), more))
    }

    /// What's in a folder (two levels down, at most 200 entries).
    pub fn list_folder(&self, given: Option<&str>) -> Result<String, String> {
        let roots: Vec<PathBuf> = match given.map(str::trim).filter(|g| !g.is_empty()) {
            Some(g) => vec![self.resolve(g)?.0],
            None => self.list.iter().map(|(_, p)| p.clone()).collect(),
        };
        let mut out = Vec::new();
        for root in roots {
            for entry in WalkBuilder::new(&root)
                .max_depth(Some(2))
                .follow_links(false)
                .build()
                .flatten()
            {
                let p = entry.path();
                if p == root || secret_name(p) || self.private(p) {
                    continue;
                }
                let dir = entry.file_type().is_some_and(|t| t.is_dir());
                let size = if dir {
                    String::new()
                } else {
                    format!(
                        " ({} KB)",
                        entry.metadata().map(|m| m.len() / 1024).unwrap_or(0)
                    )
                };
                out.push(format!(
                    "{}{}{size}",
                    self.inside(p),
                    if dir { "/" } else { "" }
                ));
                if out.len() >= 200 {
                    out.push("… (more: list a subfolder)".into());
                    return Ok(out.join("\n"));
                }
            }
        }
        Ok(if out.is_empty() {
            "(empty)".into()
        } else {
            out.join("\n")
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree() -> (PathBuf, Folders) {
        let base = std::env::temp_dir().join(format!(
            "fusion-ask-folders-{}-{}",
            std::process::id(),
            fastrand::u32(..)
        ));
        let notes = base.join("notes");
        std::fs::create_dir_all(notes.join("sub")).unwrap();
        std::fs::create_dir_all(base.join("outside")).unwrap();
        std::fs::write(
            notes.join("plan.md"),
            "# Plan\nThe launch is in Lahore.\nbudget: 3 lakh\n",
        )
        .unwrap();
        std::fs::write(notes.join("sub/more.txt"), "lahore again\nnothing\n").unwrap();
        std::fs::write(notes.join(".env"), "KEY=lahore-secret\n").unwrap();
        std::fs::write(notes.join("id_rsa"), "lahore key\n").unwrap();
        std::fs::write(notes.join("bin.dat"), b"lahore\x00\x01").unwrap();
        std::fs::write(base.join("outside/x.txt"), "lahore outside\n").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(base.join("outside"), notes.join("escape")).unwrap();
        let f = Folders::new(
            &[FolderSetting {
                id: "f1".into(),
                path: notes.to_string_lossy().into(),
                label: "notes".into(),
            }],
            &FileCaps::default(),
            &base.join("home"),
        );
        (base, f)
    }

    #[test]
    fn searches_only_inside_and_never_secrets() {
        let (base, f) = tree();
        let (hits, _) = f.search("lahore", true, None, None).unwrap();
        let paths: Vec<&str> = hits.iter().map(|h| h.path.as_str()).collect();
        assert!(
            paths.contains(&"notes/plan.md") && paths.contains(&"notes/sub/more.txt"),
            "{paths:?}"
        );
        assert!(
            !paths.iter().any(|p| p.contains(".env")
                || p.contains("id_rsa")
                || p.contains("bin.dat")
                || p.contains("escape")),
            "{paths:?}"
        );
        assert_eq!(
            hits.iter()
                .find(|h| h.path == "notes/plan.md")
                .unwrap()
                .line,
            2
        );
        let (md, _) = f.search("Lahore", false, Some("*.md"), None).unwrap();
        assert_eq!(md.len(), 1);
        assert!(
            f.search("(", false, None, None)
                .unwrap_err()
                .starts_with("bad pattern")
        );
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn reads_in_pages_and_refuses_the_way_out() {
        let (base, f) = tree();
        let (shown, text, more) = f.read("plan.md", 2, Some(1)).unwrap();
        assert_eq!(
            (shown.as_str(), text.as_str(), more),
            ("notes/plan.md", "2: The launch is in Lahore.", true)
        );
        assert!(f.read("notes/sub/more.txt", 1, None).is_ok());
        assert!(
            f.read(".env", 1, None)
                .unwrap_err()
                .contains("keys or passwords")
        );
        assert!(
            f.read("bin.dat", 1, None)
                .unwrap_err()
                .contains("isn't text")
        );
        let out = base.join("outside/x.txt");
        assert!(
            f.read(&out.to_string_lossy(), 1, None)
                .unwrap_err()
                .contains("isn't in the folders")
        );
        #[cfg(unix)]
        assert!(
            f.read("escape/x.txt", 1, None)
                .unwrap_err()
                .contains("isn't in the folders")
        );
        assert!(
            f.read("../outside/x.txt", 1, None)
                .unwrap_err()
                .contains("isn't in the folders")
        );
        let listing = f.list_folder(None).unwrap();
        assert!(
            listing.contains("notes/plan.md") && !listing.contains(".env"),
            "{listing}"
        );
        std::fs::remove_dir_all(base).unwrap();
    }
}
