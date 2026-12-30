//! Voice chat's routes (`/api/voice…`, ADR-131 and ADR-155): what you say heard while you say it, by Apple's on-device
//! recognition where it knows the language (macOS 26 and later) or the transcription's own model (`fusion_voice::turn`
//! decides), replies spoken by the system's synthesizer or Fusion's own voices, and the voice settings (`voice.json` in
//! Fusion's home).
//!
//! The web app records and plays; this only turns audio into words and words into audio. Nothing is kept: what's said
//! lives in memory until it's heard, and a spoken reply only for its request.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use fusion_reads::api::{Api, Reply, Request};
use fusion_voice::apple::{self, Languages};
use fusion_voice::turn::{self, Hearer, Turn};
use fusion_voice::{VoiceSettings, pick};
use pycompat::{Dict, Py};

pub const ROUTES: [&str; 8] = [
    "GET /api/voice",
    "PUT /api/voice/settings",
    "POST /api/voice/transcribe",
    "POST /api/voice/hear",
    "POST /api/voice/language",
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
static FETCH: Fetching = Mutex::new(None);
/// The same for the model that speaks Punjabi and Urdu.
static FETCH_SPEAKER: Fetching = Mutex::new(None);

type Fetching = Mutex<Option<Result<String, String>>>;

fn state_of(f: &'static Fetching) -> MutexGuard<'static, Option<Result<String, String>>> {
    f.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Start (or go on with) the download of the voices that speak Punjabi and Urdu, and your own; what to say meanwhile.
pub(crate) fn fetch_speaker() -> String {
    fetching(
        &FETCH_SPEAKER,
        "the voice for Punjabi, Urdu and your own voice (1.1 GB)",
        |log| {
            fusion_ml::zonos::fetch(&fusion_pipeline::work::cache_dir(), log)
                .map_err(|e| e.to_string())
        },
    )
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
    fetching(&FETCH, "the speech model", get)
}

fn fetching(
    state: &'static Fetching,
    what: &'static str,
    get: impl FnOnce(&dyn Fn(&str)) -> Result<PathBuf, String> + Send + 'static,
) -> String {
    let mut st = state_of(state);
    let said = match st.as_ref() {
        Some(Ok(progress)) => {
            return format!("Fusion is downloading {what}{progress}. Try again when it's done.");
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
                *state_of(state) = Some(Ok(format!(" ({at})")));
            }
        });
        *state_of(state) = got.err().map(Err);
    });
    format!("{said}Fusion is downloading {what} now (once). Try again when it's done.")
}

pub(crate) fn opts(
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

/// Set to stop a hearing that's no longer wanted: the clip has grown, and the whole of it is heard next.
static HURRY: LazyLock<Arc<AtomicBool>> = LazyLock::new(Arc::default);

/// What was said, as words (16 kHz mono samples in). `partial`: [`HURRY`] stops it.
pub(crate) fn hear(
    o: &fusion_pipeline::whisper::Opts,
    samples: &[f32],
    partial: bool,
) -> Result<String, String> {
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
        let segs = if partial {
            fusion_pipeline::light::transcribe(
                o,
                samples,
                |_| {},
                || HURRY.load(Ordering::Relaxed),
                &get,
            )?
        } else {
            fusion_pipeline::light::transcribe(o, samples, |_| {}, || false, &get)?
        };
        return Ok(words_of(&segs));
    }
    let stop = partial.then(|| HURRY.clone());
    let segs = fusion_pipeline::whisper::transcribe(o, samples, |_| {}, stop)?;
    Ok(words_of(&segs))
}

/// The live page's sound (`fusion_steps::live_words`), heard by the speech model recordings are transcribed with.
pub(crate) fn hear_live(samples: &[f32], language: &str) -> Result<(String, String), String> {
    let place = crate::place::get();
    let api = fusion_reads::api::shared(place.env.clone(), place.config.clone(), place.db.clone());
    let cfg = api.cfg().map_err(|e| e.message)?;
    let voice = VoiceSettings {
        language: String::new(),
        ..VoiceSettings::default()
    };
    // (no language given: the recordings' own setting is for recordings, so the model tells by itself)
    let language = if language.is_empty() {
        "auto"
    } else {
        language
    };
    let o = opts(&cfg, &voice, language)?;
    let name = o
        .model
        .file_stem()
        .map(|n| n.to_string_lossy().trim_start_matches("ggml-").to_string())
        .unwrap_or_default();
    Ok((hear(&o, samples, false)?, name))
}

/// The transcription's model, for what's said ([`fusion_voice::turn`]).
struct Own {
    cfg: Arc<fusion_config::Settings>,
    voice: VoiceSettings,
}

impl Hearer for Own {
    fn hear(&self, samples: &[f32], language: &str, partial: bool) -> Result<String, String> {
        if partial {
            HURRY.store(false, Ordering::Relaxed);
        }
        hear(&opts(&self.cfg, &self.voice, language)?, samples, partial)
    }

    fn tell(&self, samples: &[f32]) -> Result<Vec<(String, f32)>, String> {
        // (a model that isn't here isn't fetched only to check on Apple's)
        let set = text(&self.cfg, "model");
        let (file, true) = fusion_pipeline::preflight::speech_model_file(&set)? else {
            return Err(no_model(&set));
        };
        let odds = fusion_pipeline::whisper::languages(&file, samples, threads(&self.cfg))?;
        Ok(odds.into_iter().map(|(l, p)| (l.to_string(), p)).collect())
    }

    fn hurry(&self) {
        HURRY.store(true, Ordering::Relaxed);
    }
}

/// The languages Apple hears on this computer. Asking takes a moment, so what's known is kept; a model fetched since is
/// added by [`fetch_apple`].
fn apples() -> MutexGuard<'static, Languages> {
    static KNOWN: OnceLock<Mutex<Languages>> = OnceLock::new();
    KNOWN
        .get_or_init(|| Mutex::new(apple::languages()))
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

/// Apple's model for a language, fetched by macOS in the background, once at a time. Until it's here Fusion's hears.
fn fetch_apple(language: String) {
    static BUSY: AtomicBool = AtomicBool::new(false);
    if BUSY.swap(true, Ordering::AcqRel) {
        return;
    }
    std::thread::spawn(move || {
        fusion_reads::logs::info(&format!(
            "voice: macOS is fetching Apple's speech model for {language}"
        ));
        match apple::fetch(&language) {
            Ok(()) => *apples() = apple::languages(),
            Err(e) => {
                fusion_reads::logs::info(&format!(
                    "voice: Apple's speech model for {language} didn't arrive ({e}), so Fusion's own hears it"
                ));
                // not again until Fusion next starts
                apples().can.retain(|l| *l != language);
            }
        }
        BUSY.store(false, Ordering::Release);
    });
}

/// What's being said now, by the page's own name for it.
struct Said {
    turn: Arc<Turn>,
    seen: Instant,
}

fn turns() -> MutexGuard<'static, HashMap<String, Said>> {
    static TURNS: OnceLock<Mutex<HashMap<String, Said>>> = OnceLock::new();
    TURNS
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

/// The longest one thing said may be, and how long one that nobody finishes is kept.
const LONGEST: f64 = 8.0 * 60.0;
const FORGOTTEN: Duration = Duration::from_secs(60);
/// How many may be said at once (each page and phone has one).
const AT_ONCE: usize = 16;

/// `POST /api/voice/language`, a WAV of the first seconds of something said: which languages it could be, likeliest
/// first (`{"odds": [["ur", 0.93], …]}`). A phone that hears by itself asks whether it's its own language (ADR-155).
fn language_route(api: &Arc<Api>, home: &Path, req: &Request) -> fusion_config::Result<Reply> {
    let samples = match fusion_voice::wav::decode(&req.body) {
        Ok((x, rate)) => fusion_voice::wav::resample(&x, rate, 16000),
        Err(e) => return Ok(fusion_reads::api::fail(&e, 400)),
    };
    let own = Own {
        cfg: api.cfg()?,
        voice: fusion_voice::settings::load(home),
    };
    let mut odds = match own.tell(&samples) {
        Ok(o) => o,
        Err(e) => return Ok(fusion_reads::api::fail(&e, 409)),
    };
    odds.sort_by(|a, b| b.1.total_cmp(&a.1));
    let row = |(l, p): (String, f32)| Py::List(vec![s(&l), Py::Float(f64::from(p))]);
    let mut d = Dict::new();
    d.insert(
        s("odds"),
        Py::List(odds.into_iter().take(8).map(row).collect()),
    );
    Ok(Reply::ok(Py::Dict(d)))
}

/// `POST /api/voice/hear?id=…[&last=1][&language=…][&system=en-AU][&drop=1]`, a WAV of the sound since the last call: the
/// words so far, and with `last` all of them.
fn hear_route(api: &Arc<Api>, home: &Path, req: &Request) -> fusion_config::Result<Reply> {
    let fail = |m: &str, code: u16| Ok(fusion_reads::api::fail(m, code));
    let id = req.q("id").unwrap_or("").to_string();
    if id.is_empty() || id.len() > 64 {
        return fail("Say which turn this sound belongs to (?id=…).", 400);
    }
    if req.q("drop").is_some() {
        turns().remove(&id);
        return Ok(Reply::ok(Py::Dict(Dict::new())));
    }
    let samples = if req.body.is_empty() {
        Vec::new()
    } else {
        match fusion_voice::wav::decode(&req.body) {
            Ok((x, rate)) => fusion_voice::wav::resample(&x, rate, 16000),
            Err(e) => return fail(&e, 400),
        }
    };
    let last = req.q("last").is_some();
    let known = {
        let mut all = turns();
        all.retain(|k, s| *k == id || s.seen.elapsed() < FORGOTTEN);
        all.get_mut(&id).map(|s| {
            s.seen = Instant::now();
            s.turn.clone()
        })
    };
    let turn = match known {
        Some(t) => t,
        None if req.q("next").is_some() => {
            // Fusion restarted, or it was silent for a minute: the page has all the sound and sends it whole
            return fail("Fusion lost the start of what you said.", 410);
        }
        None => {
            let cfg = api.cfg()?;
            let voice = fusion_voice::settings::load(home);
            let set = [
                req.q("language").unwrap_or(""),
                voice.language.as_str(),
                &text(&cfg, "language"),
            ]
            .into_iter()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .unwrap_or("")
            .to_string();
            let plan = turn::plan(
                &voice.hearing,
                &set,
                req.q("system").unwrap_or(""),
                &apples(),
            );
            if let Some(l) = &plan.fetch {
                fetch_apple(l.clone());
            }
            // Fusion's own model has to be here when Apple's doesn't hear this
            if plan.apple.is_none()
                && let Err(e) = model(&cfg)
            {
                return fail(&e, 409);
            }
            let t = Turn::new(plan, Arc::new(Own { cfg, voice }));
            let mut all = turns();
            if all.len() >= AT_ONCE {
                return fail(
                    "Too many microphones are talking to Fusion at once. Try again in a minute.",
                    429,
                );
            }
            all.insert(
                id.clone(),
                Said {
                    turn: t.clone(),
                    seen: Instant::now(),
                },
            );
            t
        }
    };
    let started = Instant::now();
    let too_long = turn.seconds() > LONGEST;
    let now = if too_long {
        turn::Now::default()
    } else {
        turn.add(&samples)
    };
    let now = if last || too_long {
        let r = turn.finish();
        turns().remove(&id);
        match r {
            Ok(n) => n,
            Err(e) => return fail(&format!("What you said couldn't be heard: {e}"), 500),
        }
    } else {
        now
    };
    let mut d = Dict::new();
    d.insert(s("text"), s(&now.text));
    d.insert(s("by"), s(now.by));
    d.insert(s("last"), Py::Bool(last || too_long));
    d.insert(
        s("seconds"),
        Py::Float((turn.seconds() * 100.0).round() / 100.0),
    );
    d.insert(
        s("ms"),
        Py::Int((started.elapsed().as_millis() as i64).into()),
    );
    Ok(Reply::ok(Py::Dict(d)))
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
    fusion_pipeline::whisper::transcribe(&o, &samples, |_| {}, None).map_err(failed)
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

/// Fusion's own voices ([`fusion_ml::speech`]), as the system's are listed.
fn own_voices() -> Vec<fusion_voice::Voice> {
    fusion_ml::speech::Voice::here()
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
    if let Some(why) = crate::storage_features::off_now("speak") {
        return Err((why, 409));
    }
    let voice = speech::Voice::of(voice)
        .ok_or_else(|| (format!("There's no voice called {voice}."), 400))?;
    if voice.id == speech::OWN && fusion_ml::zonos::own().is_none() {
        let why = "Fusion doesn't have your voice yet. Record it in Settings \u{203a} Languages and speech \u{203a} My voice.";
        return Err((why.into(), 409));
    }
    let cache = fusion_pipeline::work::cache_dir();
    // (a request doesn't wait for a gigabyte)
    if voice.model() == fusion_ml::zonos::MODEL_NAME && !fusion_ml::zonos::is_here(&cache) {
        return Err((fetch_speaker(), 409));
    }
    let said = speech::speak(&cache, words, voice, rate, &|| false)
        .map_err(|e| (format!("That couldn't be read aloud: {e}"), 500))?;
    Ok(fusion_voice::wav::encode_made(
        &said,
        speech::RATE,
        1,
        fusion_voice::wav::made_by(voice.id == speech::OWN),
    ))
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
    let heard_by_apple = settings.hearing != "fusion";
    let known = if heard_by_apple {
        apples().clone()
    } else {
        Languages::default()
    };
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
    // (Apple's hears without Fusion's own model)
    let apple_only = !ready && !known.has.is_empty();
    d.insert(s("hearing"), Py::Bool(ready || apple_only));
    d.insert(s("hearing_problem"), s(if apple_only { "" } else { &why }));
    d.insert(s("apple"), json(&known.can));
    d.insert(s("apple_here"), json(&known.has));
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
        "POST /api/voice/hear" => Some(hear_route(api, &home, req)),
        "POST /api/voice/language" => Some(language_route(api, &home, req)),
        "POST /api/voice/warm" => {
            // load the speech model now (a second of silence), so the first thing said isn't kept waiting
            let cfg = match api.cfg() {
                Ok(c) => c,
                Err(e) => return Some(Err(e)),
            };
            let voice = fusion_voice::settings::load(&home);
            let started = Instant::now();
            // Apple hears, and Fusion's own model was never fetched: opening the microphone doesn't start gigabytes
            let own = fusion_pipeline::preflight::speech_model_file(&text(&cfg, "model"));
            if voice.hearing != "fusion"
                && !matches!(own, Ok((_, true)))
                && !apples().has.is_empty()
            {
                let mut d = Dict::new();
                d.insert(s("ready"), Py::Bool(true));
                d.insert(s("ms"), Py::Int(0.into()));
                return Some(Ok(Reply::ok(Py::Dict(d))));
            }
            let r = opts(&cfg, &voice, "").and_then(|o| {
                if fusion_pipeline::light::is(&o.model) {
                    fusion_pipeline::light::warm(&o).map(|()| String::new())
                } else {
                    hear(&o, &[0.0f32; 16000], false)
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
                match hear(&o, &samples, false) {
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
            let here = if engine == "kokoro" {
                own_voices()
            } else {
                fusion_voice::voices()
            };
            // a voice reads its own alphabet only: Urdu or Hindi goes to one that can (none here: say so)
            let (engine, voice) = match pick::voice(&words, &voice, &here) {
                Ok(v) => (engine, v),
                Err(l) => match pick::voice(&words, "", &own_voices()) {
                    Ok(v) => ("kokoro", v),
                    Err(_) => {
                        return fail(
                            &format!(
                                "There's no voice for {} on this computer, so this isn't read aloud.",
                                pick::name(l)
                            ),
                            422,
                        );
                    }
                },
            };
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
        assert_eq!(ROUTES.len(), 8);
    }
}
