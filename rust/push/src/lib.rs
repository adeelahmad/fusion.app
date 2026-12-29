//! fusion-push: a notice on the owner's phone, tablet and watch as it happens (ADR-199).
//!
//! The way in is Web Push, which needs no developer account and no server of Fusion's: Fusion's own pages, opened over
//! https and (on an iPhone or iPad) added to the Home Screen, ask the device for an address to send to; this computer
//! then sends each notice there. An iPhone shows it on its Lock Screen and passes it to the Apple Watch worn with it.
//!
//! - What a notice says is locked on this computer for that one device (RFC 8291). Apple, Google, Mozilla or Microsoft
//!   carry it and can't read it; they see that this Fusion sent this device something, when, and how long it was.
//! - Only their own services are ever sent to ([`devices::carrier`]), whatever address a page gives.
//! - [`key`] holds the key this Fusion signs with; [`devices`] the devices and the kinds they're told of; [`send`] the
//!   queue; [`api`] `/api/push…`.
//!
//! [`listen`] hears every notification as it's made (`fusion_reads::notify`) and only queues it.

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
pub mod devices;
pub mod key;
pub mod send;

use std::path::PathBuf;

use fusion_reads::notify::{Forward, Forwarded};
use pycompat::Py;

/// What hears the notifications: each new one of a kind the devices are told of is sent to them, unless it's quiet
/// hours; one that grows (12 recordings, 5 emails) is sent once more when it has stopped growing, in its place.
pub fn listen(home: PathBuf) -> Forward {
    Box::new(move |f: &Forwarded<'_>| {
        let Py::Dict(n) = f.note else { return };
        let text = |k: &str| match n.get_str(k) {
            Some(Py::Str(t)) => t.clone(),
            _ => String::new(),
        };
        if f.quiet {
            return;
        }
        let kept = devices::load(&home);
        if kept.devices.is_empty() || !kept.tells(&text("kind")) {
            return;
        }
        let id = match n.get_str("id") {
            Some(v) => v.to_str(),
            None => return,
        };
        let note = send::Note {
            tag: format!("fusion-{id}"),
            title: text("title"),
            body: text("body"),
            link: text("link"),
            kind: text("kind"),
            again: !f.fresh,
        };
        send::queue(&home, note);
    })
}
