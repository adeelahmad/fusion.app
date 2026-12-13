//! Audio helpers (audio.py): MacWhisper `.whisper` archives' audio taken out for ffmpeg.

use std::path::{Path, PathBuf};

use fusion_config::{PyError, Result};

pub const WHISPER_AUDIO_MEMBER: &str = "originalAudio";

fn runtime(m: String) -> PyError {
    PyError::new("RuntimeError", m)
}

/// `extract_whisper_audio(archive, dest_dir)`: a `.whisper` file is a zip of originalAudio (no
/// extension), metadata.json (originalMediaExtension) and version; the audio goes into dest_dir.
/// The archive is only read.
pub fn extract_whisper_audio(archive: &Path, dest_dir: &Path) -> Result<PathBuf> {
    let file = std::fs::File::open(archive)
        .map_err(|e| fusion_config::path::os_error(&e, &archive.to_string_lossy()))?;
    let mut z = zip::ZipArchive::new(file)
        .map_err(|_| runtime("not a valid .whisper (zip) file: File is not a zip file".into()))?;
    let names: Vec<String> = z
        .file_names()
        .filter_map(|n| n.ok().map(std::borrow::Cow::into_owned))
        .collect();
    let named = |n: &str| fusion_config::path::PurePath::new(n).name() == WHISPER_AUDIO_MEMBER;
    let Some(member) = names.iter().find(|n| named(n)).cloned() else {
        let first: Vec<String> = names
            .iter()
            .take(5)
            .map(|n| pycompat::str_repr(n))
            .collect();
        return Err(runtime(format!(
            ".whisper archive has no {WHISPER_AUDIO_MEMBER} (members: [{}])",
            first.join(", ")
        )));
    };
    let mut ext = String::new();
    if names.iter().any(|n| n == "metadata.json") {
        let mut raw = Vec::new();
        if let Ok(mut f) = z.by_name("metadata.json") {
            let _ = std::io::Read::read_to_end(&mut f, &mut raw);
        }
        let text = String::from_utf8_lossy(&raw);
        let text = if text.is_empty() { "{}".into() } else { text };
        let meta = pycompat::json_loads(&text).map_err(|e| PyError::new("JSONDecodeError", e))?;
        let given = crate::py::get_attr(&meta, "originalMediaExtension")?;
        ext = crate::py::str_or_empty(given)
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .collect();
    }
    let out = dest_dir.join(if ext.is_empty() {
        WHISPER_AUDIO_MEMBER.to_string()
    } else {
        format!("{WHISPER_AUDIO_MEMBER}.{ext}")
    });
    let mut fin = z
        .by_name(&member)
        .map_err(|e| runtime(format!("not a valid .whisper (zip) file: {e}")))?;
    let mut fout = std::fs::File::create(&out)
        .map_err(|e| fusion_config::path::os_error(&e, &out.to_string_lossy()))?;
    std::io::copy(&mut fin, &mut fout)
        .map_err(|e| fusion_config::path::os_error(&e, &out.to_string_lossy()))?;
    Ok(out)
}
