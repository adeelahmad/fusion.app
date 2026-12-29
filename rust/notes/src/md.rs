//! Words as Markdown: HTML turned into it, and Markdown whose links are pointed at where things went.

use pulldown_cmark::{Event, LinkType, Options, Parser, Tag, TagEnd};
use scraper::{ElementRef, Html, Node, Selector};

/// Where a link goes now: given what the note says and whether it's a picture. `None` leaves it as it is.
pub type Go<'a> = &'a mut dyn FnMut(&str, bool) -> Option<String>;

/// A box to tick, until the list it's in turns it into `[x]`.
const TICKED: char = '\u{1}';
const OPEN: char = '\u{2}';
/// How deep a page is followed: what's under it is taken as plain words.
const DEEP: usize = 120;

pub fn select(s: &str) -> Option<Selector> {
    Selector::parse(s).ok()
}

fn has(e: ElementRef, class: &str) -> bool {
    e.value().classes().any(|c| c == class)
}

fn skipped(e: ElementRef) -> bool {
    matches!(
        e.value().name(),
        "script" | "style" | "noscript" | "template" | "nav" | "head" | "button" | "svg" | "select"
    )
}

fn is_block(e: ElementRef) -> bool {
    matches!(
        e.value().name(),
        "p" | "div"
            | "section"
            | "article"
            | "main"
            | "header"
            | "footer"
            | "aside"
            | "ul"
            | "ol"
            | "li"
            | "dl"
            | "dt"
            | "dd"
            | "blockquote"
            | "pre"
            | "table"
            | "figure"
            | "figcaption"
            | "address"
            | "hr"
            | "body"
            | "html"
            | "details"
            | "summary"
            | "form"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
    ) || (e.value().name() == "object" && kids(e).any(is_block))
        || (e.value().name() == "span" && has(e, "katex-display"))
}

fn kids(e: ElementRef<'_>) -> impl Iterator<Item = ElementRef<'_>> {
    e.children().filter_map(ElementRef::wrap)
}

/// A page's words, from its body.
pub fn html(text: &str, go: Go) -> String {
    let page = Html::parse_document(text);
    let root = select("body")
        .and_then(|s| page.select(&s).next())
        .unwrap_or_else(|| page.root_element());
    element(root, go)
}

pub fn element(root: ElementRef, go: Go) -> String {
    let mut w = Writer { go };
    let out = w.blocks(root, 0).join("\n\n");
    let out = out.replace(TICKED, "☑ ").replace(OPEN, "☐ ");
    out.trim().to_string()
}

struct Writer<'a> {
    go: Go<'a>,
}

impl Writer<'_> {
    fn blocks(&mut self, e: ElementRef, deep: usize) -> Vec<String> {
        if deep > DEEP {
            let t = collapse(&e.text().collect::<String>());
            return if t.trim().is_empty() {
                Vec::new()
            } else {
                vec![escape(t.trim())]
            };
        }
        let mut out: Vec<String> = Vec::new();
        let mut line = String::new();
        for n in e.children() {
            match n.value() {
                Node::Text(t) => line.push_str(&escape(&collapse(t))),
                Node::Element(_) => {
                    let Some(c) = ElementRef::wrap(n) else {
                        continue;
                    };
                    if skipped(c) {
                        continue;
                    }
                    if is_block(c) {
                        flush(&mut line, &mut out);
                        let made = self.block(c, deep + 1);
                        out.extend(made);
                    } else {
                        line.push_str(&self.inline(c, deep + 1, Marks::default()));
                    }
                }
                _ => {}
            }
        }
        flush(&mut line, &mut out);
        // a box on its own line belongs to the words after it
        let mut i = 0;
        while i + 1 < out.len() {
            if matches!(out[i].as_str(), "\u{1}" | "\u{2}") {
                let next = out.remove(i + 1);
                out[i].push_str(&next);
            }
            i += 1;
        }
        out
    }

    fn block(&mut self, e: ElementRef, deep: usize) -> Vec<String> {
        let name = e.value().name();
        match name {
            "hr" => vec!["---".into()],
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                let level = usize::from(name.as_bytes()[1] - b'0');
                let t = self.inline(
                    e,
                    deep,
                    Marks {
                        bold: true,
                        ..Marks::default()
                    },
                );
                let t = t.split_whitespace().collect::<Vec<_>>().join(" ");
                if t.is_empty() {
                    Vec::new()
                } else {
                    vec![format!("{} {t}", "#".repeat(level))]
                }
            }
            "pre" => {
                let code = select("code").and_then(|s| e.select(&s).next());
                let mut lang = code
                    .into_iter()
                    .chain([e])
                    .flat_map(|x| x.value().classes().collect::<Vec<_>>())
                    .find_map(|c| c.strip_prefix("language-"))
                    .map(language)
                    .unwrap_or_default();
                if lang.contains(char::is_whitespace) {
                    lang.clear();
                }
                let t = raw(e);
                vec![fence(t.trim_end_matches('\n'), &lang)]
            }
            "ul" | "ol" => self.list(e, deep),
            "li" => vec![self.item(e, "- ", deep)],
            "table" => self.table(e, deep).into_iter().collect(),
            "details" => self.details(e, deep),
            "blockquote" | "aside" => quote(&self.blocks(e, deep)),
            "div" if has(e, "checkbox") => {
                let on = has(e, "checkbox-on");
                vec![if on { TICKED } else { OPEN }.to_string()]
            }
            "figure" if has(e, "callout") => {
                let mut b = self.blocks(e, deep);
                // (its icon stands before its words)
                if b.len() > 1 && b[0].chars().count() <= 3 {
                    let icon = b.remove(0);
                    b[0] = format!("{icon} {}", b[0]);
                }
                quote(&b)
            }
            "figcaption" => {
                let t = self.inline(
                    e,
                    deep,
                    Marks {
                        italic: true,
                        ..Marks::default()
                    },
                );
                let t = t.trim();
                if t.is_empty() {
                    Vec::new()
                } else {
                    vec![wrap(t, "*")]
                }
            }
            "span" => match maths(e) {
                Some(m) => vec![format!("$$\n{m}\n$$")],
                None => self.blocks(e, deep),
            },
            _ => self.blocks(e, deep),
        }
    }

    fn details(&mut self, e: ElementRef, deep: usize) -> Vec<String> {
        let mut out = Vec::new();
        for c in kids(e).filter(|c| c.value().name() == "summary") {
            out.extend(self.blocks(c, deep + 1));
        }
        let mut rest = Vec::new();
        let mut line = String::new();
        for n in e.children() {
            match (n.value(), ElementRef::wrap(n)) {
                (Node::Text(t), _) => line.push_str(&escape(&collapse(t))),
                (_, Some(c)) if c.value().name() == "summary" || skipped(c) => {}
                (_, Some(c)) if is_block(c) => {
                    flush(&mut line, &mut rest);
                    rest.extend(self.block(c, deep + 1));
                }
                (_, Some(c)) => line.push_str(&self.inline(c, deep + 1, Marks::default())),
                _ => {}
            }
        }
        flush(&mut line, &mut rest);
        out.extend(rest);
        let in_list = e
            .parent()
            .and_then(ElementRef::wrap)
            .is_some_and(|p| p.value().name() == "li");
        if in_list || out.first().is_some_and(|f| f.starts_with('#')) || out.is_empty() {
            out
        } else {
            vec![under("- ", &out)]
        }
    }

    fn list(&mut self, e: ElementRef, deep: usize) -> Vec<String> {
        let numbered = e.value().name() == "ol";
        let mut n: usize = e
            .value()
            .attr("start")
            .and_then(|s| s.parse().ok())
            .unwrap_or(1);
        let mut items: Vec<String> = Vec::new();
        for c in kids(e) {
            match c.value().name() {
                "li" => {
                    let mark = if numbered {
                        format!("{n}. ")
                    } else {
                        "- ".to_string()
                    };
                    n = n.saturating_add(1);
                    items.push(self.item(c, &mark, deep + 1));
                }
                // (a list straight in a list, as Apple Notes and old editors write it: it's under the item before)
                "ul" | "ol" => {
                    for l in self.list(c, deep + 1) {
                        match items.last_mut() {
                            Some(last) => {
                                last.push('\n');
                                last.push_str(&indent(&l, 2 + usize::from(numbered)));
                            }
                            None => items.push(l),
                        }
                    }
                }
                _ if skipped(c) => {}
                _ => items.extend(self.block(c, deep + 1)),
            }
        }
        if items.is_empty() {
            Vec::new()
        } else {
            vec![items.join("\n")]
        }
    }

    fn item(&mut self, e: ElementRef, mark: &str, deep: usize) -> String {
        let mut b = self.blocks(e, deep);
        if let Some(first) = b.first_mut() {
            let t = first.trim_start();
            if let Some(rest) = t.strip_prefix(TICKED) {
                *first = format!("[x] {}", rest.trim_start());
            } else if let Some(rest) = t.strip_prefix(OPEN) {
                *first = format!("[ ] {}", rest.trim_start());
            }
        }
        under(mark, &b)
    }

    fn table(&mut self, e: ElementRef, deep: usize) -> Option<String> {
        let mut rows: Vec<Vec<String>> = Vec::new();
        for g in kids(e) {
            let of: Vec<ElementRef> = match g.value().name() {
                "tr" => vec![g],
                "thead" | "tbody" | "tfoot" => {
                    kids(g).filter(|r| r.value().name() == "tr").collect()
                }
                _ => continue,
            };
            for r in of {
                let mut row = Vec::new();
                for c in kids(r).filter(|c| matches!(c.value().name(), "td" | "th")) {
                    row.push(cell(&self.blocks(c, deep + 1).join("\n\n")));
                    let more = c
                        .value()
                        .attr("colspan")
                        .and_then(|n| n.parse::<usize>().ok())
                        .unwrap_or(1)
                        .min(50);
                    row.extend((1..more).map(|_| String::new()));
                }
                rows.push(row);
            }
        }
        rows_table(&rows)
    }

    fn inline(&mut self, e: ElementRef, deep: usize, m: Marks) -> String {
        if deep > DEEP {
            return escape(&collapse(&e.text().collect::<String>()));
        }
        let v = e.value();
        match v.name() {
            "br" => return "  \n".into(),
            "wbr" => return String::new(),
            "img" => return self.image(e),
            "input" => {
                return match v.attr("type") {
                    Some("checkbox") if v.attr("checked").is_some() => TICKED.to_string(),
                    Some("checkbox") => OPEN.to_string(),
                    _ => String::new(),
                };
            }
            "code" | "kbd" | "samp" | "tt" => {
                return code(&raw(e));
            }
            "iframe" | "video" | "audio" | "embed" | "source" | "object" => {
                let src = v.attr("src").or_else(|| v.attr("data")).or_else(|| {
                    kids(e)
                        .find(|c| c.value().name() == "source")
                        .and_then(|c| c.value().attr("src"))
                });
                if let Some(src) = src.filter(|s| !s.is_empty()) {
                    let to = (self.go)(src, false).unwrap_or_else(|| dest(src));
                    let name = v
                        .attr("title")
                        .filter(|t| !t.trim().is_empty())
                        .map_or_else(|| last_name(src), str::to_string);
                    return format!("[{}]({to})", escape(&name));
                }
            }
            _ => {}
        }
        if has(e, "katex") || has(e, "math-tex") {
            if let Some(t) = maths(e) {
                return format!("${t}$");
            }
            let t = e.text().collect::<String>();
            let t = t.trim();
            for (a, b, by) in [("\\(", "\\)", "$"), ("\\[", "\\]", "$$")] {
                if let Some(t) = t.strip_prefix(a).and_then(|t| t.strip_suffix(b)) {
                    return format!("{by}{}{by}", t.trim());
                }
            }
        }
        let (mut now, mut mark) = (m, "");
        match v.name() {
            "b" | "strong" if !m.bold => (now.bold, mark) = (true, "**"),
            "i" | "em" if !m.italic => (now.italic, mark) = (true, "*"),
            "s" | "del" | "strike" if !m.struck => (now.struck, mark) = (true, "~~"),
            _ => {}
        }
        let mut t = String::new();
        for n in e.children() {
            match n.value() {
                Node::Text(x) => t.push_str(&escape(&collapse(x))),
                Node::Element(_) => {
                    let Some(c) = ElementRef::wrap(n) else {
                        continue;
                    };
                    if skipped(c) {
                        continue;
                    }
                    if is_block(c) && !t.is_empty() && !t.ends_with(['\n', ' ']) {
                        t.push(' ');
                    }
                    t.push_str(&self.inline(c, deep + 1, now));
                    if is_block(c) && !t.is_empty() && !t.ends_with(['\n', ' ']) {
                        t.push(' ');
                    }
                }
                _ => {}
            }
        }
        if v.name() == "a"
            && let Some(href) = v.attr("href").map(str::trim).filter(|h| !h.is_empty())
        {
            let to = (self.go)(href, false).unwrap_or_else(|| dest(href));
            let words = t.split_whitespace().collect::<Vec<_>>().join(" ");
            let (a, z) = edges(&t);
            return if words.is_empty() {
                format!("{a}[{}]({to}){z}", escape(&last_name(href)))
            } else {
                format!("{a}[{words}]({to}){z}")
            };
        }
        if mark.is_empty() { t } else { wrap(&t, mark) }
    }

    fn image(&mut self, e: ElementRef) -> String {
        let v = e.value();
        let Some(src) = v.attr("src").map(str::trim).filter(|s| !s.is_empty()) else {
            return String::new();
        };
        let to = (self.go)(src, true).unwrap_or_else(|| {
            if src.starts_with("data:") {
                String::new()
            } else {
                dest(src)
            }
        });
        let alt = v.attr("alt").unwrap_or_default();
        // (Notion writes the file's own name there)
        let alt = if alt == src { "" } else { alt };
        if to.is_empty() {
            return escape(alt);
        }
        format!("![{}]({to})", escape(&collapse(alt)))
    }
}

#[derive(Clone, Copy, Default)]
struct Marks {
    bold: bool,
    italic: bool,
    struck: bool,
}

/// TeX kept beside a formula that was drawn.
fn maths(e: ElementRef) -> Option<String> {
    let s = select("annotation")?;
    let t: String = e.select(&s).next()?.text().collect();
    Some(t.trim().to_string()).filter(|t| !t.is_empty())
}

fn flush(line: &mut String, out: &mut Vec<String>) {
    let t: Vec<&str> = line.split('\n').collect();
    let n = t.len();
    let mut p = String::new();
    for (i, l) in t.iter().enumerate() {
        let hard = i + 1 < n && l.ends_with("  ");
        let l = if i == 0 { l.trim_start() } else { l.trim() };
        p.push_str(l.trim_end());
        if i + 1 < n {
            p.push_str(if hard { "  \n" } else { "\n" });
        }
    }
    let p = p.trim();
    if !p.is_empty() {
        out.push(starts(p));
    }
    line.clear();
}

/// Words that would start a heading, a list or a quote by accident.
fn starts(p: &str) -> String {
    p.split('\n')
        .map(|l| {
            let b = l.as_bytes();
            let digits = b.iter().take_while(|c| c.is_ascii_digit()).count();
            let next = |i: usize| b.get(i).is_none_or(|c| *c == b' ');
            if (matches!(b.first(), Some(b'-' | b'+')) && next(1))
                || b.first() == Some(&b'>')
                || (b.first() == Some(&b'#') && next(b.iter().take_while(|c| **c == b'#').count()))
                || (b.len() >= 3 && b.iter().all(|c| *c == b'-' || *c == b'='))
            {
                format!("\\{l}")
            } else if digits > 0
                && digits < 10
                && matches!(b.get(digits), Some(b'.' | b')'))
                && next(digits + 1)
            {
                format!("{}\\{}", &l[..digits], &l[digits..])
            } else {
                l.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn under(mark: &str, blocks: &[String]) -> String {
    let mut out = String::from(mark);
    for (i, b) in blocks.iter().enumerate() {
        if i > 0 {
            let list = |b: &str| {
                b.starts_with("- ")
                    || b.split_once(". ").is_some_and(|(n, _)| {
                        !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit())
                    })
            };
            out.push_str(if list(b) { "\n" } else { "\n\n" });
            out.push_str(&indent(b, mark.len()));
        } else {
            out.push_str(indent(b, mark.len()).trim_start());
        }
    }
    out.trim_end().to_string()
}

fn indent(t: &str, by: usize) -> String {
    let pad = " ".repeat(by);
    t.split('\n')
        .map(|l| {
            if l.trim().is_empty() {
                String::new()
            } else {
                format!("{pad}{l}")
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn quote(blocks: &[String]) -> Vec<String> {
    if blocks.is_empty() {
        return Vec::new();
    }
    vec![
        blocks
            .join("\n\n")
            .split('\n')
            .map(|l| {
                if l.is_empty() {
                    ">".into()
                } else {
                    format!("> {l}")
                }
            })
            .collect::<Vec<_>>()
            .join("\n"),
    ]
}

pub fn fence(t: &str, lang: &str) -> String {
    let mut most = 0;
    let mut run = 0;
    for c in t.chars() {
        run = if c == '`' { run + 1 } else { 0 };
        most = most.max(run);
    }
    let f = "`".repeat(3.max(most + 1));
    format!("{f}{lang}\n{t}\n{f}")
}

fn code(t: &str) -> String {
    let t = t.replace('\n', " ");
    if t.trim().is_empty() {
        return t;
    }
    if t.contains('`') {
        format!("`` {} ``", t.trim())
    } else {
        format!("`{t}`")
    }
}

/// A language as people write it: `text-x-python` is Trilium's `python`.
pub fn language(l: &str) -> String {
    let l = l.to_lowercase();
    let mut l = l.as_str();
    for p in ["text-", "application-", "text/", "application/"] {
        l = l.strip_prefix(p).unwrap_or(l);
    }
    l = l.strip_prefix("x-").unwrap_or(l);
    match l {
        "trilium-auto" | "plain" | "plain-text" | "plaintext" | "auto" => "",
        "javascript;env=frontend"
        | "javascript;env=backend"
        | "javascript-env-frontend"
        | "javascript-env-backend"
        | "javascript" => "javascript",
        "csrc" => "c",
        "c++src" => "cpp",
        "csharp" => "csharp",
        l => l,
    }
    .to_string()
}

fn raw(e: ElementRef) -> String {
    let mut t = String::new();
    for n in e.descendants() {
        match n.value() {
            Node::Text(x) => t.push_str(x),
            Node::Element(x) if x.name() == "br" => t.push('\n'),
            _ => {}
        }
    }
    t.replace('\u{a0}', " ")
}

pub fn cell(t: &str) -> String {
    t.trim()
        .replace('|', "\\|")
        .split('\n')
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("<br>")
}

/// Rows as a table; the first is its head.
pub fn rows_table(rows: &[Vec<String>]) -> Option<String> {
    let wide = rows.iter().map(Vec::len).max().filter(|n| *n > 0)?;
    let row = |r: &[String]| {
        let mut l = String::from("|");
        for i in 0..wide {
            l.push(' ');
            l.push_str(r.get(i).map_or("", String::as_str));
            l.push_str(" |");
        }
        l
    };
    let mut out = vec![row(&rows[0]), format!("|{}", " --- |".repeat(wide))];
    out.extend(rows[1..].iter().map(|r| row(r)));
    Some(out.join("\n"))
}

fn collapse(t: &str) -> String {
    let mut out = String::with_capacity(t.len());
    let mut gap = false;
    for c in t.chars() {
        if c.is_whitespace() || c == '\u{a0}' {
            if !gap {
                out.push(' ');
            }
            gap = true;
        } else if matches!(c, '\u{200b}' | '\u{feff}' | TICKED | OPEN) {
        } else {
            out.push(c);
            gap = false;
        }
    }
    out
}

pub fn escape(t: &str) -> String {
    let c: Vec<char> = t.chars().collect();
    let mut out = String::with_capacity(t.len() + 8);
    for (i, x) in c.iter().enumerate() {
        let next = c.get(i + 1);
        let word = |c: Option<&char>| c.is_some_and(|c| c.is_alphanumeric());
        let special = match x {
            '\\' => next.is_some_and(char::is_ascii_punctuation),
            '*' | '`' | '[' | ']' => true,
            '_' => !(word(next) && i > 0 && word(c.get(i - 1))),
            '<' => next.is_some_and(|n| n.is_alphabetic() || matches!(n, '/' | '!' | '?')),
            '~' => next == Some(&'~') || (i > 0 && c[i - 1] == '~'),
            '&' => {
                let n = c[i + 1..]
                    .iter()
                    .take_while(|c| c.is_ascii_alphanumeric() || **c == '#')
                    .count();
                n > 0 && c.get(i + 1 + n) == Some(&';')
            }
            _ => false,
        };
        if special {
            out.push('\\');
        }
        out.push(*x);
    }
    out
}

fn edges(t: &str) -> (&'static str, &'static str) {
    let sp = |b: bool| if b { " " } else { "" };
    (
        sp(t.starts_with(char::is_whitespace)),
        sp(t.ends_with(char::is_whitespace) && !t.trim().is_empty()),
    )
}

/// `**words**`, with the space around them left outside, each line by itself.
fn wrap(t: &str, mark: &str) -> String {
    t.split('\n')
        .map(|l| {
            let hard = l.ends_with("  ");
            let w = l.trim();
            if w.is_empty() {
                return l.to_string();
            }
            let (a, z) = edges(l);
            format!("{a}{mark}{w}{mark}{}", if hard { "  " } else { z })
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The last part of an address, as a name.
pub fn last_name(href: &str) -> String {
    let t = href.split(['?', '#']).next().unwrap_or(href);
    let t = t.trim_end_matches('/').rsplit('/').next().unwrap_or(t);
    let t = decode(t);
    if t.is_empty() { href.to_string() } else { t }
}

/// An address so that nothing in it ends the link early.
pub fn dest(href: &str) -> String {
    let mut out = String::with_capacity(href.len());
    for c in href.trim().chars() {
        match c {
            ' ' => out.push_str("%20"),
            '(' => out.push_str("%28"),
            ')' => out.push_str("%29"),
            '<' => out.push_str("%3C"),
            '>' => out.push_str("%3E"),
            '\\' => out.push_str("%5C"),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

/// A path in the folder as a link's address.
pub fn encode(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for c in path.chars() {
        match c {
            '%' => out.push_str("%25"),
            '#' => out.push_str("%23"),
            '?' => out.push_str("%3F"),
            c => out.push(c),
        }
    }
    dest(&out)
}

/// `%20` and the rest as what they stand for.
pub fn decode(t: &str) -> String {
    let b = t.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    let hex = |c: Option<&u8>| c.and_then(|c| char::from(*c).to_digit(16));
    while i < b.len() {
        if b[i] == b'%'
            && let (Some(h), Some(l)) = (hex(b.get(i + 1)), hex(b.get(i + 2)))
        {
            out.push((h * 16 + l) as u8);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

// ------------------------------------------------------------------------------------------------ Markdown

/// Markdown with its links pointed at where things went, and nothing else of it touched.
pub fn markdown(text: &str, go: Go) -> String {
    let opts = Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_WIKILINKS;
    struct Open {
        start: usize,
        inside: usize,
        wiki: Option<String>,
        image: bool,
        inline: bool,
    }
    let mut open: Vec<Open> = Vec::new();
    // (from, to, instead)
    let mut change: Vec<(usize, usize, String)> = Vec::new();
    for (ev, at) in Parser::new_ext(text, opts).into_offset_iter() {
        match ev {
            Event::Start(
                ref t @ (Tag::Link {
                    link_type,
                    ref dest_url,
                    ..
                }
                | Tag::Image {
                    link_type,
                    ref dest_url,
                    ..
                }),
            ) => open.push(Open {
                start: at.start,
                inside: at.start,
                wiki: matches!(link_type, LinkType::WikiLink { .. }).then(|| dest_url.to_string()),
                image: matches!(t, Tag::Image { .. }),
                inline: link_type == LinkType::Inline,
            }),
            Event::End(TagEnd::Link | TagEnd::Image) => {
                let Some(o) = open.pop() else { continue };
                if let Some(last) = open.last_mut() {
                    last.inside = at.end;
                }
                if let Some(name) = o.wiki {
                    if let Some(to) = go(&name, o.image) {
                        let whole = &text[at.clone()];
                        let words = whole
                            .trim_start_matches(['!', '['])
                            .trim_end_matches(']')
                            .split_once('|')
                            .map_or(name.as_str(), |(_, w)| w);
                        let bang = if o.image { "!" } else { "" };
                        change.push((at.start, at.end, format!("{bang}[{words}]({to})")));
                    }
                } else if o.inline
                    && let Some((a, z)) = destination(text, o.inside.max(o.start), at.end)
                    && let Some(to) = go(&text[a..z], o.image)
                {
                    let (a, z) = if text[..a].ends_with('<') && text[z..].starts_with('>') {
                        (a - 1, z + 1)
                    } else {
                        (a, z)
                    };
                    change.push((a, z, to));
                }
            }
            _ => {
                if let Some(o) = open.last_mut() {
                    o.inside = at.end;
                }
            }
        }
    }
    change.sort_by_key(|c| c.0);
    let mut out = String::with_capacity(text.len());
    let mut from = 0;
    for (a, z, to) in change {
        if a < from {
            continue;
        }
        out.push_str(&text[from..a]);
        out.push_str(&to);
        from = z;
    }
    out.push_str(&text[from..]);
    out
}

/// Where the address of the link that ends at `end` is, looking from the end of its words.
fn destination(text: &str, from: usize, end: usize) -> Option<(usize, usize)> {
    let t = text.get(from..end)?;
    let mut a = from + t.find("](")? + 2;
    a += text[a..end].len() - text[a..end].trim_start().len();
    if text[a..end].starts_with('<') {
        let z = a + text[a..end].find('>')?;
        return Some((a + 1, z));
    }
    let mut deep = 0;
    for (i, c) in text[a..end].char_indices() {
        match c {
            '(' => deep += 1,
            ')' if deep == 0 => return Some((a, a + i)),
            ')' => deep -= 1,
            c if c.is_whitespace() => return Some((a, a + i)),
            _ => {}
        }
    }
    None
}

/// Notion's boxes (`<aside>`) as quotes: as HTML, readers leave their words out.
pub fn asides(text: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    let (mut inside, mut fenced) = (false, false);
    for l in text.split('\n') {
        let t = l.trim();
        if !inside && (t.starts_with("```") || t.starts_with("~~~")) {
            fenced = !fenced;
        }
        if fenced {
            out.push(l.to_string());
            continue;
        }
        let mut rest = t;
        if !inside {
            match t.strip_prefix("<aside>") {
                Some(r) => {
                    inside = true;
                    rest = r.trim();
                    if rest.is_empty() {
                        continue;
                    }
                }
                None => {
                    out.push(l.to_string());
                    continue;
                }
            }
        }
        let done = rest.strip_suffix("</aside>");
        let words = done.unwrap_or(rest).trim();
        if !words.is_empty() {
            out.push(format!("> {words}"));
        } else if done.is_none() && out.last().is_some_and(|l| l.starts_with("> ")) {
            out.push(">".into());
        }
        if done.is_some() {
            inside = false;
            while out.last().is_some_and(|l| l == ">") {
                out.pop();
            }
        }
    }
    out.join("\n")
}
