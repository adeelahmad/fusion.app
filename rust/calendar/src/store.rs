//! The calendars kept, in `<home>/calendars`: `calendars.json` (which there are, and how each is to be shown), the
//! last good copy of each as `<id>.ics`, the owner's own events and the invitations found in email.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::SystemTime;

use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::invites;
use crate::items;
use crate::read::{self, Book, Time};
use crate::zone::{self, Tz};

pub const FOLDER: &str = "calendars";
const LIST: &str = "calendars.json";
/// The ones that are always there: the owner's own, email's, and what Fusion knows from elsewhere (people's days, to-dos
/// with a day), which the app brings.
pub const MINE: &str = "own";
pub const EMAIL: &str = "email";
pub const BIRTHDAYS: &str = "birthdays";
pub const TODOS: &str = "todos";
const ALWAYS: [(&str, &str, &str); 4] = [
    (MINE, "My events", "blue"),
    (EMAIL, "Invitations in email", "green"),
    (BIRTHDAYS, "Birthdays", "pink"),
    (TODOS, "To-dos", "grey"),
];
/// What a calendar can be shown in, in the order they're handed out.
pub const COLOURS: [&str; 8] = [
    "blue", "green", "orange", "purple", "red", "teal", "pink", "grey",
];

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Calendar {
    pub id: String,
    pub name: String,
    pub colour: String,
    /// address | file | own | email | local (another of the owner's, on this computer) | caldav (kept in step)
    pub kind: String,
    /// Where it's read from. Whoever has it can read the calendar, so it never leaves this file.
    pub url: String,
    pub on: bool,
    /// Hours between looks.
    pub every: u32,
    pub added: f64,
    pub checked: Option<f64>,
    pub error: Option<String>,
    /// The account it's from (`fusion_dav::accounts`).
    pub account: String,
    /// Shared with the owner to read only.
    pub read_only: bool,
    /// Whether Fusion reminds of its events; not said: when nothing else does.
    pub remind: Option<bool>,
}

impl Calendar {
    /// Whether its events can be changed here.
    pub fn writes(&self) -> bool {
        matches!(self.kind.as_str(), "own" | "local" | "caldav") && !self.read_only
    }

    /// Whether it's one of the owner's from outside, that they brought to Fusion.
    pub fn brought(&self) -> bool {
        matches!(self.kind.as_str(), "address" | "file" | "caldav")
    }

    /// Whether Fusion says it when one of its events is about to start. The owner's other devices do that for a calendar
    /// they have too, so there it's off until it's asked for.
    pub fn reminds(&self) -> bool {
        self.remind
            .unwrap_or(matches!(self.kind.as_str(), "own" | "local"))
    }
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Kept {
    calendars: Vec<Calendar>,
    /// Where a new event goes; empty: nobody chose.
    first: String,
}

static FILES: Mutex<()> = Mutex::new(());

type Seen = HashMap<PathBuf, (SystemTime, u64, Tz, i64, Arc<Book>)>;
static BOOKS: LazyLock<Mutex<Seen>> = LazyLock::new(Mutex::default);

pub fn folder(home: &Path) -> PathBuf {
    home.join(FOLDER)
}

pub(crate) fn load<T: Default + for<'a> Deserialize<'a>>(p: &Path) -> Result<T, String> {
    let named = p.file_name().unwrap_or_default().to_string_lossy();
    match fusion_crypt::door::read_to_string(p) {
        Ok(s) => serde_json::from_str(&s)
            .map_err(|e| format!("{named} in Fusion's calendars folder can't be read: {e}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(T::default()),
        Err(e) => Err(format!(
            "{named} in Fusion's calendars folder can't be read: {e}"
        )),
    }
}

/// A file put in the calendars folder, whole or not at all; only this user can open the folder.
pub(crate) fn write(home: &Path, name: &str, text: &str) -> Result<(), String> {
    let dir = folder(home);
    let failed = |e: std::io::Error| format!("The calendar wasn't saved: {e}");
    if !dir.is_dir() {
        std::fs::create_dir_all(&dir).map_err(failed)?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).map_err(failed)?;
    }
    // (locked when the library is: a private address, and where the owner is and when, are in here)
    let part = dir.join(format!("{name}.part"));
    fusion_crypt::door::put(&part, text).map_err(failed)?;
    std::fs::rename(&part, dir.join(name)).map_err(failed)
}

pub(crate) fn save<T: Serialize>(home: &Path, name: &str, v: &T) -> Result<(), String> {
    let text = serde_json::to_string_pretty(v).map_err(|e| e.to_string())?;
    write(home, name, &text)
}

pub(crate) fn held() -> std::sync::MutexGuard<'static, ()> {
    FILES.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Some letters and numbers that stand for a text.
pub fn short(s: &str) -> String {
    let d = Sha256::digest(s.as_bytes());
    d.iter().take(8).map(|b| format!("{b:02x}")).collect()
}

/// Every calendar: the owner's own and email's first, though nothing was ever saved of them.
pub fn list(home: &Path) -> Result<Vec<Calendar>, String> {
    let _held = held();
    listed(home)
}

pub(crate) fn listed(home: &Path) -> Result<Vec<Calendar>, String> {
    let mut all = load::<Kept>(&folder(home).join(LIST))?.calendars;
    for (n, (id, name, colour)) in ALWAYS.into_iter().enumerate() {
        if !all.iter().any(|c| c.id == id) {
            all.insert(
                n.min(all.len()),
                Calendar {
                    id: id.into(),
                    name: name.into(),
                    colour: colour.into(),
                    kind: id.into(),
                    on: true,
                    ..Calendar::default()
                },
            );
        }
    }
    Ok(all)
}

/// Changes the list, under its lock.
pub fn change<T>(
    home: &Path,
    f: impl FnOnce(&mut Vec<Calendar>) -> Result<T, String>,
) -> Result<T, String> {
    let _held = held();
    let mut all = listed(home)?;
    let was = all.clone();
    let out = f(&mut all)?;
    if all != was {
        let first = first_said(home)?;
        save(
            home,
            LIST,
            &Kept {
                calendars: all,
                first,
            },
        )?;
    }
    Ok(out)
}

/// The calendar somebody chose for new events, under the lock.
pub(crate) fn first_said(home: &Path) -> Result<String, String> {
    Ok(load::<Kept>(&folder(home).join(LIST))?.first)
}

/// Where a new event goes, under the lock.
pub(crate) fn first_of(home: &Path) -> Result<String, String> {
    let said = first_said(home)?;
    let there = listed(home)?.iter().any(|c| c.id == said && c.writes());
    Ok(if there { said } else { MINE.into() })
}

pub(crate) fn set_first(home: &Path, id: &str) -> Result<(), String> {
    let mut kept: Kept = load(&folder(home).join(LIST))?;
    kept.first = id.into();
    save(home, LIST, &kept)
}

/// Where a new event goes.
pub fn first(home: &Path) -> Result<String, String> {
    let _held = held();
    first_of(home)
}

/// Chooses where a new event goes.
pub fn choose(home: &Path, id: &str) -> Result<(), String> {
    let _held = held();
    if !listed(home)?.iter().any(|c| c.id == id && c.writes()) {
        return Err("That calendar can only be read.".into());
    }
    set_first(home, id)
}

/// Another calendar of the owner's, on this computer.
pub fn make(home: &Path, name: &str, colour: Option<&str>) -> Result<Calendar, String> {
    let name: String = name.trim().chars().take(80).collect();
    if name.is_empty() {
        return Err("name: what to call it".into());
    }
    change(home, |all| {
        let c = Calendar {
            id: short(&format!("{} {name}", fusion_catalogue::clock::time())),
            name,
            colour: colour
                .filter(|c| COLOURS.contains(c))
                .map_or_else(|| self::colour(all), str::to_string),
            kind: "local".into(),
            on: true,
            added: fusion_catalogue::clock::time(),
            ..Calendar::default()
        };
        all.push(c.clone());
        Ok(c)
    })
}

/// The files of a calendar that's gone.
pub(crate) fn clean(home: &Path, id: &str) {
    for n in [format!("{id}.ics"), items::file(id)] {
        let _ = std::fs::remove_file(folder(home).join(n));
    }
}

/// A colour no calendar has yet.
pub fn colour(all: &[Calendar]) -> String {
    COLOURS
        .iter()
        .find(|c| !all.iter().any(|x| x.colour == **c))
        .unwrap_or(&COLOURS[all.len() % COLOURS.len()])
        .to_string()
}

/// Keeps what an address or a file gave; what's in it, and what it calls itself.
pub fn keep(home: &Path, id: &str, raw: &str) -> Result<Arc<Book>, String> {
    let z = zone::here();
    let book = read::read(raw, z).ok_or("What this address gives isn't a calendar.")?;
    write(home, &format!("{id}.ics"), raw)?;
    Ok(Arc::new(book))
}

/// Stops keeping one: its copy goes too.
pub fn forget(home: &Path, id: &str) -> Result<(), String> {
    if ALWAYS.iter().any(|a| a.0 == id) {
        return Err("This one is always here. Turn it off to hide it.".into());
    }
    change(home, |all| {
        let n = all.len();
        all.retain(|c| c.id != id);
        if all.len() == n {
            return Err("That calendar isn't in Fusion any more.".into());
        }
        Ok(())
    })?;
    clean(home, id);
    Ok(())
}

/// A file read as a calendar, or as it was read last when it hasn't changed. Repeats are worked out so many years
/// ahead, so one is read again now and then.
fn book(p: &Path, z: Tz, of: impl FnOnce() -> Option<Book>) -> Arc<Book> {
    let Ok(m) = std::fs::metadata(p) else {
        return Arc::default();
    };
    let is = (m.modified().unwrap_or(SystemTime::UNIX_EPOCH), m.len());
    let week = zone::now() / (7 * 86_400);
    let mut seen = BOOKS.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((t, n, zz, w, b)) = seen.get(p)
        && (*t, *n) == is
        && *zz == z
        && *w == week
    {
        return b.clone();
    }
    let b = Arc::new(of().unwrap_or_default());
    // (a home that was left behind isn't kept in memory)
    if seen.len() > 200 {
        seen.clear();
    }
    seen.insert(p.to_path_buf(), (is.0, is.1, z, week, b.clone()));
    b
}

pub(crate) fn book_of(home: &Path, c: &Calendar, z: Tz) -> Arc<Book> {
    let dir = folder(home);
    if matches!(c.kind.as_str(), "own" | "local" | "caldav") {
        let p = dir.join(items::file(&c.id));
        // (events from before there was such a file)
        let p = if c.id == MINE && !p.exists() {
            dir.join("own.json")
        } else {
            p
        };
        return book(&p, z, || {
            let all = items::load(home, &c.id, z).ok()?;
            let mut b = read::read(&items::whole(&all), z)?;
            if c.kind == "caldav" {
                b.waiting = items::state(&all);
            }
            Some(b)
        });
    }
    let p = dir.join(if c.id == EMAIL {
        invites::FILE.to_string()
    } else {
        format!("{}.ics", c.id)
    });
    book(&p, z, || {
        let s = fusion_crypt::door::read(&p).ok()?;
        let s = String::from_utf8_lossy(&s);
        if c.id == EMAIL {
            read::read(&invites::kept(&s), z)
        } else {
            read::read(&s, z)
        }
    })
}

/// One thing on, as pages and briefings show it.
#[derive(Clone, Debug)]
pub struct Event {
    pub calendar: String,
    pub name: String,
    pub colour: String,
    pub time: Time,
    /// It can be changed here.
    pub writes: bool,
    /// Its service hasn't heard of the last change, and why not.
    pub waits: bool,
    pub error: String,
    /// The owner's own answer, when they're asked: accepted | declined | tentative | '' (nothing yet).
    pub said: Option<String>,
    /// The owner asks the people in it.
    pub mine: bool,
}

impl Event {
    /// The same for the same time of the same event.
    pub fn key(&self) -> String {
        format!("{}-{}", self.event(), self.time.start)
    }

    /// The event itself, whenever it happens: what `event:` links to.
    pub fn event(&self) -> String {
        short(&self.time.what.uid)
    }

    pub fn json(&self, z: Tz) -> Value {
        let t = &self.time;
        let w = &t.what;
        let at = |s: i64| zone::local(z, s).format("%Y-%m-%dT%H:%M").to_string();
        json!({
            "id": self.key(), "event": self.event(),
            "calendar": self.calendar, "calendar_name": self.name, "colour": self.colour,
            "title": w.title, "place": w.place, "notes": w.notes, "link": w.link,
            "organizer": w.organizer, "mine": self.mine, "people": w.guests,
            "start": if t.all_day { t.first.to_string() } else { at(t.start) },
            "end": if t.all_day { t.last.to_string() } else { at(t.end) },
            "at": t.start, "until": t.end, "time": t.at,
            "day": t.first.to_string(), "last": t.last.to_string(),
            "all_day": t.all_day, "repeats": w.repeats, "free": w.free,
            "writes": self.writes, "waits": self.waits, "error": self.error, "said": self.said,
            "remind": w.remind,
        })
    }
}

fn said(t: &Time, me: &[String]) -> Option<String> {
    let mine = |g: &&read::Guest| me.iter().any(|m| m.eq_ignore_ascii_case(&g.email));
    t.what.guests.iter().find(mine).map(|g| g.said.clone())
}

fn event_of(c: &Calendar, b: &Book, t: &Time, me: &[String]) -> Event {
    let waiting = b.waiting.get(&t.what.uid);
    Event {
        calendar: c.id.clone(),
        name: c.name.clone(),
        colour: c.colour.clone(),
        time: t.clone(),
        writes: c.writes(),
        waits: waiting.is_some(),
        error: waiting.cloned().unwrap_or_default(),
        said: said(t, me),
        mine: me.iter().any(|m| m.eq_ignore_ascii_case(&t.what.asker)),
    }
}

/// An event by what `event:` links to it with: the time asked for (as [`Time::at`]), else the next it's on, else the
/// last. `from`: the calendar to look in.
pub fn find(
    home: &Path,
    z: Tz,
    id: &str,
    at: Option<i64>,
    from: Option<&str>,
    me: &[String],
) -> Result<Option<Event>, String> {
    let now = zone::now();
    let mut cals = list(home)?;
    cals.retain(|c| from.is_none_or(|f| f == c.id));
    cals.sort_by_key(|c| (!c.on, c.id == EMAIL));
    for c in &cals {
        let b = book_of(home, c, z);
        let mut best: Option<&Time> = None;
        for t in b.times.iter().filter(|t| short(&t.what.uid) == id) {
            if at.is_some_and(|a| a == t.at) {
                best = Some(t);
                break;
            }
            if best.is_none_or(|b| b.end <= now) {
                best = Some(t);
            }
        }
        if let Some(t) = best {
            return Ok(Some(event_of(c, &b, t, me)));
        }
    }
    Ok(None)
}

/// Everything on from one day to another, both counted, in order; an event in two calendars once. `me`: the owner's
/// own addresses, so what they said no to isn't there.
pub fn on(
    home: &Path,
    z: Tz,
    from: NaiveDate,
    to: NaiveDate,
    me: &[String],
) -> Result<Vec<Event>, String> {
    let mut all: Vec<Event> = Vec::new();
    // (an invitation that's in a calendar too: the calendar has the owner's answer, so it goes first)
    let mut cals: Vec<Calendar> = list(home)?.into_iter().filter(|c| c.on).collect();
    cals.sort_by_key(|c| c.id == EMAIL);
    let mut seen: HashSet<(String, i64)> = HashSet::new();
    let mut alike: HashSet<(String, i64, i64)> = HashSet::new();
    let mut elsewhere: HashSet<String> = HashSet::new();
    for c in &cals {
        let b = book_of(home, c, z);
        if c.id == EMAIL {
            // (moved in the calendar, and its old time still in the email)
            elsewhere = all.iter().map(|e| e.time.what.uid.clone()).collect();
        }
        for t in b.between(from, to) {
            let w = &t.what;
            let said = said(t, me);
            if said.as_deref() == Some("declined")
                || (c.id == EMAIL && elsewhere.contains(&w.uid))
                || (!w.uid.is_empty() && !seen.insert((w.uid.clone(), t.start)))
                || !alike.insert((w.title.to_lowercase(), t.start, t.end))
            {
                continue;
            }
            all.push(event_of(c, &b, t, me));
        }
    }
    // (what's on all day first)
    all.sort_by(|a, b| {
        (a.time.first, !a.time.all_day, a.time.start, a.time.end).cmp(&(
            b.time.first,
            !b.time.all_day,
            b.time.start,
            b.time.end,
        ))
    });
    Ok(all)
}
