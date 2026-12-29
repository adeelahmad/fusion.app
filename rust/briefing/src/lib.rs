//! fusion-briefing: a briefing in the morning, on what matters today, and one in the evening, on what happened and
//! what's coming (ADR-200).
//!
//! - [`gather`] collects the facts from what Fusion knows already: calendars, to-dos, email from people the owner
//!   knows, birthdays, documents running out, what sites they follow brought, and the day itself.
//! - [`words`] says them, by rules: a time, a name or an amount is always the one that was gathered, it takes no time,
//!   and it works on a computer with no model at all.
//! - [`choices`] is what a person can choose: when, what goes in, how long, and who reads it.
//!
//! Nothing here plays or makes a sound: the app does (`rust/app/src/briefing.rs`).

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

pub mod choices;
pub mod gather;
pub mod words;

#[cfg(test)]
mod tests;
