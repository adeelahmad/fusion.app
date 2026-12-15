//! The intrinsic functions (`States.Format(...)` and the rest) a `.$` field may call in JSONPath states.

use base64::Engine;
use serde_json::{Map, Value, json};

use crate::error::{AslError, names};
use crate::path::{Path, Roots};

/// How deep calls may nest.
pub const MOST_NESTING: usize = 10;
/// The longest text `Base64Encode`, `Base64Decode` and `Hash` take.
pub const MOST_CHARS: usize = 10_000;
/// The longest list `ArrayRange` makes.
pub const MOST_RANGE: usize = 1_000;

/// The functions, by name.
pub const FUNCTIONS: [&str; 18] = [
    "States.Format",
    "States.StringToJson",
    "States.JsonToString",
    "States.Array",
    "States.ArrayPartition",
    "States.ArrayContains",
    "States.ArrayRange",
    "States.ArrayGetItem",
    "States.ArrayLength",
    "States.ArrayUnique",
    "States.Base64Encode",
    "States.Base64Decode",
    "States.Hash",
    "States.JsonMerge",
    "States.MathRandom",
    "States.MathAdd",
    "States.StringSplit",
    "States.UUID",
];

/// One argument as written.
#[derive(Clone, Debug, PartialEq)]
pub enum Arg {
    /// A quoted text: its value, and the text with `\{`, `\}` and `\\` kept (for Format's template).
    Str(String, String),
    Lit(Value),
    Path(Path),
    Call(Call),
}

/// A call as written.
#[derive(Clone, Debug, PartialEq)]
pub struct Call {
    pub name: String,
    pub args: Vec<Arg>,
}

/// Whether a `.$` field's text is a call rather than a path.
pub fn is_call(text: &str) -> bool {
    text.trim_start().starts_with("States.")
}

impl Call {
    /// Reads a call; the error says what's wrong.
    pub fn parse(text: &str) -> Result<Call, String> {
        let mut p = P {
            s: text.trim().chars().collect(),
            i: 0,
        };
        let c = p.call(0)?;
        p.ws();
        if p.i < p.s.len() {
            return Err(format!("unexpected text after the call in '{text}'"));
        }
        Ok(c)
    }

    /// Runs it.
    pub fn eval(&self, roots: Roots<'_>) -> Result<Value, AslError> {
        let mut args = Vec::with_capacity(self.args.len());
        for a in &self.args {
            args.push(match a {
                Arg::Str(v, _) => Value::String(v.clone()),
                Arg::Lit(v) => v.clone(),
                Arg::Path(p) => p.value(roots).map_err(|e| fail(&self.name, &e))?,
                Arg::Call(c) => c.eval(roots)?,
            });
        }
        apply(self, args).map_err(|e| fail(&self.name, &e))
    }
}

fn fail(name: &str, why: &str) -> AslError {
    AslError::new(names::INTRINSIC_FAILURE, format!("{name}: {why}"))
}

struct P {
    s: Vec<char>,
    i: usize,
}

impl P {
    fn peek(&self) -> Option<char> {
        self.s.get(self.i).copied()
    }

    fn ws(&mut self) {
        while self.peek().is_some_and(char::is_whitespace) {
            self.i += 1;
        }
    }

    fn call(&mut self, depth: usize) -> Result<Call, String> {
        if depth >= MOST_NESTING {
            return Err(format!("calls nest more than {MOST_NESTING} deep"));
        }
        self.ws();
        let start = self.i;
        while self
            .peek()
            .is_some_and(|c| c.is_ascii_alphanumeric() || c == '.')
        {
            self.i += 1;
        }
        let name: String = self.s[start..self.i].iter().collect();
        if !FUNCTIONS.contains(&name.as_str()) {
            return Err(format!("'{name}' isn't an intrinsic function"));
        }
        self.ws();
        if self.peek() != Some('(') {
            return Err(format!("'(' is missing after {name}"));
        }
        self.i += 1;
        let mut args = Vec::new();
        self.ws();
        if self.peek() == Some(')') {
            self.i += 1;
            return Ok(Call { name, args });
        }
        loop {
            args.push(self.arg(depth)?);
            self.ws();
            match self.peek() {
                Some(',') => self.i += 1,
                Some(')') => {
                    self.i += 1;
                    return Ok(Call { name, args });
                }
                _ => return Err(format!("',' or ')' expected in {name}(...)")),
            }
        }
    }

    fn arg(&mut self, depth: usize) -> Result<Arg, String> {
        self.ws();
        match self.peek() {
            Some('\'') => {
                self.i += 1;
                let (mut val, mut raw) = (String::new(), String::new());
                loop {
                    match self.peek() {
                        None => return Err("a quoted text isn't closed".into()),
                        Some('\\') => {
                            self.i += 1;
                            let c = self.peek().ok_or("a '\\' ends the text")?;
                            self.i += 1;
                            match c {
                                '\'' => {
                                    val.push('\'');
                                    raw.push('\'');
                                }
                                '{' | '}' | '\\' => {
                                    val.push(c);
                                    raw.push('\\');
                                    raw.push(c);
                                }
                                other => {
                                    return Err(format!(
                                        "'\\{other}' isn't an escape (use \\' \\{{ \\}} \\\\)"
                                    ));
                                }
                            }
                        }
                        Some('\'') => {
                            self.i += 1;
                            return Ok(Arg::Str(val, raw));
                        }
                        Some(c) => {
                            val.push(c);
                            raw.push(c);
                            self.i += 1;
                        }
                    }
                }
            }
            Some('$') => {
                let start = self.i;
                let (mut depth_b, mut quote) = (0i32, None::<char>);
                while let Some(c) = self.peek() {
                    match (quote, c) {
                        (Some(q), c) if c == q => quote = None,
                        (Some(_), _) => {}
                        (None, '\'' | '"') => quote = Some(c),
                        (None, '[' | '(') => depth_b += 1,
                        (None, ']') => depth_b -= 1,
                        (None, ')') if depth_b > 0 => depth_b -= 1,
                        (None, ',' | ')') if depth_b == 0 => break,
                        _ => {}
                    }
                    self.i += 1;
                }
                let text: String = self.s[start..self.i].iter().collect();
                Path::parse(text.trim()).map(Arg::Path)
            }
            Some('S') => self.call(depth + 1).map(Arg::Call),
            _ => {
                let start = self.i;
                while self
                    .peek()
                    .is_some_and(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+'))
                {
                    self.i += 1;
                }
                let text: String = self.s[start..self.i].iter().collect();
                serde_json::from_str::<Value>(&text)
                    .ok()
                    .filter(|v| !v.is_object() && !v.is_array() && !v.is_string())
                    .map(Arg::Lit)
                    .ok_or_else(|| format!("'{text}' isn't a value (texts go in single quotes)"))
            }
        }
    }
}

fn want(args: &[Value], n: std::ops::RangeInclusive<usize>) -> Result<(), String> {
    if n.contains(&args.len()) {
        return Ok(());
    }
    let (a, b) = (*n.start(), *n.end());
    Err(if a == b {
        format!("takes {a} arguments, given {}", args.len())
    } else {
        format!("takes {a} to {b} arguments, given {}", args.len())
    })
}

fn text(v: &Value, what: &str) -> Result<String, String> {
    v.as_str()
        .map(str::to_string)
        .ok_or_else(|| format!("{what} must be a text"))
}

fn list<'a>(v: &'a Value, what: &str) -> Result<&'a Vec<Value>, String> {
    v.as_array().ok_or_else(|| format!("{what} must be a list"))
}

/// A number, rounded to a whole one (as AWS does for these functions).
fn int(v: &Value, what: &str) -> Result<i64, String> {
    let f = v
        .as_f64()
        .ok_or_else(|| format!("{what} must be a number"))?;
    if !f.is_finite() || f.abs() > 9.007_199_254_740_991e15 {
        return Err(format!("{what} is out of range"));
    }
    #[expect(
        clippy::cast_possible_truncation,
        reason = "checked to be within ±2^53 above"
    )]
    Ok(f.round() as i64)
}

fn json_text(v: &Value) -> String {
    serde_json::to_string(v).unwrap_or_default()
}

fn apply(c: &Call, a: Vec<Value>) -> Result<Value, String> {
    match c.name.as_str() {
        "States.Format" => {
            let Some(Arg::Str(_, raw)) = c.args.first() else {
                return Err(
                    "the first argument must be a quoted text with {} where each value goes".into(),
                );
            };
            format(raw, &a[1..])
        }
        "States.StringToJson" => {
            want(&a, 1..=1)?;
            let t = text(&a[0], "the argument")?;
            serde_json::from_str(&t).map_err(|e| format!("not JSON: {e}"))
        }
        "States.JsonToString" => {
            want(&a, 1..=1)?;
            Ok(Value::String(json_text(&a[0])))
        }
        "States.Array" => Ok(Value::Array(a)),
        "States.ArrayPartition" => {
            want(&a, 2..=2)?;
            let l = list(&a[0], "the first argument")?;
            let n = int(&a[1], "the chunk size")?;
            let n = usize::try_from(n)
                .ok()
                .filter(|n| *n > 0)
                .ok_or("the chunk size must be more than 0")?;
            Ok(Value::Array(
                l.chunks(n).map(|c| Value::Array(c.to_vec())).collect(),
            ))
        }
        "States.ArrayContains" => {
            want(&a, 2..=2)?;
            Ok(Value::Bool(
                list(&a[0], "the first argument")?.contains(&a[1]),
            ))
        }
        "States.ArrayRange" => {
            want(&a, 3..=3)?;
            let (first, last, step) = (
                int(&a[0], "start")?,
                int(&a[1], "end")?,
                int(&a[2], "step")?,
            );
            if step == 0 {
                return Err("the step can't be 0".into());
            }
            let mut out = Vec::new();
            let mut i = first;
            while (step > 0 && i <= last) || (step < 0 && i >= last) {
                if out.len() == MOST_RANGE {
                    return Err(format!("makes more than {MOST_RANGE} items"));
                }
                out.push(json!(i));
                i += step;
            }
            Ok(Value::Array(out))
        }
        "States.ArrayGetItem" => {
            want(&a, 2..=2)?;
            let l = list(&a[0], "the first argument")?;
            let i = int(&a[1], "the index")?;
            usize::try_from(i)
                .ok()
                .and_then(|i| l.get(i))
                .cloned()
                .ok_or_else(|| format!("the list has no item {i}"))
        }
        "States.ArrayLength" => {
            want(&a, 1..=1)?;
            Ok(json!(list(&a[0], "the argument")?.len()))
        }
        "States.ArrayUnique" => {
            want(&a, 1..=1)?;
            let mut out: Vec<Value> = Vec::new();
            for v in list(&a[0], "the argument")? {
                if !out.contains(v) {
                    out.push(v.clone());
                }
            }
            Ok(Value::Array(out))
        }
        "States.Base64Encode" => {
            want(&a, 1..=1)?;
            let t = text(&a[0], "the argument")?;
            if t.chars().count() > MOST_CHARS {
                return Err(format!("the text is longer than {MOST_CHARS} characters"));
            }
            Ok(Value::String(
                base64::engine::general_purpose::STANDARD.encode(t.as_bytes()),
            ))
        }
        "States.Base64Decode" => {
            want(&a, 1..=1)?;
            let t = text(&a[0], "the argument")?;
            if t.chars().count() > MOST_CHARS {
                return Err(format!("the text is longer than {MOST_CHARS} characters"));
            }
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(t.trim())
                .map_err(|e| format!("not base64: {e}"))?;
            String::from_utf8(bytes)
                .map(Value::String)
                .map_err(|_| "the decoded bytes aren't UTF-8 text".into())
        }
        "States.Hash" => {
            want(&a, 2..=2)?;
            let data = match &a[0] {
                Value::String(s) => s.clone(),
                other => json_text(other),
            };
            if data.chars().count() > MOST_CHARS {
                return Err(format!("the data is longer than {MOST_CHARS} characters"));
            }
            Ok(Value::String(hash(&data, &text(&a[1], "the algorithm")?)?))
        }
        "States.JsonMerge" => {
            want(&a, 3..=3)?;
            if a[2] != Value::Bool(false) {
                return Err(
                    "only a shallow merge is supported: the third argument must be false".into(),
                );
            }
            let (Value::Object(x), Value::Object(y)) = (&a[0], &a[1]) else {
                return Err("both values must be objects".into());
            };
            let mut out: Map<String, Value> = x.clone();
            for (k, v) in y {
                out.insert(k.clone(), v.clone());
            }
            Ok(Value::Object(out))
        }
        "States.MathRandom" => {
            want(&a, 2..=3)?;
            let (lo, hi) = (int(&a[0], "start")?, int(&a[1], "end")?);
            if hi <= lo {
                return Err("the end must be more than the start".into());
            }
            let n = match a.get(2) {
                Some(seed) => {
                    fastrand::Rng::with_seed(int(seed, "the seed")?.unsigned_abs()).i64(lo..hi)
                }
                None => fastrand::i64(lo..hi),
            };
            Ok(json!(n))
        }
        "States.MathAdd" => {
            want(&a, 2..=2)?;
            let (x, y) = (
                int(&a[0], "the first number")?,
                int(&a[1], "the second number")?,
            );
            let range = i64::from(i32::MIN)..=i64::from(i32::MAX);
            if !range.contains(&x) || !range.contains(&y) {
                return Err("the numbers must be between -2147483648 and 2147483647".into());
            }
            Ok(json!(x + y))
        }
        "States.StringSplit" => {
            want(&a, 2..=2)?;
            let t = text(&a[0], "the text")?;
            let d = text(&a[1], "the delimiters")?;
            Ok(Value::Array(
                t.split(|c| d.contains(c))
                    .filter(|s| !s.is_empty())
                    .map(|s| Value::String(s.to_string()))
                    .collect(),
            ))
        }
        "States.UUID" => {
            want(&a, 0..=0)?;
            Ok(Value::String(uuid::Uuid::new_v4().to_string()))
        }
        other => Err(format!("'{other}' isn't an intrinsic function")),
    }
}

/// `States.Format`'s template filled with `args`: `{}` takes the next one; `\{`, `\}` and `\\` are themselves.
fn format(raw: &str, args: &[Value]) -> Result<Value, String> {
    let mut out = String::new();
    let mut used = 0;
    let mut cs = raw.chars().peekable();
    while let Some(c) = cs.next() {
        match c {
            '\\' => {
                if let Some(n) = cs.next() {
                    out.push(n);
                }
            }
            '{' if cs.peek() == Some(&'}') => {
                cs.next();
                let v = args.get(used).ok_or("there are more {} than values")?;
                used += 1;
                match v {
                    Value::String(s) => out.push_str(s),
                    Value::Array(_) | Value::Object(_) => {
                        return Err(
                            "a value put in a text must be a text, number, true/false or null"
                                .into(),
                        );
                    }
                    other => out.push_str(&json_text(other)),
                }
            }
            c => out.push(c),
        }
    }
    if used != args.len() {
        return Err(format!("{} values for {used} {{}}", args.len()));
    }
    Ok(Value::String(out))
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

pub(crate) fn hash(data: &str, alg: &str) -> Result<String, String> {
    use sha2::Digest;
    let d = data.as_bytes();
    Ok(match alg {
        "MD5" => hex(&md5::Md5::digest(d)),
        "SHA-1" => hex(&sha1::Sha1::digest(d)),
        "SHA-256" => hex(&sha2::Sha256::digest(d)),
        "SHA-384" => hex(&sha2::Sha384::digest(d)),
        "SHA-512" => hex(&sha2::Sha512::digest(d)),
        other => {
            return Err(format!(
                "'{other}' isn't an algorithm (MD5, SHA-1, SHA-256, SHA-384, SHA-512)"
            ));
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(call: &str, doc: &Value) -> Result<Value, String> {
        let ctx = json!({});
        let vars = Map::new();
        Call::parse(call)?
            .eval(Roots {
                doc,
                ctx: &ctx,
                vars: &vars,
            })
            .map_err(|e| e.cause)
    }

    #[test]
    fn the_documented_examples() -> Result<(), String> {
        let d = json!({"name": "Arnav", "Id": 123_456, "inputArray": [1, 2, 3, 4, 5, 6, 7, 8, 9],
                       "s": "{\"foo\": \"bar\"}", "o": {"foo": "bar"},
                       "json1": {"a": {"a1": 1, "a2": 2}, "b": 2}, "json2": {"a": {"a3": 1, "a4": 2}, "c": 3}});
        assert_eq!(
            run("States.Format('Hello, my name is {}.', $.name)", &d)?,
            json!("Hello, my name is Arnav.")
        );
        assert_eq!(
            run("States.Format('\\{literal\\} {} \\'q\\'', 3)", &d)?,
            json!("{literal} 3 'q'")
        );
        assert!(run("States.Format('{} {}', 1)", &d).is_err());
        assert_eq!(run("States.Array($.Id)", &d)?, json!([123_456]));
        assert_eq!(
            run("States.ArrayPartition($.inputArray, 4)", &d)?,
            json!([[1, 2, 3, 4], [5, 6, 7, 8], [9]])
        );
        assert_eq!(
            run("States.ArrayContains($.inputArray, 5)", &d)?,
            json!(true)
        );
        assert_eq!(
            run("States.ArrayRange(1, 9, 2)", &d)?,
            json!([1, 3, 5, 7, 9])
        );
        assert!(run("States.ArrayRange(1, 2000, 1)", &d).is_err());
        assert_eq!(run("States.ArrayGetItem($.inputArray, 5)", &d)?, json!(6));
        assert_eq!(run("States.ArrayLength($.inputArray)", &d)?, json!(9));
        assert_eq!(
            run("States.ArrayUnique(States.Array(1,2,3,3,3,3,3,3,4))", &d)?,
            json!([1, 2, 3, 4])
        );
        assert_eq!(
            run("States.Base64Encode('Data to encode')", &d)?,
            json!("RGF0YSB0byBlbmNvZGU=")
        );
        assert_eq!(
            run("States.Base64Decode('RGF0YSB0byBlbmNvZGU=')", &d)?,
            json!("Data to encode")
        );
        assert_eq!(
            run("States.Hash('input data', 'SHA-1')", &d)?,
            // the docs print this one character short; this is the real SHA-1
            json!("aaff4a450a104cd177d28d18d74485e8cae074b7")
        );
        assert_eq!(
            run("States.Hash('abc', 'MD5')", &d)?,
            json!("900150983cd24fb0d6963f7d28e17f72")
        );
        assert_eq!(run("States.StringToJson($.s)", &d)?, json!({"foo": "bar"}));
        assert_eq!(
            run("States.JsonToString($.o)", &d)?,
            json!("{\"foo\":\"bar\"}")
        );
        assert_eq!(
            run("States.JsonMerge($.json1, $.json2, false)", &d)?,
            json!({"a": {"a3": 1, "a4": 2}, "b": 2, "c": 3})
        );
        assert!(run("States.JsonMerge($.json1, $.json2, true)", &d).is_err());
        assert_eq!(run("States.MathAdd(111, -1)", &d)?, json!(110));
        let r = run("States.MathRandom(1, 999)", &d)?;
        assert!(r.as_i64().is_some_and(|n| (1..999).contains(&n)));
        assert_eq!(
            run("States.MathRandom(1, 999, 7)", &d)?,
            run("States.MathRandom(1, 999, 7)", &d)?
        );
        assert_eq!(
            run("States.StringSplit('This.is+a,test=string', '.+,=')", &d)?,
            json!(["This", "is", "a", "test", "string"])
        );
        assert_eq!(run("States.UUID()", &d)?.as_str().map(str::len), Some(36));
        assert!(Call::parse("States.Nope(1)").is_err());
        assert!(Call::parse("States.Array(1").is_err());
        assert!(run("States.ArrayLength($.missing)", &d).is_err());
        Ok(())
    }
}
