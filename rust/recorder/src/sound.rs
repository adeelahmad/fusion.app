//! A microphone's (or the computer's own) sound while it's recorded: plain 16-bit samples added to the end of a file,
//! so a crash loses nothing that was written, and beside it (`.clock`) how far its samples had got at which moment.
//!
//! No two sound devices run at exactly 48,000 samples a second: a microphone that is 50 parts in a million fast is
//! 0.18 s ahead after an hour. Every track is timed by one clock, the computer's, and [`aligned`] writes a track again
//! at that clock's speed, so tracks recorded for hours stay together.

use std::fs::File;
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

/// Samples a second, for every source (each asks its device, or the system's converter, for this).
pub const RATE: u32 = 48_000;
/// A silence this long between two pieces of sound is the device skipping, not its clock drifting.
const SKIP: f64 = 0.1;
/// How often the clock file gets a line.
const EVERY: f64 = 1.0;
/// No device's clock is this far out: more is a wrong measurement.
const WORST: f64 = 0.002;
/// Drift isn't told apart from jitter in less than this.
const LONG_ENOUGH: f64 = 30.0;

/// (frames written, the moment the next one was heard, in the recording's seconds)
pub type Point = (u64, f64);

/// Sound being written.
pub struct Writer {
    pcm: File,
    clock: BufWriter<File>,
    channels: u16,
    frames: u64,
    /// when the last piece ended
    end: Option<f64>,
    said: Option<f64>,
}

pub fn clock_file(pcm: &Path) -> PathBuf {
    pcm.with_extension("clock")
}

impl Writer {
    pub fn create(pcm: &Path, channels: u16) -> std::io::Result<Writer> {
        let file = File::create(pcm)?;
        let mut clock = BufWriter::new(File::create(clock_file(pcm))?);
        writeln!(clock, "channels {channels}")?;
        clock.flush()?;
        Ok(Writer {
            pcm: file,
            clock,
            channels: channels.max(1),
            frames: 0,
            end: None,
            said: None,
        })
    }

    /// Adds samples (one after the other for each channel) whose first was heard at `at`.
    pub fn push(&mut self, samples: &[i16], at: f64) -> std::io::Result<()> {
        let n = samples.len() / usize::from(self.channels);
        if n == 0 || !at.is_finite() {
            return Ok(());
        }
        if let Some(end) = self.end
            && at - end > SKIP
        {
            // the device skipped: silence as long (a hole in the file takes no room on the disk)
            let lost = ((at - end) * f64::from(RATE)) as u64;
            self.frames += lost;
            let to = self.frames * 2 * u64::from(self.channels);
            self.pcm.set_len(to)?;
            self.pcm.seek(SeekFrom::Start(to))?;
            self.said = None;
        }
        if self.said.is_none_or(|t| at - t >= EVERY) {
            writeln!(self.clock, "{} {at:.6}", self.frames)?;
            self.clock.flush()?;
            self.said = Some(at);
        }
        let bytes: Vec<u8> = samples[..n * usize::from(self.channels)]
            .iter()
            .flat_map(|s| s.to_le_bytes())
            .collect();
        self.pcm.write_all(&bytes)?;
        self.frames += n as u64;
        self.end = Some(at + n as f64 / f64::from(RATE));
        Ok(())
    }

    pub fn close(mut self) -> std::io::Result<()> {
        self.clock.flush()?;
        self.pcm.sync_all()
    }
}

/// A finished (or cut short) piece of a track's sound.
#[derive(Debug, Clone, PartialEq)]
pub struct Piece {
    pub pcm: PathBuf,
    pub channels: u16,
    pub frames: u64,
    /// The recording's second its first sample was heard.
    pub at: f64,
    /// Seconds of the computer's clock in one second of the device's.
    pub pace: f64,
}

/// Reads a piece back by its clock file; None when nothing was recorded.
pub fn piece(pcm: &Path) -> Option<Piece> {
    let text = std::fs::read_to_string(clock_file(pcm)).ok()?;
    let mut channels = 1;
    let mut points: Vec<Point> = Vec::new();
    for line in text.lines() {
        let Some((a, b)) = line.split_once(' ') else {
            continue;
        };
        if a == "channels" {
            channels = b.parse().ok().filter(|c| (1..=8).contains(c))?;
        } else if let (Ok(f), Ok(t)) = (a.parse::<u64>(), b.parse::<f64>())
            && t.is_finite()
        {
            points.push((f, t)); // (a line cut short by a crash doesn't parse, or is dropped just below)
        }
    }
    if !text.ends_with('\n') {
        points.pop();
    }
    let frames = std::fs::metadata(pcm).ok()?.len() / (2 * u64::from(channels));
    if frames == 0 || points.is_empty() {
        return None;
    }
    let (at, pace) = fit(&points);
    Some(Piece {
        pcm: pcm.to_path_buf(),
        channels,
        frames,
        at,
        pace,
    })
}

/// The line through the points: when frame 0 was heard, and how long a second of the device's lasts.
pub fn fit(points: &[Point]) -> (f64, f64) {
    let n = points.len() as f64;
    let xs: Vec<f64> = points
        .iter()
        .map(|p| p.0 as f64 / f64::from(RATE))
        .collect();
    let (mx, my) = (
        xs.iter().sum::<f64>() / n,
        points.iter().map(|p| p.1).sum::<f64>() / n,
    );
    let long = xs.last().unwrap_or(&0.0) - xs.first().unwrap_or(&0.0);
    let mut pace = 1.0;
    if long >= LONG_ENOUGH {
        let sxy: f64 = xs
            .iter()
            .zip(points)
            .map(|(x, p)| (x - mx) * (p.1 - my))
            .sum();
        let sxx: f64 = xs.iter().map(|x| (x - mx).powi(2)).sum();
        let p = sxy / sxx;
        if p.is_finite() && (p - 1.0).abs() <= WORST {
            pace = p;
        }
    }
    (my - pace * mx, pace)
}

/// Writes `pieces` (one track's, in order) as one stream of 16-bit samples from the recording's second 0 to `seconds`,
/// at the computer's clock's speed, with silence where nothing was recorded.
pub fn aligned(
    pieces: &[Piece],
    channels: u16,
    seconds: f64,
    out: &mut dyn Write,
) -> std::io::Result<()> {
    const BLOCK: u64 = 48_000;
    let ch = usize::from(channels.max(1));
    let total = (seconds.max(0.0) * f64::from(RATE)).round() as u64;
    let mut files = pieces
        .iter()
        .map(|p| File::open(&p.pcm))
        .collect::<std::io::Result<Vec<_>>>()?;
    let mut done = 0;
    while done < total {
        let n = BLOCK.min(total - done);
        let mut block = vec![0i16; n as usize * ch];
        for (p, f) in pieces.iter().zip(&mut files) {
            mix_in(p, f, done, n, ch, &mut block)?;
        }
        let bytes: Vec<u8> = block.iter().flat_map(|s| s.to_le_bytes()).collect();
        out.write_all(&bytes)?;
        done += n;
    }
    out.flush()
}

/// The part of `p` heard in frames `from..from + n` of the recording, into `block`.
fn mix_in(
    p: &Piece,
    f: &mut File,
    from: u64,
    n: u64,
    ch: usize,
    block: &mut [i16],
) -> std::io::Result<()> {
    let rate = f64::from(RATE);
    // where the recording's frame i is in the device's own frames
    let place = |i: u64| (i as f64 / rate - p.at) / p.pace * rate;
    let (a, b) = (place(from), place(from + n));
    if b <= 0.0 || a >= p.frames as f64 {
        return Ok(());
    }
    let first = (a.floor() as i64 - 1).max(0) as u64;
    let last = ((b.ceil() as i64 + 3).max(0) as u64).min(p.frames);
    let own = usize::from(p.channels);
    let mut bytes = vec![0u8; (last - first) as usize * own * 2];
    f.seek(SeekFrom::Start(first * own as u64 * 2))?;
    f.read_exact(&mut bytes)?;
    let sample = |frame: i64, c: usize| -> f64 {
        let i = frame - first as i64;
        if i < 0 || frame >= last as i64 {
            return 0.0;
        }
        let k = (i as usize * own + c.min(own - 1)) * 2;
        f64::from(i16::from_le_bytes([bytes[k], bytes[k + 1]]))
    };
    for j in 0..n {
        let x = place(from + j);
        if x < 0.0 || x > (p.frames - 1) as f64 {
            continue;
        }
        let i = x.floor() as i64;
        let u = x - i as f64;
        for c in 0..ch {
            let (y0, y1, y2, y3) = (
                sample(i - 1, c),
                sample(i, c),
                sample(i + 1, c),
                sample(i + 2, c),
            );
            // Catmull-Rom: through every sample, and smooth between them
            let y = y1
                + 0.5
                    * u
                    * (y2 - y0
                        + u * (2.0 * y0 - 5.0 * y1 + 4.0 * y2 - y3
                            + u * (3.0 * (y1 - y2) + y3 - y0)));
            block[j as usize * ch + c] = y.round().clamp(-32768.0, 32767.0) as i16;
        }
    }
    Ok(())
}

/// How loud these samples are, 0 (silent, -60 dB and under) to 1 (as loud as it goes).
pub fn level(samples: &[i16]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum: f64 = samples.iter().map(|s| f64::from(*s).powi(2)).sum();
    let rms = (sum / samples.len() as f64).sqrt() / 32768.0;
    ((20.0 * rms.max(1e-9).log10() + 60.0) / 60.0).clamp(0.0, 1.0) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("fusion-sound-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// A click every second of the computer's clock, heard by a device whose clock runs `ppm` fast.
    fn record(pcm: &Path, ppm: f64, at: f64, seconds: f64, skip: Option<(f64, f64)>) {
        let fast = f64::from(RATE) * (1.0 + ppm / 1e6);
        let mut w = Writer::create(pcm, 1).unwrap();
        let total = (seconds * fast) as u64;
        let mut f = 0u64;
        while f < total {
            let t = at + f as f64 / fast;
            let block: Vec<i16> = (0..480)
                .map(|i| {
                    let t = at + (f + i) as f64 / fast;
                    if (t - t.round()).abs() < 0.5 / fast {
                        20_000
                    } else {
                        0
                    }
                })
                .collect();
            if !skip.is_some_and(|(a, b)| t >= a && t < b) {
                w.push(&block, t).unwrap();
            }
            f += 480;
        }
        w.close().unwrap();
    }

    fn clicks(bytes: &[u8]) -> Vec<f64> {
        let s: Vec<i16> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| i16::from_le_bytes([b[0], b[1]]))
            .collect();
        let mut out: Vec<f64> = Vec::new();
        for (i, v) in s.iter().enumerate() {
            let t = i as f64 / f64::from(RATE);
            if v.abs() > 6_000 && out.last().is_none_or(|l| t - l > 0.5) {
                out.push(t);
            }
        }
        out
    }

    #[test]
    fn two_devices_whose_clocks_differ_stay_together() {
        let d = folder("drift");
        for (name, ppm, at) in [("fast", 180.0, 0.4), ("slow", -120.0, 1.3)] {
            let pcm = d.join(format!("{name}.pcm"));
            record(&pcm, ppm, at, 600.0, None);
            let p = piece(&pcm).unwrap();
            assert!((p.pace - 1.0 / (1.0 + ppm / 1e6)).abs() < 1e-6, "{p:?}");
            let mut out = Vec::new();
            aligned(&[p], 1, 595.0, &mut out).unwrap();
            assert_eq!(out.len(), 595 * 48_000 * 2);
            let c = clicks(&out);
            assert!(c.len() >= 590, "{}", c.len());
            for t in c {
                assert!((t - t.round()).abs() < 0.001, "{name}: a click at {t}");
            }
        }
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_skip_is_silence_and_a_cut_file_is_read() {
        let d = folder("skip");
        let pcm = d.join("m.pcm");
        record(&pcm, 0.0, 0.0, 60.0, Some((20.0, 23.5)));
        // cut in the middle of a line, as a crash leaves it
        let mut c = std::fs::OpenOptions::new()
            .append(true)
            .open(clock_file(&pcm))
            .unwrap();
        c.write_all(b"28").unwrap();
        let p = piece(&pcm).unwrap();
        let mut out = Vec::new();
        aligned(&[p], 2, 59.0, &mut out).unwrap();
        let mono: Vec<u8> = out
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|b| [b[0], b[1]])
            .collect();
        let c = clicks(&mono);
        assert!(c.iter().all(|t| (t - t.round()).abs() < 0.001), "{c:?}");
        assert!(!c.iter().any(|t| (20.5..23.4).contains(t)), "{c:?}");
        assert!(c.iter().any(|t| (*t - 50.0).abs() < 0.001));
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn nothing_recorded_is_nothing() {
        let d = folder("none");
        let pcm = d.join("m.pcm");
        Writer::create(&pcm, 1).unwrap().close().unwrap();
        assert_eq!(piece(&pcm), None);
        assert_eq!(level(&[]), 0.0);
        assert!(level(&[32767; 10]) > 0.99);
        std::fs::remove_dir_all(d).unwrap();
    }
}
