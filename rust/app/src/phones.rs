//! The iPhone and iPad app (ADR-139): pairing a phone, its own token, and the few things a paired phone may ask.
//!
//! The owner's side, behind the API's guard:
//! - `GET /api/phones`: the paired phones, the pairing under way, and the addresses a phone can reach Fusion at.
//! - `POST /api/phones/pair` (`{"name"}`, optional): a one-time code, as a link and a QR code, for 10 minutes.
//!   `DELETE /api/phones/pair` stops it.
//! - `PATCH /api/phones/{id}` (`{"name"}`, `{"clips"|"library"|"change": true|false}`): rename a phone, or what it may do:
//!   read the clipboard history (off until the owner turns it on for that phone), search and open the library, add to
//!   it and answer what's waiting. The last two are on for a phone paired from now on, off for one paired before.
//! - `DELETE /api/phones/{id}`: unpair a phone; its token stops working at once.
//!
//! The phone's side, `/phone/v1/…`, reached through the Cloudflare tunnel (the MCP server hands these calls over, as
//! webhooks') or the mesh. Every call but `pair` carries the phone's token (`Authorization: Bearer fph_…`):
//! - `POST /phone/v1/pair` (`{"code", "name", "model"}`): the code for a token, once.
//! - `GET /phone/v1/hello`: Fusion's version and its addresses now, so a phone follows them when they change.
//! - `DELETE /phone/v1/me`: the phone unpairs itself.
//! - the calls in [`PASSED`], answered by the app's own routes, each only for a phone that may: the dictionary's always,
//!   the clipboard history, the library and changes to it by the phone's own switches. Nothing else of Fusion is
//!   reachable with a phone's token.
//! - `POST /phone/v1/add?up=&from=&name=[&last=1]`: a recording, picture or file from the phone, in pieces (a tunnel takes
//!   100 MB at most in one request), kept in `<home>/from-devices/<day>/` and taken in like any other file.
//!
//! Each namespace pairs its own phones: while another one is open, a phone is told so (409), not that it's unpaired.
//!
//! Only the tokens' SHA-256 is kept, in `<home>/phones.json`.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::{Request, State};
use axum::http::{HeaderMap, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch, post};
use fusion_config::Env;
use fusion_mcp::Mcp;
use fusion_mcp::server::HookHandler;
use fusion_mcp::settings::{random_b64, write_atomic};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::guard::{Guard, fail};
use crate::original::Original;

/// Where the paired phones are kept, in Fusion's home.
pub const FILE: &str = "phones.json";
/// Where a phone's calls are.
pub const PREFIX: &str = "/phone/v1/";
/// How long a pairing code works, in seconds.
pub const LIFE: i64 = 600;
const TOKEN_PREFIX: &str = "fph_";
const MAX_PHONES: usize = 50;
/// The longest body a phone sends (a batch of dictionary entries).
const MAX_BODY: usize = 1024 * 1024;

/// What a phone must be allowed for a call.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Needs {
    /// Paired is enough: the keyboard's own calls.
    Pairing,
    Clips,
    Library,
    Change,
}

/// What a phone may ask beyond its own pairing: `(method, its path, the app's route that answers, what it needs)`. The
/// route's `{x}` is the phone's `?x=`, the rest of the query goes along (ADR-138, ADR-139, ADR-142).
pub const PASSED: [(&str, &str, &str, Needs); 26] = [
    ("GET", "changes", "/api/dictionary/changes", Needs::Pairing),
    ("POST", "push", "/api/dictionary/push", Needs::Pairing),
    ("GET", "archive", "/api/dictionary/archive", Needs::Pairing),
    ("GET", "clips", "/api/clips", Needs::Clips),
    // (one clip whole, its picture or its full text)
    ("GET", "clip", "/api/clips/{id}/content", Needs::Clips),
    ("GET", "search", "/api/search/all", Needs::Library),
    ("GET", "complete", "/api/search/complete", Needs::Library),
    ("GET", "answer", "/api/search/answer", Needs::Library),
    ("GET", "item", "/api/resources/{id}", Needs::Library),
    ("GET", "text", "/api/resources/{id}/reader", Needs::Library),
    (
        "GET",
        "frames",
        "/api/resources/{id}/frames",
        Needs::Library,
    ),
    ("GET", "file", "/api/resources/{id}/file", Needs::Library),
    (
        "GET",
        "picture",
        "/api/resources/{id}/derivatives/{did}/file",
        Needs::Library,
    ),
    // (a recording by its number: its page, and its sound or video)
    ("GET", "recording", "/api/files/{id}", Needs::Library),
    ("GET", "sound", "/media/{id}", Needs::Library),
    // (whether its video can be shown now)
    ("GET", "film", "/api/files/{id}/video", Needs::Library),
    ("GET", "voices", "/api/voices", Needs::Library),
    ("GET", "faces", "/api/faces", Needs::Library),
    ("GET", "looks", "/api/faces/suggestions", Needs::Library),
    ("GET", "person", "/api/people/{name}", Needs::Library),
    ("GET", "waiting", "/api/approvals", Needs::Library),
    ("GET", "watching", "/api/watch", Needs::Library),
    ("GET", "alerts", "/api/notifications", Needs::Library),
    (
        "POST",
        "approve",
        "/api/approvals/{id}/answer",
        Needs::Change,
    ),
    ("POST", "name", "/api/faces/name", Needs::Change),
    ("POST", "notthem", "/api/faces/reject", Needs::Change),
];
/// The phone's own way to add a file.
const ADD: &str = "add";
/// Where what phones add is kept, in Fusion's home: a folder for each day.
pub const ADDED: &str = "from-devices";
/// The longest piece of a file in one call.
const MAX_PIECE: usize = 16 * 1024 * 1024;

/// A call from a phone: its own token is the check, not the sign-in.
pub fn is_phone_call(path: &str) -> bool {
    path.strip_prefix(PREFIX).is_some_and(|p| {
        ["pair", "hello", "me", ADD].contains(&p) || PASSED.iter().any(|(_, at, ..)| *at == p)
    })
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Phone {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub model: String,
    /// The token's SHA-256.
    pub token: String,
    pub added: i64,
    #[serde(default)]
    pub seen: i64,
    /// It may read the clipboard history.
    #[serde(default)]
    pub clips: bool,
    /// It may search and open the library.
    #[serde(default)]
    pub library: bool,
    /// It may add files, name faces and answer what waits.
    #[serde(default)]
    pub change: bool,
}

impl Phone {
    fn may(&self, n: Needs) -> Result<(), &'static str> {
        match n {
            Needs::Clips if !self.clips => Err(
                "The clipboard history is off for this phone. Turn it on in Settings › iPhone and iPad.",
            ),
            Needs::Library if !self.library => Err(
                "This device can't open your library. On your computer, turn on Library for it in Settings › iPhone and iPad.",
            ),
            Needs::Change if !self.change => Err(
                "This device can look but not change anything. On your computer, turn on Add and change for it in Settings › iPhone and iPad.",
            ),
            _ => Ok(()),
        }
    }
}

#[derive(Default, Serialize, Deserialize)]
struct Saved {
    phones: Vec<Phone>,
}

struct Pairing {
    code: String,
    name: String,
    expires: i64,
    /// The phone that took the code.
    phone: Option<String>,
}

/// The paired phones and the pairing under way.
pub struct Phones {
    home: PathBuf,
    pairing: Mutex<Option<Pairing>>,
    /// Held over each read-change-write of the file.
    file: Mutex<()>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn digest(text: &str) -> String {
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Equal, in time that doesn't depend on where they differ.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0u8, |acc, (x, y)| acc | (x ^ y))
            == 0
}

fn random(bytes: usize) -> Result<String, String> {
    random_b64(bytes, base64::engine::general_purpose::URL_SAFE_NO_PAD)
}

/// A name as it's kept: one line, at most 60 characters.
fn tidy(name: &str) -> String {
    let words: Vec<&str> = name.split_whitespace().collect();
    words.join(" ").chars().take(60).collect()
}

/// What an iPhone's own player fetches by itself: it sends a cookie, not a header of ours.
const PLAYED: [&str; 2] = ["sound", "file"];
const COOKIE: &str = "fusion_phone=";
/// How many pixels a small picture has at most on a side, and how big one may be to be made small here.
const SMALL: u32 = 480;
const MAX_PICTURE: usize = 64 * 1024 * 1024;

/// The token from the player's cookie, put where the rest of the calls have it.
fn player_token(headers: &mut HeaderMap) {
    if headers.contains_key(header::AUTHORIZATION) {
        return;
    }
    let token = headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .find_map(|c| c.trim().strip_prefix(COOKIE))
        .and_then(|t| header::HeaderValue::from_str(&format!("Bearer {t}")).ok());
    if let Some(t) = token {
        headers.insert(header::AUTHORIZATION, t);
    }
}

/// A picture's answer made small, for a list on a phone; as it was when it can't be.
async fn small(r: Response) -> Response {
    let (mut head, body) = r.into_parts();
    let picture = head
        .headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.starts_with("image/"));
    let length = head
        .headers
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok()?.parse::<usize>().ok());
    if head.status != StatusCode::OK || !picture || length.is_none_or(|n| n > MAX_PICTURE) {
        return Response::from_parts(head, body);
    }
    let Ok(all) = axum::body::to_bytes(body, MAX_PICTURE).await else {
        return fail(StatusCode::BAD_GATEWAY, "This picture couldn't be read.");
    };
    let from = all.clone();
    let made = tokio::task::spawn_blocking(move || fusion_images::decode::small(&from, SMALL))
        .await
        .ok()
        .flatten();
    let Some(jpeg) = made else {
        return Response::from_parts(head, Body::from(all));
    };
    head.headers.remove(header::ETAG);
    head.headers.remove(header::ACCEPT_RANGES);
    head.headers
        .insert(header::CONTENT_LENGTH, jpeg.len().into());
    head.headers.insert(
        header::CONTENT_TYPE,
        header::HeaderValue::from_static("image/jpeg"),
    );
    Response::from_parts(head, Body::from(jpeg))
}

/// The app's address for a phone's call: the route's `{x}` filled from the query, the rest of the query after it. None:
/// one is missing.
fn address(route: &str, query: &str) -> Option<String> {
    let mut path = route.to_string();
    let mut rest = form_urlencoded::Serializer::new(String::new());
    for (k, v) in form_urlencoded::parse(query.as_bytes()) {
        let hole = format!("{{{k}}}");
        if !path.contains(&hole) {
            rest.append_pair(&k, &v);
            continue;
        }
        // (one part of a path: never a way to another)
        if v.is_empty() || v == "." || v == ".." {
            return None;
        }
        let one: String = v
            .bytes()
            .map(|b| match b {
                b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                    char::from(b).to_string()
                }
                b => format!("%{b:02X}"),
            })
            .collect();
        path = path.replacen(&hole, &one, 1);
    }
    let rest = rest.finish();
    (!path.contains('{')).then(|| {
        if rest.is_empty() {
            path
        } else {
            format!("{path}?{rest}")
        }
    })
}

/// A file's name as a phone gives it, safe as one here: no folders, nothing hidden, no control or reserved characters.
fn file_name(given: &str) -> String {
    let name: String = given
        .chars()
        .map(|c| {
            if c.is_control() || "/\\:*?\"<>|".contains(c) {
                ' '
            } else {
                c
            }
        })
        .collect();
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    let name = name.trim_matches(['.', ' ']);
    let (stem, ext) = name.rsplit_once('.').unwrap_or((name, ""));
    let stem: String = stem.chars().take(120).collect();
    let ext: String = ext.chars().take(12).collect();
    match (stem.trim_end(), ext.as_str()) {
        ("", _) => "File".into(),
        (s, "") => s.into(),
        (s, e) => format!("{s}.{e}"),
    }
}

/// `name` in `dir`, or `name 2`, `name 3`… when it's taken.
fn free_place(dir: &Path, name: &str) -> PathBuf {
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) => (s, format!(".{e}")),
        None => (name, String::new()),
    };
    (1u32..)
        .map(|n| match n {
            1 => dir.join(name),
            n => dir.join(format!("{stem} {n}{ext}")),
        })
        .find(|p| !p.exists())
        .unwrap_or_else(|| dir.join(name))
}

/// The link a phone opens: `fusion-phone://pair?c=<code>&a=<address>…`.
fn pair_link(code: &str, addresses: &[String]) -> String {
    let mut q = form_urlencoded::Serializer::new(String::new());
    q.append_pair("c", code);
    for a in addresses {
        q.append_pair("a", a);
    }
    format!("fusion-phone://pair?{}", q.finish())
}

impl Phones {
    pub fn new(home: &Path) -> Phones {
        Phones {
            home: home.to_path_buf(),
            pairing: Mutex::new(None),
            file: Mutex::new(()),
        }
    }

    /// The phones on disk. A file that can't be read is an error, never "no phones": saving would lose them.
    fn load(&self) -> Result<Vec<Phone>, String> {
        let path = self.home.join(FILE);
        match std::fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str::<Saved>(&text)
                .map(|s| s.phones)
                .map_err(|e| format!("{}: {e}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }

    fn save(&self, phones: Vec<Phone>) -> Result<(), String> {
        let text =
            serde_json::to_string_pretty(&Saved { phones }).map_err(|e| format!("{FILE}: {e}"))?;
        write_atomic(&self.home.join(FILE), &text, true)
    }

    fn change<T>(&self, f: impl FnOnce(&mut Vec<Phone>) -> Result<T, String>) -> Result<T, String> {
        let _held = lock(&self.file);
        let mut phones = self.load()?;
        let out = f(&mut phones)?;
        self.save(phones)?;
        Ok(out)
    }

    /// A new code; one that was still waiting stops.
    pub fn start(&self, name: &str, now: i64) -> Result<(), String> {
        let code = random(16)?;
        *lock(&self.pairing) = Some(Pairing {
            code,
            name: tidy(name),
            expires: now + LIFE,
            phone: None,
        });
        Ok(())
    }

    pub fn cancel(&self) {
        *lock(&self.pairing) = None;
    }

    /// The code for a token: `(phone, token)`. The code works once.
    pub fn pair(
        &self,
        code: &str,
        name: &str,
        model: &str,
        now: i64,
    ) -> Result<(Phone, String), String> {
        // held to the end: two phones with one code can't both get in
        let mut pairing = lock(&self.pairing);
        let p = pairing
            .as_mut()
            .filter(|p| p.phone.is_none() && now < p.expires && same(&p.code, code))
            .ok_or("This code isn't valid any more. In Fusion, open Settings › iPhone and iPad and press Pair a device for a new one.")?;
        let token = format!("{TOKEN_PREFIX}{}", random(32)?);
        let given = tidy(name);
        let phone = Phone {
            id: random(9)?,
            name: [p.name.clone(), given, "iPhone".to_string()]
                .into_iter()
                .find(|n| !n.is_empty())
                .unwrap_or_default(),
            model: tidy(model),
            token: digest(&token),
            added: now,
            seen: now,
            clips: false,
            library: true,
            change: true,
        };
        self.change(|phones| {
            if phones.len() >= MAX_PHONES {
                return Err(format!(
                    "{MAX_PHONES} phones are paired already. Unpair one in Settings › iPhone and iPad."
                ));
            }
            phones.push(phone.clone());
            Ok(())
        })?;
        p.phone = Some(phone.id.clone());
        Ok((phone, token))
    }

    /// Whose token a request carries. Noted as seen, at most once a minute.
    pub fn who(&self, headers: &HeaderMap, now: i64) -> Option<Phone> {
        let d = digest(&Self::token(headers)?);
        let phone = self.load().ok()?.into_iter().find(|p| same(&p.token, &d))?;
        if now - phone.seen >= 60 {
            let id = phone.id.clone();
            let _ = self.change(|phones| {
                if let Some(p) = phones.iter_mut().find(|p| p.id == id) {
                    p.seen = now;
                }
                Ok(())
            });
        }
        Some(phone)
    }

    /// The namespace a phone's token belongs to, when it isn't this one: what it's called.
    pub fn elsewhere(&self, headers: &HeaderMap, root: &Path) -> Option<String> {
        let spaces = fusion_config::namespaces::Registry::load(root).ok()?;
        spaces.spaces().iter().find_map(|s| {
            let home = fusion_config::namespaces::home_in(root, &s.id);
            (home != self.home && Phones::new(&home).is_paired(headers)).then(|| s.name.clone())
        })
    }

    fn token(headers: &HeaderMap) -> Option<String> {
        headers
            .get(header::AUTHORIZATION)?
            .to_str()
            .ok()?
            .strip_prefix("Bearer ")
            .map(|t| t.trim().to_string())
            .filter(|t| t.starts_with(TOKEN_PREFIX))
    }

    fn is_paired(&self, headers: &HeaderMap) -> bool {
        Self::token(headers).is_some_and(|t| {
            let d = digest(&t);
            self.load()
                .is_ok_and(|l| l.iter().any(|p| same(&p.token, &d)))
        })
    }

    /// A piece of a file from a phone, at `from`. None: more is to come; else where the whole file is now.
    fn keep(
        &self,
        phone: &Phone,
        up: &str,
        from: u64,
        name: &str,
        last: bool,
        piece: &[u8],
    ) -> Result<Option<PathBuf>, (StatusCode, String)> {
        use std::io::{Seek, Write};
        let lost = |p: &Path, e: std::io::Error| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("{}: {e}", p.display()),
            )
        };
        if up.is_empty() || up.len() > 64 || !up.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return Err((StatusCode::BAD_REQUEST, "up: letters and digits".into()));
        }
        let parts = self.home.join(ADDED).join(".parts");
        std::fs::create_dir_all(&parts).map_err(|e| lost(&parts, e))?;
        let part = parts.join(digest(&format!("{} {up}", phone.id)));
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(false)
            .open(&part)
            .map_err(|e| lost(&part, e))?;
        let have = f.metadata().map_err(|e| lost(&part, e))?.len();
        if from > have {
            return Err((
                StatusCode::CONFLICT,
                "A piece of this file is missing. Send it again.".into(),
            ));
        }
        // (a piece sent twice, because its answer was lost, takes the same place)
        f.set_len(from).map_err(|e| lost(&part, e))?;
        f.seek(std::io::SeekFrom::Start(from))
            .map_err(|e| lost(&part, e))?;
        f.write_all(piece).map_err(|e| lost(&part, e))?;
        if !last {
            return Ok(None);
        }
        f.sync_all().map_err(|e| lost(&part, e))?;
        drop(f);
        let (day, _) = fusion_server::capture::file_name(std::time::SystemTime::now(), "x");
        let dir = self.home.join(ADDED).join(day);
        std::fs::create_dir_all(&dir).map_err(|e| lost(&dir, e))?;
        // one at a time from here: two files with one name can't take the same place
        let _held = lock(&self.file);
        let to = free_place(&dir, &file_name(name));
        std::fs::rename(&part, &to).map_err(|e| lost(&to, e))?;
        Ok(Some(to))
    }

    /// Rename it, or change what it may do. False: there's no such phone.
    pub fn edit(&self, id: &str, v: &Value) -> Result<bool, String> {
        let name = match &v["name"] {
            Value::Null => None,
            Value::String(n) if !tidy(n).is_empty() => Some(tidy(n)),
            _ => return Err("name: some text".into()),
        };
        let switch = |k: &str| match &v[k] {
            Value::Null => Ok(None),
            Value::Bool(b) => Ok(Some(*b)),
            _ => Err(format!("{k}: true or false")),
        };
        let (clips, library, change) = (switch("clips")?, switch("library")?, switch("change")?);
        self.change(|phones| {
            let Some(p) = phones.iter_mut().find(|p| p.id == id) else {
                return Ok(false);
            };
            if let Some(n) = name {
                p.name = n;
            }
            p.clips = clips.unwrap_or(p.clips);
            p.library = library.unwrap_or(p.library);
            p.change = change.unwrap_or(p.change);
            Ok(true)
        })
    }

    /// Unpair. False: there's no such phone.
    pub fn remove(&self, id: &str) -> Result<bool, String> {
        self.change(|phones| {
            let before = phones.len();
            phones.retain(|p| p.id != id);
            Ok(phones.len() < before)
        })
    }

    /// The page's view: no code or link once it's used or expired, and never a token's digest.
    pub fn view(&self, addresses: &[Address], now: i64) -> Result<Value, String> {
        let phones = self.load()?;
        let urls: Vec<String> = addresses.iter().map(|a| a.url.clone()).collect();
        let pairing = match lock(&self.pairing).as_ref() {
            None => json!({"state": "none"}),
            Some(p) => match &p.phone {
                Some(id) => json!({"state": "paired", "phone": id}),
                None if now >= p.expires => json!({"state": "expired"}),
                None => {
                    let url = pair_link(&p.code, &urls);
                    let qr = fusion_mesh::enroll::qr_svg(&url).map_err(|e| e.message)?;
                    json!({"state": "waiting", "url": url, "qr": qr, "expires": p.expires,
                           "seconds_left": p.expires - now})
                }
            },
        };
        Ok(json!({
            "phones": phones.iter().map(|p| json!({
                "id": p.id, "name": p.name, "model": p.model, "added": p.added, "seen": p.seen,
                "clips": p.clips, "library": p.library, "change": p.change,
            })).collect::<Vec<_>>(),
            "pairing": pairing,
            "addresses": addresses,
        }))
    }
}

/// Where a phone reaches this Fusion.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Address {
    /// tunnel (Cloudflare, the owner's own name), quick (Cloudflare, a name that changes), mesh (Nebula)
    pub kind: &'static str,
    pub url: String,
}

/// The addresses in the order a phone tries them, from the MCP view (tunnels) and the mesh's status.
fn addresses_in(mcp: &Value, mesh: &Value, api_port: u16) -> Vec<Address> {
    let mut out = Vec::new();
    let named = &mcp["named"];
    if named["state"] == "connected"
        && let Some(h) = named["hostname"].as_str().filter(|h| !h.is_empty())
    {
        out.push(Address {
            kind: "tunnel",
            url: format!("https://{h}"),
        });
    }
    let quick = &mcp["quick"];
    if quick["state"] == "running"
        && let Some(u) = quick["url"].as_str().filter(|u| u.starts_with("https://"))
    {
        out.push(Address {
            kind: "quick",
            url: u.trim_end_matches('/').to_string(),
        });
    }
    if mesh["state"] == "running"
        && let Some(a) = mesh["address"].as_str().filter(|a| !a.is_empty())
    {
        out.push(Address {
            kind: "mesh",
            url: format!("http://{a}:{api_port}"),
        });
    }
    out
}

#[derive(Clone)]
pub struct PhonesState {
    phones: Arc<Phones>,
    mcp: Option<Arc<Mcp>>,
    guard: Guard,
    port: u16,
    env: Env,
    /// The app's own routes, asked in this process with its token (set once they're all there).
    app: Arc<OnceLock<HookHandler>>,
}

fn now() -> i64 {
    fusion_mesh::api::now()
}

fn ok(v: &Value) -> Response {
    let mut r = crate::mcp::ok(v.clone());
    r.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    r
}

fn object(b: &Bytes) -> Result<Value, String> {
    if b.iter().all(u8::is_ascii_whitespace) {
        return Ok(json!({}));
    }
    match serde_json::from_slice::<Value>(b) {
        Ok(v @ Value::Object(_)) => Ok(v),
        _ => Err("expected a JSON object".into()),
    }
}

impl PhonesState {
    async fn addresses(&self) -> Vec<Address> {
        let mcp = match &self.mcp {
            Some(m) => m.view().await,
            None => Value::Null,
        };
        addresses_in(&mcp, &fusion_mesh::tunnel::status(), self.port)
    }

    async fn page(&self) -> Response {
        match self.phones.view(&self.addresses().await, now()) {
            Ok(v) => ok(&v),
            Err(e) => fail(StatusCode::INTERNAL_SERVER_ERROR, &e),
        }
    }

    /// A phone's call: pairing with the code, all else with its token.
    async fn phone_call(&self, mut req: Request) -> Response {
        let method = req.method().clone();
        let at = req
            .uri()
            .path()
            .strip_prefix(PREFIX)
            .unwrap_or_default()
            .to_string();
        if method == Method::POST && at == "pair" {
            return self.pair(req).await;
        }
        if method == Method::GET && PLAYED.contains(&at.as_str()) {
            player_token(req.headers_mut());
        }
        let Some(phone) = self.phones.who(req.headers(), now()) else {
            let root = crate::namespaces::root(&self.env);
            if let Some(space) = self.phones.elsewhere(req.headers(), &root) {
                return fail(
                    StatusCode::CONFLICT,
                    &format!(
                        "Your computer has another space open. This device is paired with {space}: open it there, then try again."
                    ),
                );
            }
            return fail(
                StatusCode::UNAUTHORIZED,
                "This phone isn't paired with Fusion any more. Pair it again in Settings › iPhone and iPad.",
            );
        };
        match (method.as_str(), at.as_str()) {
            ("GET", "hello") => self.hello(&phone).await,
            ("DELETE", "me") => match self.phones.remove(&phone.id) {
                Ok(_) => ok(&json!({"ok": true})),
                Err(e) => fail(StatusCode::INTERNAL_SERVER_ERROR, &e),
            },
            ("POST", ADD) => self.add(&phone, req).await,
            (m, p) => match PASSED.iter().find(|(pm, pp, ..)| *pm == m && *pp == p) {
                Some((_, _, route, needs)) => match phone.may(*needs) {
                    Ok(()) => self.pass(route, req).await,
                    Err(why) => fail(StatusCode::FORBIDDEN, why),
                },
                None => fail(StatusCode::NOT_FOUND, "not found"),
            },
        }
    }

    async fn hello(&self, phone: &Phone) -> Response {
        // the whole web app's address, when the owner opened it to a sign-in (ADR-140)
        let web = match &self.mcp {
            Some(m) => m.app_view().await["address"].clone(),
            None => json!(""),
        };
        let space = fusion_config::namespaces::Registry::load(&crate::namespaces::root(&self.env))
            .ok()
            .filter(|r| r.spaces().len() > 1)
            .and_then(|r| {
                r.get(&crate::namespaces::open_now(&self.env))
                    .map(|s| json!({"name": s.name, "color": s.color}))
            });
        ok(&json!({
            "fusion": fusion_config::VERSION,
            "id": phone.id,
            "name": phone.name,
            "clips": phone.clips,
            "library": phone.library,
            "change": phone.change,
            "space": space,
            "web": web,
            "addresses": self.addresses().await,
        }))
    }

    /// The app's own routes, once the app is up.
    pub fn set_app(&self, app: HookHandler) {
        let _ = self.app.set(app);
    }

    async fn ask(&self, method: Method, at: &str, headers: HeaderMap, body: Body) -> Response {
        let mut r = Request::new(body);
        let (Some(app), Ok(uri)) = (self.app.get(), at.parse()) else {
            return fail(
                StatusCode::SERVICE_UNAVAILABLE,
                "Fusion is starting. Try again in a moment.",
            );
        };
        *r.method_mut() = method;
        *r.uri_mut() = uri;
        *r.headers_mut() = headers;
        r.headers_mut()
            .insert("x-fusion", header::HeaderValue::from_static("1"));
        app(r).await
    }

    /// A phone's call as the app's own route answers it. Of its headers only what says how to answer goes along.
    async fn pass(&self, route: &str, req: Request) -> Response {
        let Some(at) = address(route, req.uri().query().unwrap_or_default()) else {
            return fail(StatusCode::BAD_REQUEST, "which one?");
        };
        let (parts, body) = req.into_parts();
        let mut headers = HeaderMap::new();
        for h in [
            header::ACCEPT,
            header::CONTENT_TYPE,
            header::RANGE,
            header::IF_RANGE,
            header::IF_NONE_MATCH,
        ] {
            if let Some(v) = parts.headers.get(&h) {
                headers.insert(h, v.clone());
            }
        }
        let body = if parts.method == Method::GET {
            Body::empty()
        } else {
            match axum::body::to_bytes(body, MAX_BODY).await {
                Ok(b) => Body::from(b),
                Err(_) => return fail(StatusCode::PAYLOAD_TOO_LARGE, "too big"),
            }
        };
        let wants_small = parts
            .uri
            .query()
            .is_some_and(|q| q.split('&').any(|p| p == "small=1"));
        let r = self.ask(parts.method, &at, headers, body).await;
        if wants_small { small(r).await } else { r }
    }

    async fn add(&self, phone: &Phone, req: Request) -> Response {
        if let Err(why) = phone.may(Needs::Change) {
            return fail(StatusCode::FORBIDDEN, why);
        }
        let (parts, body) = req.into_parts();
        let given: std::collections::HashMap<String, String> =
            form_urlencoded::parse(parts.uri.query().unwrap_or_default().as_bytes())
                .into_owned()
                .collect();
        let of = |k: &str| given.get(k).cloned().unwrap_or_default();
        let Ok(from) = of("from").parse::<u64>() else {
            return fail(StatusCode::BAD_REQUEST, "from: where this piece starts");
        };
        let Ok(piece) = axum::body::to_bytes(body, MAX_PIECE).await else {
            return fail(
                StatusCode::PAYLOAD_TOO_LARGE,
                "This piece is too big. Update the app.",
            );
        };
        let (phones, phone) = (self.phones.clone(), phone.clone());
        let (up, name, last) = (of("up"), of("name"), of("last") == "1");
        let kept = tokio::task::spawn_blocking(move || {
            phones.keep(&phone, &up, from, &name, last, &piece)
        })
        .await;
        match kept {
            Ok(Ok(None)) => ok(&json!({"ok": true})),
            Ok(Ok(Some(path))) => self.take_in(&path).await,
            Ok(Err((status, why))) => fail(status, &why),
            Err(e) => fail(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
        }
    }

    /// A whole file from a phone, taken in as any other: a recording or video to be written down, the rest
    /// catalogued, which starts the workflows for its kind.
    async fn take_in(&self, path: &Path) -> Response {
        let p = path.to_string_lossy().into_owned();
        let recording = fusion_reads::sources::is_recording(fusion_reads::sources::kind_of_ext(
            &fusion_reads::sources::ext_of(&p),
        ));
        let (at, body) = if recording {
            ("/api/watch/retry", json!({"files": [p]}))
        } else {
            ("/api/resources/find", json!({"path": p, "add": true}))
        };
        let r = self
            .ask(
                Method::POST,
                at,
                HeaderMap::new(),
                Body::from(body.to_string()),
            )
            .await;
        if !r.status().is_success() {
            // (the file is kept: it can be added again on the computer)
            return r;
        }
        let v = axum::body::to_bytes(r.into_body(), MAX_BODY)
            .await
            .ok()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            .unwrap_or_default();
        if let Some(id) = v["ref"]
            .as_str()
            .and_then(|r| r.strip_prefix('x'))
            .and_then(|n| n.parse::<i64>().ok())
        {
            let place = crate::place::get();
            fusion_reads::api::shared(place.env.clone(), place.config.clone(), place.db.clone())
                .publish(&fusion_reads::py::dict([
                    ("type", pycompat::Py::Str("resource.added".into())),
                    ("resource_id", pycompat::Py::Int(id.into())),
                ]));
        }
        ok(&json!({
            "ok": true,
            "name": path.file_name().map(|n| n.to_string_lossy()),
            "ref": v["ref"],
        }))
    }

    async fn pair(&self, req: Request) -> Response {
        let Ok(b) = axum::body::to_bytes(req.into_body(), MAX_BODY).await else {
            return fail(StatusCode::PAYLOAD_TOO_LARGE, "too big");
        };
        let v = match object(&b) {
            Ok(v) => v,
            Err(e) => return fail(StatusCode::BAD_REQUEST, &e),
        };
        let text = |k: &str| v[k].as_str().unwrap_or_default().to_string();
        match self
            .phones
            .pair(&text("code"), &text("name"), &text("model"), now())
        {
            Ok((phone, token)) => ok(&json!({
                "id": phone.id, "name": phone.name, "token": token,
                "fusion": fusion_config::VERSION, "addresses": self.addresses().await,
            })),
            Err(e) => fail(StatusCode::FORBIDDEN, &e),
        }
    }
}

macro_rules! guarded {
    ($s:expr, $m:expr, $h:expr) => {
        if let Err(r) = $s.guard.check(&$m, &$h) {
            return r.into_response();
        }
    };
}

async fn list(State(s): State<PhonesState>, m: Method, h: HeaderMap) -> Response {
    guarded!(s, m, h);
    s.page().await
}

async fn start(State(s): State<PhonesState>, m: Method, h: HeaderMap, b: Bytes) -> Response {
    guarded!(s, m, h);
    let v = match object(&b) {
        Ok(v) => v,
        Err(e) => return fail(StatusCode::BAD_REQUEST, &e),
    };
    if s.addresses().await.is_empty() {
        return fail(
            StatusCode::CONFLICT,
            "A phone can't reach this Fusion yet. Turn on a Cloudflare tunnel (Settings › MCP and remote access) or the mesh (Settings › Mesh), then try again.",
        );
    }
    if let Err(e) = s
        .phones
        .start(v["name"].as_str().unwrap_or_default(), now())
    {
        return fail(StatusCode::INTERNAL_SERVER_ERROR, &e);
    }
    s.page().await
}

async fn stop(State(s): State<PhonesState>, m: Method, h: HeaderMap) -> Response {
    guarded!(s, m, h);
    s.phones.cancel();
    s.page().await
}

async fn edit(
    State(s): State<PhonesState>,
    m: Method,
    h: HeaderMap,
    axum::extract::Path(id): axum::extract::Path<String>,
    b: Bytes,
) -> Response {
    guarded!(s, m, h);
    match object(&b).and_then(|v| s.phones.edit(&id, &v)) {
        Ok(true) => s.page().await,
        Ok(false) => fail(StatusCode::NOT_FOUND, "no phone with that id"),
        Err(e) => fail(StatusCode::BAD_REQUEST, &e),
    }
}

async fn unpair(
    State(s): State<PhonesState>,
    m: Method,
    h: HeaderMap,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> Response {
    guarded!(s, m, h);
    match s.phones.remove(&id) {
        Ok(true) => s.page().await,
        Ok(false) => fail(StatusCode::NOT_FOUND, "no phone with that id"),
        Err(e) => fail(StatusCode::INTERNAL_SERVER_ERROR, &e),
    }
}

async fn other_method(req: Request) -> Response {
    crate::original::missing(&req)
}

async fn phone(State(s): State<PhonesState>, req: Request) -> Response {
    s.phone_call(req).await
}

pub fn state(env: &Env, host: &str, port: u16, mcp: Option<Arc<Mcp>>) -> PhonesState {
    let home = PathBuf::from(
        fusion_config::settings::Paths::from_env(env)
            .home
            .to_string(),
    );
    PhonesState {
        phones: Arc::new(Phones::new(&home)),
        mcp,
        guard: Guard::new(host, &home),
        port,
        env: env.clone(),
        app: Arc::default(),
    }
}

/// A phone's call that came through the MCP server's tunnel, answered as `/phone/v1/…` is here.
pub fn tunnel_handler(s: PhonesState) -> fusion_mcp::server::HookHandler {
    Arc::new(move |req| {
        let s = s.clone();
        Box::pin(async move { s.phone_call(req).await })
    })
}

pub fn router(s: PhonesState) -> Router<Original> {
    Router::new()
        .route("/api/phones", get(list).fallback(other_method))
        .route(
            "/api/phones/pair",
            post(start).delete(stop).fallback(other_method),
        )
        .route(
            "/api/phones/{id}",
            patch(edit).delete(unpair).fallback(other_method),
        )
        .route("/phone/v1/{call}", axum::routing::any(phone))
        .with_state(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn home(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("fusion-phones-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn bearer(t: &str) -> HeaderMap {
        let mut h = HeaderMap::new();
        h.insert(
            header::AUTHORIZATION,
            format!("Bearer {t}").parse().unwrap(),
        );
        h
    }

    fn code_of(p: &Phones) -> String {
        lock(&p.pairing).as_ref().unwrap().code.clone()
    }

    #[test]
    fn a_code_pairs_one_phone_once() {
        let d = home("once");
        let p = Phones::new(&d);
        assert!(p.pair("", "x", "", 100).is_err(), "no pairing under way");
        p.start("", 100).unwrap();
        let code = code_of(&p);
        assert!(p.pair("wrong", "x", "", 101).is_err());
        let (phone, token) = p
            .pair(&code, "  Sana's \n iPhone ", "iPhone17,1", 101)
            .unwrap();
        assert_eq!(phone.name, "Sana's iPhone");
        assert!(p.pair(&code, "again", "", 102).is_err(), "used");
        assert_eq!(p.who(&bearer(&token), 200).unwrap().id, phone.id);
        assert_eq!(p.load().unwrap()[0].seen, 200);
        assert!(p.who(&bearer("fph_nope"), 200).is_none());
        assert!(p.who(&HeaderMap::new(), 200).is_none());
        let text = std::fs::read_to_string(d.join(FILE)).unwrap();
        assert!(!text.contains(&token), "only the digest is kept");
        let v = p.view(&[], 200).unwrap();
        assert_eq!(v["pairing"]["state"], "paired");
        assert!(!v.to_string().contains(&digest(&token)));
        assert!(
            !phone.clips,
            "the clipboard history is off until it's turned on"
        );
        assert!(p.edit(&phone.id, &json!({"clips": true})).unwrap());
        assert!(p.who(&bearer(&token), 200).unwrap().clips);
        assert!(p.edit(&phone.id, &json!({"clips": "yes"})).is_err());
        assert!(!p.edit("nobody", &json!({"clips": true})).unwrap());
        assert!(p.remove(&phone.id).unwrap());
        assert!(!p.remove(&phone.id).unwrap());
        assert!(p.who(&bearer(&token), 201).is_none(), "unpaired: refused");
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_phone_asks_only_for_what_is_listed() {
        assert_eq!(
            address("/api/files/{id}", "id=m1&q=a+b").as_deref(),
            Some("/api/files/m1?q=a+b")
        );
        for (route, query) in [
            ("/api/files/{id}", ""),
            ("/api/files/{id}", "id="),
            ("/api/files/{id}", "id=.."),
        ] {
            assert_eq!(address(route, query), None, "{route} {query}");
        }
        assert_eq!(
            address("/api/people/{name}", "name=..%2F..%2Fsettings%3Fx").as_deref(),
            Some("/api/people/..%2F..%2Fsettings%3Fx"),
            "a name stays one part of the path"
        );
        for path in ["add", "search", "sound", "hello"] {
            assert!(is_phone_call(&format!("{PREFIX}{path}")), "{path}");
        }
        for path in ["settings", "search/x", "", "../api/settings"] {
            assert!(!is_phone_call(&format!("{PREFIX}{path}")), "{path}");
        }
    }

    #[test]
    fn a_phone_paired_before_does_not_get_the_library_by_itself() {
        let old: Phone = serde_json::from_value(
            json!({"id": "1", "name": "Old", "model": "", "token": "", "added": 1, "seen": 1, "clips": true}),
        )
        .unwrap();
        assert!(old.may(Needs::Pairing).is_ok() && old.may(Needs::Clips).is_ok());
        assert!(old.may(Needs::Library).is_err() && old.may(Needs::Change).is_err());
        let d = home("may");
        let p = Phones::new(&d);
        p.start("", 1).unwrap();
        let (new, _) = p.pair(&code_of(&p), "New", "", 2).unwrap();
        assert!(new.may(Needs::Library).is_ok() && new.may(Needs::Change).is_ok());
        assert!(new.may(Needs::Clips).is_err());
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_file_comes_in_pieces_under_a_safe_name() {
        for (given, name) in [
            ("../../etc/passwd", "etc passwd"),
            ("..", "File"),
            (".hidden", "hidden"),
            ("Talk\n at 9:30.m4a", "Talk at 9 30.m4a"),
            ("", "File"),
        ] {
            assert_eq!(file_name(given), name, "{given:?}");
        }
        let d = home("pieces");
        let p = Phones::new(&d);
        p.start("", 1).unwrap();
        let (phone, _) = p.pair(&code_of(&p), "x", "", 2).unwrap();
        let keep = |from, last, piece: &[u8]| p.keep(&phone, "u1", from, "a.txt", last, piece);
        assert!(keep(0, false, b"one ").unwrap().is_none());
        assert!(keep(9, true, b"lost").is_err(), "a piece is missing");
        // (sent again after a lost answer)
        assert!(keep(0, false, b"one ").unwrap().is_none());
        let at = keep(4, true, b"two").unwrap().unwrap();
        assert_eq!(std::fs::read(&at).unwrap(), b"one two");
        assert!(at.starts_with(d.join(ADDED)));
        let again = p
            .keep(&phone, "u2", 0, "a.txt", true, b"x")
            .unwrap()
            .unwrap();
        assert_ne!(again, at, "another of the same name is kept beside it");
        assert!(p.keep(&phone, "../u", 0, "a", true, b"").is_err());
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn the_players_cookie_is_the_token_unless_there_is_one() {
        let mut h = HeaderMap::new();
        h.insert(header::COOKIE, "a=b; fusion_phone=fph_1".parse().unwrap());
        player_token(&mut h);
        assert_eq!(h[header::AUTHORIZATION], "Bearer fph_1");
        let mut h = bearer("fph_2");
        h.insert(header::COOKIE, "fusion_phone=fph_1".parse().unwrap());
        player_token(&mut h);
        assert_eq!(h[header::AUTHORIZATION], "Bearer fph_2");
    }

    #[test]
    fn a_code_ends_after_ten_minutes_or_when_stopped() {
        let d = home("ends");
        let p = Phones::new(&d);
        p.start("Kitchen iPad", 100).unwrap();
        let code = code_of(&p);
        assert!(p.pair(&code, "x", "", 100 + LIFE).is_err());
        assert_eq!(
            p.view(&[], 100 + LIFE).unwrap()["pairing"]["state"],
            "expired"
        );
        p.start("Kitchen iPad", 100).unwrap();
        let code = code_of(&p);
        p.cancel();
        assert!(p.pair(&code, "x", "", 101).is_err());
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_file_that_cannot_be_read_is_not_an_empty_one() {
        let d = home("broken");
        std::fs::write(d.join(FILE), "{broken").unwrap();
        let p = Phones::new(&d);
        p.start("", 1).unwrap();
        assert!(p.pair(&code_of(&p), "x", "", 2).is_err());
        assert_eq!(
            std::fs::read_to_string(d.join(FILE)).unwrap(),
            "{broken",
            "not overwritten"
        );
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn the_addresses_come_tunnel_first() {
        let mcp = json!({"named": {"state": "connected", "hostname": "f.example.com"},
                         "quick": {"state": "running", "url": "https://a-b.trycloudflare.com"}});
        let mesh = json!({"state": "running", "address": "10.73.0.1"});
        let a = addresses_in(&mcp, &mesh, 8765);
        assert_eq!(
            a.iter().map(|x| x.url.as_str()).collect::<Vec<_>>(),
            [
                "https://f.example.com",
                "https://a-b.trycloudflare.com",
                "http://10.73.0.1:8765"
            ]
        );
        assert!(addresses_in(&Value::Null, &json!({"state": "off"}), 1).is_empty());
        assert_eq!(
            pair_link("co-de", &["https://f.example.com".into()]),
            "fusion-phone://pair?c=co-de&a=https%3A%2F%2Ff.example.com"
        );
    }

    #[test]
    fn only_the_phones_own_paths_are_phone_calls() {
        for p in [
            "pair", "hello", "me", "changes", "push", "archive", "clips", "clip",
        ] {
            assert!(is_phone_call(&format!("{PREFIX}{p}")), "{p}");
        }
        for p in [
            "/phone/v1/",
            "/phone/v1/files",
            "/phone/v1/archive/x",
            "/phone/v2/archive",
            "/api/phones",
        ] {
            assert!(!is_phone_call(p), "{p}");
        }
    }
}
