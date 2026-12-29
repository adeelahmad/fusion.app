//! fusion-papers: the papers a family keeps, and how its people are related (ADR-148).
//!
//! - [`cues`]: the rules that say what a document is (a passport, a school report, a lease) and read its fields.
//! - [`dates`], [`mrz`]: days as documents write them, and the machine-readable lines of passports and ID cards.
//! - [`schema`]: the `fusion_papers` catalogue extension, made by writers.
//! - [`setup`]: the sections and kinds as the owner has them (ADR-193).
//! - [`days`]: people's birthdays and other days worth remembering, and telling of them in time.
//! - [`look`]: a file looked at, and a suggestion kept that waits for the owner. Nothing is filed by itself.
//! - [`store`]: papers filed, their fields, what's expiring and what was replaced.
//! - [`hidden`]: the one place sensitive values are read and written, and masked in what leaves this computer.
//! - [`words`], [`family`]: what people are to each other, said once and read both ways.
//! - [`api`]: the routes, `/api/papers…` and `/api/family…`.
//!
//! Who a paper is about is `resource_people` (ADR-122), and a relationship is a typed link (`onto_links`, ADR-098):
//! this crate adds no second record of either. Relationships come from the owner, never from a face or a voice.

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
pub mod cues;
pub mod dates;
pub mod days;
pub mod family;
pub mod hidden;
pub mod look;
pub mod mrz;
pub mod schema;
pub mod setup;
pub mod store;
pub mod words;

#[cfg(test)]
mod tests;

/// The catalogue extension, known to salvage (once, as the app starts).
pub fn register() {
    fusion_catalogue::extend::register(schema::EXTENSION);
}
