//! Pictures and sounds for Gemma 4 (`fusion_ml::gemma4`, ADR-179), as the messages of a chat carry them (OpenAI's
//! `image_url` and `input_audio` parts, with the data in them), and `media.ask` (extract): any question or instruction
//! about a file's words, picture or sound, answered in words.

use base64::Engine as _;

use fusion_flow::step::{
    Class, Inputs, NewDerivative, NewText, Step, StepCtx, StepEnv, StepOutputs, StepSpec, Values,
};
use fusion_flow::{Port, PortType, ResourceView, Role, StepError};
use fusion_images::image::DynamicImage;
use fusion_ml::gemma::{self, FRAME, PICTURE};
use fusion_ml::gemma4::{self, Finish, Sample, Thing};
use serde_json::{Value, json};

use crate::decide::{About, about, cache_of, ends};
use crate::meta::blocking;
use crate::{app_of, llm};

/// A picture as Gemma 4 takes one. With many of them each takes fewer tokens, so that they fit together.
pub fn picture(img: &DynamicImage, of: usize) -> Thing {
    Thing::Picture(crate::gemma::seen(
        img,
        if of > 4 { FRAME } else { PICTURE },
    ))
}

/// 16 kHz mono out of a WAV file's bytes (8 to 32 bits, or floats).
pub(crate) fn wav(bytes: &[u8]) -> Result<Vec<f32>, String> {
    let (x, rate) = fusion_audio::sound::read_wav(bytes).map_err(|e| e.message)?;
    fusion_audio::resample::resample(&x, rate.max(1), gemma::RATE).map_err(|e| e.message)
}

/// The pictures and sounds of a conversation, in order.
pub fn things(messages: &[Value]) -> Result<Vec<Thing>, String> {
    let parts: Vec<&Value> = messages
        .iter()
        .filter_map(|m| m["content"].as_array())
        .flatten()
        .collect();
    let kind = |p: &Value| p["type"].as_str().unwrap_or_default().to_string();
    let many = parts
        .iter()
        .filter(|p| matches!(kind(p).as_str(), "image_url" | "image"))
        .count();
    let mut out = Vec::new();
    for p in parts {
        match kind(p).as_str() {
            "image_url" | "image" => {
                let url = p["image_url"]["url"]
                    .as_str()
                    .or_else(|| p["image_url"].as_str())
                    .ok_or("a picture came without its data")?;
                let bytes = crate::scenes::image_bytes(url)?;
                let img = fusion_images::image::load_from_memory(&bytes)
                    .map_err(|e| format!("the picture can't be read: {e}"))?;
                out.push(picture(&img, many));
            }
            "input_audio" | "audio" => {
                let data = p["input_audio"]["data"]
                    .as_str()
                    .ok_or("a sound came without its data")?;
                let data = data.rsplit_once("base64,").map_or(data, |(_, d)| d);
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(data.trim())
                    .map_err(|e| format!("the sound can't be read: {e}"))?;
                out.push(Thing::Sound(wav(&bytes)?));
            }
            _ => {}
        }
    }
    Ok(out)
}

// ------------------------------------------------------------------------------------------------ media.ask

/// The most letters of a text read at once; of a longer one, the beginning and the end.
const READS: usize = 20_000;

/// `media.ask`.
pub struct Ask {
    spec: StepSpec,
}

impl Ask {
    pub fn new() -> Ask {
        Ask {
            spec: StepSpec::new("media.ask", 1, Class::Cpu)
                .title("Ask Gemma")
                .doc(
                    "Reads, looks or listens, and answers in words: what is written on this sign, what are they \
                     doing, write down what is said, translate this into French, list the dates. Google's Gemma 4 \
                     (E2B) on this computer, with no AI provider set up: 3.4 GB, downloaded once, and it needs about \
                     3 GB of memory while it works. Expect several words a second. It can be wrong: check names and \
                     numbers. Of a very long text it reads the beginning and the end. Decide does better when the \
                     answer is one of a few.",
                )
                .group("decide")
                .role(Role::Extract)
                .input(
                    Port::new("text", PortType::Text)
                        .optional()
                        .doc("the text (nothing connected: the file itself, or the text found in it)"),
                )
                .input(crate::image::image_in().optional())
                .input(
                    Port::new("audio", PortType::Pcm)
                        .optional()
                        .doc("16 kHz mono audio (from Decode)"),
                )
                .output(Port::new("answer", PortType::Text).doc("what it says"))
                .output(Port::new("cut", PortType::Json).doc("true when the answer reached its longest"))
                .params(json!({"type": "object", "properties": {
                    "ask": {"type": "string", "format": "textarea", "default": "Say what this is about, in two sentences.",
                            "title": "Ask or tell it",
                            "description": "Such as: What does the sign say? Write down exactly what is said."},
                    "longest": {"type": "integer", "minimum": 10, "maximum": 2000, "default": 400,
                                "title": "Longest answer", "description": "In word pieces: 100 are about 75 words"},
                    "creative": {"type": "number", "minimum": 0, "maximum": 1, "default": 0, "title": "Vary the wording",
                                 "description": "0: the same question gets the same answer"}
                }})),
        }
    }
}

impl Default for Ask {
    fn default() -> Ask {
        Ask::new()
    }
}

#[async_trait::async_trait]
impl Step for Ask {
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
        crate::decide::text_read(resource, inputs, env)
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let app = app_of(ctx.env).ok_or_else(llm::no_app)?;
        let ask = ctx.params["ask"]
            .as_str()
            .unwrap_or_default()
            .trim()
            .to_string();
        if ask.is_empty() {
            return Err(StepError::permanent("Say what to ask.").with_kind("params"));
        }
        let cache = cache_of(&app.api);
        let sample = Sample {
            temperature: ctx.params["creative"].as_f64().unwrap_or(0.0),
            max_tokens: ctx.params["longest"].as_u64().unwrap_or(400).clamp(1, 2000) as usize,
            ..Sample::default()
        };
        let about = about(&ctx, &inputs).await?;
        let cancel = ctx.cancel.clone();
        let reply = blocking(&ctx, move || {
            let (first, things, ask) = match &about {
                About::Text(t) => (None, vec![], format!("{}\n\n{ask}", ends(t, READS))),
                About::Picture(p) => (Some("image_url"), vec![picture(p, 1)], ask),
                About::Sound(x) => (Some("input_audio"), vec![Thing::Sound(x.clone())], ask),
            };
            let mut parts: Vec<Value> = first.map(|t| json!({"type": t})).into_iter().collect();
            parts.push(json!({"type": "text", "text": ask}));
            gemma4::reply(
                &cache,
                &[json!({"role": "user", "content": parts})],
                &[],
                &things,
                &sample,
                &mut |_| !cancel.is_cancelled(),
            )
            .map_err(|e| StepError::transient(e.0).with_kind("model"))
        })
        .await?;
        if ctx.cancel.is_cancelled() {
            return Err(StepError::cancelled());
        }
        let said = reply.text.trim().to_string();
        let mut out = StepOutputs::default();
        if !said.is_empty() {
            out.derivatives.push(NewDerivative {
                kind: "answer".into(),
                key: ctx.node.to_string(),
                data: Some(json!({"text": said, "ask": ctx.params["ask"], "model": gemma4::MODEL})),
                ..NewDerivative::default()
            });
            out.texts.push(NewText {
                kind: "answer".into(),
                text: said.clone(),
                derivative: Some(format!("answer:{}", ctx.node)),
                ..NewText::default()
            });
        }
        let cut = matches!(reply.finish, Finish::Length);
        Ok(out.value("answer", json!(said)).value("cut", json!(cut)))
    }
}
