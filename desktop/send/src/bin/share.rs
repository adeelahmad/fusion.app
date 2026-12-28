//! Fusion in the Share menu (ADR-152): a small window with Send, and room for a note, people, tags and a collection.
//! Return sends; everything else is optional.

#[cfg(target_os = "macos")]
#[path = "share_mac/mod.rs"]
mod mac;

#[cfg(target_os = "macos")]
fn main() -> std::process::ExitCode {
    mac::main()
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("Fusion's Share menu is for the Mac.");
}
