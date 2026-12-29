//! The models `fusion_facts` finds facts and questions with (ADR-118, ADR-132), downloaded on first use into the
//! model cache (pinned, checked) and kept loaded:
//!
//! - English: the question writer (T5) and the reader (RoBERTa) of `fusion_candle::qa`.
//! - Other languages: Fusion's own chat model (Qwen2.5-1.5B-Instruct, [`crate::local_ai`]) picks the answers a
//!   sentence holds and writes each one's question in the passage's language and script; the many-languages reader
//!   (XLM-R base, SQuAD 2.0) checks every question, as the English reader does.

use std::path::Path;
use std::time::Duration;

use fusion_candle::qa;
use fusion_catalogue::Store;
use fusion_config::{PyError, Result};
use fusion_facts::make::{Family, Found, Models, Outcome, Target};
use serde_json::{Value, json};

struct Qa {
    writer: qa::Generator,
    reader: qa::Reader,
}

fn err(e: fusion_candle::Error) -> PyError {
    PyError::new("OSError", e.0)
}

fn found(s: qa::Span) -> Found {
    Found {
        start: s.start,
        end: s.end,
        text: s.text,
        score: f64::from(s.score),
    }
}

impl Models for Qa {
    fn id(&self) -> String {
        format!("{}+{}", qa::GENERATOR_ID, qa::READER_ID)
    }

    fn answers(&mut self, passage: &str, start: usize, end: usize) -> Result<Vec<String>> {
        self.writer.answers(passage, start, end).map_err(err)
    }

    fn question(&mut self, passage: &str, answer: &str, at: usize) -> Result<String> {
        self.writer.question(passage, answer, at).map_err(err)
    }

    fn read(&mut self, question: &str, passage: &str) -> Result<Option<Found>> {
        Ok(self
            .reader
            .answer(question, passage)
            .map_err(err)?
            .map(found))
    }
}

/// How long a read waits for Fusion's own model to download (1.1 GB, once) and load.
const WAIT: Duration = Duration::from_secs(30 * 60);

/// What writes the questions: a conversation and the most tokens to answer with, to the answer.
pub type Ask = std::sync::Arc<dyn Fn(&[Value], usize) -> Result<String> + Send + Sync>;

/// Other languages: Fusion's own model writes, the many-languages reader checks. And, in any language, the person's
/// connected AI writing in its place ([`Asked`]).
struct Many {
    /// Who writes: its name for lineage, and how it is asked (None: Fusion's own model).
    writer: Option<(String, Ask)>,
    reader: qa::Reader,
    /// The passages' language, as a BCP-47 tag, and said in English for the prompts.
    tag: String,
    language: String,
    /// The questions the model wrote with the answers it picked last (answer, question).
    written: Vec<(String, String)>,
}

fn chat(messages: &[Value], max_tokens: usize) -> Result<String> {
    crate::local_ai::reply_blocking(messages, max_tokens, WAIT)
        .map_err(|e| PyError::new("OSError", e))
}

/// Worked examples for the question writer, in the passage's script: a small model copies their shape far better
/// than it follows instructions in another language.
fn examples(sentence: &str) -> &'static [(&'static str, &'static [(&'static str, &'static str)])] {
    let has = |a: char, b: char| sentence.chars().any(|c| (a..=b).contains(&c));
    if has('\u{0600}', '\u{06ff}') {
        &[
            (
                "احمد نے کل بازار سے دو کلو آم خریدے۔",
                &[
                    ("احمد نے کل بازار سے کیا خریدا؟", "دو کلو آم"),
                    ("دو کلو آم کس نے خریدے؟", "احمد"),
                ],
            ),
            (
                "فاطمہ کی سالگرہ بارہ جون کو اسلام آباد میں ہوگی۔",
                &[
                    ("فاطمہ کی سالگرہ کب ہوگی؟", "بارہ جون"),
                    ("فاطمہ کی سالگرہ کہاں ہوگی؟", "اسلام آباد"),
                ],
            ),
        ]
    } else if has('\u{0900}', '\u{097f}') {
        &[(
            "राहुल ने कल बाज़ार से दो किलो आम खरीदे।",
            &[
                ("राहुल ने कल बाज़ार से क्या खरीदा?", "दो किलो आम"),
                ("दो किलो आम किसने खरीदे?", "राहुल"),
            ],
        )]
    } else if sentence.is_ascii() {
        &[
            (
                "Ahmed ne kal bazaar se do kilo aam khareede.",
                &[
                    ("Ahmed ne kal bazaar se kya khareeda?", "do kilo aam"),
                    ("Do kilo aam kis ne khareede?", "Ahmed"),
                ],
            ),
            (
                "Fatima ki salgirah barah June ko Islamabad mein hogi.",
                &[
                    ("Fatima ki salgirah kab hogi?", "barah June"),
                    ("Fatima ki salgirah kahan hogi?", "Islamabad"),
                ],
            ),
        ]
    } else {
        &[(
            "Ahmed bought two kilos of mangoes at the market yesterday.",
            &[
                ("What did Ahmed buy at the market?", "two kilos of mangoes"),
                ("Who bought the mangoes?", "Ahmed"),
            ],
        )]
    }
}

/// The conversation that asks for questions about one sentence, with worked examples first.
fn pairs_prompt(language: &str, sentence: &str) -> Vec<Value> {
    let mut m = vec![json!({"role": "system", "content": format!(
        "You write reading-comprehension questions in {language}, in the sentence's own script. Each question \
         is answered by words copied exactly from the sentence. Write each as Q: then A: on their own lines."
    )})];
    for (s, qa) in examples(sentence) {
        m.push(json!({"role": "user", "content": *s}));
        let reply: Vec<String> = qa.iter().map(|(q, a)| format!("Q: {q}\nA: {a}")).collect();
        m.push(json!({"role": "assistant", "content": reply.join("\n")}));
    }
    m.push(json!({"role": "user", "content": sentence}));
    m
}

/// The (answer, question) pairs of a reply written as `Q: ...` and `A: ...` lines.
pub fn pairs(reply: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut q: Option<String> = None;
    for line in reply.lines().map(str::trim) {
        if let Some(rest) = line.strip_prefix("Q:") {
            q = Some(clean_question(rest));
        } else if let Some(rest) = line.strip_prefix("A:")
            && let Some(question) = q.take()
        {
            let a = answer_lines(rest).into_iter().next().unwrap_or_default();
            if !a.is_empty() && !question.is_empty() {
                out.push((a, question));
            }
        }
    }
    out
}

/// The lines of a model's reply that name answers: bullets, numbers and quotes taken off.
pub fn answer_lines(reply: &str) -> Vec<String> {
    reply
        .lines()
        .map(|l| {
            let l = l.trim().trim_start_matches(['-', '*', '•', ' ']);
            // "1. " or "2) " numbering, not a number that is the answer
            let digits = l.chars().take_while(char::is_ascii_digit).count();
            let l = match l[digits..].strip_prefix(['.', ')']) {
                Some(rest) if digits > 0 && rest.starts_with(' ') => rest,
                _ => l,
            };
            l.trim()
                .trim_matches(|c: char| matches!(c, '"' | '\'' | '«' | '»' | '“' | '”' | '`'))
                .trim()
                .trim_end_matches(['.', ',', '۔', '،'])
                .trim()
                .to_string()
        })
        .filter(|l| !l.is_empty())
        .collect()
}

/// A model's question cleaned: its first line, any "Question:" taken off, quotes too, and the question mark of the
/// passage's script put on when it has none.
pub fn clean_question(reply: &str) -> String {
    let line = reply
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    let line = line
        .split_once(':')
        .filter(|(head, _)| head.chars().count() <= 12 && !head.contains('?'))
        .map_or(line, |(_, rest)| rest)
        .trim()
        .trim_matches(|c: char| matches!(c, '"' | '\'' | '«' | '»' | '“' | '”' | '`'))
        .trim();
    if line.is_empty() || fusion_facts::text::is_question(line) {
        return line.to_string();
    }
    let arabic = line.chars().any(|c| ('\u{0600}'..='\u{06ff}').contains(&c));
    let line = line.trim_end_matches(['.', '۔', '।']);
    format!("{line}{}", if arabic { '؟' } else { '?' })
}

impl Models for Many {
    fn id(&self) -> String {
        match &self.writer {
            None => format!("{}+{}", fusion_candle::chat::MODEL, qa::MANY_READER_ID),
            Some((name, _)) => format!(
                "{name}+{}",
                if self.tag == "en" {
                    qa::READER_ID
                } else {
                    qa::MANY_READER_ID
                }
            ),
        }
    }

    fn set_language(&mut self, tag: &str) {
        if self.tag != tag {
            self.tag = tag.to_string();
            self.language = fusion_reads::lang::name(tag);
        }
    }

    /// The model writes questions with their answers about the sentence; the answers that are words of the
    /// sentence are given, and their questions kept for [`Models::question`].
    fn answers(&mut self, passage: &str, start: usize, end: usize) -> Result<Vec<String>> {
        let Some(sentence) = passage.get(start..end) else {
            return Ok(Vec::new());
        };
        let prompt = pairs_prompt(&self.language, sentence.trim());
        let reply = match &self.writer {
            None => chat(&prompt, 160)?,
            // (a model that thinks first needs room for it)
            Some((_, ask)) => ask(&prompt, 800)?,
        };
        if std::env::var_os("FUSION_FACTS_DEBUG").is_some() {
            eprintln!("questions reply: {reply:?}");
        }
        self.written.clear();
        for (a, q) in pairs(&reply) {
            // the answer must be words of the sentence, and the question mustn't give it away
            if sentence.contains(&a)
                && !q.contains(&a)
                && !self.written.iter().any(|(x, _)| *x == a)
            {
                self.written.push((a, q));
            }
        }
        Ok(self.written.iter().map(|(a, _)| a.clone()).collect())
    }

    fn question(&mut self, _passage: &str, answer: &str, _at: usize) -> Result<String> {
        Ok(self
            .written
            .iter()
            .find(|(a, _)| a == answer)
            .map(|(_, q)| q.clone())
            .unwrap_or_default())
    }

    fn read(&mut self, question: &str, passage: &str) -> Result<Option<Found>> {
        Ok(self
            .reader
            .answer(question, passage)
            .map_err(err)?
            .map(found))
    }
}

/// The loader the app gives `fusion_facts` (`set_models`).
pub fn load(_home: &Path, family: Family) -> Result<Box<dyn Models>> {
    let cache = fusion_pipeline::work::cache_dir().join("qa");
    let log = |line: &str| eprintln!("fusion: facts and questions: {line}");
    let device = fusion_candle::pick_device("auto", true);
    match family {
        Family::English => {
            let files = qa::fetch(&cache, &log).map_err(err)?;
            Ok(Box::new(Qa {
                writer: qa::Generator::load(&files, &device).map_err(err)?,
                reader: qa::Reader::load(&files, &device).map_err(err)?,
            }))
        }
        Family::Many => {
            let files = qa::fetch_many(&cache, &log).map_err(err)?;
            Ok(Box::new(Many {
                writer: None,
                reader: qa::Reader::load_many(&files, &device).map_err(err)?,
                tag: String::new(),
                language: String::new(),
                written: Vec::new(),
            }))
        }
    }
}

/// The person's connected AI writing the questions, the readers here checking them: each reader loaded when a file in
/// its languages comes, and kept until this goes.
pub struct Asked {
    name: String,
    ask: Ask,
    en: Option<Many>,
    many: Option<Many>,
}

impl Asked {
    pub fn new(name: &str, ask: Ask) -> Asked {
        Asked {
            name: name.to_string(),
            ask,
            en: None,
            many: None,
        }
    }

    fn reader(&self, family: Family) -> Result<Many> {
        let cache = fusion_pipeline::work::cache_dir().join("qa");
        let log = |line: &str| eprintln!("fusion: facts and questions: {line}");
        let device = fusion_candle::pick_device("auto", true);
        let (reader, tag, language) = match family {
            Family::English => (
                qa::Reader::load(&qa::fetch(&cache, &log).map_err(err)?, &device),
                "en",
                "English",
            ),
            Family::Many => (
                qa::Reader::load_many(&qa::fetch_many(&cache, &log).map_err(err)?, &device),
                "",
                "",
            ),
        };
        Ok(Many {
            writer: Some((self.name.clone(), self.ask.clone())),
            reader: reader.map_err(err)?,
            tag: tag.into(),
            language: language.into(),
            written: Vec::new(),
        })
    }

    /// A file read as [`fusion_facts::make::read`] reads it, with this writer.
    pub fn read(&mut self, st: &Store, t: &Target) -> Result<Outcome> {
        let (english, other) = fusion_facts::make::languages(st, t)?;
        if english && self.en.is_none() {
            self.en = Some(self.reader(Family::English)?);
        }
        if other && self.many.is_none() {
            self.many = Some(self.reader(Family::Many)?);
        }
        fn of(m: &mut Option<Many>, yes: bool) -> Option<&mut dyn Models> {
            m.as_mut().filter(|_| yes).map(|m| m as &mut dyn Models)
        }
        fusion_facts::make::run(
            st,
            of(&mut self.en, english),
            of(&mut self.many, other),
            t,
            false,
            "",
            "fusion",
            "night",
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The real many-languages models on an Urdu passage: FUSION_QA_MODELS is the reader's cache folder,
    /// FUSION_CHAT_MODELS Fusion's own model's (both downloaded there when missing).
    #[test]
    #[ignore = "downloads 2.2 GB of models"]
    fn urdu_questions_are_written_and_checked() {
        let (Ok(qa_dir), Ok(chat_dir)) = (
            std::env::var("FUSION_QA_MODELS"),
            std::env::var("FUSION_CHAT_MODELS"),
        ) else {
            return;
        };
        let _ = crate::local_ai::CACHE.set(std::path::PathBuf::from(chat_dir));
        let files = qa::fetch_many(Path::new(&qa_dir), &|m| eprintln!("{m}")).unwrap();
        let mut m = Many {
            writer: None,
            reader: qa::Reader::load_many(&files, &fusion_candle::pick_device("cpu", false))
                .unwrap(),
            tag: String::new(),
            language: String::new(),
            written: Vec::new(),
        };
        let text = "علی نے کل بینک کو چار سو روپے دیے۔ لاہور میں آج صبح بہت بارش ہوئی۔ سارہ کی شادی دس دسمبر کو کراچی میں ہوگی۔";
        m.set_language("ur");
        for (a, b) in fusion_facts::text::sentences(text) {
            let answers = m.answers(text, a, b).unwrap();
            eprintln!("{:?} -> {answers:?}", &text[a..b]);
            for ans in answers {
                let at = text[a..b].find(&ans).map_or(a, |k| k + a);
                let q = m.question(text, &ans, at).unwrap();
                eprintln!("  Q {q:?} -> {:?}", m.read(&q, text).unwrap());
            }
        }
        let piece = fusion_facts::make::Piece {
            passage: "x1:1".into(),
            text: text.into(),
            marks: vec![(0, None)],
        };
        let found =
            fusion_facts::make::find(&mut m, &[piece], Family::Many, &[Some("ur".to_string())])
                .unwrap();
        for f in &found {
            eprintln!("{:?}: {} -> {:?} ({:?})", f.kind, f.text, f.answer, f.score);
        }
        let asked: Vec<&str> = found
            .iter()
            .filter(|f| f.kind == fusion_facts::store::Kind::Question)
            .map(|f| f.text.as_str())
            .collect();
        let roman = "Ali ne kal bank ko chaar sau rupay diye. Sara ki daawat das December ko Karachi mein hogi.";
        let piece = fusion_facts::make::Piece {
            passage: "x1:2".into(),
            text: roman.into(),
            marks: vec![(0, None)],
        };
        let r = fusion_facts::make::find(
            &mut m,
            &[piece],
            Family::Many,
            &[Some("ur-Latn".to_string())],
        )
        .unwrap();
        for f in &r {
            eprintln!(
                "Roman Urdu {:?}: {} -> {:?} ({:?})",
                f.kind, f.text, f.answer, f.score
            );
        }
        // Sara's wedding: when and where, asked in Urdu and found again by the reader
        assert!(
            asked.iter().any(|q| q.contains("سارہ") && q.ends_with('؟')),
            "{asked:?}"
        );
        assert!(
            found.iter().any(|f| f.answer.as_deref() == Some("کراچی")),
            "{asked:?}"
        );
    }

    #[test]
    fn question_and_answer_lines_pair_up() {
        let got = pairs(
            "Q: علی نے بینک کو کتنے روپے دیے\nA: چار سو روپے۔\nQ: dangling\nQ: Kis ne diye?\nA: Ali",
        );
        assert_eq!(
            got,
            [
                (
                    "چار سو روپے".to_string(),
                    "علی نے بینک کو کتنے روپے دیے؟".to_string()
                ),
                ("Ali".to_string(), "Kis ne diye?".to_string())
            ]
        );
    }

    #[test]
    fn answers_and_questions_are_cleaned() {
        assert_eq!(
            answer_lines("1. علی\n- \"400 روپے\"\n\n* لاہور۔\n2) 400 روپے"),
            ["علی", "400 روپے", "لاہور", "400 روپے"]
        );
        assert_eq!(
            clean_question("سوال: بینک کو پیسے کس نے دیے"),
            "بینک کو پیسے کس نے دیے؟"
        );
        assert_eq!(
            clean_question("\"Kis ne paise diye?\"\nextra"),
            "Kis ne paise diye?"
        );
        assert_eq!(clean_question("किसने पैसे दिए।"), "किसने पैसे दिए?");
    }
}
