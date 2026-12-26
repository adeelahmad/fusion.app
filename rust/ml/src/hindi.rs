//! Hindi's spelling to the sounds Kokoro's Hindi voices know (ADR-137). Devanagari writes nearly every sound; what it
//! leaves to the reader is worked out here: the short vowels that aren't said, which nasal a dot stands for, and where
//! the stress falls. Numbers are said as words.

use crate::speech::{Dictionary, Said};

const HALANT: char = '\u{94D}';
const NUKTA: char = '\u{93C}';
const DOT: char = '\u{902}';
const MOON: char = '\u{901}';
const NASAL: char = '\u{303}';

/// A consonant's sound (`None`: it isn't one).
fn consonant(c: char, dotted: bool) -> Option<&'static str> {
    Some(match (c, dotted) {
        ('क', true) => "q",
        ('ख', true) => "x",
        ('ग', true) => "ɣ",
        ('ज', true) => "z",
        ('ड', true) => "ɽ",
        ('ढ', true) => "ɽʰ",
        ('फ', true) => "f",
        ('क', _) => "k",
        ('ख', _) => "kʰ",
        ('ग', _) => "ɡ",
        ('घ', _) => "ɡʰ",
        ('ङ', _) => "ŋ",
        ('च', _) => "ʧ",
        ('छ', _) => "ʧʰ",
        ('ज', _) => "ʤ",
        ('झ', _) => "ʤʰ",
        ('ञ', _) => "ɲ",
        ('ट', _) => "ʈ",
        ('ठ', _) => "ʈʰ",
        ('ड', _) => "ɖ",
        ('ढ', _) => "ɖʰ",
        ('ण', _) => "ɳ",
        ('त', _) => "t",
        ('थ', _) => "tʰ",
        ('द', _) => "d",
        ('ध', _) => "dʰ",
        ('न', _) => "n",
        ('प', _) => "p",
        ('फ', _) => "pʰ",
        ('ब', _) => "b",
        ('भ', _) => "bʰ",
        ('म', _) => "m",
        ('य', _) => "j",
        ('र', _) => "ɾ",
        ('ल' | 'ळ', _) => "l",
        ('व', _) => "ʋ",
        ('श', _) => "ʃ",
        ('ष', _) => "ʂ",
        ('स', _) => "s",
        ('ह', _) => "h",
        _ => return None,
    })
}

/// A vowel's sound, written on its own or as a mark on a consonant.
fn vowel(c: char) -> Option<&'static str> {
    Some(match c {
        'अ' => "ə",
        'आ' | 'ा' => "aː",
        'इ' | 'ि' => "ɪ",
        'ई' | 'ी' => "iː",
        'उ' | 'ु' => "ʊ",
        'ऊ' | 'ू' => "uː",
        'ऋ' | 'ृ' => "ɾɪ",
        'ए' | 'े' => "eː",
        'ऐ' | 'ै' => "ɛː",
        'ओ' | 'ो' => "oː",
        'औ' | 'ौ' => "ɔː",
        'ऑ' | 'ॉ' => "ɔ",
        'ऍ' | 'ॅ' => "æ",
        _ => return None,
    })
}

/// Letters that are one character with their dot, as the two they stand for.
fn apart(c: char) -> [Option<char>; 2] {
    let base = match c {
        '\u{958}' => 'क',
        '\u{959}' => 'ख',
        '\u{95A}' => 'ग',
        '\u{95B}' => 'ज',
        '\u{95C}' => 'ड',
        '\u{95D}' => 'ढ',
        '\u{95E}' => 'फ',
        c => return [Some(c), None],
    };
    [Some(base), Some(NUKTA)]
}

/// Consonants, then a vowel (none: they're said with nothing after them).
#[derive(Default, Clone)]
struct Syllable {
    before: Vec<&'static str>,
    vowel: Option<&'static str>,
    /// The vowel isn't written: every consonant has a short one until something says otherwise.
    unwritten: bool,
    nasal: bool,
    /// A dot over it, to be said as the next consonant's own nasal.
    dot: bool,
}

/// Small words said otherwise than they're spelt.
const ODD: &[(&str, &str)] = &[
    ("यह", "jˈeː"),
    ("ये", "jˈeː"),
    ("वह", "ʋˈoː"),
    ("व", "ʋə"),
    ("न", "nə"),
    ("और", "ˈɔːɾ"),
    ("कि", "kɪ"),
    ("डॉ", "ɖˈɔkʈəɾ"),
];

/// A word in Devanagari as sounds.
pub(crate) fn word(w: &str) -> String {
    if let Some((_, s)) = ODD.iter().find(|(o, _)| *o == w) {
        return (*s).into();
    }
    let c: Vec<char> = w.chars().flat_map(apart).flatten().collect();
    let mut all: Vec<Syllable> = Vec::new();
    let mut i = 0;
    let mut joined = false;
    while i < c.len() {
        let dotted = c.get(i + 1) == Some(&NUKTA);
        if let Some(s) = consonant(c[i], dotted) {
            if joined && let Some(last) = all.last_mut() {
                // (ज्ञ is said ɡj)
                if s == "ɲ" && last.before.last() == Some(&"ʤ") {
                    last.before.pop();
                    last.before.extend(["ɡ", "j"]);
                } else {
                    last.before.push(s);
                }
                (last.vowel, last.unwritten) = (Some("ə"), true);
            } else {
                all.push(Syllable {
                    before: vec![s],
                    vowel: Some("ə"),
                    unwritten: true,
                    ..Syllable::default()
                });
            }
            joined = false;
            i += 1 + usize::from(dotted);
            continue;
        }
        if let Some(v) = vowel(c[i]) {
            let mark = ('\u{93E}'..='\u{94C}').contains(&c[i]) || c[i] == '\u{945}';
            match all.last_mut().filter(|l| mark && l.unwritten) {
                Some(l) => (l.vowel, l.unwritten) = (Some(v), false),
                None => all.push(Syllable {
                    vowel: Some(v),
                    ..Syllable::default()
                }),
            }
        } else if let Some(l) = all.last_mut() {
            match c[i] {
                HALANT => {
                    (l.vowel, l.unwritten) = (None, false);
                    joined = true;
                }
                MOON => (l.nasal, l.unwritten) = (true, false),
                DOT => (l.dot, l.unwritten) = (true, false),
                'ः' => l.unwritten = false,
                _ => {}
            }
        }
        i += 1;
    }
    drop_unsaid(&mut all);
    for i in 0..all.len() {
        // a short vowel before h opens: कहना, शहर
        let next_h = all.get(i + 1).is_some_and(|n| {
            n.before == ["h"] && (n.vowel.is_none() || (n.vowel == Some("ə") && i + 2 < all.len()))
        });
        if next_h && all[i].vowel == Some("ə") {
            all[i].vowel = Some("ɛ");
        }
    }
    let stressed = stress(&all);
    let mut out = String::new();
    for (i, s) in all.iter().enumerate() {
        out.extend(s.before.iter().copied());
        if let Some(v) = s.vowel {
            if Some(i) == stressed {
                out.push('ˈ');
            }
            out.push_str(if Some(i) == stressed && v == "ə" {
                "ʌ"
            } else {
                v
            });
        }
        let next = all.get(i + 1).and_then(|n| n.before.first());
        let long = s.vowel.is_some_and(|v| v.ends_with('ː'));
        match next.filter(|_| s.dot).map(|n| nasal(n)) {
            Some(Some(n)) if !long => out.push_str(n),
            _ if s.dot || s.nasal => out.push(NASAL),
            _ => {}
        }
    }
    out
}

/// The nasal said in the same place as the consonant after it.
fn nasal(next: &str) -> Option<&'static str> {
    Some(match next.chars().next()? {
        'k' | 'ɡ' | 'q' | 'x' | 'ɣ' => "ŋ",
        'ʧ' | 'ʤ' => "ɲ",
        'ʈ' | 'ɖ' => "ɳ",
        't' | 'd' | 'n' | 's' | 'z' | 'l' | 'ɾ' => "n",
        'p' | 'b' | 'm' | 'f' => "m",
        _ => return None,
    })
}

/// Short vowels nobody says: the last one of a word, and one between two consonants that each have a vowel of their
/// own on the other side, from the end of the word back (सड़कें, not सड़अकें).
fn drop_unsaid(all: &mut [Syllable]) {
    let n = all.len();
    if n < 2 {
        return;
    }
    let hard = |s: &Syllable| {
        s.before.len() > 1 && matches!(s.before.last(), Some(&("j" | "ɾ" | "ʋ" | "l" | "n" | "m")))
    };
    if all[n - 1].unwritten && !hard(&all[n - 1]) {
        all[n - 1].vowel = None;
    }
    for i in (1..n - 1).rev() {
        let next = &all[i + 1];
        let open = next.vowel.is_some() && next.before.len() == 1;
        if all[i].unwritten && all[i].before.len() == 1 && all[i - 1].vowel.is_some() && open {
            all[i].vowel = None;
        }
    }
}

/// Which syllable is stressed: the heaviest, the last such one but for the word's own last, which must be heavier.
fn stress(all: &[Syllable]) -> Option<usize> {
    let said: Vec<usize> = (0..all.len()).filter(|i| all[*i].vowel.is_some()).collect();
    let weight = |i: usize| {
        let long = all[i].vowel.is_some_and(|v| v.ends_with('ː'));
        let shut = all
            .get(i + 1)
            .is_some_and(|n| n.vowel.is_none() || n.before.len() > 1 || (all[i].dot && !long));
        1 + usize::from(long) + usize::from(shut)
    };
    let (last, rest) = said.split_last()?;
    let best = rest.iter().copied().max_by_key(|i| weight(*i));
    match best {
        Some(b) if weight(b) >= weight(*last) => Some(b),
        _ => Some(*last),
    }
}

const NUMBERS: [&str; 100] = [
    "शून्य",
    "एक",
    "दो",
    "तीन",
    "चार",
    "पाँच",
    "छह",
    "सात",
    "आठ",
    "नौ",
    "दस",
    "ग्यारह",
    "बारह",
    "तेरह",
    "चौदह",
    "पंद्रह",
    "सोलह",
    "सत्रह",
    "अठारह",
    "उन्नीस",
    "बीस",
    "इक्कीस",
    "बाईस",
    "तेईस",
    "चौबीस",
    "पच्चीस",
    "छब्बीस",
    "सत्ताईस",
    "अट्ठाईस",
    "उनतीस",
    "तीस",
    "इकतीस",
    "बत्तीस",
    "तैंतीस",
    "चौंतीस",
    "पैंतीस",
    "छत्तीस",
    "सैंतीस",
    "अड़तीस",
    "उनतालीस",
    "चालीस",
    "इकतालीस",
    "बयालीस",
    "तैंतालीस",
    "चौवालीस",
    "पैंतालीस",
    "छियालीस",
    "सैंतालीस",
    "अड़तालीस",
    "उनचास",
    "पचास",
    "इक्यावन",
    "बावन",
    "तिरपन",
    "चौवन",
    "पचपन",
    "छप्पन",
    "सत्तावन",
    "अट्ठावन",
    "उनसठ",
    "साठ",
    "इकसठ",
    "बासठ",
    "तिरसठ",
    "चौंसठ",
    "पैंसठ",
    "छियासठ",
    "सड़सठ",
    "अड़सठ",
    "उनहत्तर",
    "सत्तर",
    "इकहत्तर",
    "बहत्तर",
    "तिहत्तर",
    "चौहत्तर",
    "पचहत्तर",
    "छिहत्तर",
    "सतहत्तर",
    "अठहत्तर",
    "उनासी",
    "अस्सी",
    "इक्यासी",
    "बयासी",
    "तिरासी",
    "चौरासी",
    "पचासी",
    "छियासी",
    "सत्तासी",
    "अट्ठासी",
    "नवासी",
    "नब्बे",
    "इक्यानवे",
    "बानवे",
    "तिरानवे",
    "चौरानवे",
    "पचानवे",
    "छियानवे",
    "सत्तानवे",
    "अट्ठानवे",
    "निन्यानवे",
];

/// A whole number in words, counted in hundreds, thousands, lakhs and crores.
fn whole(n: u64, out: &mut Vec<&'static str>) {
    for (size, name) in [
        (10_000_000, "करोड़"),
        (100_000, "लाख"),
        (1000, "हज़ार"),
        (100, "सौ"),
    ] {
        if n >= size {
            whole(n / size, out);
            out.push(name);
            if !n.is_multiple_of(size) {
                whole(n % size, out);
            }
            return;
        }
    }
    out.push(NUMBERS[n as usize]);
}

fn number(s: &str) -> Vec<&'static str> {
    let mut out = Vec::new();
    let digits = |s: &str, out: &mut Vec<_>| {
        out.extend(
            s.bytes()
                .filter(u8::is_ascii_digit)
                .map(|b| NUMBERS[usize::from(b - b'0')]),
        );
    };
    if let Some((h, m)) = s.split_once(':') {
        // साढ़े दस: half past, with words of its own for half past one and two
        match (h, m) {
            ("1" | "01", "30") => out.push("डेढ़"),
            ("2" | "02", "30") => out.push("ढाई"),
            (h, m) => {
                if m == "30" {
                    out.push("साढ़े");
                }
                out.extend(number(
                    h.strip_prefix('0').filter(|h| !h.is_empty()).unwrap_or(h),
                ));
                if m != "30" && m != "00" {
                    out.push("बजकर");
                    out.extend(number(m.strip_prefix('0').unwrap_or(m)));
                    out.push("मिनट");
                }
            }
        }
        return out;
    }
    let s = s.replace(',', "");
    let (w, f) = s
        .split_once('.')
        .map_or((s.as_str(), None), |(w, f)| (w, Some(f)));
    match w.parse::<u64>() {
        Ok(n) if w.len() < 13 && (w.len() == 1 || !w.starts_with('0')) => whole(n, &mut out),
        _ => digits(w, &mut out),
    }
    if let Some(f) = f {
        out.push("दशमलव");
        digits(f, &mut out);
    }
    out
}

/// A line's words as sounds, and its marks. Words in Latin letters are said as English.
pub(crate) fn said(line: &str, english: &Dictionary) -> Vec<Said> {
    let c: Vec<char> = line
        .chars()
        .map(|c| match c {
            '०'..='९' => char::from(b'0' + (u32::from(c) - 0x966) as u8),
            c => c,
        })
        .collect();
    let mut out = Vec::new();
    let mut i = 0;
    let run = |from: usize, is: &dyn Fn(usize) -> bool| {
        (from..c.len()).find(|i| !is(*i)).unwrap_or(c.len())
    };
    while i < c.len() {
        let from = i;
        let hindi = |i: usize| {
            ('\u{900}'..='\u{963}').contains(&c[i]) || matches!(c[i], '\u{200C}' | '\u{200D}')
        };
        if c[i].is_ascii_digit() {
            i = run(i, &|i| {
                c[i].is_ascii_digit()
                    || (matches!(c[i], '.' | ',' | ':')
                        && c.get(i + 1).is_some_and(char::is_ascii_digit))
            });
            let n: String = c[from..i].iter().collect();
            out.extend(number(&n).into_iter().map(|w| Said::word(word(w))));
        } else if hindi(i) {
            i = run(i, &hindi);
            let w: String = c[from..i].iter().collect();
            // (10:45 बजे: `बजकर 45 मिनट` has said it)
            if w != "बजे" || out.last() != Some(&Said::word(word("मिनट"))) {
                out.push(Said::word(word(&w)));
            }
        } else if c[i].is_alphabetic() {
            i = run(i, &|i| c[i].is_alphabetic() && !hindi(i));
            out.push(Said::word(
                english.word(&c[from..i].iter().collect::<String>()),
            ));
        } else {
            match c[i] {
                '।' | '॥' => out.push(Said::Mark('.')),
                '%' => out.push(Said::word(word("प्रतिशत"))),
                '₹' => out.push(Said::word(word("रुपये"))),
                m => out.extend(Said::mark(m)),
            }
            i += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_as_they_are_said() {
        for (w, s) in [
            ("नमस्ते", "nəmˈʌsteː"),
            ("मेरा", "mˈeːɾaː"),
            ("नाम", "nˈaːm"),
            ("हिंदी", "hˈɪndiː"),
            ("हैं", "hˈɛː\u{303}"),
            ("सड़कें", "sˈʌɽkeː\u{303}"),
            ("लड़का", "lˈʌɽkaː"),
            ("ज़रूर", "zəɾˈuːɾ"),
            ("कहना", "kˈɛhnaː"),
            ("ज्ञान", "ɡjˈaːn"),
            ("मित्र", "mˈɪtɾə"),
        ] {
            assert_eq!(word(w), s, "{w}");
        }
    }

    #[test]
    fn numbers_are_said_in_words() {
        assert_eq!(number("2026"), ["दो", "हज़ार", "छब्बीस"]);
        assert_eq!(number("1,50,000"), ["एक", "लाख", "पचास", "हज़ार"]);
        assert_eq!(number("3.14"), ["तीन", "दशमलव", "एक", "चार"]);
        assert_eq!(number("10:30"), ["साढ़े", "दस"]);
        assert_eq!(number("9:05"), ["नौ", "बजकर", "पाँच", "मिनट"]);
        assert_eq!(number("007"), ["शून्य", "शून्य", "सात"]);
    }
}
