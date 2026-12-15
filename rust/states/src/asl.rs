//! A state machine as Amazon States Language writes it, read and checked: every state, field, path, template, Retry,
//! Catch and Choice rule, every `Next` named, nothing out of reach, and every Task's `Resource` one this place runs
//! (asked of the caller). Problems are listed all at once, each with where it is.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value};

use crate::choice::Rule;
use crate::path::{Path, var_name_ok};
use crate::template;

/// The longest state name.
pub const MOST_NAME: usize = 80;

/// A path field that may be left out (`$`), set to null (nothing), or set.
#[derive(Clone, Debug, PartialEq)]
pub enum PathField {
    Default,
    Null,
    Path(Path),
}

/// A number of seconds, given or read from the input.
#[derive(Clone, Debug, PartialEq)]
pub enum Secs {
    Fixed(f64),
    Path(Path),
    /// JSONata: `"{% … %}"`.
    Expr(Value),
}

/// A text given or read from the input (a path or an intrinsic function: Fail's `ErrorPath`, `CausePath`).
#[derive(Clone, Debug, PartialEq)]
pub enum TextField {
    Fixed(String),
    Dynamic(String),
    /// JSONata: `"{% … %}"`.
    Expr(Value),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Retrier {
    pub error_equals: Vec<String>,
    pub interval_s: f64,
    pub max_attempts: u64,
    pub backoff_rate: f64,
    pub max_delay_s: Option<f64>,
    pub jitter_full: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Catcher {
    pub error_equals: Vec<String>,
    pub next: String,
    pub result_path: PathField,
    pub assign: Option<Value>,
    /// JSONata: the state's output when caught (`$states.errorOutput` when left out).
    pub output: Option<Value>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ChoiceRule {
    pub rule: Rule,
    pub next: String,
    pub assign: Option<Value>,
    /// JSONata: the Choice's output when this rule is taken.
    pub output: Option<Value>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Wait {
    Seconds(Secs),
    Timestamp(String),
    TimestampPath(Path),
    /// JSONata: `"{% … %}"`.
    TimestampExpr(Value),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    Pass {
        result: Option<Value>,
    },
    Task {
        resource: String,
        timeout: Option<Secs>,
        heartbeat: Option<Secs>,
    },
    Choice {
        choices: Vec<ChoiceRule>,
        default: Option<String>,
    },
    Wait(Wait),
    Succeed,
    Fail {
        error: Option<TextField>,
        cause: Option<TextField>,
    },
    Parallel {
        branches: Vec<Machine>,
    },
    Map {
        /// JSONata's `Items` (a list, or an expression giving one); `$states.input` when left out.
        items: Option<Value>,
        items_path: PathField,
        item_selector: Option<Value>,
        processor: Box<Machine>,
        max_concurrency: Option<Secs>,
        /// `ItemProcessor.ProcessorConfig.Mode` `DISTRIBUTED`: its reader, batches, tolerated failures and writer.
        distributed: Option<Box<crate::distributed::Distributed>>,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct State {
    pub name: String,
    pub kind: Kind,
    /// `QueryLanguage` JSONata (its own or the machine's): `arguments`, `output` and `{% %}` fields, no paths.
    pub jsonata: bool,
    /// JSONata's `Arguments` (Task, Parallel).
    pub arguments: Option<Value>,
    /// JSONata's `Output`.
    pub output: Option<Value>,
    pub next: Option<String>,
    pub end: bool,
    pub input_path: PathField,
    pub output_path: PathField,
    pub parameters: Option<Value>,
    pub result_selector: Option<Value>,
    pub result_path: PathField,
    pub assign: Option<Value>,
    pub retry: Vec<Retrier>,
    pub catch: Vec<Catcher>,
}

impl State {
    pub fn type_name(&self) -> &'static str {
        match self.kind {
            Kind::Pass { .. } => "Pass",
            Kind::Task { .. } => "Task",
            Kind::Choice { .. } => "Choice",
            Kind::Wait(_) => "Wait",
            Kind::Succeed => "Succeed",
            Kind::Fail { .. } => "Fail",
            Kind::Parallel { .. } => "Parallel",
            Kind::Map { .. } => "Map",
        }
    }
}

/// A state machine (or a Parallel branch, or a Map's item processor).
#[derive(Clone, Debug, PartialEq)]
pub struct Machine {
    pub start_at: String,
    pub states: BTreeMap<String, State>,
    pub timeout_s: Option<f64>,
}

impl Machine {
    pub fn state(&self, name: &str) -> Option<&State> {
        self.states.get(name)
    }

    /// Every Task resource, in this machine and its branches and processors.
    pub fn resources(&self) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        for s in self.states.values() {
            match &s.kind {
                Kind::Task { resource, .. } => {
                    out.insert(resource.clone());
                }
                Kind::Parallel { branches } => {
                    branches.iter().for_each(|b| out.extend(b.resources()))
                }
                Kind::Map {
                    processor,
                    distributed,
                    ..
                } => {
                    out.extend(processor.resources());
                    if let Some(d) = distributed {
                        out.extend(d.reader.iter().map(|r| r.resource.clone()));
                        out.extend(d.writer.iter().filter_map(|w| w.resource.clone()));
                    }
                }
                _ => {}
            }
        }
        out
    }
}

/// What a Task's resource check answers: fine, or why this place can't run it.
pub type ResourceCheck<'a> = &'a dyn Fn(&str) -> Result<(), String>;

/// Reads and checks a definition; `resources` says whether each Task's `Resource` can run here.
pub fn parse(def: &Value, resources: ResourceCheck<'_>) -> Result<Machine, Vec<String>> {
    let mut problems = Vec::new();
    let Some(o) = def.as_object() else {
        return Err(vec![
            "a state machine must be a JSON object with StartAt and States".into(),
        ]);
    };
    known(
        o,
        &[
            "Comment",
            "StartAt",
            "States",
            "TimeoutSeconds",
            "Version",
            "QueryLanguage",
        ],
        "the state machine",
        &mut problems,
    );
    if let Some(v) = o.get("Version")
        && v.as_str() != Some("1.0")
    {
        problems.push("Version: only \"1.0\" is known".into());
    }
    let top = language(o, "QueryLanguage", false, &mut problems);
    let m = machine(o, "", resources, top, &mut problems);
    let timeout_s = o.get("TimeoutSeconds").and_then(|v| {
        let n = v.as_f64().filter(|n| *n > 0.0);
        if n.is_none() {
            problems.push("TimeoutSeconds: must be a number of seconds above 0".into());
        }
        n
    });
    match (m, problems.is_empty()) {
        (Some(mut m), true) => {
            m.timeout_s = timeout_s;
            Ok(m)
        }
        _ => Err(problems),
    }
}

/// Whether it's JSONata: its own `QueryLanguage`, else the machine's (`inherited`). A JSONata machine's states can't
/// go back to JSONPath.
fn language(o: &Map<String, Value>, at: &str, inherited: bool, problems: &mut Vec<String>) -> bool {
    match o.get("QueryLanguage").and_then(Value::as_str) {
        None => inherited,
        Some("JSONPath") => {
            if inherited {
                problems.push(format!(
                    "{at}.QueryLanguage: a state can't use JSONPath when the state machine uses JSONata"
                ));
            }
            false
        }
        Some("JSONata") => true,
        Some(other) => {
            problems.push(format!(
                "{at}: '{other}' isn't a query language (JSONPath or JSONata)"
            ));
            inherited
        }
    }
}

/// The `$states` fields an expression may read in a field.
pub(crate) const BEFORE: [&str; 2] = ["input", "context"];
const AFTER: [&str; 3] = ["input", "result", "context"];
const CAUGHT: [&str; 3] = ["input", "errorOutput", "context"];

/// JSONata's `Assign`: an object of variable names, values with expressions in them.
fn jsonata_assign(
    o: &Map<String, Value>,
    at: &str,
    allowed: &[&str],
    problems: &mut Vec<String>,
) -> Option<Value> {
    let v = o.get("Assign")?;
    let Some(m) = v.as_object() else {
        problems.push(format!("{at}.Assign: must be an object of variable names"));
        return None;
    };
    for k in m.keys() {
        if !var_name_ok(k) {
            problems.push(format!(
                "{at}.Assign: '{k}' isn't a variable name (a letter or _, then letters, digits or _)"
            ));
        }
    }
    crate::jsonata::check(v, &format!("{at}.Assign"), allowed, problems);
    Some(v.clone())
}

/// A JSONata field that may hold expressions.
pub(crate) fn jsonata_field(
    o: &Map<String, Value>,
    f: &str,
    at: &str,
    allowed: &[&str],
    problems: &mut Vec<String>,
) -> Option<Value> {
    let v = o.get(f)?;
    crate::jsonata::check(v, &format!("{at}.{f}"), allowed, problems);
    Some(v.clone())
}

/// A JSONata number of seconds: a number, or an expression.
fn jsonata_secs(
    o: &Map<String, Value>,
    f: &str,
    at: &str,
    problems: &mut Vec<String>,
) -> Option<Secs> {
    match o.get(f)? {
        Value::String(t) if crate::jsonata::expr_of(t).is_some() => {
            crate::jsonata::check(&o[f], &format!("{at}.{f}"), &BEFORE, problems);
            Some(Secs::Expr(o[f].clone()))
        }
        v => match v.as_f64().filter(|n| *n >= 0.0 && n.is_finite()) {
            Some(n) => Some(Secs::Fixed(n)),
            None => {
                problems.push(format!(
                    "{at}.{f}: must be a number of seconds, 0 or more, or a {{% %}} expression"
                ));
                None
            }
        },
    }
}

/// A JSONata text: itself, or an expression.
fn jsonata_text(
    o: &Map<String, Value>,
    f: &str,
    at: &str,
    problems: &mut Vec<String>,
) -> Option<TextField> {
    match o.get(f)? {
        Value::String(t) if crate::jsonata::expr_of(t).is_some() => {
            crate::jsonata::check(&o[f], &format!("{at}.{f}"), &BEFORE, problems);
            Some(TextField::Expr(o[f].clone()))
        }
        Value::String(t) => Some(TextField::Fixed(t.clone())),
        _ => {
            problems.push(format!("{at}.{f}: must be a text or a {{% %}} expression"));
            None
        }
    }
}

/// The fields only JSONPath has.
const JSONPATH_ONLY: [&str; 17] = [
    "InputPath",
    "OutputPath",
    "Parameters",
    "ResultSelector",
    "ResultPath",
    "Result",
    "TimeoutSecondsPath",
    "HeartbeatSecondsPath",
    "SecondsPath",
    "TimestampPath",
    "ItemsPath",
    "MaxConcurrencyPath",
    "ErrorPath",
    "CausePath",
    "Iterator",
    "ToleratedFailurePercentagePath",
    "ToleratedFailureCountPath",
];

pub(crate) fn known(o: &Map<String, Value>, fields: &[&str], at: &str, problems: &mut Vec<String>) {
    for k in o.keys() {
        if !fields.contains(&k.as_str()) {
            problems.push(format!("{at}: the field '{k}' isn't allowed here"));
        }
    }
}

fn machine(
    o: &Map<String, Value>,
    at: &str,
    rc: ResourceCheck<'_>,
    jsonata: bool,
    problems: &mut Vec<String>,
) -> Option<Machine> {
    let where_ = |f: &str| {
        if at.is_empty() {
            f.to_string()
        } else {
            format!("{at}.{f}")
        }
    };
    let start_at = match o.get("StartAt").and_then(Value::as_str) {
        Some(s) => s.to_string(),
        None => {
            problems.push(format!(
                "{}: names the first state and is missing",
                where_("StartAt")
            ));
            String::new()
        }
    };
    let Some(states_v) = o.get("States").and_then(Value::as_object) else {
        problems.push(format!(
            "{}: the states, by name, are missing",
            where_("States")
        ));
        return None;
    };
    if states_v.is_empty() {
        problems.push(format!("{}: there are no states", where_("States")));
    }
    let mut states = BTreeMap::new();
    for (name, v) in states_v {
        let here = format!("{}.{name}", where_("States"));
        if name.is_empty() || name.chars().count() > MOST_NAME {
            problems.push(format!(
                "{here}: a state's name must be 1 to {MOST_NAME} characters"
            ));
        }
        if let Some(s) = state(name, v, &here, rc, jsonata, problems) {
            states.insert(name.clone(), s);
        }
    }
    if !start_at.is_empty() && !states_v.contains_key(&start_at) {
        problems.push(format!(
            "{}: there's no state '{start_at}'",
            where_("StartAt")
        ));
    }
    // every Next names a state of this machine; every state can be reached
    let mut edges: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for s in states.values() {
        let mut to: Vec<&str> = s.next.iter().map(String::as_str).collect();
        to.extend(s.catch.iter().map(|c| c.next.as_str()));
        if let Kind::Choice { choices, default } = &s.kind {
            to.extend(choices.iter().map(|c| c.next.as_str()));
            to.extend(default.iter().map(String::as_str));
        }
        for t in &to {
            if !states.contains_key(*t) && states_v.contains_key(*t) {
                continue; // a state that didn't read: already listed
            }
            if !states_v.contains_key(*t) {
                problems.push(format!(
                    "{}.{}: goes to '{t}', which isn't a state here (a branch or Map can only go to its own states)",
                    where_("States"),
                    s.name
                ));
            }
        }
        edges.insert(s.name.as_str(), to);
    }
    if !start_at.is_empty() && problems.is_empty() {
        let mut seen = BTreeSet::new();
        let mut next = vec![start_at.as_str()];
        while let Some(n) = next.pop() {
            if seen.insert(n) {
                next.extend(edges.get(n).into_iter().flatten().copied());
            }
        }
        for name in states.keys() {
            if !seen.contains(name.as_str()) {
                problems.push(format!("{}.{name}: no state leads to it", where_("States")));
            }
        }
        if !states
            .values()
            .any(|s| s.end || matches!(s.kind, Kind::Succeed | Kind::Fail { .. }))
        {
            problems.push(format!(
                "{}: no state ends the machine (End, Succeed or Fail)",
                where_("States")
            ));
        }
    }
    Some(Machine {
        start_at,
        states,
        timeout_s: None,
    })
}

fn path_field(
    o: &Map<String, Value>,
    f: &str,
    at: &str,
    problems: &mut Vec<String>,
    reference: bool,
) -> PathField {
    match o.get(f) {
        None => PathField::Default,
        Some(Value::Null) => PathField::Null,
        Some(Value::String(s)) => match Path::parse(s) {
            Ok(p) if reference && !p.is_reference() => {
                problems.push(format!(
                    "{at}.{f}: '{s}' must be a plain path from $ (names and indexes only)"
                ));
                PathField::Default
            }
            Ok(p) => PathField::Path(p),
            Err(e) => {
                problems.push(format!("{at}.{f}: {e}"));
                PathField::Default
            }
        },
        Some(_) => {
            problems.push(format!("{at}.{f}: must be a path or null"));
            PathField::Default
        }
    }
}

pub(crate) fn secs(
    o: &Map<String, Value>,
    f: &str,
    at: &str,
    problems: &mut Vec<String>,
) -> Option<Secs> {
    let path_f = format!("{f}Path");
    match (o.get(f), o.get(&path_f)) {
        (Some(_), Some(_)) => {
            problems.push(format!("{at}: set {f} or {path_f}, not both"));
            None
        }
        (Some(v), None) => match v.as_f64().filter(|n| *n >= 0.0 && n.is_finite()) {
            Some(n) => Some(Secs::Fixed(n)),
            None => {
                problems.push(format!("{at}.{f}: must be a number of seconds, 0 or more"));
                None
            }
        },
        (None, Some(v)) => match v.as_str().map(Path::parse) {
            Some(Ok(p)) => Some(Secs::Path(p)),
            Some(Err(e)) => {
                problems.push(format!("{at}.{path_f}: {e}"));
                None
            }
            None => {
                problems.push(format!("{at}.{path_f}: must be a path"));
                None
            }
        },
        (None, None) => None,
    }
}

pub(crate) fn template_field(
    o: &Map<String, Value>,
    f: &str,
    at: &str,
    problems: &mut Vec<String>,
) -> Option<Value> {
    let v = o.get(f)?;
    template::check(v, &format!("{at}.{f}"), problems);
    Some(v.clone())
}

fn assign_field(o: &Map<String, Value>, at: &str, problems: &mut Vec<String>) -> Option<Value> {
    let v = o.get("Assign")?;
    let Some(m) = v.as_object() else {
        problems.push(format!("{at}.Assign: must be an object of variable names"));
        return None;
    };
    for k in m.keys() {
        let name = k.strip_suffix(".$").unwrap_or(k);
        if !var_name_ok(name) {
            problems.push(format!(
                "{at}.Assign: '{name}' isn't a variable name (a letter or _, then letters, digits or _)"
            ));
        }
    }
    template::check(v, &format!("{at}.Assign"), problems);
    Some(v.clone())
}

fn errors_list(v: Option<&Value>, at: &str, problems: &mut Vec<String>) -> Vec<String> {
    let list: Vec<String> = v
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    if list.is_empty() {
        problems.push(format!("{at}.ErrorEquals: name at least one error"));
    }
    if list.iter().any(|e| e == crate::error::names::ALL) && list.len() > 1 {
        problems.push(format!("{at}.ErrorEquals: States.ALL must be alone"));
    }
    list
}

fn retriers(v: Option<&Value>, at: &str, problems: &mut Vec<String>) -> Vec<Retrier> {
    let Some(v) = v else { return Vec::new() };
    let Some(a) = v.as_array() else {
        problems.push(format!("{at}.Retry: must be a list"));
        return Vec::new();
    };
    let mut out = Vec::new();
    for (i, r) in a.iter().enumerate() {
        let here = format!("{at}.Retry[{i}]");
        let Some(o) = r.as_object() else {
            problems.push(format!("{here}: must be an object"));
            continue;
        };
        known(
            o,
            &[
                "ErrorEquals",
                "IntervalSeconds",
                "MaxAttempts",
                "BackoffRate",
                "MaxDelaySeconds",
                "JitterStrategy",
                "Comment",
            ],
            &here,
            problems,
        );
        let num = |f: &str, def: f64, ok: &dyn Fn(f64) -> bool, problems: &mut Vec<String>| match o
            .get(f)
        {
            None => def,
            Some(v) => match v.as_f64().filter(|n| ok(*n)) {
                Some(n) => n,
                None => {
                    problems.push(format!("{here}.{f}: out of range"));
                    def
                }
            },
        };
        let interval_s = num(
            "IntervalSeconds",
            1.0,
            &|n| (1.0..=99_999_999.0).contains(&n),
            problems,
        );
        let max_attempts = num(
            "MaxAttempts",
            3.0,
            &|n| (0.0..=99_999_999.0).contains(&n) && n.fract() == 0.0,
            problems,
        );
        let backoff_rate = num("BackoffRate", 2.0, &|n| n >= 1.0, problems);
        let max_delay_s = o.get("MaxDelaySeconds").map(|_| {
            num(
                "MaxDelaySeconds",
                31_622_400.0,
                &|n| n > 0.0 && n < 31_622_401.0,
                problems,
            )
        });
        let jitter_full = match o.get("JitterStrategy").and_then(Value::as_str) {
            None | Some("NONE") => false,
            Some("FULL") => true,
            Some(other) => {
                problems.push(format!("{here}.JitterStrategy: '{other}' (FULL or NONE)"));
                false
            }
        };
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "checked: a whole number 0..=99,999,999"
        )]
        let max_attempts = max_attempts as u64;
        out.push(Retrier {
            error_equals: errors_list(o.get("ErrorEquals"), &here, problems),
            interval_s,
            max_attempts,
            backoff_rate,
            max_delay_s,
            jitter_full,
        });
    }
    last_all(
        out.iter().map(|r| &r.error_equals),
        &format!("{at}.Retry"),
        problems,
    );
    out
}

fn last_all<'a>(
    lists: impl Iterator<Item = &'a Vec<String>>,
    at: &str,
    problems: &mut Vec<String>,
) {
    let lists: Vec<_> = lists.collect();
    let n = lists.len();
    for (i, l) in lists.iter().enumerate() {
        if i + 1 < n && l.iter().any(|e| e == crate::error::names::ALL) {
            problems.push(format!("{at}[{i}]: States.ALL must come last"));
        }
    }
}

fn catchers(
    v: Option<&Value>,
    at: &str,
    jsonata: bool,
    problems: &mut Vec<String>,
) -> Vec<Catcher> {
    let Some(v) = v else { return Vec::new() };
    let Some(a) = v.as_array() else {
        problems.push(format!("{at}.Catch: must be a list"));
        return Vec::new();
    };
    let mut out = Vec::new();
    for (i, c) in a.iter().enumerate() {
        let here = format!("{at}.Catch[{i}]");
        let Some(o) = c.as_object() else {
            problems.push(format!("{here}: must be an object"));
            continue;
        };
        let fields: &[&str] = if jsonata {
            &["ErrorEquals", "Next", "Output", "Assign", "Comment"]
        } else {
            &["ErrorEquals", "Next", "ResultPath", "Assign", "Comment"]
        };
        known(o, fields, &here, problems);
        let next = o
            .get("Next")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| {
                problems.push(format!("{here}.Next: name the state to go to"));
                String::new()
            });
        let (result_path, assign, output) = if jsonata {
            (
                PathField::Default,
                jsonata_assign(o, &here, &CAUGHT, problems),
                jsonata_field(o, "Output", &here, &CAUGHT, problems),
            )
        } else {
            (
                path_field(o, "ResultPath", &here, problems, true),
                assign_field(o, &here, problems),
                None,
            )
        };
        out.push(Catcher {
            error_equals: errors_list(o.get("ErrorEquals"), &here, problems),
            next,
            result_path,
            assign,
            output,
        });
    }
    last_all(
        out.iter().map(|c| &c.error_equals),
        &format!("{at}.Catch"),
        problems,
    );
    out
}

fn text_field(
    o: &Map<String, Value>,
    f: &str,
    at: &str,
    problems: &mut Vec<String>,
) -> Option<TextField> {
    let path_f = format!("{f}Path");
    match (o.get(f), o.get(&path_f)) {
        (Some(_), Some(_)) => {
            problems.push(format!("{at}: set {f} or {path_f}, not both"));
            None
        }
        (Some(Value::String(s)), None) => Some(TextField::Fixed(s.clone())),
        (Some(_), None) => {
            problems.push(format!("{at}.{f}: must be a text"));
            None
        }
        (None, Some(Value::String(s))) => {
            let mut p = Vec::new();
            template::check(
                &serde_json::json!({"x.$": s}),
                &format!("{at}.{path_f}"),
                &mut p,
            );
            problems.extend(p);
            Some(TextField::Dynamic(s.clone()))
        }
        (None, Some(_)) => {
            problems.push(format!(
                "{at}.{path_f}: must be a path or an intrinsic function"
            ));
            None
        }
        (None, None) => None,
    }
}

fn sub_machine(
    v: Option<&Value>,
    at: &str,
    rc: ResourceCheck<'_>,
    jsonata: bool,
    problems: &mut Vec<String>,
) -> Option<Machine> {
    let Some(o) = v.and_then(Value::as_object) else {
        problems.push(format!("{at}: must be an object with StartAt and States"));
        return None;
    };
    known(
        o,
        &["Comment", "StartAt", "States", "ProcessorConfig"],
        at,
        problems,
    );
    if let Some(pc) = o.get("ProcessorConfig") {
        if let Some(pc) = pc.as_object() {
            known(
                pc,
                &["Mode", "ExecutionType"],
                &format!("{at}.ProcessorConfig"),
                problems,
            );
        }
        match pc.get("Mode").and_then(Value::as_str) {
            None | Some("INLINE") => {
                if pc.get("ExecutionType").is_some() {
                    problems.push(format!(
                        "{at}.ProcessorConfig.ExecutionType: only with Mode DISTRIBUTED"
                    ));
                }
            }
            Some("DISTRIBUTED") => match pc.get("ExecutionType").and_then(Value::as_str) {
                None | Some("STANDARD" | "EXPRESS") => {}
                Some(other) => problems.push(format!(
                    "{at}.ProcessorConfig.ExecutionType: '{other}' (STANDARD or EXPRESS)"
                )),
            },
            Some(other) => problems.push(format!(
                "{at}.ProcessorConfig.Mode: '{other}' (INLINE or DISTRIBUTED)"
            )),
        }
    }
    machine(o, at, rc, jsonata, problems)
}

const COMMON: [&str; 5] = [
    "Type",
    "Comment",
    "QueryLanguage",
    "InputPath",
    "OutputPath",
];

fn state(
    name: &str,
    v: &Value,
    at: &str,
    rc: ResourceCheck<'_>,
    top: bool,
    problems: &mut Vec<String>,
) -> Option<State> {
    let Some(o) = v.as_object() else {
        problems.push(format!("{at}: must be an object"));
        return None;
    };
    if language(o, at, top, problems) {
        return jsonata_state(name, o, at, rc, top, problems);
    }
    let ty = o.get("Type").and_then(Value::as_str).unwrap_or_default();
    let mut allowed: Vec<&str> = COMMON.to_vec();
    let flow = ["Next", "End"];
    let data = ["Parameters", "ResultSelector", "ResultPath", "Assign"];
    let errs = ["Retry", "Catch"];
    let kind = match ty {
        "Pass" => {
            allowed.extend(flow);
            allowed.extend(["Result", "ResultPath", "Parameters", "Assign"]);
            Kind::Pass {
                result: o.get("Result").cloned(),
            }
        }
        "Task" => {
            allowed.extend(flow);
            allowed.extend(data);
            allowed.extend(errs);
            allowed.extend([
                "Resource",
                "TimeoutSeconds",
                "TimeoutSecondsPath",
                "HeartbeatSeconds",
                "HeartbeatSecondsPath",
                "Credentials",
            ]);
            let resource = o
                .get("Resource")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            if resource.is_empty() {
                problems.push(format!("{at}.Resource: name what the Task runs (fusion:step:<kind>, fusion:flow:<id>, ...)"));
            } else if let Err(e) = rc(&resource) {
                problems.push(format!("{at}.Resource: {e}"));
            }
            let timeout = secs(o, "TimeoutSeconds", at, problems);
            let heartbeat = secs(o, "HeartbeatSeconds", at, problems);
            Kind::Task {
                resource,
                timeout,
                heartbeat,
            }
        }
        "Choice" => {
            allowed.extend(["Choices", "Default", "Assign"]);
            let mut choices = Vec::new();
            match o.get("Choices").and_then(Value::as_array) {
                Some(a) if !a.is_empty() => {
                    for (i, c) in a.iter().enumerate() {
                        let here = format!("{at}.Choices[{i}]");
                        match Rule::parse(c, &here, true) {
                            Ok(rule) => {
                                let next = c
                                    .get("Next")
                                    .and_then(Value::as_str)
                                    .unwrap_or_default()
                                    .to_string();
                                let assign =
                                    c.as_object().and_then(|m| assign_field(m, &here, problems));
                                choices.push(ChoiceRule {
                                    rule,
                                    next,
                                    assign,
                                    output: None,
                                });
                            }
                            Err(es) => problems.extend(es),
                        }
                    }
                }
                _ => problems.push(format!("{at}.Choices: list at least one rule")),
            }
            let default = o.get("Default").and_then(Value::as_str).map(str::to_string);
            Kind::Choice { choices, default }
        }
        "Wait" => {
            allowed.extend(flow);
            allowed.extend([
                "Seconds",
                "SecondsPath",
                "Timestamp",
                "TimestampPath",
                "Assign",
            ]);
            let set: Vec<&str> = ["Seconds", "SecondsPath", "Timestamp", "TimestampPath"]
                .into_iter()
                .filter(|f| o.contains_key(*f))
                .collect();
            if set.len() != 1 {
                problems.push(format!(
                    "{at}: set exactly one of Seconds, SecondsPath, Timestamp, TimestampPath"
                ));
            }
            match set.first().copied() {
                Some("Timestamp") => {
                    let t = o
                        .get("Timestamp")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string();
                    if crate::choice::timestamp(&t).is_none() {
                        problems.push(format!(
                            "{at}.Timestamp: '{t}' isn't an RFC 3339 time like 2026-12-14T10:00:00Z"
                        ));
                    }
                    Kind::Wait(Wait::Timestamp(t))
                }
                Some("TimestampPath") => match o
                    .get("TimestampPath")
                    .and_then(Value::as_str)
                    .map(Path::parse)
                {
                    Some(Ok(p)) => Kind::Wait(Wait::TimestampPath(p)),
                    other => {
                        problems.push(format!(
                            "{at}.TimestampPath: {}",
                            other
                                .and_then(Result::err)
                                .unwrap_or("must be a path".into())
                        ));
                        Kind::Wait(Wait::Seconds(Secs::Fixed(0.0)))
                    }
                },
                _ => Kind::Wait(Wait::Seconds(
                    secs(o, "Seconds", at, problems).unwrap_or(Secs::Fixed(0.0)),
                )),
            }
        }
        "Succeed" => Kind::Succeed,
        "Fail" => {
            allowed.retain(|f| *f == "Type" || *f == "Comment" || *f == "QueryLanguage");
            allowed.extend(["Error", "ErrorPath", "Cause", "CausePath"]);
            Kind::Fail {
                error: text_field(o, "Error", at, problems),
                cause: text_field(o, "Cause", at, problems),
            }
        }
        "Parallel" => {
            allowed.extend(flow);
            allowed.extend(data);
            allowed.extend(errs);
            allowed.push("Branches");
            let mut branches = Vec::new();
            match o.get("Branches").and_then(Value::as_array) {
                Some(a) if !a.is_empty() => {
                    for (i, b) in a.iter().enumerate() {
                        if let Some(m) =
                            sub_machine(Some(b), &format!("{at}.Branches[{i}]"), rc, top, problems)
                        {
                            branches.push(m);
                        }
                    }
                }
                _ => problems.push(format!("{at}.Branches: list at least one branch")),
            }
            Kind::Parallel { branches }
        }
        "Map" => {
            allowed.extend(flow);
            allowed.extend(data);
            allowed.extend(errs);
            allowed.extend([
                "ItemsPath",
                "ItemSelector",
                "ItemProcessor",
                "Iterator",
                "MaxConcurrency",
                "MaxConcurrencyPath",
            ]);
            allowed.extend(crate::distributed::FIELDS_JSONPATH);
            let distributed =
                crate::distributed::parse(o, at, rc, false, crate::distributed::mode(o), problems);
            let proc_v = match (o.get("ItemProcessor"), o.get("Iterator")) {
                (Some(p), None) | (None, Some(p)) => Some(p),
                (Some(_), Some(_)) => {
                    problems.push(format!("{at}: set ItemProcessor or Iterator, not both"));
                    None
                }
                (None, None) => {
                    problems.push(format!(
                        "{at}.ItemProcessor: the states each item runs through are missing"
                    ));
                    None
                }
            };
            let processor = sub_machine(proc_v, &format!("{at}.ItemProcessor"), rc, top, problems);
            let item_selector = match (o.get("ItemSelector"), o.get("Parameters")) {
                (Some(_), Some(_)) => {
                    problems.push(format!("{at}: set ItemSelector or Parameters, not both"));
                    None
                }
                (Some(_), None) => template_field(o, "ItemSelector", at, problems),
                (None, Some(_)) => template_field(o, "Parameters", at, problems),
                (None, None) => None,
            };
            let max_concurrency = secs(o, "MaxConcurrency", at, problems);
            let processor = Box::new(processor.unwrap_or(Machine {
                start_at: String::new(),
                states: BTreeMap::new(),
                timeout_s: None,
            }));
            Kind::Map {
                items: None,
                items_path: path_field(o, "ItemsPath", at, problems, false),
                item_selector,
                processor,
                max_concurrency,
                distributed,
            }
        }
        "" => {
            problems.push(format!(
                "{at}.Type: missing (Pass, Task, Choice, Wait, Succeed, Fail, Parallel or Map)"
            ));
            return None;
        }
        other => {
            problems.push(format!("{at}.Type: '{other}' isn't a state type (Pass, Task, Choice, Wait, Succeed, Fail, Parallel or Map)"));
            return None;
        }
    };
    known(o, &allowed, at, problems);
    let next = o.get("Next").and_then(Value::as_str).map(str::to_string);
    let end = o.get("End") == Some(&Value::Bool(true));
    match ty {
        "Choice" | "Succeed" | "Fail" => {}
        _ => {
            if next.is_some() == end {
                problems.push(format!(
                    "{at}: set Next (the state after) or End: true, one of them"
                ));
            }
        }
    }
    let parameters = if ty == "Map" {
        None
    } else {
        template_field(o, "Parameters", at, problems)
    };
    Some(State {
        name: name.to_string(),
        kind,
        jsonata: false,
        arguments: None,
        output: None,
        next,
        end,
        input_path: path_field(o, "InputPath", at, problems, false),
        output_path: path_field(o, "OutputPath", at, problems, false),
        parameters,
        result_selector: template_field(o, "ResultSelector", at, problems),
        result_path: path_field(o, "ResultPath", at, problems, true),
        assign: assign_field(o, at, problems),
        retry: retriers(o.get("Retry"), at, problems),
        catch: catchers(o.get("Catch"), at, false, problems),
    })
}

/// A state in JSONata: `Arguments` and `Output` in place of the five path fields, `{% %}` in place of `…Path`.
fn jsonata_state(
    name: &str,
    o: &Map<String, Value>,
    at: &str,
    rc: ResourceCheck<'_>,
    top: bool,
    problems: &mut Vec<String>,
) -> Option<State> {
    for f in JSONPATH_ONLY {
        if o.contains_key(f) {
            problems.push(format!(
                "{at}.{f}: JSONPath's; with JSONata use Arguments, Output, Assign and {{% %}} expressions"
            ));
        }
    }
    let ty = o.get("Type").and_then(Value::as_str).unwrap_or_default();
    let mut allowed: Vec<&str> = vec!["Type", "Comment", "QueryLanguage", "Output", "Assign"];
    allowed.extend(JSONPATH_ONLY);
    let flow = ["Next", "End"];
    let errs = ["Retry", "Catch"];
    // what Output and Assign may read: the result too, on states that do work
    let mut after: &[&str] = &BEFORE;
    let mut arguments = None;
    let kind = match ty {
        "Pass" => {
            allowed.extend(flow);
            Kind::Pass { result: None }
        }
        "Task" => {
            allowed.extend(flow);
            allowed.extend(errs);
            allowed.extend([
                "Resource",
                "Arguments",
                "TimeoutSeconds",
                "HeartbeatSeconds",
                "Credentials",
            ]);
            after = &AFTER;
            let resource = o
                .get("Resource")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            if resource.is_empty() {
                problems.push(format!("{at}.Resource: name what the Task runs (fusion:step:<kind>, fusion:flow:<id>, ...)"));
            } else if let Err(e) = rc(&resource) {
                problems.push(format!("{at}.Resource: {e}"));
            }
            arguments = jsonata_field(o, "Arguments", at, &BEFORE, problems);
            Kind::Task {
                resource,
                timeout: jsonata_secs(o, "TimeoutSeconds", at, problems),
                heartbeat: jsonata_secs(o, "HeartbeatSeconds", at, problems),
            }
        }
        "Choice" => {
            allowed.extend(["Choices", "Default"]);
            let mut choices = Vec::new();
            match o.get("Choices").and_then(Value::as_array) {
                Some(a) if !a.is_empty() => {
                    for (i, c) in a.iter().enumerate() {
                        let here = format!("{at}.Choices[{i}]");
                        let Some(co) = c.as_object() else {
                            problems.push(format!("{here}: must be an object"));
                            continue;
                        };
                        known(
                            co,
                            &["Condition", "Next", "Assign", "Output", "Comment"],
                            &here,
                            problems,
                        );
                        let condition = match co.get("Condition") {
                            Some(v @ (Value::Bool(_) | Value::String(_))) => {
                                crate::jsonata::check(
                                    v,
                                    &format!("{here}.Condition"),
                                    &BEFORE,
                                    problems,
                                );
                                v.clone()
                            }
                            _ => {
                                problems.push(format!(
                                    "{here}.Condition: give a {{% %}} expression that gives true or false"
                                ));
                                Value::Bool(false)
                            }
                        };
                        let next = co
                            .get("Next")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string();
                        if next.is_empty() {
                            problems.push(format!("{here}.Next: name the state to go to"));
                        }
                        choices.push(ChoiceRule {
                            rule: Rule::Condition(condition),
                            next,
                            assign: jsonata_assign(co, &here, &BEFORE, problems),
                            output: jsonata_field(co, "Output", &here, &BEFORE, problems),
                        });
                    }
                }
                _ => problems.push(format!("{at}.Choices: list at least one rule")),
            }
            let default = o.get("Default").and_then(Value::as_str).map(str::to_string);
            Kind::Choice { choices, default }
        }
        "Wait" => {
            allowed.extend(flow);
            allowed.extend(["Seconds", "Timestamp"]);
            match (o.get("Seconds"), o.get("Timestamp")) {
                (Some(_), None) => Kind::Wait(Wait::Seconds(
                    jsonata_secs(o, "Seconds", at, problems).unwrap_or(Secs::Fixed(0.0)),
                )),
                (None, Some(Value::String(t))) if crate::jsonata::expr_of(t).is_some() => {
                    crate::jsonata::check(
                        &o["Timestamp"],
                        &format!("{at}.Timestamp"),
                        &BEFORE,
                        problems,
                    );
                    Kind::Wait(Wait::TimestampExpr(o["Timestamp"].clone()))
                }
                (None, Some(Value::String(t))) => {
                    if crate::choice::timestamp(t).is_none() {
                        problems.push(format!(
                            "{at}.Timestamp: '{t}' isn't an RFC 3339 time like 2026-12-14T10:00:00Z"
                        ));
                    }
                    Kind::Wait(Wait::Timestamp(t.clone()))
                }
                _ => {
                    problems.push(format!("{at}: set exactly one of Seconds or Timestamp"));
                    Kind::Wait(Wait::Seconds(Secs::Fixed(0.0)))
                }
            }
        }
        "Succeed" => Kind::Succeed,
        "Fail" => {
            allowed.retain(|f| !matches!(*f, "Output" | "Assign"));
            allowed.extend(["Error", "Cause"]);
            Kind::Fail {
                error: jsonata_text(o, "Error", at, problems),
                cause: jsonata_text(o, "Cause", at, problems),
            }
        }
        "Parallel" => {
            allowed.extend(flow);
            allowed.extend(errs);
            allowed.extend(["Branches", "Arguments"]);
            after = &AFTER;
            arguments = jsonata_field(o, "Arguments", at, &BEFORE, problems);
            let mut branches = Vec::new();
            match o.get("Branches").and_then(Value::as_array) {
                Some(a) if !a.is_empty() => {
                    for (i, b) in a.iter().enumerate() {
                        if let Some(m) =
                            sub_machine(Some(b), &format!("{at}.Branches[{i}]"), rc, top, problems)
                        {
                            branches.push(m);
                        }
                    }
                }
                _ => problems.push(format!("{at}.Branches: list at least one branch")),
            }
            Kind::Parallel { branches }
        }
        "Map" => {
            allowed.extend(flow);
            allowed.extend(errs);
            allowed.extend(["Items", "ItemSelector", "ItemProcessor", "MaxConcurrency"]);
            after = &AFTER;
            allowed.extend(crate::distributed::FIELDS_JSONATA);
            let distributed =
                crate::distributed::parse(o, at, rc, true, crate::distributed::mode(o), problems);
            let processor = match o.get("ItemProcessor") {
                Some(p) => sub_machine(Some(p), &format!("{at}.ItemProcessor"), rc, top, problems),
                None => {
                    problems.push(format!(
                        "{at}.ItemProcessor: the states each item runs through are missing"
                    ));
                    None
                }
            };
            let items = match o.get("Items") {
                None => None,
                Some(v @ Value::Array(_)) => {
                    crate::jsonata::check(v, &format!("{at}.Items"), &BEFORE, problems);
                    Some(v.clone())
                }
                Some(v @ Value::String(t)) if crate::jsonata::expr_of(t).is_some() => {
                    crate::jsonata::check(v, &format!("{at}.Items"), &BEFORE, problems);
                    Some(v.clone())
                }
                Some(_) => {
                    problems.push(format!(
                        "{at}.Items: a list, or a {{% %}} expression that gives one"
                    ));
                    None
                }
            };
            // ItemSelector sees $states.context.Map.Item
            let item_selector = jsonata_field(o, "ItemSelector", at, &BEFORE, problems);
            Kind::Map {
                items,
                items_path: PathField::Default,
                item_selector,
                processor: Box::new(processor.unwrap_or(Machine {
                    start_at: String::new(),
                    states: BTreeMap::new(),
                    timeout_s: None,
                })),
                max_concurrency: jsonata_secs(o, "MaxConcurrency", at, problems),
                distributed,
            }
        }
        "" => {
            problems.push(format!(
                "{at}.Type: missing (Pass, Task, Choice, Wait, Succeed, Fail, Parallel or Map)"
            ));
            return None;
        }
        other => {
            problems.push(format!("{at}.Type: '{other}' isn't a state type (Pass, Task, Choice, Wait, Succeed, Fail, Parallel or Map)"));
            return None;
        }
    };
    known(o, &allowed, at, problems);
    let next = o.get("Next").and_then(Value::as_str).map(str::to_string);
    let end = o.get("End") == Some(&Value::Bool(true));
    if !matches!(ty, "Choice" | "Succeed" | "Fail") && next.is_some() == end {
        problems.push(format!(
            "{at}: set Next (the state after) or End: true, one of them"
        ));
    }
    let errs_ok = matches!(ty, "Task" | "Parallel" | "Map");
    Some(State {
        name: name.to_string(),
        kind,
        jsonata: true,
        arguments,
        output: jsonata_field(o, "Output", at, after, problems),
        next,
        end,
        input_path: PathField::Default,
        output_path: PathField::Default,
        parameters: None,
        result_selector: None,
        result_path: PathField::Default,
        assign: jsonata_assign(o, at, after, problems),
        retry: if errs_ok {
            retriers(o.get("Retry"), at, problems)
        } else {
            Vec::new()
        },
        catch: if errs_ok {
            catchers(o.get("Catch"), at, true, problems)
        } else {
            Vec::new()
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn any(_: &str) -> Result<(), String> {
        Ok(())
    }

    #[test]
    fn a_good_machine_reads() -> Result<(), Vec<String>> {
        let m = parse(
            &json!({"StartAt": "A", "States": {
                "A": {"Type": "Task", "Resource": "fusion:step:x", "Next": "B",
                      "Retry": [{"ErrorEquals": ["States.ALL"], "MaxAttempts": 2}],
                      "Catch": [{"ErrorEquals": ["States.ALL"], "Next": "F", "ResultPath": "$.err"}]},
                "B": {"Type": "Choice", "Choices": [{"Variable": "$.n", "NumericGreaterThan": 1, "Next": "C"}], "Default": "A"},
                "C": {"Type": "Map", "ItemsPath": "$.items", "ItemProcessor": {"StartAt": "P", "States": {"P": {"Type": "Pass", "End": true}}}, "End": true},
                "F": {"Type": "Fail", "Error": "Oops", "Cause": "bad"}}}),
            &any,
        )?;
        assert_eq!(m.start_at, "A");
        assert_eq!(m.states.len(), 4);
        assert_eq!(
            m.resources().into_iter().collect::<Vec<_>>(),
            vec!["fusion:step:x".to_string()]
        );
        Ok(())
    }

    #[test]
    fn problems_are_all_named() {
        let no_x = |r: &str| {
            if r == "x" {
                Err("there's no x here".to_string())
            } else {
                Ok(())
            }
        };
        let e = parse(
            &json!({"StartAt": "Nope", "QueryLanguage": "YAML", "States": {
                "A": {"Type": "Task", "Resource": "x", "Next": "Gone", "Bogus": 1},
                "B": {"Type": "Pass"},
                "C": {"Type": "Wait", "Seconds": 1, "Timestamp": "2026-01-01T00:00:00Z", "End": true},
                "D": {"Type": "Pass", "End": true, "ResultPath": "$.a[*]", "Parameters": {"x.$": "nope"}},
                "E": {"Type": "Map", "ItemReader": {}, "End": true, "ItemProcessor": {"StartAt": "Q", "States": {"Q": {"Type": "Pass", "Next": "A"}}}},
                "F": {"Type": "Task", "Resource": "y", "End": true, "Retry": [{"ErrorEquals": ["States.ALL"]}, {"ErrorEquals": ["X"]}]}}}),
            &no_x,
        )
        .err()
        .unwrap_or_default();
        let all = e.join("\n");
        for want in [
            "'YAML' isn't a query language",
            "StartAt: there's no state 'Nope'",
            "there's no x here",
            "'Bogus' isn't allowed",
            "goes to 'Gone'",
            "States.B: set Next",
            "exactly one of Seconds",
            "ResultPath: '$.a[*]'",
            "Parameters.x.$",
            "only a Distributed Map takes it",
            "goes to 'A'",
            "States.ALL must come last",
        ] {
            assert!(all.contains(want), "missing '{want}' in:\n{all}");
        }
        assert!(parse(&json!([]), &any).is_err());
    }

    #[test]
    fn unreachable_states_are_refused() {
        let e = parse(
            &json!({"StartAt": "A", "States": {"A": {"Type": "Succeed"}, "B": {"Type": "Succeed"}}}),
            &any,
        )
        .err()
        .unwrap_or_default();
        assert_eq!(e, vec!["States.B: no state leads to it".to_string()]);
    }
}
