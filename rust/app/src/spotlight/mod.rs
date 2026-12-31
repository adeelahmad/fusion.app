//! Everything in one box (`GET /api/spotlight`): what Cmd+K and the Mac's Quick Search ask as you type.
//!
//! - `?q=`: what's found by its name: the app's pages and settings (old names too), things to do, people, topics and
//!   places, files, workflows, collections, homes, tags, datasets, your dictionary and what you copied, with a quick
//!   answer to a sum or a date first. All from this computer's own lists, so it answers while you type.
//! - `?q=&part=files`: what was said or written, by the search everything else uses (`fusion_steps::finder`);
//!   `&by=words` leaves meaning out, for an answer to show until the whole one comes.
//!
//! - `?q=&for=mention`: only what a page of notes, a comment or a question can link to (what @ offers): people, topics and
//!   places, files, collections, homes, tags, datasets, workflows and days. No clipboard, no settings, no answers.
//!
//! All give `items`, each `{key, kind, group, title, detail, href, icon, score}` with what its kind adds (`text` to
//! copy or insert, `image`, `snippet`). A higher score is a better match, on one scale, so the two are put together
//! by it. `more` is what can always be done with the words: ask, search, or leave it to the assistant.
//!
//! No AI may call it (`fusion_actions::never`): it reads the clipboard history. Values of a file's fields, hidden or
//! not, are never in it.

mod answers;
mod rank;

use std::collections::BTreeMap;
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::{Duration, Instant};

use fusion_catalogue::Store;
use fusion_config::Result;
use fusion_reads::api::{Api, Reply, Request, home};
use fusion_reads::db;
use fusion_steps::finder;
use pycompat::{Dict, Py};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::dictionary::answer;
use answers::Day;
use rank::{ENOUGH, Typed};

pub const ROUTES: [&str; 1] = ["GET /api/spotlight"];

/// How many of each group are shown.
const EACH: usize = 4;
/// How long the app's lists (settings, workflows, datasets) are used before they're read again.
const FRESH: Duration = Duration::from_secs(15);

/// `/api/spotlight` (`fusion_reads::api::Extra`).
pub fn route(api: &Arc<Api>, route: &str, req: &Request) -> Option<Result<Reply>> {
    (route == ROUTES[0]).then(|| {
        let q = req.q("q").unwrap_or("").trim();
        let q: String = q.chars().take(300).collect();
        if req.q("part") == Some("files") {
            let by = req.q("by").unwrap_or("");
            let who = format!("{} {by}", req.q("who").unwrap_or(""));
            return newest(&who, || files(api, &q, by != "words"))
                .unwrap_or_else(|| Ok(answer(&json!({"q": q, "items": [], "gone": true}))));
        }
        let today = req
            .q("today")
            .and_then(Day::parse)
            .unwrap_or_else(utc_today);
        if req.q("for") == Some("mention") {
            return Ok(answer(&mentionable(api, &q, today)?));
        }
        Ok(answer(&names(api, &q, today)?))
    })
}

/// Who asked what's in the files, and which of their questions was the last.
static ASKED: Mutex<BTreeMap<String, u64>> = Mutex::new(BTreeMap::new());
static ONE: Mutex<()> = Mutex::new(());

/// One search of the files at a time, and only the last one somebody typed: in a big library the ones before it would
/// still be running, and slow it down. None: they've typed on.
fn newest<T>(who: &str, find: impl FnOnce() -> T) -> Option<T> {
    let mine = {
        let mut asked = ASKED.lock().unwrap_or_else(PoisonError::into_inner);
        if asked.len() > 64 {
            asked.clear();
        }
        let n = asked.values().max().copied().unwrap_or(0) + 1;
        asked.insert(who.to_string(), n);
        n
    };
    let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    let last = ASKED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(who)
        .copied();
    last.is_none_or(|l| l <= mine).then(find)
}

fn utc_today() -> Day {
    Day(crate::dictionary::now().div_euclid(86_400_000))
}

// ------------------------------------------------------------------------------------------------ the app's lists

/// One of the app's pages, from web/src/shell/places.ts (web/vite.config.ts writes them to dist/places.json).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct Page {
    href: String,
    label: String,
    place: String,
    icon: String,
    about: String,
    was: String,
    /// Other words people look for it by.
    also: String,
    can: Vec<String>,
}

static PAGES: LazyLock<Vec<Page>> = LazyLock::new(|| {
    std::fs::read(crate::ui::dist().join("places.json"))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
});

/// Something that can be found by a name and never changes while a word is typed.
#[derive(Debug, Clone)]
struct Named {
    /// What it's called, then what else finds it.
    names: Vec<String>,
    item: Value,
}

/// Settings, workflows and datasets: read through their own routes, kept for a moment.
static LISTS: Mutex<Option<(String, Instant, Lists)>> = Mutex::new(None);
type Lists = Arc<Vec<Named>>;
/// Things with how well each fits.
type Scored = Vec<(f64, Value)>;

fn ask(api: &Arc<Api>, route: &str) -> Value {
    fusion_reads::api::handle(api, route, &Request::default())
        .ok()
        .filter(|r| r.status() == 200)
        .and_then(|r| serde_json::from_slice(&r.bytes()).ok())
        .unwrap_or_default()
}

fn text(v: &Value) -> String {
    v.as_str().unwrap_or_default().to_string()
}

fn array(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}

fn lists(api: &Arc<Api>) -> Lists {
    let of = format!("{} {}", home(api).display(), api.db_path());
    let mut kept = LISTS.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((was, at, l)) = &*kept
        && *was == of
        && at.elapsed() < FRESH
    {
        return l.clone();
    }
    let mut out = Vec::new();
    for s in array(&ask(api, "GET /api/settings")["schema"]) {
        if s["hidden"] == json!(true) {
            continue;
        }
        let (key, label) = (text(&s["key"]), text(&s["label"]));
        out.push(Named {
            names: vec![label.clone(), key.replace('_', " "), format!("{} {label}", text(&s["group"]))],
            item: json!({
                "key": format!("setting:{key}"), "kind": "setting", "group": "Settings", "title": label, "icon": "tune",
                "detail": s["group"], "about": s["help"], "href": format!("/settings/all?q={}", percent(&key)),
            }),
        });
    }
    for f in array(&ask(api, "GET /api/flows")["flows"]) {
        let id = text(&f["id"]);
        // (as the app says it: web/src/flows/model.ts plainWords)
        let title = text(&f["title"])
            .replace(" (today's pipeline)", "")
            .replace("pipeline", "transcription");
        let name = Some(title)
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| id.clone());
        let at = percent(&id);
        out.push(Named {
            names: vec![name.clone(), id.clone()],
            item: json!({
                "key": format!("flow:{id}"), "kind": "workflow", "group": "Workflows", "title": name, "icon": "automate",
                "detail": if f["source"] == "builtin" { "Workflow, built in" } else { "Workflow" },
                "href": format!("/workflows/{at}"),
                "run": if f["broken"] == json!(true) { Value::Null } else { json!(format!("/workflows?do=run&flow={at}")) },
            }),
        });
    }
    for d in array(&ask(api, "GET /api/datasets")["datasets"]) {
        let id = d["id"].to_string();
        let name = Some(text(&d["title"]))
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| id.clone());
        out.push(Named {
            names: vec![name.clone(), text(&d["slug"])],
            item: json!({
                "key": format!("dataset:{id}"), "kind": "dataset", "group": "Datasets", "title": name, "icon": "data",
                "detail": "Dataset", "href": format!("/datasets/{id}"),
            }),
        });
    }
    let out = Arc::new(out);
    *kept = Some((of, Instant::now(), out.clone()));
    out
}

/// Things to do, each where the app does it: its dialog opens, so what it asks before it acts it still asks.
/// `(id, title, other words for it, address, icon)`; an address beginning `!` is done by the box itself.
const DO: &[(&str, &str, &str, &str, &str)] = &[
    (
        "record",
        "Record",
        "record audio voice memo a talk or a meeting start recording microphone",
        "/capture?do=record",
        "mic",
    ),
    (
        "add-files",
        "Add files",
        "add a file document picture upload import new",
        "/capture?do=files",
        "add",
    ),
    (
        "add-link",
        "Add a web page",
        "paste a link save url bookmark new",
        "/capture?do=link",
        "web",
    ),
    (
        "add-folder",
        "Watch a folder",
        "add a watched folder new import",
        "/capture?do=folder",
        "folder",
    ),
    (
        "screen",
        "Record the screen",
        "screen recording capture",
        "/capture/screen",
        "screen",
    ),
    (
        "new-note",
        "New note",
        "write make create add a page document",
        "/notes?do=new-note",
        "note",
    ),
    (
        "today-note",
        "Today’s note",
        "daily note journal diary write",
        "/notes?do=today",
        "calendar",
    ),
    (
        "new-workflow",
        "New workflow",
        "make create a workflow flow automation",
        "/workflows?do=new-workflow",
        "automate",
    ),
    (
        "new-collection",
        "New collection",
        "make create add a collection playlist",
        "/collections?do=new-collection",
        "folder",
    ),
    (
        "new-chat",
        "New chat",
        "ask ai start a conversation question",
        "/chats",
        "chats",
    ),
    (
        "import-chats",
        "Import chats",
        "import bring in chatgpt claude gemini export conversations",
        "/chats?do=import-chats",
        "chats",
    ),
    (
        "assistant",
        "Open the assistant",
        "assistant help agent",
        "!assistant",
        "assistant",
    ),
    (
        "pause",
        "Pause or resume work",
        "pause stop resume start transcribing",
        "!pause",
        "clock",
    ),
    (
        "clips",
        "Pause or resume the clipboard history",
        "clipboard pause stop resume copy copied private",
        "!clips",
        "clipboard",
    ),
    (
        "dark",
        "Switch between light and dark",
        "dark mode light mode theme appearance night",
        "!scheme",
        "home",
    ),
    (
        "sync",
        "Sync my devices",
        "sync icloud now",
        "/settings/sync",
        "share",
    ),
    (
        "backup",
        "Back up now",
        "backup make a copy",
        "/system/backups",
        "data",
    ),
];

// ------------------------------------------------------------------------------------------------ found by name

fn percent(name: &str) -> String {
    name.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                char::from(b).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

fn s(r: &Dict, k: &str) -> String {
    match db::at(r, k) {
        Py::None => String::new(),
        v => v.to_str(),
    }
}

fn n(r: &Dict, k: &str) -> i64 {
    db::i(db::at(r, k)).unwrap_or(0)
}

fn count(n: i64, one: &str) -> String {
    format!("{n} {one}{}", if n == 1 { "" } else { "s" })
}

/// Rows, or none: a table an older archive doesn't have finds nothing.
fn rows(st: &Store, sql: &str, args: &[Py]) -> Vec<Dict> {
    db::all(st, sql, args).unwrap_or_default()
}

/// What's found, best first in each group.
#[derive(Default)]
struct Found {
    items: Vec<Value>,
}

impl Found {
    fn add(&mut self, score: f64, mut item: Value) {
        item["score"] = json!((score * 10.0).round() / 10.0);
        self.items.push(item);
    }

    /// The best `most` of these, when they're near enough.
    fn best(&mut self, mut of: Scored, most: usize) {
        of.retain(|(x, _)| *x >= ENOUGH);
        of.sort_by(|a, b| b.0.total_cmp(&a.0));
        for (x, v) in of.into_iter().take(most) {
            self.add(x, v);
        }
    }
}

/// The best of a thing's names: the first is its own, the rest find it a little less well.
fn of_names<'a>(t: &Typed, names: impl IntoIterator<Item = &'a str>) -> f64 {
    names
        .into_iter()
        .enumerate()
        .map(|(i, n)| t.score(n) - if i == 0 { 0.0 } else { 8.0 })
        .fold(0.0, f64::max)
}

fn pages(t: &Typed, out: &mut Found) {
    let list = PAGES
        .iter()
        .map(|p| {
            let was = p.was.replace('›', " ");
            let was_last = p.was.rsplit('›').next().unwrap_or_default().trim().to_string();
            let whole = format!("{} {}", p.place, p.label);
            let named = of_names(t, [p.label.as_str(), &was_last, &was, &whole, &p.also]);
            // what can be done there, and what it's for
            let can = p.can.iter().map(|c| (t.score(c), c)).max_by(|a, b| a.0.total_cmp(&b.0));
            let about = (t.score(&p.about) - 30.0).max(0.0);
            let (score, why) = match can {
                Some((x, c)) if x - 14.0 > named => (x - 14.0, Some(c.clone())),
                _ => (named, None),
            };
            let old = why.is_none() && score > 0.0 && t.score(&p.label) < ENOUGH && !p.was.is_empty();
            (score.max(about), json!({
                "key": format!("page:{}", p.href), "kind": "page", "group": "Pages", "title": p.label, "icon": p.icon,
                "detail": why.unwrap_or_else(|| if old { format!("Was {}", p.was) } else { p.place.clone() }),
                "about": p.about, "can": p.can, "href": p.href,
            }))
        })
        .collect();
    out.best(list, 6);
}

/// Words that say nothing about what to do.
const SMALL: [&str; 14] = [
    "a", "an", "the", "my", "me", "to", "for", "of", "some", "please", "new", "and", "it", "this",
];

fn actions(t: &Typed, out: &mut Found) {
    let words: Vec<&str> = t
        .words()
        .iter()
        .map(String::as_str)
        .filter(|w| !SMALL.contains(w))
        .collect();
    // "add a document for Sara": what's to be done is in the first words
    let first = (words.len() > 2 || (words.len() == 2 && t.words().len() > 2))
        .then(|| Typed::new(&words[..2].join(" ")));
    let list = DO
        .iter()
        .map(|(id, title, more, href, icon)| {
            let names = || [*title, *more];
            let score = of_names(t, names()).max(first.as_ref().map_or(0.0, |f| of_names(f, names()) - 6.0));
            (score, json!({
                "key": format!("do:{id}"), "kind": "action", "group": "Do", "title": title, "icon": icon, "href": href,
                "detail": "",
            }))
        })
        .collect();
    out.best(list, 3);
}

fn app(t: &Typed, all: &[Named], out: &mut Found) {
    let mut by: Vec<(&str, usize, Scored)> = vec![
        ("setting", EACH, vec![]),
        ("workflow", EACH, vec![]),
        ("dataset", 3, vec![]),
    ];
    for x in all {
        let score = of_names(t, x.names.iter().map(String::as_str));
        let kind = text(&x.item["kind"]);
        if score >= ENOUGH
            && let Some(l) = by.iter_mut().find(|l| l.0 == kind)
        {
            // a page or a person of that name is what's meant more often than one of 200 settings
            l.2.push((
                score - if kind == "setting" { 6.0 } else { 0.0 },
                x.item.clone(),
            ));
        }
    }
    for (_, most, l) in by {
        out.best(l, most);
    }
    // "run captions": the workflow, started from its own dialog
    if t.words().len() > 1 && matches!(t.words()[0].as_str(), "run" | "start") {
        let rest = Typed::new(&t.words()[1..].join(" "));
        let list = all
            .iter()
            .filter(|x| x.item["run"].is_string())
            .map(|x| {
                let title = text(&x.item["title"]);
                (of_names(&rest, x.names.iter().map(String::as_str)) + 2.0, json!({
                    "key": format!("run:{}", text(&x.item["key"])), "kind": "action", "group": "Do", "icon": "automate",
                    "title": format!("Run {title}"), "detail": "Choose the files first", "href": x.item["run"],
                }))
            })
            .collect();
        out.best(list, EACH);
    }
}

fn people(st: &Store, t: &Typed, out: &mut Found) {
    let list = rows(
        st,
        "SELECT v.id, v.name, COALESCE(v.auto, 0) AS auto FROM voices v WHERE v.name <> ''",
        &[],
    )
    .iter()
    .map(|r| {
        let name = s(r, "name");
        // their first name is theirs whole: "Nora" is Nora Bar before it's a topic called Nora
        let first = name.split_whitespace().next().unwrap_or_default();
        let whole = t.score(first) > 99.0;
        let score = t.score(&name).max(if whole { 97.0 } else { 0.0 });
        // the person is what a name typed means before the files that have it
        (if score > 0.0 { score + 4.0 } else { 0.0 }, json!({
            "key": format!("person:{name}"), "kind": "person", "group": "People", "title": name, "icon": "people",
            "id": n(r, "id"), "detail": if n(r, "auto") == 1 { "Not named yet" } else { "Person" },
            "href": format!("/people/{}", percent(&name)),
        }))
    })
    .collect();
    let from = out.items.len();
    out.best(list, EACH);
    for v in &mut out.items[from..] {
        let id = Py::Int(v["id"].as_i64().unwrap_or(0).into());
        let heard = rows(
            st,
            "SELECT COUNT(DISTINCT media_id) AS n FROM speakers WHERE voice_id = ?",
            &[id],
        );
        let heard = heard.first().map_or(0, |r| n(r, "n"));
        if heard > 0 {
            v["detail"] = json!(format!(
                "{}, in {}",
                text(&v["detail"]),
                count(heard, "recording")
            ));
        }
        // how to reach them is what a name is often typed for (ADR-203)
        if let Some(at) = reached(st, v["id"].as_i64().unwrap_or(0)) {
            v["detail"] = json!(format!("{}, {at}", text(&v["detail"])));
        }
    }
}

/// A contact's first number, else its first address.
fn reached(st: &Store, voice: i64) -> Option<String> {
    let cards = rows(
        st,
        "SELECT brief FROM contact_cards WHERE voice_id = ? AND gone IS NULL AND grp = 0 ORDER BY id",
        &[Py::Int(voice.into())],
    );
    let all: Vec<Value> = cards
        .iter()
        .filter_map(|r| serde_json::from_str::<Value>(&s(r, "brief")).ok())
        .flat_map(|v| v["fields"].as_array().cloned().unwrap_or_default())
        .collect();
    ["phone", "email"].iter().find_map(|k| {
        all.iter()
            .find(|f| f["kind"] == *k)
            .and_then(|f| f["value"].as_str())
            .map(str::to_string)
    })
}

/// Companies in the contacts, and whose number or address was typed whole.
fn contacts(st: &Store, t: &Typed, out: &mut Found) {
    let mut list = Vec::new();
    for r in rows(
        st,
        "SELECT id, name FROM contact_cards WHERE voice_id IS NULL AND gone IS NULL AND grp = 0",
        &[],
    ) {
        let (id, name) = (n(&r, "id"), s(&r, "name"));
        list.push((t.score(&name), json!({
            "key": format!("contact:{id}"), "kind": "contact", "group": "Contacts", "title": name, "icon": "people",
            "detail": "Contact", "href": format!("/contacts/k{id}"),
        })));
    }
    let digits: String = t.words().concat();
    if digits.len() >= 7 && digits.bytes().all(|b| b.is_ascii_digit()) {
        for (key, name) in
            fusion_contacts::store::by_value(st, "phone", &digits).unwrap_or_default()
        {
            list.push((98.0, json!({
                "key": format!("reach:{key}"), "kind": "contact", "group": "Contacts", "title": name, "icon": "people",
                "detail": "Their number", "href": format!("/contacts/{key}"),
            })));
        }
    }
    out.best(list, EACH);
}

/// Topics, places, organisations and people who are only talked about, from the graph, by any name they go by.
fn things(st: &Store, t: &Typed, out: &mut Found) {
    let Some(first) = t.words().first() else {
        return;
    };
    let list = rows(
        st,
        "SELECT e.id, e.name, e.type, COALESCE(e.description, '') AS description, (SELECT group_concat(a.alias, char(10)) \
         FROM kg_aliases a WHERE a.entity_id = e.id) AS aliases FROM kg_entities e WHERE e.voice_id IS NULL AND \
         COALESCE(e.hidden, 0) = 0 AND (e.key LIKE ?1 ESCAPE '\\' OR e.id IN (SELECT entity_id FROM kg_aliases WHERE key \
         LIKE ?1 ESCAPE '\\')) ORDER BY length(e.name) LIMIT 200",
        &[Py::Str(like(first))],
    )
    .iter()
    .map(|r| {
        let (name, kind, aliases) = (s(r, "name"), s(r, "type"), s(r, "aliases"));
        let score = of_names(t, std::iter::once(name.as_str()).chain(aliases.lines()));
        (score - 2.0, json!({
            "key": format!("thing:{}", n(r, "id")), "kind": "thing", "group": "Topics and places", "title": name,
            "icon": "tag", "detail": if kind.is_empty() { "Topic".to_string() } else { kind },
            "about": s(r, "description"), "href": format!("/graph/node/e{}", n(r, "id")),
        }))
    })
    .collect();
    out.best(list, EACH);
}

fn like(word: &str) -> String {
    fusion_reads::catalog::like_pattern(word)
}

/// Collections, homes and tags.
fn sorted_by_you(st: &Store, t: &Typed, out: &mut Found) {
    let mut list = Vec::new();
    for r in rows(st, "SELECT id, name FROM collections", &[]) {
        let (id, name) = (n(&r, "id"), s(&r, "name"));
        list.push((t.score(&name) + 1.0, json!({
            "key": format!("collection:{id}"), "kind": "collection", "group": "Collections, homes and tags",
            "title": name, "icon": "folder", "detail": "Collection", "href": format!("/collections/{id}"),
        })));
    }
    for r in rows(st, "SELECT id, name FROM homes", &[]) {
        let (id, name) = (n(&r, "id"), s(&r, "name"));
        list.push((t.score(&name), json!({
            "key": format!("home:{id}"), "kind": "home", "group": "Collections, homes and tags", "title": name,
            "icon": "home", "detail": "Home", "href": format!("/homes/{id}"),
        })));
    }
    for r in rows(
        st,
        "SELECT DISTINCT x.value AS name FROM resource_facts f, json_each(CASE WHEN json_valid(f.data) THEN f.data \
         ELSE '{}' END, '$.tags') x WHERE f.source = 'user' AND f.producer = 'user' AND x.type = 'text'",
        &[],
    ) {
        let name = s(&r, "name");
        list.push((t.score(&name) - 1.0, json!({
            "key": format!("tag:{name}"), "kind": "tag", "group": "Collections, homes and tags", "title": name,
            "icon": "tag", "detail": "Tag", "href": format!("/tags/{}", percent(&name)),
        })));
    }
    out.best(list, EACH);
}

/// "Friday 8 January 2027", as an event's day is said.
fn when(day: &str) -> String {
    fusion_calendar::zone::day(day)
        .map(|d| d.format("%A %-d %B %Y").to_string())
        .unwrap_or_default()
}

/// Your to-dos, your calendars' events, the days you remember, and emails that aren't files of their own (ADR-197).
fn kept(st: &Store, t: &Typed, out: &mut Found) {
    let words = t.words();
    if words.is_empty() {
        return;
    }
    let args: Vec<Py> = words.iter().map(|w| Py::Str(like(w))).collect();
    // (a to-do and a subject are sentences: whichever words are in them, not how near they are to a name)
    let has = |cols: &str| vec![format!("({cols}) LIKE ? ESCAPE '\\'"); words.len()].join(" AND ");
    let mut list = Vec::new();
    for r in rows(
        st,
        &format!(
            "SELECT id, text, due, done FROM todos WHERE deleted IS NULL AND {} ORDER BY done IS NOT NULL, id DESC LIMIT 20",
            has("text")
        ),
        &args,
    ) {
        let (id, name) = (
            n(&r, "id"),
            one_line(&fusion_reads::pages::plain(&s(&r, "text"))),
        );
        let done = !matches!(db::at(&r, "done"), Py::None);
        let score = t.score(&name).max(ENOUGH + 4.0) - if done { 4.0 } else { 0.0 };
        list.push((score, json!({
            "key": format!("todo:{id}"), "kind": "todo", "group": "To-dos", "title": name, "icon": "check",
            "detail": if done { "To-do, done" } else { "To-do" }, "href": format!("/todos/{id}"),
        })));
    }
    out.best(list, EACH);
    // (the chats: with the AI here, and those brought in from other apps)
    let mut list = Vec::new();
    for r in rows(
        st,
        &format!(
            "SELECT id, title, updated FROM chats WHERE media_id IS NULL AND collection_id IS NULL AND {} \
             AND EXISTS (SELECT 1 FROM chat_messages m WHERE m.chat_id = chats.id) ORDER BY updated DESC LIMIT 20",
            has("title")
        ),
        &args,
    ) {
        let (id, name) = (
            n(&r, "id"),
            one_line(&fusion_reads::pages::plain(&s(&r, "title"))),
        );
        list.push((t.score(&name).max(ENOUGH + 3.0), json!({
            "key": format!("chat:{id}"), "kind": "chat", "group": "Chats", "title": name, "icon": "chats", "detail": "Chat",
            "dated": fusion_reads::py::number(db::at(&r, "updated")), "href": format!("/chats/{id}"),
        })));
    }
    out.best(list, EACH);
    let now = fusion_calendar::zone::now();
    let list = rows(
        st,
        &format!(
            "SELECT id, title, calendar_name, place, day, clock, start FROM calendar_events WHERE shown = 1 AND {} \
             ORDER BY start < {now}, abs(start - {now}), id LIMIT 20",
            has("title || ' ' || people || ' ' || place")
        ),
        &args,
    )
    .iter()
    .map(|r| {
        let (id, name, day) = (s(r, "id"), s(r, "title"), s(r, "day"));
        let over = n(r, "start") < now;
        // (what's to come before what's over)
        let score = of_names(t, [name.as_str(), &s(r, "place")]).max(ENOUGH + 4.0) - if over { 3.0 } else { 0.0 };
        (score, json!({
            "key": format!("event:{id}"), "kind": "event", "group": "Events", "title": name, "icon": "calendar",
            "detail": format!("{}{}", when(&day), match s(r, "clock") { c if c.is_empty() => c, c => format!(", {c}") }),
            "href": format!("/calendar?event={id}"),
        }))
    })
    .collect();
    out.best(list, EACH);
    let list = rows(
        st,
        "SELECT d.id, d.kind, COALESCE(v.name, d.name, '') AS name, d.name AS day_name, d.month, d.day FROM person_dates d \
         LEFT JOIN voices v ON v.id = d.voice_id",
        &[],
    )
    .iter()
    .map(|r| {
        let (id, who) = (n(r, "id"), s(r, "name"));
        let birthday = s(r, "kind") == "birthday";
        let name = match s(r, "kind").as_str() {
            "birthday" => format!("{who}’s birthday"),
            "anniversary" => format!("{who}’s anniversary"),
            // a day of the owner's own: their word for it, and whose
            _ => match s(r, "day_name") {
                own if own.is_empty() || own == who => who.clone(),
                own => format!("{own} ({who})"),
            },
        };
        // (typed as "anna's birthday", with either mark, or "birthday anna")
        let score = of_names(t, [name.as_str(), &format!("{who}'s birthday"), &format!("birthday {who}")]);
        (score, json!({
            "key": format!("date:{id}"), "kind": "date", "group": "Days to remember", "title": name, "icon": "calendar",
            "detail": if birthday { "Birthday" } else { "Day to remember" }, "href": format!("/birthdays/{id}"),
        }))
    })
    .collect();
    out.best(list, EACH);
    let mut list = Vec::new();
    for r in rows(
        st,
        &format!(
            "SELECT id, subject, from_name, dated FROM mail_inbox WHERE resource_id IS NULL AND {} ORDER BY dated DESC LIMIT 20",
            has("COALESCE(subject, '') || ' ' || COALESCE(from_name, '')")
        ),
        &args,
    ) {
        let (id, name) = (n(&r, "id"), s(&r, "subject"));
        let name = if name.is_empty() {
            "Email with no subject".to_string()
        } else {
            name
        };
        list.push((of_names(t, [name.as_str(), &s(&r, "from_name")]).max(ENOUGH + 2.0), json!({
            "key": format!("mail:{id}"), "kind": "mail", "group": "Email", "title": name, "icon": "mail", "detail": s(&r, "from_name"),
            "dated": fusion_reads::py::number(db::at(&r, "dated")), "href": format!("/inbox?id={id}"),
        })));
    }
    out.best(list, EACH);
}

/// Files whose title or name has the words.
fn titled(st: &Store, t: &Typed, out: &mut Found) {
    let words = t.words();
    if words.is_empty() {
        return;
    }
    let named =
        |cols: &str| vec![format!("({cols}) LIKE ? ESCAPE '\\'"); words.len()].join(" AND ");
    let args: Vec<Py> = words.iter().map(|w| Py::Str(like(w))).collect();
    let media = rows(
        st,
        &format!(
            "SELECT id, COALESCE(NULLIF(title, ''), name) AS name, name AS file, dated, id IN {} AS music FROM media \
             WHERE (id NOT IN {} OR id IN {}) AND {} ORDER BY dated DESC LIMIT 60",
            fusion_catalogue::MUSIC_ONLY,
            fusion_catalogue::MUSIC,
            fusion_catalogue::MUSIC_ONLY,
            named("COALESCE(title, '') || ' ' || name")
        ),
        &args,
    );
    let others = rows(
        st,
        &format!(
            "SELECT id, kind, COALESCE(NULLIF(title, ''), name) AS name, name AS file, dated \
             FROM resources WHERE media_id IS NULL AND state = 'ok' AND {} ORDER BY id DESC LIMIT 60",
            named("COALESCE(title, '') || ' ' || COALESCE(name, '')")
        ),
        &args,
    );
    let mut list = Vec::new();
    for (r, recording) in media
        .iter()
        .map(|r| (r, true))
        .chain(others.iter().map(|r| (r, false)))
    {
        let (id, name) = (n(r, "id"), s(r, "name"));
        let kind = if recording && n(r, "music") == 1 {
            "music"
        } else if recording {
            "recording"
        } else {
            finder::type_of(&s(r, "kind"))
        };
        let (r#ref, href) = if recording {
            (format!("m{id}"), format!("/file/{id}"))
        } else {
            (format!("x{id}"), format!("/resource/x{id}"))
        };
        // (LIKE has said it has the words; as they're written may still differ)
        let score = of_names(t, [name.as_str(), &s(r, "file")]).max(ENOUGH + 5.0);
        list.push((score, json!({
            "key": format!("file:{ref}"), "kind": "file", "group": "Files", "title": name, "icon": icon(kind),
            "type": kind, "detail": label(kind), "dated": fusion_reads::py::number(db::at(r, "dated")), "href": href,
        })));
    }
    out.best(list, 5);
}

fn icon(kind: &str) -> &'static str {
    match kind {
        "recording" => "mic",
        "music" => "music",
        "video" => "video",
        "picture" => "picture",
        "email" => "mail",
        "page" => "web",
        _ => "doc",
    }
}

fn label(kind: &str) -> String {
    match kind {
        "page" => "Web page".into(),
        k => {
            let mut c = k.chars();
            c.next()
                .map(|f| f.to_uppercase().chain(c).collect())
                .unwrap_or_default()
        }
    }
}

/// Your dictionary, by its shortcut or its words, and what you copied.
fn to_type(home: &std::path::Path, q: &str, t: &Typed, out: &mut Found) {
    let most = if q.is_empty() { 5 } else { EACH };
    let entries = crate::dictionary::found(home, q, 12)
        .into_iter()
        .map(|e| {
            let whole = !e.shortcut.is_empty() && e.shortcut.eq_ignore_ascii_case(q);
            let score = if whole { 100.0 } else { of_names(t, [e.text.as_str(), &e.shortcut, &e.note]).max(ENOUGH) - 4.0 };
            let both = [e.shortcut.as_str(), e.note.as_str()];
            let detail = both.into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(", ");
            (score.max(ENOUGH), json!({
                "key": format!("entry:{}", e.id), "kind": "entry", "group": "Dictionary", "title": one_line(&e.text),
                "text": e.text, "icon": "doc", "id": e.id, "href": "/dictionary",
                "detail": detail,
            }))
        })
        .collect();
    out.best(entries, most);
    for (i, c) in crate::clips::found(home, q, if q.is_empty() { 8 } else { EACH })
        .into_iter()
        .enumerate()
    {
        let picture = c.kind == fusion_clips::Kind::Picture;
        out.add(ENOUGH + 8.0 - i as f64, json!({
            "key": format!("clip:{}", c.id), "kind": "clip", "group": "Copied", "icon": if picture { "picture" } else { "clipboard" },
            "title": if picture { "Picture".to_string() } else { one_line(&c.text) }, "detail": c.app_name,
            "about": if picture { one_line(&c.text) } else { String::new() }, "id": c.id, "picture": picture,
            "text": if picture { Value::Null } else { json!(c.text) }, "cut": c.cut, "at": c.last, "href": "/clipboard",
            "image": if picture { json!(format!("/api/clips/{}/content", percent(&c.id))) } else { Value::Null },
        }));
    }
}

fn one_line(t: &str) -> String {
    let t = t.split_whitespace().collect::<Vec<_>>().join(" ");
    if t.chars().count() <= 200 {
        return t;
    }
    t.chars().take(199).chain(['…']).collect()
}

/// Words a question begins with, and words an order does.
const ASKS: [&str; 17] = [
    "who", "what", "when", "where", "why", "how", "which", "whose", "did", "does", "do", "is",
    "are", "was", "were", "can", "has",
];
const ORDERS: [&str; 30] = [
    "add",
    "make",
    "create",
    "put",
    "move",
    "tag",
    "rename",
    "delete",
    "remove",
    "send",
    "summarise",
    "summarize",
    "translate",
    "merge",
    "export",
    "write",
    "draft",
    "turn",
    "start",
    "stop",
    "find",
    "show",
    "clean",
    "mask",
    "train",
    "sort",
    "file",
    "transcribe",
    "set",
    "remind",
];

/// What's done with any words: ask, leave it to the assistant (which asks first, as its mode says), and search. A
/// question or an order has its own among the first things found (`first`).
fn more(t: &Typed, q: &str, first: &mut Found) -> Vec<Value> {
    if t.words().is_empty() {
        return Vec::new();
    }
    let e = percent(q);
    let mut ask = json!({"key": "ask", "kind": "ask", "group": "More", "title": format!("Ask Fusion: {q}"), "icon": "assistant",
           "detail": "An answer from your files", "href": format!("/chats?q={e}&do=ask")});
    let mut agent = json!({"key": "agent", "kind": "agent", "group": "More", "title": "Let the assistant do it", "icon": "bolt",
           "detail": "It asks before it changes things", "about": "The assistant does it with Fusion's own actions. What it asks \
           you first is set by its permission mode.", "href": "!agent", "text": q});
    let search = json!({"key": "search", "kind": "search", "group": "More", "title": format!("Search everything for “{q}”"),
           "icon": "search", "detail": "Every result, with filters", "href": format!("/find?q={e}")});
    let begins = t.words()[0].as_str();
    let long = t.words().len() > 2;
    if q.ends_with('?') || (long && ASKS.contains(&begins)) {
        ask["group"] = json!("Ask");
        first.add(97.0, ask);
        return vec![agent, search];
    }
    if long && ORDERS.contains(&begins) {
        agent["group"] = json!("Do");
        first.add(72.0, agent);
        return vec![ask, search];
    }
    vec![ask, agent, search]
}

/// The recordings opened last.
fn lately_opened(st: &Store, out: &mut Found) {
    for (i, r) in rows(
        st,
        "SELECT m.id, COALESCE(NULLIF(m.title, ''), m.name) AS name, m.dated FROM (SELECT media_id, MAX(at) AS at FROM \
         activity WHERE action IN ('view', 'play') AND media_id IS NOT NULL GROUP BY media_id ORDER BY at DESC LIMIT 5) a \
         JOIN media m ON m.id = a.media_id ORDER BY a.at DESC",
        &[],
    )
    .iter()
    .enumerate()
    {
        let id = n(r, "id");
        out.add(60.0 - i as f64, json!({
            "key": format!("file:m{id}"), "kind": "file", "group": "Opened lately", "title": s(r, "name"), "icon": "mic",
            "type": "recording", "detail": "Recording", "dated": fusion_reads::py::number(db::at(r, "dated")),
            "href": format!("/file/{id}"),
        }));
    }
}

/// Nothing typed yet: the files opened last, and the newest you copied.
fn lately(st: &Store, home: &std::path::Path, out: &mut Found) {
    lately_opened(st, out);
    for (i, (id, title, _, href, icon)) in DO.iter().take(3).enumerate() {
        out.add(30.0 - i as f64, json!({
            "key": format!("do:{id}"), "kind": "action", "group": "Do", "title": title, "icon": icon, "href": href, "detail": "",
        }));
    }
    for (i, p) in PAGES.iter().filter(|p| p.place.is_empty()).enumerate() {
        out.add(20.0 - i as f64, json!({
            "key": format!("page:{}", p.href), "kind": "page", "group": "Pages", "title": p.label, "icon": p.icon, "detail": p.about, "href": p.href,
        }));
    }
    let mut own = Found::default();
    to_type(home, "", &Typed::new(""), &mut own);
    out.items.extend(own.items);
}

/// Numbers kept hidden (a passport, a bank account: ADR-148) aren't shown while somebody types beside you: what you
/// copied or wrote to be typed is left out when it holds one, and what's said of the rest is without it.
fn discreet(items: &mut Vec<Value>) {
    use fusion_config::screen;
    items.retain(|i| {
        !matches!(i["kind"].as_str(), Some("clip" | "entry")) || !screen::holds(&text(&i["text"]))
    });
    for i in items {
        // (these say what you typed yourself)
        if matches!(
            i["kind"].as_str(),
            Some("answer" | "ask" | "agent" | "search")
        ) {
            continue;
        }
        // a number found is a piece of its own, away from the words that tell what it is
        let said: String = array(&i["snippet"]).iter().map(|p| text(&p["t"])).collect();
        if let Some(clean) = screen::text(&said) {
            i["snippet"] = json!([{"t": clean}]);
        }
        for k in ["title", "detail", "about"] {
            if let Some(clean) = i[k].as_str().and_then(screen::text) {
                i[k] = clean.into();
            }
        }
    }
}

fn names(api: &Arc<Api>, q: &str, today: Day) -> Result<Value> {
    let started = Instant::now();
    let t = Typed::new(q);
    let st = api.store()?;
    let at = home(api);
    let mut out = Found::default();
    if let Some((title, detail)) = answers::answer(q, today) {
        out.add(200.0, json!({
            "key": "answer", "kind": "answer", "group": "Answer", "title": title, "detail": detail, "icon": "bolt",
            "text": title.replace('−', "-"),
        }));
    }
    if t.words().is_empty() {
        if q.is_empty() {
            lately(&st, &at, &mut out);
        }
    } else {
        pages(&t, &mut out);
        actions(&t, &mut out);
        app(&t, &lists(api), &mut out);
        people(&st, &t, &mut out);
        contacts(&st, &t, &mut out);
        things(&st, &t, &mut out);
        sorted_by_you(&st, &t, &mut out);
        titled(&st, &t, &mut out);
        kept(&st, &t, &mut out);
        folders(api, &st, &t, false, &mut out);
        to_type(&at, q, &t, &mut out);
    }
    discreet(&mut out.items);
    let more = more(&t, q, &mut out);
    Ok(
        json!({"q": q, "items": out.items, "more": more, "seconds": started.elapsed().as_secs_f64()}),
    )
}

/// Every folder of Files, by name, looked for once in [`FRESH`].
type Folders = Arc<Vec<(String, String)>>;
static FOLDERS: Mutex<Option<(String, Instant, Folders)>> = Mutex::new(None);

/// Folders (ADR-194). A link to one is to its lasting id, so what's offered to `link` is given one.
fn folders(api: &Arc<Api>, st: &Store, t: &Typed, link: bool, out: &mut Found) {
    let of = format!("{} {}", home(api).display(), api.db_path());
    let mut kept = FOLDERS.lock().unwrap_or_else(PoisonError::into_inner);
    let all = match &*kept {
        Some((was, at, l)) if *was == of && at.elapsed() < FRESH => l.clone(),
        _ => {
            let l: Folders = Arc::new(
                fusion_files::roots::roots(api, st)
                    .map(|r| fusion_files::list::every(&r))
                    .unwrap_or_default()
                    .iter()
                    .map(|f| (text(&f["path"]), text(&f["name"])))
                    .collect(),
            );
            *kept = Some((of, Instant::now(), l.clone()));
            l
        }
    };
    drop(kept);
    let mut found: Vec<(f64, &str, &str)> = all
        .iter()
        .map(|(path, name)| (t.score(name), path.as_str(), name.as_str()))
        .filter(|f| f.0 >= ENOUGH)
        .collect();
    found.sort_by(|a, b| b.0.total_cmp(&a.0));
    let mut list = Vec::new();
    for (score, path, name) in found.into_iter().take(EACH) {
        let (key, href) = if link {
            match fusion_files::star::folder_id(st, std::path::Path::new(path)) {
                Ok(id) => (format!("folder:{id}"), format!("/files?folder={id}")),
                Err(_) => continue,
            }
        } else {
            (
                format!("folder-at:{path}"),
                format!("/files?path={}", percent(path)),
            )
        };
        list.push((score, json!({
            "key": key, "kind": "folder", "group": "Folders", "title": name, "icon": "folder", "detail": "Folder",
            "about": path, "href": href,
        })));
    }
    out.best(list, EACH);
}

/// What @ offers for what's typed after it: each has a page of its own to link to.
fn mentionable(api: &Arc<Api>, q: &str, today: Day) -> Result<Value> {
    let started = Instant::now();
    let t = Typed::new(q);
    let st = api.store()?;
    let mut out = Found::default();
    let mut days = Found::default();
    let mut on = |score: f64, d: Day| {
        let (y, m, n) = d.ymd();
        if (1..=9999).contains(&y) {
            let at = format!("{y:04}-{m:02}-{n:02}");
            let (said, away) = d.words(today);
            days.add(score, json!({
                "key": format!("day:{at}"), "kind": "day", "group": "Days", "title": said, "detail": away, "icon": "calendar",
                "href": format!("/day/{at}"),
            }));
        }
    };
    if t.words().is_empty() {
        if q.is_empty() {
            lately_opened(&st, &mut out);
            on(20.0, today);
            on(19.0, today.next());
        }
    } else {
        people(&st, &t, &mut out);
        contacts(&st, &t, &mut out);
        things(&st, &t, &mut out);
        sorted_by_you(&st, &t, &mut out);
        titled(&st, &t, &mut out);
        kept(&st, &t, &mut out);
        folders(api, &st, &t, true, &mut out);
        app(&t, &lists(api), &mut out);
        out.items
            .retain(|i| !matches!(i["kind"].as_str(), Some("setting" | "action")));
        if let Some(d) = answers::day(&q.to_lowercase(), today) {
            on(88.0, d);
        }
    }
    out.items.extend(days.items);
    discreet(&mut out.items);
    Ok(json!({"q": q, "items": out.items, "seconds": started.elapsed().as_secs_f64()}))
}

// ------------------------------------------------------------------------------------------------ what's in files

/// The same answer as the search box's, as this box shows it.
fn files(api: &Arc<Api>, q: &str, meaning: bool) -> Result<Reply> {
    let started = Instant::now();
    let mut a = finder::Ask::new(q);
    a.per = 8;
    a.meaning = meaning;
    a.plain = true;
    if q.chars().count() < 2 {
        return Ok(answer(&json!({"q": q, "items": [], "total": 0})));
    }
    let st = api.store()?;
    let found = finder::page(api, &st, &a)?;
    let mut items: Vec<Value> = array(&found["results"])
        .iter()
        .enumerate()
        .map(|(i, c)| {
            let kind = text(&c["type"]);
            let snippet = array(&c["snippets"]).first().cloned().unwrap_or_default();
            let mut said = snippet["parts"].clone();
            if array(&said).first().is_some_and(|p| text(&p["t"]).starts_with(title_of(&text(&c["title"])))) {
                said = Value::Null; // its name again, and where it is
            }
            let at = snippet["t0"].as_f64().or_else(|| c["moment"]["t0"].as_f64());
            let mut href = text(&c["href"]);
            if let (Some(t), true) = (at, href.starts_with("/file/")) {
                href = format!("{href}?t={}", t.max(0.0).floor());
            }
            json!({
                "key": format!("file:{}", text(&c["ref"])), "kind": "file", "group": "Files", "title": c["title"],
                "type": kind, "icon": icon(&kind), "detail": label(&kind), "dated": c["dated"], "href": href,
                "image": c["image"], "snippet": said, "speaker": snippet["speaker"], "at": at,
                "people": array(&c["people"]).iter().take(4).map(|p| p["name"].clone()).collect::<Vec<_>>(),
                // below a name that has the words, above one that nearly has
                "score": 57.0 - i as f64,
            })
        })
        .collect();
    items.extend(written(api, q));
    discreet(&mut items);
    Ok(answer(&json!({
        "q": q, "items": items, "total": found["total"], "any": found["any"], "meaning": found["meaning"]["state"], "seconds": started.elapsed().as_secs_f64(),
    })))
}

/// A title without its ending (`.mp3`).
fn title_of(name: &str) -> &str {
    name.rsplit_once('.')
        .filter(|(n, e)| !n.is_empty() && e.len() < 6 && !e.contains(' '))
        .map_or(name, |(n, _)| n)
}

/// What people claimed, and your pages of notes, by their words (`GET /api/find`).
fn written(api: &Arc<Api>, q: &str) -> Vec<Value> {
    let req = Request {
        query: vec![("q".into(), q.into())],
        ..Request::default()
    };
    let found = fusion_reads::api::handle(api, "GET /api/find", &req)
        .ok()
        .and_then(|r| serde_json::from_slice::<Value>(&r.bytes()).ok())
        .unwrap_or_default();
    let notes = array(&found["pages"]).iter().take(EACH).enumerate().map(|(i, p)| {
        let target = text(&p["target"]);
        let title = [&p["title"], &p["of"]["name"], &p["target"]].iter().map(|v| text(v)).find(|t| !t.is_empty());
        json!({
            "key": format!("note:{target}"), "kind": "note", "group": "Notes", "title": title, "icon": "doc", "detail": "Notes",
            "about": p["bit"], "href": format!("/notes/{target}"), "score": 49.0 - i as f64,
        })
    });
    let claims = array(&found["claims"]).iter().take(3).enumerate().map(|(i, c)| {
        let at = c["t"].as_f64().unwrap_or(0.0).max(0.0).floor();
        json!({
            "key": format!("claim:{}", c["id"]), "kind": "claim", "group": "Claims", "title": c["claim"], "icon": "check",
            "detail": "Claim", "href": format!("/file/{}?t={at}", c["media_id"]), "score": 46.0 - i as f64,
        })
    });
    notes.chain(claims).collect()
}

#[cfg(test)]
mod tests;
