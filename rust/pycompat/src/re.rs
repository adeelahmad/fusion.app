//! Python's `re` for str patterns, on fancy-regex. The syntax fancy-regex spells differently is
//! rewritten (`\Z`, `$`, `(?P=name)`, `{,n}`, a `{` that starts no repeat, a `[` inside a class,
//! `(?#...)`), and the classes take Python's meaning: `\w` is `str.isalnum()` and `_` (letters and
//! every kind of number, no marks), `\d` is `str.isdecimal()`, `\s` is `str.isspace()` (with the
//! four separators U+001C to U+001F), and `\b` falls between Python's `\w` and the rest. Checked
//! against Python 3.11 over every code point: its `\w`, `\d` and `\s` are exactly the categories
//! L and N, Nd, and the SPACES table.
//!
//! `sub` takes Python's replacement templates (`\1`, `\g<1>`, `\g<name>`, `\n`), `split` and
//! `findall` give groups as Python gives them, and empty matches next to a match are kept as
//! Python 3.7 and later keep them.

use std::sync::Arc;

use fancy_regex::{Captures, Regex, RegexBuilder};

pub const IGNORECASE: u32 = 2;
pub const MULTILINE: u32 = 8;
pub const DOTALL: u32 = 16;
pub const VERBOSE: u32 = 64;
pub const ASCII: u32 = 256;

const WORD: &str = r"\p{L}\p{N}_";
const SPACE: &str = r"\t\n\x0B\x0C\r\x1C-\x1F \x{85}\x{A0}\x{1680}\x{2000}-\x{200A}\x{2028}\x{2029}\x{202F}\x{205F}\x{3000}";
const AWORD: &str = r"A-Za-z0-9_";
const ASPACE: &str = r"\t\n\x0B\x0C\r ";

/// How many steps one search may take, under a second. Python has no such limit; the engine's own million ended the
/// search of a page after some 6,000 characters that had no date in them, and what came later wasn't found.
const STEPS: usize = 50_000_000;

/// A compiled pattern.
#[derive(Clone, Debug)]
pub struct Re {
    pub pattern: String,
    pub flags: u32,
    re: Arc<Regex>,
    full: Arc<Regex>,
    groups: usize,
    names: Vec<(String, usize)>,
}

/// One match: where it is, and its groups (None where a group took no part).
#[derive(Clone, Debug, PartialEq)]
pub struct Match {
    pub start: usize,
    pub end: usize,
    pub groups: Vec<Option<(usize, usize)>>,
    text: Arc<str>,
}

impl Match {
    /// `m.group(0)`.
    pub fn as_str(&self) -> &str {
        &self.text[self.start..self.end]
    }

    /// `m.group(i)`: None for a group that took no part.
    pub fn group(&self, i: usize) -> Option<&str> {
        if i == 0 {
            return Some(self.as_str());
        }
        self.groups
            .get(i - 1)
            .copied()
            .flatten()
            .map(|(a, b)| &self.text[a..b])
    }

    /// `m.start()` and `m.end()` in characters, as Python counts them.
    pub fn span_chars(&self) -> (usize, usize) {
        (
            self.text[..self.start].chars().count(),
            self.text[..self.end].chars().count(),
        )
    }
}

fn classes(c: char, flags: u32, in_class: bool) -> Option<String> {
    let ascii = flags & ASCII != 0;
    let (word, space) = if ascii {
        (AWORD, ASPACE)
    } else {
        (WORD, SPACE)
    };
    let digit = if ascii { "0-9" } else { r"\p{Nd}" };
    let inner = match c {
        'w' => word,
        's' => space,
        'd' => digit,
        'W' | 'S' | 'D' => {
            let pos = match c {
                'W' => word,
                'S' => space,
                _ => digit,
            };
            return Some(format!("[^{pos}]"));
        }
        _ => return None,
    };
    Some(if in_class {
        inner.to_string()
    } else {
        format!("[{inner}]")
    })
}

/// A quantifier `{m}`, `{m,}`, `{m,n}` or `{,n}` at `i`: its rewritten form and where it ends.
fn repeat(chars: &[char], i: usize) -> Option<(String, usize)> {
    let close = chars[i..].iter().position(|&c| c == '}')? + i;
    let body: String = chars[i + 1..close].iter().collect();
    let (lo, hi) = match body.split_once(',') {
        Some((a, b)) => (a, Some(b)),
        None => (body.as_str(), None),
    };
    let digits = |s: &str| s.chars().all(|c| c.is_ascii_digit());
    if !digits(lo)
        || hi.is_some_and(|h| !digits(h))
        || (lo.is_empty() && hi.is_none_or(str::is_empty))
    {
        return None;
    }
    let lo = if lo.is_empty() { "0" } else { lo };
    Some((
        match hi {
            Some(h) => format!("{{{lo},{h}}}"),
            None => format!("{{{lo}}}"),
        },
        close,
    ))
}

/// Python's pattern syntax and classes as fancy-regex's.
pub fn translate(p: &str, flags: u32) -> String {
    let chars: Vec<char> = p.chars().collect();
    let word = if flags & ASCII != 0 { AWORD } else { WORD };
    let boundary = format!("(?:(?<=[{word}])(?![{word}])|(?<![{word}])(?=[{word}]))");
    let inside = format!("(?:(?<=[{word}])(?=[{word}])|(?<![{word}])(?![{word}]))");
    let mut out = String::with_capacity(p.len() + 16);
    let mut i = 0;
    let mut class = false;
    let mut class_start = 0;
    let verbose = flags & VERBOSE != 0;
    while i < chars.len() {
        let c = chars[i];
        // re.VERBOSE: whitespace and # comments left out, except in a set or escaped
        if verbose && !class && c != '\\' {
            if matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0b' | '\x0c') {
                i += 1;
                continue;
            }
            if c == '#' {
                while i < chars.len() && chars[i] != '\n' {
                    i += 1;
                }
                continue;
            }
        }
        if c == '\\' {
            let Some(&n) = chars.get(i + 1) else {
                out.push_str("\\\\");
                break;
            };
            i += 2;
            if verbose && matches!(n, ' ' | '\t' | '\n' | '\r' | '\x0b' | '\x0c' | '#') {
                out.push_str(&format!("\\x{{{:x}}}", n as u32));
                continue;
            }
            if let Some(cls) = classes(n, flags, class) {
                out.push_str(&cls);
                continue;
            }
            match n {
                'Z' if !class => out.push_str("\\z"),
                'b' if !class => out.push_str(&boundary),
                'B' if !class => out.push_str(&inside),
                'b' => out.push_str("\\x08"),
                'u' | 'U' => {
                    let len = if n == 'u' { 4 } else { 8 };
                    let hex: String = chars[i..(i + len).min(chars.len())].iter().collect();
                    out.push_str(&format!("\\x{{{hex}}}"));
                    i += len;
                }
                _ => {
                    out.push('\\');
                    out.push(n);
                }
            }
            continue;
        }
        if class {
            match c {
                ']' if i > class_start => {
                    class = false;
                    out.push(']');
                }
                '[' => out.push_str("\\["),
                '&' | '~' | '-' if chars.get(i + 1) == Some(&c) => {
                    out.push('\\');
                    out.push(c);
                }
                _ => out.push(c),
            }
            i += 1;
            continue;
        }
        match c {
            '[' => {
                class = true;
                out.push('[');
                if chars.get(i + 1) == Some(&'^') {
                    out.push('^');
                    i += 1;
                }
                if chars.get(i + 1) == Some(&']') {
                    out.push_str("\\]");
                    i += 1;
                }
                class_start = i + 1;
            }
            '$' if flags & MULTILINE == 0 => out.push_str("(?=\\n?\\z)"),
            '{' => match repeat(&chars, i) {
                Some((q, end)) => {
                    out.push_str(&q);
                    i = end;
                }
                None => out.push_str("\\{"),
            },
            '}' => out.push_str("\\}"),
            '(' if chars[i..].starts_with(&['(', '?', '#']) => {
                match chars[i..].iter().position(|&c| c == ')') {
                    Some(n) => i += n,
                    None => out.push('('),
                }
            }
            '(' if chars[i..].starts_with(&['(', '?', 'P', '=']) => {
                match chars[i..].iter().position(|&c| c == ')').map(|n| i + n) {
                    Some(end) => {
                        let name: String = chars[i + 4..end].iter().collect();
                        out.push_str(&format!("\\k<{name}>"));
                        i = end;
                    }
                    None => out.push('('),
                }
            }
            _ => out.push(c),
        }
        i += 1;
    }
    out
}

fn prefix(flags: u32) -> String {
    let mut f = String::new();
    if flags & IGNORECASE != 0 {
        f.push('i');
    }
    if flags & MULTILINE != 0 {
        f.push('m');
    }
    if flags & DOTALL != 0 {
        f.push('s');
    }
    if f.is_empty() { f } else { format!("(?{f})") }
}

/// The group names of a pattern and their numbers, as Python numbers groups.
fn group_names(p: &str, flags: u32) -> (usize, Vec<(String, usize)>) {
    let chars: Vec<char> = p.chars().collect();
    let (mut n, mut names, mut i, mut class) = (0, Vec::new(), 0, false);
    while i < chars.len() {
        match chars[i] {
            '\\' => i += 1,
            '#' if flags & VERBOSE != 0 && !class => {
                while i < chars.len() && chars[i] != '\n' {
                    i += 1;
                }
            }
            '[' if !class => class = true,
            ']' if class => class = false,
            '(' if !class => {
                if chars.get(i + 1) != Some(&'?') {
                    n += 1;
                } else if chars[i..].starts_with(&['(', '?', 'P', '<'])
                    || (chars[i..].starts_with(&['(', '?', '<'])
                        && !matches!(chars.get(i + 3), Some('=' | '!')))
                {
                    n += 1;
                    let from = i + if chars[i + 2] == 'P' { 4 } else { 3 };
                    let end = chars[from..]
                        .iter()
                        .position(|&c| c == '>')
                        .map_or(from, |k| from + k);
                    names.push((chars[from..end].iter().collect(), n));
                }
            }
            _ => {}
        }
        i += 1;
    }
    (n, names)
}

#[derive(Clone, Copy, PartialEq)]
enum Last {
    Nothing,
    Anchor,
    Atom,
    Repeat,
    Modified,
}

/// The error Python's `re` gives first for a pattern it refuses, for the mistakes people make
/// (parentheses, sets, repeats, escapes, group references); None where it reads it (fancy-regex
/// then has the last word).
pub fn python_error(p: &str) -> Option<String> {
    let c: Vec<char> = p.chars().collect();
    let at = |msg: String, pos: usize| Some(format!("{msg} at position {pos}"));
    let mut i = 0;
    let mut stack: Vec<(usize, Option<usize>)> = Vec::new();
    let mut groups = 0usize;
    let mut closed: Vec<usize> = Vec::new();
    let mut names: Vec<String> = Vec::new();
    let mut last = Last::Nothing;
    let hex = |from: usize, n: usize| {
        (from..from + n).all(|k| c.get(k).is_some_and(char::is_ascii_hexdigit))
    };
    while i < c.len() {
        let ch = c[i];
        match ch {
            '\\' => {
                let Some(&n) = c.get(i + 1) else {
                    return at("bad escape (end of pattern)".into(), i);
                };
                if n.is_ascii_digit() {
                    if n == '0' {
                        let mut j = i + 2;
                        while j < i + 4 && c.get(j).is_some_and(|d| ('0'..='7').contains(d)) {
                            j += 1;
                        }
                        i = j;
                        last = Last::Atom;
                        continue;
                    }
                    let mut j = i + 1;
                    while j < i + 3 && c.get(j).is_some_and(char::is_ascii_digit) {
                        j += 1;
                    }
                    let digits: String = c[i + 1..j].iter().collect();
                    let g: usize = digits.parse().unwrap_or(0);
                    if g > groups || !closed.contains(&g) {
                        if g <= groups {
                            return at("cannot refer to an open group".into(), i);
                        }
                        return at(format!("invalid group reference {g}"), i + 1);
                    }
                    i = j;
                    last = Last::Atom;
                    continue;
                }
                if n.is_ascii_alphabetic() {
                    match n {
                        'A' | 'Z' | 'b' | 'B' => last = Last::Anchor,
                        'd' | 'D' | 's' | 'S' | 'w' | 'W' | 'a' | 'f' | 'n' | 'r' | 't' | 'v' => {
                            last = Last::Atom
                        }
                        'x' | 'u' | 'U' => {
                            let len = match n {
                                'x' => 2,
                                'u' => 4,
                                _ => 8,
                            };
                            if !hex(i + 2, len) {
                                let got: String = c[i..(i + 2 + len).min(c.len())].iter().collect();
                                return at(format!("incomplete escape {got}"), i);
                            }
                            i += 2 + len;
                            last = Last::Atom;
                            continue;
                        }
                        'N' => last = Last::Atom,
                        other => return at(format!("bad escape \\{other}"), i),
                    }
                } else {
                    last = Last::Atom;
                }
                i += 2;
                continue;
            }
            '[' => {
                let open = i;
                let mut j = i + 1;
                if c.get(j) == Some(&'^') {
                    j += 1;
                }
                let first = j;
                loop {
                    let Some(&x) = c.get(j) else {
                        return at("unterminated character set".into(), open);
                    };
                    if x == ']' && j > first {
                        break;
                    }
                    let (lo, lo_at, next) = if x == '\\' {
                        let Some(&n) = c.get(j + 1) else {
                            return at("unterminated character set".into(), open);
                        };
                        if n.is_ascii_alphabetic()
                            && !matches!(
                                n,
                                'd' | 'D'
                                    | 's'
                                    | 'S'
                                    | 'w'
                                    | 'W'
                                    | 'a'
                                    | 'b'
                                    | 'f'
                                    | 'n'
                                    | 'r'
                                    | 't'
                                    | 'v'
                                    | 'x'
                                    | 'u'
                                    | 'U'
                                    | 'N'
                            )
                        {
                            return at(format!("bad escape \\{n}"), j);
                        }
                        (None, j, j + 2)
                    } else {
                        (Some(x), j, j + 1)
                    };
                    j = next;
                    if c.get(j) == Some(&'-') && c.get(j + 1).is_some_and(|&y| y != ']') {
                        let hi = c[j + 1];
                        if let Some(lo) = lo
                            && hi != '\\'
                            && hi < lo
                        {
                            return at(format!("bad character range {lo}-{hi}"), lo_at);
                        }
                        j += if hi == '\\' { 3 } else { 2 };
                    }
                }
                i = j + 1;
                last = Last::Atom;
                continue;
            }
            '(' => {
                if c.get(i + 1) == Some(&'?') {
                    match c.get(i + 2) {
                        Some(':' | '=' | '!' | '>') => {
                            stack.push((i, None));
                            i += 3;
                        }
                        Some('<') => match c.get(i + 3) {
                            Some('=' | '!') => {
                                stack.push((i, None));
                                i += 4;
                            }
                            _ => {
                                let got: String = c[i + 1..(i + 4).min(c.len())].iter().collect();
                                return at(format!("unknown extension {got}"), i + 1);
                            }
                        },
                        Some('P') => match c.get(i + 3) {
                            Some('<') => {
                                let from = i + 4;
                                let end =
                                    c[from..].iter().position(|&x| x == '>').map(|k| from + k);
                                let Some(end) = end else {
                                    return at("missing >, unterminated name".into(), from);
                                };
                                let name: String = c[from..end].iter().collect();
                                let ok = name
                                    .chars()
                                    .next()
                                    .is_some_and(|f| f == '_' || crate::text::is_alpha(f))
                                    && name.chars().all(|x| x == '_' || crate::text::is_alnum(x));
                                if name.is_empty() {
                                    return at("missing group name".into(), from);
                                }
                                if !ok {
                                    return at(
                                        format!(
                                            "bad character in group name {}",
                                            crate::text::str_repr(&name)
                                        ),
                                        from,
                                    );
                                }
                                groups += 1;
                                names.push(name);
                                stack.push((i, Some(groups)));
                                i = end + 1;
                            }
                            Some('=') => {
                                let from = i + 4;
                                let end =
                                    c[from..].iter().position(|&x| x == ')').map(|k| from + k);
                                let Some(end) = end else {
                                    return at("missing ), unterminated name".into(), from);
                                };
                                let name: String = c[from..end].iter().collect();
                                if !names.contains(&name) {
                                    return at(
                                        format!(
                                            "unknown group name {}",
                                            crate::text::str_repr(&name)
                                        ),
                                        from,
                                    );
                                }
                                i = end + 1;
                                last = Last::Atom;
                                continue;
                            }
                            _ => {
                                let got: String = c[i + 1..(i + 4).min(c.len())].iter().collect();
                                return at(format!("unknown extension {got}"), i + 1);
                            }
                        },
                        Some('#') => {
                            match c[i..].iter().position(|&x| x == ')') {
                                Some(k) => i += k + 1,
                                None => return at("missing ), unterminated comment".into(), i),
                            }
                            continue;
                        }
                        Some(f) if "aiLmsux-".contains(*f) => {
                            let mut j = i + 2;
                            while c.get(j).is_some_and(|x| "aiLmsux-".contains(*x)) {
                                j += 1;
                            }
                            match c.get(j) {
                                Some(')') => {
                                    if i != 0 {
                                        return at(
                                            "global flags not at the start of the expression"
                                                .into(),
                                            i,
                                        );
                                    }
                                    i = j + 1;
                                    continue;
                                }
                                Some(':') => {
                                    stack.push((i, None));
                                    i = j + 1;
                                }
                                Some(_) => {
                                    return at("unknown flag".into(), j);
                                }
                                None => return at("missing -, : or )".into(), j),
                            }
                        }
                        Some(other) => {
                            return at(format!("unknown extension ?{other}"), i + 1);
                        }
                        None => return at("unexpected end of pattern".into(), i + 2),
                    }
                } else {
                    groups += 1;
                    stack.push((i, Some(groups)));
                    i += 1;
                }
                last = Last::Nothing;
                continue;
            }
            ')' => {
                let Some((_, g)) = stack.pop() else {
                    return at("unbalanced parenthesis".into(), i);
                };
                if let Some(g) = g {
                    closed.push(g);
                }
                last = Last::Atom;
            }
            '|' => last = Last::Nothing,
            '^' | '$' => last = Last::Anchor,
            '*' | '+' | '?' | '{' => {
                let mut end = i + 1;
                if ch == '{' {
                    match repeat(&c, i) {
                        Some((q, close)) => {
                            let nums: Vec<&str> = q
                                .trim_matches(|x| x == '{' || x == '}')
                                .split(',')
                                .collect();
                            if let [lo, hi] = nums.as_slice()
                                && let (Ok(lo), Ok(hi)) = (lo.parse::<u64>(), hi.parse::<u64>())
                                && lo > hi
                            {
                                return at("min repeat greater than max repeat".into(), i + 1);
                            }
                            end = close + 1;
                        }
                        None => {
                            last = Last::Atom;
                            i += 1;
                            continue;
                        }
                    }
                }
                match last {
                    Last::Nothing | Last::Anchor => return at("nothing to repeat".into(), i),
                    Last::Modified => return at("multiple repeat".into(), i),
                    Last::Repeat if ch == '?' || ch == '+' => last = Last::Modified,
                    Last::Repeat => return at("multiple repeat".into(), i),
                    Last::Atom => last = Last::Repeat,
                }
                i = end;
                continue;
            }
            _ => last = Last::Atom,
        }
        i += 1;
    }
    if let Some(&(pos, _)) = stack.last() {
        return at("missing ), unterminated subpattern".into(), pos);
    }
    None
}

/// `re.compile(pattern, flags)`; Err with fancy-regex's reason where it can't read the pattern.
pub fn compile(pattern: &str, flags: u32) -> Result<Re, String> {
    if flags & VERBOSE == 0
        && !pattern.starts_with("(?x")
        && let Some(e) = python_error(pattern)
    {
        return Err(e);
    }
    let body = translate(pattern, flags);
    let pre = prefix(flags);
    let built = |p: String| -> Result<Regex, String> {
        RegexBuilder::new(&p)
            .backtrack_limit(STEPS)
            .build()
            .map_err(|e| e.to_string())
    };
    let re = built(format!("{pre}{body}"))?;
    let full = built(format!("{pre}\\A(?:{body})\\z"))?;
    let (groups, names) = group_names(pattern, flags);
    Ok(Re {
        pattern: pattern.to_string(),
        flags,
        re: Arc::new(re),
        full: Arc::new(full),
        groups,
        names,
    })
}

/// A pattern of the program's own, compiled once.
#[macro_export]
macro_rules! re {
    ($pattern:expr) => {
        $crate::re!($pattern, 0)
    };
    ($pattern:expr, $flags:expr) => {{
        static RE: std::sync::LazyLock<$crate::re::Re> = std::sync::LazyLock::new(|| {
            // INFALLIBLE: the program's own patterns are fixed and compile (the tests compile each)
            $crate::re::compile($pattern, $flags).expect("a fixed pattern")
        });
        &*RE
    }};
}

impl Re {
    fn to_match(&self, caps: &Captures<'_, str>, text: &Arc<str>) -> Match {
        let m0 = caps.get(0);
        let (start, end) = m0.map_or((0, 0), |m| (m.start(), m.end()));
        Match {
            start,
            end,
            groups: (1..=self.groups)
                .map(|g| caps.get(g).map(|m| (m.start(), m.end())))
                .collect(),
            text: Arc::clone(text),
        }
    }

    /// The number of a named group.
    pub fn group_index(&self, name: &str) -> Option<usize> {
        self.names.iter().find(|(n, _)| n == name).map(|(_, i)| *i)
    }

    pub fn groups(&self) -> usize {
        self.groups
    }

    /// `pattern.search(text)`. A pattern that runs out of backtracking finds nothing.
    pub fn search(&self, text: &str) -> Option<Match> {
        self.search_from(text, 0)
    }

    /// `pattern.search(text, pos)`, with `pos` in bytes.
    pub fn search_from(&self, text: &str, pos: usize) -> Option<Match> {
        self.search_in(&Arc::from(text), pos)
    }

    fn search_in(&self, text: &Arc<str>, pos: usize) -> Option<Match> {
        let caps = self.re.captures_from_pos(&**text, pos).ok()??;
        Some(self.to_match(&caps, text))
    }

    /// `pattern.match(text)`: a match at the start.
    pub fn match_start(&self, text: &str) -> Option<Match> {
        self.search(text).filter(|m| m.start == 0)
    }

    /// `pattern.fullmatch(text)`.
    pub fn fullmatch(&self, text: &str) -> Option<Match> {
        let caps = self.full.captures(text).ok()??;
        Some(self.to_match(&caps, &Arc::from(text)))
    }

    pub fn is_match(&self, text: &str) -> bool {
        self.re.is_match(text).unwrap_or(false)
    }

    /// `pattern.finditer(text)`: non-overlapping; after an empty match the next may not be empty at
    /// the same place (Python 3.7's rule), so an empty match right after a longer one is kept.
    pub fn find_iter(&self, text: &str) -> Vec<Match> {
        let text: Arc<str> = Arc::from(text);
        let mut out = Vec::new();
        let mut pos = 0;
        let mut must_advance = false;
        while pos <= text.len() {
            let mut found = self.search_in(&text, pos);
            if must_advance
                && found
                    .as_ref()
                    .is_some_and(|m| m.start == pos && m.end == pos)
            {
                let step = text[pos..].chars().next().map_or(0, char::len_utf8);
                if step == 0 {
                    break;
                }
                found = self.search_in(&text, pos + step);
            }
            let Some(m) = found else {
                break;
            };
            must_advance = m.start == m.end;
            pos = m.end;
            out.push(m);
        }
        out
    }

    /// `pattern.findall(text)`: the whole matches, or the one group, or every group (None as "").
    pub fn findall(&self, text: &str) -> Vec<Vec<String>> {
        self.find_iter(text)
            .into_iter()
            .map(|m| {
                if self.groups == 0 {
                    vec![m.as_str().to_string()]
                } else {
                    (1..=self.groups)
                        .map(|g| m.group(g).unwrap_or("").to_string())
                        .collect()
                }
            })
            .collect()
    }

    /// `pattern.sub(repl, text, count)` with a Python template (`\1`, `\g<name>`, `\n`).
    pub fn sub(&self, repl: &str, text: &str, count: usize) -> Result<String, String> {
        let template = parse_template(repl, self)?;
        Ok(self.sub_with(text, count, |m| expand(&template, m)))
    }

    /// `pattern.sub(function, text, count)`.
    pub fn sub_with(
        &self,
        text: &str,
        count: usize,
        mut f: impl FnMut(&Match) -> String,
    ) -> String {
        let mut out = String::with_capacity(text.len());
        let mut last = 0;
        for (n, m) in self.find_iter(text).into_iter().enumerate() {
            if count > 0 && n >= count {
                break;
            }
            out.push_str(&text[last..m.start]);
            out.push_str(&f(&m));
            last = m.end;
        }
        out.push_str(&text[last..]);
        out
    }

    /// `pattern.split(text, maxsplit)`: the pieces and, between them, every group (None as None).
    pub fn split(&self, text: &str, maxsplit: usize) -> Vec<Option<String>> {
        let mut out = Vec::new();
        let mut last = 0;
        for (n, m) in self.find_iter(text).into_iter().enumerate() {
            if maxsplit > 0 && n >= maxsplit {
                break;
            }
            out.push(Some(text[last..m.start].to_string()));
            for g in 1..=self.groups {
                out.push(m.group(g).map(str::to_string));
            }
            last = m.end;
        }
        out.push(Some(text[last..].to_string()));
        out
    }

    /// `pattern.split(text)` for a pattern without groups: the pieces.
    pub fn split_plain(&self, text: &str) -> Vec<String> {
        self.split(text, 0)
            .into_iter()
            .map(Option::unwrap_or_default)
            .collect()
    }
}

enum Part {
    Text(String),
    Group(usize),
}

fn parse_template(repl: &str, re: &Re) -> Result<Vec<Part>, String> {
    let chars: Vec<char> = repl.chars().collect();
    let mut parts = Vec::new();
    let mut lit = String::new();
    let mut i = 0;
    let flush = |lit: &mut String, parts: &mut Vec<Part>| {
        if !lit.is_empty() {
            parts.push(Part::Text(std::mem::take(lit)));
        }
    };
    while i < chars.len() {
        let c = chars[i];
        if c != '\\' {
            lit.push(c);
            i += 1;
            continue;
        }
        let Some(&n) = chars.get(i + 1) else {
            return Err("bad escape (end of pattern)".into());
        };
        i += 2;
        match n {
            'g' => {
                if chars.get(i) != Some(&'<') {
                    return Err("missing <".into());
                }
                let end = chars[i..]
                    .iter()
                    .position(|&c| c == '>')
                    .ok_or("missing >, unterminated name")?
                    + i;
                let name: String = chars[i + 1..end].iter().collect();
                let g = match name.parse::<usize>() {
                    Ok(g) => g,
                    Err(_) => re
                        .group_index(&name)
                        .ok_or_else(|| format!("unknown group name '{name}'"))?,
                };
                if g > re.groups {
                    return Err(format!("invalid group reference {g}"));
                }
                flush(&mut lit, &mut parts);
                parts.push(Part::Group(g));
                i = end + 1;
            }
            '0'..='9' => {
                let mut digits = n.to_string();
                if let Some(&d) = chars.get(i)
                    && d.is_ascii_digit()
                {
                    digits.push(d);
                    i += 1;
                }
                let g: usize = digits.parse().unwrap_or(0);
                if g > re.groups {
                    return Err(format!("invalid group reference {g}"));
                }
                flush(&mut lit, &mut parts);
                parts.push(Part::Group(g));
            }
            'n' => lit.push('\n'),
            't' => lit.push('\t'),
            'r' => lit.push('\r'),
            'f' => lit.push('\x0c'),
            'v' => lit.push('\x0b'),
            'a' => lit.push('\x07'),
            'b' => lit.push('\x08'),
            '\\' => lit.push('\\'),
            c if c.is_ascii_alphabetic() => return Err(format!("bad escape \\{c}")),
            c => {
                lit.push('\\');
                lit.push(c);
            }
        }
    }
    flush(&mut lit, &mut parts);
    Ok(parts)
}

fn expand(template: &[Part], m: &Match) -> String {
    let mut out = String::new();
    for p in template {
        match p {
            Part::Text(t) => out.push_str(t),
            Part::Group(g) => out.push_str(m.group(*g).unwrap_or("")),
        }
    }
    out
}

/// `re.escape(text)`: Python 3.7's set, the characters special in a pattern and the whitespace.
pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if "()[]{}?*+-|^$\\.&~# \t\n\r\x0b\x0c".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(p: &str, flags: u32, s: &str) -> Vec<String> {
        compile(p, flags)
            .unwrap()
            .find_iter(s)
            .iter()
            .map(|m| m.as_str().to_string())
            .collect()
    }

    #[test]
    fn classes_are_pythons() {
        // marks are not \w in Python; numbers of every kind are
        assert_eq!(all(r"\w+", 0, "सब्सक्राइब ½x"), ["सब", "सक", "र", "इब", "½x"]);
        assert_eq!(all(r"[^\W\d_]+", 0, "ab12_cd ²x"), ["ab", "cd", "²x"]);
        assert_eq!(all(r"\s+", 0, "a\x1cb c"), ["\x1c", " "]);
        assert_eq!(all(r"\bi\b", 0, "i think i'm hi"), ["i", "i"]);
        assert_eq!(all(r"\d+", 0, "٣4²"), ["٣4"]);
    }

    #[test]
    fn syntax_python_has() {
        assert!(compile(r"a{", 0).unwrap().is_match("a{"));
        assert_eq!(all(r"a{,2}", 0, "aaa"), ["aa", "a", ""]);
        assert!(compile(r"x$", 0).unwrap().is_match("x\n"));
        assert!(!compile(r"x\Z", 0).unwrap().is_match("x\n"));
        let re = compile(r"(?P<a>\w)(?P=a)", 0).unwrap();
        assert_eq!(re.search("xyzzy").unwrap().as_str(), "zz");
        assert_eq!(re.group_index("a"), Some(1));
        assert_eq!(compile(r"[]a]", 0).unwrap().find_iter("]a").len(), 2);
    }

    #[test]
    fn sub_split_findall_as_python() {
        let re = compile(r"\s+([,.!?;:])", 0).unwrap();
        assert_eq!(re.sub(r"\1", "a , b .", 0).unwrap(), "a, b.");
        let re = compile(r"(-)", 0).unwrap();
        assert_eq!(
            re.split("a-b", 0),
            [Some("a".into()), Some("-".into()), Some("b".into())]
        );
        assert_eq!(
            compile(r"x*", 0).unwrap().sub("-", "abxd", 0).unwrap(),
            "-a-b--d-"
        );
        assert_eq!(
            compile(r"(a)(b)?", 0).unwrap().findall("ab a"),
            [
                vec!["a".to_string(), "b".to_string()],
                vec!["a".to_string(), String::new()]
            ]
        );
        assert!(compile("a", 0).unwrap().sub(r"\q", "a", 0).is_err());
        for (p, e) in [
            ("(", "missing ), unterminated subpattern at position 0"),
            ("(a(b", "missing ), unterminated subpattern at position 2"),
            ("a)", "unbalanced parenthesis at position 1"),
            ("*a", "nothing to repeat at position 0"),
            ("a**", "multiple repeat at position 2"),
            ("[^]", "unterminated character set at position 0"),
            ("a\\", "bad escape (end of pattern) at position 1"),
            ("[\\q]", "bad escape \\q at position 1"),
            ("a{2,1}", "min repeat greater than max repeat at position 2"),
            ("(?<n>a)", "unknown extension ?<n at position 1"),
            ("\\b*", "nothing to repeat at position 2"),
            ("x{2}{3}", "multiple repeat at position 4"),
            ("[z-a]", "bad character range z-a at position 1"),
            ("(?P<1>a)", "bad character in group name '1' at position 4"),
            ("(?P=x)", "unknown group name 'x' at position 4"),
            ("(a)\\2", "invalid group reference 2 at position 4"),
            (
                "a(?i)b",
                "global flags not at the start of the expression at position 1",
            ),
        ] {
            assert_eq!(python_error(p).as_deref(), Some(e), "{p}");
        }
        for p in [
            "a*?", "a*+", "a++", "a{,}", "(?i)a", "[]a]", "(?:a)", "(?=a)", "(?<=a)b",
        ] {
            assert_eq!(python_error(p), None, "{p}");
        }
        assert_eq!(
            escape("a-b.c!\"#%&',/:;<=>@`~ é_\t"),
            "a\\-b\\.c!\"\\#%\\&',/:;<=>@`\\~\\ é_\\\t"
        );
    }
}
