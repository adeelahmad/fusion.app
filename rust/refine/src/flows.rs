//! The default flow (ADR-056): `dataset-refine`, the work-and-tech Q&A flow with the dataset's own OpenRefine
//! history replayed on every new batch (after the filter, before the split), so what the owner cleaned by hand once
//! is cleaned the same way from then on. Run by hand, as the flow it's built from; it needs OpenRefine running and a
//! version of the dataset refined in OpenRefine (its items wait for both, saying so).

use fusion_flow::Flow;
use serde_json::{Value, json};

/// Its id.
pub const DATASET_REFINE: &str = "dataset-refine";

/// The flow's JSON: `dataset-work-tech`'s, with `data.openrefine` after `filter`.
pub fn dataset_refine_json() -> Value {
    let mut f = fusion_steps::builtin::dataset_work_tech_json();
    if let Some(o) = f.as_object_mut() {
        o.insert("id".into(), json!(DATASET_REFINE));
        o.insert("version".into(), json!(1));
        o.insert(
            "title".into(),
            json!("Dataset: work and tech Q&A, cleaned as you cleaned it in OpenRefine"),
        );
        if let Some(Value::Array(nodes)) = o.get_mut("nodes") {
            let at = nodes
                .iter()
                .position(|n| n["id"] == "filter")
                .map_or(nodes.len(), |i| i + 1);
            nodes.insert(
                at,
                json!({"id": "refine", "step": "data.openrefine", "title": "Clean as in OpenRefine",
                       "params": {"dataset": fusion_steps::builtin::WORK_TECH_DATASET}}),
            );
        }
        if let Some(Value::Array(edges)) = o.get_mut("edges") {
            for e in edges.iter_mut() {
                if e["from"] == "filter.examples" && e["to"] == "split.examples" {
                    e["to"] = json!("refine.examples");
                }
            }
            edges.push(json!({"from": "refine.examples", "to": "split.examples"}));
        }
        if let Some(Value::Object(layout)) = o.get_mut("layout").and_then(|l| l.get_mut("nodes")) {
            layout.insert("refine".into(), json!({"x": 700, "y": 100}));
        }
    }
    f
}

/// The flows this crate brings (the app puts them in beside the built-in ones).
pub fn flows() -> Vec<Flow> {
    match Flow::from_json(&dataset_refine_json().to_string()) {
        Ok(f) => vec![f],
        Err(p) => {
            log::warn!("refine: the default flow doesn't read: {p:?}");
            Vec::new()
        }
    }
}
