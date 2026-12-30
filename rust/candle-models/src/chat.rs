//! Fusion's own chat model, the starter that makes the AI features work with nothing set up: Qwen2.5-1.5B-Instruct
//! (Apache-2.0), quantized to q4_k_m by Qwen, on candle-transformers' model code. Its two files (1.1 GB and 7 MB)
//! download on first use into the cache folder the caller gives, pinned by revision, size and SHA-256 ([`fetch`]).
//!
//! - [`render`]: an OpenAI-style conversation (messages, and tools when given) written as the model's own chat
//!   template (ChatML, Qwen2.5's way of listing tools and their calls and answers).
//! - [`ChatModel::generate`]: the reply, token by token, sampled at the temperature asked (greedy at 0).
//! - [`tool_calls`]: the `<tool_call>` blocks the model wrote, as (name, arguments) pairs, and the words around them.

use std::path::{Path, PathBuf};

use candle_core::{Device, Tensor};
use candle_transformers::generation::{LogitsProcessor, Sampling};
use serde_json::Value;
use tokenizers::Tokenizer;

use crate::fetch::{HubFile, hub_file};
use crate::qwen::{Lora, Qwen};
use crate::{Error, Result};

/// The name the model goes by in Fusion's settings and in `/v1/models`.
pub const MODEL: &str = "qwen2.5-1.5b-instruct";

/// The quantized weights.
pub const WEIGHTS: HubFile = HubFile {
    repo: "Qwen/Qwen2.5-1.5B-Instruct-GGUF",
    revision: "91cad51170dc346986eccefdc2dd33a9da36ead9",
    path: "qwen2.5-1.5b-instruct-q4_k_m.gguf",
    size: 1_117_320_736,
    sha256: "6a1a2eb6d15622bf3c96857206351ba97e1af16c30d7a74ee38970e434e9407e",
};
/// Its tokenizer.
pub const TOKENIZER: HubFile = HubFile {
    repo: "Qwen/Qwen2.5-1.5B-Instruct",
    revision: "989aa7980e4cf806f80c7fef2b1adb7bc71aa306",
    path: "tokenizer.json",
    size: 7_031_645,
    sha256: "c0382117ea329cdf097041132f6d735924b697924d6f6fc3945713e96ce87539",
};

/// The larger model, for tool calls (ADR-183): Qwen3-4B-Instruct-2507, quantized to q4_k_m.
pub const MODEL_4B: &str = "qwen3-4b-instruct";
const WEIGHTS_4B: HubFile = HubFile {
    repo: "unsloth/Qwen3-4B-Instruct-2507-GGUF",
    revision: "a06e946bb6b655725eafa393f4a9745d460374c9",
    path: "Qwen3-4B-Instruct-2507-Q4_K_M.gguf",
    size: 2_497_281_120,
    sha256: "3605803b982cb64aead44f6c1b2ae36e3acdb41d8e46c8a94c6533bc4c67e597",
};
const TOKENIZER_4B: HubFile = HubFile {
    repo: "Qwen/Qwen3-4B-Instruct-2507",
    revision: "cdbee75f17c01a7cc42f958dc650907174af0554",
    path: "tokenizer.json",
    size: 11_422_654,
    sha256: "aeb13307a71acd8fe81861d94ad54ab689df773318809eed3cbe794b4492dae4",
};

/// A chat model Fusion runs itself: its name, and the two files it's made of.
#[derive(Debug, Clone, Copy)]
pub struct Own {
    pub name: &'static str,
    /// What a taught model says it was taught on (its adapter's `base_model_name_or_path`).
    pub base: &'static str,
    pub weights: HubFile,
    pub tokenizer: HubFile,
}

/// The models there are, the one used unless another is picked first.
pub const OWN: [Own; 2] = [
    Own {
        name: MODEL,
        base: crate::qwen::BASE_REPO,
        weights: WEIGHTS,
        tokenizer: TOKENIZER,
    },
    Own {
        name: MODEL_4B,
        base: crate::qwen::BASE_REPO_4B,
        weights: WEIGHTS_4B,
        tokenizer: TOKENIZER_4B,
    },
];

impl Own {
    /// The model of this name (one that isn't there: the first).
    pub fn named(name: &str) -> &'static Own {
        OWN.iter().find(|o| o.name == name).unwrap_or(&OWN[0])
    }

    /// The model taught models of this base are taught on.
    pub fn of_base(base: &str) -> &'static Own {
        OWN.iter().find(|o| o.base == base).unwrap_or(&OWN[0])
    }

    /// The weights and tokenizer under `cache`, downloaded first if they aren't there yet.
    pub fn fetch(&self, cache: &Path, log: &dyn Fn(&str)) -> Result<(PathBuf, PathBuf)> {
        Ok((
            hub_file(cache, &self.weights, log)?,
            hub_file(cache, &self.tokenizer, log)?,
        ))
    }

    /// Whether both files are already in `cache` (at their full size), so a first answer won't wait for a download.
    pub fn is_downloaded(&self, cache: &Path) -> bool {
        [self.weights, self.tokenizer].iter().all(|f| {
            f.local_path(cache)
                .metadata()
                .is_ok_and(|m| m.is_file() && m.len() == f.size)
        })
    }
}

/// The most tokens a prompt and its reply may take together here (the model reads 32k; a CPU is slow past this).
pub const CONTEXT: usize = 8192;
/// What the model is told when the conversation brings no instructions of its own.
const DEFAULT_SYSTEM: &str = "You are a helpful assistant.";
pub(crate) const IM_END: &str = "<|im_end|>";
const END_OF_TEXT: &str = "<|endoftext|>";

/// The first model's files under `cache`, downloaded first if they aren't there yet.
pub fn fetch(cache: &Path, log: &dyn Fn(&str)) -> Result<(PathBuf, PathBuf)> {
    OWN[0].fetch(cache, log)
}

/// Whether the first model's files are already in `cache`.
pub fn is_downloaded(cache: &Path) -> bool {
    OWN[0].is_downloaded(cache)
}

/// A message's words: a string, or the text parts of a list of parts (pictures are left out: this model reads none).
fn words(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter_map(|p| match p {
                Value::String(s) => Some(s.as_str()),
                p => p.get("text").and_then(Value::as_str),
            })
            .collect::<Vec<_>>()
            .join("\n"),
        Value::Null => String::new(),
        v => v.to_string(),
    }
}

/// A tool in the template's form: the function's own description (OpenAI's `{"type": "function", "function": {..}}`
/// as it comes).
fn tool_line(tool: &Value) -> String {
    serde_json::to_string(tool).unwrap_or_default()
}

/// One call an assistant message made, as the template writes it.
fn call_block(call: &Value) -> String {
    let f = call.get("function").unwrap_or(call);
    let name = f.get("name").and_then(Value::as_str).unwrap_or_default();
    let args = match f.get("arguments") {
        Some(Value::String(s)) => {
            serde_json::from_str::<Value>(s).unwrap_or(Value::String(s.clone()))
        }
        Some(v) => v.clone(),
        None => Value::Object(Default::default()),
    };
    let json = serde_json::json!({"name": name, "arguments": args});
    format!("<tool_call>\n{json}\n</tool_call>")
}

/// The conversation as the model reads it (Qwen2.5's chat template), ending where the assistant's reply starts.
pub fn render(messages: &[Value], tools: &[Value]) -> String {
    let role = |m: &Value| {
        m.get("role")
            .and_then(Value::as_str)
            .unwrap_or("user")
            .to_string()
    };
    let first_system = messages.first().filter(|m| role(m) == "system");
    let system = first_system
        .map(|m| words(m.get("content").unwrap_or(&Value::Null)))
        .unwrap_or_else(|| DEFAULT_SYSTEM.to_string());
    let mut out = String::from("<|im_start|>system\n");
    out.push_str(&system);
    if !tools.is_empty() {
        out.push_str(
            "\n\n# Tools\n\nYou may call one or more functions to assist with the user query.\n\n\
             You are provided with function signatures within <tools></tools> XML tags:\n<tools>",
        );
        for t in tools {
            out.push('\n');
            out.push_str(&tool_line(t));
        }
        out.push_str(
            "\n</tools>\n\nFor each function call, return a json object with function name and arguments within \
             <tool_call></tool_call> XML tags:\n<tool_call>\n{\"name\": <function-name>, \"arguments\": \
             <args-json-object>}\n</tool_call>",
        );
    }
    out.push_str("<|im_end|>\n");
    let rest = if first_system.is_some() {
        &messages[1..]
    } else {
        messages
    };
    let mut i = 0;
    while i < rest.len() {
        let m = &rest[i];
        let r = role(m);
        let content = words(m.get("content").unwrap_or(&Value::Null));
        match r.as_str() {
            "tool" | "function" => {
                out.push_str("<|im_start|>user");
                while i < rest.len() && matches!(role(&rest[i]).as_str(), "tool" | "function") {
                    let c = words(rest[i].get("content").unwrap_or(&Value::Null));
                    out.push_str("\n<tool_response>\n");
                    out.push_str(&c);
                    out.push_str("\n</tool_response>");
                    i += 1;
                }
                out.push_str("<|im_end|>\n");
                continue;
            }
            "assistant" => {
                out.push_str("<|im_start|>assistant");
                if !content.is_empty() {
                    out.push('\n');
                    out.push_str(&content);
                }
                if let Some(Value::Array(calls)) = m.get("tool_calls") {
                    for c in calls {
                        out.push('\n');
                        out.push_str(&call_block(c));
                    }
                }
                out.push_str("<|im_end|>\n");
            }
            other => {
                // "developer" is how newer clients say "system"
                let r = if other == "developer" {
                    "system"
                } else {
                    other
                };
                out.push_str(&format!("<|im_start|>{r}\n{content}<|im_end|>\n"));
            }
        }
        i += 1;
    }
    out.push_str("<|im_start|>assistant\n");
    out
}

/// The calls a reply makes (name, arguments as a JSON object), and its words with the call blocks taken out. A block
/// whose JSON doesn't read is left in the words.
pub fn tool_calls(reply: &str) -> (String, Vec<(String, Value)>) {
    let mut calls = Vec::new();
    let mut text = String::new();
    let mut rest = reply;
    while let Some(at) = rest.find("<tool_call>") {
        text.push_str(&rest[..at]);
        let after = &rest[at + "<tool_call>".len()..];
        let (body, next) = match after.find("</tool_call>") {
            Some(end) => (&after[..end], &after[end + "</tool_call>".len()..]),
            None => (after, ""),
        };
        match serde_json::from_str::<Value>(body.trim()) {
            Ok(v) if v.get("name").and_then(Value::as_str).is_some() => {
                let name = v
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                let args = match v.get("arguments") {
                    Some(Value::String(s)) => {
                        serde_json::from_str(s).unwrap_or(Value::Object(Default::default()))
                    }
                    Some(a) => a.clone(),
                    None => Value::Object(Default::default()),
                };
                calls.push((name, args));
            }
            _ => {
                text.push_str("<tool_call>");
                text.push_str(body);
            }
        }
        rest = next;
    }
    text.push_str(rest);
    (text.trim().to_string(), calls)
}

/// How a reply is sampled.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sample {
    /// 0 (or less): always the likeliest token.
    pub temperature: f64,
    pub top_p: f64,
    /// The most tokens the reply may have.
    pub max_tokens: usize,
    pub seed: u64,
    /// Keep the prompt in memory after the reply, so that the next one that starts the same is read from where they
    /// part: for asks that come one after another. The next reply without it gives the memory back.
    pub hold: bool,
}

impl Default for Sample {
    fn default() -> Sample {
        Sample {
            temperature: 0.7,
            top_p: 0.8,
            max_tokens: 1024,
            seed: 299_792_458,
            hold: false,
        }
    }
}

/// Why a reply stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Finish {
    /// The model ended it.
    Stop,
    /// It reached `max_tokens` or the context.
    Length,
    /// The caller stopped listening.
    Cancelled,
}

/// A reply: its words, the tokens read and written, and why it stopped.
#[derive(Debug, Clone, PartialEq)]
pub struct Reply {
    pub text: String,
    pub prompt_tokens: usize,
    pub completion_tokens: usize,
    pub finish: Finish,
}

/// A loaded model.
pub struct ChatModel {
    model: Qwen,
    tokenizer: Tokenizer,
    device: Device,
    stops: Vec<u32>,
    held: Held,
}

impl ChatModel {
    /// The model from its files.
    pub fn load(weights: &Path, tokenizer: &Path, device: &Device) -> Result<ChatModel> {
        let model = Qwen::load(weights, CONTEXT, device)?;
        let tokenizer = Tokenizer::from_file(tokenizer)
            .map_err(|e| Error(format!("the chat model's tokenizer didn't load: {e}")))?;
        let stops = [IM_END, END_OF_TEXT]
            .iter()
            .filter_map(|t| tokenizer.token_to_id(t))
            .collect::<Vec<_>>();
        if stops.is_empty() {
            return Err(Error(
                "the chat model's tokenizer has no end-of-turn token".into(),
            ));
        }
        Ok(ChatModel {
            model,
            tokenizer,
            device: device.clone(),
            stops,
            held: Held::default(),
        })
    }

    /// Answers with what a taught model adds from now on (None: as it came).
    pub fn set_lora(&mut self, lora: Option<Lora>) -> Result<()> {
        self.held.ids.clear();
        self.model.set_lora(lora)
    }

    /// What a taught model adds, read from its folder onto this model's device.
    pub fn read_lora(&self, dir: &Path) -> Result<Lora> {
        Lora::load(dir, &self.device)
    }

    /// The same from its two files' bytes: its configuration and its weights.
    pub fn read_lora_of(&self, (config, weights): (&[u8], &[u8])) -> Result<Lora> {
        Lora::read(config, weights, &self.device)
    }

    /// The number of tokens `text` takes.
    pub fn count(&self, text: &str) -> Result<usize> {
        self.tokenizer
            .encode(text, false)
            .map(|e| e.get_ids().len())
            .map_err(|e| Error(format!("the prompt didn't tokenize: {e}")))
    }

    /// The reply to `prompt` (a [`render`]ed conversation). Each new piece of text goes to `piece` as it's made;
    /// `piece` returns false to stop.
    pub fn generate(
        &mut self,
        prompt: &str,
        sample: &Sample,
        piece: &mut dyn FnMut(&str) -> bool,
    ) -> Result<Reply> {
        let ids = self
            .tokenizer
            .encode(prompt, false)
            .map_err(|e| Error(format!("the prompt didn't tokenize: {e}")))?
            .get_ids()
            .to_vec();
        if ids.len() + 16 > CONTEXT {
            return Err(Error(format!(
                "the conversation is too long for Fusion's own model: {} tokens, it reads at most {CONTEXT}. \
                 Shorten it, or pick a larger model in Settings › AI",
                ids.len()
            )));
        }
        let sampling = if sample.temperature <= 0.0 {
            Sampling::ArgMax
        } else {
            Sampling::TopP {
                p: sample.top_p.clamp(0.05, 1.0),
                temperature: sample.temperature,
            }
        };
        let same = self.held.same(&ids);
        self.model.back_to(same)?;
        let (model, tokenizer, device) = (&mut self.model, &self.tokenizer, &self.device);
        let mut read = |ids: &[u32], pos: usize| {
            let from = if pos == 0 { same } else { 0 };
            model.forward(
                &Tensor::new(&ids[from..], device)?.unsqueeze(0)?,
                pos + from,
            )
        };
        let decode = |out: &[u32]| {
            tokenizer
                .decode(out, true)
                .map_err(|e| Error(format!("the reply didn't decode: {e}")))
        };
        let reply = write(
            &mut read,
            &decode,
            ids.clone(),
            CONTEXT,
            &self.stops,
            sampling,
            1.1,
            sample,
            piece,
        );
        if sample.hold && reply.is_ok() {
            self.held.ids = ids;
        } else {
            self.model.clear();
        }
        reply
    }
}

/// The prompt a model still has in memory, when it was told to keep it.
#[derive(Default)]
pub(crate) struct Held {
    pub ids: Vec<u32>,
}

impl Held {
    /// How many tokens `ids` starts with that are still in memory. The last is always read: its scores are what
    /// the reply starts from. What was held is forgotten until the caller says so again.
    pub fn same(&mut self, ids: &[u32]) -> usize {
        std::mem::take(&mut self.ids)
            .iter()
            .zip(ids)
            .take_while(|(a, b)| a == b)
            .count()
            .min(ids.len().saturating_sub(1))
    }
}

/// A reply written token by token: `read` gives the scores of the token after those it's given (which come at the
/// place given), `decode` the words of the tokens so far. `again` makes a token of the last 64 less likely to come
/// again (1: no less).
#[expect(
    clippy::too_many_arguments,
    reason = "each is one plain part of the loop both models share"
)]
pub(crate) fn write(
    read: &mut dyn FnMut(&[u32], usize) -> Result<Tensor>,
    decode: &dyn Fn(&[u32]) -> Result<String>,
    ids: Vec<u32>,
    context: usize,
    stops: &[u32],
    sampling: Sampling,
    again: f32,
    sample: &Sample,
    piece: &mut dyn FnMut(&str) -> bool,
) -> Result<Reply> {
    let room = context
        .saturating_sub(ids.len())
        .min(sample.max_tokens.max(1));
    let mut pick = LogitsProcessor::from_sampling(sample.seed, sampling);
    let prompt_tokens = ids.len();
    let mut out: Vec<u32> = Vec::new();
    let mut shown = 0usize;
    let mut text = String::new();
    let mut finish = Finish::Length;
    let mut next_input = ids;
    let mut pos = 0usize;
    for _ in 0..room {
        let logits = read(&next_input, pos)?.squeeze(0)?;
        pos += next_input.len();
        let logits = if out.is_empty() || again == 1.0 {
            logits
        } else {
            let from = out.len().saturating_sub(64);
            candle_transformers::utils::apply_repeat_penalty(&logits, again, &out[from..])?
        };
        let next = pick.sample(&logits)?;
        if stops.contains(&next) {
            finish = Finish::Stop;
            break;
        }
        out.push(next);
        next_input = vec![next];
        // whole characters only: a token can end in the middle of one
        let all = decode(&out)?;
        if all.len() > shown && !all.ends_with('\u{fffd}') {
            let new = all[shown..].to_string();
            shown = all.len();
            text = all;
            if !piece(&new) {
                finish = Finish::Cancelled;
                break;
            }
        }
    }
    let all = decode(&out)?;
    if all.len() > shown && finish != Finish::Cancelled {
        piece(&all[shown..]);
    }
    if all.len() >= text.len() {
        text = all;
    }
    Ok(Reply {
        text,
        prompt_tokens,
        completion_tokens: out.len(),
        finish,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn what_is_still_in_memory() {
        let mut h = Held {
            ids: vec![1, 2, 3, 4],
        };
        assert_eq!(h.same(&[1, 2, 9]), 2);
        // forgotten until it's held again
        assert_eq!(h.same(&[1, 2, 9]), 0);
        h.ids = vec![1, 2, 3];
        assert_eq!(h.same(&[1, 2, 3]), 2);
        assert_eq!(h.same(&[]), 0);
    }

    #[test]
    fn a_conversation_in_the_models_template() {
        let p = render(
            &[
                json!({"role": "system", "content": "Be brief."}),
                json!({"role": "user", "content": [{"type": "text", "text": "Hi"}, {"type": "image_url"}]}),
            ],
            &[],
        );
        assert_eq!(
            p,
            "<|im_start|>system\nBe brief.<|im_end|>\n<|im_start|>user\nHi<|im_end|>\n<|im_start|>assistant\n"
        );
        let p = render(&[json!({"role": "user", "content": "Hi"})], &[]);
        assert!(p.starts_with("<|im_start|>system\nYou are a helpful assistant.<|im_end|>\n"));
    }

    #[test]
    fn tools_their_calls_and_answers() {
        let tool = json!({"type": "function", "function": {"name": "search", "parameters": {"type": "object"}}});
        let p = render(
            &[
                json!({"role": "user", "content": "Find cats"}),
                json!({"role": "assistant", "content": null, "tool_calls": [
                    {"id": "c1", "type": "function", "function": {"name": "search", "arguments": "{\"q\": \"cats\"}"}}
                ]}),
                json!({"role": "tool", "tool_call_id": "c1", "content": "3 found"}),
                json!({"role": "tool", "tool_call_id": "c2", "content": "none"}),
            ],
            &[tool],
        );
        assert!(p.contains("# Tools"));
        assert!(p.contains("<tools>\n{\"function\""));
        assert!(p.contains(
            "<|im_start|>assistant\n<tool_call>\n{\"arguments\":{\"q\":\"cats\"},\"name\":\"search\"}\n</tool_call><|im_end|>"
        ));
        assert!(p.contains(
            "<|im_start|>user\n<tool_response>\n3 found\n</tool_response>\n<tool_response>\nnone\n</tool_response><|im_end|>"
        ));
        assert!(p.ends_with("<|im_start|>assistant\n"));
    }

    #[test]
    fn calls_read_from_a_reply() {
        let (text, calls) = tool_calls(
            "Let me look.\n<tool_call>\n{\"name\": \"search\", \"arguments\": {\"q\": \"cats\"}}\n</tool_call>\n\
             <tool_call>{\"name\": \"open\", \"arguments\": \"{\\\"id\\\": 4}\"}</tool_call>",
        );
        assert_eq!(text, "Let me look.");
        assert_eq!(
            calls,
            vec![
                ("search".to_string(), json!({"q": "cats"})),
                ("open".to_string(), json!({"id": 4}))
            ]
        );
        let (text, calls) = tool_calls("no calls <tool_call>not json</tool_call> here");
        assert!(calls.is_empty());
        assert_eq!(text, "no calls <tool_call>not json here");
    }

    /// The real model, when FUSION_CHAT_DIR has its two files: it answers a simple question.
    #[test]
    fn answers_with_the_real_model() -> Result<()> {
        let Some(dir) = std::env::var_os("FUSION_CHAT_DIR").map(PathBuf::from) else {
            return Ok(());
        };
        let mut m = ChatModel::load(
            &dir.join(WEIGHTS.path),
            &dir.join(TOKENIZER.path),
            &Device::Cpu,
        )?;
        let prompt = render(
            &[json!({"role": "user", "content": "What is 2 + 2? Answer with the number only."})],
            &[],
        );
        let sample = Sample {
            temperature: 0.0,
            max_tokens: 8,
            ..Sample::default()
        };
        let mut pieces = String::new();
        let r = m.generate(&prompt, &sample, &mut |p| {
            pieces.push_str(p);
            true
        })?;
        assert!(r.text.contains('4'), "{r:?}");
        assert_eq!(pieces, r.text);
        Ok(())
    }
}
