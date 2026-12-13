//! On Linux and macOS, sherpa-onnx's shared libraries (libsherpa-onnx-c-api, libonnxruntime) are copied beside
//! the programs cargo builds (target/<profile>; tests and examples sit one folder below): the rpath finds them
//! there, wherever the folder is moved (rust/ml/Cargo.toml says why they're the shared ones).
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    match std::env::var("CARGO_CFG_TARGET_OS").as_deref() {
        Ok("linux") => println!("cargo:rustc-link-arg=-Wl,-rpath,$ORIGIN:$ORIGIN/.."),
        Ok("macos") => {
            println!("cargo:rustc-link-arg=-Wl,-rpath,@loader_path");
            println!("cargo:rustc-link-arg=-Wl,-rpath,@loader_path/..");
        }
        _ => {}
    }
}
