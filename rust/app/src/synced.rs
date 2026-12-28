//! Sync through iCloud Drive, or any folder kept the same on several devices (`/api/sync…`, ADR-143): your dictionary,
//! what you copied, and the search index, each with a switch of its own and all off at first. fusion-sync writes and
//! reads the folder; here is what goes into it from this Fusion, and where what comes out goes.
//!
//! The other devices' files are kept apart from yours (`<home>/sync/theirs.db`) and searched beside them: nothing that
//! comes in touches the catalogue.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use fusion_clips::{App, Clips, Kind, Shared};
use fusion_config::vault;
use fusion_reads::api::{Api, Reply, Request, fail};
use fusion_reads::rag::{self, Embedder};
use fusion_reads::{db, rag_texts};
use fusion_sync::kept::{Hit, Kept};
use fusion_sync::wire::{self, Device, File, Gone, Meaning, Passage, Place};
use fusion_sync::{Keys, Mine, Other, Outgoing, State};
use pycompat::{Dict, Py};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::clips::Held;
use crate::dictionary::{answer, limit, now};

pub const ROUTES: [&str; 9] = [
    "GET /api/sync",
    "PUT /api/sync",
    "DELETE /api/sync",
    "POST /api/sync/now",
    "GET /api/sync/passphrase",
    "PUT /api/sync/passphrase",
    "DELETE /api/sync/devices/{id}",
    "GET /api/sync/search",
    "GET /api/sync/files/{id}",
];

/// The settings, in Fusion's home. Not in backups: a copy on another computer would write as this one.
const FILE: &str = "sync.json";
const SECRET: &str = "sync-secret.json";
/// How often copied things and the dictionary go, and the files' words.
const SOON: Duration = Duration::from_secs(60);
const LATER: Duration = Duration::from_secs(3600);
const DAY: i64 = 86_400_000;
/// How long a delete is told to the others.
const TOLD: i64 = 365 * DAY;
/// Files a part holds.
const BLOCK: i64 = 64;
/// About how long a passage is (characters).
const PASSAGE: usize = 500;
/// A passage less close to the words than this has nothing to do with them, and how close to the best one the rest are.
const FAR: f32 = 0.2;
const NEAR_ENOUGH: f32 = 0.85;

/// The kinds of files, as search calls them.
const KINDS: [&str; 6] = ["recording", "video", "picture", "document", "page", "email"];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Settings {
    on: bool,
    /// This device in the folder; made when sync is first turned on.
    id: String,
    /// The number its list had when this Fusion last wrote it, and when that was.
    n: u64,
    at: i64,
    /// When it set out to write the next one: it may have stopped before it could say it did.
    next: i64,
    name: String,
    /// Another folder than iCloud Drive's; empty: that one.
    folder: String,
    dictionary: bool,
    clips: bool,
    clip_pictures: bool,
    /// Clips of the last so many days; 0: all.
    clip_days: u32,
    files: bool,
    meaning: bool,
    kinds: Vec<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            on: false,
            id: String::new(),
            n: 0,
            at: 0,
            next: 0,
            name: String::new(),
            folder: String::new(),
            dictionary: false,
            clips: false,
            clip_pictures: false,
            clip_days: 30,
            files: false,
            meaning: false,
            // (your email is on your other devices already)
            kinds: KINDS[..5].iter().map(|k| (*k).to_string()).collect(),
        }
    }
}

impl Settings {
    /// A file that can't be read turns sync off rather than guess.
    fn load(home: &Path) -> Settings {
        std::fs::read(home.join(FILE))
            .ok()
            .and_then(|b| serde_json::from_slice::<Settings>(&b).ok())
            .unwrap_or_default()
    }

    fn save(&self, home: &Path) -> Result<(), String> {
        let no = |e: &dyn std::fmt::Display| format!("The sync settings weren't saved: {e}");
        let text = serde_json::to_vec_pretty(self).map_err(|e| no(&e))?;
        let part = home.join(format!("{FILE}.part"));
        std::fs::write(&part, text).map_err(|e| no(&e))?;
        std::fs::rename(part, home.join(FILE)).map_err(|e| no(&e))
    }

    fn name(&self) -> String {
        if self.name.trim().is_empty() {
            let host = fusion_nodes::nodes::hostname();
            host.strip_suffix(".local").unwrap_or(&host).to_string()
        } else {
            self.name.trim().to_string()
        }
    }

    /// The folder, and iCloud Drive's or yours above it.
    fn root(&self) -> Result<PathBuf, String> {
        if self.folder.trim().is_empty() {
            let drive = icloud()
                .ok_or("This computer has no iCloud Drive. Choose another folder that's synced.")?;
            if !drive.is_dir() {
                return Err(
                    "iCloud Drive isn't on. Turn it on in System Settings › your name › iCloud, or choose another folder."
                        .into(),
                );
            }
            return Ok(drive.join(fusion_sync::FOLDER));
        }
        let folder = PathBuf::from(self.folder.trim());
        if !folder.is_absolute() {
            return Err("Write the folder's whole path, from / (or C:\\) on.".into());
        }
        if !folder.is_dir() {
            return Err(format!("There's no folder {}.", folder.display()));
        }
        Ok(folder.join(fusion_sync::FOLDER))
    }

    /// Whether parts of a kind are taken in here.
    fn wants(&self, kind: &str) -> bool {
        match kind {
            wire::DICTIONARY => self.dictionary,
            wire::CLIPS | wire::GONE => self.clips,
            wire::FILES => self.files,
            wire::MEANING => self.files && self.meaning,
            _ => false,
        }
    }
}

/// Where iCloud Drive is on this computer, whether it's on or not.
fn icloud() -> Option<PathBuf> {
    let home = std::env::home_dir()?;
    if cfg!(target_os = "macos") {
        Some(home.join("Library/Mobile Documents/com~apple~CloudDocs"))
    } else if cfg!(windows) {
        Some(home.join("iCloudDrive"))
    } else {
        None
    }
}

/// The space that's open, by its home.
fn space(home: &Path) -> String {
    match (home.file_name(), home.parent().and_then(Path::file_name)) {
        (Some(id), Some(up)) if up == "spaces" => id.to_string_lossy().into_owned(),
        _ => "default".into(),
    }
}

fn passphrase(home: &Path) -> Result<Option<String>, String> {
    let b =
        vault::read(home, SECRET).map_err(|e| format!("The passphrase couldn't be read: {e}"))?;
    Ok(b.and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .and_then(|v| v["passphrase"].as_str().map(str::to_string)))
}

/// Another device, as Settings lists it.
#[derive(Debug, Clone, Serialize)]
struct Seen {
    id: String,
    name: String,
    /// ready, waiting, locked, elsewhere (another space) or odd.
    state: &'static str,
    why: String,
    /// When it last sent something.
    at: i64,
    files: u64,
    bytes: u64,
    /// Parts still on their way.
    waiting: usize,
}

#[derive(Debug, Clone, Default, Serialize)]
struct Status {
    running: bool,
    /// When it last went through.
    last: i64,
    error: String,
    /// What this device has in the folder.
    bytes: u64,
    parts: usize,
    devices: Vec<Seen>,
}

#[derive(Default)]
struct Work {
    keys: Option<Keys>,
    /// The clips' and dictionary's files as they last were sent, and the settings they were sent with.
    clips: Option<Vec<(u64, SystemTime)>>,
    settings: Option<Settings>,
    files: Option<Instant>,
}

/// One pass at a time; the status is read while it runs.
static WORK: LazyLock<Mutex<Work>> = LazyLock::new(Mutex::default);
static STATUS: LazyLock<Mutex<Status>> = LazyLock::new(Mutex::default);
static WAKE: OnceLock<Sender<()>> = OnceLock::new();

fn held<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn wake() {
    if WAKE.get().is_some_and(|w| w.send(()).is_err()) {
        fusion_reads::logs::warning("sync: it has stopped; restart Fusion");
    }
}

/// Starts looking after the folder: at once, then every minute (every hour for the files' words).
pub fn start(api: &Arc<Api>) {
    let (tx, rx) = channel();
    if WAKE.set(tx).is_err() {
        return;
    }
    let api = api.clone();
    let started = std::thread::Builder::new()
        .name("sync".into())
        .spawn(move || {
            let mut all = false;
            loop {
                fusion_reads::rest::wait(&|| false);
                pass(&api, all);
                all = match rx.recv_timeout(SOON) {
                    Ok(()) => {
                        while rx.try_recv().is_ok() {}
                        true
                    }
                    Err(RecvTimeoutError::Timeout) => false,
                    Err(RecvTimeoutError::Disconnected) => return,
                };
            }
        });
    if let Err(e) = started {
        fusion_reads::logs::warning(&format!("sync: {e}"));
    }
}

/// Sends what's new and takes in what the others sent. `all`: the files' words too, whenever they last went.
fn pass(api: &Arc<Api>, all: bool) {
    let home = fusion_reads::api::home(api);
    if !Settings::load(&home).on {
        return;
    }
    let mut work = held(&WORK);
    // (it may have been turned off while waiting for the pass before)
    let settings = Settings::load(&home);
    if !settings.on {
        return;
    }
    held(&STATUS).running = true;
    let done = once(api, &home, settings, &mut work, all);
    let mut s = held(&STATUS);
    s.running = false;
    match done {
        Ok(()) => {
            s.last = now();
            s.error.clear();
        }
        Err(e) => {
            if s.error != e {
                fusion_reads::logs::warning(&format!("sync: {e}"));
            }
            s.error = e;
        }
    }
}

fn once(
    api: &Arc<Api>,
    home: &Path,
    mut settings: Settings,
    work: &mut Work,
    all: bool,
) -> Result<(), String> {
    let root = settings.root()?;
    let pass = passphrase(home)?.ok_or("Choose a passphrase first.")?;
    if work.keys.as_ref().is_none_or(|k| k.passphrase() != pass) {
        work.keys = Some(Keys::new(&pass));
    }
    let Some(keys) = work.keys.as_mut() else {
        return Ok(());
    };
    let mine = open(home, &root, &mut settings, keys)?;
    let kept = Kept::open(home)?;

    let changed = work.settings.as_ref() != Some(&settings);
    let files = all || changed || work.files.is_none_or(|t| t.elapsed() >= LATER);
    let stamp = Clips::stamp(home)?;
    let clips = changed || work.clips.as_ref() != Some(&stamp);

    let mut out = mine.begin()?;
    if settings.dictionary {
        out.put(wire::DICTIONARY, "", &crate::dictionary::to_send(home)?)?;
    }
    if settings.clips {
        let gone = kept.deleted_here(now() - TOLD)?;
        out.put(wire::GONE, "", &wire::write_lines(&gone)?)?;
        if clips {
            send_clips(home, &settings, &kept, &mut out)?;
        } else {
            out.keep_all(wire::CLIPS);
            out.keep_all(wire::CLIP_FILE);
        }
    }
    if settings.files {
        if files {
            send_files(api, home, &settings, &mut out)?;
        } else {
            out.keep_all(wire::FILES);
            if settings.meaning {
                out.keep_all(wire::MEANING);
            }
        }
    }
    let index = if out.changed() {
        let at = now();
        settings.next = at;
        settings.save(home)?;
        let index = out.finish(at)?;
        (settings.n, settings.at) = (index.n, index.at);
        settings.save(home)?;
        index
    } else {
        out.finish(now())?
    };
    {
        let mut s = held(&STATUS);
        s.bytes = index.parts.iter().map(|p| p.bytes).sum();
        s.parts = index.parts.len();
    }
    if clips {
        work.clips = Some(stamp);
    }
    if files {
        work.files = Some(Instant::now());
    }
    work.settings = Some(settings.clone());

    take_in(home, &root, &settings, &kept, keys)
}

/// This device's folder. A home copied to another computer would write as the first one: whoever finds a list there
/// that it didn't write itself takes a new id. (An older one is iCloud's, still on its way.)
fn open(
    home: &Path,
    root: &Path,
    settings: &mut Settings,
    keys: &mut Keys,
) -> Result<Mine, String> {
    let device = |s: &Settings| Device {
        id: s.id.clone(),
        name: s.name(),
        space: space(home),
    };
    if !settings.id.is_empty() {
        let mine = Mine::open(root, device(settings), keys)?;
        let i = mine.index();
        if i.n < settings.n || i.n == 0 || i.at == settings.at || i.at == settings.next {
            return Ok(mine);
        }
    }
    settings.id = fusion_sync::fresh_id()?;
    (settings.n, settings.at, settings.next) = (0, 0, 0);
    settings.save(home)?;
    Mine::open(root, device(settings), keys)
}

// ---------------------------------------------------------------------- what goes out

fn send_clips(home: &Path, s: &Settings, kept: &Kept, out: &mut Outgoing) -> Result<(), String> {
    if !crate::clips::any(home) {
        return Ok(());
    }
    let since = if s.clip_days == 0 {
        0
    } else {
        now() - i64::from(s.clip_days) * DAY
    };
    let clips = Held::of(home)?.clips()?.since(since)?;
    let mut days: BTreeMap<i64, Vec<wire::Clip>> = BTreeMap::new();
    for c in clips {
        if (c.kind == Kind::Picture && !s.clip_pictures)
            || kept.theirs_last(&c.id)?.is_some_and(|t| t >= c.last)
        {
            continue;
        }
        if c.file && !out.keep(wire::CLIP_FILE, &c.id) {
            let Some((_, content)) = Held::of(home)?.clips()?.content(&c.id)? else {
                continue; // deleted meanwhile
            };
            out.put(wire::CLIP_FILE, &c.id, &content)?;
        }
        days.entry(c.last.div_euclid(DAY))
            .or_default()
            .push(wire::Clip {
                id: c.id,
                kind: c.kind.name().into(),
                text: if c.file && c.kind != Kind::Picture {
                    c.text.chars().take(fusion_clips::CUT).collect()
                } else {
                    c.text
                },
                app: c.app.id,
                app_name: c.app.name,
                made: c.made,
                last: c.last,
                mime: c.mime,
                file: c.file,
            });
    }
    for (day, clips) in days {
        out.put(wire::CLIPS, &day.to_string(), &wire::write_lines(&clips)?)?;
    }
    Ok(())
}

fn text(r: &Dict, k: &str) -> String {
    fusion_reads::py::str_or_empty(db::at(r, k))
}

fn said(e: &fusion_config::PyError) -> String {
    e.message.clone()
}

/// The files' words, a block of them at a time, and what they mean when that's been made here.
fn send_files(api: &Arc<Api>, home: &Path, s: &Settings, out: &mut Outgoing) -> Result<(), String> {
    let st = api.store().map_err(|e| said(&e))?;
    fusion_resources::schema::ensure(&st).map_err(|e| said(&e))?;
    let model = if s.meaning {
        api.cfg().and_then(|cfg| rag::current_id(&cfg, home)).ok()
    } else {
        None
    };
    let rows = db::all(
        &st,
        "SELECT a.media_id, a.resource_id, a.kind, a.name, a.path, a.title, a.dated, m.duration AS sound, \
         r.duration, r.url FROM resources_all a LEFT JOIN media m ON m.id = a.media_id \
         LEFT JOIN resources r ON r.id = a.resource_id WHERE a.state = 'ok'",
        &[],
    )
    .map_err(|e| said(&e))?;
    let mut blocks: BTreeMap<(bool, i64), Vec<Dict>> = BTreeMap::new();
    for r in rows {
        let kind = fusion_steps::finder::type_of(&text(&r, "kind"));
        if !s.kinds.iter().any(|k| k == kind) {
            continue;
        }
        let media = db::i(db::at(&r, "media_id"));
        let Some(id) = media.or_else(|| db::i(db::at(&r, "resource_id"))) else {
            continue;
        };
        blocks
            .entry((media.is_some(), id / BLOCK))
            .or_default()
            .push(r);
    }
    for ((recordings, n), mut rows) in blocks {
        let id = |r: &Dict| {
            db::i(db::at(
                r,
                if recordings {
                    "media_id"
                } else {
                    "resource_id"
                },
            ))
            .unwrap_or(0)
        };
        rows.sort_by_key(id);
        let files = rows
            .iter()
            .map(|r| file(&st, r, recordings, id(r)))
            .collect::<Result<Vec<File>, String>>()?;
        let key = format!("{}{n}", if recordings { "m" } else { "x" });
        out.put(wire::FILES, &key, &wire::write_lines(&files)?)?;
        let Some(model) = &model else {
            continue;
        };
        let ids: Vec<i64> = rows.iter().map(id).collect();
        let vectors =
            rag_texts::kept_vectors(home, model, recordings, &ids).map_err(|e| said(&e))?;
        if vectors.is_empty() {
            continue;
        }
        let mut m = Meaning {
            model: model.clone(),
            ..Meaning::default()
        };
        for (id, page, t0, v) in vectors {
            let place = Place {
                id: format!("{}{id}", if recordings { "m" } else { "x" }),
                t0,
                page,
            };
            m.push(place, &v);
        }
        out.put(wire::MEANING, &key, &m.write()?)?;
    }
    Ok(())
}

fn file(st: &fusion_catalogue::Store, r: &Dict, recording: bool, id: i64) -> Result<File, String> {
    let number = |k: &str| fusion_reads::py::number(db::at(r, k));
    let mut lines: Vec<Passage> = Vec::new();
    let mut people: Vec<String> = Vec::new();
    if recording {
        for l in rag::lines(st, id).map_err(|e| said(&e))? {
            let who = text(&l, "speaker");
            let mut words = text(&l, "text");
            let translated = text(&l, "translation");
            if !translated.is_empty() && translated != words {
                words = format!("{words}\n{translated}");
            }
            lines.push(Passage {
                t0: fusion_reads::py::number(db::at(&l, "t0")),
                page: None,
                who,
                text: words,
            });
        }
        people = db::all(
            st,
            "SELECT DISTINCT v.name FROM speakers s JOIN voices v ON v.id = s.voice_id WHERE s.media_id = ? \
             AND COALESCE(v.auto, 0) = 0 ORDER BY v.name",
            &[Py::Int(id.into())],
        )
        .map_err(|e| said(&e))?
        .iter()
        .map(|p| text(p, "name"))
        .collect();
    }
    if let Some(resource) = db::i(db::at(r, "resource_id")) {
        for t in rag_texts::rows(st, resource).map_err(|e| said(&e))? {
            lines.push(Passage {
                t0: t.t0,
                page: t.page,
                who: String::new(),
                text: t.text,
            });
        }
    }
    let (name, title) = (text(r, "name"), text(r, "title"));
    Ok(File {
        id: format!("{}{id}", if recording { "m" } else { "x" }),
        kind: fusion_steps::finder::type_of(&text(r, "kind")).into(),
        title: if title.is_empty() {
            name.clone()
        } else {
            title
        },
        name,
        path: text(r, "path"),
        url: text(r, "url"),
        dated: number("dated"),
        duration: number("sound").or_else(|| number("duration")),
        people,
        text: packed(lines),
    })
}

/// Lines put together into passages: one person's, on one page, about [`PASSAGE`] characters.
fn packed(lines: Vec<Passage>) -> Vec<Passage> {
    let mut out: Vec<Passage> = Vec::new();
    for mut l in lines {
        // (the numbers the owner hides stay on the device that has the document, ADR-148)
        l.text = fusion_config::screen::clean(l.text);
        let words = l.text.trim();
        if words.is_empty() {
            continue;
        }
        match out.last_mut() {
            // the same words again (what stays on a screen) count once
            Some(p) if p.text == words => {}
            Some(p)
                if p.who == l.who
                    && p.page == l.page
                    && p.t0.is_some() == l.t0.is_some()
                    && p.text.len() + words.len() < PASSAGE =>
            {
                p.text.push(if l.page.is_some() { '\n' } else { ' ' });
                p.text.push_str(words);
            }
            _ => out.push(Passage {
                text: words.to_string(),
                ..l
            }),
        }
    }
    out
}

// ---------------------------------------------------------------------- what comes in

fn take_in(
    home: &Path,
    root: &Path,
    s: &Settings,
    kept: &Kept,
    keys: &mut Keys,
) -> Result<(), String> {
    let others = fusion_sync::others(root, &s.id, keys)?;
    let mut list = Vec::new();
    let mut failed = None;
    for o in &others {
        let mut seen = Seen {
            id: o.id.clone(),
            name: o.index.device.name.clone(),
            state: "ready",
            why: String::new(),
            at: o.index.at,
            files: 0,
            bytes: 0,
            waiting: 0,
        };
        match &o.state {
            State::Waiting => seen.state = "waiting",
            State::Locked => seen.state = "locked",
            State::Odd(why) => {
                seen.state = "odd";
                seen.why.clone_from(why);
            }
            State::Ready if o.index.device.space != space(home) => seen.state = "elsewhere",
            State::Ready => {
                match from(home, s, kept, o) {
                    Ok(waiting) => seen.waiting = waiting,
                    Err(e) => failed = Some(e),
                }
                seen.bytes = o.index.parts.iter().map(|p| p.bytes).sum();
                seen.files = kept.counts(&o.id)?.files;
            }
        }
        list.push(seen);
    }
    // (one that's only late keeps what it sent before)
    kept.only_devices(&others.iter().map(|o| o.id.clone()).collect::<Vec<_>>())?;
    held(&STATUS).devices = list;
    failed.map_or(Ok(()), Err)
}

/// Takes in what's new from one device. How many parts are still on their way.
fn from(home: &Path, s: &Settings, kept: &Kept, o: &Other) -> Result<usize, String> {
    kept.saw(&o.index.device, o.index.n, o.index.at)?;
    let wanted: Vec<_> = o
        .index
        .parts
        .iter()
        .filter(|p| s.wants(&p.kind))
        .cloned()
        .collect();
    kept.only(&o.id, &wanted)?;
    let mut waiting = 0;
    // what was deleted first, so it isn't taken in and then out
    let (gone, rest): (Vec<_>, Vec<_>) = wanted.iter().partition(|p| p.kind == wire::GONE);
    for p in gone.into_iter().chain(rest) {
        if kept.has(&o.id, p)? {
            continue;
        }
        let Some(b) = o.part(p)? else {
            waiting += 1;
            continue;
        };
        match p.kind.as_str() {
            wire::DICTIONARY => crate::dictionary::take_in(home, &b)?,
            wire::GONE => forget_clips(home, kept, &wire::read_lines(&b))?,
            wire::CLIPS => {
                let late = take_clips(home, s, kept, o, wire::read_lines(&b))?;
                if late > 0 {
                    waiting += late;
                    continue; // the rest of it next time
                }
            }
            wire::FILES => {
                kept.take_files(&o.id, p, &wire::read_lines(&b))?;
                continue;
            }
            wire::MEANING => {
                kept.take_meaning(&o.id, p, &Meaning::read(&b)?)?;
                continue;
            }
            _ => {}
        }
        kept.took(&o.id, p)?;
    }
    Ok(waiting)
}

fn forget_clips(home: &Path, kept: &Kept, gone: &[Gone]) -> Result<(), String> {
    for g in gone {
        kept.deleted(&g.id, g.at, false)?;
        if !crate::clips::any(home) {
            continue;
        }
        let mut held = Held::of(home)?;
        let clips = held.clips()?;
        if clips.get(&g.id)?.is_some_and(|c| c.last <= g.at) {
            clips.delete(&g.id)?;
        }
    }
    Ok(())
}

/// Clips of another device, by the rules of this one's history. How many are still waiting for their file.
fn take_clips(
    home: &Path,
    s: &Settings,
    kept: &Kept,
    o: &Other,
    clips: Vec<wire::Clip>,
) -> Result<usize, String> {
    let rules = fusion_clips::Settings::load(home);
    if !rules.on {
        // they're taken in once the history is on here
        return Ok(clips.len());
    }
    let oldest = if rules.days == 0 {
        0
    } else {
        now() - i64::from(rules.days) * DAY
    };
    let files: HashMap<&str, &wire::Part> = o
        .index
        .parts
        .iter()
        .filter(|p| p.kind == wire::CLIP_FILE)
        .map(|p| (p.key.as_str(), p))
        .collect();
    let (mut late, mut first) = (0, None::<i64>);
    for c in clips {
        let Some(kind) = Kind::named(&c.kind) else {
            continue;
        };
        if c.last < oldest
            || (kind == Kind::Picture && !(rules.pictures && s.clip_pictures && picture(&c.mime)))
            || rules.refuses(&c.app).is_some()
            || kept.deleted_at(&c.id)?.is_some_and(|t| t >= c.last)
            || kept.theirs_last(&c.id)?.is_some_and(|t| t >= c.last)
        {
            continue;
        }
        let content = if c.file {
            match files.get(c.id.as_str()).map(|p| o.part(p)).transpose()? {
                Some(Some(b)) => Some(b),
                _ => {
                    late += 1;
                    continue;
                }
            }
        } else {
            None
        };
        let one = Shared {
            id: c.id,
            kind,
            text: c.text,
            file: c.file,
            app: App {
                id: c.app,
                name: c.app_name,
            },
            made: c.made,
            last: c.last,
            mime: if kind == Kind::Picture {
                c.mime
            } else {
                "text/plain".into()
            },
        };
        match Held::of(home)?.clips()?.take_in(&one, content.as_deref()) {
            Ok(new) => {
                kept.theirs(&one.id, one.last)?;
                if new {
                    first = Some(first.map_or(one.last, |f| f.min(one.last)));
                }
            }
            Err(e) => fusion_reads::logs::warning(&format!("sync: {e}")),
        }
    }
    if let Some(since) = first {
        Held::of(home)?.clips()?.in_order(since)?;
    }
    Ok(late)
}

/// The pictures the history keeps: no kind that could run something when it's opened.
fn picture(mime: &str) -> bool {
    matches!(
        mime,
        "image/png" | "image/jpeg" | "image/gif" | "image/tiff"
    )
}

/// A clip was deleted by hand: the other devices let it go too.
pub fn clip_deleted(home: &Path, id: &str) {
    let s = Settings::load(home);
    if !(s.on && s.clips) {
        return;
    }
    let told = Kept::open(home).and_then(|k| k.deleted(id, now(), true));
    if let Err(e) = told {
        fusion_reads::logs::warning(&format!("sync: {e}"));
    }
}

// ---------------------------------------------------------------------- the routes

fn view(home: &Path) -> Result<Value, String> {
    let s = Settings::load(home);
    let drive = icloud();
    let (folder, problem) = match s.root() {
        Ok(p) => (p.display().to_string(), String::new()),
        Err(e) => (String::new(), e),
    };
    let mut status = serde_json::to_value(&*held(&STATUS)).unwrap_or_default();
    if !s.on {
        status = serde_json::to_value(Status::default()).unwrap_or_default();
    }
    Ok(json!({
        "settings": {
            "on": s.on, "name": s.name(), "folder": s.folder, "dictionary": s.dictionary, "clips": s.clips,
            "clip_pictures": s.clip_pictures, "clip_days": s.clip_days, "files": s.files, "meaning": s.meaning,
            "kinds": s.kinds,
        },
        "kinds": KINDS, "passphrase": passphrase(home)?.is_some(), "least": fusion_sync::MIN_PASSPHRASE,
        "icloud": drive.is_some_and(|d| d.is_dir()), "place": folder, "problem": problem,
        "clips_on": fusion_clips::Settings::load(home).on, "status": status,
    }))
}

/// `/api/sync…` (`fusion_reads::api::Extra`).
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
    let body = || match serde_json::from_slice::<Value>(&req.body) {
        Ok(Value::Object(o)) => Ok(o),
        _ => Err("Send a JSON object.".to_string()),
    };
    match route {
        "GET /api/sync" => {}
        "PUT /api/sync" => put(home, body()?)?,
        "DELETE /api/sync" => {
            // off, and nothing of this device left in the folder
            let _work = held(&WORK);
            let mut s = Settings::load(home);
            if !s.id.is_empty() {
                Mine::erase(&s.root()?, &s.id)?;
            }
            (s.on, s.id) = (false, String::new());
            (s.n, s.at, s.next) = (0, 0, 0);
            s.save(home)?;
            *held(&STATUS) = Status::default();
        }
        "POST /api/sync/now" => {
            if !Settings::load(home).on {
                return Err("Turn sync on first.".into());
            }
            held(&STATUS).running = true;
            wake();
        }
        "GET /api/sync/passphrase" => {
            return Ok(answer(&json!({"passphrase": passphrase(home)?})));
        }
        "PUT /api/sync/passphrase" => {
            let b = body()?;
            let p = b
                .get("passphrase")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .trim();
            if p.chars().count() < fusion_sync::MIN_PASSPHRASE {
                return Err(format!(
                    "A passphrase has at least {} characters. A few words are easy to type.",
                    fusion_sync::MIN_PASSPHRASE
                ));
            }
            let text = json!({"passphrase": p}).to_string();
            vault::write_or_disk(home, SECRET, text.as_bytes())
                .map_err(|e| format!("The passphrase wasn't saved: {e}"))?;
            wake();
        }
        "DELETE /api/sync/devices/{id}" => {
            let id = req.param("id");
            let _work = held(&WORK);
            let s = Settings::load(home);
            if id == s.id {
                return Err("That's this device. Turn sync off to take its files out.".into());
            }
            fusion_sync::remove_device(&s.root()?, id)?;
            Kept::open(home)?.forget(id)?;
            held(&STATUS).devices.retain(|d| d.id != id);
        }
        "GET /api/sync/search" => {
            let q = req.q("q").unwrap_or("").trim();
            let items = search(api, home, q, limit(req, 10, 50))?;
            return Ok(answer(&json!({"items": items})));
        }
        _ => {
            let id = req.param("id").parse().unwrap_or(0);
            let found = if any(home) {
                Kept::open(home)?.file(id)?
            } else {
                None
            };
            return Ok(match found {
                Some(f) => answer(&f),
                None => fail(
                    "That file isn't here any more. It may have changed on its own device: search again.",
                    404,
                ),
            });
        }
    }
    view(home).map(|v| answer(&v))
}

/// Whether anything was ever kept from another device.
fn any(home: &Path) -> bool {
    home.join(fusion_sync::kept::DIR).is_dir()
}

fn put(home: &Path, change: serde_json::Map<String, Value>) -> Result<(), String> {
    // (not while a pass is writing the settings' own numbers)
    let _work = held(&WORK);
    let before = Settings::load(home);
    let mut v = serde_json::to_value(&before).map_err(|e| e.to_string())?;
    if let Some(o) = v.as_object_mut() {
        for (k, x) in change {
            if ["id", "n", "at", "next"].contains(&k.as_str()) || !o.contains_key(&k) {
                return Err(format!("{k} can't be changed."));
            }
            o.insert(k, x);
        }
    }
    let mut s: Settings = serde_json::from_value(v)
        .map_err(|_| "Those settings aren't valid: switches are true or false, clip_days is a number (0: all).".to_string())?;
    s.kinds.retain(|k| KINDS.contains(&k.as_str()));
    s.clip_days = s.clip_days.min(36_500);
    s.name = s.name.trim().chars().take(60).collect();
    if s.on {
        s.root()?;
        if passphrase(home)?.is_none() {
            return Err("Choose a passphrase first.".into());
        }
    }
    if before.folder != s.folder && !before.id.is_empty() {
        // the old folder keeps nothing of this device
        if let Ok(old) = before.root() {
            Mine::erase(&old, &before.id)?;
        }
        (s.n, s.at, s.next) = (0, 0, 0);
    }
    s.save(home)?;
    if s.on {
        wake();
    }
    Ok(())
}

/// The other devices' files with the words, then those that mean about the same.
fn search(api: &Arc<Api>, home: &Path, q: &str, limit: usize) -> Result<Vec<Hit>, String> {
    let s = Settings::load(home);
    if q.is_empty() || !(s.on && s.files) || !any(home) {
        return Ok(Vec::new());
    }
    let kept = Kept::open(home)?;
    let mut hits = kept.search(q, limit)?;
    if s.meaning && hits.len() < limit {
        for h in by_meaning(api, home, &kept, q, limit)? {
            if hits.len() < limit && !hits.iter().any(|x| x.id == h.id) {
                hits.push(h);
            }
        }
    }
    Ok(hits)
}

/// Only with a model that's here and costs nothing: the one each index was made with.
fn by_meaning(
    api: &Arc<Api>,
    home: &Path,
    kept: &Kept,
    q: &str,
    limit: usize,
) -> Result<Vec<Hit>, String> {
    let mut out = Vec::new();
    let cfg = api.cfg().map_err(|e| said(&e))?;
    for model in kept.models()?.iter().filter(|m| rag_texts::free(m)) {
        // (an index of a model or an adapter that isn't set up here is left out)
        let Ok(v) = Embedder::for_index(&cfg, home, model).and_then(|e| e.embed_query(&[q.into()]))
        else {
            continue;
        };
        if let Some(v) = v.first() {
            out.extend(kept.near(model, v, FAR, NEAR_ENOUGH, limit)?);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_are_put_together_by_who_and_where() {
        let l = |t0: f64, who: &str, text: &str| Passage {
            t0: Some(t0),
            page: None,
            who: who.into(),
            text: text.into(),
        };
        let got = packed(vec![
            l(0.0, "Sara", "Hello."),
            l(2.0, "Sara", " How are you? "),
            l(4.0, "Ali", "Well."),
            l(5.0, "Ali", ""),
            l(6.0, "Ali", &"x".repeat(PASSAGE)),
        ]);
        assert_eq!(got.len(), 3);
        assert_eq!(got[0].text, "Hello. How are you?");
        assert_eq!((got[2].t0, got[2].who.as_str()), (Some(6.0), "Ali"));
    }

    #[test]
    fn a_space_is_known_by_its_home() {
        assert_eq!(space(Path::new("/h/.config/fusion")), "default");
        assert_eq!(space(Path::new("/h/.config/fusion/spaces/work")), "work");
    }
}
