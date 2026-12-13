//! What a person did on screen, read back from a recording (unit SC.5, ADR-054): `video.actions` shows a vision
//! language model each pair of consecutive keyframes (before, after, and the text OCR read on each) and asks what
//! changed and which keyboard and mouse actions most likely caused it (inverse dynamics, as VPT labels video with a
//! model trained on a little recorded input). It works on any video, captured or already on disk, and needs no input
//! recorder.
//!
//! Each pair is kept as an `actions` derivative in ADR-044's results shape (`{"items": [{"text", "label", "box"}]}`,
//! one item per action, `label` its type) under the later keyframe, with what changed, the app on screen and how sure
//! the model was; and as `actions` text at the later frame's time, so "where did I press cmd+s" or "typed the invoice
//! number" is searchable beside what was said and what was on screen.
//!
//! The model is Settings › AI's (a local one by default) or one the node names, as every LLM node (`llm::choose`); it
//! must take pictures (OpenAI-style `image_url` parts; Anthropic's image blocks). Inferred actions are guesses: the
//! person reviews them (and names the session's task) before any become training rows.

use std::path::Path;
use std::sync::Arc;

use base64::Engine as _;
use fusion_catalogue::Store;
use fusion_config::PyError;
use fusion_flow::step::{
    Class, Inputs, NewDerivative, NewText, Step, StepCtx, StepEnv, StepOutputs, StepSpec, Values,
};
use fusion_flow::{Port, PortType, Predicate, ResourceView, Role, StepError};
use fusion_reads::api::{Api, Reply, Request};
use fusion_reads::db;
use fusion_reads::py::{dict, s};
use fusion_resources::model;
use fusion_resources::{Ref, Source};
use pycompat::Py;
use serde_json::{Map, Value, json};

use crate::app_of;
use crate::llm::{self, Model, extra_for, json_answer, py_failure, server_of, with_model};
use crate::vision::keyframes;

pub fn steps() -> Vec<Arc<dyn Step>> {
    vec![Arc::new(InferActions::new()), Arc::new(ActionRows::new())]
}

/// The kinds of action a model may name; anything else is `other`.
pub const TYPES: [&str; 12] = [
    "click",
    "double_click",
    "right_click",
    "type",
    "key",
    "scroll",
    "drag",
    "select",
    "open",
    "switch",
    "wait",
    "other",
];

const SYSTEM: &str = "You label screen recordings for training computer-use models. You see two screenshots of one \
computer screen, BEFORE and AFTER, a few seconds apart, with the text read on each. Say what changed on screen and the \
keyboard and mouse actions a person most likely took to cause it: clicks (with what was clicked), typing (with the \
text typed), key presses and shortcuts (like cmd+s), scrolling (with its direction), dragging, selecting, opening or \
switching apps or windows. Name only actions the pictures support. If nothing a person did explains the change (a \
video playing, a page still loading, a notification), give no actions. Write in English.";

/// One keyframe: its key, time, picture and the text OCR read on it.
#[derive(Debug, Clone, PartialEq)]
pub struct Shot {
    pub key: String,
    pub t: Option<f64>,
    pub file: std::path::PathBuf,
    pub text: String,
}

/// One action the model inferred.
#[derive(Debug, Clone, PartialEq)]
pub struct Action {
    /// One of [`TYPES`].
    pub kind: String,
    /// What it acted on: a button's label, a field, a menu item.
    pub target: String,
    /// Text typed.
    pub text: String,
    /// Keys pressed (`cmd+s`, `enter`).
    pub keys: String,
    /// up, down, left or right (scrolling, dragging).
    pub direction: String,
    /// Where on the picture, `[x, y, w, h]` as fractions, when the model said.
    pub r#box: Option<[f64; 4]>,
}

/// What the model said about one pair of frames.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Inferred {
    pub changed: String,
    pub app: String,
    pub actions: Vec<Action>,
    pub confidence: Option<f64>,
}

/// What the answer must be (checked; a reply that isn't gets one turn to mend it).
pub fn answer_schema() -> Value {
    json!({
        "type": "object",
        "required": ["changed", "actions"],
        "properties": {
            "changed": {"type": "string"},
            "app": {"type": "string"},
            "confidence": {"type": "number", "minimum": 0, "maximum": 1},
            "actions": {"type": "array", "items": {
                "type": "object",
                "required": ["type"],
                "properties": {
                    "type": {"type": "string"},
                    "target": {"type": "string"},
                    "text": {"type": "string"},
                    "keys": {"type": "string"},
                    "direction": {"type": "string"},
                    "box": {"type": "array", "items": {"type": "number"}}
                }
            }}
        }
    })
}

/// Consecutive keyframes in time order, at most `max` pairs.
pub fn pairs(mut shots: Vec<Shot>, max: usize) -> Vec<(Shot, Shot)> {
    shots.sort_by(|a, b| a.t.unwrap_or(0.0).total_cmp(&b.t.unwrap_or(0.0)));
    shots
        .windows(2)
        .take(max)
        .map(|w| (w[0].clone(), w[1].clone()))
        .collect()
}

fn word(v: &Value, k: &str) -> String {
    v.get(k)
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("")
        .to_string()
}

/// A model's answer, tidied: types folded to [`TYPES`] (`left_click` → click, `typing` → type, others → other), boxes
/// kept only when they are four fractions, empty actions dropped.
pub fn parse(v: &Value) -> Inferred {
    let kind_of = |t: &str| {
        let t = t.trim().to_lowercase().replace([' ', '-'], "_");
        let t = match t.as_str() {
            "left_click" | "tap" | "press_button" => "click",
            "doubleclick" => "double_click",
            "rightclick" | "context_click" => "right_click",
            "typing" | "type_text" | "input" | "enter_text" => "type",
            "keypress" | "key_press" | "hotkey" | "shortcut" | "press" => "key",
            "scroll_up" | "scroll_down" | "swipe" => "scroll",
            "drag_and_drop" => "drag",
            "highlight" => "select",
            "launch" => "open",
            "switch_app" | "switch_window" | "switch_tab" => "switch",
            other => other,
        };
        if TYPES.contains(&t) { t } else { "other" }.to_string()
    };
    let actions = v
        .get("actions")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|a| {
                    let raw = word(a, "type");
                    let kind = kind_of(&raw);
                    let mut direction = word(a, "direction").to_lowercase();
                    if direction.is_empty() && raw.to_lowercase().starts_with("scroll_") {
                        direction = raw.to_lowercase()["scroll_".len()..].to_string();
                    }
                    let r#box = a.get("box").and_then(Value::as_array).and_then(|b| {
                        let n: Vec<f64> = b.iter().filter_map(Value::as_f64).collect();
                        (n.len() == 4 && n.iter().all(|x| (0.0..=1.0).contains(x)))
                            .then(|| [n[0], n[1], n[2], n[3]])
                    });
                    let act = Action {
                        kind,
                        target: word(a, "target"),
                        text: word(a, "text"),
                        keys: word(a, "keys"),
                        direction,
                        r#box,
                    };
                    let empty = raw.is_empty()
                        && act.target.is_empty()
                        && act.text.is_empty()
                        && act.keys.is_empty();
                    (!empty).then_some(act)
                })
                .collect()
        })
        .unwrap_or_default();
    Inferred {
        changed: word(v, "changed"),
        app: word(v, "app"),
        actions,
        confidence: v
            .get("confidence")
            .and_then(Value::as_f64)
            .map(|c| c.clamp(0.0, 1.0)),
    }
}

/// An action in a few words: `click "Save"`, `type "4721"`, `key cmd+s`, `scroll down`.
pub fn describe(a: &Action) -> String {
    let mut out = a.kind.replace('_', " ");
    if !a.keys.is_empty() {
        out.push(' ');
        out.push_str(&a.keys);
    }
    if !a.text.is_empty() {
        out.push_str(&format!(" \"{}\"", a.text));
    }
    if !a.target.is_empty() {
        out.push_str(if a.text.is_empty() && a.keys.is_empty() {
            " "
        } else {
            " in "
        });
        out.push_str(&format!("\"{}\"", a.target));
    }
    if !a.direction.is_empty() {
        out.push(' ');
        out.push_str(&a.direction);
    }
    out
}

/// A pair's searchable text: what changed, then each action on a line.
pub fn summary(i: &Inferred) -> String {
    let mut lines = Vec::new();
    if !i.changed.is_empty() {
        lines.push(i.changed.clone());
    }
    lines.extend(i.actions.iter().map(describe));
    lines.join("\n")
}

/// A pair's actions as ADR-044 results items: `text` the action in words, `label` its type, `box` where (or null),
/// and its fields.
pub fn items(i: &Inferred) -> Value {
    Value::Array(
        i.actions
            .iter()
            .map(|a| {
                json!({"text": describe(a), "label": a.kind, "box": a.r#box, "target": a.target,
                       "typed": a.text, "keys": a.keys, "direction": a.direction})
            })
            .collect(),
    )
}

/// The step's outputs for what was inferred: an `actions` derivative and text per pair (a pair with nothing changed
/// and no actions leaves nothing), and the `actions` value (every pair).
pub fn outputs(read: &[(Shot, Shot, Inferred)], about: &Value) -> StepOutputs {
    let mut out = StepOutputs::default();
    let mut all = Vec::new();
    for (a, b, i) in read {
        all.push(json!({"from": {"key": a.key, "t": a.t}, "to": {"key": b.key, "t": b.t},
                        "changed": i.changed, "app": i.app, "confidence": i.confidence, "items": items(i)}));
        if i.changed.is_empty() && i.actions.is_empty() {
            continue;
        }
        out.derivatives.push(NewDerivative {
            kind: "actions".into(),
            key: b.key.clone(),
            t0: a.t,
            t1: b.t,
            parent: Some(format!("keyframe:{}", b.key)),
            data: Some(
                json!({"items": items(i), "changed": i.changed, "app": i.app,
                              "confidence": i.confidence, "from": a.key, "to": b.key,
                              "model": about.get("executor").cloned().unwrap_or(Value::Null)}),
            ),
            ..NewDerivative::default()
        });
        out.texts.push(NewText {
            kind: "actions".into(),
            text: summary(i),
            t0: b.t,
            derivative: Some(format!("actions:{}", b.key)),
            ..NewText::default()
        });
    }
    out.value("actions", Value::Array(all))
}

pub(crate) fn data_url(file: &Path) -> Result<String, StepError> {
    let bytes = std::fs::read(file).map_err(|e| {
        StepError::transient(format!("{} couldn't be read: {e}", file.display()))
            .with_kind("no picture")
    })?;
    let mime = match file
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_lowercase)
    {
        Some(e) if e == "png" => "image/png",
        Some(e) if e == "webp" => "image/webp",
        _ => "image/jpeg",
    };
    Ok(format!(
        "data:{mime};base64,{}",
        base64::engine::general_purpose::STANDARD.encode(bytes)
    ))
}

fn when(t: Option<f64>) -> String {
    t.map_or_else(|| "?".into(), |t| format!("{t:.1} s"))
}

/// The messages for one pair: the instructions, then the two pictures with their times and text, and the answer's
/// shape.
pub fn messages(a: &Shot, b: &Shot, task: &str) -> Result<Vec<Py>, StepError> {
    let text = |label: &str, sh: &Shot| {
        let read = if sh.text.trim().is_empty() {
            "(no text read)".to_string()
        } else {
            sh.text.chars().take(3000).collect()
        };
        format!("{label} at {}. Text read on it:\n{read}", when(sh.t))
    };
    let part_text = |t: String| dict([("type", s("text")), ("text", s(t))]);
    let part_image = |url: String| {
        dict([
            ("type", s("image_url")),
            ("image_url", dict([("url", s(url))])),
        ])
    };
    let mut intro = String::new();
    if !task.trim().is_empty() {
        intro.push_str(&format!(
            "The person's task in this recording: {}\n\n",
            task.trim()
        ));
    }
    intro.push_str(&text("BEFORE", a));
    let after = text("AFTER", b);
    let ask = format!(
        "Reply with only a JSON value, no other text, that meets this JSON Schema:\n{}\nEach action's type is one of: \
         {}. Give a box ([x, y, width, height] as fractions of the picture) only when you can see where it was.",
        serde_json::to_string(&answer_schema()).unwrap_or_default(),
        TYPES.join(", ")
    );
    let user = Py::List(vec![
        part_text(intro),
        part_image(data_url(&a.file)?),
        part_text(after),
        part_image(data_url(&b.file)?),
        part_text(ask),
    ]);
    Ok(vec![
        dict([("role", s("system")), ("content", s(SYSTEM))]),
        dict([("role", s("user")), ("content", user)]),
    ])
}

/// One pair asked: the answer tidied, or (twice not the JSON asked for) None, said in the log.
fn infer(
    m: &mut Model,
    a: &Shot,
    b: &Shot,
    task: &str,
    what: &str,
) -> Result<Option<Inferred>, StepError> {
    let mut msgs = messages(a, b, task)?;
    let schema = answer_schema();
    let answer = m.chat(&msgs, what)?;
    match json_answer(&answer, &schema) {
        Ok(v) => Ok(Some(parse(&v))),
        Err(why) => {
            msgs.push(dict([("role", s("assistant")), ("content", s(answer))]));
            msgs.push(dict([
                ("role", s("user")),
                (
                    "content",
                    s(format!(
                        "That reply doesn't work: {why}. Reply again with only the JSON value, nothing else."
                    )),
                ),
            ]));
            let again = m.chat(&msgs, what)?;
            match json_answer(&again, &schema) {
                Ok(v) => Ok(Some(parse(&v))),
                Err(why) => {
                    log::warn!(
                        "video.actions: {} → {}: the model's answer isn't the JSON asked for: {why}",
                        a.key,
                        b.key
                    );
                    Ok(None)
                }
            }
        }
    }
}

/// The text OCR read on each keyframe (by key): the `ocr` text under its keyframe.
fn ocr_text(ctx: &StepCtx<'_>, keys: &[String]) -> Result<Map<String, Value>, StepError> {
    let app = app_of(ctx.env).ok_or_else(|| StepError::crash("the step has no app"))?;
    let st = app.api.store().map_err(|e| py_failure(&e))?;
    let mut out = Map::new();
    for key in keys {
        let row = db::one(
            &st,
            "SELECT group_concat(t.text, char(10)) AS text FROM derivatives k JOIN derivatives o ON o.parent_id = k.id \
             AND o.kind = 'ocr' JOIN resource_text t ON t.derivative_id = o.id AND t.kind = 'ocr' \
             WHERE k.resource_id = ? AND k.kind = 'keyframe' AND k.key = ?",
            &[Py::Int(ctx.resource.id.into()), Py::Str(key.clone())],
        )
        .map_err(|e| py_failure(&e))?;
        if let Some(row) = row
            && let t @ Py::Str(_) = db::at(&row, "text")
        {
            out.insert(key.clone(), Value::String(t.to_str()));
        }
    }
    Ok(out)
}

/// `video.actions`: what a person did between keyframes, inferred by a vision model.
pub struct InferActions {
    spec: StepSpec,
}

impl InferActions {
    fn new() -> InferActions {
        let mut props = llm::model_params();
        props.insert(
            "task".into(),
            json!({"type": "string", "default": "", "title": "Task",
                   "description": "What the person was doing in the recording, if you know (it helps the model). The \
                                   resource's own `task` fact is used when this is empty."}),
        );
        props.insert(
            "max_pairs".into(),
            json!({"type": "integer", "minimum": 1, "maximum": 2000, "default": 200, "title": "Most pairs",
                   "description": "Pairs of consecutive keyframes asked about, from the start (one model call each)."}),
        );
        InferActions {
            spec: StepSpec::new("video.actions", 1, Class::Remote)
                .title("Infer actions (vision model)")
                .doc(
                    "Shows a vision language model each pair of consecutive keyframes of a screen recording, with the \
                     text read on them, and asks what changed and which clicks, typing, key presses and scrolling \
                     most likely caused it. Each pair's actions are kept under the later keyframe and are searchable \
                     at its time. They are guesses: review them before they become training rows. Uses Settings › \
                     AI's model unless the node names another; it must read pictures.",
                )
                .group("take-in/video")
                .role(Role::Extract)
                .input(Port::new("frames", PortType::FrameSet).doc("the video's keyframes (from Keyframes)"))
                .input(Port::new("ocr", PortType::Text).optional().doc(
                    "the text read on them (from Read text): connected, the frames' text is read first and given to \
                     the model with each picture",
                ))
                .output(
                    Port::new("actions", PortType::Json)
                        .doc("each pair: from, to, what changed, the app, the actions [{text, label, box, …}]"),
                )
                .accepts(Predicate::Kind {
                    any: vec!["video".into()],
                })
                .remote("llm:main")
                .params(json!({"type": "object", "properties": props})),
        }
    }
}

fn task_of(params: &Value, r: &ResourceView) -> String {
    let given = params
        .get("task")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    if !given.is_empty() {
        return given.to_string();
    }
    r.facts
        .get("task")
        .map(|f| llm::as_text(&f.value))
        .unwrap_or_default()
}

#[async_trait::async_trait]
impl Step for InferActions {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    fn lane(&self, params: &Value) -> String {
        format!("remote:{}", server_of(params))
    }

    fn memo_extra(
        &self,
        params: &Value,
        resource: &ResourceView,
        _inputs: &Values,
        env: &StepEnv,
    ) -> Option<Value> {
        let mut extra = extra_for(params, resource, false, env)?;
        if let Some(m) = extra.as_object_mut() {
            m.insert("task".into(), Value::String(task_of(params, resource)));
        }
        Some(extra)
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let app = app_of(ctx.env).ok_or_else(|| StepError::crash("the step has no app"))?;
        let frames = inputs
            .get("frames")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let max = ctx
            .params
            .get("max_pairs")
            .and_then(Value::as_u64)
            .map_or(200, |n| n.clamp(1, 2000) as usize);
        let pictures = keyframes(&ctx, &frames)?;
        let keys: Vec<String> = pictures.iter().map(|p| p.key.clone()).collect();
        let read = ocr_text(&ctx, &keys)?;
        let shots: Vec<Shot> = pictures
            .into_iter()
            .map(|p| Shot {
                text: read
                    .get(&p.key)
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                key: p.key,
                t: p.t,
                file: p.file,
            })
            .collect();
        let todo = pairs(shots, max);
        if todo.is_empty() {
            (ctx.progress)(1.0);
            return Ok(StepOutputs::default().value("actions", json!([])));
        }
        let task = task_of(ctx.params, ctx.resource);
        let mut model = Model::for_node(app, ctx.params)?;
        let total = todo.len();
        let mut done = Vec::new();
        for (n, (a, b)) in todo.into_iter().enumerate() {
            if ctx.cancel.is_cancelled() {
                return Err(StepError::cancelled());
            }
            let what = format!("{} (video.actions {}/{total})", ctx.node, n + 1);
            let (task, a2, b2) = (task.clone(), a.clone(), b.clone());
            let (got, m) =
                with_model(&ctx, model, move |m| infer(m, &a2, &b2, &task, &what)).await?;
            model = m;
            if let Some(i) = got {
                done.push((a, b, i));
            }
            (ctx.progress)((n + 1) as f64 / total as f64);
        }
        let mut out = outputs(&done, &model.about());
        out.cost = model.cost();
        Ok(out)
    }
}

impl InferActions {
    /// The step on its own (tests).
    #[cfg(test)]
    pub fn for_tests() -> InferActions {
        InferActions::new()
    }
}

// ------------------------------------------------------------------------------------------------ review (SC.6)

/// Who wrote a reviewed pair: the person (`producer` of its `actions` derivative, beside the model's).
pub const REVIEWED_BY: &str = "user";

pub const ROUTES: [&str; 3] = [
    "GET /api/resources/{id}/actions",
    "PUT /api/resources/{id}/task",
    "PUT /api/resources/{id}/actions/{key}",
];

/// A route of these, answered; None for any other (`fusion_reads::api::Extra`).
pub fn route(api: &Arc<Api>, route: &str, req: &Request) -> Option<fusion_config::Result<Reply>> {
    if !ROUTES.contains(&route) {
        return None;
    }
    Some(answer(api, route, req))
}

fn value_error(m: impl Into<String>) -> PyError {
    PyError::new("ValueError", m)
}

fn resource_of(st: &Store, id: &str) -> fusion_config::Result<i64> {
    match Ref::parse(id)? {
        Ref::Media(mid) => model::for_media(st, mid),
        Ref::Resource(rid) => {
            if db::one(
                st,
                "SELECT 1 FROM resources WHERE id = ?",
                &[Py::Int(rid.into())],
            )?
            .is_none()
            {
                return Err(PyError::new("KeyError", format!("no resource x{rid}")));
            }
            Ok(rid)
        }
    }
}

/// The person's own facts on a resource (source and producer `user`).
fn user_facts(st: &Store, rid: i64) -> fusion_config::Result<Map<String, Value>> {
    let row = db::one(
        st,
        "SELECT data FROM resource_facts WHERE resource_id = ? AND source = 'user' AND producer = 'user'",
        &[Py::Int(rid.into())],
    )?;
    Ok(row
        .and_then(|r| serde_json::from_str::<Value>(&db::at(&r, "data").to_str()).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default())
}

/// The session's task as the person labelled it (their `task` fact), if they did.
pub fn task_label(st: &Store, rid: i64) -> fusion_config::Result<Option<String>> {
    Ok(user_facts(st, rid)?
        .get("task")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(str::to_string))
}

/// Labels the session's task (empty: takes the label off), keeping the person's other facts.
pub fn set_task(st: &Store, rid: i64, task: &str) -> fusion_config::Result<()> {
    let mut facts = user_facts(st, rid)?;
    if task.trim().is_empty() {
        facts.remove("task");
    } else {
        facts.insert("task".into(), Value::String(task.trim().to_string()));
    }
    model::write_facts(
        st,
        rid,
        Source::User,
        "user",
        &pycompat::from_json(&Value::Object(facts)),
        None,
    )
}

fn frame_url(rid: i64, id: Option<i64>) -> Value {
    id.map_or(Value::Null, |d| {
        Value::String(format!("/api/resources/x{rid}/derivatives/{d}/file"))
    })
}

/// A resource's pairs: each with both frames, the model's guess and the person's review (when there is one), and
/// `final`, the review if any, else the guess. In time order.
pub fn pairs_of(st: &Store, rid: i64) -> fusion_config::Result<Vec<Value>> {
    let rows = db::all(
        st,
        "SELECT a.key, a.t0, a.t1, a.producer, a.data, a.parent_id, \
         (SELECT k.id FROM derivatives k WHERE k.resource_id = a.resource_id AND k.kind = 'keyframe' \
          AND k.key = json_extract(a.data, '$.from') ORDER BY k.id DESC LIMIT 1) AS from_id \
         FROM derivatives a WHERE a.resource_id = ? AND a.kind = 'actions' ORDER BY a.t1, a.key, a.producer",
        &[Py::Int(rid.into())],
    )?;
    let mut by_key: Vec<(String, Map<String, Value>)> = Vec::new();
    for r in &rows {
        let key = db::at(r, "key").to_str();
        let data: Value = serde_json::from_str(&db::at(r, "data").to_str()).unwrap_or(Value::Null);
        let num = |k: &str| match db::at(r, k) {
            Py::Float(x) => json!(x),
            v => db::i(v).map_or(Value::Null, |n| json!(n as f64)),
        };
        let at = match by_key.iter().position(|(k, _)| *k == key) {
            Some(i) => i,
            None => {
                let mut m = Map::new();
                m.insert("key".into(), json!(key));
                m.insert("t0".into(), num("t0"));
                m.insert("t1".into(), num("t1"));
                m.insert("from".into(), json!({"key": data.get("from"), "url": frame_url(rid, db::i(db::at(r, "from_id")))}));
                m.insert(
                    "to".into(),
                    json!({"key": key, "url": frame_url(rid, db::i(db::at(r, "parent_id")))}),
                );
                m.insert("inferred".into(), Value::Null);
                m.insert("reviewed".into(), Value::Null);
                by_key.push((key.clone(), m));
                by_key.len() - 1
            }
        };
        let side = if db::at(r, "producer").to_str() == REVIEWED_BY {
            "reviewed"
        } else {
            "inferred"
        };
        let pick = json!({"changed": data.get("changed"), "app": data.get("app"),
                          "confidence": data.get("confidence"), "items": data.get("items")});
        by_key[at].1.insert(side.into(), pick);
    }
    Ok(by_key
        .into_iter()
        .map(|(_, mut m)| {
            let fin = match m.get("reviewed") {
                Some(v) if !v.is_null() => v.clone(),
                _ => m.get("inferred").cloned().unwrap_or(Value::Null),
            };
            m.insert("final".into(), fin);
            Value::Object(m)
        })
        .collect())
}

/// The person's version of one pair (`{changed, app, actions: [{type, target, text, keys, direction, box}]}`, the
/// model's own shape), kept beside the model's guess under the same keyframe and searchable as `actions` text.
pub fn review_pair(st: &Store, rid: i64, key: &str, body: &Value) -> fusion_config::Result<Value> {
    if !body.get("actions").is_some_and(Value::is_array) {
        return Err(value_error(
            "actions: the steps as a list of {type, target, text, keys, direction, box} (empty: none)",
        ));
    }
    let guess = db::one(
        st,
        "SELECT t0, t1, parent_id, data FROM derivatives WHERE resource_id = ? AND kind = 'actions' AND key = ? \
         AND producer <> ? ORDER BY id DESC LIMIT 1",
        &[Py::Int(rid.into()), Py::Str(key.into()), Py::Str(REVIEWED_BY.into())],
    )?
    .ok_or_else(|| {
        PyError::new("KeyError", format!("no inferred step at {key}: run \"Actions on screen\" on this video first"))
    })?;
    let was: Value = serde_json::from_str(&db::at(&guess, "data").to_str()).unwrap_or(Value::Null);
    let mut given = body.clone();
    if let Some(m) = given.as_object_mut()
        && m.get("app").is_none_or(Value::is_null)
    {
        m.insert("app".into(), was.get("app").cloned().unwrap_or(Value::Null));
    }
    let i = parse(&given);
    let f = |k: &str| match db::at(&guess, k) {
        Py::Float(x) => Some(*x),
        v => db::i(v).map(|n| n as f64),
    };
    let mut d = model::NewDerivative::new(rid, "actions", key, REVIEWED_BY);
    d.t0 = f("t0");
    d.t1 = f("t1");
    d.parent_id = db::i(db::at(&guess, "parent_id"));
    d.data = Some(pycompat::from_json(
        &json!({"items": items(&i), "changed": i.changed, "app": i.app,
        "confidence": Value::Null, "from": was.get("from"), "to": key, "reviewed": true}),
    ));
    let did = model::add_derivative(st, &d)?;
    db::exec(
        st,
        "DELETE FROM resource_text WHERE derivative_id = ?",
        &[Py::Int(did.into())],
    )?;
    db::commit(st)?;
    let text = summary(&i);
    if !text.is_empty() {
        model::add_text(
            st,
            &model::NewText {
                resource_id: rid,
                derivative_id: Some(did),
                kind: "actions".into(),
                t0: d.t1,
                page: None,
                lang: None,
                text,
            },
        )?;
    }
    Ok(json!({"key": key, "reviewed": {"changed": i.changed, "app": i.app, "items": items(&i)}}))
}

fn answer(api: &Arc<Api>, route: &str, req: &Request) -> fusion_config::Result<Reply> {
    let st = api.store()?;
    fusion_resources::schema::ensure(&st)?;
    let rid = resource_of(&st, req.param("id"))?;
    let body = || -> fusion_config::Result<Value> {
        if req.body.iter().all(u8::is_ascii_whitespace) {
            return Ok(json!({}));
        }
        serde_json::from_slice(&req.body)
            .map_err(|e| value_error(format!("the body isn't JSON: {e}")))
    };
    let v = match route {
        "GET /api/resources/{id}/actions" => {
            let pairs = pairs_of(&st, rid)?;
            let reviewed = pairs.iter().filter(|p| !p["reviewed"].is_null()).count();
            json!({"resource": format!("x{rid}"), "task": task_label(&st, rid)?, "pairs": pairs, "reviewed": reviewed})
        }
        "PUT /api/resources/{id}/task" => {
            let b = body()?;
            let task = match b.get("task") {
                Some(Value::String(t)) => t.clone(),
                Some(Value::Null) | None => String::new(),
                _ => {
                    return Err(value_error(
                        "task: what the person is doing in this recording, as text",
                    ));
                }
            };
            set_task(&st, rid, &task)?;
            json!({"resource": format!("x{rid}"), "task": task_label(&st, rid)?})
        }
        _ => review_pair(&st, rid, req.param("key"), &body()?)?,
    };
    Ok(Reply::ok(pycompat::from_json(&v)))
}

// ------------------------------------------------------------------------------------------------ data.actions

/// The prompt each row asks; `{task}` is the session's task.
pub const ACTION_PROMPT: &str =
    "Task: {task}\nThis is the screen now. What does the person do next?";

/// One reviewed (or guessed) step as a row: the screen before it, the task, the actions as JSON.
#[derive(Debug, Clone, PartialEq)]
pub struct Step1 {
    pub t: Option<f64>,
    pub digest: String,
    pub mime: String,
    pub changed: String,
    /// The actions, in the model's answer shape (`[{type, target, text, keys, direction, box}]`).
    pub actions: Value,
    pub reviewed: bool,
}

/// The rows for a session's steps: only reviewed ones unless `with_guesses`, pairs with no action left out, typed text
/// masked (a step whose text had anything masked is left out unless `with_masked`: the screen shows it), at most `max`.
pub fn action_examples(
    steps: &[Step1],
    task: &str,
    prompt: &str,
    flags: (bool, bool, usize),
    slug: &str,
    step: &str,
    mask: &dyn Fn(&str) -> (String, Vec<fusion_datasets::mask::MaskSpan>),
) -> Vec<fusion_datasets::rows::Example> {
    use fusion_datasets::rows::{At, Example, Row, Trace};
    let (with_guesses, with_masked, max) = flags;
    let mut out = Vec::new();
    for s in steps {
        if out.len() >= max {
            break;
        }
        if (!s.reviewed && !with_guesses) || s.actions.as_array().is_none_or(Vec::is_empty) {
            continue;
        }
        let (answer, pii) = mask(&s.actions.to_string());
        if !pii.is_empty() && !with_masked {
            continue;
        }
        let mut row = Row::new("computer.action", prompt.replace("{task}", task), answer);
        row.data = json!({"image": crate::screen_data::image_name(&s.digest, &s.mime), "t0": s.t,
                          "changed": s.changed, "reviewed": s.reviewed});
        row.pii = pii;
        let mut trace = Trace::default();
        trace.step(step);
        out.push(Example::new(
            row,
            At {
                t0: s.t,
                ..At::default()
            },
            trace,
            Some(slug.to_string()),
        ));
    }
    out
}

/// A pair's actions back in the model's answer shape, from results items.
fn answer_actions(items: &Value) -> Value {
    Value::Array(
        items
            .as_array()
            .map(|v| {
                v.iter()
                    .map(|i| {
                        let mut m = Map::new();
                        m.insert(
                            "type".into(),
                            i.get("label").cloned().unwrap_or(Value::Null),
                        );
                        for (from, to) in [
                            ("target", "target"),
                            ("typed", "text"),
                            ("keys", "keys"),
                            ("direction", "direction"),
                        ] {
                            if let Some(t) = i
                                .get(from)
                                .and_then(Value::as_str)
                                .filter(|t| !t.is_empty())
                            {
                                m.insert(to.into(), json!(t));
                            }
                        }
                        if let Some(b) = i.get("box").filter(|b| !b.is_null()) {
                            m.insert("box".into(), b.clone());
                        }
                        Value::Object(m)
                    })
                    .collect()
            })
            .unwrap_or_default(),
    )
}

/// A session's steps with the picture before each: the person's review where there is one, else the model's guess.
fn steps_of(st: &Store, rid: i64) -> fusion_config::Result<Vec<Step1>> {
    let mut out = Vec::new();
    for p in pairs_of(st, rid)? {
        let from = p["from"]["key"].as_str().unwrap_or("").to_string();
        let Some(k) = db::one(
            st,
            "SELECT t0, digest, mime FROM derivatives WHERE resource_id = ? AND kind = 'keyframe' AND key = ? \
             AND digest IS NOT NULL ORDER BY id DESC LIMIT 1",
            &[Py::Int(rid.into()), Py::Str(from)],
        )?
        else {
            continue;
        };
        let digest = db::at(&k, "digest").to_str();
        if digest.len() != 64 || !digest.chars().all(|c| c.is_ascii_hexdigit()) {
            continue;
        }
        out.push(Step1 {
            t: match db::at(&k, "t0") {
                Py::Float(x) => Some(*x),
                v => db::i(v).map(|n| n as f64),
            },
            digest,
            mime: db::at(&k, "mime").to_str(),
            changed: p["final"]["changed"].as_str().unwrap_or("").to_string(),
            actions: answer_actions(&p["final"]["items"]),
            reviewed: !p["reviewed"].is_null(),
        });
    }
    Ok(out)
}

/// `data.actions`: a session's steps (screen, task, action) as examples for computer-use models.
pub struct ActionRows {
    spec: StepSpec,
}

impl ActionRows {
    fn new() -> ActionRows {
        use crate::data::{dataset_param, schema};
        ActionRows {
            spec: StepSpec::new("data.actions", 1, Class::Cpu)
                .title("Screen actions")
                .doc(
                    "Makes examples for computer-use models from a recording whose steps you reviewed (Infer \
                     actions, then each step checked on the video's page): the screen before a step and the session's \
                     task as the prompt, the actions taken as the answer (JSON). Label the session's task first; \
                     typed text is masked, and a step whose text had anything masked is left out.",
                )
                .group("datasets/select")
                .role(Role::Dataset)
                .input(Port::new("resource", PortType::Resource).doc("the video"))
                .output(Port::new("examples", PortType::Examples))
                .accepts(Predicate::Kind { any: vec!["video".into()] })
                .memo(false)
                .params(schema(
                    json!({
                        "dataset": dataset_param(),
                        "prompt": {"type": "string", "default": ACTION_PROMPT, "title": "Prompt",
                                   "description": "What each example asks; {task} is the session's task."},
                        "with_guesses": {"type": "boolean", "default": false, "title": "Keep steps not reviewed",
                                         "description": "Off: only steps you reviewed become rows."},
                        "with_masked": {"type": "boolean", "default": false, "title": "Keep steps with masked text",
                                        "description": "Off: a step whose typed text had a name or a number masked is left out (the screen shows it)."},
                        "max": {"type": "integer", "minimum": 1, "maximum": 5000, "default": 500, "title": "At most",
                                "description": "Examples from one recording."}
                    }),
                    &[],
                    false,
                )),
        }
    }

    /// The step on its own (tests).
    #[cfg(test)]
    pub fn for_tests() -> ActionRows {
        ActionRows::new()
    }
}

#[async_trait::async_trait]
impl Step for ActionRows {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, _inputs: Inputs) -> Result<StepOutputs, StepError> {
        use crate::data::{app, dataset_of, int_param, masker_for, step_name, text_param};
        let app = app(&ctx)?;
        let slug = dataset_of(ctx.params, &[])?;
        let st = app.api.store().map_err(|e| py_failure(&e))?;
        let task = task_label(&st, ctx.resource.id).map_err(|e| py_failure(&e))?.ok_or_else(|| {
            StepError::permanent(
                "label this recording's task first (what the person is doing in it), on its page or with PUT \
                 /api/resources/{id}/task",
            )
            .with_kind("no task")
        })?;
        let prompt = match text_param(ctx.params, "prompt") {
            p if p.trim().is_empty() => ACTION_PROMPT.to_string(),
            p => p,
        };
        let flag = |k: &str| ctx.params.get(k).and_then(Value::as_bool).unwrap_or(false);
        let flags = (
            flag("with_guesses"),
            flag("with_masked"),
            int_param(ctx.params, "max", 500).clamp(1, 5000) as usize,
        );
        let steps = steps_of(&st, ctx.resource.id).map_err(|e| py_failure(&e))?;
        let m = masker_for(app, &slug)?;
        let made = action_examples(
            &steps,
            &task,
            &prompt,
            flags,
            &slug,
            &step_name(&self.spec),
            &|t| m.mask("output", t),
        );
        Ok(StepOutputs::default().value("examples", fusion_datasets::rows::examples_value(&made)))
    }
}
