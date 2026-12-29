//! soundfile (libsndfile) as audio.py and restore.py use it: a file's frames and rate, its samples as
//! float32 or int16 (libsndfile's conversions), and 16-bit WAVs written byte for byte as libsndfile writes
//! them.
//!
//! WAV headers are read here (a short walk over the RIFF chunks) rather than with hound, because hound
//! refuses headers libsndfile reads (a streamed WAV's data size of 0 or 0xFFFFFFFF, a data size that isn't
//! a whole number of frames) and doesn't hold the frame count to what the file really has, which
//! libsndfile does (`frames` and `duration` are kept in the catalogue). Other formats (FLAC, AIFF, Ogg,
//! MP3) are decoded by cathar, which reads them with symphonia. Writing goes through hound, except for
//! more than two channels, where hound writes WAVE_FORMAT_EXTENSIBLE and libsndfile a plain PCM header.

use std::io::{BufReader, Read, Seek, SeekFrom, Write};
use std::path::Path;

use fusion_config::{PyError, Result};

fn os_error(e: &std::io::Error, path: &Path) -> PyError {
    fusion_config::path::os_error(e, &path.to_string_lossy())
}

fn libsndfile(path: &Path, why: &str) -> PyError {
    PyError::new(
        "LibsndfileError",
        format!(
            "Error opening {}: {why}",
            pycompat::str_repr(&path.to_string_lossy())
        ),
    )
}

/// How a WAV's samples are stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Encoding {
    /// Unsigned 8-bit, or signed 16, 24 or 32-bit little-endian integers.
    Pcm(u16),
    /// 32 or 64-bit IEEE floats.
    Float(u16),
}

/// `sf.info(path)`: what the file holds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Info {
    pub samplerate: u32,
    pub channels: u16,
    pub frames: u64,
}

impl Info {
    /// `info.duration`: `float(frames) / samplerate`.
    pub fn duration(&self) -> f64 {
        self.frames as f64 / f64::from(self.samplerate)
    }
}

struct Wav {
    file: BufReader<std::fs::File>,
    data_offset: u64,
    encoding: Encoding,
    /// Bytes per frame.
    block: u64,
}

enum Source {
    Wav(Wav),
    /// Decoded whole: one buffer per channel.
    Decoded(Vec<Vec<f32>>),
}

/// An open sound file, read from its current frame on (soundfile's `SoundFile` in read mode).
pub struct SoundFile {
    pub info: Info,
    src: Source,
    pos: u64,
}

fn u16_at(b: &[u8], i: usize) -> u16 {
    u16::from_le_bytes([b[i], b[i + 1]])
}

fn u32_at(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]])
}

/// The fmt chunk's encoding, as libsndfile accepts it (PCM, IEEE float, and both inside
/// WAVE_FORMAT_EXTENSIBLE).
fn encoding_of(fmt: &[u8]) -> Option<(Encoding, u16, u32)> {
    if fmt.len() < 16 {
        return None;
    }
    let (mut tag, channels, rate, bits) = (
        u16_at(fmt, 0),
        u16_at(fmt, 2),
        u32_at(fmt, 4),
        u16_at(fmt, 14),
    );
    if tag == 0xFFFE && fmt.len() >= 26 {
        tag = u16_at(fmt, 24);
    }
    let enc = match (tag, bits) {
        (1, 8 | 16 | 24 | 32) => Encoding::Pcm(bits),
        (3, 32 | 64) => Encoding::Float(bits),
        _ => return None,
    };
    (channels > 0 && rate > 0).then_some((enc, channels, rate))
}

impl SoundFile {
    /// `sf.SoundFile(path)`: LibsndfileError for what libsndfile wouldn't open.
    pub fn open(path: &Path) -> Result<SoundFile> {
        let mut file = std::fs::File::open(path).map_err(|e| os_error(&e, path))?;
        let filelen = file.metadata().map_err(|e| os_error(&e, path))?.len();
        let mut head = Vec::with_capacity(12);
        (&mut file)
            .take(12)
            .read_to_end(&mut head)
            .map_err(|e| os_error(&e, path))?;
        if head.len() == 12 && &head[..4] == b"RIFF" && &head[8..12] == b"WAVE" {
            return SoundFile::open_wav(path, file, filelen, u32_at(&head, 4));
        }
        drop(file);
        let audio = cathar::AudioData::from_file(&path.to_string_lossy())
            .map_err(|_| libsndfile(path, "Format not recognised."))?;
        let frames = audio.channels.first().map_or(0, Vec::len) as u64;
        let channels = audio.channels.len() as u16;
        if channels == 0 {
            return Err(libsndfile(path, "Format not recognised."));
        }
        Ok(SoundFile {
            info: Info {
                samplerate: audio.sample_rate,
                channels,
                frames,
            },
            src: Source::Decoded(audio.channels),
            pos: 0,
        })
    }

    fn open_wav(
        path: &Path,
        file: std::fs::File,
        filelen: u64,
        riff_size: u32,
    ) -> Result<SoundFile> {
        let mut r = BufReader::new(file);
        let mut fmt: Option<(Encoding, u16, u32)> = None;
        let mut pos = 12u64;
        loop {
            let mut hdr = [0u8; 8];
            if r.read_exact(&mut hdr).is_err() {
                return Err(libsndfile(path, "Format not recognised."));
            }
            pos += 8;
            let size = u32_at(&hdr, 4);
            match &hdr[..4] {
                b"fmt " => {
                    let mut body = vec![0u8; size as usize];
                    r.read_exact(&mut body)
                        .map_err(|_| libsndfile(path, "Format not recognised."))?;
                    fmt = encoding_of(&body);
                    if fmt.is_none() {
                        return Err(libsndfile(path, "Format not recognised."));
                    }
                    pos += u64::from(size);
                    if size & 1 == 1 {
                        r.seek_relative(1).map_err(|e| os_error(&e, path))?;
                        pos += 1;
                    }
                }
                b"data" => {
                    let Some((encoding, channels, samplerate)) = fmt else {
                        return Err(libsndfile(path, "Format not recognised."));
                    };
                    let data_offset = pos;
                    let room = filelen.saturating_sub(data_offset);
                    let mut datalen = u64::from(size);
                    // libsndfile: "a WAV file which wasn't closed properly", and a data chunk said to be
                    // longer than the file
                    if size == 0 && riff_size == 8 && filelen > 44 {
                        datalen = room;
                    }
                    if datalen > room {
                        datalen = room;
                    }
                    let width = match encoding {
                        Encoding::Pcm(b) | Encoding::Float(b) => u64::from(b.div_ceil(8)),
                    };
                    let block = width * u64::from(channels);
                    return Ok(SoundFile {
                        info: Info {
                            samplerate,
                            channels,
                            frames: datalen / block,
                        },
                        src: Source::Wav(Wav {
                            file: r,
                            data_offset,
                            encoding,
                            block,
                        }),
                        pos: 0,
                    });
                }
                _ => {
                    let skip = u64::from(size) + u64::from(size & 1);
                    r.seek_relative(skip as i64)
                        .map_err(|e| os_error(&e, path))?;
                    pos += skip;
                }
            }
        }
    }

    /// `f.seek(frame)`: LibsndfileError past the end, as libsndfile refuses it.
    pub fn seek(&mut self, frame: u64) -> Result<()> {
        if frame > self.info.frames {
            return Err(PyError::new(
                "LibsndfileError",
                "Internal psf_fseek() failed.",
            ));
        }
        self.pos = frame;
        if let Source::Wav(w) = &mut self.src {
            w.file
                .seek(SeekFrom::Start(w.data_offset + frame * w.block))
                .map_err(|_| PyError::new("LibsndfileError", "Internal psf_fseek() failed."))?;
        }
        Ok(())
    }

    /// `soundfile`'s `_check_frames`: what's asked, or what's left when that's more (or negative).
    fn available(&self, frames: i64) -> u64 {
        let left = self.info.frames - self.pos;
        if frames < 0 || frames as u64 > left {
            left
        } else {
            frames as u64
        }
    }

    fn raw(&mut self, frames: u64) -> Result<Vec<u8>> {
        let Source::Wav(w) = &mut self.src else {
            return Ok(Vec::new());
        };
        let mut buf = vec![0u8; (frames * w.block) as usize];
        let mut got = 0;
        while got < buf.len() {
            match w.file.read(&mut buf[got..]) {
                Ok(0) => break,
                Ok(n) => got += n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(_) => {
                    return Err(PyError::new(
                        "LibsndfileError",
                        "Internal psf_fread() failed.",
                    ));
                }
            }
        }
        buf.truncate(got - got % w.block as usize);
        self.pos += (buf.len() as u64) / w.block;
        Ok(buf)
    }

    /// `f.read(frames, dtype="float32")`: interleaved samples (frames < 0: to the end), libsndfile's
    /// conversions: integers over 2^(bits-1) (unsigned 8-bit about 128), floats as they are.
    pub fn read_f32(&mut self, frames: i64) -> Result<Vec<f32>> {
        let n = self.available(frames);
        if let Source::Decoded(ch) = &self.src {
            let out = interleave(ch, self.pos, n);
            self.pos += n;
            return Ok(out);
        }
        let Source::Wav(w) = &self.src else {
            return Ok(Vec::new());
        };
        let enc = w.encoding;
        let raw = self.raw(n)?;
        Ok(match enc {
            Encoding::Pcm(8) => raw
                .iter()
                .map(|&b| (i32::from(b) - 128) as f32 * (1.0 / 128.0))
                .collect(),
            Encoding::Pcm(16) => raw
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| f32::from(i16::from_le_bytes([c[0], c[1]])) * (1.0 / 32768.0))
                .collect(),
            Encoding::Pcm(24) => raw
                .as_chunks::<3>()
                .0
                .iter()
                .map(|c| {
                    (i32::from_le_bytes([0, c[0], c[1], c[2]]) as f32) * (1.0 / 2_147_483_648.0)
                })
                .collect(),
            Encoding::Pcm(_) => raw
                .as_chunks::<4>()
                .0
                .iter()
                .map(|c| {
                    (i32::from_le_bytes([c[0], c[1], c[2], c[3]]) as f32) * (1.0 / 2_147_483_648.0)
                })
                .collect(),
            Encoding::Float(32) => raw
                .as_chunks::<4>()
                .0
                .iter()
                .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
                .collect(),
            Encoding::Float(_) => raw
                .as_chunks::<8>()
                .0
                .iter()
                .map(|c| {
                    f64::from_le_bytes([c[0], c[1], c[2], c[3], c[4], c[5], c[6], c[7]]) as f32
                })
                .collect(),
        })
    }

    /// `f.read(frames, dtype="int16")`: libsndfile's conversions: 8-bit shifted up, 24 and 32-bit
    /// shifted down (towards minus infinity), floats rounded to the nearest integer without scaling
    /// (libsndfile scales them only when asked, and soundfile doesn't ask). Decoded formats: the integer
    /// sample's top 16 bits.
    pub fn read_i16(&mut self, frames: i64) -> Result<Vec<i16>> {
        let n = self.available(frames);
        if let Source::Decoded(ch) = &self.src {
            let out = interleave(ch, self.pos, n)
                .into_iter()
                .map(|v| (v * 32768.0).floor().clamp(-32768.0, 32767.0) as i16)
                .collect();
            self.pos += n;
            return Ok(out);
        }
        let Source::Wav(w) = &self.src else {
            return Ok(Vec::new());
        };
        let enc = w.encoding;
        let raw = self.raw(n)?;
        Ok(match enc {
            Encoding::Pcm(8) => raw
                .iter()
                .map(|&b| ((i32::from(b) - 128) << 8) as i16)
                .collect(),
            Encoding::Pcm(16) => raw
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| i16::from_le_bytes([c[0], c[1]]))
                .collect(),
            Encoding::Pcm(24) => raw
                .as_chunks::<3>()
                .0
                .iter()
                .map(|c| i16::from_le_bytes([c[1], c[2]]))
                .collect(),
            Encoding::Pcm(_) => raw
                .as_chunks::<4>()
                .0
                .iter()
                .map(|c| i16::from_le_bytes([c[2], c[3]]))
                .collect(),
            Encoding::Float(32) => raw
                .as_chunks::<4>()
                .0
                .iter()
                .map(|c| lrint(f64::from(f32::from_le_bytes([c[0], c[1], c[2], c[3]]))))
                .collect(),
            Encoding::Float(_) => raw
                .as_chunks::<8>()
                .0
                .iter()
                .map(|c| {
                    lrint(f64::from_le_bytes([
                        c[0], c[1], c[2], c[3], c[4], c[5], c[6], c[7],
                    ]))
                })
                .collect(),
        })
    }
}

/// C's `(short) lrintf(x)`: to the nearest integer, ties to even, then the low 16 bits.
fn lrint(x: f64) -> i16 {
    let r = x.round_ties_even();
    if r.is_finite() && r.abs() < 9.0e18 {
        (r as i64) as i16
    } else {
        0
    }
}

fn interleave(ch: &[Vec<f32>], from: u64, n: u64) -> Vec<f32> {
    let mut out = Vec::with_capacity(n as usize * ch.len());
    for i in from..from + n {
        for c in ch {
            out.push(c.get(i as usize).copied().unwrap_or(0.0));
        }
    }
    out
}

/// A WAV file held in memory, as one channel (its channels averaged) and its rate.
pub fn read_wav(bytes: &[u8]) -> Result<(Vec<f32>, u32)> {
    let bad =
        |e: hound::Error| PyError::new("ValueError", format!("the WAV file can't be read: {e}"));
    let mut r = hound::WavReader::new(bytes).map_err(bad)?;
    let spec = r.spec();
    let all: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => r.samples::<f32>().collect::<std::result::Result<_, _>>(),
        hound::SampleFormat::Int => {
            let top = (1u64 << (spec.bits_per_sample.clamp(1, 32) - 1)) as f32;
            r.samples::<i32>()
                .map(|v| v.map(|v| v as f32 / top))
                .collect()
        }
    }
    .map_err(bad)?;
    let n = usize::from(spec.channels.max(1));
    let one = all
        .chunks_exact(n)
        .map(|c| c.iter().sum::<f32>() / n as f32)
        .collect();
    Ok((one, spec.sample_rate))
}

/// `sf.info(path)`.
pub fn info(path: &Path) -> Result<Info> {
    Ok(SoundFile::open(path)?.info)
}

/// soundfile's writing: the format from the file's extension (only WAV here).
fn check_wav(path: &Path) -> Result<()> {
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    if ext == "wav" {
        return Ok(());
    }
    Err(PyError::new(
        "TypeError",
        format!(
            "No format specified and unable to get format from file extension: {}",
            pycompat::str_repr(&path.to_string_lossy())
        ),
    ))
}

/// A 16-bit PCM WAV of these interleaved samples, byte for byte as libsndfile writes it
/// (`sf.write(path, data, sr, subtype="PCM_16")`): the 44-byte header, then the samples.
pub fn write_pcm16(path: &Path, samplerate: u32, channels: u16, samples: &[i16]) -> Result<()> {
    check_wav(path)?;
    let fail = |e: &dyn std::fmt::Display| {
        PyError::new(
            "LibsndfileError",
            format!("Error writing {}: {e}", path.display()),
        )
    };
    if channels <= 2 {
        let spec = hound::WavSpec {
            channels,
            sample_rate: samplerate,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut w = hound::WavWriter::create(path, spec).map_err(|e| fail(&e))?;
        for &v in samples {
            w.write_sample(v).map_err(|e| fail(&e))?;
        }
        return w.finalize().map_err(|e| fail(&e));
    }
    // libsndfile's plain PCMWAVEFORMAT header for any channel count
    let data = samples.len() as u64 * 2;
    let block = u32::from(channels) * 2;
    let mut out =
        std::io::BufWriter::new(std::fs::File::create(path).map_err(|e| os_error(&e, path))?);
    let mut head = Vec::with_capacity(44);
    head.extend_from_slice(b"RIFF");
    head.extend_from_slice(&((36 + data) as u32).to_le_bytes());
    head.extend_from_slice(b"WAVEfmt ");
    head.extend_from_slice(&16u32.to_le_bytes());
    head.extend_from_slice(&1u16.to_le_bytes());
    head.extend_from_slice(&channels.to_le_bytes());
    head.extend_from_slice(&samplerate.to_le_bytes());
    head.extend_from_slice(&(samplerate * block).to_le_bytes());
    head.extend_from_slice(&(block as u16).to_le_bytes());
    head.extend_from_slice(&16u16.to_le_bytes());
    head.extend_from_slice(b"data");
    head.extend_from_slice(&(data as u32).to_le_bytes());
    out.write_all(&head).map_err(|e| os_error(&e, path))?;
    for &v in samples {
        out.write_all(&v.to_le_bytes())
            .map_err(|e| os_error(&e, path))?;
    }
    out.flush().map_err(|e| os_error(&e, path))
}

/// libsndfile's float to 16-bit conversion when writing: floor(x * 32768), clipped (checked against
/// libsndfile 1.2.2: 0.6 and 1.5 sample steps go down, -0.6 to -1).
pub fn f32_to_pcm16(x: f32) -> i16 {
    (x * 32768.0).floor().clamp(-32768.0, 32767.0) as i16
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_written_wav_reads_back() {
        let dir = std::env::temp_dir().join(format!("pytts_audio_sound_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let p = dir.join("a.wav");
        assert!(write_pcm16(&p, 16000, 1, &[1, 2, 3]).is_ok());
        let bytes = std::fs::read(&p).unwrap_or_default();
        assert_eq!(bytes.len(), 50);
        assert_eq!(&bytes[..4], b"RIFF");
        assert_eq!(u32_at(&bytes, 4), 42);
        let mut f = SoundFile::open(&p).unwrap_or_else(|_| unreachable!());
        assert_eq!(f.info.frames, 3);
        assert_eq!(f.read_i16(-1).unwrap_or_default(), vec![1, 2, 3]);
        let q = dir.join("b.wav");
        assert!(write_pcm16(&q, 8000, 3, &[1, 2, 3, 4, 5, 6]).is_ok());
        let mut g = SoundFile::open(&q).unwrap_or_else(|_| unreachable!());
        assert_eq!((g.info.channels, g.info.frames), (3, 2));
        g.seek(1).unwrap_or_default();
        assert_eq!(g.read_i16(5).unwrap_or_default(), vec![4, 5, 6]);
        assert!(write_pcm16(&dir.join("c.flac"), 8000, 1, &[]).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn floats_go_down_to_16_bits() {
        assert_eq!(f32_to_pcm16(0.6 / 32768.0), 0);
        assert_eq!(f32_to_pcm16(-0.6 / 32768.0), -1);
        assert_eq!(f32_to_pcm16(1.5), 32767);
        assert_eq!(lrint(1.5), 2);
        assert_eq!(lrint(-2.5), -2);
    }
}
