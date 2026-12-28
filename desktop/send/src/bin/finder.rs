//! Fusion in Finder (ADR-152): a mark on the files Fusion has, and Send to Fusion and Show in Fusion in the right-click
//! menu. An extra: the same things are in Finder's Services menu without it.

#[cfg(target_os = "macos")]
#[path = "finder_mac/mod.rs"]
mod mac;

#[cfg(target_os = "macos")]
fn main() -> std::process::ExitCode {
    mac::main()
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("Fusion's Finder extension is for the Mac.");
}
