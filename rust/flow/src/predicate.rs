//! Routing by content: predicates over a resource (its kind, mime, extension, facts, size, path,
//! collections) and over what a step put out, and the router that decides which nodes take a resource
//! and which edges carry a value.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::flow::{Edge, Plan};
use crate::step::Values;
use crate::types::PortType;

/// Where a fact came from; a better source wins (`user > embedded > sidecar > fs > derived > model`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FactSource {
    User,
    Embedded,
    Sidecar,
    Fs,
    Derived,
    Model,
}

impl FactSource {
    pub fn better_than(self, other: FactSource) -> bool {
        self < other
    }

    pub fn parse(s: &str) -> Option<FactSource> {
        serde_json::from_value(Value::String(s.to_ascii_lowercase())).ok()
    }
}

/// A canonical fact of a resource and the source it's taken from.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Fact {
    pub value: Value,
    pub source: FactSource,
}

/// What the engine knows of a resource when it routes it and runs steps on it. P4 builds it from the
/// catalogue (`resources_all`, the canonical facts with their sources, collection membership).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ResourceView {
    pub id: i64,
    /// audio|video|image|sequence|document|email|mailbox|webpage|archive|other
    pub kind: String,
    #[serde(default)]
    pub origin: String,
    #[serde(default)]
    pub media_id: Option<i64>,
    #[serde(default)]
    pub parent_id: Option<i64>,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    /// Lower case, without the dot.
    #[serde(default)]
    pub ext: Option<String>,
    #[serde(default)]
    pub mime: Option<String>,
    #[serde(default)]
    pub size: Option<u64>,
    /// sha256 of its bytes (files up to 256 MiB, and parts).
    #[serde(default)]
    pub digest: Option<String>,
    /// size plus the first and last 64 KiB (`fusion_nodes::replicate::content_key`), for large media.
    #[serde(default)]
    pub content_key: Option<String>,
    #[serde(default)]
    pub facts: BTreeMap<String, Fact>,
    #[serde(default)]
    pub collections: Vec<i64>,
}

impl ResourceView {
    /// The view of a [`crate::Scope::None`] run's item: id [`crate::store::NO_RESOURCE`], kind `none`, nothing known.
    pub fn none() -> ResourceView {
        ResourceView {
            id: crate::store::NO_RESOURCE,
            kind: "none".to_string(),
            ..ResourceView::default()
        }
    }

    /// What its content is known by, for memo keys: `sha256:<digest>`, else `ck:<content_key>`; None
    /// when neither is known (then its steps aren't memoized).
    pub fn content_digest(&self) -> Option<String> {
        if let Some(d) = self.digest.as_deref().filter(|d| !d.is_empty()) {
            return Some(format!("sha256:{d}"));
        }
        self.content_key
            .as_deref()
            .filter(|c| !c.is_empty())
            .map(|c| format!("ck:{c}"))
    }

    /// The port type a resource of this kind is.
    pub fn port_type(&self) -> PortType {
        PortType::for_kind(&self.kind)
    }
}

/// A comparison. `In` is "the value is one of" (an array), `Contains` "the text has / the array has", `Like` the
/// same with case and surrounding spaces not counted (a list: any of its texts is like it).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Cmp {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    In,
    Contains,
    Like,
    Exists,
    Missing,
}

/// A test on one output port's value; `path` is a JSON pointer into it ("" for the whole value).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OutputTest {
    #[serde(default)]
    pub path: String,
    pub cmp: Cmp,
    #[serde(default)]
    pub value: Value,
}

impl OutputTest {
    /// Whether it holds for `v` (its `path` a JSON pointer into it; empty: the whole value).
    pub fn holds(&self, v: &Value) -> bool {
        let at = if self.path.is_empty() {
            Some(v)
        } else {
            v.pointer(&self.path)
        };
        compare(at, self.cmp, &self.value)
    }
}

/// Which resources (and which outputs) something applies to. Written as JSON with an `op`:
/// `{"op": "kind", "any": ["image"]}`, `{"op": "fact", "key": "width", "cmp": "gt", "value": 1000}`,
/// `{"op": "not", "of": {...}}`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Predicate {
    Kind {
        any: Vec<String>,
    },
    Mime {
        glob: String,
    },
    Ext {
        any: Vec<String>,
    },
    /// A canonical fact; with `better_than`, only a fact from a better source than that counts.
    Fact {
        key: String,
        cmp: Cmp,
        #[serde(default)]
        value: Value,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        better_than: Option<String>,
    },
    Size {
        cmp: Cmp,
        bytes: u64,
    },
    Path {
        glob: String,
    },
    Collection {
        id: i64,
    },
    /// On an edge: the value its `from` node put out on `port`; on a node's `when`: the value on its own
    /// input `port`.
    Output {
        port: String,
        test: OutputTest,
    },
    All {
        of: Vec<Predicate>,
    },
    Any {
        of: Vec<Predicate>,
    },
    Not {
        of: Box<Predicate>,
    },
    Always,
}

impl Predicate {
    /// Whether it looks at the resource (anything but output tests).
    pub fn needs_resource(&self) -> bool {
        match self {
            Predicate::Output { .. } | Predicate::Always => false,
            Predicate::All { of } | Predicate::Any { of } => {
                of.iter().any(Predicate::needs_resource)
            }
            Predicate::Not { of } => of.needs_resource(),
            _ => true,
        }
    }

    /// Whether it tests outputs anywhere.
    pub fn tests_outputs(&self) -> bool {
        match self {
            Predicate::Output { .. } => true,
            Predicate::All { of } | Predicate::Any { of } => {
                of.iter().any(Predicate::tests_outputs)
            }
            Predicate::Not { of } => of.tests_outputs(),
            _ => false,
        }
    }

    /// The output ports it tests.
    pub fn output_ports(&self) -> Vec<&str> {
        match self {
            Predicate::Output { port, .. } => vec![port.as_str()],
            Predicate::All { of } | Predicate::Any { of } => {
                of.iter().flat_map(Predicate::output_ports).collect()
            }
            Predicate::Not { of } => of.output_ports(),
            _ => Vec::new(),
        }
    }

    /// Mistakes that make it never mean what it says: an unknown fact source.
    pub fn check(&self) -> Vec<String> {
        match self {
            Predicate::Fact {
                better_than: Some(b),
                ..
            } if FactSource::parse(b).is_none() => {
                vec![format!(
                    "`{b}` isn't a fact source (user, embedded, sidecar, fs, derived, model)"
                )]
            }
            Predicate::All { of } | Predicate::Any { of } => {
                of.iter().flat_map(Predicate::check).collect()
            }
            Predicate::Not { of } => of.check(),
            _ => Vec::new(),
        }
    }
}

fn number(v: &Value) -> Option<f64> {
    v.as_f64()
}

fn same(a: &Value, b: &Value) -> bool {
    match (number(a), number(b)) {
        (Some(x), Some(y)) => x == y,
        _ => a == b,
    }
}

fn folded(v: &Value) -> Option<String> {
    match v {
        Value::String(t) => Some(t.trim().to_lowercase()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

/// `a like b`: text holds b's text whatever the case; a list, any element; an object, a key like it.
fn like(a: &Value, b: &Value) -> bool {
    let Some(want) = folded(b) else {
        return false;
    };
    match a {
        Value::Array(xs) => xs.iter().any(|x| like(x, b)),
        Value::Object(m) => m.keys().any(|k| k.to_lowercase().contains(&want)),
        other => folded(other).is_some_and(|t| t.contains(&want)),
    }
}

/// A fact by its key, or by a dot path into one (`exif.make`: key `exif`, then `make` inside it) when no fact has the
/// whole key.
pub fn fact_at<'a>(
    facts: &'a BTreeMap<String, Fact>,
    key: &str,
) -> Option<(&'a Value, FactSource)> {
    if let Some(f) = facts.get(key) {
        return Some((&f.value, f.source));
    }
    let mut parts = key.split('.');
    let first = parts.next()?;
    let f = facts.get(first)?;
    let mut at = &f.value;
    let mut any = false;
    for p in parts {
        any = true;
        at = match at {
            Value::Object(m) => m.get(p)?,
            Value::Array(xs) => xs.get(p.parse::<usize>().ok()?)?,
            _ => return None,
        };
    }
    any.then_some((at, f.source))
}

/// `a cmp b`, for values in a predicate; numbers compare as numbers, text as text, anything else only
/// by equality.
pub fn compare(a: Option<&Value>, cmp: Cmp, b: &Value) -> bool {
    let present = a.is_some_and(|v| !v.is_null());
    match cmp {
        Cmp::Exists => present,
        Cmp::Missing => !present,
        _ if !present => false,
        _ => {
            let Some(a) = a else { return false };
            match cmp {
                Cmp::Eq => same(a, b),
                Cmp::Ne => !same(a, b),
                Cmp::Lt | Cmp::Le | Cmp::Gt | Cmp::Ge => {
                    let ord = match (number(a), number(b), a.as_str(), b.as_str()) {
                        (Some(x), Some(y), _, _) => x.partial_cmp(&y),
                        (_, _, Some(x), Some(y)) => Some(x.cmp(y)),
                        _ => None,
                    };
                    match ord {
                        Some(o) => match cmp {
                            Cmp::Lt => o.is_lt(),
                            Cmp::Le => o.is_le(),
                            Cmp::Gt => o.is_gt(),
                            _ => o.is_ge(),
                        },
                        None => false,
                    }
                }
                Cmp::In => b.as_array().is_some_and(|xs| xs.iter().any(|x| same(a, x))),
                Cmp::Contains => match (a, b) {
                    (Value::String(s), Value::String(t)) => s.contains(t.as_str()),
                    (Value::Array(xs), t) => xs.iter().any(|x| same(x, t)),
                    (Value::Object(m), Value::String(k)) => m.contains_key(k),
                    _ => false,
                },
                Cmp::Like => like(a, b),
                Cmp::Exists | Cmp::Missing => present,
            }
        }
    }
}

/// A glob: `*` is any run of characters but `/`, `**` any run at all (`a/**/b` also matches `a/b`), `?`
/// one character but `/`. Case matters.
pub fn glob(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (pl, tl) = (p.len(), t.len());
    let w = tl + 1;
    // m[i * w + j]: p[i..] matches t[j..]
    let mut m = vec![false; (pl + 1) * w];
    m[pl * w + tl] = true;
    for i in (0..pl).rev() {
        for j in (0..=tl).rev() {
            let here = if p[i] == '*' && p.get(i + 1) == Some(&'*') {
                let zero_dirs = p.get(i + 2) == Some(&'/') && m[(i + 3) * w + j];
                zero_dirs || m[(i + 2) * w + j] || (j < tl && m[i * w + j + 1])
            } else if p[i] == '*' {
                m[(i + 1) * w + j] || (j < tl && t[j] != '/' && m[i * w + j + 1])
            } else if p[i] == '?' {
                j < tl && t[j] != '/' && m[(i + 1) * w + j + 1]
            } else {
                j < tl && p[i] == t[j] && m[(i + 1) * w + j + 1]
            };
            m[i * w + j] = here;
        }
    }
    m[0]
}

fn ext_norm(e: &str) -> String {
    e.trim_start_matches('.').to_ascii_lowercase()
}

/// The router: which resources a predicate takes, which nodes a resource enters at, which edges carry
/// a value.
pub struct Router;

impl Router {
    /// Whether `p` holds for `r`, with `upstream` the values its output tests look at (none: they fail).
    pub fn matches(p: &Predicate, r: &ResourceView, upstream: Option<&Values>) -> bool {
        match p {
            Predicate::Always => true,
            Predicate::Kind { any } => any.iter().any(|k| k.eq_ignore_ascii_case(&r.kind)),
            Predicate::Mime { glob: g } => r.mime.as_deref().is_some_and(|m| glob(g, m)),
            Predicate::Ext { any } => {
                let Some(e) = r.ext.as_deref() else {
                    return false;
                };
                let e = ext_norm(e);
                any.iter().any(|x| ext_norm(x) == e)
            }
            Predicate::Fact {
                key,
                cmp,
                value,
                better_than,
            } => {
                let floor = better_than.as_deref().and_then(FactSource::parse);
                let fact = fact_at(&r.facts, key)
                    .filter(|(_, source)| floor.is_none_or(|b| source.better_than(b)));
                compare(fact.map(|(v, _)| v), *cmp, value)
            }
            Predicate::Size { cmp, bytes } => {
                let size = r.size.map(Value::from);
                compare(size.as_ref(), *cmp, &Value::from(*bytes))
            }
            Predicate::Path { glob: g } => r.path.as_deref().is_some_and(|path| glob(g, path)),
            Predicate::Collection { id } => r.collections.contains(id),
            Predicate::Output { port, test } => {
                let Some(v) = upstream.and_then(|u| u.get(port)) else {
                    return compare(None, test.cmp, &test.value);
                };
                let at = if test.path.is_empty() {
                    Some(v)
                } else {
                    v.pointer(&test.path)
                };
                compare(at, test.cmp, &test.value)
            }
            Predicate::All { of } => of.iter().all(|q| Router::matches(q, r, upstream)),
            Predicate::Any { of } => of.iter().any(|q| Router::matches(q, r, upstream)),
            Predicate::Not { of } => !Router::matches(of, r, upstream),
        }
    }

    /// The nodes `r` enters a run at: the plan's entry nodes whose step takes it (its `accepts`, and the
    /// kind of each input bound to the resource) and whose `when` holds. The flow's `takes` is checked
    /// before this.
    pub fn entry_nodes<'f>(plan: &'f Plan, r: &ResourceView) -> Vec<&'f str> {
        plan.nodes
            .iter()
            .filter(|n| n.entry && n.takes(r, None))
            .map(|n| n.id.as_str())
            .collect()
    }

    /// Whether `e` carries a value for `r`, given what its `from` node put out.
    pub fn edge_open(e: &Edge, r: &ResourceView, from: &Values) -> bool {
        e.when
            .as_ref()
            .is_none_or(|w| Router::matches(w, r, Some(from)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn globs() {
        assert!(glob("image/*", "image/png"));
        assert!(!glob("image/*", "video/mp4"));
        assert!(glob("*.JPG", "a.JPG"));
        assert!(!glob("*.jpg", "dir/a.jpg"));
        assert!(glob("**/*.jpg", "dir/sub/a.jpg"));
        assert!(glob("/Volumes/**/Rewind/*", "/Volumes/NAS/x/Rewind/f1"));
        assert!(glob("a/**/b", "a/b"));
        assert!(glob("a/**/b", "a/x/y/b"));
        assert!(glob("f?le", "file"));
        assert!(!glob("f?le", "f/le"));
        assert!(glob("", ""));
        assert!(!glob("", "x"));
        assert!(glob("**", "any/thing"));
    }

    #[test]
    fn metadata_conditions() {
        // like: case and spaces don't count; a list (tags) holds one like it
        assert!(compare(
            Some(&json!("Invoice 2026")),
            Cmp::Like,
            &json!(" invoice ")
        ));
        assert!(compare(
            Some(&json!(["urgent", "work"])),
            Cmp::Like,
            &json!("URGENT")
        ));
        assert!(!compare(Some(&json!(["work"])), Cmp::Like, &json!("home")));
        assert!(!compare(None, Cmp::Like, &json!("x")));
        // a dot path into a fact's object
        let mut r = ResourceView::default();
        r.facts.insert(
            "exif".into(),
            Fact {
                value: json!({"make": "Canon", "lens": {"mm": 50}}),
                source: FactSource::Embedded,
            },
        );
        r.facts.insert(
            "tags".into(),
            Fact {
                value: json!(["trip", "family"]),
                source: FactSource::User,
            },
        );
        let p = |v: Value| serde_json::from_value::<Predicate>(v).unwrap();
        assert!(Router::matches(
            &p(json!({"op": "fact", "key": "exif.make", "cmp": "like", "value": "canon"})),
            &r,
            None
        ));
        assert!(Router::matches(
            &p(json!({"op": "fact", "key": "exif.lens.mm", "cmp": "ge", "value": 35})),
            &r,
            None
        ));
        assert!(Router::matches(
            &p(json!({"op": "fact", "key": "exif.iso", "cmp": "missing"})),
            &r,
            None
        ));
        assert!(Router::matches(
            &p(json!({"op": "fact", "key": "tags", "cmp": "contains", "value": "trip"})),
            &r,
            None
        ));
        assert!(!Router::matches(
            &p(
                json!({"op": "fact", "key": "exif.make", "cmp": "eq", "value": "Canon", "better_than": "embedded"})
            ),
            &r,
            None
        ));
    }

    #[test]
    fn comparisons() {
        assert!(compare(Some(&json!(2)), Cmp::Eq, &json!(2.0)));
        assert!(compare(Some(&json!(3)), Cmp::Gt, &json!(2)));
        assert!(compare(Some(&json!("b")), Cmp::Gt, &json!("a")));
        assert!(!compare(Some(&json!("b")), Cmp::Gt, &json!(1)));
        assert!(compare(
            Some(&json!("jpg")),
            Cmp::In,
            &json!(["png", "jpg"])
        ));
        assert!(compare(
            Some(&json!(["speech", "music"])),
            Cmp::Contains,
            &json!("music")
        ));
        assert!(compare(
            Some(&json!("hello world")),
            Cmp::Contains,
            &json!("lo w")
        ));
        assert!(compare(None, Cmp::Missing, &Value::Null));
        assert!(compare(Some(&Value::Null), Cmp::Missing, &Value::Null));
        assert!(!compare(None, Cmp::Eq, &Value::Null));
    }

    #[test]
    fn predicates_parse_as_the_plan_writes_them() {
        let p: Predicate =
            serde_json::from_value(json!({"op": "kind", "any": ["document"]})).unwrap();
        assert_eq!(
            p,
            Predicate::Kind {
                any: vec!["document".into()]
            }
        );
        let p: Predicate =
            serde_json::from_value(json!({"op": "not", "of": {"op": "always"}})).unwrap();
        assert_eq!(
            p,
            Predicate::Not {
                of: Box::new(Predicate::Always)
            }
        );
        let p: Predicate = serde_json::from_value(json!(
            {"op": "output", "port": "tags", "test": {"cmp": "contains", "value": "speech"}}
        ))
        .unwrap();
        assert!(p.tests_outputs() && !p.needs_resource());
    }
}
