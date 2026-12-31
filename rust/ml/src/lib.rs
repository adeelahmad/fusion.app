//! pytts's models in Rust (unit 13, ADR-007), each through an existing library: Silero VAD (`silero`)
//! and CAM++ voiceprints (`campplus`, features from kaldi-native-fbank) on ONNX Runtime through `ort`,
//! loaded from the library the machine has (ORT_DYLIB_PATH, PYTTS_ORT_LIB, the Python environment's
//! onnxruntime, or a system install); the GTCRN denoiser (`gtcrn`) and SenseVoice (`sensevoice`)
//! through sherpa-onnx, the library the original runs them with; fastembed's local text embeddings
//! (`textembed`) on ONNX Runtime with Hugging Face's tokenizers.

#![deny(unsafe_code)]

pub mod campplus;
pub mod clap;
pub mod fetch;
pub mod florence;
pub mod gemma;
pub mod gemma4;
pub mod gliner;
pub mod gtcrn;
mod hindi;
mod japanese;
pub mod laya;
pub mod litert;
pub mod models;
pub mod music;
pub mod names;
pub mod parakeet;
mod pocket;
#[expect(
    unsafe_code,
    reason = "SenseVoice's emotion and event are only in sherpa-onnx's C API (its JSON result)"
)]
pub mod sensevoice;
pub mod sentiment;
pub mod silero;
pub mod slm;
pub mod speech;
pub mod spm;
pub mod textembed;
pub mod timed;
pub mod vision;
pub mod voice;
pub mod yamnet;
pub mod zonos;

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use ort::environment::Environment;
use ort::session::Session;
use ort::session::builder::GraphOptimizationLevel;

/// Why a model can't run here, worded for the person reading the run's log.
#[derive(Debug, Clone, PartialEq)]
pub struct MlError(pub String);

impl std::fmt::Display for MlError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for MlError {}

impl From<ort::Error> for MlError {
    fn from(e: ort::Error) -> MlError {
        MlError(format!("ONNX Runtime: {e}"))
    }
}

pub type Result<T> = std::result::Result<T, MlError>;

#[cfg(any(not(unix), all(feature = "ort-static", not(feature = "ort-dynamic"))))]
static ENV: OnceLock<std::result::Result<Environment, String>> = OnceLock::new();
/// The library `environment()` loaded (or tried to load).
static LIBRARY: OnceLock<PathBuf> = OnceLock::new();

/// The ONNX Runtime library `environment()` found, once it has looked (`pytts doctor` reports it); None
/// when it's the one built into this program.
pub fn loaded_library() -> Option<&'static Path> {
    LIBRARY.get().map(PathBuf::as_path)
}

/// Whether ONNX Runtime is the one built into this program (sherpa-onnx's), not a library loaded at run time.
pub const BUILT_IN: bool = cfg!(all(feature = "ort-static", not(feature = "ort-dynamic")));

/// The built-in ONNX Runtime's version ("1.28.2"); None when it's loaded at run time (its file name says it).
#[cfg(all(feature = "ort-static", not(feature = "ort-dynamic")))]
#[expect(unsafe_code, reason = "ONNX Runtime's version is only in its C API")]
pub fn built_in_version() -> Option<String> {
    // SAFETY: OrtGetApiBase is ONNX Runtime's entry point, linked into this program with sherpa-onnx's static
    // libraries; it returns a pointer to a static table, and GetVersionString a static NUL-terminated string
    // that is only read here.
    unsafe {
        let base = ort::sys::OrtGetApiBase();
        if base.is_null() {
            return None;
        }
        let v = ((*base).GetVersionString)();
        (!v.is_null()).then(|| std::ffi::CStr::from_ptr(v).to_string_lossy().into_owned())
    }
}

/// The built-in ONNX Runtime's version: there is none in a build that loads it at run time.
#[cfg(not(all(feature = "ort-static", not(feature = "ort-dynamic"))))]
pub fn built_in_version() -> Option<String> {
    None
}

/// The version of the ONNX Runtime loaded at run time ("1.23.2"), as the library says it
/// (`OrtGetApiBase()->GetVersionString()`): its file name doesn't always (sherpa-onnx's libonnxruntime.so).
#[cfg(feature = "ort-dynamic")]
#[expect(unsafe_code, reason = "ONNX Runtime's version is only in its C API")]
pub fn loaded_version() -> Option<String> {
    let path = loaded_library()?;
    // SAFETY: `path` is the ONNX Runtime library ort has loaded into this process already (opening it again only
    // takes another reference, dropped at the end); OrtGetApiBase is its entry point, returning a pointer to a
    // static table, and GetVersionString a static NUL-terminated string that is only read here.
    unsafe {
        let lib = libloading::Library::new(path).ok()?;
        let get: libloading::Symbol<'_, unsafe extern "C" fn() -> *const ort::sys::OrtApiBase> =
            lib.get(b"OrtGetApiBase").ok()?;
        let base = get();
        if base.is_null() {
            return None;
        }
        let v = ((*base).GetVersionString)();
        (!v.is_null()).then(|| std::ffi::CStr::from_ptr(v).to_string_lossy().into_owned())
    }
}

/// The version of the ONNX Runtime loaded at run time: none is, in this build.
#[cfg(not(feature = "ort-dynamic"))]
pub fn loaded_version() -> Option<String> {
    None
}

/// The ONNX Runtime library to load: ORT_DYLIB_PATH or FUSION_ORT_LIB (PYTTS_ORT_LIB) when set, else the one beside this
/// program (sherpa-onnx's, on Linux and macOS), else a system install. No Python environment is asked (the single binary,
/// unit SB); without a library, the ONNX Runtime linked in with sherpa-onnx runs.
pub fn library() -> Option<PathBuf> {
    // (the rename's names spelled out: this crate doesn't depend on fusion-config's brand)
    for k in ["ORT_DYLIB_PATH", "FUSION_ORT_LIB", "PYTTS_ORT_LIB"] {
        if let Some(p) = std::env::var_os(k).filter(|p| !p.is_empty()) {
            return Some(PathBuf::from(p));
        }
    }
    if let Some(p) = beside_binary() {
        return Some(p);
    }
    let system = [
        "/opt/homebrew/lib/libonnxruntime.dylib",
        "/usr/local/lib/libonnxruntime.dylib",
        "/usr/local/lib/libonnxruntime.so",
        "/usr/lib/libonnxruntime.so",
        "/usr/lib/x86_64-linux-gnu/libonnxruntime.so",
        "/usr/lib/aarch64-linux-gnu/libonnxruntime.so",
    ];
    system.iter().map(PathBuf::from).find(|p| p.is_file())
}

/// The ONNX Runtime that came with this program: sherpa-onnx's shared library beside the binary (Linux and macOS
/// builds copy it there; the binary's rpath finds it), so ort and sherpa-onnx share one.
fn beside_binary() -> Option<PathBuf> {
    // (the binary itself, when it was started through a link: ~/.local/bin/pytts, make install's)
    let exe = std::env::current_exe().ok()?;
    let exe = std::fs::canonicalize(&exe).unwrap_or(exe);
    let dir = exe.parent()?;
    let prefix = format!("{}onnxruntime", std::env::consts::DLL_PREFIX);
    let suffix = std::env::consts::DLL_SUFFIX;
    // libonnxruntime.so, libonnxruntime.1.28.2.dylib, onnxruntime.dll; the shortest name (the plain one) first
    let found = |d: &std::path::Path| -> Option<PathBuf> {
        let mut names: Vec<PathBuf> = std::fs::read_dir(d)
            .ok()?
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .is_some_and(|n| {
                        n.starts_with(&prefix)
                            && (n.ends_with(suffix) || n.contains(&format!("{suffix}.")))
                    })
            })
            .filter(|p| p.is_file())
            .collect();
        names.sort_by_key(|p| p.as_os_str().len());
        names.into_iter().next()
    };
    // (an example's or a test's binary sits one folder below the libraries)
    found(dir).or_else(|| found(dir.parent()?))
}

/// The ONNX Runtime environment (loaded once).
#[cfg(all(feature = "ort-static", not(feature = "ort-dynamic")))]
pub fn environment() -> Result<&'static Environment> {
    let env = ENV.get_or_init(|| {
        let api = built_in_api()?;
        ort::set_api(api);
        ort::init()
            .with_name("pytts")
            .build()
            .map_err(|e| format!("ONNX Runtime (built in): {e}"))
    });
    env.as_ref().map_err(|e| MlError(e.clone()))
}

/// The C API of the ONNX Runtime built into this program (sherpa-onnx's static libraries), at the version
/// this build was written for.
#[cfg(all(feature = "ort-static", not(feature = "ort-dynamic")))]
#[expect(
    unsafe_code,
    reason = "ONNX Runtime's API table only comes from its C entry point"
)]
fn built_in_api() -> std::result::Result<ort::sys::OrtApi, String> {
    // SAFETY: OrtGetApiBase is ONNX Runtime's entry point, linked into this program with sherpa-onnx's static
    // libraries; it returns a pointer to a static table whose GetApi returns a pointer to a static API table
    // of the version asked for, or null when it has none (checked before it is read and copied).
    unsafe {
        let base = ort::sys::OrtGetApiBase();
        if base.is_null() {
            return Err("ONNX Runtime (built in) has no API".into());
        }
        let api = ((*base).GetApi)(ort::sys::ORT_API_VERSION);
        if api.is_null() {
            return Err(format!(
                "ONNX Runtime (built in) lacks API version {}",
                ort::sys::ORT_API_VERSION
            ));
        }
        Ok((*api).clone())
    }
}

/// The ONNX Runtime environment (loaded once, from the library `library()` finds). ort allows one environment
/// per process, and docling.rs (page layout, ADR-126) makes its sessions from its own: so here the library is
/// loaded first, then docling's environment built once (telemetry off) and shared by every model.
#[cfg(all(unix, not(all(feature = "ort-static", not(feature = "ort-dynamic")))))]
pub fn environment() -> Result<&'static Environment> {
    static SHARED: OnceLock<std::result::Result<&'static Environment, String>> = OnceLock::new();
    let env = SHARED.get_or_init(|| {
        let Some(lib) = library() else {
            return Err("ONNX Runtime isn't installed here: pip install onnxruntime (or brew install onnxruntime), \
                        or set ORT_DYLIB_PATH to its library"
                .to_string());
        };
        let _ = LIBRARY.set(lib.clone());
        // loads the library (the builder it returns isn't used: docling builds the one environment)
        drop(ort::init_from(&lib).map_err(|e| format!("ONNX Runtime at {}: {e}", lib.display()))?);
        docling_onnx::environment().map_err(|e| format!("ONNX Runtime at {}: {e}", lib.display()))
    });
    env.clone().map_err(MlError)
}

/// The ONNX Runtime environment (loaded once, from the library `library()` finds).
#[cfg(all(
    not(unix),
    not(all(feature = "ort-static", not(feature = "ort-dynamic")))
))]
pub fn environment() -> Result<&'static Environment> {
    let env = ENV.get_or_init(|| {
        let Some(lib) = library() else {
            return Err("ONNX Runtime isn't installed here: pip install onnxruntime (or brew install onnxruntime), \
                        or set ORT_DYLIB_PATH to its library"
                .to_string());
        };
        let _ = LIBRARY.set(lib.clone());
        let built = ort::init_from(&lib)
            .map_err(|e| format!("ONNX Runtime at {}: {e}", lib.display()))?
            .with_name("pytts")
            .build()
            .map_err(|e| format!("ONNX Runtime at {}: {e}", lib.display()))?;
        Ok(built)
    });
    env.as_ref().map_err(|e| MlError(e.clone()))
}

/// A session on one thread (as the original's sessions are), from a file or from the model's bytes.
///
/// When ONNX Runtime can't set a model up (on a Mac, fastembed's quantized MiniLM stopped with "Encountered
/// unknown exception in Initialize()", 2026-12-02), it tries once more with its graph rewrites, the weights'
/// prepacking and Arm's KleidiAI kernels off: a model needs none of them to run, they only make it faster.
pub fn session(model: Model<'_>, threads: usize) -> Result<Session> {
    let first = match build(&model, threads, false) {
        Ok(s) => return Ok(s),
        Err(e) => e,
    };
    match build(&model, threads, true) {
        Ok(s) => {
            eprintln!(
                "{first}{}: running it with the optimizations off",
                runtime()
            );
            Ok(s)
        }
        Err(again) if again == first => Err(MlError(format!("{first}{}", runtime()))),
        Err(again) => Err(MlError(format!(
            "{first}{} (and with the optimizations off: {again})",
            runtime()
        ))),
    }
}

/// One try at a session: as ONNX Runtime sets it up by default, or `plain` (no graph rewrites, no prepacked
/// weights, no KleidiAI kernels).
fn build(model: &Model<'_>, threads: usize, plain: bool) -> Result<Session> {
    let env = environment()?;
    let err = |e: &dyn std::fmt::Display| MlError(format!("ONNX Runtime: {e}"));
    let mut b = Session::builder(env)?
        .with_intra_threads(threads.max(1))
        .map_err(|e| err(&e))?
        // ONNX Runtime's threads spin while they wait for the next piece of work. That costs a core or two all through
        // background indexing, and on a busy computer it takes the time the work itself needs.
        .with_intra_op_spinning(false)
        .map_err(|e| err(&e))?
        .with_inter_threads(1)
        .map_err(|e| err(&e))?;
    if plain {
        b = b
            .with_optimization_level(GraphOptimizationLevel::Disable)
            .map_err(|e| err(&e))?
            .with_prepacking(false)
            .map_err(|e| err(&e))?
            // (where ONNX Runtime has the key, 1.22 and later on Arm; others keep it and ignore it)
            .with_config_entry("mlas.disable_kleidiai", "1")
            .map_err(|e| err(&e))?;
    }
    Ok(match model {
        Model::File(p) => b.commit_from_file(p)?,
        Model::Bytes(bytes) => b.commit_from_memory(bytes)?,
        Model::Apart(graph, weights) => b
            .with_external_initializer_file_in_memory(fusion_litert::WEIGHTS, weights.clone())
            .map_err(|e| err(&e))?
            .commit_from_memory(graph)?,
    })
}

/// Which ONNX Runtime this is, for the errors: its version and its library, as far as they're known.
fn runtime() -> String {
    match (loaded_version().or_else(built_in_version), loaded_library()) {
        (Some(v), Some(p)) => format!(" (ONNX Runtime {v}, {})", p.display()),
        (None, Some(p)) => format!(" ({})", p.display()),
        (Some(v), None) => format!(" (ONNX Runtime {v})"),
        (None, None) => String::new(),
    }
}

/// Where a model comes from.
pub enum Model<'a> {
    File(&'a Path),
    Bytes(&'a [u8]),
    /// A graph and, beside it, its larger tensors (`fusion_litert::Onnx`).
    Apart(&'a [u8], std::sync::Arc<[u8]>),
}

/// A session for a converted model. (The weights go to ONNX Runtime as they are, never through the graph's own bytes.)
pub fn session_of(model: fusion_litert::Onnx, threads: usize) -> Result<Session> {
    let fusion_litert::Onnx { graph, weights } = model;
    session(Model::Apart(&graph, weights.into()), threads)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_model_that_fails_both_ways_says_why_once() {
        let Err(e) = session(Model::Bytes(b"not a model"), 1) else {
            panic!("a session from bytes that aren't a model");
        };
        assert!(e.0.starts_with("ONNX Runtime"), "{e}");
        assert!(!e.0.contains("with the optimizations off"), "{e}");
    }

    #[test]
    fn a_model_runs_with_the_optimizations_off() {
        // Silero's model, as plain as the second try makes it
        let s = build(&Model::Bytes(silero::MODEL), 1, true);
        assert!(s.is_ok(), "{:?}", s.err());
    }
}
