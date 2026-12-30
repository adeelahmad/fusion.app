//! `/api/questions…` (ADR-222), behind the API's guard as every route is.
//!
//! - `GET /api/questions` (`n`, `ask=is,name,link`, `topic=things,names`, `clip=picture,video,sound,text`, `ref=x12`,
//!   `members=6`, `by=sure`): what Fusion found and wants to know, the most common first. With `members`, each question
//!   that covers several clips shows up to that many, to pick out those that aren't (`leave_out`). `by=sure`: of the most
//!   common, those Fusion is surest of first.
//! - `POST /api/questions/{id}/answer` (`{answer: yes|no|other|unsure, value, find, leave_out}`): one answer, and how
//!   many finds in how many files it settled.
//! - `POST /api/questions/undo` (`{undo}`): an answer taken back; `{"undo": "last", "via"}`: the last one given there.
//! - `GET /api/questions/answers`: the answers given, the newest first, and how often Fusion was right.
//! - `GET /api/questions/about/{target}`: everything found in one file, and what was said of it;
//!   `POST …` (`{group, answer: yes|no|clear}` or `{answer: add, topic, value}`): said for that file alone.
//!
//! - `GET /api/questions/settings`, `POST …` (`{gender, feelings}`): whether those two are guessed at all.
//! - `GET /api/questions/people`: the people, how much of each is confirmed and how they're linked.
//! - `GET /api/your-ai`, `POST …` (`{name, shape, colour}`): the person's own AI ([`crate::ai`]).
//!
//! The assistant and AI apps may read the questions and pass on what the person said; `via` keeps which it was.

use std::sync::Arc;

use fusion_config::Result;
use fusion_reads::api::{Api, Reply, Request};
use fusion_resources::model::{Ref, py_of_json};
use serde_json::{Map, Value, json};

use crate::kinds::{self, Said, Want};
use crate::store::{self, lookup_error, value_error};
use crate::{about, ai, gather, is, settings};

pub const ROUTES: [&str; 11] = [
    "GET /api/questions",
    "POST /api/questions/{id}/answer",
    "POST /api/questions/undo",
    "GET /api/questions/answers",
    "GET /api/questions/about/{target}",
    "POST /api/questions/about/{target}",
    "GET /api/questions/settings",
    "POST /api/questions/settings",
    "GET /api/questions/people",
    "GET /api/your-ai",
    "POST /api/your-ai",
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
            .filter(|v| ["page", "phone", "watch", "assistant", "mcp"].contains(&v.as_str()))
            .unwrap_or_else(|| "api".into()),
        all: b,
    })
}

/// The questions wanted, from every kind of question, the most common first.
pub fn questions(
    st: &fusion_catalogue::Store,
    ask: &[String],
    want: &Want,
    by_sure: bool,
) -> Result<Value> {
    let n = want.n;
    let want = &Want {
        n: if by_sure { MOST as usize } else { n },
        ..want.clone()
    };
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
    if by_sure {
        // (what it has no guess for, or was put off, isn't something it's sure of)
        let sure = |q: &Value| q["clip"]["confidence"].as_f64().unwrap_or(0.0);
        all.retain(|(n, q)| *n > 0 && !q["guess"].is_null() && sure(q) > 0.0);
        all.sort_by(|a, b| sure(&b.1).total_cmp(&sure(&a.1)));
    }
    all.truncate(n);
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
                members: req.int_query("members", 0)?.clamp(0, 12) as usize,
            };
            let by_sure = match req.q("by").unwrap_or("") {
                "" | "common" => false,
                "sure" => true,
                b => return Err(value_error(format!("by: common or sure, not {b}"))),
            };
            let mut v = questions(&st, &words(req.q("ask")), &want, by_sure)?;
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
            let b = body(req)?;
            let id = match b.get("undo") {
                Some(Value::String(s)) if s == "last" => {
                    store::last(&st, b.get("via").and_then(Value::as_str))?
                }
                // (an AI app may give the number as words)
                Some(Value::String(s)) if s.parse::<i64>().is_ok() => s.parse().unwrap_or_default(),
                Some(v) if v.is_i64() => v.as_i64().unwrap_or_default(),
                _ => return Err(value_error("undo: the answer's number, or last")),
            };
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
        "GET /api/questions/people" => {
            crate::schema::ensure(&st)?;
            ai::town(&st)?
        }
        "GET /api/your-ai" => {
            crate::schema::ensure(&st)?;
            ai::view(&st, &fusion_reads::api::home(api))?
        }
        "POST /api/your-ai" => {
            crate::schema::ensure(&st)?;
            let home = fusion_reads::api::home(api);
            ai::set(&home, &body(req)?)?;
            tell();
            ai::view(&st, &home)?
        }
        _ => return Ok(Reply::Original),
    };
    Ok(Reply::ok(py_of_json(&out)))
}
