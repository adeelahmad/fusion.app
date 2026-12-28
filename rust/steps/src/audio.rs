//! Transcription as atomic nodes (ADR-061): each stage of the batch's prepare, and what hears the speech, as a node of
//! its own with typed ports, so a flow can be put together from them on the canvas, stage by stage. They run the same
//! code the batch does (fusion-audio's filters and measures, fusion-pipeline's whisper, Silero, inaVAMOS, CAM++ and
//! prints, SenseVoice), in Fusion's engine; the watcher's batch (`pipeline.transcribe`) stays as it is for daily use.
//!
//! - `audio.decode`: the recording as 16 kHz mono (another way in when ffmpeg won't open the file).
//! - `audio.measure`: its levels and quality (noise floor, speech level, clipping, hum, bandwidth).
//! - `audio.restore`: the model and DSP repairs (`enhance`: auto from the measure, or named steps).
//! - `audio.denoise`: the light filter (band-pass and FFT denoise).
//! - `audio.silence`: where the pauses are (ffmpeg's silencedetect at a threshold from the noise floor).
//! - `audio.vad`: where speech is (Silero).
//! - `audio.level`: quiet voices lifted (speechnorm and a limiter).
//! - `audio.cut`: only the spans kept, back to back, with the map back to the recording's clock.
//! - `audio.speech_check`: speech or music (inaVAMOS).
//! - `audio.print`: the sound's print, for parts heard before.
//! - `asr.whisper`: whisper's lines, on the recording's clock, kept as searchable text.
//! - `asr.parakeet`: the same from NVIDIA's Parakeet, for 25 European languages, quick without a graphics card.
//! - `asr.sensevoice`: what SenseVoice hears in each line: its language, sounds (laughter, music, applause) and words.
//!   The emotion it also hears isn't put out (no new node infers emotion; the existing line tags stay as they are).
//! - `voice.prints`: who speaks when (CAM++ voiceprints clustered into speakers).
//!
//! Audio between nodes is a `Pcm` value, `{"pcm": key, "seconds", "map"}`: the WAV is kept as a `pcm` derivative of
//! the resource under that key, and `map` says which spans of the recording it holds (none: all of it, from 0).

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};

use fusion_audio as A;
use fusion_flow::step::{
    Class, Inputs, NewDerivative, NewFacts, NewText, Readiness, Role, Step, StepCtx, StepEnv,
    StepOutputs, StepSpec,
};
use fusion_flow::{FactSource, Port, PortType, StepError};
use fusion_ml::parakeet;
use fusion_pipeline::light::{at_quiet, sentence_lines};
use fusion_reads::db;
use fusion_resources::derived::DerivedStore;
use fusion_sandbox::native::{Fault, Task, TaskError, TaskFile};
use pycompat::Py;
use serde_json::{Value, json};

use crate::app_of;
use crate::away::Where;

/// The audio nodes.
pub fn steps() -> Vec<Arc<dyn Step>> {
    vec![
        Arc::new(Node::new(Stage::Decode)),
        Arc::new(Node::new(Stage::Measure)),
        Arc::new(Node::new(Stage::Restore)),
        Arc::new(Node::new(Stage::Denoise)),
        Arc::new(Node::new(Stage::Silence)),
        Arc::new(Node::new(Stage::Vad)),
        Arc::new(Node::new(Stage::Level)),
        Arc::new(Node::new(Stage::Cut)),
        Arc::new(Node::new(Stage::SpeechCheck)),
        Arc::new(Node::new(Stage::Print)),
        Arc::new(Node::new(Stage::Whisper)),
        Arc::new(Node::new(Stage::Parakeet)),
        Arc::new(Node::new(Stage::SenseVoice)),
        Arc::new(Node::new(Stage::Voices)),
        Arc::new(Compare::new()),
    ]
}

/// `asr.compare`: whisper's lines checked against what SenseVoice heard in them.
pub struct Compare {
    spec: StepSpec,
}

impl Compare {
    fn new() -> Compare {
        Compare {
            spec: StepSpec::new("asr.compare", 1, Class::Cpu)
                .title("Check the transcript")
                .doc(
                    "Checks whisper's lines against what SenseVoice heard in them: how far the words agree (0 to 1), \
                     and the lines below `min_agree` as doubtful, for review or a second pass.",
                )
                .group("take-in/audio")
                .role(Role::Extract)
                .input(Port::new("transcript", PortType::Transcript).doc("whisper's lines"))
                .input(Port::new("heard", PortType::Json).doc("asr.sensevoice's lines"))
                .output(Port::new("lines", PortType::Json).doc("`[{t0, t1, whisper, sensevoice, agree}]`"))
                .output(Port::new("doubtful", PortType::Json).doc("the lines below min_agree"))
                .output(Port::new("facts", PortType::Facts).doc("lines, doubtful, mean agreement"))
                .params(json!({"type": "object", "properties": {"min_agree": {"type": "number", "default": 0.5,
                    "minimum": 0, "maximum": 1}}})),
        }
    }
}

fn words(s: &str) -> Vec<String> {
    s.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// How far two lines' words agree: 1 less the word edit distance over the longer line (1 when both are empty).
pub fn agreement(a: &str, b: &str) -> f64 {
    let (x, y) = (words(a), words(b));
    let n = x.len().max(y.len());
    if n == 0 {
        return 1.0;
    }
    let mut prev: Vec<usize> = (0..=y.len()).collect();
    for (i, wx) in x.iter().enumerate() {
        let mut cur = vec![i + 1; y.len() + 1];
        for (j, wy) in y.iter().enumerate() {
            let sub = prev[j] + usize::from(wx != wy);
            cur[j + 1] = sub.min(prev[j + 1] + 1).min(cur[j] + 1);
        }
        prev = cur;
    }
    1.0 - prev[y.len()] as f64 / n as f64
}

#[async_trait::async_trait]
impl Step for Compare {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let min = ctx
            .params
            .get("min_agree")
            .and_then(Value::as_f64)
            .unwrap_or(0.5);
        let said = inputs
            .get("transcript")
            .and_then(|t| t.get("lines"))
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let heard = inputs
            .get("heard")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let near = |t0: f64| {
            heard
                .iter()
                .filter(|h| {
                    h.get("t0")
                        .and_then(Value::as_f64)
                        .is_some_and(|x| (x - t0).abs() < 0.5)
                })
                .filter_map(|h| h.get("text").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join(" ")
        };
        let mut lines = Vec::new();
        for l in &said {
            let w = l.get("text").and_then(Value::as_str).unwrap_or("");
            let sv = near(l.get("t0").and_then(Value::as_f64).unwrap_or(-1.0));
            let agree = round3(agreement(w, &sv));
            lines.push(json!({"t0": l.get("t0"), "t1": l.get("t1"), "whisper": w, "sensevoice": sv, "agree": agree}));
        }
        let doubtful: Vec<Value> = lines
            .iter()
            .filter(|l| l["agree"].as_f64().unwrap_or(1.0) < min)
            .cloned()
            .collect();
        let mean = if lines.is_empty() {
            1.0
        } else {
            lines
                .iter()
                .filter_map(|l| l["agree"].as_f64())
                .sum::<f64>()
                / lines.len() as f64
        };
        let facts =
            json!({"lines": lines.len(), "doubtful": doubtful.len(), "agree": round3(mean)});
        Ok(StepOutputs::default()
            .value("lines", Value::Array(lines))
            .value("doubtful", Value::Array(doubtful))
            .value("facts", facts))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    Decode,
    Measure,
    Restore,
    Denoise,
    Silence,
    Vad,
    Level,
    Cut,
    SpeechCheck,
    Print,
    Whisper,
    Parakeet,
    SenseVoice,
    Voices,
}

fn pcm_in() -> Port {
    Port::new("audio", PortType::Pcm).doc("16 kHz mono audio (audio.decode's, or a stage after it)")
}

fn pcm_out() -> Port {
    Port::new("audio", PortType::Pcm).doc("16 kHz mono audio, for the next stage")
}

fn spans_doc() -> &'static str {
    "spans of the audio in seconds, `{\"spans\": [[start, end], ...]}`"
}

impl Stage {
    fn spec(self) -> StepSpec {
        let audio = || {
            serde_json::from_value(json!({"op": "kind", "any": ["audio", "video"]}))
                .unwrap_or(fusion_flow::Predicate::Always)
        };
        let base = |kind: &str, class: Class, title: &str, doc: &str, role: Role| {
            StepSpec::new(kind, 1, class)
                .title(title)
                .doc(doc)
                .group("take-in/audio")
                .role(role)
                .accepts(audio())
        };
        match self {
            Stage::Decode => base(
                "audio.decode",
                Class::Cpu,
                "Decode",
                "The recording as 16 kHz mono, as the batch decodes it (ffmpeg; another way in when it won't open \
                 the file). The first stage of every audio flow.",
                Role::Derive,
            )
            .input(Port::new("resource", PortType::Audio).doc("the recording (a video's sound too)"))
            .output(pcm_out()),
            Stage::Measure => base(
                "audio.measure",
                Class::Cpu,
                "Measure",
                "How the audio sounds: its noise floor and speech level, clipping, clicks, hum and bandwidth. A \
                 switch can send noisy recordings to the repairs and clean ones past them.",
                Role::Meta,
            )
            .input(pcm_in())
            .output(Port::new("facts", PortType::Facts).doc("the measures")),
            Stage::Restore => base(
                "audio.restore",
                Class::Cpu,
                "Repair",
                "The repairs before speech recognition: DSP steps (de-hum, de-click, de-ess) and model steps (GTCRN \
                 denoise). `auto` picks them from the audio's measures, as the batch's `enhance: auto` does; or name \
                 them (denoise:gtcrn,dehum).",
                Role::Derive,
            )
            .input(pcm_in())
            .output(pcm_out())
            .output(Port::new("facts", PortType::Facts).doc("the steps applied"))
            .params(json!({"type": "object", "properties": {
                "steps": {"type": "string", "default": "auto", "description": "auto, or steps by name"},
                "denoiser": {"type": "string", "default": "", "description": "the denoiser `auto` uses (empty: the setting's)"}}})),
            Stage::Denoise => base(
                "audio.denoise",
                Class::Cpu,
                "Light denoise",
                "The batch's light filter: a band-pass for speech and an FFT denoise.",
                Role::Derive,
            )
            .input(pcm_in())
            .output(pcm_out()),
            Stage::Silence => base(
                "audio.silence",
                Class::Cpu,
                "Find pauses",
                "Where the sound rises above the room's noise (ffmpeg's silencedetect, its threshold from the noise \
                 floor): the spans to keep. `auto` cuts gently when voices are quiet.",
                Role::Derive,
            )
            .input(pcm_in())
            .output(Port::new("spans", PortType::Spans).doc(spans_doc()))
            .params(json!({"type": "object", "properties": {"cut": {"type": "string", "default": "auto",
                "enum": ["auto", "gentle", "normal"], "description": "how eagerly pauses are cut"}}})),
            Stage::Vad => base(
                "audio.vad",
                Class::Cpu,
                "Speech (VAD)",
                "Where speech is, by Silero's voice activity detector, with the settings' pause and padding.",
                Role::Derive,
            )
            .input(pcm_in())
            .output(Port::new("spans", PortType::Spans).doc(spans_doc())),
            Stage::Level => base(
                "audio.level",
                Class::Cpu,
                "Lift quiet voices",
                "Evens out the voices (speechnorm and a limiter): normal, strong, whisper, or auto from how close \
                 the speech is to the noise.",
                Role::Derive,
            )
            .input(pcm_in())
            .output(pcm_out())
            .params(json!({"type": "object", "properties": {"lift": {"type": "string", "default": "auto",
                "enum": ["auto", "normal", "strong", "whisper", "off"]}}})),
            Stage::Cut => base(
                "audio.cut",
                Class::Cpu,
                "Keep spans",
                "Only the spans given, back to back (the pauses cut out). What comes after still tells the time on \
                 the recording's own clock.",
                Role::Derive,
            )
            .input(pcm_in())
            .input(Port::new("spans", PortType::Spans).doc(spans_doc()))
            .output(pcm_out()),
            Stage::SpeechCheck => base(
                "audio.speech_check",
                Class::Cpu,
                "Speech or music",
                "inaVAMOS's word on the audio: mixed, speech likely, music likely or uncertain, and its speech \
                 seconds. A switch can skip transcribing music.",
                Role::Meta,
            )
            .input(pcm_in())
            .output(Port::new("facts", PortType::Facts).doc("category and speech seconds")),
            Stage::Print => base(
                "audio.print",
                Class::Cpu,
                "Sound print",
                "The audio's print, as the batch makes it to find parts heard before.",
                Role::Derive,
            )
            .input(pcm_in())
            .output(Port::new("print", PortType::Json).doc("the print")),
            Stage::Whisper => base(
                "asr.whisper",
                Class::Gpu,
                "Transcribe (whisper)",
                "Whisper's lines (whisper.cpp in Fusion, the model and language of Settings › Transcription), on the \
                 recording's clock, kept as searchable text. Connect spans to hear only those (VAD speech).",
                Role::Extract,
            )
            .input(pcm_in())
            .input(Port::new("spans", PortType::Spans).optional().doc("only these spans (none: all of it)"))
            .output(Port::new("transcript", PortType::Transcript).doc("`{\"lines\": [{t0, t1, text}], \"language\"}`"))
            .params(json!({"type": "object", "properties": {
                "language": {"type": "string", "default": "", "description": "empty: the setting's"},
                "model": {"type": "string", "default": "", "description": "a ggml model file; empty: the setting's"},
                "run_on": crate::away::run_on_param("asr.whisper")}}))
            .memory_mb(1500),
            Stage::Parakeet => base(
                "asr.parakeet",
                Class::Cpu,
                "Transcribe (Parakeet)",
                "What was said, with full stops and capitals, by NVIDIA's Parakeet (670 MB, downloaded once): \
                 several times faster than whisper on a computer without a graphics card, and it tells the language \
                 by itself. It knows 25 European languages, English among them; for Punjabi, Urdu, Hindi, Arabic or \
                 Chinese use Transcribe (whisper). Connect spans to hear only those (VAD speech).",
                Role::Extract,
            )
            .input(pcm_in())
            .input(Port::new("spans", PortType::Spans).optional().doc("only these spans (none: all of it)"))
            .output(Port::new("transcript", PortType::Transcript).doc("`{\"lines\": [{t0, t1, text}], \"language\"}`"))
            .memory_mb(1400),
            Stage::SenseVoice => base(
                "asr.sensevoice",
                Class::Cpu,
                "SenseVoice",
                "What SenseVoice hears in each line: its language, sounds (laughter, music, applause) and words. \
                 Lines from a transcript, else speech spans, else 20-second pieces.",
                Role::Extract,
            )
            .input(pcm_in())
            .input(Port::new("transcript", PortType::Transcript).optional())
            .input(Port::new("spans", PortType::Spans).optional())
            .output(Port::new("lines", PortType::Json).doc("`[{t0, t1, lang, event, text}]`")),
            Stage::Voices => base(
                "voice.prints",
                Class::Cpu,
                "Speakers",
                "Who speaks when: CAM++ voiceprints over the speech, clustered into speakers (S1, S2, ...), on the \
                 recording's clock.",
                Role::Extract,
            )
            .input(pcm_in())
            .input(Port::new("spans", PortType::Spans).optional().doc("speech spans (none: all of it)"))
            .output(Port::new("speakers", PortType::Speakers).doc("`{\"turns\": [{t0, t1, speaker}], \"count\"}`"))
            .output(Port::new("voiceprints", PortType::Voiceprints).doc("each speaker's mean voiceprint")),
        }
        .memo(true)
    }
}

/// One of the audio nodes.
pub struct Node {
    stage: Stage,
    spec: StepSpec,
}

impl Node {
    fn new(stage: Stage) -> Node {
        Node {
            stage,
            spec: stage.spec(),
        }
    }
}

// ------------------------------------------------------------------------------------------- audio between nodes

/// A `Pcm` value read back: the WAV and the spans of the recording it holds.
#[derive(Clone, Debug, PartialEq)]
pub struct Pcm {
    pub key: String,
    pub file: PathBuf,
    /// The recording's spans (seconds) the audio holds back to back; empty: all of it, from 0.
    pub map: Vec<(f64, f64)>,
}

fn spans_of(v: Option<&Value>) -> Vec<(f64, f64)> {
    let list = match v {
        Some(Value::Object(m)) => m.get("spans").cloned().unwrap_or(Value::Null),
        Some(v) => v.clone(),
        None => Value::Null,
    };
    list.as_array()
        .map(|a| {
            a.iter()
                .filter_map(|p| Some((p.get(0)?.as_f64()?, p.get(1)?.as_f64()?)))
                .filter(|(a, b)| b > a)
                .collect()
        })
        .unwrap_or_default()
}

fn spans_value(spans: &[(f64, f64)]) -> Value {
    Value::Array(
        spans
            .iter()
            .map(|(a, b)| json!([round3(*a), round3(*b)]))
            .collect(),
    )
}

fn round3(x: f64) -> f64 {
    (x * 1000.0).round() / 1000.0
}

/// A time on the audio's clock, on the recording's (through the map).
pub fn to_original(map: &[(f64, f64)], t: f64) -> f64 {
    if map.is_empty() {
        return t;
    }
    let mut acc = 0.0;
    for (a, b) in map {
        let len = b - a;
        if t <= acc + len {
            return a + (t - acc).max(0.0);
        }
        acc += len;
    }
    map.last().map_or(t, |(_, b)| b + (t - acc))
}

/// The recording's spans a span of the audio holds (a span across a cut becomes two).
pub fn spans_to_original(map: &[(f64, f64)], spans: &[(f64, f64)]) -> Vec<(f64, f64)> {
    if map.is_empty() {
        return spans.to_vec();
    }
    let mut out = Vec::new();
    for &(s, e) in spans {
        let mut acc = 0.0;
        for &(a, b) in map {
            let len = b - a;
            let (lo, hi) = (s.max(acc), e.min(acc + len));
            if hi > lo {
                out.push((a + (lo - acc), a + (hi - acc)));
            }
            acc += len;
        }
    }
    out
}

fn store_of(ctx: &StepCtx<'_>) -> Result<(Arc<fusion_reads::api::Api>, DerivedStore), StepError> {
    let app = app_of(ctx.env).ok_or_else(|| StepError::crash("the step has no app"))?;
    let store = DerivedStore::for_home(&fusion_reads::api::home(&app.api), &app.api.env);
    Ok((app.api.clone(), store))
}

/// The audio an input names.
pub(crate) fn read_pcm(ctx: &StepCtx<'_>, inputs: &Inputs) -> Result<Pcm, StepError> {
    let v = inputs.get("audio").ok_or_else(|| {
        StepError::permanent("no audio came in (connect audio.decode or a stage after it)")
    })?;
    let key = v
        .get("pcm")
        .and_then(Value::as_str)
        .ok_or_else(|| StepError::permanent("the audio input isn't a stage's audio"))?
        .to_string();
    let (api, store) = store_of(ctx)?;
    let st = api
        .store()
        .map_err(|e| StepError::transient(format!("the catalogue: {}", e.message)))?;
    let row = db::one(
        &st,
        "SELECT file FROM derivatives WHERE resource_id = ? AND kind = 'pcm' AND key = ? AND file IS NOT NULL \
         ORDER BY id DESC LIMIT 1",
        &[Py::Int(ctx.resource.id.into()), Py::Str(key.clone())],
    )
    .map_err(|e| StepError::transient(format!("the catalogue: {}", e.message)))?
    .ok_or_else(|| StepError::permanent(format!("the audio `{key}` isn't kept any more: run the stage before again")))?;
    let file = store
        .readable(&db::at(&row, "file").to_str(), &ctx.work_dir)
        .map_err(|e| StepError::permanent(format!("the audio `{key}`: {}", e.message)))?;
    Ok(Pcm {
        key,
        file,
        map: spans_of(v.get("map")),
    })
}

/// The key a stage keeps its audio under: its kind and a digest of what it was made from.
pub(crate) fn key_for(stage: &str, ctx: &StepCtx<'_>, from: &Value) -> String {
    let d = fusion_flow::memo::value_digest(&json!({"from": from, "params": ctx.params}));
    format!(
        "{stage}-{}",
        d.chars()
            .filter(char::is_ascii_hexdigit)
            .take(16)
            .collect::<String>()
    )
}

/// The audio a stage made: kept as a `pcm` derivative, and the value that names it.
pub(crate) fn keep_pcm(
    out: &mut StepOutputs,
    key: &str,
    file: PathBuf,
    map: &[(f64, f64)],
) -> Result<Value, StepError> {
    let seconds = A::duration(&file).map_err(|e| StepError::permanent(e.message))?;
    out.derivatives.push(NewDerivative {
        kind: "pcm".into(),
        key: key.to_string(),
        mime: Some("audio/wav".into()),
        file: Some(file),
        data: Some(json!({"seconds": round3(seconds), "sr": A::SR})),
        ..NewDerivative::default()
    });
    let mut v = json!({"pcm": key, "seconds": round3(seconds), "sr": A::SR});
    if !map.is_empty() {
        v["map"] = spans_value(map);
    }
    Ok(v)
}

// ------------------------------------------------------------------------------------------- tools and models

fn ffmpeg_setting(env: &StepEnv) -> String {
    app_of(env)
        .and_then(|a| a.api.cfg().ok())
        .map(|c| fusion_reads::py::str_or_empty(c.get("ffmpeg_path")))
        .unwrap_or_default()
}

fn ffmpeg(env: &StepEnv) -> Result<String, StepError> {
    fusion_reads::tools::need_ffmpeg(&ffmpeg_setting(env))
        .map_err(|e| StepError::blocked("ffmpeg", e.message))
}

/// ffmpeg with these arguments: (stdout, stderr), or the error with its stderr's end.
fn run_ff(exe: &str, args: &[&str]) -> Result<(String, String), (String, String)> {
    let out = Command::new(exe)
        .args(["-nostdin", "-y"])
        .args(args)
        .env("PATH", fusion_reads::tools::path())
        .stdin(Stdio::null())
        .output()
        .map_err(|e| (format!("ffmpeg didn't start: {e}"), String::new()))?;
    let (so, se) = (
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    );
    if out.status.success() {
        Ok((so, se))
    } else {
        let tail: String = se
            .chars()
            .rev()
            .take(300)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        Err((format!("ffmpeg: {}", tail.trim()), se))
    }
}

fn ff(exe: &str, args: &[&str]) -> Result<(String, String), StepError> {
    run_ff(exe, args).map_err(|(m, _)| StepError::permanent(m))
}

fn p(x: &Path) -> String {
    x.to_string_lossy().into_owned()
}

fn settings(env: &StepEnv) -> Result<Arc<fusion_config::Settings>, StepError> {
    let app = app_of(env).ok_or_else(|| StepError::crash("the step has no app"))?;
    app.api
        .cfg()
        .map_err(|e| StepError::transient(format!("the settings: {}", e.message)))
}

fn text(cfg: &fusion_config::Settings, k: &str) -> String {
    fusion_pipeline::work::text(cfg.get(k))
}

/// The workers' models, and when they were last asked for.
type HeldModels = Option<(Arc<fusion_pipeline::work::Models>, std::time::Instant)>;

static MODELS: Mutex<HeldModels> = Mutex::new(None);

/// The workers' models let go when no step has used them for this long (nor uses them now); true when there were any.
pub fn let_go(unused: std::time::Duration) -> bool {
    MODELS.try_lock().is_ok_and(|mut held| {
        held.as_ref()
            .is_some_and(|(m, at)| Arc::strong_count(m) == 1 && at.elapsed() >= unused)
            && held.take().is_some()
    })
}

/// The workers' models (Silero, inaVAMOS, CAM++), made with the settings then and kept while steps use them.
fn models(env: &StepEnv) -> Result<Arc<fusion_pipeline::work::Models>, StepError> {
    let mut held = MODELS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((m, at)) = held.as_mut() {
        *at = std::time::Instant::now();
        return Ok(m.clone());
    }
    let cfg = settings(env)?;
    let cache = fusion_pipeline::work::cache_dir();
    let voice =
        fusion_pipeline::preflight::ensure_voice_model(&text(&cfg, "voice_model"), &cache, &|m| {
            log::info!("{m}")
        })
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    let m = Arc::new(fusion_pipeline::work::Models::new(&cfg, &voice));
    *held = Some((m.clone(), std::time::Instant::now()));
    Ok(m)
}

fn py_err(e: fusion_config::PyError) -> StepError {
    StepError::permanent(e.message)
}

async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, StepError> + Send + 'static,
) -> Result<T, StepError> {
    let work = move || match fusion_ml::fetch::not_waiting(f) {
        (_, Some(waits)) => Err(StepError::pending(10, waits)),
        (r, None) => r,
    };
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|e| StepError::crash(format!("the step's work stopped: {e}")))?
}

/// The noise floor and the speech level (dB) of a WAV, by ffmpeg's astats.
fn levels(exe: &str, wav: &Path) -> Result<(Option<f64>, Option<f64>), StepError> {
    let (stdout, _) = ff(exe, &["-i", &p(wav), "-af", A::ASTATS, "-f", "null", "-"])?;
    let floor = A::noise_floor_from_astats(&stdout).map_err(py_err)?;
    let speech = A::speech_level_from_astats(&stdout).map_err(py_err)?;
    Ok((floor, speech))
}

/// The lift `auto` picks for these levels, else the one asked for.
fn lift_for(asked: &str, floor: Option<f64>, speech: Option<f64>) -> String {
    match asked.trim().to_lowercase().as_str() {
        "" | "auto" => A::auto_lift(floor, speech).to_string(),
        other => other.to_string(),
    }
}

/// Whisper reads 30 s at a time: speech spans grouped into pieces of at most `max` seconds (a span longer than that
/// is its own piece), so a recording with many short spans isn't padded to 30 s once per span.
pub const WINDOW: f64 = 28.0;

pub fn windows(spans: &[(f64, f64)], max: f64) -> Vec<(f64, f64)> {
    let mut out: Vec<(f64, f64)> = Vec::new();
    for &(a, b) in spans {
        match out.last_mut() {
            Some(last) if b - last.0 <= max && a >= last.0 => last.1 = last.1.max(b),
            _ => out.push((a, b)),
        }
    }
    out
}

fn seg_lines(segs: &[fusion_reads::text::Seg], map: &[(f64, f64)], offset: f64) -> Vec<Value> {
    segs.iter()
        .map(|(a, b, t)| {
            let at = |x: &Option<f64>| x.map(|x| round3(to_original(map, x + offset)));
            json!({"t0": at(a), "t1": at(b), "text": t})
        })
        .collect()
}

/// Whisper's own part of `asr.whisper`, needing no catalogue: what it's told, as JSON when it's done on another
/// machine (ADR-134).
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
struct Hear {
    /// A file here, or `hf:<user>/<repo>/<file>`; empty: the file that came along.
    model: String,
    language: String,
    /// 0: up to 8 of the machine's.
    threads: i32,
    beam_size: i32,
    with_context: bool,
    extra: Vec<String>,
    /// Only these spans (seconds) of the audio; none: all of it.
    spans: Vec<(f64, f64)>,
}

/// Each piece heard: where it starts in the audio (seconds), and its segments (seconds from there).
type Heard = Vec<(f64, Vec<fusion_reads::text::Seg>)>;

/// What a stopped `asr.whisper` had heard, kept with its item: it carries on after these pieces.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
struct Before {
    /// What it was told to hear, and how.
    of: String,
    pieces: usize,
    /// How far into the next piece it got (seconds): what's heard of it is the last of `heard`.
    #[serde(default)]
    into: f64,
    heard: Heard,
}

impl Hear {
    /// `before`: what was heard already. `each` is told after every piece, and when it's stopped (`stop` set) part way.
    fn run(
        self,
        wav: &Path,
        before: Before,
        each: &dyn Fn(&Before),
        stop: &fusion_pipeline::whisper::Stop,
    ) -> Result<Heard, StepError> {
        let model = if self.model.starts_with("hf:") {
            fusion_pipeline::preflight::hf_model(&self.model, &|m| log::info!("{m}"))
                .map_err(|e| StepError::blocked("whisper model", e))?
        } else {
            PathBuf::from(&self.model)
        };
        let o = fusion_pipeline::whisper::Opts {
            model,
            language: self.language,
            threads: if self.threads >= 1 {
                self.threads
            } else {
                std::thread::available_parallelism().map_or(4, |n| n.get().min(8)) as i32
            },
            beam_size: self.beam_size.max(1),
            with_context: self.with_context,
            extra: self.extra,
        };
        let (audio, _) = fusion_pipeline::work::read_mono(wav).map_err(py_err)?;
        let sr = f64::from(A::SR);
        let pieces: Vec<(f64, f64)> = if self.spans.is_empty() {
            vec![(0.0, audio.len() as f64 / sr)]
        } else {
            windows(&self.spans, WINDOW)
        };
        let many = pieces.len() > 1;
        let mut so_far = before;
        for (a, b) in pieces.into_iter().skip(so_far.pieces) {
            if stop.load(std::sync::atomic::Ordering::SeqCst) {
                return Err(StepError::cancelled());
            }
            let from = a;
            let a = a + std::mem::take(&mut so_far.into);
            let (i, j) = ((a * sr) as usize, ((b * sr) as usize).min(audio.len()));
            if j <= i {
                so_far.pieces += 1;
                continue;
            }
            let (segs, got_to) = fusion_pipeline::whisper::transcribe_until(
                &o,
                &audio[i..j],
                |_| {},
                Some(stop.clone()),
            )
            .map_err(StepError::permanent)?;
            so_far.heard.push((a, segs));
            if let Some(s) = got_to {
                so_far.into = a - from + s;
                each(&so_far);
                return Err(StepError::cancelled());
            }
            so_far.pieces += 1;
            if many {
                each(&so_far);
            }
        }
        Ok(so_far.heard)
    }
}

/// [`Hear::run`] on this machine, each piece kept as it's heard: a pause (or a crash) loses none of them.
async fn hear_here(ctx: &StepCtx<'_>, hear: Hear, file: PathBuf) -> Result<Heard, StepError> {
    let of = fusion_flow::memo::sha256_hex(
        serde_json::to_string(&hear)
            .map_err(|e| StepError::crash(e.to_string()))?
            .as_bytes(),
    );
    let before = ctx
        .checkpoint
        .load()
        .and_then(|v| serde_json::from_value::<Before>(v).ok())
        .filter(|b| b.of == of)
        .unwrap_or(Before {
            of,
            ..Before::default()
        });
    let stop = fusion_pipeline::whisper::Stop::default();
    let told = stop.clone();
    let give_up = || told.store(true, std::sync::atomic::Ordering::SeqCst);
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let work = blocking(move || {
        hear.run(
            &file,
            before,
            &|b| {
                let _ = tx.send(serde_json::to_value(b).unwrap_or_default());
            },
            &stop,
        )
    });
    let mut paused = None;
    let keep = async {
        let mut asked = false;
        loop {
            tokio::select! {
                () = ctx.cancel.cancelled(), if !asked => {
                    asked = true;
                    give_up();
                }
                v = rx.recv() => {
                    let Some(v) = v else { break };
                    if let Err(e) = ctx.checkpoint.save(&v) {
                        give_up();
                        paused.get_or_insert(e);
                    }
                }
            }
        }
    };
    let (heard, ()) = tokio::join!(work, keep);
    match (heard, paused) {
        // (told to pause after the last piece: it's done all the same)
        (Ok(heard), _) => Ok(heard),
        (Err(_), Some(e)) => Err(e),
        (Err(e), None) => Err(e),
    }
}

/// `asr.whisper`'s work for another machine ([`crate::away`]).
pub(crate) fn whisper_there(
    order: &fusion_sandbox::native::Order,
    cancel: &Arc<std::sync::atomic::AtomicBool>,
) -> Result<Value, TaskError> {
    let mut hear: Hear = serde_json::from_value(order.params.clone())
        .map_err(|e| TaskError::cant(format!("whisper's settings can't be read: {e}")))?;
    // only a file that came along or a download: never a path of this machine that the other one names
    if let Some(m) = order.files.get("model") {
        hear.model = m.to_string_lossy().into_owned();
    } else if !hear.model.starts_with("hf:") {
        return Err(TaskError::cant("no whisper model came along"));
    }
    let wav = order
        .files
        .get("audio")
        .ok_or_else(|| TaskError::cant("no audio came along"))?;
    let heard = hear
        .run(wav, Before::default(), &|_| {}, cancel)
        .map_err(|e| {
            let fault = if e.class == fusion_flow::FailureClass::Cancelled {
                Fault::Cancelled
            } else {
                Fault::Failed
            };
            TaskError::new(fault, e.message)
        })?;
    serde_json::to_value(heard).map_err(|e| TaskError::failed(e.to_string()))
}

/// A whisper model file that's here; Fusion's own default ones are downloaded first when they aren't.
fn model_file(model: &str) -> Result<PathBuf, StepError> {
    if fusion_config::speech_model::own(model).is_some() {
        return fusion_pipeline::preflight::speech_model(model, &|m| log::info!("{m}"))
            .map_err(|e| StepError::blocked("whisper model", e));
    }
    if !Path::new(model).is_file() {
        return Err(StepError::blocked(
            "whisper model",
            format!("no whisper model at '{model}' (Settings › Transcription › Model)"),
        ));
    }
    Ok(PathBuf::from(model))
}

/// How long whisper may take over this audio on another machine: twenty minutes, and four times its length.
fn hear_limit(wav: &Path) -> std::time::Duration {
    // 16 kHz mono; at least 2 bytes a sample
    let seconds = std::fs::metadata(wav).map_or(0, |m| m.len()) / (u64::from(A::SR) * 2);
    std::time::Duration::from_secs(20 * 60 + 4 * seconds)
}

/// The recording as 16 kHz mono with no ffmpeg.
fn decode_here(src: &Path, wav: &Path) -> Result<(), StepError> {
    let mut pcm = Vec::new();
    fusion_reads::decode::mono_i16(src, A::SR, &mut |x| {
        pcm.extend_from_slice(x);
        Ok(())
    })
    .map_err(py_err)?;
    if pcm.is_empty() {
        return Err(StepError::permanent("no sound came out of it"));
    }
    A::sound::write_pcm16(wav, A::SR, 1, &pcm).map_err(py_err)
}

/// The Decode stage's output: the sound it made, kept.
fn decoded(ctx: &StepCtx<'_>, wav: PathBuf) -> Result<StepOutputs, StepError> {
    let mut out = StepOutputs::default();
    let key = key_for("decoded", ctx, &json!(ctx.resource.content_digest()));
    let v = keep_pcm(&mut out, &key, wav, &[])?;
    Ok(out.value("audio", v))
}

// ------------------------------------------------------------------------------------------- the stages

impl Node {
    async fn decode(&self, ctx: &StepCtx<'_>) -> Result<StepOutputs, StepError> {
        let src = crate::meta::file_of(ctx).ok_or_else(|| {
            StepError::permanent("this recording has no file to read").with_kind("no file")
        })?;
        std::fs::create_dir_all(&ctx.work_dir).map_err(|e| StepError::transient(e.to_string()))?;
        // with no ffmpeg on this computer yet, most sound is read in the program; it's fetched for what's left
        if fusion_reads::tools::find("ffmpeg", &ffmpeg_setting(ctx.env)).is_none() {
            let (w, s) = (ctx.work_dir.join("decoded.wav"), src.clone());
            if blocking(move || Ok(decode_here(&s, &w).is_ok())).await? {
                return decoded(ctx, ctx.work_dir.join("decoded.wav"));
            }
        }
        let exe = ffmpeg(ctx.env)?;
        let (wav, tmp, setting) = (
            ctx.work_dir.join("decoded.wav"),
            ctx.work_dir.clone(),
            ffmpeg_setting(ctx.env),
        );
        let (w, s) = (wav.clone(), src.clone());
        blocking(move || {
            let sr = A::SR.to_string();
            let args = |input: &str| -> Vec<String> {
                [
                    "-v",
                    "error",
                    "-i",
                    input,
                    "-vn",
                    "-ar",
                    &sr,
                    "-ac",
                    "1",
                    "-c:a",
                    "pcm_s16le",
                    &p(&w),
                ]
                .iter()
                .map(|a| a.to_string())
                .collect()
            };
            let first: Vec<String> = args(&p(&s));
            let first: Vec<&str> = first.iter().map(String::as_str).collect();
            let Err((msg, stderr)) = run_ff(&exe, &first) else {
                return Ok(());
            };
            if A::no_audio(&stderr) {
                return Err(StepError::permanent("it has no audio stream").with_kind("no audio"));
            }
            if !A::unreadable(&stderr) {
                return Err(StepError::permanent(msg));
            }
            let rescued = A::rescue(&s, &tmp, &setting, &|m: &str| {
                log::info!("audio.decode: {m}")
            })
            .map_err(py_err)?;
            let Some(extra) = rescued.args else {
                return Err(
                    StepError::permanent(format!("can't read it: {}", rescued.what))
                        .with_kind("unreadable"),
                );
            };
            let mut again: Vec<String> = vec!["-v".into(), "error".into()];
            again.extend(extra);
            again.extend(args(&p(&rescued.file)).into_iter().skip(2));
            let again: Vec<&str> = again.iter().map(String::as_str).collect();
            ff(&exe, &again).map(|_| ())
        })
        .await?;
        decoded(ctx, wav)
    }

    async fn measure(&self, ctx: &StepCtx<'_>, pcm: Pcm) -> Result<StepOutputs, StepError> {
        let exe = ffmpeg(ctx.env)?;
        let file = pcm.file.clone();
        let (q, floor, speech) = blocking(move || {
            let q = A::quality(&file).map_err(py_err)?;
            let (floor, speech) = levels(&exe, &file)?;
            Ok((pycompat::to_json(&Py::Dict(q)), floor, speech))
        })
        .await?;
        let mut facts = q;
        if let Value::Object(m) = &mut facts {
            m.insert("noise_floor_db".into(), json!(floor));
            m.insert("speech_db".into(), json!(speech));
            m.insert("lift".into(), json!(A::auto_lift(floor, speech)));
        }
        let mut out = StepOutputs::default();
        out.facts.push(NewFacts {
            source: FactSource::Derived,
            data: json!({"audio_quality": facts.clone()}),
            confidence: None,
        });
        Ok(out.value("facts", facts))
    }

    async fn restore(&self, ctx: &StepCtx<'_>, pcm: Pcm) -> Result<StepOutputs, StepError> {
        let cfg = settings(ctx.env)?;
        let asked = ctx
            .params
            .get("steps")
            .and_then(Value::as_str)
            .unwrap_or("auto")
            .to_string();
        let denoiser = match ctx
            .params
            .get("denoiser")
            .and_then(Value::as_str)
            .unwrap_or("")
        {
            "" => text(&cfg, "denoiser"),
            d => d.to_string(),
        };
        std::fs::create_dir_all(&ctx.work_dir).map_err(|e| StepError::transient(e.to_string()))?;
        let out_wav = ctx.work_dir.join("restored.wav");
        let o = A::restore::Options {
            device: text(&cfg, "device"),
            cache: fusion_pipeline::work::cache_dir(),
            audiosep_dir: text(&cfg, "audiosep_dir"),
            bandwidth_hz: None,
            threads: fusion_pipeline::work::number(cfg.get("threads")).max(1.0) as usize,
            hum_hz: None,
        };
        let (src, dst) = (pcm.file.clone(), out_wav.clone());
        let exe = ffmpeg(ctx.env)?;
        let applied = blocking(move || {
            let q = A::quality(&src).map_err(py_err)?;
            let ready: Vec<String> = A::restore::available()
                .into_iter()
                .filter(|(_, why)| why.is_empty())
                .map(|(k, _)| k.to_string())
                .collect();
            let steps =
                A::plan_steps(&asked, &Py::Dict(q.clone()), &ready, &denoiser).map_err(py_err)?;
            if steps.is_empty() {
                std::fs::copy(&src, &dst).map_err(|e| StepError::transient(e.to_string()))?;
                return Ok(json!({"steps": []}));
            }
            let mut o = o;
            o.bandwidth_hz =
                fusion_reads::py::number(q.get_str("bandwidth_hz").unwrap_or(&Py::None))
                    .map(|x| x as i64);
            o.hum_hz = fusion_reads::py::number(q.get_str("hum_hz").unwrap_or(&Py::None));
            let done = A::restore::run_steps(&src, &dst.with_extension("raw.wav"), &steps, &o)
                .map_err(py_err)?;
            // (back to 16 kHz mono for the next stage)
            let sr = A::SR.to_string();
            ff(
                &exe,
                &[
                    "-v",
                    "error",
                    "-i",
                    &p(&dst.with_extension("raw.wav")),
                    "-ar",
                    &sr,
                    "-ac",
                    "1",
                    "-c:a",
                    "pcm_s16le",
                    &p(&dst),
                ],
            )?;
            let _ = std::fs::remove_file(dst.with_extension("raw.wav"));
            Ok(pycompat::to_json(&Py::Dict(done)))
        })
        .await?;
        let mut out = StepOutputs::default();
        let key = key_for("restored", ctx, &json!(pcm.key));
        let v = keep_pcm(&mut out, &key, out_wav, &pcm.map)?;
        Ok(out.value("audio", v).value("facts", applied))
    }

    /// One ffmpeg filter over the audio, into a new stage's audio.
    async fn filtered(
        &self,
        ctx: &StepCtx<'_>,
        pcm: Pcm,
        name: &str,
        filter: Option<String>,
    ) -> Result<StepOutputs, StepError> {
        std::fs::create_dir_all(&ctx.work_dir).map_err(|e| StepError::transient(e.to_string()))?;
        let dst = ctx.work_dir.join(format!("{name}.wav"));
        let (src, d) = (pcm.file.clone(), dst.clone());
        let exe = ffmpeg(ctx.env)?;
        blocking(move || match filter {
            Some(f) => ff(
                &exe,
                &[
                    "-v",
                    "error",
                    "-i",
                    &p(&src),
                    "-af",
                    &f,
                    "-c:a",
                    "pcm_s16le",
                    &p(&d),
                ],
            )
            .map(|_| ()),
            None => std::fs::copy(&src, &d)
                .map(|_| ())
                .map_err(|e| StepError::transient(e.to_string())),
        })
        .await?;
        let mut out = StepOutputs::default();
        let key = key_for(name, ctx, &json!(pcm.key));
        let v = keep_pcm(&mut out, &key, dst, &pcm.map)?;
        Ok(out.value("audio", v))
    }

    async fn level(&self, ctx: &StepCtx<'_>, pcm: Pcm) -> Result<StepOutputs, StepError> {
        let asked = ctx
            .params
            .get("lift")
            .and_then(Value::as_str)
            .unwrap_or("auto")
            .to_string();
        let exe = ffmpeg(ctx.env)?;
        let file = pcm.file.clone();
        let lift = blocking(move || {
            let (floor, speech) = if matches!(asked.as_str(), "" | "auto") {
                levels(&exe, &file)?
            } else {
                (None, None)
            };
            Ok(lift_for(&asked, floor, speech))
        })
        .await?;
        let filter = if lift == "off" {
            None
        } else {
            A::level_filter(&lift)
        };
        self.filtered(ctx, pcm, "levelled", filter).await
    }

    async fn silence(&self, ctx: &StepCtx<'_>, pcm: Pcm) -> Result<StepOutputs, StepError> {
        let asked = ctx
            .params
            .get("cut")
            .and_then(Value::as_str)
            .unwrap_or("auto")
            .to_string();
        let exe = ffmpeg(ctx.env)?;
        let file = pcm.file.clone();
        let (spans, facts) = blocking(move || {
            let (floor, speech) = levels(&exe, &file)?;
            let Some(floor) = floor else {
                return Err(StepError::permanent("it's digital silence").with_kind("silent"));
            };
            let cut = match asked.as_str() {
                "" | "auto" => {
                    if matches!(A::auto_lift(Some(floor), speech), "strong" | "whisper") {
                        "gentle"
                    } else {
                        "normal"
                    }
                }
                c => c,
            }
            .to_string();
            let total = A::duration(&file).map_err(py_err)?;
            let (margin, shortest) = A::silence(&cut);
            let t = A::silence_threshold(floor, margin);
            let filter = A::silencedetect_filter(t, shortest);
            let (_, stderr) = ff(&exe, &["-i", &p(&file), "-af", &filter, "-f", "null", "-"])?;
            let spans = A::speech_segments_from_silencedetect(&stderr, total).map_err(py_err)?;
            Ok((
                spans,
                json!({"cut": cut, "threshold_db": t.to_f64(), "noise_floor_db": floor}),
            ))
        })
        .await?;
        let mut v = facts;
        v["spans"] = spans_value(&spans);
        Ok(StepOutputs::default().value("spans", v))
    }

    async fn vad(&self, ctx: &StepCtx<'_>, pcm: Pcm) -> Result<StepOutputs, StepError> {
        let m = models(ctx.env)?;
        let file = pcm.file.clone();
        let spans = blocking(move || {
            let (audio, sr) = fusion_pipeline::work::read_mono(&file).map_err(py_err)?;
            let s = m.silero_spans(&audio, sr).map_err(py_err)?;
            let sr = f64::from(sr);
            Ok(s.into_iter()
                .map(|(a, b)| (a as f64 / sr, b as f64 / sr))
                .collect::<Vec<_>>())
        })
        .await?;
        Ok(StepOutputs::default().value("spans", json!({"spans": spans_value(&spans)})))
    }

    async fn cut(
        &self,
        ctx: &StepCtx<'_>,
        pcm: Pcm,
        inputs: &Inputs,
    ) -> Result<StepOutputs, StepError> {
        let spans = spans_of(inputs.get("spans"));
        if spans.is_empty() {
            return Err(StepError::permanent("no spans to keep").with_kind("empty"));
        }
        std::fs::create_dir_all(&ctx.work_dir).map_err(|e| StepError::transient(e.to_string()))?;
        let dst = ctx.work_dir.join("kept.wav");
        let (src, d, sp) = (pcm.file.clone(), dst.clone(), spans.clone());
        let kept = blocking(move || A::cut_spans(&src, &sp, &d).map_err(py_err)).await?;
        let sr = f64::from(A::SR);
        let kept_s: Vec<(f64, f64)> = kept
            .iter()
            .map(|(a, b)| (*a as f64 / sr, *b as f64 / sr))
            .collect();
        let map = spans_to_original(&pcm.map, &kept_s);
        let mut out = StepOutputs::default();
        let key = key_for(
            "kept",
            ctx,
            &json!({"audio": pcm.key, "spans": spans_value(&spans)}),
        );
        let v = keep_pcm(&mut out, &key, dst, &map)?;
        Ok(out.value("audio", v))
    }

    async fn speech_check(&self, ctx: &StepCtx<'_>, pcm: Pcm) -> Result<StepOutputs, StepError> {
        let m = models(ctx.env)?;
        let file = pcm.file.clone();
        // (without inaVAMOS's models it says so and lets the audio through: no category, nothing skipped)
        let facts = match blocking(move || {
            fusion_pipeline::work::analyse(&m, &file, true, false).map_err(py_err)
        })
        .await
        {
            Ok(a) => json!({"category": a.category, "speech_s": round3(a.ina_speech_s)}),
            Err(e) if e.class == fusion_flow::FailureClass::Permanent => {
                json!({"category": null, "note": format!("not checked: {}", e.message)})
            }
            Err(e) => return Err(e),
        };
        let mut out = StepOutputs::default();
        out.facts.push(NewFacts {
            source: FactSource::Model,
            data: json!({"speech_check": facts.clone()}),
            confidence: None,
        });
        Ok(out.value("facts", facts))
    }

    async fn print(&self, pcm: Pcm) -> Result<StepOutputs, StepError> {
        let file = pcm.file.clone();
        let made =
            blocking(move || fusion_pipeline::work::print_wav(&file).map_err(py_err)).await?;
        Ok(StepOutputs::default().value("print", pycompat::to_json(&made)))
    }

    /// Whisper's own part, here or on another machine.
    async fn hear_at(
        &self,
        ctx: &StepCtx<'_>,
        place: &fusion_sandbox::Place,
        held: Option<&crate::away::Held>,
        mut hear: Hear,
        pcm: &Pcm,
    ) -> Result<Heard, StepError> {
        let model = std::mem::take(&mut hear.model);
        if place.is_remote() {
            let mut files = vec![TaskFile {
                name: "audio".into(),
                path: pcm.file.clone(),
                keep: false,
            }];
            // a model from Hugging Face is downloaded there; a file goes along, once
            if model.starts_with("hf:") {
                hear.model = model;
            } else {
                let mut path = model_file(&model)?;
                if fusion_pipeline::light::is(&path) {
                    // `light` is several models; one Whisper that knows every language goes along
                    path =
                        fusion_pipeline::light::get(fusion_pipeline::light::Part::Whisper, &|m| {
                            log::info!("{m}")
                        })
                        .map_err(|e| StepError::blocked("whisper model", e))?;
                }
                files.push(TaskFile {
                    name: "model".into(),
                    path,
                    keep: true,
                });
            }
            // the threads set here are for this machine's processor
            hear.threads = 0;
            let task = Task {
                kind: "asr.whisper".into(),
                version: 1,
                what: "whisper".into(),
                params: serde_json::to_value(&hear).map_err(|e| StepError::crash(e.to_string()))?,
                files,
                timeout: hear_limit(&pcm.file),
            };
            let out = match held {
                Some(held) => crate::away::send_held(ctx, held, task).await?,
                None => crate::away::send(ctx, place, task).await?,
            };
            serde_json::from_value(out).map_err(|e| {
                StepError::permanent(format!("the other machine's answer can't be read: {e}"))
            })
        } else {
            if model.starts_with("hf:") {
                hear.model = model;
            } else {
                hear.model = model_file(&model)?.to_string_lossy().into_owned();
            }
            let file = pcm.file.clone();
            hear_here(ctx, hear, file).await
        }
    }

    async fn whisper(
        &self,
        ctx: &StepCtx<'_>,
        pcm: Pcm,
        inputs: &Inputs,
    ) -> Result<StepOutputs, StepError> {
        let cfg = settings(ctx.env)?;
        let param = |k: &str| {
            ctx.params
                .get(k)
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string()
        };
        let model = match param("model") {
            m if m.is_empty() => text(&cfg, "model"),
            m => m,
        };
        let language = match param("language") {
            l if l.is_empty() => text(&cfg, "language"),
            l => l,
        };
        let mut hear = Hear {
            language: if language.is_empty() {
                "auto".into()
            } else {
                language.clone()
            },
            threads: match fusion_pipeline::work::number(cfg.get("threads")) {
                n if n >= 1.0 => n as i32,
                _ => 0,
            },
            beam_size: fusion_pipeline::work::number(cfg.get("beam_size")).max(1.0) as i32,
            with_context: cfg.get("with_context").truthy(),
            extra: shlex_split(&text(&cfg, "whisper_args")),
            spans: spans_of(inputs.get("spans")),
            model: String::new(),
        };
        hear.model.clone_from(&model);
        let segs = match crate::away::whereabouts(ctx.params) {
            Where::At(place) => self.hear_at(ctx, &place, None, hear, &pcm).await?,
            Where::Spread(pool) => loop {
                let held = crate::away::free_machine(ctx, "asr.whisper", pool.as_deref()).await?;
                match self
                    .hear_at(ctx, &held.place, Some(&held), hear.clone(), &pcm)
                    .await
                {
                    Err(e)
                        if held.place.is_remote()
                            && crate::away::machine_failed(&e)
                            && !ctx.cancel.is_cancelled() =>
                    {
                        log::warn!(
                            "whisper couldn't run on {}: {}; it goes to another machine",
                            held.place.text(),
                            e.message
                        );
                        held.rest();
                    }
                    out => break out?,
                }
            },
        };
        let lines: Vec<Value> = segs
            .iter()
            .flat_map(|(at, segs)| seg_lines(segs, &pcm.map, *at))
            .collect();
        let mut out = StepOutputs::default();
        for l in &lines {
            out.texts.push(NewText {
                kind: "speech".into(),
                text: l["text"].as_str().unwrap_or("").to_string(),
                t0: l["t0"].as_f64(),
                lang: Some(language.clone()).filter(|l| !l.is_empty() && l != "auto"),
                ..NewText::default()
            });
        }
        Ok(out.value("transcript", json!({"lines": lines, "language": language})))
    }

    async fn parakeet(
        &self,
        ctx: &StepCtx<'_>,
        pcm: Pcm,
        inputs: &Inputs,
    ) -> Result<StepOutputs, StepError> {
        let spans = spans_of(inputs.get("spans"));
        let file = pcm.file.clone();
        let cancel = ctx.cancel.clone();
        let heard = blocking(move || {
            let (audio, _) = fusion_pipeline::work::read_mono(&file).map_err(py_err)?;
            let sr = f64::from(A::SR);
            let spans = windows(&spans, parakeet::LONGEST);
            let cache = fusion_pipeline::work::cache_dir();
            let mut heard: Heard = Vec::new();
            for (a, b) in at_quiet(&audio, sr, &spans, parakeet::LONGEST) {
                if cancel.is_cancelled() {
                    return Err(StepError::cancelled());
                }
                let (i, j) = ((a * sr) as usize, ((b * sr) as usize).min(audio.len()));
                // too short to hold a word
                if j < i + A::SR as usize / 10 {
                    continue;
                }
                for h in parakeet::hear(&cache, &[&audio[i..j]])
                    .map_err(|e| StepError::permanent(e.to_string()))?
                {
                    heard.push((a, sentence_lines(&h.words, b - a)));
                }
            }
            Ok(heard)
        })
        .await?;
        let lines: Vec<Value> = heard
            .iter()
            .flat_map(|(at, segs)| seg_lines(segs, &pcm.map, *at))
            .collect();
        let mut out = StepOutputs::default();
        for l in &lines {
            out.texts.push(NewText {
                kind: "speech".into(),
                text: l["text"].as_str().unwrap_or("").to_string(),
                t0: l["t0"].as_f64(),
                ..NewText::default()
            });
        }
        Ok(out.value("transcript", json!({"lines": lines, "language": "auto"})))
    }

    async fn sensevoice(
        &self,
        ctx: &StepCtx<'_>,
        pcm: Pcm,
        inputs: &Inputs,
    ) -> Result<StepOutputs, StepError> {
        let app = app_of(ctx.env).ok_or_else(|| StepError::crash("the step has no app"))?;
        if !fusion_server::sensevoice::ready(&app.api) {
            return Err(StepError::blocked(
                "sensevoice",
                "SenseVoice's model isn't here yet: get it once in Settings › AI (or run SenseVoice on a recording)",
            ));
        }
        let rec = fusion_server::sensevoice::recognizer(&app.api).map_err(py_err)?;
        // lines on the audio's clock: the transcript's (back from the recording's clock), else spans, else pieces
        let file = pcm.file.clone();
        let map = pcm.map.clone();
        let lines: Vec<(f64, f64)> = match inputs
            .get("transcript")
            .and_then(|t| t.get("lines"))
            .and_then(Value::as_array)
        {
            Some(ls) => ls
                .iter()
                .filter_map(|l| Some((l.get("t0")?.as_f64()?, l.get("t1")?.as_f64()?)))
                .flat_map(|(a, b)| from_original(&map, a, b))
                .collect(),
            None => spans_of(inputs.get("spans")),
        };
        let heard = blocking(move || {
            let (audio, _) = fusion_pipeline::work::read_mono(&file).map_err(py_err)?;
            let sr = f64::from(A::SR);
            let total = audio.len() as f64 / sr;
            let pieces: Vec<(f64, f64)> = if lines.is_empty() {
                let mut v = Vec::new();
                let mut t = 0.0;
                while t < total {
                    v.push((t, (t + 20.0).min(total)));
                    t += 20.0;
                }
                v
            } else {
                lines
            };
            let mut out = Vec::new();
            let mut r = rec.lock().map_err(|_| StepError::crash("SenseVoice stopped after an earlier error"))?;
            for chunk in pieces.chunks(16) {
                let clips: Vec<&[f32]> = chunk
                    .iter()
                    .map(|(a, b)| {
                        let (i, j) = ((a * sr) as usize, ((b * sr) as usize).min(audio.len()));
                        &audio[i.min(j)..j]
                    })
                    .collect();
                let heard = r.listen(&clips).map_err(|e| StepError::permanent(e.to_string()))?;
                for ((a, b), h) in chunk.iter().zip(heard) {
                    // (its emotion is left out: no new node infers emotion)
                    out.push(json!({"t0": round3(to_original(&map, *a)), "t1": round3(to_original(&map, *b)),
                        "lang": h.lang, "event": h.event, "text": h.text}));
                }
            }
            Ok(out)
        })
        .await?;
        Ok(StepOutputs::default().value("lines", Value::Array(heard)))
    }

    async fn voices(
        &self,
        ctx: &StepCtx<'_>,
        pcm: Pcm,
        inputs: &Inputs,
    ) -> Result<StepOutputs, StepError> {
        let m = models(ctx.env)?;
        let file = pcm.file.clone();
        let map = pcm.map.clone();
        let sr = f64::from(A::SR);
        let spans: Vec<(i64, i64)> = spans_of(inputs.get("spans"))
            .into_iter()
            .map(|(a, b)| ((a * sr) as i64, (b * sr) as i64))
            .collect();
        let vp = blocking(move || {
            let s = if spans.is_empty() {
                None
            } else {
                Some(spans.as_slice())
            };
            fusion_pipeline::work::voiceprint(&m, &file, s).map_err(py_err)
        })
        .await?;
        let turns: Vec<Value> = vp
            .turns
            .iter()
            .map(|(a, b, who)| {
                json!({"t0": round3(to_original(&map, *a as f64 / sr)), "t1": round3(to_original(&map, *b as f64 / sr)),
                    "speaker": who})
            })
            .collect();
        let mut names: Vec<String> = vp.labels.clone();
        names.sort();
        names.dedup();
        let prints: Vec<Value> = names
            .iter()
            .map(|n| {
                let mine: Vec<&Vec<f32>> = vp
                    .labels
                    .iter()
                    .zip(&vp.embs)
                    .filter(|(l, _)| *l == n)
                    .map(|(_, e)| e)
                    .collect();
                let dim = mine.first().map_or(0, |e| e.len());
                let mut mean = vec![0.0f32; dim];
                for e in &mine {
                    for (m, x) in mean.iter_mut().zip(e.iter()) {
                        *m += x / mine.len() as f32;
                    }
                }
                json!({"speaker": n, "model": vp.model, "vector": mean})
            })
            .collect();
        Ok(StepOutputs::default()
            .value("speakers", json!({"turns": turns, "count": names.len()}))
            .value("voiceprints", Value::Array(prints)))
    }
}

/// A span on the recording's clock, on the audio's (the parts of it the audio holds).
pub fn from_original(map: &[(f64, f64)], a: f64, b: f64) -> Vec<(f64, f64)> {
    if map.is_empty() {
        return vec![(a, b)];
    }
    let mut out = Vec::new();
    let mut acc = 0.0;
    for &(s, e) in map {
        let (lo, hi) = (a.max(s), b.min(e));
        if hi > lo {
            out.push((acc + (lo - s), acc + (hi - s)));
        }
        acc += e - s;
    }
    out
}

/// whisper_args split as a shell would (quotes kept together).
fn shlex_split(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let (mut cur, mut quote, mut any) = (String::new(), None::<char>, false);
    for c in s.chars() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), c) => cur.push(c),
            (None, '"' | '\'') => {
                quote = Some(c);
                any = true;
            }
            (None, c) if c.is_whitespace() => {
                if any || !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                    any = false;
                }
            }
            (None, c) => cur.push(c),
        }
    }
    if any || !cur.is_empty() {
        out.push(cur);
    }
    out
}

#[async_trait::async_trait]
impl Step for Node {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    /// Whisper on another machine waits for that machine, not for this one's GPU or memory.
    fn lane(&self, params: &Value) -> String {
        match self.stage {
            Stage::Whisper => crate::away::lane(params),
            _ => None,
        }
        .unwrap_or_else(|| self.spec.lane())
    }

    fn memory_mb(&self, params: &Value) -> Option<u64> {
        if self.stage == Stage::Whisper && crate::away::lane(params).is_some() {
            return None;
        }
        self.spec.memory_mb
    }

    fn ready(&self, env: &StepEnv) -> Readiness {
        if app_of(env).is_none() {
            return Readiness::Blocked("app".into());
        }
        let ffmpeg_needed = !matches!(
            self.stage,
            Stage::Decode
                | Stage::Vad
                | Stage::SpeechCheck
                | Stage::Print
                | Stage::Whisper
                | Stage::Parakeet
                | Stage::SenseVoice
                | Stage::Voices
                | Stage::Cut
        );
        if ffmpeg_needed
            && fusion_reads::tools::find("ffmpeg", &ffmpeg_setting(env)).is_none()
            && !fusion_reads::fetch_ffmpeg::allowed(&fusion_config::Env::process())
        {
            return Readiness::Blocked("ffmpeg".into());
        }
        Readiness::Ready
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        if self.stage == Stage::Decode {
            return match self.decode(&ctx).await {
                // a silent video isn't a fault: what listens after it is skipped
                Err(e) if e.kind == "no audio" && ctx.resource.kind == "video" => {
                    Ok(StepOutputs::default().value("audio", Value::Null))
                }
                done => done,
            };
        }
        let pcm = read_pcm(&ctx, &inputs)?;
        let out = match self.stage {
            Stage::Decode => unreachable_decode(),
            Stage::Measure => self.measure(&ctx, pcm).await,
            Stage::Restore => self.restore(&ctx, pcm).await,
            Stage::Denoise => {
                self.filtered(&ctx, pcm, "denoised", Some(A::DENOISE.to_string()))
                    .await
            }
            Stage::Silence => self.silence(&ctx, pcm).await,
            Stage::Vad => self.vad(&ctx, pcm).await,
            Stage::Level => self.level(&ctx, pcm).await,
            Stage::Cut => self.cut(&ctx, pcm, &inputs).await,
            Stage::SpeechCheck => self.speech_check(&ctx, pcm).await,
            Stage::Print => self.print(pcm).await,
            Stage::Whisper => self.whisper(&ctx, pcm, &inputs).await,
            Stage::Parakeet => self.parakeet(&ctx, pcm, &inputs).await,
            Stage::SenseVoice => self.sensevoice(&ctx, pcm, &inputs).await,
            Stage::Voices => self.voices(&ctx, pcm, &inputs).await,
        };
        (ctx.progress)(1.0);
        out
    }
}

fn unreachable_decode() -> Result<StepOutputs, StepError> {
    Err(StepError::crash("decode runs before the audio is read"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_audio_is_cut_where_it_is_quiet() {
        // 50 s of sound with a pause at 24 to 24.5 s
        let sr = 1000.0;
        let x: Vec<f32> = (0..50_000)
            .map(|i| {
                if (24_000..24_500).contains(&i) {
                    0.0
                } else {
                    0.5
                }
            })
            .collect();
        let got = at_quiet(&x, sr, &[], 30.0);
        assert_eq!(got.len(), 2, "{got:?}");
        assert!((24.0..24.5).contains(&got[0].1), "{got:?}");
        assert_eq!(got[1], (got[0].1, 50.0));
        // short spans stay as they are
        let short = [(1.0, 3.0), (5.0, 9.0)];
        assert_eq!(at_quiet(&x, sr, &short, 30.0), short);
    }

    #[test]
    fn words_become_sentences() {
        let w: Vec<(f64, String)> = [
            (0.0, "Good"),
            (0.3, "morning."),
            (0.9, "We"),
            (1.2, "start"),
            (4.0, "now"),
        ]
        .map(|(t, w)| (t, w.to_string()))
        .to_vec();
        let got = sentence_lines(&w, 5.0);
        let said: Vec<&str> = got.iter().map(|l| l.2.as_str()).collect();
        assert_eq!(said, ["Good morning.", "We start", "now"]);
        assert_eq!(got[1].0, Some(0.9));
        assert!(got[0].1 <= got[1].0 && got[2].1 <= Some(5.0), "{got:?}");
    }

    #[test]
    fn lines_agree_by_their_words() {
        assert_eq!(agreement("Hello there, Ali!", "hello there ali"), 1.0);
        assert_eq!(agreement("", ""), 1.0);
        assert_eq!(agreement("one two three four", "one two"), 0.5);
        assert_eq!(agreement("budget review", ""), 0.0);
    }

    #[test]
    fn times_go_back_to_the_recordings_clock() {
        // the audio holds 10..20 and 30..40 of the recording
        let map = [(10.0, 20.0), (30.0, 40.0)];
        assert_eq!(to_original(&map, 0.0), 10.0);
        assert_eq!(to_original(&map, 5.0), 15.0);
        assert_eq!(to_original(&map, 15.0), 35.0);
        assert_eq!(to_original(&[], 7.5), 7.5);
        // a span across the cut is two spans of the recording
        assert_eq!(
            spans_to_original(&map, &[(8.0, 12.0)]),
            vec![(18.0, 20.0), (30.0, 32.0)]
        );
        // and back
        assert_eq!(
            from_original(&map, 18.0, 32.0),
            vec![(8.0, 10.0), (10.0, 12.0)]
        );
        assert_eq!(from_original(&map, 0.0, 5.0), vec![]);
        // spans read from either shape
        assert_eq!(
            spans_of(Some(&json!({"spans": [[0, 1.5], [2, 1]]}))),
            vec![(0.0, 1.5)]
        );
        assert_eq!(spans_of(Some(&json!([[3, 4]]))), vec![(3.0, 4.0)]);
        assert_eq!(
            shlex_split("-et 2.8 --prompt 'hello there'"),
            vec!["-et", "2.8", "--prompt", "hello there"]
        );
    }

    #[test]
    fn spans_are_grouped_into_whisper_windows() {
        let spans = [
            (0.0, 2.0),
            (3.0, 10.0),
            (12.0, 27.0),
            (30.0, 40.0),
            (41.0, 100.0),
        ];
        assert_eq!(
            windows(&spans, 28.0),
            vec![(0.0, 27.0), (30.0, 40.0), (41.0, 100.0)]
        );
        assert!(windows(&[], 28.0).is_empty());
    }
}
