//! The flow format and its validation: port types, cycles, unknown steps and ports, inputs left
//! unconnected, params, triggers.

use std::sync::Arc;

use fusion_flow::{Class, Flow, Port, PortType, Problem, StepSpec, Trigger};
use serde_json::{Value, json};

use crate::common::{Behave, Fake, catalog};

fn step(kind: &str, inputs: &[(&str, PortType, bool)], outputs: &[(&str, PortType)]) -> Arc<Fake> {
    let mut spec = StepSpec::new(kind, 1, Class::Cpu).params(json!({
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "threshold": {"type": "number", "minimum": 0, "maximum": 1, "default": 0.3},
            "langs": {"type": "array", "items": {"type": "string"}}
        }
    }));
    for (name, ty, optional) in inputs {
        let p = Port::new(name, ty.clone());
        spec = spec.input(if *optional { p.optional() } else { p });
    }
    for (name, ty) in outputs {
        spec = spec.output(Port::new(name, ty.clone()));
    }
    Fake::new(spec, Behave::Echo)
}

fn steps() -> Vec<Arc<Fake>> {
    vec![
        step(
            "image.meta",
            &[("image", PortType::Image, false)],
            &[("facts", PortType::Facts)],
        ),
        step(
            "image.ocr",
            &[
                ("image", PortType::Image, false),
                ("hints", PortType::Facts, true),
            ],
            &[("blocks", PortType::TextBlocks), ("text", PortType::Text)],
        ),
        step(
            "text.index",
            &[("text", PortType::Text.list(), false)],
            &[("done", PortType::Signal)],
        ),
        step(
            "text.one",
            &[("text", PortType::Text, false)],
            &[("out", PortType::Text)],
        ),
        step(
            "video.keyframes",
            &[("video", PortType::Video, false)],
            &[("frames", PortType::FrameSet)],
        ),
        Fake::new(
            StepSpec::new("image.detect", 2, Class::Gpu)
                .input(Port::new("image", PortType::Image))
                .output(Port::new("detections", PortType::Detections))
                .map_over("image"),
            Behave::Echo,
        ),
    ]
}

fn problems(flow: Value) -> Vec<Problem> {
    let flow: Flow = serde_json::from_value(flow).unwrap();
    flow.validate(&catalog(&steps()))
}

fn codes(flow: Value) -> Vec<String> {
    problems(flow).into_iter().map(|p| p.code).collect()
}

fn flow(nodes: Value, edges: Value) -> Value {
    json!({"format": 1, "id": "f", "triggers": ["manual"], "nodes": nodes, "edges": edges})
}

#[test]
fn port_types() {
    assert!(PortType::Text.list().accepts(&PortType::TextBlocks));
    assert!(!PortType::Image.accepts(&PortType::Text));
    assert_eq!(
        "List<List<Image>>".parse::<PortType>().unwrap().to_string(),
        "List<List<Image>>"
    );
    let table = PortType::table();
    let image = table["types"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "Image")
        .unwrap();
    assert_eq!(image["accepts"], json!(["Resource", "Image", "Any"]));
    assert_eq!(image["resource"], json!(true));
    let frames = table["types"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "FrameSet")
        .unwrap();
    assert_eq!(frames["element"], json!("Image"));
}

#[test]
fn the_format_reads_and_writes() {
    let text = r#"{
      "format": 1, "id": "photos", "version": 3, "title": "Photos", "enabled": true,
      "triggers": ["resource.added", "manual", "schedule:every 6h", "step.done:image.meta"],
      "takes": {"op": "kind", "any": ["image"]},
      "nodes": [
        {"id": "meta", "step": "image.meta"},
        {"id": "ocr", "step": "image.ocr", "params": {"langs": ["en", "ur"]},
         "retry": {"waits_s": [10], "jitter": 0}, "title": "Read the text"}
      ],
      "edges": [{"from": "meta.facts", "to": {"node": "ocr", "port": "hints"},
                 "when": {"op": "output", "port": "facts", "test": {"path": "/width", "cmp": "gt", "value": 100}}}],
      "limits": {"max_running": 4}, "budget": {"max_cost": 5.0}, "layout": {"meta": [10, 20]},
      "from_a_newer_build": true
    }"#;
    let f = Flow::from_json(text).unwrap();
    assert_eq!(f.triggers[2], Trigger::Schedule("every 6h".into()));
    assert_eq!(f.triggers[3], Trigger::StepDone("image.meta".into()));
    assert_eq!(f.edges[0].to.to_string(), "ocr.hints");
    assert!(
        f.validate(&catalog(&steps())).is_empty(),
        "{:?}",
        f.validate(&catalog(&steps()))
    );
    let again = Flow::from_json(&f.to_json()).unwrap();
    assert_eq!(again, f);
    let written: Value = serde_json::from_str(&f.to_json()).unwrap();
    assert_eq!(written["edges"][0]["to"], json!("ocr.hints"));
    assert!(written.get("from_a_newer_build").is_none());

    let bad = Flow::from_json("{\"format\": 1, \"id\": \"x\",\n \"nodes\": [}").unwrap_err();
    assert_eq!(
        (bad[0].code.as_str(), bad[0].at.as_str()),
        ("json", "line 2, column 12")
    );
    let bad = Flow::from_json(r#"{"id": "x", "nodes": []}"#).unwrap_err();
    assert_eq!(
        bad[0].message,
        "format is missing (this build reads format 1)"
    );
    let bad = Flow::from_json(r#"{"format": 2, "id": "x", "nodes": []}"#).unwrap_err();
    assert_eq!(
        bad[0].message,
        "format 2 isn't one this build reads (it reads format 1)"
    );
    let bad = Flow::from_json(r#"{"format": 1, "id": "x", "nodes": [], "triggers": ["hourly"]}"#)
        .unwrap_err();
    assert_eq!(bad[0].code, "json");
    assert!(
        bad[0].message.contains("`hourly` isn't a trigger"),
        "{}",
        bad[0].message
    );
}

#[test]
fn types_are_checked_on_edges() {
    // FrameSet into a plain Image input: the wrong type
    let p = problems(flow(
        json!([{"id": "k", "step": "video.keyframes"}, {"id": "o", "step": "image.ocr"}]),
        json!([{"from": "k.frames", "to": "o.image"}]),
    ));
    assert_eq!(p.len(), 1);
    assert_eq!(p[0].code, "type");
    assert_eq!(p[0].message, "input `o.image` takes Image, not FrameSet");
    // ...but a step mapping over its Image input takes a FrameSet, one frame per element
    assert!(
        codes(flow(
            json!([{"id": "k", "step": "video.keyframes"}, {"id": "d", "step": "image.detect"}]),
            json!([{"from": "k.frames", "to": "d.image"}]),
        ))
        .is_empty()
    );
    // TextBlocks into Text: Text takes it
    assert!(
        codes(flow(
            json!([{"id": "o", "step": "image.ocr"}, {"id": "t", "step": "text.one"}]),
            json!([{"from": "o.blocks", "to": "t.text"}]),
        ))
        .is_empty()
    );
    // a second edge into a single input, and into a List input
    assert_eq!(
        codes(flow(
            json!([{"id": "o", "step": "image.ocr"}, {"id": "p", "step": "image.ocr"}, {"id": "t", "step": "text.one"}]),
            json!([{"from": "o.text", "to": "t.text"}, {"from": "p.text", "to": "t.text"}]),
        )),
        ["second_edge"]
    );
    assert!(codes(flow(
        json!([{"id": "o", "step": "image.ocr"}, {"id": "p", "step": "image.ocr"}, {"id": "t", "step": "text.index"}]),
        json!([{"from": "o.text", "to": "t.text"}, {"from": "p.blocks", "to": "t.text"}]),
    ))
    .is_empty());
    // unknown steps, ports and nodes
    assert_eq!(
        codes(flow(
            json!([{"id": "o", "step": "image.ocr"}, {"id": "x", "step": "no.such"}, {"id": "t", "step": "text.one"}]),
            json!([{"from": "o.nothing", "to": "t.text"}, {"from": "o.text", "to": "z.text"}]),
        )),
        ["unknown_step", "unknown_port", "unknown_node"]
    );
}

#[test]
fn cycles_are_found() {
    let p = problems(flow(
        json!([
            {"id": "a", "step": "text.one"}, {"id": "b", "step": "text.one"}, {"id": "c", "step": "text.one"},
            {"id": "m", "step": "image.ocr"}
        ]),
        json!([
            {"from": "a.out", "to": "b.text"}, {"from": "b.out", "to": "c.text"}, {"from": "c.out", "to": "a.text"}
        ]),
    ));
    assert_eq!(p.len(), 1, "{p:?}");
    assert_eq!(p[0].code, "cycle");
    assert_eq!(p[0].message, "a cycle: a -> b -> c -> a");
    let p = problems(flow(
        json!([{"id": "a", "step": "text.one"}]),
        json!([{"from": "a.out", "to": "a.text"}]),
    ));
    assert_eq!(p[0].message, "a cycle: a -> a");
}

#[test]
fn inputs_params_triggers_and_names() {
    // a resource input needs no edge (the resource goes there); a Text input does
    assert!(codes(flow(json!([{"id": "o", "step": "image.ocr"}]), json!([]))).is_empty());
    let p = problems(flow(json!([{"id": "t", "step": "text.one"}]), json!([])));
    assert_eq!(
        (p[0].code.as_str(), p[0].at.as_str()),
        ("unconnected", "nodes.t.text")
    );
    assert_eq!(p[0].message, "input `text` (Text) has nothing connected");
    // params against the step's schema
    let p = problems(flow(
        json!([{"id": "o", "step": "image.ocr", "params": {"threshold": 2, "langs": "en", "extra": 1}}]),
        json!([]),
    ));
    let shown: Vec<String> = p
        .iter()
        .map(|p| format!("{}: {}", p.at, p.message))
        .collect();
    assert_eq!(
        shown,
        [
            "nodes.o.params.threshold: must be at most 1",
            "nodes.o.params.langs: must be array, not text",
            "nodes.o.params.extra: isn't a parameter of this step",
        ]
    );
    // a version pinned that isn't the step's, two nodes with one id, a bad id, a bad schedule
    let p = problems(json!({
        "format": 1, "id": "Bad Id", "triggers": ["schedule:every 0h"],
        "nodes": [{"id": "o", "step": "image.ocr", "version": 3}, {"id": "o", "step": "image.meta"}],
    }));
    let c: Vec<&str> = p.iter().map(|p| p.code.as_str()).collect();
    assert_eq!(c, ["id", "trigger", "version", "duplicate_node"]);
    assert_eq!(
        p[2].message,
        "`image.ocr` is at version 1; this flow was made with version 3"
    );
    // takes can't test outputs; an edge's when can only test its from node's outputs
    assert_eq!(
        codes(json!({
            "format": 1, "id": "f", "nodes": [{"id": "o", "step": "image.ocr"}, {"id": "t", "step": "text.one"}],
            "takes": {"op": "output", "port": "x", "test": {"cmp": "exists"}},
            "edges": [{"from": "o.text", "to": "t.text",
                       "when": {"op": "all", "of": [{"op": "output", "port": "nope", "test": {"cmp": "exists"}},
                                                    {"op": "fact", "key": "w", "cmp": "gt", "value": 1, "better_than": "guess"}]}}]
        })),
        ["predicate", "predicate", "predicate"]
    );
    assert_eq!(
        codes(json!({"format": 1, "id": "f", "nodes": []})),
        ["nodes"]
    );
}

#[test]
fn the_plan() {
    let f: Flow = serde_json::from_value(json!({
        "format": 1, "id": "f", "triggers": ["manual"],
        "nodes": [
            {"id": "index", "step": "text.index"},
            {"id": "ocr", "step": "image.ocr", "params": {"threshold": 0.3, "langs": ["en"]}},
            {"id": "meta", "step": "image.meta"}
        ],
        "edges": [{"from": "meta.facts", "to": "ocr.hints"}, {"from": "ocr.text", "to": "index.text"}]
    }))
    .unwrap();
    let plan = f.compile(&catalog(&steps())).unwrap();
    let order: Vec<&str> = plan.nodes.iter().map(|n| n.id.as_str()).collect();
    assert_eq!(order, ["meta", "ocr", "index"]);
    let ocr = plan.node("ocr").unwrap();
    assert!(!ocr.entry && plan.node("meta").unwrap().entry);
    assert_eq!(ocr.preds, [0]);
    assert_eq!(ocr.succs, [2]);
    assert!(ocr.inputs[0].bound && !ocr.inputs[1].bound);
    assert_eq!(ocr.params, json!({"threshold": 0.3, "langs": ["en"]}));
    assert_eq!(ocr.memo_params, json!({"langs": ["en"]}));
    assert_eq!(ocr.lane, "cpu");
}
