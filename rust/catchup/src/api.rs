//! `/api/catch-up…` (ADR-144), behind the API's guard as every route is. GET routes never make the tables.
//!
//! - `GET /api/catch-up`: everyone the owner talks with, those with something to keep, ask or say first; who the owner
//!   is (or who they may be), and how many conversations were never read.
//! - `GET /api/catch-up/person/{name}` (`older=1`: what was said long ago too): one person's.
//! - `PUT /api/catch-up/person/{name}` (`{every}`): how often to be in touch, in days (0 never brings them up, null
//!   leaves it to how often you usually are).
//! - `POST /api/catch-up/person/{name}/closer`: an AI model reads their latest conversations too: a job.
//! - `POST /api/catch-up/read`: conversations not read yet are, by rules on this computer: a job (`{wait}`: at once).
//! - `POST /api/catch-up/items` (`{person, kind, side, text, due}`): a promise or note the owner writes.
//! - `PATCH /api/catch-up/items/{id}` (`{state, text, due, keep}`; keep: on the owner's to-do list); `DELETE …` (one the owner wrote).

use std::sync::Arc;

use fusion_config::Result;
use fusion_reads::api::{Api, Reply, Request};
use fusion_resources::model::py_of_json;
use serde_json::{Map, Value, json};

use crate::brief;
use crate::closer;
use crate::read;
use crate::store::{self, Change, Own, lookup_error, value_error};

pub const ROUTES: [&str; 8] = [
    "GET /api/catch-up",
    "GET /api/catch-up/person/{name}",
    "PUT /api/catch-up/person/{name}",
    "POST /api/catch-up/person/{name}/closer",
    "POST /api/catch-up/read",
    "POST /api/catch-up/items",
    "PATCH /api/catch-up/items/{id}",
    "DELETE /api/catch-up/items/{id}",
];

/// A route of these, answered; None for any other (`fusion_reads::api::Extra`).
pub fn route(api: &Arc<Api>, route: &str, req: &Request) -> Option<Result<Reply>> {
    if !ROUTES.contains(&route) {
        return None;
    }
    Some(match answer(api, route, req) {
        Err(e) if e.kind == "RuntimeError" => Ok(fusion_reads::api::fail(&e.message, 503)),
        other => other,
    })
}

fn ok(v: &Value) -> Reply {
    Reply::ok(py_of_json(v))
}

fn body(req: &Request) -> Result<Map<String, Value>> {
    if req.body.iter().all(u8::is_ascii_whitespace) {
        return Ok(Map::new());
    }
    match serde_json::from_slice(&req.body) {
        Ok(Value::Object(m)) => Ok(m),
        Ok(_) => Err(value_error("the body is a JSON object")),
        Err(e) => Err(value_error(format!("the body isn't JSON: {e}"))),
    }
}

fn words(b: &Map<String, Value>, k: &str) -> Result<Option<String>> {
    match b.get(k) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.clone())),
        Some(_) => Err(value_error(format!("{k}: words"))),
    }
}

fn who(api: &Arc<Api>, st: &fusion_catalogue::Store) -> Result<(Vec<String>, brief::Who)> {
    let names = fusion_datasets::source::owner_names(&*api.cfg()?);
    let w = brief::who(st, &names)?;
    Ok((names, w))
}

/// The person's page as it is after a change.
fn one(api: &Arc<Api>, name: &str, older: bool) -> Result<Reply> {
    let st = api.store()?;
    let (_, w) = who(api, &st)?;
    let mut v = brief::person_json(&st, &w, name, store::today(&st)?, older)?;
    // who would read closer, so the page can say what it costs before it's pressed
    v["reader"] = fusion_reads::cheap::client_for(&*api.cfg()?, "labels").map_or(
        Value::Null,
        |c| json!({"model": c.model, "free": c.provider == fusion_reads::llm::BUILTIN}),
    );
    Ok(ok(&v))
}

fn started(job: &fusion_reads::jobs::Job) -> Reply {
    Reply::Json {
        status: 202,
        body: py_of_json(&json!({"job": job.id.as_str()})),
    }
}

fn answer(api: &Arc<Api>, route: &str, req: &Request) -> Result<Reply> {
    match route {
        "GET /api/catch-up" => {
            let st = api.store()?;
            let (names, w) = who(api, &st)?;
            let today = store::today(&st)?;
            let known = !w.me.is_empty();
            Ok(ok(&json!({
                "today": today.text(),
                "me": names,
                "me_known": known,
                "me_maybe": if known { Vec::new() } else { brief::maybe_me(&st)? },
                "waiting": read::waiting(&st)?,
                "people": brief::everyone(&st, &w, today)?,
            })))
        }
        "GET /api/catch-up/person/{name}" => one(
            api,
            req.param("name"),
            matches!(req.q("older"), Some("1" | "true")),
        ),
        "PUT /api/catch-up/person/{name}" => {
            let b = body(req)?;
            let every = match b.get("every") {
                None => return Err(value_error("every: a number of days, or null")),
                Some(Value::Null) => None,
                Some(v) => Some(
                    v.as_i64()
                        .ok_or_else(|| value_error("every: a number of days, or null"))?,
                ),
            };
            store::set_every(&*api.store()?, req.param("name"), every)?;
            one(api, req.param("name"), false)
        }
        "POST /api/catch-up/person/{name}/closer" => {
            let st = api.store()?;
            let (_, w) = who(api, &st)?;
            let (_, name) = store::person(&st, req.param("name"))?;
            let list = brief::latest(&st, &w, &name, closer::LATEST)?;
            if list.is_empty() {
                return Err(value_error(format!(
                    "there's no conversation with {name} to read"
                )));
            }
            let title = format!("Reading your conversations with {name}");
            let a = Arc::clone(api);
            let work: fusion_reads::jobs::Work = Arc::new(move |job| {
                let (st, cfg) = (a.store()?, a.cfg()?);
                let mut client =
                    fusion_reads::cheap::client_for(&cfg, "labels").map_err(|e| e.py())?;
                let by = client.model.clone();
                let mut n = 0;
                let mut ask = fusion_reads::graph_review::client_ask_for(&mut client, "catch up");
                for (k, id) in list.iter().enumerate() {
                    if !job.go_on() {
                        break;
                    }
                    job.add(py_of_json(
                        &json!({"type": "progress", "done": k, "total": list.len()}),
                    ));
                    n += closer::one(&st, *id, &mut ask, &by)?;
                }
                Ok(py_of_json(&json!({"read": list.len(), "found": n})))
            });
            Ok(started(&fusion_reads::jobs::new_job(
                api, "catchup", &title, work,
            )))
        }
        "POST /api/catch-up/read" => {
            if body(req)?
                .get("wait")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            {
                let (n, found) = read::catch_up(&*api.store()?, &|_, _| true)?;
                return Ok(ok(&json!({"read": n, "found": found})));
            }
            let a = Arc::clone(api);
            let work: fusion_reads::jobs::Work = Arc::new(move |job| {
                let step = |k: usize, of: usize| {
                    if k.is_multiple_of(25) {
                        job.add(py_of_json(
                            &json!({"type": "progress", "done": k, "total": of}),
                        ));
                    }
                    !job.is_cancelled()
                };
                let (n, found) = read::catch_up(&*a.store()?, &step)?;
                Ok(py_of_json(&json!({"read": n, "found": found})))
            });
            Ok(started(&fusion_reads::jobs::new_job(
                api,
                "catchup",
                "Reading your conversations",
                work,
            )))
        }
        "POST /api/catch-up/items" => {
            let b = body(req)?;
            let name =
                words(&b, "person")?.ok_or_else(|| value_error("person: whom it's about"))?;
            let own = Own {
                kind: words(&b, "kind")?.unwrap_or_else(|| "promise".into()),
                side: words(&b, "side")?,
                text: words(&b, "text")?.unwrap_or_default(),
                due: words(&b, "due")?,
            };
            store::add(&*api.store()?, &name, &own)?;
            one(api, &name, false)
        }
        "PATCH /api/catch-up/items/{id}" => {
            let b = body(req)?;
            let c = Change {
                state: words(&b, "state")?,
                text: words(&b, "text")?,
                due: if b.contains_key("due") {
                    Some(words(&b, "due")?)
                } else {
                    None
                },
                keep: b.get("keep").and_then(Value::as_bool),
            };
            let id = req.int_param("id")?;
            store::change(&*api.store()?, id, &c)?;
            Ok(ok(&json!({"id": id})))
        }
        "DELETE /api/catch-up/items/{id}" => {
            let id = req.int_param("id")?;
            store::delete(&*api.store()?, id)?;
            Ok(ok(&json!({"deleted": id})))
        }
        _ => Err(lookup_error(route.to_string())),
    }
}
