//! pytts/repair.py, finding garbled lines: a line is garbled when most of its words are neither
//! common Roman Urdu / English nor heard elsewhere in the catalogue, its spelling is odd (consonant
//! runs, stretched letters), it breaks into fragments, repeats itself, or is a known hallucination.
//! Repairing (cutting the clip, cleaning it, transcribing it again) is the pipeline's.

use std::collections::{BTreeSet, HashMap};

use fusion_catalogue::Store;
use fusion_config::Result;
use pycompat::Py;

use crate::db::{self, at};
use crate::py::{dict, float, int, str_or_empty};
use crate::text as T;

pub const STEPS: [&str; 10] = [
    "denoise", "dehum", "declip", "declick", "dereverb", "isolate", "restore", "upscale", "level",
    "slow",
];
pub const DEFAULT_STEPS: [&str; 6] = ["denoise", "dehum", "declip", "isolate", "level", "slow"];

pub fn step_label(k: &str) -> &'static str {
    match k {
        "denoise" => "Reduce noise",
        "dehum" => "Remove mains hum",
        "declip" => "Rebuild clipped peaks",
        "declick" => "Remove clicks",
        "dereverb" => "Reduce room echo",
        "isolate" => "Isolate the voice",
        "restore" => "Restore the voice (model)",
        "upscale" => "Upscale (restore the highs)",
        "level" => "Level the loudness",
        "slow" => "Slow down for listening",
        _ => "",
    }
}

/// `[^\W\d_]`: a word character that isn't a decimal digit or the underscore.
fn letter(c: char) -> bool {
    pycompat::is_alnum(c) && !pycompat::is_decimal(c) && c != '_'
}

fn words_of(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    for c in text.chars() {
        if letter(c) {
            cur.push(c);
        } else if !cur.is_empty() {
            out.push(std::mem::take(&mut cur));
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn odd_spelling(w: &str) -> bool {
    let chars: Vec<char> = w.chars().collect();
    let mut run = 0;
    for c in &chars {
        if "bcdfghjklmnpqrstvwxz".contains(*c) {
            run += 1;
            if run >= 4 {
                return true;
            }
        } else {
            run = 0;
        }
    }
    // (.)\1{2,}: a character three times running ('.' takes anything but a newline)
    for k in 2..chars.len() {
        if chars[k] == chars[k - 1] && chars[k] == chars[k - 2] && chars[k] != '\n' {
            return true;
        }
    }
    (chars.len() > 3 && !chars.iter().any(|c| "aeiouy".contains(*c))) || chars.len() > 18
}

/// `score(text, vocab)`: 0 (clear) .. 1 (garbled), with the reasons.
pub fn score(text: &str, vocab: &HashMap<String, i64>) -> (f64, Vec<String>) {
    let raw = pycompat::strip(text);
    if raw.is_empty() {
        return (0.0, Vec::new());
    }
    if T::is_hallucination(raw) {
        return (0.9, vec!["a phrase whisper makes up".into()]);
    }
    let words: Vec<String> = words_of(raw).iter().map(|w| pycompat::lower(w)).collect();
    if words.is_empty() {
        return (0.3, vec!["no words".into()]);
    }
    let known = |w: &str| T::ROMAN_URDU_WORDS.contains(w) || T::ENGLISH_WORDS.contains(w);
    let unknown = words
        .iter()
        .filter(|w| {
            let n = vocab.get(w.as_str()).copied();
            !known(w) && n.unwrap_or(0) < 3 && !(w.chars().count() <= 2 && n.is_some())
        })
        .count();
    let odd: Vec<&String> = words.iter().filter(|w| odd_spelling(w)).collect();
    let tiny = words
        .iter()
        .filter(|w| w.chars().count() <= 2 && !known(w))
        .count();
    let mut repeats = 1;
    let mut run = 0;
    for (k, w) in words.iter().enumerate() {
        run = if k > 0 && *w == words[k - 1] {
            run + 1
        } else {
            1
        };
        repeats = repeats.max(run);
    }
    let mut reasons = Vec::new();
    let mut sc = 0.0;
    let n = words.len() as f64;
    let share = unknown as f64 / n;
    if words.len() >= 2 || share == 1.0 {
        sc += 0.6 * share;
        if share >= 0.5 {
            reasons.push(format!("{unknown} of {} words unknown", words.len()));
        }
    }
    if !odd.is_empty() {
        let extra = 0.15 * odd.len() as f64;
        sc += if extra < 0.35 { extra } else { 0.35 };
        let set: BTreeSet<&String> = odd.into_iter().collect();
        let shown: Vec<&str> = set.into_iter().take(4).map(String::as_str).collect();
        reasons.push(format!("odd spelling: {}", shown.join(", ")));
    }
    if tiny as f64 / n > 0.4 && words.len() >= 3 {
        sc += 0.15;
        reasons.push("broken into fragments".into());
    }
    if repeats >= 4 {
        sc += 0.3;
        reasons.push("repeats itself".into());
    }
    (
        pycompat::round_float(if sc < 1.0 { sc } else { 1.0 }, 3),
        reasons,
    )
}

/// `vocabulary(store)`: how many lines in the catalogue use each word (the full-text index's count).
pub fn vocabulary(st: &Store) -> Result<HashMap<String, i64>> {
    if !st.fts() {
        return Ok(HashMap::new());
    }
    db::exec(
        st,
        "CREATE VIRTUAL TABLE IF NOT EXISTS temp.vocab_row USING fts5vocab(main, segments_fts, 'row')",
        &[],
    )?;
    Ok(db::rows(
        st,
        "SELECT term, doc FROM temp.vocab_row WHERE doc >= 2",
        &[],
    )?
    .into_iter()
    .filter_map(|r| Some((str_or_empty(r.first()?), db::i(r.get(1)?)?)))
    .collect())
}

/// `garbled(store, media_id, threshold)`: the lines that score as garbled (and have their times).
pub fn garbled(st: &Store, media_id: i64, threshold: f64) -> Result<Py> {
    let vocab = vocabulary(st)?;
    let mut out = Vec::new();
    for r in db::all(
        st,
        "SELECT idx, t0, t1, text FROM segments WHERE media_id = ? ORDER BY idx",
        &[int(media_id)],
    )? {
        let (sc, why) = score(&str_or_empty(at(&r, "text")), &vocab);
        if sc >= threshold && !matches!(at(&r, "t0"), Py::None) && !matches!(at(&r, "t1"), Py::None)
        {
            out.push(dict([
                ("idx", at(&r, "idx").clone()),
                ("t0", at(&r, "t0").clone()),
                ("t1", at(&r, "t1").clone()),
                ("text", at(&r, "text").clone()),
                ("score", float(sc)),
                ("reasons", crate::py::strs(&why)),
            ]));
        }
    }
    Ok(Py::List(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_scored_as_the_original_scores_them() {
        let v = HashMap::new();
        assert_eq!(score("", &v), (0.0, vec![]));
        assert_eq!(score("aap kaise hain", &v).0, 0.0);
        let (sc, why) = score("xkcdq brrrr zzzz", &v);
        assert!(sc > 0.45, "{sc} {why:?}");
        assert_eq!(score("123 456", &v), (0.3, vec!["no words".to_string()]));
    }
}
