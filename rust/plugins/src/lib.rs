//! Fusion's plugins (plan P6, ADR-027, ADR-036): a plugin is a folder with a `plugin.yml` and its files.
//!
//! - [`folder`]: a plugin folder read and checked (`fusion plugin check`): the manifest as YAML, its
//!   nodes' specs, each node's module or program inside the folder, its settings, the `fusion` range.
//! - [`wasm`]: a node that is a WebAssembly module (a WASI command) runs inside the binary, in
//!   wasmtime: the job on stdin, the reply on stdout; it sees its work folder, the plugin's folder
//!   (read-only) and the item's file (read-only), nothing else; no network, no environment; a time and
//!   a memory cap. This is the default kind of node.
//! - [`program`]: a node that is an outside program (`exec`) runs only once the owner allows that
//!   plugin's programs; until then it waits, blocked on `plugin:<id>:programs`.
//! - [`home`]: the plugins of a Fusion home: `<home>/plugins/<id>/` and the folders linked in
//!   `<home>/plugins.json`, with their settings (`plugins.json`) and secrets (`plugin-secrets.json`,
//!   owner-only), as steps for the engine's catalogue.
//!
//! - [`net`]: a WebAssembly node's calls out, through the host, to its plugin's declared hosts only.
//! - [`python`]: the Python node (P6b, ADR-038): CPython built for WASI, downloaded once and pinned, run in
//!   the same sandbox with a CPU cap, code run once the owner approves it.
//! - [`pypi`]: pure-Python packages for the Python node, fetched by name and checked (ADR-161).
//! - [`wrap`]: nodes that need no code (ADR-124): `http` (an API call), `cli` (a program with its arguments filled
//!   in), `mcp` (one tool of an MCP server), every string a template over the job.
//! - [`confine`]: the box the operating system keeps a plugin's programs in (ADR-162).
//! - [`screens`]: a plugin's own pages, panels and theme; [`access`]: the calls of Fusion's API it may make.
//! - [`install`]: installing from an index or a zip (checksum, staging, the owner's approval, `.prev`).
//!
//! Every node becomes a [`fusion_flow::contract::ExecStep`], so plugin nodes schedule, retry, memoize,
//! cancel and poll (`pending`) exactly as built-in steps do, and the core keeps what their role keeps.

pub mod access;
pub mod confine;
pub mod folder;
pub mod home;
pub mod install;
pub mod net;
pub mod program;
pub mod pypi;
pub mod python;
pub mod screens;
pub mod wasm;
pub mod wrap;

pub use folder::{Plugin, Setting, check};
pub use home::{BundledPlugin, Home, Plugins, unpack_bundled};
