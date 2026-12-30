//! fusion-contacts: how to reach people (ADR-203).
//!
//! A contact's person is the one Fusion has already: a `voices` row (ADR-095). This crate keeps the cards that say
//! how to reach them, one for each address book they're in, whole, as other apps wrote them.
//!
//! - [`vcard`]: cards read and written line by line, and two changes to one card put together.
//! - [`details`]: what a card says, as pages show it, and a change put back into the card's lines.
//! - [`schema`]: the `fusion_contacts` catalogue extension, made by writers.
//! - [`store`]: contacts listed, changed, taken away and put back.
//! - [`who`]: whose card it is: the person it's put with, or a new one.
//! - [`settle`]: a name or a birthday changed on the person or on their card, brought to the other.
//! - [`same`]: contacts that look like one person, for the owner to join.
//! - [`files`]: vCard files and Google's and Outlook's CSV read in; vCard files written.
//! - [`sync`]: address books on a server (CardDAV), kept the same both ways.
//! - [`api`]: the routes, `/api/contacts…`.
//!
//! A contact's photo is shown and nothing more: it's never looked at for faces.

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
pub mod details;
pub mod far;
pub mod files;
pub mod same;
pub mod schema;
pub mod settle;
pub mod store;
pub mod sync;
pub mod vcard;
pub mod who;

#[cfg(test)]
mod tests;

/// The catalogue extension, known to salvage (once, as the app starts).
pub fn register() {
    fusion_catalogue::extend::register(schema::EXTENSION);
}
