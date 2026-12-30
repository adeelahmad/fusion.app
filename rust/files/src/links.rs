//! Links: a file or a folder that anyone holding its address can open, until a day the person chose or until they stop
//! it (ADR-194). There are none until one is made, and an address opens that one thing and nothing beside it.
//!
//! `/s/<link>` is answered without a sign-in, here and through the tunnel. The link is 32 random bytes. What it opens is
//! looked up at every visit by the file's lasting id: moved or renamed, it still opens; in the trash or gone, it
//! doesn't. Nothing a visitor can send changes anything but the count of visits.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, LazyLock, Mutex, RwLock};

use argon2::Argon2;
use argon2::password_hash::phc::PasswordHash;
use argon2::password_hash::{PasswordHasher, PasswordVerifier};
use fusion_catalogue::{Store, clock};
use fusion_config::Result;
use fusion_reads::api::{Api, Reply, Request};
use fusion_reads::db;
use fusion_reads::py::{int, s};
use pycompat::{Dict, Py};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::roots::{Place, Roots, err, name_of, roots};
use crate::{download, list, schema, trash};

/// What a visitor opens (see [`visit`]).
pub const VISITS: [&str; 4] = [
    "GET /s/{link}",
    "POST /s/{link}",
    "GET /s/{link}/file",
    "GET /s/{link}/stream/{part}",
];

/// A video bigger than this is offered in pieces first (`fusion_reads::pieces`): a smaller one comes soon enough whole.
const HEAVY: u64 = 20_000_000;

/// The longest a link that ends may be asked to last. (One that doesn't end is asked for with 0.)
const MOST_DAYS: i64 = 365;
const DAY: f64 = 86_400.0;
/// Wrong passwords before a link waits, and for how long.
const TRIES: u32 = 10;
const WAIT: f64 = 60.0;
const MOST_LINKS: usize = 1_000;

/// Where Fusion can be reached from outside: the address, and whether it stays the same.
pub type Outside = Arc<dyn Fn() -> Option<(String, bool)> + Send + Sync>;

static OUTSIDE: RwLock<Option<Outside>> = RwLock::new(None);

/// The app's answer to where links are opened (it runs the tunnel).
pub fn set_outside(f: Outside) {
    *OUTSIDE.write().unwrap_or_else(|e| e.into_inner()) = Some(f);
}

fn outside() -> Option<(String, bool)> {
    let f = OUTSIDE.read().unwrap_or_else(|e| e.into_inner()).clone();
    f.and_then(|f| f())
}

/// `/s/<link>`, `/s/<link>/file` or `/s/<link>/stream/<part>`, which need no sign-in.
pub fn is_visit(path: &str) -> bool {
    path.strip_prefix("/s/")
        .is_some_and(|rest| match rest.split_once('/') {
            None => is_link(rest),
            Some((link, "file")) => is_link(link),
            Some((link, more)) => {
                is_link(link)
                    && more
                        .strip_prefix("stream/")
                        .is_some_and(|p| !p.is_empty() && !p.contains('/'))
            }
        })
}

fn is_link(t: &str) -> bool {
    t.len() == 64 && t.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}

fn now() -> f64 {
    clock::time()
}

fn number(r: &Dict, k: &str) -> Option<f64> {
    match db::at(r, k) {
        Py::Float(f) => Some(*f),
        v => db::i(v).map(|i| i as f64),
    }
}

/// Links whose day has passed go.
fn tidy(st: &Store) -> Result<()> {
    if db::one(
        st,
        "SELECT 1 FROM files_links WHERE until <= ? LIMIT 1",
        &[Py::Float(now())],
    )?
    .is_some()
    {
        db::exec(
            st,
            "DELETE FROM files_links WHERE until <= ?",
            &[Py::Float(now())],
        )?;
        db::commit(st)?;
    }
    Ok(())
}

/// The recording's number in a reference (`m12`): one may be given again once its recording is gone. No other number is.
fn recording(which: &str) -> Option<i64> {
    which.strip_prefix('m')?.parse().ok()
}

/// Where what a link opens is now; None when it's in the trash, gone, or out of the person's folders.
fn target(st: &Store, roots: &Roots, link: &Dict) -> Result<Option<Place>> {
    let which = db::at(link, "ref").to_str();
    if trash::is(st, &which)? {
        return Ok(None);
    }
    if let Some(n) = recording(&which) {
        let now = db::one(
            st,
            "SELECT 1 FROM resources WHERE media_id = ? AND uid = ?",
            &[int(n), db::at(link, "mark").clone()],
        )?;
        if now.is_none() {
            return Ok(None); // (another recording has its number)
        }
    }
    Ok(list::path_of(st, &which)?.and_then(|p| roots.place(&p.to_string_lossy()).ok()))
}

/// Whether anything is shared by a link now.
pub fn any(st: &Store) -> Result<bool> {
    if !schema::here(st)? {
        return Ok(false);
    }
    schema::ensure(st)?;
    tidy(st)?;
    Ok(db::one(st, "SELECT 1 FROM files_links LIMIT 1", &[])?.is_some())
}

/// The links there are, the newest first; `of` picks one file's or folder's.
pub fn all(st: &Store, roots: &Roots, of: Option<&str>) -> Result<Value> {
    let out = outside();
    let mut found = Vec::new();
    if schema::here(st)? {
        schema::ensure(st)?;
        tidy(st)?;
        for r in db::all(st, "SELECT * FROM files_links ORDER BY at DESC, id", &[])? {
            let which = db::at(&r, "ref").to_str();
            if of.is_some_and(|w| w != which) {
                continue;
            }
            let id = db::at(&r, "id").to_str();
            let path = list::path_of(st, &which)?;
            let there = target(st, roots, &r)?.is_some();
            found.push(json!({
                "id": id, "ref": which, "folder": which.starts_with("folder:"), "there": there,
                "name": path.as_deref().map_or_else(|| db::at(&r, "name").to_str(), name_of),
                "path": path, "at": number(&r, "at"), "until": number(&r, "until"),
                "password": !matches!(db::at(&r, "password"), Py::None),
                "opened": db::i(db::at(&r, "opened")).unwrap_or(0), "last": number(&r, "last"),
                "address": out.as_ref().map(|(a, _)| format!("{a}/s/{id}")),
            }));
        }
    }
    Ok(
        json!({"links": found, "outside": out.map(|(address, lasting)| json!({"address": address, "lasting": lasting}))}),
    )
}

/// A new link to a file (`m12`, `x34`) or a folder (`folder:5`), for `days` (0: until it's stopped).
pub fn make(st: &Store, which: &str, name: &str, days: i64, password: &str) -> Result<String> {
    if !(0..=MOST_DAYS).contains(&days) {
        return Err(err(format!(
            "A link lasts up to {MOST_DAYS} days, or until you stop it."
        )));
    }
    if password.len() > 200 {
        return Err(err("That password is too long."));
    }
    schema::ensure(st)?;
    tidy(st)?;
    let n = db::scalar(st, "SELECT COUNT(*) FROM files_links", &[])?;
    if db::i(&n).unwrap_or(0) as usize >= MOST_LINKS {
        return Err(err(format!(
            "There are {MOST_LINKS} links already. Stop some first."
        )));
    }
    let mark = match recording(which) {
        Some(n) => {
            let r = fusion_resources::model::for_media(st, n)?;
            db::scalar(st, "SELECT uid FROM resources WHERE id = ?", &[int(r)])?
        }
        None => Py::None,
    };
    let mut b = [0u8; 32];
    getrandom::fill(&mut b).map_err(|e| err(format!("no random numbers: {e}")))?;
    let id = hex(&b);
    let kept = if password.is_empty() {
        Py::None
    } else {
        s(Argon2::default()
            .hash_password(password.as_bytes())
            .map_err(|e| err(format!("the password can't be kept: {e}")))?
            .to_string())
    };
    let until = if days == 0 {
        Py::None
    } else {
        Py::Float(now() + days as f64 * DAY)
    };
    db::exec(
        st,
        "INSERT INTO files_links(id, ref, mark, name, password, until, at, opened) VALUES (?, ?, ?, ?, ?, ?, ?, 0)",
        &[
            s(&id),
            s(which),
            mark,
            s(name),
            kept,
            until,
            Py::Float(now()),
        ],
    )?;
    db::commit(st)?;
    Ok(id)
}

pub fn stop(st: &Store, id: &str) -> Result<()> {
    schema::ensure(st)?;
    db::exec(st, "DELETE FROM files_links WHERE id = ?", &[s(id)])?;
    db::commit(st)
}

// ---- what a visitor gets ----

fn html(t: &str) -> String {
    let mut out = String::with_capacity(t.len());
    for c in t.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

fn quote(t: &str) -> String {
    fusion_reads::storage::quote(t).replace('/', "%2F")
}

fn size(n: u64) -> String {
    let mut v = n as f64;
    for unit in ["bytes", "KB", "MB", "GB"] {
        if v < 1000.0 {
            return if unit == "bytes" {
                format!("{n} {unit}")
            } else if v < 10.0 {
                format!("{v:.1} {unit}")
            } else {
                format!("{v:.0} {unit}")
            };
        }
        v /= 1000.0;
    }
    format!("{v:.1} TB")
}

/// Headers on everything here: kept by nobody on the way, found by no search engine, and its address told to nobody.
fn quiet() -> Vec<(String, String)> {
    [
        ("Cache-Control", "private, no-store"),
        ("X-Robots-Tag", "noindex, nofollow"),
        ("Referrer-Policy", "no-referrer"),
        ("X-Content-Type-Options", "nosniff"),
        ("X-Frame-Options", "DENY"),
    ]
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .into()
}

fn page(status: u16, title: &str, body: &str, more: Vec<(String, String)>) -> Reply {
    let mut headers = quiet();
    headers.push(("Content-Type".into(), "text/html; charset=utf-8".into()));
    headers.push((
        "Content-Security-Policy".into(),
        "default-src 'none'; style-src 'unsafe-inline'; img-src 'self'; media-src 'self'; form-action 'self'; \
         base-uri 'none'; frame-ancestors 'none'"
            .into(),
    ));
    headers.extend(more);
    let t = html(title);
    Reply::Raw {
        status,
        headers,
        body: format!(
            "<!doctype html>\n<html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" \
             content=\"width=device-width, initial-scale=1\"><meta name=\"robots\" content=\"noindex\"><title>{t}</title>\
             <style>:root{{color-scheme:light dark;--line:#8884;--on:#1f5fd6;--ink:#fff}}\
             @media(prefers-color-scheme:dark){{:root{{--on:#8ab4f8;--ink:#111}}}}\
             *{{box-sizing:border-box}}body{{background:Canvas;color:CanvasText;font:16px/1.5 system-ui,sans-serif;max-width:46rem;margin:0 auto;\
             padding:2rem 1rem}}h1{{font-size:1.4rem;margin:0 0 .25rem;overflow-wrap:anywhere}}p{{margin:.25rem 0 1rem}}\
             img,video{{display:block;max-width:100%;max-height:75vh;border-radius:8px;margin:1rem 0}}audio{{width:100%;\
             margin:1rem 0}}a{{color:var(--on)}}.go,button{{display:inline-block;background:var(--on);color:var(--ink);\
             border:0;border-radius:999px;padding:.6rem 1.25rem;font:inherit;font-weight:600;text-decoration:none;\
             margin:0 .5rem .5rem 0;cursor:pointer}}ul{{list-style:none;margin:1rem 0;padding:0}}li{{display:flex;gap:1rem;\
             justify-content:space-between;align-items:center;border-top:1px solid var(--line);min-height:3rem}}\
             li a{{flex:1;padding:.6rem 0;overflow-wrap:anywhere}}li span{{white-space:nowrap}}input{{display:block;\
             width:100%;max-width:20rem;font:inherit;padding:.6rem;margin:.25rem 0 1rem;border:1px solid #888;\
             border-radius:8px}}</style></head><body><main><h1>{t}</h1>{body}</main></body></html>"
        )
        .into_bytes(),
    }
}

fn gone() -> Reply {
    page(
        404,
        "This link doesn't open anything",
        "<p>It may have ended, or been stopped by whoever sent it. Ask them for a new one.</p>",
        Vec::new(),
    )
}

/// Wrong passwords given for a link lately, and since when.
static WRONG: LazyLock<Mutex<HashMap<String, (u32, f64)>>> = LazyLock::new(Mutex::default);

/// What a browser that gave the right password shows from then on: nobody can make it without the kept hash.
fn pass(id: &str, kept: &str) -> String {
    hex(&Sha256::digest(format!("fusion link\n{id}\n{kept}")))
}

fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |n, (x, y)| n | (x ^ y)) == 0
}

fn header<'a>(req: &'a Request, name: &str) -> Option<&'a str> {
    req.headers
        .iter()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.as_str())
}

fn cookie_ok(req: &Request, want: &str) -> bool {
    req.headers
        .iter()
        .filter(|(k, _)| k == "cookie")
        .flat_map(|(_, v)| v.split(';'))
        .filter_map(|c| c.trim().strip_prefix("fusion_link="))
        .any(|v| same(v, want))
}

fn ask_password(id: &str, status: u16, said: &str) -> Reply {
    let said = if said.is_empty() {
        String::new()
    } else {
        format!("<p role=\"alert\"><strong>{}</strong></p>", html(said))
    };
    page(
        status,
        "This needs a password",
        &format!(
            "<p>Whoever sent you the link has it.</p>{said}<form method=\"post\" action=\"/s/{id}\">\
             <label for=\"p\">Password</label><input id=\"p\" name=\"password\" type=\"password\" autocomplete=\"off\" \
             required autofocus><button>Open</button></form>"
        ),
        Vec::new(),
    )
}

fn password_given(id: &str, kept: &str, req: &Request) -> Reply {
    let given = form_urlencoded::parse(&req.body)
        .find(|(k, _)| k == "password")
        .map(|(_, v)| v.into_owned())
        .unwrap_or_default();
    // (held while the password is looked at, so guesses are looked at one at a time)
    let mut wrong = WRONG.lock().unwrap_or_else(|e| e.into_inner());
    wrong.retain(|_, (_, since)| now() - *since < WAIT);
    if wrong.get(id).is_some_and(|(n, _)| *n >= TRIES) {
        return ask_password(
            id,
            429,
            "Too many wrong passwords. Wait a minute, then try again.",
        );
    }
    let right = given.len() <= 200
        && PasswordHash::new(kept).is_ok_and(|h| {
            Argon2::default()
                .verify_password(given.as_bytes(), &h)
                .is_ok()
        });
    if !right {
        wrong.entry(id.to_string()).or_insert((0, now())).0 += 1;
        return ask_password(id, 403, "That isn't the password.");
    }
    wrong.remove(id);
    let secure = if header(req, "x-fusion-via").is_some() {
        "; Secure"
    } else {
        ""
    };
    let mut headers = quiet();
    headers.push(("Location".into(), format!("/s/{id}")));
    headers.push((
        "Set-Cookie".into(),
        format!(
            "fusion_link={}; Path=/s/{id}; HttpOnly; SameSite=Lax{secure}",
            pass(id, kept)
        ),
    ));
    Reply::Raw {
        status: 303,
        headers,
        body: Vec::new(),
    }
}

/// How a browser may show a file by itself, with its type. Anything else is only saved: a web page or a drawing with a
/// script in it must never run at Fusion's own address.
fn shown(name: &str) -> Option<(&'static str, &'static str)> {
    let ext = name.rsplit_once('.')?.1.to_lowercase();
    Some(match ext.as_str() {
        "jpg" | "jpeg" => ("img", "image/jpeg"),
        "png" => ("img", "image/png"),
        "gif" => ("img", "image/gif"),
        "webp" => ("img", "image/webp"),
        "avif" => ("img", "image/avif"),
        "mp4" | "m4v" | "mov" => ("video", "video/mp4"),
        "webm" => ("video", "video/webm"),
        "mp3" => ("audio", "audio/mpeg"),
        "m4a" => ("audio", "audio/mp4"),
        "wav" => ("audio", "audio/wav"),
        "ogg" | "opus" => ("audio", "audio/ogg"),
        "flac" => ("audio", "audio/flac"),
        "pdf" => ("open", "application/pdf"),
        _ => return None,
    })
}

/// Whether it's a video, one a browser plays by itself or not.
fn film(name: &str) -> bool {
    const MORE: [&str; 12] = [
        "mkv", "avi", "wmv", "flv", "mpg", "mpeg", "ts", "mts", "m2ts", "3gp", "ogv", "vob",
    ];
    shown(name).is_some_and(|(how, _)| how == "video")
        || name
            .rsplit_once('.')
            .is_some_and(|(_, e)| MORE.contains(&e.to_lowercase().as_str()))
}

/// What `p` names inside what's shared: never above it, nothing hidden, no links to somewhere else.
fn inside(roots: &Roots, base: &Place, p: &str) -> Option<Place> {
    let mut at = base.path.clone();
    for part in p.split('/').filter(|x| !x.is_empty()) {
        if part.starts_with('.') || part.contains(['\\', ':', '\0']) {
            return None;
        }
        at.push(part);
        // (each folder on the way too: one of them may be a link)
        if std::fs::symlink_metadata(&at)
            .ok()?
            .file_type()
            .is_symlink()
        {
            return None;
        }
    }
    let found = roots.place(&at.to_string_lossy()).ok()?;
    found.path.starts_with(&base.path).then_some(found)
}

fn seen(roots: &Roots, dir: &Path) -> Vec<(String, bool, u64)> {
    let mut out: Vec<_> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            let meta = std::fs::symlink_metadata(e.path()).ok()?;
            let kept = !name.starts_with('.')
                && (meta.is_dir() || meta.is_file())
                && !roots.is_home(&e.path());
            kept.then(|| (name, meta.is_dir(), meta.len()))
        })
        .collect();
    out.sort_by_key(|(n, dir, _)| (!dir, n.to_lowercase()));
    out
}

fn show(id: &str, roots: &Roots, base: &Place, at: &Place, until: Option<f64>) -> Reply {
    let rel = at
        .path
        .strip_prefix(&base.path)
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .unwrap_or_default();
    let name = name_of(&at.path);
    let to = |p: &str, look: bool| {
        format!(
            "/s/{id}/file?p={}{}",
            quote(p),
            if look { "&amp;look=1" } else { "" }
        )
    };
    let up = if rel.is_empty() {
        String::new()
    } else {
        let above = rel.rsplit_once('/').map_or("", |(a, _)| a);
        let called = if above.is_empty() {
            name_of(&base.path)
        } else {
            above.rsplit('/').next().unwrap_or(above).to_string()
        };
        format!(
            "<p><a href=\"/s/{id}?p={}\">Back to {}</a></p>",
            quote(above),
            html(&called)
        )
    };
    let ends = until.map_or(String::new(), |u| {
        let left = ((u - now()) / DAY).ceil() as i64;
        if left <= 1 {
            "<p>This link ends within a day.</p>".into()
        } else {
            format!("<p>This link ends in {left} days.</p>")
        }
    });
    if at.path.is_dir() {
        let l = seen(roots, &at.path);
        let rows: String = l
            .iter()
            .map(|(n, dir, bytes)| {
                let p = if rel.is_empty() {
                    n.clone()
                } else {
                    format!("{rel}/{n}")
                };
                format!(
                    "<li><a href=\"/s/{id}?p={}\">{}</a><span>{}</span></li>",
                    quote(&p),
                    html(n),
                    if *dir { "Folder".into() } else { size(*bytes) }
                )
            })
            .collect();
        let body = if l.is_empty() {
            format!("{up}<p>There's nothing in this folder.</p>")
        } else {
            format!(
                "{up}<ul>{rows}</ul><a class=\"go\" href=\"{}\">Download all</a>",
                to(&rel, false)
            )
        };
        return page(200, &name, &(body + &ends), Vec::new());
    }
    let bytes = std::fs::metadata(&at.path).map(|m| m.len()).unwrap_or(0);
    let src = to(&rel, true);
    let look = match shown(&name).map(|(how, _)| how) {
        Some("img") => format!("<img src=\"{src}\" alt=\"{}\">", html(&name)),
        whole if film(&name) => {
            // (the browser takes the first it plays; those that don't play pieces take the file, and no script runs)
            let pieces = (whole.is_none() || bytes > HEAVY).then(|| {
                format!(
                    "<source src=\"/s/{id}/stream/index.m3u8?p={}\" type=\"application/vnd.apple.mpegurl\">",
                    quote(&rel)
                )
            });
            let file = whole.map(|_| format!("<source src=\"{src}\">"));
            let note = if whole.is_none() {
                "<p>If it doesn't play here, download it.</p>"
            } else {
                ""
            };
            format!(
                "<video controls playsinline preload=\"metadata\">{}{}</video>{note}",
                pieces.unwrap_or_default(),
                file.unwrap_or_default()
            )
        }
        Some("audio") => format!("<audio src=\"{src}\" controls preload=\"metadata\"></audio>"),
        _ => String::new(),
    };
    let open = if shown(&name).is_some_and(|(how, _)| how == "open") {
        format!("<a class=\"go\" href=\"{src}\">Open</a>")
    } else {
        String::new()
    };
    page(
        200,
        &name,
        &format!(
            "{up}<p>{}</p>{look}{open}<a class=\"go\" href=\"{}\">Download</a>{ends}",
            size(bytes),
            to(&rel, false)
        ),
        Vec::new(),
    )
}

/// A route of [`VISITS`], answered.
pub fn visit(api: &Arc<Api>, route: &str, req: &Request) -> Result<Reply> {
    let id = req.param("link");
    let st = api.store()?;
    if !is_link(id) || !schema::here(&st)? {
        return Ok(gone());
    }
    schema::ensure(&st)?;
    let Some(r) = db::one(
        &st,
        "SELECT * FROM files_links WHERE id = ? AND (until IS NULL OR until > ?)",
        &[s(id), Py::Float(now())],
    )?
    else {
        return Ok(gone());
    };
    let kept = match db::at(&r, "password") {
        Py::None => None,
        v => Some(v.to_str()),
    };
    if let Some(kept) = &kept {
        if route.starts_with("POST") {
            return Ok(password_given(id, kept, req));
        }
        if !cookie_ok(req, &pass(id, kept)) {
            // (its name is told only to who has the password)
            return Ok(ask_password(id, 200, ""));
        }
    }
    let roots = roots(api, &st)?;
    let Some(base) = target(&st, &roots, &r)? else {
        return Ok(gone());
    };
    let Some(at) = inside(&roots, &base, req.q("p").unwrap_or_default()) else {
        return Ok(gone());
    };
    if route == "GET /s/{link}/stream/{part}" {
        let name = name_of(&at.path);
        if !at.path.is_file() || !film(&name) {
            return Ok(gone());
        }
        let p = quote(req.q("p").unwrap_or_default());
        let mut out = fusion_reads::files_api::stream_file(
            api,
            &at.path.to_string_lossy(),
            req.param("part"),
            &|part| format!("{part}?p={p}"),
        )?;
        if let Reply::Raw { headers, .. } = &mut out {
            headers.retain(|(k, _)| k != "Cache-Control");
            headers.extend(quiet());
        }
        return Ok(out);
    }
    if route != "GET /s/{link}/file" {
        db::exec(
            &st,
            "UPDATE files_links SET opened = opened + 1, last = ? WHERE id = ?",
            &[Py::Float(now()), s(id)],
        )?;
        db::commit(&st)?;
        return Ok(show(id, &roots, &base, &at, number(&r, "until")));
    }
    let name = name_of(&at.path);
    let mut out = match shown(&name).filter(|_| req.q("look").is_some() && at.path.is_file()) {
        Some((_, kind)) => Reply::File {
            path: at.path.clone(),
            headers: vec![
                ("Content-Type".into(), kind.into()),
                ("Content-Disposition".into(), "inline".into()),
            ],
        },
        None => download::many(vec![at])?,
    };
    if let Reply::File { headers, .. } | Reply::Stream { headers, .. } = &mut out {
        headers.extend(quiet());
    }
    Ok(out)
}
