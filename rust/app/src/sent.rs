//! What other apps sent to Fusion (ADR-152): `<home>/sent` (`fusion_send`) is looked at about once a second, and what's
//! in it goes where added files go (`added.rs`: `<home>/added`, a watched folder), so the workflows that read any new
//! file read these. A note, people, tags and a collection sent with something wait here until the library has it, then
//! go on it. `/api/sent…` is the same for a web page, and `/api/known` says what Fusion knows about a file on this
//! computer, for the marks and the menu in Finder.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use fusion_catalogue::Store;
use fusion_config::PyError;
use fusion_flow::MetaChange;
use fusion_reads::api::{Api, Reply, Request};
use fusion_reads::{db, logs, sources};
use fusion_resources::metadata as md;
use fusion_resources::model::{self, Ref};
use fusion_resources::people;
use fusion_send::{Choices, Outbox, Sent, State, Went, With};
use pycompat::Py;
use serde_json::{Value, json};

use crate::added;

pub const ROUTES: [&str; 9] = [
    "GET /api/sent",
    "POST /api/sent",
    "GET /api/sent/choices",
    "GET /api/sent/menus",
    "PUT /api/sent/menus",
    "GET /api/sent/{id}",
    "POST /api/sent/{id}",
    "DELETE /api/sent/{id}",
    "GET /api/known",
];

/// How often the folder is looked at, and how often what's being read is asked after.
const LOOK: Duration = Duration::from_secs(1);
const ASK: Duration = Duration::from_secs(4);
/// How long a finished one stays in the list, and how long one waits for the library to have its files.
const DAYS_LISTED: f64 = 30.0 * 86_400.0;
/// A link that can't be reached is tried again after these many seconds; then its address is kept instead.
const AGAIN: [u64; 6] = [30, 120, 600, 3600, 6 * 3600, 24 * 3600];
/// The most files asked after in one go.
const AT_ONCE: usize = 300;

/// Held while a sent thing changes, so a note written on its page and the taking in don't undo each other.
static CHANGING: Mutex<()> = Mutex::new(());
/// Goes up when something changed without the folder's own date changing.
static TOLD: AtomicU64 = AtomicU64::new(0);
/// The library, for what's asked of this from outside a page ([`choices_now`]).
static API: OnceLock<Arc<Api>> = OnceLock::new();
type Links = (Arc<fusion_ask::Ask>, tokio::runtime::Handle);
/// How links are read (Ask's web settings), on the server's runtime.
static LINKS: OnceLock<Links> = OnceLock::new();

fn changing() -> MutexGuard<'static, ()> {
    CHANGING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Links are read the way Ask reads pages.
pub fn read_links_with(ask: Arc<fusion_ask::Ask>) {
    if let Ok(h) = tokio::runtime::Handle::try_current() {
        let _ = LINKS.set((ask, h));
    }
}

/// Starts taking in what's sent.
pub fn start(api: Arc<Api>) {
    let _ = API.set(api.clone());
    let started = std::thread::Builder::new()
        .name("sent".into())
        .spawn(move || Taker::new(api).run());
    if let Err(e) = started {
        logs::warning(&format!("what's sent to Fusion isn't taken in: {e}"));
    }
}

struct Taker {
    api: Arc<Api>,
    out: Outbox,
    /// Links that couldn't be reached: how often, and when to try next.
    later: std::collections::HashMap<String, (usize, Instant)>,
}

impl Taker {
    fn new(api: Arc<Api>) -> Taker {
        Taker {
            out: Outbox::of(&fusion_reads::api::home(&api)),
            api,
            later: Default::default(),
        }
    }

    fn run(mut self) {
        self.out.sweep();
        let mut seen: Option<(SystemTime, u64)> = None;
        let mut open = false;
        let mut asked = Instant::now();
        let mut choices_at: Option<Instant> = None;
        loop {
            // (no folder: nothing was ever sent, and nothing is made)
            if let Ok(m) = std::fs::metadata(self.out.dir()).and_then(|m| m.modified()) {
                let now = (m, TOLD.load(Ordering::Relaxed));
                if seen != Some(now) || (open && asked.elapsed() >= ASK) {
                    seen = Some(now);
                    asked = Instant::now();
                    open = self.look();
                }
                if choices_at.is_none_or(|t| t.elapsed().as_secs() > 600) {
                    choices_at = Some(Instant::now());
                    if let Ok(c) = self.api.store().and_then(|st| choices(&st)) {
                        let _ = self.out.put_choices(&c);
                    }
                }
            }
            std::thread::sleep(LOOK);
        }
    }

    /// One look at everything there: whether something is still on its way.
    fn look(&mut self) -> bool {
        let mut open = false;
        // (the oldest first)
        for s in self.out.list().into_iter().rev() {
            match s.state {
                State::Waiting if !s.hold => {
                    self.take(&s.id);
                    open = true;
                }
                State::Reading => {
                    let _g = changing();
                    // (as it is now: its page may have changed it since)
                    if let Some(mut s) = self.out.get(&s.id) {
                        open |= !self.follow(&mut s);
                    }
                }
                State::Done | State::Failed if now() - s.at > DAYS_LISTED => {
                    let _ = self.out.remove(&s.id);
                }
                _ => {}
            }
        }
        open
    }

    /// Something new: into the library's folder.
    fn take(&mut self, id: &str) {
        if self.later.get(id).is_some_and(|(_, t)| Instant::now() < *t) {
            return;
        }
        let Some(before) = self.out.get(id) else {
            return;
        };
        // a link is read before anything is held: a slow site would keep its page from saving a note
        let page = (!before.url.is_empty()).then(|| read_link(&before.url));
        let _g = changing();
        let Some(mut s) = self
            .out
            .get(id)
            .filter(|s| s.state == State::Waiting && !s.hold)
        else {
            return;
        };
        let taken = match page {
            None => self.take_files(&mut s),
            Some(Ok(got)) => added::keep_link(&self.api, &got).map(|(path, _)| {
                s.error.clear();
                s.went = vec![went(path)];
            }),
            Some(Err(e)) => {
                let tries = self.later.get(id).map_or(0, |(n, _)| *n);
                match AGAIN.get(tries).filter(|_| passing(&e)) {
                    Some(secs) => {
                        self.later.insert(
                            id.to_string(),
                            (tries + 1, Instant::now() + Duration::from_secs(*secs)),
                        );
                        Err("The page couldn't be reached. Fusion tries again by itself.".into())
                    }
                    None => self.keep_address(&mut s, &e),
                }
            }
        };
        match taken.and_then(|()| {
            let folder =
                added::folder_of(&self.api).map_err(|e| format!("Fusion's folder: {e}"))?;
            added::take_in(&self.api, &folder, &json!({"kinds": added::KINDS}))
        }) {
            Ok(()) => {
                self.later.remove(id);
                // a selection sent with its page is part of what's said about it
                if !s.url.is_empty() && !s.text.trim().is_empty() {
                    let quote = format!("“{}”", s.text.trim());
                    s.with.note = if s.with.note.is_empty() {
                        quote
                    } else {
                        format!("{}\n{quote}", s.with.note)
                    };
                    s.text.clear();
                }
                s.state = State::Reading;
                self.write(&s);
                // (what the page sent was counted as it was asked)
                if s.by != "web" {
                    crate::feature_use::used("send");
                }
                self.out.drop_files(&s);
                self.tell(&s);
                self.follow(&mut s);
            }
            Err(e) => {
                if s.url.is_empty() {
                    let tries = self.later.get(id).map_or(0, |(n, _)| *n);
                    let wait = AGAIN[tries.min(AGAIN.len() - 1)];
                    self.later.insert(
                        id.to_string(),
                        (tries + 1, Instant::now() + Duration::from_secs(wait)),
                    );
                }
                if s.error != e {
                    logs::warning(&format!(
                        "sent to Fusion, not taken in yet: {}: {e}",
                        s.name()
                    ));
                    s.error = e;
                }
                self.write(&s);
            }
        }
    }

    /// A page that can't be read is still worth its address: a small page with the link in it.
    fn keep_address(&self, s: &mut Sent, why: &str) -> Result<(), String> {
        let title = if s.title.trim().is_empty() {
            s.url.clone()
        } else {
            s.title.trim().to_string()
        };
        let page = format!(
            "<!doctype html>\n<html><head><meta charset=\"utf-8\"><title>{0}</title></head><body>\n<h1>{0}</h1>\n\
             <p><a href=\"{1}\">{1}</a></p>\n<p>Fusion kept this link. The page itself couldn't be read when it was sent.</p>\n\
             </body></html>\n",
            escape(&title),
            escape(&s.url)
        );
        let name = format!("{}.html", added::safe_name(&title.replace(['.', '/'], " ")));
        let (path, _) = added::keep_bytes(&self.api, &name, page.as_bytes())?;
        logs::info(&format!("sent link kept without its page: {why}"));
        s.error = "The page couldn't be read, so Fusion kept its link.".into();
        s.went = vec![went(path)];
        Ok(())
    }

    fn take_files(&self, s: &mut Sent) -> Result<(), String> {
        let folder = added::folder_of(&self.api).map_err(|e| format!("Fusion's folder: {e}"))?;
        // (as the watcher names it: a home behind a link has two names)
        let folder =
            fusion_config::path::resolve(&folder.to_string_lossy()).map_or(folder, PathBuf::from);
        let st = self.api.store().map_err(|e| e.message)?;
        if s.files.is_empty() {
            if !s.text.trim().is_empty() && s.went.is_empty() {
                let title = if s.title.trim().is_empty() {
                    fusion_send::first_words(&s.text)
                } else {
                    s.title.trim().to_string()
                };
                let name = format!("{}.txt", added::safe_name(&title.replace(['.', '/'], " ")));
                let (path, _) = added::keep_bytes(&self.api, &name, s.text.as_bytes())?;
                s.went = vec![went(path)];
            }
            return Ok(());
        }
        let settle = added::settle(&self.api);
        let files = s.files.clone();
        for item in &files {
            let copy = self.out.copy_of(s, item);
            if !item.folder {
                if copy.is_file() {
                    let w = self.keep_one(&st, &copy, &item.from, &folder, settle, true)?;
                    s.went.extend(w);
                    self.write(s);
                }
                continue;
            }
            let own = folder.join(added::safe_name(&item.name));
            let all = fusion_send::files_in(&copy).unwrap_or_default();
            for (n, f) in all.iter().enumerate() {
                let Ok(rest) = f.strip_prefix(&copy) else {
                    continue;
                };
                let to = rest.parent().map_or(own.clone(), |p| own.join(p));
                std::fs::create_dir_all(&to).map_err(|e| format!("Fusion's folder: {e}"))?;
                let w = self.keep_one(&st, f, &item.from.join(rest), &to, settle, false)?;
                s.went.extend(w);
                // (a stop halfway forgets little)
                if n % 200 == 199 {
                    self.write(s);
                }
            }
            self.write(s);
        }
        Ok(())
    }

    /// One file moved in, or the one the library already has. None: a kind the library doesn't list (it's kept).
    fn keep_one(
        &self,
        st: &Store,
        copy: &Path,
        from: &Path,
        folder: &Path,
        settle: Duration,
        alone: bool,
    ) -> Result<Option<Went>, String> {
        if let Ok(Some((r, path))) = has(st, from, copy) {
            let _ = std::fs::remove_file(copy);
            return Ok(Some(Went {
                path,
                reference: r.to_string(),
                ..Went::default()
            }));
        }
        let name = copy
            .file_name()
            .map(|n| added::safe_name(&n.to_string_lossy()))
            .unwrap_or_default();
        let written = std::fs::metadata(copy).and_then(|m| m.modified()).ok();
        let (path, _) = added::keep(folder, copy, &name, written, settle)
            .map_err(|e| format!("{name} couldn't be kept: {e}"))?;
        // (its name may have got an ending from what's inside)
        let name = path
            .file_name()
            .map_or(name, |n| n.to_string_lossy().into_owned());
        if added::KINDS.contains(&sources::kind_of_ext(&sources::ext_of(&name))) {
            return Ok(Some(went(path)));
        }
        // no workflow reads this kind of file; sent on purpose, it's listed all the same
        if !alone {
            return Ok(None);
        }
        let found = model::find_path(st, &path.to_string_lossy(), true).map_err(|e| e.message)?;
        Ok(Some(Went {
            reference: text_at(&found, "ref"),
            ..went(path)
        }))
    }

    /// Asks after what's being read, and puts what was sent with it on what has arrived: whether that's all of it.
    fn follow(&self, s: &mut Sent) -> bool {
        let Ok(st) = self.api.store() else {
            return false;
        };
        let given_up = now() - s.at > DAYS_LISTED;
        let nothing = s.with.is_empty();
        let mut changed = false;
        for w in s.went.iter_mut().filter(|w| !w.told).take(AT_ONCE) {
            let Ok(found) = found(&st, w) else { continue };
            let Some(r) = found else {
                if given_up {
                    w.told = true;
                    changed = true;
                }
                continue;
            };
            if w.reference != r.to_string() {
                w.reference = r.to_string();
                changed = true;
            }
            // a recording's notes and collections are the recording's own: they wait until it's been listened to
            let early = matches!(r, Ref::Resource(id) if is_recording(&st, id)) && !given_up;
            if nothing {
                w.told = true;
                changed = true;
                continue;
            }
            if early && w.marked {
                continue;
            }
            let put = put_on(&self.api, &st, r, &s.with, early);
            if let Err(e) = &put {
                logs::warning(&format!(
                    "what was sent with {}: {}",
                    w.path.display(),
                    e.message
                ));
                s.error = format!("What you wrote with it wasn't kept: {}", e.message);
            }
            w.marked = true;
            w.told = !early;
            changed = true;
        }
        let done = s.went.iter().all(|w| w.told);
        if done {
            s.state = State::Done;
            changed = true;
        }
        if changed {
            self.write(s);
        }
        done
    }

    fn write(&self, s: &Sent) {
        if let Err(e) = self.out.put(s) {
            logs::warning(&format!("sent to Fusion: {e}"));
        }
    }

    fn tell(&self, s: &Sent) {
        let name = s.name();
        let title = match s.went.len() {
            0 | 1 => format!("{name} is in Fusion"),
            n => format!("{name}: {n} files are in Fusion"),
        };
        fusion_reads::notify::post(
            &fusion_reads::api::home(&self.api),
            "sent",
            &json!({"title": title, "body": s.error, "link": format!("/send?id={}", s.id), "key": "sent"})
                .to_string(),
        );
    }
}

fn went(path: PathBuf) -> Went {
    Went {
        path,
        ..Went::default()
    }
}

fn now() -> f64 {
    fusion_catalogue::clock::time()
}

fn text_at(v: &Py, k: &str) -> String {
    match v {
        Py::Dict(d) => db::at(d, k).to_str(),
        _ => String::new(),
    }
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn read_link(url: &str) -> Result<fusion_ask::web::Fetched, String> {
    let (ask, on) = LINKS
        .get()
        .ok_or("Chats is off, so Fusion can't read web pages")?;
    on.block_on(added::fetch_link(&ask.web_settings(), url))
}

/// Whether a link's trouble may pass: no network, a site that's down or slow.
fn passing(e: &str) -> bool {
    let e = e.trim_start_matches("The link wasn't added: ");
    e.starts_with("can't find")
        || e.starts_with("can't read")
        || e.starts_with("reading ")
        || e.contains(" answered 5")
        || e.contains(" answered 429")
}

/// The library's file at `from`, unless it isn't what `bytes` holds any more.
fn at(st: &Store, from: &Path, bytes: &Path) -> Option<(Ref, PathBuf)> {
    let mut names = vec![from.to_string_lossy().into_owned()];
    if let Ok(real) = fusion_config::path::resolve(&names[0])
        && real != names[0]
    {
        names.push(real);
    }
    for n in &names {
        if let Ok(v) = model::find_path(st, n, false)
            && (from == bytes || added::same(from, bytes))
            && let Ok(r) = Ref::parse(&text_at(&v, "ref"))
        {
            return Some((r, PathBuf::from(n)));
        }
    }
    None
}

/// The library's file with these bytes: the one at `from`, or another with the same contents. `bytes` is a file here.
fn has(st: &Store, from: &Path, bytes: &Path) -> fusion_config::Result<Option<(Ref, PathBuf)>> {
    if let Some(there) = at(st, from, bytes) {
        return Ok(Some(there));
    }
    let Ok(m) = std::fs::metadata(bytes) else {
        return Ok(None);
    };
    if m.len() == 0 {
        return Ok(None); // (every empty file is the same)
    }
    let Ok(key) = fusion_nodes::replicate::content_key(bytes, Some(m.len())) else {
        return Ok(None);
    };
    if let Some(row) = db::one(
        st,
        "SELECT id, path FROM media WHERE content_key = ? ORDER BY id LIMIT 1",
        &[Py::Str(key.clone())],
    )? {
        return Ok(Some((
            Ref::Media(db::i(db::at(&row, "id")).unwrap_or(0)),
            PathBuf::from(db::at(&row, "path").to_str()),
        )));
    }
    if !fusion_resources::schema::here(st)?.present() {
        return Ok(None);
    }
    for row in db::all(
        st,
        "SELECT id, path, media_id FROM resources WHERE size = ? AND path IS NOT NULL AND state = 'ok' LIMIT 40",
        &[Py::Int(m.len().into())],
    )? {
        let path = PathBuf::from(db::at(&row, "path").to_str());
        if fusion_nodes::replicate::content_key(&path, None).is_ok_and(|k| k == key) {
            let r = match db::i(db::at(&row, "media_id")) {
                Some(m) => Ref::Media(m),
                None => Ref::Resource(db::i(db::at(&row, "id")).unwrap_or(0)),
            };
            return Ok(Some((r, path)));
        }
    }
    Ok(None)
}

/// What the library calls a file that was taken in, once it has it.
fn found(st: &Store, w: &Went) -> fusion_config::Result<Option<Ref>> {
    // (its path first: a document that turned out to be a recording has a new name)
    if let Ok(v) = model::find_path(st, &w.path.to_string_lossy(), false) {
        return Ref::parse(&text_at(&v, "ref")).map(Some);
    }
    // the same recording under another name isn't listed twice: it's the one there was
    if let Ok(Some((r, _))) = has(st, &w.path, &w.path) {
        return Ok(Some(r));
    }
    Ok(None)
}

fn is_recording(st: &Store, id: i64) -> bool {
    db::one(
        st,
        "SELECT kind FROM resources WHERE id = ? AND media_id IS NULL",
        &[Py::Int(id.into())],
    )
    .ok()
    .flatten()
    .is_some_and(|r| sources::is_recording(&db::at(&r, "kind").to_str()))
}

/// Tags, people, the note and the collection put on something. `early`: only the first two, which stay with it.
fn put_on(
    api: &Arc<Api>,
    st: &Store,
    r: Ref,
    with: &With,
    early: bool,
) -> fusion_config::Result<()> {
    let rid = fusion_steps::metadata::resource_of(st, &r.to_string())?;
    if !with.tags.is_empty() {
        let change = MetaChange {
            tag: with.tags.clone(),
            ..MetaChange::default()
        };
        fusion_steps::metadata::change_by_user(api, st, rid, &change)?;
    }
    if !with.people.is_empty() {
        let mut names: Vec<String> = people::of_resource(st, Ref::Resource(rid))?
            .iter()
            .map(|p| text_at(p, "name"))
            .collect();
        let before = names.len();
        for p in &with.people {
            if !names.iter().any(|n| n.to_lowercase() == p.to_lowercase()) {
                names.push(p.clone());
            }
        }
        if names.len() > before {
            people::set(st, Ref::Resource(rid), &names, "you")?;
        }
    }
    if early {
        return Ok(());
    }
    if !with.collection.is_empty() {
        let name = Py::Str(with.collection.clone());
        let cid = match fusion_reads::collect::resolve(st, &name) {
            Ok(id) => id,
            Err(_) => fusion_reads::collect::create(st, &name, "", &Py::None, None, &[])?,
        };
        fusion_resources::read::collect(st, cid, "add", &[r])?;
    }
    if !with.note.is_empty() {
        match r {
            Ref::Media(id) => {
                fusion_reads::metadata::add_note(st, id, &with.note, None, None, None)?;
            }
            Ref::Resource(id) => fusion_reads::pages::add_note(st, &format!("x{id}"), &with.note)?,
        }
    }
    Ok(())
}

/// The people, tags and collections there are, the last used first.
fn choices(st: &Store) -> fusion_config::Result<Choices> {
    let names = |sql: &str| -> fusion_config::Result<Vec<String>> {
        Ok(db::all(st, sql, &[])?
            .iter()
            .map(|r| db::at(r, "name").to_str())
            .filter(|n| !n.trim().is_empty())
            .collect())
    };
    let here = fusion_resources::schema::here(st)?;
    let people = if here.has(7) {
        "SELECT v.name FROM voices v LEFT JOIN (SELECT voice_id, MAX(at) AS at FROM resource_people GROUP BY voice_id) p \
         ON p.voice_id = v.id WHERE COALESCE(v.auto, 0) = 0 \
         ORDER BY COALESCE(p.at, 0) DESC, v.updated DESC, v.name COLLATE NOCASE LIMIT 2000"
    } else {
        "SELECT name FROM voices WHERE COALESCE(auto, 0) = 0 ORDER BY updated DESC, name COLLATE NOCASE LIMIT 2000"
    };
    let tags = md::all_tags(st, "", 1000)?["tags"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|t| t["tag"].as_str().map(str::to_string))
        .collect();
    Ok(Choices {
        people: names(people)?,
        tags,
        collections: names(
            "SELECT name FROM collections ORDER BY updated DESC, name COLLATE NOCASE LIMIT 1000",
        )?,
    })
}

/// The same for the browser extension (`browsers.rs`), which has no page of its own here.
pub fn choices_now() -> Result<Choices, String> {
    let api = API.get().ok_or("Fusion is still starting.")?;
    api.store()
        .and_then(|st| choices(&st))
        .map_err(|e| e.message)
}

/// A page for a thing in the library.
fn href(reference: &str) -> Option<String> {
    match Ref::parse(reference).ok()? {
        Ref::Media(id) => Some(format!("/file/{id}")),
        Ref::Resource(id) => Some(format!("/resource/x{id}")),
    }
}

/// One sent thing as its page and the list show it.
fn view(s: &Sent) -> Value {
    let items: Vec<Value> = s
        .went
        .iter()
        .take(50)
        .map(|w| {
            json!({"name": w.path.file_name().map(|n| n.to_string_lossy()), "ref": w.reference,
                   "href": href(&w.reference)})
        })
        .collect();
    json!({
        "id": s.id, "name": s.name(), "at": s.at, "by": s.by, "state": s.state, "hold": s.hold, "error": s.error,
        "url": s.url, "text": s.text.chars().take(2000).collect::<String>(),
        "files": s.files.iter().map(|f| json!({"name": f.name, "folder": f.folder})).collect::<Vec<_>>(),
        "note": s.with.note, "people": s.with.people, "tags": s.with.tags, "collection": s.with.collection,
        "items": items, "total": s.went.len(), "ready": s.went.iter().filter(|w| !w.reference.is_empty()).count(),
    })
}

/// Whether the library has any file of this one's size.
fn as_big(st: &Store, path: &Path) -> fusion_config::Result<bool> {
    let Ok(m) = std::fs::metadata(path) else {
        return Ok(false);
    };
    let size = [Py::Int(m.len().into())];
    if db::one(st, "SELECT id FROM media WHERE size = ? LIMIT 1", &size)?.is_some() {
        return Ok(true);
    }
    Ok(fusion_resources::schema::here(st)?.present()
        && db::one(st, "SELECT id FROM resources WHERE size = ? LIMIT 1", &size)?.is_some())
}

/// What the library knows about a file, for one line under it: None when it doesn't have it.
fn known(st: &Store, path: &Path) -> fusion_config::Result<Option<Value>> {
    // Finder asks this of every file it shows, so one is only read when something here is as big as it.
    let found = match at(st, path, path) {
        None if as_big(st, path)? => has(st, path, path)?,
        found => found,
    };
    let Some((r, kept)) = found else {
        return Ok(None);
    };
    let row = match r {
        Ref::Media(id) => db::one(
            st,
            "SELECT COALESCE(r.title, m.name) AS title, m.first_seen AS added, r.id AS rid, r.kind, \
             CASE WHEN m.has_video = 1 THEN 'video' ELSE 'audio' END AS sound \
             FROM media m LEFT JOIN resources r ON r.media_id = m.id WHERE m.id = ?",
            &[Py::Int(id.into())],
        ),
        Ref::Resource(id) => db::one(
            st,
            "SELECT COALESCE(title, name) AS title, first_seen AS added, id AS rid, kind, kind AS sound \
             FROM resources WHERE id = ?",
            &[Py::Int(id.into())],
        ),
    }?
    .unwrap_or_default();
    let mut who: Vec<String> = people::of_resource(st, r)?
        .iter()
        .map(|p| text_at(p, "name"))
        .collect();
    if let Ref::Media(id) = r {
        for v in db::all(
            st,
            "SELECT DISTINCT v.name FROM speakers s JOIN voices v ON v.id = s.voice_id \
             WHERE s.media_id = ? AND COALESCE(v.auto, 0) = 0 ORDER BY v.name COLLATE NOCASE",
            &[Py::Int(id.into())],
        )? {
            let n = db::at(&v, "name").to_str();
            if !who.contains(&n) {
                who.push(n);
            }
        }
    }
    let tags = match db::i(db::at(&row, "rid")) {
        Some(rid) => md::of(st, rid)?["tags"].clone(),
        None => json!([]),
    };
    let kind = match db::at(&row, "kind") {
        Py::None => db::at(&row, "sound").to_str(),
        k => k.to_str(),
    };
    let reference = r.to_string();
    Ok(Some(json!({
        "ref": reference, "href": href(&reference), "title": db::at(&row, "title").to_str(), "kind": kind,
        "added": fusion_reads::py::number(db::at(&row, "added")), "people": who, "tags": tags,
        "same": kept != path,
    })))
}

/// `/api/sent…` and `/api/known` (`fusion_reads::api::Extra`).
pub fn route(api: &Arc<Api>, route: &str, req: &Request) -> Option<fusion_config::Result<Reply>> {
    ROUTES.contains(&route).then(|| answer(api, route, req))
}

fn no(message: impl Into<String>) -> PyError {
    db::value_error(message.into())
}

fn body(req: &Request) -> fusion_config::Result<Value> {
    if req.body.is_empty() {
        return Ok(json!({}));
    }
    serde_json::from_slice(&req.body).map_err(|e| no(format!("the body isn't JSON: {e}")))
}

/// What goes with something, as a page sends it.
fn with_of(v: &Value) -> fusion_config::Result<With> {
    serde_json::from_value(json!({
        "note": v.get("note").cloned().unwrap_or(json!("")),
        "people": v.get("people").cloned().unwrap_or(json!([])),
        "tags": v.get("tags").cloned().unwrap_or(json!([])),
        "collection": v.get("collection").cloned().unwrap_or(json!("")),
    }))
    .map(|w: With| w.clean())
    .map_err(|_| no("note and collection are text; people and tags are lists of names"))
}

fn answer(api: &Arc<Api>, route: &str, req: &Request) -> fusion_config::Result<Reply> {
    let out = Outbox::of(&fusion_reads::api::home(api));
    let gone = || PyError::new("LookupError", "That isn't in what you sent any more.");
    let v = match route {
        "GET /api/sent" => {
            let all = out.list();
            let count = |f: &dyn Fn(&Sent) -> bool| all.iter().filter(|s| f(s)).count();
            json!({
                "sent": all.iter().take(50).map(view).collect::<Vec<_>>(),
                "waiting": count(&|s| s.state == State::Waiting && !s.hold), "hold": count(&|s| s.hold),
            })
        }
        "POST /api/sent" => {
            let b = body(req)?;
            let text = |k: &str| {
                b.get(k)
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .trim()
                    .to_string()
            };
            let mut s = Sent::from("web");
            s.url = text("url");
            if !s.url.is_empty() && !s.url.contains("://") {
                s.url = format!("https://{}", s.url);
            }
            if !s.url.is_empty() && !s.url.starts_with("http://") && !s.url.starts_with("https://")
            {
                return Err(no("Only links to web pages (http or https) can be sent."));
            }
            s.text = text("text");
            s.title = text("title");
            s.with = with_of(&b)?;
            let id = out.send(s, &[]).map_err(no)?;
            out.get(&id).map(|s| view(&s)).ok_or_else(gone)?
        }
        "GET /api/sent/choices" => {
            let c = choices(&*api.store()?)?;
            let _ = out.dir().is_dir().then(|| out.put_choices(&c));
            json!(c)
        }
        "GET /api/sent/menus" => crate::menus::view(),
        "PUT /api/sent/menus" => {
            let on = body(req)?["on"]
                .as_bool()
                .ok_or_else(|| no("on: true or false"))?;
            crate::menus::turn(on).map_err(no)?;
            crate::menus::view()
        }
        "GET /api/sent/{id}" => out
            .get(req.param("id"))
            .map(|s| view(&s))
            .ok_or_else(gone)?,
        "POST /api/sent/{id}" => {
            let with = with_of(&body(req)?)?;
            let _g = changing();
            let mut s = out.get(req.param("id")).ok_or_else(gone)?;
            s.with = with;
            s.hold = false;
            if matches!(s.state, State::Reading | State::Done) {
                // it's in already: this goes on it too
                s.state = State::Reading;
                s.went
                    .iter_mut()
                    .for_each(|w| (w.marked, w.told) = (false, false));
            }
            out.put(&s)
                .map_err(|e| no(format!("It wasn't kept: {e}")))?;
            TOLD.fetch_add(1, Ordering::Relaxed);
            view(&s)
        }
        "DELETE /api/sent/{id}" => {
            let _g = changing();
            let s = out.get(req.param("id")).ok_or_else(gone)?;
            out.remove(&s.id)
                .map_err(|e| no(format!("It's still there: {e}")))?;
            json!({"gone": s.id, "kept": s.state != State::Waiting})
        }
        _ => {
            let st = api.store()?;
            let mut files = Vec::new();
            for (_, p) in req.query.iter().filter(|(k, _)| k == "path").take(200) {
                let path = Path::new(p);
                let found = if path.is_absolute() && path.is_file() {
                    known(&st, path)?
                } else {
                    None
                };
                files.push(json!({"path": p, "known": found}));
            }
            if files.is_empty() {
                return Err(no("path: a file's full path"));
            }
            json!({"files": files})
        }
    };
    Ok(crate::dictionary::answer(&v))
}
