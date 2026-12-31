//! A person's approval as a flow node (`flow.approve`): the run waits at it until someone approves or rejects, then
//! goes on along `approved` or `rejected` (what hangs off the other port is skipped, as after an if). It pairs with
//! `control.if`/`control.switch` and the engine's `go` input.
//!
//! - **Asking.** The first time the node runs it records a request in `<home>/approvals.json` (title, message, the
//!   flow, the file, the value it was given), shows a notification in the app that opens the Approvals page, and
//!   sends a Telegram message with Approve and Reject buttons when the bot is linked and the node asks for it (the
//!   app registers the sender with [`set_messenger`]). Then it answers the engine `pending` (ADR-036's long-job
//!   reply), so the item waits without holding a worker and without counting failed tries.
//! - **Answering.** `POST /api/approvals/{id}/answer` (the Approvals page, the Telegram buttons through the app's own
//!   API, an agent) records who answered, how and when, and wakes the item (`Runner::wake_item`), so the run goes on
//!   at once instead of at its next look.
//! - **Several people.** With `people` above 1, that many have to approve before it goes on (as many saying no reject
//!   it); with `who`, only the people named can answer, one answer each. Someone signed in from elsewhere (ADR-140)
//!   answers under the name they signed in with; on this computer the person says who's answering.
//! - **Timeout.** With `timeout_minutes` set, a request nobody answered in time is decided by `on_timeout` (reject
//!   unless set to approve), and recorded as decided by the timeout.
//! - **Audit.** Every request stays in approvals.json with its answer: approved or rejected, by whom, through what
//!   (app, telegram, api, timeout), when, and an optional note. A request whose run ended first (cancelled, failed)
//!   is marked withdrawn and can't be answered.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use fusion_config::{PyError, Result};
use fusion_flow::step::{Class, Inputs, Role, Step, StepCtx, StepOutputs, StepSpec};
use fusion_flow::{ItemFilter, Port, PortType, RunId, StepError};
use fusion_reads::api::{Api, Reply, Request};
use pycompat::Py;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// The requests and their answers, in the app's home.
pub const FILE: &str = "approvals.json";

/// The API's routes (behind the app's own sign-in).
pub const ROUTES: [&str; 3] = [
    "GET /api/approvals",
    "GET /api/approvals/{id}",
    "POST /api/approvals/{id}/answer",
];

/// How often a waiting item looks again by itself (an answer wakes it at once; this is the fallback).
const LOOK_S: u64 = 300;
/// The value shown with a request, at most (characters of its JSON).
const CONTEXT_CHARS: usize = 4000;

/// pending → approved | rejected | withdrawn
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Pending,
    Approved,
    Rejected,
    /// Its run ended (cancelled, failed) before anyone answered.
    Withdrawn,
}

impl State {
    pub fn as_str(self) -> &'static str {
        match self {
            State::Pending => "pending",
            State::Approved => "approved",
            State::Rejected => "rejected",
            State::Withdrawn => "withdrawn",
        }
    }
}

/// One request and, once answered, its answer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Approval {
    pub id: i64,
    pub state: State,
    pub title: String,
    #[serde(default)]
    pub message: String,
    pub flow: String,
    pub run: String,
    pub node: String,
    pub item: i64,
    pub resource: i64,
    #[serde(default)]
    pub resource_name: Option<String>,
    /// The value the node was given (cut to a few thousand characters).
    #[serde(default)]
    pub context: Value,
    pub created: f64,
    /// When the timeout decides it (None: it waits for a person).
    #[serde(default)]
    pub deadline: Option<f64>,
    /// What the timeout decides: true approves.
    #[serde(default)]
    pub on_timeout_approve: bool,
    /// Sent to Telegram as well.
    #[serde(default)]
    pub telegram: bool,
    #[serde(default)]
    pub answered_at: Option<f64>,
    /// Who answered: "you", a Telegram name, "timeout".
    #[serde(default)]
    pub answered_by: Option<String>,
    /// How: app, telegram, api, timeout, run ended.
    #[serde(default)]
    pub answered_via: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
    /// How many have to approve (1: the first answer decides).
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub people: u32,
    /// Who can answer (empty: anyone).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub who: Vec<String>,
    /// Each person's answer, when several are asked.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub votes: Vec<Vote>,
}

/// One person's answer to a request several have to approve.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Vote {
    pub by: String,
    pub via: String,
    pub approve: bool,
    pub at: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

fn one() -> u32 {
    1
}

#[expect(clippy::trivially_copy_pass_by_ref, reason = "serde hands a reference")]
fn is_one(n: &u32) -> bool {
    *n == 1
}

/// The most people a request can need.
pub const MOST_PEOPLE: u32 = 20;

fn same_name(a: &str, b: &str) -> bool {
    // (Telegram's names come as "@ann (Telegram)")
    let plain = |s: &str| {
        let s = s.trim().to_lowercase();
        s.trim_end_matches(" (telegram)").to_string()
    };
    plain(a) == plain(b)
}

impl Approval {
    /// Whether it asks more than one person, or only certain people.
    pub fn several(&self) -> bool {
        self.people > 1 || !self.who.is_empty()
    }

    /// What the answers so far decide (None: more are needed).
    fn decided(&self) -> Option<bool> {
        let yes = self.votes.iter().filter(|v| v.approve).count();
        let no = self.votes.len() - yes;
        let need = self.people.max(1) as usize;
        if yes >= need {
            return Some(true);
        }
        let hopeless = !self.who.is_empty() && self.who.len().saturating_sub(no) < need;
        (no >= need || hopeless).then_some(false)
    }

    /// The answers so far in words: `1 of 2 have approved (Ann)`.
    pub fn so_far(&self) -> String {
        let yes: Vec<&str> = self
            .votes
            .iter()
            .filter(|v| v.approve)
            .map(|v| v.by.as_str())
            .collect();
        let mut s = format!("{} of {} have approved", yes.len(), self.people);
        if !yes.is_empty() {
            s.push_str(&format!(" ({})", yes.join(", ")));
        }
        s
    }

    /// The answer as the node puts it out on `answer`.
    pub fn answer_value(&self) -> Value {
        let mut v = json!({
            "approved": self.state == State::Approved,
            "state": self.state.as_str(),
            "by": self.answered_by,
            "via": self.answered_via,
            "at": self.answered_at,
            "note": self.note,
            "approval": self.id,
        });
        if self.several() {
            v["votes"] = json!(self.votes);
        }
        v
    }

    /// Where the app shows it.
    pub fn link(&self) -> String {
        format!("/approvals?id={}", self.id)
    }
}

#[derive(Default, Serialize, Deserialize)]
struct Book {
    #[serde(default)]
    next: i64,
    #[serde(default)]
    approvals: Vec<Approval>,
}

/// One writer at a time in this process (the app is the only one that writes approvals.json).
static BOOK: Mutex<()> = Mutex::new(());

fn path(home: &Path) -> PathBuf {
    home.join(FILE)
}

fn read(home: &Path) -> std::result::Result<Book, String> {
    match std::fs::read_to_string(path(home)) {
        Ok(t) => serde_json::from_str(&t).map_err(|e| format!("{FILE}: {e}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Book::default()),
        Err(e) => Err(format!("{}: {e}", path(home).display())),
    }
}

fn write(home: &Path, book: &Book) -> std::result::Result<(), String> {
    std::fs::create_dir_all(home).map_err(|e| format!("{}: {e}", home.display()))?;
    let text = serde_json::to_string_pretty(book).map_err(|e| e.to_string())?;
    let tmp = home.join(format!(".{FILE}.{}.tmp", std::process::id()));
    std::fs::write(&tmp, text + "\n")
        .and_then(|()| std::fs::rename(&tmp, path(home)))
        .map_err(|e| format!("{}: {e}", path(home).display()))
}

/// approvals.json changed by `f`, under the process's lock.
fn change<R>(
    home: &Path,
    f: impl FnOnce(&mut Book) -> std::result::Result<R, String>,
) -> std::result::Result<R, String> {
    let _held = BOOK.lock().unwrap_or_else(|e| e.into_inner());
    let mut book = read(home)?;
    let r = f(&mut book)?;
    write(home, &book)?;
    Ok(r)
}

fn now() -> f64 {
    fusion_catalogue::clock::time()
}

/// What a new request says (the rest is filled in by [`create`]).
pub struct Ask {
    pub title: String,
    pub message: String,
    pub flow: String,
    pub run: String,
    pub node: String,
    pub item: i64,
    pub resource: i64,
    pub resource_name: Option<String>,
    pub context: Value,
    pub timeout_s: Option<f64>,
    pub on_timeout_approve: bool,
    pub telegram: bool,
    /// How many have to approve, and who can answer (1 and nobody named: whoever answers first).
    pub people: u32,
    pub who: Vec<String>,
}

/// A new pending request; the one already made for this run's item when there is one (a crash between making it and
/// keeping the checkpoint doesn't ask twice).
pub fn create(home: &Path, ask: Ask) -> std::result::Result<(Approval, bool), String> {
    change(home, |book| {
        if let Some(a) = book
            .approvals
            .iter()
            .find(|a| a.run == ask.run && a.item == ask.item && a.node == ask.node)
        {
            return Ok((a.clone(), false));
        }
        book.next = book
            .next
            .max(book.approvals.iter().map(|a| a.id).max().unwrap_or(0))
            + 1;
        let created = now();
        let a = Approval {
            id: book.next,
            state: State::Pending,
            title: ask.title,
            message: ask.message,
            flow: ask.flow,
            run: ask.run,
            node: ask.node,
            item: ask.item,
            resource: ask.resource,
            resource_name: ask.resource_name,
            context: ask.context,
            created,
            deadline: ask.timeout_s.filter(|t| *t > 0.0).map(|t| created + t),
            on_timeout_approve: ask.on_timeout_approve,
            telegram: ask.telegram,
            answered_at: None,
            answered_by: None,
            answered_via: None,
            note: None,
            people: ask.people.clamp(1, MOST_PEOPLE),
            who: ask.who,
            votes: Vec::new(),
        };
        book.approvals.push(a.clone());
        Ok((a, true))
    })
}

/// A request no flow item waits on (item 0: a pool asking to start a rented machine, ADR-109), made and told as
/// a flow's are: the app's notification opening the Approvals page, and Telegram's buttons when `ask.telegram`.
/// Its answer is read with [`get`].
pub fn request(
    api: Option<&Arc<Api>>,
    home: &Path,
    ask: Ask,
) -> std::result::Result<Approval, String> {
    let (a, new) = create(home, Ask { item: 0, ..ask })?;
    if new {
        tell(api, &a);
    }
    Ok(a)
}

/// One request.
pub fn get(home: &Path, id: i64) -> std::result::Result<Option<Approval>, String> {
    Ok(read(home)?.approvals.into_iter().find(|a| a.id == id))
}

/// The requests, newest first: those in `state` (None: all), at most `limit`.
pub fn list(
    home: &Path,
    state: Option<State>,
    limit: usize,
) -> std::result::Result<Vec<Approval>, String> {
    let mut all = read(home)?.approvals;
    all.retain(|a| state.is_none_or(|s| a.state == s));
    all.sort_by_key(|a| std::cmp::Reverse(a.id));
    all.truncate(limit);
    Ok(all)
}

/// Why an answer wasn't taken.
#[derive(Debug, PartialEq)]
pub enum Refused {
    NotFound,
    /// Already decided (or withdrawn): the request as it stands.
    Decided(Box<Approval>),
    /// Only the people named can answer, and this isn't one of them.
    NotAsked(String, Vec<String>),
    /// This person has answered already; more people are needed.
    Answered(String),
    Io(String),
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Refused::NotFound => write!(f, "there's no such approval request"),
            Refused::Decided(a) if a.state == State::Withdrawn => write!(
                f,
                "this request was withdrawn: its run ended before anyone answered"
            ),
            Refused::Decided(a) => write!(
                f,
                "this request was already {} by {}",
                a.state.as_str(),
                a.answered_by.as_deref().unwrap_or("someone")
            ),
            Refused::NotAsked(by, who) => write!(
                f,
                "this request is for {} to answer, not {by}: answer under one of those names",
                who.join(", ")
            ),
            Refused::Answered(by) => write!(
                f,
                "{by} has answered already: someone else has to answer too"
            ),
            Refused::Io(e) => write!(f, "{e}"),
        }
    }
}

/// A person's answer to a pending request: approved (or not), by whom, through what, with an optional note. The
/// request that comes back is still pending when it needs more people. The timeout decides it whoever is asked.
/// Nothing else is done here (see [`answer`] for waking the run and telling Telegram).
pub fn decide(
    home: &Path,
    id: i64,
    approve: bool,
    by: &str,
    via: &str,
    note: Option<&str>,
) -> std::result::Result<Approval, Refused> {
    let r = change(home, |book| {
        let Some(a) = book.approvals.iter_mut().find(|a| a.id == id) else {
            return Ok(Err(Refused::NotFound));
        };
        if a.state != State::Pending {
            return Ok(Err(Refused::Decided(Box::new(a.clone()))));
        }
        let note: Option<String> = note
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .map(|n| n.chars().take(2000).collect());
        let (approve, by) = if a.several() && via != "timeout" {
            // the name as the request has it, so "ann" and "Ann" are one person
            let by = match a.who.iter().find(|w| same_name(w, by)) {
                Some(w) => w.clone(),
                None if a.who.is_empty() => by.trim().to_string(),
                None => return Ok(Err(Refused::NotAsked(by.to_string(), a.who.clone()))),
            };
            if a.votes.iter().any(|v| same_name(&v.by, &by)) {
                return Ok(Err(Refused::Answered(by)));
            }
            a.votes.push(Vote {
                by,
                via: via.to_string(),
                approve,
                at: now(),
                note: note.clone(),
            });
            let Some(yes) = a.decided() else {
                return Ok(Ok(a.clone()));
            };
            let names: Vec<&str> = a
                .votes
                .iter()
                .filter(|v| v.approve == yes)
                .map(|v| v.by.as_str())
                .collect();
            (yes, names.join(", "))
        } else {
            (approve, by.to_string())
        };
        a.state = if approve {
            State::Approved
        } else {
            State::Rejected
        };
        a.answered_at = Some(now());
        a.answered_by = Some(by);
        a.answered_via = Some(via.to_string());
        a.note = note;
        Ok(Ok(a.clone()))
    });
    match r {
        Ok(r) => r,
        Err(e) => Err(Refused::Io(e)),
    }
}

/// A pending request withdrawn (its run ended first).
fn withdraw(home: &Path, id: i64) -> std::result::Result<Option<Approval>, String> {
    change(home, |book| {
        Ok(book
            .approvals
            .iter_mut()
            .find(|a| a.id == id && a.state == State::Pending)
            .map(|a| {
                a.state = State::Withdrawn;
                a.answered_at = Some(now());
                a.answered_via = Some("run ended".into());
                a.clone()
            }))
    })
}

/// A person's (or an agent's) answer: recorded, the waiting item woken so the run goes on at once, and Telegram's
/// message updated. A request whose run has ended is withdrawn instead.
pub fn answer(
    home: &Path,
    id: i64,
    approve: bool,
    by: &str,
    via: &str,
    note: Option<&str>,
) -> std::result::Result<Approval, Refused> {
    let before = get(home, id)
        .map_err(Refused::Io)?
        .ok_or(Refused::NotFound)?;
    if before.state == State::Pending && !item_open(&before) {
        let gone = withdraw(home, id).map_err(Refused::Io)?.unwrap_or(before);
        settled(&gone);
        return Err(Refused::Decided(Box::new(gone)));
    }
    let a = decide(home, id, approve, by, via, note)?;
    if a.state == State::Pending {
        // more people are needed: the item goes on waiting
        return Ok(a);
    }
    if a.item > 0
        && let Some(runner) = fusion_flow::runner()
        && let Err(e) = runner.wake_item(a.item)
    {
        log::info!("approvals: request {id} answered; its item {}: {e}", a.item);
    }
    settled(&a);
    Ok(a)
}

/// Whether the request's item still waits in its run (true when there's no runner to ask, and for a request
/// that no flow item waits on: item 0, such as a pool asking to start a rented machine, until its time is up).
fn item_open(a: &Approval) -> bool {
    if a.item <= 0 {
        return a.deadline.is_none_or(|t| now() < t);
    }
    let Some(runner) = fusion_flow::runner() else {
        return true;
    };
    let filter = ItemFilter {
        ids: vec![a.item],
        ..ItemFilter::default()
    };
    match runner.items(&RunId(a.run.clone()), &filter, None, 1) {
        Ok(items) => items.first().is_some_and(|i| {
            fusion_flow::ItemState::parse(&i.state).is_some_and(|s| !s.is_terminal())
        }),
        Err(_) => true,
    }
}

/// Withdraws what these parts of Fusion asked before it was started again: what waited for the answer is gone, and a
/// yes would do nothing.
pub fn started_again(home: &Path, flows: &[&str]) {
    let Ok(pending) = list(home, Some(State::Pending), usize::MAX) else {
        return;
    };
    for a in pending {
        if a.item <= 0
            && flows.contains(&a.flow.as_str())
            && let Ok(Some(gone)) = withdraw(home, a.id)
        {
            settled(&gone);
        }
    }
}

/// Pending requests whose run has ended, withdrawn (as the list is read).
fn sweep(home: &Path) {
    let Ok(pending) = list(home, Some(State::Pending), usize::MAX) else {
        return;
    };
    for a in pending {
        if !item_open(&a)
            && let Ok(Some(gone)) = withdraw(home, a.id)
        {
            settled(&gone);
        }
    }
}

// ------------------------------------------------------------------------------------------------ telling people

/// What sends requests to Telegram (the app registers the bot).
pub trait Messenger: Send + Sync {
    /// A new request, with Approve and Reject buttons.
    fn ask(&self, a: &Approval);
    /// A request decided or withdrawn: its message says so, the buttons gone.
    fn settled(&self, a: &Approval);
}

static MESSENGER: OnceLock<Arc<dyn Messenger>> = OnceLock::new();

/// Tell `m` of every request from now on, process-wide (the first one set stays).
pub fn set_messenger(m: Arc<dyn Messenger>) {
    let _ = MESSENGER.set(m);
}

fn settled(a: &Approval) {
    if a.telegram
        && let Some(m) = MESSENGER.get()
    {
        m.settled(a);
    }
}

/// A new request told: the app's notification (it opens the Approvals page) and Telegram's buttons.
fn tell(api: Option<&Arc<Api>>, a: &Approval) {
    if let Some(api) = api
        && let Some(n) = fusion_reads::notify::get(api)
    {
        let title = a.title.clone();
        let body = notification_body(a);
        let link = a.link();
        let render =
            move |_: i64, _: &pycompat::Dict| (title.clone(), body.clone(), Some(link.clone()));
        let mut data = pycompat::Dict::new();
        data.insert(Py::Str("approval".into()), Py::Int(a.id.into()));
        n.add(
            "approval",
            &format!("approval:{}", a.id),
            &render,
            data,
            fusion_reads::notify::More {
                level: Some("both".into()),
                ..fusion_reads::notify::More::default()
            },
        );
    }
    if a.telegram
        && let Some(m) = MESSENGER.get()
    {
        m.ask(a);
    }
}

fn notification_body(a: &Approval) -> String {
    let mut lines = Vec::new();
    if !a.message.trim().is_empty() {
        lines.push(a.message.trim().to_string());
    }
    // (what Fusion does itself says so in its message: there's no such flow to open)
    let flow = !["assistant", "routines", "Using apps"].contains(&a.flow.as_str());
    let on = [
        flow.then(|| format!("Flow {}", a.flow)),
        a.resource_name.as_ref().map(|n| format!("file {n}")),
    ];
    let on: Vec<String> = on.into_iter().flatten().collect();
    if !on.is_empty() {
        lines.push(on.join(", "));
    }
    if !a.who.is_empty() {
        lines.push(format!(
            "For {} to answer; {} must approve.",
            a.who.join(", "),
            a.people
        ));
    } else if a.people > 1 {
        lines.push(format!("{} people must approve.", a.people));
    }
    if let Some(d) = a.deadline {
        let mins = ((d - a.created) / 60.0).round().max(1.0);
        lines.push(format!(
            "If nobody answers in {mins:.0} min it is {}.",
            if a.on_timeout_approve {
                "approved"
            } else {
                "rejected"
            }
        ));
    }
    lines.join("\n")
}

// ------------------------------------------------------------------------------------------------ the node

/// `flow.approve`: wait for a person to approve or reject.
pub struct Approve {
    spec: StepSpec,
}

impl Approve {
    pub fn new() -> Approve {
        Approve {
            spec: StepSpec::new("flow.approve", 1, Class::Cpu)
                .title("Ask a person to approve")
                .doc(
                    "Stops the run here until a person approves or rejects, then passes the value on `approved` or \
                     `rejected` (what hangs off the other port is skipped). The request shows as a notification that \
                     opens the Approvals page, and as a Telegram message with Approve and Reject buttons when the bot \
                     is linked. Several people can be needed (`people`), or only certain ones asked (`who`). With a timeout, a request nobody answers in time is decided by `on_timeout`. Who \
                     answered, how and when is kept, and comes out on `answer`.",
                )
                .group("control")
                .role(Role::Control)
                .input(
                    Port::new("value", PortType::Any)
                        .optional()
                        .doc("what the person is asked about, shown with the request and passed on"),
                )
                .output(Port::new("approved", PortType::Any).doc("the value, when approved"))
                .output(Port::new("rejected", PortType::Any).doc("the value, when rejected"))
                .output(
                    Port::new("answer", PortType::Json)
                        .doc("{approved, state, by, via, at, note}: who answered, how and when"),
                )
                .params(json!({
                    "type": "object",
                    "properties": {
                        "title": {"type": "string", "default": "",
                                  "description": "the question (empty: \"Go on with <flow> for <file>?\"); {file} and {flow} are filled in"},
                        "message": {"type": "string", "default": "",
                                    "description": "more for the person to read; {file}, {flow} and {value} are filled in. With {value} and no value, nobody is asked"},
                        "people": {"type": "integer", "title": "People who must approve", "default": 1, "minimum": 1, "maximum": MOST_PEOPLE,
                                   "description": "how many have to approve before it goes on; as many saying no reject it"},
                        "who": {"type": "array", "title": "Who can answer", "items": {"type": "string"}, "default": [],
                                "description": "only these people, by name (someone signed in from elsewhere: the name or email they sign in with); empty: anyone"},
                        "timeout_minutes": {"type": "number", "default": 0, "minimum": 0,
                                            "description": "decide by itself after this long (0: wait for a person)"},
                        "on_timeout": {"type": "string", "enum": ["reject", "approve"], "default": "reject",
                                       "description": "what a timeout decides"},
                        "telegram": {"type": "boolean", "default": true,
                                     "description": "also ask in Telegram, with buttons (when the bot is linked)"}
                    }
                }))
                .memo(false),
        }
    }
}

impl Default for Approve {
    fn default() -> Self {
        Approve::new()
    }
}

/// The people named, each once.
fn names(v: Option<&Value>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for n in v.and_then(Value::as_array).into_iter().flatten() {
        let n = n.as_str().unwrap_or("").trim();
        if !n.is_empty() && !out.iter().any(|o| same_name(o, n)) {
            out.push(n.to_string());
        }
    }
    out
}

/// The value as text for a message: a string as it is, anything else as JSON.
fn value_text(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn fill(template: &str, file: &str, flow: &str, value: &Value) -> String {
    template
        .replace("{file}", file)
        .replace("{flow}", flow)
        .replace("{value}", &value_text(value))
}

/// The question is about a value, and there is none (an agent that found nothing to do): nobody is asked.
fn nothing_to_ask(params: &Value, value: &Value) -> bool {
    value.is_null()
        && params["message"]
            .as_str()
            .is_some_and(|m| m.contains("{value}"))
}

/// The value kept with a request: cut when it's long.
fn context_of(v: &Value) -> Value {
    let text = v.to_string();
    if text.chars().count() <= CONTEXT_CHARS {
        return v.clone();
    }
    Value::String(format!(
        "{}… (cut)",
        value_text(v)
            .chars()
            .take(CONTEXT_CHARS)
            .collect::<String>()
    ))
}

fn home_of(ctx: &StepCtx<'_>) -> Option<(PathBuf, Arc<Api>)> {
    let app = crate::app_of(ctx.env)?;
    Some((fusion_reads::api::home(&app.api), app.api.clone()))
}

#[async_trait::async_trait]
impl Step for Approve {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(
        &self,
        ctx: StepCtx<'_>,
        inputs: Inputs,
    ) -> std::result::Result<StepOutputs, StepError> {
        let Some((home, api)) = home_of(&ctx) else {
            return Err(StepError::permanent(
                "asking a person needs the app (its Approvals page and notifications)",
            )
            .with_kind("host"));
        };
        let value = inputs.get("value").cloned().unwrap_or(Value::Null);
        if nothing_to_ask(ctx.params, &value) {
            return Ok(StepOutputs::default());
        }
        let kept = ctx
            .checkpoint
            .load()
            .and_then(|c| c.get("approval").and_then(Value::as_i64));
        let a = match kept.map(|id| get(&home, id)) {
            Some(Ok(Some(a))) => a,
            Some(Err(e)) => return Err(StepError::transient(e).with_kind("approvals")),
            // asked before but the request is gone (approvals.json cleared): asked again
            Some(Ok(None)) | None => {
                let flow = fusion_flow::runner()
                    .and_then(|r| r.run_info(ctx.run).ok())
                    .map(|i| i.flow)
                    .unwrap_or_else(|| ctx.run.as_str().to_string());
                let file = ctx
                    .resource
                    .name
                    .clone()
                    .unwrap_or_else(|| format!("x{}", ctx.resource.id));
                let p = ctx.params;
                let text = |k: &str| {
                    p.get(k)
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .trim()
                        .to_string()
                };
                let title = match text("title") {
                    t if t.is_empty() => format!("Go on with {flow} for {file}?"),
                    t => fill(&t, &file, &flow, &Value::Null),
                };
                let message = fill(&text("message"), &file, &flow, &value);
                let minutes = p
                    .get("timeout_minutes")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0);
                let (a, fresh) = create(
                    &home,
                    Ask {
                        title,
                        message,
                        flow,
                        run: ctx.run.as_str().to_string(),
                        node: ctx.node.to_string(),
                        item: ctx.item,
                        resource: ctx.resource.id,
                        resource_name: ctx.resource.name.clone(),
                        context: context_of(&value),
                        timeout_s: (minutes > 0.0).then_some(minutes * 60.0),
                        on_timeout_approve: text("on_timeout") == "approve",
                        telegram: p.get("telegram").and_then(Value::as_bool).unwrap_or(true),
                        people: p
                            .get("people")
                            .and_then(Value::as_u64)
                            .and_then(|n| u32::try_from(n).ok())
                            .unwrap_or(1),
                        who: names(p.get("who")),
                    },
                )
                .map_err(|e| StepError::transient(e).with_kind("approvals"))?;
                ctx.checkpoint.save(&json!({"approval": a.id}))?;
                if fresh {
                    tell(Some(&api), &a);
                }
                a
            }
        };
        let a = match (a.state, a.deadline) {
            (State::Pending, Some(d)) if now() >= d => {
                match decide(
                    &home,
                    a.id,
                    a.on_timeout_approve,
                    "timeout",
                    "timeout",
                    None,
                ) {
                    Ok(a) => {
                        settled(&a);
                        a
                    }
                    Err(Refused::Decided(a)) => *a,
                    Err(e) => {
                        return Err(StepError::transient(e.to_string()).with_kind("approvals"));
                    }
                }
            }
            _ => a,
        };
        match a.state {
            State::Pending => {
                let wait = a
                    .deadline
                    .map(|d| (d - now()).ceil().max(1.0) as u64)
                    .unwrap_or(LOOK_S)
                    .min(LOOK_S);
                Err(StepError::pending(
                    wait,
                    if a.several() {
                        format!("approval request {}: {}", a.id, a.so_far())
                    } else {
                        format!(
                            "waiting for a person to approve request {} (Approvals page or Telegram)",
                            a.id
                        )
                    },
                ))
            }
            State::Withdrawn => Err(StepError::permanent(format!(
                "approval request {} was withdrawn",
                a.id
            ))
            .with_kind("approvals")),
            State::Approved | State::Rejected => {
                let v = if value.is_null() {
                    Value::Bool(true)
                } else {
                    value
                };
                let yes = a.state == State::Approved;
                Ok(StepOutputs::default()
                    .value("approved", if yes { v.clone() } else { Value::Null })
                    .value("rejected", if yes { Value::Null } else { v })
                    .value("answer", a.answer_value()))
            }
        }
    }
}

// ------------------------------------------------------------------------------------------------ the API

/// A route of these, answered; None for any other (`fusion_reads::api::add_handler`).
pub fn route(api: &Arc<Api>, route: &str, req: &Request) -> Option<Result<Reply>> {
    if !ROUTES.contains(&route) {
        return None;
    }
    Some(handle(api, route, req))
}

fn ok(v: Value) -> Result<Reply> {
    Ok(Reply::ok(fusion_resources::model::py_of_json(&v)))
}

fn io(e: String) -> PyError {
    PyError::new("OSError", e)
}

fn handle(api: &Arc<Api>, route: &str, req: &Request) -> Result<Reply> {
    let home = fusion_reads::api::home(api);
    match route {
        "GET /api/approvals" => {
            sweep(&home);
            let state = match req.q("state").unwrap_or("all") {
                "all" | "" => None,
                "pending" => Some(State::Pending),
                "approved" => Some(State::Approved),
                "rejected" => Some(State::Rejected),
                "withdrawn" => Some(State::Withdrawn),
                other => {
                    return Err(PyError::new(
                        "ValueError",
                        format!(
                            "state: one of all, pending, approved, rejected, withdrawn (not {other})"
                        ),
                    ));
                }
            };
            let limit = req.int_query("limit", 200)?.clamp(1, 5000) as usize;
            let items = list(&home, state, limit).map_err(io)?;
            let pending = list(&home, Some(State::Pending), usize::MAX)
                .map_err(io)?
                .len();
            ok(json!({"approvals": items, "pending": pending}))
        }
        "GET /api/approvals/{id}" => {
            let id = req.int_param("id")?;
            match get(&home, id).map_err(io)? {
                Some(a) => ok(json!({"approval": a})),
                None => Err(PyError::new(
                    "LookupError",
                    format!("no approval request {id}"),
                )),
            }
        }
        "POST /api/approvals/{id}/answer" => {
            let id = req.int_param("id")?;
            let b: Value = if req.body.is_empty() {
                json!({})
            } else {
                serde_json::from_slice(&req.body)
                    .map_err(|e| PyError::new("ValueError", format!("the body isn't JSON: {e}")))?
            };
            let Some(approve) = b.get("approve").and_then(Value::as_bool) else {
                return Err(PyError::new(
                    "ValueError",
                    "approve: true to approve, false to reject",
                ));
            };
            let s = |k: &str| {
                b.get(k)
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|t| !t.is_empty())
            };
            let via = match s("via").unwrap_or("app") {
                v @ ("app" | "telegram" | "api" | "notification") => v,
                other => {
                    return Err(PyError::new(
                        "ValueError",
                        format!("via: app, notification, telegram or api (not {other})"),
                    ));
                }
            };
            // through the tunnel, the name signed in with counts, not the one the page sends
            let by = match (req.header("x-fusion-via"), req.header("x-fusion-who")) {
                (Some("tunnel"), Some(who)) if !who.trim().is_empty() => who.trim(),
                (Some("tunnel"), _) => "someone signed in from elsewhere",
                _ => s("by").unwrap_or("you"),
            };
            let by: String = by.chars().take(200).collect();
            match answer(&home, id, approve, &by, via, s("note")) {
                Ok(a) => ok(json!({"ok": true, "approval": a})),
                Err(Refused::NotFound) => Err(PyError::new(
                    "LookupError",
                    format!("no approval request {id}"),
                )),
                Err(e @ (Refused::Decided(_) | Refused::NotAsked(..) | Refused::Answered(_))) => {
                    Err(PyError::new("ValueError", e.to_string()))
                }
                Err(Refused::Io(e)) => Err(io(e)),
            }
        }
        _ => Err(PyError::new("LookupError", route.to_string())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn home(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "fusion-approvals-{name}-{}-{}",
            std::process::id(),
            fastrand::u32(..)
        ));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn ask(item: i64, timeout_s: Option<f64>) -> Ask {
        Ask {
            title: "Go on?".into(),
            message: "".into(),
            flow: "f".into(),
            run: "r1".into(),
            node: "ok".into(),
            item,
            resource: 7,
            resource_name: Some("a.wav".into()),
            context: json!({"n": 1}),
            timeout_s,
            on_timeout_approve: false,
            telegram: false,
            people: 1,
            who: Vec::new(),
        }
    }

    #[test]
    fn requests_are_made_once_answered_once_and_kept() {
        let h = home("book");
        let (a, fresh) = create(&h, ask(1, None)).unwrap();
        assert!(fresh);
        assert_eq!((a.id, a.state), (1, State::Pending));
        // the same item asks again (a crash before its checkpoint): the same request
        let (again, fresh) = create(&h, ask(1, None)).unwrap();
        assert!(!fresh);
        assert_eq!(again.id, 1);
        let (b, _) = create(&h, ask(2, Some(60.0))).unwrap();
        assert_eq!(b.id, 2);
        assert!(b.deadline.is_some_and(|d| d > b.created));

        let done = decide(&h, 1, true, "Telegram @me", "telegram", Some(" fine ")).unwrap();
        assert_eq!(done.state, State::Approved);
        assert_eq!(done.answered_by.as_deref(), Some("Telegram @me"));
        assert_eq!(done.answered_via.as_deref(), Some("telegram"));
        assert_eq!(done.note.as_deref(), Some("fine"));
        assert!(done.answered_at.is_some());
        // a second answer is refused, saying who answered first
        let refused = decide(&h, 1, false, "you", "app", None).unwrap_err();
        assert!(
            refused
                .to_string()
                .contains("already approved by Telegram @me"),
            "{refused}"
        );
        assert_eq!(
            decide(&h, 99, true, "you", "app", None),
            Err(Refused::NotFound)
        );

        assert_eq!(list(&h, Some(State::Pending), 10).unwrap().len(), 1);
        let all = list(&h, None, 10).unwrap();
        assert_eq!(all.iter().map(|a| a.id).collect::<Vec<_>>(), vec![2, 1]);
        // kept on disk: read back as it was
        assert_eq!(get(&h, 1).unwrap(), Some(done.clone()));
        assert_eq!(done.answer_value()["approved"], json!(true));
        let _ = std::fs::remove_dir_all(&h);
    }

    #[test]
    fn several_people_approve_one_answer_each() {
        let h = home("several");
        let two = |item, who: &[&str]| Ask {
            people: 2,
            who: who.iter().map(|w| (*w).to_string()).collect(),
            ..ask(item, None)
        };
        let say = |id, yes, by| decide(&h, id, yes, by, "app", None);
        let (a, _) = create(&h, two(1, &[])).unwrap();
        let half = say(a.id, true, "Ann").unwrap();
        assert_eq!(half.state, State::Pending);
        assert_eq!(half.so_far(), "1 of 2 have approved (Ann)");
        assert_eq!(
            say(a.id, true, " ann "),
            Err(Refused::Answered("ann".into()))
        );
        assert_eq!(say(a.id, false, "Bo").unwrap().state, State::Pending);
        let done = say(a.id, true, "Cy").unwrap();
        assert_eq!(done.state, State::Approved);
        assert_eq!(done.answered_by.as_deref(), Some("Ann, Cy"));
        assert_eq!(
            done.answer_value()["votes"].as_array().map(Vec::len),
            Some(3)
        );
        assert_eq!(get(&h, a.id).unwrap(), Some(done));

        // only the people named, and one no is enough when the rest can't make up the number
        let (b, _) = create(&h, two(2, &["Ann", "Bo"])).unwrap();
        assert!(matches!(say(b.id, true, "Cy"), Err(Refused::NotAsked(..))));
        assert_eq!(say(b.id, true, "ANN").unwrap().votes[0].by, "Ann");
        let no = say(b.id, false, "Bo").unwrap();
        assert_eq!(no.state, State::Rejected);
        assert_eq!(no.answered_by.as_deref(), Some("Bo"));

        // the timeout decides whoever is asked
        let (c, _) = create(&h, two(3, &["Ann", "Bo"])).unwrap();
        let t = decide(&h, c.id, true, "timeout", "timeout", None).unwrap();
        assert_eq!((t.state, t.votes.len()), (State::Approved, 0));
        // a request made before several could be asked reads as it did
        let old: Approval = serde_json::from_value(
            json!({"id": 1, "state": "pending", "title": "t", "flow": "f", "run": "r",
            "node": "n", "item": 1, "resource": 1, "created": 0.0}),
        )
        .unwrap();
        assert!(old.people == 1 && !old.several());
        let _ = std::fs::remove_dir_all(&h);
    }

    #[test]
    fn a_request_no_flow_item_waits_on_is_answered_not_withdrawn() {
        let h = home("pool");
        let a = request(
            None,
            &h,
            Ask {
                run: "pool:gpu:1".into(),
                ..ask(55, None)
            },
        )
        .unwrap();
        assert_eq!(a.item, 0);
        assert!(item_open(&a));
        sweep(&h);
        assert_eq!(
            get(&h, a.id).unwrap().map(|x| x.state),
            Some(State::Pending)
        );
        let done = answer(&h, a.id, true, "you", "app", None).unwrap();
        assert_eq!(done.state, State::Approved);
        let _ = std::fs::remove_dir_all(&h);
    }

    #[test]
    fn a_question_about_nothing_isnt_asked() {
        let p = json!({"title": "Bills", "message": "{value}"});
        assert!(nothing_to_ask(&p, &Value::Null));
        assert!(!nothing_to_ask(&p, &json!("Add a to-do")));
        assert!(!nothing_to_ask(
            &json!({"message": "Print it?"}),
            &Value::Null
        ));
    }

    #[test]
    fn a_yes_that_nothing_waits_for_isnt_taken() {
        let h = home("gone");
        let make = |flow: &str, run: &str, left: f64| {
            let ask = Ask {
                flow: flow.into(),
                run: run.into(),
                ..ask(0, Some(left))
            };
            request(None, &h, ask).unwrap().id
        };
        let (late, before, pool) = (
            make("assistant", "q1", 0.001),
            make("assistant", "q2", 600.0),
            make("pool", "q3", 600.0),
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
        assert!(answer(&h, late, true, "you", "app", None).is_err());
        started_again(&h, &["assistant"]);
        assert!(answer(&h, before, true, "you", "app", None).is_err());
        assert!(answer(&h, pool, true, "you", "app", None).is_ok());
        let _ = std::fs::remove_dir_all(&h);
    }

    #[test]
    fn the_message_fills_in_the_file_flow_and_value() {
        assert_eq!(
            fill(
                "Send {file} from {flow}: {value}",
                "a.wav",
                "mail",
                &json!("hi")
            ),
            "Send a.wav from mail: hi"
        );
        assert_eq!(fill("{value}", "", "", &json!({"a": 1})), "{\"a\":1}");
        let long = Value::String("x".repeat(CONTEXT_CHARS + 10));
        assert!(
            context_of(&long)
                .as_str()
                .is_some_and(|s| s.ends_with("(cut)"))
        );
    }
}
