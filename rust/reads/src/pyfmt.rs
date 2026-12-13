//! `string.Formatter().vformat(template, (), values)` and `format(value, spec)`: Python's str.format
//! mini-language for the values ai.py fills its prompts with (text, ints, lists of text).
//!
//! The parsing follows CPython's `unicode_format.h` and the rendering `formatter_unicode.c`, step by
//! step, because an error part-way decides what `ai.fill` gives: a ValueError or an IndexError means
//! "substitute what we can"; anything else (AttributeError, TypeError) is raised.

use num_bigint::{BigInt, Sign};
use num_traits::{Signed, ToPrimitive, Zero};
use pycompat::Py;

/// What went wrong, as the original's exceptions.
#[derive(Debug, Clone, PartialEq)]
pub enum FmtError {
    /// ValueError or IndexError.
    Soft(String),
    /// Raised as is: (exception class, message).
    Hard(&'static str, String),
}

use FmtError::{Hard, Soft};

type R<T> = Result<T, FmtError>;

fn soft<T>(m: &str) -> R<T> {
    Err(Soft(m.to_string()))
}

/// `Formatter().vformat(template, (), kwargs)`: `get(name)` is `kwargs[name]` (a dict whose
/// `__missing__` answers every name).
pub fn vformat(template: &str, get: &dyn Fn(&str) -> Py) -> R<String> {
    let t: Vec<char> = template.chars().collect();
    render(
        &t,
        &Lookup {
            get: &|n| Ok(get(n)),
            str_format: false,
        },
        2,
    )
}

/// `template.format(**values)`: `get(name)` is `values[name]` (a missing one: its KeyError).
pub fn format_kw(template: &str, get: &dyn Fn(&str) -> R<Py>) -> R<String> {
    let t: Vec<char> = template.chars().collect();
    render(
        &t,
        &Lookup {
            get,
            str_format: true,
        },
        2,
    )
}

/// Where a field's value comes from; `str_format`: str.format's own words for a positional field.
struct Lookup<'a> {
    get: &'a dyn Fn(&str) -> R<Py>,
    str_format: bool,
}

fn render(t: &[char], get: &Lookup, depth: i32) -> R<String> {
    if depth < 0 {
        return soft("Max string recursion exceeded");
    }
    let mut out = String::new();
    let mut pos = 0;
    let end = t.len();
    while pos < end {
        // the literal text, up to a '{' or '}' ('{{' and '}}' are escapes)
        let start = pos;
        let mut c = '\0';
        let mut markup = false;
        while pos < end {
            c = t[pos];
            pos += 1;
            if c == '{' || c == '}' {
                markup = true;
                break;
            }
        }
        let at_end = pos >= end;
        let mut len = pos - start;
        if c == '}' && (at_end || t[pos] != c) {
            return soft("Single '}' encountered in format string");
        }
        if at_end && c == '{' {
            return soft("Single '{' encountered in format string");
        }
        if !at_end {
            if t[pos] == c {
                pos += 1;
                markup = false;
            } else {
                len -= 1;
            }
        }
        out.extend(&t[start..start + len]);
        if !markup {
            continue;
        }
        let field = parse_field(t, &mut pos)?;
        out.push_str(&field_value(&field, get, depth)?);
    }
    Ok(out)
}

struct Field {
    name: Vec<char>,
    conversion: Option<char>,
    spec: Vec<char>,
}

fn parse_field(t: &[char], pos: &mut usize) -> R<Field> {
    let end = t.len();
    let name_start = *pos;
    let mut c = '\0';
    while *pos < end {
        c = t[*pos];
        *pos += 1;
        match c {
            '{' => return soft("unexpected '{' in field name"),
            '[' => {
                while *pos < end && t[*pos] != ']' {
                    *pos += 1;
                }
                continue;
            }
            '}' | ':' | '!' => break,
            _ => continue,
        }
    }
    let name = t[name_start..*pos - 1].to_vec();
    let mut conversion = None;
    if c == '!' || c == ':' {
        if c == '!' {
            if *pos >= end {
                return soft("end of string while looking for conversion specifier");
            }
            conversion = Some(t[*pos]);
            *pos += 1;
            if *pos < end {
                let c2 = t[*pos];
                *pos += 1;
                if c2 == '}' {
                    return Ok(Field {
                        name,
                        conversion,
                        spec: Vec::new(),
                    });
                }
                if c2 != ':' {
                    return soft("expected ':' after conversion specifier");
                }
            }
        }
        let spec_start = *pos;
        let mut count = 1;
        while *pos < end {
            let c2 = t[*pos];
            *pos += 1;
            if c2 == '{' {
                count += 1;
            } else if c2 == '}' {
                count -= 1;
                if count == 0 {
                    return Ok(Field {
                        name,
                        conversion,
                        spec: t[spec_start..*pos - 1].to_vec(),
                    });
                }
            }
        }
        return soft("unmatched '{' in format spec");
    }
    if c != '}' {
        return soft("expected '}' before end of string");
    }
    Ok(Field {
        name,
        conversion,
        spec: Vec::new(),
    })
}

/// `get_integer`: the decimal digits as a number (None: not all decimal digits, or none).
fn get_integer(s: &[char]) -> R<Option<i64>> {
    if s.is_empty() {
        return Ok(None);
    }
    let mut acc: i64 = 0;
    for &ch in s {
        let Some(d) = pycompat::decimal_value(ch) else {
            return Ok(None);
        };
        let d = i64::from(d);
        if acc > (i64::MAX - d) / 10 {
            return soft("Too many decimal digits in format string");
        }
        acc = acc * 10 + d;
    }
    Ok(Some(acc))
}

fn field_value(f: &Field, get: &Lookup, depth: i32) -> R<String> {
    // the part up to the first '.' or '['
    let split = f
        .name
        .iter()
        .position(|&c| c == '.' || c == '[')
        .unwrap_or(f.name.len());
    let first = &f.name[..split];
    // (no positional arguments: '{}' and '{0}' are an IndexError)
    let index = get_integer(first)?;
    // (str.format numbers `{.x}` too; Formatter only a field with no name at all)
    let positional = if get.str_format {
        first.is_empty() || index.is_some()
    } else {
        first.is_empty() && split == f.name.len() || index.is_some()
    };
    if positional {
        if get.str_format {
            let n = index.unwrap_or(0);
            return soft(&format!(
                "Replacement index {n} out of range for positional args tuple"
            ));
        }
        return soft("tuple index out of range");
    }
    let mut obj = (get.get)(&first.iter().collect::<String>())?;
    // the rest, one '.attr' or '[key]' at a time
    let rest = &f.name[split..];
    let mut p = 0;
    while p < rest.len() {
        let c = rest[p];
        p += 1;
        let start = p;
        let attr = match c {
            '.' => {
                while p < rest.len() && rest[p] != '.' && rest[p] != '[' {
                    p += 1;
                }
                true
            }
            '[' => {
                while p < rest.len() && rest[p] != ']' {
                    p += 1;
                }
                if p >= rest.len() {
                    return soft("Missing ']' in format string");
                }
                p += 1;
                false
            }
            _ => return soft("Only '.' or '[' may follow ']' in format field specifier"),
        };
        let name = &rest[start..if attr { p } else { p - 1 }];
        if name.is_empty() {
            return soft("Empty attribute in format string");
        }
        obj = if attr {
            getattr(&obj, &name.iter().collect::<String>())?
        } else {
            match get_integer(name)? {
                Some(i) => getitem_int(&obj, i)?,
                None => getitem_str(&obj, &name.iter().collect::<String>())?,
            }
        };
    }
    let obj = match f.conversion {
        None => obj,
        Some('s') => Py::Str(obj.to_str()),
        Some('r') => Py::Str(obj.repr()),
        Some('a') => Py::Str(ascii(&obj.repr())),
        Some(other) => return soft(&format!("Unknown conversion specifier {other}")),
    };
    let spec = render(&f.spec, get, depth - 1)?;
    format(&obj, &spec)
}

fn no_attr(obj: &Py, name: &str) -> FmtError {
    Hard(
        "AttributeError",
        format!("'{}' object has no attribute '{name}'", obj.type_name()),
    )
}

fn getattr(obj: &Py, name: &str) -> R<Py> {
    match (obj, name) {
        (Py::Int(_), "real" | "numerator") => Ok(obj.clone()),
        (Py::Bool(b), "real" | "numerator") => Ok(Py::Int(BigInt::from(u8::from(*b)))),
        (Py::Int(_) | Py::Bool(_), "imag") => Ok(Py::Int(BigInt::zero())),
        (Py::Int(_) | Py::Bool(_), "denominator") => Ok(Py::Int(BigInt::from(1))),
        (Py::Float(_), "real") => Ok(obj.clone()),
        (Py::Float(_), "imag") => Ok(Py::Float(0.0)),
        _ => Err(no_attr(obj, name)),
    }
}

fn getitem_int(obj: &Py, i: i64) -> R<Py> {
    let at = usize::try_from(i).unwrap_or(usize::MAX);
    match obj {
        Py::Str(s) => match s.chars().nth(at) {
            Some(ch) => Ok(Py::Str(ch.to_string())),
            None => soft("string index out of range"),
        },
        Py::List(v) => v
            .get(at)
            .cloned()
            .map_or_else(|| soft("list index out of range"), Ok),
        Py::Tuple(v) => v
            .get(at)
            .cloned()
            .map_or_else(|| soft("tuple index out of range"), Ok),
        Py::Dict(d) => d
            .get(&Py::Int(BigInt::from(i)))
            .cloned()
            .ok_or_else(|| Hard("KeyError", i.to_string())),
        other => Err(Hard(
            "TypeError",
            format!("'{}' object is not subscriptable", other.type_name()),
        )),
    }
}

fn getitem_str(obj: &Py, k: &str) -> R<Py> {
    match obj {
        Py::Str(_) => Err(Hard(
            "TypeError",
            "string indices must be integers, not 'str'".into(),
        )),
        Py::List(_) | Py::Tuple(_) => Err(Hard(
            "TypeError",
            format!(
                "{} indices must be integers or slices, not str",
                obj.type_name()
            ),
        )),
        Py::Dict(d) => d
            .get_str(k)
            .cloned()
            .ok_or_else(|| Hard("KeyError", pycompat::str_repr(k))),
        other => Err(Hard(
            "TypeError",
            format!("'{}' object is not subscriptable", other.type_name()),
        )),
    }
}

/// `ascii(x)` from `repr(x)`: what isn't ASCII as \x, \u or \U escapes.
fn ascii(repr: &str) -> String {
    let mut out = String::with_capacity(repr.len());
    for ch in repr.chars() {
        let cp = ch as u32;
        if cp < 0x80 {
            out.push(ch);
        } else if cp < 0x100 {
            out.push_str(&format!("\\x{cp:02x}"));
        } else if cp < 0x10000 {
            out.push_str(&format!("\\u{cp:04x}"));
        } else {
            out.push_str(&format!("\\U{cp:08x}"));
        }
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Sep {
    None,
    Comma,
    Under,
    UnderFour,
}

#[derive(Debug, Clone)]
struct Spec {
    fill: char,
    align: char,
    sign: Option<char>,
    no_neg0: bool,
    alternate: bool,
    width: i64,
    sep: Sep,
    precision: i64,
    typ: char,
}

fn is_align(c: char) -> bool {
    matches!(c, '<' | '>' | '=' | '^')
}

/// `parse_internal_render_format_spec`.
fn parse_spec(spec: &[char], type_name: &str, default_type: char, default_align: char) -> R<Spec> {
    let end = spec.len();
    let mut pos = 0;
    let mut f = Spec {
        fill: ' ',
        align: default_align,
        sign: None,
        no_neg0: false,
        alternate: false,
        width: -1,
        sep: Sep::None,
        precision: -1,
        typ: default_type,
    };
    let mut align_given = false;
    let mut fill_given = false;
    if end - pos >= 2 && is_align(spec[pos + 1]) {
        f.align = spec[pos + 1];
        f.fill = spec[pos];
        fill_given = true;
        align_given = true;
        pos += 2;
    } else if end - pos >= 1 && is_align(spec[pos]) {
        f.align = spec[pos];
        align_given = true;
        pos += 1;
    }
    if pos < end && matches!(spec[pos], '+' | '-' | ' ') {
        f.sign = Some(spec[pos]);
        pos += 1;
    }
    if pos < end && spec[pos] == 'z' {
        f.no_neg0 = true;
        pos += 1;
    }
    if pos < end && spec[pos] == '#' {
        f.alternate = true;
        pos += 1;
    }
    if !fill_given && pos < end && spec[pos] == '0' {
        f.fill = '0';
        if !align_given && default_align == '>' {
            f.align = '=';
        }
        pos += 1;
    }
    let digits = |pos: &mut usize| -> R<Option<i64>> {
        let start = *pos;
        while *pos < end && pycompat::decimal_value(spec[*pos]).is_some() {
            *pos += 1;
        }
        get_integer(&spec[start..*pos])
    };
    if let Some(w) = digits(&mut pos)? {
        f.width = w;
    }
    if pos < end && spec[pos] == ',' {
        f.sep = Sep::Comma;
        pos += 1;
    }
    if pos < end && spec[pos] == '_' {
        if f.sep != Sep::None {
            return soft("Cannot specify both ',' and '_'.");
        }
        f.sep = Sep::Under;
        pos += 1;
    }
    if pos < end && spec[pos] == ',' && f.sep == Sep::Under {
        return soft("Cannot specify both ',' and '_'.");
    }
    if pos < end && spec[pos] == '.' {
        pos += 1;
        match digits(&mut pos)? {
            Some(p) => f.precision = p,
            None => return soft("Format specifier missing precision"),
        }
    }
    if end - pos > 1 {
        let all: String = spec.iter().collect();
        return soft(&format!(
            "Invalid format specifier '{all}' for object of type '{type_name}'"
        ));
    }
    if end - pos == 1 {
        f.typ = spec[pos];
    }
    if f.sep != Sep::None {
        match f.typ {
            'd' | 'e' | 'f' | 'g' | 'E' | 'G' | '%' | 'F' => {}
            'b' | 'o' | 'x' | 'X' if f.sep == Sep::Under => f.sep = Sep::UnderFour,
            _ => return soft("Cannot specify ',' with this format code."),
        }
    }
    Ok(f)
}

/// `format(value, spec)`.
pub fn format(v: &Py, spec: &str) -> R<String> {
    if spec.is_empty() {
        return Ok(v.to_str());
    }
    let sp: Vec<char> = spec.chars().collect();
    match v {
        Py::Str(s) => format_str(s, &parse_spec(&sp, "str", 's', '<')?),
        Py::Int(n) => format_int(n, &parse_spec(&sp, "int", 'd', '>')?),
        Py::Bool(b) => format_int(
            &BigInt::from(u8::from(*b)),
            &parse_spec(&sp, "bool", 'd', '>')?,
        ),
        Py::Float(x) => {
            let f = parse_spec(&sp, "float", '\0', '>')?;
            if f.typ == '\0' {
                // ('' or a precision without a type: like repr / 'g'; not something the prompts hold)
                let mut f = f;
                f.typ = 'g';
                if f.precision < 0 {
                    return layout_float_text(&pycompat::float_repr(*x), &f);
                }
                return format_float(*x, &f);
            }
            format_float(*x, &f)
        }
        other => Err(Hard(
            "TypeError",
            format!(
                "unsupported format string passed to {}.__format__",
                other.type_name()
            ),
        )),
    }
}

fn calc_padding(nchars: i64, width: i64, align: char) -> (i64, i64) {
    let total = if width >= 0 {
        nchars.max(width)
    } else {
        nchars
    };
    let left = match align {
        '>' => total - nchars,
        '^' => (total - nchars) / 2,
        _ => 0,
    };
    (left, total - nchars - left)
}

fn repeat(c: char, n: i64) -> String {
    std::iter::repeat_n(c, usize::try_from(n).unwrap_or(0)).collect()
}

fn format_str(s: &str, f: &Spec) -> R<String> {
    if f.typ != 's' {
        return soft(&unknown_code(f.typ, "str"));
    }
    match f.sign {
        Some(' ') => return soft("Space not allowed in string format specifier"),
        Some(_) => return soft("Sign not allowed in string format specifier"),
        None => {}
    }
    if f.no_neg0 {
        return soft("Negative zero coercion (z) not allowed in string format specifier");
    }
    if f.alternate {
        return soft("Alternate form (#) not allowed in string format specifier");
    }
    if f.align == '=' {
        return soft("'=' alignment not allowed in string format specifier");
    }
    let mut chars: Vec<char> = s.chars().collect();
    if f.precision >= 0 && chars.len() as i64 >= f.precision {
        chars.truncate(usize::try_from(f.precision).unwrap_or(0));
    }
    let (l, r) = calc_padding(chars.len() as i64, f.width, f.align);
    let mut out = repeat(f.fill, l);
    out.extend(chars);
    out.push_str(&repeat(f.fill, r));
    Ok(out)
}

fn unknown_code(c: char, type_name: &str) -> String {
    let cp = c as u32;
    if cp > 32 && cp < 128 {
        format!("Unknown format code '{c}' for object of type '{type_name}'")
    } else {
        format!("Unknown format code '\\x{cp:x}' for object of type '{type_name}'")
    }
}

fn format_int(n: &BigInt, f: &Spec) -> R<String> {
    match f.typ {
        'b' | 'c' | 'd' | 'o' | 'x' | 'X' | 'n' => {}
        'e' | 'E' | 'f' | 'F' | 'g' | 'G' | '%' => {
            let x = n.to_f64().filter(|x| x.is_finite()).ok_or_else(|| {
                Hard(
                    "OverflowError",
                    "int too large to convert to float".to_string(),
                )
            })?;
            return format_float(x, f);
        }
        other => return soft(&unknown_code(other, "int")),
    }
    if f.precision != -1 {
        return soft("Precision not allowed in integer format specifier");
    }
    if f.no_neg0 {
        return soft("Negative zero coercion (z) not allowed in integer format specifier");
    }
    if f.typ == 'c' {
        if f.sign.is_some() {
            return soft("Sign not allowed with integer format specifier 'c'");
        }
        if f.alternate {
            return soft("Alternate form (#) not allowed with integer format specifier 'c'");
        }
        let x = n.to_i64().ok_or_else(|| {
            Hard(
                "OverflowError",
                "Python int too large to convert to C long".into(),
            )
        })?;
        let ch = u32::try_from(x)
            .ok()
            .filter(|&x| x <= 0x10ffff)
            .ok_or_else(|| Hard("OverflowError", "%c arg not in range(0x110000)".into()))?;
        let ch = char::from_u32(ch).unwrap_or('\u{fffd}');
        return Ok(layout(None, "", &[], &ch.to_string(), f));
    }
    let (base, prefix) = match f.typ {
        'b' => (2, "0b"),
        'o' => (8, "0o"),
        'x' | 'X' => (16, "0x"),
        _ => (10, ""),
    };
    let mut digits = n.abs().to_str_radix(base);
    let mut prefix = if f.alternate {
        prefix.to_string()
    } else {
        String::new()
    };
    if f.typ == 'X' {
        digits = digits.to_uppercase();
        prefix = prefix.to_uppercase();
    }
    let sign = (n.sign() == Sign::Minus).then_some('-');
    let digits: Vec<char> = digits.chars().collect();
    // 'n': the C locale here (no grouping)
    let f = if f.typ == 'n' {
        Spec {
            sep: Sep::None,
            ..f.clone()
        }
    } else {
        f.clone()
    };
    Ok(layout(sign, &prefix, &digits, "", &f))
}

/// `PyOS_double_to_string(x, type, precision, flags)` for e, f, g and % (and their capitals).
fn float_text(x: f64, typ: char, precision: i64, alternate: bool) -> String {
    let p = usize::try_from(if precision < 0 { 6 } else { precision }).unwrap_or(6);
    let upper = matches!(typ, 'E' | 'F' | 'G');
    if !x.is_finite() {
        let t = if x.is_nan() {
            "nan"
        } else if x > 0.0 {
            "inf"
        } else {
            "-inf"
        };
        let t = if upper {
            t.to_uppercase()
        } else {
            t.to_string()
        };
        return if typ == '%' { format!("{t}%") } else { t };
    }
    let sci = |x: f64, p: usize| -> (String, i32) {
        let t = format!("{x:.p$e}");
        let (m, e) = t.split_once('e').unwrap_or((t.as_str(), "0"));
        (m.to_string(), e.parse().unwrap_or(0))
    };
    let exp_text = |e: i32| {
        format!(
            "{}{}{:02}",
            if upper { 'E' } else { 'e' },
            if e < 0 { '-' } else { '+' },
            e.abs()
        )
    };
    let strip = |t: String| -> String {
        if t.contains('.') {
            t.trim_end_matches('0').trim_end_matches('.').to_string()
        } else {
            t
        }
    };
    let dot = |t: String| {
        if alternate && !t.contains('.') {
            format!("{t}.")
        } else {
            t
        }
    };
    match typ.to_ascii_lowercase() {
        'f' => dot(format!("{x:.p$}")),
        '%' => format!("{}%", dot(format!("{:.p$}", x * 100.0))),
        'e' => {
            let (m, e) = sci(x, p);
            format!("{}{}", dot(m), exp_text(e))
        }
        _ => {
            // 'g': p significant digits, fixed or exponent form by the rounded exponent
            let p = p.max(1);
            let (m, e) = sci(x, p - 1);
            if (-4..p as i32).contains(&e) {
                let t = format!("{x:.*}", usize::try_from(p as i32 - 1 - e).unwrap_or(0));
                if alternate { dot(t) } else { strip(t) }
            } else {
                let m = if alternate { dot(m) } else { strip(m) };
                format!("{m}{}", exp_text(e))
            }
        }
    }
}

fn format_float(x: f64, f: &Spec) -> R<String> {
    match f.typ {
        'e' | 'E' | 'f' | 'F' | 'g' | 'G' | '%' => {}
        other => return soft(&unknown_code(other, "float")),
    }
    let mut text = float_text(x, f.typ, f.precision, f.alternate);
    if f.no_neg0
        && text.starts_with('-')
        && text[1..]
            .chars()
            .all(|c| matches!(c, '0' | '.' | 'e' | 'E' | '+' | '-' | '%'))
    {
        text.remove(0);
    }
    layout_float_text(&text, f)
}

fn layout_float_text(text: &str, f: &Spec) -> R<String> {
    let (sign, body) = match text.strip_prefix('-') {
        Some(rest) => (Some('-'), rest),
        None => (None, text),
    };
    let n = body.chars().take_while(char::is_ascii_digit).count();
    let digits: Vec<char> = body.chars().take(n).collect();
    let rest: String = body.chars().skip(n).collect();
    Ok(layout(sign, "", &digits, &rest, f))
}

/// `calc_number_widths` and `fill_number`: [pad][sign][prefix][zeros][grouped digits][rest][pad].
fn layout(sign_char: Option<char>, prefix: &str, digits: &[char], rest: &str, f: &Spec) -> String {
    let sign = match f.sign {
        Some('+') => Some(if sign_char == Some('-') { '-' } else { '+' }),
        Some(' ') => Some(if sign_char == Some('-') { '-' } else { ' ' }),
        _ => sign_char.filter(|&c| c == '-'),
    };
    let non_digit =
        i64::from(sign.is_some()) + prefix.chars().count() as i64 + rest.chars().count() as i64;
    let min_width = if f.fill == '0' && f.align == '=' {
        f.width - non_digit
    } else {
        0
    };
    let grouped = if digits.is_empty() {
        String::new()
    } else {
        group(digits, min_width, f.sep)
    };
    let padding = f.width - (non_digit + grouped.chars().count() as i64);
    let (mut l, mut s, mut r) = (0, 0, 0);
    if padding > 0 {
        match f.align {
            '<' => r = padding,
            '^' => {
                l = padding / 2;
                r = padding - l;
            }
            '=' => s = padding,
            _ => l = padding,
        }
    }
    let mut out = repeat(f.fill, l);
    if let Some(c) = sign {
        out.push(c);
    }
    out.push_str(prefix);
    out.push_str(&repeat(f.fill, s));
    out.push_str(&grouped);
    out.push_str(rest);
    out.push_str(&repeat(f.fill, r));
    out
}

/// `_PyUnicode_InsertThousandsGrouping`: groups of 3 (4 for '_' in b/o/x) from the right, and '0's
/// up to `min_width` when zero-padding.
fn group(digits: &[char], min_width: i64, sep: Sep) -> String {
    let (size, sep_text) = match sep {
        Sep::None => (None, ""),
        Sep::Comma => (Some(3), ","),
        Sep::Under => (Some(3), "_"),
        Sep::UnderFour => (Some(4), "_"),
    };
    let sep_len = sep_text.chars().count() as i64;
    let mut min_width = min_width.max(0);
    let mut remaining = digits.len() as i64;
    let mut dpos = digits.len();
    let mut pieces: Vec<String> = Vec::new(); // right to left
    let mut use_sep = false;
    let put =
        |pieces: &mut Vec<String>, n_chars: i64, n_zeros: i64, use_sep: bool, dpos: &mut usize| {
            if use_sep {
                pieces.push(sep_text.to_string());
            }
            let n = usize::try_from(n_chars).unwrap_or(0);
            pieces.push(digits[*dpos - n..*dpos].iter().collect());
            *dpos -= n;
            pieces.push(repeat('0', n_zeros));
        };
    let mut broken = false;
    if let Some(size) = size {
        loop {
            let len = (size as i64).min(remaining.max(min_width).max(1));
            let n_zeros = (len - remaining).max(0);
            let n_chars = remaining.min(len).max(0);
            put(&mut pieces, n_chars, n_zeros, use_sep, &mut dpos);
            use_sep = true;
            remaining -= n_chars;
            min_width -= len;
            if remaining <= 0 && min_width <= 0 {
                broken = true;
                break;
            }
            min_width -= sep_len;
        }
    }
    if !broken {
        let len = remaining.max(min_width).max(1);
        let n_zeros = (len - remaining).max(0);
        let n_chars = remaining.min(len).max(0);
        put(&mut pieces, n_chars, n_zeros, use_sep, &mut dpos);
    }
    pieces.iter().rev().map(String::as_str).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fill(t: &str) -> R<String> {
        vformat(t, &|k: &str| match k {
            "title" => Py::Str("Hina's call".into()),
            "n" => Py::Int(BigInt::from(1234)),
            "neg" => Py::Int(BigInt::from(-42)),
            "parts" => Py::List(vec![Py::Str("a".into()), Py::Str("b".into())]),
            other => Py::Str(format!("{{{other}}}")),
        })
    }

    #[test]
    fn the_python_answers() {
        // (each checked against Python 3.13's string.Formatter)
        let cases: [(&str, R<String>); 22] = [
            (
                "{title} at {missing}",
                Ok("Hina's call at {missing}".into()),
            ),
            ("{{x}} {title!r}", Ok("{x} \"Hina's call\"".into())),
            (
                "{title:>15}|{title:.4}|{title:*^14}",
                Ok("    Hina's call|Hina|*Hina's call**".into()),
            ),
            (
                "{n:,} {n:08,} {n:x} {n:#X} {n:+d} {neg:05}",
                Ok("1,234 0,001,234 4d2 0X4D2 +1234 -0042".into()),
            ),
            (
                "{n:.2f} {n:e} {n:g} {n:%} {n:10.3e}",
                Ok("1234.00 1.234000e+03 1234 123400.000000%  1.234e+03".into()),
            ),
            ("{parts} {parts[1]} {title[0]}", Ok("['a', 'b'] b H".into())),
            ("{missing[0]}{missing!s:>10}", Ok("{ {missing}".into())),
            ("{n:{title[0]}<6}", Ok("1234HH".into())),
            ("{0}", Err(Soft("tuple index out of range".into()))),
            ("{}", Err(Soft("tuple index out of range".into()))),
            (
                "a } b",
                Err(Soft("Single '}' encountered in format string".into())),
            ),
            (
                "a { b",
                Err(Soft("expected '}' before end of string".into())),
            ),
            // (a method, '{title.upper}', is its repr in the original, with an address: not matched)
            (
                "{title.nope}",
                Err(Hard(
                    "AttributeError",
                    "'str' object has no attribute 'nope'".into(),
                )),
            ),
            (
                "{title[x]}",
                Err(Hard(
                    "TypeError",
                    "string indices must be integers, not 'str'".into(),
                )),
            ),
            ("{title[99]}", Err(Soft("string index out of range".into()))),
            (
                "{parts:>3}",
                Err(Hard(
                    "TypeError",
                    "unsupported format string passed to list.__format__".into(),
                )),
            ),
            (
                "{title:d}",
                Err(Soft(
                    "Unknown format code 'd' for object of type 'str'".into(),
                )),
            ),
            (
                "{n:.2}",
                Err(Soft(
                    "Precision not allowed in integer format specifier".into(),
                )),
            ),
            (
                "{title!x}",
                Err(Soft("Unknown conversion specifier x".into())),
            ),
            (
                "{a:{b:{c}}}",
                Err(Soft("Max string recursion exceeded".into())),
            ),
            ("{n.real}{n.imag}{n.denominator}", Ok("123401".into())),
            ("{title:05}", Ok("Hina's call".into())),
        ];
        for (t, want) in cases {
            assert_eq!(fill(t), want, "{t}");
        }
        assert_eq!(fill("{n:c}"), Ok("Ӓ".into()));
        assert_eq!(fill("{title:015}"), Ok("Hina's call0000".into()));
        assert_eq!(
            format(&Py::Int(BigInt::from(255)), "#010b"),
            Ok("0b11111111".into())
        );
        assert_eq!(
            format(&Py::Int(BigInt::from(123456789)), "_x"),
            Ok("75b_cd15".into())
        );
        assert_eq!(format(&Py::Int(BigInt::from(0)), "g"), Ok("0".into()));
        assert_eq!(format(&Py::Int(BigInt::from(1)), "#.3g"), Ok("1.00".into()));
        assert_eq!(
            format(&Py::Int(BigInt::from(1_000_000)), "g"),
            Ok("1e+06".into())
        );
    }
}

#[cfg(test)]
mod against_python {
    use super::*;

    /// FMT_CASES=<json from python>: format(value, spec) for thousands of generated specs.
    #[test]
    #[ignore]
    fn generated_specs() {
        let Ok(path) = std::env::var("FMT_CASES") else {
            return;
        };
        let text = std::fs::read_to_string(path).unwrap_or_default();
        let Ok(Py::List(cases)) = pycompat::json_loads(&text) else {
            panic!("no cases")
        };
        let mut bad = 0;
        for c in &cases {
            let v = crate::py::get_or_none(c, "v").clone();
            let spec = crate::py::get_or_none(c, "spec").to_str();
            let got = format(&v, &spec);
            let ok = match (crate::py::get(c, "ok"), &got) {
                (Some(want), Ok(g)) => want.to_str() == *g,
                (None, Err(Soft(_))) => crate::py::has(c, "soft"),
                (None, Err(Hard(k, _))) => crate::py::get_or_none(c, "hard").to_str() == *k,
                _ => false,
            };
            if !ok {
                bad += 1;
                if bad < 25 {
                    eprintln!("{} {:?}: want {:?}, got {got:?}", v.repr(), spec, c.repr());
                }
            }
        }
        assert_eq!(bad, 0, "{bad} of {} differ", cases.len());
    }
}
