//! Each Ask conversation's own settings: its model, its sources (and the ways of searching the recordings),
//! its depth and budgets. A conversation starts from the defaults (Settings › Ask); what it changes is kept
//! for it alone (ask.db's chat_settings) and never changes the defaults. A question is asked with the
//! defaults, then its conversation's own settings, then what the question itself gives.

use serde_json::{Map, Value, json};

/// What a conversation's settings are (a question's words and its chat aren't).
/// `assistant`: the conversation is the assistant's (ADR-129), kept so it stays one wherever it goes on.
/// `act`: an Ask conversation that can do things in Fusion too (ADR-154).
pub const KEYS: [&str; 18] = [
    "endpoint",
    "model",
    "recordings",
    "conversations",
    "web",
    "folders",
    "search",
    "depth",
    "steps",
    "minutes",
    "pages",
    "report",
    "dirs",
    "sandbox_write",
    "sandbox_on",
    "fixes",
    "assistant",
    "act",
];

/// Only the settings in a value (its keys that are settings, and given).
pub fn pick(v: &Value) -> Value {
    let mut out = Map::new();
    for k in KEYS {
        if let Some(x) = v.get(k).filter(|x| !x.is_null()) {
            out.insert(k.to_string(), x.clone());
        }
    }
    Value::Object(out)
}

/// The settings a question is asked with: `base` (the defaults), then each layer over it in turn (the
/// conversation's own, then the question's). A layer that changes the depth without saying its budgets gets
/// that depth's (`budgets`: steps and minutes for a depth). The ways of searching are merged one by one.
pub fn resolve(base: &Value, layers: &[&Value], budgets: &dyn Fn(&str) -> (u32, u32)) -> Value {
    let mut out = match pick(base) {
        Value::Object(m) => m,
        _ => Map::new(),
    };
    for layer in layers {
        let Value::Object(given) = pick(layer) else {
            continue;
        };
        let depth_before = out.get("depth").cloned();
        for (k, v) in &given {
            if k == "search"
                && let (Some(Value::Object(have)), Value::Object(more)) = (out.get_mut("search"), v)
            {
                for (kind, on) in more {
                    have.insert(kind.clone(), on.clone());
                }
                continue;
            }
            out.insert(k.clone(), v.clone());
        }
        if let Some(Value::String(depth)) = given.get("depth")
            && depth_before.as_ref().and_then(Value::as_str) != Some(depth.as_str())
        {
            let (steps, minutes) = budgets(depth);
            if !given.contains_key("steps") {
                out.insert("steps".into(), json!(steps));
            }
            if !given.contains_key("minutes") {
                out.insert("minutes".into(), json!(minutes));
            }
        }
    }
    Value::Object(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn budgets(depth: &str) -> (u32, u32) {
        match depth {
            "deep" => (30, 20),
            "collect" => (120, 30),
            _ => (8, 5),
        }
    }

    fn defaults() -> Value {
        json!({"endpoint": "main", "model": "m1", "recordings": true, "conversations": false, "web": false, "folders": [],
               "search": {"words": true, "meaning": true, "graph": true}, "depth": "quick", "steps": 8, "minutes": 5,
               "pages": 8, "report": false})
    }

    #[test]
    fn a_conversation_starts_from_the_defaults_and_keeps_its_own() {
        let d = defaults();
        // nothing of its own: the defaults
        assert_eq!(resolve(&d, &[&json!({})], &budgets), d);
        // its own over the defaults; what the question gives over both
        let own = json!({"model": "m2", "web": true, "conversations": true, "search": {"meaning": false}, "depth": "deep", "steps": 50});
        let asked = json!({"question": "q", "chat_id": 3, "steps": 12, "folders": ["f1"]});
        let got = resolve(&d, &[&own, &asked], &budgets);
        assert_eq!(got["model"], "m2");
        assert_eq!(got["endpoint"], "main");
        assert_eq!(
            (
                got["web"].as_bool(),
                got["conversations"].as_bool(),
                got["recordings"].as_bool()
            ),
            (Some(true), Some(true), Some(true))
        );
        assert_eq!(
            got["search"],
            json!({"words": true, "meaning": false, "graph": true})
        );
        assert_eq!(
            (
                got["depth"].as_str(),
                got["steps"].as_u64(),
                got["minutes"].as_u64()
            ),
            (Some("deep"), Some(12), Some(20))
        );
        assert_eq!(got["folders"], json!(["f1"]));
        assert!(got.get("question").is_none() && got.get("chat_id").is_none());
        // a depth changed without its budgets takes that depth's; the defaults themselves don't move
        let deeper = resolve(&d, &[&json!({"depth": "collect"})], &budgets);
        assert_eq!(
            (deeper["steps"].as_u64(), deeper["minutes"].as_u64()),
            (Some(120), Some(30))
        );
        assert_eq!(d["depth"], "quick");
        let same = resolve(&d, &[&json!({"depth": "quick", "steps": 3})], &budgets);
        assert_eq!(
            (same["steps"].as_u64(), same["minutes"].as_u64()),
            (Some(3), Some(5))
        );
        // nulls and keys that aren't settings are left out of what's kept
        assert_eq!(
            pick(&json!({"web": null, "depth": "deep", "question": "x"})),
            json!({"depth": "deep"})
        );
    }
}
