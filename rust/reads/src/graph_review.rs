//! The name review (ADR-096): the graph's names cleaned up, cheapest first.
//!
//! 1. Words: a name that is an everyday word (English, Roman Urdu, Punjabi, Hindi: "Hoon", "Kaha", "Ghar"), or
//!    one written only in lower case ("zara", "dete" that DBpedia Spotlight took for places), is hidden. Free.
//! 2. AI, in batches: names not yet reviewed, most mentioned first, 40 to a call with two of the lines each came
//!    from: is it a name, its type, its usual spelling, and whether it is someone or something already known
//!    (then it's merged into that one: people are the hub). Each name is asked about once (kg_reviews), so
//!    rebuilding a recording asks nothing; the model is the one in Settings › AI (local first), each call goes
//!    through the AI spend ledger and its budgets.
//! 3. Duplicates: the pairs graph_dupes finds without a model (tiers A and B) are judged by AI in batches and the
//!    same ones merged (undoable on the Duplicates page, like yours).
//!
//! Every verdict is undoable (`undo`), and yours win: a name you kept, typed or merged is never reviewed. The
//! builds read the verdicts (`verdicts`), so a name said not to be one doesn't come back.

use std::collections::HashMap;

use fusion_catalogue::Store;
use fusion_config::{Result, Settings};
use pycompat::{Dict, Py};

use crate::db::{self, at, i};
use crate::dbpedia::key;
use crate::graph::{self as G, pstr};
use crate::py::{dict, int, s, str_or_empty};

/// Names to a call.
pub const BATCH: usize = 40;
/// Pairs to a call.
pub const PAIR_BATCH: usize = 25;
/// The types a review may give (the graph's, and projects).
pub const TYPES: [&str; 9] = [
    "Person",
    "Organization",
    "Location",
    "Event",
    "Project",
    "Product",
    "Date",
    "Concept",
    "Other",
];

/// What the review decided about a name (by its key).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verdict {
    pub keep: bool,
    pub typ: Option<String>,
}

/// One call to the model: (system, user) -> its answer's text.
pub type Ask<'a> = &'a mut dyn FnMut(&str, &str) -> Result<String>;

/// `kg_reviews`, made when first needed (safe to run again: CREATE ... IF NOT EXISTS).
pub fn ensure(st: &Store) -> Result<()> {
    db::exec(
        st,
        "CREATE TABLE IF NOT EXISTS kg_reviews (key TEXT PRIMARY KEY, name TEXT, keep INTEGER NOT NULL, type TEXT, \
         same_as INTEGER, by TEXT, why TEXT, entity_id INTEGER, created REAL)",
        &[],
    )?;
    Ok(())
}

/// The verdicts by key (for the builds).
pub fn verdicts(st: &Store) -> Result<HashMap<String, Verdict>> {
    ensure(st)?;
    Ok(db::all(st, "SELECT key, keep, type FROM kg_reviews", &[])?
        .iter()
        .map(|r| {
            (
                str_or_empty(at(r, "key")),
                Verdict {
                    keep: at(r, "keep").truthy(),
                    typ: Some(pstr(at(r, "type"))).filter(|t| !t.is_empty() && t != "None"),
                },
            )
        })
        .collect())
}

#[expect(clippy::too_many_arguments, reason = "one row's columns")]
fn record(
    st: &Store,
    k: &str,
    name: &str,
    keep: bool,
    typ: Option<&str>,
    same_as: Option<i64>,
    by: &str,
    why: &str,
    eid: Option<i64>,
) -> Result<()> {
    db::exec(
        st,
        "INSERT OR REPLACE INTO kg_reviews(key, name, keep, type, same_as, by, why, entity_id, created) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
        &[
            s(k),
            s(name),
            int(i64::from(keep)),
            typ.map_or(Py::None, s),
            same_as.map_or(Py::None, int),
            s(by),
            s(why),
            eid.map_or(Py::None, int),
            Py::Float(G::now()),
        ],
    )?;
    Ok(())
}

/// Whether a name is only everyday words: each of its words a stop word for the graph.
pub fn everyday(name: &str, stop: &crate::words::Words) -> bool {
    let k = key(name);
    !k.is_empty() && (stop.contains(&k) || k.split(' ').all(|w| stop.contains(w)))
}

/// Whether a name has no capital letter at all ("zara", "dete").
pub fn lower_only(name: &str) -> bool {
    name.chars().any(char::is_alphabetic) && !name.chars().any(char::is_uppercase)
}

/// The names nobody vouched for: not yours (kept), no voice, not a date or from the recording's metadata, not
/// hidden, not reviewed.
const OPEN: &str = "e.hidden = 0 AND COALESCE(e.kept, 0) = 0 AND e.voice_id IS NULL AND e.type != 'Date' AND \
     COALESCE(e.origin, '') NOT IN ('metadata', 'user', 'review') AND e.key NOT IN (SELECT key FROM kg_reviews)";

/// Step 1, free: names that are everyday words or written only in lower case hidden. Returns how many.
pub fn sweep(st: &Store) -> Result<i64> {
    ensure(st)?;
    let stop = crate::stopwords::words("graph");
    let rows = db::all(
        st,
        &format!("SELECT e.id, e.name, e.key FROM kg_entities e WHERE {OPEN}"),
        &[],
    )?;
    let mut n = 0;
    for r in rows {
        let name = str_or_empty(at(&r, "name"));
        let why = if everyday(&name, &stop) {
            "an everyday word"
        } else if lower_only(&name) {
            "written in lower case: a word, not a name"
        } else {
            continue;
        };
        let eid = i(at(&r, "id")).unwrap_or(0);
        db::exec(
            st,
            "UPDATE kg_entities SET hidden = 1, updated = ? WHERE id = ?",
            &[Py::Float(G::now()), int(eid)],
        )?;
        record(
            st,
            &str_or_empty(at(&r, "key")),
            &name,
            false,
            None,
            None,
            "words",
            why,
            Some(eid),
        )?;
        n += 1;
    }
    db::commit(st)?;
    Ok(n)
}

/// How many names are waiting for the AI review.
pub fn pending(st: &Store) -> Result<i64> {
    ensure(st)?;
    Ok(i(&db::scalar(
        st,
        &format!("SELECT COUNT(*) FROM kg_entities e WHERE {OPEN}"),
        &[],
    )?)
    .unwrap_or(0))
}

const REVIEW: &str = "You check names that a program picked out of transcripts and notes for one person's \
knowledge graph. The transcripts are often Roman Urdu, Punjabi or Hindi mixed with English, written in Latin \
letters by speech-to-text, so everyday words (hoon, dekhi, kaha, ghar, bahar, zara, jao, dete) get taken for \
names of people or places.

For each numbered name, from the lines it came from, decide whether it is a real name of one specific thing: a \
person, a place, an organisation, a project, an event or occasion, a product, or a date.

Reply with one JSON object and nothing else:
{\"names\": [{\"n\": 1, \"entity\": true, \"type\": \"Person|Organization|Location|Event|Project|Product|Date|Concept\", \
\"name\": \"its usual spelling\", \"same_as\": null}]}

Rules:
- \"entity\": false for everyday words in any language (verbs, pronouns, fillers, greetings, numbers) and for \
generic nouns (home, outside, office, family, time, money).
- A first name alone is a Person when the lines use it as someone's name.
- \"name\": only fix capitals and obvious spelling (\"karachi\" -> \"Karachi\"); never translate.
- \"same_as\": one of the known names, copied exactly, only when sure it is the same person or thing (a nickname, \
a short form, another spelling); else null.
- Every numbered name gets one item.";

const PAIRS: &str = "You check pairs of names from one person's knowledge graph (from transcripts, often Roman \
Urdu, Punjabi or Hindi mixed with English) that may be one person or thing under two names.

Reply with one JSON object and nothing else: {\"pairs\": [{\"n\": 1, \"same\": true}]}

Say \"same\": true only when the names and lines show they are the same person or thing (another spelling, a \
nickname, a short form); different people who share a first name are not the same. Every numbered pair gets one \
item.";

pub fn quotes(st: &Store, eid: i64) -> Result<Vec<String>> {
    Ok(db::all(
        st,
        "SELECT quote FROM kg_evidence WHERE entity_id = ? AND quote IS NOT NULL ORDER BY (idx < 0), id LIMIT 2",
        &[int(eid)],
    )?
    .iter()
    .map(|r| {
        let q = str_or_empty(at(r, "quote")).replace(['\n', '"'], " ");
        q.chars().take(160).collect()
    })
    .collect())
}

/// Known names the model may say a name is (people with voices first, then reviewed or kept names).
fn known(st: &Store) -> Result<Vec<(i64, String, String)>> {
    Ok(db::all(
        st,
        "SELECT e.id, e.name, e.type FROM kg_entities e WHERE e.hidden = 0 AND e.type != 'Date' AND \
         (e.voice_id IS NOT NULL OR e.kept = 1 OR e.key IN (SELECT key FROM kg_reviews WHERE keep = 1)) \
         ORDER BY (e.voice_id IS NULL), (SELECT COUNT(*) FROM kg_evidence v WHERE v.entity_id = e.id) DESC LIMIT 80",
        &[],
    )?
    .iter()
    .map(|r| {
        (
            i(at(r, "id")).unwrap_or(0),
            str_or_empty(at(r, "name")),
            pstr(at(r, "type")),
        )
    })
    .collect())
}

fn parse(text: &str, field: &str) -> Result<Vec<Dict>> {
    Ok(crate::graph_ai::salvage(text, &[field])?
        .shift_remove(field)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|x| match x {
            Py::Dict(d) => Some(d),
            _ => None,
        })
        .collect())
}

fn field<'a>(d: &'a Dict, k: &str) -> &'a Py {
    d.get_str(k).unwrap_or(&Py::None)
}

/// What a review round did.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Tally {
    pub words: i64,
    pub asked: i64,
    pub dropped: i64,
    pub retyped: i64,
    pub renamed: i64,
    pub merged: i64,
    pub kept: i64,
    pub pairs: i64,
    pub same: i64,
}

impl Tally {
    pub fn to_py(&self) -> Py {
        dict([
            ("words", int(self.words)),
            ("asked", int(self.asked)),
            ("dropped", int(self.dropped)),
            ("retyped", int(self.retyped)),
            ("renamed", int(self.renamed)),
            ("merged", int(self.merged)),
            ("kept", int(self.kept)),
            ("pairs", int(self.pairs)),
            ("same", int(self.same)),
        ])
    }
}

/// Step 2, one batch: up to `BATCH` names asked about in one call and the answers applied. Returns how many
/// names were asked about (0: none left).
pub fn review_batch(st: &Store, ask: Ask<'_>, by: &str, tally: &mut Tally) -> Result<usize> {
    ensure(st)?;
    let rows = db::all(
        st,
        &format!(
            "SELECT e.id, e.name, e.key, e.type, (SELECT COUNT(*) FROM kg_evidence v WHERE v.entity_id = e.id) AS n \
             FROM kg_entities e WHERE {OPEN} ORDER BY n DESC, e.id LIMIT ?"
        ),
        &[int(BATCH as i64)],
    )?;
    if rows.is_empty() {
        return Ok(0);
    }
    let known = known(st)?;
    let mut lines = Vec::new();
    for (k, r) in rows.iter().enumerate() {
        let q = quotes(st, i(at(r, "id")).unwrap_or(0))?;
        lines.push(format!(
            "{}. {} ({}, {} mention{}){}",
            k + 1,
            str_or_empty(at(r, "name")),
            pstr(at(r, "type")),
            i(at(r, "n")).unwrap_or(0),
            if i(at(r, "n")) == Some(1) { "" } else { "s" },
            if q.is_empty() {
                String::new()
            } else {
                format!(": \"{}\"", q.join("\" | \""))
            }
        ));
    }
    let user = format!(
        "Known names: {}\n\nNames to check:\n{}",
        if known.is_empty() {
            "none yet".to_string()
        } else {
            known
                .iter()
                .map(|(_, n, t)| format!("{n} ({t})"))
                .collect::<Vec<_>>()
                .join("; ")
        },
        lines.join("\n")
    );
    let answer = ask(REVIEW, &user)?;
    let items = parse(&answer, "names")?;
    tally.asked += rows.len() as i64;
    for item in items {
        let Some(n) = i(field(&item, "n")).filter(|n| *n >= 1 && (*n as usize) <= rows.len())
        else {
            continue;
        };
        let r = &rows[n as usize - 1];
        apply(st, r, &item, &known, by, tally)?;
    }
    db::commit(st)?;
    Ok(rows.len())
}

fn apply(
    st: &Store,
    r: &Dict,
    item: &Dict,
    known: &[(i64, String, String)],
    by: &str,
    tally: &mut Tally,
) -> Result<()> {
    let eid = i(at(r, "id")).unwrap_or(0);
    let name = str_or_empty(at(r, "name"));
    let k = str_or_empty(at(r, "key"));
    // still open? (an earlier item of this answer may have merged it away)
    if db::one(
        st,
        "SELECT 1 FROM kg_entities WHERE id = ? AND hidden = 0 AND COALESCE(kept, 0) = 0",
        &[int(eid)],
    )?
    .is_none()
    {
        return Ok(());
    }
    if matches!(field(item, "entity"), Py::Bool(false)) {
        db::exec(
            st,
            "UPDATE kg_entities SET hidden = 1, updated = ? WHERE id = ?",
            &[Py::Float(G::now()), int(eid)],
        )?;
        record(
            st,
            &k,
            &name,
            false,
            None,
            None,
            by,
            "not a name",
            Some(eid),
        )?;
        tally.dropped += 1;
        return Ok(());
    }
    let typ = Some(pstr(field(item, "type")))
        .filter(|t| TYPES.contains(&t.as_str()))
        .unwrap_or_else(|| pstr(at(r, "type")));
    if typ != pstr(at(r, "type")) {
        db::exec(
            st,
            "UPDATE kg_entities SET type = ?, updated = ? WHERE id = ?",
            &[s(typ.clone()), Py::Float(G::now()), int(eid)],
        )?;
        tally.retyped += 1;
    }
    // the same as someone or something known: merged into it (people are the hub)
    let same_as = match field(item, "same_as") {
        Py::Str(x) if !x.trim().is_empty() => {
            let want = key(x);
            known
                .iter()
                .find(|(id, n, _)| key(n) == want && *id != eid)
                .map(|(id, _, _)| *id)
        }
        _ => None,
    };
    if let Some(into) = same_as {
        record(
            st,
            &k,
            &name,
            true,
            Some(&typ),
            Some(into),
            by,
            "the same as a known name",
            Some(into),
        )?;
        crate::graph_edit::merge(st, into, &[eid], "AI review: the same name")?;
        tally.merged += 1;
        return Ok(());
    }
    // its usual spelling: one already in the graph is merged into, else it's renamed (the old name kept as an alias)
    let spelled = match field(item, "name") {
        Py::Str(x) => crate::graph_edit::squash(x),
        _ => String::new(),
    };
    if !spelled.is_empty() && spelled != name {
        let sk = key(&spelled);
        let other = db::one(
            st,
            "SELECT e.id FROM kg_entities e WHERE e.id != ? AND e.hidden = 0 AND e.type = ? AND (e.key = ? OR e.id IN \
             (SELECT entity_id FROM kg_aliases WHERE key = ?)) ORDER BY (e.voice_id IS NULL), e.id LIMIT 1",
            &[int(eid), s(typ.clone()), s(sk.clone()), s(sk.clone())],
        )?
        .and_then(|o| i(at(&o, "id")));
        if let Some(into) = other {
            record(
                st,
                &k,
                &name,
                true,
                Some(&typ),
                Some(into),
                by,
                "another spelling",
                Some(into),
            )?;
            crate::graph_edit::merge(st, into, &[eid], "AI review: another spelling")?;
            tally.merged += 1;
            return Ok(());
        }
        if sk != k {
            db::exec(
                st,
                "INSERT OR IGNORE INTO kg_aliases(entity_id, alias, key, origin) VALUES (?, ?, ?, 'old name')",
                &[int(eid), s(name.clone()), s(k.clone())],
            )?;
        }
        db::exec(
            st,
            "UPDATE kg_entities SET name = ?, key = ?, updated = ? WHERE id = ?",
            &[
                s(spelled.clone()),
                s(sk.clone()),
                Py::Float(G::now()),
                int(eid),
            ],
        )?;
        record(
            st,
            &sk,
            &spelled,
            true,
            Some(&typ),
            None,
            by,
            "a name",
            Some(eid),
        )?;
        tally.renamed += 1;
    }
    record(
        st,
        &k,
        &name,
        true,
        Some(&typ),
        None,
        by,
        "a name",
        Some(eid),
    )?;
    tally.kept += 1;
    Ok(())
}

/// Step 3, one batch: open duplicate pairs (tiers A and B) judged, the same ones merged. Returns how many pairs
/// were asked about.
pub fn pairs_batch(st: &Store, ask: Ask<'_>, tally: &mut Tally) -> Result<usize> {
    let rows = db::all(
        st,
        "SELECT p.a, p.b, ea.name AS a_name, ea.type AS a_type, ea.voice_id AS a_voice, eb.name AS b_name, \
         eb.type AS b_type, eb.voice_id AS b_voice, \
         (SELECT COUNT(*) FROM kg_evidence v WHERE v.entity_id = p.a) AS a_n, \
         (SELECT COUNT(*) FROM kg_evidence v WHERE v.entity_id = p.b) AS b_n FROM kg_pairs p \
         JOIN kg_entities ea ON ea.id = p.a JOIN kg_entities eb ON eb.id = p.b WHERE p.state = 'open' AND \
         p.tier IN ('A', 'B') AND ea.hidden = 0 AND eb.hidden = 0 AND NOT (ea.voice_id IS NOT NULL AND \
         eb.voice_id IS NOT NULL) ORDER BY p.tier, p.sim DESC LIMIT ?",
        &[int(PAIR_BATCH as i64)],
    )
    .or_else(|e| {
        // no pairs found yet on this catalogue (kg_pairs' newer columns come with the first look)
        if e.message.contains("no such column") {
            Ok(Vec::new())
        } else {
            Err(e)
        }
    })?;
    if rows.is_empty() {
        return Ok(0);
    }
    let mut lines = Vec::new();
    for (k, r) in rows.iter().enumerate() {
        let side = |x: &str| -> Result<String> {
            let id = i(at(r, x)).unwrap_or(0);
            let q = quotes(st, id)?;
            Ok(format!(
                "{} ({}, {} mentions{})",
                str_or_empty(at(r, &format!("{x}_name"))),
                pstr(at(r, &format!("{x}_type"))),
                i(at(r, &format!("{x}_n"))).unwrap_or(0),
                q.first().map_or(String::new(), |q| format!(": \"{q}\""))
            ))
        };
        lines.push(format!("{}. {}  /  {}", k + 1, side("a")?, side("b")?));
    }
    let answer = ask(PAIRS, &format!("Pairs:\n{}", lines.join("\n")))?;
    tally.pairs += rows.len() as i64;
    for item in parse(&answer, "pairs")? {
        let Some(n) = i(field(&item, "n")).filter(|n| *n >= 1 && (*n as usize) <= rows.len())
        else {
            continue;
        };
        let r = &rows[n as usize - 1];
        let (a, b) = (i(at(r, "a")).unwrap_or(0), i(at(r, "b")).unwrap_or(0));
        let alive = db::one(
            st,
            "SELECT COUNT(*) AS n FROM kg_entities WHERE id IN (?, ?)",
            &[int(a), int(b)],
        )?
        .and_then(|x| i(at(&x, "n")))
            == Some(2);
        if !alive {
            continue;
        }
        if matches!(field(&item, "same"), Py::Bool(true)) {
            // the one with a voice, else the one said more, stays
            let keep = if at(r, "b_voice").truthy()
                || (!at(r, "a_voice").truthy()
                    && i(at(r, "b_n")).unwrap_or(0) > i(at(r, "a_n")).unwrap_or(0))
            {
                b
            } else {
                a
            };
            crate::graph_dupes::decide_as(st, a, b, "same", Some(keep), "AI review: the same")?;
            tally.same += 1;
        } else if matches!(field(&item, "same"), Py::Bool(false)) {
            crate::graph_dupes::decide_as(st, a, b, "different", None, "")?;
        }
    }
    db::commit(st)?;
    Ok(rows.len())
}

/// The review's own settings, kept with the graph (kg_meta): `auto` (cleaned up as the graph is built; on) and
/// `ai` (the AI steps; on: they run only when Settings › AI has a model).
pub fn options(st: &Store) -> Result<(bool, bool)> {
    let get = |k: &str| -> Result<bool> {
        Ok(
            db::one(st, "SELECT value FROM kg_meta WHERE key = ?", &[s(k)])?
                .is_none_or(|r| str_or_empty(at(&r, "value")) != "0"),
        )
    };
    Ok((get("review_auto")?, get("review_ai")?))
}

pub fn set_options(st: &Store, auto: Option<bool>, ai: Option<bool>) -> Result<()> {
    for (k, v) in [("review_auto", auto), ("review_ai", ai)] {
        if let Some(v) = v {
            db::exec(
                st,
                "INSERT OR REPLACE INTO kg_meta(key, value) VALUES (?, ?)",
                &[s(k), s(if v { "1" } else { "0" })],
            )?;
        }
    }
    db::commit(st)
}

/// Where the review is: names waiting, what it decided (recent first), its settings.
pub fn status(st: &Store, limit: i64) -> Result<Py> {
    ensure(st)?;
    let (auto, ai) = options(st)?;
    let count = |sql: &str| -> Result<i64> { Ok(i(&db::scalar(st, sql, &[])?).unwrap_or(0)) };
    let recent = db::all(
        st,
        "SELECT r.key, r.name, r.keep, r.type, r.same_as, r.by, r.why, r.entity_id, r.created, e.name AS into_name \
         FROM kg_reviews r LEFT JOIN kg_entities e ON e.id = r.same_as WHERE r.by != 'you' \
         ORDER BY r.created DESC LIMIT ?",
        &[int(limit)],
    )?;
    Ok(dict([
        ("pending", int(pending(st)?)),
        (
            "dropped",
            int(count("SELECT COUNT(*) FROM kg_reviews WHERE keep = 0")?),
        ),
        (
            "kept",
            int(count(
                "SELECT COUNT(*) FROM kg_reviews WHERE keep = 1 AND same_as IS NULL",
            )?),
        ),
        (
            "merged",
            int(count(
                "SELECT COUNT(*) FROM kg_reviews WHERE same_as IS NOT NULL",
            )?),
        ),
        ("auto", Py::Bool(auto)),
        ("ai", Py::Bool(ai)),
        (
            "recent",
            Py::List(recent.into_iter().map(Py::Dict).collect()),
        ),
    ]))
}

/// A verdict taken back: a hidden name shown again, and yours from now on (never reviewed again); a merge is
/// undone on the Duplicates page or with the graph's merges.
pub fn undo(st: &Store, k: &str) -> Result<Py> {
    ensure(st)?;
    let Some(r) = db::one(st, "SELECT * FROM kg_reviews WHERE key = ?", &[s(k)])? else {
        return Err(db::lookup_error("no such review"));
    };
    let eid = i(at(&r, "entity_id"));
    if !at(&r, "keep").truthy()
        && let Some(e) = eid
    {
        db::exec(
            st,
            "UPDATE kg_entities SET hidden = 0, kept = 1, updated = ? WHERE id = ?",
            &[Py::Float(G::now()), int(e)],
        )?;
    }
    record(
        st,
        k,
        &str_or_empty(at(&r, "name")),
        true,
        None,
        None,
        "you",
        "you took the review back",
        eid,
    )?;
    db::commit(st)?;
    Ok(dict([
        ("key", s(k)),
        ("shown", Py::Bool(!at(&r, "keep").truthy())),
    ]))
}

/// Your fix of a name from a page: not a name (hidden, never found again), or its type. Yours win over reviews.
pub fn fix(st: &Store, eid: i64, not_a_name: bool, typ: Option<&str>) -> Result<Py> {
    ensure(st)?;
    let Some(e) = db::one(
        st,
        "SELECT id, name, key, type FROM kg_entities WHERE id = ?",
        &[int(eid)],
    )?
    else {
        return Err(db::lookup_error("no such entity"));
    };
    let (name, k) = (str_or_empty(at(&e, "name")), str_or_empty(at(&e, "key")));
    if not_a_name {
        db::exec(
            st,
            "UPDATE kg_entities SET hidden = 1, kept = 1, updated = ? WHERE id = ?",
            &[Py::Float(G::now()), int(eid)],
        )?;
        record(
            st,
            &k,
            &name,
            false,
            None,
            None,
            "you",
            "you said it isn't a name",
            Some(eid),
        )?;
    } else if let Some(t) = typ {
        if !TYPES.contains(&t) {
            return Err(db::value_error(format!(
                "a type is one of {}",
                TYPES.join(", ")
            )));
        }
        db::exec(
            st,
            "UPDATE kg_entities SET type = ?, kept = 1, updated = ? WHERE id = ?",
            &[s(t), Py::Float(G::now()), int(eid)],
        )?;
        record(
            st,
            &k,
            &name,
            true,
            Some(t),
            None,
            "you",
            "you set its type",
            Some(eid),
        )?;
    }
    db::commit(st)?;
    Ok(dict([
        ("id", int(eid)),
        ("key", s(k)),
        ("hidden", Py::Bool(not_a_name)),
    ]))
}

/// The model in Settings › AI as an `Ask`, each call in the AI spend ledger (endpoint `main`, source
/// "graph review").
pub fn client_ask(
    client: &mut crate::llm::Client,
) -> impl FnMut(&str, &str) -> Result<String> + '_ {
    client_ask_for(client, "graph review")
}

/// [`client_ask`] with its own source in the AI spend ledger ("homes", "kinds").
pub fn client_ask_for<'a>(
    client: &'a mut crate::llm::Client,
    source: &'static str,
) -> impl FnMut(&str, &str) -> Result<String> + 'a {
    move |system: &str, user: &str| {
        let msgs = vec![
            dict([("role", s("system")), ("content", s(system))]),
            dict([("role", s("user")), ("content", s(user))]),
        ];
        client
            .chat(&msgs, None, None, Some(4000), Some(0.0), source)
            .map(|r| crate::llm::strip_think(&r.content))
            .map_err(|e| e.py())
    }
}

/// A whole round: words first (free), then up to `batches` AI batches of names and one of pairs (when `ask` is
/// given). Progress after each batch.
pub fn round(
    st: &Store,
    mut ask: Option<Ask<'_>>,
    by: &str,
    batches: usize,
    progress: Option<&dyn Fn(Py)>,
) -> Result<Tally> {
    let mut tally = Tally {
        words: sweep(st)?,
        ..Tally::default()
    };
    if let Some(ask) = ask.as_mut() {
        for _ in 0..batches {
            if review_batch(st, &mut **ask, by, &mut tally)? == 0 {
                break;
            }
            if let Some(p) = progress {
                p(tally.to_py());
            }
        }
        pairs_batch(st, &mut **ask, &mut tally)?;
    }
    Ok(tally)
}

/// The model's name for the record ("ai" when it has none).
pub fn model_of(cfg: &Settings) -> String {
    let m = pstr(cfg.get("ai_model"));
    if m.is_empty() || m == "None" {
        "ai".into()
    } else {
        m
    }
}

/// Whether a model's word is good enough to hide names and merge people. Fusion's own small model isn't: tried on a
/// new install (Dec 2026), it called "Sam", "Omar" and "Manchester" no names, and everyone it hid was gone from the
/// graph.
pub fn trusted(client: &crate::llm::Client) -> bool {
    client.provider != crate::llm::BUILTIN
}

/// What Fusion's own small model hid before it stopped being asked: shown again, once, and open for a better model.
/// How many names came back.
pub fn take_back_own(st: &Store, by: &str) -> Result<i64> {
    if db::one(
        st,
        "SELECT 1 FROM kg_meta WHERE key = 'review_own_undone'",
        &[],
    )?
    .is_some()
    {
        return Ok(0);
    }
    let args = [s(by), s(crate::llm::BUILTIN_MODEL)];
    let hid =
        "SELECT entity_id FROM kg_reviews WHERE keep = 0 AND by IN (?, ?) AND why = 'not a name'";
    let n = i(&db::scalar(
        st,
        &format!("SELECT COUNT(*) FROM kg_entities WHERE hidden = 1 AND id IN ({hid})"),
        &args,
    )?)
    .unwrap_or(0);
    db::exec(
        st,
        &format!("UPDATE kg_entities SET hidden = 0 WHERE hidden = 1 AND id IN ({hid})"),
        &args,
    )?;
    db::exec(
        st,
        "DELETE FROM kg_reviews WHERE keep = 0 AND by IN (?, ?) AND why = 'not a name'",
        &args,
    )?;
    db::exec(
        st,
        "INSERT OR REPLACE INTO kg_meta(key, value) VALUES ('review_own_undone', '1')",
        &[],
    )?;
    db::commit(st)?;
    Ok(n)
}

/// Duplicate pairs looked for again (no model) when the last look is a day old or there's none.
pub fn refresh_pairs(st: &Store, owner_names: &[String]) -> Result<bool> {
    let at_ = db::one(st, "SELECT value FROM kg_meta WHERE key = 'pairs_at'", &[])?
        .and_then(|r| crate::py::number(at(&r, "value")));
    if at_.is_some_and(|t| G::now() - t < 86_400.0) {
        return Ok(false);
    }
    crate::graph_dupes::compute(st, owner_names)?;
    Ok(true)
}

/// The cleanup the server runs as the graph is kept built (unless `auto` is off): words every time (free); with
/// `with_ai` (the server spaces these out) and the review's `ai` on and a model in Settings › AI, one batch of
/// names and one of duplicate pairs (looked for again once a day); never with Fusion's own small model ([`trusted`]).
pub fn scheduled(
    st: &Store,
    cfg: &Settings,
    owner_names: &[String],
    with_ai: bool,
) -> Result<Tally> {
    ensure(st)?;
    let (auto, ai) = options(st)?;
    if !auto {
        return Ok(Tally::default());
    }
    let mut tally = Tally {
        words: sweep(st)?,
        ..Tally::default()
    };
    if !(with_ai && ai) {
        return Ok(tally);
    }
    // bulk work: the cheap model when it is on for names (ADR-123), else Settings › AI's
    let mut client = match crate::cheap::client_for(cfg, "names") {
        Ok(c) if c.problem().is_empty() => c,
        _ => return Ok(tally),
    };
    let by = crate::cheap::by(&client, cfg);
    refresh_pairs(st, owner_names)?;
    if trusted(&client) {
        let mut ask = client_ask(&mut client);
        if pending(st)? > 0 {
            review_batch(st, &mut ask, &by, &mut tally)?;
        }
        pairs_batch(st, &mut ask, &mut tally)?;
    } else {
        take_back_own(st, &by)?;
    }
    // the daily guesses of homes and kinds are labels
    let mut labels = match crate::cheap::client_for(cfg, "labels") {
        Ok(c) if c.problem().is_empty() => c,
        _ => client,
    };
    let by = crate::cheap::by(&labels, cfg);
    organise(st, &mut labels, &by)?;
    Ok(tally)
}

/// Work the AI model does once a day on what isn't organised yet (homes, kinds): each registered organiser runs a
/// few batches and answers how many things it asked about. Only guesses: nothing is filed or classed.
pub type Organiser = fn(&Store, Ask<'_>, &str, usize) -> Result<usize>;

static ORGANISERS: std::sync::RwLock<Vec<(&'static str, Organiser)>> =
    std::sync::RwLock::new(Vec::new());

/// An organiser for the daily pass, by its source name in the AI spend ledger ("homes", "kinds").
pub fn add_organiser(source: &'static str, f: Organiser) {
    let mut v = ORGANISERS.write().unwrap_or_else(|e| e.into_inner());
    if !v.iter().any(|(s, _)| *s == source) {
        v.push((source, f));
    }
}

/// Batches per organiser per day.
const ORGANISE_BATCHES: usize = 5;

/// The daily pass, when the last one was a day ago or never: each organiser's batches. How many were asked.
pub fn organise(st: &Store, client: &mut crate::llm::Client, by: &str) -> Result<usize> {
    if !organise_due(st)? {
        return Ok(0);
    }
    let all: Vec<(&'static str, Organiser)> =
        ORGANISERS.read().unwrap_or_else(|e| e.into_inner()).clone();
    let mut asked = 0;
    for (source, f) in all {
        let mut ask = client_ask_for(client, source);
        asked += f(st, &mut ask, by, ORGANISE_BATCHES)?;
    }
    Ok(asked)
}

/// Whether the daily pass is due (a day since the last, or never); when it is, it's marked as run now.
pub fn organise_due(st: &Store) -> Result<bool> {
    let last = db::one(
        st,
        "SELECT CAST(value AS REAL) AS value FROM kg_meta WHERE key = 'organise_at'",
        &[],
    )?
    .and_then(|r| crate::py::number(at(&r, "value")));
    if last.is_some_and(|t| G::now() - t < 86_400.0) {
        return Ok(false);
    }
    db::exec(
        st,
        "INSERT OR REPLACE INTO kg_meta(key, value) VALUES ('organise_at', ?)",
        &[Py::Float(G::now())],
    )?;
    db::commit(st)?;
    Ok(true)
}

#[cfg(test)]
mod tests;
