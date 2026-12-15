//! The Datasets page's viewer routes (`crate::edit`): rows added by hand and imported, found by words, kind and what
//! made them, stats, a draft's row edited in place, rows moved between splits, a version as JSON Lines.

use std::sync::Arc;

use fusion_config::Result;
use fusion_reads::api::{Api, Reply, Request};
use serde_json::{Value, json};

use super::{call, fail, fixture};
use crate::edit::{bad_json, row_from, split_for};

fn raw(
    api: &Arc<Api>,
    route: &str,
    params: &[(&str, &str)],
    query: &[(&str, &str)],
) -> (u16, String, Vec<(String, String)>) {
    let req = Request {
        method: "GET".into(),
        params: params
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect(),
        query: query
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect(),
        ..Request::default()
    };
    match fusion_reads::api::handle(api, route, &req) {
        Ok(Reply::Raw {
            status,
            headers,
            body,
        }) => (status, String::from_utf8_lossy(&body).into_owned(), headers),
        Ok(other) => (other.status(), String::new(), Vec::new()),
        Err(e) => (
            fusion_reads::api::failure(&e, "").status(),
            e.message,
            Vec::new(),
        ),
    }
}

fn rows(api: &Arc<Api>, query: &[(&str, &str)]) -> (u16, Value) {
    call(
        api,
        "GET /api/datasets/{id}/versions/{v}/rows",
        &[("id", "tools"), ("v", "1")],
        query,
        "",
    )
}

#[test]
fn rows_from_the_page() {
    let (r, split) = row_from(&json!({"type": "tool_call", "prompt": "find the beach pictures",
        "answer": {"name": "search_pictures", "arguments": {"q": "beach"}}, "format": "hermes_json"}))
    .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(r.kind, "tool_call");
    assert_eq!(r.input, "find the beach pictures");
    assert_eq!(
        serde_json::from_str::<Value>(&r.output).ok(),
        Some(json!({"name": "search_pictures", "arguments": {"q": "beach"}}))
    );
    assert_eq!(r.data, json!({"format": "hermes_json"}));
    assert_eq!(split, None);
    assert!(
        row_from(&json!({"kind": "pair"})).is_err(),
        "no input and no output"
    );
    assert!(row_from(&json!({"input": "a", "split": "dev"})).is_err());
    assert_eq!(
        row_from(&json!({"input": "a"}))
            .map(|r| r.0.kind)
            .ok()
            .as_deref(),
        Some("pair")
    );
    assert!(bad_json("{\"name\": "));
    assert!(!bad_json("{\"name\": 1}"));
    assert!(!bad_json("plain words"));
    let d = "00ff";
    assert_eq!(split_for(d), "train");
    assert_eq!(split_for("ee00"), "test");
    assert_eq!(split_for("d0aa"), "validation");
}

#[test]
fn the_viewer_routes() -> Result<()> {
    let h = fixture("viewer")?;
    let api = &h.api;
    let (s, b) = call(
        api,
        "POST /api/datasets",
        &[],
        &[],
        r#"{"slug": "tools", "title": "Finding my pictures"}"#,
    );
    assert_eq!(s, 200, "{b}");

    // written by hand, then imported (the prototype's prompt/answer/type names too)
    let (s, b) = call(api, "POST /api/datasets/{id}/rows", &[("id", "tools")], &[], &json!({"rows": [
        {"kind": "tool_call", "input": "find the beach pictures", "output": "{\"name\": \"search_pictures\", \"arguments\": {\"q\": \"beach\"}}", "split": "train"},
        {"kind": "escalation", "input": "delete every picture I'm not in", "output": "{\"action\": \"escalate\", \"reason\": \"bulk delete\"}", "split": "test"},
    ]}).to_string());
    assert_eq!(
        (s, b["version"].clone(), b["added"].clone()),
        (200, json!(1), json!(2)),
        "{b}"
    );
    let (s, b) = call(api, "POST /api/datasets/{id}/rows", &[("id", "tools")], &[], &json!({"made": "import", "state": "review", "rows": [
        {"type": "tool_call", "prompt": "pictures near Lahore", "answer": "{\"name\": \"nearby_pictures\""},
        {"kind": "tool_call", "input": "find the beach pictures", "output": "{\"name\": \"search_pictures\", \"arguments\": {\"q\": \"beach\"}}", "split": "train"},
    ]}).to_string());
    assert_eq!(
        (s, b["added"].clone(), b["already"].clone()),
        (200, json!(1), json!(1)),
        "{b}"
    );
    let (s, b) = call(
        api,
        "POST /api/datasets/{id}/rows",
        &[("id", "tools")],
        &[],
        r#"{"made": "somewhere", "rows": [{"input": "a"}]}"#,
    );
    assert_eq!(s, 400, "{b}");
    let (s, b) = call(
        api,
        "POST /api/datasets/{id}/rows",
        &[("id", "tools")],
        &[],
        r#"{"rows": [{"input": "a"}, {"kind": "x"}]}"#,
    );
    assert_eq!(s, 400, "{b}");
    assert!(b.to_string().contains("row 2"), "{b}");

    // found
    let (s, b) = rows(api, &[]);
    assert_eq!((s, b["total"].clone()), (200, json!(3)), "{b}");
    let (_, b) = rows(api, &[("q", "BEACH")]);
    assert_eq!(b["total"], json!(1), "{b}");
    let (_, b) = rows(api, &[("q", "100%_")]);
    assert_eq!(
        b["total"],
        json!(0),
        "LIKE's wildcards are taken as written: {b}"
    );
    let (_, b) = rows(api, &[("kind", "escalation")]);
    assert_eq!(
        b["rows"][0]["input"],
        json!("delete every picture I'm not in")
    );
    let (_, b) = rows(api, &[("made", "import")]);
    assert_eq!(b["total"], json!(1), "{b}");
    assert_eq!(b["rows"][0]["state"], json!("review"));
    let (_, b) = rows(api, &[("made", "hand"), ("state", "kept")]);
    assert_eq!(b["total"], json!(2), "{b}");
    let (_, b) = rows(api, &[("made", "flow")]);
    assert_eq!(b["total"], json!(0), "{b}");
    let (s, _) = rows(api, &[("made", "magic")]);
    assert_eq!(s, 400);

    // stats
    let (s, b) = call(
        api,
        "GET /api/datasets/{id}/versions/{v}/stats",
        &[("id", "tools"), ("v", "1")],
        &[],
        "",
    );
    assert_eq!(s, 200, "{b}");
    let st = &b["stats"];
    assert_eq!(st["rows"], json!(3));
    assert_eq!(st["states"], json!({"kept": 2, "review": 1}));
    assert_eq!(st["kinds"][0], json!({"kind": "tool_call", "rows": 2}));
    assert_eq!(st["splits"], json!({"test": 1, "train": 1}));
    assert_eq!(st["made"], json!({"hand": 2, "import": 1}));
    assert_eq!(st["bad_json"], json!(1));

    // edited in place: same seq, split and state; the decision says what it was
    let (_, b) = rows(api, &[("q", "beach")]);
    let old = b["rows"][0].clone();
    let (s, b) = call(
        api,
        "PATCH /api/datasets/{id}/rows/{row}",
        &[
            ("id", "tools"),
            ("row", old["digest"].as_str().unwrap_or("")),
        ],
        &[],
        r#"{"input": "find the pictures from the beach trip"}"#,
    );
    assert_eq!(s, 200, "{b}");
    let new = &b["row"];
    assert_ne!(new["digest"], old["digest"]);
    for k in ["seq", "split", "state", "kind", "output"] {
        assert_eq!(new[k], old[k], "{k}");
    }
    assert_eq!(new["source"]["steps"], json!(["hand", "edit"]));
    let (_, b) = rows(api, &[]);
    assert_eq!(
        b["total"],
        json!(3),
        "an edit replaces, it doesn't add: {b}"
    );
    let (_, b) = call(
        api,
        "GET /api/datasets/{id}/decisions",
        &[("id", "tools")],
        &[],
        "",
    );
    assert_eq!(b["decisions"][0]["decision"], json!("edit"), "{b}");
    assert_eq!(b["decisions"][0]["by"], json!("owner"), "{b}");
    // an app's edit over MCP (ADR-127) is the app's decision, and the row waits for the owner's review again
    let (s, b) = call(
        api,
        "PATCH /api/datasets/{id}/rows/{row}",
        &[
            ("id", "tools"),
            ("row", new["digest"].as_str().unwrap_or("")),
        ],
        &[],
        r#"{"input": "find every picture from the beach trip", "app": "ChatGPT"}"#,
    );
    assert_eq!(s, 200, "{b}");
    assert_eq!(b["row"]["state"], json!("review"), "{b}");
    assert_eq!(
        b["row"]["note"],
        json!("changed by app:ChatGPT: keep or drop it")
    );
    let new = b["row"].clone();
    let (_, b) = call(
        api,
        "GET /api/datasets/{id}/decisions",
        &[("id", "tools")],
        &[],
        "",
    );
    assert_eq!(b["decisions"][0]["by"], json!("app:ChatGPT"), "{b}");
    let (s, b) = call(
        api,
        "POST /api/datasets/{id}/review",
        &[("id", "tools")],
        &[],
        &json!({"decisions": [{"row": new["digest"], "keep": true}]}).to_string(),
    );
    assert_eq!(s, 200, "{b}");
    // an edit that makes it the same as another row of the version is refused
    let (_, b) = rows(api, &[("kind", "escalation")]);
    let esc = b["rows"][0]["digest"].as_str().unwrap_or("").to_string();
    let (s, b) = call(
        api,
        "PATCH /api/datasets/{id}/rows/{row}",
        &[("id", "tools"), ("row", &esc)],
        &[],
        &json!({"kind": new["kind"], "input": new["input"], "output": new["output"]}).to_string(),
    );
    assert_eq!(s, 409, "{b}");
    let (s, _) = call(
        api,
        "PATCH /api/datasets/{id}/rows/{row}",
        &[("id", "tools"), ("row", "nope")],
        &[],
        r#"{"input": "x"}"#,
    );
    assert_eq!(s, 404);

    // moved between splits
    let (s, b) = call(
        api,
        "POST /api/datasets/{id}/split",
        &[("id", "tools")],
        &[],
        &json!({"rows": [esc], "split": "validation"}).to_string(),
    );
    assert_eq!((s, b["moved"].clone()), (200, json!(1)), "{b}");
    let (s, _) = call(
        api,
        "POST /api/datasets/{id}/split",
        &[("id", "tools")],
        &[],
        &json!({"rows": [esc], "split": "dev"}).to_string(),
    );
    assert_eq!(s, 400);

    // as JSON Lines: the draft's, named as a draft; the filter holds
    let (s, text, headers) = raw(
        api,
        "GET /api/datasets/{id}/versions/{v}/jsonl",
        &[("id", "tools"), ("v", "1")],
        &[("state", "kept")],
    );
    assert_eq!(s, 200, "{text}");
    let lines: Vec<Value> = text
        .lines()
        .map(|l| serde_json::from_str(l).unwrap_or(Value::Null))
        .collect();
    assert_eq!(lines.len(), 2, "{text}");
    assert!(
        lines
            .iter()
            .all(|l| l["state"] == json!("kept") && l["kind"].is_string()),
        "{text}"
    );
    assert!(
        headers
            .iter()
            .any(|(k, v)| k == "Content-Disposition" && v.contains("tools-v1-draft.jsonl")),
        "{headers:?}"
    );

    // frozen: edits and moves are refused, rows go into a new draft
    let (s, b) = call(
        api,
        "POST /api/datasets/{id}/versions/{v}/freeze",
        &[("id", "tools"), ("v", "1")],
        &[],
        r#"{"drop_waiting": true}"#,
    );
    assert_eq!(s, 200, "{b}");
    let (s, _) = call(
        api,
        "PATCH /api/datasets/{id}/rows/{row}",
        &[("id", "tools"), ("row", &esc)],
        &[],
        r#"{"input": "x"}"#,
    );
    assert_eq!(s, 403);
    let (s, _) = call(
        api,
        "POST /api/datasets/{id}/split",
        &[("id", "tools")],
        &[],
        &json!({"rows": [esc], "split": "train"}).to_string(),
    );
    assert_eq!(s, 403);
    let (s, b) = call(
        api,
        "POST /api/datasets/{id}/rows",
        &[("id", "tools")],
        &[],
        r#"{"rows": [{"input": "one more", "output": "ok"}]}"#,
    );
    assert_eq!((s, b["version"].clone()), (200, json!(2)), "{b}");
    let (_, _, headers) = raw(
        api,
        "GET /api/datasets/{id}/versions/{v}/jsonl",
        &[("id", "tools"), ("v", "1")],
        &[],
    );
    if !headers
        .iter()
        .any(|(k, v)| k == "Content-Disposition" && v.contains("tools-v1.jsonl"))
    {
        return Err(fail(format!(
            "a frozen version's file isn't named a draft: {headers:?}"
        )));
    }
    Ok(())
}
