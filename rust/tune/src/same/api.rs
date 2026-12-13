//! `/api/same…` (ADR-082), behind the API's guard as every route is: the "Same or not?" page, and agents.
//!
//! - `GET /api/same`: each kind (face, voice, picture): its question, base model, how many prints, the answers so
//!   far, the adapter in use, the adapters, its dataset.
//! - `GET /api/same/pairs` (`kind`, `state` waiting|answered, `limit`): pairs with what each side shows (a face's
//!   crop, a voice's clip, a picture), never a person's name.
//! - `POST /api/same/pairs` (`{kind, n}`): `n` more pairs picked (20 by default).
//! - `POST /api/same/pairs/{id}/answer` (`{answer}`: same, not_same, skip, or undo to take it back).
//! - `POST /api/same/train` (`{kind, name, steps}`): an adapter trained and judged on answers it never saw; its
//!   answers put in the kind's dataset; nothing switches.
//! - `POST /api/same/adapters/{name}/use` (`{kind}`; `none`: the model as it is). Faces: group them again after
//!   (`POST /api/faces/regroup`).
//! - `DELETE /api/same/adapters/{name}`.
//! - `POST /api/same/dataset` (`{kind}`): the answers put in the kind's dataset now.

use std::sync::Arc;

use fusion_config::Result;
use fusion_reads::api::{Api, Reply, Request};
use serde_json::{Map, Value, json};

use super::{Answer, Kind, view};
use crate::api::{body, number, ok};
use crate::store::{lookup_error, value_error};
use crate::train::Options;

pub const ROUTES: [&str; 8] = [
    "GET /api/same",
    "GET /api/same/pairs",
    "POST /api/same/pairs",
    "POST /api/same/pairs/{id}/answer",
    "POST /api/same/train",
    "POST /api/same/adapters/{name}/use",
    "DELETE /api/same/adapters/{name}",
    "POST /api/same/dataset",
];

fn kind_of(v: Option<&str>) -> Result<Kind> {
    v.and_then(Kind::parse)
        .ok_or_else(|| value_error("kind: face, voice or picture"))
}

fn kind_in(b: &Map<String, Value>) -> Result<Kind> {
    kind_of(b.get("kind").and_then(Value::as_str))
}

fn query<'a>(req: &'a Request, k: &str) -> Option<&'a str> {
    req.query
        .iter()
        .find(|(n, _)| n == k)
        .map(|(_, v)| v.as_str())
}

/// The pairs asked differ each time; tests pick the same ones every run, so whether training helps on them doesn't
/// depend on the clock.
#[cfg(test)]
fn seed() -> u64 {
    0x5a3e
}

#[cfg(not(test))]
fn seed() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(1, |d| d.as_nanos() as u64)
}

/// How many prints a kind has (counted, not read).
fn prints(st: &fusion_catalogue::Store, kind: Kind) -> Result<i64> {
    let (table, cond) = match kind {
        Kind::Face => ("face_prints", ""),
        Kind::Voice => ("speakers", " WHERE centroid IS NOT NULL"),
        Kind::Picture => ("picture_vectors", ""),
    };
    if !super::has_table(st, table)? {
        return Ok(0);
    }
    st.with(|db| {
        Ok(db
            .first(&format!("SELECT COUNT(*) FROM {table}{cond}"), &[])?
            .and_then(|r| r.values.first().and_then(fusion_catalogue::store::as_i64))
            .unwrap_or(0))
    })
}

/// `n` more pairs of a kind picked and put in: their ids.
pub fn pick_more(api: &Api, kind: Kind, n: usize) -> Result<Vec<i64>> {
    let st = api.store()?;
    let mut rng = fastrand::Rng::with_seed(seed());
    let (base, items) = super::items(&st, kind, &mut rng)?;
    if items.len() < 2 {
        return Err(value_error(match kind {
            Kind::Face => {
                "there aren't two faces to compare yet: turn face recognition on (Faces page) and let Fusion find faces in your pictures and videos"
            }
            Kind::Voice => {
                "there aren't two voices to compare yet: transcribe a few recordings first"
            }
            Kind::Picture => {
                "there aren't two pictures to compare yet: run the pictures workflow (Files › Look at my pictures)"
            }
        }));
    }
    let adapter = fusion_reads::rag::view(&base);
    let seen: Vec<Vec<f32>> = items
        .iter()
        .map(|x| match &adapter {
            Some(a) => a.apply(&x.vec).unwrap_or_else(|| x.vec.clone()),
            None => x.vec.clone(),
        })
        .collect();
    let threshold = super::threshold(&st, kind, &base)?;
    let asked = super::asked(&st, kind)?;
    let picked = super::pick(kind, &items, &seen, &asked, n, threshold, &mut rng);
    super::put_picked(
        &st,
        kind,
        &base,
        adapter.as_ref().map_or("", |a| a.name.as_str()),
        &items,
        &picked,
    )
}

fn kind_json(api: &Api, st: &fusion_catalogue::Store, kind: Kind) -> Result<Value> {
    let home = fusion_reads::api::home(api);
    let in_use = view::active(&home, kind);
    Ok(json!({
        "kind": kind.name(),
        "question": kind.question(),
        "prints": prints(st, kind)?,
        "answers": super::counts(st, kind)?,
        "adapter": in_use.as_ref().map(|(_, a)| a.clone()),
        "base": in_use.map(|(b, _)| b),
        "adapters": super::adapters(st, Some(kind))?,
        "dataset": kind.dataset(),
    }))
}

pub fn answer(api: &Arc<Api>, route: &str, req: &Request) -> Result<Reply> {
    let st = api.store()?;
    let home = fusion_reads::api::home(api);
    match route {
        "GET /api/same" => {
            let kinds = Kind::ALL
                .iter()
                .map(|k| kind_json(api, &st, *k))
                .collect::<Result<Vec<_>>>()?;
            Ok(ok(json!({
                "kinds": kinds,
                "least": {"each": super::MIN_EACH, "held_out": super::MIN_HELD},
            })))
        }
        "GET /api/same/pairs" => {
            let kind = kind_of(query(req, "kind"))?;
            let answered = query(req, "state") == Some("answered");
            let limit = req.int_query("limit", 20)?;
            Ok(ok(json!({
                "pairs": super::pairs(&st, kind, answered, limit)?,
                "answers": super::counts(&st, kind)?,
            })))
        }
        "POST /api/same/pairs" => {
            let b = body(req)?;
            let kind = kind_in(&b)?;
            let n = number(&b, "n", 20, 1, 200)? as usize;
            let ids = pick_more(api, kind, n)?;
            Ok(ok(json!({
                "picked": ids.len(),
                "pairs": super::pairs(&st, kind, false, 200)?,
                "answers": super::counts(&st, kind)?,
            })))
        }
        "POST /api/same/pairs/{id}/answer" => {
            let id = req
                .param("id")
                .parse::<i64>()
                .map_err(|_| value_error("a pair is its number"))?;
            let b = body(req)?;
            let said = b
                .get("answer")
                .and_then(|v| match v {
                    Value::String(s) if matches!(s.trim(), "undo" | "clear") => Some(None),
                    Value::String(s) => Answer::parse(s).map(Some),
                    Value::Bool(true) => Some(Some(Answer::Same)),
                    Value::Bool(false) => Some(Some(Answer::NotSame)),
                    Value::Null => Some(None),
                    _ => None,
                })
                .ok_or_else(|| value_error("answer: same, not_same, skip or undo"))?;
            let via = b.get("via").and_then(Value::as_str).unwrap_or("api");
            let via = if via == "page" { "page" } else { "api" };
            let kind = super::answer(&st, id, said, via)?;
            api.publish(&fusion_resources::model::py_of_json(
                &json!({"type": "same", "what": "answer", "kind": kind.name()}),
            ));
            Ok(ok(json!({
                "pair": id,
                "answer": said.map(|a| Answer::name_of(a.code())),
                "answers": super::counts(&st, kind)?,
            })))
        }
        "POST /api/same/train" => {
            let b = body(req)?;
            let kind = kind_in(&b)?;
            let name = match b.get("name") {
                None | Some(Value::Null) => None,
                Some(Value::String(s)) if !s.trim().is_empty() => Some(s.trim().to_string()),
                Some(_) => return Err(value_error("name: text")),
            };
            let opts = Options {
                steps: number(&b, "steps", Options::default().steps as i64, 10, 5000)? as usize,
                ..Options::default()
            };
            let fitted = super::fit(&st, &home, kind, name.as_deref(), &opts)?;
            api.publish(&fusion_resources::model::py_of_json(
                &json!({"type": "same", "what": "trained", "kind": kind.name(), "adapter": fitted["name"]}),
            ));
            Ok(ok(json!({"adapter": fitted})))
        }
        "POST /api/same/adapters/{name}/use" => {
            let name = req.param("name");
            let b = body(req)?;
            let kind = match (
                b.get("kind").and_then(Value::as_str),
                super::adapter(&st, name)?,
            ) {
                (Some(k), _) => kind_of(Some(k))?,
                (None, Some((k, _))) => k,
                (None, None) if name == "none" => {
                    return Err(value_error(
                        "kind: face, voice or picture (which to switch back)",
                    ));
                }
                (None, None) => {
                    return Err(lookup_error(format!(
                        "there's no same-or-not adapter {name}"
                    )));
                }
            };
            let which = (name != "none").then_some(name);
            let done = view::switch(&st, &home, kind, which)?;
            api.publish(&fusion_resources::model::py_of_json(
                &json!({"type": "same", "what": "switched", "kind": kind.name(), "adapter": which}),
            ));
            Ok(ok(json!({
                "switched": done,
                // faces are grouped as they were found: group the unnamed ones again through the new view
                "next": (kind == Kind::Face).then_some("POST /api/faces/regroup"),
            })))
        }
        "DELETE /api/same/adapters/{name}" => {
            let name = req.param("name");
            let (kind, _) = super::adapter(&st, name)?
                .ok_or_else(|| lookup_error(format!("there's no same-or-not adapter {name}")))?;
            if view::active(&home, kind).is_some_and(|(_, a)| a == name) {
                view::switch(&st, &home, kind, None)?;
            }
            super::forget_adapter(&st, name)?;
            let f = crate::adapter::folder(&home, name);
            if f.exists() {
                std::fs::remove_dir_all(&f)
                    .map_err(|e| fusion_config::path::os_error(&e, &f.to_string_lossy()))?;
            }
            Ok(ok(json!({"deleted": name})))
        }
        "POST /api/same/dataset" => {
            let b = body(req)?;
            let kind = kind_in(&b)?;
            Ok(ok(json!({"dataset": super::to_dataset(&st, kind)?})))
        }
        _ => Err(lookup_error(route)),
    }
}
