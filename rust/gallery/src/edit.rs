//! How a picture is shown: a few numbers kept beside it. The file is never changed, so any of it can be taken back at
//! any time, and the picture keeps its tags, people and links.

use fusion_images::image::{DynamicImage, Rgb, RgbImage, imageops};
use serde::{Deserialize, Serialize};

/// Everything is optional; the default is the picture as it was taken.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Edit {
    /// Quarter turns to the right, 0 to 3.
    pub turn: u8,
    /// Left and right swapped.
    pub flip: bool,
    /// Degrees to the right, -45 to 45; the corners that would be empty are cut off.
    pub angle: f32,
    /// What's kept, as parts of the turned picture: left, top, width, height, each 0 to 1.
    pub crop: Option<[f32; 4]>,
    /// Darkest to black and brightest to white.
    pub auto: bool,
    /// -100 to 100 each; 0 leaves it.
    pub light: f32,
    pub contrast: f32,
    pub colour: f32,
    pub warmth: f32,
    /// Black and white.
    pub grey: bool,
}

impl Edit {
    /// What was asked for, with each number inside its range.
    pub fn tidy(mut self) -> Edit {
        let to = |v: f32, most: f32| {
            if v.is_finite() {
                v.clamp(-most, most)
            } else {
                0.0
            }
        };
        self.turn %= 4;
        self.angle = to(self.angle, 45.0);
        for v in [
            &mut self.light,
            &mut self.contrast,
            &mut self.colour,
            &mut self.warmth,
        ] {
            *v = to(*v, 100.0);
        }
        self.crop = self.crop.and_then(|[x, y, w, h]| {
            if ![x, y, w, h].iter().all(|v| v.is_finite()) {
                return None;
            }
            let (x, y) = (x.clamp(0.0, 0.99), y.clamp(0.0, 0.99));
            let (w, h) = (w.clamp(0.01, 1.0 - x), h.clamp(0.01, 1.0 - y));
            // (all of it is no crop at all)
            (w < 0.999 || h < 0.999).then_some([x, y, w, h])
        });
        self
    }

    /// Whether it leaves the picture as it was taken.
    pub fn nothing(&self) -> bool {
        *self == Edit::default()
    }

    /// How large the picture must be read for the result to have `side` pixels a side (0: full size).
    pub fn reads(&self, side: u32) -> u32 {
        let part = self.crop.map_or(1.0, |c| c[2].min(c[3]));
        let turned = if self.angle == 0.0 { 1.0 } else { 0.6 };
        let need = f64::from(side) / f64::from(part * turned);
        if side == 0 || need > 8000.0 {
            0
        } else {
            need.ceil() as u32
        }
    }

    pub fn apply(&self, img: DynamicImage) -> DynamicImage {
        let mut img = match self.turn {
            1 => img.rotate90(),
            2 => img.rotate180(),
            3 => img.rotate270(),
            _ => img,
        };
        if self.flip {
            img = img.fliph();
        }
        if self.angle != 0.0 {
            img = DynamicImage::ImageRgb8(straighten(&img.to_rgb8(), self.angle));
        }
        if let Some([x, y, w, h]) = self.crop {
            let (iw, ih) = (img.width() as f32, img.height() as f32);
            let at = |v: f32, of: f32| (v * of).round() as u32;
            img = img.crop_imm(at(x, iw), at(y, ih), at(w, iw).max(1), at(h, ih).max(1));
        }
        if !self.recolours() {
            return img;
        }
        let mut rgb = img.to_rgb8();
        self.recolour(&mut rgb);
        DynamicImage::ImageRgb8(rgb)
    }

    fn recolours(&self) -> bool {
        self.auto
            || self.grey
            || [self.light, self.contrast, self.colour, self.warmth]
                .iter()
                .any(|v| *v != 0.0)
    }

    fn recolour(&self, img: &mut RgbImage) {
        let (low, high) = if self.auto { levels(img) } else { (0.0, 1.0) };
        let light = self.light / 100.0;
        let contrast = self.contrast / 100.0;
        let warmth = self.warmth / 100.0 * 0.12;
        // one table a channel: levels, warmth, light (a curve that keeps black black and white white), contrast
        let table = |gain: f32| -> [f32; 256] {
            std::array::from_fn(|i| {
                let mut v = ((i as f32 / 255.0 - low) / (high - low)).clamp(0.0, 1.0);
                v = (v * gain).min(1.0);
                v = v.powf((-light * 0.9).exp2());
                // (an S-shaped curve through the middle; the other way round it flattens)
                let s = v * v * (3.0 - 2.0 * v);
                if contrast >= 0.0 {
                    v + (s - v) * contrast * 1.4
                } else {
                    v + (0.5 - v) * -contrast * 0.6
                }
                .clamp(0.0, 1.0)
            })
        };
        let tables = [table(1.0 + warmth), table(1.0), table(1.0 - warmth)];
        let keep = if self.grey {
            0.0
        } else {
            1.0 + self.colour / 100.0
        };
        for p in img.pixels_mut() {
            let c: [f32; 3] = std::array::from_fn(|k| tables[k][usize::from(p.0[k])]);
            let grey = 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
            p.0 = c.map(|v| ((grey + (v - grey) * keep).clamp(0.0, 1.0) * 255.0).round() as u8);
        }
    }
}

/// Where the darkest and brightest half percent of a picture lie. A picture of the night stays one: it moves at most a
/// quarter of the way.
fn levels(img: &RgbImage) -> (f32, f32) {
    let mut count = [0u64; 256];
    for p in img.pixels() {
        let [r, g, b] = p.0.map(u32::from);
        count[((r * 54 + g * 183 + b * 19) >> 8).min(255) as usize] += 1;
    }
    let few = u64::from(img.width()) * u64::from(img.height()) / 200;
    let past = |it: Vec<usize>| {
        let mut n = 0;
        let at = it.into_iter().find(|i| {
            n += count[*i];
            n > few
        });
        at.unwrap_or_default() as f32 / 255.0
    };
    let low = past((0..256).collect()).min(0.25);
    let high = past((0..256).rev().collect()).max(0.75);
    (low, high)
}

/// Turned by a few degrees about its middle, and cut to the largest picture of the same shape with no empty corner.
fn straighten(img: &RgbImage, degrees: f32) -> RgbImage {
    let (w, h) = (img.width() as f32, img.height() as f32);
    let (sin, cos) = degrees.to_radians().sin_cos();
    let part = (w / (w * cos + h * sin.abs())).min(h / (w * sin.abs() + h * cos));
    let (nw, nh) = (((w * part) as u32).max(1), ((h * part) as u32).max(1));
    let (cx, cy) = ((w - 1.0) / 2.0, (h - 1.0) / 2.0);
    let (ox, oy) = ((nw - 1) as f32 / 2.0, (nh - 1) as f32 / 2.0);
    RgbImage::from_fn(nw, nh, |x, y| {
        let (dx, dy) = (x as f32 - ox, y as f32 - oy);
        let (sx, sy) = (cx + dx * cos + dy * sin, cy - dx * sin + dy * cos);
        imageops::interpolate_bilinear(img, sx.clamp(0.0, w - 1.0), sy.clamp(0.0, h - 1.0))
            .unwrap_or(Rgb([0; 3]))
    })
}
