//! `/api/papers…` and `/api/family…` (ADR-148), behind the API's guard as every route is. GET routes never make the
//! tables, and never answer with a hidden value.
//!
//! - `GET /api/papers` (`person`, `section`, `state` = filed|waiting|no|any, `q`, `due=1`): documents, the sections
//!   they're in, and how many wait or expire. `named=scan.pdf`: only the file of that name, as below, with `read`:
//!   whether its words are in.
//! - `GET /api/papers/{id}`: one; for a file not filed yet, what it seems to be.
//! - `PUT /api/papers/{id}` (`{people, section, type, title, note, fields, old}`): file it, or change it.
//! - `POST /api/papers/{id}/state` (`{state}` filed|no|waiting, or `{seen}`).
//! - `POST /api/papers/state` (`{ids, state}`): the same for several at once; those that couldn't be are listed.
//! - `POST /api/papers/{id}/show`: its hidden values, for the owner only (never an agent, never a connected app).
//! - `POST /api/papers/look`: every file not looked at yet is: a job (`{wait}`: at once; `{id}`: one file).
//! - `POST /api/papers/sections` (`{from, to}`): every document of one section put in another.
//! - `GET /api/papers/setup`: the sections and kinds of document there are, the owner's and those taken away too.
//! - `PUT /api/papers/sections` (`{id?, name}` adds, renames or puts back; `{order: [ids]}`), `DELETE …?id=&to=`.
//! - `PUT /api/papers/types` (`{id?, name, section, words, fields, renews, notice}`), `DELETE …?id=`.
//! - `GET /api/dates` (`person`, `q`, `days`): birthdays and other days, and those a document says.
//! - `POST /api/dates`, `PUT /api/dates/{id}` (`{person, kind, name, date, note, remind}`, or `{line}`: "Omar, 3 April"), `GET`/`DELETE /api/dates/{id}`;
//!   `POST /api/dates/no` (`{person, date}`): not asked again.
//! - `GET /api/family` (`person`): who is related to whom, and what might follow.
//! - `POST /api/family/ties` (`{person, other, word}`): `other` is `person`'s `word`.
//! - `DELETE /api/family/ties/{id}`; `POST /api/family/no` (`{person, other, relation}`): not asked again.

use std::sync::Arc;

use fusion_catalogue::Store;
use fusion_config::Result;
use fusion_reads::api::{Api, Reply, Request};
use fusion_resources::model::py_of_json;
use serde_json::{Map, Value, json};

use crate::setup::{self, PutKind, Setup};
use crate::store::{self, Field, Filter, Put, lookup_error, text, value_error};
use crate::{days, family, hidden, look};

pub const ROUTES: [&str; 23] = [
    "GET /api/papers",
    "GET /api/papers/{id}",
    "PUT /api/papers/{id}",
    "POST /api/papers/{id}/state",
    "POST /api/papers/state",
    "POST /api/papers/{id}/show",
    "POST /api/papers/look",
    "POST /api/papers/sections",
    "GET /api/papers/setup",
    "PUT /api/papers/sections",
    "DELETE /api/papers/sections",
    "PUT /api/papers/types",
    "DELETE /api/papers/types",
    "GET /api/dates",
    "POST /api/dates",
    "GET /api/dates/{id}",
    "PUT /api/dates/{id}",
    "DELETE /api/dates/{id}",
    "POST /api/dates/no",
    "GET /api/family",
    "POST /api/family/ties",
    "DELETE /api/family/ties/{id}",
    "POST /api/family/no",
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

fn yes(b: &Map<String, Value>, k: &str) -> Result<Option<bool>> {
    match b.get(k) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(v)) => Ok(Some(*v)),
        Some(_) => Err(value_error(format!("{k}: true or false"))),
    }
}

fn number(b: &Map<String, Value>, k: &str) -> Result<Option<i64>> {
    match b.get(k) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v
            .as_i64()
            .map(Some)
            .ok_or_else(|| value_error(format!("{k}: a number"))),
    }
}

/// A list of words.
fn several(b: &Map<String, Value>, k: &str) -> Result<Option<Vec<String>>> {
    match b.get(k) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(v)) => v
            .iter()
            .map(|x| x.as_str().map(str::to_string))
            .collect::<Option<Vec<_>>>()
            .map(Some)
            .ok_or_else(|| value_error(format!("{k}: a list of words"))),
        Some(_) => Err(value_error(format!("{k}: a list of words"))),
    }
}

fn date(b: &Map<String, Value>) -> Result<days::Put> {
    if let Some(l) = words(b, "line")? {
        let (person, date) =
            days::said(&l).ok_or_else(|| value_error("write it as: Omar Rivers, 3 April 1990"))?;
        return Ok(days::Put {
            person: Some(person),
            date: Some(date),
            ..days::Put::default()
        });
    }
    Ok(days::Put {
        person: words(b, "person")?,
        kind: words(b, "kind")?,
        name: words(b, "name")?,
        date: words(b, "date")?,
        note: words(b, "note")?,
        remind: number(b, "remind")?,
        paper: yes(b, "read")?.unwrap_or(false),
    })
}

/// The owner's own voices, as Settings names them.
pub fn me(api: &Arc<Api>, st: &Store) -> Result<Vec<i64>> {
    let names = fusion_datasets::source::owner_names(&*api.cfg()?);
    Ok(fusion_datasets::source::owner_voices(st, &names).unwrap_or_default())
}

/// Pages that show these read them again.
pub fn told(api: &Arc<Api>, what: &str) {
    api.publish(&py_of_json(&json!({"type": what})));
}

fn one(st: &Store, id: i64, me: &[i64]) -> Result<Value> {
    let mut v = match store::get(st, id)? {
        Some(p) => Value::Object(p),
        None => match look::guess(st, id, me)? {
            Some(g) => look::guess_json(id, &g),
            None => {
                json!({"id": id, "ref": format!("x{id}"), "state": "", "type": "", "section": "", "people": [], "fields": []})
            }
        },
    };
    let own = Setup::read(st)?;
    let kind = v["type"].as_str().unwrap_or("").to_string();
    v["sections"] = own.sections_json();
    v["types"] = own.types_json(&kind);
    Ok(v)
}

fn put(b: &Map<String, Value>) -> Result<Put> {
    let people = match b.get("people") {
        None | Some(Value::Null) => None,
        Some(Value::Array(v)) => Some(
            v.iter()
                .map(|x| {
                    x.as_str()
                        .map(str::to_string)
                        .ok_or_else(|| value_error("people: names"))
                })
                .collect::<Result<Vec<_>>>()?,
        ),
        Some(_) => return Err(value_error("people: a list of names")),
    };
    let fields = match b.get("fields") {
        None | Some(Value::Null) => None,
        Some(Value::Array(v)) => Some(
            v.iter()
                .map(|x| {
                    let o = x
                        .as_object()
                        .ok_or_else(|| value_error("fields: a list of {label, value}"))?;
                    Ok(Field {
                        key: words(o, "key")?,
                        label: words(o, "label")?.unwrap_or_default(),
                        kind: words(o, "kind")?,
                        value: words(o, "value")?,
                        hidden: yes(o, "hidden")?,
                    })
                })
                .collect::<Result<Vec<_>>>()?,
        ),
        Some(_) => return Err(value_error("fields: a list of {label, value}")),
    };
    Ok(Put {
        section: words(b, "section")?,
        kind: words(b, "type")?,
        title: words(b, "title")?,
        note: words(b, "note")?,
        people,
        fields,
        old: if b.contains_key("old") {
            Some(yes(b, "old")?)
        } else {
            None
        },
    })
}

fn answer(api: &Arc<Api>, route: &str, req: &Request) -> Result<Reply> {
    let st = api.store()?;
    match route {
        "GET /api/papers" if req.q("named").is_some() => {
            let name = req.q("named").unwrap_or_default();
            let item = match look::named(&st, name)? {
                Some((id, kind, read)) => {
                    let mut v = one(&st, id, &me(api, &st)?)?;
                    v["name"] = json!(name);
                    v["kind"] = json!(kind);
                    v["read"] = json!(read);
                    v
                }
                None => Value::Null,
            };
            Ok(ok(&json!({"item": item})))
        }
        "GET /api/papers" => {
            let every = store::list(
                &st,
                &Filter {
                    person: req.q("person").map(str::to_string),
                    ..Filter::default()
                },
            )?;
            let of = |s: &str| every.iter().filter(|p| text(p, "state") == s).count();
            let filed: Vec<_> = every
                .iter()
                .filter(|p| text(p, "state") == "filed")
                .cloned()
                .collect();
            let state = req.q("state").unwrap_or("filed");
            if !["filed", "waiting", "no", "any"].contains(&state) {
                return Err(value_error("state: filed, waiting, no or any"));
            }
            let items = store::list(
                &st,
                &Filter {
                    person: req.q("person").map(str::to_string),
                    section: req.q("section").map(str::to_string),
                    state: (state != "any").then(|| state.to_string()),
                    q: req.q("q").map(str::to_string),
                    due: matches!(req.q("due"), Some("1" | "true")),
                    id: None,
                },
            )?;
            Ok(ok(&json!({
                "items": items, "sections": store::sections(&Setup::read(&st)?, &filed), "filed": filed.len(),
                "waiting": of("waiting"), "due": filed.iter().filter(|p| p["due"] == json!(true)).count(),
                "today": store::today(&st)?,
            })))
        }
        "GET /api/papers/{id}" => {
            let id = store::resource(&st, req.param("id"))?;
            Ok(ok(&one(&st, id, &me(api, &st)?)?))
        }
        "PUT /api/papers/{id}" => {
            let id = store::resource(&st, req.param("id"))?;
            let me = me(api, &st)?;
            store::save(&st, id, &put(&body(req)?)?, &me)?;
            told(api, "papers");
            Ok(ok(&one(&st, id, &me)?))
        }
        "POST /api/papers/{id}/state" => {
            let id = store::resource(&st, req.param("id"))?;
            let b = body(req)?;
            if let Some(seen) = yes(&b, "seen")? {
                store::seen(&st, id, seen)?;
            } else {
                store::set_state(&st, id, &words(&b, "state")?.unwrap_or_default())?;
            }
            told(api, "papers");
            Ok(ok(&one(&st, id, &me(api, &st)?)?))
        }
        "POST /api/papers/state" => {
            let b = body(req)?;
            let state = words(&b, "state")?.unwrap_or_default();
            let ids = b
                .get("ids")
                .and_then(Value::as_array)
                .ok_or_else(|| value_error("ids: a list of documents"))?;
            let (mut done, mut failed) = (Vec::new(), Vec::new());
            for r in ids {
                let r = r.as_str().map_or_else(|| r.to_string(), str::to_string);
                match store::resource(&st, &r).and_then(|id| store::set_state(&st, id, &state)) {
                    Ok(()) => done.push(r),
                    Err(e) => failed.push(json!({"ref": r, "error": e.message})),
                }
            }
            told(api, "papers");
            Ok(ok(&json!({"done": done, "failed": failed})))
        }
        "POST /api/papers/{id}/show" => {
            let id = store::resource(&st, req.param("id"))?;
            let values: Map<String, Value> = look::values(&st, id)?
                .into_iter()
                .filter(|v| v.secret)
                .map(|v| (v.key, json!(v.value)))
                .collect();
            Ok(ok(&json!({"id": id, "values": values})))
        }
        "POST /api/papers/look" => {
            let b = body(req)?;
            let me = me(api, &st)?;
            if let Some(r) = b.get("id") {
                let id = store::resource(
                    &st,
                    &r.as_str().map_or_else(|| r.to_string(), str::to_string),
                )?;
                let waiting = look::look_as(&st, id, &me, yes(&b, "added")?.unwrap_or(false))?;
                told(api, "papers");
                return Ok(ok(&json!({"looked": 1, "waiting": usize::from(waiting)})));
            }
            if yes(&b, "wait")?.unwrap_or(false) {
                let (looked, waiting) = look::look_all(&st, &me, &|_, _| true)?;
                told(api, "papers");
                return Ok(ok(&json!({"looked": looked, "waiting": waiting})));
            }
            let a = Arc::clone(api);
            let work: fusion_reads::jobs::Work = Arc::new(move |job| {
                let step = |k: usize, of: usize| {
                    if k.is_multiple_of(25) {
                        job.add(py_of_json(
                            &json!({"type": "progress", "done": k, "total": of}),
                        ));
                    }
                    job.go_on()
                };
                let (looked, waiting) = look::look_all(&*a.store()?, &me, &step)?;
                told(&a, "papers");
                Ok(py_of_json(&json!({"looked": looked, "waiting": waiting})))
            });
            let job =
                fusion_reads::jobs::new_job(api, "papers", "Looking for documents to file", work);
            Ok(Reply::Json {
                status: 202,
                body: py_of_json(&json!({"job": job.id.as_str()})),
            })
        }
        "POST /api/papers/sections" => {
            let b = body(req)?;
            let n = setup::join_sections(
                &st,
                &words(&b, "from")?.unwrap_or_default(),
                &words(&b, "to")?.unwrap_or_default(),
            )?;
            told(api, "papers");
            Ok(ok(&json!({"moved": n})))
        }
        "GET /api/papers/setup" => Ok(ok(&setup::all_of(&st)?)),
        "PUT /api/papers/sections" => {
            let b = body(req)?;
            let id = match several(&b, "order")? {
                Some(ids) => {
                    setup::order(&st, &ids)?;
                    None
                }
                None => Some(setup::put_section(
                    &st,
                    words(&b, "id")?.as_deref(),
                    words(&b, "name")?.as_deref(),
                )?),
            };
            changed(api, &st, id.map(|id| json!({"id": id})))
        }
        "DELETE /api/papers/sections" => {
            let n = setup::drop_section(&st, req.q("id").unwrap_or(""), req.q("to"))?;
            changed(api, &st, Some(json!({"moved": n})))
        }
        "PUT /api/papers/types" => {
            let b = body(req)?;
            let fields = match b.get("fields") {
                None | Some(Value::Null) => None,
                Some(v) => Some(
                    v.as_array()
                        .and_then(|v| v.iter().map(|x| x.as_object().cloned()).collect())
                        .ok_or_else(|| value_error("fields: a list of {label, kind, hidden}"))?,
                ),
            };
            let id = setup::put_kind(
                &st,
                &PutKind {
                    id: words(&b, "id")?,
                    name: words(&b, "name")?,
                    section: words(&b, "section")?,
                    words: several(&b, "words")?,
                    fields,
                    renews: yes(&b, "renews")?,
                    notice: number(&b, "notice")?,
                },
            )?;
            changed(api, &st, Some(json!({"id": id})))
        }
        "DELETE /api/papers/types" => {
            let n = setup::drop_kind(&st, req.q("id").unwrap_or(""))?;
            changed(api, &st, Some(json!({"documents": n})))
        }
        "GET /api/dates" => {
            let person = req.q("person").map(str::to_string);
            let within = req.q("days").map(str::parse).transpose();
            let f = days::Filter {
                person: person.clone(),
                q: req.q("q").map(str::to_string),
                days: within.map_err(|_| value_error("days: a number"))?,
            };
            Ok(ok(&json!({
                "items": days::list(&st, &f)?, "suggested": days::suggested(&st, person.as_deref())?,
                "today": store::today(&st)?,
            })))
        }
        "POST /api/dates" => {
            let id = days::save(&st, None, &date(&body(req)?)?)?;
            told(api, "dates");
            Ok(ok(&days::get(&st, id)?))
        }
        "GET /api/dates/{id}" => Ok(ok(&days::get(&st, req.int_param("id")?)?)),
        "PUT /api/dates/{id}" => {
            let id = days::save(&st, Some(req.int_param("id")?), &date(&body(req)?)?)?;
            told(api, "dates");
            Ok(ok(&days::get(&st, id)?))
        }
        "DELETE /api/dates/{id}" => {
            let was = days::drop(&st, req.int_param("id")?)?;
            told(api, "dates");
            Ok(ok(&was))
        }
        "POST /api/dates/no" => {
            let b = body(req)?;
            let need = |k: &str| words(&b, k).map(Option::unwrap_or_default);
            days::never(&st, &need("person")?, &need("date")?)?;
            told(api, "dates");
            Ok(ok(&json!({"ok": true})))
        }
        "GET /api/family" => Ok(ok(&family::read(&st, &me(api, &st)?, req.q("person"))?)),
        "POST /api/family/ties" => {
            let b = body(req)?;
            let need = |k: &str| words(&b, k).map(Option::unwrap_or_default);
            let id = family::tie(&st, &need("person")?, &need("other")?, &need("word")?)?;
            told(api, "family");
            Ok(ok(&json!({"id": id})))
        }
        "DELETE /api/family/ties/{id}" => {
            let was = family::untie(&st, req.int_param("id")?)?;
            told(api, "family");
            Ok(ok(&was))
        }
        "POST /api/family/no" => {
            let b = body(req)?;
            let need = |k: &str| words(&b, k).map(Option::unwrap_or_default);
            family::never(&st, &need("other")?, &need("relation")?, &need("person")?)?;
            told(api, "family");
            Ok(ok(&json!({"ok": true})))
        }
        _ => Err(lookup_error(route.to_string())),
    }
}

/// Sections or kinds changed: everything there is now, with what was done.
fn changed(api: &Arc<Api>, st: &Store, did: Option<Value>) -> Result<Reply> {
    told(api, "papers");
    let mut all = setup::all_of(st)?;
    if let Some(Value::Object(d)) = did {
        for (k, v) in d {
            all[k.as_str()] = v;
        }
    }
    Ok(ok(&all))
}

/// The app gives the mask the catalogue in use, as it starts.
pub fn guard(api: &Arc<Api>) {
    let a = Arc::clone(api);
    hidden::set_store(Arc::new(move || a.store().ok()));
}
