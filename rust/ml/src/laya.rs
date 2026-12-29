//! Decisions about text, made by a small model that reads the question, its options and the text together (ADR-136):
//! Laya (multilingual, 149 million weights, Apache-2.0), in Google's MediaPipe bundle. It never writes anything: it
//! gives every option a score, and the scores become probabilities with the temperatures fitted for it.
//!
//! One look is 256 word pieces, the question and its options among them. A longer text is read in overlapping parts:
//! for a choice or a score the parts are averaged, the surer ones counting for more; for yes or no, the part surest
//! of yes decides, because one passage is enough to make a statement true.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::sync::{Mutex, OnceLock, PoisonError};

use ort::session::Session;
use ort::value::Tensor;
use serde_json::Value;
use tokenizers::Tokenizer;

use crate::{MlError, Model, Result};

pub const MODEL_NAME: &str = "laya-multilingual";
const ID: &str = "mp-laya";
/// The word pieces of one look.
const LONG: usize = 256;
const WIDTH: usize = 768;
const PAD: u32 = 0;
const END: u32 = 1;
const START: u32 = 2;
const MARK: u32 = 4;
/// The most word pieces of one option.
const OPTION: usize = 48;
/// The most options the model can tell apart.
pub const MOST_OPTIONS: usize = 20;
/// The most parts of a long text looked at.
const PARTS: usize = 8;

/// What is asked. The options are written as the model was trained to read them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// One of several.
    Choice,
    /// A level of a scale, lowest first.
    Score,
    /// Whether a statement holds.
    YesNo,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Kind::Choice => "choice",
            Kind::Score => "score",
            Kind::YesNo => "noul",
        }
    }
}

/// A question for the model: the instructions, and its options as `key` or `key: what it means`.
#[derive(Debug, Clone)]
pub struct Question {
    pub kind: Kind,
    pub ask: String,
    pub options: Vec<String>,
}

struct Temperatures {
    by_kind: Vec<f64>,
    by_options: serde_json::Map<String, Value>,
}

impl Temperatures {
    fn read(b: &[u8]) -> Result<Temperatures> {
        let v: Value = serde_json::from_slice(b)
            .map_err(|e| MlError(format!("the model's temperatures: {e}")))?;
        Ok(Temperatures {
            by_kind: v["temperature"]
                .as_array()
                .map(|a| a.iter().filter_map(Value::as_f64).collect())
                .unwrap_or_default(),
            by_options: v["temperature_by_options"]
                .as_object()
                .cloned()
                .unwrap_or_default(),
        })
    }

    fn of(&self, kind: Kind, options: usize) -> f64 {
        let size = match options {
            0..=2 => "2",
            3..=5 => "3-5",
            6..=10 => "6-10",
            _ => "11+",
        };
        self.by_options
            .get(&format!("{}:{size}", kind.name()))
            .and_then(Value::as_f64)
            .or_else(|| self.by_kind.get(kind as usize).copied())
            .unwrap_or(1.0)
            .max(1e-3)
    }
}

struct Loaded {
    words: Tokenizer,
    session: Session,
    temperatures: Temperatures,
    /// The bundle, and where in it the table of word vectors starts: its rows are read as they're needed, so that
    /// 393 MB of them stay on disk.
    file: File,
    table: u64,
    /// The row of the padding, which fills most looks.
    pad: Vec<f32>,
}

type Kept = Option<(Loaded, fusion_memory::Resident)>;

fn kept() -> &'static Mutex<Kept> {
    static K: OnceLock<Mutex<Kept>> = OnceLock::new();
    K.get_or_init(Mutex::default)
}

fn half(b: [u8; 2]) -> f32 {
    let h = u16::from_le_bytes(b);
    let sign = if h & 0x8000 == 0 { 1.0 } else { -1.0 };
    let (e, m) = (i32::from((h >> 10) & 0x1f), f32::from(h & 0x3ff));
    sign * if e == 0 {
        m * 2f32.powi(-24)
    } else {
        (1.0 + m / 1024.0) * 2f32.powi(e - 15)
    }
}

/// One word piece's vector, from a table of half-width numbers that starts `table` bytes into `file`.
pub(crate) fn row(file: &mut File, table: u64, id: u32, width: usize) -> Result<Vec<f32>> {
    let mut b = vec![0u8; width * 2];
    file.seek(SeekFrom::Start(table + u64::from(id) * (width as u64) * 2))
        .and_then(|_| file.read_exact(&mut b))
        .map_err(|e| MlError(format!("the model's word vectors: {e}")))?;
    Ok(b.as_chunks::<2>().0.iter().map(|c| half(*c)).collect())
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
    let temperatures = Temperatures::read(part("calibration.json")?)?;
    let onnx = fusion_litert::to_onnx(part("model.tflite")?, 0)?;
    let mut file = File::open(&path).map_err(bad)?;
    drop(bytes);
    let session = crate::session(Model::Bytes(&onnx), crate::vision::threads())?;
    let pad = row(&mut file, table, PAD, WIDTH)?;
    Ok(Loaded {
        words,
        session,
        temperatures,
        file,
        table,
        pad,
    })
}

/// The model, loaded when there is room for it, and let go of when other work needs the room.
fn with<T>(f: impl FnOnce(&mut Loaded) -> Result<T>) -> Result<T> {
    let here = kept()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .is_some();
    let lease = if here {
        None
    } else {
        Some(
            fusion_memory::admit(
                "the decision model",
                1500 * fusion_memory::MIB,
                std::time::Duration::from_secs(15 * 60),
            )
            .map_err(|e| MlError(e.to_string()))?,
        )
    };
    let mut k = kept().lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(lease) = lease.filter(|_| k.is_none()) {
        let l = load()?;
        let room = lease.keep(|| kept().try_lock().is_ok_and(|mut k| k.take().is_some()));
        *k = Some((l, room));
    }
    let (l, room) = k
        .as_mut()
        .ok_or_else(|| MlError("the decision model was let go of: try again".into()))?;
    room.touch();
    f(l)
}

fn pieces(words: &Tokenizer, text: &str) -> Result<Vec<u32>> {
    Ok(words
        .encode(text.replace("<mask>", " "), false)
        .map_err(|e| MlError(format!("the word list: {e}")))?
        .get_ids()
        .to_vec())
}

/// Everything before the text: the question, then each option after a mark, and where the marks are.
fn head(words: &Tokenizer, q: &Question) -> Result<(Vec<u32>, Vec<usize>)> {
    let mut ask = pieces(words, &format!("{} question: {}", q.kind.name(), q.ask))?;
    let mut options = Vec::with_capacity(q.options.len());
    for o in &q.options {
        let mut ids = vec![MARK];
        ids.extend(pieces(words, &format!(" {o}"))?.into_iter().take(OPTION));
        options.push(ids);
    }
    let left = |options: &[Vec<u32>]| LONG.saturating_sub(options.iter().map(Vec::len).sum());
    if left(&options) < 16 {
        let each = ((LONG - 16) / options.len().max(1)).max(4);
        options.iter_mut().for_each(|o| o.truncate(each));
    }
    ask.truncate(left(&options).max(8));
    let mut ids = vec![START];
    ids.extend(ask);
    ids.push(END);
    let mut marks = Vec::with_capacity(options.len());
    for o in options {
        marks.push(ids.len());
        ids.extend(o);
    }
    ids.push(END);
    Ok((ids, marks))
}

/// The parts of a text `n` pieces long, `room` pieces a part, a quarter shared with the next; the last one is full.
pub(crate) fn parts(n: usize, room: usize) -> Vec<(usize, usize)> {
    if n <= room || room == 0 {
        return vec![(0, n.min(room))];
    }
    let count = (n - room).div_ceil((room - room / 4).max(1)) + 1;
    let count = count.min(PARTS);
    (0..count)
        .map(|i| {
            let at = (n - room) * i / (count - 1).max(1);
            (at, at + room)
        })
        .collect()
}

fn look(l: &mut Loaded, kind: Kind, ids: &[u32], marks: &[usize]) -> Result<Vec<f32>> {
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
    let mut which = vec![0f32; 3];
    which[kind as usize] = 1.0;
    let mut feed: Vec<(String, Tensor<f32>)> = Vec::with_capacity(3);
    let (mut x, mut mask, mut which) = (Some(x), Some(mask), Some(which));
    for i in l.session.inputs() {
        let (shape, v): (Vec<usize>, _) = if i.name().contains("inputs_embeds") {
            (vec![1, LONG, WIDTH], x.take())
        } else if i.name().contains("attention_mask") {
            (vec![1, LONG], mask.take())
        } else {
            (vec![1, 3], which.take())
        };
        let v = v.ok_or_else(|| MlError("the decision model isn't the one expected".into()))?;
        feed.push((i.name().to_string(), Tensor::from_array((shape, v))?));
    }
    let out = l.session.run(feed)?;
    for (_, v) in out.iter() {
        let (shape, v) = v.try_extract_tensor::<f32>()?;
        if shape.last() == Some(&(LONG as i64)) {
            return Ok(marks.iter().map(|m| v[*m]).collect());
        }
    }
    Err(MlError("the decision model gave no scores".into()))
}

pub(crate) fn soft(logits: &[f32], temperature: f64) -> Vec<f64> {
    let z: Vec<f64> = logits.iter().map(|x| f64::from(*x) / temperature).collect();
    let top = z.iter().copied().fold(f64::MIN, f64::max);
    let e: Vec<f64> = z.iter().map(|x| (x - top).exp()).collect();
    let sum: f64 = e.iter().sum();
    e.iter().map(|x| x / sum).collect()
}

/// How sure a set of probabilities is: 1 when one of them has everything, 0 when they're all the same.
pub fn sureness(p: &[f64]) -> f64 {
    if p.len() < 2 {
        return 1.0;
    }
    let h: f64 = p.iter().map(|x| -x * x.max(1e-12).ln()).sum();
    (1.0 - h / (p.len() as f64).ln()).clamp(0.0, 1.0)
}

/// How likely each option is, in their order, for one text and several questions about it.
pub fn decide(text: &str, questions: &[Question]) -> Result<Vec<Vec<f64>>> {
    with(|l| {
        let words = pieces(&l.words, text)?;
        let mut out = Vec::with_capacity(questions.len());
        for q in questions {
            let n = q.options.len();
            if !(2..=MOST_OPTIONS).contains(&n) {
                return Err(MlError(format!(
                    "a decision takes 2 to {MOST_OPTIONS} options, and this one has {n}"
                )));
            }
            let (head, marks) = head(&l.words, q)?;
            let room = LONG.saturating_sub(head.len() + 1);
            let t = l.temperatures.of(q.kind, n);
            let mut looks = Vec::new();
            for (from, to) in parts(words.len(), room) {
                let mut ids = head.clone();
                ids.extend(&words[from..to]);
                ids.push(END);
                ids.truncate(LONG);
                if marks.iter().any(|m| *m >= LONG) {
                    return Err(MlError(
                        "the question and its options are too long: shorten them".into(),
                    ));
                }
                looks.push(soft(&look(l, q.kind, &ids, &marks)?, t));
            }
            out.push(together(q.kind, looks));
        }
        Ok(out)
    })
}

/// One answer from the answers of a text's parts.
pub(crate) fn together(kind: Kind, mut looks: Vec<Vec<f64>>) -> Vec<f64> {
    if looks.len() == 1 {
        return looks.swap_remove(0);
    }
    if kind == Kind::YesNo {
        return looks
            .into_iter()
            .max_by(|a, b| a[1].total_cmp(&b[1]))
            .unwrap_or_default();
    }
    let n = looks.first().map_or(0, Vec::len);
    let (mut sum, mut all) = (vec![0f64; n], 0f64);
    for p in &looks {
        let w = sureness(p) + 1e-3;
        all += w;
        sum.iter_mut().zip(p).for_each(|(s, x)| *s += w * x);
    }
    sum.iter().map(|s| s / all).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn half_numbers() {
        for (bits, v) in [
            (0x3c00u16, 1.0f32),
            (0xc000, -2.0),
            (0x3555, 0.333_251_95),
            (0x0001, 5.960_464_5e-8),
        ] {
            assert_eq!(half(bits.to_le_bytes()), v);
        }
    }

    #[test]
    fn a_long_text_in_parts() {
        assert_eq!(parts(50, 100), [(0, 50)]);
        assert_eq!(parts(0, 100), [(0, 0)]);
        assert_eq!(parts(150, 100), [(0, 100), (50, 150)]);
        let p = parts(10_000, 100);
        assert_eq!((p.len(), p[0], p[7]), (8, (0, 100), (9900, 10_000)));
        // one passage makes a statement true; a choice is the average
        let yes = together(Kind::YesNo, vec![vec![0.9, 0.1], vec![0.2, 0.8]]);
        assert_eq!(yes, [0.2, 0.8]);
        let c = together(Kind::Choice, vec![vec![0.5, 0.5], vec![0.99, 0.01]]);
        assert!(c[0] > 0.98 && (c[0] + c[1] - 1.0).abs() < 1e-9, "{c:?}");
    }

    /// With `FUSION_LAYA_ROWS` (the model's own fixtures, `fixtures/gate_rows_s256.json`) and `FUSION_MEDIAPIPE_DIR`:
    /// the same word pieces and marks for every row, and the same scores within a few hundredths.
    #[test]
    fn answers_as_the_original_does() {
        let (Some(rows), Some(dir)) = (
            std::env::var_os("FUSION_LAYA_ROWS"),
            std::env::var_os("FUSION_MEDIAPIPE_DIR"),
        ) else {
            return;
        };
        crate::vision::set_models_dir(dir.into());
        let v: Value = serde_json::from_slice(&std::fs::read(rows).unwrap()).unwrap();
        let ids_of = |r: &Value, k: &str| -> Vec<u64> {
            r[k].as_array()
                .unwrap()
                .iter()
                .map(|x| x.as_u64().unwrap())
                .collect()
        };
        let (mut worst, mut n) = (0f64, 0);
        with(|l| {
            for r in v["rows"].as_array().unwrap() {
                let kind =
                    [Kind::Choice, Kind::Score, Kind::YesNo][r["qtype"].as_u64().unwrap() as usize];
                let ids: Vec<u32> = ids_of(r, "sequence_ids")
                    .iter()
                    .map(|x| *x as u32)
                    .collect();
                let marks: Vec<usize> = ids_of(r, "marker_positions")
                    .iter()
                    .map(|x| *x as usize)
                    .collect();
                // the head is remade from the words between the marks, so that the order of a map doesn't matter
                let end = ids
                    .iter()
                    .enumerate()
                    .skip(*marks.last().unwrap())
                    .find(|(_, i)| **i == END)
                    .unwrap()
                    .0;
                let cut = |a: usize, b: usize| l.words.decode(&ids[a + 1..b], false).unwrap();
                let q = Question {
                    kind,
                    ask: r["question"]["instructions"].as_str().unwrap().into(),
                    options: (0..marks.len())
                        .map(|i| {
                            cut(marks[i], marks.get(i + 1).copied().unwrap_or(end))
                                .trim()
                                .to_string()
                        })
                        .collect(),
                };
                if !r["head_squeeze"].as_bool().unwrap() {
                    assert_eq!(
                        head(&l.words, &q)?,
                        (ids[..=end].to_vec(), marks.clone()),
                        "{}",
                        r["row_id"]
                    );
                }
                let got = soft(&look(l, kind, &ids, &marks)?, 1.0);
                for (g, w) in got.iter().zip(r["probabilities"].as_array().unwrap()) {
                    worst = worst.max((g - w.as_f64().unwrap()).abs());
                }
                n += 1;
            }
            Ok(())
        })
        .unwrap();
        println!("{n} rows, the furthest probability is {worst:.5} away");
        assert!(n > 100 && worst < 0.02, "{worst}");
    }
}
