//! Facts and questions from text with two small local models, no LLM (ADR-118):
//!
//! - [`Generator`]: lmqg/t5-small-squad-qg-ae (T5-small, 60M, CC-BY-4.0), fine-tuned on SQuAD to pick the answers a
//!   sentence holds (`extract answers: ...<hl> sentence <hl>...`) and to ask the question each one answers
//!   (`generate question: ...<hl> answer <hl>...`). Greedy decoding on candle-transformers' T5.
//! - [`Reader`]: deepset/tinyroberta-squad2 (6 layers, CC-BY-4.0), extractive question answering (SQuAD 2.0, so it
//!   can say the text doesn't answer): the span of a passage that answers a question, and how sure it is. Every
//!   generated question is checked with it: kept only when the reader finds the same answer in the passage.
//!
//! Both are English models. For other languages (ADR-132) the reader is deepset/xlm-roberta-base-squad2 (XLM-R base,
//! CC-BY-4.0, 100 languages including Urdu, Punjabi, Hindi and Arabic; [`fetch_many`], [`Reader::load_many`]) and the
//! questions are written by Fusion's own chat model (the app's). Weights download on first use into the model cache,
//! at a pinned revision, checked by size and SHA-256 ([`crate::fetch`]); nothing is bundled.

use std::path::{Path, PathBuf};

use candle_core::{DType, Device, Module, Tensor};
use candle_nn::VarBuilder;
use candle_transformers::models::{t5, xlm_roberta};
use tokenizers::{Tokenizer, TruncationDirection, TruncationParams, TruncationStrategy};

use crate::fetch::{HubFile, hub_file};
use crate::{Error, Result};

const QG_REPO: &str = "lmqg/t5-small-squad-qg-ae";
const QG_REVISION: &str = "cfdfef7153c807cbf9e828cd36705cfc51264533";
const QA_REPO: &str = "deepset/tinyroberta-squad2";
const QA_REVISION: &str = "12b287c9df677e28b07f0a023850dba68c997dbf";

pub const QG_WEIGHTS: HubFile = HubFile {
    repo: QG_REPO,
    revision: QG_REVISION,
    path: "pytorch_model.bin",
    size: 242_014_489,
    sha256: "e26f4584ce453149e08e250f8af881e07d03f6fde22c1e293f49a503c12d86bf",
};
pub const QG_CONFIG: HubFile = HubFile {
    repo: QG_REPO,
    revision: QG_REVISION,
    path: "config.json",
    size: 1542,
    sha256: "5c95b3d33310a641cb61374fd1d57b02fe2f59095f25ec3f6fd09dee28586b4b",
};
pub const QG_TOKENIZER: HubFile = HubFile {
    repo: QG_REPO,
    revision: QG_REVISION,
    path: "tokenizer.json",
    size: 2_422_275,
    sha256: "2153a86b626afc71e520a97d38dfe6cac812f17acb678834259347d1d74dc757",
};
pub const QA_WEIGHTS: HubFile = HubFile {
    repo: QA_REPO,
    revision: QA_REVISION,
    path: "model.safetensors",
    size: 326_133_904,
    sha256: "39955cbf5f636762a2ef642b718c8c6e172d153c94a13de40b37efd00822cd80",
};
pub const QA_CONFIG: HubFile = HubFile {
    repo: QA_REPO,
    revision: QA_REVISION,
    path: "config.json",
    size: 835,
    sha256: "7ce4cd7a367750fda5a31ac623632463a07f853fc65b1079c27ff4e8bb52ad67",
};
pub const QA_TOKENIZER: HubFile = HubFile {
    repo: QA_REPO,
    revision: QA_REVISION,
    path: "tokenizer.json",
    size: 1_355_881,
    sha256: "33465117406b9007673e8ba283f7f1383d9b5094df947481af60eec94ed7d7bd",
};

const MANY_REPO: &str = "deepset/xlm-roberta-base-squad2";
const MANY_REVISION: &str = "a5fab9908c8d856e8c583fd41ba6d92444e46477";

pub const MANY_WEIGHTS: HubFile = HubFile {
    repo: MANY_REPO,
    revision: MANY_REVISION,
    path: "model.safetensors",
    size: 1_109_846_632,
    sha256: "b3b3953828b8bc7794dc785ab29fb35d1efc988531633dd7bcf871728f883dd1",
};
pub const MANY_CONFIG: HubFile = HubFile {
    repo: MANY_REPO,
    revision: MANY_REVISION,
    path: "config.json",
    size: 605,
    sha256: "ca7df357689e66661e1ca8011eeea04d9981114e8f4989e8b89f79b78f931bda",
};
/// The reader's repository has only the SentencePiece file; XLM-R base's own tokenizer.json is the same vocabulary.
pub const MANY_TOKENIZER: HubFile = HubFile {
    repo: "FacebookAI/xlm-roberta-base",
    revision: "e73636d4f797dec63c3081bb6ed5c7b0bb3f2089",
    path: "tokenizer.json",
    size: 9_096_718,
    sha256: "a898ea75433890f6610f4e470b8ebeb0c21dce5c8dd61f892eb09eb5919d2e2c",
};

/// The many-languages reader's name as Fusion records it.
pub const MANY_READER_ID: &str = "deepset/xlm-roberta-base-squad2@a5fab99";

/// The many-languages reader's three files (weights, config, tokenizer), downloaded first when they aren't in
/// `cache` yet.
pub fn fetch_many(cache: &Path, log: &dyn Fn(&str)) -> Result<[PathBuf; 3]> {
    Ok([
        hub_file(cache, &MANY_WEIGHTS, log)?,
        hub_file(cache, &MANY_CONFIG, log)?,
        hub_file(cache, &MANY_TOKENIZER, log)?,
    ])
}

/// The models' names as Fusion records them (lineage: which model made a fact or a question).
pub const GENERATOR_ID: &str = "lmqg/t5-small-squad-qg-ae@cfdfef7";
pub const READER_ID: &str = "deepset/tinyroberta-squad2@12b287c";

/// The most tokens a generated answer or question takes.
const MAX_TOKENS: usize = 48;
/// The most tokens the reader reads at once (question and passage).
const READ_TOKENS: usize = 384;
/// The longest answer the reader gives, in tokens.
const LONGEST_ANSWER: usize = 30;

/// The six files, downloaded first when they aren't in `cache` yet.
#[derive(Debug, Clone)]
pub struct Files {
    pub qg: [PathBuf; 3],
    pub qa: [PathBuf; 3],
}

pub fn fetch(cache: &Path, log: &dyn Fn(&str)) -> Result<Files> {
    Ok(Files {
        qg: [
            hub_file(cache, &QG_WEIGHTS, log)?,
            hub_file(cache, &QG_CONFIG, log)?,
            hub_file(cache, &QG_TOKENIZER, log)?,
        ],
        qa: [
            hub_file(cache, &QA_WEIGHTS, log)?,
            hub_file(cache, &QA_CONFIG, log)?,
            hub_file(cache, &QA_TOKENIZER, log)?,
        ],
    })
}

fn tokenizer(path: &Path, what: &str) -> Result<Tokenizer> {
    Tokenizer::from_file(path).map_err(|e| Error(format!("{what}'s tokenizer didn't load: {e}")))
}

fn config<T: serde::de::DeserializeOwned>(path: &Path, what: &str) -> Result<T> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| Error(format!("{what}'s config didn't read: {e}")))?;
    serde_json::from_str(&text).map_err(|e| Error(format!("{what}'s config didn't parse: {e}")))
}

/// The question and answer writer (T5).
pub struct Generator {
    model: t5::T5ForConditionalGeneration,
    tokenizer: Tokenizer,
    device: Device,
    eos: u32,
    start: u32,
}

impl Generator {
    pub fn load(files: &Files, device: &Device) -> Result<Generator> {
        let [weights, cfg, tok] = &files.qg;
        let cfg: t5::Config = config(cfg, "the question writer")?;
        if !cfg.is_encoder_decoder {
            return Err(Error(
                "the question writer's config isn't an encoder-decoder".into(),
            ));
        }
        let vb = VarBuilder::from_pth(weights, DType::F32, device)?;
        let model = t5::T5ForConditionalGeneration::load(vb, &cfg)?;
        Ok(Generator {
            model,
            tokenizer: tokenizer(tok, "the question writer")?,
            device: device.clone(),
            eos: cfg.eos_token_id as u32,
            start: cfg.decoder_start_token_id.unwrap_or(cfg.pad_token_id) as u32,
        })
    }

    /// Greedy decoding of `prompt`.
    pub fn generate(&mut self, prompt: &str) -> Result<String> {
        let enc = self
            .tokenizer
            .encode(prompt, true)
            .map_err(|e| Error(format!("the question writer couldn't read the text: {e}")))?;
        let mut ids = enc.get_ids().to_vec();
        // T5-small was trained on 512 tokens: the rest is cut, keeping the closing token
        if ids.len() > 512 {
            ids.truncate(511);
            ids.push(self.eos);
        }
        let input = Tensor::new(ids.as_slice(), &self.device)?.unsqueeze(0)?;
        self.model.clear_kv_cache();
        let enc_out = self.model.encode(&input)?;
        let mut out = vec![self.start];
        for step in 0..MAX_TOKENS {
            let from = if step == 0 { 0 } else { out.len() - 1 };
            let dec = Tensor::new(&out[from..], &self.device)?.unsqueeze(0)?;
            let logits = self.model.decode(&dec, &enc_out)?.squeeze(0)?;
            let next = logits.argmax(0)?.to_scalar::<u32>()?;
            if next == self.eos {
                break;
            }
            out.push(next);
        }
        self.model.clear_kv_cache();
        self.tokenizer
            .decode(&out[1..], true)
            .map(|s| s.trim().to_string())
            .map_err(|e| Error(format!("the question writer's words didn't decode: {e}")))
    }

    /// The answers a sentence of `paragraph` holds (at `start..end`, bytes), as the model picks them: each is words of
    /// the sentence.
    pub fn answers(&mut self, paragraph: &str, start: usize, end: usize) -> Result<Vec<String>> {
        let (Some(before), Some(sentence), Some(after)) = (
            paragraph.get(..start),
            paragraph.get(start..end),
            paragraph.get(end..),
        ) else {
            return Ok(Vec::new());
        };
        let prompt = format!(
            "extract answers: {}<hl> {} <hl>{}",
            before,
            sentence.trim(),
            after
        );
        let said = self.generate(&prompt)?;
        let mut out: Vec<String> = Vec::new();
        for a in said.split("<sep>") {
            let a = a.trim().trim_end_matches(['.', ',']).trim();
            if !a.is_empty() && sentence.contains(a) && !out.iter().any(|x| x == a) {
                out.push(a.to_string());
            }
        }
        Ok(out)
    }

    /// The question `answer` (at `at`, bytes, in `paragraph`) answers.
    pub fn question(&mut self, paragraph: &str, answer: &str, at: usize) -> Result<String> {
        let end = at + answer.len();
        let (Some(before), Some(after)) = (paragraph.get(..at), paragraph.get(end..)) else {
            return Ok(String::new());
        };
        let q = self.generate(&format!(
            "generate question: {before}<hl> {answer} <hl>{after}"
        ))?;
        Ok(q)
    }
}

/// An answer the reader found: its bytes in the passage, its words, and how sure it is (0 to 1).
#[derive(Debug, Clone, PartialEq)]
pub struct Span {
    pub start: usize,
    pub end: usize,
    pub text: String,
    pub score: f32,
}

/// The extractive reader (RoBERTa, SQuAD 2.0).
pub struct Reader {
    model: xlm_roberta::XLMRobertaModel,
    head: candle_nn::Linear,
    tokenizer: Tokenizer,
    device: Device,
}

impl Reader {
    pub fn load(files: &Files, device: &Device) -> Result<Reader> {
        Reader::load_parts(&files.qa, device)
    }

    /// The many-languages reader ([`fetch_many`]'s files).
    pub fn load_many(files: &[PathBuf; 3], device: &Device) -> Result<Reader> {
        Reader::load_parts(files, device)
    }

    fn load_parts(files: &[PathBuf; 3], device: &Device) -> Result<Reader> {
        let [weights, cfg, tok] = files;
        let mut raw: serde_json::Value = config(cfg, "the reader")?;
        // older configs (XLM-R's) leave out what transformers takes as given
        if let Some(o) = raw.as_object_mut() {
            o.entry("position_embedding_type")
                .or_insert_with(|| serde_json::Value::from("absolute"));
        }
        let cfg: xlm_roberta::Config = serde_json::from_value(raw)
            .map_err(|e| Error(format!("the reader's config didn't parse: {e}")))?;
        let bytes = std::fs::read(weights)
            .map_err(|e| Error(format!("the reader's weights didn't read: {e}")))?;
        let vb = VarBuilder::from_buffered_safetensors(bytes, DType::F32, device)?;
        let model = xlm_roberta::XLMRobertaModel::new(&cfg, vb.pp("roberta"))?;
        let head = candle_nn::linear(cfg.hidden_size, 2, vb.pp("qa_outputs"))?;
        let mut tokenizer = tokenizer(tok, "the reader")?;
        tokenizer
            .with_truncation(Some(TruncationParams {
                max_length: READ_TOKENS,
                strategy: TruncationStrategy::OnlySecond,
                stride: 0,
                direction: TruncationDirection::Right,
            }))
            .map_err(|e| Error(format!("the reader's tokenizer: {e}")))?;
        tokenizer.with_padding(None);
        Ok(Reader {
            model,
            head,
            tokenizer,
            device: device.clone(),
        })
    }

    /// The span of `context` that answers `question` best, or None when the model thinks the passage doesn't answer
    /// it (SQuAD 2.0's "no answer" scores higher).
    pub fn answer(&self, question: &str, context: &str) -> Result<Option<Span>> {
        let enc = self
            .tokenizer
            .encode((question, context), true)
            .map_err(|e| Error(format!("the reader couldn't read the text: {e}")))?;
        let ids = enc.get_ids();
        let n = ids.len();
        if n == 0 {
            return Ok(None);
        }
        let input = Tensor::new(ids, &self.device)?.unsqueeze(0)?;
        let mask = Tensor::ones((1, n), DType::U32, &self.device)?;
        let types = Tensor::zeros((1, n), DType::U32, &self.device)?;
        let hidden = self
            .model
            .forward(&input, &mask, &types, None, None, None)?;
        let logits = self.head.forward(&hidden)?.squeeze(0)?; // (n, 2)
        let starts: Vec<f32> = logits.narrow(1, 0, 1)?.squeeze(1)?.to_vec1()?;
        let ends: Vec<f32> = logits.narrow(1, 1, 1)?.squeeze(1)?.to_vec1()?;
        let seq = enc.get_sequence_ids();
        let offsets = enc.get_offsets();
        let in_context = |k: usize| seq.get(k).copied().flatten() == Some(1);
        let mut best: Option<(f32, usize, usize)> = None;
        for i in (0..n).filter(|&i| in_context(i)) {
            for (j, e) in ends
                .iter()
                .enumerate()
                .take(n.min(i + LONGEST_ANSWER))
                .skip(i)
            {
                if !in_context(j) {
                    break;
                }
                let s = starts[i] + e;
                if best.is_none_or(|b| s > b.0) {
                    best = Some((s, i, j));
                }
            }
        }
        let Some((s, i, j)) = best else {
            return Ok(None);
        };
        let null = starts[0] + ends[0];
        if null > s {
            return Ok(None);
        }
        // how sure: the span's share of the start and end probabilities
        let soft = |v: &[f32], k: usize| {
            let m = v.iter().copied().fold(f32::MIN, f32::max);
            let z: f32 = v.iter().map(|x| (x - m).exp()).sum();
            (v[k] - m).exp() / z
        };
        let score = (soft(&starts, i) * soft(&ends, j)).sqrt();
        let (start, end) = (offsets[i].0, offsets[j].1);
        let Some(text) = context.get(start..end) else {
            return Ok(None);
        };
        Ok(Some(Span {
            start,
            end,
            text: text.trim().to_string(),
            score,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The many-languages reader on Urdu, when a cache folder holding (or to download) it is given in
    /// FUSION_QA_MODELS.
    #[test]
    fn the_many_languages_reader_reads_urdu() {
        let Ok(cache) = std::env::var("FUSION_QA_MODELS") else {
            return;
        };
        let files = fetch_many(Path::new(&cache), &|m| eprintln!("{m}")).unwrap();
        let r = Reader::load_many(&files, &Device::Cpu).unwrap();
        let p = "علی نے کل بینک کو چار سو روپے دیے۔ لاہور میں آج صبح بہت بارش ہوئی۔";
        let got = r.answer("علی نے بینک کو کتنے روپے دیے؟", p).unwrap();
        eprintln!("{got:?}");
        assert!(got.is_some_and(|s| s.text.contains("چار سو")));
        let got = r.answer("بارش کہاں ہوئی؟", p).unwrap();
        eprintln!("{got:?}");
        assert!(got.is_some_and(|s| s.text.contains("لاہور")));
        // Roman Urdu
        let got = r
            .answer(
                "Ali ne bank ko kitne paise diye?",
                "Ali ne kal bank ko chaar sau rupay diye. Lahore mein aaj subah barish hui.",
            )
            .unwrap();
        eprintln!("{got:?}");
        assert!(got.is_some_and(|s| s.text.contains("chaar")));
    }

    /// The real models, when a cache folder holding (or to download) them is given in FUSION_QA_MODELS.
    #[test]
    fn a_real_passage_gets_checked_questions() {
        let Ok(cache) = std::env::var("FUSION_QA_MODELS") else {
            return;
        };
        let files = fetch(Path::new(&cache), &|m| eprintln!("{m}")).unwrap();
        let dev = Device::Cpu;
        let mut g = Generator::load(&files, &dev).unwrap();
        let r = Reader::load(&files, &dev).unwrap();
        let p = "The Eiffel Tower was finished in 1889 for the World's Fair in Paris. It is 330 metres tall and \
                 was designed by the engineering company of Gustave Eiffel.";
        let mut kept = 0;
        for sentence in [
            "The Eiffel Tower was finished in 1889 for the World's Fair in Paris.",
            "It is 330 metres tall and was designed by the engineering company of Gustave Eiffel.",
        ] {
            let s = p.find(sentence).unwrap();
            let e = s + sentence.len();
            let answers = g.answers(p, s, e).unwrap();
            eprintln!("answers in {:?}: {answers:?}", &p[s..e]);
            for a in answers {
                let at = p[s..e].find(&a).map(|k| k + s).unwrap();
                let q = g.question(p, &a, at).unwrap();
                let got = r.answer(&q, p).unwrap();
                eprintln!("  Q: {q} -> {got:?}");
                if got.is_some_and(|x| x.text.contains(&a) || a.contains(&x.text)) {
                    kept += 1;
                }
            }
        }
        assert!(kept >= 2, "kept {kept}");
    }
}
