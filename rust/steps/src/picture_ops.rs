//! Picture operations as atomic nodes (ADR-087), from the owner's video-analysis scripts. No model:
//!
//! - `image.boxes` (derive): the boxes another node found (objects, faces, codes, text) drawn on the picture.
//! - `image.resize` (derive): the picture smaller (and as JPEG at a quality, or PNG), kept beside it.
//! - `image.segments` (extract): the picture cut into regions of like colour (SLIC superpixels), each with its box,
//!   share and mean colour, and a picture of the regions.
//! - `image.corners` (extract): corners (Harris), where edges meet: how busy or textured a picture is, and points a
//!   later node can follow.

use std::path::Path;
use std::sync::Arc;

use fusion_flow::step::{
    Class, Inputs, NewDerivative, NewFacts, Step, StepCtx, StepOutputs, StepSpec,
};
use fusion_flow::{FactSource, Port, PortType, Role, StepError};
use fusion_images::image::{
    DynamicImage, GrayImage, ImageFormat, Rgb, RgbImage, imageops::FilterType,
};
use serde_json::{Value, json};

use crate::image::{GROUP, first_frame, image_in, images, picture};
use crate::meta::blocking;

pub fn steps() -> Vec<Arc<dyn Step>> {
    vec![
        Arc::new(Boxes::new()),
        Arc::new(Resize::new()),
        Arc::new(Segments::new()),
        Arc::new(Corners::new()),
    ]
}

fn key_of(inputs: &Inputs) -> String {
    inputs
        .get("image")
        .and_then(|v| v.get("derivative"))
        .and_then(|d| d.get("key"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

fn image_ref(kind: &str, key: &str) -> Value {
    json!({"derivative": {"kind": kind, "key": key}})
}

fn save(
    img: &DynamicImage,
    file: &Path,
    format: ImageFormat,
    quality: u8,
) -> Result<(), StepError> {
    if let Some(d) = file.parent() {
        std::fs::create_dir_all(d)
            .map_err(|e| StepError::transient(format!("the work folder: {e}")))?;
    }
    let f = std::fs::File::create(file)
        .map_err(|e| StepError::transient(format!("the picture: {e}")))?;
    let mut w = std::io::BufWriter::new(f);
    match format {
        ImageFormat::Jpeg => {
            let enc =
                fusion_images::image::codecs::jpeg::JpegEncoder::new_with_quality(&mut w, quality);
            img.to_rgb8()
                .write_with_encoder(enc)
                .map_err(|e| StepError::transient(format!("the picture: {e}")))
        }
        _ => img
            .write_to(&mut w, format)
            .map_err(|e| StepError::transient(format!("the picture: {e}"))),
    }
}

// ------------------------------------------------------------------------------------------------ image.boxes

/// A colour for a label: the same label always the same colour.
pub fn label_colour(label: &str) -> Rgb<u8> {
    const PALETTE: [[u8; 3]; 10] = [
        [230, 25, 75],
        [60, 180, 75],
        [255, 225, 25],
        [0, 130, 200],
        [245, 130, 48],
        [145, 30, 180],
        [70, 240, 240],
        [240, 50, 230],
        [210, 245, 60],
        [250, 190, 212],
    ];
    let h = label
        .bytes()
        .fold(5381u32, |h, b| h.wrapping_mul(33) ^ u32::from(b));
    Rgb(PALETTE[h as usize % PALETTE.len()])
}

/// Draws each `(label, [x, y, w, h])` (fractions) as a rectangle `thick` pixels wide.
pub fn draw_boxes(img: &mut RgbImage, boxes: &[(String, [f64; 4])], thick: u32) {
    let (w, h) = (img.width(), img.height());
    if w == 0 || h == 0 {
        return;
    }
    for (label, b) in boxes {
        let c = label_colour(label);
        let px = |f: f64, side: u32| {
            ((f.clamp(0.0, 1.0) * f64::from(side)).round() as u32).min(side - 1)
        };
        let (x0, y0) = (px(b[0], w), px(b[1], h));
        let (x1, y1) = (px(b[0] + b[2], w), px(b[1] + b[3], h));
        for t in 0..thick {
            for x in x0..=x1 {
                for y in [y0.saturating_add(t).min(h - 1), y1.saturating_sub(t)] {
                    img.put_pixel(x, y, c);
                }
            }
            for y in y0..=y1 {
                for x in [x0.saturating_add(t).min(w - 1), x1.saturating_sub(t)] {
                    img.put_pixel(x, y, c);
                }
            }
        }
    }
}

/// Boxes from a detections input: `[{label, box}]` (or `{items: [...]}`), each label (`text` for OCR lines).
pub fn boxes_of(v: Option<&Value>) -> Vec<(String, [f64; 4])> {
    let list = match v {
        Some(Value::Array(a)) => a.clone(),
        Some(o) => o
            .get("items")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default(),
        None => Vec::new(),
    };
    list.iter()
        .filter_map(|d| {
            let b = d.get("box")?.as_array()?;
            if b.len() != 4 {
                return None;
            }
            let mut out = [0.0; 4];
            for (i, x) in b.iter().enumerate() {
                out[i] = x.as_f64()?;
            }
            let label = d
                .get("label")
                .or_else(|| d.get("name"))
                .and_then(Value::as_str)
                .unwrap_or("found")
                .to_string();
            Some((label, out))
        })
        .collect()
}

/// `image.boxes`: what was found drawn on the picture.
pub struct Boxes {
    spec: StepSpec,
}

impl Boxes {
    pub fn new() -> Boxes {
        Boxes {
            spec: StepSpec::new("image.boxes", 1, Class::Cpu)
                .title("Draw boxes")
                .doc(
                    "Draws the boxes another node found (Objects, Find in picture, Faces, Barcodes, Read text) on a \
                     copy of the picture, a colour per kind, to check what was found or to share it. The picture \
                     itself is never changed.",
                )
                .group(GROUP)
                .role(Role::Derive)
                .input(image_in())
                .input(Port::new("detections", PortType::Detections).doc("[{label, box}]"))
                .output(Port::new("image", PortType::Image).doc("the picture with its boxes"))
                .params(json!({
                    "type": "object",
                    "properties": {
                        "thick": {"type": "integer", "minimum": 1, "maximum": 20, "default": 3, "title": "Line (px)"}
                    }
                }))
                .accepts(images()),
        }
    }
}

impl Default for Boxes {
    fn default() -> Boxes {
        Boxes::new()
    }
}

#[async_trait::async_trait]
impl Step for Boxes {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let thick = u32::try_from(ctx.params.get("thick").and_then(Value::as_u64).unwrap_or(3))
            .unwrap_or(3)
            .clamp(1, 20);
        let boxes = boxes_of(inputs.get("detections"));
        let key = key_of(&inputs);
        let path = picture(&ctx, &inputs)?;
        let img = first_frame(&ctx, path).await?;
        let file = ctx.work_dir.join("boxed.jpg");
        let to = file.clone();
        let n = boxes.len();
        blocking(&ctx, move || {
            let mut rgb = img.to_rgb8();
            draw_boxes(&mut rgb, &boxes, thick);
            save(&DynamicImage::ImageRgb8(rgb), &to, ImageFormat::Jpeg, 90)
        })
        .await?;
        let mut out = StepOutputs::default();
        out.derivatives.push(NewDerivative {
            kind: "boxed".into(),
            key: key.clone(),
            mime: Some("image/jpeg".into()),
            file: Some(file),
            data: Some(json!({"boxes": n})),
            ..NewDerivative::default()
        });
        Ok(out.value("image", image_ref("boxed", &key)))
    }
}

// ------------------------------------------------------------------------------------------------ image.resize

/// The size a picture `w` x `h` becomes with its longer side at most `max_px` (never larger).
pub fn fit(w: u32, h: u32, max_px: u32) -> (u32, u32) {
    let long = w.max(h);
    if long <= max_px || long == 0 {
        return (w, h);
    }
    let s = f64::from(max_px) / f64::from(long);
    (
        ((f64::from(w) * s).round() as u32).max(1),
        ((f64::from(h) * s).round() as u32).max(1),
    )
}

/// `image.resize`: a smaller copy.
pub struct Resize {
    spec: StepSpec,
}

impl Resize {
    pub fn new() -> Resize {
        Resize {
            spec: StepSpec::new("image.resize", 1, Class::Cpu)
                .title("Resize")
                .doc(
                    "A smaller copy of the picture, its longer side at most so many pixels, as JPEG at a quality or \
                     as PNG: lighter pictures for a dataset, a model or sharing. The picture itself is kept as it is.",
                )
                .group(GROUP)
                .role(Role::Derive)
                .input(image_in())
                .output(Port::new("image", PortType::Image).doc("the smaller copy"))
                .params(json!({
                    "type": "object",
                    "properties": {
                        "max_px": {"type": "integer", "minimum": 16, "maximum": 16384, "default": 1280, "title": "Longest side (px)"},
                        "format": {"type": "string", "enum": ["jpeg", "png"], "default": "jpeg", "title": "As"},
                        "quality": {"type": "integer", "minimum": 10, "maximum": 100, "default": 80, "title": "JPEG quality"}
                    }
                }))
                .accepts(images()),
        }
    }
}

impl Default for Resize {
    fn default() -> Resize {
        Resize::new()
    }
}

#[async_trait::async_trait]
impl Step for Resize {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let max_px = u32::try_from(
            ctx.params
                .get("max_px")
                .and_then(Value::as_u64)
                .unwrap_or(1280),
        )
        .unwrap_or(1280)
        .clamp(16, 16384);
        let quality = u8::try_from(
            ctx.params
                .get("quality")
                .and_then(Value::as_u64)
                .unwrap_or(80),
        )
        .unwrap_or(80)
        .clamp(10, 100);
        let png = ctx.params.get("format").and_then(Value::as_str) == Some("png");
        let key = key_of(&inputs);
        let path = picture(&ctx, &inputs)?;
        let img = first_frame(&ctx, path).await?;
        let (name, mime, format) = if png {
            ("resized.png", "image/png", ImageFormat::Png)
        } else {
            ("resized.jpg", "image/jpeg", ImageFormat::Jpeg)
        };
        let file = ctx.work_dir.join(name);
        let to = file.clone();
        let (w, h) = blocking(&ctx, move || {
            let (w, h) = fit(img.width(), img.height(), max_px);
            let small = if (w, h) == (img.width(), img.height()) {
                img
            } else {
                img.resize_exact(w, h, FilterType::Lanczos3)
            };
            save(&small, &to, format, quality)?;
            Ok((w, h))
        })
        .await?;
        let mut out = StepOutputs::default();
        out.derivatives.push(NewDerivative {
            kind: "resized".into(),
            key: key.clone(),
            mime: Some(mime.into()),
            file: Some(file),
            data: Some(json!({"width": w, "height": h})),
            ..NewDerivative::default()
        });
        Ok(out.value("image", image_ref("resized", &key)))
    }
}

// ------------------------------------------------------------------------------------------------ image.segments

fn srgb_to_linear(c: f64) -> f64 {
    let c = c / 255.0;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// CIE L*a*b* of an sRGB pixel (D65).
pub fn lab(p: [u8; 3]) -> [f64; 3] {
    let (r, g, b) = (
        srgb_to_linear(f64::from(p[0])),
        srgb_to_linear(f64::from(p[1])),
        srgb_to_linear(f64::from(p[2])),
    );
    let x = (0.4124 * r + 0.3576 * g + 0.1805 * b) / 0.950_47;
    let y = 0.2126 * r + 0.7152 * g + 0.0722 * b;
    let z = (0.0193 * r + 0.1192 * g + 0.9505 * b) / 1.088_83;
    let f = |t: f64| {
        if t > 0.008_856 {
            t.cbrt()
        } else {
            7.787 * t + 16.0 / 116.0
        }
    };
    let (fx, fy, fz) = (f(x), f(y), f(z));
    [116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz)]
}

/// One region: its label, pixels, box (pixels: x0, y0, x1, y1 inclusive) and mean colour.
#[derive(Clone, Debug, PartialEq)]
pub struct Region {
    pub pixels: usize,
    pub bbox: [u32; 4],
    pub rgb: [u8; 3],
}

/// SLIC superpixels (Achanta et al. 2012): about `n` regions of like colour, `compactness` trading colour for
/// shape; `iterations` rounds of k-means in (L, a, b, x, y), then stray pixels joined to a neighbour. The label of
/// every pixel (row by row) and the regions, by label.
pub fn slic(
    img: &RgbImage,
    n: usize,
    compactness: f64,
    iterations: usize,
) -> (Vec<usize>, Vec<Region>) {
    let (w, h) = (img.width() as usize, img.height() as usize);
    if w == 0 || h == 0 || n == 0 {
        return (Vec::new(), Vec::new());
    }
    let labs: Vec<[f64; 3]> = img.pixels().map(|p| lab(p.0)).collect();
    let s = ((w * h) as f64 / n as f64).sqrt().max(1.0);
    let step = s.round().max(1.0) as usize;
    // centres: [l, a, b, x, y]
    let mut centres: Vec<[f64; 5]> = Vec::new();
    let mut y = step / 2;
    while y < h {
        let mut x = step / 2;
        while x < w {
            let c = labs[y * w + x];
            centres.push([c[0], c[1], c[2], x as f64, y as f64]);
            x += step;
        }
        y += step;
    }
    let mut labels = vec![usize::MAX; w * h];
    let m2 = (compactness / s).powi(2);
    for _ in 0..iterations.max(1) {
        let mut dist = vec![f64::INFINITY; w * h];
        for (k, c) in centres.iter().enumerate() {
            let (cx, cy) = (c[3] as isize, c[4] as isize);
            let r = (2 * step) as isize;
            for yy in (cy - r).max(0)..(cy + r).min(h as isize) {
                for xx in (cx - r).max(0)..(cx + r).min(w as isize) {
                    let i = yy as usize * w + xx as usize;
                    let p = labs[i];
                    let dc = (p[0] - c[0]).powi(2) + (p[1] - c[1]).powi(2) + (p[2] - c[2]).powi(2);
                    let ds = (xx as f64 - c[3]).powi(2) + (yy as f64 - c[4]).powi(2);
                    let d = dc + ds * m2;
                    if d < dist[i] {
                        dist[i] = d;
                        labels[i] = k;
                    }
                }
            }
        }
        let mut sums = vec![[0.0f64; 6]; centres.len()];
        for (i, &l) in labels.iter().enumerate() {
            if l == usize::MAX {
                continue;
            }
            let p = labs[i];
            let s = &mut sums[l];
            s[0] += p[0];
            s[1] += p[1];
            s[2] += p[2];
            s[3] += (i % w) as f64;
            s[4] += (i / w) as f64;
            s[5] += 1.0;
        }
        for (c, s) in centres.iter_mut().zip(&sums) {
            if s[5] > 0.0 {
                *c = [
                    s[0] / s[5],
                    s[1] / s[5],
                    s[2] / s[5],
                    s[3] / s[5],
                    s[4] / s[5],
                ];
            }
        }
    }
    // connectivity: each 4-connected piece smaller than a quarter of a cell joins the label of a neighbour
    let min_size = (step * step / 4).max(1);
    let mut out = vec![usize::MAX; w * h];
    let mut next = 0usize;
    let mut stack = Vec::new();
    for start in 0..w * h {
        if out[start] != usize::MAX {
            continue;
        }
        let want = labels[start];
        let mut piece = vec![start];
        out[start] = next;
        stack.push(start);
        let mut adjacent = None;
        while let Some(i) = stack.pop() {
            let (x, y) = (i % w, i / w);
            let mut near = Vec::with_capacity(4);
            if x > 0 {
                near.push(i - 1);
            }
            if x + 1 < w {
                near.push(i + 1);
            }
            if y > 0 {
                near.push(i - w);
            }
            if y + 1 < h {
                near.push(i + w);
            }
            for j in near {
                if out[j] == usize::MAX && labels[j] == want {
                    out[j] = next;
                    piece.push(j);
                    stack.push(j);
                } else if out[j] != usize::MAX && out[j] != next {
                    adjacent = Some(out[j]);
                }
            }
        }
        match adjacent {
            Some(a) if piece.len() < min_size => {
                for i in piece {
                    out[i] = a;
                }
            }
            _ => next += 1,
        }
    }
    let mut acc = vec![(0usize, [u32::MAX, u32::MAX, 0u32, 0u32], [0u64; 3]); next];
    for (i, &l) in out.iter().enumerate() {
        let (x, y) = ((i % w) as u32, (i / w) as u32);
        let p = img.as_raw();
        let a = &mut acc[l];
        a.0 += 1;
        a.1 = [a.1[0].min(x), a.1[1].min(y), a.1[2].max(x), a.1[3].max(y)];
        for c in 0..3 {
            a.2[c] += u64::from(p[i * 3 + c]);
        }
    }
    // labels renumbered so every label in use is 0..k
    let mut renum = vec![usize::MAX; next];
    let mut regions = Vec::new();
    for (l, a) in acc.iter().enumerate() {
        if a.0 == 0 {
            continue;
        }
        renum[l] = regions.len();
        let mean = |c: usize| u8::try_from(a.2[c] / a.0 as u64).unwrap_or(u8::MAX);
        regions.push(Region {
            pixels: a.0,
            bbox: a.1,
            rgb: [mean(0), mean(1), mean(2)],
        });
    }
    let labels = out.into_iter().map(|l| renum[l]).collect();
    (labels, regions)
}

/// The regions as a picture: every pixel its region's mean colour.
pub fn regions_picture(w: u32, h: u32, labels: &[usize], regions: &[Region]) -> RgbImage {
    let mut img = RgbImage::new(w, h);
    for (i, p) in img.pixels_mut().enumerate() {
        if let Some(r) = labels.get(i).and_then(|l| regions.get(*l)) {
            *p = Rgb(r.rgb);
        }
    }
    img
}

/// `image.segments`: regions of like colour.
pub struct Segments {
    spec: StepSpec,
}

impl Segments {
    pub fn new() -> Segments {
        Segments {
            spec: StepSpec::new("image.segments", 1, Class::Cpu)
                .title("Regions")
                .doc(
                    "Cuts the picture into regions of like colour (SLIC superpixels, no model): each with its box, \
                     its share of the picture and its mean colour, and a picture of the regions. A first step for \
                     masks, labelling and finding the parts of a screen.",
                )
                .group(GROUP)
                .role(Role::Extract)
                .input(image_in())
                .output(Port::new("detections", PortType::Detections).doc("[{label, box, share, rgb}]"))
                .output(Port::new("image", PortType::Image).doc("the regions, each its mean colour"))
                .output(Port::new("facts", PortType::Facts).doc("segments: how many"))
                .params(json!({
                    "type": "object",
                    "properties": {
                        "regions": {"type": "integer", "minimum": 2, "maximum": 2000, "default": 100, "title": "About how many"},
                        "compactness": {"type": "number", "minimum": 0.1, "maximum": 100, "default": 10, "title": "Compactness"},
                        "max_px": {"type": "integer", "minimum": 32, "maximum": 2048, "default": 320, "title": "Worked on at (px)"}
                    }
                }))
                .accepts(images()),
        }
    }
}

impl Default for Segments {
    fn default() -> Segments {
        Segments::new()
    }
}

#[async_trait::async_trait]
impl Step for Segments {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let n = usize::try_from(
            ctx.params
                .get("regions")
                .and_then(Value::as_u64)
                .unwrap_or(100),
        )
        .unwrap_or(100)
        .clamp(2, 2000);
        let compactness = ctx
            .params
            .get("compactness")
            .and_then(Value::as_f64)
            .unwrap_or(10.0)
            .clamp(0.1, 100.0);
        let max_px = u32::try_from(
            ctx.params
                .get("max_px")
                .and_then(Value::as_u64)
                .unwrap_or(320),
        )
        .unwrap_or(320)
        .clamp(32, 2048);
        let key = key_of(&inputs);
        let path = picture(&ctx, &inputs)?;
        let img = first_frame(&ctx, path).await?;
        let file = ctx.work_dir.join("segments.png");
        let to = file.clone();
        let (items, count) = blocking(&ctx, move || {
            let (w, h) = fit(img.width(), img.height(), max_px);
            let small = img.resize_exact(w, h, FilterType::Triangle).to_rgb8();
            let (labels, regions) = slic(&small, n, compactness, 10);
            save(&DynamicImage::ImageRgb8(regions_picture(w, h, &labels, &regions)), &to, ImageFormat::Png, 0)?;
            let total = (w * h).max(1) as f64;
            let r4 = |x: f64| (x * 10_000.0).round() / 10_000.0;
            let items: Vec<Value> = regions
                .iter()
                .enumerate()
                .map(|(i, r)| {
                    let b = r.bbox;
                    json!({
                        "label": format!("region {}", i + 1),
                        "box": [r4(f64::from(b[0]) / f64::from(w)), r4(f64::from(b[1]) / f64::from(h)),
                                r4(f64::from(b[2] - b[0] + 1) / f64::from(w)), r4(f64::from(b[3] - b[1] + 1) / f64::from(h))],
                        "share": r4(r.pixels as f64 / total),
                        "rgb": format!("#{:02x}{:02x}{:02x}", r.rgb[0], r.rgb[1], r.rgb[2]),
                    })
                })
                .collect();
            let count = items.len();
            Ok((items, count))
        })
        .await?;
        let facts = json!({"segments": count});
        let mut out = StepOutputs::default();
        out.derivatives.push(NewDerivative {
            kind: "segments".into(),
            key: key.clone(),
            mime: Some("image/png".into()),
            file: Some(file),
            data: Some(json!({"items": items})),
            ..NewDerivative::default()
        });
        out.facts.push(NewFacts {
            source: FactSource::Derived,
            data: facts.clone(),
            confidence: None,
        });
        Ok(out
            .value("detections", Value::Array(items))
            .value("image", image_ref("segments", &key))
            .value("facts", facts))
    }
}

// ------------------------------------------------------------------------------------------------ image.corners

/// Harris corners of a grey picture: `(x, y, response)` of the strongest, at least `min_distance` pixels apart, a
/// response over `rel` of the strongest, at most `max`, strongest first.
pub fn harris(
    g: &GrayImage,
    k: f64,
    rel: f64,
    min_distance: u32,
    max: usize,
) -> Vec<(u32, u32, f64)> {
    let (w, h) = (g.width() as usize, g.height() as usize);
    if w < 5 || h < 5 {
        return Vec::new();
    }
    let px = |x: usize, y: usize| f64::from(g.as_raw()[y * w + x]);
    let mut ixx = vec![0.0; w * h];
    let mut iyy = vec![0.0; w * h];
    let mut ixy = vec![0.0; w * h];
    for y in 1..h - 1 {
        for x in 1..w - 1 {
            let gx = (px(x + 1, y - 1) + 2.0 * px(x + 1, y) + px(x + 1, y + 1))
                - (px(x - 1, y - 1) + 2.0 * px(x - 1, y) + px(x - 1, y + 1));
            let gy = (px(x - 1, y + 1) + 2.0 * px(x, y + 1) + px(x + 1, y + 1))
                - (px(x - 1, y - 1) + 2.0 * px(x, y - 1) + px(x + 1, y - 1));
            let i = y * w + x;
            ixx[i] = gx * gx;
            iyy[i] = gy * gy;
            ixy[i] = gx * gy;
        }
    }
    let mut r = vec![0.0; w * h];
    let mut top = 0.0f64;
    for y in 2..h - 2 {
        for x in 2..w - 2 {
            let (mut a, mut b, mut c) = (0.0, 0.0, 0.0);
            for dy in 0..3 {
                for dx in 0..3 {
                    let i = (y + dy - 1) * w + (x + dx - 1);
                    a += ixx[i];
                    b += iyy[i];
                    c += ixy[i];
                }
            }
            let v = a * b - c * c - k * (a + b) * (a + b);
            r[y * w + x] = v;
            top = top.max(v);
        }
    }
    if top <= 0.0 {
        return Vec::new();
    }
    let mut cand: Vec<(u32, u32, f64)> = Vec::new();
    for y in 2..h - 2 {
        for x in 2..w - 2 {
            let v = r[y * w + x];
            if v <= top * rel {
                continue;
            }
            let peak = (y - 1..=y + 1).all(|yy| (x - 1..=x + 1).all(|xx| r[yy * w + xx] <= v));
            if peak {
                cand.push((x as u32, y as u32, v));
            }
        }
    }
    cand.sort_by(|a, b| b.2.total_cmp(&a.2));
    let mut kept: Vec<(u32, u32, f64)> = Vec::new();
    let d2 = u64::from(min_distance) * u64::from(min_distance);
    for c in cand {
        if kept.len() >= max {
            break;
        }
        let far = kept.iter().all(|k| {
            let (dx, dy) = (u64::from(k.0.abs_diff(c.0)), u64::from(k.1.abs_diff(c.1)));
            dx * dx + dy * dy >= d2
        });
        if far {
            kept.push(c);
        }
    }
    kept
}

/// `image.corners`: where edges meet.
pub struct Corners {
    spec: StepSpec,
}

impl Corners {
    pub fn new() -> Corners {
        Corners {
            spec: StepSpec::new("image.corners", 1, Class::Cpu)
                .title("Corners")
                .doc(
                    "Finds corners, where edges meet (Harris; no model): how busy or textured a picture is (a blank \
                     wall has few, a page of text many), and points a later node can follow from frame to frame.",
                )
                .group(GROUP)
                .role(Role::Extract)
                .input(image_in())
                .output(Port::new("points", PortType::Json).doc("[[x, y]] as fractions of the picture"))
                .output(Port::new("facts", PortType::Facts).doc("corners: how many"))
                .params(json!({
                    "type": "object",
                    "properties": {
                        "max": {"type": "integer", "minimum": 1, "maximum": 5000, "default": 500, "title": "At most"},
                        "min_distance": {"type": "integer", "minimum": 1, "maximum": 100, "default": 5, "title": "Apart (px)"},
                        "max_px": {"type": "integer", "minimum": 32, "maximum": 4096, "default": 512, "title": "Worked on at (px)"}
                    }
                }))
                .accepts(images()),
        }
    }
}

impl Default for Corners {
    fn default() -> Corners {
        Corners::new()
    }
}

#[async_trait::async_trait]
impl Step for Corners {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let get = |k: &str, or: u64| ctx.params.get(k).and_then(Value::as_u64).unwrap_or(or);
        let max = usize::try_from(get("max", 500))
            .unwrap_or(500)
            .clamp(1, 5000);
        let min_distance = u32::try_from(get("min_distance", 5))
            .unwrap_or(5)
            .clamp(1, 100);
        let max_px = u32::try_from(get("max_px", 512))
            .unwrap_or(512)
            .clamp(32, 4096);
        let path = picture(&ctx, &inputs)?;
        let img = first_frame(&ctx, path).await?;
        let points = blocking(&ctx, move || {
            let (w, h) = fit(img.width(), img.height(), max_px);
            let g = img.resize_exact(w, h, FilterType::Triangle).to_luma8();
            let r4 = |x: f64| (x * 10_000.0).round() / 10_000.0;
            Ok(harris(&g, 0.04, 0.01, min_distance, max)
                .into_iter()
                .map(|(x, y, _)| {
                    json!([
                        r4(f64::from(x) / f64::from(w)),
                        r4(f64::from(y) / f64::from(h))
                    ])
                })
                .collect::<Vec<Value>>())
        })
        .await?;
        let facts = json!({"corners": points.len()});
        let mut out = StepOutputs::default();
        out.facts.push(NewFacts {
            source: FactSource::Derived,
            data: facts.clone(),
            confidence: None,
        });
        Ok(out
            .value("points", Value::Array(points))
            .value("facts", facts))
    }
}
