//! `yaml.safe_dump`, as PyYAML 6 writes YAML: SafeRepresenter's tags and float text, the serializer's
//! implicit flags, and the emitter's choice of style (plain, 'single', "double"), indentation and line
//! folding, ported from yaml/emitter.py so the files pytts writes come out byte for byte the same.
//! Aliases (one object reached twice) never happen for values that come from JSON or YAML text.

use std::cmp::Ordering;

use crate::num::float_repr;
use crate::value::Py;
use crate::yaml_load::plain_resolves_to;

/// The `safe_dump` arguments pytts passes.
#[derive(Debug, Clone, Copy)]
pub struct DumpOptions {
    /// `default_flow_style`: every collection in `[...]` / `{...}` (else block style; empty ones are flow).
    pub flow: bool,
    pub allow_unicode: bool,
    /// `width` (folding column); PyYAML takes it only above 4, else 80.
    pub width: usize,
    pub sort_keys: bool,
}

impl Default for DumpOptions {
    fn default() -> Self {
        DumpOptions {
            flow: false,
            allow_unicode: false,
            width: 80,
            sort_keys: true,
        }
    }
}

const INDENT: usize = 2;

/// `yaml.safe_dump(value, **options)`.
pub fn safe_dump(value: &Py, options: DumpOptions) -> String {
    let node = represent(value, &options);
    let mut e = Emitter {
        out: String::new(),
        column: 0,
        whitespace: true,
        indention: true,
        open_ended: false,
        indent: None,
        indents: Vec::new(),
        flow_level: 0,
        best_width: if options.width > INDENT * 2 {
            options.width
        } else {
            80
        },
        allow_unicode: options.allow_unicode,
    };
    e.node(
        &node,
        Ctx {
            root: true,
            ..Ctx::default()
        },
    );
    e.write_indent(); // the document's end
    if e.open_ended {
        e.write_indicator("...", true, false, false);
        e.write_indent();
    }
    e.out
}

enum Node {
    /// tag suffix (`str`, `int`...), text, and whether it reads back as that tag when plain / quoted
    Scalar {
        tag: &'static str,
        text: String,
        implicit: (bool, bool),
    },
    Seq {
        items: Vec<Node>,
        flow: bool,
    },
    Map {
        pairs: Vec<(Node, Node)>,
        flow: bool,
    },
}

fn scalar(tag: &'static str, text: String) -> Node {
    let implicit = (plain_resolves_to(&text, tag), tag == "str");
    Node::Scalar {
        tag,
        text,
        implicit,
    }
}

/// SafeRepresenter.
fn represent(v: &Py, o: &DumpOptions) -> Node {
    match v {
        Py::None => scalar("null", "null".into()),
        Py::Bool(b) => scalar("bool", if *b { "true" } else { "false" }.into()),
        Py::Int(i) => scalar("int", i.to_string()),
        Py::Float(f) => scalar("float", float_text(*f)),
        Py::Str(s) => scalar("str", s.clone()),
        // (settings never hold bytes: written as their repr, which PyYAML's SafeDumper doesn't do)
        Py::Bytes(b) => scalar("str", crate::text::bytes_repr(b)),
        Py::Date(d) => scalar("timestamp", d.iso()),
        Py::DateTime(t) => scalar("timestamp", t.iso(' ')),
        Py::List(items) | Py::Tuple(items) => Node::Seq {
            items: items.iter().map(|x| represent(x, o)).collect(),
            flow: o.flow,
        },
        Py::Dict(d) => {
            let mut pairs: Vec<&(Py, Py)> = d.iter().collect();
            // sorted(mapping.items()), left as it is when the keys don't compare (str with int)
            if o.sort_keys
                && pairs.windows(2).all(|w| py_cmp(&w[0].0, &w[1].0).is_some())
                && pairs.iter().all(|p| py_cmp(&p.0, &pairs[0].0).is_some())
            {
                pairs.sort_by(|a, b| py_cmp(&a.0, &b.0).unwrap_or(Ordering::Equal));
            }
            Node::Map {
                pairs: pairs
                    .iter()
                    .map(|(k, v)| (represent(k, o), represent(v, o)))
                    .collect(),
                flow: o.flow,
            }
        }
    }
}

/// Python's `<` between keys, when it is defined (strings with strings, numbers with numbers).
fn py_cmp(a: &Py, b: &Py) -> Option<Ordering> {
    let num = |v: &Py| match v {
        Py::Bool(b) => Some(f64::from(u8::from(*b))),
        Py::Int(i) => i.to_string().parse::<f64>().ok(),
        Py::Float(f) => Some(*f),
        _ => None,
    };
    match (a, b) {
        (Py::Str(x), Py::Str(y)) => Some(x.cmp(y)),
        (Py::Int(x), Py::Int(y)) => Some(x.cmp(y)),
        _ => num(a)?.partial_cmp(&num(b)?),
    }
}

/// represent_float: `repr().lower()`, with `.0` put before an exponent that has no point.
fn float_text(f: f64) -> String {
    if f.is_nan() {
        return ".nan".into();
    }
    if f.is_infinite() {
        return if f > 0.0 {
            ".inf".into()
        } else {
            "-.inf".into()
        };
    }
    let text = float_repr(f).to_lowercase();
    if !text.contains('.') && text.contains('e') {
        text.replacen('e', ".0e", 1)
    } else {
        text
    }
}

#[derive(Clone, Copy, Default)]
struct Ctx {
    root: bool,
    mapping: bool,
    simple_key: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Style {
    Plain,
    Single,
    Double,
}

/// analyze_scalar's verdict.
struct Analysis {
    empty: bool,
    multiline: bool,
    flow_plain: bool,
    block_plain: bool,
    single_quoted: bool,
}

const BREAKS: [char; 4] = ['\n', '\u{85}', '\u{2028}', '\u{2029}'];

fn is_break(c: char) -> bool {
    BREAKS.contains(&c)
}

fn is_blank_or_break(c: char) -> bool {
    matches!(c, '\0' | ' ' | '\t' | '\r') || is_break(c)
}

fn analyze(text: &[char], allow_unicode: bool) -> Analysis {
    if text.is_empty() {
        return Analysis {
            empty: true,
            multiline: false,
            flow_plain: false,
            block_plain: true,
            single_quoted: true,
        };
    }
    let (mut block_ind, mut flow_ind, mut line_breaks, mut special) = (false, false, false, false);
    let (mut leading_space, mut leading_break, mut trailing_space, mut trailing_break) =
        (false, false, false, false);
    let (mut break_space, mut space_break) = (false, false);
    let starts = |p: &str| text.iter().take(3).copied().eq(p.chars());
    if text.len() >= 3 && (starts("---") || starts("...")) {
        block_ind = true;
        flow_ind = true;
    }
    let mut preceded_ws = true;
    let mut followed_ws = text.len() == 1 || is_blank_or_break(text[1]);
    let (mut prev_space, mut prev_break) = (false, false);
    for (index, &ch) in text.iter().enumerate() {
        if index == 0 {
            if "#,[]{}&*!|>'\"%@`".contains(ch) {
                flow_ind = true;
                block_ind = true;
            }
            if ch == '?' || ch == ':' {
                flow_ind = true;
                block_ind |= followed_ws;
            }
            if ch == '-' && followed_ws {
                flow_ind = true;
                block_ind = true;
            }
        } else {
            if ",?[]{}".contains(ch) {
                flow_ind = true;
            }
            if ch == ':' {
                flow_ind = true;
                block_ind |= followed_ws;
            }
            if ch == '#' && preceded_ws {
                flow_ind = true;
                block_ind = true;
            }
        }
        if is_break(ch) {
            line_breaks = true;
        }
        if !(ch == '\n' || ('\x20'..='\x7e').contains(&ch)) {
            let unicode = (ch == '\u{85}'
                || ('\u{a0}'..='\u{d7ff}').contains(&ch)
                || ('\u{e000}'..='\u{fffd}').contains(&ch)
                || ('\u{10000}'..'\u{10ffff}').contains(&ch))
                && ch != '\u{feff}';
            if !unicode || !allow_unicode {
                special = true;
            }
        }
        if ch == ' ' {
            leading_space |= index == 0;
            trailing_space |= index == text.len() - 1;
            break_space |= prev_break;
            prev_space = true;
            prev_break = false;
        } else if is_break(ch) {
            leading_break |= index == 0;
            trailing_break |= index == text.len() - 1;
            space_break |= prev_space;
            prev_space = false;
            prev_break = true;
        } else {
            prev_space = false;
            prev_break = false;
        }
        preceded_ws = is_blank_or_break(ch);
        followed_ws = index + 2 >= text.len() || is_blank_or_break(text[index + 2]);
    }
    let (mut flow_plain, mut block_plain, mut single_quoted) = (true, true, true);
    if leading_space || leading_break || trailing_space || trailing_break {
        flow_plain = false;
        block_plain = false;
    }
    if break_space {
        flow_plain = false;
        block_plain = false;
        single_quoted = false;
    }
    if space_break || special {
        flow_plain = false;
        block_plain = false;
        single_quoted = false;
    }
    if line_breaks {
        flow_plain = false;
        block_plain = false;
    }
    if flow_ind {
        flow_plain = false;
    }
    if block_ind {
        block_plain = false;
    }
    Analysis {
        empty: false,
        multiline: line_breaks,
        flow_plain,
        block_plain,
        single_quoted,
    }
}

struct Emitter {
    out: String,
    column: usize,
    whitespace: bool,
    indention: bool,
    open_ended: bool,
    indent: Option<usize>,
    indents: Vec<Option<usize>>,
    flow_level: usize,
    best_width: usize,
    allow_unicode: bool,
}

impl Emitter {
    fn write(&mut self, data: &str) {
        self.column += data.chars().count();
        self.out.push_str(data);
    }

    fn write_indicator(
        &mut self,
        indicator: &str,
        need_whitespace: bool,
        whitespace: bool,
        indention: bool,
    ) {
        if !self.whitespace && need_whitespace {
            self.out.push(' ');
            self.column += 1;
        }
        self.write(indicator);
        self.whitespace = whitespace;
        self.indention = self.indention && indention;
        self.open_ended = false;
    }

    fn write_indent(&mut self) {
        let indent = self.indent.unwrap_or(0);
        if !self.indention || self.column > indent || (self.column == indent && !self.whitespace) {
            self.write_line_break(None);
        }
        if self.column < indent {
            self.whitespace = true;
            let pad = " ".repeat(indent - self.column);
            self.out.push_str(&pad);
            self.column = indent;
        }
    }

    fn write_line_break(&mut self, data: Option<char>) {
        self.out.push(data.unwrap_or('\n'));
        self.whitespace = true;
        self.indention = true;
        self.column = 0;
    }

    fn increase_indent(&mut self, flow: bool, indentless: bool) {
        self.indents.push(self.indent);
        match self.indent {
            None => self.indent = Some(if flow { INDENT } else { 0 }),
            Some(i) if !indentless => self.indent = Some(i + INDENT),
            Some(_) => {}
        }
    }

    fn pop_indent(&mut self) {
        self.indent = self.indents.pop().flatten();
    }

    fn node(&mut self, node: &Node, ctx: Ctx) {
        match node {
            Node::Scalar {
                tag,
                text,
                implicit,
            } => {
                let chars: Vec<char> = text.chars().collect();
                let a = analyze(&chars, self.allow_unicode);
                let style = self.choose_style(&a, *implicit, ctx.simple_key);
                let tagged = !((style == Style::Plain && implicit.0)
                    || (style != Style::Plain && implicit.1));
                if tagged {
                    self.write_indicator(&format!("!!{tag}"), true, false, false);
                }
                self.increase_indent(true, false);
                let split = !ctx.simple_key;
                match style {
                    Style::Double => self.write_double_quoted(&chars, split),
                    Style::Single => self.write_single_quoted(&chars, split),
                    Style::Plain => self.write_plain(&chars, split, ctx.root),
                }
                self.pop_indent();
            }
            Node::Seq { items, flow } => {
                if self.flow_level > 0 || *flow || items.is_empty() {
                    self.flow_sequence(items);
                } else {
                    self.block_sequence(items, ctx.mapping);
                }
            }
            Node::Map { pairs, flow } => {
                if self.flow_level > 0 || *flow || pairs.is_empty() {
                    self.flow_mapping(pairs);
                } else {
                    self.block_mapping(pairs);
                }
            }
        }
    }

    fn choose_style(&self, a: &Analysis, implicit: (bool, bool), simple_key: bool) -> Style {
        if implicit.0
            && !(simple_key && (a.empty || a.multiline))
            && ((self.flow_level > 0 && a.flow_plain) || (self.flow_level == 0 && a.block_plain))
        {
            return Style::Plain;
        }
        if a.single_quoted && !(simple_key && a.multiline) {
            return Style::Single;
        }
        Style::Double
    }

    /// Whether a key can go on its line as `key: value` (else `? key`).
    fn simple_key(&self, node: &Node) -> bool {
        match node {
            Node::Scalar { tag, text, .. } => {
                let chars: Vec<char> = text.chars().collect();
                let a = analyze(&chars, self.allow_unicode);
                2 + tag.len() + chars.len() < 128 && !a.empty && !a.multiline
            }
            Node::Seq { items, .. } => items.is_empty(),
            Node::Map { pairs, .. } => pairs.is_empty(),
        }
    }

    fn flow_sequence(&mut self, items: &[Node]) {
        self.write_indicator("[", true, true, false);
        self.flow_level += 1;
        self.increase_indent(true, false);
        for (i, item) in items.iter().enumerate() {
            if i > 0 {
                self.write_indicator(",", false, false, false);
            }
            if self.column > self.best_width {
                self.write_indent();
            }
            self.node(item, Ctx::default());
        }
        self.pop_indent();
        self.flow_level -= 1;
        self.write_indicator("]", false, false, false);
    }

    fn flow_mapping(&mut self, pairs: &[(Node, Node)]) {
        self.write_indicator("{", true, true, false);
        self.flow_level += 1;
        self.increase_indent(true, false);
        for (i, (k, v)) in pairs.iter().enumerate() {
            if i > 0 {
                self.write_indicator(",", false, false, false);
            }
            if self.column > self.best_width {
                self.write_indent();
            }
            let value = Ctx {
                mapping: true,
                ..Ctx::default()
            };
            if self.simple_key(k) {
                self.node(
                    k,
                    Ctx {
                        mapping: true,
                        simple_key: true,
                        ..Ctx::default()
                    },
                );
                self.write_indicator(":", false, false, false);
            } else {
                self.write_indicator("?", true, false, false);
                self.node(k, value);
                if self.column > self.best_width {
                    self.write_indent();
                }
                self.write_indicator(":", true, false, false);
            }
            self.node(v, value);
        }
        self.pop_indent();
        self.flow_level -= 1;
        self.write_indicator("}", false, false, false);
    }

    fn block_sequence(&mut self, items: &[Node], mapping: bool) {
        let indentless = mapping && !self.indention;
        self.increase_indent(false, indentless);
        for item in items {
            self.write_indent();
            self.write_indicator("-", true, false, true);
            self.node(item, Ctx::default());
        }
        self.pop_indent();
    }

    fn block_mapping(&mut self, pairs: &[(Node, Node)]) {
        self.increase_indent(false, false);
        for (k, v) in pairs {
            self.write_indent();
            let value = Ctx {
                mapping: true,
                ..Ctx::default()
            };
            if self.simple_key(k) {
                self.node(
                    k,
                    Ctx {
                        mapping: true,
                        simple_key: true,
                        ..Ctx::default()
                    },
                );
                self.write_indicator(":", false, false, false);
            } else {
                self.write_indicator("?", true, false, true);
                self.node(k, value);
                self.write_indent();
                self.write_indicator(":", true, false, true);
            }
            self.node(v, value);
        }
        self.pop_indent();
    }

    fn write_plain(&mut self, text: &[char], split: bool, root: bool) {
        if root {
            self.open_ended = true;
        }
        if text.is_empty() {
            return;
        }
        if !self.whitespace {
            self.write(" ");
        }
        self.whitespace = false;
        self.indention = false;
        let (mut spaces, mut breaks) = (false, false);
        let mut start = 0;
        for end in 0..=text.len() {
            let ch = text.get(end).copied();
            if spaces {
                if ch != Some(' ') {
                    if start + 1 == end && self.column > self.best_width && split {
                        self.write_indent();
                        self.whitespace = false;
                        self.indention = false;
                    } else {
                        self.write(&text[start..end].iter().collect::<String>());
                    }
                    start = end;
                }
            } else if breaks {
                if !ch.is_some_and(is_break) {
                    if text[start] == '\n' {
                        self.write_line_break(None);
                    }
                    for &br in &text[start..end] {
                        self.write_line_break(if br == '\n' { None } else { Some(br) });
                    }
                    self.write_indent();
                    self.whitespace = false;
                    self.indention = false;
                    start = end;
                }
            } else if ch.is_none_or(|c| c == ' ' || is_break(c)) {
                self.write(&text[start..end].iter().collect::<String>());
                start = end;
            }
            if let Some(c) = ch {
                spaces = c == ' ';
                breaks = is_break(c);
            }
        }
    }

    fn write_single_quoted(&mut self, text: &[char], split: bool) {
        self.write_indicator("'", true, false, false);
        let (mut spaces, mut breaks) = (false, false);
        let mut start = 0;
        for end in 0..=text.len() {
            let ch = text.get(end).copied();
            if spaces {
                if ch != Some(' ') {
                    if start + 1 == end
                        && self.column > self.best_width
                        && split
                        && start != 0
                        && end != text.len()
                    {
                        self.write_indent();
                    } else {
                        self.write(&text[start..end].iter().collect::<String>());
                    }
                    start = end;
                }
            } else if breaks {
                if !ch.is_some_and(is_break) {
                    if text[start] == '\n' {
                        self.write_line_break(None);
                    }
                    for &br in &text[start..end] {
                        self.write_line_break(if br == '\n' { None } else { Some(br) });
                    }
                    self.write_indent();
                    start = end;
                }
            } else if ch.is_none_or(|c| c == ' ' || c == '\'' || is_break(c)) && start < end {
                self.write(&text[start..end].iter().collect::<String>());
                start = end;
            }
            if ch == Some('\'') {
                self.write("''");
                start = end + 1;
            }
            if let Some(c) = ch {
                spaces = c == ' ';
                breaks = is_break(c);
            }
        }
        self.write_indicator("'", false, false, false);
    }

    fn write_double_quoted(&mut self, text: &[char], split: bool) {
        self.write_indicator("\"", true, false, false);
        let mut start = 0;
        for end in 0..=text.len() {
            let ch = text.get(end).copied();
            let plain = |c: char| {
                ('\x20'..='\x7e').contains(&c)
                    || (self.allow_unicode
                        && (('\u{a0}'..='\u{d7ff}').contains(&c)
                            || ('\u{e000}'..='\u{fffd}').contains(&c)))
            };
            if ch.is_none_or(|c| "\"\\\u{85}\u{2028}\u{2029}\u{feff}".contains(c) || !plain(c)) {
                if start < end {
                    self.write(&text[start..end].iter().collect::<String>());
                    start = end;
                }
                if let Some(c) = ch {
                    let data = match escape(c) {
                        Some(e) => format!("\\{e}"),
                        None if (c as u32) <= 0xff => format!("\\x{:02X}", c as u32),
                        None if (c as u32) <= 0xffff => format!("\\u{:04X}", c as u32),
                        None => format!("\\U{:08X}", c as u32),
                    };
                    self.write(&data);
                    start = end + 1;
                }
            }
            if 0 < end
                && end + 1 < text.len()
                && (ch == Some(' ') || start >= end)
                // (start is one past end right after an escape: Python's arithmetic goes negative)
                && self.column as isize + end as isize - start as isize > self.best_width as isize
                && split
            {
                let mut data: String = text[start.min(end)..end].iter().collect();
                data.push('\\');
                if start < end {
                    start = end;
                }
                self.write(&data);
                self.write_indent();
                self.whitespace = false;
                self.indention = false;
                if text.get(start) == Some(&' ') {
                    self.write("\\");
                }
            }
        }
        self.write_indicator("\"", false, false, false);
    }
}

/// Emitter.ESCAPE_REPLACEMENTS.
fn escape(c: char) -> Option<char> {
    Some(match c {
        '\0' => '0',
        '\x07' => 'a',
        '\x08' => 'b',
        '\x09' => 't',
        '\x0a' => 'n',
        '\x0b' => 'v',
        '\x0c' => 'f',
        '\x0d' => 'r',
        '\x1b' => 'e',
        '"' => '"',
        '\\' => '\\',
        '\u{85}' => 'N',
        '\u{a0}' => '_',
        '\u{2028}' => 'L',
        '\u{2029}' => 'P',
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::value::Dict;

    fn one(key: &str, v: Py) -> Py {
        let mut d = Dict::new();
        d.insert(Py::Str(key.into()), v);
        Py::Dict(d)
    }

    #[test]
    fn flow_and_block() {
        let flow = DumpOptions {
            flow: true,
            allow_unicode: true,
            width: 10_000,
            sort_keys: true,
        };
        assert_eq!(
            safe_dump(&one("language", Py::Str("off".into())), flow),
            "{language: 'off'}\n"
        );
        let list = Py::List(vec![
            Py::Str("~/A".into()),
            Py::Str("/b c".into()),
            Py::Str("a, b".into()),
        ]);
        assert_eq!(
            safe_dump(&one("watch_dirs", list), flow),
            "{watch_dirs: [~/A, /b c, 'a, b']}\n"
        );
        assert_eq!(
            safe_dump(&one("node_weight", Py::Float(1e16)), flow),
            "{node_weight: 1.0e+16}\n"
        );
        let block = DumpOptions::default();
        assert_eq!(
            safe_dump(&one("ai_api_key", Py::Str("ключ".into())), block),
            "ai_api_key: \"\\u043A\\u043B\\u044E\\u0447\"\n"
        );
        assert_eq!(safe_dump(&Py::Dict(Dict::new()), block), "{}\n");
        assert_eq!(safe_dump(&Py::Str("x".into()), block), "x\n...\n");
    }
}
