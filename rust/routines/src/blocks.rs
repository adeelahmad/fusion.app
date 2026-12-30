//! A task as a workflow on the canvas: one block that does all of it, or a block for each step, so that something can
//! go between them.
//!
//! The names below are kept in people's saved workflows, so they stay (ADR-216).

use fusion_pilot::{Role, Step, Target};
use serde_json::{Map, Value, json};

use crate::routine::{Line, Routine};

/// The block that does one step.
pub const STEP: &str = "computer.step";
/// The block that does a whole task.
pub const ROUTINE: &str = "computer.routine";

/// A step as the block's own settings: flat, so each has a box of its own on the canvas.
pub fn params(s: &Step) -> Value {
    let mut v = json!(s);
    if let Some(o) = v.as_object_mut()
        && let Some(on) = o.remove("on")
        && let Some(t) = on.as_object()
    {
        for (k, x) in t {
            // (the step's own `app` is the one to open)
            let k = if k == "app" { "in_app" } else { k };
            o.insert(k.to_string(), x.clone());
        }
    }
    v
}

/// A block's settings as a step again. The error is for the person.
pub fn step(params: &Value) -> Result<Step, String> {
    let get = |k: &str| {
        params
            .get(k)
            .filter(|v| !v.is_null() && v.as_str() != Some(""))
    };
    let what = get("do").and_then(Value::as_str).unwrap_or("press");
    let mut o = Map::new();
    o.insert("do".into(), json!(what));
    let mine: &[&str] = match what {
        "open" => &["app"],
        "press" => &["button", "times"],
        "type" => &["secret", "from"],
        "keys" => &["keys"],
        "menu" => &["path"],
        "scroll" => &["way"],
        "wait" => &["seconds"],
        _ => &[],
    };
    for k in mine {
        if let Some(v) = get(k) {
            o.insert((*k).into(), v.clone());
        }
    }
    if what == "type" {
        o.insert("text".into(), get("text").cloned().unwrap_or(json!("")));
    }
    if matches!(what, "press" | "type") && (get("name").is_some() || what == "press") {
        let role = get("role").cloned().unwrap_or(json!("button"));
        let role: Role =
            serde_json::from_value(role).map_err(|_| "Pick what kind of thing it is.")?;
        let words = |k: &str| {
            get(k)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string()
        };
        let on = Target {
            app: words("in_app"),
            window: words("window"),
            role,
            name: words("name"),
            inside: get("inside")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect(),
            nth: get("nth")
                .and_then(Value::as_u64)
                .and_then(|n| usize::try_from(n).ok())
                .unwrap_or(0),
        };
        if on.app.is_empty() {
            return Err("Say which app it's in.".into());
        }
        o.insert("on".into(), json!(on));
    }
    let s: Step = serde_json::from_value(Value::Object(o))
        .map_err(|_| "This step isn't complete. Fill in its settings.".to_string())?;
    match crate::routine::problem(&s) {
        Some(why) => Err(why.into()),
        None => Ok(s),
    }
}

/// The settings a block has, as JSON Schema: the canvas makes its form from it.
pub fn schema() -> Value {
    let roles: Vec<&str> = ROLES.iter().map(|r| r.word()).collect();
    json!({
        "type": "object",
        "properties": {
            "do": {"type": "string", "title": "What to do", "enum": ["press", "type", "open", "keys", "menu", "scroll", "wait"], "default": "press"},
            "name": {"type": "string", "title": "What it's called", "default": "", "description": "the button or field, as it's written on the screen"},
            "role": {"type": "string", "title": "What it is", "enum": roles, "default": "button"},
            "in_app": {"type": "string", "title": "In the app", "default": "", "description": "the app's id, such as com.apple.mail"},
            "text": {"type": "string", "title": "Text to type", "format": "textarea", "default": "", "description": "in place of what's there; a text connected to this block is typed instead"},
            "app": {"type": "string", "title": "App to open", "default": ""},
            "keys": {"type": "string", "title": "Keys to press", "default": "", "description": "cmd+s, return"},
            "path": {"type": "array", "title": "Menu", "items": {"type": "string"}, "default": [], "description": "the menu, then what's in it: File, Export"},
            "way": {"type": "string", "title": "Scroll", "enum": ["down", "up"], "default": "down"},
            "seconds": {"type": "number", "title": "Seconds to wait", "default": 1, "minimum": 0, "maximum": 60},
            "button": {"type": "string", "title": "Mouse button", "enum": ["left", "right"], "default": "left"},
            "times": {"type": "integer", "title": "How many times", "default": 1, "minimum": 1, "maximum": 3},
            "secret": {"type": "boolean", "title": "A password", "default": false, "description": "you type it yourself; it's never kept"},
            "from": {"type": "string", "title": "Saved login", "default": "", "description": "where your password manager keeps it"},
            "window": {"type": "string", "title": "Window", "default": ""},
            "inside": {"type": "array", "title": "Inside", "items": {"type": "string"}, "default": []},
            "nth": {"type": "integer", "title": "Which one", "default": 0, "minimum": 0, "description": "0 is the first, when several are called the same"}
        }
    })
}

const ROLES: [Role; 13] = [
    Role::Button,
    Role::Field,
    Role::Checkbox,
    Role::Switch,
    Role::Radio,
    Role::Choice,
    Role::MenuItem,
    Role::Row,
    Role::Link,
    Role::Tab,
    Role::Slider,
    Role::Text,
    Role::Picture,
];

/// The task as a workflow: its JSON, for the canvas. `each`: a block for each step, else one for all of it.
/// Texts with a blank stay as they are: the canvas is where they're filled in or connected.
pub fn workflow(id: &str, r: &Routine, each: bool) -> Value {
    let mut flow = json!({
        "format": 1, "id": id, "title": r.title, "enabled": true, "triggers": ["manual"], "nodes": [], "edges": [],
    });
    let mut places = Map::new();
    let (mut nodes, mut edges) = (Vec::new(), Vec::new());
    if each {
        for (i, Line { step, .. }) in r.steps.iter().enumerate() {
            let id = format!("step-{}", i + 1);
            nodes.push(
                json!({"id": id, "step": STEP, "title": step.said(), "params": params(step)}),
            );
            // (four to a row, so a long task is seen whole)
            places.insert(
                id,
                json!({"x": 80 + (i % 4) * 300, "y": 80 + (i / 4) * 200}),
            );
            if i > 0 {
                edges.push(
                    json!({"from": format!("step-{i}.done"), "to": format!("step-{}.go", i + 1)}),
                );
            }
        }
    } else {
        nodes.push(json!({"id": "task", "step": ROUTINE, "title": r.title, "params": {"routine": r.id, "with": {}}}));
        places.insert("task".into(), json!({"x": 80, "y": 80}));
    }
    flow["nodes"] = Value::Array(nodes);
    flow["edges"] = Value::Array(edges);
    flow["layout"] = json!({"nodes": places});
    flow
}
