//! fusion-tune: the owner fine-tunes the embedding model that search by meaning uses (ADR-034; MEMORY.md, Ideas 1).
//! The first end-to-end use case: the owner answers "similar?" about pairs of passages (or a passage and a topic),
//! the answers train an adapter on the model's own vectors, the adapter is judged on answers it never saw, and the
//! owner switches search by meaning to it (and back).
//!
//! - [`schema`]: the `fusion_tune` catalogue extension (pairs, answers, adapters, topic vectors), made by writers.
//! - [`sources`]: passages from the index (its vectors reused), topics from the graph, the ontology and the graph's
//!   groups, the graph's free labels.
//! - [`pick`]: which pairs to ask about next (uncertain, near, topic, random).
//! - [`store`]: pairs, answers and adapters in the catalogue.
//! - [`train`]: a linear adapter trained with candle in this process.
//! - [`eval`]: the space before and after, on answers held out of training.
//! - [`fit`]: all of that, end to end.
//! - [`adapter`]: the adapter's files, and search by meaning switched to it.
//! - [`labelstudio`]: answering in Label Studio (tasks pushed, answers pulled); [`host`]: Label Studio in a
//!   microsandbox VM.
//! - [`hub`]: an adapter published to the Hugging Face Hub (private by default); [`hub_data`]: a dataset.
//! - [`speech`]: the speech model (whisper) fine-tuned on the lines the owner corrected (ADR-038).
//! - [`sets`]: similarity sets: passages the owner chose and the passages nearest to each, asked about one at a
//!   time; the answers as the `similar-passages` dataset, every answer kept in order (ADR-117).
//! - [`same`]: "Same or not?": faces, voices and pictures judged in pairs, an adapter for each (ADR-082).
//! - [`prefer`]: "Better answer?": prompts and answers about a topic from several models, picked best and worst by
//!   the owner, as SFT and DPO rows at once (ADR-084).
//! - [`chat`]: a chat model fine-tuned on a frozen dataset version through a fine-tuning plugin (OpenAI-compatible).
//! - [`learn`]: the learning loop (ADR-103): corrections frozen in a dataset version, an adapter trained, judged
//!   against the model in use on held-out answers, used only when better (after the owner's OK unless they chose
//!   otherwise), rolled back in one call; `/api/learning…`.
//! - [`build`]: Make more on the Datasets page: a model writes new examples of a kind said in plain words.
//! - [`api`]: the routes, `/api/tune…`.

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

pub mod adapter;
pub mod api;
pub mod build;
pub mod chat;
pub mod eval;
pub mod fit;
pub mod host;
pub mod hub;
pub mod hub_data;
pub mod labelstudio;
pub mod learn;
pub mod pick;
pub mod playground;
pub mod prefer;
pub mod same;
pub mod schema;
pub mod sets;
pub mod sources;
pub mod speech;
pub mod store;
pub mod topicdata;
pub mod train;

#[cfg(test)]
mod tests;

/// What the program does as it starts: salvage learns the extension, and search by meaning learns where the adapter
/// in use is. Touches no file.
pub fn register() {
    fusion_catalogue::extend::register(schema::EXTENSION);
    fusion_reads::rag::set_adapter(adapter::active_for);
}
