//! Fusion's keyboard for the Mac (ADR-138): an input method, which macOS starts when you choose it in the input menu
//! and which sees the keys you type only then (and never in a password field: macOS turns it off there).
//!
//! It types like the English keyboard. A word that starts something in your dictionary shows it in a small list:
//! Tab, or the arrows and Return, or a click types it. `;;` and a few words searches what you copied and the archive.
//! What the keys do is `fusion_dictionary::typing`, the same as on the iPhone; this is what macOS needs around it:
//!
//! - [`mac::input`]: the input method (InputMethodKit), key events to [`Key`](fusion_dictionary::typing::Key)s;
//! - [`mac::list`]: the list of suggestions beside the text;
//! - [`mac::data`]: the dictionary, read from Fusion's home, and Fusion's API for searching and counting uses;
//! - [`mac::source`]: `--register`, which tells macOS about it (Fusion's Set Up Keyboard… runs that).

#[cfg(target_os = "macos")]
mod mac;

#[cfg(target_os = "macos")]
fn main() -> std::process::ExitCode {
    mac::main()
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("Fusion's keyboard is for the Mac.");
}
