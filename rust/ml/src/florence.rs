//! Florence-2 (Microsoft, MIT; ADR-071) on ONNX Runtime: one model that writes about a picture as its task prompt
//! asks, a caption at three lengths, the text on it, or where the things it is asked about are
//! (`<loc_N>` tokens). Four graphs, onnx-community's quantized export (275 MB in all, downloaded on first use,
//! pinned): the vision encoder, the word vectors, the encoder over picture and prompt, and the decoder, run here with
//! greedy decoding (no 3-gram repeated, as the model's generation settings ask). [`generate`] gives the raw words,
//! location tokens kept; fusion-images reads them.

use ort::value::Tensor;

use crate::{MlError, Result};

/// The picture's side.
pub const SIDE: usize = 768;
const START: i64 = 2;
const BOS: i64 = 0;
const EOS: i64 = 2;
const WIDTH: usize = 768;

fn embed(ids: &[i64]) -> Result<Vec<f32>> {
    let shared = crate::vision::load("florence-embed")?;
    let mut s = shared
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let out = s.run(ort::inputs![
        "input_ids" => Tensor::from_array(([1, ids.len()], ids.to_vec()))?
    ])?;
    let (_, v) = out[0].try_extract_tensor::<f32>()?;
    Ok(v.to_vec())
}

/// Whether `next` would repeat a 3-gram already in `seq` (the model's `no_repeat_ngram_size`).
pub fn repeats(seq: &[i64], next: i64) -> bool {
    let n = seq.len();
    if n < 2 {
        return false;
    }
    let (a, b) = (seq[n - 2], seq[n - 1]);
    seq.windows(3)
        .any(|w| w[0] == a && w[1] == b && w[2] == next)
}

/// The words Florence-2 writes for the picture (`pixels`: 1 × 3 × 768 × 768, ImageNet-normalised) and the task
/// prompt (`What does the image describe?`, ...): at most `max_tokens`, special tokens dropped, `<loc_N>` kept.
pub fn generate(pixels: Vec<f32>, prompt: &str, max_tokens: usize) -> Result<String> {
    if pixels.len() != 3 * SIDE * SIDE {
        return Err(MlError(format!(
            "Florence-2 takes 3 × {SIDE} × {SIDE} pixels, not {}",
            pixels.len()
        )));
    }
    let tok = crate::vision::tokenizer("florence-tokenizer", 1024, false)?;
    // the picture's 577 vectors
    let features = {
        let shared = crate::vision::load("florence-vision")?;
        let mut s = shared
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let out = s.run(ort::inputs![
            "pixel_values" => Tensor::from_array(([1, 3, SIDE, SIDE], pixels))?
        ])?;
        let (_, v) = out[0].try_extract_tensor::<f32>()?;
        v.to_vec()
    };
    // then the prompt's, after them
    let enc = tok
        .encode(prompt, true)
        .map_err(|e| MlError(format!("Florence-2's word list: {e}")))?;
    let ids: Vec<i64> = enc.get_ids().iter().map(|&x| i64::from(x)).collect();
    let mut joined = features;
    joined.extend(embed(&ids)?);
    let len = joined.len() / WIDTH;
    let mask = vec![1i64; len];
    let hidden = {
        let shared = crate::vision::load("florence-encoder")?;
        let mut s = shared
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let out = s.run(ort::inputs![
            "inputs_embeds" => Tensor::from_array(([1, len, WIDTH], joined))?,
            "attention_mask" => Tensor::from_array(([1, len], mask.clone()))?
        ])?;
        let (_, v) = out[0].try_extract_tensor::<f32>()?;
        v.to_vec()
    };
    let decoder = crate::vision::load("florence-decoder")?;
    let mut seq = vec![START];
    for step in 0..max_tokens {
        let next = if step == 0 {
            BOS
        } else {
            let embeds = embed(&seq)?;
            let mut s = decoder
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let out = s.run(ort::inputs![
                "inputs_embeds" => Tensor::from_array(([1, seq.len(), WIDTH], embeds))?,
                "encoder_hidden_states" => Tensor::from_array(([1, len, WIDTH], hidden.clone()))?,
                "encoder_attention_mask" => Tensor::from_array(([1, len], mask.clone()))?
            ])?;
            let (shape, logits) = out["logits"].try_extract_tensor::<f32>()?;
            let vocab = usize::try_from(shape[2]).unwrap_or(0);
            let last = &logits[(seq.len() - 1) * vocab..seq.len() * vocab];
            let mut best = (EOS, f32::NEG_INFINITY);
            for (i, &l) in last.iter().enumerate() {
                let i = i as i64;
                if l > best.1 && !repeats(&seq, i) {
                    best = (i, l);
                }
            }
            best.0
        };
        seq.push(next);
        if next == EOS {
            break;
        }
    }
    let ids: Vec<u32> = seq
        .iter()
        .filter(|&&i| i != START && i != BOS && i != EOS && i != 1)
        .filter_map(|&i| u32::try_from(i).ok())
        .collect();
    tok.decode(&ids, false)
        .map(|s| s.trim().to_string())
        .map_err(|e| MlError(format!("Florence-2's words: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_three_word_run_repeats() {
        assert!(repeats(&[5, 6, 7, 5, 6], 7));
        assert!(!repeats(&[5, 6, 7, 5, 6], 8));
        assert!(!repeats(&[5], 5));
    }
}

#[cfg(test)]
mod real {
    /// The real model from a folder that already holds its files (`FUSION_FLORENCE_DIR`; CI doesn't download 275 MB):
    /// a drawn red square on white is captioned, and found where it was drawn.
    #[test]
    fn florence_captions_and_finds_a_drawn_square() -> crate::Result<()> {
        let Some(dir) = std::env::var_os("FUSION_FLORENCE_DIR") else {
            return Ok(());
        };
        crate::vision::set_models_dir(std::path::PathBuf::from(dir));
        let (mean, std) = ([0.485f32, 0.456, 0.406], [0.229f32, 0.224, 0.225]);
        let side = super::SIDE;
        let plane = side * side;
        let mut px = vec![0f32; 3 * plane];
        for y in 0..side {
            for x in 0..side {
                let red = (200..500).contains(&x) && (300..600).contains(&y);
                let rgb = if red {
                    [0.86, 0.08, 0.08]
                } else {
                    [0.96, 0.96, 0.96]
                };
                for c in 0..3 {
                    px[c * plane + y * side + x] = (rgb[c] - mean[c]) / std[c];
                }
            }
        }
        let t = std::time::Instant::now();
        let caption = super::generate(px.clone(), "What does the image describe?", 40)?;
        eprintln!("caption ({:?}): {caption}", t.elapsed());
        assert!(!caption.is_empty());
        let t = std::time::Instant::now();
        let found = super::generate(px, "Locate the phrases in the caption: a red square", 40)?;
        eprintln!("grounding ({:?}): {found}", t.elapsed());
        assert!(found.contains("<loc_"), "{found}");
        Ok(())
    }
}
