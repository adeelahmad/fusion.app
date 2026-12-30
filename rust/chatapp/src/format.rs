//! What the bot sends, as Telegram's HTML takes it (https://core.telegram.org/bots/api#html-style): text escaped
//! (`&`, `<`, `>`), a few tags (b, code, pre, a). Ask's answers are Markdown: they're turned into that HTML simply
//! (bold, headings, code, links that go somewhere, bullets) and cut to Telegram's 4096 characters a message on
//! paragraph and line boundaries.

/// Telegram's longest message (characters after the HTML is read; counted as UTF-16 code units to be safe).
pub const LIMIT: usize = 4096;
/// A piece of Markdown is cut at this, leaving room for a code fence closed and opened again.
const PIECE: usize = LIMIT - 96;

/// Text as Telegram's HTML takes it.
pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            c => out.push(c),
        }
    }
    out
}

/// A notification: its title in bold, then its body.
pub fn alert_html(title: &str, body: &str) -> String {
    let body = body.trim();
    if body.is_empty() {
        format!("<b>{}</b>", escape(title.trim()))
    } else {
        format!("<b>{}</b>\n{}", escape(title.trim()), escape(body))
    }
}

/// An approval request as HTML: a header, the question in bold, then what it says.
pub fn approval_html(title: &str, body: &str) -> String {
    let mut out = format!("🙋 <b>Approval needed</b>\n<b>{}</b>", escape(title.trim()));
    if !body.trim().is_empty() {
        out.push('\n');
        out.push_str(&escape(body.trim()));
    }
    out
}

/// Length as Telegram counts it.
pub fn utf16_len(text: &str) -> usize {
    text.encode_utf16().count()
}

/// The longest start of `text` that's at most `max` UTF-16 units (whole characters).
fn head_utf16(text: &str, max: usize) -> &str {
    let mut used = 0;
    for (i, c) in text.char_indices() {
        used += c.len_utf16();
        if used > max {
            return &text[..i];
        }
    }
    text
}

/// `text` cut into pieces of at most `max` UTF-16 units: between paragraphs where it can, else between lines,
/// else between words, else anywhere. Nothing is lost but the whitespace at the cuts.
pub fn split(text: &str, max: usize) -> Vec<String> {
    let max = max.max(16);
    let mut out: Vec<String> = Vec::new();
    let mut rest = text.trim();
    while !rest.is_empty() {
        if utf16_len(rest) <= max {
            out.push(rest.to_string());
            break;
        }
        let window = head_utf16(rest, max);
        // the last good place to cut in what fits: a blank line, a line's end, a space
        let cut = [window.rfind("\n\n"), window.rfind('\n'), window.rfind(' ')]
            .into_iter()
            .flatten()
            .find(|&at| at >= window.len() / 3)
            .unwrap_or(window.len());
        let cut = if cut == 0 {
            window
                .len()
                .max(rest.chars().next().map_or(1, char::len_utf8))
        } else {
            cut
        };
        let (piece, after) = rest.split_at(cut);
        let piece = piece.trim_end();
        if !piece.is_empty() {
            out.push(piece.to_string());
        }
        rest = after.trim_start();
    }
    out
}

/// Markdown cut into pieces that fit a message once made HTML: a code block cut in two is closed at the end of
/// the first piece and opened again at the start of the next.
pub fn pieces(markdown: &str) -> Vec<String> {
    pieces_of(markdown, PIECE)
}

/// [`pieces`] of at most `max` (and the few characters that close and open a fence).
pub fn pieces_of(markdown: &str, max: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut open = false;
    for piece in split(markdown, max) {
        let mut p = if open { format!("```\n{piece}") } else { piece };
        let fences = p
            .lines()
            .filter(|l| l.trim_start().starts_with("```"))
            .count();
        open = fences % 2 == 1;
        if open {
            p.push_str("\n```");
        }
        out.push(p);
    }
    out
}

/// Ask's Markdown as Telegram's HTML: `**bold**`, `# headings` (bold), `` `code` ``, fenced code, links to
/// http(s) addresses (others, as the app's own, keep their text), and `-`/`*` bullets as •. Everything else
/// stays as written, escaped; citations such as [#12 @ 00:03:21] read as they are.
pub fn markdown_html(markdown: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut code: Option<Vec<&str>> = None;
    for line in markdown.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") {
            match code.take() {
                Some(lines) => out.push(format!("<pre>{}</pre>", escape(&lines.join("\n")))),
                None => code = Some(Vec::new()),
            }
            continue;
        }
        if let Some(lines) = code.as_mut() {
            lines.push(line);
            continue;
        }
        let hashes = trimmed.bytes().take_while(|b| *b == b'#').count();
        if (1..=6).contains(&hashes) && trimmed[hashes..].starts_with(' ') {
            out.push(format!("<b>{}</b>", inline(trimmed[hashes..].trim(), true)));
            continue;
        }
        let indent = &line[..line.len() - trimmed.len()];
        if let Some(item) = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
        {
            out.push(format!("{indent}• {}", inline(item, false)));
            continue;
        }
        out.push(inline(line, false));
    }
    if let Some(lines) = code {
        out.push(format!("<pre>{}</pre>", escape(&lines.join("\n"))));
    }
    out.join("\n").trim().to_string()
}

/// A `[label](url)` at the start of `text`: the label, the address and what follows.
fn link(text: &str) -> Option<(&str, &str, &str)> {
    let rest = text.strip_prefix('[')?;
    let close = rest.find(']')?;
    let (label, after) = (&rest[..close], &rest[close + 1..]);
    let after = after.strip_prefix('(')?;
    let end = after.find(')')?;
    let url = after[..end].trim();
    (!label.is_empty() && !url.is_empty() && !url.contains(char::is_whitespace))
        .then(|| (label, url, &after[end + 1..]))
}

/// One line's inline Markdown as HTML (`in_bold`: already inside <b>, so `**` stays as it is, and so do backticks:
/// Telegram takes no code inside bold).
fn inline(text: &str, in_bold: bool) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        if c == '`'
            && !in_bold
            && let Some(end) = rest[1..].find('`')
            && end > 0
        {
            out.push_str(&format!("<code>{}</code>", escape(&rest[1..=end])));
            rest = &rest[end + 2..];
            continue;
        }
        if !in_bold
            && let Some(inner) = rest.strip_prefix("**")
            && let Some(end) = inner.find("**")
            && end > 0
        {
            out.push_str(&format!("<b>{}</b>", inline(&inner[..end], true)));
            rest = &inner[end + 2..];
            continue;
        }
        if c == '['
            && let Some((label, url, after)) = link(rest)
        {
            if url.starts_with("https://") || url.starts_with("http://") {
                out.push_str(&format!(
                    "<a href=\"{}\">{}</a>",
                    escape(url),
                    escape(label)
                ));
            } else {
                out.push_str(&escape(label));
            }
            rest = after;
            continue;
        }
        out.push_str(&escape(&rest[..c.len_utf8()]));
        rest = &rest[c.len_utf8()..];
    }
    out
}

/// A search hit's line (pytts's HTML: text escaped, the words found in `<mark>`) as Telegram's HTML: the words
/// found in bold, any other tag left out.
pub fn snippet_html(html: &str) -> String {
    let marked = html.replace("<mark>", "\u{2}").replace("</mark>", "\u{3}");
    let mut text = String::new();
    let mut rest = marked.as_str();
    while let Some(open) = rest.find('<') {
        text.push_str(&rest[..open]);
        rest = match rest[open..].find('>') {
            Some(close) => &rest[open + close + 1..],
            None => "",
        };
    }
    text.push_str(rest);
    let mut bold = false;
    let mut out = String::new();
    for c in unescape(&text).chars() {
        match c {
            '\u{2}' if !bold => {
                out.push_str("<b>");
                bold = true;
            }
            '\u{3}' if bold => {
                out.push_str("</b>");
                bold = false;
            }
            '\u{2}' | '\u{3}' => {}
            c => out.push_str(&escape(&c.to_string())),
        }
    }
    if bold {
        out.push_str("</b>");
    }
    out
}

/// The text of this module's HTML (its tags left out, its entities read back): what goes when Telegram can't
/// read the HTML.
pub fn strip(html: &str) -> String {
    let mut text = String::new();
    let mut rest = html;
    while let Some(open) = rest.find('<') {
        text.push_str(&rest[..open]);
        rest = match rest[open..].find('>') {
            Some(close) => &rest[open + close + 1..],
            None => "",
        };
    }
    text.push_str(rest);
    unescape(&text)
}

/// HTML's entities read back (the named ones Python's html.escape writes, and numbers).
fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        // (an entity is short: its `;` within the first 12 bytes, a byte index that's always a character's start)
        let Some(end) = rest.bytes().take(12).position(|b| b == b';') else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let name = &rest[1..end];
        let c = match name {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            n => n
                .strip_prefix("#x")
                .or_else(|| n.strip_prefix("#X"))
                .and_then(|h| u32::from_str_radix(h, 16).ok())
                .or_else(|| n.strip_prefix('#').and_then(|d| d.parse().ok()))
                .and_then(char::from_u32),
        };
        match c {
            Some(c) => {
                out.push(c);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// A time in a recording: 0:07, 12:03, 1:02:03.
pub fn clock(seconds: f64) -> String {
    let total = if seconds.is_finite() && seconds > 0.0 {
        seconds as u64
    } else {
        0
    };
    let (h, m, s) = (total / 3600, total / 60 % 60, total % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// A recording's date (seconds since 1970) as this computer's calendar has it.
pub fn date(seconds: f64) -> String {
    use chrono::TimeZone;
    if !seconds.is_finite() || seconds <= 0.0 {
        return String::new();
    }
    chrono::Local
        .timestamp_opt(seconds as i64, 0)
        .single()
        .map(|t| t.format("%Y-%m-%d").to_string())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_escaped_and_alerts_are_bold_titles() {
        assert_eq!(
            escape("a < b & \"c\" > d"),
            "a &lt; b &amp; &quot;c&quot; &gt; d"
        );
        assert_eq!(
            alert_html("<Budget> & co failed", "ffmpeg: <no audio>"),
            "<b>&lt;Budget&gt; &amp; co failed</b>\nffmpeg: &lt;no audio&gt;"
        );
        assert_eq!(alert_html("Done", "  "), "<b>Done</b>");
    }

    #[test]
    fn markdown_becomes_simple_html() {
        let md = "# Budget\n\nThe **contractor** quoted [#5 @ 00:00:02] a `12 lakh` sum.\n- one <thing>\n* two\n\
                  See [the docs](https://example.com/a?b=1&c=2) and [the call](/#/file/5?t=2).\n```\nlet x = a < b;\n```";
        let html = markdown_html(md);
        assert_eq!(
            html,
            "<b>Budget</b>\n\nThe <b>contractor</b> quoted [#5 @ 00:00:02] a <code>12 lakh</code> sum.\n• one &lt;thing&gt;\n\
             • two\nSee <a href=\"https://example.com/a?b=1&amp;c=2\">the docs</a> and the call.\n<pre>let x = a &lt; b;</pre>"
        );
        // Telegram takes no code inside bold: backticks there stay as they are
        assert_eq!(
            markdown_html("# The `config` file"),
            "<b>The `config` file</b>"
        );
        assert_eq!(
            markdown_html("**set `x`** then `y`"),
            "<b>set `x`</b> then <code>y</code>"
        );
        // what isn't Markdown it knows stays as written
        assert_eq!(
            markdown_html("2 * 3 ** 4 and a lone ` tick"),
            "2 * 3 ** 4 and a lone ` tick"
        );
        assert_eq!(
            markdown_html("```\nunclosed <code>"),
            "<pre>unclosed &lt;code&gt;</pre>"
        );
    }

    #[test]
    fn long_text_is_cut_on_paragraphs_then_lines() {
        let para = |n: usize| format!("Paragraph {n}. {}", "word ".repeat(150).trim_end());
        let text = (0..14).map(para).collect::<Vec<_>>().join("\n\n");
        assert!(text.len() > 10_000);
        let parts = split(&text, LIMIT);
        assert_eq!(
            parts.len(),
            3,
            "{:?}",
            parts.iter().map(|p| p.len()).collect::<Vec<_>>()
        );
        assert!(parts.iter().all(|p| utf16_len(p) <= LIMIT));
        assert!(
            parts
                .iter()
                .all(|p| p.starts_with("Paragraph ") && p.ends_with("word")),
            "cut between paragraphs"
        );
        assert_eq!(parts.join("\n\n"), text);
        // one long line: cut between words; no spaces at all: anywhere
        let line = "abc ".repeat(3000);
        let parts = split(&line, 1000);
        assert!(
            parts
                .iter()
                .all(|p| utf16_len(p) <= 1000 && p.ends_with("abc"))
        );
        assert_eq!(parts.join(" "), line.trim_end());
        let solid = "x".repeat(2500);
        assert_eq!(
            split(&solid, 1000)
                .iter()
                .map(String::len)
                .collect::<Vec<_>>(),
            vec![1000, 1000, 500]
        );
        // characters outside the BMP count twice, as Telegram counts them
        let faces = "😀".repeat(30);
        assert!(split(&faces, 20).iter().all(|p| utf16_len(p) <= 20));
        assert!(split("   ", 100).is_empty());
    }

    #[test]
    fn a_code_block_cut_in_two_stays_a_code_block() {
        let code = (0..400)
            .map(|i| format!("line {i} of the code"))
            .collect::<Vec<_>>()
            .join("\n");
        let md = format!("Before.\n\n```\n{code}\n```\n\nAfter.");
        let parts = pieces(&md);
        assert!(parts.len() >= 2);
        for p in &parts {
            assert_eq!(
                p.lines()
                    .filter(|l| l.trim_start().starts_with("```"))
                    .count()
                    % 2,
                0,
                "{p}"
            );
            let html = markdown_html(p);
            assert!(utf16_len(&html.replace("<pre>", "").replace("</pre>", "")) <= LIMIT);
        }
        assert!(parts[1].starts_with("```\n"));
    }

    #[test]
    fn search_lines_keep_their_marks_as_bold() {
        assert_eq!(
            snippet_html("go through the <mark>budget</mark> &amp; &#x27;plans&#x27;"),
            "go through the <b>budget</b> &amp; 'plans'"
        );
        assert_eq!(
            snippet_html("a &lt;b&gt; <i>x</i> <mark>open"),
            "a &lt;b&gt; x <b>open</b>"
        );
        assert_eq!(
            snippet_html("stray & and &bogus; text"),
            "stray &amp; and &amp;bogus; text"
        );
        assert_eq!(
            strip("<b>a &amp; b</b>\n<a href=\"x\">c</a> &#8220;d&#8221;"),
            "a & b\nc “d”"
        );
    }

    #[test]
    fn times_and_dates() {
        assert_eq!(clock(7.4), "0:07");
        assert_eq!(clock(723.0), "12:03");
        assert_eq!(clock(3723.0), "1:02:03");
        assert_eq!(clock(f64::NAN), "0:00");
        assert_eq!(date(0.0), "");
        assert_eq!(date(1_699_693_200.0).len(), 10);
    }
}
