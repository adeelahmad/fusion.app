//! Whether English text reads positive or negative, with Google's MobileBERT text classifier (ADR-137): 26 MB,
//! trained on film reviews. It reads up to 128 word pieces at a time; its word list is inside its file.
//!
//! Google's average-word classifier, learnt from the same reviews, is here too ([`by_words`]): under 1 MB and done in
//! a moment. It knows 10,000 words and not their order, so "not good" is as good as "good, not".

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock, PoisonError};

use ort::session::Session;
use ort::value::Tensor;
use tokenizers::Tokenizer;

use crate::{MlError, Result, litert};

pub const MODEL_NAME: &str = "mobilebert-sentiment";
const ID: &str = "mp-sentiment";
/// The word pieces it reads at once, its own two marks among them.
const LONG: usize = 128;

struct Loaded {
    words: Tokenizer,
    session: Session,
}

fn words(vocab: &str) -> Result<Tokenizer> {
    let vocab: serde_json::Map<String, serde_json::Value> = vocab
        .lines()
        .enumerate()
        .map(|(i, w)| (w.trim_end().to_string(), i.into()))
        .collect();
    let spec = serde_json::json!({
        "version": "1.0", "truncation": null, "padding": null, "added_tokens": [],
        "normalizer": {"type": "BertNormalizer", "clean_text": true, "handle_chinese_chars": true,
                       "strip_accents": null, "lowercase": true},
        "pre_tokenizer": {"type": "BertPreTokenizer"}, "post_processor": null, "decoder": null,
        "model": {"type": "WordPiece", "unk_token": "[UNK]", "continuing_subword_prefix": "##",
                  "max_input_chars_per_word": 100, "vocab": vocab}
    });
    Tokenizer::from_bytes(spec.to_string()).map_err(|e| MlError(format!("the word list: {e}")))
}

fn loaded() -> Result<&'static Mutex<Loaded>> {
    static L: OnceLock<Mutex<Loaded>> = OnceLock::new();
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(l) = L.get() {
        return Ok(l);
    }
    let words = litert::with(&format!("{ID}/vocab.txt"), |b| {
        words(&String::from_utf8_lossy(b))
    })?;
    let session = litert::session(ID, crate::vision::threads())?;
    Ok(L.get_or_init(|| Mutex::new(Loaded { words, session })))
}

/// How sure the model is that each text is positive, 0 to 1 (the rest of it is how sure it is of negative). A text
/// longer than it reads at once is read in parts, and counts as their mean.
pub fn positive(texts: &[String]) -> Result<Vec<f32>> {
    let mut l = loaded()?.lock().unwrap_or_else(PoisonError::into_inner);
    let mark = |l: &Loaded, w: &str| {
        l.words
            .token_to_id(w)
            .ok_or_else(|| MlError(format!("the word list has no {w}")))
    };
    let (start, end) = (mark(&l, "[CLS]")?, mark(&l, "[SEP]")?);
    let mut out = Vec::with_capacity(texts.len());
    for text in texts {
        let enc = l
            .words
            .encode(text.as_str(), false)
            .map_err(|e| MlError(format!("the word list: {e}")))?;
        let ids = enc.get_ids();
        let parts: Vec<&[u32]> = if ids.is_empty() {
            vec![ids]
        } else {
            ids.chunks(LONG - 2).collect()
        };
        let (mut sum, mut weight) = (0f32, 0f32);
        for part in parts {
            let mut row = vec![start];
            row.extend_from_slice(part);
            row.push(end);
            let n = row.len();
            row.resize(LONG, 0);
            let row: Vec<i32> = row.iter().map(|i| i32::try_from(*i).unwrap_or(0)).collect();
            let mask: Vec<i32> = (0..LONG).map(|i| i32::from(i < n)).collect();
            let feed: Vec<(String, Tensor<i32>)> = l
                .session
                .inputs()
                .iter()
                .map(|i| {
                    let v = if i.name().contains("word") {
                        row.clone()
                    } else if i.name().contains("mask") {
                        mask.clone()
                    } else {
                        vec![0; LONG]
                    };
                    Ok((i.name().to_string(), Tensor::from_array(([1, LONG], v))?))
                })
                .collect::<Result<_>>()?;
            let res = l.session.run(feed)?;
            let (_, two) = res[0].try_extract_tensor::<f32>()?;
            let yes = *two
                .get(1)
                .ok_or_else(|| MlError("the model gave no answer".into()))?;
            sum += yes * n as f32;
            weight += n as f32;
        }
        out.push(sum / weight);
    }
    Ok(out)
}

pub const BY_WORDS: &str = "average-word-sentiment";
const WORDS_ID: &str = "mp-sentiment-words";
/// The words it reads at once, its own first mark among them.
const WORDS_LONG: usize = 256;
const START: i32 = 1;
const UNKNOWN: i32 = 2;

struct Average {
    words: HashMap<String, i32>,
    session: Session,
}

/// The numbers of a text's words, as its file says to cut them: at whatever isn't a letter, a digit, `_` or `'`. Its
/// list has small letters only.
fn numbers(words: &HashMap<String, i32>, text: &str) -> Vec<i32> {
    text.to_lowercase()
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '\''))
        .filter(|w| !w.is_empty())
        .map(|w| words.get(w).copied().unwrap_or(UNKNOWN))
        .collect()
}

/// As [`positive`], by the average-word classifier.
pub fn by_words(texts: &[String]) -> Result<Vec<f32>> {
    static L: OnceLock<Mutex<Average>> = OnceLock::new();
    static ONE: Mutex<()> = Mutex::new(());
    let one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    let l = if let Some(l) = L.get() {
        l
    } else {
        let words = litert::with(&format!("{WORDS_ID}/vocab.txt"), |b| {
            Ok(String::from_utf8_lossy(b)
                .lines()
                .filter_map(|l| {
                    let (w, n) = l.trim_end().rsplit_once(' ')?;
                    Some((w.to_string(), n.parse().ok()?))
                })
                .collect())
        })?;
        let session = litert::session(WORDS_ID, 1)?;
        L.get_or_init(|| Mutex::new(Average { words, session }))
    };
    drop(one);
    let mut l = l.lock().unwrap_or_else(PoisonError::into_inner);
    let name = l
        .session
        .inputs()
        .first()
        .map(|i| i.name().to_string())
        .ok_or_else(|| MlError("the model takes nothing".into()))?;
    let mut out = Vec::with_capacity(texts.len());
    for text in texts {
        let ids = numbers(&l.words, text);
        let parts: Vec<&[i32]> = if ids.is_empty() {
            vec![&ids]
        } else {
            ids.chunks(WORDS_LONG - 1).collect()
        };
        let (mut sum, mut weight) = (0f32, 0f32);
        for part in parts {
            let mut row = vec![START];
            row.extend_from_slice(part);
            let n = row.len() as f32;
            row.resize(WORDS_LONG, 0);
            let res = l.session.run(vec![(
                name.as_str(),
                Tensor::from_array(([1, WORDS_LONG], row))?,
            )])?;
            let (_, two) = res[0].try_extract_tensor::<f32>()?;
            let yes = *two
                .get(1)
                .ok_or_else(|| MlError("the model gave no answer".into()))?;
            sum += yes * n;
            weight += n;
        }
        out.push(sum / weight);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_by_number() {
        let w = HashMap::from([("it".to_string(), 12), ("'s".to_string(), 8)]);
        assert_eq!(numbers(&w, "It, 's  fine! it"), [12, 8, UNKNOWN, 12]);
    }

    /// With `FUSION_MEDIAPIPE_DIR` holding the model.
    #[test]
    fn films_liked_and_not_by_words() {
        let Some(dir) = std::env::var_os("FUSION_MEDIAPIPE_DIR") else {
            return;
        };
        crate::vision::set_models_dir(dir.into());
        let got = by_words(&[
            "What a waste of my time.".into(),
            "This is the best movie I’ve seen in recent years. Strongly recommend it!".into(),
            "a wonderful film, warm and funny".into(),
            "dull and lifeless".into(),
        ])
        .unwrap();
        println!("{got:?}");
        assert!(got[0] < 0.3 && got[1] > 0.7, "{got:?}");
        assert!(got[2] > 0.7 && got[3] < 0.3, "{got:?}");
    }

    #[test]
    fn words_in_pieces() {
        let t = words("[UNK]\nun\n##happy\nfilm\n!\ncafe").unwrap();
        let ids = t
            .encode("Unhappy FILM! Café zzz", false)
            .unwrap()
            .get_ids()
            .to_vec();
        assert_eq!(ids, [1, 2, 3, 4, 5, 0]);
    }

    /// With `FUSION_MEDIAPIPE_DIR` holding the model: the values Google's own tests expect.
    #[test]
    fn films_liked_and_not() {
        let Some(dir) = std::env::var_os("FUSION_MEDIAPIPE_DIR") else {
            return;
        };
        crate::vision::set_models_dir(dir.into());
        let got = positive(&[
            "an imperfect but overall entertaining mystery".into(),
            "unflinchingly bleak and desperate".into(),
            "it's a charming and often affecting journey".into(),
        ])
        .unwrap();
        println!("{got:?}");
        for (g, want) in got.iter().zip([0.890_4, 0.043_7, 0.999_9]) {
            assert!((g - want).abs() < 0.03, "{got:?}");
        }
    }
}
