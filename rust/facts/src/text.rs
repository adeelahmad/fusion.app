//! Plain text helpers the models' answers are judged with: sentences, how alike two answers are, whether a passage is
//! English (the English models read it) or another language (the many-languages models do, ADR-132), and which
//! sentences are worth asking about.

/// The sentences of a text: byte ranges, split after `.`, `!` or `?` followed by a space, after a full stop or
/// question mark of another script (Urdu's `۔` and `؟`, the danda `।`, `。`, `？`, `！`), and at line breaks.
pub fn sentences(text: &str) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut start = 0usize;
    let mut it = text.char_indices().peekable();
    while let Some((k, c)) = it.next() {
        let next_blank = it.peek().is_none_or(|(_, n)| n.is_whitespace());
        let end_here = c == '\n'
            || (matches!(c, '.' | '!' | '?') && next_blank)
            || matches!(c, '۔' | '؟' | '।' | '॥' | '。' | '？' | '！');
        if end_here {
            let e = if c == '\n' { k } else { k + c.len_utf8() };
            push_trimmed(text, start, e, &mut out);
            start = k + c.len_utf8();
        }
    }
    push_trimmed(text, start, text.len(), &mut out);
    out
}

/// Whether a line ends as a question does, in any script.
pub fn is_question(s: &str) -> bool {
    s.trim_end().ends_with(['?', '؟', '？'])
}

/// How much a sentence of any language looks like it states something (0: not worth asking about): 4 to 60 words
/// (or 8 to 120 characters in a script written without spaces), more so with a number in it; a question isn't.
pub fn worth_any(sentence: &str) -> u32 {
    let s = sentence.trim();
    if is_question(s) {
        return 0;
    }
    let words = s.split_whitespace().count();
    let letters = s.chars().filter(|c| c.is_alphanumeric()).count();
    let fits = if words <= 2 {
        (8..=120).contains(&letters)
    } else {
        (4..=60).contains(&words)
    };
    if !fits {
        return 0;
    }
    if s.chars().any(char::is_numeric) {
        3
    } else {
        1
    }
}

fn push_trimmed(text: &str, s: usize, e: usize, out: &mut Vec<(usize, usize)>) {
    let Some(part) = text.get(s..e) else {
        return;
    };
    let lead = part.len() - part.trim_start().len();
    let trail = part.len() - part.trim_end().len();
    if part.trim().chars().filter(|c| c.is_alphanumeric()).count() >= 3 {
        out.push((s + lead, e - trail));
    }
}

fn words(s: &str) -> Vec<String> {
    s.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty() && !matches!(*w, "a" | "an" | "the"))
        .map(str::to_string)
        .collect()
}

/// How alike two answers are, by their words (SQuAD's F1): 0 to 1.
pub fn overlap(a: &str, b: &str) -> f64 {
    let (x, y) = (words(a), words(b));
    if x.is_empty() || y.is_empty() {
        return if x == y { 1.0 } else { 0.0 };
    }
    let mut left = y.clone();
    let mut same = 0usize;
    for w in &x {
        if let Some(k) = left.iter().position(|v| v == w) {
            left.swap_remove(k);
            same += 1;
        }
    }
    if same == 0 {
        return 0.0;
    }
    let p = same as f64 / x.len() as f64;
    let r = same as f64 / y.len() as f64;
    2.0 * p * r / (p + r)
}

const SMALL_WORDS: [&str; 30] = [
    "the", "a", "an", "and", "or", "of", "to", "in", "on", "at", "is", "are", "was", "were", "it",
    "that", "this", "for", "with", "as", "by", "from", "he", "she", "they", "we", "you", "not",
    "has", "have",
];

/// Whether a passage reads as English: most of its letters are a to z, and English's small words are among its words
/// (Urdu written in Latin letters isn't English).
pub fn english(text: &str) -> bool {
    let (mut all, mut latin) = (0usize, 0usize);
    for c in text.chars().filter(|c| c.is_alphabetic()) {
        all += 1;
        if c.is_ascii_alphabetic() {
            latin += 1;
        }
    }
    let ws = words(text);
    let small = ws
        .iter()
        .filter(|w| SMALL_WORDS.contains(&w.as_str()))
        .count()
        + text
            .split_whitespace()
            .filter(|w| matches!(w.to_lowercase().as_str(), "a" | "an" | "the"))
            .count();
    all >= 20 && latin * 10 >= all * 9 && small * 12 >= ws.len().max(1)
}

/// Whether any sentence of a passage is English (a recording's English translation may cover only some lines).
pub fn has_english(text: &str) -> bool {
    sentences(text)
        .into_iter()
        .any(|(s, e)| english(&text[s..e]))
}

/// How much a sentence looks like it states something (0: not worth asking about): a sentence of 5 to 45 words is,
/// more so with numbers, names or a date in it; a question, or a line of filler, isn't.
pub fn worth(sentence: &str) -> u32 {
    let s = sentence.trim();
    // a question, or a sentence with none of English's small words (another language among English lines)
    if s.ends_with('?')
        || !s.split(|c: char| !c.is_alphanumeric()).any(|w| {
            SMALL_WORDS.contains(&w.to_lowercase().as_str()) || w.eq_ignore_ascii_case("the")
        })
    {
        return 0;
    }
    let ws: Vec<&str> = s.split_whitespace().collect();
    if !(5..=45).contains(&ws.len()) {
        return 0;
    }
    let mut score = 1;
    if s.chars().any(|c| c.is_ascii_digit()) {
        score += 2;
    }
    // a capitalised word after the first: a name, a place, a month
    if ws.iter().skip(1).any(|w| {
        w.chars().next().is_some_and(char::is_uppercase)
            && w.chars().skip(1).any(char::is_lowercase)
    }) {
        score += 2;
    }
    if ws.iter().any(|w| {
        matches!(
            w.trim_matches(|c: char| !c.is_alphanumeric())
                .to_lowercase()
                .as_str(),
            "is" | "are"
                | "was"
                | "were"
                | "has"
                | "have"
                | "had"
                | "will"
                | "costs"
                | "cost"
                | "paid"
                | "made"
                | "born"
                | "lives"
                | "works"
                | "called"
                | "named"
                | "means"
        )
    }) {
        score += 1;
    }
    score
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sentences_are_split_where_they_end() {
        let t = "Ali paid the bank on Monday. It cost 400 rupees!\nThen they left.  ok";
        let s: Vec<&str> = sentences(t).into_iter().map(|(a, b)| &t[a..b]).collect();
        assert_eq!(
            s,
            [
                "Ali paid the bank on Monday.",
                "It cost 400 rupees!",
                "Then they left."
            ]
        );
        // a decimal point isn't an end
        assert_eq!(sentences("It was 3.5 metres long. Yes it was.").len(), 2);
    }

    #[test]
    fn other_scripts_end_their_sentences_too() {
        let t = "لاہور میں بارش ہوئی۔ علی نے بینک کو 400 روپے دیے۔ کیا وہ آیا؟";
        let s: Vec<&str> = sentences(t).into_iter().map(|(a, b)| &t[a..b]).collect();
        assert_eq!(
            s,
            [
                "لاہور میں بارش ہوئی۔",
                "علی نے بینک کو 400 روپے دیے۔",
                "کیا وہ آیا؟"
            ]
        );
        assert!(is_question("کیا وہ آیا؟") && is_question("Where? "));
        assert_eq!(worth_any("کیا وہ آیا؟"), 0);
        assert!(worth_any("علی نے بینک کو 400 روپے دیے۔") > worth_any("لاہور میں بارش ہوئی۔"));
        assert_eq!(worth_any("ok"), 0);
        assert!(worth_any("राम ने बैंक को चार सौ रुपये दिए।") > 0);
    }

    #[test]
    fn answers_overlap_by_their_words() {
        assert_eq!(overlap("the bank", "Bank"), 1.0);
        assert!(overlap("400 rupees", "rupees") > 0.6);
        assert_eq!(overlap("Monday", "the bank"), 0.0);
    }

    #[test]
    fn english_and_worth() {
        assert!(english(
            "The tower was finished in 1889 for the fair in Paris."
        ));
        assert!(!english(
            "mujhe pata hai, card bohat khoobsurat hai, Lahore wale ghar ka pata likha hai"
        ));
        assert!(!english(
            "ٹاور 1889 میں پیرس کے میلے کے لیے مکمل ہوا تھا اور بہت اونچا ہے"
        ));
        assert!(
            worth("The tower was finished in 1889 for the fair in Paris.")
                > worth("we went there and it was fine")
        );
        assert_eq!(worth("Where was it?"), 0);
        assert_eq!(worth("Yes ok."), 0);
        assert_eq!(
            worth("aur Sara ko bhi bata dena ke launch party ka card aa gaya hai"),
            0
        );
    }
}
