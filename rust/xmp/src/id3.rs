//! MP3: the packet in an ID3v2 `PRIV` frame owned by `XMP` (as Adobe's tools write it). A file with an ID3v2.3 or
//! v2.4 tag gets the tag again with its frames as they were, the old `PRIV`/`XMP` frame read for the merge and left
//! out, and the new one added; a file without a tag gets a v2.3 tag holding only that frame. Tags with
//! unsynchronisation, an extended header or a footer, and v2.2 tags, get a sidecar.

use std::io::{self, Read, Write};

use crate::bad;

const OWNER: &[u8] = b"XMP\0";

pub(crate) type Make<'a> = &'a dyn Fn(Option<&str>, usize) -> io::Result<String>;

fn syncsafe(b: [u8; 4]) -> io::Result<u32> {
    if b.iter().any(|x| x & 0x80 != 0) {
        return Err(bad("a broken ID3 size"));
    }
    Ok(
        (u32::from(b[0]) << 21)
            | (u32::from(b[1]) << 14)
            | (u32::from(b[2]) << 7)
            | u32::from(b[3]),
    )
}

fn to_syncsafe(n: usize) -> io::Result<[u8; 4]> {
    if n >= 1 << 28 {
        return Err(bad("too big for an ID3 tag"));
    }
    Ok([
        ((n >> 21) & 0x7F) as u8,
        ((n >> 14) & 0x7F) as u8,
        ((n >> 7) & 0x7F) as u8,
        (n & 0x7F) as u8,
    ])
}

pub(crate) fn embed(r: &mut impl Read, w: &mut impl Write, make: Make) -> io::Result<()> {
    let mut h = [0u8; 10];
    let mut got = 0;
    while got < 10 {
        let n = r.read(&mut h[got..])?;
        if n == 0 {
            break;
        }
        got += n;
    }
    let (version, frames, lead): (u8, Vec<u8>, Vec<u8>) = if got == 10 && &h[..3] == b"ID3" {
        let version = h[3];
        if !matches!(version, 3 | 4) {
            return Err(bad("an ID3 version Fusion doesn't rewrite"));
        }
        if h[5] & 0xF0 != 0 {
            return Err(bad(
                "an ID3 tag with unsynchronisation, an extended header or a footer",
            ));
        }
        let n = syncsafe([h[6], h[7], h[8], h[9]])? as usize;
        let mut body = vec![0u8; n];
        r.read_exact(&mut body)?;
        (version, body, Vec::new())
    } else {
        // no tag: the bytes read are the start of the audio
        (3, Vec::new(), h[..got].to_vec())
    };
    // the frames, without the old XMP one
    let mut kept: Vec<u8> = Vec::with_capacity(frames.len());
    let mut own: Option<String> = None;
    let mut at = 0;
    while at + 10 <= frames.len() {
        let id = &frames[at..at + 4];
        if id[0] == 0 {
            break; // padding
        }
        if !id
            .iter()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
        {
            return Err(bad("a broken ID3 frame"));
        }
        let sz = [
            frames[at + 4],
            frames[at + 5],
            frames[at + 6],
            frames[at + 7],
        ];
        let n = if version == 4 {
            syncsafe(sz)?
        } else {
            u32::from_be_bytes(sz)
        } as usize;
        let end = at + 10 + n;
        if end > frames.len() {
            return Err(bad("an ID3 frame runs past its tag"));
        }
        let data = &frames[at + 10..end];
        if id == b"PRIV" && data.starts_with(OWNER) {
            if own.is_some() {
                return Err(bad("the tag has two XMP frames"));
            }
            own = Some(
                String::from_utf8(data[OWNER.len()..].to_vec())
                    .map_err(|_| bad("the file's XMP isn't UTF-8"))?,
            );
        } else {
            kept.extend_from_slice(&frames[at..end]);
        }
        at = end;
    }
    let xmp = make(own.as_deref(), 2048)?;
    let n = OWNER.len() + xmp.len();
    kept.extend_from_slice(b"PRIV");
    if version == 4 {
        kept.extend_from_slice(&to_syncsafe(n)?);
    } else {
        let n = u32::try_from(n).map_err(|_| bad("the XMP is too big for a frame"))?;
        kept.extend_from_slice(&n.to_be_bytes());
    }
    kept.extend_from_slice(&[0, 0]);
    kept.extend_from_slice(OWNER);
    kept.extend_from_slice(xmp.as_bytes());
    // padding: readers look for a zero frame id to end the tag, and later edits fit in place
    kept.extend_from_slice(&[0u8; 1024]);
    w.write_all(b"ID3")?;
    w.write_all(&[version, 0, 0])?;
    w.write_all(&to_syncsafe(kept.len())?)?;
    w.write_all(&kept)?;
    w.write_all(&lead)?;
    io::copy(r, w)?;
    Ok(())
}
