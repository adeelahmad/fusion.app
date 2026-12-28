//! The job a node gets on stdin and the replies it gives on stdout.

use std::io::{Read, Write};

use serde_json::{Value, json};

/// The job, as Fusion sends it.
pub fn read() -> Value {
    let mut text = String::new();
    let _ = std::io::stdin().read_to_string(&mut text);
    serde_json::from_str(&text).unwrap_or(Value::Null)
}

/// Writes the reply.
pub fn write(reply: &Value) {
    let _ = std::io::stdout().write_all(reply.to_string().as_bytes());
}

/// Not finished: call again after `after_s` with `checkpoint` (its `message` is shown to the owner).
pub fn pending(checkpoint: Value, after_s: u64) -> Value {
    json!({"pending": true, "checkpoint": checkpoint, "retry_after_s": after_s})
}

/// How far the trainer is, from the end of its `progress.jsonl` (a reply's body), kept in the checkpoint for Fusion
/// to show. Nothing readable there leaves what was known.
pub fn keep_progress(checkpoint: &mut Value, body: Option<&str>) {
    let lines: Vec<Value> = body
        .unwrap_or("")
        .lines()
        .filter(|l| l.len() < 4096)
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter(Value::is_object)
        .collect();
    if !lines.is_empty() {
        checkpoint["progress"] = json!(lines[lines.len().saturating_sub(3)..]);
    }
}

/// Finished: the result's file in the work folder.
pub fn done(result: &str, facts: Value) -> Value {
    json!({"outputs": {"result": result}, "facts": facts})
}

/// Stopped as asked.
pub fn stopped() -> Value {
    json!({"outputs": {"stopped": true}})
}

/// Failed, with what to do.
pub fn fail(message: impl Into<String>) -> Value {
    json!({"error": message.into()})
}

/// A value the call gives (`params.<key>`), else the setting: a trial or a check may ask for another GPU or
/// instance than the plugin's settings name (`""` when neither is set).
pub fn chosen<'a>(job: &'a Value, key: &str) -> &'a str {
    match job["params"][key].as_str().map(str::trim) {
        Some(v) if !v.is_empty() => v,
        _ => setting(job, key),
    }
}

/// The most seconds a run may take: the plugin's "Stop after this many hours" (4 when unset), or less when the
/// call asks for less (`params.max_hours`, as a trial does); never under 5 minutes or over 72 hours.
pub fn max_seconds(job: &Value) -> u64 {
    let set = job["settings"]["max_hours"].as_f64().unwrap_or(4.0);
    let h = match job["params"]["max_hours"].as_f64() {
        Some(asked) if asked > 0.0 => asked.min(set),
        _ => set,
    };
    (h.clamp(5.0 / 60.0, 72.0) * 3600.0) as u64
}

/// One line of a `check`'s report: what was tried, whether it worked, and what came back or what to do.
pub fn step(what: &str, ok: bool, detail: impl Into<String>) -> Value {
    json!({"what": what, "ok": ok, "detail": detail.into()})
}

/// A `check`'s reply: `outputs.checks` (each [`step`]) and `outputs.ok` (all of them worked).
pub fn checked(steps: Vec<Value>, extra: Value) -> Value {
    let ok = steps.iter().all(|s| s["ok"] == true);
    let mut out = json!({"ok": ok, "checks": steps});
    if let (Some(o), Some(e)) = (out.as_object_mut(), extra.as_object()) {
        o.extend(e.clone());
    }
    json!({"outputs": out})
}

/// A setting as text (`""` when unset).
pub fn setting<'a>(job: &'a Value, key: &str) -> &'a str {
    job["settings"][key].as_str().unwrap_or("").trim()
}

/// Failed, with what to do and what's known of the run (`usd`: what the provider billed for it).
pub fn fail_with(message: impl Into<String>, facts: Value) -> Value {
    json!({"error": message.into(), "facts": facts})
}

/// A required setting, or what to do.
pub fn need<'a>(job: &'a Value, key: &str, label: &str) -> Result<&'a str, String> {
    match setting(job, key) {
        "" => Err(format!(
            "{label} isn't set: set it in Settings › Plugins, then train again"
        )),
        v => Ok(v),
    }
}

/// Seconds since 1970.
pub fn now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

/// The size of a file of the work folder.
pub fn size(work: &str, name: &str) -> Result<u64, String> {
    std::fs::metadata(format!("{work}/{name}"))
        .map(|m| m.len())
        .map_err(|e| format!("{name}: {e}"))
}

/// A name a cloud takes (letters, digits and `-`, at most `max`).
pub fn slug(s: &str, max: usize) -> String {
    let mut out: String = s
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    out.truncate(max);
    out.trim_matches('-').to_string()
}
