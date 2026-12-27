//! Voice chat's routes (`/api/voice…`, ADR-131): what you say heard by the built-in whisper.cpp (the
//! transcription's own model and settings), replies spoken by the system's synthesizer (fusion-voice:
//! AVSpeechSynthesizer on macOS), and the voice settings (`voice.json` in Fusion's home).
//!
//! The web app records and plays; this only turns audio into words and words into audio. Nothing is kept: the
//! recording and the spoken reply live only for the request.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use fusion_reads::api::{Api, Reply, Request};
use fusion_voice::VoiceSettings;
use pycompat::{Dict, Py};

pub const ROUTES: [&str; 6] = [
    "GET /api/voice",
    "PUT /api/voice/settings",
    "POST /api/voice/transcribe",
    "POST /api/voice/speak",
    "POST /api/voice/warm",
    "GET /api/voice/voices",
];

/// The most a recording may hold: 16 kHz, 16-bit mono, 8 minutes (the request body allowed for it).
pub const MAX_BODY: usize = 16 * 1024 * 1024;
/// The most text a reply sends to the synthesizer at once.
const MAX_SPEAK: usize = 6000;

fn s(v: &str) -> Py {
    Py::Str(v.into())
}

fn json(v: &impl serde::Serialize) -> Py {
    serde_json::to_string(v)
        .ok()
        .and_then(|t| pycompat::json_loads(&t).ok())
        .unwrap_or(Py::None)
}

fn text(cfg: &fusion_config::Settings, k: &str) -> String {
    fusion_pipeline::work::text(cfg.get(k)).trim().to_string()
}

/// Why the model can't be had: a path set by hand to a file that isn't there.
fn no_model(set: &str) -> String {
    format!(
        "There's no speech model at '{set}'. Set one in Settings › Speech to text › Model, then try the microphone again."
    )
}

/// The speech model's download, while one runs (its last line of progress) or once it failed (why).
static FETCH: std::sync::Mutex<Option<Result<String, String>>> = std::sync::Mutex::new(None);

fn fetch_state() -> std::sync::MutexGuard<'static, Option<Result<String, String>>> {
    FETCH
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The whisper model speech is heard with: the transcription's (Settings › Speech to text › Model). One that isn't
/// on this computer yet starts downloading in the background, and the person is told to try again: a request
/// doesn't wait on gigabytes.
fn model(cfg: &fusion_config::Settings) -> Result<PathBuf, String> {
    let set = text(cfg, "model");
    match fusion_pipeline::preflight::speech_model_file(&set) {
        Ok((p, true)) => return Ok(p),
        Ok((_, false)) => {}
        Err(_) => return Err(no_model(&set)),
    }
    Err(downloading(move |log| {
        fusion_pipeline::preflight::speech_model(&set, log)
    }))
}

/// Starts a download in the background, or looks at the one that runs: what to tell the person.
fn downloading(
    get: impl FnOnce(&dyn Fn(&str)) -> Result<PathBuf, String> + Send + 'static,
) -> String {
    let mut st = fetch_state();
    let said = match st.as_ref() {
        Some(Ok(progress)) => {
            return format!(
                "Fusion is downloading the speech model{progress}. Try again when it's done."
            );
        }
        Some(Err(why)) => format!("The last try didn't work: {why}. "),
        None => String::new(),
    };
    *st = Some(Ok(String::new()));
    drop(st);
    std::thread::spawn(move || {
        let got = get(&|m| {
            fusion_reads::logs::info(&format!("voice: {m}"));
            // "  name: 120 / 2951 MB"
            if let Some((_, at)) = m.rsplit_once(": ").filter(|(_, at)| at.ends_with("MB")) {
                *fetch_state() = Some(Ok(format!(" ({at})")));
            }
        });
        *fetch_state() = got.err().map(Err);
    });
    format!("{said}Fusion is downloading the speech model now (once). Try again when it's done.")
}

fn opts(
    cfg: &fusion_config::Settings,
    voice: &VoiceSettings,
    language: &str,
) -> Result<fusion_pipeline::whisper::Opts, String> {
    let language = [language, voice.language.as_str(), &text(cfg, "language")]
        .into_iter()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("auto")
        .to_string();
    Ok(fusion_pipeline::whisper::Opts {
        model: model(cfg)?,
        language,
        threads: threads(cfg),
        // short turns: a beam of at most 5 keeps the wait short without losing words
        beam_size: (fusion_pipeline::work::number(cfg.get("beam_size")).max(1.0) as i32).min(5),
        with_context: false,
        extra: shlex::split(&text(cfg, "whisper_args")).unwrap_or_default(),
    })
}

/// What was said, as words (16 kHz mono samples in).
fn hear(o: &fusion_pipeline::whisper::Opts, samples: &[f32]) -> Result<String, String> {
    if fusion_pipeline::light::is(&o.model) {
        // `light` is several models: one that isn't here yet downloads in the background too
        let get = |part| {
            if fusion_pipeline::light::here(part) {
                fusion_pipeline::light::get(part, &|_| {})
            } else {
                Err(downloading(move |log| {
                    fusion_pipeline::light::get(part, log)
                }))
            }
        };
        let segs = fusion_pipeline::light::transcribe(o, samples, |_| {}, || false, &get)?;
        return Ok(words_of(&segs));
    }
    // no capturing abort callback: whisper-rs keeps a pointer to it past its life (see fusion-whisper notes)
    let segs = fusion_pipeline::whisper::transcribe(o, samples, |_| {}, || false)?;
    Ok(words_of(&segs))
}

fn words_of(segs: &[fusion_reads::text::Seg]) -> String {
    segs.iter()
        .map(|x| x.2.trim())
        .filter(|t| !t.is_empty() && !is_noise(t))
        .collect::<Vec<_>>()
        .join(" ")
}

/// One cleaned clip heard again for Repair (`fusion_server::repair::HEAR`): the transcription's model and beam, on the
/// clip alone. The model downloads first when it isn't here: this is a background job, and says so.
pub fn hear_clip(
    cfg: &fusion_config::Settings,
    wav: &std::path::Path,
    language: &str,
) -> fusion_config::Result<Vec<fusion_reads::text::Seg>> {
    let failed = |e: String| fusion_config::PyError::new("RuntimeError", e);
    let model = fusion_pipeline::preflight::speech_model(&text(cfg, "model"), &|m| {
        fusion_reads::logs::info(&format!("repair: {m}"));
    })
    .map_err(failed)?;
    let (samples, _) = fusion_pipeline::work::read_mono(wav)?;
    let o = fusion_pipeline::whisper::Opts {
        model,
        language: language.to_string(),
        threads: threads(cfg),
        beam_size: fusion_pipeline::work::number(cfg.get("beam_size")).max(1.0) as i32,
        with_context: false,
        extra: shlex::split(&text(cfg, "whisper_args")).unwrap_or_default(),
    };
    fusion_pipeline::whisper::transcribe(&o, &samples, |_| {}, || false).map_err(failed)
}

fn threads(cfg: &fusion_config::Settings) -> i32 {
    match fusion_pipeline::work::number(cfg.get("threads")) {
        n if n >= 1.0 => n as i32,
        _ => std::thread::available_parallelism().map_or(4, |n| n.get().min(8)) as i32,
    }
}

/// whisper's words for silence and noise ("[BLANK_AUDIO]", "(music)", "♪"): not something you said.
fn is_noise(t: &str) -> bool {
    let t = t.trim();
    (t.starts_with('[') && t.ends_with(']'))
        || (t.starts_with('(') && t.ends_with(')'))
        || t.chars().all(|c| !c.is_alphanumeric())
}

fn scratch(home: &Path) -> PathBuf {
    home.join("voice")
}

/// Fusion's own voices (Kokoro's and Pocket TTS's, [`fusion_ml::speech`]), as the system's are listed.
fn own_voices() -> Vec<fusion_voice::Voice> {
    fusion_ml::speech::VOICES
        .iter()
        .map(|v| fusion_voice::Voice {
            id: v.id.into(),
            name: v.name(),
            language: v.language.into(),
            quality: "default".into(),
        })
        .collect()
}

/// `words` as a WAV in one of Fusion's own voices, or what went wrong and its status.
fn own(words: &str, voice: &str, rate: f32) -> Result<Vec<u8>, (String, u16)> {
    use fusion_ml::speech;
    let voice = speech::Voice::of(voice)
        .ok_or_else(|| (format!("There's no voice called {voice}."), 400))?;
    let cache = fusion_pipeline::work::cache_dir();
    let said = speech::speak(&cache, words, voice, rate, &|| false)
        .map_err(|e| (format!("That couldn't be read aloud: {e}"), 500))?;
    Ok(fusion_voice::wav::encode(&said, speech::RATE))
}

fn spoken(wav: Vec<u8>) -> Reply {
    Reply::Raw {
        status: 200,
        headers: vec![
            ("Content-Type".into(), "audio/wav".into()),
            ("Cache-Control".into(), "no-store".into()),
        ],
        body: wav,
    }
}

fn view(home: &Path, cfg: Option<&fusion_config::Settings>) -> Py {
    let settings = fusion_voice::settings::load(home);
    let mut d = Dict::new();
    d.insert(s("settings"), json(&settings));
    d.insert(s("system_voice"), Py::Bool(fusion_voice::available()));
    // (looking doesn't start a download: the microphone does)
    let found = cfg.map(|c| {
        let set = text(c, "model");
        fusion_pipeline::preflight::speech_model_file(&set).map_err(|_| no_model(&set))
    });
    let (ready, why, name) = match found {
        Some(Ok((p, _))) => (
            true,
            String::new(),
            p.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
        ),
        Some(Err(e)) => (false, e, String::new()),
        None => (
            false,
            "Fusion's settings couldn't be read.".into(),
            String::new(),
        ),
    };
    d.insert(s("hearing"), Py::Bool(ready));
    d.insert(s("hearing_problem"), s(&why));
    d.insert(s("hearing_model"), s(&name));
    Py::Dict(d)
}

/// `/api/voice…` (`fusion_reads::api::Extra`).
pub fn route(api: &Arc<Api>, route: &str, req: &Request) -> Option<fusion_config::Result<Reply>> {
    if !ROUTES.contains(&route) {
        return None;
    }
    let home = fusion_reads::api::home(api);
    let fail = |m: &str, code: u16| Some(Ok(fusion_reads::api::fail(m, code)));
    match route {
        "GET /api/voice" => {
            let cfg = api.cfg().ok();
            Some(Ok(Reply::ok(view(&home, cfg.as_deref()))))
        }
        "GET /api/voice/voices" if req.q("from") == Some("kokoro") => {
            Some(Ok(Reply::ok(json(&own_voices()))))
        }
        "GET /api/voice/voices" => Some(Ok(Reply::ok(json(&fusion_voice::voices())))),
        "PUT /api/voice/settings" => {
            let mut now =
                serde_json::to_value(fusion_voice::settings::load(&home)).unwrap_or_default();
            let Ok(body) = serde_json::from_slice::<serde_json::Value>(&req.body) else {
                return fail("The voice settings weren't JSON.", 400);
            };
            if let (Some(o), Some(b)) = (now.as_object_mut(), body.as_object()) {
                for (k, v) in b {
                    o.insert(k.clone(), v.clone());
                }
            }
            let Ok(next) = serde_json::from_value::<VoiceSettings>(now) else {
                return fail(
                    "Those voice settings aren't valid: the mode is push-to-talk or hands-free, and the pace a number from 0.5 to 2.",
                    400,
                );
            };
            let next = next.clean();
            if let Err(e) = fusion_voice::settings::save(&home, &next) {
                return fail(&format!("The voice settings weren't saved: {e}"), 500);
            }
            let cfg = api.cfg().ok();
            Some(Ok(Reply::ok(view(&home, cfg.as_deref()))))
        }
        "POST /api/voice/warm" => {
            // load the speech model now (a second of silence), so the first thing said isn't kept waiting
            let cfg = match api.cfg() {
                Ok(c) => c,
                Err(e) => return Some(Err(e)),
            };
            let voice = fusion_voice::settings::load(&home);
            let started = Instant::now();
            let r = opts(&cfg, &voice, "").and_then(|o| {
                if fusion_pipeline::light::is(&o.model) {
                    fusion_pipeline::light::warm(&o).map(|()| String::new())
                } else {
                    hear(&o, &[0.0f32; 16000])
                }
            });
            Some(Ok(match r {
                Ok(_) => {
                    let mut d = Dict::new();
                    d.insert(s("ready"), Py::Bool(true));
                    d.insert(
                        s("ms"),
                        Py::Int((started.elapsed().as_millis() as i64).into()),
                    );
                    Reply::ok(Py::Dict(d))
                }
                Err(e) => fusion_reads::api::fail(&e, 409),
            }))
        }
        "POST /api/voice/transcribe" => {
            let (samples, rate) = match fusion_voice::wav::decode(&req.body) {
                Ok(x) => x,
                Err(e) => return fail(&e, 400),
            };
            let samples = fusion_voice::wav::resample(&samples, rate, 16000);
            let seconds = samples.len() as f64 / 16000.0;
            let cfg = match api.cfg() {
                Ok(c) => c,
                Err(e) => return Some(Err(e)),
            };
            let voice = fusion_voice::settings::load(&home);
            let o = match opts(&cfg, &voice, req.q("language").unwrap_or("")) {
                Ok(o) => o,
                Err(e) => return fail(&e, 409),
            };
            let started = Instant::now();
            // too short or too quiet to be words: nothing heard (whisper would make something up)
            let loud = samples.iter().fold(0.0f32, |m, x| m.max(x.abs()));
            let words = if seconds < 0.3 || loud < 0.01 {
                String::new()
            } else {
                match hear(&o, &samples) {
                    Ok(t) => t,
                    Err(e) => return fail(&format!("What you said couldn't be heard: {e}"), 500),
                }
            };
            let mut d = Dict::new();
            d.insert(s("text"), s(&words));
            d.insert(s("language"), s(&o.language));
            d.insert(s("seconds"), Py::Float((seconds * 100.0).round() / 100.0));
            d.insert(
                s("ms"),
                Py::Int((started.elapsed().as_millis() as i64).into()),
            );
            Some(Ok(Reply::ok(Py::Dict(d))))
        }
        _ => {
            // POST /api/voice/speak {text, voice?, rate?, markdown?}
            let Ok(body) = serde_json::from_slice::<serde_json::Value>(&req.body) else {
                return fail("Send {\"text\": \"…\"} to be spoken.", 400);
            };
            let saved = fusion_voice::settings::load(&home);
            let raw = body.get("text").and_then(|v| v.as_str()).unwrap_or("");
            let words = if body
                .get("markdown")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(true)
            {
                fusion_voice::speakable(raw)
            } else {
                raw.to_string()
            };
            let words: String = words.chars().take(MAX_SPEAK).collect();
            if words.trim().is_empty() {
                return fail("There's nothing to say.", 400);
            }
            let voice = body
                .get("voice")
                .and_then(|v| v.as_str())
                .map_or(saved.voice.clone(), str::to_string);
            let rate = body
                .get("rate")
                .and_then(serde_json::Value::as_f64)
                .map_or(saved.rate, |r| r as f32);
            let engine = body
                .get("engine")
                .and_then(|v| v.as_str())
                .unwrap_or(&saved.engine);
            if engine == "kokoro" {
                return Some(Ok(match own(&words, &voice, rate) {
                    Ok(wav) => spoken(wav),
                    Err((e, code)) => fusion_reads::api::fail(&e, code),
                }));
            }
            if !fusion_voice::available() {
                return fail(
                    "This computer has no speech synthesizer Fusion can use: replies are spoken by the browser.",
                    501,
                );
            }
            Some(Ok(
                match fusion_voice::speak(&words, &voice, rate, &scratch(&home)) {
                    Ok(wav) => spoken(wav),
                    Err(e) => fusion_reads::api::fail(&e, 500),
                },
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whispers_silence_markers_are_not_words() {
        for t in ["[BLANK_AUDIO]", "(music)", "♪ ♪", " ... "] {
            assert!(is_noise(t), "{t}");
        }
        assert!(!is_noise("Who called on Monday?"));
    }

    #[test]
    fn fusions_own_voices_are_listed_and_checked() {
        assert!(
            own_voices()
                .iter()
                .any(|v| v.id == "bf_emma" && v.name == "Emma")
        );
        assert_eq!(own("Hello.", "nobody", 1.0).map_err(|e| e.1), Err(400));
    }

    #[test]
    fn the_routes_are_all_answered_here() {
        assert!(ROUTES.iter().all(|r| r.contains("/api/voice")));
        assert_eq!(ROUTES.len(), 6);
    }
}
