//! fusion-vision: Fusion's pictures (plan P10, P11; ADR-046, ADR-229). Reading the text on an image or a keyframe with
//! PaddleOCR's small models on [rten](https://github.com/robertknight/rten) (pure Rust) and
//! [ocrs](https://github.com/robertknight/ocrs)'s layout analysis, so nothing is installed: the models (31 MB, ONNX)
//! are downloaded on first use into `<home>/models/ocr/`, pinned by size and SHA-256.
//!
//! - [`models`]: the pinned files and their download;
//! - [`ocr`]: the engine (loaded once a process) and [`ocr::Ocr::read_file`], the lines of text on a picture with their
//!   boxes, in reading order;
//! - [`apple`]: macOS's own text recognition, a second reader to choose on a Mac.

pub mod apple;
pub mod models;
pub mod ocr;
pub mod scripts;
mod signs;

use std::fmt;

/// What went wrong, in words for the user.
#[derive(Debug, Clone, PartialEq)]
pub struct VisionError(pub String);

impl fmt::Display for VisionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for VisionError {}

pub type Result<T> = std::result::Result<T, VisionError>;
