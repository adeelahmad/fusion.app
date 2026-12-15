//! What of an answer is said aloud: its words, not its Markdown, citations or code.

/// Markdown to speech: headings, emphasis, links and lists become plain sentences; citations such as
/// `[#12 @ 00:01:02]` or `[x12 p.3]`, code blocks, tables' rules and bare URLs are left out.
pub fn speakable(md: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut in_code = false;
    for line in md.lines() {
        let t = line.trim();
        if t.starts_with("```") || t.starts_with("~~~") {
            in_code = !in_code;
            continue;
        }
        if in_code || t.is_empty() {
            continue;
        }
        // a table's rule line, a horizontal rule
        if t.chars()
            .all(|c| matches!(c, '-' | '|' | ':' | ' ' | '=' | '*' | '_'))
        {
            continue;
        }
        let t = t.trim_start_matches('#').trim_start_matches('>').trim();
        let t = t
            .strip_prefix("- ")
            .or_else(|| t.strip_prefix("* "))
            .or_else(|| t.strip_prefix("+ "))
            .unwrap_or(t);
        let t = strip_number(t);
        let t = if t.starts_with('|') {
            // a table row: its cells, one after another
            t.split('|')
                .map(|c| inline(c.trim()))
                .filter(|c| !c.is_empty())
                .collect::<Vec<_>>()
                .join(", ")
        } else {
            inline(t)
        };
        let t = t.split_whitespace().collect::<Vec<_>>().join(" ");
        if t.is_empty() {
            continue;
        }
        let ends = t.ends_with(['.', '!', '?', ':', ';', ',']);
        out.push(if ends { t } else { format!("{t}.") });
    }
    out.join(" ")
}

/// "1. " or "12) " at a line's start.
fn strip_number(t: &str) -> &str {
    let digits = t.chars().take_while(char::is_ascii_digit).count();
    if digits > 0 && digits < 4 {
        let rest = &t[digits..];
        if let Some(r) = rest.strip_prefix(". ").or_else(|| rest.strip_prefix(") ")) {
            return r;
        }
    }
    t
}

/// Links to their words, citations and URLs out, emphasis and code marks off.
fn inline(t: &str) -> String {
    let chars: Vec<char> = t.chars().collect();
    let mut out = String::with_capacity(t.len());
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '!' && chars.get(i + 1) == Some(&'[') {
            // an image: its alt text
            i += 1;
            continue;
        }
        if c == '['
            && let Some(close) = chars[i + 1..].iter().position(|&x| x == ']')
        {
            {
                let inner: String = chars[i + 1..i + 1 + close].iter().collect();
                let after = i + 1 + close + 1;
                let mut next = after;
                if chars.get(after) == Some(&'(') {
                    if let Some(p) = chars[after..].iter().position(|&x| x == ')') {
                        next = after + p + 1;
                    }
                } else if is_citation(&inner) {
                    i = after;
                    continue;
                }
                out.push_str(&inner);
                i = next;
                continue;
            }
        }
        if matches!(c, '*' | '_' | '`' | '~') {
            // inside a word (snake_case, 2*3) it's text; around words it's emphasis or code
            let prev = i.checked_sub(1).and_then(|j| chars.get(j)).copied();
            let next = chars.get(i + 1).copied();
            let word = |x: Option<char>| x.is_some_and(char::is_alphanumeric);
            if !(c == '_' && word(prev) && word(next)) {
                i += 1;
                continue;
            }
        }
        out.push(c);
        i += 1;
    }
    out.split_whitespace()
        .filter(|w| !(w.starts_with("http://") || w.starts_with("https://")))
        .collect::<Vec<_>>()
        .join(" ")
}

/// `[#12 @ 00:01:02]`, `[x12 p.3]`, `[1]`, `[12, 14]`: a reference, not words.
fn is_citation(inner: &str) -> bool {
    let s = inner.trim();
    s.starts_with('#')
        || (s.starts_with('x') && s[1..].starts_with(|c: char| c.is_ascii_digit()))
        || (!s.is_empty()
            && s.chars()
                .all(|c| c.is_ascii_digit() || matches!(c, ',' | ' ' | '-')))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markdown_becomes_sentences_without_citations_or_code() {
        let md = "## What was decided\n\n- The launch moves to **March** [#12 @ 00:01:02]\n- Budget: `$40k` [x12 p.3]\n\n\
                  ```sql\nselect 1;\n```\n\nSee [the notes](https://example.com/n) or https://example.com.\n\n| a | b |\n|---|---|\n| 1 | 2 |";
        assert_eq!(
            speakable(md),
            "What was decided. The launch moves to March. Budget: $40k. See the notes or. a, b. 1, 2."
        );
    }

    #[test]
    fn numbered_lists_and_snake_case_keep_their_words() {
        assert_eq!(
            speakable("1. call speech_to_text\n2) then *wait*"),
            "call speech_to_text. then wait."
        );
    }
}
