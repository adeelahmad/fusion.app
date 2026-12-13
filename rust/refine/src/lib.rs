//! fusion-refine: refining Fusion's datasets (ADR-056). Fusion doesn't draw a data-cleaning screen of its own: a
//! dataset version opens in OpenRefine (facets, clustering, GREL and Jython transforms, undo), run by Fusion in a
//! microsandbox VM with no Java on the computer (or one the owner runs), and comes back as a new version, with
//! OpenRefine's operation history kept in the version's recipe so it can be replayed. Python fixes run over a version
//! in the Python node's sandbox (P6b) and come back the same way.
//!
//! - [`table`] holds a version as a table and back; edited fields masked again.
//! - [`client`] holds OpenRefine's HTTP API.
//! - [`host`] holds the release (pinned), the VM, its state.
//! - [`work`] holds open, bring back, replay, Python; the history.
//! - [`labelstudio`] holds a version opened in Label Studio with a template, and brought back (ADR-092).
//! - [`steps`] holds the nodes `data.python` and `data.openrefine`.
//! - [`api`] holds `/api/refine…`.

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

pub mod api;
pub mod client;
pub mod flows;
pub mod host;
pub mod labelstudio;
pub mod steps;
pub mod table;
pub mod work;

#[cfg(test)]
mod tests;
