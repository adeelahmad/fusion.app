//! Tasks a person shows Fusion once (ADR-216): press Record, do the task, press Stop.
//!
//! - [`heard`]: what was pressed and typed, one event at a time, made into fusion-pilot's steps: named things on the
//!   screen ("press Send in Mail"), never places on it. What goes into a password field isn't kept: the step says a
//!   password goes there, and nothing about it.
//! - [`routine`]: a task as it's kept: its steps, and the blanks in them that change each time.
//! - [`blocks`]: the same task as a workflow on the canvas, in one block or a block for each step.
//! - [`lesson`]: what a small model learns from it: the task, the screen as it was, and the right next step;
//!   [`practice`] makes up some for it to begin with.
//!
//! Nothing here touches the computer: reading the screen and doing a step is fusion-pilot's, and the app joins them.

pub mod blocks;
pub mod ears;
pub mod heard;
pub mod lesson;
pub mod listen;
pub mod play;
pub mod practice;
pub mod routine;

pub use fusion_pilot::{Role, Screen, Step, Target, Way};

#[cfg(test)]
mod tests;
