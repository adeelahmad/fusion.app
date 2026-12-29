//! pytts's PyTorch-only models on candle (Hugging Face's Rust ML framework), giving the same results as
//! the Python pipeline (pytts/pipeline.py) does with PyTorch:
//!
//! - [`translator`]: hasyarshad/roman-urdu-translator (MIT), what `serve.Translator(<dir>/export)
//!   .translate(chunk, "en")` and `serve.detect_target_language(chunk)` do: the model rebuilt from
//!   model.pt (read with candle's PyTorch pickle reader, no conversion), the joint byte-level BPE
//!   tokenizer through `tokenizers`, greedy decoding, and Arabic-script Urdu romanised with
//!   roman_urdu_map.json first ([`urdu`]).
//! - [`inavamos`]: inaVAMOS's `Segmenter(device=..., batch_size=...)(audio)`, the music/speech check:
//!   music2vec's CNN and first transformer layer, the two frame classifiers, the 30 s windows with
//!   2.5 s of context, librosa's binary Viterbi smoothing and the combined timeline of speech, music,
//!   speech+music and other. Its weights are research-only: they're downloaded on first use into the
//!   model cache folder the caller gives ([`fetch`]), never bundled.
//! - [`blip`]: Salesforce's BLIP-large picture captioner (BSD-3-Clause), quantized, on candle-transformers' model
//!   code: the built-in captioner behind fusion-images' `describe` (ADR-070).
//! - [`pocket`]: Kyutai's Pocket TTS (CC BY 4.0), text read aloud in seven languages (ADR-137).
//! - [`zonos`]: Zyphra's ZONOS3-Mini (Apache-2.0), text read aloud in Punjabi and Urdu, and in a copied voice (ADR-181).
//!
//! - [`qwen`] and [`teach`]: the chat model's layers, and teaching it from the owner's examples (ADR-146).
//!
//! They run on the CPU, or on Metal with the `metal` feature (Macs).

#![deny(unsafe_code)]

pub mod blip;
pub mod chat;
pub mod fetch;
pub mod gemma;
pub mod inavamos;
pub mod pocket;
pub mod pystr;
pub mod qa;
pub mod qwen;
pub mod teach;
pub mod translator;
pub mod urdu;
pub mod viterbi;
pub mod zonos;

mod layers;

pub use candle_core::{Device, Tensor as CandleTensor};

/// Why a model can't load or run, worded for the person reading the run's log.
#[derive(Debug, Clone, PartialEq)]
pub struct Error(pub String);

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

impl From<candle_core::Error> for Error {
    fn from(e: candle_core::Error) -> Error {
        Error(format!("candle: {e}"))
    }
}

pub type Result<T> = std::result::Result<T, Error>;

/// The device a model should use, as settings.torch_device picks it: "auto" (or "") takes Metal when this
/// build has it and the machine answers, "mps" or "metal" takes Metal when `allow_metal` (the translator
/// passes false: it's slower there than on the CPU), anything else, or a device that can't be reached,
/// is the CPU. Never fails: the CPU is always there.
pub fn pick_device(pref: &str, allow_metal: bool) -> Device {
    let wants_metal = match pref {
        "" | "auto" => allow_metal,
        "mps" | "metal" => allow_metal,
        _ => false,
    };
    if wants_metal && let Some(d) = metal() {
        return d;
    }
    Device::Cpu
}

/// The device's name as pytts's settings spell it.
pub fn device_name(device: &Device) -> &'static str {
    match device {
        Device::Cpu => "cpu",
        Device::Metal(_) => "mps",
        Device::Cuda(_) => "cuda",
    }
}

#[cfg(feature = "metal")]
fn metal() -> Option<Device> {
    Device::new_metal(0).ok()
}

#[cfg(not(feature = "metal"))]
fn metal() -> Option<Device> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cpu_is_always_there() {
        assert!(matches!(pick_device("cpu", true), Device::Cpu));
        assert!(matches!(pick_device("cuda", true), Device::Cpu));
        assert!(matches!(pick_device("mps", false), Device::Cpu));
        assert!(matches!(pick_device("auto", false), Device::Cpu));
        assert_eq!(device_name(&Device::Cpu), "cpu");
    }
}
