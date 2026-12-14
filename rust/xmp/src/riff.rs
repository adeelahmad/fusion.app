//! WAV (RIFF/WAVE): the packet in a `_PMX` chunk appended at the end, and the RIFF size in the header set to the new
//! length. A `_PMX` chunk the file already has is read for the merge and renamed `JUNK` (its bytes kept). RF64 files,
//! and ones whose chunks don't add up to the file (a recording that was cut off), get a sidecar.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};

use crate::{bad, copy_n};

/// The biggest `_PMX` chunk read for the merge.
const MAX_OWN: u64 = 16 << 20;

pub(crate) type Make<'a> = &'a dyn Fn(Option<&str>) -> io::Result<String>;

pub(crate) fn embed(
    r: &mut impl Read,
    w: &mut impl Write,
    size: u64,
    make: Make,
) -> io::Result<()> {
    let mut h = [0u8; 12];
    r.read_exact(&mut h)?;
    if &h[..4] != b"RIFF" || &h[8..12] != b"WAVE" {
        return Err(bad("not a RIFF WAVE file"));
    }
    w.write_all(&h)?; // the size is set after
    let mut at = 12u64;
    let mut own: Option<String> = None;
    while at < size {
        if size - at < 8 {
            return Err(bad("stray bytes after the last chunk"));
        }
        let mut c = [0u8; 8];
        r.read_exact(&mut c)?;
        let n = u64::from(u32::from_le_bytes([c[4], c[5], c[6], c[7]]));
        let padded = n + (n & 1);
        if 8 + n > size - at {
            return Err(bad(
                "a chunk runs past the end of the file (a cut-off recording?)",
            ));
        }
        let padded = padded.min(size - at - 8);
        if &c[..4] == b"_PMX" {
            if own.is_some() {
                return Err(bad("the file has two XMP chunks"));
            }
            if n > MAX_OWN {
                return Err(bad("the file's own XMP chunk is too big"));
            }
            let mut text = vec![0u8; padded as usize];
            r.read_exact(&mut text)?;
            w.write_all(b"JUNK")?;
            w.write_all(&c[4..8])?;
            w.write_all(&text)?;
            text.truncate(n as usize);
            while text.last() == Some(&0) {
                text.pop();
            }
            own = Some(String::from_utf8(text).map_err(|_| bad("the file's XMP isn't UTF-8"))?);
        } else {
            w.write_all(&c)?;
            copy_n(r, w, padded)?;
        }
        at += 8 + padded;
    }
    let xmp = make(own.as_deref())?;
    let n = u32::try_from(xmp.len()).map_err(|_| bad("the XMP is too big for a chunk"))?;
    w.write_all(b"_PMX")?;
    w.write_all(&n.to_le_bytes())?;
    w.write_all(xmp.as_bytes())?;
    if n & 1 == 1 {
        w.write_all(&[0])?;
    }
    Ok(())
}

/// Set the RIFF size (the file's length less 8) in the written copy's header.
pub(crate) fn fix_size(f: &File) -> io::Result<()> {
    let mut f = f;
    let len = f.seek(SeekFrom::End(0))?;
    let n = u32::try_from(len - 8).map_err(|_| bad("the copy would be bigger than RIFF allows"))?;
    f.seek(SeekFrom::Start(4))?;
    f.write_all(&n.to_le_bytes())?;
    f.flush()
}
