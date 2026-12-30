//! `/api/files/…` for the Files page (ADR-194), behind the API's guard as every route is. (`/api/files/{id}…` are the
//! recordings' routes, which came first.)
//!
//! What to act on is `refs` (`m12`, `x34`, `folder:5`) or `paths`, up to [`MOST`] at once. The answer is what was done
//! and what was left, each with why, so one file that can't doesn't hold up the rest.

use std::path::Path;
use std::sync::Arc;

use fusion_catalogue::Store;
use fusion_config::{PyError, Result};
use fusion_reads::api::{Api, Reply, Request};
use fusion_reads::db;
use fusion_resources::model::{find_path, py_of_json};
use serde_json::{Map, Value, json};

use crate::roots::{Roots, err, name_of, roots};
use crate::{change, download, links, list, star, trash, versions};

pub const MOST: usize = 5_000;

pub const ROUTES: [&str; 19] = [
    "GET /api/files/folders",
    "GET /api/files/places",
    "GET /api/files/in",
    "GET /api/files/one",
    "GET /api/files/starred",
    "GET /api/files/download",
    "GET /api/files/trash",
    "POST /api/files/folder",
    "POST /api/files/rename",
    "POST /api/files/move",
    "POST /api/files/star",
    "POST /api/files/trash",
    "POST /api/files/restore",
    "POST /api/files/empty",
    "GET /api/files/shared",
    "POST /api/files/share",
    "DELETE /api/files/share/{link}",
    "POST /api/files/versions/{version}/restore",
    "DELETE /api/files/versions/{version}",
];

/// A route of these, answered; None for any other (`fusion_reads::api::Extra`).
pub fn route(api: &Arc<Api>, route: &str, req: &Request) -> Option<Result<Reply>> {
    if links::VISITS.contains(&route) {
        return Some(links::visit(api, route, req));
    }
    if !ROUTES.contains(&route) {
        return None;
    }
    if route == "GET /api/files/download" {
        return Some(download(api, req));
    }
    Some(answer(api, route, req).map(|v| Reply::ok(py_of_json(&v))))
}

/// Pages showing files ask again.
pub fn tell(api: &Api) {
    api.publish(&py_of_json(&json!({"type": "files"})));
}

fn words(b: &Map<String, Value>, k: &str) -> Result<Vec<String>> {
    match b.get(k) {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(l)) if l.len() <= MOST => l
            .iter()
            .map(|v| {
                v.as_str()
                    .map(str::to_string)
                    .ok_or_else(|| err(format!("{k} is a list of words")))
            })
            .collect(),
        Some(Value::Array(_)) => Err(err(format!("That's more than {MOST} at once."))),
        Some(_) => Err(err(format!("{k} is a list"))),
    }
}

fn text<'a>(b: &'a Map<String, Value>, k: &str) -> Result<&'a str> {
    b.get(k)
        .and_then(Value::as_str)
        .ok_or_else(|| err(format!("{k} is needed")))
}

/// Something to act on: what it was called in the request, and where it is.
enum What {
    Ref(String),
    Path(String),
}

impl What {
    fn said(&self) -> &str {
        match self {
            What::Ref(t) | What::Path(t) => t,
        }
    }

    fn path(&self, st: &Store) -> Result<String> {
        match self {
            What::Path(p) => Ok(p.clone()),
            What::Ref(r) => list::path_of(st, r)?
                .map(|p| p.to_string_lossy().into_owned())
                .ok_or_else(|| {
                    err("It's part of another file, or it isn't a file on this computer.")
                }),
        }
    }

    /// Its lasting name: a file nothing has looked at yet gets one now, as a folder does.
    fn lasting(&self, st: &Store, roots: &Roots) -> Result<String> {
        match self {
            What::Ref(r) => {
                // (a recording is one thing, whichever of its two ids is said)
                let twin = match r.strip_prefix('x').and_then(|n| n.parse::<i64>().ok()) {
                    Some(n) if fusion_resources::schema::here(st)?.present() => db::one(
                        st,
                        "SELECT media_id FROM resources WHERE id = ?",
                        &[fusion_reads::py::int(n)],
                    )?
                    .ok_or_else(|| err("There's no such file."))
                    .map(|x| db::i(db::at(&x, "media_id")))?,
                    _ => None,
                };
                if let Some(m) = twin {
                    return Ok(format!("m{m}"));
                }
                let known = r.starts_with('x') || list::path_of(st, r)?.is_some();
                if known {
                    Ok(r.clone())
                } else {
                    Err(err("There's no such file."))
                }
            }
            What::Path(p) => {
                let p = roots.place(p)?;
                if p.path.is_dir() {
                    return Ok(format!("folder:{}", star::folder_id(st, &p.path)?));
                }
                let found = find_path(st, &p.path.to_string_lossy(), true)?;
                Ok(fusion_reads::py::get_or_none(&found, "ref").to_str())
            }
        }
    }
}

fn asked(b: &Map<String, Value>) -> Result<Vec<What>> {
    let mut out: Vec<What> = words(b, "refs")?.into_iter().map(What::Ref).collect();
    out.extend(words(b, "paths")?.into_iter().map(What::Path));
    if out.is_empty() {
        return Err(err("Say which files: refs or paths."));
    }
    Ok(out)
}

/// `GET /api/files/download?path=…&ref=…&version=…`: as many as are asked for.
fn download(api: &Arc<Api>, req: &Request) -> Result<Reply> {
    let st = api.store()?;
    if let Some(v) = req.q_given("version") {
        let (path, name) = versions::file_of(&st, v)?;
        return Ok(download::file(path, &name));
    }
    let roots = roots(api, &st)?;
    let mut places = Vec::new();
    for (k, v) in &req.query {
        let path = match k.as_str() {
            "path" => v.clone(),
            "ref" => What::Ref(v.clone()).path(&st)?,
            _ => continue,
        };
        places.push(roots.place(&path)?);
    }
    download::many(places)
}

/// `f` on each: `{done, left: [{ref, name, why}]}`.
fn each(l: Vec<What>, mut f: impl FnMut(&What) -> Result<Value>) -> Value {
    let (mut done, mut left) = (Vec::new(), Vec::new());
    for w in l {
        match f(&w) {
            Ok(v) => done.push(v),
            Err(e) => left.push(
                json!({"ref": w.said(), "name": name_of(Path::new(w.said())), "why": e.message}),
            ),
        }
    }
    json!({"done": done, "left": left})
}

fn answer(api: &Arc<Api>, route: &str, req: &Request) -> Result<Value> {
    let st = api.store()?;
    let roots = roots(api, &st)?;
    if let Some(what) = route.strip_prefix("GET /api/files/") {
        return match what {
            "places" => Ok(json!({
                "places": roots.all.iter().map(|r| json!({"path": r.path, "name": r.name, "kind": r.kind, "here": r.real.is_some()})).collect::<Vec<_>>(),
                "away": roots.away, "days": trash::DAYS,
            })),
            "in" => {
                let path = match req.q_given("folder") {
                    Some(id) => list::path_of(&st, &format!("folder:{id}"))?
                        .ok_or_else(|| {
                            PyError::new("KeyError", "That folder isn't there any more.")
                        })?
                        .to_string_lossy()
                        .into_owned(),
                    // (no folder named: My files, which is always the first)
                    None => match (req.q_given("path"), roots.all.first()) {
                        (None, Some(mine)) => mine.path.to_string_lossy().into_owned(),
                        (path, _) => path.unwrap_or_default().to_string(),
                    },
                };
                let from = usize::try_from(req.int_query("from", 0)?).unwrap_or(0);
                list::folder(
                    &st,
                    &roots,
                    &roots.folder(&path)?,
                    list::Sort::parse(req.q("sort").unwrap_or("")),
                    from,
                )
            }
            "one" => {
                let path = match req.q_given("ref") {
                    // (an assistant says either as its ref)
                    Some(p) if Path::new(p).is_absolute() => p.to_string(),
                    Some(r) => What::Ref(r.into()).path(&st)?,
                    None => req.q("path").unwrap_or_default().to_string(),
                };
                list::one(&st, &roots.place(&path)?)
            }
            "folders" => Ok(json!({"folders": list::every(&roots)})),
            "shared" => {
                let of = match (req.q_given("ref"), req.q_given("path")) {
                    (Some(r), _) => Some(What::Ref(r.into()).lasting(&st, &roots)?),
                    (None, Some(p)) => Some(What::Path(p.into()).lasting(&st, &roots)?),
                    _ => None,
                };
                links::all(&st, &roots, of.as_deref())
            }
            "starred" => Ok(json!({"items": list::starred(&st, &roots)?})),
            _ => Ok(json!({"items": trash::list(&st)?, "days": trash::DAYS})),
        };
    }
    let b = match serde_json::from_slice(if req.body.is_empty() {
        b"{}"
    } else {
        &req.body
    }) {
        Ok(Value::Object(b)) => b,
        _ => return Err(err("the body is a JSON object")),
    };
    let out = match route {
        "POST /api/files/folder" => {
            json!({"path": change::new_folder(&roots, text(&b, "in")?, text(&b, "name")?)?})
        }
        "POST /api/files/rename" => {
            let l = if let Some(r) = b.get("ref").and_then(Value::as_str) {
                What::Ref(r.into())
            } else {
                What::Path(text(&b, "path")?.into())
            };
            let to = change::rename(&st, &roots, &l.path(&st)?, text(&b, "name")?)?;
            json!({"path": to, "name": name_of(&to)})
        }
        "POST /api/files/move" => {
            let to = roots.folder(text(&b, "to")?)?;
            each(asked(&b)?, |w| {
                let was = w.path(&st)?;
                let now = change::move_to(&st, &roots, &was, &to)?;
                Ok(json!({"from": was, "path": now}))
            })
        }
        "POST /api/files/star" => {
            let on = b.get("on").and_then(Value::as_bool).unwrap_or(true);
            each(asked(&b)?, |w| {
                let r = w.lasting(&st, &roots)?;
                star::set(&st, &r, on)?;
                Ok(json!(r))
            })
        }
        "POST /api/files/trash" => {
            let mut entries = Vec::new();
            let mut v = each(asked(&b)?, |w| {
                let id = trash::put(&st, &roots, &w.path(&st)?)?;
                entries.push(id);
                Ok(json!(w.said()))
            });
            v["entries"] = json!(entries);
            v
        }
        "POST /api/files/restore" => {
            let ids = in_trash(&st, &b)?;
            each(ids, |w| {
                Ok(json!({"id": w.said(), "path": trash::restore(&st, w.said())?}))
            })
        }
        "POST /api/files/empty" => {
            if b.get("confirm") != Some(&json!(true)) {
                return Err(err("send confirm: true (this deletes the files for good)"));
            }
            let ids = if b.contains_key("refs") || b.contains_key("entries") {
                in_trash(&st, &b)?
            } else {
                trash::list(&st)?
                    .iter()
                    .filter_map(|e| e["id"].as_str().map(|i| What::Ref(i.into())))
                    .collect()
            };
            each(ids, |w| {
                trash::delete(&st, w.said()).map(|()| json!(w.said()))
            })
        }
        "POST /api/files/share" => {
            let w = match b.get("ref").and_then(Value::as_str) {
                Some(r) => What::Ref(r.into()),
                None => What::Path(text(&b, "path")?.into()),
            };
            let place = roots.place(&w.path(&st)?)?;
            let days = match b.get("days") {
                None | Some(Value::Null) => 7,
                Some(v) => v.as_i64().ok_or_else(|| err("days is a whole number"))?,
            };
            let password = b.get("password").and_then(Value::as_str).unwrap_or("");
            let which = w.lasting(&st, &roots)?;
            let id = links::make(&st, &which, &name_of(&place.path), days, password)?;
            let mut v = links::all(&st, &roots, Some(&which))?;
            v["made"] = v["links"]
                .as_array()
                .and_then(|l| l.iter().find(|x| x["id"] == id.as_str()))
                .cloned()
                .unwrap_or_default();
            v
        }
        "DELETE /api/files/share/{link}" => {
            links::stop(&st, req.param("link"))?;
            json!({"ok": true})
        }
        "POST /api/files/versions/{version}/restore" => {
            json!({"path": versions::restore(&st, &roots, req.param("version"))?})
        }
        _ => {
            versions::delete(&st, req.param("version"))?;
            json!({"ok": true})
        }
    };
    tell(api);
    Ok(out)
}

/// The trash's entries asked for: `entries` by their own ids, `refs` by the files in them, `paths` by where they were.
fn in_trash(st: &Store, b: &Map<String, Value>) -> Result<Vec<What>> {
    let mut ids = words(b, "entries")?;
    for r in words(b, "refs")? {
        if let Some(id) = trash::entry_of(st, &r)?
            && !ids.contains(&id)
        {
            ids.push(id);
        }
    }
    // (where it was, for who only knows that: the last one put in from there)
    let was = words(b, "paths")?;
    if !was.is_empty() {
        let all = trash::list(st)?;
        for p in was {
            if let Some(id) = all
                .iter()
                .find(|e| e["was"] == p.as_str())
                .and_then(|e| e["id"].as_str())
                && !ids.iter().any(|i| i == id)
            {
                ids.push(id.into());
            }
        }
    }
    Ok(ids.into_iter().map(What::Ref).collect())
}
