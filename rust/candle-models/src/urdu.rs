//! The translator's urdu.py: Arabic-script Urdu canonicalised (`normalize_urdu`) and romanised word by
//! word from the mined map (roman_urdu_map.json), with a lossy letter-by-letter fallback for words the
//! map doesn't have. The model only ever saw Roman Urdu, so Urdu script goes through this first.

use std::collections::HashMap;
use std::path::Path;

use unicode_normalization::UnicodeNormalization;

use crate::pystr;
use crate::{Error, Result};

/// `_URDU_RANGE`: Arabic, Arabic Supplement, Arabic Extended-A and both presentation-form blocks.
pub fn is_urdu(c: char) -> bool {
    matches!(c,
        '\u{0600}'..='\u{06ff}'
        | '\u{0750}'..='\u{077f}'
        | '\u{08a0}'..='\u{08ff}'
        | '\u{fb50}'..='\u{fdff}'
        | '\u{fe70}'..='\u{feff}')
}

/// `_URDU_RUN.search(text)`: any Urdu letter in it.
pub fn has_urdu(text: &str) -> bool {
    text.chars().any(is_urdu)
}

/// `_STRIP_PATTERN`: harakat, superscript alef, tatweel, zero-width and bidi marks, the byte order mark.
fn stripped(c: char) -> bool {
    matches!(c, '\u{064b}'..='\u{0655}' | '\u{0670}' | '\u{0640}' | '\u{200b}'..='\u{200f}' | '\u{feff}')
}

/// `_TRANSLATION_TABLE`: Arabic code points folded to their Urdu ones, Arabic-Indic digits to ASCII,
/// Urdu punctuation to ASCII.
fn folded(c: char) -> Option<char> {
    Some(match c {
        '\u{060c}' => ',',        // ARABIC COMMA
        '\u{061b}' => ';',        // ARABIC SEMICOLON
        '\u{061f}' => '?',        // ARABIC QUESTION MARK
        '\u{0623}' => '\u{0627}', // ALEF WITH HAMZA ABOVE -> ALEF
        '\u{0625}' => '\u{0627}', // ALEF WITH HAMZA BELOW -> ALEF
        '\u{0629}' => '\u{06c3}', // TEH MARBUTA -> TEH MARBUTA GOAL
        '\u{0643}' => '\u{06a9}', // KAF -> KEHEH
        '\u{0647}' => '\u{06c1}', // HEH -> HEH GOAL
        '\u{0649}' => '\u{06cc}', // ALEF MAKSURA -> FARSI YEH
        '\u{064a}' => '\u{06cc}', // YEH -> FARSI YEH
        '\u{06d4}' => '.',        // ARABIC FULL STOP
        '\u{0660}'..='\u{0669}' => char::from(b'0' + (c as u32 - 0x0660) as u8),
        '\u{06f0}'..='\u{06f9}' => char::from(b'0' + (c as u32 - 0x06f0) as u8),
        _ => return None,
    })
}

/// `normalize_urdu(text)`: NFC, the marks taken out, the code points folded, whitespace runs as one
/// space, stripped.
pub fn normalize_urdu(text: &str) -> String {
    let folded: String = text
        .nfc()
        .filter(|&c| !stripped(c))
        .map(|c| folded(c).unwrap_or(c))
        .collect();
    pystr::strip(&pystr::squeeze_spaces(&folded)).to_string()
}

/// `_FALLBACK_CHARS`: a letter's Roman spelling when the map doesn't know the word.
fn fallback_char(c: char) -> Option<&'static str> {
    Some(match c {
        '\u{0622}' => "aa",                                       // ALEF WITH MADDA ABOVE
        '\u{0627}' | '\u{0639}' => "a",                           // ALEF, AIN
        '\u{0628}' => "b",                                        // BEH
        '\u{067e}' => "p",                                        // PEH
        '\u{062a}' | '\u{0637}' | '\u{0679}' => "t",              // TEH, TAH, TTEH
        '\u{062b}' | '\u{0633}' | '\u{0635}' => "s",              // THEH, SEEN, SAD
        '\u{062c}' => "j",                                        // JEEM
        '\u{0686}' => "ch",                                       // TCHEH
        '\u{062d}' | '\u{06be}' | '\u{06c1}' | '\u{06c3}' => "h", // HAH, HEH DOACHASHMEE, HEH GOAL, TEH MARBUTA GOAL
        '\u{062e}' => "kh",                                       // KHAH
        '\u{062f}' | '\u{0688}' => "d",                           // DAL, DDAL
        '\u{0630}' | '\u{0632}' | '\u{0636}' | '\u{0638}' => "z", // THAL, ZAIN, DAD, ZAH
        '\u{0631}' | '\u{0691}' => "r",                           // REH, RREH
        '\u{0698}' => "zh",                                       // JEH
        '\u{0634}' => "sh",                                       // SHEEN
        '\u{063a}' => "gh",                                       // GHAIN
        '\u{0641}' => "f",                                        // FEH
        '\u{0642}' => "q",                                        // QAF
        '\u{06a9}' => "k",                                        // KEHEH
        '\u{06af}' => "g",                                        // GAF
        '\u{0644}' => "l",                                        // LAM
        '\u{0645}' => "m",                                        // MEEM
        '\u{0646}' | '\u{06ba}' => "n",                           // NOON, NOON GHUNNA
        '\u{0624}' | '\u{0648}' => "o",                           // WAW WITH HAMZA ABOVE, WAW
        '\u{0626}' | '\u{06cc}' => "i",                           // YEH WITH HAMZA ABOVE, FARSI YEH
        '\u{06d2}' => "e",                                        // YEH BARREE
        '\u{0621}' => "",                                         // HAMZA
        _ => return None,
    })
}

/// `fallback_transliterate(word)`: letter by letter; anything the table lacks stays as it is.
pub fn fallback_transliterate(word: &str) -> String {
    let mut out = String::with_capacity(word.len());
    for c in word.chars() {
        match fallback_char(c) {
            Some(s) => out.push_str(s),
            None => out.push(c),
        }
    }
    out
}

/// `RomanUrduTransliterator`: the mined word map with the letter fallback.
#[derive(Debug, Clone, Default)]
pub struct Transliterator {
    word_map: HashMap<String, String>,
}

impl Transliterator {
    pub fn new(word_map: HashMap<String, String>) -> Transliterator {
        Transliterator { word_map }
    }

    /// The map in roman_urdu_map.json (one object: Urdu word to Roman spelling).
    pub fn load(path: &Path) -> Result<Transliterator> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| Error(format!("can't read {}: {e}", path.display())))?;
        let word_map = serde_json::from_str(&text)
            .map_err(|e| Error(format!("{} isn't a word map: {e}", path.display())))?;
        Ok(Transliterator { word_map })
    }

    /// `transliterate_word(word)`: one run of Urdu letters.
    pub fn transliterate_word(&self, word: &str) -> String {
        match self.word_map.get(word) {
            Some(roman) => roman.clone(),
            None => fallback_transliterate(word),
        }
    }

    /// `transliterate(text)`: each run of Urdu letters replaced, digits, Latin and punctuation kept.
    pub fn transliterate(&self, text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        let mut run = String::new();
        for c in text.chars() {
            if is_urdu(c) {
                run.push(c);
                continue;
            }
            if !run.is_empty() {
                out.push_str(&self.transliterate_word(&run));
                run.clear();
            }
            out.push(c);
        }
        if !run.is_empty() {
            out.push_str(&self.transliterate_word(&run));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalising_folds_strips_and_squeezes() {
        // KAF and YEH folded, a fatha and a zero-width joiner taken out, digits and the full stop to ASCII
        let text = "  \u{0643}\u{064a}\u{064e}\u{0627}\u{200d}  \u{06f2}\u{06f5}\u{06d4} ";
        assert_eq!(normalize_urdu(text), "\u{06a9}\u{06cc}\u{0627} 25.");
        // a decomposed alef with madda composes under NFC before the marks are taken out
        assert_eq!(normalize_urdu("\u{0627}\u{0653}"), "\u{0622}");
        assert_eq!(normalize_urdu("\u{1c}abc\u{a0}"), "abc");
    }

    #[test]
    fn the_map_then_the_fallback() {
        let aap = "\u{0622}\u{067e}";
        let kitab = "\u{06a9}\u{062a}\u{0627}\u{0628}";
        let t = Transliterator::new(HashMap::from([(aap.to_string(), "aap".to_string())]));
        assert_eq!(
            t.transliterate(&format!("{aap} {kitab}? 25 ok")),
            "aap ktab? 25 ok"
        );
        assert_eq!(
            fallback_transliterate("\u{0621}\u{0691}\u{0698}\u{0679}x\u{06d5}"),
            "rzhtx\u{06d5}"
        );
        assert!(has_urdu("hi \u{06c1}") && !has_urdu("hi"));
    }
}
