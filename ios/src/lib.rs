//! Fusion for iPhone and iPad (ADR-139): the app ([`app`]), its keyboard ([`keys`]), Share to Fusion ([`share`]) and
//! Search in Fusion ([`look`]), UIKit called from Rust.
//! What they know (pairing, the dictionary, sync, what each key does) is in `rust/phone`, tested on any computer.
//!
//! Xcode links this library into each target. A C file of one call starts each: `app/main.c` calls
//! [`fusion_app_main`]; `keyboard/start.c`, `share/start.c` and `look/start.c` call [`fusion_keyboard_register`],
//! [`fusion_share_register`] and [`fusion_look_register`] as their extension loads, because iOS looks its class up by name
//! (`NSExtensionPrincipalClass`) before any Rust has run. Siri and Shortcuts come in through
//! `app/Intents.swift` ([`quick`]), the Apple Watch app through [`watch`] (ADR-149).
#![cfg(target_os = "ios")]

mod app;
mod camera;
mod capture;
mod cast;
mod draw;
mod face;
mod film;
mod form;
mod game;
mod keys;
mod later;
mod list;
mod look;
mod media;
mod outside;
mod page;
mod pick;
mod platform;
mod player;
mod question;
mod quick;
mod reel;
mod roll;
mod screen;
mod screens;
mod share;
mod shortcuts;
#[cfg(target_abi = "sim")]
mod sim;
mod sound;
mod talk;
mod theme;
mod watch;
mod words;

use objc2::{ClassType, MainThreadMarker};

/// The app's `main`: never returns.
#[unsafe(no_mangle)]
pub extern "C" fn fusion_app_main() {
    // main() runs on the main thread
    if let Some(mtm) = MainThreadMarker::new() {
        app::run(mtm);
    }
}

/// Apple's on-device speech recognition (`../rust/voice/apple/Ear.swift`), which only the app has: `app/main.c` gives
/// its functions here before [`fusion_app_main`].
///
/// # Safety
/// `ear` is null or a table of Ear.swift's own functions, in the order `Table` has them.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fusion_ear_use(ear: *const fusion_voice::apple::Table) {
    // SAFETY: the caller's promise
    if let Some(t) = unsafe { ear.as_ref() } {
        fusion_voice::apple::provide(*t);
    }
}

/// Makes the keyboard's class known to the Objective-C runtime.
#[unsafe(no_mangle)]
pub extern "C" fn fusion_keyboard_register() {
    let _ = keys::FusionKeyboard::class();
}

/// Makes Search in Fusion's class known to the Objective-C runtime.
#[unsafe(no_mangle)]
pub extern "C" fn fusion_look_register() {
    let _ = look::FusionLook::class();
}

/// Makes Share to Fusion's class known to the Objective-C runtime.
#[unsafe(no_mangle)]
pub extern "C" fn fusion_share_register() {
    let _ = share::FusionShare::class();
}

/// Makes the screen recording's class known to the Objective-C runtime.
#[unsafe(no_mangle)]
pub extern "C" fn fusion_screen_register() {
    let _ = cast::FusionCast::class();
}
