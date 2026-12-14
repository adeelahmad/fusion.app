//! Homes (ADR-097) over HTTP: the Homes page, a home's page, "Needs a home", filing, Undo and the upgrade from
//! topics. Everything a person does on the page an agent can do here too.

use std::sync::Arc;

use fusion_catalogue::Store;
use fusion_config::Result;

use crate::api::{Api, Reply, Request};
use crate::homes as H;
use crate::py::{dict, int};

pub const ROUTES: [&str; 13] = [
    "GET /api/homes",
    "POST /api/homes",
    "GET /api/homes/needs",
    "GET /api/homes/of",
    "PUT /api/homes/file",
    "POST /api/homes/seed",
    "POST /api/homes/suggestions",
    "POST /api/homes/restore",
    "POST /api/homes/ai",
    "GET /api/homes/{id}",
    "PATCH /api/homes/{id}",
    "DELETE /api/homes/{id}",
    "POST /api/homes/{id}/reviewed",
];

pub fn handle(
    api: &Arc<Api>,
    st: &Arc<Store>,
    route: &str,
    req: &Request,
) -> Option<Result<Reply>> {
    if !ROUTES.contains(&route) {
        return None;
    }
    Some(answer(api, st, route, req))
}

fn answer(api: &Arc<Api>, st: &Arc<Store>, route: &str, req: &Request) -> Result<Reply> {
    let out = match route {
        "GET /api/homes" => H::overview(st)?,
        "POST /api/homes" => changed(api, H::create(st, &req.json()?)?),
        "GET /api/homes/needs" => H::needs(
            st,
            req.q("kind"),
            req.int_query("limit", 50)?,
            req.int_query("offset", 0)?,
        )?,
        "GET /api/homes/of" => H::home_of(st, req.q("target").unwrap_or(""))?,
        "PUT /api/homes/file" => {
            let d = req.json()?;
            let home = match d.get_str("home_id") {
                None | Some(pycompat::Py::None) => None,
                Some(v) => Some(
                    crate::py::py_int(v)
                        .map_err(|_| crate::db::value_error("home_id is a home's id, or null"))?,
                ),
            };
            changed(api, H::file(st, &H::targets_of(&d), home, "you")?)
        }
        "POST /api/homes/seed" => changed(api, H::seed(st)?),
        "POST /api/homes/suggestions" => {
            let d = req.json()?;
            let limit = match d.get_str("limit") {
                Some(v) => crate::py::py_int(v).unwrap_or(500),
                None => 500,
            };
            changed(api, H::file_suggested(st, limit)?)
        }
        "POST /api/homes/restore" => changed(api, H::restore(st, &req.json()?)?),
        "POST /api/homes/ai" => return ask_ai(api),
        "GET /api/homes/{id}" => H::page(st, req.int_param("id")?, req.int_query("limit", 50)?)?,
        "PATCH /api/homes/{id}" => changed(api, H::edit(st, req.int_param("id")?, &req.json()?)?),
        "DELETE /api/homes/{id}" => changed(api, H::remove(st, req.int_param("id")?)?),
        "POST /api/homes/{id}/reviewed" => changed(api, H::reviewed(st, req.int_param("id")?)?),
        _ => return Ok(Reply::Original),
    };
    Ok(Reply::ok(out))
}

/// Pages showing homes hear that they changed.
fn changed(api: &Api, out: pycompat::Py) -> pycompat::Py {
    api.publish(&dict([
        ("type", crate::py::s("homes")),
        ("at", int(crate::graph::now() as i64)),
    ]));
    out
}

/// The AI model guesses where things with no home go, as a background job (nothing is filed): `{job}`. 400 when
/// Settings › AI has no model.
fn ask_ai(api: &Arc<Api>) -> Result<Reply> {
    // guessing homes is bulk labelling: the cheap model when it is on for labels (ADR-123)
    let client = crate::cheap::client_for(&*api.cfg()?, "labels")?;
    let problem = client.problem();
    if !problem.is_empty() {
        return Err(crate::db::value_error(format!(
            "AI isn't set up: {problem} (Settings > AI)"
        )));
    }
    let a = Arc::clone(api);
    let work: crate::jobs::Work = Arc::new(move |job: &Arc<crate::jobs::Job>| {
        let st = a.store()?;
        let by = crate::cheap::by(&client, &*a.cfg()?);
        let mut c = client.clone();
        let mut ask = crate::graph_review::client_ask_for(&mut c, "homes");
        let j = Arc::clone(job);
        let out = H::ai_round(&st, &mut ask, &by, 25, Some(&move |p| j.add(p)))?;
        changed(&a, out.clone());
        Ok(out)
    });
    let job = crate::jobs::new_job(api, "homes", "Guessing homes with AI", work);
    Ok(Reply::ok(dict([("job", crate::py::s(job.id.clone()))])))
}
