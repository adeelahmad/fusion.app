//! Model files from the Hugging Face Hub, downloaded on first use into the cache folder the caller
//! gives, at a pinned revision, checked against their known size and SHA-256 before they're kept.
//!
//! The files land where huggingface_hub puts them (`models--<owner>--<name>/snapshots/<revision>/
//! <path>`), so a cache the Python already filled (its snapshot entries are links to blobs) is used as
//! it is. Downloads go through ureq with the machine's own certificate store, as rust/ml's do, so they
//! work behind company proxies that inspect TLS.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};

use crate::{Error, Result};

/// One file of a model repository, pinned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HubFile {
    pub repo: &'static str,
    pub revision: &'static str,
    pub path: &'static str,
    pub size: u64,
    pub sha256: &'static str,
}

impl HubFile {
    /// Where the file is kept under `cache`.
    pub fn local_path(&self, cache: &Path) -> PathBuf {
        let mut dest = cache
            .join(format!("models--{}", self.repo.replace('/', "--")))
            .join("snapshots")
            .join(self.revision);
        for part in self.path.split('/') {
            dest.push(part);
        }
        dest
    }

    fn url(&self) -> String {
        format!(
            "https://huggingface.co/{}/resolve/{}/{}",
            self.repo, self.revision, self.path
        )
    }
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

/// Whether this open file is still the one at `path`: another download may have moved or removed it.
#[cfg(unix)]
fn still_at(file: &std::fs::File, path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt as _;
    match (file.metadata(), path.metadata()) {
        (Ok(a), Ok(b)) => (a.dev(), a.ino()) == (b.dev(), b.ino()),
        _ => false,
    }
}

/// (Where files have no such number, one that's gone is all that can be seen.)
#[cfg(not(unix))]
fn still_at(_: &std::fs::File, path: &Path) -> bool {
    path.exists()
}

/// Whether a download may go to this place, or why not.
pub type MayFetch = fn(&Path) -> std::result::Result<(), String>;

/// Asked before a download, with where it goes: an error keeps it from starting. The app sets it to what's turned off
/// under Storage (ADR-213).
pub static ALLOWED: std::sync::OnceLock<MayFetch> = std::sync::OnceLock::new();

/// The file's path under `cache`, downloaded first if it isn't there yet (or is the wrong size). A line
/// goes to `log` when a download starts, and every 5 s while a large one runs.
pub fn hub_file(cache: &Path, file: &HubFile, log: &dyn Fn(&str)) -> Result<PathBuf> {
    let dest = file.local_path(cache);
    if dest
        .metadata()
        .is_ok_and(|m| m.is_file() && m.len() == file.size)
    {
        return Ok(dest);
    }
    if let Some(ask) = ALLOWED.get() {
        ask(&dest).map_err(Error)?;
    }
    let url = file.url();
    let failed = |e: &dyn std::fmt::Display| Error(format!("download failed: {url}: {e}"));
    let dir = dest
        .parent()
        .ok_or_else(|| failed(&"no folder to put it in"))?;
    std::fs::create_dir_all(dir).map_err(|e| failed(&e))?;
    let name = dest
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tmp = dest.with_file_name(format!("{name}.partial"));
    // two that want the same file at once, in one Fusion or two, wait for one download
    // (a disk that can't lock, some network ones, downloads as before)
    let mut out = loop {
        let out = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(&tmp)
            .map_err(|e| failed(&e))?;
        let _ = out.lock();
        let ours = still_at(&out, &tmp);
        if dest
            .metadata()
            .is_ok_and(|m| m.is_file() && m.len() == file.size)
        {
            // another one brought it while this one waited; the empty file this one opened goes, unless it's another's
            if cfg!(unix) && ours && out.metadata().is_ok_and(|m| m.len() == 0) {
                let _ = std::fs::remove_file(&tmp);
            }
            let _ = out.unlock();
            return Ok(dest);
        }
        // moved or removed while this one waited: what's written to it would be found by nobody
        if ours {
            break out;
        }
    };
    log(&format!(
        "Downloading {} ({}) from {}",
        file.path,
        megabytes(file.size),
        file.repo
    ));
    let got = (|| -> Result<()> {
        let mut resp = agent()
            .get(&url)
            .header("User-Agent", "pytts")
            .call()
            .map_err(|e| failed(&e))?;
        let mut body = resp.body_mut().with_config().limit(file.size + 1).reader();
        out.set_len(0).map_err(|e| failed(&e))?;
        let mut hash = Sha256::new();
        let (mut done, mut last) = (0u64, Instant::now());
        let mut buf = vec![0u8; 1 << 20];
        loop {
            let n = body.read(&mut buf).map_err(|e| failed(&e))?;
            if n == 0 {
                break;
            }
            hash.update(&buf[..n]);
            out.write_all(&buf[..n]).map_err(|e| failed(&e))?;
            done += n as u64;
            if file.size > 20 << 20 && last.elapsed() > Duration::from_secs(5) {
                last = Instant::now();
                log(&format!(
                    "  {name}: {} of {}",
                    megabytes(done),
                    megabytes(file.size)
                ));
            }
        }
        out.sync_all().map_err(|e| failed(&e))?;
        let digest: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
        if done != file.size || digest != file.sha256 {
            return Err(failed(&format!(
                "it came back as {done} bytes with SHA-256 {digest}, not {} bytes with {}",
                file.size, file.sha256
            )));
        }
        Ok(())
    })();
    if let Err(e) = got {
        // emptied, not removed: one that waits has this file open, and would write one nobody could find
        let _ = out.set_len(0);
        return Err(e);
    }
    // put in place before the lock goes, so one that waits finds it there
    let moved = std::fs::rename(&tmp, &dest);
    let _ = out.unlock();
    // (once more unlocked, for a system that won't move a locked file)
    moved
        .or_else(|_| std::fs::rename(&tmp, &dest))
        .map_err(|e| failed(&e))?;
    Ok(dest)
}

fn megabytes(bytes: u64) -> String {
    format!("{:.1} MB", bytes as f64 / 1e6)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: HubFile = HubFile {
        repo: "owner/name",
        revision: "abc",
        path: "sub/model.bin",
        size: 4,
        sha256: "",
    };

    #[test]
    fn the_layout_is_huggingface_hubs() {
        let p = FILE.local_path(Path::new("/c"));
        assert_eq!(
            p,
            Path::new("/c/models--owner--name/snapshots/abc/sub/model.bin")
        );
        assert_eq!(
            FILE.url(),
            "https://huggingface.co/owner/name/resolve/abc/sub/model.bin"
        );
    }

    #[test]
    fn a_file_already_there_is_kept() {
        let dir = std::env::temp_dir().join(format!("pytts_candle_fetch_{}", std::process::id()));
        let dest = FILE.local_path(&dir);
        let made = dest.parent().map(std::fs::create_dir_all);
        assert!(matches!(made, Some(Ok(()))));
        assert!(std::fs::write(&dest, b"abcd").is_ok());
        assert_eq!(hub_file(&dir, &FILE, &|_| {}).ok(), Some(dest));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
