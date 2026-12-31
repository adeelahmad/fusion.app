//! The person's own way with their mail (ADR-204): rules, templates and kept searches, all in `mail.json`.
//!
//! A rule is a search and what to do with what it finds, as Gmail's filters are, so there's one language to learn. It can
//! also ask a model whether an email is what it's about ([`crate::judge`], ADR-225): the search comes first and costs
//! nothing, and the model is asked on a thread of its own, so mail never waits for it to be shown. Rules
//! are looked at once for each message, as it comes to the inbox, and only for mail that's new: moving an old one back to
//! the inbox leaves it there. No rule sends, answers or passes mail on.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use fusion_catalogue::Store;
use fusion_config::{PyError, Result};
use fusion_reads::api::Api;
use fusion_reads::db;
use pycompat::Py;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};

use crate::boxes::{self, Asked, Do};
use crate::settings::{self, Account, MailSettings, Rule, Search, Template};
use crate::{hands, html, inbox, judge, search};

/// Mail older than this when it comes is old mail brought in, which no rule touches, in seconds.
const NEW: f64 = 7.0 * 86400.0;
/// The most of each kept.
const MOST: usize = 200;
/// The most searches beside the folders (each is counted as the page opens).
const MOST_SEARCHES: usize = 30;
/// The longest search, and the longest name.
const LONGEST: usize = 500;
/// The longest template, in bytes.
const MOST_WRITTEN: usize = 1 << 20;

fn bad(m: impl Into<String>) -> PyError {
    PyError::new("ValueError", m.into())
}

fn now() -> f64 {
    fusion_catalogue::clock::time()
}

/// How many emails a rule is tried on.
const TRIED: usize = 12;
/// How many an AI is asked about when a rule is tried: it takes seconds for each.
const TRIED_BY_AI: usize = 6;
/// The most emails of the inbox a model is asked about when a rule is done to it, the newest.
const MOST_ASKED: usize = 500;

/// `{rules, templates, searches}`, and what a rule's model last ran into (`trouble`, by the rule's number).
pub fn own(home: &Path, s: &MailSettings) -> Value {
    let rules: Vec<Value> = s.rules.iter().map(shown).collect();
    json!({"rules": rules, "templates": s.templates, "searches": s.searches, "trouble": judge::troubles(home)})
}

/// A rule without the numbers it learnt, which say nothing to a person.
pub fn shown(r: &Rule) -> Value {
    json!(Rule {
        lesson: String::new(),
        ..r.clone()
    })
}

fn list<T: DeserializeOwned>(b: &Map<String, Value>, k: &str) -> Result<Option<Vec<T>>> {
    match b.get(k) {
        None => Ok(None),
        Some(v) => serde_json::from_value(v.clone())
            .map(Some)
            .map_err(|e| bad(format!("{k}: {e}"))),
    }
}

/// Each without a number gets the next one.
fn numbered<T>(list: &mut [T], id: impl Fn(&mut T) -> &mut u64) {
    let mut next = list.iter_mut().map(|x| *id(x)).max().unwrap_or(0);
    let mut seen = std::collections::HashSet::new();
    for x in list {
        let i = id(x);
        if *i == 0 || !seen.insert(*i) {
            next += 1;
            *i = next;
            seen.insert(next);
        }
    }
}

fn name(s: &str) -> String {
    s.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(120)
        .collect()
}

fn checked(r: &mut Rule) -> Result<()> {
    r.name = name(&r.name);
    r.q = r.q.trim().to_string();
    r.folder = r.folder.trim().to_string();
    if r.q.chars().count() > LONGEST {
        return Err(bad(format!(
            "A rule's search is at most {LONGEST} characters."
        )));
    }
    let q = search::read(&r.q, now(), 0);
    if q.place.is_some() {
        return Err(bad(
            "A rule is about mail as it comes to the inbox, so leave out in:.",
        ));
    }
    judge::checked(r)?;
    if q.parts.is_empty() && !judge::asks(r) {
        return Err(bad(
            "Say which email the rule is for, such as from:shop.example.",
        ));
    }
    match r.put.as_str() {
        "" | "archive" | "trash" | "spam" => r.folder.clear(),
        "move" if r.folder.is_empty() => return Err(bad("Pick the folder it goes to.")),
        "move" if r.folder.contains(['\r', '\n', '\0']) => {
            return Err(bad("A folder's name is one line."));
        }
        "move" => {}
        other => {
            return Err(bad(format!(
                "put: archive, trash, spam, move or nothing, not {other:?}"
            )));
        }
    }
    if r.put.is_empty() && !r.read && !r.star {
        return Err(bad("Pick what the rule does."));
    }
    Ok(())
}

fn save(home: &Path, s: &MailSettings) -> Result<()> {
    settings::save(home, s).map_err(|e| {
        PyError::new(
            "OSError",
            format!("your email settings can't be written: {e}"),
        )
    })
}

/// The lists given kept in place of those there; the others stay.
pub fn put(api: &Api, home: &Path, b: &Map<String, Value>) -> Result<Value> {
    let mut s = settings::load(home);
    if let Some(mut l) = list::<Rule>(b, "rules")? {
        for r in &mut l {
            checked(r)?;
            learnt(api, &s.rules, r)?;
            judge::trouble(home, r.id, None);
        }
        numbered(&mut l, |r| &mut r.id);
        s.rules = l;
    }
    if let Some(mut l) = list::<Template>(b, "templates")? {
        for t in &mut l {
            t.name = name(&t.name);
            t.subject = t.subject.replace(['\r', '\n'], " ").trim().to_string();
            if t.html.len() > MOST_WRITTEN {
                return Err(bad(
                    "That's too long for a template. Take its pictures out and try again.",
                ));
            }
            t.html = html::written(&t.html);
            if t.name.is_empty() {
                return Err(bad("Give the template a name."));
            }
        }
        numbered(&mut l, |t| &mut t.id);
        s.templates = l;
    }
    if let Some(mut l) = list::<Search>(b, "searches")? {
        for x in &mut l {
            x.q = x.q.trim().to_string();
            x.name = name(if x.name.trim().is_empty() {
                &x.q
            } else {
                &x.name
            });
            if x.q.is_empty() || x.q.chars().count() > LONGEST {
                return Err(bad(format!(
                    "A search to keep is 1 to {LONGEST} characters."
                )));
            }
        }
        if l.len() > MOST_SEARCHES {
            return Err(bad(format!(
                "At most {MOST_SEARCHES} searches are kept. Remove one first."
            )));
        }
        numbered(&mut l, |x| &mut x.id);
        s.searches = l;
    }
    if s.rules.len() > MOST || s.templates.len() > MOST {
        return Err(bad(format!(
            "At most {MOST} rules and {MOST} templates are kept. Remove one first."
        )));
    }
    // (teaching can take a while: what else changed meanwhile stays)
    let mut kept = settings::load(home);
    (kept.rules, kept.templates, kept.searches) = (s.rules, s.templates, s.searches);
    save(home, &kept)?;
    Ok(own(home, &kept))
}

/// A rule taught by examples knows what it learnt: as before when they're the same, else taught now.
fn learnt(api: &Api, before: &[Rule], r: &mut Rule) -> Result<()> {
    if r.by != judge::EXAMPLES {
        return Ok(());
    }
    let same = |x: &&Rule| !x.lesson.is_empty() && x.yes == r.yes && x.no == r.no;
    match before.iter().find(same) {
        Some(x) => {
            r.lesson.clone_from(&x.lesson);
            Ok(())
        }
        None => judge::teach(api, r),
    }
}

/// One more rule, on. The same one again is the one that's there.
pub fn add(api: &Api, home: &Path, b: &Map<String, Value>) -> Result<Rule> {
    let mut r: Rule = serde_json::from_value(Value::Object(b.clone()))
        .map_err(|e| bad(format!("the rule: {e}")))?;
    (r.id, r.on) = (0, true);
    checked(&mut r)?;
    learnt(api, &settings::load(home).rules, &mut r)?;
    let mut s = settings::load(home);
    let same = |x: &Rule| {
        (&x.q, x.read, x.star, &x.put, &x.folder) == (&r.q, r.read, r.star, &r.put, &r.folder)
            && (&x.ask, &x.by, &x.yes, &x.no) == (&r.ask, &r.by, &r.yes, &r.no)
    };
    if let Some(x) = s.rules.iter_mut().find(|x| same(x)) {
        x.on = true;
        let x = x.clone();
        save(home, &s)?;
        return Ok(x);
    }
    if s.rules.len() >= MOST {
        return Err(bad(format!(
            "At most {MOST} rules are kept. Remove one first."
        )));
    }
    s.rules.push(r);
    numbered(&mut s.rules, |r| &mut r.id);
    save(home, &s)?;
    s.rules
        .last()
        .cloned()
        .ok_or_else(|| PyError::new("RuntimeError", "the rule wasn't kept"))
}

pub fn remove(home: &Path, id: u64) -> Result<()> {
    let mut s = settings::load(home);
    let before = s.rules.len();
    s.rules.retain(|r| r.id != id);
    if s.rules.len() == before {
        return Err(PyError::new("KeyError", format!("no rule {id}")));
    }
    save(home, &s)
}

/// What a rule does, its marks first: once it's moved, the server knows it by another number.
fn does(r: &Rule) -> Vec<Do> {
    let mut out = Vec::new();
    if r.read {
        out.push(Do::Read(true));
    }
    if r.star {
        out.push(Do::Star(true));
    }
    match r.put.as_str() {
        "archive" => out.push(Do::Archive),
        "trash" => out.push(Do::Trash),
        "spam" => out.push(Do::Spam),
        "move" => out.push(Do::Move {
            to: r.folder.clone(),
            from: None,
        }),
        _ => {}
    }
    out
}

/// A rule by its number.
pub fn get(home: &Path, id: u64) -> Result<Rule> {
    settings::load(home)
        .rules
        .into_iter()
        .find(|r| r.id == id)
        .ok_or_else(|| PyError::new("KeyError", format!("no rule {id}")))
}

/// What a rule's search finds in the inbox, the oldest first.
fn found(st: &Store, r: &Rule) -> Result<Vec<i64>> {
    let all = boxes::all_of(
        st,
        &Asked {
            view: "inbox".into(),
            q: Some(r.q.clone()).filter(|q| !q.is_empty()),
            ..Asked::default()
        },
    )?;
    let mut ids = Vec::new();
    for i in all {
        // (one sent and not answered shows in the inbox, and isn't mail that came)
        if in_inbox(st, i)? {
            ids.push(i);
        }
    }
    Ok(ids)
}

/// What a rule would say of the newest email in the inbox, with nothing done: `{emails: [{id, from, subject, dated, yes,
/// sure}]}`. `yes` is null while a rule taught by examples has too few of them; those it's given come back as given.
pub fn tried(api: &Arc<Api>, b: &Map<String, Value>) -> Result<Value> {
    let mut r: Rule = serde_json::from_value(Value::Object(b.clone()))
        .map_err(|e| bad(format!("the rule: {e}")))?;
    let skip = b.get("skip").and_then(Value::as_u64).unwrap_or(0) as usize;
    r.q = r.q.trim().to_string();
    let teaching = r.by == judge::EXAMPLES;
    if teaching {
        if r.yes.len() >= judge::FEWEST && r.no.len() >= judge::FEWEST {
            judge::checked(&mut r)?;
            judge::teach(api, &mut r)?;
        } else {
            r.lesson.clear();
        }
    } else {
        judge::checked(&mut r)?;
    }
    let st = api.store()?;
    let mut ids = found(&st, &r)?;
    let of = ids.len();
    ids.reverse();
    let few = matches!(r.by.as_str(), "" | judge::EXAMPLES);
    let ids: Vec<i64> = ids
        .into_iter()
        .skip(skip)
        .take(if few { TRIED } else { TRIED_BY_AI })
        .collect();
    let mut model = if judge::asks(&r) && !(teaching && r.lesson.is_empty()) {
        Some(judge::of(api, &r).map_err(|e| PyError::new("RuntimeError", e))?)
    } else {
        None
    };
    let mut out = Vec::new();
    for id in ids {
        let row = inbox::row(&st, id)?;
        let given = r.yes.contains(&id) || r.no.contains(&id);
        let sure = match &mut model {
            Some(m) => Some(
                judge::text_of(&st, id)
                    .map_err(|e| e.message)
                    .and_then(|t| m.say(&t))
                    .map_err(|e| PyError::new("RuntimeError", e))?,
            ),
            None => None,
        };
        let yes = if given {
            Some(r.yes.contains(&id))
        } else if judge::asks(&r) {
            sure.map(|x| x.0)
        } else {
            Some(true)
        };
        let text = |k: &str| fusion_reads::py::str_or_empty(db::at(&row, k));
        let from = Some(text("from_name"))
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| text("from_address"));
        out.push(json!({
            "id": id, "from": from, "subject": text("subject"),
            "dated": fusion_reads::py::number(db::at(&row, "dated")),
            "yes": yes, "sure": sure.map(|x| (x.1 * 1000.0).round() / 1000.0), "given": given,
        }));
    }
    Ok(json!({"emails": out, "of": of, "needs": judge::FEWEST}))
}

/// A rule done to what's in the inbox now: `{done, undo}`. `step` is told how far a model has got, and says whether to
/// go on; what it said yes to until then is done.
pub fn run(
    api: &Arc<Api>,
    home: &Path,
    id: u64,
    step: &dyn Fn(usize, usize) -> bool,
) -> Result<Value> {
    let set = settings::load(home);
    let r = &get(home, id)?;
    let st = &*api.store()?;
    let mut ids = Vec::new();
    for i in found(st, r)? {
        if has_folder(st, i, r)? {
            ids.push(i);
        }
    }
    if judge::asks(r) {
        ids.reverse();
        ids.truncate(MOST_ASKED);
        let said = |e: String| {
            judge::trouble(home, id, Some(&e));
            PyError::new(
                "RuntimeError",
                format!("The rule's model couldn't be asked: {e}"),
            )
        };
        let mut model = judge::of(api, r).map_err(said)?;
        let (all, mut yes) = (ids.len(), Vec::new());
        for (n, i) in ids.into_iter().enumerate() {
            if !step(n, all) {
                break;
            }
            let Ok(text) = judge::text_of(st, i) else {
                continue;
            };
            // (it may have been moved while the others were read)
            if model.say(&text).map_err(said)?.0 && in_inbox(st, i)? {
                yes.push(i);
            }
        }
        judge::trouble(home, id, None);
        ids = yes;
    }
    let mut undo = Value::Null;
    for d in does(r) {
        let (v, told) = boxes::act(st, &set, &ids, false, &d)?;
        if undo.is_null() {
            undo = v["undo"].clone();
        }
        for a in &told {
            hands::wake(a);
        }
    }
    hands::changed(api, "");
    Ok(json!({"done": ids.len(), "undo": undo}))
}

/// Whether the message's account has the folder the rule puts things in.
fn has_folder(st: &Store, id: i64, r: &Rule) -> Result<bool> {
    Ok(r.put != "move"
        || db::one(
            st,
            "SELECT 1 FROM mail_folders f JOIN mail_inbox i ON i.account = f.account WHERE i.id = ? AND f.name = ?",
            &[Py::Int(id.into()), Py::Str(r.folder.clone())],
        )?
        .is_some())
}

fn in_inbox(st: &Store, id: i64) -> Result<bool> {
    Ok(boxes::places(st, id)?
        .as_array()
        .is_some_and(|l| l.iter().any(|p| p["role"] == "inbox")))
}

/// What the rules made of a message that came.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ruled {
    /// It's in the inbox.
    Stays,
    /// A rule put it somewhere else.
    Away,
    /// A model is being asked; and whether it's important is worked out after.
    Asking,
}

/// A message that just came to the inbox: what the person's rules say done to it, once. A failure is only logged: the
/// message is safe, in the inbox.
pub fn arrived(api: &Arc<Api>, id: i64, mailbox: &str, account: &Account) -> Ruled {
    look(api, id, mailbox, account).unwrap_or_else(|e| {
        fusion_reads::logs::warning(&format!(
            "mail: your rules couldn't be applied to a new email: {}",
            e.message
        ));
        Ruled::Stays
    })
}

fn look(api: &Arc<Api>, id: i64, mailbox: &str, account: &Account) -> Result<Ruled> {
    if !mailbox.eq_ignore_ascii_case("INBOX") && mailbox != account.mailbox {
        return Ok(Ruled::Stays);
    }
    let st = api.store()?;
    let row = inbox::row(&st, id)?;
    let new = fusion_reads::py::number(db::at(&row, "dated")).is_none_or(|d| now() - d < NEW);
    if !new || !matches!(db::at(&row, "ruled"), Py::None) || !in_inbox(&st, id)? {
        return Ok(Ruled::Stays);
    }
    let set = settings::load(&fusion_reads::api::home(api));
    let mut asks = false;
    for r in set.rules.iter().filter(|r| r.on && judge::asks(r)) {
        asks |= about(&st, id, r)?;
    }
    // before now: it waits for a model, also when Fusion is closed meanwhile
    ruled(&st, id, if asks { -now() } else { now() })?;
    if asks {
        ask(api);
        return Ok(Ruled::Asking);
    }
    Ok(if done(api, &st, &set, id, account, &HashMap::new())? {
        Ruled::Away
    } else {
        Ruled::Stays
    })
}

/// Whether a message still waits for what a model says of it.
pub fn asking(api: &Api, id: i64) -> bool {
    let look = || {
        let st = api.store()?;
        db::one(
            &st,
            "SELECT 1 FROM mail_inbox WHERE id = ? AND ruled < 0",
            &[Py::Int(id.into())],
        )
    };
    look().is_ok_and(|r| r.is_some())
}

fn ruled(st: &Store, id: i64, at: f64) -> Result<()> {
    db::exec(
        st,
        "UPDATE mail_inbox SET ruled = ? WHERE id = ?",
        &[Py::Float(at), Py::Int(id.into())],
    )?;
    db::commit(st)
}

/// Whether the rule's search finds the message, and its account has the rule's folder.
fn about(st: &Store, id: i64, r: &Rule) -> Result<bool> {
    Ok((r.q.is_empty() || boxes::is_found(st, id, &r.q)?) && has_folder(st, id, r)?)
}

/// What the rules say, done to a message. `said`: what the models said, by the rule's number. Whether it's out of the
/// inbox.
fn done(
    api: &Arc<Api>,
    st: &Store,
    set: &MailSettings,
    id: i64,
    account: &Account,
    said: &HashMap<u64, bool>,
) -> Result<bool> {
    let row = inbox::row(st, id)?;
    let muted = db::one(
        st,
        "SELECT 1 FROM mail_inbox WHERE thread = ? AND muted = 1 AND id <> ? LIMIT 1",
        &[db::at(&row, "thread").clone(), Py::Int(id.into())],
    )?
    .is_some();
    let mut all: Vec<Do> = Vec::new();
    for r in set.rules.iter().filter(|r| r.on) {
        let yes = !judge::asks(r) || said.get(&r.id) == Some(&true);
        if yes && about(st, id, r)? {
            all.extend(does(r));
        }
    }
    if muted {
        all.push(Do::Mute(true));
    }
    let mark = |d: &Do| matches!(d, Do::Read(_) | Do::Star(_));
    let marks = all.iter().filter(|d| mark(d));
    // (the first that puts it somewhere decides)
    let put = all.iter().find(|d| !mark(d));
    let mut told = std::collections::HashSet::new();
    for d in marks.chain(put) {
        told.extend(boxes::act(st, set, &[id], false, d)?.1);
    }
    for a in &told {
        hands::wake(a);
    }
    if !all.is_empty() {
        hands::changed(api, &account.id);
    }
    Ok(put.is_some())
}

/// The homes whose waiting mail is being asked about, and whether more came since.
static ASKING: Mutex<Vec<(PathBuf, bool)>> = Mutex::new(Vec::new());

/// Asks the models about the messages that wait for them, on a thread of its own: one at a time, the oldest first.
pub fn ask(api: &Arc<Api>) {
    let home = fusion_reads::api::home(api);
    {
        let mut all = ASKING.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(x) = all.iter_mut().find(|x| x.0 == home) {
            x.1 = true;
            return;
        }
        all.push((home.clone(), false));
    }
    let api = api.clone();
    let mine = home.clone();
    let started = std::thread::Builder::new()
        .name("mail rules".into())
        .spawn(move || {
            loop {
                if let Err(e) = waiting(&api) {
                    fusion_reads::logs::warning(&format!(
                        "mail: your rules couldn't be applied to new email: {}",
                        e.message
                    ));
                }
                let mut all = ASKING.lock().unwrap_or_else(|e| e.into_inner());
                match all.iter_mut().find(|x| x.0 == mine) {
                    Some(x) if x.1 => x.1 = false,
                    _ => {
                        all.retain(|x| x.0 != mine);
                        break;
                    }
                }
            }
        });
    if let Err(e) = started {
        ASKING
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|x| x.0 != home);
        fusion_reads::logs::warning(&format!("mail: your rules can't ask a model: {e}"));
    }
}

fn waiting(api: &Arc<Api>) -> Result<()> {
    let st = api.store()?;
    // (a home that never had an account has no Inbox yet)
    crate::people::ensure(&st)?;
    let home = fusion_reads::api::home(api);
    while let Some(m) = db::one(
        &st,
        "SELECT id, account FROM mail_inbox WHERE ruled < 0 ORDER BY ruled DESC, id LIMIT 1",
        &[],
    )? {
        let Some(id) = db::i(db::at(&m, "id")) else {
            break;
        };
        let set = settings::load(&home);
        let name = fusion_reads::py::str_or_empty(db::at(&m, "account"));
        let Some(account) = settings::find(&set, &name) else {
            ruled(&st, id, now())?;
            continue;
        };
        // (the person may have moved it themselves by now)
        let put = || -> Result<bool> {
            if !in_inbox(&st, id)? {
                return Ok(true);
            }
            let said = asked(api, &st, &home, &set, id)?;
            Ok(!in_inbox(&st, id)? || done(api, &st, &set, id, account, &said)?)
        };
        let away = put();
        // looked at, however it went: what goes wrong with one never holds up the others
        ruled(&st, id, now())?;
        let away = away.unwrap_or_else(|e| {
            fusion_reads::logs::warning(&format!(
                "mail: your rules couldn't be applied to a new email: {}",
                e.message
            ));
            false
        });
        crate::important::arrived(
            api,
            id,
            if away { "" } else { account.mailbox.as_str() },
            account,
        );
    }
    Ok(())
}

/// What each rule's model says of a message. One that can't be asked says nothing, so its rule leaves the message be.
fn asked(
    api: &Arc<Api>,
    st: &Store,
    home: &Path,
    set: &MailSettings,
    id: i64,
) -> Result<HashMap<u64, bool>> {
    let text = judge::text_of(st, id)?;
    let mut out = HashMap::new();
    for r in set.rules.iter().filter(|r| r.on && judge::asks(r)) {
        if !about(st, id, r)? {
            continue;
        }
        match judge::of(api, r).and_then(|mut m| m.say(&text)) {
            Ok((yes, _)) => {
                judge::trouble(home, r.id, None);
                out.insert(r.id, yes);
            }
            Err(e) => {
                judge::trouble(home, r.id, Some(&e));
                fusion_reads::logs::warning(&format!(
                    "mail: a rule's model couldn't be asked, so an email stays where it is: {e}"
                ));
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rule_says_which_mail_and_what_to_do() {
        let check = |v: Value| {
            let mut r: Rule = serde_json::from_value(v).unwrap();
            checked(&mut r).map_err(|e| e.message)
        };
        assert_eq!(
            check(json!({"q": "from:shop.example", "put": "archive"})),
            Ok(())
        );
        assert_eq!(
            check(json!({"ask": "It's an invoice", "star": true})),
            Ok(())
        );
        for (v, says) in [
            (json!({"q": " ", "read": true}), "which email"),
            (json!({"by": "main", "read": true}), "Say what the email"),
            (json!({"q": "in:sent beans", "read": true}), "leave out in:"),
            (json!({"q": "beans"}), "what the rule does"),
            (json!({"q": "beans", "put": "move"}), "Pick the folder"),
            (json!({"q": "beans", "put": "forward"}), "archive, trash"),
        ] {
            let e = check(v.clone()).unwrap_err();
            assert!(e.contains(says), "{v}: {e}");
        }
    }

    #[test]
    fn numbers_are_given_once() {
        let mut l: Vec<Search> = [0, 3, 3, 0]
            .into_iter()
            .map(|id| Search {
                id,
                ..Search::default()
            })
            .collect();
        numbered(&mut l, |x| &mut x.id);
        assert_eq!(l.iter().map(|x| x.id).collect::<Vec<_>>(), [4, 3, 5, 6]);
    }
}
