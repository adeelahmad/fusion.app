//! fusion-calendar: the owner's calendars, read into Fusion (ADR-201), so the briefings (ADR-200), the Calendar page
//! and Ask know what's on. Four ways in, all kept as files in `<home>/calendars`, with no table of their own:
//!
//! - an address that gives iCalendar (Google's secret address, a shared iCloud calendar, Outlook, any other), read
//!   again by itself; the last good copy stays, so a day offline changes nothing;
//! - an `.ics` file;
//! - invitations in the owner's email, with nothing to set up ([`invites`]);
//! - events of the owner's own ([`own`]).
//!
//! Fusion only reads other calendars: nothing is sent to them. [`read`] works out repeats and time zones, on this
//! computer; [`store`] keeps the files and gives what's on between two days.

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

pub mod invites;
pub mod own;
pub mod read;
pub mod store;
pub mod zone;

#[cfg(test)]
mod tests;
