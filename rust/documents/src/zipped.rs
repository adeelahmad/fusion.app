//! Zip files (Office Open XML, OpenDocument, EPUB), read with limits so a small file can't unpack into gigabytes.

use std::io::Read;
use std::path::Path;

use crate::read::{Limits, ReadError};

pub struct Zipped {
    archive: zip::ZipArchive<std::fs::File>,
    limits: Limits,
    taken: u64,
}

impl Zipped {
    pub fn open(path: &Path, limits: &Limits) -> Result<Zipped, ReadError> {
        let f = std::fs::File::open(path).map_err(|e| ReadError::io(path, &e))?;
        let archive = zip::ZipArchive::new(f).map_err(|e| {
            ReadError::broken(format!("{} isn't a readable zip: {e}", path.display()))
        })?;
        Ok(Zipped {
            archive,
            limits: *limits,
            taken: 0,
        })
    }

    pub fn names(&self) -> Vec<String> {
        self.archive
            .file_names()
            .filter_map(|n| n.ok().map(|n| n.into_owned()))
            .collect()
    }

    pub fn has(&self, name: &str) -> bool {
        self.archive.index_for_name(name).is_some()
    }

    /// One entry's bytes; `None` when it isn't there.
    pub fn get(&mut self, name: &str) -> Result<Option<Vec<u8>>, ReadError> {
        let Some(i) = self.archive.index_for_name(name) else {
            return Ok(None);
        };
        let entry = self
            .archive
            .by_index(i)
            .map_err(|e| ReadError::broken(format!("{name} in the zip doesn't read: {e}")))?;
        if entry.encrypted() {
            return Err(ReadError::locked("the document is locked with a password"));
        }
        let room = self
            .limits
            .entry_bytes
            .min(self.limits.zip_bytes.saturating_sub(self.taken));
        let mut out = Vec::new();
        entry
            .take(room + 1)
            .read_to_end(&mut out)
            .map_err(|e| ReadError::broken(format!("{name} in the zip doesn't read: {e}")))?;
        if out.len() as u64 > room {
            return Err(ReadError::too_big(format!(
                "{name} unpacks to more than {} MB: left alone (it may be a zip bomb)",
                room >> 20
            )));
        }
        self.taken += out.len() as u64;
        Ok(Some(out))
    }

    /// One XML entry, parsed.
    pub fn xml(&mut self, name: &str) -> Result<Option<crate::xml::Node>, ReadError> {
        match self.get(name)? {
            Some(b) => crate::xml::parse(&b).map(Some),
            None => Ok(None),
        }
    }
}

/// A path relative to a part's folder, resolved (`../media/a.png` from `word/document.xml`), percent-decoded.
pub fn resolve(base_dir: &str, href: &str) -> String {
    let href = percent_decode(href.split('#').next().unwrap_or(href));
    if let Some(abs) = href.strip_prefix('/') {
        return abs.to_string();
    }
    let mut parts: Vec<&str> = base_dir.split('/').filter(|p| !p.is_empty()).collect();
    for seg in href.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            s => parts.push(s),
        }
    }
    parts.join("/")
}

/// The folder a zip entry is in (`OEBPS/content.opf` is `OEBPS`).
pub fn dir_of(name: &str) -> &str {
    name.rsplit_once('/').map_or("", |(d, _)| d)
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let Some(h) = s.get(i + 1..i + 3)
            && let Ok(v) = u8::from_str_radix(h, 16)
        {
            out.push(v);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}
