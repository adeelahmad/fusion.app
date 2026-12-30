//! The calendars Fusion writes to, event by event: the owner's own on this computer, and those kept in step with another
//! service ([`crate::sync`]). Each is one file, `<home>/calendars/<id>.items.json`.
//!
//! A change to an event of another service is kept beside what that service last said (`base`), as what was asked
//! ([`Op`]) and not only as its result. So it works offline, and when the event was changed there too by the time it's
//! sent, what was asked is done again on the newest: neither change is lost.

use std::path::Path;

use fusion_reads::pages::plain;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::change::{self, Op};
use crate::guests::{self, Answered, Letter};
use crate::own::Own;
use crate::store::{self, Calendar, MINE};
use crate::sync;
use crate::text;
use crate::zone::{self, Tz};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Todo {
    pub n: u64,
    pub op: Op,
    /// Where the owner was: the times asked for are that place's, wherever the computer is when it's sent.
    pub zone: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Item {
    pub uid: String,
    /// The event as it's shown: with what was changed here.
    pub ics: String,
    /// Its path at the service; empty: it isn't there yet, or it's a calendar of this computer.
    pub href: String,
    pub etag: String,
    /// What the service last said, while there are changes it hasn't taken.
    pub base: Option<String>,
    pub ops: Vec<Todo>,
    /// Deleted here, and not there yet.
    pub gone: bool,
    /// Why the service didn't take it.
    pub error: String,
    /// Notes with links in them, `[@Anna](/graph/node/v5)`. A link means nothing in another calendar app, so the
    /// event's own text says `@Anna`, and is shown as it was written as long as it says the same.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub linked: Vec<String>,
}

impl Item {
    /// Whether the service has yet to hear of something.
    pub fn waits(&self) -> bool {
        self.href.is_empty() || !self.ops.is_empty() || self.gone
    }

    /// What was asked, done again on what the service says now.
    pub fn rebase(&mut self, text: &str) {
        let mut now = text.to_string();
        for t in &self.ops {
            let z = t.zone.parse().unwrap_or_else(|_| zone::here());
            // (what can't be done any more, like a change to a time that's gone, isn't)
            if let Ok(next) = change::apply(&now, &t.op, z) {
                now = next;
            }
        }
        self.base = (!self.ops.is_empty()).then(|| text.to_string());
        self.ics = now;
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Items {
    /// How far it was read (`fusion_dav`'s token), and what the calendar's own mark was then.
    pub token: Option<String>,
    pub ctag: Option<String>,
    /// The number of the last change.
    pub n: u64,
    pub items: Vec<Item>,
}

pub(crate) fn file(id: &str) -> String {
    format!("{id}.items.json")
}

const OWN: &str = "own.json";
pub const GONE: &str = "That event isn't in Fusion any more.";

/// A calendar's events. The owner's own were in `own.json` before (ADR-201): it's read until something changes, and
/// stays as it was.
pub(crate) fn load(home: &Path, id: &str, z: Tz) -> Result<Items, String> {
    let dir = store::folder(home);
    let p = dir.join(file(id));
    if id != MINE || p.exists() {
        return store::load(&p);
    }
    let old: Vec<Own> = store::load(&dir.join(OWN))?;
    let items = old
        .iter()
        .filter_map(|o| {
            let uid = format!("{}@fusion", o.id);
            Some(Item {
                ics: change::from_own(&uid, o, z).ok()?,
                uid,
                ..Item::default()
            })
        })
        .collect();
    Ok(Items {
        items,
        ..Items::default()
    })
}

pub(crate) fn save(home: &Path, id: &str, all: &Items) -> Result<(), String> {
    let text = serde_json::to_string(all).map_err(|e| e.to_string())?;
    store::write(home, &file(id), &text)
}

/// What's asked for, with the notes as other calendars can show them; and as they were written.
fn plainly(body: &Value) -> (Value, Option<String>) {
    let mut b = body.clone();
    let said = body["notes"].as_str().map(str::trim).unwrap_or_default();
    let text = plain(said);
    if text == said {
        return (b, None);
    }
    b["notes"] = json!(text);
    (b, Some(said.into()))
}

fn link(i: &mut Item, said: Option<String>) {
    if let Some(s) = said {
        i.linked.retain(|l| plain(l) != plain(&s));
        i.linked.push(s);
        // (one for each time of an event that was changed by itself; not every version there ever was)
        let n = i.linked.len().saturating_sub(20);
        i.linked.drain(..n);
    }
}

/// The notes as they were written, when they still say the same.
fn relinked<'a>(i: &'a Item, notes: &str) -> Option<&'a str> {
    let same = |l: &&String| plain(l).trim() == notes.trim();
    i.linked.iter().find(same).map(String::as_str)
}

/// An event's text as Fusion shows it.
fn seen(i: &Item) -> std::borrow::Cow<'_, str> {
    if !i.linked.is_empty()
        && let Some(mut all) = text::parse(&i.ics)
    {
        for e in all.parts.iter_mut().filter(|p| p.name == "VEVENT") {
            if let Some(l) = relinked(i, &e.words("DESCRIPTION")) {
                e.say("DESCRIPTION", l);
            }
        }
        return all.text().into();
    }
    i.ics.as_str().into()
}

/// Everything in one, as iCalendar text.
pub(crate) fn whole(all: &Items) -> String {
    let there = all.items.iter().filter(|i| !i.gone);
    there.map(seen).collect::<Vec<_>>().join("\r\n")
}

/// How an event was before a change, to put it back: its calendar, its name, and its text (none: it wasn't there).
#[derive(Clone, Debug, PartialEq)]
pub struct Was {
    pub calendar: String,
    pub uid: String,
    pub ics: Option<String>,
    pub linked: Vec<String>,
}

/// Which times of an event that repeats a change is for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Scope {
    One(i64),
    After(i64),
    All,
}

impl Scope {
    /// `scope`: one | following | all; `at`: which time ([`crate::read::Time::at`]).
    pub fn of(scope: Option<&str>, at: Option<i64>) -> Result<Scope, String> {
        match (scope.unwrap_or("all"), at) {
            ("one", Some(t)) => Ok(Scope::One(t)),
            ("following", Some(t)) => Ok(Scope::After(t)),
            ("all" | "", _) => Ok(Scope::All),
            ("one" | "following", None) => Err("at: which time of it, as the event says".into()),
            _ => Err("scope: one, following or all".into()),
        }
    }
}

/// An event done, for whoever asked.
#[derive(Clone, Debug)]
pub struct Done {
    pub calendar: String,
    pub uid: String,
    pub was: Vec<Was>,
}

/// Some letters and numbers nothing else has.
fn unique(home: &Path) -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::SystemTime::UNIX_EPOCH)
        .unwrap_or_default();
    let n = N.fetch_add(1, Ordering::Relaxed);
    store::short(&format!(
        "{} {} {n} {}",
        now.as_nanos(),
        std::process::id(),
        home.display()
    ))
}

/// The calendars that can be written to.
fn writable(home: &Path) -> Result<Vec<Calendar>, String> {
    Ok(store::listed(home)?
        .into_iter()
        .filter(Calendar::writes)
        .collect())
}

/// The calendar an event is in: the one said, or the first that has it.
fn holding(
    home: &Path,
    id: &str,
    said: Option<&str>,
    z: Tz,
) -> Result<(Calendar, Items, usize), String> {
    for c in writable(home)? {
        if said.is_some_and(|s| s != c.id) {
            continue;
        }
        let all = load(home, &c.id, z)?;
        let here = |i: &Item| !i.gone && store::short(&i.uid) == id;
        if let Some(k) = all.items.iter().position(here) {
            return Ok((c, all, k));
        }
    }
    let theirs = store::listed(home)?
        .iter()
        .any(|c| said == Some(c.id.as_str()) && !c.writes());
    Err(if theirs {
        "That calendar can only be read: change the event where it's from.".into()
    } else {
        GONE.into()
    })
}

/// Does something to an event, now or once its service hears of it.
fn act(c: &Calendar, all: &mut Items, k: usize, op: Op, z: Tz) -> Result<(), String> {
    let i = &mut all.items[k];
    let next = change::apply(&i.ics, &op, z)?;
    if c.kind == "caldav" {
        all.n += 1;
        if i.base.is_none() {
            i.base = Some(i.ics.clone());
        }
        i.ops.push(Todo {
            n: all.n,
            op,
            zone: z.name().into(),
        });
        i.error = String::new();
    }
    i.ics = next;
    Ok(())
}

fn add(all: &mut Items, uid: &str, ics: String) {
    all.items.push(Item {
        uid: uid.into(),
        ics,
        ..Item::default()
    });
}

fn take(c: &Calendar, all: &mut Items, k: usize) {
    // (one its service never had, or that's only here, is just gone; one being sent is found gone when that's done)
    if c.kind == "caldav" {
        all.items[k].gone = true;
        all.items[k].error = String::new();
    } else {
        all.items.remove(k);
    }
}

/// The calendar a new event goes to: the one said, else the owner's usual one.
pub fn target(home: &Path, said: Option<&str>) -> Result<Calendar, String> {
    let all = writable(home)?;
    if let Some(s) = said.filter(|s| !s.is_empty()) {
        return all
            .into_iter()
            .find(|c| c.id == s)
            .ok_or_else(|| "calendar: one that can be written to".into());
    }
    let first = store::first_of(home)?;
    let k = all.iter().position(|c| c.id == first).unwrap_or(0);
    all.into_iter()
        .nth(k)
        .ok_or_else(|| "There's no calendar to write to.".into())
}

/// A new event.
pub fn create(home: &Path, body: &Value, z: Tz) -> Result<Done, String> {
    let _held = store::held();
    let c = target(home, body["calendar"].as_str())?;
    let mut all = load(home, &c.id, z)?;
    let uid = format!("{}@fusion", unique(home));
    let (body, said) = plainly(body);
    add(&mut all, &uid, change::fresh(&uid, &body, z)?);
    if let Some(i) = all.items.last_mut() {
        link(i, said);
    }
    save(home, &c.id, &all)?;
    Ok(Done {
        was: vec![Was {
            calendar: c.id.clone(),
            uid: uid.clone(),
            ics: None,
            linked: Vec::new(),
        }],
        calendar: c.id,
        uid,
    })
}

/// Whether a time is the first one an event happens.
fn is_first(ics: &str, at: i64, z: Tz) -> bool {
    crate::read::read(ics, z).is_none_or(|b| b.times.iter().all(|t| t.at >= at))
}

/// Changes an event. `id`: [`store::short`] of its name; `body` as its form gives it, and `calendar` to move it to.
pub fn set(
    home: &Path,
    id: &str,
    from: Option<&str>,
    scope: Scope,
    body: &Value,
    z: Tz,
) -> Result<Done, String> {
    let _held = store::held();
    let (c, mut all, k) = holding(home, id, from, z)?;
    let before = all.items[k].ics.clone();
    let uid = all.items[k].uid.clone();
    let (body, said) = plainly(body);
    let body = &body;
    let repeats = change::fields(&before, None, z).is_some_and(|o| !o.repeats.is_empty());
    let scope = match scope {
        _ if !repeats => Scope::All,
        Scope::After(t) if is_first(&before, t, z) => Scope::All,
        s => s,
    };
    let mut was = vec![Was {
        calendar: c.id.clone(),
        uid: uid.clone(),
        ics: Some(before.clone()),
        linked: all.items[k].linked.clone(),
    }];
    let to = match body["calendar"].as_str() {
        Some(t) if !t.is_empty() && t != c.id => Some(target(home, Some(t))?),
        _ => None,
    };
    if let Some(to) = to {
        if scope != Scope::All {
            return Err(
                "One time of an event that repeats stays in the calendar of the rest.".into(),
            );
        }
        let ics = change::apply(
            &before,
            &Op::Set {
                at: None,
                body: body.clone(),
            },
            z,
        )?;
        let mut there = load(home, &to.id, z)?;
        // (moved there and back again before its service heard of it: it's the one that was to be deleted)
        match there.items.iter().position(|i| i.uid == uid) {
            Some(k) => {
                there.items[k].gone = false;
                act(&to, &mut there, k, Op::Whole { ics }, z)?;
            }
            None => add(&mut there, &uid, ics),
        }
        link(&mut all.items[k], said);
        if let Some(i) = there.items.iter_mut().find(|i| i.uid == uid) {
            i.linked.clone_from(&all.items[k].linked);
        }
        save(home, &to.id, &there)?;
        take(&c, &mut all, k);
        save(home, &c.id, &all)?;
        was.push(Was {
            calendar: to.id.clone(),
            uid: uid.clone(),
            ics: None,
            linked: Vec::new(),
        });
        return Ok(Done {
            calendar: to.id,
            uid,
            was,
        });
    }
    let mut now = uid.clone();
    match scope {
        Scope::All => act(
            &c,
            &mut all,
            k,
            Op::Set {
                at: None,
                body: body.clone(),
            },
            z,
        )?,
        Scope::One(at) => act(
            &c,
            &mut all,
            k,
            Op::Set {
                at: Some(at),
                body: body.clone(),
            },
            z,
        )?,
        Scope::After(at) => {
            now = format!("{}@fusion", unique(home));
            let next = change::after(&before, &now, at, body, z)?;
            act(&c, &mut all, k, Op::End { at }, z)?;
            add(&mut all, &now, next);
            let linked = all.items[k].linked.clone();
            if let Some(i) = all.items.last_mut() {
                i.linked = linked;
            }
            was.push(Was {
                calendar: c.id.clone(),
                uid: now.clone(),
                ics: None,
                linked: Vec::new(),
            });
        }
    }
    if let Some(i) = all.items.iter_mut().find(|i| i.uid == now) {
        link(i, said);
    }
    save(home, &c.id, &all)?;
    Ok(Done {
        calendar: c.id,
        uid: now,
        was,
    })
}

/// Deletes an event, or some of its times.
pub fn remove(
    home: &Path,
    id: &str,
    from: Option<&str>,
    scope: Scope,
    z: Tz,
) -> Result<Done, String> {
    let _held = store::held();
    let (c, mut all, k) = holding(home, id, from, z)?;
    let (uid, before) = (all.items[k].uid.clone(), all.items[k].ics.clone());
    let linked = all.items[k].linked.clone();
    match scope {
        Scope::One(at) => act(&c, &mut all, k, Op::Skip { at }, z)?,
        Scope::After(at) if !is_first(&before, at, z) => {
            act(&c, &mut all, k, Op::End { at }, z)?;
        }
        _ => take(&c, &mut all, k),
    }
    // (the last of its times: nothing is left to keep)
    if scope != Scope::All
        && let Some(k) = all.items.iter().position(|i| i.uid == uid && !i.gone)
        && !change::happens(&all.items[k].ics, z)
    {
        take(&c, &mut all, k);
    }
    save(home, &c.id, &all)?;
    Ok(Done {
        was: vec![Was {
            calendar: c.id.clone(),
            uid: uid.clone(),
            ics: Some(before),
            linked,
        }],
        calendar: c.id,
        uid,
    })
}

/// The owner's answer to an invitation that's in one of their calendars.
pub fn answer(
    home: &Path,
    id: &str,
    from: Option<&str>,
    scope: Scope,
    said: &str,
    me: &[String],
    z: Tz,
) -> Result<Done, String> {
    let _held = store::held();
    let (c, mut all, k) = holding(home, id, from, z)?;
    let (uid, before) = (all.items[k].uid.clone(), all.items[k].ics.clone());
    let linked = all.items[k].linked.clone();
    let at = match scope {
        Scope::One(at) => Some(at),
        _ => None,
    };
    let op = Op::Answer {
        at,
        said: said.into(),
        me: me.to_vec(),
    };
    act(&c, &mut all, k, op, z)?;
    save(home, &c.id, &all)?;
    Ok(Done {
        was: vec![Was {
            calendar: c.id.clone(),
            uid: uid.clone(),
            ics: Some(before),
            linked,
        }],
        calendar: c.id,
        uid,
    })
}

/// Puts events back as they were.
pub fn back(home: &Path, was: &[Was], z: Tz) -> Result<(), String> {
    let _held = store::held();
    let cals = writable(home)?;
    for w in was {
        let c = cals
            .iter()
            .find(|c| c.id == w.calendar)
            .ok_or("Its calendar isn't in Fusion any more.")?;
        let mut all = load(home, &c.id, z)?;
        let k = all.items.iter().position(|i| i.uid == w.uid);
        match (&w.ics, k) {
            (None, Some(k)) => take(c, &mut all, k),
            (None, None) => {}
            (Some(ics), Some(k)) => {
                all.items[k].gone = false;
                let ics = newer(ics, &all.items[k].ics);
                act(c, &mut all, k, Op::Whole { ics }, z)?;
            }
            (Some(ics), None) => {
                // (guests may have heard that it's off: this is newer than that)
                let ics = if ics.contains("ATTENDEE") {
                    newer(ics, &newer(ics, ics))
                } else {
                    ics.clone()
                };
                add(&mut all, &w.uid, ics);
            }
        }
        if let Some(i) = all.items.iter_mut().find(|i| i.uid == w.uid) {
            i.linked.clone_from(&w.linked);
        }
        save(home, &c.id, &all)?;
    }
    Ok(())
}

/// What the guests of events are to be sent after a change of the owner's: `was`, how the events were before it. Only what
/// the owner asks people to, and only from calendars whose service doesn't write to guests by itself.
pub fn told(home: &Path, was: &[Was], me: &[String], z: Tz) -> Result<Vec<Letter>, String> {
    let _held = store::held();
    let cals = writable(home)?;
    let mut out = Vec::new();
    let mut seen: Vec<&str> = Vec::new();
    for w in was {
        if seen.contains(&w.uid.as_str()) {
            continue;
        }
        seen.push(&w.uid);
        // (moved from one calendar to another, it's in both lists)
        let (mut before, mut after) = (None, None);
        for w in was.iter().filter(|x| x.uid == w.uid) {
            let Some(c) = cals
                .iter()
                .find(|c| c.id == w.calendar && !sync::tells(home, c))
            else {
                continue;
            };
            before = before.or(w.ics.as_deref());
            if after.is_none() {
                let all = load(home, &c.id, z)?;
                let there = all.items.into_iter().find(|i| i.uid == w.uid && !i.gone);
                after = there.map(|i| i.ics);
            }
        }
        let mut letters = guests::letters(before, after.as_deref(), z);
        letters.retain(|l| me.contains(&l.from));
        for l in &mut letters {
            l.to.retain(|t| !me.contains(t));
        }
        letters.retain(|l| !l.to.is_empty());
        out.append(&mut letters);
    }
    Ok(out)
}

/// Whether a change has people in it, before or after: `was`, how its events were.
pub fn with_guests(home: &Path, was: &[Was], z: Tz) -> bool {
    let _held = store::held();
    let now = |w: &Was| {
        load(home, &w.calendar, z).is_ok_and(|all| {
            let mut there = all.items.iter().filter(|i| i.uid == w.uid && !i.gone);
            there.any(|i| i.ics.contains("ATTENDEE"))
        })
    };
    was.iter()
        .any(|w| w.ics.as_ref().is_some_and(|t| t.contains("ATTENDEE")) || now(w))
}

/// A guest's answer put with the event, when the owner asked them and no service does it. (Called with the calendars
/// held.) What changed: the event's id, and one of its times.
pub(crate) fn answered(
    home: &Path,
    a: &Answered,
    me: &[String],
    z: Tz,
) -> Result<Option<crate::read::Time>, String> {
    for c in writable(home)? {
        if sync::tells(home, &c) {
            continue;
        }
        let mut all = load(home, &c.id, z)?;
        let Some(k) = all.items.iter().position(|i| i.uid == a.uid && !i.gone) else {
            continue;
        };
        let before = all.items[k].ics.clone();
        let time = |ics: &str| {
            let b = crate::read::read(ics, z)?;
            let now = zone::now();
            let mut there = b.times.iter().filter(|t| a.at.is_none_or(|x| x == t.at));
            let next = there.clone().find(|t| t.end >= now);
            next.or_else(|| there.next_back()).cloned()
        };
        let Some(t) = time(&before).filter(|t| me.contains(&t.what.asker)) else {
            return Ok(None);
        };
        let same =
            |g: &crate::read::Guest| g.email.eq_ignore_ascii_case(&a.who) && g.said == a.said;
        if t.what.guests.iter().any(same) {
            return Ok(None);
        }
        let op = Op::Answer {
            at: a.at,
            said: a.said.clone(),
            me: vec![a.who.clone()],
        };
        // (someone who isn't asked, or a time that's gone: nothing to put)
        if act(&c, &mut all, k, op, z).is_err() {
            return Ok(None);
        }
        let after = time(&all.items[k].ics);
        save(home, &c.id, &all)?;
        return Ok(after);
    }
    Ok(None)
}

/// An event's older text, marked as changed after the newer one, so other programs take it.
fn newer(old: &str, now: &str) -> String {
    let count = |p: &text::Part| {
        let events = p.parts.iter().filter(|p| p.name == "VEVENT");
        events
            .filter_map(|e| text::value(e.line("SEQUENCE")?).trim().parse::<i64>().ok())
            .max()
            .unwrap_or(0)
    };
    let (Some(mut a), Some(b)) = (text::parse(old), text::parse(now)) else {
        return old.into();
    };
    let n = count(&b) + 1;
    for e in a.parts.iter_mut().filter(|p| p.name == "VEVENT") {
        e.set("SEQUENCE", Some(format!("SEQUENCE:{n}")));
    }
    a.text()
}

/// An event as its form shows it, and where it is. `at`: one of its times.
pub fn fields(
    home: &Path,
    id: &str,
    from: Option<&str>,
    at: Option<i64>,
    z: Tz,
) -> Result<Value, String> {
    let _held = store::held();
    let (c, all, k) = holding(home, id, from, z)?;
    let i = &all.items[k];
    let o = change::fields(&i.ics, at, z).ok_or("That event can't be read.")?;
    let mut v = json!(o);
    if let Some(l) = relinked(i, &o.notes) {
        v["notes"] = json!(l);
    }
    v["id"] = json!(id);
    v["calendar"] = json!(c.id);
    Ok(v)
}

/// The events whose service has yet to hear of something, by name, each with what went wrong ('' when nothing did).
pub(crate) fn state(all: &Items) -> std::collections::HashMap<String, String> {
    let there = all.items.iter().filter(|i| !i.gone && i.waits());
    there.map(|i| (i.uid.clone(), i.error.clone())).collect()
}

/// Puts what's in an `.ics` text into a calendar of the owner's, event by event; one that's there already is brought up to
/// date. How many came.
pub fn import(home: &Path, to: &str, raw: &str, z: Tz) -> Result<usize, String> {
    let _held = store::held();
    let c = target(home, Some(to))?;
    let mut all = load(home, &c.id, z)?;
    let top = text::parse(raw).ok_or("There's no calendar in that file.")?;
    let mut n = 0;
    let mut by: Vec<(String, text::Part)> = Vec::new();
    for e in top.parts.iter().filter(|p| p.name == "VEVENT") {
        let mut uid = e.words("UID").trim().to_string();
        let mut e = e.clone();
        if uid.is_empty() {
            uid = format!("{}@fusion", unique(home));
            e.set("UID", Some(format!("UID:{uid}")));
        }
        match by.iter_mut().find(|b| b.0 == uid) {
            Some(b) => b.1.parts.push(e),
            None => {
                let mut one = text::Part::new("VCALENDAR");
                one.lines = vec![
                    "VERSION:2.0".into(),
                    "PRODID:-//Fusion//Calendar//EN".into(),
                ];
                let zones = top.parts.iter().filter(|p| p.name == "VTIMEZONE");
                one.parts.extend(zones.cloned());
                one.parts.push(e);
                by.push((uid, one));
            }
        }
    }
    for (uid, one) in by {
        let ics = one.text();
        if crate::read::read(&ics, z).is_none_or(|b| b.times.is_empty()) {
            continue;
        }
        n += 1;
        match all.items.iter().position(|i| i.uid == uid) {
            Some(k) => {
                all.items[k].gone = false;
                act(&c, &mut all, k, Op::Whole { ics }, z)?;
            }
            None => add(&mut all, &uid, ics),
        }
    }
    save(home, &c.id, &all)?;
    Ok(n)
}

/// A calendar as one `.ics` file, for any other program.
pub fn export(home: &Path, id: &str, z: Tz) -> Result<String, String> {
    let _held = store::held();
    let c = store::listed(home)?;
    let c = c
        .iter()
        .find(|c| c.id == id)
        .ok_or("That calendar isn't in Fusion any more.")?;
    let mut out = text::Part::new("VCALENDAR");
    out.lines = vec![
        "VERSION:2.0".into(),
        "PRODID:-//Fusion//Calendar//EN".into(),
        format!("X-WR-CALNAME:{}", text::esc(&c.name)),
    ];
    let mut zones = Vec::new();
    for i in load(home, id, z)?.items.iter().filter(|i| !i.gone) {
        for p in text::parse(&i.ics).map(|p| p.parts).unwrap_or_default() {
            if p.name == "VTIMEZONE" {
                if zones.contains(&p.words("TZID")) {
                    continue;
                }
                zones.push(p.words("TZID"));
                out.parts.insert(0, p);
            } else {
                out.parts.push(p);
            }
        }
    }
    Ok(out.text())
}
