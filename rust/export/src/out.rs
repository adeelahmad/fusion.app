//! The folder an export is written to: every file under its own name, whole or not there at all, with its checksum.
//!
//! `checksums.sha256` is also how far it got. It grows a line at a time, so an export that stopped goes on where it was:
//! a file it names that's still there, as big and as old as what it came from, isn't copied again.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{self, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use fusion_config::PyError;
use sha2::{Digest, Sha256};

pub const SUMS: &str = "checksums.sha256";
/// Ends the name of a file being written.
const PART: &str = ".part";

/// Why an export doesn't go on.
#[derive(Debug)]
pub enum Stop {
    /// The person stopped it.
    Asked,
    /// Nothing more can be written there.
    Broken(String),
    /// This part of it can't be read; the others can.
    Part(String),
}

pub type Go<T> = Result<T, Stop>;

impl From<PyError> for Stop {
    fn from(e: PyError) -> Stop {
        Stop::Part(e.message)
    }
}

impl From<String> for Stop {
    fn from(e: String) -> Stop {
        Stop::Part(e)
    }
}

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}

/// Something that couldn't be exported, for the list of what's missing.
#[derive(Debug, Clone, PartialEq)]
pub struct Missing {
    pub what: String,
    pub why: String,
}

pub struct Out {
    root: PathBuf,
    sums: File,
    /// What an earlier try wrote, by name.
    had: HashMap<String, String>,
    /// Every name of this one, in small letters (a Mac and Windows tell no others apart).
    names: HashSet<String>,
    done: Vec<(String, String)>,
    pub missing: Vec<Missing>,
    pub bytes: u64,
}

/// A path below the export as it's written everywhere: `Notes/Trip.md`.
pub fn slashed(p: &Path) -> String {
    p.components()
        .map(|c| c.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

fn with(p: &Path, end: &str) -> PathBuf {
    let mut n = p.as_os_str().to_owned();
    n.push(end);
    PathBuf::from(n)
}

impl Out {
    /// `root`, which is there: a new export's folder, or one that stopped.
    pub fn open(root: &Path) -> Go<Out> {
        let at = root.join(SUMS);
        let had = std::fs::read_to_string(&at)
            .unwrap_or_default()
            .lines()
            .filter_map(|l| l.split_once("  "))
            .filter(|(sum, _)| sum.len() == 64)
            .map(|(sum, name)| (name.to_string(), sum.to_string()))
            .collect();
        let sums = File::options()
            .create(true)
            .append(true)
            .open(&at)
            .map_err(|e| broken(root, &e))?;
        Ok(Out {
            root: root.to_path_buf(),
            sums,
            had,
            names: HashSet::new(),
            done: Vec::new(),
            missing: Vec::new(),
            bytes: 0,
        })
    }

    pub fn miss(&mut self, what: impl Into<String>, why: impl Into<String>) {
        self.missing.push(Missing {
            what: what.into(),
            why: why.into(),
        });
    }

    /// A name nothing else in this export has: `Trip.md`, then `Trip (2).md`.
    pub fn free(&mut self, rel: &Path) -> PathBuf {
        let dir = rel.parent().unwrap_or(Path::new(""));
        let name = rel
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let (stem, ext) = match name.rsplit_once('.') {
            Some((s, e)) if !s.is_empty() && e.len() <= 12 => (s.to_string(), format!(".{e}")),
            _ => (name, String::new()),
        };
        let mut n = 1;
        loop {
            let p = dir.join(if n == 1 {
                format!("{stem}{ext}")
            } else {
                format!("{stem} ({n}){ext}")
            });
            if self.names.insert(slashed(&p).to_lowercase()) {
                return p;
            }
            n += 1;
        }
    }

    fn noted(&mut self, rel: &Path, sum: String, size: u64) -> Go<()> {
        let name = slashed(rel);
        writeln!(self.sums, "{sum}  {name}").map_err(|e| broken(&self.root, &e))?;
        self.names.insert(name.to_lowercase());
        self.done.push((name, sum));
        self.bytes += size;
        Ok(())
    }

    /// A file written a piece at a time. `rel` is a name from [`Out::free`].
    pub fn start(&self, rel: &Path) -> Go<Making> {
        let to = self.root.join(rel);
        if let Some(dir) = to.parent() {
            std::fs::create_dir_all(dir).map_err(|e| broken(&self.root, &e))?;
        }
        let part = with(&to, PART);
        let f = File::create(&part).map_err(|e| broken(&self.root, &e))?;
        Ok(Making {
            f: BufWriter::with_capacity(1 << 18, f),
            sum: Sha256::new(),
            size: 0,
            rel: rel.to_path_buf(),
            part,
            to,
            root: self.root.clone(),
            kept: false,
        })
    }

    pub fn finish(&mut self, m: Making) -> Go<()> {
        let (rel, sum, size) = m.keep(None)?;
        self.noted(&rel, sum, size)
    }

    /// A whole file. Says the name it got.
    pub fn put(&mut self, rel: impl AsRef<Path>, bytes: impl AsRef<[u8]>) -> Go<PathBuf> {
        let rel = self.free(rel.as_ref());
        let mut m = self.start(&rel)?;
        m.add(bytes.as_ref())?;
        self.finish(m)?;
        Ok(rel)
    }

    /// Whether an earlier try already brought this one, as it is now.
    fn has(&self, rel: &Path, size: u64, when: Option<SystemTime>) -> Option<String> {
        let sum = self.had.get(&slashed(rel))?;
        let m = std::fs::metadata(self.root.join(rel)).ok()?;
        // (a USB stick keeps times to two seconds)
        let near = |a: SystemTime, b: SystemTime| {
            a.duration_since(b)
                .or_else(|_| b.duration_since(a))
                .is_ok_and(|d| d.as_secs() <= 2)
        };
        let same = m.is_file()
            && m.len() == size
            && when.is_some_and(|w| m.modified().is_ok_and(|t| near(t, w)));
        same.then(|| sum.clone())
    }

    /// A copy of a file, with its date. `size`: of its contents. False: it can't be read, or doesn't fit in what's
    /// written there, and it's on the list of what's missing. `go`: asked now and then in a long one.
    pub fn copy(
        &mut self,
        rel: &Path,
        from: &mut dyn Read,
        size: u64,
        when: Option<SystemTime>,
        go: &dyn Fn(u64) -> bool,
    ) -> Go<bool> {
        if let Some(sum) = self.has(rel, size, when) {
            go(size);
            self.noted(rel, sum, size)?;
            return Ok(true);
        }
        let mut m = self.start(rel)?;
        let mut buf = vec![0u8; 1 << 20];
        loop {
            let n = match from.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => {
                    self.miss(slashed(rel), format!("It couldn't be read: {e}"));
                    return Ok(false);
                }
            };
            match m.write(&buf[..n]) {
                Ok(()) => {}
                // (a USB stick formatted as FAT takes nothing over 4 GB: the rest still goes)
                Err(e) if e.kind() == io::ErrorKind::FileTooLarge => {
                    self.miss(
                        slashed(rel),
                        "This drive's format doesn't take files this big (over 4 GB). Format it as exFAT, or \
                         export to another drive.",
                    );
                    return Ok(false);
                }
                Err(e) => return Err(broken(&self.root, &e)),
            }
            if !go(n as u64) {
                return Err(Stop::Asked);
            }
        }
        let (rel, sum, size) = m.keep(when)?;
        self.noted(&rel, sum, size)?;
        Ok(true)
    }

    /// A file that something else writes, to the path it's given. The inner error is why it couldn't.
    pub fn made(
        &mut self,
        rel: &Path,
        write: impl FnOnce(&Path) -> Result<(), String>,
    ) -> Go<Result<(), String>> {
        let rel = self.free(rel);
        let mut m = self.start(&rel)?;
        if let Err(e) = write(&m.part) {
            return Ok(Err(e));
        }
        let mut f = File::open(&m.part).map_err(|e| broken(&self.root, &e))?;
        m.size = io::copy(&mut f, &mut m.sum).map_err(|e| broken(&self.root, &e))?;
        drop(f);
        self.finish(m)?;
        Ok(Ok(()))
    }

    /// How many files and bytes there are so far.
    pub fn count(&self) -> (usize, u64) {
        (self.done.len(), self.bytes)
    }

    /// Everything's there: the checksums in order, once each, and nothing an earlier try left that this one didn't write.
    pub fn end(mut self) -> Go<(usize, u64)> {
        let now: HashSet<&str> = self.done.iter().map(|(n, _)| n.as_str()).collect();
        for name in self.had.keys().filter(|n| !now.contains(n.as_str())) {
            // (only names this program wrote down, and only below the export's folder)
            if Path::new(name)
                .components()
                .all(|c| matches!(c, std::path::Component::Normal(_)))
            {
                let _ = std::fs::remove_file(self.root.join(name));
            }
        }
        self.done.sort();
        let text: String = self
            .done
            .iter()
            .map(|(n, s)| format!("{s}  {n}\n"))
            .collect();
        let at = self.root.join(SUMS);
        let part = with(&at, PART);
        std::fs::write(&part, text)
            .and_then(|()| std::fs::rename(&part, &at))
            .map_err(|e| broken(&self.root, &e))?;
        Ok((self.done.len(), self.bytes))
    }
}

/// What to say when nothing more can be written.
pub fn broken(root: &Path, e: &io::Error) -> Stop {
    let place = root
        .parent()
        .map(|p| p.display().to_string())
        .unwrap_or_default();
    Stop::Broken(match e.kind() {
        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => format!(
            "The disk {place} is on is full. Make room and press Go on, or export somewhere else."
        ),
        io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem => {
            format!("Fusion can't write in {place}. Pick another folder.")
        }
        _ if !root.is_dir() => format!(
            "{} isn't there any more. Is its drive connected? Connect it and press Go on.",
            root.display()
        ),
        _ => format!("Writing in {place} failed: {e}"),
    })
}

/// A file being written; dropped before it's finished, it's gone.
pub struct Making {
    f: BufWriter<File>,
    sum: Sha256,
    size: u64,
    rel: PathBuf,
    part: PathBuf,
    to: PathBuf,
    root: PathBuf,
    kept: bool,
}

impl Making {
    fn write(&mut self, b: &[u8]) -> io::Result<()> {
        self.f.write_all(b)?;
        self.sum.update(b);
        self.size += b.len() as u64;
        Ok(())
    }

    pub fn add(&mut self, b: impl AsRef<[u8]>) -> Go<()> {
        self.write(b.as_ref()).map_err(|e| broken(&self.root, &e))
    }

    fn keep(mut self, when: Option<SystemTime>) -> Go<(PathBuf, String, u64)> {
        let done = (|| {
            self.f.flush()?;
            if let Some(t) = when {
                // (a file whose date can't be set is copied again next time, nothing worse)
                let _ = self.f.get_ref().set_modified(t);
            }
            std::fs::rename(&self.part, &self.to)
        })();
        done.map_err(|e| broken(&self.root, &e))?;
        self.kept = true;
        let sum = hex(&std::mem::take(&mut self.sum).finalize());
        Ok((std::mem::take(&mut self.rel), sum, self.size))
    }
}

impl Drop for Making {
    fn drop(&mut self) {
        if !self.kept {
            let _ = std::fs::remove_file(&self.part);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_differ_in_more_than_capitals() {
        let d = tempfile::tempdir().unwrap();
        let mut o = Out::open(d.path()).unwrap();
        assert_eq!(o.free(Path::new("a/Trip.md")), Path::new("a/Trip.md"));
        assert_eq!(o.free(Path::new("a/trip.md")), Path::new("a/trip (2).md"));
        assert_eq!(o.free(Path::new("b/Trip.md")), Path::new("b/Trip.md"));
        assert_eq!(o.free(Path::new("a/v1. Trip")), Path::new("a/v1. Trip"));
    }

    #[test]
    fn what_was_copied_isnt_copied_again_and_whats_left_over_goes() {
        let d = tempfile::tempdir().unwrap();
        let when = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_600_000_000);
        let mut o = Out::open(d.path()).unwrap();
        let go = |_| true;
        let one = o.free(Path::new("one.bin"));
        assert!(
            o.copy(&one, &mut &b"12345"[..], 5, Some(when), &go)
                .unwrap()
        );
        o.put("old.txt", "old").unwrap();
        drop(o); // (stopped)
        let mut o = Out::open(d.path()).unwrap();
        let one = o.free(Path::new("one.bin"));
        // (what it reads now is something else: had it read it, the file would have changed)
        assert!(
            o.copy(&one, &mut &b"67890"[..], 5, Some(when), &go)
                .unwrap()
        );
        assert_eq!(std::fs::read(d.path().join("one.bin")).unwrap(), b"12345");
        // another size: read again
        o.put("new.txt", "new").unwrap();
        assert_eq!(o.end().unwrap(), (2, 8));
        assert!(!d.path().join("old.txt").exists());
        let sums = std::fs::read_to_string(d.path().join(SUMS)).unwrap();
        assert_eq!(
            sums.lines().map(|l| &l[66..]).collect::<Vec<_>>(),
            ["new.txt", "one.bin"]
        );
        assert!(sums.starts_with(&hex(&Sha256::digest(b"new"))));
    }

    #[test]
    fn stopped_in_the_middle_leaves_no_half_file() {
        let d = tempfile::tempdir().unwrap();
        let mut o = Out::open(d.path()).unwrap();
        let rel = o.free(Path::new("x/big.bin"));
        let r = o.copy(&rel, &mut &b"12345"[..], 5, None, &|_| false);
        assert!(matches!(r, Err(Stop::Asked)));
        assert_eq!(std::fs::read_dir(d.path().join("x")).unwrap().count(), 0);
    }
}
