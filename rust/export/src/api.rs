//! `/api/everything` for Settings › Export everything, and what the command line shares with it.
//!
//! - `GET /api/everything`: what there is, how big, where it could go, and the last export.
//! - `POST /api/everything` `{to, without, with, own_files, readable}`: starts one, or goes on with one that stopped in
//!   that folder. `readable: true` says that the person knows that anyone can read what comes out: without it nothing
//!   starts, whether the library is locked or not.
//! - `POST /api/everything/stop`.

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use fusion_config::{PyError, Result};
use fusion_reads::api::{Api, Reply, Request, home};
use fusion_reads::db::value_error;
use fusion_reads::jobs::{self, Job};
use fusion_reads::storage::disk_free;
use fusion_resources::model::py_of_json;
use fusion_stores::offsite::Here;
use pycompat::Py;
use serde_json::{Value, json};

use crate::index::size;
use crate::{ABOUT, Chats, FORMAT, PARTS, Source, Wanted, Watch, files, iso};

pub const ROUTES: [&str; 3] = [
    "GET /api/everything",
    "POST /api/everything",
    "POST /api/everything/stop",
];

/// The last one, kept beside the library.
const LAST: &str = "export-everything.json";
const KIND: &str = "everything";
/// Left free on the drive.
const SPARE: u64 = 200 << 20;

/// What the app knows and this doesn't.
pub struct Host {
    pub chats: Arc<dyn Chats>,
    /// The namespace's name, when there's more than one.
    pub space: Box<dyn Fn() -> String + Send + Sync>,
}

static HOST: OnceLock<Host> = OnceLock::new();
/// One starts at a time.
static STARTING: Mutex<()> = Mutex::new(());
/// One is writing: a stopped one still does for a moment.
static WRITING: AtomicBool = AtomicBool::new(false);

struct Turn;

impl Turn {
    fn take() -> Result<Turn> {
        if WRITING.swap(true, Ordering::SeqCst) {
            return Err(value_error(BUSY));
        }
        Ok(Turn)
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        WRITING.store(false, Ordering::SeqCst);
    }
}

const BUSY: &str = "An export is running already. Stop it first, or wait until it's done.";

/// Once, as the app starts.
pub fn set_up(h: Host) {
    let _ = HOST.set(h);
}

pub fn route(api: &Arc<Api>, route: &str, req: &Request) -> Option<Result<Reply>> {
    if !ROUTES.contains(&route) {
        return None;
    }
    let answer = match route {
        "GET /api/everything" => about(api),
        "POST /api/everything" => start(api, req),
        _ => {
            if let Some(j) = running() {
                j.cancel(api);
            }
            Ok(json!({"stopped": true}))
        }
    };
    Some(answer.map(|v| Reply::ok(py_of_json(&v))))
}

fn running() -> Option<Arc<Job>> {
    jobs::running(KIND)
}

fn here(api: &Api) -> Result<Here> {
    Ok(Here::new(
        api.cfg()?.as_ref().clone(),
        api.env.clone(),
        home(api),
    ))
}

fn space() -> String {
    HOST.get().map(|h| (h.space)()).unwrap_or_default()
}

fn source(api: &Arc<Api>) -> Source {
    Source {
        api: api.clone(),
        chats: HOST.get().map(|h| h.chats.clone()),
    }
}

fn broken(e: crate::Stop) -> PyError {
    value_error(match e {
        crate::Stop::Asked => "Stopped.".into(),
        crate::Stop::Broken(m) | crate::Stop::Part(m) => m,
    })
}

fn about(api: &Arc<Api>) -> Result<Value> {
    let h = here(api)?;
    let sizes = files::sizes(&h, api.store()?.as_ref(), &Wanted::default()).map_err(broken)?;
    let vault_locked = files::in_shut_vault(&h, api.store()?.as_ref()).map_err(broken)?;
    let mut places: Vec<PathBuf> = fusion_stores::places::drives(&h.home);
    if let Some(user) = h.env.get("HOME").or_else(|| h.env.get("USERPROFILE")) {
        let user = PathBuf::from(user);
        places.extend(["Desktop", "Documents", "Downloads"].map(|d| user.join(d)));
    }
    let places: Vec<Value> = places
        .iter()
        .filter(|p| p.is_dir() && refused(&h, api, p).is_none())
        .map(|p| json!({"path": p.to_string_lossy(), "free": disk_free(p)}))
        .collect();
    let last: Value = std::fs::read(h.home.join(LAST))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or(Value::Null);
    let parts: Vec<Value> = PARTS
        .iter()
        .map(|p| json!({"id": p.id, "name": p.name, "about": p.about, "off": p.off}))
        .collect();
    Ok(json!({
        "parts": parts, "sizes": sizes.json(), "places": places, "locked": fusion_db::has_key(), "space": space(),
        "vault_locked": vault_locked, "last": last, "job": running().map(|j| j.id.clone()),
    }))
}

/// Why an export can't go in this folder.
fn refused(h: &Here, api: &Api, to: &Path) -> Option<String> {
    let real = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let at = real(to);
    if at.starts_with(real(&h.home)) {
        return Some("That's inside Fusion's own folder. Pick another one.".into());
    }
    let st = api.store().ok()?;
    let watched = fusion_reads::catalog::watches(&st).ok()?;
    watched
        .iter()
        .map(|w| crate::sql::text(w, "path"))
        .find(|w| !w.is_empty() && at.starts_with(real(Path::new(w))))
        .map(|w| {
            format!("Fusion watches {w}, so it would take the export in as new files. Pick a folder outside it.")
        })
}

/// A folder's name, from the namespace's.
fn name_of(space: &str) -> String {
    let day = iso().get(..10).unwrap_or_default().to_string();
    if space.is_empty() {
        format!("Fusion export {day}")
    } else {
        format!(
            "Fusion export {} {day}",
            files::tame(&space.replace(['/', '\\'], "-"))
        )
    }
}

/// An export of this namespace that stopped, in `to`.
fn unfinished(to: &Path, space: &str) -> Option<PathBuf> {
    let mut all: Vec<PathBuf> = std::fs::read_dir(to)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            let v: Option<Value> = std::fs::read(p.join(ABOUT))
                .ok()
                .and_then(|b| serde_json::from_slice(&b).ok());
            v.is_some_and(|v| {
                v["format"] == FORMAT && v["complete"] == false && v["namespace"] == space
            })
        })
        .collect();
    all.sort();
    all.pop()
}

/// How much is in a folder already.
fn weight(dir: &Path) -> u64 {
    let (mut n, mut dirs) = (0, vec![dir.to_path_buf()]);
    while let Some(d) = dirs.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            match e.metadata() {
                Ok(m) if m.is_dir() => dirs.push(e.path()),
                Ok(m) => n += m.len(),
                Err(_) => {}
            }
        }
    }
    n
}

/// Everything that can be wrong is found here, before anything is written: the folder the export goes in, made.
pub fn prepare(api: &Arc<Api>, want: &Wanted, readable: bool) -> Result<PathBuf> {
    if let Some(p) = want
        .without
        .iter()
        .chain(&want.with)
        .find(|w| !PARTS.iter().any(|p| p.id == w.as_str()))
    {
        let all: Vec<&str> = PARTS.iter().map(|p| p.id).collect();
        return Err(value_error(format!(
            "There's no part called {p:?}. They are: {}.",
            all.join(", ")
        )));
    }
    if want.to.as_os_str().is_empty() {
        return Err(value_error("Pick the folder the export goes in."));
    }
    if !want.to.is_absolute() {
        return Err(value_error("Give the folder's whole path, from the top."));
    }
    if !want.to.is_dir() {
        return Err(value_error(format!(
            "There's no folder {}. If it's on a drive, connect it.",
            want.to.display()
        )));
    }
    let h = here(api)?;
    if let Some(why) = refused(&h, api, &want.to) {
        return Err(value_error(why));
    }
    if !readable {
        return Err(value_error(if fusion_db::has_key() {
            "Your library is locked, and the export won't be: anyone who gets the folder can read all of it. Say that \
             that's fine to start."
        } else {
            "Anyone who gets the exported folder can read all of it. Say that that's fine to start."
        }));
    }
    let space = space();
    let (folder, had) = match unfinished(&want.to, &space) {
        Some(p) => {
            let n = weight(&p);
            (p, n)
        }
        None => {
            let name = name_of(&space);
            let free = (1..)
                .map(|n| match n {
                    1 => want.to.join(&name),
                    n => want.to.join(format!("{name} ({n})")),
                })
                .find(|p| !p.exists())
                .unwrap_or_else(|| want.to.join(&name));
            (free, 0)
        }
    };
    let need = files::sizes(&h, api.store()?.as_ref(), want)
        .map_err(broken)?
        .total(want)
        .saturating_sub(had);
    if let Some(free) = disk_free(&want.to)
        && free < need + SPARE
    {
        return Err(value_error(format!(
            "The export needs {} and {} has {} free. Leave something out, make room, or pick another drive.",
            size(need + SPARE),
            want.to.display(),
            size(free)
        )));
    }
    std::fs::create_dir_all(&folder)
        .map_err(|e| value_error(format!("Fusion can't write in {}: {e}", want.to.display())))?;
    Ok(folder)
}

fn keep(h: &Path, v: &Value) {
    let p = h.join(LAST);
    let tmp = p.with_extension("json.tmp");
    let done = std::fs::write(&tmp, format!("{v:#}\n")).and_then(|()| std::fs::rename(&tmp, &p));
    if let Err(e) = done {
        fusion_reads::logs::info(&format!("export-everything: {}: {e}", p.display()));
    }
}

/// Writes it, and keeps what came of it for the page. None: the person stopped it.
pub fn export(
    api: &Arc<Api>,
    want: &Wanted,
    folder: &Path,
    watch: &dyn Watch,
) -> Result<Option<Value>> {
    let _turn = Turn::take()?;
    let at = home(api);
    let mut v = json!({"folder": folder.to_string_lossy(), "to": want.to, "started": iso(), "wanted": want, "state": "stopped"});
    keep(&at, &v);
    let done = crate::run(&source(api), want, folder, &space(), watch);
    let (state, more, answer) = match done {
        Ok(d) => {
            let m = json!({"files": d.files, "bytes": d.bytes, "missing": d.missing});
            ("done", m, Ok(true))
        }
        Err(None) => ("stopped", json!({}), Ok(false)),
        Err(Some(why)) => ("failed", json!({"error": why}), Err(value_error(why))),
    };
    if let (Some(o), Some(m)) = (v.as_object_mut(), more.as_object()) {
        o.insert("state".into(), json!(state));
        o.insert("finished".into(), json!(iso()));
        o.extend(m.clone());
    }
    keep(&at, &v);
    answer.map(|whole| whole.then_some(v))
}

/// A job's Stop and Pause, and its bar: an event for each part and each hundredth.
struct OfJob<'a> {
    job: &'a Arc<Job>,
    last: Cell<u64>,
    part: std::cell::RefCell<String>,
}

impl Watch for OfJob<'_> {
    fn go_on(&self) -> bool {
        self.job.go_on()
    }

    fn says(&self, part: &str, done: u64, total: u64) {
        let step = done.saturating_mul(100).checked_div(total).unwrap_or(0);
        if self.last.get() == step && *self.part.borrow() == part {
            return;
        }
        self.last.set(step);
        self.part.replace(part.to_string());
        self.job.add(py_of_json(&json!({
            "type": "progress", "done": done, "total": total, "text": format!("{part}: {step}%"),
        })));
    }
}

fn start(api: &Arc<Api>, req: &Request) -> Result<Value> {
    let v: Value = serde_json::from_slice(&req.body)
        .map_err(|_| value_error("Send what to export as JSON."))?;
    let mut want: Wanted = serde_json::from_value(v.clone())
        .map_err(|e| value_error(format!("That isn't an export: {e}")))?;
    let to = want.to.to_string_lossy().trim().to_string();
    want.to = PathBuf::from(fusion_config::path::expanduser(&to, &api.env));
    let _one = STARTING.lock().unwrap_or_else(|e| e.into_inner());
    if running().is_some() || WRITING.load(Ordering::SeqCst) {
        return Err(value_error(BUSY));
    }
    let folder = prepare(api, &want, v["readable"] == true)?;
    let (a, f) = (api.clone(), folder.clone());
    let work: jobs::Work = Arc::new(move |job: &Arc<Job>| {
        let watch = OfJob {
            job,
            last: Cell::new(u64::MAX),
            part: Default::default(),
        };
        let done = export(&a, &want, &f, &watch)?;
        Ok(done.map_or(Py::None, |v| py_of_json(&v)))
    });
    let job = jobs::new_job(api, KIND, "Exporting everything", work);
    Ok(json!({"job": job.id, "folder": folder.to_string_lossy()}))
}
