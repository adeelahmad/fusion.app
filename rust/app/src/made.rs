//! What Fusion made for the person (plan P12): the Make page's list, sending one to their own email, removing one, and
//! their own podcast: a feed of the episodes made here, for any podcast app that can reach this computer.
//!
//! Making itself is a workflow's (`make-text`, `make-episode`, … in fusion-steps' `make`), run with no resource.
//!
//! The feed and its episodes are read without signing in, because podcast apps can't: the address holds a long random
//! key instead, made when the person turns the feed on, and gone when they turn it off or ask for another. Only
//! recordings made as episodes are ever served there. Through the tunnel the app's own sign-in still comes first.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use axum::Router;
use axum::extract::{Path as UrlPath, Request, State};
use axum::http::{HeaderMap, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use fusion_reads::db;
use pycompat::Py;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::added;
use crate::ask::{AskState, ok};
use crate::guard::fail;
use crate::original::Original;

pub const ROUTES: [&str; 6] = [
    "GET /api/made",
    "GET /api/made/podcast",
    "POST /api/made/podcast",
    "GET /api/made/{id}/script",
    "POST /api/made/{id}/email",
    "DELETE /api/made/{id}",
];

/// The feed's key and name, in Fusion's folder.
const FILE: &str = "podcast.json";

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Podcast {
    /// Empty: the feed is off.
    key: String,
    title: String,
}

fn home() -> PathBuf {
    fusion_reads::api::home(&added::api())
}

fn podcast(home: &Path) -> Podcast {
    std::fs::read(home.join(FILE))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn keep(home: &Path, p: &Podcast) -> Result<(), String> {
    let bytes = serde_json::to_vec_pretty(p).map_err(|e| e.to_string())?;
    let part = home.join(format!("{FILE}.part"));
    std::fs::write(&part, bytes)
        .and_then(|()| std::fs::rename(&part, home.join(FILE)))
        .map_err(|e| format!("Fusion's folder can't be written: {e}"))
}

/// Equal, in time that doesn't depend on where they differ.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0u8, |acc, (x, y)| acc | (x ^ y))
            == 0
}

/// One made thing.
#[derive(Clone, Debug)]
struct Made {
    id: i64,
    kind: String,
    name: String,
    path: PathBuf,
    size: i64,
    created: f64,
    step: String,
    executor: String,
    model: String,
    prompt: String,
    params: Value,
}

impl Made {
    fn title(&self) -> String {
        self.params["title"]
            .as_str()
            .filter(|t| !t.is_empty())
            .map_or_else(|| self.name.clone(), str::to_string)
    }

    fn episode(&self) -> bool {
        self.kind == "audio" && self.params["episode"].as_bool() == Some(true)
    }

    /// The words as they're said: `[{who, text, t0, t1}]`.
    fn script(&self) -> &[Value] {
        self.params["script"].as_array().map_or(&[], Vec::as_slice)
    }

    fn json(&self) -> Value {
        // (a long episode's words are asked for by themselves)
        let mut how = self.params.clone();
        if let Some(h) = how.as_object_mut() {
            h.remove("script");
        }
        json!({"id": self.id, "ref": format!("x{}", self.id), "kind": self.kind, "title": self.title(),
               "name": self.name, "size": self.size, "created": self.created,
               "by": self.step.split('@').next(), "executor": self.executor, "model": self.model,
               "prompt": self.prompt, "how": how, "words": !self.script().is_empty(), "episode": self.episode(),
               "file": format!("/api/resources/x{}/file", self.id), "here": self.path.is_file()})
    }
}

/// What was made, newest first (or the one).
fn all(only: Option<i64>) -> Result<Vec<Made>, String> {
    let api = added::api();
    let st = api.store().map_err(|e| e.message)?;
    fusion_resources::schema::ensure(&st).map_err(|e| e.message)?;
    let rows = db::all(
        &st,
        "SELECT r.id, r.kind, r.name, r.path, r.size, g.created, g.step, g.executor, g.model, g.prompt, g.params \
         FROM generations g JOIN resources r ON r.id = g.resource_id \
         WHERE r.origin = 'made' AND g.step LIKE 'make.%' AND (? IS NULL OR r.id = ?) \
         ORDER BY g.created DESC, r.id DESC LIMIT 1000",
        &[only.map_or(Py::None, |n| Py::Int(n.into())), only.map_or(Py::None, |n| Py::Int(n.into()))],
    )
    .map_err(|e| e.message)?;
    Ok(rows
        .iter()
        .filter_map(|r| {
            let text = |k: &str| match db::at(r, k) {
                Py::Str(s) => s.to_string(),
                _ => String::new(),
            };
            Some(Made {
                id: db::i(db::at(r, "id"))?,
                kind: text("kind"),
                name: text("name"),
                path: PathBuf::from(text("path")),
                size: db::i(db::at(r, "size")).unwrap_or(0),
                created: match db::at(r, "created") {
                    Py::Float(f) => *f,
                    other => db::i(other).unwrap_or(0) as f64,
                },
                step: text("step"),
                executor: text("executor"),
                model: text("model"),
                prompt: text("prompt"),
                params: serde_json::from_str(&text("params")).unwrap_or(Value::Null),
            })
        })
        .collect())
}

fn one(id: &str) -> Result<Made, String> {
    let n: i64 = id
        .trim_start_matches('x')
        .parse()
        .map_err(|_| "There's no such thing here.".to_string())?;
    all(Some(n))?
        .pop()
        .ok_or_else(|| "That isn't here any more.".into())
}

pub fn router(state: AskState) -> Router<Original> {
    Router::new()
        .route("/api/made", get(list))
        .route("/api/made/podcast", get(shown).post(set))
        .route("/api/made/{id}/script", get(script))
        .route("/api/made/{id}/email", post(email))
        .route("/api/made/{id}", delete(remove))
        .route("/public/podcast/{key}/{what}", get(open))
        .with_state(state)
}

/// Work with the catalogue, the disk or the network, off the server's own threads.
async fn aside(f: impl FnOnce() -> Result<Value, String> + Send + 'static) -> Response {
    match tokio::task::spawn_blocking(f).await {
        Ok(Ok(v)) => ok(v),
        Ok(Err(e)) => fail(StatusCode::BAD_REQUEST, &e),
        Err(e) => fail(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

/// `GET /api/made`: `{made: [...], styles, voices}`.
async fn list(State(s): State<AskState>, m: Method, h: HeaderMap) -> Response {
    if let Err(r) = s.guard.check(&m, &h) {
        return r.into_response();
    }
    aside(|| {
        let made: Vec<Value> = all(None)?.iter().map(Made::json).collect();
        let styles: Vec<Value> = fusion_steps::make::STYLES
            .iter()
            .map(|s| json!({"id": s.0, "name": s.1}))
            .collect();
        let voices: Vec<Value> = fusion_ml::speech::Voice::here()
            .map(|v| json!({"id": v.id, "name": v.name(), "language": v.language}))
            .collect();
        Ok(json!({"made": made, "styles": styles, "voices": voices}))
    })
    .await
}

/// `GET /api/made/{id}/script`: `{title, seconds, script: [{who, text, t0, t1}]}`, to follow the words as they're said.
async fn script(
    State(s): State<AskState>,
    UrlPath(id): UrlPath<String>,
    m: Method,
    h: HeaderMap,
) -> Response {
    if let Err(r) = s.guard.check(&m, &h) {
        return r.into_response();
    }
    aside(move || {
        let it = one(&id)?;
        Ok(json!({"title": it.title(), "seconds": it.params["seconds"], "script": it.script()}))
    })
    .await
}

fn feed_json(p: &Podcast) -> Value {
    json!({"on": !p.key.is_empty(), "title": titled(p),
           "path": (!p.key.is_empty()).then(|| format!("/public/podcast/{}/feed.xml", p.key))})
}

fn titled(p: &Podcast) -> String {
    if p.title.trim().is_empty() {
        "My Fusion".into()
    } else {
        p.title.trim().to_string()
    }
}

/// `GET /api/made/podcast`: `{on, title, path}`.
async fn shown(State(s): State<AskState>, m: Method, h: HeaderMap) -> Response {
    if let Err(r) = s.guard.check(&m, &h) {
        return r.into_response();
    }
    aside(|| Ok(feed_json(&podcast(&home())))).await
}

/// `POST /api/made/podcast` `{on, title, renew}`: turned on or off, renamed, or given another address.
async fn set(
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
        let mut p = podcast(&home);
        if let Some(t) = body["title"].as_str() {
            p.title = t.trim().chars().take(120).collect();
        }
        match body["on"].as_bool() {
            Some(false) => p.key.clear(),
            on => {
                if (on == Some(true) && p.key.is_empty())
                    || (body["renew"].as_bool() == Some(true) && !p.key.is_empty())
                {
                    let mut b = [0u8; 32];
                    getrandom::fill(&mut b)
                        .map_err(|e| format!("This computer gave no random numbers: {e}"))?;
                    p.key = b.iter().map(|x| format!("{x:02x}")).collect();
                }
            }
        }
        keep(&home, &p)?;
        Ok(feed_json(&p))
    })
    .await
}

/// `POST /api/made/{id}/email`: to the person's own address.
async fn email(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    UrlPath(id): UrlPath<String>,
) -> Response {
    if let Err(r) = s.guard.check(&m, &h) {
        return r.into_response();
    }
    aside(move || {
        let made = one(&id)?;
        let bytes = fusion_crypt::door::read(&made.path)
            .map_err(|_| "Its file isn't on this computer any more.".to_string())?;
        let mut letter = fusion_mail::send::Letter {
            subject: made.title(),
            ..fusion_mail::send::Letter::default()
        };
        if made.kind == "document" {
            letter.text = String::from_utf8_lossy(&bytes).into_owned();
        } else {
            letter.text = "Made with Fusion. The file is attached.".into();
            letter.files.push(fusion_mail::send::Enclosed {
                name: made.name.clone(),
                mime: mime(&made.path).into(),
                bytes,
            });
        }
        let home = home();
        let account = fusion_mail::send::account(&home, None)?;
        let to = fusion_mail::send::to_yourself(&home, &account, &letter)?;
        Ok(json!({"to": to}))
    })
    .await
}

fn mime(p: &Path) -> &'static str {
    match p
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .as_deref()
    {
        Some("m4a") => "audio/mp4",
        Some("wav") => "audio/wav",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("mp4") => "video/mp4",
        Some("md") => "text/markdown",
        _ => "application/octet-stream",
    }
}

/// `DELETE /api/made/{id}`: the thing and its file. Only what Fusion made can go this way.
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
        delete_one(&id)?;
        Ok(json!({"ok": true}))
    })
    .await
}

/// What was made since a moment whose title starts so: its id, its seconds, and whether it's an episode.
pub(crate) fn since(at: f64, start: &str) -> Result<Vec<(i64, f64, bool)>, String> {
    Ok(all(None)?
        .iter()
        .filter(|m| m.created >= at && m.title().starts_with(start))
        .map(|m| {
            (
                m.id,
                m.params["seconds"].as_f64().unwrap_or(0.0),
                m.episode(),
            )
        })
        .collect())
}

/// Whether one is still here.
pub(crate) fn here(id: i64) -> bool {
    all(Some(id)).is_ok_and(|m| m.iter().any(|m| m.path.is_file()))
}

/// Deletes a made thing and its file.
pub(crate) fn delete_one(id: &str) -> Result<(), String> {
    let made = one(id)?;
    let home = home();
    let env = fusion_config::Env::process();
    let made_in = fusion_steps::settings::made_store(&home, &env);
    let inside = match (made.path.canonicalize(), made_in.root.canonicalize()) {
        (Ok(p), Ok(d)) => p.starts_with(d),
        _ => false,
    };
    let api = added::api();
    let st = api.store().map_err(|e| e.message)?;
    st.with(|db| {
        db.execute(
            "DELETE FROM resources WHERE id = ? AND origin = 'made'",
            &[Py::Int(made.id.into())],
        )
    })
    .map_err(|e| e.message)?;
    if inside {
        std::fs::remove_file(&made.path).map_err(|e| {
            format!("It's gone from the list, but its file couldn't be removed: {e}")
        })?;
    }
    Ok(())
}

fn xml(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_control() || *c == '\n')
        .map(|c| match c {
            '&' => "&amp;".to_string(),
            '<' => "&lt;".into(),
            '>' => "&gt;".into(),
            '"' => "&quot;".into(),
            c => c.to_string(),
        })
        .collect()
}

/// A time as feeds write it, in UTC: `Mon, 05 Oct 2026 09:30:00 GMT`.
fn rfc822(t: f64) -> String {
    let iso = fusion_flow::waits::rfc3339(t.max(0.0));
    let part = |a: usize, b: usize| iso.get(a..b).unwrap_or("00").to_string();
    let month = part(5, 7).parse::<usize>().unwrap_or(1).clamp(1, 12);
    let months = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    // (1 January 1970 was a Thursday)
    let days = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
    let day = days[(t.max(0.0) as u64 / 86_400 % 7) as usize];
    format!(
        "{day}, {} {} {} {} GMT",
        part(8, 10),
        months[month - 1],
        part(0, 4),
        part(11, 19)
    )
}

/// The feed: RSS with Apple's podcast names, which every podcast app reads.
fn rss(p: &Podcast, base: &str, episodes: &[Made]) -> String {
    let title = xml(&titled(p));
    let mut out = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<rss version=\"2.0\" \
         xmlns:itunes=\"http://www.itunes.com/dtds/podcast-1.0.dtd\"><channel><title>{title}</title>\
         <link>{base}</link><description>Episodes made from my own files with Fusion.</description>\
         <language>en</language><itunes:author>{title}</itunes:author><itunes:explicit>false</itunes:explicit>\
         <itunes:block>Yes</itunes:block>\n"
    );
    for e in episodes {
        let ext = e
            .path
            .extension()
            .map(|x| x.to_string_lossy().into_owned())
            .unwrap_or_default();
        out.push_str(&format!(
            "<item><title>{}</title><guid isPermaLink=\"false\">fusion-made-{}-{}</guid><pubDate>{}</pubDate>\
             <enclosure url=\"{}/{}.{}\" length=\"{}\" type=\"{}\"/><itunes:duration>{}</itunes:duration></item>\n",
            xml(&e.title()),
            e.id,
            e.created as i64,
            rfc822(e.created),
            xml(base),
            e.id,
            xml(&ext),
            e.size,
            mime(&e.path),
            e.params["seconds"].as_f64().unwrap_or(0.0).round() as i64
        ));
    }
    out.push_str("</channel></rss>\n");
    out
}

/// `GET /public/podcast/{key}/feed.xml` and `…/{id}.m4a`. The key is the check.
async fn open(
    State(s): State<AskState>,
    UrlPath((key, what)): UrlPath<(String, String)>,
    req: Request,
) -> Response {
    if let Err(r) = s
        .guard
        .check_at(req.method(), req.headers(), req.uri().path())
    {
        return r.into_response();
    }
    let gone = || fail(StatusCode::NOT_FOUND, "There's no podcast at this address.");
    let host = req
        .headers()
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("localhost")
        .to_string();
    let scheme = match req
        .headers()
        .get("x-forwarded-proto")
        .and_then(|v| v.to_str().ok())
    {
        Some("https") => "https",
        _ => "http",
    };
    let found = tokio::task::spawn_blocking(move || {
        let p = podcast(&home());
        if p.key.is_empty() || !same(&p.key, &key) {
            return None;
        }
        if what == "feed.xml" {
            let episodes: Vec<Made> = all(None)
                .ok()?
                .into_iter()
                .filter(|m| m.episode() && m.path.is_file())
                .collect();
            let base = format!("{scheme}://{host}/public/podcast/{key}");
            return Some(Err(rss(&p, &base, &episodes)));
        }
        let made = one(what.split('.').next()?).ok()?;
        made.episode().then_some(Ok(made.id))
    })
    .await;
    match found {
        Ok(Some(Err(feed))) => (
            [(header::CONTENT_TYPE, "application/rss+xml; charset=utf-8")],
            feed,
        )
            .into_response(),
        Ok(Some(Ok(id))) => {
            crate::units::fusion_reads::handle(
                "GET /api/resources/{id}/file",
                HashMap::from([("id".to_string(), format!("x{id}"))]),
                req,
            )
            .await
        }
        _ => gone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_feed_podcast_apps_read() {
        let e = Made {
            id: 7,
            kind: "audio".into(),
            name: "a.m4a".into(),
            path: "/x/a.m4a".into(),
            size: 9,
            created: 1_791_192_600.0,
            step: "make.speech@1".into(),
            executor: String::new(),
            model: String::new(),
            prompt: String::new(),
            params: json!({"title": "Week <1> & more", "seconds": 61.6, "episode": true}),
        };
        assert!(e.episode());
        let p = Podcast {
            key: "k".into(),
            title: String::new(),
        };
        let x = rss(&p, "http://h/public/podcast/k", &[e]);
        assert!(
            x.contains("<title>Week &lt;1&gt; &amp; more</title>"),
            "{x}"
        );
        assert!(
            x.contains("url=\"http://h/public/podcast/k/7.m4a\" length=\"9\" type=\"audio/mp4\"")
        );
        assert!(x.contains("Mon, 05 Oct 2026 09:30:00 GMT"));
        assert!(x.contains("<itunes:duration>62</itunes:duration>"));
        // (what Fusion follows, it can follow here too)
        let r = crate::feeds::read(x.as_bytes(), "http://h/feed.xml").unwrap();
        assert_eq!(r.entries[0].title, "Week <1> & more");
        assert!(r.entries[0].episode.is_some());
    }

    #[test]
    fn keys_are_compared_whole() {
        assert!(same("abc", "abc"));
        assert!(!same("abc", "abd"));
        assert!(!same("abc", "ab"));
        assert!(!same("", "a"));
    }
}
