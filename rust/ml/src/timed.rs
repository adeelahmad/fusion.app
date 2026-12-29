//! When each word of a text read aloud is said: the pauses are found in the sound and put where the text pauses, and
//! between them the words share the time by how long they are. Near enough to follow along with; it needs no model and
//! is the same for every voice.

/// A word, and when it's said.
#[derive(Debug, Clone, PartialEq)]
pub struct Word {
    /// Its place in the text, in characters: its first, and the one after its last.
    pub from: usize,
    pub to: usize,
    /// In seconds from the start of the recording.
    pub start: f64,
    pub end: f64,
}

/// The fewest letters read in one go, but for the first piece, which is said as soon as it can be.
const ENOUGH: usize = 160;
/// What ends in a full stop without ending a sentence.
const SHORT: [&str; 14] = [
    "mr.", "mrs.", "ms.", "dr.", "prof.", "st.", "vs.", "etc.", "e.g.", "i.e.", "no.", "jr.",
    "sr.", "u.s.",
];

/// Written without spaces between the words: each letter counts as a word.
fn close(c: char) -> bool {
    matches!(u32::from(c), 0x3040..=0x30FF | 0x3400..=0x9FFF | 0xF900..=0xFAFF | 0x20000..=0x3FFFF)
}

fn stops(c: char) -> bool {
    matches!(
        c,
        '.' | '!' | '?' | '…' | '。' | '！' | '？' | '।' | '۔' | '؟'
    )
}

/// A text as the pieces it's read in: whole sentences, never across a line's end, each with the place of its first
/// letter.
pub fn pieces(text: &str) -> Vec<(usize, String)> {
    cut(text, ENOUGH)
}

/// A text's sentences, as [`pieces`] tells them apart, each with the place of its first letter.
pub fn sentences(text: &str) -> Vec<(usize, String)> {
    cut(text, 0)
}

/// Cut where a sentence ends, once a piece has this many letters.
fn cut(text: &str, enough: usize) -> Vec<(usize, String)> {
    let c: Vec<char> = text.chars().collect();
    let mut out: Vec<(usize, String)> = Vec::new();
    let mut from = 0;
    let mut keep = |from: usize, to: usize| {
        let s: String = c[from..to].iter().collect();
        if s.chars().any(char::is_alphanumeric) {
            out.push((from, s));
        }
    };
    for i in 0..c.len() {
        let line = c[i] == '\n';
        let after = c.get(i + 1);
        let ended = stops(c[i])
            && (matches!(c[i], '。' | '！' | '？') || after.is_none_or(|a| a.is_whitespace()))
            && !{
                let back = c[from..=i].iter().rev();
                let w: String = back.take_while(|c| !c.is_whitespace()).collect();
                let w: String = w.chars().rev().collect::<String>().to_lowercase();
                SHORT.contains(&w.trim_start_matches(['(', '[', '"', '“', '‘', '\'']))
            };
        if line || (ended && (from == 0 || i - from >= enough)) {
            keep(from, i + 1);
            from = i + 1;
        }
    }
    keep(from, c.len());
    out
}

struct Part {
    from: usize,
    to: usize,
    weight: f64,
    /// The voice is likely to pause after it.
    rests: bool,
}

fn parts(text: &str) -> Vec<Part> {
    let mut out: Vec<Part> = Vec::new();
    let mut open = false;
    for (i, c) in text.chars().enumerate() {
        if c.is_whitespace() {
            open = false;
            continue;
        }
        let said = if close(c) {
            2.5
        } else if c.is_alphanumeric() {
            1.0
        } else {
            0.0
        };
        if close(c) || !open {
            if said == 0.0 && c != '$' && c != '£' && c != '€' {
                // a mark on its own belongs to the word before it
                if let Some(p) = out.last_mut() {
                    p.rests |= !matches!(c, '(' | '“' | '"' | '«');
                }
                continue;
            }
            out.push(Part {
                from: i,
                to: i + 1,
                weight: 1.5,
                rests: false,
            });
            open = !close(c);
        }
        if let Some(p) = out.last_mut() {
            p.to = i + 1;
            p.weight += said;
            p.rests = matches!(
                c,
                ',' | ';' | ':' | '—' | '–' | '，' | '、' | '；' | '：' | '،'
            ) || stops(c);
        }
    }
    // a number is as long as its words
    let c: Vec<char> = text.chars().collect();
    for p in &mut out {
        if c[p.from..p.to].iter().any(char::is_ascii_digit) {
            let words = crate::speech::in_words(&c[p.from..p.to].iter().collect::<String>());
            p.weight = 1.5 + words.chars().filter(|c| c.is_alphabetic()).count() as f64;
        }
    }
    out
}

/// The stretches of `x` with a voice in them, in seconds: silences shorter than a tenth of a second don't part them.
fn voiced(x: &[f32], rate: f64) -> Vec<(f64, f64)> {
    let step = (rate / 100.0) as usize;
    if step == 0 {
        return Vec::new();
    }
    let loud: Vec<f32> = x
        .chunks(step)
        .map(|w| (w.iter().map(|s| s * s).sum::<f32>() / w.len() as f32).sqrt())
        .collect();
    let top = loud.iter().copied().fold(0f32, f32::max);
    let mut out: Vec<(usize, usize)> = Vec::new();
    for (i, _) in loud.iter().enumerate().filter(|(_, l)| **l > top * 0.03) {
        match out.last_mut() {
            Some(last) if i - last.1 < 10 => last.1 = i + 1,
            _ => out.push((i, i + 1)),
        }
    }
    // (a click isn't a voice)
    out.into_iter()
        .filter(|(a, b)| b - a >= 8)
        .map(|(a, b)| (a as f64 / 100.0, b as f64 / 100.0))
        .collect()
}

/// When each word of `text` is said in `x`, `rate` samples a second.
pub fn words(text: &str, x: &[f32], rate: u32) -> Vec<Word> {
    let parts = parts(text);
    let voiced = voiced(x, f64::from(rate));
    let total: f64 = voiced.iter().map(|(a, b)| b - a).sum();
    let weight: f64 = parts.iter().map(|p| p.weight).sum();
    if parts.is_empty() || total <= 0.0 {
        return Vec::new();
    }
    // Everything is reckoned in time with a voice in it. Where each word would end, by weight alone:
    let mut sum = 0.0;
    let ends: Vec<f64> = parts
        .iter()
        .map(|p| {
            sum += p.weight;
            sum / weight * total
        })
        .collect();
    // Each pause goes to the nearest word that may be followed by one, in order.
    let mut fixed: Vec<(usize, f64)> = Vec::new();
    let mut gone = 0.0;
    for (a, b) in voiced.iter().take(voiced.len() - 1) {
        gone += b - a;
        let first = fixed.last().map_or(0, |(i, _)| i + 1);
        let near = (first..parts.len() - 1)
            .filter(|i| parts[*i].rests)
            .min_by(|a, b| (ends[*a] - gone).abs().total_cmp(&(ends[*b] - gone).abs()));
        if let Some(i) = near.filter(|i| (ends[*i] - gone).abs() < 0.7) {
            fixed.push((i, gone));
        }
    }
    fixed.push((parts.len() - 1, total));
    // and the words between two such places share the time between them
    let real = |t: f64, end: bool| {
        let mut before = 0.0;
        for (a, b) in &voiced {
            let long = b - a;
            if t < before + long - 1e-9 || (end && t <= before + long + 1e-9) {
                return a + (t - before).max(0.0);
            }
            before += long;
        }
        voiced.last().map_or(0.0, |(_, b)| *b)
    };
    let mut out = Vec::with_capacity(parts.len());
    let (mut first, mut at) = (0, 0.0);
    for (last, until) in fixed {
        let share: f64 = parts[first..=last].iter().map(|p| p.weight).sum();
        let from = at;
        let mut sum = 0.0;
        for p in &parts[first..=last] {
            let start = from + (until - from) * sum / share;
            sum += p.weight;
            let end = from + (until - from) * sum / share;
            out.push(Word {
                from: p.from,
                to: p.to,
                start: real(start, false),
                end: real(end, true),
            });
        }
        at = until;
        first = last + 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_is_read_in_sentences_the_first_at_once() {
        let long = "word ".repeat(40);
        let text = format!("Hi Dr. Lee. {long}one. Two.\n\nThree 3.5 four.");
        let got = pieces(&text);
        let said: Vec<&str> = got.iter().map(|(_, s)| s.trim()).collect();
        let second = format!("{long}one.");
        assert_eq!(said, ["Hi Dr. Lee.", &second, "Two.", "Three 3.5 four."]);
        for (at, s) in &got {
            let there: String = text.chars().skip(*at).take(s.chars().count()).collect();
            assert_eq!(&there, s);
        }
    }

    #[test]
    fn every_sentence_on_its_own() {
        let got = sentences("One, two. (Dr. Lee said so.) 3.5 pounds? Yes");
        let said: Vec<&str> = got.iter().map(|(_, s)| s.trim()).collect();
        assert_eq!(said, ["One, two.", "(Dr. Lee said so.) 3.5 pounds?", "Yes"]);
        let got = sentences("一です。二です。");
        assert_eq!(got.len(), 2);
    }

    #[test]
    fn pauses_go_where_the_text_pauses() {
        // half a second of voice, a pause, then a second and a half
        let tone = |n: usize| (0..n).map(|i| (i as f32 * 0.3).sin());
        let mut x: Vec<f32> = tone(500).collect();
        x.extend(vec![0.0; 400]);
        x.extend(tone(1500));
        let got = words("Well now, this is a longer one", &x, 1000);
        assert_eq!(got.len(), 7);
        assert_eq!((got[1].from, got[1].to), (5, 9));
        assert!((got[1].end - 0.5).abs() < 0.03, "{got:?}");
        assert!((got[2].start - 0.9).abs() < 0.03, "{got:?}");
        assert!((got[6].end - 2.4).abs() < 0.03, "{got:?}");
        assert!(got.windows(2).all(|w| w[0].end <= w[1].start + 1e-9));
        assert!(words("...", &x, 1000).is_empty() && words("hi", &[0.0; 99], 1000).is_empty());
    }
}
