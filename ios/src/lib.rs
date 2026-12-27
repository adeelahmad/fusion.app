//! Fusion for iPhone and iPad (ADR-139): the app ([`app`]) and its keyboard ([`keys`]), UIKit called from Rust.
//! What they know (pairing, the dictionary, sync, what each key does) is in `rust/phone`, tested on any computer.
//!
//! Xcode links this library into both targets. Two C files of one call each start it: `app/main.c` calls
//! [`fusion_app_main`], and `keyboard/start.c` calls [`fusion_keyboard_register`] as the extension loads, because
//! iOS looks the keyboard's class up by name (`NSExtensionPrincipalClass`) before any Rust has run.
#![cfg(target_os = "ios")]

mod app;
mod capture;
mod draw;
mod form;
mod keys;
mod list;
mod media;
mod page;
mod platform;
mod screens;
mod theme;

use objc2::{ClassType, MainThreadMarker};

/// The app's `main`: never returns.
#[unsafe(no_mangle)]
pub extern "C" fn fusion_app_main() {
    // main() runs on the main thread
    if let Some(mtm) = MainThreadMarker::new() {
        app::run(mtm);
    }
}

/// Makes the keyboard's class known to the Objective-C runtime.
#[unsafe(no_mangle)]
pub extern "C" fn fusion_keyboard_register() {
    let _ = keys::FusionKeyboard::class();
}
