//! The node contract for executors outside the engine (§9): plugin `run` nodes (a program per call:
//! the job as JSON on stdin, the reply as JSON on stdout) and `serve` nodes (one long-lived program, a
//! JSON request per stdin line, a reply per line). fusion-plugins (P6) implements [`Exec`] for both;
//! [`ExecStep`] turns any `Exec` into a [`Step`], so they schedule, retry, memoize and cancel exactly
//! like built-in steps.
//!
//! - stdin: the [`Job`]; stdout: a [`Reply`]: `{"outputs": {...}, "facts": {...}, "files":
//!   [{"path": "<in work>", "kind": "thumb"}], "resources": [...], "metadata": {"set": {"rating": 4}, "remove":
//!   ["draft"], "tag": ["invoice"], "untag": ["inbox"]}}` (metadata: the resource's own, ADR-066), or `{"error": "...", "retry": true}` (with `"retry_after_s"`: rate limited),
//!   or (a long remote job, P6) `{"pending": true, "checkpoint": {...}, "retry_after_s": 30}`: the engine
//!   keeps the checkpoint, calls again after the wait with it in the job's `checkpoint`, and doesn't count
//!   a failed try; past the node's longest wait (a day unless set) the item fails.
//! - A non-zero exit fails for good unless the reply says `retry`; a timeout is transient; a missing
//!   program blocks the node on it.
//! - stderr is the log; a line `progress <0..1>` moves the item's bar ([`parse_progress`]).
//! - Files go in `work`; the output store moves them into the derived or made store. Plugins never
//!   write to the catalogue.

use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::error::StepError;
use crate::predicate::{FactSource, ResourceView};
use crate::step::{
    Inputs, MetaChange, NewDerivative, NewFacts, NewMade, NewResource, NewText, Readiness, Role,
    Step, StepCtx, StepEnv, StepOutputs, StepSpec, Values,
};

/// How an executor's server can be reached by the program (a plugin's scoped token).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Server {
    pub url: String,
    pub token: String,
}

/// What a node's program gets.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Job {
    /// The flow node's id, and its step kind (`plugin.hello.greet`).
    pub node: String,
    pub kind: String,
    pub run: String,
    pub item: i64,
    pub attempt: u32,
    pub resource: ResourceView,
    pub inputs: Inputs,
    pub params: Value,
    /// The plugin's settings.
    pub settings: Value,
    /// The plugin's folder (`{dir}` in its exec line).
    pub dir: String,
    /// Its own work folder: files it makes go here.
    pub work: String,
    /// `""` for the whole.
    #[serde(default)]
    pub shard: String,
    /// What it saved last time, if it ran before and kept its place.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checkpoint: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server: Option<Server>,
    /// The node's role (unit RL): what the core keeps from its reply.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<Role>,
    /// An output node's key for what it sends (the same on every attempt): [`StepCtx::idempotency_key`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idempotency_key: Option<String>,
}

/// A file the program made in its work folder.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ReplyFile {
    pub path: String,
    pub kind: String,
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub t0: Option<f64>,
    #[serde(default)]
    pub t1: Option<f64>,
    #[serde(default)]
    pub page: Option<i64>,
    #[serde(default)]
    pub mime: Option<String>,
}

/// What a node's program answers.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Reply {
    #[serde(default)]
    pub outputs: Values,
    #[serde(default)]
    pub facts: Option<Value>,
    /// Where its facts come from (default `derived`; a sidecar importer says `sidecar`).
    #[serde(default)]
    pub facts_source: Option<FactSource>,
    /// Changes to the resource's own metadata and tags (ADR-066): the core makes them, as for built-in nodes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata: Option<MetaChange>,
    #[serde(default)]
    pub files: Vec<ReplyFile>,
    #[serde(default)]
    pub resources: Vec<NewResource>,
    #[serde(default)]
    pub texts: Vec<NewText>,
    #[serde(default)]
    pub cost: Option<f64>,
    /// A job of its own running by the hour somewhere that bills (a SageMaker or Batch job, ADR-112):
    /// `{"key", "service", "usd_per_hour", "what", "hours", "running"}`. Sent with `running: false` before it
    /// starts, it is a quote the owner's budgets and OK are asked for; while `running`, the host meters it and, when
    /// the OK's cap or a budget is reached, puts `"fusion_stop": "<why>"` into the checkpoint it is called with next.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meter: Option<Value>,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub retry: Option<bool>,
    /// Not finished yet: call again after `retry_after_s` with `checkpoint` (P6).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checkpoint: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_after_s: Option<u64>,
}

/// What a reply says it costs, handed to the app's cost layer (ADR-112).
pub struct CostNote<'a> {
    /// The node's kind (`plugin.aws.sagemaker_processing`).
    pub kind: &'a str,
    pub run: &'a str,
    pub node: &'a str,
    pub item: i64,
    pub resource: i64,
    pub meter: Option<&'a Value>,
    /// The reply's own `cost` (USD), once it's finished.
    pub cost: Option<f64>,
    /// Not pending: the job is over.
    pub finished: bool,
}

/// What the cost layer says back.
#[derive(Clone, Debug, PartialEq)]
pub enum CostVerdict {
    Go,
    /// Tell the job to stop: put this into its next checkpoint as `fusion_stop`.
    Stop(String),
    /// Hold the item until `needs` (`budget`, `grant`) changes.
    Wait {
        needs: String,
        why: String,
    },
    /// Fail the item.
    Refuse(String),
}

/// The app's cost layer, for replies that carry `meter` or `cost`.
pub type CostHook = fn(&CostNote<'_>) -> CostVerdict;

static COST_HOOK: std::sync::RwLock<Option<CostHook>> = std::sync::RwLock::new(None);

/// Puts the app's cost layer behind every exec step's replies (ADR-112).
pub fn set_cost_hook(hook: CostHook) {
    *COST_HOOK.write().unwrap_or_else(|e| e.into_inner()) = Some(hook);
}

/// How long a pending job is waited for when its node doesn't say: a day.
pub const MAX_WAIT_S: f64 = 86_400.0;

/// The checkpoint an exec step keeps for a pending job: the program's own, and when it first said pending.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Waiting {
    since: f64,
    polls: u64,
    #[serde(default)]
    state: Value,
}

fn wall_now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

/// How a call ended without a reply.
#[derive(Clone, Debug, PartialEq)]
pub enum ExecFailure {
    /// The program isn't there.
    Missing(String),
    /// It ran past its time (seconds).
    Timeout(f64),
    /// It exited with a failure; `reply` is what it printed, if it was a reply.
    Exit {
        code: Option<i32>,
        stderr: String,
        reply: Option<Box<Reply>>,
    },
    /// What it printed isn't a reply.
    BadReply(String),
    /// It couldn't be started or talked to.
    Io(String),
    Cancelled,
}

/// A way to run a node outside the engine (P6: `run` and `serve`).
#[async_trait::async_trait]
pub trait Exec: Send + Sync + 'static {
    async fn call(
        &self,
        job: &Job,
        cancel: &CancellationToken,
        progress: &(dyn Fn(f64) + Send + Sync),
    ) -> Result<Reply, ExecFailure>;

    /// Whether it can run now (its program is there, its server answers).
    fn ready(&self) -> Readiness {
        Readiness::Ready
    }
}

/// `progress <0..1>` on stderr.
pub fn parse_progress(line: &str) -> Option<f64> {
    let v: f64 = line.trim().strip_prefix("progress")?.trim().parse().ok()?;
    v.is_finite().then_some(v.clamp(0.0, 1.0))
}

/// The class of a call that ended without a reply.
pub fn failure(f: ExecFailure) -> StepError {
    match f {
        ExecFailure::Missing(program) => {
            StepError::blocked(program.clone(), format!("`{program}` isn't there"))
                .with_kind("missing")
        }
        ExecFailure::Timeout(s) => {
            StepError::transient(format!("it ran past its {s} s")).with_kind("timeout")
        }
        ExecFailure::Exit {
            code,
            stderr,
            reply,
        } => {
            let shown = code
                .map(|c| c.to_string())
                .unwrap_or_else(|| "a signal".into());
            let message = reply
                .as_ref()
                .and_then(|r| r.error.clone())
                .unwrap_or_else(|| format!("it exited with {shown}"));
            let e = failed(
                message,
                reply.as_ref().and_then(|r| r.retry),
                reply.as_ref().and_then(|r| r.retry_after_s),
            );
            e.with_kind(format!("exit {shown}")).with_detail(stderr)
        }
        ExecFailure::BadReply(why) => {
            StepError::permanent(format!("its answer isn't the contract's JSON: {why}"))
                .with_kind("reply")
        }
        ExecFailure::Io(why) => StepError::transient(why).with_kind("io"),
        ExecFailure::Cancelled => StepError::cancelled(),
    }
}

/// A reply's error: permanent, transient with `retry`, or rate limited with `retry` and `retry_after_s` (an
/// API asked to slow down: the engine waits that long, ADR-108).
fn failed(message: String, retry: Option<bool>, retry_after_s: Option<u64>) -> StepError {
    match (retry, retry_after_s) {
        (Some(true), Some(s)) => StepError::rate_limited(s.max(1), message),
        (Some(true), None) => StepError::transient(message),
        _ => StepError::permanent(message),
    }
}

/// A path the program named, inside `work` (no `..`, not absolute).
fn inside(work: &Path, p: &str) -> Result<PathBuf, StepError> {
    let rel = Path::new(p);
    if rel.as_os_str().is_empty()
        || rel
            .components()
            .any(|c| !matches!(c, Component::Normal(_) | Component::CurDir))
    {
        return Err(
            StepError::permanent(format!("`{p}` isn't a path inside its work folder"))
                .with_kind("reply"),
        );
    }
    let full = work.join(rel);
    if !full.exists() {
        return Err(StepError::permanent(format!(
            "it named `{p}`, which isn't in its work folder"
        ))
        .with_kind("reply"));
    }
    Ok(full)
}

/// A reply as outputs: its error as a failure; values only on declared ports; files inside `work`.
/// A make node's files are made things (kept with the node and its params as their provenance); any
/// other node's are derived files.
pub fn outputs(reply: Reply, spec: &StepSpec, work: &Path) -> Result<StepOutputs, StepError> {
    outputs_with(reply, spec, work, &Value::Null)
}

/// [`outputs`], with the node's params (a made thing's provenance).
pub fn outputs_with(
    reply: Reply,
    spec: &StepSpec,
    work: &Path,
    params: &Value,
) -> Result<StepOutputs, StepError> {
    if let Some(error) = reply.error {
        return Err(failed(error, reply.retry, reply.retry_after_s));
    }
    let stray: Vec<&str> = reply
        .outputs
        .keys()
        .filter(|k| spec.find_output(k).is_none())
        .map(String::as_str)
        .collect();
    if !stray.is_empty() {
        return Err(StepError::permanent(format!(
            "it answered on ports `{}` doesn't have: {}",
            spec.kind,
            stray.join(", ")
        ))
        .with_kind("reply"));
    }
    let mut out = StepOutputs::values(reply.outputs);
    for f in reply.files {
        let file = inside(work, &f.path)?;
        if spec.role == Role::Make {
            out.made.push(NewMade {
                kind: f.kind,
                file,
                executor: executor_of(&spec.kind),
                params: (!params.is_null()).then(|| params.clone()),
                ..NewMade::default()
            });
            continue;
        }
        out.derivatives.push(NewDerivative {
            kind: f.kind,
            key: f.key,
            t0: f.t0,
            t1: f.t1,
            page: f.page,
            mime: f.mime,
            file: Some(file),
            ..NewDerivative::default()
        });
    }
    if let Some(data) = reply.facts.filter(|f| !f.is_null()) {
        out.facts.push(NewFacts {
            source: reply.facts_source.unwrap_or(FactSource::Derived),
            data,
            confidence: None,
        });
    }
    for mut r in reply.resources {
        if let Some(p) = r.path.take() {
            r.path = Some(inside(work, &p.to_string_lossy())?);
        }
        out.children.push(r);
    }
    out.texts = reply.texts;
    out.cost = reply.cost;
    out.meta = reply.metadata.filter(|m| !m.is_empty());
    Ok(out)
}

/// Who made a plugin node's things: `plugin:<id>/<node>` for `plugin.<id>.<node>`, else the kind.
pub fn executor_of(kind: &str) -> String {
    match kind.strip_prefix("plugin.").and_then(|r| r.split_once('.')) {
        Some((id, node)) => format!("plugin:{id}/{node}"),
        None => format!("step:{kind}"),
    }
}

/// A node run by an executor.
pub struct ExecStep<E: Exec> {
    spec: StepSpec,
    exec: E,
    settings: Value,
    dir: PathBuf,
    max_wait_s: f64,
}

impl<E: Exec> ExecStep<E> {
    /// `settings` and `dir` are the plugin's (they go in every job).
    pub fn new(spec: StepSpec, exec: E, settings: Value, dir: PathBuf) -> ExecStep<E> {
        ExecStep {
            spec,
            exec,
            settings,
            dir,
            max_wait_s: MAX_WAIT_S,
        }
    }

    /// How long a pending job of this node is waited for, from its first `pending` ([`MAX_WAIT_S`]).
    pub fn max_wait(mut self, seconds: f64) -> ExecStep<E> {
        self.max_wait_s = seconds;
        self
    }

    pub fn exec(&self) -> &E {
        &self.exec
    }

    /// The job for one run.
    pub fn job(&self, ctx: &StepCtx<'_>, inputs: Inputs) -> Job {
        Job {
            node: ctx.node.to_string(),
            kind: self.spec.kind.clone(),
            run: ctx.run.0.clone(),
            item: ctx.item,
            attempt: ctx.attempt,
            resource: ctx.resource.clone(),
            inputs,
            params: ctx.params.clone(),
            settings: self.settings.clone(),
            dir: self.dir.to_string_lossy().into_owned(),
            work: ctx.work_dir.to_string_lossy().into_owned(),
            shard: ctx.shard.key.clone(),
            checkpoint: ctx
                .checkpoint
                .load()
                .and_then(|c| serde_json::from_value::<Waiting>(c).ok())
                .map(|w| w.state)
                .filter(|s| !s.is_null()),
            server: None,
            role: Some(self.spec.role),
            idempotency_key: (self.spec.role == Role::Output).then(|| ctx.idempotency_key()),
        }
    }
}

impl<E: Exec> ExecStep<E> {
    /// A pending reply: its checkpoint kept, the item called again after its wait (not a failed try),
    /// unless it has waited longer than the node allows.
    fn wait(&self, ctx: &StepCtx<'_>, reply: Reply) -> Result<StepOutputs, StepError> {
        let now = wall_now();
        let before = ctx
            .checkpoint
            .load()
            .and_then(|c| serde_json::from_value::<Waiting>(c).ok());
        let since = before.as_ref().map(|w| w.since).unwrap_or(now);
        let polls = before.as_ref().map(|w| w.polls).unwrap_or(0) + 1;
        if now - since > self.max_wait_s {
            return Err(StepError::permanent(format!(
                "it was still not finished after {:.0} s ({polls} calls)",
                now - since
            ))
            .with_kind("pending"));
        }
        let keep = Waiting {
            since,
            polls,
            state: reply.checkpoint.unwrap_or(Value::Null),
        };
        ctx.checkpoint
            .save(&serde_json::to_value(&keep).unwrap_or(Value::Null))?;
        let wait = reply.retry_after_s.unwrap_or(30);
        Err(StepError::pending(
            wait,
            format!("not finished yet; asked again in {wait} s (call {polls})"),
        ))
    }
}

#[async_trait::async_trait]
impl<E: Exec> Step for ExecStep<E> {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    fn ready(&self, _env: &StepEnv) -> Readiness {
        self.exec.ready()
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let job = self.job(&ctx, inputs);
        let mut got = self.exec.call(&job, &ctx.cancel, ctx.progress).await;
        if let Ok(reply) = &mut got
            && (reply.meter.is_some() || reply.cost.is_some())
            && let Some(hook) = *COST_HOOK.read().unwrap_or_else(|e| e.into_inner())
        {
            let pending = reply.pending == Some(true) && reply.error.is_none();
            let verdict = hook(&CostNote {
                kind: &job.kind,
                run: &ctx.run.0,
                node: ctx.node,
                item: ctx.item,
                resource: ctx.resource.id,
                meter: reply.meter.as_ref(),
                cost: reply.cost,
                finished: !pending,
            });
            match verdict {
                CostVerdict::Go => {}
                CostVerdict::Stop(why) => {
                    if pending {
                        let mut c = match reply.checkpoint.take() {
                            Some(Value::Object(m)) => m,
                            Some(other) => {
                                let mut m = serde_json::Map::new();
                                m.insert("state".into(), other);
                                m
                            }
                            None => serde_json::Map::new(),
                        };
                        c.insert("fusion_stop".into(), Value::String(why));
                        reply.checkpoint = Some(Value::Object(c));
                    }
                }
                CostVerdict::Wait { needs, why } => {
                    let _ = ctx.checkpoint.save(&Value::Null);
                    return Err(StepError::blocked(needs.clone(), why).with_kind(&needs));
                }
                CostVerdict::Refuse(why) => {
                    return Err(StepError::permanent(why).with_kind("cost"));
                }
            }
        }
        match got {
            Ok(reply) if reply.pending == Some(true) && reply.error.is_none() => {
                self.wait(&ctx, reply)
            }
            Ok(reply) => outputs_with(reply, &self.spec, &ctx.work_dir, ctx.params),
            Err(f) => Err(failure(f)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::FailureClass;
    use crate::step::Class;
    use crate::types::{Port, PortType};
    use serde_json::json;

    #[test]
    fn replies_and_failures() {
        assert_eq!(parse_progress("progress 0.25"), Some(0.25));
        assert_eq!(parse_progress("progress 7"), Some(1.0));
        assert_eq!(parse_progress("progressive"), None);
        assert_eq!(
            failure(ExecFailure::Missing("python3".into())).class,
            FailureClass::Blocked {
                needs: "python3".into()
            }
        );
        assert_eq!(
            failure(ExecFailure::Timeout(30.0)).class,
            FailureClass::Transient
        );
        let exit = |retry| ExecFailure::Exit {
            code: Some(2),
            stderr: "boom".into(),
            reply: Some(Box::new(Reply {
                error: Some("no".into()),
                retry,
                ..Reply::default()
            })),
        };
        assert_eq!(failure(exit(Some(true))).class, FailureClass::Transient);
        let e = failure(exit(None));
        assert_eq!(
            (
                e.class,
                e.kind.as_str(),
                e.message.as_str(),
                e.detail.as_str()
            ),
            (FailureClass::Permanent, "exit 2", "no", "boom")
        );

        let spec = StepSpec::new("plugin.hello.greet", 1, Class::Cpu)
            .output(Port::new("text", PortType::Text));
        let work = PathBuf::from("no-such-work-folder");
        let r: Reply = serde_json::from_value(
            json!({"outputs": {"text": "Hello, x!"}, "facts": {"lang": "en"}}),
        )
        .unwrap();
        let o = outputs(r, &spec, &work).unwrap();
        assert_eq!(o.values["text"], json!("Hello, x!"));
        assert_eq!(o.facts[0].source, FactSource::Derived);
        assert_eq!(o.meta, None);
        // a plugin tags the resource and sets its own metadata through the reply (ADR-066)
        let r: Reply =
            serde_json::from_value(json!({"metadata": {"tag": ["Invoice"], "set": {"rating": 4}}}))
                .unwrap();
        let o = outputs(r, &spec, &work).unwrap();
        let m = o.meta.clone().unwrap();
        assert_eq!(
            (m.tag, m.set["rating"].clone()),
            (vec!["Invoice".to_string()], json!(4))
        );
        assert!(!o.values_only());
        let r: Reply = serde_json::from_value(json!({"metadata": {}})).unwrap();
        assert_eq!(outputs(r, &spec, &work).unwrap().meta, None);
        let r: Reply = serde_json::from_value(json!({"outputs": {"other": 1}})).unwrap();
        assert_eq!(
            outputs(r, &spec, &work).unwrap_err().class,
            FailureClass::Permanent
        );
        let r: Reply =
            serde_json::from_value(json!({"files": [{"path": "../x", "kind": "thumb"}]})).unwrap();
        assert_eq!(outputs(r, &spec, &work).unwrap_err().kind, "reply");
        let r: Reply = serde_json::from_value(json!({"error": "busy", "retry": true})).unwrap();
        assert_eq!(
            outputs(r, &spec, &work).unwrap_err().class,
            FailureClass::Transient
        );
        let r: Reply = serde_json::from_value(
            json!({"error": "slow down", "retry": true, "retry_after_s": 7}),
        )
        .unwrap();
        assert_eq!(
            outputs(r, &spec, &work).unwrap_err().class,
            FailureClass::RateLimited { retry_after_s: 7 }
        );
    }
}
