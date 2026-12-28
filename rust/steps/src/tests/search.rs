//! Search, metadata, tags and voices as nodes (ADR-066), on a copy of the fixture's catalogue: tags and metadata set
//! by a flow's nodes and by the API, a `tag.added` event for each tag new to a resource, a metadata condition seen by
//! an if after the node that set it; the graph found by a name spelled otherwise; words found anywhere; a voice
//! indexed and named after the person it sounds like, and found again.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use fusion_config::Result;
use fusion_flow::{ItemFilter, ItemInfo, RunId, RunOptions, Runner, RunnerConfig, Scope};
use fusion_reads::api::{Api, Reply, Request};
use fusion_resources::DerivedStore;
use fusion_resources::engine::{self, CatalogueOutputs, CatalogueResources};
use fusion_resources::metadata as md;
use pycompat::Py;
use serde_json::{Value, json};

use super::{AppHost, Kept, dir, env_for, fail, fixture, os, run_step};
use crate::search::Match;
use crate::{App, settings};

fn wait_done(runner: &Runner, run: &RunId) -> Result<Vec<ItemInfo>> {
    let end = Instant::now() + Duration::from_secs(60);
    while Instant::now() < end {
        let state = runner.run_info(run).map(|i| i.state).unwrap_or_default();
        if state == "done" || state == "failed" {
            return runner
                .items(run, &ItemFilter::default(), None, 200)
                .map_err(|e| fail(e.to_string()));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Err(fail("timed out waiting for the run"))
}

pub(super) fn added(st: &fusion_catalogue::Store, path: &std::path::Path) -> Result<i64> {
    let got = fusion_resources::model::find_path(st, &path.to_string_lossy(), true)?;
    let r = pycompat::to_json(&got);
    r["ref"]
        .as_str()
        .and_then(|s| s.strip_prefix('x'))
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| fail(format!("not added: {r}")))
}

fn call(
    api: &Arc<Api>,
    route: &str,
    params: &[(&str, &str)],
    query: &[(&str, &str)],
    body: Value,
) -> (u16, Value) {
    let req = Request {
        method: route.split(' ').next().unwrap_or("GET").to_string(),
        params: params
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect(),
        query: query
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect(),
        body: if body.is_null() {
            Vec::new()
        } else {
            body.to_string().into_bytes()
        },
        ..Request::default()
    };
    let reply = match crate::metadata::route(api, route, &req) {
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

#[test]
fn tags_and_metadata_from_flows_and_the_api() -> Result<()> {
    let d = dir("tags")?;
    let (home, api) = fixture(&d)?;
    let docs = d.0.join("docs");
    std::fs::create_dir_all(&docs).map_err(os)?;
    let note = docs.join("invoice.txt");
    std::fs::write(&note, "Invoice 12 for doodh aur anday\n").map_err(os)?;
    let other = docs.join("list.txt");
    std::fs::write(&other, "a list\n").map_err(os)?;

    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(|e| fail(e.to_string()))?;
    let st = engine::open(&api.db_path())?;
    let rid = added(&st, &note)?;
    let other_id = added(&st, &other)?;
    let events: Arc<Mutex<Vec<Value>>> = Arc::default();
    let seen = events.clone();
    let store = Arc::new(
        CatalogueOutputs::new(
            st.clone(),
            DerivedStore::for_home(&home, &api.env),
            settings::made_store(&home, &api.env),
        )
        .with_events(Arc::new(move |ev: &Value| {
            seen.lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(ev.clone());
        })),
    );
    let resources = Arc::new(CatalogueResources::new(st.clone()));
    let mut cfg = RunnerConfig::new(
        home.join("flows.db"),
        d.0.join("cache/flows"),
        store,
        resources,
    );
    cfg.handle = Some(rt.handle().clone());
    cfg.lanes = settings::load(&home).classes;
    cfg.commit_ms = 20;
    let runner = Runner::start(
        cfg,
        crate::catalog().map_err(|p| fail(format!("{p:?}")))?,
        Arc::new(AppHost(App::bare(api.clone()))),
    )
    .map_err(fail)?;
    // tag, put a key by a dot path, then an if on the tags (set by the node before it) and an update on its branch
    let flow = json!({
        "format": 1, "id": "tagger", "version": 1, "title": "Tagger", "enabled": true, "triggers": ["manual"],
        "nodes": [
            {"id": "tag", "step": "tag.add", "params": {"tags": ["Invoice", " Work ", "invoice"]}},
            {"id": "put", "step": "meta.put", "params": {"key": "billing.total", "value": 12}},
            {"id": "test", "step": "control.if",
             "params": {"test": {"op": "fact", "key": "tags", "cmp": "like", "value": "INVOICE"}}},
            {"id": "upd", "step": "meta.update", "params": {"set": {"stage": "seen"}, "remove": ["nothing.here"]}},
            {"id": "never", "step": "meta.put", "params": {"key": "stage", "value": "wrong"}}
        ],
        "edges": [
            {"from": "tag.tags", "to": "put.go"}, {"from": "put.value", "to": "test.value"},
            {"from": "test.then", "to": "upd.go"}, {"from": "test.else", "to": "never.go"}
        ]
    });
    runner
        .put_flow(
            fusion_flow::Flow::from_json(&flow.to_string()).map_err(|p| fail(format!("{p:?}")))?,
        )
        .map_err(|p| fail(format!("{p:?}")))?;
    let run = runner
        .start_run(
            "tagger",
            Scope::Ids { ids: vec![rid] },
            RunOptions::default(),
        )
        .map_err(|p| fail(format!("{p:?}")))?;
    let items = wait_done(&runner, &run)?;
    let state = |node: &str| {
        items
            .iter()
            .find(|i| i.node == node)
            .map(|i| i.state.clone())
            .unwrap_or_default()
    };
    assert_eq!(
        (
            state("tag"),
            state("put"),
            state("test"),
            state("upd"),
            state("never")
        ),
        (
            "done".into(),
            "done".into(),
            "done".into(),
            "done".into(),
            "skipped".into()
        ),
        "{items:?}"
    );
    let meta = md::of(&st, rid)?;
    assert_eq!(meta["tags"], json!(["invoice", "work"]), "{meta}");
    assert_eq!(meta["own"]["billing"]["total"], json!(12), "{meta}");
    assert_eq!(meta["own"]["stage"], json!("seen"), "{meta}");
    let got = events.lock().unwrap_or_else(|e| e.into_inner()).clone();
    assert_eq!(
        got,
        vec![
            json!({"type": "tag.added", "resource": rid, "tag": "invoice", "by": "step:tag.add"}),
            json!({"type": "tag.added", "resource": rid, "tag": "work", "by": "step:tag.add"}),
        ]
    );
    // the same flow again: nothing new, so no more events
    let run = runner
        .start_run(
            "tagger",
            Scope::Ids { ids: vec![rid] },
            RunOptions::default(),
        )
        .map_err(|p| fail(format!("{p:?}")))?;
    wait_done(&runner, &run)?;
    assert_eq!(events.lock().unwrap_or_else(|e| e.into_inner()).len(), 2);

    // the API: tags added and taken off by the person, metadata patched, tags listed and searched
    let x = format!("x{other_id}");
    let (status, v) = call(
        &api,
        "POST /api/resources/{id}/tags",
        &[("id", &x)],
        &[],
        json!({"add": ["Work", "Home"]}),
    );
    assert_eq!(status, 200, "{v}");
    assert_eq!(v["added"], json!(["work", "home"]), "{v}");
    let (_, v) = call(
        &api,
        "POST /api/resources/{id}/tags",
        &[("id", &x)],
        &[],
        json!({"remove": "home"}),
    );
    assert_eq!(v["tags"], json!(["work"]), "{v}");
    let (status, v) = call(
        &api,
        "PATCH /api/resources/{id}/metadata",
        &[("id", &x)],
        &[],
        json!({"set": {"rating": 4, "exif.make": "Canon"}, "remove": ["nope"]}),
    );
    assert_eq!(status, 200, "{v}");
    assert_eq!(
        (
            v["facts"]["rating"].clone(),
            v["own"]["exif"]["make"].clone()
        ),
        (json!(4), json!("Canon")),
        "{v}"
    );
    let (_, v) = call(
        &api,
        "GET /api/resources/{id}/metadata",
        &[("id", &x)],
        &[],
        Value::Null,
    );
    assert_eq!(v["sources"]["rating"], json!("user"), "{v}");
    let (_, v) = call(&api, "GET /api/tags", &[], &[("q", "wor")], Value::Null);
    assert_eq!(v["tags"], json!([{"tag": "work", "resources": 2}]), "{v}");
    let (_, v) = call(
        &api,
        "GET /api/tags/resources",
        &[],
        &[("tag", "work,invoice")],
        Value::Null,
    );
    let refs: Vec<&str> = v["resources"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| r["ref"].as_str())
        .collect();
    assert_eq!(refs, vec![format!("x{rid}").as_str()], "{v}");
    let (status, _) = call(
        &api,
        "POST /api/resources/{id}/tags",
        &[("id", &x)],
        &[],
        json!({}),
    );
    assert_eq!(status, 400);
    let (status, _) = call(
        &api,
        "GET /api/resources/{id}/metadata",
        &[("id", "x99999")],
        &[],
        Value::Null,
    );
    assert_eq!(status, 404);

    // many files at once: only those it changed are named, so it can be undone
    let r = format!("x{rid}");
    let (status, v) = call(
        &api,
        "POST /api/tags/files",
        &[],
        &[],
        json!({"files": [x, r, "x99999"], "add": "work, 2026"}),
    );
    assert_eq!(status, 200, "{v}");
    assert_eq!(v["changed"], json!([x, r]), "{v}");
    assert_eq!(v["gone"], json!(["x99999"]), "{v}");
    let (_, v) = call(
        &api,
        "POST /api/tags/files",
        &[],
        &[],
        json!({"files": [x, r], "remove": ["2026"]}),
    );
    assert_eq!(v["changed"], json!([x, r]), "{v}");
    let (_, v) = call(
        &api,
        "POST /api/tags/files",
        &[],
        &[],
        json!({"files": [x, r], "remove": ["2026"]}),
    );
    assert_eq!(v["changed"], json!([]), "{v}");
    let (status, _) = call(
        &api,
        "POST /api/tags/files",
        &[],
        &[],
        json!({"files": [x]}),
    );
    assert_eq!(status, 400);

    // search.tags as a node
    let env = env_for(&api, &d);
    let view = fusion_flow::ResourceView {
        id: rid,
        ..fusion_flow::ResourceView::default()
    };
    let out = rt
        .block_on(run_step(
            crate::metadata::steps()
                .iter()
                .find(|s| s.spec().kind == "search.tags")
                .ok_or_else(|| fail("no search.tags"))?
                .as_ref(),
            &env,
            &view,
            json!({"tags": ["work"]}),
            Default::default(),
            &Kept::default(),
        ))
        .map_err(|e| fail(format!("{e:?}")))?;
    assert_eq!(out.values.get("count"), Some(&json!(2)), "{:?}", out.values);
    Ok(())
}

#[test]
fn the_graph_words_and_voices_found() -> Result<()> {
    let d = dir("search")?;
    let (_home, api) = fixture(&d)?;
    let st = engine::open(&api.db_path())?;
    // a name spelled otherwise, and exactly
    let near = crate::search::find_nodes(&st, "Lahor", "", Match::Fuzzy, 0.85, 5)?;
    assert_eq!(
        near.first().map(|n| n["name"].clone()),
        Some(json!("Lahore")),
        "{near:?}"
    );
    let near = crate::search::find_nodes(&st, "rashd", "person", Match::Fuzzy, 0.85, 5)?;
    assert_eq!(
        near.first().map(|n| n["name"].clone()),
        Some(json!("Rashid")),
        "{near:?}"
    );
    let exact = crate::search::find_nodes(&st, "Lahor", "", Match::Exact, 0.85, 5)?;
    assert!(exact.is_empty(), "{exact:?}");
    let exact = crate::search::find_nodes(&st, "LAHORE", "cities", Match::Exact, 0.85, 5)?;
    assert_eq!(exact.len(), 1, "{exact:?}");
    // words in the transcripts, also spelled otherwise
    let hits = crate::search::content(&st, "doodh", &["transcripts".into()], false, 50)?;
    assert!(
        !hits.is_empty() && hits.iter().all(|h| h["source"] == "transcript"),
        "{hits:?}"
    );
    // spelled otherwise: one letter off, found once the words spelled otherwise are indexed (as the app keeps them)
    fusion_reads::near::build(&st)?;
    let fuzzy = crate::search::content(&st, "dodh", &["transcripts".into()], true, 50)?;
    assert!(!fuzzy.is_empty(), "{fuzzy:?}");
    let none = crate::search::content(&st, "dodh", &["transcripts".into()], false, 50)?;
    assert!(none.is_empty(), "{none:?}");

    // a voice: Ali's print indexed on a resource is named after Ali, and found again by Ali's name
    let docs = d.0.join("docs");
    std::fs::create_dir_all(&docs).map_err(os)?;
    let clip = docs.join("clip.txt");
    std::fs::write(&clip, "a clip\n").map_err(os)?;
    let rid = added(&st, &clip)?;
    let ali = crate::voices::person_print(&st, "ali")?.ok_or_else(|| fail("Ali has no voice"))?;
    let hina =
        crate::voices::person_print(&st, "Hina")?.ok_or_else(|| fail("Hina has no voice"))?;
    let prints = vec![
        crate::voices::Print {
            speaker: "S1".into(),
            model: "demo".into(),
            vector: ali.clone(),
        },
        crate::voices::Print {
            speaker: "S2".into(),
            model: "demo".into(),
            vector: ali.iter().map(|x| -x).collect(),
        },
    ];
    let kept = crate::voices::index(
        &st,
        rid,
        &prints,
        &[Some(12.0)],
        &[],
        crate::voices::NAME_AT,
    )?;
    assert_eq!(kept.len(), 2, "{kept:?}");
    assert_eq!(
        (kept[0].2.as_deref(), kept[1].2.as_deref()),
        (Some("Ali"), None),
        "{kept:?}"
    );
    let found = crate::voices::search(&st, &ali, 0.9, 50, true)?;
    assert_eq!(
        found.first().map(|f| f["kind"].clone()),
        Some(json!("person")),
        "{found:?}"
    );
    assert!(
        found.iter().any(|f| f["kind"] == "resource"
            && f["ref"] == format!("x{rid}")
            && f["person"] == "Ali"),
        "{found:?}"
    );
    let not_ali = crate::voices::search(&st, &hina, 0.999, 50, true)?;
    assert!(not_ali.iter().all(|f| f["person"] != "Ali"), "{not_ali:?}");
    // the same as nodes
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| fail(e.to_string()))?;
    let env = env_for(&api, &d);
    let view = fusion_flow::ResourceView {
        id: rid,
        ..fusion_flow::ResourceView::default()
    };
    let step = |kind: &str| {
        crate::steps()
            .into_iter()
            .find(|s| s.spec().kind == kind)
            .ok_or_else(|| fail(format!("no {kind}")))
    };
    let out = rt
        .block_on(run_step(
            step("search.graph")?.as_ref(),
            &env,
            &view,
            json!({"q": "Lahor"}),
            Default::default(),
            &Kept::default(),
        ))
        .map_err(|e| fail(format!("{e:?}")))?;
    assert_eq!(out.values.get("count"), Some(&json!(1)), "{:?}", out.values);
    let out = rt
        .block_on(run_step(
            step("search.content")?.as_ref(),
            &env,
            &view,
            json!({"q": "doodh", "in": ["transcripts"]}),
            Default::default(),
            &Kept::default(),
        ))
        .map_err(|e| fail(format!("{e:?}")))?;
    assert!(
        out.values.get("count").and_then(Value::as_i64).unwrap_or(0) > 0,
        "{:?}",
        out.values
    );
    let out = rt
        .block_on(run_step(
            step("voice.search")?.as_ref(),
            &env,
            &view,
            json!({"name": "Ali", "min_similarity": 0.9}),
            Default::default(),
            &Kept::default(),
        ))
        .map_err(|e| fail(format!("{e:?}")))?;
    let voices = out.values.get("matches").cloned().unwrap_or_default();
    assert!(
        voices.as_array().is_some_and(|v| !v.is_empty()),
        "{:?}",
        out.values
    );
    let n = fusion_reads::db::scalar(
        &st,
        "SELECT COUNT(*) FROM voice_prints WHERE resource_id = ?",
        &[Py::Int(rid.into())],
    )?;
    assert_eq!(n, Py::Int(2.into()));
    Ok(())
}

/// Show where (`/api/pictures/search?boxes=1`) looks for the search's words split as Find in picture splits them.
#[test]
fn show_where_splits_words_like_find_in_picture() {
    use crate::pictures::find_words;
    assert_eq!(find_words("a red umbrella"), ["a red umbrella"]);
    assert_eq!(
        find_words(" a dog, a ball \n a dog ,, "),
        ["a dog", "a ball"]
    );
    assert!(find_words("  ,\n ").is_empty());
    let many = (0..20)
        .map(|i| format!("t{i}"))
        .collect::<Vec<_>>()
        .join(",");
    assert_eq!(find_words(&many).len(), 16);
    assert_eq!(crate::pictures::BOXES_TOP, 12);
}
