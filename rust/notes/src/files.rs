//! What was given, as one set of files: zips, zips inside them, folders and lone files. Nothing is unpacked: a file is
//! read where it is, and a zip kept inside another as it is (Notion's parts) is read there too. One that's packed twice
//! is unpacked into `work` first.

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use crate::Trouble;
use crate::when::civil;

pub trait Source: Read + Seek + Send {}
impl<T: Read + Seek + Send> Source for T {}

type Zip = zip::ZipArchive<Box<dyn Source>>;

/// A stretch of a file.
struct Slice {
    file: BufReader<File>,
    start: u64,
    len: u64,
    at: u64,
}

impl Read for Slice {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let left = self.len.saturating_sub(self.at);
        let most = usize::try_from(left).unwrap_or(usize::MAX).min(buf.len());
        let n = self.file.read(&mut buf[..most])?;
        self.at += n as u64;
        Ok(n)
    }
}

impl Seek for Slice {
    fn seek(&mut self, to: SeekFrom) -> std::io::Result<u64> {
        let at = match to {
            SeekFrom::Start(n) => i128::from(n),
            SeekFrom::End(n) => i128::from(self.len) + i128::from(n),
            SeekFrom::Current(n) => i128::from(self.at) + i128::from(n),
        };
        let at = u64::try_from(at).map_err(|_| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "before the start")
        })?;
        let now = self.start + self.at;
        let delta = i128::from(self.start + at) - i128::from(now);
        // (a short step stays in what's been read ahead)
        match i64::try_from(delta) {
            Ok(d) => self.file.seek_relative(d)?,
            Err(_) => {
                self.file.seek(SeekFrom::Start(self.start + at))?;
            }
        }
        self.at = at;
        Ok(at)
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Place {
    Zip(usize, usize),
    Disk(PathBuf),
}

/// One file of the set.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    /// Its path in the export, with `/`, without the folder an export puts everything in.
    pub path: String,
    pub size: u64,
    /// Zip's checksum; a file on the disk has its date instead. Only ever compared.
    pub mark: u64,
    /// When it was last changed, as the zip says (its own clock, taken as UTC).
    pub changed: Option<i64>,
    place: Place,
}

pub struct Files {
    pub all: Vec<Entry>,
    by_path: HashMap<String, usize>,
    zips: Vec<Zip>,
    /// Zips unpacked for the time being.
    made: Vec<PathBuf>,
    /// (name, why)
    pub left: Vec<(String, String)>,
    /// What was given, by name: `iCloud Notes.zip`.
    pub names: Vec<String>,
}

impl Drop for Files {
    fn drop(&mut self) {
        self.zips.clear();
        for p in &self.made {
            let _ = std::fs::remove_file(p);
        }
    }
}

/// How deep zips may be inside zips, and how many files are taken at most.
const DEEP: usize = 3;
const MOST: usize = 2_000_000;

fn litter(path: &str) -> bool {
    let last = path.rsplit('/').next().unwrap_or(path);
    path.starts_with("__MACOSX/")
        || last.starts_with("._")
        || matches!(last, ".DS_Store" | "Thumbs.db" | "desktop.ini")
}

/// A path with nothing in it that leads elsewhere.
pub fn clean(path: &str) -> String {
    path.split(['/', '\\'])
        .filter(|s| !matches!(*s, "" | "." | ".."))
        .collect::<Vec<_>>()
        .join("/")
}

/// Whether a zip in a zip is a part of the export rather than a file somebody kept in their notes.
fn is_part(path: &str) -> bool {
    let last = path.rsplit('/').next().unwrap_or(path).to_lowercase();
    last.ends_with(".zip")
        && (last.starts_with("exportblock-") || last.starts_with("export-") || {
            let stem = last.trim_end_matches(".zip");
            stem.rsplit_once("part-")
                .is_some_and(|(_, n)| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
        })
}

/// `Export-0123…`: a folder that only says it's an export, so parts of one export have the same paths.
fn without_wrapper(path: &str) -> &str {
    match path.split_once('/') {
        Some((first, rest)) => {
            let f = first.to_lowercase();
            let id = f
                .strip_prefix("exportblock-")
                .or_else(|| f.strip_prefix("export-"));
            if id.is_some_and(|id| {
                id.len() >= 32
                    && id
                        .chars()
                        .take(32)
                        .all(|c| c.is_ascii_hexdigit() || c == '-')
            }) {
                rest
            } else {
                path
            }
        }
        None => path,
    }
}

fn zip_error(name: &str, e: &zip::result::ZipError) -> String {
    format!("{name} can't be opened: {e}. It may not have come down whole: download it again.")
}

impl Files {
    pub fn open(given: &[PathBuf], work: &Path) -> Result<Files, Trouble> {
        let mut f = Files {
            all: Vec::new(),
            by_path: HashMap::new(),
            zips: Vec::new(),
            made: Vec::new(),
            left: Vec::new(),
            names: Vec::new(),
        };
        for p in given {
            let name = p
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            f.names.push(name.clone());
            let m = std::fs::metadata(p)
                .map_err(|e| Trouble::End(format!("{} can't be read: {e}.", p.display())))?;
            if m.is_dir() {
                f.folder(p, "", 0, work)?;
            } else if is_zip(p) {
                let r = File::open(p)
                    .map_err(|e| Trouble::End(format!("{} can't be read: {e}.", p.display())))?;
                f.zip(Box::new(BufReader::new(r)), p, 0, &name, work, 0)?;
            } else {
                f.disk(p.clone(), &name, &m);
            }
        }
        if f.all.is_empty() {
            return Err(Trouble::End(match f.left.first() {
                Some((n, why)) => format!("{n}: {why}"),
                None => "There's nothing in it.".into(),
            }));
        }
        Ok(f)
    }

    fn put(&mut self, e: Entry) {
        if self.all.len() >= MOST {
            return;
        }
        match self.by_path.get(&e.path) {
            // the same file in two parts, or the same zip given twice
            Some(_) => {}
            None => {
                self.by_path.insert(e.path.clone(), self.all.len());
                self.all.push(e);
            }
        }
    }

    fn disk(&mut self, p: PathBuf, path: &str, m: &std::fs::Metadata) {
        let changed = m
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok());
        let path = without_wrapper(&clean(path)).to_string();
        if litter(&path) {
            return;
        }
        self.put(Entry {
            path,
            size: m.len(),
            mark: changed.map_or(0, |d| d.as_nanos() as u64),
            changed: changed.map(|d| d.as_secs() as i64),
            place: Place::Disk(p),
        });
    }

    fn folder(&mut self, dir: &Path, under: &str, deep: usize, work: &Path) -> Result<(), Trouble> {
        if deep > 64 {
            return Ok(());
        }
        let mut inside: Vec<_> = std::fs::read_dir(dir)
            .map_err(|e| Trouble::End(format!("{} can't be read: {e}.", dir.display())))?
            .flatten()
            .collect();
        inside.sort_by_key(std::fs::DirEntry::file_name);
        for e in inside {
            let name = e.file_name().to_string_lossy().into_owned();
            let path = if under.is_empty() {
                name.clone()
            } else {
                format!("{under}/{name}")
            };
            // (a link could go in circles, or out of what was given)
            let Ok(kind) = e.file_type() else { continue };
            if kind.is_dir() {
                self.folder(&e.path(), &path, deep + 1, work)?;
            } else if kind.is_file() {
                let p = e.path();
                if (is_part(&name) || under.is_empty()) && is_zip(&p) {
                    let r = File::open(&p).map_err(|e| {
                        Trouble::End(format!("{} can't be read: {e}.", p.display()))
                    })?;
                    self.zip(Box::new(BufReader::new(r)), &p, 0, &name, work, 0)?;
                } else if let Ok(m) = e.metadata() {
                    self.disk(p, &path, &m);
                }
            }
        }
        Ok(())
    }

    /// `file` and `base`: where on the disk this zip is, to read a part kept inside it where it is.
    fn zip(
        &mut self,
        r: Box<dyn Source>,
        file: &Path,
        base: u64,
        name: &str,
        work: &Path,
        deep: usize,
    ) -> Result<(), Trouble> {
        let mut z = zip::ZipArchive::new(r).map_err(|e| Trouble::End(zip_error(name, &e)))?;
        let mut parts = Vec::new();
        let mut here = Vec::new();
        let mut locked = 0;
        for i in 0..z.len() {
            let e = match z.by_index_raw(i) {
                Ok(e) => e,
                Err(_) => {
                    self.left
                        .push((format!("{name}, file {}", i + 1), "it's damaged".into()));
                    continue;
                }
            };
            let path = clean(&e.name().map(|n| n.into_owned()).unwrap_or_default());
            if e.is_dir() || path.is_empty() || litter(&path) {
                continue;
            }
            if e.encrypted() {
                locked += 1;
                continue;
            }
            let changed = e.last_modified().filter(|t| t.year() > 1980).map(|t| {
                civil(
                    t.year().into(),
                    t.month().into(),
                    t.day().into(),
                    t.hour().into(),
                    t.minute().into(),
                    t.second().into(),
                )
            });
            let stored = e.compression() == zip::CompressionMethod::Stored;
            let (size, mark, start) = (e.size(), u64::from(e.crc32()), e.data_start());
            if path.to_lowercase().ends_with(".zip") {
                parts.push((
                    i,
                    path,
                    size,
                    mark,
                    changed,
                    stored.then_some(start).flatten(),
                ));
            } else {
                here.push((i, path, size, mark, changed));
            }
        }
        if locked > 0 {
            self.left.push((
                format!("{locked} files in {name}"),
                "they're locked with a password".into(),
            ));
        }
        let n = self.zips.len();
        let only_zips = here
            .iter()
            .all(|(_, p, ..)| !p.contains('/') && !crate::plain::is_note(p));
        for (i, path, size, mark, changed) in here {
            self.put(Entry {
                path: without_wrapper(&path).to_string(),
                size,
                mark,
                changed,
                place: Place::Zip(n, i),
            });
        }
        let mut open = Vec::new();
        for (i, path, size, mark, changed, start) in parts {
            if deep + 1 < DEEP && (only_zips || is_part(&path)) {
                open.push((i, path, size, start));
            } else {
                self.put(Entry {
                    path: without_wrapper(&path).to_string(),
                    size,
                    mark,
                    changed,
                    place: Place::Zip(n, i),
                });
            }
        }
        // (kept before the parts are opened: their numbers follow)
        self.zips.push(z);
        for (i, path, size, start) in open {
            let inner = path.rsplit('/').next().unwrap_or(&path).to_string();
            if let Some(start) = start {
                let start = base + start;
                let f = File::open(file)
                    .and_then(|mut f| f.seek(SeekFrom::Start(start)).map(|_| f))
                    .map_err(|e| Trouble::End(format!("{} can't be read: {e}.", file.display())))?;
                let r = Slice {
                    file: BufReader::with_capacity(64 * 1024, f),
                    start,
                    len: size,
                    at: 0,
                };
                self.zip(Box::new(r), file, start, &inner, work, deep + 1)?;
            } else {
                std::fs::create_dir_all(work).map_err(|e| crate::bring::cannot_write(&e))?;
                let to = work.join(format!("part-{}-{n}-{i}.zip", std::process::id()));
                self.made.push(to.clone());
                let whole = std::fs::metadata(&to).is_ok_and(|m| m.len() == size);
                if !whole {
                    let mut e = self.zips[n]
                        .by_index(i)
                        .map_err(|e| Trouble::End(zip_error(&inner, &e)))?;
                    let mut out = File::create(&to).map_err(|e| crate::bring::cannot_write(&e))?;
                    std::io::copy(&mut (&mut e).take(size + 1), &mut out)
                        .map_err(|e| Trouble::End(format!("{inner} couldn't be unpacked: {e}.")))?;
                    out.flush().map_err(|e| crate::bring::cannot_write(&e))?;
                }
                let f = File::open(&to)
                    .map_err(|e| Trouble::End(format!("{} can't be read: {e}.", to.display())))?;
                self.zip(Box::new(BufReader::new(f)), &to, 0, &inner, work, deep + 1)?;
            }
        }
        Ok(())
    }

    pub fn at(&self, path: &str) -> Option<usize> {
        self.by_path.get(path).copied()
    }

    /// Reads a file through `f`.
    pub fn read<T>(
        &mut self,
        i: usize,
        f: impl FnOnce(&mut dyn Read) -> Result<T, Trouble>,
    ) -> Result<T, Trouble> {
        let e = &self.all[i];
        match &e.place {
            Place::Disk(p) => {
                let mut r =
                    File::open(p).map_err(|e| Trouble::This(format!("it can't be read: {e}")))?;
                f(&mut r)
            }
            Place::Zip(z, n) => {
                // (one more than it says it is, to notice a zip that swells)
                let most = e.size + 1;
                let mut r = self.zips[*z]
                    .by_index(*n)
                    .map_err(|e| Trouble::This(format!("it can't be read: {e}")))?;
                f(&mut (&mut r).take(most))
            }
        }
    }

    /// A text file, up to `most` bytes.
    pub fn text(&mut self, i: usize, most: u64) -> Result<String, Trouble> {
        let size = self.all[i].size;
        if size > most {
            return Err(Trouble::This(format!(
                "it's {} MB of text: at most {} MB are read",
                size >> 20,
                most >> 20
            )));
        }
        self.read(i, |r| {
            let mut b = Vec::new();
            r.read_to_end(&mut b)
                .map_err(|e| Trouble::This(format!("it can't be read: {e}")))?;
            let text = String::from_utf8_lossy(&b);
            Ok(text.trim_start_matches('\u{feff}').to_string())
        })
    }
}

pub fn is_zip(p: &Path) -> bool {
    let mut head = [0u8; 4];
    File::open(p)
        .and_then(|mut f| f.read_exact(&mut head))
        .is_ok_and(|()| head == *b"PK\x03\x04" || head == *b"PK\x05\x06")
}
