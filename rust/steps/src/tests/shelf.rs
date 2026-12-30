//! Collections that hold anything (ADR-175), on a copy of the fixture's catalogue with invented files: what's in one,
//! its own order, columns, views, rules that pick files, and that one made before is as it was.

use std::sync::Arc;

use fusion_config::Result;
use fusion_reads::api::{Api, Reply, Request};
use fusion_reads::db;
use pycompat::Py;
use serde_json::{Value, json};

use super::finder::with_files;
use super::{dir, fail, fixture};

fn send(api: &Arc<Api>, route: &str, params: &[(&str, &str)], body: &Value) -> (u16, Value) {
    let pairs = |l: &[(&str, &str)]| {
        l.iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect::<Vec<_>>()
    };
    let get = route.starts_with("GET ");
    let (path, query): (Vec<_>, Vec<_>) = params
        .iter()
        .copied()
        .partition(|(k, _)| ["id", "column", "view", "ref"].contains(k));
    let req = Request {
        method: route.split(' ').next().unwrap_or_default().into(),
        params: pairs(&path).into_iter().collect(),
        query: pairs(&query),
        body: if get {
            Vec::new()
        } else {
            body.to_string().into_bytes()
        },
        ..Request::default()
    };
    let reply = match crate::shelf::route(api, route, &req) {
        Some(Ok(r)) => r,
        Some(Err(e)) => fusion_reads::api::failure(&e, ""),
        None => return (404, Value::Null),
    };
    let json = match &reply {
        Reply::Json { body, .. } => pycompat::to_json(body),
        _ => Value::Null,
    };
    (reply.status(), json)
}

fn ok(api: &Arc<Api>, route: &str, params: &[(&str, &str)], body: &Value) -> Result<Value> {
    match send(api, route, params, body) {
        (200, v) => Ok(v),
        (status, v) => Err(fail(format!("{route} {params:?} {body}: {status} {v}"))),
    }
}

const THINGS: &str = "GET /api/collections/{id}/things";
const ACT: &str = "POST /api/collections/{id}/things";
const ORDER: &str = "PUT /api/collections/{id}/order";
const VALUES: &str = "PUT /api/collections/{id}/values";

fn things(api: &Arc<Api>, id: &str, query: &[(&str, &str)]) -> Result<Value> {
    let mut all = vec![("id", id)];
    all.extend(query);
    ok(api, THINGS, &all, &Value::Null)
}

/// The refs, as they come.
fn refs(v: &Value) -> Vec<&str> {
    v["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| r["ref"].as_str())
        .collect()
}

fn make(api: &Arc<Api>, name: &str, rules: Option<&str>) -> Result<String> {
    let st = api.store()?;
    let text = rules.map(|t| Py::Str(t.into()));
    let name = Py::Str(name.into());
    let id = fusion_reads::collect::create(&st, &name, "", &Py::None, text.as_ref(), &[])?;
    Ok(id.to_string())
}

#[test]
fn a_collection_holds_anything_in_your_own_order() -> Result<()> {
    let d = dir("shelf")?;
    let (_, api) = fixture(&d)?;
    with_files(&api)?;
    let id = make(&api, "Lisbon trip", None)?;
    let other = make(&api, "Receipts", None)?;
    let empty = things(&api, &id, &[])?;
    assert_eq!(
        (&empty["count"], &empty["arranged"]),
        (&json!(0), &json!(false)),
        "{empty}"
    );
    let st = api.store()?;
    let who = db::one(&st, "SELECT id FROM voices WHERE name = 'Hina'", &[])?
        .and_then(|r| db::i(db::at(&r, "id")))
        .map(|i| format!("v{i}"))
        .ok_or_else(|| fail("no voice"))?;
    let inner = format!("c{other}");
    ok(
        &api,
        ACT,
        &[("id", &id)],
        &json!({"action": "add", "refs": ["x9002", "m2", "x9001", who, inner, "x9005"]}),
    )?;
    let v = things(&api, &id, &[])?;
    // (x9005 is recording 2's own file: the same thing, once)
    assert_eq!(v["count"], json!(5), "{v}");
    assert_eq!(
        v["counts"],
        json!({"recording": 1, "picture": 1, "document": 1, "person": 1, "collection": 1})
    );
    // moved by hand, and it stays so
    ok(
        &api,
        ORDER,
        &[("id", &id)],
        &json!({"refs": ["x9001"], "first": true}),
    )?;
    ok(
        &api,
        ORDER,
        &[("id", &id)],
        &json!({"refs": ["m2"], "after": "x9001"}),
    )?;
    ok(
        &api,
        ORDER,
        &[("id", &id)],
        &json!({"refs": [who], "before": "m2"}),
    )?;
    let v = things(&api, &id, &[])?;
    assert_eq!(refs(&v)[..3], ["x9001", who.as_str(), "m2"], "{v}");
    assert_eq!(v["arranged"], json!(true));
    // hundreds of moves into one gap: still in order
    for i in 0..40 {
        let t = if i % 2 == 0 { "x9002" } else { inner.as_str() };
        ok(
            &api,
            ORDER,
            &[("id", &id)],
            &json!({"refs": [t], "after": "x9001"}),
        )?;
    }
    let v = things(&api, &id, &[])?;
    assert_eq!(refs(&v), ["x9001", &inner, "x9002", &who, "m2"], "{v}");
    // what's added next goes last
    ok(
        &api,
        ACT,
        &[("id", &id)],
        &json!({"action": "add", "refs": ["x9003"]}),
    )?;
    assert_eq!(refs(&things(&api, &id, &[])?).last(), Some(&"x9003"));
    // by kind, by name, narrowed, in pages
    let v = things(&api, &id, &[("type", "picture,page"), ("sort", "title")])?;
    assert_eq!((refs(&v).len(), &v["count"]), (2, &json!(6)), "{v}");
    let v = things(&api, &id, &[("q", "budget")])?;
    assert!(refs(&v).contains(&"x9001"), "{v}");
    let v = things(&api, &id, &[("per", "4"), ("page", "2")])?;
    assert_eq!((refs(&v).len(), &v["more"]), (2, &json!(false)));
    let v = things(&api, &id, &[("group", "type")])?;
    assert_eq!(
        v["groups"][0],
        json!({"group": "recording", "count": 1}),
        "{v}"
    );
    // a sort made the own order
    ok(&api, ORDER, &[("id", &id)], &json!({"sort": "title"}))?;
    let mine = things(&api, &id, &[])?;
    assert_eq!(refs(&mine), refs(&things(&api, &id, &[("sort", "title")])?));
    // what can't be: itself, a circle, something that isn't there
    for (cid, r) in [
        (&id, format!("c{id}")),
        (&other, format!("c{id}")),
        (&id, "e999999".into()),
    ] {
        let (status, v) = send(
            &api,
            ACT,
            &[("id", cid)],
            &json!({"action": "add", "refs": [r]}),
        );
        assert!(status == 400 || status == 404, "{r}: {status} {v}");
    }
    // out again, and the thing itself stays
    ok(
        &api,
        ACT,
        &[("id", &id)],
        &json!({"action": "remove", "refs": [inner, "x9002", "m2"]}),
    )?;
    assert_eq!(things(&api, &id, &[])?["count"], json!(3));
    let kinds = ok(&api, "GET /api/collections/kinds", &[], &Value::Null)?;
    assert_eq!(kinds["collections"][&id]["count"], json!(3), "{kinds}");
    // gone with its order, columns and views; what was in it isn't
    fusion_reads::collect::delete(&st, id.parse().unwrap_or(0))?;
    for t in ["collection_things", "collection_order", "collection_views"] {
        let r = db::one(&st, &format!("SELECT COUNT(*) AS n FROM {t}"), &[])?.unwrap_or_default();
        assert_eq!(db::i(db::at(&r, "n")), Some(0), "{t}");
    }
    assert!(db::one(&st, "SELECT 1 FROM resources WHERE id = 9001", &[])?.is_some());
    Ok(())
}

#[test]
fn columns_and_views() -> Result<()> {
    let d = dir("shelf-columns")?;
    let (_, api) = fixture(&d)?;
    with_files(&api)?;
    let id = make(&api, "House", None)?;
    let at = [("id", id.as_str())];
    let all = json!(["x9001", "x9002", "x9003", "m2"]);
    ok(&api, ACT, &at, &json!({"action": "add", "refs": all}))?;
    let c = ok(
        &api,
        "POST /api/collections/{id}/columns",
        &at,
        &json!({"label": "Status", "type": "choice", "options": {"choices": ["To do", "Done"]}}),
    )?;
    let name = c["name"].as_str().unwrap_or_default().to_string();
    let by = format!("field:{name}");
    ok(
        &api,
        VALUES,
        &at,
        &json!({"refs": ["x9001", "m2"], "values": {&name: "Done"}}),
    )?;
    ok(
        &api,
        VALUES,
        &at,
        &json!({"refs": ["x9002"], "values": {&name: "To do"}}),
    )?;
    // and from the thing's side: the collections it's in, with its values there
    let of = ok(
        &api,
        "GET /api/collections/of/{ref}",
        &[("ref", "x9001")],
        &Value::Null,
    )?;
    assert_eq!(of["collections"][0]["name"], "House");
    assert_eq!(of["collections"][0]["values"][&name], "Done");
    assert_eq!(of["collections"][0]["columns"][0]["label"], "Status");
    let (status, v) = send(
        &api,
        VALUES,
        &at,
        &json!({"refs": ["x9002"], "values": {&name: "Later"}}),
    );
    assert_eq!(status, 400, "{v}");
    let v = things(&api, &id, &[("group", &by)])?;
    let count = |g: Value| {
        v["groups"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|x| x["group"] == g)
            .map(|x| x["count"].clone())
    };
    assert_eq!(count(json!("Done")), Some(json!(2)), "{v}");
    assert_eq!(count(json!("To do")), Some(json!(1)));
    assert_eq!(count(Value::Null), Some(json!(1)));
    let filter = json!([{"by": by, "op": "is", "value": "Done"}]).to_string();
    let v = things(&api, &id, &[("filter", &filter)])?;
    assert_eq!(refs(&v).len(), 2, "{v}");
    let v = things(&api, &id, &[("sort", &by), ("dir", "desc")])?;
    // (in the order of its choices; what has none is last whichever way)
    assert_eq!(refs(&v).last(), Some(&"x9003"), "{v}");
    // the same column isn't on another collection, and its values go with it
    let other = make(&api, "Garden", None)?;
    assert_eq!(things(&api, &other, &[])?["columns"], json!([]));
    let view = ok(
        &api,
        "POST /api/collections/{id}/views",
        &at,
        &json!({"name": "By status", "kind": "board", "settings": {"group": by}}),
    )?;
    let vid = view["id"].to_string();
    let one = [("id", id.as_str()), ("view", vid.as_str())];
    let v = ok(
        &api,
        "PATCH /api/collections/{id}/views/{view}",
        &one,
        &json!({"name": "Board"}),
    )?;
    assert_eq!(
        (&v["name"], &v["kind"]),
        (&json!("Board"), &json!("board")),
        "{v}"
    );
    ok(
        &api,
        "DELETE /api/collections/{id}/views/{view}",
        &one,
        &Value::Null,
    )?;
    let col = [("id", id.as_str()), ("column", name.as_str())];
    ok(
        &api,
        "DELETE /api/collections/{id}/columns/{column}",
        &col,
        &Value::Null,
    )?;
    let v = things(&api, &id, &[])?;
    assert_eq!(
        (&v["columns"], &v["views"]),
        (&json!([]), &json!([])),
        "{v}"
    );
    Ok(())
}

/// What a notes import wrote about a page is a column here, until somebody types over it.
#[test]
fn columns_brought_in_with_notes() -> Result<()> {
    let d = dir("shelf-notes")?;
    let (_, api) = fixture(&d)?;
    with_files(&api)?;
    let st = api.store()?;
    let id = make(&api, "Reading list", None)?;
    let at = [("id", id.as_str())];
    ok(
        &api,
        ACT,
        &at,
        &json!({"action": "add", "refs": ["x9001", "x9003"]}),
    )?;
    for (rid, data) in [
        (
            9001,
            json!({"fields": {"Author": "Mary Shelley", "Pages": 280}, "note": {"folder": "Books", "position": 2}}),
        ),
        (
            9003,
            json!({"fields": {"Author": "Jules Verne"}, "note": {"folder": "Books", "position": 1}}),
        ),
    ] {
        db::exec(
            &st,
            "INSERT INTO resource_facts(resource_id, source, producer, data, at) VALUES (?, 'embedded', 'notes.import@1', ?, 1)",
            &[Py::Int(rid.into()), Py::Str(data.to_string())],
        )?;
    }
    db::commit(&st)?;
    let v = things(&api, &id, &[])?;
    assert_eq!(refs(&v), ["x9003", "x9001"], "in the notes' own order: {v}");
    let author = v["columns"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|c| c["label"] == json!("Author"))
        .cloned()
        .ok_or_else(|| fail(format!("no Author: {v}")))?;
    assert_eq!(author["from"], json!("imported"));
    let name = author["name"].as_str().unwrap_or_default();
    assert_eq!(v["items"][0]["values"][name], json!("Jules Verne"));
    ok(
        &api,
        VALUES,
        &at,
        &json!({"refs": ["x9003"], "values": {name: "J. Verne"}}),
    )?;
    ok(
        &api,
        VALUES,
        &at,
        &json!({"refs": ["x9001"], "values": {name: null}}),
    )?;
    let v = things(&api, &id, &[])?;
    assert_eq!(v["items"][0]["values"][name], json!("J. Verne"), "{v}");
    assert!(v["items"][1]["values"][name].is_null(), "{v}");
    Ok(())
}

#[test]
fn rules_pick_files_only_when_asked() -> Result<()> {
    let d = dir("shelf-rules")?;
    let (_, api) = fixture(&d)?;
    with_files(&api)?;
    let id = make(&api, "Budgets", Some("title contains budget"))?;
    let at = [("id", id.as_str())];
    let before = things(&api, &id, &[])?;
    assert!(refs(&before).iter().all(|r| r.starts_with('m')), "{before}");
    assert_eq!(before["rules"], json!({"any": true, "files": false}));
    ok(&api, ACT, &at, &json!({"action": "rules", "files": true}))?;
    let v = things(&api, &id, &[])?;
    assert!(refs(&v).contains(&"x9001"), "{v}");
    let st = api.store()?;
    let find = |q: &str| -> Result<Value> {
        let req = Request {
            method: "GET".into(),
            query: vec![("q".into(), q.into())],
            ..Request::default()
        };
        match crate::finder::route(&api, "GET /api/search/all", &req) {
            Some(Ok(Reply::Json { body, .. })) => Ok(pycompat::to_json(&body)),
            _ => Err(fail("search")),
        }
    };
    // a file that stops matching leaves; one that starts to joins, wherever it's asked from
    db::exec(
        &st,
        "UPDATE resources SET title = 'Yearly report' WHERE id = 9001",
        &[],
    )?;
    db::exec(
        &st,
        "UPDATE resources SET title = 'Budget photo' WHERE id = 9002",
        &[],
    )?;
    db::commit(&st)?;
    let found = find("in:Budgets")?.to_string();
    assert!(
        found.contains("\"x9002\"") && !found.contains("\"x9001\""),
        "{found}"
    );
    // left out by hand: it stays out, however often the rules look
    ok(
        &api,
        ACT,
        &at,
        &json!({"action": "remove", "refs": ["x9002"]}),
    )?;
    assert!(!refs(&things(&api, &id, &[])?).contains(&"x9002"));
    ok(&api, ACT, &at, &json!({"action": "rules", "files": false}))?;
    let v = things(&api, &id, &[])?;
    assert_eq!(refs(&v), refs(&before), "{v}");
    Ok(())
}

/// Reading a collection made before writes nothing of the new kind.
#[test]
fn a_collection_made_before_is_as_it_was() -> Result<()> {
    let d = dir("shelf-before")?;
    let (_, api) = fixture(&d)?;
    let st = api.store()?;
    let id = make(&api, "Old one", Some("title contains budget"))?;
    let tables = || {
        db::rows(
            &st,
            "SELECT name, sql FROM sqlite_master ORDER BY name",
            &[],
        )
        .map(|r| r.iter().map(|x| x[0].to_str()).collect::<Vec<_>>())
    };
    things(&api, &id, &[])?;
    let after = tables()?;
    for t in [
        "collection_things",
        "collection_order",
        "collection_views",
        "collection_options",
    ] {
        assert!(!after.iter().any(|x| x == t), "{t} was made by reading");
    }
    Ok(())
}

/// Summaries and Ask read a collection's files beside its recordings, and nothing outside it.
#[test]
fn a_summary_reads_the_files_too() -> Result<()> {
    let d = dir("shelf-summary")?;
    let (_, api) = fixture(&d)?;
    with_files(&api)?;
    let st = api.store()?;
    fusion_reads::shelf::refresh_with(crate::shelf::pick_files);
    let id = make(&api, "Mixed", None)?;
    let cid: i64 = id.parse().map_err(|_| fail("an id"))?;
    ok(
        &api,
        ACT,
        &[("id", &id)],
        &json!({"action": "add", "refs": ["m2"]}),
    )?;
    let count = |r: &fusion_reads::ai::Recording| r.values().get_str("count").map(Py::to_str);
    let before = fusion_reads::ai::Recording::collection(&st, cid, true)?;
    assert_eq!(count(&before).as_deref(), Some("1"));
    assert!(!before.note.contains("x12"), "as it was: {}", before.note);
    ok(
        &api,
        ACT,
        &[("id", &id)],
        &json!({"action": "add", "refs": ["x9001", "x9002"]}),
    )?;
    db::exec(
        &st,
        "INSERT INTO resource_text(resource_id, kind, page, text) VALUES (9001, 'page', 4, 'Zebra crossings cost 900')",
        &[],
    )?;
    let after = fusion_reads::ai::Recording::collection(&st, cid, true)?;
    assert_eq!(count(&after).as_deref(), Some("3 files, 1 of them"));
    assert_eq!(after.lines[..before.lines.len()], before.lines[..]);
    let text = after.lines.join("\n");
    assert!(
        text.contains("[x9001 p.4] Zebra crossings cost 900"),
        "{text}"
    );
    assert!(
        text.contains("Annual budget report (document) ==="),
        "{text}"
    );
    assert!(!text.contains("x9003"), "{text}");
    // files alone are enough
    let id = make(&api, "Papers", Some("title contains budget"))?;
    fusion_reads::shelf::set_rule_files(&st, id.parse().map_err(|_| fail("an id"))?, true)?;
    let files = fusion_reads::shelf::files(&st, id.parse().map_err(|_| fail("an id"))?)?;
    assert!(
        files.iter().any(|f| f.id == 9001),
        "its rules' files, brought up to date: {files:?}"
    );
    Ok(())
}

/// ADR-209: clips in a collection, in the person's own order beside anything else, and out of it when deleted.
#[test]
fn a_collection_holds_clips() -> Result<()> {
    let d = dir("shelf-clips")?;
    let (_, api) = fixture(&d)?;
    with_files(&api)?;
    let id = make(&api, "Best bits", None)?;
    let st = api.store()?;
    let mut clips = Vec::new();
    for (media, title) in [(1, "The pier"), (2, "A boat")] {
        let body = json!({"media_id": media, "t0": 1.0, "t1": 3.5, "title": title});
        let pycompat::Py::Dict(body) = pycompat::from_json(&body) else {
            return Err(fail("not a dict"));
        };
        let k = fusion_reads::moments::add(&st, &body)?;
        clips.push(
            db::i(db::at(&k, "id"))
                .map(|i| (i, format!("k{i}")))
                .ok_or_else(|| fail("no clip"))?,
        );
    }
    ok(
        &api,
        ACT,
        &[("id", &id)],
        &json!({"action": "add", "refs": [clips[0].1, "x9001", clips[1].1]}),
    )?;
    ok(
        &api,
        ORDER,
        &[("id", &id)],
        &json!({"refs": [clips[1].1], "first": true}),
    )?;
    let v = things(&api, &id, &[])?;
    assert_eq!(refs(&v), [&clips[1].1, &clips[0].1, "x9001"], "{v}");
    assert_eq!(v["counts"], json!({"clip": 2, "document": 1}), "{v}");
    let c = &v["items"][0]["clip"];
    assert_eq!(
        (&c["media_id"], &c["t0"], &c["t1"]),
        (&json!(2), &json!(1.0), &json!(3.5)),
        "{v}"
    );
    let only = things(&api, &id, &[("type", "clip"), ("sort", "title")])?;
    assert_eq!(refs(&only), [&clips[1].1, &clips[0].1], "{only}");
    // deleted, it's out of the collection; its recording forgotten, too
    fusion_reads::moments::delete(&st, clips[1].0)?;
    assert_eq!(refs(&things(&api, &id, &[])?), [&clips[0].1, "x9001"]);
    db::exec(&st, "DELETE FROM media WHERE id = 1", &[])?;
    db::commit(&st)?;
    assert_eq!(refs(&things(&api, &id, &[])?), ["x9001"]);
    Ok(())
}
