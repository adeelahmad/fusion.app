//! Flow control (ADR-079): how many of a flow's steps run at once per key, how fast resources start it, which of a
//! burst start it at all, which go first, and events that stop it; plus the events themselves, which runs, waits and
//! cancels listen for.
//!
//! The settings sit at a flow's top level, in the shape a workflow engine's users know (Inngest's names, snake case):
//!
//! ```json
//! {"concurrency": [{"limit": 2, "key": "collection"}],
//!  "throttle": {"limit": 10, "period": "1m", "burst": 2, "key": "folder"},
//!  "rate_limit": {"limit": 1, "period": "1h", "key": "resource"},
//!  "debounce": {"period": "30s", "key": "folder", "timeout": "10m"},
//!  "priority": {"run": [{"when": {"op": "kind", "any": ["audio"]}, "add": 300}]},
//!  "cancel_on": [{"event": "tag.added", "match": "resource", "if": {"path": "/tag", "cmp": "eq", "value": "skip"}}],
//!  "retries": 3}
//! ```
//!
//! A flow's "run" in Inngest's sense is one resource going through it: throttle, rate limit and debounce look at
//! resources starting the flow (their first step), concurrency at steps running, priority at which ready step goes
//! first, `cancel_on` at a resource's unfinished steps.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::predicate::{OutputTest, Predicate, ResourceView, Router};

/// Seconds in `30s`, `5m`, `1h`, `2d`, `1w` (or a plain number of seconds).
pub fn parse_duration(s: &str) -> Result<f64, String> {
    let bad =
        || format!("`{s}` isn't a time: write a number and s, m, h, d or w (30s, 5m, 1h, 2d)");
    let t = s.trim();
    if let Ok(n) = t.parse::<f64>() {
        return (n.is_finite() && n >= 0.0).then_some(n).ok_or_else(bad);
    }
    let at = t
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .ok_or_else(bad)?;
    let (n, unit) = t.split_at(at);
    let n: f64 = n.parse().map_err(|_| bad())?;
    let mult = match unit.trim() {
        "ms" => 0.001,
        "s" | "sec" | "secs" => 1.0,
        "m" | "min" | "mins" => 60.0,
        "h" | "hour" | "hours" => 3600.0,
        "d" | "day" | "days" => 86_400.0,
        "w" | "week" | "weeks" => 604_800.0,
        _ => return Err(bad()),
    };
    if !n.is_finite() || n < 0.0 {
        return Err(bad());
    }
    Ok(n * mult)
}

/// A time as written: `"30s"` or a number of seconds.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Period {
    Secs(f64),
    Text(String),
}

impl Period {
    pub fn secs(&self) -> Result<f64, String> {
        match self {
            Period::Secs(n) if n.is_finite() && *n >= 0.0 => Ok(*n),
            Period::Secs(n) => Err(format!("`{n}` isn't a time")),
            Period::Text(t) => parse_duration(t),
        }
    }

    /// The seconds, 0 for one that doesn't read (validation says so first).
    pub fn secs_or_zero(&self) -> f64 {
        self.secs().unwrap_or(0.0)
    }
}

/// What a key groups resources by, written as a string:
/// - none (or `""`): one group for the whole flow;
/// - `resource`: each resource on its own;
/// - `kind`, `ext`, `mime`, `origin`: that field of the resource;
/// - `folder`: the folder its file is in;
/// - `collection`: its first collection (`none` when it's in none);
/// - `fact:<name>`: the value of one of its facts (`fact:speaker`, `fact:language`);
/// - `parent`: the resource it was found in (an email's attachments together).
pub fn key_check(key: &str) -> Result<(), String> {
    let k = key.trim();
    if k.is_empty()
        || matches!(
            k,
            "resource" | "kind" | "ext" | "mime" | "origin" | "folder" | "collection" | "parent"
        )
    {
        return Ok(());
    }
    if let Some(name) = k.strip_prefix("fact:")
        && !name.trim().is_empty()
    {
        return Ok(());
    }
    Err(format!(
        "`{key}` isn't a key: resource, kind, ext, mime, origin, folder, collection, parent or fact:<name>"
    ))
}

/// The group a resource falls in under `key` (see [`key_check`]).
pub fn key_of(key: Option<&str>, v: &ResourceView) -> String {
    let k = key.map(str::trim).unwrap_or("");
    let s = |o: &Option<String>| o.clone().unwrap_or_default();
    match k {
        "" => String::new(),
        "resource" => v.id.to_string(),
        "kind" => v.kind.clone(),
        "ext" => s(&v.ext),
        "mime" => s(&v.mime),
        "origin" => v.origin.clone(),
        "parent" => v.parent_id.map(|p| p.to_string()).unwrap_or_default(),
        "collection" => v
            .collections
            .first()
            .map_or_else(|| "none".to_string(), ToString::to_string),
        "folder" => v
            .path
            .as_deref()
            .and_then(|p| std::path::Path::new(p).parent())
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default(),
        _ => match k.strip_prefix("fact:") {
            Some(name) => v
                .facts
                .get(name.trim())
                .map(|f| match &f.value {
                    Value::String(s) => s.clone(),
                    other => other.to_string(),
                })
                .unwrap_or_default(),
            None => String::new(),
        },
    }
}

/// Where a concurrency limit counts: this flow's steps only, or every flow's with the same key.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LimitScope {
    #[default]
    Flow,
    All,
}

/// At most `limit` steps of this flow running at once for each key (Inngest's concurrency with a key): one busy
/// folder can't hold every place, so the others get their share.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Concurrency {
    pub limit: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    #[serde(default, skip_serializing_if = "is_flow_scope")]
    pub scope: LimitScope,
}

fn is_flow_scope(s: &LimitScope) -> bool {
    *s == LimitScope::Flow
}

/// At most `limit` resources start the flow per `period` for each key (plus `burst` at once); the rest wait their
/// turn, none is dropped.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Throttle {
    pub limit: usize,
    pub period: Period,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub burst: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

/// At most `limit` resources start the flow per `period` for each key; the rest are skipped (not run).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RateLimit {
    pub limit: usize,
    pub period: Period,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
}

/// Wait until a key has been quiet for `period`, then run only the last resource that came for it (the earlier ones
/// are skipped); `timeout` runs it anyway that long after the first.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Debounce {
    pub period: Period,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout: Option<Period>,
}

/// One priority rule: resources it holds for go `add` seconds ahead of the rest (or behind, below 0).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PriorityRule {
    pub when: Predicate,
    pub add: i64,
}

/// Which ready steps go first within the flow's runs (Inngest's `priority.run`, as rules instead of an expression):
/// the first rule that holds counts, from -600 to 600 seconds.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Priority {
    #[serde(default)]
    pub run: Vec<PriorityRule>,
}

/// The most a priority rule moves a step, in seconds either way.
pub const PRIORITY_MAX_S: i64 = 600;

impl Priority {
    /// The seconds the first rule holding for `v` adds (0 when none holds).
    pub fn of(&self, v: &ResourceView) -> i64 {
        self.run
            .iter()
            .find(|r| Router::matches(&r.when, v, None))
            .map_or(0, |r| r.add.clamp(-PRIORITY_MAX_S, PRIORITY_MAX_S))
    }
}

/// Which events a wait or a cancel listens for: by name, for which resource, and a test on the event's data.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EventMatch {
    /// The event's name: `tag.added`, `resource.added`, `media.transcribed`, or any name sent to `POST /api/events`.
    pub event: String,
    /// `resource` (the default): the event is about this resource; `any`: any event of the name.
    #[serde(default, rename = "match", skip_serializing_if = "Option::is_none")]
    pub on: Option<String>,
    /// A test on the event (its `data`, as an output test reads a value: `{"path": "/tag", "cmp": "eq", ...}`).
    #[serde(default, rename = "if", skip_serializing_if = "Option::is_none")]
    pub test: Option<OutputTest>,
}

impl EventMatch {
    pub fn check(&self) -> Vec<String> {
        let mut out = Vec::new();
        if !event_name_ok(&self.event) {
            out.push(format!(
                "`{}` isn't an event name (letters, digits, '.', '_', '-', ':' and '/')",
                self.event
            ));
        }
        if let Some(on) = &self.on
            && !matches!(on.as_str(), "resource" | "any")
        {
            out.push(format!("`match` is resource or any, not `{on}`"));
        }
        out
    }

    /// Whether `ev` is one of these for a step on `resource`.
    pub fn matches(&self, ev: &Event, resource: i64) -> bool {
        if ev.name != self.event {
            return false;
        }
        let on_resource = self.on.as_deref().unwrap_or("resource") == "resource";
        if on_resource && !ev.resources.contains(&resource) {
            return false;
        }
        match &self.test {
            None => true,
            Some(t) => t.holds(&ev.data),
        }
    }
}

/// Event names: 1 to 128 of letters, digits and `._-:/`.
pub fn event_name_ok(s: &str) -> bool {
    (1..=128).contains(&s.len())
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | ':' | '/'))
}

/// Something that happened, as runs, waits and cancels hear it: the app's own events (`tag.added`,
/// `resource.added`, `media.transcribed`...) and any sent to `POST /api/events` or by a webhook.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Event {
    pub name: String,
    /// The resources it's about (none: about nothing in particular).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub resources: Vec<i64>,
    #[serde(default)]
    pub data: Value,
    /// Set when the engine takes it.
    #[serde(default)]
    pub at: f64,
}

fn resource_id(v: &Value) -> Option<i64> {
    match v {
        Value::Number(n) => n.as_i64(),
        Value::String(t) => t.trim().trim_start_matches('x').parse().ok(),
        _ => None,
    }
}

impl Event {
    /// The app's event (`{"type": "tag.added", "resource": "x12", "tag": "ok"}`) as one: the type is its name, the
    /// whole event its data, `resource` (or `resources`, `ids`) what it's about.
    pub fn from_app(v: &Value) -> Option<Event> {
        let name = v.get("type").and_then(Value::as_str)?.to_string();
        let mut resources = Vec::new();
        if let Some(r) = v.get("resource").and_then(resource_id) {
            resources.push(r);
        }
        for k in ["resources", "ids"] {
            if let Some(Value::Array(a)) = v.get(k) {
                resources.extend(a.iter().filter_map(resource_id));
            }
        }
        Some(Event {
            name,
            resources,
            data: v.clone(),
            at: 0.0,
        })
    }

    /// One sent by hand or by an agent: `{"name", "resource"|"resources", "data"}`.
    pub fn from_request(v: &Value) -> Result<Event, String> {
        let name = v
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        if !event_name_ok(name) {
            return Err(format!(
                "an event needs a name (letters, digits, '.', '_', '-', ':' and '/'), not `{name}`"
            ));
        }
        let mut resources = Vec::new();
        if let Some(r) = v.get("resource") {
            resources.push(resource_id(r).ok_or("`resource` is a resource id")?);
        }
        if let Some(Value::Array(a)) = v.get("resources") {
            for r in a {
                resources.push(resource_id(r).ok_or("`resources` are resource ids")?);
            }
        }
        resources.sort_unstable();
        resources.dedup();
        Ok(Event {
            name: name.to_string(),
            resources,
            data: v.get("data").cloned().unwrap_or(Value::Null),
            at: 0.0,
        })
    }
}

/// A flow's flow-control settings, read from its top level.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct FlowControl {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub concurrency: Vec<Concurrency>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub throttle: Option<Throttle>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rate_limit: Option<RateLimit>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub debounce: Option<Debounce>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<Priority>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cancel_on: Vec<EventMatch>,
}

impl FlowControl {
    /// Whether resources starting the flow are held back or dropped at all.
    pub fn gates_start(&self) -> bool {
        self.throttle.is_some() || self.rate_limit.is_some() || self.debounce.is_some()
    }

    /// Problems, as (field, message).
    pub fn check(&self) -> Vec<(String, String)> {
        let mut out = Vec::new();
        let key = |at: &str, k: &Option<String>, out: &mut Vec<(String, String)>| {
            if let Some(k) = k
                && let Err(m) = key_check(k)
            {
                out.push((format!("{at}.key"), m));
            }
        };
        if self.concurrency.len() > 2 {
            out.push((
                "concurrency".into(),
                "at most two concurrency limits (say one per key and one for the whole flow)"
                    .into(),
            ));
        }
        for (i, c) in self.concurrency.iter().enumerate() {
            let at = format!("concurrency[{i}]");
            if c.limit == 0 {
                out.push((format!("{at}.limit"), "a limit is at least 1".into()));
            }
            key(&at, &c.key, &mut out);
        }
        let period = |at: &str, p: &Period, out: &mut Vec<(String, String)>| match p.secs() {
            Ok(s) if s > 0.0 => {}
            Ok(_) => out.push((format!("{at}.period"), "the period is more than 0".into())),
            Err(m) => out.push((format!("{at}.period"), m)),
        };
        if let Some(t) = &self.throttle {
            if t.limit == 0 {
                out.push(("throttle.limit".into(), "a limit is at least 1".into()));
            }
            period("throttle", &t.period, &mut out);
            key("throttle", &t.key, &mut out);
        }
        if let Some(r) = &self.rate_limit {
            if r.limit == 0 {
                out.push(("rate_limit.limit".into(), "a limit is at least 1".into()));
            }
            period("rate_limit", &r.period, &mut out);
            key("rate_limit", &r.key, &mut out);
        }
        if let Some(d) = &self.debounce {
            period("debounce", &d.period, &mut out);
            key("debounce", &d.key, &mut out);
            if let Some(t) = &d.timeout
                && let Err(m) = t.secs()
            {
                out.push(("debounce.timeout".into(), m));
            }
        }
        if let Some(p) = &self.priority {
            for (i, r) in p.run.iter().enumerate() {
                for m in r.when.check() {
                    out.push((format!("priority.run[{i}].when"), m));
                }
                if r.when.tests_outputs() {
                    out.push((
                        format!("priority.run[{i}].when"),
                        "a priority rule looks at resources only, not outputs".into(),
                    ));
                }
                if r.add.abs() > PRIORITY_MAX_S {
                    out.push((
                        format!("priority.run[{i}].add"),
                        format!("from -{PRIORITY_MAX_S} to {PRIORITY_MAX_S} seconds"),
                    ));
                }
            }
        }
        for (i, c) in self.cancel_on.iter().enumerate() {
            for m in c.check() {
                out.push((format!("cancel_on[{i}]"), m));
            }
        }
        out
    }

    /// The concurrency keys a resource's step takes under this flow: (counter, limit) for each limit.
    pub fn slots(&self, flow: &str, v: &ResourceView) -> Vec<(String, usize)> {
        self.concurrency
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let k = key_of(c.key.as_deref(), v);
                let counter = match c.scope {
                    LimitScope::Flow => format!("{flow}\u{1f}{i}\u{1f}{k}"),
                    LimitScope::All => {
                        format!("*\u{1f}{}\u{1f}{k}", c.key.as_deref().unwrap_or(""))
                    }
                };
                (counter, c.limit)
            })
            .collect()
    }
}

/// Counts of running steps by concurrency counter.
pub type Slots = BTreeMap<String, usize>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations() {
        assert_eq!(parse_duration("30s").unwrap(), 30.0);
        assert_eq!(parse_duration("5m").unwrap(), 300.0);
        assert_eq!(parse_duration("1.5h").unwrap(), 5400.0);
        assert_eq!(parse_duration("2d").unwrap(), 172_800.0);
        assert_eq!(parse_duration("90").unwrap(), 90.0);
        assert!(parse_duration("soon").is_err());
        assert!(parse_duration("5 parsecs").is_err());
        assert_eq!(Period::Text("1w".into()).secs().unwrap(), 604_800.0);
    }

    #[test]
    fn keys() {
        let mut v = ResourceView {
            id: 7,
            kind: "audio".into(),
            path: Some("/a/b/c.wav".into()),
            collections: vec![3, 4],
            ..Default::default()
        };
        assert_eq!(key_of(None, &v), "");
        assert_eq!(key_of(Some("resource"), &v), "7");
        assert_eq!(key_of(Some("folder"), &v), "/a/b");
        assert_eq!(key_of(Some("collection"), &v), "3");
        v.collections.clear();
        assert_eq!(key_of(Some("collection"), &v), "none");
        assert!(key_check("fact:speaker").is_ok());
        assert!(key_check("event.data.user").is_err());
    }

    #[test]
    fn checks_and_events() {
        let fc: FlowControl = serde_json::from_value(serde_json::json!({
            "concurrency": [{"limit": 0, "key": "nope"}],
            "throttle": {"limit": 1, "period": "soon"},
            "cancel_on": [{"event": "bad name!", "match": "x"}]
        }))
        .unwrap();
        let p = fc.check();
        assert_eq!(p.len(), 5, "{p:?}");
        let ev = Event::from_app(
            &serde_json::json!({"type": "tag.added", "resource": "x12", "tag": "skip"}),
        )
        .unwrap();
        assert_eq!(ev.resources, vec![12]);
        let m: EventMatch = serde_json::from_value(serde_json::json!(
            {"event": "tag.added", "if": {"path": "/tag", "cmp": "eq", "value": "skip"}}))
        .unwrap();
        assert!(m.matches(&ev, 12));
        assert!(!m.matches(&ev, 13));
        let any: EventMatch =
            serde_json::from_value(serde_json::json!({"event": "tag.added", "match": "any"}))
                .unwrap();
        assert!(any.matches(&ev, 13));
        assert!(
            Event::from_request(&serde_json::json!({"name": "invoice.paid", "resource": 4}))
                .is_ok()
        );
        assert!(Event::from_request(&serde_json::json!({"name": ""})).is_err());
    }
}
