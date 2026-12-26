//! What is behind cut-outs changed: cleared away, blurred, or painted one colour. No model: it takes the masks other
//! steps made.

use image::{DynamicImage, Rgba, RgbaImage, imageops};

use crate::masks::Mask;

/// What becomes of the background.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Behind {
    /// See-through.
    Clear,
    /// Blurred, this share of the picture's shorter side.
    Blur(f32),
    /// One colour.
    Colour([u8; 3]),
}

/// How much of each pixel (0 to 1) the cut-outs cover, their edges softened over about a pixel of the mask.
fn cover(masks: &[Mask], width: u32, height: u32) -> Vec<f32> {
    let (w, h) = (width as usize, height as usize);
    let mut all = vec![0.0f32; w * h];
    for m in masks {
        let (mw, mh) = m.size;
        if mw == 0 || mh == 0 {
            continue;
        }
        let rows = m.decode();
        // a mask as large as the picture is softened over a pixel each way; a smaller one by being stretched
        let soft = (mw >= w && mh >= h).then_some(0.5f32);
        let at = |x: usize, y: usize| f32::from(u8::from(rows[y.min(mh - 1) * mw + x.min(mw - 1)]));
        let between = |fx: f32, fy: f32| {
            let (fx, fy) = (fx.max(0.0), fy.max(0.0));
            let (x, y) = (fx as usize, fy as usize);
            let (tx, ty) = (fx - x as f32, fy - y as f32);
            let top = at(x, y) * (1.0 - tx) + at(x + 1, y) * tx;
            let low = at(x, y + 1) * (1.0 - tx) + at(x + 1, y + 1) * tx;
            top * (1.0 - ty) + low * ty
        };
        for y in 0..h {
            for x in 0..w {
                let fx = (x as f32 + 0.5) * mw as f32 / w as f32 - 0.5;
                let fy = (y as f32 + 0.5) * mh as f32 / h as f32 - 0.5;
                let v = match soft {
                    Some(d) => {
                        (between(fx - d, fy - d)
                            + between(fx + d, fy - d)
                            + between(fx - d, fy + d)
                            + between(fx + d, fy + d))
                            / 4.0
                    }
                    None => between(fx, fy),
                };
                let a = &mut all[y * w + x];
                *a = a.max(v);
            }
        }
    }
    all
}

/// The picture with what isn't in any of the cut-outs changed.
pub fn change(img: &DynamicImage, masks: &[Mask], to: Behind) -> RgbaImage {
    let mut out = img.to_rgba8();
    let (w, h) = out.dimensions();
    let keep = cover(masks, w, h);
    let soft = match to {
        Behind::Blur(share) => {
            // (blurred small and stretched back: the same look, much quicker)
            let reach = (share.clamp(0.001, 0.2) * w.min(h) as f32).max(1.0);
            let less = (reach / 4.0).max(1.0);
            let small = |n: u32| ((n as f32 / less).round() as u32).max(1);
            let little = imageops::resize(&out, small(w), small(h), imageops::FilterType::Triangle);
            let little = imageops::blur(&little, reach / less);
            Some(imageops::resize(
                &little,
                w,
                h,
                imageops::FilterType::Triangle,
            ))
        }
        _ => None,
    };
    for ((x, y, p), k) in out.enumerate_pixels_mut().zip(&keep) {
        let other = match (to, &soft) {
            (Behind::Colour([r, g, b]), _) => Rgba([r, g, b, 255]),
            (_, Some(s)) => *s.get_pixel(x, y),
            _ => {
                p.0[3] = (f32::from(p.0[3]) * k).round() as u8;
                continue;
            }
        };
        for c in 0..4 {
            p.0[c] = (f32::from(p.0[c]) * k + f32::from(other.0[c]) * (1.0 - k)).round() as u8;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_is_behind_changes() {
        let mut img = RgbaImage::from_pixel(40, 20, Rgba([0, 0, 200, 255]));
        for y in 0..20 {
            for x in 0..20 {
                img.put_pixel(x, y, Rgba([200, 0, 0, 255]));
            }
        }
        let img = DynamicImage::ImageRgba8(img);
        // the left half, as a mask half the picture's size
        let rows: Vec<bool> = (0..200).map(|i| i % 20 < 10).collect();
        let m = [Mask::of("thing", 1.0, &rows, (20, 10)).unwrap()];
        let clear = change(&img, &m, Behind::Clear);
        assert_eq!(clear.get_pixel(5, 10).0, [200, 0, 0, 255]);
        assert_eq!(clear.get_pixel(35, 10).0[3], 0);
        let green = change(&img, &m, Behind::Colour([0, 255, 0]));
        assert_eq!(green.get_pixel(5, 10).0, [200, 0, 0, 255]);
        assert_eq!(green.get_pixel(35, 10).0, [0, 255, 0, 255]);
        let blur = change(&img, &m, Behind::Blur(0.2));
        assert_eq!(blur.get_pixel(5, 10).0, [200, 0, 0, 255]);
        assert!(
            blur.get_pixel(22, 10).0[0] > 20,
            "no red has run into the blue"
        );
    }
}
