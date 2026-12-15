//! Amazon States Language for Fusion (ADR-106, unit 3 of the serverless track).
//!
//! [`asl::parse`] reads and checks a state machine exactly as AWS Step Functions writes it (JSONPath or JSONata); [`run::Execution`] runs it over a [`run::Host`] that runs its Tasks and keeps its place. The `flow.states`
//! node in fusion-steps is that host: Tasks run as nested runs of Fusion steps and flows, and the place is the item's
//! checkpoint, so a run that stops or crashes takes up where it was.

pub mod asl;
pub mod choice;
pub mod distributed;
pub mod error;
pub mod intrinsic;
pub mod jsonata;
pub mod path;
pub mod run;
pub mod template;

pub use asl::{Machine, parse};
pub use error::AslError;
pub use run::{Execution, Host, Options, Outcome, Stop, TaskCall, TaskFault};
