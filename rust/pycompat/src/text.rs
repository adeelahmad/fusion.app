//! What Python's str methods know about characters: whitespace (`isspace`), decimal digits, what
//! `isprintable` accepts, and the quoting `repr()` gives a string.

use crate::tables::{ALNUM, ALPHA, DIGIT_ZEROS, OTHER_DIGITS, SPACES, TITLE, UNPRINTABLE};
use unicode_normalization::UnicodeNormalization;

fn in_ranges(table: &[(u32, u32)], ch: char) -> bool {
    let cp = ch as u32;
    let i = table.partition_point(|&(lo, _)| lo <= cp);
    i.checked_sub(1)
        .and_then(|i| table.get(i))
        .is_some_and(|&(lo, hi)| lo <= cp && cp <= hi)
}

/// `ch.isalpha()`: categories Lu, Ll, Lt, Lm, Lo (Unicode 14, Python 3.11's).
pub fn is_alpha(ch: char) -> bool {
    in_ranges(ALPHA, ch)
}

/// `ch.isalnum()`: letters and every kind of number.
pub fn is_alnum(ch: char) -> bool {
    in_ranges(ALNUM, ch)
}

/// `ch.isdecimal()`.
pub fn is_decimal(ch: char) -> bool {
    decimal_value(ch).is_some()
}

/// What `re`'s `\w` takes: `isalnum()` or `_`.
pub fn is_word(ch: char) -> bool {
    ch == '_' || is_alnum(ch)
}

/// `str.splitlines()`: lines without their ends; `\r\n`, `\n`, `\r`, `\v`, `\f`, `\x1c` to `\x1e`,
/// `\x85`, `\u2028` and `\u2029` each end a line.
pub fn splitlines(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut it = s.char_indices().peekable();
    while let Some((i, c)) = it.next() {
        let ends = matches!(
            c,
            '\n' | '\r'
                | '\x0b'
                | '\x0c'
                | '\x1c'
                | '\x1d'
                | '\x1e'
                | '\u{85}'
                | '\u{2028}'
                | '\u{2029}'
        );
        if ends {
            out.push(&s[start..i]);
            let mut next = i + c.len_utf8();
            if c == '\r'
                && let Some(&(j, '\n')) = it.peek()
            {
                it.next();
                next = j + 1;
            }
            start = next;
        }
    }
    if start < s.len() {
        out.push(&s[start..]);
    }
    out
}

/// `str.upper()`.
pub fn upper(s: &str) -> String {
    s.to_uppercase()
}

/// `unicodedata.normalize("NFKD", s)`.
pub fn nfkd(s: &str) -> String {
    s.nfkd().collect()
}

/// `unicodedata.normalize("NFKC", s)`.
pub fn nfkc(s: &str) -> String {
    s.nfkc().collect()
}

/// `unicodedata.normalize("NFC", s)`.
pub fn nfc(s: &str) -> String {
    s.nfc().collect()
}

/// The other way to write a word with a dotted letter of Gurmukhi or Devanagari (ਸ਼, ਫ਼, ज़): the letter and its dot as one
/// character, as some keyboards type it, or as two, as text is normalized. They look the same, and a search must
/// find both. `None` when the word has no such letter.
pub fn other_spelling(s: &str) -> Option<String> {
    const DOTTED: [char; 14] = [
        '\u{0958}', '\u{0959}', '\u{095A}', '\u{095B}', '\u{095C}', '\u{095D}', '\u{095E}',
        '\u{095F}', '\u{0A33}', '\u{0A36}', '\u{0A59}', '\u{0A5A}', '\u{0A5B}', '\u{0A5E}',
    ];
    if s.contains(DOTTED) {
        return Some(nfc(s));
    }
    if !s.contains(['\u{093C}', '\u{0A3C}']) {
        return None;
    }
    let one = DOTTED.iter().fold(s.to_string(), |t, c| {
        t.replace(&nfd(c.encode_utf8(&mut [0; 4])), c.encode_utf8(&mut [0; 4]))
    });
    (one != s).then_some(one)
}

/// `unicodedata.normalize("NFD", s)`.
pub fn nfd(s: &str) -> String {
    s.nfd().collect()
}

/// `unicodedata.combining(ch)`: the canonical combining class.
pub fn combining(ch: char) -> u8 {
    unicode_normalization::char::canonical_combining_class(ch)
}

/// `ch.isspace()`.
pub fn is_space(ch: char) -> bool {
    SPACES.binary_search(&(ch as u32)).is_ok()
}

/// `str.strip()` with no arguments.
pub fn strip(s: &str) -> &str {
    s.trim_matches(is_space)
}

/// The value of a decimal digit of any script (`unicodedata.decimal`), as `int()` reads it.
pub fn decimal_value(ch: char) -> Option<u32> {
    let cp = ch as u32;
    let i = DIGIT_ZEROS.partition_point(|&z| z <= cp);
    let zero = *DIGIT_ZEROS.get(i.checked_sub(1)?)?;
    (cp - zero < 10).then_some(cp - zero)
}

/// `ch.isdigit()`: the decimal digits and the other digits (superscripts, circled, ...).
pub fn is_digit(ch: char) -> bool {
    if decimal_value(ch).is_some() {
        return true;
    }
    let cp = ch as u32;
    let i = OTHER_DIGITS.partition_point(|&(lo, _)| lo <= cp);
    i.checked_sub(1)
        .and_then(|i| OTHER_DIGITS.get(i))
        .is_some_and(|&(lo, hi)| lo <= cp && cp <= hi)
}

/// `s.isdigit()`: not empty, every character a digit.
pub fn str_is_digit(s: &str) -> bool {
    !s.is_empty() && s.chars().all(is_digit)
}

/// `s.split()`: the words between runs of whitespace.
pub fn split_words(s: &str) -> Vec<&str> {
    s.split(is_space).filter(|w| !w.is_empty()).collect()
}

/// `repr(b)` of bytes: `b'...'`, double quotes when the bytes hold a single quote and no double one.
pub fn bytes_repr(b: &[u8]) -> String {
    let quote = if b.contains(&b'\'') && !b.contains(&b'"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::with_capacity(b.len() + 3);
    out.push('b');
    out.push(quote);
    for &c in b {
        match c {
            b'\\' => out.push_str("\\\\"),
            b'\t' => out.push_str("\\t"),
            b'\n' => out.push_str("\\n"),
            b'\r' => out.push_str("\\r"),
            c if char::from(c) == quote => {
                out.push('\\');
                out.push(char::from(c));
            }
            0x20..=0x7e => out.push(char::from(c)),
            c => out.push_str(&format!("\\x{c:02x}")),
        }
    }
    out.push(quote);
    out
}

/// `bytes.fromhex(s)`: pairs of hex digits, ASCII whitespace allowed before each pair.
pub fn fromhex(s: &str) -> Result<Vec<u8>, String> {
    let chars: Vec<char> = s.chars().collect();
    let bad = |at: usize| {
        format!("ValueError: non-hexadecimal number found in fromhex() arg at position {at}")
    };
    // (text with anything but ASCII is refused at its first such character, as CPython does)
    if let Some(at) = chars.iter().position(|c| !c.is_ascii()) {
        return Err(bad(at));
    }
    let hex = |c: Option<&char>| c.and_then(|c| c.to_digit(16));
    let mut out = Vec::with_capacity(chars.len() / 2);
    let mut i = 0;
    while i < chars.len() {
        if matches!(chars[i], ' ' | '\t' | '\n' | '\r' | '\x0b' | '\x0c') {
            i += 1;
            continue;
        }
        let top = hex(chars.get(i)).ok_or_else(|| bad(i))?;
        let bot = hex(chars.get(i + 1)).ok_or_else(|| bad(i + 1))?;
        out.push((top * 16 + bot) as u8);
        i += 2;
    }
    Ok(out)
}

/// `ch.isprintable()`.
pub fn is_printable(ch: char) -> bool {
    let cp = ch as u32;
    let i = UNPRINTABLE.partition_point(|&(lo, _)| lo <= cp);
    match i.checked_sub(1).and_then(|i| UNPRINTABLE.get(i)) {
        Some(&(lo, hi)) => !(lo <= cp && cp <= hi),
        None => true,
    }
}

/// `str.lower()`.
pub fn lower(s: &str) -> String {
    s.to_lowercase()
}

/// `str.casefold()`: full case folding (sz as ss, every sigma as sigma, ...).
pub fn casefold(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        let cp = u32::from(ch);
        match crate::tables::CASEFOLD.binary_search_by_key(&cp, |&(c, _)| c) {
            Ok(i) => out.push_str(crate::tables::CASEFOLD[i].1),
            Err(_) => out.extend(ch.to_lowercase()),
        }
    }
    out
}

/// `unicodedata.category(c) == "Mn"`: a nonspacing mark.
pub fn is_mark_nonspacing(ch: char) -> bool {
    let cp = u32::from(ch);
    crate::tables::MARK_NONSPACING
        .binary_search_by(|&(a, b)| {
            if cp < a {
                std::cmp::Ordering::Greater
            } else if cp > b {
                std::cmp::Ordering::Less
            } else {
                std::cmp::Ordering::Equal
            }
        })
        .is_ok()
}

/// A character in title case, as `str.capitalize` puts the first one.
pub fn title_char(ch: char) -> String {
    let cp = u32::from(ch);
    match TITLE.binary_search_by_key(&cp, |&(c, _)| c) {
        Ok(i) => TITLE[i].1.to_string(),
        Err(_) => ch.to_uppercase().collect(),
    }
}

/// A titlecase letter (category Lt): cased, but neither upper nor lower case.
pub fn is_titlecase(c: char) -> bool {
    matches!(
        u32::from(c),
        0x1C5 | 0x1C8 | 0x1CB | 0x1F2 | 0x1F88..=0x1F8F | 0x1F98..=0x1F9F | 0x1FA8..=0x1FAF | 0x1FBC | 0x1FCC | 0x1FFC
    )
}

/// `str.isupper()`: some cased character, and none lower or title case.
pub fn is_upper_str(w: &str) -> bool {
    let mut cased = false;
    for c in w.chars() {
        if c.is_lowercase() || is_titlecase(c) {
            return false;
        }
        if c.is_uppercase() {
            cased = true;
        }
    }
    cased
}

/// `str.title()`: each run of cased letters starts in title case and goes on in lower case.
pub fn title(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_cased = false;
    for c in s.chars() {
        let cased = c.is_uppercase() || c.is_lowercase() || is_titlecase(c);
        if prev_cased {
            out.extend(c.to_lowercase());
        } else {
            out.push_str(&title_char(c));
        }
        prev_cased = cased;
    }
    out
}

/// `str.capitalize()`: the first character in title case, the rest lower case (a final sigma
/// knows the letters before it).
pub fn capitalize(s: &str) -> String {
    let mut chars = s.chars();
    let Some(first) = chars.next() else {
        return String::new();
    };
    let low = s.to_lowercase();
    let first_low: String = first.to_lowercase().collect();
    let mut out = title_char(first);
    out.push_str(&low[first_low.len()..]);
    out
}

/// `repr(s)`: single quotes unless the text has a single quote and no double one; backslash escapes
/// for the quote, backslashes, `\t \n \r` and what isn't printable.
pub fn str_repr(s: &str) -> String {
    let quote = if s.contains('\'') && !s.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::with_capacity(s.len() + 2);
    out.push(quote);
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c if (c as u32) < 0x20 || c as u32 == 0x7f => {
                out.push_str(&format!("\\x{:02x}", c as u32))
            }
            c if (c as u32) < 0x80 || is_printable(c) => out.push(c),
            c if (c as u32) <= 0xff => out.push_str(&format!("\\x{:02x}", c as u32)),
            c if (c as u32) <= 0xffff => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push_str(&format!("\\U{:08x}", c as u32)),
        }
    }
    out.push(quote);
    out
}

/// `html.escape(s, quote)`.
pub fn html_escape(s: &str, quote: bool) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' if quote => out.push_str("&quot;"),
            '\'' if quote => out.push_str("&#x27;"),
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn title_as_python() {
        // python3.11: each pair is (text, text.title())
        for (t, want) in [
            ("lahore city", "Lahore City"),
            ("o'neil and 1st", "O'Neil And 1St"),
            ("hina BAJWA", "Hina Bajwa"),
            ("ǆungla", "ǅungla"),
            ("ǅx", "ǅx"),
            ("", ""),
        ] {
            assert_eq!(title(t), want, "{t}");
        }
    }

    #[test]
    fn a_dotted_letter_is_written_two_ways() {
        let one = "\u{0A36}ਾਮ";
        let two = "\u{0A38}\u{0A3C}ਾਮ";
        assert_eq!(other_spelling(one).as_deref(), Some(two));
        assert_eq!(other_spelling(two).as_deref(), Some(one));
        assert_eq!(other_spelling("ਮੀਂਹ"), None);
        assert_eq!(other_spelling("café"), None);
    }

    #[test]
    fn capitalize_as_python() {
        // python3.11: each pair is (text, text.capitalize())
        for (t, want) in [
            ("ΑΣ", "Ας"),
            ("ßa", "Ssa"),
            ("ǆemal", "ǅemal"),
            ("აბგ", "აბგ"),
            ("hELLO wORLD", "Hello world"),
            ("İSTANBUL", "İstanbul"),
            ("ﬁre", "Fire"),
            ("ΣΑΣ ΑΣ", "Σας ας"),
            ("", ""),
        ] {
            assert_eq!(capitalize(t), want, "{t}");
        }
    }

    #[test]
    fn whitespace_digits_and_repr() {
        assert!(is_space('\u{1c}') && is_space('\u{3000}') && !is_space('\u{200b}'));
        assert_eq!(strip("\u{2003}4\u{3000}"), "4");
        assert_eq!(decimal_value('٤'), Some(4));
        assert_eq!(decimal_value('a'), None);
        assert!(
            is_digit('²') && is_digit('٣') && is_digit('①') && !is_digit('½') && !is_digit('Ⅷ')
        );
        assert_eq!(split_words("\u{a0}a  b\tc\u{3000}"), vec!["a", "b", "c"]);
        assert_eq!(bytes_repr(b"\x00a'\\"), "b\"\\x00a'\\\\\"");
        assert_eq!(fromhex(" 00ff 10").unwrap(), vec![0, 255, 16]);
        assert!(fromhex("0 0").is_err() && fromhex("0g").is_err() && fromhex("abc").is_err());
        assert_eq!(str_repr("it's"), "\"it's\"");
        assert_eq!(str_repr("say \"hi\" it's"), "'say \"hi\" it\\'s'");
        assert_eq!(
            str_repr("tab\there\u{7}é\u{200b}"),
            "'tab\\there\\x07é\\u200b'"
        );
    }
}
