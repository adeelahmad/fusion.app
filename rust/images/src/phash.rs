//! A perceptual hash: 64 bits that stay (nearly) the same when a picture is resized, recompressed or slightly
//! retouched, so near-duplicates are found by counting the bits that differ (ported from the dHash in anytopdf's
//! `importers/video.rs`).

use image::DynamicImage;

/// The difference hash: the picture shrunk to 9x8 grey pixels, one bit per pair of neighbours (left brighter
/// than right).
pub fn dhash(img: &DynamicImage) -> u64 {
    let gray = img
        .resize_exact(9, 8, image::imageops::FilterType::Triangle)
        .to_luma8();
    let mut out = 0u64;
    for y in 0..8 {
        for x in 0..8 {
            let a = gray.get_pixel(x, y)[0];
            let b = gray.get_pixel(x + 1, y)[0];
            if a > b {
                out |= 1 << (y * 8 + x);
            }
        }
    }
    out
}

/// The hash as 16 hex digits (how it is kept as a fact).
pub fn hex(hash: u64) -> String {
    format!("{hash:016x}")
}

/// The hash back from its 16 hex digits.
pub fn parse(text: &str) -> Option<u64> {
    (text.len() == 16)
        .then(|| u64::from_str_radix(text, 16).ok())
        .flatten()
}

/// Bits that differ: 0 is the same picture; up to about 10 of 64 is a near-duplicate.
pub fn distance(a: u64, b: u64) -> u32 {
    (a ^ b).count_ones()
}

/// The distance at or under which two pictures count as near-duplicates.
pub const NEAR: u32 = 10;

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgb, RgbImage};

    fn gradient(w: u32, h: u32, flip: bool) -> DynamicImage {
        DynamicImage::ImageRgb8(RgbImage::from_fn(w, h, |x, y| {
            let v = ((x * 255 / w) as u8).wrapping_add((y * 40 / h) as u8);
            let v = if flip { 255 - v } else { v };
            Rgb([v, v / 2, 255 - v])
        }))
    }

    #[test]
    fn resized_copies_hash_alike_and_different_pictures_do_not() {
        let a = dhash(&gradient(640, 480, false));
        let b = dhash(&gradient(320, 240, false));
        let c = dhash(&gradient(640, 480, true));
        assert!(distance(a, b) <= 2, "{a:016x} {b:016x}");
        assert!(distance(a, c) > NEAR, "{a:016x} {c:016x}");
        assert_eq!(parse(&hex(a)), Some(a));
        assert_eq!(parse("xyz"), None);
    }
}
