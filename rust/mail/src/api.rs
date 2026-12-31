//! `/api/mail…`, behind the API's guard as every route is: listed in rust/app's rust-anything.json and answered by
//! [`route`], which the app adds with `fusion_reads::api::add_handler`.
//!
//! - `GET /api/mail`: the accounts (never their passwords: `has_secret` says whether one is kept), what each is doing,
//!   and the kinds an account can take.
//! - `POST /api/mail/accounts`: a new account (`{host, user, secret, ...}`, the rest defaulted); it's tried at once
//!   (`test` in the answer) and watched as soon as it's saved with its password.
//! - `PUT /api/mail/accounts/{id}`: changes (`secret` keeps a new password; `null` forgets it).
//! - `DELETE /api/mail/accounts/{id}`: no longer watched; its password forgotten; the mail taken stays.
//! - `POST /api/mail/accounts/{id}/test`: log in and open the folder (with the body's changes, unsaved), take nothing.
//! - `POST /api/mail/accounts/{id}/look`: look for new mail now.
//! - `POST /api/mail/accounts/{id}/folders`: the account's folders, to pick which are watched.
//! - `GET /api/mail/people?q=&person=&limit=`: the addresses seen and who they are.
//! - `PUT /api/mail/people`: `{address, person}` links an address to a person by name (made when new); `person: null`
//!   says it isn't who it was linked to.
//! - `GET /api/mail/inbox?show=relevant|all|held|waiting|important&q=&account=&resource=&threads=1&offset=&limit=`: the Inbox, newest first (ADR-122), with
//!   counts of relevant and held-back mail. Email catalogued before the Inbox is added to it as it's listed.
//! - `GET /api/mail/inbox/{id}`: one message to read (headers, body, attachments) and why it was or wasn't taken in.
//! - `POST /api/mail/signin`: signing in with Google or Microsoft (`{provider, client_id, client_secret, user, port}`;
//!   the app may be left out to sign in again): `{url}`, to open in the browser. `POST /api/mail/signin/done`
//!   (`{state, code}`, as the browser brings them back): the account, made or signed in again, and whether it works.
//! - `GET /api/mail/inbox/{id}/thread`: the whole conversation it's in, oldest first, held-back messages too.
//! - `POST /api/mail/inbox/{id}/import`: a held-back message taken in (`{people: [names]}` also assigns it to them):
//!   its resource.
//! - `POST /api/mail/inbox/{id}/leave`: a held-back message left out: `show=waiting` no longer has it (`{undo: true}`
//!   asks again).
//! - `PUT /api/mail/inbox/{id}/important`: `{important, sender}`: the owner says it's important, or isn't; with
//!   `sender: true`, so is everything from its sender from now on (ADR-199).
//! - `GET /api/mail/important`: what counts as important, the last important messages with why, and the week's count;
//!   `PUT` changes any of `{people, replies, asks, alerts, always, never, words}`.

use std::path::Path;
use std::sync::Arc;

use fusion_config::Result;
use fusion_reads::api::{Api, Reply, Request};
use serde_json::{Map, Value, json};

use crate::settings::{self, Account, MailSettings};
use crate::{client_api, important, inbox, people, signin, watch};

pub const ROUTES: [&str; 19] = [
    "GET /api/mail",
    "POST /api/mail/accounts",
    "PUT /api/mail/accounts/{id}",
    "DELETE /api/mail/accounts/{id}",
    "POST /api/mail/accounts/{id}/test",
    "POST /api/mail/accounts/{id}/look",
    "POST /api/mail/accounts/{id}/folders",
    "POST /api/mail/signin",
    "POST /api/mail/signin/done",
    "GET /api/mail/people",
    "PUT /api/mail/people",
    "GET /api/mail/inbox",
    "GET /api/mail/inbox/{id}",
    "GET /api/mail/inbox/{id}/thread",
    "POST /api/mail/inbox/{id}/import",
    "POST /api/mail/inbox/{id}/leave",
    "PUT /api/mail/inbox/{id}/important",
    "GET /api/mail/important",
    "PUT /api/mail/important",
];

/// A failure, with its HTTP status.
pub struct Failure {
    pub status: u16,
    pub message: String,
}

impl Failure {
    pub(crate) fn bad(m: impl Into<String>) -> Failure {
        Failure {
            status: 400,
            message: m.into(),
        }
    }

    pub(crate) fn missing(m: impl Into<String>) -> Failure {
        Failure {
            status: 404,
            message: m.into(),
        }
    }

    pub(crate) fn server(m: impl Into<String>) -> Failure {
        Failure {
            status: 500,
            message: m.into(),
        }
    }
}

pub(crate) type Done<T> = std::result::Result<T, Failure>;

/// A route of these, answered; None for any other (`fusion_reads::api::Extra`).
pub fn route(api: &Arc<Api>, route: &str, req: &Request) -> Option<Result<Reply>> {
    if client_api::ROUTES.contains(&route) {
        return Some(Ok(client_api::answer(api, route, req)
            .unwrap_or_else(|f| fusion_reads::api::fail(&f.message, f.status))));
    }
    if !ROUTES.contains(&route) {
        return None;
    }
    Some(Ok(match answer(api, route, req) {
        Ok(v) => Reply::ok(fusion_resources::model::py_of_json(&v)),
        Err(f) => fusion_reads::api::fail(&f.message, f.status),
    }))
}

pub(crate) fn body(req: &Request) -> Done<Map<String, Value>> {
    if req.body.iter().all(u8::is_ascii_whitespace) {
        return Ok(Map::new());
    }
    match serde_json::from_slice(&req.body) {
        Ok(Value::Object(m)) => Ok(m),
        Ok(_) => Err(Failure::bad("the body is a JSON object")),
        Err(e) => Err(Failure::bad(format!("the body isn't JSON: {e}"))),
    }
}

/// An account as the app shows it: its settings, whether a password is kept, and what it's doing.
fn shown(home: &Path, a: &Account, statuses: &std::collections::HashMap<String, Value>) -> Value {
    let mut v = serde_json::to_value(a).unwrap_or(Value::Null);
    if let Some(o) = v.as_object_mut() {
        o.insert("label".into(), json!(a.label()));
        o.insert("port".into(), json!(a.port()));
        o.insert("watch_path".into(), json!(a.watch_path()));
        o.insert(
            "has_secret".into(),
            json!(settings::has_secret(home, &a.id)),
        );
        o.insert("problems".into(), json!(a.problems()));
        o.insert(
            "status".into(),
            statuses
                .get(&a.id)
                .cloned()
                .unwrap_or_else(|| json!({"state": "starting"})),
        );
    }
    v
}

/// `changes` over the account (the id stays); what's wrong with them.
fn apply(a: &Account, changes: &Map<String, Value>) -> Done<Account> {
    let mut v = serde_json::to_value(a).map_err(|e| Failure::server(e.to_string()))?;
    if let Some(o) = v.as_object_mut() {
        for (k, x) in changes {
            if k == "secret" || k == "id" {
                continue;
            }
            if !o.contains_key(k) {
                return Err(Failure::bad(format!("an account has no setting {k:?}")));
            }
            o.insert(k.clone(), x.clone());
        }
    }
    serde_json::from_value(v).map_err(|e| Failure::bad(format!("the account's settings: {e}")))
}

fn secret_in(b: &Map<String, Value>) -> Done<Option<Option<String>>> {
    match b.get("secret") {
        None => Ok(None),
        Some(Value::Null) => Ok(Some(None)),
        Some(Value::String(s)) if s.is_empty() => Ok(None),
        Some(Value::String(s)) => Ok(Some(Some(s.clone()))),
        Some(_) => Err(Failure::bad("secret: the password or token, as text")),
    }
}

fn save(home: &Path, s: &MailSettings) -> Done<()> {
    settings::save(home, s)
        .map_err(|e| Failure::server(format!("can't save {}: {e}", settings::FILE)))?;
    watch::poke();
    Ok(())
}

fn keep_secret(home: &Path, id: &str, secret: Option<&str>) -> Done<()> {
    settings::set_secret(home, id, secret)
        .map_err(|e| Failure::server(format!("can't keep the password: {e}")))
}

fn the_account(s: &MailSettings, id: &str) -> Done<Account> {
    settings::find(s, id)
        .cloned()
        .ok_or_else(|| Failure::missing(format!("no email account {id:?}")))
}

pub(crate) fn inbox_id(id: &str) -> Done<i64> {
    id.trim()
        .parse::<i64>()
        .ok()
        .filter(|n| *n > 0)
        .ok_or_else(|| Failure::bad(format!("{id:?} isn't a message in the Inbox")))
}

/// What went wrong, as an answer.
fn told(e: fusion_config::PyError) -> Failure {
    match e.kind {
        "KeyError" => Failure::missing(e.message),
        "ValueError" => Failure::bad(e.message),
        _ => Failure::server(e.message),
    }
}

fn answer(api: &Arc<Api>, route: &str, req: &Request) -> Done<Value> {
    let home = fusion_reads::api::home(api);
    let id = req.param("id").to_string();
    match route {
        "GET /api/mail" => {
            let s = settings::load(&home);
            let statuses = watch::statuses();
            Ok(json!({
                "accounts": s.accounts.iter().map(|a| shown(&home, a, &statuses)).collect::<Vec<_>>(),
                "kinds": settings::KINDS,
                "secret_store": fusion_config::vault::active(&home),
            }))
        }
        "POST /api/mail/accounts" => {
            let b = body(req)?;
            let mut s = settings::load(&home);
            // (typed again, after a wrong password or server: the same account, put right)
            let known = s.accounts.iter().position(|a| {
                b.get("id").is_none()
                    && b.get("user").and_then(Value::as_str).is_some_and(|u| {
                        a.user.trim().eq_ignore_ascii_case(u.trim()) && u.contains('@')
                    })
            });
            if let Some(k) = known {
                let was = s.accounts[k].clone();
                let mut a = apply(&was, &b)?;
                // (a server that's named without its port has the usual one)
                if b.get("port").is_none() && a.host != was.host {
                    a.port = 0;
                }
                let problems = a.problems();
                if !problems.is_empty() {
                    return Err(Failure::bad(problems.join("; ")));
                }
                let secret = secret_in(&b)?.flatten();
                let test = secret.as_deref().map(|p| {
                    watch::test(&a, p).unwrap_or_else(|e| json!({"ok": false, "error": e}))
                });
                if let Some(p) = &secret {
                    keep_secret(&home, &a.id, Some(p))?;
                }
                s.accounts[k] = a.clone();
                save(&home, &s)?;
                return Ok(
                    json!({"account": shown(&home, &a, &watch::statuses()), "test": test, "known": true}),
                );
            }
            let taken: Vec<String> = s.accounts.iter().map(|a| a.id.clone()).collect();
            let mut a = apply(&Account::default(), &b)?;
            a.id = match b.get("id").and_then(Value::as_str).map(str::trim) {
                Some(i) if !i.is_empty() => {
                    if taken.iter().any(|t| t == i) {
                        return Err(Failure::bad(format!("there's an account {i:?} already")));
                    }
                    i.to_string()
                }
                _ => settings::new_id(&a.user, &a.host, &taken),
            };
            if a.user.trim().is_empty() && !a.host.trim().is_empty() {
                return Err(Failure::bad(
                    "give the account's user name (usually the email address)",
                ));
            }
            let problems = a.problems();
            if !problems.is_empty() {
                return Err(Failure::bad(problems.join("; ")));
            }
            let secret = secret_in(&b)?.flatten();
            let test = secret.as_deref().map(|p| match watch::test(&a, p) {
                Ok(v) => v,
                Err(e) => json!({"ok": false, "error": e}),
            });
            if let Some(p) = &secret {
                keep_secret(&home, &a.id, Some(p))?;
            }
            s.accounts.push(a.clone());
            save(&home, &s)?;
            Ok(json!({"account": shown(&home, &a, &watch::statuses()), "test": test}))
        }
        "POST /api/mail/signin" => {
            let b = body(req)?;
            let text = |k: &str| b.get(k).and_then(Value::as_str).unwrap_or("").trim();
            let port = b
                .get("port")
                .and_then(Value::as_u64)
                .and_then(|p| u16::try_from(p).ok())
                .filter(|p| *p > 0)
                .ok_or_else(|| Failure::bad("port: where Fusion's pages are on this computer"))?;
            let (mut app, mut key) = (
                text("client_id").to_string(),
                text("client_secret").to_string(),
            );
            if app.is_empty() {
                // (signing in again: with the app it was made with)
                let s = settings::load(&home);
                if let Some((i, k)) = s
                    .accounts
                    .iter()
                    .filter(|a| a.user.eq_ignore_ascii_case(text("user")))
                    .find_map(|a| signin::app_of(&home, &a.id))
                {
                    (app, key) = (i, k);
                }
            }
            let url = signin::start(text("provider"), &app, &key, text("user"), port)
                .map_err(Failure::bad)?;
            Ok(json!({"url": url}))
        }
        "POST /api/mail/signin/done" => {
            let b = body(req)?;
            let text = |k: &str| b.get(k).and_then(Value::as_str).unwrap_or("").trim();
            let done = signin::finish(text("state"), text("code")).map_err(Failure::bad)?;
            let mut s = settings::load(&home);
            let known = s
                .accounts
                .iter()
                .position(|a| a.user.eq_ignore_ascii_case(&done.user));
            let at = known.unwrap_or_else(|| {
                let taken: Vec<String> = s.accounts.iter().map(|a| a.id.clone()).collect();
                s.accounts.push(Account {
                    id: settings::new_id(&done.user, done.provider.imap, &taken),
                    user: done.user.clone(),
                    // (someone who signs in here means to read their mail here)
                    whole: true,
                    ..Account::default()
                });
                s.accounts.len() - 1
            });
            let a = &mut s.accounts[at];
            a.auth = "oauth2".into();
            a.host = done.provider.imap.into();
            (a.port, a.tls) = (0, "implicit".into());
            a.smtp = done.provider.smtp.into();
            let a = a.clone();
            keep_secret(&home, &a.id, Some(&done.secret))?;
            done.use_for(&home, &a.id);
            save(&home, &s)?;
            let test = settings::secret(&home, &a.id)
                .map(|p| watch::test(&a, &p).unwrap_or_else(|e| json!({"ok": false, "error": e})));
            Ok(json!({"account": shown(&home, &a, &watch::statuses()), "test": test}))
        }
        "PUT /api/mail/accounts/{id}" => {
            let b = body(req)?;
            let mut s = settings::load(&home);
            let was = the_account(&s, &id)?;
            let a = apply(&was, &b)?;
            let problems = a.problems();
            if !problems.is_empty() {
                return Err(Failure::bad(problems.join("; ")));
            }
            let state = a.dir(&home).join("state.json");
            if (&a.host, &a.user, &a.mailbox) != (&was.host, &was.user, &was.mailbox) {
                // another mailbox: how far the last one was read says nothing about it
                if let Err(e) = std::fs::remove_file(&state)
                    && e.kind() != std::io::ErrorKind::NotFound
                {
                    return Err(Failure::server(format!(
                        "can't start on the new mailbox ({}): {e}",
                        state.display()
                    )));
                }
            } else if a.backfill && !was.backfill {
                crate::imap::WatchState::take_the_rest(&state)
                    .map_err(|e| Failure::server(format!("can't take the older mail: {e:#}")))?;
            }
            for folder in a.more_folders() {
                // (the folder of an account that's another one now starts again; the rest carry on)
                let state = a.folder_dir(&home, &folder).join("state.json");
                if (&a.host, &a.user) != (&was.host, &was.user) {
                    if let Err(e) = std::fs::remove_file(&state)
                        && e.kind() != std::io::ErrorKind::NotFound
                    {
                        return Err(Failure::server(format!(
                            "can't start on the folder {folder} ({}): {e}",
                            state.display()
                        )));
                    }
                } else if a.backfill && !was.backfill {
                    crate::imap::WatchState::take_the_rest(&state).map_err(|e| {
                        Failure::server(format!("can't take the older mail: {e:#}"))
                    })?;
                }
            }
            if let Some(secret) = secret_in(&b)? {
                signin::forget(&home, &id);
                keep_secret(&home, &id, secret.as_deref())?;
            }
            for x in s.accounts.iter_mut().filter(|x| x.id == id) {
                *x = a.clone();
            }
            save(&home, &s)?;
            Ok(json!({"account": shown(&home, &a, &watch::statuses())}))
        }
        "DELETE /api/mail/accounts/{id}" => {
            let mut s = settings::load(&home);
            the_account(&s, &id)?;
            s.accounts.retain(|a| a.id != id);
            signin::forget(&home, &id);
            keep_secret(&home, &id, None)?;
            save(&home, &s)?;
            Ok(json!({"removed": id}))
        }
        "POST /api/mail/accounts/{id}/test" => {
            let b = body(req)?;
            let s = settings::load(&home);
            let a = apply(&the_account(&s, &id)?, &b)?;
            let secret = match secret_in(&b)? {
                Some(Some(p)) => p,
                _ => settings::secret(&home, &id)
                    .ok_or_else(|| Failure::bad("give the account's password (or token) first"))?,
            };
            Ok(watch::test(&a, &secret).unwrap_or_else(|e| json!({"ok": false, "error": e})))
        }
        "POST /api/mail/accounts/{id}/look" => {
            let s = settings::load(&home);
            let a = the_account(&s, &id)?;
            let secret = settings::secret(&home, &id)
                .ok_or_else(|| Failure::bad("give the account's password (or token) first"))?;
            watch::look_now(api, &a, &secret).map_err(|e| Failure {
                status: 502,
                message: e,
            })
        }
        "POST /api/mail/accounts/{id}/folders" => {
            let a = the_account(&settings::load(&home), &id)?;
            let secret = settings::secret(&home, &id)
                .ok_or_else(|| Failure::bad("give the account's password (or token) first"))?;
            watch::folders(&a, &secret).map_err(|e| Failure {
                status: 502,
                message: e,
            })
        }
        "GET /api/mail/people" => {
            let st = api.store().map_err(|e| Failure::server(e.message))?;
            let person = req.q("person").and_then(|p| p.parse::<i64>().ok());
            let limit = req
                .q("limit")
                .and_then(|l| l.parse::<i64>().ok())
                .unwrap_or(200);
            let rows = people::list(&st, req.q("q"), person, limit)
                .map_err(|e| Failure::server(e.message))?;
            Ok(json!({"addresses": rows}))
        }
        "PUT /api/mail/people" => {
            let b = body(req)?;
            let address = b
                .get("address")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| s.contains('@'))
                .ok_or_else(|| Failure::bad("address: the email address"))?;
            let person = match b.get("person") {
                Some(Value::String(n)) => Some(n.as_str()),
                Some(Value::Null) | None => None,
                Some(_) => return Err(Failure::bad("person: the person's name, or null")),
            };
            let st = api.store().map_err(|e| Failure::server(e.message))?;
            people::link(&st, address, person).map_err(|e| match e.kind {
                "KeyError" => Failure::missing(e.message),
                "ValueError" => Failure::bad(e.message),
                _ => Failure::server(e.message),
            })
        }
        "GET /api/mail/inbox" => {
            let st = api.store().map_err(|e| Failure::server(e.message))?;
            let show = inbox::Show::parse(req.q("show")).map_err(Failure::bad)?;
            inbox::backfill(&st, 500).map_err(|e| Failure::server(e.message))?;
            let num = |k: &str, d: i64| req.q(k).and_then(|v| v.parse::<i64>().ok()).unwrap_or(d);
            inbox::list(
                &st,
                &inbox::Asked {
                    show,
                    q: req.q("q"),
                    account: req.q("account"),
                    resource: req
                        .q("resource")
                        .map(|r| r.trim_start_matches('x'))
                        .and_then(|r| r.parse::<i64>().ok()),
                    threads: matches!(req.q("threads"), Some("1" | "true")),
                    offset: num("offset", 0),
                    limit: num("limit", 50),
                },
            )
            .map_err(|e| Failure::server(e.message))
        }
        "GET /api/mail/inbox/{id}" => {
            let st = api.store().map_err(|e| Failure::server(e.message))?;
            inbox::get(&st, inbox_id(&id)?).map_err(|e| match e.kind {
                "KeyError" => Failure::missing(e.message),
                _ => Failure::server(e.message),
            })
        }
        "GET /api/mail/inbox/{id}/thread" => {
            let st = api.store().map_err(|e| Failure::server(e.message))?;
            inbox::thread(&st, inbox_id(&id)?).map_err(|e| match e.kind {
                "KeyError" => Failure::missing(e.message),
                _ => Failure::server(e.message),
            })
        }
        "POST /api/mail/inbox/{id}/import" => {
            let b = body(req)?;
            let n = inbox_id(&id)?;
            let rid = watch::import(api, n).map_err(|e| {
                if e.starts_with("no message") {
                    Failure::missing(e)
                } else {
                    Failure::server(e)
                }
            })?;
            let st = api.store().map_err(|e| Failure::server(e.message))?;
            if let Some(Value::Array(names)) = b.get("people") {
                let names: Vec<String> = names
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect();
                fusion_resources::people::set(
                    &st,
                    fusion_resources::Ref::Resource(rid),
                    &names,
                    "you",
                )
                .map_err(|e| Failure::bad(e.message))?;
            }
            inbox::get(&st, n).map_err(|e| Failure::server(e.message))
        }
        "POST /api/mail/inbox/{id}/leave" => {
            let undo = body(req)?.get("undo").and_then(Value::as_bool) == Some(true);
            let st = api.store().map_err(|e| Failure::server(e.message))?;
            inbox::leave_out(&st, inbox_id(&id)?, !undo).map_err(|e| match e.kind {
                "KeyError" => Failure::missing(e.message),
                _ => Failure::server(e.message),
            })?;
            Ok(json!({"left_out": !undo}))
        }
        "PUT /api/mail/inbox/{id}/important" => {
            let b = body(req)?;
            let yes = b
                .get("important")
                .and_then(Value::as_bool)
                .ok_or_else(|| Failure::bad("important: true or false"))?;
            let sender = b.get("sender").and_then(Value::as_bool) == Some(true);
            important::mark(api, inbox_id(&id)?, yes, sender).map_err(told)
        }
        "GET /api/mail/important" => important::shown(api).map_err(told),
        "PUT /api/mail/important" => important::put(api, &body(req)?).map_err(told),
        _ => Err(Failure::missing(format!("no route {route}"))),
    }
}
