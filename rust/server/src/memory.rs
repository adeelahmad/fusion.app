//! Settings › Memory (ADR-053): Fusion's memory limit, set by the owner and applied to the process's budget
//! (`fusion_memory`), and its routes: `GET /api/memory` (the limit, what's in use, the models kept, the work
//! running and waiting), `PUT /api/memory` (`limit_mb`, `idle_minutes`), `POST /api/memory/unload` (let every
//! model nobody is using go now).

use std::time::Duration;

use fusion_config::memory::{self as prefs, Memory};
use fusion_config::settings::Paths;
use fusion_reads::api::{Api, Reply, Request};
use serde_json::{Value, json};

/// The budget's settings from what the owner set: a process Fusion started for a transcription run takes the
/// limit it was given ([`fusion_memory::ENV`]) over them.
pub fn config(m: Memory) -> fusion_memory::Config {
    fusion_memory::Config {
        limit: fusion_memory::from_env().unwrap_or(m.limit_mb.saturating_mul(fusion_memory::MIB)),
        idle: Duration::from_secs(m.idle_minutes.saturating_mul(60)),
    }
}

/// Apply what the owner set to this process (at start).
pub fn start(paths: &Paths) {
    fusion_memory::configure(config(prefs::load(paths)));
}

fn reply(status: u16, body: &Value) -> Reply {
    Reply::Json {
        status,
        body: pycompat::from_json(body),
    }
}

/// The status with the setting and where it's kept, and the computer's memory.
pub fn status(paths: &Paths) -> Value {
    let mut s = fusion_memory::global().status();
    let set = prefs::load(paths);
    if let Value::Object(m) = &mut s {
        m.insert("set_limit_mb".into(), json!(set.limit_mb));
        m.insert("set_idle_minutes".into(), json!(set.idle_minutes));
        m.insert("where".into(), json!(prefs::location(paths)));
        m.insert(
            "total_mb".into(),
            json!(fusion_memory::total_memory().div_ceil(fusion_memory::MIB)),
        );
        m.insert("min_limit_mb".into(), json!(prefs::MIN_LIMIT_MB));
        m.insert("os_limits".into(), json!(os_limits()));
    }
    s
}

/// What the OS does for the programs Fusion starts, for the page.
fn os_limits() -> &'static str {
    if cfg!(target_os = "linux") {
        "Programs Fusion starts are held to it by the system (RLIMIT_DATA)."
    } else if cfg!(windows) {
        "Programs Fusion starts are held to it by the system (a Job Object)."
    } else {
        "macOS has no per-program memory limit that works, so programs Fusion starts are counted, not capped."
    }
}

fn number(v: Option<&Value>) -> Option<u64> {
    match v? {
        Value::Number(n) => n
            .as_u64()
            .or_else(|| n.as_f64().map(|f| f.max(0.0).round() as u64)),
        Value::String(s) if s.trim().is_empty() => Some(0),
        Value::String(s) => s.trim().parse().ok(),
        Value::Null => Some(0),
        _ => None,
    }
}

fn put(api: &Api, req: &Request) -> Reply {
    let Ok(Value::Object(body)) = serde_json::from_slice::<Value>(&req.body) else {
        return reply(
            400,
            &json!({"error": "a JSON object: {\"limit_mb\": 8192, \"idle_minutes\": 10}"}),
        );
    };
    let mut m = prefs::load(&api.paths);
    if body.contains_key("limit_mb") {
        match number(body.get("limit_mb")) {
            Some(n) => m.limit_mb = n,
            None => {
                return reply(
                    400,
                    &json!({"error": "limit_mb: a number of MB, or 0 for no limit"}),
                );
            }
        }
    }
    if body.contains_key("idle_minutes") {
        match number(body.get("idle_minutes")) {
            Some(n) => m.idle_minutes = n,
            None => {
                return reply(
                    400,
                    &json!({"error": "idle_minutes: a number of minutes, or 0 for never"}),
                );
            }
        }
    }
    match prefs::save(&api.paths, m) {
        Ok(m) => {
            fusion_memory::configure(config(m));
            reply(200, &status(&api.paths))
        }
        Err(e) => reply(400, &json!({"error": e.message})),
    }
}

pub fn handle(api: &Api, route: &str, req: &Request) -> Option<fusion_config::Result<Reply>> {
    Some(Ok(match route {
        "GET /api/memory" => reply(200, &status(&api.paths)),
        "PUT /api/memory" => put(api, req),
        "POST /api/memory/unload" => {
            let gone = fusion_memory::global().unload_idle(None);
            let mut s = status(&api.paths);
            if let Value::Object(m) = &mut s {
                m.insert("unloaded".into(), json!(gone));
            }
            reply(200, &s)
        }
        _ => return None,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_from_the_page() {
        assert_eq!(number(Some(&json!(8192))), Some(8192));
        assert_eq!(number(Some(&json!("4096"))), Some(4096));
        assert_eq!(number(Some(&json!(""))), Some(0));
        assert_eq!(number(Some(&Value::Null)), Some(0));
        assert_eq!(number(Some(&json!("lots"))), None);
    }
}
