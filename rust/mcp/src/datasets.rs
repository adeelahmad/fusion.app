//! The datasets' tools (ADR-127): what they answer, cut down to what a model needs. Reading a dataset needs only
//! fusion.read; making one needs fusion.datasets (the MCP token has it; an OAuth app has it when it asked and the
//! owner allowed it). What an app adds or changes goes into the dataset's draft waiting for the owner's review
//! (state `review`, made `build:mcp`, the app's name as its model), so a version only freezes once the owner kept or
//! dropped every row an app wrote: the Datasets page's review is the approval.

use serde_json::{Value, json};

/// The tools that change datasets: listed and answered only with fusion.datasets.
pub const WRITE_TOOLS: [&str; 6] = [
    "create_dataset",
    "add_examples",
    "edit_example",
    "new_dataset_version",
    "freeze_dataset_version",
    "export_dataset_version",
];

/// The tools that read datasets.
pub const READ_TOOLS: [&str; 3] = ["list_datasets", "get_dataset", "read_examples"];

/// How an app's rows are made, as the rows route takes it (`build:<mode>`): the Datasets page's "Made by" shows them
/// as built, and their provenance names the app.
pub const MADE: &str = "build:mcp";

/// Examples an app adds at once.
pub const MOST_EXAMPLES: usize = 500;

/// The tool needs fusion.datasets.
pub fn is_write(name: &str) -> bool {
    WRITE_TOOLS.contains(&name)
}

fn list(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or(&[])
}

fn version_brief(v: &Value) -> Value {
    json!({"version": v["version"], "state": v["state"], "counts": v["counts"], "note": v["note"],
           "created": crate::tools::date(&v["created"]), "frozen": crate::tools::date(&v["frozen"])})
}

/// The datasets: each one's slug, title, what it's for, how many versions and its newest one's counts; plus the
/// built-in datasets (made the first time their flows write to them).
pub fn datasets_view(v: &Value) -> Value {
    let datasets: Vec<Value> = list(&v["datasets"])
        .iter()
        .map(|d| {
            json!({"id": d["id"], "slug": d["slug"], "title": d["title"], "description": d["description"],
                   "task": d["task"], "versions": d["versions"],
                   "latest": if d["latest"].is_null() { Value::Null } else { version_brief(&d["latest"]) }})
        })
        .collect();
    json!({"datasets": datasets, "built_in": v["builtin"]})
}

/// One dataset: its words, its versions with their counts, its draft (the version that can change, if any) and the
/// formats it exports to.
pub fn dataset_view(v: &Value) -> Value {
    let d = &v["dataset"];
    json!({
        "id": d["id"], "slug": d["slug"], "title": d["title"], "description": d["description"], "task": d["task"],
        "license": d["license"], "draft": d["draft"],
        "versions": list(&d["versions"]).iter().map(version_brief).collect::<Vec<_>>(),
        "export_formats": list(&d["exporters"]).iter().map(|e| e["format"].clone()).collect::<Vec<_>>(),
    })
}

/// A row as the tools show it: the example, where it is, what made it and where it came from.
pub fn example_view(r: &Value) -> Value {
    json!({
        "id": r["id"], "digest": r["digest"], "state": r["state"], "split": r["split"], "note": r["note"],
        "kind": r["kind"], "input": r["input"], "output": r["output"], "data": r["data"],
        "made": r["source"]["steps"], "models": r["source"]["models"], "recording": r["source"]["recording"],
    })
}

/// A version's examples: the page, the total that match and where the next page starts.
pub fn examples_view(version: i64, v: &Value) -> Value {
    json!({"version": version, "total": v["total"], "next_after": v["next"],
           "examples": list(&v["rows"]).iter().map(example_view).collect::<Vec<_>>()})
}

/// An export: its format, folder and files (each with its size and SHA-256).
pub fn export_view(v: &Value) -> Value {
    let e = &v["export"];
    json!({"format": e["format"], "folder": e["dir"], "files": e["files"], "digest": e["digest"],
           "already": e["already"]})
}

/// The version to read: the one asked for, else the draft, else the newest.
pub fn version_to_read(asked: Option<i64>, dataset: &Value) -> Option<i64> {
    asked
        .or_else(|| dataset["dataset"]["draft"].as_i64())
        .or_else(|| {
            list(&dataset["dataset"]["versions"])
                .iter()
                .filter_map(|v| v["version"].as_i64())
                .max()
        })
}

/// The rows route's body for examples an app adds: each waits for the owner's review, made by the app.
pub fn add_body(examples: &[Value], who: &str) -> Result<Value, String> {
    if examples.is_empty() {
        return Err("examples: at least one {kind, input, output}".into());
    }
    if examples.len() > MOST_EXAMPLES {
        return Err(format!(
            "examples: at most {MOST_EXAMPLES} at once (call again for more)"
        ));
    }
    // (a row's own state is not the app's to set: the route takes state for the whole call)
    let rows: Vec<Value> = examples
        .iter()
        .map(|e| {
            let mut e = e.clone();
            if let Some(o) = e.as_object_mut() {
                o.remove("state");
            }
            e
        })
        .collect();
    Ok(json!({"rows": rows, "made": MADE, "model": who, "state": "review"}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_apps_examples_wait_for_review() {
        let b = add_body(
            &[json!({"input": "q", "output": "a", "state": "kept"})],
            "ChatGPT",
        )
        .unwrap();
        assert_eq!(b["state"], "review");
        assert_eq!(b["made"], "build:mcp");
        assert_eq!(b["model"], "ChatGPT");
        assert!(b["rows"][0].get("state").is_none());
        assert!(add_body(&[], "x").is_err());
        assert!(add_body(&vec![json!({"input": "q"}); MOST_EXAMPLES + 1], "x").is_err());
    }

    #[test]
    fn which_tools_change_datasets() {
        assert!(is_write("add_examples"));
        assert!(!is_write("list_datasets"));
        assert!(WRITE_TOOLS.iter().all(|w| !READ_TOOLS.contains(w)));
    }

    #[test]
    fn the_version_read_is_the_draft_or_the_newest() {
        let d = json!({"dataset": {"draft": 3, "versions": [{"version": 1}, {"version": 2}, {"version": 3}]}});
        assert_eq!(version_to_read(Some(1), &d), Some(1));
        assert_eq!(version_to_read(None, &d), Some(3));
        let frozen =
            json!({"dataset": {"draft": null, "versions": [{"version": 1}, {"version": 2}]}});
        assert_eq!(version_to_read(None, &frozen), Some(2));
        assert_eq!(
            version_to_read(None, &json!({"dataset": {"versions": []}})),
            None
        );
    }

    #[test]
    fn rows_are_cut_down() {
        let r = json!({"id": 4, "digest": "ab", "seq": 2, "split": "train", "state": "review", "note": null,
            "kind": "pair", "input": "q", "output": "a", "data": {}, "pii": [], "resource": null,
            "source": {"steps": ["build:mcp"], "models": {"build:mcp": "ChatGPT"}, "recording": "m3"}});
        let v = example_view(&r);
        assert_eq!(v["made"], json!(["build:mcp"]));
        assert_eq!(v["recording"], "m3");
        assert!(v.get("pii").is_none() && v.get("seq").is_none());
        let page = examples_view(2, &json!({"rows": [r], "next": null, "total": 1}));
        assert_eq!(page["total"], 1);
        assert_eq!(page["version"], 2);
    }

    #[test]
    fn datasets_are_cut_down() {
        let v = json!({"datasets": [{"id": 1, "slug": "tools", "title": "Tools", "description": null, "task": "sft",
            "card": "long", "versions": 2, "latest": {"version": 2, "state": "draft", "counts": {"kept": 3},
            "recipe": {}, "created": 1699693200.0, "frozen": null}}], "builtin": []});
        let d = datasets_view(&v);
        assert_eq!(d["datasets"][0]["latest"]["counts"]["kept"], 3);
        assert!(d["datasets"][0].get("card").is_none());
        let one = dataset_view(&json!({"dataset": {"id": 1, "slug": "tools", "draft": 2,
            "versions": [{"version": 1, "state": "frozen"}], "exporters": [{"format": "jsonl", "title": "x"}]}}));
        assert_eq!(one["export_formats"], json!(["jsonl"]));
        assert_eq!(one["draft"], 2);
    }
}
