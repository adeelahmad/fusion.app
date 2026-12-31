//! fusion-mail: email as a source (plan P14). A watched IMAP account is a source like a watched folder: each new
//! message is fetched once, kept as an `.eml` file and catalogued as an email resource, and the built-in flow `email`
//! reads it: its headers as facts, its attachments as resources of their own (which go on to their own flows), its
//! text for search, and the people in it linked to Fusion's people. Pure Rust, in the binary: IMAP over rustls, MIME
//! with mail-parser.
//!
//! - [`imap`] watches a mailbox (ported from anytopdf-imap).
//! - [`parse`] reads one message.
//! - [`settings`] holds the accounts (`mail.json`) and their passwords (the system's own store).
//! - [`watch`] runs the accounts and catalogues what they take.
//! - [`people`] links addresses to people (the extension `fusion_mail`).
//! - [`relevance`] decides, by rules, whether a message is worth taking in; [`inbox`] keeps every message with that
//!   verdict, so held-back mail is still there to read and import (ADR-122).
//! - [`important`] decides, by rules, which new mail is worth telling the owner of, on their phone too (ADR-199).
//! - [`threads`] puts messages that answer each other in one conversation; [`mbox`] takes old mail in from a file;
//!   [`msg`] reads Outlook's `.msg`.
//! - [`steps`] holds the nodes `email.parse`, `email.text`, `email.people`, `email.thread` and `email.split`;
//!   [`flows`] the flows `email` and `mailbox`.
//! - [`api`] holds `/api/mail…`.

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

pub mod answer;
pub mod api;
pub mod asks;
pub mod boxes;
pub mod client_api;
pub mod codes;
pub mod compose;
pub mod flows;
pub mod found;
pub mod hands;
pub mod html;
pub mod imap;
pub mod important;
pub mod inbox;
pub mod judge;
pub mod mbox;
pub mod msg;
pub mod parse;
pub mod people;
pub mod relevance;
pub mod rules;
pub mod search;
pub mod send;
pub mod servers;
pub mod settings;
pub use fusion_signin as signin;
pub mod steps;
pub mod threads;
pub mod watch;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_client;
#[cfg(test)]
mod tests_real_server;
