//! `text.speak`: text read aloud by one of Kokoro's or Pocket TTS's voices ([`fusion_ml::speech`]), made on this computer (ADR-137).
//!
//! What is made is a WAV beside the file it was read from (a `speech` derivative); the file itself isn't touched.

use std::sync::Arc;

use fusion_flow::step::{
    Class, Inputs, NewDerivative, Step, StepCtx, StepEnv, StepOutputs, StepSpec, Values,
};
use fusion_flow::{Port, PortType, ResourceView, Role, StepError};
use fusion_ml::speech::{self, VOICES, Voice};
use serde_json::{Value, json};

use crate::meta::blocking;
use crate::words::{GROUP, the_text};

/// The most characters read aloud in one go: about two and a half hours of speech.
const MOST: usize = 120_000;

pub fn steps() -> Vec<Arc<dyn Step>> {
    vec![Arc::new(Speak::new())]
}

/// The voices as a picker has them: `Heart, American`.
fn names() -> Value {
    VOICES
        .iter()
        .map(|v| {
            let from = match v.language {
                "en-GB" => "British English",
                "zh" => "Chinese",
                "hi" => "Hindi",
                "ja" => "Japanese",
                "fr-FR" => "French",
                "de-DE" => "German",
                "es-ES" => "Spanish",
                "it-IT" => "Italian",
                "pt-BR" => "Portuguese",
                "nl-NL" => "Dutch",
                _ => "American English",
            };
            (v.id.to_string(), json!(format!("{}, {from}", v.name())))
        })
        .collect::<serde_json::Map<_, _>>()
        .into()
}

/// `text.speak`.
pub struct Speak {
    spec: StepSpec,
}

impl Speak {
    pub fn new() -> Speak {
        let ids: Vec<&str> = VOICES.iter().map(|v| v.id).collect();
        Speak {
            spec: StepSpec::new("text.speak", 1, Class::Cpu)
                .title("Read aloud")
                .doc(
                    "Reads text aloud in one of 59 voices, made on this computer: English, Chinese, Hindi and Japanese by \
                     Kokoro (157 MB, downloaded once), and French, German, Spanish, Italian, Portuguese and Dutch by \
                     Pocket TTS (about 125 MB for each language). Pick a voice that speaks the text's own language. \
                     The recording is kept beside the file as a WAV. Connect Summarise to hear a long \
                     document in a minute. Kokoro's voices are made up; Pocket TTS's (Kyutai, CC BY 4.0) were made \
                     from openly licensed recordings.",
                )
                .group(GROUP)
                .role(Role::Make)
                .input(
                    Port::new("text", PortType::Text)
                        .optional()
                        .doc("the text (none: the text found in the resource)"),
                )
                .output(Port::new("speech", PortType::File).doc("the recording: {derivative, seconds, voice}"))
                .output(Port::new("note", PortType::Text).doc("why nothing was read, or empty"))
                .params(json!({"type": "object", "properties": {
                    "voice": {"type": "string", "enum": ids, "x-names": names(), "default": speech::FIRST,
                              "title": "Voice"},
                    "pace": {"type": "number", "minimum": 0.5, "maximum": 2, "default": 1, "title": "Pace",
                             "description": "1 is the voice's own pace, 2 twice as fast"}
                }}))
                .memory_mb(600),
        }
    }
}

impl Default for Speak {
    fn default() -> Speak {
        Speak::new()
    }
}

#[async_trait::async_trait]
impl Step for Speak {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    fn memo_extra(
        &self,
        _params: &Value,
        resource: &ResourceView,
        inputs: &Values,
        env: &StepEnv,
    ) -> Option<Value> {
        crate::writing::file_text(resource, inputs, env)
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let id = ctx.params["voice"].as_str().unwrap_or("");
        let voice = Voice::of(id)
            .ok_or_else(|| StepError::permanent(format!("there's no voice called {id}")))?;
        let pace = ctx.params["pace"].as_f64().unwrap_or(1.0) as f32;
        let text = fusion_voice::speakable(&the_text(&ctx, &inputs)?);
        let long = text.chars().count();
        let text: String = text.chars().take(MOST).collect();
        if text.trim().is_empty() {
            return Ok(StepOutputs::default()
                .value("speech", Value::Null)
                .value("note", json!("There is no text to read aloud.")));
        }
        let note = if long > MOST {
            format!("Only the first {MOST} of {long} characters were read aloud.")
        } else {
            String::new()
        };
        let file = ctx.work_dir.join("speech.wav");
        let (made, cancel) = (file.clone(), ctx.cancel.clone());
        let seconds = blocking(&ctx, move || {
            let cache = fusion_pipeline::work::cache_dir();
            let said = speech::speak(&cache, &text, voice, pace, &|| cancel.is_cancelled())
                .map_err(|e| StepError::permanent(e.to_string()))?;
            if cancel.is_cancelled() {
                return Err(StepError::cancelled());
            }
            if let Some(d) = made.parent() {
                std::fs::create_dir_all(d)
                    .map_err(|e| StepError::transient(format!("the work folder: {e}")))?;
            }
            std::fs::write(&made, fusion_voice::wav::encode(&said, speech::RATE))
                .map_err(|e| StepError::transient(format!("the recording: {e}")))?;
            Ok(said.len() as f64 / f64::from(speech::RATE))
        })
        .await?;
        let seconds = (seconds * 100.0).round() / 100.0;
        let key = ctx.node.to_string();
        let mut out = StepOutputs::default();
        out.derivatives.push(NewDerivative {
            kind: "speech".into(),
            key: key.clone(),
            mime: Some("audio/wav".into()),
            file: Some(file),
            data: Some(json!({"seconds": seconds, "voice": voice.id, "model": voice.model()})),
            ..NewDerivative::default()
        });
        Ok(out
            .value(
                "speech",
                json!({"derivative": {"kind": "speech", "key": key}, "seconds": seconds, "voice": voice.id}),
            )
            .value("note", json!(note)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_voice_can_be_picked_by_name() {
        let s = Speak::new();
        let p = &s.spec().params["properties"]["voice"];
        assert_eq!(p["enum"].as_array().map(Vec::len), Some(VOICES.len()));
        assert_eq!(p["x-names"]["bf_emma"], "Emma, British English");
        assert_eq!(p["default"], speech::FIRST);
    }
}
