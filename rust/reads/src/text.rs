//! pytts/text.py: the language probe, transcript cleanup, whisper.cpp's output, translation chunks,
//! subtitles, dialog and the JSON transcript.

use std::collections::HashSet;
use std::sync::LazyLock;

use fusion_config::{PyError, Result};
use pycompat::{Dict, JsonOpts, Py, is_alnum, is_alpha, re, split_words, splitlines, strip};

/// `(start s, end s)` on the original media's clock, and the text.
pub type Seg = (Option<f64>, Option<f64>, String);

fn set(words: &'static str) -> HashSet<&'static str> {
    words.split_whitespace().collect()
}

// Tokens common to both languages (to, the, is, us, main, par) are deliberately left out.
pub static ROMAN_URDU_WORDS: LazyLock<HashSet<&'static str>> = LazyLock::new(|| {
    set("hai hain hun hoon tha thi thay rahe raha rahi ka ki ke ko se mein me kya kyun kyu kaise kahan kab kaun
woh wo yeh ye toh tum aap hum mera meri mere tera teri tere uska uski unka unki jo ab phir bhi nahi nahin nai kar karo
karna kiya kiye karte karta karti kare liye lekin magar acha accha achha theek thik bas bahut bohat bohot sab kuch koi
apna apni apne sath saath baat matlab chalo haan han ji bhai yaar abhi waqt din raat log logon ne wala wali wale gaya
gayi gaye aya ayi aaya aayi dekho suno bolo hota hoti hote sakta sakti sakte chahiye bilkul shukriya mujhe mujhko tumhe
tumhari tumhara aapko aapki aapka humko hamara hamari humara humari usne unhone maine tumne aapne kuchh zyada kam thoda
thodi sirf hamesha kabhi kyunki agar warna dobara pehle baad andar bahar upar neeche yahan wahan idhar udhar aaj kal
subah shaam baje ghar paisa paise kaam")
});
pub static ENGLISH_WORDS: LazyLock<HashSet<&'static str>> = LazyLock::new(|| {
    set("the and are was were of that it for with on this be have has not you we they he she but so if at by
from or as what which will would can do does did going just like yeah okay about there their them your our its into than
then because when where who how also been being am an any all some more very really think know want need get got")
});
pub const ENGLISH_SHARE_MAX: f64 = 0.20;
pub const ROMAN_URDU_SHARE_MIN: f64 = 0.65;
pub const PROBE_MIN_HITS: usize = 15;

/// `re.findall(r"[a-z]+", text)`.
fn ascii_words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !c.is_ascii_lowercase())
        .filter(|w| !w.is_empty())
}

fn counts(text: &str) -> (usize, usize) {
    let (mut ur, mut en) = (0, 0);
    for w in ascii_words(text) {
        ur += usize::from(ROMAN_URDU_WORDS.contains(w));
        en += usize::from(ENGLISH_WORDS.contains(w));
    }
    (ur, en)
}

/// `(label, roman_urdu_share, hits)`; label is english, roman-urdu, mixed or unknown.
pub fn language_probe(texts: &[String]) -> (&'static str, f64, usize) {
    let (ur, en) = counts(&texts.join(" ").to_lowercase());
    let hits = ur + en;
    if hits < PROBE_MIN_HITS {
        return ("unknown", 0.0, hits);
    }
    let share = ur as f64 / hits as f64;
    if share <= ENGLISH_SHARE_MAX {
        return ("english", share, hits);
    }
    (
        if share >= ROMAN_URDU_SHARE_MIN {
            "roman-urdu"
        } else {
            "mixed"
        },
        share,
        hits,
    )
}

/// Per-line language tag (short lines are often undecidable: None).
pub fn segment_language(text: &str) -> Option<&'static str> {
    let (ur, en) = counts(&text.to_lowercase());
    if ur + en < 2 {
        return None;
    }
    let share = ur as f64 / (ur + en) as f64;
    Some(if share <= 0.25 {
        "english"
    } else if share >= 0.6 {
        "roman-urdu"
    } else {
        "mixed"
    })
}

// Whole-line Whisper artefacts on silence/noise.
pub static HALLUCINATIONS: LazyLock<HashSet<&'static str>> = LazyLock::new(|| {
    [
        "thank you",
        "thanks for watching",
        "subscribe",
        "please subscribe",
        "like and subscribe",
        "bye",
        "you",
        "सब्सक्राइब",
        "thank you for watching",
        "see you in the next video",
        "thanks",
        "thank you very much",
        "music",
        "",
        // the ends of films and their subtitles in other languages, over a train, waves or an empty room
        "wszelkie prawa zastrzeżone",
        "wszystkie prawa zastrzeżone",
        "napisy stworzone przez społeczność amaraorg",
        "soustitres réalisés par la communauté damaraorg",
        "untertitel der amaraorgcommunity",
        "subtítulos realizados por la comunidad de amaraorg",
        "legendas pela comunidade amaraorg",
        "sottotitoli creati dalla comunità amaraorg",
        "субтитры сделал dimatorzok",
        "продолжение следует",
        "спасибо за просмотр",
        "ご視聴ありがとうございました",
        "谢谢观看",
        "謝謝觀看",
        "시청해주셔서 감사합니다",
    ]
    .into_iter()
    .collect()
});
pub const REPEAT_KEEP: usize = 2;
pub const REPEAT_MIN: usize = 3;
pub const MAX_NGRAM: usize = 6;
/// A line of 4+ words already among the last 4 kept is a decoder loop.
pub const LOOP_WINDOW: usize = 4;
pub const LOOP_MIN_WORDS: usize = 4;

fn punct() -> &'static re::Re {
    pycompat::re!("[!-/:-@\\[-`{-~¡-¿،؛؟۔।\u{2000}-\u{206f}]")
}

/// Non-speech annotations Whisper writes into the text. whisper.cpp emits [BLANK_AUDIO] on silence.
fn annotation() -> &'static re::Re {
    pycompat::re!(
        concat!(
            r"\[[^\]]*\]",
            r"|[♪♫🎵🎶][^♪♫🎵🎶]*[♪♫🎵🎶]|[♪♫🎵🎶]",
            r"|\([^()]*\b(?:music|applause|laugh\w*|chuckl\w*|giggl\w*|sigh\w*|cough\w*|silence|inaudible|noise|cheer\w*|clap\w*|cry\w*|sob\w*|whisper\w*|blank_audio|static|beep\w*)\b[^()]*\)",
            r"|\*[^*]*\b(?:music|applause|laugh\w*|chuckl\w*|giggl\w*|sigh\w*|cough\w*|silence|inaudible|noise|cheer\w*|clap\w*|cry\w*|sob\w*|whisper\w*|blank_audio|static|beep\w*)\b[^*]*\*"
        ),
        re::IGNORECASE
    )
}

fn spaces2() -> &'static re::Re {
    pycompat::re!(r"\s{2,}")
}

pub fn normalise_key(text: &str) -> String {
    strip(&punct().sub_with(text, 0, |_| String::new())).to_lowercase()
}

pub fn strip_annotations(text: &str) -> String {
    let t = annotation().sub_with(text, 0, |_| " ".into());
    strip(&spaces2().sub_with(&t, 0, |_| " ".into())).to_string()
}

pub fn is_hallucination(text: &str) -> bool {
    let key = normalise_key(text);
    HALLUCINATIONS.contains(key.as_str()) || !key.chars().any(is_alnum)
}

/// Trim stuttered n-grams: 'nahi nahi nahi nahi nahi' -> 'nahi nahi'.
pub fn collapse_repeats(text: &str, keep: usize) -> String {
    let words = split_words(text);
    let key: Vec<String> = words.iter().map(|w| w.to_lowercase()).collect();
    let n = words.len();
    let mut out: Vec<&str> = Vec::new();
    let mut i = 0;
    while i < n {
        let mut matched = false;
        for size in 1..=MAX_NGRAM {
            if i + size > n {
                break;
            }
            let mut reps = 1;
            loop {
                let a = i + reps * size;
                let b = a + size;
                if b > n || key[a..b] != key[i..i + size] {
                    break;
                }
                reps += 1;
            }
            if reps >= REPEAT_MIN {
                out.extend_from_slice(&words[i..i + size * reps.min(keep)]);
                i += reps * size;
                matched = true;
                break;
            }
        }
        if !matched {
            out.push(words[i]);
            i += 1;
        }
    }
    out.join(" ")
}

pub fn punctuate(text: &str, language: &str) -> String {
    let t = pycompat::re!(r"\s+([,.!?;:])")
        .sub_with(text, 0, |m| m.group(1).unwrap_or_default().to_string());
    let t = pycompat::re!(r"([,.!?;:])\1+")
        .sub_with(&t, 0, |m| m.group(1).unwrap_or_default().to_string());
    let t = spaces2().sub_with(&t, 0, |_| " ".into());
    let mut t = strip(&strip(&t).replace("सब्सक्राइब", "")).to_string();
    if language == "english" {
        t = pycompat::re!(r"\bi\b").sub_with(&t, 0, |_| "I".into());
    }
    if let Some(first) = t.chars().next()
        && is_alpha(first)
    {
        t = first.to_uppercase().collect::<String>() + &t[first.len_utf8()..];
    }
    if t.chars().next_back().is_some_and(is_alnum) {
        t.push('.');
    }
    t
}

/// A line that's only a sound Whisper names between stars (*Gunshot*, *phone rings*): nobody said it, and over noise it's
/// a guess, often a wrong one. What a recording sounds like is a model's own job (`sound.classify`).
fn is_a_sound(text: &str) -> bool {
    text.strip_prefix('*')
        .and_then(|t| t.trim_end_matches(['.', '!', '?']).strip_suffix('*'))
        .is_some_and(|t| !t.trim_matches('*').is_empty() && !t.trim_matches('*').contains('*'))
}

/// Drop empty/hallucinated/annotation-only segments, consecutive duplicates and A-B-A-B loops of
/// longer lines (Whisper loops across segments); collapse stutters; tidy punctuation.
pub fn clean_segments(segs: &[Seg], language: &str) -> Vec<Seg> {
    let mut out = Vec::new();
    let mut recent: Vec<String> = Vec::new();
    for (start, end, raw) in segs {
        let text = strip_annotations(strip(raw));
        if text.is_empty() || is_hallucination(&text) || is_a_sound(&text) {
            continue;
        }
        let text = punctuate(&collapse_repeats(&text, REPEAT_KEEP), language);
        let key = normalise_key(&text);
        if recent.last() == Some(&key) {
            continue;
        }
        if split_words(&key).len() >= LOOP_MIN_WORDS
            && recent[recent.len().saturating_sub(LOOP_WINDOW)..].contains(&key)
        {
            continue;
        }
        out.push((*start, *end, text));
        recent.push(key);
    }
    out
}

/// `clean_segments` for untimed lines.
pub fn clean_lines(lines: &[String], language: &str) -> Vec<String> {
    let segs: Vec<Seg> = lines.iter().map(|l| (None, None, l.clone())).collect();
    clean_segments(&segs, language)
        .into_iter()
        .map(|(_, _, t)| t)
        .collect()
}

fn read_lossy(path: &str) -> std::result::Result<String, std::io::Error> {
    std::fs::read(path).map(|b| String::from_utf8_lossy(&b).into_owned())
}

/// Segments from whisper.cpp's -oj JSON (times in seconds of its input audio); falls back to the
/// -otxt lines (untimed) if the JSON is missing or unreadable.
pub fn read_whisper_output(base: &str) -> Result<Vec<Seg>> {
    let js = format!("{base}.json");
    if std::path::Path::new(&js).is_file() {
        match whisper_json(&js) {
            Ok(segs) => return Ok(segs),
            Err(e) => eprintln!(
                "unreadable whisper.cpp JSON ({e}); using the text output without timestamps"
            ),
        }
    }
    let txt = format!("{base}.txt"); // whisper.cpp appends .txt to -of
    if !std::path::Path::new(&txt).is_file() {
        return Err(PyError::new(
            "RuntimeError",
            "whisper.cpp produced no transcript",
        ));
    }
    let text = read_lossy(&txt).map_err(|e| fusion_config::path::os_error(&e, &txt))?;
    Ok(splitlines(&text)
        .into_iter()
        .filter(|l| !strip(l).is_empty())
        .map(|l| (None, None, strip(l).to_string()))
        .collect())
}

fn whisper_json(path: &str) -> std::result::Result<Vec<Seg>, String> {
    let text = read_lossy(path).map_err(|e| e.to_string())?;
    let doc = pycompat::json_loads_strict(&text, false)?;
    let Py::Dict(d) = &doc else {
        return Err("'transcription'".into());
    };
    let list = d.get_str("transcription").ok_or("'transcription'")?;
    let items = match list {
        Py::List(v) => v.clone(),
        Py::Dict(d) => d.iter().map(|(k, _)| k.clone()).collect(),
        Py::Str(s) => s.chars().map(|c| Py::Str(c.to_string())).collect(),
        other => return Err(format!("'{}' object is not iterable", other.type_name())),
    };
    let mut segs = Vec::new();
    for s in items {
        let Py::Dict(s) = s else {
            return Err(format!("'{}' object has no attribute 'get'", s.type_name()));
        };
        let raw = s.get_str("text").cloned().unwrap_or(Py::None);
        let text = if raw.truthy() {
            strip(&raw.to_str()).to_string()
        } else {
            String::new()
        };
        if text.is_empty() {
            continue;
        }
        let off = s.get_str("offsets").cloned().unwrap_or(Py::None);
        let off = if off.truthy() {
            off
        } else {
            Py::Dict(Dict::new())
        };
        let Py::Dict(off) = off else {
            return Err(format!("'{}' object is not subscriptable", off.type_name()));
        };
        let num = |k: &str| -> std::result::Result<f64, String> {
            match off.get_str(k) {
                None => Err(format!("'{k}'")),
                Some(Py::Int(i)) => Ok(pycompat::int_to_f64(i)),
                Some(Py::Float(f)) => Ok(*f),
                Some(Py::Bool(b)) => Ok(f64::from(u8::from(*b))),
                Some(Py::Str(t)) => pycompat::float_from_str(t),
                Some(other) => Err(format!(
                    "float() argument must be a string or a real number, not '{}'",
                    other.type_name()
                )),
            }
        };
        segs.push((Some(num("from")? / 1000.0), Some(num("to")? / 1000.0), text));
    }
    Ok(segs)
}

fn sentence_split() -> &'static re::Re {
    pycompat::re!(r"(?<=[.?!])\s+")
}
/// Keeps unpunctuated runs well inside the translator's length limits.
pub const MAX_WORDS_PER_CHUNK: usize = 40;

/// Sentences, with unpunctuated runs cut to MAX_WORDS_PER_CHUNK words.
pub fn chunks(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    for sentence in sentence_split().split_plain(strip(line)) {
        let words = split_words(&sentence);
        for part in words.chunks(MAX_WORDS_PER_CHUNK) {
            out.push(part.join(" "));
        }
    }
    out
}

pub const MIN_CUE_S: f64 = 0.3;

/// `int(x)` of a finite float, as hms needs it.
fn int_of(x: f64) -> i128 {
    // INFALLIBLE: callers pass times from the catalogue, which are finite
    x.trunc() as i128
}

pub fn hms(t: Option<f64>, ms: bool) -> String {
    let Some(t) = t else {
        return "--:--:--".into();
    };
    let t = if t > 0.0 { t } else { 0.0 };
    let (h, rem) = pycompat::float_divmod(t, 3600.0);
    let (m, s) = pycompat::float_divmod(rem, 60.0);
    if ms {
        format!("{:02}:{:02}:{:06.3}", int_of(h), int_of(m), s)
    } else {
        format!("{:02}:{:02}:{:02}", int_of(h), int_of(m), int_of(s))
    }
}

pub fn srt_stamp(t: f64) -> String {
    let ms = ((t * 1000.0).round_ties_even() as i128).max(0);
    let (h, ms) = (ms / 3_600_000, ms % 3_600_000);
    let (m, ms) = (ms / 60_000, ms % 60_000);
    let (s, ms) = (ms / 1000, ms % 1000);
    format!("{h:02}:{m:02}:{s:02},{ms:03}")
}

pub fn format_srt(cues: &[(String, String)]) -> String {
    cues.iter()
        .enumerate()
        .map(|(i, (timing, text))| format!("{}\n{timing}\n{text}\n", i + 1))
        .collect::<Vec<_>>()
        .join("\n")
}

/// SRT for the segments that have times ('' if none do).
pub fn to_srt(segs: &[Seg]) -> String {
    let timed: Vec<(f64, f64, &str)> = segs
        .iter()
        .filter_map(|(s, e, t)| Some(((*s)?, (*e)?, t.as_str())))
        .collect();
    let mut cues = Vec::new();
    for (i, &(start, end, text)) in timed.iter().enumerate() {
        let floor = start + MIN_CUE_S;
        let mut end = if floor > end { floor } else { end };
        if let Some(next) = timed.get(i + 1) {
            let m = if next.0 < end { next.0 } else { end };
            let least = start + 0.05;
            end = if least > m { least } else { m };
        }
        cues.push((
            format!("{} --> {}", srt_stamp(start), srt_stamp(end)),
            text.to_string(),
        ));
    }
    format_srt(&cues)
}

/// `(timing line, text)` per cue.
pub fn parse_srt(text: &str) -> Vec<(String, String)> {
    let mut cues = Vec::new();
    for block in pycompat::re!(r"\r?\n\s*\r?\n").split_plain(strip(text)) {
        let lines = splitlines(strip(&block));
        if let Some(i) = lines.iter().position(|l| l.contains("-->")) {
            let rest: Vec<&str> = lines[i + 1..]
                .iter()
                .map(|l| strip(l))
                .filter(|l| !l.is_empty())
                .collect();
            cues.push((strip(lines[i]).to_string(), rest.join(" ")));
        }
    }
    cues
}

pub fn srt_seconds(timing: &str) -> (Option<f64>, Option<f64>) {
    let Some(m) =
        pycompat::re!(r"\s*(\d+):(\d+):(\d+)[,.](\d+)\s*-->\s*(\d+):(\d+):(\d+)[,.](\d+)")
            .match_start(timing)
    else {
        return (None, None);
    };
    let g: Vec<f64> = (1..=8)
        .map(|i| {
            pycompat::int_from_str(m.group(i).unwrap_or("0"))
                .map(|n| pycompat::int_to_f64(&n))
                .unwrap_or(0.0)
        })
        .collect();
    (
        Some(g[0] * 3600.0 + g[1] * 60.0 + g[2] + g[3] / 1000.0),
        Some(g[4] * 3600.0 + g[5] * 60.0 + g[6] + g[7] / 1000.0),
    )
}

/// '[00:01:23] S1: text' per line; consecutive lines of one speaker stay separate (they're timed).
pub fn to_dialog(
    segs: &[Seg],
    speakers: &[Option<String>],
    names: Option<&std::collections::HashMap<String, String>>,
) -> String {
    let mut lines = Vec::new();
    for ((start, _, text), spk) in segs.iter().zip(speakers) {
        let key = spk.clone().unwrap_or_default();
        let fallback = spk.clone().unwrap_or_else(|| "?".into());
        let who = names.and_then(|n| n.get(&key)).cloned().unwrap_or(fallback);
        lines.push(format!("[{}] {who}: {text}", hms(*start, false)));
    }
    if lines.is_empty() {
        String::new()
    } else {
        lines.join("\n") + "\n"
    }
}

fn opt_float(x: Option<f64>) -> Py {
    x.map_or(Py::None, Py::Float)
}

/// The .transcription.json sidecar: everything one file produced, in one document.
pub fn transcript_doc(
    src: &str,
    segs: &[Seg],
    speakers: &[Option<String>],
    translations: Option<&[String]>,
    extra: Option<&Dict>,
) -> String {
    let mut rows = Vec::new();
    for (i, ((start, end, text), spk)) in segs.iter().zip(speakers).enumerate() {
        let mut row = Dict::new();
        row.insert(Py::Str("i".into()), Py::Int(i.into()));
        row.insert(Py::Str("start".into()), opt_float(*start));
        row.insert(Py::Str("end".into()), opt_float(*end));
        row.insert(
            Py::Str("speaker".into()),
            spk.clone().map_or(Py::None, Py::Str),
        );
        row.insert(Py::Str("text".into()), Py::Str(text.clone()));
        row.insert(
            Py::Str("language".into()),
            segment_language(text).map_or(Py::None, |l| Py::Str(l.into())),
        );
        if let Some(tr) = translations
            && let Some(t) = tr.get(i)
        {
            row.insert(Py::Str("translation".into()), Py::Str(t.clone()));
        }
        rows.push(Py::Dict(row));
    }
    let mut doc = Dict::new();
    doc.insert(Py::Str("file".into()), Py::Str(src.into()));
    doc.insert(Py::Str("segments".into()), Py::List(rows));
    if let Some(extra) = extra {
        for (k, v) in extra.iter() {
            doc.insert(k.clone(), v.clone());
        }
    }
    let opts = JsonOpts {
        ensure_ascii: false,
        indent: Some(1),
        ..JsonOpts::default()
    };
    // INFALLIBLE: every key here is a str
    pycompat::json_dumps_opts(&Py::Dict(doc), &opts).unwrap_or_default() + "\n"
}

/// A long text in pieces of at most `most` characters, all of it, in order: cut after a line's end where there is one in
/// a piece's second half, else after a space, else anywhere. Reading names or dates takes much longer than twice as long
/// for a text twice as long, and one text can be a whole export of millions of lines.
pub fn pieces(text: &str, most: usize) -> Vec<&str> {
    let most = most.max(2);
    let mut out = Vec::new();
    let mut rest = text;
    while let Some((end, _)) = rest.char_indices().nth(most) {
        let half = rest[..end]
            .char_indices()
            .nth(most / 2)
            .map_or(0, |(i, _)| i);
        let after = |f: fn(char) -> bool| {
            let late = &rest[half..end];
            late.char_indices()
                .rfind(|(_, c)| f(*c))
                .map(|(i, c)| half + i + c.len_utf8())
        };
        let at = after(|c| c == '\n')
            .or_else(|| after(char::is_whitespace))
            .unwrap_or(end);
        out.push(&rest[..at]);
        rest = &rest[at..];
    }
    if !rest.is_empty() {
        out.push(rest);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleanup_as_python() {
        assert_eq!(collapse_repeats("nahi nahi nahi nahi nahi", 2), "nahi nahi");
        assert_eq!(punctuate("i think , so", "english"), "I think, so.");
        assert_eq!(
            strip_annotations("[Music] hello (soft music) there"),
            "hello there"
        );
        assert!(is_a_sound("*Gunshot*") && is_a_sound("*phone rings*.") && is_a_sound("**birds**"));
        assert!(
            !is_a_sound("*Really* good, *that*") && !is_a_sound("two * three") && !is_a_sound("*")
        );
        assert!(is_hallucination("Thank you."));
        assert!(is_hallucination("Wszelkie prawa zastrzeżone."));
        assert!(is_hallucination(
            "Sous-titres réalisés par la communauté d'Amara.org"
        ));
        assert!(!is_hallucination("Wszystkie książki są tutaj."));
        assert_eq!(hms(Some(3723.5), true), "01:02:03.500");
        assert_eq!(hms(None, false), "--:--:--");
        assert_eq!(srt_stamp(1.0005), "00:00:01,000");
        assert_eq!(
            srt_seconds("00:00:01,500 --> 00:00:02,250"),
            (Some(1.5), Some(2.25))
        );
    }

    #[test]
    fn a_long_text_in_pieces() {
        assert!(super::pieces("", 10).is_empty());
        assert_eq!(super::pieces("short", 10), ["short"]);
        assert_eq!(
            super::pieces("one two\nthree four", 10),
            ["one two\n", "three four"]
        );
        assert_eq!(super::pieces("one two three", 10), ["one two ", "three"]);
        for text in [
            "éé".repeat(50),
            "é b\n".repeat(33),
            "a\n".to_string() + &"b".repeat(99),
        ] {
            let all = super::pieces(&text, 7);
            assert_eq!(all.concat(), text);
            assert!(all.iter().all(|p| (1..=7).contains(&p.chars().count())));
        }
    }
}
