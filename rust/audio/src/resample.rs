//! audio.py's `resample` and `fit_length`: high-quality, zero-delay sample-rate conversion as
//! `soxr.resample(x, sr_from, sr_to, quality="HQ")` does it, through libsoxr itself (media-soxr: libsoxr
//! 0.1.3 built from source with CMake, as python-soxr builds it).
//!
//! python-soxr feeds the input in pieces and then flushes; libsoxr's flush appends zeros until the output
//! reaches `round(len * out / in)` (`(int64)(n / io_ratio + .5)`). media-soxr's safe API can't express a
//! flush (its `process(None, ..)` is refused as having no channels), so the zeros are fed as input and the
//! output cut at that length: the same samples (libsoxr works in fixed blocks of its own, whatever the
//! pieces it's given).

use fusion_config::{PyError, Result};
use media_soxr::{
    Packed, PackedBuffer, PackedBufferMut, QualityFlags, QualityRecipe, QualitySpec, Soxr,
};

fn soxr_error(e: &media_soxr::Error) -> PyError {
    PyError::new("RuntimeError", e.as_str().to_string())
}

/// `resample(x, sr_from, sr_to)`: libsoxr's HQ (20-bit) recipe, zero delay, mono float32.
pub fn resample(x: &[f32], sr_from: u32, sr_to: u32) -> Result<Vec<f32>> {
    if sr_from == sr_to {
        return Ok(x.to_vec());
    }
    if sr_from == 0 || sr_to == 0 {
        return Err(PyError::new("ValueError", "Sample rate should be over 0"));
    }
    let (fin, fout) = (f64::from(sr_from), f64::from(sr_to));
    let total = (x.len() as f64 / (fin / fout) + 0.5) as usize;
    let quality =
        QualitySpec::new(QualityRecipe::High, QualityFlags::empty()).map_err(|e| soxr_error(&e))?;
    let soxr = Soxr::<Packed<f32>, Packed<f32>>::new(fin, fout, 1, Some(&quality), None)
        .map_err(|e| soxr_error(&e))?;
    // python-soxr's pieces: max(1000, 48000 * in / out) frames
    let piece = (48000.0 * fin / fout).max(1000.0) as usize;
    let mut out: Vec<f32> = Vec::with_capacity(total + piece);
    let mut buf = vec![0f32; (piece as f64 * fout / fin) as usize + 4096];
    let mut feed = |input: &[f32], out: &mut Vec<f32>| -> Result<()> {
        let inbuf = PackedBuffer::new(input, 1, input.len() as u32).map_err(|e| soxr_error(&e))?;
        let len = buf.len() as u32;
        let outbuf = PackedBufferMut::new(&mut buf, 1, len).map_err(|e| soxr_error(&e))?;
        let (_, done) = soxr
            .process(Some(inbuf), outbuf)
            .map_err(|e| soxr_error(&e))?;
        out.extend_from_slice(&buf[..done]);
        Ok(())
    };
    for chunk in x.chunks(piece) {
        feed(chunk, &mut out)?;
    }
    // the flush: zeros until the output is long enough (each call also drains what's waiting)
    let zeros = vec![0f32; 1024];
    let mut rounds = 0usize;
    while out.len() < total {
        feed(&zeros, &mut out)?;
        rounds += 1;
        if rounds > 1_000_000 {
            return Err(PyError::new("RuntimeError", "libsoxr gave no more output"));
        }
    }
    out.truncate(total);
    Ok(out)
}

/// `fit_length(x, n)`: padded with zeros or cut to exactly n samples (model outputs can be a frame short
/// or long).
pub fn fit_length<T: Copy + Default>(x: &[T], n: usize) -> Vec<T> {
    let mut v: Vec<T> = x[..x.len().min(n)].to_vec();
    v.resize(n, T::default());
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lengths_are_libsoxrs() {
        let x = vec![0.0f32; 1001];
        assert_eq!(resample(&x, 48000, 16000).map(|v| v.len()).ok(), Some(334));
        assert_eq!(
            resample(&x[..1], 48000, 16000).map(|v| v.len()).ok(),
            Some(0)
        );
        assert_eq!(
            resample(&x[..1000], 16000, 44100).map(|v| v.len()).ok(),
            Some(2756)
        );
        assert_eq!(fit_length(&[1, 2, 3], 5), vec![1, 2, 3, 0, 0]);
        assert_eq!(fit_length(&[1, 2, 3], 2), vec![1, 2]);
    }

    #[test]
    fn a_tone_keeps_its_level() {
        let x: Vec<f32> = (0..48000)
            .map(|i| (i as f32 * 2.0 * std::f32::consts::PI * 440.0 / 48000.0).sin() * 0.5)
            .collect();
        let y = resample(&x, 48000, 16000).unwrap_or_default();
        assert_eq!(y.len(), 16000);
        let peak = y[1000..15000].iter().fold(0.0f32, |m, v| m.max(v.abs()));
        assert!((peak - 0.5).abs() < 0.01, "peak {peak}");
    }
}
