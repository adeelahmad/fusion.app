//! What Fusion's iPhone and iPad app and its keyboard know, without any of Apple's frameworks (ADR-139).
//!
//! - [`link`]: the pairing link a QR code carries.
//! - [`client`]: calls to the owner's Fusion (`/phone/v1/…`) over whichever of its addresses answers.
//! - [`store`]: the files the app and the keyboard share: the account, the dictionary, the newest clips.
//! - [`sync`]: the dictionary both ways.
//! - [`keyboard`]: the keys, shift, the bar above them, search, and what each press does to the text.
//! - [`page`] and [`screens`]: what each of the app's screens holds, made from what Fusion answers (ADR-142).
//! - [`outbox`]: what was recorded or added here, kept until Fusion has it.
//! - [`tape`]: a recording being made, which a crash can't undo, sent while it grows (ADR-157).
//! - [`kept`]: what Fusion answered before, for when the computer is away; [`changes`]: what's to be told once it's
//!   back (ADR-156).
//! - [`quick`]: what Siri, Shortcuts and the Watch ask in one go; [`links`]: what other apps' links may (ADR-149).
//! - [`outside`]: widgets, notices and the device's own search; [`apart`]: searching without the computer (ADR-187).
//! - [`stream`]: a long video in pieces, for the system's own player (ADR-212).
//! - [`roll`]: the camera roll that sends itself (ADR-195).
//! - [`talk`]: a conversation, out loud or typed (ADR-155).
//! - [`when`]: days, times and lengths in words.
//!
//! The iOS code (`ios/`) draws these and brings two things in: a way to send an HTTP call ([`client::Http`]) and the
//! keychain ([`store::Secrets`]).

pub mod apart;
pub mod changes;
pub mod client;
mod days;
pub mod dictate;
mod fields;
mod files;
mod games;
pub mod kept;
pub mod keyboard;
pub mod link;
pub mod links;
pub mod mix;
pub mod narrow;
pub mod offline;
mod organise;
pub mod outbox;
pub mod outside;
pub mod page;
mod papers;
mod photos;
mod places;
pub mod quick;
pub mod recording;
pub mod review;
pub mod roll;
pub mod screens;
pub mod sent;
pub mod smart;
pub mod store;
pub mod stream;
pub mod sync;
#[cfg(feature = "talk")]
pub mod talk;
pub mod tape;
mod text;
mod todos;
mod typing;
pub mod when;

/// Milliseconds since 1970, as the dictionary keeps its times.
pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}
