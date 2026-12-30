//! Writing email and sending it (ADR-196). A message being written is a row of `mail_drafts`, kept as it's typed; its
//! files are in `<home>/mail/drafts/<id>/`. Sending waits a few seconds first, so it can be taken back, or until the
//! time the person picked; then the outbox's own thread hands it to the account's server.
//!
//! Only a person's own press sends to other people: no step, no assistant and no connected app has a way here
//! (`rust/actions`' `never`), and [`crate::send`] writes only to the account's own address. The one other way in is
//! [`event`], for the guests of an event the person asks people to: an AI's change of one asks them first (ADR-228).
//!
//! A message is never sent twice: one that may or may not have gone (Fusion closed, or the connection dropped, while
//! the server had it) is `unsure`, and only the person says to send it again.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, LazyLock, Mutex};
use std::time::Duration;

use fusion_catalogue::Store;
use fusion_config::{PyError, Result};
use fusion_reads::api::Api;
use fusion_reads::db;
use lettre::message::header::ContentType;
use lettre::message::{Attachment, Mailbox, Mailboxes, MultiPart, SinglePart};
use lettre::{Message, Transport};
use pycompat::{Dict, Py};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::parse::{self, Who};
use crate::settings::{self, Account};
use crate::{answer, boxes, hands, html, inbox, people, relevance, send, watch};

/// How long a message waits before it goes, so it can be taken back, in seconds.
pub const TAKE_BACK: f64 = 10.0;
/// The most people one message goes to.
const MOST_PEOPLE: usize = 200;
/// The longest thing written, in bytes.
const MOST_WRITTEN: usize = 8 << 20;

fn text(s: &str) -> Py {
    Py::Str(s.into())
}

fn int(i: i64) -> Py {
    Py::Int(i.into())
}

fn now() -> f64 {
    fusion_catalogue::clock::time()
}

fn bad(m: impl Into<String>) -> PyError {
    PyError::new("ValueError", m.into())
}

fn get_s(r: &Dict, k: &str) -> String {
    match db::at(r, k) {
        Py::Str(s) => s.to_string(),
        _ => String::new(),
    }
}

fn get_i(r: &Dict, k: &str) -> Option<i64> {
    db::i(db::at(r, k))
}

fn get_f(r: &Dict, k: &str) -> Option<f64> {
    fusion_reads::py::number(db::at(r, k))
}

/// A file that goes with a message.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Goes {
    name: String,
    mime: String,
    size: u64,
    /// Its name in the draft's folder.
    file: String,
}

fn files_of(r: &Dict) -> Vec<Goes> {
    serde_json::from_str(&get_s(r, "files")).unwrap_or_default()
}

fn folder(home: &Path, id: i64) -> PathBuf {
    home.join(settings::DIR).join("drafts").join(id.to_string())
}

fn row(st: &Store, id: i64) -> Result<Dict> {
    people::ensure(st)?;
    db::one(st, "SELECT * FROM mail_drafts WHERE id = ?", &[int(id)])?
        .ok_or_else(|| PyError::new("KeyError", format!("no draft {id}")))
}

fn shown(r: &Dict) -> Value {
    let files: Vec<Value> = files_of(r)
        .iter()
        .enumerate()
        .map(|(i, f)| json!({"n": i + 1, "name": f.name, "mime": f.mime, "size": f.size}))
        .collect();
    let quoted = get_s(r, "quoted");
    let nothing = |k: &str| Some(get_s(r, k)).filter(|t| !t.is_empty());
    json!({
        "id": get_i(r, "id"), "account": get_s(r, "account"), "mode": get_s(r, "mode"),
        "about": get_i(r, "about"),
        "to": get_s(r, "to_list"), "cc": get_s(r, "cc_list"), "bcc": get_s(r, "bcc_list"),
        "subject": get_s(r, "subject"), "html": get_s(r, "html"),
        // (shown without the web's pictures; it's sent with them)
        "quoted": html::clean(&quoted, &[], false).html,
        "snippet": get_s(r, "text").split_whitespace().take(40).collect::<Vec<_>>().join(" "),
        "files": files, "state": get_s(r, "state"), "send_at": get_f(r, "send_at"),
        "remind": get_i(r, "remind"), "error": nothing("error"), "sent_id": get_i(r, "sent_id"), "updated": get_f(r, "updated"),
    })
}

/// A message begun and left with nothing written: it isn't shown, and it goes after a day.
pub(crate) const UNTOUCHED: &str = "state = 'draft' AND updated = created AND mode <> 'draft'";

/// What's being written, what waits to go and what didn't, the newest first.
pub fn list(st: &Store) -> Result<Value> {
    people::ensure(st)?;
    let rows = db::all(
        st,
        &format!(
            "SELECT * FROM mail_drafts WHERE state <> 'sent' AND NOT ({UNTOUCHED}) ORDER BY updated DESC LIMIT 500"
        ),
        &[],
    )?;
    Ok(json!({"drafts": rows.iter().map(shown).collect::<Vec<_>>()}))
}

pub fn get(st: &Store, id: i64) -> Result<Value> {
    Ok(shown(&row(st, id)?))
}

// ------------------------------------------------------------------------------------------------ starting

/// `5 October 2026 at 09:30`, on a clock `off` seconds from UTC.
fn when(at: i64, off: i64) -> String {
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
    let t = at + off;
    let (days, secs) = (t.div_euclid(86400), t.rem_euclid(86400));
    // (Howard Hinnant's days to a date)
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    let name = usize::try_from(m - 1)
        .ok()
        .and_then(|i| MONTHS.get(i))
        .copied()
        .unwrap_or_default();
    format!(
        "{d} {name} {y} at {:02}:{:02}",
        secs / 3600,
        secs % 3600 / 60
    )
}

fn names(list: &[Who]) -> String {
    list.iter().map(who).collect::<Vec<_>>().join(", ")
}

/// Someone as a mail header takes them: the name in quotes when it has to be.
fn who(w: &Who) -> String {
    match (&w.name, w.address.parse::<lettre::Address>()) {
        (Some(n), Ok(a)) => Mailbox::new(Some(n.clone()), a).to_string(),
        _ => w.address.clone(),
    }
}

/// `Re: ` or `Fwd: ` before a subject that doesn't have it.
fn subject(before: &str, s: Option<&str>) -> String {
    let s = s.unwrap_or_default().trim();
    let low = s.to_lowercase();
    let has = match before {
        "Re" => low.starts_with("re:"),
        _ => low.starts_with("fwd:") || low.starts_with("fw:"),
    };
    if has {
        s.to_string()
    } else {
        format!("{before}: {s}").trim_end().to_string()
    }
}

/// Which account writes: the one asked for, else the one the message came to, else the first that can.
fn writer(home: &Path, asked: Option<&str>, came_to: Option<&str>) -> Result<Account> {
    let set = settings::load(home);
    let named = |id: &str| settings::find(&set, id).cloned();
    if let Some(a) = asked.filter(|a| !a.is_empty()) {
        return named(a).ok_or_else(|| bad(format!("there's no email account called {a}")));
    }
    if let Some(a) = came_to
        .and_then(named)
        .filter(|a| settings::has_secret(home, &a.id))
    {
        return Ok(a);
    }
    send::account(home, None).map_err(|_| {
        bad("Add an email account first: Fusion sends from it. It's under Email › Accounts.")
    })
}

/// A message begun: empty, or an answer to, or a passing on of, or a carrying on with, message `about`. One already
/// begun for the same message is given back instead.
pub fn begin(st: &Store, home: &Path, b: &Map<String, Value>) -> Result<Value> {
    people::ensure(st)?;
    let s = |k: &str| b.get(k).and_then(Value::as_str).unwrap_or_default();
    let mode = match s("mode") {
        "" => "new",
        m @ ("new" | "reply" | "all" | "forward" | "draft") => m,
        m => {
            return Err(bad(format!(
                "mode: new, reply, all, forward or draft, not {m:?}"
            )));
        }
    };
    let off = b.get("off").and_then(Value::as_i64).unwrap_or(0);
    let about = b.get("about").and_then(Value::as_i64);
    if mode == "new" {
        let a = writer(home, Some(s("account")), None)?;
        let id = insert(
            st,
            &a,
            mode,
            None,
            [s("to"), s("cc"), s("bcc")],
            s("subject"),
            &(html::written(s("html")) + &signed(&a)),
            "",
        )?;
        if !s("html").is_empty() || !s("subject").is_empty() {
            touched(st, id)?;
        }
        return get(st, id);
    }
    let about = about.ok_or_else(|| bad("about: the message it answers"))?;
    let m = inbox::row(st, about)?;
    if s("html").is_empty()
        && let Some(r) = db::one(
            st,
            "SELECT id FROM mail_drafts WHERE about = ? AND mode = ? AND state = 'draft' ORDER BY id DESC LIMIT 1",
            &[int(about), text(mode)],
        )?
        && let Some(id) = get_i(&r, "id")
    {
        return get(st, id);
    }
    let raw = fusion_crypt::door::read(get_s(&m, "path"))
        .map_err(|e| PyError::new("OSError", format!("the message's file can't be read: {e}")))?;
    let e = parse::parse(&raw).map_err(|e| bad(e.to_string()))?;
    let look = parse::look(&raw);
    let a = writer(home, Some(s("account")), Some(&get_s(&m, "account")))?;
    let mut mine = boxes::mine(&settings::load(home));
    mine.insert(a.user.trim().to_lowercase());
    let body = match &look.html {
        Some(h) => html::clean(h, &look.inline, true).html,
        None => html::of_text(&e.body),
    };
    let subject_was = e.subject.as_deref();
    let id = match mode {
        "draft" => insert(
            st,
            &a,
            mode,
            Some(about),
            [&names(&e.to), &names(&e.cc), &names(&e.bcc)],
            subject_was.unwrap_or_default(),
            &html::written(&body),
            "",
        )?,
        "forward" => {
            let line = |k: &str, v: &str| {
                if v.is_empty() {
                    String::new()
                } else {
                    format!("<br>{k}: {}", html::escaped(v))
                }
            };
            let quoted = format!(
                "<div>---------- Forwarded message ----------{}{}{}{}{}</div><br>{body}",
                line("From", &names(&e.from)),
                line("Date", &e.date.map(|d| when(d, off)).unwrap_or_default()),
                line("Subject", subject_was.unwrap_or_default()),
                line("To", &names(&e.to)),
                line("Cc", &names(&e.cc)),
            );
            insert(
                st,
                &a,
                mode,
                Some(about),
                ["", "", ""],
                &subject("Fwd", subject_was),
                &(html::written(s("html")) + &signed(&a)),
                &quoted,
            )?
        }
        _ => {
            let own = e.from.iter().any(|w| mine.contains(&w.address));
            let to: Vec<Who> = if own {
                // (an answer to one's own message goes on to who it was to)
                e.to.clone()
            } else if e.reply_to.is_empty() {
                e.from.clone()
            } else {
                e.reply_to.clone()
            };
            let mut cc: Vec<Who> = Vec::new();
            if mode == "all" {
                let more = if own { &e.cc[..] } else { &e.to[..] };
                let rest = if own { &[][..] } else { &e.cc[..] };
                for w in more.iter().chain(rest) {
                    if !mine.contains(&w.address)
                        && !to.iter().chain(&cc).any(|x| x.address == w.address)
                    {
                        cc.push(w.clone());
                    }
                }
            }
            let by = e
                .from
                .first()
                .map(|w| w.name.clone().unwrap_or_else(|| w.address.clone()))
                .unwrap_or_default();
            let intro = match e.date {
                Some(d) => format!("On {}, {by} wrote:", when(d, off)),
                None => format!("{by} wrote:"),
            };
            let quoted = format!(
                "<div>{}</div><blockquote style=\"margin:0 0 0 8px;padding-left:12px;border-left:2px solid #ccc\">\
                 {body}</blockquote>",
                html::escaped(&intro)
            );
            insert(
                st,
                &a,
                mode,
                Some(about),
                [&names(&to), &names(&cc), ""],
                &subject("Re", subject_was),
                &(html::written(s("html")) + &signed(&a)),
                &quoted,
            )?
        }
    };
    if !s("html").is_empty() {
        touched(st, id)?;
    }
    if matches!(mode, "forward" | "draft") {
        for at in &e.attachments {
            // (a picture the message shows is in the message already)
            let in_it = look.inline.iter().any(|i| i.data == at.data)
                && at.mime.starts_with("image/")
                && body.contains("src=\"data:");
            if !in_it {
                add_file(st, home, id, &at.name, &at.mime, &at.data)?;
            }
        }
    }
    get(st, id)
}

/// Something is written in it, by whoever began it.
fn touched(st: &Store, id: i64) -> Result<()> {
    db::exec(
        st,
        "UPDATE mail_drafts SET updated = created + 0.001 WHERE id = ?",
        &[int(id)],
    )?;
    db::commit(st)
}

fn signed(a: &Account) -> String {
    if a.signature.trim().is_empty() {
        return String::new();
    }
    let lines: Vec<String> = a.signature.trim().lines().map(html::escaped).collect();
    format!("<p><br></p><p><br></p><div>{}</div>", lines.join("<br>"))
}

#[expect(clippy::too_many_arguments, reason = "a draft's columns, once")]
fn insert(
    st: &Store,
    a: &Account,
    mode: &str,
    about: Option<i64>,
    people: [&str; 3],
    subject: &str,
    body: &str,
    quoted: &str,
) -> Result<i64> {
    let t = Py::Float(now());
    let done = db::exec(
        st,
        "INSERT INTO mail_drafts(account, mode, about, to_list, cc_list, bcc_list, subject, html, text, quoted, \
         created, updated) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        &[
            text(&a.id),
            text(mode),
            about.map_or(Py::None, int),
            text(people[0]),
            text(people[1]),
            text(people[2]),
            text(subject),
            text(body),
            text(&html::to_text(body)),
            text(quoted),
            t.clone(),
            t,
        ],
    )?;
    db::commit(st)?;
    Ok(done.lastrowid)
}

// ------------------------------------------------------------------------------------------------ writing

/// A draft that can be changed: one that isn't on its way or gone.
fn open_draft(st: &Store, id: i64) -> Result<Dict> {
    let r = row(st, id)?;
    match get_s(&r, "state").as_str() {
        "draft" | "failed" | "unsure" => Ok(r),
        "sent" => Err(bad("It's sent already.")),
        _ => Err(bad("It's on its way. Undo the send first.")),
    }
}

/// What was typed, kept.
pub fn change(st: &Store, id: i64, b: &Map<String, Value>) -> Result<Value> {
    open_draft(st, id)?;
    let mut set: Vec<&str> = Vec::new();
    let mut args: Vec<Py> = Vec::new();
    for (k, column) in [
        ("account", "account = ?"),
        ("to", "to_list = ?"),
        ("cc", "cc_list = ?"),
        ("bcc", "bcc_list = ?"),
        ("subject", "subject = ?"),
    ] {
        if let Some(v) = b.get(k).and_then(Value::as_str) {
            set.push(column);
            args.push(text(v));
        }
    }
    if let Some(h) = b.get("html").and_then(Value::as_str) {
        if h.len() > MOST_WRITTEN {
            return Err(bad(
                "That's too long for an email. Attach it as a file instead.",
            ));
        }
        let h = html::written(h);
        set.extend(["html = ?", "text = ?"]);
        args.push(text(&h));
        args.push(text(&html::to_text(&h)));
    }
    match b.get("remind") {
        None => {}
        Some(Value::Null) => set.push("remind = NULL"),
        Some(v) => {
            let days = v
                .as_i64()
                .filter(|d| (1..=365).contains(d))
                .ok_or_else(|| bad("remind: how many days to wait for an answer, from 1 to 365"))?;
            set.push("remind = ?");
            args.push(int(days));
        }
    }
    if b.get("quoted") == Some(&Value::Null) {
        set.push("quoted = ''");
    }
    set.push("updated = ?");
    args.push(Py::Float(now()));
    args.push(int(id));
    db::exec(
        st,
        &format!("UPDATE mail_drafts SET {} WHERE id = ?", set.join(", ")),
        &args,
    )?;
    db::commit(st)?;
    get(st, id)
}

/// A draft thrown away, with its files.
pub fn discard(st: &Store, home: &Path, id: i64) -> Result<()> {
    open_draft(st, id)?;
    db::exec(st, "DELETE FROM mail_drafts WHERE id = ?", &[int(id)])?;
    db::commit(st)?;
    clear(home, id);
    Ok(())
}

fn clear(home: &Path, id: i64) {
    let dir = folder(home, id);
    if let Err(e) = std::fs::remove_dir_all(&dir)
        && e.kind() != std::io::ErrorKind::NotFound
    {
        fusion_reads::logs::warning(&format!("mail: {}: {e}", dir.display()));
    }
}

fn keep_files(st: &Store, id: i64, files: &[Goes]) -> Result<()> {
    db::exec(
        st,
        "UPDATE mail_drafts SET files = ?, updated = ? WHERE id = ?",
        &[
            text(&serde_json::to_string(files).unwrap_or_else(|_| "[]".into())),
            Py::Float(now()),
            int(id),
        ],
    )?;
    db::commit(st)
}

/// A file put with a draft.
pub fn add_file(
    st: &Store,
    home: &Path,
    id: i64,
    name: &str,
    mime: &str,
    bytes: &[u8],
) -> Result<Value> {
    let r = open_draft(st, id)?;
    let mut files = files_of(&r);
    let all = files.iter().map(|f| f.size).sum::<u64>() + bytes.len() as u64;
    if all > send::MOST_BYTES as u64 {
        return Err(bad(format!(
            "That's {} MB with this message, and mail servers take about {}. Share the file with a link instead.",
            all.div_ceil(1 << 20),
            send::MOST_BYTES >> 20
        )));
    }
    let name = parse::safe_name(name).unwrap_or_else(|| "file".into());
    let next = files
        .iter()
        .filter_map(|f| f.file.split_once('-')?.0.parse::<u32>().ok())
        .max()
        .unwrap_or(0)
        + 1;
    let file = format!("{next}-{name}");
    let io = |e: std::io::Error| PyError::new("OSError", format!("the file can't be kept: {e}"));
    let dir = folder(home, id);
    std::fs::create_dir_all(&dir).map_err(io)?;
    fusion_crypt::door::put(dir.join(&file), bytes).map_err(io)?;
    files.push(Goes {
        name,
        mime: ContentType::parse(mime)
            .map(|_| mime.to_string())
            .unwrap_or_else(|_| "application/octet-stream".into()),
        size: bytes.len() as u64,
        file,
    });
    keep_files(st, id, &files)?;
    get(st, id)
}

/// The `n`th file (from 1) taken off a draft.
pub fn drop_file(st: &Store, home: &Path, id: i64, n: usize) -> Result<Value> {
    let r = open_draft(st, id)?;
    let mut files = files_of(&r);
    if n == 0 || n > files.len() {
        return Err(PyError::new(
            "KeyError",
            format!("no file {n} on this draft"),
        ));
    }
    let gone = files.remove(n - 1);
    keep_files(st, id, &files)?;
    let _ = std::fs::remove_file(folder(home, id).join(&gone.file));
    get(st, id)
}

// ------------------------------------------------------------------------------------------------ sending

fn to_whom(r: &Dict) -> Result<[Mailboxes; 3]> {
    let read = |k: &str| -> Result<Mailboxes> {
        let list = get_s(r, k);
        // (a comma or a semicolon at the end, or two in a row, is only typing)
        let mut out = Mailboxes::new();
        for one in split_people(&list) {
            let m: Mailbox = one.parse().map_err(|_| {
                bad(format!(
                    "{one:?} isn't an email address. Check it and send again."
                ))
            })?;
            out.push(m);
        }
        Ok(out)
    };
    let all = [read("to_list")?, read("cc_list")?, read("bcc_list")?];
    let n: usize = all.iter().map(|l| l.iter().count()).sum();
    if n == 0 {
        return Err(bad("Say who it's to first."));
    }
    if n > MOST_PEOPLE {
        return Err(bad(format!(
            "One email goes to at most {MOST_PEOPLE} people."
        )));
    }
    Ok(all)
}

/// `Ada <ada@example.com>, "L, Bob" <bob@example.com>` cut between people, not inside a name's quotes.
fn split_people(list: &str) -> Vec<String> {
    let (mut out, mut one, mut quoted, mut back) = (Vec::new(), String::new(), false, false);
    for c in list.chars() {
        match c {
            _ if back => {
                back = false;
                one.push(c);
            }
            '\\' if quoted => {
                back = true;
                one.push(c);
            }
            '"' => {
                quoted = !quoted;
                one.push(c);
            }
            ',' | ';' | '\n' if !quoted => out.push(std::mem::take(&mut one)),
            c => one.push(c),
        }
    }
    out.push(one);
    out.into_iter()
        .map(|o| o.trim().to_string())
        .filter(|o| !o.is_empty())
        .collect()
}

/// The draft to go: in [`TAKE_BACK`] seconds, or at `at`. What's wrong with it is said now.
pub fn send_it(st: &Store, home: &Path, id: i64, at: Option<f64>) -> Result<Value> {
    let r = open_draft(st, id)?;
    to_whom(&r)?;
    let written = format!(
        "{} {}",
        get_s(&r, "subject"),
        html::to_text(&get_s(&r, "html"))
    );
    if let Some(what) = answer::to_confirm(&written) {
        return Err(bad(if what.is_empty() {
            "There's still something to confirm in it. Fill it in, or take it out.".to_string()
        } else {
            format!(
                "There's still something to confirm in it: “{what}”. Fill it in, or take it out."
            )
        }));
    }
    let a = writer(home, Some(&get_s(&r, "account")), None)?;
    send::address(&a).map_err(bad)?;
    if !settings::has_secret(home, &a.id) {
        return Err(bad(format!(
            "{} has no password kept, so it can't send. Add it under Email › Accounts.",
            a.label()
        )));
    }
    let t = now();
    let at = at
        .filter(|x| x.is_finite() && *x > t)
        .unwrap_or(t + TAKE_BACK);
    let mid = match get_s(&r, "message_id") {
        m if !m.is_empty() => m,
        _ => new_id(&a)?,
    };
    db::exec(
        st,
        "UPDATE mail_drafts SET state = 'waiting', send_at = ?, error = NULL, message_id = ?, updated = ? \
         WHERE id = ?",
        &[Py::Float(at), text(&mid), Py::Float(t), int(id)],
    )?;
    db::commit(st)?;
    poke();
    get(st, id)
}

/// What the guests of an event are sent ([`event`]).
pub struct Event<'a> {
    pub to: &'a [String],
    pub subject: &'a str,
    pub html: &'a str,
    /// The event as iCalendar, and what it asks of a calendar: REQUEST, CANCEL or REPLY.
    pub ics: &'a str,
    pub method: &'a str,
}

/// An event's letter to its guests, or an answer to whoever asked: it waits like any other, so it can be taken back
/// ([`unsend`]), and goes from account `a`. Its id.
pub fn event(st: &Store, home: &Path, a: &Account, e: &Event<'_>) -> Result<i64> {
    people::ensure(st)?;
    let id = insert(
        st,
        a,
        "new",
        None,
        [&e.to.join(", "), "", ""],
        e.subject,
        &html::written(e.html),
        "",
    )?;
    touched(st, id)?;
    let mime = format!("{CALENDAR}; method={}; charset=utf-8", e.method);
    let sent = add_file(st, home, id, "invite.ics", &mime, e.ics.as_bytes())
        .and_then(|_| send_it(st, home, id, None));
    if let Err(e) = sent {
        discard(st, home, id)?;
        return Err(e);
    }
    Ok(id)
}

const CALENDAR: &str = "text/calendar";

/// A Message-ID nobody else has, under the account's own domain.
fn new_id(a: &Account) -> Result<String> {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).map_err(|e| PyError::new("RuntimeError", e.to_string()))?;
    let hex: String = b.iter().map(|x| format!("{x:02x}")).collect();
    let domain = a
        .user
        .rsplit_once('@')
        .map_or("fusion.local", |(_, d)| d.trim());
    Ok(format!("{hex}@{domain}"))
}

/// The send taken back, while it still waits.
pub fn unsend(st: &Store, id: i64) -> Result<Value> {
    row(st, id)?;
    let n = db::exec(
        st,
        "UPDATE mail_drafts SET state = 'draft', send_at = NULL, error = NULL, updated = ? \
         WHERE id = ? AND state = 'waiting'",
        &[Py::Float(now()), int(id)],
    )?
    .rowcount;
    db::commit(st)?;
    if n == 0 {
        return Err(bad("It's gone already."));
    }
    get(st, id)
}

/// Pictures inside the words, as parts the other mail apps show.
fn with_pictures(html: &str) -> (String, Vec<(String, String, Vec<u8>)>) {
    use base64::Engine as _;
    const START: &str = "src=\"data:";
    let (mut out, mut pictures) = (String::new(), Vec::new());
    let mut rest = html;
    while let Some((before, after)) = rest.split_once(START) {
        out.push_str(before);
        let Some((url, more)) = after.split_once('"') else {
            out.push_str(START);
            out.push_str(after);
            return (out, pictures);
        };
        let decoded = url.split_once(";base64,").and_then(|(mime, b)| {
            Some((
                mime.to_string(),
                base64::engine::general_purpose::STANDARD
                    .decode(b.trim())
                    .ok()?,
            ))
        });
        match decoded {
            Some((mime, data)) => {
                let id = format!("picture{}@fusion", pictures.len() + 1);
                out.push_str(&format!("src=\"cid:{id}\""));
                pictures.push((id, mime, data));
            }
            None => out.push_str("src=\"\""),
        }
        rest = more;
    }
    out.push_str(rest);
    (out, pictures)
}

/// The message as it leaves, and the copy kept (which says who had a blind copy).
fn message(st: &Store, home: &Path, a: &Account, r: &Dict) -> Result<(Message, Vec<u8>)> {
    let [to, cc, bcc] = to_whom(r)?;
    let own = send::address(a).map_err(bad)?;
    let name = Some(a.from_name.trim().to_string()).filter(|n| !n.is_empty());
    let from = Mailbox::new(name.or(own.name), own.email);
    let one_line = |s: &str| -> String {
        s.chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .take(900)
            .collect()
    };
    let (mut answers, mut before) = (None, Vec::new());
    if matches!(get_s(r, "mode").as_str(), "reply" | "all" | "draft")
        && let Some(about) = get_i(r, "about")
        && let Ok(m) = inbox::row(st, about)
        && let Some(e) = fusion_crypt::door::read(get_s(&m, "path"))
            .ok()
            .and_then(|b| parse::parse(&b).ok())
    {
        if get_s(r, "mode") == "draft" {
            answers = e.in_reply_to.first().cloned();
            before = e.references;
        } else if let Some(id) = e.message_id {
            before = if e.references.is_empty() {
                e.in_reply_to
            } else {
                e.references
            };
            before.push(id.clone());
            answers = Some(id);
        }
    }
    let bracket = |i: &String| format!("<{}>", i.trim().trim_matches(['<', '>']));
    let (written, quoted) = (html::sending(&get_s(r, "html")), get_s(r, "quoted"));
    let whole = if quoted.is_empty() {
        written.clone()
    } else {
        format!("{written}<br>{quoted}")
    };
    let mut plain = html::to_text(&written);
    if !quoted.is_empty() {
        plain = format!(
            "{plain}\n\n{}",
            quote(&quoted, get_s(r, "mode") == "forward")
        );
    }
    let (whole, pictures) = with_pictures(&whole);
    let page = SinglePart::html(format!("<div dir=\"auto\">{whole}</div>"));
    let mut shown = if pictures.is_empty() {
        MultiPart::alternative()
            .singlepart(SinglePart::plain(plain))
            .singlepart(page)
    } else {
        let mut related = MultiPart::related().singlepart(page);
        for (id, mime, data) in pictures {
            let kind = ContentType::parse(&mime).unwrap_or(ContentType::TEXT_PLAIN);
            related = related.singlepart(Attachment::new_inline(id).body(data, kind));
        }
        MultiPart::alternative()
            .singlepart(SinglePart::plain(plain))
            .multipart(related)
    };
    let dir = folder(home, get_i(r, "id").unwrap_or(0));
    let mut files = Vec::new();
    for f in files_of(r) {
        let bytes = fusion_crypt::door::read(dir.join(&f.file))
            .map_err(|e| bad(format!("{} can't be read any more: {e}", f.name)))?;
        let kind = ContentType::parse(&f.mime)
            .or_else(|_| ContentType::parse("application/octet-stream"))
            .map_err(|e| bad(e.to_string()))?;
        if f.mime.starts_with(CALENDAR) && f.mime.contains("method=") {
            // (beside the words, mail apps show it with buttons to answer; as a file, the rest can open it)
            shown = shown.singlepart(
                SinglePart::builder()
                    .header(kind.clone())
                    .body(bytes.clone()),
            );
        }
        files.push(Attachment::new(f.name).body(bytes, kind));
    }
    let mut body = MultiPart::mixed().multipart(shown);
    for f in files {
        body = body.singlepart(f);
    }
    let at = std::time::SystemTime::now();
    let build = |keep: bool| -> Result<Message> {
        let mut m = Message::builder()
            .from(from.clone())
            .date(at)
            .subject(one_line(&get_s(r, "subject")))
            .message_id(Some(format!("<{}>", get_s(r, "message_id"))));
        for b in to.iter() {
            m = m.to(b.clone());
        }
        for b in cc.iter() {
            m = m.cc(b.clone());
        }
        for b in bcc.iter() {
            m = m.bcc(b.clone());
        }
        if let Some(i) = &answers {
            m = m.in_reply_to(bracket(i));
        }
        if !before.is_empty() {
            m = m.references(before.iter().map(bracket).collect::<Vec<_>>().join(" "));
        }
        if keep {
            m = m.keep_bcc();
        }
        m.multipart(body.clone())
            .map_err(|e| bad(format!("The email can't be written: {e}")))
    };
    Ok((build(false)?, build(true)?.formatted()))
}

/// The quoted message in plain words: `>` before each line, or as it is when it's passed on.
fn quote(html: &str, forward: bool) -> String {
    if forward {
        return html::to_text(html);
    }
    let (intro, body) = html.split_once("<blockquote").unwrap_or(("", html));
    let body = body.split_once('>').map_or(body, |(_, b)| b);
    let lines: Vec<String> = html::to_text(body)
        .lines()
        .map(|l| format!("> {l}").trim_end().to_string())
        .collect();
    format!("{}\n{}", html::to_text(intro), lines.join("\n"))
}

// ------------------------------------------------------------------------------------------------ the outbox

static BELL: LazyLock<(Mutex<bool>, Condvar)> =
    LazyLock::new(|| (Mutex::new(false), Condvar::new()));

fn poke() {
    let (m, cv) = &*BELL;
    *m.lock().unwrap_or_else(|e| e.into_inner()) = true;
    cv.notify_all();
}

/// The outbox's thread: what waits goes when its time comes.
pub fn start(api: &Arc<Api>) {
    let api = api.clone();
    let spawned = std::thread::Builder::new()
        .name("mail outbox".into())
        .spawn(move || {
            if let Err(e) = api.store().and_then(|st| stopped_halfway(&st)) {
                fusion_reads::logs::warning(&format!("mail: the outbox: {}", e.message));
            }
            loop {
                let next = match api.store().and_then(|st| once(&api, &st)) {
                    Ok(n) => n,
                    Err(e) => {
                        fusion_reads::logs::warning(&format!("mail: the outbox: {}", e.message));
                        None
                    }
                };
                let long = next.map_or(60.0, |t| (t - now()).clamp(0.05, 60.0));
                let (m, cv) = &*BELL;
                let mut woken = m.lock().unwrap_or_else(|e| e.into_inner());
                if !*woken {
                    woken = cv
                        .wait_timeout(woken, Duration::from_secs_f64(long))
                        .map(|(g, _)| g)
                        .unwrap_or_else(|e| e.into_inner().0);
                }
                *woken = false;
            }
        });
    if let Err(e) = spawned {
        fusion_reads::logs::warning(&format!("mail: the outbox can't start: {e}"));
    }
}

/// What was with the server when Fusion closed.
pub(crate) fn stopped_halfway(st: &Store) -> Result<()> {
    people::ensure(st)?;
    db::exec(
        st,
        "UPDATE mail_drafts SET state = 'unsure', error = ? WHERE state = 'sending'",
        &[text(
            "Fusion closed while this was being sent, so it may have gone. Look in Sent before sending it again.",
        )],
    )?;
    db::exec(
        st,
        &format!("DELETE FROM mail_drafts WHERE {UNTOUCHED} AND files = '[]' AND created < ?"),
        &[Py::Float(now() - 86400.0)],
    )?;
    db::commit(st)
}

/// Everything whose time has come sent; when the next one is due.
pub(crate) fn once(api: &Arc<Api>, st: &Store) -> Result<Option<f64>> {
    people::ensure(st)?;
    while let Some(r) = db::one(
        st,
        "SELECT * FROM mail_drafts WHERE state = 'waiting' AND send_at <= ? ORDER BY send_at LIMIT 1",
        &[Py::Float(now())],
    )? {
        go(api, st, &r)?;
    }
    Ok(db::one(
        st,
        "SELECT MIN(send_at) AS t FROM mail_drafts WHERE state = 'waiting'",
        &[],
    )?
    .and_then(|r| get_f(&r, "t")))
}

/// How handing it over went, when it didn't.
enum Not {
    /// Nothing left this computer: tried again by itself.
    Yet(String),
    /// Refused: the person has to do something.
    Refused(String),
    /// The server may have it.
    Unsure(String),
}

fn go(api: &Arc<Api>, st: &Store, r: &Dict) -> Result<()> {
    let home = fusion_reads::api::home(api);
    let id = get_i(r, "id").unwrap_or(0);
    let sending = db::exec(
        st,
        "UPDATE mail_drafts SET state = 'sending' WHERE id = ? AND state = 'waiting'",
        &[int(id)],
    )?;
    db::commit(st)?;
    if sending.rowcount == 0 {
        return Ok(());
    }
    let set = settings::load(&home);
    let account = settings::find(&set, &get_s(r, "account")).cloned();
    let handed = account
        .ok_or_else(|| Not::Refused("The account it's from is no longer here.".into()))
        .and_then(|a| {
            let (m, copy) = message(st, &home, &a, r).map_err(|e| Not::Refused(e.message))?;
            hand_over(&home, &a, &m)?;
            Ok((a, copy))
        });
    let state = |state: &str, at: Option<f64>, why: &str| -> Result<()> {
        db::exec(
            st,
            "UPDATE mail_drafts SET state = ?, send_at = COALESCE(?, send_at), error = ?, updated = ? WHERE id = ?",
            &[
                text(state),
                at.map_or(Py::None, Py::Float),
                if why.is_empty() { Py::None } else { text(why) },
                Py::Float(now()),
                int(id),
            ],
        )?;
        db::commit(st)
    };
    match handed {
        Ok((a, copy)) => {
            state("sent", None, "")?;
            // (it's gone: what's wrong from here on is about the copy kept, not about sending)
            match kept(api, st, &home, &a, r, &copy) {
                Ok(sent) => {
                    db::exec(
                        st,
                        "UPDATE mail_drafts SET sent_id = ? WHERE id = ?",
                        &[int(sent), int(id)],
                    )?;
                    if let Some(days) = get_i(r, "remind") {
                        db::exec(
                            st,
                            "UPDATE mail_inbox SET nudge = ? WHERE id = ?",
                            &[Py::Float(now() + days as f64 * 86400.0), int(sent)],
                        )?;
                    }
                    db::commit(st)?;
                }
                Err(e) => fusion_reads::logs::warning(&format!(
                    "mail: an email was sent, but its copy wasn't kept: {}",
                    e.message
                )),
            }
            if get_s(r, "mode") == "draft"
                && let Some(about) = get_i(r, "about")
            {
                boxes::drop_draft(st, &set, about)?;
            }
            clear(&home, id);
            hands::wake(&a.id);
            hands::changed(api, &a.id);
        }
        Err(Not::Yet(why)) => state("waiting", Some(now() + 60.0), &why)?,
        Err(Not::Refused(why)) => {
            state("failed", None, &why)?;
            hands::changed(api, "");
        }
        Err(Not::Unsure(why)) => {
            state("unsure", None, &why)?;
            hands::changed(api, "");
        }
    }
    Ok(())
}

fn hand_over(home: &Path, a: &Account, m: &Message) -> std::result::Result<(), Not> {
    let (t, host) = send::transport(home, a).map_err(Not::Refused)?;
    // the way there first: what goes wrong now is known to have sent nothing
    match t.test_connection() {
        Ok(true) => {}
        Ok(false) => return Err(Not::Yet(format!("{host} isn't ready. Fusion tries again."))),
        Err(e) if e.is_permanent() => return Err(Not::Refused(send::refusal(&host, &e))),
        Err(e) => {
            return Err(Not::Yet(format!(
                "{host} can't be reached, so this waits and goes by itself when it can ({e})."
            )));
        }
    }
    match t.send_raw(m.envelope(), &m.formatted()) {
        Ok(_) => Ok(()),
        Err(e) if e.is_permanent() => Err(Not::Refused(format!("{host} refused it: {e}"))),
        Err(e) if e.is_transient() => Err(Not::Yet(format!(
            "{host} said to try later ({e}). Fusion does."
        ))),
        Err(e) => Err(Not::Unsure(format!(
            "The connection to {host} ended while this was being sent, so it may have gone. Look in Sent before \
             sending it again. ({e})"
        ))),
    }
}

/// The sent message kept here, in Sent, and put there on the server when the server doesn't do it itself.
fn kept(api: &Arc<Api>, st: &Store, home: &Path, a: &Account, r: &Dict, raw: &[u8]) -> Result<i64> {
    let stem = get_s(r, "message_id")
        .split('@')
        .next()
        .unwrap_or_default()
        .to_string();
    let path = a.dir(home).join("spool").join(format!("sent-{stem}.eml"));
    crate::imap::write_atomic(&path, raw).map_err(|e| PyError::new("OSError", format!("{e:#}")))?;
    let email = parse::parse(raw).ok();
    let known = relevance::Known::cached(st)?;
    let verdict = match &email {
        Some(e) => relevance::judge(e, &known, &a.user),
        None => relevance::Verdict {
            relevant: false,
            reasons: Vec::new(),
        },
    };
    let url = format!("mid:{}", get_s(r, "message_id"));
    let rid = if verdict.relevant || a.filter == settings::FILTER_ALL {
        Some(
            watch::catalogue_file(api, a, &path, &url)
                .map_err(|e| PyError::new("RuntimeError", e))?,
        )
    } else {
        None
    };
    let id = inbox::record(
        st,
        &inbox::Row {
            account: &a.id,
            path: &path.to_string_lossy(),
            url: Some(&url),
            size: i64::try_from(raw.len()).ok(),
            email: email.as_ref(),
            verdict: &verdict,
            resource_id: rid,
        },
    )?;
    if rid.is_none() {
        inbox::leave_out(st, id, true)?;
    }
    // (Gmail and Microsoft keep what goes through their servers in Sent by themselves)
    let (host, _, _) = send::server(a);
    let by_itself = [
        "gmail.com",
        "office365.com",
        "outlook.com",
        "googlemail.com",
    ]
    .iter()
    .any(|d| host == *d || host.ends_with(&format!(".{d}")));
    boxes::sent(st, a, id, !by_itself)?;
    if let Some(rid) = rid {
        api.publish(&fusion_reads::py::dict([
            ("type", fusion_reads::py::s("resource.added")),
            ("resource_id", int(rid)),
        ]));
    }
    Ok(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn people_are_cut_between_not_inside_names() {
        assert_eq!(
            split_people("\"L, Ada\" <ada@example.com>, bob@example.com;; carl@example.com,"),
            [
                "\"L, Ada\" <ada@example.com>",
                "bob@example.com",
                "carl@example.com"
            ]
        );
    }

    #[test]
    fn dates_read_as_people_say_them() {
        assert_eq!(when(0, 0), "1 January 1970 at 00:00");
        assert_eq!(when(1_798_549_500, 11 * 3600), "30 December 2026 at 00:05");
        assert_eq!(when(951_782_400, 0), "29 February 2000 at 00:00");
    }

    #[test]
    fn a_subject_gets_its_re_once() {
        assert_eq!(subject("Re", Some("Lunch")), "Re: Lunch");
        assert_eq!(subject("Re", Some("RE: Lunch")), "RE: Lunch");
        assert_eq!(subject("Fwd", Some("Fw: Lunch")), "Fw: Lunch");
        assert_eq!(subject("Re", None), "Re:");
    }

    #[test]
    fn pictures_in_the_words_become_parts() {
        let (h, p) = with_pictures("a<img src=\"data:image/png;base64,AAEC\">b");
        assert_eq!(h, "a<img src=\"cid:picture1@fusion\">b");
        assert_eq!(p.len(), 1);
        assert_eq!(p[0].2, [0, 1, 2]);
    }
}
