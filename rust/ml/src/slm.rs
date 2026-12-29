//! Google's two small language models for one job each (ADR-137): English text proofread, and summarised in a
//! sentence or in key points. 200 million weights, 4 and 8 bits wide, 118 MB each, on ONNX Runtime through
//! [`litert`](crate::litert).
//!
//! Each is a `.litertlm` bundle: a `.tflite` file with two graphs (`prefill` reads the text, `decode` writes a piece
//! at a time) and the word pieces ([`spm`](crate::spm)). They were trained on English only.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use ort::session::Session;
use ort::value::{DynValue, Tensor, TensorElementType};

use crate::spm::Pieces;
use crate::{MlError, Model, Result, litert};

/// What to do with a text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Job {
    /// Its spelling and grammar corrected.
    Proofread,
    /// In a sentence or two.
    Short,
    /// As a few points, one a line.
    Points,
}

impl Job {
    fn model(self) -> &'static str {
        match self {
            Job::Proofread => "mp-proofread",
            Job::Short | Job::Points => "mp-summarise",
        }
    }

    /// The name the results are stored under.
    pub fn model_name(self) -> &'static str {
        match self {
            Job::Proofread => "google-proofread-200m",
            Job::Short | Job::Points => "google-summarise-200m",
        }
    }

    /// The text as the model was trained to be asked.
    fn ask(self, text: &str) -> String {
        match self {
            Job::Proofread => format!("{text} <ctrl1>"),
            Job::Short => format!("<ctrl2>tldr\n{text} <ctrl1>"),
            Job::Points => format!("<ctrl3>keypoints\n{text} <ctrl1>"),
        }
    }
}

/// The most pieces a model holds, those it reads and those it writes together.
pub const HOLDS: usize = 8192;
const START: u32 = 2;
const END: u32 = 1;
/// What a model writes when it is done, when it doesn't write [`END`].
const DONE: &str = "<end_of_turn>";

struct Loaded {
    pieces: Pieces,
    reads: Session,
    writes: Session,
}

type Shared = Arc<Mutex<Loaded>>;
type Kept = HashMap<&'static str, (Shared, fusion_memory::Resident)>;

fn kept() -> &'static Mutex<Kept> {
    static K: OnceLock<Mutex<Kept>> = OnceLock::new();
    K.get_or_init(Mutex::default)
}

fn load(id: &'static str) -> Result<Shared> {
    let mut all = kept().lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((s, room)) = all.get(id) {
        room.touch();
        return Ok(s.clone());
    }
    let path = crate::vision::downloaded(id)?;
    // (each graph has its own copy of the weights)
    let size = std::fs::metadata(&path).map_or(0, |m| m.len());
    let lease = fusion_memory::admit(
        &format!("the {id} model"),
        fusion_memory::model_size(&path, size + 200 * fusion_memory::MIB),
        std::time::Duration::from_secs(15 * 60),
    )
    .map_err(|e| MlError(e.to_string()))?;
    let pieces = litert::with(&format!("{id}/vocabulary.spm"), Pieces::read)?;
    let graph = |name: &str| {
        let onnx = litert::with(&format!("{id}/model.tflite"), |b| {
            let n = fusion_litert::signatures(b)?
                .iter()
                .position(|s| s.name == name)
                .ok_or_else(|| MlError(format!("the {id} model has no {name}")))?;
            Ok(fusion_litert::to_onnx(b, n)?)
        })?;
        crate::session(Model::Bytes(&onnx), crate::vision::threads())
    };
    let s = Arc::new(Mutex::new(Loaded {
        pieces,
        reads: graph("prefill")?,
        writes: graph("decode")?,
    }));
    let room = lease.keep(move || {
        kept()
            .try_lock()
            .is_ok_and(|mut all| all.remove(id).is_some())
    });
    all.insert(id, (s.clone(), room));
    Ok(s)
}

/// How many pieces a text is for a job's model.
pub fn length(job: Job, text: &str) -> Result<usize> {
    let shared = load(job.model())?;
    let lm = shared.lock().unwrap_or_else(PoisonError::into_inner);
    Ok(lm.pieces.encode(text).len())
}

/// The model's answer for a text (up to `most` pieces of it); `stop` is asked between pieces and ends it early with
/// what is written so far.
pub fn run(job: Job, text: &str, most: usize, stop: &dyn Fn() -> bool) -> Result<String> {
    write(job, text, most, stop, &mut |_| {})
}

/// The same, with each new piece of the answer given to `say` as it is written.
pub fn write(
    job: Job,
    text: &str,
    most: usize,
    stop: &dyn Fn() -> bool,
    say: &mut dyn FnMut(&str),
) -> Result<String> {
    let shared = load(job.model())?;
    let mut lm = shared.lock().unwrap_or_else(PoisonError::into_inner);
    lm.answer(&job.ask(text), most, stop, say)
}

/// How much of `said` can be shown: not a letter half written, nor what may be the start of [`DONE`].
fn ready(said: &str) -> &str {
    let said = said.split(DONE).next().unwrap_or_default();
    let said = said.trim_end_matches(char::REPLACEMENT_CHARACTER);
    match said.rfind('<') {
        Some(at) if DONE.starts_with(&said[at..]) => &said[..at],
        _ => said,
    }
}

/// The memory between pieces, by input name: what went in comes out changed and goes in again.
type Memory = HashMap<String, DynValue>;

fn empty(session: &Session, room: usize) -> Result<Memory> {
    session
        .inputs()
        .iter()
        .filter(|i| i.name().starts_with("kv_cache"))
        .map(|i| {
            let shape: Vec<usize> = i
                .dtype()
                .tensor_shape()
                .map(|s| {
                    s.iter()
                        .map(|d| usize::try_from(*d).unwrap_or(room))
                        .collect()
                })
                .unwrap_or_default();
            if i.dtype().tensor_type() != Some(TensorElementType::Float32) {
                return Err(MlError("the model's memory isn't of numbers".into()));
            }
            let zeros = vec![0f32; shape.iter().product()];
            let v = Tensor::from_array((shape, zeros))?.into_dyn();
            Ok((i.name().to_string(), v))
        })
        .collect()
}

/// One pass over `tokens`, the first at place `from`; gives the scores of the next piece when the graph has them.
fn step(
    session: &mut Session,
    memory: &mut Memory,
    tokens: &[u32],
    from: usize,
    room: usize,
) -> Result<Option<u32>> {
    let n = tokens.len();
    let whole = |v: usize| i32::try_from(v).map_err(|_| MlError("the text is too long".into()));
    let ids: Vec<i32> = tokens
        .iter()
        .map(|t| whole(*t as usize))
        .collect::<Result<_>>()?;
    let places: Vec<i32> = (from..from + n).map(whole).collect::<Result<_>>()?;
    let sees: Vec<bool> = (from..from + n)
        .flat_map(|row| (0..room).map(move |col| col <= row))
        .collect();
    let mut feed: Vec<(String, DynValue)> = memory.drain().collect();
    feed.push((
        "tokens".into(),
        Tensor::from_array(([1, n], ids))?.into_dyn(),
    ));
    feed.push((
        "input_pos".into(),
        Tensor::from_array(([n], places))?.into_dyn(),
    ));
    feed.push((
        "mask".into(),
        Tensor::from_array(([1, 1, n, room], sees))?.into_dyn(),
    ));
    let mut next = None;
    for (name, v) in session.run(feed)? {
        if let Some(name) = name.strip_suffix("/next") {
            memory.insert(name.to_string(), v);
        } else if name == "logits" {
            let (_, scores) = v.try_extract_tensor::<f32>()?;
            next = scores
                .iter()
                .enumerate()
                .max_by(|a, b| a.1.total_cmp(b.1))
                .and_then(|(i, _)| u32::try_from(i).ok());
        }
    }
    Ok(next)
}

impl Loaded {
    fn answer(
        &mut self,
        asked: &str,
        most: usize,
        stop: &dyn Fn() -> bool,
        say: &mut dyn FnMut(&str),
    ) -> Result<String> {
        let mut tokens = vec![START];
        tokens.extend(self.pieces.encode(asked));
        let read = tokens.len();
        if read + 1 >= HOLDS {
            return Err(MlError(format!(
                "the text is too long for this model: {read} pieces, and it holds {HOLDS}"
            )));
        }
        let room = (read + most).min(HOLDS);
        let mut memory = empty(&self.reads, room)?;
        // a few hundred at a time: the mask grows with both
        let (last, before) = tokens
            .split_last()
            .ok_or_else(|| MlError("there is no text".into()))?;
        for (i, some) in before.chunks(256).enumerate() {
            step(&mut self.reads, &mut memory, some, i * 256, room)?;
        }
        let mut said: Vec<u32> = Vec::new();
        let mut token = *last;
        let mut shown = String::new();
        for at in read - 1..room {
            if stop() {
                break;
            }
            let next = step(&mut self.writes, &mut memory, &[token], at, room)?
                .ok_or_else(|| MlError("the model gave no answer".into()))?;
            if next == END {
                break;
            }
            said.push(next);
            let tail = &said[said.len().saturating_sub(DONE.len())..];
            if next != 0 && self.pieces.decode(tail).trim_end().ends_with(DONE) {
                break;
            }
            token = next;
            let now = self.pieces.decode(&said);
            // (without the space the answer starts with, and its last space waits for the word after it)
            let now = ready(&now).trim();
            if let Some(new) = now.strip_prefix(shown.as_str()).filter(|n| !n.is_empty()) {
                say(new);
                shown.push_str(new);
            }
        }
        let out = self.pieces.decode(&said);
        let out = out.split(DONE).next().unwrap_or_default();
        Ok(out.trim().to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_whole_pieces_are_shown() {
        assert_eq!(ready("It is 3 < 5"), "It is 3 < 5");
        assert_eq!(ready("Done.<end_of"), "Done.");
        assert_eq!(ready("Done.<end_of_turn>\n"), "Done.");
        assert_eq!(ready("caf\u{fffd}"), "caf");
    }

    /// With `FUSION_MEDIAPIPE_DIR` holding the two models: the guides' own examples.
    #[test]
    fn a_sentence_corrected_and_a_text_made_short() {
        let Some(dir) = std::env::var_os("FUSION_MEDIAPIPE_DIR") else {
            return;
        };
        crate::vision::set_models_dir(dir.into());
        let never = || false;
        for (wrong, right) in [
            (
                "Their are severel typos in this sentance.",
                "There are several typos in this sentence.",
            ),
            (
                "She go to school yesterday.",
                "She went to school yesterday.",
            ),
        ] {
            let t = std::time::Instant::now();
            let got = run(Job::Proofread, wrong, 100, &never).unwrap();
            println!("{got:?} {:?}", t.elapsed());
            assert_eq!(got, right);
        }
        let text = "The city council met on Tuesday evening to discuss the new library. Residents had asked for \
                    longer opening hours and a room for children. After two hours of debate, the council agreed to \
                    spend four million dollars on the building, which will open in the spring of next year. The \
                    mayor said the library would also offer free computer classes for older people.";
        for job in [Job::Short, Job::Points] {
            let t = std::time::Instant::now();
            let mut pieces = Vec::new();
            let got = write(job, text, 200, &never, &mut |p| pieces.push(p.to_string())).unwrap();
            assert!(pieces.len() > 5, "{pieces:?}");
            assert_eq!(pieces.concat(), got);
            println!("{job:?}: {got} {:?}", t.elapsed());
            assert!(got.contains("library") && got.len() < text.len());
        }
    }
}
