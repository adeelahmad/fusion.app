//! Signing in to iCloud, Google, Fastmail or another server for calendars and contacts (`/api/dav…`, ADR-202). An
//! account is signed in to once and serves both; each asks with its own `service`, and is told in [`arrived`] what was
//! found. What speaks to the servers is the crate fusion-dav. No password is ever in an answer.

use axum::Router;
use axum::extract::{Path as UrlPath, Query, State};
use axum::http::{HeaderMap, Method};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use fusion_dav::accounts::{self, Account, Ask};
use fusion_dav::{Found, Service};
use serde_json::{Value, json};

use crate::added;
use crate::ask::AskState;
use crate::calendar::aside;
use crate::original::Original;

pub const ROUTES: [&str; 5] = [
    "GET /api/dav",
    "POST /api/dav/accounts",
    "DELETE /api/dav/accounts/{id}",
    "POST /api/dav/signin",
    "POST /api/dav/signin/done",
];

fn home() -> std::path::PathBuf {
    fusion_reads::api::home(&added::api())
}

fn service(v: &str) -> Result<Service, String> {
    match v {
        "calendars" => Ok(Service::Calendars),
        "contacts" => Ok(Service::Contacts),
        _ => Err("service: calendars or contacts".into()),
    }
}

/// An account was signed in to: whoever its service is for takes what was found. The page to show it on.
fn arrived(s: Service, a: &Account, found: &Found) -> Result<Value, String> {
    match s {
        Service::Calendars => crate::calendar::arrived(a, found),
        Service::Contacts => {
            let st = added::api().store().map_err(|e| e.message)?;
            fusion_contacts::far::arrived(&st, &a.id, &found.collections).map_err(|e| e.message)?;
            Ok(json!({"found": found.collections.len()}))
        }
    }
}

/// What the owner took away: what was kept of it goes. `keep`: its contacts stay in Fusion, as contacts of its own.
fn left(s: Service, id: &str, keep: bool) -> Result<Value, String> {
    match s {
        Service::Calendars => crate::calendar::left(id),
        Service::Contacts => {
            let api = added::api();
            let st = api.store().map_err(|e| e.message)?;
            fusion_contacts::far::left(&st, id, keep).map_err(|e| e.message)?;
            accounts::forget(&home(), id, s)?;
            fusion_contacts::api::told(&api);
            Ok(json!({"ok": true}))
        }
    }
}

pub fn router(state: AskState) -> Router<Original> {
    Router::new()
        .route("/api/dav", get(all))
        .route("/api/dav/accounts", post(connect))
        .route("/api/dav/accounts/{id}", delete(remove))
        .route("/api/dav/signin", post(signin))
        .route("/api/dav/signin/done", post(done))
        .with_state(state)
}

#[derive(serde::Deserialize)]
struct Which {
    service: Option<String>,
    keep: Option<bool>,
}

/// Email accounts whose app password opens the calendars and contacts at the same service: signed in with one press.
fn offers(home: &std::path::Path, s: Service) -> Vec<Value> {
    let known = accounts::list(home);
    fusion_mail::settings::load(home)
        .accounts
        .iter()
        .filter_map(|m| {
            let host = m.host.to_lowercase();
            let kind = if host.ends_with("mail.me.com") || host.ends_with("icloud.com") {
                "icloud"
            } else if host.ends_with("fastmail.com") {
                "fastmail"
            } else {
                return None;
            };
            let there = known
                .iter()
                .any(|a| a.kind == kind && a.user.eq_ignore_ascii_case(&m.user) && a.uses(s));
            (!there && m.auth != "oauth2" && fusion_signin::has_secret(home, &m.id))
                .then(|| json!({"mail": m.id, "kind": kind, "user": m.user}))
        })
        .collect()
}

/// `GET /api/dav?service`: `{accounts, offers, google}`: the accounts signed in to, the email accounts that could be
/// used without typing anything, and whether the owner's app for Google is known already.
async fn all(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    Query(q): Query<Which>,
) -> Response {
    if let Err(r) = s.guard.check(&m, &h) {
        return r.into_response();
    }
    aside(move || {
        let home = home();
        let s = service(q.service.as_deref().unwrap_or("calendars"))?;
        let list: Vec<Value> = accounts::list(&home)
            .iter()
            .filter(|a| a.uses(s))
            .map(Account::json)
            .collect();
        Ok(json!({"accounts": list, "offers": offers(&home, s), "google": google_app(&home).is_some()}))
    })
    .await
}

/// The owner's own app at Google, from any account that's signed in with it.
fn google_app(home: &std::path::Path) -> Option<(String, String)> {
    let dav = accounts::list(home)
        .into_iter()
        .filter(|a| a.kind == "google")
        .map(|a| a.secret());
    let mail = fusion_mail::settings::load(home)
        .accounts
        .into_iter()
        .filter(|a| a.auth == "oauth2" && a.host.to_lowercase().ends_with("gmail.com"))
        .map(|a| a.id);
    dav.chain(mail)
        .find_map(|id| fusion_signin::app_of(home, &id))
}

/// `POST /api/dav/accounts` `{service, kind: icloud|fastmail|other, user, password, url?}` or `{service, kind, user,
/// mail}` (an email account's app password): signs in and looks for what's there.
async fn connect(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> Response {
    if let Err(r) = s.guard.check(&m, &h) {
        return r.into_response();
    }
    aside(move || {
        let s = service(body["service"].as_str().unwrap_or("calendars"))?;
        let ask: Ask = serde_json::from_value(body).map_err(|e| e.to_string())?;
        let (a, found) = accounts::connect(&home(), &ask, s).map_err(|e| e.to_string())?;
        let more = arrived(s, &a, &found)?;
        Ok(json!({"account": a.json(), "got": more}))
    })
    .await
}

/// `DELETE /api/dav/accounts/{id}?service`: Fusion stops using it for that; at the service everything stays. Its contacts
/// stay in Fusion too, unless `keep=false`.
async fn remove(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    UrlPath(id): UrlPath<String>,
    Query(q): Query<Which>,
) -> Response {
    if let Err(r) = s.guard.check(&m, &h) {
        return r.into_response();
    }
    aside(move || {
        left(
            service(q.service.as_deref().unwrap_or("calendars"))?,
            &id,
            q.keep.unwrap_or(true),
        )
    })
    .await
}

/// `POST /api/dav/signin` `{service, user, client_id?, client_secret?, port, back}`: Google's page to sign in on, with
/// the owner's own app there (known already when email or another account uses it).
async fn signin(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> Response {
    if let Err(r) = s.guard.check(&m, &h) {
        return r.into_response();
    }
    aside(move || {
        let home = home();
        let word = |k: &str| body[k].as_str().unwrap_or_default().trim().to_string();
        let s = service(body["service"].as_str().unwrap_or("calendars"))?;
        let port = body["port"]
            .as_u64()
            .and_then(|p| u16::try_from(p).ok())
            .ok_or("port: where this page is")?;
        let (mut id, mut secret) = (word("client_id"), word("client_secret"));
        if id.is_empty()
            && let Some(a) = google_app(&home)
        {
            (id, secret) = a;
        }
        // (only a page of Fusion's own to go back to)
        let back = Some(word("back"))
            .filter(|b| b.starts_with('/') && !b.starts_with("//"))
            .unwrap_or_else(|| "/calendar".into());
        accounts::google(&home, (&id, &secret), &word("user"), port, &[s], &back)
            .map(|url| json!({"url": url}))
    })
    .await
}

/// `POST /api/dav/signin/done` `{state, code}`: the browser is back from Google. `{account, back}`.
async fn done(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> Response {
    if let Err(r) = s.guard.check(&m, &h) {
        return r.into_response();
    }
    aside(move || {
        let word = |k: &str| body[k].as_str().unwrap_or_default().to_string();
        let done =
            accounts::signed(&home(), &word("state"), &word("code")).map_err(|e| e.to_string())?;
        for (s, found) in &done.found {
            arrived(*s, &done.account, found)?;
        }
        Ok(json!({"account": done.account.json(), "back": done.back}))
    })
    .await
}
