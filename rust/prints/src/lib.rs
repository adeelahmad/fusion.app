//! pytts's audio prints (pytts/prints.py) in Rust: what recordings sound like, to find part of one in
//! another (a clip of it, several joined, the same talk in a longer recording), built for very large
//! archives.
//!
//! Prints are landmarks, the way Shazam finds songs (Wang 2003): the strongest points of a
//! recording's spectrogram, taken in threes and hashed to 32 bits ([`landmarks`]). Only one hash in
//! 16 is kept, by its value, so both sides keep the same ones. The index ([`Prints`]) is a
//! log-structured merge of immutable runs: entries go to an append-only log, every million become a
//! run (hashes sorted, beside them who and when, and a Bloom filter), and runs of a size are merged in
//! fours. [`find`] votes for (recording, offset) and turns the votes into stretches of the same sound.
//!
//! Everything on disk is the original's, byte for byte, so either app reads what the other wrote:
//! `<catalogue>.prints/` beside the catalogue holds index.db (which recordings, which runs), log.bin
//! and runs/<name>/ (keys.u32, posts.u64, bloom.u64: raw little-endian arrays), and the write and
//! merge locks (flock) both apps take.
//!
//! The hashes are numpy's, computed in float32 as prints.py computes them: numpy's complex
//! absolute value (its SIMD loop, with a fused multiply-add) and float32 log10 as numpy has it on the
//! machine (Intel SVML's on x86-64 Linux with AVX-512, libm's elsewhere). The FFT is realfft's in
//! float64, rounded to float32, where numpy runs pocketfft in float32: the spectrum differs in the
//! last bits, which the peaks don't see (rust/tools/prints_parity.py).

#![forbid(unsafe_code)]

mod bloom;
mod find;
mod index;
pub mod landmarks;

use std::path::PathBuf;

use fusion_config::{Env, PyError, Result};
use pycompat::{Dict, Py};

pub use bloom::{bloom_add, bloom_build, bloom_maybe, bloom_words};
pub use find::{Found, find};
pub use index::Prints;
pub use landmarks::{Source, compute, mono, peaks, triples};

pub const SR: u32 = 16000;
/// 64 ms.
pub const N_FFT: usize = 1024;
/// 8 ms: a hash's time unit.
pub const HOP: usize = 128;
pub const FPS: f64 = SR as f64 / HOP as f64;
/// Speech: where its peaks are.
pub const FMIN: usize = 250;
pub const FMAX: usize = 4000;
/// A peak is the highest within 16 frames (128 ms) and 8 bins (125 Hz) around it...
pub const KT: usize = 16;
pub const KF: usize = 8;
/// ... and this many dB above its moment's median...
pub const PROMINENCE: f32 = 6.0;
/// ... and not quieter than this.
pub const FLOOR_DB: f32 = -75.0;
/// A peak pairs with the next FAN peaks near it: FAN - 1 triples.
pub const FAN: usize = 5;
/// Frames between a peak and the ones it's taken with (16 ms - 768 ms).
pub const DT_MIN: i64 = 2;
pub const DT_MAX: i64 = 96;
/// Bins (~970 Hz).
pub const DF_MAX: i64 = 62;
/// Peaks looked ahead for those.
pub const NEIGHBOURS: usize = 32;
/// One hash in KEEP is kept (by its value).
pub const KEEP: u64 = 16;
/// Hits at one offset before it's a match...
pub const MIN_VOTES: i64 = 5;
/// ... and at least this many a second across the stretch.
pub const MIN_DENSITY: f64 = 0.15;
/// Seconds without a hit that end a stretch.
pub const GAP: f64 = 8.0;
/// Shorter stretches aren't worth taking.
pub const MIN_SECONDS: f64 = 6.0;
/// Log entries that make a run.
pub const FLUSH_AT: u64 = 1_000_000;
/// Runs of a level merged together.
pub const MERGE: usize = 4;
/// Entries a run grows to (merges stop there).
pub const MAX_RUN: i64 = 64_000_000;
/// Entries a merge holds in memory at once (here: how often a merge looks whether it's to stop).
pub const CHUNK: u64 = 4_000_000;
/// Forgotten share of the index that has every run rewritten...
pub const VACUUM: f64 = 0.25;
/// ... once it holds this many entries.
pub const VACUUM_MIN: i64 = 100_000;
/// Bloom filter bits per entry.
pub const BLOOM_BITS: u64 = 10;
pub const LAYOUT: &str = "landmarks-2";

/// `path_for(db)`: `<catalogue>.prints` beside the catalogue (`~` expanded).
pub fn path_for(db: &str) -> Result<PathBuf> {
    let p = fusion_config::path::PurePath::new(db).expanduser(&Env::process())?;
    let stem = p.stem().to_string();
    Ok(PathBuf::from(
        p.with_name(&format!("{stem}.prints"))?.to_string(),
    ))
}

/// A recording's print (compute's `made`): its kept hashes and their anchor frames, and its length.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Print {
    pub h: Vec<u32>,
    pub t: Vec<u32>,
    pub seconds: f64,
}

fn le_bytes(v: &[u32]) -> Vec<u8> {
    v.iter().flat_map(|x| x.to_le_bytes()).collect()
}

/// `np.frombuffer(b, "<u4")`: ValueError when the bytes aren't whole numbers.
fn from_le(b: &[u8]) -> Result<Vec<u32>> {
    if !b.len().is_multiple_of(4) {
        return Err(PyError::new(
            "ValueError",
            "buffer size must be a multiple of element size",
        ));
    }
    Ok(b.chunks_exact(4)
        .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
        .collect())
}

impl Print {
    /// `{"h": bytes, "t": bytes, "seconds": float, "layout": LAYOUT}`, as compute() returns it.
    pub fn to_py(&self) -> Py {
        let mut d = Dict::new();
        d.insert(Py::Str("h".into()), Py::Bytes(le_bytes(&self.h)));
        d.insert(Py::Str("t".into()), Py::Bytes(le_bytes(&self.t)));
        d.insert(Py::Str("seconds".into()), Py::Float(self.seconds));
        d.insert(Py::Str("layout".into()), Py::Str(LAYOUT.into()));
        Py::Dict(d)
    }

    /// `unpack(made)` with its `seconds` (`float(made.get("seconds") or 0)`).
    pub fn from_py(made: &Py) -> Result<Print> {
        let Py::Dict(d) = made else {
            return Err(PyError::new("TypeError", "a print is a dict"));
        };
        let bytes = |k: &str| match d.get_str(k) {
            Some(Py::Bytes(b)) => from_le(b),
            _ => Err(PyError::new("KeyError", format!("'{k}'"))),
        };
        let seconds = match d.get_str("seconds") {
            Some(Py::Float(x)) => *x,
            Some(Py::Int(n)) => n.to_string().parse().unwrap_or(0.0),
            _ => 0.0,
        };
        Ok(Print {
            h: bytes("h")?,
            t: bytes("t")?,
            seconds,
        })
    }
}

/// `type(e).__name__`: an error's class without its module (`sqlite3.OperationalError` is
/// `OperationalError`).
pub fn class_name(e: &PyError) -> &str {
    e.kind.rsplit('.').next().unwrap_or(e.kind)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_index_sits_beside_the_catalogue() {
        assert_eq!(
            path_for("/data/catalog.db").unwrap(),
            PathBuf::from("/data/catalog.prints")
        );
        assert_eq!(
            path_for("/data/pv").unwrap(),
            PathBuf::from("/data/pv.prints")
        );
        assert_eq!(path_for("/").unwrap_err().kind, "ValueError");
    }

    #[test]
    fn a_print_goes_through_python_values() {
        let p = Print {
            h: vec![1, 0xdead_beef],
            t: vec![7, 9],
            seconds: 1.5,
        };
        let back = Print::from_py(&p.to_py()).unwrap();
        assert_eq!(back, p);
        let Py::Dict(d) = p.to_py() else { panic!() };
        assert_eq!(
            d.get_str("h"),
            Some(&Py::Bytes(vec![1, 0, 0, 0, 0xef, 0xbe, 0xad, 0xde]))
        );
        assert_eq!(d.get_str("layout"), Some(&Py::Str(LAYOUT.into())));
    }

    #[test]
    fn error_classes_lose_their_module() {
        assert_eq!(
            class_name(&PyError::new("sqlite3.OperationalError", "x")),
            "OperationalError"
        );
        assert_eq!(class_name(&PyError::new("ValueError", "x")), "ValueError");
    }
}
