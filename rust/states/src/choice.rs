//! A Choice state's rules: comparisons of a `Variable` with a value or another path, the type tests, and `And`, `Or`,
//! `Not`.

use chrono::{DateTime, FixedOffset};
use serde_json::{Map, Value};

use crate::error::AslError;
use crate::path::{Path, Roots};

/// What a comparison compares as.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Family {
    String,
    Numeric,
    Boolean,
    Timestamp,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rel {
    Equals,
    LessThan,
    LessThanEquals,
    GreaterThan,
    GreaterThanEquals,
    Matches,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IsTest {
    Null,
    Present,
    Numeric,
    String,
    Boolean,
    Timestamp,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Against {
    Value(Value),
    Path(Path),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Rule {
    /// JSONata's `Condition` (`"{% … %}"` or true/false), on a JSONata Choice.
    Condition(Value),
    And(Vec<Rule>),
    Or(Vec<Rule>),
    Not(Box<Rule>),
    Compare {
        variable: Path,
        family: Family,
        rel: Rel,
        against: Against,
    },
    Is {
        variable: Path,
        test: IsTest,
        want: bool,
    },
}

/// An RFC 3339 time as ASL takes it (an upper-case T and Z).
pub fn timestamp(s: &str) -> Option<DateTime<FixedOffset>> {
    if s.contains('t') || s.contains('z') {
        return None;
    }
    DateTime::parse_from_rfc3339(s).ok()
}

fn operator(name: &str) -> Option<(Family, Rel, bool)> {
    let (name, path) = match name.strip_suffix("Path") {
        Some(n) => (n, true),
        None => (name, false),
    };
    let fams = [
        ("String", Family::String),
        ("Numeric", Family::Numeric),
        ("Boolean", Family::Boolean),
        ("Timestamp", Family::Timestamp),
    ];
    let rels = [
        ("Equals", Rel::Equals),
        ("LessThanEquals", Rel::LessThanEquals),
        ("LessThan", Rel::LessThan),
        ("GreaterThanEquals", Rel::GreaterThanEquals),
        ("GreaterThan", Rel::GreaterThan),
        ("Matches", Rel::Matches),
    ];
    for (fp, f) in fams {
        if let Some(rest) = name.strip_prefix(fp) {
            let rel = rels.iter().find(|(r, _)| *r == rest)?.1;
            let ok = match f {
                Family::Boolean => rel == Rel::Equals,
                Family::String => !(rel == Rel::Matches && path),
                _ => rel != Rel::Matches,
            };
            return ok.then_some((f, rel, path));
        }
    }
    None
}

fn is_test(name: &str) -> Option<IsTest> {
    Some(match name {
        "IsNull" => IsTest::Null,
        "IsPresent" => IsTest::Present,
        "IsNumeric" => IsTest::Numeric,
        "IsString" => IsTest::String,
        "IsBoolean" => IsTest::Boolean,
        "IsTimestamp" => IsTest::Timestamp,
        _ => return None,
    })
}

impl Rule {
    /// Reads a rule; `top` for a Choices entry (which has `Next`; nested ones don't).
    pub fn parse(v: &Value, at: &str, top: bool) -> Result<Rule, Vec<String>> {
        let Some(o) = v.as_object() else {
            return Err(vec![format!("{at}: a rule must be an object")]);
        };
        let mut problems = Vec::new();
        let extra = |o: &Map<String, Value>, own: &[&str], problems: &mut Vec<String>| {
            for k in o.keys() {
                let fine = own.contains(&k.as_str())
                    || k == "Comment"
                    || (top && (k == "Next" || k == "Assign"));
                if !fine {
                    problems.push(format!("{at}: the field '{k}' isn't allowed in this rule"));
                }
            }
        };
        if top && o.get("Next").and_then(Value::as_str).is_none() {
            problems.push(format!("{at}.Next: name the state this rule goes to"));
        }
        if !top && o.contains_key("Next") {
            problems.push(format!("{at}: only a top-level rule has Next"));
        }
        let rule = if let Some(a) = o.get("And").or_else(|| o.get("Or")) {
            let and = o.contains_key("And");
            extra(o, &[if and { "And" } else { "Or" }], &mut problems);
            let list = a.as_array().cloned().unwrap_or_default();
            if list.is_empty() {
                problems.push(format!("{at}: And/Or needs a list of rules"));
            }
            let mut rules = Vec::new();
            for (i, r) in list.iter().enumerate() {
                match Rule::parse(
                    r,
                    &format!("{at}.{}[{i}]", if and { "And" } else { "Or" }),
                    false,
                ) {
                    Ok(r) => rules.push(r),
                    Err(es) => problems.extend(es),
                }
            }
            if and {
                Rule::And(rules)
            } else {
                Rule::Or(rules)
            }
        } else if let Some(n) = o.get("Not") {
            extra(o, &["Not"], &mut problems);
            match Rule::parse(n, &format!("{at}.Not"), false) {
                Ok(r) => Rule::Not(Box::new(r)),
                Err(es) => {
                    problems.extend(es);
                    Rule::And(Vec::new())
                }
            }
        } else {
            let variable = match o.get("Variable").and_then(Value::as_str).map(Path::parse) {
                Some(Ok(p)) => Some(p),
                Some(Err(e)) => {
                    problems.push(format!("{at}.Variable: {e}"));
                    None
                }
                None => {
                    problems.push(format!("{at}.Variable: the path to test is missing"));
                    None
                }
            };
            let ops: Vec<&String> = o
                .keys()
                .filter(|k| *k != "Variable" && *k != "Next" && *k != "Comment" && *k != "Assign")
                .collect();
            if ops.len() != 1 {
                problems.push(format!("{at}: a rule has exactly one comparison, such as StringEquals, NumericLessThanPath or IsNull"));
            }
            let op = ops.first().map(|s| s.as_str()).unwrap_or_default();
            let value = o.get(op).cloned().unwrap_or(Value::Null);
            let variable = variable.unwrap_or(Path {
                root: crate::path::Root::Doc,
                segs: Vec::new(),
                text: "$".into(),
            });
            if let Some(test) = is_test(op) {
                let Value::Bool(want) = value else {
                    problems.push(format!("{at}.{op}: must be true or false"));
                    return Err(problems);
                };
                Rule::Is {
                    variable,
                    test,
                    want,
                }
            } else if let Some((family, rel, by_path)) = operator(op) {
                let against = if by_path {
                    match value.as_str().map(Path::parse) {
                        Some(Ok(p)) => Against::Path(p),
                        _ => {
                            problems.push(format!("{at}.{op}: must be a path"));
                            Against::Value(Value::Null)
                        }
                    }
                } else {
                    let ok = match family {
                        Family::String => value.is_string(),
                        Family::Numeric => value.is_number(),
                        Family::Boolean => value.is_boolean(),
                        Family::Timestamp => value.as_str().and_then(timestamp).is_some(),
                    };
                    if !ok {
                        problems.push(format!(
                            "{at}.{op}: the value isn't a {}",
                            match family {
                                Family::String => "text",
                                Family::Numeric => "number",
                                Family::Boolean => "true/false",
                                Family::Timestamp => "time like 2026-12-14T10:00:00Z",
                            }
                        ));
                    }
                    Against::Value(value)
                };
                Rule::Compare {
                    variable,
                    family,
                    rel,
                    against,
                }
            } else {
                if !op.is_empty() {
                    problems.push(format!("{at}: '{op}' isn't a comparison"));
                }
                Rule::And(Vec::new())
            }
        };
        if problems.is_empty() {
            Ok(rule)
        } else {
            Err(problems)
        }
    }

    /// Whether the rule holds. A `Variable` that isn't there is an error (`States.Runtime`), except for `IsPresent`.
    pub fn holds(&self, roots: Roots<'_>) -> Result<bool, AslError> {
        match self {
            Rule::Condition(c) => crate::jsonata::condition(
                c,
                crate::jsonata::Scope {
                    input: roots.doc,
                    result: None,
                    error_output: None,
                    context: roots.ctx,
                    vars: roots.vars,
                },
                "Condition",
            ),
            Rule::And(rs) => {
                for r in rs {
                    if !r.holds(roots)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
            Rule::Or(rs) => {
                for r in rs {
                    if r.holds(roots)? {
                        return Ok(true);
                    }
                }
                Ok(false)
            }
            Rule::Not(r) => Ok(!r.holds(roots)?),
            Rule::Is {
                variable,
                test,
                want,
            } => {
                let got = variable.select(roots).map_err(AslError::runtime)?;
                let v = if variable.definite() {
                    got.first().copied()
                } else {
                    None
                };
                let holds = match test {
                    IsTest::Present => !got.is_empty(),
                    _ => {
                        let Some(v) = v else {
                            return Err(missing(variable));
                        };
                        match test {
                            IsTest::Null => v.is_null(),
                            IsTest::Numeric => v.is_number(),
                            IsTest::String => v.is_string(),
                            IsTest::Boolean => v.is_boolean(),
                            IsTest::Timestamp => v.as_str().and_then(timestamp).is_some(),
                            IsTest::Present => true,
                        }
                    }
                };
                Ok(holds == *want)
            }
            Rule::Compare {
                variable,
                family,
                rel,
                against,
            } => {
                let v = variable.value(roots).map_err(|_| missing(variable))?;
                let w = match against {
                    Against::Value(w) => w.clone(),
                    Against::Path(p) => p.value(roots).map_err(|_| missing(p))?,
                };
                Ok(compare(&v, *family, *rel, &w))
            }
        }
    }
}

fn missing(p: &Path) -> AslError {
    AslError::runtime(format!(
        "Invalid path '{}': the choice state's condition path references an invalid value",
        p.text
    ))
}

fn ord_ok(o: std::cmp::Ordering, rel: Rel) -> bool {
    use std::cmp::Ordering::{Equal, Greater, Less};
    match rel {
        Rel::Equals => o == Equal,
        Rel::LessThan => o == Less,
        Rel::LessThanEquals => o != Greater,
        Rel::GreaterThan => o == Greater,
        Rel::GreaterThanEquals => o != Less,
        Rel::Matches => false,
    }
}

/// Values of the wrong type never match (no error, as AWS does).
fn compare(v: &Value, family: Family, rel: Rel, w: &Value) -> bool {
    match family {
        Family::String => match (v.as_str(), w.as_str()) {
            (Some(a), Some(b)) if rel == Rel::Matches => wildcard(a, b),
            // Java's compareTo: by UTF-16 code unit
            (Some(a), Some(b)) => ord_ok(a.encode_utf16().cmp(b.encode_utf16()), rel),
            _ => false,
        },
        Family::Numeric => match (v.as_f64(), w.as_f64()) {
            (Some(a), Some(b)) if v.is_number() && w.is_number() => {
                a.partial_cmp(&b).is_some_and(|o| ord_ok(o, rel))
            }
            _ => false,
        },
        Family::Boolean => matches!((v, w), (Value::Bool(a), Value::Bool(b)) if a == b),
        Family::Timestamp => match (
            v.as_str().and_then(timestamp),
            w.as_str().and_then(timestamp),
        ) {
            (Some(a), Some(b)) => ord_ok(a.cmp(&b), rel),
            _ => false,
        },
    }
}

/// `StringMatches`: `*` is any run of characters; `\*` a star and `\\` a backslash.
pub fn wildcard(text: &str, pattern: &str) -> bool {
    #[derive(Clone, Copy, PartialEq)]
    enum T {
        Star,
        Ch(char),
    }
    let mut toks = Vec::new();
    let mut cs = pattern.chars();
    while let Some(c) = cs.next() {
        match c {
            '\\' => toks.push(T::Ch(cs.next().unwrap_or('\\'))),
            '*' => toks.push(T::Star),
            c => toks.push(T::Ch(c)),
        }
    }
    let t: Vec<char> = text.chars().collect();
    // greedy with backtracking to the last star
    let (mut i, mut j) = (0usize, 0usize);
    let (mut star, mut mark) = (None::<usize>, 0usize);
    while i < t.len() {
        match toks.get(j) {
            Some(T::Ch(c)) if *c == t[i] => {
                i += 1;
                j += 1;
            }
            Some(T::Star) => {
                star = Some(j);
                mark = i;
                j += 1;
            }
            _ => match star {
                Some(s) => {
                    j = s + 1;
                    mark += 1;
                    i = mark;
                }
                None => return false,
            },
        }
    }
    toks[j..].iter().all(|t| *t == T::Star)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn holds(rule: Value, doc: &Value) -> Result<bool, String> {
        let r = Rule::parse(&rule, "r", false).map_err(|e| e.join("; "))?;
        let ctx = json!({});
        let vars = Map::new();
        r.holds(Roots {
            doc,
            ctx: &ctx,
            vars: &vars,
        })
        .map_err(|e| e.to_string())
    }

    #[test]
    fn every_comparison() -> Result<(), String> {
        let d = json!({"s": "abc", "n": 5, "b": true, "t": "2026-12-14T10:00:00Z", "t2": "2026-12-15T00:00:00+01:00",
                       "z": null, "other": 5, "file": "log-2026.txt", "star": "a*b"});
        assert!(holds(
            json!({"Variable": "$.s", "StringEquals": "abc"}),
            &d
        )?);
        assert!(holds(
            json!({"Variable": "$.s", "StringLessThan": "abd"}),
            &d
        )?);
        assert!(holds(
            json!({"Variable": "$.s", "StringGreaterThanEquals": "abc"}),
            &d
        )?);
        assert!(holds(
            json!({"Variable": "$.file", "StringMatches": "log-*.txt"}),
            &d
        )?);
        assert!(!holds(
            json!({"Variable": "$.file", "StringMatches": "log-*.csv"}),
            &d
        )?);
        assert!(holds(
            json!({"Variable": "$.star", "StringMatches": "a\\*b"}),
            &d
        )?);
        assert!(holds(json!({"Variable": "$.n", "NumericEquals": 5}), &d)?);
        assert!(holds(
            json!({"Variable": "$.n", "NumericLessThanEqualsPath": "$.other"}),
            &d
        )?);
        assert!(!holds(json!({"Variable": "$.s", "NumericEquals": 5}), &d)?);
        assert!(holds(
            json!({"Variable": "$.b", "BooleanEquals": true}),
            &d
        )?);
        assert!(holds(
            json!({"Variable": "$.t", "TimestampLessThanPath": "$.t2"}),
            &d
        )?);
        assert!(holds(
            json!({"Variable": "$.t", "TimestampEquals": "2026-12-14T11:00:00+01:00"}),
            &d
        )?);
        assert!(holds(json!({"Variable": "$.z", "IsNull": true}), &d)?);
        assert!(holds(
            json!({"Variable": "$.nope", "IsPresent": false}),
            &d
        )?);
        assert!(holds(json!({"Variable": "$.t", "IsTimestamp": true}), &d)?);
        assert!(holds(json!({"Variable": "$.n", "IsNumeric": true}), &d)?);
        assert!(holds(
            json!({"And": [{"Variable": "$.n", "NumericGreaterThan": 1}, {"Not": {"Variable": "$.s", "StringEquals": "x"}}]}),
            &d
        )?);
        assert!(holds(
            json!({"Or": [{"Variable": "$.n", "NumericGreaterThan": 9}, {"Variable": "$.b", "BooleanEquals": true}]}),
            &d
        )?);
        assert!(holds(json!({"Variable": "$.nope", "StringEquals": "x"}), &d).is_err());
        assert!(
            Rule::parse(
                &json!({"Variable": "$.s", "StringMatchesPath": "$.x"}),
                "r",
                false
            )
            .is_err()
        );
        assert!(
            Rule::parse(
                &json!({"Variable": "$.s", "NumericEquals": "5"}),
                "r",
                false
            )
            .is_err()
        );
        assert!(
            Rule::parse(
                &json!({"Variable": "$.s", "StringEquals": "a", "Next": "X"}),
                "r",
                false
            )
            .is_err()
        );
        Ok(())
    }

    #[test]
    fn wildcards() {
        assert!(wildcard("", "*"));
        assert!(wildcard("abc", "a*c"));
        assert!(wildcard("abcbc", "a*bc"));
        assert!(!wildcard("abcd", "a*c"));
        assert!(wildcard("a\\b", "a\\\\b"));
        assert!(timestamp("2026-12-14t10:00:00z").is_none());
    }
}
