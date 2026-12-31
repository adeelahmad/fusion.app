//! Giving way when the computer is busy with something else (`/api/ease…`, ADR-185): the monitor's judge
//! (`fusion_vitals::busy`) says how far, and here it's told to everything that works in the background, every two
//! seconds:
//! - `fusion_reads::rest`: the pieces of work, which take breaks, then wait (a backup goes on slowly);
//! - the flows' runner, through [`crate::flows::AppHost`]'s `own_limit`;
//! - the watcher, which holds or stops a transcription, and the file its runs read their pace from;
//! - the copier to the default store.
//!
//! What a person asked for goes on: a file they added, a flow they started, a job, a chat, a recording. So does their own
//! pause (ADR-159), which this never touches: that one stays until they end it, this one ends by itself.
//!
//! On unless `<home>/ease.json` says `{"on": false}`. `FUSION_EASE=off` keeps it off for one start (tests).

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use fusion_reads::api::{Api, Reply, Request};
use fusion_reads::rest::{self, Ease};
use fusion_vitals::busy::{self, Level};
use pycompat::{Dict, Py};

pub const ROUTES: [&str; 3] = ["GET /api/ease", "PUT /api/ease", "POST /api/ease/go-on"];

const FILE: &str = "ease.json";
/// What the transcription runs read their pace from, while there's something to read.
const PACE: &str = "ease-now";

const EVERY: Duration = Duration::from_secs(2);
/// After a person gave Fusion something to do, what follows from it isn't put off for so long.
const ASKED: Duration = Duration::from_secs(600);
/// A local model server's work is Fusion's this long after it answered.
const ANSWERED: Duration = Duration::from_secs(20);
/// How long a transcription has to end and save what it's on: when there's no hurry, and when there is.
const IN_TIME: Duration = Duration::from_secs(60);
const SOON: Duration = Duration::from_secs(15);
/// "Go on anyway" lasts at most this many minutes, and this many when nothing is said.
const MOST: i64 = 24 * 60;
const AN_HOUR: i64 = 60;

struct Now {
    on: bool,
    /// How far it goes now, and since when (seconds).
    ease: Ease,
    since: f64,
    /// Until when a person said to go on anyway.
    go_on: Option<Instant>,
    /// The judge's words when it last looked.
    judged: Option<Dict>,
    copier: bool,
    answered: Option<Instant>,
    /// A recording is going; without one, what holds the work back may be an answer being written.
    recording: bool,
    /// What was last told to the pages.
    told: String,
}

static NOW: Mutex<Now> = Mutex::new(Now {
    on: true,
    ease: Ease::Full,
    since: 0.0,
    go_on: None,
    judged: None,
    copier: false,
    answered: None,
    recording: false,
    told: String::new(),
});

fn now() -> MutexGuard<'static, Now> {
    NOW.lock().unwrap_or_else(PoisonError::into_inner)
}

fn s(v: &str) -> Py {
    Py::Str(v.into())
}

fn load(home: &Path) -> bool {
    std::fs::read_to_string(home.join(FILE))
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .and_then(|v| v.get("on")?.as_bool())
        .unwrap_or(true)
}

fn write(path: &Path, text: &str) -> std::io::Result<()> {
    let part = path.with_extension("part");
    std::fs::write(&part, text)?;
    std::fs::rename(part, path)
}

/// How far to go: as far as the judge says, but not when it's switched off or a person said to go on anyway (unless
/// the computer is about to run out of memory or battery, or is too hot), and one thing at a time at least for what
/// was just asked for.
fn wanted(level: Level, on: bool, go_on: bool, asked: bool, needed: bool) -> Ease {
    if !on {
        return Ease::Full;
    }
    let ease = match level {
        Level::Stop => return Ease::Stop,
        _ if go_on => return Ease::Full,
        Level::Still if asked => Ease::One,
        Level::Still => Ease::Still,
        Level::One => Ease::One,
        Level::Half => Ease::Half,
        Level::Full => Ease::Full,
    };
    // (a recording needs the processor when it needs it, and so does Fusion's own model with somebody waiting for its
    // answer: one thing at a time beside them)
    if needed { ease.max(Ease::One) } else { ease }
}

/// Starts looking.
pub fn start(api: &Arc<Api>) {
    let home = fusion_reads::api::home(api);
    let pace = home.join(PACE);
    let _ = std::fs::remove_file(&pace);
    if std::env::var("FUSION_EASE").is_ok_and(|v| v == "off") {
        now().on = false;
        return;
    }
    now().on = load(&home);
    fusion_reads::limit::set_ease_file(pace.clone());
    fusion_vitals::monitor::global();
    let weak = Arc::downgrade(api);
    let started = std::thread::Builder::new()
        .name("ease".into())
        .spawn(move || {
            while let Some(api) = weak.upgrade() {
                look(&api, &pace);
                drop(api);
                std::thread::sleep(EVERY);
            }
        });
    if let Err(e) = started {
        fusion_reads::logs::warning(&format!(
            "Fusion can't slow down by itself when this computer is busy: {e}"
        ));
    }
}

fn look(api: &Arc<Api>, pace: &PathBuf) {
    let (level, judged) = busy::now();
    let recording = crate::recorder::recording();
    let mut n = now();
    if fusion_reads::llmgate::GATE.answering() > 0 {
        n.answered = Some(Instant::now());
    }
    busy::helping(n.answered.is_some_and(|t| t.elapsed() < ANSWERED));
    n.go_on = n.go_on.filter(|t| Instant::now() < *t);
    let ease = wanted(
        level,
        n.on,
        n.go_on.is_some(),
        rest::asked_within(ASKED),
        recording || fusion_ask::research::answering(),
    );
    n.judged = Some(judged);
    n.recording = recording;
    let was = n.ease;
    if ease != was {
        if was == Ease::Full || ease == Ease::Full {
            n.since = fusion_catalogue::clock::time();
        }
        n.ease = ease;
        let how = match ease {
            Ease::Half => Some("half"),
            Ease::Full => None,
            _ => Some("one"),
        };
        let kept = match how {
            Some(h) => write(pace, h),
            None => std::fs::remove_file(pace),
        };
        if let Err(e) = kept.or_else(|e| match e.kind() {
            std::io::ErrorKind::NotFound => Ok(()),
            _ => Err(e),
        }) {
            fusion_reads::logs::warning(&format!("{}: {e}", pace.display()));
        }
    }
    let held = ease >= Ease::Still;
    let rt = fusion_server::runtime::get();
    let copier = rt.as_ref().and_then(|rt| {
        let c = &rt.storage.copier;
        c.lock().unwrap_or_else(PoisonError::into_inner).clone()
    });
    // (its own pause ends here, never a person's)
    let turn = copier.filter(|_| n.copier != held);
    if turn.is_some() {
        n.copier = held;
    }
    let view = view(&n);
    // told again only when it says something else
    let says = ["level", "text", "going_on"]
        .map(|k| view.get_str(k).map(Py::to_str).unwrap_or_default())
        .join("|");
    let told = std::mem::replace(&mut n.told, says.clone()) == says;
    drop(n);
    rest::set_ease(ease);
    if held {
        rest::settle(); // the models nobody uses give their memory back
    }
    if let (Some(c), Some(rt)) = (turn, rt.as_ref()) {
        if held {
            c.pause(false);
        } else if !rt.paused() {
            rt.rt.block_on(async { c.resume() });
        }
    }
    if let Some(w) = rt.and_then(|rt| {
        rt.watcher
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }) {
        w.ease(held, if ease == Ease::Stop { SOON } else { IN_TIME });
    }
    if !told {
        let text = view.get_str("text").map(Py::to_str).unwrap_or_default();
        if ease != was {
            fusion_reads::logs::info(&if ease == Ease::Full {
                "this computer isn't busy any more: background work goes on at full speed".into()
            } else {
                format!("this computer is busy: {text}")
            });
        }
        let mut ev = Dict::new();
        ev.insert(s("type"), s("ease"));
        ev.insert(s("ease"), Py::Dict(view));
        api.publish(&Py::Dict(ev));
    }
}

fn name(ease: Ease) -> &'static str {
    match ease {
        Ease::Full => "full",
        Ease::Half => "half",
        Ease::One => "one",
        Ease::Still => "still",
        Ease::Stop => "stop",
    }
}

/// What Fusion does about it, in one sentence.
fn does(ease: Ease) -> &'static str {
    match ease {
        Ease::Full => "",
        Ease::Half => "Fusion does half as much at once in the background.",
        Ease::One => "Fusion does one thing at a time in the background.",
        Ease::Still => {
            "Fusion's background work waits, and goes on by itself. Backups go on slowly."
        }
        Ease::Stop => "Fusion's background work waits, and goes on by itself.",
    }
}

/// `{on, level, held, why, text, does, since, going_on, turn}`: `text` is the reason in a sentence, `does` what Fusion does about
/// it, `going_on` how many more minutes it goes on anyway.
fn view(n: &Now) -> Dict {
    let judged = |k: &str| {
        n.judged
            .as_ref()
            .and_then(|d| d.get_str(k).cloned())
            .unwrap_or(Py::None)
    };
    let mut text = judged("text").to_str();
    let easy = n.ease == Ease::Full;
    if !easy
        && n.judged
            .as_ref()
            .is_none_or(|d| !d.get_str("text").is_some_and(Py::truthy))
    {
        text = if n.recording {
            "A recording is going".into()
        } else {
            "Fusion’s AI is answering you".into()
        };
    }
    if !text.is_empty() {
        text.push('.');
    }
    let left = n.go_on.map(|t| {
        let s = t.saturating_duration_since(Instant::now()).as_secs();
        i128::from(s.div_ceil(60))
    });
    let mut d = Dict::new();
    d.insert(s("on"), Py::Bool(n.on));
    d.insert(s("level"), s(name(n.ease)));
    d.insert(s("held"), Py::Bool(n.ease >= Ease::Still));
    let why = match judged("why") {
        _ if easy => Py::None,
        Py::None => s(if n.recording {
            "recording"
        } else {
            "answering"
        }),
        w => w,
    };
    d.insert(s("why"), why);
    d.insert(s("text"), if easy { s("") } else { s(&text) });
    d.insert(s("does"), s(does(n.ease)));
    d.insert(s("since"), if easy { Py::None } else { Py::Float(n.since) });
    d.insert(s("going_on"), left.map_or(Py::None, |m| Py::Int(m.into())));
    d.insert(s("turn"), Py::Bool(!easy && judged("turn").truthy()));
    d
}

/// `/api/ease…` (`fusion_reads::api::Extra`).
pub fn route(api: &Arc<Api>, route: &str, req: &Request) -> Option<fusion_config::Result<Reply>> {
    if !ROUTES.contains(&route) {
        return None;
    }
    let bad = |m: &str| Some(Ok(fusion_reads::api::fail(m, 400)));
    let body = if route.starts_with("GET") {
        Dict::new()
    } else {
        req.json().unwrap_or_default()
    };
    match route {
        "PUT /api/ease" => {
            let Some(Py::Bool(on)) = body.get_str("on") else {
                return bad("on: true or false");
            };
            let path = fusion_reads::api::home(api).join(FILE);
            if let Err(e) = write(&path, &format!("{{\"on\": {on}}}\n")) {
                return Some(Ok(fusion_reads::api::fail(
                    &format!("The setting wasn't saved: {e}"),
                    500,
                )));
            }
            let mut n = now();
            n.on = *on;
            n.go_on = None;
        }
        "POST /api/ease/go-on" => {
            let minutes = match body.get_str("minutes") {
                None | Some(Py::None) => Some(AN_HOUR),
                Some(v) => fusion_reads::py::py_int(v).ok(),
            };
            // (0: give way again)
            let Some(m) = minutes.filter(|m| (0..=MOST).contains(m)) else {
                return bad("minutes: from 0 (give way again) to 1440 (a day)");
            };
            let secs = u64::try_from(m).unwrap_or(0) * 60;
            now().go_on = (m > 0).then(|| Instant::now() + Duration::from_secs(secs));
        }
        _ => return Some(Ok(Reply::ok(Py::Dict(view(&now()))))),
    }
    // what was asked for holds from now on, not from the next look
    if let Some(pace) = fusion_reads::limit::ease_file() {
        look(api, pace);
    }
    Some(Ok(Reply::ok(Py::Dict(view(&now())))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_person_says_goes_first_but_a_dying_battery_does_not_wait() {
        let w = |l, on, go_on, asked| wanted(l, on, go_on, asked, false);
        assert_eq!(w(Level::Still, true, false, false), Ease::Still);
        assert_eq!(w(Level::Still, false, false, false), Ease::Full);
        assert_eq!(w(Level::Still, true, true, false), Ease::Full);
        assert_eq!(w(Level::Still, true, false, true), Ease::One);
        assert_eq!(w(Level::Stop, true, true, true), Ease::Stop);
        assert_eq!(w(Level::Stop, false, false, false), Ease::Full);
        assert_eq!(wanted(Level::Full, true, false, false, true), Ease::One);
        assert_eq!(wanted(Level::Still, true, false, false, true), Ease::Still);
    }

    #[test]
    fn it_is_on_until_switched_off() -> std::io::Result<()> {
        let home = std::env::temp_dir().join(format!("fusion-ease-{}", std::process::id()));
        std::fs::create_dir_all(&home)?;
        assert!(load(&home));
        write(&home.join(FILE), "{\"on\": false}")?;
        assert!(!load(&home));
        std::fs::remove_dir_all(&home)
    }

    #[test]
    fn it_says_why_in_a_sentence() {
        let mut judged = Dict::new();
        judged.insert(s("text"), s("Blender is using 80% of the processor"));
        judged.insert(s("why"), s("programs"));
        let mut n = Now {
            on: true,
            ease: Ease::Still,
            since: 5.0,
            go_on: None,
            judged: Some(judged),
            copier: false,
            answered: None,
            recording: false,
            told: String::new(),
        };
        let v = view(&n);
        assert_eq!(
            v.get_str("text"),
            Some(&s("Blender is using 80% of the processor."))
        );
        assert_eq!(v.get_str("held"), Some(&Py::Bool(true)));
        n.ease = Ease::Full;
        assert_eq!(view(&n).get_str("text"), Some(&s("")));
    }
}
