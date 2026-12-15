//! JSONata in state machines (`QueryLanguage: "JSONata"`, ADR-106 amended), as Step Functions runs it.
//!
//! - A string that starts with `{%` and ends with `%}` is an expression, wherever it is in a field's value (an
//!   object's field, a list's element, the whole value); any other string is itself.
//! - Expressions see `$states` (`input`, `result`, `errorOutput`, `context`) and the workflow's variables.
//! - Step Functions' own functions are bound too: `$partition`, `$range`, `$hash`, `$random` (with a seed),
//!   `$uuid` and `$parse`; `$eval` isn't available.
//! - An expression that fails, gives nothing (undefined), or runs longer than a second is `States.QueryEvaluationError`.
//!
//! The engine is jlens-core (MIT), which passes 98% of jsonata-js's own test suite.

use std::time::Duration;

use jlens_core::{Bindings, Expression, HostFunction, Options};
use serde_json::{Map, Value, json};

use crate::error::{AslError, names};

/// The longest an expression may run, as on AWS.
pub const MOST_TIME: Duration = Duration::from_secs(1);

/// The expression inside `{% … %}`, when the text is one.
pub fn expr_of(s: &str) -> Option<&str> {
    s.strip_prefix("{%")?.strip_suffix("%}")
}

/// Whether a value holds an expression anywhere.
pub fn has_expr(v: &Value) -> bool {
    match v {
        Value::String(s) => expr_of(s).is_some(),
        Value::Array(a) => a.iter().any(has_expr),
        Value::Object(o) => o.values().any(has_expr),
        _ => false,
    }
}

/// Checks every expression in a value; `allowed` names the `$states` fields it may read.
pub fn check(v: &Value, at: &str, allowed: &[&str], problems: &mut Vec<String>) {
    match v {
        Value::String(s) => {
            if let Some(e) = expr_of(s) {
                check_expr(e, at, allowed, problems);
            } else if s.starts_with("{%") || (s.ends_with("%}") && s.contains("{%")) {
                problems.push(format!(
                    "{at}: an expression must start with {{% and end with %}}, with nothing around them"
                ));
            }
        }
        Value::Array(a) => {
            for (i, x) in a.iter().enumerate() {
                check(x, &format!("{at}[{i}]"), allowed, problems);
            }
        }
        Value::Object(o) => {
            for (k, x) in o {
                check(x, &format!("{at}.{k}"), allowed, problems);
            }
        }
        _ => {}
    }
}

fn check_expr(e: &str, at: &str, allowed: &[&str], problems: &mut Vec<String>) {
    if let Err(err) = Expression::compile(e) {
        problems.push(format!("{at}: the JSONata doesn't read: {}", err.message()));
        return;
    }
    for f in ["result", "errorOutput"] {
        if !allowed.contains(&f) && e.contains(&format!("$states.{f}")) {
            problems.push(format!("{at}: $states.{f} isn't there in this field"));
        }
    }
}

/// What an expression sees.
#[derive(Clone, Copy)]
pub struct Scope<'a> {
    pub input: &'a Value,
    pub result: Option<&'a Value>,
    pub error_output: Option<&'a Value>,
    pub context: &'a Value,
    pub vars: &'a Map<String, Value>,
}

fn query_error(msg: impl Into<String>) -> AslError {
    AslError::new(names::QUERY_EVALUATION_ERROR, msg)
}

fn host_error(code: &str, msg: &str) -> jlens_core::Error {
    jlens_core::Error::new(code).with("message", msg)
}

fn number(v: Option<&Value>) -> Option<f64> {
    v.and_then(Value::as_f64)
}

/// Step Functions' own functions.
fn functions(b: Bindings) -> Bindings {
    let partition = HostFunction::new(2, |args, _| {
        let Some(Value::Array(a)) = args.first().cloned().flatten() else {
            return Err(host_error("T0410", "$partition: give a list first"));
        };
        let size = number(args.get(1).and_then(Option::as_ref))
            .unwrap_or(0.0)
            .floor();
        if size < 1.0 {
            return Err(host_error(
                "D3001",
                "$partition: the chunk size must be 1 or more",
            ));
        }
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "checked ≥ 1"
        )]
        let size = size as usize;
        Ok(Some(Value::Array(
            a.chunks(size).map(|c| Value::Array(c.to_vec())).collect(),
        )))
    })
    .without_input();
    let range = HostFunction::new(3, |args, _| {
        let n = |i: usize| number(args.get(i).and_then(Option::as_ref)).map(f64::floor);
        let (Some(start), Some(end), Some(step)) = (n(0), n(1), n(2)) else {
            return Err(host_error(
                "T0410",
                "$range: give start, end and step as numbers",
            ));
        };
        if step == 0.0 {
            return Err(host_error("D3001", "$range: the step can't be 0"));
        }
        let mut out = Vec::new();
        let mut x = start;
        while (step > 0.0 && x <= end) || (step < 0.0 && x >= end) {
            if out.len() >= crate::intrinsic::MOST_RANGE {
                return Err(host_error(
                    "D3001",
                    &format!("$range: at most {} values", crate::intrinsic::MOST_RANGE),
                ));
            }
            out.push(json!(x));
            x += step;
        }
        Ok(Some(Value::Array(out)))
    })
    .without_input();
    let hash = HostFunction::new(2, |args, _| {
        let data = match args.first().cloned().flatten() {
            Some(Value::String(s)) => s,
            _ => return Err(host_error("T0410", "$hash: give a text to hash")),
        };
        let alg = args
            .get(1)
            .and_then(Option::as_ref)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        crate::intrinsic::hash(&data, &alg)
            .map(|h| Some(Value::String(h)))
            .map_err(|e| host_error("D3001", &format!("$hash: {e}")))
    })
    .without_input();
    let random = HostFunction::new(1, |args, _| {
        let r = match number(args.first().and_then(Option::as_ref)) {
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "any seed will do"
            )]
            Some(seed) => fastrand::Rng::with_seed(seed.floor() as i64 as u64).f64(),
            None => fastrand::f64(),
        };
        Ok(Some(json!(r)))
    })
    .without_input();
    let uuid = HostFunction::new(0, |_, _| Ok(Some(json!(uuid::Uuid::new_v4().to_string()))))
        .without_input();
    let parse = HostFunction::new(1, |args, _| match args.first().cloned().flatten() {
        Some(Value::String(s)) => serde_json::from_str(&s)
            .map(Some)
            .map_err(|e| host_error("D3001", &format!("$parse: the text isn't JSON: {e}"))),
        _ => Err(host_error("T0410", "$parse: give a JSON text")),
    })
    .without_input();
    let eval = HostFunction::new(2, |_, _| {
        Err(host_error(
            "D3001",
            "$eval isn't available in state machines; use $parse",
        ))
    })
    .without_input();
    b.function("partition", partition)
        .function("range", range)
        .function("hash", hash)
        .function("random", random)
        .function("uuid", uuid)
        .function("parse", parse)
        .function("eval", eval)
}

fn bindings(scope: Scope<'_>) -> Bindings {
    let mut states = Map::new();
    states.insert("input".into(), scope.input.clone());
    if let Some(r) = scope.result {
        states.insert("result".into(), r.clone());
    }
    if let Some(e) = scope.error_output {
        states.insert("errorOutput".into(), e.clone());
    }
    states.insert("context".into(), scope.context.clone());
    let mut b = Bindings::new();
    for (k, v) in scope.vars {
        b = b.var(k.clone(), v.clone());
    }
    functions(b.var("states", Value::Object(states)))
}

/// One expression's value; `None` when it gives nothing.
pub fn eval(e: &str, scope: Scope<'_>) -> Result<Option<Value>, AslError> {
    let x = Expression::compile(e).map_err(|err| query_error(err.message()))?;
    let mut opts = Options::default();
    opts.timeout = Some(MOST_TIME);
    x.evaluate_with(Some(scope.input), &bindings(scope), &opts)
        .map_err(|err| query_error(format!("{e}: {}", err.message())))
}

/// A field's value with every expression in it worked out. An expression that gives nothing is an error, as JSON
/// can't hold it.
pub fn fill(v: &Value, scope: Scope<'_>, what: &str) -> Result<Value, AslError> {
    match v {
        Value::String(s) => match expr_of(s) {
            Some(e) => eval(e, scope)?.ok_or_else(|| {
                query_error(format!(
                    "{what}: the expression {s} gave nothing (undefined)"
                ))
            }),
            None => Ok(v.clone()),
        },
        Value::Array(a) => a
            .iter()
            .enumerate()
            .map(|(i, x)| fill(x, scope, &format!("{what}[{i}]")))
            .collect::<Result<Vec<_>, _>>()
            .map(Value::Array),
        Value::Object(o) => {
            let mut out = Map::new();
            for (k, x) in o {
                out.insert(k.clone(), fill(x, scope, &format!("{what}.{k}"))?);
            }
            Ok(Value::Object(out))
        }
        other => Ok(other.clone()),
    }
}

/// `Assign`: every variable worked out from the variables as they were (they change together, afterwards).
pub fn assign(a: &Value, scope: Scope<'_>, vars: &mut Map<String, Value>) -> Result<(), AslError> {
    let Value::Object(o) = a else {
        return Err(AslError::runtime("Assign must be an object"));
    };
    let mut out = Vec::with_capacity(o.len());
    for (k, x) in o {
        out.push((k.clone(), fill(x, scope, &format!("Assign.{k}"))?));
    }
    vars.extend(out);
    Ok(())
}

/// A field that must be a number of seconds (or a count), 0 or more.
pub fn seconds(v: &Value, scope: Scope<'_>, what: &str) -> Result<f64, AslError> {
    match fill(v, scope, what)? {
        Value::Number(n) => n
            .as_f64()
            .filter(|n| *n >= 0.0 && n.is_finite())
            .ok_or_else(|| query_error(format!("{what} gave a number below 0"))),
        other => Err(query_error(format!("{what} gave {other}, not a number"))),
    }
}

/// A field that must be a text.
pub fn text(v: &Value, scope: Scope<'_>, what: &str) -> Result<String, AslError> {
    match fill(v, scope, what)? {
        Value::String(s) => Ok(s),
        other => Err(query_error(format!("{what} gave {other}, not a text"))),
    }
}

/// A Choice rule's `Condition`: true or false.
pub fn condition(v: &Value, scope: Scope<'_>, what: &str) -> Result<bool, AslError> {
    match fill(v, scope, what)? {
        Value::Bool(b) => Ok(b),
        other => Err(query_error(format!(
            "{what} gave {other}, not true or false"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scope<'a>(input: &'a Value, vars: &'a Map<String, Value>, ctx: &'a Value) -> Scope<'a> {
        Scope {
            input,
            result: None,
            error_output: None,
            context: ctx,
            vars,
        }
    }

    #[test]
    fn expressions_fill_fields_and_see_states_and_variables() -> Result<(), AslError> {
        let input =
            json!({"title": "Doctor", "products": [{"c": 0, "n": "a"}, {"c": 5, "n": "b"}]});
        let mut vars = Map::new();
        vars.insert("customerName".into(), json!("María"));
        let ctx = json!({"State": {"Name": "S"}});
        let s = scope(&input, &vars, &ctx);
        let out = fill(
            &json!({"static": "Hello", "title": "{% $states.input.title %}", "name": "{% $customerName %}",
                    "not-evaluated": "$customerName", "diet": "{% $states.input.products[c=0].n %}",
                    "state": "{% $states.context.State.Name %}", "list": [1, "{% 1 + 1 %}"]}),
            s,
            "Arguments",
        )?;
        assert_eq!(
            out,
            json!({"static": "Hello", "title": "Doctor", "name": "María", "not-evaluated": "$customerName",
                   "diet": "a", "state": "S", "list": [1, 2]})
        );
        let e = fill(&json!("{% $states.input.nope %}"), s, "Output").err();
        assert_eq!(
            e.map(|e| e.error),
            Some(names::QUERY_EVALUATION_ERROR.to_string())
        );
        assert!(fill(&json!("{% 1 + 'a' %}"), s, "Output").is_err());
        Ok(())
    }

    #[test]
    fn step_functions_own_functions() -> Result<(), AslError> {
        let input = json!({"j": "{\"a\": [1, 2]}"});
        let vars = Map::new();
        let ctx = json!({});
        let s = scope(&input, &vars, &ctx);
        let f = |e: &str| fill(&json!(format!("{{% {e} %}}")), s, "x");
        assert_eq!(
            f("$partition([1,2,3,4,5], 2)")?,
            json!([[1, 2], [3, 4], [5]])
        );
        assert_eq!(f("$range(0, 10, 4)")?, json!([0, 4, 8]));
        assert_eq!(f("$range(3, 1, -1)")?, json!([3, 2, 1]));
        assert_eq!(
            f("$hash('input data', 'SHA-1')")?,
            json!("aaff4a450a104cd177d28d18d74485e8cae074b7")
        );
        assert_eq!(f("$random(7)")?, f("$random(7)")?);
        assert!(
            f("$random()")?
                .as_f64()
                .is_some_and(|r| (0.0..1.0).contains(&r))
        );
        assert_eq!(f("$length($uuid())")?, json!(36));
        assert_eq!(f("$parse($states.input.j).a[1]")?, json!(2));
        assert!(f("$eval('1')").is_err());
        Ok(())
    }

    #[test]
    fn problems_are_found_before_running() {
        let mut p = Vec::new();
        check(
            &json!({"a": "{% $states.input. %}"}),
            "S.Output",
            &["input"],
            &mut p,
        );
        check(&json!(" {% 1 %}"), "S.Arguments", &["input"], &mut p);
        check(
            &json!("{% $states.result.x %}"),
            "S.Arguments",
            &["input", "context"],
            &mut p,
        );
        check(
            &json!("{% $states.result.x %}"),
            "S.Output",
            &["input", "result"],
            &mut p,
        );
        let all = p.join("\n");
        assert!(
            all.contains("S.Output.a: the JSONata doesn't read"),
            "{all}"
        );
        assert!(all.contains("must start with {%"), "{all}");
        assert!(
            all.contains("S.Arguments: $states.result isn't there"),
            "{all}"
        );
        assert_eq!(p.len(), 3, "{all}");
    }
}
