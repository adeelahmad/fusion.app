//! `pytts_re(pattern, value, ignore_case)`, the SQL function pytts/rules.py's `regexp` gives the
//! catalogue: 1 when the Python regular expression is found in `str(value)`, 0 when not or when the
//! pattern doesn't compile (Python's re.error). Patterns are read with fancy-regex after the
//! spellings it lacks are made its own: `\Z`, `$` (end, or before a final newline), `(?P=name)` and
//! a `[` inside a class. A Python pattern fancy-regex can't read at all counts as not compiling.

use std::collections::HashMap;

use fancy_regex::Regex;
use pycompat::Py;
use rusqlite::Connection;
use rusqlite::functions::FunctionFlags;
use rusqlite::types::ValueRef;

/// Python's regular expression syntax as fancy-regex's.
pub fn translate(p: &str) -> String {
    let chars: Vec<char> = p.chars().collect();
    let mut out = String::with_capacity(p.len() + 8);
    let mut i = 0;
    let mut class = false;
    while i < chars.len() {
        let c = chars[i];
        if c == '\\' {
            let next = chars.get(i + 1).copied();
            match next {
                Some('Z') if !class => out.push_str("\\z"),
                Some(n) => {
                    out.push('\\');
                    out.push(n);
                }
                None => out.push('\\'),
            }
            i += 2;
            continue;
        }
        if class {
            match c {
                ']' => {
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
            }
            '$' => out.push_str("(?=\\n?\\z)"),
            '(' if chars[i..].starts_with(&['(', '?', 'P', '=']) => {
                let end = chars[i..].iter().position(|&c| c == ')').map(|n| i + n);
                match end {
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

fn py(v: ValueRef<'_>) -> Py {
    match v {
        ValueRef::Null => Py::None,
        ValueRef::Integer(i) => Py::Int(i.into()),
        ValueRef::Real(f) => Py::Float(f),
        ValueRef::Text(t) => Py::Str(String::from_utf8_lossy(t).into_owned()),
        ValueRef::Blob(b) => Py::Bytes(b.to_vec()),
    }
}

/// `regexp(pattern, value, ignore_case)`; Err where Python's raises (a pattern that isn't text).
pub fn regexp(
    pattern: &Py,
    value: &Py,
    ignore_case: &Py,
    cache: &mut HashMap<(String, bool), Option<Regex>>,
) -> Result<i64, String> {
    if matches!(value, Py::None) || matches!(pattern, Py::None) {
        return Ok(0);
    }
    let Py::Str(p) = pattern else {
        return Err(format!(
            "TypeError: first argument must be string or compiled pattern, not {}",
            pattern.type_name()
        ));
    };
    let fold = ignore_case.truthy();
    if cache.len() > 512 {
        cache.clear();
    }
    let rx = cache.entry((p.clone(), fold)).or_insert_with(|| {
        let body = translate(p);
        Regex::new(&if fold { format!("(?i){body}") } else { body }).ok()
    });
    Ok(match rx {
        Some(rx) => i64::from(rx.is_match(&value.to_str()).unwrap_or(false)),
        None => 0,
    })
}

/// Gives the connection `pytts_re`.
pub fn register(conn: &Connection) -> rusqlite::Result<()> {
    let cache: std::sync::Mutex<HashMap<(String, bool), Option<Regex>>> = Default::default();
    conn.create_scalar_function(
        "pytts_re",
        3,
        FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC,
        move |ctx| {
            let (p, v, f) = (py(ctx.get_raw(0)), py(ctx.get_raw(1)), py(ctx.get_raw(2)));
            let mut cache = cache.lock().unwrap_or_else(|e| e.into_inner());
            regexp(&p, &v, &f, &mut cache).map_err(|e| rusqlite::Error::UserFunctionError(e.into()))
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn python_patterns() {
        let mut cache = HashMap::new();
        let s = |x: &str| Py::Str(x.into());
        let run = |p: &str, v: &str, f: bool, cache: &mut HashMap<_, _>| {
            regexp(&s(p), &s(v), &Py::Bool(f), cache).unwrap()
        };
        assert_eq!(run("part?y", "Party tonight", true, &mut cache), 1);
        assert_eq!(run("part?y", "Party", false, &mut cache), 0);
        assert_eq!(run("(", "x", false, &mut cache), 0);
        assert_eq!(run("\\d+\\Z", "room 12", false, &mut cache), 1);
        assert_eq!(run("12$", "room 12\n", false, &mut cache), 1);
        assert_eq!(run("12\\Z", "room 12\n", false, &mut cache), 0);
        assert_eq!(run("(?P<a>x)(?P=a)", "axx", false, &mut cache), 1);
        assert_eq!(run("[[]", "a[b", false, &mut cache), 1);
        assert_eq!(run("[]a]", "]", false, &mut cache), 1);
        assert!(regexp(&Py::Int(5.into()), &s("x"), &Py::None, &mut cache).is_err());
    }
}
