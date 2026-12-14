//! Pools of rented machines (ADR-109; the serverless track's unit SL5, ADR-106).
//!
//! A pool is a kind of machine rented from a provider through a plugin (`compute/machine`, on AWS
//! `plugin.aws.machine`: EC2). When a sandbox asks for `pool:<id>` and no machine of the pool has room, one is
//! started; its start-up script downloads Fusion (checked by SHA-256), the machine becomes one of the owner's nodes
//! (pinned keys, then the mesh), and the run goes there as to any node (ADR-100). A machine with nothing to do for
//! the pool's idle time is stopped, every machine stops after the pool's hour limit even if Fusion is gone (the
//! machine turns itself off), and nothing starts unless its most possible cost fits the AI budgets (ADR-065).
//!
//! Off until a pool is made: with no `<home>/pools.json` nothing here runs or rents anything. The owner's
//! catalogue is never synced to a rented machine: only the folders a sandbox is given travel there, as to a node.
//!
//! - [`pool`]: the settings and the state files.
//! - [`cloud`]: the provider contract, the plugin client and a pretend provider.
//! - [`join`]: the nodes side and the start-up script.
//! - [`plan`]: what a pool should do now (pure).
//! - [`scaler`]: the keeper and the sandboxes' `Pools`.
//! - [`global`]: the process's one keeper and the app's hooks.

pub mod cloud;
pub mod global;
pub mod join;
pub mod plan;
pub mod pool;
pub mod scaler;

pub use cloud::{Cloud, Fake, Quote, Seen};
pub use global::{running, set_grants, set_hooks, set_starter, start_if_pools};
pub use join::{Boot, Joiner, Ticket};
pub use pool::{Grant, Machine, Phase, Pool};
pub use scaler::{Grants, Meters, Scaler, Spend};

/// The plugin node group that rents machines.
pub const GROUP: &str = "compute/machine";
