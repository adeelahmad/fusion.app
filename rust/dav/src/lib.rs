//! Calendars and address books kept elsewhere (ADR-202): iCloud, Google, Fastmail, Nextcloud and any other server that
//! speaks CalDAV (RFC 4791) or CardDAV (RFC 6352).
//!
//! [`Client`] says what's there ([`Client::find`]), what changed since last time ([`Client::changes`]), and reads and
//! writes the things themselves, as text: it knows nothing of what's in them. [`accounts`] is the one list of who is
//! signed in where, for calendars and contacts alike; no password is in it.

#![forbid(unsafe_code)]
#![cfg_attr(
    not(test),
    deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)
)]

pub mod accounts;
mod client;
mod xml;

pub use client::{Auth, Changes, Client, Collection, Error, Found, Item, Put, Service, near};

#[cfg(test)]
mod tests;
