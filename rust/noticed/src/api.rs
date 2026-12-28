//! `/api/noticed…` (ADR-153), behind the API's guard as every route is. GET never makes the tables.
//!
//! - `GET /api/noticed` (`all=1`: what's done or set aside too): what's worth knowing today, with the files each rests
//!   on, and how many files were never read.
//! - `POST /api/noticed/read`: files not read yet are, by rules on this computer: a job (`{wait}`: at once).
//! - `POST /api/noticed/said` (`{key, state}`): done, no (not worth knowing), or open again.
//! - `POST /api/noticed/keep` (`{key}`): put on that person's Catch up, with its day.
//! - `POST /api/noticed/wrong` (`{id, wrong}`): a fact Fusion read wrongly. Everything resting on it goes, and it isn't
//!   found again; `wrong: false` puts it back.

use std::collections::HashMap;
use std::sync::Arc;

use fusion_catalogue::Store;
use fusion_catchup::when::Day;
use fusion_config::Result;
use fusion_reads::api::{Api, Reply, Request};
use fusion_resources::model::py_of_json;
use pycompat::Py;
use serde_json::{Map, Value, json};

use crate::store::{all, i, in_txn, lookup_error, now, t, text, value_error};
use crate::{board, links, read, schema};

pub const ROUTES: [&str; 5] = [
    "GET /api/noticed",
    "POST /api/noticed/read",
    "POST /api/noticed/said",
    "POST /api/noticed/keep",
    "POST /api/noticed/wrong",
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

fn key(b: &Map<String, Value>) -> Result<&str> {
    b.get("key")
        .and_then(Value::as_str)
        .filter(|k| !k.is_empty())
        .ok_or_else(|| value_error("key: which one, as GET /api/noticed gives it"))
}

fn who(api: &Arc<Api>, st: &Store) -> Result<(Vec<i64>, Vec<String>)> {
    let names = fusion_datasets::source::owner_names(&*api.cfg()?);
    let me = fusion_datasets::source::owner_voices(st, &names)?;
    let mut all_names = names;
    for v in &me {
        for r in all(st, "SELECT name FROM voices WHERE id = ?", &[i(*v)])? {
            all_names.push(text(&r, "name").to_string());
        }
    }
    Ok((me, all_names))
}

/// Everything worth knowing today, and what the owner said of it.
pub fn list(api: &Arc<Api>) -> Result<(Vec<links::Notice>, HashMap<String, String>, Day)> {
    let st = api.store()?;
    let (me, names) = who(api, &st)?;
    let today = fusion_catchup::store::today(&st)?;
    let b = board::load(&st, &me, &names, today)?;
    let said = if schema::here(&st)? {
        all(&st, "SELECT key, state FROM noticed_said", &[])?
            .iter()
            .map(|r| (text(r, "key").to_string(), text(r, "state").to_string()))
            .collect()
    } else {
        HashMap::new()
    };
    Ok((links::all(&b), said, today))
}

fn find(api: &Arc<Api>, k: &str) -> Result<links::Notice> {
    list(api)?
        .0
        .into_iter()
        .find(|n| n.key == k)
        .ok_or_else(|| lookup_error("that isn't so any more: one of its files changed"))
}

fn answer(api: &Arc<Api>, route: &str, req: &Request) -> Result<Reply> {
    match route {
        "GET /api/noticed" => {
            let (notices, said, today) = list(api)?;
            let everything = matches!(req.q("all"), Some("1" | "true"));
            let mut put_away = 0;
            let items: Vec<Value> = notices
                .iter()
                .filter_map(|n| {
                    let state = said.get(&n.key).map_or("open", String::as_str);
                    if state != "open" {
                        put_away += 1;
                        if !everything {
                            return None;
                        }
                    }
                    let mut v = n.json();
                    v["state"] = json!(state);
                    Some(v)
                })
                .collect();
            Ok(ok(&json!({
                "today": today.text(), "items": items, "put_away": put_away, "waiting": read::waiting(&*api.store()?)?,
            })))
        }
        "POST /api/noticed/read" => {
            let work = |api: &Arc<Api>, step: &dyn Fn(usize, usize) -> bool| -> Result<Value> {
                let st = api.store()?;
                let (me, _) = who(api, &st)?;
                let (n, found) = read::read(&st, &me, step)?;
                Ok(json!({"read": n, "found": found}))
            };
            if body(req)?.get("wait").and_then(Value::as_bool) == Some(true) {
                return Ok(ok(&work(api, &|_, _| true)?));
            }
            let a = Arc::clone(api);
            let job: fusion_reads::jobs::Work = Arc::new(move |job| {
                let step = |k: usize, of: usize| {
                    if of > 0 && k.is_multiple_of(25) {
                        job.add(py_of_json(
                            &json!({"type": "progress", "done": k, "total": of}),
                        ));
                    }
                    !job.is_cancelled()
                };
                Ok(py_of_json(&work(&a, &step)?))
            });
            let job = fusion_reads::jobs::new_job(
                api,
                "noticed",
                "Looking for what's worth knowing",
                job,
            );
            Ok(Reply::Json {
                status: 202,
                body: py_of_json(&json!({"job": job.id.as_str()})),
            })
        }
        "POST /api/noticed/said" => {
            let b = body(req)?;
            let k = key(&b)?;
            let state = b.get("state").and_then(Value::as_str).unwrap_or("");
            if !["done", "no", "open"].contains(&state) {
                return Err(value_error("state: done, no or open"));
            }
            let st = api.store()?;
            schema::ensure(&st)?;
            in_txn(&st, |db| {
                if state == "open" {
                    db.execute("DELETE FROM noticed_said WHERE key = ?", &[t(k)])?;
                } else {
                    db.execute(
                        "INSERT INTO noticed_said(key, state, at) VALUES (?, ?, ?) \
                         ON CONFLICT(key) DO UPDATE SET state = excluded.state, at = excluded.at",
                        &[t(k), t(state), Py::Float(now())],
                    )?;
                }
                Ok(())
            })?;
            Ok(ok(&json!({"key": k, "state": state})))
        }
        "POST /api/noticed/keep" => {
            let b = body(req)?;
            let n = find(api, key(&b)?)?;
            let person = n.person.trim();
            if person.is_empty() {
                return Err(value_error("it isn't about anyone Fusion knows"));
            }
            let st = api.store()?;
            // "Theo Hartley" on a booking may be the Theo in People
            let known = all(
                &st,
                "SELECT name FROM voices WHERE COALESCE(auto, 0) = 0",
                &[],
            )?
            .iter()
            .map(|r| text(r, "name").to_string())
            .find(|x| board::same_person(x, person));
            let name = match known {
                Some(x) => x,
                None => {
                    fusion_resources::people::person(&st, person)?;
                    fusion_reads::db::commit(&st)?;
                    person.to_string()
                }
            };
            // a day that is already past or today is still a day; the owner changes it in Catch up
            let id = fusion_catchup::store::add(
                &st,
                &name,
                &fusion_catchup::store::Own {
                    kind: "promise".into(),
                    side: Some("mine".into()),
                    text: n.todo.clone(),
                    due: n.day.map(Day::text),
                },
            )?;
            Ok(ok(&json!({"person": name, "id": id, "text": n.todo})))
        }
        "POST /api/noticed/wrong" => {
            let b = body(req)?;
            let id = b
                .get("id")
                .and_then(Value::as_i64)
                .ok_or_else(|| value_error("id: which fact"))?;
            let wrong = b.get("wrong").and_then(Value::as_bool).unwrap_or(true);
            let st = api.store()?;
            if !schema::here(&st)?
                || all(&st, "SELECT id FROM noticed_facts WHERE id = ?", &[i(id)])?.is_empty()
            {
                return Err(lookup_error(
                    "that isn't here any more: its file was read again",
                ));
            }
            in_txn(&st, |db| {
                db.execute(
                    "UPDATE noticed_facts SET state = ? WHERE id = ?",
                    &[t(if wrong { "no" } else { "ok" }), i(id)],
                )?;
                Ok(())
            })?;
            Ok(ok(&json!({"id": id, "wrong": wrong})))
        }
        _ => Err(lookup_error(route.to_string())),
    }
}
