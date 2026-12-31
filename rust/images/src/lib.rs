//! fusion-images: Fusion's pictures, the first pass of plan unit P10 (research/fusion-plan-2026-12-02.md §12, §13;
//! research/anytopdf-to-fusion-2026-12-03.md). Plain functions over pictures and facts, with no flow engine in
//! sight: fusion-steps wraps each in a node.
//!
//! - [`decode`]: any picture as frames: what the `image` crate reads (EXIF orientation applied), every page of a
//!   TIFF and frame of a GIF, a camera RAW's embedded preview ([`raw`]), HEIC/HEIF by ImageIO on macOS
//!   (`imageio`) and by [`heif`] elsewhere, AVIF through FFmpeg.
//! - [`clip`]: what a picture shows as CLIP reads it: a vector for search by words, and zero-shot tags.
//! - [`second`]: a second look at a picture by another model (SigLIP 2), where CLIP alone is too often wrong.
//! - [`colors`]: dominant colours named in Oklab, so "red" finds red pictures.
//! - [`phash`]: a 64-bit difference hash for near-duplicates.
//! - [`codes`]: barcodes and QR codes (rxing), with their boxes.
//! - [`flatten`]: a photographed page found, its perspective fixed and its lines straightened.
//! - [`objects`]: everyday objects (YOLOX) and what a person names (OWLv2), with boxes, through [`infer`].
//! - [`moderate`]: how likely a picture shows nudity, violence or weapons (a ViT and CLIP), to flag or filter it.
//! - [`faces`]: faces (YuNet through [`infer`]), their landmarks, aligned crops, pose and shot quality; no traits.
//! - [`pose`]: body pose, 17 points per person (ViTPose); [`gaze`]: where each face looks and who looks at whom
//!   (MobileGaze); [`masks`]: cut-outs of things (Segment Anything, SlimSAM). ADR-088; no traits.
//! - [`mediapipe`]: Google's MediaPipe models (ADR-135): hands and gestures, face meshes, 3D bodies, people cut out,
//!   a cut-out followed through a video, picture classes; no traits.
//! - [`sidecar`]: what other apps wrote about a picture: XMP inside it or beside it, Google Takeout's JSON.
//! - [`exif`]: a picture's EXIF as facts (camera, lens, exposure, time taken, GPS).
//! - [`place`]: a GPS fix named offline ("City, Region, Country") from GeoNames' cities1000, embedded; place names
//!   in text.
//!
//! Much of it is ported from anytopdf-rs (the owner's, Apache-2.0): `colors.rs`, `scan.rs`, `location/`,
//! `importers/camera_raw.rs` and `image_file.rs`, the dHash in `importers/video.rs`.

#![deny(unsafe_code)]
#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::todo,
        clippy::unimplemented
    )
)]

pub mod clip;
pub mod codes;
pub mod colors;
pub mod decode;
pub mod describe;
pub mod enhance;
pub mod exif;
pub mod faces;
#[cfg(any(test, feature = "fixtures"))]
pub mod fixtures;
pub mod flatten;
pub mod florence;
pub mod gaze;
pub mod heif;
pub mod icons;
#[cfg(target_os = "macos")]
#[expect(
    unsafe_code,
    reason = "ImageIO and CoreGraphics are C APIs; each call says why it is sound"
)]
pub mod imageio;
pub mod infer;
pub mod masks;
pub mod mediapipe;
pub mod moderate;
pub mod objects;
pub mod phash;
pub mod place;
pub mod pose;
pub mod raw;
pub mod second;
pub mod sidecar;

use std::fmt;

/// The `image` crate these functions take and give pictures in.
pub use image;

/// What went wrong, in words a person can act on, and whether trying again could help.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    pub kind: ErrorKind,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    /// The file can't be read as a picture (damaged, or not a picture at all): trying again won't help.
    Unreadable,
    /// A kind of picture this build can't open without something it lacks (FFmpeg for HEIC).
    Needs,
    /// Reading the file failed (gone, no permission): it may work later.
    Io,
}

impl Error {
    pub fn unreadable(message: impl Into<String>) -> Error {
        Error {
            kind: ErrorKind::Unreadable,
            message: message.into(),
        }
    }

    pub fn needs(message: impl Into<String>) -> Error {
        Error {
            kind: ErrorKind::Needs,
            message: message.into(),
        }
    }

    pub fn io(message: impl Into<String>) -> Error {
        Error {
            kind: ErrorKind::Io,
            message: message.into(),
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Error {}

pub type Result<T> = std::result::Result<T, Error>;
