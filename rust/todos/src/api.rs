//! `/api/todos/all`, `/api/todos/found…` (ADR-180), behind the API's guard as every route is. The to-dos' own routes
//! (`/api/todos`, ADR-163) stay as they are.
//!
//! - `GET /api/todos/all` (`done=1`: ticked-off ones too): everything there is to do in this namespace, and what Fusion
//!   found that may be.
//! - `PATCH /api/todos/found/{ref}` (`{done}`, `{keep}` or `{no}`, true or false): said where the line is kept.
//! - `POST /api/todos/look`: email that nobody read for this yet is, by rules on this computer.

use std::sync::Arc;

use fusion_catchup::brief::{self, Who};
use fusion_catchup::store::today;
use fusion_config::Result;
use fusion_reads::api::{Api, Reply, Request};
use fusion_reads::db::value_error;
use fusion_resources::model::py_of_json;
use serde_json::{Value, json};

use crate::{gather, mail};

pub const ROUTES: [&str; 3] = [
    "GET /api/todos/all",
    "PATCH /api/todos/found/{ref}",
    "POST /api/todos/look",
];

/// A route of these, answered; None for any other (`fusion_reads::api::Extra`).
pub fn route(api: &Arc<Api>, route: &str, req: &Request) -> Option<Result<Reply>> {
    if !ROUTES.contains(&route) {
        return None;
    }
    Some(answer(api, route, req))
}

fn who(api: &Arc<Api>, st: &fusion_catalogue::Store) -> Result<Who> {
    brief::who(st, &fusion_datasets::source::owner_names(&*api.cfg()?))
}

fn tell(api: &Api, v: Value) {
    api.publish(&py_of_json(&v));
}

fn answer(api: &Arc<Api>, route: &str, req: &Request) -> Result<Reply> {
    let st = api.store()?;
    let out = match route {
        "GET /api/todos/all" => gather::everything(
            &st,
            &who(api, &st)?,
            today(&st)?,
            req.q("done") == Some("1"),
        )?,
        "PATCH /api/todos/found/{ref}" => {
            let which = req.param("ref").to_string();
            let Ok(Value::Object(b)) = serde_json::from_slice(&req.body) else {
                return Err(value_error("the body is a JSON object"));
            };
            let page = gather::say(&st, &which, gather::said_in(&b)?)?;
            // an open notes page takes the tick in; pages showing to-dos ask again
            if let Some(target) = page {
                tell(api, json!({"type": "page", "target": target}));
            }
            tell(api, json!({"type": "todos"}));
            json!({"ref": which})
        }
        "POST /api/todos/look" => {
            let (read, found) = mail::read(&st, &who(api, &st)?, today(&st)?)?;
            if found > 0 {
                tell(api, json!({"type": "todos"}));
            }
            json!({"read": read, "found": found})
        }
        _ => return Ok(Reply::Original),
    };
    Ok(Reply::ok(py_of_json(&out)))
}
