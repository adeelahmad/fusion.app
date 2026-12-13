//! Printing (prints.py's peaks, triples and compute): the peaks of a recording's spectrogram, taken in
//! threes and hashed to 32 bits, computed in float32 the way numpy computes prints.py's arrays.
//!
//! What numpy does to a frame, step by step: the samples times the Hann window (float32), the real
//! FFT, `np.abs` (its SIMD loop: the larger part times sqrt(1 + (smaller/larger)^2), the square
//! fused), squared, scaled, plus 1e-12, log10 and times 10, all float32. Its float32 log10 is Intel
//! SVML's on x86-64 Linux with AVX-512 (numpy links SVML in there; up to 3 ULP from the true value)
//! and the C library's log10f elsewhere: [`svml_log10f`] is SVML's algorithm, taken on the machines
//! where numpy would take it. The FFT is realfft's in float64 rounded to float32 (numpy: pocketfft in
//! float32); the peaks are the same on the recordings tried (rust/tools/prints_parity.py).

use std::collections::VecDeque;
use std::sync::{Arc, OnceLock};

use fusion_config::{PyError, Result};
use realfft::num_complex::Complex;
use realfft::{RealFftPlanner, RealToComplex};

use crate::{
    DF_MAX, DT_MAX, DT_MIN, FAN, FLOOR_DB, FMAX, FMIN, HOP, KEEP, KF, KT, N_FFT, NEIGHBOURS,
    PROMINENCE, Print, SR,
};

/// The bins peaks are looked for in: `int(FMIN * N_FFT / SR)`, `int(FMAX * N_FFT / SR)`.
const B0: usize = FMIN * N_FFT / SR as usize;
const B1: usize = FMAX * N_FFT / SR as usize;
const BINS: usize = B1 - B0;

/// `np.hanning(N_FFT).astype(np.float32)`: `0.5 + 0.5*cos(pi*n/(M-1))` for n in `arange(1-M, M, 2)`.
fn window() -> &'static [f32] {
    static W: OnceLock<Vec<f32>> = OnceLock::new();
    W.get_or_init(|| {
        let m = N_FFT as i64;
        (0..m)
            .map(|i| {
                let n = (1 - m + 2 * i) as f64;
                (0.5 + 0.5 * (std::f64::consts::PI * n / (m - 1) as f64).cos()) as f32
            })
            .collect()
    })
}

/// `np.abs` of a complex64, as numpy's SIMD loop computes it (with FMA, as on AVX2, AVX-512 and NEON).
fn cabs(re: f32, im: f32) -> f32 {
    let (re, im) = (re.abs(), im.abs());
    if re.is_infinite() || im.is_infinite() {
        return f32::INFINITY;
    }
    if re.is_nan() || im.is_nan() {
        return f32::NAN;
    }
    let larger = re.max(im);
    let smaller = re.min(im);
    let ratio = if larger == 0.0 { 0.0 } else { smaller / larger };
    ratio.mul_add(ratio, 1.0).sqrt() * larger
}

// SVML's float32 log10 (numpy's SVML, svml_z0_log10_s_la.s): log10(x) = e*log10(2) + log10(m) for x =
// 2^e * m, m in [0.75, 1.5); log10(m) a polynomial in r = m - 1 on 16 intervals picked by m's first
// four fraction bits, evaluated with fused multiply-adds.
const C0: [u32; 16] = [
    3184111259, 3181837556, 3180047478, 3177957936, 3175655835, 3173780127, 3172237531, 3170958066,
    3196205737, 3194315592, 3192585145, 3191105685, 3189833727, 3188734475, 3187779868, 3186223182,
];
const C1: [u32; 16] = [
    1041488008, 1041279100, 1040946627, 1040547595, 1040048184, 1039171801, 1038306334, 1037468467,
    1034710670, 1037388369, 1039339328, 1040458589, 1040937011, 1041247376, 1041427373, 1041506296,
];
const C2: [u32; 16] = [
    3193854619, 3193841271, 3193799669, 3193724950, 3193617675, 3193480957, 3193318914, 3193135864,
    3194544764, 3194251079, 3194067571, 3193958490, 3193898352, 3193869008, 3193857579, 3193854984,
];
const C3: [u32; 16] = [
    1054759896, 1054759749, 1054758872, 1054756529, 1054752055, 1054744934, 1054734809, 1054721467,
    1054738669, 1054749415, 1054755175, 1054758032, 1054759295, 1054759760, 1054759882, 1054759897,
];
const LOG10_2: u32 = 1050288283;

/// numpy's float32 log10 on x86-64 Linux with AVX-512 (`__svml_log10f16`). Zero, negatives,
/// infinities and NaN take SVML's scalar path, whose answers are the C library's.
pub fn svml_log10f(x: f32) -> f32 {
    if !(x > 0.0 && x.is_finite()) {
        return x.log10();
    }
    let bits = x.to_bits();
    // vgetexp / vgetmant (subnormals normalised)
    let (frac, exp) = if x.is_normal() {
        (bits & 0x7f_ffff, ((bits >> 23) & 0xff) as i32 - 127)
    } else {
        let top = 31 - bits.leading_zeros();
        ((bits << (23 - top)) & 0x7f_ffff, top as i32 - 149)
    };
    let upper = frac & 0x40_0000 != 0; // m >= 1.5: taken as half of it
    let m = f32::from_bits(frac | if upper { 0x3f00_0000 } else { 0x3f80_0000 });
    let e = (exp + i32::from(upper)) as f32;
    let i = (frac >> 19) as usize & 15;
    let c = |t: &[u32; 16]| f32::from_bits(t[i]);
    let r = m - 1.0;
    let p = r.mul_add(c(&C0), c(&C1));
    let p = r.mul_add(p, c(&C2));
    let p = r.mul_add(p, c(&C3));
    r.mul_add(p, e * f32::from_bits(LOG10_2))
}

fn libm_log10f(x: f32) -> f32 {
    x.log10()
}

/// Whether numpy here computes float32 log10 with SVML: x86-64 Linux, AVX512_SKX (F, CD, VL, BW, DQ).
#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
fn svml() -> bool {
    std::arch::is_x86_feature_detected!("avx512f")
        && std::arch::is_x86_feature_detected!("avx512cd")
        && std::arch::is_x86_feature_detected!("avx512vl")
        && std::arch::is_x86_feature_detected!("avx512bw")
        && std::arch::is_x86_feature_detected!("avx512dq")
}

#[cfg(not(all(target_arch = "x86_64", target_os = "linux")))]
fn svml() -> bool {
    false
}

/// `np.log10` of a float32, as numpy computes it on this machine.
pub fn numpy_log10f(x: f32) -> f32 {
    static F: OnceLock<fn(f32) -> f32> = OnceLock::new();
    (F.get_or_init(|| if svml() { svml_log10f } else { libm_log10f }))(x)
}

/// One frame's spectrum, in dB, at the bins peaks are looked for in.
struct Spectrum {
    fft: Arc<dyn RealToComplex<f64>>,
    input: Vec<f64>,
    output: Vec<Complex<f64>>,
    scratch: Vec<Complex<f64>>,
}

impl Spectrum {
    fn new() -> Spectrum {
        let fft = RealFftPlanner::<f64>::new().plan_fft_forward(N_FFT);
        Spectrum {
            input: fft.make_input_vec(),
            output: fft.make_output_vec(),
            scratch: fft.make_scratch_vec(),
            fft,
        }
    }

    /// `10 * np.log10(np.abs(np.fft.rfft(v * win)) ** 2 / (N_FFT * N_FFT / 4) + 1e-12)` at bins B0..B1,
    /// in float32.
    fn levels(&mut self, frame: &[f32], out: &mut [f32]) -> Result<()> {
        for ((x, s), w) in self.input.iter_mut().zip(frame).zip(window()) {
            *x = f64::from(s * w);
        }
        self.fft
            .process_with_scratch(&mut self.input, &mut self.output, &mut self.scratch)
            .map_err(|e| PyError::new("RuntimeError", e.to_string()))?;
        for (o, c) in out.iter_mut().zip(&self.output[B0..B1]) {
            let a = cabs(c.re as f32, c.im as f32);
            *o = 10.0 * numpy_log10f(a * a / 262_144.0 + 1e-12);
        }
        Ok(())
    }
}

/// out[i]: the highest of a[i - k ..= i + k], what of it is there (numpy's `-inf` padding).
fn sliding_max(a: &[f32], k: usize, out: &mut [f32]) {
    let n = a.len();
    let mut q: VecDeque<usize> = VecDeque::with_capacity(2 * k + 2);
    let mut next = 0;
    for (i, o) in out.iter_mut().enumerate().take(n) {
        let hi = (i + k).min(n - 1);
        while next <= hi {
            while q.back().is_some_and(|&j| a[j] <= a[next]) {
                q.pop_back();
            }
            q.push_back(next);
            next += 1;
        }
        while q.front().is_some_and(|&j| j + k < i) {
            q.pop_front();
        }
        *o = q.front().map_or(f32::NEG_INFINITY, |&j| a[j]);
    }
}

/// `_maxfilter(level, KT, 0)`: the highest level within KT frames (the bins' turn comes row by row).
fn max_along_time(level: &[f32], frames: usize) -> Vec<f32> {
    let mut along = vec![0f32; level.len()];
    let (mut col, mut colmax) = (vec![0f32; frames], vec![0f32; frames]);
    for f in 0..BINS {
        for (t, c) in col.iter_mut().enumerate() {
            *c = level[t * BINS + f];
        }
        sliding_max(&col, KT, &mut colmax);
        for (t, c) in colmax.iter().enumerate() {
            along[t * BINS + f] = *c;
        }
    }
    along
}

/// `peaks(x, start_frame)`: the spectrogram peaks of 16 kHz samples as (frame, bin), frames counted
/// from `start_frame`, in numpy's `nonzero` order (by frame, then bin).
pub fn peaks(x: &[f32], start_frame: i64) -> Result<Vec<(i64, i64)>> {
    if x.len() < N_FFT {
        return Ok(Vec::new());
    }
    let frames = (x.len() - N_FFT) / HOP + 1;
    let mut level = vec![0f32; frames * BINS];
    let mut sp = Spectrum::new();
    for (i, row) in level.chunks_exact_mut(BINS).enumerate() {
        sp.levels(&x[i * HOP..i * HOP + N_FFT], row)?;
    }
    let along = max_along_time(&level, frames);
    let (mut top, mut sorted) = ([0f32; BINS], [0f32; BINS]);
    let mut out = Vec::new();
    for (i, (row, along)) in level
        .chunks_exact(BINS)
        .zip(along.chunks_exact(BINS))
        .enumerate()
    {
        // _maxfilter(..., KF, 1): the highest within KF bins too
        sliding_max(along, KF, &mut top);
        // np.median: the mean of the middle two (float32 sum, halved)
        sorted.copy_from_slice(row);
        sorted.sort_unstable_by(f32::total_cmp);
        let med = (sorted[BINS / 2 - 1] + sorted[BINS / 2]) / 2.0;
        let above = med + PROMINENCE;
        for (f, (&v, &m)) in row.iter().zip(&top).enumerate() {
            if v == m && v > above && v > FLOOR_DB {
                out.push((i as i64 + start_frame, f as i64));
            }
        }
    }
    Ok(out)
}

/// `(h * 0x9E3779B1) mod 2^32`: which hashes are kept (one in KEEP).
fn kept(h: u32) -> bool {
    ((u64::from(h) * 0x9E37_79B1) & 0xFFFF_FFFF).is_multiple_of(KEEP)
}

/// `triples(t, f)`: peaks in threes (a peak and its r-th and (r+1)-th neighbours near it) as 32-bit
/// hashes and their anchors' frames, only the kept ones; all the first pairs, then the second...
pub fn triples(peaks: &[(i64, i64)]) -> (Vec<u32>, Vec<u32>) {
    let n = peaks.len();
    if n < 3 {
        return (Vec::new(), Vec::new());
    }
    let mut p = peaks.to_vec();
    p.sort(); // np.lexsort((f, t))
    // the first FAN neighbours near each peak, of the NEIGHBOURS after it
    let near: Vec<[Option<usize>; FAN]> = (0..n)
        .map(|i| {
            let mut got = [None; FAN];
            let mut k = 0;
            for j in i + 1..(i + 1 + NEIGHBOURS).min(n) {
                let (dt, df) = (p[j].0 - p[i].0, p[j].1 - p[i].1);
                if (DT_MIN..=DT_MAX).contains(&dt) && df.abs() <= DF_MAX {
                    if k < FAN {
                        got[k] = Some(j);
                    }
                    k += 1;
                }
            }
            got
        })
        .collect();
    let (mut hs, mut ts) = (Vec::new(), Vec::new());
    for r in 0..FAN - 1 {
        for (i, got) in near.iter().enumerate() {
            let (Some(ja), Some(jb)) = (got[r], got[r + 1]) else {
                continue;
            };
            let (t, f) = p[i];
            let df2 = (p[ja].1 - f).div_euclid(2) + 31;
            let df3 = (p[jb].1 - f).div_euclid(2) + 31;
            let dt2 = (p[ja].0 - t).div_euclid(2);
            let dt3 = (p[jb].0 - t).div_euclid(2);
            if !((0..64).contains(&df2) && (0..64).contains(&df3) && dt2 < 64 && dt3 < 64) {
                continue;
            }
            let h = ((f & 0xFF) << 24) | (df2 << 18) | (df3 << 12) | (dt2 << 6) | dt3;
            hs.push(h as u32);
            ts.push(t as u32);
        }
    }
    hs.iter()
        .zip(&ts)
        .filter(|(h, _)| kept(**h))
        .map(|(h, t)| (*h, *t))
        .unzip()
}

/// Where [`compute`] reads a recording: soundfile's view of a 16 kHz WAV.
pub trait Source {
    fn samplerate(&self) -> u32;
    fn frames(&self) -> u64;
    /// `f.seek(start); f.read(n, dtype="float32", always_2d=True)`, made mono with [`mono`].
    fn read(&mut self, start: u64, n: u64) -> Result<Vec<f32>>;
}

/// `x.mean(axis=1) if x.shape[1] > 1 else x[:, 0]` of interleaved float32 frames: numpy's mean (the
/// channels summed in float32, divided by their count in float64, the result float32).
pub fn mono(x: &[f32], channels: usize) -> Vec<f32> {
    if channels <= 1 {
        return x.to_vec();
    }
    x.chunks_exact(channels)
        .map(|fr| {
            let sum = fr[1..].iter().fold(fr[0], |a, b| a + b);
            (f64::from(sum) / channels as f64) as f32
        })
        .collect()
}

/// `compute(wav)`: the print of a 16 kHz recording, read in blocks of ~8 minutes with the context the
/// peaks near a block's edges need (`name` is what a ValueError calls it).
pub fn compute(name: &str, src: &mut dyn Source) -> Result<Print> {
    let rate = src.samplerate();
    if rate != SR {
        return Err(PyError::new(
            "ValueError",
            format!("{name}: {rate} Hz, not {SR}"),
        ));
    }
    let hop = HOP as u64;
    let total = src.frames();
    let block = hop * 60_000;
    let over = (N_FFT + 2 * KT * HOP) as u64;
    let mut found = Vec::new();
    let mut pos = 0;
    while pos < total {
        let lo = pos.saturating_sub(over);
        let x = src.read(lo, total.min(pos + block + over) - lo)?;
        let (a, b) = ((pos / hop) as i64, ((pos + block) / hop) as i64);
        found.extend(
            peaks(&x, (lo / hop) as i64)?
                .into_iter()
                .filter(|&(t, _)| t >= a && t < b),
        );
        pos += block;
    }
    let (h, t) = triples(&found);
    Ok(Print {
        h,
        t,
        seconds: total as f64 / f64::from(SR),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A test signal: two tones that move, and a little noise (a fixed LCG).
    fn signal(n: usize) -> Vec<f32> {
        let mut seed: u32 = 12345;
        (0..n)
            .map(|i| {
                seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
                let t = i as f64 / f64::from(SR);
                let f1 = 500.0 + 300.0 * (t * 0.7).sin();
                let f2 = 1800.0 + 600.0 * (t * 1.3).cos();
                let noise = f64::from(seed >> 16) / 65536.0 - 0.5;
                let x = 0.3 * (2.0 * std::f64::consts::PI * f1 * t).sin()
                    + 0.2 * (2.0 * std::f64::consts::PI * f2 * t).sin() * (t * 3.0).sin().abs()
                    + 0.01 * noise;
                ((x * 32767.0).round() / 32768.0) as f32
            })
            .collect()
    }

    struct Mem(Vec<f32>);

    impl Source for Mem {
        fn samplerate(&self) -> u32 {
            SR
        }
        fn frames(&self) -> u64 {
            self.0.len() as u64
        }
        fn read(&mut self, start: u64, n: u64) -> Result<Vec<f32>> {
            let a = (start as usize).min(self.0.len());
            Ok(self.0[a..(a + n as usize).min(self.0.len())].to_vec())
        }
    }

    #[test]
    fn the_window_is_numpys() {
        let w = window();
        assert_eq!(w.len(), N_FFT);
        assert_eq!((w[0], w[N_FFT - 1]), (0.0, 0.0));
        // np.hanning(1024).astype(np.float32).view(np.uint32): its bits' sum, and a few of them
        let sum: u64 = w.iter().map(|x| u64::from(x.to_bits())).sum();
        assert_eq!(sum, 1_071_369_197_434);
        assert_eq!(w[1].to_bits(), 0x371e_38d8);
        assert_eq!(w[511].to_bits(), 0x3f7f_ffd8);
        assert_eq!(w[512].to_bits(), 0x3f7f_ffd8);
    }

    #[test]
    fn complex_abs_is_numpys_simd_loop() {
        assert_eq!(cabs(3.0, 4.0), 5.0);
        assert_eq!(cabs(0.0, 0.0), 0.0);
        assert_eq!(cabs(-2.0, 0.0), 2.0);
        // differs from hypot in the last bit, as np.abs of complex64 does
        let (re, im) = (f32::from_bits(0x3f4e_14ac), f32::from_bits(0x3f5e_0428));
        assert_eq!(cabs(re, im).to_bits(), 0x3f97_75c1); // (hypotf: 0x3f9775c0)
    }

    #[test]
    fn svml_log10_follows_numpy() {
        // values np.log10 gives for these float32 on an AVX-512 machine (SVML)
        for (x, y) in [
            (1.0f32, 0u32),
            (10.0, 0x3f80_0000),
            (1e-12, 0xc140_0001),
            (0.5, 0xbe9a_209b),
            (2.0, 0x3e9a_209b),
            (0.123_456_79, 0xbf68_927a),
            (f32::from_bits(0x3e99_999a), 0xbf05_db62),
        ] {
            assert_eq!(svml_log10f(x).to_bits(), y, "{x}");
        }
        assert_eq!(svml_log10f(0.0), f32::NEG_INFINITY);
        assert!(svml_log10f(-1.0).is_nan());
    }

    #[test]
    fn hashes_are_made_as_the_original_makes_them() {
        // three peaks in a row: one pair (r = 0) from the first; 0x9E3779B1 * h has its low 4 bits as h's
        let pk = [(0, 10), (4, 20), (8, 0)];
        let (h, t) = triples(&pk);
        // df2 = 10 // 2 + 31 = 36, df3 = -10 // 2 + 31 = 26, dt2 = 2, dt3 = 4: h & 15 = 4: not kept
        assert!(h.is_empty() && t.is_empty());
        let pk = [(0, 10), (4, 20), (32, 0)];
        let (h, t) = triples(&pk);
        // dt3 = 16: kept
        assert_eq!(
            h,
            vec![(10 << 24) | (36 << 18) | (26 << 12) | (2 << 6) | 16]
        );
        assert_eq!(t, vec![0]);
        // a neighbour too far in frequency or too close in time doesn't count
        let pk = [(0, 10), (1, 20), (4, 100), (6, 20), (32, 0)];
        let (h, _) = triples(&pk);
        assert_eq!(
            h,
            vec![(10 << 24) | (36 << 18) | (26 << 12) | (3 << 6) | 16]
        );
    }

    #[test]
    fn a_recording_read_in_blocks_prints_as_a_whole() {
        // 8.5 minutes: two blocks, the second with the first's last 5120 samples before it
        let x = signal(SR as usize * 510);
        let made = compute("x.wav", &mut Mem(x.clone())).unwrap();
        assert_eq!(made.seconds, 510.0);
        assert!(made.h.len() > 100);
        assert_eq!(made.h.len(), made.t.len());
        assert!(made.t.iter().any(|t| *t >= 60_000));
        let whole = peaks(&x, 0).unwrap();
        assert_eq!(triples(&whole), (made.h.clone(), made.t.clone()));
        assert!(made.h.iter().all(|h| kept(*h)));
    }

    #[test]
    fn other_rates_are_refused() {
        struct Rate;
        impl Source for Rate {
            fn samplerate(&self) -> u32 {
                8000
            }
            fn frames(&self) -> u64 {
                0
            }
            fn read(&mut self, _: u64, _: u64) -> Result<Vec<f32>> {
                Ok(Vec::new())
            }
        }
        let e = compute("a.wav", &mut Rate).unwrap_err();
        assert_eq!(
            (e.kind, e.message.as_str()),
            ("ValueError", "a.wav: 8000 Hz, not 16000")
        );
    }

    #[test]
    fn short_input_has_no_peaks() {
        assert!(peaks(&[0.0; 1000], 0).unwrap().is_empty());
        assert_eq!(mono(&[1.0, 2.0, 3.0, 5.0], 2), vec![1.5, 4.0]);
        assert_eq!(mono(&[1.0, 2.0], 1), vec![1.0, 2.0]);
    }

    #[test]
    fn sliding_max_sees_its_neighbours_only() {
        let a = [1.0, 5.0, 2.0, 0.0, 0.0, 0.0, 3.0];
        let mut out = [0.0; 7];
        sliding_max(&a, 1, &mut out);
        assert_eq!(out, [5.0, 5.0, 5.0, 2.0, 0.0, 3.0, 3.0]);
        sliding_max(&a, 10, &mut out);
        assert_eq!(out, [5.0; 7]);
    }
}
