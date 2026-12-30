//! Sound read in the program itself, with no ffmpeg (symphonia, pure Rust): WAV, AIFF, FLAC, ALAC, MP3, AAC (M4A, MP4),
//! Vorbis and what else its containers hold. Used where ffmpeg isn't on this computer yet: a waveform, a voice's sample
//! and the Decode node don't wait for a download. With ffmpeg there, everything is read by ffmpeg as before, so what's
//! kept about a recording (its sound's key, its words) doesn't change. Opus isn't read here: that still needs ffmpeg.

use std::f64::consts::PI;
use std::path::Path;

use fusion_config::{PyError, Result};
use fusion_crypt::door;
use symphonia::core::codecs::CodecParameters;
use symphonia::core::codecs::audio::AudioDecoderOptions;
use symphonia::core::errors::Error;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, TrackType};
use symphonia::core::io::{MediaSource, MediaSourceStream};
use symphonia::core::meta::MetadataOptions;

/// A file with no sound in it.
pub const NO_AUDIO: &str = "it has no audio stream";

fn cant(why: impl std::fmt::Display) -> PyError {
    PyError::new(
        "RuntimeError",
        format!("can't read this sound without ffmpeg: {why}"),
    )
}

/// Resamples one channel as it comes: a windowed sinc, cut off under the lower of the two rates' halves.
pub struct Resampler {
    step: f64,
    cutoff: f64,
    half: usize,
    /// The last samples in, `start` being the first one's index.
    held: Vec<f32>,
    start: i64,
    next: u64,
}

impl Resampler {
    pub fn new(from: u32, to: u32) -> Resampler {
        let ratio = f64::from(to) / f64::from(from);
        let cutoff = ratio.min(1.0) * 0.95;
        Resampler {
            step: 1.0 / ratio,
            cutoff,
            half: (16.0 / cutoff).ceil() as usize,
            held: Vec::new(),
            start: 0,
            next: 0,
        }
    }

    fn at(&self, t: f64) -> f32 {
        let (mid, half) = (t.floor() as i64, self.half as i64);
        let first = (mid - half + 1).max(self.start);
        let last = (mid + half).min(self.start + self.held.len() as i64 - 1);
        let (mut sum, mut weight) = (0.0, 0.0);
        for i in (mid - half + 1)..=(mid + half) {
            let x = i as f64 - t;
            let s = PI * x * self.cutoff;
            let sinc = if s.abs() < 1e-9 { 1.0 } else { s.sin() / s };
            let window = (PI * x / (2.0 * half as f64)).cos().powi(2);
            weight += sinc * window;
            if i >= first && i <= last {
                sum += sinc * window * f64::from(self.held[(i - self.start) as usize]);
            }
        }
        (sum / weight) as f32
    }

    /// More samples in; what's ready goes to `out`.
    pub fn push(&mut self, x: &[f32], out: &mut Vec<f32>) {
        self.held.extend_from_slice(x);
        let have = self.start + self.held.len() as i64;
        loop {
            let t = self.next as f64 * self.step;
            if t.floor() as i64 + self.half as i64 >= have {
                break;
            }
            out.push(self.at(t));
            self.next += 1;
        }
        let keep = (self.next as f64 * self.step).floor() as i64 - self.half as i64;
        let drop = (keep - self.start).clamp(0, self.held.len() as i64);
        self.held.drain(..drop as usize);
        self.start += drop;
    }

    /// The last ones, as if silence followed.
    pub fn finish(&mut self, out: &mut Vec<f32>) {
        let have = self.start + self.held.len() as i64;
        while (self.next as f64 * self.step) < have as f64 {
            out.push(self.at(self.next as f64 * self.step));
            self.next += 1;
        }
    }
}

/// A file as symphonia reads it: a locked one of the vault gives its contents (ADR-150).
struct Sound(u64, door::Contents);

impl std::io::Read for Sound {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.1.read(buf)
    }
}

impl std::io::Seek for Sound {
    fn seek(&mut self, to: std::io::SeekFrom) -> std::io::Result<u64> {
        self.1.seek(to)
    }
}

impl MediaSource for Sound {
    fn is_seekable(&self) -> bool {
        true
    }
    fn byte_len(&self) -> Option<u64> {
        Some(self.0)
    }
}

/// The file's sound as one channel at `rate`, given to `each` piece by piece, so a long recording needn't fit in memory.
pub fn mono(path: &Path, rate: u32, each: &mut dyn FnMut(&[f32]) -> Result<()>) -> Result<()> {
    let file = door::open(path)
        .and_then(|c| Ok(Sound(c.len()?, c)))
        .map_err(|e| fusion_config::path::os_error(&e, &path.to_string_lossy()))?;
    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }
    let mut format = symphonia::default::get_probe()
        .probe(
            &hint,
            MediaSourceStream::new(Box::new(file), Default::default()),
            FormatOptions::default(),
            MetadataOptions::default(),
        )
        .map_err(cant)?;
    let track = format
        .default_track(TrackType::Audio)
        .ok_or_else(|| cant(NO_AUDIO))?;
    let id = track.id;
    let Some(CodecParameters::Audio(params)) = &track.codec_params else {
        return Err(cant(NO_AUDIO));
    };
    let mut decoder = symphonia::default::get_codecs()
        .make_audio_decoder(params, &AudioDecoderOptions::default())
        .map_err(cant)?;
    let mut resampler: Option<(u32, Resampler)> = None;
    let (mut all, mut one, mut out) = (Vec::new(), Vec::new(), Vec::new());
    let (mut heard, mut broken) = (false, None);
    loop {
        let packet = match format.next_packet() {
            Ok(Some(p)) => p,
            Ok(None) => break,
            // some containers end this way
            Err(Error::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(e) => return Err(cant(e)),
        };
        if packet.track_id != id {
            continue;
        }
        let buffer = match decoder.decode(&packet) {
            Ok(b) => b,
            // a damaged piece: the rest may still be read, as ffmpeg does
            Err(Error::DecodeError(e)) => {
                broken = Some(e.to_string());
                continue;
            }
            Err(e) => return Err(cant(e)),
        };
        let (from, channels) = (
            buffer.spec().rate(),
            buffer.spec().channels().count().max(1),
        );
        all.clear();
        buffer.copy_to_vec_interleaved::<f32>(&mut all);
        one.clear();
        one.extend(
            all.chunks_exact(channels)
                .map(|c| c.iter().sum::<f32>() / channels as f32),
        );
        heard |= !one.is_empty();
        if from == rate && resampler.is_none() {
            each(&one)?;
            continue;
        }
        out.clear();
        match &mut resampler {
            Some((was, r)) if *was == from => r.push(&one, &mut out),
            other => {
                // the rate changed on the way: the piece before is finished first
                if let Some((_, r)) = other {
                    r.finish(&mut out);
                }
                let (_, r) = other.insert((from, Resampler::new(from, rate)));
                r.push(&one, &mut out);
            }
        }
        each(&out)?;
    }
    if let Some((_, r)) = &mut resampler {
        out.clear();
        r.finish(&mut out);
        each(&out)?;
    }
    match broken {
        Some(why) if !heard => Err(cant(why)),
        _ => Ok(()),
    }
}

/// [`mono`] in 16-bit samples, as ffmpeg's `s16le`.
pub fn mono_i16(path: &Path, rate: u32, each: &mut dyn FnMut(&[i16]) -> Result<()>) -> Result<()> {
    let mut buf = Vec::new();
    mono(path, rate, &mut |x| {
        buf.clear();
        buf.extend(
            x.iter()
                .map(|v| (f64::from(*v) * 32768.0).round().clamp(-32768.0, 32767.0) as i16),
        );
        each(&buf)
    })
}

/// These stretches (seconds) of a file, each as one channel at `rate`: the file is read once, to the last one's end.
pub fn parts(path: &Path, rate: u32, spans: &[(f64, f64)]) -> Result<Vec<Vec<f32>>> {
    const DONE: &str = "Done";
    let at = |t: f64| (t.max(0.0) * f64::from(rate)) as usize;
    let end = spans.iter().map(|s| at(s.1)).max().unwrap_or(0);
    let mut out = vec![Vec::new(); spans.len()];
    let mut pos = 0usize;
    let read = mono(path, rate, &mut |x| {
        for ((a, b), o) in spans.iter().zip(&mut out) {
            let (i, j) = (
                at(*a).saturating_sub(pos).min(x.len()),
                at(*b).saturating_sub(pos).min(x.len()),
            );
            if i < j {
                o.extend_from_slice(&x[i..j]);
            }
        }
        pos += x.len();
        if pos >= end {
            return Err(PyError::new(DONE, ""));
        }
        Ok(())
    });
    match read {
        Err(e) if e.kind != DONE => Err(e),
        _ => Ok(out),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(hz: f64, rate: u32, seconds: f64) -> Vec<f32> {
        (0..(f64::from(rate) * seconds) as usize)
            .map(|i| (0.5 * (2.0 * PI * hz * i as f64 / f64::from(rate)).sin()) as f32)
            .collect()
    }

    fn rms(x: &[f32]) -> f64 {
        (x.iter().map(|v| f64::from(*v).powi(2)).sum::<f64>() / x.len().max(1) as f64).sqrt()
    }

    #[test]
    fn a_tone_keeps_its_shape_at_another_rate_and_what_cant_be_kept_goes() {
        for (from, to) in [(44_100, 16_000), (48_000, 24_000), (8_000, 16_000)] {
            let mut r = Resampler::new(from, to);
            let mut out = Vec::new();
            // in uneven pieces, as a decoder gives them
            for c in tone(440.0, from, 1.0).chunks(777) {
                r.push(c, &mut out);
            }
            r.finish(&mut out);
            assert!(
                (out.len() as i64 - i64::from(to)).abs() <= 1,
                "{}",
                out.len()
            );
            let want = tone(440.0, to, 1.0);
            let off = (200..out.len() - 200)
                .map(|i| (out[i] - want[i]).abs())
                .fold(0f32, f32::max);
            assert!(off < 0.01, "{from} -> {to}: {off}");
        }
        let mut r = Resampler::new(44_100, 16_000);
        let mut out = Vec::new();
        r.push(&tone(12_000.0, 44_100, 1.0), &mut out);
        assert!(rms(&out[200..]) < 0.005, "{}", rms(&out[200..]));
    }

    #[test]
    fn a_stereo_wav_is_read_with_no_ffmpeg() -> Result<()> {
        let dir = crate::files_api::mkdtemp("decode_")?;
        let wav = dir.join("a.wav");
        let x = tone(440.0, 44_100, 2.0);
        let data: Vec<u8> = x
            .iter()
            .flat_map(|v| {
                let s = ((*v * 32767.0) as i16).to_le_bytes();
                [s[0], s[1], s[0], s[1]]
            })
            .collect();
        let mut b = b"RIFF".to_vec();
        b.extend((36 + data.len() as u32).to_le_bytes());
        b.extend(b"WAVEfmt ");
        b.extend(16u32.to_le_bytes());
        b.extend([1, 0, 2, 0]);
        b.extend(44_100u32.to_le_bytes());
        b.extend((44_100u32 * 4).to_le_bytes());
        b.extend([4, 0, 16, 0]);
        b.extend(b"data");
        b.extend((data.len() as u32).to_le_bytes());
        b.extend(data);
        std::fs::write(&wav, b).map_err(cant)?;
        let mut n = 0;
        mono_i16(&wav, 16_000, &mut |s| {
            n += s.len();
            Ok(())
        })?;
        assert_eq!(n, 32_000);
        let cut = parts(&wav, 24_000, &[(0.5, 1.0), (0.0, 0.25), (1.9, 9.0)])?;
        assert_eq!(
            cut.iter().map(Vec::len).collect::<Vec<_>>(),
            [12_000, 6_000, 2_400]
        );
        assert!((rms(&cut[0]) - 0.5 / 2f64.sqrt()).abs() < 0.01);
        // the same recording in the vault
        door::use_key(&[7; 32], false);
        door::change(&wav, true).map_err(cant)?;
        assert!(door::is_ours(&wav));
        assert_eq!(parts(&wav, 24_000, &[(0.5, 1.0)])?, cut[..1]);
        let text = dir.join("b.mp3");
        std::fs::write(&text, "not a sound").map_err(cant)?;
        assert!(parts(&text, 16_000, &[(0.0, 1.0)]).is_err());
        let _ = std::fs::remove_dir_all(dir);
        Ok(())
    }

    /// Every format people's files come in, against ffmpeg's own reading (skipped where there's no ffmpeg).
    #[test]
    fn it_reads_what_ffmpeg_reads() -> Result<()> {
        let Some(ff) = crate::tools::find("ffmpeg", "") else {
            return Ok(());
        };
        let dir = crate::files_api::mkdtemp("decode_")?;
        let run = |args: &[&str]| {
            std::process::Command::new(&ff)
                .args(["-nostdin", "-v", "error", "-y"])
                .args(args)
                .output()
                .map_err(cant)
        };
        let source = "aevalsrc='0.4*sin(2*PI*300*t)*(0.6+0.4*sin(2*PI*3*t))':s=44100:d=6";
        for (name, codec) in [
            ("a.mp3", "libmp3lame"),
            ("a.m4a", "aac"),
            ("b.m4a", "alac"),
            ("a.flac", "flac"),
            ("a.ogg", "libvorbis"),
            ("a.aiff", "pcm_s16be"),
            ("a.mkv", "aac"),
        ] {
            let file = dir.join(name);
            let f = file.to_string_lossy().into_owned();
            if !run(&["-f", "lavfi", "-i", source, "-ac", "2", "-c:a", codec, &f])?
                .status
                .success()
            {
                continue; // this ffmpeg can't write it
            }
            let theirs: Vec<i16> =
                run(&["-i", &f, "-ac", "1", "-ar", "16000", "-f", "s16le", "-"])?
                    .stdout
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|b| i16::from_le_bytes(*b))
                    .collect();
            let mut ours = Vec::new();
            mono_i16(&file, 16_000, &mut |x| {
                ours.extend_from_slice(x);
                Ok(())
            })?;
            let apart = (ours.len() as f64 - theirs.len() as f64) / 16_000.0;
            assert!(apart.abs() < 0.1, "{name}: {apart} s apart");
            let n = ours.len().min(theirs.len()).min(24_000);
            // the best match within 0.1 s: encoders' own delay may be trimmed or not
            let like = |lag: usize, a: &[i16], b: &[i16]| {
                let (mut ab, mut aa, mut bb) = (0f64, 0f64, 0f64);
                for (x, y) in a[lag..n].iter().zip(&b[..n - lag]) {
                    let (x, y) = (f64::from(*x), f64::from(*y));
                    ab += x * y;
                    aa += x * x;
                    bb += y * y;
                }
                ab / (aa * bb).sqrt()
            };
            let (lag, best) = (0..1600)
                .flat_map(|l| {
                    [
                        (l as i64, like(l, &ours, &theirs)),
                        (-(l as i64), like(l, &theirs, &ours)),
                    ]
                })
                .fold((0, 0.0), |m, x| if x.1 > m.1 { x } else { m });
            println!("{name}: {apart:+.3} s, lag {lag}, alike {best:.5}");
            assert!(best > 0.995, "{name}: {best}");
        }
        let _ = std::fs::remove_dir_all(dir);
        Ok(())
    }
}
