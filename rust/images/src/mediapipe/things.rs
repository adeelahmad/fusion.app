//! Everyday objects with their boxes, two more ways (COCO's 80 kinds, as [`objects`](crate::objects)): RF-DETR
//! Nano, better on small, crowded and half-hidden things, and EfficientDet-Lite0, the small and quick one.

use image::DynamicImage;

use super::{Outside, Region, odd};
use crate::Result;
use crate::infer;
use crate::objects::{COCO, OVERLAP, Object, nms};

/// COCO's 90 numbers for its 80 kinds: these ten stand for nothing.
const GAPS: [usize; 10] = [12, 26, 29, 30, 45, 66, 68, 69, 71, 83];

/// The kind of COCO's number `n` (1 to 90), None for a gap.
fn kind(n: usize) -> Option<&'static str> {
    if n == 0 || GAPS.contains(&n) {
        return None;
    }
    let before = GAPS.iter().filter(|g| **g < n).count();
    COCO.get(n - 1 - before).copied()
}

/// RF-DETR Nano's objects at least `at` sure, the surest first.
pub fn rf_detr(img: &DynamicImage, at: f32) -> Result<Vec<Object>> {
    const ID: &str = "mp-rfdetr";
    const SIDE: usize = 384;
    let img = &img.to_rgb8();
    let input = Region::whole(img).cut(img, SIDE, SIDE, (0.0, 1.0), Outside::Edge);
    let out = infer::run(ID, vec![input])?;
    let named = |part: &str| {
        out.iter()
            .find(|t| t.name.contains(part))
            .map(|t| &t.data)
            .ok_or_else(|| odd(ID))
    };
    let (places, scores, kinds) = (named("location")?, named("score")?, named("category")?);
    let (w, h) = (img.width() as f32, img.height() as f32);
    let found = scores
        .iter()
        .zip(kinds)
        .zip(places.as_chunks::<4>().0)
        .filter(|((s, _), _)| **s >= at)
        .filter_map(|((s, k), b)| {
            Object {
                label: kind(k.round().max(0.0) as usize)?.to_string(),
                score: *s,
                x: b[1] * w,
                y: b[0] * h,
                width: (b[3] - b[1]) * w,
                height: (b[2] - b[0]) * h,
            }
            .inside(w, h)
        })
        .collect();
    Ok(nms(found, 0.7))
}

/// The boxes EfficientDet starts from: on each cell of five grids, three sizes of three shapes (centre x, centre y,
/// width, height, as shares of the picture).
fn starts(side: usize) -> impl Iterator<Item = [f32; 4]> {
    let full = side as f32;
    (3..8).flat_map(move |level| {
        let cell = 1usize << level;
        let n = side.div_ceil(cell);
        (0..n * n * 9).map(move |i| {
            let (place, one) = (i / 9, i % 9);
            let step = cell as f32;
            let size = 3.0 * step * 2f32.powf((one / 3) as f32 / 3.0);
            let wide = [1.0, 2f32.sqrt(), 0.5f32.sqrt()][one % 3];
            [
                ((place % n) as f32 + 0.5) * step / full,
                ((place / n) as f32 + 0.5) * step / full,
                size * wide / full,
                size / wide / full,
            ]
        })
    })
}

/// EfficientDet-Lite0's objects at least `at` sure, the surest first.
pub fn efficient_det(img: &DynamicImage, at: f32) -> Result<Vec<Object>> {
    const ID: &str = "mp-efficientdet";
    const SIDE: usize = 320;
    let img = &img.to_rgb8();
    let input = Region::whole(img).cut(img, SIDE, SIDE, (-1.0, 1.0), Outside::Edge);
    let out = infer::run(ID, vec![input])?;
    let wide = |n: usize| {
        out.iter()
            .find(|t| t.shape.last() == Some(&n))
            .map(|t| &t.data)
            .ok_or_else(|| odd(ID))
    };
    let (scores, moves) = (wide(90)?.as_chunks::<90>().0, wide(4)?.as_chunks::<4>().0);
    let (w, h) = (img.width() as f32, img.height() as f32);
    let found = starts(SIDE)
        .zip(scores.iter().zip(moves))
        .filter_map(|(a, (s, m))| {
            let (k, score) = s
                .iter()
                .copied()
                .enumerate()
                .max_by(|a, b| a.1.total_cmp(&b.1))
                .filter(|(_, v)| *v >= at)?;
            let (cx, cy) = (a[0] + m[1] * a[2], a[1] + m[0] * a[3]);
            let (bw, bh) = (a[2] * m[3].exp(), a[3] * m[2].exp());
            Object {
                label: kind(k + 1)?.to_string(),
                score,
                x: (cx - bw / 2.0) * w,
                y: (cy - bh / 2.0) * h,
                width: bw * w,
                height: bh * h,
            }
            .inside(w, h)
        })
        .collect();
    Ok(nms(found, OVERLAP))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_numbers_name_every_kind_once() {
        let named: Vec<&str> = (0..=91).filter_map(kind).collect();
        assert_eq!(named, COCO);
        assert_eq!((kind(1), kind(90)), (Some("person"), Some("toothbrush")));
    }

    #[test]
    fn a_box_to_start_from_for_every_answer() {
        assert_eq!(starts(320).count(), 19_206);
        let first: Vec<[f32; 4]> = starts(320).take(2).collect();
        assert_eq!(first[0], [0.0125, 0.0125, 0.075, 0.075]);
        assert!((first[1][2] - 0.106).abs() < 1e-3 && (first[1][3] - 0.053).abs() < 1e-3);
    }
}
