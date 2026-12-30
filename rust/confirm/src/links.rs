//! "Is this right: Tomas works at the bakery?": the links a model read between two things in the knowledge graph, asked
//! about with a line that says so. Which things are only mentioned together isn't a claim, so it isn't asked about.
//!
//! A yes is kept by what the link says (its two names and its kind), so it still counts when a recording is read again;
//! a no hides the link, as taking it off the graph page does.

use fusion_catalogue::Store;
use fusion_catalogue::store::Db;
use fusion_config::Result;
use fusion_reads::db::{at, i as int_of};
use fusion_reads::graph_edit as edit;
use pycompat::{Dict, Py};
use serde_json::{Value, json};

use crate::kinds::{Asked, Kind, Said, Settled, Want};
use crate::names::{LINE, PAGE, THERE, line, may_show, only, page, put_off};
use crate::store::{self, Entry, i, lookup_error, t, value_error};

pub struct Link;

/// A link nobody made or confirmed: read by a model, between two things that are there.
const WAITS: &str = "COALESCE(l.hidden, 0) = 0 AND l.type != 'mentioned with' AND COALESCE(l.origin, '') NOT IN ('yours', \
    'rules', 'metadata') AND COALESCE(a.hidden, 0) = 0 AND COALESCE(b.hidden, 0) = 0";
/// What it says, in one spelling: how a yes to it is kept.
const SAYS: &str = "a.key || '|' || l.type || '|' || b.key";

struct Row {
    id: i64,
    says: String,
    what: String,
    finds: i64,
    files: i64,
    later: bool,
}

fn waiting(db: &Db, want: &Want, id: Option<i64>) -> Result<Vec<Row>> {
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
            "SELECT ev.relation_id AS lid, NULL AS says, 'm' || ev.media_id AS f FROM kg_evidence ev WHERE ev.relation_id \
             IS NOT NULL{m}"
        ));
    }
    if text {
        parts.push(format!(
            "SELECT NULL AS lid, rv.relation AS says, 'x' || rv.resource_id AS f FROM kg_resource_evidence rv JOIN \
             resources r ON r.id = rv.resource_id WHERE rv.relation IS NOT NULL AND {THERE}{x}"
        ));
    }
    if parts.is_empty() {
        return Ok(Vec::new());
    }
    let this = id.map_or(String::new(), |id| format!(" AND l.id = {id}"));
    let rows = db.dicts(
        &format!(
            "SELECT l.id, {SAYS} AS says, a.name || ' ' || l.type || ' ' || b.name AS what, COUNT(*) AS n, \
             COUNT(DISTINCT v.f) AS files, g.later FROM kg_relations l JOIN kg_entities a ON a.id = l.src JOIN kg_entities b \
             ON b.id = l.dst JOIN ({}) v ON v.lid = l.id OR v.says = {SAYS} LEFT JOIN confirm_groups g ON g.topic = 'links' \
             AND g.concept = {SAYS} AND g.who = '' WHERE {WAITS} AND g.yes_at IS NULL{this} GROUP BY l.id \
             ORDER BY g.later IS NOT NULL, g.later, n DESC, l.id",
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
                says: word("says"),
                what: word("what"),
                finds: int_of(at(r, "n")).unwrap_or(0),
                files: int_of(at(r, "files")).unwrap_or(0),
                later: *at(r, "later") != Py::None,
            }
        })
        .collect())
}

fn clip(db: &Db, r: &Row, want: &Want) -> Result<Option<Value>> {
    let (sound, text) = may_show(want);
    let only = only(db, want)?;
    if sound {
        let more = only.map_or(String::new(), |(m, _)| format!(" AND ev.media_id = {m}"));
        if let Some(l) = db.one(
            &format!("{LINE} WHERE ev.relation_id = ?{more} ORDER BY min(length(said), 160) DESC, ev.id LIMIT 1"),
            &[i(r.id)],
        )? {
            return Ok(Some(line(&l)));
        }
    }
    if text {
        let more = only.map_or(String::new(), |(_, x)| format!(" AND rv.resource_id = {x}"));
        return Ok(db
            .one(
                &format!("{PAGE} WHERE rv.relation = ? AND {THERE}{more} ORDER BY rv.id LIMIT 1"),
                &[t(&r.says)],
            )?
            .map(|p| page(&p)));
    }
    Ok(None)
}

fn asked(what: &str) -> String {
    format!("Is this right: {what}?")
}

impl Kind for Link {
    fn ask(&self) -> &'static str {
        "link"
    }

    fn topics(&self) -> &'static [&'static str] {
        &["links"]
    }

    fn questions(&self, st: &Store, want: &Want) -> Result<Asked> {
        st.with(|db| {
            let rows = waiting(db, want, None)?;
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
                out.questions.push((
                    if r.later { 0 } else { r.finds },
                    json!({"id": format!("link-{}", r.id), "ask": "link", "topic": "links", "question": asked(&r.what),
                           "guess": r.what, "why": "A model read it in what was said or written.", "person": null, "others": [],
                           "clip": c, "covers": {"finds": r.finds, "files": r.files, "kinds": {kind: r.finds}}}),
                ));
            }
            Ok(out)
        })
    }

    fn answer(&self, st: &Store, id: i64, said: &Said) -> Result<Settled> {
        let r = st
            .with(|db| waiting(db, &Want::default(), Some(id)))?
            .into_iter()
            .next()
            .ok_or_else(|| lookup_error(format!("there's no question link-{id}")))?;
        let before = match said.answer.as_str() {
            "yes" => json!({"yes": r.says}),
            "no" => {
                let mut c = Dict::new();
                fusion_reads::db::set(&mut c, "hidden", Py::Bool(true));
                edit::edit_relation(st, id, &c)?;
                json!({"hidden": id})
            }
            "other" => {
                return Err(value_error(
                    "how they're linked is changed on the graph's page: answer yes, no or unsure here",
                ));
            }
            "unsure" => json!({"later": r.says}),
            a => {
                return Err(value_error(format!("answer: yes, no or unsure, not {a}")));
            }
        };
        let unsure = said.answer == "unsure";
        store::in_txn(st, |db| {
            put_off(db, "links", &r.says, unsure)?;
            if said.answer == "yes" {
                let g = store::group(db, "links", &r.says, "")?;
                db.execute("UPDATE confirm_groups SET yes_at = 0 WHERE id = ?", &[i(g)])?;
            }
            store::log(
                db,
                &Entry {
                    ask: "link",
                    question: &asked(&r.what),
                    topic: "links",
                    answer: &said.answer,
                    value: None,
                    guess: json!({"value": r.what}),
                    settled: if unsure { 0 } else { r.finds },
                    files: if unsure { 0 } else { r.files },
                    before,
                    via: &said.via,
                },
            )
        })
    }

    fn undo(&self, st: &Store, before: &Value) -> Result<()> {
        if let Some(id) = before["hidden"].as_i64() {
            let mut c = Dict::new();
            fusion_reads::db::set(&mut c, "hidden", Py::Bool(false));
            edit::edit_relation(st, id, &c)?;
        }
        store::in_txn(st, |db| {
            if let Some(says) = before["yes"].as_str() {
                db.execute(
                    "UPDATE confirm_groups SET yes_at = NULL WHERE topic = 'links' AND concept = ? AND who = ''",
                    &[t(says)],
                )?;
            }
            if let Some(says) = before["later"].as_str() {
                put_off(db, "links", says, false)?;
            }
            Ok(())
        })
    }
}
