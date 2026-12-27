//! fusion-catchup: Catch up (ADR-144). Before you see or call someone: what you said you'd do for them, what they said
//! they'd do for you, and what was going on in their life, each with the words it was said in and the moment to play.
//!
//! - [`cues`]: the rules that find these in a conversation's lines (no model; nothing leaves the computer).
//! - [`when`]: the day something is to happen, as said.
//! - [`schema`]: the `fusion_catchup` catalogue extension, made by writers.
//! - [`read`]: recordings read, kept up to date as lines and names change.
//! - [`brief`]: a person's catch-up, and everyone's, from the catalogue.
//! - [`closer`]: an AI model reads the same conversations when the owner asks.
//! - [`api`]: the routes, `/api/catch-up…`.
//!
//! It writes to nobody and says nothing of anyone's mood or character: only what was said.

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
pub mod brief;
pub mod closer;
pub mod cues;
pub mod read;
pub mod schema;
pub mod store;
pub mod when;

#[cfg(test)]
mod tests;

/// The catalogue extension, known to salvage (once, as the app starts).
pub fn register() {
    fusion_catalogue::extend::register(schema::EXTENSION);
}
