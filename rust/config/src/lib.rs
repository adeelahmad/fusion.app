//! pytts's settings and ports in Rust, as `pytts/settings.py` and `pytts/ports.py` work them out.
//!
//! The Python original is dynamically typed and its answers show Python's own rules (the errors it
//! raises, `str()` of values, pathlib's normalising of paths, PyYAML's reading of YAML 1.1), so this
//! crate keeps values as [`pycompat::Py`] and reproduces those rules; the recording in
//! rust/settings/cases.jsonl holds it to the original (rust-anything diff). Errors are [`PyError`]:
//! the Python exception's class and text.

#![forbid(unsafe_code)]

pub mod brand;
pub mod env;
pub mod filters;
pub mod fresh;
pub mod homeplace;
pub mod memory;
pub mod namespaces;
pub mod path;
pub mod ports;
pub mod prefs;
pub mod py;
pub mod screen;
pub mod settings;
pub mod speech_model;
mod table;
pub mod vault;
#[cfg(windows)]
pub mod win;

pub use env::Env;
pub use settings::{Paths, Settings};

/// pytts's version: pytts/__init__.py's `__version__` (a test keeps the two the same).
pub const VERSION: &str = "0.6.0";

/// A Python exception: its class (`ValueError`, `yaml.parser.ParserError`; `SystemExit` for the
/// original's `raise SystemExit(text)`) and its text (`str(e)`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PyError {
    pub kind: &'static str,
    pub message: String,
}

impl PyError {
    pub fn new(kind: &'static str, message: impl Into<String>) -> PyError {
        PyError {
            kind,
            message: message.into(),
        }
    }

    /// `raise SystemExit(text)`: how the original stops on a setting it can't use.
    pub fn exit(message: impl Into<String>) -> PyError {
        PyError::new("SystemExit", message)
    }

    /// An error given as `"Kind: text"` (pycompat's convention).
    pub fn parse(text: &str, default_kind: &'static str) -> PyError {
        const KINDS: [&str; 4] = ["ValueError", "OverflowError", "TypeError", "KeyError"];
        match text.split_once(": ") {
            Some((kind, rest)) => match KINDS.iter().find(|k| **k == kind) {
                Some(k) => PyError::new(k, rest),
                None => PyError::new(default_kind, text),
            },
            None => PyError::new(default_kind, text),
        }
    }

    pub fn is(&self, kinds: &[&str]) -> bool {
        kinds.contains(&self.kind)
    }

    /// `isinstance(e, base)`: Python's exception classes, and pytts's own, by their bases.
    pub fn is_a(&self, base: &str) -> bool {
        let mut kind = self.kind;
        loop {
            if kind == base {
                return true;
            }
            match exception_base(kind) {
                Some(up) => kind = up,
                None => return false,
            }
        }
    }
}

/// The class an exception class derives from (None for BaseException).
fn exception_base(kind: &str) -> Option<&'static str> {
    Some(match kind {
        "BaseException" => return None,
        "Exception"
        | "SystemExit"
        | "KeyboardInterrupt"
        | "GeneratorExit"
        | "asyncio.CancelledError" => "BaseException",
        "FloatingPointError" | "OverflowError" | "ZeroDivisionError" => "ArithmeticError",
        "ModuleNotFoundError" => "ImportError",
        "IndexError" | "KeyError" => "LookupError",
        "UnboundLocalError" => "NameError",
        "BlockingIOError" | "ChildProcessError" | "ConnectionError" | "FileExistsError"
        | "FileNotFoundError" | "InterruptedError" | "IsADirectoryError" | "NotADirectoryError"
        | "PermissionError" | "ProcessLookupError" | "TimeoutError" | "socket.gaierror"
        | "socket.herror" | "ssl.SSLError" => "OSError",
        "BrokenPipeError"
        | "ConnectionAbortedError"
        | "ConnectionRefusedError"
        | "ConnectionResetError" => "ConnectionError",
        "NotImplementedError"
        | "RecursionError"
        | "ToolError"
        | "PeerError"
        | "Busy"
        | "SetupError"
        | "LLMError"
        | "OffsiteError"
        | "RcloneError"
        | "ToolMissing"
        | "SonicError" => "RuntimeError",
        "UnicodeError" | "json.JSONDecodeError" | "JSONDecodeError" | "RuleError" => "ValueError",
        "UnicodeDecodeError" | "UnicodeEncodeError" | "UnicodeTranslateError" => "UnicodeError",
        _ => "Exception",
    })
}

impl std::fmt::Display for PyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for PyError {}

impl From<pycompat::YamlError> for PyError {
    fn from(e: pycompat::YamlError) -> PyError {
        PyError::new(e.python_type(), e.message)
    }
}

pub type Result<T> = std::result::Result<T, PyError>;

#[cfg(test)]
mod version {
    #[test]
    fn the_same_as_the_python() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../pytts/__init__.py");
        let text = std::fs::read_to_string(path).unwrap_or_default();
        assert!(
            text.contains(&format!("__version__ = \"{}\"", super::VERSION)),
            "pytts/__init__.py's __version__ isn't {}",
            super::VERSION
        );
    }
}
