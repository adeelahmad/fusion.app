//! Fusion's own steps on another machine (ADR-134): the ones a node or a rented machine can do for this one, and the
//! [`Worker`] that does them there. A step that can travel puts its work in a plain function (settings as JSON and
//! input files in, JSON out: no catalogue), and has one line in [`JOBS`]; its node takes a `run_on`.

use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use fusion_flow::StepError;
use fusion_flow::runner::RunPhase;
use fusion_flow::step::StepCtx;
use fusion_sandbox::Place;
use fusion_sandbox::native::{self, Fault, Handed, Order, Task, TaskError, Want, Worker};
use fusion_sandbox::spread;
pub use fusion_sandbox::spread::Held;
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
                        `pool:<id>` for a machine of a pool (your own idle GPUs first, then a rented one). \
                        `spread` shares the queue between this machine and your nodes that are free; \
                        `spread:pool:<id>` also asks the pool for a machine when the queue grows long. Only what the \
                        step needs goes there, over a private network or the mesh."})
}

/// Where a step's work goes: a place picked in the flow, or whichever of the owner's machines is free.
#[derive(Debug, Clone, PartialEq)]
pub enum Where {
    At(Place),
    /// Over the owner's machines, and a pool's when the queue is long and one is named (ADR-169).
    Spread(Option<String>),
}

pub fn whereabouts(params: &Value) -> Where {
    let text = params.get("run_on").and_then(Value::as_str).unwrap_or("");
    match text.trim() {
        "spread" => Where::Spread(None),
        t => match t.strip_prefix("spread:pool:").map(str::trim) {
            Some(id) if !id.is_empty() => Where::Spread(Some(id.to_string())),
            _ => Where::At(place(params)),
        },
    }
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
    match whereabouts(params) {
        Where::At(Place::Node(id)) => Some(format!("remote:node:{id}")),
        Where::At(Place::Pool(id)) => Some(format!("remote:pool:{id}")),
        // its own queue: many wait in it, and `spread` decides what runs where
        Where::Spread(_) => Some("remote:spread".into()),
        Where::At(_) => None,
    }
}

/// Waits for a machine with nothing to do, this one included; stops waiting when the run is cancelled.
pub async fn free_machine(
    ctx: &StepCtx<'_>,
    kind: &str,
    pool: Option<&str>,
) -> Result<Held, StepError> {
    tokio::select! {
        held = spread::place(kind, pool) => Ok(held),
        () = ctx.cancel.cancelled() => Err(StepError::cancelled()),
    }
}

/// Whether the machine is at fault, not the work: spread work goes to another one then.
pub fn machine_failed(e: &StepError) -> bool {
    e.kind == "machine"
}

/// Spread work's own way there: the machine is held until its answer comes. It isn't handed over, as an item that
/// waits by itself would let the machine go and be sent to a second one when it's looked at again.
pub async fn send_held(ctx: &StepCtx<'_>, held: &Held, task: Task) -> Result<Value, StepError> {
    tokio::select! {
        out = native::run(&held.place, &task) => out.map_err(error),
        () = ctx.cancel.cancelled() => Err(StepError::cancelled()),
    }
}

/// Has a step's work done elsewhere. A machine that keeps tasks is handed it and the item waits, for as long as it
/// takes; an older one does it while this one waits. It's stopped there when the run is cancelled.
pub async fn send(ctx: &StepCtx<'_>, place: &Place, task: Task) -> Result<Value, StepError> {
    let go = async {
        match native::hand(place, &ctx.idempotency_key(), ctx.item, &task)
            .await
            .map_err(error)?
        {
            Handed::Done(v) => Ok(v),
            // the other machine carries on by itself (ADR-156): the item waits without a try or a lane
            Handed::Waiting { said, look_s } => {
                Err(StepError::pending(look_s, said).with_kind("machine"))
            }
            Handed::Old => native::run(place, &task).await.map_err(error),
        }
    };
    tokio::select! {
        out = go => out,
        () = ctx.cancel.cancelled() => Err(StepError::cancelled()),
    }
}

/// The flow engine's items, for the machines that carry on with their work ([`native::set_items`]).
pub struct FlowItems;

impl native::Items for FlowItems {
    fn want(&self, item: i64) -> Option<Want> {
        let (state, run) = match fusion_flow::runner::runner()?.item_state(item) {
            Ok(Some(x)) => x,
            // it was deleted with its run
            Ok(None) => return Some(Want::Drop),
            Err(_) => return None,
        };
        Some(if state.is_terminal() || !run.is_active() {
            Want::Drop
        } else if run == RunPhase::Paused {
            Want::Hold
        } else {
            Want::Go
        })
    }

    fn wake(&self, item: i64) -> bool {
        fusion_flow::runner::runner().is_some_and(|r| r.wake_item(item).unwrap_or(false))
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
