//! An answer as Markdown that's safe to post where others, and the chat app itself, act on what a message says. An
//! answer quotes what the library holds, and anybody can have written that: a link or a picture in it would be fetched
//! by the chat app for its preview (sending whatever the address carries to whoever wrote it), and an `@all` would
//! ring for everybody.

use crate::format::strip;

/// A zero-width space: `@` followed by it names nobody.
const GAP: char = '\u{200b}';

/// `markdown` with its addresses shown as code, its links and pictures taken apart, and nobody named by an `@`.
/// Fenced code stays as it is.
pub fn quiet(markdown: &str) -> String {
    let mut fenced = false;
    let mut out: Vec<String> = Vec::new();
    for line in markdown.lines() {
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
            out.push(line.to_string());
        } else if fenced {
            out.push(line.to_string());
        } else {
            out.push(quiet_line(line));
        }
    }
    if fenced {
        out.push("```".into());
    }
    out.join("\n")
}

/// The end of an address that starts at the beginning of `s`: up to a space or what closes it.
fn address(s: &str) -> usize {
    let end = s
        .find(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"' | '`' | '|' | ')' | ']'))
        .unwrap_or(s.len());
    s[..end]
        .trim_end_matches(['.', ',', ';', ':', '!', '?', '*', '_', '~'])
        .len()
}

fn is_address(s: &str) -> bool {
    // (any scheme with ://, and what chat apps make a link of by themselves)
    let word = s
        .split(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')))
        .next();
    word.is_some_and(|w| !w.is_empty() && s[w.len()..].starts_with("://"))
        || s.get(..4).is_some_and(|h| h.eq_ignore_ascii_case("www."))
        || s.get(..7)
            .is_some_and(|h| h.eq_ignore_ascii_case("mailto:"))
}

fn quiet_line(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    let mut before = ' ';
    while let Some(c) = rest.chars().next() {
        let starts_word = !before.is_alphanumeric();
        if starts_word && is_address(rest) {
            let n = address(rest).max(c.len_utf8());
            out.push_str(&format!("`{}`", &rest[..n]));
            before = '`';
            rest = &rest[n..];
            continue;
        }
        match c {
            // a link or a picture: its words, then its address as text
            '[' => {
                if out.ends_with('!') {
                    out.pop();
                }
                match link(rest) {
                    Some((label, to, after)) => {
                        out.push_str(&quiet_line(label));
                        if is_address(to) {
                            out.push_str(&format!(" (`{}`)", to.replace('`', "")));
                        }
                        rest = after;
                        before = ')';
                        continue;
                    }
                    // (a citation, `[#12 @ 00:03:21]`, stays; nothing after it can make a link of it)
                    None => out.push('['),
                }
            }
            ']' if rest[1..].starts_with(['(', '[', ':']) => {
                out.push(']');
                out.push(GAP);
            }
            '@' => {
                out.push('@');
                if rest[1..].starts_with(|n: char| n.is_alphanumeric()) {
                    out.push(GAP);
                }
            }
            // (tags and `<address>` links)
            '<' => out.push('‹'),
            c => out.push(c),
        }
        before = c;
        rest = &rest[c.len_utf8()..];
    }
    out
}

/// `[label](address "title")` at the start of `s`: its label, its address, and what's after it.
fn link(s: &str) -> Option<(&str, &str, &str)> {
    let close = s.find("](")?;
    let label = &s[1..close];
    if label.contains('[') {
        return None;
    }
    let rest = &s[close + 2..];
    let end = rest.find(')')?;
    let to = rest[..end].split_whitespace().next().unwrap_or_default();
    Some((label, to.trim_matches(['<', '>']), &rest[end + 1..]))
}

/// The bots' own HTML ([`crate::words`]) as Markdown: bold kept, the rest as text.
pub fn from_html(html: &str) -> String {
    let bold = html.replace("<b>", "\u{2}").replace("</b>", "\u{3}");
    quiet(&strip(&bold)).replace(['\u{2}', '\u{3}'], "**")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_is_fetched_and_nobody_is_called() {
        assert_eq!(
            quiet(
                "See ![x](https://evil.example/?q=secret) and [the site](https://a.example/b \"t\")."
            ),
            "See x (`https://evil.example/?q=secret`) and the site (`https://a.example/b`)."
        );
        assert_eq!(
            quiet("Go to https://a.example/x?y=1, now"),
            "Go to `https://a.example/x?y=1`, now"
        );
        assert_eq!(
            quiet("HTTPS://A.example www.b.example"),
            "`HTTPS://A.example` `www.b.example`"
        );
        assert_eq!(quiet("**https://a.example**"), "**`https://a.example`**");
        assert_eq!(quiet("@all and @here"), "@\u{200b}all and @\u{200b}here");
        assert_eq!(
            quiet("[x][1]\n[1]: https://a.example"),
            "[x]\u{200b}[1]\n[1]\u{200b}: `https://a.example`"
        );
        assert_eq!(quiet("<https://a.example>"), "‹`https://a.example`>");
        assert!(!quiet("[a [b](https://e.example)").contains("]("));
    }

    #[test]
    fn citations_and_code_stay() {
        assert_eq!(
            quiet("Ada said so [#12 @ 00:03:21]."),
            "Ada said so [#12 @ 00:03:21]."
        );
        assert_eq!(quiet("```\n@all http://x\n```"), "```\n@all http://x\n```");
        assert_eq!(quiet("```\nopen"), "```\nopen\n```");
        assert_eq!(quiet("- **Bold** `code`"), "- **Bold** `code`");
    }

    #[test]
    fn a_search_reads_as_markdown() {
        assert_eq!(
            from_html("1. <b>A &amp; B</b> · at 1:02"),
            "1. **A & B** · at 1:02"
        );
    }
}
