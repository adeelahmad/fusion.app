//! Cut-outs without a prompt (people, hair, clothes, twenty everyday things) and with one: strokes drawn over a
//! thing, and over what isn't it (MagicTouch).

use image::{DynamicImage, RgbImage};

use super::{Outside, Region, odd, output};
use crate::Result;
use crate::infer::{self, Tensor};
use crate::masks::Mask;

/// The longest side a mask is kept at.
const LONG: u32 = 1024;

/// What to cut out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scene {
    /// Everyone, from what is behind them.
    People,
    /// As `People`, for wide pictures; quicker.
    PeopleWide,
    /// Hair, skin of the face and of the body, clothes, and what else a person has on, each on its own.
    Parts,
    Hair,
    /// Twenty everyday things (Pascal VOC's: people, cars, cats, chairs...).
    Things,
}

const PARTS: &[&str] = &[
    "background",
    "hair",
    "body skin",
    "face skin",
    "clothes",
    "accessories",
];
const THINGS: &[&str] = &[
    "background",
    "aeroplane",
    "bicycle",
    "bird",
    "boat",
    "bottle",
    "bus",
    "car",
    "cat",
    "chair",
    "cow",
    "dining table",
    "dog",
    "horse",
    "motorbike",
    "person",
    "potted plant",
    "sheep",
    "sofa",
    "train",
    "television",
];

struct Model {
    id: &'static str,
    width: usize,
    height: usize,
    range: (f32, f32),
    classes: &'static [&'static str],
}

impl Scene {
    pub fn named(s: &str) -> Scene {
        match s {
            "people-wide" => Scene::PeopleWide,
            "parts" => Scene::Parts,
            "hair" => Scene::Hair,
            "things" => Scene::Things,
            _ => Scene::People,
        }
    }

    /// The name the masks are stored under.
    pub fn model_name(self) -> &'static str {
        match self {
            Scene::People => "mediapipe-selfie",
            Scene::PeopleWide => "mediapipe-selfie-landscape",
            Scene::Parts => "mediapipe-selfie-multiclass",
            Scene::Hair => "mediapipe-hair",
            Scene::Things => "deeplab-v3",
        }
    }

    fn model(self) -> Model {
        let of = |id, width, height, range, classes| Model {
            id,
            width,
            height,
            range,
            classes,
        };
        match self {
            Scene::People => of("mp-people", 256, 256, (0.0, 1.0), &["person"]),
            Scene::PeopleWide => of("mp-people-wide", 256, 144, (0.0, 1.0), &["person"]),
            Scene::Parts => of("mp-parts", 256, 256, (-1.0, 1.0), PARTS),
            Scene::Hair => of("mp-hair", 512, 512, (0.0, 1.0), &["background", "hair"]),
            Scene::Things => of("mp-things", 257, 257, (-1.0, 1.0), THINGS),
        }
    }
}

/// The size a mask over the picture is kept at.
fn kept(img: &RgbImage) -> (usize, usize) {
    let (w, h) = img.dimensions();
    let k = (f64::from(LONG) / f64::from(w.max(h).max(1))).min(1.0);
    let side = |v: u32| ((f64::from(v) * k).round() as usize).max(1);
    (side(w), side(h))
}

/// One channel of a model's answer (`w` × `h`, `k` channels) at a place in it (0 to 1 both ways), between pixels.
fn at(v: &[f32], (w, h): (usize, usize), (k, c): (usize, usize), x: f32, y: f32) -> f32 {
    let (x, y) = (x * w as f32 - 0.5, y * h as f32 - 0.5);
    let (x0, y0) = (x.floor(), y.floor());
    let (fx, fy) = (x - x0, y - y0);
    let px = |x: f32, y: f32| {
        let x = (x.max(0.0) as usize).min(w - 1);
        let y = (y.max(0.0) as usize).min(h - 1);
        v[(y * w + x) * k + c]
    };
    px(x0, y0) * (1.0 - fx) * (1.0 - fy)
        + px(x0 + 1.0, y0) * fx * (1.0 - fy)
        + px(x0, y0 + 1.0) * (1.0 - fx) * fy
        + px(x0 + 1.0, y0 + 1.0) * fx * fy
}

/// A one-channel answer over a region of the picture as a mask of the whole picture: on where above `over`. An
/// empty mask when nothing is.
pub(crate) fn paste(
    img: &RgbImage,
    region: Region,
    v: &[f32],
    w: usize,
    h: usize,
    over: f32,
) -> Mask {
    let size = kept(img);
    let (kx, ky) = (
        img.width() as f32 / size.0 as f32,
        img.height() as f32 / size.1 as f32,
    );
    let mut rows = Vec::with_capacity(size.0 * size.1);
    for y in 0..size.1 {
        for x in 0..size.0 {
            let (u, t) = region.into((x as f32 + 0.5) * kx, (y as f32 + 0.5) * ky);
            let inside = (0.0..1.0).contains(&u) && (0.0..1.0).contains(&t);
            rows.push(inside && at(v, (w, h), (1, 0), u, t) > over);
        }
    }
    Mask::of("person", 1.0, &rows, size).unwrap_or(Mask {
        label: "person".into(),
        score: 0.0,
        bbox: [0.0; 4],
        area: 0.0,
        size,
        counts: vec![(size.0 * size.1) as u32],
    })
}

/// The picture's cut-outs, one a class that covers at least `least` of it; the background is left out.
pub fn scene(img: &DynamicImage, scene: Scene, least: f32) -> Result<Vec<Mask>> {
    let img = &img.to_rgb8();
    let m = scene.model();
    let whole = Region::whole(img);
    let mut input = whole.cut(img, m.width, m.height, m.range, Outside::Edge);
    if scene == Scene::Hair {
        // (its fourth channel is the last frame's hair: none here)
        input = Tensor::new(
            vec![1, m.height, m.width, 4],
            input
                .data
                .chunks(3)
                .flat_map(|p| [p[0], p[1], p[2], 0.0])
                .collect(),
        );
    }
    let out = infer::run(m.id, vec![input])?;
    let k = m.classes.len();
    let v = &output(&out, m.id, m.width * m.height * k)?.data;
    if k == 1 {
        let mask = paste(img, whole, v, m.width, m.height, 0.5);
        return Ok(if mask.area >= least.max(f32::MIN_POSITIVE) {
            vec![mask]
        } else {
            Vec::new()
        });
    }
    let size = kept(img);
    let mut best = Vec::with_capacity(size.0 * size.1);
    let mut p = vec![0.0f32; k];
    for y in 0..size.1 {
        for x in 0..size.0 {
            let (u, t) = (
                (x as f32 + 0.5) / size.0 as f32,
                (y as f32 + 0.5) / size.1 as f32,
            );
            for (c, p) in p.iter_mut().enumerate() {
                *p = at(v, (m.width, m.height), (k, c), u, t);
            }
            let (c, top) = p
                .iter()
                .copied()
                .enumerate()
                .max_by(|a, b| a.1.total_cmp(&b.1))
                .unwrap_or((0, 0.0));
            let all: f32 = p.iter().map(|v| (v - top).exp()).sum();
            best.push((c, 1.0 / all));
        }
    }
    Ok((1..k)
        .filter_map(|c| {
            let rows: Vec<bool> = best.iter().map(|b| b.0 == c).collect();
            let n = rows.iter().filter(|v| **v).count().max(1);
            let sure: f32 = best.iter().filter(|b| b.0 == c).map(|b| b.1).sum();
            Mask::of(m.classes[c], sure / n as f32, &rows, size)
        })
        .filter(|m| m.area >= least)
        .collect())
}

/// A stroke: places along it (0 to 1 across and down the picture; one place is a dot), and whether it is on the
/// thing or on what isn't it.
#[derive(Debug, Clone, PartialEq)]
pub struct Stroke {
    pub on: bool,
    pub places: Vec<(f32, f32)>,
}

const ENCODER: &str = "mp-touch/interactive_segmentation_encoder.int8.tflite";
const DECODER: &str = "mp-touch/interactive_segmentation_decoder.int8.tflite";
/// The name such cut-outs are stored under.
pub const TOUCH_NAME: &str = "magictouch";
const TOUCH: usize = 768;

/// How wide half a stroke is drawn, of the 768 the model looks at.
const STROKE: f32 = 8.0;

/// The strokes drawn as the decoder takes them: those on the thing in its first channel, the others in its second.
fn drawn(strokes: &[Stroke]) -> Vec<f32> {
    let mut v = vec![0.0f32; TOUCH * TOUCH * 3];
    let side = TOUCH as f32;
    for s in strokes {
        let c = usize::from(!s.on);
        let ends: Vec<_> = s.places.iter().map(|p| (p.0 * side, p.1 * side)).collect();
        let pairs = ends.windows(2).map(|w| (w[0], w[1]));
        let dot = ends.first().map(|p| (*p, *p));
        for (a, b) in dot.into_iter().chain(pairs) {
            let (dx, dy) = (b.0 - a.0, b.1 - a.1);
            let long = dx * dx + dy * dy;
            let lo = |p: f32, q: f32| (p.min(q) - STROKE).clamp(0.0, side - 1.0) as usize;
            let hi = |p: f32, q: f32| (p.max(q) + STROKE + 1.0).clamp(0.0, side) as usize;
            for y in lo(a.1, b.1)..hi(a.1, b.1) {
                for x in lo(a.0, b.0)..hi(a.0, b.0) {
                    let (px, py) = (x as f32 + 0.5 - a.0, y as f32 + 0.5 - a.1);
                    let t = if long > 0.0 {
                        ((px * dx + py * dy) / long).clamp(0.0, 1.0)
                    } else {
                        0.0
                    };
                    if (px - t * dx).hypot(py - t * dy) <= STROKE {
                        v[(y * TOUCH + x) * 3 + c] = 1.0;
                    }
                }
            }
        }
    }
    v
}

/// The thing under the strokes cut out, called `label` (None when the model finds nothing there).
pub fn touched(img: &DynamicImage, strokes: &[Stroke], label: &str) -> Result<Option<Mask>> {
    let img = &img.to_rgb8();
    let whole = Region::whole(img);
    let seen = infer::run(
        ENCODER,
        vec![whole.cut(img, TOUCH, TOUCH, (0.0, 1.0), Outside::Edge)],
    )?;
    let named = |name: &str, shape: Vec<usize>, data: Vec<f32>| Tensor {
        name: name.into(),
        shape,
        data,
    };
    let mut inputs = vec![named("input_21", vec![1, TOUCH, TOUCH, 3], drawn(strokes))];
    for (i, t) in seen.into_iter().enumerate() {
        inputs.push(named(&format!("input_{}", 22 + i), t.shape, t.data));
    }
    let out = infer::run(DECODER, inputs)?;
    let v = &out.first().ok_or_else(|| odd(DECODER))?.data;
    if v.len() != TOUCH * TOUCH {
        return Err(odd(DECODER));
    }
    let mut mask = paste(img, whole, v, TOUCH, TOUCH, 0.5);
    mask.label = label.to_string();
    let sure: Vec<f32> = v.iter().copied().filter(|p| *p > 0.5).collect();
    mask.score = sure.iter().sum::<f32>() / sure.len().max(1) as f32;
    Ok((mask.area > 0.0).then_some(mask))
}
