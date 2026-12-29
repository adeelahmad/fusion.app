//! A live camera or microphone read as it goes (ADR-179): `POST /api/live {step, params, picture | sound}` runs one
//! step's look on one frame or one second of sound and answers with what it found, for the page to draw. The frame
//! is held in memory only: nothing is kept, no file, no result, no words.
//!
//! Any step that reads a picture for shapes can be asked ([`crate::mediapipe`]'s readers, and Objects), with the
//! settings it has in a workflow; and Which sounds, with a second of 16 kHz sound.

use std::sync::Arc;
use std::time::Instant;

use base64::Engine as _;
use fusion_config::PyError;
use fusion_flow::StepError;
use fusion_images::image::DynamicImage;
use fusion_images::objects::{self, Detector};
use fusion_ml::yamnet;
use fusion_reads::api::{Api, Reply, Request};
use fusion_resources::model::{json_text, py_of_json};
use pycompat::Py;
use serde_json::{Value, json};

use crate::mediapipe::{names, wanted};

pub const ROUTE: &str = "POST /api/live";
/// The longest sound of one look: ten seconds.
const LONGEST: usize = 10 * yamnet::RATE as usize;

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
    let mut out = if let Some(sound) = body["sound"].as_str() {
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
        seen(step, params, &img)?
    };
    out["ms"] = json!(began.elapsed().as_millis() as u64);
    Ok(Reply::ok(py_of_json(&out)))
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

/// The sounds in 16-bit little-endian mono at 16 kHz.
fn heard(step: &str, params: &Value, bytes: &[u8]) -> fusion_config::Result<Value> {
    if step != "sound.classify" {
        return Err(bad(format!("{step} can't read live sound")));
    }
    let x: Vec<f32> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|b| f32::from(i16::from_le_bytes(*b)) / 32768.0)
        .collect();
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
