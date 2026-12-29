//! fusion-flow: Fusion's flow engine, as a library (research/fusion-plan-2026-12-02.md §6-§9, unit P3).
//!
//! - [`types`]: the port types and the table of which input takes which output.
//! - [`step`]: the node contract: [`StepSpec`], the [`Step`] trait, [`StepCtx`], [`StepOutputs`], the
//!   [`Host`] the app provides; [`contract`]: the same contract for executors outside the engine
//!   (plugin `run` and `serve` nodes).
//! - [`flow`]: the flow format (JSON, `format: 1`), validation (types, cycles, unconnected inputs,
//!   params) and the compiled [`Plan`]; [`predicate`]: routing by content ([`Router`]).
//! - [`memo`]: memo keys (§7's recipe); [`retry`]: backoff and failure classes ([`error`]).
//! - [`runner`]: the [`Runner`]: concurrency lanes, the durable per-(run, resource, node, shard) state
//!   machine in its own SQLite file (flows.db), cursors over the catalogue, cancel, pause and resume,
//!   coalesced progress events.
//! - [`control`]: flow control (concurrency keys, throttle, rate limit, debounce, priority, cancel on an event) and
//!   events (ADR-079); [`waits`]: the steps that sleep and wait for an event.
//! - [`store`]: what P4 plugs in from the catalogue ([`OutputStore`], [`Resources`]); [`clock`]: the
//!   engine's clock (a manual one for tests).
//!
//! It depends on no pytts-* or fusion-* crate; README.md says what P4 plugs in.

#![forbid(unsafe_code)]
#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::todo,
        clippy::unimplemented
    )
)]

pub mod catalog;
pub mod clock;
pub mod contract;
pub mod control;
mod db;
pub mod error;
mod events;
pub mod flow;
pub mod manifest;
pub mod memo;
pub mod params;
pub mod predicate;
pub mod retry;
pub mod runner;
mod sched;
pub mod step;
pub mod store;
pub mod types;
pub mod waits;
pub mod wrap;

pub use catalog::Catalog;
pub use clock::{Clock, ManualClock, SystemClock};
pub use control::{Event, EventMatch, FlowControl};
pub use error::{FailureClass, FlowError, Problem, StepError};
pub use flow::{
    Budget, Edge, FORMAT, Flow, FlowLimits, GO, Node, NodeScore, Plan, PortRef, Trigger, Variant,
};
pub use memo::MemoKey;
pub use predicate::{Cmp, Fact, FactSource, OutputTest, Predicate, ResourceView, Router};
pub use retry::RetryPolicy;
pub use runner::{
    EngineLimits, EngineView, HookEvent, INPUT_STEP, ItemFilter, ItemInfo, ItemState, Lanes,
    MemoryGate, PlanPreview, Room, RunInfo, RunOptions, RunPhase, Runner, RunnerConfig, ScoreIn,
    StepStats, priority, runner, set_runner,
};
pub use step::{
    Checkpoint, Class, FileState, Host, Inputs, MetaChange, Pause, Readiness, Role, RunId, Shard,
    Step, StepCtx, StepEnv, StepOutputs, StepSpec, Values, Writes, tag_norm,
};
pub use store::{
    Commit, Committed, Feed, Landed, NO_RESOURCE, OutputStore, Page, Resources, Scope,
};
pub use types::{Port, PortType};
