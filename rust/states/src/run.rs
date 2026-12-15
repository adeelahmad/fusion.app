//! Running a state machine: one state after another, the JSON document reshaped by each, Retry and Catch around
//! Tasks, Parallels and Maps, Parallel branches and Map items side by side, and its place saved after every
//! transition so a stopped or crashed run takes up where it was.
//!
//! What's saved (through [`Host::save`]) is one JSON object:
//! `{"v": 1, "started": ms, "transitions": n, "frames": {key: frame}, "done": {key: result}}`, where a frame is a
//! machine in progress, `{"state", "document", "vars", "attempts", "context", "wait_until"}`; the top machine's key is
//! `""` and a branch's or item's is `<parent key>/<state>/<n>`. A branch or item that finished keeps its result under
//! `done` until its Parallel or Map is over, so it isn't run twice.

use std::future::Future;
use std::pin::Pin;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use futures_util::StreamExt;
use serde_json::{Map, Value, json};
use tokio_util::sync::CancellationToken;

use crate::asl::{Catcher, Kind, Machine, PathField, Secs, State, TextField, Wait};
use crate::distributed;
use crate::error::{AslError, matches, names};
use crate::jsonata::{self, Scope};
use crate::path::{Path, Roots, set};
use crate::template::{assign, dynamic, fill};

fn jscope<'a>(
    input: &'a Value,
    result: Option<&'a Value>,
    ctx: &'a Value,
    vars: &'a Map<String, Value>,
) -> Scope<'a> {
    Scope {
        input,
        result,
        error_output: None,
        context: ctx,
        vars,
    }
}

/// JSONata's `Assign`, from the variables as they were.
fn j_assign(
    a: Option<&Value>,
    input: &Value,
    result: Option<&Value>,
    error_output: Option<&Value>,
    ctx: &Value,
    vars: &mut Map<String, Value>,
) -> Result<(), Fault> {
    if let Some(a) = a {
        let snapshot = vars.clone();
        let scope = Scope {
            input,
            result,
            error_output,
            context: ctx,
            vars: &snapshot,
        };
        jsonata::assign(a, scope, vars)?;
    }
    Ok(())
}

/// JSONata's `Output`, or `default` when it's left out.
fn j_output(o: Option<&Value>, scope: Scope<'_>, default: Value) -> Result<Value, Fault> {
    match o {
        Some(o) => Ok(jsonata::fill(o, scope, "Output")?),
        None => Ok(default),
    }
}

/// The most Map items run side by side when `MaxConcurrency` is 0 (as AWS's inline Map).
pub const MOST_SIDE_BY_SIDE: usize = 40;
/// The most transitions an execution may make by default (AWS's history limit).
pub const MOST_TRANSITIONS: u64 = 25_000;

/// One Task to run.
#[derive(Clone, Debug)]
pub struct TaskCall {
    pub resource: String,
    /// The Task's input after `InputPath` and `Parameters`.
    pub input: Value,
    pub state: String,
    /// The frame's key, for the host's own bookkeeping.
    pub key: String,
    pub timeout: Option<Duration>,
    /// `HeartbeatSeconds`: how long a Task that waits for its token may go without a heartbeat.
    pub heartbeat: Option<Duration>,
    /// 0 on the first try, then each Retry.
    pub retry: u64,
    pub token: String,
}

/// Why a Task didn't give a result.
#[derive(Clone, Debug, PartialEq)]
pub enum TaskFault {
    Error(AslError),
    Cancelled,
}

/// What the interpreter needs from where it runs.
#[async_trait::async_trait]
pub trait Host: Send + Sync {
    /// Runs one Task; `cancel` fires when it's no longer wanted (a timeout, a sibling branch failed, the run stopped).
    async fn task(&self, call: TaskCall, cancel: CancellationToken) -> Result<Value, TaskFault>;
    /// Keeps the execution's place.
    fn save(&self, state: &Value) -> Result<(), String>;
    /// A line for the run's trace (`state.entered`, `state.exited`, `task.retry`, `error.caught`, ...).
    fn log(&self, _event: &str, _fields: Value) {}
}

/// How an execution ended.
#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    Succeeded(Value),
    Failed(AslError),
}

/// Why an execution stopped before ending.
#[derive(Clone, Debug, PartialEq)]
pub enum Stop {
    Cancelled,
    /// Its place couldn't be kept.
    Save(String),
}

#[derive(Clone, Debug)]
pub struct Options {
    pub execution_id: String,
    pub execution_name: String,
    pub state_machine_id: String,
    pub state_machine_name: String,
    pub max_transitions: u64,
}

impl Default for Options {
    fn default() -> Options {
        Options {
            execution_id: "fusion:execution:local".into(),
            execution_name: "local".into(),
            state_machine_id: "fusion:stateMachine:local".into(),
            state_machine_name: "local".into(),
            max_transitions: MOST_TRANSITIONS,
        }
    }
}

enum Fault {
    Asl(AslError),
    Stop(Stop),
}

impl From<AslError> for Fault {
    fn from(e: AslError) -> Fault {
        Fault::Asl(e)
    }
}

/// A branch or Map item to run: its machine, its input, and (for an item) its index and value.
type Job<'m> = (&'m Machine, Value, Option<(usize, Value)>);

type Boxed<'s, T> = Pin<Box<dyn Future<Output = T> + Send + 's>>;

/// The time now as ASL writes it.
pub fn now_text() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// One execution of a machine.
pub struct Execution<'a> {
    machine: &'a Machine,
    host: &'a dyn Host,
    opts: Options,
    saved: Mutex<Value>,
    transitions: AtomicU64,
    input: Value,
    start_time: String,
}

impl<'a> Execution<'a> {
    /// An execution, fresh or taken up from what was saved (`resume`: what [`Host::save`] was last given).
    pub fn new(
        machine: &'a Machine,
        host: &'a dyn Host,
        input: Value,
        resume: Option<Value>,
        opts: Options,
    ) -> Execution<'a> {
        let saved = match resume {
            Some(v) if v.get("v") == Some(&json!(1)) => v,
            _ => {
                json!({"v": 1, "started": now_ms(), "start_time": now_text(), "transitions": 0, "input": input,
                        "frames": {}, "done": {}})
            }
        };
        let transitions = saved["transitions"].as_u64().unwrap_or(0);
        let input = saved.get("input").cloned().unwrap_or(input);
        let start_time = saved["start_time"]
            .as_str()
            .map_or_else(now_text, str::to_string);
        Execution {
            machine,
            host,
            opts,
            saved: Mutex::new(saved),
            transitions: AtomicU64::new(transitions),
            input,
            start_time,
        }
    }

    fn with_saved<T>(&self, f: impl FnOnce(&mut Value) -> T) -> T {
        let mut g = self
            .saved
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        f(&mut g)
    }

    fn flush(&self) -> Result<(), Fault> {
        let snapshot = self.with_saved(|s| {
            s["transitions"] = json!(self.transitions.load(Ordering::SeqCst));
            s.clone()
        });
        self.host
            .save(&snapshot)
            .map_err(|e| Fault::Stop(Stop::Save(e)))
    }

    fn frame(&self, key: &str) -> Option<Value> {
        self.with_saved(|s| s["frames"].get(key).cloned())
    }

    fn put_frame(&self, key: &str, frame: Value) -> Result<(), Fault> {
        self.with_saved(|s| {
            if let Some(o) = s["frames"].as_object_mut() {
                o.insert(key.to_string(), frame);
            }
        });
        self.flush()
    }

    /// Drops what's kept under a key's children (a Parallel or Map that's over, or tried again).
    fn clear_children(&self, prefix: &str) {
        self.with_saved(|s| {
            for part in ["frames", "done"] {
                if let Some(o) = s[part].as_object_mut() {
                    o.retain(|k, _| !k.starts_with(prefix));
                }
            }
        });
    }

    fn started_ms(&self) -> i64 {
        self.with_saved(|s| s["started"].as_i64().unwrap_or_else(now_ms))
    }

    /// Runs to the end. `cancel` stops it between and inside states (its place is kept).
    pub async fn run(&self, cancel: CancellationToken) -> Result<Outcome, Stop> {
        let input = self.input.clone();
        let fut = self.run_machine(
            String::new(),
            self.machine,
            input,
            Map::new(),
            cancel.clone(),
            None,
        );
        let r = match self.machine.timeout_s {
            Some(t) => {
                let left = t * 1000.0 - (now_ms() - self.started_ms()) as f64;
                let left = Duration::from_millis(left.max(0.0) as u64);
                match tokio::time::timeout(left, fut).await {
                    Ok(r) => r,
                    Err(_) => {
                        cancel.cancel();
                        Err(Fault::Asl(AslError::new(
                            names::TIMEOUT,
                            format!("the execution ran longer than its TimeoutSeconds ({t} s)"),
                        )))
                    }
                }
            }
            None => fut.await,
        };
        match r {
            Ok(v) => Ok(Outcome::Succeeded(v)),
            Err(Fault::Asl(e)) => Ok(Outcome::Failed(e)),
            Err(Fault::Stop(s)) => Err(s),
        }
    }

    fn context(
        &self,
        state: &str,
        entered: &str,
        retry: u64,
        token: Option<&str>,
        item: Option<(usize, &Value)>,
    ) -> Value {
        let mut c = json!({
            "Execution": {"Id": self.opts.execution_id, "Input": self.input, "Name": self.opts.execution_name,
                          "StartTime": self.start_time, "RedriveCount": 0},
            "State": {"Name": state, "EnteredTime": entered, "RetryCount": retry},
            "StateMachine": {"Id": self.opts.state_machine_id, "Name": self.opts.state_machine_name},
        });
        if let Some(t) = token {
            c["Task"] = json!({"Token": t});
        }
        if let Some((i, v)) = item {
            c["Map"] = json!({"Item": {"Index": i, "Value": v}});
        }
        c
    }

    fn run_machine<'s>(
        &'s self,
        key: String,
        m: &'s Machine,
        input: Value,
        outer_vars: Map<String, Value>,
        cancel: CancellationToken,
        item: Option<(usize, Value)>,
    ) -> Boxed<'s, Result<Value, Fault>> {
        Box::pin(async move {
            let resumed = self.frame(&key);
            let mut keep_wait = resumed.as_ref().and_then(|f| f.get("wait_until").cloned());
            let (mut name, mut doc, mut vars, mut attempts) = match resumed {
                Some(f) => (
                    f["state"].as_str().unwrap_or(&m.start_at).to_string(),
                    f["document"].clone(),
                    f["vars"].as_object().cloned().unwrap_or_default(),
                    f["attempts"].as_object().cloned().unwrap_or_default(),
                ),
                None => (m.start_at.clone(), input, outer_vars, Map::new()),
            };
            loop {
                if cancel.is_cancelled() {
                    return Err(Fault::Stop(Stop::Cancelled));
                }
                let Some(st) = m.state(&name) else {
                    return Err(AslError::runtime(format!("there's no state '{name}'")).into());
                };
                let n = self.transitions.fetch_add(1, Ordering::SeqCst) + 1;
                if n > self.opts.max_transitions {
                    return Err(AslError::runtime(format!(
                        "more than {} transitions; a loop that never ends? (raise Most transitions if it's meant)",
                        self.opts.max_transitions
                    ))
                    .into());
                }
                let entered = now_text();
                let mut frame = json!({"state": name, "document": doc, "vars": vars, "attempts": attempts,
                                       "context": {"entered": entered}});
                if let Some(w) = keep_wait.take() {
                    frame["wait_until"] = w;
                }
                self.put_frame(&key, frame)?;
                self.host.log(
                    "state.entered",
                    json!({"state": name, "type": st.type_name(), "key": key}),
                );
                let step = self
                    .state(
                        &key,
                        st,
                        doc.clone(),
                        &mut vars,
                        &mut attempts,
                        &entered,
                        &cancel,
                        item.as_ref(),
                    )
                    .await;
                match step {
                    Ok((next, out)) => {
                        self.host.log(
                            "state.exited",
                            json!({"state": name, "next": next, "key": key}),
                        );
                        match next {
                            Some(next) => {
                                name = next;
                                doc = out;
                            }
                            None => {
                                self.with_saved(|s| {
                                    if let Some(o) = s["frames"].as_object_mut() {
                                        o.remove(&key);
                                    }
                                });
                                return Ok(out);
                            }
                        }
                    }
                    Err(Fault::Asl(e)) => {
                        self.host.log(
                            "state.failed",
                            json!({"state": name, "error": e.error, "cause": e.cause, "key": key}),
                        );
                        // Catch, on the states that have it
                        let caught = st.catch.iter().find(|c| matches(&c.error_equals, &e));
                        let Some(c) = caught else {
                            return Err(Fault::Asl(e));
                        };
                        self.host.log(
                            "error.caught",
                            json!({"state": name, "error": e.error, "next": c.next}),
                        );
                        doc = self.caught(c, doc, &e, &mut vars, &name, &entered, st.jsonata)?;
                        name = c.next.clone();
                    }
                    Err(stop) => return Err(stop),
                }
            }
        })
    }

    #[expect(clippy::too_many_arguments, reason = "one Catch's whole surroundings")]
    fn caught(
        &self,
        c: &Catcher,
        raw: Value,
        e: &AslError,
        vars: &mut Map<String, Value>,
        state: &str,
        entered: &str,
        jsonata: bool,
    ) -> Result<Value, Fault> {
        let err = e.output();
        if jsonata {
            let ctx = self.context(state, entered, 0, None, None);
            let snapshot = vars.clone();
            let scope = Scope {
                input: &raw,
                result: None,
                error_output: Some(&err),
                context: &ctx,
                vars: &snapshot,
            };
            let out = j_output(c.output.as_ref(), scope, err.clone())?;
            j_assign(c.assign.as_ref(), &raw, None, Some(&err), &ctx, vars)?;
            return Ok(out);
        }
        if let Some(a) = &c.assign {
            let ctx = self.context(state, entered, 0, None, None);
            let snapshot = vars.clone();
            assign(
                a,
                Roots {
                    doc: &err,
                    ctx: &ctx,
                    vars: &snapshot,
                },
                vars,
            )?;
        }
        Ok(result_path(&c.result_path, raw, err)?)
    }

    #[expect(clippy::too_many_arguments, reason = "one state's whole surroundings")]
    async fn state(
        &self,
        key: &str,
        st: &State,
        raw: Value,
        vars: &mut Map<String, Value>,
        attempts: &mut Map<String, Value>,
        entered: &str,
        cancel: &CancellationToken,
        item: Option<&(usize, Value)>,
    ) -> Result<(Option<String>, Value), Fault> {
        let ctx = self.context(&st.name, entered, 0, None, item.map(|(i, v)| (*i, v)));
        let next = |out: Value| (st.next.clone(), out);
        match &st.kind {
            Kind::Pass { .. } if st.jsonata => {
                let out = j_output(
                    st.output.as_ref(),
                    jscope(&raw, None, &ctx, vars),
                    raw.clone(),
                )?;
                j_assign(st.assign.as_ref(), &raw, None, None, &ctx, vars)?;
                Ok(next(out))
            }
            Kind::Succeed if st.jsonata => Ok((
                None,
                j_output(
                    st.output.as_ref(),
                    jscope(&raw, None, &ctx, vars),
                    raw.clone(),
                )?,
            )),
            Kind::Pass { result } => {
                let eff = input_path(&st.input_path, raw.clone(), &ctx, vars)?;
                let res = match (result, &st.parameters) {
                    (Some(r), _) => r.clone(),
                    (None, Some(p)) => fill(
                        p,
                        Roots {
                            doc: &eff,
                            ctx: &ctx,
                            vars,
                        },
                    )?,
                    (None, None) => eff,
                };
                self.assign(st, &res, &ctx, vars)?;
                let out = result_path(&st.result_path, raw, res)?;
                Ok(next(output_path(&st.output_path, out, &ctx, vars)?))
            }
            Kind::Succeed => {
                let eff = input_path(&st.input_path, raw, &ctx, vars)?;
                Ok((None, output_path(&st.output_path, eff, &ctx, vars)?))
            }
            Kind::Fail { error, cause } => {
                let text = |f: &Option<TextField>, what: &str| -> Result<String, Fault> {
                    Ok(match f {
                        None => String::new(),
                        Some(TextField::Fixed(s)) => s.clone(),
                        Some(TextField::Expr(v)) => {
                            jsonata::text(v, jscope(&raw, None, &ctx, vars), what)?
                        }
                        Some(TextField::Dynamic(t)) => match dynamic(
                            t,
                            Roots {
                                doc: &raw,
                                ctx: &ctx,
                                vars,
                            },
                            what,
                        )? {
                            Value::String(s) => s,
                            other => other.to_string(),
                        },
                    })
                };
                Err(AslError::new(text(error, "ErrorPath")?, text(cause, "CausePath")?).into())
            }
            Kind::Choice { choices, default } => {
                let eff = input_path(&st.input_path, raw, &ctx, vars)?;
                let roots = Roots {
                    doc: &eff,
                    ctx: &ctx,
                    vars,
                };
                let mut to = None;
                for c in choices {
                    if c.rule.holds(roots)? {
                        to = Some((c.next.clone(), c.assign.clone(), c.output.clone()));
                        break;
                    }
                }
                let (to, a, o) = match to {
                    Some(t) => t,
                    None => match default {
                        Some(d) => (d.clone(), st.assign.clone(), st.output.clone()),
                        None => {
                            return Err(AslError::new(
                                names::NO_CHOICE_MATCHED,
                                format!("no rule of '{}' matched and it has no Default", st.name),
                            )
                            .into());
                        }
                    },
                };
                if st.jsonata {
                    let out = j_output(o.as_ref(), jscope(&eff, None, &ctx, vars), eff.clone())?;
                    j_assign(a.as_ref(), &eff, None, None, &ctx, vars)?;
                    return Ok((Some(to), out));
                }
                if let Some(a) = a {
                    let snapshot = vars.clone();
                    assign(
                        &a,
                        Roots {
                            doc: &eff,
                            ctx: &ctx,
                            vars: &snapshot,
                        },
                        vars,
                    )?;
                }
                Ok((Some(to), output_path(&st.output_path, eff, &ctx, vars)?))
            }
            Kind::Wait(w) => {
                let eff = input_path(&st.input_path, raw, &ctx, vars)?;
                let roots = Roots {
                    doc: &eff,
                    ctx: &ctx,
                    vars,
                };
                let until_ms = match self.frame(key).and_then(|f| f["wait_until"].as_i64()) {
                    Some(u) => u,
                    None => {
                        let u = match w {
                            Wait::Seconds(s) => {
                                now_ms() + (seconds(s, roots, "SecondsPath")? * 1000.0) as i64
                            }
                            Wait::Timestamp(t) => stamp(t)?,
                            Wait::TimestampExpr(v) => stamp(&jsonata::text(
                                v,
                                jscope(&eff, None, &ctx, vars),
                                "Timestamp",
                            )?)?,
                            Wait::TimestampPath(p) => {
                                match p.value(roots).map_err(AslError::runtime)? {
                                    Value::String(t) => stamp(&t)?,
                                    other => {
                                        return Err(AslError::runtime(format!(
                                            "TimestampPath gave {other}, not a time"
                                        ))
                                        .into());
                                    }
                                }
                            }
                        };
                        let mut f = self.frame(key).unwrap_or_default();
                        f["wait_until"] = json!(u);
                        self.put_frame(key, f)?;
                        u
                    }
                };
                let left = (until_ms - now_ms()).max(0);
                tokio::select! {
                    () = cancel.cancelled() => return Err(Fault::Stop(Stop::Cancelled)),
                    () = tokio::time::sleep(Duration::from_millis(left as u64)) => {}
                }
                if st.jsonata {
                    let out = j_output(
                        st.output.as_ref(),
                        jscope(&eff, None, &ctx, vars),
                        eff.clone(),
                    )?;
                    j_assign(st.assign.as_ref(), &eff, None, None, &ctx, vars)?;
                    return Ok(next(out));
                }
                self.assign(st, &eff, &ctx, vars)?;
                Ok(next(output_path(&st.output_path, eff, &ctx, vars)?))
            }
            Kind::Task { .. } | Kind::Parallel { .. } | Kind::Map { .. } => {
                let res = self
                    .with_retry(key, st, &raw, vars, attempts, entered, cancel, item)
                    .await?;
                if st.jsonata {
                    let out = j_output(
                        st.output.as_ref(),
                        jscope(&raw, Some(&res), &ctx, vars),
                        res.clone(),
                    )?;
                    j_assign(st.assign.as_ref(), &raw, Some(&res), None, &ctx, vars)?;
                    return Ok(next(out));
                }
                let sel = match &st.result_selector {
                    Some(t) => fill(
                        t,
                        Roots {
                            doc: &res,
                            ctx: &ctx,
                            vars,
                        },
                    )?,
                    None => res,
                };
                self.assign(st, &sel, &ctx, vars)?;
                let out = result_path(&st.result_path, raw, sel)?;
                Ok(next(output_path(&st.output_path, out, &ctx, vars)?))
            }
        }
    }

    fn assign(
        &self,
        st: &State,
        doc: &Value,
        ctx: &Value,
        vars: &mut Map<String, Value>,
    ) -> Result<(), Fault> {
        if let Some(a) = &st.assign {
            let snapshot = vars.clone();
            assign(
                a,
                Roots {
                    doc,
                    ctx,
                    vars: &snapshot,
                },
                vars,
            )?;
        }
        Ok(())
    }

    #[expect(clippy::too_many_arguments, reason = "one state's whole surroundings")]
    async fn with_retry(
        &self,
        key: &str,
        st: &State,
        raw: &Value,
        vars: &Map<String, Value>,
        attempts: &mut Map<String, Value>,
        entered: &str,
        cancel: &CancellationToken,
        item: Option<&(usize, Value)>,
    ) -> Result<Value, Fault> {
        let mut retry_count = 0u64;
        loop {
            let ctx = self.context(
                &st.name,
                entered,
                retry_count,
                None,
                item.map(|(i, v)| (*i, v)),
            );
            let r = self
                .work(key, st, raw, vars, &ctx, retry_count, cancel)
                .await;
            let e = match r {
                Ok(v) => return Ok(v),
                Err(Fault::Asl(e)) => e,
                Err(stop) => return Err(stop),
            };
            let Some((i, r)) = st
                .retry
                .iter()
                .enumerate()
                .find(|(_, r)| matches(&r.error_equals, &e))
            else {
                return Err(Fault::Asl(e));
            };
            let slot = format!("{}#{i}", st.name);
            let done = attempts.get(&slot).and_then(Value::as_u64).unwrap_or(0);
            if done >= r.max_attempts {
                return Err(Fault::Asl(e));
            }
            let mut wait =
                r.interval_s * r.backoff_rate.powi(i32::try_from(done).unwrap_or(i32::MAX));
            if let Some(m) = r.max_delay_s {
                wait = wait.min(m);
            }
            if r.jitter_full {
                wait *= fastrand::f64();
            }
            attempts.insert(slot, json!(done + 1));
            retry_count += 1;
            self.host.log(
                "task.retry",
                json!({"state": st.name, "error": e.error, "cause": e.cause, "wait_s": wait,
                                              "attempt": done + 1}),
            );
            let mut f = self.frame(key).unwrap_or_default();
            f["attempts"] = Value::Object(attempts.clone());
            self.put_frame(key, f)?;
            tokio::select! {
                () = cancel.cancelled() => return Err(Fault::Stop(Stop::Cancelled)),
                () = tokio::time::sleep(Duration::from_secs_f64(wait.clamp(0.0, 31_622_400.0))) => {}
            }
        }
    }

    #[expect(clippy::too_many_arguments, reason = "one state's whole surroundings")]
    async fn work(
        &self,
        key: &str,
        st: &State,
        raw: &Value,
        vars: &Map<String, Value>,
        ctx: &Value,
        retry: u64,
        cancel: &CancellationToken,
    ) -> Result<Value, Fault> {
        let eff = input_path(&st.input_path, raw.clone(), ctx, vars)?;
        match &st.kind {
            Kind::Task {
                resource,
                timeout,
                heartbeat,
            } => {
                let token = uuid::Uuid::new_v4().to_string();
                let mut ctx = ctx.clone();
                ctx["Task"] = json!({"Token": token});
                let roots = Roots {
                    doc: &eff,
                    ctx: &ctx,
                    vars,
                };
                let input = match (&st.parameters, &st.arguments) {
                    (Some(p), _) => fill(p, roots)?,
                    (None, Some(a)) => {
                        jsonata::fill(a, jscope(&eff, None, &ctx, vars), "Arguments")?
                    }
                    (None, None) => eff.clone(),
                };
                let timeout = match timeout {
                    Some(s) => Some(seconds(s, roots, "TimeoutSecondsPath")?)
                        .filter(|t| *t > 0.0)
                        .map(Duration::from_secs_f64),
                    None => None,
                };
                let heartbeat = match heartbeat {
                    Some(s) => Some(seconds(s, roots, "HeartbeatSecondsPath")?)
                        .filter(|t| *t > 0.0)
                        .map(Duration::from_secs_f64),
                    None => None,
                };
                let call = TaskCall {
                    resource: resource.clone(),
                    input,
                    state: st.name.clone(),
                    key: key.to_string(),
                    timeout,
                    heartbeat,
                    retry,
                    token,
                };
                let child = cancel.child_token();
                let fut = self.host.task(call, child.clone());
                let r = match timeout {
                    Some(t) => match tokio::time::timeout(t, fut).await {
                        Ok(r) => r,
                        Err(_) => {
                            child.cancel();
                            return Err(AslError::new(
                                names::TIMEOUT,
                                format!("the task ran longer than {} s", t.as_secs_f64()),
                            )
                            .into());
                        }
                    },
                    None => fut.await,
                };
                match r {
                    Ok(v) => Ok(v),
                    Err(TaskFault::Error(e)) => Err(Fault::Asl(e)),
                    Err(TaskFault::Cancelled) => Err(Fault::Stop(Stop::Cancelled)),
                }
            }
            Kind::Parallel { branches } => {
                let input = match (&st.parameters, &st.arguments) {
                    (Some(p), _) => fill(
                        p,
                        Roots {
                            doc: &eff,
                            ctx,
                            vars,
                        },
                    )?,
                    (None, Some(a)) => {
                        jsonata::fill(a, jscope(&eff, None, ctx, vars), "Arguments")?
                    }
                    (None, None) => eff,
                };
                let jobs: Vec<Job<'_>> =
                    branches.iter().map(|b| (b, input.clone(), None)).collect();
                self.side_by_side(key, st, jobs, vars, jobs_width(branches.len()), cancel)
                    .await
            }
            Kind::Map {
                items,
                items_path,
                item_selector,
                processor,
                max_concurrency,
                distributed,
            } => {
                let roots = Roots {
                    doc: &eff,
                    ctx,
                    vars,
                };
                let d = distributed.as_deref();
                let items = match d.and_then(|d| d.reader.as_ref()) {
                    Some(r) => self.read_items(key, st, r, &eff, ctx, vars, cancel).await?,
                    None => {
                        let items = match items_path {
                            PathField::Default if st.jsonata => match items {
                                Some(v) => {
                                    jsonata::fill(v, jscope(&eff, None, ctx, vars), "Items")?
                                }
                                None => eff.clone(),
                            },
                            PathField::Default => eff.clone(),
                            PathField::Null => json!({}),
                            PathField::Path(p) => p
                                .value(roots)
                                .map_err(|e| AslError::runtime(format!("ItemsPath: {e}")))?,
                        };
                        let Value::Array(items) = items else {
                            return Err(AslError::runtime(format!(
                                "the Map '{}' needs a list to go through (check ItemsPath); it was given {}",
                                st.name,
                                kind_of(&items)
                            ))
                            .into());
                        };
                        items
                    }
                };
                let most = if d.is_some() {
                    distributed::MOST_SIDE_BY_SIDE
                } else {
                    MOST_SIDE_BY_SIDE
                };
                let width = match max_concurrency {
                    None => most,
                    Some(s) => {
                        let n = seconds(s, roots, "MaxConcurrencyPath")?;
                        if n < 1.0 {
                            most
                        } else {
                            (n as usize).min(most)
                        }
                    }
                };
                let mut jobs = Vec::with_capacity(items.len());
                for (i, it) in items.into_iter().enumerate() {
                    let input = match item_selector {
                        Some(t) => {
                            let mut c = ctx.clone();
                            c["Map"] = json!({"Item": {"Index": i, "Value": it}});
                            if st.jsonata {
                                jsonata::fill(t, jscope(&eff, None, &c, vars), "ItemSelector")?
                            } else {
                                fill(
                                    t,
                                    Roots {
                                        doc: &eff,
                                        ctx: &c,
                                        vars,
                                    },
                                )?
                            }
                        }
                        None => it.clone(),
                    };
                    jobs.push((processor.as_ref(), input, Some((i, it))));
                }
                match d {
                    Some(d) => {
                        self.distributed_map(key, st, d, jobs, &eff, ctx, vars, width, cancel)
                            .await
                    }
                    None => self.side_by_side(key, st, jobs, vars, width, cancel).await,
                }
            }
            _ => Err(AslError::runtime("not a state that does work").into()),
        }
    }

    /// Branches or items, at most `width` at once, their results in order; the first failure stops the rest.
    async fn side_by_side(
        &self,
        key: &str,
        st: &State,
        jobs: Vec<Job<'_>>,
        vars: &Map<String, Value>,
        width: usize,
        cancel: &CancellationToken,
    ) -> Result<Value, Fault> {
        let results = self
            .run_jobs(key, st, jobs, vars, width, cancel, None)
            .await?;
        Ok(Value::Array(
            results.into_iter().map(Result::unwrap_or_default).collect(),
        ))
    }

    /// Runs the jobs, at most `width` at once, their results in order. With no `tolerance` the first failure stops
    /// the rest and is the answer; with one (a Distributed Map), failures are kept as results until there are more
    /// than it allows (`States.ExceedToleratedFailureThreshold`), and the place is saved at most once a second.
    #[expect(
        clippy::too_many_arguments,
        reason = "one Parallel's or Map's whole surroundings"
    )]
    async fn run_jobs(
        &self,
        key: &str,
        st: &State,
        jobs: Vec<Job<'_>>,
        vars: &Map<String, Value>,
        width: usize,
        cancel: &CancellationToken,
        tolerance: Option<&Tolerance>,
    ) -> Result<Vec<Result<Value, AslError>>, Fault> {
        let prefix = format!("{key}/{}/", st.name);
        let group = cancel.child_token();
        let n = jobs.len();
        let last_save = Mutex::new(std::time::Instant::now());
        let last_save = &last_save;
        let tolerant = tolerance.is_some();
        let mut futs: Vec<Boxed<'_, (usize, Result<Value, Fault>)>> = Vec::with_capacity(n);
        for (i, (m, input, item)) in jobs.into_iter().enumerate() {
            let child_key = format!("{prefix}{i}");
            let group = group.clone();
            let vars = vars.clone();
            futs.push(Box::pin(async move {
                if let Some(v) = self.with_saved(|s| s["done"].get(&child_key).cloned()) {
                    return (i, Ok(v));
                }
                let r = self
                    .run_machine(child_key.clone(), m, input, vars, group.clone(), item)
                    .await;
                match &r {
                    Ok(v) => {
                        self.with_saved(|s| {
                            if let Some(o) = s["done"].as_object_mut() {
                                o.insert(child_key.clone(), v.clone());
                            }
                        });
                        let due = !tolerant || {
                            let mut t = last_save
                                .lock()
                                .unwrap_or_else(std::sync::PoisonError::into_inner);
                            let due = t.elapsed() >= Duration::from_secs(1);
                            if due {
                                *t = std::time::Instant::now();
                            }
                            due
                        };
                        if due && let Err(Fault::Stop(s)) = self.flush() {
                            return (i, Err(Fault::Stop(s)));
                        }
                    }
                    Err(Fault::Asl(_)) if !tolerant => group.cancel(),
                    Err(_) => {}
                }
                (i, r)
            }));
        }
        let mut results: Vec<Option<Result<Value, AslError>>> = vec![None; n];
        let mut first_error: Option<AslError> = None;
        let mut over: Option<AslError> = None;
        let mut failed = 0usize;
        let mut stop: Option<Stop> = None;
        let mut stream = futures_util::stream::iter(futs).buffer_unordered(width.max(1));
        while let Some((i, r)) = stream.next().await {
            match r {
                Ok(v) => results[i] = Some(Ok(v)),
                Err(Fault::Asl(e)) => match tolerance {
                    None => {
                        if first_error.is_none() {
                            first_error = Some(e);
                        }
                    }
                    Some(t) => {
                        failed += t.sizes.get(i).copied().unwrap_or(1);
                        if over.is_none() && t.exceeded(failed) {
                            over = Some(AslError::new(
                                names::EXCEED_TOLERATED_FAILURE_THRESHOLD,
                                format!(
                                    "{failed} of the Map's {} items failed, more than it allows; one of them: {}: {}",
                                    t.total, e.error, e.cause
                                ),
                            ));
                            group.cancel();
                        }
                        results[i] = Some(Err(e));
                    }
                },
                Err(Fault::Stop(s)) => {
                    if stop.is_none() {
                        stop = Some(s);
                    }
                }
            }
        }
        drop(stream);
        if cancel.is_cancelled() {
            return Err(Fault::Stop(Stop::Cancelled));
        }
        if let Some(Stop::Save(e)) = stop {
            return Err(Fault::Stop(Stop::Save(e)));
        }
        // the branches are over, one way or another: what was kept for them goes
        self.clear_children(&prefix);
        if let Some(e) = first_error.or(over) {
            return Err(Fault::Asl(e));
        }
        Ok(results
            .into_iter()
            .map(|r| r.unwrap_or(Ok(Value::Null)))
            .collect())
    }

    /// One call an `ItemReader` or `ResultWriter` makes; its failure is `error`.
    async fn side_call(
        &self,
        key: &str,
        st: &State,
        resource: &str,
        input: Value,
        error: &str,
        cancel: &CancellationToken,
    ) -> Result<Value, Fault> {
        let call = TaskCall {
            resource: resource.to_string(),
            input,
            state: st.name.clone(),
            key: format!("{key}/{}/io", st.name),
            timeout: None,
            heartbeat: None,
            retry: 0,
            token: uuid::Uuid::new_v4().to_string(),
        };
        match self.host.task(call, cancel.child_token()).await {
            Ok(v) => Ok(v),
            Err(TaskFault::Error(e)) => Err(Fault::Asl(AslError::new(
                error,
                format!("{resource}: {}: {}", e.error, e.cause),
            ))),
            Err(TaskFault::Cancelled) => Err(Fault::Stop(Stop::Cancelled)),
        }
    }

    /// A Distributed Map's items from its `ItemReader`.
    #[expect(clippy::too_many_arguments, reason = "one state's whole surroundings")]
    async fn read_items(
        &self,
        key: &str,
        st: &State,
        r: &distributed::Reader,
        eff: &Value,
        ctx: &Value,
        vars: &Map<String, Value>,
        cancel: &CancellationToken,
    ) -> Result<Vec<Value>, Fault> {
        let roots = Roots {
            doc: eff,
            ctx,
            vars,
        };
        let mut params = match &r.parameters {
            Some(p) if st.jsonata => {
                jsonata::fill(p, jscope(eff, None, ctx, vars), "ItemReader.Arguments")?
            }
            Some(p) => fill(p, roots)?,
            None => json!({}),
        };
        let max = match &r.max_items {
            Some(s) => Some(seconds(s, roots, "MaxItemsPath")? as usize).filter(|n| *n > 0),
            None => None,
        };
        let limit = max.unwrap_or(distributed::MOST_ITEMS + 1);
        let failed = names::ITEM_READER_FAILED;
        let mut out = Vec::new();
        if r.resource == distributed::LIST_OBJECTS {
            let mut pages = 0;
            'pages: loop {
                let got = self
                    .side_call(key, st, &r.resource, params.clone(), failed, cancel)
                    .await?;
                let (objects, next) = distributed::listing(&got);
                for o in objects {
                    if r.load_and_flatten {
                        let get = json!({"Bucket": params["Bucket"], "Key": o["Key"]});
                        let file = self
                            .side_call(key, st, distributed::GET_OBJECT, get, failed, cancel)
                            .await?;
                        out.extend(distributed::file_items(&file, r)?);
                    } else {
                        out.push(o);
                    }
                    if out.len() >= limit {
                        break 'pages;
                    }
                }
                pages += 1;
                match next {
                    Some(t) if pages < distributed::MOST_PAGES => {
                        params["ContinuationToken"] = json!(t);
                    }
                    _ => break,
                }
            }
        } else {
            let got = self
                .side_call(key, st, &r.resource, params, failed, cancel)
                .await?;
            out = distributed::file_items(&got, r)?;
        }
        if max.is_none() && out.len() > distributed::MOST_ITEMS {
            return Err(AslError::new(
                failed,
                format!(
                    "the reader gave more than {} items; set ReaderConfig.MaxItems to go through part of them",
                    distributed::MOST_ITEMS
                ),
            )
            .into());
        }
        out.truncate(limit);
        Ok(out)
    }

    /// A Distributed Map's children: in batches, failures tolerated, results given or written as `ResultWriter` says.
    #[expect(clippy::too_many_arguments, reason = "one state's whole surroundings")]
    async fn distributed_map(
        &self,
        key: &str,
        st: &State,
        d: &distributed::Distributed,
        jobs: Vec<Job<'_>>,
        eff: &Value,
        ctx: &Value,
        vars: &Map<String, Value>,
        width: usize,
        cancel: &CancellationToken,
    ) -> Result<Value, Fault> {
        let roots = Roots {
            doc: eff,
            ctx,
            vars,
        };
        let total = jobs.len();
        let opt = |s: &Option<Secs>, what: &str| -> Result<Option<f64>, Fault> {
            s.as_ref().map(|s| seconds(s, roots, what)).transpose()
        };
        let (jobs, sizes): (Vec<Job<'_>>, Vec<usize>) = match &d.batcher {
            None => {
                let n = jobs.len();
                (jobs, vec![1; n])
            }
            Some(b) => {
                let most_items = opt(&b.max_items, "MaxItemsPerBatchPath")?.map(|n| n as usize);
                let most_bytes =
                    opt(&b.max_bytes, "MaxInputBytesPerBatchPath")?.map(|n| n as usize);
                let base = match &b.batch_input {
                    Some(t) if st.jsonata => {
                        jsonata::fill(t, jscope(eff, None, ctx, vars), "BatchInput")?
                    }
                    Some(t) => fill(t, roots)?,
                    None => json!({}),
                };
                if !base.is_object() {
                    return Err(AslError::runtime(format!(
                        "ItemBatcher.BatchInput gave {}, not an object",
                        kind_of(&base)
                    ))
                    .into());
                }
                let Some(m) = jobs.first().map(|j| j.0) else {
                    return Ok(json!([]));
                };
                let inputs = jobs.into_iter().map(|j| j.1).collect();
                let mut out = Vec::new();
                let mut sizes = Vec::new();
                for (bi, batch) in distributed::batches(inputs, most_items, most_bytes)
                    .into_iter()
                    .enumerate()
                {
                    let mut input = base.clone();
                    input["Items"] = json!(batch);
                    sizes.push(batch.len());
                    out.push((m, input, Some((bi, Value::Array(batch)))));
                }
                (out, sizes)
            }
        };
        let inputs: Vec<Value> = jobs.iter().map(|j| j.1.clone()).collect();
        let tolerance = Tolerance {
            count: opt(&d.tolerated_count, "ToleratedFailureCountPath")?,
            percent: opt(&d.tolerated_percent, "ToleratedFailurePercentagePath")?,
            total,
            sizes,
        };
        let results = self
            .run_jobs(key, st, jobs, vars, width, cancel, Some(&tolerance))
            .await?;
        let run_id = uuid::Uuid::new_v4().to_string();
        let label = d.label.clone().unwrap_or_else(|| st.name.clone());
        let map_run = format!(
            "{}/{label}:{run_id}",
            self.opts
                .state_machine_id
                .replacen(":stateMachine:", ":mapRun:", 1)
        );
        let child_arn = self.opts.execution_id.clone();
        let entries: Vec<Value> = results
            .iter()
            .zip(&inputs)
            .enumerate()
            .map(|(i, (r, input))| {
                distributed::entry(&format!("{run_id}-{i}"), input, r, &child_arn)
            })
            .collect();
        let Some(w) = &d.writer else {
            return Ok(Value::Array(distributed::transform(
                &entries,
                &results,
                &distributed::Transformation::Compact,
            )));
        };
        let Some(resource) = &w.resource else {
            return Ok(Value::Array(distributed::transform(
                &entries,
                &results,
                &w.transformation,
            )));
        };
        let params = match &w.parameters {
            Some(p) if st.jsonata => {
                jsonata::fill(p, jscope(eff, None, ctx, vars), "ResultWriter.Arguments")?
            }
            Some(p) => fill(p, roots)?,
            None => json!({}),
        };
        let bucket = params["Bucket"].clone();
        let prefix = params["Prefix"]
            .as_str()
            .unwrap_or("")
            .trim_end_matches('/');
        let base = if prefix.is_empty() {
            run_id.clone()
        } else {
            format!("{prefix}/{run_id}")
        };
        let (ok_e, ok_r): (Vec<Value>, Vec<Result<Value, AslError>>) = entries
            .iter()
            .zip(&results)
            .filter(|(_, r)| r.is_ok())
            .map(|(e, r)| (e.clone(), r.clone()))
            .unzip();
        let failed: Vec<Value> = entries
            .iter()
            .zip(&results)
            .filter(|(_, r)| r.is_err())
            .map(|(e, _)| e.clone())
            .collect();
        let ext = if w.jsonl { "jsonl" } else { "json" };
        let mut files = json!({"SUCCEEDED": [], "FAILED": [], "PENDING": []});
        for (status, list) in [
            (
                "SUCCEEDED",
                distributed::transform(&ok_e, &ok_r, &w.transformation),
            ),
            ("FAILED", failed),
        ] {
            if list.is_empty() {
                continue;
            }
            let file = format!("{base}/{status}_0.{ext}");
            let text = distributed::file_text(&list, w.jsonl);
            let size = text.len();
            let put = json!({"Bucket": bucket, "Key": file, "Body": text});
            self.side_call(key, st, resource, put, names::RESULT_WRITER_FAILED, cancel)
                .await?;
            if let Some(a) = files[status].as_array_mut() {
                a.push(json!({"Key": file, "Size": size}));
            }
        }
        let manifest_key = format!("{base}/manifest.json");
        let manifest = json!({
            "DestinationBucket": bucket,
            "MapRunArn": map_run,
            "ResultFiles": files,
        });
        let put = json!({"Bucket": bucket, "Key": manifest_key,
            "Body": serde_json::to_string(&manifest).unwrap_or_default()});
        self.side_call(key, st, resource, put, names::RESULT_WRITER_FAILED, cancel)
            .await?;
        Ok(json!({
            "MapRunArn": map_run,
            "ResultWriterDetails": {"Bucket": bucket, "Key": manifest_key},
        }))
    }
}

/// How many of a Distributed Map's items may fail: none when neither is set.
struct Tolerance {
    count: Option<f64>,
    percent: Option<f64>,
    total: usize,
    /// Items in each job (a batch holds several).
    sizes: Vec<usize>,
}

impl Tolerance {
    fn exceeded(&self, failed: usize) -> bool {
        let f = failed as f64;
        match (self.count, self.percent) {
            (None, None) => failed > 0,
            (c, p) => {
                c.is_some_and(|c| f > c)
                    || p.is_some_and(|p| f * 100.0 / self.total.max(1) as f64 > p)
            }
        }
    }
}

fn jobs_width(n: usize) -> usize {
    n.max(1)
}

pub(crate) fn kind_of(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "true/false",
        Value::Number(_) => "a number",
        Value::String(_) => "a text",
        Value::Array(_) => "a list",
        Value::Object(_) => "an object",
    }
}

fn stamp(t: &str) -> Result<i64, Fault> {
    crate::choice::timestamp(t)
        .map(|d| d.timestamp_millis())
        .ok_or_else(|| {
            Fault::Asl(AslError::runtime(format!(
                "'{t}' isn't an RFC 3339 time like 2026-12-14T10:00:00Z"
            )))
        })
}

fn seconds(s: &Secs, roots: Roots<'_>, what: &str) -> Result<f64, Fault> {
    match s {
        Secs::Fixed(n) => Ok(*n),
        Secs::Expr(v) => Ok(jsonata::seconds(
            v,
            jscope(roots.doc, None, roots.ctx, roots.vars),
            what.trim_end_matches("Path"),
        )?),
        Secs::Path(p) => match p
            .value(roots)
            .map_err(|e| AslError::runtime(format!("{what}: {e}")))?
        {
            Value::Number(n) => n
                .as_f64()
                .filter(|n| *n >= 0.0 && n.is_finite())
                .ok_or_else(|| {
                    Fault::Asl(AslError::runtime(format!("{what} gave a number below 0")))
                }),
            other => Err(AslError::runtime(format!(
                "{what} gave {}, not a number",
                kind_of(&other)
            ))
            .into()),
        },
    }
}

fn select(
    p: &Path,
    doc: &Value,
    ctx: &Value,
    vars: &Map<String, Value>,
    what: &str,
) -> Result<Value, AslError> {
    p.value(Roots { doc, ctx, vars })
        .map_err(|e| AslError::runtime(format!("{what}: {e}")))
}

fn input_path(
    f: &PathField,
    raw: Value,
    ctx: &Value,
    vars: &Map<String, Value>,
) -> Result<Value, AslError> {
    match f {
        PathField::Default => Ok(raw),
        PathField::Null => Ok(json!({})),
        PathField::Path(p) => select(p, &raw, ctx, vars, "InputPath"),
    }
}

fn output_path(
    f: &PathField,
    out: Value,
    ctx: &Value,
    vars: &Map<String, Value>,
) -> Result<Value, AslError> {
    match f {
        PathField::Default => Ok(out),
        PathField::Null => Ok(json!({})),
        PathField::Path(p) => select(p, &out, ctx, vars, "OutputPath"),
    }
}

fn result_path(f: &PathField, mut raw: Value, result: Value) -> Result<Value, AslError> {
    match f {
        PathField::Default => Ok(result),
        PathField::Null => Ok(raw),
        PathField::Path(p) => {
            set(&mut raw, p, result)
                .map_err(|e| AslError::new(names::RESULT_PATH_MATCH_FAILURE, e))?;
            Ok(raw)
        }
    }
}
