//! The routes that hand out a recording's files (server.py): its transcript exported.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use fusion_catalogue::Store;
use fusion_config::path::PurePath;
use fusion_config::{PyError, Result};

use crate::activity::Entry;
use crate::api::{Api, Reply, Request, safe_name};
use crate::db;
use crate::export as X;
use crate::py::{dict, s};

pub const ROUTES: [&str; 11] = [
    "GET /api/files/{id}/export",
    "GET /api/files/{id}/fs",
    "POST /api/files/{id}/fs",
    "GET /api/sample",
    "GET /media/{id}",
    "GET /media/{id}/stream/{part}",
    "GET /api/files/{id}/clean",
    "GET /public/media/{id}",
    "GET /api/files/{id}/video",
    "GET /api/files/{id}/captions.vtt",
    "GET /api/files/{id}/poster.jpg",
];

pub fn handle(api: &Api, st: &Arc<Store>, route: &str, req: &Request) -> Option<Result<Reply>> {
    Some(match route {
        "GET /api/files/{id}/export" => export(api, st, req),
        // everything the filesystem said of it when it was catalogued; POST: read again now
        "GET /api/files/{id}/fs" => req
            .int_param("id")
            .and_then(|m| crate::fsmeta::get(st, m, false))
            .map(Reply::ok),
        "POST /api/files/{id}/fs" => req
            .int_param("id")
            .and_then(|m| crate::fsmeta::get(st, m, true))
            .map(Reply::ok),
        "GET /api/sample" => sample(api, st, req),
        // video=1: what the screen on a video recording's page plays
        "GET /media/{id}" if req.q_given("video").is_some() => video_media(api, st, req),
        "GET /media/{id}" => media(api, st, req),
        "GET /media/{id}/stream/{part}" => stream(api, st, req),
        "GET /api/files/{id}/clean" => clean_voices(api, st, req),
        "GET /public/media/{id}" => public_media(api, st, req),
        "GET /api/files/{id}/video" => video_status(api, st, req),
        "GET /api/files/{id}/captions.vtt" => captions(st, req),
        "GET /api/files/{id}/poster.jpg" => poster(api, st, req),
        _ => return None,
    })
}

/// A recording to play: its listening copy when the original is heavy (a video, audio over 320 kbps)
/// or one the browser can't play (listening.rs), else the file; streamed from where it is when it
/// isn't here. A heavy one without its copy yet plays as it is while the copy is made.
fn media(api: &Api, st: &Arc<Store>, req: &Request) -> Result<Reply> {
    use crate::listening as lc;
    let mid = req.int_param("id")?;
    let Some(row) = db::one(
        st,
        "SELECT path, ext, mtime_ns, has_video, bit_rate, size, duration, remote FROM media WHERE id = ?",
        &[crate::py::int(mid)],
    )?
    else {
        return Err(db::key_error("no such file"));
    };
    let cfg = api.cfg()?;
    let at = |k: &str| db::at(&row, k).clone();
    let cache = api.cache_dir();
    let ffmpeg = crate::py::str_or_empty(cfg.get("ffmpeg_path"));
    let original = req.q_given("original").is_some();
    if req.q_given("clean").is_some()
        && !original
        && let Some(clean) = lc::clean_ready(&cache, mid, &at("mtime_ns"))
    {
        return Ok(audio_file(clean)); // the player's Clean noise (GET /api/files/{id}/clean makes it)
    }
    let wanted = !original && lc::wanted(&row);
    if wanted && let Some(copy) = lc::ready(&cache, mid, &at("mtime_ns")) {
        return Ok(audio_file(copy));
    }
    let path = PathBuf::from(at("path").to_str());
    if !path.is_file() {
        let remote = at("remote");
        let via = if remote.truthy() {
            Some(remote.to_str())
        } else if let Some(p) = crate::api::peer_uri(&cfg, &at("path").to_str()) {
            Some(p)
        } else {
            crate::copies::where_(st, mid, &cfg)?
        };
        let Some(uri) = via else {
            return Ok(crate::api::fail(
                "the recording isn't there any more (moved, or its volume isn't mounted)",
                404,
            ));
        };
        if wanted {
            let home = crate::api::home(api);
            let ctx = crate::storage::Ctx {
                cfg: &cfg,
                env: &api.env,
                home: &home,
            };
            let url = crate::storage::served_url(&ctx, &uri)?;
            if !lc::playable(&row) {
                let dest = lc::path_for(&cache, mid, &at("mtime_ns"));
                return Ok(audio_file(lc::make(&ffmpeg, &url, &dest, "")?));
            }
            lc::soon(ffmpeg, &cache, mid, &at("mtime_ns"), url, false);
        }
        return stream_remote(api, &cfg, req, &uri);
    }
    if req.q_given("transcode").is_some() || (wanted && !lc::playable(&row)) {
        let copy = match lc::ready(&cache, mid, &at("mtime_ns")) {
            Some(c) => c,
            None => lc::make(
                &ffmpeg,
                &path.to_string_lossy(),
                &lc::path_for(&cache, mid, &at("mtime_ns")),
                "",
            )?,
        };
        return Ok(audio_file(copy));
    }
    if wanted {
        lc::soon(
            ffmpeg,
            &cache,
            mid,
            &at("mtime_ns"),
            path.to_string_lossy().to_string(),
            false,
        );
    }
    let shown = path.to_string_lossy().to_string();
    let suffix = PurePath::new(&shown).suffix().to_lowercase();
    let ctype = if suffix == ".m4a" || suffix == ".m4b" {
        "audio/mp4".to_string()
    } else {
        crate::mime::guess_type(&shown).unwrap_or_else(|| "application/octet-stream".into())
    };
    Ok(Reply::File {
        path,
        headers: vec![
            ("Content-Type".into(), ctype),
            ("Cache-Control".into(), "private".into()),
        ],
    })
}

/// The player's Clean noise: whether the recording's clean-voices copy (listening::CLEAN) is ready;
/// asking starts it (again=1: again after it failed).
fn clean_voices(api: &Api, st: &Arc<Store>, req: &Request) -> Result<Reply> {
    use crate::listening as lc;
    let mid = req.int_param("id")?;
    let Some(row) = db::one(
        st,
        "SELECT path, mtime_ns, remote FROM media WHERE id = ?",
        &[crate::py::int(mid)],
    )?
    else {
        return Err(db::key_error("no such file"));
    };
    let at = |k: &str| db::at(&row, k).clone();
    let cache = api.cache_dir();
    let status = |ready: bool, making: bool, error: Option<String>| {
        Reply::ok(dict([
            ("ready", pycompat::Py::Bool(ready)),
            ("making", pycompat::Py::Bool(making)),
            ("error", error.map_or(pycompat::Py::None, s)),
        ]))
    };
    if lc::clean_ready(&cache, mid, &at("mtime_ns")).is_some() {
        return Ok(status(true, false, None));
    }
    if req.q_given("again").is_some() {
        lc::failed(mid, true);
    }
    if !lc::making(mid, true) && lc::failed(mid, false).is_none() {
        let cfg = api.cfg()?;
        let path = PathBuf::from(at("path").to_str());
        let src = if let Some(copy) = lc::ready(&cache, mid, &at("mtime_ns")) {
            copy.to_string_lossy().to_string()
        } else if path.is_file() {
            path.to_string_lossy().to_string()
        } else {
            let remote = at("remote");
            let via = if remote.truthy() {
                Some(remote.to_str())
            } else if let Some(p) = crate::api::peer_uri(&cfg, &at("path").to_str()) {
                Some(p)
            } else {
                crate::copies::where_(st, mid, &cfg)?
            };
            let Some(uri) = via else {
                return Ok(status(
                    false,
                    false,
                    Some(
                        "the recording isn't there any more (moved, or its volume isn't mounted)"
                            .into(),
                    ),
                ));
            };
            let home = crate::api::home(api);
            let ctx = crate::storage::Ctx {
                cfg: &cfg,
                env: &api.env,
                home: &home,
            };
            crate::storage::served_url(&ctx, &uri)?
        };
        lc::soon(
            crate::py::str_or_empty(cfg.get("ffmpeg_path")),
            &cache,
            mid,
            &at("mtime_ns"),
            src,
            true,
        );
    }
    Ok(status(false, lc::making(mid, true), lc::failed(mid, false)))
}

fn audio_file(path: PathBuf) -> Reply {
    Reply::File {
        path,
        headers: vec![
            ("Content-Type".into(), "audio/mp4".into()),
            ("Cache-Control".into(), "private".into()),
        ],
    }
}

/// `stream_remote(request, uri)`: from rclone serve http (its VFS cache keeps what was played).
pub fn stream_remote(
    api: &Api,
    cfg: &fusion_config::settings::Settings,
    req: &Request,
    uri: &str,
) -> Result<Reply> {
    let home = crate::api::home(api);
    let ctx = crate::storage::Ctx {
        cfg,
        env: &api.env,
        home: &home,
    };
    let url = crate::storage::served_url(&ctx, uri)?;
    let forward = req
        .headers
        .iter()
        .filter(|(k, _)| k == "range" || k == "if-range")
        .cloned()
        .collect();
    Ok(Reply::Proxy {
        url,
        forward,
        keep: [
            "Content-Type",
            "Content-Length",
            "Content-Range",
            "Accept-Ranges",
        ]
        .iter()
        .map(|h| (*h).to_string())
        .collect(),
        headers: vec![("Cache-Control".into(), "private".into())],
    })
}

/// A public recording's sound, for anyone (its archival description says it's public and the
/// media part open).
fn public_media(api: &Api, st: &Arc<Store>, req: &Request) -> Result<Reply> {
    let mid = req.int_param("id")?;
    let d = crate::detail::description(st, mid)?;
    let access = crate::py::get_or_none(&d, "access").clone();
    let open = crate::py::dget(crate::py::get_or_none(&d, "description"), "open")?;
    let media_open = if open.truthy() {
        crate::py::get_attr(open, "media").map(|v| v.truthy())?
            || crate::py::get(open, "media").is_none()
    } else {
        true
    };
    if access != s("public") || !media_open {
        return Err(db::key_error("no such recording"));
    }
    let mut r = media(api, st, req)?;
    let extra = [
        ("Access-Control-Allow-Origin", "*"),
        ("Cache-Control", "public, max-age=3600"),
    ];
    match &mut r {
        Reply::File { headers, .. } | Reply::Raw { headers, .. } => {
            for (k, v) in extra {
                headers.retain(|(n, _)| !n.eq_ignore_ascii_case(k));
                headers.push((k.into(), v.into()));
            }
        }
        Reply::Json { status, body } => {
            r = Reply::Raw {
                status: *status,
                headers: vec![
                    (
                        "Content-Type".into(),
                        "application/json; charset=utf-8".into(),
                    ),
                    ("Access-Control-Allow-Origin".into(), "*".into()),
                    ("Cache-Control".into(), "public, max-age=3600".into()),
                ],
                body: db::dumps_u(body).into_bytes(),
            };
        }
        // streamed from a remote: sent before the original could add its headers
        Reply::Proxy { .. } | Reply::Command { .. } | Reply::Original | Reply::Stream { .. } => {}
    }
    Ok(r)
}

/// A short sample of a speaker or a voice (`n`: which of its samples), made once and kept.
fn sample(api: &Api, st: &Arc<Store>, req: &Request) -> Result<Reply> {
    use crate::listen as L;
    let n = req.int_query("n", 0)?.max(0);
    let Some(reference) = req.q_given("speaker").or_else(|| req.q_given("voice")) else {
        return Err(db::value_error("speaker or voice"));
    };
    let srcs = L::sources(st, reference)?;
    let plan = L::plan(&srcs, 12.0);
    if plan.is_empty() {
        return Err(db::lookup_error("no speech stored for that"));
    }
    let k = (n as usize) % plan.len();
    let (sp, turns) = &plan[k];
    let key = format!(
        "{}-{k}-{}",
        db::at(sp, "id").to_str(),
        L::turns_hash(turns).unsigned_abs() % 100_000_000
    );
    let dest = api
        .cache_dir()
        .join("web")
        .join("samples")
        .join(format!("{key}.wav"));
    let path = db::at(sp, "path").to_str();
    if !dest.is_file() {
        if let Some(dir) = dest.parent() {
            std::fs::create_dir_all(dir)
                .map_err(|e| fusion_config::path::os_error(&e, &dir.to_string_lossy()))?;
        }
        let cfg = api.cfg()?;
        let setting = crate::py::str_or_empty(cfg.get("ffmpeg_path"));
        // with no ffmpeg here yet, most sound is read in the program; ffmpeg is fetched for what's left
        let here = crate::tools::find("ffmpeg", &setting).is_none()
            && L::make_sample("", &path, turns, &dest, 12.0, true).is_ok();
        if !here {
            let ff = crate::tools::need_ffmpeg(&setting)?;
            L::make_sample(&ff, &path, turns, &dest, 12.0, true)?;
        }
    }
    let start = turns
        .first()
        .map_or_else(|| "0".to_string(), |t| pycompat::float_repr(t.0));
    Ok(Reply::File {
        path: dest,
        headers: vec![
            ("Content-Type".into(), "audio/wav".into()),
            ("X-Sample-Of".into(), plan.len().to_string()),
            (
                "X-Sample-File".into(),
                safe_name(PurePath::new(&path).name()),
            ),
            ("X-Sample-Label".into(), db::at(sp, "label").to_str()),
            ("X-Sample-Start".into(), start),
            ("X-Sample-Media".into(), db::at(sp, "media_id").to_str()),
        ],
    })
}

/// `tempfile.mkdtemp(prefix=...)`: a new folder only this user can open.
pub fn mkdtemp(prefix: &str) -> Result<PathBuf> {
    const CHARS: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789_";
    let base = std::env::temp_dir();
    for _ in 0..100 {
        let name: String = (0..8)
            .map(|_| CHARS[fastrand::usize(..CHARS.len())] as char)
            .collect();
        let dir = base.join(format!("{prefix}{name}"));
        #[cfg_attr(not(unix), expect(unused_mut, reason = "only Unix sets the mode"))]
        let mut b = std::fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
        match b.create(&dir) {
            Ok(()) => return Ok(dir),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(fusion_config::path::os_error(&e, &dir.to_string_lossy())),
        }
    }
    Err(PyError::new(
        "FileExistsError",
        "No usable temporary directory name found",
    ))
}

fn export(api: &Api, st: &Arc<Store>, req: &Request) -> Result<Reply> {
    let mid = req.int_param("id")?;
    let fmt = req.q("format").unwrap_or("txt");
    if fmt == "iiif" {
        return Ok(Reply::Raw {
            status: 302,
            headers: vec![
                ("Content-Type".into(), "text/plain; charset=utf-8".into()),
                (
                    "Location".into(),
                    format!("/api/files/{mid}/iiif?download=1"),
                ),
            ],
            body: b"302: Found".to_vec(),
        });
    }
    if !X::formats().contains(&fmt) {
        return Err(db::value_error(format!(
            "format: {}",
            X::formats().join(", ")
        )));
    }
    let cfg = api.cfg()?;
    let tmp = mkdtemp("pytts_dl_")?;
    let done = (|| {
        let (name, path) = X::one(
            st,
            mid,
            fmt,
            &tmp,
            &cfg.get("pdf_font").to_str(),
            &crate::py::str_or_empty(cfg.get("ffmpeg_path")),
        )?;
        let size = std::fs::metadata(&path)
            .map_err(|e| fusion_config::path::os_error(&e, &path.to_string_lossy()))?
            .len();
        let data = if size < 50_000_000 || within(&path, &tmp) {
            Some(
                std::fs::read(&path)
                    .map_err(|e| fusion_config::path::os_error(&e, &path.to_string_lossy()))?,
            )
        } else {
            None
        };
        api.log(
            st,
            Entry::new("download")
                .media(mid)
                .detail(dict([("format", s(fmt))])),
        );
        let n = PurePath::new(&name);
        let disp = (
            "Content-Disposition".to_string(),
            format!(
                "attachment; filename=\"{}{}\"",
                safe_name(n.stem()),
                n.suffix()
            ),
        );
        let Some(body) = data else {
            return Ok(Reply::File {
                path,
                headers: vec![disp],
            });
        };
        let ctype = X::mime(fmt)
            .map(String::from)
            .or_else(|| crate::mime::guess_type(&name))
            .unwrap_or_else(|| "application/octet-stream".into());
        Ok(Reply::Raw {
            status: 200,
            headers: vec![("Content-Type".into(), ctype), disp],
            body,
        })
    })();
    let _ = std::fs::remove_dir_all(&tmp);
    done
}

/// Whether `p` is inside `dir` (as `dir in p.parents`).
pub fn within(p: &Path, dir: &Path) -> bool {
    p.starts_with(dir) && p != dir
}

/// The recording isn't where the catalogue says, nor anywhere else it knows.
const GONE: &str = "the recording isn't there any more (moved, or its volume isn't mounted)";

/// What the screen on a video recording's page needs of its row.
fn screen_row(st: &Arc<Store>, mid: i64) -> Result<pycompat::Dict> {
    db::one(
        st,
        "SELECT path, ext, mtime_ns, has_video, duration, probe, remote, bit_rate, size FROM media WHERE id = ?",
        &[crate::py::int(mid)],
    )?
    .ok_or_else(|| db::key_error("no such file"))
}

/// Where a recording is: a file on this machine, a remote's (its own, a peer node's, an archive
/// copy), or nowhere known.
enum Place {
    Here(PathBuf),
    There(String),
    Gone,
}

fn place(
    st: &Arc<Store>,
    cfg: &fusion_config::Settings,
    mid: i64,
    row: &pycompat::Dict,
) -> Result<Place> {
    let path = db::at(row, "path").to_str();
    if Path::new(&path).is_file() {
        return Ok(Place::Here(PathBuf::from(path)));
    }
    let remote = db::at(row, "remote");
    let via = if remote.truthy() {
        Some(remote.to_str())
    } else if let Some(p) = crate::api::peer_uri(cfg, &path) {
        Some(p)
    } else {
        crate::copies::where_(st, mid, cfg)?
    };
    Ok(via.map_or(Place::Gone, Place::There))
}

/// Where a recording that isn't on this machine can be read from: the URL `rclone serve` gives its
/// remote's file or its copy in a store; None when it's here or nowhere known.
pub fn elsewhere(
    api: &Api,
    st: &Arc<Store>,
    cfg: &fusion_config::Settings,
    mid: i64,
) -> Result<Option<String>> {
    let row = screen_row(st, mid)?;
    match place(st, cfg, mid, &row)? {
        at @ Place::There(_) => source(api, cfg, &at),
        Place::Here(_) | Place::Gone => Ok(None),
    }
}

/// Where the player plays a recording from: "here" (the file on this machine), "copy" (not here: streamed
/// from its remote or its copy in a store, through `rclone serve`), or None (nowhere known).
pub fn plays_from(
    st: &Arc<Store>,
    cfg: &fusion_config::Settings,
    mid: i64,
) -> Result<Option<&'static str>> {
    let row = screen_row(st, mid)?;
    Ok(match place(st, cfg, mid, &row)? {
        Place::Here(_) => Some("here"),
        Place::There(_) => Some("copy"),
        Place::Gone => None,
    })
}

/// What ffmpeg reads it from: the file, else the URL rclone serve gives it.
fn source(api: &Api, cfg: &fusion_config::Settings, at: &Place) -> Result<Option<String>> {
    Ok(match at {
        Place::Here(p) => Some(p.to_string_lossy().into_owned()),
        Place::There(uri) => {
            let home = crate::api::home(api);
            let ctx = crate::storage::Ctx {
                cfg,
                env: &api.env,
                home: &home,
            };
            Some(crate::storage::served_url(&ctx, uri)?)
        }
        Place::Gone => None,
    })
}

fn ffmpeg_setting(cfg: &fusion_config::Settings) -> String {
    crate::py::str_or_empty(cfg.get("ffmpeg_path"))
}

/// Whether the screen plays the watching copy: the browser can't play the original as it is (its
/// container or codecs, as ffprobe said; hevc=1: the browser plays HEVC), or the page asked for the
/// copy (copy=1: the original didn't play there).
fn wants_copy(row: &pycompat::Dict, req: &Request) -> bool {
    use crate::watching as w;
    req.q_given("copy").is_some()
        || !w::plays_as_is(
            &db::at(row, "path").to_str(),
            &crate::py::str_or_empty(db::at(row, "ext")),
            w::streams(db::at(row, "probe")).as_ref(),
            req.q_given("hevc").is_some(),
        )
}

fn video_file(path: PathBuf, webm: bool) -> Reply {
    Reply::File {
        path,
        headers: vec![
            (
                "Content-Type".into(),
                (if webm { "video/webm" } else { "video/mp4" }).into(),
            ),
            ("Cache-Control".into(), "private".into()),
        ],
    }
}

/// The screen on a video recording's page: whether it has a picture, what plays it (the original
/// when the browser plays it as it is, else the watching copy) and whether that's ready. Asking
/// starts the copy, as GET /api/files/{id}/clean starts the clean one (again=1: again after it
/// failed; peek=1: only say). hevc=1 and copy=1 as `wants_copy` reads them. `stream` is where it plays in pieces
/// (`pieces`, HLS), for a slow way here or a video the browser can't play; with stream=1 (the page plays those) no
/// copy is started for one that has it. `kbps`: what the original takes.
fn video_status(api: &Api, st: &Arc<Store>, req: &Request) -> Result<Reply> {
    use crate::watching as w;
    let mid = req.int_param("id")?;
    let row = screen_row(st, mid)?;
    let cfg = api.cfg()?;
    let at = place(st, &cfg, mid, &row)?;
    let stream = (db::at(&row, "has_video").truthy()
        && req.q_given("copy").is_none()
        && !matches!(at, Place::Gone)
        && crate::pieces::fits(crate::py::number(db::at(&row, "duration"))))
    .then(|| format!("/media/{mid}/stream/index.m3u8"));
    let status = |plays: Option<&str>, ready: bool, making: Option<f64>, error: Option<String>| {
        Reply::ok(dict([
            ("video", pycompat::Py::Bool(plays.is_some())),
            ("plays", crate::py::opt_s(plays)),
            ("ready", pycompat::Py::Bool(ready)),
            ("making", pycompat::Py::Bool(making.is_some())),
            (
                "progress",
                making.map_or(pycompat::Py::None, pycompat::Py::Float),
            ),
            ("error", crate::py::opt_s(error)),
            ("stream", crate::py::opt_s(stream.as_deref())),
            (
                "kbps",
                pycompat::Py::Float(crate::listening::kbps(&row).round()),
            ),
        ]))
    };
    if !db::at(&row, "has_video").truthy() {
        return Ok(status(None, false, None, None));
    }
    if !wants_copy(&row, req) {
        let gone = matches!(at, Place::Gone).then(|| GONE.to_string());
        return Ok(status(Some("original"), gone.is_none(), None, gone));
    }
    let cache = api.cache_dir();
    let stamp = db::at(&row, "mtime_ns");
    if w::ready(&cache, mid, stamp).is_some() {
        return Ok(status(Some("copy"), true, None, None));
    }
    if req.q_given("again").is_some() {
        w::failed(mid, stamp, true);
    }
    if req.q_given("peek").is_none()
        && !(req.q_given("stream").is_some() && stream.is_some())
        && w::making(mid, stamp).is_none()
        && w::failed(mid, stamp, false).is_none()
    {
        let Some(src) = source(api, &cfg, &at)? else {
            return Ok(status(Some("copy"), false, None, Some(GONE.into())));
        };
        w::soon(
            ffmpeg_setting(&cfg),
            &cache,
            mid,
            stamp,
            src,
            crate::py::number(db::at(&row, "duration")),
        );
    }
    Ok(status(
        Some("copy"),
        false,
        w::making(mid, stamp),
        w::failed(mid, stamp, false),
    ))
}

/// `/media/{id}/stream/{part}`: a video recording in pieces (`pieces`), from where it is: `index.m3u8` is what a player
/// opens.
fn stream(api: &Api, st: &Arc<Store>, req: &Request) -> Result<Reply> {
    let mid = req.int_param("id")?;
    let row = screen_row(st, mid)?;
    if !db::at(&row, "has_video").truthy() {
        return Ok(crate::api::fail("it has no picture", 404));
    }
    let cfg = api.cfg()?;
    let Some(src) = source(api, &cfg, &place(st, &cfg, mid, &row)?)? else {
        return Ok(crate::api::fail(GONE, 404));
    };
    crate::pieces::answer(
        &ffmpeg_setting(&cfg),
        &src,
        &db::at(&row, "mtime_ns").to_str(),
        req.param("part"),
        &str::to_string,
    )
}

/// The same for a file that isn't a recording: `path` here, or on a remote. `to` as `pieces::answer` reads it.
pub fn stream_file(
    api: &Api,
    path: &str,
    part: &str,
    to: &dyn Fn(&str) -> String,
) -> Result<Reply> {
    let cfg = api.cfg()?;
    let local = Path::new(path);
    let (at, stamp) = match std::fs::metadata(local) {
        Ok(m) if m.is_file() => {
            let changed = m
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_nanos());
            (
                Place::Here(local.to_path_buf()),
                format!("{changed}-{}", m.len()),
            )
        }
        _ if crate::storage::is_remote(path, None) => {
            (Place::There(path.to_string()), String::new())
        }
        _ => (Place::Gone, String::new()),
    };
    let Some(src) = source(api, &cfg, &at)? else {
        return Ok(crate::api::fail(GONE, 404));
    };
    crate::pieces::answer(&ffmpeg_setting(&cfg), &src, &stamp, part, to)
}

/// `/media/{id}?video=1`: what the screen plays: the original when the browser plays it as it is
/// (streamed from where it is when it isn't here), else the watching copy once it's made (a 503
/// until then, which starts it: GET /api/files/{id}/video says when it's ready). A recording
/// without a picture: as without video=1.
fn video_media(api: &Api, st: &Arc<Store>, req: &Request) -> Result<Reply> {
    use crate::watching as w;
    let mid = req.int_param("id")?;
    let row = screen_row(st, mid)?;
    if !db::at(&row, "has_video").truthy() {
        return media(api, st, req);
    }
    let cfg = api.cfg()?;
    let at = place(st, &cfg, mid, &row)?;
    if !wants_copy(&row, req) {
        let webm = crate::py::str_or_empty(db::at(&row, "ext")).eq_ignore_ascii_case("webm");
        return match at {
            Place::Here(path) => Ok(video_file(path, webm)),
            Place::There(uri) => stream_remote(api, &cfg, req, &uri),
            Place::Gone => Ok(crate::api::fail(GONE, 404)),
        };
    }
    let cache = api.cache_dir();
    let stamp = db::at(&row, "mtime_ns");
    if let Some(copy) = w::ready(&cache, mid, stamp) {
        return Ok(video_file(copy, false));
    }
    if let Some(why) = w::failed(mid, stamp, false) {
        return Ok(crate::api::fail(&why, 500));
    }
    if w::making(mid, stamp).is_none() {
        let Some(src) = source(api, &cfg, &at)? else {
            return Ok(crate::api::fail(GONE, 404));
        };
        w::soon(
            ffmpeg_setting(&cfg),
            &cache,
            mid,
            stamp,
            src,
            crate::py::number(db::at(&row, "duration")),
        );
    }
    Ok(crate::api::fail(
        &format!(
            "the video is being made for the browser: GET /api/files/{mid}/video says when it's ready"
        ),
        503,
    ))
}

/// A video recording's poster: a frame about a tenth of the way in, at most 720p, made once and
/// kept; 404 when it has no picture, there's no ffmpeg or no frame comes out.
fn poster(api: &Api, st: &Arc<Store>, req: &Request) -> Result<Reply> {
    use crate::watching as w;
    let mid = req.int_param("id")?;
    let row = screen_row(st, mid)?;
    if !db::at(&row, "has_video").truthy() {
        return Ok(crate::api::fail("no poster: it has no picture", 404));
    }
    let jpeg = |path: PathBuf| Reply::File {
        path,
        headers: vec![
            ("Content-Type".into(), "image/jpeg".into()),
            ("Cache-Control".into(), "private, no-cache".into()),
        ],
    };
    let cache = api.cache_dir();
    let stamp = db::at(&row, "mtime_ns");
    if let Some(p) = w::poster_ready(&cache, mid, stamp) {
        return Ok(jpeg(p));
    }
    let cfg = api.cfg()?;
    let setting = ffmpeg_setting(&cfg);
    if crate::tools::find("ffmpeg", &setting).is_none() {
        return Ok(crate::api::fail(
            &format!("no poster: {}", w::NO_FFMPEG),
            404,
        ));
    }
    if let Some(why) = w::no_poster(mid, stamp, None) {
        return Ok(crate::api::fail(&why, 404));
    }
    // the file here, else the watching copy here, else the remote's
    let at = place(st, &cfg, mid, &row)?;
    let src = match (&at, w::ready(&cache, mid, stamp)) {
        (Place::Here(p), _) => p.to_string_lossy().into_owned(),
        (_, Some(copy)) => copy.to_string_lossy().into_owned(),
        _ => match source(api, &cfg, &at) {
            Ok(Some(src)) => src,
            Ok(None) => return Ok(crate::api::fail(&format!("no poster: {GONE}"), 404)),
            Err(e) => return Ok(crate::api::fail(&format!("no poster: {}", e.message), 404)),
        },
    };
    let dest = w::poster_path_for(&cache, mid, stamp);
    match w::poster(
        &setting,
        &src,
        &dest,
        crate::py::number(db::at(&row, "duration")),
    ) {
        Ok(p) => Ok(jpeg(p)),
        Err(e) => {
            // (ffmpeg said no: not asked again at every visit; a timeout is tried again)
            if e.kind == "ValueError" {
                w::no_poster(mid, stamp, Some(e.message.clone()));
            }
            Ok(crate::api::fail(&e.message, 404))
        }
    }
}

/// The transcript as WebVTT, for the captions on the screen (who speaks as `<v Name>`);
/// translation=1: each line's translation where it has one.
fn captions(st: &Arc<Store>, req: &Request) -> Result<Reply> {
    let mid = req.int_param("id")?;
    if db::one(
        st,
        "SELECT id FROM media WHERE id = ?",
        &[crate::py::int(mid)],
    )?
    .is_none()
    {
        return Err(db::key_error("no such file"));
    }
    let cues = crate::watching::cues(st, mid, req.q_given("translation").is_some())?;
    Ok(Reply::Raw {
        status: 200,
        headers: vec![
            ("Content-Type".into(), "text/vtt; charset=utf-8".into()),
            ("Cache-Control".into(), "private, no-cache".into()),
        ],
        body: crate::watching::vtt(&cues).into_bytes(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use pycompat::Py;

    /// Its folder, gone when the test ends (passed or not).
    struct Gone(PathBuf);

    impl Drop for Gone {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// A home with a copy of the HTTP fixture's catalogue (six recordings, none of them video), and a
    /// cache of its own.
    fn home() -> (Gone, Arc<Api>) {
        let dir = std::env::temp_dir().join(format!(
            "pytts-files-api-{}-{}",
            std::process::id(),
            fastrand::u32(..)
        ));
        std::fs::create_dir_all(dir.join("home")).unwrap();
        let fixture = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../fixture/home"));
        for f in ["pytts.db", "config.yml"] {
            std::fs::copy(fixture.join(f), dir.join("home").join(f)).unwrap();
        }
        let mut env = fusion_config::Env::default();
        env.set("HOME", &dir.to_string_lossy());
        env.set("PYTTS_HOME", &dir.join("home").to_string_lossy());
        env.set("PYTTS_CACHE", &dir.join("cache").to_string_lossy());
        (Gone(dir), Arc::new(Api::new(env, None, None)))
    }

    fn ask(api: &Arc<Api>, route: &str, id: i64, query: &[(&str, &str)]) -> Result<Reply> {
        let req = Request {
            method: "GET".into(),
            params: [("id".to_string(), id.to_string())].into(),
            query: query
                .iter()
                .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
                .collect(),
            ..Request::default()
        };
        crate::api::handle(api, route, &req)
    }

    fn get(api: &Arc<Api>, route: &str, id: i64, query: &[(&str, &str)]) -> Reply {
        ask(api, route, id, query).unwrap_or_else(|e| panic!("{route}: {}: {}", e.kind, e.message))
    }

    fn json(r: &Reply) -> Py {
        match r {
            Reply::Json { body, .. } => body.clone(),
            other => panic!("not JSON: {other:?}"),
        }
    }

    fn key<'a>(v: &'a Py, k: &str) -> &'a Py {
        crate::py::get_or_none(v, k)
    }

    /// A recording whose file isn't here plays from its copy in a store (the page says so, and doesn't call it
    /// unplayable); with no copy anywhere, nowhere.
    #[test]
    fn plays_from_the_copy_when_the_file_is_gone() {
        let (_gone, api) = home();
        let from = |api: &Arc<Api>| {
            let doc = json(&get(api, "GET /api/files/{id}", 1, &[]));
            key(key(&doc, "media"), "plays_from").clone()
        };
        assert_eq!(from(&api), Py::None);
        let st = api.store().unwrap();
        db::exec(
            &st,
            "INSERT INTO copies(media_id, store, path, at) VALUES (1, 'archive', 'archive:Fusion/dinner.wav', 1)",
            &[],
        )
        .unwrap();
        db::commit(&st).unwrap();
        assert_eq!(from(&api), s("copy"));
        let cfg = api.cfg().unwrap();
        assert_eq!(plays_from(&st, &cfg, 1).unwrap(), Some("copy"));
        assert_eq!(plays_from(&st, &cfg, 2).unwrap(), None);
    }

    /// A video recording in the catalogue: its file (there or not), what ffprobe said of it.
    fn add(api: &Arc<Api>, path: &Path, probe: &Py, duration: f64) -> i64 {
        let st = api.store().unwrap();
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let ext = path
            .extension()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        db::exec(
            &st,
            "INSERT INTO media(path, name, ext, dir, size, mtime_ns, duration, has_video, probe) \
             VALUES (?, ?, ?, ?, 1, 5, ?, 1, ?)",
            &[
                crate::py::s(path.to_string_lossy()),
                crate::py::s(name),
                crate::py::s(ext),
                crate::py::s(path.parent().unwrap_or(path).to_string_lossy()),
                Py::Float(duration),
                probe.clone(),
            ],
        )
        .unwrap();
        db::commit(&st).unwrap();
        db::i(&db::scalar(&st, "SELECT MAX(id) FROM media", &[]).unwrap()).unwrap()
    }

    const H264_AAC: &str = r#"{"streams": [{"codec_type": "video", "codec_name": "h264", "codec_tag_string": "avc1", "pix_fmt": "yuv420p"}, {"codec_type": "audio", "codec_name": "aac"}]}"#;

    #[test]
    fn captions_status_media_and_poster_routes() {
        let (dir, api) = home();
        // the captions: the transcript's lines, who speaks named as the page names them
        let r = get(&api, "GET /api/files/{id}/captions.vtt", 1, &[]);
        assert_eq!(r.content_type(), "text/vtt; charset=utf-8");
        let text = String::from_utf8(r.bytes()).unwrap();
        assert!(
            text.starts_with(
                "WEBVTT\n\n00:00:00.000 --> 00:00:02.000\n<v Hina>Tariq sahab aaj shaam"
            ),
            "{text}"
        );
        assert_eq!(text.matches(" --> ").count(), 36, "{text}");
        let e = ask(&api, "GET /api/files/{id}/captions.vtt", 999, &[]).unwrap_err();
        assert_eq!(e.kind, "KeyError");

        // a recording without a picture: no screen, no poster, and video=1 changes nothing
        let s = json(&get(&api, "GET /api/files/{id}/video", 1, &[]));
        assert_eq!(key(&s, "video"), &Py::Bool(false));
        assert_eq!(key(&s, "plays"), &Py::None);
        let p = get(&api, "GET /api/files/{id}/poster.jpg", 1, &[]);
        assert_eq!(p.status(), 404);
        let plain = format!("{:?}", get(&api, "GET /media/{id}", 1, &[]));
        let asked = format!("{:?}", get(&api, "GET /media/{id}", 1, &[("video", "1")]));
        assert_eq!(plain, asked);

        // an MP4 the browser plays, gone from its place: the original, said to be gone
        let gone = add(
            &api,
            &dir.0.join("nowhere/a.mp4"),
            &crate::py::s(H264_AAC),
            3.0,
        );
        let s = json(&get(&api, "GET /api/files/{id}/video", gone, &[]));
        assert_eq!(key(&s, "plays"), &crate::py::s("original"));
        assert_eq!(key(&s, "ready"), &Py::Bool(false));
        assert_eq!(key(&s, "error"), &crate::py::s(GONE));
        assert_eq!(
            get(&api, "GET /media/{id}", gone, &[("video", "1")]).status(),
            404
        );
        // ... and the copy when the page asks for it
        let s = json(&get(
            &api,
            "GET /api/files/{id}/video",
            gone,
            &[("copy", "1"), ("peek", "1")],
        ));
        assert_eq!(key(&s, "plays"), &crate::py::s("copy"));
        assert_eq!(key(&s, "making"), &Py::Bool(false));
        assert_eq!(key(&s, "error"), &Py::None);
        // an MKV: the copy; peek=1 only says, asking finds the file gone
        let mkv = add(&api, &dir.0.join("nowhere/b.mkv"), &Py::None, 3.0);
        let s = json(&get(
            &api,
            "GET /api/files/{id}/video",
            mkv,
            &[("peek", "1")],
        ));
        assert_eq!(
            (
                key(&s, "video"),
                key(&s, "plays"),
                key(&s, "ready"),
                key(&s, "error")
            ),
            (
                &Py::Bool(true),
                &crate::py::s("copy"),
                &Py::Bool(false),
                &Py::None
            )
        );
        let s = json(&get(&api, "GET /api/files/{id}/video", mkv, &[]));
        assert_eq!(key(&s, "error"), &crate::py::s(GONE));

        // with ffmpeg and ffprobe: real files
        let (Some(ff), Some(fp)) = (
            crate::tools::find("ffmpeg", ""),
            crate::tools::find("ffprobe", ""),
        ) else {
            eprintln!("the rest skipped: no ffmpeg or ffprobe");
            return;
        };
        let make = |name: &str, codecs: &[&str]| {
            let path = dir.0.join(name);
            let ok = std::process::Command::new(&ff)
                .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
                .arg("testsrc=size=320x240:rate=10:duration=2")
                .args([
                    "-f",
                    "lavfi",
                    "-i",
                    "sine=frequency=440:duration=2",
                    "-shortest",
                ])
                .args(codecs)
                .arg(&path)
                .status()
                .unwrap();
            assert!(ok.success());
            let out = std::process::Command::new(&fp)
                .args([
                    "-v",
                    "error",
                    "-print_format",
                    "json",
                    "-show_format",
                    "-show_streams",
                ])
                .arg(&path)
                .output()
                .unwrap();
            add(
                &api,
                &path,
                &crate::py::s(String::from_utf8_lossy(&out.stdout)),
                2.0,
            )
        };
        let mp4 = make(
            "ok.mp4",
            &["-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac"],
        );
        let s = json(&get(&api, "GET /api/files/{id}/video", mp4, &[]));
        assert_eq!(
            (key(&s, "plays"), key(&s, "ready")),
            (&crate::py::s("original"), &Py::Bool(true))
        );
        match get(&api, "GET /media/{id}", mp4, &[("video", "1")]) {
            Reply::File { path, headers } => {
                assert_eq!(path, dir.0.join("ok.mp4"));
                assert!(headers.contains(&("Content-Type".into(), "video/mp4".into())));
            }
            other => panic!("{other:?}"),
        }
        let avi = make("old.avi", &["-c:v", "mpeg4", "-c:a", "libmp3lame"]);
        assert_eq!(
            get(&api, "GET /media/{id}", avi, &[("video", "1")]).status(),
            503
        );
        let mut s = json(&get(&api, "GET /api/files/{id}/video", avi, &[]));
        for _ in 0..600 {
            if key(&s, "ready").truthy() || key(&s, "error").truthy() {
                break;
            }
            assert_eq!(key(&s, "making"), &Py::Bool(true), "{s:?}");
            std::thread::sleep(std::time::Duration::from_millis(100));
            s = json(&get(&api, "GET /api/files/{id}/video", avi, &[]));
        }
        assert_eq!(
            (key(&s, "plays"), key(&s, "ready"), key(&s, "error")),
            (&crate::py::s("copy"), &Py::Bool(true), &Py::None),
            "{s:?}"
        );
        let copy = dir.0.join(format!("cache/web/media/{avi}-5.mp4"));
        match get(&api, "GET /media/{id}", avi, &[("video", "1")]) {
            Reply::File { path, .. } => assert_eq!(path, copy),
            other => panic!("{other:?}"),
        }
        match get(&api, "GET /api/files/{id}/poster.jpg", avi, &[]) {
            Reply::File { path, headers } => {
                assert_eq!(path, dir.0.join(format!("cache/web/media/{avi}-5.jpg")));
                assert!(headers.contains(&("Content-Type".into(), "image/jpeg".into())));
                assert!(std::fs::read(path).unwrap().starts_with(b"\xff\xd8\xff"));
            }
            other => panic!("{other:?}"),
        }
        // without video=1 the sound is as it was: the listening copy, made now (the AVI isn't played)
        match get(&api, "GET /media/{id}", avi, &[]) {
            Reply::File { path, headers } => {
                assert_eq!(path, dir.0.join(format!("cache/web/media/{avi}-5.m4a")));
                assert!(headers.contains(&("Content-Type".into(), "audio/mp4".into())));
            }
            other => panic!("{other:?}"),
        }
    }
}
