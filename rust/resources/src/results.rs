//! Search over every node's results, and a file's analysis view (plan P16; ADR-041).
//!
//! A *result* is one thing a node found in a resource, wherever the core kept it (ADR-033: the core handles each
//! role's output): an item of a derivative's data (a detection, a face, a label, a scene), a line of text it read,
//! or a set of facts. A node needs no UI code for its results to show up: it writes derivatives whose `data` is an
//! object, a list of objects, or `{"items": [...]}`, each object naming what it found with any of
//!
//! - `label` (or `name`, `text`): what it is, the words searched;
//! - `confidence` (or `score`, `conf`), 0..1: how sure the node is;
//! - `t0`, `t1` (seconds), `page`, `box` (`[x, y, w, h]` in 0..1): where, over the derivative's own.
//!
//! Search reads them all, below the display threshold too (each hit says whether it is `below` it); the query takes
//! words and field filters: `node:image.ocr` (the producer's step kind, or its start), `label:car`,
//! `confidence:>0.8` (`>=`, `<`, `<=`, `=`; `80%` is 0.8), `kind:faces` (the derivative's or text's kind, `facts`
//! for facts), `role:extract` (ADR-033's roles; known while the flow runner runs) and `is:image` (the resource's
//! kind), `confirmed:yes` (`no`, `waiting`: what the person said about it, ADR-222; what they said isn't there is left
//! out unless `confirmed:no` asks for it). Values with spaces go in quotes: `label:"red car"`.

use std::collections::BTreeMap;

use fusion_catalogue::Store;
use fusion_config::{PyError, Result};
use fusion_reads::db;
use pycompat::{Dict, Py};

use crate::model::{Kind, Ref};
use crate::read::{self, MAX_LIMIT};
use crate::schema;

/// Where search and the analysis view draw the line by default: results under it are shown dimmed, not dropped.
pub const DEFAULT_THRESHOLD: f64 = 0.5;
/// The most items an analysis view holds (the rest: `more`).
pub const MAX_ANALYSIS: i64 = 5000;
/// The filters a query takes, as they're written.
pub const FIELDS: [&str; 7] = [
    "node",
    "label",
    "confidence",
    "kind",
    "role",
    "is",
    "confirmed",
];
/// What the person can have said about a find.
const CONFIRMED: [&str; 3] = ["yes", "no", "waiting"];

fn s(x: impl Into<String>) -> Py {
    Py::Str(x.into())
}

fn int(i: i64) -> Py {
    Py::Int(i.into())
}

fn value_error(message: impl Into<String>) -> PyError {
    PyError::new("ValueError", message)
}

/// A comparison on confidence.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Cmp {
    Gt,
    Ge,
    Lt,
    Le,
    Eq,
}

impl Cmp {
    fn sql(self) -> &'static str {
        match self {
            Cmp::Gt => ">",
            Cmp::Ge => ">=",
            Cmp::Lt => "<",
            Cmp::Le => "<=",
            Cmp::Eq => "=",
        }
    }
}

/// A results query, read from what the person typed.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Query {
    pub words: Vec<String>,
    pub nodes: Vec<String>,
    pub labels: Vec<String>,
    pub kinds: Vec<String>,
    pub roles: Vec<String>,
    pub is: Vec<Kind>,
    pub confidence: Vec<(Cmp, f64)>,
    pub confirmed: Vec<String>,
}

/// Words, and `"quoted words"` as one.
fn tokens(q: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    for c in q.chars() {
        match c {
            '"' => quoted = !quoted,
            c if c.is_whitespace() && !quoted => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            c => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn confidence_of(text: &str) -> Result<(Cmp, f64)> {
    let t = text.trim();
    let (cmp, rest) = [
        (">=", Cmp::Ge),
        ("<=", Cmp::Le),
        (">", Cmp::Gt),
        ("<", Cmp::Lt),
        ("=", Cmp::Eq),
    ]
    .iter()
    .find_map(|(p, c)| t.strip_prefix(p).map(|r| (*c, r)))
    .unwrap_or((Cmp::Ge, t));
    let (num, pct) = match rest.trim().strip_suffix('%') {
        Some(n) => (n, true),
        None => (rest.trim(), false),
    };
    let n: f64 = num.parse().map_err(|_| {
        value_error(format!(
            "confidence: a number from 0 to 1 (or a percentage), like confidence:>0.8, not {text:?}"
        ))
    })?;
    // (over 1 is a percentage written without its sign)
    let n = if pct || n > 1.0 { n / 100.0 } else { n };
    Ok((cmp, n))
}

/// The query as typed: words and field filters. A word with a colon that isn't a field stays a word (a URL).
pub fn parse(q: &str) -> Result<Query> {
    let mut out = Query::default();
    for t in tokens(q) {
        let Some((field, value)) = t
            .split_once(':')
            .filter(|(f, _)| FIELDS.contains(&pycompat::lower(f).as_str()))
        else {
            out.words.push(t);
            continue;
        };
        let value = value.trim().to_string();
        if value.is_empty() {
            return Err(value_error(format!(
                "{field}: what to look for, like {field}:…"
            )));
        }
        match pycompat::lower(field).as_str() {
            "node" => out.nodes.push(value),
            "label" => out.labels.push(value),
            "kind" => out.kinds.push(pycompat::lower(&value)),
            "role" => {
                let r = fusion_flow::Role::parse(&pycompat::lower(&value)).ok_or_else(|| {
                    value_error(format!(
                        "role: one of {}, not {value:?}",
                        fusion_flow::Role::ALL
                            .iter()
                            .map(|r| r.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    ))
                })?;
                out.roles.push(r.as_str().to_string());
            }
            "is" => out
                .is
                .push(Kind::parse(&pycompat::lower(&value)).ok_or_else(|| {
                    value_error(format!(
                        "is: a kind of resource ({}), not {value:?}",
                        Kind::ALL
                            .iter()
                            .map(|k| k.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    ))
                })?),
            "confirmed" => {
                let v = pycompat::lower(&value);
                if !CONFIRMED.contains(&v.as_str()) {
                    return Err(value_error(format!(
                        "confirmed: yes, no or waiting, not {value:?}"
                    )));
                }
                out.confirmed.push(v);
            }
            _ => out.confidence.push(confidence_of(&value)?),
        }
    }
    Ok(out)
}

/// The role of a producer (`image.ocr@1`), as the running flow runner knows its steps; None without one.
pub fn role_of(producer: &str) -> Option<&'static str> {
    fusion_flow::runner()?
        .role_of(producer)
        .map(fusion_flow::Role::as_str)
}

/// The step kind of a producer: `image.ocr@1` -> `image.ocr`.
pub fn node_of(producer: &str) -> &str {
    producer.split_once('@').map_or(producer, |(k, _)| k)
}

/// `%text%` for LIKE (with `ESCAPE '\'`).
fn like(text: &str) -> String {
    format!("%{}%", escaped(text))
}

pub(crate) fn escaped(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        if matches!(c, '%' | '_' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// The producers a role filter keeps: every producer the catalogue holds, by the runner's roles.
fn producers_in_roles(st: &Store, roles: &[String]) -> Result<Vec<String>> {
    let runner = fusion_flow::runner().ok_or_else(|| {
        value_error("role: the nodes' roles are known while the flow runner runs (it's off, or the API isn't alone)")
    })?;
    let all = db::all(
        st,
        "SELECT DISTINCT producer FROM derivatives UNION SELECT DISTINCT producer FROM resource_facts",
        &[],
    )?;
    Ok(all
        .iter()
        .map(|r| db::at(r, "producer").to_str())
        .filter(|p| {
            runner
                .role_of(p)
                .is_some_and(|r| roles.iter().any(|x| x == r.as_str()))
        })
        .collect())
}

/// `col LIKE 'node%'` for each node filter, OR'd; and the producers a role filter keeps.
fn producer_sql(col: &str, q: &Query, roles: Option<&[String]>, params: &mut Vec<Py>) -> String {
    let mut parts = Vec::new();
    if !q.nodes.is_empty() {
        let mut ors = Vec::new();
        for n in &q.nodes {
            ors.push(format!("{col} LIKE ? ESCAPE '\\'"));
            params.push(s(format!("{}%", escaped(n))));
        }
        parts.push(format!("({})", ors.join(" OR ")));
    }
    if let Some(r) = roles {
        if r.is_empty() {
            parts.push("0".into());
        } else {
            parts.push(format!("{col} IN ({})", db::marks(r.len())));
            params.extend(r.iter().map(|p| s(p.clone())));
        }
    }
    if parts.is_empty() {
        "1".into()
    } else {
        parts.join(" AND ")
    }
}

fn in_list(col: &str, values: &[&str], params: &mut Vec<Py>) -> String {
    if values.is_empty() {
        return "1".into();
    }
    params.extend(values.iter().map(|v| s(*v)));
    format!("{col} IN ({})", db::marks(values.len()))
}

fn confidence_sql(col: &str, q: &Query, params: &mut Vec<Py>) -> String {
    if q.confidence.is_empty() {
        return "1".into();
    }
    q.confidence
        .iter()
        .map(|(c, n)| {
            params.push(Py::Float(*n));
            format!("{col} {} ?", c.sql())
        })
        .collect::<Vec<_>>()
        .join(" AND ")
}

/// Every word in one of these columns (LIKE, each word on its own).
fn words_sql(cols: &[&str], words: &[String], params: &mut Vec<Py>) -> String {
    if words.is_empty() {
        return "1".into();
    }
    words
        .iter()
        .map(|w| {
            // (a dotted letter of Punjabi or Hindi is written two ways)
            let spellings: Vec<String> = std::iter::once(w.clone())
                .chain(pycompat::other_spelling(w))
                .collect();
            let ors: Vec<String> = cols
                .iter()
                .flat_map(|c| spellings.iter().map(move |t| (c, t)))
                .map(|(c, t)| {
                    params.push(s(like(t)));
                    format!("{c} LIKE ? ESCAPE '\\'")
                })
                .collect();
            format!("({})", ors.join(" OR "))
        })
        .collect::<Vec<_>>()
        .join(" AND ")
}

/// A derivative's data as rows of items: a list as itself, an object's `items` or the object, text as `{text}`,
/// none as one empty item.
const ITEMS: &str = "json_each(CASE WHEN d.data IS NULL THEN '[{}]' WHEN json_valid(d.data) THEN \
    (CASE json_type(d.data) WHEN 'array' THEN d.data WHEN 'object' THEN \
    (CASE json_type(d.data, '$.items') WHEN 'array' THEN json_extract(d.data, '$.items') \
    ELSE json_array(json(d.data)) END) WHEN 'text' THEN json_array(json_object('text', json_extract(d.data, '$'))) \
    ELSE json_array(json_object()) END) \
    ELSE json_array(json_object('text', d.data)) END) j";
const LABEL: &str = "COALESCE(json_extract(j.value, '$.label'), json_extract(j.value, '$.name'), \
    json_extract(j.value, '$.text'))";
const CONF: &str = "COALESCE(json_extract(j.value, '$.confidence'), json_extract(j.value, '$.score'), \
    json_extract(j.value, '$.conf'))";

/// Where the results are looked for.
#[derive(Debug, Clone, Copy, Default)]
struct Narrow {
    /// One resource's.
    resource: Option<i64>,
}

/// A value of a result as text.
fn field(v: &Py, k: &str) -> String {
    match fusion_reads::py::get_or_none(v, k) {
        Py::None => String::new(),
        x => x.to_str(),
    }
}

fn number(v: &Py) -> Option<f64> {
    fusion_reads::py::number(v)
}

/// Stored JSON read back (a box, an item).
fn stored(v: &Py) -> Py {
    match v {
        Py::Str(t) => match pycompat::json_loads(t) {
            Ok(j @ (Py::Dict(_) | Py::List(_))) => j,
            _ => v.clone(),
        },
        other => other.clone(),
    }
}

fn hit_head(d: &mut Dict, row: &Dict, threshold: f64) {
    let rid = db::i(db::at(row, "rid")).unwrap_or(0);
    let mid = db::i(db::at(row, "media_id"));
    let r = match mid {
        Some(m) => Ref::Media(m),
        None => Ref::Resource(rid),
    };
    let either = |a: &str, b: &str| match db::at(row, a) {
        Py::None => db::at(row, b).clone(),
        v => v.clone(),
    };
    db::set(d, "ref", s(r.to_string()));
    db::set(d, "resource_id", int(rid));
    db::set(d, "media_id", mid.map_or(Py::None, int));
    db::set(d, "resource_kind", db::at(row, "rkind").clone());
    db::set(d, "name", either("mname", "name"));
    db::set(d, "title", either("mtitle", "title"));
    let producer = db::at(row, "producer").clone();
    let p = producer.str_value().unwrap_or("").to_string();
    db::set(
        d,
        "node",
        if p.is_empty() {
            Py::None
        } else {
            s(node_of(&p))
        },
    );
    db::set(d, "producer", producer);
    db::set(d, "role", role_of(&p).map_or(Py::None, s));
    let conf = number(db::at(row, "conf"));
    db::set(d, "confidence", conf.map_or(Py::None, Py::Float));
    db::set(d, "below", Py::Bool(conf.is_some_and(|c| c < threshold)));
}

const HEAD: &str =
    "r.id AS rid, r.media_id, r.kind AS rkind, r.name, r.title, m.name AS mname, m.title AS mtitle";

/// What the person said about an item of a derivative (`fusion_confirm`'s finds).
const SAID: &str =
    "(SELECT c.state FROM confirm_finds c WHERE c.derivative_id = d.id AND c.item = j.key LIMIT 1)";

/// Whether anything was ever asked about: a catalogue from before has no such table.
fn asked(st: &Store) -> Result<bool> {
    Ok(db::one(
        st,
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'confirm_finds'",
        &[],
    )?
    .is_some())
}

fn derivative_hits(
    st: &Store,
    q: &Query,
    roles: Option<&[String]>,
    narrow: Narrow,
    threshold: f64,
    limit: i64,
) -> Result<Vec<Py>> {
    if q.kinds.iter().all(|k| k == "facts") && !q.kinds.is_empty() {
        return Ok(Vec::new());
    }
    let mut params = Vec::new();
    let mut wheres = vec!["json_type(j.value) = 'object'".to_string()];
    if let Some(rid) = narrow.resource {
        wheres.push("d.resource_id = ?".into());
        params.push(int(rid));
    }
    wheres.push(producer_sql("d.producer", q, roles, &mut params));
    let kinds: Vec<&str> = q.kinds.iter().map(String::as_str).collect();
    wheres.push(in_list("d.kind", &kinds, &mut params));
    let is: Vec<&str> = q.is.iter().map(|k| k.as_str()).collect();
    wheres.push(in_list("r.kind", &is, &mut params));
    for l in &q.labels {
        wheres.push(format!("{LABEL} LIKE ? ESCAPE '\\'"));
        params.push(s(like(l)));
    }
    wheres.push(confidence_sql(CONF, q, &mut params));
    wheres.push(words_sql(&[LABEL], &q.words, &mut params));
    let said = if asked(st)? { SAID } else { "NULL" };
    if q.confirmed.is_empty() {
        // (a file's own analysis shows everything its nodes said)
        if narrow.resource.is_none() {
            wheres.push(format!("{said} IS NOT 'no'"));
        }
    } else {
        let want: Vec<&str> = q.confirmed.iter().map(String::as_str).collect();
        wheres.push(in_list(said, &want, &mut params));
    }
    params.push(int(limit));
    let rows = db::all(
        st,
        &format!(
            "SELECT {HEAD}, d.id AS did, d.kind AS dkind, d.producer, d.parent_id, d.file, d.mime, \
             COALESCE(json_extract(j.value, '$.t0'), d.t0) AS t0, COALESCE(json_extract(j.value, '$.t1'), d.t1) AS t1, \
             COALESCE(json_extract(j.value, '$.page'), d.page) AS page, \
             COALESCE(json_extract(j.value, '$.box'), d.box) AS box, j.key AS ikey, {LABEL} AS label, {CONF} AS conf, {said} AS said \
             FROM derivatives d JOIN resources r ON r.id = d.resource_id LEFT JOIN media m ON m.id = r.media_id, {ITEMS} \
             WHERE r.state != 'trashed' AND {} ORDER BY ({CONF}) IS NULL, ({CONF}) DESC, d.resource_id, d.t0, d.id, j.key LIMIT ?",
            wheres.join(" AND ")
        ),
        &params,
    )?;
    Ok(rows
        .iter()
        .map(|row| {
            let mut d = Dict::new();
            db::set(&mut d, "source", s("derivative"));
            hit_head(&mut d, row, threshold);
            db::set(&mut d, "kind", db::at(row, "dkind").clone());
            db::set(&mut d, "derivative_id", db::at(row, "did").clone());
            db::set(&mut d, "item", db::at(row, "ikey").clone());
            db::set(&mut d, "label", db::at(row, "label").clone());
            for k in ["t0", "t1", "page", "parent_id"] {
                db::set(&mut d, k, db::at(row, k).clone());
            }
            db::set(&mut d, "box", stored(db::at(row, "box")));
            db::set(&mut d, "confirmed", db::at(row, "said").clone());
            let rref = db::at(&d, "ref").to_str();
            let url = match db::at(row, "file") {
                Py::None => Py::None,
                _ => s(format!(
                    "/api/resources/{rref}/derivatives/{}/file",
                    db::at(row, "did").to_str()
                )),
            };
            db::set(&mut d, "url", url);
            Py::Dict(d)
        })
        .collect())
}

fn text_hits(
    st: &Store,
    q: &Query,
    roles: Option<&[String]>,
    narrow: Narrow,
    threshold: f64,
    limit: i64,
) -> Result<Vec<Py>> {
    // text has no confidence of its own, nor facts' kind, and is never asked about
    if !q.confirmed.is_empty()
        || !q.confidence.is_empty()
        || (!q.kinds.is_empty() && q.kinds.iter().all(|k| k == "facts"))
    {
        return Ok(Vec::new());
    }
    let mut params = Vec::new();
    let mut wheres = vec!["1".to_string()];
    if let Some(rid) = narrow.resource {
        wheres.push("t.resource_id = ?".into());
        params.push(int(rid));
    }
    if !q.nodes.is_empty() || roles.is_some() {
        wheres.push(producer_sql("d.producer", q, roles, &mut params));
    }
    let kinds: Vec<&str> = q.kinds.iter().map(String::as_str).collect();
    wheres.push(in_list("t.kind", &kinds, &mut params));
    let is: Vec<&str> = q.is.iter().map(|k| k.as_str()).collect();
    wheres.push(in_list("r.kind", &is, &mut params));
    for l in &q.labels {
        wheres.push("t.kind = 'label' AND t.text LIKE ? ESCAPE '\\'".into());
        params.push(s(like(l)));
    }
    wheres.push(words_sql(&["t.text"], &q.words, &mut params));
    params.push(int(limit));
    let rows = db::all(
        st,
        &format!(
            "SELECT {HEAD}, t.id AS tid, t.kind AS tkind, t.t0, t.page, t.text, t.derivative_id, d.producer, \
             NULL AS conf FROM resource_text t JOIN resources r ON r.id = t.resource_id \
             LEFT JOIN media m ON m.id = r.media_id LEFT JOIN derivatives d ON d.id = t.derivative_id \
             WHERE r.state != 'trashed' AND {} ORDER BY t.resource_id, t.t0, t.page, t.id LIMIT ?",
            wheres.join(" AND ")
        ),
        &params,
    )?;
    Ok(rows
        .iter()
        .map(|row| {
            let mut d = Dict::new();
            db::set(&mut d, "source", s("text"));
            hit_head(&mut d, row, threshold);
            db::set(&mut d, "kind", db::at(row, "tkind").clone());
            db::set(&mut d, "text_id", db::at(row, "tid").clone());
            db::set(
                &mut d,
                "derivative_id",
                db::at(row, "derivative_id").clone(),
            );
            let text = db::at(row, "text").to_str();
            let label = if db::at(row, "tkind").to_str() == "label" {
                s(text.clone())
            } else {
                Py::None
            };
            db::set(&mut d, "label", label);
            db::set(
                &mut d,
                "snippet",
                s(text.chars().take(200).collect::<String>()),
            );
            for k in ["t0", "page"] {
                db::set(&mut d, k, db::at(row, k).clone());
            }
            Py::Dict(d)
        })
        .collect())
}

fn fact_hits(
    st: &Store,
    q: &Query,
    roles: Option<&[String]>,
    narrow: Narrow,
    threshold: f64,
    limit: i64,
) -> Result<Vec<Py>> {
    if !q.labels.is_empty()
        || !q.confirmed.is_empty()
        || (!q.kinds.is_empty() && !q.kinds.iter().any(|k| k == "facts"))
    {
        return Ok(Vec::new());
    }
    let mut params = Vec::new();
    let mut wheres = vec!["1".to_string()];
    if let Some(rid) = narrow.resource {
        wheres.push("f.resource_id = ?".into());
        params.push(int(rid));
    }
    wheres.push(producer_sql("f.producer", q, roles, &mut params));
    let is: Vec<&str> = q.is.iter().map(|k| k.as_str()).collect();
    wheres.push(in_list("r.kind", &is, &mut params));
    wheres.push(confidence_sql("f.confidence", q, &mut params));
    wheres.push(words_sql(&["f.data"], &q.words, &mut params));
    params.push(int(limit));
    let rows = db::all(
        st,
        &format!(
            "SELECT {HEAD}, f.source, f.producer, f.data, f.confidence AS conf, f.at FROM resource_facts f \
             JOIN resources r ON r.id = f.resource_id LEFT JOIN media m ON m.id = r.media_id \
             WHERE r.state != 'trashed' AND {} ORDER BY f.confidence IS NULL, f.confidence DESC, f.resource_id, f.producer LIMIT ?",
            wheres.join(" AND ")
        ),
        &params,
    )?;
    Ok(rows
        .iter()
        .map(|row| {
            let mut d = Dict::new();
            db::set(&mut d, "source", s("facts"));
            hit_head(&mut d, row, threshold);
            db::set(&mut d, "kind", s("facts"));
            db::set(&mut d, "fact_source", db::at(row, "source").clone());
            db::set(&mut d, "data", stored(db::at(row, "data")));
            db::set(&mut d, "label", Py::None);
            Py::Dict(d)
        })
        .collect())
}

fn all_hits(
    st: &Store,
    q: &Query,
    narrow: Narrow,
    threshold: f64,
    limit: i64,
) -> Result<(Vec<Py>, bool)> {
    let roles = if q.roles.is_empty() {
        None
    } else {
        Some(producers_in_roles(st, &q.roles)?)
    };
    let roles = roles.as_deref();
    // one more than asked, to say whether there's more
    let want = limit + 1;
    let mut hits = derivative_hits(st, q, roles, narrow, threshold, want)?;
    let here = schema::here(st)?;
    if (hits.len() as i64) < want && here.has(2) {
        let left = want - hits.len() as i64;
        hits.extend(text_hits(st, q, roles, narrow, threshold, left)?);
    }
    if (hits.len() as i64) < want {
        let left = want - hits.len() as i64;
        hits.extend(fact_hits(st, q, roles, narrow, threshold, left)?);
    }
    let more = hits.len() as i64 > limit;
    hits.truncate(limit as usize);
    Ok((hits, more))
}

/// `GET /api/resources/results`: every node's results matching the query (words and field filters), below the
/// threshold too; `of` keeps them to one resource.
pub fn search(st: &Store, q: &str, of: Option<Ref>, threshold: f64, limit: i64) -> Result<Py> {
    let query = parse(q)?;
    let limit = limit.clamp(1, MAX_LIMIT);
    let here = schema::here(st)?;
    let mut narrow = Narrow::default();
    let mut nothing = !here.present();
    if let Some(r) = of {
        let found = read::resolve(st, &here, r)?;
        match found.resource_id {
            Some(rid) => narrow.resource = Some(rid),
            None => nothing = true,
        }
    }
    let (hits, more) = if nothing {
        (Vec::new(), false)
    } else {
        all_hits(st, &query, narrow, threshold, limit)?
    };
    let mut out = Dict::new();
    db::set(&mut out, "query", s(q.trim()));
    db::set(&mut out, "threshold", Py::Float(threshold));
    db::set(&mut out, "hits", Py::List(hits));
    db::set(&mut out, "more", Py::Bool(more));
    db::set(
        &mut out,
        "fields",
        Py::List(FIELDS.iter().map(|f| s(*f)).collect()),
    );
    Ok(Py::Dict(out))
}

/// One resource's items of these kinds of derivative, the surest first.
pub(crate) fn of_kinds(st: &Store, rid: i64, kinds: &[&str], limit: i64) -> Result<Vec<Py>> {
    let q = Query {
        kinds: kinds.iter().map(|k| (*k).to_string()).collect(),
        ..Query::default()
    };
    let narrow = Narrow {
        resource: Some(rid),
    };
    derivative_hits(st, &q, None, narrow, DEFAULT_THRESHOLD, limit)
}

/// The pictures boxes are drawn on (a video's keyframes), in the order they were made: each with its time, page and
/// file.
pub(crate) fn frames(st: &Store, r: Ref, rid: i64, ids: &[i64]) -> Result<Vec<Py>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let rows = db::all(
        st,
        "SELECT id, kind, t0, page, file, mime FROM derivatives WHERE resource_id = ? AND id IN \
         (SELECT value FROM json_each(?)) ORDER BY id",
        &[int(rid), s(db::ids_json(ids))],
    )?;
    Ok(rows
        .iter()
        .map(|row| {
            let mut d = Dict::new();
            for k in ["id", "kind", "t0", "page", "mime"] {
                db::set(&mut d, k, db::at(row, k).clone());
            }
            let url = match db::at(row, "file") {
                Py::None => Py::None,
                _ => s(format!(
                    "/api/resources/{r}/derivatives/{}/file",
                    db::at(row, "id").to_str()
                )),
            };
            db::set(&mut d, "url", url);
            Py::Dict(d)
        })
        .collect())
}

/// `GET /api/resources/{id}/analysis`: a resource's results as the analysis view draws them: a lane per node (its
/// items with times, pages, boxes, labels and confidence), the frames boxes sit on, each node's facts, and for a
/// recording its sound events (the transcript's line tags).
pub fn analysis(st: &Store, r: Ref, threshold: f64) -> Result<Py> {
    let here = schema::here(st)?;
    let found = read::resolve(st, &here, r)?;
    let mut lanes: BTreeMap<String, (Vec<Py>, Vec<String>)> = BTreeMap::new();
    let mut facts: BTreeMap<String, Vec<Py>> = BTreeMap::new();
    let mut more = false;
    let mut drawn_on = Vec::new();
    if let Some(rid) = found.resource_id {
        let narrow = Narrow {
            resource: Some(rid),
        };
        let q = Query::default();
        let mut items = derivative_hits(st, &q, None, narrow, threshold, MAX_ANALYSIS + 1)?;
        more = items.len() as i64 > MAX_ANALYSIS;
        items.truncate(MAX_ANALYSIS as usize);
        for it in items {
            let producer = field(&it, "producer");
            let kind = field(&it, "kind");
            let lane = lanes.entry(producer).or_default();
            if !lane.1.contains(&kind) {
                lane.1.push(kind);
            }
            lane.0.push(it);
        }
        // the frames boxes are drawn on: each boxed item's parent, when it has a file
        let parents: Vec<i64> = lanes
            .values()
            .flat_map(|(items, _)| items.iter())
            .filter(|it| !matches!(fusion_reads::py::get_or_none(it, "box"), Py::None))
            .filter_map(|it| db::i(fusion_reads::py::get_or_none(it, "parent_id")))
            .collect();
        drawn_on = frames(st, r, rid, &parents)?;
        for f in crate::model::facts(st, rid)? {
            facts.entry(field(&f, "producer")).or_default().push(f);
        }
    }
    let mut out_lanes: Vec<Py> = lanes
        .into_iter()
        .map(|(producer, (items, kinds))| {
            let mut d = Dict::new();
            db::set(&mut d, "node", s(node_of(&producer)));
            db::set(&mut d, "role", role_of(&producer).map_or(Py::None, s));
            db::set(&mut d, "producer", s(producer));
            db::set(
                &mut d,
                "kinds",
                Py::List(kinds.into_iter().map(s).collect()),
            );
            db::set(&mut d, "count", int(items.len() as i64));
            db::set(&mut d, "items", Py::List(items));
            Py::Dict(d)
        })
        .collect();
    if let Some(mid) = found.media_id {
        let events = sound_events(st, mid)?;
        if !events.is_empty() {
            let mut d = Dict::new();
            db::set(&mut d, "node", s("transcribe"));
            db::set(&mut d, "role", s("extract"));
            db::set(&mut d, "producer", s("transcript:events"));
            db::set(&mut d, "kinds", Py::List(vec![s("sound_events")]));
            db::set(&mut d, "count", int(events.len() as i64));
            db::set(&mut d, "items", Py::List(events));
            out_lanes.push(Py::Dict(d));
        }
    }
    let duration = match found.media_id {
        Some(mid) => db::scalar(st, "SELECT duration FROM media WHERE id = ?", &[int(mid)])?,
        None => db::scalar(
            st,
            "SELECT duration FROM resources WHERE id = ?",
            &[int(found.resource_id.unwrap_or(0))],
        )?,
    };
    let mut out = Dict::new();
    db::set(&mut out, "resource", s(r.to_string()));
    db::set(&mut out, "duration", duration);
    db::set(&mut out, "threshold", Py::Float(threshold));
    db::set(&mut out, "lanes", Py::List(out_lanes));
    db::set(&mut out, "frames", Py::List(drawn_on));
    let facts: Vec<Py> = facts
        .into_iter()
        .map(|(producer, list)| {
            let mut d = Dict::new();
            db::set(&mut d, "node", s(node_of(&producer)));
            db::set(&mut d, "role", role_of(&producer).map_or(Py::None, s));
            db::set(&mut d, "producer", s(producer));
            db::set(&mut d, "facts", Py::List(list));
            Py::Dict(d)
        })
        .collect();
    db::set(&mut out, "facts", Py::List(facts));
    db::set(&mut out, "more", Py::Bool(more));
    Ok(Py::Dict(out))
}

/// A recording's sound events (SenseVoice's line tags: laughter, applause, music…), one item per event on a line.
fn sound_events(st: &Store, media_id: i64) -> Result<Vec<Py>> {
    let has = db::one(
        st,
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'line_tags'",
        &[],
    )?
    .is_some();
    if !has {
        return Ok(Vec::new());
    }
    let rows = db::all(
        st,
        "SELECT s.idx, s.t0, s.t1, lt.events FROM line_tags lt JOIN segments s ON s.media_id = lt.media_id \
         AND s.idx = lt.idx WHERE lt.media_id = ? AND lt.events IS NOT NULL AND lt.events NOT IN ('', '[]') \
         ORDER BY s.t0",
        &[int(media_id)],
    )?;
    let mut out = Vec::new();
    for row in rows {
        let events = match db::loads(db::at(&row, "events")) {
            Some(Py::List(l)) => l,
            _ => continue,
        };
        for e in events {
            let mut d = Dict::new();
            db::set(&mut d, "source", s("line"));
            db::set(&mut d, "kind", s("sound_event"));
            db::set(&mut d, "label", s(e.to_str()));
            db::set(&mut d, "line", db::at(&row, "idx").clone());
            db::set(&mut d, "t0", db::at(&row, "t0").clone());
            db::set(&mut d, "t1", db::at(&row, "t1").clone());
            db::set(&mut d, "confidence", Py::None);
            db::set(&mut d, "below", Py::Bool(false));
            out.push(Py::Dict(d));
        }
    }
    Ok(out)
}
