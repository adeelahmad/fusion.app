//! The layout models: docling.rs's ONNX exports (release `models-v1` of github.com/docling-project/docling.rs),
//! each pinned by size and SHA-256 and downloaded on first use. A download is written beside its place as
//! `.partial`, checked, then moved in, so a broken or changed file is never used.
//!
//! | File | What | Licence |
//! |---|---|---|
//! | `layout_heron_int8.onnx` | docling's layout model (RT-DETRv2 "heron"), int8 | Apache-2.0 |
//! | `tableformer/*` | TableFormer (table structure): encoder, decoder with its KV cache, boxes | CDLA-Permissive-2.0 AND Apache-2.0 |
//! | `ocr_*` | PP-OCRv6 text detection and recognition, text-line orientation (scanned pages) | Apache-2.0 |
//!
//! They live in `<home>/models/docling` (`DOCLING_RS_MODELS_DIR`, set by the app before it starts any thread:
//! docling finds its models through it).

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use sha2::Digest as _;

/// Where the docling.rs project publishes its models (a release tag that only gains files; pinned below).
pub const BASE: &str = "https://github.com/docling-project/docling.rs/releases/download/models-v1";

/// The environment variable docling reads its models' folder from.
pub const DIR_VAR: &str = "DOCLING_RS_MODELS_DIR";

/// One pinned file: its place under the models folder, its name in the release, its size and SHA-256.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pinned {
    pub path: &'static str,
    pub asset: &'static str,
    pub size: u64,
    pub sha256: &'static str,
}

/// What each part needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    Layout,
    Tables,
    Ocr,
}

const fn pin(path: &'static str, asset: &'static str, size: u64, sha256: &'static str) -> Pinned {
    Pinned {
        path,
        asset,
        size,
        sha256,
    }
}

pub const LAYOUT: [Pinned; 1] = [pin(
    "layout_heron_int8.onnx",
    "layout_heron_int8.onnx",
    68_695_321,
    "387be1f67bd58ec7fc575c53966492890d91af0810866bb383af45a18cc66161",
)];

pub const TABLES: [Pinned; 5] = [
    pin(
        "tableformer/encoder_fp16.onnx",
        "encoder_fp16.onnx",
        54_040_666,
        "3fb23e039b635ad34ac8a8984d9521e6bb596bd8bac2be1ce16b02deb4fb52d8",
    ),
    pin(
        "tableformer/decoder_kv.onnx",
        "decoder_kv.onnx",
        350_250,
        "c87f0ff1c314179921c0332bbee6bb1207535643a132a4a9dc4905d3a3f573a5",
    ),
    pin(
        "tableformer/decoder_kv.onnx.data",
        "decoder_kv.onnx.data",
        115_580_928,
        "e71523a8b7603f983088b04c9d5cb4203be117e4a0e5950028ae46a9e98103eb",
    ),
    pin(
        "tableformer/bbox.onnx",
        "bbox.onnx",
        52_234,
        "a3cd88ae198bd8ae3338fbb89cf2f054474c964ae5001611727db7240eaf1125",
    ),
    pin(
        "tableformer/bbox.onnx.data",
        "bbox.onnx.data",
        39_618_560,
        "e936773730de30a2d10528f69e064fd9fd222259aa65078c421f3186b5b7e36a",
    ),
];

pub const OCR: [Pinned; 4] = [
    pin(
        "ocr_det.onnx",
        "ocr_det.onnx",
        9_929_594,
        "090f04abcd9d9a7498bc4ebf677e4cb9bdce1fe4197ddb7e529f1ef44e1ff94f",
    ),
    pin(
        "ocr_rec_v6.onnx",
        "ocr_rec_v6.onnx",
        21_234_383,
        "6f327246b50388f3c176ae304bd95767ea6dc0c9ae92153ef8cbe210b3c14884",
    ),
    pin(
        "ocr_rec_v6_dict.txt",
        "ocr_rec_v6_dict.txt",
        74_947,
        "b5f2bfe2bdd9448429e3e82b51c789775d9b42f2403d082b00662eb77e401c5d",
    ),
    pin(
        "ocr_textline_ori.onnx",
        "ocr_textline_ori.onnx",
        1_018_508,
        "54379ae5174d026780215fc748a7f31910dee36818e63d49e17dc598ecc82df7",
    ),
];

pub fn files(part: Part) -> &'static [Pinned] {
    match part {
        Part::Layout => &LAYOUT,
        Part::Tables => &TABLES,
        Part::Ocr => &OCR,
    }
}

/// Where the models live under a home.
pub fn dir_in(home: &Path) -> PathBuf {
    home.join("models").join("docling")
}

/// The folder docling reads them from in this process, when the app set it.
pub fn dir() -> Option<PathBuf> {
    std::env::var_os(DIR_VAR)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

fn here(dir: &Path, p: &Pinned) -> bool {
    dir.join(p.path)
        .metadata()
        .is_ok_and(|m| m.is_file() && m.len() == p.size)
}

/// Whether every file of `part` is in `dir`.
pub fn present(dir: &Path, part: Part) -> bool {
    files(part).iter().all(|p| here(dir, p))
}

/// The bytes still to download for `parts`.
pub fn missing_bytes(dir: &Path, parts: &[Part]) -> u64 {
    parts
        .iter()
        .flat_map(|p| files(*p).iter())
        .filter(|p| !here(dir, p))
        .map(|p| p.size)
        .sum()
}

/// Every file of `parts` in `dir`, downloading what's missing when `download` is true.
pub fn ensure(dir: &Path, parts: &[Part], download: bool) -> Result<(), String> {
    for part in parts {
        for p in files(*part) {
            if here(dir, p) {
                continue;
            }
            if !download {
                return Err(format!(
                    "the page layout model file {} isn't downloaded yet, and model downloads are turned off",
                    p.path
                ));
            }
            fetch(&format!("{BASE}/{}", p.asset), &dir.join(p.path), p)?;
        }
    }
    Ok(())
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

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Whether a download of `size` bytes with `sha256` is the pinned file.
pub fn check(size: u64, sha256: &str, pin: &Pinned) -> Result<(), String> {
    if size == pin.size && sha256 == pin.sha256 {
        Ok(())
    } else {
        Err(format!(
            "it isn't the file Fusion expects ({size} bytes, SHA-256 {sha256}; expected {} bytes, {}), so it wasn't used",
            pin.size, pin.sha256
        ))
    }
}

/// Whether a download may go to this place, or why not.
pub type MayFetch = fn(&Path) -> std::result::Result<(), String>;

/// Asked before a download, with where it goes: an error keeps it from starting. The app sets it to what's turned off
/// under Storage (ADR-213).
pub static ALLOWED: std::sync::OnceLock<MayFetch> = std::sync::OnceLock::new();

/// The file at `url` put at `dest` only once it matches `pin`.
pub fn fetch(url: &str, dest: &Path, pin: &Pinned) -> Result<(), String> {
    let failed = |e: &dyn std::fmt::Display| {
        format!("the page layout model couldn't be downloaded ({url}): {e}")
    };
    if let Some(ask) = ALLOWED.get() {
        ask(dest)?;
    }
    if let Some(d) = dest.parent() {
        std::fs::create_dir_all(d).map_err(|e| failed(&e))?;
    }
    let mut tmp = dest.as_os_str().to_owned();
    tmp.push(".partial");
    let tmp = PathBuf::from(tmp);
    let got = (|| -> Result<(), String> {
        let mut resp = agent()
            .get(url)
            .header("User-Agent", "fusion")
            .call()
            .map_err(|e| failed(&e))?;
        let mut body = resp.body_mut().with_config().limit(pin.size + 1).reader();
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
                return Err(failed(
                    &"the file is bigger than expected, so it wasn't used",
                ));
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
