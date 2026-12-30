//! Calendars kept in step with iCloud, Google, Fastmail or any other server that speaks CalDAV (ADR-202): what was
//! changed here is sent, then what changed there is read. Nothing newer is ever written over: a change goes to the
//! version it was made on, and when that isn't the newest, it's made again on the newest.

use std::path::Path;
use std::sync::{Mutex, PoisonError};

use fusion_dav::accounts::{self, Account};
use fusion_dav::{Client, Collection, Error, Put, Service};

use crate::change;
use crate::items::{self, Item, Items};
use crate::store::{self, COLOURS, Calendar};
use crate::zone::{self, Tz};

/// What a look at an account did.
#[derive(Debug, Default, PartialEq)]
pub struct Report {
    /// How many events are different here now.
    pub read: usize,
    pub sent: usize,
    /// What the owner has to know, in words.
    pub told: Vec<String>,
}

const S: Service = Service::Calendars;

/// The nearest of the colours calendars are shown in.
pub(crate) fn colour(hex: &str) -> Option<&'static str> {
    // (each as it is on a light page, in COLOURS' order)
    const AS: [(i32, i32, i32); 8] = [
        (0x3b, 0x82, 0xf6),
        (0x34, 0xb2, 0x4a),
        (0xf5, 0x8b, 0x1f),
        (0x8b, 0x5c, 0xf6),
        (0xe5, 0x39, 0x35),
        (0x14, 0xa3, 0x9a),
        (0xec, 0x48, 0x99),
        (0x80, 0x80, 0x80),
    ];
    let n = i32::from_str_radix(hex.strip_prefix('#')?.get(..6)?, 16).ok()?;
    let (r, g, b) = (n >> 16, (n >> 8) & 255, n & 255);
    let far =
        |c: &(i32, i32, i32)| 2 * (c.0 - r).pow(2) + 4 * (c.1 - g).pow(2) + 3 * (c.2 - b).pow(2);
    let k = (0..AS.len()).min_by_key(|k| far(&AS[*k]))?;
    Some(COLOURS[k])
}

/// Brings the list of an account's calendars up to date.
pub fn calendars(home: &Path, a: &Account, there: &[Collection]) -> Result<Vec<Calendar>, String> {
    let z = zone::here();
    let id = |c: &Collection| store::short(&format!("{}\n{}", a.id, c.url));
    let ours: Vec<&Collection> = there
        .iter()
        .filter(|c| c.takes.is_empty() || c.takes.iter().any(|t| t == "VEVENT"))
        .collect();
    let now = fusion_catalogue::clock::time();
    let (all, gone) = store::change(home, |all| {
        for c in &ours {
            let id = id(c);
            if let Some(x) = all.iter_mut().find(|x| x.id == id) {
                x.read_only = !c.writable;
                continue;
            }
            all.push(Calendar {
                id,
                name: c.name.chars().take(80).collect(),
                colour: colour(&c.colour).map_or_else(|| store::colour(all), str::to_string),
                kind: "caldav".into(),
                url: c.url.clone(),
                on: true,
                every: 1,
                added: now,
                account: a.id.clone(),
                read_only: !c.writable,
                ..Calendar::default()
            });
        }
        // (deleted there; one with something still to be sent stays until it's clear what became of it)
        let gone: Vec<String> = all
            .iter()
            .filter(|x| x.account == a.id && !ours.iter().any(|c| id(c) == x.id))
            .map(|x| x.id.clone())
            .collect();
        all.retain(|x| !gone.contains(&x.id));
        let left: Vec<Calendar> = all.iter().filter(|x| x.account == a.id).cloned().collect();
        Ok((left, gone))
    })?;
    for g in gone {
        store::clean(home, &g);
    }
    // the first account's first calendar is where new events go, unless the owner chose
    let _held = store::held();
    if store::first_said(home)?.is_empty()
        && let Some(c) = all.iter().find(|c| !c.read_only)
        && items::load(home, store::MINE, z)?.items.is_empty()
    {
        store::set_first(home, &c.id)?;
    }
    Ok(all)
}

/// Whether a calendar's service writes to the guests of its events by itself: Fusion's own email doesn't then.
pub fn tells(home: &Path, c: &Calendar) -> bool {
    c.kind == "caldav" && accounts::get(home, &c.account).is_some_and(|a| a.tells_guests())
}

/// One account at a time.
static ONE: Mutex<()> = Mutex::new(());

/// Keeps every calendar of an account in step.
pub fn run(home: &Path, id: &str) -> Result<Report, Error> {
    let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    let a = accounts::get(home, id).ok_or(Error::Missing)?;
    if !a.uses(S) {
        return Ok(Report::default());
    }
    let done = go(home, &a);
    let said = match &done {
        Ok(_) => String::new(),
        Err(e) => e.to_string(),
    };
    if said != a.error {
        accounts::note(home, id, &said);
    }
    done
}

fn go(home: &Path, a: &Account) -> Result<Report, Error> {
    let z = zone::here();
    let c = accounts::client(home, a, S)?;
    if a.kind == "other" && a.tells.is_none() {
        accounts::tells(home, &a.id, c.schedules(a.home(S))?);
    }
    let there = c.collections(S, a.home(S))?;
    let cals = calendars(home, a, &there).map_err(Error::Other)?;
    let mut out = Report::default();
    // (deleted first: an event moved to another calendar can't be in both, for some)
    for gone in [true, false] {
        for cal in cals.iter().filter(|c| !c.read_only) {
            send(home, &c, a, cal, gone, z, &mut out)?;
        }
    }
    for cal in &cals {
        let mark = there.iter().find(|t| t.url == cal.url);
        read(
            home,
            &c,
            a,
            cal,
            mark.and_then(|m| m.ctag.clone()),
            z,
            &mut out,
        )?;
    }
    let now = fusion_catalogue::clock::time();
    store::change(home, |all| {
        for x in all.iter_mut().filter(|x| x.account == a.id) {
            x.checked = Some(now);
        }
        Ok(())
    })
    .map_err(Error::Other)?;
    Ok(out)
}

/// Changes a calendar's file, under its lock.
fn with<T>(home: &Path, id: &str, z: Tz, f: impl FnOnce(&mut Items) -> T) -> Result<T, Error> {
    let _held = store::held();
    let mut all = items::load(home, id, z).map_err(Error::Other)?;
    let was = all.clone();
    let out = f(&mut all);
    if all != was {
        items::save(home, id, &all).map_err(Error::Other)?;
    }
    Ok(out)
}

fn title(i: &Item, z: Tz) -> String {
    change::fields(&i.ics, None, z).map_or_else(|| "An event".into(), |o| format!("“{}”", o.title))
}

/// A file's name for an event: its own name, when that's one.
fn named(uid: &str) -> String {
    let plain = uid.len() <= 120
        && uid
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '@'));
    let n = if plain {
        uid.to_string()
    } else {
        store::short(uid)
    };
    format!("{}{}", n.trim_start_matches('.'), S.ends())
}

/// Sends what changed here.
fn send(
    home: &Path,
    c: &Client,
    a: &Account,
    cal: &Calendar,
    gone: bool,
    z: Tz,
    out: &mut Report,
) -> Result<(), Error> {
    let waiting: Vec<String> = with(home, &cal.id, z, |all| {
        // (made and deleted again before it was ever sent)
        all.items.retain(|i| !(i.gone && i.href.is_empty()));
        let all = all.items.iter().filter(|i| i.waits() && i.gone == gone);
        all.map(|i| i.uid.clone()).collect()
    })?;
    for uid in waiting {
        match one(home, c, a, cal, &uid, z, out) {
            Ok(()) => out.sent += 1,
            Err(e @ (Error::SignIn(_) | Error::Offline(_))) => return Err(e),
            Err(e) => {
                // (kept as it is here, tried again next time, and said on the event)
                with(home, &cal.id, z, |all| {
                    for i in all.items.iter_mut().filter(|i| i.uid == uid) {
                        i.error = e.to_string();
                    }
                })?;
            }
        }
    }
    Ok(())
}

fn one(
    home: &Path,
    c: &Client,
    a: &Account,
    cal: &Calendar,
    uid: &str,
    z: Tz,
    out: &mut Report,
) -> Result<(), Error> {
    for _ in 0..5 {
        let Some(i) = with(home, &cal.id, z, |all| {
            all.items.iter().find(|i| i.uid == uid).cloned()
        })?
        else {
            return Ok(());
        };
        if i.gone {
            match c.delete(&i.href, &i.etag) {
                Ok(()) => {
                    return with(home, &cal.id, z, |all| {
                        // (put back while it was being deleted: it's a new one there)
                        for x in all.items.iter_mut().filter(|x| x.uid == uid && !x.gone) {
                            (x.href, x.etag, x.base) = (String::new(), String::new(), None);
                            x.ops.clear();
                        }
                        all.items.retain(|x| x.uid != uid || !x.gone);
                    });
                }
                // changed there since: it's still the one the owner deleted
                Err(Error::Changed) => {
                    let now = match c.one(&i.href) {
                        Err(Error::Missing) => continue,
                        x => x?,
                    };
                    with(home, &cal.id, z, |all| {
                        for x in all.items.iter_mut().filter(|x| x.uid == uid) {
                            x.etag.clone_from(&now.etag);
                        }
                    })?;
                    continue;
                }
                Err(e) => return Err(e),
            }
        }
        if !i.waits() {
            return Ok(());
        }
        let last = i.ops.last().map_or(0, |t| t.n);
        let (path, how) = if i.href.is_empty() {
            (c.path(&cal.url, &named(uid))?, Put::New)
        } else {
            (i.href.clone(), Put::Over(&i.etag))
        };
        let etag = match c.put(S, &path, &i.ics, how) {
            Ok(e) => e,
            Err(Error::Changed) => {
                match c.one(&path) {
                    Ok(now) => {
                        with(home, &cal.id, z, |all| {
                            for x in all.items.iter_mut().filter(|x| x.uid == uid) {
                                // (never sent, and there: a time before, its answer was lost on the way)
                                if x.href.is_empty() && x.ops.is_empty() {
                                    x.ics.clone_from(&now.text);
                                } else {
                                    x.rebase(&now.text);
                                }
                                x.href.clone_from(&path);
                                x.etag.clone_from(&now.etag);
                            }
                        })?;
                    }
                    Err(Error::Missing) if !i.href.is_empty() => {
                        return lost(home, a, cal, &i, z, out);
                    }
                    Err(e) => return Err(e),
                }
                continue;
            }
            Err(Error::Missing) if !i.href.is_empty() => return lost(home, a, cal, &i, z, out),
            Err(e) => return Err(e),
        };
        // (without a mark the server changed it as it took it: read as it is there now)
        let (etag, text) = match etag {
            Some(e) => (e, i.ics.clone()),
            None => {
                let now = c.one(&path)?;
                (now.etag, now.text)
            }
        };
        return with(home, &cal.id, z, |all| {
            for x in all.items.iter_mut().filter(|x| x.uid == uid) {
                x.href.clone_from(&path);
                x.etag.clone_from(&etag);
                x.error = String::new();
                x.ops.retain(|t| t.n > last);
                x.rebase(&text);
            }
        });
    }
    Err(Error::Other(
        "It keeps being changed there. Fusion will try again.".into(),
    ))
}

/// Deleted there while it was changed here: it's gone, and the owner is told.
fn lost(
    home: &Path,
    a: &Account,
    cal: &Calendar,
    i: &Item,
    z: Tz,
    out: &mut Report,
) -> Result<(), Error> {
    let place = a.json()["name"].as_str().unwrap_or_default().to_string();
    out.told.push(format!(
        "{} was deleted in {place} while you changed it here, so your change isn't kept.",
        title(i, z)
    ));
    with(home, &cal.id, z, |all| all.items.retain(|x| x.uid != i.uid))
}

/// A path without the ways of writing it that mean the same.
fn plain(href: &str) -> String {
    let b = href.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut k = 0;
    while k < b.len() {
        let hex = |i: usize| b.get(i).and_then(|c| char::from(*c).to_digit(16));
        match (b[k], hex(k + 1), hex(k + 2)) {
            (b'%', Some(x), Some(y)) => {
                out.push((x * 16 + y) as u8);
                k += 3;
            }
            (c, ..) => {
                out.push(c);
                k += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Reads what changed there.
fn read(
    home: &Path,
    c: &Client,
    a: &Account,
    cal: &Calendar,
    ctag: Option<String>,
    z: Tz,
    out: &mut Report,
) -> Result<(), Error> {
    let was = with(home, &cal.id, z, |all| all.clone())?;
    if ctag.is_some() && ctag == was.ctag {
        return Ok(());
    }
    let got = c.changes(&cal.url, was.token.as_deref())?;
    let known: std::collections::HashMap<String, &Item> =
        was.items.iter().map(|i| (plain(&i.href), i)).collect();
    let new: Vec<String> = got
        .changed
        .iter()
        .filter(|(p, e)| {
            known
                .get(&plain(p))
                .is_none_or(|i| i.etag != *e || e.is_empty())
        })
        .map(|(p, _)| p.clone())
        .collect();
    let texts = c.get(S, &cal.url, &new)?;
    let there: std::collections::HashSet<String> =
        got.changed.iter().map(|(p, _)| plain(p)).collect();
    let gone: std::collections::HashSet<String> = got.gone.iter().map(|p| plain(p)).collect();
    let mut lost = Vec::new();
    let n = with(home, &cal.id, z, |all| {
        let mut n = 0;
        for t in &texts {
            // (a to-do or a page of someone's journal, in the same calendar)
            let Some(uid) = change::uid(&t.text) else {
                continue;
            };
            let at = plain(&t.href);
            let k = all
                .items
                .iter()
                .position(|i| plain(&i.href) == at)
                .or_else(|| {
                    all.items
                        .iter()
                        .position(|i| i.uid == uid && i.href.is_empty())
                });
            match k {
                Some(k) => {
                    let i = &mut all.items[k];
                    n += usize::from(i.etag != t.etag);
                    i.uid = uid;
                    i.href.clone_from(&t.href);
                    i.etag.clone_from(&t.etag);
                    i.rebase(&t.text);
                }
                None => {
                    n += 1;
                    all.items.push(Item {
                        uid,
                        ics: t.text.clone(),
                        href: t.href.clone(),
                        etag: t.etag.clone(),
                        ..Item::default()
                    });
                }
            }
        }
        all.items.retain(|i| {
            let at = plain(&i.href);
            let off =
                !i.href.is_empty() && (gone.contains(&at) || got.whole && !there.contains(&at));
            n += usize::from(off);
            if off && !i.ops.is_empty() && !i.gone {
                lost.push(i.clone());
            }
            !off
        });
        all.token.clone_from(&got.token);
        all.ctag.clone_from(&ctag);
        n
    })?;
    for i in lost {
        self::lost(home, a, cal, &i, z, out)?;
    }
    out.read += n;
    Ok(())
}

/// Forgets an account's calendars; at the service everything stays. How many changes it never heard of go with them.
pub fn forget(home: &Path, id: &str) -> Result<usize, String> {
    let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    let z = zone::here();
    let gone: Vec<String> = store::change(home, |all| {
        let gone = all.iter().filter(|c| c.account == id);
        let gone = gone.map(|c| c.id.clone()).collect();
        all.retain(|c| c.account != id);
        Ok(gone)
    })?;
    let mut n = 0;
    for g in gone {
        n += items::load(home, &g, z)
            .unwrap_or_default()
            .items
            .iter()
            .filter(|i| i.waits())
            .count();
        store::clean(home, &g);
    }
    accounts::forget(home, id, S)?;
    Ok(n)
}

/// Whether any of an account's calendars has something its service hasn't heard of.
pub fn waits(home: &Path, id: &str) -> bool {
    let z = zone::here();
    let cals = store::list(home).unwrap_or_default();
    let _held = store::held();
    cals.iter().filter(|c| c.account == id).any(|c| {
        items::load(home, &c.id, z)
            .unwrap_or_default()
            .items
            .iter()
            .any(Item::waits)
    })
}
