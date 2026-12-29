//! pytts/watchfilter.py: what watched folders take, one set of rules for folders here and on a
//! remote. The global rules (`extensions`, `ignore`, the ready-made lists in
//! `watch_ignore_presets`, `include_hidden`, `min_size`, `max_size`) and a folder's own options
//! (`ignore`, `only`, `min_size`, `max_size`, `global_ignore: false`). `explain` says why a file is
//! or isn't taken, for the app's "Try a path".

use fusion_config::{PyError, Result, Settings};
use pycompat::{Dict, Py};

use crate::py::{dict, s};
use crate::select::Ignore;

/// The ready-made lists: (id, label, help, patterns).
pub const PRESETS: [(&str, &str, &str, &[&str]); 4] = [
    (
        "system",
        "System files",
        "What macOS and Windows leave in folders",
        &[
            ".DS_Store",
            "._*",
            "Thumbs.db",
            "desktop.ini",
            "Icon\r",
            ".Spotlight-V100/",
            ".fseventsd/",
            ".Trashes/",
            ".Trash*/",
            "$RECYCLE.BIN/",
            "System Volume Information/",
            ".TemporaryItems/",
        ],
    ),
    (
        "nas",
        "NAS and snapshot folders",
        "Synology, QNAP, ZFS and other storage boxes' own folders",
        &[
            "@eaDir/",
            "\\#recycle/",
            "\\#snapshot/",
            "@Recycle/",
            ".@__thumb/",
            "@Recently-Snapshot/",
            ".snapshot/",
            ".snapshots/",
            ".zfs/",
            "lost+found/",
        ],
    ),
    (
        "partial",
        "Files still arriving",
        "Downloads, copies and saves not finished yet",
        &[
            "*.part",
            "*.partial",
            "*.crdownload",
            "*.download",
            "*.tmp",
            "*.temp",
            "~$*",
            ".~lock.*",
            "*.!qB",
            "*.opdownload",
            "*.icloud",
            "*.filepart",
            "*.rclone_chunk.*",
            ".~tmp~/",
        ],
    ),
    (
        "sync",
        "Sync and backup tools' folders",
        "Dropbox, Syncthing, Git, Time Machine and the like",
        &[
            ".dropbox.cache/",
            ".stfolder/",
            ".stversions/",
            ".sync/",
            ".git/",
            "node_modules/",
            "Backups.backupdb/",
            ".DocumentRevisions-V100/",
            ".Sync*/",
            "*.sb-*",
        ],
    ),
];
pub const DEFAULT_PRESETS: [&str; 4] = ["system", "nas", "partial", "sync"];

/// The presets as GET /api/watch/filters lists them: `[{id, label, help, patterns}]`.
pub fn presets() -> Py {
    Py::List(
        PRESETS
            .iter()
            .map(|(id, label, help, pats)| {
                dict([
                    ("id", s(*id)),
                    ("label", s(*label)),
                    ("help", s(*help)),
                    ("patterns", crate::py::strs(pats)),
                ])
            })
            .collect(),
    )
}

pub fn preset_patterns(ids: &[Py]) -> Vec<String> {
    let mut out = Vec::new();
    for i in ids {
        let id = i.to_str();
        if let Some((_, _, _, pats)) = PRESETS.iter().find(|p| p.0 == id) {
            out.extend(pats.iter().map(|p| p.to_string()));
        }
    }
    out
}

/// `clean_patterns(raw)`: a list, or text with one per line; blank lines and # comments out.
pub fn clean_patterns(raw: &Py) -> Vec<String> {
    let lines: Vec<String> = match raw {
        Py::None => return Vec::new(),
        Py::Str(t) => pycompat::splitlines(t)
            .into_iter()
            .map(str::to_string)
            .collect(),
        Py::List(l) | Py::Tuple(l) => l.iter().map(Py::to_str).collect(),
        other => crate::py::iter_or_empty(Some(other))
            .unwrap_or_default()
            .iter()
            .map(Py::to_str)
            .collect(),
    };
    lines
        .iter()
        .map(|l| pycompat::strip(l).to_string())
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .collect()
}

fn list_of(v: &Py) -> Vec<Py> {
    match v {
        Py::List(l) | Py::Tuple(l) => l.clone(),
        _ => Vec::new(),
    }
}

fn ignore_error(e: String) -> PyError {
    PyError::new("error", e)
}

/// The rules for one watched folder.
pub struct FolderFilter {
    pub extensions: Vec<String>,
    pub ignore: Vec<String>,
    pub only: Vec<String>,
    pub min_size: Option<i64>,
    pub max_size: Option<i64>,
    pub include_hidden: bool,
    /// The folder's own kinds and flows (ADR-060); its kinds widen or narrow `extensions`.
    pub rules: crate::sources::SourceRules,
    /// The settings' own list of recording types.
    recordings: Vec<String>,
    ign: Ignore,
    only_rules: Option<Ignore>,
}

impl FolderFilter {
    /// `FolderFilter.of(cfg, options, extra_ignore)`.
    pub fn of(cfg: &Settings, options: &Dict, extra_ignore: &[String]) -> Result<FolderFilter> {
        let get = |k: &str| options.get_str(k).cloned().unwrap_or(Py::None);
        let mut ignore: Vec<String> = Vec::new();
        let global = options.get_str("global_ignore").is_none_or(Py::truthy);
        if global {
            ignore.extend(list_of(cfg.get("ignore")).iter().map(Py::to_str));
            // (the setting always has a value: None ticks none)
            ignore.extend(preset_patterns(&list_of(cfg.get("watch_ignore_presets"))));
        }
        ignore.extend(extra_ignore.iter().cloned());
        ignore.extend(clean_patterns(&get("ignore")));
        let limit = |own: Py, global: &Py| -> Result<Option<i64>> {
            let v = if own.truthy() {
                own
            } else if global.truthy() {
                global.clone()
            } else {
                return Ok(None);
            };
            let n = fusion_config::filters::parse_size(&v)?;
            Ok(crate::db::i(&n))
        };
        let min_size = limit(get("min_size"), cfg.get("min_size"))?;
        let max_size = limit(get("max_size"), cfg.get("max_size"))?;
        let recordings: Vec<String> = list_of(cfg.get("extensions"))
            .iter()
            .map(|e| {
                pycompat::lower(&e.to_str())
                    .trim_start_matches('.')
                    .to_string()
            })
            .collect();
        let rules = crate::sources::SourceRules::from_options(options);
        let extensions = rules.extensions(&recordings);
        let only = clean_patterns(&get("only"));
        let ign = Ignore::new(&ignore).map_err(ignore_error)?;
        let only_rules = if only.is_empty() {
            None
        } else {
            Some(Ignore::new(&only).map_err(ignore_error)?)
        };
        Ok(FolderFilter {
            extensions,
            ignore,
            only,
            min_size,
            max_size,
            include_hidden: cfg.get("include_hidden").truthy(),
            rules,
            recordings,
            ign,
            only_rules,
        })
    }

    fn hidden(&self, rel: &str) -> bool {
        !self.include_hidden && rel.split('/').any(|p| !p.is_empty() && p.starts_with('.'))
    }

    /// A folder that isn't entered (ignored, or hidden).
    pub fn dir_skipped(&self, rel_dir: &str) -> bool {
        self.hidden(rel_dir) || self.ign.matches(rel_dir, true, "")
    }

    /// '' when taken; else 'type', 'kind', 'ignored', 'hidden', 'only' or 'size'.
    pub fn check(&self, rel: &str, size: Option<i64>) -> &'static str {
        let rel = rel.trim_matches('/');
        let name = rel.rsplit('/').next().unwrap_or(rel);
        let ext = name
            .rsplit('.')
            .next()
            .map(pycompat::lower)
            .unwrap_or_default();
        if name.starts_with("._") || !name.contains('.') || !self.extensions.contains(&ext) {
            return "type";
        }
        if !self.rules.takes_ext(&ext, &self.recordings) {
            return "kind";
        }
        let parts: Vec<&str> = rel.split('/').collect();
        for i in 1..parts.len() {
            let d = parts[..i].join("/");
            if self.dir_skipped(&d) {
                return if self.hidden(&d) { "hidden" } else { "ignored" };
            }
        }
        if self.hidden(rel) {
            return "hidden";
        }
        if self.ign.matches(rel, false, "") {
            return "ignored";
        }
        if let Some(only) = &self.only_rules
            && !only.matches(rel, false, "")
        {
            return "only";
        }
        if let Some(size) = size
            && (self.min_size.is_some_and(|m| size < m) || self.max_size.is_some_and(|m| size > m))
        {
            return "size";
        }
        ""
    }

    /// The pattern that decides a path's fate (the last that matches), for explanations.
    pub fn which(&self, rel: &str, is_dir: bool) -> Result<Option<String>> {
        let mut hit = None;
        for raw in &self.ignore {
            let p = pycompat::strip(raw);
            if p.is_empty() || p.starts_with('#') {
                continue;
            }
            let one = Ignore::new(&[p.trim_start_matches('!')]).map_err(ignore_error)?;
            if one.matches(rel, is_dir, "") {
                hit = Some(raw.clone());
            }
        }
        Ok(hit)
    }

    /// Folder patterns rclone can skip without listing them (a name at any depth, ending in /).
    pub fn rclone_excludes(&self) -> Vec<String> {
        let mut out = Vec::new();
        for raw in &self.ignore {
            let mut p = pycompat::strip(raw);
            if p.is_empty() || p.starts_with('#') || p.starts_with('!') {
                continue;
            }
            if p.starts_with("\\#") || p.starts_with("\\!") {
                p = &p[1..];
            }
            if p.ends_with('/')
                && !p[..p.len() - 1].contains('/')
                && !p.chars().any(|c| "[]{}\\\r".contains(c))
            {
                out.push(format!("{}/**", &p[..p.len() - 1]));
            }
        }
        if self
            .ignore
            .iter()
            .any(|p| pycompat::strip(p).starts_with('!'))
        {
            return Vec::new();
        }
        out
    }
}

/// `explain(cfg, rel, size, options)`: `{taken, reason, why, pattern}`.
pub fn explain(cfg: &Settings, rel: &str, size: Option<i64>, options: &Dict) -> Result<Dict> {
    let f = FolderFilter::of(cfg, options, &[])?;
    let rel = rel.replace('\\', "/");
    let rel = rel.trim_matches('/');
    let reason = f.check(rel, size);
    let mut pattern: Option<String> = None;
    if reason == "ignored" {
        let parts: Vec<&str> = rel.split('/').collect();
        for i in 1..=parts.len() {
            pattern = f.which(&parts[..i].join("/"), i < parts.len())?;
            if pattern.is_some() {
                break;
            }
        }
    }
    let why = match reason {
        "type" => format!(
            "its type isn't one taken ({}{})",
            f.extensions
                .iter()
                .take(12)
                .cloned()
                .collect::<Vec<_>>()
                .join(", "),
            if f.extensions.len() > 12 { "…" } else { "" }
        ),
        "ignored" => format!(
            "the ignore list leaves it out{}",
            pattern.as_ref().map_or(String::new(), |p| format!(
                " (matches {})",
                pycompat::str_repr(p)
            ))
        ),
        "only" => format!("this folder takes only {}", f.only.join(", ")),
        "kind" => format!(
            "this folder takes only {} (its kind is {})",
            f.rules.kinds.join(", "),
            crate::sources::kind_of_ext(&crate::sources::ext_of(rel))
        ),
        "size" => {
            let own = |k: &str| options.get_str(k).filter(|v| v.truthy()).map(Py::to_str);
            let mut lim: Vec<String> = Vec::new();
            if f.min_size.is_some_and(|m| m != 0) {
                lim.push(format!(
                    "at least {}",
                    own("min_size").unwrap_or_else(|| cfg.get("min_size").to_str())
                ));
            }
            if f.max_size.is_some_and(|m| m != 0) {
                lim.push(format!(
                    "at most {}",
                    own("max_size").unwrap_or_else(|| cfg.get("max_size").to_str())
                ));
            }
            format!("its size isn't {}", lim.join(" and "))
        }
        "hidden" => "a name in its path starts with a dot (hidden files are left out)".into(),
        _ => "it's taken".into(),
    };
    let mut out = Dict::new();
    out.insert(s("taken"), Py::Bool(reason.is_empty()));
    out.insert(s("reason"), s(reason));
    out.insert(s("why"), s(why));
    out.insert(s("pattern"), pattern.map_or(Py::None, s));
    Ok(out)
}

impl crate::storage::FolderFilter for FolderFilter {
    fn rclone_excludes(&self) -> Option<Vec<String>> {
        Some(FolderFilter::rclone_excludes(self))
    }

    fn include_hidden(&self) -> bool {
        self.include_hidden
    }

    fn ignore(&self) -> Vec<String> {
        self.ignore.clone()
    }

    fn check(&self, rel: &str, size: i64) -> String {
        // (a Google Doc has no size until it's turned into a file: -1)
        FolderFilter::check(self, rel, (size >= 0).then_some(size)).to_string()
    }
}
