//! HEIC and HEIF, what an iPhone takes pictures in, read in-process by heif-oxide (MIT or Apache-2.0, all Rust) on
//! Linux and Windows: no FFmpeg, whose pinned build can't open them. A Mac uses its own reader (`imageio`).
//!
//! The picture comes out upright. Its colours are the file's own, so its colour profile (Display P3 on an iPhone)
//! goes along with it.

use std::path::Path;

use heif_oxide::{DecodedImage, Pixels};
use image::{DynamicImage, ImageBuffer};

use crate::decode::{Shown, fit};
use crate::{Error, Result};

/// The picture of a HEIC or HEIF file.
pub fn read(path: &Path) -> Result<DynamicImage> {
    let bytes = std::fs::read(path)
        .map_err(|e| Error::io(format!("can't read {}: {e}", path.display())))?;
    let img = heif_oxide::decode_bytes(&bytes)
        .map_err(|e| Error::unreadable(format!("this HEIC picture can't be read: {e}")))?;
    picture(img).ok_or_else(|| Error::unreadable("this HEIC picture's pixels don't match its size"))
}

/// The picture at most `side` pixels a side, and its colour profile. The small copy an iPhone keeps inside the file
/// is used when it's large enough: about ten times quicker.
pub fn shown(bytes: &[u8], side: u32) -> Option<Shown> {
    let icc = profile(bytes);
    let kept = heif_oxide::decode_thumbnail(bytes, side).ok().flatten();
    let img = match kept.and_then(picture) {
        Some(img) => img,
        None => picture(heif_oxide::decode_bytes(bytes).ok()?)?,
    };
    Some((fit(img, side), icc))
}

fn picture(d: DecodedImage) -> Option<DynamicImage> {
    let (w, h) = (d.width, d.height);
    Some(match d.pixels {
        Pixels::Rgb8(v) => DynamicImage::ImageRgb8(ImageBuffer::from_raw(w, h, v)?),
        Pixels::Rgba8(v) => DynamicImage::ImageRgba8(ImageBuffer::from_raw(w, h, v)?),
        Pixels::Rgb16(v) => DynamicImage::ImageRgb16(ImageBuffer::from_raw(w, h, v)?),
        Pixels::Rgba16(v) => DynamicImage::ImageRgba16(ImageBuffer::from_raw(w, h, v)?),
    })
}

/// The colour profile in the file's `colr` box, which stands near its start.
fn profile(bytes: &[u8]) -> Option<Vec<u8>> {
    let head = bytes.get(..bytes.len().min(1 << 20))?;
    for kind in [b"colrprof", b"colrrICC"] {
        let Some(at) = head.windows(8).position(|w| w == kind) else {
            continue;
        };
        let size = bytes.get(at.checked_sub(4)?..at)?;
        let size = u32::from_be_bytes(size.try_into().ok()?) as usize;
        // (the size counts itself and both names)
        let icc = bytes.get(at + 8..at.checked_add(size.checked_sub(4)?)?)?;
        return (icc.len() >= 128).then(|| icc.to_vec());
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 64 by 64 pixels of red, made for heif-oxide's own tests.
    const RED: &[u8] = include_bytes!("fixtures/red.heic");

    #[test]
    fn a_heic_picture_opens_with_nothing_else_installed() {
        let img = shown(RED, 1000).unwrap().0.to_rgb8();
        assert_eq!(img.dimensions(), (64, 64));
        let p = img.get_pixel(30, 30).0;
        assert!(p[0] > 200 && p[1] < 60 && p[2] < 60, "{p:?}");
        assert_eq!(shown(RED, 16).unwrap().0.width(), 16);
        assert!(shown(b"not a picture", 16).is_none());
    }

    #[test]
    fn the_colour_profile_is_found_by_its_box() {
        let mut file = b"....meta".to_vec();
        file.extend((12u32 + 200).to_be_bytes());
        file.extend(b"colrprof");
        file.extend([7u8; 200]);
        file.extend(b"after");
        assert_eq!(profile(&file), Some(vec![7u8; 200]));
        file.truncate(60);
        assert_eq!(profile(&file), None);
    }
}
