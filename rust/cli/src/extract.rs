//! `pytts extract` (commands.py): each speaker's turns cut from a recording (with a little around each,
//! faded in and out) and written as one FLAC per speaker. The recording is decoded by ffmpeg at 48 kHz,
//! mono, 16-bit; the samples go through the same float steps as the original's (soundfile reads 16-bit
//! as s / 32768, numpy fades in float32, libsndfile writes back with clipping on: x * 32768, rounded to
//! even), so the FLACs hold the original's samples; the encoder is flacenc (pure Rust, lossless).

use std::path::Path;

use fusion_config::PyError;
use fusion_config::path::PurePath;
use pycompat::argparse::{Kind, Opts, Type};
use pycompat::{Dict, Py};

use crate::common::{self as C, Ctx, Done, Fail, arg, d, get, s, text};

/// The recording decoded at this rate, mono.
const SR: usize = 48_000;

/// The dicts of a list in the media document (speakers, turns).
fn dicts_of(doc: &Dict, k: &str) -> Vec<Dict> {
    match doc.get_str(k) {
        Some(Py::List(v)) => v
            .iter()
            .filter_map(|x| match x {
                Py::Dict(x) => Some(x.clone()),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// A number from the catalogue as Python takes it into float arithmetic (None: a TypeError, as `-` raises).
fn num(v: &Py, op: &str, other: &str) -> Result<f64, Fail> {
    match v {
        Py::Int(n) => Ok(pycompat::int_to_f64(n)),
        Py::Float(x) => Ok(*x),
        Py::Bool(b) => Ok(f64::from(u8::from(*b))),
        v => Err(Fail::Error(PyError::new(
            "TypeError",
            format!(
                "unsupported operand type(s) for {op}: '{}' and '{other}'",
                v.type_name()
            ),
        ))),
    }
}

/// `int(x)` of a float: towards zero (NaN and infinities as Python refuses them).
fn int_of(x: f64) -> Result<i64, Fail> {
    if x.is_nan() {
        return Err(Fail::Error(PyError::new(
            "ValueError",
            "cannot convert float NaN to integer",
        )));
    }
    if x.is_infinite() {
        return Err(Fail::Error(PyError::new(
            "OverflowError",
            "cannot convert float infinity to integer",
        )));
    }
    Ok(x.trunc() as i64)
}

/// `x[a:b]`'s bounds as Python slices: negative ends count from the end, both clamped to the length.
fn slice(len: usize, a: i64, b: i64) -> (usize, usize) {
    let n = len as i64;
    let fix = |i: i64| if i < 0 { (i + n).max(0) } else { i.min(n) };
    let (a, b) = (fix(a), fix(b));
    (a as usize, b.max(a) as usize)
}

/// `np.linspace(start, stop, n, dtype=np.float32)` for 0 -> 1 or 1 -> 0: worked in float64
/// (`arange(n) * step + start`, the last one `stop`), then float32.
fn linspace(start: f64, stop: f64, n: usize) -> Vec<f32> {
    if n == 0 {
        return Vec::new();
    }
    if n == 1 {
        return vec![start as f32];
    }
    let step = (stop - start) / (n - 1) as f64;
    let mut out: Vec<f32> = (0..n).map(|i| (i as f64 * step + start) as f32).collect();
    out[n - 1] = stop as f32;
    out
}

/// libsndfile's float -> 16-bit with clipping (soundfile turns clipping on): `x * 0x8000`, the ends
/// clipped, else rounded to even (lrintf).
fn to_pcm16(x: f32) -> i32 {
    let v = x * 32768.0f32;
    if v >= 32767.0 {
        32767
    } else if v <= -32768.0 {
        -32768
    } else {
        v.round_ties_even() as i32
    }
}

/// `re.sub(r'[^A-Za-z0-9_-]+', '_', name)`.
fn safe_tag(name: &str) -> String {
    let mut out = String::new();
    let mut in_run = false;
    for c in name.chars() {
        if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
            out.push(c);
            in_run = false;
        } else if !in_run {
            out.push('_');
            in_run = true;
        }
    }
    out
}

/// `sf.write(path, samples, sr, format="FLAC")` (16-bit, mono) with flacenc.
fn write_flac(path: &str, samples: &[i32], rate: usize) -> Result<(), Fail> {
    use flacenc::component::BitRepr;
    use flacenc::error::Verify;
    let failed = |what: &str, e: &dyn std::fmt::Debug| {
        Fail::Error(PyError::new(
            "soundfile.LibsndfileError",
            format!("Error writing {}: {what}: {e:?}", pycompat::str_repr(path)),
        ))
    };
    let config = flacenc::config::Encoder::default()
        .into_verified()
        .map_err(|e| failed("flac config", &e))?;
    let source = flacenc::source::MemSource::from_samples(samples, 1, 16, rate);
    let stream = flacenc::encode_with_fixed_block_size(&config, source, config.block_size)
        .map_err(|e| failed("flac encode", &e))?;
    let mut sink = flacenc::bitsink::ByteSink::new();
    stream
        .write(&mut sink)
        .map_err(|e| failed("flac write", &e))?;
    let mut bytes = sink.as_slice().to_vec();
    // a fixed block size says min == max in STREAMINFO (flacenc records the short last block as the
    // minimum, which some decoders take for a variable block size): bytes 8..10 are min, 10..12 max
    if bytes.len() >= 12 {
        bytes[8] = bytes[10];
        bytes[9] = bytes[11];
    }
    std::fs::write(path, &bytes).map_err(|e| fusion_config::path::os_error(&e, path).into())
}

/// A temporary folder (`tempfile.TemporaryDirectory`), removed when dropped.
pub(crate) struct Tmp(pub std::path::PathBuf);

impl Tmp {
    pub(crate) fn new(prefix: &str) -> Result<Tmp, Fail> {
        Ok(Tmp(fusion_reads::files_api::mkdtemp(prefix)?))
    }
}

impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// `sf.read(wav, dtype="float32")` of ffmpeg's 16-bit mono WAV, kept as the 16-bit samples (the floats
/// are these over 32768).
fn read_pcm16(wav: &Path) -> Result<Vec<i16>, Fail> {
    let mut f = fusion_audio::sound::SoundFile::open(wav)?;
    let ch = usize::from(f.info.channels.max(1));
    let x = f.read_i16(-1)?;
    if ch == 1 {
        return Ok(x);
    }
    // (ffmpeg was asked for one channel: the first of each frame, should it give more)
    Ok(x.chunks(ch).map(|frame| frame[0]).collect())
}

pub fn extract(ctx: &Ctx, argv: &[String]) -> Done {
    let mut p = C::parser(
        "extract",
        "Write each speaker's turns from a recording as its own audio file.",
    );
    p.add(&["path"], Opts::new());
    p.add(
        &["--speaker"],
        Opts::new()
            .kind(Kind::Append)
            .help("label (S1) or named voice; repeat (default: all)"),
    );
    p.add(
        &["--out"],
        Opts::new().help("folder (default: <file>.speakers/ next to the file)"),
    );
    p.add(
        &["--pad"],
        Opts::new()
            .typ(Type::Float)
            .default_value(Py::Float(0.15))
            .help("seconds kept around each turn"),
    );
    let ns = C::parse(&p, argv, ctx)?;
    let cfg = C::settings(ctx, &ns, &[])?;
    let path = text(&ns, "path");
    let doc = crate::catalogue::media_doc(ctx, &cfg, &path)?;
    let turns = dicts_of(&doc, "turns");
    if turns.is_empty() {
        return Err(Fail::System(format!(
            "no speaker turns for {path} (run Fusion with diarize on, or --backfill-voices)"
        )));
    }
    // {label: voice} (None when unnamed)
    let mut names = Dict::new();
    for sp in dicts_of(&doc, "speakers") {
        names.insert(get(&sp, "label").clone(), get(&sp, "voice").clone());
    }
    let wanted: Vec<String> = match arg(&ns, "speaker") {
        Py::List(v) => v.iter().map(Py::to_str).collect(),
        _ => Vec::new(),
    };
    let mut labels: Vec<Py> = Vec::new();
    for t in &turns {
        let l = get(t, "label").clone();
        if labels.contains(&l) {
            continue;
        }
        let voice = names.get(&l).cloned().unwrap_or(Py::None);
        if wanted.is_empty()
            || wanted.contains(&l.to_str())
            || (voice.truthy() && wanted.contains(&voice.to_str()))
        {
            labels.push(l);
        }
    }
    if labels.is_empty() {
        let mut asked: Vec<String> = wanted.clone();
        asked.sort();
        asked.dedup();
        let mut has: Vec<String> = Vec::new();
        for (k, v) in names.iter() {
            for x in [k, v] {
                if !matches!(x, Py::None) && !has.contains(&x.to_str()) {
                    has.push(x.to_str());
                }
            }
        }
        has.sort();
        let list = |v: Vec<String>| Py::List(v.into_iter().map(s).collect()).repr();
        return Err(Fail::System(format!(
            "no speaker matching {}; this file has {}",
            list(asked),
            list(has)
        )));
    }
    let src = PurePath::new(&path).expanduser(&ctx.env)?;
    let out_dir = match arg(&ns, "out") {
        v if v.truthy() => PurePath::new(&v.to_str()).expanduser(&ctx.env)?,
        _ => src.with_name(&format!("{}.speakers", src.name()))?,
    };
    let out_text = out_dir.to_string();
    std::fs::create_dir_all(&out_text).map_err(|e| fusion_config::path::os_error(&e, &out_text))?;
    let x = {
        let t = Tmp::new("pytts_x_")?;
        let mut media = std::path::PathBuf::from(src.to_string());
        if pycompat::lower(src.suffix()) == ".whisper" {
            media = fusion_reads::audio::extract_whisper_audio(&media, &t.0)?;
        }
        let wav = t.0.join("full.wav");
        let ff =
            fusion_audio::need_ffmpeg(&fusion_reads::py::str_or_empty(cfg.get("ffmpeg_path")))?;
        let cmd: Vec<String> = [
            ff.as_str(),
            "-nostdin",
            "-hide_banner",
            "-y",
            "-v",
            "error",
            "-i",
            &media.to_string_lossy(),
            "-vn",
            "-ar",
            &SR.to_string(),
            "-ac",
            "1",
            "-c:a",
            "pcm_s16le",
            &wav.to_string_lossy(),
        ]
        .iter()
        .map(|a| a.to_string())
        .collect();
        fusion_audio::run(&cmd, true)?;
        read_pcm16(&wav)?
    };
    let pad = match arg(&ns, "pad") {
        Py::Float(p) => *p,
        other => num(other, "-", "float")?,
    };
    let fade = (0.01 * SR as f64) as usize;
    let fade_in = linspace(0.0, 1.0, fade);
    let fade_out = linspace(1.0, 0.0, fade);
    let total = x.len() as f64 / SR as f64;
    let mut written: Vec<Py> = Vec::new();
    for lab in &labels {
        let mut samples: Vec<i32> = Vec::new();
        let mut kept = 0usize;
        let mut pieces = 0usize;
        for tr in turns.iter().filter(|t| get(t, "label") == lab) {
            let t0 = num(get(tr, "t0"), "-", "float")? - pad;
            let t1 = num(get(tr, "t1"), "+", "float")? + pad;
            let lo = int_of(if 0.0 < t0 { t0 } else { 0.0 } * SR as f64)?;
            let hi = int_of(if t1 < total { t1 } else { total } * SR as f64)?;
            let (a, b) = slice(x.len(), lo, hi);
            let mut seg: Vec<f32> = x[a..b].iter().map(|v| f32::from(*v) / 32768.0).collect();
            if seg.len() > 2 * fade {
                let n = seg.len();
                for (v, k) in seg[..fade].iter_mut().zip(&fade_in) {
                    *v *= *k;
                }
                for (v, k) in seg[n - fade..].iter_mut().zip(&fade_out) {
                    *v *= *k;
                }
            }
            kept += seg.len();
            pieces += 1;
            samples.extend(seg.into_iter().map(to_pcm16));
        }
        if pieces == 0 {
            continue;
        }
        let voice = names.get(lab).cloned().unwrap_or(Py::None);
        let tag = if voice.truthy() {
            format!("{}.{}", lab.to_str(), safe_tag(&voice.to_str()))
        } else {
            lab.to_str()
        };
        let dest = out_dir
            .join(&format!("{}.{tag}.flac", src.stem()))
            .to_string();
        write_flac(&dest, &samples, SR)?;
        written.push(Py::Dict(d(vec![
            ("speaker", lab.clone()),
            ("voice", voice),
            ("file", s(&dest)),
            (
                "seconds",
                Py::Float(pycompat::round_float(kept as f64 / SR as f64, 1)),
            ),
        ])));
    }
    let lines: Vec<String> = written
        .iter()
        .map(|w| {
            let secs = match w {
                Py::Dict(w) => fusion_reads::py::number(get(w, "seconds")).unwrap_or(0.0),
                _ => 0.0,
            };
            let file = match w {
                Py::Dict(w) => get(w, "file").to_str(),
                _ => String::new(),
            };
            format!("{secs:7.1}s  {file}")
        })
        .collect();
    C::out(&ns, &Py::List(written), &lines.join("\n"));
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fades_are_numpys_linspace() {
        let up = linspace(0.0, 1.0, 480);
        assert_eq!((up[0], up[479]), (0.0, 1.0));
        assert_eq!(up[1], (1.0f64 / 479.0) as f32);
        let down = linspace(1.0, 0.0, 480);
        assert_eq!((down[0], down[479]), (1.0, 0.0));
        assert_eq!(down[1], (1.0f64 * (-1.0 / 479.0) + 1.0) as f32);
    }

    #[test]
    fn samples_go_back_as_libsndfile_writes_them() {
        for s in [-32768i32, -1, 0, 1, 12345, 32767] {
            assert_eq!(to_pcm16(s as f32 / 32768.0), s);
        }
        assert_eq!(to_pcm16(0.5 / 32768.0), 0);
        assert_eq!(to_pcm16(1.5 / 32768.0), 2);
        assert_eq!(to_pcm16(2.0), 32767);
        assert_eq!(to_pcm16(-2.0), -32768);
    }

    #[test]
    fn tags_and_slices() {
        assert_eq!(safe_tag("Ali Khan (2)"), "Ali_Khan_2_");
        assert_eq!(safe_tag("a-b_c"), "a-b_c");
        assert_eq!(slice(10, 2, 5), (2, 5));
        assert_eq!(slice(10, 5, 2), (5, 5));
        assert_eq!(slice(10, 0, -3), (0, 7));
        assert_eq!(slice(10, 12, 20), (10, 10));
    }
}
