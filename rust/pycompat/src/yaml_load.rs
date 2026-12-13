//! `yaml.safe_load`, as PyYAML 6 reads YAML: YAML 1.1 types for plain scalars (`no` is False,
//! `1:30:00` is 5400, `0755` is 493, `2024-01-31` a date), merge keys, anchors, one document.
//! The syntax comes from saphyr-parser; the types from PyYAML's resolver and constructor.

use std::collections::HashMap;
use std::sync::LazyLock;

use num_bigint::BigInt;
use num_traits::Num;
use regex::Regex;
use saphyr_parser::{Event, Parser, ScalarStyle, ScanError, Span, Tag};

use crate::value::{Date, DateTime, Dict, Py};

/// Which PyYAML error a problem is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum YamlErrorKind {
    Reader,
    Scanner,
    Parser,
    Composer,
    Constructor,
    /// What a constructor raises that is not a YAML error (a date that doesn't exist).
    Value,
    /// `!!bool` on a word that isn't one.
    Key,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct YamlError {
    pub kind: YamlErrorKind,
    pub message: String,
}

impl YamlError {
    /// The Python exception class, as `module.Name`.
    pub fn python_type(&self) -> &'static str {
        match self.kind {
            YamlErrorKind::Reader => "yaml.reader.ReaderError",
            YamlErrorKind::Scanner => "yaml.scanner.ScannerError",
            YamlErrorKind::Parser => "yaml.parser.ParserError",
            YamlErrorKind::Composer => "yaml.composer.ComposerError",
            YamlErrorKind::Constructor => "yaml.constructor.ConstructorError",
            YamlErrorKind::Value => "ValueError",
            YamlErrorKind::Key => "KeyError",
        }
    }
}

impl std::fmt::Display for YamlError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

/// Messages saphyr's parser (not its scanner) gives: PyYAML raises ParserError for these.
const PARSER_PROBLEMS: [&str; 13] = [
    "a byte order mark must not appear inside a document",
    "did not find expected <document start>",
    "did not find expected <document-start>",
    "did not find expected <stream-start>",
    "duplicate version directive",
    "missing explicit document end marker before directive",
    "the TAG directive must only be given at most once per handle in the same document",
    "while parsing a block collection, did not find expected '-' indicator",
    "while parsing a block mapping, did not find expected key",
    "while parsing a flow mapping, did not find expected ',' or '}'",
    "while parsing a flow sequence, expected ',' or ']'",
    "while parsing a node, did not find expected node content",
    "unexpected eof",
];

thread_local! {
    /// The text being read (PyYAML's Reader buffer): the marks quote the line they point into.
    static BUFFER: std::cell::RefCell<Vec<char>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// PyYAML's line breaks (and the `\0` its buffer ends with).
fn is_break(c: char) -> bool {
    matches!(c, '\0' | '\r' | '\n' | '\u{85}' | '\u{2028}' | '\u{2029}')
}

/// Where (line from 1, column from 0) lands in the text, in characters (the end at most).
fn pointer_of(buf: &[char], line: usize, col: usize) -> usize {
    let (mut l, mut i) = (1, 0);
    while l < line && i < buf.len() {
        let c = buf[i];
        i += 1;
        if matches!(c, '\n' | '\u{85}' | '\u{2028}' | '\u{2029}')
            || (c == '\r' && buf.get(i) != Some(&'\n'))
        {
            l += 1;
        }
    }
    (i + col).min(buf.len())
}

/// The line and column (from 1, from 0) of a place in the text, as PyYAML's Reader counts them.
fn line_col(buf: &[char], pointer: usize) -> (usize, usize) {
    let (mut line, mut col) = (1, 0);
    for (i, &c) in buf.iter().take(pointer).enumerate() {
        if matches!(c, '\n' | '\u{85}' | '\u{2028}' | '\u{2029}')
            || (c == '\r' && buf.get(i + 1) != Some(&'\n'))
        {
            line += 1;
            col = 0;
        } else if c != '\u{feff}' {
            col += 1;
        }
    }
    (line, col)
}

/// `Mark.get_snippet()`: the line the mark points into (75 characters at most) and a caret under it.
fn snippet(buf: &[char], pointer: usize) -> String {
    let at = |k: usize| buf.get(k).copied().unwrap_or('\0');
    let half = 75.0 / 2.0 - 1.0;
    let (mut head, mut start) = ("", pointer);
    while start > 0 && !is_break(at(start - 1)) {
        start -= 1;
        if (pointer - start) as f64 > half {
            head = " ... ";
            start += 5;
            break;
        }
    }
    let (mut tail, mut end) = ("", pointer);
    while !is_break(at(end)) {
        end += 1;
        if (end - pointer) as f64 > half {
            tail = " ... ";
            end -= 5;
            break;
        }
    }
    let text: String = buf[start.min(buf.len())..end.min(buf.len())]
        .iter()
        .collect();
    format!(
        "    {head}{text}{tail}\n{}^",
        " ".repeat(4 + pointer.saturating_sub(start) + head.len())
    )
}

/// `str(Mark)`: where it is, and the line it points into.
fn mark(name: &str, line: usize, col: usize) -> String {
    BUFFER.with(|b| {
        let buf = b.borrow();
        if buf.is_empty() {
            return format!("  in \"{name}\", line {line}, column {}", col + 1);
        }
        let pointer = pointer_of(&buf, line, col);
        let (line, col) = line_col(&buf, pointer);
        format!(
            "  in \"{name}\", line {line}, column {}:\n{}",
            col + 1,
            snippet(&buf, pointer)
        )
    })
}

/// A mark at the end of the text (where PyYAML's stream ends).
fn end_mark(name: &str) -> String {
    BUFFER.with(|b| {
        let buf = b.borrow();
        let (line, col) = line_col(&buf, buf.len());
        format!(
            "  in \"{name}\", line {line}, column {}:\n{}",
            col + 1,
            snippet(&buf, buf.len())
        )
    })
}

/// `MarkedYAMLError.__str__`: the context and its mark (left out when it's the problem's own), the
/// problem and its mark.
fn marked(context: &str, context_mark: &str, problem: &str, problem_mark: &str) -> String {
    if context_mark == problem_mark || context_mark.is_empty() {
        format!("{context}\n{problem}\n{problem_mark}")
    } else {
        format!("{context}\n{context_mark}\n{problem}\n{problem_mark}")
    }
}

/// The token PyYAML's parser would see at a place: what "but found" names.
fn token_at(buf: &[char], p: usize) -> &'static str {
    let rest: String = buf[p.min(buf.len())..].iter().collect();
    let line = rest.lines().next().unwrap_or("").trim_start();
    if rest.trim().is_empty() {
        "'<stream end>'"
    } else if line.starts_with("- ") || line == "-" {
        "'<block sequence start>'"
    } else if line.starts_with('[') {
        "'<flow sequence start>'"
    } else if line.starts_with('{') {
        "'<flow mapping start>'"
    } else if line.contains(": ") || line.ends_with(':') {
        "'<block mapping start>'"
    } else {
        "'<scalar>'"
    }
}

/// The bracket a flow collection open at `p` began with (the last one not closed before it).
fn open_bracket(buf: &[char], p: usize, open: char, close: char) -> Option<usize> {
    let mut depth = 0usize;
    let mut k = p.min(buf.len());
    while k > 0 {
        k -= 1;
        if buf[k] == close {
            depth += 1;
        } else if buf[k] == open {
            if depth == 0 {
                return Some(k);
            }
            depth -= 1;
        }
    }
    None
}

/// The start of the line a place is on.
fn line_start(buf: &[char], p: usize) -> usize {
    buf[..p.min(buf.len())]
        .iter()
        .rposition(|&c| is_break(c))
        .map_or(0, |k| k + 1)
}

/// A line's indentation and first character, unless it is blank or only a comment.
fn content_of(buf: &[char], start: usize) -> Option<(usize, usize)> {
    let indent = buf[start..].iter().take_while(|&&c| c == ' ').count();
    match buf.get(start + indent) {
        None | Some('#') => None,
        Some(&c) if is_break(c) || c == '\t' => None,
        Some(_) => Some((indent, start + indent)),
    }
}

/// Whether the text from `p` to the line's end is a simple key: a `:` and a space (or the line's end) outside
/// quotes and brackets.
fn simple_key_at(buf: &[char], p: usize) -> bool {
    let (mut quote, mut depth) = (None::<char>, 0usize);
    let mut k = p;
    while k < buf.len() && !is_break(buf[k]) {
        let c = buf[k];
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None => match c {
                '\'' | '"' => quote = Some(c),
                '[' | '{' => depth += 1,
                ']' | '}' => depth = depth.saturating_sub(1),
                '#' if k > p && buf[k - 1] == ' ' => return false,
                ':' if depth == 0 => {
                    let next = buf.get(k + 1).copied().unwrap_or('\0');
                    if next == '\0' || next == ' ' || next == '\t' || is_break(next) {
                        return true;
                    }
                }
                _ => {}
            },
        }
        k += 1;
    }
    false
}

/// The block collection PyYAML's parser is inside at `p`: the nearest content line before it indented no
/// deeper (its own line too when text comes before `p` there), as (sequence?, its indentation, where it
/// starts: the first line of its run).
fn block_context(buf: &[char], p: usize) -> Option<(bool, usize, usize)> {
    let col = p - line_start(buf, p);
    let mut start = line_start(buf, p);
    let own = content_of(buf, start).is_some_and(|(_, first)| first < p);
    let mut found = None;
    loop {
        if let Some((indent, first)) =
            content_of(buf, start).filter(|_| own || start < line_start(buf, p))
            && indent <= col
        {
            found = Some((indent, first));
            break;
        }
        if start == 0 {
            break;
        }
        start = line_start(buf, start - 1);
    }
    let (indent, first) = found?;
    let entry = |at: usize| {
        buf.get(at) == Some(&'-') && buf.get(at + 1).is_none_or(|&c| c == ' ' || is_break(c))
    };
    let sequence = entry(first);
    if !sequence && !simple_key_at(buf, first) {
        return None;
    }
    // back to the first line of the run: the same indentation and kind, past deeper lines
    let mut begin = first;
    let mut s = line_start(buf, first);
    while s > 0 {
        s = line_start(buf, s - 1);
        match content_of(buf, s) {
            None => {}
            Some((i, _)) if i > indent => {}
            Some((i, f)) if i == indent && entry(f) == sequence => begin = f,
            Some(_) => break,
        }
    }
    Some((sequence, indent, begin))
}

/// PyYAML's name for the token at `p` (`%r` of its id), in a block collection indented `indent`.
fn token_found(buf: &[char], p: usize, indent: usize) -> &'static str {
    let c = buf.get(p).copied().unwrap_or('\0');
    let next = buf.get(p + 1).copied().unwrap_or('\0');
    let blank_after = next == '\0' || next == ' ' || next == '\t' || is_break(next);
    let deeper = p - line_start(buf, p) > indent;
    match c {
        '\0' => "'<stream end>'",
        '-' if blank_after => {
            if deeper {
                "'<block sequence start>'"
            } else {
                "'-'"
            }
        }
        '?' | ':' if blank_after => {
            if deeper {
                "'<block mapping start>'"
            } else if c == '?' {
                "'?'"
            } else {
                "':'"
            }
        }
        ']' => "']'",
        '}' => "'}'",
        ',' => "','",
        _ if simple_key_at(buf, p) => {
            if deeper {
                "'<block mapping start>'"
            } else {
                "'?'"
            }
        }
        '[' => "'['",
        '{' => "'{'",
        '*' => "'<alias>'",
        '&' => "'<anchor>'",
        '!' => "'<tag>'",
        _ => "'<scalar>'",
    }
}

/// PyYAML's error for a token its parser didn't expect at `p`: inside a block collection "expected <block
/// end>", at the top after a whole node "expected '<document start>'", before any node "expected the node
/// content".
fn unexpected_token(buf: &[char], p: usize, name: &str, at: &str) -> String {
    let mark_p = |k: usize| {
        let (l, c) = line_col(buf, k.min(buf.len()));
        mark(name, l, c)
    };
    if buf[..p.min(buf.len())]
        .iter()
        .collect::<String>()
        .lines()
        .all(|l| l.trim().is_empty() || l.trim_start().starts_with('#'))
    {
        let found = token_found(buf, p, 0);
        return format!(
            "while parsing a block node\nexpected the node content, but found {found}\n{at}"
        );
    }
    match block_context(buf, p) {
        Some((sequence, indent, begin)) => marked(
            if sequence {
                "while parsing a block collection"
            } else {
                "while parsing a block mapping"
            },
            &mark_p(begin),
            &format!(
                "expected <block end>, but found {}",
                token_found(buf, p, indent)
            ),
            at,
        ),
        None => format!(
            "expected '<document start>', but found {}\n{at}",
            token_found(buf, p, 0)
        ),
    }
}

/// What saphyr says, in PyYAML's words where they differ (the context and problem on lines of their own, each
/// with its mark when they differ).
fn pyyaml_words(info: &str, name: &str, line: usize, col: usize) -> String {
    let at = mark(name, line, col);
    let buf = BUFFER.with(|b| b.borrow().clone());
    if buf.is_empty() {
        return format!("{info}\n{at}");
    }
    let p = pointer_of(&buf, line, col);
    let ch = |k: usize| buf.get(k).copied().unwrap_or('\0');
    let mark_p = |k: usize| {
        let (l, c) = line_col(&buf, k.min(buf.len()));
        mark(name, l, c)
    };
    let repr = |c: char| crate::value::Py::Str(c.to_string()).repr();
    let at_end = buf[p.min(buf.len())..].iter().all(|c| c.is_whitespace());
    match info {
        "mapping values are not allowed in this context" => {
            format!("mapping values are not allowed here\n{at}")
        }
        "block sequence entries are not allowed in this context" => {
            format!("sequence entries are not allowed here\n{at}")
        }
        "mapping keys are not allowed in this context" => {
            format!("mapping keys are not allowed here\n{at}")
        }
        "while scanning a quoted scalar, found unexpected end of stream" => marked(
            "while scanning a quoted scalar",
            &at,
            "found unexpected end of stream",
            &end_mark(name),
        ),
        "while parsing node, found unknown anchor" => {
            let alias: String = buf[(p + 1).min(buf.len())..]
                .iter()
                .take_while(|c| c.is_alphanumeric() || **c == '-' || **c == '_')
                .collect();
            format!(
                "found undefined alias {}\n{at}",
                crate::value::Py::Str(alias).repr()
            )
        }
        "simple key expected" => {
            // the key began at the line's first character
            let start = buf[..p.min(buf.len())]
                .iter()
                .rposition(|&c| is_break(c))
                .map_or(0, |k| k + 1);
            let first = (start..p).find(|&k| ch(k) != ' ').unwrap_or(p);
            marked(
                "while scanning a simple key",
                &mark_p(first),
                "could not find expected ':'",
                &at,
            )
        }
        "while parsing a flow sequence, expected ',' or ']'"
        | "while parsing a flow mapping, did not find expected ',' or '}'" => {
            let (open, close, what, wanted) = if info.contains("sequence") {
                (
                    '[',
                    ']',
                    "while parsing a flow sequence",
                    "expected ',' or ']'",
                )
            } else {
                (
                    '{',
                    '}',
                    "while parsing a flow mapping",
                    "expected ',' or '}'",
                )
            };
            let context = open_bracket(&buf, p, open, close)
                .map(&mark_p)
                .unwrap_or_default();
            marked(
                what,
                &context,
                &format!("{wanted}, but got {}", token_at(&buf, p)),
                &at,
            )
        }
        "while parsing a node, did not find expected node content" if at_end => {
            let flow = open_bracket(&buf, p, '[', ']').is_some()
                || open_bracket(&buf, p, '{', '}').is_some();
            format!(
                "while parsing a {} node\nexpected the node content, but found '<stream end>'\n{at}",
                if flow { "flow" } else { "block" }
            )
        }
        "did not find expected <document start>" | "invalid content after document end marker" => {
            format!(
                "expected '<document start>', but found {}\n{at}",
                token_at(&buf, p)
            )
        }
        "misplaced bracket" => unexpected_token(&buf, p, name, &at),
        _ if info.starts_with("invalid trailing content after") => {
            unexpected_token(&buf, p, name, &at)
        }
        "while parsing a block mapping, did not find expected key"
        | "while parsing a block collection, did not find expected '-' indicator" => {
            // the token PyYAML stops at starts the line saphyr points into
            let found = content_of(&buf, line_start(&buf, p)).map_or(p, |(_, first)| first);
            let (l, c) = line_col(&buf, found);
            unexpected_token(&buf, found, name, &mark(name, l, c))
        }
        "while parsing a quoted scalar, found unknown escape character"
        | "while parsing a quoted scalar, did not find expected hexadecimal number" => {
            // the escape it stopped at: the first one that isn't one, or hasn't its hex digits
            let mut k = p + 1;
            let mut problem = None;
            while k < buf.len() && buf[k] != '"' {
                if buf[k] == '\\' {
                    let e = ch(k + 1);
                    let digits = match e {
                        'x' => 2,
                        'u' => 4,
                        'U' => 8,
                        _ => 0,
                    };
                    if digits > 0 {
                        if let Some(bad) =
                            (k + 2..k + 2 + digits).find(|&m| !ch(m).is_ascii_hexdigit())
                        {
                            problem = Some((
                                format!(
                                    "expected escape sequence of {digits} hexadecimal numbers, but found {}",
                                    repr(ch(bad))
                                ),
                                k + 2,
                            ));
                            break;
                        }
                        k += 2 + digits;
                        continue;
                    }
                    if !"0abt\tnvfre \"/\\N_LP\n\r".contains(e) {
                        problem =
                            Some((format!("found unknown escape character {}", repr(e)), k + 1));
                        break;
                    }
                    k += 2;
                    continue;
                }
                k += 1;
            }
            match problem {
                Some((text, bad)) => marked(
                    "while scanning a double-quoted scalar",
                    &at,
                    &text,
                    &mark_p(bad),
                ),
                None => format!("{info}\n{at}"),
            }
        }
        "while scanning an anchor or alias, did not find expected alphabetic or numeric character" => {
            marked(
                if ch(p) == '*' {
                    "while scanning an alias"
                } else {
                    "while scanning an anchor"
                },
                &at,
                &format!(
                    "expected alphabetic or numeric character, but found {}",
                    repr(ch(p + 1))
                ),
                &mark_p(p + 1),
            )
        }
        "a block scalar content cannot start with a tab"
        | "while scanning a plain scalar, found a tab" => {
            match (p..buf.len()).find(|&k| buf[k] == '\t') {
                Some(tab) => format!(
                    "while scanning for the next token\nfound character '\\t' that cannot start any token\n{}",
                    mark_p(tab)
                ),
                None => format!("{info}\n{at}"),
            }
        }
        _ => {
            if let Some(c) = info
                .strip_prefix("unexpected character: `")
                .and_then(|r| r.strip_suffix('\''))
                .filter(|c| c.chars().count() == 1)
            {
                return format!(
                    "while scanning for the next token\nfound character {} that cannot start any token\n{at}",
                    crate::value::Py::Str(c.to_string()).repr()
                );
            }
            format!("{info}\n{at}")
        }
    }
}

/// A saphyr error as the PyYAML error it stands for.
fn scan_error(e: &ScanError, name: &str) -> YamlError {
    let info = e.info();
    // PyYAML's scanner takes a stray bracket and text after a quoted scalar; its parser refuses them.
    let kind = if info.contains("found unknown anchor") {
        YamlErrorKind::Composer
    } else if PARSER_PROBLEMS.contains(&info)
        || info.starts_with("while parsing node")
        || info == "misplaced bracket"
        || info.starts_with("invalid trailing content after")
        || info == "invalid content after document end marker"
    {
        YamlErrorKind::Parser
    } else {
        YamlErrorKind::Scanner
    };
    YamlError {
        kind,
        message: pyyaml_words(info, name, e.marker().line(), e.marker().col()),
    }
}

/// PyYAML's Reader refuses these characters before anything is parsed.
fn printable(ch: char) -> bool {
    matches!(ch, '\t' | '\n' | '\r' | '\x20'..='\x7e' | '\u{85}' | '\u{a0}'..='\u{d7ff}' | '\u{e000}'..='\u{fffd}' | '\u{10000}'..='\u{10ffff}')
}

pub fn safe_load(text: &str, name: &str) -> Result<Py, YamlError> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    if let Some((i, ch)) = text.char_indices().find(|&(_, c)| !printable(c)) {
        let pos = text[..i].chars().count();
        return Err(YamlError {
            kind: YamlErrorKind::Reader,
            message: format!(
                "unacceptable character #x{:04x}: special characters are not allowed\n  in \"{name}\", position {pos}",
                ch as u32
            ),
        });
    }
    // PyYAML scans and composes the whole document before it makes values, so a syntax error anywhere
    // comes before a value error: check the syntax first, then make the values.
    let chars: Vec<char> = text.chars().collect();
    BUFFER.with(|b| *b.borrow_mut() = chars.clone());
    let read = load_text(text, name, &chars);
    BUFFER.with(|b| b.borrow_mut().clear());
    read
}

fn load_text(text: &str, name: &str, chars: &[char]) -> Result<Py, YamlError> {
    let mut kept = Vec::new();
    let syntax = check_syntax(text, name, &mut kept);
    let limit = syntax.as_ref().err().map_or(chars.len(), |(_, at)| *at);
    if let Some(at) = refused_tab(chars, &kept, limit) {
        if let Some(e) = header_tab(chars, &kept, at, name) {
            return Err(e);
        }
        let line = chars[..at].iter().filter(|&&c| c == '\n').count();
        let col = at
            - chars[..at]
                .iter()
                .rposition(|&c| c == '\n')
                .map_or(0, |i| i + 1);
        return Err(YamlError {
            kind: YamlErrorKind::Scanner,
            message: format!(
                "while scanning for the next token\nfound character '\\t' that cannot start any token\n{}",
                mark(name, line + 1, col)
            ),
        });
    }
    syntax.map_err(|(e, _)| e)?;
    let open_end =
        (!text.ends_with(['\n', '\r', '\u{85}', '\u{2028}', '\u{2029}'])).then_some(chars.len());
    let mut loader = Loader {
        events: Parser::new_from_str(text).peekable(),
        anchors: HashMap::new(),
        name,
        open_end,
    };
    loader.document()
}

/// A tab in a block scalar's header (`|`, `>` and their indicators): PyYAML's scanner wants indicators, then a
/// comment or the line's end.
fn header_tab(
    chars: &[char],
    kept: &[(usize, usize, bool)],
    at: usize,
    name: &str,
) -> Option<YamlError> {
    let &(start, _, _) = kept.iter().find(|&&(start, end, block)| {
        block && start <= at && at < end && !chars[start..at].iter().any(|&c| is_break(c))
    })?;
    let indicator = (start..at).find(|&k| matches!(chars[k], '|' | '>'))?;
    let after = (indicator + 1..at)
        .find(|&k| !matches!(chars[k], '+' | '-' | '1'..='9'))
        .unwrap_or(at);
    let problem = if after == at {
        "expected chomping or indentation indicators, but found '\\t'"
    } else if chars[after..at].iter().all(|&c| c == ' ') {
        "expected a comment or a line break, but found '\\t'"
    } else {
        return None;
    };
    let place = |k: usize| {
        let (l, c) = line_col(chars, k);
        mark(name, l, c)
    };
    Some(YamlError {
        kind: YamlErrorKind::Scanner,
        message: marked(
            "while scanning a block scalar",
            &place(indicator),
            problem,
            &place(at),
        ),
    })
}

/// The document's syntax as PyYAML's scanner, parser and composer check it: the error and where it is
/// (in characters). `kept` gets the quoted and block scalars' spans (start, end, block?).
fn check_syntax(
    text: &str,
    name: &str,
    kept: &mut Vec<(usize, usize, bool)>,
) -> Result<(), (YamlError, usize)> {
    let mut documents = 0;
    let mut first_node: Option<Span> = None;
    let buf: Vec<char> = text.chars().collect();
    // open collections: (mapping?, a key next?, flow?, where it started)
    let mut open: Vec<(bool, bool, bool, Span)> = Vec::new();
    for event in Parser::new_from_str(text) {
        if let Ok((ev, span)) = &event {
            match ev {
                Event::Scalar(..)
                | Event::SequenceStart(..)
                | Event::MappingStart(..)
                | Event::Alias(..) => {
                    let parent = open.last_mut();
                    let flow_parent = parent.as_ref().is_some_and(|f| f.2);
                    let is_key = parent.is_some_and(|f| {
                        let key = f.0 && f.1;
                        if f.0 {
                            f.1 = !f.1;
                        }
                        key
                    });
                    if let Event::Scalar(v, ScalarStyle::Plain, _, _) = ev {
                        let at = span.start.index();
                        if is_key
                            && v.is_empty()
                            && buf.get(at) == Some(&':')
                            && !explicit_key(&buf, at)
                        {
                            let m = mark(name, span.start.line(), span.start.col());
                            let message = if flow_parent {
                                format!(
                                    "while parsing a flow node\nexpected the node content, but found ':'\n{m}"
                                )
                            } else {
                                let start = open.last().map(|f| f.3).unwrap_or(*span);
                                marked(
                                    "while parsing a block mapping",
                                    &mark(name, start.start.line(), start.start.col()),
                                    "expected <block end>, but found ':'",
                                    &m,
                                )
                            };
                            return Err((
                                YamlError {
                                    kind: YamlErrorKind::Parser,
                                    message,
                                },
                                at,
                            ));
                        }
                    }
                    let flow =
                        flow_parent || matches!(buf.get(span.start.index()), Some('[' | '{'));
                    match ev {
                        Event::SequenceStart(..) => open.push((false, false, flow, *span)),
                        Event::MappingStart(..) => open.push((true, true, flow, *span)),
                        _ => {}
                    }
                }
                Event::SequenceEnd | Event::MappingEnd => {
                    open.pop();
                }
                _ => {}
            }
        }
        // PyYAML's composer names the first document by its root node's place
        if let Ok((ev, span)) = &event {
            let node = matches!(
                ev,
                Event::Scalar(..)
                    | Event::SequenceStart(..)
                    | Event::MappingStart(..)
                    | Event::Alias(..)
            );
            if node && first_node.is_none() {
                first_node = Some(*span);
            }
        }
        match event {
            Err(e) => return Err((scan_error(&e, name), e.marker().index())),
            Ok((Event::Scalar(_, style, _, _), span)) if style != ScalarStyle::Plain => {
                let block = matches!(style, ScalarStyle::Literal | ScalarStyle::Folded);
                kept.push((span.start.index(), span.end.index(), block));
            }
            Ok((Event::DocumentStart(_), span)) => {
                documents += 1;
                if documents > 1 {
                    let m = mark(name, span.start.line(), span.start.col());
                    let context = first_node
                        .map_or(String::new(), |f| mark(name, f.start.line(), f.start.col()));
                    let message = marked(
                        "expected a single document in the stream",
                        &context,
                        "but found another document",
                        &m,
                    );
                    return Err((
                        YamlError {
                            kind: YamlErrorKind::Composer,
                            message,
                        },
                        span.start.index(),
                    ));
                }
            }
            Ok(_) => {}
        }
    }
    Ok(())
}

/// Whether the `:` at `at` follows a `?` (an explicit key with nothing after it).
fn explicit_key(buf: &[char], at: usize) -> bool {
    let mut k = at;
    while k > 0 {
        k -= 1;
        match buf[k] {
            ' ' | '\t' | '\n' | '\r' => {}
            '?' => return true,
            _ => return false,
        }
    }
    false
}

/// The first tab before `limit` that PyYAML's scanner stops at. It takes a tab only inside quotes, in a
/// comment, or as block scalar text past the block's indentation; saphyr (YAML 1.2) also takes tabs as
/// separators. The block's indentation is the first text line's (PyYAML also counts the parent's).
fn refused_tab(text: &[char], kept: &[(usize, usize, bool)], limit: usize) -> Option<usize> {
    let limit = limit.min(text.len());
    let mut inside = vec![false; text.len()];
    let mut refused: Vec<usize> = Vec::new();
    for &(start, end, block) in kept {
        let end = end.min(text.len());
        if start >= end {
            continue;
        }
        inside[start..end].iter_mut().for_each(|x| *x = true);
        if !block {
            continue;
        }
        let header_end = (start..end).find(|&i| text[i] == '\n').unwrap_or(end);
        let mut comment = false;
        for i in start..header_end {
            comment |= text[i] == '#' && i > 0 && matches!(text[i - 1], ' ' | '\t');
            if text[i] == '\t' && !comment {
                refused.push(i);
            }
        }
        let mut indent = None;
        let mut i = header_end + 1;
        while i < end {
            let line_end = (i..end).find(|&j| text[j] == '\n').unwrap_or(end);
            let spaces = (i..line_end).take_while(|&j| text[j] == ' ').count();
            if i + spaces < line_end {
                let ind = *indent.get_or_insert(spaces.max(1));
                if text[i + spaces] == '\t' && spaces < ind {
                    refused.push(i + spaces);
                }
            }
            i = line_end + 1;
        }
    }
    let (mut comment, mut after_space) = (false, true);
    for (i, &ch) in text.iter().enumerate().take(limit) {
        if ch == '\n' || ch == '\r' {
            comment = false;
            after_space = true;
        } else if inside[i] {
            after_space = false;
        } else if !comment {
            if ch == '#' && after_space {
                comment = true;
            } else if ch == '\t' {
                refused.push(i);
                break;
            } else {
                after_space = ch == ' ';
            }
        }
    }
    refused.into_iter().filter(|&i| i < limit).min()
}

type Events<'a> = std::iter::Peekable<Parser<'a, saphyr_parser::StrInput<'a>>>;

struct Loader<'a> {
    events: Events<'a>,
    /// Each anchor's value, its node's place and kind (PyYAML's node id).
    anchors: HashMap<usize, (Py, Span, &'static str)>,
    name: &'a str,
    /// The text's length when it doesn't end with a line break.
    open_end: Option<usize>,
}

impl<'a> Loader<'a> {
    fn next(&mut self) -> Result<(Event<'a>, Span), YamlError> {
        match self.events.next() {
            Some(Ok(ev)) => Ok(ev),
            Some(Err(e)) => Err(scan_error(&e, self.name)),
            None => Ok((Event::StreamEnd, Span::default())),
        }
    }

    fn document(&mut self) -> Result<Py, YamlError> {
        let mut root = None;
        loop {
            let (ev, span) = self.next()?;
            match ev {
                Event::StreamStart | Event::Nothing | Event::DocumentEnd => {}
                Event::StreamEnd => return Ok(root.unwrap_or(Py::None)),
                Event::DocumentStart(_) => {
                    if root.is_some() {
                        let m = mark(self.name, span.start.line(), span.start.col());
                        return Err(YamlError {
                            kind: YamlErrorKind::Composer,
                            message: format!(
                                "expected a single document in the stream\nbut found another document\n{m}"
                            ),
                        });
                    }
                    let (ev, span) = self.next()?;
                    root = Some(self.node(ev, span, false)?);
                }
                other => {
                    root = Some(self.node(other, span, false)?);
                }
            }
        }
    }

    fn node(&mut self, ev: Event<'a>, span: Span, is_key: bool) -> Result<Py, YamlError> {
        match ev {
            Event::Alias(id) => {
                self.anchors
                    .get(&id)
                    .map(|a| a.0.clone())
                    .ok_or_else(|| YamlError {
                        kind: YamlErrorKind::Composer,
                        message: format!(
                            "found undefined alias\n{}",
                            mark(self.name, span.start.line(), span.start.col())
                        ),
                    })
            }
            Event::Scalar(value, style, anchor, tag) => {
                // A block scalar that ends the text with no line break has no final break in PyYAML.
                let mut value = value;
                if matches!(style, ScalarStyle::Literal | ScalarStyle::Folded)
                    && self.open_end == Some(span.end.index())
                    && value.ends_with('\n')
                {
                    value.to_mut().pop();
                }
                let v = scalar(&value, style, tag.as_deref(), self.name, span, is_key)?;
                self.keep(anchor, &v, span, "scalar");
                Ok(v)
            }
            Event::SequenceStart(anchor, tag) => {
                check_collection_tag(tag.as_deref(), "seq", self.name, span)?;
                let mut items = Vec::new();
                loop {
                    let (ev, span) = self.next()?;
                    if matches!(ev, Event::SequenceEnd) {
                        break;
                    }
                    items.push(self.node(ev, span, false)?);
                }
                let v = Py::List(items);
                self.keep(anchor, &v, span, "sequence");
                Ok(v)
            }
            Event::MappingStart(anchor, tag) => {
                check_collection_tag(tag.as_deref(), "map", self.name, span)?;
                let v = Py::Dict(self.mapping(span)?);
                self.keep(anchor, &v, span, "mapping");
                Ok(v)
            }
            other => Err(YamlError {
                kind: YamlErrorKind::Parser,
                message: format!(
                    "did not find expected node content, but found {other:?}\n{}",
                    mark(self.name, span.start.line(), span.start.col())
                ),
            }),
        }
    }

    fn keep(&mut self, anchor: usize, v: &Py, span: Span, id: &'static str) {
        if anchor != 0 {
            self.anchors.insert(anchor, (v.clone(), span, id));
        }
    }

    /// A node with its place and kind; an alias is its anchored node's (PyYAML hands that node on).
    fn node_info(
        &mut self,
        ev: Event<'a>,
        span: Span,
    ) -> Result<(Py, Span, &'static str), YamlError> {
        let id = match &ev {
            Event::Alias(a) => match self.anchors.get(a) {
                Some((v, at, id)) => return Ok((v.clone(), *at, id)),
                None => "scalar",
            },
            Event::SequenceStart(..) => "sequence",
            Event::MappingStart(..) => "mapping",
            _ => "scalar",
        };
        Ok((self.node(ev, span, false)?, span, id))
    }

    /// The mappings a `<<` value merges in, last first (PyYAML's flatten_mapping).
    fn merge_sources(
        &mut self,
        ev: Event<'a>,
        span: Span,
        mapping: Span,
    ) -> Result<Vec<Dict>, YamlError> {
        let not_mapping = |id: &str| format!("expected a mapping for merging, but found {id}");
        let mut dicts = Vec::new();
        if let Event::SequenceStart(anchor, tag) = ev {
            check_collection_tag(tag.as_deref(), "seq", self.name, span)?;
            let mut items = Vec::new();
            loop {
                let (ev, ispan) = self.next()?;
                if matches!(ev, Event::SequenceEnd) {
                    break;
                }
                let (item, at, id) = self.node_info(ev, ispan)?;
                match &item {
                    Py::Dict(d) => dicts.push(d.clone()),
                    _ => return Err(self.merge_error(mapping, &not_mapping(id), at)),
                }
                items.push(item);
            }
            self.keep(anchor, &Py::List(items), span, "sequence");
        } else {
            let (value, at, id) = self.node_info(ev, span)?;
            match value {
                Py::Dict(d) => dicts.push(d),
                Py::List(items) if id == "sequence" => {
                    for item in items {
                        match item {
                            Py::Dict(d) => dicts.push(d),
                            other => {
                                let id = if matches!(other, Py::List(_)) {
                                    "sequence"
                                } else {
                                    "scalar"
                                };
                                return Err(self.merge_error(mapping, &not_mapping(id), at));
                            }
                        }
                    }
                }
                _ => {
                    let problem = format!(
                        "expected a mapping or list of mappings for merging, but found {id}"
                    );
                    return Err(self.merge_error(mapping, &problem, at));
                }
            }
            return Ok(dicts);
        }
        dicts.reverse();
        Ok(dicts)
    }

    /// A mapping's pairs, with `<<` merges first (PyYAML's flatten_mapping): the mapping's own keys win.
    fn mapping(&mut self, start: Span) -> Result<Dict, YamlError> {
        let mut merged: Vec<(Py, Py)> = Vec::new();
        let mut own: Vec<(Py, Py)> = Vec::new();
        loop {
            let (ev, span) = self.next()?;
            if matches!(ev, Event::MappingEnd) {
                break;
            }
            let is_merge =
                matches!(&ev, Event::Scalar(v, ScalarStyle::Plain, _, None) if v == "<<");
            let key = self.node(ev, span, true)?;
            let (ev, vspan) = self.next()?;
            if is_merge {
                for d in self.merge_sources(ev, vspan, start)? {
                    merged.extend(d.0);
                }
                continue;
            }
            let value = self.node(ev, vspan, false)?;
            if matches!(key, Py::List(_) | Py::Dict(_)) {
                return Err(YamlError {
                    kind: YamlErrorKind::Constructor,
                    message: marked(
                        "while constructing a mapping",
                        &mark(self.name, start.start.line(), start.start.col()),
                        "found unhashable key",
                        &mark(self.name, span.start.line(), span.start.col()),
                    ),
                });
            }
            own.push((key, value));
        }
        let mut d = Dict::new();
        for (k, v) in merged.into_iter().chain(own) {
            d.insert(k, v);
        }
        Ok(d)
    }

    fn merge_error(&self, mapping: Span, problem: &str, at: Span) -> YamlError {
        YamlError {
            kind: YamlErrorKind::Constructor,
            message: marked(
                "while constructing a mapping",
                &mark(self.name, mapping.start.line(), mapping.start.col()),
                problem,
                &mark(self.name, at.start.line(), at.start.col()),
            ),
        }
    }
}

/// The full name of a tag (`!!int` is `tag:yaml.org,2002:int`).
fn tag_name(tag: &Tag) -> String {
    match tag.handle.as_str() {
        "!!" => format!("tag:yaml.org,2002:{}", tag.suffix),
        "" if tag.suffix == "!" => "!".into(),
        handle => format!("{handle}{}", tag.suffix),
    }
}

fn check_collection_tag(
    tag: Option<&Tag>,
    kind: &str,
    name: &str,
    span: Span,
) -> Result<(), YamlError> {
    let Some(tag) = tag else { return Ok(()) };
    let full = tag_name(tag);
    let ok = full == "!"
        || full == format!("tag:yaml.org,2002:{kind}")
        || (kind == "map" && full == "tag:yaml.org,2002:set");
    if ok {
        return Ok(());
    }
    Err(YamlError {
        kind: YamlErrorKind::Constructor,
        message: format!(
            "could not determine a constructor for the tag '{full}'\n{}",
            mark(name, span.start.line(), span.start.col())
        ),
    })
}

static BOOL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"\A(?:yes|Yes|YES|no|No|NO|true|True|TRUE|false|False|FALSE|on|On|ON|off|Off|OFF)\z",
    )
    .expect("regex")
});
static FLOAT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"\A(?:[-+]?(?:[0-9][0-9_]*)\.[0-9_]*(?:[eE][-+][0-9]+)?",
        r"|\.[0-9][0-9_]*(?:[eE][-+][0-9]+)?",
        r"|[-+]?[0-9][0-9_]*(?::[0-5]?[0-9])+\.[0-9_]*",
        r"|[-+]?\.(?:inf|Inf|INF)",
        r"|\.(?:nan|NaN|NAN))\z"
    ))
    .expect("regex")
});
static INT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"\A(?:[-+]?0b[0-1_]+",
        r"|[-+]?0[0-7_]+",
        r"|[-+]?(?:0|[1-9][0-9_]*)",
        r"|[-+]?0x[0-9a-fA-F_]+",
        r"|[-+]?[1-9][0-9_]*(?::[0-5]?[0-9])+)\z"
    ))
    .expect("regex")
});
static NULL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\A(?:~|null|Null|NULL|)\z").expect("regex"));
static TIMESTAMP: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"\A(?:[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]",
        r"|[0-9][0-9][0-9][0-9]-[0-9][0-9]?-[0-9][0-9]?",
        r"(?:[Tt]|[ \t]+)[0-9][0-9]?",
        r":[0-9][0-9]:[0-9][0-9](?:\.[0-9]*)?",
        r"(?:[ \t]*(?:Z|[-+][0-9][0-9]?(?::[0-9][0-9])?))?)\z"
    ))
    .expect("regex")
});
static TIMESTAMP_PARTS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"\A(?P<year>[0-9][0-9][0-9][0-9])-(?P<month>[0-9][0-9]?)-(?P<day>[0-9][0-9]?)",
        r"(?:(?:[Tt]|[ \t]+)(?P<hour>[0-9][0-9]?):(?P<minute>[0-9][0-9]):(?P<second>[0-9][0-9])",
        r"(?:\.(?P<fraction>[0-9]*))?",
        r"(?:[ \t]*(?P<tz>Z|(?P<tz_sign>[-+])(?P<tz_hour>[0-9][0-9]?)(?::(?P<tz_minute>[0-9][0-9]))?))?)?\z"
    ))
    .expect("regex")
});

#[derive(Clone, Copy, PartialEq, Eq)]
enum Implicit {
    Bool,
    Float,
    Int,
    Merge,
    Null,
    Timestamp,
    Value,
    Str,
}

/// PyYAML's resolver for a plain scalar: the resolvers registered for its first character, in order.
fn resolve_plain(v: &str) -> Implicit {
    let first = v.chars().next();
    let candidates: &[Implicit] = match first {
        None => &[Implicit::Null],
        Some(c) => match c {
            'y' | 'Y' => &[Implicit::Bool],
            'n' | 'N' => &[Implicit::Bool, Implicit::Null],
            't' | 'T' | 'f' | 'F' | 'o' | 'O' => &[Implicit::Bool],
            '-' | '+' => &[Implicit::Float, Implicit::Int],
            '0'..='9' => &[Implicit::Float, Implicit::Int, Implicit::Timestamp],
            '.' => &[Implicit::Float],
            '<' => &[Implicit::Merge],
            '~' => &[Implicit::Null],
            '=' => &[Implicit::Value],
            _ => &[],
        },
    };
    for &k in candidates {
        let hit = match k {
            Implicit::Bool => BOOL.is_match(v),
            Implicit::Float => FLOAT.is_match(v),
            Implicit::Int => INT.is_match(v),
            Implicit::Merge => v == "<<",
            Implicit::Null => NULL.is_match(v),
            Implicit::Timestamp => TIMESTAMP.is_match(v),
            Implicit::Value => v == "=",
            Implicit::Str => false,
        };
        if hit {
            return k;
        }
    }
    Implicit::Str
}

/// Whether a plain scalar reads back as what `tag` names (`str`, `int`, `float`, `bool`, `null`,
/// `timestamp`): the emitter writes a scalar plain only then.
pub(crate) fn plain_resolves_to(v: &str, tag: &str) -> bool {
    matches!(
        (resolve_plain(v), tag),
        (Implicit::Str, "str")
            | (Implicit::Int, "int")
            | (Implicit::Float, "float")
            | (Implicit::Bool, "bool")
            | (Implicit::Null, "null")
            | (Implicit::Timestamp, "timestamp")
    )
}

fn scalar(
    value: &str,
    style: ScalarStyle,
    tag: Option<&Tag>,
    name: &str,
    span: Span,
    is_key: bool,
) -> Result<Py, YamlError> {
    let kind = match tag {
        Some(tag) => {
            let full = tag_name(tag);
            match full.strip_prefix("tag:yaml.org,2002:") {
                Some("str") => Implicit::Str,
                Some("int") => Implicit::Int,
                Some("float") => Implicit::Float,
                Some("bool") => Implicit::Bool,
                Some("null") => Implicit::Null,
                Some("timestamp") => Implicit::Timestamp,
                _ if full == "!" => Implicit::Str,
                _ => {
                    return Err(YamlError {
                        kind: YamlErrorKind::Constructor,
                        message: format!(
                            "could not determine a constructor for the tag '{full}'\n{}",
                            mark(name, span.start.line(), span.start.col())
                        ),
                    });
                }
            }
        }
        None if style == ScalarStyle::Plain => resolve_plain(value),
        None => Implicit::Str,
    };
    // A plain `=` or `<<` is a key (a merge key is handled by the mapping); SafeLoader has nothing to
    // make of either as a value.
    if matches!(kind, Implicit::Merge | Implicit::Value) && !is_key {
        let tag = if kind == Implicit::Merge {
            "merge"
        } else {
            "value"
        };
        return Err(YamlError {
            kind: YamlErrorKind::Constructor,
            message: format!(
                "could not determine a constructor for the tag 'tag:yaml.org,2002:{tag}'\n{}",
                mark(name, span.start.line(), span.start.col())
            ),
        });
    }
    Ok(match kind {
        Implicit::Str | Implicit::Merge | Implicit::Value => Py::Str(value.to_string()),
        Implicit::Null => Py::None,
        Implicit::Bool => match value.to_lowercase().as_str() {
            "yes" | "true" | "on" => Py::Bool(true),
            "no" | "false" | "off" => Py::Bool(false),
            other => {
                return Err(YamlError {
                    kind: YamlErrorKind::Key,
                    message: crate::text::str_repr(other),
                });
            }
        },
        Implicit::Int => Py::Int(construct_int(value).map_err(|m| YamlError {
            kind: YamlErrorKind::Value,
            message: m,
        })?),
        Implicit::Float => Py::Float(construct_float(value).map_err(|m| YamlError {
            kind: YamlErrorKind::Value,
            message: m,
        })?),
        Implicit::Timestamp => construct_timestamp(value)?,
    })
}

fn construct_int(text: &str) -> Result<BigInt, String> {
    let v: String = text.chars().filter(|&c| c != '_').collect();
    let (sign, v) = match v.chars().next() {
        Some('-') => (-1, v[1..].to_string()),
        Some('+') => (1, v[1..].to_string()),
        _ => (1, v),
    };
    // what int() says, with the base and the text it was given
    let bad = |base: u32, part: &str| {
        format!(
            "invalid literal for int() with base {base}: {}",
            crate::text::str_repr(part)
        )
    };
    let parse = |part: &str, base: u32| {
        let digits = part.strip_prefix('+').unwrap_or(part);
        if digits.is_empty() || digits.starts_with(['+', '-']) {
            return Err(bad(base, part));
        }
        BigInt::from_str_radix(digits, base).map_err(|_| bad(base, part))
    };
    let n = if v == "0" {
        BigInt::from(0)
    } else if let Some(b) = v.strip_prefix("0b") {
        parse(b, 2)?
    } else if let Some(h) = v.strip_prefix("0x") {
        parse(h, 16)?
    } else if v.starts_with('0') {
        parse(&v, 8)?
    } else if v.contains(':') {
        let mut total = BigInt::from(0);
        for part in v.split(':') {
            total = total * 60 + parse(part, 10)?;
        }
        total
    } else {
        parse(&v, 10)?
    };
    Ok(if sign < 0 { -n } else { n })
}

fn construct_float(text: &str) -> Result<f64, String> {
    let v: String = text
        .chars()
        .filter(|&c| c != '_')
        .collect::<String>()
        .to_lowercase();
    let (sign, v) = match v.chars().next() {
        Some('-') => (-1.0, v[1..].to_string()),
        Some('+') => (1.0, v[1..].to_string()),
        _ => (1.0, v),
    };
    if v == ".inf" {
        return Ok(sign * f64::INFINITY);
    }
    if v == ".nan" {
        return Ok(f64::NAN);
    }
    if v.contains(':') {
        let mut total = 0.0;
        for part in v.split(':') {
            total = total * 60.0 + crate::num::float_from_str(part)?;
        }
        return Ok(sign * total);
    }
    Ok(sign * crate::num::float_from_str(&v)?)
}

fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 => 29,
        _ => 28,
    }
}

fn construct_timestamp(text: &str) -> Result<Py, YamlError> {
    let err = |m: String| YamlError {
        kind: YamlErrorKind::Value,
        message: m,
    };
    let caps = TIMESTAMP_PARTS
        .captures(text)
        .ok_or_else(|| err(format!("bad timestamp: {text}")))?;
    let num = |name: &str| {
        caps.name(name)
            .map(|m| m.as_str().parse::<u32>().unwrap_or(0))
    };
    let year = num("year").unwrap_or(0) as i32;
    let month = num("month").unwrap_or(0);
    let day = num("day").unwrap_or(0);
    if !(1..=9999).contains(&year) {
        return Err(err(format!("year {year} is out of range")));
    }
    if !(1..=12).contains(&month) {
        return Err(err("month must be in 1..12".into()));
    }
    if day < 1 || day > days_in_month(year, month) {
        return Err(err("day is out of range for month".into()));
    }
    let date = Date { year, month, day };
    let Some(hour) = num("hour") else {
        return Ok(Py::Date(date));
    };
    let minute = num("minute").unwrap_or(0);
    let second = num("second").unwrap_or(0);
    if hour > 23 {
        return Err(err("hour must be in 0..23".into()));
    }
    if minute > 59 {
        return Err(err("minute must be in 0..59".into()));
    }
    if second > 59 {
        return Err(err("second must be in 0..59".into()));
    }
    let micro = match caps
        .name("fraction")
        .map(|m| m.as_str())
        .filter(|f| !f.is_empty())
    {
        Some(f) => {
            let mut f: String = f.chars().take(6).collect();
            while f.len() < 6 {
                f.push('0');
            }
            f.parse().unwrap_or(0)
        }
        None => 0,
    };
    let tz = if caps.name("tz_sign").is_some() {
        let h = num("tz_hour").unwrap_or(0) as i32;
        let m = num("tz_minute").unwrap_or(0) as i32;
        let offset = h * 3600 + m * 60;
        if offset >= 86400 {
            return Err(err("offset must be a timedelta strictly between -timedelta(hours=24) and timedelta(hours=24).".into()));
        }
        Some(if caps.name("tz_sign").map(|m| m.as_str()) == Some("-") {
            -offset
        } else {
            offset
        })
    } else if caps.name("tz").is_some() {
        Some(0)
    } else {
        None
    };
    Ok(Py::DateTime(DateTime {
        date,
        hour,
        minute,
        second,
        micro,
        tz,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn load(text: &str) -> Py {
        safe_load(text, "<test>").unwrap()
    }

    #[test]
    fn yaml_11_types() {
        let d = load(
            "enhance: off\nlanguage: no\nmax: 1:30:00\nsize: 0755\nsim: 7e-1\nx: 0x0a\ny: 1_0\nz: .5\nn: ~\nq: 'off'\n",
        );
        let Py::Dict(d) = d else { panic!("a mapping") };
        assert_eq!(d.get_str("enhance"), Some(&Py::Bool(false)));
        assert_eq!(d.get_str("language"), Some(&Py::Bool(false)));
        assert_eq!(d.get_str("max"), Some(&Py::Int(5400.into())));
        assert_eq!(d.get_str("size"), Some(&Py::Int(493.into())));
        assert_eq!(d.get_str("sim"), Some(&Py::Str("7e-1".into())));
        assert_eq!(d.get_str("x"), Some(&Py::Int(10.into())));
        assert_eq!(d.get_str("y"), Some(&Py::Int(10.into())));
        assert_eq!(d.get_str("z"), Some(&Py::Float(0.5)));
        assert_eq!(d.get_str("n"), Some(&Py::None));
        assert_eq!(d.get_str("q"), Some(&Py::Str("off".into())));
    }

    #[test]
    fn dates_merges_and_errors() {
        let Py::Dict(d) = load(
            "a: 2024-01-31\nb: 2024-01-31T10:00:00Z\nbase: &b {x: 1, y: 2}\nc:\n  <<: *b\n  y: 3\n",
        ) else {
            panic!("a mapping")
        };
        assert_eq!(d.get_str("a").map(Py::to_str), Some("2024-01-31".into()));
        assert_eq!(
            d.get_str("b").map(Py::to_str),
            Some("2024-01-31 10:00:00+00:00".into())
        );
        assert_eq!(
            d.get_str("c").map(Py::repr),
            Some("{'x': 1, 'y': 3}".into())
        );
        assert_eq!(
            safe_load("workers: [1, 2\n", "f").unwrap_err().kind,
            YamlErrorKind::Parser
        );
        assert_eq!(load(""), Py::None);
        assert_eq!(
            safe_load("a: 2024-02-30\n", "f").unwrap_err().message,
            "day is out of range for month"
        );
    }
}
