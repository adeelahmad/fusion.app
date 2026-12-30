//! Notes from other apps (`/api/import…`, `fusion import …`, ADR-176): Trilium's, Notion's and Apple Notes' exports, any
//! folder of Markdown, and the Notes app on a Mac. `fusion_notes` reads and writes them; here are the uploads that go
//! on after a dropped connection, the job that can be stopped and carries on after a restart, and what the library is
//! told of each note once it's in: its columns, its tags, the collection of its notebook or database, and what it links
//! to.
//!
//! ```text
//! <home>/added/Notes/<app>/…     the notes, as Markdown, and the files that came with them
//! <home>/imports/notes.json      what's waiting, and how the last one went
//! <home>/imports/<app>.jsonl     every note that came: where it is and what it links to
//! <home>/imports/<app>-filed.json   what the library was told
//! <home>/imports/in/<id>/        what's sent from a browser, until it's brought in
//! ```

use std::collections::{HashMap, HashSet};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use fusion_flow::MetaChange;
use fusion_notes::bring::{DRAWN, Folder, Going, Line, List, Look, ROOM, Report};
use fusion_notes::files::Files;
use fusion_notes::{App, Trouble, apple, plain};
use fusion_pages::tree::Brought;
use fusion_reads::api::{Api, Reply, Request, fail};
use fusion_reads::db;
use fusion_reads::jobs::{Job, new_job};
use fusion_reads::py::{dict, int, s};
use fusion_resources::model::{self, Ref, Source, py_of_json};
use pycompat::Py;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::Digest as _;

use crate::added::{KINDS, safe_name};
use crate::dictionary::{answer, now};

pub const ROUTES: [&str; 6] = [
    "GET /api/import",
    "POST /api/import/look",
    "POST /api/import/start",
    "POST /api/import/stop",
    "POST /api/import/upload",
    "GET /api/import/note",
];

const USAGE: &str = "usage: fusion import PATH...
       fusion import --look PATH...
       fusion import --apple-notes

Brings notes from Trilium, Notion and Apple Notes, or any folder of Markdown, into Fusion: their folders, dates, tags,
columns, links and attached files. PATH is what the app exported: its zip files as they are, or a folder. Give all the
parts of one export together. It can be stopped, and carries on the next time. The same export again changes nothing.

  --look          say what's in it, and bring nothing
  --apple-notes   ask the Notes app on this Mac";

/// What a producer of facts calls itself. It never changes: the collections read what it wrote.
const PRODUCER: &str = "notes.import@1";
const APPS: [App; 4] = [App::Trilium, App::Notion, App::Apple, App::Markdown];
/// What's sent and never brought in is kept this long.
const KEPT: Duration = Duration::from_secs(7 * 86_400);
/// The program that stands for `osascript` in the tests of the whole app.
const ASK_WITH: &str = "FUSION_NOTES_APP";

// ---------------------------------------------------------------------------------------------- what's kept

/// One import: files, or the Notes app.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Ask {
    paths: Vec<PathBuf>,
    /// Ids of what was sent from a browser: deleted once it's in.
    uploads: Vec<String>,
    /// From the Notes app on this Mac.
    apple: bool,
    at: i64,
}

/// How the last one went.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Done {
    ask: Ask,
    names: Vec<String>,
    ended: i64,
    apps: Vec<App>,
    report: Option<Report>,
    error: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    /// The first is at work, unless it's stopped.
    waiting: Vec<Ask>,
    stopped: bool,
    last: Option<Done>,
}

static FILES: Mutex<()> = Mutex::new(());

struct Work {
    job: Arc<Job>,
    app: Option<App>,
    /// Asking the Notes app still.
    asking: bool,
    at: Going,
}

static WORK: LazyLock<Mutex<Option<Work>>> = LazyLock::new(Mutex::default);

fn held<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn place(home: &Path) -> PathBuf {
    home.join("imports")
}

fn read<T: Default + for<'a> Deserialize<'a>>(path: &Path) -> T {
    std::fs::read(path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn write(path: &Path, v: &impl Serialize) -> Result<(), String> {
    let part = path.with_extension("part");
    let text = serde_json::to_vec(v).map_err(|e| e.to_string())?;
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d).map_err(|e| format!("{} can't be made: {e}", d.display()))?;
    }
    std::fs::write(&part, text)
        .and_then(|()| std::fs::rename(&part, path))
        .map_err(|e| format!("{} couldn't be saved: {e}", path.display()))
}

fn kept(home: &Path) -> Saved {
    read(&place(home).join("notes.json"))
}

fn change<T>(home: &Path, f: impl FnOnce(&mut Saved) -> T) -> Result<T, String> {
    let _one = held(&FILES);
    let mut v = kept(home);
    let out = f(&mut v);
    write(&place(home).join("notes.json"), &v)?;
    Ok(out)
}

fn list_of(home: &Path, app: App) -> PathBuf {
    place(home).join(format!("{}.jsonl", app.as_str()))
}

fn folder_of(home: &Path, app: App) -> PathBuf {
    home.join(crate::added::FOLDER)
        .join("Notes")
        .join(app.name())
}

// ---------------------------------------------------------------------------------------------- what's sent

fn upload_id(name: &str, size: u64, changed: &str) -> String {
    sha2::Sha256::digest(format!("{name}\n{size}\n{changed}").as_bytes())
        .iter()
        .take(10)
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn free(p: &Path) -> Option<u64> {
    p.ancestors()
        .find(|d| d.exists())
        .and_then(fusion_reads::storage::disk_free)
}

/// A piece of a file, put where it belongs. The answer says how much is here, so a page that lost its connection, or
/// was closed, goes on from there when it's given the same file again.
fn upload(home: &Path, req: &Request) -> Result<Value, String> {
    let name = safe_name(req.q("name").unwrap_or_default());
    let number = |k: &str| req.q(k).and_then(|v| v.parse::<u64>().ok());
    let size = number("size").ok_or("Say how large the file is.")?;
    let at = number("at").unwrap_or(0);
    let id = upload_id(&name, size, req.q("changed").unwrap_or_default());
    let dir = place(home).join("in").join(&id);
    let whole = dir.join(&name);
    let told = |have: u64| json!({"id": id, "name": name, "have": have, "size": size});
    if std::fs::metadata(&whole).is_ok_and(|m| m.len() == size) {
        return Ok(told(size));
    }
    let say = |e: std::io::Error| match e.kind() {
        std::io::ErrorKind::StorageFull => {
            "The disk is full. Free some room, then carry on: it goes on from here.".to_string()
        }
        _ => format!("{name} can't be kept: {e}."),
    };
    // (two pages sending the same file: one piece at a time)
    static ONE: Mutex<()> = Mutex::new(());
    let _one = held(&ONE);
    std::fs::create_dir_all(&dir).map_err(say)?;
    let part = dir.join("coming.part");
    let have = std::fs::metadata(&part).map_or(0, |m| m.len());
    if have == 0
        && at == 0
        && let Some(f) = free(&dir).filter(|f| *f < size.saturating_add(ROOM))
    {
        return Err(format!(
            "There isn't room for {name}: it's {} MB, with 1 GB left free after, and the disk has {} MB.",
            size.div_ceil(1 << 20),
            f >> 20
        ));
    }
    if have == 0 && at == 0 {
        crate::added::room(size)?;
    }
    if at != have || (req.body.is_empty() && have < size) {
        return Ok(told(have));
    }
    let now = have + req.body.len() as u64;
    if now > size {
        return Err(format!("{name} is larger than it said. Choose it again."));
    }
    let mut f = std::fs::File::options()
        .create(true)
        .append(true)
        .open(&part)
        .map_err(say)?;
    if let Err(e) = f.write_all(&req.body) {
        // (half a piece is no use: it's sent again)
        let _ = f.set_len(have);
        return Err(say(e));
    }
    if now == size {
        f.sync_all().map_err(say)?;
        drop(f);
        std::fs::rename(&part, &whole).map_err(say)?;
    }
    Ok(told(now))
}

fn is_id(t: &str) -> bool {
    t.len() == 20 && t.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The whole file an id stands for.
pub(crate) fn uploaded(home: &Path, id: &str) -> Result<PathBuf, String> {
    if !is_id(id) {
        return Err("That isn't one of the files that were sent.".into());
    }
    std::fs::read_dir(place(home).join("in").join(id))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .find(|p| p.is_file() && p.file_name().is_some_and(|n| n != "coming.part"))
        .ok_or_else(|| {
            "A file hasn't come whole yet. Send it again: it goes on from where it stopped.".into()
        })
}

pub(crate) fn drop_uploads(home: &Path, ids: &[String]) {
    for id in ids.iter().filter(|i| is_id(i)) {
        let _ = std::fs::remove_dir_all(place(home).join("in").join(id));
    }
}

/// What was sent long ago and never brought in.
fn sweep(home: &Path) {
    let v = kept(home);
    let used: HashSet<&String> = v
        .waiting
        .iter()
        .chain(v.last.as_ref().map(|l| &l.ask))
        .flat_map(|a| &a.uploads)
        .collect();
    for e in std::fs::read_dir(place(home).join("in"))
        .into_iter()
        .flatten()
        .flatten()
    {
        let name = e.file_name().to_string_lossy().into_owned();
        let old = std::fs::read_dir(e.path())
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|f| f.metadata().ok()?.modified().ok())
            .max()
            .is_none_or(|t| SystemTime::now().duration_since(t).is_ok_and(|d| d > KEPT));
        if old && !used.contains(&name) {
            drop_uploads(home, &[name]);
        }
    }
}

// ---------------------------------------------------------------------------------------------- the work

fn notes_app() -> apple::Notes {
    match std::env::var_os(ASK_WITH) {
        Some(p) if !p.is_empty() => apple::Notes { program: p.into() },
        _ => apple::Notes::default(),
    }
}

fn mac() -> bool {
    (cfg!(target_os = "macos") || std::env::var_os(ASK_WITH).is_some()) && notes_app().is_here()
}

/// A path as a person types or drags it.
pub(crate) fn typed(text: &str) -> PathBuf {
    let t = text.trim().trim_matches(['"', '\'']);
    match t.strip_prefix('~') {
        Some(rest) => std::env::home_dir()
            .unwrap_or_default()
            .join(rest.trim_start_matches(['/', '\\'])),
        None => PathBuf::from(t),
    }
}

/// Exports that belong together: Notion's and Apple's parts are one, others are each their own.
fn sets(given: &[PathBuf], work: &Path) -> Result<Vec<(App, Files)>, Trouble> {
    let f = Files::open(given, work)?;
    let app = fusion_notes::sniff(&f)?;
    let whole = |p: &PathBuf| p.is_dir() || fusion_notes::files::is_zip(p);
    if given.len() < 2 || matches!(app, App::Notion | App::Apple) || !given.iter().all(whole) {
        return Ok(vec![(app, f)]);
    }
    drop(f);
    given
        .iter()
        .map(|p| {
            let f = Files::open(std::slice::from_ref(p), work)?;
            Ok((fusion_notes::sniff(&f)?, f))
        })
        .collect()
}

fn open_folder(home: &Path, app: App) -> Result<Folder, Trouble> {
    Folder::open(&folder_of(home, app), &list_of(home, app)).map_err(|e| {
        Trouble::End(format!(
            "The list of notes that came before can't be read: {e}."
        ))
    })
}

/// Only one at a time, from the app and the command line alike.
fn alone(home: &Path) -> Result<std::fs::File, Trouble> {
    let dir = place(home);
    let say = |e: std::io::Error| Trouble::End(format!("{} can't be used: {e}.", dir.display()));
    std::fs::create_dir_all(&dir).map_err(say)?;
    let f = std::fs::File::create(dir.join("lock")).map_err(say)?;
    match f.try_lock() {
        Ok(()) => Ok(f),
        Err(std::fs::TryLockError::WouldBlock) => Err(Trouble::End(
            "Fusion is bringing notes in already. Wait for it, or stop it.".into(),
        )),
        // (a disk without locks)
        Err(std::fs::TryLockError::Error(_)) => Ok(f),
    }
}

/// How far it is: which app, whether the Notes app is still being asked, and the notes.
type Tell<'a> = &'a mut dyn FnMut(Option<App>, bool, &Going) -> bool;

fn bring(home: &Path, ask: &Ask, apps: &mut Vec<App>, tell: Tell) -> Result<Report, Trouble> {
    let _alone = alone(home)?;
    let work = place(home).join("work");
    // (parts unpacked by a run that was cut off)
    let _ = std::fs::remove_dir_all(&work);
    let mut given = ask.paths.clone();
    for id in &ask.uploads {
        given.push(uploaded(home, id).map_err(Trouble::End)?);
    }
    let dump = place(home).join("apple-notes");
    if ask.apple {
        apple::take(&notes_app(), &dump, &mut |done, of| {
            tell(
                Some(App::Apple),
                true,
                &Going {
                    done,
                    of,
                    ..Going::default()
                },
            )
        })?;
        given = vec![dump.clone()];
    }
    if given.is_empty() {
        return Err(Trouble::End("Say where the notes are.".into()));
    }
    if !tell(None, false, &Going::default()) {
        return Err(Trouble::Stopped);
    }
    let mut all = Report::default();
    for (app, mut files) in sets(&given, &work)? {
        if !apps.contains(&app) {
            apps.push(app);
        }
        let mut to = open_folder(home, app)?;
        let known = to.list.lines.keys().cloned().collect();
        let (reader, plan) = fusion_notes::plan(&mut files, app, known)?;
        let size = plan.items.iter().filter_map(|i| i.at);
        crate::added::room(size.map(|a| files.all[a].size).sum()).map_err(Trouble::End)?;
        let r = to.bring(&mut files, &*reader, &plan, &free, &mut |g| {
            tell(Some(app), false, g)
        })?;
        all.add(r);
    }
    let _ = std::fs::remove_dir_all(&work);
    if ask.apple {
        let _ = std::fs::remove_dir_all(&dump);
    }
    Ok(all)
}

/// What's in an export, before anything is brought.
fn look(home: &Path, given: &[PathBuf]) -> Result<Vec<(App, Look)>, String> {
    let work = place(home).join(format!("look-{}", std::process::id()));
    let got = sets(given, &work).and_then(|all| {
        all.into_iter()
            .map(|(app, mut files)| {
                let to = open_folder(home, app)?;
                let known = to.list.lines.keys().cloned().collect();
                let (_, plan) = fusion_notes::plan(&mut files, app, known)?;
                Ok((app, to.look(&files, &plan)))
            })
            .collect::<Result<Vec<_>, Trouble>>()
    });
    let _ = std::fs::remove_dir_all(&work);
    got.map_err(|e| e.to_string())
}

fn names(home: &Path, a: &Ask) -> Vec<String> {
    if a.apple {
        return vec!["The Notes app".into()];
    }
    a.paths
        .iter()
        .cloned()
        .chain(a.uploads.iter().filter_map(|u| uploaded(home, u).ok()))
        .filter_map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
        .collect()
}

/// The first of what's waiting, in the Jobs list; the next one when it's done.
fn go(api: &Arc<Api>, home: &Path) -> Result<(), String> {
    let mut at = held(&WORK);
    if at.is_some() {
        return Ok(());
    }
    let v = kept(home);
    let Some(ask) = v.waiting.first().filter(|_| !v.stopped).cloned() else {
        return Ok(());
    };
    let (a, h) = (api.clone(), home.to_path_buf());
    let job = new_job(
        api,
        "import",
        "Bringing your notes in",
        Arc::new(move |job: &Arc<Job>| {
            let got = one(&a, &h, &ask, job);
            *held(&WORK) = None;
            if let Err(e) = go(&a, &h) {
                eprintln!("fusion: bringing notes in: {e}");
            }
            got.map(|()| Py::None)
                .map_err(|e| fusion_config::PyError::new("RuntimeError", e))
        }),
    );
    *at = Some(Work {
        job,
        app: None,
        asking: false,
        at: Going::default(),
    });
    Ok(())
}

fn one(api: &Arc<Api>, home: &Path, ask: &Ask, job: &Arc<Job>) -> Result<(), String> {
    let folder = home.join(crate::added::FOLDER);
    let _ = std::fs::create_dir_all(&folder);
    let take_in = || crate::added::take_in(api, &folder, &json!({"kinds": KINDS}));
    if let Err(e) = take_in() {
        eprintln!("fusion: the folder of notes isn't watched: {e}");
    }
    let named = names(home, ask);
    let mut last: Option<Instant> = None;
    let mut apps = Vec::new();
    let got = bring(home, ask, &mut apps, &mut |app, asking, g| {
        // (the Jobs list keeps every one it's told)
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
            (w.app, w.asking) = (app, asking);
            w.at = g.clone();
        }
        job.go_on()
    });
    let error = match &got {
        Ok(_) => String::new(),
        Err(e) => e.to_string(),
    };
    let stopped = got == Err(Trouble::Stopped);
    if got.is_ok() {
        drop_uploads(home, &ask.uploads);
    }
    change(home, |v| {
        if stopped {
            // (it stays first: Carry on goes on with it)
            v.stopped = !v.waiting.is_empty();
            return;
        }
        if v.waiting.first() == Some(ask) {
            v.waiting.remove(0);
        }
        v.last = Some(Done {
            ask: ask.clone(),
            names: named,
            ended: now(),
            apps,
            report: got.as_ref().ok().cloned(),
            error: error.clone(),
        });
    })?;
    let _ = take_in();
    if error.is_empty() { Ok(()) } else { Err(error) }
}

/// `by_hand`: asked for by the person, which also carries on with what they stopped.
fn add(api: &Arc<Api>, home: &Path, ask: Ask, by_hand: bool) -> Result<(), String> {
    change(home, |v| {
        let same =
            |a: &Ask| (a.apple, &a.paths, &a.uploads) == (ask.apple, &ask.paths, &ask.uploads);
        if !v.waiting.iter().any(same) {
            v.waiting.push(ask);
        }
        v.stopped &= !by_hand;
    })?;
    go(api, home)
}

/// An export that came some other way (dropped on a page, sent from a phone, in a watched folder), when its zip is
/// opened: brought in as notes, or as chats (ADR-220), in the background.
pub(crate) fn taker() -> fusion_documents::archives::TakeNotes {
    Arc::new(|path: &Path| {
        if let Some(name) = crate::chats_in::take(path) {
            return Some(name);
        }
        let app = plain::quick(path)?;
        let api = crate::added::api();
        let home = fusion_reads::api::home(&api);
        // (an attached zip among the notes themselves is a file like any other)
        if path.starts_with(home.join(crate::added::FOLDER).join("Notes")) {
            return None;
        }
        let ask = Ask {
            paths: vec![path.to_path_buf()],
            at: now(),
            ..Ask::default()
        };
        match add(&api, &home, ask, false) {
            Ok(()) => Some(app.name().to_string()),
            Err(e) => {
                eprintln!("fusion: {} isn't brought in as notes: {e}", path.display());
                None
            }
        }
    })
}

/// Goes on with what Fusion was stopped in the middle of, and tells the library of the notes as they come into it.
pub fn start(api: &Arc<Api>) {
    let api = api.clone();
    let started = std::thread::Builder::new()
        .name("notes".into())
        .spawn(move || {
            std::thread::sleep(Duration::from_secs(8));
            let home = fusion_reads::api::home(&api);
            sweep(&home);
            if let Err(e) = go(&api, &home) {
                eprintln!("fusion: bringing notes in: {e}");
            }
            let mut filers = APPS.map(Filer::new);
            loop {
                for f in &mut filers {
                    if let Err(e) = f.file(&api, &home) {
                        eprintln!("fusion: notes from {}: {e}", f.app.name());
                    }
                }
                std::thread::sleep(Duration::from_secs(10));
            }
        });
    if let Err(e) = started {
        eprintln!("fusion: notes: {e}");
    }
}

// ---------------------------------------------------------------------------------------------- what the library's told

/// What it was told of one note. A tag or a collection is given once: taken off by the person, it stays off.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Told {
    /// What its facts were made of.
    of: String,
    tags: Vec<String>,
    groups: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Filed {
    notes: HashMap<String, Told>,
    /// A notebook's or database's key: its collection.
    collections: HashMap<String, i64>,
    /// The notes and folders given their place among the person's notes (ADR-198). Once: moved or deleted by the
    /// person, they stay so.
    placed: HashSet<String>,
}

struct Filer {
    app: App,
    read: Option<(u64, Option<SystemTime>)>,
    left: Vec<Line>,
    /// Notes and folders still without a place among the person's notes.
    unplaced: Vec<Line>,
}

fn facts_of(app: App, l: &Line) -> Value {
    let mut note = json!({
        "from": app.as_str(),
        "id": l.key.split_once(':').map_or(l.key.as_str(), |(_, id)| id),
        "folder": l.folder,
        "position": l.position,
    });
    if !l.about.types.is_empty() {
        note["types"] = l.about.types.clone().into();
    }
    let mut f = json!({"note": note});
    if !l.file {
        f["title"] = l.title.clone().into();
        if let Some(c) = l.about.created {
            f["dated"] = (c as f64).into();
            f["created"] = fusion_notes::when::iso(c).into();
        }
        if let Some(c) = l.about.changed {
            f["modified"] = fusion_notes::when::iso(c).into();
        }
        if !l.about.fields.is_empty() {
            f["fields"] = l.about.fields.clone().into();
        }
    }
    f
}

impl Filer {
    fn new(app: App) -> Filer {
        Filer {
            app,
            read: None,
            left: Vec::new(),
            unplaced: Vec::new(),
        }
    }

    fn file(&mut self, api: &Arc<Api>, home: &Path) -> Result<(), String> {
        let list = list_of(home, self.app);
        let Ok(m) = std::fs::metadata(&list) else {
            return Ok(());
        };
        let now = Some((m.len(), m.modified().ok()));
        let done = place(home).join(format!("{}-filed.json", self.app.as_str()));
        let app = self.app;
        let told = |l: &Line| Told {
            of: sha2::Sha256::digest(facts_of(app, l).to_string().as_bytes())
                .iter()
                .take(8)
                .map(|b| format!("{b:02x}"))
                .collect(),
            tags: l.about.tags.clone(),
            groups: l.groups.iter().map(|g| g.key.clone()).collect(),
        };
        if self.read != now {
            let filed: Filed = read(&done);
            let l = List::open(&list).map_err(|e| e.to_string())?;
            self.unplaced = l
                .lines
                .values()
                .filter(|l| !l.file && l.from != DRAWN && !filed.placed.contains(&l.key))
                .filter(|l| l.path.ends_with('/') || !l.sha.is_empty())
                .cloned()
                .collect();
            self.left = l
                .lines
                .into_values()
                .filter(|l| !l.sha.is_empty())
                .filter(|l| {
                    let t = told(l);
                    filed.notes.get(&l.key).is_none_or(|f| {
                        f.of != t.of
                            || t.tags.iter().any(|x| !f.tags.contains(x))
                            || t.groups.iter().any(|x| !f.groups.contains(x))
                    })
                })
                .collect();
            // (collections fill in the notes' own order)
            self.left.sort_by_key(|l| l.position);
            self.read = now;
        }
        if !self.unplaced.is_empty() {
            self.place(api, home, &done)?;
        }
        if self.left.is_empty() {
            return Ok(());
        }
        let st = api.store().map_err(|e| e.message)?;
        let root = folder_of(home, self.app);
        let root = fusion_config::homeplace::real(&root).unwrap_or(root);
        let mut filed: Filed = read(&done);
        let mut into: HashMap<i64, Vec<Ref>> = HashMap::new();
        let mut still = Vec::new();
        let mut new = 0;
        for l in std::mem::take(&mut self.left) {
            // (what's in so far is written down now and then)
            let r = if new < 2000 {
                found(&st, &root, &l.path)?
            } else {
                None
            };
            let Some(r) = r else {
                still.push(l);
                continue;
            };
            new += 1;
            let had = filed.notes.get(&l.key).cloned().unwrap_or_default();
            let t = told(&l);
            if let Err(e) = tell(&st, self.app, &l, r, &had) {
                eprintln!("fusion: {}: {e}", l.path);
            }
            for g in l.groups.iter().filter(|g| !had.groups.contains(&g.key)) {
                let cid = match filed.collections.get(&g.key) {
                    Some(c) => *c,
                    None => {
                        let c = collection(&st, self.app, &g.name, g.table).unwrap_or_else(|e| {
                            eprintln!("fusion: {:?} isn't a collection: {e}", g.name);
                            0
                        });
                        filed.collections.insert(g.key.clone(), c);
                        c
                    }
                };
                if cid > 0 {
                    into.entry(cid).or_default().push(r);
                }
            }
            let keep = |mut a: Vec<String>, b: Vec<String>| {
                b.into_iter().for_each(|x| {
                    if !a.contains(&x) {
                        a.push(x);
                    }
                });
                a
            };
            filed.notes.insert(
                l.key.clone(),
                Told {
                    of: t.of,
                    tags: keep(had.tags, t.tags),
                    groups: keep(had.groups, t.groups),
                },
            );
        }
        self.left = still;
        if new == 0 {
            return Ok(());
        }
        for (cid, refs) in into {
            // (a collection the person deleted stays deleted)
            if let Err(e) = fusion_resources::read::collect(&st, cid, "add", &refs)
                && e.kind != "LookupError"
            {
                eprintln!("fusion: a collection of notes: {}", e.message);
            }
        }
        write(&done, &filed)
    }
}

impl Filer {
    /// Notes that are in the library now, and folders, put in the tree of the person's notes as they were in the app.
    fn place(&mut self, api: &Arc<Api>, home: &Path, done: &Path) -> Result<(), String> {
        let st = api.store().map_err(|e| e.message)?;
        let root = folder_of(home, self.app);
        let root = fusion_config::homeplace::real(&root).unwrap_or(root);
        let mut now = Vec::new();
        let mut still = Vec::new();
        for l in std::mem::take(&mut self.unplaced) {
            let folder = l.path.ends_with('/');
            let resource = if folder || now.len() >= 2000 {
                None
            } else {
                match found(&st, &root, &l.path)? {
                    Some(Ref::Resource(r)) => Some(r),
                    _ => None,
                }
            };
            if !folder && resource.is_none() {
                still.push(l);
                continue;
            }
            now.push(Brought {
                key: l.key,
                parent: l.parent,
                resource,
                title: l.title,
                position: l.position as f64,
            });
        }
        self.unplaced = still;
        if now.is_empty() || (self.unplaced.is_empty() && now.iter().all(|b| b.resource.is_none()))
        {
            return Ok(());
        }
        fusion_pages::tree::bring(&st, self.app.as_str(), self.app.name(), &now)
            .map_err(|e| e.message)?;
        let mut filed: Filed = read(done);
        filed.placed.extend(now.into_iter().map(|b| b.key));
        write(done, &filed)?;
        api.publish(&py_of_json(&json!({"type": "my-notes"})));
        Ok(())
    }
}

fn found(st: &Arc<fusion_catalogue::Store>, root: &Path, rel: &str) -> Result<Option<Ref>, String> {
    let path = rel
        .split('/')
        .fold(root.to_path_buf(), |p, part| p.join(part))
        .to_string_lossy()
        .into_owned();
    let row = db::one(
        st,
        "SELECT (SELECT id FROM media WHERE path = ?) AS m, (SELECT id FROM resources WHERE path = ?) AS r",
        &[s(path.clone()), s(path)],
    )
    .map_err(|e| e.message)?;
    let id = |k: &str| row.as_ref().and_then(|r| db::i(db::at(r, k)));
    Ok(id("m").map(Ref::Media).or(id("r").map(Ref::Resource)))
}

fn tell(
    st: &Arc<fusion_catalogue::Store>,
    app: App,
    l: &Line,
    r: Ref,
    had: &Told,
) -> Result<(), String> {
    // (a recording among the attachments is only put in its collection)
    let Ref::Resource(id) = r else {
        return Ok(());
    };
    model::write_facts(
        st,
        id,
        Source::Sidecar,
        PRODUCER,
        &py_of_json(&facts_of(app, l)),
        None,
    )
    .map_err(|e| e.message)?;
    let tag: Vec<String> = l
        .about
        .tags
        .iter()
        .filter(|t| !had.tags.contains(t))
        .cloned()
        .collect();
    if !tag.is_empty() {
        let c = MetaChange {
            tag,
            ..MetaChange::default()
        };
        fusion_resources::metadata::change(st, id, &c, "user").map_err(|e| e.message)?;
    }
    Ok(())
}

/// A collection of its own for a notebook or a database: `Trips`, or `Trips (Notion)` when the person has one called
/// that.
fn collection(
    st: &Arc<fusion_catalogue::Store>,
    app: App,
    name: &str,
    table: bool,
) -> Result<i64, String> {
    let name: String = name.split_whitespace().collect::<Vec<_>>().join(" ");
    let name: String = name.chars().take(60).collect();
    let name = match name.trim() {
        "" => "Notes",
        n => n,
    };
    let about = if table {
        format!("A database from {}", app.name())
    } else {
        format!("Notes from {}", app.name())
    };
    for n in 0..200 {
        let name = match n {
            0 => name.to_string(),
            1 => format!("{name} ({})", app.name()),
            n => format!("{name} ({} {n})", app.name()),
        };
        let here = db::one(
            st,
            "SELECT id FROM collections WHERE name = ? COLLATE NOCASE",
            &[s(name.clone())],
        )
        .map_err(|e| e.message)?;
        if here.is_none() {
            return fusion_reads::collect::create(st, &s(name), &about, &Py::None, None, &[])
                .map_err(|e| e.message);
        }
    }
    Err("there are too many of that name".into())
}

// ---------------------------------------------------------------------------------------------- a note among the others

/// The list turned round: who's under whom, and who links to whom.
struct Index {
    list: List,
    paths: HashMap<String, String>,
    under: HashMap<String, Vec<String>>,
    back: HashMap<String, Vec<String>>,
}

type Known = HashMap<App, ((u64, Option<SystemTime>), Arc<Index>)>;
static INDEX: LazyLock<Mutex<Known>> = LazyLock::new(Mutex::default);

fn index(home: &Path, app: App) -> Result<Option<Arc<Index>>, String> {
    let path = list_of(home, app);
    let Ok(m) = std::fs::metadata(&path) else {
        return Ok(None);
    };
    let is = (m.len(), m.modified().ok());
    if let Some((was, i)) = held(&INDEX).get(&app)
        && *was == is
    {
        return Ok(Some(i.clone()));
    }
    let list = List::open(&path).map_err(|e| e.to_string())?;
    let mut i = Index {
        paths: HashMap::new(),
        under: HashMap::new(),
        back: HashMap::new(),
        list,
    };
    let mut all: Vec<&Line> = i.list.lines.values().filter(|l| l.from != DRAWN).collect();
    all.sort_by(|a, b| (a.position, &a.path).cmp(&(b.position, &b.path)));
    for l in all {
        i.paths.insert(l.path.clone(), l.key.clone());
        if let Some(p) = &l.parent {
            i.under.entry(p.clone()).or_default().push(l.key.clone());
        }
        for to in &l.links {
            i.back.entry(to.clone()).or_default().push(l.key.clone());
        }
    }
    let i = Arc::new(i);
    held(&INDEX).insert(app, (is, i.clone()));
    Ok(Some(i))
}

/// The most of each kind that are shown.
const MANY: usize = 200;

/// Where a note is among the others: what it's part of, what's in it, what it links to and what links to it.
fn note(api: &Arc<Api>, home: &Path, resource: &str) -> Result<Value, String> {
    let nothing = Ok(json!({"note": null}));
    let r = Ref::parse(resource).map_err(|e| e.message)?;
    let st = api.store().map_err(|e| e.message)?;
    let (sql, id) = match r {
        Ref::Media(id) => ("SELECT path FROM media WHERE id = ?", id),
        Ref::Resource(id) => ("SELECT path FROM resources WHERE id = ?", id),
    };
    let row = db::one(&st, sql, &[int(id)]).map_err(|e| e.message)?;
    let Some(path) = row.map(|r| db::at(&r, "path").to_str()) else {
        return nothing;
    };
    for app in APPS {
        let root = folder_of(home, app);
        let root = fusion_config::homeplace::real(&root).unwrap_or(root);
        let Ok(rel) = Path::new(&path).strip_prefix(&root) else {
            continue;
        };
        let Some(i) = index(home, app)? else {
            continue;
        };
        let rel: Vec<_> = rel
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect();
        let Some(l) = i
            .paths
            .get(&rel.join("/"))
            .and_then(|k| i.list.lines.get(k))
        else {
            return nothing;
        };
        let shown = |keys: &[String], file: bool| -> Result<Vec<Value>, String> {
            keys.iter()
                .filter_map(|k| i.list.lines.get(k))
                .filter(|x| x.file == file && x.key != l.key)
                .take(MANY)
                .map(|x| {
                    let r = if x.path.ends_with('/') {
                        None
                    } else {
                        found(&st, &root, &x.path)?
                    };
                    Ok(json!({"title": x.title, "ref": r.map(|r| r.to_string())}))
                })
                .collect()
        };
        let mut above = Vec::new();
        let mut at = l.parent.clone();
        while let Some(p) = at.and_then(|k| i.list.lines.get(&k)) {
            if above.contains(&p.key) || above.len() > 64 {
                break;
            }
            above.push(p.key.clone());
            at = p.parent.clone();
        }
        above.reverse();
        let of = |m: &HashMap<String, Vec<String>>| m.get(&l.key).cloned().unwrap_or_default();
        let (under, back) = (of(&i.under), of(&i.back));
        // (its own files have a place of their own)
        let links: Vec<String> = l
            .links
            .iter()
            .filter(|k| !under.contains(k))
            .cloned()
            .collect();
        return Ok(json!({"note": {
            "app": app.as_str(), "name": app.name(), "title": l.title,
            "above": shown(&above, false)?, "inside": shown(&under, false)?, "files": shown(&under, true)?,
            "links": shown(&links, false)?, "back": shown(&back, false)?,
            "loose": l.loose.len(),
        }}));
    }
    nothing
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

fn answered(api: &Arc<Api>, home: &Path, route: &str, req: &Request) -> Result<Reply, String> {
    match route {
        "POST /api/import/upload" => {
            fusion_reads::rest::asked();
            return Ok(answer(&upload(home, req)?));
        }
        "GET /api/import/note" => {
            return Ok(answer(&note(
                api,
                home,
                req.q("resource").unwrap_or_default(),
            )?));
        }
        _ => {}
    }
    let body: Value = if req.body.is_empty() {
        json!({})
    } else {
        serde_json::from_slice(&req.body).map_err(|_| "Send a JSON object.".to_string())?
    };
    let texts = |k: &str| -> Vec<String> {
        body[k]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter(|t| !t.trim().is_empty())
            .map(str::to_string)
            .collect()
    };
    let asked = || -> Result<Ask, String> {
        let paths: Vec<PathBuf> = texts("paths").iter().map(|p| typed(p)).collect();
        for p in &paths {
            if !p.is_absolute() || !p.exists() {
                return Err(format!("{} isn't there. Give the whole path.", p.display()));
            }
            if home.starts_with(p) || p.starts_with(home.join(crate::added::FOLDER).join("Notes")) {
                return Err(
                    "Choose the export itself: that folder has Fusion's own files in it.".into(),
                );
            }
        }
        let uploads = texts("uploads");
        for u in &uploads {
            uploaded(home, u)?;
        }
        Ok(Ask {
            paths,
            uploads,
            apple: body["apple"].as_bool().unwrap_or(false),
            at: now(),
        })
    };
    match route {
        "POST /api/import/look" => {
            let a = asked()?;
            let mut given = a.paths;
            for u in &a.uploads {
                given.push(uploaded(home, u)?);
            }
            if given.is_empty() {
                return Err("Say where the notes are.".into());
            }
            let all = look(home, &given)?;
            let seen: Vec<Value> = all
                .into_iter()
                .map(|(app, l)| {
                    let mut v = serde_json::to_value(&l).unwrap_or_default();
                    v["app"] = app.as_str().into();
                    v["name"] = app.name().into();
                    v
                })
                .collect();
            return Ok(answer(&json!({"exports": seen, "free": free(home)})));
        }
        "POST /api/import/start" => {
            let a = asked()?;
            if a.apple && !mac() {
                return Err(
                    "The Notes app is only on a Mac. On this computer, use Apple's copy of your notes from \
                     privacy.apple.com."
                        .into(),
                );
            }
            if a.apple || !a.paths.is_empty() || !a.uploads.is_empty() {
                add(api, home, a, true)?;
            } else {
                // carry on with what was stopped, or try the last one again
                let again = change(home, |v| {
                    v.stopped = false;
                    v.waiting
                        .is_empty()
                        .then(|| v.last.as_ref().map(|l| l.ask.clone()))
                        .flatten()
                })?;
                match again {
                    Some(a) => add(api, home, a, true)?,
                    None if kept(home).waiting.is_empty() => {
                        return Err("Say where the notes are.".into());
                    }
                    None => go(api, home)?,
                }
            }
        }
        "POST /api/import/stop" => {
            let forget = body["forget"].as_bool().unwrap_or(false);
            let gone = change(home, |v| {
                v.stopped = !v.waiting.is_empty();
                if forget {
                    v.stopped = false;
                    v.last = None;
                    std::mem::take(&mut v.waiting)
                } else {
                    Vec::new()
                }
            })?;
            let job = held(&WORK).as_ref().map(|w| w.job.clone());
            if let Some(j) = job {
                j.cancel(api);
            }
            for a in gone {
                drop_uploads(home, &a.uploads);
            }
        }
        _ => {}
    }
    Ok(answer(&shown(home)))
}

fn shown(home: &Path) -> Value {
    let v = kept(home);
    let work = held(&WORK).as_ref().map(|w| {
        json!({"job": w.job.id, "app": w.app.map(App::name), "asking": w.asking, "since": w.job.created,
               "done": w.at.done, "of": w.at.of, "name": w.at.name, "bytes": w.at.bytes})
    });
    let waiting: Vec<Vec<String>> = v.waiting.iter().map(|a| names(home, a)).collect();
    let last = v.last.map(|mut l| {
        // (a page doesn't show thousands)
        let (mut failed, mut left) = (0, 0);
        if let Some(r) = &mut l.report {
            (failed, left) = (r.failed.len(), r.left.len());
            r.failed.truncate(50);
            r.left.truncate(50);
        }
        let folders: Vec<PathBuf> = l.apps.iter().map(|a| folder_of(home, *a)).collect();
        json!({"names": l.names, "ended": l.ended, "error": l.error, "report": l.report, "failed": failed, "left": left,
               "apps": l.apps.iter().map(|a| a.name()).collect::<Vec<_>>(), "folders": folders,
               "sent": !l.ask.uploads.is_empty()})
    });
    json!({"mac": mac(), "work": work, "waiting": waiting, "stopped": v.stopped, "last": last})
}

// ---------------------------------------------------------------------------------------------- the command

/// `fusion import …`
pub fn command(words: &[String]) -> ExitCode {
    let home = &fusion_reads::api::home(&crate::added::api());
    let (mut ask, mut only_look) = (Ask::default(), false);
    for w in words {
        match w.as_str() {
            "-h" | "--help" | "help" => {
                println!("{USAGE}");
                return ExitCode::SUCCESS;
            }
            "--look" => only_look = true,
            "--apple-notes" => ask.apple = true,
            w if w.starts_with('-') => return usage(),
            w => ask.paths.push(typed(w)),
        }
    }
    if ask.apple != ask.paths.is_empty() || (only_look && ask.apple) {
        return usage();
    }
    if let Ok(here) = std::env::current_dir() {
        ask.paths = ask.paths.iter().map(|p| here.join(p)).collect();
    }
    let done = if only_look {
        look(home, &ask.paths).map(|all| {
            for (app, l) in all {
                println!(
                    "{}: {} notes, {} files, {} databases, {} MB. {} of the notes are here already.",
                    app.name(),
                    l.notes,
                    l.files,
                    l.tables,
                    l.bytes.div_ceil(1 << 20),
                    l.here
                );
                for (name, why) in l.left.iter().take(20) {
                    println!("  not {name}: {why}");
                }
            }
            true
        })
    } else if ask.apple && !mac() {
        Err(
            "the Notes app is only on a Mac: use Apple's copy of your notes from privacy.apple.com"
                .into(),
        )
    } else {
        let mut last = Instant::now();
        let mut apps = Vec::new();
        bring(home, &ask, &mut apps, &mut |_, asking, g| {
            if last.elapsed() > Duration::from_secs(2) {
                last = Instant::now();
                let what = if asking { "Asking the Notes app: " } else { "" };
                eprintln!("{what}{} of {}  {}", g.done, g.of, g.name);
            }
            true
        })
        .map(|r| {
            println!("{}", said(&r));
            for a in apps {
                println!("They're in {}.", folder_of(home, a).display());
            }
            r.failed.is_empty()
        })
        .map_err(|e| e.to_string())
    };
    match done {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("fusion import: {e}");
            ExitCode::FAILURE
        }
    }
}

fn usage() -> ExitCode {
    eprintln!("{USAGE}");
    ExitCode::from(2)
}

fn said(r: &Report) -> String {
    let mut out = vec![format!(
        "{} notes and {} files: {} new, {} changed, {} the same as before.",
        r.notes, r.files, r.new, r.changed, r.same
    )];
    let mut add = |n: usize, text: &str| {
        if n > 0 {
            out.push(format!("{n} {text}"));
        }
    };
    add(r.kept, "you've changed here since: yours stay as they are.");
    add(r.loose, "links go to notes that aren't in the export.");
    add(r.failed.len(), "didn't come:");
    for (name, why) in r.failed.iter().take(20) {
        out.push(format!("  {name}: {why}"));
    }
    for (name, why) in r.left.iter().take(20) {
        out.push(format!("Not brought: {name}. {why}"));
    }
    out.join("\n")
}
