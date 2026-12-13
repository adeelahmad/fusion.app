//! `json.dumps` and `json.loads` as Python's json module writes and reads text: `", "` and `": "`
//! between items, floats as `repr()` gives them (NaN and the infinities by name), non-ASCII kept or
//! escaped, and `default=str` for what JSON has no form for.

use num_bigint::BigInt;

use crate::num::float_repr;
use crate::value::{Dict, Py};

/// `json.dumps(v, ensure_ascii=ensure_ascii, default=str)`. The error is `"TypeError: ..."` for a
/// dict key JSON can't take.
pub fn dumps(v: &Py, ensure_ascii: bool) -> Result<String, String> {
    dumps_opts(
        v,
        &Opts {
            ensure_ascii,
            ..Opts::default()
        },
    )
}

/// The rest of `json.dumps`'s arguments.
#[derive(Debug, Clone)]
pub struct Opts {
    pub ensure_ascii: bool,
    /// `indent=n`: items on lines of their own, `n` spaces deeper each level.
    pub indent: Option<usize>,
    /// `separators=(item, key)`; None for the default (`", "`, or `","` with an indent, and `": "`).
    pub separators: Option<(&'static str, &'static str)>,
    pub sort_keys: bool,
}

impl Default for Opts {
    fn default() -> Opts {
        Opts {
            ensure_ascii: true,
            indent: None,
            separators: None,
            sort_keys: false,
        }
    }
}

/// `json.dumps(v, ensure_ascii=..., indent=..., separators=..., sort_keys=..., default=str)`.
pub fn dumps_opts(v: &Py, o: &Opts) -> Result<String, String> {
    let (item, key) = o.separators.unwrap_or(if o.indent.is_some() {
        (",", ": ")
    } else {
        (", ", ": ")
    });
    let mut out = String::new();
    write(v, o, item, key, 0, &mut out)?;
    Ok(out)
}

fn number(x: f64) -> String {
    if x.is_nan() {
        "NaN".into()
    } else if x.is_infinite() {
        if x > 0.0 { "Infinity" } else { "-Infinity" }.into()
    } else {
        float_repr(x)
    }
}

fn newline(o: &Opts, depth: usize, out: &mut String) {
    if let Some(n) = o.indent {
        out.push('\n');
        out.push_str(&" ".repeat(n * depth));
    }
}

fn key_text(k: &Py) -> Result<String, String> {
    Ok(match k {
        Py::Str(s) => s.clone(),
        Py::Bool(b) => if *b { "true" } else { "false" }.into(),
        Py::None => "null".into(),
        Py::Int(i) => i.to_string(),
        Py::Float(f) => number(*f),
        other => {
            return Err(format!(
                "TypeError: keys must be str, int, float, bool or None, not {}",
                other.type_name()
            ));
        }
    })
}

fn write(
    v: &Py,
    o: &Opts,
    item: &str,
    key: &str,
    depth: usize,
    out: &mut String,
) -> Result<(), String> {
    let ascii = o.ensure_ascii;
    match v {
        Py::None => out.push_str("null"),
        Py::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Py::Int(i) => out.push_str(&i.to_string()),
        Py::Float(f) => out.push_str(&number(*f)),
        Py::Str(s) => string(s, ascii, out),
        Py::List(items) | Py::Tuple(items) => {
            if items.is_empty() {
                out.push_str("[]");
                return Ok(());
            }
            out.push('[');
            for (i, x) in items.iter().enumerate() {
                if i > 0 {
                    out.push_str(item);
                }
                newline(o, depth + 1, out);
                write(x, o, item, key, depth + 1, out)?;
            }
            newline(o, depth, out);
            out.push(']');
        }
        Py::Dict(d) => {
            if d.is_empty() {
                out.push_str("{}");
                return Ok(());
            }
            let mut pairs: Vec<(String, &Py)> = Vec::with_capacity(d.len());
            for (k, x) in d.iter() {
                pairs.push((key_text(k)?, x));
            }
            if o.sort_keys {
                pairs.sort_by(|a, b| a.0.cmp(&b.0));
            }
            out.push('{');
            for (i, (k, x)) in pairs.into_iter().enumerate() {
                if i > 0 {
                    out.push_str(item);
                }
                newline(o, depth + 1, out);
                string(&k, ascii, out);
                out.push_str(key);
                write(x, o, item, key, depth + 1, out)?;
            }
            newline(o, depth, out);
            out.push('}');
        }
        // default=str
        other => string(&other.to_str(), ascii, out),
    }
    Ok(())
}

fn string(s: &str, ascii: bool, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c if ascii && (c as u32) > 0x7e => {
                let mut units = [0u16; 2];
                for u in c.encode_utf16(&mut units) {
                    out.push_str(&format!("\\u{u:04x}"));
                }
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

/// `json.loads(text)`; the error is `"json.decoder.JSONDecodeError: ..."` (a ValueError).
pub fn loads(text: &str) -> Result<Py, String> {
    loads_strict(text, true)
}

/// `json.loads(text, strict=strict)`: with `strict=False` control characters may stand in strings.
pub fn loads_strict(text: &str, strict: bool) -> Result<Py, String> {
    let chars: Vec<char> = text.chars().collect();
    let mut p = Parser {
        s: &chars,
        i: 0,
        strict,
    };
    p.ws();
    let v = p.value()?;
    p.ws();
    if p.i != chars.len() {
        return Err(p.error("Extra data"));
    }
    Ok(v)
}

/// `json.JSONDecoder().raw_decode(text, idx)`: the value starting at character `idx` (no space
/// before it) and the character index after it.
pub fn raw_decode(chars: &[char], idx: usize) -> Result<(Py, usize), String> {
    let mut p = Parser {
        s: chars,
        i: idx,
        strict: true,
    };
    let v = p.value()?;
    Ok((v, p.i))
}

struct Parser<'a> {
    s: &'a [char],
    i: usize,
    strict: bool,
}

impl Parser<'_> {
    fn error(&self, what: &str) -> String {
        let before = &self.s[..self.i.min(self.s.len())];
        let line = before.iter().filter(|c| **c == '\n').count() + 1;
        let col = match before.iter().rposition(|c| *c == '\n') {
            Some(n) => self.i - n,
            None => self.i + 1,
        };
        format!(
            "json.decoder.JSONDecodeError: {what}: line {line} column {col} (char {})",
            self.i
        )
    }

    fn peek(&self) -> Option<char> {
        self.s.get(self.i).copied()
    }

    fn ws(&mut self) {
        while matches!(self.peek(), Some(' ' | '\t' | '\n' | '\r')) {
            self.i += 1;
        }
    }

    fn word(&mut self, w: &str, v: Py) -> Option<Py> {
        let n = w.chars().count();
        if self.s.len() >= self.i + n && self.s[self.i..self.i + n].iter().copied().eq(w.chars()) {
            self.i += n;
            Some(v)
        } else {
            None
        }
    }

    fn value(&mut self) -> Result<Py, String> {
        let found = match self.peek() {
            Some('"') => {
                self.i += 1;
                return self.string().map(Py::Str);
            }
            Some('{') => return self.object(),
            Some('[') => return self.array(),
            Some('n') => self.word("null", Py::None),
            Some('t') => self.word("true", Py::Bool(true)),
            Some('f') => self.word("false", Py::Bool(false)),
            Some('N') => self.word("NaN", Py::Float(f64::NAN)),
            Some('I') => self.word("Infinity", Py::Float(f64::INFINITY)),
            Some('-') if self.s.get(self.i + 1) == Some(&'I') => {
                self.word("-Infinity", Py::Float(f64::NEG_INFINITY))
            }
            Some(c) if c == '-' || c.is_ascii_digit() => self.number(),
            _ => None,
        };
        found.ok_or_else(|| self.error("Expecting value"))
    }

    fn number(&mut self) -> Option<Py> {
        let start = self.i;
        let digits = |p: &mut Parser<'_>| {
            let from = p.i;
            while p.peek().is_some_and(|c| c.is_ascii_digit()) {
                p.i += 1;
            }
            p.i - from
        };
        if self.peek() == Some('-') {
            self.i += 1;
        }
        match self.peek() {
            Some('0') => self.i += 1,
            Some(c) if c.is_ascii_digit() => {
                digits(self);
            }
            _ => {
                self.i = start;
                return None;
            }
        }
        let mut float = false;
        if self.peek() == Some('.') && self.s.get(self.i + 1).is_some_and(char::is_ascii_digit) {
            self.i += 1;
            digits(self);
            float = true;
        }
        if matches!(self.peek(), Some('e' | 'E')) {
            let mark = self.i;
            self.i += 1;
            if matches!(self.peek(), Some('+' | '-')) {
                self.i += 1;
            }
            if digits(self) == 0 {
                self.i = mark;
            } else {
                float = true;
            }
        }
        let text: String = self.s[start..self.i].iter().collect();
        if float {
            text.parse::<f64>().ok().map(Py::Float)
        } else {
            text.parse::<BigInt>().ok().map(Py::Int)
        }
    }

    fn hex4(&mut self) -> Result<u32, String> {
        let at = self.i;
        let mut n = 0u32;
        for k in 0..4 {
            match self.s.get(at + k).and_then(|c| c.to_digit(16)) {
                Some(d) => n = n * 16 + d,
                None => {
                    self.i = at.saturating_sub(1);
                    return Err(self.error("Invalid \\uXXXX escape"));
                }
            }
        }
        self.i = at + 4;
        Ok(n)
    }

    fn string(&mut self) -> Result<String, String> {
        let start = self.i - 1;
        let mut out = String::new();
        loop {
            let Some(c) = self.peek() else {
                self.i = start;
                return Err(self.error("Unterminated string starting at"));
            };
            self.i += 1;
            match c {
                '"' => return Ok(out),
                '\\' => {
                    let Some(e) = self.peek() else {
                        self.i = start;
                        return Err(self.error("Unterminated string starting at"));
                    };
                    self.i += 1;
                    match e {
                        '"' => out.push('"'),
                        '\\' => out.push('\\'),
                        '/' => out.push('/'),
                        'b' => out.push('\u{8}'),
                        'f' => out.push('\u{c}'),
                        'n' => out.push('\n'),
                        'r' => out.push('\r'),
                        't' => out.push('\t'),
                        'u' => {
                            let mut cp = self.hex4()?;
                            if (0xd800..0xdc00).contains(&cp)
                                && self.s.get(self.i) == Some(&'\\')
                                && self.s.get(self.i + 1) == Some(&'u')
                            {
                                let back = self.i;
                                self.i += 2;
                                let low = self.hex4()?;
                                if (0xdc00..0xe000).contains(&low) {
                                    cp = 0x10000 + ((cp - 0xd800) << 10) + (low - 0xdc00);
                                } else {
                                    self.i = back;
                                }
                            }
                            // (a lone surrogate, which Rust text can't hold, reads as U+FFFD)
                            out.push(char::from_u32(cp).unwrap_or('\u{fffd}'));
                        }
                        _ => {
                            self.i -= 2;
                            return Err(self.error("Invalid \\escape"));
                        }
                    }
                }
                c if (c as u32) < 0x20 && self.strict => {
                    self.i -= 1;
                    return Err(self.error("Invalid control character at"));
                }
                c => out.push(c),
            }
        }
    }

    fn object(&mut self) -> Result<Py, String> {
        self.i += 1;
        let mut d = Dict::new();
        self.ws();
        if self.peek() == Some('}') {
            self.i += 1;
            return Ok(Py::Dict(d));
        }
        loop {
            if self.peek() != Some('"') {
                return Err(self.error("Expecting property name enclosed in double quotes"));
            }
            self.i += 1;
            let key = self.string()?;
            self.ws();
            if self.peek() != Some(':') {
                return Err(self.error("Expecting ':' delimiter"));
            }
            self.i += 1;
            self.ws();
            let v = self.value()?;
            d.insert(Py::Str(key), v);
            self.ws();
            match self.peek() {
                Some('}') => {
                    self.i += 1;
                    return Ok(Py::Dict(d));
                }
                Some(',') => {
                    self.i += 1;
                    self.ws();
                }
                _ => return Err(self.error("Expecting ',' delimiter")),
            }
        }
    }

    fn array(&mut self) -> Result<Py, String> {
        self.i += 1;
        let mut items = Vec::new();
        self.ws();
        if self.peek() == Some(']') {
            self.i += 1;
            return Ok(Py::List(items));
        }
        loop {
            items.push(self.value()?);
            self.ws();
            match self.peek() {
                Some(']') => {
                    self.i += 1;
                    return Ok(Py::List(items));
                }
                Some(',') => {
                    self.i += 1;
                    self.ws();
                }
                _ => return Err(self.error("Expecting ',' delimiter")),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn as_python_writes_and_reads_json() {
        let v = loads(r#"{"a": [1, 2.5, -0.0, 1e400, "xé\n"], "b": null, "a": true}"#).unwrap();
        assert_eq!(dumps(&v, false).unwrap(), "{\"a\": true, \"b\": null}");
        let v = loads(r#"[1, 2.0, NaN, -Infinity, "é \t", {"k": {}}]"#).unwrap();
        assert_eq!(
            dumps(&v, false).unwrap(),
            "[1, 2.0, NaN, -Infinity, \"é\u{2028}\\t\", {\"k\": {}}]"
        );
        assert_eq!(
            dumps(&v, true).unwrap(),
            "[1, 2.0, NaN, -Infinity, \"\\u00e9\\u2028\\t\", {\"k\": {}}]"
        );
        assert!(loads("[1,]").is_err() && loads("01").is_err() && loads("").is_err());
        assert_eq!(
            loads(" 12345678901234567890 ").unwrap().repr(),
            "12345678901234567890"
        );
    }
}
