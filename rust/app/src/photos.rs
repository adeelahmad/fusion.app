//! Photos from Apple and Google (`/api/photos…`, `fusion photos …`, ADR-151, ADR-195): the way out of iCloud Photos and
//! Google Photos. `fusion_photos` does
//! the work; here are the folder it goes to, the job that can be stopped and goes on after a restart, the watched
//! folder that takes the pictures in like any others, and the albums made into collections.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use fusion_photos::Trouble;
use fusion_photos::bring::{APART, Folder, Going, LIST, Report, Want};
use fusion_photos::export::{Export, Plan};
use fusion_photos::library::{self, Photos};
use fusion_reads::api::{Api, Reply, Request, fail};
use fusion_reads::db;
use fusion_reads::jobs::{Job, new_job};
use fusion_reads::py::{dict, int, s};
use fusion_resources::model::Ref;
use pycompat::Py;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::dictionary::{answer, now};

pub const ROUTES: [&str; 5] = [
    "GET /api/photos",
    "POST /api/photos/look",
    "POST /api/photos/start",
    "POST /api/photos/stop",
    "POST /api/photos/check",
];

const USAGE: &str = "usage: fusion photos PATH... [--to FOLDER] [--hidden] [--deleted]
       fusion photos --from-photos-app [--to FOLDER] [--hidden]
       fusion photos check [--to FOLDER]

Brings your photo library out of iCloud Photos or Google Photos into plain folders on this computer, and says whether
anything is missing. PATH is what Apple sent (privacy.apple.com, Request a copy of your data) or Google did
(takeout.google.com): its zip files, or the folder they're in. It can be stopped, and goes on from there the next time.
Nothing at Apple or Google is changed or deleted.

  --to FOLDER   where they go (Pictures/Photos from Apple, or from Google)
  --hidden      bring the hidden ones too, in a folder of their own
  --deleted     bring the recently deleted ones too, in a folder of their own
  check         read every file again and compare it with the list made when it came";

/// The command this same program is started with to ask the Photos app (`fusion_photos::library`).
pub const HELPER: &str = "photos-app";

// ---------------------------------------------------------------------------------------------- what's kept

/// Whose photos: each has its own import, folder and albums.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Whose {
    Apple,
    Google,
}

impl Whose {
    const ALL: [Whose; 2] = [Whose::Apple, Whose::Google];

    /// As a page asks for it: `from: "google"`; Apple's when it doesn't say.
    fn asked(from: Option<&str>) -> Whose {
        if from == Some("google") {
            Whose::Google
        } else {
            Whose::Apple
        }
    }
    fn name(self) -> &'static str {
        match self {
            Whose::Apple => "Apple",
            Whose::Google => "Google",
        }
    }
    fn state(self) -> &'static str {
        match self {
            Whose::Apple => "photos.json",
            Whose::Google => "photos-google.json",
        }
    }
    fn filed(self) -> &'static str {
        match self {
            Whose::Apple => "photos-albums.json",
            Whose::Google => "photos-google-albums.json",
        }
    }
}

/// `<home>/photos.json`: the last import, so it can go on after a restart and its numbers stay.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    to: PathBuf,
    /// From the Photos app rather than Apple's download.
    app: bool,
    paths: Vec<PathBuf>,
    want: Want,
    /// Read into the library as they come.
    library: bool,
    at: i64,
    /// It was at work when Fusion last looked: it goes on when Fusion starts.
    going: bool,
    ended: Option<i64>,
    report: Option<Report>,
    /// Zip files of Apple's set that weren't there.
    parts_missing: Vec<String>,
    /// Rows of Apple's lists whose date couldn't be read, and album pictures whose name was several pictures'.
    undated_rows: usize,
    unsure: usize,
    /// The Photos app let Fusion see only some.
    some: bool,
    error: String,
    check: Option<Check>,
}

/// Every file read again.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Check {
    at: i64,
    right: usize,
    wrong: Vec<String>,
}

static FILES: Mutex<()> = Mutex::new(());

struct Work {
    whose: Whose,
    job: Arc<Job>,
    checking: bool,
    /// Looking through the library still.
    looking: bool,
    at: Going,
}

static WORK: LazyLock<Mutex<Option<Work>>> = LazyLock::new(Mutex::default);

fn held<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn kept(home: &Path, whose: Whose) -> Saved {
    std::fs::read(home.join(whose.state()))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn write(path: &Path, v: &impl Serialize) -> Result<(), String> {
    let text = serde_json::to_vec_pretty(v).map_err(|e| e.to_string())?;
    let part = path.with_extension("part");
    std::fs::write(&part, text)
        .and_then(|()| std::fs::rename(&part, path))
        .map_err(|e| format!("{} couldn't be saved: {e}", path.display()))
}

fn change(home: &Path, whose: Whose, f: impl FnOnce(&mut Saved)) -> Result<Saved, String> {
    let _one = held(&FILES);
    let mut v = kept(home, whose);
    f(&mut v);
    write(&home.join(whose.state()), &v)?;
    Ok(v)
}

// ---------------------------------------------------------------------------------------------- where things are

fn person() -> PathBuf {
    std::env::home_dir().unwrap_or_default()
}

fn usual(whose: Whose) -> PathBuf {
    person()
        .join("Pictures")
        .join(format!("Photos from {}", whose.name()))
}

/// A path as a person types or drags it.
fn typed(text: &str) -> PathBuf {
    let t = text.trim().trim_matches(['"', '\'']);
    match t.strip_prefix('~') {
        Some(rest) => person().join(rest.trim_start_matches(['/', '\\'])),
        None => PathBuf::from(t),
    }
}

/// What looks like Apple's or Google's in Downloads: only looked for when asked, since macOS asks the person about that folder.
fn in_downloads(whose: Whose) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(person().join("Downloads"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            let n = p
                .file_name()
                .map(|n| n.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            let begins = match whose {
                Whose::Apple => "icloud photos",
                Whose::Google => "takeout",
            };
            n.starts_with(begins) && (n.ends_with(".zip") || p.is_dir())
        })
        .collect();
    found.sort();
    found
}

/// Whether one is the other, or inside it.
fn within(a: &Path, b: &Path) -> bool {
    let whole = |p: &Path| {
        // (a folder still to be made: its nearest one that's there, and the rest)
        let mut left = Vec::new();
        let mut at = p.to_path_buf();
        loop {
            if let Ok(real) = at.canonicalize() {
                return left.iter().rev().fold(real, |p, l| p.join(l));
            }
            let (Some(name), Some(up)) = (at.file_name(), at.parent()) else {
                return p.to_path_buf();
            };
            left.push(name.to_os_string());
            at = up.to_path_buf();
        }
    };
    whole(a).starts_with(whole(b))
}

fn right_places(paths: &[PathBuf], to: &Path) -> Result<(), String> {
    if !to.is_absolute() {
        return Err("Give the whole path of the folder to put them in.".into());
    }
    for p in paths {
        if split_end(p) == "photoslibrary" {
            return Err(
                "That's the Photos app's own library. Choose “From the Photos app on this Mac” to bring it over."
                    .into(),
            );
        }
        if !p.exists() {
            return Err(format!("{} isn't there.", p.display()));
        }
        if within(to, p) || within(p, to) {
            return Err(
                "Put them in a folder that isn't the one the download is in, or inside it.".into(),
            );
        }
    }
    Ok(())
}

fn split_end(p: &Path) -> String {
    p.extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default()
}

fn free(p: &Path) -> Option<u64> {
    let mut at = Some(p);
    while let Some(d) = at {
        if d.exists() {
            return fusion_reads::storage::disk_free(d);
        }
        at = d.parent();
    }
    None
}

fn photos() -> Photos {
    Photos::new(|| {
        let me = std::env::current_exe().unwrap_or_else(|_| "fusion".into());
        let mut c = std::process::Command::new(me);
        c.arg(HELPER);
        c
    })
}

// ---------------------------------------------------------------------------------------------- the work

/// The import itself, for the job and for the command line alike.
fn bring(v: &mut Saved, going: &mut dyn FnMut(bool, &Going) -> bool) -> Result<Report, Trouble> {
    let folder =
        |e: std::io::Error| Trouble::End(format!("{} can't be used: {e}.", v.to.display()));
    let mut to = Folder::open(&v.to).map_err(folder)?;
    let room = |need: u64, to: &Path| match free(to) {
        Some(f) if need.saturating_add(fusion_photos::bring::ROOM) > f => {
            Err(Trouble::End(format!(
                "They need {} more, and the disk has {} free. Free some room, or choose a folder on another disk.",
                size(need),
                size(f)
            )))
        }
        // (photos in Fusion's own folder count towards its limit; anywhere else they don't)
        _ if to.starts_with(fusion_reads::api::home(&crate::added::api())) => {
            crate::added::room(need).map_err(Trouble::End)
        }
        _ => Ok(()),
    };
    if v.app {
        room(0, &v.to)?;
        let mut from = photos();
        let things = from.list(&mut |n| {
            going(
                true,
                &Going {
                    done: n,
                    ..Going::default()
                },
            )
        })?;
        v.some = from.some;
        return to.bring(&things, &[], v.want, &mut from, &free, &mut |g| {
            going(false, g)
        });
    }
    let (mut from, plan) = Export::open(&v.paths).map_err(Trouble::End)?;
    (v.parts_missing, v.undated_rows, v.unsure) =
        (plan.parts_missing, plan.undated_rows, plan.unsure);
    room(to.to_come(&plan.things, v.want), &v.to)?;
    to.bring(
        &plan.things,
        &plan.missing,
        v.want,
        &mut from,
        &free,
        &mut |g| going(false, g),
    )
}

fn size(b: u64) -> String {
    let gb = b as f64 / 1e9;
    if gb >= 10.0 {
        format!("{gb:.0} GB")
    } else if gb >= 0.1 {
        format!("{gb:.1} GB")
    } else {
        format!("{:.0} MB", (b as f64 / 1e6).max(1.0))
    }
}

/// Work in the Jobs list: one at a time.
fn work_on(
    api: &Arc<Api>,
    whose: Whose,
    title: &str,
    checking: bool,
    f: impl Fn(&Arc<Api>, &Arc<Job>) -> Result<(), String> + Send + Sync + 'static,
) -> Result<(), String> {
    let mut at = held(&WORK);
    if at.is_some() {
        return Err("Fusion is still at work on your photos. Wait for it, or stop it.".into());
    }
    let a = api.clone();
    let job = new_job(
        api,
        "photos",
        title,
        Arc::new(move |job: &Arc<Job>| {
            let got = f(&a, job);
            *held(&WORK) = None;
            got.map(|()| Py::None)
                .map_err(|e| fusion_config::PyError::new("RuntimeError", e))
        }),
    );
    *at = Some(Work {
        whose,
        job,
        checking,
        looking: false,
        at: Going::default(),
    });
    Ok(())
}

/// How far it is, for the page at once and for the Jobs list now and then (it keeps every one it's told).
fn teller(job: &Arc<Job>) -> impl FnMut(bool, &Going) -> bool + use<> {
    let job = job.clone();
    let mut last: Option<Instant> = None;
    move |looking, g| {
        if last.is_none_or(|t| t.elapsed() > Duration::from_secs(15)) {
            last = Some(Instant::now());
            job.add(dict([
                ("type", s("progress")),
                ("done", int(g.done as i64)),
                ("total", int(g.of as i64)),
                ("text", s(g.name.clone())),
            ]));
        }
        if let Some(w) = held(&WORK).as_mut() {
            w.looking = looking;
            w.at = g.clone();
        }
        job.go_on()
    }
}

fn go(api: &Arc<Api>, home: &Path, whose: Whose) -> Result<(), String> {
    let h = home.to_path_buf();
    work_on(
        api,
        whose,
        &format!("Bringing your photos from {}", whose.name()),
        false,
        move |api, job| {
            let mut v = kept(&h, whose);
            let _ = std::fs::create_dir_all(&v.to);
            if v.library
                && let Err(e) = take_in(api, &v.to)
            {
                eprintln!("fusion: the folder of photos isn't watched: {e}");
            }
            let got = bring(&mut v, &mut teller(job));
            let error = match &got {
                Ok(_) => String::new(),
                Err(e) => e.to_string(),
            };
            change(&h, whose, |s| {
                (s.going, s.ended) = (false, Some(now()));
                (s.parts_missing, s.undated_rows, s.unsure, s.some) =
                    (v.parts_missing, v.undated_rows, v.unsure, v.some);
                s.error = error.clone();
                if let Ok(r) = got {
                    s.report = Some(r);
                }
            })?;
            if v.library {
                let _ = take_in(api, &v.to);
            }
            if error.is_empty() { Ok(()) } else { Err(error) }
        },
    )
}

/// The folder watched like any other: pictures and videos, without the second copies and what's out of sight.
fn take_in(api: &Arc<Api>, to: &Path) -> Result<(), String> {
    let ignore: Vec<String> = APART.iter().map(|d| format!("{d}/")).collect();
    crate::added::take_in(
        api,
        to,
        &json!({"kinds": ["image", "video"], "ignore": ignore}),
    )
}

// ---------------------------------------------------------------------------------------------- albums

/// Goes on with an import Fusion was stopped in the middle of, and keeps albums filed as their pictures come into
/// the library.
pub fn start(api: &Arc<Api>) {
    let api = api.clone();
    let started = std::thread::Builder::new()
        .name("photos".into())
        .spawn(move || {
            std::thread::sleep(Duration::from_secs(10));
            let home = fusion_reads::api::home(&api);
            if let Ok(st) = api.store()
                && let Err(e) = fusion_resources::model::date_pictures(&st)
            {
                eprintln!("fusion: pictures' own dates weren't read: {}", e.message);
            }
            // (one at a time: the other goes on once the first is done)
            let mut stopped: Vec<Whose> = Whose::ALL
                .into_iter()
                .filter(|w| kept(&home, *w).going)
                .collect();
            let mut albums = Whose::ALL.map(|w| (w, Albums::default()));
            loop {
                if held(&WORK).is_none()
                    && let Some(w) = stopped.pop()
                    && kept(&home, w).going
                    && let Err(e) = go(&api, &home, w)
                {
                    eprintln!("fusion: bringing your photos: {e}");
                }
                for (w, albums) in &mut albums {
                    if let Err(e) = albums.file(&api, &home, *w) {
                        eprintln!("fusion: albums from {}: {e}", w.name());
                    }
                }
                std::thread::sleep(Duration::from_secs(20));
            }
        });
    if let Err(e) = started {
        eprintln!("fusion: photos from Apple: {e}");
    }
}

/// Two that aren't albums, kept with them so that they too are done once: no album's name starts like this.
const FAVOURITE: &str = "\u{1}favourite";
const ARCHIVED: &str = "\u{1}archived";

/// Apple's and Google's albums as collections, favourites starred, and Google's archived ones put away. Each is done
/// once: what the person changes afterwards stays as they made it.
#[derive(Default)]
struct Albums {
    /// The list as last read: its length, and what's still to file (path in the library, albums).
    read: Option<(PathBuf, u64)>,
    left: Vec<(String, Vec<String>)>,
}

/// `<home>/photos-albums.json`: what was put in, album by album.
type Filed = HashMap<String, HashSet<String>>;

impl Albums {
    fn file(&mut self, api: &Arc<Api>, home: &Path, whose: Whose) -> Result<(), String> {
        let v = kept(home, whose);
        if !v.library || v.to.as_os_str().is_empty() {
            return Ok(());
        }
        let len = std::fs::metadata(v.to.join(LIST)).map_or(0, |m| m.len());
        let now = Some((v.to.clone(), len));
        let done = home.join(whose.filed());
        let filed = || -> Filed {
            std::fs::read(&done)
                .ok()
                .and_then(|b| serde_json::from_slice(&b).ok())
                .unwrap_or_default()
        };
        if self.read != now {
            let filed = filed();
            let folder = Folder::open(&v.to).map_err(|e| e.to_string())?;
            self.left = folder
                .pictures()
                .filter_map(|l| {
                    let k = l.files.first()?;
                    if APART.iter().any(|a| k.path.starts_with(&format!("{a}/"))) {
                        return None;
                    }
                    let path = folder.path(k);
                    let path = fusion_config::homeplace::real(&path).unwrap_or(path);
                    let path = path.to_string_lossy().into_owned();
                    let albums: Vec<String> = l
                        .note
                        .albums
                        .iter()
                        .map(String::as_str)
                        .chain(l.note.favourite.then_some(FAVOURITE))
                        .chain(l.note.archived.then_some(ARCHIVED))
                        .filter(|a| !filed.get(*a).is_some_and(|f| f.contains(&path)))
                        .map(str::to_string)
                        .collect();
                    (!albums.is_empty()).then_some((path, albums))
                })
                .collect();
            self.read = now;
        }
        if self.left.is_empty() {
            return Ok(());
        }
        let st = api.store().map_err(|e| e.message)?;
        let mut into: HashMap<&str, Vec<(Ref, &str)>> = HashMap::new();
        let mut still = Vec::new();
        for (path, albums) in &self.left {
            let row = db::one(
                &st,
                "SELECT (SELECT id FROM media WHERE path = ?) AS m, (SELECT id FROM resources WHERE path = ?) AS r",
                &[s(path.clone()), s(path.clone())],
            )
            .map_err(|e| e.message)?;
            let id = |k: &str| row.as_ref().and_then(|r| db::i(db::at(r, k)));
            match id("m").map(Ref::Media).or(id("r").map(Ref::Resource)) {
                Some(r) => {
                    for a in albums {
                        into.entry(a).or_default().push((r, path));
                    }
                }
                None => still.push((path.clone(), albums.clone())),
            }
        }
        if into.is_empty() {
            return Ok(());
        }
        let mut filed = filed();
        for (album, pictures) in into {
            let refs: Vec<Ref> = pictures.iter().map(|(r, _)| *r).collect();
            if album.starts_with('\u{1}') {
                if !marked(api, album, &refs) {
                    // (tried again the next time)
                    for (_, p) in &pictures {
                        still.push(((*p).to_string(), vec![album.to_string()]));
                    }
                    continue;
                }
                filed
                    .entry(album.to_string())
                    .or_default()
                    .extend(pictures.iter().map(|(_, p)| (*p).to_string()));
                continue;
            }
            // (one that can't be made isn't tried for ever; the album's name is in the picture's .xmp all the same)
            if let Err(e) = collection(&st, album, whose).and_then(|cid| {
                fusion_resources::read::collect(&st, cid, "add", &refs)
                    .map(|_| ())
                    .map_err(|e| e.message)
            }) {
                eprintln!("fusion: the album {album:?} isn't a collection: {e}");
            }
            filed
                .entry(album.to_string())
                .or_default()
                .extend(pictures.iter().map(|(_, p)| (*p).to_string()));
        }
        write(&done, &filed)?;
        self.left = still;
        Ok(())
    }
}

/// Starred, or put away, as Files and the Photos page do it.
fn marked(api: &Arc<Api>, what: &str, refs: &[Ref]) -> bool {
    let refs: Vec<String> = refs
        .iter()
        .map(|r| match r {
            Ref::Media(i) => format!("m{i}"),
            Ref::Resource(i) => format!("x{i}"),
        })
        .collect();
    let route = if what == ARCHIVED {
        "POST /api/gallery/archive"
    } else {
        "POST /api/files/star"
    };
    refs.chunks(500).all(|some| {
        let req = Request {
            method: "POST".into(),
            body: json!({"refs": some, "on": true}).to_string().into_bytes(),
            ..Request::default()
        };
        fusion_reads::api::handle(api, route, &req).is_ok()
    })
}

/// The collection of that name, made when there's none.
fn collection(st: &Arc<fusion_catalogue::Store>, album: &str, whose: Whose) -> Result<i64, String> {
    let name: String = album.split_whitespace().collect::<Vec<_>>().join(" ");
    let name: String = name.chars().take(80).collect();
    let name = name.trim();
    let here = db::one(
        st,
        "SELECT id FROM collections WHERE name = ? COLLATE NOCASE",
        &[s(name)],
    )
    .map_err(|e| e.message)?;
    if let Some(id) = here.and_then(|r| db::i(db::at(&r, "id"))) {
        return Ok(id);
    }
    fusion_reads::collect::create(
        st,
        &s(name),
        &format!("An album from {} Photos", whose.name()),
        &Py::None,
        None,
        &[],
    )
    .map_err(|e| e.message)
}

// ---------------------------------------------------------------------------------------------- the page

pub fn route(api: &Arc<Api>, route: &str, req: &Request) -> Option<fusion_config::Result<Reply>> {
    if !ROUTES.contains(&route) {
        return None;
    }
    let home = fusion_reads::api::home(api);
    Some(Ok(
        answered(api, &home, route, req).unwrap_or_else(|e| fail(&e, 400))
    ))
}

fn paths_in(body: &Value) -> Vec<PathBuf> {
    body["paths"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|t| !t.trim().is_empty())
        .map(typed)
        .collect()
}

fn answered(api: &Arc<Api>, home: &Path, route: &str, req: &Request) -> Result<Reply, String> {
    let body: Value = if req.body.is_empty() {
        json!({})
    } else {
        serde_json::from_slice(&req.body).map_err(|_| "Send a JSON object.".to_string())?
    };
    let whose = Whose::asked(req.q_given("from").or(body["from"].as_str()));
    let to = || match body["to"].as_str() {
        Some(t) if !t.trim().is_empty() => typed(t),
        _ => usual(whose),
    };
    match route {
        "POST /api/photos/look" => {
            let mut paths = paths_in(&body);
            let found = paths.is_empty();
            if found {
                paths = in_downloads(whose);
            }
            if paths.is_empty() {
                return Ok(answer(&json!({"paths": []})));
            }
            let to = to();
            right_places(&paths, &to)?;
            let (_, plan) = Export::open(&paths)?;
            return Ok(answer(&seen(&paths, &plan, &to)));
        }
        "POST /api/photos/start" => {
            let app = body["app"].as_bool().unwrap_or(false) && whose == Whose::Apple;
            let (paths, to) = (paths_in(&body), to());
            if app && !library::here() {
                return Err(
                    "The Photos app is only on a Mac. Use Apple's download on this computer."
                        .into(),
                );
            }
            if !app && paths.is_empty() {
                return Err(format!("Say where {}'s files are.", whose.name()));
            }
            right_places(if app { &[] } else { &paths }, &to)?;
            if held(&WORK).is_some() {
                return Err(
                    "Fusion is still at work on your photos. Wait for it, or stop it.".into(),
                );
            }
            std::fs::create_dir_all(&to)
                .map_err(|e| format!("{} can't be made: {e}.", to.display()))?;
            let yes = |k: &str| body[k].as_bool().unwrap_or(false);
            change(home, whose, |s| {
                let check = s.check.take().filter(|_| s.to == to);
                *s = Saved {
                    to,
                    app,
                    paths,
                    want: Want {
                        hidden: yes("hidden"),
                        deleted: yes("deleted"),
                    },
                    library: body["library"].as_bool().unwrap_or(true),
                    at: now(),
                    going: true,
                    check,
                    ..Saved::default()
                };
            })?;
            go(api, home, whose)?;
        }
        "POST /api/photos/stop" => {
            let job = held(&WORK).as_ref().map(|w| w.job.clone());
            if let Some(j) = job {
                change(home, whose, |s| s.going = false)?;
                j.cancel(api);
            }
        }
        "POST /api/photos/check" => {
            let v = kept(home, whose);
            if v.report.is_none() {
                return Err("Bring your photos over first.".into());
            }
            let h = home.to_path_buf();
            work_on(
                api,
                whose,
                &format!("Checking your photos from {}", whose.name()),
                true,
                move |_, job| {
                    let mut tell = teller(job);
                    let (right, wrong) = Folder::open(&v.to)
                        .map_err(|e| e.to_string())?
                        .check(&mut |g| tell(false, g))
                        .map_err(|e| e.to_string())?;
                    change(&h, whose, |s| {
                        s.check = Some(Check {
                            at: now(),
                            right,
                            wrong,
                        });
                    })?;
                    Ok(())
                },
            )?;
        }
        _ => {}
    }
    Ok(answer(&shown(home, whose)))
}

/// What's in Apple's files, before anything is copied.
fn seen(paths: &[PathBuf], plan: &Plan, to: &Path) -> Value {
    let on = |t: &&fusion_photos::Thing| !t.hidden && !t.deleted;
    let count = |f: &dyn Fn(&fusion_photos::Thing) -> bool| {
        plan.things.iter().filter(on).filter(|t| f(t)).count()
    };
    let bytes = |f: &dyn Fn(&fusion_photos::Thing) -> bool| -> u64 {
        plan.things
            .iter()
            .filter(|t| f(t))
            .flat_map(|t| &t.parts)
            .filter_map(|p| p.size)
            .sum()
    };
    let video = |t: &fusion_photos::Thing| {
        t.parts
            .first()
            .is_some_and(|p| fusion_photos::is_video(&p.name))
    };
    json!({
        "paths": paths,
        "pictures": count(&|t| !t.other && !video(t)),
        "videos": count(&|t| video(t)),
        "live": count(&|t| t.parts.iter().any(|p| p.role == fusion_photos::Role::Live)),
        "others": count(&|t| t.other),
        "hidden": plan.things.iter().filter(|t| t.hidden && !t.deleted).count(),
        "deleted": plan.things.iter().filter(|t| t.deleted).count(),
        "favourites": count(&|t| t.favourite),
        "archived": count(&|t| t.archived),
        "albums": plan.albums,
        "listed": plan.listed,
        "missing": plan.missing.len(),
        "parts_missing": plan.parts_missing,
        "bytes": bytes(&|t| !t.hidden && !t.deleted),
        "bytes_all": bytes(&|_| true),
        "free": free(to),
        // something of Apple's own in it: a list of theirs, or one of their file names
        "google": plan.google,
        "apple": !plan.google && (plan.listed > 0 || paths.iter().any(|p| p.to_string_lossy().to_lowercase().contains("icloud"))),
    })
}

fn shown(home: &Path, whose: Whose) -> Value {
    let v = kept(home, whose);
    let work = held(&WORK).as_ref().map(|w| {
        json!({"job": w.job.id, "from": w.whose.name().to_lowercase(), "checking": w.checking, "looking": w.looking, "since": w.job.created,
               "done": w.at.done, "of": w.at.of, "name": w.at.name, "bytes": w.at.bytes})
    });
    let last = (v.at > 0).then(|| {
        let mut l = serde_json::to_value(&v).unwrap_or_default();
        l["whole"] = v.report.as_ref().is_some_and(Report::whole).into();
        l
    });
    json!({"mac": library::here(), "usual": usual(whose), "apart": APART, "last": last, "work": work})
}

// ---------------------------------------------------------------------------------------------- the command

/// `fusion photos …`
pub fn command(words: &[String]) -> ExitCode {
    let (mut v, mut check, mut rest) = (
        Saved {
            to: PathBuf::new(),
            ..Saved::default()
        },
        false,
        words.iter(),
    );
    while let Some(w) = rest.next() {
        match w.as_str() {
            "-h" | "--help" | "help" => {
                println!("{USAGE}");
                return ExitCode::SUCCESS;
            }
            "--to" => match rest.next() {
                Some(t) => v.to = typed(t),
                None => return usage(),
            },
            "--hidden" => v.want.hidden = true,
            "--deleted" => v.want.deleted = true,
            "--from-photos-app" => v.app = true,
            "check" if v.paths.is_empty() => check = true,
            w if w.starts_with('-') => return usage(),
            w => v.paths.push(typed(w)),
        }
    }
    if !check && v.app != v.paths.is_empty() {
        return usage();
    }
    if v.to.as_os_str().is_empty() {
        let google = v
            .paths
            .iter()
            .any(|p| p.to_string_lossy().to_lowercase().contains("takeout"));
        v.to = usual(if google { Whose::Google } else { Whose::Apple });
    }
    // (a path given from here, as on any command line)
    if let Ok(here) = std::env::current_dir() {
        v.to = here.join(&v.to);
        v.paths = v.paths.iter().map(|p| here.join(p)).collect();
    }
    let mut last = Instant::now();
    let mut tell = |looking: bool, g: &Going| {
        if last.elapsed() > Duration::from_secs(2) {
            last = Instant::now();
            if looking {
                eprintln!("Looking through your library: {}", g.done);
            } else {
                eprintln!("{} of {}  {}", g.done, g.of, g.name);
            }
        }
        true
    };
    let done = if check {
        Folder::open(&v.to)
            .map_err(|e| e.to_string())
            .and_then(|f| f.check(&mut |g| tell(false, g)).map_err(|e| e.to_string()))
            .map(|(right, wrong)| {
                println!("{right} files are as they came.");
                for w in &wrong {
                    println!("changed or gone: {w}");
                }
                wrong.is_empty()
            })
    } else {
        right_places(&v.paths, &v.to)
            .and_then(|()| bring(&mut v, &mut tell).map_err(|e| e.to_string()))
            .map(|r| {
                println!("{}", said(&v, &r));
                r.whole() && v.parts_missing.is_empty() && !v.some
            })
    };
    match done {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("fusion photos: {e}");
            ExitCode::FAILURE
        }
    }
}

fn usage() -> ExitCode {
    eprintln!("{USAGE}");
    ExitCode::from(2)
}

fn said(v: &Saved, r: &Report) -> String {
    let mut out = vec![format!(
        "{} of {} are in {} ({} new, {}).",
        r.here,
        r.of,
        v.to.display(),
        r.new,
        size(r.bytes)
    )];
    let mut add = |n: usize, text: &str| {
        if n > 0 {
            out.push(format!("{n} {text}"));
        }
    };
    add(r.twice, "were there twice and are kept once.");
    add(r.live, "are Live Photos.");
    add(r.before, "were edited: the original is in Before editing.");
    add(r.albums, "albums.");
    add(r.as_listed, "match the checksum Apple listed.");
    add(r.left_hidden, "hidden ones weren't brought (--hidden).");
    add(
        r.left_deleted,
        "recently deleted ones weren't brought (--deleted).",
    );
    add(r.failed.len(), "didn't come:");
    for (name, why) in r.failed.iter().take(20) {
        out.push(format!("  {name}: {why}"));
    }
    if r.missing > 0 {
        out.push(format!(
            "{} are in the download's lists and weren't in its files: see “{}”.",
            r.missing,
            fusion_photos::bring::MISSING
        ));
    }
    if !v.parts_missing.is_empty() {
        out.push(format!(
            "Not all of the download's files are there: {}.",
            v.parts_missing.join(", ")
        ));
    }
    if v.some {
        out.push(
            "The Photos app let Fusion see only some of your photos. Choose Full Access in System Settings › Privacy \
             & Security › Photos."
                .into(),
        );
    }
    out.join("\n")
}
