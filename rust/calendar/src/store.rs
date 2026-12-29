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
use crate::own::{self, Own};
use crate::read::{self, Book, Time};
use crate::zone::{self, Tz};

pub const FOLDER: &str = "calendars";
const LIST: &str = "calendars.json";
const OWN: &str = "own.json";
/// The two that are always there.
pub const MINE: &str = "own";
pub const EMAIL: &str = "email";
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
    /// address | file | own | email
    pub kind: String,
    /// Where it's read from. Whoever has it can read the calendar, so it never leaves this file.
    pub url: String,
    pub on: bool,
    /// Hours between looks.
    pub every: u32,
    pub added: f64,
    pub checked: Option<f64>,
    pub error: Option<String>,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Kept {
    calendars: Vec<Calendar>,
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

fn listed(home: &Path) -> Result<Vec<Calendar>, String> {
    let mut all = load::<Kept>(&folder(home).join(LIST))?.calendars;
    for (n, (id, name)) in [(MINE, "My events"), (EMAIL, "Invitations in email")]
        .into_iter()
        .enumerate()
    {
        if !all.iter().any(|c| c.id == id) {
            all.insert(
                n.min(all.len()),
                Calendar {
                    id: id.into(),
                    name: name.into(),
                    colour: COLOURS[n].into(),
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
    let out = f(&mut all)?;
    save(home, LIST, &Kept { calendars: all })?;
    Ok(out)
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
    if id == MINE || id == EMAIL {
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
    let _ = std::fs::remove_file(folder(home).join(format!("{id}.ics")));
    Ok(())
}

/// A file read as a calendar, or as it was read last when it hasn't changed. Repeats are worked out so many years
/// ahead, so one is read again now and then.
fn book(p: &Path, z: Tz, of: impl FnOnce() -> Option<String>) -> Arc<Book> {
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
    let b = Arc::new(of().and_then(|s| read::read(&s, z)).unwrap_or_default());
    // (a home that was left behind isn't kept in memory)
    if seen.len() > 200 {
        seen.clear();
    }
    seen.insert(p.to_path_buf(), (is.0, is.1, z, week, b.clone()));
    b
}

fn book_of(home: &Path, c: &Calendar, z: Tz) -> Arc<Book> {
    let dir = folder(home);
    if c.id == MINE {
        let p = dir.join(OWN);
        return book(&p, z, || Some(own::ics(&load::<Vec<Own>>(&p).ok()?, z)));
    }
    let p = dir.join(if c.id == EMAIL {
        invites::FILE.to_string()
    } else {
        format!("{}.ics", c.id)
    });
    book(&p, z, || {
        let s = fusion_crypt::door::read(&p).ok()?;
        Some(if c.id == EMAIL {
            invites::kept(&String::from_utf8_lossy(&s))
        } else {
            String::from_utf8_lossy(&s).into_owned()
        })
    })
}

/// One thing on, as pages and briefings show it.
#[derive(Clone, Debug)]
pub struct Event {
    pub calendar: String,
    pub name: String,
    pub colour: String,
    pub time: Time,
}

impl Event {
    /// The same for the same time of the same event.
    pub fn key(&self) -> String {
        format!("{}-{}", short(&self.time.what.uid), self.time.start)
    }

    pub fn json(&self, z: Tz) -> Value {
        let t = &self.time;
        let w = &t.what;
        let at = |s: i64| zone::local(z, s).format("%Y-%m-%dT%H:%M").to_string();
        let mine = self.calendar == MINE;
        json!({
            "id": self.key(),
            "calendar": self.calendar, "calendar_name": self.name, "colour": self.colour,
            "title": w.title, "place": w.place, "notes": w.notes, "link": w.link,
            "organizer": w.organizer, "people": w.guests,
            "start": if t.all_day { t.first.to_string() } else { at(t.start) },
            "end": if t.all_day { t.last.to_string() } else { at(t.end) },
            "at": t.start, "until": t.end,
            "day": t.first.to_string(), "last": t.last.to_string(),
            "all_day": t.all_day, "repeats": w.repeats, "free": w.free,
            // which of the owner's own events it is, to change it
            "own": mine.then(|| w.uid.trim_end_matches("@fusion")),
        })
    }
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
            let no = w.guests.iter().any(|g| {
                g.said == "declined" && me.iter().any(|m| m.eq_ignore_ascii_case(&g.email))
            });
            if no
                || (c.id == EMAIL && elsewhere.contains(&w.uid))
                || (!w.uid.is_empty() && !seen.insert((w.uid.clone(), t.start)))
                || !alike.insert((w.title.to_lowercase(), t.start, t.end))
            {
                continue;
            }
            all.push(Event {
                calendar: c.id.clone(),
                name: c.name.clone(),
                colour: c.colour.clone(),
                time: t.clone(),
            });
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

/// A new event of the owner's, or one changed; as it's kept.
pub fn put_own(home: &Path, id: Option<&str>, b: &Value) -> Result<Own, String> {
    let _held = held();
    let mut all: Vec<Own> = load(&folder(home).join(OWN))?;
    let i = match id {
        Some(id) => Some(
            all.iter()
                .position(|e| e.id == id)
                .ok_or("That event isn't in Fusion any more.")?,
        ),
        None => None,
    };
    let mut e = i.map_or_else(Own::default, |i| all[i].clone()).with(b)?;
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default();
    e.changed = now.as_secs_f64();
    match i {
        Some(i) => all[i] = e.clone(),
        None => {
            e.id = short(&format!("{} {} {}", now.as_nanos(), e.title, all.len()));
            all.push(e.clone());
        }
    }
    save(home, OWN, &all)?;
    Ok(e)
}

/// One of the owner's events, as it's kept.
pub fn own(home: &Path, id: &str) -> Result<Own, String> {
    let _held = held();
    load::<Vec<Own>>(&folder(home).join(OWN))?
        .into_iter()
        .find(|e| e.id == id)
        .ok_or_else(|| "That event isn't in Fusion any more.".into())
}

/// Deletes one; or, of one that repeats, only the time it's on a day. What it was.
pub fn drop_own(home: &Path, id: &str, day: Option<&str>) -> Result<Own, String> {
    let _held = held();
    let mut all: Vec<Own> = load(&folder(home).join(OWN))?;
    let i = all
        .iter()
        .position(|e| e.id == id)
        .ok_or("That event isn't in Fusion any more.")?;
    let was = all[i].clone();
    match day {
        Some(d) if !was.repeats.is_empty() => {
            let d = zone::day(d).ok_or("day: which day, like 2026-12-29")?;
            all[i].skip.push(d.to_string());
        }
        _ => {
            all.remove(i);
        }
    }
    save(home, OWN, &all)?;
    Ok(was)
}

/// The owner's events as an `.ics` file.
pub fn own_ics(home: &Path) -> Result<String, String> {
    let _held = held();
    let all: Vec<Own> = load(&folder(home).join(OWN))?;
    Ok(own::ics(&all, zone::here()))
}
