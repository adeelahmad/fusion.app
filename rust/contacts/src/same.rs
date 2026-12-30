//! Contacts that look like one person, and the owner's answer.

use std::collections::{HashMap, HashSet};

use fusion_catalogue::Store;
use fusion_config::Result;
use fusion_papers::store::{all, i, in_txn, now, num, text, value_error};
use pycompat::Py;
use serde_json::{Value, json};

use crate::store::{self, Held, fold, key_of, of, run};
use crate::{vcard, who};

/// How many to show at once.
const MOST: usize = 200;

/// Pairs that may be one, the surest first: `{a, b, why}`, each side as lists show contacts.
pub fn pairs(st: &Store) -> Result<Vec<Value>> {
    if !crate::schema::here(st)? {
        return Ok(Vec::new());
    }
    let list = store::list(
        st,
        &store::Filter {
            limit: 2000,
            ..Default::default()
        },
    )?;
    let shown: HashMap<String, Value> = list["items"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|v| (v["ref"].as_str().unwrap_or("").to_string(), v.clone()))
        .collect();
    let mut out: Vec<(i32, Value)> = Vec::new();
    let mut seen: HashSet<(String, String)> = HashSet::new();
    let answered: HashSet<(i64, i64)> = all(st, "SELECT a, b FROM contact_answers", &[])?
        .iter()
        .filter_map(|r| Some((num(r, "a")?, num(r, "b")?)))
        .collect();
    let mut offer = |a: (Option<i64>, i64), b: (Option<i64>, i64), why: String, sure: i32| {
        let (ka, kb) = (key_of(a.0, a.1), key_of(b.0, b.1));
        let pair = if ka < kb {
            (ka.clone(), kb.clone())
        } else {
            (kb.clone(), ka.clone())
        };
        if ka == kb || answered.contains(&(a.1.min(b.1), a.1.max(b.1))) {
            return;
        }
        if let (Some(x), Some(y)) = (shown.get(&ka), shown.get(&kb))
            && seen.insert(pair)
        {
            out.push((
                sure,
                json!({"a": x, "b": y, "cards": [a.1, b.1], "why": why}),
            ));
        }
    };
    for r in all(
        st,
        "SELECT x.kind, x.value, a.id AS a, a.voice_id AS av, a.name AS an, b.id AS b, b.voice_id AS bv, b.name AS bn \
         FROM contact_values x JOIN contact_values y ON y.kind = x.kind AND y.value = x.value AND y.card_id > x.card_id \
         JOIN contact_cards a ON a.id = x.card_id JOIN contact_cards b ON b.id = y.card_id \
         WHERE a.gone IS NULL AND b.gone IS NULL AND a.grp = 0 AND b.grp = 0 \
         AND (a.voice_id IS NULL OR b.voice_id IS NULL OR a.voice_id != b.voice_id) LIMIT 5000",
        &[],
    )? {
        let agree = who::agree(text(&r, "an"), text(&r, "bn"));
        let email = text(&r, "kind") == "email";
        // (one number and two names is a home, or an office)
        if !agree && !email {
            continue;
        }
        let why = if email {
            format!("Both have {}", text(&r, "value"))
        } else {
            "Both have the same phone number".into()
        };
        offer(
            (num(&r, "av"), num(&r, "a").unwrap_or(0)),
            (num(&r, "bv"), num(&r, "b").unwrap_or(0)),
            why,
            if agree { 0 } else { 2 },
        );
    }
    let mut names: HashMap<String, Vec<(Option<i64>, i64)>> = HashMap::new();
    for r in all(
        st,
        "SELECT id, voice_id, name FROM contact_cards WHERE gone IS NULL AND grp = 0 ORDER BY id",
        &[],
    )? {
        names
            .entry(
                fold(text(&r, "name"))
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" "),
            )
            .or_default()
            .push((num(&r, "voice_id"), num(&r, "id").unwrap_or(0)));
    }
    for (name, all) in &names {
        // (two Sams are most often two people)
        if !name.contains(' ') {
            continue;
        }
        for (n, a) in all.iter().enumerate().take(20) {
            for b in all.iter().skip(n + 1).take(20) {
                offer(*a, *b, "The same name".into(), 1);
            }
        }
    }
    out.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| a.1["a"]["name"].as_str().cmp(&b.1["a"]["name"].as_str()))
    });
    out.truncate(MOST);
    Ok(out.into_iter().map(|(_, v)| v).collect())
}

/// These cards aren't one person's: not asked again.
pub fn never(st: &Store, a: &[i64], b: &[i64]) -> Result<()> {
    crate::schema::ensure(st)?;
    in_txn(st, |db| {
        for a in a {
            for b in b.iter().filter(|b| *b != a) {
                db.execute(
                    "INSERT OR IGNORE INTO contact_answers(a, b, at) VALUES (?, ?, ?)",
                    &[i(*a.min(b)), i(*a.max(b)), Py::Float(now())],
                )?;
            }
        }
        Ok(())
    })
}

/// What joining two contacts takes.
pub enum Join {
    /// Two people: their names, the one kept first. The people's own merge does it, and undoes it.
    People(String, Vec<String>),
    /// Done here: the key of the one there is now, and the cards set aside.
    Done(String, Vec<i64>),
}

fn ids(h: &[Held]) -> Vec<i64> {
    h.iter().map(|h| h.id).collect()
}

/// `into` and `other` are one.
pub fn join(st: &Store, into: &str, other: &str) -> Result<Join> {
    let (a, b) = (of(st, into)?, of(st, other)?);
    let (va, vb) = (
        a.first().and_then(|h| h.voice),
        b.first().and_then(|h| h.voice),
    );
    if va == vb && (va.is_some() || ids(&a) == ids(&b)) {
        return Err(value_error("these are one contact already"));
    }
    match (va, vb) {
        (Some(x), Some(y)) => {
            let name =
                |v| Ok::<_, fusion_config::PyError>(store::person(st, v)?.unwrap_or_default());
            Ok(Join::People(name(x)?, vec![name(y)?]))
        }
        (Some(v), None) | (None, Some(v)) => {
            let lone = if va.is_none() { &a } else { &b };
            for h in lone {
                run(
                    st,
                    "UPDATE contact_cards SET voice_id = ?, name_person = NULL WHERE id = ?",
                    &[i(v), i(h.id)],
                )?;
                who::addresses(st, h.id)?;
                crate::settle::card(st, h.id)?;
            }
            Ok(Join::Done(format!("v{v}"), Vec::new()))
        }
        (None, None) => {
            // two companies' cards: one gets what the other has
            let (Some(mut keep), Some(go)) = (a.into_iter().next(), b.into_iter().next()) else {
                return Err(value_error("one of these isn’t in Fusion any more"));
            };
            if vcard::fill(&mut keep.card, &go.card) {
                store::write(st, keep.id, &keep.card, true)?;
            }
            store::drop_cards(st, &[go.id], "join", true)?;
            Ok(Join::Done(format!("k{}", keep.id), vec![go.id]))
        }
    }
}

/// The cards two answers are about, for `POST /api/contacts/apart`.
pub fn cards_of(st: &Store, key: &str) -> Result<Vec<i64>> {
    Ok(ids(&of(st, key)?))
}
