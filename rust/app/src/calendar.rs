//! Calendars (`/api/calendar…`, ADR-201, ADR-202): the owner's own events, calendars kept in step with iCloud, Google or
//! any CalDAV server, calendars read from their address or a file, invitations found in email, and people's days and
//! to-dos beside them, all on one page.
//!
//! What reads, keeps and changes them is the crate fusion-calendar; here are the routes, the fetching, the looks at
//! every account, address and new email by itself, and the reminders. A calendar's address is a secret (whoever has it
//! can read the calendar), so no route, message or log says more of it than its host.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use axum::Router;
use axum::extract::{DefaultBodyLimit, Path as UrlPath, Query, State};
use axum::http::{HeaderMap, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch, post};
use fusion_ask::settings::WebSettings;
use fusion_calendar::guests::{Kind, Letter};
use fusion_calendar::items::{self, Done, Scope, Was};
use fusion_calendar::store::{self, Calendar};
use fusion_calendar::{index, invites, read, remind, sync, words, zone};
use fusion_dav::accounts::{self, Account};
use fusion_dav::{Error, Found, Service};
use fusion_mail::compose;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::added;
use crate::ask::{AskState, ok};
use crate::guard::fail;
use crate::original::Original;

pub const ROUTES: [&str; 14] = [
    "GET /api/calendar",
    "GET /api/calendar/events.ics",
    "POST /api/calendar/calendars",
    "POST /api/calendar/calendars/check",
    "PATCH /api/calendar/calendars/{id}",
    "DELETE /api/calendar/calendars/{id}",
    "POST /api/calendar/events",
    "GET /api/calendar/events/{id}",
    "PUT /api/calendar/events/{id}",
    "DELETE /api/calendar/events/{id}",
    "POST /api/calendar/events/{id}/answer",
    "POST /api/calendar/undo",
    "GET /api/calendar/search",
    "POST /api/calendar/invitations/{id}",
];

/// Days asked for at once, at most.
const MOST_DAYS: i64 = 400;

fn home() -> PathBuf {
    fusion_reads::api::home(&added::api())
}

/// The owner's own email addresses, from their email and from the accounts their calendars are in.
pub(crate) fn mine(home: &Path) -> Vec<String> {
    let mut all: Vec<String> = fusion_mail::settings::load(home)
        .accounts
        .iter()
        .map(|a| a.user.trim().to_lowercase())
        .chain(
            accounts::list(home)
                .into_iter()
                .flat_map(|a| a.me)
                .map(|m| m.to_lowercase()),
        )
        .filter(|u| u.contains('@'))
        .collect();
    all.sort();
    all.dedup();
    all
}

/// Work with the disk or the catalogue, off the server's own threads.
pub(crate) async fn aside(f: impl FnOnce() -> Result<Value, String> + Send + 'static) -> Response {
    match tokio::task::spawn_blocking(f).await {
        Ok(Ok(v)) => ok(v),
        Ok(Err(e)) => fail(StatusCode::BAD_REQUEST, &e),
        Err(e) => fail(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

/// What an address calls its file, for a calendar that has no name of its own: `england-and-wales.ics` is "England and
/// Wales". Only plain words: an address may be a secret, and part of it can be a key.
fn file_name(url: &str) -> Option<String> {
    let u = url::Url::parse(url).ok()?;
    let stem = u.path_segments()?.next_back()?.strip_suffix(".ics")?;
    let words = stem.replace(['-', '_'], " ");
    let plain = words.len() <= 40
        && words
            .split(' ')
            .all(|w| (1..=14).contains(&w.len()) && w.chars().all(|c| c.is_ascii_lowercase()));
    if !plain || ["basic", "calendar", "ical", "ics", "public", "feed"].contains(&words.as_str()) {
        return None;
    }
    let named = |(i, w): (usize, &str)| {
        if i > 0 && ["and", "of", "the", "for", "in"].contains(&w) {
            w.to_string()
        } else {
            w[..1].to_ascii_uppercase() + &w[1..]
        }
    };
    let all: Vec<String> = words.split(' ').enumerate().map(named).collect();
    Some(all.join(" "))
}

fn host(url: &str) -> String {
    url::Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(str::to_string))
        .unwrap_or_default()
}

/// A calendar as pages see it: where it's from, never its address.
fn shown(c: &Calendar) -> Value {
    json!({"id": c.id, "name": c.name, "colour": c.colour, "kind": c.kind, "host": host(&c.url), "on": c.on,
           "every": c.every, "checked": c.checked, "error": c.error, "account": c.account, "writes": c.writes(),
           "remind": c.reminds()})
}

/// `webcal://` and a bare address as one that can be fetched.
fn address(typed: &str) -> String {
    let t = typed.trim();
    match t.split_once("://") {
        Some((s, rest))
            if s.eq_ignore_ascii_case("webcal") || s.eq_ignore_ascii_case("webcals") =>
        {
            format!("https://{rest}")
        }
        Some(_) => t.to_string(),
        None => format!("https://{t}"),
    }
}

fn takes(kind: &str) -> bool {
    kind.is_empty() || kind.starts_with("text/") || kind.starts_with("application/")
}

/// A calendar's text, from its address. What goes wrong is said without the address.
async fn fetched(settings: &WebSettings, url: &str) -> Result<String, String> {
    let got = raw(settings, url).await.map_err(|e| {
        let e = e.replace(url, "the calendar");
        let host = host(url);
        // (an address asked again after a redirect, or written another way: only its host is said)
        e.split_whitespace()
            .map(|w| if w.contains("://") { host.as_str() } else { w })
            .collect::<Vec<_>>()
            .join(" ")
    })?;
    if read::read(&got, zone::here()).is_none() {
        let page = got.trim_start().starts_with('<');
        return Err(if page {
            "That address opens a web page, not a calendar. Copy the calendar's iCal address instead: it often ends in .ics.".into()
        } else {
            "There's no calendar at that address.".into()
        });
    }
    Ok(got)
}

async fn raw(settings: &WebSettings, url: &str) -> Result<String, String> {
    let got = fusion_ask::web::fetch(
        settings,
        url,
        read::MOST_BYTES,
        takes,
        &CancellationToken::new(),
    )
    .await?;
    if got.cut {
        return Err(format!(
            "The calendar is larger than {} MB.",
            read::MOST_BYTES >> 20
        ));
    }
    Ok(String::from_utf8_lossy(&got.body).into_owned())
}

/// One look at a time.
static LOOKING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Reads calendars at an address again: one, or all; only those whose hours are up when `due`. How many were read.
async fn look(settings: &WebSettings, id: Option<&str>, due: bool) -> Result<usize, String> {
    let _one = LOOKING.lock().await;
    let home = home();
    let now = fusion_catalogue::clock::time();
    let mut n = 0;
    for c in store::list(&home)? {
        let wait = f64::from(c.every.max(1)) * 3600.0;
        if c.kind != "address"
            || id.is_some_and(|i| i != c.id)
            || (due && (!c.on || c.checked.is_some_and(|t| now - t < wait)))
        {
            continue;
        }
        let got = fetched(settings, &c.url).await;
        // (removed while it was read: nothing is kept of it)
        let kept = store::list(&home)?.iter().any(|x| x.id == c.id);
        let done = match got {
            Ok(raw) if kept => store::keep(&home, &c.id, &raw).map(|_| ()),
            Ok(_) => Ok(()),
            Err(e) => Err(e),
        };
        n += usize::from(done.is_ok());
        store::change(&home, |all| {
            if let Some(x) = all.iter_mut().find(|x| x.id == c.id) {
                x.checked = Some(now);
                x.error = done.err();
            }
            Ok(())
        })?;
    }
    Ok(n)
}

// ------------------------------------------------------------------------------------------------ kept in step

/// Rung when an account has something to hear, or the owner looks.
static KICK: tokio::sync::Notify = tokio::sync::Notify::const_new();
static KICKED: AtomicBool = AtomicBool::new(false);
static BUSY: AtomicBool = AtomicBool::new(false);
/// When the accounts were last looked at.
static LAST: AtomicI64 = AtomicI64::new(0);

/// Every account's calendars brought in step, one after another. What the owner has to know goes in the bell.
fn step() -> Result<(), String> {
    let home = home();
    LAST.store(zone::now(), Ordering::Relaxed);
    let mut n = 0;
    for a in accounts::list(&home) {
        if !a.uses(Service::Calendars) {
            continue;
        }
        match sync::run(&home, &a.id) {
            Ok(r) => {
                n += r.read + r.sent;
                for t in r.told {
                    let data = json!({"title": "A calendar changed in two places", "body": t, "link": "/calendar",
                                      "key": format!("calendar:{}", store::short(&t))});
                    fusion_reads::notify::post(&home, "event", &data.to_string());
                }
            }
            // (being offline is no news)
            Err(Error::Offline(_)) => {}
            Err(e) => fusion_reads::logs::warning(&format!("calendars: {}: {e}", a.kind)),
        }
    }
    if n > 0 {
        indexed()?;
    }
    Ok(())
}

/// Brings what search and links know of events up to date.
fn indexed() -> Result<(), String> {
    let api = added::api();
    let st = api.store().map_err(|e| e.message)?;
    index::refresh(&home(), &st).map(|_| ())
}

/// What an account that was just signed in to has, for [`crate::dav`].
pub(crate) fn arrived(a: &Account, found: &Found) -> Result<Value, String> {
    let made = sync::calendars(&home(), a, &found.collections)?;
    KICK.notify_one();
    Ok(json!({"calendars": made.iter().map(shown).collect::<Vec<_>>()}))
}

pub(crate) fn left(id: &str) -> Result<Value, String> {
    let n = sync::forget(&home(), id)?;
    indexed()?;
    Ok(json!({"ok": true, "lost": n}))
}

// ------------------------------------------------------------------------------------------------ reminders

/// Says what's about to start, a few times a minute.
fn reminders() {
    // (started again a moment ago: what came meanwhile is still said)
    let mut since = zone::now() - 120;
    loop {
        std::thread::sleep(Duration::from_secs(20));
        let now = zone::now();
        let home = home();
        match remind::due(&home, zone::here(), since, now, &mine(&home)) {
            Ok(all) => {
                since = now;
                for v in all {
                    fusion_reads::notify::post(&home, "event", &v.to_string());
                }
            }
            Err(e) => {
                fusion_reads::logs::warning(&format!("calendars: reminders: {e}"));
                std::thread::sleep(Duration::from_secs(600));
            }
        }
    }
}

// ------------------------------------------------------------------------------------------------ guests

/// What guests see of an event: a change of anything else (a reminder) is no news to them.
const SEEN: [&str; 12] = [
    "title", "start", "end", "place", "link", "notes", "repeats", "rule", "until", "count",
    "guests", "calendar",
];

/// Said when guests would hear of something and whoever asks didn't say they know.
fn told(body: &Value, what: &str) -> Result<(), String> {
    if body["tell"].as_bool() == Some(true) {
        return Ok(());
    }
    Err(format!(
        "{what} Its guests are told, by email. Send tell: true to go ahead."
    ))
}

/// The email account letters to guests go from: the one with this address, else the usual one.
fn sender(home: &Path, from: Option<&str>) -> Result<fusion_mail::settings::Account, String> {
    let all = fusion_mail::settings::load(home).accounts;
    let same = |a: &&fusion_mail::settings::Account| {
        a.enabled
            && from.is_some_and(|f| a.user.trim().eq_ignore_ascii_case(f))
            && fusion_mail::settings::has_secret(home, &a.id)
    };
    if let Some(a) = all.iter().find(same) {
        return Ok(a.clone());
    }
    fusion_mail::send::account(home, None).map_err(|_| {
        "Add an email account first (Email › Accounts): guests are asked by email, from your address.".into()
    })
}

/// Who asks the guests of an event in this calendar: the owner, by the address its service knows them by, or by the one
/// their email goes from.
fn asker(home: &Path, c: &Calendar) -> Result<String, String> {
    if sync::tells(home, c)
        && let Some(a) = accounts::get(home, &c.account)
    {
        let user = a.user.to_lowercase();
        let me = Some(user)
            .filter(|u| u.contains('@'))
            .or_else(|| a.me.iter().find(|m| m.contains('@')).cloned());
        return me.ok_or_else(|| {
            format!(
                "{} doesn't say which email address is yours, so it can't ask guests.",
                c.name
            )
        });
    }
    let a = sender(home, None)?;
    let who = fusion_mail::send::address(&a)?;
    Ok(fusion_calendar::guests::said(
        &a.from_name,
        who.email.as_ref(),
    ))
}

/// Sends what guests have to hear, each letter waiting a few seconds first: the ids of the letters.
fn letters_to(home: &Path, was: &[Was]) -> Result<Vec<i64>, String> {
    let all = items::told(home, was, &mine(home), zone::here())?;
    if all.is_empty() {
        return Ok(Vec::new());
    }
    let st = added::api().store().map_err(|e| e.message)?;
    all.iter().map(|l| post_letter(&st, home, l)).collect()
}

fn post_letter(st: &fusion_catalogue::Store, home: &Path, l: &Letter) -> Result<i64, String> {
    let a = sender(home, Some(&l.from))?;
    let title = if l.title.is_empty() {
        "An event"
    } else {
        &l.title
    };
    let me = if a.from_name.trim().is_empty() {
        a.user.trim()
    } else {
        a.from_name.trim()
    };
    let day = l.when.split(" (").next().unwrap_or_default();
    let answer = l.ics.split("PARTSTAT=").nth(1).unwrap_or_default();
    let (subject, first) = match l.kind {
        Kind::Invited => (
            format!("Invitation: {title}, {day}"),
            format!("{me} invites you to {title}."),
        ),
        Kind::Changed => (
            format!("Changed: {title}, {day}"),
            format!("{title} has changed. This is how it is now."),
        ),
        Kind::Off => (
            format!("Cancelled: {title}, {day}"),
            format!("{title} is off, or you aren't asked to it any more."),
        ),
        Kind::Answer => {
            let (s, t) = if answer.starts_with("ACCEPTED") {
                ("Yes", "is coming to")
            } else if answer.starts_with("DECLINED") {
                ("No", "isn't coming to")
            } else {
                ("Maybe", "may come to")
            };
            (format!("{s}: {title}, {day}"), format!("{me} {t} {title}."))
        }
    };
    let e = fusion_mail::html::escaped;
    let mut html = format!("<p>{}</p><p>{}", e(&first), e(&l.when));
    if !l.place.is_empty() {
        html.push_str(&format!("<br>{}", e(&l.place)));
    }
    if !l.link.is_empty() {
        html.push_str(&format!("<br>{}", e(&l.link)));
    }
    html.push_str("</p>");
    if matches!(l.kind, Kind::Invited | Kind::Changed) {
        if !l.notes.trim().is_empty() {
            let lines: Vec<String> = l.notes.trim().lines().map(e).collect();
            html.push_str(&format!("<p>{}</p>", lines.join("<br>")));
        }
        html.push_str("<p>Answer yes, no or maybe in your email or calendar app.</p>");
    }
    let letter = compose::Event {
        to: &l.to,
        subject: &subject,
        html: &html,
        ics: &l.ics,
        method: l.method,
    };
    compose::event(st, home, &a, &letter).map_err(|e| e.message)
}

/// Letters that haven't gone yet, thrown away; whether every one of them was.
fn stopped(home: &Path, letters: &[i64]) -> Result<bool, String> {
    if letters.is_empty() {
        return Ok(false);
    }
    let st = added::api().store().map_err(|e| e.message)?;
    let mut all = true;
    for id in letters {
        all &= compose::unsend(&st, *id)
            .and_then(|_| compose::discard(&st, home, *id))
            .is_ok();
    }
    Ok(all)
}

// ------------------------------------------------------------------------------------------------ Undo

/// A change that can be taken back: what it was made on, and the letters it sent.
struct Back {
    word: String,
    was: Vec<Was>,
    letters: Vec<i64>,
}

/// The last changes, the newest last.
static UNDO: Mutex<VecDeque<Back>> = Mutex::new(VecDeque::new());

/// What a change answers: the event, how many letters go to its guests, and the word that takes it back.
fn changed(d: Done) -> Result<Value, String> {
    let sent = letters_to(&home(), &d.was);
    static N: AtomicI64 = AtomicI64::new(0);
    let word = store::short(&format!(
        "{} {} {}",
        d.uid,
        fusion_catalogue::clock::time(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    {
        let mut all = UNDO.lock().unwrap_or_else(PoisonError::into_inner);
        all.push_back(Back {
            word: word.clone(),
            was: d.was,
            letters: sent.clone().unwrap_or_default(),
        });
        while all.len() > 100 {
            all.pop_front();
        }
    }
    tell()?;
    // (the event is changed all the same; what didn't go is said)
    let problem = sent
        .as_ref()
        .err()
        .map(|e| format!("The event is saved, but its guests weren't told: {e}"));
    Ok(
        json!({"event": {"id": store::short(&d.uid), "ref": format!("event:{}", store::short(&d.uid)),
                "calendar": d.calendar}, "undo": word, "letters": sent.map_or(0, |s| s.len()), "problem": problem}),
    )
}

/// Something changed here: search knows it now, and its service in a moment.
fn tell() -> Result<(), String> {
    indexed()?;
    KICK.notify_one();
    Ok(())
}

/// Invitations in email that came since the last look; whether there were any, or answers.
fn letters() -> Result<bool, String> {
    let api = added::api();
    let st = api.store().map_err(|e| e.message)?;
    let home = fusion_reads::api::home(&api);
    let parts = |raw: &[u8]| -> Vec<invites::Part> {
        fusion_mail::parse::parse(raw).map_or_else(
            |_| Vec::new(),
            |m| {
                m.attachments
                    .into_iter()
                    .map(|a| (a.mime, a.name, a.data))
                    .collect()
            },
        )
    };
    let me = mine(&home);
    let mut any = false;
    loop {
        let got = invites::look(&st, &home, &parts, &me)?;
        any |= got.found > 0 || !got.answers.is_empty();
        for (a, t) in got.answers {
            let who = t
                .what
                .guests
                .iter()
                .find(|g| g.email.eq_ignore_ascii_case(&a.who));
            let who = who.map_or(a.who.as_str(), |g| g.name.as_str());
            let says = match a.said.as_str() {
                "accepted" => "is coming",
                "declined" => "isn't coming",
                _ => "may come",
            };
            let id = store::short(&t.what.uid);
            let data = json!({"title": format!("{who} {says}"), "body": t.what.title,
                              "link": format!("/calendar?day={}&event={id}", t.first),
                              "key": format!("answer:{id}:{}:{}", a.who, a.said)});
            fusion_reads::notify::post(&home, "event", &data.to_string());
            KICK.notify_one();
        }
        if !got.more {
            break;
        }
        if fusion_reads::rest::state().is_some() {
            break;
        }
    }
    Ok(any)
}

/// Reads the invitations and answers that came; what goes wrong is logged.
async fn invitations() {
    let more = || match letters() {
        Ok(true) => indexed(),
        Ok(false) => Ok(()),
        Err(e) => Err(e),
    };
    let done = tokio::task::spawn_blocking(more).await;
    if let Err(e) = done.map_err(|e| e.to_string()).and_then(|d| d) {
        fusion_reads::logs::warning(&format!("calendars: invitations: {e}"));
    }
}

/// Waits for mail to change here (new mail, or what was done to it).
async fn mailed(events: &mut Option<tokio::sync::broadcast::Receiver<String>>) {
    use tokio::sync::broadcast::error::RecvError;
    let Some(rx) = events else {
        return std::future::pending().await;
    };
    loop {
        match rx.recv().await {
            Ok(e) if e.contains("mail.changed") => return,
            Ok(_) => {}
            Err(RecvError::Lagged(_)) => return,
            Err(RecvError::Closed) => return std::future::pending().await,
        }
    }
}

pub fn router(state: AskState) -> Router<Original> {
    let s = state.clone();
    // (the router is also built without a runtime, to look at its routes)
    if let Ok(now) = tokio::runtime::Handle::try_current() {
        if let Err(e) = std::thread::Builder::new()
            .name("reminders".into())
            .spawn(reminders)
        {
            fusion_reads::logs::warning(&format!("calendars: nothing reminds of events: {e}"));
        }
        now.spawn(async {
            tokio::time::sleep(Duration::from_secs(10)).await;
            loop {
                if fusion_reads::rest::state().is_none() || KICKED.swap(false, Ordering::Relaxed) {
                    BUSY.store(true, Ordering::Relaxed);
                    let done = tokio::task::spawn_blocking(step).await;
                    BUSY.store(false, Ordering::Relaxed);
                    if let Err(e) = done.map_err(|e| e.to_string()).and_then(|d| d) {
                        fusion_reads::logs::warning(&format!("calendars: {e}"));
                    }
                }
                tokio::select! {
                    () = tokio::time::sleep(Duration::from_secs(600)) => {}
                    () = KICK.notified() => {
                        KICKED.store(true, Ordering::Relaxed);
                        // (a few changes one after another go together)
                        tokio::time::sleep(Duration::from_millis(700)).await;
                    }
                }
            }
        });
        now.spawn(async move {
            tokio::time::sleep(Duration::from_secs(30)).await;
            let mut mail = crate::units::fusion_reads::published();
            loop {
                if fusion_reads::rest::state().is_none() {
                    if let Err(e) = look(&s.ask.web_settings(), None, true).await {
                        fusion_reads::logs::warning(&format!("calendars: {e}"));
                    }
                    invitations().await;
                }
                // (an invitation or an answer shows as soon as its email is here)
                let next = tokio::time::Instant::now() + Duration::from_secs(180);
                while tokio::time::timeout_at(next, mailed(&mut mail))
                    .await
                    .is_ok()
                {
                    tokio::time::sleep(Duration::from_millis(500)).await;
                    if fusion_reads::rest::state().is_none() {
                        invitations().await;
                    }
                }
            }
        });
    }
    Router::new()
        .route("/api/calendar", get(all))
        .route("/api/calendar/events.ics", get(export))
        .route(
            "/api/calendar/calendars",
            post(add).layer(DefaultBodyLimit::max(2 * read::MOST_BYTES)),
        )
        .route("/api/calendar/calendars/check", post(check))
        .route("/api/calendar/calendars/{id}", patch(set).delete(remove))
        .route("/api/calendar/events", post(create))
        .route(
            "/api/calendar/events/{id}",
            get(event).put(edit).delete(drop_event),
        )
        .route("/api/calendar/events/{id}/answer", post(answer))
        .route("/api/calendar/undo", post(undo))
        .route("/api/calendar/search", get(search))
        .route("/api/calendar/found/{ref}", get(found))
        .route("/api/calendar/invitations/{id}", post(invitation))
        .with_state(state)
}

#[derive(serde::Deserialize)]
struct Span {
    from: Option<String>,
    to: Option<String>,
}

fn a_day(s: Option<&str>, name: &str) -> Result<Option<chrono::NaiveDate>, String> {
    s.filter(|s| !s.trim().is_empty())
        .map(|s| zone::day(s).ok_or(format!("{name}: a day like 2026-12-29")))
        .transpose()
}

/// `GET /api/calendar?from&to`: `{today, zone, from, to, calendars, first, accounts, events, invitations, busy}`; without
/// a span, two weeks from today. `first`: where a new event goes; `busy`: an account is being looked at.
async fn all(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    Query(q): Query<Span>,
) -> Response {
    if let Err(r) = s.guard.check(&m, &h) {
        return r.into_response();
    }
    aside(move || {
        let home = home();
        let z = zone::here();
        let today = zone::today(z);
        let from = a_day(q.from.as_deref(), "from")?.unwrap_or(today);
        let to = a_day(q.to.as_deref(), "to")?.unwrap_or_else(|| zone::plus(from, 13));
        if !(0..MOST_DAYS).contains(&(to - from).num_days()) {
            return Err(format!(
                "to: on or after from, and at most {MOST_DAYS} days after it"
            ));
        }
        let accounts: Vec<Account> = accounts::list(&home)
            .into_iter()
            .filter(|a| a.uses(Service::Calendars))
            .collect();
        // (looked at: what changed on the phone a minute ago is here in a moment)
        if !accounts.is_empty() && zone::now() - LAST.load(Ordering::Relaxed) > 60 {
            LAST.store(zone::now(), Ordering::Relaxed);
            BUSY.store(true, Ordering::Relaxed);
            KICK.notify_one();
        }
        let cals = store::list(&home)?;
        let mut events: Vec<Value> = store::on(&home, z, from, to, &mine(&home))?
            .iter()
            .map(|e| e.json(z))
            .collect();
        let shows = |id: &str| cals.iter().find(|c| c.id == id && c.on);
        if let Some(c) = shows(store::BIRTHDAYS) {
            events.extend(birthdays(c, from, to)?);
        }
        if let Some(c) = shows(store::TODOS) {
            events.extend(todos(c, from, to)?);
        }
        Ok(json!({
            "today": today.to_string(), "zone": z.name(), "from": from.to_string(), "to": to.to_string(),
            "calendars": cals.iter().map(shown).collect::<Vec<_>>(),
            "first": store::first(&home)?,
            "accounts": accounts.iter().map(Account::json).collect::<Vec<_>>(),
            "events": events,
            "invitations": invites::waiting(&home, z)?,
            "busy": BUSY.load(Ordering::Relaxed),
        }))
    })
    .await
}

/// Something of Fusion's on a day, beside the events: in the shape of [`store::Event::json`], with the page it opens.
fn beside(c: &Calendar, kind: &str, r: &str, title: &str, day: &str, href: &str) -> Value {
    json!({
        "id": format!("{r}@{day}"), "event": null, "ref": r, "kind": kind, "href": href,
        "calendar": c.id, "calendar_name": c.name, "colour": c.colour, "title": title, "place": "", "notes": "",
        "link": null, "organizer": null, "people": [], "start": day, "end": day, "day": day, "last": day,
        "all_day": true, "repeats": kind == "birthday", "free": true, "writes": false, "waits": false, "error": "",
        "said": null, "remind": [],
    })
}

/// People's birthdays and other days (ADR-193), every year they come round.
fn birthdays(
    c: &Calendar,
    from: chrono::NaiveDate,
    to: chrono::NaiveDate,
) -> Result<Vec<Value>, String> {
    use chrono::Datelike;
    let st = added::api().store().map_err(|e| e.message)?;
    let days = fusion_papers::days::list(&st, &fusion_papers::days::Filter::default())
        .map_err(|e| e.message)?;
    let mut out = Vec::new();
    for d in &days {
        let n = |k: &str| d[k].as_i64().and_then(|n| u32::try_from(n).ok());
        let (Some(m), Some(day)) = (n("month"), n("day")) else {
            continue;
        };
        let who = d["person"].as_str().unwrap_or_default();
        let title = match d["kind"].as_str() {
            Some("birthday") => format!("{who}’s birthday"),
            Some("anniversary") => format!("{who}’s anniversary"),
            _ => format!("{} ({who})", d["title"].as_str().unwrap_or_default()),
        };
        for y in from.year()..=to.year() {
            // (29 February is kept on the 28th in other years)
            let at = chrono::NaiveDate::from_ymd_opt(y, m, day)
                .or_else(|| chrono::NaiveDate::from_ymd_opt(y, m, day.saturating_sub(1)));
            let Some(at) = at.filter(|a| (from..=to).contains(a)) else {
                continue;
            };
            let r = d["ref"].as_str().unwrap_or_default();
            let mut v = beside(
                c,
                "birthday",
                r,
                &title,
                &at.to_string(),
                &format!("/birthdays/{}", d["id"]),
            );
            v["turns"] = json!(
                d["year"]
                    .as_i64()
                    .map(|b| i64::from(y) - b)
                    .filter(|n| *n > 0)
            );
            v["person"] = d["person"].clone();
            out.push(v);
        }
    }
    Ok(out)
}

/// What's to be done by a day (ADR-180), wherever it was said.
fn todos(
    c: &Calendar,
    from: chrono::NaiveDate,
    to: chrono::NaiveDate,
) -> Result<Vec<Value>, String> {
    let api = added::api();
    let st = api.store().map_err(|e| e.message)?;
    let said = |e: fusion_config::PyError| e.message;
    let names = fusion_datasets::source::owner_names(&*api.cfg().map_err(said)?);
    let who = fusion_catchup::brief::who(&st, &names).map_err(said)?;
    let today = fusion_catchup::store::today(&st).map_err(said)?;
    let all = fusion_todos::gather::everything(&st, &who, today, false).map_err(said)?;
    let (from, to) = (from.to_string(), to.to_string());
    let list = all["todos"].as_array().cloned().unwrap_or_default();
    Ok(list
        .iter()
        .filter_map(|t| {
            let due = t["due"].as_str()?.get(..10)?;
            if !(from.as_str()..=to.as_str()).contains(&due) {
                return None;
            }
            let href = match t["id"].as_i64() {
                Some(id) => format!("/todos/{id}"),
                None => t["source"]["href"].as_str().unwrap_or("/todos").to_string(),
            };
            let line = t["ref"].as_str()?;
            let mut v = beside(
                c,
                "todo",
                line,
                t["text"].as_str().unwrap_or_default(),
                due,
                &href,
            );
            v["late"] = json!(due < today.text().as_str());
            Some(v)
        })
        .collect())
}

#[derive(serde::Deserialize)]
struct One {
    /// Which of its times, as an event's `time` says.
    time: Option<i64>,
    /// one | following | all
    scope: Option<String>,
    /// The calendar it's in.
    calendar: Option<String>,
    /// Its guests are told, and whoever asks knows. (Only for a DELETE: a change says it in its body.)
    tell: Option<bool>,
}

impl One {
    /// Said in the address, or with the rest (as an AI's call does).
    fn scope(&self, body: &Value) -> Result<Scope, String> {
        let scope = self.scope.as_deref().or_else(|| body["scope"].as_str());
        Scope::of(scope, self.time.or_else(|| body["time"].as_i64()))
    }
}

/// `GET /api/calendar/events/{id}?time&calendar`: `{event, form}`: the event at that time, or the next it's on, and
/// how it's kept, to change it (null when it can only be read).
async fn event(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    UrlPath(id): UrlPath<String>,
    Query(q): Query<One>,
) -> Response {
    if let Err(r) = s.guard.check(&m, &h) {
        return r.into_response();
    }
    aside(move || {
        let (home, z) = (home(), zone::here());
        let e = store::find(&home, z, &id, q.time, q.calendar.as_deref(), &mine(&home))?
            .ok_or(items::GONE)?;
        let form = e
            .writes
            .then(|| items::fields(&home, &id, Some(&e.calendar), Some(e.time.at), z))
            .transpose()?;
        Ok(json!({"event": e.json(z), "form": form}))
    })
    .await
}

#[derive(serde::Deserialize)]
struct Words {
    q: Option<String>,
    limit: Option<usize>,
}

/// `GET /api/calendar/search?q&limit`: events by their name, place, notes or people, each once: the ones to come first,
/// the soonest first, then the ones that are over.
async fn search(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    Query(q): Query<Words>,
) -> Response {
    if let Err(r) = s.guard.check(&m, &h) {
        return r.into_response();
    }
    aside(move || {
        let st = added::api().store().map_err(|e| e.message)?;
        let found = index::search(
            &st,
            q.q.as_deref().unwrap_or_default(),
            q.limit.unwrap_or(40).min(200),
        )?;
        Ok(json!({"events": found}))
    })
    .await
}

#[derive(serde::Deserialize)]
struct Export {
    calendar: Option<String>,
}

/// `GET /api/calendar/events.ics?calendar`: a calendar's events, for any other calendar app; without one, the owner's own.
async fn export(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    Query(q): Query<Export>,
) -> Response {
    if let Err(r) = s.guard.check(&m, &h) {
        return r.into_response();
    }
    let id = q.calendar.unwrap_or_else(|| store::MINE.into());
    match tokio::task::spawn_blocking(move || items::export(&home(), &id, zone::here())).await {
        Ok(Ok(text)) => (
            [
                (header::CONTENT_TYPE, "text/calendar; charset=utf-8"),
                (
                    header::CONTENT_DISPOSITION,
                    "attachment; filename=\"Fusion events.ics\"",
                ),
            ],
            text,
        )
            .into_response(),
        Ok(Err(e)) => fail(StatusCode::BAD_REQUEST, &e),
        Err(e) => fail(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

fn hours(v: &Value) -> Option<u32> {
    v.as_u64()
        .map(|n| u32::try_from(n.clamp(1, 24 * 7)).unwrap_or(1))
}

fn named(v: &Value) -> Option<String> {
    v.as_str()
        .map(|t| t.trim().chars().take(80).collect::<String>())
        .filter(|t| !t.is_empty())
}

/// `POST /api/calendar/calendars` `{url, name, colour, every}` or `{ics, name}`: a calendar to read, from its address
/// or from what's in an `.ics` file. `{ics, into}`: the file's events put in a calendar that can be written to;
/// `{name, colour}` alone: a new calendar of the owner's own.
async fn add(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> Response {
    if let Err(r) = s.guard.check(&m, &h) {
        return r.into_response();
    }
    let typed = body["url"].as_str().unwrap_or_default().trim().to_string();
    let (url, raw) = if typed.is_empty() {
        match body["ics"].as_str().filter(|t| !t.trim().is_empty()) {
            Some(t) => {
                if let Some(to) = body["into"].as_str().filter(|t| !t.is_empty()) {
                    let (t, to) = (t.to_string(), to.to_string());
                    return aside(move || {
                        let n = items::import(&home(), &to, &t, zone::here())?;
                        tell()?;
                        Ok(json!({"events": n, "into": to}))
                    })
                    .await;
                }
                (String::new(), t.to_string())
            }
            None => {
                return aside(move || {
                    let name = named(&body["name"])
                        .ok_or("url: the calendar's address, ics: what's in its .ics file, or name: a new one of your own")?;
                    let c = store::make(&home(), &name, body["colour"].as_str())?;
                    Ok(json!({"calendar": shown(&c), "events": 0}))
                })
                .await;
            }
        }
    } else {
        let url = address(&typed);
        match fetched(&s.ask.web_settings(), &url).await {
            Ok(t) => (url, t),
            Err(e) => return fail(StatusCode::BAD_REQUEST, &e),
        }
    };
    aside(move || {
        let home = home();
        let Some(book) = read::read(&raw, zone::here()) else {
            return Err("There's no calendar in that file.".into());
        };
        let id = store::short(if url.is_empty() { &raw } else { &url });
        if let Some(c) = store::list(&home)?.iter().find(|c| c.id == id) {
            return Err(format!("{} is in Fusion already.", c.name));
        }
        store::keep(&home, &id, &raw)?;
        let now = fusion_catalogue::clock::time();
        let made = store::change(&home, |all| {
            let c = Calendar {
                id: id.clone(),
                name: named(&body["name"])
                    .or_else(|| named(&json!(book.name)))
                    .unwrap_or_else(|| {
                        let h = file_name(&url).unwrap_or_else(|| host(&url));
                        if h.is_empty() { "Calendar".into() } else { h }
                    }),
                colour: body["colour"]
                    .as_str()
                    .filter(|c| store::COLOURS.contains(c))
                    .map_or_else(|| store::colour(all), str::to_string),
                kind: if url.is_empty() { "file" } else { "address" }.into(),
                url: url.clone(),
                on: true,
                every: hours(&body["every"]).unwrap_or(1),
                added: now,
                checked: Some(now),
                ..Calendar::default()
            };
            all.push(c.clone());
            Ok(shown(&c))
        });
        if made.is_err() {
            let _ = store::forget(&home, &id);
        }
        indexed()?;
        Ok(json!({"calendar": made?, "events": book.times.len()}))
    })
    .await
}

/// `POST /api/calendar/calendars/check` `{id?}`: read now, and look for invitations.
async fn check(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> Response {
    if let Err(r) = s.guard.check(&m, &h) {
        return r.into_response();
    }
    let got = look(&s.ask.web_settings(), body["id"].as_str(), false).await;
    aside(move || {
        letters()?;
        step()?;
        indexed()?;
        let n = got?;
        let all: Vec<Value> = store::list(&home())?.iter().map(shown).collect();
        Ok(json!({"read": n, "calendars": all}))
    })
    .await
}

/// `PATCH /api/calendar/calendars/{id}` `{name, colour, on, every, remind, first}`: how it's shown here; `remind`:
/// Fusion says it when its events are about to start; `first: true`: new events go there.
async fn set(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    UrlPath(id): UrlPath<String>,
    axum::Json(body): axum::Json<Value>,
) -> Response {
    if let Err(r) = s.guard.check(&m, &h) {
        return r.into_response();
    }
    aside(move || {
        if body["first"].as_bool() == Some(true) {
            store::choose(&home(), &id)?;
        }
        let done = store::change(&home(), |all| {
            let c = all
                .iter_mut()
                .find(|c| c.id == id)
                .ok_or("That calendar isn't in Fusion any more.")?;
            if let Some(n) = named(&body["name"]) {
                c.name = n;
            }
            if let Some(k) = body["colour"].as_str() {
                if !store::COLOURS.contains(&k) {
                    return Err(format!("colour: one of {}", store::COLOURS.join(", ")));
                }
                c.colour = k.into();
            }
            if let Some(on) = body["on"].as_bool() {
                c.on = on;
            }
            if let Some(n) = hours(&body["every"]) {
                c.every = n;
            }
            if let Some(on) = body["remind"].as_bool() {
                c.remind = Some(on);
            }
            Ok(json!({"calendar": shown(c)}))
        });
        indexed()?;
        done
    })
    .await
}

/// `DELETE /api/calendar/calendars/{id}`: Fusion stops reading it and forgets what was in it; the calendar itself,
/// where it came from, stays as it is.
async fn remove(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    UrlPath(id): UrlPath<String>,
) -> Response {
    if let Err(r) = s.guard.check(&m, &h) {
        return r.into_response();
    }
    aside(move || {
        let home = home();
        if store::list(&home)?
            .iter()
            .any(|c| c.id == id && !c.account.is_empty())
        {
            return Err("It comes with its account: hide it, or remove the account.".into());
        }
        store::forget(&home, &id)?;
        indexed()?;
        Ok(json!({"ok": true}))
    })
    .await
}

// ------------------------------------------------------------------------------------------------ days files say

fn catalogue() -> Result<std::sync::Arc<fusion_catalogue::Store>, String> {
    added::api().store().map_err(|e| e.message)
}

/// The day a find means, when it's still to come.
fn to_come(d: &fusion_confirm::dates::Said) -> Option<chrono::NaiveDate> {
    let z = zone::here();
    let from = d.dated.map_or_else(
        || zone::today(z),
        |t| {
            #[expect(clippy::cast_possible_truncation, reason = "a time in whole seconds")]
            let t = t as i64;
            zone::local(z, t).date()
        },
    );
    fusion_calendar::found::day(&d.date, from).filter(|day| *day >= zone::today(z))
}

/// The page of a file, and a moment of it.
fn page_of(d: &fusion_confirm::dates::Said) -> String {
    let page = fusion_reads::links::path_of(&d.target).unwrap_or_default();
    match d.t0 {
        Some(t) if d.target.starts_with('m') => format!("{page}?t={}", t.max(0.0).floor()),
        _ => page,
    }
}

/// The event that was made of a day a file says: its id and name.
fn made_of(
    st: &fusion_catalogue::Store,
    target: &str,
    day: chrono::NaiveDate,
) -> Result<Option<(String, String)>, String> {
    index::linked(st, target, day)
}

/// The event a find (`found`, from what's in a file) would be, and the one that's there already.
fn from_find(find: i64) -> Result<(Value, Option<(String, String)>), String> {
    let st = catalogue()?;
    let d = fusion_confirm::dates::one(&st, find)
        .map_err(|e| e.message)?
        .ok_or("That isn't a day Fusion found in a file any more. Open the file again to see what's in it.")?;
    let day =
        to_come(&d).ok_or_else(|| format!("{} is over, so there's nothing to add.", d.label))?;
    let form = fusion_calendar::found::event(
        day,
        &d.label,
        &d.text,
        &d.name,
        &page_of(&d),
        d.target.starts_with('m'),
    );
    Ok((form, made_of(&st, &d.target, day)?))
}

/// `GET /api/calendar/found/{ref}`: the days to come that a file (`m2`, `x3`) says, each once: `{days: [{find, group,
/// day, title, start, event}]}`. `find` is what `POST /api/calendar/events` `{found}` takes; `event`: the one made of it.
async fn found(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    UrlPath(target): UrlPath<String>,
) -> Response {
    if let Err(r) = s.guard.check(&m, &h) {
        return r.into_response();
    }
    aside(move || {
        let st = catalogue()?;
        let r = fusion_resources::model::Ref::parse(&target).map_err(|e| e.message)?;
        let here = fusion_resources::schema::here(&st).map_err(|e| e.message)?;
        // (a file nothing looked at yet says nothing)
        let Some(rid) = fusion_resources::read::resolve(&st, &here, r)
            .map_err(|e| e.message)?
            .resource_id
        else {
            return Ok(json!({"days": []}));
        };
        // (what the nodes just found is given at once)
        fusion_confirm::gather::catch_up(&st, fusion_confirm::gather::A_LOOK)
            .map_err(|e| e.message)?;
        let mut seen = std::collections::HashSet::new();
        let mut days = Vec::new();
        for d in fusion_confirm::dates::of(&st, rid).map_err(|e| e.message)? {
            let Some(day) = to_come(&d).filter(|day| seen.insert(*day)) else {
                continue;
            };
            let form = fusion_calendar::found::event(
                day,
                &d.label,
                &d.text,
                &d.name,
                &page_of(&d),
                d.target.starts_with('m'),
            );
            let event = made_of(&st, &d.target, day)?
                .map(|(id, title)| json!({"id": id, "title": title}));
            days.push(json!({"find": d.find, "group": d.group, "day": day.to_string(), "title": form["title"],
                             "start": form["start"], "event": event}));
        }
        Ok(json!({"days": days}))
    })
    .await
}

/// `POST /api/calendar/events` `{title, start, end, place, notes, link, repeats, until, count, remind, free, calendar}`,
/// or `{words, on}`: a line as people type it ("Lunch with Ruth Friday 1pm"), read by rules; anything said beside it
/// wins. `{found}`: a day found in a file ([`found`]), once: `already: true` with the event when it's there.
/// With `look: true`, only what the line means. `guests`: `["Ann Lee <ann@example.com>"]`, asked by email, by the
/// calendar's service or by Fusion; it needs `tell: true`, which an AI asks the person about first
/// ([`fusion_actions::call_risk`]). `{event, undo, letters}`.
async fn create(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> Response {
    if let Err(r) = s.guard.check(&m, &h) {
        return r.into_response();
    }
    aside(move || {
        let z = zone::here();
        let mut form = match body["words"].as_str() {
            Some(line) => words::event(
                line,
                zone::local(z, zone::now()),
                a_day(body["on"].as_str(), "on")?,
            ),
            None => json!({}),
        };
        if let Some(find) = body["found"].as_i64() {
            let (f, there) = from_find(find)?;
            if let Some((id, title)) = there {
                return Ok(json!({"already": true, "event": {"id": id, "ref": format!("event:{id}"), "title": title}}));
            }
            form = f;
        }
        for (k, v) in body.as_object().into_iter().flatten() {
            if !matches!(k.as_str(), "words" | "on" | "look" | "found") {
                form[k] = v.clone();
            }
        }
        if body["look"].as_bool() == Some(true) {
            return Ok(json!({"form": form}));
        }
        // (nothing said of a reminder: ten minutes before, as calendars do)
        if form.get("remind").is_none() && form["start"].as_str().is_some_and(|s| s.len() > 10) {
            form["remind"] = json!([10]);
        }
        let home = home();
        if form["guests"].as_array().is_some_and(|g| !g.is_empty()) {
            told(&form, "This event asks people to it.")?;
            form["organizer"] = json!(asker(
                &home,
                &items::target(&home, form["calendar"].as_str())?
            )?);
        } else if let Some(f) = form.as_object_mut() {
            f.remove("organizer");
        }
        changed(items::create(&home, &form, z)?)
    })
    .await
}

/// `PUT /api/calendar/events/{id}?time&scope&calendar`: what isn't said stays. `scope`, for one that repeats: `one` (only
/// the time it's at `time`), `following` (that one and every one after) or `all`; `from`
/// in what's sent is when that time starts now, so a new `start` moves each as much. `calendar` in what's sent moves it there.
/// `guests`: everyone who's asked now. A change that guests see needs `tell: true`, as in [`create`].
async fn edit(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    UrlPath(id): UrlPath<String>,
    Query(q): Query<One>,
    axum::Json(mut body): axum::Json<Value>,
) -> Response {
    if let Err(r) = s.guard.check(&m, &h) {
        return r.into_response();
    }
    aside(move || {
        // (who asks is worked out here, never said)
        if let Some(b) = body.as_object_mut() {
            b.remove("organizer");
        }
        let scope = q.scope(&body)?;
        let home = home();
        let me = mine(&home);
        let e = store::find(&home, zone::here(), &id, q.time, q.calendar.as_deref(), &me)?
            .ok_or(items::GONE)?;
        let w = &e.time.what;
        let asks = body["guests"].as_array().is_some_and(|g| !g.is_empty());
        let visible = SEEN.iter().any(|k| !body[*k].is_null());
        if (asks || !w.guests.is_empty()) && visible {
            told(&body, "This event has guests.")?;
            let theirs = !w.asker.is_empty() && !e.mine;
            if theirs && !body["guests"].is_null() {
                return Err(format!(
                    "{} asks people to this event, so only they can change who.",
                    w.organizer
                ));
            }
            if !theirs {
                let to = match body["calendar"].as_str().filter(|c| !c.is_empty()) {
                    Some(c) => items::target(&home, Some(c))?,
                    None => items::target(&home, Some(&e.calendar))?,
                };
                // (one that asks already goes on asking by the same address, unless it moves)
                let moves = to.id != e.calendar;
                body["organizer"] = if e.mine && !moves {
                    if !sync::tells(&home, &to) {
                        sender(&home, Some(&w.asker))?;
                    }
                    json!(fusion_calendar::guests::said(&w.organizer, &w.asker))
                } else {
                    json!(asker(&home, &to)?)
                };
            }
        }
        changed(items::set(
            &home,
            &id,
            q.calendar.as_deref(),
            scope,
            &body,
            zone::here(),
        )?)
    })
    .await
}

/// `DELETE /api/calendar/events/{id}?time&scope&calendar&tell`: the event, or, of one that repeats, some of its times. One
/// with guests needs `tell=true`: they hear that it's off.
async fn drop_event(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    UrlPath(id): UrlPath<String>,
    Query(q): Query<One>,
) -> Response {
    if let Err(r) = s.guard.check(&m, &h) {
        return r.into_response();
    }
    aside(move || {
        let scope = Scope::of(q.scope.as_deref(), q.time)?;
        let home = home();
        let (z, me) = (zone::here(), mine(&home));
        let e =
            store::find(&home, z, &id, q.time, q.calendar.as_deref(), &me)?.ok_or(items::GONE)?;
        if !e.time.what.guests.is_empty() {
            told(&json!({"tell": q.tell}), "This event has guests.")?;
            if e.mine && !sync::tells(&home, &items::target(&home, Some(&e.calendar))?) {
                sender(&home, Some(&e.time.what.asker))?;
            }
        }
        changed(items::remove(
            &home,
            &id,
            q.calendar.as_deref(),
            scope,
            zone::here(),
        )?)
    })
    .await
}

/// `POST /api/calendar/events/{id}/answer?time&scope&calendar` `{said: accepted|declined|tentative}`: the owner's answer
/// to an invitation. In one of their own calendars, its service tells whoever asked, as it does from any calendar app; one
/// from email is answered by email.
async fn answer(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    UrlPath(id): UrlPath<String>,
    Query(q): Query<One>,
    axum::Json(body): axum::Json<Value>,
) -> Response {
    if let Err(r) = s.guard.check(&m, &h) {
        return r.into_response();
    }
    aside(move || {
        let home = home();
        let scope = q.scope(&body)?;
        let (said, me, z) = (
            body["said"].as_str().unwrap_or_default(),
            mine(&home),
            zone::here(),
        );
        let e = store::find(&home, z, &id, q.time, q.calendar.as_deref(), &me)?
            .ok_or(items::GONE)?;
        if e.calendar != store::EMAIL {
            return changed(items::answer(&home, &id, Some(&e.calendar), scope, said, &me, z)?);
        }
        // (from email, it's answered by email)
        sender(&home, None)?;
        let at = match scope {
            Scope::One(t) => Some(t),
            _ => None,
        };
        let l = invites::answer(&home, &id, at, said, &me, z)?;
        let st = added::api().store().map_err(|e| e.message)?;
        post_letter(&st, &home, &l)?;
        tell()?;
        Ok(json!({"event": {"id": id, "ref": format!("event:{id}"), "calendar": e.calendar}, "undo": null, "letters": 1}))
    })
    .await
}

/// `POST /api/calendar/undo` `{undo, tell}`: puts back what a change was made on. Letters to guests that haven't gone yet
/// don't go; when they have, the guests are told how it is now (`tell: true`, when it has any).
async fn undo(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> Response {
    if let Err(r) = s.guard.check(&m, &h) {
        return r.into_response();
    }
    aside(move || {
        let word = body["undo"].as_str().unwrap_or_default();
        let (home, z) = (home(), zone::here());
        let back = {
            let mut all = UNDO.lock().unwrap_or_else(PoisonError::into_inner);
            let k = all
                .iter()
                .position(|u| u.word == word)
                .ok_or("It's too late to take that back here. Change the event instead.")?;
            if items::with_guests(&home, &all[k].was, z) {
                told(&body, "This event has guests.")?;
            }
            all.remove(k)
        }
        .ok_or("It's too late to take that back here. Change the event instead.")?;
        // (letters that still wait are thrown away, and then nobody heard of anything)
        let unheard = stopped(&home, &back.letters)?;
        items::back(&home, &back.was, z)?;
        tell()?;
        let sent = if unheard {
            0
        } else {
            letters_to(&home, &back.was)?.len()
        };
        Ok(json!({"ok": true, "letters": sent}))
    })
    .await
}

/// `POST /api/calendar/invitations/{id}` `{keep}`: put on the calendar, or not. Nobody is answered.
async fn invitation(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    UrlPath(id): UrlPath<String>,
    axum::Json(body): axum::Json<Value>,
) -> Response {
    if let Err(r) = s.guard.check(&m, &h) {
        return r.into_response();
    }
    aside(move || {
        let keep = body["keep"]
            .as_bool()
            .ok_or("keep: true puts it on your calendar, false doesn't")?;
        invites::say(&home(), &id, keep)?;
        indexed()?;
        Ok(json!({"ok": true}))
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_are_made_ones_to_fetch() {
        assert_eq!(
            address(" webcal://p1.example.com/a "),
            "https://p1.example.com/a"
        );
        assert_eq!(address("example.com/a.ics"), "https://example.com/a.ics");
        assert_eq!(address("http://example.com/a"), "http://example.com/a");
    }

    #[test]
    fn a_calendar_with_no_name_goes_by_its_file_never_by_a_key() {
        let n = |u: &str| file_name(u);
        assert_eq!(
            n("https://www.example.org/holidays/england-and-wales.ics").as_deref(),
            Some("England and Wales")
        );
        for u in [
            "https://c.example.com/private-3f2a/basic.ics",
            "https://c.example.com/k9f3aa81bc.ics",
            "https://c.example.com/abcdefabcdefabcdefabcdef.ics",
            "https://c.example.com/ics?u=1",
        ] {
            assert_eq!(n(u), None, "{u}");
        }
    }

    #[test]
    fn a_calendars_address_is_never_shown() {
        let c = Calendar {
            url: "https://calendar.example.com/private-abc123/basic.ics".into(),
            ..Calendar::default()
        };
        let v = shown(&c);
        assert_eq!(v["host"], "calendar.example.com");
        assert!(!v.to_string().contains("abc123"));
    }

    #[tokio::test]
    async fn what_goes_wrong_does_not_say_the_address() {
        let e = fetched(
            &WebSettings::default(),
            "http://127.0.0.1:9/private-abc123/basic.ics",
        )
        .await
        .unwrap_err();
        assert!(!e.contains("abc123"), "{e}");
    }
}
