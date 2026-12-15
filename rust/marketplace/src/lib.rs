//! Fusion's marketplace (ADR-124): workflows and plugins shared through registries, installed with the owner's
//! approval, and published as pull requests.
//!
//! - [`registry`]: the registries a home uses (`<home>/marketplace.json`; `official` always first unless taken
//!   away) and fetching one: a GitHub repository (`github:<owner>/<repo>#<ref>`, one tarball pinned to the commit
//!   its ref resolves to), a `.tar.gz` URL, or a folder on this computer.
//! - [`workflow`]: `workflow.yml` (format 1): a flow, who made it, and the plugins it bundles or needs.
//! - [`catalog`]: what a registry offers, read from its folders (`plugins/<id>/`, `workflows/<id>/`): no index.
//! - [`install`]: a plugin or a workflow (its bundled plugins first, one approval for all they ask) installed.
//! - [`publish`]: a workflow (with its custom plugins) or a plugin made into a bundle and sent to a registry as a
//!   pull request through GitHub's REST API.

pub mod catalog;
pub mod install;
pub mod publish;
pub mod registry;
pub mod workflow;

pub use catalog::Item;
pub use registry::{Market, Registry};
pub use workflow::Workflow;

/// The registry every home starts with.
pub const OFFICIAL_NAME: &str = "official";
pub const OFFICIAL_URL: &str = "github:adeelahmad/fusion-marketplace";
/// The registry's own file's format.
pub const FORMAT: u64 = 1;
/// A bundle's files: each at most, and all of them.
pub const MAX_FILE: u64 = 10 << 20;
pub const MAX_BUNDLE: u64 = 50 << 20;
