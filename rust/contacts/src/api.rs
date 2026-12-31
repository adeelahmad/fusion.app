//! `/api/contacts…` (ADR-203), behind the API's guard as every route is. GET routes never make the tables.
//!
//! - `GET /api/contacts` (`q`, `label`, `book`, `limit`, `offset`): contacts by name, the labels and address books there
//!   are, and how many were deleted.
//! - `POST /api/contacts` (a contact's details, `book`): a new one. `GET`/`PUT /api/contacts/{id}`: `v12` a person's,
//!   `k34` one that's nobody's (a company). A change says only what changes; `add` is more details beside those there.
//! - `POST /api/contacts/delete` (`{refs}`), `POST /api/contacts/restore` (`{cards}`), `GET /api/contacts/deleted`.
//! - `POST /api/contacts/label` (`{refs, add, drop}`).
//! - `POST /api/contacts/import` (`book`, `label`; the file is the body, or `{text}` or `{path}` names it), `POST /api/contacts/import/undo` (`{batch}`).
//! - `GET /api/contacts/export` (`refs`, or `q`, `label`, `book`): a .vcf file.
//! - `GET /api/contacts/photo/{card}`, `PUT`/`DELETE /api/contacts/{id}/photo` (the picture is the body, or `{path}` names it).
//! - `GET /api/contacts/same`: those that look like one. `POST /api/contacts/join` (`{into, other}`),
//!   `POST /api/contacts/apart` (`{cards: [a, b]}`: two people; `{card}`: not the person it's with).
//! - `GET /api/contacts/books`: the address books, the accounts they're in, and how many contacts are only in Fusion.
//!   `PUT /api/contacts/books/{id}` (`{used}`: kept in step or not; `{main}`: new contacts go there; `{bring}`: those only
//!   in Fusion go in it too). `POST /api/contacts/sync`: every address book, now. Accounts are connected at `/api/dav`.

use std::sync::Arc;

use fusion_catalogue::Store;
use fusion_config::Result;
use fusion_papers::store::{i, lookup_error, value_error};
use fusion_reads::api::{Api, Reply, Request};
use fusion_resources::model::py_of_json;
use serde_json::{Map, Value, json};

use crate::details::Details;
use crate::store::{self, Filter};
use crate::{far, files, same, who};

pub const ROUTES: [&str; 21] = [
    "GET /api/contacts",
    "POST /api/contacts",
    "GET /api/contacts/{id}",
    "PUT /api/contacts/{id}",
    "POST /api/contacts/delete",
    "POST /api/contacts/restore",
    "GET /api/contacts/deleted",
    "POST /api/contacts/label",
    "POST /api/contacts/import",
    "POST /api/contacts/import/undo",
    "GET /api/contacts/export",
    "GET /api/contacts/photo/{card}",
    "PUT /api/contacts/{id}/photo",
    "DELETE /api/contacts/{id}/photo",
    "GET /api/contacts/same",
    "POST /api/contacts/join",
    "POST /api/contacts/apart",
    "GET /api/contacts/of",
    "GET /api/contacts/books",
    "PUT /api/contacts/books/{id}",
    "POST /api/contacts/sync",
];

/// The largest file taken, and the largest photo.
pub const MOST_FILE: usize = 64 * 1024 * 1024;
pub const MOST_PHOTO: usize = 2 * 1024 * 1024;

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

pub(crate) fn ok(v: &Value) -> Reply {
    Reply::ok(py_of_json(v))
}

pub(crate) fn body(req: &Request) -> Result<Map<String, Value>> {
    if req.body.iter().all(u8::is_ascii_whitespace) {
        return Ok(Map::new());
    }
    match serde_json::from_slice(&req.body) {
        Ok(Value::Object(m)) => Ok(m),
        Ok(_) => Err(value_error("the body is a JSON object")),
        Err(e) => Err(value_error(format!("the body isn’t JSON: {e}"))),
    }
}

fn words(b: &Map<String, Value>, k: &str) -> Result<Vec<String>> {
    match b.get(k) {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(v)) => v
            .iter()
            .map(|x| {
                x.as_str()
                    .map(|s| s.trim().to_string())
                    .ok_or_else(|| value_error(format!("{k}: a list of words")))
            })
            .collect(),
        Some(_) => Err(value_error(format!("{k}: a list of words"))),
    }
}

fn numbers(b: &Map<String, Value>, k: &str) -> Result<Vec<i64>> {
    b.get(k)
        .and_then(Value::as_array)
        .and_then(|v| v.iter().map(Value::as_i64).collect())
        .ok_or_else(|| value_error(format!("{k}: a list of numbers")))
}

/// The body, when it names what to read (`{text}` or `{path}`) in place of being the file: how an AI gives one, having no
/// file of its own to send. No contacts file and no picture is a JSON object.
fn named(req: &Request) -> Result<Option<Map<String, Value>>> {
    let Ok(Value::Object(b)) = serde_json::from_slice(&req.body) else {
        return Ok(None);
    };
    if text(&b, "text").is_empty() && text(&b, "path").is_empty() {
        return Err(value_error("give the file’s full path, or its text"));
    }
    Ok(Some(b))
}

fn given_in<'a>(b: &'a Map<String, Value>, k: &str) -> Option<&'a str> {
    Some(text(b, k)).filter(|v| !v.is_empty())
}

/// A file on this computer, by its full path.
fn from_path(path: &str, most: usize) -> Result<Vec<u8>> {
    let p = std::path::Path::new(path);
    if !p.is_absolute() {
        return Err(value_error("give the file’s full path"));
    }
    let about = std::fs::metadata(p)
        .ok()
        .filter(std::fs::Metadata::is_file)
        .ok_or_else(|| lookup_error(format!("there’s no file at {path}")))?;
    if about.len() > most as u64 {
        return Err(value_error(format!(
            "that file is too large: use one under {} MB",
            most / 1024 / 1024
        )));
    }
    std::fs::read(p).map_err(|e| value_error(format!("can’t read {path}: {e}")))
}

pub(crate) fn text<'a>(b: &'a Map<String, Value>, k: &str) -> &'a str {
    b.get(k).and_then(Value::as_str).unwrap_or("").trim()
}

fn details(b: &Map<String, Value>) -> Result<Details> {
    let mut b = b.clone();
    b.remove("book");
    serde_json::from_value(Value::Object(b))
        .map_err(|e| value_error(format!("that isn’t a contact’s details: {e}")))
}

/// A contact's details with what's said of them put over: what isn't said stays. `fields` is all of them; `add` more
/// beside those there are.
fn over(now: &Value, said: &Map<String, Value>) -> Result<Details> {
    let mut d = now.as_object().cloned().unwrap_or_default();
    let parts = ["prefix", "given", "middle", "family", "suffix"];
    let named = said.get("name").and_then(Value::as_str).unwrap_or("");
    if parts.iter().any(|k| said.contains_key(*k)) {
        // (put together again from its parts)
        d.remove("name");
    } else if !named.is_empty() && d.get("name").and_then(Value::as_str) != Some(named) {
        for k in parts {
            d.remove(k);
        }
    }
    for (k, v) in said.iter().filter(|(k, _)| *k != "add") {
        d.insert(k.clone(), v.clone());
    }
    if let Some(more) = said.get("add") {
        let more = more
            .as_array()
            .ok_or_else(|| value_error("add: a list of details"))?;
        match d.entry("fields").or_insert_with(|| json!([])) {
            Value::Array(all) => all.extend(more.iter().cloned()),
            _ => return Err(value_error("fields: a list of details")),
        }
    }
    details(&d)
}

/// Pages that show contacts, people or birthdays read them again.
pub fn told(api: &Arc<Api>) {
    for what in ["contacts", "dates"] {
        api.publish(&py_of_json(&json!({"type": what})));
    }
}

fn books(api: &Arc<Api>, st: &Store) -> Result<Value> {
    let accounts: Vec<Value> = fusion_dav::accounts::list(&fusion_reads::api::home(api))
        .iter()
        .filter(|a| a.uses(fusion_dav::Service::Contacts))
        .map(fusion_dav::accounts::Account::json)
        .collect();
    let books = store::books(st)?;
    Ok(json!({"books": books, "accounts": accounts, "only_here": far::only_here(st)?}))
}

fn filter(req: &Request) -> Filter {
    let n = |k: &str, d: usize| req.q(k).and_then(|v| v.parse().ok()).unwrap_or(d);
    Filter {
        q: req.q_given("q").map(str::to_string),
        label: req.q_given("label").map(str::to_string),
        book: req.q_given("book").map(str::to_string),
        limit: n("limit", 200),
        offset: n("offset", 0),
    }
}

fn answer(api: &Arc<Api>, route: &str, req: &Request) -> Result<Reply> {
    let st = api.store()?;
    let changed = |v: &Value| {
        told(api);
        Ok(ok(v))
    };
    match route {
        "GET /api/contacts" => Ok(ok(&store::list(&st, &filter(req))?)),
        // whose address or number this is, for the pages that show one
        "GET /api/contacts/of" => {
            let (kind, v) = match (req.q_given("email"), req.q_given("phone")) {
                (Some(v), _) => ("email", v),
                (_, Some(v)) => ("phone", v),
                _ => return Err(value_error("give an email or a phone")),
            };
            let found = store::by_value(&st, kind, v)?;
            Ok(ok(
                &json!({"items": found.iter().map(|(k, n)| json!({"ref": k, "name": n})).collect::<Vec<_>>()}),
            ))
        }
        "POST /api/contacts" => {
            let b = body(req)?;
            let key = store::create(&st, details(&b)?, Some(text(&b, "book")))?;
            changed(&store::get(&st, &key)?)
        }
        "GET /api/contacts/{id}" => Ok(ok(&store::get(&st, req.param("id"))?)),
        "PUT /api/contacts/{id}" => {
            let to = over(&store::get(&st, req.param("id"))?["details"], &body(req)?)?;
            let key = store::save(&st, req.param("id"), to)?;
            changed(&store::get(&st, &key)?)
        }
        "POST /api/contacts/delete" => {
            let cards = store::remove(&st, &words(&body(req)?, "refs")?)?;
            changed(&json!({"cards": cards}))
        }
        "POST /api/contacts/restore" => {
            let n = store::restore(&st, &numbers(&body(req)?, "cards")?)?;
            changed(&json!({"restored": n}))
        }
        "GET /api/contacts/deleted" => Ok(ok(
            &json!({"items": store::deleted(&st)?, "days": store::KEPT}),
        )),
        "POST /api/contacts/label" => {
            let b = body(req)?;
            let n = store::label(
                &st,
                &words(&b, "refs")?,
                &words(&b, "add")?,
                &words(&b, "drop")?,
            )?;
            changed(&json!({"changed": n}))
        }
        "POST /api/contacts/import" => {
            let given = named(req)?;
            let b = given.clone().unwrap_or_default();
            let raw = match given {
                Some(b) if !text(&b, "text").is_empty() => text(&b, "text").as_bytes().to_vec(),
                Some(b) => from_path(text(&b, "path"), MOST_FILE)?,
                None => req.body.to_vec(),
            };
            if raw.is_empty() {
                return Err(value_error(
                    "There’s nothing in that file. Choose a .vcf or .csv file with contacts in it.",
                ));
            }
            let (cards, bad) = files::read(&raw)?;
            if cards.is_empty() {
                return Err(value_error("no contacts in that file"));
            }
            let mut r = files::import(
                &st,
                cards,
                req.q_given("book").or(given_in(&b, "book")),
                req.q_given("label").or(given_in(&b, "label")),
            )?;
            r.failed += bad;
            changed(&r.json())
        }
        "POST /api/contacts/import/undo" => {
            let n = files::undo(&st, text(&body(req)?, "batch"))?;
            changed(&json!({"undone": n}))
        }
        "GET /api/contacts/export" => {
            let keys = match req.q_given("refs") {
                Some(r) => r.split(',').map(|k| k.trim().to_string()).collect(),
                None => store::keys(&st, &filter(req))?,
            };
            let name = match keys.as_slice() {
                [one] => {
                    let v = store::get(&st, one)?;
                    fusion_reads::api::safe_name(v["name"].as_str().unwrap_or("contact"))
                }
                _ => "contacts".into(),
            };
            Ok(Reply::Raw {
                status: 200,
                headers: vec![
                    ("Content-Type".into(), "text/vcard; charset=utf-8".into()),
                    (
                        "Content-Disposition".into(),
                        format!("attachment; filename=\"{name}.vcf\""),
                    ),
                ],
                body: files::export(&st, &keys)?.into_bytes(),
            })
        }
        "GET /api/contacts/books" => Ok(ok(&books(api, &st)?)),
        "PUT /api/contacts/books/{id}" => {
            let b = body(req)?;
            let is = |k: &str| b.get(k).and_then(Value::as_bool);
            let brought = far::change(
                &st,
                req.param("id"),
                is("used"),
                is("main"),
                is("bring") == Some(true),
            )?;
            let mut v = books(api, &st)?;
            v["brought"] = brought.into();
            changed(&v)
        }
        "POST /api/contacts/sync" => {
            let did = far::all_now(&st, &fusion_reads::api::home(api))?;
            let mut v = books(api, &st)?;
            v["sent"] = did.sent.into();
            v["came"] = did.came.into();
            v["went"] = did.went.into();
            v["refused"] = did.refused.into();
            changed(&v)
        }
        "GET /api/contacts/photo/{card}" => {
            let id = req.int_param("card")?;
            let found = store::cards(&st, "c.id = ?", &[i(id)])?
                .pop()
                .and_then(|h| store::photo(&h.card));
            let (kind, raw) = found.ok_or_else(|| lookup_error("that contact has no photo"))?;
            Ok(Reply::Raw {
                status: 200,
                headers: vec![
                    ("Content-Type".into(), kind.into()),
                    ("Cache-Control".into(), "private, max-age=86400".into()),
                    ("X-Content-Type-Options".into(), "nosniff".into()),
                ],
                body: raw,
            })
        }
        "PUT /api/contacts/{id}/photo" => {
            let raw = match named(req)? {
                Some(b) => from_path(text(&b, "path"), MOST_PHOTO)?,
                None => req.body.to_vec(),
            };
            if raw.len() > MOST_PHOTO {
                return Err(value_error("use a photo under 2 MB"));
            }
            store::save_photo(&st, req.param("id"), Some(&raw))?;
            changed(&store::get(&st, req.param("id"))?)
        }
        "DELETE /api/contacts/{id}/photo" => {
            store::save_photo(&st, req.param("id"), None)?;
            changed(&store::get(&st, req.param("id"))?)
        }
        "GET /api/contacts/same" => {
            let items = same::pairs(&st)?;
            Ok(ok(&json!({"total": items.len(), "items": items})))
        }
        "POST /api/contacts/join" => {
            let b = body(req)?;
            let v = join(api, &st, text(&b, "into"), text(&b, "other"))?;
            changed(&v)
        }
        "POST /api/contacts/apart" => {
            let b = body(req)?;
            if let Some(id) = b.get("card").and_then(Value::as_i64) {
                let v = who::apart(&st, id)?
                    .ok_or_else(|| lookup_error("that contact isn’t in Fusion any more"))?;
                return changed(&store::get(&st, &format!("v{v}"))?);
            }
            let two = numbers(&b, "cards")?;
            let [a, c] = two[..] else {
                return Err(value_error("cards: the two that aren’t one"));
            };
            same::never(&st, &[a], &[c])?;
            changed(&json!({"ok": true}))
        }
        _ => Err(lookup_error(format!("no such route: {route}"))),
    }
}

/// Two people are joined as People joins them, so everything of theirs goes along and it can be undone.
fn join(api: &Arc<Api>, st: &Arc<Store>, into: &str, other: &str) -> Result<Value> {
    match same::join(st, into, other)? {
        same::Join::Done(key, cards) => Ok(json!({"ref": key, "cards": cards, "merges": []})),
        same::Join::People(name, names) => {
            let r = fusion_reads::api::handle(
                api,
                "POST /api/people/merge",
                &Request {
                    method: "POST".into(),
                    body: json!({"into": name, "names": names})
                        .to_string()
                        .into_bytes(),
                    ..Request::default()
                },
            )?;
            let said: Value = serde_json::from_slice(&r.bytes()).unwrap_or(Value::Null);
            crate::settle::every(st)?;
            Ok(json!({"ref": into, "cards": [], "merges": said["merges"]}))
        }
    }
}
