//! My voice (`/api/voice/mine…`, ADR-181): the owner's own voice, copied so Fusion can read aloud in it. Only theirs,
//! and only after a yes said aloud:
//!
//! 1. the owner reads a sentence that says so, with four words picked at random this time, so a recording made before
//!    or of someone else can't stand in for it (`POST /api/voice/mine/agree`);
//! 2. they read a short passage in the language Fusion will read to them (`POST /api/voice/mine`). It must be the same
//!    voice as the yes, and not one the archive knows as someone else's.
//!
//! What's kept is the voice as 192 numbers and the yes, with the keys and passwords (`my-voice.json` in the vault): on
//! this computer only. The recordings themselves are never written anywhere.

use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use fusion_reads::api::{Api, Reply, Request, fail};
use serde_json::{Value, json};

const FILE: &str = "my-voice.json";
const RATE: usize = 16_000;
/// How alike two recordings of one person are at least, as the listener hears them. Measured on 15 people in five
/// languages: two halves of one recording 0.70 to 0.95, two different people at most 0.46.
const SAME: f32 = 0.55;
/// How alike the archive's prints of the owner's voice must be: well under what matching asks (another microphone and
/// another language move it), well over a stranger's.
const PRINT_LEAST: f32 = 0.25;
/// The seconds of speech a passage needs, and the yes.
const PASSAGE_LEAST: f32 = 8.0;
const YES_LEAST: f32 = 2.0;
/// How long the words shown are good for.
const GOOD_FOR: Duration = Duration::from_secs(15 * 60);

const YES: &str = "Yes, this is my own voice, and Fusion may copy it to read aloud for me.";
/// Words no two of which sound alike.
const WORDS: [&str; 20] = [
    "river", "garden", "window", "yellow", "kitchen", "mountain", "paper", "orange", "bottle",
    "winter", "monkey", "candle", "market", "silver", "pocket", "rabbit", "butter", "engine",
    "summer", "blanket",
];
/// A passage in each language, about twenty seconds each, that a man and a woman say the same way: (code, name, right to left, text).
const PASSAGES: [(&str, &str, bool, &str); 5] = [
    (
        "ur",
        "Urdu",
        true,
        "آج صبح موسم بہت اچھا تھا۔ میں نے چائے بنائی، کھڑکی کھولی اور باہر دیکھا۔ گلی میں بچے کھیل رہے تھے اور ایک \
         آدمی تازہ پھل بیچ رہا تھا۔ میں نے کچھ سیب خریدے اور گھر جا کر سب کو دیے۔ شام کو ہم سب نے مل کر کھانا کھایا اور دیر \
         تک باتیں کرتے رہے۔",
    ),
    (
        "pa",
        "Punjabi (Gurmukhi)",
        false,
        "ਅੱਜ ਸਵੇਰੇ ਮੌਸਮ ਬਹੁਤ ਸੋਹਣਾ ਸੀ। ਮੈਂ ਚਾਹ ਬਣਾਈ, ਖਿੜਕੀ ਖੋਲ੍ਹੀ ਅਤੇ ਬਾਹਰ ਵੇਖਿਆ। ਗਲੀ ਵਿੱਚ ਬੱਚੇ ਖੇਡ ਰਹੇ ਸਨ ਅਤੇ ਇੱਕ ਆਦਮੀ \
         ਤਾਜ਼ੇ ਫਲ ਵੇਚ ਰਿਹਾ ਸੀ। ਮੈਂ ਕੁਝ ਸੇਬ ਖਰੀਦੇ ਅਤੇ ਘਰ ਜਾ ਕੇ ਸਾਰਿਆਂ ਨੂੰ ਦਿੱਤੇ। ਸ਼ਾਮ ਨੂੰ ਅਸੀਂ ਸਾਰਿਆਂ ਨੇ ਮਿਲ ਕੇ ਰੋਟੀ ਖਾਧੀ ਅਤੇ ਦੇਰ \
         ਤੱਕ ਗੱਲਾਂ ਕਰਦੇ ਰਹੇ।",
    ),
    (
        "pnb",
        "Punjabi (Shahmukhi)",
        true,
        "اج سویرے موسم بہت سوہنا سی۔ میں چاہ بنائی، کھڑکی کھولی تے باہر ویکھیا۔ گلی وچ بچے کھیڈ رہے سن تے اک بندہ تازے \
         پھل ویچ رہیا سی۔ میں کجھ سیب خریدے تے گھر جا کے ساریاں نوں دتے۔ شام نوں اسیں ساریاں نے رل کے روٹی کھادی تے دیر تک گلاں \
         کردے رہے۔",
    ),
    (
        "hi",
        "Hindi",
        false,
        "आज सुबह मौसम बहुत अच्छा था। मैंने चाय बनाई, खिड़की खोली और बाहर देखा। गली में बच्चे खेल रहे थे और एक आदमी ताज़े \
         फल बेच रहा था। मैंने कुछ सेब खरीदे और घर जाकर सबको दिए। शाम को हम सबने मिलकर खाना खाया और देर तक बातें करते रहे।",
    ),
    (
        "en",
        "English",
        false,
        "The weather was lovely this morning. I made some tea, opened the window and looked outside. Children were \
         playing in the street, and a man was selling fresh fruit. I bought a few apples and gave them to everyone at home. In the \
         evening we all had dinner together, and talked until late.",
    ),
];

/// One try: the words shown, and the voice that said yes.
struct Try {
    words: [&'static str; 4],
    since: Instant,
    yes: Option<(Vec<f32>, String)>,
}

fn current() -> MutexGuard<'static, Option<Try>> {
    static NOW: Mutex<Option<Try>> = Mutex::new(None);
    NOW.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Four different words, this time's.
fn words() -> Result<[&'static str; 4], String> {
    let mut b = [0u8; 32];
    getrandom::fill(&mut b).map_err(|e| format!("This computer gave no random numbers: {e}"))?;
    let mut left = WORDS.to_vec();
    Ok(std::array::from_fn(|i| {
        let n = u64::from_le_bytes(std::array::from_fn(|j| b[i * 8 + j]));
        left.swap_remove((n % left.len() as u64) as usize)
    }))
}

fn sentence(words: &[&str; 4]) -> String {
    let [a, b, c, d] = words;
    format!("{YES} Today's words are {a}, {b}, {c} and {d}.")
}

fn saved(home: &Path) -> Option<Value> {
    let b = fusion_config::vault::read(home, FILE).ok()??;
    serde_json::from_slice(&b).ok()
}

/// The voice as the model takes it ([`fusion_ml::zonos::set_own`]).
pub fn numbers() -> Option<Vec<f32>> {
    let home = fusion_reads::api::home(&crate::added::api());
    saved(&home)?["voice"]
        .as_array()?
        .iter()
        .map(|v| v.as_f64().map(|v| v as f32))
        .collect()
}

/// Whether what was heard is the yes with this time's words: one of the four may be heard wrong.
fn said_yes(heard: &str, words: &[&str; 4]) -> bool {
    let heard: Vec<String> = heard
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect();
    let has = |w: &str| heard.iter().any(|h| h.starts_with(w));
    has("voice") && has("cop") && words.iter().filter(|w| has(w)).count() >= 3
}

/// The seconds of `x` in which something is said.
fn spoken_seconds(x: &[f32]) -> f32 {
    let loud = |b: &[f32]| (b.iter().map(|v| v * v).sum::<f32>() / b.len() as f32).sqrt();
    let mut each: Vec<f32> = x.chunks(RATE / 50).map(loud).collect();
    each.sort_by(f32::total_cmp);
    let Some(top) = each.get(each.len() * 95 / 100) else {
        return 0.0;
    };
    // (within 30 dB of its loudest, and not only a microphone's hiss)
    let least = (top * 0.03).max(0.002);
    each.iter().filter(|v| **v > least).count() as f32 / 50.0
}

fn alike(a: &[f32], b: &[f32]) -> f32 {
    let dot = |a: &[f32], b: &[f32]| a.iter().zip(b).map(|(x, y)| x * y).sum::<f32>();
    dot(a, b) / (dot(a, a) * dot(b, b)).sqrt().max(1e-9)
}

/// Why this voice isn't the owner's, going by the voices the archive knows: `named` is each one's name and how alike
/// it is, `owner` the owner's names, `same` how alike the archive's matching asks for.
fn not_the_owner(named: &[(String, f32)], owner: &[String], same: f32) -> Option<String> {
    let mine = |n: &str| {
        let n = fusion_reads::graph::owner_key(n);
        owner.iter().any(|o| fusion_reads::graph::owner_key(o) == n)
    };
    let best = named.iter().max_by(|a, b| a.1.total_cmp(&b.1))?;
    if best.1 >= same && !mine(&best.0) {
        return Some(format!(
            "This sounds like {}, one of the people in your archive. My voice is only for your own. If that's you, add \
             the name in Settings › Graph › Your own names, then try again.",
            best.0
        ));
    }
    let own = named
        .iter()
        .filter(|(n, _)| mine(n))
        .map(|(_, s)| *s)
        .max_by(f32::total_cmp)?;
    (own < PRINT_LEAST).then(|| {
        "This doesn't sound like your voice in your archive's recordings. My voice is only for your own: try again \
         somewhere quiet, close to the microphone."
            .to_string()
    })
}

/// What the archive knows: how alike each named voice is, the owner's names, and how alike its matching asks for.
struct Known {
    named: Vec<(String, f32)>,
    owner: Vec<String>,
    same: f32,
}

/// How alike the voice in `x` is to each named voice of the archive. Nothing when there are none.
fn known(api: &Arc<Api>, x: &[f32]) -> Result<Known, String> {
    let cfg = api.cfg().map_err(|e| e.message)?;
    let named = api
        .store()
        .and_then(|st| st.named_voice_vectors())
        .map_err(|e| e.message)?;
    let owner = fusion_datasets::source::owner_names(&cfg);
    let same = fusion_pipeline::work::number(cfg.get("group_sim")) as f32;
    if named.is_empty() {
        return Ok(Known {
            named: Vec::new(),
            owner,
            same,
        });
    }
    let model = fusion_pipeline::preflight::ensure_voice_model(
        &fusion_pipeline::work::text(cfg.get("voice_model")),
        &fusion_pipeline::work::cache_dir(),
        &|m| fusion_reads::logs::info(&format!("my voice: {m}")),
    )?;
    let print = fusion_ml::campplus::Embedder::new(&model, 4)
        .and_then(|mut e| e.embed(&[x], 1))
        .map_err(|e| e.to_string())?
        .pop()
        .unwrap_or_default();
    let named = named
        .into_iter()
        .filter(|(_, v, _)| v.len() == print.len())
        .map(|(n, v, _)| (n.to_str(), alike(&v, &print)))
        .collect();
    Ok(Known { named, owner, same })
}

fn sound(req: &Request) -> Result<Vec<f32>, String> {
    let (x, rate) = fusion_voice::wav::decode(&req.body)?;
    Ok(fusion_voice::wav::resample(&x, rate, RATE as u32))
}

fn reply(v: &Value) -> Reply {
    Reply::ok(pycompat::json_loads(&v.to_string()).unwrap_or(pycompat::Py::None))
}

/// `GET /api/voice/mine`: whether Fusion has it, and what to read to give it.
fn show(home: &Path) -> Result<Value, String> {
    let have = saved(home);
    // (looking again doesn't change the words someone is reading)
    let mut now = current();
    let fresh = now
        .as_ref()
        .filter(|t| t.since.elapsed() < GOOD_FOR / 2)
        .map(|t| t.words);
    let words = match fresh {
        Some(w) => w,
        None => {
            let words = words()?;
            *now = Some(Try {
                words,
                since: Instant::now(),
                yes: None,
            });
            words
        }
    };
    drop(now);
    let text = sentence(&words);
    Ok(json!({
        "have": have.is_some(),
        "made": have.as_ref().map(|h| h["made"].clone()),
        "language": have.as_ref().map(|h| h["language"].clone()),
        "yes": text,
        "passages": PASSAGES.map(|(id, name, rtl, text)| json!({"id": id, "name": name, "rtl": rtl, "text": text})),
    }))
}

/// `POST /api/voice/mine/agree` (a WAV): the yes, heard and held for the passage that follows.
fn agree(api: &Arc<Api>, home: &Path, req: &Request) -> Result<Value, (String, u16)> {
    let x = sound(req).map_err(|e| (e, 400))?;
    let words = match current().as_ref() {
        Some(t) if t.since.elapsed() < GOOD_FOR => t.words,
        _ => {
            return Err((
                "Those words are too old. Start again for new ones.".into(),
                410,
            ));
        }
    };
    if spoken_seconds(&x) < YES_LEAST {
        return Err((
            "Nothing much was heard. Read the sentence aloud, a little closer to the microphone."
                .into(),
            400,
        ));
    }
    let cfg = api.cfg().map_err(|e| (e.message, 500))?;
    let settings = fusion_voice::settings::load(home);
    let o = crate::voice::opts(&cfg, &settings, "en").map_err(|e| (e, 409))?;
    let heard = crate::voice::hear(&o, &x, false).map_err(|e| (e, 409))?;
    if !said_yes(&heard, &words) {
        return Err((
            format!(
                "Fusion heard \u{201c}{heard}\u{201d}. Read the whole sentence, with its four words, and try again."
            ),
            422,
        ));
    }
    let voice = listen(&[&x])?.remove(0);
    let mut now = current();
    match now.as_mut() {
        // (the words weren't changed while this was heard)
        Some(t) if t.words == words => t.yes = Some((voice, heard.clone())),
        _ => return Err(("Start again: other words were shown meanwhile.".into(), 410)),
    }
    Ok(json!({"heard": heard}))
}

fn listen(x: &[&[f32]]) -> Result<Vec<Vec<f32>>, (String, u16)> {
    fusion_ml::zonos::listen(&fusion_pipeline::work::cache_dir(), x)
        .map_err(|e| (format!("The voice couldn't be heard: {e}"), 500))
}

/// `POST /api/voice/mine?language=` (a WAV): the passage. The voice is kept when it's the one that said yes.
fn keep(api: &Arc<Api>, home: &Path, req: &Request) -> Result<Value, (String, u16)> {
    let x = sound(req).map_err(|e| (e, 400))?;
    let (id, ..) = PASSAGES
        .iter()
        .find(|p| Some(p.0) == req.q("language"))
        .ok_or_else(|| {
            (
                "Say which passage this is: language=ur, pa, pnb, hi or en.".into(),
                400,
            )
        })?;
    let (yes, heard, words) = match current().as_ref() {
        Some(Try {
            words,
            since,
            yes: Some((v, h)),
        }) if since.elapsed() < GOOD_FOR => (v.clone(), h.clone(), *words),
        _ => {
            return Err((
                "Say the yes first: the sentence with today's four words.".into(),
                409,
            ));
        }
    };
    let seconds = spoken_seconds(&x);
    if seconds < PASSAGE_LEAST {
        return Err((
            format!(
                "That was {seconds:.0} seconds of speech, and Fusion needs {PASSAGE_LEAST:.0} or more. Read the whole passage."
            ),
            400,
        ));
    }
    // (each half too: a passage two people read isn't one voice)
    let half = x.len() / 2;
    let voices = listen(&[&x, &x[..half], &x[half..]])?;
    if voices.iter().any(|v| alike(v, &yes) < SAME) {
        return Err((
            "This doesn't sound like the voice that said yes. The same person has to read both: try again somewhere \
             quiet, with nobody else talking."
                .into(),
            422,
        ));
    }
    let k = known(api, &x).map_err(|e| (e, 500))?;
    if let Some(why) = not_the_owner(&k.named, &k.owner, k.same) {
        return Err((why, 422));
    }
    let made =
        pycompat::datetime::local_strftime("%Y-%m-%dT%H:%M:%S", fusion_catalogue::clock::time());
    let whole = json!({
        "voice": voices[0],
        "model": fusion_ml::zonos::MODEL_NAME,
        "language": id,
        "made": made,
        "yes": {"asked": sentence(&words), "heard": heard},
    });
    fusion_config::vault::write_or_disk(home, FILE, whole.to_string().as_bytes())
        .map_err(|e| (format!("Your voice couldn't be saved: {e}"), 500))?;
    *current() = None;
    // what speaks in it comes now, so the first thing read isn't kept waiting
    if !fusion_ml::zonos::is_here(&fusion_pipeline::work::cache_dir()) {
        let _ = crate::voice::fetch_speaker();
    }
    Ok(json!({"have": true, "made": made, "language": id}))
}

/// `/api/voice/mine…` (`fusion_reads::api::Extra`).
pub fn route(api: &Arc<Api>, route: &str, req: &Request) -> Option<fusion_config::Result<Reply>> {
    let home = fusion_reads::api::home(api);
    let made = match route {
        "GET /api/voice/mine" => show(&home).map_err(|e| (e, 500)),
        "POST /api/voice/mine/agree" => agree(api, &home, req),
        "POST /api/voice/mine" => keep(api, &home, req),
        "DELETE /api/voice/mine" => fusion_config::vault::remove(&home, FILE)
            .map(|()| json!({"have": false}))
            .map_err(|e| (format!("Your voice couldn't be deleted: {e}"), 500)),
        _ => return None,
    };
    Some(Ok(match made {
        Ok(v) => reply(&v),
        Err((e, code)) => fail(&e, code),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_yes_has_this_times_words_in_it() {
        let w = ["river", "garden", "window", "yellow"];
        assert!(said_yes(&sentence(&w), &w));
        // one word heard wrong is fine, two aren't
        let heard = "yes this is my own voice and fusion may copy it, today's words are";
        assert!(said_yes(
            &format!("{heard} river, gardens, window, fellow"),
            &w
        ));
        assert!(!said_yes(
            &format!("{heard} river, pardon, window, fellow"),
            &w
        ));
        // the words alone say yes to nothing
        assert!(!said_yes("river garden window yellow", &w));
        // another time's words
        assert!(!said_yes(
            &sentence(&["paper", "candle", "silver", "engine"]),
            &w
        ));
    }

    #[test]
    fn the_words_are_four_different_ones() {
        for _ in 0..50 {
            let mut w = words().unwrap_or_default().to_vec();
            w.sort_unstable();
            w.dedup();
            assert_eq!(w.len(), 4);
        }
    }

    #[test]
    fn silence_isnt_speech() {
        let mut x = vec![0.0f32; RATE * 10];
        assert_eq!(spoken_seconds(&x), 0.0);
        for (i, v) in x.iter_mut().take(RATE * 4).enumerate() {
            *v = (i as f32 * 0.1).sin() * 0.3;
        }
        assert!((spoken_seconds(&x) - 4.0).abs() < 0.1);
        assert_eq!(spoken_seconds(&[]), 0.0);
    }

    #[test]
    fn someone_elses_voice_is_refused() {
        let n = |v: &[(&str, f32)]| {
            v.iter()
                .map(|(n, s)| (n.to_string(), *s))
                .collect::<Vec<_>>()
        };
        let me = vec!["Sam Field".to_string()];
        assert_eq!(not_the_owner(&[], &me, 0.5), None);
        assert_eq!(
            not_the_owner(&n(&[("Sam Field", 0.6), ("Ada", 0.2)]), &me, 0.5),
            None
        );
        // nobody it knows: nothing to go by
        assert_eq!(not_the_owner(&n(&[("Ada", 0.2)]), &me, 0.5), None);
        let ada = not_the_owner(&n(&[("Sam Field", 0.3), ("Ada", 0.7)]), &me, 0.5);
        assert!(ada.is_some_and(|w| w.contains("sounds like Ada")));
        let far = not_the_owner(&n(&[("Sam Field", 0.05), ("Ada", 0.1)]), &me, 0.5);
        assert!(far.is_some_and(|w| w.contains("doesn't sound like your voice")));
    }
}
