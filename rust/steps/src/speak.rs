//! `text.speak`: text read aloud by one of Kokoro's, Pocket TTS's or Phonon's voices ([`fusion_ml::speech`]), made on this computer (ADR-137).
//!
//! What is made is a WAV beside the file it was read from (a `speech` derivative), and its words with when each is said
//! as WebVTT (`speech_words`), which any player shows as captions; the file itself isn't touched.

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
                "pa" => "Punjabi",
                "ur" => "Urdu",
                "mul" => "once you've recorded it in Settings › Languages and speech",
                _ => "American English",
            };
            (v.id.to_string(), json!(format!("{}, {from}", v.name())))
        })
        .collect::<serde_json::Map<_, _>>()
        .into()
}

/// Captions: up to ten words at a time, never across a line's or a sentence's end, each word with its own time.
fn vtt(text: &str, words: &[speech::Word]) -> String {
    let c: Vec<char> = text.chars().collect();
    let clock = |s: f64| {
        let ms = (s * 1000.0).round() as u64;
        format!(
            "{:02}:{:02}:{:02}.{:03}",
            ms / 3_600_000,
            ms / 60_000 % 60,
            ms / 1000 % 60,
            ms % 1000
        )
    };
    let mut out = String::from("WEBVTT\n");
    let mut line: Vec<&speech::Word> = Vec::new();
    for (i, w) in words.iter().enumerate() {
        line.push(w);
        let next = words.get(i + 1);
        let ended = c[w.from..w.to]
            .last()
            .is_some_and(|c| ".!?…。！？।۔؟".contains(*c))
            || next.is_none_or(|n| c[w.to..n.from].contains(&'\n'));
        if line.len() < 10 && !ended {
            continue;
        }
        out.push_str(&format!(
            "\n{} --> {}\n",
            clock(line[0].start),
            clock(w.end)
        ));
        for (n, w) in line.iter().enumerate() {
            if n > 0 {
                let before = line[n - 1].to;
                out.extend(&c[before..w.from]);
                out.push_str(&format!("<{}>", clock(w.start)));
            }
            for c in &c[w.from..w.to] {
                match c {
                    '&' => out.push_str("&amp;"),
                    '<' => out.push_str("&lt;"),
                    '>' => out.push_str("&gt;"),
                    c => out.push(*c),
                }
            }
        }
        out.push('\n');
        line.clear();
    }
    out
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
                    "Reads text aloud in one of 68 voices, or your own, made on this computer: English, Chinese, Hindi and Japanese by Kokoro (157 MB, downloaded once), French, German, Spanish, Italian, Portuguese and Dutch by Pocket TTS (about 125 MB for each language), five more English voices by Phonon (86 MB), Punjabi (both alphabets) and Urdu by ZONOS3-Mini (1.1 GB). My voice is a copy of your own, once you've recorded it in Settings › Languages and speech. Pick a voice that speaks the text's own language. The recording is kept beside the file as a WAV, with captions that say when each word is said. Connect Summarise to hear a long document in a minute. Kokoro's voices are made up; Pocket TTS's (Kyutai, CC BY 4.0) were made from openly licensed recordings. The file says it was made by AI.",
                )
                .group(GROUP)
                .role(Role::Make)
                .input(
                    Port::new("text", PortType::Text)
                        .optional()
                        .doc("the text (none: the text found in the resource)"),
                )
                .output(Port::new("speech", PortType::File).doc("the recording: {derivative, seconds, voice}"))
                .output(Port::new("captions", PortType::File).doc("when each word is said, as WebVTT: {derivative}"))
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
        params: &Value,
        resource: &ResourceView,
        inputs: &Values,
        env: &StepEnv,
    ) -> Option<Value> {
        let text = crate::writing::file_text(resource, inputs, env);
        // your voice recorded again is another voice
        if params["voice"] == speech::OWN {
            return Some(json!([text, speech::own_mark()]));
        }
        text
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
                .value("captions", Value::Null)
                .value("note", json!("There is no text to read aloud.")));
        }
        let note = if long > MOST {
            format!("Only the first {MOST} of {long} characters were read aloud.")
        } else {
            String::new()
        };
        let file = ctx.work_dir.join("speech.wav");
        let own = voice.id == speech::OWN;
        let captions = ctx.work_dir.join("speech.vtt");
        let (made, timed, cancel) = (file.clone(), captions.clone(), ctx.cancel.clone());
        let seconds = blocking(&ctx, move || {
            let cache = fusion_pipeline::work::cache_dir();
            let (mut said, mut words) = (Vec::new(), Vec::new());
            let stop = || cancel.is_cancelled();
            speech::speak_each(&cache, &text, voice, pace, &stop, &mut |p| {
                said.extend(p.samples);
                words.extend(p.words);
                Ok(())
            })
            .map_err(|e| StepError::permanent(e.to_string()))?;
            if cancel.is_cancelled() {
                return Err(StepError::cancelled());
            }
            if let Some(d) = made.parent() {
                std::fs::create_dir_all(d)
                    .map_err(|e| StepError::transient(format!("the work folder: {e}")))?;
            }
            std::fs::write(
                &made,
                fusion_voice::wav::encode_made(
                    &said,
                    speech::RATE,
                    1,
                    fusion_voice::wav::made_by(own),
                ),
            )
            .map_err(|e| StepError::transient(format!("the recording: {e}")))?;
            std::fs::write(&timed, vtt(&text, &words))
                .map_err(|e| StepError::transient(format!("the captions: {e}")))?;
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
            data: Some(json!({"seconds": seconds, "voice": voice.id, "model": voice.model(), "ai": true, "own_voice": own})),
            ..NewDerivative::default()
        });
        out.derivatives.push(NewDerivative {
            kind: "speech_words".into(),
            key: key.clone(),
            mime: Some("text/vtt".into()),
            file: Some(captions),
            ..NewDerivative::default()
        });
        Ok(out
            .value(
                "captions",
                json!({"derivative": {"kind": "speech_words", "key": key}}),
            )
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
    fn captions_say_when_each_word_is_said() {
        let w = |from, to, start, end| speech::Word {
            from,
            to,
            start,
            end,
        };
        let got = vtt(
            "Tea & cake. Now",
            &[
                w(0, 3, 0.0, 0.25),
                w(6, 11, 0.5, 1.0),
                w(12, 15, 3601.2, 3602.0),
            ],
        );
        assert_eq!(
            got,
            "WEBVTT\n\n00:00:00.000 --> 00:00:01.000\nTea & <00:00:00.500>cake.\n\n\
             01:00:01.200 --> 01:00:02.000\nNow\n"
        );
    }

    #[test]
    fn every_voice_can_be_picked_by_name() {
        let s = Speak::new();
        let p = &s.spec().params["properties"]["voice"];
        assert_eq!(p["enum"].as_array().map(Vec::len), Some(VOICES.len()));
        assert_eq!(p["x-names"]["bf_emma"], "Emma, British English");
        assert_eq!(p["default"], speech::FIRST);
    }
}
