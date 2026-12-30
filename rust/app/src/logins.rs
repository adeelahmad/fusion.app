//! Logins from the person's own password manager (`/api/logins…`, ADR-217): connecting one, unlocking and locking it,
//! what's waiting for a yes, what may be used without asking, and what was used. No answer here has a password in it,
//! and none of it answers anywhere but on this computer: not through the tunnel, a phone or the mesh.
//!
//! An AI has two of these (`fusion_actions::never` refuses the rest, and so does [`here`]): [`point`], which gives it a
//! login's pointer to put into a step, and [`lock`]. It never gets a password, and can't unlock or say yes.
//!
//! What signs in calls [`shared`]`().fill(…)`, the only way a password gets out (fusion-logins).

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path as UrlPath, Query, State};
use axum::http::{HeaderMap, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use fusion_logins::{Answer, Ask, Logins, Manager, Needs, Secret, bitwarden, onepassword, program};
use pycompat::{Dict, Py};
use serde_json::{Value, json};
use zeroize::Zeroize;

use crate::added;
use crate::ask::AskState;
use crate::calendar::aside;
use crate::guard::{Guard, LOCAL_HOSTS, fail, host_of};
use crate::original::Original;

pub const ROUTES: [&str; 13] = [
    "GET /api/logins",
    "GET /api/logins/point",
    "GET /api/logins/state",
    "GET /api/logins/files",
    "POST /api/logins/managers",
    "DELETE /api/logins/managers/{id}",
    "POST /api/logins/managers/{id}/unlock",
    "POST /api/logins/lock",
    "POST /api/logins/asks/{id}",
    "DELETE /api/logins/allowed/{id}",
    "DELETE /api/logins/used",
    "PUT /api/logins/settings",
    "GET /api/logins/asks",
];

pub const PAGE: &str = "/settings/passwords";
/// How often the locks are looked at.
const EVERY: Duration = Duration::from_secs(10);
/// Uses shown.
const SHOWN: usize = 100;
/// Logins given to a search.
const MOST: usize = 50;

static ONE: OnceLock<Arc<Logins>> = OnceLock::new();

/// This archive's password managers. The locks are looked at from the first call on.
pub fn shared() -> Arc<Logins> {
    ONE.get_or_init(|| {
        let l = Arc::new(Logins::new(&fusion_reads::api::home(&added::api())));
        l.on_ask(tell);
        let mine = l.clone();
        let started = std::thread::Builder::new()
            .name("logins-lock".into())
            .spawn(move || {
                loop {
                    std::thread::sleep(EVERY);
                    if fusion_reads::rest::state().is_some() {
                        mine.lock_all();
                    } else {
                        mine.tick(EVERY);
                    }
                }
            });
        if let Err(e) = started {
            // (no clock, no lock: then nothing may be opened for long, so say it loudly)
            fusion_reads::logs::warning(&format!("logins: nothing locks by itself: {e}"));
        }
        l
    })
    .clone()
}

/// Locks everything as Fusion ends, so Bitwarden's program is locked too.
pub fn ended() {
    if let Some(l) = ONE.get() {
        l.lock_all();
    }
}

/// Something waits for the person: the notice opens the page where they answer.
fn tell(a: &Ask) {
    let Some(n) = fusion_reads::notify::get(&added::api()) else {
        return;
    };
    let (title, body) = match a.needs {
        Needs::Unlock => (
            format!("Unlock {}?", a.manager_name),
            format!("{} wants to sign in at {}", a.asker_name, a.place),
        ),
        Needs::Allow => (
            format!("Let {} sign in?", a.asker_name),
            format!(
                "With {} at {}. Answer on this computer.",
                a.login_name, a.place
            ),
        ),
    };
    let render = move |_: i64, _: &Dict| (title.clone(), body.clone(), Some(PAGE.to_string()));
    let mut data = Dict::new();
    data.insert(Py::Str("login".into()), Py::Int(a.id.into()));
    n.add(
        "login",
        &format!("login:{}", a.id),
        &render,
        data,
        fusion_reads::notify::More {
            level: Some("both".into()),
            ..fusion_reads::notify::More::default()
        },
    );
}

/// [`near`], and the person themselves: an AI's calls say what they are.
fn here(guard: &Guard, m: &Method, h: &HeaderMap) -> Result<(), Response> {
    near(guard, m, h)?;
    if h.contains_key("x-fusion-agent") {
        return Err(fail(
            StatusCode::FORBIDDEN,
            "Password managers are the person's own to open and allow, on Settings › Passwords.",
        ));
    }
    Ok(())
}

/// Signed in, and at this computer: not through the tunnel or a phone (they say so), nor from another device on the
/// network or the mesh (the address they opened isn't this computer's own).
fn near(guard: &Guard, m: &Method, h: &HeaderMap) -> Result<(), Response> {
    guard.check(m, h).map_err(IntoResponse::into_response)?;
    let local = |name: &str| {
        h.get(name)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| LOCAL_HOSTS.contains(&host_of(v).as_str()))
    };
    let host = local(header::HOST.as_str());
    let first = !h.contains_key("x-forwarded-host") || local("x-forwarded-host");
    if h.contains_key("x-fusion-via") || !host || !first {
        return Err(fail(
            StatusCode::FORBIDDEN,
            "Passwords are only for the computer Fusion runs on. Open this page there.",
        ));
    }
    Ok(())
}

pub fn router(state: AskState) -> Router<Original> {
    Router::new()
        .route("/api/logins", get(find))
        .route("/api/logins/point", get(point))
        .route("/api/logins/state", get(all))
        .route("/api/logins/files", get(files))
        .route("/api/logins/managers", post(connect))
        .route("/api/logins/managers/{id}", delete(remove))
        .route("/api/logins/managers/{id}/unlock", post(unlock))
        .route("/api/logins/lock", post(lock))
        .route("/api/logins/asks", get(asks))
        .route("/api/logins/asks/{id}", post(answer))
        .route("/api/logins/allowed/{id}", delete(disallow))
        .route("/api/logins/used", delete(clear))
        .route("/api/logins/settings", put(settings))
        .with_state(state)
}

#[derive(serde::Deserialize)]
struct Find {
    q: Option<String>,
    site: Option<String>,
}

/// `GET /api/logins/point?q&site`: a login for an AI to point to in a step: `{logins: [{login, name, sites, manager,
/// code}], locked}`. Asked for by name or site, a few at a time, and with no user names: which one it is shows on the
/// question the person gets when it's used.
async fn point(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    Query(q): Query<Find>,
) -> Response {
    if let Err(r) = near(&s.guard, &m, &h) {
        return r;
    }
    aside(move || pointed(&shared(), q.q.as_deref(), q.site.as_deref())).await
}

/// Logins given to an AI at once.
const FEW: usize = 10;

fn pointed(l: &Logins, q: Option<&str>, site: Option<&str>) -> Result<Value, String> {
    let q = q.map(str::trim).unwrap_or_default();
    let site = site.map(str::trim).filter(|s| !s.is_empty());
    if q.chars().count() < 2 && site.is_none() {
        return Err("q: the login's name (two letters or more), or site: where it's for".into());
    }
    // (found by its name or site only: a match on a user name would give that away)
    let words: Vec<String> = q.split_whitespace().map(str::to_lowercase).collect();
    let logins: Vec<Value> = l
        .find("", site, usize::MAX)?
        .iter()
        .filter(|(_, x)| {
            let hosts = x.sites.iter().map(|s| s.host.as_str());
            let text = std::iter::once(x.name.as_str()).chain(hosts).collect::<Vec<_>>();
            let text = text.join(" ").to_lowercase();
            words.iter().all(|w| text.contains(w))
        })
        .take(FEW)
        .map(|(m, x)| {
            json!({"login": format!("login:{}/{}", m.id, x.id), "name": x.name, "manager": called(m),
                   "sites": x.sites.iter().map(|s| &s.host).collect::<Vec<_>>(), "code": x.has_code})
        })
        .collect();
    let locked: Vec<String> = l
        .managers()?
        .iter()
        .filter(|m| !l.is_open(&m.id))
        .map(called)
        .collect();
    let mut v = json!({"logins": logins, "locked": locked});
    if !locked.is_empty() {
        v["say"] = json!(
            "These are locked, so nothing in them was looked at. Only the person can unlock them, on Settings › Passwords."
        );
    }
    Ok(v)
}

/// A manager as an AI hears of it: `Bitwarden`, without whose account it is.
fn called(m: &Manager) -> String {
    match m.kind.as_str() {
        "keepass" => m.name.clone(),
        _ => m.name.split(" (").next().unwrap_or_default().to_string(),
    }
}

/// The names of the managers that are locked now.
fn locked(l: &Logins) -> Result<Vec<String>, String> {
    Ok(l.managers()?
        .into_iter()
        .filter(|m| !l.is_open(&m.id))
        .map(|m| m.name)
        .collect())
}

/// `GET /api/logins?q&site`: `{logins, locked}`: names, user names and sites, and which managers have to be unlocked
/// to be looked in.
async fn find(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    Query(q): Query<Find>,
) -> Response {
    if let Err(r) = here(&s.guard, &m, &h) {
        return r;
    }
    aside(move || {
        let l = shared();
        let got = l.find(q.q.as_deref().unwrap_or_default(), q.site.as_deref(), MOST)?;
        let logins: Vec<Value> = got
            .iter()
            .map(|(m, x)| {
                json!({"at": format!("login:{}/{}", m.id, x.id), "manager": m.name, "name": x.name, "user": x.user,
                       "sites": x.sites.iter().map(|s| &s.host).collect::<Vec<_>>(), "password": x.has_password,
                       "code": x.has_code, "asks": x.asks_each_time})
            })
            .collect();
        Ok(json!({"logins": logins, "locked": locked(&l)?}))
    })
    .await
}

fn state_of(l: &Logins) -> Result<Value, String> {
    let managers: Vec<Value> = l
        .managers()?
        .into_iter()
        .map(|m| {
            json!({"id": m.id, "kind": m.kind, "name": m.name, "path": m.path, "key_file": m.key_file,
                   "open": l.is_open(&m.id)})
        })
        .collect();
    Ok(json!({
        "managers": managers, "asks": l.asks(), "allowed": l.allowed()?, "used": l.used(SHOWN)?,
        "minutes": l.minutes(), "most_minutes": fusion_logins::MOST_MINUTES,
        "found": {"bitwarden": program::found(bitwarden::PROGRAM), "1password": program::found(onepassword::PROGRAM)},
    }))
}

/// `GET /api/logins/state`: everything the page shows.
async fn all(State(s): State<AskState>, m: Method, h: HeaderMap) -> Response {
    if let Err(r) = here(&s.guard, &m, &h) {
        return r;
    }
    aside(|| state_of(&shared())).await
}

/// `GET /api/logins/asks`: only what waits, for the page to look at every few seconds.
async fn asks(State(s): State<AskState>, m: Method, h: HeaderMap) -> Response {
    if let Err(r) = here(&s.guard, &m, &h) {
        return r;
    }
    aside(|| Ok(json!({"asks": shared().asks()}))).await
}

/// KeePass files in the folders people keep theirs in, not deep and not for long.
fn keepass_files(home: &Path) -> Vec<PathBuf> {
    let end = std::time::Instant::now() + Duration::from_secs(5);
    let mut out = Vec::new();
    let mut folders = vec![(home.to_path_buf(), 0)];
    while let Some((dir, deep)) = folders.pop() {
        if std::time::Instant::now() > end || out.len() >= 20 {
            break;
        }
        for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            // (a link isn't followed, and what's hidden or an app's own is left alone)
            let Ok(t) = e.file_type() else { continue };
            if t.is_dir() && deep < 3 && !name.starts_with('.') && name != "node_modules" {
                if deep > 0 || !matches!(name.as_str(), "Library" | "AppData" | "Applications") {
                    folders.push((e.path(), deep + 1));
                }
            } else if t.is_file() && name.to_lowercase().ends_with(".kdbx") {
                out.push(e.path());
            }
        }
    }
    out.sort();
    out
}

/// `GET /api/logins/files`: KeePass files found on this computer, when the person presses Look for it.
async fn files(State(s): State<AskState>, m: Method, h: HeaderMap) -> Response {
    if let Err(r) = here(&s.guard, &m, &h) {
        return r;
    }
    aside(|| {
        let home = std::env::home_dir().ok_or("This computer didn't say where your files are.")?;
        Ok(json!({"files": keepass_files(&home)}))
    })
    .await
}

#[derive(serde::Deserialize)]
struct Connect {
    kind: String,
    #[serde(default)]
    path: String,
    #[serde(default)]
    key_file: String,
    account: Option<String>,
}

/// A path as people type or paste it: `~/…`, or in quotes.
fn typed(path: &str) -> PathBuf {
    let p = path.trim().trim_matches(['"', '\'']);
    match (p.strip_prefix("~/"), std::env::home_dir()) {
        (Some(rest), Some(home)) => home.join(rest),
        _ => PathBuf::from(p),
    }
}

/// `POST /api/logins/managers` `{kind, path, key_file, account}`: connects one. With several 1Password accounts and
/// none named: `{accounts}`, to pick from.
async fn connect(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    axum::Json(b): axum::Json<Connect>,
) -> Response {
    if let Err(r) = here(&s.guard, &m, &h) {
        return r;
    }
    aside(move || {
        let l = shared();
        let at = typed(&b.path);
        let made = match b.kind.as_str() {
            "keepass" => {
                let key = (!b.key_file.trim().is_empty()).then(|| typed(&b.key_file));
                l.add_keepass(&at, key.as_deref())?
            }
            "bitwarden" => l.add_bitwarden(&at)?,
            "1password" => {
                if b.account.is_none() {
                    program::safe(&at)?;
                    let all = onepassword::accounts(&at)?;
                    if all.len() > 1 {
                        return Ok(json!({"accounts": all}));
                    }
                }
                l.add_onepassword(&at, b.account.as_deref())?
            }
            _ => return Err("kind: keepass, bitwarden or 1password".into()),
        };
        let mut v = state_of(&l)?;
        v["added"] = json!(made.id);
        Ok(v)
    })
    .await
}

async fn remove(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    UrlPath(id): UrlPath<String>,
) -> Response {
    if let Err(r) = here(&s.guard, &m, &h) {
        return r;
    }
    aside(move || {
        shared().remove(&id)?;
        state_of(&shared())
    })
    .await
}

#[derive(serde::Deserialize)]
struct Master {
    #[serde(default)]
    master: zeroize::Zeroizing<String>,
}

/// The master password out of a request, and the request's own bytes wiped.
fn master(body: Bytes) -> Option<Secret> {
    let got = serde_json::from_slice::<Master>(&body).ok();
    if let Ok(mut b) = body.try_into_mut() {
        b.as_mut().zeroize();
    }
    let mut m = got?.master;
    Some(Secret::new(std::mem::take(&mut *m)))
}

/// `POST /api/logins/managers/{id}/unlock` `{master}`; 1Password asks for its own.
async fn unlock(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    UrlPath(id): UrlPath<String>,
    body: Bytes,
) -> Response {
    if let Err(r) = here(&s.guard, &m, &h) {
        return r;
    }
    let Some(master) = master(body) else {
        return fail(StatusCode::BAD_REQUEST, "master: your master password");
    };
    if fusion_reads::rest::state().is_some() {
        return fail(
            StatusCode::BAD_REQUEST,
            "Fusion is paused, and passwords stay locked while it is. Resume it first.",
        );
    }
    aside(move || {
        let n = shared().unlock(&id, &master)?;
        let mut v = state_of(&shared())?;
        v["logins"] = json!(n);
        Ok(v)
    })
    .await
}

/// `POST /api/logins/lock` `{id?}`: one, or all. An AI may too, and is told only that they're locked.
async fn lock(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    axum::Json(b): axum::Json<Value>,
) -> Response {
    if let Err(r) = near(&s.guard, &m, &h) {
        return r;
    }
    let agent = h.contains_key("x-fusion-agent");
    aside(move || {
        match b["id"].as_str() {
            Some(id) => shared().lock(id),
            None => shared().lock_all(),
        }
        if agent {
            return Ok(json!({"locked": true}));
        }
        state_of(&shared())
    })
    .await
}

/// `POST /api/logins/asks/{id}` `{answer: once|always|no}`.
async fn answer(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    UrlPath(id): UrlPath<u64>,
    axum::Json(b): axum::Json<Value>,
) -> Response {
    if let Err(r) = here(&s.guard, &m, &h) {
        return r;
    }
    aside(move || {
        let a = match b["answer"].as_str() {
            Some("once") => Answer::Once,
            Some("always") => Answer::Always,
            Some("no") => Answer::No,
            _ => return Err("answer: once, always or no".into()),
        };
        shared().answer(id, a)?;
        state_of(&shared())
    })
    .await
}

async fn disallow(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    UrlPath(id): UrlPath<i64>,
) -> Response {
    if let Err(r) = here(&s.guard, &m, &h) {
        return r;
    }
    aside(move || {
        shared().disallow(id)?;
        state_of(&shared())
    })
    .await
}

async fn clear(State(s): State<AskState>, m: Method, h: HeaderMap) -> Response {
    if let Err(r) = here(&s.guard, &m, &h) {
        return r;
    }
    aside(|| {
        shared().clear_used()?;
        state_of(&shared())
    })
    .await
}

/// `PUT /api/logins/settings` `{minutes}`: how long one stays open unused.
async fn settings(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    axum::Json(b): axum::Json<Value>,
) -> Response {
    if let Err(r) = here(&s.guard, &m, &h) {
        return r;
    }
    aside(move || {
        let n = b["minutes"]
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .ok_or("minutes: a number")?;
        shared().set_minutes(n)?;
        state_of(&shared())
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_master_password_is_read_and_wiped() {
        let m = master(Bytes::from(br#"{"master":"open sesame"}"#.to_vec()));
        assert!(m.is_some_and(|s| !s.is_empty()));
        assert!(master(Bytes::from_static(b"{}")).is_some_and(|s| s.is_empty()));
        assert!(master(Bytes::from_static(b"nonsense")).is_none());
    }

    #[test]
    fn an_ai_asks_by_name_or_site() {
        let dir = std::env::temp_dir().join(format!("fusion-point-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let l = Logins::new(&dir);
        assert!(pointed(&l, None, None).is_err());
        assert!(pointed(&l, Some(" a "), Some(" ")).is_err());
        let v = pointed(&l, Some("bakery"), None).unwrap();
        assert_eq!(v, json!({"logins": [], "locked": []}));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_path_as_people_paste_it() {
        assert_eq!(typed(" \"/x/Home.kdbx\" "), PathBuf::from("/x/Home.kdbx"));
        assert!(typed("~/Home.kdbx").is_absolute());
    }

    #[test]
    fn only_on_this_computer() {
        let dir = std::env::temp_dir().join(format!("fusion-logins-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("web.token"), "tok").unwrap();
        // (listening beyond this computer, where the guard itself takes any Host)
        let guard = Guard::new("0.0.0.0", &dir);
        let of = |pairs: &[(&'static str, &str)]| {
            let mut h = HeaderMap::new();
            h.insert("authorization", "Bearer tok".parse().unwrap());
            for (k, v) in pairs {
                h.insert(*k, v.parse().unwrap());
            }
            here(&guard, &Method::GET, &h).map_err(|r| r.status())
        };
        let no = Err(StatusCode::FORBIDDEN);
        assert_eq!(of(&[("host", "localhost:8767")]), Ok(()));
        assert_eq!(
            of(&[
                ("host", "127.0.0.1:1"),
                ("x-forwarded-host", "localhost:8766")
            ]),
            Ok(())
        );
        assert_eq!(of(&[("host", "localhost"), ("x-fusion-via", "tunnel")]), no);
        assert_eq!(
            of(&[
                ("host", "localhost"),
                ("x-forwarded-host", "192.168.1.7:8766")
            ]),
            no
        );
        assert_eq!(of(&[("host", "192.168.1.7:8767")]), no);
        assert_eq!(of(&[]), no);
        // (an AI's call is refused here, and let through to what it may have)
        assert_eq!(
            of(&[("host", "127.0.0.1"), ("x-fusion-agent", "assistant")]),
            no
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
