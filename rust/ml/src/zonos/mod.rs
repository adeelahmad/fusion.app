//! Punjabi and Urdu read aloud, and any text in the person's own voice, by ZONOS3-Mini (Zyphra, Apache-2.0; ADR-181).
//!
//! The model (663 MB) and the part that makes its sound (452 MB) are downloaded once and checked; what hears a voice
//! (45 MB) only when someone gives Fusion theirs. The two voices here, Ananya and Arjun, are Zyphra's own (the same
//! licence): 192 numbers each, beside this file. `rust/candle-models/src/zonos` runs it.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock, PoisonError};

use fusion_candle::fetch::{HubFile, hub_file};
use fusion_candle::zonos::{self, Listener, Sound, Talker};

use crate::speech::RATE;
use crate::{MlError, Result};

pub const MODEL_NAME: &str = "zonos3-mini";

const REPO: &str = "Zyphra/ZONOS3-Mini";
const REVISION: &str = "8843977b1f3340c2bd8d7082692809ad5189e33c";
const TALKER: HubFile = HubFile {
    repo: REPO,
    revision: REVISION,
    path: "gguf/backbone-ptq.gguf",
    size: 663_150_624,
    sha256: "66fceb6d73a8c30bde80249e4112bb308380ab7f3384fa11c8e4048115e4ceec",
};
const SOUND: HubFile = HubFile {
    repo: REPO,
    revision: REVISION,
    path: "gguf/zac-keep2.gguf",
    size: 452_325_440,
    sha256: "834e5b70b88294afc3c702a478487e0664dcc6b574c16fc6167d72444aabeafd",
};
const LISTENER: HubFile = HubFile {
    repo: REPO,
    revision: REVISION,
    path: "gguf/spk-encoder.gguf",
    size: 45_385_728,
    sha256: "9539f340b70be246005403b9c254732e180e85e0b3c57fb1973f0d6bc6c59bdc",
};
/// The numbers of one voice.
pub const VOICE: usize = zonos::VOICE;
/// The longest a sentence may be, in letters: it reads a longer one in parts.
const LONGEST: usize = 220;

/// Texts of this many words or fewer are said with a sentence after them ([`few`]), tried this often.
const FEW: usize = 3;
const FEW_TAKES: usize = 3;
/// The hundredths of a second of silence that end a sentence: a stop inside a word is shorter.
const PAUSE: usize = 14;

static OWN: OnceLock<fn() -> Option<Vec<f32>>> = OnceLock::new();

/// Where the person's own voice comes from, if they gave Fusion one.
pub fn set_own(from: fn() -> Option<Vec<f32>>) {
    let _ = OWN.set(from);
}

/// The person's own voice.
pub fn own() -> Option<Vec<f32>> {
    OWN.get().and_then(|f| f()).filter(|v| v.len() == VOICE)
}

fn numbers(bytes: &[u8]) -> Vec<f32> {
    bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|b| f32::from_le_bytes(*b))
        .collect()
}

fn voice(id: &str) -> Result<Vec<f32>> {
    match id.split_once('_').map_or(id, |(_, name)| name) {
        "ananya" => Ok(numbers(include_bytes!("ananya.voice"))),
        "arjun" => Ok(numbers(include_bytes!("arjun.voice"))),
        crate::speech::OWN => own().ok_or_else(|| {
            MlError(
                "Fusion doesn't have your voice yet: record it in Settings › Languages and speech › My voice"
                    .into(),
            )
        }),
        _ => Err(MlError(format!("there's no voice called {id}"))),
    }
}

fn failed(e: fusion_candle::Error) -> MlError {
    MlError(e.to_string())
}

fn file(cache: &Path, f: &HubFile) -> Result<PathBuf> {
    hub_file(cache, f, &|l| eprintln!("{l}")).map_err(failed)
}

/// Whether reading aloud can start without a download.
pub fn is_here(cache: &Path) -> bool {
    [TALKER, SOUND].iter().all(|f| {
        f.local_path(cache)
            .metadata()
            .is_ok_and(|m| m.len() == f.size)
    })
}

/// The model, downloaded if it isn't here; `log` hears how far it is.
pub fn fetch(cache: &Path, log: &dyn Fn(&str)) -> Result<PathBuf> {
    hub_file(cache, &SOUND, log).map_err(failed)?;
    hub_file(cache, &TALKER, log).map_err(failed)
}

/// The voice in a recording of one person, 16,000 samples a second.
pub fn listen(cache: &Path, samples: &[&[f32]]) -> Result<Vec<Vec<f32>>> {
    let l = Listener::load(&file(cache, &LISTENER)?).map_err(failed)?;
    samples.iter().map(|s| l.voice(s).map_err(failed)).collect()
}

struct Loaded {
    talker: Talker,
    sound: Sound,
}

type Kept = Option<(Loaded, fusion_memory::Resident)>;

fn kept() -> &'static Mutex<Kept> {
    static K: OnceLock<Mutex<Kept>> = OnceLock::new();
    K.get_or_init(Mutex::default)
}

/// `text` read aloud by the voice `id`: samples at [`RATE`]. `stop` is asked all the way through.
pub(crate) fn speak(
    cache: &Path,
    text: &str,
    id: &str,
    stop: &dyn Fn() -> bool,
) -> Result<Vec<f32>> {
    let voice = voice(id)?;
    let here = kept()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .is_some();
    let lease = if here {
        None
    } else {
        // (before room is asked for: a download can take a while)
        file(cache, &SOUND)?;
        file(cache, &TALKER)?;
        Some(
            fusion_memory::admit(
                "the voice model",
                1700 * fusion_memory::MIB,
                std::time::Duration::from_secs(15 * 60),
            )
            .map_err(|e| MlError(e.to_string()))?,
        )
    };
    let mut k = kept().lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(lease) = lease.filter(|_| k.is_none()) {
        let l = Loaded {
            talker: Talker::load(&file(cache, &TALKER)?).map_err(failed)?,
            sound: Sound::load(&file(cache, &SOUND)?).map_err(failed)?,
        };
        let room = lease.keep(|| kept().try_lock().is_ok_and(|mut k| k.take().is_some()));
        *k = Some((l, room));
    }
    let (l, room) = k
        .as_mut()
        .ok_or_else(|| MlError("the voice model was let go of: try again".into()))?;
    room.touch();
    let mut out = Vec::new();
    for line in text.lines() {
        for s in sentences(&said(line)) {
            if stop() {
                return Ok(out);
            }
            // (the same text sounds the same each time)
            let mut chance = chances(&s);
            let mut take = |text: &str| -> Result<Vec<f32>> {
                let rows = l
                    .talker
                    .say(text, &voice, &mut chance, stop)
                    .map_err(failed)?;
                let sound = l.sound.play(&rows).map_err(failed)?;
                Ok(zonos::resample(&sound, zonos::RATE, RATE as usize))
            };
            let sound = if s.split_whitespace().count() > FEW {
                take(&s)?
            } else {
                few(&s, &mut take)?
            };
            if stop() {
                return Ok(out);
            }
            out.extend(quiet_ends(&sound));
            out.extend(std::iter::repeat_n(0.0, RATE as usize / 5));
        }
    }
    Ok(out)
}

/// A few words alone run on into words that aren't there: the model learnt from sentences. So they're said with a
/// sentence after them, and the sound is cut at the silence between the two.
fn few(text: &str, take: &mut dyn FnMut(&str) -> Result<Vec<f32>>) -> Result<Vec<f32>> {
    let after = match letters(text) {
        "pa" => "ਛੋਟੇ ਪੰਛੀ ਸ਼ਾਂਤ ਨਦੀ ਉੱਤੋਂ ਉੱਡ ਗਏ।",
        "ur" => "چھوٹے پرندے پرسکون دریا کے اوپر سے اڑ گئے۔",
        "hi" => "छोटी चिड़ियाँ शांत नदी के ऊपर से उड़ गईं।",
        _ => "Seven birds flew over the quiet river.",
    };
    let mark = match letters(text) {
        "pa" | "hi" => '।',
        "ur" => '۔',
        _ => '.',
    };
    let text = text.trim_end_matches(|c: char| {
        !c.is_alphanumeric() && !is_sign(c) && c != '؟' && c != '?' && c != '!'
    });
    let whole = if text.ends_with(['؟', '?', '!']) {
        format!("{text} {after}")
    } else {
        format!("{text}{mark} {after}")
    };
    // the most seconds these letters can take
    let most = 0.6 + 0.13 * text.chars().count() as f32;
    let mut best = (0, Vec::new());
    for _ in 0..FEW_TAKES {
        let mut sound = take(&whole)?;
        if sound.is_empty() {
            return Ok(sound);
        }
        let (cut, long) = first_silence(&sound, most);
        if long > best.0 {
            sound.truncate(cut);
            best = (long, sound);
        }
        if long >= PAUSE {
            break;
        }
    }
    if best.0 > 0 {
        return Ok(best.1);
    }
    let mut alone = take(text)?;
    alone.truncate(((most + 0.5) * RATE as f32) as usize);
    Ok(alone)
}

/// A vowel sign or a nasal mark of an Indic script: part of a word, though no letter.
fn is_sign(c: char) -> bool {
    matches!(c, '\u{0900}'..='\u{0903}' | '\u{093a}'..='\u{094f}' | '\u{0a01}'..='\u{0a03}' | '\u{0a3c}'..='\u{0a51}' | '\u{0a70}' | '\u{0a71}')
}

/// The first silence as long as a pause between sentences after something said, else the longest there is, within
/// `most` seconds of its start: where to cut, and how many hundredths of a second it is.
fn first_silence(x: &[f32], most: f32) -> (usize, usize) {
    let block = RATE as usize / 100;
    let loud: Vec<bool> = x
        .chunks(block)
        .map(|b| (b.iter().map(|v| v * v).sum::<f32>() / b.len() as f32).sqrt() > 0.008)
        .collect();
    let Some(start) = loud.iter().position(|l| *l) else {
        return (0, 0);
    };
    let end = (start + (most * 100.0) as usize).min(loud.len());
    let mut best = (0, 0);
    let mut i = start + 15;
    while i < end {
        let long = loud[i..].iter().take_while(|l| !**l).count();
        if long > best.1 {
            best = ((i + long / 2) * block, long);
            if long >= PAUSE {
                break;
            }
        }
        i += long + 1;
    }
    best
}

/// Numbers from 0 up to 1 that depend on the text alone.
fn chances(text: &str) -> impl FnMut() -> f32 {
    let mut x = text.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    });
    move || {
        x = x.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = x;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ (z >> 31)) >> 40) as f32 / (1u64 << 24) as f32
    }
}

/// `x` without the silence before and after what's said, but for a moment of it.
fn quiet_ends(x: &[f32]) -> &[f32] {
    let block = RATE as usize / 100;
    let loud = |b: &[f32]| b.iter().any(|v| v.abs() > 0.01);
    let Some(first) = x.chunks(block).position(loud) else {
        return &[];
    };
    let last = x.chunks(block).rposition(loud).unwrap_or(first);
    &x[first.saturating_sub(4) * block..((last + 9) * block).min(x.len())]
}

/// The language whose number words a line's letters want.
fn letters(line: &str) -> &'static str {
    let count = |r: std::ops::RangeInclusive<char>| line.chars().filter(|c| r.contains(c)).count();
    [
        ("pa", count('\u{0a00}'..='\u{0a7f}')),
        ("ur", count('\u{0600}'..='\u{06ff}')),
        ("hi", count('\u{0900}'..='\u{097f}')),
    ]
    .into_iter()
    .filter(|(_, n)| *n > 0)
    .max_by_key(|(_, n)| *n)
    .map_or("en", |(l, _)| l)
}

/// A line with its numbers, times, dates and amounts as words: the model reads letters only.
fn said(line: &str) -> String {
    if line
        .chars()
        .any(|c| c.is_numeric() || matches!(c, '%' | '₹' | '$' | '€' | '£' | '@' | '&' | '+' | '='))
    {
        zyphra_textnorm::normalize(line, letters(line))
    } else {
        line.to_string()
    }
}

/// A line as the parts it's read in: whole sentences together up to [`LONGEST`], a longer one cut at its clauses.
fn sentences(line: &str) -> Vec<String> {
    const ENDS: [char; 7] = ['.', '!', '?', '…', '۔', '؟', '।'];
    const CLAUSES: [char; 7] = [',', ';', ':', '،', '؛', '–', '—'];
    let long = |a: &str, b: &str| a.chars().count() + 1 + b.chars().count() > LONGEST;
    let words: Vec<&str> = line.split_whitespace().collect();
    let mut parts: Vec<String> = Vec::new();
    for s in words.split_inclusive(|w| w.ends_with(ENDS)) {
        let whole = s.join(" ");
        if whole.chars().count() <= LONGEST {
            parts.push(whole);
            continue;
        }
        for c in s.split_inclusive(|w| w.ends_with(CLAUSES)) {
            let mut now = String::new();
            for w in c {
                if !now.is_empty() && long(&now, w) {
                    parts.push(std::mem::take(&mut now));
                }
                if !now.is_empty() {
                    now.push(' ');
                }
                now.push_str(w);
            }
            parts.push(now);
        }
    }
    let mut out: Vec<String> = Vec::new();
    for p in parts
        .into_iter()
        .filter(|p| p.chars().any(char::is_alphanumeric))
    {
        match out.last_mut() {
            Some(last) if !long(last, &p) => {
                last.push(' ');
                last.push_str(&p);
            }
            _ => out.push(p),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_said_in_the_language_of_the_letters() {
        assert_eq!(said("قیمت ۱۲۵ روپے"), "قیمت ایک سو پچیس روپے");
        assert!(said("ਕੀਮਤ 25 ਰੁਪਏ").contains("ਪੱਚੀ"));
        assert_eq!(said("کتاب میز پر ہے"), "کتاب میز پر ہے");
        assert_eq!(letters("aaj 25 log aaye"), "en");
    }

    #[test]
    fn a_long_line_is_read_in_parts() {
        assert_eq!(
            sentences("کتاب میز پر ہے۔ دروازہ کھلا ہے؟"),
            ["کتاب میز پر ہے۔ دروازہ کھلا ہے؟"]
        );
        let long = "ਪਾਣੀ ਜੀਵਨ ਲਈ ਬਹੁਤ ਜ਼ਰੂਰੀ ਹੈ, ".repeat(20);
        let parts = sentences(&long);
        assert!(parts.len() > 1);
        assert!(parts.iter().all(|p| p.chars().count() <= LONGEST));
        assert_eq!(parts.join(" "), long.trim());
        assert!(sentences(" ... ۔").is_empty());
    }

    #[test]
    fn the_voices_are_here_and_the_same_text_sounds_the_same() {
        for v in ["pa_ananya", "ur_ananya", "pa_arjun", "ur_arjun"] {
            let n = voice(v).unwrap();
            assert_eq!(n.len(), VOICE);
            let size = n.iter().map(|v| v * v).sum::<f32>().sqrt();
            assert!((3.0..5.0).contains(&size), "{v}: {size}");
        }
        assert!(voice("nobody").is_err());
        let (mut a, mut b) = (chances("ਕ"), chances("ਕ"));
        assert!((0..100).all(|_| {
            let x = a();
            x == b() && (0.0..1.0).contains(&x)
        }));
    }

    #[test]
    fn a_short_text_is_cut_where_the_sentence_after_it_starts() {
        let mut x = vec![0.0; 48_000];
        x[4_800..14_400].fill(0.2);
        x[21_600..].fill(0.2);
        let (cut, long) = first_silence(&x, 1.0);
        assert!((14_400..21_600).contains(&cut), "{cut}");
        assert_eq!(long, 30);
        assert_eq!(first_silence(&x, 0.3), (0, 0));
        let mut asked = Vec::new();
        let y = few("شکریہ۔", &mut |t| {
            asked.push(t.to_string());
            Ok(x.clone())
        })
        .unwrap();
        assert_eq!(y.len(), cut);
        assert!(asked.len() == 1 && asked[0].starts_with("شکریہ۔ چھوٹے"));
    }

    #[test]
    fn silence_around_speech_goes() {
        let mut x = vec![0.0; 24_000];
        x[12_000..13_200].fill(0.5);
        let y = quiet_ends(&x);
        assert!(y.len() < 5_000 && y.iter().filter(|v| **v > 0.4).count() == 1_200);
        assert!(quiet_ends(&[0.0; 5_000]).is_empty());
    }

    /// Not a check: what it says, to listen to. `FUSION_SPEECH_DIR` has the model, `FUSION_SPEECH_OUT` gets a file of
    /// 32-bit samples for each line of its `lines.tsv` (name, voice, text).
    #[test]
    fn punjabi_and_urdu_are_said() {
        let (Some(dir), Some(out)) = (
            std::env::var_os("FUSION_SPEECH_DIR"),
            std::env::var_os("FUSION_SPEECH_OUT"),
        ) else {
            return;
        };
        let out = Path::new(&out);
        let lines = std::fs::read_to_string(out.join("lines.tsv")).unwrap_or_default();
        for line in lines.lines() {
            let mut parts = line.splitn(3, '\t');
            let (Some(name), Some(id), Some(text)) = (parts.next(), parts.next(), parts.next())
            else {
                continue;
            };
            let v = crate::speech::Voice::of(id).unwrap();
            let from = std::time::Instant::now();
            let x = crate::speech::speak(Path::new(&dir), text, v, 1.0, &|| false).unwrap();
            println!(
                "{name}: {:.1} s in {:.1}",
                x.len() as f32 / RATE as f32,
                from.elapsed().as_secs_f32()
            );
            let b: Vec<u8> = x.iter().flat_map(|s| s.to_le_bytes()).collect();
            std::fs::write(out.join(format!("{name}.raw")), b).unwrap();
        }
    }
}
