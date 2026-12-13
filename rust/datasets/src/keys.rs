//! The pseudonyms' key and recipe (ADR-030; a one-way door: a dataset's pseudonyms must stay the same from one
//! version to the next).
//!
//! - The **install key**: 32 random bytes, kept as 64 hex characters in `<home>/datasets.key` (owner-only), made the
//!   first time a dataset is masked. It is never written into a flow, a dataset row, an export, an event or a log;
//!   only [`DatasetKey`]s derived from it leave this module, and only as HMAC outputs.
//! - A **dataset's key**: `HMAC-SHA256(install key, "fusion-datasets/v1/dataset|" + dataset slug)`. A dataset's slug
//!   never changes, so the same name gets the same pseudonym in every version of a dataset; other datasets, and other
//!   installs (other install keys), get other ones.
//! - A **pseudonym**: `[<TYPE>_<6 hex>]`, the hex the first six of `HMAC-SHA256(dataset key, "<type>|<normalized
//!   value>")` (the type in lower case: `person`, `place`, `org`, `email`, `phone`, or a rule's own word; the value as
//!   [`crate::mask`] normalizes it: a graph entity's key, so its other names get its pseudonym, an e-mail address in
//!   lower case, a phone number's digits with its country code).

use std::io::Write;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

/// The install key's file name, in Fusion's home.
pub const FILE: &str = "datasets.key";

/// HMAC-SHA256 (RFC 2104).
pub fn hmac_sha256(key: &[u8], message: &[u8]) -> [u8; 32] {
    const BLOCK: usize = 64;
    let mut k = [0u8; BLOCK];
    if key.len() > BLOCK {
        k[..32].copy_from_slice(&Sha256::digest(key));
    } else {
        k[..key.len()].copy_from_slice(key);
    }
    let mut inner = Sha256::new();
    inner.update(k.map(|b| b ^ 0x36));
    inner.update(message);
    let inner = inner.finalize();
    let mut outer = Sha256::new();
    outer.update(k.map(|b| b ^ 0x5c));
    outer.update(inner);
    outer.finalize().into()
}

pub fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push(DIGITS[(b >> 4) as usize] as char);
        s.push(DIGITS[(b & 15) as usize] as char);
    }
    s
}

fn unhex(text: &str) -> Option<Vec<u8>> {
    let t = text.trim();
    if !t.len().is_multiple_of(2) {
        return None;
    }
    (0..t.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(t.get(i..i + 2)?, 16).ok())
        .collect()
}

/// The install's key (never shown, logged or stored anywhere but its file).
pub struct InstallKey([u8; 32]);

impl std::fmt::Debug for InstallKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("InstallKey(..)")
    }
}

impl InstallKey {
    /// A key of these bytes (tests).
    pub fn from_bytes(bytes: [u8; 32]) -> InstallKey {
        InstallKey(bytes)
    }

    /// The key of a dataset.
    pub fn dataset(&self, slug: &str) -> DatasetKey {
        DatasetKey(hmac_sha256(
            &self.0,
            format!("fusion-datasets/v1/dataset|{slug}").as_bytes(),
        ))
    }
}

/// A dataset's pseudonym key.
#[derive(Clone)]
pub struct DatasetKey([u8; 32]);

impl std::fmt::Debug for DatasetKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("DatasetKey(..)")
    }
}

impl DatasetKey {
    /// `[<TYPE>_<6 hex>]` for a value of `kind` (already normalized).
    pub fn pseudonym(&self, kind: &str, normalized: &str) -> String {
        let mac = hmac_sha256(&self.0, format!("{kind}|{normalized}").as_bytes());
        let label: String = kind
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() {
                    c.to_ascii_uppercase()
                } else {
                    '_'
                }
            })
            .collect();
        format!("[{label}_{}]", &hex(&mac)[..6])
    }
}

/// Where the install key lives.
pub fn path(home: &Path) -> PathBuf {
    home.join(FILE)
}

fn bad_file(p: &Path) -> String {
    format!(
        "{} isn't a dataset key (64 hex characters): move it away and a new one is made, but then the same names get \
         other pseudonyms in new versions",
        p.display()
    )
}

/// The install key: read from `<home>/datasets.key`, or made there (owner-only, written in full under another name
/// and linked into place, so two processes making it at once end up with the same one).
pub fn install_key(home: &Path) -> Result<InstallKey, String> {
    let p = path(home);
    match fusion_config::vault::read_to_string(home, FILE) {
        Ok(text) => {
            let bytes = unhex(&text)
                .filter(|b| b.len() == 32)
                .ok_or_else(|| bad_file(&p))?;
            let mut k = [0u8; 32];
            k.copy_from_slice(&bytes);
            return Ok(InstallKey(k));
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(format!("can't read {}: {e}", p.display())),
    }
    std::fs::create_dir_all(home).map_err(|e| format!("can't make {}: {e}", home.display()))?;
    let mut k = [0u8; 32];
    getrandom::fill(&mut k).map_err(|e| format!("no random bytes for a dataset key: {e}"))?;
    // kept in the OS's secret store when the home keeps its secrets there (the one already there wins)
    match fusion_config::vault::create(home, FILE, format!("{}\n", hex(&k)).as_bytes()) {
        Ok(Some(text)) => {
            let bytes = std::str::from_utf8(&text)
                .ok()
                .and_then(unhex)
                .filter(|b| b.len() == 32)
                .ok_or_else(|| bad_file(&p))?;
            let mut k = [0u8; 32];
            k.copy_from_slice(&bytes);
            return Ok(InstallKey(k));
        }
        Ok(None) => {}
        Err(e) => return Err(format!("can't keep the dataset key: {e}")),
    }
    let tmp = home.join(format!(
        ".{FILE}.{}-{:08x}",
        std::process::id(),
        fastrand::u32(..)
    ));
    {
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts
            .open(&tmp)
            .map_err(|e| format!("can't write {}: {e}", tmp.display()))?;
        f.write_all(format!("{}\n", hex(&k)).as_bytes())
            .and_then(|()| f.sync_all())
            .map_err(|e| format!("can't write {}: {e}", tmp.display()))?;
    }
    let linked = std::fs::hard_link(&tmp, &p);
    let _ = std::fs::remove_file(&tmp);
    match linked {
        Ok(()) => Ok(InstallKey(k)),
        // another process made it first: its key is the key
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => install_key(home),
        Err(e) => Err(format!("can't put the dataset key at {}: {e}", p.display())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hmac_matches_rfc_4231() {
        // RFC 4231 test case 2 ("Jefe")
        let mac = hmac_sha256(b"Jefe", b"what do ya want for nothing?");
        assert_eq!(
            hex(&mac),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
        // test case 6: a key longer than the block
        let mac = hmac_sha256(
            &[0xaa; 131],
            b"Test Using Larger Than Block-Size Key - Hash Key First",
        );
        assert_eq!(
            hex(&mac),
            "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54"
        );
    }

    #[test]
    fn pseudonyms_are_per_dataset_and_install() {
        let a = InstallKey::from_bytes([1; 32]);
        let b = InstallKey::from_bytes([2; 32]);
        let p = a.dataset("work").pseudonym("person", "kg:priya raman");
        assert!(
            p.starts_with("[PERSON_") && p.ends_with(']') && p.len() == 15,
            "{p}"
        );
        assert_eq!(p, a.dataset("work").pseudonym("person", "kg:priya raman"));
        assert_ne!(p, a.dataset("home").pseudonym("person", "kg:priya raman"));
        assert_ne!(p, b.dataset("work").pseudonym("person", "kg:priya raman"));
        assert_ne!(p, a.dataset("work").pseudonym("person", "kg:tom okafor"));
        assert_eq!(
            a.dataset("w").pseudonym("my rule", "x").get(..9),
            Some("[MY_RULE_")
        );
        assert_eq!(format!("{:?}", a.dataset("w")), "DatasetKey(..)");
    }

    #[test]
    fn the_key_file_is_made_once_and_kept() {
        let home = std::env::temp_dir().join(format!(
            "fusion-datasets-key-{}-{}",
            std::process::id(),
            fastrand::u32(..)
        ));
        let k1 = install_key(&home).map_err(|e| e.to_string());
        let k2 = install_key(&home).map_err(|e| e.to_string());
        let text = std::fs::read_to_string(path(&home)).unwrap_or_default();
        #[cfg(unix)]
        let mode = {
            use std::os::unix::fs::PermissionsExt;
            std::fs::metadata(path(&home))
                .map(|m| m.permissions().mode() & 0o777)
                .unwrap_or(0)
        };
        let leftovers = std::fs::read_dir(&home).map(|d| d.count()).unwrap_or(0);
        std::fs::write(path(&home), "not a key\n").ok();
        let broken = install_key(&home).map(|_| ());
        let _ = std::fs::remove_dir_all(&home);
        let (k1, k2) = (k1.expect("made"), k2.expect("read"));
        assert_eq!(
            k1.dataset("d").pseudonym("person", "x"),
            k2.dataset("d").pseudonym("person", "x")
        );
        assert_eq!(text.trim().len(), 64);
        #[cfg(unix)]
        assert_eq!(mode, 0o600);
        assert_eq!(leftovers, 1, "only the key file is left");
        assert!(broken.is_err_and(|e| e.contains("isn't a dataset key")));
    }
}
