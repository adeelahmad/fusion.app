//! On a Mac, this crate's test programs find Swift's own libraries, which are part of macOS (fusion-voice's
//! `Ear.swift` uses them).
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo:rustc-link-arg=-Wl,-rpath,/usr/lib/swift");
    }
}
