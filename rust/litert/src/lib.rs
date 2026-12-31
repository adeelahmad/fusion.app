//! Google's LiteRT (TensorFlow Lite) models on the ONNX Runtime Fusion already carries (ADR-135).
//!
//! MediaPipe's models come as `.tflite` files, alone or packed in a bundle (`.task`, a stored zip; `.xpak`;
//! `.litertlm`). Rather than ship a second runtime, [`to_onnx`] rewrites one as an ONNX model in memory: the same
//! weights, each operator as the ONNX operators that compute the same numbers. [`bundle`] opens the bundles.
//!
//! A model that uses an operator this doesn't know is refused by name; nothing is guessed.

#![forbid(unsafe_code)]

pub mod bundle;
mod consts;
mod convert;
mod flat;
mod onnx;

pub use convert::{Signature, signatures, to_onnx};
pub use onnx::{Onnx, WEIGHTS};

/// Why a file can't be read or converted, in words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error(pub String);

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

pub type Result<T> = std::result::Result<T, Error>;
