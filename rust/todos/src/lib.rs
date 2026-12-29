//! fusion-todos: everything there is to do, in one list (ADR-180), for Home and the To-dos page. Nothing is copied:
//! each line stays where it was written and is ticked off there, so it's ticked in both places.
//!
//! - `list`: the to-dos themselves (ADR-163, `fusion_reads::todos`).
//! - `notes`: checkboxes in the notes pages ([`page`]).
//! - `talk`: what the owner said they'd do for someone, from Catch up (ADR-144).
//! - `email`: what someone the owner knows asks of them, or they promise, in email ([`mail`]).
//!
//! What the owner wrote or ticked "Add" on is on the list. What Fusion only found is a suggestion ([`gather`]).
//! A catalogue is one namespace's, so the list is too. [`api`]: the routes.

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
pub mod gather;
pub mod mail;
pub mod page;

#[cfg(test)]
mod tests;

/// The catalogue extension, known to salvage (once, as the app starts).
pub fn register() {
    fusion_catalogue::extend::register(mail::EXTENSION);
}
