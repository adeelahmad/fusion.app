//! audio.py's sample-exact copies: the kept spans of a prepared recording back to back, and the speech
//! pieces whisper hears, written as libsndfile writes 16-bit WAVs.

use std::path::Path;

use fusion_config::Result;

use crate::numpy::py_round;
use crate::sound::{SoundFile, write_pcm16};

/// `a[start:stop]`'s range in frames, Python's negative indices and clamping.
fn py_slice(len: i64, start: i64, stop: i64) -> (usize, usize) {
    let norm = |i: i64| if i < 0 { (i + len).max(0) } else { i.min(len) };
    let (a, b) = (norm(start), norm(stop));
    (a as usize, b.max(a) as usize)
}

/// `cut_spans(src_wav, spans, out_wav)`: an exact sample copy of the kept spans (seconds), back to
/// back, as 16-bit PCM; the sample ranges kept.
pub fn cut_spans(src_wav: &Path, spans: &[(f64, f64)], out_wav: &Path) -> Result<Vec<(i64, i64)>> {
    let mut f = SoundFile::open(src_wav)?;
    let (sr, channels) = (f.info.samplerate, f.info.channels);
    let audio = f.read_i16(-1)?;
    let ch = usize::from(channels);
    let n = (audio.len() / ch) as i64;
    let mut ranges = Vec::new();
    for &(a, b) in spans {
        let a = py_round(a * f64::from(sr))?.min(n);
        let b = py_round(b * f64::from(sr))?.min(n);
        ranges.push((a, b));
    }
    ranges.retain(|(a, b)| b > a);
    let mut out = Vec::new();
    for &(a, b) in &ranges {
        let (s, e) = py_slice(n, a, b);
        out.extend_from_slice(&audio[s * ch..e * ch]);
    }
    write_pcm16(out_wav, sr, channels, &out)?;
    Ok(ranges)
}

/// `write_pieces(in_wav, out_wav, pieces)`: sample ranges of in_wav back to back into out_wav (mono
/// 16-bit; more channels averaged as numpy does, truncated towards zero); the seconds written.
pub fn write_pieces(in_wav: &Path, out_wav: &Path, pieces: &[(i64, i64)]) -> Result<f64> {
    let mut src = SoundFile::open(in_wav)?;
    let sr = src.info.samplerate;
    let ch = usize::from(src.info.channels);
    let mut out: Vec<i16> = Vec::new();
    for &(a, b) in pieces {
        if a < 0 {
            return Err(fusion_config::PyError::new(
                "LibsndfileError",
                "Internal psf_fseek() failed.",
            ));
        }
        src.seek(a as u64)?;
        let block = src.read_i16(b - a)?;
        if ch > 1 {
            for frame in block.chunks_exact(ch) {
                let mut sum = 0.0f64;
                for &v in frame {
                    sum += f64::from(v);
                }
                out.push((sum / ch as f64) as i16);
            }
        } else {
            out.extend_from_slice(&block);
        }
    }
    write_pcm16(out_wav, sr, 1, &out)?;
    Ok(out.len() as f64 / f64::from(sr))
}

/// `frames(path)`: `sf.info(path).frames`.
pub fn frames(path: &Path) -> Result<u64> {
    Ok(crate::sound::info(path)?.frames)
}

/// `duration(path)`: `sf.info(path).duration`, frames over the rate.
pub fn duration(path: &Path) -> Result<f64> {
    Ok(crate::sound::info(path)?.duration())
}
