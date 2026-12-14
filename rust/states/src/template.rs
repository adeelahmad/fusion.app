//! Payload templates (`Parameters`, `ResultSelector`, `ItemSelector`, `Assign`): a JSON value whose `"name.$"` fields
//! take their value from a path or an intrinsic function, the `.$` dropped.

use serde_json::{Map, Value};

use crate::error::{AslError, names};
use crate::intrinsic::{Call, is_call};
use crate::path::{Path, Roots};

/// The value of one `.$` field's text: a path, or a call.
pub fn dynamic(text: &str, roots: Roots<'_>, field: &str) -> Result<Value, AslError> {
    if is_call(text) {
        let c = Call::parse(text)
            .map_err(|e| AslError::new(names::INTRINSIC_FAILURE, format!("{field}: {e}")))?;
        return c.eval(roots);
    }
    let p = Path::parse(text).map_err(|e| AslError::runtime(format!("{field}: {e}")))?;
    p.value(roots).map_err(|e| {
        AslError::runtime(format!(
            "{e} (field '{field}' wants it); check the path or the state's InputPath"
        ))
    })
}

/// The template filled in.
pub fn fill(t: &Value, roots: Roots<'_>) -> Result<Value, AslError> {
    match t {
        Value::Object(o) => {
            let mut out = Map::new();
            for (k, v) in o {
                if let Some(name) = k.strip_suffix(".$") {
                    let Some(text) = v.as_str() else {
                        return Err(AslError::runtime(format!(
                            "the field '{k}' ends in .$, so its value must be a path or an intrinsic function"
                        )));
                    };
                    out.insert(name.to_string(), dynamic(text, roots, k)?);
                } else {
                    out.insert(k.clone(), fill(v, roots)?);
                }
            }
            Ok(Value::Object(out))
        }
        Value::Array(a) => a
            .iter()
            .map(|v| fill(v, roots))
            .collect::<Result<_, _>>()
            .map(Value::Array),
        other => Ok(other.clone()),
    }
}

/// What's wrong with a template, found before it runs: each `.$` field's path or call must read.
pub fn check(t: &Value, at: &str, out: &mut Vec<String>) {
    match t {
        Value::Object(o) => {
            for (k, v) in o {
                if k.ends_with(".$") {
                    match v.as_str() {
                        None => out.push(format!(
                            "{at}.{k}: a field ending in .$ needs a path or an intrinsic function"
                        )),
                        Some(text) if is_call(text) => {
                            if let Err(e) = Call::parse(text) {
                                out.push(format!("{at}.{k}: {e}"));
                            }
                        }
                        Some(text) => {
                            if let Err(e) = Path::parse(text) {
                                out.push(format!("{at}.{k}: {e}"));
                            }
                        }
                    }
                } else {
                    check(v, &format!("{at}.{k}"), out);
                }
            }
        }
        Value::Array(a) => {
            for (i, v) in a.iter().enumerate() {
                check(v, &format!("{at}[{i}]"), out);
            }
        }
        _ => {}
    }
}

/// An `Assign`'s new variables: every value worked out first (from the values as they were), then all set.
pub fn assign(t: &Value, roots: Roots<'_>, vars: &mut Map<String, Value>) -> Result<(), AslError> {
    let Value::Object(filled) = fill(t, roots)? else {
        return Err(AslError::runtime("Assign must be an object"));
    };
    vars.extend(filled);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn templates_fill_their_dollar_fields() -> Result<(), AslError> {
        let doc = json!({"name": "Sara", "n": [1, 2]});
        let ctx = json!({"Execution": {"Name": "e1"}});
        let mut vars = Map::new();
        vars.insert("x".into(), json!(3));
        let roots = Roots {
            doc: &doc,
            ctx: &ctx,
            vars: &vars,
        };
        let t = json!({"who.$": "$.name", "fixed": "a", "deep": {"exec.$": "$$.Execution.Name"},
                        "list": [{"v.$": "$x"}], "msg.$": "States.Format('hi {}', $.name)"});
        assert_eq!(
            fill(&t, roots)?,
            json!({"who": "Sara", "fixed": "a", "deep": {"exec": "e1"}, "list": [{"v": 3}], "msg": "hi Sara"})
        );
        let e = fill(&json!({"x.$": "$.nope"}), roots).err();
        assert_eq!(e.map(|e| e.error), Some(names::RUNTIME.to_string()));
        let mut problems = Vec::new();
        check(
            &json!({"a.$": "nope", "b": {"c.$": "States.Bad()"}, "d.$": 3}),
            "Parameters",
            &mut problems,
        );
        assert_eq!(problems.len(), 3);
        let mut v2 = vars.clone();
        assign(&json!({"x.$": "$.name", "y.$": "$x"}), roots, &mut v2)?;
        assert_eq!(v2.get("y"), Some(&json!(3)));
        assert_eq!(v2.get("x"), Some(&json!("Sara")));
        Ok(())
    }
}
