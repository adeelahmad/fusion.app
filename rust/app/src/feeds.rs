//! Websites and podcasts followed (`/api/feeds…`): RSS, Atom and JSON feeds, looked at by themselves. Each new entry
//! is kept as a web page (or an episode as its recording) in `<home>/feeds`, a watched folder like `added`, so what
//! happens to a new page or recording happens to these: nothing here reads or catalogues them.
//!
//! What is followed is in `<home>/feeds.json`; what each has given already in `<home>/feeds-seen.json`, so an entry
//! comes in once, even when its file is deleted later. Each post is listed in the catalogue too ([`posts`]), read or not,
//! starred or not: that's the Feeds page (ADR-206).

pub mod posts;
mod words;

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

pub const ROUTES: [&str; 12] = [
    "GET /api/feeds",
    "POST /api/feeds",
    "PATCH /api/feeds/{id}",
    "DELETE /api/feeds/{id}",
    "POST /api/feeds/check",
    "POST /api/feeds/import",
    "GET /api/feeds/export",
    "GET /api/feeds/posts",
    "POST /api/feeds/posts",
    "GET /api/feeds/posts/{id}",
    "GET /api/feeds/posts/{id}/html",
    "POST /api/feeds/posts/{id}/keep",
];

/// The folder in Fusion's home that keeps what they bring.
pub const FOLDER: &str = "feeds";
const FILE: &str = "feeds.json";
const SEEN: &str = "feeds-seen.json";
/// A feed itself is small; an episode may be long.
const FEED_BYTES: usize = 48 << 20;
/// A feed this large (a daily podcast's, with every episode it ever had) is looked at twice a day at most.
const LARGE: usize = 4 << 20;
const PAGE_BYTES: usize = 8 << 20;
const EPISODE_BYTES: usize = 400 << 20;
/// What an entry says itself is kept without asking its site for the page when it's at least this long.
const WHOLE: usize = 1500;
/// What a post says of a page on somebody else's site is the post when it's at least this long; else the page is.
const OF_ANOTHER: usize = 300;
/// New entries taken from one feed at one look: the rest wait for the next.
const AT_ONCE: usize = 30;
/// Entries remembered for each feed.
const REMEMBERED: usize = 5000;
/// Feeds asked at the same time.
const TOGETHER: usize = 6;
/// Where a site that names no feed usually has one.
const USUAL: [&str; 5] = ["feed", "rss.xml", "feed.xml", "atom.xml", "index.xml"];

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
    /// Its posts are only listed: one comes into the library when it's starred or kept by hand.
    pub leave: bool,
    /// The group it's in, if any.
    pub group: Option<String>,
    /// Hours between looks.
    pub every: u32,
    /// How many of its past entries were asked for.
    pub first: usize,
    pub added: f64,
    pub checked: Option<f64>,
    pub taken: u64,
    pub last: Option<f64>,
    pub error: Option<String>,
    /// It's [`LARGE`].
    pub large: bool,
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
    pub picture: Option<String>,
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
    match fusion_crypt::door::read_to_string(home.join(file)) {
        Ok(s) => serde_json::from_str(&s)
            .map_err(|e| format!("{file} in Fusion's folder can't be read: {e}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(T::default()),
        Err(e) => Err(format!("{file} in Fusion's folder can't be read: {e}")),
    }
}

fn store<T: Serialize>(home: &Path, file: &str, v: &T) -> Result<(), String> {
    let text = serde_json::to_string_pretty(v).map_err(|e| e.to_string())?;
    fusion_reads::sidecars::write_kept(&home.join(file), &text)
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

/// Work on the catalogue, off the threads that answer.
async fn aside<T: Send + 'static>(
    f: impl FnOnce(&fusion_catalogue::Store) -> fusion_config::Result<T> + Send + 'static,
) -> Result<T, String> {
    tokio::task::spawn_blocking(move || {
        let st = added::api().store().map_err(|e| e.message)?;
        f(&st).map_err(|e| e.message)
    })
    .await
    .map_err(|_| "it stopped part way".to_string())?
}

/// Pages that show feeds look again.
fn changed() {
    use fusion_reads::py::{dict, s};
    added::api().publish(&dict([("type", s("feeds.changed"))]));
}

/// Words cut at a space, for a line in a list.
fn cut(text: &str, most: usize) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.chars().count() <= most {
        return text;
    }
    let mut out: String = text.chars().take(most).collect();
    if let Some(at) = out.rfind(' ').filter(|at| *at > most / 2) {
        out.truncate(at);
    }
    out.push('…');
    out
}

/// An HTML fragment's words.
fn plain(html: &str) -> String {
    use scraper::{ElementRef, Node};
    const WITHIN: [&str; 14] = [
        "a", "abbr", "b", "code", "em", "i", "mark", "q", "s", "small", "span", "strong", "sub",
        "sup",
    ];
    // (a paragraph's end is a space, a link's isn't)
    let apart = |n: &Node| n.as_element().is_some_and(|e| !WITHIN.contains(&e.name()));
    let page = scraper::Html::parse_fragment(html);
    let mut out = String::new();
    for n in page.root_element().descendants() {
        if let Some(t) = n.value().as_text() {
            let code = n
                .parent()
                .and_then(ElementRef::wrap)
                .is_some_and(|e| matches!(e.value().name(), "script" | "style"));
            if code {
                continue;
            }
            if n.prev_sibling().is_some_and(|b| apart(b.value())) {
                out.push(' ');
            }
            out.push_str(t);
        } else if apart(n.value()) {
            out.push(' ');
        }
    }
    out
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
    let named = |t: &feed_rs::model::Text| {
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
            let title = e.title.as_ref().map(named).unwrap_or_default();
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
            // (a video's words are with its picture)
            let body = if body.trim().is_empty() {
                e.media
                    .iter()
                    .find_map(|m| m.description.as_ref())
                    .map(|d| fusion_mail::html::of_text(&d.content))
                    .unwrap_or_default()
            } else {
                body
            };
            let picture = e
                .media
                .iter()
                .flat_map(|m| &m.thumbnails)
                .map(|t| t.image.uri.clone())
                .chain(e.media.iter().flat_map(|m| &m.content).filter_map(|c| {
                    c.content_type
                        .as_ref()
                        .is_some_and(|k| k.to_string().starts_with("image/"))
                        .then(|| c.url.as_ref().map(ToString::to_string))
                        .flatten()
                }))
                .chain(first_picture(&body))
                .find(|u| u.starts_with("https://"));
            let key = if e.id.is_empty() {
                link.clone().unwrap_or_else(|| title.clone())
            } else {
                e.id.clone()
            };
            // (short posts often have no title: their first words are)
            let title = if title.is_empty() {
                cut(&plain(&body), 90)
            } else {
                title
            };
            Entry {
                key,
                picture,
                author: e
                    .authors
                    .iter()
                    .map(|a| a.name.trim())
                    .find(|a| !a.is_empty() && *a != "author")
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
        title: f.title.as_ref().map(named).unwrap_or_default(),
        site: web(&f.links),
        lang: f.language,
        entries,
    })
}

fn first_picture(body: &str) -> Option<String> {
    let q = scraper::Selector::parse("img[src]").ok()?;
    scraper::Html::parse_fragment(body)
        .select(&q)
        .find(|i| {
            // (a dot that counts readers)
            !["width", "height"]
                .iter()
                .any(|k| matches!(i.attr(k), Some("0" | "1")))
        })
        .and_then(|i| i.attr("src").map(str::to_string))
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
/// The feed of a big site whose pages don't name it.
fn known(address: &str) -> Option<String> {
    let u = url::Url::parse(address).ok()?;
    let host = u.host_str()?.trim_start_matches("www.");
    let path = u.path().trim_matches('/');
    let parts: Vec<&str> = path.split('/').collect();
    match (host, parts.as_slice()) {
        ("reddit.com" | "old.reddit.com", ["r" | "u" | "user", _, ..])
            if !path.ends_with(".rss") =>
        {
            Some(format!("https://www.reddit.com/{path}/.rss"))
        }
        ("bbc.com" | "bbc.co.uk", ["news" | "sport", ..]) => {
            Some(format!("https://feeds.bbci.co.uk/{path}/rss.xml"))
        }
        ("bbc.com" | "bbc.co.uk", [""]) => Some("https://feeds.bbci.co.uk/news/rss.xml".into()),
        ("github.com", [_, _]) => Some(format!("https://github.com/{path}/releases.atom")),
        _ => None,
    }
}

/// Links on a page that look like they go to a feed, for a site that doesn't name one: the first three.
fn linked_in(html: &str, base: &url::Url) -> Vec<String> {
    let Ok(links) = scraper::Selector::parse("a[href]") else {
        return Vec::new();
    };
    let mut found: Vec<String> = Vec::new();
    for a in scraper::Html::parse_document(html).select(&links) {
        let Some(u) = a.attr("href").and_then(|h| base.join(h).ok()) else {
            continue;
        };
        let p = u.path().trim_end_matches('/').to_ascii_lowercase();
        let to = u.to_string();
        if [
            "/rss", "/feed", ".rss", "/atom", "rss.xml", "feed.xml", "atom.xml",
        ]
        .iter()
        .any(|x| p.ends_with(x))
            && !found.contains(&to)
        {
            found.push(to);
            if found.len() == 3 {
                break;
            }
        }
    }
    found
}

async fn find(settings: &WebSettings, typed: &str) -> Result<(String, Read), String> {
    let address = if typed.contains("://") {
        // (links that open a podcast app or a feed reader)
        typed
            .replacen("feed://", "https://", 1)
            .replacen("podcast://", "https://", 1)
    } else {
        format!("https://{}", typed.trim_start_matches("feed:"))
    };
    let mut why = None;
    if let Some(to) = known(&address) {
        match fetched(settings, &to, FEED_BYTES, feedlike).await {
            Ok(got) => {
                if let Some(r) = read(&got.body, got.url.as_str()) {
                    return Ok((got.url.to_string(), r));
                }
            }
            Err(e) => why = Some(e),
        }
    }
    let got = fetched(settings, &address, FEED_BYTES, feedlike).await?;
    if let Some(r) = read(&got.body, got.url.as_str()) {
        return Ok((got.url.to_string(), r));
    }
    let html = String::from_utf8_lossy(&got.body);
    let Some(to) = named_in(&html, &got.url) else {
        let usual = USUAL
            .iter()
            .filter_map(|p| got.url.join(&format!("/{p}")).ok())
            .map(|u| u.to_string());
        for to in linked_in(&html, &got.url).into_iter().chain(usual) {
            if let Ok(g) = fetched(settings, &to, FEED_BYTES, feedlike).await
                && let Some(r) = read(&g.body, g.url.as_str())
                && !r.entries.is_empty()
            {
                return Ok((g.url.to_string(), r));
            }
        }
        return Err(why.map_or_else(
            || {
                "This site doesn't name a feed to follow. Paste the address of its RSS feed if you know it, or add single pages with Paste a link.".to_string()
            },
            |e| format!("This site has a feed but didn't give it: {e}. Try again later."),
        ));
    };
    let got = fetched(settings, &to, FEED_BYTES, feedlike).await?;
    match read(&got.body, got.url.as_str()) {
        Some(r) => Ok((got.url.to_string(), r)),
        None => Err(format!(
            "What this site names as its feed ({to}) isn't one."
        )),
    }
}

/// Where an entry is kept, and whether that file has its words as the feed gave them.
struct Kept {
    path: String,
    holds: bool,
    /// How its page starts, when it was fetched: some feeds say nothing of a post.
    first: Option<String>,
}

/// An entry kept as a file.
async fn keep(
    settings: &WebSettings,
    folder: &Path,
    f: &Feed,
    lang: Option<&str>,
    e: &Entry,
) -> Result<Kept, String> {
    let title = if e.title.is_empty() {
        f.title.as_str()
    } else {
        e.title.as_str()
    };
    let name =
        |ext: &str| added::safe_name(&format!("{}.{ext}", title.replace(['.', '/', '\\'], " ")));
    let (name, body, holds, first) = match &e.episode {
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
            (name(ext), got.body, false, None)
        }
        _ => {
            let words = scraper::Html::parse_fragment(&e.body)
                .root_element()
                .text()
                .map(|t| t.trim().len())
                .sum::<usize>();
            let page = match &e.link {
                Some(l)
                    if words
                        < if elsewhere(l, f.site.as_deref()) {
                            OF_ANOTHER
                        } else {
                            WHOLE
                        } =>
                {
                    fetched(settings, l, PAGE_BYTES, |k| k.contains("html"))
                        .await
                        .ok()
                }
                _ => None,
            };
            // (a page that can't be had, or has no article in it: what the feed says of it)
            let (page, first) = match page {
                Some(p) => {
                    let (own, title, url) = (e.body.clone(), e.title.clone(), p.url.to_string());
                    tokio::task::spawn_blocking(move || {
                        let (text, _) = fusion_documents::plain::decode(&p.body);
                        match words::better(Some(&text), Some(&own), Some(&url), &title) {
                            words::Better::Page(a) => (Some(p), Some(cut(&plain(&a), 280))),
                            words::Better::Own(_) => (None, None),
                        }
                    })
                    .await
                    .map_err(|_| "reading its page stopped part way".to_string())?
                }
                None => (None, None),
            };
            let holds = page.is_none();
            let html = match page {
                Some(p) => {
                    let mut b = fusion_documents::markup::saved_note(p.url.as_str()).into_bytes();
                    b.extend_from_slice(&p.body);
                    b
                }
                None => page_of(&f.title, lang, e).into_bytes(),
            };
            (name("html"), html, holds, first)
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
            .map(|(p, _)| {
                // (as the catalogue will name it)
                let p = p.to_string_lossy();
                Kept {
                    path: fusion_config::path::resolve(&p).unwrap_or_else(|_| p.into_owned()),
                    holds,
                    first,
                }
            })
            .map_err(|e| {
                let _ = std::fs::remove_file(&part);
                format!("{name} wasn't kept: {e}")
            })
    })
    .await
    .map_err(|_| "keeping it stopped part way".to_string())?
}

/// Whether a post's link goes to another site than its feed's: a post about somebody else's page.
fn elsewhere(link: &str, site: Option<&str>) -> bool {
    let host = |u: &str| {
        url::Url::parse(u).ok().and_then(|u| {
            u.host_str()
                .map(|h| h.trim_start_matches("www.").to_string())
        })
    };
    matches!((host(link), site.and_then(host)), (Some(a), Some(b))
        if a != b && !a.ends_with(&format!(".{b}")) && !b.ends_with(&format!(".{a}")))
}

/// An entry as it's listed.
fn listed(e: &Entry, kept: Option<Kept>, read: bool) -> posts::New {
    let (path, holds, first) =
        kept.map_or((None, false, None), |k| (Some(k.path), k.holds, k.first));
    let said = cut(&plain(&e.body), 280);
    posts::New {
        key: short(&e.key),
        title: e.title.clone(),
        link: e.link.clone(),
        author: e.author.clone(),
        #[expect(clippy::cast_precision_loss, reason = "seconds since 1970")]
        dated: e.at.map(|t| t as f64),
        snippet: first.filter(|_| said.len() < 40).unwrap_or(said),
        picture: e.picture.clone(),
        body: (!holds && !e.body.trim().is_empty()).then(|| e.body.clone()),
        episode: e.episode.clone(),
        path,
        read,
    }
}

/// The files kept are looked at now, not at the folder's next turn.
async fn take_in(home: &Path) -> Result<(), String> {
    let folder = home.join(FOLDER);
    tokio::task::spawn_blocking(move || {
        added::take_in(&added::api(), &folder, &json!({"kinds": added::KINDS}))
            .map_err(|e| format!("Fusion's folder: {e}"))
    })
    .await
    .map_err(|_| "taking them in stopped part way".to_string())?
}

/// One look at one feed: what's new is listed, and kept unless it's left. How many came.
async fn look(settings: &WebSettings, home: &Path, f: &Feed) -> Result<(usize, bool), String> {
    let got = fetched(settings, &f.url, FEED_BYTES, feedlike).await?;
    let large = got.body.len() > LARGE;
    let r =
        read(&got.body, got.url.as_str()).ok_or("what this address gives isn't a feed any more")?;
    let mine = {
        let _held = FILES.lock().unwrap_or_else(PoisonError::into_inner);
        load::<BTreeMap<String, Vec<String>>>(home, SEEN)?.remove(&f.id)
    };
    let (take, passed) = fresh(&r.entries, mine.as_ref(), f.first);
    let folder = home.join(FOLDER);
    let mut done = passed;
    let (mut kept, mut files) = (0, 0);
    let mut failed = None;
    let mut new = Vec::new();
    for e in &take {
        let k = if f.leave {
            Ok(None)
        } else {
            keep(settings, &folder, f, r.lang.as_deref(), e)
                .await
                .map(Some)
        };
        match k {
            Ok(k) => {
                kept += 1;
                files += usize::from(k.is_some());
                done.push(short(&e.key));
                new.push(listed(e, k, false));
            }
            // (tried again at the next look)
            Err(why) => failed = Some(format!("{}: {why}", e.title)),
        }
    }
    list_them(home, f, &r, new, mine.as_deref().unwrap_or_default(), &done).await?;
    // (nothing new is nothing to write: a list of what was seen may be long)
    if !done.is_empty() || mine.is_none() {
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
    if files > 0 {
        take_in(home).await?;
    }
    match failed {
        Some(why) if kept == 0 => Err(why),
        _ => Ok((kept, large)),
    }
}

/// Lists what came. The past posts still in the feed are listed as well, as read: so a feed just followed isn't a page
/// with five lines, and what came before posts were listed is there.
async fn list_them(
    home: &Path,
    f: &Feed,
    r: &Read,
    mut new: Vec<posts::New>,
    seen: &[String],
    done: &[String],
) -> Result<(), String> {
    let still: Vec<String> = r.entries.iter().map(|e| short(&e.key)).collect();
    let mut past: Vec<Entry> = r
        .entries
        .iter()
        .zip(&still)
        .filter(|(_, k)| !new.iter().any(|n| n.key == **k))
        // (one neither seen nor done failed, or waits for the next look)
        .filter(|(_, k)| seen.contains(k) || done.contains(k))
        .map(|(e, _)| e.clone())
        .collect();
    past.sort_by_key(|e| std::cmp::Reverse(e.at.unwrap_or(i64::MAX)));
    let (id, site) = (f.id.clone(), f.title.clone());
    // (as the catalogue writes it: the home itself may be a link)
    let folder = home.join(FOLDER);
    let folder = fusion_config::path::resolve(&folder.to_string_lossy())
        .unwrap_or_else(|_| folder.to_string_lossy().into_owned());
    aside(move |st| {
        let known = posts::keys(st, &id)?;
        for e in past.into_iter().take(posts::PAST) {
            if known.contains(&short(&e.key)) {
                continue;
            }
            let mut p = listed(&e, None, true);
            if let Some(l) = &e.link {
                p.path = posts::file_of(st, l, &folder)?;
            }
            new.push(p);
        }
        posts::came(st, &id, &site, &new, &still, now())?;
        posts::settle(st)
    })
    .await
}

/// Looks at the feeds that are due (or every one that's on), a few at a time.
async fn look_at(settings: &WebSettings, only: Option<&str>, due: bool) -> Result<usize, String> {
    let _one = LOOKING.lock().await;
    let home = home();
    let t = now();
    let these: Vec<Feed> = list(&home)?
        .into_iter()
        .filter(|f| {
            let waits = f64::from(f.every.max(if f.large { 12 } else { 1 })) * 3600.0;
            f.on && only.is_none_or(|id| id == f.id)
                && !(due && f.checked.is_some_and(|c| t - c < waits))
        })
        .collect();
    let mut all = 0;
    for some in these.chunks(TOGETHER) {
        // (paused: what's due is looked at after Resume; a press of the button still looks)
        if due
            && (fusion_reads::rest::state().is_some()
                || crate::storage_features::off_now("feeds").is_some())
        {
            break;
        }
        let got =
            futures_util::future::join_all(some.iter().map(|f| look(settings, &home, f))).await;
        change(&home, |feeds| {
            for (f, got) in some.iter().zip(&got) {
                let Some(x) = feeds.iter_mut().find(|x| x.id == f.id) else {
                    continue;
                };
                x.checked = Some(now());
                match got {
                    Ok((n, large)) => {
                        x.error = None;
                        x.large = *large;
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
        all += got
            .into_iter()
            .filter_map(Result::ok)
            .map(|(n, _)| n)
            .sum::<usize>();
        changed();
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
        .route("/api/feeds/export", get(export))
        .route("/api/feeds/posts", get(some_posts).post(mark))
        .route("/api/feeds/posts/{id}", get(told))
        .route("/api/feeds/posts/{id}/html", get(shown))
        .route("/api/feeds/posts/{id}/keep", post(keep_one))
        .route("/api/feeds/{id}", patch(set).delete(stop))
        .with_state(state)
}

fn answer(r: Result<Value, String>) -> Response {
    match r {
        Ok(v) => ok(v),
        Err(e) => fail(StatusCode::BAD_REQUEST, &e),
    }
}

/// `GET /api/feeds`: `{feeds: [{…, unread}], unread, starred, folder}`.
async fn all(State(s): State<AskState>, m: Method, h: HeaderMap) -> Response {
    if let Err(r) = s.guard.check(&m, &h) {
        return r.into_response();
    }
    let home = home();
    let feeds = match list(&home) {
        Ok(f) => f,
        Err(e) => return answer(Err(e)),
    };
    let counted = aside(posts::counts).await;
    answer(counted.map(|(unread, starred)| {
        let mut sum = 0;
        let feeds: Vec<Value> = feeds
            .iter()
            .map(|f| {
                let n = unread.get(&f.id).copied().unwrap_or(0);
                sum += n;
                let mut v = json!(f);
                v["unread"] = json!(n);
                v
            })
            .collect();
        json!({"feeds": feeds, "unread": sum, "starred": starred, "folder": home.join(FOLDER)})
    }))
}

fn new_feed(url: String, title: String, site: Option<String>, body: &Value) -> Feed {
    Feed {
        id: short(&url),
        url,
        title,
        site,
        on: true,
        // (an episode is a large file and an hour of writing down: asked for, not assumed)
        episodes: body["episodes"].as_bool().unwrap_or(false),
        leave: body["leave"].as_bool().unwrap_or(false),
        group: group_of(&body["group"]),
        every: hours(&body["every"]).unwrap_or(1),
        first: body["first"]
            .as_u64()
            .map_or(5, |n| usize::try_from(n.min(100)).unwrap_or(5)),
        added: now(),
        ..Feed::default()
    }
}

fn group_of(v: &Value) -> Option<String> {
    let g = cut(v.as_str()?, 60);
    (!g.is_empty()).then_some(g)
}

fn hours(v: &Value) -> Option<u32> {
    v.as_u64()
        .map(|n| u32::try_from(n.clamp(1, 24 * 30)).unwrap_or(1))
}

/// `POST /api/feeds` `{url, first, episodes, leave, group, every}`: follow a site, a feed or a podcast; its last `first` entries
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

/// `PATCH /api/feeds/{id}` `{title, on, episodes, leave, group, every}`. `group` "": in none.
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
        if let Some(l) = body["leave"].as_bool() {
            f.leave = l;
        }
        if body["group"].is_string() {
            f.group = group_of(&body["group"]);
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
    let r = change(&home(), |feeds| {
        feeds.retain(|f| f.id != id);
        Ok(json!({"ok": true}))
    });
    if r.is_ok()
        && let Err(e) = aside(move |st| posts::forget(st, &id)).await
    {
        return answer(Err(e));
    }
    changed();
    answer(r)
}

/// A feed in another reader's list.
#[derive(Clone, Debug, PartialEq)]
pub struct Outline {
    pub url: String,
    pub title: String,
    pub group: Option<String>,
}

/// The feeds in another reader's list (OPML), each with the group it's in.
pub fn opml(text: &str) -> Vec<Outline> {
    // (HTML's reader knows no `<outline/>` that closes itself: what follows would be inside it)
    let text = match regex::Regex::new(r#"(?i)<outline\b((?:[^>"']|"[^"]*"|'[^']*')*?)/\s*>"#) {
        Ok(r) => r.replace_all(text, "<outline$1></outline>"),
        Err(_) => text.into(),
    };
    let page = scraper::Html::parse_document(&text);
    let Ok(q) = scraper::Selector::parse("outline") else {
        return Vec::new();
    };
    // (it makes attribute names lower case)
    let at = |o: &scraper::node::Element, k: &str| {
        o.attr(k)
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_string)
    };
    let name = |o: &scraper::node::Element| at(o, "title").or_else(|| at(o, "text"));
    let mut out: Vec<Outline> = Vec::new();
    for o in page.select(&q) {
        if let Some(url) = at(o.value(), "xmlurl").filter(|u| u.starts_with("http"))
            && !out.iter().any(|x| x.url == url)
        {
            out.push(Outline {
                title: name(o.value()).unwrap_or_else(|| url.clone()),
                group: o
                    .ancestors()
                    .filter_map(|a| a.value().as_element())
                    .filter(|a| a.name() == "outline" && a.attr("xmlurl").is_none())
                    .find_map(name),
                url,
            });
        }
    }
    out
}

/// What's followed, as every feed reader and podcast app reads it (OPML).
pub fn as_opml(feeds: &[Feed]) -> String {
    let one = |f: &Feed, deep: &str| {
        let site = f
            .site
            .as_deref()
            .map(|s| format!(" htmlUrl=\"{}\"", esc(s)))
            .unwrap_or_default();
        format!(
            "{deep}<outline type=\"rss\" text=\"{0}\" title=\"{0}\" xmlUrl=\"{1}\"{site}/>\n",
            esc(&f.title),
            esc(&f.url)
        )
    };
    let mut groups: BTreeMap<&str, Vec<&Feed>> = BTreeMap::new();
    for f in feeds {
        groups
            .entry(f.group.as_deref().unwrap_or(""))
            .or_default()
            .push(f);
    }
    let mut out = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<opml version=\"2.0\">\n<head><title>Followed in Fusion</title></head>\n<body>\n",
    );
    for (g, feeds) in groups {
        if g.is_empty() {
            out.extend(feeds.iter().map(|f| one(f, "")));
        } else {
            out.push_str(&format!("<outline text=\"{0}\" title=\"{0}\">\n", esc(g)));
            out.extend(feeds.iter().map(|f| one(f, "  ")));
            out.push_str("</outline>\n");
        }
    }
    out.push_str("</body>\n</opml>\n");
    out
}

/// `GET /api/feeds/export`: the list, for another reader.
async fn export(State(s): State<AskState>, m: Method, h: HeaderMap) -> Response {
    if let Err(r) = s.guard.check(&m, &h) {
        return r.into_response();
    }
    match list(&home()) {
        Ok(f) => (
            [
                ("content-type", "text/x-opml; charset=utf-8"),
                (
                    "content-disposition",
                    "attachment; filename=\"fusion-feeds.opml\"",
                ),
            ],
            as_opml(&f),
        )
            .into_response(),
        Err(e) => answer(Err(e)),
    }
}

/// Which posts: one feed's, a group's, or all of them.
fn asked(get: &dyn Fn(&str) -> Option<String>) -> Result<posts::Asked, String> {
    let feeds = match (get("feed"), get("group")) {
        (Some(f), _) => Some(vec![f]),
        (_, Some(g)) => Some(
            list(&home())?
                .into_iter()
                .filter(|f| f.group.as_deref() == Some(g.as_str()))
                .map(|f| f.id)
                .collect(),
        ),
        _ => None,
    };
    Ok(posts::Asked {
        feeds,
        show: match get("show").as_deref() {
            None | Some("all") => posts::Show::All,
            Some("unread") => posts::Show::Unread,
            Some("starred") => posts::Show::Starred,
            Some(_) => return Err("show: unread, starred or all".into()),
        },
        words: get("q").unwrap_or_default(),
        until: get("until").and_then(|n| n.parse().ok()),
        read_at: get("read_at").and_then(|n| n.parse().ok()),
    })
}

type Params = axum::extract::Query<BTreeMap<String, String>>;

/// `GET /api/feeds/posts?feed=&group=&show=unread|starred|all&q=&offset=&limit=`: `{posts, total, newest}`, the newest
/// first.
async fn some_posts(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    axum::extract::Query(q): Params,
) -> Response {
    if let Err(r) = s.guard.check(&m, &h) {
        return r.into_response();
    }
    let a = match asked(&|k| q.get(k).filter(|v| !v.is_empty()).cloned()) {
        Ok(a) => a,
        Err(e) => return answer(Err(e)),
    };
    let n = |k: &str, or: i64| q.get(k).and_then(|v| v.parse::<i64>().ok()).unwrap_or(or);
    let (offset, limit) = (n("offset", 0).max(0), n("limit", 50).clamp(1, 1000));
    let one = q.get("id").and_then(|v| v.parse::<i64>().ok());
    answer(
        aside(move |st| match one {
            // (a link to one post, from the briefing: it needn't be on the list's first page)
            Some(id) => Ok(json!({"posts": posts::one(st, id)?.into_iter().collect::<Vec<_>>()})),
            None => posts::list(st, &a, offset, limit),
        })
        .await,
    )
}

/// `POST /api/feeds/posts` `{ids, read, starred}`, or `{all: true, feed, group, show, q, until, read}`: marks posts, and
/// says when (`at`): `{all: true, read: false, read_at: at}` takes it back. A
/// post that's starred is kept in the library too.
async fn mark(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> Response {
    if let Err(r) = s.guard.check(&m, &h) {
        return r.into_response();
    }
    let ids: Option<Vec<i64>> = body["ids"]
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_i64).collect());
    if ids.is_none() && body["all"].as_bool() != Some(true) {
        return fail(
            StatusCode::BAD_REQUEST,
            "ids: the posts to mark, or all: true",
        );
    }
    let (read, starred) = (body["read"].as_bool(), body["starred"].as_bool());
    if read.is_none() && starred.is_none() {
        return fail(StatusCode::BAD_REQUEST, "read or starred: true or false");
    }
    if ids.is_none() && starred.is_some() {
        return fail(StatusCode::BAD_REQUEST, "ids: the posts to star");
    }
    let a = match asked(&|k| match &body[k] {
        Value::String(t) if !t.is_empty() => Some(t.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }) {
        Ok(a) => a,
        Err(e) => return answer(Err(e)),
    };
    let these = ids.clone();
    let at = now();
    let n = aside(move |st| posts::mark(st, these.as_deref(), &a, read, starred, at)).await;
    changed();
    if n.is_ok()
        && starred == Some(true)
        && let Some(ids) = ids
    {
        let settings = s.ask.web_settings();
        tokio::spawn(async move {
            for id in ids {
                if let Err(e) = bring(&settings, id, false).await {
                    fusion_reads::logs::warning(&format!("feeds: a starred post wasn't kept: {e}"));
                }
            }
        });
    }
    answer(n.map(|n| json!({"marked": n, "at": at})))
}

/// What a post says, in HTML that isn't made safe yet: the article out of its site, or what the feed says of it.
/// None: it's gone.
async fn body(id: i64) -> Result<Option<String>, String> {
    let got = aside(move |st| {
        let Some((_, _, e)) = posts::entry(st, id)? else {
            return Ok(None);
        };
        let file = match posts::place(st, id)? {
            Some(p) if p.ends_with(".html") => fusion_crypt::door::read(&p).ok(),
            _ => None,
        };
        Ok(Some((e, file)))
    })
    .await?;
    let Some((e, file)) = got else {
        return Ok(None);
    };
    tokio::task::spawn_blocking(move || {
        let base = e.link.as_deref();
        let saved = file.map(|b| fusion_documents::plain::decode(&b).0);
        let (words::Better::Page(a) | words::Better::Own(a)) =
            words::better(saved.as_deref(), e.body.as_deref(), base, &e.title);
        Some(if a.trim().is_empty() {
            fusion_mail::html::of_text(&e.snippet)
        } else {
            a
        })
    })
    .await
    .map_err(|_| "This post can't be shown.".to_string())
}

const GONE: &str = "That post isn't here any more.";
/// The most letters of a post told at once.
const TOLD: usize = 12_000;

#[derive(Deserialize)]
struct From {
    #[serde(default)]
    from: usize,
}

/// `GET /api/feeds/posts/{id}?from=`: a post and its words with nothing else (`words`), from a letter on; `next` is where
/// the rest starts.
async fn told(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    UrlPath(id): UrlPath<i64>,
    axum::extract::Query(q): axum::extract::Query<From>,
) -> Response {
    if let Err(r) = s.guard.check(&m, &h) {
        return r.into_response();
    }
    let post = match aside(move |st| posts::one(st, id)).await {
        Ok(Some(p)) => p,
        Ok(None) => return fail(StatusCode::NOT_FOUND, GONE),
        Err(e) => return answer(Err(e)),
    };
    let html = match body(id).await {
        Ok(b) => b.unwrap_or_default(),
        Err(e) => return answer(Err(e)),
    };
    let (words, next) = part(&fusion_mail::html::to_text(&html), q.from);
    answer(Ok(json!({"post": post, "words": words, "next": next})))
}

/// Up to [`TOLD`] letters of a text from one on, and where the rest starts.
fn part(text: &str, from: usize) -> (String, Option<usize>) {
    let words: String = text.chars().skip(from).take(TOLD).collect();
    let end = from.saturating_add(TOLD);
    (words, (text.chars().count() > end).then_some(end))
}

/// `GET /api/feeds/posts/{id}/html`: a post to read, made safe, as a page for a frame.
async fn shown(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    UrlPath(id): UrlPath<i64>,
) -> Response {
    if let Err(r) = s.guard.check(&m, &h) {
        return r.into_response();
    }
    let html = match body(id).await {
        Ok(Some(b)) => b,
        Ok(None) => return fail(StatusCode::NOT_FOUND, GONE),
        Err(e) => return answer(Err(e)),
    };
    let page = tokio::task::spawn_blocking(move || {
        words::page(&fusion_mail::html::clean(&html, &[], true))
    })
    .await;
    let Ok(page) = page else {
        return answer(Err("This post can't be shown.".into()));
    };
    (
        [
            ("content-type", "text/html; charset=utf-8"),
            ("content-security-policy", POLICY),
            ("x-content-type-options", "nosniff"),
            ("referrer-policy", "no-referrer"),
            ("cache-control", "private, max-age=60"),
        ],
        page,
    )
        .into_response()
}

/// What the browser is told of a post's page: nothing runs or posts. Its pictures load, as they would on the site.
const POLICY: &str = "default-src 'none'; img-src data: https:; style-src 'unsafe-inline'; form-action 'none'; \
     base-uri 'none'; frame-ancestors 'self'; sandbox allow-same-origin allow-popups allow-popups-to-escape-sandbox";

/// Keeps one post in the library, or the episode it brings.
async fn bring(settings: &WebSettings, id: i64, episode: bool) -> Result<Value, String> {
    let (feed, site, p) = aside(move |st| posts::entry(st, id))
        .await?
        .ok_or("That post isn't here any more.")?;
    let whole = p.path.as_deref().is_some_and(|x| !x.ends_with(".html"));
    if episode && p.episode.is_none() {
        return Err("This post has no episode.".into());
    }
    if p.path.is_none() || (episode && !whole) {
        let home = home();
        let mut f = list(&home)?
            .into_iter()
            .find(|f| f.id == feed)
            .unwrap_or_default();
        f.episodes = episode;
        if f.title.is_empty() {
            f.title = site;
        }
        let e = Entry {
            key: p.key,
            title: p.title,
            link: p.link,
            author: p.author,
            #[expect(clippy::cast_possible_truncation, reason = "seconds since 1970")]
            at: p.dated.map(|d| d as i64),
            body: p.body.unwrap_or_default(),
            episode: p.episode,
            picture: p.picture,
        };
        let k = keep(settings, &home.join(FOLDER), &f, None, &e).await?;
        aside(move |st| posts::kept(st, id, &k.path, k.holds)).await?;
        take_in(&home).await?;
        changed();
    }
    aside(move |st| Ok(json!({"post": posts::one(st, id)?}))).await
}

/// `POST /api/feeds/posts/{id}/keep` `{episode}`: into the library: the page, or the episode it brings.
async fn keep_one(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    UrlPath(id): UrlPath<i64>,
    axum::Json(body): axum::Json<Value>,
) -> Response {
    if let Err(r) = s.guard.check(&m, &h) {
        return r.into_response();
    }
    let settings = s.ask.web_settings();
    let episode = body["episode"].as_bool().unwrap_or(false);
    // (an episode may take minutes: it goes on when the page is left)
    let went = tokio::spawn(async move { bring(&settings, id, episode).await }).await;
    answer(went.unwrap_or_else(|_| Err("Keeping it stopped part way.".into())))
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
        for o in &found {
            let mut f = new_feed(o.url.clone(), o.title.clone(), None, &body);
            f.group = o.group.as_deref().map(|g| cut(g, 60));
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
    fn a_long_post_is_told_in_parts() {
        let long = "é".repeat(TOLD + 3);
        let (a, next) = part(&long, 0);
        assert_eq!((a.chars().count(), next), (TOLD, Some(TOLD)));
        assert_eq!(part(&long, TOLD), ("ééé".into(), None));
        assert_eq!(part("Roses", 0), ("Roses".into(), None));
        assert_eq!(part("Roses", usize::MAX), (String::new(), None));
    }

    #[test]
    fn words_with_links_stay_in_order() {
        let t = plain(
            "<p>I wrote <a href=\"x\">a post</a>, then <code>GET</code>.</p><style>p{}</style><p>Next</p>",
        );
        assert_eq!(cut(&t, 280), "I wrote a post, then GET. Next");
        assert_eq!(cut(&plain("<h2>Roses</h2>Prune"), 280), "Roses Prune");
    }

    #[test]
    fn sites_that_do_not_name_their_feed() {
        for (site, feed) in [
            (
                "https://www.reddit.com/r/rust/",
                "https://www.reddit.com/r/rust/.rss",
            ),
            (
                "https://www.bbc.com/news",
                "https://feeds.bbci.co.uk/news/rss.xml",
            ),
            (
                "https://github.com/a/b",
                "https://github.com/a/b/releases.atom",
            ),
        ] {
            assert_eq!(known(site).as_deref(), Some(feed));
        }
        let site = Some("https://www.garden.example/");
        assert!(elsewhere("https://other.example/x", site));
        assert!(!elsewhere("https://blog.garden.example/x", site));
        assert!(!elsewhere("https://other.example/x", None));
        assert_eq!(known("https://garden.example/news"), None);
        let base = url::Url::parse("https://garden.example/blog/").unwrap();
        let page =
            r#"<a href="/about">About</a><a href="feed/">RSS</a><a href="/blog/feed/">RSS</a>"#;
        assert_eq!(
            linked_in(page, &base),
            ["https://garden.example/blog/feed/"]
        );
    }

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
<outline title="B" text="b" xmlUrl="https://b.example/rss"/></outline><outline text="C &amp; D" xmlUrl="https://c.example/rss"/></body></opml>"#;
        let got = opml(list);
        let said: Vec<_> = got
            .iter()
            .map(|o| (o.url.as_str(), o.title.as_str(), o.group.as_deref()))
            .collect();
        assert_eq!(
            said,
            [
                ("https://garden.example/feed", "Garden", Some("Home")),
                ("https://b.example/rss", "B", Some("Home")),
                ("https://c.example/rss", "C & D", None)
            ]
        );
        // and out again the same
        let feeds: Vec<Feed> = got
            .iter()
            .map(|o| Feed {
                url: o.url.clone(),
                title: o.title.clone(),
                group: o.group.clone(),
                ..Feed::default()
            })
            .collect();
        let mut back = opml(&as_opml(&feeds));
        back.sort_by(|a, b| a.title.cmp(&b.title));
        let mut got = got;
        got.sort_by(|a, b| a.title.cmp(&b.title));
        assert_eq!(back, got);
    }
}
