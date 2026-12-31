//! "Is this a dog?": the finds that say the same thing, asked about with one clip.
//!
//! The clip shown is the least sure one, so a yes settles them all: every find at least as sure, in every file, and
//! those found later. A no settles that one and the less sure ones; the next question shows the middle one of what's
//! left, so a few answers find where the model starts to be right. Something else said keeps the other finds waiting:
//! only the clip shown gets the new name.

use std::collections::HashMap;

use fusion_catalogue::Store;
use fusion_catalogue::store::Db;
use fusion_config::Result;
use fusion_reads::db::{at, i as int_of};
use pycompat::{Dict, Py};
use serde_json::{Map, Value, json};

use crate::concepts;
use crate::kinds::{Asked, Kind, Said, Settled, Want};
use crate::store::{self, Before, Entry, i, lookup_error, t, value_error};

pub struct Is;

/// A group as it's asked about.
#[derive(Debug, Clone)]
pub struct Group {
    pub id: i64,
    pub topic: String,
    pub concept: String,
    pub who: String,
    pub said_no: bool,
    pub later: bool,
    pub waiting: i64,
}

fn group_of(r: &Dict) -> Group {
    let word = |k: &str| at(r, k).str_value().unwrap_or("").to_string();
    Group {
        id: int_of(at(r, "id")).unwrap_or(0),
        topic: word("topic"),
        concept: word("concept"),
        who: word("who"),
        said_no: *at(r, "no_at") != Py::None,
        later: *at(r, "later") != Py::None,
        waiting: int_of(at(r, "n")).unwrap_or(0),
    }
}

/// Words in a list for SQL, quoted; nothing that isn't a plain word gets in.
fn quoted(words: &[String]) -> String {
    words
        .iter()
        .filter(|w| w.chars().all(|c| c.is_ascii_alphabetic()))
        .map(|w| format!("'{w}'"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// A file that isn't in the trash (a recording's is kept with what kind of sound it is).
const HERE: &str = "r.state != 'trashed' AND NOT EXISTS (SELECT 1 FROM media_class k WHERE k.media_id = r.media_id AND \
    k.chosen = 'trashed')";

/// Which finds a question may show: the ones that wait, in files that are there.
fn wheres(want: &Want) -> String {
    let mut w = format!("f.state = 'waiting' AND {HERE}");
    if !want.clips.is_empty() {
        w.push_str(&format!(" AND f.kind IN ({})", quoted(&want.clips)));
    }
    if let Some(rid) = want.resource {
        w.push_str(&format!(" AND f.resource_id = {rid}"));
    }
    w
}

/// The groups with something waiting, the most common first; those answered "not sure" after the others.
fn waiting(db: &Db, want: &Want) -> Result<Vec<Group>> {
    let mut w = wheres(want);
    if !want.topics.is_empty() {
        w.push_str(&format!(" AND g.topic IN ({})", quoted(&want.topics)));
    }
    for t in &want.not {
        w.push_str(&format!(" AND g.topic != '{t}'"));
    }
    let rows = db.dicts(
        &format!(
            "SELECT g.id, g.topic, g.concept, g.who, g.no_at, g.later, COUNT(*) AS n FROM confirm_finds f \
             JOIN confirm_groups g ON g.id = f.group_id JOIN resources r ON r.id = f.resource_id WHERE {w} \
             GROUP BY g.id ORDER BY g.later IS NOT NULL, g.later, n DESC, g.id"
        ),
        &[],
    )?;
    // a person is asked about once: with the guess most of their finds make
    let mut asked = std::collections::HashSet::new();
    Ok(rows
        .iter()
        .map(group_of)
        .filter(|g| {
            g.topic != "gender" || !concepts::one_person(&g.who) || asked.insert(g.who.clone())
        })
        .collect())
}

const FIND: &str = "SELECT f.*, r.kind AS rkind, r.media_id, r.path, COALESCE(m.name, r.name) AS name, \
    COALESCE(m.title, r.title) AS title, p.file AS pfile FROM confirm_finds f JOIN resources r ON r.id = f.resource_id \
    LEFT JOIN media m ON m.id = r.media_id LEFT JOIN derivatives p ON p.id = f.frame";

/// The clip that asks: the least sure of those that wait, or the middle one once somebody said no.
fn clip(db: &Db, g: &Group, want: &Want) -> Result<Option<Dict>> {
    let skip = if g.said_no { g.waiting / 2 } else { 0 };
    db.one(
        &format!(
            "{FIND} WHERE f.group_id = ? AND {} ORDER BY f.sure, p.file IS NULL AND f.kind = 'video', f.id LIMIT 1 OFFSET ?",
            wheres(want)
        ),
        &[i(g.id), i(skip)],
    )
}

/// Clips one answer covers, for picking out those that aren't: the least sure of what waits (from the middle on once
/// somebody said no), one of each file before a second of any. Only what can be seen or heard.
fn members(db: &Db, g: &Group, want: &Want) -> Result<Vec<Dict>> {
    let skip = if g.said_no { g.waiting / 2 } else { 0 };
    let rows = db.dicts(
        &format!(
            "{FIND} WHERE f.group_id = ? AND f.kind != 'text' AND {} ORDER BY f.sure, f.id LIMIT ? OFFSET ?",
            wheres(want)
        ),
        &[i(g.id), i(want.members as i64 * 10), i(skip)],
    )?;
    let mut files = std::collections::HashSet::new();
    let (first, again): (Vec<Dict>, Vec<Dict>) = rows
        .into_iter()
        .filter(|r| at(r, "kind").str_value() == Some("sound") || !find_json(r)["image"].is_null())
        .partition(|r| files.insert(int_of(at(r, "resource_id"))));
    let mut out: Vec<Dict> = first.into_iter().chain(again).take(want.members).collect();
    let sure = |r: &Dict| store::number(at(r, "sure")).unwrap_or(0.5);
    out.sort_by(|a, b| sure(a).total_cmp(&sure(b)));
    Ok(out)
}

/// A find as it's shown.
pub fn find_json(r: &Dict) -> Value {
    let rid = int_of(at(r, "resource_id")).unwrap_or(0);
    let target = int_of(at(r, "media_id")).map_or(format!("x{rid}"), |m| format!("m{m}"));
    let get = |k: &str| pycompat::to_json(at(r, k));
    let kind = at(r, "kind").to_str();
    let image = match int_of(at(r, "frame")).filter(|_| *at(r, "pfile") != Py::None) {
        Some(f) => json!(format!("/api/resources/{target}/derivatives/{f}/file")),
        None if at(r, "rkind").str_value() == Some("image") && *at(r, "path") != Py::None => {
            json!(format!("/api/gallery/small/{target}?side=1280"))
        }
        None => Value::Null,
    };
    let image = if kind == "sound" { Value::Null } else { image };
    let boxed: Value = at(r, "box")
        .str_value()
        .and_then(|b| serde_json::from_str(b).ok())
        .unwrap_or(Value::Null);
    json!({
        "find": get("id"), "ref": target, "kind": kind, "file": get("rkind"),
        "name": at(r, "title").str_value().filter(|t| !t.is_empty()).map_or_else(|| get("name"), |t| json!(t)),
        "t0": get("t0"), "t1": get("t1"), "page": get("page"), "box": boxed, "image": image, "text": get("text"),
        "confidence": get("conf"), "node": get("node"),
    })
}

/// The person's name, where the group is about one who has a name.
pub fn name_of(db: &Db, who: &str) -> Result<Option<String>> {
    let Some(id) = who.strip_prefix('v').and_then(|v| v.parse::<i64>().ok()) else {
        return Ok(None);
    };
    Ok(db
        .first("SELECT name FROM voices WHERE id = ?", &[i(id)])?
        .and_then(|r| r.values.first().map(Py::to_str))
        // (a voice nobody named yet)
        .filter(|n| !n.starts_with("Unknown ")))
}

/// Whether an answer about this group says it for all of it.
fn whole(g: &Group) -> bool {
    concepts::same_for_all(&g.topic, &g.who)
}

/// What a yes would settle.
fn covers(db: &Db, g: &Group, sure: f64) -> Result<Value> {
    let at_least = if whole(g) { 0.0 } else { sure };
    let rows = db.dicts(
        &format!(
            "SELECT f.kind, COUNT(*) AS n FROM confirm_finds f JOIN resources r ON r.id = f.resource_id WHERE \
             f.group_id = ? AND f.state = 'waiting' AND {HERE} AND f.sure >= ? GROUP BY f.kind"
        ),
        &[i(g.id), Py::Float(at_least)],
    )?;
    let files = store::count(
        db,
        &format!(
            "SELECT COUNT(DISTINCT f.resource_id) FROM confirm_finds f JOIN resources r ON r.id = f.resource_id WHERE \
             f.group_id = ? AND f.state = 'waiting' AND {HERE} AND f.sure >= ?"
        ),
        &[i(g.id), Py::Float(at_least)],
    )?;
    let kinds: Map<String, Value> = rows
        .iter()
        .map(|r| (at(r, "kind").to_str(), pycompat::to_json(at(r, "n"))))
        .collect();
    let finds: i64 = kinds.values().filter_map(Value::as_i64).sum();
    Ok(json!({"finds": finds, "files": files, "kinds": kinds}))
}

/// What else it may be, for "something else": the other names the same nodes gave in this topic, the commonest first.
fn others(db: &Db, g: &Group) -> Result<Vec<String>> {
    if g.topic == "gender" {
        return Ok(["woman", "man"]
            .iter()
            .filter(|x| **x != g.concept)
            .map(|x| (*x).to_string())
            .collect());
    }
    if matches!(
        g.topic.as_str(),
        "facts" | "questions" | "descriptions" | "dates"
    ) {
        return Ok(Vec::new());
    }
    Ok(db
        .all(
            "SELECT g.concept FROM confirm_groups g JOIN confirm_finds f ON f.group_id = g.id WHERE g.topic = ? AND g.id != ? \
             GROUP BY g.concept ORDER BY COUNT(*) DESC, g.concept LIMIT 8",
            &[t(&g.topic), i(g.id)],
        )?
        .iter()
        .filter_map(|r| r.values.first().map(Py::to_str))
        .collect())
}

/// What the guess rests on, in one short sentence.
fn why(node: &str, conf: Option<f64>) -> String {
    let how = match node {
        "image.detect" | "image.find" => "A model saw it in the picture",
        "image.embed" => "The picture looks like others of it",
        "see.happening" => "The picture looks like others of it",
        "sound.embed" | "sound.classify" => "A model heard it",
        "people.look" => "Guessed from the face",
        "people.sound" => "Guessed from the voice",
        "text.dates" => "Read in the text",
        "facts" => "Read in the text by a small model",
        "image.caption" | "image.describe" => "Written by a model that looked at the picture",
        _ => "Found by a model",
    };
    match conf {
        Some(c) if (0.0..=1.0).contains(&c) => {
            format!("{how}, {}% sure.", (c * 100.0).round() as i64)
        }
        _ => format!("{how}."),
    }
}

fn question(db: &Db, g: &Group, want: &Want) -> Result<Option<Value>> {
    // (with others beside it, the least sure of those shown asks: a yes covers them all)
    let several = if want.members > 1 {
        members(db, g, want)?
    } else {
        Vec::new()
    };
    let one = match several.first() {
        Some(c) if several.len() > 1 => Some(c.clone()),
        _ => clip(db, g, want)?,
    };
    let Some(c) = one else {
        return Ok(None);
    };
    let sure = store::number(at(&c, "sure")).unwrap_or(0.5);
    let kind = at(&c, "kind").to_str();
    let name = name_of(db, &g.who)?;
    let label = at(&c, "label").to_str();
    let guess = match g.topic.as_str() {
        "dates" => concepts::date(&g.concept),
        // (their own words, not the tidied ones they were matched by)
        "facts" | "questions" | "descriptions" => label,
        "sounds" => concepts::plain(&g.concept).to_string(),
        _ => g.concept.clone(),
    };
    let mut q = json!({
        "id": format!("is-{}", g.id),
        "ask": "is",
        "topic": g.topic,
        "question": concepts::question(&g.topic, &g.concept, &kind, name.as_deref()),
        "guess": guess,
        "why": why(&at(&c, "node").to_str(), store::number(at(&c, "conf"))),
        "person": name,
        "others": others(db, g)?,
        "clip": find_json(&c),
        "covers": covers(db, g, sure)?,
    });
    if several.len() > 1 {
        q["members"] = several.iter().map(find_json).collect();
    }
    Ok(Some(q))
}

/// How many wait in these groups, and in how many files.
fn left(db: &Db, groups: &[i64]) -> Result<(i64, i64)> {
    let l = store::list(groups);
    Ok((
        store::count(
            db,
            &format!(
                "SELECT COUNT(*) FROM confirm_finds WHERE state = 'waiting' AND group_id IN ({l})"
            ),
            &[],
        )?,
        store::count(
            db,
            &format!(
                "SELECT COUNT(DISTINCT resource_id) FROM confirm_finds WHERE state = 'waiting' AND group_id IN ({l})"
            ),
            &[],
        )?,
    ))
}

/// The facts and questions said to be wrong are taken out where they're kept, and put back when that's undone.
/// (After the answer's own transaction: that page keeps a log of its own.)
fn facts_follow(st: &Store, groups: &[i64]) -> Result<()> {
    if groups.is_empty() {
        return Ok(());
    }
    let rows = st.with(|db| {
        db.dicts(
            &format!(
                "SELECT f.src, f.state FROM confirm_finds f JOIN confirm_groups g ON g.id = f.group_id \
                 WHERE g.topic IN ('facts', 'questions') AND f.group_id IN ({})",
                store::list(groups)
            ),
            &[],
        )
    })?;
    for r in rows {
        let Some(id) = at(&r, "src")
            .to_str()
            .strip_prefix("fact/")
            .and_then(|n| n.parse::<i64>().ok())
        else {
            continue;
        };
        let wrong = at(&r, "state").str_value() == Some("no");
        // (deleted since, or read again: nothing to follow)
        match fusion_facts::store::set_removed(st, id, wrong, "owner", "api") {
            Ok(_) => {}
            Err(e) if e.kind == "LookupError" => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

fn one(db: &Db, id: i64) -> Result<Group> {
    db.one(
        "SELECT g.id, g.topic, g.concept, g.who, g.no_at, g.later, (SELECT COUNT(*) FROM confirm_finds f WHERE \
         f.group_id = g.id AND f.state = 'waiting') AS n FROM confirm_groups g WHERE g.id = ?",
        &[i(id)],
    )?
    .map(|r| group_of(&r))
    .ok_or_else(|| lookup_error(format!("there's no question is-{id}")))
}

/// A find the person made: what they say this clip is.
fn add(
    db: &mut Db,
    before: &mut Before,
    like: &Dict,
    topic: &'static str,
    value: &str,
    who: &str,
) -> Result<i64> {
    let Some((topic, concept)) = concepts::of(topic, value) else {
        return Err(value_error(format!("“{value}” isn't something to keep")));
    };
    let g = store::group(db, topic, &concept, who)?;
    db.execute(
        "INSERT INTO confirm_finds(group_id, resource_id, src, node, label, kind, sure, t0, t1, page, box, frame, text, \
         state) VALUES (?, ?, ?, 'you', ?, ?, 1.0, ?, ?, ?, ?, ?, ?, 'yes')",
        &[
            i(g),
            at(like, "resource_id").clone(),
            t(&format!("you/{}", store::now())),
            t(value.trim()),
            at(like, "kind").clone(),
            at(like, "t0").clone(),
            at(like, "t1").clone(),
            at(like, "page").clone(),
            at(like, "box").clone(),
            at(like, "frame").clone(),
            at(like, "text").clone(),
        ],
    )?;
    let id = store::count(db, "SELECT last_insert_rowid()", &[])?;
    before.made(id);
    before.say(db, id, Some("yes"))?;
    Ok(id)
}

/// The topic as one of [`concepts::TOPICS`].
pub fn topic_of(t: &str) -> Result<&'static str> {
    concepts::TOPICS
        .iter()
        .copied()
        .find(|x| *x == t)
        .ok_or_else(|| {
            value_error(format!(
                "topic: one of {}, not {t}",
                concepts::TOPICS.join(", ")
            ))
        })
}

impl Kind for Is {
    fn ask(&self) -> &'static str {
        "is"
    }

    fn topics(&self) -> &'static [&'static str] {
        &concepts::TOPICS
    }

    fn questions(&self, st: &Store, want: &Want) -> Result<Asked> {
        st.with(|db| {
            let groups = waiting(db, want)?;
            let mut out = Asked {
                total: groups.len() as i64,
                finds: groups.iter().map(|g| g.waiting).sum(),
                ..Asked::default()
            };
            for g in &groups {
                if out.questions.len() >= want.n {
                    break;
                }
                if let Some(q) = question(db, g, want)? {
                    // (the ones put off stay after everything else, whatever kind that is)
                    out.questions.push((if g.later { 0 } else { g.waiting }, q));
                }
            }
            Ok(out)
        })
    }

    fn answer(&self, st: &Store, id: i64, said: &Said) -> Result<Settled> {
        let value = said
            .value
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty());
        let (out, touched) = store::in_txn(st, |db| {
            let g = one(db, id)?;
            let shown = match said.find {
                Some(f) => db.one(
                    &format!("{FIND} WHERE f.id = ? AND f.group_id = ?"),
                    &[i(f), i(id)],
                )?,
                None => clip(db, &g, &Want::default())?,
            }
            .ok_or_else(|| {
                value_error("that question has changed since it was asked: ask for the next one")
            })?;
            let find = int_of(at(&shown, "id")).unwrap_or(0);
            let sure = store::number(at(&shown, "sure")).unwrap_or(0.5);
            let mut before = Before::default();
            before.group(db, id)?;
            // (for one person: the other guesses about them are settled with it)
            let mut touched = vec![id];
            if g.topic == "gender" && concepts::one_person(&g.who) {
                for r in db.all(
                    "SELECT id FROM confirm_groups WHERE topic = 'gender' AND who = ? AND id != ?",
                    &[t(&g.who), i(id)],
                )? {
                    let o = r.values.first().and_then(int_of).unwrap_or(0);
                    before.group(db, o)?;
                    touched.push(o);
                }
            }
            let (was, files) = left(db, &touched)?;
            let all = whole(&g);
            let limit = |db: &mut Db, col: &str, at: f64, id: i64| -> Result<()> {
                let best = if col == "yes_at" { "MIN" } else { "MAX" };
                db.execute(
                    &format!("UPDATE confirm_groups SET {col} = {best}(COALESCE({col}, ?1), ?1), later = NULL WHERE id = ?2"),
                    &[Py::Float(at), i(id)],
                )?;
                Ok(())
            };
            match said.answer.as_str() {
                "yes" => {
                    for f in &said.leave_out {
                        before.say(db, *f, Some("no"))?;
                    }
                    limit(db, "yes_at", if all { 0.0 } else { sure }, id)?;
                    for o in touched.iter().skip(1) {
                        limit(db, "no_at", 2.0, *o)?;
                    }
                    // (kept with the find too: it outlives the group when an unnamed person gets a name)
                    before.say(db, find, Some("yes"))?;
                }
                "no" => {
                    limit(db, "no_at", if all { 2.0 } else { sure }, id)?;
                    before.say(db, find, Some("no"))?;
                }
                "other" => {
                    let v = value.ok_or_else(|| value_error("value: what it is instead"))?;
                    let topic = topic_of(&g.topic)?;
                    if matches!(topic, "facts" | "questions") {
                        return Err(value_error(
                            "a fact or an answer is changed on its file's page",
                        ));
                    }
                    if concepts::of(topic, v).is_some_and(|(_, c)| c == g.concept) {
                        return Err(value_error(format!("“{v}” is what was asked: answer yes")));
                    }
                    if all {
                        limit(db, "no_at", 2.0, id)?;
                    }
                    before.say(db, find, Some("no"))?;
                    let made = add(db, &mut before, &shown, topic, v, &g.who)?;
                    if topic == "gender" && concepts::one_person(&g.who) {
                        let to = store::count(
                            db,
                            "SELECT group_id FROM confirm_finds WHERE id = ?",
                            &[i(made)],
                        )?;
                        for o in touched.iter().skip(1).copied().filter(|o| *o != to) {
                            limit(db, "no_at", 2.0, o)?;
                        }
                        before.group(db, to)?;
                        limit(db, "yes_at", 0.0, to)?;
                        if !touched.contains(&to) {
                            touched.push(to);
                        }
                    }
                }
                "unsure" => {
                    db.execute(
                        "UPDATE confirm_groups SET later = ? WHERE id = ?",
                        &[Py::Float(store::now()), i(id)],
                    )?;
                }
                a => {
                    return Err(value_error(format!(
                        "answer: yes, no, other or unsure, not {a}"
                    )));
                }
            }
            for g in &touched {
                store::settle(db, *g)?;
            }
            let (now, still) = left(db, &touched)?;
            let name = name_of(db, &g.who)?;
            let kind = at(&shown, "kind").to_str();
            let out = store::log(
                db,
                &Entry {
                    ask: "is",
                    question: &concepts::question(&g.topic, &g.concept, &kind, name.as_deref()),
                    topic: &g.topic,
                    answer: &said.answer,
                    value,
                    guess: json!({"value": g.concept, "confidence": pycompat::to_json(at(&shown, "conf")),
                                  "node": at(&shown, "node").to_str(), "find": find}),
                    settled: (was - now).max(0),
                    files: if now == 0 {
                        files
                    } else {
                        (files - still).max(i64::from(was > now))
                    },
                    before: before.json(),
                    via: &said.via,
                },
            )?;
            Ok((out, touched))
        })?;
        facts_follow(st, &touched)?;
        Ok(out)
    }

    fn undo(&self, st: &Store, before: &Value) -> Result<()> {
        let touched = store::in_txn(st, |db| store::put_back(db, before))?;
        facts_follow(st, &touched)
    }
}

/// An answer about everything of one kind in one file ("there's no dog in this video"), or something the person adds
/// to it. Only that file changes.
pub fn in_file(
    st: &Store,
    resource: i64,
    group: Option<i64>,
    said: &Said,
    topic: Option<&str>,
) -> Result<Settled> {
    let (out, touched) = store::in_txn(st, |db| {
        let mut before = Before::default();
        let (g, guess, settled) = if said.answer == "add" {
            let topic = topic_of(topic.unwrap_or("things"))?;
            if matches!(topic, "facts" | "questions" | "gender" | "feelings") {
                return Err(value_error(format!("{topic} are added on their own pages")));
            }
            let v = said
                .value
                .as_deref()
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .ok_or_else(|| value_error("value: what's in it"))?;
            let mut like = Dict::new();
            fusion_reads::db::set(&mut like, "resource_id", i(resource));
            let kind = db.first("SELECT kind FROM resources WHERE id = ?", &[i(resource)])?;
            let kind = match kind
                .and_then(|r| r.values.first().map(Py::to_str))
                .as_deref()
            {
                Some("image") => "picture",
                Some("audio") => "sound",
                Some("video") => "video",
                Some(_) => "text",
                None => return Err(lookup_error(format!("there's no file x{resource}"))),
            };
            fusion_reads::db::set(&mut like, "kind", t(kind));
            for k in ["t0", "t1", "page", "box", "frame", "text"] {
                let given = said
                    .all
                    .get(k)
                    .and_then(Value::as_f64)
                    .filter(|_| k == "t0" || k == "t1");
                fusion_reads::db::set(&mut like, k, store::f(given));
            }
            let made = add(db, &mut before, &like, topic, v, "")?;
            let g = store::count(
                db,
                "SELECT group_id FROM confirm_finds WHERE id = ?",
                &[i(made)],
            )?;
            (g, Value::Null, 1)
        } else {
            let id = group.ok_or_else(|| value_error("group: which of the finds in it"))?;
            let state = match said.answer.as_str() {
                "yes" => Some("yes"),
                "no" => Some("no"),
                "clear" => None,
                a => {
                    return Err(value_error(format!(
                        "answer: yes, no, clear or add, not {a}"
                    )));
                }
            };
            let ids: Vec<i64> = db
                .all(
                    "SELECT id FROM confirm_finds WHERE group_id = ? AND resource_id = ?",
                    &[i(id), i(resource)],
                )?
                .iter()
                .filter_map(|r| r.values.first().and_then(int_of))
                .collect();
            if ids.is_empty() {
                return Err(lookup_error("that isn't among what was found in this file"));
            }
            for f in &ids {
                before.say(db, *f, state)?;
            }
            let g = one(db, id)?;
            (id, json!({"value": g.concept}), ids.len() as i64)
        };
        let of = one(db, g)?;
        let out = store::log(
            db,
            &Entry {
                ask: "is",
                question: &format!("{} in x{resource}", of.concept),
                topic: &of.topic,
                answer: &said.answer,
                value: said.value.as_deref(),
                guess,
                settled,
                files: 1,
                before: before.json(),
                via: &said.via,
            },
        )?;
        Ok((out, vec![g]))
    })?;
    facts_follow(st, &touched)?;
    Ok(out)
}

/// How often Fusion was right, for each topic: of the guesses a person answered yes or no to.
pub fn right(st: &Store) -> Result<Vec<Value>> {
    let rows = st.with(|db| {
        db.dicts(
            "SELECT topic, SUM(answer = 'yes') AS yes, COUNT(*) AS n FROM confirm_answers WHERE undone IS NULL \
             AND answer IN ('yes', 'no', 'other') AND json_extract(guess, '$.value') IS NOT NULL \
             AND (ask != 'is' OR json_extract(guess, '$.find') IS NOT NULL) GROUP BY topic ORDER BY n DESC",
            &[],
        )
    })?;
    Ok(rows
        .iter()
        .map(|r| {
            json!({"topic": at(r, "topic").to_str(), "right": pycompat::to_json(at(r, "yes")),
                   "answered": pycompat::to_json(at(r, "n"))})
        })
        .collect())
}

/// The groups by number, for what's shown of one file.
pub(crate) fn groups_in(db: &Db, resource: i64) -> Result<HashMap<i64, Vec<Dict>>> {
    let rows = db.dicts(
        &format!("{FIND} WHERE f.resource_id = ? ORDER BY f.group_id, f.sure DESC, f.t0, f.id"),
        &[i(resource)],
    )?;
    let mut out: HashMap<i64, Vec<Dict>> = HashMap::new();
    for r in rows {
        out.entry(int_of(at(&r, "group_id")).unwrap_or(0))
            .or_default()
            .push(r);
    }
    Ok(out)
}

pub(crate) fn group_by_id(db: &Db, id: i64) -> Result<Group> {
    one(db, id)
}
