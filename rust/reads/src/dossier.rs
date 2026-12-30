//! One thing of the graph (a topic, a person, a place...) as a page laid out in three panes (ADR-095): what it is,
//! what's said about it, its connections grouped by kind, where it comes up (recordings and documents, with how many
//! mentions each) and its quotes, a page of each at a time; and a reader for one of those sources with every mention
//! of it marked, to step through one at a time. The web app's topic and person pages and the MCP tools read these.
//!
//! - `GET /api/graph/node/{nid}/dossier?page=&per=&qpage=&qper=`: the left rail of the page.
//! - `GET /api/graph/node/{nid}/reader?media_id=` (or `resource_id=`): a source's lines and the marks in them.
//!
//! `nid` is `e<entity>` or `v<voice>` (a person who speaks, with or without an entity of the graph).

use fusion_catalogue::Store;
use fusion_config::Result;
use indexmap::IndexMap;
use pycompat::{Dict, Py};

use crate::db::{self, at, i, set};
use crate::graph::{self as G, pstr};
use crate::py::{int, s};

/// The most lines a reader returns for one source (a long recording is a few thousand).
const READER_LINES: i64 = 5000;

fn rows(v: Vec<Dict>) -> Py {
    Py::List(v.into_iter().map(Py::Dict).collect())
}

fn obj(pairs: Vec<(&str, Py)>) -> Dict {
    let mut d = Dict::new();
    for (k, v) in pairs {
        set(&mut d, k, v);
    }
    d
}

fn has_table(st: &Store, name: &str) -> Result<bool> {
    Ok(db::one(
        st,
        "SELECT 1 AS n FROM sqlite_master WHERE type IN ('table', 'view') AND name = ?",
        &[s(name)],
    )?
    .is_some())
}

/// `(entity id, voice id)` of a node: `e<id>` (and its voice, if it is a person who speaks) or `v<id>` (and the
/// entity that stands for that voice in the graph, if there is one).
pub fn resolve(st: &Store, nid: &str) -> Result<(Option<i64>, Option<i64>)> {
    G::ensure(st)?;
    let rest = nid.get(1..).unwrap_or("");
    let num = rest.parse::<i64>().map_err(|_| {
        db::value_error(format!("{nid}: not a thing of the graph (e<id> or v<id>)"))
    })?;
    if nid.starts_with('e') {
        let Some(e) = db::one(
            st,
            "SELECT id, voice_id FROM kg_entities WHERE id = ?",
            &[int(num)],
        )?
        else {
            return Err(db::lookup_error("no such entity"));
        };
        return Ok((Some(num), i(at(&e, "voice_id"))));
    }
    if nid.starts_with('v') {
        if db::one(st, "SELECT id FROM voices WHERE id = ?", &[int(num)])?.is_none() {
            return Err(db::lookup_error("no such voice"));
        }
        let e = db::one(
            st,
            "SELECT id FROM kg_entities WHERE voice_id = ? ORDER BY id LIMIT 1",
            &[int(num)],
        )?;
        return Ok((e.and_then(|r| i(at(&r, "id"))), Some(num)));
    }
    Err(db::value_error(format!(
        "{nid}: not a thing of the graph (e<id> or v<id>)"
    )))
}

/// The kind of a recording or resource in words a person uses.
fn media_kind(has_video: &Py, ext: &Py) -> &'static str {
    if has_video.truthy() {
        return "video";
    }
    match pstr(ext)
        .trim_start_matches('.')
        .to_ascii_lowercase()
        .as_str()
    {
        "pdf" | "doc" | "docx" | "txt" | "md" | "rtf" | "odt" | "epub" => "document",
        "eml" | "mbox" => "email",
        "jpg" | "jpeg" | "png" | "heic" | "webp" | "gif" => "picture",
        _ => "recording",
    }
}

fn page_args(page: i64, per: i64) -> (i64, i64) {
    let per = per.clamp(1, 100);
    (page.max(1), per)
}

/// `dossier(store, nid, page, per, qpage, qper)`: the page's left rail (see the module's docs).
pub fn dossier(st: &Store, nid: &str, page: i64, per: i64, qpage: i64, qper: i64) -> Result<Py> {
    let (eid, vid) = resolve(st, nid)?;
    let (page, per) = page_args(page, per);
    let (qpage, qper) = page_args(qpage, qper);
    let mut out = Dict::new();
    set(&mut out, "node", s(nid));
    set(&mut out, "entity_id", eid.map_or(Py::None, int));
    set(&mut out, "voice_id", vid.map_or(Py::None, int));

    // what it is
    let entity = match eid {
        Some(id) => db::one(
            st,
            "SELECT id, name, type, description, notes, uri, link_state, link_score, wikidata, hidden, kept, origin, voice_id, \
             profile FROM kg_entities WHERE id = ?",
            &[int(id)],
        )
        .or_else(|_| {
            db::one(
                st,
                "SELECT id, name, type, description, notes, uri, link_state, link_score, wikidata, hidden, kept, origin, \
                 voice_id, NULL AS profile FROM kg_entities WHERE id = ?",
                &[int(id)],
            )
        })?,
        None => None,
    };
    let voice = match vid {
        Some(v) => db::one(
            st,
            "SELECT v.id, v.name, COALESCE(v.auto, 0) AS auto, (SELECT COUNT(DISTINCT media_id) FROM speakers WHERE \
             voice_id = v.id) AS recordings, (SELECT SUM(seconds) FROM speakers WHERE voice_id = v.id) AS seconds \
             FROM voices v WHERE v.id = ?",
            &[int(v)],
        )?,
        None => None,
    };
    let name = entity
        .as_ref()
        .map(|e| at(e, "name").clone())
        .or_else(|| voice.as_ref().map(|v| at(v, "name").clone()))
        .unwrap_or(Py::None);
    let typ = match (&entity, vid) {
        (Some(e), _) => at(e, "type").clone(),
        (None, Some(_)) => s("Person"),
        _ => Py::None,
    };
    set(&mut out, "name", name);
    set(&mut out, "type", typ);
    set(
        &mut out,
        "entity",
        entity.clone().map_or(Py::None, Py::Dict),
    );
    set(&mut out, "voice", voice.map_or(Py::None, Py::Dict));
    let aliases = match eid {
        Some(id) => db::all(
            st,
            "SELECT alias, origin FROM kg_aliases WHERE entity_id = ? ORDER BY alias",
            &[int(id)],
        )?,
        None => Vec::new(),
    };
    set(&mut out, "aliases", rows(aliases));

    // what's said about it: its description, what each connection says, the claims stated about it
    let mut said: Vec<Py> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut add = |text: String, from: &str, other: Py| {
        let t = text.trim().to_string();
        if !t.is_empty() && seen.insert(t.to_lowercase()) {
            said.push(Py::Dict(obj(vec![
                ("text", s(t)),
                ("from", s(from)),
                ("other", other),
            ])));
        }
    };
    if let Some(e) = &entity
        && at(e, "description").truthy()
    {
        add(pstr(at(e, "description")), "description", Py::None);
    }
    if let Some(id) = eid {
        for r in db::all(
            st,
            "SELECT r.description, o.name AS other FROM kg_relations r JOIN kg_entities o ON o.id = CASE WHEN r.src = ? \
             THEN r.dst ELSE r.src END WHERE (r.src = ? OR r.dst = ?) AND COALESCE(r.hidden, 0) = 0 AND r.description \
             IS NOT NULL AND r.description != '' ORDER BY r.id LIMIT 200",
            &[int(id), int(id), int(id)],
        )? {
            add(
                pstr(at(&r, "description")),
                "connection",
                at(&r, "other").clone(),
            );
        }
        if has_table(st, "kg_claims")? {
            for c in db::all(
                st,
                "SELECT claim FROM kg_claims WHERE (subject_id = ? OR object_id = ?) AND status = 'true' ORDER BY id \
                 LIMIT 100",
                &[int(id), int(id)],
            )? {
                add(pstr(at(&c, "claim")), "claim", Py::None);
            }
        }
    }
    set(&mut out, "said", Py::List(said));

    // its connections, grouped by how they read from here
    let mut groups: IndexMap<String, (Py, Vec<Py>, i64)> = IndexMap::new();
    if let Some(id) = eid {
        let both = crate::graph_links::two_way_types(st)?;
        let rev = crate::graph_links::reverse_of(st)?;
        for r in db::all(
            st,
            "SELECT r.id, r.type, r.description, r.origin, COALESCE(r.hidden, 0) AS hidden, r.src, o.id AS other, \
             o.name AS other_name, o.type AS other_type, o.voice_id AS other_voice, (SELECT COUNT(*) FROM kg_evidence v \
             WHERE v.relation_id = r.id) AS n FROM kg_relations r JOIN kg_entities o ON o.id = CASE WHEN r.src = ? \
             THEN r.dst ELSE r.src END WHERE (r.src = ? OR r.dst = ?) AND COALESCE(o.hidden, 0) = 0 \
             ORDER BY n DESC, r.type LIMIT 500",
            &[int(id), int(id), int(id)],
        )? {
            let typ = pstr(at(&r, "type"));
            let outgoing = i(at(&r, "src")) == Some(id);
            let (label, reversed) = if outgoing || both.contains(&typ) {
                (typ.clone(), false)
            } else {
                match rev.get(&typ) {
                    Some(t) => (t.clone(), false),
                    None => (typ.clone(), true),
                }
            };
            let key = format!("{}{label}", if reversed { "<" } else { "" });
            let other_node = match i(at(&r, "other_voice")) {
                Some(v) => format!("v{v}"),
                None => format!("e{}", pstr(at(&r, "other"))),
            };
            let item = obj(vec![
                ("relation_id", at(&r, "id").clone()),
                ("node", s(other_node)),
                ("name", at(&r, "other_name").clone()),
                ("type", at(&r, "other_type").clone()),
                ("description", at(&r, "description").clone()),
                ("origin", at(&r, "origin").clone()),
                ("hidden", Py::Bool(at(&r, "hidden").truthy())),
                ("n", at(&r, "n").clone()),
            ]);
            let g = groups
                .entry(key)
                .or_insert_with(|| (s(label.clone()), Vec::new(), 0));
            g.1.push(Py::Dict(item));
            g.2 += 1;
            let _ = reversed;
        }
    }
    let mut conns: Vec<(String, Py, Vec<Py>, i64)> = groups
        .into_iter()
        .map(|(k, (l, v, n))| (k, l, v, n))
        .collect();
    conns.sort_by(|a, b| b.3.cmp(&a.3).then_with(|| a.0.cmp(&b.0)));
    let total_links: i64 = conns.iter().map(|c| c.3).sum();
    let connections: Vec<Py> = conns
        .into_iter()
        .map(|(k, label, items, n)| {
            Py::Dict(obj(vec![
                ("type", label),
                ("reversed", Py::Bool(k.starts_with('<'))),
                ("n", int(n)),
                ("items", Py::List(items)),
            ]))
        })
        .collect();
    set(&mut out, "connections", Py::List(connections));

    // where it comes up: recordings (and documents read into the graph), most mentions first
    let mut sources: Vec<Dict> = Vec::new();
    if let Some(id) = eid {
        for r in db::all(
            st,
            "SELECT v.media_id, COUNT(*) AS mentions, COALESCE(m.title, m.name) AS title, m.name AS file, m.dated, \
             m.duration, m.has_video, m.ext, (SELECT COUNT(DISTINCT label) FROM speakers sp WHERE sp.media_id = \
             v.media_id) AS speakers, (SELECT COUNT(*) FROM segments sg WHERE sg.media_id = v.media_id) AS lines, \
             MIN(v.t) AS first_t FROM kg_evidence v JOIN media m ON m.id = v.media_id WHERE v.entity_id = ? AND \
             v.idx >= 0 AND v.media_id NOT IN (SELECT media_id FROM media_class WHERE COALESCE(chosen, auto) = 'trashed') \
             GROUP BY v.media_id ORDER BY mentions DESC, m.dated DESC",
            &[int(id)],
        )? {
            let kind = media_kind(at(&r, "has_video"), at(&r, "ext"));
            sources.push(obj(vec![
                ("media_id", at(&r, "media_id").clone()),
                ("resource_id", Py::None),
                ("title", s(G::stem_of(at(&r, "title")))),
                ("kind", s(kind)),
                ("dated", at(&r, "dated").clone()),
                ("duration", at(&r, "duration").clone()),
                ("speakers", at(&r, "speakers").clone()),
                ("lines", at(&r, "lines").clone()),
                ("pages", Py::None),
                ("mentions", at(&r, "mentions").clone()),
                ("first_t", at(&r, "first_t").clone()),
            ]));
        }
        if has_table(st, "kg_resource_evidence")? && has_table(st, "resources")? {
            for r in db::all(
                st,
                "SELECT x.resource_id, COUNT(*) AS mentions, COALESCE(rs.name, rs.uid) AS title, rs.kind, MIN(x.page) AS \
                 first_page, MAX(x.page) AS last_page FROM kg_resource_evidence x JOIN resources rs ON rs.id = \
                 x.resource_id JOIN kg_entities e ON e.key = x.entity_key WHERE e.id = ? AND rs.media_id IS NULL AND rs.state != 'trashed' GROUP \
                 BY x.resource_id ORDER BY mentions DESC",
                &[int(id)],
            )? {
                sources.push(obj(vec![
                    ("media_id", Py::None),
                    ("resource_id", at(&r, "resource_id").clone()),
                    ("title", at(&r, "title").clone()),
                    ("kind", at(&r, "kind").clone()),
                    ("dated", Py::None),
                    ("duration", Py::None),
                    ("speakers", Py::None),
                    ("lines", Py::None),
                    ("pages", at(&r, "last_page").clone()),
                    ("mentions", at(&r, "mentions").clone()),
                    ("first_t", Py::None),
                ]));
            }
            sources.sort_by(|a, b| {
                i(at(b, "mentions"))
                    .unwrap_or(0)
                    .cmp(&i(at(a, "mentions")).unwrap_or(0))
            });
        }
    } else if let Some(v) = vid {
        // a person the graph hasn't picked out yet: the recordings they speak in, the most lines first
        for r in db::all(
            st,
            "SELECT sp.media_id, COUNT(sg.id) AS mentions, COALESCE(m.title, m.name) AS title, m.dated, m.duration, \
             m.has_video, m.ext, (SELECT COUNT(DISTINCT label) FROM speakers x WHERE x.media_id = sp.media_id) AS \
             speakers, MIN(sg.t0) AS first_t FROM speakers sp JOIN media m ON m.id = sp.media_id LEFT JOIN segments sg \
             ON sg.media_id = sp.media_id AND sg.speaker = sp.label WHERE sp.voice_id = ? GROUP BY sp.media_id ORDER \
             BY m.dated DESC",
            &[int(v)],
        )? {
            let kind = media_kind(at(&r, "has_video"), at(&r, "ext"));
            sources.push(obj(vec![
                ("media_id", at(&r, "media_id").clone()),
                ("resource_id", Py::None),
                ("title", s(G::stem_of(at(&r, "title")))),
                ("kind", s(kind)),
                ("dated", at(&r, "dated").clone()),
                ("duration", at(&r, "duration").clone()),
                ("speakers", at(&r, "speakers").clone()),
                ("lines", Py::None),
                ("pages", Py::None),
                ("mentions", at(&r, "mentions").clone()),
                ("first_t", at(&r, "first_t").clone()),
            ]));
        }
    }
    let total_sources = sources.len() as i64;
    let dates: Vec<f64> = sources
        .iter()
        .filter_map(|x| crate::py::number(at(x, "dated")))
        .collect();
    let from = (page - 1) * per;
    let shown: Vec<Dict> = sources
        .into_iter()
        .skip(usize::try_from(from).unwrap_or(0))
        .take(usize::try_from(per).unwrap_or(10))
        .collect();
    set(
        &mut out,
        "sources",
        Py::Dict(obj(vec![
            ("total", int(total_sources)),
            ("page", int(page)),
            ("per", int(per)),
            ("items", rows(shown)),
        ])),
    );

    // its quotes, newest first
    let (total_quotes, quotes) = match eid {
        Some(id) => {
            let n = db::one(
                st,
                "SELECT COUNT(*) AS n FROM kg_evidence WHERE entity_id = ? AND idx >= 0",
                &[int(id)],
            )?
            .and_then(|r| i(at(&r, "n")))
            .unwrap_or(0);
            let q = db::all(
                st,
                "SELECT v.id, v.media_id, v.idx, v.a, v.b, v.t, v.quote, v.origin, v.how, COALESCE(m.title, m.name) AS \
                 title, m.dated, COALESCE(vo.name, v.speaker) AS said_by, sg.text AS line FROM kg_evidence v JOIN media \
                 m ON m.id = v.media_id LEFT JOIN speakers sp ON sp.media_id = v.media_id AND sp.label = v.speaker LEFT \
                 JOIN voices vo ON vo.id = sp.voice_id LEFT JOIN segments sg ON sg.media_id = v.media_id AND sg.idx = \
                 v.idx WHERE v.entity_id = ? AND v.idx >= 0 ORDER BY m.dated DESC, v.media_id, v.idx LIMIT ? OFFSET ?",
                &[int(id), int(qper), int((qpage - 1) * qper)],
            )?;
            let q = q
                .into_iter()
                .map(|mut r| {
                    let t = G::stem_of(at(&r, "title"));
                    set(&mut r, "title", s(t));
                    r
                })
                .collect();
            (n, q)
        }
        None => (0, Vec::new()),
    };
    set(
        &mut out,
        "quotes",
        Py::Dict(obj(vec![
            ("total", int(total_quotes)),
            ("page", int(qpage)),
            ("per", int(qper)),
            ("items", rows(quotes)),
        ])),
    );

    // who says it most
    let said_by = match eid {
        Some(id) => db::all(
            st,
            "SELECT COALESCE(vo.name, v.speaker) AS name, sp.voice_id, COUNT(*) AS n FROM kg_evidence v LEFT JOIN \
             speakers sp ON sp.media_id = v.media_id AND sp.label = v.speaker LEFT JOIN voices vo ON vo.id = \
             sp.voice_id WHERE v.entity_id = ? AND v.idx >= 0 AND v.speaker IS NOT NULL GROUP BY 1, 2 ORDER BY n DESC \
             LIMIT 10",
            &[int(id)],
        )?,
        None => Vec::new(),
    };
    set(&mut out, "said_by", rows(said_by));
    set(&mut out, "people", Py::List(people(st, eid, vid)?));
    set(&mut out, "places", Py::List(places(st, eid, vid)?));
    let first = dates.iter().copied().fold(f64::INFINITY, f64::min);
    let last = dates.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    set(
        &mut out,
        "counts",
        Py::Dict(obj(vec![
            ("connections", int(total_links)),
            ("sources", int(total_sources)),
            ("quotes", int(total_quotes)),
            (
                "first",
                if first.is_finite() {
                    Py::Float(first)
                } else {
                    Py::None
                },
            ),
            (
                "last",
                if last.is_finite() {
                    Py::Float(last)
                } else {
                    Py::None
                },
            ),
        ])),
    );
    Ok(Py::Dict(out))
}

/// A place by entity id: its name, how it ties in, and how often it comes up.
type Place = (i64, (Py, Vec<String>, i64));

/// The most people and places a page lists.
const PEOPLE: usize = 24;

/// One person on the page: by voice when they speak (`v<id>`), else by entity; what ties them to this thing.
struct Who {
    name: Py,
    node: String,
    voice_id: Option<i64>,
    roles: Vec<String>,
    n: i64,
}

/// The people of a thing: who says it, the people it's connected to in the graph and, for a person, who they talk
/// with; each with a clip of their voice (their longest line) when they speak.
fn people(st: &Store, eid: Option<i64>, vid: Option<i64>) -> Result<Vec<Py>> {
    let mut all: IndexMap<String, Who> = IndexMap::new();
    let mut put =
        |key: String, name: Py, node: String, voice: Option<i64>, role: String, n: i64| {
            let w = all.entry(key).or_insert_with(|| Who {
                name: Py::None,
                node: String::new(),
                voice_id: None,
                roles: Vec::new(),
                n: 0,
            });
            if !w.name.truthy() {
                w.name = name;
            }
            if w.node.is_empty() || node.starts_with('v') {
                w.node = node;
            }
            w.voice_id = w.voice_id.or(voice);
            if !w.roles.contains(&role) {
                w.roles.push(role);
            }
            w.n += n;
        };
    if let Some(id) = eid {
        for r in db::all(
            st,
            "SELECT vo.name, sp.voice_id, COUNT(*) AS n FROM kg_evidence v JOIN speakers sp ON sp.media_id = v.media_id \
             AND sp.label = v.speaker JOIN voices vo ON vo.id = sp.voice_id WHERE v.entity_id = ? AND v.idx >= 0 AND \
             sp.voice_id IS NOT NULL AND (? IS NULL OR sp.voice_id != ?) GROUP BY sp.voice_id ORDER BY n DESC LIMIT 40",
            &[
                int(id),
                vid.map_or(Py::None, int),
                vid.map_or(Py::None, int),
            ],
        )? {
            let v = i(at(&r, "voice_id"));
            put(
                format!("v{}", v.unwrap_or(0)),
                at(&r, "name").clone(),
                format!("v{}", v.unwrap_or(0)),
                v,
                "says it".into(),
                i(at(&r, "n")).unwrap_or(0),
            );
        }
        for r in db::all(
            st,
            "SELECT o.id, o.name, o.voice_id, r.type, r.src, (SELECT COUNT(*) FROM kg_evidence x WHERE x.relation_id = r.id) \
             AS n FROM kg_relations r JOIN kg_entities o ON o.id = CASE WHEN r.src = ? THEN r.dst ELSE r.src END WHERE \
             (r.src = ? OR r.dst = ?) AND o.type = 'Person' AND COALESCE(r.hidden, 0) = 0 AND COALESCE(o.hidden, 0) = 0 \
             ORDER BY n DESC LIMIT 80",
            &[int(id), int(id), int(id)],
        )? {
            let v = i(at(&r, "voice_id"));
            if v.is_some() && v == vid {
                continue;
            }
            let node = match v {
                Some(v) => format!("v{v}"),
                None => format!("e{}", pstr(at(&r, "id"))),
            };
            put(
                node.clone(),
                at(&r, "name").clone(),
                node,
                v,
                pstr(at(&r, "type")).replace('_', " ").to_lowercase(),
                i(at(&r, "n")).unwrap_or(0),
            );
        }
    }
    if let Some(v) = vid {
        for r in db::all(
            st,
            "SELECT o.voice_id, vo.name, COUNT(DISTINCT o.media_id) AS n FROM speakers me JOIN speakers o ON o.media_id = \
             me.media_id AND o.label != me.label JOIN voices vo ON vo.id = o.voice_id WHERE me.voice_id = ? AND \
             o.voice_id != ? GROUP BY o.voice_id ORDER BY n DESC LIMIT 40",
            &[int(v), int(v)],
        )? {
            let o = i(at(&r, "voice_id"));
            put(
                format!("v{}", o.unwrap_or(0)),
                at(&r, "name").clone(),
                format!("v{}", o.unwrap_or(0)),
                o,
                "talks with".into(),
                i(at(&r, "n")).unwrap_or(0),
            );
        }
    }
    let mut list: Vec<Who> = all.into_values().collect();
    list.sort_by_key(|w| std::cmp::Reverse(w.n));
    list.truncate(PEOPLE);
    let mut out = Vec::new();
    for w in list {
        let clip = match w.voice_id {
            Some(v) => db::one(
                st,
                "SELECT sg.media_id, sg.t0, sg.t1, COALESCE(m.title, m.name) AS title FROM segments sg JOIN speakers sp ON \
                 sp.media_id = sg.media_id AND sp.label = sg.speaker JOIN media m ON m.id = sg.media_id WHERE \
                 sp.voice_id = ? AND sg.t0 IS NOT NULL ORDER BY (sg.t1 - sg.t0) DESC LIMIT 1",
                &[int(v)],
            )?,
            None => None,
        };
        out.push(Py::Dict(obj(vec![
            ("name", w.name),
            ("node", s(w.node)),
            ("voice_id", w.voice_id.map_or(Py::None, int)),
            ("roles", Py::List(w.roles.into_iter().map(s).collect())),
            ("n", int(w.n)),
            ("clip", clip.map_or(Py::None, Py::Dict)),
        ])));
    }
    Ok(out)
}

/// The places of a thing: places it's connected to in the graph and, for a person, the places they talk about.
fn places(st: &Store, eid: Option<i64>, vid: Option<i64>) -> Result<Vec<Py>> {
    let mut all: IndexMap<i64, (Py, Vec<String>, i64)> = IndexMap::new();
    let mut put = |id: i64, name: Py, role: String, n: i64| {
        let e = all.entry(id).or_insert_with(|| (name, Vec::new(), 0));
        if !e.1.contains(&role) {
            e.1.push(role);
        }
        e.2 += n.max(1);
    };
    if let Some(id) = eid {
        for r in db::all(
            st,
            "SELECT o.id, o.name, r.type, (SELECT COUNT(*) FROM kg_evidence x WHERE x.relation_id = r.id) AS n FROM \
             kg_relations r JOIN kg_entities o ON o.id = CASE WHEN r.src = ? THEN r.dst ELSE r.src END WHERE (r.src = ? \
             OR r.dst = ?) AND o.type IN ('Location', 'Place') AND COALESCE(r.hidden, 0) = 0 AND COALESCE(o.hidden, 0) = 0 \
             ORDER BY n DESC LIMIT 60",
            &[int(id), int(id), int(id)],
        )? {
            put(
                i(at(&r, "id")).unwrap_or(0),
                at(&r, "name").clone(),
                pstr(at(&r, "type")).replace('_', " ").to_lowercase(),
                i(at(&r, "n")).unwrap_or(0),
            );
        }
    }
    if let Some(v) = vid {
        for r in db::all(
            st,
            "SELECT e.id, e.name, COUNT(*) AS n FROM kg_evidence x JOIN speakers sp ON sp.media_id = x.media_id AND \
             sp.label = x.speaker JOIN kg_entities e ON e.id = x.entity_id WHERE sp.voice_id = ? AND x.idx >= 0 AND \
             e.type IN ('Location', 'Place') AND COALESCE(e.hidden, 0) = 0 GROUP BY e.id ORDER BY n DESC LIMIT 40",
            &[int(v)],
        )? {
            put(
                i(at(&r, "id")).unwrap_or(0),
                at(&r, "name").clone(),
                "talks about".into(),
                i(at(&r, "n")).unwrap_or(0),
            );
        }
    }
    let mut list: Vec<Place> = all.into_iter().collect();
    list.sort_by_key(|p| std::cmp::Reverse(p.1.2));
    list.truncate(PEOPLE);
    Ok(list
        .into_iter()
        .map(|(id, (name, roles, n))| {
            Py::Dict(obj(vec![
                ("node", s(format!("e{id}"))),
                ("name", name),
                ("roles", Py::List(roles.into_iter().map(s).collect())),
                ("n", int(n)),
            ]))
        })
        .collect())
}

/// `reader(store, nid, media_id, resource_id)`: a source's lines (who says each, when) and where this thing is
/// mentioned in them, in order: `{source, lines: [{idx, t0, t1, who, text}], marks: [{idx, a, b, id}]}`.
pub fn reader(
    st: &Store,
    nid: &str,
    media_id: Option<i64>,
    resource_id: Option<i64>,
) -> Result<Py> {
    let (eid, vid) = resolve(st, nid)?;
    if let Some(mid) = media_id {
        let Some(m) = db::one(
            st,
            "SELECT id, COALESCE(title, name) AS title, dated, duration, has_video, ext, (SELECT COUNT(DISTINCT label) \
             FROM speakers WHERE media_id = media.id) AS speakers FROM media WHERE id = ?",
            &[int(mid)],
        )?
        else {
            return Err(db::lookup_error("no such recording"));
        };
        let lines = db::all(
            st,
            "SELECT s.idx, s.t0, s.t1, s.speaker, s.text, s.translation, COALESCE(v.name, s.speaker) AS who, sp.voice_id \
             FROM segments s LEFT JOIN speakers sp ON sp.media_id = s.media_id AND sp.label = s.speaker LEFT JOIN voices \
             v ON v.id = sp.voice_id WHERE s.media_id = ? ORDER BY s.idx LIMIT ?",
            &[int(mid), int(READER_LINES)],
        )?;
        let marks = match (eid, vid) {
            (Some(id), _) => db::all(
                st,
                "SELECT id, idx, a, b, t, origin FROM kg_evidence WHERE entity_id = ? AND media_id = ? AND idx >= 0 \
                 ORDER BY idx, a",
                &[int(id), int(mid)],
            )?,
            // a person without an entity: their own lines are the marks
            (None, Some(v)) => db::all(
                st,
                "SELECT sg.id, sg.idx, NULL AS a, NULL AS b, sg.t0 AS t, 'voice' AS origin FROM segments sg JOIN \
                 speakers sp ON sp.media_id = sg.media_id AND sp.label = sg.speaker WHERE sg.media_id = ? AND \
                 sp.voice_id = ? ORDER BY sg.idx",
                &[int(mid), int(v)],
            )?,
            _ => Vec::new(),
        };
        let kind = media_kind(at(&m, "has_video"), at(&m, "ext"));
        let title = G::stem_of(at(&m, "title"));
        let mut src = m;
        set(&mut src, "title", s(title));
        set(&mut src, "kind", s(kind));
        set(&mut src, "media_id", int(mid));
        return Ok(Py::Dict(obj(vec![
            ("source", Py::Dict(src)),
            ("lines", rows(lines)),
            ("marks", rows(marks)),
        ])));
    }
    if let Some(rid) = resource_id {
        if !has_table(st, "resources")? || !has_table(st, "resource_text")? {
            return Err(db::lookup_error("no such document"));
        }
        let Some(r) = db::one(
            st,
            "SELECT id, COALESCE(name, uid) AS title, kind, mime FROM resources WHERE id = ?",
            &[int(rid)],
        )?
        else {
            return Err(db::lookup_error("no such document"));
        };
        let lines = db::all(
            st,
            "SELECT id AS idx, t0, NULL AS t1, page, kind AS part, text FROM resource_text WHERE resource_id = ? AND kind \
             IN ('page', 'body', 'ocr', 'subject', 'cell') ORDER BY COALESCE(page, 0), id LIMIT ?",
            &[int(rid), int(READER_LINES)],
        )?;
        let marks = match eid {
            Some(id) if has_table(st, "kg_resource_evidence")? => db::all(
                st,
                "SELECT x.id, x.text_id AS idx, x.a, x.b, x.page, x.origin FROM kg_resource_evidence x JOIN kg_entities e \
                 ON e.key = x.entity_key WHERE e.id = ? AND x.resource_id = ? ORDER BY x.text_id, x.a",
                &[int(id), int(rid)],
            )?,
            _ => Vec::new(),
        };
        let mut src = r;
        set(&mut src, "resource_id", int(rid));
        return Ok(Py::Dict(obj(vec![
            ("source", Py::Dict(src)),
            ("lines", rows(lines)),
            ("marks", rows(marks)),
        ])));
    }
    Err(db::value_error(
        "media_id or resource_id: which source to read",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    struct Gone(std::path::PathBuf);
    impl Drop for Gone {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// A copy of the HTTP fixture's catalogue (invented recordings, a graph built by rules), never the fixture.
    fn fixture() -> (Gone, Arc<Store>) {
        let base = std::env::var("TMPDIR").unwrap_or_else(|_| {
            format!("{}/scratch/tmp", std::env::var("HOME").unwrap_or_default())
        });
        let dir = std::path::Path::new(&base).join(format!(
            "dossier-{}-{}",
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

    fn get<'a>(v: &'a Py, k: &str) -> &'a Py {
        crate::py::get_or_none(v, k)
    }

    fn list(v: &Py) -> Vec<Py> {
        crate::py::iter_or_empty(Some(v)).unwrap_or_default()
    }

    #[test]
    fn a_thing_with_mentions_has_sources_quotes_and_a_reader() {
        let (_dir, st) = fixture();
        let top = db::one(
            &st,
            "SELECT entity_id AS id, COUNT(*) AS n FROM kg_evidence WHERE idx >= 0 AND entity_id IS NOT NULL GROUP BY \
             entity_id ORDER BY n DESC LIMIT 1",
            &[],
        )
        .unwrap_or_else(|e| panic!("{e}"))
        .and_then(|r| i(at(&r, "id")))
        .unwrap_or_else(|| panic!("the fixture has a graph"));
        let nid = format!("e{top}");
        let d = dossier(&st, &nid, 1, 2, 1, 3).unwrap_or_else(|e| panic!("{e}"));
        let counts = get(&d, "counts");
        assert!(
            i(get(counts, "quotes")).unwrap_or(0) > 0,
            "{}",
            db::dumps(&d)
        );
        let srcs = get(&d, "sources");
        assert!(list(get(srcs, "items")).len() <= 2);
        assert_eq!(
            i(get(srcs, "total")),
            i(get(counts, "sources")),
            "{}",
            db::dumps(&d)
        );
        let quotes = list(get(get(&d, "quotes"), "items"));
        assert!(!quotes.is_empty() && quotes.len() <= 3);
        // the reader of the first source marks every mention there, on lines it returns
        let first = &list(get(srcs, "items"))[0];
        let mid = i(get(first, "media_id")).unwrap_or_else(|| panic!("a recording"));
        let r = reader(&st, &nid, Some(mid), None).unwrap_or_else(|e| panic!("{e}"));
        let marks = list(get(&r, "marks"));
        assert_eq!(Some(marks.len() as i64), i(get(first, "mentions")));
        let idxs: std::collections::HashSet<i64> = list(get(&r, "lines"))
            .iter()
            .filter_map(|l| i(get(l, "idx")))
            .collect();
        assert!(
            marks
                .iter()
                .all(|m| i(get(m, "idx")).is_some_and(|x| idxs.contains(&x)))
        );
    }

    #[test]
    fn a_person_by_voice_and_errors() {
        let (_dir, st) = fixture();
        let v = db::one(&st, "SELECT id FROM voices WHERE name = 'Sara'", &[])
            .unwrap_or_else(|e| panic!("{e}"))
            .and_then(|r| i(at(&r, "id")))
            .unwrap_or_else(|| panic!("the fixture has Sara"));
        let d = dossier(&st, &format!("v{v}"), 1, 10, 1, 10).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(get(&d, "name").to_str(), "Sara");
        assert_eq!(get(&d, "type").to_str(), "Person");
        assert!(
            i(get(get(&d, "counts"), "sources")).unwrap_or(0) > 0,
            "{}",
            db::dumps(&d)
        );
        let people = list(get(&d, "people"));
        assert!(
            !people.is_empty(),
            "Sara talks with someone: {}",
            db::dumps(&d)
        );
        assert!(
            people.iter().all(|p| get(p, "name").to_str() != "Sara"),
            "not herself"
        );
        assert!(
            people
                .iter()
                .any(|p| !get(p, "clip").truthy() || i(get(get(p, "clip"), "media_id")).is_some())
        );
        assert!(dossier(&st, "x1", 1, 10, 1, 10).is_err());
        assert!(dossier(&st, "e999999", 1, 10, 1, 10).is_err());
        assert!(reader(&st, &format!("v{v}"), None, None).is_err());
    }
}
