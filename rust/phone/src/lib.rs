//! What Fusion's iPhone and iPad app and its keyboard know, without any of Apple's frameworks (ADR-139).
//!
//! - [`link`]: the pairing link a QR code carries.
//! - [`client`]: calls to the owner's Fusion (`/phone/v1/…`) over whichever of its addresses answers.
//! - [`store`]: the files the app and the keyboard share: the account, the dictionary, the newest clips.
//! - [`sync`]: the dictionary both ways.
//! - [`keyboard`]: the keys, shift, the bar above them, search, and what each press does to the text.
//! - [`page`] and [`screens`]: what each of the app's screens holds, made from what Fusion answers (ADR-142).
//! - [`outbox`]: what was recorded or added here, kept until Fusion has it.
//! - [`when`]: days, times and lengths in words.
//!
//! The iOS code (`ios/`) draws these and brings two things in: a way to send an HTTP call ([`client::Http`]) and the
//! keychain ([`store::Secrets`]).

pub mod client;
pub mod keyboard;
pub mod link;
pub mod outbox;
pub mod page;
pub mod screens;
pub mod store;
pub mod sync;
mod text;
pub mod when;

/// Milliseconds since 1970, as the dictionary keeps its times.
pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}
