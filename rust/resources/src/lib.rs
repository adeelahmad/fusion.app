//! Fusion's resources (ADR-025; research/fusion-plan-2026-12-02.md §3, §5, §6 and §10): everything Fusion takes in
//! or makes, recordings included, as rows of the catalogue extension `fusion_resources`.
//!
//! - [`schema`]: the extension's steps v1 to v8, made the first time something writes (never as the catalogue opens).
//! - [`model`]: kinds, sources, references (`x<id>`, `m<media id>`) and the writers: a recording's link
//!   ([`model::for_media`]), resources, parts, facts (the canonical columns, best source first), derivatives, text.
//! - [`memo`]: the memo key a step's work is remembered by: fusion-flow's one recipe, and what the stores need around it.
//! - [`derived`]: the derived store, `<home>/derived/<memo[0:2]>/<memo>/<name>`.
//! - [`read`]: the read model the API answers from. Without the extension it answers from `media`, or empty, and
//!   creates nothing.
//! - [`language`]: every resource's language and translations as BCP-47 tags (ADR-121), found, counted, filtered.
//! - [`highlights`]: highlights and comments on a PDF, kept beside it.
//! - [`reader`]: a document read like a transcript, with the names it says marked; names read into the graph.
//! - [`objects`]: the Objects tab: what was found in a picture or a video, and the other files that have it.
//! - [`api`]: the `/api/resources…` routes, a handler for `fusion_reads::api::add_handler`.
//! - [`engine`]: what the flow engine reads and writes here: its output store (memo hits; outputs and the memo row in
//!   one transaction per batch) and its resources (views, a run's pages behind a cursor, the live feeds' heads).

#![forbid(unsafe_code)]

pub mod api;
pub mod changes;
pub mod derived;
pub mod engine;
pub mod highlights;
pub mod language;
pub mod memo;
pub mod metadata;
pub mod model;
pub mod objects;
pub mod people;
pub mod read;
pub mod reader;
pub mod results;
pub mod schema;

#[cfg(test)]
mod tests;

pub use derived::DerivedStore;
pub use memo::MemoKey;
pub use model::{Kind, Ref, Source};

/// What the program does as it starts: salvage learns the extension (so a salvaged catalogue keeps its tables).
/// Touches no file.
pub fn register() {
    fusion_catalogue::extend::register(schema::EXTENSION);
}
