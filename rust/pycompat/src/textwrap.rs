//! `textwrap.wrap` and `textwrap.fill` with TextWrapper's defaults (expand_tabs, replace_whitespace,
//! break_long_words, drop_whitespace, break_on_hyphens), as CPython 3.11 splits and wraps: what
//! argparse's help goes through.

const WHITESPACE: &str = "\t\n\x0b\x0c\r ";

fn wordsep() -> &'static crate::re::Re {
    crate::re!(
        r#"
        ( # any whitespace
          [\t\n\x0b\x0c\r\ ]+
        | # em-dash between words
          (?<=[\w!"'&.,?]) -{2,} (?=\w)
        | # word, possibly hyphenated
          [^\t\n\x0b\x0c\r\ ]+? (?:
            # hyphenated word
              -(?: (?<=[^\d\W]{2}-) | (?<=[^\d\W]-[^\d\W]-))
              (?= [^\d\W] -? [^\d\W])
            | # end of word
              (?=[\t\n\x0b\x0c\r\ ]|\Z)
            | # em-dash
              (?<=[\w!"'&.,?]) (?=-{2,}\w)
            )
        )"#,
        crate::re::VERBOSE
    )
}

/// `str.expandtabs(8)`.
fn expand_tabs(text: &str) -> String {
    let mut out = String::new();
    let mut col = 0;
    for c in text.chars() {
        match c {
            '\t' => {
                let n = 8 - col % 8;
                out.extend(std::iter::repeat_n(' ', n));
                col += n;
            }
            '\n' | '\r' => {
                out.push(c);
                col = 0;
            }
            _ => {
                out.push(c);
                col += 1;
            }
        }
    }
    out
}

fn len(s: &str) -> usize {
    s.chars().count()
}

fn blank(s: &str) -> bool {
    crate::text::strip(s).is_empty()
}

fn split_chunks(text: &str) -> Vec<String> {
    let munged: String = expand_tabs(text)
        .chars()
        .map(|c| if WHITESPACE.contains(c) { ' ' } else { c })
        .collect();
    wordsep()
        .split(&munged, 0)
        .into_iter()
        .flatten()
        .filter(|c| !c.is_empty())
        .collect()
}

fn handle_long_word(chunks: &mut [String], line: &mut Vec<String>, cur_len: usize, width: usize) {
    let space_left = if width < 1 {
        1
    } else {
        width.saturating_sub(cur_len)
    };
    let Some(chunk) = chunks.last_mut() else {
        return;
    };
    let chars: Vec<char> = chunk.chars().collect();
    let mut end = space_left.min(chars.len());
    if chars.len() > space_left {
        // break after the last hyphen, but only if there are non-hyphens before it
        let upto = space_left.min(chars.len());
        if let Some(h) = chars[..upto].iter().rposition(|c| *c == '-')
            && h > 0
            && chars[..h].iter().any(|c| *c != '-')
        {
            end = h + 1;
        }
    }
    line.push(chars[..end].iter().collect());
    *chunk = chars[end..].iter().collect();
}

/// `textwrap.wrap(text, width, initial_indent=..., subsequent_indent=...)`.
pub fn wrap(
    text: &str,
    width: usize,
    initial_indent: &str,
    subsequent_indent: &str,
) -> Vec<String> {
    let mut chunks = split_chunks(text);
    chunks.reverse();
    let mut lines: Vec<String> = Vec::new();
    while !chunks.is_empty() {
        let mut line: Vec<String> = Vec::new();
        let mut cur_len = 0;
        let indent = if lines.is_empty() {
            initial_indent
        } else {
            subsequent_indent
        };
        let room = width.saturating_sub(len(indent));
        if chunks.last().is_some_and(|c| blank(c)) && !lines.is_empty() {
            chunks.pop();
        }
        while let Some(c) = chunks.last() {
            let l = len(c);
            if cur_len + l <= room {
                cur_len += l;
                line.push(chunks.pop().unwrap_or_default());
            } else {
                break;
            }
        }
        if chunks.last().is_some_and(|c| len(c) > room) {
            handle_long_word(&mut chunks, &mut line, cur_len, room);
            cur_len = line.iter().map(|c| len(c)).sum();
        }
        if line.last().is_some_and(|c| blank(c))
            && let Some(c) = line.pop()
        {
            cur_len -= len(&c);
        }
        let _ = cur_len;
        if !line.is_empty() {
            lines.push(format!("{indent}{}", line.concat()));
        }
    }
    lines
}

/// `textwrap.fill(...)`.
pub fn fill(text: &str, width: usize, initial_indent: &str, subsequent_indent: &str) -> String {
    wrap(text, width, initial_indent, subsequent_indent).join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunks_as_python_splits_them() {
        assert_eq!(
            split_chunks("Look, goof-ball -- use the -b option!"),
            vec![
                "Look,", " ", "goof-", "ball", " ", "--", " ", "use", " ", "the", " ", "-b", " ",
                "option!"
            ]
        );
        assert_eq!(wrap("aaa bbb ccc", 7, "", ""), vec!["aaa bbb", "ccc"]);
        assert_eq!(wrap("abcdefghij", 4, "", ""), vec!["abcd", "efgh", "ij"]);
    }
}
