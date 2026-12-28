//! - On Linux and macOS, sherpa-onnx's shared libraries (libsherpa-onnx-c-api, libonnxruntime) are copied beside
//!   the programs cargo builds (target/<profile>; tests and examples sit one folder below): the rpath finds them
//!   there, wherever the folder is moved (rust/ml/Cargo.toml says why they're the shared ones).
//! - The compute plugins built as WebAssembly (`make plugins-wasm`, which release builds run first) are built into
//!   the program: each `rust/plugins/compute/<id>/` holding a plugin.yml and its .wasm files goes in whole, and
//!   Fusion unpacks it into its home on start (src/plugin.rs). A folder without its .wasm is left out, so a
//!   plain `cargo build` still works, without them.
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    match std::env::var("CARGO_CFG_TARGET_OS").as_deref() {
        Ok("linux") => println!("cargo:rustc-link-arg=-Wl,-rpath,$ORIGIN:$ORIGIN/.."),
        Ok("macos") => {
            println!("cargo:rustc-link-arg=-Wl,-rpath,@loader_path");
            println!("cargo:rustc-link-arg=-Wl,-rpath,@loader_path/..");
            // Swift's own libraries (fusion-voice's Ear.swift): without it `fusion` doesn't start
            println!("cargo:rustc-link-arg=-Wl,-rpath,/usr/lib/swift");
        }
        _ => {}
    }
    bundled_plugins();
}

/// `$OUT_DIR/bundled_plugins.rs`: `BUNDLED`, the built compute plugins as (id, [(file, bytes)]).
fn bundled_plugins() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../plugins/compute");
    println!("cargo:rerun-if-changed={}", root.display());
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(&root)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.join("plugin.yml").is_file())
        .collect();
    dirs.sort();
    let mut code =
        String::from("pub static BUNDLED: &[fusion_plugins::BundledPlugin<'static>] = &[\n");
    for dir in dirs {
        println!("cargo:rerun-if-changed={}", dir.display());
        let mut wasm: Vec<PathBuf> = std::fs::read_dir(&dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "wasm") && p.is_file())
            .collect();
        if wasm.is_empty() {
            continue;
        }
        wasm.sort();
        let Some(id) = dir.file_name().map(|n| n.to_string_lossy().into_owned()) else {
            continue;
        };
        let _ = writeln!(code, "    ({id:?}, &[");
        for f in std::iter::once(dir.join("plugin.yml")).chain(wasm) {
            println!("cargo:rerun-if-changed={}", f.display());
            let name = f
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let at = f.canonicalize().unwrap_or(f);
            let _ = writeln!(
                code,
                "        ({name:?}, include_bytes!({:?})),",
                at.display().to_string()
            );
        }
        code.push_str("    ]),\n");
    }
    code.push_str("];\n");
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap_or_else(|_| ".".into()))
        .join("bundled_plugins.rs");
    if std::fs::read_to_string(&out).ok().as_deref() != Some(code.as_str()) {
        let _ = std::fs::write(&out, code);
    }
}
