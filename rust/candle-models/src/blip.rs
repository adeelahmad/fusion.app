//! BLIP-large picture captioning (Salesforce, BSD-3-Clause; ADR-070), quantized to q4k by candle's maintainers
//! (`lmz/candle-blip`), on candle-transformers' model code. The pixels come in ready (fusion-images' `describe`:
//! 384 × 384, CLIP-normalised, CHW); greedy decoding writes the caption. The weights (271 MB) and tokenizer download
//! on first use into the cache folder the caller gives, pinned by revision, size and SHA-256 ([`fetch`]).

use std::path::{Path, PathBuf};

use candle_core::{Device, Module, Tensor};
use candle_transformers::generation::LogitsProcessor;
use candle_transformers::models::{blip, quantized_blip};
use tokenizers::Tokenizer;

use crate::fetch::{HubFile, hub_file};
use crate::{Error, Result};

const REPO: &str = "lmz/candle-blip";
const REVISION: &str = "73d3c462fe07bf5ed3d65afc9d1ff063b391952e";

/// The quantized weights.
pub const WEIGHTS: HubFile = HubFile {
    repo: REPO,
    revision: REVISION,
    path: "blip-image-captioning-large-q4k.gguf",
    size: 270_847_360,
    sha256: "c7f7a3e19a562c0cfef02d023562705050fa555a79296f5d44d5047167571533",
};
/// BLIP's BERT tokenizer.
pub const TOKENIZER: HubFile = HubFile {
    repo: REPO,
    revision: REVISION,
    path: "tokenizer.json",
    size: 711_396,
    sha256: "d241a60d5e8f04cc1b2b3e9ef7a4921b27bf526d9f6050ab90f9267a1f9e5c66",
};

/// The side the pixels come in at.
pub const SIDE: usize = 384;
/// A caption is at most this many tokens.
pub const MAX_TOKENS: usize = 40;
const BOS: u32 = 30522;
const SEP: u32 = 102;

/// The weights and tokenizer under `cache`, downloaded first if they aren't there yet.
pub fn fetch(cache: &Path, log: &dyn Fn(&str)) -> Result<(PathBuf, PathBuf)> {
    Ok((
        hub_file(cache, &WEIGHTS, log)?,
        hub_file(cache, &TOKENIZER, log)?,
    ))
}

/// A loaded captioner.
pub struct Captioner {
    model: quantized_blip::BlipForConditionalGeneration,
    tokenizer: Tokenizer,
    device: Device,
}

impl Captioner {
    /// The model from its files.
    pub fn load(weights: &Path, tokenizer: &Path, device: &Device) -> Result<Captioner> {
        let vb = quantized_blip::VarBuilder::from_gguf(weights, device)?;
        let model = quantized_blip::BlipForConditionalGeneration::new(
            &blip::Config::image_captioning_large(),
            vb,
        )?;
        let tokenizer = Tokenizer::from_file(tokenizer)
            .map_err(|e| Error(format!("BLIP's tokenizer didn't load: {e}")))?;
        Ok(Captioner {
            model,
            tokenizer,
            device: device.clone(),
        })
    }

    /// The caption for one picture's pixels (3 × 384 × 384, CHW, normalised).
    pub fn caption(&mut self, pixels: &[f32]) -> Result<String> {
        if pixels.len() != 3 * SIDE * SIDE {
            return Err(Error(format!(
                "BLIP takes 3 × {SIDE} × {SIDE} pixels, not {}",
                pixels.len()
            )));
        }
        let image = Tensor::from_slice(pixels, (1, 3, SIDE, SIDE), &self.device)?;
        let embeds = self.model.vision_model().forward(&image)?;
        self.model.reset_kv_cache();
        let mut greedy = LogitsProcessor::new(0, None, None);
        let mut tokens = vec![BOS];
        for i in 0..MAX_TOKENS {
            let from = if i == 0 { 0 } else { tokens.len() - 1 };
            let ids = Tensor::new(&tokens[from..], &self.device)?.unsqueeze(0)?;
            let logits = self.model.text_decoder().forward(&ids, &embeds)?;
            let logits = logits.squeeze(0)?;
            let logits = logits.get(logits.dim(0)? - 1)?;
            let next = greedy.sample(&logits)?;
            if next == SEP {
                break;
            }
            tokens.push(next);
        }
        self.model.reset_kv_cache();
        self.tokenizer
            .decode(&tokens[1..], true)
            .map_err(|e| Error(format!("BLIP's words didn't decode: {e}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The real model, when FUSION_BLIP_DIR has its two files (the weights' and tokenizer's file names): a picture
    /// half sky blue over half grass green gets a caption.
    #[test]
    fn captions_a_picture_with_the_real_model() -> Result<()> {
        let Some(dir) = std::env::var_os("FUSION_BLIP_DIR").map(PathBuf::from) else {
            return Ok(());
        };
        let mut c = Captioner::load(
            &dir.join(WEIGHTS.path),
            &dir.join(TOKENIZER.path),
            &Device::Cpu,
        )?;
        let (mean, std) = (
            [0.481_454_66f32, 0.457_827_5, 0.408_210_73],
            [0.268_629_54f32, 0.261_302_6, 0.275_777_1],
        );
        let plane = SIDE * SIDE;
        let mut px = vec![0f32; 3 * plane];
        for at in 0..plane {
            let rgb = if at < plane / 2 {
                [0.53, 0.81, 0.92]
            } else {
                [0.13, 0.55, 0.13]
            };
            for ch in 0..3 {
                px[ch * plane + at] = (rgb[ch] - mean[ch]) / std[ch];
            }
        }
        let words = c.caption(&px)?;
        assert!(!words.trim().is_empty(), "{words:?}");
        eprintln!("caption: {words}");
        assert!(c.caption(&[0.0; 3]).is_err());
        Ok(())
    }
}
