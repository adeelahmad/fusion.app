//! Websites and podcasts followed (`/api/feeds…`): RSS, Atom and JSON feeds, looked at by themselves. Each new entry
//! is kept as a web page (or an episode as its recording) in `<home>/feeds`, a watched folder like `added`, so what
//! happens to a new page or recording happens to these: nothing here reads or catalogues them.
//!
//! What is followed is in `<home>/feeds.json`; what each has given already in `<home>/feeds-seen.json`, so an entry
//! comes in once, even when its file is deleted later.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::Router;
use axum::extract::{Path as UrlPath, State};
use axum::http::{HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch, post};
use fusion_ask::settings::WebSettings;
use fusion_ask::web;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio_util::sync::CancellationToken;

use crate::added;
use crate::ask::{AskState, ok};
use crate::guard::fail;
use crate::original::Original;

pub const ROUTES: [&str; 6] = [
    "GET /api/feeds",
    "POST /api/feeds",
    "PATCH /api/feeds/{id}",
    "DELETE /api/feeds/{id}",
    "POST /api/feeds/check",
    "POST /api/feeds/import",
];

/// The folder in Fusion's home that keeps what they bring.
pub const FOLDER: &str = "feeds";
const FILE: &str = "feeds.json";
const SEEN: &str = "feeds-seen.json";
/// A feed itself is small; an episode may be long.
const FEED_BYTES: usize = 16 << 20;
const PAGE_BYTES: usize = 8 << 20;
const EPISODE_BYTES: usize = 400 << 20;
/// What an entry says itself is kept without asking its site for the page when it's at least this long.
const WHOLE: usize = 1500;
/// New entries taken from one feed at one look: the rest wait for the next.
const AT_ONCE: usize = 30;
/// Entries remembered for each feed.
const REMEMBERED: usize = 5000;

/// A feed followed.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Feed {
    pub id: String,
    pub url: String,
    pub title: String,
    /// The site it belongs to.
    pub site: Option<String>,
    pub on: bool,
    /// Episodes (sound and video) are taken too.
    pub episodes: bool,
    /// Hours between looks.
    pub every: u32,
    /// How many of its past entries were asked for.
    pub first: usize,
    pub added: f64,
    pub checked: Option<f64>,
    pub taken: u64,
    pub last: Option<f64>,
    pub error: Option<String>,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Followed {
    feeds: Vec<Feed>,
}

/// One entry, as kept.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    /// Its id in the feed, or its link, or its title: what says it's the same one.
    pub key: String,
    pub title: String,
    pub link: Option<String>,
    pub author: Option<String>,
    /// Seconds since 1970.
    pub at: Option<i64>,
    /// Its own HTML.
    pub body: String,
    /// The recording it brings: address and type.
    pub episode: Option<(String, String)>,
}

/// A feed read.
#[derive(Clone, Debug, PartialEq)]
pub struct Read {
    pub title: String,
    pub site: Option<String>,
    pub lang: Option<String>,
    pub entries: Vec<Entry>,
}

static FILES: Mutex<()> = Mutex::new(());
/// One look at a time.
static LOOKING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn home() -> PathBuf {
    fusion_reads::api::home(&added::api())
}

fn now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}

fn load<T: Default + for<'a> Deserialize<'a>>(home: &Path, file: &str) -> Result<T, String> {
    match std::fs::read_to_string(home.join(file)) {
        Ok(s) => serde_json::from_str(&s)
            .map_err(|e| format!("{file} in Fusion's folder can't be read: {e}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(T::default()),
        Err(e) => Err(format!("{file} in Fusion's folder can't be read: {e}")),
    }
}

fn store<T: Serialize>(home: &Path, file: &str, v: &T) -> Result<(), String> {
    let text = serde_json::to_string_pretty(v).map_err(|e| e.to_string())?;
    fusion_reads::sidecars::write_atomic(&home.join(file), &text)
        .map_err(|e| format!("{file} wasn't saved: {e}"))
}

/// Changes the list under its lock.
fn change<T>(
    home: &Path,
    f: impl FnOnce(&mut Vec<Feed>) -> Result<T, String>,
) -> Result<T, String> {
    let _held = FILES.lock().unwrap_or_else(PoisonError::into_inner);
    let mut all: Followed = load(home, FILE)?;
    let out = f(&mut all.feeds)?;
    store(home, FILE, &all)?;
    Ok(out)
}

fn list(home: &Path) -> Result<Vec<Feed>, String> {
    let _held = FILES.lock().unwrap_or_else(PoisonError::into_inner);
    Ok(load::<Followed>(home, FILE)?.feeds)
}

fn short(s: &str) -> String {
    let d = Sha256::digest(s.as_bytes());
    d.iter().take(8).map(|b| format!("{b:02x}")).collect()
}

/// A feed's text as what it holds; None when it isn't a feed.
pub fn read(raw: &[u8], url: &str) -> Option<Read> {
    let f = feed_rs::parser::Builder::new()
        .base_uri(Some(url))
        .build()
        .parse(raw)
        .ok()?;
    let plain = |t: &feed_rs::model::Text| {
        let s = scraper::Html::parse_fragment(&t.content);
        s.root_element()
            .text()
            .collect::<String>()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    };
    let web = |links: &[feed_rs::model::Link]| {
        links
            .iter()
            .filter(|l| l.href.starts_with("http"))
            .find(|l| l.rel.as_deref().is_none_or(|r| r == "alternate"))
            .map(|l| l.href.clone())
    };
    let entries = f
        .entries
        .iter()
        .map(|e| {
            let link = web(&e.links);
            let title = e.title.as_ref().map(plain).unwrap_or_default();
            let episode = e
                .media
                .iter()
                .flat_map(|m| &m.content)
                .filter_map(|c| {
                    let u = c.url.as_ref()?.to_string();
                    let k = c.content_type.as_ref()?.to_string();
                    (k.starts_with("audio/") || k.starts_with("video/")).then_some((u, k))
                })
                .chain(e.links.iter().filter_map(|l| {
                    let k = l.media_type.clone()?;
                    (l.rel.as_deref() == Some("enclosure")
                        && (k.starts_with("audio/") || k.starts_with("video/")))
                    .then(|| (l.href.clone(), k))
                }))
                .next();
            let own = e.content.as_ref().and_then(|c| c.body.clone());
            let summary = e.summary.as_ref().map(|s| s.content.clone());
            let body = match (own, summary) {
                (Some(a), Some(b)) if b.len() > a.len() => b,
                (Some(a), _) => a,
                (None, b) => b.unwrap_or_default(),
            };
            Entry {
                key: if e.id.is_empty() {
                    link.clone().unwrap_or_else(|| title.clone())
                } else {
                    e.id.clone()
                },
                author: e
                    .authors
                    .iter()
                    .map(|a| a.name.trim())
                    .find(|a| !a.is_empty())
                    .map(str::to_string),
                at: e.published.or(e.updated).map(|d| d.timestamp()),
                title,
                link,
                body,
                episode,
            }
        })
        .collect();
    Some(Read {
        title: f.title.as_ref().map(plain).unwrap_or_default(),
        site: web(&f.links),
        lang: f.language,
        entries,
    })
}

/// The feed a page names (`<link rel="alternate" type="application/rss+xml">`).
pub fn named_in(html: &str, base: &url::Url) -> Option<String> {
    let page = scraper::Html::parse_document(html);
    let q = scraper::Selector::parse("link[rel~='alternate'][href]").ok()?;
    let mut found: Vec<(bool, String)> = page
        .select(&q)
        .filter(|l| {
            l.value().attr("type").is_some_and(|t| {
                matches!(
                    t.trim(),
                    "application/rss+xml" | "application/atom+xml" | "application/feed+json"
                )
            })
        })
        .filter_map(|l| {
            let to = base.join(l.value().attr("href")?).ok()?.to_string();
            let about = l.value().attr("title").unwrap_or("").to_lowercase();
            // (a blog names its comments' feed as well)
            Some((about.contains("comment") || to.contains("comments"), to))
        })
        .collect();
    found.sort_by_key(|f| f.0);
    found.into_iter().next().map(|f| f.1)
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// An entry as a web page of its own, with what the feed says of it.
fn page_of(feed: &str, lang: Option<&str>, e: &Entry) -> String {
    let mut out = e
        .link
        .as_deref()
        .map(fusion_documents::markup::saved_note)
        .unwrap_or_default();
    let meta = |k: &str, v: &str| format!("<meta {k} content=\"{}\">\n", esc(v));
    out.push_str(&format!(
        "<!DOCTYPE html>\n<html{}>\n<head>\n<meta charset=\"utf-8\">\n<title>{}</title>\n",
        lang.map(|l| format!(" lang=\"{}\"", esc(l)))
            .unwrap_or_default(),
        esc(&e.title)
    ));
    if let Some(a) = &e.author {
        out.push_str(&meta("name=\"author\"", a));
    }
    if let Some(t) = e.at {
        let d = pycompat_date(t);
        out.push_str(&meta("property=\"article:published_time\"", &d));
    }
    out.push_str(&meta("property=\"og:site_name\"", feed));
    // (scripts in an entry are never run: nothing here is shown as a page of Fusion's own)
    out.push_str(&format!(
        "</head>\n<body>\n<article>\n<h1>{}</h1>\n{}\n</article>\n</body>\n</html>\n",
        esc(&e.title),
        e.body
    ));
    out
}

fn pycompat_date(t: i64) -> String {
    let days = t.div_euclid(86_400);
    let s = t.rem_euclid(86_400);
    // (days to a date: Howard Hinnant's civil_from_days)
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        s / 3600,
        s % 3600 / 60,
        s % 60
    )
}

/// Which of a feed's entries are new, oldest first; the first time, its last `first`.
pub fn fresh(
    entries: &[Entry],
    seen: Option<&Vec<String>>,
    first: usize,
) -> (Vec<Entry>, Vec<String>) {
    let mut newest: Vec<&Entry> = entries.iter().collect();
    // (feeds without dates list the newest first)
    newest.sort_by_key(|e| std::cmp::Reverse(e.at.unwrap_or(i64::MAX)));
    let mut keys = std::collections::HashSet::new();
    let mut take: Vec<Entry> = newest
        .into_iter()
        .filter(|e| keys.insert(short(&e.key)))
        .filter(|e| seen.is_none_or(|s| !s.contains(&short(&e.key))))
        .cloned()
        .collect();
    let mut passed = Vec::new();
    if seen.is_none() && take.len() > first {
        passed = take
            .split_off(first)
            .iter()
            .map(|e| short(&e.key))
            .collect();
    }
    take.reverse();
    take.truncate(AT_ONCE);
    (take, passed)
}

async fn fetched(
    settings: &WebSettings,
    url: &str,
    most: usize,
    takes: fn(&str) -> bool,
) -> Result<web::Fetched, String> {
    let got = web::fetch(settings, url, most, takes, &CancellationToken::new()).await?;
    if got.cut {
        return Err(format!("it's larger than {} MB", most >> 20));
    }
    Ok(got)
}

fn feedlike(k: &str) -> bool {
    k.is_empty()
        || k.contains("xml")
        || k.contains("rss")
        || k.contains("html")
        || k.contains("json")
        || k.starts_with("text/")
        || k.starts_with("application/octet-stream")
}

/// The feed at an address, or the one its page names: its own address, and what it holds.
async fn find(settings: &WebSettings, typed: &str) -> Result<(String, Read), String> {
    let address = if typed.contains("://") {
        // (links that open a podcast app or a feed reader)
        typed
            .replacen("feed://", "https://", 1)
            .replacen("podcast://", "https://", 1)
    } else {
        format!("https://{}", typed.trim_start_matches("feed:"))
    };
    let got = fetched(settings, &address, FEED_BYTES, feedlike).await?;
    if let Some(r) = read(&got.body, got.url.as_str()) {
        return Ok((got.url.to_string(), r));
    }
    let html = String::from_utf8_lossy(&got.body);
    let Some(to) = named_in(&html, &got.url) else {
        return Err(
            "This site doesn't name a feed to follow. Paste the address of its RSS feed if you know it, or add single pages with Paste a link."
                .into(),
        );
    };
    let got = fetched(settings, &to, FEED_BYTES, feedlike).await?;
    match read(&got.body, got.url.as_str()) {
        Some(r) => Ok((got.url.to_string(), r)),
        None => Err(format!(
            "What this site names as its feed ({to}) isn't one."
        )),
    }
}

/// An entry kept as a file; what it's called.
async fn keep(
    settings: &WebSettings,
    folder: &Path,
    f: &Feed,
    lang: Option<&str>,
    e: &Entry,
) -> Result<(), String> {
    let title = if e.title.is_empty() {
        f.title.as_str()
    } else {
        e.title.as_str()
    };
    let name =
        |ext: &str| added::safe_name(&format!("{}.{ext}", title.replace(['.', '/', '\\'], " ")));
    let (name, body) = match &e.episode {
        Some((url, kind)) if f.episodes => {
            let got = fetched(settings, url, EPISODE_BYTES, |k| {
                k.is_empty()
                    || k.starts_with("audio/")
                    || k.starts_with("video/")
                    || k.contains("octet-stream")
            })
            .await?;
            let ext = match kind.as_str() {
                "audio/mpeg" | "audio/mp3" => "mp3",
                "audio/ogg" => "ogg",
                "audio/opus" => "opus",
                "audio/wav" | "audio/x-wav" => "wav",
                "audio/flac" => "flac",
                "video/mp4" | "video/x-m4v" => "mp4",
                "video/webm" => "webm",
                "video/quicktime" => "mov",
                k if k.starts_with("video/") => "mp4",
                _ => "m4a",
            };
            (name(ext), got.body)
        }
        _ => {
            let words = scraper::Html::parse_fragment(&e.body)
                .root_element()
                .text()
                .map(|t| t.trim().len())
                .sum::<usize>();
            let page = match &e.link {
                Some(l) if words < WHOLE => {
                    fetched(settings, l, PAGE_BYTES, |k| k.contains("html"))
                        .await
                        .ok()
                }
                _ => None,
            };
            let html = match page {
                Some(p) => {
                    let mut b = fusion_documents::markup::saved_note(p.url.as_str()).into_bytes();
                    b.extend_from_slice(&p.body);
                    b
                }
                // a page that can't be had: what the feed says of it
                None => page_of(&f.title, lang, e).into_bytes(),
            };
            (name("html"), html)
        }
    };
    let folder = folder.join(added::safe_name(&if f.title.is_empty() {
        f.id.clone()
    } else {
        f.title.replace(['.', '/', '\\'], " ")
    }));
    let written =
        e.at.and_then(|t| u64::try_from(t).ok())
            .and_then(|t| UNIX_EPOCH.checked_add(Duration::from_secs(t)));
    tokio::task::spawn_blocking(move || {
        std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
        let part = added::part_in(&folder);
        let settle = added::settle(&added::api());
        std::fs::write(&part, &body)
            .and_then(|()| added::keep(&folder, &part, &name, written, settle))
            .map(|_| ())
            .map_err(|e| {
                let _ = std::fs::remove_file(&part);
                format!("{name} wasn't kept: {e}")
            })
    })
    .await
    .map_err(|_| "keeping it stopped part way".to_string())?
}

/// One look at one feed: what's new is kept. How many came.
async fn look(settings: &WebSettings, home: &Path, f: &Feed) -> Result<usize, String> {
    let got = fetched(settings, &f.url, FEED_BYTES, feedlike).await?;
    let r =
        read(&got.body, got.url.as_str()).ok_or("what this address gives isn't a feed any more")?;
    let seen: BTreeMap<String, Vec<String>> = load(home, SEEN)?;
    let (take, passed) = fresh(&r.entries, seen.get(&f.id), f.first);
    let folder = home.join(FOLDER);
    let mut done = passed;
    let mut kept = 0;
    let mut failed = None;
    for e in &take {
        match keep(settings, &folder, f, r.lang.as_deref(), e).await {
            Ok(()) => {
                kept += 1;
                done.push(short(&e.key));
            }
            // (tried again at the next look)
            Err(why) => failed = Some(format!("{}: {why}", e.title)),
        }
    }
    {
        let _held = FILES.lock().unwrap_or_else(PoisonError::into_inner);
        let mut seen: BTreeMap<String, Vec<String>> = load(home, SEEN)?;
        let mine = seen.entry(f.id.clone()).or_default();
        mine.extend(done);
        let over = mine
            .len()
            .saturating_sub(REMEMBERED.max(r.entries.len() * 2));
        mine.drain(..over);
        store(home, SEEN, &seen)?;
    }
    if kept > 0 {
        tokio::task::spawn_blocking(move || {
            added::take_in(&added::api(), &folder, &json!({"kinds": added::KINDS}))
                .map_err(|e| format!("Fusion's folder: {e}"))
        })
        .await
        .map_err(|_| "taking them in stopped part way".to_string())??;
    }
    match failed {
        Some(why) if kept == 0 => Err(why),
        _ => Ok(kept),
    }
}

/// Looks at the feeds that are due (or every one that's on), one after the other.
async fn look_at(settings: &WebSettings, only: Option<&str>, due: bool) -> Result<usize, String> {
    let _one = LOOKING.lock().await;
    let home = home();
    let t = now();
    let mut all = 0;
    for f in list(&home)? {
        // (paused: what's due is looked at after Resume; a press of the button still looks)
        if due && fusion_reads::rest::state().is_some() {
            break;
        }
        let waits = f64::from(f.every.max(1)) * 3600.0;
        if !f.on
            || only.is_some_and(|id| id != f.id)
            || (due && f.checked.is_some_and(|c| t - c < waits))
        {
            continue;
        }
        let got = look(settings, &home, &f).await;
        change(&home, |feeds| {
            if let Some(x) = feeds.iter_mut().find(|x| x.id == f.id) {
                x.checked = Some(now());
                match &got {
                    Ok(n) => {
                        x.error = None;
                        x.taken += *n as u64;
                        if *n > 0 {
                            x.last = Some(now());
                        }
                    }
                    Err(e) => x.error = Some(e.clone()),
                }
            }
            Ok(())
        })?;
        all += got.unwrap_or(0);
    }
    Ok(all)
}

pub fn router(state: AskState) -> Router<Original> {
    let s = state.clone();
    // (the router is also built without a runtime, to look at its routes)
    if let Ok(now) = tokio::runtime::Handle::try_current() {
        now.spawn(async move {
            // (after the app has started; then each feed by its own hours)
            tokio::time::sleep(Duration::from_secs(45)).await;
            loop {
                if let Err(e) = look_at(&s.ask.web_settings(), None, true).await {
                    fusion_reads::logs::warning(&format!("feeds: {e}"));
                }
                tokio::time::sleep(Duration::from_secs(300)).await;
            }
        });
    }
    Router::new()
        .route("/api/feeds", get(all).post(follow))
        .route("/api/feeds/check", post(check))
        .route("/api/feeds/import", post(import))
        .route("/api/feeds/{id}", patch(set).delete(stop))
        .with_state(state)
}

fn answer(r: Result<Value, String>) -> Response {
    match r {
        Ok(v) => ok(v),
        Err(e) => fail(StatusCode::BAD_REQUEST, &e),
    }
}

/// `GET /api/feeds`: `{feeds: [...], folder}`.
async fn all(State(s): State<AskState>, m: Method, h: HeaderMap) -> Response {
    if let Err(r) = s.guard.check(&m, &h) {
        return r.into_response();
    }
    let home = home();
    answer(list(&home).map(|f| json!({"feeds": f, "folder": home.join(FOLDER)})))
}

fn new_feed(url: String, title: String, site: Option<String>, body: &Value) -> Feed {
    Feed {
        id: short(&url),
        url,
        title,
        site,
        on: true,
        episodes: body["episodes"].as_bool().unwrap_or(true),
        every: hours(&body["every"]).unwrap_or(1),
        first: body["first"]
            .as_u64()
            .map_or(5, |n| usize::try_from(n.min(100)).unwrap_or(5)),
        added: now(),
        ..Feed::default()
    }
}

fn hours(v: &Value) -> Option<u32> {
    v.as_u64()
        .map(|n| u32::try_from(n.clamp(1, 24 * 30)).unwrap_or(1))
}

/// `POST /api/feeds` `{url, first, episodes, every}`: follow a site, a feed or a podcast; its last `first` entries
/// come in now.
async fn follow(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> Response {
    if let Err(r) = s.guard.check(&m, &h) {
        return r.into_response();
    }
    let typed = body["url"].as_str().unwrap_or_default().trim();
    if typed.is_empty() {
        return fail(
            StatusCode::BAD_REQUEST,
            "url: the site, feed or podcast to follow",
        );
    }
    let settings = s.ask.web_settings();
    let (url, r) = match find(&settings, typed).await {
        Ok(f) => f,
        Err(e) => return fail(StatusCode::BAD_REQUEST, &e),
    };
    let title = if r.title.is_empty() {
        url.clone()
    } else {
        r.title
    };
    let f = new_feed(url, title, r.site, &body);
    let made = change(&home(), |feeds| {
        if feeds.iter().any(|x| x.id == f.id) {
            return Err(format!("You follow {} already.", f.title));
        }
        feeds.push(f.clone());
        Ok(json!({"feed": f}))
    });
    if made.is_ok() {
        tokio::spawn(async move { look_at(&settings, Some(&f.id), false).await });
    }
    answer(made)
}

/// `POST /api/feeds/check` `{id?}`: look now.
async fn check(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> Response {
    if let Err(r) = s.guard.check(&m, &h) {
        return r.into_response();
    }
    let got = look_at(&s.ask.web_settings(), body["id"].as_str(), false).await;
    answer(got.map(|n| json!({"taken": n})))
}

/// `PATCH /api/feeds/{id}` `{title, on, episodes, every}`.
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
    answer(change(&home(), |feeds| {
        let f = feeds
            .iter_mut()
            .find(|f| f.id == id)
            .ok_or("You don't follow that any more.")?;
        if let Some(t) = body["title"]
            .as_str()
            .map(str::trim)
            .filter(|t| !t.is_empty())
        {
            f.title = t.to_string();
        }
        if let Some(on) = body["on"].as_bool() {
            f.on = on;
        }
        if let Some(e) = body["episodes"].as_bool() {
            f.episodes = e;
        }
        if let Some(n) = hours(&body["every"]) {
            f.every = n;
        }
        Ok(json!({"feed": f}))
    }))
}

/// `DELETE /api/feeds/{id}`: stop following; what it brought stays.
async fn stop(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    UrlPath(id): UrlPath<String>,
) -> Response {
    if let Err(r) = s.guard.check(&m, &h) {
        return r.into_response();
    }
    answer(change(&home(), |feeds| {
        feeds.retain(|f| f.id != id);
        Ok(json!({"ok": true}))
    }))
}

/// The feeds in another reader's list (OPML): address and title.
pub fn opml(text: &str) -> Vec<(String, String)> {
    let page = scraper::Html::parse_document(text);
    let Ok(q) = scraper::Selector::parse("outline") else {
        return Vec::new();
    };
    let mut out: Vec<(String, String)> = Vec::new();
    for o in page.select(&q) {
        let at = |k: &str| o.value().attr(k).map(str::trim).filter(|v| !v.is_empty());
        // (HTML's reader makes attribute names lower case)
        if let Some(u) = at("xmlurl").filter(|u| u.starts_with("http"))
            && !out.iter().any(|(x, _)| x == u)
        {
            out.push((
                u.to_string(),
                at("title").or_else(|| at("text")).unwrap_or(u).to_string(),
            ));
        }
    }
    out
}

/// `POST /api/feeds/import` `{opml, first}`: every feed in another reader's exported list.
async fn import(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> Response {
    if let Err(r) = s.guard.check(&m, &h) {
        return r.into_response();
    }
    let found = opml(body["opml"].as_str().unwrap_or_default());
    if found.is_empty() {
        return fail(
            StatusCode::BAD_REQUEST,
            "There are no feeds in that file. Export your list from your reader or podcast app as OPML.",
        );
    }
    let r = change(&home(), |feeds| {
        let mut n = 0;
        for (url, title) in &found {
            let f = new_feed(url.clone(), title.clone(), None, &body);
            if !feeds.iter().any(|x| x.id == f.id) {
                feeds.push(f);
                n += 1;
            }
        }
        Ok(json!({"added": n, "already": found.len() - n}))
    });
    if r.is_ok() {
        let settings = s.ask.web_settings();
        tokio::spawn(async move { look_at(&settings, None, true).await });
    }
    answer(r)
}

#[cfg(test)]
mod tests {
    use super::*;

    const RSS: &str = r#"<?xml version="1.0"?><rss version="2.0"><channel><title>Garden &amp; Home</title>
<link>https://garden.example/</link><language>en</language>
<item><title>Roses</title><link>https://garden.example/roses</link><guid>r1</guid><pubDate>Mon, 05 Oct 2026 09:30:00 GMT</pubDate><description>&lt;p&gt;Prune &lt;b&gt;now&lt;/b&gt;&lt;/p&gt;</description></item>
<item><title>Episode 2</title><guid>e2</guid><pubDate>Tue, 06 Oct 2026 09:30:00 GMT</pubDate><enclosure url="https://garden.example/2.mp3" type="audio/mpeg" length="9"/></item>
</channel></rss>"#;

    #[test]
    fn a_feed_and_what_is_new_in_it() {
        let r = read(RSS.as_bytes(), "https://garden.example/feed").unwrap();
        assert_eq!(r.title, "Garden & Home");
        assert_eq!(r.site.as_deref(), Some("https://garden.example/"));
        assert_eq!(r.entries[0].body, "<p>Prune <b>now</b></p>");
        assert_eq!(
            r.entries[1].episode,
            Some(("https://garden.example/2.mp3".into(), "audio/mpeg".into()))
        );
        let (take, passed) = fresh(&r.entries, None, 1);
        assert_eq!(take[0].title, "Episode 2", "the newest first time");
        assert_eq!(passed, [short("r1")], "the older ones are left for good");
        let (take, _) = fresh(&r.entries, Some(&vec![short("r1")]), 1);
        assert_eq!(take.len(), 1);
        assert!(
            fresh(&r.entries, Some(&vec![short("r1"), short("e2")]), 5)
                .0
                .is_empty()
        );
        assert!(read(b"<html><body>hi</body></html>", "https://a.example").is_none());
    }

    #[test]
    fn an_entry_is_a_page_that_knows_where_it_came_from() {
        let r = read(RSS.as_bytes(), "https://garden.example/feed").unwrap();
        let d =
            fusion_documents::markup::html(&page_of(&r.title, r.lang.as_deref(), &r.entries[0]));
        let f = d.facts();
        assert_eq!(f["title"], json!("Roses"));
        assert_eq!(f["dated"], json!(1_791_192_600.0));
        assert_eq!(f["document"]["url"], json!("https://garden.example/roses"));
        assert_eq!(f["document"]["site"], json!("Garden & Home"));
        assert!(d.text().contains("Prune now"), "{}", d.text());
    }

    #[test]
    fn the_feed_a_page_names_and_a_readers_list() {
        let base = url::Url::parse("https://garden.example/blog/").unwrap();
        let html = r#"<head><link rel="alternate" type="application/rss+xml" title="Comments" href="/comments/feed">
<link rel="alternate" type="application/atom+xml" href="feed.xml"><link rel="alternate" hreflang="de" href="/de"></head>"#;
        assert_eq!(
            named_in(html, &base).as_deref(),
            Some("https://garden.example/blog/feed.xml")
        );
        assert_eq!(named_in("<p>hi</p>", &base), None);
        let list = r#"<opml version="2.0"><body><outline text="Home"><outline text="Garden" xmlUrl="https://garden.example/feed" type="rss"/>
<outline title="B" text="b" xmlUrl="https://b.example/rss"/></outline></body></opml>"#;
        assert_eq!(
            opml(list),
            [
                ("https://garden.example/feed".into(), "Garden".into()),
                ("https://b.example/rss".into(), "B".into())
            ]
        );
    }
}
