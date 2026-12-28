//! What's added on this device (a recording, pictures, files, a page) and Fusion doesn't have yet. Each waits in the
//! shared folder's `outbox/` as `<id>~<name>` until it's sent, so nothing is lost while the computer is asleep. It
//! goes in pieces: a Cloudflare tunnel takes 100 MB at most in one request, and a phone shouldn't hold a video in
//! memory. Recordings wait there too, each in a folder of its own ([`crate::tape`]).

use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::client::{Client, Problem};
use crate::sent::{self, Gone};
use crate::store::Folder;
use crate::tape::{self, Tape};

/// A piece's size.
pub const PIECE: usize = 8 * 1024 * 1024;
/// The same while it's being recorded: a screen recording may use 50 MB in all.
const LIVE_PIECE: usize = 1024 * 1024;

#[derive(Clone, Debug)]
pub struct Waiting {
    pub id: String,
    pub name: String,
    pub size: u64,
    /// How much of it Fusion has, from 0 to 1.
    pub sent: f64,
    /// It's being recorded now.
    pub now: bool,
    kept: Kept,
}

#[derive(Clone, Debug)]
enum Kept {
    File(PathBuf),
    Tape(Tape),
}

impl PartialEq for Waiting {
    fn eq(&self, o: &Waiting) -> bool {
        (&self.id, &self.name, self.size) == (&o.id, &o.name, o.size)
    }
}

/// How the name of a [`New`] ends: it's sent as what it is, not as a file.
pub const NEW: &str = ".fusion-add";

/// Something short to add: a to-do, a project or an area (ADR-163). Kept as JSON until Fusion has it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct New {
    /// `todo`, `project` or `area`.
    pub what: String,
    /// The to-do's words, or the project's or area's name.
    pub text: String,
    /// The project or area a to-do is for, as it was said. "": none.
    #[serde(default)]
    pub home: String,
}

impl New {
    /// Tell Fusion. `id` is what it waits under here: the same one twice is added once.
    pub fn tell(&self, client: &Client<'_>, id: &str) -> Result<Value, Problem> {
        let (at, body) = match self.what.as_str() {
            "project" | "area" => (
                "homes",
                json!({"kind": self.what, "name": self.text, "same_ok": true}),
            ),
            _ => (
                "todo",
                json!({"uid": uid(id), "text": self.text, "home": self.home}),
            ),
        };
        client.json("POST", at, Some(&body)).map_err(|e| match e {
            // (a Fusion from before to-dos says only this)
            Problem::Said(s) if s == "not found" => {
                Problem::Said("Your Fusion has no to-dos yet. Update it on your computer.".into())
            }
            e => e,
        })
    }
}

/// What a file here is known by: its letters and digits.
pub(crate) fn uid(id: &str) -> String {
    id.chars().filter(char::is_ascii_alphanumeric).collect()
}

impl Waiting {
    /// Its name, as the owner is shown it.
    pub fn shown(&self) -> &str {
        self.name.strip_suffix(NEW).unwrap_or(&self.name)
    }
}

/// One sender at a time in this process: the app opening and a file just added both start one.
static SENDING: Mutex<()> = Mutex::new(());

fn failed(e: &std::io::Error) -> String {
    format!("This wasn't kept on the device: {e}")
}

/// A place for a new file called `name` to be written to, then handed over with [`keep`]. `id`: letters and digits.
pub fn place(folder: &Folder, id: &str, name: &str) -> Result<PathBuf, String> {
    let dir = folder.outbox();
    fs::create_dir_all(&dir).map_err(|e| failed(&e))?;
    let name: String = name
        .chars()
        .map(|c| {
            if c == '/' || c == ':' || c.is_control() {
                ' '
            } else {
                c
            }
        })
        .collect();
    let id = uid(id);
    // (a file's name is 255 bytes at most)
    let mut start = 0;
    while name.len() - start > 180 || !name.is_char_boundary(start) {
        start += 1;
    }
    // (hidden until it's whole; its ending stays its own: iOS's recorder goes by it)
    Ok(dir.join(format!(".{id}~{}", &name[start..])))
}

/// The file at [`place`] is whole: it waits to be sent.
pub fn keep(at: &Path) -> Result<(), String> {
    let name = at.file_name().unwrap_or_default().to_string_lossy();
    fs::rename(at, at.with_file_name(name.trim_start_matches('.'))).map_err(|e| failed(&e))
}

/// Take away what was never finished: a recording or a copy the app was closed in the middle of. Only as the app opens.
pub fn tidy(folder: &Folder) {
    let waits = waiting(folder);
    for f in fs::read_dir(folder.outbox())
        .into_iter()
        .flatten()
        .flatten()
    {
        if tape::is(&f.path()) {
            continue;
        }
        let name = f.file_name().to_string_lossy().into_owned();
        let Some(hidden) = name.strip_prefix('.') else {
            continue;
        };
        // (how far one that still waits has been sent)
        let marks = hidden
            .strip_suffix(MARK)
            .is_some_and(|id| waits.iter().any(|w| w.id == id))
            || sent::is_wanted(folder, hidden, &waits);
        if !marks {
            let _ = fs::remove_file(f.path());
        }
    }
}

/// A web page as a file to add: named by its title, else by where it's from, with its address on top.
pub fn web_page(address: &str, html: &str) -> (String, String) {
    let low = html.to_ascii_lowercase();
    let title = low
        .find("<title")
        .and_then(|a| Some(a + low[a..].find('>')? + 1))
        .and_then(|a| Some(html[a..a + low[a..].find("</title")?].trim()))
        .map(|t| {
            t.replace("&amp;", "&")
                .replace("&#39;", "'")
                .replace("&quot;", "\"")
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
        })
        .filter(|t| !t.is_empty());
    let host = address.split("://").nth(1).unwrap_or(address);
    let name = title.unwrap_or_else(|| host.split(['/', '?', '#']).next().unwrap_or(host).into());
    let short: String = name.chars().take(100).collect();
    let safe = address.replace("--", "%2D%2D");
    // (where browsers put it too: after the doctype, or the page would be read as an old one)
    let at = if low.trim_start().starts_with("<!doctype") {
        low.find('>').map_or(0, |a| a + 1)
    } else {
        0
    };
    (
        format!("{}.html", short.trim().trim_end_matches('.')),
        format!(
            "{}\n<!-- saved from url=({:04}){safe} -->\n{}",
            &html[..at],
            safe.len(),
            &html[at..]
        ),
    )
}

/// Copy a file in, to be sent as `name`.
pub fn copy(folder: &Folder, id: &str, name: &str, from: &Path) -> Result<(), String> {
    let to = place(folder, id, name)?;
    fs::copy(from, &to).map_err(|e| failed(&e))?;
    keep(&to)
}

/// What waits, oldest first, with what's being recorded now.
pub fn waiting(folder: &Folder) -> Vec<Waiting> {
    let mut all: Vec<(Option<SystemTime>, Waiting)> = fs::read_dir(folder.outbox())
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|f| {
            let whole = f.file_name().into_string().ok()?;
            if whole.starts_with('.') {
                return None;
            }
            let (id, name) = whole.split_once('~')?;
            let m = f.metadata().ok()?;
            let sent = far(&mark(&f.path(), id), m.len());
            Some((
                m.modified().ok(),
                Waiting {
                    id: id.into(),
                    name: name.into(),
                    size: m.len(),
                    sent: sent as f64 / m.len().max(1) as f64,
                    now: false,
                    kept: Kept::File(f.path()),
                },
            ))
        })
        .collect();
    all.extend(tape::all(folder).into_iter().map(|(t, a)| {
        let began = Duration::try_from_secs_f64(a.began).unwrap_or_default();
        (
            Some(SystemTime::UNIX_EPOCH + began),
            Waiting {
                id: t.id.clone(),
                name: a.name,
                size: t.size(),
                sent: t.sent(),
                now: !a.over,
                kept: Kept::Tape(t),
            },
        )
    }));
    all.sort_by(|a, b| (a.0, &a.1.id).cmp(&(b.0, &b.1.id)));
    all.into_iter().map(|(_, w)| w).collect()
}

/// Whether something waits that can go now: a file, a recording that's over, or what follows one that has gone.
pub fn some_wait(folder: &Folder) -> bool {
    waiting(folder).iter().any(|w| !w.now) || sent::some_follow(folder)
}

/// Take in what the owner put in `dir` (Fusion's own place in the Files app), folders and all, and leave it empty.
/// What's still being written stays for the next time. How many were taken.
pub fn take_from(folder: &Folder, dir: &Path, id: &dyn Fn() -> String) -> Result<usize, String> {
    const STILL: std::time::Duration = std::time::Duration::from_secs(3);
    let mut taken = 0;
    for f in fs::read_dir(dir).into_iter().flatten().flatten() {
        let (at, name) = (f.path(), f.file_name().to_string_lossy().into_owned());
        // (iOS's own, and halves of a download)
        if name.starts_with('.') {
            continue;
        }
        let Ok(m) = f.metadata() else { continue };
        if f.file_type().is_ok_and(|t| t.is_symlink()) {
            continue;
        }
        if m.is_dir() {
            taken += take_from(folder, &at, id)?;
            // (only an empty one goes)
            let _ = fs::remove_dir(&at);
            continue;
        }
        let quiet = m
            .modified()
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|t| t >= STILL);
        if !quiet {
            continue;
        }
        copy(folder, &id(), &name, &at)?;
        fs::remove_file(&at).map_err(|e| failed(&e))?;
        taken += 1;
    }
    Ok(taken)
}

/// Take one back before it's sent. What's being recorded isn't taken away here.
pub fn forget(folder: &Folder, id: &str) -> Result<(), String> {
    for w in waiting(folder).iter().filter(|w| w.id == id && !w.now) {
        match &w.kept {
            Kept::File(p) => {
                fs::remove_file(p).map_err(|e| format!("This wasn't removed: {e}"))?;
                sent::forget(folder, id);
            }
            Kept::Tape(t) => t.throw_away(),
        }
    }
    Ok(())
}

/// Send all that waits: what Fusion took. One it won't take doesn't hold up the rest; without a connection they all
/// wait for the next time. A to-do it won't take (an older Fusion has none) is only said when nothing else went.
pub fn send(
    folder: &Folder,
    client: &Client<'_>,
    how_far: &dyn Fn(&Waiting, f64),
) -> Result<Vec<Gone>, Problem> {
    let mut gone = Vec::new();
    send_into(folder, client, how_far, &mut gone)?;
    Ok(gone)
}

/// The same, with what Fusion took in `gone` even where something else went wrong: a note may still follow those.
pub fn send_into(
    folder: &Folder,
    client: &Client<'_>,
    how_far: &dyn Fn(&Waiting, f64),
    gone: &mut Vec<Gone>,
) -> Result<(), Problem> {
    let _one = SENDING
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let (mut refused, mut held) = (None, None);
    for w in waiting(folder).iter().filter(|w| !w.now) {
        match give(folder, w, client, how_far) {
            Ok(g) => gone.push(g),
            Err(Problem::Said(why)) if w.name.ends_with(NEW) => held = held.or(Some(why)),
            Err(Problem::Said(why)) => refused = refused.or(Some(why)),
            Err(e) => return Err(e),
        }
    }
    sent::follow(folder, client)?;
    match refused.or(held.filter(|_| gone.is_empty())) {
        Some(why) => Err(Problem::Said(why)),
        None => Ok(()),
    }
}

/// Send what there is so far of a recording that's still being made. Nothing is waited for: while something else is
/// being sent, this goes another time.
pub fn send_live(t: &Tape, client: &Client<'_>) -> Result<(), Problem> {
    let _one = match SENDING.try_lock() {
        Ok(one) => one,
        Err(std::sync::TryLockError::Poisoned(p)) => p.into_inner(),
        Err(std::sync::TryLockError::WouldBlock) => return Ok(()),
    };
    t.give(client, LIVE_PIECE, &|_| {}).map(|_| ())
}

/// Send one that waits, and nothing before it: Siri and the Watch have seconds. False: something big is being sent
/// already, and this one goes another time.
pub fn send_one(folder: &Folder, client: &Client<'_>, id: &str) -> Result<bool, Problem> {
    let mut turns = 0;
    let _one = loop {
        match SENDING.try_lock() {
            Ok(one) => break one,
            Err(std::sync::TryLockError::Poisoned(p)) => break p.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) if turns < 20 => {
                turns += 1;
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            Err(std::sync::TryLockError::WouldBlock) => return Ok(false),
        }
    };
    let id = uid(id);
    for w in waiting(folder).iter().filter(|w| w.id == id) {
        give(folder, w, client, &|_, _| {})?;
    }
    Ok(true)
}

/// How far one that waits has been sent, kept beside it: iOS stops an app soon after it's left, and a long video goes on
/// from there the next time.
fn mark(file: &Path, id: &str) -> PathBuf {
    file.with_file_name(format!(".{id}{MARK}"))
}

/// What a mark says, for a file of this size.
fn far(mark: &Path, size: u64) -> u64 {
    fs::read_to_string(mark)
        .ok()
        .and_then(|t| t.parse().ok())
        .filter(|at| *at < size)
        .unwrap_or(0)
}

const MARK: &str = ".at";

fn give(
    folder: &Folder,
    w: &Waiting,
    client: &Client<'_>,
    how_far: &dyn Fn(&Waiting, f64),
) -> Result<Gone, Problem> {
    let path = match &w.kept {
        Kept::File(p) => p,
        Kept::Tape(t) => {
            t.give(client, PIECE, &|x| how_far(w, x))?;
            return Ok(Gone {
                id: w.id.clone(),
                kept: String::new(),
            });
        }
    };
    let mark = mark(path, &w.id);
    let from = far(&mark, w.size);
    let with = || sent::beside(folder, &w.id);
    let done = match give_from(w, path, &mark, from, &with, client, how_far) {
        // (Fusion hasn't what was sent before, or not as this device remembers it: the whole of it again)
        Err(Problem::Said(_)) if from > 0 => give_from(w, path, &mark, 0, &with, client, how_far),
        r => r,
    };
    let (kept, told) = done?;
    let _ = fs::remove_file(&mark);
    let gone = Gone {
        id: w.id.clone(),
        kept,
    };
    sent::went(folder, &gone, told.as_deref());
    Ok(gone)
}

/// Where Fusion put it, and what it was told with it.
fn give_from(
    w: &Waiting,
    path: &Path,
    mark: &Path,
    mut from: u64,
    with: &dyn Fn() -> Option<String>,
    client: &Client<'_>,
    how_far: &dyn Fn(&Waiting, f64),
) -> Result<(String, Option<String>), Problem> {
    let said = |e: std::io::Error| Problem::Said(format!("{} can't be read: {e}", w.name));
    // (one that can't be read as such goes as the file it is: nothing is lost)
    if w.name.ends_with(NEW)
        && let Some(new) = fs::read(path)
            .ok()
            .and_then(|b| serde_json::from_slice::<New>(&b).ok())
    {
        new.tell(client, &w.id)?;
        fs::remove_file(path).map_err(said)?;
        // (nothing goes with it, and nothing has to find it)
        return Ok((String::new(), None));
    }
    let mut f = File::open(path).map_err(said)?;
    f.seek(SeekFrom::Start(from)).map_err(said)?;
    let end = loop {
        let mut piece = Vec::new();
        (&mut f)
            .take(PIECE as u64)
            .read_to_end(&mut piece)
            .map_err(said)?;
        let next = from + piece.len() as u64;
        // (or it was cut short on disk: what's there is all there is)
        let last = next >= w.size || piece.len() < PIECE;
        let told = if last { with() } else { None };
        let v = client.add_piece(&w.id, &w.name, from, &piece, last, told.as_deref())?;
        from = next;
        how_far(w, from as f64 / w.size.max(1) as f64);
        if last {
            break (v["kept"].as_str().unwrap_or_default().to_string(), told);
        }
        // (without it, it starts over: slower, nothing lost)
        let _ = fs::write(mark, from.to_string());
    };
    fs::remove_file(path).map_err(said)?;
    Ok(end)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::tests::{account, fake, say};
    use serde_json::json;
    use std::sync::atomic::{AtomicBool, Ordering};

    #[test]
    fn a_web_page_is_named_by_its_title() {
        let (name, html) = web_page(
            "https://example.com/a?b=1",
            "<!DOCTYPE html><html><head><title>\n Rent &amp; bills </title></head><body>Hi</body></html>",
        );
        assert_eq!(name, "Rent & bills.html");
        assert!(
            html.starts_with(
                "<!DOCTYPE html>\n<!-- saved from url=(0025)https://example.com/a?b=1 -->\n<html>"
            ),
            "{html}"
        );
        assert_eq!(
            web_page("https://example.com/a", "plain").0,
            "example.com.html"
        );
    }

    #[test]
    fn waits_until_fusion_has_it() {
        let d = tempfile::tempdir().unwrap();
        let f = Folder::new(d.path());
        assert_eq!(waiting(&f), []);
        let whole = vec![7u8; PIECE + 5];
        let from = d.path().join("in.m4a");
        fs::write(&from, &whole).unwrap();
        copy(&f, "A-1", "Call: with/Sana.m4a", &from).unwrap();
        // one still being recorded isn't sent
        fs::write(place(&f, "B2", "Half.m4a").unwrap(), "x").unwrap();
        let w = waiting(&f);
        assert_eq!(
            (w.len(), w[0].name.as_str(), w[0].id.as_str()),
            (1, "Call  with Sana.m4a", "A1")
        );
        let a = account();
        let h = fake(|_| Err("asleep".into()));
        let c = Client::new(&h, &a, "t");
        assert_eq!(send(&f, &c, &|_, _| {}), Err(Problem::Unreachable));
        assert_eq!(waiting(&f).len(), 1, "it waits");
        let h = fake(|_| say(200, &json!({"ok": true})));
        let c = Client::new(&h, &a, "t");
        let far = Mutex::new(Vec::new());
        let n = send(&f, &c, &|_, x| far.lock().unwrap().push(x)).unwrap();
        assert_eq!((n.len(), waiting(&f).len()), (1, 0));
        let asked = h.1.lock().unwrap();
        assert_eq!(asked.len(), 2);
        assert!(
            asked[1]
                .url
                .ends_with("add?up=A1&from=8388608&name=Call%20%20with%20Sana.m4a&last=1")
        );
        assert_eq!(asked[1].body.as_ref().map(Vec::len), Some(5));
        assert_eq!(far.lock().unwrap().last(), Some(&1.0));
    }

    fn froms(asked: &Mutex<Vec<crate::client::Call>>) -> Vec<String> {
        let of = |u: &str| Some(u.split("from=").nth(1)?.split('&').next()?.to_string());
        let asked = asked.lock().unwrap();
        asked.iter().filter_map(|c| of(&c.url)).collect()
    }

    #[test]
    fn a_big_file_goes_on_from_where_it_was() {
        let d = tempfile::tempdir().unwrap();
        let f = Folder::new(d.path());
        let from = d.path().join("in.mov");
        fs::write(&from, vec![7u8; 2 * PIECE + 5]).unwrap();
        copy(&f, "A1", "Walk.mov", &from).unwrap();
        let a = account();
        // two pieces go, and the connection is lost
        let h = fake(|c| {
            if c.url.contains("last=1") {
                Err("gone".into())
            } else {
                say(200, &json!({"ok": true}))
            }
        });
        let c = Client::new(&h, &a, "t");
        assert_eq!(send(&f, &c, &|_, _| {}), Err(Problem::Unreachable));
        tidy(&f);
        // the next time only the rest goes
        let h = fake(|_| say(200, &json!({"ok": true})));
        assert_eq!(
            send(&f, &Client::new(&h, &a, "t"), &|_, _| {})
                .unwrap()
                .len(),
            1
        );
        assert_eq!(froms(&h.1), [(2 * PIECE).to_string()]);
        tidy(&f);
        assert_eq!(fs::read_dir(f.outbox()).unwrap().count(), 0);
        // Fusion threw the start away: it all goes again
        copy(&f, "B1", "Walk.mov", &from).unwrap();
        fs::write(f.outbox().join(".B1.at"), PIECE.to_string()).unwrap();
        let gone = AtomicBool::new(false);
        let h = fake(|c| {
            if c.url.contains("from=8388608") && !gone.swap(true, Ordering::SeqCst) {
                return say(409, &json!({"error": "A piece is missing"}));
            }
            say(200, &json!({"ok": true}))
        });
        assert_eq!(
            send(&f, &Client::new(&h, &a, "t"), &|_, _| {})
                .unwrap()
                .len(),
            1
        );
        assert_eq!(froms(&h.1).len(), 4);
    }

    #[test]
    fn one_that_is_refused_does_not_hold_up_a_recording() {
        let d = tempfile::tempdir().unwrap();
        let f = Folder::new(d.path());
        let from = d.path().join("x");
        fs::write(&from, "x").unwrap();
        copy(&f, "A1", "Bad.pdf", &from).unwrap();
        let about = |began| tape::About {
            name: "Recording.aac".into(),
            began,
            ..tape::About::default()
        };
        // (after the file: its date is now)
        let done = Tape::begin(&f, "T1", &about(4e9)).unwrap();
        fs::write(done.next_part(tape::How::Sound), "talk").unwrap();
        done.end().unwrap();
        let on = Tape::begin(&f, "T2", &about(5e9)).unwrap();
        fs::write(on.next_part(tape::How::Sound), "still").unwrap();
        let a = account();
        let h = fake(|c| {
            if c.url.contains("Bad.pdf") {
                say(413, &json!({"error": "Too big"}))
            } else {
                say(200, &json!({"ok": true}))
            }
        });
        let c = Client::new(&h, &a, "t");
        assert_eq!(
            send(&f, &c, &|_, _| {}),
            Err(Problem::Said("Too big".into()))
        );
        copy(&f, "A2", "Good.pdf", &from).unwrap();
        let mut gone = Vec::new();
        assert!(send_into(&f, &c, &|_, _| {}, &mut gone).is_err());
        assert_eq!(gone.iter().map(|g| &g.id).collect::<Vec<_>>(), ["A2"]);
        let left: Vec<(String, bool)> = waiting(&f).into_iter().map(|w| (w.name, w.now)).collect();
        assert_eq!(
            left,
            [("Bad.pdf".into(), false), ("Recording.aac".into(), true)]
        );
        // what's being recorded can't be taken away by mistake, and is sent as it grows
        forget(&f, "T2").unwrap();
        send_live(&on, &c).unwrap();
        tidy(&f);
        let w = waiting(&f);
        assert_eq!((w.len(), w[1].sent), (2, 1.0));
        on.throw_away();
    }

    #[test]
    fn takes_what_was_put_in_its_folder() {
        let d = tempfile::tempdir().unwrap();
        let f = Folder::new(d.path());
        let put = d.path().join("Send to Fusion");
        fs::create_dir_all(put.join("Lease")).unwrap();
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(60);
        for (name, still) in [
            ("a.pdf", true),
            ("Lease/b.pdf", true),
            (".DS_Store", true),
            ("half.mov", false),
        ] {
            let w = File::create(put.join(name)).unwrap();
            if still {
                w.set_modified(old).unwrap();
            }
        }
        let n = std::cell::Cell::new(0);
        let id = || {
            n.set(n.get() + 1);
            format!("t{}", n.get())
        };
        assert_eq!(take_from(&f, &put, &id), Ok(2));
        let mut names: Vec<_> = waiting(&f).into_iter().map(|w| w.name).collect();
        names.sort();
        assert_eq!(names, ["a.pdf", "b.pdf"]);
        assert!(put.join("half.mov").exists() && !put.join("Lease").exists());
        assert!(some_wait(&f));
    }

    #[test]
    fn a_long_name_keeps_its_ending_and_one_can_be_taken_back() {
        let d = tempfile::tempdir().unwrap();
        let f = Folder::new(d.path());
        let from = d.path().join("x");
        fs::write(&from, "").unwrap();
        copy(&f, "C3", &format!("{}.pdf", "پ".repeat(200)), &from).unwrap();
        let w = waiting(&f);
        assert!(w[0].name.ends_with("پ.pdf"));
        forget(&f, "C3").unwrap();
        assert_eq!(waiting(&f), []);
    }
}
