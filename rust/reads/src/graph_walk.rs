//! The knowledge graph as a chat reads it (the chat's upgrade, Rust only): people, places and things found by
//! name, another name or type; walks from one through its relations to the recordings and the moments where
//! each is heard; the chain that joins two; and the graph's layers (its groups) walked down to their members
//! and lines. Everything within a scope: a collection's recordings (what isn't heard in them isn't seen),
//! or the whole archive.

use std::collections::{HashMap, HashSet, VecDeque};

use fusion_catalogue::Store;
use fusion_config::Result;
use pycompat::{Dict, Py};

use crate::db::{self, at, i};
use crate::dbpedia::key;
use crate::py::{int, s, str_or_empty};

/// The recordings a chat may see: None, all of them.
pub type Scope<'a> = Option<&'a [i64]>;

/// Something of the graph a search found: an entity (a person who speaks is `v<voice>`, anything else
/// `e<id>`) or a group (`g<id>`, a layer of the graph).
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    pub node: String,
    pub id: i64,
    pub name: String,
    pub typ: String,
    /// Lines that say it (a group: its members), in the scope.
    pub mentions: i64,
    /// Recordings that say it, in the scope.
    pub recordings: i64,
    pub aliases: Vec<String>,
}

/// Where something is heard: a recording and a moment in it (a line), or its metadata (no time).
#[derive(Debug, Clone, PartialEq)]
pub struct Moment {
    pub media_id: i64,
    pub recording: String,
    pub dated: Option<f64>,
    pub t: Option<f64>,
    pub idx: i64,
    pub who: String,
    pub line: String,
}

/// One relation followed: from the node it was reached from to the next, and the lines that say so.
#[derive(Debug, Clone, PartialEq)]
pub struct Link {
    pub relation_id: i64,
    pub hop: usize,
    pub src: String,
    pub typ: String,
    pub dst: String,
    /// The node it leads to: its id, name and type.
    pub to: (String, String, String),
    /// Lines that say so, in the scope.
    pub lines: i64,
    pub moments: Vec<Moment>,
}

/// A walk: where it started, where that is heard, the relations followed, and the recordings all of it
/// comes from (with how many of the moments are in each).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Walk {
    pub start: Option<Found>,
    pub about: String,
    pub moments: Vec<Moment>,
    pub links: Vec<Link>,
    /// A person who speaks: the recordings they speak in (id, name, seconds).
    pub speaks_in: Vec<(i64, String, f64)>,
    /// A group: its summary, the groups above and below it, and its members.
    pub summary: String,
    pub parent: Option<Found>,
    pub children: Vec<Found>,
    pub members: Vec<(Found, Vec<Moment>)>,
    pub recordings: Vec<(i64, String, usize)>,
}

fn txt(v: &Py) -> String {
    str_or_empty(v)
}

/// `x.media_id IN (the scope)`, and its argument.
fn within(col: &str, scope: Scope) -> (String, Vec<Py>) {
    match scope {
        None => ("1".into(), Vec::new()),
        Some(ids) => (
            format!("{col} IN (SELECT value FROM json_each(?))"),
            vec![s(db::ids_json(ids))],
        ),
    }
}

/// The words people use for the graph's types.
fn type_of(t: &str) -> String {
    let k = key(t);
    match k.as_str() {
        "" => String::new(),
        "people" | "person" | "who" | "speaker" | "voice" => "person".into(),
        "place" | "places" | "city" | "country" | "location" | "where" => "location".into(),
        "org" | "company" | "organisation" | "organization" | "business" => "organization".into(),
        "date" | "when" | "day" | "time" => "date".into(),
        "thing" | "item" => "product".into(),
        other if other.len() > 4 && other.ends_with('s') && !other.ends_with("ss") => {
            other[..other.len() - 1].to_string()
        }
        other => other.to_string(),
    }
}

fn recording_name(r: &Dict) -> String {
    let title = at(r, "title");
    if title.truthy() {
        txt(title)
    } else {
        crate::graph::stem_of(at(r, "file"))
    }
}

/// People, places and things whose name or other name holds the words (all of the words first, then any
/// of them), or of a type, the most heard first; and the groups whose title holds them.
pub fn find(st: &Store, name: &str, typ: &str, scope: Scope, limit: usize) -> Result<Vec<Found>> {
    crate::graph::ensure(st)?;
    let k = key(name);
    let t = type_of(typ);
    if k.is_empty() && t.is_empty() {
        return Ok(Vec::new());
    }
    let limit = limit.clamp(1, 50);
    let mut tries: Vec<Vec<String>> = vec![vec![k.clone()]];
    let words: Vec<String> = k
        .split_whitespace()
        .filter(|w| w.chars().count() >= 3)
        .map(str::to_string)
        .collect();
    if words.len() > 1 {
        tries.push(words);
    }
    let mut out: Vec<Found> = Vec::new();
    for keys in tries {
        let (sc, sc_args) = within("x.media_id", scope);
        let mut args: Vec<Py> = Vec::new();
        args.extend(sc_args.clone());
        args.extend(sc_args);
        let mut cond = vec!["e.hidden = 0".to_string()];
        if !k.is_empty() {
            let mut any = Vec::new();
            for w in &keys {
                any.push(
                    "(e.key LIKE ? OR e.id IN (SELECT entity_id FROM kg_aliases WHERE key LIKE ?) OR lower(v.name) LIKE ?)"
                        .to_string(),
                );
                let like = format!("%{w}%");
                args.extend([s(like.clone()), s(like.clone()), s(like)]);
            }
            cond.push(format!("({})", any.join(" OR ")));
        }
        if !t.is_empty() {
            cond.push("(lower(e.type) = ? OR lower(e.type) = ?)".into());
            args.extend([s(t.clone()), s(format!("{t}s"))]);
        }
        args.push(s(k.clone()));
        args.push(int(limit as i64));
        let rows = db::all(
            st,
            &format!(
                "SELECT * FROM (SELECT e.id, COALESCE(v.name, e.name) AS name, e.type, e.voice_id, e.key, \
                 (SELECT COUNT(*) FROM kg_evidence x WHERE x.entity_id = e.id AND {sc}) AS mentions, \
                 (SELECT COUNT(DISTINCT x.media_id) FROM kg_evidence x WHERE x.entity_id = e.id AND {sc}) AS recs \
                 FROM kg_entities e LEFT JOIN voices v ON v.id = e.voice_id WHERE {}) WHERE {} \
                 ORDER BY (key = ?) DESC, mentions DESC, id LIMIT ?",
                cond.join(" AND "),
                if scope.is_some() { "mentions > 0" } else { "1" }
            ),
            &args,
        )?;
        for r in &rows {
            let Some(id) = i(at(r, "id")) else { continue };
            let aliases: Vec<String> = db::all(
                st,
                "SELECT alias FROM kg_aliases WHERE entity_id = ? ORDER BY alias LIMIT 8",
                &[int(id)],
            )?
            .iter()
            .map(|a| txt(at(a, "alias")))
            .collect();
            out.push(Found {
                node: match i(at(r, "voice_id")) {
                    Some(v) => format!("v{v}"),
                    None => format!("e{id}"),
                },
                id,
                name: txt(at(r, "name")),
                typ: txt(at(r, "type")),
                mentions: i(at(r, "mentions")).unwrap_or(0),
                recordings: i(at(r, "recs")).unwrap_or(0),
                aliases,
            });
        }
        if !out.is_empty() {
            break;
        }
    }
    if !k.is_empty() && (t.is_empty() || t == "group") {
        let seen = scoped_nodes(st, scope)?;
        for g in db::all(
            st,
            "SELECT id, level, title, size FROM kg_groups WHERE lower(title) LIKE ? ORDER BY size DESC LIMIT 20",
            &[s(format!("%{}%", pycompat::lower(name.trim())))],
        )? {
            let Some(gid) = i(at(&g, "id")) else { continue };
            let members = group_nodes(st, gid)?;
            let inside = match &seen {
                None => members.len(),
                Some(nodes) => members.iter().filter(|m| nodes.contains(*m)).count(),
            };
            if inside == 0 {
                continue;
            }
            out.push(Found {
                node: format!("g{gid}"),
                id: gid,
                name: txt(at(&g, "title")),
                typ: format!("group, level {}", i(at(&g, "level")).unwrap_or(0)),
                mentions: inside as i64,
                recordings: 0,
                aliases: Vec::new(),
            });
        }
    }
    out.truncate(limit);
    Ok(out)
}

fn group_nodes(st: &Store, gid: i64) -> Result<Vec<String>> {
    Ok(db::all(
        st,
        "SELECT node FROM kg_group_members WHERE group_id = ? ORDER BY node",
        &[int(gid)],
    )?
    .iter()
    .map(|r| txt(at(r, "node")))
    .collect())
}

/// The graph's nodes heard in the scope (None: no limit).
fn scoped_nodes(st: &Store, scope: Scope) -> Result<Option<HashSet<String>>> {
    let Some(ids) = scope else { return Ok(None) };
    let (sc, args) = within("x.media_id", Some(ids));
    let mut nodes: HashSet<String> = ids.iter().map(|m| format!("m{m}")).collect();
    for r in db::all(
        st,
        &format!(
            "SELECT DISTINCT e.id, e.voice_id FROM kg_evidence x JOIN kg_entities e ON e.id = x.entity_id WHERE {sc}"
        ),
        &args,
    )? {
        if let Some(id) = i(at(&r, "id")) {
            nodes.insert(format!("e{id}"));
        }
        if let Some(v) = i(at(&r, "voice_id")) {
            nodes.insert(format!("v{v}"));
        }
    }
    let (sc, args) = within("sp.media_id", Some(ids));
    for r in db::all(
        st,
        &format!(
            "SELECT DISTINCT sp.voice_id FROM speakers sp WHERE sp.voice_id IS NOT NULL AND {sc}"
        ),
        &args,
    )? {
        if let Some(v) = i(at(&r, "voice_id")) {
            nodes.insert(format!("v{v}"));
        }
    }
    Ok(Some(nodes))
}

/// A node as people and tools write it: e12, v3, g5, #12 or 12 (an entity), or a name.
pub enum Start {
    Entity(i64),
    Voice(i64),
    Group(i64),
    Name(String),
}

pub fn start_of(node: &str) -> Start {
    let t = node.trim().trim_start_matches('#');
    let num = |x: &str| x.parse::<i64>().ok().filter(|_| !x.is_empty());
    if let Some(n) = num(t) {
        return Start::Entity(n);
    }
    let mut cs = t.chars();
    match (cs.next(), num(cs.as_str())) {
        (Some('e' | 'E'), Some(n)) => Start::Entity(n),
        (Some('v' | 'V'), Some(n)) => Start::Voice(n),
        (Some('g' | 'G'), Some(n)) => Start::Group(n),
        _ => Start::Name(t.to_string()),
    }
}

/// The entity a node stands for (a voice: the entity that is that person), with what's said of it.
fn entity_row(st: &Store, start: &Start, scope: Scope) -> Result<Option<Dict>> {
    let eid = match start {
        Start::Entity(n) => Some(*n),
        Start::Voice(v) => db::one(
            st,
            "SELECT id FROM kg_entities WHERE voice_id = ? ORDER BY id LIMIT 1",
            &[int(*v)],
        )?
        .and_then(|r| i(at(&r, "id"))),
        Start::Name(n) => find(st, n, "", scope, 5)?
            .into_iter()
            .find(|f| !f.node.starts_with('g'))
            .map(|f| f.id),
        Start::Group(_) => None,
    };
    let Some(eid) = eid else { return Ok(None) };
    db::one(
        st,
        "SELECT e.id, COALESCE(v.name, e.name) AS name, e.type, e.voice_id, e.description, e.notes, e.value FROM \
         kg_entities e LEFT JOIN voices v ON v.id = e.voice_id WHERE e.id = ?",
        &[int(eid)],
    )
}

fn moments_of(st: &Store, col: &str, id: i64, scope: Scope, limit: usize) -> Result<Vec<Moment>> {
    let (sc, sc_args) = within("x.media_id", scope);
    let mut args = vec![int(id)];
    args.extend(sc_args);
    args.push(int(limit as i64));
    Ok(db::all(
        st,
        &format!(
            "SELECT x.media_id, x.idx, x.t, x.quote, COALESCE(vo.name, x.speaker) AS who, sg.text AS line, sg.t0, \
             m.name AS file, m.title, m.dated FROM kg_evidence x JOIN media m ON m.id = x.media_id LEFT JOIN segments \
             sg ON sg.media_id = x.media_id AND sg.idx = x.idx LEFT JOIN speakers sp ON sp.media_id = x.media_id AND \
             sp.label = x.speaker LEFT JOIN voices vo ON vo.id = sp.voice_id WHERE x.{col} = ? AND {sc} \
             ORDER BY (x.idx < 0), m.dated, x.media_id, x.idx LIMIT ?"
        ),
        &args,
    )?
    .iter()
    .map(|r| Moment {
        media_id: i(at(r, "media_id")).unwrap_or(0),
        recording: recording_name(r),
        dated: crate::py::number(at(r, "dated")),
        t: crate::py::number(at(r, "t")).or_else(|| crate::py::number(at(r, "t0"))),
        idx: i(at(r, "idx")).unwrap_or(-1),
        who: txt(at(r, "who")),
        line: if at(r, "line").truthy() {
            txt(at(r, "line"))
        } else {
            txt(at(r, "quote"))
        },
    })
    .collect())
}

fn count_in(st: &Store, col: &str, id: i64, scope: Scope) -> Result<i64> {
    let (sc, sc_args) = within("x.media_id", scope);
    let mut args = vec![int(id)];
    args.extend(sc_args);
    Ok(i(&db::scalar(
        st,
        &format!("SELECT COUNT(*) FROM kg_evidence x WHERE x.{col} = ? AND {sc}"),
        &args,
    )?)
    .unwrap_or(0))
}

fn found_of(st: &Store, row: &Dict, scope: Scope) -> Result<Found> {
    let id = i(at(row, "id")).unwrap_or(0);
    let (sc, sc_args) = within("x.media_id", scope);
    let mut args = vec![int(id)];
    args.extend(sc_args);
    let recs = i(&db::scalar(
        st,
        &format!(
            "SELECT COUNT(DISTINCT x.media_id) FROM kg_evidence x WHERE x.entity_id = ? AND {sc}"
        ),
        &args,
    )?)
    .unwrap_or(0);
    Ok(Found {
        node: match i(at(row, "voice_id")) {
            Some(v) => format!("v{v}"),
            None => format!("e{id}"),
        },
        id,
        name: txt(at(row, "name")),
        typ: txt(at(row, "type")),
        mentions: count_in(st, "entity_id", id, scope)?,
        recordings: recs,
        aliases: db::all(
            st,
            "SELECT alias FROM kg_aliases WHERE entity_id = ? ORDER BY alias LIMIT 8",
            &[int(id)],
        )?
        .iter()
        .map(|a| txt(at(a, "alias")))
        .collect(),
    })
}

/// The relations of one entity that the scope hears (typed ones before "mentioned with"), the most said first.
fn relations_of(st: &Store, eid: i64, scope: Scope, limit: usize) -> Result<Vec<Dict>> {
    let (sc, mut args) = within("x.media_id", scope);
    args.extend([int(eid), int(eid), int(eid), int(limit as i64)]);
    let have = if scope.is_some() { "n > 0" } else { "1" };
    db::all(
        st,
        &format!(
            "SELECT * FROM (SELECT r.id, r.src, r.dst, r.type, (SELECT COUNT(*) FROM kg_evidence x WHERE \
             x.relation_id = r.id AND {sc}) AS n, o.id AS other, COALESCE(ov.name, o.name) AS other_name, o.type AS \
             other_type, o.voice_id AS other_voice FROM kg_relations r JOIN kg_entities o ON o.id = CASE WHEN r.src = ? \
             THEN r.dst ELSE r.src END LEFT JOIN voices ov ON ov.id = o.voice_id WHERE r.hidden = 0 AND o.hidden = 0 \
             AND (r.src = ? OR r.dst = ?)) WHERE {have} ORDER BY (type = 'mentioned with'), n DESC, id LIMIT ?"
        ),
        &args,
    )
}

fn node_of(eid: i64, voice: Option<i64>) -> String {
    match voice {
        Some(v) => format!("v{v}"),
        None => format!("e{eid}"),
    }
}

/// From a node through its relations (`hops` of them, 1 to 3) to the recordings and moments where each
/// is heard; a group: its summary, the groups above and below it, its members and where they're heard.
/// None: no such node (in the scope).
pub fn walk(
    st: &Store,
    node: &str,
    hops: usize,
    scope: Scope,
    per_link: usize,
    max_links: usize,
) -> Result<Option<Walk>> {
    crate::graph::ensure(st)?;
    let mut start = start_of(node);
    if let Start::Name(n) = &start {
        // a name: the best match, an entity or a group
        match find(st, n, "", scope, 1)?.into_iter().next() {
            Some(f) if f.node.starts_with('g') => start = Start::Group(f.id),
            Some(f) => start = Start::Entity(f.id),
            None => return Ok(None),
        }
    }
    if let Start::Group(gid) = start {
        return walk_group(st, gid, scope, per_link.max(1));
    }
    let Some(row) = entity_row(st, &start, scope)? else {
        if let Start::Voice(v) = start {
            return walk_voice(st, v, scope);
        }
        return Ok(None);
    };
    let eid = i(at(&row, "id")).unwrap_or(0);
    let found = found_of(st, &row, scope)?;
    if scope.is_some() && found.mentions == 0 {
        return Ok(None);
    }
    let mut w = Walk {
        about: [
            at(&row, "description"),
            at(&row, "notes"),
            at(&row, "value"),
        ]
        .iter()
        .filter(|v| v.truthy())
        .map(|v| txt(v))
        .collect::<Vec<_>>()
        .join("; "),
        moments: moments_of(st, "entity_id", eid, scope, per_link.max(1) * 3)?,
        ..Walk::default()
    };
    if let Some(v) = i(at(&row, "voice_id")) {
        w.speaks_in = speaks_in(st, v, scope)?;
    }
    let names: HashMap<i64, String> = HashMap::from([(eid, found.name.clone())]);
    let mut names = names;
    let mut seen: HashSet<i64> = HashSet::from([eid]);
    let mut frontier: VecDeque<(i64, usize)> = VecDeque::from([(eid, 0)]);
    let max_links = max_links.clamp(1, 60);
    let hops = hops.clamp(1, 3);
    let mut used: HashSet<i64> = HashSet::new();
    while let Some((at_node, depth)) = frontier.pop_front() {
        if depth >= hops || w.links.len() >= max_links {
            continue;
        }
        let room = (max_links - w.links.len()).min(if depth == 0 { max_links } else { 6 });
        for r in relations_of(st, at_node, scope, room)? {
            let Some(rid) = i(at(&r, "id")) else { continue };
            if !used.insert(rid) {
                continue;
            }
            let other = i(at(&r, "other")).unwrap_or(0);
            let other_name = txt(at(&r, "other_name"));
            names.insert(other, other_name.clone());
            let src = i(at(&r, "src")).unwrap_or(0);
            let dst = i(at(&r, "dst")).unwrap_or(0);
            let name = |x: i64| names.get(&x).cloned().unwrap_or_else(|| format!("e{x}"));
            w.links.push(Link {
                relation_id: rid,
                hop: depth + 1,
                src: name(src),
                typ: txt(at(&r, "type")),
                dst: name(dst),
                to: (
                    node_of(other, i(at(&r, "other_voice"))),
                    other_name,
                    txt(at(&r, "other_type")),
                ),
                lines: i(at(&r, "n")).unwrap_or(0),
                moments: moments_of(st, "relation_id", rid, scope, per_link)?,
            });
            if seen.insert(other) {
                frontier.push_back((other, depth + 1));
            }
            if w.links.len() >= max_links {
                break;
            }
        }
    }
    w.start = Some(found);
    w.recordings = sources(&w);
    Ok(Some(w))
}

fn speaks_in(st: &Store, voice: i64, scope: Scope) -> Result<Vec<(i64, String, f64)>> {
    let (sc, sc_args) = within("sp.media_id", scope);
    let mut args = vec![int(voice)];
    args.extend(sc_args);
    Ok(db::all(
        st,
        &format!(
            "SELECT sp.media_id, m.name AS file, m.title, SUM(sp.seconds) AS secs FROM speakers sp JOIN media m ON m.id = \
             sp.media_id WHERE sp.voice_id = ? AND {sc} GROUP BY sp.media_id ORDER BY m.dated DESC LIMIT 12"
        ),
        &args,
    )?
    .iter()
    .map(|r| {
        (
            i(at(r, "media_id")).unwrap_or(0),
            recording_name(r),
            crate::py::number(at(r, "secs")).unwrap_or(0.0),
        )
    })
    .collect())
}

/// A person who speaks but isn't an entity of the graph: the recordings they speak in.
fn walk_voice(st: &Store, voice: i64, scope: Scope) -> Result<Option<Walk>> {
    let Some(v) = db::one(
        st,
        "SELECT id, name FROM voices WHERE id = ?",
        &[int(voice)],
    )?
    else {
        return Ok(None);
    };
    let speaks = speaks_in(st, voice, scope)?;
    if speaks.is_empty() && scope.is_some() {
        return Ok(None);
    }
    let mut w = Walk {
        start: Some(Found {
            node: format!("v{voice}"),
            id: voice,
            name: txt(at(&v, "name")),
            typ: "Person".into(),
            mentions: 0,
            recordings: speaks.len() as i64,
            aliases: Vec::new(),
        }),
        speaks_in: speaks,
        ..Walk::default()
    };
    w.recordings = sources(&w);
    Ok(Some(w))
}

fn walk_group(st: &Store, gid: i64, scope: Scope, per_member: usize) -> Result<Option<Walk>> {
    let Some(g) = db::one(
        st,
        "SELECT id, level, parent, title, size, summary FROM kg_groups WHERE id = ?",
        &[int(gid)],
    )?
    else {
        return Ok(None);
    };
    let seen = scoped_nodes(st, scope)?;
    let inside = |n: &str| seen.as_ref().is_none_or(|s| s.contains(n));
    let members = group_nodes(st, gid)?;
    if !members.iter().any(|m| inside(m)) {
        return Ok(None);
    }
    let group = |r: &Dict| Found {
        node: format!("g{}", i(at(r, "id")).unwrap_or(0)),
        id: i(at(r, "id")).unwrap_or(0),
        name: txt(at(r, "title")),
        typ: format!("group, level {}", i(at(r, "level")).unwrap_or(0)),
        mentions: i(at(r, "size")).unwrap_or(0),
        recordings: 0,
        aliases: Vec::new(),
    };
    let mut w = Walk {
        start: Some(group(&g)),
        summary: txt(at(&g, "summary")),
        ..Walk::default()
    };
    if let Some(p) = i(at(&g, "parent")) {
        w.parent = db::one(
            st,
            "SELECT id, level, title, size FROM kg_groups WHERE id = ?",
            &[int(p)],
        )?
        .map(|r| group(&r));
    }
    for c in db::all(
        st,
        "SELECT id, level, title, size FROM kg_groups WHERE parent = ? ORDER BY size DESC LIMIT 12",
        &[int(gid)],
    )? {
        let cid = i(at(&c, "id")).unwrap_or(0);
        if group_nodes(st, cid)?.iter().any(|m| inside(m)) {
            w.children.push(group(&c));
        }
    }
    let mut ranked: Vec<(Found, Vec<Moment>)> = Vec::new();
    for m in members.iter().filter(|m| inside(m)) {
        let row = match start_of(m) {
            s @ (Start::Entity(_) | Start::Voice(_)) => entity_row(st, &s, scope)?,
            _ => None,
        };
        let Some(row) = row else { continue };
        let f = found_of(st, &row, scope)?;
        if scope.is_some() && f.mentions == 0 {
            continue;
        }
        let eid = f.id;
        ranked.push((f, moments_of(st, "entity_id", eid, scope, per_member)?));
    }
    ranked.sort_by(|a, b| b.0.mentions.cmp(&a.0.mentions).then(a.0.id.cmp(&b.0.id)));
    ranked.truncate(12);
    w.members = ranked;
    // the recordings the group holds as members (in the scope)
    for m in members.iter().filter(|m| m.starts_with('m') && inside(m)) {
        if let Ok(mid) = m[1..].parse::<i64>()
            && let Some(r) = db::one(
                st,
                "SELECT id, name AS file, title FROM media WHERE id = ?",
                &[int(mid)],
            )?
        {
            w.speaks_in.push((mid, recording_name(&r), 0.0));
        }
    }
    w.recordings = sources(&w);
    Ok(Some(w))
}

/// The recordings a walk's moments come from, with how many of them are in each (most first).
fn sources(w: &Walk) -> Vec<(i64, String, usize)> {
    let mut order: Vec<(i64, String, usize)> = Vec::new();
    let mut add = |id: i64, name: &str| match order.iter_mut().find(|x| x.0 == id) {
        Some(x) => x.2 += 1,
        None => order.push((id, name.to_string(), 1)),
    };
    for m in &w.moments {
        add(m.media_id, &m.recording);
    }
    for l in &w.links {
        for m in &l.moments {
            add(m.media_id, &m.recording);
        }
    }
    for (_, ms) in &w.members {
        for m in ms {
            add(m.media_id, &m.recording);
        }
    }
    for (id, name, _) in &w.speaks_in {
        if !order.iter().any(|x| x.0 == *id) {
            order.push((*id, name.clone(), 0));
        }
    }
    order.sort_by(|a, b| b.2.cmp(&a.2).then(a.0.cmp(&b.0)));
    order
}

/// The shortest chain of relations (heard in the scope) from one node to another, at most `max_hops` long.
pub fn path(
    st: &Store,
    from: &str,
    to: &str,
    scope: Scope,
    max_hops: usize,
) -> Result<Option<Vec<Link>>> {
    let a = entity_row(st, &start_of(from), scope)?.and_then(|r| i(at(&r, "id")));
    let b = entity_row(st, &start_of(to), scope)?.and_then(|r| i(at(&r, "id")));
    let (Some(a), Some(b)) = (a, b) else {
        return Ok(None);
    };
    if a == b {
        return Ok(Some(Vec::new()));
    }
    let mut back: HashMap<i64, (i64, Dict)> = HashMap::new();
    let mut frontier = vec![a];
    let mut seen: HashSet<i64> = HashSet::from([a]);
    'outer: for _ in 0..max_hops.clamp(1, 6) {
        let mut next = Vec::new();
        for n in frontier {
            for r in relations_of(st, n, scope, 200)? {
                let other = i(at(&r, "other")).unwrap_or(0);
                if seen.insert(other) {
                    back.insert(other, (n, r));
                    if other == b {
                        break 'outer;
                    }
                    next.push(other);
                }
            }
        }
        if next.is_empty() {
            break;
        }
        frontier = next;
    }
    if !back.contains_key(&b) {
        return Ok(None);
    }
    let mut chain: Vec<(i64, Dict)> = Vec::new();
    let mut at_node = b;
    while at_node != a {
        let Some((prev, r)) = back.get(&at_node) else {
            return Ok(None);
        };
        chain.push((*prev, r.clone()));
        at_node = *prev;
    }
    chain.reverse();
    let mut names: HashMap<i64, String> = HashMap::new();
    if let Some(r) = entity_row(st, &Start::Entity(a), None)? {
        names.insert(a, txt(at(&r, "name")));
    }
    let mut out = Vec::new();
    for (hop, (_, r)) in chain.iter().enumerate() {
        let other = i(at(r, "other")).unwrap_or(0);
        names.insert(other, txt(at(r, "other_name")));
        let rid = i(at(r, "id")).unwrap_or(0);
        let name = |x: i64| names.get(&x).cloned().unwrap_or_else(|| format!("e{x}"));
        out.push(Link {
            relation_id: rid,
            hop: hop + 1,
            src: name(i(at(r, "src")).unwrap_or(0)),
            typ: txt(at(r, "type")),
            dst: name(i(at(r, "dst")).unwrap_or(0)),
            to: (
                node_of(other, i(at(r, "other_voice"))),
                txt(at(r, "other_name")),
                txt(at(r, "other_type")),
            ),
            lines: i(at(r, "n")).unwrap_or(0),
            moments: moments_of(st, "relation_id", rid, scope, 1)?,
        });
    }
    Ok(Some(out))
}

// --------------------------------------------------------------------------- as text, to cite

/// hh:mm:ss, as citations write it.
pub fn clock(t: f64) -> String {
    crate::text::hms(Some(t), false)
}

fn moment_text(m: &Moment) -> String {
    let line: String = m.line.chars().take(220).collect();
    match m.t.filter(|_| m.idx >= 0) {
        Some(t) => format!(
            "[#{} @ {}] {}{line}",
            m.media_id,
            clock(t),
            if m.who.is_empty() {
                String::new()
            } else {
                format!("{}: ", m.who)
            }
        ),
        None => format!("[#{}] {} ({line})", m.media_id, m.recording),
    }
}

/// What a search found, one per line, with the ids to walk from.
pub fn found_text(found: &[Found]) -> String {
    found
        .iter()
        .map(|f| {
            if f.node.starts_with('g') {
                format!("{} {} ({}, {} members)", f.node, f.name, f.typ, f.mentions)
            } else {
                format!(
                    "{} {} ({}), said {}x in {} recording(s){}",
                    f.node,
                    f.name,
                    if f.typ.is_empty() { "?" } else { &f.typ },
                    f.mentions,
                    f.recordings,
                    if f.aliases.is_empty() {
                        String::new()
                    } else {
                        format!("; also called {}", f.aliases.join(", "))
                    }
                )
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// A walk as text: the start, where it's heard, each relation followed with the lines that say so, and the
/// recordings it all comes from - every moment as [#id @ hh:mm:ss].
pub fn walk_text(w: &Walk) -> String {
    let mut out = Vec::new();
    if let Some(f) = &w.start {
        out.push(found_text(std::slice::from_ref(f)));
    }
    if !w.about.is_empty() {
        out.push(format!(
            "about: {}",
            w.about.chars().take(500).collect::<String>()
        ));
    }
    if !w.summary.is_empty() {
        out.push(format!(
            "summary: {}",
            w.summary.chars().take(1500).collect::<String>()
        ));
    }
    if let Some(p) = &w.parent {
        out.push(format!("part of {} {}", p.node, p.name));
    }
    if !w.children.is_empty() {
        out.push(format!(
            "split into: {}",
            w.children
                .iter()
                .map(|c| format!("{} {}", c.node, c.name))
                .collect::<Vec<_>>()
                .join("; ")
        ));
    }
    if !w.moments.is_empty() {
        out.push("where it's said:".into());
        out.extend(w.moments.iter().map(|m| format!("  {}", moment_text(m))));
    }
    if !w.members.is_empty() {
        out.push("members (the most heard first):".into());
        for (f, ms) in &w.members {
            out.push(format!("  {}", found_text(std::slice::from_ref(f))));
            out.extend(ms.iter().map(|m| format!("    {}", moment_text(m))));
        }
    }
    if !w.links.is_empty() {
        out.push("relations followed:".into());
        for l in &w.links {
            out.push(format!(
                "  {}{} —{}→ {}  [{} {}; next: {} {}]",
                if l.hop > 1 { "  " } else { "" },
                l.src,
                l.typ,
                l.dst,
                l.lines,
                if l.lines == 1 { "line" } else { "lines" },
                l.to.0,
                l.to.2
            ));
            out.extend(l.moments.iter().map(|m| {
                format!(
                    "    {}{}",
                    if l.hop > 1 { "  " } else { "" },
                    moment_text(m)
                )
            }));
        }
    } else if w.start.as_ref().is_some_and(|f| !f.node.starts_with('g')) {
        out.push("no relations heard here".into());
    }
    if !w.speaks_in.is_empty() && w.members.is_empty() {
        out.push(format!(
            "speaks in: {}",
            w.speaks_in
                .iter()
                .map(|(id, n, secs)| format!("[#{id}] {n} ({:.1} min)", secs / 60.0))
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    if !w.recordings.is_empty() {
        out.push(format!(
            "source recordings: {}",
            w.recordings
                .iter()
                .map(|(id, n, k)| {
                    if *k > 0 {
                        format!("[#{id}] {n} ({k} moment{})", if *k == 1 { "" } else { "s" })
                    } else {
                        format!("[#{id}] {n}")
                    }
                })
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    out.join("\n")
}

/// The chain that joins two nodes, as text with a moment for each link.
pub fn path_text(from: &str, links: &[Link]) -> String {
    if links.is_empty() {
        return format!("{from} is the same node");
    }
    let mut out = vec![format!(
        "{} link{}:",
        links.len(),
        if links.len() == 1 { "" } else { "s" }
    )];
    for l in links {
        out.push(format!(
            "  {} —{}→ {} [{} lines]",
            l.src, l.typ, l.dst, l.lines
        ));
        out.extend(l.moments.iter().map(|m| format!("    {}", moment_text(m))));
    }
    out.join("\n")
}

/// The archive agent's graph tools in a collection's chat (ai.rs `graph_tool` with a scope): the same
/// questions, answered from what the collection's recordings say.
pub fn agent_tool(st: &Store, name: &str, a: &Py, scope: &[i64]) -> Result<String> {
    let g = |k: &str| match crate::py::get(a, k) {
        Some(v) if v.truthy() => v.to_str().trim().to_string(),
        _ => String::new(),
    };
    let n = |k: &str, d: i64| match crate::py::get(a, k) {
        Some(v) if v.truthy() => crate::py::py_int(v).unwrap_or(d),
        _ => d,
    };
    let scope = Some(scope);
    match name {
        "graph_search" => {
            let hits = find(
                st,
                &g("name"),
                "",
                scope,
                n("limit", 10).clamp(1, 20) as usize,
            )?;
            Ok(if hits.is_empty() {
                "nothing in this collection's recordings by that name (try part of it, or another spelling)".into()
            } else {
                found_text(&hits)
            })
        }
        "graph_node" | "graph_neighbours" => {
            let id = g("id");
            let hops = if name == "graph_node" {
                1
            } else {
                n("hops", 1).clamp(1, 2) as usize
            };
            let limit = n("limit", 25).clamp(1, 40) as usize;
            Ok(
                match walk(
                    st,
                    &id,
                    hops,
                    scope,
                    if name == "graph_node" { 2 } else { 1 },
                    limit,
                )? {
                    Some(w) => walk_text(&w),
                    None => format!(
                        "{id} isn't heard in this collection's recordings (graph_search finds ids)"
                    ),
                },
            )
        }
        "graph_path" => {
            let (from, to) = (g("from"), g("to"));
            Ok(match path(st, &from, &to, scope, 4)? {
                Some(links) => path_text(&from, &links),
                None => format!("no chain of links heard in this collection joins {from} and {to}"),
            })
        }
        other => Ok(format!("unknown tool {other}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    /// Its folder, gone when the test ends (passed or not).
    struct Gone(std::path::PathBuf);

    impl Drop for Gone {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// A copy of the HTTP fixture's catalogue (6 recordings, a graph built by rules, 4 groups).
    fn fixture() -> (Gone, Arc<Store>) {
        let dir = std::env::temp_dir().join(format!(
            "pytts-graph-walk-{}-{}",
            std::process::id(),
            fastrand::u32(..)
        ));
        std::fs::create_dir_all(&dir).unwrap_or_else(|e| panic!("{e}"));
        let src = concat!(env!("CARGO_MANIFEST_DIR"), "/../fixture/home/pytts.db");
        std::fs::copy(src, dir.join("pytts.db")).unwrap_or_else(|e| panic!("{e}"));
        let st = Store::new(&dir.join("pytts.db").to_string_lossy())
            .and_then(Store::open)
            .unwrap_or_else(|e| panic!("{}", e.message));
        (Gone(dir), Arc::new(st))
    }

    #[test]
    fn finds_by_name_other_name_and_type_within_a_scope() {
        let (dir, st) = fixture();
        let all = find(&st, "lahore", "", None, 10).unwrap();
        assert_eq!(all[0].name, "Lahore", "{all:?}");
        assert!(all[0].recordings >= 2, "{all:?}");
        // another name of it
        let by_alias = find(&st, "pandrah tareekh", "", None, 10).unwrap();
        assert!(
            by_alias.iter().any(|f| f.name == "15 Mar 2024"),
            "{by_alias:?}"
        );
        // a type only: the people, the most heard first
        let people = find(&st, "", "people", None, 10).unwrap();
        assert!(
            !people.is_empty() && people.iter().all(|f| f.typ == "Person"),
            "{people:?}"
        );
        // a person who speaks is v<voice>
        assert!(
            find(&st, "hina", "", None, 5).unwrap()[0]
                .node
                .starts_with('v')
        );
        // the groups (the graph's layers) by their titles
        assert!(
            find(&st, "party", "", None, 10)
                .unwrap()
                .iter()
                .any(|f| f.node.starts_with('g'))
        );
        // only what the scope's recordings say: Lahore is said in #1 and #3, not in #2 alone
        let lahore_in = |ids: &[i64]| find(&st, "lahore", "Location", Some(ids), 10).unwrap();
        assert!(lahore_in(&[2]).is_empty());
        let one = lahore_in(&[1]);
        assert_eq!((one[0].recordings, one.len()), (1, 1), "{one:?}");
        assert!(find(&st, "", "", None, 10).unwrap().is_empty());
        drop(dir);
    }

    #[test]
    fn walks_end_at_recordings_and_moments() {
        let (dir, st) = fixture();
        let party = find(&st, "party", "Event", None, 1).unwrap().remove(0);
        let w = walk(&st, &party.node, 2, None, 2, 20).unwrap().unwrap();
        assert!(!w.moments.is_empty() && !w.links.is_empty());
        assert!(
            w.links.iter().any(|l| l.hop == 2),
            "two hops out: {:?}",
            w.links
        );
        assert!(
            w.links
                .iter()
                .all(|l| l.moments.iter().all(|m| m.media_id > 0))
        );
        let text = walk_text(&w);
        assert!(text.contains("[#1 @ 00:00:"), "{text}");
        assert!(text.contains("source recordings: [#"), "{text}");
        // within #3 only: what #1 says isn't there
        let lahore = find(&st, "lahore", "", None, 1).unwrap().remove(0);
        let w3 = walk(&st, &lahore.node, 1, Some(&[3]), 2, 20)
            .unwrap()
            .unwrap();
        assert!(
            w3.recordings.iter().all(|r| r.0 == 3),
            "{:?}",
            w3.recordings
        );
        assert!(walk_text(&w3).contains("[#3 @"), "{}", walk_text(&w3));
        assert!(
            walk(&st, &lahore.node, 1, Some(&[2]), 2, 20)
                .unwrap()
                .is_none()
        );
        // by name, and a group down to its members and lines
        assert!(walk(&st, "Sara", 1, None, 1, 5).unwrap().is_some());
        let g = walk(&st, "g2", 1, None, 1, 5).unwrap().unwrap();
        assert!(!g.members.is_empty() && walk_text(&g).contains("members"));
        assert!(walk(&st, "e99999", 1, None, 1, 5).unwrap().is_none());
        // the chain between two
        let chain = path(&st, "Tariq", "Rashid", None, 4).unwrap().unwrap();
        assert_eq!(chain.len(), 1);
        assert!(path_text("Tariq", &chain).contains("[#"), "{chain:?}");
        drop(dir);
    }

    #[test]
    fn the_agent_in_a_collection_sees_only_its_recordings() {
        let (dir, st) = fixture();
        let a = |name: &str, args: Py| agent_tool(&st, name, &args, &[2]).unwrap();
        let none = a("graph_search", crate::py::dict([("name", s("Lahore"))]));
        assert!(none.starts_with("nothing in this collection"), "{none}");
        let khan = a("graph_search", crate::py::dict([("name", s("Khan"))]));
        assert!(khan.contains("Khan"), "{khan}");
        let id = khan
            .split_whitespace()
            .next()
            .unwrap_or_default()
            .to_string();
        let node = a("graph_node", crate::py::dict([("id", s(id.clone()))]));
        assert!(node.contains("[#2") && !node.contains("[#5"), "{node}");
        let far = a("graph_neighbours", crate::py::dict([("id", s("e7"))]));
        assert!(far.contains("isn't heard in this collection"), "{far}");
        drop(dir);
    }

    fn call(a: &mut crate::ai::Agent, name: &str, args: Py) -> String {
        a.tool(&s(name), &args)
            .unwrap_or_else(|e| panic!("{name}: {}: {}", e.kind, e.message))
    }

    /// A collection's chat (the archive agent with a scope) reads, searches, lists and walks only its
    /// recordings; a recording's chat is given only its own lines.
    #[test]
    fn collection_and_recording_chats_stay_in_their_scope() {
        let (dir, st) = fixture();
        let cfg = Arc::new(fusion_config::Settings::defaults(
            &fusion_config::settings::PATHS,
        ));
        let client = crate::llm::Client::from_settings(&cfg).unwrap_or_else(|e| panic!("{e:?}"));
        let mut a = crate::ai::Agent::new(
            st.clone(),
            client,
            cfg,
            None,
            8,
            false,
            Some(&[2, 5]),
            "Budgets",
        );
        let out = call(
            &mut a,
            "read_transcript",
            crate::py::dict([("file_id", int(1))]),
        );
        assert!(out.contains("isn't in the collection \"Budgets\""), "{out}");
        assert!(
            call(&mut a, "file_info", crate::py::dict([("file_id", int(3))]))
                .contains("isn't in the collection")
        );
        assert!(
            call(
                &mut a,
                "read_transcript",
                crate::py::dict([("file_id", int(2))])
            )
            .starts_with("#2 ")
        );
        let found = call(
            &mut a,
            "search_transcripts",
            crate::py::dict([("query", s("party OR budget OR lahore OR khan"))]),
        );
        let ids: Vec<&str> = found
            .lines()
            .filter_map(|l| l.strip_prefix('#'))
            .filter_map(|l| l.split_whitespace().next())
            .collect();
        assert!(
            !ids.is_empty() && ids.iter().all(|i| *i == "2" || *i == "5"),
            "{found}"
        );
        let lahore = call(
            &mut a,
            "graph_search",
            crate::py::dict([("name", s("Lahore"))]),
        );
        assert!(lahore.starts_with("nothing in this collection"), "{lahore}");
        let khan = call(&mut a, "graph_node", crate::py::dict([("id", s("e11"))]));
        assert!(khan.contains("[#2") && !khan.contains("[#3"), "{khan}");
        let path = call(
            &mut a,
            "graph_path",
            crate::py::dict([("from", s("Lahore")), ("to", s("Ali"))]),
        );
        assert!(path.starts_with("no chain"), "{path}");
        let people = call(&mut a, "list_speakers", crate::py::dict([]));
        assert!(
            people.contains("Ali") && !people.contains("Sara") && !people.contains("Unknown"),
            "{people}"
        );
        // without a scope (the archive's chat) everything is there, as the original has it
        let cfg = Arc::new(fusion_config::Settings::defaults(
            &fusion_config::settings::PATHS,
        ));
        let client = crate::llm::Client::from_settings(&cfg).unwrap_or_else(|e| panic!("{e:?}"));
        let mut all = crate::ai::Agent::new(st.clone(), client, cfg, None, 8, false, None, "");
        assert!(
            call(
                &mut all,
                "graph_search",
                crate::py::dict([("name", s("Lahore"))])
            )
            .contains("Lahore (Location)")
        );
        assert!(
            call(
                &mut all,
                "read_transcript",
                crate::py::dict([("file_id", int(1))])
            )
            .starts_with("#1 ")
        );
        // a recording's chat: its own lines and nothing else
        let rec = crate::ai::Recording::load(&st, 1).unwrap_or_else(|e| panic!("{}", e.message));
        let two = crate::ai::Recording::load(&st, 2).unwrap_or_else(|e| panic!("{}", e.message));
        for budget in [100_000, 1600] {
            let ctx = crate::ai::context_for(&rec, "budget kitchen party", budget, "");
            assert!(
                !ctx.is_empty() && rec.lines.iter().any(|l| ctx.contains(l.as_str())),
                "{ctx}"
            );
            assert!(two.lines.iter().all(|l| !ctx.contains(l.as_str())), "{ctx}");
        }
        drop(dir);
    }
}
