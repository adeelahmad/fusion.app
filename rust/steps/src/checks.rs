//! Quick checks by hand (ADR-179, the page `/check`): what a workflow does with a file, done with something pasted.
//! Nothing here is kept.
//!
//! - `POST /api/compare {a, b}`: how alike two things are, each `{text | image | sound}`, by EmbeddingGemma 2.
//! - `POST /api/tone {text, model?}`: how positive or negative an English text reads, sentence by sentence.
//! - `POST /api/photo {image, kind?, rules?, quick?}`: whether a picture would do as a passport or badge photo: what
//!   can be measured (one face, straight, eyes open, plain background, light, sharp), then rules in plain words. Gives
//!   the part of the picture to keep. The face is measured, never recognised.

use std::sync::Arc;
use std::time::Instant;

use fusion_config::PyError;
use fusion_images::image::{DynamicImage, GrayImage, imageops};
use fusion_images::mediapipe::cutouts::{self, Scene};
use fusion_images::mediapipe::face::{self, MOVEMENTS, Mesh, Range};
use fusion_ml::laya;
use fusion_reads::api::{Api, Reply, Request};
use fusion_resources::model::{json_text, py_of_json};
use pycompat::Py;
use serde_json::{Value, json};

use crate::decide::{self, About, Answer, By, Question, about_of, cache_of, round, text_of};

pub const ROUTES: [&str; 3] = ["POST /api/compare", "POST /api/tone", "POST /api/photo"];

/// The most rules in plain words of one picture.
const RULES: usize = 20;
/// The longest text whose tone is read, in letters.
const TONE_READS: usize = 20_000;

/// The routes of this, answered; None for any other (`fusion_reads::api::Extra`).
pub fn route(api: &Arc<Api>, route: &str, req: &Request) -> Option<fusion_config::Result<Reply>> {
    let act: fn(&Arc<Api>, &Value) -> Result<Value, PyError> = match route {
        "POST /api/compare" => compare,
        "POST /api/tone" => |_, v| tone(v),
        "POST /api/photo" => photo,
        _ => return None,
    };
    Some((|| {
        let body: Value = serde_json::from_str(&json_text(&Py::Dict(req.json()?))?)
            .map_err(|e| bad(format!("the request: {e}")))?;
        let began = Instant::now();
        let mut out = act(api, &body)?;
        out["ms"] = json!(began.elapsed().as_millis() as u64);
        Ok(Reply::ok(py_of_json(&out)))
    })())
}

fn bad(m: impl Into<String>) -> PyError {
    PyError::new("ValueError", m.into())
}

fn failed(m: impl ToString) -> PyError {
    PyError::new("RuntimeError", m.to_string())
}

// ------------------------------------------------------------------------------------------------ how alike

/// How close two things of these kinds are when they have nothing to do with each other, and when they are the same,
/// measured on the model's own pictures and short texts: two texts are never far apart, and a text and its picture
/// never come as close as two texts do.
fn span(a: &About, b: &About) -> (f64, f64) {
    match (a, b) {
        (About::Text(_), About::Text(_)) => (0.72, 0.95),
        (About::Picture(_), About::Picture(_)) | (About::Sound(_), About::Sound(_)) => (0.65, 0.97),
        _ => (0.62, 0.78),
    }
}

fn compare(api: &Arc<Api>, body: &Value) -> Result<Value, PyError> {
    let cache = cache_of(api);
    let one = |k: &str| {
        about_of(&body[k])
            .map_err(bad)?
            .ok_or_else(|| bad(format!("{k}: a text, or an image or sound as a data URL")))
    };
    let (a, b) = (one("a")?, one("b")?);
    let vectors = |v: &About| match v {
        About::Text(t) => decide::embed_for("sentence similarity", &cache, &decide::stretches(t)),
        v => decide::vectors(&cache, v),
    };
    let (x, y) = (
        vectors(&a).map_err(|e| failed(e.0))?,
        vectors(&b).map_err(|e| failed(e.0))?,
    );
    // (of a long text or sound, the closest part)
    let score = x
        .iter()
        .flat_map(|x| y.iter().map(move |y| decide::dot(x, y)))
        .fold(-1.0, f64::max);
    let (low, high) = span(&a, &b);
    let alike = ((score - low) / (high - low)).clamp(0.0, 1.0);
    let say = match alike {
        v if v >= 0.85 => "Nearly the same",
        v if v >= 0.6 => "Much alike",
        v if v >= 0.3 => "Something in common",
        _ => "Not alike",
    };
    Ok(
        json!({"score": round(score), "alike": round(alike), "say": say, "model": "embeddinggemma-2"}),
    )
}

// ------------------------------------------------------------------------------------------------ tone

fn tone(body: &Value) -> Result<Value, PyError> {
    let text = text_of(&body["text"]);
    if text.is_empty() {
        return Err(bad("text: what to read the tone of"));
    }
    if text.chars().count() > TONE_READS {
        return Err(bad(format!("text: up to {TONE_READS} letters at once")));
    }
    let (model, name) = match body["model"].as_str().unwrap_or("mobilebert") {
        "words" => (None, "vader"),
        "average" => (
            Some(fusion_ml::sentiment::BY_WORDS),
            fusion_ml::sentiment::BY_WORDS,
        ),
        _ => (
            Some(fusion_ml::sentiment::MODEL_NAME),
            fusion_ml::sentiment::MODEL_NAME,
        ),
    };
    let (all, each) = match model {
        Some(m) => crate::words::model_feeling(&text, m).map_err(|e| failed(e.message))?,
        None => crate::words::text_feeling(&text),
    };
    let sentences: Vec<Value> = each
        .iter()
        .map(|(s, f)| json!({"text": s, "label": f.label(), "positive": f.positive, "negative": f.negative}))
        .collect();
    Ok(
        json!({"label": all.label(), "positive": all.positive, "negative": all.negative, "sentences": sentences, "model": name}),
    )
}

// ------------------------------------------------------------------------------------------------ a photo for a document

/// What a photo is for: its shape, and how much of its height the head takes (chin to crown).
struct Kind {
    id: &'static str,
    /// Width over height.
    shape: f64,
    head: f64,
    /// The fewest pixels from top to bottom: 300 dots an inch at the printed size.
    tall: u32,
    /// A document is strict about the pose and what is behind; a badge isn't.
    strict: bool,
}

const KINDS: [Kind; 3] = [
    Kind {
        id: "passport",
        shape: 35.0 / 45.0,
        head: 0.73,
        tall: 531,
        strict: true,
    },
    Kind {
        id: "square",
        shape: 1.0,
        head: 0.6,
        tall: 600,
        strict: true,
    },
    Kind {
        id: "badge",
        shape: 1.0,
        head: 0.55,
        tall: 300,
        strict: false,
    },
];

/// One thing asked of a photo.
pub struct Check {
    pub id: &'static str,
    pub name: &'static str,
    /// What to do about it; None: it's right.
    pub fix: Option<String>,
}

fn check(id: &'static str, name: &'static str, ok: bool, fix: impl Into<String>) -> Check {
    Check {
        id,
        name,
        fix: (!ok).then(|| fix.into()),
    }
}

/// A part of a picture, in its pixels; it may lie partly outside.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Part {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

/// The part to keep: the head as tall as the kind wants, in the middle, with a little more room under it than over.
fn part_of(mesh: &Mesh, kind: &Kind) -> Part {
    // the mesh ends under the hair (point 10); the crown is about a third of that higher
    let (top, chin) = (mesh.points[10], mesh.points[152]);
    let up = (f64::from(top.0 - chin.0), f64::from(top.1 - chin.1));
    let head = up.0.hypot(up.1) * 1.3;
    let crown = f64::from(chin.1) - head;
    let middle = mesh.points.iter().map(|p| f64::from(p.0));
    let (l, r) = (
        middle.clone().fold(f64::MAX, f64::min),
        middle.fold(f64::MIN, f64::max),
    );
    let h = head / kind.head;
    let w = h * kind.shape;
    Part {
        x: (l + r) / 2.0 - w / 2.0,
        y: crown - (h - head) * 0.4,
        w,
        h,
    }
}

/// How far each named part of the face is moved, the most of those asked for.
fn moved(mesh: &Mesh, names: &[&str]) -> f32 {
    let all = mesh.movements.as_deref().unwrap_or_default();
    MOVEMENTS
        .iter()
        .zip(all)
        .filter(|(n, _)| names.contains(n))
        .map(|(_, v)| *v)
        .fold(0.0, f32::max)
}

fn mean_spread(v: &[f64]) -> (f64, f64) {
    let n = v.len().max(1) as f64;
    let mean = v.iter().sum::<f64>() / n;
    (
        mean,
        (v.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / n).sqrt(),
    )
}

/// How bright what is behind the person is (0 to 1), and how much it changes from place to place.
fn behind(part: &DynamicImage) -> Result<Option<(f64, f64)>, PyError> {
    let masks = cutouts::scene(part, Scene::People, 0.0).map_err(failed)?;
    let Some(m) = masks.first() else {
        return Ok(None);
    };
    let (w, h) = m.size;
    let (on, small) = (
        m.decode(),
        imageops::thumbnail(&part.to_rgb8(), w as u32, h as u32),
    );
    // (hair and shoulders end softly: a little way off them)
    let off = (w.max(h) / 24).max(1);
    let clear = |x: usize, y: usize| {
        let at = |x: usize, y: usize| !on[y.min(h - 1) * w + x.min(w - 1)];
        at(x, y)
            && at(x + off, y)
            && at(x.saturating_sub(off), y)
            && at(x, y + off)
            && at(x, y.saturating_sub(off))
    };
    let mut each: [Vec<f64>; 3] = Default::default();
    for y in (0..h).step_by(2) {
        for x in (0..w).step_by(2) {
            if clear(x, y) {
                let p = small.get_pixel(x as u32, y as u32).0;
                each.iter_mut()
                    .zip(p)
                    .for_each(|(e, p)| e.push(f64::from(p) / 255.0));
            }
        }
    }
    if each[0].len() < 50 {
        return Ok(None);
    }
    let of = each.map(|e| mean_spread(&e));
    Ok(Some((
        of.iter().map(|o| o.0).sum::<f64>() / 3.0,
        of.iter().map(|o| o.1).fold(0.0, f64::max),
    )))
}

/// How sharp a face is: how much its brightness bends from point to point at one size, against how much it changes at
/// all. A soft picture of the same face has less.
fn sharpness(face: &GrayImage) -> f64 {
    let g = imageops::resize(face, 200, 200, imageops::FilterType::Triangle);
    let at = |x: u32, y: u32| f64::from(g.get_pixel(x, y).0[0]);
    let mut bends = Vec::with_capacity(198 * 198);
    let mut all = Vec::with_capacity(198 * 198);
    for y in 1..199 {
        for x in 1..199 {
            all.push(at(x, y));
            bends.push(at(x - 1, y) + at(x + 1, y) + at(x, y - 1) + at(x, y + 1) - 4.0 * at(x, y));
        }
    }
    mean_spread(&bends).1 / mean_spread(&all).1.max(1.0)
}

/// The light on a face: how bright its brightest tenth is, and how much one side differs from the other (0 to 1).
fn light(face: &GrayImage) -> (f64, f64) {
    let (w, h) = face.dimensions();
    let mut all: Vec<u8> = face.as_raw().clone();
    all.sort_unstable();
    let bright = f64::from(all.get(all.len() * 9 / 10).copied().unwrap_or(0)) / 255.0;
    let mean = |from: u32, to: u32| {
        let v: Vec<f64> = (h / 4..h * 3 / 4)
            .flat_map(|y| (from..to).map(move |x| (x, y)))
            .map(|(x, y)| f64::from(face.get_pixel(x, y).0[0]))
            .collect();
        mean_spread(&v).0
    };
    let (l, r) = (mean(w / 6, w / 2), mean(w / 2, w * 5 / 6));
    (bright, (l - r).abs() / l.max(r).max(1.0))
}

/// The picture in this part of it; what lies outside is left out.
fn cut(img: &DynamicImage, p: Part) -> DynamicImage {
    let side = |v: f64, most: u32| v.clamp(0.0, f64::from(most)).round() as u32;
    let (x, y) = (
        side(p.x, img.width().saturating_sub(1)),
        side(p.y, img.height().saturating_sub(1)),
    );
    let (r, b) = (side(p.x + p.w, img.width()), side(p.y + p.h, img.height()));
    img.crop_imm(x, y, r.saturating_sub(x).max(1), b.saturating_sub(y).max(1))
}

fn measured(
    img: &DynamicImage,
    meshes: &[Mesh],
    kind: &Kind,
) -> Result<(Vec<Check>, Option<Part>), PyError> {
    let one = check(
        "one",
        "One face",
        meshes.len() == 1,
        if meshes.is_empty() {
            "No face was found. Face the camera, with your whole head in the picture"
        } else {
            "There is more than one face. Only one person may be in it"
        },
    );
    let [mesh] = meshes else {
        return Ok((vec![one], None));
    };
    let mut out = vec![one];
    let part = part_of(mesh, kind);
    let (w, h) = (f64::from(img.width()), f64::from(img.height()));
    // (a hair's breadth over the edge is fine: the cut is moved in)
    let near = part.h * 0.02;
    let fits = part.x >= -near
        && part.y >= -near
        && part.x + part.w <= w + near
        && part.y + part.h <= h + near;
    let way = if part.w > w || part.h > h {
        "Move back: there must be room above the head and beside it"
    } else {
        "Move the camera so that your head is in the middle, with room above it"
    };
    out.push(check("room", "Room around the head", fits, way));
    out.push(check(
        "size",
        "Large enough",
        part.h >= f64::from(kind.tall),
        "Come closer, or use a larger picture: it would print blurred",
    ));
    let (pitch, yaw, roll) = mesh.turn();
    let (turn, nod, tilt) = if kind.strict {
        (9.0, 14.0, 6.0)
    } else {
        (22.0, 22.0, 15.0)
    };
    let straight = yaw.abs() <= turn && pitch.abs() <= nod && roll.abs() <= tilt;
    out.push(check(
        "straight",
        "Head straight",
        straight,
        if roll.abs() / tilt > (yaw.abs() / turn).max(pitch.abs() / nod) {
            "Hold your head upright: it leans to one side"
        } else if yaw.abs() / turn > pitch.abs() / nod {
            "Turn your head to face the camera"
        } else {
            "Hold your head level, with the camera at the height of your eyes"
        },
    ));
    let shut = moved(mesh, &["eyeBlinkLeft", "eyeBlinkRight"]);
    out.push(check("eyes", "Eyes open", shut < 0.5, "Open your eyes"));
    if kind.strict {
        let away = moved(
            mesh,
            &[
                "eyeLookOutLeft",
                "eyeLookOutRight",
                "eyeLookUpLeft",
                "eyeLookUpRight",
            ],
        );
        out.push(check(
            "look",
            "Looking at the camera",
            away < 0.5,
            "Look straight at the camera",
        ));
        let open = moved(mesh, &["jawOpen"]) > 0.12;
        let wide = moved(mesh, &["mouthSmileLeft", "mouthSmileRight"]) > 0.6;
        out.push(check(
            "mouth",
            "Mouth closed",
            !open && !wide,
            if open {
                "Close your mouth"
            } else {
                "Relax your mouth: most documents want no smile"
            },
        ));
    }
    let kept = cut(img, part);
    if kind.strict {
        let (ok, fix) = match behind(&kept)? {
            Some((_, spread)) if spread > 0.09 => (
                false,
                "Stand before a plain wall, a step away from it so that you cast no shadow",
            ),
            Some((bright, _)) if bright < 0.5 => {
                (false, "The wall behind you is too dark. Use a light one")
            }
            _ => (true, ""),
        };
        out.push(check("behind", "Plain, light background", ok, fix));
    }
    let xs = mesh.points.iter().map(|p| f64::from(p.0));
    let ys = mesh.points.iter().map(|p| f64::from(p.1));
    let least = |v: &mut dyn Iterator<Item = f64>| v.fold(f64::MAX, f64::min);
    let most = |v: &mut dyn Iterator<Item = f64>| v.fold(f64::MIN, f64::max);
    let (x, y) = (least(&mut xs.clone()), least(&mut ys.clone()));
    let face = cut(
        img,
        Part {
            x,
            y,
            w: most(&mut xs.clone()) - x,
            h: most(&mut ys.clone()) - y,
        },
    )
    .to_luma8();
    let (bright, uneven) = light(&face);
    out.push(check(
        "light",
        "Even light on the face",
        bright > 0.25 && bright < 0.99 && uneven < 0.3,
        if bright <= 0.25 {
            "It is too dark. Turn towards a window or a lamp"
        } else if bright >= 0.99 {
            "It is too bright. Move out of the direct light"
        } else {
            "One side of the face is darker. Face the light"
        },
    ));
    out.push(check(
        "sharp",
        "Sharp",
        sharpness(&face) > SHARP,
        "It is blurred. Hold still, and wipe the camera",
    ));
    Ok((out, Some(part)))
}

/// The least [`sharpness`] of a face that prints well.
const SHARP: f64 = 0.09;

/// The rules in plain words: `{name, say, fail?}`; `say` is what must be so, `fail` how it looks when it isn't.
fn rules_of(v: &Value) -> Result<Vec<(String, Question)>, PyError> {
    let all = v.as_array().cloned().unwrap_or_default();
    if all.len() > RULES {
        return Err(bad(format!("rules: at most {RULES}")));
    }
    all.iter()
        .map(|r| {
            let (say, fail) = (text_of(&r["say"]), text_of(&r["fail"]));
            if say.is_empty() {
                return Err(bad(
                    "rules: each needs `say`, what must be so in the picture",
                ));
            }
            let answer = |key: &str, about: &str| Answer {
                key: key.into(),
                about: about.into(),
                examples: Vec::new(),
            };
            let (kind, ask, answers) = if fail.is_empty() {
                (
                    laya::Kind::YesNo,
                    say.clone(),
                    vec![answer("no", ""), answer("yes", "")],
                )
            } else {
                (
                    laya::Kind::Choice,
                    String::new(),
                    vec![answer("no", &fail), answer("yes", &say)],
                )
            };
            let name = match text_of(&r["name"]) {
                n if n.is_empty() => say,
                n => n,
            };
            Ok((
                name,
                Question {
                    kind,
                    ask,
                    answers,
                    even: false,
                    threshold: 0.5,
                    lesson: None,
                },
            ))
        })
        .collect()
}

/// The photo held to what the kind named `id` asks for, and the part of it to keep.
pub fn look(img: &DynamicImage, id: &str) -> Result<(Vec<Check>, Option<Part>), PyError> {
    let kind = KINDS
        .iter()
        .find(|k| k.id == id)
        .ok_or_else(|| bad(format!("kind: {}", KINDS.map(|k| k.id).join(", "))))?;
    let mut meshes = face::meshes(img, Range::Short, 0.5, 4, true).map_err(failed)?;
    if meshes.is_empty() {
        meshes = face::meshes(img, Range::Full, 0.5, 4, true).map_err(failed)?;
    }
    measured(img, &meshes, kind)
}

fn photo(api: &Arc<Api>, body: &Value) -> Result<Value, PyError> {
    let Some(About::Picture(img)) = about_of(&json!({"image": body["image"]})).map_err(bad)? else {
        return Err(bad("image: the photo, as a data URL"));
    };
    let id = body["kind"].as_str().unwrap_or("passport");
    let rules = rules_of(&body["rules"])?;
    let (checks, part) = look(&img, id)?;
    let mut right = checks.iter().all(|c| c.fix.is_none());
    let checks: Vec<Value> = checks
        .iter()
        .map(|c| json!({"id": c.id, "name": c.name, "ok": c.fix.is_none(), "fix": c.fix}))
        .collect();
    let mut said = Vec::new();
    if let (Some(p), false) = (part, rules.is_empty() || body["quick"] == true) {
        let (names, asked): (Vec<String>, Vec<Question>) = rules.into_iter().unzip();
        let by = By::of(body["model"].as_str().unwrap_or("embeddinggemma"));
        let about = About::Picture(Box::new(cut(&img, p)));
        let got = decide::decide(&cache_of(api), &about, &asked, by).map_err(|e| failed(e.0))?;
        for (name, d) in names.into_iter().zip(got) {
            let yes = d.p.get(1).copied().unwrap_or(0.0);
            right &= yes >= 0.5;
            said.push(json!({"name": name, "ok": yes >= 0.5, "sure": round(yes.max(1.0 - yes))}));
        }
    }
    let (w, h) = (f64::from(img.width()), f64::from(img.height()));
    Ok(json!({
        "ok": right,
        "checks": checks,
        "rules": said,
        "part": part.map(|p| [p.x / w, p.y / h, p.w / w, p.h / h].map(round)),
        "model": face::MODEL_NAME,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules_in_plain_words() {
        let r = rules_of(&json!([{"say": "a bare head", "fail": "a hat", "name": "No hat"}, {"say": "a blue shirt"}]))
            .unwrap();
        assert_eq!(
            (r[0].0.as_str(), r[1].0.as_str()),
            ("No hat", "a blue shirt")
        );
        assert!(r[0].1.kind == laya::Kind::Choice && r[1].1.kind == laya::Kind::YesNo);
        assert_eq!(r[0].1.answers[1].about, "a bare head");
        assert!(rules_of(&json!([{"fail": "a hat"}])).is_err());
        assert!(rules_of(&json!(vec![json!({"say": "x"}); 21])).is_err());
        assert!(rules_of(&Value::Null).unwrap().is_empty());
    }

    #[test]
    fn a_kept_part_stays_inside_the_picture() {
        let img = DynamicImage::new_rgb8(100, 50);
        let p = |x, y, w, h| {
            let c = cut(&img, Part { x, y, w, h });
            (c.width(), c.height())
        };
        assert_eq!(p(-10.0, -10.0, 60.0, 30.0), (50, 20));
        assert_eq!(p(90.0, 40.0, 60.0, 30.0), (10, 10));
        assert_eq!(p(200.0, 200.0, 5.0, 5.0), (1, 1));
    }

    #[test]
    fn a_tone_with_no_model() {
        let v =
            tone(&json!({"text": "I love it. The lift is horrible.", "model": "words"})).unwrap();
        let labels: Vec<_> = v["sentences"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["label"].clone())
            .collect();
        assert_eq!(labels, ["positive", "negative"]);
        assert!(tone(&json!({"text": " "})).is_err());
    }
}
