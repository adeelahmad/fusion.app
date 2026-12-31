//! macOS's own text recognition (the Vision framework, ADR-166), as a second reader beside [`crate::signs`]: nothing to download,
//! quick, good at handwriting and at photos of signs and pages. It runs on this Mac, with no account and no network.
//! Anywhere else [`here`] says no and callers read with that, so nothing in Fusion needs a Mac.

use std::path::Path;

use crate::ocr::Line;
use crate::{Result, VisionError};

/// Whether this computer has it.
pub fn here() -> bool {
    cfg!(target_os = "macos")
}

/// The lines of text on an image file, in reading order.
pub fn read_file(path: &Path) -> Result<Vec<Line>> {
    let bytes = std::fs::read(path)
        .map_err(|e| VisionError(format!("{} couldn't be read: {e}", path.display())))?;
    read(&bytes)
}

/// The lines of text on an RGB picture (`width * height * 3` bytes).
pub fn read_rgb(rgb: &[u8], (w, h): (u32, u32)) -> Result<Vec<Line>> {
    use image::ImageEncoder;
    use image::codecs::png::{CompressionType, FilterType, PngEncoder};
    let mut png = Vec::new();
    PngEncoder::new_with_quality(&mut png, CompressionType::Fast, FilterType::NoFilter)
        .write_image(rgb, w, h, image::ExtendedColorType::Rgb8)
        .map_err(|e| VisionError(format!("the picture couldn't be used: {e}")))?;
    read(&png)
}

/// Vision's box as Fusion keeps one: it counts from the bottom left, Fusion from the top left.
#[cfg_attr(
    not(any(target_os = "macos", test)),
    expect(dead_code, reason = "only macOS has boxes to turn over")
)]
fn upright(x: f64, y: f64, w: f64, h: f64) -> [f64; 4] {
    let r = |v: f64| (v.clamp(0.0, 1.0) * 10_000.0).round() / 10_000.0;
    let (x0, x1) = (r(x), r(x + w));
    let (y0, y1) = (r(1.0 - y - h), r(1.0 - y));
    [x0, y0, r(x1 - x0), r(y1 - y0)]
}

#[cfg(not(target_os = "macos"))]
fn read(_: &[u8]) -> Result<Vec<Line>> {
    Err(VisionError(
        "Apple's text recognition is only on a Mac".into(),
    ))
}

#[cfg(target_os = "macos")]
fn read(bytes: &[u8]) -> Result<Vec<Line>> {
    use objc2::AnyThread;
    use objc2::rc::{Retained, autoreleasepool};
    use objc2_foundation::{NSArray, NSData, NSDictionary};
    use objc2_vision::{
        VNImageRequestHandler, VNRecognizeTextRequest, VNRequest, VNRequestTextRecognitionLevel,
    };

    autoreleasepool(|_| {
        let request = VNRecognizeTextRequest::new();
        request.setRecognitionLevel(VNRequestTextRecognitionLevel::Accurate);
        request.setUsesLanguageCorrection(true);
        request.setAutomaticallyDetectsLanguage(true);
        let handler = VNImageRequestHandler::initWithData_options(
            VNImageRequestHandler::alloc(),
            &NSData::with_bytes(bytes),
            &NSDictionary::new(),
        );
        let one: Retained<VNRequest> = Retained::into_super(Retained::into_super(request.clone()));
        handler
            .performRequests_error(&NSArray::from_retained_slice(&[one]))
            .map_err(|e| {
                VisionError(format!(
                    "macOS couldn't read the text: {}",
                    e.localizedDescription()
                ))
            })?;
        let mut out = Vec::new();
        for found in request.results().iter().flat_map(|r| r.iter()) {
            let Some(best) = found.topCandidates(1).firstObject() else {
                continue;
            };
            let text = best.string().to_string().trim().to_string();
            if text.is_empty() {
                continue;
            }
            // SAFETY: a plain getter on an observation the request has finished making; it takes no arguments and
            // returns a rectangle by value.
            let b = unsafe { found.boundingBox() };
            out.push(Line {
                text,
                bbox: upright(b.origin.x, b.origin.y, b.size.width, b.size.height),
            });
        }
        Ok(out)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boxes_count_from_the_top() {
        // a line across the top of the picture: Vision's y is measured up from the bottom
        assert_eq!(upright(0.1, 0.9, 0.5, 0.05), [0.1, 0.05, 0.5, 0.05]);
        assert_eq!(upright(-0.01, 0.98, 0.5, 0.05), [0.0, 0.0, 0.49, 0.02]);
    }

    #[test]
    fn only_a_mac_has_it() {
        let white = vec![255u8; 64 * 64 * 3];
        let read = read_rgb(&white, (64, 64));
        assert_eq!(read.is_ok(), here(), "{read:?}");
    }
}
