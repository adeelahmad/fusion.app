//! fusion-plugins (P6): plugin folders checked; WebAssembly nodes (WASI commands written here in the
//! WebAssembly text format) run in the sandbox: the reply, its files, progress, time and memory caps,
//! cancel, no way out of its folders; outside programs only once allowed; secrets handed over and
//! blanked out of what comes back; and a plugin of a home run end to end through the engine.

#[path = "../../../flow/tests/flow/common.rs"]
#[expect(
    dead_code,
    reason = "the engine's own test fakes, of which these tests use a few"
)]
mod common;

mod compute;
mod folder;
mod install;
mod net;
mod python;
mod run;
mod screens;
mod secrets;
mod wat;
