//! The text-reading models: PaddleOCR's PP-OCRv6 small finder and reader (Apache-2.0) and the reader's letters, each
//! pinned by revision, size and SHA-256. A file already in place with the right size is kept; a download is written
//! beside it as `.partial`, checked, then moved in, so a broken or changed file is never used.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use sha2::Digest as _;

use crate::{Result, VisionError};

/// One pinned model file.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pinned {
    pub name: &'static str,
    pub size: u64,
    pub sha256: &'static str,
}

/// A model file and where it is published.
type Published = (Pinned, &'static str);

/// Finds the lines of text on a picture.
pub const FINDER: Published = (
    Pinned {
        name: "finder.onnx",
        size: 9_880_512,
        sha256: "d73e0058b7a8086bbd57f3d10b8bcd4ff95363f67e06e2762b5e814fe9c9410e",
    },
    "https://huggingface.co/PaddlePaddle/PP-OCRv6_small_det_onnx/resolve/28fe5895c24fd108c19eb3e8479f4ab385fbfc62/inference.onnx",
);

/// Reads a line.
pub const READER: Published = (
    Pinned {
        name: "reader.onnx",
        size: 21_159_378,
        sha256: "5435fd747c9e0efe15a96d0b378d5bd157e9492ed8fd80edf08f30d02fa24634",
    },
    "https://huggingface.co/PaddlePaddle/PP-OCRv6_small_rec_onnx/resolve/b8f84f0b80c529de40b4fbb3544b84fa7233a513/inference.onnx",
);

/// The letters the reader knows.
pub const LETTERS: Published = (
    Pinned {
        name: "reader.yml",
        size: 150_579,
        sha256: "ab078671bb49f06228eadccd34f1bb501e157f7a047095ffb943ba81512c77d1",
    },
    "https://huggingface.co/PaddlePaddle/PP-OCRv6_small_rec_onnx/resolve/b8f84f0b80c529de40b4fbb3544b84fa7233a513/inference.yml",
);

const ALL: [Published; 3] = [FINDER, READER, LETTERS];

/// Where the models live under a home.
pub fn dir_in(home: &Path) -> PathBuf {
    home.join("models").join("ocr")
}

/// Whether the models are in `dir` (with their pinned sizes).
pub fn present(dir: &Path) -> bool {
    ALL.iter().all(|(p, _)| here(dir, p))
}

fn here(dir: &Path, p: &Pinned) -> bool {
    dir.join(p.name)
        .metadata()
        .is_ok_and(|m| m.is_file() && m.len() == p.size)
}

/// The finder, the reader and its letters in `dir`, downloading any missing one when `download` is true.
pub fn ensure(dir: &Path, download: bool) -> Result<[PathBuf; 3]> {
    for (p, url) in ALL {
        if here(dir, &p) {
            continue;
        }
        if !download {
            return Err(VisionError(format!(
                "the text-reading model {} isn't downloaded yet, and downloads are turned off",
                p.name
            )));
        }
        fetch(url, &dir.join(p.name), &p)?;
    }
    Ok(ALL.map(|(p, _)| dir.join(p.name)))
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
    fn every_file_is_pinned_to_a_commit() {
        for (p, url) in ALL {
            let rev = url
                .split("/resolve/")
                .nth(1)
                .and_then(|r| r.split('/').next());
            assert!(rev.is_some_and(|r| r.len() == 40), "{}", p.name);
            assert_eq!(p.sha256.len(), 64);
        }
    }

    #[test]
    fn a_changed_file_is_refused() {
        assert!(check(FINDER.0.size, FINDER.0.sha256, &FINDER.0).is_ok());
        assert!(check(FINDER.0.size, &"0".repeat(64), &FINDER.0).is_err());
        assert!(check(1, FINDER.0.sha256, &FINDER.0).is_err());
    }

    #[test]
    fn nothing_downloads_when_turned_off() {
        let dir = std::env::temp_dir().join(format!("fusion_vision_off_{}", std::process::id()));
        let e = ensure(&dir, false).err().map(|e| e.0).unwrap_or_default();
        assert!(e.contains("downloads are turned off"), "{e}");
        assert!(!dir.exists());
    }
}
