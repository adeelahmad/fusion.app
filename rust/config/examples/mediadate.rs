//! For rust/tools/mediadate_check.py: each line of stdin a JSON value (pycompat's markers), each line
//! of stdout select.parse_media_date of it as JSON.

use std::io::BufRead;

fn main() {
    let stdin = std::io::stdin();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        let value: serde_json::Value =
            serde_json::from_str(&line).unwrap_or(serde_json::Value::Null);
        let got = fusion_config::filters::parse_media_date(&pycompat::from_json(&value));
        let out = match got {
            Some(f) => pycompat::to_json(&pycompat::Py::Float(f)),
            None => serde_json::Value::Null,
        };
        println!("{out}");
    }
}
