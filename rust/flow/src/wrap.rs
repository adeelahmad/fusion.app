//! The shapes of the three nodes that need no code (ADR-124): `http` (an API call), `cli` (a program with its
//! arguments filled in) and `mcp` (one tool of an MCP server), checked when a plugin is read. They run in
//! fusion-plugins; here is only what a manifest must say.

use serde_json::Value;

/// The `stdout` forms a `cli` node takes.
pub const CLI_STDOUT: [&str; 3] = ["text", "json", "reply"];
/// The bodies an `http` node may send (one of them).
pub const HTTP_BODIES: [&str; 4] = ["json", "body", "form", "body_file"];
/// The methods an `http` node may use.
pub const HTTP_METHODS: [&str; 7] = ["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS"];

fn words(v: Option<&Value>) -> Option<Vec<&str>> {
    v?.as_array()?.iter().map(Value::as_str).collect()
}

fn outputs_problems(v: &Value, out: &mut Vec<String>) {
    match v.get("outputs") {
        None | Some(Value::Null) => {}
        Some(Value::Object(m)) => {
            for (port, ptr) in m {
                match ptr.as_str() {
                    Some(p) if p.is_empty() || p.starts_with('/') => {}
                    _ => out.push(format!(
                        "outputs.{port} is a JSON pointer into the answer (\"/a/0/b\", or \"\" for all of it)"
                    )),
                }
            }
        }
        Some(_) => {
            out.push("outputs maps an output port to a JSON pointer: {text: \"/answer\"}".into())
        }
    }
}

/// What's wrong with a node's `http`, `cli` or `mcp` value (`key` names which).
pub fn problems(key: &str, v: &Value) -> Vec<String> {
    let mut out = Vec::new();
    if !v.is_object() {
        return vec![format!("{key} is a map of its settings")];
    }
    match key {
        "http" => {
            match v.get("url").and_then(Value::as_str) {
                Some(u) if !u.trim().is_empty() => {}
                _ => out.push("http needs a url".into()),
            }
            if let Some(m) = v.get("method") {
                let ok = m
                    .as_str()
                    .is_some_and(|m| HTTP_METHODS.contains(&m.to_ascii_uppercase().as_str()));
                if !ok {
                    out.push(format!("http.method is one of {}", HTTP_METHODS.join(", ")));
                }
            }
            let bodies: Vec<&str> = HTTP_BODIES
                .iter()
                .copied()
                .filter(|b| v.get(*b).is_some())
                .collect();
            if bodies.len() > 1 {
                out.push(format!("http sends one body, not {}", bodies.join(" and ")));
            }
            if let Some(f) = v.get("body_file")
                && f.as_str() != Some("input")
            {
                out.push("http.body_file is `input` (the item's file)".into());
            }
            for k in ["headers", "query", "form"] {
                if let Some(m) = v.get(k)
                    && !m.is_object()
                {
                    out.push(format!("http.{k} is a map"));
                }
            }
            outputs_problems(v, &mut out);
        }
        "cli" => {
            match words(v.get("argv")) {
                Some(a) if !a.is_empty() && !a[0].trim().is_empty() => {}
                _ => out.push(
                    "cli needs argv: the program and its arguments, as a list of words".into(),
                ),
            }
            if let Some(s) = v.get("stdout") {
                let ok = s.as_str().is_some_and(|s| CLI_STDOUT.contains(&s));
                if !ok {
                    out.push(format!("cli.stdout is one of {}", CLI_STDOUT.join(", ")));
                }
            }
            if let Some(e) = v.get("env")
                && !e.is_object()
            {
                out.push("cli.env is a map".into());
            }
            outputs_problems(v, &mut out);
        }
        "mcp" => {
            let command = v.get("command");
            let url = v.get("url");
            match (command, url) {
                (Some(_), Some(_)) => {
                    out.push("mcp reaches its server by command or by url, not both".into())
                }
                (None, None) => {
                    out.push("mcp needs its server: a command (a program) or a url".into())
                }
                (Some(c), None) => {
                    if !words(Some(c)).is_some_and(|a| !a.is_empty()) {
                        out.push(
                            "mcp.command is the server's program and arguments, as a list of words"
                                .into(),
                        );
                    }
                }
                (None, Some(u)) => {
                    if !u
                        .as_str()
                        .is_some_and(|u| u.starts_with("https://") || u.starts_with("http://"))
                    {
                        out.push("mcp.url is the server's address (https://…)".into());
                    }
                }
            }
            match v.get("tool").and_then(Value::as_str) {
                Some(t) if !t.trim().is_empty() => {}
                _ => out.push("mcp needs the tool's name".into()),
            }
            if let Some(a) = v.get("arguments")
                && !a.is_object()
            {
                out.push("mcp.arguments is a map".into());
            }
            outputs_problems(v, &mut out);
        }
        other => out.push(format!("`{other}` isn't a kind of node")),
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn http_shapes() {
        assert!(problems("http", &json!({"url": "https://a.b/x", "json": {}})).is_empty());
        assert!(!problems("http", &json!({"json": {}})).is_empty());
        assert!(!problems("http", &json!({"url": "u", "json": {}, "body": ""})).is_empty());
        assert!(!problems("http", &json!({"url": "u", "method": "FETCH"})).is_empty());
        assert!(!problems("http", &json!({"url": "u", "outputs": {"text": "answer"}})).is_empty());
        assert!(problems("http", &json!({"url": "u", "outputs": {"text": "/a/0"}})).is_empty());
    }

    #[test]
    fn cli_and_mcp_shapes() {
        assert!(problems("cli", &json!({"argv": ["echo", "{{inputs.text}}"]})).is_empty());
        assert!(!problems("cli", &json!({"argv": []})).is_empty());
        assert!(!problems("cli", &json!({"argv": ["x"], "stdout": "xml"})).is_empty());
        assert!(problems("mcp", &json!({"command": ["srv"], "tool": "t"})).is_empty());
        assert!(problems("mcp", &json!({"url": "https://m.example/mcp", "tool": "t"})).is_empty());
        assert!(!problems("mcp", &json!({"tool": "t"})).is_empty());
        assert!(
            !problems(
                "mcp",
                &json!({"command": ["a"], "url": "https://x", "tool": "t"})
            )
            .is_empty()
        );
        assert!(!problems("nope", &json!({})).is_empty());
    }
}
