//! What pipeline.py ran in its worker processes, here on worker threads: the speech check (Silero +
//! inaVAMOS, `analyse`), voiceprints, translation (`translate_file`), restoration and the audio
//! helpers. The models load once, on first use, and are shared by the threads (those that keep
//! state between calls, Silero and CAM++, as one copy per thread at a time).

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use fusion_audio as A;
use fusion_candle::inavamos::Segmenter;
use fusion_candle::translator::{Lang, Translator, detect_target_language};
use fusion_config::{PyError, Result};
use fusion_ml::campplus::Embedder;
use fusion_ml::silero::Vad;
use pycompat::{Dict, Py};

use crate::outputs::{unlink, write_atomic};

/// Sampled music/speech check: 30 s excerpts spread over the file.
pub const CLASSIFY_PIECE_S: f64 = 30.0;

/// The cache folder (`settings.CACHE_DIR`): PYTTS_CACHE (or FUSION_CACHE), else the cache folder in the home.
pub fn cache_dir() -> PathBuf {
    match fusion_config::brand::var_os("CACHE").filter(|v| !v.is_empty()) {
        Some(d) => PathBuf::from(d),
        None => PathBuf::from(fusion_config::settings::PATHS.home.to_string()).join("cache"),
    }
}

fn err(kind: &'static str, e: impl std::fmt::Display) -> PyError {
    PyError::new(kind, e.to_string())
}

/// What the workers need of the settings, and the models they load.
pub struct Models {
    pub vad_min_silence_ms: f64,
    pub vad_speech_pad_ms: f64,
    pub vad_threshold: f64,
    pub classify_sample_minutes: f64,
    pub classify_device: String,
    pub classify_batch_size: usize,
    pub translate_device: String,
    pub translator_dir: PathBuf,
    pub voice_model: PathBuf,
    pub diarize: String,
    pub threads: usize,
    pub cache: PathBuf,
    vads: Mutex<Vec<Vad>>,
    embedders: Mutex<Vec<Embedder>>,
    segmenter: Mutex<Option<Arc<Segmenter>>>,
    translator: Mutex<Option<Arc<Translator>>>,
}

/// A setting as a number (Python's ints and floats alike); 0 when it isn't one.
pub fn number(v: &Py) -> f64 {
    match v {
        Py::Float(x) => *x,
        Py::Int(i) => pycompat::int_to_f64(i),
        Py::Bool(b) => f64::from(u8::from(*b)),
        _ => 0.0,
    }
}

/// A setting's text (`str(v)`, "" for None).
pub fn text(v: &Py) -> String {
    match v {
        Py::None => String::new(),
        v => v.to_str(),
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

impl Models {
    pub fn new(cfg: &fusion_config::Settings, voice_model: &str) -> Models {
        let get = |k: &str| cfg.get(k);
        let threshold = number(get("vad_threshold"));
        Models {
            vad_min_silence_ms: number(get("vad_min_silence_ms")),
            vad_speech_pad_ms: number(get("vad_speech_pad_ms")),
            vad_threshold: if threshold == 0.0 { 0.5 } else { threshold },
            classify_sample_minutes: number(get("classify_sample_minutes")).max(0.0),
            classify_device: text(get("classify_device")),
            classify_batch_size: number(get("classify_batch_size")).max(1.0) as usize,
            translate_device: text(get("translate_device")),
            translator_dir: PathBuf::from(text(get("translator_dir"))),
            voice_model: PathBuf::from(voice_model),
            diarize: text(get("diarize")),
            threads: number(get("threads")).max(1.0) as usize,
            cache: cache_dir(),
            vads: Mutex::new(Vec::new()),
            embedders: Mutex::new(Vec::new()),
            segmenter: Mutex::new(None),
            translator: Mutex::new(None),
        }
    }

    /// The device a model runs on: its own setting, else the run's `device` (`torch_device`).
    fn device(pref: &str, allow_metal: bool) -> fusion_candle::Device {
        fusion_candle::pick_device(pref, allow_metal)
    }

    fn segmenter(&self) -> Result<Arc<Segmenter>> {
        let mut slot = lock(&self.segmenter);
        if let Some(s) = slot.as_ref() {
            return Ok(s.clone());
        }
        let device = Models::device(&self.classify_device, true);
        let s = Segmenter::new(
            &self.cache.join("inavamos"),
            &device,
            self.classify_batch_size,
            &|l| {
                log::info!("{l}");
            },
        )
        .map_err(|e| err("RuntimeError", e.0))?;
        let s = Arc::new(s);
        *slot = Some(s.clone());
        Ok(s)
    }

    fn translator(&self) -> Result<Arc<Translator>> {
        let mut slot = lock(&self.translator);
        if let Some(t) = slot.as_ref() {
            return Ok(t.clone());
        }
        // Not Metal: slower than the CPU for this small model (the original measured 3x on MPS).
        let device = Models::device(&self.translate_device, false);
        let t = Translator::load(&self.translator_dir.join("export"), &device)
            .map_err(|e| err("RuntimeError", e.0))?;
        let t = Arc::new(t);
        *slot = Some(t.clone());
        Ok(t)
    }

    /// Silero's speech, as (start, end) samples, with the run's pause and padding settings.
    pub fn silero_spans(&self, audio: &[f32], sr: u32) -> Result<Vec<(i64, i64)>> {
        let mut vad = match lock(&self.vads).pop() {
            Some(v) => v,
            None => Vad::new().map_err(|e| err("RuntimeError", e))?,
        };
        let spans = vad.spans(
            audio,
            i64::from(sr),
            self.vad_min_silence_ms,
            self.vad_speech_pad_ms,
            self.vad_threshold,
        );
        lock(&self.vads).push(vad);
        spans.map_err(|e| err("RuntimeError", e))
    }

    fn embed(&self, clips: &[&[f32]]) -> Result<Vec<Vec<f32>>> {
        let mut e = match lock(&self.embedders).pop() {
            Some(e) => e,
            None => Embedder::new(&self.voice_model, self.threads)
                .map_err(|e| err("RuntimeError", e))?,
        };
        let out = e.embed(clips, 32);
        lock(&self.embedders).push(e);
        out.map_err(|e| err("RuntimeError", e))
    }
}

/// `sf.read(wav, dtype="float32")` as mono (channels averaged), and its rate.
pub fn read_mono(wav: &Path) -> Result<(Vec<f32>, u32)> {
    let mut f = A::sound::SoundFile::open(wav)?;
    let (sr, ch) = (f.info.samplerate, usize::from(f.info.channels.max(1)));
    let x = f.read_f32(-1)?;
    if ch == 1 {
        return Ok((x, sr));
    }
    Ok((
        x.chunks(ch)
            .map(|frame| frame.iter().map(|v| f64::from(*v)).sum::<f64>() as f32 / ch as f32)
            .collect(),
        sr,
    ))
}

/// A WAV as prints.compute reads it: soundfile's float32 samples from a frame on, made mono.
struct PrintSource(A::sound::SoundFile);

impl fusion_prints::Source for PrintSource {
    fn samplerate(&self) -> u32 {
        self.0.info.samplerate
    }

    fn frames(&self) -> u64 {
        self.0.info.frames
    }

    fn read(&mut self, start: u64, n: u64) -> Result<Vec<f32>> {
        self.0.seek(start)?;
        let x = self.0.read_f32(n as i64)?;
        Ok(fusion_prints::mono(
            &x,
            usize::from(self.0.info.channels.max(1)),
        ))
    }
}

/// `prints.compute(wav)`: the print of a 16 kHz WAV, as the job's info keeps it (`_print`).
pub fn print_wav(wav: &Path) -> Result<Py> {
    let mut src = PrintSource(A::sound::SoundFile::open(wav)?);
    Ok(fusion_prints::compute(&wav.to_string_lossy(), &mut src)?.to_py())
}

/// What the speech check found.
#[derive(Debug, Clone, Default)]
pub struct Analysis {
    /// mixed | speech_likely | music_likely | uncertain (None: not classified).
    pub category: Option<String>,
    /// inaVAMOS's speech seconds (scaled up from the excerpts when sampled).
    pub ina_speech_s: f64,
    /// Silero's speech, in samples (None: no VAD).
    pub spans: Option<Vec<(i64, i64)>>,
    /// What to compare Silero against: sampled, sample_s, ina_cmp, silero_cmp.
    pub cmp: Dict,
}

/// (found speech, found music, speech seconds) of inaVAMOS's segments.
fn tally(segments: &[fusion_candle::inavamos::Segment]) -> (bool, bool, f64) {
    let (mut speech, mut music, mut speech_s) = (false, false, 0.0);
    for s in segments {
        let is_speech = matches!(s.label, "speech" | "speech+music");
        speech |= is_speech;
        music |= matches!(s.label, "music" | "speech+music");
        if is_speech {
            speech_s += s.stop - s.start;
        }
    }
    (speech, music, speech_s)
}

fn overlap(spans: Option<&[(i64, i64)]>, ranges: &[(i64, i64)]) -> i64 {
    let Some(spans) = spans.filter(|s| !s.is_empty()) else {
        return 0;
    };
    let mut total = 0;
    for &(a, b) in ranges {
        for &(s0, s1) in spans {
            total += (b.min(s1) - a.max(s0)).max(0);
        }
    }
    total
}

fn concat(audio: &[f32], ranges: &[(i64, i64)]) -> Vec<f32> {
    let mut out = Vec::new();
    for &(a, b) in ranges {
        let (a, b) = (a.max(0) as usize, (b.max(0) as usize).min(audio.len()));
        if a < b {
            out.extend_from_slice(&audio[a..b]);
        }
    }
    out
}

/// `np.linspace(0, stop, k).astype(int)`.
fn linspace_int(stop: i64, k: usize) -> Vec<i64> {
    if k == 1 {
        return vec![0];
    }
    let step = stop as f64 / (k - 1) as f64;
    (0..k)
        .map(|i| {
            if i == k - 1 {
                stop
            } else {
                (i as f64 * step) as i64
            }
        })
        .collect()
}

/// inaVAMOS over the prepared audio: (category, speech seconds, what to compare Silero against). A long
/// file is judged on classify_sample_minutes of 30 s excerpts spread over it (its speech seconds scaled
/// up); when those hold no speech but Silero heard some elsewhere, those parts are checked too before
/// the file is called music.
pub fn classify_category(
    m: &Models,
    audio: &[f32],
    spans: Option<&[(i64, i64)]>,
) -> Result<(String, f64, Dict)> {
    let seg = m.segmenter()?;
    let run = |x: &[f32]| seg.segment(x).map_err(|e| err("RuntimeError", e.0));
    let sr = A::SR as i64;
    let n = audio.len() as i64;
    let silero_all = spans.map_or(0.0, |s| {
        s.iter().map(|(a, b)| b - a).sum::<i64>() as f64 / sr as f64
    });
    let sample = m.classify_sample_minutes * 60.0;
    let piece = (CLASSIFY_PIECE_S * sr as f64) as i64;
    let mut cmp = Dict::new();
    let (mut found_speech, mut found_music, speech_s);
    if sample == 0.0 || n as f64 <= sample * sr as f64 * 1.25 || n < 4 * piece {
        let (s, mu, secs) = tally(&run(audio)?);
        (found_speech, found_music, speech_s) = (s, mu, secs);
        cmp.insert(Py::Str("sampled".into()), Py::Bool(false));
        cmp.insert(Py::Str("ina_cmp".into()), Py::Float(secs));
        cmp.insert(Py::Str("silero_cmp".into()), Py::Float(silero_all));
    } else {
        let k = 4usize.max((sample / CLASSIFY_PIECE_S).floor() as usize);
        let ranges: Vec<(i64, i64)> = linspace_int(n - piece, k)
            .into_iter()
            .map(|a| (a, a + piece))
            .collect();
        let (s, mu, speech_in) = tally(&run(&concat(audio, &ranges))?);
        (found_speech, found_music) = (s, mu);
        let silero_in = overlap(spans, &ranges) as f64 / sr as f64;
        let mut checked = ranges.len() as i64 * piece;
        if let Some(spans) = spans.filter(|s| !found_speech && !s.is_empty()) {
            // Silero heard something outside the excerpts: listen there before calling it music
            let (mut extra, mut budget) = (Vec::new(), (sample * sr as f64) as i64);
            for &(a, b) in spans {
                let (a, b) = ((a - sr).max(0), (b + sr).min(n));
                if ranges.iter().any(|&(r0, r1)| b.min(r1) > a.max(r0)) {
                    continue;
                }
                let end = b.min(a + budget);
                extra.push((a, end));
                budget -= end - a;
                if budget <= 0 {
                    break;
                }
            }
            if !extra.is_empty() {
                let (more_speech, more_music, _) = tally(&run(&concat(audio, &extra))?);
                found_speech |= more_speech;
                found_music |= more_music;
                checked += extra.iter().map(|(a, b)| b - a).sum::<i64>();
            }
        }
        speech_s = speech_in * n as f64 / (ranges.len() as i64 * piece).max(1) as f64;
        cmp.insert(Py::Str("sampled".into()), Py::Bool(true));
        cmp.insert(
            Py::Str("sample_s".into()),
            Py::Float(pycompat::round_float(checked as f64 / sr as f64, 1)),
        );
        cmp.insert(Py::Str("ina_cmp".into()), Py::Float(speech_in));
        cmp.insert(Py::Str("silero_cmp".into()), Py::Float(silero_in));
    }
    let category = match (found_speech, found_music) {
        (true, true) => "mixed",
        (true, false) => "speech_likely",
        (false, true) => "music_likely",
        (false, false) => "uncertain",
    };
    Ok((category.to_string(), speech_s, cmp))
}

/// One visit per file: the Silero spans (the agreement check and every transcription slice), then
/// inaVAMOS (category, speech seconds, what to compare). Reads the audio once.
pub fn analyse(m: &Models, wav: &Path, classify: bool, vad: bool) -> Result<Analysis> {
    let (audio, sr) = read_mono(wav)?;
    let mut out = Analysis::default();
    if vad && !audio.is_empty() {
        out.spans = Some(m.silero_spans(&audio, sr)?);
    }
    if !classify || audio.is_empty() {
        return Ok(out);
    }
    let (category, ina, cmp) = classify_category(m, &audio, out.spans.as_deref())?;
    out.category = Some(category);
    out.ina_speech_s = ina;
    out.cmp = cmp;
    Ok(out)
}

/// Translates the transcript (and its subtitles cue by cue); each distinct chunk goes through the
/// model once. The translated lines, one per transcript line.
pub fn translate_file(
    m: &Models,
    transcript: &Path,
    out: &Path,
    srt_in: Option<&Path>,
    srt_out: Option<&Path>,
) -> Result<Vec<String>> {
    let engine = m.translator()?;
    let mut cache: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    let mut tr = |line: &str| -> Result<String> {
        let mut parts = Vec::new();
        for chunk in fusion_reads::text::chunks(line) {
            if !cache.contains_key(&chunk) {
                // The model only knows Roman Urdu <-> English; chunks it reads as English stay as they are.
                let t = if detect_target_language(&chunk) == Lang::En {
                    engine
                        .translate(&chunk, Some(Lang::En))
                        .map_err(|e| err("RuntimeError", e.0))?
                } else {
                    chunk.clone()
                };
                cache.insert(chunk.clone(), t);
            }
            parts.push(cache[&chunk].clone());
        }
        Ok(parts.join(" "))
    };
    let read = |p: &Path| -> Result<String> {
        std::fs::read(p)
            .map(|b| String::from_utf8_lossy(&b).into_owned())
            .map_err(|e| fusion_config::path::os_error(&e, &p.to_string_lossy()))
    };
    let text = read(transcript)?;
    let lines = pycompat::splitlines(&text)
        .into_iter()
        .map(&mut tr)
        .collect::<Result<Vec<String>>>()?;
    if let Some(srt_out) = srt_out {
        match srt_in.filter(|p| p.is_file()) {
            Some(srt_in) => {
                let cues = fusion_reads::text::parse_srt(&read(srt_in)?)
                    .into_iter()
                    .map(|(timing, t)| Ok((timing, tr(&t)?)))
                    .collect::<Result<Vec<_>>>()?;
                write_atomic(srt_out, &fusion_reads::text::format_srt(&cues))
                    .map_err(|e| fusion_config::path::os_error(&e, &srt_out.to_string_lossy()))?;
            }
            None => unlink(srt_out), // no source subtitles any more: don't leave stale English ones
        }
    }
    let kept: Vec<&str> = lines
        .iter()
        .map(String::as_str)
        .filter(|l| !l.is_empty())
        .collect();
    write_atomic(out, &(kept.join("\n") + "\n"))
        .map_err(|e| fusion_config::path::os_error(&e, &out.to_string_lossy()))?;
    Ok(lines)
}

/// Speaker turns and voiceprints of a prepared file (voice.voiceprint): windows and turns in prepared
/// samples, their labels ("S1", ...), the voiceprints at half precision (as the catalogue keeps them).
#[derive(Debug, Clone, Default)]
pub struct Voiceprints {
    pub model: String,
    pub backend: String,
    pub windows: Vec<(i64, i64)>,
    pub labels: Vec<String>,
    pub turns: Vec<(i64, i64, String)>,
    pub embs: Vec<Vec<f32>>,
    pub note: String,
    /// The windows and turns on the media's clock (seconds), once mapped.
    pub windows_s: Vec<(f64, f64)>,
    pub turns_s: Vec<(f64, f64, String)>,
}

pub fn voiceprint(m: &Models, wav: &Path, spans: Option<&[(i64, i64)]>) -> Result<Voiceprints> {
    let (audio, _) = read_mono(wav)?;
    let spans: Option<Vec<(usize, usize)>> = spans.map(|s| {
        s.iter()
            .map(|&(a, b)| (a.max(0) as usize, b.max(0) as usize))
            .collect()
    });
    let mut out = Voiceprints {
        model: fusion_ml::voice::MODEL_ID.to_string(),
        backend: "windows".into(),
        ..Voiceprints::default()
    };
    if m.diarize == "pyannote" {
        out.note = "pyannote unavailable (not in this build); used CAM++ clustering".into();
    }
    let windows: Vec<(usize, usize)> =
        fusion_ml::voice::voice_windows(spans.as_deref(), audio.len())
            .into_iter()
            .filter(|&(a, b)| fusion_ml::voice::loud_enough(&audio[a..b.min(audio.len())]))
            .collect();
    if windows.is_empty() {
        return Ok(out);
    }
    let clips: Vec<&[f32]> = windows
        .iter()
        .map(|&(a, b)| &audio[a..b.min(audio.len())])
        .collect();
    let embs = m.embed(&clips)?;
    let labels = fusion_ml::voice::cluster(&embs);
    out.turns = fusion_ml::voice::turns_from_windows(&windows, &labels)
        .into_iter()
        .map(|(a, b, l)| (a, b, format!("S{}", l + 1)))
        .collect();
    out.labels = labels.iter().map(|l| format!("S{}", l + 1)).collect();
    out.windows = windows.iter().map(|&(a, b)| (a as i64, b as i64)).collect();
    // E.astype(np.float16): the prints as the catalogue keeps them, and the centroids made from those
    out.embs = embs
        .iter()
        .map(|e| e.iter().map(|v| half::f16::from_f32(*v).to_f32()).collect())
        .collect();
    Ok(out)
}

/// Silences what isn't to be transcribed (the original's `mute`): with `keep`, everything but those
/// speakers' turns; the speakers in `drop`, a little either side. The prepared file is rewritten.
pub fn mute(
    wav: &Path,
    turns: &[(i64, i64, String)],
    keep: Option<&std::collections::HashSet<String>>,
    drop: &std::collections::HashSet<String>,
) -> Result<()> {
    let pad = (0.25 * A::SR as f64) as i64;
    let mut f = A::sound::SoundFile::open(wav)?;
    let (samplerate, channels) = (f.info.samplerate, f.info.channels);
    let mut data = f.read_i16(-1)?;
    let n = data.len() as i64;
    let mut quiet = vec![keep.is_some(); data.len()];
    let set = |quiet: &mut [bool], a: i64, b: i64, v: bool| {
        let (a, b) = ((a - pad).max(0), (b + pad).min(n));
        for q in quiet
            .iter_mut()
            .take(b.max(0) as usize)
            .skip(a.max(0) as usize)
        {
            *q = v;
        }
    };
    if let Some(keep) = keep {
        for (a, b, lab) in turns {
            if keep.contains(lab) {
                set(&mut quiet, *a, *b, false);
            }
        }
    }
    for (a, b, lab) in turns {
        if drop.contains(lab) {
            set(&mut quiet, *a, *b, true);
        }
    }
    if quiet.iter().any(|q| *q) {
        for (x, q) in data.iter_mut().zip(&quiet) {
            if *q {
                *x = 0;
            }
        }
        A::sound::write_pcm16(wav, samplerate, channels, &data)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linspace_as_numpy_truncates_it() {
        assert_eq!(linspace_int(100, 4), vec![0, 33, 66, 100]);
        assert_eq!(linspace_int(10, 1), vec![0]);
        assert_eq!(linspace_int(7, 3), vec![0, 3, 7]);
    }

    #[test]
    fn overlap_of_spans_with_excerpts() {
        assert_eq!(overlap(Some(&[(0, 10), (20, 30)]), &[(5, 25)]), 10);
        assert_eq!(overlap(None, &[(5, 25)]), 0);
    }
}
