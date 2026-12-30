//! Files added by hand (`/api/added…`): dropped on the page, picked, recorded in the browser, or a link. They're kept in
//! `<home>/added`, which is a watched folder like any other (made the first time something is added, taking every
//! kind), so what happens to a new file happens to these: nothing here reads or catalogues them.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::Router;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use fusion_crypt::door;
use fusion_reads::api::{Api, Request};
use fusion_reads::db;
use pycompat::Py;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::ask::{AskState, ok};
use crate::guard::fail;
use crate::original::Original;

pub const ROUTES: [&str; 3] = [
    "POST /api/added",
    "POST /api/added/link",
    "POST /api/page-pictures",
];

/// The folder in Fusion's home that keeps them.
pub const FOLDER: &str = "added";
/// The largest file a link may bring (it's held in memory while it comes; bigger ones are downloaded, then added).
const LINK_BYTES: usize = 128 * 1024 * 1024;
/// The largest picture brought in with words pasted from the web.
const PICTURE_BYTES: usize = 32 * 1024 * 1024;
pub(crate) const KINDS: [&str; 8] = [
    "audio", "video", "image", "document", "email", "webpage", "archive", "other",
];

pub fn router(state: AskState) -> Router<Original> {
    Router::new()
        .route("/api/added", post(files))
        .route("/api/added/link", post(link))
        .route("/api/page-pictures", post(page_picture))
        .with_state(state)
}

pub(crate) fn api() -> Arc<Api> {
    let place = crate::place::get();
    fusion_reads::api::shared(place.env.clone(), place.config.clone(), place.db.clone())
}

/// A name that's safe as a file's, whatever the browser or a page's title says: no folders, no control characters,
/// nothing Windows refuses, not hidden, and not too long.
pub(crate) fn safe_name(name: &str) -> String {
    let last = name.rsplit(['/', '\\']).next().unwrap_or_default();
    let clean: String = last
        .chars()
        .map(|c| {
            if c.is_control() || "<>:\"|?*".contains(c) {
                ' '
            } else {
                c
            }
        })
        .collect();
    let clean = clean.split_whitespace().collect::<Vec<_>>().join(" ");
    let clean = clean.trim_start_matches('.').trim_end_matches(['.', ' ']);
    let (stem, ext) = match clean.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() && e.len() <= 12 => (s, format!(".{e}")),
        _ => (clean, String::new()),
    };
    let mut short = String::new();
    for c in stem.chars() {
        // (255 bytes is what most file systems take; room is left for " (2)" and the temporary name)
        if short.len() + c.len_utf8() + ext.len() > 200 {
            break;
        }
        short.push(c);
    }
    let short = short.trim();
    if short.is_empty() {
        format!("Added{ext}")
    } else {
        format!("{short}{ext}")
    }
}

pub(crate) fn same(a: &Path, b: &Path) -> bool {
    let size = |p: &Path| door::open(p).and_then(|f| f.len()).ok();
    if size(a).is_none() || size(a) != size(b) {
        return false;
    }
    let (Ok(a), Ok(b)) = (door::open(a), door::open(b)) else {
        return false;
    };
    let (mut a, mut b) = (std::io::BufReader::new(a), std::io::BufReader::new(b));
    use std::io::BufRead;
    loop {
        let (x, y) = match (a.fill_buf(), b.fill_buf()) {
            (Ok(x), Ok(y)) => (x, y),
            _ => return false,
        };
        let n = x.len().min(y.len());
        if n == 0 {
            return x.is_empty() && y.is_empty();
        }
        if x[..n] != y[..n] {
            return false;
        }
        a.consume(n);
        b.consume(n);
    }
}

/// The finished file under its own name (`name (2).pdf` when another file has it), or the one already there when it's
/// the same file again. `written`: when the file was last changed where it came from. It is never dated later than
/// `settle` ago: a file that arrived whole has nothing left to wait for.
pub(crate) fn keep(
    folder: &Path,
    part: &Path,
    name: &str,
    written: Option<SystemTime>,
    settle: Duration,
) -> std::io::Result<(PathBuf, bool)> {
    let named = named_by_inside(part, name);
    let name = named.as_deref().unwrap_or(name);
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) => (s, format!(".{e}")),
        None => (name, String::new()),
    };
    let mut to = folder.join(name);
    let mut n = 1;
    while to.exists() {
        if same(&to, part) {
            std::fs::remove_file(part)?;
            return Ok((to, true));
        }
        n += 1;
        to = folder.join(format!("{stem} ({n}){ext}"));
    }
    date(part, written, settle);
    std::fs::rename(part, &to)?;
    Ok((to, false))
}

/// Dated when it was written, never later than `settle` ago.
pub(crate) fn date(part: &Path, written: Option<SystemTime>, settle: Duration) {
    let settled = SystemTime::now()
        .checked_sub(settle + Duration::from_secs(2))
        .unwrap_or(UNIX_EPOCH);
    let when = written.map_or(settled, |w| w.min(settled));
    if let Ok(f) = std::fs::File::options().write(true).open(part) {
        // (a file system without dates keeps the file all the same: it waits its turn)
        let _ = f.set_times(std::fs::FileTimes::new().set_modified(when));
    }
}

pub(crate) fn settle(api: &Api) -> Duration {
    let secs = api
        .cfg()
        .ok()
        .and_then(|c| fusion_reads::py::py_float(c.get("watch_settle")).ok())
        .filter(|s| s.is_finite() && *s >= 0.0)
        .unwrap_or(120.0);
    Duration::from_secs_f64(secs.min(86_400.0))
}

/// The folder watched (with `options` the first time), and looked at now.
pub(crate) fn take_in(api: &Arc<Api>, folder: &Path, options: &Value) -> Result<(), String> {
    let place = fusion_config::path::resolve(&folder.to_string_lossy()).map_err(|e| e.message)?;
    let st = api.store().map_err(|e| e.message)?;
    let row = db::one(
        &st,
        "SELECT id, enabled, options FROM watches WHERE path = ?",
        &[Py::Str(place.as_str().into())],
    )
    .map_err(|e| e.message)?;
    let call = |route: &str, params: Vec<(&str, String)>, body: Value| {
        let req = Request {
            method: route.split(' ').next().unwrap_or("POST").into(),
            params: params
                .into_iter()
                .map(|(k, v)| (k.to_string(), v))
                .collect(),
            body: body.to_string().into_bytes(),
            ..Request::default()
        };
        fusion_reads::api::handle(api, route, &req)
            .map(|_| ())
            .map_err(|e| e.message)
    };
    match row {
        None => call(
            "POST /api/watch",
            vec![],
            json!({"path": place, "options": options}),
        )?,
        Some(r) if db::i(db::at(&r, "enabled")).unwrap_or(1) == 0 => call(
            "PATCH /api/watch/{id}",
            vec![(
                "id",
                db::i(db::at(&r, "id")).unwrap_or_default().to_string(),
            )],
            json!({"enabled": true}),
        )?,
        // made before zip files and chats were read: it takes them now (a choice of kinds made by hand stays)
        Some(r) => {
            let mut options: Value =
                serde_json::from_str(&db::at(&r, "options").to_str()).unwrap_or_default();
            if options["kinds"] == json!(KINDS[..6]) {
                options["kinds"] = json!(KINDS);
                call(
                    "PATCH /api/watch/{id}",
                    vec![(
                        "id",
                        db::i(db::at(&r, "id")).unwrap_or_default().to_string(),
                    )],
                    json!({"options": options}),
                )?;
            }
        }
    }
    call("POST /api/watch/scan", vec![], json!({}))
}

/// Files already on this computer, copied in as if they had been dropped on the page; their names there.
pub fn bring(api: &Arc<Api>, files: &[PathBuf]) -> Result<Vec<String>, String> {
    let folder = folder_of(api).map_err(|e| format!("Fusion's folder: {e}"))?;
    let mut out = Vec::new();
    for f in files {
        let name = safe_name(&f.file_name().unwrap_or_default().to_string_lossy());
        let part = part_in(&folder);
        let written = std::fs::metadata(f).and_then(|m| m.modified()).ok();
        std::fs::copy(f, &part)
            .and_then(|_| keep(&folder, &part, &name, written, settle(api)))
            .map_err(|e| format!("{name} wasn't added: {e}"))?;
        out.push(name);
    }
    take_in(api, &folder, &json!({"kinds": KINDS}))?;
    Ok(out)
}

/// Room for `need` more bytes within the limits set under Storage (ADR-188), or why not.
pub(crate) fn room(need: u64) -> Result<(), String> {
    fusion_reads::budget::check_api(&api(), need).map_err(|e| e.message)
}

/// The folder what's added is kept in. An error when Fusion has reached its limit: nothing new is taken in.
pub(crate) fn folder_of(api: &Api) -> std::io::Result<PathBuf> {
    fusion_reads::budget::check_api(api, 0)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::QuotaExceeded, e.message))?;
    let folder = fusion_reads::api::home(api).join(FOLDER);
    std::fs::create_dir_all(&folder)?;
    Ok(folder)
}

/// Where a recording found in an archive goes (a chat's voice messages, a zip of interviews): a folder named after the
/// archive among the files added here, so it's transcribed like any other. The same archive read again adds nothing.
pub(crate) fn recordings() -> fusion_documents::archives::TakeRecording {
    Arc::new(|file: &Path, name: &str, archive: &str| {
        let api = api();
        let io = |e: std::io::Error| e.to_string();
        let folder = folder_of(&api).map_err(io)?;
        let of = archive.rsplit_once('.').map_or(archive, |(stem, _)| stem);
        let inside = folder.join(safe_name(of));
        std::fs::create_dir_all(&inside).map_err(io)?;
        let part = part_in(&inside);
        let went = std::fs::copy(file, &part)
            .and_then(|_| keep(&inside, &part, &safe_name(name), None, settle(&api)));
        if let Err(e) = went {
            let _ = std::fs::remove_file(&part);
            return Err(e.to_string());
        }
        take_in(&api, &folder, &json!({"kinds": KINDS}))
    })
}

/// A file made by this computer (a recording), moved in as if it were added by hand. Where it is now.
pub(crate) fn add_file(
    api: &Arc<Api>,
    file: &Path,
    name: &str,
    written: SystemTime,
) -> Result<PathBuf, String> {
    let folder = folder_of(api).map_err(|e| format!("Fusion's folder: {e}"))?;
    let name = safe_name(name);
    let part = part_in(&folder);
    // (the same disk nearly always: moved at once; copied when the home's folders are on two)
    if std::fs::rename(file, &part).is_err() {
        std::fs::copy(file, &part).map_err(|e| {
            let _ = std::fs::remove_file(&part);
            format!("{name} wasn't saved: {e}")
        })?;
    }
    let (path, _) = keep(&folder, &part, &name, Some(written), settle(api))
        .map_err(|e| format!("{name} wasn't saved: {e}"))?;
    if let Err(e) = take_in(api, &folder, &json!({"kinds": KINDS})) {
        // (the file is safe where it is, and the folder is looked at again by itself)
        eprintln!("fusion: {}: {e}", folder.display());
    }
    Ok(path)
}

/// The name with the ending its first bytes say it should have, for a file whose name says nothing (`Scan 12`): without
/// one, no workflow would read it. None: the name says what it is, or the bytes don't.
fn named_by_inside(file: &Path, name: &str) -> Option<String> {
    use std::io::Read;
    let ending = fusion_reads::sources::ext_of(name);
    // (an ending nobody knows is left alone when it looks like one: `backup.sqlite3` is what it says)
    let says = !ending.is_empty()
        && ending.len() <= 9
        && !ending.contains(' ')
        && !ending
            .trim_start_matches('.')
            .chars()
            .all(|c| c.is_ascii_digit());
    if says || name.starts_with('.') {
        return None;
    }
    let mut head = Vec::new();
    door::open(file)
        .ok()?
        .take(fusion_resources::model::HEAD as u64)
        .read_to_end(&mut head)
        .ok()?;
    let ending = fusion_resources::model::ending_inside(&head)?;
    Some(safe_name(&format!("{name}.{ending}")))
}

/// A name no other upload is writing to, hidden from the watcher until it's whole.
pub(crate) fn part_in(folder: &Path) -> PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let at = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    folder.join(format!(".{at}-{}.part", N.fetch_add(1, Ordering::Relaxed)))
}

/// Puts a finished file in place of the one there, which is kept as an earlier version (ADR-194).
type Replace<'a> = dyn Fn(&Path, &Path) -> Result<(), String> + 'a;

/// The files of a multipart body, each written as it comes.
fn save(
    folder: &Path,
    content_type: &str,
    body: &mut dyn std::io::Read,
    written: Option<SystemTime>,
    settle: Duration,
    replace: Option<&Replace<'_>>,
) -> Result<Vec<Value>, String> {
    let mut parts =
        fusion_stores::multipart::PartReader::new(content_type, body).map_err(|e| e.message)?;
    let mut out = Vec::new();
    while let Some(filename) = parts.next_part().map_err(|e| e.message)? {
        let Some(name) = filename.filter(|f| !f.is_empty()) else {
            parts.body(&mut |_| {}).map_err(|e| e.message)?; // (not a file: read past)
            continue;
        };
        let name = safe_name(&fusion_stores::multipart::unquote(&name));
        let part = part_in(folder);
        let done = (|| {
            let mut f = std::fs::File::create(&part).map_err(|e| e.to_string())?;
            let mut failed: Option<std::io::Error> = None;
            let size = parts
                .body(&mut |chunk| {
                    if failed.is_none()
                        && let Err(e) = f.write_all(chunk)
                    {
                        failed = Some(e);
                    }
                })
                .map_err(|e| e.message)?;
            if let Some(e) = failed {
                return Err(e.to_string());
            }
            f.sync_all().map_err(|e| e.to_string())?;
            drop(f);
            let there = folder.join(&name);
            if let Some(replace) = replace
                && there.is_file()
                && !same(&there, &part)
            {
                date(&part, written, settle);
                replace(&there, &part)?;
                return Ok(
                    json!({"name": name, "path": there, "size": size, "already": false, "replaced": true}),
                );
            }
            let (path, already) =
                keep(folder, &part, &name, written, settle).map_err(|e| e.to_string())?;
            Ok(
                json!({"name": path.file_name().map(|n| n.to_string_lossy()), "path": path, "size": size,
                       "already": already}),
            )
        })();
        match done {
            Ok(v) => out.push(v),
            Err(e) => {
                let _ = std::fs::remove_file(&part);
                return Err(format!("{name} wasn't added: {e}"));
            }
        }
    }
    parts.drain();
    if out.is_empty() {
        return Err("There was no file to add.".into());
    }
    Ok(out)
}

type Pairs = Query<Vec<(String, String)>>;

/// `POST /api/added?modified=<ms>`: a multipart body's files, streamed to the folder. `{added: [{name, path, size,
/// already}]}`. `folder=<path>`: into that folder of the person's own (ADR-194) rather than "My files"; `below=Trip/Day 1`:
/// in these folders in it, made when they aren't there; `same=replace`: a file with that name there is replaced, and
/// kept as an earlier version.
async fn files(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    Query(query): Pairs,
    req: axum::extract::Request,
) -> Response {
    if let Err(r) = s.guard.check(&m, &h) {
        return r.into_response();
    }
    let ctype = h
        .get(header::CONTENT_TYPE)
        .map(|v| String::from_utf8_lossy(v.as_bytes()).into_owned())
        .unwrap_or_default();
    let said = move |k: &str| {
        query
            .iter()
            .find(|(n, v)| n == k && !v.is_empty())
            .map(|(_, v)| v.clone())
    };
    let written = said("modified")
        .and_then(|v| v.parse::<u64>().ok())
        .and_then(|ms| UNIX_EPOCH.checked_add(Duration::from_millis(ms)));
    let mut body = crate::units::fusion_reads::Chunks::of(req.into_body());
    done(
        tokio::task::spawn_blocking(move || {
            let api = api();
            let mine = folder_of(&api).map_err(|e| format!("Fusion's folder: {e}"))?;
            let (into, below) = (said("folder"), said("below").unwrap_or_default());
            if into.is_none() && below.is_empty() && said("same").is_none() {
                let added = save(&mine, &ctype, &mut body, written, settle(&api), None)?;
                take_in(&api, &mine, &json!({"kinds": KINDS}))?;
                return Ok(json!({"added": added}));
            }
            let st = api.store().map_err(|e| e.message)?;
            let roots = fusion_files::roots::roots(&api, &st).map_err(|e| e.message)?;
            let into = into.unwrap_or_else(|| mine.to_string_lossy().into_owned());
            let folder =
                fusion_files::change::folders_for(&roots, &into, &below).map_err(|e| e.message)?;
            let replace = |there: &Path, new: &Path| {
                fusion_files::versions::replace(&st, &roots, &there.to_string_lossy(), new)
                    .map_err(|e| e.message)
            };
            let added = save(
                &folder,
                &ctype,
                &mut body,
                written,
                settle(&api),
                (said("same").as_deref() == Some("replace")).then_some(&replace as &Replace<'_>),
            )?;
            // (every folder Fusion looks in is looked at now; "My files" is made one the first time)
            take_in(&api, &mine, &json!({"kinds": KINDS}))?;
            fusion_files::api::tell(&api);
            Ok(json!({"added": added}))
        })
        .await,
    )
}

fn done(r: Result<Result<Value, String>, tokio::task::JoinError>) -> Response {
    match r {
        Ok(Ok(v)) => ok(v),
        Ok(Err(e)) => fail(StatusCode::BAD_REQUEST, &e),
        Err(_) => fail(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Adding stopped part way. Try again.",
        ),
    }
}

/// What a link's file is called: its own name when it has a file's ending, else the page's title.
pub(crate) fn link_name(url: &reqwest::Url, kind: &str, body: &[u8]) -> String {
    let last = url
        .path_segments()
        .and_then(|mut s| s.next_back())
        .map(fusion_stores::multipart::unquote)
        .unwrap_or_default();
    let kind = kind.split(';').next().unwrap_or_default().trim();
    if kind.contains("html") || kind.is_empty() {
        let (title, _) = fusion_ask::web::html_text(&String::from_utf8_lossy(body));
        let title = if title.trim().is_empty() {
            format!("{} {}", url.host_str().unwrap_or("Web page"), last)
        } else {
            title
        };
        // (a dot in a title isn't an ending)
        return format!("{}.html", safe_name(&title.replace('.', " ")));
    }
    let known = Path::new(&last)
        .extension()
        .is_some_and(|e| fusion_reads::sources::kind_of_ext(&e.to_string_lossy()) != "other");
    if known {
        return safe_name(&last);
    }
    let ext = match kind {
        "application/pdf" => "pdf",
        "text/plain" => "txt",
        "text/markdown" => "md",
        "text/csv" => "csv",
        "image/jpeg" => "jpg",
        "image/png" => "png",
        "image/webp" => "webp",
        "image/gif" => "gif",
        "audio/mpeg" => "mp3",
        "audio/mp4" | "audio/x-m4a" => "m4a",
        "audio/wav" | "audio/x-wav" => "wav",
        "audio/ogg" => "ogg",
        "video/mp4" => "mp4",
        "video/webm" => "webm",
        "video/quicktime" => "mov",
        "application/epub+zip" => "epub",
        _ => "txt",
    };
    let stem = if last.trim().is_empty() {
        url.host_str().unwrap_or("Link").to_string()
    } else {
        last
    };
    safe_name(&format!("{stem}.{ext}"))
}

/// Whether a link's answer is something the archive takes.
fn takes(kind: &str) -> bool {
    let k = kind.split(';').next().unwrap_or_default().trim();
    k.starts_with("text/")
        || k.starts_with("image/")
        || k.starts_with("audio/")
        || k.starts_with("video/")
        || k.contains("html")
        || matches!(
            k,
            "" | "application/pdf" | "application/epub+zip" | "application/json"
        )
}

/// `POST /api/added/link` `{url}`: a web page kept as it is (its text, not its pictures), or the file a link leads to.
/// Only from the public web, as Ask reads pages.
async fn link(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> Response {
    if let Err(r) = s.guard.check(&m, &h) {
        return r.into_response();
    }
    let typed = body
        .get("url")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim();
    if typed.is_empty() {
        return fail(StatusCode::BAD_REQUEST, "url: the link to add");
    }
    let address = if typed.contains("://") {
        typed.to_string()
    } else {
        format!("https://{typed}")
    };
    let got = match fetch_link(&s.ask.web_settings(), &address).await {
        Ok(g) => g,
        Err(e) => return fail(StatusCode::BAD_REQUEST, &e),
    };
    done(
        tokio::task::spawn_blocking(move || {
            let api = api();
            let (path, already) = keep_link(&api, &got)?;
            let folder = folder_of(&api).map_err(|e| format!("Fusion's folder: {e}"))?;
            take_in(&api, &folder, &json!({"kinds": KINDS}))?;
            Ok(json!({"added": [{"name": path.file_name().map(|n| n.to_string_lossy()), "path": path,
                                 "size": got.body.len(), "already": already}]}))
        })
        .await,
    )
}

/// What a picture is by its first bytes: sites say all sorts of things about them, and only a picture may come through.
fn picture_kind(body: &[u8], said: &str) -> Option<&'static str> {
    let at = |i: usize, b: &[u8]| body.get(i..).is_some_and(|r| r.starts_with(b));
    if at(0, b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if at(0, b"\xff\xd8\xff") {
        Some("image/jpeg")
    } else if at(0, b"GIF8") {
        Some("image/gif")
    } else if at(0, b"RIFF") && at(8, b"WEBP") {
        Some("image/webp")
    } else if at(4, b"ftypavif") || at(4, b"ftypavis") {
        Some("image/avif")
    } else if at(0, b"BM") && said.starts_with("image/") {
        Some("image/bmp")
    } else if at(0, b"\0\0\x01\0") {
        Some("image/x-icon")
    } else if said.starts_with("image/svg") {
        Some("image/svg+xml")
    } else {
        None
    }
}

/// What a site may call a picture (some don't say, or say it's any file).
fn maybe_picture(kind: &str) -> bool {
    kind.starts_with("image/")
        || kind.starts_with("application/octet-stream")
        || kind.starts_with("binary/")
}

/// `POST /api/page-pictures` `{url}`: a picture in words pasted into a page of notes, fetched from its own site by this
/// computer (never through a service in between) so the page keeps its own copy. Only from the public web, as Ask reads
/// pages.
async fn page_picture(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> Response {
    if let Err(r) = s.guard.check(&m, &h) {
        return r.into_response();
    }
    let url = body.get("url").and_then(Value::as_str).unwrap_or_default();
    if url.trim().is_empty() {
        return fail(StatusCode::BAD_REQUEST, "url: the picture's address");
    }
    let got = match fusion_ask::web::fetch(
        &s.ask.web_settings(),
        url,
        PICTURE_BYTES,
        maybe_picture,
        &CancellationToken::new(),
    )
    .await
    {
        Ok(g) if g.cut => {
            return fail(
                StatusCode::BAD_REQUEST,
                &format!("The picture is larger than {} MB.", PICTURE_BYTES >> 20),
            );
        }
        Ok(g) => g,
        Err(e) => {
            return fail(
                StatusCode::BAD_REQUEST,
                &format!("The picture wasn't fetched: {e}"),
            );
        }
    };
    let Some(kind) = picture_kind(&got.body, &got.kind) else {
        return fail(
            StatusCode::BAD_REQUEST,
            &format!("What {} sent isn't a picture.", got.url),
        );
    };
    (
        [
            (header::CONTENT_TYPE, kind),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            (header::CONTENT_SECURITY_POLICY, "sandbox"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        got.body,
    )
        .into_response()
}

/// What a link leads to, read from the public web.
pub(crate) async fn fetch_link(
    settings: &fusion_ask::settings::WebSettings,
    address: &str,
) -> Result<fusion_ask::web::Fetched, String> {
    match fusion_ask::web::fetch(
        settings,
        address,
        LINK_BYTES,
        takes,
        &CancellationToken::new(),
    )
    .await
    {
        Ok(g) if g.cut => {
            Err("That file is too big to add from its link. Download it, then add the file.".into())
        }
        Ok(g) => Ok(g),
        Err(e) => Err(format!("The link wasn't added: {e}")),
    }
}

/// A fetched page or file in the folder, under its own name: where, and whether it was there already.
pub(crate) fn keep_link(
    api: &Api,
    got: &fusion_ask::web::Fetched,
) -> Result<(PathBuf, bool), String> {
    let name = link_name(&got.url, &got.kind, &got.body);
    if !name.ends_with(".html") {
        return keep_bytes(api, &name, &got.body);
    }
    // (where a page came from stays with it, as browsers write it)
    let mut body = fusion_documents::markup::saved_note(got.url.as_str()).into_bytes();
    body.extend_from_slice(&got.body);
    keep_bytes(api, &name, &body)
}

/// Something that isn't a file yet, kept in the folder as one.
pub(crate) fn keep_bytes(api: &Api, name: &str, body: &[u8]) -> Result<(PathBuf, bool), String> {
    let folder = folder_of(api).map_err(|e| format!("Fusion's folder: {e}"))?;
    let part = part_in(&folder);
    std::fs::write(&part, body)
        .and_then(|()| keep(&folder, &part, name, None, settle(api)))
        .map_err(|e| {
            let _ = std::fs::remove_file(&part);
            format!("{name} wasn't added: {e}")
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("fusion-added-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn a_picture_is_known_by_its_bytes() {
        let png = b"\x89PNG\r\n\x1a\n....";
        assert_eq!(
            picture_kind(png, "application/octet-stream"),
            Some("image/png")
        );
        assert_eq!(picture_kind(b"RIFF1234WEBPVP8 ", ""), Some("image/webp"));
        assert_eq!(
            picture_kind(b"<svg/>", "image/svg+xml; charset=utf-8"),
            Some("image/svg+xml")
        );
        // a page or anything else that calls itself a picture isn't one
        assert_eq!(picture_kind(b"<html><script>", "image/png"), None);
        assert_eq!(picture_kind(b"", "image/png"), None);
        assert!(maybe_picture("image/jpeg") && !maybe_picture("text/html"));
    }

    #[test]
    fn a_name_is_only_ever_a_name() {
        for (given, kept) in [
            ("../../etc/passwd", "passwd"),
            ("C:\\Users\\me\\Lease.pdf", "Lease.pdf"),
            (".hidden", "hidden"),
            ("a:b?.txt", "a b.txt"),
            ("...", "Added"),
            ("", "Added"),
            ("گھر.pdf", "گھر.pdf"),
        ] {
            assert_eq!(safe_name(given), kept, "{given:?}");
        }
        assert!(safe_name(&format!("{}.pdf", "ا".repeat(400))).len() <= 200);
    }

    #[test]
    fn files_are_kept_whole_settled_and_once() {
        let d = folder("save");
        let body = |name: &str, text: &str| {
            format!(
                "--b\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{name}\"\r\n\r\n{text}\r\n--b--\r\n"
            )
        };
        let settle = Duration::from_secs(120);
        let put = |name: &str, text: &str, written: Option<SystemTime>| {
            save(
                &d,
                "multipart/form-data; boundary=b",
                &mut body(name, text).as_bytes(),
                written,
                settle,
                None,
            )
        };
        let old = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let first = put("note.txt", "one", Some(old)).unwrap();
        assert_eq!(first[0]["name"], "note.txt");
        let at = |n: &str| std::fs::metadata(d.join(n)).unwrap().modified().unwrap();
        assert_eq!(at("note.txt"), old, "it keeps its own date");
        assert_eq!(put("note.txt", "one", None).unwrap()[0]["already"], true);
        assert_eq!(
            put("note.txt", "two", None).unwrap()[0]["name"],
            "note (2).txt"
        );
        assert!(
            at("note (2).txt").elapsed().unwrap() >= settle,
            "nothing left to wait for"
        );
        assert!(
            save(
                &d,
                "multipart/form-data; boundary=b",
                &mut &b"--b--\r\n"[..],
                None,
                settle,
                None
            )
            .is_err()
        );
        let left: Vec<_> = std::fs::read_dir(&d)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(left.len(), 2, "no part files: {left:?}");
        // a name that says nothing gets its ending from what's inside; one that says something is kept
        for (name, text, kept) in [
            ("Scan 12", "%PDF-1.7\nx", "Scan 12.pdf"),
            ("Minutes 3.12", "The boats are in.", "Minutes 3.12.txt"),
            ("LICENCE", "\u{1}\u{2}", "LICENCE"),
            ("keys.sqlite3", "The boats are out.", "keys.sqlite3"),
            ("photo.txt", "%PDF-1.7\ny", "photo.txt"),
        ] {
            assert_eq!(put(name, text, None).unwrap()[0]["name"], kept);
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_link_is_named_after_its_page_or_its_file() {
        let u = |s: &str| reqwest::Url::parse(s).unwrap();
        let page = b"<html><head><title>Kitchen ideas. Part 2</title></head><body>Hi</body></html>";
        assert_eq!(
            link_name(&u("https://e.org/x?y=1"), "text/html; charset=utf-8", page),
            "Kitchen ideas Part 2.html"
        );
        assert_eq!(
            link_name(
                &u("https://e.org/a/My%20lease.pdf"),
                "application/pdf",
                b"%PDF"
            ),
            "My lease.pdf"
        );
        assert_eq!(
            link_name(&u("https://e.org/get/77"), "application/pdf", b"%PDF"),
            "77.pdf"
        );
        assert!(takes("video/mp4") && !takes("application/octet-stream"));
    }
}
