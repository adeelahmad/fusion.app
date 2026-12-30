//! The key and what it seals.

use std::io::{Read, Write};

use argon2::{Algorithm, Argon2, Params, Version};
use chacha20poly1305::aead::{Aead, Payload};
use chacha20poly1305::{KeyInit, XChaCha20Poly1305, XNonce};
use fusion_secret::Zeroizing;
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;

use crate::{Result, VERSION, hex, unhex};

/// The fewest characters a passphrase has: the files may be tried against guesses for years.
pub const MIN_PASSPHRASE: usize = 12;

const MAGIC: &[u8; 4] = b"FSYN";
const NONCE: usize = 24;
/// The most a sealed file opens to: one made to fill the memory is refused.
const MOST: u64 = 512 * 1024 * 1024;

/// `key.json`: how a device's key is made from the passphrase. Not secret.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Header {
    pub fusion_sync: u32,
    pub salt: String,
    /// Argon2id's memory (KiB), passes and lanes.
    pub m: u32,
    pub t: u32,
    pub p: u32,
}

impl Header {
    pub fn fresh() -> Result<Header> {
        Ok(Header {
            fusion_sync: VERSION,
            salt: crate::fresh_id()?,
            m: 65_536,
            t: 3,
            p: 1,
        })
    }

    pub fn read(bytes: &[u8]) -> Result<Header> {
        let h: Header =
            serde_json::from_slice(bytes).map_err(|_| "Its key.json can't be read.".to_string())?;
        if h.fusion_sync > VERSION {
            return Err("It was written by a newer Fusion. Update this one to read it.".into());
        }
        // a folder others can write to doesn't decide how much memory and time we spend, or how little
        if !(19_456..=262_144).contains(&h.m)
            || !(2..=10).contains(&h.t)
            || !(1..=4).contains(&h.p)
            || h.salt.len() != 32
        {
            return Err("Its key.json isn't one Fusion made.".into());
        }
        Ok(h)
    }
}

type Mac256 = Hmac<Sha256>;

fn mac(key: &[u8], parts: &[&[u8]]) -> [u8; 32] {
    // (HMAC takes a key of any length, so this can't fail; a zero key would only fail to open anything)
    let Ok(mut m) = <Mac256 as Mac>::new_from_slice(key) else {
        return [0; 32];
    };
    for p in parts {
        m.update(&(p.len() as u64).to_le_bytes());
        m.update(p);
    }
    m.finalize().into_bytes().into()
}

/// A device's key: it seals and opens that device's files.
#[derive(Clone)]
pub struct Key {
    seal: Zeroizing<[u8; 32]>,
    name: Zeroizing<[u8; 32]>,
}

impl std::fmt::Debug for Key {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Key(..)")
    }
}

impl Key {
    /// The key for `header`. Slow on purpose (about a fifth of a second), so keep it.
    pub fn new(passphrase: &str, header: &Header) -> Result<Key> {
        let no = |e: &dyn std::fmt::Display| format!("The key couldn't be made: {e}");
        let salt = unhex(&header.salt).ok_or("Its key.json isn't one Fusion made.")?;
        let params = Params::new(header.m, header.t, header.p, Some(32)).map_err(|e| no(&e))?;
        let mut root = Zeroizing::new([0u8; 32]);
        Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
            .hash_password_into(passphrase.trim().as_bytes(), &salt, &mut *root)
            .map_err(|e| no(&e))?;
        Ok(Key {
            seal: Zeroizing::new(mac(&*root, &[b"fusion-sync seal"])),
            name: Zeroizing::new(mac(&*root, &[b"fusion-sync name"])),
        })
    }

    /// The name of a part: the same for the same content, and saying nothing about it to anyone without the key.
    pub fn name(&self, kind: &str, key: &str, content: &[u8]) -> String {
        hex(&mac(&*self.name, &[kind.as_bytes(), key.as_bytes(), content])[..16])
    }

    /// Seals `content` as the file `name` of `device`: it opens as no other.
    pub fn seal(&self, device: &str, name: &str, content: &[u8]) -> Result<Vec<u8>> {
        let no = |e: &dyn std::fmt::Display| format!("A file couldn't be sealed: {e}");
        let mut z = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::fast());
        z.write_all(content).map_err(|e| no(&e))?;
        let small = z.finish().map_err(|e| no(&e))?;
        let mut nonce = [0u8; NONCE];
        getrandom::fill(&mut nonce).map_err(|e| no(&e))?;
        let sealed = XChaCha20Poly1305::new((&*self.seal).into())
            .encrypt(
                XNonce::from_slice(&nonce),
                Payload {
                    msg: &small,
                    aad: &about(device, name),
                },
            )
            .map_err(|e| no(&e))?;
        let mut out = Vec::with_capacity(5 + NONCE + sealed.len());
        out.extend_from_slice(MAGIC);
        out.push(VERSION as u8);
        out.extend_from_slice(&nonce);
        out.extend_from_slice(&sealed);
        Ok(out)
    }

    /// Opens what [`Key::seal`] made. None: the passphrase is another, or the file was changed or isn't whole.
    pub fn open(&self, device: &str, name: &str, file: &[u8]) -> Option<Vec<u8>> {
        let rest = file.strip_prefix(MAGIC)?;
        let (version, rest) = rest.split_first()?;
        if u32::from(*version) != VERSION || rest.len() < NONCE {
            return None;
        }
        let (nonce, sealed) = rest.split_at(NONCE);
        let small = XChaCha20Poly1305::new((&*self.seal).into())
            .decrypt(
                XNonce::from_slice(nonce),
                Payload {
                    msg: sealed,
                    aad: &about(device, name),
                },
            )
            .ok()?;
        let mut out = Vec::new();
        flate2::read::DeflateDecoder::new(&small[..])
            .take(MOST + 1)
            .read_to_end(&mut out)
            .ok()?;
        (out.len() as u64 <= MOST).then_some(out)
    }
}

/// What's bound to a sealed file without being in it: whose it is and its name.
fn about(device: &str, name: &str) -> Vec<u8> {
    format!("fusion-sync {VERSION}\n{device}\n{name}").into_bytes()
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "tests")]
mod tests {
    use super::*;

    fn quick() -> Header {
        Header {
            m: 19_456,
            t: 2,
            ..Header::fresh().unwrap()
        }
    }

    #[test]
    fn opens_with_the_passphrase_and_as_the_file_it_is() {
        let h = quick();
        let k = Key::new("four plain words here", &h).unwrap();
        let sealed = k.seal("a", "index", b"The kettle is on").unwrap();
        assert!(!sealed.windows(6).any(|w| w == b"kettle"));
        let again = Key::new(" four plain words here ", &h).unwrap();
        assert_eq!(
            again.open("a", "index", &sealed).unwrap(),
            b"The kettle is on"
        );
        assert_eq!(again.open("b", "index", &sealed), None);
        assert_eq!(again.open("a", "other", &sealed), None);
        assert_eq!(
            Key::new("four other words here", &h)
                .unwrap()
                .open("a", "index", &sealed),
            None
        );
        // the same passphrase on another device makes another key
        assert_eq!(
            Key::new("four plain words here", &quick())
                .unwrap()
                .open("a", "index", &sealed),
            None
        );
        for cut in [0, 4, 20, sealed.len() - 1] {
            assert_eq!(k.open("a", "index", &sealed[..cut]), None);
        }
        let mut bent = sealed;
        bent[40] ^= 1;
        assert_eq!(k.open("a", "index", &bent), None);
    }

    #[test]
    fn the_same_content_has_the_same_name_only_with_the_same_key() {
        let k = Key::new("four plain words here", &quick()).unwrap();
        assert_eq!(k.name("clips", "a", b"x"), k.name("clips", "a", b"x"));
        assert_ne!(k.name("clips", "a", b"x"), k.name("clips", "ax", b""));
        let o = Key::new("four plain words here", &quick()).unwrap();
        assert_ne!(k.name("clips", "a", b"x"), o.name("clips", "a", b"x"));
    }

    #[test]
    fn a_header_that_asks_for_too_much_or_too_little_is_refused() {
        let with = |m: u32, t: u32| {
            Header::read(&serde_json::to_vec(&Header { m, t, ..quick() }).unwrap())
        };
        assert!(with(65_536, 3).is_ok());
        assert!(with(8, 3).is_err() && with(u32::MAX, 3).is_err() && with(65_536, 1).is_err());
        let newer = Header {
            fusion_sync: 2,
            ..quick()
        };
        assert!(
            Header::read(&serde_json::to_vec(&newer).unwrap())
                .unwrap_err()
                .contains("newer")
        );
    }
}
