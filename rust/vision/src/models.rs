//! The OCR models: the two ONNX files the ocrs project publishes for its current engine (`ocrs-models` on S3,
//! last changed 13 Sep 2026), each pinned by size and SHA-256. A file already in place with the right size is kept; a download is written beside it as `.partial`,
//! checked, then moved in, so a broken or changed file is never used.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use sha2::Digest as _;

use crate::{Result, VisionError};

/// Where the ocrs project publishes its models.
pub const BASE: &str = "https://ocrs-models.s3-accelerate.amazonaws.com";

/// One pinned model file.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pinned {
    pub name: &'static str,
    pub size: u64,
    pub sha256: &'static str,
}

/// Finds the words on a picture.
pub const DETECTION: Pinned = Pinned {
    name: "text-detection.onnx",
    size: 2_499_479,
    sha256: "a917b23dbd9524b465df7e922641b3ff2981623df4ded5a0234004ef2fee7cfe",
};

/// Reads a line of words.
pub const RECOGNITION: Pinned = Pinned {
    name: "text-recognition.onnx",
    size: 9_713_177,
    sha256: "86c145c2edb96c8caed5b1ebb8f44d706408922211451c309c625157dd6061c5",
};

/// Where the models live under a home.
pub fn dir_in(home: &Path) -> PathBuf {
    home.join("models").join("ocrs")
}

/// The URL of a pinned file.
pub fn url(p: &Pinned) -> String {
    format!("{BASE}/{}", p.name)
}

/// Whether both models are in `dir` (with their pinned sizes).
pub fn present(dir: &Path) -> bool {
    [DETECTION, RECOGNITION].iter().all(|p| here(dir, p))
}

fn here(dir: &Path, p: &Pinned) -> bool {
    dir.join(p.name)
        .metadata()
        .is_ok_and(|m| m.is_file() && m.len() == p.size)
}

/// Both models in `dir`, downloading any missing one when `download` is true. Returns (detection, recognition).
pub fn ensure(dir: &Path, download: bool) -> Result<(PathBuf, PathBuf)> {
    for p in [DETECTION, RECOGNITION] {
        if here(dir, &p) {
            continue;
        }
        if !download {
            return Err(VisionError(format!(
                "the text-reading model {} isn't downloaded yet, and downloads are turned off",
                p.name
            )));
        }
        fetch(&url(&p), &dir.join(p.name), &p)?;
    }
    Ok((dir.join(DETECTION.name), dir.join(RECOGNITION.name)))
}

fn agent() -> ureq::Agent {
    let tls = ureq::tls::TlsConfig::builder()
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .build();
    ureq::Agent::config_builder()
        .tls_config(tls)
        .timeout_connect(Some(Duration::from_secs(30)))
        .timeout_recv_response(Some(Duration::from_secs(120)))
        .build()
        .into()
}

/// Whether a download may go to this place, or why not.
pub type MayFetch = fn(&Path) -> std::result::Result<(), String>;

/// Asked before a download, with where it goes: an error keeps it from starting. The app sets it to what's turned off
/// under Storage (ADR-213).
pub static ALLOWED: std::sync::OnceLock<MayFetch> = std::sync::OnceLock::new();

/// The file at `url` put at `dest` only once it matches `pin`.
pub fn fetch(url: &str, dest: &Path, pin: &Pinned) -> Result<()> {
    let failed = |e: &dyn std::fmt::Display| {
        VisionError(format!(
            "the text-reading model couldn't be downloaded ({url}): {e}"
        ))
    };
    if let Some(ask) = ALLOWED.get() {
        ask(dest).map_err(VisionError)?;
    }
    if let Some(d) = dest.parent() {
        std::fs::create_dir_all(d).map_err(|e| failed(&e))?;
    }
    let tmp = dest.with_extension("onnx.partial");
    let got = (|| -> Result<()> {
        let mut resp = agent()
            .get(url)
            .header("User-Agent", "fusion")
            .call()
            .map_err(|e| failed(&e))?;
        let mut body = resp.body_mut().as_reader();
        let mut file = std::fs::File::create(&tmp).map_err(|e| failed(&e))?;
        let mut hash = sha2::Sha256::new();
        let mut buf = vec![0u8; 1 << 16];
        let mut done = 0u64;
        loop {
            let n = body.read(&mut buf).map_err(|e| failed(&e))?;
            if n == 0 {
                break;
            }
            done += n as u64;
            if done > pin.size {
                return Err(failed(&"the file is bigger than expected; not used"));
            }
            hash.update(&buf[..n]);
            file.write_all(&buf[..n]).map_err(|e| failed(&e))?;
        }
        file.sync_all().map_err(|e| failed(&e))?;
        check(done, &hex(&hash.finalize()), pin).map_err(|e| failed(&e))
    })();
    if let Err(e) = got {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    std::fs::rename(&tmp, dest).map_err(|e| failed(&e))
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Whether a download of `size` bytes with `sha256` is the pinned file.
pub fn check(size: u64, sha256: &str, pin: &Pinned) -> std::result::Result<(), String> {
    if size == pin.size && sha256 == pin.sha256 {
        Ok(())
    } else {
        Err(format!(
            "got {size} bytes with SHA-256 {sha256}, expected {} bytes with {}; not used",
            pin.size, pin.sha256
        ))
    }
}

/// The SHA-256 of a file (hex).
pub fn sha256_of(path: &Path) -> Result<String> {
    let mut f =
        std::fs::File::open(path).map_err(|e| VisionError(format!("{}: {e}", path.display())))?;
    let mut hash = sha2::Sha256::new();
    std::io::copy(&mut f, &mut hash)
        .map_err(|e| VisionError(format!("{}: {e}", path.display())))?;
    Ok(hex(&hash.finalize()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_name_the_pinned_commit() {
        assert_eq!(
            url(&DETECTION),
            "https://ocrs-models.s3-accelerate.amazonaws.com/text-detection.onnx"
        );
    }

    #[test]
    fn a_changed_file_is_refused() {
        assert!(check(DETECTION.size, DETECTION.sha256, &DETECTION).is_ok());
        assert!(check(DETECTION.size, &"0".repeat(64), &DETECTION).is_err());
        assert!(check(1, DETECTION.sha256, &DETECTION).is_err());
    }

    #[test]
    fn nothing_downloads_when_turned_off() {
        let dir = std::env::temp_dir().join(format!("fusion_vision_off_{}", std::process::id()));
        let e = ensure(&dir, false).err().map(|e| e.0).unwrap_or_default();
        assert!(e.contains("downloads are turned off"), "{e}");
        assert!(!dir.exists());
    }
}
