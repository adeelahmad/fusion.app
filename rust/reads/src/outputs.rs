//! pipeline.py's names for what a run leaves next to a recording: its transcript, translation,
//! subtitles and markers, named from the recording's own name (shortened with a hash when the
//! longest would pass the file system's limit).

use std::path::{Path, PathBuf};

use sha1::{Digest, Sha1};

/// `SUFFIXES`, in their order.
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
/// `OUTPUT_SUFFIXES`.
pub const OUTPUT_SUFFIXES: [&str; 10] = [
    ".transcription.txt",
    ".transcription.translated.eng.txt",
    ".transcription.skipped",
    ".transcription.srt",
    ".transcription.translated.eng.srt",
    ".transcription.deferred",
    ".transcription.dialog.txt",
    ".transcription.json",
    ".restored.flac",
    ".transcription.partial",
];
/// `OWN_DIRS`: pytts extract writes <file>.speakers/: never media to transcribe.
pub const OWN_DIRS: [&str; 1] = [".speakers"];
pub const NAME_MAX: usize = 255;

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// `output_base(src)`.
pub fn output_base(src: &Path) -> String {
    let name = src
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let raw = name.as_bytes();
    let longest = SUFFIXES.iter().map(|(_, s)| s.len()).max().unwrap_or(0) + ".partial".len();
    if raw.len() + longest <= NAME_MAX {
        return name;
    }
    let room = NAME_MAX - longest - 9; // "~" + 8 hex
    let head = String::from_utf8_lossy(&raw[..room.min(raw.len())]).replace('\u{fffd}', "");
    let head = head.trim_end_matches(pycompat::is_space);
    format!("{head}~{}", &hex(&Sha1::digest(raw))[..8])
}

/// `outputs(src)`: each output's path, by name.
pub fn outputs(src: &Path) -> Vec<(&'static str, PathBuf)> {
    let base = output_base(src);
    SUFFIXES
        .iter()
        .map(|(k, s)| (*k, src.with_file_name(format!("{base}{s}"))))
        .collect()
}

pub fn output(src: &Path, kind: &str) -> PathBuf {
    outputs(src)
        .into_iter()
        .find(|(k, _)| *k == kind)
        .map(|(_, p)| p)
        .unwrap_or_default()
}

/// `size(path)`: 0 when it can't be read.
pub fn size(path: &Path) -> u64 {
    std::fs::metadata(path).map(|m| m.len()).unwrap_or(0)
}
