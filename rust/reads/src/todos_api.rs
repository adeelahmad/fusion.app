//! To-dos (ADR-163) over HTTP: the To-dos page, a home's page, phones, and the assistant.

use std::sync::Arc;

use fusion_catalogue::Store;
use fusion_config::Result;

use crate::api::{Api, Reply, Request};
use crate::py::{dict, int, s};
use crate::todos as T;

pub const ROUTES: [&str; 5] = [
    "GET /api/todos",
    "GET /api/todos/{id}",
    "POST /api/todos",
    "PATCH /api/todos/{id}",
    "DELETE /api/todos/{id}",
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
    let which = || req.param("id").to_string();
    let out = match route {
        "GET /api/todos" => {
            let home = req.int_query("home", 0)?;
            T::list(st, (home > 0).then_some(home), req.q("done") == Some("1"))?
        }
        "GET /api/todos/{id}" => T::one(st, &which())?,
        "POST /api/todos" => changed(api, T::add(st, &req.json()?)?),
        "PATCH /api/todos/{id}" => changed(api, T::change(st, &which(), &req.json()?)?),
        "DELETE /api/todos/{id}" => changed(api, T::remove(st, &which())?),
        _ => return Ok(Reply::Original),
    };
    Ok(Reply::ok(out))
}

/// Pages showing to-dos hear that they changed.
fn changed(api: &Api, out: pycompat::Py) -> pycompat::Py {
    api.publish(&dict([
        ("type", s("todos")),
        ("at", int(crate::graph::now() as i64)),
    ]));
    out
}
