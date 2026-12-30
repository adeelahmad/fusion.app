//! The flow format (JSON, `format: 1`), its validation (unknown steps, ports and their types, cycles,
//! inputs left unconnected, params) and its compiled form, the [`Plan`] a run follows.
//!
//! ```json
//! {"format": 1, "id": "photos", "version": 3, "title": "Photos", "enabled": true,
//!  "triggers": ["resource.added", "manual", "schedule:every 6h", "step.done:image.meta"],
//!  "takes": {"op": "kind", "any": ["image"]},
//!  "nodes": [{"id": "meta", "step": "image.meta"},
//!            {"id": "ocr", "step": "image.ocr", "params": {"langs": ["en"]}, "when": {...}}],
//!  "edges": [{"from": "meta.facts", "to": "ocr.hints", "when": {...}}],
//!  "limits": {"max_running": 4}, "budget": {"max_cost": 5.0}, "layout": {...}}
//! ```
//!
//! An edge end is `"node.port"` (an object `{"node", "port"}` is read too). A trigger is a string:
//! `resource.added`, `media.added`, `media.transcribed`, `step.done:<kind>`, `tag.added` (any tag) or
//! `tag.added:<tag>`, `event:<name>` (ADR-079), `manual`, `schedule:every <n><s|m|h|d>`. A run started by a webhook has the trigger
//! `hook:<hook id>` (webhooks are kept in `<home>/hooks.json`, not in the flow). Unknown fields are kept out of the way (ignored), so a flow written
//! by a newer build within format 1 still reads.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;
use std::sync::Arc;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;

use crate::catalog::Catalog;
use crate::error::Problem;
use crate::memo::{self, MemoKey};
use crate::params;
use crate::predicate::{Predicate, ResourceView, Router};
use crate::retry::RetryPolicy;
use crate::step::{Step, StepEnv, StepSpec, Values, kind_ok};
use crate::types::{Port, PortType};

/// The flow format this build reads and writes.
pub const FORMAT: u32 = 1;

/// What starts work for a flow.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Trigger {
    /// A resource was catalogued (the scanner, uploads, children of other resources).
    ResourceAdded,
    /// A recording was catalogued (`media.id` past the run's cursor).
    MediaAdded,
    /// A recording was transcribed (`results.updated` past the cursor, `kind = 'ok'`).
    MediaTranscribed,
    /// A step of this kind ran (not a memo hit) on a resource, in another flow.
    StepDone(String),
    /// A resource got a tag (`tag.added:<tag>`; the empty tag, written `tag.added`, is any tag).
    TagAdded(String),
    /// By hand, over a scope.
    Manual,
    /// A webhook was called (`hook:<id>`): a run over the scope it was given. Only runs carry it.
    Hook(String),
    /// `every 6h`: a run over everything the flow takes, at that interval.
    Schedule(String),
    /// `event:<name>` (ADR-079): an event of that name (the app's own, `POST /api/events`, a webhook's) and the
    /// resources it names enter the flow's live run.
    Event(String),
    /// `shadow:<flow>` (ADR-079 part 3): what a flow with `shadow_of` runs on, the same resources as that flow's runs
    /// take, at the same time. Written by the engine; a flow says `shadow_of` instead.
    Shadow(String),
}

/// Seconds in `every <n><s|m|h|d>` (`every 90s`, `every 6h`).
pub fn parse_every(spec: &str) -> Result<f64, String> {
    let bad = || {
        format!(
            "`{spec}` isn't a schedule: write `every <n><s|m|h|d>` (every 6h), and ` none` after it for a run with no resource"
        )
    };
    let rest = spec.trim().strip_prefix("every").ok_or_else(bad)?.trim();
    let rest = rest.strip_suffix("none").map_or(rest, str::trim_end);
    let unit_at = rest.find(|c: char| !c.is_ascii_digit()).ok_or_else(bad)?;
    let (n, unit) = rest.split_at(unit_at);
    let n: f64 = n.parse().map_err(|_| bad())?;
    let mult = match unit.trim() {
        "s" => 1.0,
        "m" => 60.0,
        "h" => 3600.0,
        "d" => 86400.0,
        _ => return Err(bad()),
    };
    if n <= 0.0 {
        return Err(bad());
    }
    Ok(n * mult)
}

/// When a schedule starts its runs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum When {
    /// Every so many seconds after the last one.
    Every(f64),
    /// At a time of day where the computer is, on some days of the week (ADR-205). A run whose time passed while the
    /// computer slept starts late, up to [`When::LATE`].
    At {
        /// A bit for each day, Monday the lowest.
        days: u8,
        /// Minutes since midnight.
        minute: u16,
    },
}

const DAYS: [&str; 7] = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];

/// A schedule: `every 6h`, `at 08:00`, `at 17:30 on mon,wed,fri`, each with ` none` after it for a run with no
/// resource.
pub fn parse_schedule(spec: &str) -> Result<When, String> {
    let Some(rest) = spec.trim().strip_prefix("at ") else {
        return parse_every(spec).map(When::Every);
    };
    let bad = || {
        format!(
            "`{spec}` isn't a schedule: write `at <hh:mm>`, or `at <hh:mm> on mon,tue` for some days (at 08:00 on mon,fri), and ` none` after it for a run with no resource"
        )
    };
    let rest = rest.trim();
    let rest = rest.strip_suffix(" none").map_or(rest, str::trim_end);
    let (time, on) = match rest.split_once(" on ") {
        Some((t, d)) => (t.trim(), Some(d)),
        None => (rest, None),
    };
    let (h, m) = time.split_once(':').ok_or_else(bad)?;
    let two = |s: &str| {
        (s.len() == 2 && s.bytes().all(|b| b.is_ascii_digit()))
            .then(|| s.parse::<u16>().ok())
            .flatten()
    };
    let (h, m) = (two(h).ok_or_else(bad)?, two(m).ok_or_else(bad)?);
    if h > 23 || m > 59 {
        return Err(bad());
    }
    let days = match on {
        None => 0x7f,
        Some(list) => {
            let mut days = 0;
            for d in list.split(',') {
                let at = DAYS.iter().position(|x| *x == d.trim()).ok_or_else(bad)?;
                days |= 1 << at;
            }
            days
        }
    };
    Ok(When::At {
        days,
        minute: h * 60 + m,
    })
}

impl When {
    /// How late a run at a time of day may still start, in seconds.
    pub const LATE: f64 = 12.0 * 3600.0;

    /// Whether a run is due, `last` being when the schedule last started one (or was first seen). `offset` is how far
    /// ahead of UTC the clock on the wall is at a moment, in seconds.
    pub fn due(&self, last: f64, now: f64, offset: &dyn Fn(f64) -> i64) -> bool {
        match self {
            When::Every(secs) => now >= last + secs,
            When::At { .. } => self
                .before(now, offset)
                .is_some_and(|t| t > last && now - t <= Self::LATE),
        }
    }

    /// The latest time of day it names that isn't after `now`.
    pub fn before(&self, now: f64, offset: &dyn Fn(f64) -> i64) -> Option<f64> {
        let When::At { days, minute } = *self else {
            return None;
        };
        let today = ((now + offset(now) as f64) / 86400.0).floor() as i64;
        (0..=7).find_map(|back| {
            let day = today - back;
            // 1970-01-01 was a Thursday
            if days & (1 << (day + 3).rem_euclid(7)) == 0 {
                return None;
            }
            let wall = (day * 86400 + i64::from(minute) * 60) as f64;
            // the clocks may have changed since: the offset at about that moment
            let t = wall - offset(wall - offset(now) as f64) as f64;
            (t <= now).then_some(t)
        })
    }
}

/// Whether a schedule runs once with no resource (`every 5m none`, ADR-113) rather than over everything the flow
/// takes.
pub fn schedule_without_resource(spec: &str) -> bool {
    spec.trim().ends_with(" none")
}

impl Trigger {
    /// Started by something other than the person (an event, a schedule): what a source's rules apply to.
    /// A webhook's run is the person's too: they made the hook and named what it runs over.
    pub fn automatic(&self) -> bool {
        !matches!(self, Trigger::Manual | Trigger::Hook(_))
    }

    pub fn parse(s: &str) -> Result<Trigger, String> {
        match s {
            "resource.added" => Ok(Trigger::ResourceAdded),
            "media.added" => Ok(Trigger::MediaAdded),
            "media.transcribed" => Ok(Trigger::MediaTranscribed),
            "manual" => Ok(Trigger::Manual),
            "tag.added" => Ok(Trigger::TagAdded(String::new())),
            "hook" => Ok(Trigger::Hook(String::new())),
            _ => {
                if let Some(tag) = s.strip_prefix("tag.added:") {
                    Ok(Trigger::TagAdded(
                        crate::step::tag_norm(tag).unwrap_or_default(),
                    ))
                } else if let Some(id) = s.strip_prefix("hook:") {
                    Ok(Trigger::Hook(id.to_string()))
                } else if let Some(kind) = s.strip_prefix("step.done:") {
                    Ok(Trigger::StepDone(kind.to_string()))
                } else if let Some(spec) = s.strip_prefix("schedule:") {
                    Ok(Trigger::Schedule(spec.to_string()))
                } else if let Some(name) = s.strip_prefix("event:") {
                    Ok(Trigger::Event(name.trim().to_string()))
                } else if let Some(flow) = s.strip_prefix("shadow:") {
                    Ok(Trigger::Shadow(flow.trim().to_string()))
                } else {
                    Err(format!(
                        "`{s}` isn't a trigger (resource.added, media.added, media.transcribed, step.done:<kind>, tag.added, tag.added:<tag>, event:<name>, manual, schedule:every <n><s|m|h|d>)"
                    ))
                }
            }
        }
    }

    /// Fed by a cursor or by other flows' steps, for as long as the flow is on.
    pub fn is_live(&self) -> bool {
        matches!(
            self,
            Trigger::ResourceAdded
                | Trigger::MediaAdded
                | Trigger::MediaTranscribed
                | Trigger::StepDone(_)
                | Trigger::TagAdded(_)
                | Trigger::Event(_)
                | Trigger::Shadow(_)
        )
    }
}

impl fmt::Display for Trigger {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Trigger::ResourceAdded => f.write_str("resource.added"),
            Trigger::MediaAdded => f.write_str("media.added"),
            Trigger::MediaTranscribed => f.write_str("media.transcribed"),
            Trigger::StepDone(kind) => write!(f, "step.done:{kind}"),
            Trigger::TagAdded(tag) if tag.is_empty() => f.write_str("tag.added"),
            Trigger::TagAdded(tag) => write!(f, "tag.added:{tag}"),
            Trigger::Manual => f.write_str("manual"),
            Trigger::Hook(id) if id.is_empty() => f.write_str("hook"),
            Trigger::Hook(id) => write!(f, "hook:{id}"),
            Trigger::Schedule(spec) => write!(f, "schedule:{spec}"),
            Trigger::Event(name) => write!(f, "event:{name}"),
            Trigger::Shadow(flow) => write!(f, "shadow:{flow}"),
        }
    }
}

impl Serialize for Trigger {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.to_string())
    }
}

impl<'de> Deserialize<'de> for Trigger {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Trigger, D::Error> {
        let s = String::deserialize(d)?;
        Trigger::parse(&s).map_err(serde::de::Error::custom)
    }
}

/// One end of an edge: `"node.port"`.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PortRef {
    pub node: String,
    pub port: String,
}

impl PortRef {
    pub fn new(node: &str, port: &str) -> PortRef {
        PortRef {
            node: node.to_string(),
            port: port.to_string(),
        }
    }

    pub fn parse(s: &str) -> Result<PortRef, String> {
        match s.split_once('.') {
            Some((node, port)) if !node.is_empty() && !port.is_empty() => {
                Ok(PortRef::new(node, port))
            }
            _ => Err(format!("`{s}` isn't an edge end: write \"node.port\"")),
        }
    }
}

impl fmt::Display for PortRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}", self.node, self.port)
    }
}

impl Serialize for PortRef {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.to_string())
    }
}

impl<'de> Deserialize<'de> for PortRef {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<PortRef, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Either {
            Text(String),
            Object { node: String, port: String },
        }
        match Either::deserialize(d)? {
            Either::Text(s) => PortRef::parse(&s).map_err(serde::de::Error::custom),
            Either::Object { node, port } => Ok(PortRef { node, port }),
        }
    }
}

fn one() -> u32 {
    1
}

fn yes() -> bool {
    true
}

fn always() -> Predicate {
    Predicate::Always
}

fn empty_object() -> Value {
    Value::Object(serde_json::Map::new())
}

fn is_always(p: &Predicate) -> bool {
    *p == Predicate::Always
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Node {
    pub id: String,
    /// The step kind it runs.
    pub step: String,
    /// The step version it was made with; a different one registered now is a problem.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<u32>,
    #[serde(default = "empty_object")]
    pub params: Value,
    /// Which resources (and, for a node with inputs, which input values) it takes; others skip it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub when: Option<Predicate>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry: Option<RetryPolicy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// For each: the input (a list) it runs on one element at a time, as Rivet's "split" does. Each element is a
    /// shard of its own; every output port then carries a list, one value per element, in order (ADR-061).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub each: Option<String>,
    /// A score kept each time it's done (ADR-079 part 3), as `retry` is set on a node: the number (or true/false) on
    /// one of its outputs, under a name, for comparing variants and shadow runs and for eval sets.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub score: Option<NodeScore>,
}

/// A node's score: `{"name": "wer", "from": "wer"}` keeps its `wer` output as the score `wer`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NodeScore {
    pub name: String,
    /// The output port it comes from.
    pub from: String,
}

/// An A/B variant (ADR-079 part 3): flows in the same `group` split the resources their live runs take, each
/// resource going to one of them by `weight` (always the same one for a resource).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Variant {
    pub group: String,
    #[serde(default = "one")]
    pub weight: u32,
}

/// Names a score or a variant group may have: 1 to 64 letters, digits, `.`, `_`, `-`.
pub fn label_ok(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

/// The input every node has besides its step's own (ADR-061): an edge into `<node>.go` runs the node only when some
/// edge into it carried a value (an if/else's branch, a switch's case); what it carried isn't given to the step.
pub const GO: &str = "go";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Edge {
    pub from: PortRef,
    pub to: PortRef,
    /// The edge carries a value only when this holds (output tests look at the `from` node's values).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub when: Option<Predicate>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct FlowLimits {
    /// At most this many of a run's items at once (beside each lane's own width).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_running: Option<usize>,
    /// Its runs' priority, over the trigger's default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<i64>,
}

/// What a run may spend on paid calls (the costs its steps report).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Budget {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_cost: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub currency: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Flow {
    pub format: u32,
    pub id: String,
    #[serde(default = "one")]
    pub version: u32,
    #[serde(default)]
    pub title: String,
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default)]
    pub triggers: Vec<Trigger>,
    /// The resources it takes at all.
    #[serde(default = "always", skip_serializing_if = "is_always")]
    pub takes: Predicate,
    pub nodes: Vec<Node>,
    #[serde(default)]
    pub edges: Vec<Edge>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limits: Option<FlowLimits>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget: Option<Budget>,
    /// The canvas's own (positions); kept as it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layout: Option<Value>,
    /// Flow control (ADR-079): `concurrency`, `throttle`, `rate_limit`, `debounce`, `priority`, `cancel_on`, at the
    /// flow's top level.
    #[serde(flatten)]
    pub control: crate::control::FlowControl,
    /// Tries again after a failure for every node that sets no `retry` of its own (ADR-079): the step's waits,
    /// cut to this many (the last wait repeated when there are fewer); 0: never tried again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retries: Option<u32>,
    /// A shadow of this flow (ADR-079 part 3): it runs on what that flow's runs take, as they take it, but writes
    /// nothing to the catalogue and sends nothing out (its output, dataset and source steps are skipped); its values
    /// and scores are kept, to compare with that flow's. Its own triggers are left aside.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shadow_of: Option<String>,
    /// An A/B variant (ADR-079 part 3): see [`Variant`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variant: Option<Variant>,
}

/// A step's retry policy with the flow's `retries` (tries again) applied.
fn with_retries(own: &RetryPolicy, retries: Option<u32>) -> RetryPolicy {
    let mut p = own.clone();
    if let Some(n) = retries {
        let n = n as usize;
        let last = p.waits_s.last().copied().unwrap_or(60);
        if p.waits_s.len() > n {
            p.waits_s.truncate(n);
        } else {
            p.waits_s.resize(n, last);
        }
    }
    p
}

fn flow_id_ok(s: &str) -> bool {
    (1..=64).contains(&s.len())
        && s.chars()
            .next()
            .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        && s.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
}

fn node_id_ok(s: &str) -> bool {
    (1..=64).contains(&s.len())
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// An input port of a compiled node.
#[derive(Clone, Debug)]
pub struct PlanInput {
    pub port: Port,
    /// The edges ending here (indices into [`Plan::edges`]).
    pub edges: Vec<usize>,
    /// Nothing ends here and it is a resource port: it gets the resource.
    pub bound: bool,
    /// The step maps over it in shards (its `map_over`, or the node's `each`).
    pub mapped: bool,
}

/// A node of a compiled flow.
pub struct PlanNode {
    pub id: String,
    pub step: Arc<dyn Step>,
    /// Its params with the schema's defaults.
    pub params: Value,
    /// Its params without those equal to their defaults (what the memo key counts).
    pub memo_params: Value,
    pub when: Option<Predicate>,
    pub retry: RetryPolicy,
    pub inputs: Vec<PlanInput>,
    /// The nodes with edges into it, and out of it (indices into [`Plan::nodes`]).
    pub preds: Vec<usize>,
    pub succs: Vec<usize>,
    /// Edges out of it (indices into [`Plan::edges`]).
    pub outgoing: Vec<usize>,
    /// No edge ends at it: a resource enters the run here.
    pub entry: bool,
    pub lane: String,
    /// Runs once per element of this input (the node's `each`).
    pub each: Option<String>,
    /// Edges into its `go` input (indices into [`Plan::edges`]): it runs only when one of them carried a value.
    pub go: Vec<usize>,
    /// The score it keeps when done (ADR-079 part 3).
    pub score: Option<NodeScore>,
}

impl fmt::Debug for PlanNode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PlanNode")
            .field("id", &self.id)
            .field("step", &self.step.spec().kind)
            .field("entry", &self.entry)
            .field("lane", &self.lane)
            .finish()
    }
}

/// Whether a resource of kind type `kind` can be bound to a port of type `port`.
fn bound_takes(port: &PortType, kind: &PortType, mapped: bool) -> bool {
    match port {
        PortType::Resource | PortType::File | PortType::Any | PortType::Json | PortType::Signal => {
            true
        }
        _ if *kind == PortType::Resource => false,
        _ if mapped => port.accepts_mapped(kind),
        _ => port.accepts(kind),
    }
}

impl PlanNode {
    pub fn spec(&self) -> &StepSpec {
        self.step.spec()
    }

    /// Whether this node takes `r`: its step's `accepts`, the kind each required resource port takes, and its
    /// `when` (output tests look at `inputs`). An optional resource port that can't hold `r` doesn't refuse it: the
    /// step works from its other inputs (a video's keyframes fed to a picture node).
    pub fn takes(&self, r: &ResourceView, inputs: Option<&Values>) -> bool {
        if let Some(a) = &self.spec().accepts
            && !Router::matches(a, r, None)
        {
            return false;
        }
        let kind = r.port_type();
        if !self
            .inputs
            .iter()
            .filter(|i| i.bound && !i.port.optional)
            .all(|i| bound_takes(&i.port.ty, &kind, i.mapped))
        {
            return false;
        }
        self.when
            .as_ref()
            .is_none_or(|w| Router::matches(w, r, inputs))
    }

    pub fn memo(&self) -> bool {
        self.spec().memo
    }

    /// The memo key of this node's work on `r`, given the values its edges brought (`inputs`; ports
    /// bound to the resource are `@resource`), for `shard`, with the digests it's made of; what the step
    /// says its outputs also depend on ([`Step::memo_extra`]) is `@extra`. None when the step isn't
    /// memoized or `r`'s content isn't known.
    pub fn memo_key(
        &self,
        r: &ResourceView,
        inputs: &Values,
        shard: &str,
        env: &StepEnv,
    ) -> Option<(MemoKey, BTreeMap<String, String>)> {
        if !self.memo() {
            return None;
        }
        let mut digests = BTreeMap::new();
        digests.insert("@resource".to_string(), r.content_digest()?);
        for i in self.inputs.iter().filter(|i| !i.bound) {
            if let Some(v) = inputs.get(&i.port.name) {
                digests.insert(i.port.name.clone(), memo::value_digest(v));
            }
        }
        if let Some(extra) = self.step.memo_extra(&self.params, r, inputs, env) {
            digests.insert("@extra".to_string(), memo::value_digest(&extra));
        }
        let spec = self.spec();
        Some((
            memo::key(&spec.kind, spec.version, &self.memo_params, &digests, shard),
            digests,
        ))
    }

    pub fn gate(&self) -> bool {
        self.spec().gate
    }
}

/// A flow compiled against the step catalogue: its nodes in topological order, each with its step.
pub struct Plan {
    pub flow: Flow,
    pub nodes: Vec<PlanNode>,
    pub edges: Vec<Edge>,
    by_id: HashMap<String, usize>,
    /// Some edge's `when` looks at the resource, not only at outputs.
    pub edges_need_view: bool,
}

impl fmt::Debug for Plan {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Plan")
            .field("flow", &self.flow.id)
            .field("nodes", &self.nodes)
            .finish()
    }
}

impl Plan {
    pub fn index(&self, id: &str) -> Option<usize> {
        self.by_id.get(id).copied()
    }

    pub fn node(&self, id: &str) -> Option<&PlanNode> {
        self.index(id).and_then(|i| self.nodes.get(i))
    }

    pub fn entries(&self) -> impl Iterator<Item = &PlanNode> {
        self.nodes.iter().filter(|n| n.entry)
    }
}

impl Flow {
    /// Reads a flow; syntax and shape errors come back with their line and column.
    pub fn from_json(text: &str) -> Result<Flow, Vec<Problem>> {
        let at = |e: &serde_json::Error| format!("line {}, column {}", e.line(), e.column());
        let v: Value = serde_json::from_str(text)
            .map_err(|e| vec![Problem::new(at(&e), "json", e.to_string())])?;
        match v.get("format").map(Value::as_u64) {
            None => {
                return Err(vec![Problem::new(
                    "format",
                    "format",
                    format!("format is missing (this build reads format {FORMAT})"),
                )]);
            }
            Some(Some(n)) if n == FORMAT as u64 => {}
            Some(other) => {
                let shown = other.map(|n| n.to_string()).unwrap_or_else(|| "?".into());
                return Err(vec![Problem::new(
                    "format",
                    "format",
                    format!("format {shown} isn't one this build reads (it reads format {FORMAT})"),
                )]);
            }
        }
        serde_json::from_str(text).map_err(|e| vec![Problem::new(at(&e), "json", e.to_string())])
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_default()
    }

    /// Everything wrong with it against `cat` (empty when it compiles).
    pub fn validate(&self, cat: &Catalog) -> Vec<Problem> {
        match self.compile(cat) {
            Ok(_) => Vec::new(),
            Err(p) => p,
        }
    }

    /// The plan a run of it follows.
    pub fn compile(&self, cat: &Catalog) -> Result<Plan, Vec<Problem>> {
        let mut out = Vec::new();
        self.check_head(&mut out);

        // nodes
        let mut by_id: HashMap<String, usize> = HashMap::new();
        let mut steps: Vec<Option<Arc<dyn Step>>> = Vec::new();
        if self.nodes.is_empty() {
            out.push(Problem::new(
                "nodes",
                "nodes",
                "a flow needs at least one node",
            ));
        }
        for (i, n) in self.nodes.iter().enumerate() {
            let at = format!("nodes.{}", n.id);
            if !node_id_ok(&n.id) {
                out.push(Problem::new(
                    format!("nodes[{i}]"),
                    "id",
                    format!("`{}` isn't a node id (letters, digits, _ and -)", n.id),
                ));
            }
            if by_id.insert(n.id.clone(), i).is_some() {
                out.push(Problem::new(
                    &at,
                    "duplicate_node",
                    format!("node `{}` is there twice", n.id),
                ));
            }
            // a step whose ports its params name (the Python node) comes with them
            let step = cat.get(&n.step).map(|s| s.fitted(&n.params).unwrap_or(s));
            match &step {
                None => out.push(Problem::new(
                    &at,
                    "unknown_step",
                    format!("no step `{}` here", n.step),
                )),
                Some(s) => {
                    let spec = s.spec();
                    if let Some(v) = n.version.filter(|v| *v != spec.version) {
                        out.push(Problem::new(
                            format!("{at}.version"),
                            "version",
                            format!(
                                "`{}` is at version {}; this flow was made with version {v}",
                                n.step, spec.version
                            ),
                        ));
                    }
                    if n.params.is_object() || n.params.is_null() {
                        let p = if n.params.is_null() {
                            empty_object()
                        } else {
                            n.params.clone()
                        };
                        params::check(&spec.params, &p, &format!("{at}.params"), &mut out);
                    } else {
                        out.push(Problem::new(
                            format!("{at}.params"),
                            "params",
                            "params must be an object",
                        ));
                    }
                    if let Some(sc) = &n.score {
                        if spec.find_output(&sc.from).is_none() {
                            out.push(Problem::new(
                                format!("{at}.score"),
                                "score",
                                format!(
                                    "`score` names `{}`, which isn't one of `{}`'s outputs",
                                    sc.from, n.step
                                ),
                            ));
                        }
                        if !label_ok(&sc.name) {
                            out.push(Problem::new(
                                format!("{at}.score"),
                                "score",
                                "a score's name is 1 to 64 letters, digits, '.', '_' or '-'",
                            ));
                        }
                    }
                    if let Some(port) = &n.each
                        && spec.find_input(port).is_none()
                    {
                        out.push(Problem::new(
                            format!("{at}.each"),
                            "each",
                            format!(
                                "`each` names `{port}`, which isn't one of `{}`'s inputs",
                                n.step
                            ),
                        ));
                    }
                    if let Some(w) = &n.when {
                        for port in w.output_ports() {
                            if spec.find_input(port).is_none() {
                                out.push(Problem::new(
                                    format!("{at}.when"),
                                    "predicate",
                                    format!(
                                        "`when` tests input `{port}`, which `{}` doesn't have",
                                        n.step
                                    ),
                                ));
                            }
                        }
                    }
                }
            }
            if let Some(w) = &n.when {
                for m in w.check() {
                    out.push(Problem::new(format!("{at}.when"), "predicate", m));
                }
            }
            if let Some(r) = &n.retry {
                if !(0.0..=1.0).contains(&r.jitter) {
                    out.push(Problem::new(
                        format!("{at}.retry"),
                        "retry",
                        "jitter must be between 0 and 1",
                    ));
                }
                if r.max_crashes == 0 {
                    out.push(Problem::new(
                        format!("{at}.retry"),
                        "retry",
                        "max_crashes must be at least 1",
                    ));
                }
            }
            steps.push(step);
        }

        // edges
        let mut into: BTreeMap<(usize, String), Vec<usize>> = BTreeMap::new();
        let mut seen_edges = BTreeSet::new();
        let mut adjacency: Vec<BTreeSet<usize>> = vec![BTreeSet::new(); self.nodes.len()];
        for (ei, e) in self.edges.iter().enumerate() {
            let at = format!("edges[{ei}] {} -> {}", e.from, e.to);
            if !seen_edges.insert((e.from.clone(), e.to.clone())) {
                out.push(Problem::new(
                    &at,
                    "duplicate_edge",
                    "this edge is there twice",
                ));
            }
            let from = by_id.get(&e.from.node).copied();
            let to = by_id.get(&e.to.node).copied();
            if from.is_none() {
                out.push(Problem::new(
                    &at,
                    "unknown_node",
                    format!("no node `{}`", e.from.node),
                ));
            }
            if to.is_none() {
                out.push(Problem::new(
                    &at,
                    "unknown_node",
                    format!("no node `{}`", e.to.node),
                ));
            }
            let (Some(fi), Some(ti)) = (from, to) else {
                continue;
            };
            adjacency[fi].insert(ti);
            into.entry((ti, e.to.port.clone())).or_default().push(ei);
            let (Some(fs), Some(ts)) = (&steps[fi], &steps[ti]) else {
                continue;
            };
            let (fspec, tspec) = (fs.spec(), ts.spec());
            let from_each = self.nodes[fi].each.is_some();
            let to_each = self.nodes[ti].each.as_deref();
            let go_port = Port::new(GO, PortType::Signal);
            // (a node run for each element puts out a list on every port)
            let out_port = fspec.find_output(&e.from.port).map(|p| {
                let mut p = p.clone();
                if from_each {
                    p.ty = p.ty.list();
                }
                p
            });
            let in_port = if e.to.port == GO && tspec.find_input(GO).is_none() {
                Some(&go_port)
            } else {
                tspec.find_input(&e.to.port)
            };
            if out_port.is_none() {
                out.push(Problem::new(
                    &at,
                    "unknown_port",
                    format!("`{}` has no output `{}`", fspec.kind, e.from.port),
                ));
            }
            if in_port.is_none() {
                out.push(Problem::new(
                    &at,
                    "unknown_port",
                    format!("`{}` has no input `{}`", tspec.kind, e.to.port),
                ));
            }
            if let (Some(op), Some(ip)) = (&out_port, in_port) {
                let mapped = tspec.map_over.as_deref() == Some(ip.name.as_str())
                    || to_each == Some(ip.name.as_str());
                let ok = if mapped {
                    ip.ty.accepts_mapped(&op.ty)
                } else {
                    ip.ty.accepts(&op.ty)
                };
                if !ok {
                    out.push(Problem::new(
                        &at,
                        "type",
                        format!("input `{}` takes {}, not {}", e.to, ip.ty, op.ty),
                    ));
                }
            }
            if let Some(w) = &e.when {
                for m in w.check() {
                    out.push(Problem::new(&at, "predicate", m));
                }
                for port in w.output_ports() {
                    if fspec.find_output(port).is_none() {
                        out.push(Problem::new(
                            &at,
                            "predicate",
                            format!(
                                "`when` tests output `{port}`, which `{}` doesn't have",
                                fspec.kind
                            ),
                        ));
                    }
                }
            }
        }
        for ((ti, port), edges) in &into {
            let Some(Some(step)) = steps.get(*ti) else {
                continue;
            };
            if let Some(p) = step.spec().find_input(port)
                && edges.len() > 1
                && !p.is_list()
            {
                out.push(Problem::new(
                    format!("nodes.{}.{port}", self.nodes[*ti].id),
                    "second_edge",
                    format!(
                        "input `{port}` takes one edge ({}); a List input takes several",
                        p.ty
                    ),
                ));
            }
        }

        // cycles
        let order = topological(&adjacency);
        if order.len() < self.nodes.len() {
            let cycle = find_cycle(&adjacency, &order);
            let names: Vec<&str> = cycle.iter().map(|i| self.nodes[*i].id.as_str()).collect();
            out.push(Problem::new(
                "edges",
                "cycle",
                format!("a cycle: {}", names.join(" -> ")),
            ));
        }

        // inputs nothing feeds
        for (i, n) in self.nodes.iter().enumerate() {
            let Some(step) = &steps[i] else { continue };
            let entry = !adjacency.iter().any(|succ| succ.contains(&i));
            for p in &step.spec().inputs {
                let fed = into.contains_key(&(i, p.name.clone()));
                if !fed && !p.optional && !resource_port(&p.ty) {
                    out.push(Problem::new(
                        format!("nodes.{}.{}", n.id, p.name),
                        "unconnected",
                        format!("input `{}` ({}) has nothing connected", p.name, p.ty),
                    ));
                }
            }
            if entry && n.when.as_ref().is_some_and(Predicate::tests_outputs) {
                out.push(Problem::new(
                    format!("nodes.{}.when", n.id),
                    "predicate",
                    "an entry node has no values to test: its `when` looks at the resource only",
                ));
            }
        }

        if !out.is_empty() {
            return Err(out);
        }

        // the plan
        let mut nodes = Vec::with_capacity(self.nodes.len());
        let mut new_index = vec![0usize; self.nodes.len()];
        for (pos, old) in order.iter().enumerate() {
            new_index[*old] = pos;
        }
        let edges_need_view = self
            .edges
            .iter()
            .any(|e| e.when.as_ref().is_some_and(Predicate::needs_resource));
        for old in &order {
            let n = &self.nodes[*old];
            let Some(step) = steps[*old].clone() else {
                continue;
            };
            let spec = step.spec();
            let given = if n.params.is_null() {
                empty_object()
            } else {
                n.params.clone()
            };
            let inputs = spec
                .inputs
                .iter()
                .map(|p| {
                    let edges = into
                        .get(&(*old, p.name.clone()))
                        .cloned()
                        .unwrap_or_default();
                    PlanInput {
                        bound: edges.is_empty() && resource_port(&p.ty),
                        mapped: spec.map_over.as_deref() == Some(p.name.as_str())
                            || n.each.as_deref() == Some(p.name.as_str()),
                        port: p.clone(),
                        edges,
                    }
                })
                .collect();
            let preds: BTreeSet<usize> = (0..self.nodes.len())
                .filter(|j| adjacency[*j].contains(old))
                .map(|j| new_index[j])
                .collect();
            let succs: BTreeSet<usize> = adjacency[*old].iter().map(|j| new_index[*j]).collect();
            let outgoing = (0..self.edges.len())
                .filter(|ei| self.edges[*ei].from.node == n.id)
                .collect();
            let full = params::with_defaults(&spec.params, &given);
            let lane = step.lane(&full);
            nodes.push(PlanNode {
                id: n.id.clone(),
                params: full,
                memo_params: params::without_defaults(&spec.params, &given),
                when: n.when.clone(),
                retry: n
                    .retry
                    .clone()
                    .unwrap_or_else(|| with_retries(&spec.retry, self.retries)),
                inputs,
                entry: preds.is_empty(),
                preds: preds.into_iter().collect(),
                succs: succs.into_iter().collect(),
                outgoing,
                lane,
                each: n.each.clone(),
                score: n.score.clone(),
                go: if spec.find_input(GO).is_some() {
                    Vec::new()
                } else {
                    into.get(&(*old, GO.to_string()))
                        .cloned()
                        .unwrap_or_default()
                },
                step,
            });
        }
        let by_id = nodes
            .iter()
            .enumerate()
            .map(|(i, n)| (n.id.clone(), i))
            .collect();
        Ok(Plan {
            flow: self.clone(),
            nodes,
            edges: self.edges.clone(),
            by_id,
            edges_need_view,
        })
    }

    fn check_head(&self, out: &mut Vec<Problem>) {
        if self.format != FORMAT {
            out.push(Problem::new(
                "format",
                "format",
                format!(
                    "format {} isn't one this build reads ({FORMAT})",
                    self.format
                ),
            ));
        }
        if !flow_id_ok(&self.id) {
            out.push(Problem::new(
                "id",
                "id",
                format!(
                    "`{}` isn't a flow id (lower-case letters, digits, _ and -; up to 64)",
                    self.id
                ),
            ));
        }
        if self.version == 0 {
            out.push(Problem::new(
                "version",
                "version",
                "a flow's version starts at 1",
            ));
        }
        for t in &self.triggers {
            match t {
                Trigger::Schedule(spec) => {
                    if let Err(m) = parse_schedule(spec) {
                        out.push(Problem::new("triggers", "trigger", m));
                    }
                }
                Trigger::StepDone(kind) if !kind_ok(kind) => {
                    out.push(Problem::new(
                        "triggers",
                        "trigger",
                        format!("`{kind}` isn't a step kind"),
                    ));
                }
                Trigger::Hook(_) => {
                    out.push(Problem::new(
                        "triggers",
                        "trigger",
                        "a webhook isn't written in the flow: add one on the flow's Workflows page (POST /api/hooks)",
                    ));
                }
                Trigger::Shadow(_) => {
                    out.push(Problem::new(
                        "triggers",
                        "trigger",
                        "a shadow isn't a trigger: write \"shadow_of\": \"<flow id>\"",
                    ));
                }
                _ => {}
            }
        }
        if self.takes.tests_outputs() {
            out.push(Problem::new(
                "takes",
                "predicate",
                "`takes` looks at resources only, not outputs",
            ));
        }
        for m in self.takes.check() {
            out.push(Problem::new("takes", "predicate", m));
        }
        if let Some(b) = self.budget.as_ref().and_then(|b| b.max_cost)
            && (b.is_nan() || b < 0.0)
        {
            out.push(Problem::new(
                "budget.max_cost",
                "budget",
                "the budget can't be below 0",
            ));
        }
        for (field, m) in self.control.check() {
            out.push(Problem::new(field, "flow_control", m));
        }
        if let Some(main) = &self.shadow_of {
            if main.is_empty() || *main == self.id {
                out.push(Problem::new(
                    "shadow_of",
                    "shadow",
                    "a shadow names another flow, the one it runs beside",
                ));
            }
            if self.variant.is_some() {
                out.push(Problem::new(
                    "variant",
                    "shadow",
                    "a shadow can't be a variant too: it sees everything its flow sees",
                ));
            }
        }
        if let Some(v) = &self.variant {
            if !label_ok(&v.group) {
                out.push(Problem::new(
                    "variant.group",
                    "variant",
                    "a variant group is 1 to 64 letters, digits, '.', '_' or '-'",
                ));
            }
            if !(1..=1000).contains(&v.weight) {
                out.push(Problem::new(
                    "variant.weight",
                    "variant",
                    "a variant's weight is 1 to 1000",
                ));
            }
        }
        if self.retries.is_some_and(|n| n > 100) {
            out.push(Problem::new(
                "retries",
                "retries",
                "at most 100 tries again",
            ));
        }
        for t in &self.triggers {
            if let Trigger::Event(name) = t
                && !crate::control::event_name_ok(name)
            {
                out.push(Problem::new(
                    "triggers",
                    "trigger",
                    format!(
                        "`{name}` isn't an event name (letters, digits, '.', '_', '-', ':' and '/')"
                    ),
                ));
            }
        }
        if self.limits.as_ref().and_then(|l| l.max_running) == Some(0) {
            out.push(Problem::new(
                "limits.max_running",
                "limits",
                "max_running must be at least 1",
            ));
        }
    }
}

/// A port nothing has to feed, because the resource itself goes there.
fn resource_port(t: &PortType) -> bool {
    t.is_resource() || *t == PortType::File
}

/// Kahn's order (ties in declaration order); shorter than the node count when there is a cycle.
fn topological(adj: &[BTreeSet<usize>]) -> Vec<usize> {
    let n = adj.len();
    let mut indegree = vec![0usize; n];
    for succ in adj {
        for j in succ {
            indegree[*j] += 1;
        }
    }
    let mut ready: BTreeSet<usize> = (0..n).filter(|i| indegree[*i] == 0).collect();
    let mut order = Vec::with_capacity(n);
    while let Some(i) = ready.pop_first() {
        order.push(i);
        for j in &adj[i] {
            indegree[*j] -= 1;
            if indegree[*j] == 0 {
                ready.insert(*j);
            }
        }
    }
    order
}

/// One cycle among the nodes Kahn's order left out, as a path back to its start.
fn find_cycle(adj: &[BTreeSet<usize>], order: &[usize]) -> Vec<usize> {
    let done: BTreeSet<usize> = order.iter().copied().collect();
    let Some(start) = (0..adj.len()).find(|i| !done.contains(i)) else {
        return Vec::new();
    };
    // every node left out has a successor left out: walk until a node comes back
    let mut path = vec![start];
    let mut at = start;
    loop {
        let Some(next) = adj[at].iter().copied().find(|j| !done.contains(j)) else {
            return path;
        };
        if let Some(pos) = path.iter().position(|p| *p == next) {
            let mut cycle = path.split_off(pos);
            cycle.push(next);
            return cycle;
        }
        path.push(next);
        at = next;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_of_day() {
        assert_eq!(
            parse_schedule("at 08:05"),
            Ok(When::At {
                days: 0x7f,
                minute: 485
            })
        );
        let mondays = parse_schedule("at 17:30 on mon none").unwrap();
        assert_eq!(
            mondays,
            When::At {
                days: 1,
                minute: 1050
            }
        );
        assert_eq!(parse_schedule("every 6h"), Ok(When::Every(21600.0)));
        for bad in [
            "at 8:00",
            "at 24:00",
            "at 08:60",
            "at 08:00 on",
            "at 08:00 on monday",
            "at 08:00 on mon,",
            "at +8:00",
            "at noon",
            "at",
        ] {
            assert!(parse_schedule(bad).is_err(), "{bad}");
        }
        // Monday 5 January 1970, 17:30 in a place an hour ahead is 16:30 UTC
        let monday = 4.0 * 86400.0 + 16.5 * 3600.0;
        let ahead = |_: f64| 3600;
        assert_eq!(mondays.before(monday, &ahead), Some(monday));
        assert_eq!(
            mondays.before(monday - 1.0, &ahead),
            Some(monday - 7.0 * 86400.0)
        );
        let day = 86400.0;
        assert_eq!(mondays.before(monday + 2.0 * day, &ahead), Some(monday));
        assert!(mondays.due(monday - 60.0, monday + 1.0, &ahead));
        assert!(!mondays.due(monday + 1.0, monday + 2.0, &ahead)); // once
        assert!(mondays.due(monday - 60.0, monday + When::LATE, &ahead)); // it slept
        assert!(!mondays.due(monday - 60.0, monday + When::LATE + 1.0, &ahead));
        // the clocks went forward an hour at noon UTC on the Sunday: 08:00 stays 08:00 on the wall
        let change = 3.5 * day;
        let wall = move |t: f64| if t >= change { 7200 } else { 3600 };
        let eight = parse_schedule("at 08:00").unwrap();
        assert_eq!(
            eight.before(4.0 * day, &wall),
            Some(3.0 * day + 7.0 * 3600.0)
        );
        assert_eq!(
            eight.before(4.5 * day, &wall),
            Some(4.0 * day + 6.0 * 3600.0)
        );
    }

    #[test]
    fn triggers() {
        for s in [
            "resource.added",
            "media.added",
            "media.transcribed",
            "manual",
            "step.done:image.meta",
            "schedule:every 6h",
            "schedule:at 08:00 on mon,fri none",
            "tag.added",
            "tag.added:invoice",
            "hook:h1",
        ] {
            assert_eq!(Trigger::parse(s).map(|t| t.to_string()), Ok(s.to_string()));
        }
        assert!(Trigger::parse("hourly").is_err());
        // tags are lowercase and trimmed, as they're kept
        assert_eq!(
            Trigger::parse("tag.added: Invoice "),
            Ok(Trigger::TagAdded("invoice".into()))
        );
        assert!(Trigger::TagAdded("x".into()).is_live());
        assert!(Trigger::TagAdded("x".into()).automatic());
        // a webhook's run is the person's (no source rules), and never a live feed
        assert!(!Trigger::Hook("h1".into()).automatic());
        assert!(!Trigger::Hook("h1".into()).is_live());
        assert_eq!(parse_every("every 6h"), Ok(21600.0));
        assert_eq!(parse_every("every 90s"), Ok(90.0));
        assert!(parse_every("every 0m").is_err());
        assert!(parse_every("each 1h").is_err());
        assert!(parse_every("every 1w").is_err());
        assert_eq!(parse_every("every 5m none"), Ok(300.0));
        assert!(schedule_without_resource("every 5m none"));
        assert!(!schedule_without_resource("every 5m"));
        assert!(parse_every("every none").is_err());
    }

    #[test]
    fn port_refs() {
        let e: Edge =
            serde_json::from_str(r#"{"from": "a.text", "to": {"node": "b", "port": "text"}}"#)
                .unwrap();
        assert_eq!(e.from, PortRef::new("a", "text"));
        assert_eq!(e.to, PortRef::new("b", "text"));
        assert_eq!(
            serde_json::to_string(&e).unwrap(),
            r#"{"from":"a.text","to":"b.text"}"#
        );
        assert!(serde_json::from_str::<Edge>(r#"{"from": "a", "to": "b.x"}"#).is_err());
    }

    #[test]
    fn cycles_found() {
        let adj = vec![
            BTreeSet::from([1]),
            BTreeSet::from([2]),
            BTreeSet::from([1]),
            BTreeSet::new(),
        ];
        let order = topological(&adj);
        assert_eq!(order, vec![0, 3]);
        assert_eq!(find_cycle(&adj, &order), vec![1, 2, 1]);
    }
}
