fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    // fusion-voice's Swift (Apple's speech recognition): its concurrency library is in macOS, looked for by rpath
    if std::env::var("CARGO_CFG_TARGET_OS").is_ok_and(|v| v == "macos") {
        println!("cargo:rustc-link-arg=-Wl,-rpath,/usr/lib/swift");
    }
}
