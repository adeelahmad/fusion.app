//! Calendars (`/api/calendar…`, ADR-201): other calendars read from their address or a file, the owner's own events,
//! and invitations found in email, all on one page. Fusion reads another calendar and never writes to it.
//!
//! What reads and keeps them is the crate fusion-calendar; here are the routes, the fetching, and the look at every
//! address and at new email by itself. A calendar's address is a secret (whoever has it can read the calendar), so no
//! route, message or log says more of it than its host.

use std::path::{Path, PathBuf};
use std::time::Duration;

use axum::Router;
use axum::extract::{DefaultBodyLimit, Path as UrlPath, Query, State};
use axum::http::{HeaderMap, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch, post, put};
use fusion_ask::settings::WebSettings;
use fusion_calendar::store::{self, Calendar};
use fusion_calendar::{invites, own, read, zone};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::added;
use crate::ask::{AskState, ok};
use crate::guard::fail;
use crate::original::Original;

pub const ROUTES: [&str; 10] = [
    "GET /api/calendar",
    "GET /api/calendar/events.ics",
    "POST /api/calendar/calendars",
    "POST /api/calendar/calendars/check",
    "PATCH /api/calendar/calendars/{id}",
    "DELETE /api/calendar/calendars/{id}",
    "POST /api/calendar/events",
    "PUT /api/calendar/events/{id}",
    "DELETE /api/calendar/events/{id}",
    "POST /api/calendar/invitations/{id}",
];

/// Days asked for at once, at most.
const MOST_DAYS: i64 = 400;

fn home() -> PathBuf {
    fusion_reads::api::home(&added::api())
}

/// The owner's own email addresses.
pub(crate) fn mine(home: &Path) -> Vec<String> {
    fusion_mail::settings::load(home)
        .accounts
        .iter()
        .map(|a| a.user.trim().to_lowercase())
        .filter(|u| u.contains('@'))
        .collect()
}

/// Work with the disk or the catalogue, off the server's own threads.
pub(crate) async fn aside(f: impl FnOnce() -> Result<Value, String> + Send + 'static) -> Response {
    match tokio::task::spawn_blocking(f).await {
        Ok(Ok(v)) => ok(v),
        Ok(Err(e)) => fail(StatusCode::BAD_REQUEST, &e),
        Err(e) => fail(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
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
           "every": c.every, "checked": c.checked, "error": c.error})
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

/// Invitations in email that came since the last look.
fn letters() -> Result<(), String> {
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
    while invites::look(&st, &home, &parts)?.1 {
        if fusion_reads::rest::state().is_some() {
            break;
        }
    }
    Ok(())
}

pub fn router(state: AskState) -> Router<Original> {
    let s = state.clone();
    // (the router is also built without a runtime, to look at its routes)
    if let Ok(now) = tokio::runtime::Handle::try_current() {
        now.spawn(async move {
            tokio::time::sleep(Duration::from_secs(30)).await;
            loop {
                if fusion_reads::rest::state().is_none() {
                    if let Err(e) = look(&s.ask.web_settings(), None, true).await {
                        fusion_reads::logs::warning(&format!("calendars: {e}"));
                    }
                    match tokio::task::spawn_blocking(letters).await {
                        Ok(Ok(())) => {}
                        Ok(Err(e)) => {
                            fusion_reads::logs::warning(&format!("calendars: invitations: {e}"));
                        }
                        Err(e) => {
                            fusion_reads::logs::warning(&format!("calendars: invitations: {e}"));
                        }
                    }
                }
                tokio::time::sleep(Duration::from_secs(180)).await;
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
        .route("/api/calendar/events/{id}", put(edit).delete(drop_event))
        .route("/api/calendar/invitations/{id}", post(invitation))
        .with_state(state)
}

#[derive(serde::Deserialize)]
struct Span {
    from: Option<String>,
    to: Option<String>,
    day: Option<String>,
}

fn a_day(s: Option<&str>, name: &str) -> Result<Option<chrono::NaiveDate>, String> {
    s.filter(|s| !s.trim().is_empty())
        .map(|s| zone::day(s).ok_or(format!("{name}: a day like 2026-12-29")))
        .transpose()
}

/// `GET /api/calendar?from&to`: `{today, zone, from, to, calendars, events, invitations, mine}`; without a span, two
/// weeks from today. `mine`: the owner's own events among them as they're kept, by id, to change them.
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
        let on = store::on(&home, z, from, to, &mine(&home))?;
        let events: Vec<Value> = on.iter().map(|e| e.json(z)).collect();
        let mut own = serde_json::Map::new();
        for id in events.iter().filter_map(|e| e["own"].as_str()) {
            if !own.contains_key(id)
                && let Ok(e) = store::own(&home, id)
            {
                own.insert(id.to_string(), json!(e));
            }
        }
        Ok(json!({
            "today": today.to_string(), "zone": z.name(), "from": from.to_string(), "to": to.to_string(),
            "calendars": store::list(&home)?.iter().map(shown).collect::<Vec<_>>(),
            "events": events,
            "invitations": invites::waiting(&home, z)?,
            "mine": own,
        }))
    })
    .await
}

/// `GET /api/calendar/events.ics`: the owner's own events, for any other calendar app.
async fn export(State(s): State<AskState>, m: Method, h: HeaderMap) -> Response {
    if let Err(r) = s.guard.check(&m, &h) {
        return r.into_response();
    }
    match tokio::task::spawn_blocking(|| store::own_ics(&home())).await {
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
/// or from what's in an `.ics` file.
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
            Some(t) => (String::new(), t.to_string()),
            None => {
                return fail(
                    StatusCode::BAD_REQUEST,
                    "url: the calendar's address, or ics: what's in its .ics file",
                );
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
                        let h = host(&url);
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
                error: None,
            };
            all.push(c.clone());
            Ok(shown(&c))
        });
        if made.is_err() {
            let _ = store::forget(&home, &id);
        }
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
        let n = got?;
        let all: Vec<Value> = store::list(&home())?.iter().map(shown).collect();
        Ok(json!({"read": n, "calendars": all}))
    })
    .await
}

/// `PATCH /api/calendar/calendars/{id}` `{name, colour, on, every}`.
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
        store::change(&home(), |all| {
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
            Ok(json!({"calendar": shown(c)}))
        })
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
        if matches!(id.as_str(), store::MINE | store::EMAIL) {
            return Err("This one is always here. Turn it off if you don't want to see it.".into());
        }
        let home = home();
        store::change(&home, |all| {
            all.retain(|c| c.id != id);
            Ok(())
        })?;
        store::forget(&home, &id)?;
        Ok(json!({"ok": true}))
    })
    .await
}

/// `POST /api/calendar/events` `{title, start, end, place, notes, link, repeats, until}`.
async fn create(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> Response {
    if let Err(r) = s.guard.check(&m, &h) {
        return r.into_response();
    }
    aside(move || Ok(json!({"event": store::put_own(&home(), None, &body)?}))).await
}

/// `PUT /api/calendar/events/{id}`: what isn't said stays.
async fn edit(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    UrlPath(id): UrlPath<String>,
    axum::Json(body): axum::Json<Value>,
) -> Response {
    if let Err(r) = s.guard.check(&m, &h) {
        return r.into_response();
    }
    aside(move || Ok(json!({"event": store::put_own(&home(), Some(&id), &body)?}))).await
}

/// `DELETE /api/calendar/events/{id}?day=`: the event, or, of one that repeats, only that day's.
async fn drop_event(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    UrlPath(id): UrlPath<String>,
    Query(q): Query<Span>,
) -> Response {
    if let Err(r) = s.guard.check(&m, &h) {
        return r.into_response();
    }
    aside(move || {
        let was: own::Own = store::drop_own(&home(), &id, q.day.as_deref())?;
        Ok(json!({"was": was}))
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
