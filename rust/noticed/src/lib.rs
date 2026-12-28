//! fusion-noticed: Worth knowing (ADR-153). What the owner's files mean together, which no one of them says: a flight
//! on the day of an operation they promised to drive to, a passport that runs out too soon for a trip, a guest who
//! can't eat what's planned, a bill above the price agreed.
//!
//! - [`facts`]: the rules that read one file (a recording's lines, an email, a document, a picture's words).
//! - [`foods`]: what goes by another name (hummus is made with sesame).
//! - [`read`]: every file read once, and again when its words change; what the owner called wrong stays wrong.
//! - [`links`]: the rules that put facts from different files together. A new one is a function and its line in `LINKS`.
//! - [`board`]: today's facts, from here, Catch up (ADR-144) and Documents (ADR-148), as the links read them.
//! - [`schema`]: the `fusion_noticed` catalogue extension, made by writers.
//! - [`api`]: the routes, `/api/noticed…`.
//!
//! No AI model takes part, nothing leaves the computer and nothing is done without a press. Every step shows the words
//! it rests on and where they are, and what isn't certain says so.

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
pub mod board;
pub mod facts;
pub mod foods;
pub mod links;
pub mod read;
pub mod schema;
pub(crate) mod store;

#[cfg(test)]
mod tests;

/// The catalogue extension, known to salvage (once, as the app starts).
pub fn register() {
    fusion_catalogue::extend::register(schema::EXTENSION);
}
