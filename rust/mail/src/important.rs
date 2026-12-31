//! Which email is important (ADR-199): the few messages worth a notice on the phone and the watch as they come, and a
//! mark in the Inbox. Decided by rules on this computer, never by an AI, each with why in plain words. What the owner
//! says comes first, in this order:
//!
//! 1. their mark on the message itself;
//! 2. the senders they never want told of, then the ones they always do (an address, a domain or a person's name);
//! 3. words they look out for, whole and without case (automatic mail: in its subject only);
//! 4. the rules, each of which can be turned off:
//!    - `people`: from someone they know (an address linked to a person, or a person's name) or have written to;
//!    - `replies`: an answer in a conversation they wrote in;
//!    - `asks`: something is asked of them (Catch up's rules, English); from a stranger only with a day that's near;
//!    - `alerts`: a payment failed, an account's security changed, a trip changed, a service ends: automatic mail, so
//!      only from a sender that wrote before and that the receiving mail server vouched for (DMARC).
//!
//! Mail to many, mail they're only copied on, newsletters and automatic notices aren't important by the rules.
//!
//! This isn't [`crate::relevance`], which decides what goes into the library: a chat with a friend is important and may
//! hold nothing to keep, and a scanned bill is the other way round.
//!
//! [`arrived`] is told of each message as it comes and makes the notice.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard};

use fusion_catalogue::Store;
use fusion_catchup::cues;
use fusion_catchup::when::Day;
use fusion_config::{PyError, Result};
use fusion_reads::api::Api;
use fusion_reads::db::{self, at};
use fusion_reads::notify;
use fusion_reads::py::{dict, list, s};
use pycompat::{Dict, Py};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::parse::{self, Email};
use crate::relevance::{Known, fold};
use crate::{boxes, inbox, people, settings, threads};

/// The owner's settings, in Fusion's home.
pub const FILE: &str = "mail-important.json";
/// The kind of notice.
pub const KIND: &str = "email";

/// To more people than this, it isn't to you.
const MANY: usize = 10;
/// To more people than this, a stranger's ask is a notice.
const CROWD: usize = 4;
/// A stranger's ask counts when its day is at most this many days off.
const NEAR: i64 = 30;
/// Mail older than this when it comes is history: marked, not told.
const TOLD_FOR: f64 = 48.0 * 3600.0;
/// Mail older than this when it comes was waiting for the computer: told together.
const LATE: f64 = 3600.0;
/// How much of the mail already here is looked at, the newest first.
const LOOK_BACK: i64 = 2000;
/// The most entries in each of the owner's lists.
const MOST: usize = 500;

/// Not in spam, the bin or the drafts.
const NOT_ASIDE: &str = "id NOT IN (SELECT p.inbox_id FROM mail_places p JOIN mail_folders f \
    ON f.account = p.account AND f.name = p.folder WHERE f.role IN ('junk', 'trash', 'drafts') \
    AND p.inbox_id IS NOT NULL)";

/// What the owner said is important. `always` and `never`: addresses, domains (`example.org`) or people's names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Set {
    pub people: bool,
    pub replies: bool,
    pub asks: bool,
    pub alerts: bool,
    pub always: Vec<String>,
    pub never: Vec<String>,
    pub words: Vec<String>,
}

impl Default for Set {
    fn default() -> Set {
        Set {
            people: true,
            replies: true,
            asks: true,
            alerts: true,
            always: Vec::new(),
            never: Vec::new(),
            words: Vec::new(),
        }
    }
}

/// Entries trimmed, each once, the empty left out.
fn tidy(l: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for e in l {
        let e: String = e.trim().chars().take(200).collect();
        if !e.is_empty() && !out.iter().any(|o| o.eq_ignore_ascii_case(&e)) {
            out.push(e);
        }
    }
    out.truncate(MOST);
    out
}

pub fn load(home: &Path) -> Set {
    fusion_crypt::door::read_to_string(home.join(FILE))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

pub fn save(home: &Path, set: &Set) -> std::io::Result<()> {
    let text = serde_json::to_string_pretty(set).map_err(std::io::Error::other)?;
    let tmp = home.join(format!(".{FILE}.tmp"));
    std::fs::create_dir_all(home)?;
    fusion_crypt::door::put(&tmp, format!("{text}\n"))?;
    std::fs::rename(&tmp, home.join(FILE))
}

/// `changes` over the settings; what's wrong with them.
pub fn changed(set: &Set, changes: &Map<String, Value>) -> std::result::Result<Set, String> {
    let mut v = serde_json::to_value(set).map_err(|e| e.to_string())?;
    if let Some(o) = v.as_object_mut() {
        for (k, x) in changes {
            if !o.contains_key(k) {
                return Err(format!(
                    "{k:?} isn't one of people, replies, asks, alerts, always, never and words"
                ));
            }
            o.insert(k.clone(), x.clone());
        }
    }
    let mut set: Set = serde_json::from_value(v).map_err(|_| {
        "people, replies, asks and alerts are true or false; always, never and words are lists of text"
            .to_string()
    })?;
    (set.always, set.never, set.words) = (tidy(&set.always), tidy(&set.never), tidy(&set.words));
    Ok(set)
}

/// Important or not, and why, in plain words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Judged {
    pub important: bool,
    pub why: Vec<String>,
}

fn yes(why: impl Into<String>) -> Judged {
    Judged {
        important: true,
        why: vec![why.into()],
    }
}

fn no(why: impl Into<String>) -> Judged {
    Judged {
        important: false,
        why: vec![why.into()],
    }
}

/// What's known about a message besides its own words.
#[derive(Debug, Clone, Default)]
pub struct Facts {
    /// The accounts' own addresses.
    pub own: HashSet<String>,
    /// It's in a Sent folder (sent from another of their addresses).
    pub sent: bool,
    /// The person the sender's address is linked to.
    pub person: Option<String>,
    /// The sender goes by a person's name, from an address nobody linked to them.
    pub by_name: bool,
    /// The owner wrote to this address.
    pub wrote_to: bool,
    /// It answers in a conversation the owner wrote in.
    pub answer: bool,
    /// What it warns of, when its sender wrote before and the mail server vouched for it.
    pub alert: Option<&'static str>,
}

type Alert = (Option<Regex>, &'static str);

/// What automatic mail warns of, by its subject (English).
static ALERTS: LazyLock<[Alert; 4]> = LazyLock::new(|| {
    let re = |p: &str| Regex::new(p).ok();
    [
        (
            re(
                r"(?i)\b(?:payment|card|direct debit|transaction)\b.{0,40}\b(?:failed|declined|unsuccessful|overdue|past due|did(?:n['’]t| not) go through)\b|\b(?:overdue|past due|final notice|failed|declined)\b.{0,40}\b(?:payment|invoice|bill|balance)\b|\b(?:invoice|bill)\b.{0,30}\b(?:overdue|past due)\b",
            ),
            "A payment failed or is overdue",
        ),
        (
            re(
                r"(?i)\bsecurity alert\b|\b(?:new|unusual|suspicious|unrecogni[sz]ed) (?:sign[- ]?in|log[- ]?in|device|activity)\b|\bpassword (?:was|has been) (?:changed|reset)\b",
            ),
            "The security of an account changed",
        ),
        (
            re(
                r"(?i)\b(?:flight|train|trip|booking|reservation|appointment)\b.{0,60}\b(?:cancell?ed|delayed|rescheduled|changed)\b|\b(?:cancell?ed|delayed|rescheduled)\b.{0,40}\b(?:flight|train|trip|booking|reservation|appointment)\b",
            ),
            "A trip or an appointment changed",
        ),
        (
            re(
                r"(?i)\b(?:account|domain|subscription|certificate|licen[cs]e|service|policy|insurance|passport|storage)\b.{0,40}\b(?:suspended|will be (?:closed|suspended|deleted|cancell?ed)|expires?|expiring|has expired)\b",
            ),
            "Something of yours is about to stop",
        ),
    ]
});

/// Advertising that borrows the words of a warning.
static SELLING: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\d ?% ?off\b|\b(?:offers?|sale|deals?|discounts?|coupons?|vouchers?|rewards?|points)\b",
    )
    .ok()
});

/// Senders nobody reads the answers of.
static NOBODY: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(
        r"(?i)^(?:no|do[-._]?not|dont|never)[-._]?reply|^(?:notifications?|notify|alerts?|mailer-daemon|postmaster|newsletters?|news|updates?|marketing|promo(?:tions)?|bounces?)(?:[-._+@]|$)|[-._+]no[-._]?reply\b",
    )
    .ok()
});

fn alert_in(subject: &str) -> Option<&'static str> {
    if SELLING.as_ref().is_some_and(|r| r.is_match(subject)) {
        return None;
    }
    ALERTS
        .iter()
        .find(|(r, _)| r.as_ref().is_some_and(|r| r.is_match(subject)))
        .map(|(_, what)| *what)
}

fn domain_of(address: &str) -> &str {
    address.rsplit_once('@').map_or("", |(_, d)| d)
}

/// Whether an entry of the owner's lists means this sender.
fn means(entry: &str, address: &str, name: Option<&str>, person: Option<&str>) -> bool {
    let e = entry.trim().to_ascii_lowercase();
    let in_domain = |d: &str| {
        let has = domain_of(address);
        !d.is_empty() && (has == d || has.ends_with(&format!(".{d}")))
    };
    if let Some(d) = e.strip_prefix('@') {
        return in_domain(d);
    }
    if e.contains('@') {
        return e == address;
    }
    if e.contains('.') && !e.contains(' ') {
        return in_domain(&e);
    }
    let e = fold(entry);
    !e.is_empty() && [name, person].into_iter().flatten().any(|n| fold(n) == e)
}

/// `text` has the entry, whole words and without case.
fn says(folded: &str, entry: &str) -> bool {
    let e = fold(entry);
    !e.is_empty() && format!(" {folded} ").contains(&format!(" {e} "))
}

fn cut(t: &str, most: usize) -> String {
    let t = t.split_whitespace().collect::<Vec<_>>().join(" ");
    if t.chars().count() <= most {
        return t;
    }
    let short: String = t.chars().take(most.saturating_sub(1)).collect();
    format!("{}…", short.trim_end())
}

/// The day a time is on (UTC).
fn day_of(t: f64) -> Day {
    Day((t / 86_400.0).floor() as i64)
}

/// The rules over one message. `now`: when it came.
pub fn judge(set: &Set, e: &Email, f: &Facts, now: f64) -> Judged {
    let Some(from) = e.from.first() else {
        return no("It doesn't say who it's from");
    };
    let (address, name) = (from.address.as_str(), from.name.as_deref());
    if f.sent || f.own.contains(address) {
        return no("You sent it");
    }
    let person = f.person.as_deref();
    let meant = |l: &[String]| l.iter().any(|x| means(x, address, name, person));
    let who = person.or(name).unwrap_or(address);
    if meant(&set.never) {
        return no(format!("You never want to be told of mail from {who}"));
    }
    if meant(&set.always) {
        return yes(format!("You always want to be told of mail from {who}"));
    }
    let subject = e.subject.as_deref().unwrap_or_default();
    let body = threads::without_quotes(&e.body);
    let nobody = e.bulk
        || NOBODY
            .as_ref()
            .is_some_and(|r| r.is_match(address.split('@').next().unwrap_or_default()));
    let words = if nobody {
        fold(subject)
    } else {
        fold(&format!("{subject}\n{body}"))
    };
    if let Some(w) = set.words.iter().find(|w| says(&words, w)) {
        return yes(format!("It says “{}”", w.trim()));
    }
    if set.alerts
        && let Some(what) = f.alert
    {
        return yes(what);
    }
    if nobody {
        return no("A newsletter or an automatic message");
    }
    let to: HashSet<&str> = e.to.iter().map(|w| w.address.as_str()).collect();
    let cc: HashSet<&str> = e.cc.iter().map(|w| w.address.as_str()).collect();
    let everyone = to.union(&cc).count();
    if everyone > MANY {
        return no(format!("Sent to {everyone} people"));
    }
    let mine = |l: &HashSet<&str>| l.iter().any(|a| f.own.contains(*a));
    if mine(&cc) && !mine(&to) {
        return no("You're only copied on it");
    }

    // (the first is what the notice says: the one that tells most)
    let mut why = Vec::new();
    if set.replies && f.answer {
        why.push("An answer in a conversation you wrote in".to_string());
    }
    if set.people {
        if let Some(p) = person {
            why.push(format!("From {p}, someone you know"));
        } else if f.wrote_to {
            why.push("From someone you've written to".to_string());
        } else if f.by_name {
            why.push(format!(
                "From {who}, by name: this address is new to Fusion"
            ));
        }
    }
    if set.asks {
        let known = person.is_some() || f.wrote_to || f.answer;
        let today = day_of(e.date.map_or(now, |d| d as f64));
        let ask = cues::in_letter(&body, false, Some(today))
            .into_iter()
            .find(|a| {
                known
                    || (everyone <= CROWD
                        && a.due.is_some_and(|d| (0..=NEAR).contains(&(d.0 - today.0))))
            });
        if let Some(a) = ask {
            why.push(format!("Asks you: “{}”", cut(&a.quote, 140)));
        }
    }
    if why.is_empty() {
        return no("Nothing in it says it needs you");
    }
    Judged {
        important: true,
        why,
    }
}

fn text(t: &str) -> Py {
    Py::Str(t.into())
}

fn int(i: i64) -> Py {
    Py::Int(i.into())
}

/// The accounts' own addresses.
fn own_addresses(mail: &settings::MailSettings) -> HashSet<String> {
    mail.accounts
        .iter()
        .filter_map(|a| {
            let user = a.user.trim().to_ascii_lowercase();
            if user.contains('@') || user.is_empty() {
                return Some(user);
            }
            // "ada" at mail.example.org is most often ada@example.org
            let (_, domain) = a.host.trim().split_once('.')?;
            let named = domain.contains('.') && domain.contains(|c: char| c.is_ascii_alphabetic());
            named.then(|| format!("{user}@{}", domain.to_ascii_lowercase()))
        })
        .filter(|u| u.contains('@'))
        .collect()
}

fn there(st: &Store, sql: &str, args: &[Py]) -> Result<bool> {
    Ok(db::one(st, sql, args)?.is_some())
}

/// What's known about the Inbox's message `row`, whose bytes are `raw`.
fn facts(
    st: &Store,
    mail: &settings::MailSettings,
    known: &Known,
    row: &Dict,
    e: &Email,
    raw: &[u8],
) -> Result<Facts> {
    let id = db::i(at(row, "id")).unwrap_or(0);
    let mut f = Facts {
        own: own_addresses(mail),
        sent: boxes::is_sent(st, id)?,
        ..Facts::default()
    };
    let Some(from) = e.from.first() else {
        return Ok(f);
    };
    let address = from.address.as_str();
    let own = json!(f.own).to_string();
    f.person = known.addresses.get(address).cloned();
    f.by_name = f.person.is_none()
        && from
            .name
            .as_deref()
            .is_some_and(|n| known.people.contains(&fold(n)))
        && !there(
            st,
            "SELECT 1 FROM mail_addresses WHERE address = ? AND how = 'unlinked'",
            &[text(address)],
        )?;
    f.wrote_to = boxes::sent_to(st, address)?
        || there(
            st,
            "SELECT 1 FROM mail_people t JOIN mail_people f ON f.resource_id = t.resource_id AND f.role = 'from' \
         WHERE t.address = ? AND t.role IN ('to', 'cc', 'bcc') \
         AND f.address IN (SELECT value FROM json_each(?)) LIMIT 1",
            &[text(address), text(&own)],
        )?;
    if !(e.in_reply_to.is_empty() && e.references.is_empty())
        && let Some(t) = db::i(at(row, "thread"))
    {
        f.answer = there(
            st,
            "SELECT 1 FROM mail_inbox WHERE thread = ? AND id <> ? \
             AND (LOWER(from_address) IN (SELECT value FROM json_each(?)) OR id IN (SELECT p.inbox_id \
             FROM mail_places p JOIN mail_folders f ON f.account = p.account AND f.name = p.folder \
             WHERE f.role = 'sent')) LIMIT 1",
            &[int(t), int(id), text(&own)],
        )?;
    }
    if let Some(what) = e.subject.as_deref().and_then(alert_in) {
        let host = settings::find(mail, &at(row, "account").to_str())
            .map(|a| a.host.trim().to_ascii_lowercase())
            .unwrap_or_default();
        let when = e
            .date
            .map_or_else(fusion_catalogue::clock::time, |d| d as f64);
        let wrote_before = there(
            st,
            &format!(
                "SELECT 1 FROM mail_inbox WHERE id <> ? AND COALESCE(dated, at) < ? \
                 AND SUBSTR(from_address, INSTR(from_address, '@') + 1) = ? AND {NOT_ASIDE} LIMIT 1"
            ),
            &[
                int(id),
                Py::Float(when - 86_400.0),
                text(domain_of(address)),
            ],
        )?;
        if wrote_before && crate::imap::vouched(raw, &host) {
            f.alert = Some(what);
        }
    }
    Ok(f)
}

/// Whether the message kept as `row` is important, by the rules; kept with it unless the owner marked it themselves
/// (then what they said stands). None: its file can't be read.
fn look_at(
    st: &Store,
    set: &Set,
    mail: &settings::MailSettings,
    known: &Known,
    row: &Dict,
) -> Result<Option<(Judged, Email)>> {
    let id = db::i(at(row, "id")).unwrap_or(0);
    let raw = fusion_crypt::door::read(std::path::Path::new(&at(row, "path").to_str())).ok();
    let read = raw
        .as_deref()
        .and_then(|b| parse::parse(b).ok().map(|e| (b, e)));
    let judged = match read {
        Some((raw, e)) => {
            let f = facts(st, mail, known, row, &e, raw)?;
            Some((judge(set, &e, &f, fusion_catalogue::clock::time()), e))
        }
        None => None,
    };
    let kept = judged
        .as_ref()
        .map_or_else(|| no("Its file can't be read"), |(j, _)| j.clone());
    db::exec(
        st,
        "UPDATE mail_inbox SET important = ?, important_why = ?, important_by = 'rules' \
         WHERE id = ? AND COALESCE(important_by, '') <> 'you'",
        &[
            int(i64::from(kept.important)),
            text(&json!(kept.why).to_string()),
            int(id),
        ],
    )?;
    Ok(judged)
}

/// The messages told of since Fusion started, with the home they're in: one that's in two folders comes twice.
static TOLD: LazyLock<Mutex<HashSet<(PathBuf, i64)>>> =
    LazyLock::new(|| Mutex::new(HashSet::new()));

/// Held from reading the settings to writing down what they decided, and while the mail is put up to be judged again:
/// a judgement by settings that have just changed would otherwise be written after, and stay.
static JUDGING: Mutex<()> = Mutex::new(());

fn judging() -> MutexGuard<'static, ()> {
    JUDGING.lock().unwrap_or_else(|e| e.into_inner())
}

/// A message that just came (the Inbox's `row`): judged, and told of when it's important, came to the account's
/// inbox (`mailbox`) and isn't old. A failure here is only logged: the message itself is safe.
pub fn arrived(api: &Arc<Api>, row: i64, mailbox: &str, account: &settings::Account) {
    if let Err(e) = tell(api, row, mailbox, account) {
        fusion_reads::logs::warning(&format!(
            "mail: couldn't work out whether a new email is important: {}",
            e.message
        ));
    }
}

fn tell(api: &Arc<Api>, id: i64, mailbox: &str, account: &settings::Account) -> Result<()> {
    let st = api.store()?;
    let home = fusion_reads::api::home(api);
    let row = inbox::row(&st, id)?;
    let one = judging();
    let mail = settings::load(&home);
    let known = Known::cached(&st)?;
    let judged = look_at(&st, &load(&home), &mail, &known, &row)?;
    db::commit(&st)?;
    drop(one);
    let Some((judged, email)) = judged else {
        return Ok(());
    };
    // another folder of the account (a label, Sent) is where mail is put away, not where it arrives
    let arrives = mailbox.eq_ignore_ascii_case("INBOX")
        || settings::find(&mail, &account.id).is_some_and(|a| a.mailbox == mailbox);
    let now = fusion_catalogue::clock::time();
    let age = email.date.map_or(0.0, |d| now - d as f64);
    if judged.important
        && arrives
        && age < TOLD_FOR
        && TOLD
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert((home.clone(), id))
    {
        notice(api, &home, &row, &email, &judged, age > LATE);
    }
    Ok(())
}

/// Who it's from: the name they write under, else the one Fusion knows this address by.
fn who_of(st: &Store, e: &Email) -> String {
    let Some(w) = e.from.first() else {
        return "Someone".to_string();
    };
    let known = || {
        let r = db::one(
            st,
            "SELECT v.name FROM mail_addresses a JOIN voices v ON v.id = a.voice_id WHERE a.address = lower(?)",
            &[Py::Str(w.address.clone())],
        )
        .ok()??;
        Some(fusion_reads::py::str_or_empty(at(&r, "name"))).filter(|n| !n.is_empty())
    };
    let name = w.name.clone().filter(|n| !n.trim().is_empty());
    cut(
        &name.or_else(known).unwrap_or_else(|| w.address.clone()),
        60,
    )
}

/// The notice: who, what about and why. Each message has its own; what was waiting for the computer comes as one.
fn notice(api: &Arc<Api>, home: &Path, row: &Dict, e: &Email, j: &Judged, late: bool) {
    let id = db::i(at(row, "id")).unwrap_or(0);
    let key = if late {
        "email:late".to_string()
    } else {
        format!("email:{id}")
    };
    let who = match api.store() {
        Ok(st) => who_of(&st, e),
        Err(_) => "Someone".to_string(),
    };
    let about = cut(e.subject.as_deref().unwrap_or("(no subject)"), 120);
    let body = match j.why.first() {
        Some(w) => format!("{about}\n{w}"),
        None => about,
    };
    let link = format!("/inbox?id={id}");
    let Some(n) = notify::get(api) else {
        // (not the process that keeps the notices: it picks this up)
        let data = json!({"title": who, "body": body, "link": link, "key": key});
        notify::post(home, KIND, &data.to_string());
        return;
    };
    let render = |count: i64, d: &Dict| -> (String, String, Option<String>) {
        if count == 1 {
            return (who.clone(), body.clone(), Some(link.clone()));
        }
        let names: Vec<String> = match d.get_str("names") {
            Some(Py::List(l)) => l.iter().map(Py::to_str).collect(),
            _ => Vec::new(),
        };
        let from = names.len() as i64;
        (
            format!("{count} important emails came earlier"),
            format!("From {}", notify::names_text(&names, from)),
            Some("/inbox?view=important".to_string()),
        )
    };
    let data = match dict([("names", list(vec![s(who.as_str())]))]) {
        Py::Dict(d) => d,
        _ => Dict::new(),
    };
    n.add(KIND, &key, &render, data, notify::More::default());
}

/// The mail already here judged, `limit` at a time, the newest first and no further back than the newest 2,000:
/// how many were.
pub fn backfill(api: &Api, limit: i64) -> Result<usize> {
    let st = api.store()?;
    people::ensure(&st)?;
    let _one = judging();
    let rows = db::all(
        &st,
        "SELECT * FROM mail_inbox WHERE id IN (SELECT id FROM mail_inbox ORDER BY COALESCE(dated, at) DESC LIMIT ?) \
         AND (important IS NULL OR important_by = 'again') ORDER BY COALESCE(dated, at) DESC LIMIT ?",
        &[int(LOOK_BACK), int(limit.clamp(1, 1000))],
    )?;
    if rows.is_empty() {
        return Ok(0);
    }
    let home = fusion_reads::api::home(api);
    let (set, mail, known) = (load(&home), settings::load(&home), Known::cached(&st)?);
    for r in &rows {
        look_at(&st, &set, &mail, &known, r)?;
    }
    db::commit(&st)?;
    Ok(rows.len())
}

static AGAIN: AtomicBool = AtomicBool::new(false);
static LOOKING: AtomicBool = AtomicBool::new(false);

/// [`backfill`] to the end on a thread of its own, one at a time; asked for meanwhile, it goes round again.
pub fn look_back(api: &Arc<Api>) {
    AGAIN.store(true, Ordering::SeqCst);
    if LOOKING.swap(true, Ordering::SeqCst) {
        return;
    }
    let api = api.clone();
    let spawned = std::thread::Builder::new()
        .name("mail important".into())
        .spawn(move || {
            while AGAIN.swap(false, Ordering::SeqCst) || asked_as_it_ended() {
                loop {
                    match backfill(&api, 100) {
                        Ok(0) => break,
                        Ok(_) => {
                            crate::hands::changed(&api, "");
                            std::thread::sleep(std::time::Duration::from_millis(50));
                        }
                        Err(e) => {
                            fusion_reads::logs::warning(&format!(
                                "mail: older email isn't marked important yet: {}",
                                e.message
                            ));
                            break;
                        }
                    }
                }
            }
        });
    if spawned.is_err() {
        LOOKING.store(false, Ordering::SeqCst);
    }
}

/// The round is over (false), unless it was asked for again just then and no one else took it up.
fn asked_as_it_ended() -> bool {
    LOOKING.store(false, Ordering::SeqCst);
    AGAIN.load(Ordering::SeqCst) && !LOOKING.swap(true, Ordering::SeqCst)
}

/// The rules changed, or what they go by: what they decided is looked at again (what the owner marked stays).
pub(crate) fn judge_again(api: &Arc<Api>, st: &Store) -> Result<()> {
    people::ensure(st)?;
    let one = judging();
    db::exec(
        st,
        "UPDATE mail_inbox SET important_by = 'again' WHERE important_by = 'rules'",
        &[],
    )?;
    db::commit(st)?;
    drop(one);
    look_back(api);
    Ok(())
}

/// How many of the last ones are shown with the settings.
const SHOWN: i64 = 8;

/// The settings, the last important messages with why, and how many of the last week's were.
pub fn shown(api: &Api) -> Result<Value> {
    let st = api.store()?;
    people::ensure(&st)?;
    let since = Py::Float(fusion_catalogue::clock::time() - 7.0 * 86_400.0);
    let count = |extra: &str| -> Result<i64> {
        Ok(db::i(&db::scalar(
            &st,
            &format!("SELECT COUNT(*) FROM mail_inbox WHERE COALESCE(dated, at) >= ? AND {NOT_ASIDE} {extra}"),
            std::slice::from_ref(&since),
        )?)
        .unwrap_or(0))
    };
    let last = db::all(
        &st,
        &format!(
            "SELECT * FROM mail_inbox WHERE important = 1 AND gone IS NULL AND {NOT_ASIDE} \
             ORDER BY COALESCE(dated, at) DESC, id DESC LIMIT ?"
        ),
        &[int(SHOWN)],
    )?;
    let last = last
        .iter()
        .map(|r| inbox::row_json(&st, r))
        .collect::<Result<Vec<_>>>()?;
    Ok(json!({
        "settings": load(&fusion_reads::api::home(api)),
        "week": {"important": count("AND important = 1")?, "all": count("")?},
        "last": last,
    }))
}

/// The settings changed, and the mail here looked at again by them.
pub fn put(api: &Arc<Api>, changes: &Map<String, Value>) -> Result<Value> {
    let home = fusion_reads::api::home(api);
    let set = changed(&load(&home), changes).map_err(|m| PyError::new("ValueError", m))?;
    save(&home, &set)
        .map_err(|e| PyError::new("OSError", format!("the settings couldn't be saved: {e}")))?;
    judge_again(api, &*api.store()?)?;
    shown(api)
}

/// The owner says a message is important, or isn't; with `sender`, so is everything from its sender from now on.
pub fn mark(api: &Arc<Api>, id: i64, important: bool, sender: bool) -> Result<Value> {
    let st = api.store()?;
    let row = inbox::row(&st, id)?;
    db::exec(
        &st,
        "UPDATE mail_inbox SET important = ?, important_why = ?, important_by = 'you' WHERE id = ?",
        &[
            int(i64::from(important)),
            text(
                &json!([if important {
                    "You marked it important"
                } else {
                    "You marked it not important"
                }])
                .to_string(),
            ),
            int(id),
        ],
    )?;
    db::commit(&st)?;
    if sender {
        let address = at(&row, "from_address").to_str().to_ascii_lowercase();
        if !address.contains('@') {
            return Err(PyError::new(
                "ValueError",
                "this message doesn't say who it's from, so only the message itself was marked",
            ));
        }
        let home = fusion_reads::api::home(api);
        let mut set = load(&home);
        for l in [&mut set.always, &mut set.never] {
            l.retain(|e| !e.eq_ignore_ascii_case(&address));
        }
        if important {
            set.always.push(address);
        } else {
            set.never.push(address);
        }
        (set.always, set.never) = (tidy(&set.always), tidy(&set.never));
        save(&home, &set)
            .map_err(|e| PyError::new("OSError", format!("the settings couldn't be saved: {e}")))?;
        judge_again(api, &st)?;
    }
    let row = inbox::row(&st, id)?;
    inbox::row_json(&st, &row)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(headers: &str, body: &str) -> Email {
        parse::parse(
            format!("{headers}\r\nDate: Mon, 5 Oct 2026 09:30:00 +0000\r\n\r\n{body}\r\n")
                .as_bytes(),
        )
        .unwrap()
    }

    fn mine() -> Facts {
        Facts {
            own: HashSet::from(["me@example.com".to_string()]),
            ..Facts::default()
        }
    }

    fn told(set: &Set, e: &Email, f: &Facts) -> Judged {
        judge(set, e, f, 1_791_192_600.0)
    }

    #[test]
    fn the_patterns_compile() {
        assert!(ALERTS.iter().all(|(r, _)| r.is_some()));
        assert!(SELLING.is_some() && NOBODY.is_some());
    }

    #[test]
    fn people_answers_and_asks_are_important_and_the_rest_is_not() {
        let set = Set::default();
        let hello = read(
            "From: Clara Moss <clara@example.org>\r\nTo: me@example.com\r\nSubject: Saturday",
            "See you there.",
        );
        assert_eq!(
            told(&set, &hello, &mine()),
            no("Nothing in it says it needs you")
        );
        let known = Facts {
            person: Some("Clara Moss".into()),
            ..mine()
        };
        assert_eq!(
            told(&set, &hello, &known),
            yes("From Clara Moss, someone you know")
        );
        let by_name = Facts {
            by_name: true,
            ..mine()
        };
        assert_eq!(
            told(&set, &hello, &by_name).why,
            ["From Clara Moss, by name: this address is new to Fusion"]
        );
        let written = Facts {
            wrote_to: true,
            answer: true,
            ..mine()
        };
        assert_eq!(
            told(&set, &hello, &written).why,
            [
                "An answer in a conversation you wrote in",
                "From someone you've written to"
            ]
        );
        // each rule can be turned off
        let quiet = Set {
            people: false,
            replies: false,
            ..Set::default()
        };
        assert!(!told(&quiet, &hello, &written).important);

        // asked for something: a stranger's counts with a day that's near, someone known's always
        let ask = |b: &str| {
            read(
                "From: office@school.example\r\nTo: me@example.com\r\nSubject: Trip",
                b,
            )
        };
        let by_day = ask("Could you send the signed form by Friday?");
        assert_eq!(
            told(&set, &by_day, &mine()).why,
            ["Asks you: “Could you send the signed form by Friday?”"]
        );
        let some_day = ask("Could you send the signed form?");
        assert!(!told(&set, &some_day, &mine()).important);
        assert_eq!(told(&set, &some_day, &known).why.len(), 2);
        // what the older message it quotes asks isn't asked again
        let quoted = ask(
            "Thanks.\r\n\r\nOn Mon, 5 Oct 2026, me wrote:\r\n> Could you send the form by Friday?",
        );
        assert!(!told(&set, &quoted, &mine()).important);
    }

    #[test]
    fn mail_to_many_copies_and_machines_are_left_alone() {
        let set = Set::default();
        let known = Facts {
            person: Some("Clara Moss".into()),
            ..mine()
        };
        let many: Vec<String> = (0..12).map(|i| format!("p{i}@example.org")).collect();
        let crowd = read(
            &format!(
                "From: clara@example.org\r\nTo: me@example.com, {}\r\nSubject: Party",
                many.join(", ")
            ),
            "Come!",
        );
        assert_eq!(told(&set, &crowd, &known), no("Sent to 13 people"));
        let copied = read(
            "From: clara@example.org\r\nTo: bob@example.org\r\nCc: me@example.com\r\nSubject: Plan",
            "Bob, here it is.",
        );
        assert_eq!(told(&set, &copied, &known), no("You're only copied on it"));
        let news = read(
            "From: Clara Moss <clara@example.org>\r\nTo: me@example.com\r\nList-Unsubscribe: <mailto:x@example.org>\r\n\
             Subject: My newsletter",
            "Hello all.",
        );
        assert!(!told(&set, &news, &known).important);
        for from in [
            "no-reply@shop.example",
            "notifications@site.example",
            "orders-noreply@shop.example",
        ] {
            let e = read(
                &format!("From: {from}\r\nTo: me@example.com\r\nSubject: Your order"),
                "Please send your review by Friday.",
            );
            assert_eq!(
                told(&set, &e, &mine()),
                no("A newsletter or an automatic message"),
                "{from}"
            );
        }
        let own = read(
            "From: me@example.com\r\nTo: clara@example.org\r\nSubject: Hi",
            "Hi",
        );
        assert_eq!(told(&set, &own, &known), no("You sent it"));
    }

    #[test]
    fn what_the_owner_says_comes_first() {
        let e = |from: &str, subject: &str, body: &str| {
            read(
                &format!("From: {from}\r\nTo: me@example.com\r\nSubject: {subject}"),
                body,
            )
        };
        let set = Set {
            always: vec!["school.example".into(), "Theo Park".into()],
            never: vec!["@loud.example".into(), "clara@example.org".into()],
            words: vec!["Boiler".into()],
            ..Set::default()
        };
        let known = Facts {
            person: Some("Clara Moss".into()),
            ..mine()
        };
        // a domain and what's under it, a name, automatic mail too
        assert!(
            told(
                &set,
                &e("no-reply@mail.school.example", "Closed today", "Snow."),
                &mine()
            )
            .important
        );
        assert!(!told(&set, &e("x@preschool.example", "Hi", "Hi"), &mine()).important);
        assert!(told(&set, &e("Theo Park <t@a.example>", "Hi", "Hi"), &mine()).important);
        assert_eq!(
            told(&set, &e("clara@example.org", "Boiler", "Hi"), &known),
            no("You never want to be told of mail from Clara Moss")
        );
        // a word: anywhere in a person's mail, in the subject only of a machine's
        assert_eq!(
            told(&set, &e("a@b.example", "Hi", "The boiler broke."), &mine()),
            yes("It says “Boiler”")
        );
        assert!(!told(&set, &e("news@b.example", "Hi", "New boiler!"), &mine()).important);
        assert!(told(&set, &e("news@b.example", "Boiler recall", ""), &mine()).important);
        assert!(!told(&set, &e("a@b.example", "Boilers", ""), &mine()).important);
    }

    #[test]
    fn warnings_are_told_from_advertising() {
        for (subject, what) in [
            (
                "Your payment failed",
                Some("A payment failed or is overdue"),
            ),
            (
                "Invoice 41 is overdue",
                Some("A payment failed or is overdue"),
            ),
            (
                "Security alert: new sign-in on Linux",
                Some("The security of an account changed"),
            ),
            (
                "Your flight FX 12 has been delayed",
                Some("A trip or an appointment changed"),
            ),
            (
                "Your domain example.org expires tomorrow",
                Some("Something of yours is about to stop"),
            ),
            ("Your 20% off voucher expires tonight", None),
            ("Payment received, thank you", None),
            ("Your order is on its way", None),
        ] {
            assert_eq!(alert_in(subject), what, "{subject}");
        }
        let e = read(
            "From: no-reply@bank.example\r\nTo: me@example.com\r\nSubject: Your payment failed",
            "",
        );
        let alert = Facts {
            alert: alert_in("Your payment failed"),
            ..mine()
        };
        assert!(told(&Set::default(), &e, &alert).important);
        assert!(!told(&Set::default(), &e, &mine()).important);
        let off = Set {
            alerts: false,
            ..Set::default()
        };
        assert!(!told(&off, &e, &alert).important);
    }

    #[test]
    fn settings_are_checked_and_tidied() {
        let of = |v: Value| changed(&Set::default(), v.as_object().unwrap());
        let set =
            of(json!({"asks": false, "always": [" a@b.example ", "A@B.example", ""]})).unwrap();
        assert!(!set.asks && set.people);
        assert_eq!(set.always, ["a@b.example"]);
        assert!(of(json!({"colour": 1})).unwrap_err().contains("colour"));
        assert!(of(json!({"words": "boiler"})).is_err());
    }
}
