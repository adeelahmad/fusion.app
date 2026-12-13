//! VADER (vaderSentiment 3.3.2, C.J. Hutto, MIT licence): the lexicon- and rule-based sentiment
//! the original takes from the vaderSentiment package when it's installed. Its two lexicons are
//! the package's own files (data/vader). `polarity_scores` gives what the package gives, quirks
//! included (the "but" rule finds each score by value).

use std::collections::HashMap;
use std::sync::LazyLock;

const B_INCR: f64 = 0.293;
const B_DECR: f64 = -0.293;
const C_INCR: f64 = 0.733;
const N_SCALAR: f64 = -0.74;

const NEGATE: [&str; 59] = [
    "aint",
    "arent",
    "cannot",
    "cant",
    "couldnt",
    "darent",
    "didnt",
    "doesnt",
    "ain't",
    "aren't",
    "can't",
    "couldn't",
    "daren't",
    "didn't",
    "doesn't",
    "dont",
    "hadnt",
    "hasnt",
    "havent",
    "isnt",
    "mightnt",
    "mustnt",
    "neither",
    "don't",
    "hadn't",
    "hasn't",
    "haven't",
    "isn't",
    "mightn't",
    "mustn't",
    "neednt",
    "needn't",
    "never",
    "none",
    "nope",
    "nor",
    "not",
    "nothing",
    "nowhere",
    "oughtnt",
    "shant",
    "shouldnt",
    "uhuh",
    "wasnt",
    "werent",
    "oughtn't",
    "shan't",
    "shouldn't",
    "uh-uh",
    "wasn't",
    "weren't",
    "without",
    "wont",
    "wouldnt",
    "won't",
    "wouldn't",
    "rarely",
    "seldom",
    "despite",
];

const BOOST_UP: [&str; 60] = [
    "absolutely",
    "amazingly",
    "awfully",
    "completely",
    "considerable",
    "considerably",
    "decidedly",
    "deeply",
    "effing",
    "enormous",
    "enormously",
    "entirely",
    "especially",
    "exceptional",
    "exceptionally",
    "extreme",
    "extremely",
    "fabulously",
    "flipping",
    "flippin",
    "frackin",
    "fracking",
    "fricking",
    "frickin",
    "frigging",
    "friggin",
    "fully",
    "fuckin",
    "fucking",
    "fuggin",
    "fugging",
    "greatly",
    "hella",
    "highly",
    "hugely",
    "incredible",
    "incredibly",
    "intensely",
    "major",
    "majorly",
    "more",
    "most",
    "particularly",
    "purely",
    "quite",
    "really",
    "remarkably",
    "so",
    "substantially",
    "thoroughly",
    "total",
    "totally",
    "tremendous",
    "tremendously",
    "uber",
    "unbelievably",
    "unusually",
    "utter",
    "utterly",
    "very",
];

const BOOST_DOWN: [&str; 24] = [
    "almost",
    "barely",
    "hardly",
    "just enough",
    "kind of",
    "kinda",
    "kindof",
    "kind-of",
    "less",
    "little",
    "marginal",
    "marginally",
    "occasional",
    "occasionally",
    "partly",
    "scarce",
    "scarcely",
    "slight",
    "slightly",
    "somewhat",
    "sort of",
    "sorta",
    "sortof",
    "sort-of",
];

fn booster(w: &str) -> Option<f64> {
    if BOOST_UP.contains(&w) {
        Some(B_INCR)
    } else if BOOST_DOWN.contains(&w) {
        Some(B_DECR)
    } else {
        None
    }
}

fn special_case(seq: &str) -> Option<f64> {
    Some(match seq {
        "the shit" => 3.0,
        "the bomb" => 3.0,
        "bad ass" => 1.5,
        "badass" => 1.5,
        "bus stop" => 0.0,
        "yeah right" => -2.0,
        "kiss of death" => -1.5,
        "to die for" => 3.0,
        "beating heart" => 3.5,
        _ => return None,
    })
}

static LEXICON: LazyLock<HashMap<String, f64>> = LazyLock::new(|| {
    let text = include_str!("../data/vader/vader_lexicon.txt");
    let mut out = HashMap::new();
    for line in text.trim_end_matches('\n').split('\n') {
        if line.is_empty() {
            continue;
        }
        let mut parts = pycompat::strip(line).split('\t');
        let (Some(word), Some(measure)) = (parts.next(), parts.next()) else {
            continue;
        };
        if let Ok(v) = pycompat::float_from_str(measure) {
            out.insert(word.to_string(), v);
        }
    }
    out
});

static EMOJI: LazyLock<HashMap<char, String>> = LazyLock::new(|| {
    let text = include_str!("../data/vader/emoji_utf8_lexicon.txt");
    let mut out = HashMap::new();
    for line in text.trim_end_matches('\n').split('\n') {
        let mut parts = pycompat::strip(line).split('\t');
        let (Some(emoji), Some(description)) = (parts.next(), parts.next()) else {
            continue;
        };
        // the text is looked at one character at a time: only single characters can match
        let mut chars = emoji.chars();
        if let (Some(c), None) = (chars.next(), chars.next()) {
            out.insert(c, description.to_string());
        }
    }
    out
});

fn lower(w: &str) -> String {
    pycompat::lower(w)
}

fn in_lexicon(w: &str) -> bool {
    LEXICON.contains_key(&lower(w))
}

/// `str.isupper()`.
pub fn is_upper(w: &str) -> bool {
    pycompat::is_upper_str(w)
}

fn negated(word: &str) -> bool {
    let w = lower(word);
    NEGATE.contains(&w.as_str()) || w.contains("n't")
}

fn normalize(score: f64) -> f64 {
    let n = score / (score * score + 15.0).sqrt();
    n.clamp(-1.0, 1.0)
}

const PUNCTUATION: &str = "!\"#$%&'()*+,-./:;<=>?@[\\]^_`{|}~";

fn words_and_emoticons(text: &str) -> Vec<String> {
    pycompat::split_words(text)
        .into_iter()
        .map(|tok| {
            let stripped = tok.trim_matches(|c| PUNCTUATION.contains(c));
            if stripped.chars().count() <= 2 {
                tok.to_string()
            } else {
                stripped.to_string()
            }
        })
        .collect()
}

fn allcap_differential(words: &[String]) -> bool {
    let caps = words.iter().filter(|w| is_upper(w)).count();
    let diff = words.len() - caps;
    0 < diff && diff < words.len()
}

fn scalar_inc_dec(word: &str, valence: f64, cap_diff: bool) -> f64 {
    let Some(mut scalar) = booster(&lower(word)) else {
        return 0.0;
    };
    if valence < 0.0 {
        scalar *= -1.0;
    }
    if is_upper(word) && cap_diff {
        if valence > 0.0 {
            scalar += C_INCR;
        } else {
            scalar -= C_INCR;
        }
    }
    scalar
}

fn negation_check(valence: f64, wl: &[String], start_i: usize, i: usize) -> f64 {
    let mut v = valence;
    let at = |k: usize| wl[i - k].as_str();
    match start_i {
        0 => {
            if negated(at(1)) {
                v *= N_SCALAR;
            }
        }
        1 => {
            if at(2) == "never" && (at(1) == "so" || at(1) == "this") {
                v *= 1.25;
            } else if at(2) == "without" && at(1) == "doubt" {
            } else if negated(at(2)) {
                v *= N_SCALAR;
            }
        }
        _ => {
            if (at(3) == "never" && (at(2) == "so" || at(2) == "this"))
                || (at(1) == "so" || at(1) == "this")
            {
                v *= 1.25;
            } else if at(3) == "without" && (at(2) == "doubt" || at(1) == "doubt") {
            } else if negated(at(3)) {
                v *= N_SCALAR;
            }
        }
    }
    v
}

fn special_idioms_check(valence: f64, wl: &[String], i: usize) -> f64 {
    let mut v = valence;
    let onezero = format!("{} {}", wl[i - 1], wl[i]);
    let twoonezero = format!("{} {} {}", wl[i - 2], wl[i - 1], wl[i]);
    let twoone = format!("{} {}", wl[i - 2], wl[i - 1]);
    let threetwoone = format!("{} {} {}", wl[i - 3], wl[i - 2], wl[i - 1]);
    let threetwo = format!("{} {}", wl[i - 3], wl[i - 2]);
    for seq in [&onezero, &twoonezero, &twoone, &threetwoone, &threetwo] {
        if let Some(x) = special_case(seq) {
            v = x;
            break;
        }
    }
    if wl.len() - 1 > i {
        let zeroone = format!("{} {}", wl[i], wl[i + 1]);
        if let Some(x) = special_case(&zeroone) {
            v = x;
        }
    }
    if wl.len() - 1 > i + 1 {
        let zeroonetwo = format!("{} {} {}", wl[i], wl[i + 1], wl[i + 2]);
        if let Some(x) = special_case(&zeroonetwo) {
            v = x;
        }
    }
    for n_gram in [&threetwoone, &threetwo, &twoone] {
        if let Some(b) = booster(n_gram) {
            v += b;
        }
    }
    v
}

fn least_check(valence: f64, wl: &[String], i: usize) -> f64 {
    let mut v = valence;
    if i > 1 && !in_lexicon(&wl[i - 1]) && wl[i - 1] == "least" {
        if wl[i - 2] != "at" && wl[i - 2] != "very" {
            v *= N_SCALAR;
        }
    } else if i > 0 && !in_lexicon(&wl[i - 1]) && wl[i - 1] == "least" {
        v *= N_SCALAR;
    }
    v
}

fn sentiment_valence(words: &[String], wl: &[String], cap_diff: bool, item: &str, i: usize) -> f64 {
    let item_lower = lower(item);
    let Some(&base) = LEXICON.get(&item_lower) else {
        return 0.0;
    };
    let mut valence = base;
    if item_lower == "no" && i != words.len() - 1 && in_lexicon(&words[i + 1]) {
        valence = 0.0;
    }
    if (i > 0 && wl[i - 1] == "no")
        || (i > 1 && wl[i - 2] == "no")
        || (i > 2 && wl[i - 3] == "no" && (wl[i - 1] == "or" || wl[i - 1] == "nor"))
    {
        valence = base * N_SCALAR;
    }
    if is_upper(item) && cap_diff {
        if valence > 0.0 {
            valence += C_INCR;
        } else {
            valence -= C_INCR;
        }
    }
    for start_i in 0..3 {
        if i > start_i && !in_lexicon(&words[i - (start_i + 1)]) {
            let mut sc = scalar_inc_dec(&words[i - (start_i + 1)], valence, cap_diff);
            if start_i == 1 && sc != 0.0 {
                sc *= 0.95;
            }
            if start_i == 2 && sc != 0.0 {
                sc *= 0.9;
            }
            valence += sc;
            valence = negation_check(valence, wl, start_i, i);
            if start_i == 2 {
                valence = special_idioms_check(valence, wl, i);
            }
        }
    }
    least_check(valence, wl, i)
}

/// The "but" rule as the package has it: each score found again by value (the first equal one).
fn but_check(wl: &[String], sentiments: &mut [f64]) {
    let Some(bi) = wl.iter().position(|w| w == "but") else {
        return;
    };
    for pos in 0..sentiments.len() {
        let sentiment = sentiments[pos];
        let Some(si) = sentiments.iter().position(|&x| x == sentiment) else {
            continue;
        };
        if si < bi {
            sentiments[si] = sentiment * 0.5;
        } else if si > bi {
            sentiments[si] = sentiment * 1.5;
        }
    }
}

fn punctuation_emphasis(text: &str) -> f64 {
    let ep = text.matches('!').count().min(4) as f64 * 0.292;
    let qm_count = text.matches('?').count();
    let qm = if qm_count > 1 {
        if qm_count <= 3 {
            qm_count as f64 * 0.18
        } else {
            0.96
        }
    } else {
        0.0
    };
    ep + qm
}

/// `{"neg", "neu", "pos", "compound"}` as the package rounds them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Scores {
    pub neg: f64,
    pub neu: f64,
    pub pos: f64,
    pub compound: f64,
}

pub fn polarity_scores(text: &str) -> Scores {
    // emojis become their descriptions
    let mut no_emoji = String::with_capacity(text.len());
    let mut prev_space = true;
    for c in text.chars() {
        if let Some(d) = EMOJI.get(&c) {
            if !prev_space {
                no_emoji.push(' ');
            }
            no_emoji.push_str(d);
            prev_space = false;
        } else {
            no_emoji.push(c);
            prev_space = c == ' ';
        }
    }
    let text = pycompat::strip(&no_emoji).to_string();
    let words = words_and_emoticons(&text);
    let cap_diff = allcap_differential(&words);
    let wl: Vec<String> = words.iter().map(|w| lower(w)).collect();
    let mut sentiments: Vec<f64> = Vec::with_capacity(words.len());
    for (i, item) in words.iter().enumerate() {
        if booster(&wl[i]).is_some() {
            sentiments.push(0.0);
            continue;
        }
        if i < words.len() - 1 && wl[i] == "kind" && wl[i + 1] == "of" {
            sentiments.push(0.0);
            continue;
        }
        sentiments.push(sentiment_valence(&words, &wl, cap_diff, item, i));
    }
    but_check(&wl, &mut sentiments);
    if sentiments.is_empty() {
        return Scores {
            neg: 0.0,
            neu: 0.0,
            pos: 0.0,
            compound: 0.0,
        };
    }
    let mut sum_s: f64 = 0.0;
    for x in &sentiments {
        sum_s += x;
    }
    let punct = punctuation_emphasis(&text);
    if sum_s > 0.0 {
        sum_s += punct;
    } else if sum_s < 0.0 {
        sum_s -= punct;
    }
    let compound = normalize(sum_s);
    let (mut pos_sum, mut neg_sum, mut neu_count) = (0.0f64, 0.0f64, 0u32);
    for &x in &sentiments {
        if x > 0.0 {
            pos_sum += x + 1.0;
        }
        if x < 0.0 {
            neg_sum += x - 1.0;
        }
        if x == 0.0 {
            neu_count += 1;
        }
    }
    if pos_sum > neg_sum.abs() {
        pos_sum += punct;
    } else if pos_sum < neg_sum.abs() {
        neg_sum -= punct;
    }
    let total = pos_sum + neg_sum.abs() + f64::from(neu_count);
    Scores {
        neg: pycompat::round_float((neg_sum / total).abs(), 3),
        neu: pycompat::round_float((f64::from(neu_count) / total).abs(), 3),
        pos: pycompat::round_float((pos_sum / total).abs(), 3),
        compound: pycompat::round_float(compound, 4),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn as_the_package_scores() {
        // python3.11 -c "from vaderSentiment.vaderSentiment import SentimentIntensityAnalyzer as A; ..."
        for (t, want) in [
            ("VADER is smart, handsome, and funny.", 0.8316),
            ("VADER is VERY SMART, handsome, and FUNNY!!!", 0.9342),
            ("VADER is not smart, handsome, nor funny.", -0.7424),
            (
                "The plot was good, but the characters are uncompelling and the dialog is not great.",
                -0.7042,
            ),
            ("Today only kinda sux! But I'll get by, lol", 0.5249),
            ("Catch utf-8 emoji such as 💘 and 💋 and 😁", 0.875),
            ("Not bad at all", 0.431),
            ("Sentiment analysis has never been this good!", 0.5672),
            ("On the other hand, VADER is quite bad ass", 0.802),
            (
                "Roger Dodger is one of the least compelling variations on this theme.",
                -0.1695,
            ),
            ("", 0.0),
            ("good good but bad bad", -0.8225),
            ("Hina bohat khush hai :) but I am NOT happy!!", -0.5546),
            ("no no good", -0.1326),
        ] {
            assert_eq!(polarity_scores(t).compound, want, "{t}");
        }
        let s = polarity_scores(
            "The plot was good, but the characters are uncompelling and the dialog is not great.",
        );
        assert_eq!((s.neg, s.neu, s.pos), (0.327, 0.579, 0.094));
    }
}
