//! MP4, MOV, M4A (ISO base media): the packet in a top-level `uuid` box with XMP's id
//! (BE7ACFCB-97A9-42E8-9C71-999491E3AFAC), appended at the end. Appending moves nothing, so every offset into the
//! media data stays right. A top-level XMP box the file already has is read for the merge and turned into a `free`
//! box of the same size (its bytes kept), so readers see one packet. QuickTime files keep XMP in `moov/udta/XMP_`
//! instead: that atom is read for the merge too and renamed `free` in place (its size and bytes kept, so no offset
//! moves).

use std::io::{self, Read, Write};

use crate::{bad, copy_n};

pub(crate) const XMP_UUID: [u8; 16] = [
    0xBE, 0x7A, 0xCF, 0xCB, 0x97, 0xA9, 0x42, 0xE8, 0x9C, 0x71, 0x99, 0x94, 0x91, 0xE3, 0xAF, 0xAC,
];
/// The biggest XMP box read for the merge.
const MAX_OWN: u64 = 16 << 20;
/// The biggest `moov` read into memory to look for QuickTime's XMP atom; a bigger one is copied as it is.
const MAX_MOOV: u64 = 256 << 20;

/// The children of a box's body: (start, end, type) of each, or None when they don't add up.
fn children(body: &[u8]) -> Option<Vec<(usize, usize, [u8; 4])>> {
    let mut out = Vec::new();
    let mut at = 0;
    while at + 8 <= body.len() {
        let n = u32::from_be_bytes([body[at], body[at + 1], body[at + 2], body[at + 3]]) as usize;
        let kind = [body[at + 4], body[at + 5], body[at + 6], body[at + 7]];
        if n < 8 || at + n > body.len() {
            return None;
        }
        out.push((at, at + n, kind));
        at += n;
    }
    Some(out)
}

/// QuickTime's `moov/udta/XMP_` atom in a moov body: its text, and the atom renamed `free` in place.
fn take_quicktime_xmp(moov: &mut [u8]) -> io::Result<Option<String>> {
    let Some(kids) = children(moov) else {
        return Ok(None);
    };
    let mut found: Option<String> = None;
    for (a, b, kind) in kids {
        if &kind != b"udta" {
            continue;
        }
        let Some(inner) = children(&moov[a + 8..b]) else {
            continue;
        };
        for (c, d, k) in inner {
            if &k == b"XMP_" {
                if found.is_some() {
                    return Err(bad("the file has two XMP atoms"));
                }
                let (c, d) = (a + 8 + c, a + 8 + d);
                found = Some(
                    String::from_utf8(moov[c + 8..d].to_vec())
                        .map_err(|_| bad("the file's XMP isn't UTF-8"))?,
                );
                moov[c + 4..c + 8].copy_from_slice(b"free");
            }
        }
    }
    Ok(found.map(|s| s.trim_end_matches('\0').to_string()))
}

pub(crate) type Make<'a> = &'a dyn Fn(Option<&str>) -> io::Result<String>;

pub(crate) fn embed(
    r: &mut impl Read,
    w: &mut impl Write,
    size: u64,
    make: Make,
) -> io::Result<()> {
    let mut at = 0u64;
    let mut own: Option<String> = None;
    while at < size {
        if size - at < 8 {
            return Err(bad("a few stray bytes after the last box"));
        }
        let mut h = [0u8; 8];
        r.read_exact(&mut h)?;
        let small = u64::from(u32::from_be_bytes([h[0], h[1], h[2], h[3]]));
        let kind = [h[4], h[5], h[6], h[7]];
        let (len, head) = match small {
            0 => {
                return Err(bad(
                    "the last box runs to the end of the file, so nothing can follow it",
                ));
            }
            1 => {
                let mut l = [0u8; 8];
                r.read_exact(&mut l)?;
                (u64::from_be_bytes(l), 16u64)
            }
            n => (n, 8u64),
        };
        if len < head || len > size - at {
            return Err(bad("a box's size runs past the end of the file"));
        }
        if !kind.iter().all(|b| b.is_ascii_graphic() || *b == b' ') {
            return Err(bad("not a box where one should be"));
        }
        if &kind == b"uuid" && len >= head + 16 {
            let mut id = [0u8; 16];
            r.read_exact(&mut id)?;
            let body = len - head - 16;
            if id == XMP_UUID {
                if own.is_some() {
                    return Err(bad("the file has two XMP boxes"));
                }
                if body > MAX_OWN {
                    return Err(bad("the file's own XMP box is too big"));
                }
                let mut text = vec![0u8; body as usize];
                r.read_exact(&mut text)?;
                // the same box, now free space (its bytes kept)
                w.write_all(&h[..4])?;
                w.write_all(b"free")?;
                if head == 16 {
                    w.write_all(&len.to_be_bytes())?;
                }
                w.write_all(&id)?;
                w.write_all(&text)?;
                own = Some(String::from_utf8(text).map_err(|_| bad("the file's XMP isn't UTF-8"))?);
            } else {
                w.write_all(&h)?;
                if head == 16 {
                    w.write_all(&len.to_be_bytes())?;
                }
                w.write_all(&id)?;
                copy_n(r, w, body)?;
            }
        } else if &kind == b"moov" && len - head <= MAX_MOOV {
            let mut body = vec![0u8; (len - head) as usize];
            r.read_exact(&mut body)?;
            if let Some(x) = take_quicktime_xmp(&mut body)? {
                if own.is_some() {
                    return Err(bad("the file has two XMP packets"));
                }
                own = Some(x);
            }
            w.write_all(&h)?;
            if head == 16 {
                w.write_all(&len.to_be_bytes())?;
            }
            w.write_all(&body)?;
        } else {
            w.write_all(&h)?;
            if head == 16 {
                w.write_all(&len.to_be_bytes())?;
            }
            copy_n(r, w, len - head)?;
        }
        at += len;
    }
    let xmp = make(own.as_deref())?;
    let total = 8 + 16 + xmp.len() as u64;
    let n = u32::try_from(total).map_err(|_| bad("the XMP is too big for a box"))?;
    w.write_all(&n.to_be_bytes())?;
    w.write_all(b"uuid")?;
    w.write_all(&XMP_UUID)?;
    w.write_all(xmp.as_bytes())?;
    Ok(())
}
