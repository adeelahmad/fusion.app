//! Making a picture better (ADR-059): larger and sharper with Real-ESRGAN ([`upscale`]), and faces restored with
//! GFPGAN or CodeFormer ([`restore_faces`]). The models run through [`infer`] like the face models (ONNX Runtime in the
//! app, downloaded on first use and pinned by SHA-256 in fusion-ml's `models.rs`); this module only prepares the
//! pixels and puts the results back.
//!
//! - Upscaling works in tiles (a little overlap on each side, dropped again), so a large picture never needs more
//!   memory than one tile; the result is capped at a longest side.
//! - A face is warped onto FFHQ's 512 × 512 template from its five landmarks (the template GFPGAN and CodeFormer
//!   were trained on; facexlib's numbers), restored, and warped back with soft edges, blended by `strength`.
//!
//! Licences (recorded with each model): Real-ESRGAN and GFPGAN are BSD-3-Clause and Apache-2.0; CodeFormer's weights
//! are under the S-Lab License 1.0, non-commercial use only, so it is never the default and the node says so.

use image::{Rgb, RgbImage, imageops};

use crate::faces::{Similarity, bilinear};
use crate::infer::{self, Tensor};
use crate::{Error, Result};

/// Real-ESRGAN x2plus (BSD-3-Clause): twice as large.
pub const UPSCALE_X2: &str = "real-esrgan-x2";
/// Real-ESRGAN x4plus (BSD-3-Clause): four times as large.
pub const UPSCALE_X4: &str = "real-esrgan-x4";
/// GFPGAN v1.4 (Apache-2.0): the default face restorer.
pub const GFPGAN: &str = "gfpgan-1.4";
/// CodeFormer (S-Lab License 1.0: non-commercial use only): only when picked.
pub const CODEFORMER: &str = "codeformer";

/// The side of a face as the restorers take it.
pub const FACE_SIZE: u32 = 512;

/// Where the five landmarks sit in a 512 × 512 FFHQ crop, in YuNet's order (facexlib's `face_template`).
const FFHQ_512: [(f32, f32); 5] = [
    (192.981_38, 239.947_08),
    (318.902_77, 240.193_6),
    (256.634_16, 314.019_35),
    (201.261_17, 371.410_43),
    (313.089_05, 371.151_18),
];

/// The upscaling model for a scale (2 or 4).
pub fn upscale_model(scale: u32) -> Option<&'static str> {
    match scale {
        2 => Some(UPSCALE_X2),
        4 => Some(UPSCALE_X4),
        _ => None,
    }
}

/// How a picture is upscaled.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Upscale {
    /// 2 or 4.
    pub scale: u32,
    /// The side of a tile the model sees at once (before its overlap), in the picture's pixels.
    pub tile: u32,
    /// The overlap on each side of a tile.
    pub pad: u32,
    /// The result's longest side, at most (a larger result is scaled down to it).
    pub max_side: u32,
}

impl Default for Upscale {
    fn default() -> Upscale {
        Upscale {
            scale: 4,
            tile: 192,
            pad: 16,
            max_side: 8192,
        }
    }
}

/// Tiles covering `0..len`: each `(core start, core end, padded start, padded end)`.
fn tiles(len: u32, tile: u32, pad: u32) -> Vec<(u32, u32, u32, u32)> {
    let tile = tile.max(16);
    let mut out = Vec::new();
    let mut a = 0;
    while a < len {
        let b = (a + tile).min(len);
        out.push((a, b, a.saturating_sub(pad), (b + pad).min(len)));
        a = b;
    }
    out
}

/// A region of the picture as the model's input: RGB planes, values `0..1` (or `-1..1` with `signed`), `w` × `h`
/// (past the picture's right or bottom edge, its last column or row is repeated).
fn planes(img: &RgbImage, x0: u32, y0: u32, w: u32, h: u32, signed: bool) -> Vec<f32> {
    let n = (w * h) as usize;
    let (iw, ih) = img.dimensions();
    let mut data = vec![0.0f32; 3 * n];
    for y in 0..h {
        for x in 0..w {
            let p = img.get_pixel((x0 + x).min(iw - 1), (y0 + y).min(ih - 1));
            let i = (y * w + x) as usize;
            for c in 0..3 {
                let v = f32::from(p[c]) / 255.0;
                data[c * n + i] = if signed { v * 2.0 - 1.0 } else { v };
            }
        }
    }
    data
}

fn byte(v: f32) -> u8 {
    (v * 255.0).round().clamp(0.0, 255.0) as u8
}

/// Runs a model: [`infer::run`], or a stand-in in tests.
pub type Run<'a> = &'a dyn Fn(&str, Vec<Tensor>) -> Result<Vec<Tensor>>;

/// The picture made larger and sharper by Real-ESRGAN, tile by tile. `stop` is asked between tiles (true: give up);
/// `done` hears the share finished.
pub fn upscale(
    img: &RgbImage,
    opts: &Upscale,
    stop: &dyn Fn() -> bool,
    done: &dyn Fn(f32),
) -> Result<RgbImage> {
    upscale_with(&infer::run, img, opts, stop, done)
}

/// [`upscale`] with the models run by `run`.
pub fn upscale_with(
    run: Run<'_>,
    img: &RgbImage,
    opts: &Upscale,
    stop: &dyn Fn() -> bool,
    done: &dyn Fn(f32),
) -> Result<RgbImage> {
    let model = upscale_model(opts.scale)
        .ok_or_else(|| Error::unreadable(format!("can't upscale {} times: 2 or 4", opts.scale)))?;
    let (w, h) = img.dimensions();
    if w == 0 || h == 0 {
        return Err(Error::unreadable("the picture is empty"));
    }
    let s = opts.scale;
    let mut out = RgbImage::new(w * s, h * s);
    let (cols, rows) = (tiles(w, opts.tile, opts.pad), tiles(h, opts.tile, opts.pad));
    let total = (cols.len() * rows.len()) as f32;
    let mut finished = 0.0;
    for &(y0, y1, py0, py1) in &rows {
        for &(x0, x1, px0, px1) in &cols {
            if stop() {
                return Err(Error::io("stopped"));
            }
            // (x2plus folds 2 × 2 pixels into channels first: its input's sides must be even)
            let even = |v: u32| if s == 2 { v.div_ceil(2) * 2 } else { v };
            let (pw, ph) = (even(px1 - px0), even(py1 - py0));
            let got = run(
                model,
                vec![Tensor::new(
                    vec![1, 3, ph as usize, pw as usize],
                    planes(img, px0, py0, pw, ph, false),
                )],
            )?;
            let t = got
                .into_iter()
                .next()
                .ok_or_else(|| Error::needs(format!("the {model} model gave nothing back")))?;
            let (ow, oh) = ((pw * s) as usize, (ph * s) as usize);
            if t.shape != [1, 3, oh, ow] || t.data.len() != 3 * ow * oh {
                return Err(Error::needs(format!(
                    "the {model} model gave a {:?} picture for a {pw} × {ph} tile; it should be {s} times larger",
                    t.shape
                )));
            }
            let n = ow * oh;
            for oy in y0 * s..y1 * s {
                for ox in x0 * s..x1 * s {
                    let i = (oy - py0 * s) as usize * ow + (ox - px0 * s) as usize;
                    out.put_pixel(
                        ox,
                        oy,
                        Rgb([
                            byte(t.data[i]),
                            byte(t.data[n + i]),
                            byte(t.data[2 * n + i]),
                        ]),
                    );
                }
            }
            finished += 1.0;
            done(finished / total);
        }
    }
    Ok(fit(out, opts.max_side))
}

/// Scaled down (Lanczos) so its longest side is at most `max_side`.
pub fn fit(img: RgbImage, max_side: u32) -> RgbImage {
    let (w, h) = img.dimensions();
    let longest = w.max(h);
    if max_side == 0 || longest <= max_side {
        return img;
    }
    let k = f64::from(max_side) / f64::from(longest);
    let nw = ((f64::from(w) * k).round() as u32).max(1);
    let nh = ((f64::from(h) * k).round() as u32).max(1);
    imageops::resize(&img, nw, nh, imageops::FilterType::Lanczos3)
}

/// How faces are restored.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Restore {
    /// [`GFPGAN`] or [`CODEFORMER`].
    pub model: &'static str,
    /// CodeFormer's fidelity, 0 (most restored) to 1 (closest to the original).
    pub fidelity: f32,
    /// How much of the restored face replaces the original, 0 to 1.
    pub strength: f32,
}

impl Default for Restore {
    fn default() -> Restore {
        Restore {
            model: GFPGAN,
            fidelity: 0.5,
            strength: 1.0,
        }
    }
}

/// The picture with its faces restored, and each restored face as a 512 × 512 picture (in the order given; None
/// where a face's landmarks couldn't be aligned).
#[derive(Debug, Clone)]
pub struct Restored {
    pub image: RgbImage,
    pub faces: Vec<Option<RgbImage>>,
}

/// The face's aligned 512 × 512 crop and the transform from the picture to it.
fn align(img: &RgbImage, landmarks: &[(f32, f32); 5]) -> Option<(RgbImage, Similarity)> {
    let to_crop = Similarity::estimate(landmarks, &FFHQ_512)?;
    let inv = to_crop.inverse()?;
    let crop = RgbImage::from_fn(FACE_SIZE, FACE_SIZE, |u, v| {
        let (x, y) = inv.apply((u as f32 + 0.5, v as f32 + 0.5));
        let p = bilinear(img.width(), img.height(), x - 0.5, y - 0.5, |sx, sy| {
            let p = img.get_pixel(sx, sy);
            [f32::from(p[0]), f32::from(p[1]), f32::from(p[2])]
        });
        Rgb(p.map(|c| c.round().clamp(0.0, 255.0) as u8))
    });
    Some((crop, to_crop))
}

/// How much of the restored face shows at `(u, v)` in the crop: all of it inside, fading to none over the outer
/// tenth (so no seam shows).
fn mask(u: f32, v: f32) -> f32 {
    let side = FACE_SIZE as f32;
    let edge = u.min(v).min(side - u).min(side - v);
    let t = (edge / (side * 0.1)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Runs the restorer on an aligned crop.
fn restore_crop(run: Run<'_>, crop: &RgbImage, opts: &Restore) -> Result<RgbImage> {
    let size = FACE_SIZE as usize;
    let mut inputs = vec![Tensor::new(
        vec![1, 3, size, size],
        planes(crop, 0, 0, FACE_SIZE, FACE_SIZE, true),
    )];
    if opts.model == CODEFORMER {
        inputs[0].name = "input".into();
        inputs.push(Tensor {
            name: "weight".into(),
            shape: Vec::new(),
            data: vec![opts.fidelity.clamp(0.0, 1.0)],
        });
    }
    let got = run(opts.model, inputs)?;
    let t = got
        .into_iter()
        .next()
        .ok_or_else(|| Error::needs(format!("the {} model gave nothing back", opts.model)))?;
    let n = size * size;
    if t.data.len() != 3 * n {
        return Err(Error::needs(format!(
            "the {} model gave a {:?} picture; it should be 3 × 512 × 512",
            opts.model, t.shape
        )));
    }
    let px = |v: f32| ((v.clamp(-1.0, 1.0) + 1.0) * 127.5).round() as u8;
    Ok(RgbImage::from_fn(FACE_SIZE, FACE_SIZE, |x, y| {
        let i = y as usize * size + x as usize;
        Rgb([px(t.data[i]), px(t.data[n + i]), px(t.data[2 * n + i])])
    }))
}

/// Pastes a restored crop back into the picture through `to_crop`, with soft edges, `strength` of it.
fn paste(img: &mut RgbImage, restored: &RgbImage, to_crop: &Similarity, strength: f32) {
    let Some(inv) = to_crop.inverse() else {
        return;
    };
    let side = FACE_SIZE as f32;
    let corners = [(0.0, 0.0), (side, 0.0), (0.0, side), (side, side)].map(|c| inv.apply(c));
    let (w, h) = (img.width() as f32, img.height() as f32);
    let lo = |f: fn(&(f32, f32)) -> f32, max: f32| {
        corners
            .iter()
            .map(f)
            .fold(f32::INFINITY, f32::min)
            .floor()
            .clamp(0.0, max) as u32
    };
    let hi = |f: fn(&(f32, f32)) -> f32, max: f32| {
        corners
            .iter()
            .map(f)
            .fold(f32::NEG_INFINITY, f32::max)
            .ceil()
            .clamp(0.0, max) as u32
    };
    let (x0, x1) = (lo(|c| c.0, w), hi(|c| c.0, w));
    let (y0, y1) = (lo(|c| c.1, h), hi(|c| c.1, h));
    let strength = strength.clamp(0.0, 1.0);
    for y in y0..y1 {
        for x in x0..x1 {
            let (u, v) = to_crop.apply((x as f32 + 0.5, y as f32 + 0.5));
            if !(u > 0.0 && v > 0.0 && u < side && v < side) {
                continue;
            }
            let m = mask(u, v) * strength;
            if m <= 0.0 {
                continue;
            }
            let r = bilinear(FACE_SIZE, FACE_SIZE, u - 0.5, v - 0.5, |sx, sy| {
                let p = restored.get_pixel(sx, sy);
                [f32::from(p[0]), f32::from(p[1]), f32::from(p[2])]
            });
            let p = img.get_pixel_mut(x, y);
            for c in 0..3 {
                let mixed = f32::from(p[c]) * (1.0 - m) + r[c] * m;
                p[c] = mixed.round().clamp(0.0, 255.0) as u8;
            }
        }
    }
}

/// The picture with each face (by its five landmarks, in the picture's pixels) restored. `stop` is asked between
/// faces; `done` hears the share finished.
pub fn restore_faces(
    img: &RgbImage,
    faces: &[[(f32, f32); 5]],
    opts: &Restore,
    stop: &dyn Fn() -> bool,
    done: &dyn Fn(f32),
) -> Result<Restored> {
    restore_faces_with(&infer::run, img, faces, opts, stop, done)
}

/// [`restore_faces`] with the models run by `run`.
pub fn restore_faces_with(
    run: Run<'_>,
    img: &RgbImage,
    faces: &[[(f32, f32); 5]],
    opts: &Restore,
    stop: &dyn Fn() -> bool,
    done: &dyn Fn(f32),
) -> Result<Restored> {
    if opts.model != GFPGAN && opts.model != CODEFORMER {
        return Err(Error::unreadable(format!(
            "{} isn't a face restorer: {GFPGAN} or {CODEFORMER}",
            opts.model
        )));
    }
    let mut out = img.clone();
    let mut crops = Vec::with_capacity(faces.len());
    for (i, l) in faces.iter().enumerate() {
        if stop() {
            return Err(Error::io("stopped"));
        }
        let Some((crop, to_crop)) = align(img, l) else {
            crops.push(None);
            continue;
        };
        let restored = restore_crop(run, &crop, opts)?;
        paste(&mut out, &restored, &to_crop, opts.strength);
        crops.push(Some(restored));
        done((i + 1) as f32 / faces.len() as f32);
    }
    Ok(Restored {
        image: out,
        faces: crops,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Stand-in models: the upscalers repeat each pixel (nearest neighbour); the restorers give back a flat grey
    /// face (CodeFormer insists on its `weight`).
    fn stand_in(id: &str, inputs: Vec<Tensor>) -> Result<Vec<Tensor>> {
        let up = |s: usize| {
            let t = &inputs[0];
            let (h, w) = (t.shape[2], t.shape[3]);
            let (oh, ow) = (h * s, w * s);
            let mut d = vec![0.0; 3 * oh * ow];
            for c in 0..3 {
                for y in 0..oh {
                    for x in 0..ow {
                        d[c * oh * ow + y * ow + x] = t.data[c * h * w + (y / s) * w + x / s];
                    }
                }
            }
            Ok(vec![Tensor::new(vec![1, 3, oh, ow], d)])
        };
        let grey = || {
            Ok(vec![Tensor::new(
                vec![1, 3, 512, 512],
                vec![0.0; 3 * 512 * 512],
            )])
        };
        match id {
            // (as the real x2plus: odd sides can't be folded)
            "real-esrgan-x2" if inputs[0].shape[2] % 2 == 1 || inputs[0].shape[3] % 2 == 1 => {
                Err(Error::needs("x2plus takes even sides"))
            }
            "real-esrgan-x2" => up(2),
            "real-esrgan-x4" => up(4),
            "gfpgan-1.4" => grey(),
            "codeformer" => match inputs.iter().find(|t| t.name == "weight") {
                Some(w) if w.shape.is_empty() && w.data.len() == 1 => grey(),
                _ => Err(Error::needs("codeformer needs its weight")),
            },
            _ => Err(Error::needs(format!("no model {id}"))),
        }
    }

    fn picture(w: u32, h: u32) -> RgbImage {
        RgbImage::from_fn(w, h, |x, y| {
            Rgb([
                (x * 7 % 256) as u8,
                (y * 5 % 256) as u8,
                ((x + y) % 256) as u8,
            ])
        })
    }

    #[test]
    fn tiles_cover_every_pixel_once_with_overlap() {
        let t = tiles(500, 192, 16);
        assert_eq!(
            t,
            vec![(0, 192, 0, 208), (192, 384, 176, 400), (384, 500, 368, 500)]
        );
        assert_eq!(tiles(10, 192, 16), vec![(0, 10, 0, 10)]);
        assert!(tiles(0, 192, 16).is_empty());
    }

    #[test]
    fn upscaling_in_tiles_is_seamless() {
        let img = picture(301, 157);
        for scale in [2, 4] {
            let opts = Upscale {
                scale,
                tile: 64,
                pad: 8,
                max_side: 0,
            };
            let out = upscale_with(&stand_in, &img, &opts, &|| false, &|_| {}).unwrap();
            assert_eq!(out.dimensions(), (301 * scale, 157 * scale));
            for (x, y, p) in out.enumerate_pixels() {
                assert_eq!(
                    p,
                    img.get_pixel(x / scale, y / scale),
                    "{scale}x at {x},{y}"
                );
            }
        }
        assert!(
            upscale_with(
                &stand_in,
                &img,
                &Upscale {
                    scale: 3,
                    ..Upscale::default()
                },
                &|| false,
                &|_| {}
            )
            .is_err()
        );
        assert!(upscale_with(&stand_in, &img, &Upscale::default(), &|| true, &|_| {}).is_err());
    }

    #[test]
    fn a_large_result_is_fitted_to_the_longest_side() {
        let out = upscale_with(
            &stand_in,
            &picture(300, 100),
            &Upscale {
                scale: 4,
                tile: 128,
                pad: 8,
                max_side: 600,
            },
            &|| false,
            &|_| {},
        )
        .unwrap();
        assert_eq!(out.dimensions(), (600, 200));
    }

    #[test]
    fn a_face_is_restored_in_place_and_the_rest_left_alone() {
        let img = RgbImage::from_pixel(400, 400, Rgb([250, 10, 10]));
        // landmarks of a face about 130 pixels wide in the middle
        let l = FFHQ_512.map(|(x, y)| (x * 0.5 + 72.0, y * 0.5 + 72.0));
        let done = std::cell::Cell::new(0.0);
        let r = restore_faces_with(
            &stand_in,
            &img,
            &[l],
            &Restore::default(),
            &|| false,
            &|f| done.set(f),
        )
        .unwrap();
        assert_eq!(done.get(), 1.0);
        assert_eq!(r.faces.len(), 1);
        assert_eq!(r.faces[0].as_ref().unwrap().dimensions(), (512, 512));
        // the middle of the face is the stand-in's grey; a corner of the picture is untouched
        let mid = r.image.get_pixel(200, 200);
        assert!(
            (i32::from(mid[0]) - 128).abs() <= 1 && (i32::from(mid[1]) - 128).abs() <= 1,
            "{mid:?}"
        );
        assert_eq!(r.image.get_pixel(5, 5), &Rgb([250, 10, 10]));
        // half strength: half way
        let half = Restore {
            strength: 0.5,
            ..Restore::default()
        };
        let r = restore_faces_with(&stand_in, &img, &[l], &half, &|| false, &|_| {}).unwrap();
        let p = r.image.get_pixel(200, 200);
        assert!((i32::from(p[0]) - 189).abs() <= 2, "{p:?}");
    }

    #[test]
    fn codeformer_gets_its_fidelity_and_unknown_models_are_refused() {
        let img = picture(300, 300);
        let l = FFHQ_512.map(|(x, y)| (x * 0.4 + 40.0, y * 0.4 + 40.0));
        let cf = Restore {
            model: CODEFORMER,
            fidelity: 0.7,
            strength: 1.0,
        };
        assert!(restore_faces_with(&stand_in, &img, &[l], &cf, &|| false, &|_| {}).is_ok());
        let bad = Restore {
            model: "nope",
            ..Restore::default()
        };
        assert!(restore_faces_with(&stand_in, &img, &[l], &bad, &|| false, &|_| {}).is_err());
        // landmarks all in one spot can't be aligned: no crop, picture unchanged
        let r = restore_faces_with(
            &stand_in,
            &img,
            &[[(5.0, 5.0); 5]],
            &Restore::default(),
            &|| false,
            &|_| {},
        )
        .unwrap();
        assert!(r.faces[0].is_none());
        assert_eq!(r.image, img);
    }

    #[test]
    fn the_mask_is_full_inside_and_fades_at_the_edges() {
        assert_eq!(mask(256.0, 256.0), 1.0);
        assert_eq!(mask(0.0, 256.0), 0.0);
        let m = mask(25.6, 256.0);
        assert!(m > 0.4 && m < 0.6, "{m}");
    }
}
