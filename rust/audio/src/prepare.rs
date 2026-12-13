//! audio.py's prepare chain: denoise -> noise floor -> silence removal -> level. The filters are ffmpeg's,
//! word for word; these read what ffmpeg prints back (astats' peak levels, silencedetect's silences).

use std::sync::LazyLock;

use fusion_config::{PyError, Result};
use pycompat::Py;
use pycompat::re::{IGNORECASE, Re};

use crate::numpy::{py_max, py_round};

pub const SR: u32 = 16_000;
/// 10 ms; segment boundaries snap to this grid.
pub const FRAME: u32 = 160;
/// Only pauses at least this long are cut.
pub const MIN_SILENCE_S: f64 = 1.5;
/// Speech kept on each side of a cut.
pub const PAD_S: f64 = 0.4;
/// Silence threshold = measured peak noise floor + margin (an int in the original: see [`Num`]).
pub const NOISE_MARGIN_DB: i64 = 4;
pub const THRESH_FLOOR_DB: i64 = -60;
pub const THRESH_CEIL_DB: i64 = -35;
/// afftdn delays its output by exactly 400 samples at 16 kHz; that's trimmed and the tail padded so
/// den/enh stay sample-aligned with the source.
pub const DENOISE: &str = "highpass=f=80,lowpass=f=7600,afftdn=nr=15:nf=-45:tn=1,atrim=start_sample=400,asetpts=N/SR/TB,apad=pad_len=400";
/// speechnorm expands quiet half-cycles up to e x (~+18 dB), which lifts whispers without pumping loud
/// speakers; it runs after denoise so noise isn't lifted with it, and after silence detection because
/// once room tone is lifted nothing reads as silent.
pub const LEVEL: &str = "speechnorm=e=8:r=0.0001:l=1,alimiter=limit=0.95:level=false:latency=1";
/// How far quiet voices are lifted (speechnorm's expansion: normal ~+18 dB, strong ~+24, whisper ~+30).
pub const LIFTS: [(&str, i64); 3] = [("normal", 8), ("strong", 16), ("whisper", 30)];
/// The silence cut: how far above the room's noise a sound must be to count as speech (dB), and the
/// shortest pause cut (s); gentle cuts only long, clearly silent pauses, so whispers stay.
pub const SILENCE: [(&str, Num, f64); 2] = [
    ("normal", Num::Int(NOISE_MARGIN_DB), MIN_SILENCE_S),
    ("gentle", Num::Float(1.5), 3.0),
];
pub const ASTATS: &str = "asetnsamples=n=800:p=0,astats=metadata=1:reset=1:measure_overall=none:measure_perchannel=Peak_level,ametadata=print:key=lavfi.astats.1.Peak_level:file=-";
pub const WHISPER_AUDIO_MEMBER: &str = fusion_reads::audio::WHISPER_AUDIO_MEMBER;

fn compiled(pattern: &str, flags: u32) -> Option<Re> {
    pycompat::re::compile(pattern, flags).ok()
}

/// ffmpeg's words for "this file has no audio to decode" (video-only recordings and the like).
pub static NO_AUDIO: LazyLock<Option<Re>> = LazyLock::new(|| {
    compiled(
        r"does not contain any stream|matches no streams|no audio stream",
        IGNORECASE,
    )
});
/// ffmpeg's words for a file it can't open at all (then `rescue` looks for another way in).
pub static UNREADABLE: LazyLock<Option<Re>> = LazyLock::new(|| {
    compiled(
        r"Invalid data found when processing input|moov atom not found|Error opening input|could not find codec parameters|Failed to read frame size",
        IGNORECASE,
    )
});

/// `A.NO_AUDIO.search(stderr)`.
pub fn no_audio(stderr: &str) -> bool {
    NO_AUDIO
        .as_ref()
        .is_some_and(|re| re.search(stderr).is_some())
}

/// `A.UNREADABLE.search(stderr)`.
pub fn unreadable(stderr: &str) -> bool {
    UNREADABLE
        .as_ref()
        .is_some_and(|re| re.search(stderr).is_some())
}

/// A Python number that may be an int or a float, where the difference shows: `str()` of the
/// silence threshold is `-60` when the clamp lands on the int bound, `-46.0` otherwise.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Num {
    Int(i64),
    Float(f64),
}

impl Num {
    pub fn to_f64(self) -> f64 {
        match self {
            Num::Int(i) => i as f64,
            Num::Float(x) => x,
        }
    }

    pub fn to_py(self) -> Py {
        match self {
            Num::Int(i) => Py::Int(i.into()),
            Num::Float(x) => Py::Float(x),
        }
    }
}

impl std::fmt::Display for Num {
    /// `str(n)`.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Num::Int(i) => write!(f, "{i}"),
            Num::Float(x) => f.write_str(&pycompat::float_repr(*x)),
        }
    }
}

/// `level_filter(lift)`: the -af chain that lifts quiet voices this much (None: off), a limiter after it
/// so nothing clips.
pub fn level_filter(lift: &str) -> Option<String> {
    let e = LIFTS.iter().find(|(k, _)| *k == lift).map(|(_, e)| *e)?;
    (e != 0)
        .then(|| format!("speechnorm=e={e}:r=0.0001:l=1,alimiter=limit=0.95:level=false:latency=1"))
}

/// `auto_lift(floor, speech)`: how much to lift for `level: auto`: whisper when the speech is within
/// 12 dB of the room's noise, strong within 20 (far voices, a phone in a pocket), else normal.
pub fn auto_lift(floor: Option<f64>, speech: Option<f64>) -> &'static str {
    let (Some(floor), Some(speech)) = (floor, speech) else {
        return "normal";
    };
    let gap = speech - floor;
    if gap < 12.0 {
        "whisper"
    } else if gap < 20.0 {
        "strong"
    } else {
        "normal"
    }
}

static PEAK_LEVEL: LazyLock<Option<Re>> =
    LazyLock::new(|| compiled(r"Peak_level=(-?[\d.]+|-inf)", 0));
static SILENCE_START: LazyLock<Option<Re>> =
    LazyLock::new(|| compiled(r"silence_start: (-?[\d.]+)", 0));
static SILENCE_END: LazyLock<Option<Re>> = LazyLock::new(|| compiled(r"silence_end: ([\d.]+)", 0));

fn findall(re: &LazyLock<Option<Re>>, text: &str) -> Result<Vec<String>> {
    let re = re
        .as_ref()
        .ok_or_else(|| PyError::new("RuntimeError", "a pattern of audio.py didn't compile"))?;
    Ok(re
        .findall(text)
        .into_iter()
        .filter_map(|g| g.into_iter().next())
        .collect())
}

/// `float(text)`: ValueError as Python words it.
pub(crate) fn float(text: &str) -> Result<f64> {
    pycompat::float_from_str(text).map_err(|e| PyError::new("ValueError", e))
}

fn peak_levels(stdout: &str) -> Result<Vec<f64>> {
    let mut vals = Vec::new();
    for v in findall(&PEAK_LEVEL, stdout)? {
        if v != "-inf" {
            vals.push(float(&v)?);
        }
    }
    vals.sort_by(f64::total_cmp);
    Ok(vals)
}

/// `speech_level_from_astats(stdout)`: the 90th percentile of 50 ms peak levels ~ how loud the speech
/// is (the noise floor is the 10th).
pub fn speech_level_from_astats(stdout: &str) -> Result<Option<f64>> {
    let vals = peak_levels(stdout)?;
    Ok(vals.get(vals.len() * 9 / 10).copied())
}

/// `noise_floor_from_astats(stdout)`: the 10th percentile of 50 ms peak levels ~ room tone after
/// denoise. Peak, not RMS: silencedetect compares per-sample amplitude, and noise peaks sit 5-10 dB
/// above RMS.
pub fn noise_floor_from_astats(stdout: &str) -> Result<Option<f64>> {
    let vals = peak_levels(stdout)?;
    Ok(vals.get(vals.len() / 10).copied())
}

/// `speech_segments_from_silencedetect(stderr, total)`: speech spans = the complement of the detected
/// silences, keeping PAD_S of speech each side, snapped to the 10 ms grid; spans of 50 ms or less dropped.
pub fn speech_segments_from_silencedetect(stderr: &str, total: f64) -> Result<Vec<(f64, f64)>> {
    let starts: Vec<f64> = findall(&SILENCE_START, stderr)?
        .iter()
        .map(|x| float(x))
        .collect::<Result<_>>()?;
    let mut ends: Vec<f64> = findall(&SILENCE_END, stderr)?
        .iter()
        .map(|x| float(x))
        .collect::<Result<_>>()?;
    while ends.len() < starts.len() {
        ends.push(total); // trailing silence runs to EOF
    }
    let mut segs = Vec::new();
    let mut cur = 0.0;
    for (&s, &e) in starts.iter().zip(&ends) {
        let (s, e) = (py_max(0.0, s + PAD_S), e - PAD_S);
        if s > cur {
            segs.push((cur, s));
        }
        cur = py_max(cur, e);
    }
    if cur < total {
        segs.push((cur, total));
    }
    let snap = |t: f64| -> Result<f64> {
        let grid = py_round(t * f64::from(SR) / f64::from(FRAME))?.saturating_mul(i64::from(FRAME));
        let last = py_round(total * f64::from(SR))?;
        Ok(grid.min(last) as f64 / f64::from(SR))
    };
    let mut out = Vec::new();
    for (a, b) in segs {
        // (the original's order: snap(b) - snap(a) first)
        let sb = snap(b)?;
        let sa = snap(a)?;
        if sb - sa > 0.05 {
            out.push((sa, sb));
        }
    }
    Ok(out)
}

/// `A.SILENCE.get(cut, A.SILENCE["normal"])`: (margin over the noise floor, shortest pause cut).
pub fn silence(cut: &str) -> (Num, f64) {
    let (_, margin, shortest) = SILENCE
        .iter()
        .find(|(k, _, _)| *k == cut)
        .unwrap_or(&SILENCE[0]);
    (*margin, *shortest)
}

/// pipeline.py's `min(max(floor + margin, A.THRESH_FLOOR_DB), A.THRESH_CEIL_DB)`: the silence threshold,
/// an int when the clamp lands on a bound (kept in the catalogue as `silence_threshold_db`).
pub fn silence_threshold(floor: f64, margin: Num) -> Num {
    let v = floor + margin.to_f64();
    let raised = if (THRESH_FLOOR_DB as f64) > v {
        Num::Int(THRESH_FLOOR_DB)
    } else {
        Num::Float(v)
    };
    match raised {
        Num::Float(x) if (THRESH_CEIL_DB as f64) < x => Num::Int(THRESH_CEIL_DB),
        Num::Int(i) if THRESH_CEIL_DB < i => Num::Int(THRESH_CEIL_DB),
        other => other,
    }
}

/// pipeline.py's `f"silencedetect=noise={thresh}dB:d={shortest}"`.
pub fn silencedetect_filter(thresh: Num, shortest: f64) -> String {
    format!(
        "silencedetect=noise={thresh}dB:d={}",
        pycompat::float_repr(shortest)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_and_lifts() {
        assert_eq!(level_filter("off"), None);
        assert_eq!(
            level_filter("strong").as_deref(),
            Some("speechnorm=e=16:r=0.0001:l=1,alimiter=limit=0.95:level=false:latency=1")
        );
        assert_eq!(auto_lift(Some(-60.0), Some(-50.0)), "whisper");
        assert_eq!(auto_lift(Some(-60.0), Some(-45.0)), "strong");
        assert_eq!(auto_lift(None, Some(-45.0)), "normal");
    }

    #[test]
    fn astats_percentiles() {
        let out = "lavfi.astats.1.Peak_level=-20.5\nlavfi.astats.1.Peak_level=-inf\nlavfi.astats.1.Peak_level=-40.0\n";
        assert_eq!(noise_floor_from_astats(out).ok().flatten(), Some(-40.0));
        assert_eq!(speech_level_from_astats(out).ok().flatten(), Some(-20.5));
        assert_eq!(noise_floor_from_astats("nothing").ok().flatten(), None);
        assert!(noise_floor_from_astats("Peak_level=1.2.3").is_err());
    }

    #[test]
    fn silences_become_speech_spans() {
        let err = "[silencedetect] silence_start: 2.0\n[silencedetect] silence_end: 5.0 | silence_duration: 3\n[silencedetect] silence_start: 9.5\n";
        let got = speech_segments_from_silencedetect(err, 10.0).unwrap_or_default();
        assert_eq!(got, vec![(0.0, 2.4), (4.6, 9.9), (9.6, 10.0)]);
    }

    #[test]
    fn thresholds_keep_the_int_bounds() {
        assert_eq!(silence_threshold(-70.0, Num::Int(4)).to_string(), "-60");
        assert_eq!(silence_threshold(-50.0, Num::Int(4)).to_string(), "-46.0");
        assert_eq!(silence_threshold(-30.0, Num::Float(1.5)).to_string(), "-35");
        assert_eq!(
            silencedetect_filter(Num::Float(-45.5), 3.0),
            "silencedetect=noise=-45.5dB:d=3.0"
        );
        assert_eq!(silence("nope"), (Num::Int(4), 1.5));
    }
}
