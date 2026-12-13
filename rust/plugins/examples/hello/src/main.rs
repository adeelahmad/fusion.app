//! An example Fusion plugin node (an extract node): it reads the job on stdin, counts the words of the item's
//! file (in /input), writes a note in its work folder, and answers on stdout.
//!
//! Build: `cargo build --release --target wasm32-wasip1`, then copy
//! `target/wasm32-wasip1/release/hello-plugin.wasm` to `count.wasm` beside plugin.yml.

use std::io::{Read, Write};

use serde_json::{Value, json};

fn main() {
    let mut text = String::new();
    let _ = std::io::stdin().read_to_string(&mut text);
    let job: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    let greeting = job["settings"]["greeting"].as_str().unwrap_or("Hello");
    let name = job["resource"]["name"].as_str().unwrap_or("something");
    let words = job["resource"]["path"]
        .as_str()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .map(|t| t.split_whitespace().count())
        .unwrap_or(0);
    eprintln!("progress 0.5");
    let note = format!("{greeting}, {name}! It has {words} words.");
    let work = job["work"].as_str().unwrap_or("/work");
    let wrote = std::fs::write(format!("{work}/note.txt"), &note).is_ok();
    let mut reply = json!({
        "outputs": {"text": note},
        "texts": [{"kind": "note", "text": note}],
        "facts": {"words": words},
    });
    if wrote {
        reply["files"] = json!([{"path": "note.txt", "kind": "note", "mime": "text/plain"}]);
    }
    let _ = std::io::stdout().write_all(reply.to_string().as_bytes());
}
