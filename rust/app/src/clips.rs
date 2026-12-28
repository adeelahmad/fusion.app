//! The clipboard history's routes (`/api/clips…`, ADR-138). The Mac app sends what's copied; what is kept, and
//! for how long, is decided here by the owner's settings (`clips.json`): off until turned on, nothing from
//! forbidden apps, nothing that looks like a password or a key, and a limit or none.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

use fusion_clips::{App, Ask, Clips, Kind, New, Settings};
use fusion_reads::api::{Api, Reply, Request, fail};
use serde_json::{Value, json};

use crate::dictionary::{answer, limit, now};

pub const ROUTES: [&str; 8] = [
    "GET /api/clips",
    "POST /api/clips",
    "DELETE /api/clips",
    "GET /api/clips/settings",
    "PUT /api/clips/settings",
    "DELETE /api/clips/{id}",
    "GET /api/clips/{id}/content",
    "POST /api/clips/{id}/used",
];

/// How many clips one round of making room takes.
const ROUND: usize = 50;
/// How often old clips are looked for.
const EVERY: Duration = Duration::from_secs(900);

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
    let words = fusion_steps::vision::words_in(home, &file)?;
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
    let started = std::thread::Builder::new()
        .name("clips-words".into())
        .spawn(move || {
            while let Ok((home, id)) = rx.recv() {
                fusion_reads::rest::wait(&|| false);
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

fn view(home: &Path) -> Result<Value, String> {
    let (size, apps) = if any(home) {
        let mut h = Held::of(home)?;
        let c = h.clips()?;
        (c.size()?, c.apps()?)
    } else {
        (fusion_clips::Size::default(), Vec::new())
    };
    Ok(
        json!({"settings": Settings::load(home), "size": size, "apps": apps,
              "captures": cfg!(target_os = "macos")}),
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
        "POST /api/clips" => return capture(home, req),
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

fn put_settings(home: &Path, body: &[u8]) -> Result<Reply, String> {
    let mut now = serde_json::to_value(Settings::load(home)).unwrap_or_default();
    let Ok(Value::Object(change)) = serde_json::from_slice::<Value>(body) else {
        return Ok(fail("Send the settings to change as a JSON object.", 400));
    };
    if let Some(o) = now.as_object_mut() {
        o.extend(change);
    }
    let Ok(next) = serde_json::from_value::<Settings>(now) else {
        return Ok(fail(
            "Those settings aren't valid: days and gb are numbers (0 for no limit), and forbidden is a list of {id, name}.",
            400,
        ));
    };
    next.clean().save(home)?;
    let at = home.to_path_buf();
    std::thread::spawn(move || make_room(&at));
    view(home).map(|v| answer(&v))
}

fn left_out(why: &str) -> Reply {
    answer(&json!({"kept": false, "why": why}))
}

/// `POST /api/clips?kind=&mime=&app=&app_name=` with what was copied as the body.
fn capture(home: &Path, req: &Request) -> Result<Reply, String> {
    let q = |k: &str| req.q(k).unwrap_or("").trim();
    let settings = Settings::load(home);
    let app = q("app");
    if let Some(why) = settings.refuses(app) {
        return Ok(left_out(why));
    }
    let Some(mut kind) = Kind::named(if q("kind").is_empty() {
        "text"
    } else {
        q("kind")
    }) else {
        return Ok(fail("A clip is text, link, picture or files.", 400));
    };
    let mime = if kind == Kind::Picture {
        if !settings.pictures {
            return Ok(left_out("Pictures aren't kept."));
        }
        match q("mime") {
            m @ ("image/png" | "image/jpeg" | "image/gif" | "image/tiff") => m,
            _ => return Ok(fail("A picture is a PNG, JPEG, GIF or TIFF.", 400)),
        }
    } else {
        let Ok(text) = std::str::from_utf8(&req.body) else {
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
    if req.body.is_empty() {
        return Ok(left_out("There's nothing in it."));
    }
    let clip = Held::of(home)?.clips()?.add(
        &New {
            kind,
            content: &req.body,
            mime,
            app: App {
                id: app.into(),
                name: q("app_name").into(),
            },
        },
        now(),
    )?;
    if kind == Kind::Picture
        && clip.text.is_empty()
        && let Some(tx) = TO_READ.get()
    {
        drop(tx.send((home.to_path_buf(), clip.id.clone())));
    }
    if settings.gb > 0.0 {
        Held::of(home)?.clips()?.prune(&settings, now(), ROUND)?;
    }
    Ok(answer(&json!({"kept": true, "clip": clip})))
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
