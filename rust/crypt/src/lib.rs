//! Locked files, in the format of rclone's crypt remotes (ADR-150): `RCLONE\0\0`, a random 24-byte nonce, then the
//! contents in blocks of 64 KiB, each sealed with XSalsa20-Poly1305 under the nonce plus the block's number. So `rclone`
//! with the same two passwords opens them ([`Key::from_passwords`], file names not encrypted, no suffix).
//!
//! [`seal`] or [`Writer`] makes one, [`Opened`] reads one from any place in it. A changed block doesn't open. The format
//! doesn't notice a file cut off right between two blocks, or an older version of the same file put back: whoever keeps
//! one also keeps its size and checksum, in a locked database.

use std::io::{self, Read, Seek, SeekFrom, Write};

use crypto_secretbox::aead::{AeadInPlace as _, KeyInit as _};
use crypto_secretbox::{Nonce, Tag, XSalsa20Poly1305};
use fusion_secret::{Secret, Zeroize, Zeroizing};

pub mod door;
pub mod serve;

/// What a locked file starts with.
pub const MAGIC: &[u8; 8] = b"RCLONE\0\0";
/// What a file starts with that's locked with the vault's own key instead (ADR-226). The rest is the same format.
pub const VAULT_MAGIC: &[u8; 8] = b"FVAULT1\0";
const NONCE: usize = 24;
const HEADER: usize = MAGIC.len() + NONCE;
const TAG: usize = 16;
/// The contents in one block.
const BLOCK: usize = 64 * 1024;
const SEALED: usize = BLOCK + TAG;

/// What locks a file's contents.
#[derive(Clone)]
pub struct Key(Secret);

impl Key {
    pub fn new(raw: &[u8; 32]) -> Key {
        Key(Secret::new(raw))
    }

    /// The key rclone makes from a crypt remote's `password` and `password2`, neither of them empty.
    pub fn from_passwords(password: &str, password2: &str) -> io::Result<Key> {
        if password.is_empty() || password2.is_empty() {
            return Err(bad("a locked file needs both passwords"));
        }
        // rclone takes 80 bytes: the contents' key, then the names' key and tweak
        let mut out = Zeroizing::new([0u8; 80]);
        let params = scrypt::Params::new(14, 8, 1, 32).map_err(|e| bad(e.to_string()))?;
        scrypt::scrypt(
            password.as_bytes(),
            password2.as_bytes(),
            &params,
            out.as_mut_slice(),
        )
        .map_err(|e| bad(e.to_string()))?;
        Ok(Key(Secret::new(&out[..32])))
    }

    fn cipher(&self) -> XSalsa20Poly1305 {
        XSalsa20Poly1305::new(self.0.bytes().into())
    }
}

fn bad(m: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, m.into())
}

/// Whether a file that starts with these bytes is a locked one.
pub fn is_sealed(start: &[u8]) -> bool {
    start.starts_with(MAGIC)
}

/// Whether a file that starts with these bytes is locked with the vault's own key.
pub fn is_in_vault(start: &[u8]) -> bool {
    start.starts_with(VAULT_MAGIC)
}

/// How long a locked file is, for so many bytes of contents.
pub fn sealed_len(contents: u64) -> u64 {
    HEADER as u64 + contents + contents.div_ceil(BLOCK as u64) * TAG as u64
}

/// How many bytes of contents a locked file of this length holds; None when no locked file is that long.
pub fn contents_len(sealed: u64) -> Option<u64> {
    let body = sealed.checked_sub(HEADER as u64)?;
    let (whole, rest) = (body / SEALED as u64, body % SEALED as u64);
    match rest {
        0 => Some(whole * BLOCK as u64),
        r if r > TAG as u64 => Some(whole * BLOCK as u64 + r - TAG as u64),
        _ => None,
    }
}

/// The file's nonce plus a block's number, least significant byte first, as rclone counts.
fn nonce_at(first: &[u8; NONCE], block: u64) -> Nonce {
    let mut n = *first;
    let mut carry = u128::from(block);
    for b in &mut n {
        carry += u128::from(*b);
        *b = (carry & 0xff) as u8;
        carry >>= 8;
    }
    Nonce::from(n)
}

/// Locks what is written to it. [`Writer::finish`] writes the last block; a file left without it is not whole.
pub struct Writer<W: Write> {
    to: W,
    cipher: XSalsa20Poly1305,
    first: [u8; NONCE],
    block: u64,
    held: Zeroizing<Vec<u8>>,
}

impl<W: Write> Writer<W> {
    pub fn new(to: W, key: &Key) -> io::Result<Writer<W>> {
        Writer::starting(MAGIC, to, key)
    }

    /// A file of the vault, locked with its own key.
    pub fn vault(to: W, key: &Key) -> io::Result<Writer<W>> {
        Writer::starting(VAULT_MAGIC, to, key)
    }

    fn starting(magic: &[u8; 8], mut to: W, key: &Key) -> io::Result<Writer<W>> {
        let mut first = [0u8; NONCE];
        getrandom::fill(&mut first).map_err(|e| io::Error::other(e.to_string()))?;
        to.write_all(magic)?;
        to.write_all(&first)?;
        Ok(Writer {
            to,
            cipher: key.cipher(),
            first,
            block: 0,
            held: Zeroizing::new(Vec::with_capacity(BLOCK)),
        })
    }

    fn put(&mut self) -> io::Result<()> {
        let tag = self
            .cipher
            .encrypt_in_place_detached(&nonce_at(&self.first, self.block), b"", &mut self.held)
            .map_err(|_| io::Error::other("a block couldn't be locked"))?;
        self.to.write_all(&tag)?;
        self.to.write_all(&self.held)?;
        self.held.clear();
        self.block += 1;
        Ok(())
    }

    /// The last block, and what was written to.
    pub fn finish(mut self) -> io::Result<W> {
        if !self.held.is_empty() {
            self.put()?;
        }
        self.to.flush()?;
        Ok(self.to)
    }
}

impl<W: Write> Write for Writer<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        // (a full block stays held until more comes, so a failed write is never counted as taken)
        if self.held.len() == BLOCK {
            self.put()?;
        }
        let n = buf.len().min(BLOCK - self.held.len());
        self.held.extend_from_slice(&buf[..n]);
        Ok(n)
    }

    /// Passes on what is locked already; the block under way waits for more, or for [`Writer::finish`].
    fn flush(&mut self) -> io::Result<()> {
        self.to.flush()
    }
}

/// Locks everything `from` gives. How many bytes that was.
pub fn seal(mut from: impl Read, to: impl Write, key: &Key) -> io::Result<u64> {
    let mut w = Writer::new(to, key)?;
    let n = io::copy(&mut from, &mut w)?;
    w.finish()?;
    Ok(n)
}

/// A locked file, read as if it weren't: from its start, or from anywhere ([`Seek`]).
pub struct Opened<R: Read + Seek> {
    from: R,
    cipher: XSalsa20Poly1305,
    first: [u8; NONCE],
    len: u64,
    at: u64,
    /// The block in `held`.
    block: Option<u64>,
    held: Vec<u8>,
}

impl<R: Read + Seek> Opened<R> {
    /// The first block is opened at once, so a wrong key is said here.
    pub fn new(mut from: R, key: &Key) -> io::Result<Opened<R>> {
        let size = from.seek(SeekFrom::End(0))?;
        from.seek(SeekFrom::Start(0))?;
        let len = contents_len(size).ok_or_else(|| bad("the locked file isn't whole"))?;
        let mut header = [0u8; HEADER];
        from.read_exact(&mut header)?;
        if !is_sealed(&header) && !is_in_vault(&header) {
            return Err(bad("not a locked file"));
        }
        let mut first = [0u8; NONCE];
        first.copy_from_slice(&header[MAGIC.len()..]);
        let mut out = Opened {
            from,
            cipher: key.cipher(),
            first,
            len,
            at: 0,
            block: None,
            held: Vec::new(),
        };
        if len > 0 {
            out.load(0)?;
        }
        Ok(out)
    }

    /// The contents' length.
    pub fn len(&self) -> u64 {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    fn load(&mut self, block: u64) -> io::Result<()> {
        if self.block == Some(block) {
            return Ok(());
        }
        self.block = None;
        let start = block * BLOCK as u64;
        let n = (self.len - start).min(BLOCK as u64) as usize;
        self.from
            .seek(SeekFrom::Start(HEADER as u64 + block * SEALED as u64))?;
        let mut tag = [0u8; TAG];
        self.from.read_exact(&mut tag)?;
        self.held.resize(n, 0);
        self.from.read_exact(&mut self.held)?;
        self.cipher
            .decrypt_in_place_detached(
                &nonce_at(&self.first, block),
                b"",
                &mut self.held,
                &Tag::from(tag),
            )
            .map_err(|_| bad("the locked file is damaged, or another key locked it"))?;
        self.block = Some(block);
        Ok(())
    }
}

impl<R: Read + Seek> Read for Opened<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() || self.at >= self.len {
            return Ok(0);
        }
        self.load(self.at / BLOCK as u64)?;
        let from = (self.at % BLOCK as u64) as usize;
        let n = buf.len().min(self.held.len() - from);
        buf[..n].copy_from_slice(&self.held[from..from + n]);
        self.at += n as u64;
        Ok(n)
    }
}

impl<R: Read + Seek> Seek for Opened<R> {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let at = match to {
            SeekFrom::Start(n) => Some(n),
            SeekFrom::End(n) => self.len.checked_add_signed(n),
            SeekFrom::Current(n) => self.at.checked_add_signed(n),
        };
        self.at = at.ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "a place before the file's start",
            )
        })?;
        Ok(self.at)
    }
}

impl<R: Read + Seek> Drop for Opened<R> {
    fn drop(&mut self) {
        self.held.zeroize();
    }
}

#[cfg(test)]
mod tests;
