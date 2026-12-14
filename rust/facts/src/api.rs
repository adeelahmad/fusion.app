//! `/api/facts…` (ADR-118), behind the API's guard as every route is: listed in rust/app's rust-anything.json and
//! answered by [`route`], which the app adds with `fusion_reads::api::add_handler`. A resource is `m<recording>`,
//! `x<file>` or a file's number. GET routes never make the tables.
//!
//! - `GET /api/facts`: how many resources were read, the facts and questions found, the models.
//! - `GET /api/facts/{ref}` (`removed=1`: the ones taken out too): a resource's facts and questions, and its last
//!   read.
//! - `POST /api/facts/{ref}/find` (`{force}`): the resource read now (again when `force`, else only when its text
//!   changed since).
//! - `POST /api/facts/{ref}/items` (`{kind, text, answer}`): one the owner adds.
//! - `PATCH /api/facts/items/{id}` (`{text, answer}`): changed, a new version; `DELETE …`: taken out (kept);
//!   `POST …/restore`: put back; `GET …/history`: every change, oldest first.
//! - Reranking (ADR-119): `GET /api/facts/ranks` (`n`: the next waiting, 1 by default; and the counts),
//!   `POST /api/facts/ranks` (`{questions, resources, query, all}`: put up, each with its passages stacked),
//!   `POST /api/facts/ranks/{id}/pick` (`{pick}`: the passage's place, -1 none of them, null taken back; `{skip}`),
//!   `GET /api/facts/ranks/{id}/history`, `POST /api/facts/ranks/dataset` (the picks in `reranking`).
//! - Build Q&A (ADR-119): `POST /api/facts/dataset` (`{resources}`): each read when it wasn't yet, then its questions
//!   in `grounded-qa`; a background job (202 `{job}`), or at once with `{wait: true}`.

use std::sync::Arc;

use fusion_config::Result;
use fusion_reads::api::{Api, Reply, Request};
use serde_json::{Map, Value, json};

use crate::make;
use crate::qa;
use crate::rank;
use crate::schema;
use crate::store::{self, Kind, lookup_error, value_error};

pub const ROUTES: [&str; 14] = [
    "GET /api/facts",
    "GET /api/facts/{ref}",
    "POST /api/facts/{ref}/find",
    "POST /api/facts/{ref}/items",
    "PATCH /api/facts/items/{id}",
    "DELETE /api/facts/items/{id}",
    "POST /api/facts/items/{id}/restore",
    "GET /api/facts/items/{id}/history",
    "GET /api/facts/ranks",
    "POST /api/facts/ranks",
    "POST /api/facts/ranks/{id}/pick",
    "GET /api/facts/ranks/{id}/history",
    "POST /api/facts/ranks/dataset",
    "POST /api/facts/dataset",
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

fn ok(v: Value) -> Reply {
    Reply::ok(fusion_resources::model::py_of_json(&v))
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

fn text_of<'a>(b: &'a Map<String, Value>, k: &str) -> Result<Option<&'a str>> {
    match b.get(k) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.as_str())),
        Some(_) => Err(value_error(format!("{k}: words"))),
    }
}

fn list_of<'a>(b: &'a Map<String, Value>, k: &str) -> &'a [Value] {
    b.get(k)
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

fn items(v: Vec<store::Obj>) -> Vec<Value> {
    v.iter().map(store::item_json).collect()
}

/// A resource's facts and questions, and what its last read found.
pub fn resource_json(
    st: &fusion_catalogue::Store,
    t: &make::Target,
    removed: bool,
) -> Result<Value> {
    let last = store::run(st, t.resource_id)?;
    Ok(json!({
        "resource": format!("x{}", t.resource_id),
        "recording": t.media_id.map(|m| format!("m{m}")),
        "facts": items(store::list(st, t.resource_id, Kind::Fact, removed)?),
        "questions": items(store::list(st, t.resource_id, Kind::Question, removed)?),
        "read": last.map(Value::Object),
    }))
}

fn answer(api: &Arc<Api>, route: &str, req: &Request) -> Result<Reply> {
    let st = api.store()?;
    match route {
        "GET /api/facts" => {
            let counts = if schema::here(&st)? {
                st.with(|db| {
                    let n = |sql: &str| -> Result<i64> {
                        Ok(db
                            .first(sql, &[])?
                            .and_then(|r| r.values.first().and_then(fusion_catalogue::store::as_i64))
                            .unwrap_or(0))
                    };
                    Ok(json!({
                        "resources": n("SELECT COUNT(*) FROM facts_runs")?,
                        "facts": n("SELECT COUNT(*) FROM facts_items WHERE kind = 'fact' AND state IN ('auto', 'edited', 'added')")?,
                        "questions": n("SELECT COUNT(*) FROM facts_items WHERE kind = 'question' AND state IN ('auto', 'edited', 'added')")?,
                        "changed": n("SELECT COUNT(DISTINCT item_id) FROM facts_log WHERE by = 'owner'")?,
                    }))
                })?
            } else {
                json!({"resources": 0, "facts": 0, "questions": 0, "changed": 0})
            };
            Ok(ok(json!({"counts": counts, "models": crate::MODELS})))
        }
        "GET /api/facts/{ref}" => {
            let t = make::target(&st, req.param("ref"))?;
            let removed = matches!(req.q("removed"), Some("1" | "true"));
            Ok(ok(resource_json(&st, &t, removed)?))
        }
        "POST /api/facts/{ref}/find" => {
            let b = body(req)?;
            let force = b.get("force").and_then(Value::as_bool).unwrap_or(false);
            let t = make::target(&st, req.param("ref"))?;
            let home = fusion_reads::api::home(api);
            let run = format!("api:{}", store::now() as i64);
            let out = make::with_models(&home, |m| {
                make::run(&st, m, &t, force, &run, "owner", "api")
            })?;
            let mut v = resource_json(&st, &t, false)?;
            if let Value::Object(o) = &mut v {
                o.insert(
                    "found".into(),
                    json!({"facts": out.facts, "questions": out.questions, "passages": out.passages,
                           "same": out.same, "note": out.note}),
                );
            }
            Ok(ok(v))
        }
        "POST /api/facts/{ref}/items" => {
            let b = body(req)?;
            let t = make::target(&st, req.param("ref"))?;
            let kind = text_of(&b, "kind")?
                .and_then(Kind::parse)
                .ok_or_else(|| value_error("kind: fact or question"))?;
            let text = text_of(&b, "text")?.unwrap_or("");
            let answer = text_of(&b, "answer")?;
            let o = store::add(
                &st,
                t.resource_id,
                t.media_id,
                kind,
                text,
                answer,
                "owner",
                "api",
            )?;
            Ok(ok(store::item_json(&o)))
        }
        "PATCH /api/facts/items/{id}" => {
            let b = body(req)?;
            let id = req.int_param("id")?;
            let o = store::edit(
                &st,
                id,
                text_of(&b, "text")?,
                text_of(&b, "answer")?,
                "owner",
                "api",
            )?;
            Ok(ok(store::item_json(&o)))
        }
        "DELETE /api/facts/items/{id}" | "POST /api/facts/items/{id}/restore" => {
            let id = req.int_param("id")?;
            let o = store::set_removed(&st, id, route.starts_with("DELETE"), "owner", "api")?;
            Ok(ok(store::item_json(&o)))
        }
        "GET /api/facts/items/{id}/history" => {
            let id = req.int_param("id")?;
            if store::item(&st, id)?.is_none() {
                return Err(lookup_error(format!("there's no fact or question {id}")));
            }
            Ok(ok(json!({"id": id, "history": store::history(&st, id)?})))
        }
        "GET /api/facts/ranks" => {
            let n = req.int_query("n", 1)?.clamp(1, 50) as usize;
            Ok(ok(rank::next(&st, n)?))
        }
        "POST /api/facts/ranks" => {
            let b = body(req)?;
            let mut ask = rank::Ask {
                query: text_of(&b, "query")?.map(str::to_string),
                all: b.get("all").and_then(Value::as_bool).unwrap_or(false),
                ..rank::Ask::default()
            };
            for q in list_of(&b, "questions") {
                ask.questions.push(
                    q.as_i64()
                        .ok_or_else(|| value_error("questions: their numbers"))?,
                );
            }
            for r in list_of(&b, "resources") {
                let r = r
                    .as_str()
                    .ok_or_else(|| value_error("resources: m<recording> or x<file>"))?;
                ask.resources.push(make::target(&st, r)?.resource_id);
            }
            let home = fusion_reads::api::home(api);
            let emb = fusion_reads::rag::Embedder::new(&*api.cfg()?, &home)?;
            let finder = rank::Meaning { st: &st, emb: &emb };
            Ok(ok(rank::make(&st, &finder, &ask, ("owner", "api"))?))
        }
        "POST /api/facts/ranks/{id}/pick" => {
            let b = body(req)?;
            let id = req.int_param("id")?;
            let skip = b.get("skip").and_then(Value::as_bool).unwrap_or(false);
            let pick = match b.get("pick") {
                None | Some(Value::Null) => None,
                Some(v) => Some(
                    v.as_i64()
                        .ok_or_else(|| value_error("pick: a passage's place, or -1"))?,
                ),
            };
            Ok(ok(rank::pick(&st, id, pick, skip, ("owner", "api"))?))
        }
        "GET /api/facts/ranks/{id}/history" => {
            let id = req.int_param("id")?;
            Ok(ok(json!({"id": id, "history": rank::history(&st, id)?})))
        }
        "POST /api/facts/ranks/dataset" => Ok(ok(rank::to_dataset(&st)?)),
        "POST /api/facts/dataset" => {
            let b = body(req)?;
            let mut targets = Vec::new();
            for r in list_of(&b, "resources") {
                let r = r
                    .as_str()
                    .ok_or_else(|| value_error("resources: m<recording> or x<file>"))?;
                targets.push(make::target(&st, r)?);
            }
            if targets.is_empty() {
                return Err(value_error(
                    "choose the recordings or files to build questions and answers from",
                ));
            }
            if targets.len() > qa::MOST {
                return Err(value_error(format!("at most {} at once", qa::MOST)));
            }
            let home = fusion_reads::api::home(api);
            let run = format!("build-qa:{}", store::now() as i64);
            let build = move |st: &fusion_catalogue::Store, note: &dyn Fn(&str)| -> Result<Value> {
                let mut problems = Vec::new();
                for (k, t) in targets.iter().enumerate() {
                    note(&format!("Reading {} of {}", k + 1, targets.len()));
                    if let Err(e) = make::with_models(&home, |m| {
                        make::run(st, m, t, false, &run, "owner", "api")
                    }) {
                        if e.kind == "RuntimeError" {
                            return Err(e);
                        }
                        problems.push(format!("x{}: {}", t.resource_id, e.message));
                    }
                }
                let mut out = qa::to_dataset(st, &targets)?;
                if let Value::Object(o) = &mut out {
                    o.insert("problems".into(), json!(problems));
                }
                Ok(out)
            };
            if b.get("wait").and_then(Value::as_bool).unwrap_or(false) {
                return Ok(ok(build(&st, &|_| {})?));
            }
            let a = Arc::clone(api);
            let work: fusion_reads::jobs::Work = Arc::new(move |job| {
                let st = a.store()?;
                let note = |m: &str| {
                    job.add(fusion_resources::model::py_of_json(
                        &json!({"type": "note", "text": m}),
                    ))
                };
                build(&st, &note).map(|v| fusion_resources::model::py_of_json(&v))
            });
            let job =
                fusion_reads::jobs::new_job(api, "facts", "Building questions and answers", work);
            Ok(Reply::Json {
                status: 202,
                body: fusion_resources::model::py_of_json(&json!({"job": job.id.as_str()})),
            })
        }
        _ => Err(lookup_error(route.to_string())),
    }
}
