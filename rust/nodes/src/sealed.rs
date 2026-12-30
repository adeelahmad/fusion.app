//! What waits on a machine for another one (ADR-156): a task's sound and its answer, locked (fusion-crypt) with a key
//! of this machine's own. A file that comes in pieces is a folder with one locked file for each piece of 1 MiB, put
//! in place whole: so one half received is carried on where it stopped, also after a crash. Its size and SHA-256 are
//! in the task's own locked record, so a piece missing, changed or swapped is noticed.

use std::io::{Error, Read, Result, Write};
use std::path::{Path, PathBuf};

use fusion_crypt::Key;
use sha2::{Digest, Sha256};

/// The key's file in the home, kept in the system's secret store where there is one (`fusion_config::vault`).
pub const KEY_FILE: &str = "node-task-key.json";
pub const PIECE: u64 = 1024 * 1024;

fn read_key(b: &[u8]) -> Result<Key> {
    let v: serde_json::Value =
        serde_json::from_slice(b).map_err(|e| Error::other(format!("{KEY_FILE}: {e}")))?;
    let hex = v.get("key").and_then(|k| k.as_str()).unwrap_or("");
    crate::peer::from_hex(hex)
        .ok()
        .and_then(|b| <[u8; 32]>::try_from(b).ok())
        .map(|raw| Key::new(&raw))
        .ok_or_else(|| Error::other(format!("{KEY_FILE} holds no key")))
}

/// This home's key for them, made the first time.
pub fn key(home: &Path) -> Result<Key> {
    use fusion_config::vault;
    if let Some(b) = vault::read(home, KEY_FILE)? {
        return read_key(&b);
    }
    let mut k = [0u8; 32];
    getrandom::fill(&mut k).map_err(|e| Error::other(e.to_string()))?;
    let text = serde_json::json!({"key": crate::peer::hex(&k),
        "note": "Locks the work this computer keeps for your other computers."})
    .to_string();
    if let Some(kept) = vault::create(home, KEY_FILE, text.as_bytes())? {
        return read_key(&kept);
    }
    vault::write_disk(&home.join(KEY_FILE), text.as_bytes(), true)?;
    read_key(&std::fs::read(home.join(KEY_FILE))?)
}

/// A small thing, locked, put in place at once: a crash or a full disk leaves the old one or the new one.
pub fn write(key: &Key, path: &Path, data: &[u8]) -> Result<()> {
    let tmp = path.with_extension("tmp");
    let done = std::fs::File::create(&tmp)
        .and_then(|f| {
            let mut w = fusion_crypt::Writer::new(f, key)?;
            w.write_all(data)?;
            w.finish()?.sync_all()
        })
        .and_then(|()| std::fs::rename(&tmp, path));
    if done.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    done
}

pub fn read(key: &Key, path: &Path) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    fusion_crypt::Opened::new(std::fs::File::open(path)?, key)?.read_to_end(&mut out)?;
    Ok(out)
}

fn piece(dir: &Path, n: u64) -> PathBuf {
    dir.join(format!("{n:06}"))
}

/// How much of a file is here: its pieces from the first on, up to the first one missing.
pub fn held(dir: &Path) -> u64 {
    let mut out = 0;
    for n in 0.. {
        let len = std::fs::metadata(piece(dir, n))
            .ok()
            .and_then(|m| fusion_crypt::contents_len(m.len()))
            .unwrap_or(0);
        out += len;
        if len < PIECE {
            break;
        }
    }
    out
}

/// Keeps the piece that starts at `offset`.
pub fn put(key: &Key, dir: &Path, offset: u64, data: &[u8]) -> Result<()> {
    if !offset.is_multiple_of(PIECE) || data.len() as u64 > PIECE {
        return Err(Error::other("a piece out of place"));
    }
    std::fs::create_dir_all(dir)?;
    write(key, &piece(dir, offset / PIECE), data)
}

/// Opens a file of `size` bytes, piece by piece, into `out`. Its SHA-256.
pub fn open(key: &Key, dir: &Path, size: u64, out: &mut dyn Write) -> Result<String> {
    let mut sha = Sha256::new();
    let mut got = 0;
    for n in 0..size.div_ceil(PIECE) {
        let b = read(key, &piece(dir, n))?;
        sha.update(&b);
        got += b.len() as u64;
        out.write_all(&b)?;
    }
    if got != size {
        return Err(Error::other(format!("{got} of {size} bytes are here")));
    }
    Ok(crate::peer::hex(&sha.finalize()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("fusion-sealed-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn a_file_half_received_is_carried_on_and_opens_whole() {
        let d = dir("file");
        let k = key(&d).unwrap();
        let data: Vec<u8> = (0..PIECE * 2 + 1234).map(|i| (i * 7 % 251) as u8).collect();
        let (one, two) = (PIECE as usize, 2 * PIECE as usize);
        let p = d.join("file-0");
        assert_eq!(held(&p), 0);
        put(&k, &p, 0, &data[..one]).unwrap();
        // the computer lost its power in the middle of the next piece
        std::fs::write(p.join("000001.tmp"), b"RCLONE").unwrap();
        assert_eq!(held(&p), PIECE);
        // the same key after a restart
        let k = key(&d).unwrap();
        put(&k, &p, PIECE, &data[one..two]).unwrap();
        put(&k, &p, PIECE * 2, &data[two..]).unwrap();
        assert_eq!(held(&p), data.len() as u64);
        let mut out = Vec::new();
        let sha = open(&k, &p, data.len() as u64, &mut out).unwrap();
        assert_eq!(out, data);
        assert_eq!(sha, crate::peer::hex(&Sha256::digest(&data)));
        // nothing of it can be read on the disk
        let raw = std::fs::read(p.join("000000")).unwrap();
        assert!(!raw.windows(64).any(|w| w == &data[100..164]));
        // another key, a missing end, a piece out of place
        assert!(open(&Key::new(&[1; 32]), &p, data.len() as u64, &mut Vec::new()).is_err());
        assert!(open(&k, &p, data.len() as u64 + 1, &mut Vec::new()).is_err());
        assert!(put(&k, &p, 5, b"z").is_err());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_small_thing_is_replaced_whole() {
        let d = dir("small");
        let k = key(&d).unwrap();
        let p = d.join("task");
        for t in ["", "{}", "{\"a\": 1}"] {
            write(&k, &p, t.as_bytes()).unwrap();
            assert_eq!(read(&k, &p).unwrap(), t.as_bytes());
        }
        std::fs::remove_dir_all(&d).unwrap();
    }
}
