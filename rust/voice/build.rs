//! On a Mac, Apple's speech recognition (`apple/Ear.swift`, ADR-155: its API is for Swift only) is built with Xcode's
//! `swiftc` and linked in. Without Swift, or with one older than macOS 26's, the build goes on without it and Fusion's
//! own model hears everything.

use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    println!("cargo:rustc-check-cfg=cfg(apple_ear)");
    println!("cargo:rerun-if-changed=apple/Ear.swift");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=DOCS_RS");
    let os = |k: &str| std::env::var(k).unwrap_or_default();
    if os("CARGO_CFG_TARGET_OS") == "ios" {
        // Xcode builds Ear.swift into the app, which hands its functions over (`apple::provide`)
        println!("cargo:rustc-cfg=apple_ear");
        return;
    }
    if os("CARGO_CFG_TARGET_OS") != "macos" {
        return;
    }
    if !cfg!(target_os = "macos") {
        // a type check from another system: the Rust side is checked, nothing is linked
        println!("cargo:rustc-cfg=apple_ear");
        return;
    }
    if let Err(why) = build(&os("CARGO_CFG_TARGET_ARCH")) {
        // (with the tools it needs, a failure is a mistake of ours: a quiet one would ship without Apple's hearing)
        let sdk = xcrun(&["--sdk", "macosx", "--show-sdk-version"]).unwrap_or_default();
        let major = sdk.split('.').next().and_then(|v| v.parse::<u32>().ok());
        if major.is_some_and(|v| v >= 26) {
            eprintln!("error: apple/Ear.swift didn't build: {why}");
            std::process::exit(1);
        }
        println!(
            "cargo:warning=Apple's speech recognition is left out: {why}. Install Xcode 26 or its command line tools to have it."
        );
    }
}

fn xcrun(args: &[&str]) -> Result<String, String> {
    let out = Command::new("/usr/bin/xcrun")
        .args(args)
        .output()
        .map_err(|e| format!("xcrun didn't start ({e})"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    } else {
        let said = String::from_utf8_lossy(&out.stderr);
        let first = said
            .lines()
            .find(|l| l.contains("error:"))
            .or_else(|| said.lines().next())
            .unwrap_or("no reason given");
        Err(first.to_string())
    }
}

fn build(arch: &str) -> Result<(), String> {
    let arch = if arch == "aarch64" { "arm64" } else { arch };
    let out = PathBuf::from(std::env::var("OUT_DIR").map_err(|e| e.to_string())?);
    let lib = out.join("libfusion_ear.a");
    let sdk = xcrun(&["--sdk", "macosx", "--show-sdk-path"])?;
    let min = std::env::var("MACOSX_DEPLOYMENT_TARGET").unwrap_or_else(|_| "13.0".into());
    let target = format!("{arch}-apple-macosx{min}");
    let lib_text = lib.to_string_lossy().into_owned();
    xcrun(&[
        "--sdk",
        "macosx",
        "swiftc",
        "-sdk",
        &sdk,
        "-target",
        &target,
        "-swift-version",
        "5",
        "-O",
        "-whole-module-optimization",
        "-parse-as-library",
        "-module-name",
        "FusionEar",
        "-emit-library",
        "-static",
        "-o",
        &lib_text,
        "apple/Ear.swift",
    ])?;
    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-lib=static=fusion_ear");
    for f in ["Foundation", "AVFoundation", "AVFAudio", "Speech"] {
        println!("cargo:rustc-link-lib=framework={f}");
    }
    // Swift's own libraries are part of macOS; the linker finds their stubs in the SDK and its toolchain
    println!("cargo:rustc-link-search=native={sdk}/usr/lib/swift");
    let swiftc = xcrun(&["--find", "swiftc"])?;
    if let Some(usr) = Path::new(&swiftc).parent().and_then(Path::parent) {
        println!(
            "cargo:rustc-link-search=native={}",
            usr.join("lib/swift/macosx").display()
        );
    }
    // cargo links for macOS 11 unless told otherwise, and Swift's concurrency library is then looked for by rpath; it's
    // in the system from macOS 12. (This reaches this crate's own tests only: a program needs the same line in its own
    // build.rs, as rust/app and rust/steps have.)
    println!("cargo:rustc-link-arg=-Wl,-rpath,/usr/lib/swift");
    println!("cargo:rustc-cfg=apple_ear");
    Ok(())
}
