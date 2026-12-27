//! HEIC, HEIF and AVIF on macOS, read in-process by the system's ImageIO: no FFmpeg needed there (the pinned FFmpeg
//! can't read HEIC). The picture comes out upright (its orientation applied) and full size, up to [`MAX_SIDE`].

use std::path::Path;
use std::ptr::NonNull;

use image::{DynamicImage, RgbaImage};
use objc2_core_foundation::{
    CFBoolean, CFData, CFDictionary, CFNumber, CFRetained, CFString, CFType, CGPoint, CGRect,
    CGSize,
};
use objc2_core_graphics::{
    CGBitmapContextCreate, CGColorSpace, CGContext, CGImage, CGImageAlphaInfo,
    CGImageByteOrderInfo, kCGColorSpaceSRGB,
};
use objc2_image_io::{
    CGImageSource, kCGImageSourceCreateThumbnailFromImageAlways,
    kCGImageSourceCreateThumbnailWithTransform, kCGImageSourceThumbnailMaxPixelSize,
};

use crate::{Error, Result};

/// The longest side kept (a larger picture is scaled down to it).
pub const MAX_SIDE: i64 = 16_384;

/// Reads the picture's first image.
pub fn read(path: &Path) -> Result<DynamicImage> {
    let bytes = std::fs::read(path)
        .map_err(|e| Error::io(format!("can't read {}: {e}", path.display())))?;
    shown(&bytes, MAX_SIDE).ok_or_else(|| {
        Error::unreadable(format!(
            "macOS couldn't read {} as a picture",
            path.display()
        ))
    })
}

/// A picture's first image from its bytes, at most `side` pixels a side.
pub fn shown(bytes: &[u8], side: i64) -> Option<DynamicImage> {
    let data = CFData::from_bytes(bytes);
    // SAFETY: no options are passed, so there is no generic dictionary whose types could be wrong.
    let source = unsafe { CGImageSource::with_data(&data, None) }?;
    // SAFETY: the keys are ImageIO's own CFString constants, read once here.
    let keys: [&CFString; 3] = unsafe {
        [
            kCGImageSourceCreateThumbnailFromImageAlways,
            kCGImageSourceCreateThumbnailWithTransform,
            kCGImageSourceThumbnailMaxPixelSize,
        ]
    };
    let yes = CFBoolean::new(true);
    let side = CFNumber::new_i64(side);
    let values: [&CFType; 3] = [yes.as_ref(), yes.as_ref(), side.as_ref()];
    let options = CFDictionary::<CFString, CFType>::from_slices(&keys, &values);
    // SAFETY: the options dictionary holds CFString keys with a CFBoolean or CFNumber value each, as ImageIO documents
    // for these three keys.
    let img = unsafe { source.thumbnail_at_index(0, Some(options.as_opaque())) }?;
    to_rgba(&img)
}

/// Draws a CGImage into an RGBA buffer, then takes the alpha's premultiplication back out.
fn to_rgba(img: &CGImage) -> Option<DynamicImage> {
    let (w, h) = (CGImage::width(Some(img)), CGImage::height(Some(img)));
    if w == 0 || h == 0 {
        return None;
    }
    let stride = w.checked_mul(4)?;
    let mut buf = vec![0u8; stride.checked_mul(h)?];
    // SAFETY: kCGColorSpaceSRGB is a CoreGraphics constant.
    let space = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB }))?;
    let info = CGImageAlphaInfo::PremultipliedLast.0 | CGImageByteOrderInfo::Order32Big.0;
    // SAFETY: `buf` is `stride * h` bytes, 8 bits a component and 4 components a pixel as `info` says, and it outlives
    // the context, which is dropped at the end of this block before `buf` is read.
    {
        let ctx: CFRetained<CGContext> = unsafe {
            CGBitmapContextCreate(
                NonNull::from(buf.as_mut_slice()).cast().as_ptr(),
                w,
                h,
                8,
                stride,
                Some(&space),
                info,
            )
        }?;
        let rect = CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(w as f64, h as f64));
        CGContext::draw_image(Some(&ctx), rect, Some(img));
    }
    for px in buf.as_chunks_mut::<4>().0 {
        let a = u16::from(px[3]);
        if a != 0 && a != 255 {
            for c in &mut px[..3] {
                *c = ((u16::from(*c) * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
    let rgba = RgbaImage::from_raw(u32::try_from(w).ok()?, u32::try_from(h).ok()?, buf)?;
    Some(DynamicImage::ImageRgba8(rgba))
}
