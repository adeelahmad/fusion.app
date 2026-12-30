//! What a button's icon means, for buttons their app gives no name (ADR-218): the icon is compared, as CLIP's picture
//! half sees it, with drawings of common icons whose meaning is known (`data/icons.bin`), and named only when one
//! meaning is clearly the nearest. Comparing with drawings is right far more often than comparing with words.
//!
//! The table is made by `rust/ml/examples/icon_prints.rs` from three open icon sets (Lucide, ISC; Material Design
//! Icons, Apache-2.0; Phosphor, MIT). It holds numbers only, no drawing.

use std::sync::LazyLock;

use image::{DynamicImage, GrayImage, Luma};

use crate::clip;

static TABLE: &[u8] = include_bytes!("../data/icons.bin");
/// A CLIP vector's length.
pub const LONG: usize = 512;
/// How much nearer the best meaning must be than the next one.
pub const CLEARLY: f32 = 0.02;
/// How far from its background a dot must be to belong to the icon.
const STANDS_OUT: i32 = 36;

/// The table: the meanings on its first line, split by `|`, then for each drawing the meaning's number and its vector.
pub struct Known {
    names: Vec<String>,
    all: Vec<(usize, Vec<f32>)>,
}

fn unit(v: &[u8]) -> Vec<f32> {
    let v: Vec<f32> = v.iter().map(|b| f32::from(b.cast_signed())).collect();
    crate::faces::normalize(v)
}

impl Known {
    pub fn read(table: &[u8]) -> Known {
        let at = table.iter().position(|b| *b == b'\n').unwrap_or(0);
        let names = String::from_utf8_lossy(&table[..at])
            .split('|')
            .map(String::from)
            .collect();
        let all = table
            .get(at + 1..)
            .unwrap_or_default()
            .as_chunks::<{ LONG + 1 }>()
            .0
            .iter()
            .map(|r| (usize::from(r[0]), unit(&r[1..])))
            .collect();
        Known { names, all }
    }

    /// The nearest meaning, and how much nearer it is than the next one.
    pub fn nearest(&self, v: &[f32]) -> Option<(&str, f32)> {
        let mut best = vec![f32::MIN; self.names.len()];
        for (n, k) in &self.all {
            let near: f32 = k.iter().zip(v).map(|(a, b)| a * b).sum();
            if let Some(b) = best.get_mut(*n) {
                *b = b.max(near);
            }
        }
        let first = (0..best.len()).max_by(|a, b| best[*a].total_cmp(&best[*b]))?;
        let next = (0..best.len())
            .filter(|i| *i != first)
            .map(|i| best[i])
            .fold(f32::MIN, f32::max);
        Some((self.names[first].as_str(), best[first] - next))
    }
}

/// The icon alone: dark on white whatever the theme, cut to its edges with the same room round it. None when there is
/// nothing on the button, or something too long to be an icon (words).
pub fn alone(img: &DynamicImage) -> Option<DynamicImage> {
    let g = img.to_luma8();
    let (w, h) = g.dimensions();
    if w < 8 || h < 8 {
        return None;
    }
    // (a little in from the edge, where a button's border isn't)
    let (ex, ey) = (w / 16, h / 16);
    let mut edge: Vec<u8> = (ex..w - ex)
        .flat_map(|x| [g.get_pixel(x, ey)[0], g.get_pixel(x, h - 1 - ey)[0]])
        .chain((ey..h - ey).flat_map(|y| [g.get_pixel(ex, y)[0], g.get_pixel(w - 1 - ex, y)[0]]))
        .collect();
    edge.sort_unstable();
    let ground = i32::from(edge[edge.len() / 2]);
    let off = |x: u32, y: u32| (i32::from(g.get_pixel(x, y)[0]) - ground).abs();
    let (mut x0, mut y0, mut x1, mut y1, mut most) = (w, h, 0, 0, 0);
    for y in ey..h - ey {
        for x in ex..w - ex {
            let d = off(x, y);
            if d > STANDS_OUT {
                (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
                most = most.max(d);
            }
        }
    }
    if most == 0 {
        return None;
    }
    let (iw, ih) = (x1 - x0 + 1, y1 - y0 + 1);
    let side = iw.max(ih);
    if side < 8 || (iw > ih * 3 && iw > 40) {
        return None;
    }
    let room = side / 5;
    let full = side + 2 * room;
    let (left, top) = ((full - iw) / 2, (full - ih) / 2);
    let mut out = GrayImage::from_pixel(full, full, Luma([255]));
    for y in 0..ih {
        for x in 0..iw {
            let v = 255 - (off(x0 + x, y0 + y) * 255 / most).clamp(0, 255);
            out.put_pixel(left + x, top + y, Luma([v as u8]));
        }
    }
    Some(DynamicImage::ImageLuma8(out))
}

/// What the icon on this button means ("search", "delete"), when it's clearly one of the known ones.
pub fn name(button: &DynamicImage) -> Option<&'static str> {
    static KNOWN: LazyLock<Known> = LazyLock::new(|| Known::read(TABLE));
    let v = clip::embed_image(&alone(button)?).ok()?;
    KNOWN
        .nearest(&v)
        .filter(|(_, clear)| *clear >= CLEARLY)
        .map(|(n, _)| n)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drawn(ground: u8, ink: u8, at: (u32, u32), size: (u32, u32)) -> DynamicImage {
        let mut g = GrayImage::from_pixel(64, 64, Luma([ground]));
        for y in at.1..at.1 + size.1 {
            for x in at.0..at.0 + size.0 {
                g.put_pixel(x, y, Luma([ink]));
            }
        }
        DynamicImage::ImageLuma8(g)
    }

    #[test]
    fn an_icon_looks_the_same_wherever_it_stands_and_in_both_themes() {
        let a = alone(&drawn(246, 70, (20, 20), (20, 30))).unwrap();
        let b = alone(&drawn(40, 220, (30, 24), (20, 30))).unwrap();
        assert_eq!(a.to_luma8(), b.to_luma8());
        assert_eq!((a.width(), a.height()), (42, 42));
        assert!(alone(&drawn(246, 246, (20, 20), (20, 30))).is_none());
        assert!(alone(&drawn(246, 70, (6, 28), (50, 10))).is_none(), "words");
    }

    #[test]
    fn the_nearest_meaning_and_how_clearly() {
        let mut t = b"search|delete\n".to_vec();
        for n in 0..2u8 {
            t.push(n);
            t.extend((0..LONG).map(|i| if i == usize::from(n) { 127 } else { 0 }));
        }
        let k = Known::read(&t);
        let mut v = vec![0.0; LONG];
        (v[0], v[1]) = (0.6, 0.8);
        let (n, clear) = k.nearest(&v).unwrap();
        assert_eq!(n, "delete");
        assert!((clear - 0.2).abs() < 1e-6);
        // the table that ships has every meaning in it
        let k = Known::read(TABLE);
        assert!(k.names.len() > 60 && k.all.len() >= k.names.len() * 3);
        assert!((0..k.names.len()).all(|n| k.all.iter().any(|(m, _)| *m == n)));
    }
}
