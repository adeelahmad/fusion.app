//! `mimetypes.guess_type`: a file's type from its name, as Python guesses it. The module's own
//! tables (mime_table.rs, from the Python pytts runs on), then the system's mime.types files read
//! over them once, in Python's order (`mimetypes.init`); and aiohttp's own guesser for the files
//! it serves (the tables alone, with its archive types and no encodings).

use std::collections::HashMap;
use std::sync::LazyLock;

use crate::mime_table as table;

/// A `mimetypes.MimeTypes`: extension -> type, strict and common, and the suffix and encoding maps.
pub struct Db {
    strict: HashMap<String, String>,
    common: HashMap<String, String>,
    encodings: HashMap<String, String>,
    suffixes: HashMap<String, String>,
}

fn pairs(t: &[(&str, &str)]) -> HashMap<String, String> {
    t.iter()
        .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
        .collect()
}

impl Db {
    /// `MimeTypes()`: the module's own tables.
    pub fn defaults() -> Db {
        Db {
            strict: pairs(table::TYPES),
            common: pairs(table::COMMON),
            encodings: pairs(table::ENCODINGS),
            suffixes: pairs(table::SUFFIXES),
        }
    }

    /// `add_type(type, ext, strict)`: a known extension takes the new type.
    pub fn add_type(&mut self, ftype: &str, ext: &str, strict: bool) {
        if ftype.is_empty() {
            return;
        }
        let map = if strict {
            &mut self.strict
        } else {
            &mut self.common
        };
        map.insert(ext.to_string(), ftype.to_string());
    }

    /// `read(file)`: a mime.types file (`type ext ext ...`, `#` to the line's end a comment).
    pub fn read(&mut self, path: &str) {
        let Ok(bytes) = std::fs::read(path) else {
            return;
        };
        for line in String::from_utf8_lossy(&bytes).lines() {
            let words: Vec<&str> = line
                .split(pycompat::is_space)
                .filter(|w| !w.is_empty())
                .take_while(|w| !w.starts_with('#'))
                .collect();
            if let Some((ftype, exts)) = words.split_first() {
                for ext in exts {
                    self.add_type(ftype, &format!(".{ext}"), true);
                }
            }
        }
    }

    /// `guess_type(url, strict)`: (type, encoding).
    pub fn guess_type(&self, url: &str, strict: bool) -> (Option<String>, Option<String>) {
        let path = match urlparse_scheme(url) {
            Some((scheme, rest)) if scheme.chars().count() > 1 => {
                if scheme == "data" {
                    return (Some(data_type(&rest)), None);
                }
                rest
            }
            _ => url.to_string(),
        };
        let (mut base, mut ext) = splitext(&path);
        while let Some(more) = self.suffixes.get(&ext.to_lowercase()) {
            let joined = format!("{base}{more}");
            (base, ext) = splitext(&joined);
        }
        let encoding = self.encodings.get(&ext).cloned();
        if encoding.is_some() {
            (_, ext) = splitext(&base);
        }
        let ext = ext.to_lowercase();
        if let Some(t) = self.strict.get(&ext) {
            return (Some(t.clone()), encoding);
        }
        if strict {
            return (None, encoding);
        }
        (self.common.get(&ext).cloned(), encoding)
    }
}

/// `data:[type/subtype][;params],data`: the type (text/plain when it has none).
fn data_type(url: &str) -> String {
    let Some(comma) = url.find(',') else {
        return "text/plain".into();
    };
    let head = &url[..comma];
    let t = head.find(';').map_or(head, |semi| &head[..semi]);
    if t.contains('=') || !t.contains('/') {
        "text/plain".into()
    } else {
        t.into()
    }
}

/// `urllib.parse.urlparse(url)`'s scheme and path, when it has a scheme.
fn urlparse_scheme(url: &str) -> Option<(String, String)> {
    let url: String = url
        .trim_start_matches(|c: char| c <= ' ')
        .chars()
        .filter(|c| !matches!(c, '\t' | '\r' | '\n'))
        .collect();
    let i = url.find(':')?;
    let first = url.chars().next()?;
    if i == 0
        || !first.is_ascii_alphabetic()
        || !url[..i]
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c))
    {
        return None;
    }
    let scheme = url[..i].to_ascii_lowercase();
    let mut rest = url[i + 1..].to_string();
    if let Some(after) = rest.strip_prefix("//") {
        let end = after.find(['/', '?', '#']).unwrap_or(after.len());
        rest = after[end..].to_string();
    }
    if let Some(h) = rest.find('#') {
        rest.truncate(h);
    }
    if let Some(q) = rest.find('?') {
        rest.truncate(q);
    }
    const PARAMS: [&str; 15] = [
        "", "ftp", "hdl", "prospero", "http", "imap", "https", "shttp", "rtsp", "rtspu", "sip",
        "sips", "mms", "sftp", "tel",
    ];
    if PARAMS.contains(&scheme.as_str()) && rest.contains(';') {
        let from = rest.rfind('/').unwrap_or(0);
        if let Some(semi) = rest[from..].find(';') {
            rest.truncate(from + semi);
        }
    }
    Some((scheme, rest))
}

/// `posixpath.splitext(p)`: (root, ext), the leading dots of the last part not an extension.
pub fn splitext(p: &str) -> (String, String) {
    let sep = p.rfind('/').map_or(0, |i| i + 1);
    if let Some(dot) = p.rfind('.')
        && dot >= sep
        && p[sep..dot].chars().any(|c| c != '.')
    {
        return (p[..dot].to_string(), p[dot..].to_string());
    }
    (p.to_string(), String::new())
}

/// The module's database: its tables with the system's mime.types files read over them.
pub static SYSTEM: LazyLock<Db> = LazyLock::new(|| {
    let mut db = Db::defaults();
    for f in table::KNOWN_FILES {
        if std::fs::metadata(f).is_ok_and(|m| m.is_file()) {
            db.read(f);
        }
    }
    db
});

/// aiohttp's `CONTENT_TYPES` (web_fileresponse): the tables, its archive types, no encodings.
pub static AIOHTTP: LazyLock<Db> = LazyLock::new(|| {
    let mut db = Db::defaults();
    db.encodings.clear();
    for (t, ext) in [
        ("application/gzip", ".gz"),
        ("application/x-brotli", ".br"),
        ("application/x-bzip2", ".bz2"),
        ("application/x-compress", ".Z"),
        ("application/x-xz", ".xz"),
    ] {
        db.add_type(t, ext, true);
    }
    db
});

/// `mimetypes.guess_type(url)[0]`.
pub fn guess_type(url: &str) -> Option<String> {
    SYSTEM.guess_type(url, true).0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guesses_as_python() {
        let db = Db::defaults();
        assert_eq!(
            db.guess_type("a.WAV", true).0.as_deref(),
            Some("audio/x-wav")
        );
        assert_eq!(
            db.guess_type("x.tar.gz", true),
            (Some("application/x-tar".into()), Some("gzip".into()))
        );
        assert_eq!(
            db.guess_type("x.tgz", true),
            (Some("application/x-tar".into()), Some("gzip".into()))
        );
        assert_eq!(db.guess_type(".mp3", true).0, None);
        assert_eq!(db.guess_type("/a/b.c/name", true).0, None);
        assert_eq!(
            db.guess_type("http://h/x.mp3?y.wav", true).0.as_deref(),
            Some("audio/mpeg")
        );
        assert_eq!(
            db.guess_type("data:image/png;base64,xx", true).0.as_deref(),
            Some("image/png")
        );
        assert_eq!(
            AIOHTTP.guess_type("x.gz", true).0.as_deref(),
            Some("application/gzip")
        );
        assert_eq!(splitext("..a"), ("..a".into(), String::new()));
        assert_eq!(splitext("a/.b.c"), ("a/.b".into(), ".c".into()));
    }
}
