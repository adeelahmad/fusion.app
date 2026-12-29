//! Decisions about English text by GLiNER2.5-Decide (ADR-179; Fastino, Apache-2.0), in Google's MediaPipe bundle:
//! a DeBERTa that reads the question, its options and the text in one look and gives every option a score. Several
//! questions share a look when they fit, so asking three things costs about as much as asking one.
//!
//! What it reads is what the original writes (`gliner2` 2.0.0): `( [P] question ( [L] option … ) )` for each
//! question, `[SEP_STRUCT]` between them, `[SEP_TEXT]`, then the text's words in lower case, each word cut into
//! pieces on its own. One look is 256 word pieces; a longer text is read in overlapping parts, as Laya's is.

use std::fs::File;
use std::sync::{Mutex, OnceLock, PoisonError};

use ort::session::Session;
use ort::value::Tensor;
use tokenizers::Tokenizer;

use crate::laya::{Kind, Question, parts, row, soft, together};
use crate::{MlError, Model, Result};

pub const MODEL_NAME: &str = "gliner2.5-decide";
const ID: &str = "mp-gliner-decide";
/// The word pieces of one look.
const LONG: usize = 256;
const WIDTH: usize = 1024;
/// The most options of all the questions in a look.
const SLOTS: usize = 32;
/// The word pieces of a look kept for the text.
const TEXT: usize = 96;
const PAD: u32 = 0;
const BETWEEN: u32 = 128_001;
const THEN_TEXT: u32 = 128_002;
const ASK: u32 = 128_003;
const OPTION: u32 = 128_007;

struct Loaded {
    words: Tokenizer,
    session: Session,
    /// The bundle, and where in it the word vectors start (262 MB that stay on disk).
    file: File,
    table: u64,
    pad: Vec<f32>,
}

type Kept = Option<(Loaded, fusion_memory::Resident)>;

fn kept() -> &'static Mutex<Kept> {
    static K: OnceLock<Mutex<Kept>> = OnceLock::new();
    K.get_or_init(Mutex::default)
}

fn load() -> Result<Loaded> {
    let path = crate::vision::downloaded(ID)?;
    let bad = |e: std::io::Error| MlError(format!("{}: {e}", path.display()));
    let bytes = std::fs::read(&path).map_err(bad)?;
    let part = |name: &str| fusion_litert::bundle::file(&bytes, name);
    let table = part("token_embeddings_fp16.bin")?;
    let table = (table.as_ptr() as usize - bytes.as_ptr() as usize) as u64;
    let mut words = Tokenizer::from_bytes(part("tokenizer.json")?)
        .map_err(|e| MlError(format!("the word list: {e}")))?;
    words.with_padding(None);
    words
        .with_truncation(None)
        .map_err(|e| MlError(format!("the word list: {e}")))?;
    let onnx = fusion_litert::to_onnx(part("model.tflite")?, 0)?;
    let mut file = File::open(&path).map_err(bad)?;
    drop(bytes);
    let session = crate::session(Model::Bytes(&onnx), crate::vision::threads())?;
    let pad = row(&mut file, table, PAD, WIDTH)?;
    Ok(Loaded {
        words,
        session,
        file,
        table,
        pad,
    })
}

/// The model, loaded when there is room for it, and let go of when other work needs the room.
fn with<T>(f: impl FnOnce(&mut Loaded) -> Result<T>) -> Result<T> {
    let mut k = kept().lock().unwrap_or_else(PoisonError::into_inner);
    if k.is_none() {
        let lease = fusion_memory::admit(
            "GLiNER2.5-Decide",
            1700 * fusion_memory::MIB,
            std::time::Duration::from_secs(15 * 60),
        )
        .map_err(|e| MlError(e.to_string()))?;
        let l = load()?;
        let room = lease.keep(|| kept().try_lock().is_ok_and(|mut k| k.take().is_some()));
        *k = Some((l, room));
    }
    let (l, room) = k
        .as_mut()
        .ok_or_else(|| MlError("the decision model isn't loaded".into()))?;
    room.touch();
    f(l)
}

/// Whether a letter belongs to a word (the marks that sit on letters don't, as in the original).
fn wordy(c: char) -> bool {
    c == '_' || c.is_alphanumeric()
}

/// The length of an e-mail address at the start of `s`, and 0 without one.
fn address(s: &str) -> usize {
    let ascii = |s: &str, more: &str| {
        s.find(|c: char| !(c.is_ascii_alphanumeric() || more.contains(c)))
            .unwrap_or(s.len())
    };
    let name = ascii(s, "._%+-");
    if name == 0 || !s[name..].starts_with('@') {
        return 0;
    }
    let host = &s[name + 1..];
    let mut end = ascii(host, ".-");
    // back to the last dot that has two letters or more behind it
    while let Some(dot) = host[..end].rfind('.') {
        let tail = host[dot + 1..end]
            .find(|c: char| !c.is_ascii_alphabetic())
            .unwrap_or(end - dot - 1);
        if dot > 0 && tail >= 2 {
            return name + 1 + dot + 1 + tail;
        }
        end = dot;
    }
    0
}

/// The words of a text as the original splits it: links, addresses, @names, words (hyphens inside), and each other
/// sign alone; in lower case.
fn split(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut s = text;
    while let Some(c) = s.chars().next() {
        if c.is_whitespace() {
            s = &s[c.len_utf8()..];
            continue;
        }
        let run = |s: &str, f: fn(char) -> bool| s.find(|c| !f(c)).unwrap_or(s.len());
        let to_space = run(s, |c| !c.is_whitespace());
        let head = s[..to_space].to_lowercase();
        let link = ["https://", "http://", "www."]
            .iter()
            .any(|p| head.starts_with(p) && head.len() > p.len());
        let mut n = if link { to_space } else { address(s) };
        if n == 0 && c == '@' {
            let name = run(&s[1..], |c| c == '_' || c.is_ascii_alphanumeric());
            n = if name > 0 { name + 1 } else { 0 };
        }
        if n == 0 && wordy(c) {
            n = run(s, wordy);
            while s[n..].starts_with('-') {
                let more = run(&s[n + 1..], wordy);
                if more == 0 {
                    break;
                }
                n += 1 + more;
            }
        }
        if n == 0 {
            n = c.len_utf8();
        }
        out.push(s[..n].to_lowercase());
        s = &s[n..];
    }
    out
}

fn pieces(words: &Tokenizer, one: &str) -> Result<Vec<u32>> {
    Ok(words
        .encode(one, false)
        .map_err(|e| MlError(format!("the word list: {e}")))?
        .get_ids()
        .to_vec())
}

/// The text's word pieces, a full stop put at its end when it has none, as the model was taught.
fn text_pieces(words: &Tokenizer, text: &str) -> Result<Vec<u32>> {
    let dot = if text.ends_with(['.', '!', '?']) {
        ""
    } else {
        "."
    };
    let mut ids = Vec::new();
    for w in split(&format!("{text}{dot}")) {
        ids.extend(pieces(words, &w)?);
    }
    Ok(ids)
}

/// A question as its task: the name, then what each option means.
fn task(q: &Question) -> (String, Vec<String>) {
    let mut name = q.ask.clone();
    let mut labels = Vec::with_capacity(q.options.len());
    for o in &q.options {
        let (key, about) = o.split_once(": ").unwrap_or((o, ""));
        labels.push(key.to_string());
        if !about.is_empty() {
            name.push_str(&format!(" [DESCRIPTION] {key}: {about}"));
        }
    }
    (name, labels)
}

/// A question's word pieces, and where its options' marks are among them.
fn schema(words: &Tokenizer, name: &str, labels: &[String]) -> Result<(Vec<u32>, Vec<usize>)> {
    let (open, close) = (pieces(words, "(")?, pieces(words, ")")?);
    let mut ids = open.clone();
    ids.push(ASK);
    ids.extend(pieces(words, name)?);
    ids.extend(&open);
    let mut marks = Vec::with_capacity(labels.len());
    for l in labels {
        marks.push(ids.len());
        ids.push(OPTION);
        ids.extend(pieces(words, l)?);
    }
    ids.extend(&close);
    ids.extend(&close);
    Ok((ids, marks))
}

/// Every option's score.
fn look(l: &mut Loaded, ids: &[u32], marks: &[usize]) -> Result<Vec<f32>> {
    let mut x = Vec::with_capacity(LONG * WIDTH);
    for i in 0..LONG {
        match ids.get(i) {
            Some(id) => x.extend(row(&mut l.file, l.table, *id, WIDTH)?),
            None => x.extend_from_slice(&l.pad),
        }
    }
    let mask: Vec<f32> = (0..LONG)
        .map(|i| f32::from(u8::from(i < ids.len())))
        .collect();
    let mut route = vec![0f32; SLOTS * LONG];
    for (i, m) in marks.iter().enumerate() {
        route[i * LONG + m] = 1.0;
    }
    let (mut x, mut mask, mut route) = (Some(x), Some(mask), Some(route));
    let mut feed: Vec<(String, Tensor<f32>)> = Vec::with_capacity(3);
    for i in l.session.inputs() {
        // the inputs have no names of their own: args_0, args_1, args_2
        let (shape, v): (Vec<usize>, _) = match i.name().bytes().rev().find(u8::is_ascii_digit) {
            Some(b'0') => (vec![1, LONG, WIDTH], x.take()),
            Some(b'1') => (vec![1, LONG], mask.take()),
            _ => (vec![1, SLOTS, LONG], route.take()),
        };
        let v = v.ok_or_else(|| MlError("the decision model isn't the one expected".into()))?;
        feed.push((i.name().to_string(), Tensor::from_array((shape, v))?));
    }
    let out = l.session.run(feed)?;
    for (_, v) in out.iter() {
        let (_, v) = v.try_extract_tensor::<f32>()?;
        if v.len() == SLOTS {
            return Ok(v[..marks.len()].to_vec());
        }
    }
    Err(MlError("the decision model gave no scores".into()))
}

/// The questions that are read together: as many as leave room for the text, in their order.
fn groups(sizes: &[(usize, usize)]) -> Vec<Vec<usize>> {
    let mut out: Vec<Vec<usize>> = Vec::new();
    let (mut long, mut options) = (0, 0);
    for (i, (n, k)) in sizes.iter().enumerate() {
        let fits = long + n + 1 + TEXT <= LONG && options + k <= SLOTS;
        match out.last_mut() {
            Some(g) if fits => {
                g.push(i);
                long += n + 1;
                options += k;
            }
            _ => {
                out.push(vec![i]);
                (long, options) = (n + 1, *k);
            }
        }
    }
    out
}

/// How likely each option is, in their order, for one text and several questions about it.
pub fn decide(text: &str, questions: &[Question]) -> Result<Vec<Vec<f64>>> {
    with(|l| {
        let words = text_pieces(&l.words, text)?;
        let mut asked = Vec::with_capacity(questions.len());
        for q in questions {
            let (name, labels) = task(q);
            let s = schema(&l.words, &name, &labels)?;
            if !(2..=SLOTS).contains(&labels.len()) || s.0.len() + 17 > LONG {
                return Err(MlError(
                    "the question and its answers are too long for GLiNER: shorten them, or pick Laya or Gemma 4"
                        .into(),
                ));
            }
            asked.push(s);
        }
        let sizes: Vec<(usize, usize)> = asked.iter().map(|(i, m)| (i.len(), m.len())).collect();
        let mut out = vec![Vec::new(); questions.len()];
        for g in groups(&sizes) {
            let (mut head, mut marks) = (Vec::new(), Vec::new());
            for (n, i) in g.iter().enumerate() {
                if n > 0 {
                    head.push(BETWEEN);
                }
                marks.extend(asked[*i].1.iter().map(|m| m + head.len()));
                head.extend(&asked[*i].0);
            }
            head.push(THEN_TEXT);
            let mut looks: Vec<Vec<Vec<f64>>> = vec![Vec::new(); g.len()];
            for (from, to) in parts(words.len(), LONG - head.len()) {
                let mut ids = head.clone();
                ids.extend(&words[from..to]);
                let said = look(l, &ids, &marks)?;
                let mut at = 0;
                for (n, i) in g.iter().enumerate() {
                    let k = asked[*i].1.len();
                    looks[n].push(soft(&said[at..at + k], 1.0));
                    at += k;
                }
            }
            for (i, looks) in g.iter().zip(looks) {
                out[*i] = together(questions[*i].kind, looks);
            }
        }
        Ok(out)
    })
}

/// The kinds of question it answers in the way they're written for it.
#[must_use]
pub fn question(kind: Kind, ask: &str, options: Vec<String>) -> Question {
    let ask = match (kind, ask) {
        (Kind::YesNo, a) => format!("Is this true? {a}"),
        (Kind::Score, "") => "level".into(),
        (Kind::Choice, "") => "category".into(),
        (_, a) => a.to_string(),
    };
    Question { kind, ask, options }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_split_as_the_original_does() {
        assert_eq!(
            split("Mail Ann.Lee@Example.co.uk, or see WWW.example.com/A now!"),
            [
                "mail",
                "ann.lee@example.co.uk",
                ",",
                "or",
                "see",
                "www.example.com/a",
                "now",
                "!"
            ]
        );
        assert_eq!(
            split("a well-known @Name_1 x- $5"),
            ["a", "well-known", "@name_1", "x", "-", "$", "5"]
        );
        assert_eq!(split("a@b"), ["a", "@b"]);
        assert!(split(" \n").is_empty());
    }

    #[test]
    fn questions_share_a_look_when_they_fit() {
        assert_eq!(
            groups(&[(40, 5), (40, 4), (100, 4), (20, 30)]),
            [vec![0, 1], vec![2], vec![3]]
        );
        assert_eq!(groups(&[]), Vec::<Vec<usize>>::new());
    }

    /// The model's own worked example: the same word pieces, and the same probabilities within a few hundredths.
    /// With `FUSION_MEDIAPIPE_DIR`.
    #[test]
    fn answers_as_the_original_does() {
        let Some(dir) = std::env::var_os("FUSION_MEDIAPIPE_DIR") else {
            return;
        };
        crate::vision::set_models_dir(dir.into());
        let text = "Hi, this is Mirela Tovantis. The wireless headphones I ordered arrived on Tuesday with a cracked \
                    case, and the left earbud will not charge. Please send a replacement or refund me before the \
                    weekend.";
        let q = |ask: &str, o: &[&str]| Question {
            kind: Kind::Choice,
            ask: ask.into(),
            options: o.iter().map(|s| (*s).to_string()).collect(),
        };
        let asked = [
            q(
                "intent",
                &[
                    "refund_request",
                    "replacement_request",
                    "order_status",
                    "technical_support",
                    "other",
                ],
            ),
            q("urgency", &["low", "medium", "high"]),
            q("sentiment", &["positive", "neutral", "negative"]),
            q(
                "topics",
                &["shipping", "product_quality", "billing", "battery"],
            ),
        ];
        with(|l| {
            let (ids, marks) = schema(&l.words, "intent", &asked[0].options)?;
            assert_eq!(
                ids[..8],
                [287, 128_003, 5875, 287, 128_007, 6257, 616, 40952]
            );
            assert_eq!(marks, [4, 8, 12, 16, 20]);
            Ok(())
        })
        .unwrap();
        let p = decide(text, &asked).unwrap();
        for (got, want) in p.iter().zip([
            &[0.566, 0.302, 0.034, 0.044, 0.053][..],
            &[0.181, 0.372, 0.447],
            &[0.209, 0.284, 0.507],
        ]) {
            for (g, w) in got.iter().zip(want) {
                assert!((g - w).abs() < 0.05, "{got:?} for {want:?}");
            }
        }
        for (ask, yes) in [
            ("The customer wants their money back.", true),
            ("The customer is happy with the headphones.", false),
            ("Something arrived broken.", true),
            ("The letter is about a holiday.", false),
        ] {
            let q = question(Kind::YesNo, ask, vec!["no".into(), "yes".into()]);
            let p = decide(text, &[q]).unwrap();
            println!("{ask} {:.2}", p[0][1]);
            assert_eq!(p[0][1] > 0.5, yes, "{ask} {p:?}");
        }
    }
}
