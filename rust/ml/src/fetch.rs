//! provision.py's `fetch` and voice.py's `hf_file`: a model file downloaded once, atomically, with the
//! machine's own certificate store (so it works behind company proxies that inspect TLS, as Python's
//! urllib does with the system's certificates).

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::{MlError, Result};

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

/// `fetch(url, dest, log)`: the file at `url` written to `dest` through `<dest>.partial`, with a line
/// to `log` every 5 s for files over 20 MB.
pub fn fetch(url: &str, dest: &Path, log: &dyn Fn(&str)) -> Result<PathBuf> {
    fetch_checked(url, dest, None, log)
}

/// `fetch`, and when `pin` gives a size and SHA-256 the download must match both before it's put in
/// place (a mismatch is refused and nothing is kept).
pub fn fetch_checked(
    url: &str,
    dest: &Path,
    pin: Option<(u64, &str)>,
    log: &dyn Fn(&str),
) -> Result<PathBuf> {
    fetch_from(url, None, dest, pin, log)
}

/// Only a part of the file at `url`, from byte `start` on, as long as `pin` says and with its SHA-256.
pub fn fetch_part(
    url: &str,
    start: u64,
    dest: &Path,
    pin: (u64, &str),
    log: &dyn Fn(&str),
) -> Result<PathBuf> {
    fetch_from(url, Some(start), dest, Some(pin), log)
}

fn fetch_from(
    url: &str,
    start: Option<u64>,
    dest: &Path,
    pin: Option<(u64, &str)>,
    log: &dyn Fn(&str),
) -> Result<PathBuf> {
    use sha2::Digest as _;
    let failed = |e: &dyn std::fmt::Display| MlError(format!("download failed: {url}: {e}"));
    if let Some(dir) = dest.parent() {
        std::fs::create_dir_all(dir).map_err(|e| failed(&e))?;
    }
    let name = dest
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tmp = dest.with_file_name(format!("{name}.partial"));
    let got = (|| -> Result<()> {
        let mut ask = agent().get(url).header("User-Agent", "pytts");
        if let (Some(start), Some((long, _))) = (start, pin) {
            let end = (start + long).saturating_sub(1);
            ask = ask.header("Range", format!("bytes={start}-{end}"));
        }
        let mut resp = ask.call().map_err(|e| failed(&e))?;
        if start.is_some() && resp.status().as_u16() != 206 {
            return Err(failed(&"the server doesn't send parts of files"));
        }
        let total: u64 = resp
            .headers()
            .get("content-length")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        let mut body = resp.body_mut().as_reader();
        let mut file = std::fs::File::create(&tmp).map_err(|e| failed(&e))?;
        let (mut done, mut last) = (0u64, Instant::now());
        let mut hash = sha2::Sha256::new();
        let mut buf = vec![0u8; 1 << 20];
        loop {
            let n = body.read(&mut buf).map_err(|e| failed(&e))?;
            if n == 0 {
                break;
            }
            if pin.is_some() {
                hash.update(&buf[..n]);
            }
            file.write_all(&buf[..n]).map_err(|e| failed(&e))?;
            done += n as u64;
            if total > 20 << 20 && last.elapsed() > Duration::from_secs(5) {
                last = Instant::now();
                log(&format!("  {name}: {} / {} MB", done >> 20, total >> 20));
            }
        }
        file.sync_all().map_err(|e| failed(&e))?;
        if let Some((size, sha256)) = pin {
            let sum: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
            if done != size || sum != sha256 {
                return Err(failed(&format!(
                    "got {done} bytes with SHA-256 {sum}, expected {size} bytes with {sha256}; not used"
                )));
            }
        }
        Ok(())
    })();
    if let Err(e) = got {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    std::fs::rename(&tmp, dest).map_err(|e| failed(&e))?;
    Ok(dest.to_path_buf())
}

/// A file of a Hugging Face model repo (`resolve/main`), kept in `dest` once it's there and at least
/// `min_bytes` long.
pub fn hf_file(
    repo: &str,
    name: &str,
    dest: &Path,
    min_bytes: u64,
    log: &dyn Fn(&str),
) -> Result<PathBuf> {
    hf_file_at(repo, "main", name, dest, min_bytes, log)
}

/// The commit a Hugging Face model repo's main branch is at (the snapshot folder of its cache).
pub fn hf_commit(repo: &str) -> Result<String> {
    let url = format!("https://huggingface.co/api/models/{repo}/revision/main");
    let failed = |e: &dyn std::fmt::Display| MlError(format!("{url}: {e}"));
    let mut resp = agent()
        .get(&url)
        .header("User-Agent", "pytts")
        .call()
        .map_err(|e| failed(&e))?;
    let text = resp.body_mut().read_to_string().map_err(|e| failed(&e))?;
    let v: serde_json::Value = serde_json::from_str(&text).map_err(|e| failed(&e))?;
    v.get("sha")
        .and_then(serde_json::Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .ok_or_else(|| failed(&"no commit in the answer"))
}

/// A file of a Hugging Face model repo at `revision` (a branch or a commit), kept in `dest` once it's
/// there and at least `min_bytes` long.
pub fn hf_file_at(
    repo: &str,
    revision: &str,
    name: &str,
    dest: &Path,
    min_bytes: u64,
    log: &dyn Fn(&str),
) -> Result<PathBuf> {
    if dest
        .metadata()
        .is_ok_and(|m| m.is_file() && m.len() >= min_bytes)
    {
        return Ok(dest.to_path_buf());
    }
    let quoted: String = name
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect();
    fetch(
        &format!("https://huggingface.co/{repo}/resolve/{revision}/{quoted}"),
        dest,
        log,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_already_there_is_kept() {
        let dir = std::env::temp_dir().join(format!("pytts_fetch_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let f = dir.join("m.onnx");
        let _ = std::fs::write(&f, vec![1u8; 2000]);
        let got = hf_file("x/y", "m.onnx", &f, 1000, &|_| {});
        assert_eq!(got.ok(), Some(f.clone()));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
