//! `/api/my-notes…` and the pages' saves and versions (ADR-198), behind the API's guard as every route is.
//!
//! - `GET /api/my-notes` (`under=x12`): the tree a level at a time, with the starred, the recent and how many there are.
//! - `POST /api/my-notes` `{title?, text?, parent?, template?, icon?, canvas?}`; `POST /api/my-notes/today`.
//! - `GET /api/my-notes/find?q=`, `GET /api/my-notes/templates`, `GET /api/my-notes/trash`.
//! - `GET|PATCH|DELETE /api/my-notes/{ref}`: `{title, parent, before, icon, starred, template}`; to the trash, or for
//!   good with `for_good=1`.
//! - `POST /api/my-notes/{ref}/copy`, `…/restore` (out of the trash), `…/add` (`{text}`), `…/leave` (a new note
//!   left empty goes).
//! - `POST /api/my-notes/{ref}/words` `{find, with, every?}` changes some of its words, `{text}` all of them.
//! - `GET /api/my-notes/{ref}/markdown`, `GET /api/my-notes/{ref}/download` (`under=1`: with what's under it).
//! - `GET|PUT /api/pages/{target}`: a page opened and saved; `GET /api/pages/{target}/versions`, one of them, and
//!   `POST …/versions/{id}/restore`.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use fusion_catalogue::Store;
use fusion_config::Result;
use fusion_reads::api::{Api, Reply, Request};
use fusion_reads::db;
use fusion_reads::py::s;
use fusion_resources::model::py_of_json;
use pycompat::Py;
use serde_json::{Map, Value, json};

use crate::files::{self, New};
use crate::save::{self, Sent};
use crate::templates;
use crate::tree::{self, Note};
use crate::words::{self, Swap};

pub const ROUTES: [&str; 23] = [
    "GET /api/my-notes",
    "POST /api/my-notes",
    "POST /api/my-notes/today",
    "GET /api/my-notes/find",
    "GET /api/my-notes/all",
    "GET /api/my-notes/days",
    "GET /api/my-notes/templates",
    "GET /api/my-notes/trash",
    "DELETE /api/my-notes/trash",
    "GET /api/my-notes/{ref}",
    "PATCH /api/my-notes/{ref}",
    "DELETE /api/my-notes/{ref}",
    "POST /api/my-notes/{ref}/copy",
    "POST /api/my-notes/{ref}/restore",
    "POST /api/my-notes/{ref}/add",
    "POST /api/my-notes/{ref}/words",
    "POST /api/my-notes/{ref}/leave",
    "GET /api/my-notes/{ref}/markdown",
    "GET /api/my-notes/{ref}/download",
    "GET /api/pages/{target}/versions",
    "GET /api/pages/{target}/versions/{id}",
    "POST /api/pages/{target}/versions/{id}/restore",
    "PUT /api/pages/{target}",
];

/// The folder of added files watched, once there's a note in it.
pub type Watch = fn(&Arc<Api>);
static WATCH: OnceLock<Watch> = OnceLock::new();
static WATCHED: OnceLock<()> = OnceLock::new();

/// Who sees to it that the library reads the folder notes are in (the app, whose folder it is).
pub fn watch_with(f: Watch) {
    WATCH.get_or_init(|| f);
}

/// Files are written, moved and deleted one note at a time.
static FILES: Mutex<()> = Mutex::new(());
fn files_held() -> MutexGuard<'static, ()> {
    FILES.lock().unwrap_or_else(|e| e.into_inner())
}

/// A route of these, answered; None for any other (`fusion_reads::api::Extra`).
pub fn route(api: &Arc<Api>, route: &str, req: &Request) -> Option<Result<Reply>> {
    if route == "GET /api/pages/{target}" {
        return Some(open(api, req.param("target")));
    }
    ROUTES.contains(&route).then(|| answer(api, route, req))
}

fn tell(api: &Api, v: Value) {
    api.publish(&py_of_json(&v));
}

fn changed(api: &Api) {
    tell(api, json!({"type": "my-notes"}));
}

fn home(api: &Api) -> PathBuf {
    fusion_reads::api::home(api)
}

fn body(req: &Request) -> Result<Map<String, Value>> {
    if req.body.is_empty() {
        return Ok(Map::new());
    }
    match serde_json::from_slice(&req.body) {
        Ok(Value::Object(m)) => Ok(m),
        _ => Err(db::value_error("the body is a JSON object")),
    }
}

fn word<'a>(b: &'a Map<String, Value>, k: &str) -> &'a str {
    b.get(k).and_then(Value::as_str).unwrap_or_default()
}

fn all(v: &[Note]) -> Vec<Value> {
    v.iter().map(Note::json).collect()
}

/// A file's writer in the background: each page's file a moment after the writing stops.
pub fn start(api: &Arc<Api>) {
    follow(api);
    let api = api.clone();
    let started = std::thread::Builder::new()
        .name("my notes".into())
        .spawn(move || {
            let mut n = 0u64;
            loop {
                std::thread::sleep(std::time::Duration::from_secs(10));
                write(&api, false);
                // (an hour)
                if n % 360 == 30 {
                    empty_old(&api);
                }
                n = n.wrapping_add(1);
            }
        });
    if let Err(e) = started {
        eprintln!("fusion: notes: {e}");
    }
}

static APP: OnceLock<Arc<Api>> = OnceLock::new();

/// A note's file given another name in Files is the note given another title.
pub fn follow(api: &Arc<Api>) {
    if APP.set(api.clone()).is_ok() {
        fusion_files::change::on_move(|_, _, to| {
            if let Some(api) = APP.get()
                && let Err(e) = renamed(api, to)
            {
                eprintln!("fusion: a note's title: {}", e.message);
            }
        });
    }
}

fn renamed(api: &Arc<Api>, to: &std::path::Path) -> Result<()> {
    let stem = to.file_stem().unwrap_or_default().to_string_lossy();
    if to.extension().is_none_or(|e| e != "md") {
        return Ok(());
    }
    let st = api.store()?;
    // (one coming out of the trash keeps its title, whatever its file is called now)
    let Some(n) = tree::by_path(&st, to)?.filter(|n| n.trashed.is_none()) else {
        return Ok(());
    };
    if files::safe(&n.title) != stem {
        rename(api, &st, &n, &stem)?;
        changed(api);
    }
    Ok(())
}

/// Pages newer than their files, written now (`at_once`: also those being written in this moment).
pub fn write(api: &Arc<Api>, at_once: bool) {
    let done = api.store().and_then(|st| {
        let _one = files_held();
        files::write_all(&st, &home(api), at_once)
    });
    match done {
        Ok(d) if !d.is_empty() => changed(api),
        Ok(_) => {}
        Err(e) => eprintln!("fusion: notes: {}", e.message),
    }
}

/// What's been in the trash this long is deleted.
const KEPT: f64 = 30.0 * 86_400.0;

fn empty_old(api: &Arc<Api>) {
    let done = api.store().and_then(|st| {
        let _one = files_held();
        let old = fusion_catalogue::clock::time() - KEPT;
        let mut n = 0;
        for x in tree::trash(&st)? {
            if x.trashed.is_some_and(|t| t < old) {
                n += files::delete(&st, &x)?;
            }
        }
        Ok(n)
    });
    match done {
        Ok(0) => {}
        Ok(_) => changed(api),
        Err(e) => eprintln!("fusion: notes in the trash: {}", e.message),
    }
}

fn answer(api: &Arc<Api>, route: &str, req: &Request) -> Result<Reply> {
    let st = api.store()?;
    let which = req.param("ref");
    if route.contains("/api/my-notes") {
        tree::settle(&st)?;
    }
    let out = match route {
        "GET /api/my-notes" => match req.q_given("under") {
            Some(u) => {
                let n = tree::get(&st, u)?;
                json!({"notes": all(&tree::under(&st, Some(n.id))?)})
            }
            None => json!({
                "notes": all(&tree::under(&st, None)?), "starred": all(&tree::starred(&st)?),
                "recent": all(&tree::recent(&st, 12)?), "count": tree::count(&st)?,
            }),
        },
        "POST /api/my-notes" => make(api, &st, &body(req)?)?,
        "POST /api/my-notes/today" => today(api, &st, word(&body(req)?, "day"))?,
        "GET /api/my-notes/all" => every(&st, req)?,
        "GET /api/my-notes/days" => {
            let (from, to) = (
                req.q("from").unwrap_or_default(),
                req.q("to").unwrap_or_default(),
            );
            if !is_day(from) || !is_day(to) {
                return Err(db::value_error("from and to: days, such as 2026-12-29"));
            }
            json!({"notes": all(&tree::days(&st, from, to)?)})
        }
        "GET /api/my-notes/find" => {
            let mut items = Vec::new();
            for n in tree::named(&st, req.q("q").unwrap_or_default(), 20)? {
                let place: Vec<String> =
                    tree::above(&st, &n)?.into_iter().map(|x| x.title).collect();
                let mut v = n.json();
                v["where"] = json!(place.join(" › "));
                items.push(v);
            }
            json!({"items": items})
        }
        "GET /api/my-notes/templates" => json!({
            "own": all(&tree::templates(&st)?),
            "built_in": templates::ALL.iter().map(|t| json!({"id": t.id, "title": t.title, "icon": t.icon, "about": t.about, "text": t.text})).collect::<Vec<_>>(),
        }),
        "GET /api/my-notes/trash" => json!({"notes": all(&tree::trash(&st)?)}),
        "DELETE /api/my-notes/trash" => {
            let _one = files_held();
            let mut n = 0;
            for x in tree::trash(&st)? {
                n += files::delete(&st, &x)?;
            }
            changed(api);
            json!({"deleted": n})
        }
        "GET /api/my-notes/{ref}" => about(&st, &tree::get(&st, which)?)?,
        "PATCH /api/my-notes/{ref}" => change(api, &st, &tree::get(&st, which)?, &body(req)?)?,
        "DELETE /api/my-notes/{ref}" => {
            let n = tree::get(&st, which)?;
            let _one = files_held();
            let gone = if req.q("for_good") == Some("1") {
                if n.trashed.is_none() {
                    return Err(db::value_error(
                        "Move the note to the trash first. It can be deleted for good from there.",
                    ));
                }
                files::delete(&st, &n)?
            } else if n.trashed.is_some() {
                0
            } else {
                files::put_away(&st, &fusion_files::roots::roots(api, &st)?, &home(api), &n)?
            };
            changed(api);
            json!({"ref": n.name(), "title": n.title, "notes": gone})
        }
        "POST /api/my-notes/{ref}/copy"
        | "POST /api/my-notes/{ref}/restore"
        | "POST /api/my-notes/{ref}/add"
        | "POST /api/my-notes/{ref}/leave" => act(
            api,
            &st,
            &tree::get(&st, which)?,
            route.rsplit('/').next().unwrap_or_default(),
            &body(req)?,
        )?,
        "POST /api/my-notes/{ref}/words" => {
            reworded(api, &st, &tree::get(&st, which)?, &body(req)?)?
        }
        "GET /api/my-notes/{ref}/markdown" => {
            let n = tree::get(&st, which)?;
            json!({"ref": n.name(), "title": n.title, "markdown": files::markdown(&st, &home(api), &n)?})
        }
        "GET /api/my-notes/{ref}/download" => {
            let n = tree::get(&st, which)?;
            let (name, mime, body) =
                files::export(&st, &home(api), &n, req.q("under") == Some("1"))?;
            let plain: String = name
                .chars()
                .map(|c| {
                    if c.is_ascii() && !c.is_control() && !"\"\\".contains(c) {
                        c
                    } else {
                        '_'
                    }
                })
                .collect();
            return Ok(Reply::Raw {
                status: 200,
                headers: vec![
                    ("Content-Type".into(), mime.into()),
                    (
                        "Content-Disposition".into(),
                        format!(
                            "attachment; filename=\"{plain}\"; filename*=UTF-8''{}",
                            db::quote(&name)
                        ),
                    ),
                ],
                body,
            });
        }
        "PUT /api/pages/{target}" => return keep(api, &st, req.param("target"), body(req)?),
        "GET /api/pages/{target}/versions" => save::versions(&st, req.param("target"))?,
        "GET /api/pages/{target}/versions/{id}" => {
            save::read(&st, req.param("target"), req.int_param("id")?)?
        }
        "POST /api/pages/{target}/versions/{id}/restore" => {
            let target = req.param("target");
            save::restore(&st, target, req.int_param("id")?)?;
            if let Some(n) = tree::find(&st, target)? {
                // (words written anew are only in the file till someone opens them: the page has them again)
                if n.sha.is_empty() && n.resource.is_some() {
                    files::hold(&st, &n)?;
                }
                called(&st, &n)?;
                changed(api);
            }
            tell(
                api,
                json!({"type": "page", "target": target, "reopen": true}),
            );
            json!({"target": target})
        }
        _ => return Ok(Reply::Original),
    };
    Ok(Reply::ok(py_of_json(&out)))
}

/// A page as the editor opens it. A note's whose words are only in its file so far comes with them as Markdown.
fn open(api: &Arc<Api>, target: &str) -> Result<Reply> {
    let st = api.store()?;
    let note = tree::find(&st, target)?;
    let begin = match &note {
        Some(n) if n.trashed.is_none() => {
            let _one = files_held();
            files::to_open(&st, &home(api), n)?
        }
        _ => None,
    };
    let mut page = fusion_reads::pages::get(&st, target)?;
    if let Py::Dict(d) = &mut page {
        if let Some(n) = &note {
            db::set(d, "note", Py::Bool(true));
            db::set(d, "trashed", Py::Bool(n.trashed.is_some()));
        }
        if let Some((words, sha)) = begin {
            db::set(d, "markdown", s(words));
            db::set(d, "sha", s(sha));
        }
    }
    Ok(Reply::ok(page))
}

/// A page saved. What others wrote in it meanwhile comes back with the answer.
fn keep(api: &Arc<Api>, st: &Arc<Store>, target: &str, b: Map<String, Value>) -> Result<Reply> {
    let given = |k: &str| b.get(k).filter(|v| !v.is_null()).map(py_of_json);
    let state = match b.get("state") {
        None | Some(Value::Null) => None,
        Some(Value::String(t)) => Some(save::decode(t)?),
        Some(_) => return Err(db::value_error("state: the page's Yjs state, base64")),
    };
    let note = tree::find(st, target)?;
    if note.as_ref().is_some_and(|n| n.trashed.is_some()) {
        return Err(db::value_error(
            "This note is in the trash. Put it back to change it.",
        ));
    }
    let title = note.as_ref().map(|n| n.title.clone());
    let sent = Sent {
        state,
        ch: fusion_reads::pages::Changes {
            state: None,
            text: given("text"),
            title: given("title"),
            mode: given("mode"),
            links: given("links"),
        },
        doc_id: word(&b, "doc_id").to_string(),
    };
    let again = match save::save(st, target, sent) {
        Err(e) if e.message == save::REOPEN => {
            return Ok(Reply::Json {
                status: 409,
                body: py_of_json(&json!({"error": save::REOPEN, "reopen": true})),
            });
        }
        r => r?,
    };
    if let Some(n) = &note {
        files::taken(st, n, word(&b, "sha"))?;
        let n = tree::get(st, target)?;
        if Some(&n.title) != title.as_ref() {
            called(st, &n)?;
            changed(api);
        }
    }
    tell(
        api,
        json!({"type": "page", "target": target, "by": word(&b, "by")}),
    );
    let mut out = json!({"target": target, "saved": true});
    if let Some(state) = again {
        out["state"] = json!(save::encode(&state));
    }
    Ok(Reply::ok(py_of_json(&out)))
}

/// The note's file is called what its page is.
fn called(st: &Arc<Store>, n: &Note) -> Result<()> {
    match n.resource {
        Some(id) => files::tell(st, id, &n.title, n.created),
        None => Ok(()),
    }
}

fn parent(st: &Store, b: &Map<String, Value>) -> Result<Option<i64>> {
    match word(b, "parent") {
        "" => Ok(None),
        p => {
            let n = tree::get(st, p)?;
            if n.trashed.is_some() {
                return Err(db::value_error(format!(
                    "“{}” is in the trash. Put it back first.",
                    n.title
                )));
            }
            Ok(Some(n.id))
        }
    }
}

fn icon(t: &str) -> String {
    t.trim().chars().take(12).collect()
}

fn made(api: &Arc<Api>, st: &Arc<Store>, n: &New) -> Result<Note> {
    fusion_reads::budget::check_api(api, n.text.len() as u64)?;
    let note = {
        let _one = files_held();
        files::create(st, &home(api), n)?
    };
    // the library reads the folder from the first note on
    if let Some(f) = WATCH.get()
        && WATCHED.set(()).is_ok()
    {
        f(api);
    }
    changed(api);
    Ok(note)
}

fn make(api: &Arc<Api>, st: &Arc<Store>, b: &Map<String, Value>) -> Result<Value> {
    let under = parent(st, b)?;
    let (title, look) = (word(b, "title"), icon(word(b, "icon")));
    let from = word(b, "template");
    if let Some(t) = templates::of(from) {
        let n = made(
            api,
            st,
            &New {
                title,
                text: t.text,
                parent: under,
                icon: if look.is_empty() { t.icon } else { &look },
                day: None,
            },
        )?;
        return Ok(n.json());
    }
    if !from.is_empty() {
        let t = tree::get(st, from)?;
        let n = copy(api, st, &t, title, under)?;
        return Ok(n.json());
    }
    let n = made(
        api,
        st,
        &New {
            title,
            text: word(b, "text"),
            parent: under,
            icon: &look,
            day: None,
        },
    )?;
    if b.get("canvas").and_then(Value::as_bool) == Some(true) {
        fusion_reads::pages::put(
            st,
            &n.name(),
            &fusion_reads::pages::Changes {
                state: None,
                text: None,
                title: None,
                mode: Some(s("edgeless")),
                links: None,
            },
        )?;
    }
    Ok(n.json())
}

/// A note like another: its words, its icon; not what's under it.
fn copy(
    api: &Arc<Api>,
    st: &Arc<Store>,
    of: &Note,
    title: &str,
    under: Option<i64>,
) -> Result<Note> {
    let page = match of.resource {
        Some(r) if !of.sha.is_empty() => save::now(st, &format!("x{r}"))?,
        _ => None,
    };
    let text = files::markdown(st, &home(api), of)?;
    let n = made(
        api,
        st,
        &New {
            title,
            text: &text,
            parent: under,
            icon: &of.icon,
            day: None,
        },
    )?;
    // the page itself comes along, so tables and drawings are as they were
    if let (Some(p), Some(r)) = (page, n.resource)
        && !p.state.is_empty()
    {
        let target = format!("x{r}");
        let state = crate::ydoc::titled(&p.state, title)?;
        save::become_(st, &target, &state, title, &p.text)?;
        db::exec(
            st,
            "INSERT OR IGNORE INTO page_links(target, ref, how) SELECT ?, ref, how FROM page_links WHERE target = ?",
            &[s(target.clone()), s(of.name())],
        )?;
        db::commit(st)?;
        files::hold(st, &tree::get(st, &target)?)?;
    }
    tree::get(st, &n.name())
}

/// All the notes in one list, narrowed and in the order asked for: a page of them, each with where it is and its tags.
fn every(st: &Arc<Store>, req: &Request) -> Result<Value> {
    let said = |k: &str| req.q(k).unwrap_or_default().trim().to_string();
    let sort = said("sort");
    if !["", "changed", "created", "title"].contains(&sort.as_str()) {
        return Err(db::value_error("sort: changed, created or title"));
    }
    let collection = said("collection");
    let w = tree::Wanted {
        q: said("q"),
        tag: said("tag"),
        collection: if collection.is_empty() {
            None
        } else {
            Some(
                collection
                    .parse()
                    .map_err(|_| db::value_error("collection: its number"))?,
            )
        },
        app: said("app"),
        starred: said("starred") == "1",
        sort,
        back: said("back") == "1",
        from: req.int_query("offset", 0)?,
        most: req.int_query("limit", 100)?,
    };
    let (notes, total) = tree::listed(st, &w)?;
    let mut items = Vec::new();
    for n in &notes {
        let mut v = n.json();
        let place: Vec<String> = tree::above(st, n)?.into_iter().map(|x| x.title).collect();
        v["where"] = json!(place.join(" › "));
        v["created"] = json!(n.created);
        v["tags"] = json!(tree::tags(st, n)?);
        items.push(v);
    }
    let mut out = json!({"notes": items, "total": total});
    if w.from == 0 {
        out["kinds"] = tree::kinds(st)?;
    }
    Ok(out)
}

/// `2026-12-29`, a day there is.
fn is_day(t: &str) -> bool {
    let p: Vec<u32> = t.split('-').filter_map(|x| x.parse().ok()).collect();
    let [y, m, d] = p.as_slice() else {
        return false;
    };
    let long = match m {
        2 if y % 4 == 0 && (y % 100 != 0 || y % 400 == 0) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    };
    t.len() == 10 && (1..=12).contains(m) && (1..=long).contains(d)
}

/// A day's note (today's, when no day is said), made the first time it's asked for.
fn today(api: &Arc<Api>, st: &Arc<Store>, day: &str) -> Result<Value> {
    tree::ensure(st)?;
    let day = match day {
        "" => fusion_reads::ai::local_date(fusion_catalogue::clock::time(), false)?,
        d if is_day(d) => d.to_string(),
        _ => return Err(db::value_error("day: such as 2026-12-29")),
    };
    if let Some(r) = db::one(
        st,
        "SELECT id FROM note_tree WHERE day = ?",
        &[s(day.clone())],
    )? && let Some(n) = db::i(db::at(&r, "id"))
        .map(|id| tree::by_id(st, id))
        .transpose()?
        .flatten()
    {
        if n.trashed.is_none() {
            return Ok(n.json());
        }
        // (yesterday's trash doesn't keep today from having a note)
        tree::set(st, n.id, "day", Py::None)?;
    }
    let title = said(&day);
    let days = tree::folder(st, "own:days", "Daily notes", "📅")?;
    let own = tree::templates(st)?
        .into_iter()
        .find(|t| t.template == "day");
    let n = match own {
        Some(t) => copy(api, st, &t, &title, Some(days))?,
        None => made(
            api,
            st,
            &New {
                title: &title,
                text: "",
                parent: Some(days),
                icon: "",
                day: None,
            },
        )?,
    };
    tree::set(st, n.id, "day", s(day))?;
    changed(api);
    Ok(tree::get(st, &n.name())?.json())
}

/// `2026-12-29` as `29 December 2026`.
fn said(day: &str) -> String {
    const MONTHS: [&str; 12] = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    let p: Vec<usize> = day.split('-').filter_map(|x| x.parse().ok()).collect();
    match p.as_slice() {
        [y, m, d] if (1..=12).contains(m) => format!("{d} {} {y}", MONTHS[m - 1]),
        _ => day.to_string(),
    }
}

/// A note among the others, for the top of its page.
fn about(st: &Arc<Store>, n: &Note) -> Result<Value> {
    let mut v = n.json();
    v["above"] = json!(all(&tree::above(st, n)?));
    v["inside"] = json!(all(&tree::under(st, Some(n.id))?));
    v["created"] = json!(n.created);
    v["path"] = json!(n.path);
    Ok(v)
}

fn change(api: &Arc<Api>, st: &Arc<Store>, n: &Note, b: &Map<String, Value>) -> Result<Value> {
    if n.trashed.is_some() {
        return Err(db::value_error(
            "This note is in the trash. Put it back to change it.",
        ));
    }
    if let Some(t) = b.get("title") {
        let t = t.as_str().unwrap_or_default();
        let t = t.split_whitespace().collect::<Vec<_>>().join(" ");
        let t: String = t.chars().take(300).collect();
        rename(api, st, n, &t)?;
    }
    if b.contains_key("parent") || b.contains_key("before") {
        let next = match word(b, "before") {
            "" => None,
            x => Some(tree::get(st, x)?),
        };
        let up = if b.contains_key("parent") {
            parent(st, b)?
        } else {
            next.as_ref().and_then(|x| x.parent)
        };
        tree::put(st, n, up, next.as_ref())?;
    }
    if let Some(v) = b.get("icon") {
        let t = icon(v.as_str().unwrap_or_default());
        tree::set(st, n.id, "icon", if t.is_empty() { Py::None } else { s(t) })?;
    }
    if let Some(v) = b.get("starred") {
        let on = v.as_bool() == Some(true);
        let at = Py::Float(fusion_catalogue::clock::time());
        tree::set(st, n.id, "starred", if on { at } else { Py::None })?;
    }
    if let Some(v) = b.get("template") {
        let v = v.as_str().unwrap_or_default();
        if !["", "page", "day"].contains(&v) {
            return Err(db::value_error("template: page, day, or nothing"));
        }
        if n.resource.is_none() {
            return Err(db::value_error("A folder can't be a template."));
        }
        if v == "day" {
            db::exec(
                st,
                "UPDATE note_tree SET template = 'page' WHERE template = 'day'",
                &[],
            )?;
        }
        tree::set(
            st,
            n.id,
            "template",
            if v.is_empty() { Py::None } else { s(v) },
        )?;
    }
    changed(api);
    about(st, &tree::get(st, &n.name())?)
}

/// A new title: in the page (an open one takes it in), or in the file while only that has the words.
fn rename(api: &Arc<Api>, st: &Arc<Store>, n: &Note, title: &str) -> Result<()> {
    let Some(r) = n.resource else {
        return tree::set(st, n.id, "title", s(title));
    };
    let target = format!("x{r}");
    if n.sha.is_empty() {
        let shown = if title.is_empty() {
            tree::UNTITLED
        } else {
            title
        };
        let _one = files_held();
        return files::rename(st, n, shown);
    }
    st.with(|c| {
        let rows = c.all(
            "SELECT state FROM pages WHERE target = ?",
            &[s(target.clone())],
        )?;
        let Some(Py::Bytes(state)) = rows.first().and_then(|r| r.values.first()) else {
            return Ok(());
        };
        let new = crate::ydoc::titled(state, title)?;
        c.execute(
            "UPDATE pages SET state = ?, title = ?, updated = ? WHERE target = ?",
            &[
                Py::Bytes(new),
                s(title),
                Py::Float(fusion_catalogue::clock::time()),
                s(target.clone()),
            ],
        )?;
        c.commit()
    })?;
    called(st, &tree::get(st, &target)?)?;
    tell(api, json!({"type": "page", "target": target}));
    Ok(())
}

/// Some of a note's words changed for others, or all of them written anew.
fn reworded(api: &Arc<Api>, st: &Arc<Store>, n: &Note, b: &Map<String, Value>) -> Result<Value> {
    if n.resource.is_none() || n.trashed.is_some() {
        return Err(db::value_error(
            "Words can be changed in a note that isn't in the trash.",
        ));
    }
    let roots = fusion_files::roots::roots(api, st)?;
    let _one = files_held();
    let (times, kept, anew) = match b.get("text").and_then(Value::as_str) {
        Some(_) if b.contains_key("find") => {
            return Err(db::value_error(
                "Give find and with to change some words, or text to write the whole note anew. Not both.",
            ));
        }
        Some(text) => {
            fusion_reads::budget::check_api(api, text.len() as u64)?;
            (1, words::anew(st, &home(api), &roots, n, text)?, true)
        }
        None => {
            let Some(with) = b.get("with").and_then(Value::as_str) else {
                return Err(db::value_error(
                    "with: the words to put there (empty takes them out)",
                ));
            };
            let w = Swap {
                find: word(b, "find"),
                with,
                every: b.get("every").and_then(Value::as_bool) == Some(true),
            };
            let (times, kept) = words::swap(st, &home(api), &roots, n, &w)?;
            (times, kept, false)
        }
    };
    // (an editor that has the page open takes some words in; written anew, it opens again)
    let reopen = anew || kept.name() == "file";
    tell(
        api,
        json!({"type": "page", "target": n.name(), "reopen": reopen}),
    );
    changed(api);
    let mut v = tree::get(st, &n.name())?.json();
    v["changed"] = json!(times);
    // where what it said is kept: the page's versions, or the file's
    v["earlier"] = json!(kept.name());
    Ok(v)
}

fn act(
    api: &Arc<Api>,
    st: &Arc<Store>,
    n: &Note,
    what: &str,
    b: &Map<String, Value>,
) -> Result<Value> {
    match what {
        "copy" => {
            if n.resource.is_none() {
                return Err(db::value_error(
                    "A folder can't be copied. Copy the notes in it.",
                ));
            }
            let title = format!("{} (copy)", n.title);
            Ok(copy(api, st, n, &title, n.parent)?.json())
        }
        "restore" => {
            let _one = files_held();
            files::put_back(st, n)?;
            changed(api);
            Ok(tree::get(st, &n.name())?.json())
        }
        "add" => {
            let text = word(b, "text");
            let Some(r) = n.resource.filter(|_| n.trashed.is_none()) else {
                return Err(db::value_error(
                    "Words can be added to a note that isn't in the trash.",
                ));
            };
            let target = format!("x{r}");
            fusion_reads::pages::add_note(st, &target, text)?;
            tell(api, json!({"type": "page", "target": target}));
            changed(api);
            Ok(n.json())
        }
        // a new note nobody wrote in is as if it was never made
        "leave" => {
            let _one = files_held();
            let gone = empty(st, api, n)?;
            if gone {
                files::delete(st, n)?;
                changed(api);
            }
            Ok(json!({"gone": gone}))
        }
        _ => Err(db::lookup_error("That can't be done with a note.")),
    }
}

fn empty(st: &Arc<Store>, api: &Arc<Api>, n: &Note) -> Result<bool> {
    let Some(r) = n.resource else {
        return Ok(false);
    };
    if n.title != tree::UNTITLED
        || n.kids > 0
        || n.starred
        || !n.icon.is_empty()
        || !n.app().is_empty()
        || !n.template.is_empty()
    {
        return Ok(false);
    }
    let used = db::one(
        st,
        "SELECT 1 FROM collection_resources WHERE resource_id = ? AND how != 'excluded' UNION ALL \
         SELECT 1 FROM page_versions WHERE target = ? LIMIT 1",
        &[Py::Int(r.into()), s(format!("x{r}"))],
    )?;
    if used.is_some() {
        return Ok(false);
    }
    // (a drawing on the canvas has no words, but the page is no longer a small one)
    let page = save::now(st, &format!("x{r}"))?;
    if page
        .as_ref()
        .is_some_and(|p| p.state.len() > 1500 || !p.text.trim().is_empty())
    {
        return Ok(false);
    }
    Ok(files::markdown(st, &home(api), n)?.trim().is_empty())
}
