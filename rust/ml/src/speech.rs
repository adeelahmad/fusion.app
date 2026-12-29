//! Text read aloud by Kokoro (82 million weights, Apache-2.0) through sherpa-onnx, on this computer (ADR-137):
//! 28 English voices, American and British, 8 Chinese ones, 4 Hindi and 5 Japanese. 157 MB, downloaded once. Fourteen
//! more, for six other languages and English, are Pocket TTS's, and five English ones Phonon's ([`crate::pocket`]); the
//! Punjabi and Urdu ones, and the person's own voice, are ZONOS3-Mini's ([`crate::zonos`]).
//!
//! sherpa-onnx takes sounds, not spelling, for English: [`sounds`] finds each word in the model's pronouncing
//! dictionary, says numbers as words, and works a name that isn't there out from its letters.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use sherpa_onnx::{
    GenerationConfig, OfflineTts, OfflineTtsConfig, OfflineTtsKokoroModelConfig,
    OfflineTtsModelConfig,
};

use crate::textembed::{self, Pinned};
use crate::timed;
pub use crate::timed::Word;
use crate::{MlError, Result};

pub const MODEL_NAME: &str = "kokoro-82m";
/// The samples of a second of its speech.
pub const RATE: u32 = 24_000;
/// The voice used when none is picked.
pub const FIRST: &str = "af_heart";

const REPO: &str = "csukuangfj/kokoro-int8-multi-lang-v1_0";
const FILES: Pinned = Pinned {
    commit: "57adb37fc0e8d4bd430cfc1b8f8c2294945b9af2",
    files: &[
        (
            "model.int8.onnx",
            114_202_993,
            "75635ea3b85a32d00094dcdd61a258aba87c160f7c264c304a7b3ae9d734195e",
        ),
        (
            "voices.bin",
            28_200_960,
            "1c5a5b983d3d50d8586d437a51f3faa2da7919ce76a013c081e65671a3447c29",
        ),
        (
            "lexicon-us-en.txt",
            5_956_885,
            "7daaab53a181be9885b853a8582bf1838186317e5dadacbcef9c426d6fa0da14",
        ),
        (
            "lexicon-gb-en.txt",
            6_366_635,
            "c4cbb37316f62210dff52718a7afcaae24f50c032cc75ab47ae67b831d1049e7",
        ),
        (
            "lexicon-zh.txt",
            2_365_182,
            "902bc2d20ac7c449c5ecbbbb23c89d12119c03ed5b8ed27f114f0260c9e35229",
        ),
        (
            "tokens.txt",
            687,
            "6ebb6bb288f20f3ae8d004d3c2ca27697da27c037d75e81a60e2a6a663f95425",
        ),
        (
            "number-zh.fst",
            64_482,
            "743f402181fcfebf76cc2f0546b71fa26476e626fbe4e460fb7b4c3a7a8bd5bd",
        ),
        (
            "date-zh.fst",
            59_154,
            "eb8aa079ae3cb81d8f4404992f39d61a0cb990947512b5b8d1e54d1f6980e718",
        ),
        (
            "phone-zh.fst",
            88_630,
            "1ac2b6fa56b1442320c4de7db08353bab8963a2b57f365eebcdd3a2d3562f8d7",
        ),
    ],
};

/// A voice: its name, its number in the model, and its language.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Voice {
    pub id: &'static str,
    number: i32,
    pub language: &'static str,
}

/// Not a number of Kokoro's: the voice is one of Pocket TTS's.
const POCKET: i32 = -1;
/// The same, for the voices of Phonon.
const PHONON: i32 = -3;
/// The number of ZONOS3-Mini's voices ([`crate::zonos`]).
const ZONOS: i32 = -2;
/// The person's own voice, once they gave it to Fusion ([`crate::zonos::own`]).
pub const OWN: &str = "mine";

const fn voice(id: &'static str, number: i32, language: &'static str) -> Voice {
    Voice {
        id,
        number,
        language,
    }
}

/// The voices Fusion offers (`af_`, `am_`: American, female and male; `bf_`, `bm_`: British; `zf_`, `zm_`: Chinese;
/// `h`: Hindi; `j`: Japanese).
/// The model has voices for other languages too, but no dictionary for them.
/// The ones with a name of their own (`estelle`, `freya`) are Pocket TTS's and Phonon's ([`crate::pocket`]).
pub const VOICES: [Voice; 69] = [
    voice("af_heart", 3, "en-US"),
    voice("af_alloy", 0, "en-US"),
    voice("af_aoede", 1, "en-US"),
    voice("af_bella", 2, "en-US"),
    voice("af_jessica", 4, "en-US"),
    voice("af_kore", 5, "en-US"),
    voice("af_nicole", 6, "en-US"),
    voice("af_nova", 7, "en-US"),
    voice("af_river", 8, "en-US"),
    voice("af_sarah", 9, "en-US"),
    voice("af_sky", 10, "en-US"),
    voice("am_adam", 11, "en-US"),
    voice("am_echo", 12, "en-US"),
    voice("am_eric", 13, "en-US"),
    voice("am_fenrir", 14, "en-US"),
    voice("am_liam", 15, "en-US"),
    voice("am_michael", 16, "en-US"),
    voice("am_onyx", 17, "en-US"),
    voice("am_puck", 18, "en-US"),
    voice("am_santa", 19, "en-US"),
    voice("bf_alice", 20, "en-GB"),
    voice("bf_emma", 21, "en-GB"),
    voice("bf_isabella", 22, "en-GB"),
    voice("bf_lily", 23, "en-GB"),
    voice("bm_daniel", 24, "en-GB"),
    voice("bm_fable", 25, "en-GB"),
    voice("bm_george", 26, "en-GB"),
    voice("bm_lewis", 27, "en-GB"),
    voice("zf_xiaobei", 45, "zh"),
    voice("zf_xiaoni", 46, "zh"),
    voice("zf_xiaoxiao", 47, "zh"),
    voice("zf_xiaoyi", 48, "zh"),
    voice("zm_yunjian", 49, "zh"),
    voice("zm_yunxi", 50, "zh"),
    voice("zm_yunxia", 51, "zh"),
    voice("zm_yunyang", 52, "zh"),
    voice("hf_alpha", 31, "hi"),
    voice("hf_beta", 32, "hi"),
    voice("hm_omega", 33, "hi"),
    voice("hm_psi", 34, "hi"),
    voice("jf_alpha", 37, "ja"),
    voice("jf_gongitsune", 38, "ja"),
    voice("jf_nezumi", 39, "ja"),
    voice("jf_tebukuro", 40, "ja"),
    voice("jm_kumo", 41, "ja"),
    voice("alba", POCKET, "en-US"),
    voice("azelma", POCKET, "en-US"),
    voice("cosette", POCKET, "en-US"),
    voice("eponine", POCKET, "en-US"),
    voice("fantine", POCKET, "en-US"),
    voice("javert", POCKET, "en-US"),
    voice("jean", POCKET, "en-US"),
    voice("marius", POCKET, "en-US"),
    voice("estelle", POCKET, "fr-FR"),
    voice("juergen", POCKET, "de-DE"),
    voice("lola", POCKET, "es-ES"),
    voice("giovanni", POCKET, "it-IT"),
    voice("rafael", POCKET, "pt-BR"),
    voice("daan", POCKET, "nl-NL"),
    voice("freya", PHONON, "en-US"),
    voice("claire", PHONON, "en-US"),
    voice("lukas", PHONON, "en-US"),
    voice("sofia", PHONON, "en-US"),
    voice("lucas", PHONON, "en-US"),
    voice("pa_ananya", ZONOS, "pa"),
    voice("pa_arjun", ZONOS, "pa"),
    voice("ur_ananya", ZONOS, "ur"),
    voice("ur_arjun", ZONOS, "ur"),
    voice(OWN, ZONOS, "mul"),
];

/// What tells one recording of the person's own voice from the next; None: Fusion has none.
pub fn own_mark() -> Option<String> {
    use sha2::{Digest, Sha256};
    let v = crate::zonos::own()?;
    let b: Vec<u8> = v.iter().flat_map(|x| x.to_le_bytes()).collect();
    Some(
        Sha256::digest(b)
            .iter()
            .take(8)
            .map(|x| format!("{x:02x}"))
            .collect(),
    )
}

impl Voice {
    /// The voice called `id`; empty: the first one.
    pub fn of(id: &str) -> Option<Voice> {
        let id = if id.trim().is_empty() {
            FIRST
        } else {
            id.trim()
        };
        VOICES.into_iter().find(|v| v.id == id)
    }

    /// The voices that can be used now: the person's own first, once Fusion has it.
    pub fn here() -> impl Iterator<Item = Voice> {
        let (own, made): (Vec<Voice>, Vec<Voice>) = VOICES.into_iter().partition(|v| v.id == OWN);
        own.into_iter()
            .filter(|_| crate::zonos::own().is_some())
            .chain(made)
    }

    /// Its name as people read it (`Heart`).
    pub fn name(&self) -> String {
        if self.id == OWN {
            return "My voice".into();
        }
        let n = self.id.split_once('_').map_or(self.id, |(_, n)| n);
        let mut c = n.chars();
        c.next()
            .map(|f| f.to_uppercase().chain(c).collect())
            .unwrap_or_default()
    }

    /// The model it belongs to.
    pub fn model(&self) -> &'static str {
        match self.number {
            POCKET => "pocket-tts",
            PHONON => "phonon-31m-en",
            ZONOS => crate::zonos::MODEL_NAME,
            _ => MODEL_NAME,
        }
    }

    fn chinese(&self) -> bool {
        self.language == "zh"
    }
}

struct Loaded {
    tts: OfflineTts,
    dictionaries: HashMap<&'static str, Arc<Dictionary>>,
    /// How kanji are read, once a Japanese voice has asked.
    japanese: Option<crate::japanese::Japanese>,
    dir: PathBuf,
}

type Kept = Option<(Loaded, fusion_memory::Resident)>;

fn kept() -> &'static Mutex<Kept> {
    static K: OnceLock<Mutex<Kept>> = OnceLock::new();
    K.get_or_init(Mutex::default)
}

fn load(cache: &Path) -> Result<Loaded> {
    let dir = textembed::pinned_files(
        REPO,
        &FILES,
        &cache.join(format!("models--{}", REPO.replace('/', "--"))),
        &|l| eprintln!("{l}"),
    )?;
    let at = |f: &str| dir.join(f).to_string_lossy().into_owned();
    let config = OfflineTtsConfig {
        model: OfflineTtsModelConfig {
            kokoro: OfflineTtsKokoroModelConfig {
                model: Some(at("model.int8.onnx")),
                voices: Some(at("voices.bin")),
                tokens: Some(at("tokens.txt")),
                lexicon: Some(format!(
                    "{},{}",
                    at("lexicon-us-en.txt"),
                    at("lexicon-zh.txt")
                )),
                ..Default::default()
            },
            num_threads: i32::try_from(crate::vision::threads()).unwrap_or(4),
            ..Default::default()
        },
        rule_fsts: Some(
            ["date-zh.fst", "number-zh.fst", "phone-zh.fst"]
                .map(at)
                .join(","),
        ),
        max_num_sentences: 1,
        silence_scale: 0.2,
        ..Default::default()
    };
    let tts = OfflineTts::create(&config)
        .ok_or_else(|| MlError("the voice model couldn't be loaded".into()))?;
    Ok(Loaded {
        tts,
        dictionaries: HashMap::new(),
        japanese: None,
        dir,
    })
}

/// `text` read aloud: samples at [`RATE`]. `speed`: 1 is the voice's own pace, 0.5 to 2. `cache` is where the model is
/// kept; `stop` is asked between sentences.
pub fn speak(
    cache: &Path,
    text: &str,
    voice: Voice,
    speed: f32,
    stop: &dyn Fn() -> bool,
) -> Result<Vec<f32>> {
    if matches!(voice.number, POCKET | PHONON) {
        let said = if voice.number == PHONON {
            // (it reads letters only)
            let text: Vec<String> = text.lines().map(in_words).collect();
            let code = crate::pocket::PHONON_CODE;
            crate::pocket::speak(cache, &text.join("\n"), voice.id, code, stop)?
        } else {
            let code = voice.language.get(..2).unwrap_or("en");
            crate::pocket::speak(cache, text, voice.id, code, stop)?
        };
        return Ok(paced(&said, speed.clamp(0.5, 2.0)));
    }
    if voice.number == ZONOS {
        let said = crate::zonos::speak(cache, text, voice.id, stop)?;
        return Ok(paced(&said, speed.clamp(0.5, 2.0)));
    }
    let here = kept()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .is_some();
    let lease = if here {
        None
    } else {
        Some(
            fusion_memory::admit(
                "the voice model",
                600 * fusion_memory::MIB,
                std::time::Duration::from_secs(15 * 60),
            )
            .map_err(|e| MlError(e.to_string()))?,
        )
    };
    let mut k = kept().lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(lease) = lease.filter(|_| k.is_none()) {
        let l = load(cache)?;
        let room = lease.keep(|| kept().try_lock().is_ok_and(|mut k| k.take().is_some()));
        *k = Some((l, room));
    }
    let (l, room) = k
        .as_mut()
        .ok_or_else(|| MlError("the voice model was let go of: try again".into()))?;
    room.touch();
    let config = |phoneme_codepoints| GenerationConfig {
        speed: speed.clamp(0.5, 2.0),
        sid: voice.number,
        phoneme_codepoints,
        ..Default::default()
    };
    let made = |a: Option<sherpa_onnx::GeneratedAudio>| {
        a.map(|a| a.samples().to_vec())
            .ok_or_else(|| MlError("the voice model said nothing".into()))
    };
    let text = text.replace('\0', " ");
    let mut out = Vec::new();
    if voice.chinese() {
        for line in text.lines().filter(|l| !l.trim().is_empty()) {
            if stop() {
                break;
            }
            let c = config(None);
            out.extend(made(l.tts.generate_with_config(
                line,
                &c,
                None::<fn(&[f32], f32) -> bool>,
            ))?);
            pause(&mut out, 0.3);
        }
        return Ok(out);
    }
    let file = if voice.language == "en-GB" {
        "lexicon-gb-en.txt"
    } else {
        "lexicon-us-en.txt"
    };
    if !l.dictionaries.contains_key(file) {
        let d = Dictionary::read(&l.dir.join(file), &l.dir.join("tokens.txt"))?;
        l.dictionaries.insert(file, Arc::new(d));
    }
    let Some(d) = l.dictionaries.get(file).cloned() else {
        return Ok(out);
    };
    if voice.language == "ja" && l.japanese.is_none() {
        l.japanese = Some(crate::japanese::Japanese::load(cache)?);
    }
    for line in text.lines() {
        let line = match (voice.language, &l.japanese) {
            ("hi", _) => breaths(crate::hindi::said(line, &d), &d),
            ("ja", Some(j)) => breaths(j.said(line, &d), &d),
            _ => sounds(line, &d),
        };
        let empty = line.is_empty();
        for s in line {
            if stop() {
                return Ok(out);
            }
            let c = config(Some(vec![s.chars().map(|c| c as i32).collect()]));
            out.extend(made(l.tts.generate_with_config(
                "",
                &c,
                None::<fn(&[f32], f32) -> bool>,
            ))?);
            pause(&mut out, 0.12);
        }
        if !empty {
            pause(&mut out, 0.2);
        }
    }
    Ok(out)
}

/// A piece of a text read aloud.
pub struct ReadAloud {
    pub samples: Vec<f32>,
    /// When each word is said, from the start of the first piece.
    pub words: Vec<Word>,
}

/// As [`speak`], a few sentences at a time, the first as soon as it's made: `said` is given each piece in turn.
pub fn speak_each(
    cache: &Path,
    text: &str,
    voice: Voice,
    speed: f32,
    stop: &dyn Fn() -> bool,
    said: &mut dyn FnMut(ReadAloud) -> Result<()>,
) -> Result<()> {
    let mut before = 0.0;
    for (at, piece) in timed::pieces(text) {
        if stop() {
            break;
        }
        let samples = speak(cache, &piece, voice, speed, stop)?;
        let mut words = timed::words(&piece, &samples, RATE);
        for w in &mut words {
            w.from += at;
            w.to += at;
            w.start += before;
            w.end += before;
        }
        before += samples.len() as f64 / f64::from(RATE);
        said(ReadAloud { samples, words })?;
    }
    Ok(())
}

/// `x` said `speed` times as fast at the same pitch: short overlapping pieces laid closer together or further apart,
/// each moved a little to where it goes on best from the one before (WSOLA).
fn paced(x: &[f32], speed: f32) -> Vec<f32> {
    const PIECE: usize = RATE as usize / 33;
    const HOP: usize = PIECE / 2;
    const REACH: usize = RATE as usize / 100;
    if (speed - 1.0).abs() < 0.01 || x.len() < PIECE * 3 {
        return x.to_vec();
    }
    let long = (x.len() as f64 / f64::from(speed)) as usize;
    let mut out = vec![0f32; long + PIECE];
    let window: Vec<f32> = (0..HOP * 2)
        .map(|i| {
            let turn = std::f32::consts::TAU * (i as f32 + 0.5) / (HOP * 2) as f32;
            0.5 - 0.5 * turn.cos()
        })
        .collect();
    let mut last = 0;
    for (n, to) in (0..long).step_by(HOP).enumerate() {
        let about = (to as f64 * f64::from(speed)) as usize;
        let mut from = about.min(x.len());
        if n > 0 && last + HOP * 2 <= x.len() {
            // what would have come next, had nothing been moved
            let next = &x[last + HOP..last + HOP * 2];
            let mut best = f32::MIN;
            for at in (about.saturating_sub(REACH)..=about + REACH).step_by(4) {
                let Some(here) = x.get(at..at + HOP) else {
                    break;
                };
                let (like, size) = here
                    .iter()
                    .zip(next)
                    .fold((0f32, 1e-6f32), |(l, s), (a, b)| (l + a * b, s + a * a));
                let score = like / size.sqrt();
                if score > best {
                    (best, from) = (score, at);
                }
            }
        }
        for (i, w) in window.iter().enumerate() {
            // (the very first half-piece has nothing to fade in over)
            let w = if n == 0 && i < HOP { 1.0 } else { *w };
            if let (Some(o), Some(v)) = (out.get_mut(to + i), x.get(from + i)) {
                *o += v * w;
            }
        }
        last = from;
    }
    out.truncate(long);
    out
}

/// An English line with its numbers and signs in words, its marks kept.
pub(crate) fn in_words(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut open = true;
    for p in pieces(line) {
        match p {
            Piece::Word(w) => {
                if !open {
                    out.push(' ');
                }
                out.push_str(&w);
                open = false;
            }
            Piece::Mark(c @ ('(' | '“')) => {
                out.push(' ');
                out.push(c);
                open = true;
            }
            Piece::Mark(c) => {
                out.push(c);
                open = false;
            }
        }
    }
    out
}

fn pause(out: &mut Vec<f32>, seconds: f64) {
    let n = (seconds * f64::from(RATE)) as usize;
    out.extend(std::iter::repeat_n(0.0, n));
}

// ------------------------------------------------------------------------------------------------ spelling to sounds

/// How words are said, and the sounds the model knows.
pub struct Dictionary {
    words: HashMap<String, String>,
    known: HashSet<char>,
}

impl Dictionary {
    fn read(words: &Path, known: &Path) -> Result<Dictionary> {
        let read = |p: &Path| {
            std::fs::read_to_string(p).map_err(|e| MlError(format!("{}: {e}", p.display())))
        };
        Ok(Dictionary::of(&read(words)?, &read(known)?))
    }

    fn of(words: &str, known: &str) -> Dictionary {
        let mut d = Dictionary {
            words: HashMap::new(),
            known: known.lines().filter_map(|l| l.chars().next()).collect(),
        };
        for l in words.lines() {
            if let Some((w, s)) = l.split_once(' ') {
                let s: String = s.chars().filter(|c| !c.is_whitespace()).collect();
                d.words.entry(w.to_lowercase()).or_insert(s);
            }
        }
        d
    }

    pub(crate) fn word(&self, w: &str) -> String {
        let low = w.to_lowercase();
        match low.as_str() {
            "a" => return "ɐ".into(),
            "" => return String::new(),
            _ => {}
        }
        let capitals = w.chars().count() > 1 && w.chars().all(|c| c.is_uppercase());
        if let Some(s) = self.words.get(&low) {
            return s.clone();
        }
        // BBC, GPU: letter by letter
        if capitals && w.chars().count() <= 5 {
            return low
                .chars()
                .map(|c| self.words.get(&c.to_string()).cloned().unwrap_or_default())
                .collect::<Vec<_>>()
                .join(" ");
        }
        // a name's ending: Adeel's, Kowalskis
        for (end, sound) in [("'s", "z"), ("s", "z"), ("'ll", "əl"), ("'d", "d")] {
            if let Some(stem) = low.strip_suffix(end).filter(|s| s.len() > 2) {
                let said = self.words.get(stem).cloned();
                if let Some(s) = said.or_else(|| end.starts_with('\'').then(|| spelt(stem))) {
                    return s + sound;
                }
            }
        }
        spelt(&low)
    }

    fn keep(&self, s: String) -> String {
        s.chars().filter(|c| self.known.contains(c)).collect()
    }
}

/// The most sounds said in one breath (the model takes 510).
const BREATH: usize = 380;

/// A part of a line in any language: a word's sounds, or a mark that shapes how it's said.
#[derive(Debug, PartialEq)]
pub(crate) enum Said {
    Word(String),
    Mark(char),
}

impl Said {
    pub(crate) fn word(sounds: String) -> Said {
        Said::Word(sounds)
    }

    /// A mark, if it's one the voice knows.
    pub(crate) fn mark(c: char) -> Option<Said> {
        match c {
            ',' | '.' | '!' | '?' | ';' | ':' | '…' | '(' | ')' | '“' | '”' => {
                Some(Said::Mark(c))
            }
            '—' | '–' => Some(Said::Mark('—')),
            _ => None,
        }
    }
}

/// A line of text as sentences of sounds, ready to be said.
pub fn sounds(line: &str, d: &Dictionary) -> Vec<String> {
    let said = pieces(line).into_iter().map(|p| match p {
        Piece::Word(w) => Said::Word(d.word(&w)),
        Piece::Mark(c) => Said::Mark(c),
    });
    breaths(said, d)
}

/// Words and marks as sentences, none longer than the model can take.
fn breaths(said: impl IntoIterator<Item = Said>, d: &Dictionary) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut now = String::new();
    let end = |now: &mut String, out: &mut Vec<String>| {
        let s = d.keep(std::mem::take(now)).trim().to_string();
        if s.chars().any(char::is_alphabetic) {
            out.push(s);
        }
    };
    for piece in said {
        match piece {
            Said::Word(s) => {
                if now.chars().count() + s.chars().count() > BREATH {
                    end(&mut now, &mut out);
                }
                if !now.is_empty() && !now.ends_with([' ', '(', '“']) {
                    now.push(' ');
                }
                now.push_str(&s);
            }
            Said::Mark(c) => {
                now.push(c);
                if matches!(c, '.' | '!' | '?' | '…') || (c == ',' && now.chars().count() > 250) {
                    end(&mut now, &mut out);
                }
            }
        }
    }
    end(&mut now, &mut out);
    out
}

#[derive(Debug, PartialEq)]
enum Piece {
    Word(String),
    Mark(char),
}

fn pieces(line: &str) -> Vec<Piece> {
    let c: Vec<char> = line.replace(['’', '‘'], "'").chars().collect();
    let mut out = Vec::new();
    let word = |out: &mut Vec<Piece>, w: &str| {
        out.extend(w.split_whitespace().map(|w| Piece::Word(w.into())));
    };
    let mut i = 0;
    while i < c.len() {
        let money =
            matches!(c[i], '$' | '£' | '€') && c.get(i + 1).is_some_and(char::is_ascii_digit);
        if c[i].is_ascii_digit() || money {
            let sign = money.then_some(c[i]);
            let from = i + usize::from(money);
            let mut to = from;
            while to < c.len()
                && (c[to].is_ascii_digit()
                    || (matches!(c[to], '.' | ',' | ':')
                        && c.get(to + 1).is_some_and(char::is_ascii_digit)))
            {
                to += 1;
            }
            let n: String = c[from..to].iter().collect();
            let mut tail = to;
            while tail < c.len() && c[tail].is_ascii_alphabetic() {
                tail += 1;
            }
            let after: String = c[to..tail].iter().collect::<String>().to_lowercase();
            i = to;
            if matches!(after.as_str(), "st" | "nd" | "rd" | "th") {
                word(&mut out, &ordinal(&number(&n)));
                i = tail;
            } else {
                word(&mut out, &number(&n));
            }
            match sign {
                Some('$') => word(&mut out, if n == "1" { "dollar" } else { "dollars" }),
                Some('£') => word(&mut out, if n == "1" { "pound" } else { "pounds" }),
                Some(_) => word(&mut out, if n == "1" { "euro" } else { "euros" }),
                None => {}
            }
        } else if c[i].is_alphabetic() {
            let from = i;
            while i < c.len()
                && (c[i].is_alphabetic()
                    || (c[i] == '\'' && c.get(i + 1).is_some_and(|c| c.is_alphabetic())))
            {
                i += 1;
            }
            word(&mut out, &c[from..i].iter().collect::<String>());
        } else {
            match c[i] {
                '%' => word(&mut out, "percent"),
                '&' => word(&mut out, "and"),
                '+' => word(&mut out, "plus"),
                '=' => word(&mut out, "equals"),
                '@' => word(&mut out, "at"),
                m @ (',' | '.' | '!' | '?' | ';' | ':' | '…' | '(' | ')' | '“' | '”') => {
                    // (a dot inside an address or a file's name is said)
                    if m == '.'
                        && i > 0
                        && c[i - 1].is_alphanumeric()
                        && c.get(i + 1).is_some_and(|c| c.is_alphanumeric())
                    {
                        word(&mut out, "dot");
                    } else if out.last() != Some(&Piece::Mark(m)) {
                        out.push(Piece::Mark(m));
                    }
                }
                '—' | '–' => out.push(Piece::Mark('—')),
                _ => {}
            }
            i += 1;
        }
    }
    out
}

const ONES: [&str; 20] = [
    "zero",
    "one",
    "two",
    "three",
    "four",
    "five",
    "six",
    "seven",
    "eight",
    "nine",
    "ten",
    "eleven",
    "twelve",
    "thirteen",
    "fourteen",
    "fifteen",
    "sixteen",
    "seventeen",
    "eighteen",
    "nineteen",
];
const TENS: [&str; 10] = [
    "", "", "twenty", "thirty", "forty", "fifty", "sixty", "seventy", "eighty", "ninety",
];

fn whole(n: u64) -> String {
    let and = |head: String, rest: u64| {
        if rest == 0 {
            head
        } else {
            format!("{head} {}", whole(rest))
        }
    };
    match n {
        0..20 => ONES[n as usize].into(),
        20..100 => and(TENS[(n / 10) as usize].into(), n % 10),
        100..1000 => and(format!("{} hundred", whole(n / 100)), n % 100),
        _ => {
            let (size, name) = [
                (1_000_000_000_000, "trillion"),
                (1_000_000_000, "billion"),
                (1_000_000, "million"),
                (1000, "thousand"),
            ]
            .into_iter()
            .find(|(s, _)| n >= *s)
            .unwrap_or((1000, "thousand"));
            and(format!("{} {name}", whole(n / size)), n % size)
        }
    }
}

fn digits(s: &str) -> String {
    s.chars()
        .filter_map(|c| c.to_digit(10))
        .map(|d| ONES[d as usize])
        .collect::<Vec<_>>()
        .join(" ")
}

/// A number in words: 1,250; 3.14; 10:30; 2026 as a year; a long or zero-led one digit by digit.
fn number(s: &str) -> String {
    if let Some((h, m)) = s.split_once(':') {
        let minutes = m.split(':').next().unwrap_or(m);
        let minutes = match minutes.parse::<u64>() {
            Ok(0) if h.len() <= 2 => "o'clock".into(),
            Ok(m) if m < 10 => format!("oh {}", whole(m)),
            Ok(m) => whole(m),
            Err(_) => digits(minutes),
        };
        return format!("{} {minutes}", number(h));
    }
    let plain = s.replace(',', "");
    if let Some((w, f)) = plain.split_once('.') {
        let f = if f.contains('.') {
            f.split('.').map(number).collect::<Vec<_>>().join(" point ")
        } else {
            digits(f)
        };
        return format!("{} point {f}", number(w));
    }
    if (plain.starts_with('0') && plain.len() > 1) || plain.len() > 15 {
        return digits(&plain);
    }
    let n: u64 = plain.parse().unwrap_or(0);
    if plain.len() == 4 && s.len() == 4 && (1100..2100).contains(&n) && !(2000..2010).contains(&n) {
        let (a, b) = (n / 100, n % 100);
        return match b {
            0 => format!("{} hundred", whole(a)),
            1..10 => format!("{} oh {}", whole(a), whole(b)),
            _ => format!("{} {}", whole(a), whole(b)),
        };
    }
    whole(n)
}

/// `twenty one` to `twenty first`.
fn ordinal(words: &str) -> String {
    let (head, last) = words.rsplit_once(' ').map_or(("", words), |(h, l)| (h, l));
    let last = match last {
        "one" => "first".into(),
        "two" => "second".into(),
        "three" => "third".into(),
        "five" => "fifth".into(),
        "eight" => "eighth".into(),
        "nine" => "ninth".into(),
        "twelve" => "twelfth".into(),
        l => l
            .strip_suffix('y')
            .map_or_else(|| format!("{l}th"), |l| format!("{l}ieth")),
    };
    format!("{head} {last}").trim().to_string()
}

/// How groups of letters usually sound, the longest first. The names that aren't in an English dictionary are often
/// from elsewhere, so the vowels are the plain ones.
const LETTERS: &[(&str, &str)] = &[
    ("tion", "ʃən"),
    ("sch", "ʃ"),
    ("tch", "ʧ"),
    ("aa", "ɑ"),
    ("ee", "i"),
    ("oo", "u"),
    ("ai", "I"),
    ("ay", "A"),
    ("ey", "A"),
    ("ei", "A"),
    ("au", "W"),
    ("aw", "ɔ"),
    ("ea", "i"),
    ("ie", "i"),
    ("oa", "O"),
    ("oi", "Y"),
    ("oy", "Y"),
    ("ou", "u"),
    ("ow", "O"),
    ("ue", "u"),
    ("ew", "u"),
    ("ar", "ɑɹ"),
    ("er", "əɹ"),
    ("ir", "ɪɹ"),
    ("or", "ɔɹ"),
    ("ur", "ɜɹ"),
    ("ch", "ʧ"),
    ("sh", "ʃ"),
    ("th", "θ"),
    ("ph", "f"),
    ("kh", "k"),
    ("gh", "ɡ"),
    ("zh", "ʒ"),
    ("dh", "d"),
    ("bh", "b"),
    ("ng", "ŋ"),
    ("ck", "k"),
    ("qu", "kw"),
    ("wh", "w"),
    ("wr", "ɹ"),
    ("kn", "n"),
    ("ce", "sɛ"),
    ("ci", "sɪ"),
    ("cy", "si"),
    ("a", "ɑ"),
    ("b", "b"),
    ("c", "k"),
    ("d", "d"),
    ("e", "ɛ"),
    ("f", "f"),
    ("g", "ɡ"),
    ("h", "h"),
    ("i", "ɪ"),
    ("j", "ʤ"),
    ("k", "k"),
    ("l", "l"),
    ("m", "m"),
    ("n", "n"),
    ("o", "O"),
    ("p", "p"),
    ("q", "k"),
    ("r", "ɹ"),
    ("s", "s"),
    ("t", "t"),
    ("u", "ʊ"),
    ("v", "v"),
    ("w", "w"),
    ("x", "ks"),
    ("y", "i"),
    ("z", "z"),
];

const LONG_VOWELS: &str = "iuAIWOYɔɑ";
const VOWELS: &str = "iuAIWOYɔɑɛɪʊɜə";

/// A word's sounds worked out from its letters.
fn spelt(word: &str) -> String {
    let w: String = word
        .chars()
        .map(|c| match c {
            'á' | 'à' | 'â' | 'ä' | 'ã' | 'å' | 'ā' => 'a',
            'é' | 'è' | 'ê' | 'ë' | 'ē' => 'e',
            'í' | 'ì' | 'î' | 'ï' | 'ī' => 'i',
            'ó' | 'ò' | 'ô' | 'ö' | 'õ' | 'ø' | 'ō' => 'o',
            'ú' | 'ù' | 'û' | 'ü' | 'ū' => 'u',
            'ñ' => 'n',
            'ç' | 'š' | 'ş' => 's',
            'ž' => 'z',
            'ł' => 'l',
            c => c,
        })
        .filter(char::is_ascii_lowercase)
        .collect();
    // a last e is silent after a consonant, when there is another vowel
    let w = match w.strip_suffix('e') {
        Some(s)
            if s.len() > 2
                && !s.ends_with(['a', 'e', 'i', 'o', 'u'])
                && s.contains(['a', 'e', 'i', 'o', 'u']) =>
        {
            s
        }
        _ => w.as_str(),
    };
    let mut parts: Vec<&str> = Vec::new();
    let mut i = 0;
    while i < w.len() {
        let rest = &w[i..];
        let next_vowel = rest[1..].starts_with(['a', 'e', 'i', 'o', 'u']);
        if rest.starts_with('y') && next_vowel {
            parts.push("j");
            i += 1;
            continue;
        }
        let (l, s) = LETTERS
            .iter()
            .find(|(l, _)| rest.starts_with(l))
            .copied()
            .unwrap_or(("?", ""));
        i += l.len();
        // a doubled consonant is one
        if l.len() == 1 && !"aeiou".contains(l) && w[i..].starts_with(l) {
            i += 1;
        }
        let first = parts.iter().all(|p| !p.contains(|c| VOWELS.contains(c)));
        parts.push(match (l, i == w.len(), first) {
            ("a", true, false) => "ə",
            // a first a before a long vowel is weak: Adeel, Karim
            ("a", false, true) if later_long(&w[i..]) => "ə",
            ("i", true, _) => "i",
            _ => s,
        });
    }
    // the stress goes before the first long vowel, or the first vowel there is
    let has = |p: &str, set: &str| p.chars().any(|c| set.contains(c));
    let at = parts
        .iter()
        .position(|p| has(p, LONG_VOWELS))
        .or_else(|| parts.iter().position(|p| has(p, VOWELS)));
    let mut out = String::new();
    for (i, p) in parts.iter().enumerate() {
        if Some(i) == at {
            out.push('ˈ');
        }
        out.push_str(p);
    }
    out
}

fn later_long(rest: &str) -> bool {
    ["aa", "ee", "oo", "ai", "ay", "ei", "ea", "ie", "oa", "ou"]
        .iter()
        .any(|v| rest.contains(v))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_in_words() {
        for (n, words) in [
            ("0", "zero"),
            ("21", "twenty one"),
            ("1,250", "one thousand two hundred fifty"),
            ("3.14", "three point one four"),
            ("2026", "twenty twenty six"),
            ("1905", "nineteen oh five"),
            ("2004", "two thousand four"),
            ("10:30", "ten thirty"),
            ("9:05", "nine oh five"),
            ("0412", "zero four one two"),
            ("2,000,000", "two million"),
        ] {
            assert_eq!(number(n), words, "{n}");
        }
        assert_eq!(ordinal("twenty one"), "twenty first");
        assert_eq!(ordinal("thirty"), "thirtieth");
    }

    #[test]
    fn a_line_as_sounds() {
        let known = "a\nb\nd\ni\nl\nz\nm\nt\nə\nɐ\nˈ\n .\n.\n \nO\nw\nʌ\nn\ns\nk\n, 3\n";
        let d = Dictionary::of("at ˈ a t\nten t ˈ a n\nb b ˈ i\nc s ˈ i\n", known);
        assert_eq!(sounds("At 10. BBC", &d), ["ˈat tˈan.", "bˈi bˈi sˈi"]);
        // a name that isn't in the dictionary
        assert_eq!(spelt("adeel"), "ədˈil");
        assert_eq!(d.word("Adeel's"), "ədˈilz");
        assert!(sounds("... !", &d).is_empty());
        assert_eq!(pieces("v2.0, a.b").len(), 8);
    }

    #[test]
    fn voices_have_their_own_numbers() {
        let mut n: Vec<(i32, &str)> = VOICES
            .iter()
            .map(|v| (v.number, if v.number < 0 { v.id } else { "" }))
            .collect();
        n.sort_unstable();
        n.dedup();
        assert_eq!(n.len(), VOICES.len());
        assert_eq!(Voice::of("").map(|v| v.name()), Some("Heart".into()));
        assert!(Voice::of("nobody").is_none());
    }

    #[test]
    fn a_faster_voice_keeps_its_pitch() {
        // 200 Hz for two seconds
        let x: Vec<f32> = (0..RATE * 2)
            .map(|i| (i as f32 / RATE as f32 * 200.0 * std::f32::consts::TAU).sin())
            .collect();
        for speed in [0.5f32, 1.5, 2.0] {
            let y = paced(&x, speed);
            assert_eq!(y.len(), (x.len() as f32 / speed) as usize);
            let middle = &y[2400..y.len() - 2400];
            let turns = middle
                .windows(2)
                .filter(|w| w[0] < 0.0 && w[1] >= 0.0)
                .count();
            let hz = turns as f32 * RATE as f32 / middle.len() as f32;
            assert!((hz - 200.0).abs() < 4.0, "{speed}: {hz}");
            assert!(middle.iter().all(|v| v.abs() < 1.1));
        }
        assert_eq!(paced(&x, 1.0), x);
    }

    /// With `FUSION_SPEECH_DIR` (a cache folder that holds both speech models): what Kokoro says, Parakeet hears.
    #[test]
    fn what_is_said_is_heard() {
        let Some(dir) = std::env::var_os("FUSION_SPEECH_DIR") else {
            return;
        };
        let dir = PathBuf::from(dir);
        for (voice, text, words) in [
            (
                "af_heart",
                "Good morning. The meeting with Maria is at 10:30 on 3 March 2026, and it costs $125.",
                ["meeting", "march", "125"],
            ),
            (
                "bm_george",
                "Bring the blue folder to the kitchen table, please.",
                ["blue", "kitchen", "table"],
            ),
            (
                "alba",
                "The train to the city leaves at nine. Bring your umbrella, it may rain.",
                ["train", "city", "umbrella"],
            ),
            (
                "freya",
                "The bus leaves at 10:45 from platform 3, and dinner costs $25. Bring a lamp, please.",
                ["platform", "dinner", "lamp"],
            ),
            (
                "claire",
                "Two boats crossed the lake before breakfast, and nobody saw them.",
                ["boats", "lake", "breakfast"],
            ),
            (
                "lukas",
                "Two boats crossed the lake before breakfast, and nobody saw them.",
                ["boats", "lake", "breakfast"],
            ),
            (
                "sofia",
                "Two boats crossed the lake before breakfast, and nobody saw them.",
                ["boats", "lake", "breakfast"],
            ),
            (
                "lucas",
                "Two boats crossed the lake before breakfast, and nobody saw them.",
                ["boats", "lake", "breakfast"],
            ),
            (
                "estelle",
                "Bonjour, le train pour la ville part à neuf heures. Prenez votre parapluie.",
                ["train", "ville", "parapluie"],
            ),
            (
                "juergen",
                "Guten Morgen, der Zug in die Stadt fährt um neun Uhr. Nehmen Sie einen Regenschirm mit.",
                ["zug", "stadt", "regenschirm"],
            ),
            (
                "lola",
                "Buenos días, el tren a la ciudad sale a las nueve. ¿Tiene usted un paraguas?",
                ["tren", "ciudad", "paraguas"],
            ),
            (
                "giovanni",
                "Buongiorno, il treno per la città parte alle nove. Porti con sé un ombrello.",
                ["treno", "città", "ombrello"],
            ),
            (
                "rafael",
                "Bom dia, o trem para a cidade sai às nove horas. Leve um guarda-chuva.",
                ["trem", "cidade", "chuva"],
            ),
            (
                "daan",
                "Goedemorgen, de trein naar de stad vertrekt om negen uur. Neem een paraplu mee.",
                ["trein", "stad", "paraplu"],
            ),
        ] {
            let v = Voice::of(voice).unwrap();
            let started = std::time::Instant::now();
            let x = speak(&dir, text, v, 1.0, &|| false).unwrap();
            let seconds = x.len() as f64 / f64::from(RATE);
            let made = started.elapsed();
            // 24 kHz to 16 kHz, plainly
            let y: Vec<f32> = (0..x.len() * 2 / 3)
                .map(|i| {
                    let at = i as f32 * 1.5;
                    let j = at as usize;
                    let f = at - j as f32;
                    x[j] * (1.0 - f) + x.get(j + 1).copied().unwrap_or(0.0) * f
                })
                .collect();
            let started = std::time::Instant::now();
            let heard = crate::parakeet::hear(&dir, &[&y]).unwrap();
            println!(
                "{voice}: {seconds:.1} s made in {made:?}, heard in {:?}: {:?}",
                started.elapsed(),
                heard[0]
            );
            if let Some(out) = std::env::var_os("FUSION_SPEECH_OUT") {
                let b: Vec<u8> = x.iter().flat_map(|s| s.to_le_bytes()).collect();
                std::fs::write(Path::new(&out).join(voice), b).unwrap();
            }
            let low = heard[0].text.to_lowercase();
            let marks = |w: &str| w.to_lowercase().replace(|c: char| !c.is_alphanumeric(), "");
            for w in words {
                assert!(low.contains(w), "{w}: {low}");
                // and it's said when `timed` says it is, near enough to follow along
                let c: Vec<char> = text.chars().collect();
                let ours = timed::words(text, &x, RATE)
                    .into_iter()
                    .find(|t| marks(&c[t.from..t.to].iter().collect::<String>()) == w);
                let theirs = heard[0].words.iter().find(|(_, h)| marks(h) == w);
                if let (Some(a), Some((b, _))) = (ours, theirs) {
                    println!("  {w}: {:.2} and {b:.2}", a.start);
                    assert!((a.start - b).abs() < 0.7, "{w}: {} and {b}", a.start);
                }
            }
        }
    }

    /// With `FUSION_SPEECH_DIR` and `FUSION_SPEECH_OUT` (a folder): Hindi and Japanese, which no model here hears, as
    /// recordings to listen to (samples as 32-bit floats).
    #[test]
    fn hindi_and_japanese_are_said() {
        let (Some(dir), Some(out)) = (
            std::env::var_os("FUSION_SPEECH_DIR"),
            std::env::var_os("FUSION_SPEECH_OUT"),
        ) else {
            return;
        };
        for (voice, text) in [
            (
                "hf_alpha",
                "नमस्ते, मेरा नाम आलिया है। आज मौसम बहुत अच्छा है और हम बाज़ार जा रहे हैं।",
            ),
            (
                "hm_omega",
                "यह बैठक 26 दिसंबर 2026 को सुबह 10:30 बजे दिल्ली में शुरू होगी।",
            ),
            (
                "jf_alpha",
                "こんにちは。今日は東京で会議があります。九時に駅で会いましょう。",
            ),
            (
                "jm_kumo",
                "この本は1,300円です。日本語の音声は、このコンピューターで作られました。",
            ),
        ] {
            let v = Voice::of(voice).unwrap();
            let x = speak(Path::new(&dir), text, v, 1.0, &|| false).unwrap();
            assert!(x.len() > RATE as usize * 2);
            let b: Vec<u8> = x.iter().flat_map(|s| s.to_le_bytes()).collect();
            std::fs::write(Path::new(&out).join(voice), b).unwrap();
        }
    }
}
