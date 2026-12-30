//! fusion-confirm: what Fusion found, confirmed by the person (ADR-222).
//!
//! Models look at every picture and video, listen to every recording and read every text. What they find is an
//! estimate. This crate gathers those finds from wherever the nodes keep them ([`gather`]), puts the ones that say the
//! same thing together (a dog seen in a photo, seen in a video, heard barking: [`concepts`]), and asks about them, the
//! most common first. One clip is shown; the answer settles every find at least as sure, in every file, and those
//! found later ([`is`]). Every answer is kept with what it changed, so it can be undone ([`store`]).
//!
//! Only a person's answer confirms. Nothing a model found is changed or deleted: a find is `waiting`, `yes` or `no`
//! beside it.
//!
//! Each kind of question is a file of its own that implements [`kinds::Kind`]: [`is`] ("is this a dog?") is the first.
//! [`api`]: the routes.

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

pub mod about;
pub mod ai;
pub mod api;
pub mod concepts;
pub mod dates;
pub mod gather;
pub mod is;
pub mod kinds;
pub mod links;
pub mod names;
pub mod schema;
pub mod settings;
pub mod store;
pub mod words;

#[cfg(test)]
mod tests;

/// The catalogue extension, known to salvage (once, as the app starts).
pub fn register() {
    fusion_catalogue::extend::register(schema::EXTENSION);
}
