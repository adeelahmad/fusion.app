//! `/api/datasets…` and `/api/ontology…` (research/fusion-plan-2026-12-02.md §10), behind the API's guard as every
//! route is: listed in rust/app's rust-anything.json and answered by [`route`], which the app adds with
//! `fusion_reads::api::add_handler`. Errors are the API's: ValueError 400, PermissionError 403 (a frozen version),
//! LookupError 404; a name taken, rows still waiting, a draft already there: 409. GET routes never make the
//! extension's tables: without them the lists are empty and a dataset isn't found.
//!
//! - `GET /api/datasets` (each with its newest version), `POST /api/datasets` (`{slug, title, description, task,
//!   license}`), `GET|PATCH|DELETE /api/datasets/{id}` (`id`: the number or the slug).
//! - `GET /api/datasets/{id}/versions`, `POST` (`{from?, note?}`: a new draft from the newest or a frozen version),
//!   `GET …/versions/{v}` (counts, recipe, digest, exports), `GET …/versions/{v}/rows` (`state`, `split`, `after` a
//!   seq, `limit`), `POST …/versions/{v}/freeze` (`{drop_waiting}`), `POST …/versions/{v}/export` (`{format}`),
//!   `GET …/versions/{v}/exports`, `GET …/versions/{v}/exports/{format}/{file}` (the file).
//! - The Datasets page's viewer ([`crate::edit`]): `…/versions/{v}/rows` also takes `kind`, `q` (words in the
//!   input or output) and `made` (flow, build, hand, import) and gives `total` (rows matching); `GET
//!   …/versions/{v}/stats`; `GET …/versions/{v}/jsonl` (the rows matching, any version, as a file); `POST
//!   /api/datasets/{id}/rows` (`{rows: [{kind, input, output, data?, split?}], made?: hand|import|build:<mode>,
//!   model?, state?: kept|review}`, into the draft); `PATCH /api/datasets/{id}/rows/{row}` (`{kind?, input?,
//!   output?, data?}`: the draft's row edited); `POST /api/datasets/{id}/split` (`{rows, split}`).
//! - `GET /api/datasets/{id}/review` (the draft's rows waiting, by resource, each resource's review item waiting in a
//!   run), `POST /api/datasets/{id}/review` (`{decisions: [{row, keep, note}], rest: {resource | recording, keep}}`;
//!   a resource whose rows are all decided has its run's review item approved), `GET /api/datasets/{id}/decisions`.
//! - `GET /api/resources/{id}/datasets` (`x<id>` or `m<id>`, `limit` rows per dataset): the datasets that use it,
//!   through its derivatives, parts and the files made from it ([`crate::uses`]).
//! - `GET|POST /api/ontology/{kind}` (`classes`, `relations`, `topics`), `PATCH|DELETE /api/ontology/{kind}/{oid}`.

use std::path::Path;
use std::sync::Arc;

use fusion_config::{PyError, Result};
use fusion_flow::{HookEvent, ItemFilter, ItemState, RunId};
use fusion_reads::api::{Api, Reply, Request};
use pycompat::Py;
use serde_json::{Map, Value, json};

use crate::edit::{self, Filter};
use crate::export;
use crate::people;
use crate::schema;
use crate::sql::{f, get_i, i, in_txn, now, objs, t};
use crate::store::{self, Dataset, Decision, Freeze, Version, lookup_error, value_error};

pub const ROUTES: [&str; 28] = [
    "GET /api/datasets",
    "POST /api/datasets",
    "GET /api/datasets/{id}",
    "PATCH /api/datasets/{id}",
    "DELETE /api/datasets/{id}",
    "GET /api/datasets/{id}/versions",
    "POST /api/datasets/{id}/versions",
    "GET /api/datasets/{id}/versions/{v}",
    "GET /api/datasets/{id}/versions/{v}/rows",
    "GET /api/datasets/{id}/versions/{v}/stats",
    "GET /api/datasets/{id}/versions/{v}/jsonl",
    "POST /api/datasets/{id}/rows",
    "PATCH /api/datasets/{id}/rows/{row}",
    "POST /api/datasets/{id}/split",
    "GET /api/datasets/{id}/names",
    "POST /api/datasets/{id}/names",
    "POST /api/datasets/{id}/versions/{v}/freeze",
    "POST /api/datasets/{id}/versions/{v}/export",
    "GET /api/datasets/{id}/versions/{v}/exports",
    "GET /api/datasets/{id}/versions/{v}/exports/{format}/{file}",
    "GET /api/datasets/{id}/review",
    "POST /api/datasets/{id}/review",
    "GET /api/datasets/{id}/decisions",
    "GET /api/resources/{id}/datasets",
    "GET /api/ontology/{kind}",
    "POST /api/ontology/{kind}",
    "PATCH /api/ontology/{kind}/{oid}",
    "DELETE /api/ontology/{kind}/{oid}",
];

/// A route of these, answered; None for any other (`fusion_reads::api::Extra`).
pub fn route(api: &Arc<Api>, route: &str, req: &Request) -> Option<Result<Reply>> {
    if !ROUTES.contains(&route) {
        return None;
    }
    Some(match answer(api, route, req) {
        Err(e) if e.kind == "FileExistsError" => Ok(fusion_reads::api::fail(&e.message, 409)),
        other => other,
    })
}

fn ok(v: Value) -> Reply {
    Reply::ok(fusion_resources::model::py_of_json(&v))
}

fn with_status(status: u16, v: Value) -> Reply {
    Reply::Json {
        status,
        body: fusion_resources::model::py_of_json(&v),
    }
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

fn limit(req: &Request, default: i64, most: i64) -> Result<usize> {
    Ok(req.int_query("limit", default)?.clamp(1, most) as usize)
}

fn filter_of(req: &Request) -> Result<Filter> {
    let given = |k: &str| req.q_given(k).map(str::to_string);
    Filter {
        state: given("state"),
        split: given("split"),
        kind: given("kind"),
        q: given("q"),
        made: given("made"),
    }
    .checked()
}

fn text<'a>(b: &'a Map<String, Value>, k: &str) -> Result<Option<&'a str>> {
    match b.get(k) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.as_str())),
        Some(_) => Err(value_error(format!("{k}: text"))),
    }
}

/// The dataset an address names, or 404.
fn dataset(api: &Api, req: &Request) -> Result<Dataset> {
    let st = api.store()?;
    let which = req.param("id");
    store::find(&st, which)?.ok_or_else(|| lookup_error(format!("no dataset '{which}'")))
}

fn version_of(api: &Api, d: &Dataset, req: &Request) -> Result<Version> {
    let n = req
        .param("v")
        .trim()
        .trim_start_matches('v')
        .parse::<i64>()
        .map_err(|_| value_error("a version is its number (1, 2, ...)"))?;
    store::version(&*api.store()?, d.id, n)?
        .ok_or_else(|| lookup_error(format!("'{}' has no version {n}", d.slug)))
}

/// The dataset's draft, if it has one.
fn draft_of(api: &Api, d: &Dataset) -> Result<Option<Version>> {
    Ok(store::versions(&*api.store()?, d.id)?
        .into_iter()
        .find(|v| !v.frozen()))
}

fn publish(api: &Api, d: &Dataset, what: &str, extra: Value) {
    let mut ev = json!({"type": "dataset", "dataset": d.slug, "what": what});
    if let (Some(o), Value::Object(x)) = (ev.as_object_mut(), extra) {
        o.extend(x);
    }
    api.publish(&fusion_resources::model::py_of_json(&ev));
}

fn one(api: &Api, d: &Dataset) -> Result<Value> {
    let st = api.store()?;
    let versions = store::versions(&st, d.id)?;
    let mut vs = Vec::new();
    for v in &versions {
        let counts = store::counts(&st, v.id)?;
        vs.push(store::version_json(v, Some(counts)));
    }
    let mut out = store::dataset_json(&d.row);
    if let Some(o) = out.as_object_mut() {
        o.insert("versions".into(), json!(vs));
        o.insert(
            "draft".into(),
            json!(versions.iter().find(|v| !v.frozen()).map(|v| v.version)),
        );
        o.insert(
            "exporters".into(),
            json!(
                export::exporters()
                    .iter()
                    .map(|e| json!({"format": e.format(), "title": e.title()}))
                    .collect::<Vec<_>>()
            ),
        );
    }
    Ok(out)
}

/// The waiting review items in the runner's active runs, by resource: resource -> (run, item).
fn review_items(resources: &[i64]) -> Vec<(i64, String, i64)> {
    let Some(runner) = fusion_flow::runner() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for run in runner.runs(200).unwrap_or_default() {
        if !matches!(run.state.as_str(), "running" | "paused") {
            continue;
        }
        let id = RunId(run.id.clone());
        let def = runner.run_definition(&id).unwrap_or(Value::Null);
        let nodes: Vec<String> = def["nodes"]
            .as_array()
            .map(|ns| {
                ns.iter()
                    .filter(|n| n["step"] == json!("data.review"))
                    .filter_map(|n| n["id"].as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        for node in nodes {
            let f = ItemFilter {
                node: Some(node),
                states: vec![ItemState::Waiting],
                ids: Vec::new(),
                resource: None,
            };
            let mut after = None;
            loop {
                let items = runner.items(&id, &f, after, 500).unwrap_or_default();
                for it in &items {
                    if resources.contains(&it.resource) {
                        out.push((it.resource, it.run.clone(), it.id));
                    }
                }
                if items.len() < 500 {
                    break;
                }
                after = items.last().map(|x| x.id);
            }
        }
    }
    out
}

/// A recording's id and name for a resource, when it's a recording's link.
fn recording_of(api: &Api, resource: i64) -> Result<(Option<i64>, Option<String>)> {
    let st = api.store()?;
    if !fusion_resources::schema::here(&st)?.present() {
        return Ok((None, None));
    }
    let row = st.with(|db| {
        crate::sql::obj(
            db,
            "SELECT r.media_id, COALESCE(m.name, r.name) AS name FROM resources r LEFT JOIN media m ON m.id = r.media_id \
             WHERE r.id = ?",
            &[i(resource)],
        )
    })?;
    Ok(match row {
        Some(r) => (
            get_i(&r, "media_id"),
            r.get("name").and_then(Value::as_str).map(str::to_string),
        ),
        None => (None, None),
    })
}

fn review_queue(api: &Api, d: &Dataset, req: &Request) -> Result<Value> {
    let Some(v) = draft_of(api, d)? else {
        return Ok(json!({"version": null, "groups": [], "rows": [], "next": null, "waiting": 0}));
    };
    let st = api.store()?;
    let by_resource = store::waiting_by_resource(&st, v.id)?;
    let ids: Vec<i64> = by_resource.iter().map(|(r, _)| *r).collect();
    let gates = review_items(&ids);
    let mut groups = Vec::new();
    for (r, n) in &by_resource {
        let (media, name) = recording_of(api, *r)?;
        let gate: Vec<Value> = gates
            .iter()
            .filter(|(res, _, _)| res == r)
            .map(|(_, run, item)| json!({"run": run, "item": item}))
            .collect();
        groups.push(json!({
            "resource": r, "recording": media.map(|m| format!("m{m}")), "media": media, "name": name,
            "waiting": n, "gate": gate.first().cloned(),
        }));
    }
    let after = req.int_query("after", 0)?;
    let most = limit(req, 50, 500)?;
    let rows = store::waiting(&st, v.id, after, most)?;
    let next = (rows.len() == most)
        .then(|| rows.last().and_then(|r| r["seq"].as_i64()))
        .flatten();
    let waiting: i64 = by_resource.iter().map(|(_, n)| n).sum();
    Ok(
        json!({"version": v.version, "groups": groups, "rows": rows, "next": next, "waiting": waiting,
              "counts": store::counts(&st, v.id)?}),
    )
}

fn resource_of_ref(api: &Api, v: &Value) -> Result<i64> {
    let st = api.store()?;
    match v {
        Value::Number(n) => n
            .as_i64()
            .ok_or_else(|| value_error("resource: a whole number")),
        Value::String(s) => match fusion_resources::model::Ref::parse(s)? {
            fusion_resources::model::Ref::Resource(x) => Ok(x),
            fusion_resources::model::Ref::Media(m) => {
                let found = if fusion_resources::schema::here(&st)?.present() {
                    fusion_reads::db::one(
                        &st,
                        "SELECT id FROM resources WHERE media_id = ?",
                        &[i(m)],
                    )?
                    .and_then(|r| fusion_reads::db::i(fusion_reads::db::at(&r, "id")))
                } else {
                    None
                };
                found.ok_or_else(|| lookup_error(format!("no rows from m{m} wait here")))
            }
        },
        _ => Err(value_error("a resource: its id, or a reference (m12, x34)")),
    }
}

fn review(api: &Api, d: &Dataset, req: &Request) -> Result<Reply> {
    let b = body(req)?;
    let v = match b.get("version") {
        None | Some(Value::Null) => {
            draft_of(api, d)?.ok_or_else(|| lookup_error(format!("'{}' has no draft", d.slug)))?
        }
        Some(n) => {
            let n = n
                .as_i64()
                .ok_or_else(|| value_error("version: its number"))?;
            store::version(&*api.store()?, d.id, n)?
                .ok_or_else(|| lookup_error(format!("no version {n}")))?
        }
    };
    let mut decisions = Vec::new();
    if let Some(list) = b.get("decisions") {
        let list = list
            .as_array()
            .ok_or_else(|| value_error("decisions: a list of {row, keep, note}"))?;
        for x in list {
            let row = match &x["row"] {
                Value::Number(n) => n.to_string(),
                Value::String(s) if !s.trim().is_empty() => s.trim().to_string(),
                _ => {
                    return Err(value_error(
                        "each decision names its row (its id or digest)",
                    ));
                }
            };
            let keep = x["keep"]
                .as_bool()
                .ok_or_else(|| value_error("each decision says keep: true or false"))?;
            decisions.push(Decision {
                row,
                keep,
                note: x["note"].as_str().map(str::to_string),
            });
        }
    }
    let rest = match b.get("rest") {
        None | Some(Value::Null) => None,
        Some(r) => {
            let res = r
                .get("resource")
                .or_else(|| r.get("recording"))
                .ok_or_else(|| value_error("rest: {resource or recording, keep}"))?;
            let keep = r["keep"]
                .as_bool()
                .ok_or_else(|| value_error("rest: keep true or false"))?;
            Some((resource_of_ref(api, res)?, keep))
        }
    };
    if decisions.is_empty() && rest.is_none() {
        return Err(value_error("nothing to decide: give decisions, or rest"));
    }
    let done = store::decide(&*api.store()?, &v, &decisions, rest, "owner")?;
    // a resource whose rows are all decided: its run's review item goes on
    let mut approved = Vec::new();
    if let Some(runner) = fusion_flow::runner() {
        for (_, _, item) in review_items(&done.resources) {
            if runner.approve(item, true).is_ok() {
                approved.push(item);
            }
        }
    }
    publish(
        api,
        d,
        "review",
        json!({"version": v.version, "changed": done.changed}),
    );
    let st = api.store()?;
    Ok(ok(
        json!({"changed": done.changed, "decided_resources": done.resources, "approved": approved,
                 "counts": store::counts(&st, v.id)?}),
    ))
}

fn freeze(api: &Api, d: &Dataset, v: &Version, req: &Request) -> Result<Reply> {
    let b = body(req)?;
    let drop = b
        .get("drop_waiting")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    match store::freeze(&*api.store()?, v, drop)? {
        Freeze::Waiting(n) => Ok(with_status(
            409,
            json!({"error": format!("{n} rows still wait for review: keep or drop them first, or freeze with \
                                     drop_waiting to leave them out"), "waiting": n}),
        )),
        Freeze::Frozen {
            digest,
            counts,
            already,
        } => {
            if !already {
                if let Some(r) = fusion_flow::runner() {
                    r.hook(HookEvent::Capability {
                        needs: Some(crate::frozen_need(&d.slug, v.version)),
                    });
                }
                publish(
                    api,
                    d,
                    "frozen",
                    json!({"version": v.version, "digest": digest}),
                );
            }
            Ok(ok(
                json!({"version": v.version, "digest": digest, "counts": counts, "already": already}),
            ))
        }
    }
}

fn file_reply(
    home: &Path,
    d: &Dataset,
    v: &Version,
    format: &str,
    file: &str,
    api: &Api,
) -> Result<Reply> {
    let st = api.store()?;
    let Some(e) = export::existing(&st, home, d, v, format)? else {
        return Err(lookup_error(format!(
            "version {} has no {format} export whose files are as they were written: export it again",
            v.version
        )));
    };
    let Some(fi) = e.files.iter().find(|x| x.name == file || x.split == file) else {
        return Err(lookup_error(format!("the export has no file {file}")));
    };
    let mime = if fi.name.ends_with(".jsonl") {
        "application/x-ndjson; charset=utf-8"
    } else {
        "application/octet-stream"
    };
    Ok(Reply::File {
        path: e.dir.join(&fi.name),
        headers: vec![
            ("Content-Type".into(), mime.into()),
            (
                "Content-Disposition".into(),
                format!(
                    "attachment; filename=\"{}-v{}-{}\"",
                    d.slug, v.version, fi.name
                ),
            ),
        ],
    })
}

fn datasets(api: &Arc<Api>, route: &str, req: &Request) -> Result<Reply> {
    let home = fusion_reads::api::home(api);
    match route {
        "GET /api/datasets" => {
            let st = api.store()?;
            Ok(ok(
                json!({"datasets": store::list(&st)?, "builtin": store::BUILT_IN.iter()
                .map(|b| json!({"slug": b.0, "title": b.1, "description": b.2, "task": b.3})).collect::<Vec<_>>()}),
            ))
        }
        "POST /api/datasets" => {
            let b = body(req)?;
            let slug = text(&b, "slug")?
                .ok_or_else(|| value_error("slug: the dataset's name in addresses"))?;
            let d = store::create(
                &*api.store()?,
                slug.trim(),
                text(&b, "title")?.unwrap_or(""),
                text(&b, "description")?,
                text(&b, "task")?,
                text(&b, "license")?,
            )?;
            publish(api, &d, "made", json!({}));
            Ok(ok(json!({"dataset": one(api, &d)?})))
        }
        "GET /api/datasets/{id}" => {
            let d = dataset(api, req)?;
            Ok(ok(json!({"dataset": one(api, &d)?})))
        }
        "PATCH /api/datasets/{id}" => {
            let d = dataset(api, req)?;
            store::update(&*api.store()?, d.id, &body(req)?)?;
            let d = dataset(api, req)?;
            publish(api, &d, "changed", json!({}));
            Ok(ok(json!({"dataset": one(api, &d)?})))
        }
        "DELETE /api/datasets/{id}" => {
            let d = dataset(api, req)?;
            store::delete(&*api.store()?, d.id)?;
            publish(api, &d, "deleted", json!({}));
            let kept = home.join("datasets").join(&d.slug);
            Ok(ok(
                json!({"ok": true, "exports_kept": kept.exists().then(|| kept.to_string_lossy().into_owned())}),
            ))
        }
        "GET /api/datasets/{id}/versions" => {
            let d = dataset(api, req)?;
            let st = api.store()?;
            let mut out = Vec::new();
            for v in store::versions(&st, d.id)? {
                let c = store::counts(&st, v.id)?;
                out.push(store::version_json(&v, Some(c)));
            }
            Ok(ok(json!({"versions": out})))
        }
        "POST /api/datasets/{id}/versions" => {
            let d = dataset(api, req)?;
            let b = body(req)?;
            let from = match b.get("from") {
                None | Some(Value::Null) => None,
                Some(v) => Some(
                    v.as_i64()
                        .ok_or_else(|| value_error("from: a version's number"))?,
                ),
            };
            let v = store::new_version(&*api.store()?, d.id, from, text(&b, "note")?)?;
            publish(api, &d, "version", json!({"version": v.version}));
            let c = store::counts(&*api.store()?, v.id)?;
            Ok(ok(json!({"version": store::version_json(&v, Some(c))})))
        }
        "GET /api/datasets/{id}/versions/{v}" => {
            let d = dataset(api, req)?;
            let v = version_of(api, &d, req)?;
            let st = api.store()?;
            let mut out = store::version_json(&v, Some(store::counts(&st, v.id)?));
            if let Some(o) = out.as_object_mut() {
                o.insert("exports".into(), json!(export::list(&st, v.id)?));
                o.insert(
                    "dataset".into(),
                    json!({"id": d.id, "slug": d.slug, "title": d.title}),
                );
                if v.frozen() {
                    o.insert(
                        "checked".into(),
                        json!(
                            store::digest_now(&st, v.id)? == v.digest.clone().unwrap_or_default()
                        ),
                    );
                }
            }
            Ok(ok(json!({"version": out})))
        }
        "GET /api/datasets/{id}/versions/{v}/rows" => {
            let d = dataset(api, req)?;
            let v = version_of(api, &d, req)?;
            let filter = filter_of(req)?;
            let most = limit(req, 50, 500)?;
            let st = api.store()?;
            let rows = edit::find(&st, v.id, &filter, req.int_query("after", 0)?, most)?;
            let next = (rows.len() == most)
                .then(|| rows.last().and_then(|r| r["seq"].as_i64()))
                .flatten();
            let total = edit::count(&st, v.id, &filter)?;
            Ok(ok(json!({"rows": rows, "next": next, "total": total})))
        }
        "GET /api/datasets/{id}/versions/{v}/stats" => {
            let d = dataset(api, req)?;
            let v = version_of(api, &d, req)?;
            Ok(ok(json!({"stats": edit::stats(&*api.store()?, v.id)?})))
        }
        "GET /api/datasets/{id}/versions/{v}/jsonl" => {
            let d = dataset(api, req)?;
            let v = version_of(api, &d, req)?;
            let text = edit::jsonl(&*api.store()?, v.id, &filter_of(req)?)?;
            let name = format!(
                "{}-v{}{}.jsonl",
                d.slug,
                v.version,
                if v.frozen() { "" } else { "-draft" }
            );
            Ok(Reply::Raw {
                status: 200,
                headers: vec![
                    (
                        "Content-Type".into(),
                        "application/x-ndjson; charset=utf-8".into(),
                    ),
                    (
                        "Content-Disposition".into(),
                        format!("attachment; filename=\"{name}\""),
                    ),
                ],
                body: text.into_bytes(),
            })
        }
        "POST /api/datasets/{id}/rows" => {
            let d = dataset(api, req)?;
            let b = body(req)?;
            let list = b
                .get("rows")
                .and_then(Value::as_array)
                .ok_or_else(|| value_error("rows: a list of {kind, input, output}"))?;
            if list.len() > 5000 {
                return Err(value_error("rows: at most 5000 at once"));
            }
            let mut rows = Vec::new();
            for (n, r) in list.iter().enumerate() {
                rows.push(
                    edit::row_from(r).map_err(|e| value_error(format!("row {}: {e}", n + 1)))?,
                );
            }
            let made = text(&b, "made")?.unwrap_or("hand");
            if !(made == "hand"
                || made == "import"
                || made.strip_prefix("build:").is_some_and(|m| {
                    !m.is_empty()
                        && m.len() <= 40
                        && m.chars().all(|c| c.is_ascii_lowercase() || c == '_')
                }))
            {
                return Err(value_error("made: hand, import or build:<mode>"));
            }
            let state = text(&b, "state")?.unwrap_or(store::KEPT);
            let staged = edit::add(&*api.store()?, &d, rows, made, text(&b, "model")?, state)?;
            publish(api, &d, "rows", json!({"version": staged.version}));
            Ok(ok(json!({
                "version": staged.version, "added": staged.added,
                "already": staged.members.len().saturating_sub(staged.added),
            })))
        }
        "PATCH /api/datasets/{id}/rows/{row}" => {
            let d = dataset(api, req)?;
            let Some(v) = draft_of(api, &d)? else {
                return Err(PyError::new(
                    "PermissionError",
                    "every version is frozen: start a new version to change rows",
                ));
            };
            let b = body(req)?;
            let st = api.store()?;
            let which = req.param("row");
            let now = edit::one(&st, v.id, which)?;
            let mut merged = Map::new();
            for k in ["kind", "input", "output", "data"] {
                merged.insert(
                    k.into(),
                    b.get(k).cloned().unwrap_or_else(|| now[k].clone()),
                );
            }
            let (row, _) = edit::row_from(&Value::Object(merged)).map_err(value_error)?;
            // an app's change over MCP (ADR-127) waits for the owner's review
            let app = text(&b, "app")?.map(str::trim).filter(|a| !a.is_empty());
            if app.is_some_and(|a| a.chars().count() > 80) {
                return Err(value_error("app: the app's name, at most 80 characters"));
            }
            let row = edit::edit(&st, &v, which, row, app)?;
            publish(api, &d, "edited", json!({"version": v.version}));
            Ok(ok(json!({"row": row})))
        }
        "POST /api/datasets/{id}/split" => {
            let d = dataset(api, req)?;
            let Some(v) = draft_of(api, &d)? else {
                return Err(PyError::new(
                    "PermissionError",
                    "every version is frozen: start a new version to move rows",
                ));
            };
            let b = body(req)?;
            let rows: Vec<String> = b
                .get("rows")
                .and_then(Value::as_array)
                .ok_or_else(|| value_error("rows: the rows' ids or digests"))?
                .iter()
                .map(|x| match x {
                    Value::String(s) => s.clone(),
                    other => other.to_string(),
                })
                .collect();
            let split = text(&b, "split")?
                .ok_or_else(|| value_error("split: train, validation or test"))?;
            let moved = edit::move_split(&*api.store()?, &v, &rows, split)?;
            publish(api, &d, "split", json!({"version": v.version}));
            Ok(ok(json!({"moved": moved})))
        }
        "GET /api/datasets/{id}/names" => {
            let d = dataset(api, req)?;
            let found = match draft_of(api, &d)? {
                Some(v) => people::look(&*api.store()?, &v)?,
                None => Vec::new(),
            };
            Ok(ok(json!({"names": found})))
        }
        "POST /api/datasets/{id}/names" => {
            let d = dataset(api, req)?;
            let Some(v) = draft_of(api, &d)? else {
                return Err(PyError::new(
                    "PermissionError",
                    "every version is frozen: start a new version to change names",
                ));
            };
            let b = body(req)?;
            let (written, name) = (
                text(&b, "written")?.unwrap_or_default(),
                text(&b, "name")?.unwrap_or_default(),
            );
            let (changed, same) = people::set(&*api.store()?, &v, written, name)?;
            publish(api, &d, "edited", json!({"version": v.version}));
            Ok(ok(json!({"changed": changed, "same": same})))
        }
        "POST /api/datasets/{id}/versions/{v}/freeze" => {
            let d = dataset(api, req)?;
            let v = version_of(api, &d, req)?;
            freeze(api, &d, &v, req)
        }
        "POST /api/datasets/{id}/versions/{v}/export" => {
            let d = dataset(api, req)?;
            let v = version_of(api, &d, req)?;
            let b = body(req)?;
            let format = text(&b, "format")?.unwrap_or("jsonl");
            // (files moved to the default store to keep local storage within its limit come back first)
            fusion_reads::budget::ensure_api(api, &export::dir_for(&home, &d.slug, v.version))?;
            let e = export::export(&*api.store()?, &home, &d, &v, format)?;
            if !e.already {
                publish(
                    api,
                    &d,
                    "exported",
                    json!({"version": v.version, "format": format}),
                );
            }
            Ok(ok(json!({"export": e.to_json()})))
        }
        "GET /api/datasets/{id}/versions/{v}/exports" => {
            let d = dataset(api, req)?;
            let v = version_of(api, &d, req)?;
            Ok(ok(json!({"exports": export::list(&*api.store()?, v.id)?})))
        }
        "GET /api/datasets/{id}/versions/{v}/exports/{format}/{file}" => {
            let d = dataset(api, req)?;
            let v = version_of(api, &d, req)?;
            fusion_reads::budget::ensure_api(api, &export::dir_for(&home, &d.slug, v.version))?;
            file_reply(&home, &d, &v, req.param("format"), req.param("file"), api)
        }
        "GET /api/datasets/{id}/review" => {
            let d = dataset(api, req)?;
            Ok(ok(review_queue(api, &d, req)?))
        }
        "POST /api/datasets/{id}/review" => {
            let d = dataset(api, req)?;
            review(api, &d, req)
        }
        "GET /api/datasets/{id}/decisions" => {
            let d = dataset(api, req)?;
            let most = limit(req, 100, 1000)?;
            Ok(ok(
                json!({"decisions": store::decisions(&*api.store()?, d.id, req.int_query("before", 0)?, most)?}),
            ))
        }
        "GET /api/resources/{id}/datasets" => {
            let target = fusion_resources::model::Ref::parse(req.param("id"))?;
            let most = limit(req, 50, 500)?;
            Ok(ok(crate::uses::uses(&*api.store()?, target, most)?))
        }
        _ => Err(lookup_error(format!("no route {route}"))),
    }
}

// ------------------------------------------------------------------------------------------------ the ontology

/// The ontology's kinds: their table and the fields the API takes besides name, definition and state.
fn onto_table(kind: &str) -> Result<(&'static str, &'static [&'static str])> {
    match kind {
        "classes" => Ok(("onto_classes", &["graph_types"])),
        "relations" => Ok(("onto_relations", &["link_types"])),
        "topics" => Ok(("onto_topics", &["keywords", "area"])),
        other => Err(lookup_error(format!(
            "the ontology has classes, relations and topics, not {other:?}"
        ))),
    }
}

/// A field as stored: lists and objects as JSON text.
fn stored(v: &Value) -> Py {
    match v {
        Value::Null => Py::None,
        Value::String(s) => t(s.trim()),
        other => t(&other.to_string()),
    }
}

fn ontology(api: &Arc<Api>, route: &str, req: &Request) -> Result<Reply> {
    let (table, extra) = onto_table(req.param("kind"))?;
    let st = api.store()?;
    match route {
        "GET /api/ontology/{kind}" => {
            if !schema::here(&st)?.ontology() {
                return Ok(ok(json!({"items": []})));
            }
            let items = st.with(|db| {
                objs(
                    db,
                    &format!("SELECT * FROM {table} ORDER BY name COLLATE NOCASE"),
                    &[],
                )
            })?;
            let items: Vec<Value> = items
                .into_iter()
                .map(|mut o| {
                    for k in ["keywords", "graph_types", "link_types"] {
                        if let Some(Value::String(s)) = o.get(k)
                            && let Ok(v) = serde_json::from_str::<Value>(s)
                        {
                            o.insert(k.into(), v);
                        }
                    }
                    Value::Object(o)
                })
                .collect();
            Ok(ok(json!({"items": items})))
        }
        "POST /api/ontology/{kind}" => {
            let b = body(req)?;
            let name = text(&b, "name")?
                .map(str::trim)
                .filter(|n| !n.is_empty())
                .ok_or_else(|| value_error("name: what it's called"))?;
            let state = text(&b, "state")?.unwrap_or("accepted");
            if !["proposed", "accepted", "rejected"].contains(&state) {
                return Err(value_error("state: proposed, accepted or rejected"));
            }
            schema::ensure(&st)?;
            let id = in_txn(&st, |db| {
                let mut cols = vec!["name", "definition", "state", "by", "created", "updated"];
                let mut args = vec![
                    t(name),
                    text(&b, "definition")?.map_or(Py::None, t),
                    t(state),
                    t("owner"),
                    f(now()),
                    f(now()),
                ];
                for k in extra {
                    if let Some(v) = b.get(*k) {
                        cols.push(k);
                        args.push(stored(v));
                    }
                }
                let marks = vec!["?"; cols.len()].join(", ");
                let done = db.execute(
                    &format!("INSERT INTO {table}({}) VALUES ({marks})", cols.join(", ")),
                    &args,
                );
                match done {
                    Ok(d) => Ok(d.lastrowid),
                    Err(e) if e.message.contains("UNIQUE") => Err(PyError::new(
                        "FileExistsError",
                        format!("there's one called {name:?} already"),
                    )),
                    Err(e) => Err(e),
                }
            })?;
            Ok(ok(json!({"ok": true, "id": id})))
        }
        "PATCH /api/ontology/{kind}/{oid}" => {
            if !schema::here(&st)?.ontology() {
                return Err(lookup_error("the ontology is empty"));
            }
            let oid = req.int_param("oid")?;
            let b = body(req)?;
            let n = in_txn(&st, |db| {
                let mut n = 0;
                for (k, v) in &b {
                    let allowed = ["name", "definition", "state"].contains(&k.as_str())
                        || extra.contains(&k.as_str());
                    if !allowed {
                        return Err(value_error(format!("{k} can't be changed here")));
                    }
                    if k == "state"
                        && !["proposed", "accepted", "rejected"].contains(&v.as_str().unwrap_or(""))
                    {
                        return Err(value_error("state: proposed, accepted or rejected"));
                    }
                    if k == "name" && v.as_str().is_none_or(|s| s.trim().is_empty()) {
                        return Err(value_error("name: what it's called"));
                    }
                    n = db
                        .execute(
                            &format!(
                                "UPDATE {table} SET {k} = ?, by = 'owner', updated = ? WHERE id = ?"
                            ),
                            &[stored(v), f(now()), i(oid)],
                        )?
                        .rowcount;
                }
                Ok(n)
            })?;
            if n == 0 && !b.is_empty() {
                return Err(lookup_error(format!("no {} {oid}", req.param("kind"))));
            }
            Ok(ok(json!({"ok": true})))
        }
        "DELETE /api/ontology/{kind}/{oid}" => {
            if !schema::here(&st)?.ontology() {
                return Err(lookup_error("the ontology is empty"));
            }
            let oid = req.int_param("oid")?;
            let n = in_txn(&st, |db| {
                Ok(db
                    .execute(&format!("DELETE FROM {table} WHERE id = ?"), &[i(oid)])?
                    .rowcount)
            })?;
            if n == 0 {
                return Err(lookup_error(format!("no {} {oid}", req.param("kind"))));
            }
            Ok(ok(json!({"ok": true})))
        }
        _ => Err(lookup_error(format!("no route {route}"))),
    }
}

fn answer(api: &Arc<Api>, route: &str, req: &Request) -> Result<Reply> {
    if route.starts_with("GET /api/ontology") || route.contains(" /api/ontology/") {
        return ontology(api, route, req);
    }
    datasets(api, route, req)
}
