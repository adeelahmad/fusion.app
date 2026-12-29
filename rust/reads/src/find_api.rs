//! Finding things by name in the API: the Cmd/Ctrl-K box (`/api/find`: recordings, people, names in
//! the graph, collections, claims, pages), what a link field can point at (`/api/refs`), and a
//! recording's garbled lines (`/api/files/{id}/garbled`). The search box's word suggestions come
//! from Sonic and the repair tools from the original's Python environment: they stay the
//! original's during the transition.

use std::sync::Arc;

use fusion_catalogue::Store;
use fusion_config::Result;
use pycompat::{Dict, Py};

use crate::api::{Api, Reply, Request};
use crate::db::{self, at, set};
use crate::graph::{self as G, pstr};
use crate::py::{dict, int, s, str_or_empty};

pub const ROUTES: [&str; 5] = [
    "GET /api/find",
    "GET /api/refs",
    "GET /api/files/{id}/garbled",
    "GET /api/search/suggest",
    "GET /api/repair/tools",
];

fn rows(v: Vec<Dict>) -> Py {
    Py::List(v.into_iter().map(Py::Dict).collect())
}

fn node_of(g: &Py) -> String {
    let v = crate::py::get_or_none(g, "voice_id");
    if v.truthy() {
        format!("v{}", pstr(v))
    } else {
        format!("e{}", pstr(crate::py::get_or_none(g, "id")))
    }
}

fn find(st: &Store, req: &Request) -> Result<Reply> {
    let q = pycompat::strip(req.q("q").unwrap_or("")).to_string();
    let n = req.int_query("limit", 6)?.clamp(1, 20);
    if q.chars().count() < 2 {
        let empty = || Py::List(Vec::new());
        return Ok(Reply::ok(dict([
            ("q", s(q)),
            ("recordings", empty()),
            ("people", empty()),
            ("graph", empty()),
            ("collections", empty()),
            ("claims", empty()),
            ("pages", empty()),
        ])));
    }
    let like = format!("%{q}%");
    let start = format!("{q}%");
    let recs = db::all(
        st,
        // music: on its own page
        &format!(
            "SELECT id, COALESCE(title, name) AS title, name, dated FROM media WHERE (title LIKE ? OR name LIKE ?) \
             AND id NOT IN {} ORDER BY (title LIKE ?) DESC, dated DESC LIMIT ?",
            fusion_catalogue::MUSIC
        ),
        &[s(like.clone()), s(like.clone()), s(start.clone()), int(n)],
    )?;
    let people = db::all(
        st,
        "SELECT v.name, COALESCE(v.auto, 0) AS auto, (SELECT COUNT(DISTINCT media_id) FROM speakers s WHERE s.voice_id = v.id) \
         AS files FROM voices v WHERE v.name LIKE ? ORDER BY (v.name LIKE ?) DESC, files DESC LIMIT ?",
        &[s(like.clone()), s(start), int(n)],
    )?;
    let cols = db::all(
        st,
        "SELECT id, name FROM collections WHERE name LIKE ? ORDER BY name LIMIT ?",
        &[s(like.clone()), int(n)],
    )?;
    let (graph, claims) = match (|| -> Result<(Py, Vec<Dict>)> {
        let graph = G::search(st, &q, n)?;
        let claims = db::all(
            st,
            "SELECT c.id, c.claim, c.media_id, c.t FROM kg_claims c WHERE c.claim LIKE ? OR c.quote LIKE ? LIMIT ?",
            &[s(like.clone()), s(like.clone()), int(n)],
        )?;
        Ok((graph, claims))
    })() {
        Ok(x) => x,
        Err(_) => (Py::List(Vec::new()), Vec::new()), // no graph yet
    };
    let pages = crate::pages::search(st, &q, n).unwrap_or_default();
    let graph: Vec<Py> = match graph {
        Py::List(v) => v
            .into_iter()
            .map(|g| {
                let nid = node_of(&g);
                match g {
                    Py::Dict(mut d) => {
                        set(&mut d, "node", s(nid));
                        Py::Dict(d)
                    }
                    other => other,
                }
            })
            .collect(),
        _ => Vec::new(),
    };
    Ok(Reply::ok(dict([
        ("q", s(q)),
        ("recordings", rows(recs)),
        ("people", rows(people)),
        ("collections", rows(cols)),
        ("pages", Py::List(pages)),
        ("graph", Py::List(graph)),
        ("claims", rows(claims)),
    ])))
}

fn refs(st: &Store, req: &Request) -> Result<Reply> {
    // what mentions this one: pages of notes and comments
    if let Some(to) = req.q_given("to") {
        return Ok(Reply::ok(dict([(
            "refs",
            Py::List(crate::pages::mentions(st, to)?),
        )])));
    }
    if let Some(ids) = req.q_given("ids") {
        let want: Vec<String> = ids
            .split(',')
            .filter(|x| !x.is_empty())
            .map(str::to_string)
            .collect();
        let found = crate::fieldsets::resolve(st, &want)?;
        return Ok(Reply::ok(dict([(
            "refs",
            Py::List(found.into_values().collect()),
        )])));
    }
    let kinds_text = req
        .q("kinds")
        .unwrap_or("recording,person,entity,collection");
    let kinds: Vec<&str> = kinds_text.split(',').filter(|k| !k.is_empty()).collect();
    let text = pycompat::strip(req.q("q").unwrap_or("")).to_string();
    let n = req.int_query("limit", 8)?.clamp(1, 30);
    let like = format!("%{text}%");
    let mut out: Vec<Py> = Vec::new();
    if kinds.contains(&"person") {
        for r in db::all(
            st,
            "SELECT id, name FROM voices WHERE name LIKE ? AND COALESCE(auto, 0) = 0 \
             ORDER BY name LIMIT ?",
            &[s(like.clone()), int(n)],
        )? {
            out.push(dict([
                ("ref", s(format!("v{}", pstr(at(&r, "id"))))),
                ("kind", s("person")),
                ("name", at(&r, "name").clone()),
                ("href", s(format!("/people/{}", pstr(at(&r, "name"))))),
            ]));
        }
    }
    if kinds.contains(&"entity")
        && !text.is_empty()
        && let Ok(Py::List(found)) = G::search(st, &text, n)
    {
        for g in found {
            let get = |k: &str| crate::py::get_or_none(&g, k).clone();
            out.push(dict([
                ("ref", s(format!("e{}", pstr(&get("id"))))),
                ("kind", s("entity")),
                ("name", get("name")),
                ("type", get("type")),
                ("href", s(format!("/graph/node/{}", node_of(&g)))),
            ]));
        }
    }
    if kinds.contains(&"recording") {
        for r in db::all(
            st,
            "SELECT id, COALESCE(title, name) AS name FROM media WHERE title LIKE ? \
             OR name LIKE ? ORDER BY dated DESC LIMIT ?",
            &[s(like.clone()), s(like.clone()), int(n)],
        )? {
            out.push(dict([
                ("ref", s(format!("m{}", pstr(at(&r, "id"))))),
                ("kind", s("recording")),
                ("name", s(crate::fieldsets::stem(at(&r, "name")))),
                ("href", s(format!("/file/{}", pstr(at(&r, "id"))))),
            ]));
        }
    }
    if kinds.contains(&"collection") {
        for r in db::all(
            st,
            "SELECT id, name FROM collections WHERE name LIKE ? ORDER BY name \
             LIMIT ?",
            &[s(like), int(n)],
        )? {
            out.push(dict([
                ("ref", s(format!("c{}", pstr(at(&r, "id"))))),
                ("kind", s("collection")),
                ("name", at(&r, "name").clone()),
                ("href", s(format!("/collections/{}", pstr(at(&r, "id"))))),
            ]));
        }
    }
    Ok(Reply::ok(dict([("refs", Py::List(out))])))
}

fn garbled(api: &Api, st: &Store, req: &Request) -> Result<Reply> {
    let mid = req.int_param("id")?;
    let cfg = api.cfg()?;
    let lines = crate::repair::garbled(st, mid, 0.45)?;
    let steps_text = str_or_empty(cfg.get("repair_steps"));
    let steps: Vec<&str> = steps_text
        .split(',')
        .filter(|x| crate::repair::STEPS.contains(x))
        .collect();
    let all: Vec<Py> = crate::repair::STEPS
        .iter()
        .map(|k| dict([("id", s(*k)), ("label", s(crate::repair::step_label(k)))]))
        .collect();
    Ok(Reply::ok(dict([
        ("lines", lines),
        ("mode", cfg.get("repair_garbled").clone()),
        ("steps", crate::py::strs(&steps)),
        ("all_steps", Py::List(all)),
    ])))
}

pub fn handle(api: &Api, st: &Arc<Store>, route: &str, req: &Request) -> Option<Result<Reply>> {
    Some(match route {
        "GET /api/find" => find(st, req),
        "GET /api/refs" => refs(st, req),
        "GET /api/files/{id}/garbled" => garbled(api, st, req),
        // Sonic's suggestions, and the tools of the original's Python environment
        "GET /api/search/suggest" | "GET /api/repair/tools" => Ok(Reply::Original),
        _ => return None,
    })
}
