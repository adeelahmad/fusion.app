//! `llm.judge` ("Judge with a model"): a model, as a judge, scores each item earlier nodes found (entities, tags,
//! labels, predictions) against the resource's text, 0 to 1, with a reason; the items below the threshold go out on
//! `low` and the rest on `high`, so an `if` (or `low` itself, which carries nothing when every item passed) sends only
//! the doubtful ones on, say to `agent.run` with a frontier model. One call per batch of items, through the app's model
//! client and gate, a lane per server, tokens as the run's cost (as `llm.prompt`).

use std::sync::Arc;

use fusion_flow::step::{
    Class, Inputs, Role, Step, StepCtx, StepEnv, StepOutputs, StepSpec, Values,
};
use fusion_flow::{Port, PortType, ResourceView, StepError};
use serde_json::{Value, json};

use crate::app_of;
use crate::llm::{
    self, Model, as_text, json_answer, message, no_app, schema_with, server_of, text_param,
    with_model,
};

pub fn steps() -> Vec<Arc<dyn Step>> {
    vec![Arc::new(Judge::new())]
}

/// Items scored in one call.
pub const BATCH: usize = 40;

const CRITERIA: &str = "Is the item really there in the text, named, spelled and typed correctly? 1: the text plainly \
says so; 0.5: it is unclear or only implied; 0: it isn't there, or it is wrong.";

/// `llm.judge`.
pub struct Judge {
    spec: StepSpec,
}

impl Judge {
    fn new() -> Judge {
        Judge {
            spec: StepSpec::new("llm.judge", 1, Class::Remote)
                .title("Judge with a model")
                .doc(
                    "A model scores each item it is given (entities, tags, labels, predictions: a list, or an object \
                     holding one under items, entities or tags) against the resource's text, 0 to 1, with a reason. \
                     The items under the threshold go out on `low`, the rest on `high`; `low` carries nothing when \
                     every item passed, so what hangs off it runs only when something was doubtful.",
                )
                .group("external/llm")
                .role(Role::Extract)
                .input(Port::new("items", PortType::Json).doc("what to judge"))
                .input(
                    Port::new("text", PortType::Text)
                        .optional()
                        .doc("the evidence; left unconnected: the resource's transcript or text"),
                )
                .input(Port::new("resource", PortType::Resource).optional())
                .output(Port::new("items", PortType::Json).doc(
                    "every item, each with `confidence` (0 to 1) and `reason`",
                ))
                .output(Port::new("low", PortType::Json).doc(
                    "the items under the threshold (nothing when there are none)",
                ))
                .output(Port::new("high", PortType::Json).doc("the items at or over it"))
                .output(Port::new("verdict", PortType::Json).doc(
                    "{low_count, high_count, min_confidence, mean_confidence, threshold, low}: for an if",
                ))
                .output(Port::new("model", PortType::Json).doc(
                    "how it was made: endpoint, provider, model, executor, tokens",
                ))
                .remote("llm:main")
                .params(schema_with(
                    json!({
                        "criteria": {"type": "string", "default": CRITERIA, "title": "Criteria",
                                     "description": "What a score means."},
                        "threshold": {"type": "number", "minimum": 0, "maximum": 1, "default": 0.7, "title": "Threshold",
                                      "description": "Items scored under it go out on `low`."},
                        "text_chars": {"type": "integer", "minimum": 0, "maximum": 400000, "default": 24000,
                                       "title": "Evidence given",
                                       "description": "How much of the text goes with each call (0: none)."}
                    }),
                    &[],
                )),
        }
    }
}

/// The items in what came: a list, or an object's `items`, `entities` or `tags` (else its first list), or one value.
pub fn items_in(v: &Value) -> Vec<Value> {
    match v {
        Value::Array(a) => a.clone(),
        Value::Object(o) => ["items", "entities", "tags", "labels", "predictions"]
            .iter()
            .find_map(|k| o.get(*k).and_then(Value::as_array).cloned())
            .or_else(|| o.values().find_map(|x| x.as_array().cloned()))
            .unwrap_or_else(|| vec![v.clone()]),
        Value::Null => Vec::new(),
        other => vec![other.clone()],
    }
}

/// How an item is shown to the judge.
fn shown(item: &Value) -> String {
    match item {
        Value::String(s) => s.clone(),
        other => serde_json::to_string(other).unwrap_or_default(),
    }
}

/// The answer's shape for a batch of `n` items.
fn batch_schema(n: usize) -> Value {
    json!({"type": "array", "minItems": n, "maxItems": n, "items": {"type": "object", "required": ["n", "confidence"],
        "properties": {"n": {"type": "integer", "minimum": 1, "maximum": n},
                       "confidence": {"type": "number", "minimum": 0, "maximum": 1},
                       "reason": {"type": "string"}}}})
}

/// An item with its score: an object gets `confidence` and `reason`; anything else becomes `{label, confidence, reason}`.
pub fn scored(item: &Value, confidence: f64, reason: &str) -> Value {
    let mut o = match item {
        Value::Object(o) => o.clone(),
        Value::String(s) => {
            let mut m = serde_json::Map::new();
            m.insert("label".into(), json!(s));
            m
        }
        other => {
            let mut m = serde_json::Map::new();
            m.insert("label".into(), json!(shown(other)));
            m
        }
    };
    o.insert("confidence".into(), json!(confidence));
    o.insert("reason".into(), json!(reason));
    Value::Object(o)
}

/// The scored items split at the threshold, and the verdict.
pub fn split(items: &[Value], threshold: f64) -> (Vec<Value>, Vec<Value>, Value) {
    let conf = |v: &Value| v["confidence"].as_f64().unwrap_or(0.0);
    let (low, high): (Vec<Value>, Vec<Value>) =
        items.iter().cloned().partition(|v| conf(v) < threshold);
    let min = items
        .iter()
        .map(conf)
        .fold(None, |m: Option<f64>, c| Some(m.map_or(c, |m| m.min(c))));
    let mean =
        (!items.is_empty()).then(|| items.iter().map(conf).sum::<f64>() / items.len() as f64);
    let verdict = json!({"low_count": low.len(), "high_count": high.len(), "min_confidence": min,
                         "mean_confidence": mean, "threshold": threshold, "low": low});
    (low, high, verdict)
}

#[async_trait::async_trait]
impl Step for Judge {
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
        inputs: &Values,
        env: &StepEnv,
    ) -> Option<Value> {
        let reads = !inputs.get("text").is_some_and(|v| !v.is_null());
        llm::extra_for(params, resource, reads, env)
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let app = app_of(ctx.env).ok_or_else(no_app)?;
        let items = items_in(inputs.get("items").unwrap_or(&Value::Null));
        let threshold = ctx
            .params
            .get("threshold")
            .and_then(Value::as_f64)
            .unwrap_or(0.7)
            .clamp(0.0, 1.0);
        if items.is_empty() {
            let (_, _, verdict) = split(&[], threshold);
            return Ok(StepOutputs::default()
                .value("items", json!([]))
                .value("low", Value::Null)
                .value("high", json!([]))
                .value("verdict", verdict));
        }
        let evidence = match inputs.get("text").filter(|v| !v.is_null()) {
            Some(v) => as_text(v),
            None => llm::resource_text(app, ctx.resource)?.text(),
        };
        let chars = ctx
            .params
            .get("text_chars")
            .and_then(Value::as_u64)
            .unwrap_or(24_000) as usize;
        let n = evidence.chars().count();
        let mut evidence: String = evidence.chars().take(chars).collect();
        if n > chars {
            evidence.push_str("\n… (the rest of the text is left out)");
        }
        let mut criteria = text_param(ctx.params, "criteria");
        if criteria.is_empty() {
            criteria = CRITERIA.to_string();
        }
        let mut model = Model::for_node(app, ctx.params)?;
        let system = model.system(
            "You are a careful judge. Score only from the evidence you're given; when it doesn't settle an item, \
             score it low and say why. Write reasons in {output_language}.",
            false,
        )?;
        let mut out_items: Vec<Value> = Vec::with_capacity(items.len());
        let batches: Vec<Vec<Value>> = items.chunks(BATCH).map(<[Value]>::to_vec).collect();
        let total = batches.len();
        for (b, batch) in batches.into_iter().enumerate() {
            if ctx.cancel.is_cancelled() {
                return Err(StepError::cancelled());
            }
            let listed = batch
                .iter()
                .enumerate()
                .map(|(i, it)| format!("{}. {}", i + 1, shown(it)))
                .collect::<Vec<_>>()
                .join("\n");
            let schema = batch_schema(batch.len());
            let user = format!(
                "Score each item below.\n\nCriteria: {criteria}\n\nItems:\n{listed}\n\nEvidence ({}):\n<text>\n{evidence}\n</text>\n\n\
                 Reply with only a JSON array, one object per item in order: {{\"n\": <item number>, \"confidence\": <0 to 1>, \
                 \"reason\": \"<a few words>\"}}.",
                llm::reference(ctx.resource)
            );
            let system = system.clone();
            let what = format!("{} (llm.judge {}/{total})", ctx.node, b + 1);
            let (scores, back) = with_model(&ctx, model, move |m| {
                let mut messages = vec![message("system", system), message("user", user)];
                let answer = m.chat(&messages, &what)?;
                match json_answer(&answer, &schema) {
                    Ok(v) => Ok(v),
                    Err(why) => {
                        messages.push(message("assistant", answer));
                        messages.push(message(
                            "user",
                            format!("That reply doesn't work: {why}. Reply again with only the JSON array."),
                        ));
                        let again = m.chat(&messages, &what)?;
                        json_answer(&again, &schema).map_err(|why| {
                            StepError::permanent(format!(
                                "the judge's answer isn't the JSON asked for, twice: {why}"
                            ))
                            .with_kind("json shape")
                            .with_detail(again.chars().take(2000).collect::<String>())
                        })
                    }
                }
            })
            .await?;
            model = back;
            let scores = scores.as_array().cloned().unwrap_or_default();
            for (i, it) in batch.iter().enumerate() {
                let s = scores
                    .iter()
                    .find(|s| s["n"].as_u64() == Some(i as u64 + 1))
                    .or_else(|| scores.get(i));
                let c = s.and_then(|s| s["confidence"].as_f64()).unwrap_or(0.0);
                let r = s.and_then(|s| s["reason"].as_str()).unwrap_or_default();
                out_items.push(scored(it, c, r));
            }
            (ctx.progress)((b + 1) as f64 / total as f64);
        }
        let (low, high, verdict) = split(&out_items, threshold);
        let mut out = StepOutputs::default()
            .value("items", json!(out_items))
            .value(
                "low",
                if low.is_empty() {
                    Value::Null
                } else {
                    json!(low)
                },
            )
            .value("high", json!(high))
            .value("verdict", verdict)
            .value("model", model.about());
        out.cost = model.cost();
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn items_scored_and_split() {
        assert_eq!(items_in(&json!({"entities": ["Ali", "Lahore"]})).len(), 2);
        assert_eq!(items_in(&json!(["a"])).len(), 1);
        assert!(items_in(&Value::Null).is_empty());
        let a = scored(&json!("Ali"), 0.9, "named twice");
        let b = scored(
            &json!({"label": "Lahor", "type": "Location"}),
            0.3,
            "misspelt",
        );
        assert_eq!(
            a,
            json!({"label": "Ali", "confidence": 0.9, "reason": "named twice"})
        );
        assert_eq!(b["type"], "Location");
        let (low, high, v) = split(&[a, b], 0.7);
        assert_eq!((low.len(), high.len()), (1, 1));
        assert_eq!(v["low_count"], 1);
        assert_eq!(v["min_confidence"], 0.3);
    }
}
