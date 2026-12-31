//! Invitations in the owner's email, with nothing to set up. Every program that sends one puts the event in the letter
//! as iCalendar; a later letter changes it, or calls it off. Letters are read once, as they come.
//!
//! Anyone can send an invitation, so only one in a letter Fusion's own rules took in (`fusion_mail::relevance`: from
//! someone the owner knows, or with something in it for them) is on the calendar by itself. The rest wait to be asked
//! about.

use std::path::Path;

use calcard::icalendar::{
    ICalendar, ICalendarComponent, ICalendarComponentType, ICalendarProperty, ICalendarValue,
};
use fusion_catalogue::Store;
use fusion_reads::db::{self, at, i};
use pycompat::Py;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::change::{self, Op};
use crate::guests::{self, Answered, Letter};
use crate::items;
use crate::read;
use crate::store;
use crate::zone::{self, Tz};

pub const FILE: &str = "invitations.json";
/// How many letters one look reads.
const AT_ONCE: i64 = 400;
/// The most kept; the ones longest over go first.
const MOST: usize = 5000;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Invite {
    pub id: String,
    pub uid: String,
    /// The event as iCalendar, with the times that were changed.
    pub ics: String,
    /// How many times it was changed, and when it was written: a letter read late doesn't undo a newer one.
    pub sequence: i64,
    pub stamp: String,
    /// kept (on the calendar) | found (waits for the owner) | no
    pub state: String,
    pub off: bool,
    /// The letter: its row in the Inbox, and whom it's from.
    pub letter: i64,
    pub from: String,
    /// The address the first letter came from: beside whoever runs the event, only it may change it.
    pub by: String,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Found {
    /// The last letter read.
    after: i64,
    invites: Vec<Invite>,
}

/// Those on the calendar, as one iCalendar text.
pub(crate) fn kept(file: &str) -> String {
    serde_json::from_str::<Found>(file)
        .unwrap_or_default()
        .invites
        .iter()
        .filter(|v| v.state == "kept" && !v.off)
        .map(|v| v.ics.as_str())
        .collect::<Vec<_>>()
        .join("\r\n")
}

fn first<'a>(c: &'a ICalendarComponent, p: &ICalendarProperty) -> Option<&'a ICalendarValue> {
    c.property(p)?.values.first()
}

fn stamp(c: &ICalendarComponent) -> String {
    first(c, &ICalendarProperty::Dtstamp)
        .and_then(|v| v.as_partial_date_time()?.to_rfc3339())
        .unwrap_or_default()
}

fn sequence(c: &ICalendarComponent) -> i64 {
    first(c, &ICalendarProperty::Sequence)
        .and_then(ICalendarValue::as_integer)
        .unwrap_or(0)
}

/// An event in a letter: what the letter asks of it, the event, and its calendar's time zones.
struct Asked<'a> {
    method: String,
    all: &'a ICalendar,
    event: &'a ICalendarComponent,
}

fn asked(all: &ICalendar) -> impl Iterator<Item = Asked<'_>> {
    let method = all
        .components
        .first()
        .and_then(|c| first(c, &ICalendarProperty::Method)?.as_text())
        .unwrap_or("PUBLISH")
        .to_uppercase();
    all.components
        .iter()
        .filter(|c| c.component_type == ICalendarComponentType::VEvent && c.uid().is_some())
        .map(move |event| Asked {
            method: method.clone(),
            all,
            event,
        })
}

/// Events by themselves, as text, with their time zones.
fn written(all: &ICalendar, events: &[ICalendarComponent]) -> String {
    let mut out = ICalendar::default();
    let mut top = ICalendarComponent::new(ICalendarComponentType::VCalendar);
    top.add_property(
        ICalendarProperty::Version,
        ICalendarValue::Text("2.0".into()),
    );
    for n in 0..events.len() {
        top.component_ids.push(n as u32 + 1);
    }
    out.components.push(top);
    for e in events {
        // (its reminders stay behind: Fusion has its own)
        out.components.push(ICalendarComponent {
            component_ids: Vec::new(),
            ..e.clone()
        });
    }
    out.copy_timezones(all);
    out.to_string()
}

/// Whether a letter from `address` may change what's kept: it's from whoever runs the event, or from the address that
/// asked first. A guest knows the event's number too, and mustn't call it off for everyone.
fn may(v: &Invite, address: &str) -> bool {
    let runs = read::calendars(&v.ics)
        .iter()
        .flat_map(|c| &c.components)
        .find_map(|c| c.property(&ICalendarProperty::Organizer))
        .map(|o| read::guest(o).email.to_lowercase())
        .unwrap_or_default();
    let is = |a: &str| !a.is_empty() && a.eq_ignore_ascii_case(address.trim());
    // (kept before the address was, and with nobody who runs it: as it was)
    (runs.is_empty() && v.by.is_empty()) || is(&runs) || is(&v.by)
}

/// Takes in what a letter asks. `sure`: it's on the calendar by itself.
pub fn take(
    all: &mut Vec<Invite>,
    raw: &str,
    sure: bool,
    letter: i64,
    from: (&str, &str),
) -> usize {
    let mut n = 0;
    for cal in read::calendars(raw) {
        for a in asked(&cal) {
            // (a REPLY is read by [`look`]; COUNTER and the rest are between the people in it and whoever runs it)
            let off = match a.method.as_str() {
                "REQUEST" | "PUBLISH" | "ADD" => first(a.event, &ICalendarProperty::Status)
                    .and_then(ICalendarValue::as_text)
                    .is_some_and(|s| s.eq_ignore_ascii_case("CANCELLED")),
                "CANCEL" => true,
                _ => continue,
            };
            let uid = a.event.uid().unwrap_or("").to_string();
            if uid.is_empty() || uid.len() > 1000 {
                continue;
            }
            let (seq, when) = (sequence(a.event), stamp(a.event));
            let one = a.event.is_recurrence_override();
            let known = all.iter().position(|v| v.uid == uid);
            if known.is_some_and(|k| !may(&all[k], from.1)) {
                fusion_reads::logs::warning(
                    "calendars: an email tried to change an event that somebody else runs, and was left out",
                );
                continue;
            }
            n += 1;
            let Some(k) = known else {
                all.push(Invite {
                    id: store::short(&uid),
                    uid,
                    ics: written(a.all, std::slice::from_ref(&of_state(a.event, off && one))),
                    sequence: seq,
                    stamp: when,
                    state: if sure { "kept" } else { "found" }.into(),
                    off: off && !one,
                    letter,
                    from: from.0.into(),
                    by: from.1.into(),
                });
                continue;
            };
            let v = &mut all[k];
            if one {
                // one time of it, moved or called off: beside the rest
                let was = read::calendars(&v.ics);
                let mut events: Vec<ICalendarComponent> = was
                    .iter()
                    .flat_map(|c| &c.components)
                    .filter(|c| c.component_type == ICalendarComponentType::VEvent)
                    .cloned()
                    .collect();
                let rid = first(a.event, &ICalendarProperty::RecurrenceId).cloned();
                let older = |c: &ICalendarComponent| {
                    first(c, &ICalendarProperty::RecurrenceId).cloned() == rid
                };
                if events
                    .iter()
                    .any(|c| older(c) && (sequence(c), stamp(c)) > (seq, when.clone()))
                {
                    continue;
                }
                events.retain(|c| !older(c));
                events.push(of_state(a.event, off));
                // (the time zones of both: the same names mean the same zones)
                let mut zones = a.all.clone();
                for c in &was {
                    if zones.timezones().next().is_none() {
                        zones = c.clone();
                    }
                }
                v.ics = written(&zones, &events);
            } else if (seq, &when) >= (v.sequence, &v.stamp) {
                if !off {
                    let mut events = vec![a.event.clone()];
                    // (sent again unchanged, the times moved since stay moved)
                    if seq == v.sequence {
                        events.extend(
                            read::calendars(&v.ics)
                                .iter()
                                .flat_map(|c| &c.components)
                                .filter(|c| c.is_recurrence_override())
                                .cloned(),
                        );
                    }
                    v.ics = written(a.all, &events);
                }
                v.off = off;
                v.sequence = seq;
                v.stamp = when;
                v.letter = letter;
                if sure && v.state == "found" {
                    v.state = "kept".into();
                }
            }
        }
    }
    n
}

/// An event, marked as called off when it is.
fn of_state(c: &ICalendarComponent, off: bool) -> ICalendarComponent {
    let mut c = c.clone();
    if off {
        c.entries.retain(|e| e.name != ICalendarProperty::Status);
        c.add_property(
            ICalendarProperty::Status,
            ICalendarValue::Text("CANCELLED".into()),
        );
    }
    c
}

/// An attachment: its type, its name and what's in it.
pub type Part = (String, String, Vec<u8>);

/// For a query of `mail_inbox` (named `i`): not the letters in spam or the bin, nor drafts and what the owner sent
/// (Email has whole mailboxes, ADR-196).
///
/// # Errors
/// When the catalogue can't be read.
pub fn received(st: &Store) -> fusion_config::Result<&'static str> {
    let there = db::one(
        st,
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'mail_places'",
        &[],
    )?;
    Ok(if there.is_some() {
        "NOT EXISTS (SELECT 1 FROM mail_places p JOIN mail_folders f ON f.account = p.account AND f.name = p.folder \
         WHERE p.inbox_id = i.id AND f.role IN ('junk', 'trash', 'drafts', 'sent'))"
    } else {
        "1"
    })
}

/// What a look at the letters found.
#[derive(Debug, Default)]
pub struct Looked {
    /// How many invitations changed.
    pub found: usize,
    /// There are more letters to read.
    pub more: bool,
    /// Guests of the owner's who answered: what they said, and the event with it in.
    pub answers: Vec<(Answered, read::Time)>,
}

/// Reads the letters that came since the last look, a few hundred at a time. `parts`: what's attached to a letter, from
/// its file's bytes; `me`: the owner's own addresses.
pub fn look(
    st: &Store,
    home: &Path,
    parts: &dyn Fn(&[u8]) -> Vec<Part>,
    me: &[String],
) -> Result<Looked, String> {
    let _held = store::held();
    let p = store::folder(home).join(FILE);
    let words = |e: fusion_config::PyError| e.message;
    let there = db::one(
        st,
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'mail_inbox'",
        &[],
    )
    .map_err(words)?
    .is_some();
    if !there {
        return Ok(Looked::default());
    }
    let mut found: Found = store::load(&p)?;
    let last =
        i(&db::scalar(st, "SELECT COALESCE(MAX(id), 0) FROM mail_inbox", &[]).map_err(words)?)
            .unwrap_or(0);
    if last <= found.after {
        return Ok(Looked::default());
    }
    let rows = db::all(
        st,
        &format!(
            "SELECT i.id, i.path, i.relevant, COALESCE(NULLIF(i.from_name, ''), i.from_address, '') AS sender, \
             COALESCE(i.from_address, '') AS address \
             FROM mail_inbox i WHERE i.id > ? AND (i.attachments LIKE '%calendar%' OR i.attachments LIKE '%.ics%') \
             AND {} ORDER BY i.id LIMIT ?",
            received(st).map_err(words)?
        ),
        &[Py::Int(found.after.into()), Py::Int(AT_ONCE.into())],
    )
    .map_err(words)?;
    let more = rows.len() as i64 == AT_ONCE;
    let mut n = 0;
    let mut said: Vec<(Answered, read::Time)> = Vec::new();
    for r in &rows {
        let id = i(at(r, "id")).unwrap_or(0);
        found.after = found.after.max(id);
        // (a letter whose file is gone has nothing to say)
        let raw = fusion_crypt::door::read(at(r, "path").to_str()).unwrap_or_default();
        for (mime, name, data) in parts(&raw) {
            if (mime.contains("calendar") || name.to_lowercase().ends_with(".ics"))
                && data.len() <= read::MOST_BYTES / 8
            {
                let text = String::from_utf8_lossy(&data);
                for a in guests::answers(&text, &at(r, "address").to_str(), zone::here()) {
                    // (one that can't be put with its event doesn't keep the other letters from being read)
                    match items::answered(home, &a, me, zone::here()) {
                        Ok(Some(t)) => said.push((a, t)),
                        Ok(None) => {}
                        Err(e) => {
                            fusion_reads::logs::warning(&format!("calendars: an answer: {e}"))
                        }
                    }
                }
                n += take(
                    &mut found.invites,
                    &text,
                    i(at(r, "relevant")) == Some(1),
                    id,
                    (&at(r, "sender").to_str(), &at(r, "address").to_str()),
                );
            }
        }
    }
    if !more {
        found.after = last;
    }
    if found.invites.len() > MOST {
        let over = found.invites.len() - MOST;
        found.invites.drain(..over);
    }
    store::save(home, FILE, &found)?;
    Ok(Looked {
        found: n,
        more,
        answers: said,
    })
}

/// The invitations that wait for the owner: still to come, from someone Fusion doesn't know.
pub fn waiting(home: &Path, z: Tz) -> Result<Vec<Value>, String> {
    let found: Found = {
        let _held = store::held();
        store::load(&store::folder(home).join(FILE))?
    };
    let now = zone::now();
    let mut out: Vec<(i64, Value)> = found
        .invites
        .iter()
        .filter(|v| v.state == "found" && !v.off)
        .filter_map(|v| {
            let b = read::read(&v.ics, z)?;
            let t = b.times.iter().find(|t| t.end >= now)?.clone();
            let e = store::Event {
                calendar: store::EMAIL.into(),
                name: String::new(),
                colour: String::new(),
                time: t,
                writes: false,
                waits: false,
                error: String::new(),
                said: None,
                mine: false,
            };
            Some((
                e.time.start,
                json!({"id": v.id, "from": v.from, "letter": v.letter, "event": e.json(z)}),
            ))
        })
        .collect();
    out.sort_by_key(|x| x.0);
    out.truncate(50);
    Ok(out.into_iter().map(|x| x.1).collect())
}

/// The owner's word on one: on the calendar, or not.
pub fn say(home: &Path, id: &str, keep: bool) -> Result<(), String> {
    let _held = store::held();
    let mut found: Found = store::load(&store::folder(home).join(FILE))?;
    let v = found
        .invites
        .iter_mut()
        .find(|v| v.id == id)
        .ok_or("That invitation isn't in Fusion any more.")?;
    v.state = if keep { "kept" } else { "no" }.into();
    store::save(home, FILE, &found)
}

/// The owner's answer to an invitation that came by email, and the letter that says it to whoever asked. `id`:
/// [`store::short`] of its name; `at`: only one of its times.
pub fn answer(
    home: &Path,
    id: &str,
    at: Option<i64>,
    said: &str,
    me: &[String],
    z: Tz,
) -> Result<Letter, String> {
    let _held = store::held();
    let mut found: Found = store::load(&store::folder(home).join(FILE))?;
    let v = found
        .invites
        .iter_mut()
        .find(|v| v.id == id && !v.off)
        .ok_or("That invitation isn't in Fusion any more.")?;
    let op = Op::Answer {
        at,
        said: said.into(),
        me: me.to_vec(),
    };
    v.ics = change::apply(&v.ics, &op, z)?;
    let letter = guests::reply(&v.ics, at, me, z)
        .ok_or("The invitation doesn't say who asks, so there's nobody to answer.")?;
    store::save(home, FILE, &found)?;
    Ok(letter)
}
