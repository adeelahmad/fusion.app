//! lines.py's SenseVoice (`_recognizer`, `listen`) through sherpa-onnx, the library the original runs,
//! at the same version. It goes through sherpa-onnx's C API because the emotion and event SenseVoice
//! hears are only in the result's JSON there: the safe crate's result type leaves them out.

use std::ffi::{CStr, CString};
use std::path::Path;

use sherpa_onnx_sys as sys;

use crate::{MlError, Result};

const SR: i32 = 16000;

/// What SenseVoice heard in one clip, its tags as `_tag` reads them (`<|HAPPY|>` -> `happy`).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Heard {
    pub emotion: String,
    pub event: String,
    pub lang: String,
    pub text: String,
}

/// `_tag(raw)`: the brackets off, lower case.
pub fn tag(raw: &str) -> String {
    raw.trim_matches(|c| c == '<' || c == '|' || c == '>')
        .to_lowercase()
}

/// `OfflineRecognizer.from_sense_voice(model, tokens, num_threads)`.
pub struct SenseVoice {
    rec: *const sys::OfflineRecognizer,
}

// SAFETY: a sherpa-onnx recognizer may be used from any thread as long as calls don't overlap (the
// safe crate marks its own recognizer Send on the same grounds); `listen` takes &mut self, so they don't.
unsafe impl Send for SenseVoice {}

impl SenseVoice {
    pub fn new(model: &Path, tokens: &Path, threads: i32) -> Result<SenseVoice> {
        for p in [model, tokens] {
            if !p.is_file() {
                return Err(MlError(format!("SenseVoice's {} isn't there", p.display())));
            }
        }
        let text = |p: &Path| {
            CString::new(p.to_string_lossy().into_owned())
                .map_err(|_| MlError(format!("a path with a NUL byte: {}", p.display())))
        };
        let (model_c, tokens_c) = (text(model)?, text(tokens)?);
        let (provider, greedy) = (c"cpu", c"greedy_search");
        // SAFETY: the C API takes a zero-initialised config (zero means "the default", as its C
        // examples memset it) and copies what it needs while it makes the recognizer; every string it
        // points to outlives the call.
        let rec = unsafe {
            let mut c: sys::OfflineRecognizerConfig = std::mem::zeroed();
            c.feat_config.sample_rate = SR;
            c.feat_config.feature_dim = 80;
            c.model_config.sense_voice.model = model_c.as_ptr();
            // use_itn stays 0, from_sense_voice's default: it's part of the model's prompt, so it changes the tags too
            c.model_config.tokens = tokens_c.as_ptr();
            c.model_config.num_threads = threads.max(1);
            c.model_config.provider = provider.as_ptr();
            c.decoding_method = greedy.as_ptr();
            sys::SherpaOnnxCreateOfflineRecognizer(&c)
        };
        if rec.is_null() {
            return Err(MlError(format!(
                "can't load SenseVoice from {} (is it a sherpa-onnx SenseVoice model?)",
                model.display()
            )));
        }
        Ok(SenseVoice { rec })
    }

    /// One result per clip (16 kHz float audio), decoded together as `decode_streams` does.
    pub fn listen(&mut self, clips: &[&[f32]]) -> Result<Vec<Heard>> {
        if clips.is_empty() {
            return Ok(Vec::new());
        }
        let mut streams = Vec::with_capacity(clips.len());
        for clip in clips {
            let n = i32::try_from(clip.len())
                .map_err(|_| MlError("a clip too long for SenseVoice".into()))?;
            // SAFETY: `self.rec` is a live recognizer; the stream copies the samples it's given.
            let st = unsafe { sys::SherpaOnnxCreateOfflineStream(self.rec) };
            if st.is_null() {
                destroy(&streams);
                return Err(MlError("SenseVoice couldn't start a stream".into()));
            }
            // SAFETY: `st` is the live stream just made; the pointer and length describe `clip`.
            unsafe { sys::SherpaOnnxAcceptWaveformOffline(st, SR, clip.as_ptr(), n) };
            streams.push(st);
        }
        let count = i32::try_from(streams.len())
            .map_err(|_| MlError("too many clips for one SenseVoice batch".into()))?;
        // SAFETY: every pointer in `streams` is a live stream of this recognizer.
        unsafe { sys::SherpaOnnxDecodeMultipleOfflineStreams(self.rec, streams.as_ptr(), count) };
        let mut out = Vec::with_capacity(streams.len());
        for &st in &streams {
            // SAFETY: `st` is live and decoded; the JSON is copied before it's freed.
            let json = unsafe {
                let p = sys::SherpaOnnxGetOfflineStreamResultAsJson(st);
                if p.is_null() {
                    String::new()
                } else {
                    let s = CStr::from_ptr(p).to_string_lossy().into_owned();
                    sys::SherpaOnnxDestroyOfflineStreamResultJson(p);
                    s
                }
            };
            out.push(heard(&json));
        }
        destroy(&streams);
        Ok(out)
    }
}

fn destroy(streams: &[*const sys::OfflineStream]) {
    for &st in streams {
        // SAFETY: each is a live stream made by SherpaOnnxCreateOfflineStream, destroyed once.
        unsafe { sys::SherpaOnnxDestroyOfflineStream(st) };
    }
}

fn heard(json: &str) -> Heard {
    let v: serde_json::Value = serde_json::from_str(json).unwrap_or_default();
    let field = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
    Heard {
        emotion: tag(&field("emotion")),
        event: tag(&field("event")),
        lang: tag(&field("lang")),
        text: field("text"),
    }
}

impl Drop for SenseVoice {
    fn drop(&mut self) {
        // SAFETY: made by SherpaOnnxCreateOfflineRecognizer, destroyed once, no stream outlives `listen`.
        unsafe { sys::SherpaOnnxDestroyOfflineRecognizer(self.rec) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_tags_as_the_original() {
        assert_eq!(tag("<|EMO_UNKNOWN|>"), "emo_unknown");
        assert_eq!(tag("<|Laughter|>"), "laughter");
        assert_eq!(tag(""), "");
        let h = heard(
            r#"{"lang": "<|en|>", "emotion": "<|HAPPY|>", "event": "<|Speech|>", "text": "Hi."}"#,
        );
        assert_eq!(
            h,
            Heard {
                emotion: "happy".into(),
                event: "speech".into(),
                lang: "en".into(),
                text: "Hi.".into()
            }
        );
        assert_eq!(heard("not json"), Heard::default());
    }
}
