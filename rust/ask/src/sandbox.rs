//! `bash`: a real shell for a conversation, in a microVM (microsandbox, ADR-031) bound to the folders the
//! person added to that conversation and its attachments, with no network. Read-only unless the person
//! allowed writing for that conversation. Fusion's own tools (the ones the question may use, the MCP
//! server's) are commands inside it: `search_words budget london --limit 5`, `graph_walk e12 --hops 2`,
//! `fusion help`. Their arguments become the tool's parameters.
//!
//! The commands reach Fusion over files, never the network: `/fusion/bin/fusion` writes its arguments
//! (NUL-separated) to `/fusion/rpc/<id>.req`; while the command runs, the host picks requests up, runs
//! the tool with the question's own sources (so the same folders, scope and citations), and writes
//! `<id>.res` (the exit code on the first line, then the output). `/fusion` is the conversation's own
//! folder in Fusion's home, mounted read-write; nothing else of the home is.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Map, Value, json};

/// How long one command may run.
pub const TIMEOUT: Duration = Duration::from_secs(120);
/// The most of a command's output the model gets.
pub const MAX_OUTPUT: usize = 30_000;
/// The most Fusion tool calls one command may make.
pub const MAX_BRIDGED: usize = 40;

pub use fusion_sandbox::{Exec, ExecFuture, HostShell, IMAGE, Mount, Output, Place, Plan};

/// A conversation's sandbox, ready to run commands.
#[derive(Clone)]
pub struct Sandbox {
    pub plan: Plan,
    pub exec: Arc<dyn Exec>,
    /// Its attachments, readable until the last of these is dropped.
    #[expect(dead_code, reason = "held for what dropping it does")]
    opened: Option<Arc<Readable>>,
}

/// A conversation's attachments while a shell may read them; locked again after, when the library is.
struct Readable(PathBuf);

impl Readable {
    fn new(dir: &Path) -> std::io::Result<Readable> {
        fusion_crypt::door::leave_open(dir)?;
        Ok(Readable(dir.to_path_buf()))
    }
}

impl Drop for Readable {
    fn drop(&mut self) {
        let _ = fusion_crypt::door::lock_up(&self.0);
    }
}

/// The microVM on this machine, when this build has it (`--features sandbox`).
pub fn default_exec() -> Option<Arc<dyn Exec>> {
    fusion_sandbox::local()
}

fn hash8(s: &str) -> String {
    // FNV-1a: a stable name for the same mounts, not a secret
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{:08x}", h as u32)
}

/// A guest name for a folder: letters, digits, `-`, `_` and `.`.
fn guest_name(label: &str) -> String {
    let s: String = label
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let s = s.trim_matches('.').to_string();
    if s.is_empty() { "folder".into() } else { s }
}

impl Sandbox {
    /// The sandbox for a conversation: `folders` (label, real path) at `/work/<label>`, writable when
    /// `write`; `attachments` read-only at `/work/attachments`; `bridge` (the conversation's own folder
    /// in Fusion's home, made here) at `/fusion`. A folder that holds Fusion's home is left out.
    pub fn new(
        exec: Arc<dyn Exec>,
        chat_id: i64,
        folders: &[(String, PathBuf)],
        attachments: Option<&Path>,
        write: bool,
        bridge: PathBuf,
        home: &Path,
    ) -> Result<Sandbox, String> {
        let home = std::fs::canonicalize(home).unwrap_or_else(|_| home.to_path_buf());
        let (mut mounts, mut opened) = (Vec::new(), None);
        let mut taken: Vec<String> = vec!["attachments".into()];
        for (label, real) in folders {
            if home.starts_with(real) || real.starts_with(&home) {
                continue;
            }
            let base = guest_name(label);
            let mut name = base.clone();
            let mut k = 2;
            while taken.contains(&name) {
                name = format!("{base}-{k}");
                k += 1;
            }
            taken.push(name.clone());
            mounts.push(Mount::new(real.clone(), format!("/work/{name}"), write));
        }
        if let Some(a) = attachments {
            // (a shell in there knows nothing of Fusion's lock: they're readable while it may run)
            if fusion_crypt::door::has_key() {
                let r = Readable::new(a)
                    .map_err(|e| format!("the attachments can't be opened: {e}"))?;
                opened = Some(Arc::new(r));
            }
            mounts.push(Mount::read(a, "/work/attachments"));
        }
        std::fs::create_dir_all(bridge.join("bin"))
            .and_then(|_| std::fs::create_dir_all(bridge.join("rpc")))
            .map_err(|e| format!("the sandbox's folder: {e}"))?;
        let key = mounts
            .iter()
            .map(|m| format!("{}={}:{}", m.guest, m.host.display(), m.write))
            .collect::<Vec<_>>()
            .join(";");
        Ok(Sandbox {
            plan: Plan {
                name: format!("fusion-chat-{chat_id}-{}", hash8(&key)),
                mounts,
                bridge: Some(bridge),
                labels: vec![
                    ("fusion.by".into(), "chat".into()),
                    ("fusion.what".into(), format!("Chat {chat_id}'s shell")),
                    ("fusion.chat".into(), chat_id.to_string()),
                ],
                ..Plan::default()
            },
            exec,
            opened,
        })
    }

    /// The bridge folder (`/fusion`).
    pub fn bridge(&self) -> &Path {
        self.plan.bridge.as_deref().unwrap_or(Path::new(""))
    }

    /// For the model: what's where.
    pub fn describe(&self) -> String {
        let mut out: Vec<String> = self
            .plan
            .mounts
            .iter()
            .map(|m| {
                format!(
                    "{} ({})",
                    m.guest,
                    if m.write { "read-write" } else { "read-only" }
                )
            })
            .collect();
        if out.is_empty() {
            out.push("no folders: /work is empty".into());
        }
        out.join(", ")
    }

    /// Write `/fusion/bin`: the `fusion` command and one per tool (`search_words`, also `search-words`).
    pub fn write_commands(&self, specs: &[Value]) -> Result<(), String> {
        let bin = self.bridge().join("bin");
        let put = |name: &str, body: &str| -> Result<(), String> {
            let p = bin.join(name);
            std::fs::write(&p, body).map_err(|e| format!("the sandbox's commands: {e}"))?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755))
                    .map_err(|e| format!("the sandbox's commands: {e}"))?;
            }
            Ok(())
        };
        put("fusion", FUSION_SH)?;
        // `/fusion/tools`: one JSON file per tool (its name, description and parameters, as the model sees them)
        // and a README, so an agent can `ls`, `cat` and `grep` them like files.
        let tools = self.bridge().join("tools");
        let _ = std::fs::remove_dir_all(&tools);
        std::fs::create_dir_all(&tools).map_err(|e| format!("the sandbox's tools folder: {e}"))?;
        for t in specs {
            let f = &t["function"];
            if let Some(name) = f["name"]
                .as_str()
                .filter(|n| !n.is_empty() && !n.contains(['/', '.']))
            {
                let body = serde_json::to_string_pretty(f).unwrap_or_default();
                std::fs::write(tools.join(format!("{name}.json")), body + "\n")
                    .map_err(|e| format!("the sandbox's tools folder: {e}"))?;
            }
        }
        std::fs::write(tools.join("README.md"), tools_readme(specs))
            .map_err(|e| format!("the sandbox's tools folder: {e}"))?;
        for name in tool_names(specs) {
            let body = format!(
                "#!/bin/sh\nexec \"${{FUSION_BRIDGE:-/fusion}}/bin/fusion\" {name} \"$@\"\n"
            );
            put(&name, &body)?;
            if name.contains('_') {
                put(&name.replace('_', "-"), &body)?;
            }
        }
        Ok(())
    }

    /// The requests waiting (each taken off the queue), oldest first.
    pub fn take_requests(&self) -> Vec<Request> {
        let rpc = self.bridge().join("rpc");
        let mut found: Vec<(std::time::SystemTime, PathBuf)> = std::fs::read_dir(&rpc)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|x| x == "req"))
            .map(|e| {
                (
                    e.metadata()
                        .and_then(|m| m.modified())
                        .unwrap_or(std::time::UNIX_EPOCH),
                    e.path(),
                )
            })
            .collect();
        found.sort();
        let mut out = Vec::new();
        for (_, p) in found {
            let Ok(bytes) = std::fs::read(&p) else {
                continue;
            };
            let _ = std::fs::remove_file(&p);
            let argv = bytes
                .split(|b| *b == 0)
                .map(|a| String::from_utf8_lossy(a).to_string())
                .collect::<Vec<_>>();
            // the last NUL ends the last argument
            let argv = match argv.split_last() {
                Some((last, rest)) if last.is_empty() => rest.to_vec(),
                _ => argv,
            };
            out.push(Request {
                res: p.with_extension("res"),
                argv,
            });
        }
        out
    }

    /// Answer a request: the exit code, then the text.
    pub fn answer(&self, r: &Request, code: i32, text: &str) {
        let tmp = r.res.with_extension("restmp");
        let mut body = format!("{code}\n{text}");
        if !body.ends_with('\n') {
            body.push('\n');
        }
        if std::fs::write(&tmp, body).is_ok() {
            let _ = std::fs::rename(&tmp, &r.res);
        }
    }

    /// The script the shell runs: Fusion's commands on the PATH, in /work, then the command.
    pub fn script(command: &str) -> String {
        format!(
            "export PATH=\"${{FUSION_BRIDGE:-/fusion}}/bin:$PATH\"\ncd \"${{FUSION_WORK:-/work}}\" 2>/dev/null\n{command}\n"
        )
    }

    /// Clear what an earlier command left in the queue.
    pub fn clear_queue(&self) {
        for e in std::fs::read_dir(self.bridge().join("rpc"))
            .into_iter()
            .flatten()
            .flatten()
        {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// A Fusion command asked for from inside the sandbox.
#[derive(Debug, Clone)]
pub struct Request {
    pub argv: Vec<String>,
    res: PathBuf,
}

/// What a command line asks of Fusion.
#[derive(Debug, Clone, PartialEq)]
pub enum Cli {
    /// Run this tool with these parameters.
    Call(String, Value),
    /// Print this (help), exit 0.
    Print(String),
    /// Print this to the person (a mistake in the command line), exit 2.
    Wrong(String),
}

fn tool_names(specs: &[Value]) -> Vec<String> {
    specs
        .iter()
        .filter_map(|t| t["function"]["name"].as_str().map(str::to_string))
        .collect()
}

fn spec_of<'a>(specs: &'a [Value], name: &str) -> Option<&'a Value> {
    specs
        .iter()
        .map(|t| &t["function"])
        .find(|f| f["name"].as_str() == Some(name))
}

fn first_sentence(s: &str) -> &str {
    match s.find(". ") {
        Some(i) => &s[..=i],
        None => s,
    }
}

/// `fusion help`: every command, one line each.
pub fn help(specs: &[Value]) -> String {
    let mut out = String::from(
        "Fusion's tools, as commands (the same results and citations as the tools):\n",
    );
    for t in specs {
        let f = &t["function"];
        out.push_str(&format!(
            "  {:<22} {}\n",
            f["name"].as_str().unwrap_or_default(),
            first_sentence(f["description"].as_str().unwrap_or_default())
        ));
    }
    out.push_str("\n<command> --help shows its options. The first words go to its main option: search_words budget london --limit 5\n");
    out
}

/// `/fusion/tools/README.md`: how the folder works, then every command.
pub fn tools_readme(specs: &[Value]) -> String {
    format!(
        "# Fusion's tools\n\nEach tool is a command on PATH and a file here: `<name>.json` holds its description and \
         parameters. Run `<name> --help` for its options, `<name> --json '{{...}}'` to pass them all at once, and \
         `fusion search <words>` to find a tool by what it does.\n\n```\n{}```\n",
        help(specs)
    )
}

/// `fusion search <words>`: the tools whose name or description has the most of the words, best first.
pub fn search(specs: &[Value], words: &[String]) -> String {
    let words: Vec<String> = words
        .iter()
        .flat_map(|w| w.split_whitespace())
        .map(str::to_lowercase)
        .filter(|w| !w.is_empty())
        .collect();
    if words.is_empty() {
        return help(specs);
    }
    let mut hits: Vec<(usize, &str, &str)> = specs
        .iter()
        .map(|t| &t["function"])
        .filter_map(|f| {
            let name = f["name"].as_str()?;
            let about = f["description"].as_str().unwrap_or_default();
            let hay = format!("{} {}", name.replace('_', " "), about).to_lowercase();
            let n = words.iter().filter(|w| hay.contains(w.as_str())).count();
            (n > 0).then_some((n, name, about))
        })
        .collect();
    hits.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(b.1)));
    if hits.is_empty() {
        return format!(
            "No tool matches {:?}. `fusion help` lists them all.\n",
            words.join(" ")
        );
    }
    let mut out = String::new();
    for (_, name, about) in hits.into_iter().take(15) {
        out.push_str(&format!("  {name:<22} {}\n", first_sentence(about)));
    }
    out
}

/// `<tool> --help`: its options, from its parameters.
pub fn tool_help(f: &Value) -> String {
    let name = f["name"].as_str().unwrap_or_default();
    let req: Vec<&str> = f["parameters"]["required"]
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let props = f["parameters"]["properties"]
        .as_object()
        .cloned()
        .unwrap_or_default();
    let main = main_param(f);
    let mut out = format!(
        "{name}{}: {}\n\nOptions:\n",
        main.as_deref()
            .map(|m| format!(" <{m}>"))
            .unwrap_or_default(),
        f["description"].as_str().unwrap_or_default()
    );
    for (k, v) in &props {
        let ty = v["type"].as_str().unwrap_or("string");
        let mut line = format!("  --{k} <{ty}>");
        if req.contains(&k.as_str()) {
            line.push_str(" (required)");
        }
        if let Some(e) = v["enum"].as_array() {
            let e: Vec<&str> = e.iter().filter_map(Value::as_str).collect();
            line.push_str(&format!(" one of: {}", e.join(", ")));
        }
        if let Some(d) = v["description"].as_str() {
            line.push_str(&format!("  {d}"));
        }
        out.push_str(&line);
        out.push('\n');
    }
    if props.is_empty() {
        out.push_str("  (none)\n");
    }
    out.push_str("  --json '<object>'  all the parameters at once, as JSON\n");
    out
}

/// The parameter the first words go to: the first required one, else the first.
fn main_param(f: &Value) -> Option<String> {
    f["parameters"]["required"]
        .as_array()
        .and_then(|a| a.first())
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| {
            f["parameters"]["properties"]
                .as_object()
                .and_then(|o| o.keys().next().cloned())
        })
}

fn typed(name: &str, key: &str, ty: &str, raw: &str) -> Result<Value, String> {
    let bad = |what: &str| format!("{name}: --{key} takes {what}, not {raw:?}");
    Ok(match ty {
        "integer" => json!(
            raw.trim()
                .parse::<i64>()
                .map_err(|_| bad("a whole number"))?
        ),
        "number" => json!(raw.trim().parse::<f64>().map_err(|_| bad("a number"))?),
        "boolean" => match raw.trim().to_ascii_lowercase().as_str() {
            "true" | "yes" | "1" | "on" => json!(true),
            "false" | "no" | "0" | "off" => json!(false),
            _ => return Err(bad("true or false")),
        },
        "array" => json!(
            raw.split(',')
                .map(str::trim)
                .filter(|x| !x.is_empty())
                .collect::<Vec<_>>()
        ),
        "object" => serde_json::from_str(raw).map_err(|_| bad("a JSON object"))?,
        _ => json!(raw),
    })
}

/// A command line (the tool's name first) as a tool call: `--key value` and `--key=value` by the
/// parameter's type (`--max-chars` is `max_chars`; a true/false option alone is true; a list takes
/// commas), the first words (joined) to its main parameter, `--json '{...}'` for all of them.
pub fn parse_cli(argv: &[String], specs: &[Value]) -> Cli {
    let Some((name, rest)) = argv.split_first() else {
        return Cli::Print(help(specs));
    };
    let name = name.replace('-', "_");
    if matches!(name.as_str(), "search" | "find") {
        return Cli::Print(search(specs, rest));
    }
    if matches!(name.as_str(), "help" | "__help" | "_h" | "list" | "tools") {
        return match rest.first() {
            Some(t) => match spec_of(specs, &t.replace('-', "_")) {
                Some(f) => Cli::Print(tool_help(f)),
                None => Cli::Wrong(format!("fusion: no command {t:?}\n\n{}", help(specs))),
            },
            None => Cli::Print(help(specs)),
        };
    }
    let Some(f) = spec_of(specs, &name) else {
        return Cli::Wrong(format!("fusion: no command {name:?}\n\n{}", help(specs)));
    };
    let props = f["parameters"]["properties"]
        .as_object()
        .cloned()
        .unwrap_or_default();
    let ty_of = |k: &str| -> String {
        props
            .get(k)
            .and_then(|v| v["type"].as_str())
            .unwrap_or("string")
            .to_string()
    };
    let mut args = Map::new();
    let mut words: Vec<String> = Vec::new();
    let mut i = 0;
    while i < rest.len() {
        let a = &rest[i];
        i += 1;
        if a == "--help" || a == "-h" {
            return Cli::Print(tool_help(f));
        }
        if a == "--" {
            words.extend(rest[i..].iter().cloned());
            break;
        }
        let Some(opt) = a.strip_prefix("--") else {
            words.push(a.clone());
            continue;
        };
        let (key, inline) = match opt.split_once('=') {
            Some((k, v)) => (k.replace('-', "_"), Some(v.to_string())),
            None => (opt.replace('-', "_"), None),
        };
        if key == "json" {
            let raw = match inline {
                Some(v) => v,
                None if i < rest.len() => {
                    i += 1;
                    rest[i - 1].clone()
                }
                None => return Cli::Wrong(format!("{name}: --json needs a JSON object")),
            };
            match serde_json::from_str::<Value>(&raw) {
                Ok(Value::Object(m)) => args.extend(m),
                _ => return Cli::Wrong(format!("{name}: --json needs a JSON object")),
            }
            continue;
        }
        if !props.contains_key(&key) {
            let known: Vec<String> = props.keys().map(|k| format!("--{k}")).collect();
            return Cli::Wrong(format!(
                "{name}: no option --{key} (it takes {})",
                if known.is_empty() {
                    "none".into()
                } else {
                    known.join(", ")
                }
            ));
        }
        let ty = ty_of(&key);
        let raw = match inline {
            Some(v) => v,
            None if ty == "boolean"
                && (i >= rest.len()
                    || !matches!(
                        rest[i].to_ascii_lowercase().as_str(),
                        "true" | "false" | "yes" | "no" | "1" | "0" | "on" | "off"
                    )) =>
            {
                "true".into()
            }
            None if i < rest.len() => {
                i += 1;
                rest[i - 1].clone()
            }
            None => return Cli::Wrong(format!("{name}: --{key} needs a value")),
        };
        match typed(&name, &key, &ty, &raw) {
            Ok(v) => {
                args.insert(key, v);
            }
            Err(e) => return Cli::Wrong(e),
        }
    }
    if !words.is_empty() {
        match main_param(f) {
            Some(m) if !args.contains_key(&m) => {
                let ty = ty_of(&m);
                match typed(&name, &m, &ty, &words.join(" ")) {
                    Ok(v) => {
                        args.insert(m, v);
                    }
                    Err(e) => return Cli::Wrong(e),
                }
            }
            _ => {
                return Cli::Wrong(format!(
                    "{name}: unexpected {:?} (see {name} --help)",
                    words.join(" ")
                ));
            }
        }
    }
    let req: Vec<&str> = f["parameters"]["required"]
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    if let Some(missing) = req.iter().find(|k| !args.contains_key(**k)) {
        return Cli::Wrong(format!("{name}: --{missing} is needed\n\n{}", tool_help(f)));
    }
    Cli::Call(name, Value::Object(args))
}

/// A command's output for the model: its exit code, then what it printed (cut to fit).
pub fn report(out: &Output, bridged: usize) -> String {
    let mut text = format!("exit {}", out.code);
    if bridged > 0 {
        text.push_str(&format!(
            " ({bridged} Fusion command{})",
            if bridged == 1 { "" } else { "s" }
        ));
    }
    text.push('\n');
    text.push_str(&out.stdout);
    if !out.stderr.trim().is_empty() {
        if !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str("[stderr]\n");
        text.push_str(&out.stderr);
    }
    cut(&text, MAX_OUTPUT)
}

fn cut(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let head: String = s.chars().take(max * 2 / 3).collect();
    let tail: String = {
        let v: Vec<char> = s.chars().collect();
        v[v.len() - max / 3..].iter().collect()
    };
    format!(
        "{head}\n[... cut: the output was too long; narrow the command or page it with head/tail/sed -n ...]\n{tail}"
    )
}

const FUSION_SH: &str = r#"#!/bin/sh
# Fusion's tools from inside the sandbox: fusion <tool> [words] [--option value ...]; fusion help
B="${FUSION_BRIDGE:-/fusion}"
n=0
id="$$"
while [ -e "$B/rpc/$id.req" ] || [ -e "$B/rpc/$id.res" ]; do n=$((n+1)); id="$$-$n"; done
req="$B/rpc/$id"
: > "$req.tmp" || { echo "fusion: can't reach Fusion" >&2; exit 3; }
for a in "$@"; do printf '%s\0' "$a" >> "$req.tmp"; done
mv "$req.tmp" "$req.req"
n=0
while [ ! -f "$req.res" ]; do
  n=$((n+1))
  if [ "$n" -gt 1800 ]; then rm -f "$req.req"; echo "fusion: no answer from Fusion" >&2; exit 3; fi
  sleep 0.1
done
code=$(head -n 1 "$req.res")
tail -n +2 "$req.res"
rm -f "$req.res"
exit "${code:-1}"
"#;

#[cfg(test)]
mod tests {
    use super::*;

    fn specs() -> Vec<Value> {
        vec![
            crate::tools::function(
                "search_words",
                "Search the recordings by their words. More.",
                json!({"query": {"type": "string"}, "limit": {"type": "integer"}}),
                &["query"],
            ),
            crate::tools::function(
                "search_files",
                "Search files.",
                json!({"pattern": {"type": "string"}, "literal": {"type": "boolean"}, "glob": {"type": "string"}}),
                &["pattern"],
            ),
            crate::tools::function(
                "graph_walk",
                "Walk the graph.",
                json!({"from": {"type": "string"}, "to": {"type": "string"}, "hops": {"type": "integer"}}),
                &["from"],
            ),
            crate::tools::function("list_speakers", "Voices.", json!({}), &[]),
        ]
    }

    fn argv(s: &[&str]) -> Vec<String> {
        s.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn command_lines_become_tool_calls() {
        let sp = specs();
        assert_eq!(
            parse_cli(
                &argv(&["search_words", "budget", "london", "--limit", "5"]),
                &sp
            ),
            Cli::Call(
                "search_words".into(),
                json!({"query": "budget london", "limit": 5})
            )
        );
        assert_eq!(
            parse_cli(&argv(&["search-words", "--query=x OR y", "--limit=3"]), &sp),
            Cli::Call(
                "search_words".into(),
                json!({"query": "x OR y", "limit": 3})
            )
        );
        assert_eq!(
            parse_cli(
                &argv(&["search_files", "--literal", "a.b", "--glob", "*.md"]),
                &sp
            ),
            Cli::Call(
                "search_files".into(),
                json!({"literal": true, "glob": "*.md", "pattern": "a.b"})
            )
        );
        assert_eq!(
            parse_cli(
                &argv(&["graph_walk", "e12", "--hops", "2", "--to", "Lahore"]),
                &sp
            ),
            Cli::Call(
                "graph_walk".into(),
                json!({"hops": 2, "to": "Lahore", "from": "e12"})
            )
        );
        assert_eq!(
            parse_cli(
                &argv(&["graph_walk", "--json", r#"{"from":"v3","hops":3}"#]),
                &sp
            ),
            Cli::Call("graph_walk".into(), json!({"from": "v3", "hops": 3}))
        );
        assert_eq!(
            parse_cli(&argv(&["list_speakers"]), &sp),
            Cli::Call("list_speakers".into(), json!({}))
        );
    }

    #[test]
    fn mistakes_and_help_are_said_plainly() {
        let sp = specs();
        assert!(
            matches!(parse_cli(&argv(&["search_words", "--limit", "x", "q"]), &sp), Cli::Wrong(e) if e.contains("whole number"))
        );
        assert!(
            matches!(parse_cli(&argv(&["search_words", "--nope", "1"]), &sp), Cli::Wrong(e) if e.contains("--query"))
        );
        assert!(
            matches!(parse_cli(&argv(&["search_words"]), &sp), Cli::Wrong(e) if e.contains("--query is needed"))
        );
        assert!(
            matches!(parse_cli(&argv(&["list_speakers", "who"]), &sp), Cli::Wrong(e) if e.contains("unexpected"))
        );
        assert!(
            matches!(parse_cli(&argv(&["rm_everything"]), &sp), Cli::Wrong(e) if e.contains("no command"))
        );
        assert!(
            matches!(parse_cli(&argv(&["help"]), &sp), Cli::Print(h) if h.contains("search_words") && h.contains("graph_walk") && !h.contains("More."))
        );
        assert!(matches!(parse_cli(&argv(&[]), &sp), Cli::Print(h) if h.contains("list_speakers")));
        assert!(
            matches!(parse_cli(&argv(&["search_words", "--help"]), &sp), Cli::Print(h) if h.contains("--limit <integer>") && h.contains("(required)"))
        );
        assert!(
            matches!(parse_cli(&argv(&["help", "graph-walk"]), &sp), Cli::Print(h) if h.contains("--hops"))
        );
    }

    #[test]
    fn mounts_leave_out_the_home_and_name_each_folder() {
        let root = std::env::temp_dir().join(format!("fusion-sb-{}", fastrand::u64(..)));
        let (a, b, home) = (root.join("a b"), root.join("x/a b"), root.join("home"));
        for d in [&a, &b, &home] {
            std::fs::create_dir_all(d).unwrap();
        }
        let folders = vec![
            ("a b".to_string(), a.clone()),
            ("a b".to_string(), b.clone()),
            ("all".to_string(), root.clone()),
        ];
        let sb = Sandbox::new(
            Arc::new(HostShell),
            7,
            &folders,
            Some(&home.join("ask-chats/7/files")),
            false,
            home.join("ask-chats/7/sandbox"),
            &home,
        )
        .unwrap();
        let guests: Vec<&str> = sb.plan.mounts.iter().map(|m| m.guest.as_str()).collect();
        assert_eq!(guests, ["/work/a_b", "/work/a_b-2", "/work/attachments"]);
        assert!(sb.plan.mounts.iter().all(|m| !m.write));
        assert!(sb.plan.name.starts_with("fusion-chat-7-"));
        let w = Sandbox::new(
            Arc::new(HostShell),
            7,
            &folders[..1],
            None,
            true,
            home.join("ask-chats/7/sandbox"),
            &home,
        )
        .unwrap();
        assert!(w.plan.mounts[0].write);
        assert_ne!(w.plan.name, sb.plan.name);
        assert!(sb.describe().contains("/work/attachments (read-only)"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn the_commands_reach_fusion_over_files() {
        let root = std::env::temp_dir().join(format!("fusion-sb-{}", fastrand::u64(..)));
        let work = root.join("notes");
        std::fs::create_dir_all(&work).unwrap();
        std::fs::write(work.join("a.txt"), "hello\n").unwrap();
        let sb = Sandbox::new(
            Arc::new(HostShell),
            1,
            &[("notes".into(), work.clone())],
            None,
            false,
            root.join("bridge"),
            &root.join("home"),
        )
        .unwrap();
        let sp = specs();
        sb.write_commands(&sp).unwrap();
        let script = Sandbox::script(
            "cat a.txt; search_words 'party' --limit 2 | tr a-z A-Z; search-words; echo \"code $?\"; fusion help | head -1; ls \"${FUSION_BRIDGE:-/fusion}/tools\" | grep -c json; fusion search words | head -1",
        );
        let mut exec = sb.exec.run(&sb.plan, &script, Duration::from_secs(20));
        let mut seen = Vec::new();
        let out = loop {
            tokio::select! {
                out = &mut exec => break out.unwrap(),
                _ = tokio::time::sleep(Duration::from_millis(50)) => {
                    for r in sb.take_requests() {
                        match parse_cli(&r.argv, &sp) {
                            Cli::Call(n, a) => { seen.push((n.clone(), a.clone())); sb.answer(&r, 0, &format!("{n} {a}")) }
                            Cli::Print(t) => sb.answer(&r, 0, &t),
                            Cli::Wrong(t) => sb.answer(&r, 2, &t),
                        }
                    }
                }
            }
        };
        assert_eq!(out.code, 0, "{out:?}");
        assert!(out.stdout.starts_with("hello\n"), "{}", out.stdout);
        assert!(
            out.stdout.contains(r#"SEARCH_WORDS {"#)
                && out.stdout.contains(r#""QUERY":"PARTY""#)
                && out.stdout.contains(r#""LIMIT":2"#),
            "{}",
            out.stdout
        );
        assert!(out.stdout.contains("--query is needed"), "{}", out.stdout);
        assert!(out.stdout.contains("code 2"), "{}", out.stdout);
        assert!(
            out.stdout.contains("Fusion's tools, as commands"),
            "{}",
            out.stdout
        );
        assert!(
            out.stdout.contains(&format!("\n{}\n", sp.len())),
            "one JSON file per tool: {}",
            out.stdout
        );
        assert!(out.stdout.contains("  search_words"), "{}", out.stdout);
        assert!(root.join("bridge/tools/README.md").exists());
        assert_eq!(
            seen,
            vec![(
                "search_words".to_string(),
                json!({"query": "party", "limit": 2})
            )]
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn long_output_is_cut_in_the_middle() {
        let out = Output {
            code: 1,
            stdout: "x".repeat(MAX_OUTPUT * 2),
            stderr: "oops".into(),
        };
        let r = report(&out, 2);
        assert!(r.starts_with("exit 1 (2 Fusion commands)\n"));
        assert!(r.contains("[... cut"));
        assert!(r.ends_with("oops"));
        assert!(r.chars().count() < MAX_OUTPUT + 200);
    }
}
