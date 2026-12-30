//! The flows API end to end, over a real runner (flows.db, the catalogue's output store and resources) on a copy of the
//! fixture, with the built-in steps and a watcher the test plays: the built-in flow shown and never run by itself, read
//! only and cloned; a flow of one's own saved (with its history), run, run again from the memo; today's pipeline run by
//! hand (handed to the watcher, waited for, what runs by itself asked to look); a run cancelled while its recording is
//! queued (taken out of the queue); the routes' refusals; flows.json.

use std::any::Any;
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex, Once};
use std::time::{Duration, Instant};

use fusion_config::Result;
use fusion_flow::{FileState, Host, Runner, RunnerConfig};
use fusion_reads::api::{Api, Reply, Request};
use fusion_resources::DerivedStore;
use fusion_resources::engine::{self, CatalogueOutputs, CatalogueResources};
use pycompat::Py;
use serde_json::{Value, json};

use super::{dir, fail, fixture};
use crate::{App, builtin, settings};

/// The watcher as the test plays it: a recording handed over sits `queued` until the test lets it go.
#[derive(Default)]
struct Watcher {
    queue: Mutex<HashMap<String, String>>,
    handed: Mutex<Vec<String>>,
    unqueued: Mutex<Vec<String>>,
    pokes: Mutex<Vec<String>>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

struct TestHost {
    app: App,
    w: Arc<Watcher>,
    events: Mutex<Vec<Value>>,
}

impl Host for TestHost {
    fn transcribe(&self, path: &str) -> std::result::Result<(), String> {
        lock(&self.w.handed).push(path.to_string());
        lock(&self.w.queue).insert(path.to_string(), "queued".into());
        Ok(())
    }

    fn unqueue(&self, path: &str) -> bool {
        let was = lock(&self.w.queue).remove(path).is_some();
        if was {
            lock(&self.w.unqueued).push(path.to_string());
        }
        was
    }

    fn file_state(&self, path: &Path) -> FileState {
        if path.is_file() {
            FileState::Ok
        } else {
            FileState::Gone
        }
    }

    fn publish(&self, event: &Value) {
        lock(&self.events).push(event.clone());
    }

    fn as_any(&self) -> &dyn Any {
        &self.app
    }
}

/// A request as the front door hands it over, answered through `fusion_reads::api::handle`: its status and JSON.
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
    let reply = match fusion_reads::api::handle(api, route, &req) {
        Ok(r) => r,
        Err(e) => fusion_reads::api::failure(&e, ""),
    };
    let json = match &reply {
        Reply::Json { body, .. } => pycompat::to_json(body),
        _ => Value::Null,
    };
    (reply.status(), json)
}

fn get(
    api: &Arc<Api>,
    route: &str,
    params: &[(&str, &str)],
    query: &[(&str, &str)],
) -> Result<Value> {
    let (status, v) = call(api, route, params, query, Value::Null);
    if status != 200 {
        return Err(fail(format!("{route} {params:?}: {status} {v}")));
    }
    Ok(v)
}

fn post(api: &Arc<Api>, route: &str, params: &[(&str, &str)], body: Value) -> Result<Value> {
    let (status, v) = call(api, route, params, &[], body);
    if status != 200 {
        return Err(fail(format!("{route} {params:?}: {status} {v}")));
    }
    Ok(v)
}

fn until(secs: f64, what: &str, mut f: impl FnMut() -> bool) -> Result<()> {
    let end = Instant::now() + Duration::from_secs_f64(secs);
    while Instant::now() < end {
        if f() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    Err(fail(format!("timed out waiting for {what}")))
}

fn state_of(api: &Arc<Api>, run: &str) -> String {
    get(api, "GET /api/flows/runs/{run}", &[("run", run)], &[])
        .map(|v| v["run"]["state"].as_str().unwrap_or("").to_string())
        .unwrap_or_default()
}

fn items(api: &Arc<Api>, run: &str) -> Result<Vec<Value>> {
    let v = get(
        api,
        "GET /api/flows/runs/{run}/items",
        &[("run", run)],
        &[("limit", "100")],
    )?;
    Ok(v["items"].as_array().cloned().unwrap_or_default())
}

fn count(api: &Arc<Api>, sql: &str) -> Result<i64> {
    let st = api.store()?;
    fusion_reads::db::i(&fusion_reads::db::scalar(&st, sql, &[])?)
        .ok_or_else(|| fail(sql.to_string()))
}

fn media_path(api: &Arc<Api>, id: i64) -> Result<String> {
    let st = api.store()?;
    Ok(fusion_reads::db::scalar(
        &st,
        "SELECT path FROM media WHERE id = ?",
        &[Py::Int(id.into())],
    )?
    .to_str())
}

static HANDLED: Once = Once::new();

/// Telegram as the approval node sees it: the requests asked and settled.
#[derive(Default)]
struct Told {
    asked: Mutex<Vec<i64>>,
    settled: Mutex<Vec<(i64, String)>>,
}

impl crate::approve::Messenger for Told {
    fn ask(&self, a: &crate::approve::Approval) {
        lock(&self.asked).push(a.id);
    }

    fn settled(&self, a: &crate::approve::Approval) {
        lock(&self.settled).push((a.id, a.state.as_str().to_string()));
    }
}

#[test]
fn the_flows_api_end_to_end() -> Result<()> {
    HANDLED.call_once(|| {
        fusion_reads::api::add_handler(crate::api::route);
        fusion_reads::api::add_handler(crate::hooks::route);
        fusion_reads::api::add_handler(crate::approve::route);
        fusion_reads::api::add_handler(crate::task_tokens::route);
    });
    let told = Arc::new(Told::default());
    crate::approve::set_messenger(told.clone());
    let d = dir("e2e")?;
    let (home, api) = fixture(&d)?;

    // no runner here yet: the list and the settings answer; what needs the runner says why it can't
    fusion_flow::set_runner(None);
    let (status, said) = call(&api, "GET /api/flows/steps", &[], &[], Value::Null);
    assert_eq!(status, 503, "{said}");
    let listed = get(&api, "GET /api/flows", &[], &[])?;
    assert_eq!(
        (listed["runner"].clone(), listed["flows"][0]["id"].clone()),
        (json!(false), json!("transcription"))
    );

    // the runner, as the app starts it
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(|e| fail(e.to_string()))?;
    let st = engine::open(&api.db_path())?;
    let store = Arc::new(CatalogueOutputs::new(
        st.clone(),
        DerivedStore::for_home(&home, &api.env),
        settings::made_store(&home, &api.env),
    ));
    let resources = Arc::new(CatalogueResources::new(st));
    let mut cfg = RunnerConfig::new(
        home.join("flows.db"),
        d.0.join("cache/flows"),
        store,
        resources,
    );
    cfg.handle = Some(rt.handle().clone());
    cfg.lanes = settings::load(&home).classes;
    cfg.commit_ms = 20;
    cfg.feed_poll_s = 0.2;
    let w = Arc::new(Watcher::default());
    let (w1, w2, w3) = (w.clone(), w.clone(), w.clone());
    let host = Arc::new(TestHost {
        app: App {
            api: api.clone(),
            progress: Arc::new(move |p: &str| lock(&w1.queue).get(p).cloned()),
            watching: Arc::new(move || {
                Some(json!({"queued": lock(&w2.queue).len(), "runs": 0, "folders": {"/rec": 6}}))
            }),
            poke: Arc::new(move |name: &str| lock(&w3.pokes).push(name.to_string())),
        },
        w: w.clone(),
        events: Mutex::new(Vec::new()),
    });
    let runner = Runner::start(
        cfg,
        crate::catalog().map_err(|p| fail(format!("{p:?}")))?,
        host.clone(),
    )
    .map_err(fail)?;
    fusion_flow::set_runner(Some(runner.clone()));
    for f in builtin::flows().map_err(|p| fail(format!("{p:?}")))? {
        runner.put_flow(f).map_err(|p| fail(format!("{p:?}")))?;
    }

    // the built-in flow: shown, never run by itself; read only (video frames, pictures and the face flows wait on new
    // files: their live runs only; the face flows' runs admit nothing while recognition is off; catch-up waits on
    // transcripts and only reads them)
    std::thread::sleep(Duration::from_millis(300));
    let started = runner.runs(10).map_err(|e| fail(e.to_string()))?;
    assert!(
        started.iter().all(|r| ((r.flow == builtin::VIDEO_FRAMES
            || r.flow == builtin::SOUNDS
            || r.flow == builtin::HAPPENING
            || r.flow == builtin::RECORDING_PLACE
            || builtin::FACE_FLOWS.contains(&r.flow.as_str()))
            && (r.trigger == "media.added" || r.trigger == "resource.added"))
            || ((r.flow == builtin::PICTURES || r.flow == builtin::VIDEO_SCENES)
                && r.trigger == "resource.added")
            || (r.flow == builtin::VIDEO_SCENES && r.trigger == "media.added")
            || ((r.flow == builtin::CATCH_UP || r.flow == builtin::HEARD)
                && r.trigger == "media.transcribed")),
        "the engine ran the pipeline by itself: {:?}",
        started
            .iter()
            .map(|r| (&r.flow, &r.trigger))
            .collect::<Vec<_>>()
    );
    let listed = get(&api, "GET /api/flows", &[], &[])?;
    let t = &listed["flows"][0];
    assert_eq!(
        (
            t["builtin"].clone(),
            t["read_only"].clone(),
            t["runs_by"].clone(),
            t["problems"].clone(),
            t["loaded"].clone()
        ),
        (
            json!(true),
            json!(true),
            json!("watcher"),
            json!([]),
            json!(true)
        )
    );
    assert_eq!(t["live"]["nodes"]["watched_folders"]["folders"], json!(1));
    let one = get(&api, "GET /api/flows/{id}", &[("id", "transcription")], &[])?;
    assert_eq!(one["flow"]["nodes"].as_array().map(Vec::len), Some(7));
    assert_eq!(one["live"]["watching"], json!(true));
    let steps = get(&api, "GET /api/flows/steps", &[], &[])?;
    assert_eq!(steps["steps"].as_array().map(Vec::len), Some(214));
    let types = get(&api, "GET /api/flows/types", &[], &[])?;
    assert_eq!(types["types"].as_array().map(Vec::len), Some(35));
    for route in [
        "PUT /api/flows/{id}",
        "PATCH /api/flows/{id}",
        "DELETE /api/flows/{id}",
    ] {
        let (status, said) = call(
            &api,
            route,
            &[("id", "transcription")],
            &[],
            json!({"title": "mine"}),
        );
        assert_eq!(status, 403, "{route}: {said}");
    }
    let (status, _) = call(
        &api,
        "PUT /api/flows/{id}",
        &[("id", "runs")],
        &[],
        json!({"nodes": []}),
    );
    assert_eq!(status, 400);

    // a flow of one's own: saved, numbered, its history kept; one with problems refused
    let look = json!({"title": "Look", "triggers": ["manual"],
                      "nodes": [{"id": "probe", "step": "meta.probe"}, {"id": "inspect", "step": "files.inspect"}]});
    let saved = post(&api, "PUT /api/flows/{id}", &[("id", "look")], look.clone())?;
    assert_eq!(saved["flow"]["version"], json!(1));
    assert!(home.join("flows/look.json").is_file());
    let mut again = look.clone();
    again["title"] = json!("Look again");
    let saved = post(&api, "PUT /api/flows/{id}", &[("id", "look")], again)?;
    assert_eq!(saved["flow"]["version"], json!(2));
    let one = get(&api, "GET /api/flows/{id}", &[("id", "look")], &[])?;
    assert_eq!(one["history"][0]["version"], json!(1));
    let v1 = get(
        &api,
        "GET /api/flows/{id}",
        &[("id", "look")],
        &[("version", "1")],
    )?;
    assert_eq!(v1["flow"]["title"], json!("Look"));
    let checked = post(
        &api,
        "POST /api/flows/validate",
        &[],
        json!({"format": 1, "id": "x", "nodes": [{"id": "a", "step": "nope"}]}),
    )?;
    assert_eq!(checked["ok"], json!(false));
    let (status, said) = call(
        &api,
        "PUT /api/flows/{id}",
        &[("id", "broken")],
        &[],
        json!({"nodes": [{"id": "a", "step": "nope"}]}),
    );
    assert_eq!(status, 400, "{said}");
    assert!(said["problems"].as_array().is_some_and(|p| !p.is_empty()));
    assert!(!home.join("flows/broken.json").exists());
    let (status, _) = call(
        &api,
        "PUT /api/flows/{id}",
        &[("id", "other")],
        &[],
        json!({"id": "look", "nodes": []}),
    );
    assert_eq!(status, 400);

    // a dry run, then the run over two recordings; then again, the probe's work from the memo
    let scope = json!({"by": "ids", "ids": ["m1", "m2"]});
    let dry = post(
        &api,
        "POST /api/flows/{id}/runs",
        &[("id", "look")],
        json!({"scope": scope, "dry_run": true}),
    )?;
    assert_eq!(
        (
            dry["preview"]["nodes"]["probe"]["items"].clone(),
            dry["preview"]["taken"].clone()
        ),
        (json!(2), json!(2))
    );
    let run = post(
        &api,
        "POST /api/flows/{id}/runs",
        &[("id", "look")],
        json!({"scope": scope}),
    )?;
    let run = run["run"].as_str().unwrap_or_default().to_string();
    until(20.0, "the look run", || state_of(&api, &run) == "done")?;
    let done: Vec<String> = items(&api, &run)?
        .iter()
        .map(|i| {
            format!(
                "{}:{}",
                i["node"].as_str().unwrap_or(""),
                i["state"].as_str().unwrap_or("")
            )
        })
        .collect();
    assert_eq!(
        done.iter().filter(|s| s.as_str() == "probe:done").count(),
        2,
        "{done:?}"
    );
    assert_eq!(
        done.iter().filter(|s| s.as_str() == "inspect:done").count(),
        2,
        "{done:?}"
    );
    assert_eq!(
        count(
            &api,
            "SELECT COUNT(*) FROM resource_facts WHERE producer = 'meta.probe@1' AND source = 'embedded'"
        )?,
        2
    );
    assert_eq!(
        count(
            &api,
            "SELECT COUNT(*) FROM resource_facts WHERE producer = 'files.inspect@1' AND data LIKE '%\"ok\"%'"
        )?,
        2
    );
    assert_eq!(
        count(
            &api,
            "SELECT COUNT(*) FROM flow_memo WHERE step = 'meta.probe'"
        )?,
        2
    );
    let dur = count(
        &api,
        "SELECT CAST(r.duration AS INTEGER) FROM resources r WHERE r.media_id = 1",
    )?;
    assert!(
        dur > 100,
        "the probe's duration became the canonical column: {dur}"
    );
    let run2 = post(
        &api,
        "POST /api/flows/{id}/runs",
        &[("id", "look")],
        json!({"scope": scope}),
    )?;
    let run2 = run2["run"].as_str().unwrap_or_default().to_string();
    until(20.0, "the second look run", || {
        state_of(&api, &run2) == "done"
    })?;
    let cached = items(&api, &run2)?
        .iter()
        .filter(|i| i["node"] == "probe" && i["state"] == "cached")
        .count();
    assert_eq!(cached, 2);
    let listed = get(&api, "GET /api/flows/runs", &[], &[("flow", "look")])?;
    assert_eq!(listed["runs"].as_array().map(Vec::len), Some(2));
    let paged = get(
        &api,
        "GET /api/flows/runs/{run}/items",
        &[("run", &run)],
        &[("limit", "1")],
    )?;
    assert!(paged["next"].as_i64().is_some());
    let events = get(
        &api,
        "GET /api/flows/runs/{run}/events",
        &[("run", &run)],
        &[],
    )?;
    assert!(
        events["events"]
            .as_array()
            .is_some_and(|e| e.iter().any(|e| e["data"]["state"] == "done"))
    );
    let (status, said) = call(
        &api,
        "POST /api/flows/runs/{run}/pause",
        &[("run", &run)],
        &[],
        Value::Null,
    );
    assert_eq!(status, 409, "pausing a finished run: {said}");
    let retried = post(
        &api,
        "POST /api/flows/runs/{run}/retry",
        &[("run", &run)],
        json!({"states": ["failed"]}),
    )?;
    assert_eq!(retried["retried"], json!(0));
    let (status, _) = call(
        &api,
        "POST /api/flows/runs/{run}/items/{item}/approve",
        &[("run", &run), ("item", "999999")],
        &[],
        json!({"ok": true}),
    );
    assert_eq!(status, 404);
    // one resource's path, an item's values, and replaying a step (Rivet's "replay from this step")
    let all = get(
        &api,
        "GET /api/flows/runs/{run}/items",
        &[("run", &run)],
        &[],
    )?;
    let first = all["items"][0].clone();
    let res = format!("x{}", first["resource"]);
    let path = get(
        &api,
        "GET /api/flows/runs/{run}/items",
        &[("run", &run)],
        &[("resource", &res)],
    )?;
    assert!(
        path["items"]
            .as_array()
            .is_some_and(|a| !a.is_empty() && a.iter().all(|i| i["resource"] == first["resource"]))
    );
    let id = first["id"].to_string();
    let vals = get(
        &api,
        "GET /api/flows/runs/{run}/items/{item}",
        &[("run", &run), ("item", &id)],
        &[],
    )?;
    assert_eq!(vals["replay"], json!(false));
    let (status, _) = call(
        &api,
        "GET /api/flows/runs/{run}/items/{item}",
        &[("run", &run), ("item", "999999")],
        &[],
        Value::Null,
    );
    assert_eq!(status, 404);
    let (status, _) = call(
        &api,
        "POST /api/flows/runs/{run}/items/{item}/replay",
        &[("run", &run), ("item", "999999")],
        &[],
        Value::Null,
    );
    assert_eq!(status, 404);
    let (status, _) = call(
        &api,
        "GET /api/flows/runs/{run}",
        &[("run", "nope")],
        &[],
        Value::Null,
    );
    assert_eq!(status, 404);

    // today's pipeline by hand: the recording handed to the watcher and waited for; then what runs by itself asked
    let lahore = media_path(&api, 3)?;
    let piped = post(
        &api,
        "POST /api/flows/{id}/runs",
        &[("id", "transcription")],
        json!({"scope": {"by": "ids", "ids": ["m3"]}}),
    )?;
    let piped = piped["run"].as_str().unwrap_or_default().to_string();
    until(10.0, "the recording handed to the watcher", || {
        lock(&w.handed).contains(&lahore)
    })?;
    let listed = get(&api, "GET /api/flows", &[], &[])?;
    assert_eq!(
        listed["flows"][0]["live"]["nodes"]["transcribe"]["queued"],
        json!(1)
    );
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(
        state_of(&api, &piped),
        "running",
        "it waits while the watcher has it"
    );
    {
        let st = api.store()?;
        fusion_reads::db::exec(
            &st,
            "UPDATE results SET updated = updated + 10 WHERE media_id = 3",
            &[],
        )?;
        fusion_reads::db::commit(&st)?;
    }
    lock(&w.queue).remove(&lahore);
    until(20.0, "the pipeline run", || {
        state_of(&api, &piped) == "done"
    })?;
    let nodes: Vec<String> = items(&api, &piped)?
        .iter()
        .filter(|i| i["state"] == "done")
        .map(|i| i["node"].as_str().unwrap_or("").to_string())
        .collect();
    assert_eq!(nodes.len(), 7, "{nodes:?}");
    let pokes = lock(&w.pokes).clone();
    assert!(
        pokes.contains(&"copier".to_string()) && pokes.contains(&"graph".to_string()),
        "{pokes:?}"
    );

    // cancelled while queued: taken out of the watcher's queue
    let dinner = media_path(&api, 4)?;
    let stopped = post(
        &api,
        "POST /api/flows/{id}/runs",
        &[("id", "transcription")],
        json!({"scope": {"by": "ids", "ids": ["m4"]}}),
    )?;
    let stopped = stopped["run"].as_str().unwrap_or_default().to_string();
    until(10.0, "the second recording handed over", || {
        lock(&w.handed).contains(&dinner)
    })?;
    post(
        &api,
        "POST /api/flows/runs/{run}/cancel",
        &[("run", &stopped)],
        Value::Null,
    )?;
    until(10.0, "the cancelled run", || {
        state_of(&api, &stopped) == "cancelled"
    })?;
    assert!(lock(&w.unqueued).contains(&dinner));

    // an editable copy of the built-in flow, off; changed; a flow deleted keeps its history
    let copy = post(
        &api,
        "POST /api/flows/{id}/clone",
        &[("id", "transcription")],
        json!({}),
    )?;
    assert_eq!(
        (copy["flow"]["id"].clone(), copy["flow"]["enabled"].clone()),
        (json!("transcription-copy"), json!(false))
    );
    assert!(home.join("flows/transcription-copy.json").is_file());
    let on = post(
        &api,
        "PATCH /api/flows/{id}",
        &[("id", "transcription-copy")],
        json!({"enabled": true}),
    )?;
    assert_eq!(
        (on["flow"]["enabled"].clone(), on["flow"]["version"].clone()),
        (json!(true), json!(2))
    );
    let (status, _) = call(
        &api,
        "POST /api/flows/{id}/clone",
        &[("id", "transcription")],
        &[],
        json!({"id": "transcription-copy"}),
    );
    assert_eq!(status, 409);
    post(
        &api,
        "DELETE /api/flows/{id}",
        &[("id", "look")],
        Value::Null,
    )?;
    let (status, _) = call(
        &api,
        "GET /api/flows/{id}",
        &[("id", "look")],
        &[],
        Value::Null,
    );
    assert_eq!(status, 404);
    assert!(home.join("flows/.history/look/2.json").is_file());
    assert!(runner.flow("look").is_none());

    // control flow (ADR-061): a file sent on by its kind into a sub-flow, an if/else joined again by a merge, a node
    // with nothing coming to its `go` skipped, and a flow that would call itself refused
    let sub =
        json!({"title": "Sub", "triggers": ["manual"], "nodes": [{"id": "fs", "step": "meta.fs"}]});
    post(&api, "PUT /api/flows/{id}", &[("id", "sub")], sub)?;
    let routed = json!({"title": "Routed", "triggers": ["manual"],
    "nodes": [
        {"id": "kind", "step": "control.by_kind"},
        {"id": "call", "step": "flow.call", "params": {"flow": "sub"}},
        {"id": "never", "step": "files.inspect"},
        {"id": "test", "step": "control.if",
         "params": {"test": {"op": "output", "port": "value", "test": {"cmp": "eq", "value": "audio"}}}},
        {"id": "joined", "step": "control.merge"}
    ],
    "edges": [
        {"from": "kind.audio", "to": "call.go"}, {"from": "kind.video", "to": "never.go"},
        {"from": "kind.kind", "to": "test.value"},
        {"from": "test.then", "to": "joined.a"}, {"from": "test.else", "to": "joined.b"}
    ]});
    post(&api, "PUT /api/flows/{id}", &[("id", "routed")], routed)?;
    let run = post(
        &api,
        "POST /api/flows/{id}/runs",
        &[("id", "routed")],
        json!({"scope": {"by": "ids", "ids": ["m1", "m2"]}}),
    )?;
    let run = run["run"].as_str().unwrap_or_default().to_string();
    until(30.0, "the routed run", || state_of(&api, &run) == "done")?;
    let got = items(&api, &run)?;
    let state = |node: &str, st: &str| {
        got.iter()
            .filter(|i| i["node"] == json!(node) && i["state"] == json!(st))
            .count()
    };
    assert_eq!(
        (
            state("kind", "done"),
            state("call", "done"),
            state("never", "skipped"),
            state("joined", "done")
        ),
        (2, 2, 2, 2),
        "{got:?}"
    );
    let rid = fusion_flow::RunId(run.clone());
    for i in got
        .iter()
        .filter(|i| i["node"] == json!("call") || i["node"] == json!("joined"))
    {
        let v = runner
            .item_values(&rid, i["id"].as_i64().unwrap_or(0))
            .map_err(|e| fail(e.to_string()))?;
        if i["node"] == json!("call") {
            assert!(v["outputs"]["values"]["fs"].is_object(), "{v}");
        } else {
            assert_eq!(v["outputs"]["value"], json!("audio"), "{v}");
            assert_eq!(v["outputs"]["all"], json!(["audio"]), "{v}");
        }
    }
    // the fallback pattern (entities-check): entities found, judged, and only when some are doubtful an AI agent
    // checks them; the merge passes on the agent's items when it ran, else the judge's
    let model = super::fake::Fake::start(super::agent::agent_server());
    let cfg = home.join("config.yml");
    let mut text = std::fs::read_to_string(&cfg).map_err(super::os)?;
    text.push_str(&format!(
        "\nai_provider: ollama\nai_base_url: {}/v1\nai_model: fake-1\nai_timeout: 5\nai_call_timeout: 20\n",
        model.url
    ));
    std::thread::sleep(Duration::from_millis(30));
    std::fs::write(&cfg, text).map_err(super::os)?;
    std::thread::sleep(Duration::from_millis(30));
    let out_of = |run: &str, node: &str| -> Value {
        let rid = fusion_flow::RunId(run.to_string());
        items(&api, run)
            .unwrap_or_default()
            .iter()
            .find(|i| i["node"] == json!(node))
            .and_then(|i| runner.item_values(&rid, i["id"].as_i64().unwrap_or(0)).ok())
            .map(|v| {
                let o = v["outputs"].clone();
                if o["values"].is_object() {
                    o["values"].clone()
                } else {
                    o
                }
            })
            .unwrap_or(Value::Null)
    };
    let check = |flow: &str| -> Result<(String, Vec<Value>)> {
        let run = post(
            &api,
            "POST /api/flows/{id}/runs",
            &[("id", flow)],
            json!({"scope": {"by": "ids", "ids": ["m1"]}}),
        )?;
        let run = run["run"].as_str().unwrap_or_default().to_string();
        until(60.0, flow, || state_of(&api, &run) == "done")?;
        let got = items(&api, &run)?;
        Ok((run, got))
    };
    let state_in = |got: &[Value], node: &str| {
        got.iter()
            .find(|i| i["node"] == json!(node))
            .map(|i| i["state"].as_str().unwrap_or_default().to_string())
            .unwrap_or_default()
    };
    // every entity scored 0.8: none under 0.7, the agent skipped, the judge's items passed on
    let (run, got) = check(builtin::ENTITIES_CHECK)?;
    assert_eq!(
        ["entities", "judge", "doubtful", "agent", "result"].map(|n| state_in(&got, n)),
        ["done", "done", "done", "skipped", "done"],
        "{got:?}"
    );
    let judged = out_of(&run, "result");
    assert_eq!(judged["value"][0]["label"], "Ali", "{judged}");
    assert_eq!(judged["value"][0]["confidence"], 0.8, "{judged}");
    // a stricter judge (0.9, a copy of the flow): both doubtful, the agent checks them with its tools and its items win;
    // the entities come from the memo (same prompt, same text)
    let mut strict = builtin::entities_check_json();
    strict["id"] = json!("entities-strict");
    strict["nodes"][1]["params"]["threshold"] = json!(0.9);
    post(
        &api,
        "PUT /api/flows/{id}",
        &[("id", "entities-strict")],
        strict,
    )?;
    let (run, got) = check("entities-strict")?;
    assert_eq!(
        ["entities", "judge", "doubtful", "agent", "result"].map(|n| state_in(&got, n)),
        ["cached", "done", "done", "done", "done"],
        "{got:?}"
    );
    let agent_out = out_of(&run, "agent");
    assert!(
        agent_out["run"]["turns"].as_u64().is_some_and(|t| t >= 1),
        "{agent_out}"
    );
    let checked = out_of(&run, "result");
    assert_eq!(checked["value"][0]["label"], "Ali Raza", "{checked}");
    let asked = model
        .requests()
        .iter()
        .map(|g| g.json()["messages"].to_string())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        asked.contains("Doubtful entities") && asked.contains("Lahore"),
        "the agent wasn't told what was doubtful"
    );
    drop(model);

    let selfish = json!({"title": "Loop", "triggers": ["manual"],
        "nodes": [{"id": "me", "step": "flow.call", "params": {"flow": "selfish"}}]});
    post(&api, "PUT /api/flows/{id}", &[("id", "selfish")], selfish)?;
    let run = post(
        &api,
        "POST /api/flows/{id}/runs",
        &[("id", "selfish")],
        json!({"scope": {"by": "ids", "ids": ["m1"]}}),
    )?;
    let run = run["run"].as_str().unwrap_or_default().to_string();
    until(20.0, "the selfish run", || state_of(&api, &run) == "done")?;
    let me = items(&api, &run)?;
    assert_eq!(me[0]["state"], json!("failed"), "{me:?}");
    assert!(
        me[0]["error"]
            .as_str()
            .unwrap_or("")
            .contains("calls 'selfish' back"),
        "{me:?}"
    );

    // loops: the built-in example (Repeat from 0 until the body says stop at 5; For each over [1, 2, 3]); a "while
    // true" Repeat with no test ends at its cap; an until test ends one; a For each stopped by its body (a break); a
    // body handed a value through the API; a list that isn't one refused; cancelling the run stops a slow loop
    let run = post(
        &api,
        "POST /api/flows/{id}/runs",
        &[("id", builtin::LOOP_EXAMPLE)],
        json!({"scope": {"by": "ids", "ids": ["m1"]}}),
    )?;
    let run = run["run"].as_str().unwrap_or_default().to_string();
    until(60.0, "the loop example", || state_of(&api, &run) == "done")?;
    let rep = out_of(&run, "repeat");
    assert_eq!(
        (
            rep["value"].clone(),
            rep["rounds"].clone(),
            rep["results"].clone(),
            rep["hit_limit"].clone()
        ),
        (json!(5), json!(5), json!([1, 2, 3, 4, 5]), json!(false)),
        "{rep}"
    );
    let each = out_of(&run, "each");
    assert_eq!(
        (each["results"].clone(), each["count"].clone()),
        (json!([2, 3, 4]), json!(3)),
        "{each}"
    );
    let body = json!({"title": "Add 1", "triggers": ["manual"],
        "nodes": [{"id": "in", "step": "flow.input"},
                  {"id": "add", "step": "math.expr", "params": {"expr": "a + 1"}},
                  {"id": "out", "step": "flow.output"}],
        "edges": [{"from": "in.value", "to": "add.a"}, {"from": "add.result", "to": "out.value"}]});
    post(&api, "PUT /api/flows/{id}", &[("id", "add-one")], body)?;
    let looping = json!({"title": "Loops", "triggers": ["manual"],
        "nodes": [{"id": "forever", "step": "flow.repeat", "params": {"flow": "add-one", "max_rounds": 3}},
                  {"id": "upto", "step": "flow.repeat",
                   "params": {"flow": "add-one", "until": {"cmp": "ge", "value": 4}}},
                  {"id": "strict", "step": "flow.repeat",
                   "params": {"flow": "add-one", "max_rounds": 2, "on_limit": "fail"}},
                  {"id": "stops", "step": "flow.for_each", "params": {"flow": builtin::LOOP_BODY_EXAMPLE}},
                  {"id": "bad", "step": "flow.for_each", "params": {"flow": "add-one"}},
                  {"id": "list", "step": "flow.input", "params": {"value": [3, 4, 9, 10]}},
                  {"id": "start", "step": "flow.input", "params": {"value": 0}}],
        "edges": [{"from": "start.value", "to": "forever.value"}, {"from": "start.value", "to": "upto.value"},
                  {"from": "start.value", "to": "strict.value"}, {"from": "start.value", "to": "bad.list"},
                  {"from": "list.value", "to": "stops.list"}]});
    post(&api, "PUT /api/flows/{id}", &[("id", "loops")], looping)?;
    let run = post(
        &api,
        "POST /api/flows/{id}/runs",
        &[("id", "loops")],
        json!({"scope": {"by": "ids", "ids": ["m1"]}}),
    )?;
    let run = run["run"].as_str().unwrap_or_default().to_string();
    until(60.0, "the loops", || state_of(&api, &run) == "done")?;
    let forever = out_of(&run, "forever");
    assert_eq!(
        (
            forever["value"].clone(),
            forever["rounds"].clone(),
            forever["hit_limit"].clone()
        ),
        (json!(3), json!(3), json!(true)),
        "{forever}"
    );
    let upto = out_of(&run, "upto");
    assert_eq!(
        (upto["value"].clone(), upto["hit_limit"].clone()),
        (json!(4), json!(false)),
        "{upto}"
    );
    // the body says stop at 4 + 1 = 5: 9 and 10 never run
    assert_eq!(out_of(&run, "stops")["results"], json!([4, 5]));
    let got = items(&api, &run)?;
    let failed = |node: &str| {
        got.iter()
            .find(|i| i["node"] == json!(node))
            .map(|i| {
                (
                    i["state"].clone(),
                    i["error"].as_str().unwrap_or("").to_string(),
                )
            })
            .unwrap_or_default()
    };
    let (st, why) = failed("strict");
    assert!(
        st == json!("failed") && why.contains("after 2 rounds"),
        "{st} {why}"
    );
    let (st, why) = failed("bad");
    assert!(
        st == json!("failed") && why.contains("needs a list"),
        "{st} {why}"
    );
    // a body handed a value by the API, as a loop hands it
    let run = post(
        &api,
        "POST /api/flows/{id}/runs",
        &[("id", "add-one")],
        json!({"scope": {"by": "ids", "ids": ["m1"]}, "input": 41}),
    )?;
    let run = run["run"].as_str().unwrap_or_default().to_string();
    until(20.0, "the handed body", || state_of(&api, &run) == "done")?;
    assert_eq!(out_of(&run, "out")["value"], json!(42));
    // a slow "while true" loop, cancelled: the run ends cancelled, not after its 1000 rounds
    let slow = json!({"title": "Slow", "triggers": ["manual"],
        "nodes": [{"id": "start", "step": "flow.input", "params": {"value": 0}},
                  {"id": "forever", "step": "flow.repeat",
                   "params": {"flow": "add-one", "max_rounds": 1000, "wait_seconds": 0.2}}],
        "edges": [{"from": "start.value", "to": "forever.value"}]});
    post(&api, "PUT /api/flows/{id}", &[("id", "slow")], slow)?;
    let run = post(
        &api,
        "POST /api/flows/{id}/runs",
        &[("id", "slow")],
        json!({"scope": {"by": "ids", "ids": ["m1"]}}),
    )?;
    let run = run["run"].as_str().unwrap_or_default().to_string();
    until(10.0, "the slow loop going", || {
        items(&api, &run)
            .unwrap_or_default()
            .iter()
            .any(|i| i["state"] == json!("running"))
    })?;
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(state_of(&api, &run), "running", "{:?}", items(&api, &run));
    post(
        &api,
        "POST /api/flows/runs/{run}/cancel",
        &[("run", &run)],
        Value::Null,
    )?;
    until(15.0, "the cancelled loop", || {
        state_of(&api, &run) == "cancelled"
    })?;

    // a state machine (ADR-106): a Choice loop over a variable with a step as its Task, a Map over a flow, a failed
    // step caught as States.TaskFailed; then a machine that fails, put out rather than failing the node
    let asl = json!({"StartAt": "Init", "States": {
        "Init": {"Type": "Pass", "Assign": {"i": 0}, "Next": "Check"},
        "Check": {"Type": "Choice", "Choices": [{"Variable": "$i", "NumericGreaterThanEquals": 3, "Next": "Each"}],
                  "Default": "Add"},
        "Add": {"Type": "Task", "Resource": "fusion:step:math.expr", "Parameters": {"a.$": "$i", "expr": "a + 1"},
                "ResultPath": null, "Assign": {"i.$": "$.result"}, "Next": "Check"},
        "Each": {"Type": "Map", "ItemsPath": "$.list", "ResultPath": "$.plus", "Next": "Bad",
                 "ItemProcessor": {"StartAt": "One", "States": {"One": {"Type": "Task", "Resource": "fusion:flow:add-one", "End": true}}}},
        "Bad": {"Type": "Task", "Resource": "fusion:step:math.expr", "Parameters": {"expr": "nope +"}, "End": true,
                "Catch": [{"ErrorEquals": ["States.TaskFailed"], "ResultPath": "$.caught", "Next": "Done"}]},
        "Done": {"Type": "Pass", "Parameters": {"i.$": "$i", "plus.$": "$.plus", "error.$": "$.caught.Error"}, "End": true}}});
    let machine = json!({"title": "Machine", "triggers": ["manual"],
        "nodes": [{"id": "sm", "step": "flow.states", "params": {"definition": asl, "input": {"list": [1, 2]}}},
                  {"id": "jsonata", "step": "flow.states", "params": {"input": {"list": [1, 2]}, "definition":
                      {"QueryLanguage": "JSONata", "StartAt": "T", "States": {"T": {"Type": "Task",
                       "Resource": "fusion:step:math.expr", "End": true,
                       "Arguments": {"a": "{% $count($states.input.list) %}", "expr": "a * 10"},
                       "Output": {"n": "{% $states.result.result %}"}}}}}},
                  {"id": "distributed", "step": "flow.states", "params": {"input": {"xs": [{"expr": "2 * 3"}, {"expr": "nope +"}, {"expr": "1 + 1"}]}, "definition":
                      {"StartAt": "M", "States": {"M": {"Type": "Map", "ItemsPath": "$.xs", "ToleratedFailureCount": 1, "End": true,
                       "ItemProcessor": {"ProcessorConfig": {"Mode": "DISTRIBUTED", "ExecutionType": "EXPRESS"}, "StartAt": "E",
                         "States": {"E": {"Type": "Task", "Resource": "fusion:step:math.expr", "Parameters": {"expr.$": "$.expr"},
                           "ResultSelector": {"r.$": "$.result"}, "End": true}}}}}}}},
                  {"id": "fails", "step": "flow.states", "params": {"on_fail": "output", "definition":
                      {"StartAt": "F", "States": {"F": {"Type": "Fail", "Error": "Order.Failed", "Cause": "no stock"}}}}}]});
    post(&api, "PUT /api/flows/{id}", &[("id", "machine")], machine)?;
    let run = post(
        &api,
        "POST /api/flows/{id}/runs",
        &[("id", "machine")],
        json!({"scope": {"by": "ids", "ids": ["m1"]}}),
    )?;
    let run = run["run"].as_str().unwrap_or_default().to_string();
    until(60.0, "the state machine", || state_of(&api, &run) == "done")?;
    let sm = out_of(&run, "sm");
    assert_eq!(
        (sm["status"].clone(), sm["output"].clone()),
        (
            json!("SUCCEEDED"),
            json!({"i": 3, "plus": [2, 3], "error": "States.TaskFailed"})
        ),
        "{sm} {:?}",
        items(&api, &run)
    );
    assert_eq!(out_of(&run, "jsonata")["output"], json!({"n": 20}));
    // a Distributed Map: the item that failed is kept as its result, within ToleratedFailureCount
    let d = out_of(&run, "distributed")["output"].clone();
    assert_eq!(
        (d[0].clone(), d[2].clone()),
        (json!({"r": 6}), json!({"r": 2})),
        "{d}"
    );
    assert_eq!(d[1]["Status"], json!("FAILED"), "{d}");
    let fails = out_of(&run, "fails");
    assert_eq!(
        (
            fails["status"].clone(),
            fails["error"].clone(),
            fails["cause"].clone()
        ),
        (json!("FAILED"), json!("Order.Failed"), json!("no stock")),
        "{fails}"
    );
    // a resource nothing here runs is refused before anything runs
    let broken = json!({"title": "Broken machine", "triggers": ["manual"],
        "nodes": [{"id": "sm", "step": "flow.states", "params": {"definition":
            {"StartAt": "T", "States": {"T": {"Type": "Task", "Resource": "fusion:step:no.such", "End": true}}}}}]});
    post(
        &api,
        "PUT /api/flows/{id}",
        &[("id", "broken-machine")],
        broken,
    )?;
    let run = post(
        &api,
        "POST /api/flows/{id}/runs",
        &[("id", "broken-machine")],
        json!({"scope": {"by": "ids", "ids": ["m1"]}}),
    )?;
    let run = run["run"].as_str().unwrap_or_default().to_string();
    until(20.0, "the broken machine", || {
        items(&api, &run)
            .unwrap_or_default()
            .iter()
            .any(|i| i["state"] == json!("failed"))
    })?;
    let got = items(&api, &run)?;
    assert!(
        got[0]["error"]
            .as_str()
            .unwrap_or("")
            .contains("there's no step 'no.such'"),
        "{got:?}"
    );

    // a run with no resource (ADR-113): one item, the machine's input is what the run was handed
    let order = json!({"title": "Order", "triggers": ["manual"],
        "nodes": [{"id": "in", "step": "flow.input"},
                  {"id": "sm", "step": "flow.states", "params": {"definition":
                      {"StartAt": "P", "States": {"P": {"Type": "Pass",
                       "Parameters": {"total.$": "States.MathAdd($.qty, $.qty)", "who.$": "$.who"}, "End": true}}}}}],
        "edges": [{"from": "in.value", "to": "sm.input"}]});
    post(&api, "PUT /api/flows/{id}", &[("id", "order")], order)?;
    let run = post(
        &api,
        "POST /api/flows/{id}/runs",
        &[("id", "order")],
        json!({"scope": {"by": "none"}, "input": {"qty": 2, "who": "shop"}}),
    )?;
    let run = run["run"].as_str().unwrap_or_default().to_string();
    until(30.0, "the run with no resource", || {
        state_of(&api, &run) == "done"
    })?;
    let got = items(&api, &run)?;
    assert_eq!(got.len(), 2, "{got:?}");
    assert!(got.iter().all(|i| i["resource"] == json!(0)), "{got:?}");
    assert_eq!(
        out_of(&run, "sm")["output"],
        json!({"total": 4, "who": "shop"}),
        "{got:?}"
    );

    // a Task that waits for its token (.waitForTaskToken): its work runs, then it waits; the token comes back
    // through the API (Step Functions' own call shape) as its result, or as a failure the machine catches; a quiet
    // Task times out on HeartbeatSeconds; an answer to a token nobody waits for is refused
    let callback = json!({"title": "Callback", "triggers": ["manual"],
        "nodes": [{"id": "in", "step": "flow.input"},
                  {"id": "sm", "step": "flow.states", "params": {"on_fail": "output", "definition":
                      {"StartAt": "Ask", "States": {"Ask": {"Type": "Task",
                       "Resource": "fusion:step:control.pick.waitForTaskToken",
                       "Parameters": {"value.$": "$$.Task.Token", "path": ""},
                       "HeartbeatSecondsPath": "$.hb", "ResultPath": "$.answer",
                       "Catch": [{"ErrorEquals": ["Order.Rejected"], "ResultPath": "$.why", "Next": "Rejected"}],
                       "End": true},
                       "Rejected": {"Type": "Pass", "Parameters": {"rejected.$": "$.why.Cause"}, "End": true}}}}}],
        "edges": [{"from": "in.value", "to": "sm.input"}]});
    post(&api, "PUT /api/flows/{id}", &[("id", "callback")], callback)?;
    let waiting_token = |api: &Arc<Api>| -> Option<String> {
        get(api, "GET /api/states/tasks", &[], &[])
            .ok()
            .and_then(|v| v["tasks"].as_array().cloned())
            .and_then(|t| t.first().cloned())
            .and_then(|t| t["token"].as_str().map(str::to_string))
    };
    let start = |input: Value| -> Result<String> {
        let run = post(
            &api,
            "POST /api/flows/{id}/runs",
            &[("id", "callback")],
            json!({"scope": {"by": "none"}, "input": input}),
        )?;
        Ok(run["run"].as_str().unwrap_or_default().to_string())
    };
    let run = start(json!({"hb": 30, "order": 7}))?;
    let mut token = None;
    until(30.0, "a Task waiting for its token", || {
        token = waiting_token(&api);
        token.is_some()
    })?;
    let token = token.unwrap_or_default();
    post(
        &api,
        "POST /api/states/task-heartbeat",
        &[],
        json!({"taskToken": token}),
    )?;
    post(
        &api,
        "POST /api/states/task-success",
        &[],
        json!({"taskToken": token, "output": "{\"shipped\": true}"}),
    )?;
    until(30.0, "the answered Task", || state_of(&api, &run) == "done")?;
    assert_eq!(
        out_of(&run, "sm")["output"],
        json!({"hb": 30, "order": 7, "answer": {"shipped": true}})
    );
    let (status, v) = call(
        &api,
        "POST /api/states/task-success",
        &[],
        &[],
        json!({"taskToken": token, "output": {}}),
    );
    assert_eq!(
        (status, v["kind"].clone()),
        (404, json!("TaskDoesNotExist"))
    );

    let run = start(json!({"hb": 30}))?;
    let mut token = None;
    until(30.0, "a second waiting Task", || {
        token = waiting_token(&api);
        token.is_some()
    })?;
    post(
        &api,
        "POST /api/states/task-failure",
        &[],
        json!({"taskToken": token, "error": "Order.Rejected", "cause": "no stock"}),
    )?;
    until(30.0, "the rejected Task", || state_of(&api, &run) == "done")?;
    assert_eq!(
        out_of(&run, "sm")["output"],
        json!({"rejected": "no stock"})
    );

    let run = start(json!({"hb": 0.3}))?;
    until(30.0, "the quiet Task", || state_of(&api, &run) == "done")?;
    let sm = out_of(&run, "sm");
    assert_eq!(
        (sm["status"].clone(), sm["error"].clone()),
        (json!("FAILED"), json!("States.HeartbeatTimeout")),
        "{sm}"
    );
    assert_eq!(waiting_token(&api), None);

    // a person's approval: the run waits at flow.approve (pending, no worker held), the notification and Telegram
    // are told, an answer through the API wakes it and it goes on down the branch answered; a second answer is
    // refused; a timeout decides by itself; a request whose run was cancelled is withdrawn
    let gate = json!({"title": "Gate", "triggers": ["manual"],
    "nodes": [
        {"id": "ok", "step": "flow.approve", "params": {"title": "Send {file}?", "message": "from {flow}"}},
        {"id": "yes", "step": "files.inspect"},
        {"id": "no", "step": "meta.fs"}
    ],
    "edges": [{"from": "ok.approved", "to": "yes.go"}, {"from": "ok.rejected", "to": "no.go"}]});
    post(&api, "PUT /api/flows/{id}", &[("id", "gate")], gate)?;
    let run = post(
        &api,
        "POST /api/flows/{id}/runs",
        &[("id", "gate")],
        json!({"scope": {"by": "ids", "ids": ["m1", "m2"]}}),
    )?;
    let run = run["run"].as_str().unwrap_or_default().to_string();
    let mut waiting = Vec::new();
    until(20.0, "two approval requests", || {
        waiting = get(&api, "GET /api/approvals", &[], &[("state", "pending")])
            .map(|v| v["approvals"].as_array().cloned().unwrap_or_default())
            .unwrap_or_default();
        waiting.len() == 2
    })?;
    assert!(
        waiting[0]["title"]
            .as_str()
            .is_some_and(|t| t.starts_with("Send ") && t.ends_with('?')),
        "{waiting:?}"
    );
    assert_eq!(waiting[0]["message"], json!("from gate"));
    assert_eq!(state_of(&api, &run), "running");
    let ids: Vec<i64> = waiting.iter().filter_map(|a| a["id"].as_i64()).collect();
    // (the request is kept first, then told)
    until(10.0, "Telegram told of both", || {
        lock(&told.asked).len() == 2
    })?;
    let notes = fusion_reads::notify::get(&api)
        .map(|n| pycompat::to_json(&n.listing(50, None, false)))
        .unwrap_or_default();
    assert!(
        notes
            .to_string()
            .contains(&format!("/approvals?id={}", ids[0])),
        "no notification opens the request: {notes}"
    );
    let yes = post(
        &api,
        "POST /api/approvals/{id}/answer",
        &[("id", &ids[0].to_string())],
        json!({"approve": true, "note": "go"}),
    )?;
    assert_eq!(yes["approval"]["answered_by"], json!("you"));
    post(
        &api,
        "POST /api/approvals/{id}/answer",
        &[("id", &ids[1].to_string())],
        json!({"approve": false, "via": "telegram", "by": "@me (Telegram)"}),
    )?;
    let (status, said) = call(
        &api,
        "POST /api/approvals/{id}/answer",
        &[("id", &ids[1].to_string())],
        &[],
        json!({"approve": true}),
    );
    assert_eq!(status, 400, "{said}");
    assert!(
        said.to_string()
            .contains("already rejected by @me (Telegram)"),
        "{said}"
    );
    // woken at once: well before the node's own five-minute look
    until(20.0, "the gate run", || state_of(&api, &run) == "done")?;
    let got = items(&api, &run)?;
    let n = |node: &str, st: &str| {
        got.iter()
            .filter(|i| i["node"] == json!(node) && i["state"] == json!(st))
            .count()
    };
    assert_eq!(
        (
            n("ok", "done"),
            n("yes", "done"),
            n("yes", "skipped"),
            n("no", "done"),
            n("no", "skipped")
        ),
        (2, 1, 1, 1, 1),
        "{got:?}"
    );
    let rid = fusion_flow::RunId(run.clone());
    let mut answers: Vec<Value> = Vec::new();
    for i in got.iter().filter(|i| i["node"] == json!("ok")) {
        let v = runner
            .item_values(&rid, i["id"].as_i64().unwrap_or(0))
            .map_err(|e| fail(e.to_string()))?;
        answers.push(v["outputs"]["answer"].clone());
    }
    // in the order they were answered: ids[0] approved here, ids[1] rejected "in Telegram"
    answers.sort_by_key(|a| a["approval"].as_i64() != Some(ids[0]));
    assert_eq!(
        (
            answers[0]["approved"].clone(),
            answers[0]["note"].clone(),
            answers[1]["via"].clone()
        ),
        (json!(true), json!("go"), json!("telegram")),
        "{answers:?}"
    );
    assert_eq!(lock(&told.settled).len(), 2);

    let timed = json!({"title": "Timed", "triggers": ["manual"],
        "nodes": [{"id": "ok", "step": "flow.approve",
                   "params": {"timeout_minutes": 0.001, "on_timeout": "approve", "telegram": false}}]});
    post(&api, "PUT /api/flows/{id}", &[("id", "timed")], timed)?;
    let run = post(
        &api,
        "POST /api/flows/{id}/runs",
        &[("id", "timed")],
        json!({"scope": {"by": "ids", "ids": ["m1"]}}),
    )?;
    let run = run["run"].as_str().unwrap_or_default().to_string();
    until(20.0, "the timed run", || state_of(&api, &run) == "done")?;
    let decided = get(&api, "GET /api/approvals", &[], &[("state", "approved")])?;
    assert!(
        decided["approvals"].as_array().is_some_and(|l| l
            .iter()
            .any(|a| a["run"] == json!(run) && a["answered_by"] == json!("timeout"))),
        "{decided}"
    );
    assert_eq!(
        lock(&told.asked).len(),
        2,
        "telegram: false asks only in the app"
    );

    let run = post(
        &api,
        "POST /api/flows/{id}/runs",
        &[("id", "gate")],
        json!({"scope": {"by": "ids", "ids": ["m1"]}}),
    )?;
    let run = run["run"].as_str().unwrap_or_default().to_string();
    let mut asked = 0;
    until(20.0, "the third request", || {
        asked = get(&api, "GET /api/approvals", &[], &[("state", "pending")])
            .ok()
            .and_then(|v| v["approvals"][0]["id"].as_i64())
            .unwrap_or(0);
        asked > 0
    })?;
    post(
        &api,
        "POST /api/flows/runs/{run}/cancel",
        &[("run", &run)],
        json!({}),
    )?;
    until(20.0, "the cancelled run", || {
        state_of(&api, &run) == "cancelled"
    })?;
    let (status, said) = call(
        &api,
        "POST /api/approvals/{id}/answer",
        &[("id", &asked.to_string())],
        &[],
        json!({"approve": true}),
    );
    assert_eq!(status, 400, "{said}");
    assert!(said.to_string().contains("withdrawn"), "{said}");
    let one = get(
        &api,
        "GET /api/approvals/{id}",
        &[("id", &asked.to_string())],
        &[],
    )?;
    assert_eq!(one["approval"]["state"], json!("withdrawn"));

    // transcription's stages as nodes (ADR-061), on the fixture's 105 s recording: decoded, measured, denoised, its
    // pauses found and cut (the map back to the recording's clock kept), lifted, Silero's speech; whisper too when
    // FUSION_TEST_WHISPER_MODEL names a ggml model
    let whisper = std::env::var("FUSION_TEST_WHISPER_MODEL")
        .ok()
        .filter(|m| !m.is_empty());
    let mut nodes = vec![
        json!({"id": "decode", "step": "audio.decode"}),
        json!({"id": "measure", "step": "audio.measure"}),
        json!({"id": "print", "step": "audio.print"}),
        json!({"id": "check", "step": "audio.speech_check"}),
        json!({"id": "denoise", "step": "audio.denoise"}),
        json!({"id": "pauses", "step": "audio.silence"}),
        json!({"id": "cut", "step": "audio.cut"}),
        json!({"id": "level", "step": "audio.level"}),
        json!({"id": "vad", "step": "audio.vad"}),
    ];
    let mut edges = vec![
        json!({"from": "decode.audio", "to": "measure.audio"}),
        json!({"from": "decode.audio", "to": "print.audio"}),
        json!({"from": "decode.audio", "to": "check.audio"}),
        json!({"from": "decode.audio", "to": "denoise.audio"}),
        json!({"from": "denoise.audio", "to": "pauses.audio"}),
        json!({"from": "denoise.audio", "to": "cut.audio"}),
        json!({"from": "pauses.spans", "to": "cut.spans"}),
        json!({"from": "cut.audio", "to": "level.audio"}),
        json!({"from": "level.audio", "to": "vad.audio"}),
    ];
    if let Some(m) = &whisper {
        nodes.push(json!({"id": "whisper", "step": "asr.whisper", "params": {"model": m, "language": "en"}}));
        edges.push(json!({"from": "level.audio", "to": "whisper.audio"}));
        edges.push(json!({"from": "vad.spans", "to": "whisper.spans"}));
    }
    // whisper on other machines (ADR-134): a node, and a pool whose first machine is taken back
    let far = Arc::new(Far::default());
    fusion_sandbox::set_remote(Some(far.clone()));
    fusion_sandbox::set_pools(Some(far.clone()));
    // and wherever there's room (ADR-169): this machine is busy, the first node naps, the second does it
    fusion_sandbox::spread::set_here_free(Some(Arc::new(|| false)));
    let model = home.join("stand-in.bin");
    std::fs::write(&model, "a model").map_err(|e| fail(e.to_string()))?;
    let model = whisper
        .clone()
        .unwrap_or_else(|| model.to_string_lossy().into_owned());
    for (id, at) in [
        ("away", "node:GPU"),
        ("rented", "pool:gpu"),
        ("spread", "spread"),
    ] {
        nodes.push(json!({"id": id, "step": "asr.whisper",
            "params": {"model": model, "language": "en", "run_on": at}}));
        edges.push(json!({"from": "level.audio", "to": format!("{id}.audio")}));
        edges.push(json!({"from": "vad.spans", "to": format!("{id}.spans")}));
    }
    let stages = json!({"title": "Stages", "triggers": ["manual"], "nodes": nodes, "edges": edges});
    post(&api, "PUT /api/flows/{id}", &[("id", "stages")], stages)?;
    let run = post(
        &api,
        "POST /api/flows/{id}/runs",
        &[("id", "stages")],
        json!({"scope": {"by": "ids", "ids": ["m1"]}}),
    )?;
    let run = run["run"].as_str().unwrap_or_default().to_string();
    until(300.0, "the stages run", || state_of(&api, &run) == "done")?;
    let got = items(&api, &run)?;
    let rid = fusion_flow::RunId(run.clone());
    let out = |node: &str| -> Value {
        got.iter()
            .find(|i| i["node"] == json!(node))
            .and_then(|i| runner.item_values(&rid, i["id"].as_i64().unwrap_or(0)).ok())
            .map(|v| v["outputs"].clone())
            .unwrap_or(Value::Null)
    };
    let failed: Vec<&Value> = got
        .iter()
        .filter(|i| i["state"] != json!("done") && i["state"] != json!("cached"))
        .collect();
    assert!(failed.is_empty(), "{failed:?}");
    let decoded = out("decode")["audio"].clone();
    assert!(
        decoded["seconds"].as_f64().unwrap_or(0.0) > 100.0,
        "{decoded}"
    );
    assert!(decoded.get("map").is_none(), "{decoded}");
    assert!(
        out("measure")["facts"]["noise_floor_db"].is_number(),
        "{}",
        out("measure")
    );
    assert!(
        !out("pauses")["spans"]["spans"]
            .as_array()
            .is_none_or(Vec::is_empty),
        "{}",
        out("pauses")
    );
    let kept = out("cut")["audio"].clone();
    assert!(
        kept["map"].as_array().is_some_and(|m| !m.is_empty()),
        "{kept}"
    );
    assert!(
        kept["seconds"].as_f64().unwrap_or(0.0) <= decoded["seconds"].as_f64().unwrap_or(0.0),
        "{kept}"
    );
    assert_eq!(out("level")["audio"]["map"], kept["map"]);
    assert!(out("vad")["spans"]["spans"].is_array(), "{}", out("vad"));
    assert!(
        out("check")["facts"].get("category").is_some(),
        "{}",
        out("check")
    );
    assert!(!out("print")["print"].is_null());
    assert!(
        count(&api, "SELECT COUNT(*) FROM derivatives WHERE kind = 'pcm'")? >= 4,
        "the stages' audio is kept"
    );
    if whisper.is_some() {
        let lines = out("whisper")["transcript"]["lines"].clone();
        assert!(lines.as_array().is_some_and(|l| !l.is_empty()), "{lines}");
        assert!(
            count(
                &api,
                "SELECT COUNT(*) FROM resource_text WHERE kind = 'speech'"
            )? > 0
        );
    }

    // what came back from the other machines, on the recording's clock and kept as text
    for id in ["away", "rented", "spread"] {
        let lines = out(id)["transcript"]["lines"].clone();
        assert!(
            lines.as_array().is_some_and(|l| !l.is_empty()),
            "{id}: {lines}"
        );
        if whisper.is_some() {
            assert_eq!(lines, out("whisper")["transcript"]["lines"], "{id}");
        } else {
            let first = kept["map"][0][0].as_f64().unwrap_or(-1.0);
            assert_eq!(lines[0]["text"], json!("hello from there"));
            assert!(
                lines[0]["t0"].as_f64().is_some_and(|t| t >= first),
                "{lines}"
            );
        }
    }
    assert!(
        count(
            &api,
            "SELECT COUNT(*) FROM resource_text WHERE kind = 'speech'"
        )? > 0
    );
    let mut went = far.went.lock().map(|w| w.clone()).unwrap_or_default();
    went.sort();
    assert_eq!(
        went,
        ["BOX", "GPU", "NAP", "POOL-1", "POOL-2"],
        "the pool's run went again, and the spread one to the next node"
    );
    fusion_sandbox::set_remote(None);
    fusion_sandbox::set_pools(None);
    fusion_sandbox::spread::set_here_free(None);

    // webhooks (ADR-062): a call with the hook's token starts a run named for the hook; another lets the items waiting
    // at a hook.wait step go on with the call's body; off, deleted and old tokens refused
    let hook_call = |id: &str, headers: &[(&str, &str)], body: Value| -> (u16, Value) {
        let req = Request {
            method: "POST".into(),
            params: [("id".to_string(), id.to_string())].into_iter().collect(),
            headers: headers
                .iter()
                .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
                .collect(),
            body: body.to_string().into_bytes(),
            ..Request::default()
        };
        let reply = match fusion_reads::api::handle(&api, "POST /hooks/{id}", &req) {
            Ok(r) => r,
            Err(e) => fusion_reads::api::failure(&e, ""),
        };
        let json = match &reply {
            Reply::Json { body, .. } => pycompat::to_json(body),
            _ => Value::Null,
        };
        (reply.status(), json)
    };
    let (status, made) = call(
        &api,
        "POST /api/hooks",
        &[],
        &[],
        json!({"flow": "sub", "title": "From the scanner"}),
    );
    assert_eq!(status, 201, "{made}");
    let id = made["hook"]["id"].as_str().unwrap_or_default().to_string();
    let token = made["token"].as_str().unwrap_or_default().to_string();
    assert_eq!(made["hook"]["path"], json!(format!("/hooks/{id}")));
    assert!(
        home.join(crate::hooks::SECRETS).is_file(),
        "the token is kept"
    );
    assert!(
        !std::fs::read_to_string(home.join(crate::hooks::FILE))
            .unwrap_or_default()
            .contains(&token),
        "hooks.json holds no token"
    );
    let bearer = format!("Bearer {token}");
    let (status, _) = hook_call(&id, &[("authorization", "Bearer nope")], json!({}));
    assert_eq!(status, 401);
    let (status, _) = hook_call("hnothere", &[("authorization", &bearer)], json!({}));
    assert_eq!(status, 401, "an unknown hook answers as a wrong token");
    let (status, started) = hook_call(
        &id,
        &[("authorization", &bearer)],
        json!({"ids": ["m1", "m2"]}),
    );
    assert_eq!(status, 202, "{started}");
    let run = started["run"].as_str().unwrap_or_default().to_string();
    until(20.0, "the hook's run", || state_of(&api, &run) == "done")?;
    let info = get(&api, "GET /api/flows/runs/{run}", &[("run", &run)], &[])?;
    assert_eq!(info["run"]["trigger"], json!(format!("hook:{id}")));
    let stats = get(
        &api,
        "GET /api/flows/runs/{run}/steps",
        &[("run", &run)],
        &[],
    )?;
    assert_eq!(stats["steps"][0]["node"], json!("fs"), "{stats}");
    assert_eq!(stats["steps"][0]["items"], json!(2), "{stats}");
    assert_eq!(stats["steps"][0]["timed"], json!(2), "{stats}");
    assert!(
        items(&api, &run)?
            .iter()
            .all(|i| i["started"].as_f64().is_some())
    );
    let one = get(&api, "GET /api/hooks/{id}", &[("id", &id)], &[])?;
    assert_eq!(one["recent"].as_array().map(Vec::len), Some(1), "{one}");
    assert_eq!(one["last"]["status"], json!(202));
    assert_eq!(one["last"]["run"], json!(run));
    // a new token: the old one stops working
    let fresh = post(
        &api,
        "POST /api/hooks/{id}/token",
        &[("id", &id)],
        json!({}),
    )?;
    let fresh = fresh["token"].as_str().unwrap_or_default().to_string();
    assert_ne!(fresh, token);
    let (status, _) = hook_call(&id, &[("authorization", &bearer)], json!({}));
    assert_eq!(status, 401);
    let shown = get(&api, "GET /api/hooks/{id}/token", &[("id", &id)], &[])?;
    assert_eq!(shown["token"], json!(fresh));
    // off: 403; deleted: 401
    post(
        &api,
        "PATCH /api/hooks/{id}",
        &[("id", &id)],
        json!({"enabled": false}),
    )?;
    let (status, _) = hook_call(&id, &[("x-fusion-hook-token", &fresh)], json!({}));
    assert_eq!(status, 403);
    post(&api, "DELETE /api/hooks/{id}", &[("id", &id)], Value::Null)?;
    let (status, _) = hook_call(&id, &[("x-fusion-hook-token", &fresh)], json!({}));
    assert_eq!(status, 401);

    // resume: a run waits at hook.wait until its hook is called, then goes on with the call's body
    let waits = |hook: &str| {
        json!({"title": "Waits", "triggers": ["manual"], "nodes": [
            {"id": "w", "step": "hook.wait", "params": {"hook": hook}},
            {"id": "after", "step": "meta.fs"}],
            "edges": [{"from": "w.payload", "to": "after.go"}]})
    };
    post(
        &api,
        "PUT /api/flows/{id}",
        &[("id", "waits")],
        waits("later"),
    )?;
    let (status, made) = call(
        &api,
        "POST /api/hooks",
        &[],
        &[],
        json!({"flow": "waits", "action": "resume"}),
    );
    assert_eq!(status, 201, "{made}");
    let rid_hook = made["hook"]["id"].as_str().unwrap_or_default().to_string();
    let rtoken = made["token"].as_str().unwrap_or_default().to_string();
    post(
        &api,
        "PUT /api/flows/{id}",
        &[("id", "waits")],
        waits(&rid_hook),
    )?;
    let (status, none) = hook_call(&rid_hook, &[("x-fusion-hook-token", &rtoken)], json!({}));
    assert_eq!(status, 409, "nothing waits yet: {none}");
    let run = post(
        &api,
        "POST /api/flows/{id}/runs",
        &[("id", "waits")],
        json!({"scope": {"by": "ids", "ids": ["m1"]}}),
    )?;
    let run = run["run"].as_str().unwrap_or_default().to_string();
    until(20.0, "the item to wait for its hook", || {
        items(&api, &run).is_ok_and(|its| {
            its.iter()
                .any(|i| i["node"] == json!("w") && i["state"] == json!("retry"))
        })
    })?;
    assert_eq!(state_of(&api, &run), "running");
    let (status, resumed) = hook_call(
        &rid_hook,
        &[("x-fusion-hook-token", &rtoken)],
        json!({"note": "go"}),
    );
    assert_eq!(status, 200, "{resumed}");
    assert_eq!(resumed["items"].as_array().map(Vec::len), Some(1));
    until(20.0, "the resumed run", || state_of(&api, &run) == "done")?;
    let its = items(&api, &run)?;
    let w = its
        .iter()
        .find(|i| i["node"] == json!("w"))
        .and_then(|i| i["id"].as_i64())
        .unwrap_or(0);
    let v = runner
        .item_values(&fusion_flow::RunId(run.clone()), w)
        .map_err(|e| fail(e.to_string()))?;
    assert_eq!(v["outputs"]["payload"], json!({"note": "go"}), "{v}");
    assert!(
        its.iter()
            .any(|i| i["node"] == json!("after") && i["state"] == json!("done")),
        "{its:?}"
    );

    // more calls than the hook takes in a minute (the two above count): 429, saying when to try again
    post(
        &api,
        "PATCH /api/hooks/{id}",
        &[("id", &rid_hook)],
        json!({"per_minute": 3}),
    )?;
    let auth = [("x-fusion-hook-token", rtoken.as_str())];
    let (status, _) = hook_call(&rid_hook, &auth, json!({}));
    assert_eq!(status, 409, "the third is taken (nothing waits)");
    let (status, _) = hook_call(&rid_hook, &auth, json!({}));
    assert_eq!(status, 429);

    // a time limit on the wait: the item fails, or goes on along `late`
    let limited = |on: &str| {
        json!({"title": "Waits a little", "triggers": ["manual"], "nodes": [
            {"id": "w", "step": "hook.wait",
             "params": {"hook": rid_hook, "timeout_minutes": 0.001, "on_timeout": on}},
            {"id": "after", "step": "meta.fs"}],
            "edges": [{"from": "w.late", "to": "after.go"}]})
    };
    for (on, waited, then) in [("fail", "failed", "skipped"), ("go_on", "done", "done")] {
        post(
            &api,
            "PUT /api/flows/{id}",
            &[("id", "waits-little")],
            limited(on),
        )?;
        let run = post(
            &api,
            "POST /api/flows/{id}/runs",
            &[("id", "waits-little")],
            json!({"scope": {"by": "ids", "ids": ["m1"]}}),
        )?;
        let run = run["run"].as_str().unwrap_or_default().to_string();
        until(20.0, "the wait's time to be up", || {
            !matches!(state_of(&api, &run).as_str(), "running" | "queued" | "")
        })?;
        let its = items(&api, &run)?;
        let state = |node: &str| {
            its.iter()
                .find(|i| i["node"] == json!(node))
                .map(|i| i["state"].clone())
        };
        assert_eq!(state("w"), Some(json!(waited)), "{on}: {its:?}");
        if then == "done" {
            assert_eq!(state("after"), Some(json!(then)), "{on}: {its:?}");
        } else {
            assert_ne!(state("after"), Some(json!("done")), "{on}: {its:?}");
        }
    }

    // flows.json
    let s = get(&api, "GET /api/flows/settings", &[], &[])?;
    assert_eq!(
        (s["settings"]["enabled"].clone(), s["running"].clone()),
        (json!(true), json!(true))
    );
    let s = post(
        &api,
        "PUT /api/flows/settings",
        &[],
        json!({"gpu_with_whisper": true}),
    )?;
    assert_eq!(s["settings"]["gpu_with_whisper"], json!(true));

    // the engine's events went to the app's bus
    assert!(lock(&host.events).iter().any(|e| e["type"] == "flow.run"));
    fusion_flow::set_runner(None);
    rt.block_on(runner.stop(Duration::from_secs(5)));
    Ok(())
}

/// Pretend other machines: the node `GPU`, and a pool whose first machine is taken back under its run. With a real
/// model they do the real work; else they answer with a line.
#[derive(Default)]
struct Far {
    went: std::sync::Mutex<Vec<String>>,
    started: std::sync::atomic::AtomicU32,
}

impl fusion_sandbox::Remote for Far {
    fn exec(&self, _: &str) -> std::result::Result<Arc<dyn fusion_sandbox::Exec>, String> {
        Err("no sandboxes there".into())
    }
    fn machines(&self) -> Vec<fusion_sandbox::Machine> {
        Vec::new()
    }
    fn manage(&self, _: &str, _: &str, _: &str, _: usize) -> std::result::Result<Value, String> {
        Err("no sandboxes there".into())
    }
    fn step_machines(&self, _: &str) -> Vec<fusion_sandbox::native::StepMachine> {
        ["BOX", "NAP"]
            .map(|id| fusion_sandbox::native::StepMachine {
                machine: fusion_sandbox::Machine {
                    place: format!("node:{id}"),
                    name: id.into(),
                    ready: true,
                    note: String::new(),
                },
                gpu: id == "NAP",
            })
            .into()
    }
    fn run_step<'a>(
        &'a self,
        node: &'a str,
        task: &'a fusion_sandbox::native::Task,
    ) -> fusion_sandbox::native::TaskFuture<'a> {
        use fusion_sandbox::native::{Order, TaskError, Worker};
        Box::pin(async move {
            if let Ok(mut w) = self.went.lock() {
                w.push(node.to_string());
            }
            if node == "POOL-1" || node == "NAP" {
                return Err(TaskError::away("the link dropped"));
            }
            let (kind, version) = (task.kind.as_str(), task.version);
            if !crate::away::Steps
                .offers()
                .contains(&(kind.into(), version))
            {
                return Err(TaskError::cant(format!("no {kind}@{version}")));
            }
            let named: Vec<(&str, bool)> = task
                .files
                .iter()
                .map(|f| (f.name.as_str(), f.keep))
                .collect();
            assert_eq!(named, [("audio", false), ("model", true)]);
            // nothing of the catalogue, not even where things are here
            assert!(!task.params.to_string().contains("resource"));
            assert_eq!(task.params["model"], json!(""));
            if std::env::var("FUSION_TEST_WHISPER_MODEL").is_ok_and(|m| !m.is_empty()) {
                let order = Order {
                    kind: task.kind.clone(),
                    params: task.params.clone(),
                    files: task
                        .files
                        .iter()
                        .map(|f| (f.name.clone(), f.path.clone()))
                        .collect(),
                };
                return tokio::task::spawn_blocking(move || {
                    crate::away::Steps.run(&order, &Arc::default())
                })
                .await
                .unwrap_or_else(|e| Err(TaskError::failed(e.to_string())));
            }
            Ok(json!([[0.5, [[0.0, 1.0, "hello from there"]]]]))
        })
    }
}

impl fusion_sandbox::Pools for Far {
    fn acquire<'a>(&'a self, _: &'a str, _: &'a str) -> fusion_sandbox::LeaseFuture<'a> {
        Box::pin(async { Err("not a sandbox".into()) })
    }
    fn acquire_step<'a>(
        &'a self,
        pool: &'a str,
        _: &'a str,
        kind: &'a str,
    ) -> fusion_sandbox::LeaseFuture<'a> {
        Box::pin(async move {
            assert_eq!((pool, kind), ("gpu", "asr.whisper"));
            let n = self
                .started
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
                + 1;
            Ok(fusion_sandbox::Lease {
                node: format!("POOL-{n}"),
                guard: Box::new(()),
            })
        })
    }
    fn machines(&self) -> Vec<fusion_sandbox::Machine> {
        Vec::new()
    }
    fn lost<'a>(&'a self, node: &'a str) -> fusion_sandbox::LostFuture<'a> {
        Box::pin(async move { node == "POOL-1" })
    }
}
