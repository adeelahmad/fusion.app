//! Which words of a text are names, and of what: a person, an organisation, a place or something else.
//!
//! Rules find names by their capitals, and one in three they pick from everyday text isn't one ("Coming", "Theek",
//! every German noun). These two small models read the line itself:
//!
//! - `names-english`: David Lim's bert-base-NER (MIT), for English and what is written like it;
//! - `names-many`: Davlan's distilbert-base-multilingual-cased-ner-hrl (AFL-3.0), for the languages it was taught
//!   ([`MANY`]).
//!
//! Each downloads the first time a text of its kind is read and runs on this computer.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use ort::value::Tensor;
use tokenizers::Tokenizer;

use crate::{MlError, Result};

/// The languages `names-many` reads better than the English model.
pub const MANY: [&str; 10] = ["ar", "de", "es", "fr", "it", "lv", "nl", "pt", "tr", "zh"];
/// The most word pieces in one look, without the two signs at its ends.
const LOOK: usize = 510;

/// How sure the model is that a letter is part of a person's, an organisation's, a place's or another name.
pub type Sure = [f32; 4];

struct Reader {
    model: &'static str,
    words: &'static str,
    start: i64,
    end: i64,
    /// What each of the model's labels says: a place in [`Sure`], or none.
    labels: &'static [Option<usize>],
    /// Whether it takes `token_type_ids`.
    types: bool,
}

const ENGLISH: Reader = Reader {
    model: "names-english",
    words: "names-english-words",
    start: 101,
    end: 102,
    labels: &[
        None,
        Some(3),
        Some(3),
        Some(0),
        Some(0),
        Some(1),
        Some(1),
        Some(2),
        Some(2),
    ],
    types: true,
};

const OTHERS: Reader = Reader {
    model: "names-many",
    words: "names-many-words",
    start: 101,
    end: 102,
    // (it marks dates too, which Fusion finds by rules)
    labels: &[
        None,
        None,
        None,
        Some(0),
        Some(0),
        Some(1),
        Some(1),
        Some(2),
        Some(2),
    ],
    types: false,
};

/// The base language of a BCP-47 tag, when the text is in its usual letters.
fn base(tag: &str) -> &str {
    tag.split('-').next().unwrap_or(tag)
}

fn reader(tag: Option<&str>) -> &'static Reader {
    match tag {
        Some(t) if MANY.contains(&base(t)) => &OTHERS,
        _ => &ENGLISH,
    }
}

fn words(id: &'static str) -> Result<Arc<Tokenizer>> {
    static KEPT: OnceLock<Mutex<HashMap<&'static str, Arc<Tokenizer>>>> = OnceLock::new();
    let mut kept = KEPT
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if let Some(t) = kept.get(id) {
        return Ok(t.clone());
    }
    let bad = |e: tokenizers::Error| MlError(format!("the names model's word list: {e}"));
    let mut t = Tokenizer::from_file(crate::vision::downloaded(id)?).map_err(bad)?;
    t.with_padding(None);
    t.with_truncation(None).map_err(bad)?;
    let t = Arc::new(t);
    kept.insert(id, t.clone());
    Ok(t)
}

/// Where each look at a long text starts and ends: at most [`LOOK`] pieces, cut between two words.
fn looks(offsets: &[(usize, usize)]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut a = 0;
    while a < offsets.len() {
        let mut b = (a + LOOK).min(offsets.len());
        if b < offsets.len() {
            let gap = (a + LOOK / 2..b)
                .rev()
                .find(|&k| offsets[k].0 > offsets[k - 1].1);
            b = gap.unwrap_or(b);
        }
        out.push((a, b));
        a = b;
    }
    out
}

/// A line of capitals ("GILCHRIST BAKERY") as a line is usually written: the models know names by their first letter.
fn as_usual(text: &str) -> String {
    let big = text.chars().filter(|c| c.is_uppercase()).count();
    let small = text.chars().filter(|c| c.is_lowercase()).count();
    if big < 4 || small * 4 > big {
        return text.to_string();
    }
    let mut inside = false;
    text.chars()
        .map(|c| {
            let low = if inside {
                let mut l = c.to_lowercase();
                match (l.next(), l.next()) {
                    (Some(one), None) => one, // (never a letter more: places in the text stay as they are)
                    _ => c,
                }
            } else {
                c
            };
            inside = c.is_alphabetic() || (inside && matches!(c, '\'' | '’'));
            low
        })
        .collect()
}

/// For each text, how sure the model is of each of its characters. `tag`: the language they are in, when known.
pub fn read(texts: &[String], tag: Option<&str>) -> Result<Vec<Vec<Sure>>> {
    let r = reader(tag);
    let tok = words(r.words)?;
    let shared = crate::vision::load(r.model)?;
    let mut out = Vec::with_capacity(texts.len());
    for text in texts {
        let mut sure = vec![[0f32; 4]; text.chars().count()];
        let enc = tok
            .encode_char_offsets(as_usual(text), false)
            .map_err(|e| MlError(format!("the names model's word list: {e}")))?;
        let (ids, offsets) = (enc.get_ids(), enc.get_offsets());
        for (a, b) in looks(offsets) {
            let mut row = Vec::with_capacity(b - a + 2);
            row.push(r.start);
            row.extend(ids[a..b].iter().map(|&x| i64::from(x)));
            row.push(r.end);
            let shape = [1usize, row.len()];
            let mut inputs = vec![(
                "attention_mask".to_string(),
                Tensor::from_array((shape, vec![1i64; row.len()]))?.into_dyn(),
            )];
            if r.types {
                inputs.push((
                    "token_type_ids".to_string(),
                    Tensor::from_array((shape, vec![0i64; row.len()]))?.into_dyn(),
                ));
            }
            inputs.push((
                "input_ids".to_string(),
                Tensor::from_array((shape, row))?.into_dyn(),
            ));
            // (held for one look only: another file's names wait no longer than that)
            let mut session = shared.lock().unwrap_or_else(PoisonError::into_inner);
            let res = session.run(inputs)?;
            let (_, scores) = res[0].try_extract_tensor::<f32>()?;
            let n = r.labels.len();
            if scores.len() != (b - a + 2) * n {
                return Err(MlError("the names model gave another shape".into()));
            }
            for (k, &(x, y)) in offsets[a..b].iter().enumerate() {
                let said = &scores[(k + 1) * n..(k + 2) * n];
                let top = said.iter().copied().fold(f32::MIN, f32::max);
                let sum: f32 = said.iter().map(|v| (v - top).exp()).sum();
                let mut s = [0f32; 4];
                for (v, l) in said.iter().zip(r.labels) {
                    if let Some(l) = l {
                        s[*l] += (v - top).exp() / sum;
                    }
                }
                let last = y.min(sure.len());
                sure[x.min(last)..last].fill(s);
            }
        }
        out.push(sure);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_text_is_cut_between_words() {
        // words of three pieces each, a space between
        let offsets: Vec<(usize, usize)> = (0..1200).map(|k| (k + k / 3, k + k / 3 + 1)).collect();
        let got = looks(&offsets);
        assert_eq!(got.first(), Some(&(0, 507)));
        assert_eq!(got.last().map(|x| x.1), Some(1200));
        assert!(got.iter().all(|&(a, b)| a % 3 == 0 && b - a <= LOOK));
        assert!(looks(&[]).is_empty());
        // one word with no end is still read, in pieces
        let one: Vec<(usize, usize)> = (0..1100).map(|k| (k, k + 1)).collect();
        assert_eq!(looks(&one).len(), 3);
    }

    #[test]
    fn capitals_are_read_as_usual_writing() {
        assert_eq!(as_usual("GILCHRIST BAKERY 24"), "Gilchrist Bakery 24");
        assert_eq!(as_usual("O'NEIL'S SHOP"), "O'neil's Shop");
        assert_eq!(as_usual("NASA hired Jane"), "NASA hired Jane");
        assert_eq!(as_usual("ΑΘΗΝΑ").chars().count(), 5);
    }

    #[test]
    fn each_language_has_its_model() {
        assert_eq!(reader(Some("de")).model, "names-many");
        assert_eq!(reader(Some("pt-BR")).model, "names-many");
        assert_eq!(reader(Some("en")).model, "names-english");
        assert_eq!(reader(Some("ur-Latn")).model, "names-english");
        assert_eq!(reader(None).model, "names-english");
    }
}
