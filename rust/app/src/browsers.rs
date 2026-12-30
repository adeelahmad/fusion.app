//! Save to Fusion, the browser extension (ADR-208): its files are in this program (`browser/`), written to a folder of
//! Fusion's home to be added to Chrome, Edge or Firefox from there, and what it saves goes the way of everything sent to
//! Fusion ([`crate::sent`], ADR-152).
//!
//! A browser is connected once. The extension makes a key of its own and opens Capture › Browser with the key's SHA-256;
//! both show the same short code, and the owner presses Allow. Only that SHA-256 is kept, in `<home>/browsers.json`, so
//! the key is never on a page or in an address.
//!
//! - `GET /api/browsers`, `POST /api/browsers` (`{"ask", "name"}`: allow one), `DELETE /api/browsers/{id}`;
//! - `POST /api/browsers/extension` (`{"kind": "chrome"|"firefox", "at", "open"}`): the extension's folder, made and shown;
//! - `GET /browser/v1/me`, `GET /browser/v1/choices` (the names to pick from), `POST /browser/v1/send`: what the
//!   extension may do, with its key. It can add, and read those names; it can't read anything else.
//!
//! Each namespace has its own browsers: while another one is open, an extension is told so (409).

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path as UrlPath, State};
use axum::http::{HeaderMap, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use base64::Engine as _;
use fusion_config::Env;
use fusion_mcp::settings::write_atomic;
use fusion_send::{Outbox, Sent, With};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::guard::{Guard, fail};
use crate::original::Original;
use crate::phones::{digest, lock, object, ok, same, tidy};

/// Where the connected browsers are kept, in Fusion's home.
pub const FILE: &str = "browsers.json";
/// Where the extension's files are put, a folder for each kind of browser.
pub const FOLDER: &str = "browser-extension";
const PREFIX: &str = "/browser/v1/";
const KEY_PREFIX: &str = "fbr_";
const MOST: usize = 50;
/// The most one call may carry: the extension reads files up to 30 MB, which base64 makes a third bigger.
const MOST_BYTES: usize = 64 * 1024 * 1024;

#[derive(rust_embed::Embed)]
#[folder = "browser/"]
struct Files;

/// Whether this is the extension's: its own key is the check, here, instead of the sign-in.
pub fn is_call(path: &str) -> bool {
    path.strip_prefix(PREFIX)
        .is_some_and(|c| !c.is_empty() && !c.contains('/'))
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Browser {
    id: String,
    name: String,
    /// The SHA-256 of its key.
    key: String,
    added: i64,
    #[serde(default)]
    seen: i64,
}

#[derive(Default, Serialize, Deserialize)]
struct Saved {
    browsers: Vec<Browser>,
}

/// Which browser the folder is for: Firefox starts an extension's background its own way.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Chrome,
    Firefox,
}

impl Kind {
    fn of(name: &str) -> Option<Kind> {
        match name {
            "chrome" => Some(Kind::Chrome),
            "firefox" => Some(Kind::Firefox),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Kind::Chrome => "chrome",
            Kind::Firefox => "firefox",
        }
    }
}

struct Browsers {
    home: PathBuf,
    file: Mutex<()>,
}

impl Browsers {
    fn new(home: &Path) -> Browsers {
        Browsers {
            home: home.to_path_buf(),
            file: Mutex::new(()),
        }
    }

    /// A file that can't be read is an error, never "no browsers": saving would lose them.
    fn load(&self) -> Result<Vec<Browser>, String> {
        let path = self.home.join(FILE);
        match std::fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str::<Saved>(&text)
                .map(|s| s.browsers)
                .map_err(|e| format!("{}: {e}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }

    fn change<T>(
        &self,
        f: impl FnOnce(&mut Vec<Browser>) -> Result<T, String>,
    ) -> Result<T, String> {
        let _held = lock(&self.file);
        let mut all = self.load()?;
        let out = f(&mut all)?;
        let text = serde_json::to_string_pretty(&Saved { browsers: all })
            .map_err(|e| format!("{FILE}: {e}"))?;
        write_atomic(&self.home.join(FILE), &text, true)?;
        Ok(out)
    }

    /// Allows the browser whose key has this SHA-256.
    fn allow(&self, ask: &str, name: &str) -> Result<(), String> {
        let ask = ask.trim().to_ascii_lowercase();
        if ask.len() != 64 || !ask.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(
                "This isn't what the extension sends. Press its button again, then Open Fusion."
                    .into(),
            );
        }
        let name = Some(tidy(name)).filter(|n| !n.is_empty());
        self.change(|all| {
            if all.iter().any(|b| same(&b.key, &ask)) {
                return Ok(());
            }
            if all.len() >= MOST {
                return Err(format!(
                    "{MOST} browsers are connected already. Remove one first."
                ));
            }
            all.push(Browser {
                id: ask[..12].to_string(),
                name: name.unwrap_or_else(|| "Browser".into()),
                key: ask,
                added: now(),
                seen: 0,
            });
            Ok(())
        })
    }

    fn remove(&self, id: &str) -> Result<bool, String> {
        self.change(|all| {
            let before = all.len();
            all.retain(|b| b.id != id);
            Ok(all.len() < before)
        })
    }

    /// The browser this key belongs to.
    fn who(&self, headers: &HeaderMap) -> Result<Option<Browser>, String> {
        let Some(key) = key_of(headers) else {
            return Ok(None);
        };
        let d = digest(&key);
        Ok(self.load()?.into_iter().find(|b| same(&b.key, &d)))
    }

    /// The namespace this key belongs to, when it isn't this one: what it's called.
    fn elsewhere(&self, headers: &HeaderMap, root: &Path) -> Option<String> {
        let spaces = fusion_config::namespaces::Registry::load(root).ok()?;
        spaces.spaces().iter().find_map(|s| {
            let home = fusion_config::namespaces::home_in(root, &s.id);
            (home != self.home && matches!(Browsers::new(&home).who(headers), Ok(Some(_))))
                .then(|| s.name.clone())
        })
    }

    /// When it was last used, written at most once in ten minutes.
    fn used(&self, b: &Browser) {
        if now() - b.seen > 600 {
            let _ = self.change(|all| {
                if let Some(x) = all.iter_mut().find(|x| x.id == b.id) {
                    x.seen = now();
                }
                Ok(())
            });
        }
    }

    fn view(&self) -> Result<Value, String> {
        let all: Vec<Value> = self
            .load()?
            .iter()
            .map(|b| json!({"id": b.id, "name": b.name, "added": b.added, "seen": b.seen}))
            .collect();
        Ok(json!({"browsers": all}))
    }

    fn folder(&self, kind: Kind) -> PathBuf {
        self.home.join(FOLDER).join(kind.name())
    }

    /// Writes the extension's files, which reach Fusion at `at`. Files that are the same are left alone.
    fn write(&self, kind: Kind, at: &str) -> Result<PathBuf, String> {
        let to = self.folder(kind);
        for name in Files::iter() {
            let Some(f) = Files::get(&name) else { continue };
            let bytes = if name == "manifest.json" {
                manifest(kind, &f.data)?
            } else {
                f.data.into_owned()
            };
            put(&to.join(name.as_ref()), &bytes)?;
        }
        put(
            &to.join("fusion.json"),
            json!({"at": at}).to_string().as_bytes(),
        )?;
        Ok(to)
    }

    /// The folders made before, brought up to this Fusion's own files.
    fn freshen(&self) {
        for kind in [Kind::Chrome, Kind::Firefox] {
            let at = std::fs::read_to_string(self.folder(kind).join("fusion.json"))
                .ok()
                .and_then(|t| serde_json::from_str::<Value>(&t).ok())
                .and_then(|v| v["at"].as_str().map(str::to_string));
            if let Some(at) = at
                && let Err(e) = self.write(kind, &at)
            {
                fusion_reads::logs::warning(&format!("the browser extension's folder: {e}"));
            }
        }
    }
}

fn put(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if std::fs::read(path).is_ok_and(|b| b == bytes) {
        return Ok(());
    }
    path.parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::write(path, bytes))
        .map_err(|e| format!("{}: {e}", path.display()))
}

/// The manifest for one kind of browser. The version is Fusion's own, so a browser shows which one it has.
fn manifest(kind: Kind, own: &[u8]) -> Result<Vec<u8>, String> {
    let mut m: Value = serde_json::from_slice(own).map_err(|e| format!("manifest.json: {e}"))?;
    m["version"] = json!(env!("CARGO_PKG_VERSION").split('-').next());
    if kind == Kind::Firefox {
        m["background"] = json!({"scripts": ["fusion.js", "background.js"]});
        m["browser_specific_settings"] = json!({"gecko": {
            "id": "save@fusion.app.adeelahmad.net", "strict_min_version": "128.0",
            "data_collection_permissions": {"required": ["none"]}
        }});
        if let Some(o) = m.as_object_mut() {
            o.remove("minimum_chrome_version");
        }
    }
    serde_json::to_vec_pretty(&m).map_err(|e| format!("manifest.json: {e}"))
}

fn now() -> i64 {
    fusion_catalogue::clock::time() as i64
}

fn key_of(headers: &HeaderMap) -> Option<String> {
    let v = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let key = v.strip_prefix("Bearer ")?.trim();
    key.starts_with(KEY_PREFIX).then(|| key.to_string())
}

/// Fusion's address on this computer, as a page of it has it: `http://127.0.0.1:8765`.
fn local_address(at: &str) -> Option<String> {
    let u = url::Url::parse(at).ok()?;
    let host = u.host_str()?;
    (u.scheme() == "http" && ["127.0.0.1", "localhost"].contains(&host))
        .then(|| u.origin().ascii_serialization())
}

/// What the extension sends: a page's HTML, a file's bytes (base64), or an address alone.
#[derive(Default, Deserialize)]
#[serde(default)]
struct Clip {
    title: String,
    url: String,
    html: String,
    data: String,
    r#type: String,
    #[serde(flatten)]
    with: With,
}

/// Puts what came from a browser with everything else that's sent to Fusion.
fn take(home: &Path, c: Clip) -> Result<String, String> {
    let is_link = c.url.starts_with("http://") || c.url.starts_with("https://");
    let what = Sent {
        title: c.title.trim().to_string(),
        with: c.with.clone(),
        ..Sent::from("browser")
    };
    let outbox = Outbox::of(home);
    let (name, bytes) = if !c.html.is_empty() {
        let title = if c.title.trim().is_empty() {
            "Page"
        } else {
            c.title.trim()
        };
        let name = crate::added::safe_name(&title.replace(['.', '/'], " "));
        (format!("{name}.html"), c.html.into_bytes())
    } else if !c.data.is_empty() {
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(&c.data)
            .map_err(|_| "The file didn't come whole. Save it again.".to_string())?;
        // (named by its address, with an ending that fits what it is)
        let name = url::Url::parse(&c.url).map_or("File".to_string(), |u| {
            crate::added::link_name(&u, &c.r#type, &bytes)
        });
        (name, bytes)
    } else if is_link {
        return outbox.send(Sent { url: c.url, ..what }, &[]);
    } else {
        return Err("There was nothing to save.".into());
    };
    outbox.send_made(what, &name, &bytes)
}

#[derive(Clone)]
struct BrowsersState {
    browsers: Arc<Browsers>,
    guard: Guard,
    env: Env,
}

macro_rules! guarded {
    ($s:expr, $m:expr, $h:expr) => {
        if let Err(r) = $s.guard.check(&$m, &$h) {
            return r.into_response();
        }
    };
}

fn answered(r: Result<Value, String>) -> Response {
    match r {
        Ok(v) => ok(&v),
        Err(e) => fail(StatusCode::BAD_REQUEST, &e),
    }
}

async fn list(State(s): State<BrowsersState>, m: Method, h: HeaderMap) -> Response {
    guarded!(s, m, h);
    answered(s.browsers.view())
}

async fn allow(State(s): State<BrowsersState>, m: Method, h: HeaderMap, b: Bytes) -> Response {
    guarded!(s, m, h);
    let r = object(&b).and_then(|v| {
        let text = |k: &str| v[k].as_str().unwrap_or_default().to_string();
        s.browsers.allow(&text("ask"), &text("name"))
    });
    answered(r.and_then(|()| s.browsers.view()))
}

async fn remove(
    State(s): State<BrowsersState>,
    UrlPath(id): UrlPath<String>,
    m: Method,
    h: HeaderMap,
) -> Response {
    guarded!(s, m, h);
    match s.browsers.remove(&id) {
        Ok(true) => answered(s.browsers.view()),
        Ok(false) => fail(
            StatusCode::NOT_FOUND,
            "That browser isn't connected any more.",
        ),
        Err(e) => fail(StatusCode::INTERNAL_SERVER_ERROR, &e),
    }
}

async fn extension(State(s): State<BrowsersState>, m: Method, h: HeaderMap, b: Bytes) -> Response {
    guarded!(s, m, h);
    let v = match object(&b) {
        Ok(v) => v,
        Err(e) => return fail(StatusCode::BAD_REQUEST, &e),
    };
    let Some(kind) = Kind::of(v["kind"].as_str().unwrap_or_default()) else {
        return fail(StatusCode::BAD_REQUEST, "kind: chrome or firefox");
    };
    let Some(at) = local_address(v["at"].as_str().unwrap_or_default()) else {
        return fail(
            StatusCode::BAD_REQUEST,
            "The extension reaches Fusion on the same computer. Open Fusion on that computer, then come back to this page.",
        );
    };
    match s.browsers.write(kind, &at) {
        Ok(folder) => {
            let shown = v["open"] == true && show(&folder);
            ok(&json!({"folder": folder, "shown": shown}))
        }
        Err(e) => fail(StatusCode::INTERNAL_SERVER_ERROR, &e),
    }
}

/// Shows the folder in Finder, the Explorer or the file manager. `FUSION_NO_OPEN` keeps tests from opening anything.
fn show(folder: &Path) -> bool {
    std::env::var_os("FUSION_NO_OPEN").is_none() && fusion_server::downloads::show(folder).is_ok()
}

/// What the extension asks for, with its key.
async fn call(
    State(s): State<BrowsersState>,
    UrlPath(name): UrlPath<String>,
    m: Method,
    h: HeaderMap,
    b: Bytes,
) -> Response {
    if let Err(r) = s.guard.check_at(&m, &h, &format!("{PREFIX}{name}")) {
        return r.into_response();
    }
    let who = match s.browsers.who(&h) {
        Ok(Some(b)) => b,
        Ok(None) => {
            let root = crate::namespaces::root(&s.env);
            return match s.browsers.elsewhere(&h, &root) {
                Some(name) => fail(
                    StatusCode::CONFLICT,
                    &format!(
                        "This browser saves to {name}, and Fusion has another namespace open. Open {name} in Fusion."
                    ),
                ),
                None => fail(
                    StatusCode::UNAUTHORIZED,
                    "This browser isn't connected to Fusion.",
                ),
            };
        }
        Err(e) => return fail(StatusCode::INTERNAL_SERVER_ERROR, &e),
    };
    let home = s.browsers.home.clone();
    let get = m == Method::GET;
    match name.as_str() {
        "me" if get => ok(&json!({"fusion": true, "name": who.name})),
        "choices" if get => {
            let got = tokio::task::spawn_blocking(crate::sent::choices_now).await;
            match got {
                Ok(Ok(c)) => ok(&json!({
                    "fusion": true, "people": c.people, "tags": c.tags, "collections": c.collections
                })),
                Ok(Err(e)) => fail(StatusCode::INTERNAL_SERVER_ERROR, &e),
                Err(e) => fail(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
            }
        }
        "send" if m == Method::POST => {
            let Ok(clip) = serde_json::from_slice::<Clip>(&b) else {
                return fail(
                    StatusCode::BAD_REQUEST,
                    "This isn't what the extension sends.",
                );
            };
            let done = tokio::task::spawn_blocking(move || take(&home, clip)).await;
            match done {
                Ok(Ok(id)) => {
                    s.browsers.used(&who);
                    ok(&json!({"fusion": true, "id": id}))
                }
                Ok(Err(e)) => fail(StatusCode::BAD_REQUEST, &e),
                Err(e) => fail(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
            }
        }
        _ => fail(StatusCode::NOT_FOUND, "Not found"),
    }
}

pub fn router(env: &Env, host: &str) -> Router<Original> {
    let home = crate::mcp::home(env);
    let s = BrowsersState {
        guard: Guard::new(host, &home),
        browsers: Arc::new(Browsers::new(&home)),
        env: env.clone(),
    };
    s.browsers.freshen();
    Router::new()
        .route("/api/browsers", get(list).post(allow))
        .route("/api/browsers/extension", post(extension))
        .route("/api/browsers/{id}", delete(remove))
        .route(
            "/browser/v1/{call}",
            axum::routing::any(call).layer(DefaultBodyLimit::max(MOST_BYTES)),
        )
        .with_state(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Home(PathBuf);
    impl Home {
        fn path(&self) -> &Path {
            &self.0
        }
    }
    impl Drop for Home {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn home() -> Home {
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let d = std::env::temp_dir().join(format!("fusion-browsers-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        Home(d)
    }

    fn bearer(key: &str) -> HeaderMap {
        let mut h = HeaderMap::new();
        h.insert(
            header::AUTHORIZATION,
            format!("Bearer {key}").parse().unwrap(),
        );
        h
    }

    #[test]
    fn a_browser_gets_in_once_allowed_and_not_after_its_removed() {
        let d = home();
        let b = Browsers::new(d.path());
        let key = "fbr_invented";
        assert!(b.who(&bearer(key)).unwrap().is_none());
        assert!(b.allow("nonsense", "Chrome").is_err());
        b.allow(&digest(key), " My   Chrome ").unwrap();
        b.allow(&digest(key), "again").unwrap();
        let who = b.who(&bearer(key)).unwrap().unwrap();
        assert_eq!(who.name, "My Chrome");
        assert!(b.who(&bearer(&digest(key))).unwrap().is_none());
        assert!(b.who(&bearer("fbr_other")).unwrap().is_none());
        assert!(
            !std::fs::read_to_string(d.path().join(FILE))
                .unwrap()
                .contains(key)
        );
        let shown = b.view().unwrap();
        assert_eq!(shown["browsers"].as_array().unwrap().len(), 1);
        assert!(!shown.to_string().contains(&digest(key)));
        assert!(b.remove(&who.id).unwrap());
        assert!(b.who(&bearer(key)).unwrap().is_none());
    }

    #[test]
    fn a_broken_list_is_an_error_not_an_empty_one() {
        let d = home();
        std::fs::write(d.path().join(FILE), "{").unwrap();
        let b = Browsers::new(d.path());
        assert!(b.allow(&digest("fbr_x"), "Chrome").is_err());
        assert_eq!(std::fs::read_to_string(d.path().join(FILE)).unwrap(), "{");
    }

    #[test]
    fn the_folder_has_all_it_needs_and_firefox_its_own_manifest() {
        let d = home();
        let b = Browsers::new(d.path());
        for kind in [Kind::Chrome, Kind::Firefox] {
            let to = b.write(kind, "http://127.0.0.1:9000").unwrap();
            let m: Value =
                serde_json::from_slice(&std::fs::read(to.join("manifest.json")).unwrap()).unwrap();
            let scripts = m["background"]["scripts"].is_array();
            assert_eq!(scripts, kind == Kind::Firefox);
            assert!(m["version"].as_str().unwrap().split('.').count() == 3);
            for f in [
                "background.js",
                "popup.html",
                "page.js",
                "readability.js",
                "icons/128.png",
            ] {
                assert!(to.join(f).is_file(), "{f}");
            }
        }
        // a newer Fusion's files take the place of older ones, and the address stays
        let page = b.folder(Kind::Chrome).join("page.js");
        std::fs::write(&page, "old").unwrap();
        b.freshen();
        assert_ne!(std::fs::read_to_string(&page).unwrap(), "old");
        let at = std::fs::read_to_string(b.folder(Kind::Chrome).join("fusion.json")).unwrap();
        assert!(at.contains("9000"));
    }

    #[test]
    fn a_page_a_file_and_a_link_wait_with_what_was_said() {
        let d = home();
        let clip = |v: Value| serde_json::from_value::<Clip>(v).unwrap();
        let id = take(
            d.path(),
            clip(
                json!({"title": "Tides: a guide/2", "html": "<p>Low water</p>",
            "note": "For Sunday", "tags": ["sea"], "collection": "Boats"}),
            ),
        )
        .unwrap();
        let out = Outbox::of(d.path());
        let s = out.get(&id).unwrap();
        assert_eq!(s.files[0].name, "Tides a guide 2.html");
        assert_eq!(
            (s.with.note.as_str(), s.by.as_str()),
            ("For Sunday", "browser")
        );
        assert!(s.url.is_empty(), "the page isn't fetched again");
        let id = take(
            d.path(),
            clip(
                json!({"url": "https://example.org/a/Chart%20one.PDF", "data": "JVBERg==",
            "type": "application/pdf"}),
            ),
        )
        .unwrap();
        assert_eq!(out.get(&id).unwrap().files[0].name, "Chart one.PDF");
        let id = take(d.path(), clip(json!({"url": "https://example.org/tides"}))).unwrap();
        assert_eq!(out.get(&id).unwrap().url, "https://example.org/tides");
        for bad in [
            json!({}),
            json!({"url": "javascript:alert(1)"}),
            json!({"data": "%%"}),
        ] {
            assert!(take(d.path(), clip(bad)).is_err());
        }
        let left = std::fs::read_dir(d.path()).unwrap().count();
        assert_eq!(left, 1, "only the outbox is left in the home");
    }

    #[test]
    fn only_this_computer_is_an_address_for_the_extension() {
        assert_eq!(
            local_address("http://127.0.0.1:8765/capture").as_deref(),
            Some("http://127.0.0.1:8765")
        );
        assert!(local_address("https://fusion.example.org").is_none());
        assert!(local_address("http://127.0.0.1.example.org").is_none());
        assert!(is_call("/browser/v1/send"));
        assert!(
            !is_call("/browser/v1/") && !is_call("/browser/v1/a/b") && !is_call("/api/browsers")
        );
    }
}
