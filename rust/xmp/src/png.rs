//! PNG: the packet in an `iTXt` chunk with the keyword `XML:com.adobe.xmp` (uncompressed, as the XMP spec asks), put
//! before the first `IDAT`. The file's own XMP chunk is read, merged and left out in favour of the merged one; every
//! other chunk is copied as it is.

use std::io::{self, Read, Write};

use crate::bad;

const SIG: &[u8] = b"\x89PNG\r\n\x1a\n";
const KEY: &[u8] = b"XML:com.adobe.xmp";
/// The biggest PNG changed (it is read whole); bigger ones get a sidecar.
const LIMIT: u64 = 1 << 30;

pub(crate) type Make<'a> = &'a dyn Fn(Option<&str>, usize) -> io::Result<String>;

pub(crate) fn crc32(parts: &[&[u8]]) -> u32 {
    let mut c: u32 = 0xFFFF_FFFF;
    for p in parts {
        for &b in *p {
            c ^= u32::from(b);
            for _ in 0..8 {
                c = if c & 1 != 0 {
                    0xEDB8_8320 ^ (c >> 1)
                } else {
                    c >> 1
                };
            }
        }
    }
    !c
}

/// The text of an iTXt chunk when it is XMP; Err when it is XMP Fusion can't read (compressed).
fn xmp_of(data: &[u8]) -> io::Result<Option<String>> {
    if !data.starts_with(KEY) || data.get(KEY.len()) != Some(&0) {
        return Ok(None);
    }
    let rest = &data[KEY.len() + 1..];
    if rest.len() < 2 {
        return Err(bad("a broken XMP chunk"));
    }
    if rest[0] != 0 {
        return Err(bad("the PNG's XMP is compressed"));
    }
    let rest = &rest[2..];
    // language tag, then translated keyword, each ending in 0
    let a = rest
        .iter()
        .position(|b| *b == 0)
        .ok_or_else(|| bad("a broken XMP chunk"))?;
    let rest = &rest[a + 1..];
    let b = rest
        .iter()
        .position(|b| *b == 0)
        .ok_or_else(|| bad("a broken XMP chunk"))?;
    String::from_utf8(rest[b + 1..].to_vec())
        .map(Some)
        .map_err(|_| bad("the PNG's XMP isn't UTF-8"))
}

pub(crate) fn embed(r: &mut impl Read, w: &mut impl Write, make: Make) -> io::Result<()> {
    let mut all = Vec::new();
    r.take(LIMIT + 1).read_to_end(&mut all)?;
    if all.len() as u64 > LIMIT {
        return Err(bad("the PNG is bigger than Fusion changes in memory"));
    }
    if !all.starts_with(SIG) {
        return Err(bad("not a PNG"));
    }
    // the chunks: (start, end) of each whole chunk, its type, and where its data is
    let mut chunks: Vec<(usize, usize, [u8; 4])> = Vec::new();
    let mut own: Option<String> = None;
    let mut at = SIG.len();
    let mut ended = false;
    while at + 12 <= all.len() {
        let n = u32::from_be_bytes([all[at], all[at + 1], all[at + 2], all[at + 3]]) as usize;
        let kind = [all[at + 4], all[at + 5], all[at + 6], all[at + 7]];
        let end = at
            .checked_add(12)
            .and_then(|x| x.checked_add(n))
            .filter(|e| *e <= all.len())
            .ok_or_else(|| bad("a PNG chunk runs past the end of the file"))?;
        if &kind == b"iTXt"
            && let Some(x) = xmp_of(&all[at + 8..at + 8 + n])?
        {
            if own.is_some() {
                return Err(bad("the PNG has two XMP chunks"));
            }
            own = Some(x);
        } else {
            chunks.push((at, end, kind));
        }
        at = end;
        if &kind == b"IEND" {
            ended = true;
            break;
        }
    }
    if !ended {
        return Err(bad("the PNG has no end chunk"));
    }
    let xmp = make(own.as_deref(), 2048)?;
    let mut data = KEY.to_vec();
    data.extend_from_slice(&[0, 0, 0, 0, 0]); // keyword end, not compressed, method, no language, no translation
    data.extend_from_slice(xmp.as_bytes());
    let n = u32::try_from(data.len()).map_err(|_| bad("the XMP is too big for a PNG chunk"))?;
    let first_data = chunks
        .iter()
        .position(|(_, _, k)| k == b"IDAT")
        .ok_or_else(|| bad("the PNG has no image data"))?;
    w.write_all(SIG)?;
    for (i, (a, b, _)) in chunks.iter().enumerate() {
        if i == first_data {
            w.write_all(&n.to_be_bytes())?;
            w.write_all(b"iTXt")?;
            w.write_all(&data)?;
            w.write_all(&crc32(&[b"iTXt", &data]).to_be_bytes())?;
        }
        w.write_all(&all[*a..*b])?;
    }
    // anything after IEND stays too
    w.write_all(&all[at..])?;
    Ok(())
}
