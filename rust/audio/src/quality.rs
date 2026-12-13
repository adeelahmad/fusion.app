//! audio.py's `quality()`: what's wrong with this recording? Level, clipping, clicks, noise and SNR,
//! bandwidth, mains hum; stored for every file and read by `enhance: auto`. Measured in 10 s blocks as
//! the original reads them, with numpy's arithmetic (crate::numpy) so the rounded figures come out the
//! same; the FFT is realfft's (numpy's is pocketfft: the power spectrum agrees to float rounding).

use std::path::Path;

use fusion_config::{PyError, Result};
use fusion_reads::py::s;
use pycompat::{Dict, Py};

use crate::numpy::{self, py_max, py_round, py_round_to};
use crate::sound::SoundFile;

/// An impulse's 2nd difference vs its local (20 ms) RMS; clean speech: ~2 false/min.
pub const CLICK_RATIO: f64 = 12.0;

/// `int(x)` of a float.
fn trunc(x: f64) -> i64 {
    x.trunc() as i64
}

/// `_clicks(x, sr)`: impulsive clicks: 2nd-difference samples far above their local RMS (so loud
/// fricatives and high tones don't count), away from clipped peaks, at most 2 ms long; one per burst.
pub fn clicks(x: &[f64], sr: u32) -> i64 {
    if x.len() < 8 {
        return 0;
    }
    let m = x.len() - 2;
    let d2: Vec<f64> = (0..m)
        .map(|i| ((x[i + 2] - 2.0 * x[i + 1]) + x[i]).abs())
        .collect();
    let half = trunc(0.01 * f64::from(sr)).max(4);
    let mut c = Vec::with_capacity(m + 1);
    c.push(0.0);
    let mut acc = 0.0;
    for v in &d2 {
        acc += v * v;
        c.push(acc);
    }
    let mut idx: Vec<i64> = Vec::new();
    for i in 0..m {
        let lo = (i as i64 - half).clamp(0, m as i64) as usize;
        let hi = (i as i64 + half + 1).clamp(0, m as i64) as usize;
        let local = ((c[hi] - c[lo]) / (hi as i64 - lo as i64) as f64).sqrt();
        if d2[i] > CLICK_RATIO * local && d2[i] > 0.02 && x[i + 1].abs() < 0.98 {
            idx.push(i as i64);
        }
    }
    let (Some(&first), Some(&last)) = (idx.first(), idx.last()) else {
        return 0;
    };
    let gap = trunc(0.001 * f64::from(sr)).max(1);
    let mut starts = vec![first];
    let mut ends = Vec::new();
    for w in idx.windows(2) {
        if w[1] - w[0] > gap {
            ends.push(w[0]);
            starts.push(w[1]);
        }
    }
    ends.push(last);
    let longest = 0.002 * f64::from(sr);
    starts
        .iter()
        .zip(&ends)
        .filter(|(a, b)| (**b - **a) as f64 <= longest)
        .count() as i64
}

/// `a[start:stop]`'s range, with Python's negative indices and clamping.
fn py_slice(len: usize, start: i64, stop: i64) -> std::ops::Range<usize> {
    let n = len as i64;
    let norm = |i: i64| if i < 0 { (i + n).max(0) } else { i.min(n) };
    let (a, b) = (norm(start), norm(stop));
    a as usize..b.max(a) as usize
}

/// One 10 s block made mono as `block.mean(axis=1).astype(np.float64)` makes it: channels summed in
/// float32, divided in float64 and kept as float32.
fn mono(interleaved: &[f32], channels: usize) -> Vec<f64> {
    if channels == 1 {
        return interleaved.iter().map(|&v| f64::from(v)).collect();
    }
    interleaved
        .chunks_exact(channels)
        .map(|frame| {
            let mut acc = 0.0f32;
            for &v in frame {
                acc += v;
            }
            f64::from((f64::from(acc) / channels as f64) as f32)
        })
        .collect()
}

/// `quality(wav)`: chunked measurements of a WAV (made mono): level, clipping, clicks, noise and SNR,
/// bandwidth, mains hum; `{"empty": True}` for one without samples.
pub fn quality(wav: &Path) -> Result<Dict> {
    measure(wav, true)
}

/// `quality(wav)` with the figures as measured, before `round(x, n)` (for the parity tool, which
/// compares them with the original's own unrounded ones).
#[doc(hidden)]
pub fn quality_unrounded(wav: &Path) -> Result<Dict> {
    measure(wav, false)
}

fn measure(wav: &Path, rounded: bool) -> Result<Dict> {
    let py_round_to = |x: f64, n: usize| if rounded { py_round_to(x, n) } else { x };
    let mut f = SoundFile::open(wav)?;
    let sr = f.info.samplerate;
    let channels = usize::from(f.info.channels);
    let frame = trunc(0.05 * f64::from(sr)).max(1) as usize;
    const NFFT: usize = 8192;
    let win = numpy::hanning(NFFT);
    let mut psd = vec![0.0f64; NFFT / 2 + 1];
    let (mut nseg, mut clipped, mut clicks_n, mut total) = (0i64, 0i64, 0i64, 0i64);
    let (mut peak, mut sumsq, mut dc) = (0.0f64, 0.0f64, 0.0f64);
    let mut rms: Vec<f64> = Vec::new();
    let fft = realfft::RealFftPlanner::<f64>::new().plan_fft_forward(NFFT);
    let mut seg = fft.make_input_vec();
    let mut spectrum = fft.make_output_vec();
    let blocksize = i64::from(sr) * 10;
    let mut left = f.info.frames as i64;
    while left > 0 {
        let toread = blocksize.min(left);
        let x = mono(&f.read_f32(toread)?, channels);
        left -= toread;
        let n = x.len();
        if n == 0 {
            continue;
        }
        total += n as i64;
        let a: Vec<f64> = x.iter().map(|v| v.abs()).collect();
        if let Some(m) = numpy::max(&a) {
            peak = py_max(peak, m);
        }
        let squares: Vec<f64> = x.iter().map(|v| v * v).collect();
        sumsq += numpy::sum(&squares);
        dc += numpy::sum(&x);
        let mut run = 0i64;
        for v in &a {
            if *v >= 0.999 {
                run += 1;
            } else {
                if run >= 3 {
                    clipped += run;
                }
                run = 0;
            }
        }
        if run >= 3 {
            clipped += run;
        }
        let m = n / frame;
        for row in squares[..m * frame].chunks_exact(frame) {
            rms.push((numpy::mean(row) + 1e-12).sqrt());
        }
        let mut i = 0;
        while i + NFFT <= n {
            for (k, slot) in seg.iter_mut().enumerate() {
                *slot = x[i + k] * win[k];
            }
            fft.process(&mut seg, &mut spectrum)
                .map_err(|e| PyError::new("RuntimeError", format!("the FFT failed: {e}")))?;
            for (p, z) in psd.iter_mut().zip(&spectrum) {
                let mag = z.re.hypot(z.im);
                *p += mag * mag;
            }
            nseg += 1;
            i += NFFT;
        }
        clicks_n += clicks(&x, sr);
    }
    let mut out = Dict::new();
    if total == 0 {
        out.insert(s("empty"), Py::Bool(true));
        return Ok(out);
    }
    let seconds = total as f64 / f64::from(sr);
    let mut put = |k: &str, v: Py| out.insert(s(k), v);
    put("seconds", Py::Float(py_round_to(seconds, 2)));
    put("sample_rate", Py::Int(sr.into()));
    put(
        "peak_dbfs",
        Py::Float(py_round_to(20.0 * py_max(peak, 1e-9).log10(), 1)),
    );
    put(
        "rms_dbfs",
        Py::Float(py_round_to(
            10.0 * py_max(sumsq / total as f64, 1e-18).log10(),
            1,
        )),
    );
    put("dc_offset", Py::Float(py_round_to(dc / total as f64, 5)));
    put(
        "clipped_ratio",
        Py::Float(py_round_to(clipped as f64 / total as f64, 6)),
    );
    put(
        "clicks_per_min",
        Py::Float(py_round_to(clicks_n as f64 / (seconds / 60.0), 1)),
    );
    if !rms.is_empty() {
        let db: Vec<f64> = rms.iter().map(|v| 20.0 * v.log10()).collect();
        let (floor, loud) = (numpy::percentile(&db, 10.0), numpy::percentile(&db, 95.0));
        put("noise_floor_dbfs", Py::Float(py_round_to(floor, 1)));
        put("speech_dbfs", Py::Float(py_round_to(loud, 1)));
        put("snr_db", Py::Float(py_round_to(loud - floor, 1)));
    }
    if nseg > 0 {
        let freqs = numpy::rfftfreq(NFFT, 1.0 / f64::from(sr));
        let mut cum = Vec::with_capacity(psd.len() - 1);
        let mut acc = 0.0;
        for v in &psd[1..] {
            acc += v;
            cum.push(acc);
        }
        if let Some(&top) = cum.last()
            && top > 0.0
        {
            let at = numpy::searchsorted(&cum, 0.99 * top);
            let hz = freqs[1..].get(at).ok_or_else(|| {
                PyError::new(
                    "IndexError",
                    format!(
                        "index {at} is out of bounds for axis 0 with size {}",
                        cum.len()
                    ),
                )
            })?;
            put("bandwidth_hz", Py::Int(trunc(*hz).into()));
        }
        let pdb: Vec<f64> = psd
            .iter()
            .map(|p| 10.0 * (p / nseg as f64 + 1e-20).log10())
            .collect();
        let mut best = (0.0f64, None::<f64>);
        for f0 in [50.0f64, 60.0] {
            let mut proms = Vec::new();
            for k in 1..5i64 {
                let kf = k as f64 * f0;
                let c = py_round(kf * NFFT as f64 / f64::from(sr))?;
                let lo = trunc((kf - 25.0) * NFFT as f64 / f64::from(sr));
                let hi = trunc((kf + 25.0) * NFFT as f64 / f64::from(sr)) + 1;
                let mut near: Vec<f64> = pdb[py_slice(pdb.len(), lo.max(1), c - 2)].to_vec();
                near.extend_from_slice(&pdb[py_slice(pdb.len(), c + 3, hi)]);
                if !near.is_empty() {
                    let top = numpy::max(&pdb[py_slice(pdb.len(), c - 1, c + 2)]).ok_or_else(|| {
                        PyError::new("ValueError", "zero-size array to reduction operation maximum which has no identity")
                    })?;
                    proms.push(top - numpy::median(&near));
                }
            }
            if !proms.is_empty() && numpy::mean(&proms) > best.0 {
                best = (numpy::mean(&proms), Some(f0));
            }
        }
        put("hum_db", Py::Float(py_round_to(best.0, 1)));
        put("hum_hz", best.1.map_or(Py::None, Py::Float));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_click_is_counted_once() {
        let mut x: Vec<f64> = (0..4000).map(|i| 0.01 * (i as f64 * 0.05).sin()).collect();
        x[2000] = 0.5;
        assert_eq!(clicks(&x, 16000), 1);
        assert_eq!(clicks(&x[..5], 16000), 0);
    }

    #[test]
    fn slices_are_pythons() {
        assert_eq!(py_slice(10, -1, 3), 9..9);
        assert_eq!(py_slice(10, 2, -1), 2..9);
        assert_eq!(py_slice(10, 8, 20), 8..10);
    }
}
