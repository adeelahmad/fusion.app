//! pytts/select.py's ignore rules (`Ignore`): gitignore-style globs, case-insensitive. A pattern
//! without a slash matches a file or folder name at any depth; one with a slash the path under the
//! folder; one starting with / is anchored there (or is an absolute path); a trailing slash matches
//! folders only; `!pattern` brings back what an earlier one left out. The last matching pattern
//! decides. Regexes are Python's (`pycompat::re`), as select.py compiles them.

use std::path::Path;

use pycompat::re::{self, Re};

/// The original's ignore file.
pub const IGNORE_FILE: &str = ".pyttsignore";

/// The ignore files a folder can have, in the order they're read (a later one's patterns decide over
/// an earlier one's): .pyttsignore, then .fusionignore (fusion_config::brand, ADR-026).
pub fn ignore_files() -> impl Iterator<Item = &'static str> {
    fusion_config::brand::LEGACY_IGNORE_FILES
        .iter()
        .copied()
        .chain(std::iter::once(fusion_config::brand::IGNORE_FILE))
}

/// `_glob_regex`: ** spans folders, * and ? stay inside one name, [..] is a class.
pub fn glob_regex(pattern: &str) -> String {
    let p: Vec<char> = pattern.chars().collect();
    let n = p.len();
    let mut out = String::new();
    let mut i = 0;
    let from = |i: usize, k: usize| -> String { p[i..(i + k).min(n)].iter().collect() };
    while i < n {
        let c = p[i];
        if c == '*' {
            if from(i, 3) == "**/" {
                out.push_str("(?:.*/)?");
                i += 3;
                continue;
            }
            if from(i, 2) == "**" {
                out.push_str(".*");
                i += 2;
                continue;
            }
            out.push_str("[^/]*");
        } else if c == '\\' && i + 1 < n && "*?[]#!\\".contains(p[i + 1]) {
            out.push_str(&re::escape(&p[i + 1].to_string()));
            i += 2;
            continue;
        } else if c == '?' {
            out.push_str("[^/]");
        } else if c == '[' {
            match p[i + 1..].iter().position(|&x| x == ']') {
                None => out.push_str(&re::escape("[")),
                Some(k) => {
                    let j = i + 1 + k;
                    let mut body: String = p[i + 1..j].iter().collect();
                    if let Some(rest) = body.strip_prefix('!') {
                        body = format!("^{rest}");
                    }
                    out.push('[');
                    out.push_str(&body);
                    out.push(']');
                    i = j;
                }
            }
        } else {
            out.push_str(&re::escape(&c.to_string()));
        }
        i += 1;
    }
    out
}

/// `os.path.expanduser`.
pub fn expanduser(p: &str) -> String {
    fusion_config::path::expanduser(p, &fusion_config::Env::process())
}

#[derive(Clone, Debug)]
struct Rule {
    negate: bool,
    dir_only: bool,
    by_name: bool,
    rel: Re,
    abs: Option<Re>,
}

/// `select.Ignore`.
#[derive(Clone, Debug, Default)]
pub struct Ignore {
    rules: Vec<Rule>,
}

impl Ignore {
    /// `Ignore(patterns)`: re.error's text for a pattern Python's re refuses (a class like `[z-a]`).
    pub fn new<S: AsRef<str>>(patterns: &[S]) -> Result<Ignore, String> {
        let mut ig = Ignore::default();
        for p in patterns {
            ig.add(p.as_ref())?;
        }
        Ok(ig)
    }

    pub fn add(&mut self, raw: &str) -> Result<(), String> {
        let p = pycompat::strip(raw);
        if p.is_empty() || p.starts_with('#') {
            return Ok(());
        }
        let negate = p.starts_with('!');
        let mut p = expanduser(if negate { &p[1..] } else { p });
        if p.starts_with("\\#") || p.starts_with("\\!") {
            p = p[1..].to_string();
        }
        let dir_only = p.ends_with('/');
        let p = p.trim_end_matches('/').to_string();
        if p.is_empty() {
            return Ok(());
        }
        let flags = re::IGNORECASE | re::DOTALL;
        let (rel, abs, by_name) = if p.contains('/') {
            let mut q = p.clone();
            if q.ends_with("/**") {
                q.truncate(q.len() - 3);
            }
            let tail = "(?:/.*)?";
            let rel = re::compile(&(glob_regex(q.trim_start_matches('/')) + tail), flags)?;
            let abs = if q.starts_with('/') {
                Some(re::compile(&(glob_regex(&q) + tail), flags)?)
            } else {
                None
            };
            (rel, abs, false)
        } else {
            (re::compile(&glob_regex(&p), flags)?, None, true)
        };
        self.rules.push(Rule {
            negate,
            dir_only,
            by_name,
            rel,
            abs,
        });
        Ok(())
    }

    pub fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }

    /// `match(rel, is_dir, absolute)`: rel is the path under the folder, / separated.
    pub fn matches(&self, rel: &str, is_dir: bool, absolute: &str) -> bool {
        let mut hit = false;
        let name = rel.rsplit('/').next().unwrap_or(rel);
        for r in &self.rules {
            if r.dir_only && !is_dir {
                continue;
            }
            let ok = if r.by_name {
                r.rel.fullmatch(name).is_some()
            } else {
                r.rel.fullmatch(rel).is_some()
                    || (r
                        .abs
                        .as_ref()
                        .is_some_and(|a| !absolute.is_empty() && a.fullmatch(absolute).is_some()))
            };
            if ok {
                hit = !r.negate;
            }
        }
        hit
    }

    /// `extended(folder, base_rel)`: with folder/.pyttsignore's patterns added (one with a slash is
    /// relative to that folder), then folder/.fusionignore's.
    pub fn extended(&self, folder: &Path, base_rel: &str) -> Result<Ignore, String> {
        let mut new = self.clone();
        for name in ignore_files() {
            if let Ok(bytes) = std::fs::read(folder.join(name)) {
                new.add_file(&String::from_utf8_lossy(&bytes), base_rel)?;
            }
        }
        Ok(new)
    }

    /// One ignore file's patterns added.
    fn add_file(&mut self, text: &str, base_rel: &str) -> Result<(), String> {
        for line in pycompat::splitlines(text) {
            let line = pycompat::strip(line);
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let neg = line.starts_with('!');
            let mut pat = if neg {
                line[1..].to_string()
            } else {
                line.to_string()
            };
            if !base_rel.is_empty() && pat.trim_end_matches('/').contains('/') {
                let absolute = (pat.starts_with('/') || pat.starts_with('~'))
                    && Path::new(&expanduser(pat.trim_end_matches(['/', '*']))).exists();
                if !absolute {
                    pat = format!("{base_rel}/{}", pat.trim_start_matches('/'));
                }
            }
            self.add(&format!("{}{pat}", if neg { "!" } else { "" }))?;
        }
        Ok(())
    }
}

// --------------------------------------------------------------------------- the filters

pub const DATE_FIELDS: [&str; 3] = ["created", "modified", "recorded"];

/// `Filters`: the date / size / duration limits of a run (from settings), and what each needs.
#[derive(Clone, Debug, Default)]
pub struct Filters {
    pub field: String,
    pub date_lo: Option<f64>,
    pub date_hi: Option<f64>,
    pub size_lo: Option<f64>,
    pub size_hi: Option<f64>,
    pub dur_lo: Option<f64>,
    pub dur_hi: Option<f64>,
}

fn setting_text(cfg: &fusion_config::Settings, name: &str) -> String {
    crate::py::str_or_empty(cfg.get(name))
}

fn size_of(v: &str) -> fusion_config::Result<f64> {
    let n = fusion_config::filters::parse_size(&pycompat::Py::Str(v.into()))?;
    Ok(crate::py::number(&n).unwrap_or(0.0))
}

impl Filters {
    pub fn new(cfg: &fusion_config::Settings, now: Option<f64>) -> fusion_config::Result<Filters> {
        let now = now.unwrap_or_else(fusion_catalogue::clock::time);
        let field = pycompat::lower(&match setting_text(cfg, "date_field") {
            f if f.is_empty() => "created".to_string(),
            f => f,
        });
        if !DATE_FIELDS.contains(&field.as_str()) {
            return Err(fusion_config::PyError::new(
                "ValueError",
                format!("date_field must be one of {}", DATE_FIELDS.join(", ")),
            ));
        }
        let text = |n: &str| setting_text(cfg, n);
        let py = |t: String| pycompat::Py::Str(t);
        let (mut lo, mut hi) = (None, None);
        if !text("within").is_empty() {
            lo = Some(now - fusion_config::filters::parse_seconds(&py(text("within")), "d")?);
        }
        if !text("after").is_empty() {
            let a = fusion_config::filters::parse_when(&py(text("after")), now)?;
            lo = Some(lo.map_or(a, |l: f64| l.max(a)));
        }
        if !text("before").is_empty() {
            hi = Some(fusion_config::filters::parse_when(
                &py(text("before")),
                now,
            )?);
        }
        let opt = |n: &str,
                   f: &dyn Fn(&str) -> fusion_config::Result<f64>|
         -> fusion_config::Result<Option<f64>> {
            let t = text(n);
            if t.is_empty() {
                Ok(None)
            } else {
                f(&t).map(Some)
            }
        };
        Ok(Filters {
            field,
            date_lo: lo,
            date_hi: hi,
            size_lo: opt("min_size", &size_of)?,
            size_hi: opt("max_size", &size_of)?,
            dur_lo: opt("min_duration", &|t| {
                fusion_config::filters::parse_seconds(&py(t.into()), "s")
            })?,
            dur_hi: opt("max_duration", &|t| {
                fusion_config::filters::parse_seconds(&py(t.into()), "s")
            })?,
        })
    }

    pub fn dates(&self) -> bool {
        self.date_lo.is_some() || self.date_hi.is_some()
    }

    /// Duration limits, or dates taken from the recording itself: these need media info.
    pub fn needs_media(&self) -> bool {
        self.dur_lo.is_some() || self.dur_hi.is_some() || (self.dates() && self.field == "recorded")
    }

    pub fn date_ok(&self, when: Option<f64>) -> bool {
        let Some(when) = when else {
            return true; // unknown: keep
        };
        self.date_lo.is_none_or(|lo| when >= lo) && self.date_hi.is_none_or(|hi| when < hi)
    }

    /// Why the file is left out by what stat tells ('' = keep).
    pub fn stat_reason(&self, meta: &std::fs::Metadata) -> &'static str {
        let size = meta.len() as f64;
        if self.size_lo.is_some_and(|lo| size < lo) || self.size_hi.is_some_and(|hi| size > hi) {
            return "size";
        }
        if self.dates()
            && self.field != "recorded"
            && !self.date_ok(Some(file_date(meta, &self.field)))
        {
            return "date";
        }
        ""
    }
}

/// `file_date(st, field)`: created is the birth time where the OS keeps one (macOS), else the
/// modification time (as Python's os.stat on Linux has no birth time).
pub fn file_date(meta: &std::fs::Metadata, field: &str) -> f64 {
    #[cfg(target_os = "macos")]
    if field == "created" {
        use std::os::macos::fs::MetadataExt;
        let birth = meta.st_birthtime() as f64 + meta.st_birthtime_nsec() as f64 / 1e9;
        if birth != 0.0 {
            return birth;
        }
    }
    // (Windows keeps one too: its creation time, Python's st_birthtime there)
    #[cfg(windows)]
    if field == "created" {
        use std::os::windows::fs::MetadataExt;
        let ns = fusion_config::win::filetime_ns(meta.creation_time());
        let birth = ns.div_euclid(1_000_000_000) as f64 + ns.rem_euclid(1_000_000_000) as f64 / 1e9;
        if birth != 0.0 {
            return birth;
        }
    }
    let _ = field;
    mtime(meta)
}

/// `st.st_mtime`.
pub fn mtime(meta: &std::fs::Metadata) -> f64 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        meta.mtime() as f64 + meta.mtime_nsec() as f64 / 1e9
    }
    #[cfg(not(unix))]
    {
        let ns = fusion_config::win::mtime_ns(meta);
        ns.div_euclid(1_000_000_000) as f64 + ns.rem_euclid(1_000_000_000) as f64 / 1e9
    }
}

/// `st.st_mtime_ns`.
pub fn mtime_ns(meta: &std::fs::Metadata) -> i64 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        meta.mtime() * 1_000_000_000 + meta.mtime_nsec()
    }
    #[cfg(not(unix))]
    {
        fusion_config::win::mtime_ns(meta) as i64
    }
}

// --------------------------------------------------------------------------- discovery

/// What discovery left out, by reason ("ignored", "size", "date", "missing").
pub type Counts = Vec<(String, i64)>;

fn left_out(counts: &mut Counts, reason: &str) {
    match counts.iter_mut().find(|(k, _)| k == reason) {
        Some((_, n)) => *n += 1,
        None => counts.push((reason.to_string(), 1)),
    }
}

/// What discovery reads from the settings.
pub struct Discovery<'a> {
    pub inputs: Vec<String>,
    pub ignore: Vec<String>,
    pub extensions: Vec<String>,
    pub include_hidden: bool,
    pub filters: Filters,
    pub output_suffixes: &'a [&'a str],
    pub own_dirs: &'a [&'a str],
}

/// Parts of a name that mark a file still being written (`a.partial.flac`, `a.tmp.wav`).
const IN_PROGRESS: [&str; 3] = ["partial", "tmp", "crdownload"];

/// A file still being written, never a recording to transcribe: a temporary name for a download,
/// a copy or one of our own outputs (`a.m4a.restored.flac.partial.flac`), whatever its extension.
/// Looks at the dot-separated parts after the first and before the last, and at our outputs' names
/// with more after them.
pub fn in_progress(name: &str, output_suffixes: &[&str]) -> bool {
    let parts: Vec<&str> = name.split('.').collect();
    if parts.len() > 2
        && parts[1..parts.len() - 1]
            .iter()
            .any(|p| IN_PROGRESS.contains(&pycompat::lower(p).as_str()))
    {
        return true;
    }
    output_suffixes
        .iter()
        .any(|s| name.find(&format!("{s}.")).is_some())
}

fn os_realpath(p: &Path) -> String {
    fusion_config::path::resolve(&p.to_string_lossy())
        .unwrap_or_else(|_| p.to_string_lossy().to_string())
}

/// `discover`: media files under the inputs (recursive, sorted, deduplicated), minus ignored ones
/// and those the cheap (stat) filters leave out. A file named directly is never ignored by a glob,
/// but the size and date limits still apply to it.
pub fn discover(
    d: &Discovery,
    counts: &mut Counts,
) -> fusion_config::Result<Vec<std::path::PathBuf>> {
    let wanted: Vec<String> = d.extensions.iter().map(|e| format!(".{e}")).collect();
    let base = Ignore::new(&d.ignore).map_err(|e| fusion_config::PyError::new("re.error", e))?;
    let env = fusion_config::Env::process();
    let media_name = |name: &str| -> bool {
        if name.starts_with("._") || d.output_suffixes.iter().any(|s| name.ends_with(s)) {
            return false; // macOS AppleDouble metadata / our own outputs
        }
        if in_progress(name, d.output_suffixes) {
            return false; // a copy, download or output still being written
        }
        if !d.include_hidden && name.starts_with('.') {
            return false;
        }
        let suffix = fusion_config::path::PurePath::new(name)
            .suffix()
            .to_string();
        wanted.contains(&pycompat::lower(&suffix))
    };
    struct Found {
        path: std::path::PathBuf,
        key: String,
        entry: bool,
    }
    #[expect(
        clippy::too_many_arguments,
        reason = "the walk's state, as the original's closure holds it"
    )]
    fn walk(
        dir: &Path,
        real: &str,
        rel_dir: &str,
        ign: &Ignore,
        d: &Discovery,
        media_name: &dyn Fn(&str) -> bool,
        counts: &mut Counts,
        out: &mut Vec<Found>,
    ) -> fusion_config::Result<()> {
        let Ok(rd) = std::fs::read_dir(dir) else {
            return Ok(());
        };
        let mut entries: Vec<std::fs::DirEntry> = rd.flatten().collect();
        entries.sort_by_key(std::fs::DirEntry::file_name);
        let ign_here;
        let ign = if entries
            .iter()
            .any(|e| ignore_files().any(|f| e.file_name() == f))
        {
            ign_here = ign
                .extended(dir, rel_dir)
                .map_err(|e| fusion_config::PyError::new("re.error", e))?;
            &ign_here
        } else {
            ign
        };
        let mut subdirs: Vec<(std::path::PathBuf, String, String)> = Vec::new();
        for e in &entries {
            let name = e.file_name().to_string_lossy().to_string();
            let path = e.path();
            let is_dir = match std::fs::metadata(&path) {
                Ok(m) => m.is_dir(),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => false,
                Err(_) => continue,
            };
            let rel = if rel_dir.is_empty() {
                name.clone()
            } else {
                format!("{rel_dir}/{name}")
            };
            let shown = path.to_string_lossy().to_string();
            if is_dir {
                if (!d.include_hidden && name.starts_with('.'))
                    || d.own_dirs.iter().any(|o| name.ends_with(o))
                {
                    continue;
                }
                if !ign.is_empty() && ign.matches(&rel, true, &shown) {
                    left_out(counts, "ignored");
                    continue;
                }
                subdirs.push((path, rel, name));
                continue;
            }
            if !media_name(&name) {
                continue;
            }
            if !ign.is_empty() && ign.matches(&rel, false, &shown) {
                left_out(counts, "ignored");
                continue;
            }
            let symlink = e.file_type().is_ok_and(|t| t.is_symlink());
            let key = if symlink {
                os_realpath(&path)
            } else {
                fusion_config::path::os_join(real, &name)
            };
            out.push(Found {
                path,
                key,
                entry: true,
            });
        }
        for (path, rel, name) in subdirs {
            if std::fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_symlink()) {
                continue; // (os.walk doesn't follow them either)
            }
            let real = fusion_config::path::os_join(real, &name);
            walk(&path, &real, &rel, ign, d, media_name, counts, out)?;
        }
        Ok(())
    }
    let inputs = if d.inputs.is_empty() {
        vec![".".to_string()]
    } else {
        d.inputs.clone()
    };
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut out = Vec::new();
    for raw in &inputs {
        let root = std::path::PathBuf::from(fusion_config::path::expanduser(raw, &env));
        let mut found = Vec::new();
        if root.is_file() {
            found.push(Found {
                key: os_realpath(&root),
                path: root,
                entry: false,
            });
        } else if !root.is_dir() {
            left_out(counts, "missing");
            continue;
        } else {
            walk(
                &root,
                &os_realpath(&root),
                "",
                &base,
                d,
                &media_name,
                counts,
                &mut found,
            )?;
        }
        for f in found {
            if !seen.insert(f.key.clone()) {
                continue;
            }
            let _ = f.entry;
            let Ok(meta) = std::fs::metadata(&f.path) else {
                continue;
            };
            let why = d.filters.stat_reason(&meta);
            if !why.is_empty() {
                left_out(counts, why);
                continue;
            }
            out.push(f.path);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn globs_as_select_writes_them() {
        assert_eq!(glob_regex("*.tmp"), r"[^/]*\.tmp");
        assert_eq!(glob_regex("**/a"), "(?:.*/)?a");
        assert_eq!(glob_regex("a/**"), "a/.*");
        assert_eq!(glob_regex("[!ab]x"), "[^ab]x");
        assert_eq!(glob_regex("\\#recycle"), r"\#recycle");
        assert_eq!(glob_regex("[x"), r"\[x");
    }

    #[test]
    fn names_paths_folders_and_take_backs() {
        let ig = Ignore::new(&[
            "*.tmp",
            "cache/",
            "2019/**",
            "!keep.tmp",
            "/Volumes/X/junk",
            "\\#recycle/",
        ])
        .unwrap_or_default();
        assert!(ig.matches("a/b.TMP", false, ""));
        assert!(!ig.matches("keep.tmp", false, ""));
        assert!(ig.matches("x/cache", true, ""));
        assert!(!ig.matches("x/cache", false, ""));
        assert!(ig.matches("2019", true, ""));
        assert!(ig.matches("2019/a/b.wav", false, ""));
        assert!(ig.matches("junk/a.wav", false, "/Volumes/X/junk/a.wav"));
        assert!(ig.matches("#recycle", true, ""));
        assert!(!ig.matches("calls/a.wav", false, ""));
    }

    #[test]
    fn a_folders_fusionignore_beside_its_pyttsignore() -> Result<(), String> {
        let dir = std::env::temp_dir().join(format!("fusion-ignore-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let write = |name: &str, text: &str| {
            std::fs::create_dir_all(&dir)
                .and_then(|()| std::fs::write(dir.join(name), text))
                .map_err(|e| e.to_string())
        };
        let base = Ignore::new(&["*.tmp"])?;
        // neither: as it was
        assert!(!base.extended(&dir, "sub")?.matches("sub/a.wav", false, ""));
        write(".fusionignore", "*.wav\nnotes/\n")?;
        let ig = base.extended(&dir, "sub")?;
        assert!(ig.matches("sub/a.wav", false, "") && ig.matches("sub/notes", true, ""));
        assert!(ig.matches("b.tmp", false, ""));
        // both: the old file's patterns, then the new one's (the later decides)
        write(".pyttsignore", "*.m4a\n!keep.wav\n")?;
        let ig = base.extended(&dir, "sub")?;
        assert!(ig.matches("sub/a.m4a", false, ""));
        assert!(ig.matches("sub/keep.wav", false, ""));
        write(".fusionignore", "!keep.m4a\n")?;
        let ig = base.extended(&dir, "sub")?;
        assert!(!ig.matches("sub/keep.m4a", false, "") && ig.matches("sub/a.m4a", false, ""));
        let _ = std::fs::remove_dir_all(dir);
        Ok(())
    }

    #[test]
    fn names_still_being_written_are_not_recordings() {
        let outs = &crate::outputs::OUTPUT_SUFFIXES;
        for name in [
            "Recording 5-18-19, 6.10.26 AM.m4a.restored.flac.partial.flac",
            "a.m4a.restored.flac.partial",
            "call.partial.wav",
            "call.TMP.mp3",
            "song.crdownload.m4a",
            "a.wav.transcription.json.x",
        ] {
            assert!(in_progress(name, outs), "{name}");
        }
        for name in [
            "Recording 5-18-19, 6.10.26 AM.m4a",
            "a.m4a",
            "lecture.part.2.mp3",
            "partial.wav",
            "notes.tmp",
        ] {
            assert!(!in_progress(name, outs), "{name}");
        }
    }

    #[test]
    fn discover_leaves_out_half_written_restored_copies() -> Result<(), String> {
        let dir = std::env::temp_dir().join(format!("fusion-partial-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        for name in [
            "a.m4a",
            "a.m4a.restored.flac",
            "a.m4a.restored.flac.partial",
            "a.m4a.restored.flac.partial.flac",
            "b.tmp.wav",
        ] {
            std::fs::write(dir.join(name), b"x").map_err(|e| e.to_string())?;
        }
        let d = Discovery {
            inputs: vec![dir.to_string_lossy().into_owned()],
            ignore: Vec::new(),
            extensions: vec!["m4a".into(), "flac".into(), "wav".into(), "partial".into()],
            include_hidden: false,
            filters: Filters::default(),
            output_suffixes: &crate::outputs::OUTPUT_SUFFIXES,
            own_dirs: &crate::outputs::OWN_DIRS,
        };
        let mut counts = Counts::default();
        let found = discover(&d, &mut counts).map_err(|e| e.message)?;
        let names: Vec<String> = found
            .iter()
            .filter_map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
            .collect();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(names, vec!["a.m4a".to_string()]);
        Ok(())
    }
}
