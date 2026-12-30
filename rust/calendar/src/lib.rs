//! fusion-calendar: the owner's calendars (ADR-201, ADR-202), for the Calendar page, the briefings (ADR-200), search and
//! Ask. All of it is kept as files in `<home>/calendars`:
//!
//! - events of the owner's own, in one calendar or more ([`items`]);
//! - calendars kept in step both ways with iCloud, Google, Fastmail or any server that speaks CalDAV ([`sync`]);
//! - an address that gives iCalendar (Google's secret address, a shared iCloud calendar, Outlook), read again by itself;
//!   the last good copy stays, so a day offline changes nothing;
//! - an `.ics` file;
//! - invitations in the owner's email, with nothing to set up ([`invites`]).
//!
//! [`read`] works out repeats and time zones, on this computer; [`change`] changes an event's text and leaves what it
//! doesn't know as it was ([`text`]); [`store`] keeps the list and gives what's on between two days.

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

pub mod change;
pub mod found;
pub mod guests;
pub mod index;
pub mod invites;
pub mod items;
pub mod own;
pub mod read;
pub mod remind;
pub mod store;
pub mod sync;
pub mod text;
pub mod words;
pub mod zone;

#[cfg(test)]
mod tests;
