//! WAV in and out: the web app records 16 kHz mono 16-bit PCM; replies go back as 16-bit PCM.

/// A WAV file's samples, mixed down to mono, as floats in -1..1, and its sample rate.
pub fn decode(bytes: &[u8]) -> Result<(Vec<f32>, u32), String> {
    let bad = |why: &str| format!("The recording isn't a WAV file Fusion can read: {why}.");
    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err(bad("it has no RIFF/WAVE header"));
    }
    let mut at = 12;
    let mut fmt: Option<(u16, u16, u32, u16)> = None;
    while at + 8 <= bytes.len() {
        let id = &bytes[at..at + 4];
        let len = u32::from_le_bytes([bytes[at + 4], bytes[at + 5], bytes[at + 6], bytes[at + 7]])
            as usize;
        let body_start = at + 8;
        let body_end = body_start.saturating_add(len).min(bytes.len());
        let body = &bytes[body_start..body_end];
        if id == b"fmt " {
            if body.len() < 16 {
                return Err(bad("its format chunk is short"));
            }
            let le16 = |i: usize| u16::from_le_bytes([body[i], body[i + 1]]);
            let rate = u32::from_le_bytes([body[4], body[5], body[6], body[7]]);
            fmt = Some((le16(0), le16(2), rate, le16(14)));
        } else if id == b"data" {
            let Some((format, channels, rate, bits)) = fmt else {
                return Err(bad("its data comes before its format"));
            };
            if channels == 0 || rate == 0 {
                return Err(bad("it has no channels or no sample rate"));
            }
            let ch = usize::from(channels);
            let samples: Vec<f32> = match (format, bits) {
                (1, 16) => body
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|b| f32::from(i16::from_le_bytes(*b)) / 32768.0)
                    .collect(),
                (3, 32) => body
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|b| f32::from_le_bytes(*b))
                    .collect(),
                _ => return Err(bad("only 16-bit PCM and 32-bit float are read")),
            };
            let mono = samples
                .chunks_exact(ch)
                .map(|f| f.iter().sum::<f32>() / ch as f32)
                .collect();
            return Ok((mono, rate));
        }
        // chunks are padded to an even length
        at = body_start.saturating_add(len).saturating_add(len & 1);
    }
    Err(bad("it has no audio data"))
}

/// Mono float samples as a 16-bit PCM WAV file.
pub fn encode(samples: &[f32], rate: u32) -> Vec<u8> {
    encode_in(samples, rate, 1)
}

/// Float samples as a 16-bit PCM WAV file, those of its `channels` in turn (left, right, left...).
pub fn encode_in(samples: &[f32], rate: u32, channels: u16) -> Vec<u8> {
    let data_len = (samples.len() * 2) as u32;
    let mut out = Vec::with_capacity(44 + samples.len() * 2);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&channels.to_le_bytes());
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&(rate * 2 * u32::from(channels)).to_le_bytes());
    out.extend_from_slice(&(2 * channels).to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for s in samples {
        let v = (s.clamp(-1.0, 1.0) * 32767.0).round() as i16;
        out.extend_from_slice(&v.to_le_bytes());
    }
    out
}

/// What's written into the file of speech a model made; `own`: in a copy of the person's own voice.
pub fn made_by(own: bool) -> &'static str {
    if own {
        "Made by AI with Fusion, in a copied voice"
    } else {
        "Made by AI with Fusion"
    }
}

/// [`encode_in`] for sound a model made: the file says so (`by`, [`made_by`] for speech, a comment any player shows).
pub fn encode_made(samples: &[f32], rate: u32, channels: u16, by: &str) -> Vec<u8> {
    let mut out = encode_in(samples, rate, channels);
    let mut note = by.as_bytes().to_vec();
    // (it ends with a zero, and is an even length)
    note.resize(note.len() + 2 - note.len() % 2, 0);
    out.extend_from_slice(b"LIST");
    out.extend_from_slice(&(12 + note.len() as u32).to_le_bytes());
    out.extend_from_slice(b"INFOICMT");
    out.extend_from_slice(&(note.len() as u32).to_le_bytes());
    out.extend_from_slice(&note);
    let whole = out.len() as u32 - 8;
    out[4..8].copy_from_slice(&whole.to_le_bytes());
    out
}

/// Plain linear resampling: enough for speech going to whisper (which hears 16 kHz) when a browser couldn't
/// record at 16 kHz itself.
pub fn resample(x: &[f32], from: u32, to: u32) -> Vec<f32> {
    if from == to || x.is_empty() || from == 0 || to == 0 {
        return x.to_vec();
    }
    let n = ((x.len() as u64 * u64::from(to)) / u64::from(from)).max(1) as usize;
    let step = f64::from(from) / f64::from(to);
    (0..n)
        .map(|i| {
            let p = i as f64 * step;
            let j = p.floor() as usize;
            let f = (p - j as f64) as f32;
            let a = x.get(j).copied().unwrap_or(0.0);
            let b = x.get(j + 1).copied().unwrap_or(a);
            a + (b - a) * f
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stereo_wav_reads_back_mixed_down() {
        let w = encode_in(&[0.5, 0.25, -0.5, -0.25], 48_000, 2);
        let (x, rate) = decode(&w).unwrap_or_default();
        assert_eq!(rate, 48_000);
        assert_eq!(x.len(), 2);
        assert!((x[0] - 0.375).abs() < 1e-3 && (x[1] + 0.375).abs() < 1e-3);
    }

    #[test]
    fn made_speech_says_so() {
        let w = encode_made(&[0.5, -0.5, 0.25], 24_000, 1, made_by(true));
        assert_eq!(decode(&w).map(|(x, r)| (x.len(), r)), Ok((3, 24_000)));
        assert_eq!(
            u32::from_le_bytes([w[4], w[5], w[6], w[7]]) as usize,
            w.len() - 8
        );
        let said = made_by(true).as_bytes();
        assert!(w.windows(said.len()).any(|x| x == said));
        assert!(w.len().is_multiple_of(2));
    }

    #[test]
    fn a_wav_reads_back_as_it_was_written() {
        let x: Vec<f32> = (0..1600).map(|i| ((i as f32) / 20.0).sin() * 0.5).collect();
        let w = encode(&x, 16000);
        let (y, rate) = decode(&w).unwrap_or_default();
        assert_eq!(rate, 16000);
        assert_eq!(y.len(), x.len());
        assert!(x.iter().zip(&y).all(|(a, b)| (a - b).abs() < 1e-3));
    }

    #[test]
    fn stereo_is_mixed_down_and_junk_is_refused() {
        let mut w = encode(&[0.0; 4], 8000);
        // turn it into 2 channels of 2 frames: [0.5, -0.5], [0.25, 0.25]
        w[22] = 2;
        let vals: [i16; 4] = [16384, -16384, 8192, 8192];
        for (i, v) in vals.iter().enumerate() {
            w[44 + i * 2..46 + i * 2].copy_from_slice(&v.to_le_bytes());
        }
        let (y, _) = decode(&w).unwrap_or_default();
        assert_eq!(y, vec![0.0, 0.25]);
        assert!(decode(b"not a wav").is_err());
    }

    #[test]
    fn resampling_keeps_the_length_in_proportion() {
        let x = vec![0.1f32; 48000];
        assert_eq!(resample(&x, 48000, 16000).len(), 16000);
        assert_eq!(resample(&x, 16000, 16000).len(), 48000);
    }
}
