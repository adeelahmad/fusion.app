//! The Roman Urdu translator (hasyarshad/roman-urdu-translator, MIT) as serve.py runs it: one model for
//! both directions, told which way by a tag in front of the source ([2EN]: produce English, [2UR]:
//! produce Roman Urdu); Arabic-script input romanised first ([`crate::urdu`]); greedy decoding.
//!
//! The export directory is serve.py's: model.pt (`torch.save` of the fp16 state dict and the config it
//! was built with, read here with candle's pickle reader and run in f32, as serve.py does),
//! tokenizer_joint.json (byte-level BPE, through `tokenizers`), roman_urdu_map.json (optional).

mod model;

use std::collections::{BTreeMap, HashSet};
use std::io::BufReader;
use std::path::Path;

use candle_core::pickle::{Object, Stack};
use candle_core::{DType, Device};
use candle_nn::VarBuilder;
use tokenizers::Tokenizer;

pub use model::Config;

use crate::urdu::{self, Transliterator};
use crate::{Error, Result, pystr};

/// A language the model writes: the direction tag names the target.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Lang {
    En,
    Ur,
}

impl Lang {
    /// "en" or "ur", as translate.py spells them.
    pub fn code(self) -> &'static str {
        match self {
            Lang::En => "en",
            Lang::Ur => "ur",
        }
    }

    /// "en" or "ur"; None for anything else (serve.py's "auto" is a `None` target).
    pub fn parse(code: &str) -> Option<Lang> {
        match code {
            "en" => Some(Lang::En),
            "ur" => Some(Lang::Ur),
            _ => None,
        }
    }

    fn tag(self) -> &'static str {
        match self {
            Lang::En => "[2EN]",
            Lang::Ur => "[2UR]",
        }
    }
}

/// translate.py's `ROMAN_URDU_MARKERS`: frequent Roman Urdu words that aren't English words.
const ROMAN_URDU_MARKERS: &[&str] = &[
    "hai", "hain", "hy", "hae", "ha", "ho", "hoon", "hon", "hun", "tha", "thi", "thay", "ka", "ki",
    "ke", "ko", "se", "mein", "men", "aur", "wo", "woh", "yeh", "ye", "yh", "kya", "kyun",
    "kyunki", "nahi", "nahin", "nai", "naheen", "tum", "aap", "tumhara", "tumhari", "aapka",
    "aapki", "mera", "meri", "mere", "tera", "teri", "uska", "uski", "unka", "unki", "apna",
    "apni", "apne", "raha", "rahi", "rahe", "rahay", "kiya", "karna", "karta", "karti", "kartay",
    "karte", "bohat", "bahut", "boht", "bhi", "sirf", "magar", "lekin", "phir", "abhi", "kabhi",
    "wahan", "yahan", "idhar", "udhar", "jata", "jati", "jatay", "hota", "hoti", "hotay", "hoga",
    "hogi", "honge", "chahiye", "zaroor", "bilkul", "acha", "achi", "achay", "pyara", "pyari",
    "larka", "larki", "larkay", "admi", "aurat", "bacha", "bachay", "khana", "pani", "ghar",
    "dost", "bhai", "behan", "waqt", "kaam", "baat", "log", "kaise", "kaisay", "kitna", "kitni",
    "thora", "zyada", "jaldi", "ajj", "kal",
];

/// translate.py's `detect_target_language`: which language to translate *into*. English for a sentence
/// with any Roman Urdu marker word (punctuation around it and case ignored), else Roman Urdu.
pub fn detect_target_language(sentence: &str) -> Lang {
    let marked = pystr::split(sentence).any(|word| {
        let word = pystr::lower(pystr::strip_chars(word, ".,!?;:\"'()"));
        ROMAN_URDU_MARKERS.contains(&word.as_str())
    });
    if marked { Lang::En } else { Lang::Ur }
}

/// A loaded model, ready to translate (serve.py's `Translator`). Load once, call from any thread.
pub struct Translator {
    model: model::Model,
    tokenizer: Tokenizer,
    transliterator: Option<Transliterator>,
    sos: u32,
    eos: u32,
    special: HashSet<u32>,
    device: Device,
}

impl Translator {
    /// `Translator(export_dir, device)`: model.pt and tokenizer_joint.json must be there;
    /// roman_urdu_map.json, when there, lets Arabic-script Urdu in.
    pub fn load(export_dir: &Path, device: &Device) -> Result<Translator> {
        let model_path = export_dir.join("model.pt");
        let tokenizer_path = export_dir.join("tokenizer_joint.json");
        for path in [&model_path, &tokenizer_path] {
            if !path.exists() {
                return Err(Error(format!("{} is missing.", path.display())));
            }
        }
        let tokenizer = Tokenizer::from_file(&tokenizer_path).map_err(|e| {
            Error(format!(
                "can't read the tokenizer {}: {e}",
                tokenizer_path.display()
            ))
        })?;
        let id = |token: &str| {
            tokenizer
                .token_to_id(token)
                .ok_or_else(|| Error(format!("the tokenizer has no {token} token")))
        };
        let (sos, eos) = (id("[SOS]")?, id("[EOS]")?);
        id(Lang::En.tag())?;
        id(Lang::Ur.tag())?;
        let special = [
            "[SOS]",
            "[EOS]",
            "[PAD]",
            "[UNK]",
            Lang::En.tag(),
            Lang::Ur.tag(),
        ]
        .iter()
        .filter_map(|t| tokenizer.token_to_id(t))
        .collect();

        let cfg = read_config(&model_path)?;
        let vb =
            VarBuilder::from_pth_with_state(&model_path, DType::F32, "model_state_dict", device)
                .map_err(|e| Error(format!("can't read {}: {e}", model_path.display())))?;
        let vocab = tokenizer.get_vocab_size(true);
        let model = model::Model::load(&cfg, vocab, vb).map_err(|e| {
            Error(format!(
                "{} doesn't fit the model: {e}",
                model_path.display()
            ))
        })?;

        let map_path = export_dir.join("roman_urdu_map.json");
        let transliterator = if map_path.exists() {
            Some(Transliterator::load(&map_path)?)
        } else {
            None
        };
        Ok(Translator {
            model,
            tokenizer,
            transliterator,
            sos,
            eos,
            special,
            device: device.clone(),
        })
    }

    /// `translate(sentence, to)`: one sentence; `None` detects the direction. Arabic-script Urdu is
    /// romanised first and goes to English unless `to` says otherwise. Empty in, empty out.
    pub fn translate(&self, sentence: &str, to: Option<Lang>) -> Result<String> {
        let mut sentence = pystr::strip(sentence).to_string();
        if sentence.is_empty() {
            return Ok(String::new());
        }
        let mut to = to;
        if let Some(t) = &self.transliterator
            && urdu::has_urdu(&sentence)
        {
            sentence = t.transliterate(&urdu::normalize_urdu(&sentence));
            to = Some(to.unwrap_or(Lang::En));
        }
        let to = to.unwrap_or_else(|| detect_target_language(&sentence));
        let source = self.encode_source(&sentence, to)?;
        let cfg = self.model.config();
        let max_len = cfg.seq_len.min(source.len() + cfg.val_max_new_tokens);
        let ids = self.model.greedy(&source, max_len, self.sos, self.eos)?;
        self.decode_tokens(&ids)
    }

    /// translate.py's `encode_source`: the direction tag, the sentence's ids (cut to leave room for the
    /// tag and [EOS]), [EOS].
    fn encode_source(&self, sentence: &str, to: Lang) -> Result<Vec<u32>> {
        let encoding = self
            .tokenizer
            .encode(sentence, true)
            .map_err(|e| Error(format!("can't tokenize the sentence: {e}")))?;
        let ids = encoding.get_ids();
        let keep = ids.len().min(self.model.config().seq_len.saturating_sub(2));
        let tag = self
            .tokenizer
            .token_to_id(to.tag())
            .ok_or_else(|| Error(format!("the tokenizer has no {} token", to.tag())))?;
        let mut source = Vec::with_capacity(keep + 2);
        source.push(tag);
        source.extend_from_slice(&ids[..keep]);
        source.push(self.eos);
        Ok(source)
    }

    /// translate.py's `decode_tokens`: the special tokens dropped, the rest decoded and stripped.
    fn decode_tokens(&self, ids: &[u32]) -> Result<String> {
        let kept: Vec<u32> = ids
            .iter()
            .copied()
            .filter(|i| !self.special.contains(i))
            .collect();
        let text = self
            .tokenizer
            .decode(&kept, true)
            .map_err(|e| Error(format!("can't decode the translation: {e}")))?;
        Ok(pystr::strip(&text).to_string())
    }

    pub fn device(&self) -> &Device {
        &self.device
    }

    pub fn config(&self) -> &Config {
        self.model.config()
    }
}

/// The bundle's `config` dict, read from model.pt's pickle with candle's own reader.
fn read_config(path: &Path) -> Result<Config> {
    let failed = |e: &dyn std::fmt::Display| Error(format!("can't read {}: {e}", path.display()));
    let file = std::fs::File::open(path).map_err(|e| failed(&e))?;
    let mut zip = zip::ZipArchive::new(BufReader::new(file)).map_err(|e| failed(&e))?;
    let pickle = zip
        .file_names()
        .filter_map(|n| n.ok())
        .find(|n| n.ends_with("data.pkl"))
        .map(|n| n.into_owned())
        .ok_or_else(|| failed(&"no data.pkl in it"))?;
    let mut reader = BufReader::new(zip.by_name(&pickle).map_err(|e| failed(&e))?);
    let mut stack = Stack::empty();
    stack.read_loop(&mut reader).map_err(|e| failed(&e))?;
    let Object::Dict(bundle) = stack.finalize().map_err(|e| failed(&e))? else {
        return Err(failed(&"it isn't a dict"));
    };
    let Some((_, Object::Dict(config))) = bundle
        .into_iter()
        .find(|(k, _)| *k == Object::Unicode("config".into()))
    else {
        return Err(failed(&"it has no config"));
    };
    let mut ints = BTreeMap::new();
    for (key, value) in config {
        if let (Object::Unicode(key), Object::Int(v)) = (&key, &value) {
            ints.insert(key.clone(), i64::from(*v));
        } else if let (Object::Unicode(key), Object::Long(v)) = (&key, &value) {
            ints.insert(key.clone(), *v);
        }
    }
    let get = |name: &str| -> Result<usize> {
        ints.get(name)
            .and_then(|v| usize::try_from(*v).ok())
            .ok_or_else(|| failed(&format!("its config has no {name}")))
    };
    let cfg = Config {
        seq_len: get("seq_len")?,
        d_model: get("d_model")?,
        num_layers: get("num_layers")?,
        num_heads: get("num_heads")?,
        d_ff: get("d_ff")?,
        val_max_new_tokens: get("val_max_new_tokens")?,
    };
    if cfg.num_heads == 0 || !cfg.d_model.is_multiple_of(cfg.num_heads) || cfg.seq_len < 2 {
        return Err(failed(&format!("its config doesn't make a model: {cfg:?}")));
    }
    Ok(cfg)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_direction_comes_from_marker_words() {
        assert_eq!(detect_target_language("wo larki pyari ha"), Lang::En);
        assert_eq!(detect_target_language("The girl is pretty"), Lang::Ur);
        assert_eq!(detect_target_language("(HAI!)"), Lang::En);
        assert_eq!(detect_target_language("main"), Lang::Ur);
        assert_eq!(detect_target_language(""), Lang::Ur);
        assert_eq!(detect_target_language("\u{1c}ka\u{1d}"), Lang::En);
    }
}
