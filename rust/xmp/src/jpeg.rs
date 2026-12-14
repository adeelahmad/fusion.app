//! JPEG: the packet in an APP1 segment (`http://ns.adobe.com/xap/1.0/\0`) after the JFIF/Exif segments. The file's
//! own XMP segment is read and replaced by the merged one (its content kept); extended-XMP segments stay as they are,
//! since the kept packet still names them. Everything from the first scan on is copied as it is.

use std::io::{self, Read, Write};

use crate::bad;

const XMP_ID: &[u8] = b"http://ns.adobe.com/xap/1.0/\0";
/// The most a segment holds after its length and the XMP id.
const MAX_PACKET: usize = 65_533 - XMP_ID.len();

pub(crate) type Make<'a> = &'a dyn Fn(Option<&str>, usize) -> io::Result<String>;

pub(crate) fn embed(r: &mut impl Read, w: &mut impl Write, make: Make) -> io::Result<()> {
    let mut soi = [0u8; 2];
    r.read_exact(&mut soi)?;
    if soi != [0xFF, 0xD8] {
        return Err(bad("not a JPEG"));
    }
    // the segments before the image data, kept in memory (each is at most 64 KiB)
    let mut head: Vec<(u8, Vec<u8>)> = Vec::new();
    let mut own: Option<String> = None;
    let rest_marker: u8;
    loop {
        let mut m = [0u8; 2];
        r.read_exact(&mut m)?;
        if m[0] != 0xFF {
            return Err(bad("a JPEG segment that doesn't start with a marker"));
        }
        let mut marker = m[1];
        while marker == 0xFF {
            // fill bytes
            let mut b = [0u8; 1];
            r.read_exact(&mut b)?;
            marker = b[0];
        }
        if marker == 0xDA || marker == 0xD9 || (0xD0..=0xD7).contains(&marker) || marker == 0x01 {
            rest_marker = marker;
            break;
        }
        let mut len = [0u8; 2];
        r.read_exact(&mut len)?;
        let n = usize::from(u16::from_be_bytes(len));
        if n < 2 {
            return Err(bad("a JPEG segment with a broken length"));
        }
        let mut data = vec![0u8; n - 2];
        r.read_exact(&mut data)?;
        if marker == 0xE1 && data.starts_with(XMP_ID) {
            if own.is_some() {
                return Err(bad("the JPEG has two XMP segments"));
            }
            own = Some(
                String::from_utf8(data[XMP_ID.len()..].to_vec())
                    .map_err(|_| bad("the JPEG's XMP isn't UTF-8"))?,
            );
            continue;
        }
        head.push((marker, data));
    }
    let mut pad = 2048;
    let xmp = loop {
        let p = make(own.as_deref(), pad)?;
        if p.len() <= MAX_PACKET {
            break p;
        }
        if pad == 0 {
            return Err(bad("the XMP is bigger than a JPEG segment holds"));
        }
        pad = 0;
    };
    w.write_all(&[0xFF, 0xD8])?;
    // after the leading JFIF (APP0) and Exif (APP1) segments, as the XMP spec places it
    let lead = head
        .iter()
        .take_while(|(m, d)| *m == 0xE0 || (*m == 0xE1 && d.starts_with(b"Exif\0")))
        .count();
    let seg = |w: &mut dyn Write, marker: u8, data: &[u8]| -> io::Result<()> {
        let n = u16::try_from(data.len() + 2).map_err(|_| bad("a JPEG segment too big"))?;
        w.write_all(&[0xFF, marker])?;
        w.write_all(&n.to_be_bytes())?;
        w.write_all(data)
    };
    for (m, d) in &head[..lead] {
        seg(w, *m, d)?;
    }
    let mut data = XMP_ID.to_vec();
    data.extend_from_slice(xmp.as_bytes());
    seg(w, 0xE1, &data)?;
    for (m, d) in &head[lead..] {
        seg(w, *m, d)?;
    }
    w.write_all(&[0xFF, rest_marker])?;
    io::copy(r, w)?;
    Ok(())
}
