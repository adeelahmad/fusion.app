//! Kinds of things (ADR-098) over HTTP: the Kinds page, "Needs a kind", a thing's kind and its links, Undo. Everything
//! a person does on the page an agent can do here too. A handler for `fusion_reads::api::add_handler`.

use std::sync::Arc;

use fusion_config::Result;
use fusion_reads::api::{Api, Reply, Request};
use fusion_reads::py::{dict, int, s};
use pycompat::Py;

use crate::kinds as K;

pub const ROUTES: [&str; 17] = [
    "GET /api/kinds",
    "POST /api/kinds/seed",
    "POST /api/kinds/classes",
    "PATCH /api/kinds/classes/{id}",
    "DELETE /api/kinds/classes/{id}",
    "POST /api/kinds/restore",
    "GET /api/kinds/needs",
    "GET /api/kinds/of",
    "PUT /api/kinds/classify",
    "POST /api/kinds/guesses",
    "POST /api/kinds/ai",
    "POST /api/kinds/relations",
    "PATCH /api/kinds/relations/{id}",
    "DELETE /api/kinds/relations/{id}",
    "GET /api/kinds/links",
    "POST /api/kinds/links",
    "DELETE /api/kinds/links/{id}",
];

/// A route of these, answered; None for any other (`fusion_reads::api::Extra`).
pub fn route(api: &Arc<Api>, route: &str, req: &Request) -> Option<Result<Reply>> {
    if !ROUTES.contains(&route) {
        return None;
    }
    if route == "POST /api/kinds/ai" {
        return Some(ask_ai(api));
    }
    Some(answer(api, route, req))
}

fn answer(api: &Api, route: &str, req: &Request) -> Result<Reply> {
    let st = api.store()?;
    let st = &*st;
    let out = match route {
        "GET /api/kinds" => K::overview(st)?,
        "POST /api/kinds/seed" => changed(api, K::seed(st)?),
        "POST /api/kinds/classes" => changed(api, K::create_class(st, &req.json()?)?),
        "PATCH /api/kinds/classes/{id}" => {
            changed(api, K::edit_class(st, req.int_param("id")?, &req.json()?)?)
        }
        "DELETE /api/kinds/classes/{id}" => {
            changed(api, K::remove_class(st, req.int_param("id")?)?)
        }
        "POST /api/kinds/restore" => changed(api, K::restore(st, &req.json()?)?),
        "GET /api/kinds/needs" => {
            K::needs(st, req.int_query("limit", 50)?, req.int_query("offset", 0)?)?
        }
        "GET /api/kinds/of" => K::class_of(st, req.q("target").unwrap_or(""))?,
        "PUT /api/kinds/classify" => {
            let d = req.json()?;
            let class_id = match d.get_str("class_id") {
                None | Some(Py::None) => None,
                Some(v) => Some(fusion_reads::py::py_int(v).map_err(|_| {
                    fusion_reads::db::value_error("class_id is a kind's id, or null")
                })?),
            };
            let typ = match d.get_str("type") {
                Some(Py::Str(t)) if !t.trim().is_empty() => Some(t.trim().to_string()),
                _ => None,
            };
            changed(
                api,
                K::classify(st, &K::targets_of(&d), class_id, "you", typ.as_deref())?,
            )
        }
        "POST /api/kinds/guesses" => {
            let d = req.json()?;
            let limit = match d.get_str("limit") {
                Some(v) => fusion_reads::py::py_int(v).unwrap_or(500),
                None => 500,
            };
            changed(api, K::classify_guessed(st, limit)?)
        }
        "POST /api/kinds/relations" => changed(api, K::create_relation(st, &req.json()?)?),
        "PATCH /api/kinds/relations/{id}" => changed(
            api,
            K::edit_relation(st, req.int_param("id")?, &req.json()?)?,
        ),
        "DELETE /api/kinds/relations/{id}" => {
            changed(api, K::remove_relation(st, req.int_param("id")?)?)
        }
        "GET /api/kinds/links" => K::links_of(st, req.q("target").unwrap_or(""))?,
        "POST /api/kinds/links" => changed(api, K::link(st, &req.json()?)?),
        "DELETE /api/kinds/links/{id}" => changed(api, K::unlink(st, req.int_param("id")?)?),
        _ => return Ok(Reply::Original),
    };
    Ok(Reply::ok(out))
}

/// Pages showing kinds, links and things hear that they changed.
fn changed(api: &Api, out: Py) -> Py {
    api.publish(&dict([
        ("type", s("kinds")),
        ("at", int(fusion_reads::graph::now() as i64)),
    ]));
    out
}

/// The AI model guesses what the names with no kind are, as a background job (nothing is classed): `{job}`. 400
/// when Settings › AI has no model.
fn ask_ai(api: &Arc<Api>) -> Result<Reply> {
    // guessing kinds is bulk labelling: the cheap model when it is on for labels (ADR-123)
    let client = fusion_reads::cheap::client_for(&*api.cfg()?, "labels")?;
    let problem = client.problem();
    if !problem.is_empty() {
        return Err(fusion_reads::db::value_error(format!(
            "AI isn't set up: {problem} (Settings > AI)"
        )));
    }
    let a = Arc::clone(api);
    let work: fusion_reads::jobs::Work = Arc::new(move |job: &Arc<fusion_reads::jobs::Job>| {
        let st = a.store()?;
        let by = fusion_reads::cheap::by(&client, &*a.cfg()?);
        let mut c = client.clone();
        let mut ask = fusion_reads::graph_review::client_ask_for(&mut c, "kinds");
        let j = Arc::clone(job);
        let out = K::ai_round(&st, &mut ask, &by, 25, Some(&move |p| j.add(p)))?;
        changed(&a, out.clone());
        Ok(out)
    });
    let job = fusion_reads::jobs::new_job(api, "kinds", "Guessing kinds with AI", work);
    Ok(Reply::ok(dict([("job", s(job.id.clone()))])))
}
