//! "Is Tomas a person?": the names in the knowledge graph nobody confirmed yet, asked about with a line that says them,
//! the ones said in most places first.
//!
//! Nothing in the graph is hidden for waiting: a name is marked as yours when you say yes (the graph's own `kept`), and
//! leaves it (its name not picked out again) when you say it isn't one. Undo brings back all it had.

use fusion_catalogue::Store;
use fusion_catalogue::store::Db;
use fusion_config::Result;
use fusion_reads::db::{at, i as int_of};
use fusion_reads::graph_edit as edit;
use pycompat::{Dict, Py};
use serde_json::{Value, json};

use crate::kinds::{Asked, Kind, Said, Settled, Want};
use crate::store::{self, Entry, i, lookup_error, t, value_error};

pub struct Name;

/// The types a name can be given, and how each is asked about.
pub const TYPES: [(&str, &str); 7] = [
    ("Person", "a person"),
    ("Location", "a place"),
    ("Organization", "an organization"),
    ("Event", "an event"),
    ("Project", "a project"),
    ("Product", "a product"),
    ("Concept", "a topic"),
];

/// A name nobody confirmed: not kept by the person, not a voice they named, not a date.
const WAITS: &str = "e.kept = 0 AND COALESCE(e.hidden, 0) = 0 AND e.voice_id IS NULL AND e.type != 'Date' AND \
    COALESCE(e.origin, '') NOT IN ('yours', 'metadata')";

/// The key the marks of a question put off are kept under (`confirm_groups`).
pub(crate) fn put_off(db: &mut Db, topic: &str, concept: &str, on: bool) -> Result<()> {
    if on {
        let g = store::group(db, topic, concept, "")?;
        db.execute(
            "UPDATE confirm_groups SET later = ? WHERE id = ?",
            &[Py::Float(store::now()), i(g)],
        )?;
    } else {
        db.execute(
            "UPDATE confirm_groups SET later = NULL WHERE topic = ? AND concept = ? AND who = ''",
            &[t(topic), t(concept)],
        )?;
    }
    Ok(())
}

/// Whether anything of the two kinds of evidence may be shown: `sound` is a line of a recording, `text` a page.
pub(crate) fn may_show(want: &Want) -> (bool, bool) {
    let any = want.clips.is_empty();
    let has = |c: &str| any || want.clips.iter().any(|x| x == c);
    (has("sound"), has("text"))
}

/// A line of a recording as a clip: what was said, played from there.
pub(crate) fn line(r: &Dict) -> Value {
    let get = |k: &str| pycompat::to_json(at(r, k));
    let title = at(r, "title")
        .str_value()
        .filter(|x| !x.is_empty())
        .map(str::to_string);
    json!({"find": get("id"), "ref": format!("m{}", int_of(at(r, "media_id")).unwrap_or(0)), "kind": "sound",
           "file": if at(r, "has_video").truthy() { "video" } else { "audio" },
           "name": title.map_or_else(|| get("name"), |x| json!(x)), "t0": get("t"), "t1": get("t1"), "page": null, "box": null,
           "image": null, "text": get("said"), "confidence": null, "node": "graph"})
}

/// A page of a document (an email, a picture's text) as a clip.
pub(crate) fn page(r: &Dict) -> Value {
    let get = |k: &str| pycompat::to_json(at(r, k));
    let title = at(r, "title")
        .str_value()
        .filter(|x| !x.is_empty())
        .map(str::to_string);
    json!({"find": null, "ref": format!("x{}", int_of(at(r, "resource_id")).unwrap_or(0)), "kind": "text", "file": get("kind"),
           "name": title.map_or_else(|| get("name"), |x| json!(x)), "t0": null, "t1": null, "page": get("page"), "box": null,
           "image": null, "text": get("said"), "confidence": null, "node": "graph"})
}

pub(crate) const LINE: &str = "SELECT ev.id, ev.media_id, ev.t, s.t1, COALESCE(s.text, ev.quote) AS said, m.name, m.title, \
    m.has_video FROM kg_evidence ev JOIN media m ON m.id = ev.media_id LEFT JOIN segments s ON s.media_id = ev.media_id \
    AND s.idx = ev.idx";
/// (the words around the name, where the page's text is there)
pub(crate) const PAGE: &str = "SELECT rv.resource_id, rv.page, COALESCE(substr(x.text, max(1, rv.a - 60), rv.b - rv.a + 140), \
    rv.quote) AS said, r.kind, r.name, r.title FROM kg_resource_evidence rv JOIN resources r ON r.id = rv.resource_id \
    LEFT JOIN resource_text x ON x.id = rv.text_id";
pub(crate) const THERE: &str = "r.state != 'trashed'";

/// The one file asked about, as its recording and its resource.
pub(crate) fn only(db: &Db, want: &Want) -> Result<Option<(i64, i64)>> {
    let Some(rid) = want.resource else {
        return Ok(None);
    };
    let m = store::count(
        db,
        "SELECT COALESCE(media_id, -1) FROM resources WHERE id = ?",
        &[i(rid)],
    )?;
    Ok(Some((m, rid)))
}

struct Row {
    id: i64,
    name: String,
    typ: String,
    key: String,
    finds: i64,
    files: i64,
    later: bool,
}

/// The names that wait, the most said first.
fn waiting(db: &Db, want: &Want) -> Result<Vec<Row>> {
    let (sound, text) = may_show(want);
    let only = only(db, want)?;
    let (m, x) = match only {
        Some((m, x)) => (
            format!(" AND ev.media_id = {m}"),
            format!(" AND rv.resource_id = {x}"),
        ),
        None => (String::new(), String::new()),
    };
    let mut parts = Vec::new();
    if sound {
        parts.push(format!(
            "SELECT ev.entity_id AS eid, 'm' || ev.media_id AS f FROM kg_evidence ev JOIN media q ON q.id = ev.media_id \
             WHERE ev.entity_id IS NOT NULL{m}"
        ));
    }
    if text {
        parts.push(format!(
            "SELECT k.id AS eid, 'x' || rv.resource_id AS f FROM kg_resource_evidence rv JOIN kg_entities k ON k.key = \
             rv.entity_key AND k.type = rv.entity_type JOIN resources r ON r.id = rv.resource_id WHERE {THERE}{x}"
        ));
    }
    if parts.is_empty() {
        return Ok(Vec::new());
    }
    let rows = db.dicts(
        &format!(
            "SELECT e.id, e.name, e.type, e.key, COUNT(*) AS n, COUNT(DISTINCT v.f) AS files, g.later FROM ({}) v \
             JOIN kg_entities e ON e.id = v.eid LEFT JOIN confirm_groups g ON g.topic = 'names' AND g.concept = e.type || \
             '|' || e.key AND g.who = '' WHERE {WAITS} GROUP BY e.id ORDER BY g.later IS NOT NULL, g.later, n DESC, e.id",
            parts.join(" UNION ALL ")
        ),
        &[],
    )?;
    Ok(rows
        .iter()
        .map(|r| {
            let word = |k: &str| at(r, k).str_value().unwrap_or("").to_string();
            Row {
                id: int_of(at(r, "id")).unwrap_or(0),
                name: word("name"),
                typ: word("type"),
                key: word("key"),
                finds: int_of(at(r, "n")).unwrap_or(0),
                files: int_of(at(r, "files")).unwrap_or(0),
                later: *at(r, "later") != Py::None,
            }
        })
        // ("Mother" and "Party" are in the graph for what's said of them: there's no name to say yes or no to)
        .filter(|r| !fusion_reads::lines::is_plain_word(&r.name))
        .collect())
}

fn asked(name: &str, typ: &str) -> String {
    match TYPES.iter().find(|x| x.0 == typ) {
        Some((_, a)) => format!("Is {name} {a}?"),
        None => format!("Is “{name}” a name worth keeping?"),
    }
}

/// A line or a page that says it: the longest line of a recording, which says the most about it.
fn clip(db: &Db, r: &Row, want: &Want) -> Result<Option<Value>> {
    let (sound, text) = may_show(want);
    let only = only(db, want)?;
    if sound {
        let more = only.map_or(String::new(), |(m, _)| format!(" AND ev.media_id = {m}"));
        if let Some(l) = db.one(
            &format!("{LINE} WHERE ev.entity_id = ?{more} ORDER BY min(length(said), 160) DESC, ev.id LIMIT 1"),
            &[i(r.id)],
        )? {
            return Ok(Some(line(&l)));
        }
    }
    if text {
        let more = only.map_or(String::new(), |(_, x)| format!(" AND rv.resource_id = {x}"));
        return Ok(db
            .one(
                &format!(
                    "{PAGE} WHERE rv.entity_key = ? AND rv.entity_type = ? AND {THERE}{more} ORDER BY rv.id LIMIT 1"
                ),
                &[t(&r.key), t(&r.typ)],
            )?
            .map(|p| page(&p)));
    }
    Ok(None)
}

fn one(st: &Store, id: i64) -> Result<Dict> {
    st.with(|db| {
        db.one(
            &format!("SELECT e.* FROM kg_entities e WHERE e.id = ? AND {WAITS}"),
            &[i(id)],
        )
    })?
    .ok_or_else(|| lookup_error(format!("there's no question name-{id}")))
}

/// The type the person means ("place", "a person"), or None: it's a name.
fn type_of(v: &str) -> Option<&'static str> {
    let v = v.trim().to_lowercase();
    TYPES
        .iter()
        .find(|(k, a)| {
            v == k.to_lowercase() || v == *a || a.split_once(' ').is_some_and(|x| x.1 == v)
        })
        .map(|x| x.0)
}

impl Kind for Name {
    fn ask(&self) -> &'static str {
        "name"
    }

    fn topics(&self) -> &'static [&'static str] {
        &["names"]
    }

    fn questions(&self, st: &Store, want: &Want) -> Result<Asked> {
        st.with(|db| {
            let rows = waiting(db, want)?;
            let mut out = Asked {
                total: rows.len() as i64,
                finds: rows.iter().map(|r| r.finds).sum(),
                ..Asked::default()
            };
            for r in &rows {
                if out.questions.len() >= want.n {
                    break;
                }
                let Some(c) = clip(db, r, want)? else {
                    continue;
                };
                let kind = c["kind"].as_str().unwrap_or("text").to_string();
                let others: Vec<&str> = TYPES
                    .iter()
                    .filter(|x| x.0 != r.typ)
                    .filter_map(|x| x.1.split_once(' ').map(|a| a.1))
                    .collect();
                out.questions.push((
                    if r.later { 0 } else { r.finds },
                    json!({"id": format!("name-{}", r.id), "ask": "name", "topic": "names", "question": asked(&r.name, &r.typ),
                           "guess": r.name, "why": "Picked out of what was said and written.", "person": null, "others": others,
                           "clip": c, "covers": {"finds": r.finds, "files": r.files, "kinds": {kind: r.finds}}}),
                ));
            }
            Ok(out)
        })
    }

    fn answer(&self, st: &Store, id: i64, said: &Said) -> Result<Settled> {
        let e = one(st, id)?;
        let word = |k: &str| at(&e, k).str_value().unwrap_or("").to_string();
        let (name, typ) = (word("name"), word("type"));
        let concept = format!("{typ}|{}", word("key"));
        let all = Want {
            n: 1,
            ..Want::default()
        };
        let (finds, files) = st.with(|db| {
            Ok(waiting(db, &all)?
                .iter()
                .find(|r| r.id == id)
                .map_or((0, 0), |r| (r.finds, r.files)))
        })?;
        let was =
            json!({"id": id, "name": name, "type": typ, "key": word("key"), "concept": concept});
        let set = |k: &str, v: &str| -> Result<Value> {
            let mut c = Dict::new();
            fusion_reads::db::set(&mut c, k, t(v));
            edit::edit(st, id, &c)?;
            Ok(json!({"was": was}))
        };
        let before = match said.answer.as_str() {
            "yes" => {
                edit::edit(st, id, &Dict::new())?;
                json!({"was": was})
            }
            "no" => {
                let gone = edit::forgotten(st, id)?;
                edit::forget(st, id, true)?;
                json!({"gone": gone})
            }
            "other" => {
                let v = said
                    .value
                    .as_deref()
                    .map(str::trim)
                    .filter(|v| !v.is_empty())
                    .ok_or_else(|| {
                        value_error("value: what it is (a person, a place...), or the right name")
                    })?;
                match type_of(v) {
                    Some(k) if k == typ => {
                        return Err(value_error(format!("“{v}” is what was asked: answer yes")));
                    }
                    Some(k) => set("type", k)?,
                    None => {
                        // (somebody the graph has already: the two are one)
                        let key = fusion_reads::dbpedia::key(v);
                        let same = st.with(|db| {
                            store::count(
                                db,
                                "SELECT id FROM kg_entities WHERE key = ? AND type = ? AND id != ? ORDER BY kept DESC, id LIMIT 1",
                                &[t(&key), t(&typ), i(id)],
                            )
                        })?;
                        if same > 0 {
                            edit::merge(st, same, &[id], "said to be the same")?;
                            let n = st.with(|db| {
                                store::count(
                                    db,
                                    "SELECT MAX(id) FROM kg_merges WHERE kept = ?",
                                    &[i(same)],
                                )
                            })?;
                            json!({"merged": n})
                        } else {
                            set("name", v)?
                        }
                    }
                }
            }
            "unsure" => json!({"later": concept}),
            a => {
                return Err(value_error(format!(
                    "answer: yes, no, other or unsure, not {a}"
                )));
            }
        };
        let unsure = said.answer == "unsure";
        store::in_txn(st, |db| {
            put_off(db, "names", &concept, unsure)?;
            store::log(
                db,
                &Entry {
                    ask: "name",
                    question: &asked(&name, &typ),
                    topic: "names",
                    answer: &said.answer,
                    value: said.value.as_deref(),
                    guess: json!({"value": name, "type": typ}),
                    settled: if unsure { 0 } else { finds },
                    files: if unsure { 0 } else { files },
                    before,
                    via: &said.via,
                },
            )
        })
    }

    fn undo(&self, st: &Store, before: &Value) -> Result<()> {
        if let Some(gone) = before["gone"].as_str() {
            edit::bring_back(st, gone)?;
        }
        if let Some(m) = before["merged"].as_i64() {
            edit::undo_merge(st, m)?;
        }
        let was = &before["was"];
        if let Some(id) = was["id"].as_i64() {
            let word = |k: &str| t(was[k].as_str().unwrap_or(""));
            store::in_txn(st, |db| {
                db.execute(
                    "DELETE FROM kg_aliases WHERE entity_id = ? AND key = ? AND origin = 'old name' AND EXISTS (SELECT 1 FROM \
                     kg_entities WHERE id = ? AND name != ?)",
                    &[i(id), word("key"), i(id), word("name")],
                )?;
                db.execute(
                    "UPDATE kg_entities SET kept = 0, name = ?, type = ?, key = ? WHERE id = ?",
                    &[word("name"), word("type"), word("key"), i(id)],
                )?;
                Ok(())
            })?;
        }
        if let Some(c) = before["later"].as_str() {
            store::in_txn(st, |db| put_off(db, "names", c, false))?;
        }
        Ok(())
    }
}
