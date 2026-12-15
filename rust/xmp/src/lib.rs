//! fusion-xmp: Fusion's metadata (internal ids, lineage, tags, people, homes, collections, the original's
//! checksum) written as XMP into the archive's copy of a file, in pure Rust (ADR-120). The original is only read.
//!
//! Inside the file: JPEG (APP1), PNG (iTXt `XML:com.adobe.xmp`), MP4/MOV/M4A (a top-level `uuid` box, appended),
//! WAV (a `_PMX` chunk, appended), MP3 (an ID3v2 `PRIV` frame owned by `XMP`), PDF (a `/Metadata` stream in an
//! incremental update, appended). The file's own XMP is kept and Fusion's part added to it ([`merge`]). Any other
//! format, or a file one of these can't safely take, is copied byte for byte and Fusion's packet goes beside it
//! as `<copy>.xmp` (a sidecar, as Lightroom, darktable and exiftool read them).

#![forbid(unsafe_code)]

mod bmff;
mod id3;
mod jpeg;
mod packet;
mod pdf;
mod png;
mod riff;
#[cfg(test)]
mod tests;

use std::cell::RefCell;
use std::fs::File;
use std::io::{self, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::rc::Rc;

use sha2::{Digest, Sha256};

pub use packet::{
    NS, PREFIX, Person, Place, Record, escape, find_packet, find_packets, iso_utc, merge, packet,
    value,
};

/// The formats Fusion writes XMP inside.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Jpeg,
    Png,
    /// ISO base media: MP4, MOV, M4A (not HEIC/AVIF: their XMP lives in item metadata, so they get a sidecar).
    Mp4,
    Wav,
    Mp3,
    Pdf,
}

impl Format {
    pub fn name(self) -> &'static str {
        match self {
            Format::Jpeg => "jpeg",
            Format::Png => "png",
            Format::Mp4 => "mp4",
            Format::Wav => "wav",
            Format::Mp3 => "mp3",
            Format::Pdf => "pdf",
        }
    }
}

/// The format of a file from its first bytes (and its extension, for MP3 without an ID3 tag).
pub fn format_of(head: &[u8], ext: &str) -> Option<Format> {
    let ext = ext.trim_start_matches('.').to_ascii_lowercase();
    if head.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some(Format::Jpeg);
    }
    if head.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some(Format::Png);
    }
    if head.starts_with(b"%PDF-") {
        return Some(Format::Pdf);
    }
    if head.len() >= 12 && &head[..4] == b"RIFF" && &head[8..12] == b"WAVE" {
        return Some(Format::Wav);
    }
    if head.starts_with(b"ID3")
        || (ext == "mp3" && head.len() > 1 && head[0] == 0xFF && head[1] & 0xE0 == 0xE0)
    {
        return Some(Format::Mp3);
    }
    if head.len() >= 12 {
        let kind = &head[4..8];
        if kind == b"ftyp" {
            let brand = &head[8..12];
            let still = [
                b"heic", b"heix", b"heim", b"heis", b"hevc", b"mif1", b"msf1", b"avif", b"avis",
                b"crx ",
            ];
            return (!still.iter().any(|b| brand == *b)).then_some(Format::Mp4);
        }
        if [b"moov", b"mdat", b"wide", b"free", b"skip", b"pnot"]
            .iter()
            .any(|k| kind == *k)
            && matches!(ext.as_str(), "mov" | "mp4" | "m4a" | "m4v" | "qt")
        {
            return Some(Format::Mp4);
        }
    }
    None
}

/// What writing a copy did.
#[derive(Clone, Debug, PartialEq)]
pub struct Written {
    /// The format the XMP went inside, or None: the copy is the original's bytes and `sidecar` holds the packet.
    pub format: Option<Format>,
    /// The original's SHA-256 (hex) and size, read while copying.
    pub sha256: String,
    pub size: u64,
    /// The packet to put beside the copy as `<copy>.xmp`, when it isn't inside.
    pub sidecar: Option<String>,
    /// Why it isn't inside (an unknown format, a file too odd to change safely).
    pub why: Option<String>,
}

pub(crate) fn bad(why: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, why.into())
}

/// A reader that hashes what passes through it.
pub(crate) struct Hashing<R> {
    pub inner: R,
    pub hash: Rc<RefCell<Sha256>>,
    pub read: Rc<RefCell<u64>>,
}

impl<R: Read> Read for Hashing<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.hash.borrow_mut().update(&buf[..n]);
        *self.read.borrow_mut() += n as u64;
        Ok(n)
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The SHA-256 (hex) and size of a file.
pub fn sha256_of(path: &Path) -> io::Result<(String, u64)> {
    let mut f = BufReader::with_capacity(1 << 20, File::open(path)?);
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    let mut n = 0u64;
    loop {
        let got = f.read(&mut buf)?;
        if got == 0 {
            break;
        }
        h.update(&buf[..got]);
        n += got as u64;
    }
    Ok((hex(&h.finalize()), n))
}

/// The biggest PDF changed in memory (an incremental update reads the whole file); bigger ones get a sidecar.
pub const PDF_LIMIT: u64 = 512 << 20;

/// Copy `src` to `dst` (a new file) with Fusion's record inside it where the format allows, else byte for byte with
/// the packet returned for a sidecar. `src` is only read. The record's `original_sha256` and `original_size` are
/// filled from what was read.
pub fn write_copy(src: &Path, dst: &Path, rec: &Record) -> io::Result<Written> {
    let mut head = [0u8; 16];
    let got = {
        let mut f = File::open(src)?;
        read_full(&mut f, &mut head)?
    };
    let ext = src
        .extension()
        .map(|e| e.to_string_lossy().to_string())
        .unwrap_or_default();
    let format = format_of(&head[..got], &ext);
    let tried = match format {
        Some(f) => embed(f, src, dst, rec),
        None => Err(bad("Fusion doesn't write XMP inside this kind of file")),
    };
    match tried {
        Ok(w) => Ok(w),
        Err(e) if e.kind() != io::ErrorKind::InvalidData => Err(e),
        Err(e) => {
            // a plain copy and a sidecar
            plain_copy(src, dst)?;
            let (sha, size) = sha256_of(src)?;
            let mut r = rec.clone();
            r.original_sha256 = Some(sha.clone());
            r.original_size = Some(size);
            Ok(Written {
                format: None,
                sha256: sha,
                size,
                sidecar: Some(packet(&r)),
                why: Some(e.to_string()),
            })
        }
    }
}

fn read_full(r: &mut impl Read, buf: &mut [u8]) -> io::Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        let got = r.read(&mut buf[n..])?;
        if got == 0 {
            break;
        }
        n += got;
    }
    Ok(n)
}

fn plain_copy(src: &Path, dst: &Path) -> io::Result<u64> {
    let mut r = BufReader::with_capacity(1 << 20, File::open(src)?);
    let mut w = BufWriter::with_capacity(1 << 20, File::create(dst)?);
    let n = io::copy(&mut r, &mut w)?;
    w.flush()?;
    Ok(n)
}

/// The record with the original's checksum filled in, merged into the file's own packet.
fn merged(rec: &Record, sha: &str, size: u64, own: Option<&str>, pad: usize) -> io::Result<String> {
    let mut r = rec.clone();
    r.original_sha256 = Some(sha.to_string());
    r.original_size = Some(size);
    packet::merge_padded(own, &r, pad)
        .ok_or_else(|| bad("the file's own XMP isn't a packet Fusion can add to"))
}

fn embed(format: Format, src: &Path, dst: &Path, rec: &Record) -> io::Result<Written> {
    let size = std::fs::metadata(src)?.len();
    let out = File::create(dst)?;
    let done = (|| -> io::Result<String> {
        match format {
            // small formats with the packet near the start: the checksum is read first
            Format::Jpeg | Format::Png | Format::Mp3 => {
                let (sha, _) = sha256_of(src)?;
                let mut r = BufReader::with_capacity(1 << 20, File::open(src)?);
                let mut w = BufWriter::with_capacity(1 << 20, &out);
                let make = |own: Option<&str>, pad: usize| merged(rec, &sha, size, own, pad);
                match format {
                    Format::Jpeg => jpeg::embed(&mut r, &mut w, &make)?,
                    Format::Png => png::embed(&mut r, &mut w, &make)?,
                    _ => id3::embed(&mut r, &mut w, &make)?,
                }
                w.flush()?;
                Ok(sha)
            }
            // the packet goes at the end: the checksum is taken on the way
            Format::Mp4 | Format::Wav => {
                let hash = Rc::new(RefCell::new(Sha256::new()));
                let read = Rc::new(RefCell::new(0u64));
                let mut r = Hashing {
                    inner: BufReader::with_capacity(1 << 20, File::open(src)?),
                    hash: hash.clone(),
                    read: read.clone(),
                };
                let sha = Rc::new(RefCell::new(String::new()));
                let make = |own: Option<&str>| {
                    let s = hex(&hash.borrow().clone().finalize());
                    *sha.borrow_mut() = s.clone();
                    merged(rec, &s, *read.borrow(), own, 2048)
                };
                let mut w = BufWriter::with_capacity(1 << 20, &out);
                match format {
                    Format::Mp4 => bmff::embed(&mut r, &mut w, size, &make)?,
                    _ => riff::embed(&mut r, &mut w, size, &make)?,
                }
                w.flush()?;
                drop(w);
                if format == Format::Wav {
                    riff::fix_size(&out)?;
                }
                let s = sha.borrow().clone();
                Ok(s)
            }
            Format::Pdf => {
                if size > PDF_LIMIT {
                    return Err(bad("the PDF is bigger than Fusion changes in memory"));
                }
                let mut bytes = Vec::with_capacity(size as usize);
                File::open(src)?.read_to_end(&mut bytes)?;
                let sha = hex(&Sha256::digest(&bytes));
                let make = |own: Option<&str>| merged(rec, &sha, size, own, 2048);
                let mut w = BufWriter::with_capacity(1 << 20, &out);
                pdf::embed(bytes, &mut w, &make)?;
                w.flush()?;
                Ok(sha)
            }
        }
    })();
    match done {
        Ok(sha) => Ok(Written {
            format: Some(format),
            sha256: sha,
            size,
            sidecar: None,
            why: None,
        }),
        Err(e) => {
            drop(out);
            let _ = std::fs::remove_file(dst);
            Err(e)
        }
    }
}

/// Copy `n` bytes from `r` to `w`.
pub(crate) fn copy_n(r: &mut impl Read, w: &mut impl Write, n: u64) -> io::Result<()> {
    let got = io::copy(&mut r.take(n), w)?;
    if got != n {
        return Err(bad("the file ends sooner than its own sizes say"));
    }
    Ok(())
}

/// Read the XMP packets a written copy carries (for checks: Fusion's own read-back).
pub fn read_back(path: &Path) -> io::Result<Vec<String>> {
    let mut f = File::open(path)?;
    let len = f.seek(SeekFrom::End(0))?;
    f.seek(SeekFrom::Start(0))?;
    if len > (2u64 << 30) {
        return Err(bad("too big to read back in memory"));
    }
    let mut bytes = Vec::with_capacity(len as usize);
    f.read_to_end(&mut bytes)?;
    Ok(find_packets(&bytes))
}
