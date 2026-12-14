//! fusion-facts: the facts each resource's text states and the questions it answers (ADR-118), found with two small
//! local models and no LLM, each question checked by an extractive reader; the owner edits, adds and takes them out,
//! every change versioned and kept (who, how, before and after), every item tracing back to its passage.
//!
//! - [`schema`]: the `fusion_facts` catalogue extension, made by writers.
//! - [`text`]: sentences, how alike two answers are, English or not, which sentences to ask about.
//! - [`make`]: a resource's passages read, the facts and questions found and checked; the models are the app's.
//! - [`store`]: the items, their changes (the audit trail), each resource's last read.
//! - [`rank`]: reranking (ADR-119): a question's passages stacked, the owner's pick; the `reranking` dataset.
//! - [`qa`]: Build Q&A (ADR-119): resources' questions as the `grounded-qa` dataset.
//! - [`api`]: the routes, `/api/facts…`.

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
pub mod make;
pub mod qa;
pub mod rank;
pub mod schema;
pub mod store;
pub mod text;

#[cfg(test)]
mod tests;

/// The models the facts are found with (Hugging Face ids; downloaded on first use at pinned revisions).
pub const MODELS: [&str; 2] = ["lmqg/t5-small-squad-qg-ae", "deepset/tinyroberta-squad2"];

/// What the program does as it starts: salvage learns the extension. Touches no file.
pub fn register() {
    fusion_catalogue::extend::register(schema::EXTENSION);
}
