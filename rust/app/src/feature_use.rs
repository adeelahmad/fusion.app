//! What you use (ADR-165): how often each of Fusion's features is opened, used and goes wrong, counted on this
//! computer and shown only here (Settings › What you use, `/api/feature-use…`).
//!
//! - The features are a fixed list, `uses.json`: their names, their pages, the requests that are their use, and the
//!   steps that run by themselves. A page, route or step without a name fails `rust/tools/feature_use.py --check`.
//! - Kept: a feature's id with three numbers a day (opened, used, went wrong) and when. Never an address, a name, a
//!   search, a file or a setting: the address of a page is matched here and dropped.
//! - Only what a person does in Fusion counts: the assistant's own calls, other programs and what pages ask for by
//!   themselves don't.
//! - Nothing of this is sent. The opt-in statistics (`usage.rs`, ADR-107) keep their own counts and their own yes.
//! - Use from before counting is read from what it left in the open namespace's databases ([`traces`]), looked at
//!   and not kept.
//!
//! It lives in `<install home>/feature-use.json`, beside the namespaces, so it holds for all of them.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use fusion_config::Env;
use fusion_reads::api::{Api, Reply, Request, fail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::dictionary::answer;

pub const ROUTES: [&str; 6] = [
    "GET /api/feature-use",
    "PUT /api/feature-use",
    "DELETE /api/feature-use",
    "GET /api/feature-use/export",
    "POST /api/feature-use/opened",
    "POST /api/feature-use/works",
];

/// The file the counts are kept in, in the install's home.
const FILE: &str = "feature-use.json";
/// Days kept one by one; older ones are added together.
const KEEP_DAYS: u64 = 400;
/// "Lately", in days.
const LATELY: u64 = 30;
/// Reading the same thing again within this long is one use (a list that refreshes, a search typed letter by letter).
const SAME: Duration = Duration::from_secs(30);
/// How often the counts are written down.
const EVERY: Duration = Duration::from_secs(60);
const DAY: u64 = 86_400;

/// A feature as `uses.json` has it.
#[derive(Debug, Deserialize)]
struct Feature {
    id: String,
    name: String,
    place: String,
    /// The name the opt-in statistics use for it, when the route's own word isn't one of theirs.
    sent: String,
    #[serde(default)]
    pages: Vec<String>,
    #[serde(default)]
    does: Vec<String>,
    #[serde(default)]
    steps: Vec<String>,
    #[serde(default)]
    left: Vec<String>,
    #[serde(default)]
    rows: Vec<String>,
    /// Pressing it only starts long work, so an answer without an error doesn't say that it worked.
    #[serde(default)]
    starts: bool,
}

#[derive(Debug, Default, Deserialize)]
struct Listed {
    #[serde(default)]
    features: Vec<Feature>,
    #[serde(default)]
    not_counted: BTreeMap<String, String>,
}

/// An address with `{}` for a part that changes, a last `**` for whatever follows.
struct Pattern {
    /// `*`: any change.
    method: String,
    parts: Vec<String>,
    open_ended: bool,
    /// A page: these parameters with these values. A request: these parameters with something in them.
    params: Vec<(String, String)>,
    /// `None`: known, and not counted.
    feature: Option<usize>,
}

struct Book {
    features: Vec<Feature>,
    /// Requests, by the first two parts of their address.
    does: HashMap<String, Vec<Pattern>>,
    pages: Vec<Pattern>,
    /// The features' rows the catalogue already says were used for real.
    tested: BTreeSet<String>,
}

static BOOK: LazyLock<Book> = LazyLock::new(|| {
    // (both files are read by a test, so a broken one never ships)
    let listed: Listed = serde_json::from_str(include_str!("../uses.json")).unwrap_or_default();
    let tested = serde_json::from_str(include_str!("../uses_tested.json")).unwrap_or_default();
    let mut does: HashMap<String, Vec<Pattern>> = HashMap::new();
    let mut add = |entry: &str, feature: Option<usize>| {
        let (method, address) = entry.split_once(' ').unwrap_or(("*", entry));
        let p = pattern(method, address, feature);
        does.entry(word(&p.parts)).or_default().push(p);
    };
    let mut pages = Vec::new();
    for (n, f) in listed.features.iter().enumerate() {
        f.does.iter().for_each(|d| add(d, Some(n)));
        pages.extend(f.pages.iter().map(|p| pattern("GET", p, Some(n))));
    }
    listed.not_counted.keys().for_each(|d| add(d, None));
    Book {
        features: listed.features,
        does,
        pages,
        tested,
    }
});

fn parts_of(path: &str) -> Vec<String> {
    path.split('/')
        .filter(|p| !p.is_empty())
        .map(str::to_string)
        .collect()
}

fn word(parts: &[String]) -> String {
    parts.iter().take(2).cloned().collect::<Vec<_>>().join("/")
}

fn params_of(query: &str) -> Vec<(String, String)> {
    form_urlencoded::parse(query.as_bytes())
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect()
}

fn pattern(method: &str, address: &str, feature: Option<usize>) -> Pattern {
    let (path, query) = address.split_once('?').unwrap_or((address, ""));
    let mut parts = parts_of(path);
    let open_ended = parts.last().is_some_and(|p| p == "**");
    if open_ended {
        parts.pop();
    }
    Pattern {
        method: method.to_string(),
        parts,
        open_ended,
        params: params_of(query),
        feature,
    }
}

impl Pattern {
    /// How exactly the address fits: the parts spelled out, then not open-ended. `None`: it doesn't.
    fn fits(&self, parts: &[String]) -> Option<(usize, bool)> {
        let long_enough = if self.open_ended {
            parts.len() >= self.parts.len()
        } else {
            parts.len() == self.parts.len()
        };
        let same = self
            .parts
            .iter()
            .zip(parts)
            .all(|(a, b)| a == "{}" || a == b);
        (long_enough && same).then(|| {
            (
                self.parts.iter().filter(|p| *p != "{}").count(),
                !self.open_ended,
            )
        })
    }
}

impl Book {
    /// What a request is: `Some(Some(n))` a feature's use, `Some(None)` known and not counted, `None` unknown.
    fn doing(&self, method: &str, path: &str, query: &str) -> Option<Option<usize>> {
        let method = method.to_ascii_uppercase();
        let parts = parts_of(path);
        let given = params_of(query);
        self.does
            .get(&word(&parts))?
            .iter()
            .filter(|p| {
                p.method == method
                    || (p.method == "*" && !matches!(method.as_str(), "GET" | "HEAD" | "OPTIONS"))
            })
            .filter(|p| {
                p.params
                    .iter()
                    .all(|(k, _)| given.iter().any(|(g, v)| g == k && !v.trim().is_empty()))
            })
            .filter_map(|p| Some(((p.fits(&parts)?, p.method != "*"), p.feature)))
            .max_by_key(|(how, _)| *how)
            .map(|(_, f)| f)
    }

    /// The feature a page of the app is; `at` is its address, with its parameters.
    fn page(&self, at: &str) -> Option<usize> {
        let (path, query) = at.split_once('?').unwrap_or((at, ""));
        let parts = parts_of(path);
        let given = params_of(query);
        self.pages
            .iter()
            .filter(|p| p.params.iter().all(|want| given.contains(want)))
            .filter_map(|p| Some(((p.fits(&parts)?, p.params.len()), p.feature?)))
            .max_by_key(|(how, _)| *how)
            .map(|(_, f)| f)
    }
}

/// The name the opt-in statistics (ADR-107) give a change made through a route whose own word isn't one of theirs.
/// `Some(None)`: it's nobody's use, so it isn't counted there either.
pub fn sent(method: &str, path: &str) -> Option<Option<&'static str>> {
    let book = &*BOOK;
    book.doing(method, path, "").map(|f| {
        f.and_then(|n| book.features.get(n))
            .map(|f| f.sent.as_str())
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum What {
    Opened,
    Used,
    Wrong,
}

/// One feature's counts.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
struct Counts {
    /// Day (days since 1970, UTC): opened, used, went wrong.
    #[serde(default)]
    days: BTreeMap<u64, [u64; 3]>,
    /// The days before those kept, added together.
    #[serde(default)]
    before: [u64; 3],
    /// When each last happened (seconds since 1970).
    #[serde(default)]
    last: [Option<u64>; 3],
}

impl Counts {
    fn add(&mut self, what: What, at: u64) {
        let n = what as usize;
        if let Some(c) = self.days.entry(at / DAY).or_default().get_mut(n) {
            *c += 1;
        }
        if let Some(l) = self.last.get_mut(n) {
            *l = (*l).max(Some(at));
        }
        let first = (at / DAY).saturating_sub(KEEP_DAYS);
        let kept = self.days.split_off(&first);
        for day in std::mem::replace(&mut self.days, kept).into_values() {
            for (sum, c) in self.before.iter_mut().zip(day) {
                *sum += c;
            }
        }
    }

    fn total(&self) -> [u64; 3] {
        self.since(0).map_with(self.before)
    }

    fn since(&self, day: u64) -> [u64; 3] {
        self.days
            .range(day..)
            .fold([0; 3], |sum, (_, d)| sum.map_with(*d))
    }
}

trait Sum {
    fn map_with(self, other: [u64; 3]) -> [u64; 3];
}

impl Sum for [u64; 3] {
    fn map_with(self, other: [u64; 3]) -> [u64; 3] {
        let ([a, b, c], [x, y, z]) = (self, other);
        [a + x, b + y, c + z]
    }
}

/// A feature you said worked for you.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Works {
    at: u64,
    version: String,
}

/// What is kept on disk.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
struct State {
    /// Turned off here.
    #[serde(default)]
    off: bool,
    /// When counting began (seconds since 1970).
    #[serde(default)]
    since: Option<u64>,
    #[serde(default)]
    features: BTreeMap<String, Counts>,
    #[serde(default)]
    works: BTreeMap<String, Works>,
}

/// Whether this process counts (it serves the app, and nothing turned it off).
static ON: AtomicBool = AtomicBool::new(false);
/// What happened since it was last written down.
static PENDING: Mutex<Vec<(usize, What, u64)>> = Mutex::new(Vec::new());
/// When each was last read, for [`SAME`].
static SEEN: LazyLock<Mutex<HashMap<(usize, bool), u64>>> = LazyLock::new(Mutex::default);
/// One reader-writer of the file at a time.
static FILE_LOCK: Mutex<()> = Mutex::new(());

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn file(env: &Env) -> PathBuf {
    crate::namespaces::root(env).join(FILE)
}

fn load(at: &Path) -> State {
    std::fs::read(at)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn save(at: &Path, st: &State) -> Result<(), String> {
    if let Some(dir) = at.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let text = serde_json::to_vec(st).map_err(|e| e.to_string())?;
    let part = at.with_extension("json.part");
    std::fs::write(&part, text).map_err(|e| format!("{}: {e}", part.display()))?;
    std::fs::rename(&part, at).map_err(|e| format!("{}: {e}", at.display()))
}

/// Notes one happening. `again`: reading the same thing twice within [`SAME`] is once.
fn note(feature: usize, what: What, again: bool) {
    let at = now();
    if again {
        let mut seen = SEEN.lock().unwrap_or_else(PoisonError::into_inner);
        let last = seen.insert((feature, what == What::Opened), at);
        if last.is_some_and(|l| at.saturating_sub(l) < SAME.as_secs()) {
            return;
        }
    }
    PENDING
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push((feature, what, at));
}

/// Notes a use that no request of the web app shows, by the feature's id (something sent from Finder or a menu).
pub fn used(id: &str) {
    if ON.load(Ordering::Relaxed)
        && let Some(n) = BOOK.features.iter().position(|f| f.id == id)
    {
        note(n, What::Used, false);
    }
}

/// What a request's answer says: used, went wrong, or nothing (signed out, not allowed, already done).
fn outcome(status: u16) -> Option<What> {
    match status {
        200..=399 => Some(What::Used),
        401 | 403 | 409 => None,
        _ => Some(What::Wrong),
    }
}

/// Whether a person's own app asked: the web app says so in a header (a player's file and a downloaded export are
/// plain links), a paired phone by its address; the assistant's calls carry a header of their own.
fn a_person(headers: &axum::http::HeaderMap, path: &str) -> bool {
    !headers.contains_key("x-fusion-agent")
        && (headers.contains_key("x-fusion")
            || path.starts_with("/media/")
            || path.starts_with("/phone/")
            || path.ends_with("/export"))
}

/// The server's middleware: what each request was a use of.
pub async fn layer(
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    let (path, get) = (req.uri().path(), req.method() == axum::http::Method::GET);
    let feature = (ON.load(Ordering::Relaxed) && a_person(req.headers(), path))
        .then(|| BOOK.doing(req.method().as_str(), path, req.uri().query().unwrap_or("")))
        .flatten()
        .flatten();
    let res = next.run(req).await;
    if let Some(f) = feature
        && let Some(what) = outcome(res.status().as_u16())
    {
        note(f, what, get);
    }
    res
}

/// What happened since, added to the file's.
fn drain_into(st: &mut State) -> bool {
    let waiting = std::mem::take(&mut *PENDING.lock().unwrap_or_else(PoisonError::into_inner));
    let any = !waiting.is_empty();
    for (n, what, at) in waiting {
        if let Some(f) = BOOK.features.get(n) {
            st.since.get_or_insert(at);
            st.features.entry(f.id.clone()).or_default().add(what, at);
        }
    }
    any
}

/// The file as it is now, with what's waiting written into it.
fn current(env: &Env) -> State {
    let _held = FILE_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let at = file(env);
    let mut st = load(&at);
    if drain_into(&mut st)
        && let Err(e) = save(&at, &st)
    {
        eprintln!("What you use: the counts weren't saved: {e}");
    }
    st
}

/// Changes the file, one writer at a time.
fn change(env: &Env, f: impl FnOnce(&mut State)) -> Result<(), String> {
    let _held = FILE_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let at = file(env);
    let mut st = load(&at);
    drain_into(&mut st);
    f(&mut st);
    save(&at, &st)?;
    ON.store(
        !st.off && crate::usage::forced_off(env).is_none(),
        Ordering::Relaxed,
    );
    Ok(())
}

/// Starts counting (the server), written down every minute.
pub fn start(env: Env) {
    if let Err(e) = change(&env, |st| {
        if !st.off {
            st.since.get_or_insert(now());
        }
    }) {
        eprintln!("What you use: nothing is counted, because its file can't be written: {e}");
        return;
    }
    let _ = std::thread::Builder::new()
        .name("feature-use".into())
        .spawn(move || {
            loop {
                std::thread::sleep(EVERY);
                current(&env);
            }
        });
}

// ------------------------------------------------------------------ what earlier use left

/// How often something happened, and when last (seconds since 1970).
#[derive(Debug, Default, Clone, Copy, PartialEq)]
struct Trace {
    n: u64,
    last: Option<u64>,
}

impl Trace {
    fn and(self, other: Trace) -> Trace {
        Trace {
            n: self.n + other.n,
            last: self.last.max(other.last),
        }
    }
}

/// A time as the databases keep them: seconds, or milliseconds in the clipboard's.
fn seconds(t: f64) -> Option<u64> {
    let t = if t > 1e11 { t / 1000.0 } else { t };
    // (between 2001 and 2286: anything else isn't a time)
    (1e9..1e10).contains(&t).then_some(t as u64)
}

fn number(v: &pycompat::Py) -> f64 {
    v.to_str().parse().unwrap_or(0.0)
}

/// The catalogue's answer; a table this archive doesn't have yet is no trace.
fn ask_catalogue(api: &Api, sql: &str) -> Vec<Vec<pycompat::Py>> {
    api.store()
        .ok()
        .and_then(|st| fusion_reads::db::rows(&st, sql, &[]).ok())
        .unwrap_or_default()
}

fn open(at: &Path) -> Option<rusqlite::Connection> {
    if !at.is_file() {
        return None;
    }
    let con = fusion_db::open_with_flags(at, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).ok()?;
    con.busy_timeout(Duration::from_secs(2)).ok()?;
    Some(con)
}

fn one_trace(con: &rusqlite::Connection, sql: &str) -> Option<Trace> {
    con.query_row(sql, [], |r| {
        Ok(Trace {
            n: r.get::<_, i64>(0)?.max(0) as u64,
            last: r.get::<_, Option<f64>>(1)?.and_then(seconds),
        })
    })
    .ok()
}

/// A name with `*` for any letters in it.
fn like(pattern: &str, name: &str) -> bool {
    match pattern.split_once('*') {
        None => pattern == name,
        Some((start, rest)) => name.strip_prefix(start).is_some_and(|left| {
            rest.is_empty()
                || left
                    .char_indices()
                    .any(|(i, _)| left.get(i..).is_some_and(|l| like(rest, l)))
        }),
    }
}

/// What was done before counting, by feature: `(by you, by its steps, its steps that failed)`.
struct Traces(Vec<(Trace, Trace, u64)>);

/// Looks in the open namespace's databases. Read-only: counts and times, never what is in them.
fn traces(api: &Api) -> Traces {
    let home = fusion_reads::api::home(api);
    let mut others: HashMap<&str, Option<rusqlite::Connection>> = HashMap::new();
    others.insert("ask", open(&home.join("ask.db")));
    others.insert("flows", open(&home.join("flows.db")));
    others.insert("clips", open(&home.join("clips").join("clips.db")));
    others.insert("spend", open(&home.join("spend.db")));
    // each step's finished work: what it made is remembered for good, its runs for a month
    let mut made: HashMap<String, Trace> = HashMap::new();
    for row in ask_catalogue(
        api,
        "SELECT step, COUNT(*), MAX(at) FROM flow_memo GROUP BY step",
    ) {
        if let [step, n, at] = row.as_slice() {
            made.insert(
                step.to_str(),
                Trace {
                    n: number(n) as u64,
                    last: seconds(number(at)),
                },
            );
        }
    }
    let mut failed: HashMap<String, u64> = HashMap::new();
    if let Some(Some(con)) = others.get("flows") {
        let spans = con
            .prepare("SELECT step, state, COUNT(*), MAX(ended) FROM spans GROUP BY step, state")
            .and_then(|mut st| {
                st.query_map([], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, i64>(2)?.max(0) as u64,
                        r.get::<_, Option<f64>>(3)?.and_then(seconds),
                    ))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()
            })
            .unwrap_or_default();
        for (step, state, n, last) in spans {
            match state.as_str() {
                "done" => {
                    let t = made.entry(step).or_default();
                    t.n = t.n.max(n);
                    t.last = t.last.max(last);
                }
                "failed" => *failed.entry(step).or_default() += n,
                _ => {}
            }
        }
    }
    let mine = |f: &Feature| {
        f.left.iter().fold(Trace::default(), |sum, l| {
            let Some((db, sql)) = l.split_once(": ") else {
                return sum;
            };
            let found = if db == "catalogue" {
                ask_catalogue(api, sql)
                    .first()
                    .and_then(|r| match r.as_slice() {
                        [n, at] => Some(Trace {
                            n: number(n) as u64,
                            last: seconds(number(at)),
                        }),
                        _ => None,
                    })
            } else {
                others
                    .get(db)
                    .and_then(Option::as_ref)
                    .and_then(|con| one_trace(con, sql))
            };
            sum.and(found.unwrap_or_default())
        })
    };
    let is_its = |f: &Feature, step: &str| f.steps.iter().any(|s| like(s, step));
    Traces(
        BOOK.features
            .iter()
            .map(|f| {
                let ran = made
                    .iter()
                    .filter(|(s, _)| is_its(f, s))
                    .fold(Trace::default(), |sum, (_, t)| sum.and(*t));
                let bad = failed.iter().filter(|(s, _)| is_its(f, s));
                (mine(f), ran, bad.map(|(_, n)| n).sum())
            })
            .collect(),
    )
}

// ------------------------------------------------------------------ what the page shows

/// One feature, everything known about its use put together.
#[derive(Debug, Clone, PartialEq, Serialize)]
struct Seen {
    id: String,
    name: String,
    place: String,
    /// Its page, when it has one of its own.
    href: Option<String>,
    /// `use`: in the last 30 days. `left`: used, not lately. `wrong`: tried, never worked. `opened`: looked at, never
    /// used. `itself`: only its own steps ran. `never`.
    state: &'static str,
    opened: u64,
    used: u64,
    wrong: u64,
    /// Used in the last 30 days, as counted.
    lately: u64,
    /// Pieces of work its steps did by themselves, and how many failed in the last month.
    ran: u64,
    ran_wrong: u64,
    /// When it was last used, or its steps last ran (seconds since 1970).
    last: Option<u64>,
    /// Still to be tried for real, as the catalogue has it.
    to_test: bool,
    /// When you said it worked for you.
    works: Option<u64>,
    /// It could be marked as working: `yes` you used it and its last try didn't fail. Else only you can say:
    /// `failed` its last try did, `started` it was started and may have failed later, `itself` only its steps ran.
    propose: Option<&'static str>,
}

fn seen(f: &Feature, st: &State, trace: &(Trace, Trace, u64), at: u64) -> Seen {
    let none = Counts::default();
    let c = st.features.get(&f.id).unwrap_or(&none);
    let (mine, ran, ran_wrong) = trace;
    let [opened, mut used, wrong] = c.total();
    let [_, mut lately, _] = c.since((at / DAY).saturating_sub(LATELY - 1));
    let [last_opened, mut last_used, last_wrong] = c.last;
    // a page with nothing to press: reading it is using it
    let only_read = f.does.is_empty() && f.steps.is_empty();
    if only_read {
        used += opened;
        lately += c.since((at / DAY).saturating_sub(LATELY - 1))[0];
        last_used = last_used.max(last_opened);
    }
    used = used.max(mine.n);
    last_used = last_used.max(mine.last);
    let recent = last_used.is_some_and(|l| at.saturating_sub(l) < LATELY * DAY);
    let state = match () {
        () if used > 0 && recent => "use",
        () if used > 0 => "left",
        () if wrong > 0 => "wrong",
        () if opened > 0 => "opened",
        () if ran.n > 0 => "itself",
        () => "never",
    };
    let to_test = f.rows.iter().any(|r| !BOOK.tested.contains(r));
    let works = st.works.get(&f.id).map(|w| w.at);
    let failed_last = last_wrong.is_some_and(|w| last_used.is_none_or(|u| w > u));
    let propose = match () {
        () if !to_test || works.is_some() => None,
        () if used > 0 && failed_last => Some("failed"),
        () if used > 0 && f.starts => Some("started"),
        () if used > 0 => Some("yes"),
        () if ran.n > 0 => Some("itself"),
        () => None,
    };
    Seen {
        id: f.id.clone(),
        name: f.name.clone(),
        place: f.place.clone(),
        href: f
            .pages
            .iter()
            .find(|p| p.starts_with('/') && !p.contains("{}"))
            .cloned(),
        state,
        opened,
        used,
        wrong,
        lately,
        ran: ran.n,
        ran_wrong: *ran_wrong,
        last: last_used.or(ran.last),
        to_test,
        works,
        propose,
    }
}

fn all_seen(api: &Api, st: &State) -> Vec<Seen> {
    let at = now();
    let Traces(traces) = traces(api);
    BOOK.features
        .iter()
        .zip(&traces)
        .map(|(f, t)| seen(f, st, t, at))
        .collect()
}

/// Since when uses are counted, and when each feature was last used or its steps last ran (seconds since 1970).
pub fn last_used(api: &Api) -> (Option<u64>, HashMap<String, u64>) {
    let st = current(&api.env);
    let last = all_seen(api, &st)
        .into_iter()
        .filter_map(|s| Some((s.id, s.last?)))
        .collect();
    (st.since, last)
}

/// Whether there's a feature with this id.
#[cfg(test)]
pub fn is_counted(id: &str) -> bool {
    BOOK.features.iter().any(|f| f.id == id)
}

/// What the page shows.
fn status(api: &Api) -> Value {
    let st = current(&api.env);
    let forced = crate::usage::forced_off(&api.env);
    json!({
        "on": !st.off && forced.is_none(),
        "forced_off": forced,
        "since": st.since,
        "features": all_seen(api, &st),
    })
}

/// The one file to hand over: the counts by feature, and what you said works. Nothing else: no address, no name, no
/// time finer than a day, nothing about this computer.
fn export(api: &Api) -> Value {
    let st = current(&api.env);
    let features: Vec<Value> = all_seen(api, &st)
        .into_iter()
        .map(|s| {
            json!({
                "id": s.id, "name": s.name, "state": s.state, "opened": s.opened, "used": s.used, "wrong": s.wrong,
                "lately": s.lately, "ran": s.ran, "ran_wrong": s.ran_wrong,
                "days_ago": s.last.map(|l| now().saturating_sub(l) / DAY),
            })
        })
        .collect();
    let works: Vec<Value> = BOOK
        .features
        .iter()
        .filter(|f| st.works.contains_key(&f.id))
        .map(|f| json!({"id": f.id, "rows": f.rows}))
        .collect();
    json!({
        "kind": "fusion-feature-use",
        "version": fusion_config::VERSION,
        "days_counted": st.since.map(|s| now().saturating_sub(s) / DAY),
        "features": features,
        "works": works,
    })
}

/// Marks features as working for you, or takes that back.
fn mark(env: &Env, ids: &[String], works: bool) -> Result<(), String> {
    let at = now();
    change(env, |st| {
        for f in BOOK.features.iter().filter(|f| ids.contains(&f.id)) {
            if works {
                st.works.insert(
                    f.id.clone(),
                    Works {
                        at,
                        version: fusion_config::VERSION.to_string(),
                    },
                );
            } else {
                st.works.remove(&f.id);
            }
        }
    })
}

/// `/api/feature-use…` (`fusion_reads::api::Extra`).
pub fn route(api: &Arc<Api>, route: &str, req: &Request) -> Option<fusion_config::Result<Reply>> {
    if !ROUTES.contains(&route) {
        return None;
    }
    let body: Value = serde_json::from_slice(&req.body).unwrap_or_default();
    let after = |r: Result<(), String>| match r {
        Ok(()) => answer(&status(api)),
        Err(e) => fail(&format!("That wasn't saved: {e}"), 500),
    };
    Some(Ok(match route {
        "GET /api/feature-use" => answer(&status(api)),
        "GET /api/feature-use/export" => answer(&export(api)),
        "PUT /api/feature-use" => match body["on"].as_bool() {
            Some(on) => after(change(&api.env, |st| {
                st.off = !on;
                if on {
                    st.since.get_or_insert(now());
                }
            })),
            None => fail("Say on: true or on: false.", 400),
        },
        "DELETE /api/feature-use" => after(change(&api.env, |st| {
            *st = State {
                off: st.off,
                since: (!st.off).then(now),
                ..State::default()
            };
        })),
        "POST /api/feature-use/opened" => {
            if ON.load(Ordering::Relaxed)
                && let Some(f) = body["at"].as_str().and_then(|at| BOOK.page(at))
            {
                note(f, What::Opened, true);
            }
            answer(&json!({"ok": true}))
        }
        _ => {
            let ids: Vec<String> = body["ids"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect();
            if ids.is_empty() {
                fail("Pick at least one feature.", 400)
            } else {
                after(mark(
                    &api.env,
                    &ids,
                    body["works"].as_bool().unwrap_or(true),
                ))
            }
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(n: Option<usize>) -> Option<&'static str> {
        n.and_then(|n| BOOK.features.get(n)).map(|f| f.id.as_str())
    }

    fn feature(name: &str) -> &'static Feature {
        BOOK.features
            .iter()
            .find(|f| f.id == name)
            .unwrap_or_else(|| panic!("no feature {name}"))
    }

    #[test]
    fn the_list_is_read_and_every_name_to_send_is_one_of_the_fixed_ones() {
        let listed: Result<Listed, _> = serde_json::from_str(include_str!("../uses.json"));
        assert!(listed.is_ok_and(|l| l.features.len() > 100 && !l.not_counted.is_empty()));
        let rows: Result<BTreeSet<String>, _> =
            serde_json::from_str(include_str!("../uses_tested.json"));
        assert!(rows.is_ok());
        for f in &BOOK.features {
            assert!(
                crate::usage::FEATURES.contains(&f.sent.as_str()),
                "{}",
                f.id
            );
        }
    }

    #[test]
    fn a_request_is_the_most_exact_features_use() {
        let doing = |m: &str, p: &str, q: &str| BOOK.doing(m, p, q).map(id);
        assert_eq!(
            doing("GET", "/api/search/all", "q=lunch&per=10"),
            Some(Some("search"))
        );
        // a count a page asks for by itself has nothing in q
        assert_eq!(doing("GET", "/api/search/all", "every=1&per=1"), None);
        assert_eq!(doing("GET", "/api/search/all", "q="), None);
        assert_eq!(
            doing("PUT", "/api/ask/settings", ""),
            Some(Some("ask-models"))
        );
        assert_eq!(doing("POST", "/api/ask", ""), Some(Some("ask")));
        assert_eq!(doing("POST", "/api/login", ""), Some(None));
        assert_eq!(doing("POST", "/api/feature-use/opened", ""), Some(None));
        assert_eq!(doing("POST", "/api/nothing-like-this", ""), None);
    }

    #[test]
    fn a_page_is_known_by_its_address_and_its_tab() {
        let page = |at: &str| id(BOOK.page(at));
        assert_eq!(page("/"), Some("home"));
        assert_eq!(page("/people/Someone%20Invented"), Some("person"));
        assert_eq!(page("/people?show=voices"), Some("voices"));
        assert_eq!(page("/workflows?tab=runs"), Some("runs"));
        assert_eq!(page("/workflows"), Some("workflows"));
        assert_eq!(page("/settings/use"), Some("use"));
        assert_eq!(page("#assistant"), Some("assistant"));
        assert_eq!(page("/no/such/page"), None);
    }

    #[test]
    fn only_a_persons_requests_count_and_a_refusal_is_not_a_failure() {
        let mut h = axum::http::HeaderMap::new();
        assert!(!a_person(&h, "/api/ask"));
        assert!(a_person(&h, "/media/4"));
        h.insert("x-fusion", axum::http::HeaderValue::from_static("1"));
        assert!(a_person(&h, "/api/ask"));
        h.insert("x-fusion-agent", axum::http::HeaderValue::from_static("a"));
        assert!(!a_person(&h, "/api/ask"));
        assert_eq!(outcome(200), Some(What::Used));
        assert_eq!(outcome(500), Some(What::Wrong));
        assert_eq!(outcome(401), None);
    }

    #[test]
    fn old_days_are_added_together_and_nothing_is_lost() {
        let mut c = Counts::default();
        let start = 1_800_000_000;
        c.add(What::Used, start);
        c.add(What::Opened, start);
        c.add(What::Used, start + (KEEP_DAYS + 5) * DAY);
        assert_eq!(c.days.len(), 1);
        assert_eq!(c.before, [1, 1, 0]);
        assert_eq!(c.total(), [1, 2, 0]);
    }

    #[test]
    fn found_then_dropped_never_opened_and_went_wrong_are_told_apart() {
        let at = 1_800_000_000;
        let none = (Trace::default(), Trace::default(), 0);
        let f = feature("ask");
        let with = |what: &[(What, u64)]| {
            let mut st = State::default();
            for (w, days_ago) in what {
                let c = st.features.entry(f.id.clone()).or_default();
                c.add(*w, at - days_ago * DAY);
            }
            st
        };
        let state = |what: &[(What, u64)]| seen(f, &with(what), &none, at).state;
        assert_eq!(state(&[]), "never");
        assert_eq!(state(&[(What::Opened, 1)]), "opened");
        assert_eq!(state(&[(What::Opened, 1), (What::Wrong, 1)]), "wrong");
        assert_eq!(state(&[(What::Used, 2)]), "use");
        assert_eq!(state(&[(What::Used, 45)]), "left");
        // from before counting: what it left
        let before = Trace {
            n: 7,
            last: Some(at - 3 * DAY),
        };
        let s = seen(f, &State::default(), &(before, Trace::default(), 0), at);
        assert_eq!((s.state, s.used), ("use", 7));
        let s = seen(f, &State::default(), &(Trace::default(), before, 2), at);
        assert_eq!((s.state, s.used, s.ran, s.ran_wrong), ("itself", 0, 7, 2));
        // a page with nothing to press is used by reading it
        let mut st = State::default();
        let home = feature("home");
        st.features
            .entry(home.id.clone())
            .or_default()
            .add(What::Opened, at);
        assert_eq!(seen(home, &st, &none, at).state, "use");
    }

    #[test]
    fn what_worked_is_proposed_until_you_say_so_and_never_when_it_failed_last() {
        let at = 1_800_000_000;
        let none = (Trace::default(), Trace::default(), 0);
        let f = Feature {
            id: "new".into(),
            name: "New".into(),
            place: "Home".into(),
            sent: "ask".into(),
            pages: Vec::new(),
            does: vec!["POST /api/new".into()],
            steps: Vec::new(),
            left: Vec::new(),
            rows: vec!["Something nobody has tried".into()],
            starts: false,
        };
        let mut st = State::default();
        assert_eq!(seen(&f, &st, &none, at).propose, None);
        let c = st.features.entry("new".into()).or_default();
        c.add(What::Used, at - 20);
        assert_eq!(seen(&f, &st, &none, at).propose, Some("yes"));
        let c = st.features.entry("new".into()).or_default();
        c.add(What::Wrong, at - 10);
        assert_eq!(seen(&f, &st, &none, at).propose, Some("failed"));
        // training that was started says nothing about how it ended
        st.features.remove("new");
        let c = st.features.entry("new".into()).or_default();
        c.add(What::Used, at);
        let training = Feature { starts: true, ..f };
        assert_eq!(seen(&training, &st, &none, at).propose, Some("started"));
        let f = training;
        st.works.insert(
            "new".into(),
            Works {
                at,
                version: "1".into(),
            },
        );
        assert_eq!(seen(&f, &st, &none, at).propose, None);
    }

    #[test]
    fn steps_are_matched_by_name_or_by_a_star() {
        assert!(like("doc.*", "doc.read"));
        assert!(like("image.ocr", "image.ocr"));
        assert!(!like("doc.*", "image.doc"));
        assert!(like("plugin.*.run", "plugin.aws.run"));
        assert_eq!(seconds(1_800_000_000_000.0), Some(1_800_000_000));
        assert_eq!(seconds(0.0), None);
    }

    #[test]
    fn it_is_kept_marked_cleared_and_turned_off_and_holds_no_address() {
        let home = PathBuf::from(std::env::var_os("TMPDIR").unwrap_or_default())
            .join(format!("feature-use-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let mut env = Env::default();
        env.set("FUSION_HOME", &home.to_string_lossy());
        env.set("PYTTS_HOME", &home.to_string_lossy());
        let person = BOOK.page("/people/Someone%20Invented");
        assert!(person.is_some());
        note(person.unwrap_or_default(), What::Opened, false);
        let st = current(&env);
        assert_eq!(st.features["person"].total(), [1, 0, 0]);
        assert!(mark(&env, &["ask".into(), "no-such".into()], true).is_ok());
        let text = std::fs::read_to_string(file(&env)).unwrap_or_default();
        assert!(!text.contains("Someone") && !text.contains("/people"));
        let st = current(&env);
        assert_eq!(st.works.keys().collect::<Vec<_>>(), ["ask"]);
        assert!(mark(&env, &["ask".into()], false).is_ok());
        assert!(current(&env).works.is_empty());
        env.set("DO_NOT_TRACK", "1");
        assert!(change(&env, |_| {}).is_ok());
        assert!(!ON.load(Ordering::Relaxed));
        let _ = std::fs::remove_dir_all(&home);
    }
}
