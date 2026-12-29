//! Gemma 4 E2B on this computer (ADR-179): Google's small model that answers in words about words, pictures and
//! speech. The layers and the way it writes turns are `fusion-candle`'s; its eyes and ears are [`crate::gemma`]'s.
//!
//! Everything downloads the first time it's needed: the words' part (3.35 GB and a word list of 19 MB), then 112 MB to
//! see and 190 MB to hear. One reply at a time; it's let go when memory is short, or after 15 idle minutes.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use fusion_candle::gemma::{GemmaChat, Media, TOKENIZER, WEIGHTS, render};
use fusion_candle::{CandleTensor, Device};
use serde_json::{Value, json};

use crate::gemma::{self, CHAT_WIDTH, Seen};
use crate::textembed::{self, Pinned};
use crate::{MlError, Result};

pub use fusion_candle::chat::{Finish, Reply, Sample};
pub use fusion_candle::gemma::{CONTEXT, MODEL, tool_calls};

/// The most answers a question can offer it.
pub const MOST_OPTIONS: usize = 26;

const WORDS: Pinned = Pinned {
    commit: WEIGHTS.revision,
    files: &[(WEIGHTS.path, WEIGHTS.size, WEIGHTS.sha256)],
};
const LIST: Pinned = Pinned {
    commit: TOKENIZER.revision,
    files: &[(TOKENIZER.path, TOKENIZER.size, TOKENIZER.sha256)],
};

fn folder(cache: &Path, repo: &str) -> PathBuf {
    cache.join(format!("models--{}", repo.replace('/', "--")))
}

/// Whether its words' part is in `cache` whole, so a first answer won't wait for a download.
pub fn is_here(cache: &Path) -> bool {
    [(WEIGHTS.repo, &WORDS), (TOKENIZER.repo, &LIST)]
        .iter()
        .all(|(repo, p)| {
            p.files.iter().all(|(name, size, _)| {
                folder(cache, repo)
                    .join("snapshots")
                    .join(p.commit)
                    .join(name)
                    .metadata()
                    .is_ok_and(|m| m.is_file() && m.len() == *size)
            })
        })
}

/// Its weights and word list, downloaded first when they aren't here.
pub fn files(cache: &Path) -> Result<(PathBuf, PathBuf)> {
    let get = |repo: &str, p: &Pinned, name: &str| {
        textembed::pinned_files(repo, p, &folder(cache, repo), &|l| eprintln!("{l}"))
            .map(|d| d.join(name))
    };
    Ok((
        get(WEIGHTS.repo, &WORDS, WEIGHTS.path)?,
        get(TOKENIZER.repo, &LIST, TOKENIZER.path)?,
    ))
}

static HELD: Mutex<Option<(GemmaChat, fusion_memory::Resident)>> = Mutex::new(None);

/// Let it go when the memory is needed: not while it replies (it holds the lock).
fn unload() -> bool {
    HELD.try_lock().is_ok_and(|mut held| held.take().is_some())
}

/// Does `work` with the model, loaded first when it isn't.
fn with<T>(
    cache: &Path,
    work: impl FnOnce(&mut GemmaChat) -> fusion_candle::Result<T>,
) -> Result<T> {
    let mut held = HELD.lock().unwrap_or_else(PoisonError::into_inner);
    if held.is_none() {
        let (weights, list) = files(cache)?;
        // (more than half of the file, the words told to each layer, stays on disk)
        let lease = fusion_memory::admit(
            "Gemma 4",
            2300 * fusion_memory::MIB,
            std::time::Duration::from_secs(15 * 60),
        )
        .map_err(|e| MlError(e.to_string()))?;
        let device = fusion_candle::pick_device("auto", true);
        let model = GemmaChat::load(&weights, &list, &device).map_err(|e| MlError(e.0))?;
        *held = Some((model, lease.keep(unload)));
    }
    let Some((model, room)) = held.as_mut() else {
        return Err(MlError("Gemma 4 isn't loaded".into()));
    };
    room.touch();
    work(model).map_err(|e| MlError(e.0))
}

/// Something in a conversation that isn't words.
pub enum Thing {
    /// Resized as [`gemma::fits`] says.
    Picture(Seen),
    /// 16 kHz mono; a long one is heard in stretches of 30 seconds.
    Sound(Vec<f32>),
}

/// Each thing as the rows the model reads.
fn rows(cache: &Path, things: &[Thing]) -> Result<Vec<(Media, CandleTensor)>> {
    things
        .iter()
        .map(|t| {
            let (kind, v) = match t {
                Thing::Picture(p) => (Media::Picture, gemma::chat_picture(cache, p)?),
                Thing::Sound(x) => {
                    let most = (gemma::LONGEST * f64::from(gemma::RATE)) as usize;
                    let mut all = Vec::new();
                    for w in x
                        .chunks(most)
                        .filter(|w| w.len() >= gemma::RATE as usize / 10)
                    {
                        all.extend(gemma::chat_sound(cache, w)?);
                    }
                    if all.is_empty() {
                        return Err(MlError("the sound is too short to hear".into()));
                    }
                    (Media::Sound, all)
                }
            };
            let n = v.len() / CHAT_WIDTH;
            CandleTensor::from_vec(v, (n, CHAT_WIDTH), &Device::Cpu)
                .map(|t| (kind, t))
                .map_err(|e| MlError(e.to_string()))
        })
        .collect()
}

/// The reply to a conversation (OpenAI-style messages). `things` are its pictures and sounds, in the order their
/// parts come. Each new piece of text goes to `piece`, which returns false to stop.
pub fn reply(
    cache: &Path,
    messages: &[Value],
    tools: &[Value],
    things: &[Thing],
    sample: &Sample,
    piece: &mut dyn FnMut(&str) -> bool,
) -> Result<Reply> {
    let (prompt, marks) = render(messages, tools);
    if marks.len() != things.len() {
        return Err(MlError(format!(
            "the conversation has {} pictures and sounds, but {} came with it",
            marks.len(),
            things.len()
        )));
    }
    // (before the model is taken, so that a long sound doesn't keep others waiting for it)
    let rows = rows(cache, things)?;
    with(cache, |m| m.generate(&prompt, &rows, sample, piece))
}

/// How likely each of `options` is the answer to `ask` about `text` and `things`, adding up to 1. Nothing is written:
/// the options get letters, and what counts is how likely the model is to say each letter first.
pub fn choose(
    cache: &Path,
    text: &str,
    things: &[Thing],
    ask: &str,
    options: &[String],
) -> Result<Vec<f64>> {
    if !(2..=MOST_OPTIONS).contains(&options.len()) {
        return Err(MlError(format!(
            "give 2 to {MOST_OPTIONS} answers to pick from"
        )));
    }
    let letters: Vec<String> = ('A'..='Z').take(options.len()).map(String::from).collect();
    let mut say = String::new();
    if !text.trim().is_empty() {
        say.push_str(&format!("Text:\n{}\n\n", text.trim()));
    }
    say.push_str(&format!("{ask}\n\n"));
    for (l, o) in letters.iter().zip(options) {
        say.push_str(&format!("{l}. {o}\n"));
    }
    say.push_str("\nAnswer with the letter only.");
    let mut parts: Vec<Value> = things
        .iter()
        .map(|t| match t {
            Thing::Picture(_) => json!({"type": "image_url"}),
            Thing::Sound(_) => json!({"type": "input_audio"}),
        })
        .collect();
    parts.push(json!({"type": "text", "text": say}));
    let (prompt, _) = render(&[json!({"role": "user", "content": parts})], &[]);
    let rows = rows(cache, things)?;
    with(cache, |m| m.first(&prompt, &rows, &letters))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// With `GEMMA4_CACHE` holding the model: it hears a speech, and picks an answer about a text.
    #[test]
    fn hears_and_decides() {
        let Some(cache) = std::env::var_os("GEMMA4_CACHE").map(PathBuf::from) else {
            return;
        };
        assert!(is_here(&cache));
        let greedy = Sample {
            temperature: 0.0,
            max_tokens: 80,
            ..Sample::default()
        };
        if let Some(pics) = std::env::var_os("FUSION_MEDIAPIPE_DIR") {
            let wav = Path::new(&pics).join("pics/speech_16000_hz_mono.wav");
            let bytes = std::fs::read(wav).unwrap();
            let x: Vec<f32> = bytes[44..]
                .as_chunks::<2>()
                .0
                .iter()
                .map(|b| f32::from(i16::from_le_bytes(*b)) / 32768.0)
                .collect();
            let started = std::time::Instant::now();
            let r = reply(
                &cache,
                &[json!({"role": "user", "content": [
                    {"type": "input_audio"}, {"type": "text", "text": "Write down exactly what is said."}
                ]})],
                &[],
                &[Thing::Sound(x)],
                &greedy,
                &mut |_| true,
            )
            .unwrap();
            println!("{:?} {r:?}", started.elapsed());
            assert!(
                r.text.to_lowercase().contains("home late tomorrow"),
                "{r:?}"
            );
        }
        let started = std::time::Instant::now();
        let p = choose(
            &cache,
            "I was charged twice for March, please give me my money back.",
            &[],
            "Which team should answer this?",
            &["billing".into(), "delivery".into(), "jobs".into()],
        )
        .unwrap();
        println!("{:?} {p:?}", started.elapsed());
        assert!(p[0] > 0.8, "{p:?}");
    }
}
