//! Hearing a voice (listen.py): a short sample of a speaker (or a named voice) cut from the
//! original recording. The sample's sound is NumPy's and libsndfile's: float32 pieces faded in
//! and out, short gaps between, scaled under 0.9 and written as 16-bit WAV (`pcm16`: libsndfile
//! 1.2.2 writes floor(x * 32768 + 2^-17), clipped: checked against it on 1,500,000 samples, the
//! ones a hair under a whole number among them).

use std::path::Path;

use fusion_catalogue::Store;
use fusion_config::{PyError, Result};
use pycompat::{Dict, Py};

use crate::db::at;

pub const SAMPLE_RATE: usize = 24000;
pub const GAP_S: f64 = 0.3;

pub type Turn = (f64, f64);

/// Python's `<` on floats as a sort order (equal for what compares equal, -0.0 and 0.0 too).
fn cmp(a: f64, b: f64) -> std::cmp::Ordering {
    a.partial_cmp(&b).unwrap_or(std::cmp::Ordering::Equal)
}

fn by_length(turns: &[Turn]) -> Vec<Turn> {
    let mut t = turns.to_vec();
    t.sort_by(|x, y| cmp(x.0 - x.1, y.0 - y.1));
    t
}

fn in_order(mut t: Vec<Turn>) -> Vec<Turn> {
    t.sort_by(|x, y| cmp(x.0, y.0).then(cmp(x.1, y.1)));
    t
}

/// The longest turns, up to `seconds` in total (the last one trimmed), back in time order.
pub fn pick_turns(turns: &[Turn], seconds: f64) -> Vec<Turn> {
    let (mut chosen, mut total) = (Vec::new(), 0.0);
    for (a, b) in by_length(turns) {
        if total >= seconds {
            break;
        }
        let take = if seconds - total < b - a {
            seconds - total
        } else {
            b - a
        };
        if take >= 0.5 {
            chosen.push((a, a + take));
            total += take;
        }
    }
    in_order(chosen)
}

/// All of a speaker's speech as consecutive samples of about `seconds`: the longest turns first,
/// long turns split; each sample in time order. Every turn lands in exactly one sample.
pub fn chunks(turns: &[Turn], seconds: f64) -> Vec<Vec<Turn>> {
    let mut pieces = Vec::new();
    for (mut a, b) in by_length(turns) {
        while b - a >= 0.5 {
            let end = if a + seconds < b { a + seconds } else { b };
            pieces.push((a, end));
            a += seconds;
        }
    }
    let mut out = Vec::new();
    let (mut cur, mut total) = (Vec::new(), 0.0);
    for (a, b) in pieces {
        cur.push((a, b));
        total += b - a;
        if total >= seconds * 0.8 {
            out.push(in_order(std::mem::take(&mut cur)));
            total = 0.0;
        }
    }
    if !cur.is_empty() {
        out.push(in_order(cur));
    }
    out
}

/// What a reference plays: its speaker row and stored turns.
pub struct Source {
    pub speaker: Dict,
    pub turns: Vec<Turn>,
}

/// Samples for a speaker (its own, in order) or a voice (round-robin over its speakers, so the
/// next sample is usually another recording).
pub fn plan(sources: &[Source], seconds: f64) -> Vec<(Dict, Vec<Turn>)> {
    let per: Vec<Vec<Vec<Turn>>> = sources.iter().map(|s| chunks(&s.turns, seconds)).collect();
    let most = per.iter().map(Vec::len).max().unwrap_or(0);
    let mut out = Vec::new();
    for i in 0..most {
        for (s, p) in sources.iter().zip(&per) {
            if let Some(c) = p.get(i) {
                out.push((s.speaker.clone(), c.clone()));
            }
        }
    }
    out
}

/// A speaker (id or path:S1) -> that speaker; a voice name -> each of its speakers, most audio
/// first. LookupError when none has stored turns.
pub fn sources(st: &Store, reference: &str) -> Result<Vec<Source>> {
    let mut rows: Vec<Option<Dict>> = Vec::new();
    let path_part = reference.rfind(':').map(|i| &reference[..i]);
    if pycompat::str_is_digit(reference) {
        let id = pycompat::int_from_str(reference).map_err(|e| PyError::new("ValueError", e))?;
        rows.push(st.speaker_by_id(&Py::Int(id))?);
    } else if let Some(p) = path_part
        && std::path::Path::new(&fusion_config::path::expanduser(
            if p.is_empty() { "." } else { p },
            &fusion_config::env::Env::process(),
        ))
        .exists()
    {
        if let Some(row) = st.speaker(reference)? {
            rows.push(st.speaker_by_id(at(&row, "id"))?);
        }
    } else {
        let mut found = st.speakers(&Py::None, &Py::None, &crate::py::s(reference))?;
        let secs = |r: &Dict| {
            if at(r, "seconds").truthy() {
                crate::py::number(at(r, "seconds")).unwrap_or(0.0)
            } else {
                0.0
            }
        };
        found.sort_by(|a, b| cmp(-secs(a), -secs(b)));
        for r in &found {
            rows.push(st.speaker_by_id(at(r, "id"))?);
        }
    }
    let mut out = Vec::new();
    for sp in rows.into_iter().flatten() {
        let turns: Vec<Turn> = st
            .turns(at(&sp, "media_id"), at(&sp, "label"))?
            .iter()
            .map(|t| {
                (
                    crate::py::number(at(t, "t0")).unwrap_or(f64::NAN),
                    crate::py::number(at(t, "t1")).unwrap_or(f64::NAN),
                )
            })
            .collect();
        if !turns.is_empty() {
            out.push(Source { speaker: sp, turns });
        }
    }
    if out.is_empty() {
        return Err(crate::db::lookup_error(format!(
            "no speaker or named voice {} with stored turns (fusion voices lists them)",
            pycompat::str_repr(reference)
        )));
    }
    Ok(out)
}

/// `hash(tuple(turns))`.
pub fn turns_hash(turns: &[Turn]) -> i64 {
    let lanes: Vec<i64> = turns
        .iter()
        .map(|(a, b)| {
            pycompat::hash::tuple(&[pycompat::hash::float(*a), pycompat::hash::float(*b)])
        })
        .collect();
    pycompat::hash::tuple(&lanes)
}

/// `np.linspace(start, stop, num, dtype=np.float32)` for 0 -> 1 or 1 -> 0.
fn linspace(start: f64, stop: f64, num: usize) -> Vec<f32> {
    if num == 0 {
        return Vec::new();
    }
    let delta = stop - start;
    let mut y: Vec<f64> = if num > 1 {
        let step = delta / (num - 1) as f64;
        (0..num).map(|i| i as f64 * step + start).collect()
    } else {
        vec![0.0 * delta + start]
    };
    if num > 1 {
        y[num - 1] = stop;
    }
    y.into_iter().map(|v| v as f32).collect()
}

/// A float sample as libsndfile (1.2.2, soundfile's wheel) writes it into a 16-bit WAV: times
/// 32768 in float32, then down to the whole number below, but for a value less than 2^-17 under
/// a whole number, which becomes that number; clipped.
pub fn pcm16(x: f32) -> i16 {
    let scaled = f64::from(x * 32768.0);
    (scaled + 1.0 / 131_072.0).floor().clamp(-32768.0, 32767.0) as i16
}

/// A WAV of 16-bit mono samples as libsndfile writes it (44-byte header).
fn wav16(samples: &[i16], rate: u32) -> Vec<u8> {
    let data = (samples.len() * 2) as u32;
    let mut out = Vec::with_capacity(44 + data as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&(rate * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data.to_le_bytes());
    for s in samples {
        out.extend_from_slice(&s.to_le_bytes());
    }
    out
}

/// Seconds `a..b` of the media as one channel, by ffmpeg; nothing when it can't be read there.
fn cut(ffmpeg: &str, src: &Path, a: f64, b: f64) -> Result<Vec<f32>> {
    let out = std::process::Command::new(ffmpeg)
        .args(["-nostdin", "-v", "error", "-ss", &format!("{a:.3}")])
        .args(["-t", &format!("{:.3}", b - a), "-i"])
        .arg(src)
        .args(["-vn", "-ac", "1", "-ar", &SAMPLE_RATE.to_string()])
        .args(["-f", "f32le", "-"])
        .env("PATH", crate::tools::path())
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| fusion_config::path::os_error(&e, ffmpeg))?;
    if !out.status.success() {
        return Ok(Vec::new());
    }
    Ok(out
        .stdout
        .as_chunks::<4>()
        .0
        .iter()
        .map(|b| f32::from_le_bytes(*b))
        .collect())
}

/// `make_sample(media, turns, out_wav, seconds, exact)`: the turns (the longest up to `seconds`,
/// or exactly these) cut out of the media, seeking per turn, into one WAV with short gaps between
/// them. Returns its length in seconds. With no `ffmpeg` (empty), the sound is read in the program.
pub fn make_sample(
    ffmpeg: &str,
    media: &str,
    turns: &[Turn],
    out_wav: &Path,
    seconds: f64,
    exact: bool,
) -> Result<f64> {
    let tmp = crate::files_api::mkdtemp("pytts_l_")?;
    let done = (|| {
        let served = crate::vault::served(media)?;
        let mut src = std::path::PathBuf::from(served.source());
        if fusion_config::path::PurePath::new(media)
            .suffix()
            .to_lowercase()
            == ".whisper"
        {
            src = crate::audio::extract_whisper_audio(&src, &tmp)?;
        }
        let order = if exact {
            in_order(turns.to_vec())
        } else {
            pick_turns(turns, seconds)
        };
        let gap = (GAP_S * SAMPLE_RATE as f64) as usize;
        let mut pieces: Vec<Vec<f32>> = Vec::new();
        // no ffmpeg named: read in the program
        let here = if ffmpeg.is_empty() {
            crate::decode::parts(&src, SAMPLE_RATE as u32, &order)?
        } else {
            Vec::new()
        };
        for (k, (a, b)) in order.into_iter().enumerate() {
            let mut x = match here.get(k) {
                Some(x) => x.clone(),
                None => cut(ffmpeg, &src, a, b)?,
            };
            if x.is_empty() {
                continue;
            }
            let fade = (x.len() / 2).min((0.01 * SAMPLE_RATE as f64) as usize);
            if fade > 0 {
                let n = x.len();
                for (v, g) in x[..fade].iter_mut().zip(linspace(0.0, 1.0, fade)) {
                    *v *= g;
                }
                for (v, g) in x[n - fade..].iter_mut().zip(linspace(1.0, 0.0, fade)) {
                    *v *= g;
                }
            }
            pieces.push(x);
            pieces.push(vec![0.0; gap]);
        }
        if pieces.is_empty() {
            return Err(PyError::new(
                "RuntimeError",
                format!("couldn't cut any audio from {media}"),
            ));
        }
        pieces.pop();
        let y: Vec<f32> = pieces.concat();
        let peak = f64::from(y.iter().fold(0f32, |m, v| m.max(v.abs())));
        let peak = if peak == 0.0 { 1.0 } else { peak };
        let scale = (0.9 / peak).min(1.0) as f32;
        let samples: Vec<i16> = y.iter().map(|v| pcm16(v * scale)).collect();
        fusion_crypt::door::put(out_wav, wav16(&samples, SAMPLE_RATE as u32))
            .map_err(|e| fusion_config::path::os_error(&e, &out_wav.to_string_lossy()))?;
        Ok(y.len() as f64 / SAMPLE_RATE as f64)
    })();
    let _ = std::fs::remove_dir_all(&tmp);
    done
}

/// `title(sp)`: voice · label · file name.
pub fn title(sp: &Dict) -> String {
    let voice = if at(sp, "voice").truthy() {
        format!("{} · ", at(sp, "voice").to_str())
    } else {
        String::new()
    };
    format!(
        "{voice}{} · {}",
        at(sp, "label").to_str(),
        fusion_config::path::PurePath::new(&at(sp, "path").to_str()).name()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn samples_planned_as_python_plans_them() {
        assert_eq!(
            chunks(&[(0.0, 30.0)], 12.0),
            vec![vec![(0.0, 12.0)], vec![(12.0, 24.0)], vec![(24.0, 30.0)]]
        );
        assert_eq!(
            pick_turns(&[(0.0, 3.0), (5.0, 15.0), (20.0, 20.2)], 12.0),
            vec![(0.0, 2.0), (5.0, 15.0)]
        );
        assert_eq!(linspace(0.0, 1.0, 3), vec![0.0, 0.5, 1.0]);
        assert_eq!(linspace(1.0, 0.0, 1), vec![1.0]);
        // soundfile.write(..., subtype="PCM_16") of these (as float32)
        assert_eq!(pcm16(-19.4 / 32768.0), -20);
        assert_eq!(pcm16(19.6 / 32768.0), 19);
        let hair = 1.0 / 131_072.0; // (2^-17: one float32 step under 128)
        assert_eq!(pcm16((85.0 - hair) / 32768.0), 85);
        assert_eq!(pcm16((-116.0 - hair) / 32768.0), -116);
        assert_eq!(pcm16((-19.0 - hair) / 32768.0), -19);
        assert_eq!(pcm16((-19.0 - 2.0 * hair) / 32768.0), -20);
        assert_eq!((pcm16(1.5), pcm16(-1.5)), (32767, -32768));
        // python3.11 -c "print(hash(((0.5, 1.25),)))"
        assert_eq!(turns_hash(&[(0.5, 1.25)]), 8_755_598_671_763_990_941);
    }
}
