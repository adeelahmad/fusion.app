//! A live camera or microphone read as it goes (ADR-179): `POST /api/live {step, params, picture | sound}` runs one
//! step's look on one frame or one second of sound and answers with what it found, for the page to draw. The frame
//! is held in memory only: nothing is kept, no file, no result, no words.
//!
//! Any step that reads a picture for shapes can be asked ([`crate::mediapipe`]'s readers, and Objects), with the
//! settings it has in a workflow; and Which sounds, with a second of 16 kHz sound.
//!
//! Two steps remember from one call to the next, by the `session` the caller names: Follow things (what is followed,
//! each thing's memory) and the transcribers (what is being said, [`crate::live_words`]). A session ends with
//! `"end": true`, or by itself a minute after its last call.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use base64::Engine as _;
use fusion_config::PyError;
use fusion_flow::StepError;
use fusion_images::image::DynamicImage;
use fusion_images::masks::Mask;
use fusion_images::mediapipe::track::{Followed, Frame, Shown, Size};
use fusion_images::objects::{self, Detector};
use fusion_ml::yamnet;
use fusion_reads::api::{Api, Reply, Request};
use fusion_resources::model::{json_text, py_of_json};
use pycompat::Py;
use serde_json::{Value, json};

use crate::live_words::Words;
use crate::mediapipe::{names, wanted};

pub const ROUTE: &str = "POST /api/live";
/// The longest sound of one look: ten seconds.
const LONGEST: usize = 10 * yamnet::RATE as usize;
/// The longest sound of one call when words are wanted: a slow computer sends what it missed in one go.
const LONGEST_WORDS: usize = 60 * yamnet::RATE as usize;
/// How long a session waits for its next call, and how many there are at once (the oldest goes for a new one).
const WAITS: Duration = Duration::from_secs(60);
const SESSIONS: usize = 6;
/// The most things followed at once.
const THINGS: usize = 5;

/// What is remembered from one call to the next.
#[derive(Default)]
struct Session {
    things: Vec<(u64, String, Followed)>,
    size: Size,
    words: Option<Words>,
}

type Open = HashMap<String, (Instant, Arc<Mutex<Session>>)>;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn open() -> &'static Mutex<Open> {
    static O: OnceLock<Mutex<Open>> = OnceLock::new();
    O.get_or_init(Mutex::default)
}

/// The session `name`, begun when there is none; `end`: it is forgotten after this call.
fn session(name: &str, end: bool) -> fusion_config::Result<Arc<Mutex<Session>>> {
    if name.is_empty() || name.len() > 64 {
        return Err(bad(
            "session: a name of up to 64 letters for this camera or microphone",
        ));
    }
    let mut all = lock(open());
    all.retain(|_, (last, _)| last.elapsed() < WAITS);
    if let Some((last, s)) = all.get_mut(name) {
        *last = Instant::now();
        let s = s.clone();
        if end {
            all.remove(name);
        }
        return Ok(s);
    }
    let s = Arc::new(Mutex::new(Session::default()));
    if !end {
        if all.len() >= SESSIONS
            && let Some(old) = all.iter().min_by_key(|(_, v)| v.0).map(|(k, _)| k.clone())
        {
            all.remove(&old);
        }
        all.insert(name.to_string(), (Instant::now(), s.clone()));
    }
    Ok(s)
}

/// The route of this, answered; None for any other (`fusion_reads::api::Extra`).
pub fn route(_: &Arc<Api>, route: &str, req: &Request) -> Option<fusion_config::Result<Reply>> {
    (route == ROUTE).then(|| answer(req))
}

fn bad(m: impl Into<String>) -> PyError {
    PyError::new("ValueError", m.into())
}

fn failed(e: StepError) -> PyError {
    PyError::new("RuntimeError", e.message)
}

fn answer(req: &Request) -> fusion_config::Result<Reply> {
    let body: Value = serde_json::from_str(&json_text(&Py::Dict(req.json()?))?)
        .map_err(|e| bad(format!("the request: {e}")))?;
    let step = body["step"].as_str().unwrap_or_default();
    let params = &body["params"];
    let began = Instant::now();
    let end = body["end"] == true;
    let name = body["session"].as_str().unwrap_or_default();
    let mut out = if crate::live_words::hears(step) {
        let sound = match body["sound"].as_str() {
            Some(sound) => samples(
                &base64::engine::general_purpose::STANDARD
                    .decode(sound.trim())
                    .map_err(|e| bad(format!("sound: not base64 ({e})")))?,
            ),
            None => Vec::new(),
        };
        if sound.len() > LONGEST_WORDS {
            return Err(bad("sound: up to a minute at once, at 16 kHz"));
        }
        let s = session(name, end)?;
        let mut s = lock(&s);
        s.words
            .get_or_insert_with(Words::default)
            .hear(step, params, &sound, end)
            .map_err(failed)?
    } else if step == "objects.follow" && end {
        session(name, true)?;
        json!({"items": [], "words": "", "model": ""})
    } else if let Some(sound) = body["sound"].as_str() {
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(sound.trim())
            .map_err(|e| bad(format!("sound: not base64 ({e})")))?;
        heard(step, params, &bytes)?
    } else {
        let picture = body["picture"]
            .as_str()
            .ok_or_else(|| bad("picture: a frame, as a data URL (or sound: 16 kHz, 16-bit)"))?;
        let bytes = crate::scenes::image_bytes(picture).map_err(bad)?;
        let img = fusion_images::image::load_from_memory(&bytes)
            .map_err(|e| bad(format!("the picture can't be read: {e}")))?;
        if step == "objects.follow" {
            follow(&mut lock(&*session(name, false)?), params, &body, &img)?
        } else {
            seen(step, params, &img)?
        }
    };
    out["ms"] = json!(began.elapsed().as_millis() as u64);
    Ok(Reply::ok(py_of_json(&out)))
}

/// The things followed in this frame: `show` starts one or puts one right (`{id, label, places: [[x, y, on]]}` or
/// `box`, from 0 to 1), `drop` lets go of some. `{items: [{id, ...}], lost: [id]}`: a lost one is still looked for.
fn follow(
    s: &mut Session,
    params: &Value,
    body: &Value,
    img: &DynamicImage,
) -> fusion_config::Result<Value> {
    let size = if params["size"] == "fine" {
        Size::Fine
    } else {
        Size::Quick
    };
    if s.size != size {
        // (one size's memory means nothing to the other)
        s.things.clear();
        s.size = size;
    }
    let list = |k: &str| body[k].as_array().cloned().unwrap_or_default();
    let gone: Vec<u64> = list("drop").iter().filter_map(Value::as_u64).collect();
    s.things.retain(|t| !gone.contains(&t.0));
    let show = list("show");
    if s.things.is_empty() && show.is_empty() {
        return Ok(json!({"items": [], "words": "", "model": size.model_name(), "lost": []}));
    }
    let model = |e| failed(crate::objects::model_error(e));
    let frame = Frame::sized(img, size).map_err(model)?;
    let mut found: HashMap<u64, Mask> = HashMap::new();
    let (w, h) = (img.width() as f32, img.height() as f32);
    let number = |v: &Value| v.as_f64().map(|v| v.clamp(0.0, 1.0) as f32);
    let mut shown: Vec<u64> = Vec::new();
    for one in &show {
        let id = one["id"]
            .as_u64()
            .ok_or_else(|| bad("show: each thing needs a number as its id"))?;
        let places: Vec<(f32, f32, bool)> = one["places"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|p| Some((number(&p[0])? * w, number(&p[1])? * h, p[2] != false)))
            .collect();
        let bbox: Vec<f32> = one["box"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(number)
            .collect();
        let how = match bbox[..] {
            [x, y, bw, bh] => Shown::Box(x * w, y * h, bw * w, bh * h),
            _ if places.is_empty() => {
                return Err(bad(
                    "show: a place on the thing, or a box around it, from 0 to 1",
                ));
            }
            _ => Shown::Places(places.clone()),
        };
        shown.push(id);
        if let Some((_, _, thing)) = s.things.iter_mut().find(|t| t.0 == id)
            && matches!(how, Shown::Places(_))
        {
            if let Some(m) = thing.better(&frame, &places).map_err(model)? {
                found.insert(id, m);
            }
            continue;
        }
        s.things.retain(|t| t.0 != id);
        if s.things.len() >= THINGS {
            return Err(bad(format!(
                "At most {THINGS} things are followed at once. Let go of one first."
            )));
        }
        let label = one["label"].as_str().unwrap_or("thing");
        if let Some((thing, m)) = Followed::start(&frame, &how, label).map_err(model)? {
            s.things.push((id, label.to_string(), thing));
            found.insert(id, m);
        }
    }
    for (id, _, thing) in &mut s.things {
        if !shown.contains(id)
            && let Some(m) = thing.next(&frame).map_err(model)?
        {
            found.insert(*id, m);
        }
    }
    let mut items = Vec::new();
    let mut lost = Vec::new();
    for (id, label, _) in &s.things {
        match found.get(id) {
            Some(m) => {
                let mut i = m.item();
                i["id"] = json!(id);
                i["label"] = json!(label);
                items.push(i);
            }
            None => lost.push(*id),
        }
    }
    Ok(json!({"items": items, "words": "", "model": size.model_name(), "lost": lost}))
}

/// What `step` finds in a picture: `{items, words, model}`.
fn seen(step: &str, params: &Value, img: &DynamicImage) -> fusion_config::Result<Value> {
    if step == "image.detect" {
        let model = Detector::named(params["model"].as_str().unwrap_or_default());
        let at = crate::objects::certainty(params, objects::DETECT_AT);
        let found = model
            .detect(img, at)
            .map_err(|e| failed(crate::objects::model_error(e)))?;
        let found = crate::objects::picked(found, params);
        let items: Vec<Value> = found
            .iter()
            .map(|o| o.item(img.width(), img.height()))
            .collect();
        return Ok(json!({"items": items, "words": "", "model": model.model_name()}));
    }
    let (model, look) = crate::mediapipe::look_of(step, params)
        .ok_or_else(|| bad(format!("{step} can't read a live picture")))?
        .map_err(failed)?;
    let (items, words) = look(img, "").map_err(failed)?;
    Ok(json!({"items": items, "words": words, "model": model}))
}

/// 16-bit little-endian sound as the models take it.
fn samples(bytes: &[u8]) -> Vec<f32> {
    bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|b| f32::from(i16::from_le_bytes(*b)) / 32768.0)
        .collect()
}

/// The sounds in 16-bit little-endian mono at 16 kHz.
fn heard(step: &str, params: &Value, bytes: &[u8]) -> fusion_config::Result<Value> {
    if step != "sound.classify" {
        return Err(bad(format!("{step} can't read live sound")));
    }
    let x = samples(bytes);
    if x.is_empty() || x.len() > LONGEST {
        return Err(bad("sound: up to ten seconds, at 16 kHz"));
    }
    let at = crate::objects::certainty(params, 0.3);
    let (only, never) = (names(params, "only"), names(params, "never"));
    // (the last whole window: what is heard now)
    let window = &x[x.len().saturating_sub(yamnet::WINDOW)..];
    let mut found =
        yamnet::classify(window, at, usize::MAX).map_err(|e| PyError::new("RuntimeError", e.0))?;
    found.retain(|(l, _)| wanted(l, &only, &never));
    found.truncate(crate::bodies::most(params, 5));
    let items: Vec<Value> = found
        .iter()
        .map(|(l, s)| json!({"label": l, "confidence": (f64::from(*s) * 1e4).round() / 1e4}))
        .collect();
    Ok(json!({"items": items, "words": "", "model": yamnet::MODEL_NAME}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_steps_that_look_or_listen_answer() {
        let img = DynamicImage::new_rgb8(8, 8);
        for s in ["text.speak", "image.faces", ""] {
            assert!(seen(s, &json!({}), &img).is_err(), "{s}");
        }
        assert!(heard("image.hands", &json!({}), &[0; 32]).is_err());
        assert!(heard("sound.classify", &json!({}), &[]).is_err());
    }

    #[test]
    fn a_session_is_kept_until_it_ends() {
        assert!(session("", false).is_err() && session(&"x".repeat(65), false).is_err());
        let a = session("one camera", false).unwrap();
        lock(&a).size = Size::Fine;
        assert_eq!(
            lock(&session("one camera", false).unwrap()).size,
            Size::Fine
        );
        session("one camera", true).unwrap();
        assert!(!lock(open()).contains_key("one camera"));
        // the longest unused goes when there are too many
        for i in 0..=SESSIONS {
            session(&format!("many {i}"), false).unwrap();
        }
        let all = lock(open());
        assert!(all.len() <= SESSIONS && !all.contains_key("many 0"));
    }

    /// With `FUSION_MEDIAPIPE_DIR`: a few seconds of sound. (The app runs the pictures' models, so a frame is
    /// `rust/tools/everything_e2e.py`'s.)
    #[test]
    fn what_is_heard_now() {
        let Some(dir) = std::env::var_os("FUSION_MEDIAPIPE_DIR") else {
            return;
        };
        let pics = std::path::Path::new(&dir).join("pics");
        fusion_ml::vision::set_models_dir(dir.into());
        let wav = std::fs::read(pics.join("speech_16000_hz_mono.wav")).unwrap();
        let v = heard("sound.classify", &json!({}), &wav[44..44 + 64_000]).unwrap();
        assert_eq!(v["items"][0]["label"], "Speech", "{v}");
    }
}
