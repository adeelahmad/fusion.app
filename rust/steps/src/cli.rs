//! `exec.cli` (ADR-061): a command-line program run as a node, as Rivet's shell node does it. The command is a
//! template filled from the node's inputs (`{a}` to `{d}`, a part of one as `{a/path}`), the resource's file
//! (`{file}`, read-only) and a folder for what it writes (`{out}`); every filled value is shell-quoted. It runs in the
//! microVM the chat's shell uses (ADR-031: no network, only those two folders), so a build without
//! `--features sandbox` shows it blocked. How it ended goes out as `code` and `ok`, and on `succeeded` or `failed`,
//! so the flow can branch on it.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use fusion_ask::sandbox::{self, Exec, Mount, Output, Plan};
use fusion_flow::step::{
    Class, Inputs, Readiness, Role, Step, StepCtx, StepEnv, StepOutputs, StepSpec,
};
use fusion_flow::{Port, PortType, StepError};
use serde_json::{Value, json};

use crate::app_of;
use crate::meta::file_of;

/// The inputs a command can name.
pub const INPUTS: [&str; 4] = ["a", "b", "c", "d"];
/// Where the resource's folder is in the VM, and the folder for what the command writes.
pub const GUEST_IN: &str = "/work/in";
pub const GUEST_OUT: &str = "/work/out";
/// The most of stdout or stderr kept.
pub const MAX_TEXT: usize = 1 << 20;

pub fn steps() -> Vec<Arc<dyn Step>> {
    vec![Arc::new(Cli::new(None))]
}

/// `exec.cli`: a program run in the sandbox, on this machine or a node (`run_on`, ADR-100).
pub struct Cli {
    spec: StepSpec,
    /// A fixed runner (tests); None: the one for the node's `run_on`.
    exec: Option<Arc<dyn Exec>>,
}

impl Cli {
    fn new(exec: Option<Arc<dyn Exec>>) -> Cli {
        let mut spec = StepSpec::new("exec.cli", 1, Class::Cpu)
            .title("Run a program")
            .doc(
                "Runs a command-line program in a sandbox (a small Linux VM with no network) and passes on what it \
                 printed. The command is a template: {a} to {d} are this node's inputs (a part of one as {a/field}), \
                 {file} is the resource's file (read-only) and {out} a folder for what it writes; each value is \
                 quoted for the shell. `succeeded` or `failed` carries on by how it ended, so the flow can branch.",
            )
            .group("control")
            .role(Role::Make)
            .memory_mb(512);
        for name in INPUTS {
            spec = spec.input(
                Port::new(name, PortType::Any)
                    .optional()
                    .doc("a value the command can name"),
            );
        }
        spec = spec
            .output(Port::new("stdout", PortType::Text).doc("what it printed"))
            .output(Port::new("stderr", PortType::Text).doc("what it printed as errors"))
            .output(Port::new("code", PortType::Json).doc("its exit code"))
            .output(Port::new("ok", PortType::Json).doc("true when it exited with 0"))
            .output(Port::new("json", PortType::Json).doc("what it printed, read as JSON (when asked)"))
            .output(Port::new("files", PortType::Json).doc("the names of the files it wrote in {out}"))
            .output(Port::new("succeeded", PortType::Any).doc("what it printed, when it exited with 0"))
            .output(Port::new("failed", PortType::Any).doc("its errors, when it didn't"))
            .params(json!({
                "type": "object",
                "properties": {
                    "command": {"type": "string", "title": "Command",
                                "description": "The command line, with {a}..{d}, {a/field}, {file}, {out} and {resource} filled in (quoted). {{ and }} are braces."},
                    "timeout": {"type": "integer", "minimum": 1, "maximum": 3600, "default": 120,
                                "title": "Time limit (seconds)"},
                    "json": {"type": "boolean", "default": false, "title": "Read what it prints as JSON"},
                    "fail_on_error": {"type": "boolean", "default": false, "title": "Stop the flow when it fails",
                                      "description": "Off: a failed command goes out on `failed` and the flow carries on."},
                    "image": {"type": "string", "default": sandbox::IMAGE, "title": "Image",
                              "description": "The Linux image the VM runs (fetched on first use)."},
                    "run_on": {"type": "string", "default": "", "title": "Run on", "format": "sandbox-place",
                               "description": "Where the VM runs: empty for Settings › Sandboxes' choice, `here`, or `node:<id>`. On a node it gets the resource's file and sends back what the program wrote, over a private network or the mesh only."}
                },
                "required": ["command"]
            }));
        Cli { spec, exec }
    }

    /// The step with its own shell (tests).
    #[doc(hidden)]
    pub fn with_exec(exec: Arc<dyn Exec>) -> Cli {
        Cli::new(Some(exec))
    }
}

/// Quotes `s` for a POSIX shell.
pub fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// A value as a command sees it: text as it is, anything else as compact JSON.
fn as_arg(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// The command with its placeholders filled. `named` gives a placeholder's value (None: unknown).
pub fn fill(template: &str, named: &dyn Fn(&str) -> Option<String>) -> Result<String, String> {
    let mut out = String::new();
    let mut chars = template.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '{' if chars.peek() == Some(&'{') => {
                chars.next();
                out.push('{');
            }
            '}' if chars.peek() == Some(&'}') => {
                chars.next();
                out.push('}');
            }
            '{' => {
                let mut name = String::new();
                loop {
                    match chars.next() {
                        Some('}') => break,
                        Some(ch) => name.push(ch),
                        None => return Err(format!("the command has an unclosed {{{name}")),
                    }
                }
                let v = named(name.trim()).ok_or_else(|| {
                    format!("the command names {{{name}}}, which isn't one of {{a}}..{{d}}, {{file}} or {{out}}")
                })?;
                out.push_str(&quote(&v));
            }
            '}' => return Err("the command has a } with no {".into()),
            c => out.push(c),
        }
    }
    Ok(out)
}

/// A placeholder's value from the inputs: `a`, or a part of it, `a/field/0`.
pub fn input_value(inputs: &Inputs, name: &str) -> Option<String> {
    let (port, path) = match name.split_once('/') {
        Some((p, rest)) => (p, Some(format!("/{rest}"))),
        None => (name, None),
    };
    if !INPUTS.contains(&port) {
        return None;
    }
    let v = inputs.get(port).cloned().unwrap_or(Value::Null);
    Some(match path {
        Some(p) => v.pointer(&p).map(as_arg).unwrap_or_default(),
        None => as_arg(&v),
    })
}

fn cap(mut s: String) -> String {
    if s.len() > MAX_TEXT {
        let mut end = MAX_TEXT;
        while !s.is_char_boundary(end) {
            end -= 1;
        }
        s.truncate(end);
        s.push_str("\n[cut]");
    }
    s
}

/// The names of the files in `dir`, sorted.
fn written(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.filter_map(Result::ok)
                .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

/// The step's outputs for how the command ended.
pub fn outputs(out: Output, want_json: bool, files: Vec<String>) -> Result<StepOutputs, StepError> {
    let ok = out.code == 0;
    let stdout = cap(out.stdout);
    let stderr = cap(out.stderr);
    let parsed = if want_json && ok {
        Some(serde_json::from_str::<Value>(stdout.trim()).map_err(|e| {
            StepError::permanent(format!("the program's output isn't JSON: {e}"))
                .with_kind("not json")
        })?)
    } else {
        None
    };
    let carried = parsed
        .clone()
        .unwrap_or_else(|| Value::String(stdout.clone()));
    let failed = if ok {
        Value::Null
    } else {
        json!({"code": out.code, "stderr": stderr})
    };
    Ok(StepOutputs::default()
        .value("succeeded", if ok { carried } else { Value::Null })
        .value("failed", failed)
        .value("code", json!(out.code))
        .value("ok", Value::Bool(ok))
        .value("json", parsed.unwrap_or(Value::Null))
        .value("files", json!(files))
        .value("stdout", Value::String(stdout))
        .value("stderr", Value::String(stderr)))
}

fn name_for(key: &str) -> String {
    // FNV-1a: a stable VM name for the same folders and image, not a secret
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in key.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("fusion-cli-{h:016x}")
}

/// What the command runs with: the resource's folder read-only, an empty folder for what it writes.
fn plan_for(
    file: Option<&Path>,
    out: &Path,
    bridge: &Path,
    image: Option<String>,
    labels: Vec<(String, String)>,
) -> (Plan, Option<String>) {
    let mut mounts = Vec::new();
    let mut guest_file = None;
    if let (Some(dir), Some(name)) = (file.and_then(Path::parent), file.and_then(Path::file_name)) {
        // the file's folder, but only the file goes to a node
        mounts.push(Mount::read(dir, GUEST_IN).only(vec![name.to_string_lossy().into_owned()]));
        guest_file = Some(format!("{GUEST_IN}/{}", name.to_string_lossy()));
    }
    mounts.push(Mount::write(out, GUEST_OUT));
    let key = mounts
        .iter()
        .map(|m| format!("{}={}:{}", m.guest, m.host.display(), m.write))
        .chain(image.clone())
        .collect::<Vec<_>>()
        .join(";");
    (
        Plan {
            name: name_for(&key),
            mounts,
            bridge: Some(bridge.to_path_buf()),
            image,
            labels,
            // one VM per file and settings: removed after its command, so they don't pile up on disk
            remove_after: true,
            ..Plan::default()
        },
        guest_file,
    )
}

/// A folder's name from a digest, the hex alone: a VM refuses a folder whose path holds ':' (the digest's "json:").
pub(crate) fn folder_name(digest: &str) -> &str {
    let hex = digest.rsplit(':').next().unwrap_or(digest);
    hex.get(..16).unwrap_or(hex)
}

fn folder(p: &PathBuf) -> Result<(), StepError> {
    std::fs::create_dir_all(p).map_err(|e| StepError::transient(format!("{}: {e}", p.display())))
}

#[async_trait::async_trait]
impl Step for Cli {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    fn ready(&self, _env: &StepEnv) -> Readiness {
        if self.exec.is_some() || fusion_sandbox::any() {
            Readiness::Ready
        } else {
            Readiness::Blocked("sandbox".into())
        }
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let place = fusion_sandbox::Place::parse(
            ctx.params
                .get("run_on")
                .and_then(Value::as_str)
                .unwrap_or(""),
        );
        let exec = match self.exec.clone() {
            Some(e) => e,
            None => fusion_sandbox::exec_for(&place).map_err(|e| {
                StepError::blocked("sandbox", format!("the program can't run: {e}"))
            })?,
        };
        let template = ctx
            .params
            .get("command")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| StepError::permanent("the node needs a command").with_kind("params"))?;
        let timeout = ctx
            .params
            .get("timeout")
            .and_then(Value::as_u64)
            .map_or(120, |n| n.clamp(1, 3600));
        let want_json = ctx
            .params
            .get("json")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let fail_on_error = ctx
            .params
            .get("fail_on_error")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let image = ctx
            .params
            .get("image")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty() && *s != sandbox::IMAGE)
            .map(String::from);

        let app = app_of(ctx.env).ok_or_else(|| StepError::crash("the step has no app"))?;
        let digest =
            fusion_flow::memo::value_digest(&json!({"params": ctx.params, "inputs": inputs}));
        let base = fusion_reads::api::home(&app.api)
            .join("cli")
            .join(ctx.resource.id.to_string())
            .join(folder_name(&digest));
        let out_dir = base.join("out");
        let bridge = base.join("bridge");
        folder(&out_dir)?;
        folder(&bridge)?;
        let file = file_of(&ctx);
        let labels = vec![
            ("fusion.by".to_string(), "flow".to_string()),
            (
                "fusion.what".to_string(),
                format!("exec.cli ({})", ctx.node),
            ),
            ("fusion.run".to_string(), ctx.run.to_string()),
            ("fusion.node".to_string(), ctx.node.to_string()),
            ("fusion.resource".to_string(), ctx.resource.id.to_string()),
        ];
        let (plan, guest_file) = plan_for(file.as_deref(), &out_dir, &bridge, image, labels);
        if template.contains("{file}") && guest_file.is_none() {
            return Err(
                StepError::permanent("this resource has no file to give the command")
                    .with_kind("no file"),
            );
        }
        let resource_id = ctx.resource.id.to_string();
        let script = fill(template, &|name| match name {
            "file" => guest_file.clone(),
            "out" => Some(GUEST_OUT.to_string()),
            "resource" => Some(resource_id.clone()),
            other => input_value(&inputs, other),
        })
        .map_err(|e| StepError::permanent(e).with_kind("params"))?;

        let run = exec.run(&plan, &script, Duration::from_secs(timeout));
        let out = tokio::select! {
            r = run => r.map_err(|e| StepError::transient(format!("the program couldn't run: {e}")))?,
            () = ctx.cancel.cancelled() => return Err(StepError::cancelled()),
        };
        (ctx.progress)(1.0);
        if fail_on_error && out.code != 0 {
            let tail: String = out
                .stderr
                .lines()
                .rev()
                .take(5)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect::<Vec<_>>()
                .join("\n");
            return Err(StepError::permanent(format!(
                "the program exited with {}: {tail}",
                out.code
            ))
            .with_kind("exit"));
        }
        outputs(out, want_json, written(&out_dir))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_work_folder_a_vm_takes() {
        let d = fusion_flow::memo::value_digest(&json!({"run": 1}));
        let n = folder_name(&d);
        assert!(
            n.len() == 16 && n.chars().all(|c| c.is_ascii_hexdigit()),
            "{n}"
        );
        assert_eq!(folder_name("short"), "short");
    }

    fn named(name: &str) -> Option<String> {
        match name {
            "a" => Some("it's".into()),
            "file" => Some("/work/in/x y.wav".into()),
            _ => None,
        }
    }

    #[test]
    fn templates_are_filled_and_quoted() {
        assert_eq!(
            fill("wc -c {file} && echo {a} {{x}}", &named).unwrap_or_default(),
            r"wc -c '/work/in/x y.wav' && echo 'it'\''s' {x}"
        );
        assert!(fill("echo {zzz}", &named).is_err());
        assert!(fill("echo {a", &named).is_err());
        assert!(fill("echo a}", &named).is_err());
    }

    #[test]
    fn inputs_and_their_parts() {
        let mut inputs = Inputs::new();
        inputs.insert("a".into(), json!({"name": "Ali", "n": [1, 2]}));
        inputs.insert("b".into(), json!("text"));
        assert_eq!(input_value(&inputs, "a/name").as_deref(), Some("Ali"));
        assert_eq!(input_value(&inputs, "a/n/1").as_deref(), Some("2"));
        assert_eq!(input_value(&inputs, "a/none").as_deref(), Some(""));
        assert_eq!(input_value(&inputs, "b").as_deref(), Some("text"));
        assert_eq!(input_value(&inputs, "c").as_deref(), Some(""));
        assert_eq!(input_value(&inputs, "e"), None);
    }

    #[test]
    fn how_it_ended_goes_out_on_its_branch() {
        let good = Output {
            code: 0,
            stdout: "{\"n\": 3}\n".into(),
            stderr: String::new(),
        };
        let o = outputs(good, true, vec!["a.txt".into()]).unwrap_or_default();
        assert_eq!(o.values.get("succeeded"), Some(&json!({"n": 3})));
        assert_eq!(o.values.get("failed"), Some(&Value::Null));
        assert_eq!(o.values.get("ok"), Some(&json!(true)));
        assert_eq!(o.values.get("files"), Some(&json!(["a.txt"])));
        let bad = Output {
            code: 2,
            stdout: String::new(),
            stderr: "no such file".into(),
        };
        let o = outputs(bad, true, Vec::new()).unwrap_or_default();
        assert_eq!(o.values.get("succeeded"), Some(&Value::Null));
        assert_eq!(
            o.values.get("failed"),
            Some(&json!({"code": 2, "stderr": "no such file"}))
        );
        assert_eq!(o.values.get("code"), Some(&json!(2)));
        let not_json = Output {
            code: 0,
            stdout: "hello".into(),
            stderr: String::new(),
        };
        assert!(outputs(not_json, true, Vec::new()).is_err());
    }

    #[test]
    fn a_plan_mounts_the_file_read_only_and_out_writable() {
        let (plan, guest) = plan_for(
            Some(Path::new("/data/rec/a b.wav")),
            Path::new("/home/x/out"),
            Path::new("/home/x/bridge"),
            None,
            Vec::new(),
        );
        assert_eq!(guest.as_deref(), Some("/work/in/a b.wav"));
        assert_eq!(plan.mounts.len(), 2);
        assert!(!plan.mounts[0].write && plan.mounts[1].write);
        assert_eq!(plan.mounts[0].only, vec!["a b.wav".to_string()]);
        let (again, _) = plan_for(
            Some(Path::new("/data/rec/a b.wav")),
            Path::new("/home/x/out"),
            Path::new("/home/x/bridge"),
            None,
            Vec::new(),
        );
        assert_eq!(plan.name, again.name);
    }
}
