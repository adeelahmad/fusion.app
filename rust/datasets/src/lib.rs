//! fusion-datasets: Fusion's datasets (plan P8; research/fusion-plan-2026-12-02.md §2, §4, §10, §12; ADR-028,
//! ADR-030). The user's method: an ontology and topics first (he decides, a model proposes), then topics picked, the
//! conversations gathered, PII masked, and a model writing prompt and response pairs; one dataset per area.
//!
//! - [`schema`]: the `fusion_datasets` catalogue extension (v1 the ontology, v2 datasets, versions, rows, provenance,
//!   members, review decisions, exports, PII rules), made the first time something writes, never as the catalogue
//!   opens.
//! - [`mask`]: PII found and masked (the graph's names, e-mail addresses, phone numbers, cards, IBANs, TFNs, ABNs,
//!   secrets in URLs, street addresses, the owner's rules) with keyed pseudonyms ([`keys`]); masks keep no original.
//! - [`rows`]: a row's canonical form and digest, a version's digest, and the values the dataset steps pass on.
//! - [`source`]: who the owner is (their names, their voices), a recording's lines as roles, the names to mask.
//! - [`shape`]: passages around what the owner said, topics by keywords, splits by group with a fixed seed.
//! - [`store`]: datasets, drafts and frozen versions, rows put in, decisions, freezing.
//! - [`evalset`]: eval sets carved from a frozen version's held-out rows (none whose question is in train).
//! - [`export`]: the formats (JSON Lines; Parquet joins the registry) and exports read back and checked.
//! - [`edit`]: the Datasets page's viewer: rows found by words, kind and what made them, stats, rows added by hand or
//!   imported, a draft's row edited, rows moved between splits, a version as JSON Lines.
//! - [`uses`]: the datasets that use a resource or a recording, through its derivatives, parts and made files.
//! - [`kinds`], [`kinds_api`]: kinds of things (ADR-098): what each graph thing is, kinds nested, typed links
//!   between things, "Needs a kind"; `/api/kinds…`.
//! - [`demo`]: the demo home's frozen chat dataset ("Demo: meeting Q&A", `rust/demo/meeting-qa.json`).
//! - [`api`]: `/api/datasets…` and `/api/ontology…`, a handler for `fusion_reads::api::add_handler`.
//!
//! The steps that use all this are fusion-steps' `data.*` (they need the model helpers there).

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
pub mod demo;
pub mod edit;
pub mod evalset;
pub mod export;
pub mod keys;
pub mod kinds;
pub mod kinds_api;
pub mod mask;
pub mod parquet_file;
pub mod people;
pub mod rows;
pub mod schema;
pub mod secrets;
pub mod shape;
pub mod source;
pub mod sql;
pub mod store;
pub mod uses;

#[cfg(test)]
mod tests;

/// What the program does as it starts: salvage learns the extension (so a salvaged catalogue keeps its tables).
/// Touches no file.
pub fn register() {
    fusion_catalogue::extend::register(schema::EXTENSION);
    fusion_catalogue::extend::register(kinds::EXTENSION);
    fusion_reads::graph_review::add_organiser("kinds", kinds::organise);
}

/// What a blocked `data.version` item waits for: version `n` of `slug` frozen (the API tells the runner when it is).
pub fn frozen_need(slug: &str, n: i64) -> String {
    format!("dataset:{slug}:v{n}")
}
