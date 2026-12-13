//! pipeline.py's files beside each recording: the outputs' names (`SUFFIXES`, `output_base`, `outputs`),
//! `size`, `write_atomic`, `unlink`, and the markers that aren't outputs.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use sha1::{Digest, Sha1};

/// (name, suffix) in the original's order (its Outputs fields).
pub const SUFFIXES: [(&str, &str); 10] = [
    ("transcript", ".transcription.txt"),
    ("translation", ".transcription.translated.eng.txt"),
    ("skipped", ".transcription.skipped"),
    ("srt", ".transcription.srt"),
    ("translation_srt", ".transcription.translated.eng.srt"),
    ("deferred", ".transcription.deferred"),
    ("dialog", ".transcription.dialog.txt"),
    ("json", ".transcription.json"),
    ("restored", ".restored.flac"),
    ("partial", ".transcription.partial"),
];

/// Bookkeeping next to a file, not outputs (never backed up).
pub const MARKERS: [&str; 2] = [".deferred", ".partial"];

/// `pytts extract` writes <file>.speakers/: never media to transcribe.
pub const OWN_DIRS: [&str; 1] = [".speakers"];

/// Bytes in a file name (macOS, Linux, Windows).
pub const NAME_MAX: usize = 255;

/// The files of one recording.
#[derive(Debug, Clone, PartialEq)]
pub struct Outputs {
    pub transcript: PathBuf,
    pub translation: PathBuf,
    pub skipped: PathBuf,
    pub srt: PathBuf,
    pub translation_srt: PathBuf,
    pub deferred: PathBuf,
    pub dialog: PathBuf,
    pub json: PathBuf,
    pub restored: PathBuf,
    pub partial: PathBuf,
}

impl Outputs {
    /// Every path, in the original's order (`for p in out`).
    pub fn all(&self) -> [&PathBuf; 10] {
        [
            &self.transcript,
            &self.translation,
            &self.skipped,
            &self.srt,
            &self.translation_srt,
            &self.deferred,
            &self.dialog,
            &self.json,
            &self.restored,
            &self.partial,
        ]
    }

    /// The outputs that are files now, markers left out (what a backup moves).
    pub fn existing_outputs(&self) -> Vec<&PathBuf> {
        self.all()
            .into_iter()
            .filter(|p| p.is_file() && !is_marker(p))
            .collect()
    }
}

/// `p.suffix in MARKERS`: Python's suffix is the last dot's part of the name.
pub fn is_marker(p: &Path) -> bool {
    let name = p
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    match name.rfind('.') {
        Some(i) if i > 0 => MARKERS.contains(&&name[i..]),
        _ => false,
    }
}

/// The name's bytes (`name.encode("utf-8", "surrogateescape")`: a name that isn't UTF-8 keeps its bytes).
fn name_bytes(src: &Path) -> Vec<u8> {
    let name = src.file_name().unwrap_or_default();
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        name.as_bytes().to_vec()
    }
    #[cfg(not(unix))]
    {
        name.to_string_lossy().into_owned().into_bytes()
    }
}

#[cfg(unix)]
fn os_name(bytes: Vec<u8>) -> OsString {
    use std::os::unix::ffi::OsStringExt;
    OsString::from_vec(bytes)
}

#[cfg(not(unix))]
fn os_name(bytes: Vec<u8>) -> OsString {
    OsString::from(String::from_utf8_lossy(&bytes).into_owned())
}

/// `output_base(src)`: the recording's own name, shortened (with a hash of it, so it stays its own) when
/// the longest output name would pass the file system's limit.
pub fn output_base(src: &Path) -> OsString {
    let raw = name_bytes(src);
    let longest = SUFFIXES.iter().map(|(_, s)| s.len()).max().unwrap_or(0) + ".partial".len();
    if raw.len() + longest <= NAME_MAX {
        return os_name(raw);
    }
    let room = NAME_MAX.saturating_sub(longest + 9); // "~" + 8 hex
    let cut = &raw[..room.min(raw.len())];
    // .decode("utf-8", "ignore").rstrip(): bytes that don't decode are dropped
    let head: String = cut.utf8_chunks().map(|c| c.valid()).collect();
    let head = head.trim_end();
    let digest = Sha1::digest(&raw);
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    OsString::from(format!("{head}~{}", &hex[..8]))
}

/// `outputs(src)`.
pub fn outputs(src: &Path) -> Outputs {
    let base = output_base(src);
    let p = |i: usize| {
        let mut n = base.clone();
        n.push(SUFFIXES[i].1);
        src.with_file_name(n)
    };
    Outputs {
        transcript: p(0),
        translation: p(1),
        skipped: p(2),
        srt: p(3),
        translation_srt: p(4),
        deferred: p(5),
        dialog: p(6),
        json: p(7),
        restored: p(8),
        partial: p(9),
    }
}

/// `size(path)`: 0 when it can't be read.
pub fn size(path: &Path) -> u64 {
    path.metadata().map(|m| m.len()).unwrap_or(0)
}

/// `write_atomic(path, text)`: through `<name>.partial`, then moved in.
pub fn write_atomic(path: &Path, text: &str) -> std::io::Result<()> {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tmp = path.with_file_name(format!("{name}.partial"));
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path)
}

/// `unlink(path)`: gone if it was there; a failure is only logged.
pub fn unlink(path: &Path) {
    if let Err(e) = std::fs::remove_file(path)
        && e.kind() != std::io::ErrorKind::NotFound
    {
        log::warn!("can't remove {}: {e}", path.display());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_beside_the_recording() {
        let o = outputs(Path::new("/m/a b.m4a"));
        assert_eq!(o.transcript, Path::new("/m/a b.m4a.transcription.txt"));
        assert_eq!(o.partial, Path::new("/m/a b.m4a.transcription.partial"));
        assert!(is_marker(&o.partial) && is_marker(&o.deferred) && !is_marker(&o.json));
    }

    #[test]
    fn long_names_are_shortened_with_a_hash() {
        let long = format!("{}.m4a", "word ".repeat(60));
        let base = output_base(Path::new(&long)).to_string_lossy().into_owned();
        let longest = ".transcription.translated.eng.srt".len() + ".partial".len();
        assert!(base.len() + longest <= NAME_MAX);
        assert_eq!(base.len() - base.rfind('~').unwrap_or(0), 9);
        let urdu = format!("{}.wav", "آواز ".repeat(40));
        assert!(output_base(Path::new(&urdu)).to_str().is_some());
    }
}
