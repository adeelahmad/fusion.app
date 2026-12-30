//! The clipboard history's routes (`/api/clips…`, ADR-138). The Mac app sends what's copied; what is kept, and
//! for how long, is decided here by the owner's settings (`clips.json`): off until turned on, nothing from
//! forbidden apps, nothing that looks like a password or a key, and a limit or none.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

use fusion_clips::{App, Ask, Clips, Kind, New, Settings};
use fusion_reads::api::{Api, Reply, Request, fail};
use serde_json::{Value, json};

use crate::dictionary::{answer, limit, now};

pub const ROUTES: [&str; 10] = [
    "GET /api/clips",
    "POST /api/clips",
    "DELETE /api/clips",
    "GET /api/clips/settings",
    "PUT /api/clips/settings",
    "POST /api/clips/pause",
    "POST /api/clips/resume",
    "DELETE /api/clips/{id}",
    "GET /api/clips/{id}/content",
    "POST /api/clips/{id}/used",
];

/// How many clips one round of making room takes.
const ROUND: usize = 50;
/// The longest pause with an end, in minutes (a week).
const MOST: u64 = 7 * 24 * 60;
/// How often old clips are looked for.
const EVERY: Duration = Duration::from_secs(900);

/// Ids of pictures copied while Fusion was closed: their words are read when it starts.
const UNREAD: &str = "to-read";
/// Locked while Fusion.app's background part runs (desktop-core's `clips::HELPER`, in the top home).
const HELPER: &str = "clips.helper";
/// One change to the settings at a time.
static CHANGE: Mutex<()> = Mutex::new(());

type Open = Option<(PathBuf, Clips)>;
static OPEN: Mutex<Open> = Mutex::new(None);
/// Copied pictures whose words are still to be read.
static TO_READ: OnceLock<Sender<(PathBuf, String)>> = OnceLock::new();

/// The history of `home`, opened once.
pub struct Held(MutexGuard<'static, Open>);

impl Held {
    pub fn of(home: &Path) -> Result<Held, String> {
        let mut g = OPEN.lock().unwrap_or_else(PoisonError::into_inner);
        if g.as_ref().is_none_or(|(h, _)| h != home) {
            *g = Some((home.to_path_buf(), Clips::open(home)?));
        }
        Ok(Held(g))
    }

    pub fn clips(&mut self) -> Result<&mut Clips, String> {
        self.0
            .as_mut()
            .map(|(_, c)| c)
            .ok_or_else(|| "The clipboard history isn't open.".into())
    }
}

/// Whether a history was ever kept here: nothing is made for someone who never turned it on.
pub fn any(home: &Path) -> bool {
    home.join(fusion_clips::DIR).is_dir()
}

/// The newest clips with the words of `q` (all, for none).
pub fn found(home: &Path, q: &str, most: usize) -> Vec<fusion_clips::Clip> {
    if !any(home) {
        return Vec::new();
    }
    let ask = Ask {
        q,
        limit: most,
        ..Ask::default()
    };
    Held::of(home)
        .and_then(|mut h| h.clips()?.list(&ask))
        .map(|p| p.items)
        .unwrap_or_default()
}

/// Makes room as the settings say, a little at a time so that copying never waits long.
fn make_room(home: &Path) {
    let s = Settings::load(home);
    if (s.days == 0 && s.gb == 0.0) || !any(home) {
        return;
    }
    loop {
        let more = Held::of(home).and_then(|mut h| h.clips()?.prune(&s, now(), ROUND));
        match more {
            Ok(true) => std::thread::sleep(Duration::from_millis(20)),
            Ok(false) => return,
            Err(e) => {
                fusion_reads::logs::warning(&format!("clipboard history: {e}"));
                return;
            }
        }
    }
}

/// Reads the words in a copied picture, so that it's found by them.
fn read_words(home: &Path, id: &str) -> Result<(), String> {
    let file = Held::of(home)?.clips()?.picture(id)?;
    let Some(file) = file else { return Ok(()) };
    // (a locked one: a readable copy, gone once it's read)
    let copy =
        fusion_crypt::door::Readable::new(&file, &home.join("cache")).map_err(|e| e.to_string())?;
    let words = fusion_steps::vision::words_in(home, copy.path())?;
    if !words.is_empty() {
        Held::of(home)?.clips()?.set_words(id, &words)?;
    }
    Ok(())
}

/// Starts looking after the history: old clips go, copied pictures are read.
pub fn start(home: PathBuf) {
    let (tx, rx) = channel::<(PathBuf, String)>();
    if TO_READ.set(tx).is_err() {
        return;
    }
    read_later(&home);
    let started = std::thread::Builder::new()
        .name("clips-words".into())
        .spawn(move || {
            while let Ok((home, id)) = rx.recv() {
                fusion_reads::rest::wait_own(&|| false);
                if let Err(e) = read_words(&home, &id) {
                    fusion_reads::logs::warning(&format!(
                        "clipboard history: the words in a picture weren't read: {e}"
                    ));
                }
            }
        })
        .and_then(|_| {
            std::thread::Builder::new()
                .name("clips-limit".into())
                .spawn(move || {
                    loop {
                        std::thread::sleep(EVERY);
                        make_room(&home);
                    }
                })
        });
    if let Err(e) = started {
        fusion_reads::logs::warning(&format!("clipboard history: {e}"));
    }
}

/// The pictures copied while Fusion was closed, to be read now.
fn read_later(home: &Path) {
    let list = home.join(fusion_clips::DIR).join(UNREAD);
    let taken = list.with_extension("now");
    if std::fs::rename(&list, &taken).is_err() {
        return;
    }
    let ids = std::fs::read_to_string(&taken).unwrap_or_default();
    let _ = std::fs::remove_file(&taken);
    if let Some(tx) = TO_READ.get() {
        for id in ids.lines() {
            drop(tx.send((home.to_path_buf(), id.to_string())));
        }
    }
}

/// Whether Fusion.app's background part is there, to go on when Fusion closes: it holds its file locked.
fn helper_runs() -> bool {
    let top = fusion_config::brand::root_home(&fusion_config::Env::process()).to_string();
    std::fs::File::open(Path::new(&top).join(HELPER))
        .is_ok_and(|f| matches!(f.try_lock_shared(), Err(std::fs::TryLockError::WouldBlock)))
}

fn view(home: &Path) -> Result<Value, String> {
    let settings = Settings::load(home);
    let (size, apps) = if any(home) {
        let mut h = Held::of(home)?;
        let c = h.clips()?;
        (c.size()?, c.apps()?)
    } else {
        (fusion_clips::Size::default(), Vec::new())
    };
    Ok(
        json!({"paused": settings.on && settings.paused(now()), "settings": settings, "size": size,
              "apps": apps, "captures": cfg!(target_os = "macos"), "helper": helper_runs()}),
    )
}

/// `/api/clips…` (`fusion_reads::api::Extra`).
pub fn route(api: &Arc<Api>, route: &str, req: &Request) -> Option<fusion_config::Result<Reply>> {
    if !ROUTES.contains(&route) {
        return None;
    }
    let home = fusion_reads::api::home(api);
    Some(Ok(
        answered(&home, route, req).unwrap_or_else(|e| fail(&e, 500))
    ))
}

fn gone() -> Reply {
    fail("That clip isn't in the history any more.", 404)
}

fn answered(home: &Path, route: &str, req: &Request) -> Result<Reply, String> {
    let q = |k: &str| req.q(k).unwrap_or("").trim();
    match route {
        "GET /api/clips/settings" => return view(home).map(|v| answer(&v)),
        "PUT /api/clips/settings" => return put_settings(home, &req.body),
        "POST /api/clips/pause" => {
            // (what an AI calls too: nothing you copied is in the answer)
            let minutes = match serde_json::from_slice::<Value>(&req.body) {
                Ok(v) => match &v["minutes"] {
                    Value::Null => Ok(None),
                    m => m
                        .as_u64()
                        .filter(|m| (1..=MOST).contains(m))
                        .map(|m| Some(m as u32))
                        .ok_or(()),
                },
                Err(_) if req.body.is_empty() => Ok(None),
                Err(_) => Err(()),
            };
            let Ok(minutes) = minutes else {
                return Ok(fail(
                    "minutes is a whole number from 1 to 10080. Leave it out to pause until you resume.",
                    400,
                ));
            };
            return pause(home, minutes).map(|r| r.unwrap_or_else(|why| fail(&why, 409)));
        }
        "POST /api/clips/resume" => return resume(home).map(|v| answer(&v)),
        "POST /api/clips" => {
            let q = |k: &str| req.q(k).unwrap_or("").trim();
            return capture(
                home,
                &Copied {
                    kind: q("kind"),
                    mime: q("mime"),
                    app: q("app"),
                    app_name: q("app_name"),
                    looked: q("looked").parse().ok(),
                    body: &req.body,
                },
            );
        }
        _ if !any(home) => {
            return Ok(match route {
                "GET /api/clips" => answer(&fusion_clips::Page::default()),
                "DELETE /api/clips" => Reply::done(),
                _ => gone(),
            });
        }
        _ => {}
    }
    let mut held = Held::of(home)?;
    let clips = held.clips()?;
    let id = req.param("id");
    Ok(match route {
        "GET /api/clips" => answer(&clips.list(&Ask {
            q: q("q"),
            kind: Kind::named(q("kind")),
            app: q("app"),
            before: q("before").parse().ok(),
            limit: limit(req, 50, 200),
        })?),
        "DELETE /api/clips" => {
            clips.clear()?;
            Reply::done()
        }
        "DELETE /api/clips/{id}" => match clips.delete(id)? {
            true => {
                crate::synced::clip_deleted(home, id);
                Reply::done()
            }
            false => gone(),
        },
        "POST /api/clips/{id}/used" => match clips.used(id)? {
            true => Reply::done(),
            false => gone(),
        },
        _ => match clips.content(id)? {
            None => gone(),
            Some((mime, body)) => Reply::Raw {
                status: 200,
                headers: vec![
                    (
                        "Content-Type".into(),
                        if mime.starts_with("image/") {
                            mime
                        } else {
                            "text/plain; charset=utf-8".into()
                        },
                    ),
                    // what was copied is data, whatever it holds: never run as a page
                    ("X-Content-Type-Options".into(), "nosniff".into()),
                    ("Cache-Control".into(), "private, max-age=3600".into()),
                ],
                body,
            },
        },
    })
}

fn paused_view(s: &Settings) -> Value {
    json!({"on": s.on, "paused": s.on && s.paused(now()),
           // (null: until it's resumed)
           "until": (s.until > now()).then_some(s.until)})
}

/// Pauses the history; Err: why it can't be.
fn pause(home: &Path, minutes: Option<u32>) -> Result<Result<Reply, String>, String> {
    let _one = CHANGE.lock().unwrap_or_else(PoisonError::into_inner);
    let mut s = Settings::load(home);
    if !s.on {
        return Ok(Err(
            "Clipboard history is off, so there's nothing to pause.".into(),
        ));
    }
    s.pause(now(), minutes);
    s.save(home)?;
    Ok(Ok(answer(&paused_view(&s))))
}

fn resume(home: &Path) -> Result<Value, String> {
    let _one = CHANGE.lock().unwrap_or_else(PoisonError::into_inner);
    let mut s = Settings::load(home);
    s.resume(now());
    s.save(home)?;
    Ok(paused_view(&s))
}

/// The history on or off (Storage's switch, ADR-213).
pub fn turn(home: &Path, on: bool) -> Result<(), String> {
    put_settings(home, json!({"on": on}).to_string().as_bytes()).map(|_| ())
}

fn put_settings(home: &Path, body: &[u8]) -> Result<Reply, String> {
    let one = CHANGE.lock().unwrap_or_else(PoisonError::into_inner);
    let was = Settings::load(home);
    let mut now = serde_json::to_value(&was).unwrap_or_default();
    let Ok(Value::Object(mut change)) = serde_json::from_slice::<Value>(body) else {
        return Ok(fail("Send the settings to change as a JSON object.", 400));
    };
    // (Pause and Resume set these)
    change.remove("since");
    change.remove("until");
    if let Some(o) = now.as_object_mut() {
        o.extend(change);
    }
    let Ok(mut next) = serde_json::from_value::<Settings>(now) else {
        return Ok(fail(
            "Those settings aren't valid: days and gb are numbers (0 for no limit), and forbidden is a list of {id, name}.",
            400,
        ));
    };
    if next.on != was.on {
        // off, or on again: nothing copied until now is kept, and a pause is over
        next.since = crate::dictionary::now();
        next.until = 0;
    }
    next.clean().save(home)?;
    drop(one);
    let at = home.to_path_buf();
    std::thread::spawn(move || make_room(&at));
    view(home).map(|v| answer(&v))
}

fn left_out(why: &str) -> Reply {
    answer(&json!({"kept": false, "why": why}))
}

/// Something copied, as the Mac app hands it over (`POST /api/clips?kind=&mime=&app=&app_name=&looked=`, the content as
/// the body), or its background part while Fusion is closed (`fusion clips take`).
struct Copied<'a> {
    kind: &'a str,
    mime: &'a str,
    app: &'a str,
    app_name: &'a str,
    /// When the clipboard was last seen without it (ms since 1970).
    looked: Option<i64>,
    body: &'a [u8],
}

fn capture(home: &Path, c: &Copied<'_>) -> Result<Reply, String> {
    let settings = Settings::load(home);
    let app = c.app;
    if let Some(why) = settings.refuses(app) {
        return Ok(left_out(why));
    }
    if let Some(why) = settings.too_early(now(), c.looked) {
        return Ok(left_out(why));
    }
    let Some(mut kind) = Kind::named(if c.kind.is_empty() { "text" } else { c.kind }) else {
        return Ok(fail("A clip is text, link, picture or files.", 400));
    };
    let mime = if kind == Kind::Picture {
        if !settings.pictures {
            return Ok(left_out("Pictures aren't kept."));
        }
        match c.mime {
            m @ ("image/png" | "image/jpeg" | "image/gif" | "image/tiff") => m,
            _ => return Ok(fail("A picture is a PNG, JPEG, GIF or TIFF.", 400)),
        }
    } else {
        let Ok(text) = std::str::from_utf8(c.body) else {
            return Ok(fail("The copied text isn't UTF-8.", 400));
        };
        if text.trim().is_empty() {
            return Ok(left_out("There's nothing in it."));
        }
        if settings.skip_secrets && !fusion_datasets::secrets::find(text).is_empty() {
            return Ok(left_out("It looks like a password or a key."));
        }
        if kind == Kind::Text && is_link(text) {
            kind = Kind::Link;
        }
        "text/plain"
    };
    if c.body.is_empty() {
        return Ok(left_out("There's nothing in it."));
    }
    let clip = Held::of(home)?.clips()?.add(
        &New {
            kind,
            content: c.body,
            mime,
            app: App {
                id: app.into(),
                name: c.app_name.into(),
            },
        },
        now(),
    )?;
    if kind == Kind::Picture && clip.text.is_empty() {
        match TO_READ.get() {
            Some(tx) => drop(tx.send((home.to_path_buf(), clip.id.clone()))),
            None => note_unread(home, &clip.id),
        }
    }
    // (while Fusion is closed, nothing else lets old ones go)
    if settings.gb > 0.0 || (settings.days > 0 && TO_READ.get().is_none()) {
        Held::of(home)?.clips()?.prune(&settings, now(), ROUND)?;
    }
    Ok(answer(&json!({"kept": true, "clip": clip})))
}

fn note_unread(home: &Path, id: &str) {
    use std::io::Write;
    let list = home.join(fusion_clips::DIR).join(UNREAD);
    let noted = std::fs::File::options()
        .create(true)
        .append(true)
        .open(list)
        .and_then(|mut f| writeln!(f, "{id}"));
    if let Err(e) = noted {
        eprintln!("fusion clips: a picture's words won't be read: {e}");
    }
}

// ------------------------------------------------------------------------------------------- fusion clips

const USAGE: &str = "usage: fusion clips [status | pause [MINUTES] | resume]

  status           whether what you copy is kept
  pause [MINUTES]  keep nothing for so long, or until you resume; what you copy meanwhile is never kept
  resume           go on keeping what you copy";

/// `fusion clips …`. `take` is for Fusion.app's background part: it hands over what was copied while Fusion is closed.
pub fn command(words: &[String]) -> ExitCode {
    let paths = fusion_config::settings::Paths::from_env(&fusion_config::Env::process());
    let home = PathBuf::from(paths.home.to_string());
    let say = |r: Reply| match r {
        Reply::Json { status, body } if status < 300 => Ok(pycompat::to_json(&body)),
        Reply::Json { body, .. } => Err(pycompat::to_json(&body)["error"]
            .as_str()
            .unwrap_or_default()
            .to_string()),
        _ => Ok(Value::Null),
    };
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    let done = match words.as_slice() {
        ["take", rest @ ..] => {
            return match take(&home, rest).and_then(say) {
                Ok(v) => {
                    println!("{}", json!({"kept": v["kept"], "why": v["why"]}));
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("fusion clips: {e}");
                    ExitCode::FAILURE
                }
            };
        }
        [] | ["status"] => Ok(paused_view(&Settings::load(&home))),
        ["pause"] => pause(&home, None).and_then(|r| r).and_then(say),
        ["pause", m] => match m.parse() {
            Ok(m) if (1..=MOST).contains(&u64::from(m)) => {
                pause(&home, Some(m)).and_then(|r| r).and_then(say)
            }
            _ => Err("minutes is a whole number from 1 to 10080.".into()),
        },
        ["resume"] => resume(&home),
        ["-h" | "--help" | "help"] => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    match done {
        Ok(v) if v["on"] != true => println!("Clipboard history is off."),
        Ok(v) if v["paused"] == true => match v["until"].as_i64() {
            Some(t) => println!(
                "Clipboard history is paused for {} more minutes.",
                (t - now()).max(0).div_euclid(60_000) + 1
            ),
            None => {
                println!("Clipboard history is paused until you resume it: fusion clips resume")
            }
        },
        Ok(_) => println!("Clipboard history is on."),
        Err(e) => {
            eprintln!("fusion clips: {e}");
            return ExitCode::FAILURE;
        }
    }
    ExitCode::SUCCESS
}

/// `take KIND MIME LOOKED APP APP_NAME`, the content on stdin. Nothing copied is written anywhere but in the history:
/// when that can't be opened (its key isn't to be had), it's gone.
fn take(home: &Path, words: &[&str]) -> Result<Reply, String> {
    use std::io::Read;
    let &[kind, mime, looked, app, app_name] = words else {
        return Err("take KIND MIME LOOKED APP APP_NAME, the content on stdin".into());
    };
    let looked = looked
        .parse()
        .map_err(|_| "LOOKED is a time in milliseconds".to_string())?;
    if !Settings::load(home).closed {
        return Ok(left_out(
            "Clipboard history doesn't go on while Fusion is closed.",
        ));
    }
    let mut body = Vec::new();
    std::io::stdin()
        .take(fusion_clips::MAX_BYTES as u64 + 1)
        .read_to_end(&mut body)
        .map_err(|e| e.to_string())?;
    // while the databases are being locked, or a copy put back, this waits
    let _turn = fusion_db::turn(home, false, Duration::from_secs(20))
        .map_err(|e| format!("Fusion is changing its databases: {e}"))?;
    let locked = home.join(fusion_stores::locked::MARKER).is_file()
        || fusion_db::kind(home.join(fusion_clips::DIR).join("clips.db"))
            .is_ok_and(|k| k == fusion_db::Kind::Locked);
    if locked {
        // (only then: asking for a key may make the system ask you)
        fusion_stores::locked::take_key(&fusion_config::Env::process(), None, None);
    }
    capture(
        home,
        &Copied {
            kind,
            mime,
            app,
            app_name,
            looked: Some(looked),
            body: &body,
        },
    )
}

/// One web address and nothing else.
fn is_link(t: &str) -> bool {
    let t = t.trim();
    (t.starts_with("https://") || t.starts_with("http://"))
        && t.len() < 4096
        && !t.contains(char::is_whitespace)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_link_is_an_address_alone() {
        assert!(is_link(" https://example.com/a?b=c \n"));
        assert!(!is_link("see https://example.com"));
        assert!(!is_link("example"));
    }
}
