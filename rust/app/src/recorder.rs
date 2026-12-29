//! Recording cameras, microphones, screens, windows and the computer's sound at once (`/api/recorder…`, ADR-158):
//! fusion-recorder's routes, and what happens to a finished recording. It goes to `<home>/added` as one ordinary file,
//! and from there to the library like anything added by hand.
//!
//! Only a press at this computer turns a camera, a microphone or the screen on: a page open through the tunnel or on a
//! phone sees that a recording is going, and can stop it, and no AI reaches any of this (`fusion_actions::never`).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime};

use axum::Router;
use axum::extract::{Path as Param, Request as Call};
use axum::routing::{MethodRouter, get, post, put};
use fusion_config::Result;
use fusion_flow::step::MetaChange;
use fusion_reads::api::{Api, Reply, Request, fail};
use fusion_reads::db;
use fusion_recorder::recorder::{Hooks, Recorder, Set, Window};
use fusion_recorder::source::{Kind, Quality, Source};
use fusion_recorder::take::{Journal, Want};
use fusion_recorder::tracks::{self, Track};
use pycompat::Py;
use serde_json::{Value, json};

use crate::original::Original;
use crate::units::fusion_reads::handle;

pub const ROUTES: [&str; 19] = [
    "GET /api/recorder",
    "GET /api/recorder/choices",
    "GET /api/recorder/picture",
    "POST /api/recorder/ask",
    "POST /api/recorder/look",
    "POST /api/recorder/check",
    "POST /api/recorder/start",
    "POST /api/recorder/pause",
    "POST /api/recorder/resume",
    "POST /api/recorder/stop",
    "POST /api/recorder/drop",
    "POST /api/recorder/again",
    "PUT /api/recorder/sets",
    "DELETE /api/recorder/sets",
    "GET /api/files/{id}/tracks",
    "GET /api/files/{id}/tracks/{track}",
    "POST /api/files/{id}/tracks/{track}",
    "GET /api/files/{id}/voices-by-microphone",
    "POST /api/files/{id}/voices-by-microphone",
];

/// What's still to be written on recordings that aren't in the library yet.
const WAITING: &str = "recorder-waiting.json";
/// Single tracks nobody opened for this long are deleted (they're made again when they're asked for).
const TRACK_DAYS: u64 = 14;

type Answered = std::pin::Pin<Box<dyn Future<Output = axum::response::Response> + Send>>;

/// A route without parameters of its own.
fn to(route: &'static str) -> impl Fn(Call) -> Answered + Clone + Send + Sync + 'static {
    move |req| Box::pin(handle(route, HashMap::new(), req))
}

fn id_of(id: String) -> HashMap<String, String> {
    HashMap::from([("id".to_string(), id)])
}

fn at(id: String, track: String) -> HashMap<String, String> {
    HashMap::from([("id".to_string(), id), ("track".to_string(), track)])
}

pub fn router() -> Router<Original> {
    let press = |route: &'static str| -> MethodRouter<Original> { post(to(route)) };
    Router::new()
        .route("/api/recorder", get(to("GET /api/recorder")))
        .route(
            "/api/recorder/choices",
            get(to("GET /api/recorder/choices")),
        )
        .route(
            "/api/recorder/picture",
            get(to("GET /api/recorder/picture")),
        )
        .route("/api/recorder/ask", press("POST /api/recorder/ask"))
        .route("/api/recorder/look", press("POST /api/recorder/look"))
        .route("/api/recorder/check", press("POST /api/recorder/check"))
        .route("/api/recorder/start", press("POST /api/recorder/start"))
        .route("/api/recorder/pause", press("POST /api/recorder/pause"))
        .route("/api/recorder/resume", press("POST /api/recorder/resume"))
        .route("/api/recorder/stop", press("POST /api/recorder/stop"))
        .route("/api/recorder/drop", press("POST /api/recorder/drop"))
        .route("/api/recorder/again", press("POST /api/recorder/again"))
        .route(
            "/api/recorder/sets",
            put(to("PUT /api/recorder/sets")).delete(to("DELETE /api/recorder/sets")),
        )
        .route(
            "/api/files/{id}/tracks",
            get(|Param(id): Param<String>, req: Call| {
                handle("GET /api/files/{id}/tracks", id_of(id), req)
            }),
        )
        .route(
            "/api/files/{id}/tracks/{track}",
            get(|Param((id, t)): Param<(String, String)>, req: Call| {
                handle("GET /api/files/{id}/tracks/{track}", at(id, t), req)
            })
            .post(|Param((id, t)): Param<(String, String)>, req: Call| {
                handle("POST /api/files/{id}/tracks/{track}", at(id, t), req)
            }),
        )
        .route(
            "/api/files/{id}/voices-by-microphone",
            get(|Param(id): Param<String>, req: Call| {
                handle("GET /api/files/{id}/voices-by-microphone", id_of(id), req)
            })
            .post(|Param(id): Param<String>, req: Call| {
                handle("POST /api/files/{id}/voices-by-microphone", id_of(id), req)
            }),
        )
}

static RECORDER: OnceLock<Arc<Recorder>> = OnceLock::new();

/// Whether something is being recorded now (paused doesn't count).
pub fn recording() -> bool {
    RECORDER.get().is_some_and(|r| r.recording())
}

fn ffmpeg_of(api: &Api) -> std::result::Result<String, String> {
    let set = api
        .cfg()
        .map(|c| fusion_reads::py::str_or_empty(c.get("ffmpeg_path")))
        .unwrap_or_default();
    fusion_reads::tools::need_ffmpeg(&set).map_err(|e| e.message)
}

fn recorder(api: &Arc<Api>) -> &'static Arc<Recorder> {
    RECORDER.get_or_init(|| {
        let home = fusion_reads::api::home(api);
        let (a, b, c, hidden) = (api.clone(), api.clone(), api.clone(), home.clone());
        Recorder::new(
            &home,
            Hooks {
                ffmpeg: Arc::new(move || ffmpeg_of(&a)),
                keep: Arc::new(move |made, j| keep(&b, &made.file, made.ext, j)),
                changed: Arc::new(move || {
                    c.publish(&fusion_reads::py::dict([(
                        "type",
                        Py::Str("recorder".into()),
                    )]));
                }),
                room: Arc::new(fusion_reads::storage::disk_free),
                hide: Arc::new(move |windows: &[Window]| {
                    // the windows Settings › Your screen keeps private stay out of these recordings too
                    let s = fusion_server::capture::Settings::load(&hidden);
                    let list: Vec<fusion_server::capture::Window> = windows
                        .iter()
                        .map(|w| fusion_server::capture::Window {
                            id: w.id,
                            app: w.app.clone(),
                            title: w.title.clone(),
                        })
                        .collect();
                    fusion_server::capture::left_out(&s, &list).0
                }),
            },
        )
    })
}

/// Recordings a crash left are put together, the notes that wait are written, and old single tracks go.
pub fn start(api: &Arc<Api>) {
    recorder(api).recover();
    let api = api.clone();
    let started = std::thread::Builder::new()
        .name("recorder-notes".into())
        .spawn(move || {
            tracks::sweep(&api.cache_dir().join("tracks"), TRACK_DAYS);
            let home = fusion_reads::api::home(&api);
            loop {
                std::thread::sleep(Duration::from_secs(10));
                write_notes(&api, &home);
            }
        });
    if let Err(e) = started {
        eprintln!("fusion: notes on recordings: {e}");
    }
}

/// Fusion is ending: what's being recorded is finished on the disk, and put together at the next start.
pub fn end() {
    if let Some(r) = RECORDER.get() {
        r.end(Duration::from_secs(8));
    }
}

// ---- a finished recording, into the library

fn keep(
    api: &Arc<Api>,
    file: &Path,
    ext: &str,
    j: &Journal,
) -> std::result::Result<PathBuf, String> {
    let began = SystemTime::UNIX_EPOCH + Duration::from_secs_f64(j.began.max(0.0));
    let name = if j.name.is_empty() {
        let (day, _) = fusion_server::capture::file_name(began, ext);
        format!("Recording {day}.{ext}")
    } else {
        format!("{}.{ext}", j.name)
    };
    let to = crate::added::add_file(api, file, &name, began)?;
    let home = fusion_reads::api::home(api);
    let _one = NOTES.lock().unwrap_or_else(|e| e.into_inner());
    let mut all = waiting(&home);
    all.push(json!({"path": to, "set": notes(j), "since": j.began}));
    save_waiting(&home, &all);
    Ok(to)
}

/// What the recording's metadata says of how it was made (the names the phone's recordings use too).
fn notes(j: &Journal) -> Value {
    let kinds: Vec<Kind> = j.tracks.iter().map(|t| t.source.kind).collect();
    let how = if kinds.contains(&Kind::Camera) {
        "camera"
    } else if kinds.iter().any(|k| k.is_picture()) {
        "screen"
    } else {
        "sound"
    };
    let on = if cfg!(target_os = "macos") {
        "This Mac"
    } else {
        "This computer"
    };
    let mut v = json!({"recorded.on": on, "recorded.how": how});
    if !j.agreed.is_empty() {
        v["recorded.agreed"] = json!(j.agreed);
    }
    let gaps: Vec<Value> = j
        .gaps
        .iter()
        .map(|g| {
            let mut one = json!({"at": round(g.at), "lasted": round(g.lasted), "why": g.why});
            if let Some(t) = g
                .source
                .as_ref()
                .and_then(|s| j.tracks.iter().find(|t| t.source.id == *s))
            {
                one["track"] = json!(t.source.name);
            }
            one
        })
        .chain((!j.stopped).then(|| json!({"at": round(j.seconds), "lasted": 0, "why": "cut"})))
        .collect();
    if !gaps.is_empty() {
        v["recorded.gaps"] = Value::Array(gaps);
    }
    v
}

fn round(x: f64) -> f64 {
    (x * 10.0).round() / 10.0
}

static NOTES: Mutex<()> = Mutex::new(());

fn waiting(home: &Path) -> Vec<Value> {
    std::fs::read(home.join(WAITING))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn save_waiting(home: &Path, all: &[Value]) {
    let to = home.join(WAITING);
    let done = if all.is_empty() {
        std::fs::remove_file(&to)
    } else {
        std::fs::write(&to, Value::Array(all.to_vec()).to_string())
    };
    if let Err(e) = done
        && e.kind() != std::io::ErrorKind::NotFound
    {
        eprintln!("fusion: {}: {e}", to.display());
    }
}

/// Writes each waiting note on its recording once the library has it.
fn write_notes(api: &Arc<Api>, home: &Path) {
    let _one = NOTES.lock().unwrap_or_else(|e| e.into_inner());
    let all = waiting(home);
    if all.is_empty() {
        return;
    }
    let left: Vec<Value> = all.iter().filter(|w| !noted(api, w)).cloned().collect();
    if left.len() != all.len() {
        save_waiting(home, &left);
    }
}

/// True: written, or there's nothing to write it on any more.
fn noted(api: &Arc<Api>, w: &Value) -> bool {
    let path = w["path"].as_str().unwrap_or_default();
    if !Path::new(path).is_file() {
        return true; // (deleted before the library got to it)
    }
    let done = (|| -> Result<bool> {
        let st = api.store()?;
        let Some(row) = db::one(
            &st,
            "SELECT id FROM media WHERE path = ?",
            &[Py::Str(path.into())],
        )?
        else {
            return Ok(false);
        };
        let id = db::i(db::at(&row, "id")).unwrap_or_default();
        let rid = fusion_resources::model::for_media(&st, id as i64)?;
        let change: MetaChange = serde_json::from_value(json!({"set": w["set"]}))
            .map_err(|e| fusion_config::PyError::new("ValueError", e.to_string()))?;
        fusion_steps::metadata::change_by_user(api, &st, rid, &change)?;
        Ok(true)
    })();
    match done {
        Ok(d) => d,
        Err(e) => {
            eprintln!("fusion: notes on {path}: {}", e.message);
            false
        }
    }
}

// ---- the routes

pub fn route(api: &Arc<Api>, route: &str, req: &Request) -> Option<Result<Reply>> {
    if !ROUTES.contains(&route) {
        return None;
    }
    Some(match answer(api, route, req) {
        Ok(r) => Ok(r),
        Err(e) => Ok(fail(&e, 400)),
    })
}

fn said(v: &Value) -> Reply {
    Reply::ok(fusion_resources::model::py_of_json(v))
}

fn body(req: &Request) -> std::result::Result<Value, String> {
    if req.body.is_empty() {
        return Ok(json!({}));
    }
    serde_json::from_slice(&req.body).map_err(|_| "Send a JSON object.".to_string())
}

fn part<T: serde::de::DeserializeOwned + Default>(
    v: &Value,
    k: &str,
) -> std::result::Result<T, String> {
    match v.get(k) {
        None | Some(Value::Null) => Ok(T::default()),
        Some(x) => serde_json::from_value(x.clone()).map_err(|e| format!("{k}: {e}")),
    }
}

fn answer(api: &Arc<Api>, route: &str, req: &Request) -> std::result::Result<Reply, String> {
    let r = recorder(api);
    let here = !req.headers.iter().any(|(k, _)| k == "x-fusion-via");
    let status = || {
        let mut v = r.status();
        v["here"] = json!(here);
        if !here && let Some(l) = v["looks"].as_array_mut() {
            l.clear();
        }
        Ok(said(&v))
    };
    if !here
        && !matches!(
            route,
            "GET /api/recorder" | "POST /api/recorder/stop" | "POST /api/recorder/pause"
        )
        && !route.contains("/api/files/")
    {
        return Err(
            "Recording with this computer's cameras, microphones and screens is started at the computer itself."
                .into(),
        );
    }
    let b = body(req)?;
    match route {
        "GET /api/recorder" => status(),
        "GET /api/recorder/choices" => Ok(said(&r.choices()?)),
        "GET /api/recorder/picture" => match r.picture(req.q("id").unwrap_or_default()) {
            Some(p) => Ok(Reply::Raw {
                status: 200,
                headers: vec![
                    ("Content-Type".into(), "image/jpeg".into()),
                    ("Cache-Control".into(), "no-store".into()),
                ],
                body: p.to_vec(),
            }),
            None => Ok(fail("No picture yet.", 404)),
        },
        "POST /api/recorder/ask" => {
            let k = b["kind"]
                .as_str()
                .and_then(Kind::parse)
                .ok_or("kind: camera, microphone or screen")?;
            r.ask(k)?;
            status()
        }
        "POST /api/recorder/look" => {
            r.look(&part::<Vec<Source>>(&b, "sources")?)?;
            status()
        }
        "POST /api/recorder/check" => Ok(said(&r.check(
            &part::<Vec<Source>>(&b, "sources")?,
            part::<Quality>(&b, "quality")?,
        )?)),
        "POST /api/recorder/start" => {
            let set: Set =
                serde_json::from_value(b["set"].clone()).map_err(|e| format!("set: {e}"))?;
            let agreed: Vec<String> = part::<Vec<String>>(&b, "agreed")?
                .into_iter()
                .map(|a| a.trim().to_string())
                .filter(|a| !a.is_empty())
                .collect();
            // (asked before it starts: a recording that's going is never cut short by the limit)
            crate::added::room(0)?;
            r.start(&set, b["title"].as_str().unwrap_or_default(), agreed)?;
            status()
        }
        "POST /api/recorder/pause" => wanted(r, Want::Pause).and_then(|()| status()),
        "POST /api/recorder/resume" => wanted(r, Want::Go).and_then(|()| status()),
        "POST /api/recorder/stop" => wanted(r, Want::Stop).and_then(|()| status()),
        "POST /api/recorder/drop" => wanted(r, Want::Drop).and_then(|()| status()),
        "POST /api/recorder/again" => {
            r.again();
            status()
        }
        "PUT /api/recorder/sets" => {
            r.save_set(serde_json::from_value(b).map_err(|e| format!("set: {e}"))?)?;
            Ok(said(&r.choices()?))
        }
        "DELETE /api/recorder/sets" => {
            r.delete_set(req.q("name").unwrap_or_default())?;
            Ok(said(&r.choices()?))
        }
        "GET /api/files/{id}/tracks" => {
            let f = file(api, req)?;
            let folder = f.cache(api);
            let all: Vec<Value> = f
                .tracks(api)
                .iter()
                .map(|t| {
                    let mut v = json!(t);
                    v["ready"] = json!(tracks::ready(t, &folder).is_some());
                    v
                })
                .collect();
            Ok(said(&json!({"tracks": all})))
        }
        "GET /api/files/{id}/tracks/{track}" => {
            let f = file(api, req)?;
            let t = f.track(api, req.param("track"))?;
            match tracks::ready(&t, &f.cache(api)) {
                Some(path) => Ok(Reply::File {
                    headers: vec![(
                        "Content-Type".into(),
                        if t.picture { "video/mp4" } else { "audio/mp4" }.into(),
                    )],
                    path,
                }),
                None => Ok(fail("This track hasn't been taken out yet.", 404)),
            }
        }
        // takes the track out into a file of its own (a copy, not made again), to be played
        "POST /api/files/{id}/tracks/{track}" => {
            let f = file(api, req)?;
            let t = f.track(api, req.param("track"))?;
            tracks::alone(&ffmpeg_of(api)?, &f.path, &t, &f.cache(api))?;
            Ok(said(&json!({"ready": true})))
        }
        _ => by_microphone(api, req, route.starts_with("POST")),
    }
}

fn wanted(r: &Arc<Recorder>, w: Want) -> std::result::Result<(), String> {
    if r.want(w) {
        Ok(())
    } else {
        Err("Nothing is being recorded.".into())
    }
}

// ---- a recording's tracks

struct File {
    id: i64,
    path: PathBuf,
    changed: String,
}

fn file(api: &Arc<Api>, req: &Request) -> std::result::Result<File, String> {
    let id = req.int_param("id").map_err(|e| e.message)?;
    let st = api.store().map_err(|e| e.message)?;
    let row = db::one(
        &st,
        "SELECT path, mtime_ns FROM media WHERE id = ?",
        &[fusion_reads::py::int(id)],
    )
    .map_err(|e| e.message)?
    .ok_or("There's no such file.")?;
    Ok(File {
        id,
        path: PathBuf::from(db::at(&row, "path").to_str()),
        changed: db::at(&row, "mtime_ns").to_str(),
    })
}

impl File {
    fn cache(&self, api: &Api) -> PathBuf {
        api.cache_dir()
            .join("tracks")
            .join(format!("{}-{}", self.id, self.changed))
    }

    fn tracks(&self, api: &Api) -> Vec<Track> {
        // (only files a recorder made have named tracks, and only these kinds hold them)
        let holds = self.path.extension().is_some_and(|e| {
            ["mp4", "m4a", "mov"]
                .iter()
                .any(|x| e.eq_ignore_ascii_case(x))
        });
        if !holds || !self.path.is_file() {
            return Vec::new();
        }
        ffmpeg_of(api)
            .map(|f| tracks::of(&f, &self.path))
            .unwrap_or_default()
    }

    fn track(&self, api: &Api, n: &str) -> std::result::Result<Track, String> {
        self.tracks(api)
            .into_iter()
            .find(|t| t.index.to_string() == n)
            .ok_or_else(|| "This recording has no such track.".to_string())
    }
}

fn second(row: &pycompat::Dict, k: &str) -> Option<f64> {
    fusion_reads::py::py_float(db::at(row, k)).ok()
}

/// `{microphones: [{index, name, speakers: [{speaker, name, lines, share}]}]}`: who was heard at which microphone. Each
/// line is given to the microphone it was clearly loudest at, and each speaker to the one most of their lines are at.
/// Working it out reads every microphone's whole track, so it's kept; `now`: do it if it isn't there yet.
fn by_microphone(api: &Arc<Api>, req: &Request, now: bool) -> std::result::Result<Reply, String> {
    let f = file(api, req)?;
    let mics: Vec<Track> = f
        .tracks(api)
        .into_iter()
        .filter(|t| t.kind == "microphone")
        .collect();
    if mics.len() < 2 {
        return Ok(said(&json!({"microphones": []})));
    }
    let folder = f.cache(api);
    let kept = folder.join("loudness.json");
    let read = || -> Option<Vec<Vec<f32>>> {
        serde_json::from_slice(&fusion_crypt::door::read(&kept).ok()?).ok()
    };
    let loud = match read().filter(|l| l.len() == mics.len()) {
        Some(l) => l,
        None if !now => return Ok(said(&json!({"microphones": null}))),
        None => {
            let ffmpeg = ffmpeg_of(api)?;
            let l = mics
                .iter()
                .map(|t| tracks::loudness(&ffmpeg, &f.path, t.index))
                .collect::<std::result::Result<Vec<_>, _>>()?;
            std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
            fusion_crypt::door::put(&kept, json!(l).to_string()).map_err(|e| e.to_string())?;
            l
        }
    };
    let usual: Vec<f32> = loud.iter().map(|m| tracks::usual(m)).collect();
    let st = api.store().map_err(|e| e.message)?;
    let rows = db::all(
        &st,
        "SELECT s.t0, s.t1, s.speaker, v.name FROM segments s LEFT JOIN speakers sp ON sp.media_id = s.media_id AND \
         sp.label = s.speaker LEFT JOIN voices v ON v.id = sp.voice_id WHERE s.media_id = ? AND s.speaker IS NOT NULL",
        &[Py::Int(f.id.into())],
    )
    .map_err(|e| e.message)?;
    // speaker -> (name, lines at each microphone)
    let mut heard: std::collections::BTreeMap<String, (String, Vec<usize>)> = Default::default();
    for r in &rows {
        let (Some(t0), Some(t1)) = (second(r, "t0"), second(r, "t1")) else {
            continue;
        };
        if let Some(m) = tracks::nearest(&loud, &usual, t0, t1) {
            let e = heard
                .entry(db::at(r, "speaker").to_str())
                .or_insert_with(|| {
                    (
                        fusion_reads::py::str_or_empty(db::at(r, "name")),
                        vec![0; mics.len()],
                    )
                });
            e.1[m] += 1;
        }
    }
    let out: Vec<Value> = mics
        .iter()
        .enumerate()
        .map(|(i, t)| {
            let speakers: Vec<Value> = heard
                .iter()
                .filter_map(|(who, (name, at))| {
                    let all: usize = at.iter().sum();
                    let best = (0..at.len()).max_by_key(|m| at[*m])?;
                    (best == i && at[i] * 2 > all).then(|| {
                        json!({"speaker": who, "name": name, "lines": at[i], "share": at[i] as f64 / all as f64})
                    })
                })
                .collect();
            json!({"index": t.index, "name": t.name, "speakers": speakers})
        })
        .collect();
    Ok(said(&json!({"microphones": out})))
}
