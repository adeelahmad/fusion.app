//! The graph in the API (pytts/web/graph_api.py): views at every scope (as columns for a big map,
//! gzipped when it's worth it), a node in full, your edits, possible duplicates, groups, walks and
//! paths, snapshots, kinds of link, claims, DBpedia and the stop words.
//!
//! During the transition the routes whose answers live in the original's memory go to it as they
//! came: the status (its DBpedia counters, the AI client), what's being read (its jobs), and every
//! route that starts a job (build, refine, link, groups, summaries, ask, profiles, claims). The
//! stop words' PUT saves settings and reloads the server: it stays with the original until the
//! settings port.

use std::io::Write;
use std::sync::Arc;

use fusion_catalogue::Store;
use fusion_config::{PyError, Result};
use indexmap::IndexMap;
use pycompat::{Dict, Py};

use crate::activity::Entry;
use crate::api::{Api, Reply, Request, to_int};
use crate::db::{self, at, set};
use crate::graph::{self as G, View, ViewOpts, pstr};
use crate::py::{dict, int, s};
use crate::{
    graph_claims as GC, graph_dupes as GD, graph_edit as GE, graph_groups as GG, graph_ops as GO,
};

pub const ROUTES: [&str; 65] = [
    "GET /api/graph",
    "GET /api/graph/status",
    "GET /api/graph/reading",
    "GET /api/graph/frequent",
    "PUT /api/graph/hidden-names",
    "GET /api/graph/recs",
    "GET /api/graph/in-recording",
    "GET /api/graph/node/{nid}",
    "GET /api/graph/node/{nid}/dossier",
    "GET /api/graph/node/{nid}/reader",
    "GET /api/graph/search",
    "PATCH /api/graph/entities/{id}",
    "DELETE /api/graph/entities/{id}",
    "POST /api/graph/merge",
    "GET /api/graph/merges",
    "POST /api/graph/merges/{id}/undo",
    "POST /api/graph/relations",
    "PATCH /api/graph/relations/{id}",
    "DELETE /api/graph/relations/{id}",
    "GET /api/graph/pairs",
    "POST /api/graph/pairs/find",
    "POST /api/graph/pairs/{a}/{b}",
    "GET /api/graph/bans",
    "DELETE /api/graph/bans",
    "POST /api/graph/build",
    "POST /api/graph/refine",
    "POST /api/graph/link",
    "GET /api/graph/groups/membership",
    "GET /api/graph/groups/stats",
    "GET /api/graph/groups",
    "POST /api/graph/groups",
    "GET /api/graph/groups/{id}",
    "POST /api/graph/groups/{id}/summary",
    "POST /api/graph/ask",
    "GET /api/graph/export",
    "GET /api/graph/dbpedia",
    "GET /api/graph/link-evidence",
    "GET /api/graph/path",
    "GET /api/graph/centrality",
    "GET /api/graph/people",
    "POST /api/graph/export-selection",
    "GET /api/graph/snapshots",
    "POST /api/graph/snapshots",
    "POST /api/graph/snapshots/{id}/revert",
    "DELETE /api/graph/snapshots/{id}",
    "GET /api/graph/duplicates",
    "POST /api/graph/duplicates/compute",
    "POST /api/graph/duplicates/undo",
    "POST /api/graph/duplicates/{a}/{b}",
    "GET /api/graph/link-types",
    "PUT /api/graph/link-types",
    "DELETE /api/graph/link-types",
    "GET /api/graph/context",
    "POST /api/graph/entities/{id}/profile",
    "GET /api/graph/claims",
    "POST /api/graph/claims/extract",
    "PATCH /api/graph/claims/{id}",
    "DELETE /api/graph/claims/{id}",
    "GET /api/stopwords",
    "PUT /api/stopwords",
    "GET /api/graph/review",
    "PUT /api/graph/review",
    "POST /api/graph/review",
    "POST /api/graph/review/undo",
    "POST /api/graph/entities/{id}/fix",
];

/// Beyond this many nodes, each node's recordings are asked for when needed (/api/graph/recs).
const RECS_IN_COMPACT: usize = 6000;
const NODE_FIELDS: [&str; 18] = [
    "id",
    "name",
    "type",
    "kind",
    "links",
    "weight",
    "recs",
    "first",
    "last",
    "group",
    "named",
    "mentions",
    "entity_id",
    "voice_id",
    "media_id",
    "uri",
    "value",
    "dated",
];

/// `compact(g, recs)`: the view as columns, links as node positions with kind and label tables.
pub fn compact(g: &View, extra_rest: &Dict, recs: bool) -> Py {
    let mut out = g.rest.clone();
    for (k, v) in extra_rest.iter() {
        out.insert(k.clone(), v.clone());
    }
    let at_: std::collections::HashMap<&str, usize> = g
        .nodes
        .iter()
        .enumerate()
        .map(|(k, n)| (n.id.as_str(), k))
        .collect();
    let mut cols = Dict::new();
    for f in NODE_FIELDS {
        set(
            &mut cols,
            f,
            Py::List(g.nodes.iter().map(|n| n.field(f)).collect()),
        );
    }
    if recs {
        set(
            &mut cols,
            "rec_ids",
            Py::List(
                g.nodes
                    .iter()
                    .map(|n| Py::List(n.rec_ids.iter().map(|x| int(*x)).collect()))
                    .collect(),
            ),
        );
    }
    let mut kinds: IndexMap<&str, usize> = IndexMap::new();
    let mut labels: IndexMap<&str, usize> = IndexMap::new();
    let (mut es, mut et, mut ek, mut el, mut ew, mut er, mut eb) = (
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
    );
    let mut extra = Dict::new();
    for e in &g.edges {
        let (Some(&a), Some(&b)) = (at_.get(e.source.as_str()), at_.get(e.target.as_str())) else {
            continue;
        };
        let (vf, vt, cf) = (e.get("valid_from"), e.get("valid_to"), e.get("confidence"));
        if [&vf, &vt, &cf].iter().any(|v| !matches!(v, Py::None)) {
            set(
                &mut extra,
                &es.len().to_string(),
                Py::List(vec![vf, vt, cf]),
            );
        }
        es.push(int(a as i64));
        et.push(int(b as i64));
        let nk = kinds.len();
        ek.push(int(*kinds.entry(e.kind).or_insert(nk) as i64));
        let nl = labels.len();
        el.push(int(*labels.entry(e.label.as_str()).or_insert(nl) as i64));
        ew.push(Py::Float(pycompat::round_float(e.weight, 3)));
        er.push(match &e.relation_id {
            Some(r) if r.truthy() => r.clone(),
            _ => int(0),
        });
        eb.push(int(i64::from(e.both)));
    }
    set(&mut out, "compact", int(1));
    set(&mut out, "nodes", Py::Dict(cols));
    set(
        &mut out,
        "edges",
        dict([
            ("s", Py::List(es)),
            ("t", Py::List(et)),
            ("k", Py::List(ek)),
            ("l", Py::List(el)),
            ("w", Py::List(ew)),
            ("r", Py::List(er)),
            ("b", Py::List(eb)),
            ("x", Py::Dict(extra)),
        ]),
    );
    set(
        &mut out,
        "kinds",
        crate::py::strs(&kinds.keys().copied().collect::<Vec<_>>()),
    );
    set(
        &mut out,
        "labels",
        crate::py::strs(&labels.keys().copied().collect::<Vec<_>>()),
    );
    set(&mut out, "has_recs", Py::Bool(recs));
    Py::Dict(out)
}

/// `_big(data)`: JSON, compressed when the browser takes it and it's worth it (aiohttp's
/// `enable_compression`: deflate first, then gzip).
fn big(req: &Request, data: Py) -> Result<Reply> {
    let text = db::dumps_u(&data);
    if text.chars().count() <= 64 * 1024 {
        return Ok(Reply::ok(data));
    }
    let accept = req
        .header("accept-encoding")
        .unwrap_or("")
        .to_ascii_lowercase();
    let io = |e: std::io::Error| PyError::new("OSError", e.to_string());
    let (coding, body) = if accept.contains("deflate") {
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::new(6));
        z.write_all(text.as_bytes()).map_err(io)?;
        ("deflate", z.finish().map_err(io)?)
    } else if accept.contains("gzip") {
        let mut z = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::new(6));
        z.write_all(text.as_bytes()).map_err(io)?;
        ("gzip", z.finish().map_err(io)?)
    } else {
        return Ok(Reply::ok(data));
    };
    Ok(Reply::Raw {
        status: 200,
        headers: vec![
            (
                "Content-Type".into(),
                "application/json; charset=utf-8".into(),
            ),
            ("Content-Encoding".into(), coding.into()),
        ],
        body,
    })
}

/// `_num(v)`: a float, or None when not given or not a number.
fn num(v: Option<&str>) -> Option<f64> {
    match v {
        None | Some("") => None,
        Some(t) => pycompat::float_from_str(t).ok(),
    }
}

fn yes(v: Option<&str>) -> bool {
    matches!(v, Some("1" | "true" | "yes" | "on"))
}

fn owner_names(api: &Api) -> Result<Vec<String>> {
    let cfg = api.cfg()?;
    Ok(match cfg.get("graph_owner_names") {
        Py::List(v) | Py::Tuple(v) => v.iter().map(pstr).collect(),
        _ => Vec::new(),
    })
}

fn rows(v: Vec<Dict>) -> Py {
    Py::List(v.into_iter().map(Py::Dict).collect())
}

fn graph_event(api: &Api, k: &str, v: Py) {
    api.publish(&dict([("type", s("graph")), (k, v)]));
}

/// `str(d.get(k) or "")`.
fn text_of(d: &Dict, k: &str) -> String {
    match d.get_str(k) {
        Some(v) if v.truthy() => pstr(v),
        _ => String::new(),
    }
}

fn view(api: &Api, st: &Arc<Store>, req: &Request) -> Result<Reply> {
    let scope = req.q("scope").unwrap_or("all").to_string();
    if !matches!(
        scope.as_str(),
        "all" | "file" | "collection" | "voice" | "person" | "group"
    ) {
        return Err(db::value_error(
            "scope: all, file, collection, voice or group",
        ));
    }
    let r = req
        .q_given("ref")
        .or(req.q_given("id"))
        .or(req.q_given("name"));
    if scope != "all" && r.is_none() {
        return Err(db::value_error(format!("which {scope}?")));
    }
    let types: Vec<String> = req
        .q("types")
        .unwrap_or("")
        .split(',')
        .filter(|t| !t.is_empty())
        .map(str::to_string)
        .collect();
    let rec = req.q("recordings");
    let rules = yes(req.q("rules"));
    let hide: Vec<(String, bool)> = ["owner", "listed", "type_words", "calendar", "short"]
        .iter()
        .map(|k| {
            let v = req.q(&format!("hide_{k}"));
            (
                (*k).to_string(),
                !matches!(v, Some("0" | "false" | "no" | "off")),
            )
        })
        .collect();
    let min_links = match req.q_given("min") {
        Some(m) => Some(to_int(m)?),
        None => None,
    };
    let limit = req.int_query("limit", 300)?.clamp(1, 500_000);
    let min_recs = match req.q_given("min_recs") {
        Some(m) => Some(to_int(m)?),
        None => None,
    };
    let group_level = match req.q_given("group_level") {
        Some(g) => to_int(g)?,
        None => 0,
    };
    let owners = owner_names(api)?;
    let g = G::view(
        st,
        &ViewOpts {
            scope: scope.clone(),
            ref_: r.map_or(Py::None, s),
            min_links,
            types: if types.is_empty() { None } else { Some(types) },
            q: req.q("q").unwrap_or("").to_string(),
            limit,
            recordings: match rec {
                None | Some("") => None,
                Some(v) => Some(matches!(v, "1" | "true" | "yes")),
            },
            hidden: yes(req.q("hidden")),
            date_from: num(req.q("from")),
            date_to: num(req.q("to")),
            rules,
            min_recs,
            hide: Some(hide),
            owner_names: owners.clone(),
            group_level,
        },
    )?;
    let mut extra = Dict::new();
    if rules {
        set(&mut extra, "owner_names", crate::py::strs(&owners));
    }
    if req.q("format") == Some("compact") {
        let recs = g.nodes.len() <= RECS_IN_COMPACT || yes(req.q("recs"));
        return big(req, compact(&g, &extra, recs));
    }
    let Py::Dict(mut out) = g.to_py() else {
        return Ok(Reply::ok(g.to_py()));
    };
    for (k, v) in extra.iter() {
        out.insert(k.clone(), v.clone());
    }
    big(req, Py::Dict(out))
}

fn export(st: &Arc<Store>, req: &Request) -> Result<Reply> {
    let scope = req.q("scope").unwrap_or("all").to_string();
    let r = req.q_given("ref");
    let g = G::view(
        st,
        &ViewOpts {
            scope: scope.clone(),
            ref_: r.map_or(Py::None, s),
            min_links: Some(req.int_query("min", 1)?),
            limit: 1_000_000_000,
            recordings: Some(matches!(req.q("recordings"), Some("1" | "true"))),
            ..ViewOpts::default()
        },
    )?;
    let name = format!(
        "pytts-graph-{scope}{}",
        r.map_or(String::new(), |r| format!("-{r}"))
    );
    let fmt = req.q("format").unwrap_or("json");
    let reply = |ctype: &str, file: String, body: String| Reply::Raw {
        status: 200,
        headers: vec![
            ("Content-Type".into(), format!("{ctype}; charset=utf-8")),
            (
                "Content-Disposition".into(),
                format!("attachment; filename=\"{file}\""),
            ),
        ],
        body: body.into_bytes(),
    };
    Ok(match fmt {
        "graphml" => reply("application/xml", format!("{name}.graphml"), G::graphml(&g)),
        "nodes.csv" | "edges.csv" => {
            let mut out = String::new();
            if fmt == "nodes.csv" {
                out.push_str(&G::csv_row(
                    &[
                        "id",
                        "name",
                        "type",
                        "kind",
                        "links",
                        "mentions",
                        "recordings",
                        "group",
                        "dbpedia",
                    ]
                    .map(String::from),
                ));
                for n in &g.nodes {
                    let or_e = |v: &Py| {
                        if v.truthy() {
                            G::csv_value(v)
                        } else {
                            String::new()
                        }
                    };
                    out.push_str(&G::csv_row(&[
                        n.id.clone(),
                        G::csv_value(&n.name),
                        G::csv_value(&n.typ),
                        n.kind.to_string(),
                        n.links.to_string(),
                        n.mentions.map_or(String::new(), |m| m.to_string()),
                        n.recs.to_string(),
                        or_e(&n.group),
                        or_e(&n.field("uri")),
                    ]));
                }
            } else {
                let names: std::collections::HashMap<&str, &Py> =
                    g.nodes.iter().map(|n| (n.id.as_str(), &n.name)).collect();
                out.push_str(&G::csv_row(
                    &[
                        "source",
                        "source_name",
                        "target",
                        "target_name",
                        "kind",
                        "label",
                        "weight",
                    ]
                    .map(String::from),
                ));
                for e in &g.edges {
                    let nm = |k: &str| names.get(k).map_or(String::new(), |v| G::csv_value(v));
                    out.push_str(&G::csv_row(&[
                        e.source.clone(),
                        nm(&e.source),
                        e.target.clone(),
                        nm(&e.target),
                        e.kind.to_string(),
                        e.label.clone(),
                        pycompat::float_repr(e.weight),
                    ]));
                }
            }
            reply("text/csv", format!("{name}-{fmt}"), out)
        }
        "mermaid" => reply("text/plain", format!("{name}.mmd"), G::mermaid(&g)),
        _ => {
            let text = pycompat::json_dumps_opts(
                &g.to_py(),
                &pycompat::JsonOpts {
                    ensure_ascii: false,
                    indent: Some(1),
                    ..pycompat::JsonOpts::default()
                },
            )
            .map_err(|e| PyError::new("TypeError", e))?;
            reply("application/json", format!("{name}.json"), text)
        }
    })
}

fn link_types(st: &Store) -> Result<Reply> {
    G::ensure(st)?;
    let settings = crate::graph_links::kinds(st)?;
    let found = db::all(
        st,
        "SELECT type, COUNT(*) AS n, SUM(origin = 'yours') AS yours FROM kg_relations \
         WHERE hidden = 0 GROUP BY type ORDER BY n DESC",
        &[],
    )?;
    let seen: std::collections::HashSet<String> =
        found.iter().map(|r| pstr(at(r, "type"))).collect();
    let mut kinds: Vec<Py> = Vec::new();
    for mut r in found {
        let t = pstr(at(&r, "type"));
        let v = settings
            .iter()
            .find(|(k, _)| *k == t)
            .map(|(_, d)| d.clone())
            .unwrap_or_else(|| {
                let mut d = Dict::new();
                set(&mut d, "two_way", Py::Bool(false));
                set(&mut d, "reverse", Py::None);
                set(&mut d, "canonical", Py::Bool(true));
                d
            });
        for (k, x) in v.iter() {
            r.insert(k.clone(), x.clone());
        }
        kinds.push(Py::Dict(r));
    }
    for (t, v) in &settings {
        if seen.contains(t) {
            continue;
        }
        let mut d = Dict::new();
        set(&mut d, "type", s(t.clone()));
        set(&mut d, "n", int(0));
        set(&mut d, "yours", int(0));
        for (k, x) in v.iter() {
            d.insert(k.clone(), x.clone());
        }
        kinds.push(Py::Dict(d));
    }
    Ok(Reply::ok(dict([
        ("kinds", Py::List(kinds)),
        ("fields", rows(crate::fieldsets::defs(st, "link", None)?)),
    ])))
}

fn export_selection(api: &Api, st: &Arc<Store>, req: &Request) -> Result<Reply> {
    let d = req.json()?;
    let nodes = match d.get_str("nodes") {
        Some(Py::List(v)) if !v.is_empty() => v.clone(),
        _ => return Err(db::value_error("send nodes: [ids of the map]")),
    };
    let ids: Vec<String> = nodes.iter().map(pstr).collect();
    let (name, data) = GO::export_selection(st, &ids, 2000)?;
    api.log(
        st,
        Entry::new("export").detail(dict([("graph_selection", int(nodes.len() as i64))])),
    );
    Ok(Reply::Raw {
        status: 200,
        headers: vec![
            ("Content-Type".into(), "application/zip".into()),
            (
                "Content-Disposition".into(),
                format!("attachment; filename=\"{name}\""),
            ),
        ],
        body: data,
    })
}

fn merge(st: &Store, req: &Request) -> Result<Reply> {
    let d = req.json()?;
    let bad = || db::value_error("keep (an entity) and ids (the ones merged into it)");
    let keep = match d.get_str("keep") {
        Some(v) => G::int_of(v).map_err(|_| bad())?,
        None => return Err(bad()),
    };
    let mut ids = Vec::new();
    for x in crate::py::iter_or_empty(d.get_str("ids")).map_err(|_| bad())? {
        ids.push(G::int_of(&x).map_err(|_| bad())?);
    }
    let merged = GE::merge(st, keep, &ids, "yours")?;
    Ok(Reply::ok(dict([(
        "merged",
        Py::List(merged.into_iter().map(int).collect()),
    )])))
}

fn add_relation(st: &Store, req: &Request) -> Result<Reply> {
    let d = req.json()?;
    let bad = || db::value_error("src and dst (entities) and type");
    let get = |k: &str| -> Result<i64> {
        match d.get_str(k) {
            Some(v) => G::int_of(v).map_err(|_| bad()),
            None => Err(bad()),
        }
    };
    let (src, dst) = (get("src")?, get("dst")?);
    let rid = GE::add_relation(
        st,
        src,
        dst,
        &text_of(&d, "type"),
        &text_of(&d, "description"),
    )?;
    Ok(Reply::ok(dict([("id", int(rid))])))
}

fn opt_int(v: Option<&Py>) -> Result<Option<i64>> {
    match v {
        None | Some(Py::None) => Ok(None),
        Some(x) => G::int_of(x).map(Some),
    }
}

pub fn handle(
    api: &Arc<Api>,
    st: &Arc<Store>,
    route: &str,
    req: &Request,
) -> Option<Result<Reply>> {
    if !ROUTES.contains(&route) {
        return None;
    }
    Some((|| -> Result<Reply> {
        Ok(match route {
            // the original's memory: its DBpedia counters and AI client, its jobs
            "GET /api/graph/status" | "GET /api/graph/reading" | "PUT /api/stopwords" => {
                Reply::Original
            }
            // the jobs: what they're given is checked here; while the original owns the jobs, it runs them
            "POST /api/graph/build"
            | "POST /api/graph/refine"
            | "POST /api/graph/link"
            | "POST /api/graph/groups"
            | "POST /api/graph/groups/{id}/summary"
            | "POST /api/graph/ask"
            | "POST /api/graph/entities/{id}/profile"
            | "POST /api/graph/claims/extract"
            | "POST /api/graph/review" => {
                let checked = jobs_checked(api, st, route, req)?;
                // the original's jobs while it runs; this side's once it doesn't
                return if crate::jobs_api::original_running() {
                    Ok(checked)
                } else {
                    start_job(api, st, route, req)
                };
            }
            "GET /api/graph" => return view(api, st, req),
            "GET /api/graph/frequent" => {
                let cfg = api.cfg()?;
                let v = cfg.get("graph_frequent_share");
                let share = if v.truthy() {
                    crate::py::py_float(v).map_err(|e| PyError::new("ValueError", e))?
                } else {
                    0.25
                };
                let share = if share == 0.0 { 0.25 } else { share };
                Reply::ok(G::frequent(st, share, 300)?)
            }
            "PUT /api/graph/hidden-names" => {
                let d = req.json()?;
                let Some(Py::List(names)) = d.get_str("names") else {
                    return Err(db::value_error("send names: [...]"));
                };
                let kept = G::set_hidden_names(st, &names.iter().map(pstr).collect::<Vec<_>>())?;
                graph_event(api, "hidden_names", int(kept.len() as i64));
                Reply::ok(dict([("hidden_names", crate::py::strs(&kept))]))
            }
            "GET /api/graph/recs" => {
                let ids: Vec<String> = req
                    .q("ids")
                    .unwrap_or("")
                    .split(',')
                    .filter(|x| !x.is_empty())
                    .take(500)
                    .map(str::to_string)
                    .collect();
                Reply::ok(G::recordings_of(st, &ids)?)
            }
            "GET /api/graph/in-recording" => {
                Reply::ok(G::nodes_in_recording(st, req.int_query("media_id", 0)?)?)
            }
            "GET /api/graph/node/{nid}" => Reply::ok(G::node(st, req.param("nid"))?),
            "GET /api/graph/node/{nid}/dossier" => Reply::ok(crate::dossier::dossier(
                st,
                req.param("nid"),
                req.int_query("page", 1)?,
                req.int_query("per", 10)?,
                req.int_query("qpage", 1)?,
                req.int_query("qper", 10)?,
            )?),
            "GET /api/graph/node/{nid}/reader" => {
                let id = |k: &str| -> Result<Option<i64>> {
                    match req.q(k) {
                        Some(v) if !v.is_empty() => v
                            .parse::<i64>()
                            .map(Some)
                            .map_err(|_| db::value_error(format!("{k}: a number"))),
                        _ => Ok(None),
                    }
                };
                Reply::ok(crate::dossier::reader(
                    st,
                    req.param("nid"),
                    id("media_id")?,
                    id("resource_id")?,
                )?)
            }
            "GET /api/graph/search" => Reply::ok(G::search(
                st,
                req.q("q").unwrap_or(""),
                req.int_query("limit", 20)?,
            )?),
            "PATCH /api/graph/entities/{id}" => {
                let eid = req.int_param("id")?;
                Reply::ok(GE::edit(st, eid, &req.json()?)?)
            }
            "GET /api/graph/review" => {
                let mut d = crate::graph_review::status(st, req.int_query("limit", 30)?)?;
                // the page says so when only Fusion's own small model is there, which isn't asked
                if let Py::Dict(d) = &mut d {
                    let small =
                        bulk_client(api, "names").is_ok_and(|c| !crate::graph_review::trusted(&c));
                    d.insert(s("small_model"), Py::Bool(small));
                }
                Reply::ok(d)
            }
            "PUT /api/graph/review" => {
                let d = req.json()?;
                let flag = |k: &str| {
                    d.get_str(k)
                        .filter(|v| !matches!(v, Py::None))
                        .map(Py::truthy)
                };
                crate::graph_review::set_options(st, flag("auto"), flag("ai"))?;
                Reply::ok(crate::graph_review::status(st, 30)?)
            }
            "POST /api/graph/review/undo" => {
                let d = req.json()?;
                let out = crate::graph_review::undo(st, &text_of(&d, "key"))?;
                graph_event(api, "reviewed", int(1));
                Reply::ok(out)
            }
            "POST /api/graph/entities/{id}/fix" => {
                let d = req.json()?;
                let typ = Some(text_of(&d, "type")).filter(|t| !t.is_empty());
                let out = crate::graph_review::fix(
                    st,
                    req.int_param("id")?,
                    d.get_str("not_a_name").is_some_and(Py::truthy),
                    typ.as_deref(),
                )?;
                graph_event(api, "reviewed", int(1));
                Reply::ok(out)
            }
            "DELETE /api/graph/entities/{id}" => {
                GE::forget(st, req.int_param("id")?, req.q("ban").unwrap_or("1") != "0")?;
                Reply::done()
            }
            "POST /api/graph/merge" => return merge(st, req),
            "GET /api/graph/merges" => Reply::ok(GE::merges(st, 100)?),
            "POST /api/graph/merges/{id}/undo" => Reply::ok(dict([(
                "id",
                int(GE::undo_merge(st, req.int_param("id")?)?),
            )])),
            "POST /api/graph/relations" => return add_relation(st, req),
            "PATCH /api/graph/relations/{id}" => {
                let rid = req.int_param("id")?;
                GE::edit_relation(st, rid, &req.json()?)?;
                Reply::done()
            }
            "DELETE /api/graph/relations/{id}" => {
                GE::delete_relation(st, req.int_param("id")?)?;
                Reply::done()
            }
            "GET /api/graph/pairs" => Reply::ok(GE::pairs(
                st,
                req.q("state").unwrap_or("open"),
                req.int_query("limit", 200)?,
            )?),
            "POST /api/graph/pairs/find" => {
                Reply::ok(dict([("found", int(GE::find_pairs(st, 5000)?))]))
            }
            "POST /api/graph/pairs/{a}/{b}" => {
                let d = req.json()?;
                let (a, b) = (req.int_param("a")?, req.int_param("b")?);
                let keep = opt_int(d.get_str("keep"))?;
                GE::settle_pair(st, a, b, &text_of(&d, "action"), keep)?;
                Reply::done()
            }
            "GET /api/graph/bans" => Reply::ok(GE::bans(st)?),
            "DELETE /api/graph/bans" => {
                GE::unban(st, req.q("key").unwrap_or(""))?;
                Reply::done()
            }
            "GET /api/graph/groups/membership" => {
                Reply::ok(GG::membership(st, req.int_query("level", 0)?)?)
            }
            "GET /api/graph/groups/stats" => {
                let v = GG::stats(st)?;
                Reply::ok(if v.truthy() { v } else { Py::Dict(Dict::new()) })
            }
            "GET /api/graph/groups" => {
                let level = req.int_query("level", 0)?;
                let parent = match req.q_given("parent") {
                    Some(p) => Some(to_int(p)?),
                    None => None,
                };
                Reply::ok(GG::listing(st, level, parent)?)
            }
            "GET /api/graph/groups/{id}" => {
                Reply::ok(Py::Dict(GG::members(st, req.int_param("id")?)?))
            }
            "GET /api/graph/export" => return export(st, req),
            "GET /api/graph/dbpedia" => {
                let cfg = api.cfg()?;
                let uri = req.q("uri").unwrap_or("").to_string();
                let got = crate::dbpedia::with(&cfg, |d| {
                    if d.mode() == "off" {
                        return Ok(Py::Dict(Dict::new()));
                    }
                    Ok(match d.about(&uri) {
                        Ok(v) => v,
                        Err(e) => dict([("error", s(e.message))]),
                    })
                })?;
                Reply::ok(got.unwrap_or_else(|| Py::Dict(Dict::new())))
            }
            "GET /api/graph/link-evidence" => {
                let rid = match req.q_given("relation_id") {
                    Some(r) => Some(to_int(r)?),
                    None => None,
                };
                let limit = req.int_query("limit", 12)?;
                Reply::ok(Py::Dict(GO::link_evidence(
                    st,
                    req.q("source").unwrap_or(""),
                    req.q("target").unwrap_or(""),
                    req.q("kind").unwrap_or(""),
                    rid,
                    limit,
                )?))
            }
            "GET /api/graph/path" => {
                let (Some(from), Some(to)) = (req.q_given("from"), req.q_given("to")) else {
                    return Err(db::value_error("from and to: two nodes of the map"));
                };
                Reply::ok(GO::path_between(
                    st,
                    from,
                    to,
                    req.q("scope").unwrap_or("all"),
                    &req.q_given("ref").map_or(Py::None, s),
                    req.q("direction").unwrap_or("any"),
                )?)
            }
            "GET /api/graph/centrality" => Reply::ok(GO::centrality(
                st,
                req.q("scope").unwrap_or("all"),
                &req.q_given("ref").map_or(Py::None, s),
                3000,
                30,
            )?),
            "GET /api/graph/people" => Reply::ok(crate::people_graph::people_graph_to(
                st,
                req.q_given("name"),
                req.q_given("to"),
            )?),
            "POST /api/graph/export-selection" => return export_selection(api, st, req),
            "GET /api/graph/snapshots" => Reply::ok(GO::snapshots(st)?),
            "POST /api/graph/snapshots" => {
                let d = req.json()?;
                Reply::ok(GO::snapshot(
                    st,
                    &text_of(&d, "name"),
                    &text_of(&d, "description"),
                )?)
            }
            "POST /api/graph/snapshots/{id}/revert" => {
                let d = req.json()?;
                let sid = req.int_param("id")?;
                let keep = !matches!(d.get_str("keep"), Some(Py::Bool(false)));
                let out = GO::revert(st, sid, keep)?;
                graph_event(api, "reverted", int(sid));
                Reply::ok(out)
            }
            "DELETE /api/graph/snapshots/{id}" => {
                GO::delete_snapshot(st, req.int_param("id")?)?;
                Reply::ok(dict([("deleted", Py::Bool(true))]))
            }
            "GET /api/graph/duplicates" => {
                let page = req.int_query("page", 1)?.max(1);
                let per = req.int_query("per", 50)?.clamp(5, 200);
                Reply::ok(GD::listing(
                    st,
                    req.q("section").unwrap_or("people"),
                    req.q("state").unwrap_or("open"),
                    page,
                    per,
                )?)
            }
            "POST /api/graph/duplicates/compute" => {
                let out = GD::compute(st, &owner_names(api)?)?;
                graph_event(
                    api,
                    "duplicates",
                    crate::py::get_or_none(&out, "found").clone(),
                );
                Reply::ok(out)
            }
            "POST /api/graph/duplicates/undo" => {
                let Some(out) = GD::undo_last(st)? else {
                    return Err(db::lookup_error("nothing to take back"));
                };
                graph_event(api, "undone", Py::Bool(true));
                Reply::ok(out)
            }
            "POST /api/graph/duplicates/{a}/{b}" => {
                let d = req.json()?;
                let keep = match d.get_str("keep") {
                    None | Some(Py::None) => None,
                    Some(Py::Str(t)) if t.is_empty() => None,
                    Some(k) => Some(G::int_of(k)?),
                };
                let (a, b) = (req.int_param("a")?, req.int_param("b")?);
                let action = d.get_str("action").map_or(String::new(), pstr);
                let out = GD::decide(st, a, b, &action, keep)?;
                graph_event(
                    api,
                    "decided",
                    crate::py::get_or_none(&out, "state").clone(),
                );
                Reply::ok(out)
            }
            "GET /api/graph/link-types" => return link_types(st),
            "PUT /api/graph/link-types" => {
                let d = req.json()?;
                let out = crate::graph_links::set_kind(
                    st,
                    &text_of(&d, "type"),
                    d.get_str("two_way").filter(|v| !matches!(v, Py::None)),
                    d.get_str("reverse").filter(|v| !matches!(v, Py::None)),
                    d.get_str("help").unwrap_or(&Py::None),
                )?;
                graph_event(
                    api,
                    "link_type",
                    crate::py::get_or_none(&out, "type").clone(),
                );
                Reply::ok(out)
            }
            "DELETE /api/graph/link-types" => {
                let t = req.q("type").unwrap_or("");
                crate::graph_links::clear_kind(st, t)?;
                graph_event(api, "link_type", s(t));
                Reply::done()
            }
            "GET /api/graph/context" => Reply::ok(GC::context(
                st,
                req.int_query("media_id", 0)?,
                req.int_query("idx", 0)?,
                req.int_query("around", 3)?,
            )?),
            "GET /api/graph/claims" => {
                let mid = match req.q_given("media_id") {
                    Some(m) => Some(to_int(m)?),
                    None => None,
                };
                let ent = match req.q_given("entity") {
                    Some(m) => Some(to_int(m)?),
                    None => None,
                };
                let page = req.int_query("page", 1)?.max(1);
                let per = req.int_query("per", 50)?.clamp(5, 200);
                Reply::ok(GC::listing(
                    st,
                    req.q("q").unwrap_or(""),
                    mid,
                    ent,
                    req.q("status").unwrap_or(""),
                    req.q("type").unwrap_or(""),
                    page,
                    per,
                )?)
            }
            "PATCH /api/graph/claims/{id}" => {
                let d = req.json()?;
                let cid = req.int_param("id")?;
                let status = d.get_str("status").map_or(String::new(), pstr);
                Reply::ok(GC::set_status(st, cid, &status)?)
            }
            "DELETE /api/graph/claims/{id}" => {
                GC::delete(st, req.int_param("id")?)?;
                Reply::ok(dict([("deleted", Py::Bool(true))]))
            }
            "GET /api/stopwords" => Reply::ok(crate::stopwords::view(&*api.cfg()?)),
            _ => return Err(db::lookup_error(format!("no route {route}"))),
        })
    })())
}

/// The client for a bulk task (the cheap model when it is on for it, ADR-123), or why it can't be used yet.
fn bulk_client(api: &Api, task: &str) -> Result<crate::llm::Client> {
    let cfg = api.cfg()?;
    match crate::cheap::cheap_for(&cfg, task) {
        Some(c) => Ok(c),
        None => ai_client(api),
    }
}

/// `_client()`: the AI client, or why it can't be used yet.
fn ai_client(api: &Api) -> Result<crate::llm::Client> {
    let c = crate::llm::Client::from_settings(&*api.cfg()?)?;
    let problem = c.problem();
    if !problem.is_empty() {
        return Err(db::value_error(format!(
            "AI isn't set up: {problem} (Settings > AI)"
        )));
    }
    Ok(c)
}

/// `_ids(d)`: the recordings a job is for (ids, a collection, a search), less `except`.
fn job_ids(st: &Arc<Store>, d: &Dict) -> Result<Vec<i64>> {
    let to_int = |v: &Py| crate::py::py_int(v).map_err(|e| PyError::parse(&e, "ValueError"));
    let mut drop = Vec::new();
    for x in crate::py::iter_or_empty(d.get_str("except").filter(|v| v.truthy()))? {
        drop.push(to_int(&x)?);
    }
    if d.get_str("ids").is_some_and(Py::truthy) {
        let mut out = Vec::new();
        for x in crate::py::iter_or_empty(d.get_str("ids"))? {
            out.push(to_int(&x)?);
        }
        return Ok(out);
    }
    let col = d.get_str("collection").cloned().unwrap_or(Py::None);
    if !matches!(col, Py::None) && col != s("") {
        let got = G::scope_media(st, "collection", &col, None, None)?.unwrap_or_default();
        return Ok(got.into_iter().filter(|i| !drop.contains(i)).collect());
    }
    if d.get_str("query").is_some_and(Py::truthy) {
        let mut q = Dict::new();
        q.insert(s("query"), d.get_str("query").cloned().unwrap_or(Py::None));
        q.insert(
            s("except"),
            Py::List(drop.iter().map(|x| int(*x)).collect()),
        );
        return crate::archive_api::ids_of(st, &q, 50000);
    }
    Ok(Vec::new())
}

fn jobs_checked(api: &Api, st: &Arc<Store>, route: &str, req: &Request) -> Result<Reply> {
    let body = || -> Result<Dict> {
        if req.body.is_empty() {
            Ok(Dict::new())
        } else {
            req.json()
        }
    };
    match route {
        "POST /api/graph/build" => {
            let d = req.json()?;
            let everything = d.get_str("all").is_some_and(Py::truthy);
            if !everything && job_ids(st, &d)?.is_empty() {
                return Err(db::value_error(
                    "which recordings? (ids, collection, query or all)",
                ));
            }
        }
        "POST /api/graph/refine" => {
            let d = req.json()?;
            if job_ids(st, &d)?.is_empty() {
                return Err(db::value_error(
                    "which recordings? (ids, collection or query)",
                ));
            }
            ai_client(api)?;
        }
        "POST /api/graph/link" => {
            let cfg = api.cfg()?;
            let mode = crate::dbpedia::with(&cfg, |d| Ok(d.mode().to_string()))?
                .unwrap_or_else(|| "off".into());
            if mode == "off" {
                return Err(db::value_error(
                    "DBpedia is off (Settings > Knowledge graph)",
                ));
            }
            body()?;
        }
        "POST /api/graph/groups" => {
            let d = body()?;
            for k in ["max_size", "min_size", "max_levels", "seed", "resolution"] {
                if let Some(v) = d.get_str(k).filter(|v| !matches!(v, Py::None)) {
                    if k == "resolution" {
                        crate::py::py_float(v).map_err(|e| PyError::parse(&e, "ValueError"))?;
                    } else {
                        crate::py::py_int(v).map_err(|e| PyError::parse(&e, "ValueError"))?;
                    }
                }
            }
        }
        "POST /api/graph/groups/{id}/summary" => {
            ai_client(api)?;
            req.int_param("id")?;
        }
        "POST /api/graph/ask" => {
            let d = req.json()?;
            let q = d
                .get_str("question")
                .filter(|v| v.truthy())
                .map(Py::to_str)
                .unwrap_or_default();
            if pycompat::strip(&q).is_empty() {
                return Err(db::value_error("ask a question"));
            }
            ai_client(api)?;
        }
        "POST /api/graph/entities/{id}/profile" => {
            req.int_param("id")?;
            ai_client(api)?;
        }
        "POST /api/graph/claims/extract" => {
            let d = req.json()?;
            let ids = if d.get_str("all").is_some_and(Py::truthy) {
                let mut ids: Vec<i64> = db::all(
                    st,
                    "SELECT k.media_id FROM kg_files k JOIN media m ON m.id = k.media_id ORDER BY m.dated DESC",
                    &[],
                )?
                .iter()
                .filter_map(|r| db::i(at(r, "media_id")))
                .collect();
                if d.get_str("only_new").is_some_and(Py::truthy) {
                    let done: std::collections::HashSet<i64> =
                        db::all(st, "SELECT DISTINCT media_id FROM kg_claims", &[])?
                            .iter()
                            .filter_map(|r| db::i(at(r, "media_id")))
                            .collect();
                    ids.retain(|i| !done.contains(i));
                }
                ids
            } else {
                job_ids(st, &d)?
            };
            if ids.is_empty() {
                return Err(db::value_error(
                    "which recordings? (ids, collection, query or all)",
                ));
            }
            ai_client(api)?;
        }
        _ => {}
    }
    Ok(Reply::Original)
}

// --------------------------------------------------------------------------- the jobs (graph_api.py)

fn job_reply(job: &Arc<crate::jobs::Job>) -> Reply {
    Reply::ok(dict([("job", s(job.id.clone()))]))
}

fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

/// `d.get(k)`, an int as `int(v)` reads it.
fn int_given(d: &Dict, k: &str) -> Result<Option<i64>> {
    match d.get_str(k) {
        None | Some(Py::None) => Ok(None),
        Some(v) => crate::py::py_int(v)
            .map(Some)
            .map_err(|e| PyError::parse(&e, "ValueError")),
    }
}

/// The work of a graph job, started here (what `jobs_checked` checked).
fn start_job(api: &Arc<Api>, st: &Arc<Store>, route: &str, req: &Request) -> Result<Reply> {
    use crate::jobs::{self, Job, Work};
    let body = || -> Result<Dict> {
        if req.body.is_empty() {
            Ok(Dict::new())
        } else {
            req.json()
        }
    };
    let a = api.clone();
    let emit_of = |job: &Arc<Job>| {
        let j = job.clone();
        move |ev: Py| j.add(ev)
    };
    match route {
        "POST /api/graph/build" => {
            let d = req.json()?;
            let ids = if d.get_str("all").is_some_and(Py::truthy) {
                None
            } else {
                Some(job_ids(st, &d)?)
            };
            let force = d.get_str("force").is_none_or(Py::truthy);
            let title = match &ids {
                Some(v) if !v.is_empty() => {
                    format!("Building the graph for {} recordings", v.len())
                }
                _ => "Building the graph".to_string(),
            };
            let work: Work = Arc::new(move |job: &Arc<Job>| {
                let st = a.store()?;
                let cfg = a.cfg()?;
                let emit = emit_of(job);
                let Some(ids) = ids.clone() else {
                    db::exec(&st, "UPDATE kg_files SET dirty = 1", &[])?;
                    db::commit(&st)?;
                    let keys = ["built", "unchanged", "failed", "linked"];
                    let mut total = [0i64; 4];
                    loop {
                        let r = crate::graph_build::catch_up(
                            &st,
                            Some(cfg.clone()),
                            100,
                            None,
                            force,
                            None,
                        )?;
                        for (i, k) in keys.iter().enumerate() {
                            total[i] += db::i(crate::py::get_or_none(&r, k)).unwrap_or(0);
                        }
                        let mut ev = Dict::new();
                        ev.insert(s("type"), s("progress"));
                        for (i, k) in keys.iter().enumerate() {
                            ev.insert(s(*k), int(total[i]));
                        }
                        job.add(Py::Dict(ev));
                        let got = |k: &str| db::i(crate::py::get_or_none(&r, k)).unwrap_or(0);
                        if got("built") + got("unchanged") + got("failed") < 100 {
                            break;
                        }
                    }
                    let mut out = Dict::new();
                    for (i, k) in keys.iter().enumerate() {
                        out.insert(s(*k), int(total[i]));
                    }
                    return Ok(Py::Dict(out));
                };
                crate::graph_build::catch_up(&st, Some(cfg), 25, Some(ids), force, Some(&emit))
            });
            Ok(job_reply(&jobs::new_job(api, "graph", &title, work)))
        }
        "POST /api/graph/refine" => {
            let d = req.json()?;
            let ids = job_ids(st, &d)?;
            let client = bulk_client(api, "names")?;
            let title = format!(
                "Refining the graph of {} recording{} with AI",
                ids.len(),
                plural(ids.len())
            );
            let work: Work = Arc::new(move |job: &Arc<Job>| {
                let st = a.store()?;
                let cfg = a.cfg()?;
                let emit = emit_of(job);
                let mut c = client.clone();
                let r = crate::graph_ai::refine(
                    &st,
                    &cfg,
                    &mut c,
                    &ids,
                    Some(&emit),
                    Some(cfg.clone()),
                )?;
                graph_event(
                    &a,
                    "refined",
                    crate::py::get_or_none(&r, "recordings").clone(),
                );
                Ok(r)
            });
            Ok(job_reply(&jobs::new_job(api, "graph", &title, work)))
        }
        "POST /api/graph/review" => {
            // words always; the AI steps when asked for (default) and Settings › AI has a model
            let with_ai = body()?.get_str("ai").is_none_or(Py::truthy);
            let client = if with_ai {
                bulk_client(api, "names")
                    .ok()
                    .filter(crate::graph_review::trusted)
            } else {
                None
            };
            let title = if client.is_some() {
                "Cleaning up the graph's names with AI"
            } else {
                "Cleaning up the graph's names"
            };
            let work: Work = Arc::new(move |job: &Arc<Job>| {
                let st = a.store()?;
                let cfg = a.cfg()?;
                let emit = emit_of(job);
                let by = client.as_ref().map_or_else(
                    || crate::graph_review::model_of(&cfg),
                    |c| crate::cheap::by(c, &cfg),
                );
                let t = match client.clone() {
                    Some(mut c) => {
                        crate::graph_review::refresh_pairs(&st, &owner_names(&a)?)?;
                        let mut ask = crate::graph_review::client_ask(&mut c);
                        crate::graph_review::round(&st, Some(&mut ask), &by, 1000, Some(&emit))?
                    }
                    None => crate::graph_review::round(&st, None, &by, 0, None)?,
                };
                graph_event(&a, "reviewed", t.to_py());
                Ok(t.to_py())
            });
            Ok(job_reply(&jobs::new_job(api, "graph", title, work)))
        }
        "POST /api/graph/link" => {
            let again = body()?.get_str("again").is_some_and(Py::truthy);
            let work: Work = Arc::new(move |job: &Arc<Job>| {
                let st = a.store()?;
                let cfg = a.cfg()?;
                if again {
                    db::exec(
                        &st,
                        "UPDATE kg_entities SET link_state = NULL WHERE link_state = 'unlinked'",
                        &[],
                    )?;
                    db::commit(&st)?;
                }
                let mut total = 0i64;
                loop {
                    let mut ctx = crate::graph_build::context(&st, Some(cfg.clone()))?;
                    let n = crate::graph_build::link_pending(&st, &mut ctx, None, 100)?;
                    total += n;
                    job.add(dict([("type", s("progress")), ("linked", int(total))]));
                    if ctx.link_down {
                        return Err(PyError::new(
                            "RuntimeError",
                            "DBpedia can't be reached now: try again later",
                        ));
                    }
                    let left = db::i(&db::scalar(
                        &st,
                        "SELECT COUNT(*) AS n FROM kg_entities WHERE link_state IS NULL AND uri IS NULL \
                         AND voice_id IS NULL AND kept = 0 AND type != 'Date'",
                        &[],
                    )?)
                    .unwrap_or(0);
                    if left == 0 || (n == 0 && left < 100) {
                        break;
                    }
                }
                Ok(dict([("linked", int(total))]))
            });
            Ok(job_reply(&jobs::new_job(
                api,
                "graph",
                "Linking names to DBpedia",
                work,
            )))
        }
        "POST /api/graph/groups" => {
            let d = body()?;
            let mut o = crate::graph_groups::Options::default();
            if let Some(v) = int_given(&d, "max_size")? {
                o.max_size = v;
            }
            if let Some(v) = int_given(&d, "min_size")? {
                o.min_size = v;
            }
            if let Some(v) = int_given(&d, "max_levels")? {
                o.max_levels = v;
            }
            if let Some(v) = int_given(&d, "seed")? {
                o.seed = v;
            }
            if let Some(v) = d.get_str("resolution").filter(|v| !matches!(v, Py::None)) {
                o.resolution =
                    crate::py::py_float(v).map_err(|e| PyError::parse(&e, "ValueError"))?;
            }
            if let Some(v) = d.get_str("recordings") {
                o.recordings = v.truthy();
            }
            let o = Arc::new(o);
            let work: Work = Arc::new(move |_job: &Arc<Job>| {
                let st = a.store()?;
                let out = crate::graph_groups::build(&st, &o)?;
                graph_event(&a, "groups", crate::py::get_or_none(&out, "groups").clone());
                Ok(out)
            });
            Ok(job_reply(&jobs::new_job(
                api,
                "graph",
                "Finding groups in the graph",
                work,
            )))
        }
        "POST /api/graph/groups/{id}/summary" => {
            let client = ai_client(api)?;
            let gid = req.int_param("id")?;
            let work: Work = Arc::new(move |_job: &Arc<Job>| {
                let st = a.store()?;
                let mut c = client.clone();
                Ok(dict([(
                    "summary",
                    s(crate::graph_ai::summarize(&st, &mut c, gid, true)?),
                )]))
            });
            Ok(job_reply(&jobs::new_job(
                api,
                "graph",
                "Describing a group",
                work,
            )))
        }
        "POST /api/graph/ask" => {
            let d = req.json()?;
            let question = pycompat::strip(&text_of(&d, "question")).to_string();
            let client = ai_client(api)?;
            let mode = match text_of(&d, "mode") {
                m if m.is_empty() => "auto".to_string(),
                m => m,
            };
            let scope = match text_of(&d, "scope") {
                m if m.is_empty() => "all".to_string(),
                m => m,
            };
            let ref_ = d.get_str("ref").cloned().unwrap_or(Py::None);
            let top_k = match d.get_str("top_k") {
                Some(v) if v.truthy() => {
                    crate::py::py_int(v).map_err(|e| PyError::parse(&e, "ValueError"))?
                }
                _ => 8,
            };
            let follow = match d.get_str("max_followups") {
                Some(v) if v.truthy() => {
                    crate::py::py_int(v).map_err(|e| PyError::parse(&e, "ValueError"))?
                }
                _ => 2,
            };
            let title: String = question.chars().take(80).collect();
            let work: Work = Arc::new(move |job: &Arc<Job>| {
                let st = a.store()?;
                let emit = emit_of(job);
                let mut c = client.clone();
                crate::graph_ai::ask(
                    &st,
                    &mut c,
                    &question,
                    &mode,
                    &scope,
                    &ref_,
                    usize::try_from(top_k).unwrap_or(0),
                    usize::try_from(follow).unwrap_or(0),
                    Some(&emit),
                )
            });
            Ok(job_reply(&jobs::new_job(api, "ask", &title, work)))
        }
        "POST /api/graph/entities/{id}/profile" => {
            let eid = req.int_param("id")?;
            let client = ai_client(api)?;
            let work: Work = Arc::new(move |_job: &Arc<Job>| {
                let st = a.store()?;
                let cfg = a.cfg()?;
                let mut c = client.clone();
                let out = crate::graph_ai::profile(&st, &cfg, &mut c, eid)?;
                graph_event(&a, "profile", int(eid));
                Ok(out)
            });
            Ok(job_reply(&jobs::new_job(
                api,
                "graph",
                "Writing a profile",
                work,
            )))
        }
        "POST /api/graph/claims/extract" => {
            let d = req.json()?;
            let ids: Vec<i64> = if d.get_str("all").is_some_and(Py::truthy) {
                let mut ids: Vec<i64> = db::all(
                    st,
                    "SELECT k.media_id FROM kg_files k JOIN media m ON m.id = k.media_id ORDER BY m.dated DESC",
                    &[],
                )?
                .iter()
                .filter_map(|r| db::i(at(r, "media_id")))
                .collect();
                if d.get_str("only_new").is_some_and(Py::truthy) {
                    let done: std::collections::HashSet<i64> =
                        db::all(st, "SELECT DISTINCT media_id FROM kg_claims", &[])?
                            .iter()
                            .filter_map(|r| db::i(at(r, "media_id")))
                            .collect();
                    ids.retain(|i| !done.contains(i));
                }
                ids
            } else {
                job_ids(st, &d)?
            };
            let client = ai_client(api)?;
            let n = ids.len();
            let work: Work = Arc::new(move |job: &Arc<Job>| {
                let st = a.store()?;
                let cfg = a.cfg()?;
                let emit = emit_of(job);
                let mut c = client.clone();
                let r = crate::graph_ai::extract(&st, &cfg, &mut c, &ids, Some(&emit))?;
                graph_event(&a, "claims", crate::py::get_or_none(&r, "claims").clone());
                Ok(r)
            });
            let job = jobs::new_job(
                api,
                "graph",
                &format!("Reading the claims in {n} recording{}", plural(n)),
                work,
            );
            Ok(Reply::ok(dict([
                ("job", s(job.id.clone())),
                ("recordings", int(n as i64)),
            ])))
        }
        _ => Ok(Reply::Original),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn routes_unique() {
        let set: std::collections::HashSet<&str> = super::ROUTES.iter().copied().collect();
        assert_eq!(set.len(), super::ROUTES.len());
    }
}
