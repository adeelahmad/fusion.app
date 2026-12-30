//! The files pytts keeps next to a recording, named as pytts/pipeline.py names them (`outputs`,
//! `output_base`), and `write_atomic`: what the catalogue code needs to rewrite them after an edit.

use std::path::{Path, PathBuf};

use sha1::{Digest, Sha1};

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

/// Bytes in a file name (macOS, Linux, Windows).
pub const NAME_MAX: usize = 255;

#[derive(Debug, Clone)]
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

#[cfg(unix)]
fn name_bytes(src: &Path) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt;
    src.file_name()
        .map(|n| n.as_bytes().to_vec())
        .unwrap_or_default()
}

#[cfg(not(unix))]
fn name_bytes(src: &Path) -> Vec<u8> {
    src.file_name()
        .map(|n| n.to_string_lossy().into_owned().into_bytes())
        .unwrap_or_default()
}

#[cfg(unix)]
fn os_name(bytes: Vec<u8>) -> std::ffi::OsString {
    use std::os::unix::ffi::OsStringExt;
    std::ffi::OsString::from_vec(bytes)
}

#[cfg(not(unix))]
fn os_name(bytes: Vec<u8>) -> std::ffi::OsString {
    String::from_utf8_lossy(&bytes).into_owned().into()
}

/// `raw.decode("utf-8", "ignore")`: the text, without what isn't UTF-8.
fn decode_ignore(mut raw: &[u8]) -> String {
    let mut out = String::new();
    loop {
        match std::str::from_utf8(raw) {
            Ok(t) => {
                out.push_str(t);
                return out;
            }
            Err(e) => {
                let (good, bad) = raw.split_at(e.valid_up_to());
                out.push_str(std::str::from_utf8(good).unwrap_or_default());
                match e.error_len() {
                    Some(n) => raw = &bad[n..],
                    None => return out,
                }
            }
        }
    }
}

/// What a recording's outputs are named from: its own name; shortened (with a hash of it, so it
/// stays its own) when the longest output name would pass the file system's limit.
pub fn output_base(src: &Path) -> Vec<u8> {
    let raw = name_bytes(src);
    let longest = SUFFIXES.iter().map(|(_, s)| s.len()).max().unwrap_or(0) + ".partial".len();
    if raw.len() + longest <= NAME_MAX {
        return raw;
    }
    let room = NAME_MAX - longest - 9; // "~" + 8 hex
    let head = decode_ignore(&raw[..room.min(raw.len())]);
    let head = head.trim_end_matches(pycompat::is_space);
    let hash = format!("{:x}", Sha1::digest(&raw));
    format!("{head}~{}", &hash[..8]).into_bytes()
}

pub fn outputs(src: &Path) -> Outputs {
    let base = output_base(src);
    let with = |suffix: &str| {
        let mut name = base.clone();
        name.extend_from_slice(suffix.as_bytes());
        src.with_file_name(os_name(name))
    };
    let p = |key: &str| {
        let suffix = SUFFIXES
            .iter()
            .find(|(k, _)| *k == key)
            .map_or("", |(_, s)| s);
        with(suffix)
    };
    Outputs {
        transcript: p("transcript"),
        translation: p("translation"),
        skipped: p("skipped"),
        srt: p("srt"),
        translation_srt: p("translation_srt"),
        deferred: p("deferred"),
        dialog: p("dialog"),
        json: p("json"),
        restored: p("restored"),
        partial: p("partial"),
    }
}

/// Writes the text next to the file first (`<name>.partial`), then puts it in place.
pub fn write_atomic(path: &Path, text: &str) -> std::io::Result<()> {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".partial");
    let tmp = path.with_file_name(name);
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path)
}

/// [`write_atomic`] for what Fusion keeps for itself about the person, in its home: locked when the library is. Read it
/// back through `fusion_crypt::door`.
pub fn write_kept(path: &Path, text: &str) -> std::io::Result<()> {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".partial");
    let tmp = path.with_file_name(name);
    fusion_crypt::door::put(&tmp, text)?;
    std::fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_next_to_the_recording() {
        let o = outputs(Path::new("/x/talk.mp3"));
        assert_eq!(o.transcript, Path::new("/x/talk.mp3.transcription.txt"));
        assert_eq!(o.json, Path::new("/x/talk.mp3.transcription.json"));
        // python3.11: pytts.pipeline.output_base(Path("é" * 120 + ".mp3"))
        let long = format!("{}.mp3", "é".repeat(120));
        let base = String::from_utf8(output_base(Path::new(&long))).unwrap();
        assert_eq!(base, format!("{}~fb27b3c9", "é".repeat(102)));
    }
}
