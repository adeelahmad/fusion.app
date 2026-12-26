//! Fusion's own steps on another machine (ADR-134): the ones a node or a rented machine can do for this one, and the
//! [`Worker`] that does them there. A step that can travel puts its work in a plain function (settings as JSON and
//! input files in, JSON out: no catalogue), and has one line in [`JOBS`]; its node takes a `run_on`.

use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use fusion_flow::StepError;
use fusion_flow::step::StepCtx;
use fusion_sandbox::Place;
use fusion_sandbox::native::{self, Fault, Order, Task, TaskError, Worker};
use serde_json::{Value, json};

/// A step's work without a catalogue.
type Work = fn(&Order, &Arc<AtomicBool>) -> Result<Value, TaskError>;

/// The steps that can run on another machine: kind, version, work.
const JOBS: &[(&str, u32, Work)] = &[("asr.whisper", 1, crate::audio::whisper_there)];

/// This build's worker (the app puts it in with [`native::set_worker`]).
pub struct Steps;

impl Worker for Steps {
    fn offers(&self) -> Vec<(String, u32)> {
        JOBS.iter().map(|(k, v, _)| (k.to_string(), *v)).collect()
    }

    fn device(&self) -> String {
        fusion_pipeline::whisper::DEVICE.into()
    }

    fn run(&self, order: &Order, cancel: &Arc<AtomicBool>) -> Result<Value, TaskError> {
        match JOBS.iter().find(|(k, _, _)| *k == order.kind) {
            Some((_, _, work)) => work(order, cancel),
            None => Err(TaskError::cant(format!("it can't run {}", order.kind))),
        }
    }
}

/// The `run_on` param of a step that can travel (`x-step`: whose machines the picker lists).
pub fn run_on_param(kind: &str) -> Value {
    json!({"type": "string", "default": "", "title": "Run on", "format": "step-place", "x-step": kind,
        "description": "Where the work is done: empty for this machine, `node:<id>` for one of your nodes, or \
                        `pool:<id>` for a machine of a pool (your own idle GPUs first, then a rented one). Only what \
                        the step needs goes there, over a private network or the mesh."})
}

/// Where a node of a step that can travel runs. Unlike a sandbox's, an empty place is this machine: the setting for
/// sandboxes doesn't move Fusion's own steps.
pub fn place(params: &Value) -> Place {
    let text = params.get("run_on").and_then(Value::as_str).unwrap_or("");
    match Place::parse(text) {
        Place::Default => Place::Here,
        p => p,
    }
}

/// The lane of a node that runs elsewhere: the machine's or the pool's own, so it doesn't hold this one's GPU.
pub fn lane(params: &Value) -> Option<String> {
    match place(params) {
        Place::Node(id) => Some(format!("remote:node:{id}")),
        Place::Pool(id) => Some(format!("remote:pool:{id}")),
        _ => None,
    }
}

/// Runs a step's work elsewhere, stopping it there when the run is cancelled.
pub async fn send(ctx: &StepCtx<'_>, place: &Place, task: Task) -> Result<Value, StepError> {
    tokio::select! {
        out = native::run(place, &task) => out.map_err(error),
        () = ctx.cancel.cancelled() => Err(StepError::cancelled()),
    }
}

fn error(e: TaskError) -> StepError {
    match e.fault {
        Fault::Away => StepError::transient(e.message).with_kind("machine"),
        // not "blocked": those are looked at again by themselves, which would ask the owner again for a machine
        // they said no to
        Fault::Cant => StepError::permanent(e.message).with_kind("machine"),
        Fault::Failed => StepError::permanent(e.message),
        Fault::Cancelled => StepError::transient(e.message).with_kind("machine"),
    }
}
