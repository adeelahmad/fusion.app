//! `/api/questions…` (ADR-222), behind the API's guard as every route is.
//!
//! - `GET /api/questions` (`n`, `ask=is,name,link`, `topic=things,names`, `clip=picture,video,sound,text`, `ref=x12`): what
//!   Fusion found and wants to know, the most common first.
//! - `POST /api/questions/{id}/answer` (`{answer: yes|no|other|unsure, value, find, leave_out}`): one answer, and how
//!   many finds in how many files it settled.
//! - `POST /api/questions/undo` (`{undo}`): an answer taken back.
//! - `GET /api/questions/answers`: the answers given, the newest first, and how often Fusion was right.
//! - `GET /api/questions/about/{target}`: everything found in one file, and what was said of it;
//!   `POST …` (`{group, answer: yes|no|clear}` or `{answer: add, topic, value}`): said for that file alone.
//!
//! - `GET /api/questions/settings`, `POST …` (`{gender, feelings}`): whether those two are guessed at all.
//!
//! The assistant and AI apps may read the questions and pass on what the person said; `via` keeps which it was.

use std::sync::Arc;

use fusion_config::Result;
use fusion_reads::api::{Api, Reply, Request};
use fusion_resources::model::{Ref, py_of_json};
use serde_json::{Map, Value, json};

use crate::kinds::{self, Said, Want};
use crate::store::{self, lookup_error, value_error};
use crate::{about, gather, is, settings};

pub const ROUTES: [&str; 8] = [
    "GET /api/questions",
    "POST /api/questions/{id}/answer",
    "POST /api/questions/undo",
    "GET /api/questions/answers",
    "GET /api/questions/about/{target}",
    "POST /api/questions/about/{target}",
    "GET /api/questions/settings",
    "POST /api/questions/settings",
];

/// The most questions given at once.
const MOST: i64 = 100;

/// A route of these, answered; None for any other (`fusion_reads::api::Extra`).
pub fn route(api: &Arc<Api>, route: &str, req: &Request) -> Option<Result<Reply>> {
    if !ROUTES.contains(&route) {
        return None;
    }
    Some(answer(api, route, req))
}

fn body(req: &Request) -> Result<Map<String, Value>> {
    match serde_json::from_slice(&req.body) {
        Ok(Value::Object(m)) => Ok(m),
        _ => Err(value_error("the body is a JSON object")),
    }
}

fn words(q: Option<&str>) -> Vec<String> {
    q.unwrap_or("")
        .split(',')
        .map(|w| w.trim().to_ascii_lowercase())
        .filter(|w| !w.is_empty())
        .collect()
}

/// The file a reference names, made a resource when it's a recording that isn't one yet.
fn resource(st: &fusion_catalogue::Store, target: &str) -> Result<i64> {
    let r = Ref::parse(target)?;
    let here = fusion_resources::schema::here(st)?;
    fusion_resources::read::resolve(st, &here, r)?
        .resource_id
        .ok_or_else(|| lookup_error(format!("nothing was looked for in {target} yet")))
}

fn said(b: Map<String, Value>) -> Result<Said> {
    let word = |k: &str| b.get(k).and_then(Value::as_str).map(str::to_string);
    let leave_out = b
        .get("leave_out")
        .and_then(Value::as_array)
        .map(|l| l.iter().filter_map(Value::as_i64).collect())
        .unwrap_or_default();
    Ok(Said {
        answer: word("answer").ok_or_else(|| value_error("answer: what the person said"))?,
        value: word("value"),
        find: b.get("find").and_then(Value::as_i64),
        leave_out,
        via: word("via")
            .filter(|v| ["page", "assistant", "mcp"].contains(&v.as_str()))
            .unwrap_or_else(|| "api".into()),
        all: b,
    })
}

/// The questions wanted, from every kind of question, the most common first.
pub fn questions(st: &fusion_catalogue::Store, ask: &[String], want: &Want) -> Result<Value> {
    let mut all = Vec::new();
    let (mut total, mut finds) = (0, 0);
    let kinds = kinds::all();
    let topics: Vec<&str> = kinds.iter().flat_map(|k| k.topics()).copied().collect();
    if let Some(x) = want.topics.iter().find(|x| !topics.contains(&x.as_str())) {
        return Err(value_error(format!(
            "topic: one of {}, not {x}",
            topics.join(", ")
        )));
    }
    for a in ask {
        if !kinds.iter().any(|k| k.ask() == a) {
            let known: Vec<&str> = kinds.iter().map(|k| k.ask()).collect();
            return Err(value_error(format!(
                "ask: one of {}, not {a}",
                known.join(", ")
            )));
        }
    }
    for k in kinds {
        if !ask.is_empty() && !ask.iter().any(|a| a == k.ask()) {
            continue;
        }
        if !want.topics.is_empty() && !want.topics.iter().any(|x| k.topics().contains(&x.as_str()))
        {
            continue;
        }
        let got = k.questions(st, want)?;
        total += got.total;
        finds += got.finds;
        all.extend(got.questions);
    }
    all.sort_by_key(|(n, _)| std::cmp::Reverse(*n));
    all.truncate(want.n);
    Ok(
        json!({"questions": all.into_iter().map(|(_, q)| q).collect::<Vec<_>>(), "total": total, "finds": finds}),
    )
}

fn answer(api: &Arc<Api>, route: &str, req: &Request) -> Result<Reply> {
    let st = api.store()?;
    let tell = || api.publish(&py_of_json(&json!({"type": "questions"})));
    let out = match route {
        "GET /api/questions" => {
            let all = gather::catch_up(&st, gather::A_LOOK)?;
            let want = Want {
                n: req.int_query("n", 20)?.clamp(0, MOST) as usize,
                topics: words(req.q("topic")),
                clips: words(req.q("clip")),
                not: settings::read(&fusion_reads::api::home(api)).off(),
                resource: match req.q("ref").filter(|r| !r.is_empty()) {
                    Some(r) => Some(resource(&st, r)?),
                    None => None,
                },
            };
            let mut v = questions(&st, &words(req.q("ask")), &want)?;
            // (a large library is gathered over the first few looks: there's more than this says)
            v["reading"] = json!(!all);
            v
        }
        "POST /api/questions/{id}/answer" => {
            crate::schema::ensure(&st)?;
            let (kind, id) = kinds::of_id(req.param("id"))?;
            let s = kind.answer(&st, id, &said(body(req)?)?)?;
            tell();
            json!({"settled": s.settled, "files": s.files, "undo": s.undo})
        }
        "POST /api/questions/undo" => {
            let id = body(req)?
                .get("undo")
                .and_then(Value::as_i64)
                .ok_or_else(|| value_error("undo: the answer's number"))?;
            store::undo(&st, id)?;
            tell();
            json!({"undone": id})
        }
        "GET /api/questions/answers" => {
            crate::schema::ensure(&st)?;
            json!({"answers": store::answers(&st, req.int_query("n", 50)?.clamp(1, 500))?, "right": is::right(&st)?})
        }
        "GET /api/questions/about/{target}" => {
            gather::catch_up(&st, gather::A_LOOK)?;
            let target = req.param("target").to_string();
            match resource(&st, &target) {
                Ok(rid) => about::of(
                    &st,
                    &target,
                    rid,
                    &settings::read(&fusion_reads::api::home(api)).off(),
                )?,
                // (a recording nothing looked at yet: nothing found, not a mistake)
                Err(e) if e.kind == "LookupError" && target.starts_with('m') => {
                    json!({"ref": target, "itself": {}, "found": [], "waiting": 0})
                }
                Err(e) => return Err(e),
            }
        }
        "POST /api/questions/about/{target}" => {
            crate::schema::ensure(&st)?;
            let rid = resource(&st, req.param("target"))?;
            let b = body(req)?;
            let group = b.get("group").and_then(Value::as_i64);
            let topic = b.get("topic").and_then(Value::as_str).map(str::to_string);
            let s = is::in_file(&st, rid, group, &said(b)?, topic.as_deref())?;
            tell();
            json!({"settled": s.settled, "files": s.files, "undo": s.undo})
        }
        "GET /api/questions/settings" => json!(settings::read(&fusion_reads::api::home(api))),
        "POST /api/questions/settings" => {
            let home = fusion_reads::api::home(api);
            let b = body(req)?;
            let mut s = settings::read(&home);
            for (k, v) in &b {
                let on = v
                    .as_bool()
                    .ok_or_else(|| value_error(format!("{k}: true or false")))?;
                match k.as_str() {
                    "gender" => s.gender = on,
                    "feelings" => s.feelings = on,
                    _ => {
                        return Err(value_error(format!(
                            "{k}: only gender and feelings can be switched"
                        )));
                    }
                }
            }
            settings::write(&home, s)?;
            tell();
            json!(s)
        }
        _ => return Ok(Reply::Original),
    };
    Ok(Reply::ok(py_of_json(&out)))
}
