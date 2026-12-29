//! The way out of iCloud Photos (ADR-151). Three ways in, one way out:
//!
//! - [`export`]: what Apple sends when a person asks for a copy of their data (privacy.apple.com): zip files with the
//!   originals, and CSV files with their dates, favourites and albums. Any computer can read it.
//! - [`takeout`]: Google's own download of Google Photos, read the same way (ADR-195).
//! - [`library`]: the Photos app's library on a Mac, through Apple's PhotoKit in a process of its own, which also
//!   fetches the originals that are only in iCloud. The person presses Allow first.
//! - [`bring`]: both come out as plain files in year and month folders, an `.xmp` beside a picture for what its own
//!   file doesn't say, and `What came over.jsonl`: every file with its SHA-256, which is what lets it stop, go on and
//!   prove at the end that nothing is missing.
//!
//! It only ever reads: there is no call here that changes or deletes anything at Apple or Google.

pub mod bring;
pub mod export;
pub mod library;
#[cfg(target_vendor = "apple")]
mod photokit;
pub mod takeout;
pub mod when;
pub mod xmp;

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// One picture or video of the library, with every file that belongs to it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Thing {
    /// What it's called in the list, the same each time it's looked at.
    pub key: String,
    /// When it was taken, seconds since 1970, as Apple has it.
    pub taken: Option<i64>,
    pub favourite: bool,
    pub hidden: bool,
    /// In Recently Deleted.
    pub deleted: bool,
    /// Neither a picture nor a video.
    pub other: bool,
    pub albums: Vec<String>,
    pub gps: Option<(f64, f64)>,
    /// Kept out of the main page of photos (Google's Archive).
    pub archived: bool,
    /// What the person wrote about it.
    pub description: String,
    /// Who's in it, as the person named them.
    pub people: Vec<String>,
    pub parts: Vec<Part>,
    /// Apple's rows that may be about it, when several files share its name: its checksum says which.
    #[serde(skip)]
    pub rows: Vec<export::Row>,
}

/// One file of a [`Thing`].
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Part {
    pub role: Role,
    pub name: String,
    /// Bytes, when known before it's fetched.
    pub size: Option<u64>,
    pub from: From,
    /// A video that has a picture's name but doesn't say it's that picture's: looked into once it's here.
    pub unsure: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    /// The picture or video as the person sees it.
    #[default]
    Main,
    /// The moving part of a Live Photo.
    Live,
    /// What an edited picture was before.
    Before,
    /// The RAW beside a JPEG or HEIC.
    Raw,
}

/// Where a file is.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum From {
    #[default]
    Nowhere,
    File(PathBuf),
    /// The nth zip and the nth file in it.
    Zip(usize, usize),
    /// A Photos asset's id and which of its files.
    Photos(String, usize),
}

/// What fetches a file: written whole to `to`, or an error. `going` is asked now and then; false: stop.
pub trait Fetch {
    fn fetch(
        &mut self,
        part: &Part,
        to: &Path,
        going: &mut dyn FnMut(u64) -> bool,
    ) -> Result<(), Trouble>;
}

/// Why something didn't work.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Trouble {
    /// The person stopped it: the next run goes on from here.
    Stopped,
    /// Nothing more can come (no room, the folder is gone, no permission).
    End(String),
    /// This one file didn't come; the others still can.
    This(String),
}

impl std::fmt::Display for Trouble {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Trouble::Stopped => f.write_str("Stopped."),
            Trouble::End(e) | Trouble::This(e) => f.write_str(e),
        }
    }
}

impl std::error::Error for Trouble {}

const PICTURES: [&str; 22] = [
    "jpg", "jpeg", "jpe", "png", "gif", "heic", "heif", "hif", "avif", "webp", "tif", "tiff",
    "bmp", "dng", "cr2", "cr3", "nef", "arw", "raf", "orf", "rw2", "psd",
];
const VIDEOS: [&str; 11] = [
    "mov", "mp4", "m4v", "avi", "3gp", "3g2", "mpg", "mpeg", "mkv", "mts", "webm",
];

/// A name's ending, lower case ("" when it has none), and what's before it.
pub fn split(name: &str) -> (&str, String) {
    match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s, e.to_lowercase()),
        _ => (name, String::new()),
    }
}

pub fn is_picture(name: &str) -> bool {
    PICTURES.contains(&split(name).1.as_str())
}

pub fn is_video(name: &str) -> bool {
    VIDEOS.contains(&split(name).1.as_str())
}

/// A name that's safe as a file's on every system: the last part only, no control characters, nothing Windows
/// refuses, not hidden, not too long.
pub fn safe_name(name: &str) -> String {
    let last = name.rsplit(['/', '\\']).next().unwrap_or_default();
    let clean: String = last
        .chars()
        .map(|c| {
            if c.is_control() || "<>:\"|?*".contains(c) {
                ' '
            } else {
                c
            }
        })
        .collect();
    let clean = clean
        .trim()
        .trim_start_matches('.')
        .trim_end_matches(['.', ' ']);
    let (stem, ext) = match clean.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() && e.len() <= 12 => (s, format!(".{e}")),
        _ => (clean, String::new()),
    };
    let mut short = String::new();
    for c in stem.chars() {
        if short.len() + c.len_utf8() + ext.len() > 200 {
            break;
        }
        short.push(c);
    }
    let short = short.trim();
    let device = short.to_uppercase();
    if short.is_empty() {
        format!("Untitled{ext}")
    } else if ["CON", "PRN", "AUX", "NUL"].contains(&device.as_str()) {
        format!("{short}_{ext}")
    } else {
        format!("{short}{ext}")
    }
}

#[cfg(test)]
mod tests;
