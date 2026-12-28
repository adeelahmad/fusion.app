//! fusion-vision: Fusion's pictures (plan P10, P11; ADR-046). Reading the text on an image or a keyframe with
//! [ocrs](https://github.com/robertknight/ocrs) (MIT/Apache-2.0, pure Rust on the rten runtime), so nothing is
//! installed: its two models (text detection, line recognition; 12 MB together, ONNX) are downloaded on
//! first use into `<home>/models/ocrs/`, pinned by size and SHA-256.
//!
//! - [`models`]: the pinned files and their download;
//! - [`ocr`]: the engine (loaded once a process) and [`ocr::Ocr::read_file`], the lines of text on a picture with their
//!   boxes, in reading order;
//! - [`apple`]: macOS's own text recognition, a second reader to choose on a Mac.

pub mod apple;
pub mod models;
pub mod ocr;
pub mod scripts;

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
