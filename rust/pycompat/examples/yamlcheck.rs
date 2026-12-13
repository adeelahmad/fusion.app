//! Differential check against PyYAML (rust/tools/yaml_check.py): JSON lines in, JSON lines out.
//! `{"op": "load", "text": ...}` -> `{"repr": repr(value)}` or `{"error": "ScannerError"}`;
//! `{"op": "dump", "value": ..., "flow": b, "unicode": b, "width": n}` -> `{"text": ...}`.

use std::io::{BufRead, Write};

fn main() {
    let stdin = std::io::stdin();
    let mut out = std::io::stdout().lock();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        let Ok(case) = serde_json::from_str::<serde_json::Value>(&line) else {
            continue;
        };
        let answer = match case["op"].as_str() {
            Some("load") => {
                match pycompat::safe_load(case["text"].as_str().unwrap_or(""), "<unicode string>") {
                    Ok(v) => serde_json::json!({"repr": v.repr()}),
                    Err(e) => {
                        serde_json::json!({"error": e.python_type().rsplit('.').next().unwrap_or(""), "message": e.message})
                    }
                }
            }
            Some("dump") => {
                let value = pycompat::from_json(&case["value"]);
                let options = pycompat::DumpOptions {
                    flow: case["flow"].as_bool().unwrap_or(false),
                    allow_unicode: case["unicode"].as_bool().unwrap_or(false),
                    width: case["width"].as_u64().unwrap_or(80) as usize,
                    sort_keys: true,
                };
                serde_json::json!({"text": pycompat::safe_dump(&value, options)})
            }
            _ => serde_json::json!({"error": "bad op"}),
        };
        let _ = writeln!(out, "{answer}");
    }
}
