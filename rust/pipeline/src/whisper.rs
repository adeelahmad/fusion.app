//! pipeline.py's whisper.cpp step (`Batch.whisper`): transcribe some samples of the prepared audio and
//! give back its segments (seconds of the audio it was given). Two engines:
//! - built in (the default): whisper.cpp linked in through whisper-rs, run as whisper-cli runs it
//!   (`-bs`, `-l`, `-t`, `-mc 0` unless with_context, greedy best_of 5 for the fallback temperatures);
//! - the program (`whisper_engine: program`): whisper-cli as the original runs it, its -oj JSON read back,
//!   for runs that must match earlier ones exactly.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use fusion_reads::text::Seg;
use fusion_reads::unsure::Unsure;
use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters};

/// What this build's whisper.cpp runs on: `cuda`, `metal` or `cpu`.
pub const DEVICE: &str = if cfg!(feature = "cuda") {
    "cuda"
} else if cfg!(feature = "metal") {
    "metal"
} else {
    "cpu"
};

/// What a whisper run is told (the run's settings).
#[derive(Debug, Clone, PartialEq)]
pub struct Opts {
    pub model: PathBuf,
    pub language: String,
    pub threads: i32,
    pub beam_size: i32,
    pub with_context: bool,
    /// `whisper_args`, split as shlex splits them.
    pub extra: Vec<String>,
}

/// The flags of whisper_args the built-in engine understands, and what they set.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Extra {
    pub flash_attn: bool,
    pub suppress_nst: bool,
    pub no_fallback: bool,
    pub temperature: Option<f32>,
    pub temperature_inc: Option<f32>,
    pub entropy_thold: Option<f32>,
    pub logprob_thold: Option<f32>,
    pub no_speech_thold: Option<f32>,
    pub best_of: Option<i32>,
    pub max_len: Option<i32>,
    pub split_on_word: bool,
    pub max_context: Option<i32>,
    pub audio_ctx: Option<i32>,
    pub prompt: Option<String>,
    pub no_gpu: bool,
}

/// whisper_args for the built-in engine: whisper-cli's spellings of the flags it takes; anything else is an
/// error that says to run the program instead.
pub fn parse_extra(args: &[String]) -> Result<Extra, String> {
    // (flash attention is whisper-cli's default since whisper.cpp 1.8: -nfa turns it off)
    let mut x = Extra {
        flash_attn: true,
        ..Extra::default()
    };
    let mut it = args.iter().peekable();
    while let Some(flag) = it.next() {
        let mut value = |name: &str| -> Result<String, String> {
            it.next()
                .cloned()
                .ok_or_else(|| format!("whisper_args: {name} needs a value"))
        };
        let num = |name: &str, v: String| -> Result<f32, String> {
            v.parse::<f32>()
                .map_err(|_| format!("whisper_args: {name} {v:?} isn't a number"))
        };
        let int = |name: &str, v: String| -> Result<i32, String> {
            v.parse::<i32>()
                .map_err(|_| format!("whisper_args: {name} {v:?} isn't a whole number"))
        };
        match flag.as_str() {
            "-fa" | "--flash-attn" => x.flash_attn = true,
            "-nfa" | "--no-flash-attn" => x.flash_attn = false,
            "-sns" | "--suppress-nst" => x.suppress_nst = true,
            "-nf" | "--no-fallback" => x.no_fallback = true,
            "-sow" | "--split-on-word" => x.split_on_word = true,
            "-ng" | "--no-gpu" => x.no_gpu = true,
            "-tp" | "--temperature" => x.temperature = Some(num(flag, value(flag)?)?),
            "-tpi" | "--temperature-inc" => x.temperature_inc = Some(num(flag, value(flag)?)?),
            "-et" | "--entropy-thold" => x.entropy_thold = Some(num(flag, value(flag)?)?),
            "-lpt" | "--logprob-thold" => x.logprob_thold = Some(num(flag, value(flag)?)?),
            "-nth" | "--no-speech-thold" => x.no_speech_thold = Some(num(flag, value(flag)?)?),
            "-bo" | "--best-of" => x.best_of = Some(int(flag, value(flag)?)?),
            "-ml" | "--max-len" => x.max_len = Some(int(flag, value(flag)?)?),
            "-mc" | "--max-context" => x.max_context = Some(int(flag, value(flag)?)?),
            "-ac" | "--audio-ctx" => x.audio_ctx = Some(int(flag, value(flag)?)?),
            "--prompt" => x.prompt = Some(value(flag)?),
            other => {
                return Err(format!(
                    "whisper_args: the built-in whisper.cpp doesn't take {other}; \
                     set whisper_engine: program to run whisper-cli with it"
                ));
            }
        }
    }
    Ok(x)
}

/// The models loaded, by file, flash attention and GPU (a model is loaded once and shared by the GPU slots,
/// each with its own state), each with its place in Fusion's memory limit (ADR-053).
type Key = (PathBuf, bool, bool);
type Loaded = Mutex<HashMap<Key, (Arc<WhisperContext>, fusion_memory::Resident)>>;

fn contexts() -> &'static Loaded {
    static CTX: OnceLock<Loaded> = OnceLock::new();
    CTX.get_or_init(|| Mutex::new(HashMap::new()))
}

/// How long a model waits for room under the memory limit (other work finishing) before it gives up.
const LOAD_WAIT: std::time::Duration = std::time::Duration::from_secs(15 * 60);

/// A model let go when Fusion's memory limit needs the room: not while a transcription uses it.
fn unload(key: &Key) -> bool {
    let Ok(mut map) = contexts().try_lock() else {
        return false;
    };
    match map.get(key) {
        Some((c, _)) if Arc::strong_count(c) == 1 => {
            map.remove(key);
            true
        }
        _ => false,
    }
}

fn context(model: &Path, x: &Extra) -> Result<Arc<WhisperContext>, String> {
    let key = (model.to_path_buf(), x.flash_attn, x.no_gpu);
    let lost = || "whisper.cpp stopped after an earlier error".to_string();
    if let Some((c, r)) = contexts().lock().map_err(|_| lost())?.get(&key) {
        r.touch();
        return Ok(c.clone());
    }
    if !model.is_file() {
        return Err(format!("whisper model not found: {}", model.display()));
    }
    // room for it under the memory limit first (its file, a fifth more, and whisper.cpp's buffers)
    let name = model.file_name().map_or_else(
        || model.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    );
    let lease = fusion_memory::admit(
        &format!("the speech model {name}"),
        fusion_memory::model_size(model, 200 * fusion_memory::MIB),
        LOAD_WAIT,
    )
    .map_err(|e| e.to_string())?;
    let mut map = contexts().lock().map_err(|_| lost())?;
    if let Some((c, _)) = map.get(&key) {
        return Ok(c.clone());
    }
    // whisper.cpp's own logging (model loading, buffers) off the terminal, as whisper-cli's stderr was
    whisper_rs::install_logging_hooks();
    let p = WhisperContextParameters {
        use_gpu: !x.no_gpu,
        flash_attn: x.flash_attn,
        ..Default::default()
    };
    // (one that was taught here may be locked)
    let ctx = if fusion_crypt::door::is_ours(model) {
        let f = fusion_crypt::door::open(model).map_err(|e| format!("{}: {e}", model.display()))?;
        let mut f = std::io::BufReader::with_capacity(1 << 20, f);
        WhisperContext::new_from_reader_with_params(&mut f, p)
    } else {
        WhisperContext::new_with_params(model.to_string_lossy().into_owned(), p)
    }
    .map_err(|e| format!("whisper.cpp couldn't load {}: {e}", model.display()))?;
    let ctx = Arc::new(ctx);
    let k = key.clone();
    let resident = lease.keep(move || unload(&k));
    map.insert(key, (ctx.clone(), resident));
    Ok(ctx)
}

/// Set (true) to have a transcription give up, within a second or so.
pub type Stop = Arc<AtomicBool>;

/// The built-in engine over 16 kHz mono samples; `progress` gets whisper.cpp's percentages, and `stop` set has it
/// give up. Segments as whisper-cli's -oj gives them: seconds from its offsets.
///
/// The model `light` is several: which one hears what is `light`'s to say, and those not here yet are downloaded.
pub fn transcribe(
    o: &Opts,
    samples: &[f32],
    progress: impl FnMut(i32) + 'static,
    stop: Option<Stop>,
) -> Result<Vec<Seg>, String> {
    match transcribe_until(o, samples, progress, stop)? {
        (segs, None) => Ok(segs),
        (_, Some(_)) => Err("stopped".into()),
    }
}

/// [`transcribe`], keeping what was heard when it's stopped: the segments, and the second it got to (None: the end).
/// Going on from that second gives what it would have given.
pub fn transcribe_until(
    o: &Opts,
    samples: &[f32],
    progress: impl FnMut(i32) + 'static,
    stop: Option<Stop>,
) -> Result<(Vec<Seg>, Option<f64>), String> {
    if !crate::light::is(&o.model) {
        return one_model(o, samples, progress, stop);
    }
    let asked = || stop.as_ref().is_some_and(|s| s.load(Ordering::SeqCst));
    match crate::light::transcribe(o, samples, progress, asked, &|part| {
        crate::light::get(part, &|m| fusion_reads::logs::info(m))
    }) {
        Err(_) if asked() => Ok((Vec::new(), Some(0.0))),
        heard => Ok((heard?, None)),
    }
}

/// whisper.cpp's question whether to give up; `stop` is [`one_model`]'s own flag, or null.
unsafe extern "C" fn asked_to_stop(stop: *mut std::ffi::c_void) -> bool {
    // SAFETY: the pointer is null or to the AtomicBool of an Arc that `one_model` holds until whisper.cpp's state
    // is gone; it's only read, from any of whisper.cpp's threads, which an atomic allows.
    unsafe { stop.cast::<AtomicBool>().as_ref() }.is_some_and(|s| s.load(Ordering::SeqCst))
}

thread_local! {
    /// The words [`one_model`] wasn't sure of, while somebody on this thread asks for them.
    static DOUBTS: std::cell::RefCell<Option<Vec<Unsure>>> = const { std::cell::RefCell::new(None) };
}

/// Runs a transcription on this thread and gives, besides what it gives, the words it wasn't sure of: Whisper and
/// Parakeet say how sure they are.
pub fn with_doubts<T>(f: impl FnOnce() -> T) -> (T, Vec<Unsure>) {
    DOUBTS.with(|d| *d.borrow_mut() = Some(Vec::new()));
    let out = f();
    (
        out,
        DOUBTS.with(|d| d.borrow_mut().take()).unwrap_or_default(),
    )
}

thread_local! {
    /// How sure [`one_model`] was of each line it gave, while somebody on this thread asks.
    static LINES: std::cell::RefCell<Option<Vec<f32>>> = const { std::cell::RefCell::new(None) };
}

/// Runs a transcription on this thread and gives, besides what it gives, how sure Whisper was of each line: the mean
/// of its words' likelihoods. Another engine says nothing of it, so there may be fewer than there are lines.
pub fn with_sureness<T>(f: impl FnOnce() -> T) -> (T, Vec<f32>) {
    LINES.with(|l| *l.borrow_mut() = Some(Vec::new()));
    let out = f();
    (
        out,
        LINES.with(|l| l.borrow_mut().take()).unwrap_or_default(),
    )
}

fn sureness(words: &[(String, f32)]) {
    LINES.with(|l| {
        if let Some(l) = l.borrow_mut().as_mut() {
            l.push(words.iter().map(|w| w.1).sum::<f32>() / words.len().max(1) as f32);
        }
    });
}

pub(crate) fn doubt(words: &[(String, f32)], under: f32) {
    DOUBTS.with(|d| {
        if let Some(d) = d.borrow_mut().as_mut() {
            d.extend(fusion_reads::unsure::doubtful(words, under));
        }
    });
}

/// Whisper's pieces put together as words, each as likely as its least likely piece. A piece with a space before it
/// starts a word; one may be a part of a letter, so letters are read once the word is whole. A mark on its own (a full
/// stop) goes with the word before it and says nothing about it.
fn words_of<'a>(tokens: impl Iterator<Item = (&'a [u8], f32)>) -> Vec<(String, f32)> {
    let mut out: Vec<(Vec<u8>, f32)> = Vec::new();
    for (bytes, p) in tokens {
        let mark = std::str::from_utf8(bytes).is_ok_and(|t| {
            !t.trim().is_empty() && t.trim().chars().all(|c| c.is_ascii_punctuation())
        });
        match out.last_mut() {
            Some((w, least)) if !bytes.starts_with(b" ") => {
                w.extend_from_slice(bytes);
                if !mark {
                    *least = least.min(p);
                }
            }
            _ => out.push((bytes.to_vec(), p)),
        }
    }
    out.into_iter()
        .map(|(w, p)| (String::from_utf8_lossy(&w).trim().to_string(), p))
        .filter(|(w, _)| !w.is_empty())
        .collect()
}

/// The languages some sound may be in, with how likely each is (16 kHz mono; its first 30 seconds count).
pub fn languages(
    model: &Path,
    samples: &[f32],
    threads: i32,
) -> Result<Vec<(&'static str, f32)>, String> {
    let failed = |e: whisper_rs::WhisperError| format!("whisper.cpp: {e}");
    let ctx = context(
        model,
        &Extra {
            flash_attn: true,
            ..Extra::default()
        },
    )?;
    let threads = usize::try_from(threads.max(1)).unwrap_or(1);
    let mut state = ctx.create_state().map_err(failed)?;
    state.pcm_to_mel(samples, threads).map_err(failed)?;
    let (_, odds) = state.lang_detect(0, threads).map_err(failed)?;
    Ok(odds
        .into_iter()
        .enumerate()
        .filter_map(|(i, p)| Some((whisper_rs::get_lang_str(i32::try_from(i).ok()?)?, p)))
        .collect())
}

/// One Whisper model over some sound: what it heard, and the second it got to when `stop` was set meanwhile.
pub(crate) fn one_model(
    o: &Opts,
    samples: &[f32],
    mut progress: impl FnMut(i32) + 'static,
    stop: Option<Stop>,
) -> Result<(Vec<Seg>, Option<f64>), String> {
    let x = parse_extra(&o.extra)?;
    let ctx = context(&o.model, &x)?;
    let mut state = ctx
        .create_state()
        .map_err(|e| format!("whisper.cpp: {e}"))?;
    // whisper-cli: beam search above a beam of one, else greedy (best of 5 either way: the fallbacks')
    let best_of = x.best_of.unwrap_or(5);
    let mut p = if o.beam_size > 1 {
        FullParams::new(SamplingStrategy::BeamSearch {
            beam_size: o.beam_size,
            patience: -1.0,
        })
    } else {
        FullParams::new(SamplingStrategy::Greedy { best_of })
    };
    p.set_greedy_best_of(best_of);
    p.set_n_threads(o.threads.max(1));
    p.set_language(Some(o.language.as_str()));
    p.set_translate(false);
    p.set_print_special(false);
    p.set_print_progress(false);
    p.set_print_realtime(false);
    p.set_print_timestamps(false);
    if let Some(mc) = x.max_context {
        p.set_n_max_text_ctx(mc);
    } else if !o.with_context {
        p.set_n_max_text_ctx(0);
    }
    if let Some(t) = x.temperature {
        p.set_temperature(t);
    }
    if x.no_fallback {
        p.set_temperature_inc(0.0);
    } else if let Some(t) = x.temperature_inc {
        p.set_temperature_inc(t);
    }
    if let Some(v) = x.entropy_thold {
        p.set_entropy_thold(v);
    }
    if let Some(v) = x.logprob_thold {
        p.set_logprob_thold(v);
    }
    if let Some(v) = x.no_speech_thold {
        p.set_no_speech_thold(v);
    }
    if let Some(v) = x.max_len {
        p.set_max_len(v);
        p.set_token_timestamps(v > 0);
    }
    if x.split_on_word {
        p.set_split_on_word(true);
    }
    if let Some(v) = x.audio_ctx {
        p.set_audio_ctx(v);
    }
    if x.suppress_nst {
        p.set_suppress_nst(true);
    }
    let prompt = x.prompt.clone().unwrap_or_default();
    if !prompt.is_empty() {
        p.set_initial_prompt(&prompt);
    }
    p.set_progress_callback_safe(move |pct: i32| progress(pct));
    // (not set_abort_callback_safe: whisper-rs lets go of what its closure captured before it's asked)
    if let Some(stop) = &stop {
        // SAFETY: `asked_to_stop` reads an AtomicBool, and `stop` (declared before `state`, so dropped after it)
        // keeps it alive for as long as the state may ask.
        unsafe {
            p.set_abort_callback(Some(asked_to_stop));
            p.set_abort_callback_user_data(Arc::as_ptr(stop).cast_mut().cast());
        }
    }
    let ended = state.full(p, samples);
    let stopped = ended.is_err() && stop.as_ref().is_some_and(|s| s.load(Ordering::SeqCst));
    if !stopped {
        ended.map_err(|e| format!("whisper.cpp: {e}"))?;
    }
    let mut got_to = 0.0_f64;
    let mut out = Vec::new();
    let eot = ctx.token_eot();
    for seg in state.as_iter() {
        let text = seg
            .to_str_lossy()
            .map_err(|e| format!("whisper.cpp: {e}"))?;
        let text = text.trim().to_string();
        got_to = got_to.max((seg.end_timestamp() * 10) as f64 / 1000.0);
        if !text.is_empty() {
            // centiseconds, as whisper-cli's JSON writes them (x 10 ms) and the original reads them (/ 1000)
            let t0 = (seg.start_timestamp() * 10) as f64 / 1000.0;
            let t1 = (seg.end_timestamp() * 10) as f64 / 1000.0;
            let tokens = (0..seg.n_tokens())
                .filter_map(|i| seg.get_token(i))
                // (past it: times, languages and the like)
                .filter(|t| t.token_id() < eot)
                .filter_map(|t| Some((t.to_bytes().ok()?, t.token_probability())));
            let words = words_of(tokens);
            doubt(&words, fusion_reads::unsure::DOUBT);
            sureness(&words);
            out.push((Some(t0), Some(t1), text));
        }
    }
    Ok((out, stopped.then_some(got_to)))
}

/// The program engine's command line, as the original builds it: whisper-cli -m model -l lang -t threads
/// -bs beam -np -pp -otxt -oj -of <base> [-mc 0] <whisper_args> -f <wav>.
pub fn program_cmd(bin: &str, o: &Opts, base: &Path, wav: &Path) -> Vec<String> {
    let mut cmd: Vec<String> = vec![
        bin.into(),
        "-m".into(),
        o.model.to_string_lossy().into_owned(),
        "-l".into(),
        o.language.clone(),
        "-t".into(),
        o.threads.to_string(),
        "-bs".into(),
        o.beam_size.to_string(),
        "-np".into(),
        "-pp".into(),
        "-otxt".into(),
        "-oj".into(),
        "-of".into(),
        base.to_string_lossy().into_owned(),
    ];
    if !o.with_context {
        cmd.extend(["-mc".to_string(), "0".to_string()]);
    }
    cmd.extend(o.extra.iter().cloned());
    cmd.extend(["-f".to_string(), wav.to_string_lossy().into_owned()]);
    cmd
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn reads_whisper_cli_flags() {
        let x = parse_extra(&s(&["-sns", "-fa", "-tp", "0.1", "--prompt", "salaam"]))
            .unwrap_or_default();
        assert!(x.suppress_nst && x.flash_attn);
        assert_eq!(x.temperature, Some(0.1));
        assert_eq!(x.prompt.as_deref(), Some("salaam"));
        assert!(parse_extra(&s(&["-ovtt"])).is_err_and(|e| e.contains("whisper_engine: program")));
        assert!(parse_extra(&s(&["-tp"])).is_err());
    }

    #[test]
    fn pieces_make_words_as_likely_as_their_least_likely() {
        let kh = "خ".as_bytes();
        let t: Vec<(&[u8], f32)> = vec![
            (b" The", 0.9),
            (b" qu", 0.8),
            (b"ay", 0.3),
            (b".", 0.1),
            (b" ", 0.9),
            (&kh[..1], 0.7),
            (&kh[1..], 0.6),
        ];
        assert_eq!(
            words_of(t.into_iter()),
            [
                ("The".to_string(), 0.9),
                ("quay.".to_string(), 0.3),
                ("خ".to_string(), 0.6)
            ]
        );
        let (got, d) = with_doubts(|| {
            doubt(&[("quay.".to_string(), 0.3)], 0.45);
            7
        });
        assert_eq!((got, d.len()), (7, 1));
        doubt(&[("quay.".to_string(), 0.3)], 0.45); // nobody asked
        assert!(with_doubts(|| ()).1.is_empty());
    }

    #[test]
    fn builds_the_programs_command_as_the_original() {
        let o = Opts {
            model: "m.bin".into(),
            language: "ur".into(),
            threads: 4,
            beam_size: 2,
            with_context: false,
            extra: s(&["-sns"]),
        };
        let cmd = program_cmd(
            "whisper-cli",
            &o,
            Path::new("/t/all.out"),
            Path::new("/t/all.speech.wav"),
        );
        assert_eq!(
            cmd.join(" "),
            "whisper-cli -m m.bin -l ur -t 4 -bs 2 -np -pp -otxt -oj -of /t/all.out -mc 0 -sns -f /t/all.speech.wav"
        );
    }
}
