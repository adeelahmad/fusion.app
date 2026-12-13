//! Python's `str` methods the translator's text handling relies on, with Python's idea of whitespace:
//! `str.isspace` and a `re` `\s` on a str are Rust's `char::is_whitespace` plus the four ASCII
//! separators U+001C to U+001F (bidirectional class B or S), which Python counts and Rust doesn't.

/// `c.isspace()`, and what `\s` matches in a Python str pattern.
pub fn is_space(c: char) -> bool {
    c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)
}

/// `s.strip()`.
pub fn strip(s: &str) -> &str {
    s.trim_matches(is_space)
}

/// `s.split()`: the runs of non-whitespace, empty ones left out.
pub fn split(s: &str) -> impl Iterator<Item = &str> {
    s.split(is_space).filter(|w| !w.is_empty())
}

/// `s.strip(chars)`.
pub fn strip_chars<'a>(s: &'a str, chars: &str) -> &'a str {
    s.trim_matches(|c| chars.contains(c))
}

/// `s.lower()`: the full Unicode mapping (one letter can become two), final sigma included.
pub fn lower(s: &str) -> String {
    s.to_lowercase()
}

/// `re.sub(r'\s+', ' ', s)`: each run of whitespace as one space.
pub fn squeeze_spaces(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_space = false;
    for c in s.chars() {
        if is_space(c) {
            if !in_space {
                out.push(' ');
            }
            in_space = true;
        } else {
            out.push(c);
            in_space = false;
        }
    }
    out
}

/// Python's `round(x, ndigits)` for a float: the decimal closest to the value's exact binary expansion,
/// read back as the nearest float.
pub fn round_to(x: f64, ndigits: usize) -> f64 {
    if !x.is_finite() {
        return x;
    }
    format!("{x:.ndigits$}").parse().unwrap_or(x)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whitespace_is_pythons() {
        for c in [
            '\t', '\n', '\u{b}', '\u{c}', '\r', ' ', '\u{1c}', '\u{1f}', '\u{85}', '\u{a0}',
            '\u{2028}', '\u{3000}',
        ] {
            assert!(is_space(c), "{:?}", c);
        }
        for c in ['\u{200b}', '\u{180e}', '\u{feff}', 'a', '\u{0}'] {
            assert!(!is_space(c), "{:?}", c);
        }
        assert_eq!(strip("\u{1c} a b \u{a0}"), "a b");
        assert_eq!(
            split(" a\u{1f}b  c ").collect::<Vec<_>>(),
            vec!["a", "b", "c"]
        );
        assert_eq!(strip_chars("((wo!?\"", ".,!?;:\"'()"), "wo");
        assert_eq!(squeeze_spaces(" a \t\n b "), " a b ");
        assert_eq!(lower("ΑΣ ΣΑΣ İ"), "ας σας i\u{307}");
    }

    #[test]
    fn round_is_pythons() {
        assert_eq!(round_to(0.0000625, 6), 0.000063);
        assert_eq!(round_to(1800.010625, 6), 1800.010625);
        assert_eq!(round_to(13.46 + 1e-12, 6), 13.46);
        assert_eq!(round_to(2.675, 2), 2.67);
        assert_eq!(round_to(0.5, 0), 0.0);
        assert_eq!(round_to(1.5, 0), 2.0);
    }
}
