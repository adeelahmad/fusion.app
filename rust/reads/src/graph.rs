//! pytts/graph.py, the knowledge graph as it is read: its views at every scope (who talks with
//! whom, what they mention, relations, metadata), one node in full, search, the names said in many
//! recordings, the status, and the view as GraphML, CSV or Mermaid. Your edits are graph_edit.rs;
//! the build from a recording's lines is graph_build.rs.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::{Arc, LazyLock, Mutex};

use fusion_catalogue::Store;
use fusion_config::{PyError, Result};
use indexmap::IndexMap;
use pycompat::{Dict, Py};

use crate::db::{self, at, i, set};
use crate::dbpedia::key;
use crate::py::{dict, int, list, s, str_or_empty};

pub const TYPES: [&str; 9] = [
    "Person",
    "Organization",
    "Location",
    "Event",
    "Date",
    "Product",
    "Project",
    "Concept",
    "Other",
];

/// The type of the graph a person means by a word: its own name, one or many, or an everyday word for it ("city",
/// "companies", "people"). None: no type of the graph.
pub fn type_named(word: &str) -> Option<&'static str> {
    const SAID: [(&str, &str); 9] = [
        (
            "Person",
            "people who human individual contact man woman friend speaker voice name",
        ),
        (
            "Organization",
            "organisation org company business firm employer shop store school university college bank hospital charity \
             agency institution team club government department",
        ),
        (
            "Location",
            "place where city town village country state province region area street road address suburb venue building park \
             river mountain location geo",
        ),
        (
            "Event",
            "meeting conference party wedding festival trip holiday occasion incident match",
        ),
        ("Date", "day month year time when"),
        (
            "Product",
            "tool app application software device brand model item object thing vehicle car food book film movie song",
        ),
        ("Project", "initiative programme program task work"),
        ("Concept", "topic subject idea theme term field skill"),
        ("Other", "misc miscellaneous unknown"),
    ];
    let w = key(word);
    let is = |known: &str| {
        w == known
            || w == format!("{known}s")
            || w == format!("{known}es")
            || known
                .strip_suffix('y')
                .is_some_and(|k| w == format!("{k}ies"))
    };
    SAID.iter()
        .find(|(t, _)| is(&key(t)))
        .or_else(|| {
            SAID.iter()
                .find(|(_, words)| words.split_whitespace().any(is))
        })
        .map(|(t, _)| *t)
}

pub const REC_IDS_MAX: usize = 400;
pub const RULES: [&str; 7] = [
    "recordings",
    "owner",
    "listed",
    "type_words",
    "calendar",
    "short",
    "min_recs",
];
pub const TYPE_WORDS: [&str; 25] = [
    "entity",
    "concept",
    "person",
    "organization",
    "organisation",
    "location",
    "place",
    "product",
    "tool",
    "product/tool",
    "project",
    "event",
    "document",
    "node",
    "people",
    "thing",
    "date",
    "recording",
    "voice",
    "speaker",
    "other",
    "unknown",
    "idea",
    "occasion",
    "name",
];
pub const CALENDAR: [&str; 32] = [
    "monday",
    "tuesday",
    "wednesday",
    "thursday",
    "friday",
    "saturday",
    "sunday",
    "january",
    "february",
    "march",
    "april",
    "may",
    "june",
    "july",
    "august",
    "september",
    "october",
    "november",
    "december",
    "peer",
    "pir",
    "somvar",
    "mangal",
    "budh",
    "jumeraat",
    "jumerat",
    "jumma",
    "juma",
    "hafta",
    "itwar",
    "itwaar",
    "ithwar",
];

/// `META_HOW`: how a recording's metadata names something, as a link of the map says it.
pub fn meta_how(how: &str) -> &str {
    match how {
        "recorded on" | "dated" => "on",
        "recorded at" => "at",
        "about" | "person" => "about",
        "creator" => "made",
        "contributor" => "took part",
        other => other,
    }
}

pub fn now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}

/// `int(v)`, with the exception Python raises.
pub fn int_of(v: &Py) -> Result<i64> {
    crate::py::py_int(v).map_err(|e| match e.split_once(": ") {
        Some(("TypeError", m)) => PyError::new("TypeError", m),
        Some(("OverflowError", m)) => PyError::new("OverflowError", m),
        Some(("ValueError", m)) => PyError::new("ValueError", m),
        _ => PyError::new("ValueError", e.clone()),
    })
}

/// `int(text)` of a str.
pub fn int_str(t: &str) -> Result<i64> {
    int_of(&s(t))
}

static READY: LazyLock<Mutex<HashSet<u64>>> = LazyLock::new(|| Mutex::new(HashSet::new()));

/// `ensure(store)`: the triggers that mark a recording's graph out of date when its lines, speakers
/// or metadata change.
pub fn ensure(st: &Store) -> Result<()> {
    let mut ready = READY.lock().unwrap_or_else(|e| e.into_inner());
    if ready.contains(&st.id) {
        return Ok(());
    }
    let script: Vec<String> = [
        ("seg_i", "INSERT ON segments", "NEW.media_id"),
        ("seg_u", "UPDATE OF text, speaker ON segments", "NEW.media_id"),
        ("seg_d", "DELETE ON segments", "OLD.media_id"),
        ("spk_i", "INSERT ON speakers", "NEW.media_id"),
        ("fv_i", "INSERT ON field_values", "NEW.media_id"),
        ("fv_u", "UPDATE ON field_values", "NEW.media_id"),
        ("fv_d", "DELETE ON field_values", "OLD.media_id"),
        ("media_u", "UPDATE OF title, dated, descriptive ON media", "NEW.id"),
    ]
    .iter()
    .map(|(name, when, r)| {
        format!(
            "CREATE TRIGGER IF NOT EXISTS kg_dirty_{name} AFTER {when} BEGIN UPDATE kg_files SET dirty = 1 \
             WHERE media_id = {r} AND dirty = 0; END;"
        )
    })
    .collect();
    // an older catalogue without one of those columns: rebuilt on demand instead
    let _ = st.with(|d| d.executescript(&script.join("\n")));
    ready.insert(st.id);
    Ok(())
}

/// `_stem(name)`: a file's name without its extension.
pub fn stem(name: &str) -> String {
    match name.rfind('.') {
        Some(p) => name[..p].to_string(),
        None => name.to_string(),
    }
}

/// `_stem(v or "")` of a value.
pub fn stem_of(v: &Py) -> String {
    stem(&str_or_empty(v))
}

/// `str(v)` (an f-string's value).
pub fn pstr(v: &Py) -> String {
    match v {
        Py::Str(t) => t.clone(),
        other => other.to_str(),
    }
}

/// `owner_key(name)`: letters and digits only, lower case.
pub fn owner_key(name: &str) -> String {
    pycompat::lower(name)
        .chars()
        .filter(|c| pycompat::is_word(*c) && *c != '_')
        .collect()
}

/// `",".join("?" * n)`.
pub fn qs(n: usize) -> String {
    vec!["?"; n].join(",")
}

pub(crate) fn in_(col: &str, media: Option<&[i64]>) -> (String, Vec<Py>) {
    match media {
        None => ("1".into(), Vec::new()),
        Some(m) => (
            format!("{col} IN (SELECT value FROM json_each(?))"),
            vec![s(db::ids_json(m))],
        ),
    }
}

fn ids_of(rows: &[Dict], k: &str) -> Vec<i64> {
    rows.iter().filter_map(|r| i(at(r, k))).collect()
}

/// `scope_media(store, scope, ref, date_from, date_to)`: the recordings a scope covers (None: all).
pub fn scope_media(
    st: &Arc<Store>,
    scope: &str,
    ref_: &Py,
    date_from: Option<f64>,
    date_to: Option<f64>,
) -> Result<Option<Vec<i64>>> {
    let mut ids: Option<Vec<i64>> = match scope {
        "file" => Some(vec![int_of(ref_)?]),
        "collection" => {
            let cid = crate::collect::resolve(st, ref_)?;
            crate::collect::ensure_fresh(st, Some(cid))?;
            Some(crate::collect::member_ids(st, cid)?)
        }
        "voice" | "person" => {
            let vid = voice_id(st, ref_)?;
            Some(ids_of(
                &db::all(
                    st,
                    "SELECT media_id FROM speakers WHERE voice_id = ? UNION SELECT v.media_id FROM kg_evidence v JOIN kg_entities e \
                     ON e.id = v.entity_id WHERE e.voice_id = ?",
                    &[int(vid), int(vid)],
                )?,
                "media_id",
            ))
        }
        _ => None,
    };
    if date_from.is_some() || date_to.is_some() {
        let lo = date_from.filter(|x| *x != 0.0).unwrap_or(0.0);
        let hi = date_to.filter(|x| *x != 0.0).unwrap_or(1e12);
        let (w, mut args) = in_("id", ids.as_deref());
        args.extend([Py::Float(lo), Py::Float(hi)]);
        ids = Some(ids_of(
            &db::all(
                st,
                &format!("SELECT id FROM media WHERE {w} AND dated BETWEEN ? AND ?"),
                &args,
            )?,
            "id",
        ));
    }
    Ok(ids)
}

/// `voice_id(store, ref)`: a voice by id or by name.
pub fn voice_id(st: &Store, ref_: &Py) -> Result<i64> {
    let row = match ref_ {
        Py::Int(_) | Py::Bool(_) => db::one(
            st,
            "SELECT id FROM voices WHERE id = ?",
            &[int(int_of(ref_)?)],
        )?,
        Py::Str(t) if pycompat::str_is_digit(t) => db::one(
            st,
            "SELECT id FROM voices WHERE id = ?",
            &[int(int_str(t)?)],
        )?,
        other => db::one(
            st,
            "SELECT id FROM voices WHERE name = ? COLLATE NOCASE",
            &[s(pstr(other))],
        )?,
    };
    match row.and_then(|r| i(at(&r, "id"))) {
        Some(v) => Ok(v),
        None => Err(db::lookup_error(format!(
            "no voice {}",
            match ref_ {
                Py::Str(t) => pycompat::str_repr(t),
                other => other.repr(),
            }
        ))),
    }
}

// --------------------------------------------------------------------------- the view

/// A node of the map, its fields as the original's dict has them.
#[derive(Debug, Clone)]
pub struct Node {
    pub id: String,
    /// None: no link yet (the original's int 0).
    pub weight: Option<f64>,
    pub kind: &'static str,
    pub name: Py,
    pub typ: Py,
    pub named: Option<bool>,
    pub voice_id: Option<Py>,
    pub media_id: Option<Py>,
    pub dated: Option<Py>,
    pub entity_id: Option<i64>,
    pub uri: Py,
    pub value: Py,
    pub mentions: Option<i64>,
    pub recs: i64,
    pub first: Py,
    pub last: Py,
    pub links: i64,
    pub group: Py,
    pub rec_ids: Vec<i64>,
}

impl Node {
    fn new(id: &str, kind: &'static str, name: Py, typ: Py) -> Node {
        Node {
            id: id.into(),
            weight: None,
            kind,
            name,
            typ,
            named: None,
            voice_id: None,
            media_id: None,
            dated: None,
            entity_id: None,
            uri: Py::None,
            value: Py::None,
            mentions: None,
            recs: 0,
            first: Py::None,
            last: Py::None,
            links: 0,
            group: Py::None,
            rec_ids: Vec::new(),
        }
    }

    pub fn weight_py(&self) -> Py {
        self.weight.map_or(int(0), Py::Float)
    }

    pub fn weight_f(&self) -> f64 {
        self.weight.unwrap_or(0.0)
    }

    pub fn name_str(&self) -> String {
        str_or_empty(&self.name)
    }

    /// `n.get(field)`.
    pub fn field(&self, f: &str) -> Py {
        match f {
            "id" => s(self.id.clone()),
            "name" => self.name.clone(),
            "type" => self.typ.clone(),
            "kind" => s(self.kind),
            "links" => int(self.links),
            "weight" => self.weight_py(),
            "recs" => int(self.recs),
            "first" => self.first.clone(),
            "last" => self.last.clone(),
            "group" => self.group.clone(),
            "named" => self.named.map_or(Py::None, Py::Bool),
            "mentions" => self.mentions.map_or(Py::None, int),
            "entity_id" => self.entity_id.map_or(Py::None, int),
            "voice_id" => self.voice_id.clone().unwrap_or(Py::None),
            "media_id" => self.media_id.clone().unwrap_or(Py::None),
            "uri" if self.kind == "entity" => self.uri.clone(),
            "value" if self.kind == "entity" => self.value.clone(),
            "dated" => self.dated.clone().unwrap_or(Py::None),
            _ => Py::None,
        }
    }

    /// The dict as the original builds it (its keys in the order they were set).
    pub fn to_py(&self) -> Py {
        let mut d = Dict::new();
        set(&mut d, "id", s(self.id.clone()));
        set(&mut d, "weight", self.weight_py());
        set(&mut d, "kind", s(self.kind));
        set(&mut d, "name", self.name.clone());
        set(&mut d, "type", self.typ.clone());
        match self.kind {
            "voice" | "speaker" => {
                set(&mut d, "named", Py::Bool(self.named.unwrap_or(false)));
                if self.kind == "voice" {
                    set(
                        &mut d,
                        "voice_id",
                        self.voice_id.clone().unwrap_or(Py::None),
                    );
                } else {
                    set(
                        &mut d,
                        "media_id",
                        self.media_id.clone().unwrap_or(Py::None),
                    );
                }
                if let Some(e) = self.entity_id {
                    set(&mut d, "entity_id", int(e));
                }
            }
            "recording" => {
                set(
                    &mut d,
                    "media_id",
                    self.media_id.clone().unwrap_or(Py::None),
                );
                set(&mut d, "dated", self.dated.clone().unwrap_or(Py::None));
            }
            _ => {
                set(&mut d, "entity_id", self.entity_id.map_or(Py::None, int));
                set(&mut d, "uri", self.uri.clone());
                set(&mut d, "value", self.value.clone());
            }
        }
        if let Some(m) = self.mentions {
            set(&mut d, "mentions", int(m));
        }
        set(&mut d, "recs", int(self.recs));
        set(&mut d, "first", self.first.clone());
        set(&mut d, "last", self.last.clone());
        set(&mut d, "links", int(self.links));
        set(&mut d, "group", self.group.clone());
        set(
            &mut d,
            "rec_ids",
            Py::List(self.rec_ids.iter().map(|x| int(*x)).collect()),
        );
        Py::Dict(d)
    }
}

/// A typed relation's id, origin and its extra fields (valid_from, valid_to, confidence).
type Relation = (Py, Py, Vec<(&'static str, Py)>);

/// A link of the map.
#[derive(Debug, Clone)]
pub struct Edge {
    pub source: String,
    pub target: String,
    pub kind: &'static str,
    pub label: String,
    pub weight: f64,
    pub relation_id: Option<Py>,
    pub origin: Option<Py>,
    /// valid_from, valid_to, confidence: the ones given.
    pub extra: Vec<(&'static str, Py)>,
    pub both: bool,
}

impl Edge {
    pub fn get(&self, k: &str) -> Py {
        self.extra
            .iter()
            .find(|(n, _)| *n == k)
            .map_or(Py::None, |(_, v)| v.clone())
    }

    pub fn to_py(&self) -> Py {
        let mut d = Dict::new();
        set(&mut d, "source", s(self.source.clone()));
        set(&mut d, "target", s(self.target.clone()));
        set(&mut d, "kind", s(self.kind));
        set(&mut d, "label", s(self.label.clone()));
        set(&mut d, "weight", Py::Float(self.weight));
        if let Some(r) = &self.relation_id {
            set(&mut d, "relation_id", r.clone());
        }
        if let Some(o) = &self.origin {
            set(&mut d, "origin", o.clone());
        }
        for (k, v) in &self.extra {
            set(&mut d, k, v.clone());
        }
        if self.both {
            set(&mut d, "both", Py::Bool(true));
        }
        Py::Dict(d)
    }
}

/// What `view` is asked for (its keyword arguments).
#[derive(Debug, Clone)]
pub struct ViewOpts {
    pub scope: String,
    pub ref_: Py,
    pub min_links: Option<i64>,
    pub types: Option<Vec<String>>,
    pub q: String,
    pub limit: i64,
    pub recordings: Option<bool>,
    pub hidden: bool,
    pub date_from: Option<f64>,
    pub date_to: Option<f64>,
    pub rules: bool,
    pub min_recs: Option<i64>,
    pub hide: Option<Vec<(String, bool)>>,
    pub owner_names: Vec<String>,
    pub group_level: i64,
}

impl Default for ViewOpts {
    fn default() -> ViewOpts {
        ViewOpts {
            scope: "all".into(),
            ref_: Py::None,
            min_links: None,
            types: None,
            q: String::new(),
            limit: 300,
            recordings: None,
            hidden: false,
            date_from: None,
            date_to: None,
            rules: false,
            min_recs: None,
            hide: None,
            owner_names: Vec::new(),
            group_level: 0,
        }
    }
}

/// A view: its nodes and links, and the rest of the dict (scope, ref, focus, recordings, stats...).
#[derive(Debug, Clone)]
pub struct View {
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
    pub rest: Dict,
}

impl View {
    pub fn to_py(&self) -> Py {
        let mut d = Dict::new();
        set(
            &mut d,
            "nodes",
            Py::List(self.nodes.iter().map(Node::to_py).collect()),
        );
        set(
            &mut d,
            "edges",
            Py::List(self.edges.iter().map(Edge::to_py).collect()),
        );
        for (k, v) in self.rest.iter() {
            d.insert(k.clone(), v.clone());
        }
        Py::Dict(d)
    }
}

type EdgeKey = (String, String, &'static str, String);

struct Builder {
    nodes: IndexMap<String, Node>,
    edges: IndexMap<EdgeKey, Edge>,
}

impl Builder {
    fn node(&mut self, nid: &str, make: impl FnOnce() -> Node) -> &mut Node {
        self.nodes.entry(nid.to_string()).or_insert_with(make)
    }

    #[expect(clippy::too_many_arguments, reason = "the original's edge(...)")]
    fn edge(
        &mut self,
        a: &str,
        b: &str,
        kind: &'static str,
        label: &str,
        w: f64,
        undirected: bool,
        relation: Option<Relation>,
    ) {
        if a == b {
            return;
        }
        let (a, b) = if undirected && a > b { (b, a) } else { (a, b) };
        let k = (a.to_string(), b.to_string(), kind, label.to_string());
        let e = self.edges.entry(k).or_insert_with(|| {
            let (relation_id, origin, extra) = match relation {
                Some((r, o, x)) => (Some(r), Some(o), x),
                None => (None, None, Vec::new()),
            };
            Edge {
                source: a.to_string(),
                target: b.to_string(),
                kind,
                label: label.to_string(),
                weight: 0.0,
                relation_id,
                origin,
                extra,
                both: undirected,
            }
        });
        e.weight += w;
    }
}

fn voice_node(nid: &str, name: Py, named: bool, vid: Py) -> Node {
    let mut n = Node::new(nid, "voice", name, s("Person"));
    n.named = Some(named);
    n.voice_id = Some(vid);
    n
}

fn ent_node(b: &mut Builder, ents: &HashMap<i64, Dict>, eid: i64, hidden: bool) -> Option<String> {
    let e = ents.get(&eid)?;
    if at(e, "hidden").truthy() && !hidden {
        return None;
    }
    if at(e, "voice_id").truthy() {
        let nid = format!("v{}", pstr(at(e, "voice_id")));
        let name = if at(e, "vname").truthy() {
            at(e, "vname").clone()
        } else {
            at(e, "name").clone()
        };
        let named = !at(e, "auto").truthy();
        let vid = at(e, "voice_id").clone();
        b.node(&nid, || voice_node(&nid, name, named, vid))
            .entity_id = Some(eid);
        return Some(nid);
    }
    let nid = format!("e{eid}");
    b.node(&nid, || {
        let mut n = Node::new(&nid, "entity", at(e, "name").clone(), at(e, "type").clone());
        n.entity_id = Some(eid);
        n.uri = at(e, "uri").clone();
        n.value = at(e, "value").clone();
        n
    });
    Some(nid)
}

/// Numbers as Python orders them (None and the rest last).
fn num(v: &Py) -> f64 {
    crate::py::number(v).unwrap_or(0.0)
}

/// `view(store, scope, ref, ...)`: the graph in a scope (see the original's docstring): nodes for
/// voices, speakers without a voice, what's mentioned and (when shown) recordings; links for who
/// talked with whom, what they mentioned, relations and metadata. With rules, what's left out is
/// counted under the first rule that catches it.
pub fn view(st: &Arc<Store>, o: &ViewOpts) -> Result<View> {
    ensure(st)?;
    let mut recordings = o.recordings;
    let mut group_nodes: Option<HashSet<String>> = None;
    let scope_for_media = if o.scope == "group" {
        let gid = int_of(&o.ref_)?;
        let gn: HashSet<String> = db::all(
            st,
            "SELECT node FROM kg_group_members WHERE group_id = ?",
            &[int(gid)],
        )?
        .iter()
        .map(|r| str_or_empty(at(r, "node")))
        .collect();
        if gn.is_empty() {
            return Err(db::lookup_error("no such group"));
        }
        if recordings.is_none() {
            recordings = Some(gn.iter().any(|n| n.starts_with('m')));
        }
        group_nodes = Some(gn);
        "all"
    } else {
        o.scope.as_str()
    };
    let media = scope_media(st, scope_for_media, &o.ref_, o.date_from, o.date_to)?;
    let focus = if matches!(o.scope.as_str(), "voice" | "person") {
        Some(format!("v{}", voice_id(st, &o.ref_)?))
    } else {
        None
    };
    let min_links = o.min_links.unwrap_or(if o.rules {
        0
    } else if o.scope == "all" {
        2
    } else {
        1
    });
    let min_recs = o.min_recs.unwrap_or(if o.scope == "all" { 2 } else { 1 });
    let recordings = recordings.unwrap_or_else(|| {
        o.scope == "file"
            || (media.as_ref().is_some_and(|m| m.len() <= 40) && o.scope == "collection")
    });
    let mut b = Builder {
        nodes: IndexMap::new(),
        edges: IndexMap::new(),
    };
    let mut recs_of: HashMap<String, BTreeSet<i64>> = HashMap::new();
    let (w, args) = in_("sp.media_id", media.as_deref());
    let speakers = db::all(
        st,
        &format!(
            "SELECT sp.media_id, sp.label, sp.voice_id, v.name AS vname, COALESCE(v.auto, 0) AS auto, sp.seconds, \
             m.name AS mname, m.title, m.dated FROM speakers sp JOIN media m ON m.id = sp.media_id LEFT JOIN voices v ON \
             v.id = sp.voice_id WHERE {w}"
        ),
        &args,
    )?;
    let mut who: HashMap<(i64, String), String> = HashMap::new();
    let mut in_media: IndexMap<i64, Vec<String>> = IndexMap::new();
    let mut dated: HashMap<i64, Py> = HashMap::new();
    for sp in &speakers {
        let mid = i(at(sp, "media_id")).unwrap_or(0);
        let label = pstr(at(sp, "label"));
        let nid = if at(sp, "voice_id").truthy() {
            let nid = format!("v{}", pstr(at(sp, "voice_id")));
            let (name, named, vid) = (
                at(sp, "vname").clone(),
                !at(sp, "auto").truthy(),
                at(sp, "voice_id").clone(),
            );
            b.node(&nid, || voice_node(&nid, name, named, vid));
            nid
        } else {
            let nid = format!("s{mid}:{label}");
            let title = if at(sp, "title").truthy() {
                pstr(at(sp, "title"))
            } else {
                stem_of(at(sp, "mname"))
            };
            b.node(&nid, || {
                let mut n = Node::new(
                    &nid,
                    "speaker",
                    s(format!("{label} in {title}")),
                    s("Person"),
                );
                n.named = Some(false);
                n.media_id = Some(int(mid));
                n
            });
            nid
        };
        who.insert((mid, label), nid.clone());
        recs_of.entry(nid.clone()).or_default().insert(mid);
        dated.insert(mid, at(sp, "dated").clone());
        let people = in_media.entry(mid).or_default();
        if !people.contains(&nid) {
            people.push(nid);
        }
    }
    for people in in_media.values() {
        for x in 0..people.len() {
            for y in x + 1..people.len() {
                b.edge(
                    &people[x],
                    &people[y],
                    "talk",
                    "talked with",
                    1.0,
                    true,
                    None,
                );
            }
        }
    }
    let mut rec_rows: HashSet<i64> = HashSet::new();
    if recordings || o.rules {
        let (wm, am) = in_("id", media.as_deref());
        for r in db::all(
            st,
            &format!(
                "SELECT id, name, title, dated FROM media WHERE {wm} AND id IN \
                 (SELECT media_id FROM kg_files UNION SELECT media_id FROM speakers)"
            ),
            &am,
        )? {
            let id = i(at(&r, "id")).unwrap_or(0);
            rec_rows.insert(id);
            dated.insert(id, at(&r, "dated").clone());
            let nid = format!("m{id}");
            let name = if at(&r, "title").truthy() {
                at(&r, "title").clone()
            } else {
                s(stem_of(at(&r, "name")))
            };
            let d = at(&r, "dated").clone();
            b.node(&nid, || {
                let mut n = Node::new(&nid, "recording", name, s("Recording"));
                n.media_id = Some(int(id));
                n.dated = Some(d);
                n
            });
            recs_of.entry(nid).or_default().insert(id);
        }
        if recordings {
            for (mid, people) in &in_media {
                if rec_rows.contains(mid) {
                    for p in people {
                        b.edge(p, &format!("m{mid}"), "spoke", "spoke in", 1.0, false, None);
                    }
                }
            }
        }
    }
    let (we, ae) = in_("ev.media_id", media.as_deref());
    let agg = db::all(
        st,
        &format!(
            "SELECT ev.entity_id, ev.media_id, ev.speaker, CASE WHEN ev.idx < 0 THEN ev.how END AS meta, COUNT(*) AS n \
             FROM kg_evidence ev WHERE ev.entity_id IS NOT NULL AND {we} GROUP BY 1, 2, 3, 4"
        ),
        &ae,
    )?;
    let present: HashSet<i64> = agg.iter().filter_map(|r| i(at(r, "entity_id"))).collect();
    let mut rargs = ae.clone();
    rargs.push(int(i64::from(o.hidden)));
    let mut rels = db::all(
        st,
        &format!(
            "SELECT r.id, r.src, r.dst, r.type, r.origin, r.valid_from, r.valid_to, r.confidence, COUNT(ev.id) AS n FROM \
             kg_relations r JOIN kg_evidence ev ON ev.relation_id = r.id WHERE {we} AND (r.hidden = 0 OR ?) GROUP BY r.id"
        ),
        &rargs,
    )?;
    let seen_rel: HashSet<i64> = rels.iter().filter_map(|r| i(at(r, "id"))).collect();
    let both_ways = crate::graph_links::two_way_types(st)?;
    for r in db::all(
        st,
        "SELECT id, src, dst, type, origin, valid_from, valid_to, confidence, 1 AS n FROM \
         kg_relations WHERE origin = 'yours' AND (hidden = 0 OR ?)",
        &[int(i64::from(o.hidden))],
    )? {
        let (id, a, z) = (
            i(at(&r, "id")).unwrap_or(0),
            i(at(&r, "src")).unwrap_or(0),
            i(at(&r, "dst")).unwrap_or(0),
        );
        if !seen_rel.contains(&id)
            && (media.is_none() || (present.contains(&a) && present.contains(&z)))
        {
            rels.push(r);
        }
    }
    let mut ent_ids: BTreeSet<i64> = present.iter().copied().collect();
    for r in &rels {
        ent_ids.extend(i(at(r, "src")));
        ent_ids.extend(i(at(r, "dst")));
    }
    let ent_ids: Vec<i64> = ent_ids.into_iter().collect();
    let mut ents: HashMap<i64, Dict> = HashMap::new();
    for part in ent_ids.chunks(900) {
        for e in db::all(
            st,
            &format!(
                "SELECT e.id, e.name, e.type, e.voice_id, e.uri, e.hidden, e.value, v.name AS vname, \
                 COALESCE(v.auto, 0) AS auto FROM kg_entities e LEFT JOIN voices v ON v.id = e.voice_id \
                 WHERE e.id IN ({})",
                qs(part.len())
            ),
            &db::ints(part),
        )? {
            ents.insert(i(at(&e, "id")).unwrap_or(0), e);
        }
    }
    for r in &agg {
        let Some(target) = ent_node(&mut b, &ents, i(at(r, "entity_id")).unwrap_or(0), o.hidden)
        else {
            continue;
        };
        let n = i(at(r, "n")).unwrap_or(0);
        let mid = i(at(r, "media_id")).unwrap_or(0);
        if let Some(t) = b.nodes.get_mut(&target) {
            t.mentions = Some(t.mentions.unwrap_or(0) + n);
        }
        recs_of.entry(target.clone()).or_default().insert(mid);
        let meta = at(r, "meta");
        if meta.truthy() {
            let how = pstr(meta);
            if recordings && rec_rows.contains(&mid) {
                b.edge(
                    &format!("m{mid}"),
                    &target,
                    "meta",
                    &how,
                    n as f64,
                    false,
                    None,
                );
            } else {
                let label = meta_how(&how).to_string();
                for p in in_media.get(&mid).cloned().unwrap_or_default() {
                    b.edge(&p, &target, "meta", &label, n as f64, false, None);
                }
            }
            continue;
        }
        let speaker = str_or_empty(at(r, "speaker"));
        let mut src = who.get(&(mid, speaker)).cloned();
        if src.is_none() && recordings && rec_rows.contains(&mid) {
            src = Some(format!("m{mid}"));
        }
        if let Some(src) = src {
            b.edge(&src, &target, "mention", "mentioned", n as f64, false, None);
        }
    }
    for r in &rels {
        let a = ent_node(&mut b, &ents, i(at(r, "src")).unwrap_or(0), o.hidden);
        let z = ent_node(&mut b, &ents, i(at(r, "dst")).unwrap_or(0), o.hidden);
        if let (Some(a), Some(z)) = (a, z) {
            let extra: Vec<(&'static str, Py)> = ["valid_from", "valid_to", "confidence"]
                .into_iter()
                .filter(|k| !matches!(at(r, k), Py::None))
                .map(|k| (k, at(r, k).clone()))
                .collect();
            let typ = pstr(at(r, "type"));
            let n = i(at(r, "n")).unwrap_or(0).max(1);
            b.edge(
                &a,
                &z,
                "relation",
                &typ,
                n as f64,
                both_ways.contains(&typ),
                Some((at(r, "id").clone(), at(r, "origin").clone(), extra)),
            );
        }
    }
    // "maybe the same": the open possible duplicates among what's here
    let mut by_ent: IndexMap<i64, String> = IndexMap::new();
    for (nid, n) in &b.nodes {
        if let Some(e) = n.entity_id.filter(|e| *e != 0) {
            by_ent.insert(e, nid.clone());
        }
    }
    if by_ent.len() > 1 {
        let keys: Vec<i64> = by_ent.keys().copied().collect();
        let j = db::ids_json(&keys);
        let pairs = db::all(
            st,
            "SELECT a, b, COALESCE(tier, '') AS tier, strength FROM kg_pairs WHERE state = 'open' \
             AND (tier IN ('A', 'B') OR (tier IS NULL AND strength IN ('strong', 'possible'))) \
             AND a IN (SELECT value FROM json_each(?)) AND b IN (SELECT value FROM json_each(?)) LIMIT 5000",
            &[s(j.clone()), s(j)],
        )
        .unwrap_or_default();
        for p in pairs {
            let na = i(at(&p, "a")).and_then(|x| by_ent.get(&x)).cloned();
            let nb = i(at(&p, "b")).and_then(|x| by_ent.get(&x)).cloned();
            if let (Some(na), Some(nb)) = (na, nb)
                && na != nb
            {
                b.edge(&na, &nb, "same", "maybe the same", 1.0, true, None);
            }
        }
    }
    let all_m: BTreeSet<i64> = recs_of.values().flatten().copied().collect();
    let missing: Vec<i64> = all_m
        .into_iter()
        .filter(|m| !dated.contains_key(m))
        .collect();
    for part in missing.chunks(900) {
        for r in db::all(
            st,
            &format!(
                "SELECT id, dated FROM media WHERE id IN ({})",
                qs(part.len())
            ),
            &db::ints(part),
        )? {
            dated.insert(i(at(&r, "id")).unwrap_or(0), at(&r, "dated").clone());
        }
    }
    for (nid, n) in b.nodes.iter_mut() {
        let ms = recs_of.get(nid);
        n.recs = ms.map_or(0, |m| m.len() as i64);
        let mut ds: Vec<Py> = ms
            .into_iter()
            .flatten()
            .filter_map(|m| dated.get(m))
            .filter(|d| d.truthy())
            .cloned()
            .collect();
        ds.sort_by(|x, y| num(x).total_cmp(&num(y)));
        if let (Some(f), Some(l)) = (ds.first(), ds.last()) {
            n.first = f.clone();
            n.last = l.clone();
        }
    }
    let (total_nodes, total_edges) = (b.nodes.len(), b.edges.len());
    let mut neigh: HashMap<String, HashSet<String>> = b
        .nodes
        .keys()
        .map(|k| (k.clone(), HashSet::new()))
        .collect();
    for e in b.edges.values() {
        neigh
            .entry(e.source.clone())
            .or_default()
            .insert(e.target.clone());
        neigh
            .entry(e.target.clone())
            .or_default()
            .insert(e.source.clone());
        for end in [&e.source, &e.target] {
            if let Some(n) = b.nodes.get_mut(end) {
                n.weight = Some(n.weight.unwrap_or(0.0) + e.weight);
            }
        }
    }
    let mut keep: HashSet<String> = b.nodes.keys().cloned().collect();
    let mut counts: IndexMap<&'static str, i64> = RULES.iter().map(|k| (*k, 0)).collect();
    let nodes = &b.nodes;
    if o.rules {
        let mut hide: IndexMap<String, bool> =
            ["owner", "listed", "type_words", "calendar", "short"]
                .iter()
                .map(|k| ((*k).to_string(), true))
                .collect();
        for (k, v) in o.hide.iter().flatten() {
            hide.insert(k.clone(), *v);
        }
        let on = |k: &str| hide.get(k).copied().unwrap_or(false);
        let owners: HashSet<String> = o
            .owner_names
            .iter()
            .map(|x| owner_key(x))
            .filter(|x| !x.is_empty())
            .collect();
        let listed: HashSet<String> = if on("listed") {
            hidden_names(st)?
                .iter()
                .map(|n| pycompat::lower(pycompat::strip(n)))
                .collect()
        } else {
            HashSet::new()
        };
        let rule = |n: &Node| -> Option<&'static str> {
            if n.kind == "recording" {
                return if recordings { None } else { Some("recordings") };
            }
            let full = n.name_str();
            let name = pycompat::strip(&full);
            let low = pycompat::lower(name);
            if on("owner") && !owners.is_empty() && owners.contains(&owner_key(name)) {
                return Some("owner");
            }
            if listed.contains(&low) {
                return Some("listed");
            }
            if on("type_words") && TYPE_WORDS.contains(&low.as_str()) {
                return Some("type_words");
            }
            if on("calendar") && CALENDAR.contains(&low.as_str()) {
                return Some("calendar");
            }
            if on("short") && name.chars().count() <= 2 && n.kind == "entity" {
                return Some("short");
            }
            if n.recs < min_recs
                && Some(&n.id) != focus.as_ref()
                && !(n.kind == "voice" && n.named == Some(true))
            {
                return Some("min_recs");
            }
            None
        };
        keep.retain(|nid| match rule(&nodes[nid]) {
            Some(why) => {
                *counts.entry(why).or_insert(0) += 1;
                false
            }
            None => true,
        });
    } else if !recordings {
        keep.retain(|n| nodes[n].kind != "recording");
    }
    if let Some(g) = &group_nodes {
        keep.retain(|n| g.contains(n));
    }
    if let Some(types) = &o.types {
        let want: HashSet<&str> = types.iter().map(String::as_str).collect();
        keep.retain(|n| {
            let x = &nodes[n];
            want.contains(str_or_empty(&x.typ).as_str()) && matches!(x.typ, Py::Str(_))
                || (matches!(x.kind, "voice" | "speaker")
                    && (want.contains("Voice") || want.contains("Person")))
        });
    }
    if let Some(f) = &focus {
        let mut around = neigh.get(f).cloned().unwrap_or_default();
        around.insert(f.clone());
        keep.retain(|n| around.contains(n));
    }
    if min_links > 1 {
        let before = keep.clone();
        keep.retain(|n| {
            neigh[n].iter().filter(|m| before.contains(*m)).count() as i64 >= min_links
                || Some(n) == focus.as_ref()
                || (nodes[n].kind == "voice" && nodes[n].named == Some(true))
        });
    }
    if !pycompat::strip(&o.q).is_empty() {
        let k = key(&o.q);
        let hit: Vec<String> = keep
            .iter()
            .filter(|n| key(&nodes[*n].name_str()).contains(&k))
            .cloned()
            .collect();
        let mut with: HashSet<String> = hit.iter().cloned().collect();
        for h in &hit {
            with.extend(neigh[h].iter().cloned());
        }
        keep.retain(|n| with.contains(n));
    }
    let mut capped = None;
    if keep.len() as i64 > o.limit {
        capped = Some(dict([
            ("shown", int(o.limit)),
            ("total", int(keep.len() as i64)),
        ]));
        let mut ranked: Vec<&String> = keep.iter().collect();
        ranked.sort_by(|x, y| {
            let fx = Some(*x) != focus.as_ref();
            let fy = Some(*y) != focus.as_ref();
            fx.cmp(&fy)
                .then_with(|| nodes[*y].weight_f().total_cmp(&nodes[*x].weight_f()))
                .then_with(|| x.cmp(y))
        });
        keep = ranked
            .into_iter()
            .take(o.limit.max(0) as usize)
            .cloned()
            .collect();
    }
    let groups = groups_of(st, &keep, o.group_level)?;
    let mut order: Vec<&String> = keep.iter().collect();
    order.sort();
    let mut out_nodes = Vec::with_capacity(order.len());
    for nid in order {
        let mut x = nodes[nid].clone();
        x.links = neigh[nid].iter().filter(|m| keep.contains(*m)).count() as i64;
        x.group = groups.get(nid).map_or(Py::None, |g| int(*g));
        x.rec_ids = recs_of
            .get(nid)
            .map(|m| m.iter().copied().take(REC_IDS_MAX).collect())
            .unwrap_or_default();
        out_nodes.push(x);
    }
    let out_edges: Vec<Edge> = b
        .edges
        .values()
        .filter(|e| keep.contains(&e.source) && keep.contains(&e.target))
        .cloned()
        .collect();
    let shown_recs: Vec<i64> = keep
        .iter()
        .filter_map(|n| recs_of.get(n))
        .flatten()
        .copied()
        .collect::<BTreeSet<i64>>()
        .into_iter()
        .collect();
    let mut rec_list: Vec<Dict> = Vec::new();
    let mut at_i = 0;
    while at_i < shown_recs.len().min(2000) {
        let part = &shown_recs[at_i..(at_i + 900).min(shown_recs.len())];
        rec_list.extend(db::all(
            st,
            &format!(
                "SELECT id, COALESCE(title, name) AS title, name, dated FROM media WHERE id IN ({})",
                qs(part.len())
            ),
            &db::ints(part),
        )?);
        at_i += 900;
    }
    for r in &mut rec_list {
        if at(r, "title") == at(r, "name") {
            let t = stem_of(at(r, "name"));
            set(r, "title", s(t));
        }
        r.remove_str("name");
    }
    rec_list.sort_by(|x, y| {
        let dx = -num(at(x, "dated"));
        let dy = -num(at(y, "dated"));
        dx.total_cmp(&dy)
            .then_with(|| pstr(at(x, "title")).cmp(&pstr(at(y, "title"))))
    });
    rec_list.truncate(500);
    let built = count(
        st,
        "SELECT COUNT(*) AS n FROM kg_files WHERE error IS NULL",
        &[],
    )?;
    let waiting = waiting(st)?;
    let mut rest = Dict::new();
    set(&mut rest, "scope", s(o.scope.clone()));
    set(&mut rest, "ref", o.ref_.clone());
    set(&mut rest, "focus", focus.map_or(Py::None, s));
    set(
        &mut rest,
        "recordings",
        Py::List(rec_list.into_iter().map(Py::Dict).collect()),
    );
    set(
        &mut rest,
        "stats",
        dict([
            ("nodes", int(total_nodes as i64)),
            ("edges", int(total_edges as i64)),
            ("shown", int(out_nodes.len() as i64)),
            ("shown_edges", int(out_edges.len() as i64)),
            (
                "recordings",
                media.as_ref().map_or(Py::None, |m| int(m.len() as i64)),
            ),
            ("built", built),
            ("waiting", waiting),
            ("min_links", int(min_links)),
            ("min_recs", int(min_recs)),
        ]),
    );
    if o.rules {
        let mut h = Dict::new();
        for (k, v) in &counts {
            set(&mut h, k, int(*v));
        }
        set(&mut rest, "hidden", Py::Dict(h));
        let mut v = Dict::new();
        set(&mut v, "min_recs", int(min_recs));
        set(&mut v, "recordings", Py::Bool(recordings));
        for (k, x) in o.hide.iter().flatten() {
            set(&mut v, k, Py::Bool(*x));
        }
        set(&mut rest, "view", Py::Dict(v));
    }
    if let Some(c) = capped {
        set(&mut rest, "capped", c);
    }
    Ok(View {
        nodes: out_nodes,
        edges: out_edges,
        rest,
    })
}

fn count(st: &Store, sql: &str, args: &[Py]) -> Result<Py> {
    Ok(db::one(st, sql, args)?.map_or(Py::None, |r| at(&r, "n").clone()))
}

/// The recordings whose graph is waiting to be read (new, or changed since).
pub fn waiting(st: &Store) -> Result<Py> {
    count(
        st,
        &format!(
            "SELECT COUNT(*) AS n FROM media m JOIN results r ON r.media_id = m.id LEFT JOIN kg_files k ON k.media_id = m.id \
             WHERE r.kind IN ('ok', 'english') AND m.id NOT IN {} AND (k.media_id IS NULL OR k.dirty = 1)",
            fusion_catalogue::MUSIC
        ),
        &[],
    )
}

/// `_groups_of(store, ids, level)`: each node's group at this level (or the deepest above it).
pub fn groups_of(st: &Store, ids: &HashSet<String>, level: i64) -> Result<HashMap<String, i64>> {
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let j = db::dumps(&Py::List(ids.iter().map(|x| s(x.clone())).collect()));
    let mut out = HashMap::new();
    for r in db::all(
        st,
        "SELECT m.node, m.group_id FROM kg_group_members m JOIN kg_groups g ON g.id = m.group_id \
         WHERE g.level <= ? AND m.node IN (SELECT value FROM json_each(?)) ORDER BY g.level",
        &[int(level), s(j)],
    )? {
        if let Some(g) = i(at(&r, "group_id")) {
            out.insert(str_or_empty(at(&r, "node")), g);
        }
    }
    Ok(out)
}

// --------------------------------------------------------------------------- hidden names

/// `hidden_names(store)`: the names you ticked to leave out.
pub fn hidden_names(st: &Store) -> Result<Vec<String>> {
    ensure(st)?;
    let row = db::one(
        st,
        "SELECT value FROM kg_meta WHERE key = 'hidden_names'",
        &[],
    )?;
    let names = match row.map(|r| at(&r, "value").clone()) {
        Some(Py::Str(t)) => pycompat::json_loads(&t).unwrap_or(Py::List(Vec::new())),
        _ => Py::List(Vec::new()),
    };
    let items = match names {
        Py::List(v) => v,
        Py::Dict(d) => d.iter().map(|(k, _)| k.clone()).collect(),
        Py::Str(t) => t.chars().map(|c| s(c.to_string())).collect(),
        _ => Vec::new(),
    };
    Ok(items
        .iter()
        .map(pstr)
        .filter(|n| !pycompat::strip(n).is_empty())
        .collect())
}

/// `set_hidden_names(store, names)`: the whole list (replaces it), sorted case-blind.
pub fn set_hidden_names(st: &Store, names: &[String]) -> Result<Vec<String>> {
    let mut keep: Vec<String> = names
        .iter()
        .map(|n| pycompat::strip(n).to_string())
        .filter(|n| !n.is_empty())
        .collect::<BTreeSet<String>>()
        .into_iter()
        .collect();
    keep.sort_by_key(|n| pycompat::lower(n));
    db::exec(
        st,
        "INSERT INTO kg_meta(key, value) VALUES ('hidden_names', ?) ON CONFLICT(key) DO UPDATE SET \
         value = excluded.value",
        &[s(db::dumps(&crate::py::strs(&keep)))],
    )?;
    db::commit(st)?;
    Ok(keep)
}

/// `frequent(store, share, limit)`: names said in more than `share` of the recordings.
pub fn frequent(st: &Store, share: f64, limit: i64) -> Result<Py> {
    ensure(st)?;
    let total = i(&count(
        st,
        "SELECT COUNT(*) AS n FROM kg_files WHERE error IS NULL",
        &[],
    )?)
    .unwrap_or(0);
    let floor = 2.max((total as f64 * share).trunc() as i64 + 1);
    let rows = db::all(
        st,
        "SELECT e.id, e.name, e.type, e.voice_id, COUNT(DISTINCT v.media_id) AS recs FROM kg_evidence v JOIN kg_entities e \
         ON e.id = v.entity_id WHERE e.hidden = 0 GROUP BY e.id HAVING recs >= ? ORDER BY recs DESC, e.name LIMIT ?",
        &[int(floor), int(limit)],
    )?;
    let voices = db::all(
        st,
        "SELECT v.id, v.name, COUNT(DISTINCT s.media_id) AS recs FROM voices v JOIN speakers s ON s.voice_id = v.id \
         GROUP BY v.id HAVING recs >= ? ORDER BY recs DESC LIMIT ?",
        &[int(floor), int(limit)],
    )?;
    let names: BTreeSet<String> = hidden_names(st)?
        .iter()
        .map(|n| pycompat::lower(n))
        .collect();
    let is_hidden = |n: &Py| names.contains(&pycompat::lower(pycompat::strip(&pstr(n))));
    let mut out: Vec<(String, Py, Py, i64, bool)> = rows
        .iter()
        .map(|r| {
            let id = if at(r, "voice_id").truthy() {
                format!("v{}", pstr(at(r, "voice_id")))
            } else {
                format!("e{}", pstr(at(r, "id")))
            };
            (
                id,
                at(r, "name").clone(),
                at(r, "type").clone(),
                i(at(r, "recs")).unwrap_or(0),
                is_hidden(at(r, "name")),
            )
        })
        .collect();
    let seen: HashSet<String> = out.iter().map(|o| o.0.clone()).collect();
    for r in &voices {
        let id = format!("v{}", pstr(at(r, "id")));
        if !seen.contains(&id) {
            out.push((
                id,
                at(r, "name").clone(),
                s("Person"),
                i(at(r, "recs")).unwrap_or(0),
                is_hidden(at(r, "name")),
            ));
        }
    }
    out.sort_by(|x, y| {
        y.3.cmp(&x.3)
            .then_with(|| pycompat::lower(&pstr(&x.1)).cmp(&pycompat::lower(&pstr(&y.1))))
    });
    out.truncate(limit.max(0) as usize);
    Ok(dict([
        ("recordings", int(total)),
        ("share", Py::Float(share)),
        (
            "entities",
            Py::List(
                out.into_iter()
                    .map(|(id, name, typ, recs, hidden)| {
                        dict([
                            ("id", s(id)),
                            ("name", name),
                            ("type", typ),
                            ("recs", int(recs)),
                            ("hidden", Py::Bool(hidden)),
                        ])
                    })
                    .collect(),
            ),
        ),
        (
            "hidden_names",
            crate::py::strs(&names.into_iter().collect::<Vec<_>>()),
        ),
    ]))
}

// --------------------------------------------------------------------------- recordings of nodes

/// `recordings_of(store, ids)`: node -> the recordings it's in.
pub fn recordings_of(st: &Store, ids: &[String]) -> Result<Py> {
    let mut out = Dict::new();
    for nid in ids {
        let mut chars = nid.chars();
        let Some(kind) = chars.next() else { continue };
        let rest: String = chars.collect();
        let digits = pycompat::str_is_digit(&rest);
        let rows: Vec<i64> = if kind == 'v' && digits {
            let v = int_str(&rest)?;
            ids_of(
                &db::all(
                    st,
                    "SELECT media_id FROM speakers WHERE voice_id = ? UNION SELECT ev.media_id FROM \
                     kg_evidence ev JOIN kg_entities e ON e.id = ev.entity_id WHERE e.voice_id = ?",
                    &[int(v), int(v)],
                )?,
                "media_id",
            )
        } else if kind == 'e' && digits {
            ids_of(
                &db::all(
                    st,
                    "SELECT DISTINCT media_id FROM kg_evidence WHERE entity_id = ?",
                    &[int(int_str(&rest)?)],
                )?,
                "media_id",
            )
        } else if kind == 's' && rest.contains(':') {
            vec![int_str(rest.split(':').next().unwrap_or(""))?]
        } else if kind == 'm' && digits {
            vec![int_str(&rest)?]
        } else {
            continue;
        };
        let sorted: BTreeSet<i64> = rows.into_iter().collect();
        out.insert(
            s(nid.clone()),
            Py::List(sorted.into_iter().take(REC_IDS_MAX).map(int).collect()),
        );
    }
    Ok(Py::Dict(out))
}

/// `nodes_in_recording(store, media_id)`: who speaks in one recording and what's said in it.
pub fn nodes_in_recording(st: &Store, media_id: i64) -> Result<Py> {
    let mut ids: BTreeSet<String> = BTreeSet::from([format!("m{media_id}")]);
    for r in db::all(
        st,
        "SELECT label, voice_id FROM speakers WHERE media_id = ?",
        &[int(media_id)],
    )? {
        ids.insert(if at(&r, "voice_id").truthy() {
            format!("v{}", pstr(at(&r, "voice_id")))
        } else {
            format!("s{media_id}:{}", pstr(at(&r, "label")))
        });
    }
    for r in db::all(
        st,
        "SELECT DISTINCT e.id, e.voice_id FROM kg_evidence ev JOIN kg_entities e ON e.id = \
         ev.entity_id WHERE ev.media_id = ?",
        &[int(media_id)],
    )? {
        ids.insert(if at(&r, "voice_id").truthy() {
            format!("v{}", pstr(at(&r, "voice_id")))
        } else {
            format!("e{}", pstr(at(&r, "id")))
        });
    }
    Ok(crate::py::strs(&ids.into_iter().collect::<Vec<_>>()))
}

// --------------------------------------------------------------------------- one node, in full

/// `entity(store, eid, evidence_limit)`: one entity with its names, links, lines and who said them.
pub fn entity(st: &Store, eid: i64, evidence_limit: i64) -> Result<Dict> {
    ensure(st)?;
    let Some(e) = db::one(
        st,
        "SELECT e.*, v.name AS voice_name FROM kg_entities e LEFT JOIN voices v ON v.id = e.voice_id \
         WHERE e.id = ?",
        &[int(eid)],
    )?
    else {
        return Err(db::lookup_error("no such entity"));
    };
    let aliases = db::all(
        st,
        "SELECT alias, origin FROM kg_aliases WHERE entity_id = ? ORDER BY alias",
        &[int(eid)],
    )?;
    let mut rels = db::all(
        st,
        "SELECT r.id, r.type, r.description, r.origin, r.hidden, r.src, r.dst, r.valid_from, r.valid_to, r.confidence, \
         o.id AS other, o.name AS other_name, o.type AS other_type, o.voice_id AS other_voice, (SELECT COUNT(*) FROM \
         kg_evidence v WHERE v.relation_id = r.id) AS n FROM kg_relations r JOIN kg_entities o ON o.id = CASE WHEN \
         r.src = ? THEN r.dst ELSE r.src END WHERE r.src = ? OR r.dst = ? ORDER BY n DESC, r.type LIMIT 300",
        &[int(eid), int(eid), int(eid)],
    )?;
    let both_ways = crate::graph_links::two_way_types(st)?;
    let rev = crate::graph_links::reverse_of(st)?;
    for r in &mut rels {
        let typ = pstr(at(r, "type"));
        let two_way = matches!(at(r, "type"), Py::Str(_)) && both_ways.contains(&typ);
        let outgoing = i(at(r, "src")) == Some(eid);
        set(r, "two_way", Py::Bool(two_way));
        set(r, "outgoing", Py::Bool(outgoing));
        let seen = if outgoing || two_way {
            at(r, "type").clone()
        } else {
            rev.get(&typ).map_or(Py::None, |t| s(t.clone()))
        };
        set(r, "seen_as", seen);
    }
    let ev = db::all(
        st,
        "SELECT v.id, v.media_id, v.idx, v.a, v.b, v.t, v.quote, v.speaker, v.origin, v.how, m.name AS file, m.title, \
         m.dated, COALESCE(vo.name, v.speaker) AS said_by, sg.text AS line FROM kg_evidence v JOIN media m ON m.id = v.media_id \
         LEFT JOIN speakers sp ON sp.media_id = v.media_id AND sp.label = v.speaker LEFT JOIN voices vo ON vo.id = sp.voice_id \
         LEFT JOIN segments sg ON sg.media_id = v.media_id AND sg.idx = v.idx \
         WHERE v.entity_id = ? ORDER BY m.dated, v.media_id, v.idx LIMIT ?",
        &[int(eid), int(evidence_limit)],
    )?;
    let mut files: IndexMap<String, Dict> = IndexMap::new();
    for r in &ev {
        let k = at(r, "media_id").repr();
        let f = files.entry(k).or_insert_with(|| {
            let name = if at(r, "title").truthy() {
                at(r, "title").clone()
            } else {
                s(stem_of(at(r, "file")))
            };
            let mut d = Dict::new();
            set(&mut d, "media_id", at(r, "media_id").clone());
            set(&mut d, "name", name);
            set(&mut d, "dated", at(r, "dated").clone());
            set(&mut d, "items", Py::List(Vec::new()));
            d
        });
        let mut item = Dict::new();
        for k in [
            "id", "idx", "a", "b", "t", "quote", "said_by", "origin", "how", "line",
        ] {
            set(&mut item, k, at(r, k).clone());
        }
        if let Some(Py::List(items)) =
            f.0.iter_mut()
                .find(|(k, _)| k.str_value() == Some("items"))
                .map(|(_, v)| v)
        {
            items.push(Py::Dict(item));
        }
    }
    let by = db::all(
        st,
        "SELECT COALESCE(vo.name, v.speaker) AS name, sp.voice_id, COUNT(*) AS n FROM kg_evidence v LEFT JOIN speakers sp \
         ON sp.media_id = v.media_id AND sp.label = v.speaker LEFT JOIN voices vo ON vo.id = sp.voice_id \
         WHERE v.entity_id = ? AND v.idx >= 0 AND v.speaker IS NOT NULL GROUP BY 1, 2 ORDER BY n DESC LIMIT 30",
        &[int(eid)],
    )?;
    let total = db::one(
        st,
        "SELECT COUNT(*) AS n, COUNT(DISTINCT media_id) AS files FROM kg_evidence WHERE entity_id = ?",
        &[int(eid)],
    )?
    .unwrap_or_default();
    let node = if at(&e, "voice_id").truthy() {
        format!("v{}", pstr(at(&e, "voice_id")))
    } else {
        format!("e{eid}")
    };
    let group = db::one(
        st,
        "SELECT g.id, g.title FROM kg_group_members m JOIN kg_groups g ON g.id = m.group_id WHERE \
         g.level = 0 AND m.node = ?",
        &[s(node)],
    )?;
    let rows = |v: Vec<Dict>| Py::List(v.into_iter().map(Py::Dict).collect());
    let mut out = Dict::new();
    set(&mut out, "entity", Py::Dict(e));
    set(&mut out, "aliases", rows(aliases));
    set(&mut out, "relations", rows(rels));
    set(&mut out, "files", rows(files.into_values().collect()));
    set(&mut out, "said_by", rows(by));
    set(&mut out, "mentions", at(&total, "n").clone());
    set(&mut out, "recordings", at(&total, "files").clone());
    set(&mut out, "group", group.map_or(Py::None, Py::Dict));
    Ok(out)
}

/// `node(store, nid)`: a node of a view in full: an entity, a voice, a speaker, a recording.
pub fn node(st: &Store, nid: &str) -> Result<Py> {
    ensure(st)?;
    let rest = nid.get(1..).unwrap_or("");
    if nid.starts_with('e') {
        let mut d = Dict::new();
        set(&mut d, "kind", s("entity"));
        for (k, v) in entity(st, int_str(rest)?, 300)?.iter() {
            d.insert(k.clone(), v.clone());
        }
        return Ok(Py::Dict(d));
    }
    if nid.starts_with('v') {
        let vid = int_str(rest)?;
        let Some(v) = db::one(
            st,
            "SELECT id, name, COALESCE(auto, 0) AS auto FROM voices WHERE id = ?",
            &[int(vid)],
        )?
        else {
            return Err(db::lookup_error("no such voice"));
        };
        let e = db::one(
            st,
            "SELECT id FROM kg_entities WHERE voice_id = ? ORDER BY id LIMIT 1",
            &[int(vid)],
        )?;
        let talks = db::all(
            st,
            "SELECT o.voice_id, COALESCE(vo.name, o.label) AS name, COUNT(DISTINCT o.media_id) AS n FROM speakers me \
             JOIN speakers o ON o.media_id = me.media_id AND o.label != me.label LEFT JOIN voices vo ON vo.id = o.voice_id \
             WHERE me.voice_id = ? AND (o.voice_id IS NULL OR o.voice_id != ?) GROUP BY 1, 2 ORDER BY n DESC LIMIT 40",
            &[int(vid), int(vid)],
        )?;
        let said = db::all(
            st,
            "SELECT e.id, e.name, e.type, e.voice_id, COUNT(*) AS n FROM kg_evidence v JOIN speakers sp ON \
             sp.media_id = v.media_id AND sp.label = v.speaker JOIN kg_entities e ON e.id = v.entity_id WHERE \
             sp.voice_id = ? AND v.idx >= 0 GROUP BY e.id ORDER BY n DESC LIMIT 60",
            &[int(vid)],
        )?;
        let recs = db::one(
            st,
            "SELECT COUNT(DISTINCT media_id) AS n, SUM(seconds) AS secs FROM speakers WHERE voice_id = ?",
            &[int(vid)],
        )?
        .unwrap_or_default();
        let person = match e.and_then(|r| i(at(&r, "id"))) {
            Some(id) => Py::Dict(entity(st, id, 300)?),
            None => Py::None,
        };
        return Ok(dict([
            ("kind", s("voice")),
            (
                "voice",
                dict([
                    ("id", at(&v, "id").clone()),
                    ("name", at(&v, "name").clone()),
                    ("named", Py::Bool(!at(&v, "auto").truthy())),
                    ("recordings", at(&recs, "n").clone()),
                    ("seconds", at(&recs, "secs").clone()),
                ]),
            ),
            (
                "talks_with",
                list(talks.into_iter().map(Py::Dict).collect()),
            ),
            ("mentions", list(said.into_iter().map(Py::Dict).collect())),
            ("person", person),
        ]));
    }
    if nid.starts_with('s') {
        let Some((mid, label)) = rest.split_once(':') else {
            return Err(PyError::new(
                "ValueError",
                "not enough values to unpack (expected 2, got 1)",
            ));
        };
        let mid = int_str(mid)?;
        let Some(m) = db::one(
            st,
            "SELECT id, name, title, dated FROM media WHERE id = ?",
            &[int(mid)],
        )?
        else {
            return Err(db::lookup_error("no such recording"));
        };
        let said = db::all(
            st,
            "SELECT e.id, e.name, e.type, COUNT(*) AS n FROM kg_evidence v JOIN kg_entities e ON e.id = v.entity_id \
             WHERE v.media_id = ? AND v.speaker = ? AND v.idx >= 0 GROUP BY e.id ORDER BY n DESC LIMIT 60",
            &[int(mid), s(label)],
        )?;
        return Ok(dict([
            ("kind", s("speaker")),
            ("label", s(label)),
            ("recording", Py::Dict(m)),
            ("mentions", list(said.into_iter().map(Py::Dict).collect())),
        ]));
    }
    if nid.starts_with('m') {
        let Some(m) = db::one(
            st,
            "SELECT id, name, title, dated, duration FROM media WHERE id = ?",
            &[int(int_str(rest)?)],
        )?
        else {
            return Err(db::lookup_error("no such recording"));
        };
        let f = db::one(
            st,
            "SELECT * FROM kg_files WHERE media_id = ?",
            &[at(&m, "id").clone()],
        )?;
        return Ok(dict([
            ("kind", s("recording")),
            ("recording", Py::Dict(m)),
            ("graph", f.map_or(Py::None, Py::Dict)),
        ]));
    }
    Err(db::lookup_error("no such node"))
}

/// `search(store, q, limit)`: entities whose name or other name holds the words.
pub fn search(st: &Store, q: &str, limit: i64) -> Result<Py> {
    let k = key(q);
    if k.is_empty() {
        return Ok(Py::List(Vec::new()));
    }
    let like = format!("%{k}%");
    let rows = db::all(
        st,
        "SELECT e.id, COALESCE(v.name, e.name) AS name, e.type, e.voice_id, (SELECT COUNT(*) FROM kg_evidence x WHERE \
         x.entity_id = e.id) AS mentions FROM kg_entities e LEFT JOIN voices v ON v.id = e.voice_id WHERE e.key LIKE ? OR \
         e.id IN (SELECT entity_id FROM kg_aliases WHERE key LIKE ?) ORDER BY (e.key = ?) DESC, mentions DESC LIMIT ?",
        &[s(like.clone()), s(like), s(k), int(limit)],
    )?;
    Ok(Py::List(rows.into_iter().map(Py::Dict).collect()))
}

/// `status(store)`: how big the graph is and what's waiting (DBpedia's counts are the caller's).
pub fn status(st: &Store) -> Result<Dict> {
    ensure(st)?;
    let mut out = db::one(
        st,
        "SELECT (SELECT COUNT(*) FROM kg_entities) AS entities, (SELECT COUNT(*) FROM kg_relations) AS relations, \
         (SELECT COUNT(*) FROM kg_evidence) AS evidence, (SELECT COUNT(*) FROM kg_files WHERE error IS NULL) AS built, \
         (SELECT COUNT(*) FROM kg_files WHERE refined IS NOT NULL) AS refined, (SELECT COUNT(*) FROM kg_files WHERE \
         error IS NOT NULL) AS failed, (SELECT COUNT(*) FROM kg_entities WHERE uri IS NOT NULL) AS linked, \
         (SELECT COUNT(*) FROM kg_pairs WHERE state = 'open') AS pairs, (SELECT COUNT(*) FROM kg_groups) AS groups, \
         (SELECT COUNT(*) FROM kg_bans) AS bans",
        &[],
    )?
    .unwrap_or_default();
    set(&mut out, "waiting", waiting(st)?);
    let types = db::all(
        st,
        "SELECT type, COUNT(*) AS n FROM kg_entities GROUP BY type ORDER BY n DESC",
        &[],
    )?;
    set(
        &mut out,
        "types",
        Py::List(types.into_iter().map(Py::Dict).collect()),
    );
    Ok(out)
}

// --------------------------------------------------------------------------- taking it elsewhere

/// `xml.sax.saxutils.escape`.
pub fn xml_escape(t: &str) -> String {
    t.replace('&', "&amp;")
        .replace('>', "&gt;")
        .replace('<', "&lt;")
}

/// `xml.sax.saxutils.quoteattr`.
pub fn quoteattr(t: &str) -> String {
    let d = xml_escape(t)
        .replace('\n', "&#10;")
        .replace('\r', "&#13;")
        .replace('\t', "&#9;");
    if d.contains('"') {
        if d.contains('\'') {
            format!("\"{}\"", d.replace('"', "&quot;"))
        } else {
            format!("'{d}'")
        }
    } else {
        format!("\"{d}\"")
    }
}

/// `graphml(g)`.
pub fn graphml(g: &View) -> String {
    let mut out: Vec<String> = [
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>",
        "<graphml xmlns=\"http://graphml.graphdrawing.org/xmlns\">",
        "<key id=\"name\" for=\"node\" attr.name=\"name\" attr.type=\"string\"/>",
        "<key id=\"type\" for=\"node\" attr.name=\"type\" attr.type=\"string\"/>",
        "<key id=\"kind\" for=\"node\" attr.name=\"kind\" attr.type=\"string\"/>",
        "<key id=\"label\" for=\"edge\" attr.name=\"label\" attr.type=\"string\"/>",
        "<key id=\"weight\" for=\"edge\" attr.name=\"weight\" attr.type=\"double\"/>",
        "<graph id=\"Fusion\" edgedefault=\"directed\">",
    ]
    .iter()
    .map(|x| (*x).to_string())
    .collect();
    let or_empty = |v: &Py| if v.truthy() { pstr(v) } else { String::new() };
    for n in &g.nodes {
        out.push(format!(
            "<node id={}><data key=\"name\">{}</data><data key=\"type\">{}</data><data key=\"kind\">{}</data></node>",
            quoteattr(&n.id),
            xml_escape(&or_empty(&n.name)),
            xml_escape(&or_empty(&n.typ)),
            xml_escape(n.kind)
        ));
    }
    for (k, e) in g.edges.iter().enumerate() {
        out.push(format!(
            "<edge id=\"e{k}\" source={} target={}><data key=\"label\">{}</data><data key=\"weight\">{}</data></edge>",
            quoteattr(&e.source),
            quoteattr(&e.target),
            xml_escape(&e.label),
            pycompat::float_repr(e.weight)
        ));
    }
    out.push("</graph>".into());
    out.push("</graphml>".into());
    out.join("\n")
}

/// `mermaid(g)`: a Mermaid flowchart of the view.
pub fn mermaid(g: &View) -> String {
    let safe = |v: &Py| -> String {
        let t = if v.truthy() { pstr(v) } else { String::new() };
        let t: String = t
            .chars()
            .map(|c| if "\"[]{}()|<>".contains(c) { ' ' } else { c })
            .collect();
        let t = pycompat::strip(&t).to_string();
        if t.is_empty() { "?".into() } else { t }
    };
    let ids: HashMap<&str, String> = g
        .nodes
        .iter()
        .enumerate()
        .map(|(k, n)| (n.id.as_str(), format!("n{k}")))
        .collect();
    let mut out = vec!["graph LR".to_string()];
    for n in &g.nodes {
        out.push(format!(
            "  {}[\"{} ({})\"]",
            ids[n.id.as_str()],
            safe(&n.name),
            safe(&n.typ)
        ));
    }
    for e in &g.edges {
        if let (Some(a), Some(z)) = (ids.get(e.source.as_str()), ids.get(e.target.as_str())) {
            let arrow = if e.kind == "talk" || e.label == "mentioned with" {
                "---"
            } else {
                "-->"
            };
            out.push(format!("  {a} {arrow}|{}| {z}", safe(&s(e.label.clone()))));
        }
    }
    out.join("\n") + "\n"
}

/// A CSV row as Python's csv.writer (excel dialect) writes it.
pub fn csv_row(fields: &[String]) -> String {
    let mut out: Vec<String> = Vec::with_capacity(fields.len());
    for f in fields {
        if f.contains([',', '"', '\r', '\n']) {
            out.push(format!("\"{}\"", f.replace('"', "\"\"")));
        } else {
            out.push(f.clone());
        }
    }
    if fields.len() == 1 && fields[0].is_empty() {
        return "\"\"\r\n".into();
    }
    out.join(",") + "\r\n"
}

/// A value as csv.writer writes it (None empty, floats as repr).
pub fn csv_value(v: &Py) -> String {
    match v {
        Py::None => String::new(),
        other => pstr(other),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_helpers() {
        assert_eq!(stem("a.b.mp3"), "a.b");
        assert_eq!(stem("noext"), "noext");
        assert_eq!(owner_key("Adeel_Ahmad!"), "adeelahmad");
        assert_eq!(quoteattr("a\"b"), "'a\"b'");
        assert_eq!(quoteattr("a\"b'c"), "\"a&quot;b'c\"");
        assert_eq!(xml_escape("<&>"), "&lt;&amp;&gt;");
        assert_eq!(
            csv_row(&["a,b".into(), "c\"d".into(), "e".into()]),
            "\"a,b\",\"c\"\"d\",e\r\n"
        );
        assert_eq!(meta_how("recorded on"), "on");
    }
}

#[cfg(test)]
mod type_tests {
    #[test]
    fn everyday_words_name_a_type() {
        for (said, t) in [
            ("person", "Person"),
            ("PEOPLE", "Person"),
            ("Companies", "Organization"),
            ("organisation", "Organization"),
            ("cities", "Location"),
            ("place", "Location"),
            ("Events", "Event"),
            ("topics", "Concept"),
        ] {
            assert_eq!(super::type_named(said), Some(t), "{said}");
        }
        assert_eq!(super::type_named("purple"), None);
        assert_eq!(super::type_named(""), None);
    }
}
