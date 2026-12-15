//! A plugin node as its manifest declares it (`plugin.yml`'s `nodes`, ADR-027), with its role (unit
//! RL), and the starter plugin `fusion plugin new --role <role>` writes: a manifest with one node of
//! that role, an example reply of the role's shape, and a README.
//!
//! The manifest is read by fusion-plugins (P6) from YAML into [`PluginManifest`]; everything here works
//! on its JSON form, so the engine needs no YAML parser. The template's YAML keeps every value in JSON
//! flow style (YAML is a superset of JSON there), so any YAML reader reads it as the same JSON.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::error::Problem;
use crate::predicate::Predicate;
use crate::step::{Class, Role, StepSpec, kind_ok};
use crate::types::{Port, PortType};

/// A plugin's manifest, as much of it as the engine reads (the rest is P6's).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PluginManifest {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub nodes: Vec<NodeManifest>,
}

/// One node of a plugin: its step kind is `plugin.<plugin>.<id>`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NodeManifest {
    pub id: String,
    /// Required: what the core keeps from its replies ([`Role`]).
    pub role: Role,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub doc: String,
    /// Where the canvas lists it within its role; `plugins/<role>` when left out.
    #[serde(default)]
    pub group: Option<String>,
    #[serde(default = "one")]
    pub version: u32,
    #[serde(default = "cpu")]
    pub class: Class,
    #[serde(default)]
    pub remote: Option<String>,
    #[serde(default)]
    pub inputs: Vec<Port>,
    #[serde(default)]
    pub outputs: Vec<Port>,
    /// A JSON Schema object; none: no params.
    #[serde(default)]
    pub params: Option<Value>,
    /// Left out: the role's default ([`memo_default`]).
    #[serde(default)]
    pub memo: Option<bool>,
    #[serde(default)]
    pub accepts: Option<Predicate>,
    /// A WebAssembly module in the plugin's folder (a WASI command: the job on stdin, the reply on
    /// stdout), run inside Fusion's sandbox: the default kind of node (P6).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wasm: Option<String>,
    /// Or an outside program (argv; `{dir}` is the plugin's folder): runs only once the owner allows the
    /// plugin's programs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exec: Vec<String>,
    /// Or an API call the host makes (ADR-124): `{method, url, headers, query, json | body | form | body_file,
    /// outputs}`, every string a template; only to the plugin's declared hosts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub http: Option<Value>,
    /// Or a program with its arguments filled in (ADR-124): `{argv, stdin, env, stdout, outputs}`; runs only once
    /// the owner allows the plugin's programs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cli: Option<Value>,
    /// Or one tool of an MCP server (ADR-124): `{command | url, tool, arguments, outputs}`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp: Option<Value>,
    #[serde(default)]
    pub timeout_s: Option<f64>,
    /// How long a job that answers `pending` is waited for, from its first `pending` (a day if left out).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_wait_s: Option<f64>,
    /// A WebAssembly node's memory cap in MiB (1024 if left out); a program's, held to it by the OS where the OS
    /// can (ADR-053). Either way the item waits for that much room in Fusion's memory limit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_mb: Option<u64>,
}

fn one() -> u32 {
    1
}

fn cpu() -> Class {
    Class::Cpu
}

/// Whether a node of this role is memoized when its manifest doesn't say: not when it looks elsewhere
/// (a source, a query reading the catalogue) or acts (an output, a control).
pub fn memo_default(role: Role) -> bool {
    !matches!(
        role,
        Role::Source | Role::Output | Role::Control | Role::Query
    )
}

impl NodeManifest {
    /// What it runs, by key: `wasm`, `exec`, `http`, `cli`, `mcp` (one when it's right).
    pub fn runs(&self) -> Vec<&'static str> {
        let mut out = Vec::new();
        if self.wasm.is_some() {
            out.push("wasm");
        }
        if !self.exec.is_empty() {
            out.push("exec");
        }
        if self.http.is_some() {
            out.push("http");
        }
        if self.cli.is_some() {
            out.push("cli");
        }
        if self.mcp.is_some() {
            out.push("mcp");
        }
        out
    }

    /// Whether it starts a program on this computer (`exec`, `cli`, an `mcp` server by `command`): those wait for
    /// the owner's allow.
    pub fn runs_program(&self) -> bool {
        !self.exec.is_empty()
            || self.cli.is_some()
            || self
                .mcp
                .as_ref()
                .is_some_and(|m| m.get("command").is_some())
    }

    /// The program it starts, as words (for what a plugin asks for).
    pub fn program_line(&self) -> Option<String> {
        let words = |v: Option<&Value>| -> Option<String> {
            v.and_then(Value::as_array).map(|a| {
                a.iter()
                    .map(|w| {
                        w.as_str()
                            .map(str::to_string)
                            .unwrap_or_else(|| w.to_string())
                    })
                    .collect::<Vec<_>>()
                    .join(" ")
            })
        };
        if !self.exec.is_empty() {
            return Some(self.exec.join(" "));
        }
        if let Some(c) = &self.cli {
            return words(c.get("argv"));
        }
        self.mcp.as_ref().and_then(|m| words(m.get("command")))
    }

    /// Its step kind in a plugin.
    pub fn kind(&self, plugin: &str) -> String {
        format!("plugin.{plugin}.{}", self.id)
    }

    /// Its spec in a plugin, with the defaults filled in.
    pub fn spec(&self, plugin: &str) -> StepSpec {
        let mut spec = StepSpec::new(&self.kind(plugin), self.version, self.class)
            .title(if self.title.is_empty() {
                &self.id
            } else {
                &self.title
            })
            .doc(&self.doc)
            .group(
                &self
                    .group
                    .clone()
                    .unwrap_or_else(|| format!("plugins/{}", self.role)),
            )
            .role(self.role)
            .memo(self.memo.unwrap_or_else(|| memo_default(self.role)));
        spec.inputs = self.inputs.clone();
        spec.outputs = self.outputs.clone();
        if let Some(p) = &self.params {
            spec.params = p.clone();
        }
        spec.remote = self.remote.clone();
        spec.accepts = self.accepts.clone();
        // what an item holds while it runs, from the app's memory budget (ADR-053): a WebAssembly node its
        // memory cap; a program what it declares
        spec.memory_mb = match &self.wasm {
            Some(_) => Some(self.memory_mb.unwrap_or(1024).clamp(1, 16 * 1024)),
            None => self.memory_mb,
        };
        spec
    }

    /// What's wrong with it in a plugin: its spec's problems, and what it runs (a `wasm` module or an
    /// `exec` program, one of them).
    pub fn check(&self, plugin: &str) -> Vec<Problem> {
        let mut out = self.spec(plugin).check();
        let at = format!("nodes.{}", self.id);
        let runs = self.runs();
        match runs.as_slice() {
            [] => out.push(Problem::new(
                at.clone(),
                "exec",
                "a node needs something to run: a WebAssembly module (wasm), a program (exec or cli), an API call \
                 (http) or an MCP tool (mcp)",
            )),
            [_] => {}
            many => out.push(Problem::new(
                at.clone(),
                "exec",
                if many.len() == 2 {
                    format!("a node runs one thing, not both {} and {}", many[0], many[1])
                } else {
                    format!("a node runs one thing, not {}", many.join(" and "))
                },
            )),
        }
        if let Some(w) = &self.wasm
            && w.trim().is_empty()
        {
            out.push(Problem::new(at.clone(), "wasm", "wasm names no file"));
        }
        for (key, v) in [("http", &self.http), ("cli", &self.cli), ("mcp", &self.mcp)] {
            if let Some(v) = v {
                for why in crate::wrap::problems(key, v) {
                    out.push(Problem::new(at.clone(), key, why));
                }
            }
        }
        out
    }
}

impl PluginManifest {
    /// Its nodes' specs, or every problem with them.
    pub fn specs(&self) -> Result<Vec<StepSpec>, Vec<Problem>> {
        let mut problems = Vec::new();
        if !kind_ok(&self.id) || self.id.contains('.') {
            problems.push(Problem::new(
                "id",
                "id",
                format!(
                    "`{}` isn't a plugin id (a lower-case word of letters, digits, `_` and `-`)",
                    self.id
                ),
            ));
        }
        if self.nodes.is_empty() {
            problems.push(Problem::new("nodes", "nodes", "a plugin has no nodes"));
        }
        for n in &self.nodes {
            problems.extend(n.check(&self.id));
        }
        if problems.is_empty() {
            Ok(self.nodes.iter().map(|n| n.spec(&self.id)).collect())
        } else {
            Err(problems)
        }
    }
}

/// The starter node of a role: its id, ports, params, and the reply a program of that role gives (the
/// shape the core keeps; `files` name paths in the job's work folder).
fn starter(role: Role) -> (&'static str, &'static str, Value, Value, Value) {
    let res = json!({"name": "resource", "type": "Resource", "doc": "the resource it runs on"});
    let port = |name: &str, ty: &PortType, doc: &str| json!({"name": name, "type": ty.to_string(), "doc": doc});
    match role {
        Role::Source => (
            "find",
            "Finds new things to take in and hands them to the run as resources.",
            json!([res]),
            json!([port("found", &PortType::Json, "what it found")]),
            json!({"outputs": {"found": {"count": 1}},
                   "resources": [{"kind": "webpage", "name": "An example page",
                                  "facts": {"url": "https://example.org/"}}]}),
        ),
        Role::Meta => (
            "read_tags",
            "Reads what a resource says about itself and keeps it as facts.",
            json!([res]),
            json!([port("facts", &PortType::Facts, "what it read")]),
            json!({"outputs": {"facts": {"title": "An example"}},
                   "facts": {"title": "An example"}, "facts_source": "embedded"}),
        ),
        Role::Derive => (
            "thumbnail",
            "Changes a resource's form: makes a file from it, kept as a derived file.",
            json!([res]),
            json!([port(
                "file",
                &PortType::File,
                "what it made from the resource"
            )]),
            json!({"outputs": {"file": {"path": "thumb.jpg"}},
                   "files": [{"path": "thumb.jpg", "kind": "thumb", "mime": "image/jpeg"}]}),
        ),
        Role::Extract => (
            "read_text",
            "Reads a resource's meaning: text (indexed and searchable) and facts.",
            json!([res]),
            json!([port("text", &PortType::Text, "the text it read")]),
            json!({"outputs": {"text": "Hello from the example."},
                   "texts": [{"kind": "body", "text": "Hello from the example.", "lang": "en"}],
                   "facts": {"lang": "en"}}),
        ),
        Role::Make => (
            "make",
            "Makes something new from a prompt; Fusion keeps it with this node and its params as its provenance.",
            json!([port("prompt", &PortType::Prompt, "what to make")]),
            json!([port("file", &PortType::File, "what it made")]),
            json!({"outputs": {"file": {"path": "made.txt"}},
                   "files": [{"path": "made.txt", "kind": "text", "mime": "text/plain"}], "cost": 0.0}),
        ),
        Role::Dataset => (
            "keep",
            "Works on a dataset's examples: keeps, changes or drops them.",
            json!([port(
                "examples",
                &PortType::Examples,
                "the examples coming in"
            )]),
            json!([port("examples", &PortType::Examples, "the ones it kept")]),
            json!({"outputs": {"examples": []}}),
        ),
        Role::Output => (
            "send",
            "Sends something out of Fusion. The job's idempotency_key is the same on every try: send it along so a repeat is dropped.",
            json!([port("input", &PortType::Any, "what to send")]),
            json!([port("done", &PortType::Signal, "sent")]),
            json!({"outputs": {"done": true}}),
        ),
        Role::Control => (
            "choose",
            "Steers the run: passes on what comes in, or not.",
            json!([port("input", &PortType::Any, "what comes in")]),
            json!([port("output", &PortType::Any, "what goes on")]),
            json!({"outputs": {"output": "what came in"}}),
        ),
        Role::Query => (
            "look_up",
            "Answers a question from what Fusion has; reads, writes nothing.",
            json!([port("question", &PortType::Text, "what to look up")]),
            json!([port(
                "answer",
                &PortType::Answer,
                "the answer, with its sources"
            )]),
            json!({"outputs": {"answer": {"text": "An answer.", "sources": []}}}),
        ),
    }
}

/// The starter plugin's manifest (JSON) for a role, and the reply its node's program gives.
pub fn template_manifest(plugin: &str, role: Role) -> (Value, Value) {
    let (node, doc, inputs, outputs, reply) = starter(role);
    let title = node.replace('_', " ");
    let title = format!("{}{}", title[..1].to_uppercase(), &title[1..]);
    let manifest = json!({
        "id": plugin,
        "name": plugin,
        "version": "0.1.0",
        "fusion": ">=2.17",
        "nodes": [{
            "id": node,
            "role": role.as_str(),
            "title": title,
            "doc": doc,
            "class": "cpu",
            "inputs": inputs,
            "outputs": outputs,
            "params": {"type": "object", "properties": {}},
            "wasm": format!("{node}.wasm"),
            "timeout_s": 60
        }]
    });
    (manifest, reply)
}

fn flow(v: &Value) -> String {
    serde_json::to_string(v).unwrap_or_default()
}

/// A manifest as YAML: block style for the plugin and its nodes, every value in JSON flow style.
pub fn to_yaml(manifest: &Value) -> String {
    let mut out = String::from(
        "# A Fusion plugin (ADR-027). Each node's role says what Fusion keeps from its replies:\n\
         # source, meta, derive, extract, make, dataset, output, control or query.\n",
    );
    let empty = Map::new();
    let top = manifest.as_object().unwrap_or(&empty);
    for (k, v) in top {
        if k == "nodes" {
            out.push_str("nodes:\n");
            for n in v.as_array().into_iter().flatten() {
                let fields = n.as_object().unwrap_or(&empty);
                for (i, (nk, nv)) in fields.iter().enumerate() {
                    let lead = if i == 0 { "  - " } else { "    " };
                    out.push_str(&format!("{lead}{nk}: {}\n", flow(nv)));
                }
            }
        } else {
            out.push_str(&format!("{k}: {}\n", flow(v)));
        }
    }
    out
}

/// Reads back what [`to_yaml`] writes (and nothing else): the template's own check.
pub fn from_template_yaml(text: &str) -> Result<Value, String> {
    let mut top = Map::new();
    let mut nodes: Vec<Value> = Vec::new();
    let mut in_nodes = false;
    let value = |s: &str| serde_json::from_str::<Value>(s.trim()).map_err(|e| format!("{s}: {e}"));
    for line in text.lines() {
        if line.trim_start().starts_with('#') || line.trim().is_empty() {
            continue;
        }
        if let Some(rest) = line.strip_prefix("  - ") {
            in_nodes = true;
            nodes.push(Value::Object(Map::new()));
            let (k, v) = rest.split_once(": ").ok_or(format!("bad line: {line}"))?;
            if let Some(Value::Object(m)) = nodes.last_mut() {
                m.insert(k.to_string(), value(v)?);
            }
        } else if let Some(rest) = line.strip_prefix("    ") {
            let (k, v) = rest.split_once(": ").ok_or(format!("bad line: {line}"))?;
            match nodes.last_mut() {
                Some(Value::Object(m)) if in_nodes => {
                    m.insert(k.to_string(), value(v)?);
                }
                _ => return Err(format!("a node field outside nodes: {line}")),
            }
        } else if line == "nodes:" {
            in_nodes = true;
        } else {
            in_nodes = false;
            let (k, v) = line.split_once(": ").ok_or(format!("bad line: {line}"))?;
            top.insert(k.to_string(), value(v)?);
        }
    }
    top.insert("nodes".into(), Value::Array(nodes));
    Ok(Value::Object(top))
}

/// The starter plugin's files for a role: `plugin.yml`, `reply.example.json` and `README.md`.
pub fn template(plugin: &str, role: Role) -> Vec<(String, String)> {
    let (manifest, reply) = template_manifest(plugin, role);
    let node = manifest["nodes"][0]["id"]
        .as_str()
        .unwrap_or("node")
        .to_string();
    let keeps = match role.writes() {
        [] => "only the values on its output ports".to_string(),
        ws => format!(
            "the values on its output ports, and {}",
            ws.iter().map(|w| w.words()).collect::<Vec<_>>().join(", ")
        ),
    };
    let readme = format!(
        "# {plugin}\n\n\
         A Fusion plugin with one **{role}** node, `plugin.{plugin}.{node}`.\n\n\
         ## How it runs\n\n\
         `{node}` is a WebAssembly module, `{node}.wasm` in this folder (the `wasm` line in `plugin.yml`). \
         Fusion runs it inside its own sandbox, once per item: no install, the same on every computer. It \
         gets the job as JSON on stdin (`node`, `resource`, `inputs`, `params`, `settings`, `work`, \
         `role`{idem}) and answers with one JSON object on stdout, like `reply.example.json`. It sees only \
         its work folder (`/work`, where files it makes go; it names them in `files`), this folder \
         (`/plugin`, read-only) and the item's file (`/input`, read-only); nothing else. It has no network of its \
         own: it calls the hosts `plugin.yml` lists under `permissions.network` through Fusion (the imports \
         `fusion.http` and `fusion.http_read`, see Fusion's docs). \
         Lines on stderr are its log; `progress 0.5` moves its bar. An answer \
         `{{\"error\": \"...\", \"retry\": true}}` is tried again later; \
         `{{\"pending\": true, \"checkpoint\": {{...}}, \"retry_after_s\": 30}}` asks to be called \
         again with that checkpoint (a long remote job).\n\n\
         Write it in any language that builds a WASI command, for example Rust: \
         `cargo build --release --target wasm32-wasip1`, then copy the `.wasm` file here as `{node}.wasm`. \
         A node can run an outside program instead (`exec: [\"{{dir}}/{node}\"]` in place of `wasm`); \
         Fusion runs those only after you allow the plugin's programs (`fusion plugin allow {plugin}`).\n\n\
         ## What Fusion keeps\n\n\
         A {role} node's replies keep {keeps}. Anything else in a reply fails the item with a message that \
         says so.{make}\n\n\
         Check the plugin with `fusion plugin check <folder>`, try a node with \
         `fusion plugin run <folder> {node}`, and put it in Fusion with `fusion plugin link <folder>`.\n",
        role = role.as_str(),
        idem = if role == Role::Output {
            ", and `idempotency_key`: send it along so the far side drops a repeat"
        } else {
            ""
        },
        make = if role == Role::Make {
            " Its files are kept as made things, with this node and its params as their provenance."
        } else {
            ""
        },
    );
    vec![
        ("plugin.yml".into(), to_yaml(&manifest)),
        (
            "reply.example.json".into(),
            serde_json::to_string_pretty(&reply).unwrap_or_default() + "\n",
        ),
        ("README.md".into(), readme),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_role_has_a_template_that_reads_back_and_checks() {
        for role in Role::ALL {
            let files = template("hello", role);
            let yml = &files[0].1;
            let back = from_template_yaml(yml).unwrap();
            let (want, _) = template_manifest("hello", role);
            assert_eq!(back, want, "{role}");
            let m: PluginManifest = serde_json::from_value(back).unwrap();
            let specs = m.specs().unwrap_or_else(|p| panic!("{role}: {p:?}"));
            assert_eq!(specs[0].role, role);
            assert_eq!(specs[0].group, format!("plugins/{role}"));
            assert_eq!(specs[0].memo, memo_default(role));
            assert!(files[2].1.contains(&format!("**{role}**")));
        }
    }

    #[test]
    fn manifests_need_a_role_and_a_program() {
        let no_role = json!({"id": "x", "nodes": [{"id": "a", "exec": ["a"]}]});
        assert!(serde_json::from_value::<PluginManifest>(no_role).is_err());
        let m: PluginManifest = serde_json::from_value(
            json!({"id": "x", "nodes": [{"id": "a", "role": "output", "memo": true}]}),
        )
        .unwrap();
        let p = m.specs().unwrap_err();
        assert!(p.iter().any(|p| p.code == "exec"), "{p:?}");
        assert!(p.iter().any(|p| p.code == "memo"), "{p:?}");
        let old: PluginManifest = serde_json::from_value(
            json!({"id": "x", "nodes": [{"id": "a", "role": "sink", "exec": ["a"]}]}),
        )
        .unwrap();
        assert_eq!(old.specs().unwrap()[0].role, Role::Output);
    }
}
