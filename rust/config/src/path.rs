//! Paths as Python handles them: pathlib's normalising (`str(Path("a//./b/"))` is `a/b`), joining and
//! `expanduser`, `os.path.expanduser`, `shutil.which`, and reading text the way `open(...).read()`
//! does (UTF-8, universal newlines), with OSError's classes.

use crate::{Env, PyError, Result};
use pycompat::str_repr;

/// `pathlib.PurePath` as this platform's Python has it: `PurePosixPath` (an optional root, `/` or `//`
/// as POSIX allows) or, on Windows, `PureWindowsPath` (a drive, `C:` or `\\server\share`, an optional
/// root, `\` and `/` both separators, written with `\`). The parts are without empty or `.` ones.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PurePath {
    /// Windows' drive (`C:`, `\\server\share`); always empty on POSIX.
    drive: String,
    root: &'static str,
    parts: Vec<String>,
    windows: bool,
}

/// `_WindowsFlavour.splitroot(part)`, `part` with `\` for every separator: the drive, the root and
/// the rest.
fn split_windows_root(part: &str) -> (String, &'static str, &str) {
    let b = part.as_bytes();
    // \\server\share (a UNC path): the drive is both, the root follows
    if b.len() > 2
        && b[0] == b'\\'
        && b[1] == b'\\'
        && b[2] != b'\\'
        && let Some(i) = part[2..].find('\\').map(|i| i + 2)
    {
        let j = part[i + 1..].find('\\').map(|j| j + i + 1);
        if j != Some(i + 1) {
            let j = j.unwrap_or(part.len());
            let rest = if j < part.len() { &part[j + 1..] } else { "" };
            return (part[..j].to_string(), "\\", rest);
        }
    }
    let (drive, rest) = if b.len() >= 2 && b[1] == b':' && b[0].is_ascii_alphabetic() {
        (part[..2].to_string(), &part[2..])
    } else {
        (String::new(), part)
    };
    if rest.starts_with('\\') {
        (drive, "\\", rest.trim_start_matches('\\'))
    } else {
        (drive, "", rest)
    }
}

impl PurePath {
    /// `PurePath(s)` as this platform's Python reads it.
    pub fn new(s: &str) -> PurePath {
        if cfg!(windows) {
            PurePath::windows(s)
        } else {
            PurePath::posix(s)
        }
    }

    /// `PurePosixPath(s)`.
    pub fn posix(s: &str) -> PurePath {
        let root = match s.len() - s.trim_start_matches('/').len() {
            0 => "",
            2 => "//",
            _ => "/",
        };
        let parts = s
            .split('/')
            .filter(|p| !p.is_empty() && *p != ".")
            .map(String::from)
            .collect();
        PurePath {
            drive: String::new(),
            root,
            parts,
            windows: false,
        }
    }

    /// `PureWindowsPath(s)`.
    pub fn windows(s: &str) -> PurePath {
        let s = s.replace('/', "\\");
        let (drive, root, rest) = split_windows_root(&s);
        let parts = rest
            .split('\\')
            .filter(|p| !p.is_empty() && *p != ".")
            .map(String::from)
            .collect();
        PurePath {
            drive,
            root,
            parts,
            windows: true,
        }
    }

    fn same_flavour(&self, s: &str) -> PurePath {
        if self.windows {
            PurePath::windows(s)
        } else {
            PurePath::posix(s)
        }
    }

    /// `self / other`.
    pub fn join(&self, other: &str) -> PurePath {
        let other = self.same_flavour(other);
        let mut out = self.clone();
        if !other.root.is_empty() {
            // anchored: it stands for itself (on Windows, on this drive when it names none)
            if other.drive.is_empty() && self.windows {
                out.root = other.root;
                out.parts = other.parts;
                return out;
            }
            return other;
        }
        if !other.drive.is_empty() {
            // another drive: it stands for itself; the same drive: relative to this path
            if other.drive.to_lowercase() != self.drive.to_lowercase() {
                return other;
            }
        }
        out.parts.extend(other.parts);
        out
    }

    pub fn is_absolute(&self) -> bool {
        !self.root.is_empty() && (!self.windows || !self.drive.is_empty())
    }

    /// `.name`: the last part.
    pub fn name(&self) -> &str {
        self.parts.last().map_or("", String::as_str)
    }

    /// `Path.expanduser()`: a first part `~` or `~user` made the home folder; RuntimeError when
    /// there is none.
    pub fn expanduser(&self, env: &Env) -> Result<PurePath> {
        let Some(first) = self
            .parts
            .first()
            .filter(|p| self.root.is_empty() && self.drive.is_empty() && p.starts_with('~'))
        else {
            return Ok(self.clone());
        };
        let home = expanduser(first, env);
        if home.starts_with('~') {
            return Err(PyError::new(
                "RuntimeError",
                "Could not determine home directory.",
            ));
        }
        let mut out = self.same_flavour(&home);
        out.parts.extend(self.parts[1..].iter().cloned());
        Ok(out)
    }
}

impl PurePath {
    /// `.parent`: the path without its last part (`.` for a single relative part, the anchor itself).
    pub fn parent(&self) -> PurePath {
        let mut out = self.clone();
        out.parts.pop();
        out
    }

    /// `.suffix`: the last `.ext` of the name ('' for `.hidden` and `name.`).
    pub fn suffix(&self) -> &str {
        let name = self.name();
        match name.rfind('.') {
            Some(i) if i > 0 && i < name.len() - 1 => &name[i..],
            _ => "",
        }
    }

    /// `.stem`: the name without its suffix.
    pub fn stem(&self) -> &str {
        let name = self.name();
        match name.rfind('.') {
            Some(i) if i > 0 && i < name.len() - 1 => &name[..i],
            _ => name,
        }
    }

    /// `.with_name(name)`: ValueError when this path has no name or `name` isn't one.
    pub fn with_name(&self, name: &str) -> Result<PurePath> {
        if self.parts.is_empty() {
            return Err(PyError::new(
                "ValueError",
                format!("{} has an empty name", str_repr(&self.to_string())),
            ));
        }
        let b = name.as_bytes();
        let drive = self.windows && b.len() >= 2 && b[1] == b':' && b[0].is_ascii_alphabetic();
        let sep = name.contains('/') || (self.windows && name.contains('\\'));
        if name.is_empty() || name == "." || sep || drive {
            return Err(PyError::new(
                "ValueError",
                format!("Invalid name {}", str_repr(name)),
            ));
        }
        let mut out = self.clone();
        if let Some(last) = out.parts.last_mut() {
            *last = name.to_string();
        }
        Ok(out)
    }

    /// `.as_posix()`: written with `/`.
    pub fn as_posix(&self) -> String {
        self.to_string().replace('\\', "/")
    }

    /// `.as_uri()` of an absolute path: `file://` and the path quoted as urllib quotes it (Windows:
    /// `file:///C:/...`, `file://server/share/...`).
    pub fn as_uri(&self) -> String {
        let quote = |text: &str, out: &mut String| {
            for b in text.bytes() {
                if b.is_ascii_alphanumeric() || b"_.-~/".contains(&b) {
                    out.push(char::from(b));
                } else {
                    out.push_str(&format!("%{b:02X}"));
                }
            }
        };
        let posix = self.as_posix();
        if self.windows && self.drive.len() == 2 && self.drive.ends_with(':') {
            let mut out = format!("file:///{}/", self.drive);
            quote(posix[2..].trim_start_matches('/'), &mut out);
            return out;
        }
        let mut out = String::from(if self.windows { "file:" } else { "file://" });
        quote(&posix, &mut out);
        out
    }
}

/// `os.path.normpath(p)`.
pub fn normpath(p: &str) -> String {
    if p.is_empty() {
        return ".".into();
    }
    let initial = if p.starts_with("//") && !p.starts_with("///") {
        2
    } else if p.starts_with('/') {
        1
    } else {
        0
    };
    let mut parts: Vec<&str> = Vec::new();
    for c in p.split('/') {
        if c.is_empty() || c == "." {
            continue;
        }
        if c != ".." || (initial == 0 && parts.is_empty()) || parts.last() == Some(&"..") {
            parts.push(c);
        } else if !parts.is_empty() {
            parts.pop();
        }
    }
    let body = parts.join("/");
    let out = format!("{}{body}", "/".repeat(initial));
    if out.is_empty() { ".".into() } else { out }
}

/// `os.path.realpath(p)` (not strict) and pathlib's `resolve()` after it: symlinks followed as far as
/// the path exists, made absolute; RuntimeError for a loop, ValueError for a NUL.
pub fn resolve(p: &str) -> Result<String> {
    if p.contains('\0') {
        return Err(PyError::new("ValueError", "embedded null byte"));
    }
    fn join(a: &str, b: &str) -> String {
        os_join(a, b)
    }
    fn split(p: &str) -> (String, String) {
        let i = p.rfind('/').map_or(0, |i| i + 1);
        let (head, tail) = (&p[..i], &p[i..]);
        let head = if !head.is_empty() && head != "/".repeat(head.len()) {
            head.trim_end_matches('/')
        } else {
            head
        };
        (head.to_string(), tail.to_string())
    }
    fn walk(
        mut path: String,
        rest: &str,
        seen: &mut std::collections::HashMap<String, Option<String>>,
    ) -> (String, bool) {
        let mut rest = rest.to_string();
        if rest.starts_with('/') {
            rest = rest[1..].to_string();
            path = "/".into();
        }
        while !rest.is_empty() {
            let (name, tail) = match rest.find('/') {
                Some(i) => (rest[..i].to_string(), rest[i + 1..].to_string()),
                None => (rest.clone(), String::new()),
            };
            rest = tail;
            if name.is_empty() || name == "." {
                continue;
            }
            if name == ".." {
                if path.is_empty() {
                    path = "..".into();
                } else {
                    let (head, last) = split(&path);
                    path = if last == ".." {
                        join(&join(&head, ".."), "..")
                    } else {
                        head
                    };
                }
                continue;
            }
            let newpath = join(&path, &name);
            let is_link = std::fs::symlink_metadata(&newpath)
                .map(|m| m.file_type().is_symlink())
                .unwrap_or(false);
            if !is_link {
                path = newpath;
                continue;
            }
            if let Some(cached) = seen.get(&newpath) {
                match cached {
                    Some(resolved) => {
                        path = resolved.clone();
                        continue;
                    }
                    None => return (join(&newpath, &rest), false),
                }
            }
            seen.insert(newpath.clone(), None);
            let target = std::fs::read_link(&newpath)
                .map(|t| t.to_string_lossy().into_owned())
                .unwrap_or_default();
            let (resolved, ok) = walk(path, &target, seen);
            if !ok {
                return (join(&resolved, &rest), false);
            }
            seen.insert(newpath, Some(resolved.clone()));
            path = resolved;
        }
        (path, true)
    }
    let (path, _) = walk(String::new(), p, &mut std::collections::HashMap::new());
    let absolute = if path.starts_with('/') {
        path
    } else {
        let cwd = std::env::current_dir()
            .map(|d| d.to_string_lossy().into_owned())
            .map_err(|e| os_error(&e, "."))?;
        join(&cwd, &path)
    };
    let out = normpath(&absolute);
    if let Err(e) = std::fs::metadata(&out) {
        // ELOOP (Linux 40, macOS 62)
        if matches!(e.raw_os_error(), Some(40) | Some(62)) {
            return Err(PyError::new(
                "RuntimeError",
                format!("Symlink loop from {}", str_repr(&out)),
            ));
        }
    }
    // (in a home that was moved, the path stays the one the databases have)
    Ok(crate::homeplace::back(out.into())
        .to_string_lossy()
        .into_owned())
}

impl std::fmt::Display for PurePath {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.drive.is_empty() && self.root.is_empty() && self.parts.is_empty() {
            return f.write_str(".");
        }
        let sep = if self.windows { "\\" } else { "/" };
        write!(f, "{}{}{}", self.drive, self.root, self.parts.join(sep))
    }
}

/// A user's home folder from the password database.
#[cfg(unix)]
fn user_home(name: Option<&str>) -> Option<String> {
    let user = match name {
        Some(name) => nix::unistd::User::from_name(name).ok().flatten(),
        None => nix::unistd::User::from_uid(nix::unistd::getuid())
            .ok()
            .flatten(),
    };
    user.map(|u| u.dir.to_string_lossy().into_owned())
}

/// `os.path.expanduser(p)`: `~` is $HOME (else the password database's), `~user` that user's home;
/// unchanged when there is none.
#[cfg(unix)]
pub fn expanduser(p: &str, env: &Env) -> String {
    if !p.starts_with('~') {
        return p.to_string();
    }
    let end = p[1..].find('/').map_or(p.len(), |i| i + 1);
    let home = if end == 1 {
        match env.get("HOME") {
            Some(h) => h.to_string(),
            None => match user_home(None) {
                Some(h) => h,
                None => return p.to_string(),
            },
        }
    } else {
        match user_home(Some(&p[1..end])) {
            Some(h) => h,
            None => return p.to_string(),
        }
    };
    let joined = format!("{}{}", home.trim_end_matches('/'), &p[end..]);
    if joined.is_empty() {
        "/".into()
    } else {
        joined
    }
}

/// `os.path.expanduser(p)` on Windows (ntpath's): `~` is USERPROFILE, else HOMEDRIVE and HOMEPATH;
/// `~user` a folder beside it when it is USERNAME's own; unchanged when there is none. (The variables
/// are the process's, as Python reads them, when `env` hasn't got them.)
#[cfg(not(unix))]
pub fn expanduser(p: &str, env: &Env) -> String {
    if !p.starts_with('~') {
        return p.to_string();
    }
    let var = |k: &str| {
        env.get(k)
            .map(String::from)
            .or_else(|| std::env::var(k).ok())
    };
    let end = p[1..].find(['/', '\\']).map_or(p.len(), |i| i + 1);
    let mut home = match (var("USERPROFILE"), var("HOMEPATH")) {
        (Some(h), _) => h,
        (None, Some(path)) => format!("{}{path}", var("HOMEDRIVE").unwrap_or_default()),
        (None, None) => return p.to_string(),
    };
    if end != 1 {
        let user = &p[1..end];
        let me = var("USERNAME");
        if me.as_deref() != Some(user) {
            let cut = home.rfind(['/', '\\']).map_or(0, |i| i + 1);
            if me.as_deref() != Some(&home[cut..]) {
                return p.to_string();
            }
            home = format!("{}{user}", &home[..cut]);
        }
    }
    format!("{home}{}", &p[end..])
}

/// `os.path.join(a, b)`.
pub fn os_join(a: &str, b: &str) -> String {
    if b.starts_with('/') || a.is_empty() {
        b.to_string()
    } else if a.ends_with('/') {
        format!("{a}{b}")
    } else {
        format!("{a}/{b}")
    }
}

pub fn is_file(p: &str) -> bool {
    std::fs::metadata(p).is_ok_and(|m| m.is_file())
}

pub fn is_dir(p: &str) -> bool {
    std::fs::metadata(p).is_ok_and(|m| m.is_dir())
}

/// `os.access(p, os.X_OK)`.
#[cfg(unix)]
pub fn executable(p: &str) -> bool {
    nix::unistd::access(p, nix::unistd::AccessFlags::X_OK).is_ok()
}

/// `os.access(p, os.X_OK)`.
#[cfg(not(unix))]
pub fn executable(p: &str) -> bool {
    is_file(p)
}

/// `shutil.which(cmd)`: the first PATH entry holding it, runnable and not a folder.
#[cfg(unix)]
pub fn which(cmd: &str, env: &Env) -> Option<String> {
    let ok = |p: &str| std::fs::metadata(p).is_ok_and(|m| !m.is_dir()) && executable(p);
    if cmd.contains('/') {
        return ok(cmd).then(|| cmd.to_string());
    }
    let default = if cfg!(target_os = "macos") {
        "/usr/bin:/bin:/usr/sbin:/sbin"
    } else {
        "/bin:/usr/bin"
    };
    let path = env.get("PATH").unwrap_or(default);
    if path.is_empty() {
        return None;
    }
    let mut seen = std::collections::HashSet::new();
    path.split(':')
        .filter(|d| seen.insert(*d))
        .map(|d| os_join(d, cmd))
        .find(|p| ok(p))
}

/// `shutil.which(cmd)` on Windows: a name with a folder is looked for there, else in the current
/// folder and then PATH's (split on `;`, each once ignoring case); in each, the name as it is when it
/// ends with one of PATHEXT's extensions, then with each of them (`ffmpeg` is `ffmpeg.exe`).
#[cfg(not(unix))]
pub fn which(cmd: &str, env: &Env) -> Option<String> {
    let ok = |p: &str| std::fs::metadata(p).is_ok_and(|m| !m.is_dir());
    let join = |dir: &str, file: &str| {
        if dir.is_empty() || dir.ends_with(['\\', '/']) || (dir.len() == 2 && dir.ends_with(':')) {
            format!("{dir}{file}")
        } else {
            format!("{dir}\\{file}")
        }
    };
    let (dir, name) = match cmd.rfind(['\\', '/', ':']) {
        Some(i) => {
            let dir = &cmd[..=i];
            // (ntpath.split: the folder without its last separator, unless it is a root)
            let trimmed = dir.trim_end_matches(['\\', '/']);
            let dir = if trimmed.is_empty() || trimmed.ends_with(':') {
                dir
            } else {
                trimmed
            };
            (Some(dir), &cmd[i + 1..])
        }
        None => (None, cmd),
    };
    // (PATHEXT and NoDefaultCurrentDirectoryInExePath are the process's, as Python reads them)
    let pathext = std::env::var("PATHEXT")
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| ".COM;.EXE;.BAT;.CMD;.VBS;.JS;.WS;.MSC".into());
    let exts: Vec<&str> = pathext.split(';').filter(|e| !e.is_empty()).collect();
    let mut files: Vec<String> = exts.iter().map(|e| format!("{name}{e}")).collect();
    let upper = name.to_uppercase();
    if exts.iter().any(|e| upper.ends_with(&e.to_uppercase())) {
        files.insert(0, name.to_string());
    }
    let dirs: Vec<&str> = match dir {
        Some(d) => vec![d],
        None => {
            let path = env.get("PATH").unwrap_or(".;C:\\bin");
            if path.is_empty() {
                return None;
            }
            let mut dirs = Vec::new();
            if std::env::var_os("NoDefaultCurrentDirectoryInExePath").is_none() {
                dirs.push(".");
            }
            dirs.extend(path.split(';'));
            dirs
        }
    };
    let mut seen = std::collections::HashSet::new();
    for d in dirs {
        if seen.insert(d.to_lowercase().replace('/', "\\")) {
            for f in &files {
                let p = join(d, f);
                if ok(&p) {
                    return Some(p);
                }
            }
        }
    }
    None
}

/// An OSError as Python raises it for `path`: FileNotFoundError, IsADirectoryError...
pub fn os_error(e: &std::io::Error, path: &str) -> PyError {
    use std::io::ErrorKind as K;
    if path.contains('\0') {
        return PyError::new("ValueError", "embedded null byte");
    }
    let kind = match e.kind() {
        K::NotFound => "FileNotFoundError",
        K::PermissionDenied => "PermissionError",
        K::IsADirectory => "IsADirectoryError",
        K::NotADirectory => "NotADirectoryError",
        K::AlreadyExists => "FileExistsError",
        _ => "OSError",
    };
    let errno = e.raw_os_error().unwrap_or(0);
    #[cfg(unix)]
    let text = nix::errno::Errno::from_raw(errno).desc().to_string();
    #[cfg(unix)]
    let tag = "Errno";
    // (Windows' errors are Windows' codes: `[WinError 5] Access is denied: 'x'`, as CPython words them)
    #[cfg(not(unix))]
    let (tag, text) = ("WinError", crate::win::error_text(errno));
    PyError::new(kind, format!("[{tag} {errno}] {text}: {}", str_repr(path)))
}

/// `open(path, encoding="utf-8").read()`: `\r\n` and `\r` read as `\n`.
pub fn read_text(path: &str) -> Result<String> {
    let bytes = std::fs::read(path).map_err(|e| os_error(&e, path))?;
    let text = String::from_utf8(bytes).map_err(|e| {
        let at = e.utf8_error().valid_up_to();
        let byte = e.as_bytes().get(at).copied().unwrap_or(0);
        PyError::new(
            "UnicodeDecodeError",
            format!(
                "'utf-8' codec can't decode byte 0x{byte:02x} in position {at}: invalid start byte"
            ),
        )
    })?;
    Ok(if text.contains('\r') {
        text.replace("\r\n", "\n").replace('\r', "\n")
    } else {
        text
    })
}

/// `str.splitlines()`.
pub fn splitlines(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut chars = s.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        if matches!(
            c,
            '\n' | '\r'
                | '\x0b'
                | '\x0c'
                | '\x1c'
                | '\x1d'
                | '\x1e'
                | '\u{85}'
                | '\u{2028}'
                | '\u{2029}'
        ) {
            out.push(&s[start..i]);
            start = i + c.len_utf8();
            if c == '\r' && chars.peek().is_some_and(|&(_, n)| n == '\n') {
                chars.next();
                start += 1;
            }
        }
    }
    if start < s.len() {
        out.push(&s[start..]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn pathlib_and_expanduser() {
        assert_eq!(PurePath::new("a//./b/"), PurePath::posix("a//./b/"));
        assert_eq!(PurePath::new("a//./b/").to_string(), "a/b");
        assert_eq!(PurePath::new("").to_string(), ".");
        assert_eq!(PurePath::new("//x").to_string(), "//x");
        assert_eq!(PurePath::new("///x").to_string(), "/x");
        assert_eq!(PurePath::new(".").join("a").to_string(), "a");
        assert_eq!(PurePath::new("/r").join("/abs").to_string(), "/abs");
        assert_eq!(
            PurePath::new("rel/root").join("a/../b").to_string(),
            "rel/root/a/../b"
        );
        let mut env = Env::default();
        env.set("HOME", "/home/u/");
        assert_eq!(expanduser("~/x", &env), "/home/u/x");
        assert_eq!(expanduser("~", &env), "/home/u");
        assert_eq!(expanduser("~nouser-pytts/x", &env), "~nouser-pytts/x");
        assert!(PurePath::new("~nouser-pytts/x").expanduser(&env).is_err());
        let p = PurePath::new("/a/b.tar.gz");
        assert_eq!(
            (p.suffix(), p.stem(), p.parent().to_string()),
            (".gz", "b.tar", "/a".into())
        );
        assert_eq!(PurePath::new(".hidden").suffix(), "");
        assert_eq!(PurePath::new("x").parent().to_string(), ".");
        assert_eq!(p.with_name("c.db").unwrap().to_string(), "/a/c.db");
        assert!(PurePath::new("/").with_name("x").is_err());
        assert_eq!(PurePath::new("/a b/é").as_uri(), "file:///a%20b/%C3%A9");
        assert_eq!(normpath("//a/../b/./c/"), "//b/c");
        assert_eq!(normpath("a/../../b"), "../b");
        assert_eq!(resolve("/nonexistent/x/../y").unwrap(), "/nonexistent/y");
        assert!(resolve("a\0b").is_err());
        assert_eq!(
            splitlines("a\r\nb\rc\n\nd\u{2028}"),
            vec!["a", "b", "c", "", "d"]
        );
    }

    /// Python 3.11's `pathlib.PureWindowsPath` on each (run on any platform).
    #[test]
    fn windows_paths_as_python_reads_them() {
        let w = PurePath::windows;
        for (given, shown, abs, name, parent) in [
            (
                r"C:\Users\Adeel\.config\pytts",
                r"C:\Users\Adeel\.config\pytts",
                true,
                "pytts",
                r"C:\Users\Adeel\.config",
            ),
            (
                "C:/Users/a//./b/",
                r"C:\Users\a\b",
                true,
                "b",
                r"C:\Users\a",
            ),
            (
                r"\\server\share\x\y.db",
                r"\\server\share\x\y.db",
                true,
                "y.db",
                r"\\server\share\x",
            ),
            (
                r"\\server\share",
                r"\\server\share\",
                true,
                "",
                r"\\server\share\",
            ),
            ("C:", "C:", false, "", "C:"),
            ("C:x", "C:x", false, "x", "C:"),
            (r"\x", r"\x", false, "x", r"\"),
            ("", ".", false, "", "."),
            (".", ".", false, "", "."),
            ("a/b", r"a\b", false, "b", "a"),
            (
                r"D:\data\pytts.db",
                r"D:\data\pytts.db",
                true,
                "pytts.db",
                r"D:\data",
            ),
            ("~/x", r"~\x", false, "x", "~"),
            (r"\\server", r"\server", false, "server", r"\"),
            (r"\\\x", r"\x", false, "x", r"\"),
        ] {
            let p = w(given);
            assert_eq!(
                (
                    p.to_string().as_str(),
                    p.is_absolute(),
                    p.name(),
                    p.parent().to_string().as_str()
                ),
                (shown, abs, name, parent),
                "{given}"
            );
        }
        for (a, b, joined) in [
            (r"C:\a", r"D:\x", r"D:\x"),
            (r"C:\a", r"\x", r"C:\x"),
            (r"C:\a", "C:b", r"C:\a\b"),
            (r"C:\a", "c:b", r"C:\a\b"),
            (r"C:\a", "D:b", "D:b"),
            (r"C:\a", "b/c", r"C:\a\b\c"),
            (r"\a", r"\x", r"\x"),
            ("a", r"C:\x", r"C:\x"),
            (r"\\s\sh\a", r"\x", r"\\s\sh\x"),
        ] {
            assert_eq!(w(a).join(b).to_string(), joined, "{a} / {b}");
        }
        assert_eq!(w(r"C:\a b\é").as_uri(), "file:///C:/a%20b/%C3%A9");
        assert_eq!(
            w(r"\\server\share\a b").as_uri(),
            "file://server/share/a%20b"
        );
        let p = w(r"C:\a\b.db");
        assert_eq!(
            p.with_name("c.db").map(|x| x.to_string()).ok(),
            Some(r"C:\a\c.db".into())
        );
        for bad in [r"x\y", "C:y", "x/y"] {
            assert!(p.with_name(bad).is_err(), "{bad}");
        }
        assert_eq!((p.suffix(), p.stem()), (".db", "b"));
    }
}
