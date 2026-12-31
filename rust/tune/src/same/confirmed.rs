//! What the person said about voices and faces on Review and in the games (ADR-222, ADR-224), as answers the Same or
//! not? models learn from. "Is this Anna?" answered about one clip is a pair: that clip and the most typical of what
//! the person named Anna, the same or not.
//!
//! Only the clips they were shown count, never the ones an answer settled beside them: those are the model's own
//! guesses, and learning from them would only make it surer of itself. An answer taken back takes its pairs with it.

use std::collections::{HashMap, HashSet};

use fusion_catalogue::Store;
use fusion_config::Result;
use pycompat::Py;
use serde_json::Value;

use super::{Item, Kind, all, at, dot, first, has_table, i, int_of, items, pair_key, str_of, t};
use crate::schema;
use crate::store::{blob, in_txn, now};

/// How an answer that came from a question is marked (`same_labels.via`), with the answer's number after it.
const VIA: &str = "found:";

/// How far the answers were read, for each kind.
fn mark(kind: Kind) -> String {
    format!("learnt-{}", kind.name())
}

/// One clip somebody was shown, and whether it's the person.
struct Seen {
    answer: i64,
    key: String,
    person: String,
    same: bool,
}

/// The new answers about people taken in as pairs, and the pairs of answers taken back dropped.
pub fn take_in(st: &Store, kind: Kind) -> Result<()> {
    if kind == Kind::Picture || !has_table(st, "confirm_answers")? {
        return Ok(());
    }
    if schema::here(st)? {
        in_txn(st, |db| {
            db.execute(
                "DELETE FROM same_pairs WHERE id IN (SELECT l.pair_id FROM same_labels l JOIN same_pairs p ON p.id = l.pair_id \
                 JOIN confirm_answers a ON l.via = ? || a.id WHERE p.kind = ? AND a.undone IS NOT NULL)",
                &[t(VIA), t(kind.name())],
            )?;
            Ok(())
        })?;
    }
    let read = first(
        st,
        "SELECT b FROM confirm_marks WHERE k = ?",
        &[t(&mark(kind))],
    )?
    .and_then(|r| int_of(at(&r, "b")))
    .unwrap_or(0);
    let rows = all(
        st,
        "SELECT id, ask, answer, value, guess FROM confirm_answers WHERE id > ? AND undone IS NULL AND \
         ask IN ('person', 'voice', 'face') AND answer IN ('yes', 'no', 'other') ORDER BY id",
        &[i(read)],
    )?;
    let Some(last) = rows.last().and_then(|r| int_of(at(r, "id"))) else {
        return Ok(());
    };
    let seen: Vec<Seen> = rows
        .iter()
        .flat_map(|r| {
            seen(
                kind,
                int_of(at(r, "id")).unwrap_or(0),
                &str_of(at(r, "answer")),
                &str_of(at(r, "value")),
                &serde_json::from_str(&str_of(at(r, "guess"))).unwrap_or(Value::Null),
            )
        })
        .collect();
    let (model, pairs) = if seen.is_empty() {
        (String::new(), Vec::new())
    } else {
        pairs(st, kind, seen)?
    };
    schema::ensure(st)?;
    in_txn(st, |db| {
        for (s, a, b) in &pairs {
            // (one the person judged on Same or not? stays as they judged it there)
            let key = pair_key(kind, &a.key, &b.key);
            db.execute(
                "INSERT OR IGNORE INTO same_pairs(kind, pair_key, a_ref, b_ref, model, a_vec, b_vec, score, adapter, why, created) \
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, '', 'found', ?)",
                &[
                    t(kind.name()),
                    t(&key),
                    t(&a.key),
                    t(&b.key),
                    t(&model),
                    Py::Bytes(blob(&a.vec)),
                    Py::Bytes(blob(&b.vec)),
                    Py::Float(f64::from(dot(&a.vec, &b.vec))),
                    Py::Float(now()),
                ],
            )?;
            db.execute(
                "INSERT INTO same_labels(pair_id, label, by, via, at) SELECT id, ?, 'owner', ?, ? FROM same_pairs WHERE \
                 pair_key = ? ON CONFLICT(pair_id) DO UPDATE SET label = excluded.label, via = excluded.via, at = excluded.at \
                 WHERE same_labels.via LIKE 'found:%'",
                &[
                    i(i64::from(s.same)),
                    t(&format!("{VIA}{}", s.answer)),
                    Py::Float(now()),
                    t(&key),
                ],
            )?;
        }
        db.execute(
            "INSERT INTO confirm_marks(k, a, b, note) VALUES (?, ?, ?, '') ON CONFLICT(k) DO UPDATE SET a = excluded.a, \
             b = excluded.b",
            &[t(&mark(kind)), Py::Float(now()), i(last)],
        )?;
        Ok(())
    })
}

/// What an answer says about the clips it was given for: `guess` holds who was asked about, the clip shown and those
/// left out beside it (rust/steps/src/who.rs).
fn seen(kind: Kind, answer: i64, said: &str, value: &str, guess: &Value) -> Vec<Seen> {
    let ours = |v: &Value| {
        v.as_str()
            .filter(|k| Kind::of_ref(k).is_some_and(|(of, _)| of == kind))
            .map(str::to_string)
    };
    let one = |key: String, person: &str, same: bool| Seen {
        answer,
        key,
        person: person.to_string(),
        same,
    };
    let mut out = Vec::new();
    let asked = guess["value"].as_str().unwrap_or("");
    if let Some(key) = ours(&guess["shown"]) {
        if !asked.is_empty() {
            out.push(one(key.clone(), asked, said == "yes"));
        }
        if said == "other" && !value.trim().is_empty() {
            out.push(one(key, value.trim(), true));
        }
    }
    for v in guess["left_out"].as_array().into_iter().flatten() {
        if let Some(key) = ours(v).filter(|_| !asked.is_empty()) {
            out.push(one(key, asked, false));
        }
    }
    out
}

/// An answer, the clip it was about, and the clip it's set beside.
type Pair = (Seen, Item, Item);

/// Each clip beside the most typical of what the person put under that name themselves, in another file. A name with
/// nothing else under it has nothing to be compared with, so its clip makes no pair.
fn pairs(st: &Store, kind: Kind, seen: Vec<Seen>) -> Result<(String, Vec<Pair>)> {
    let (model, items) = items(st, kind, &mut fastrand::Rng::with_seed(0x5a3e))?;
    let by_key: HashMap<&str, &Item> = items.iter().map(|x| (x.key.as_str(), x)).collect();
    let unseen = unseen(st)?;
    let mut typical: HashMap<String, Vec<&Item>> = HashMap::new();
    let mut out = Vec::new();
    for s in seen {
        let Some(clip) = by_key.get(s.key.as_str()) else {
            continue;
        };
        let name = s.person.to_lowercase();
        if !typical.contains_key(&name) {
            let id = first(
                st,
                "SELECT id FROM voices WHERE name = ? COLLATE NOCASE ORDER BY id LIMIT 1",
                &[t(&s.person)],
            )?
            .and_then(|r| int_of(at(&r, "id")));
            typical.insert(name.clone(), most_typical(&items, id, &unseen));
        }
        let Some(other) = typical[&name]
            .iter()
            .find(|x| x.key != clip.key && x.group != clip.group)
        else {
            continue;
        };
        out.push((s, (*clip).clone(), (*other).clone()));
    }
    Ok((model, out))
}

/// What's under a person's name because the user said so, the most like the rest of it first.
fn most_typical<'a>(
    items: &'a [Item],
    person: Option<i64>,
    unseen: &HashSet<String>,
) -> Vec<&'a Item> {
    let Some(id) = person else {
        return Vec::new();
    };
    let theirs: Vec<&Item> = items
        .iter()
        .filter(|x| x.named && x.person == Some(id) && !unseen.contains(&x.key))
        .collect();
    let Some(dim) = theirs.first().map(|x| x.vec.len()) else {
        return Vec::new();
    };
    let mut middle = vec![0f32; dim];
    for x in &theirs {
        middle.iter_mut().zip(&x.vec).for_each(|(m, v)| *m += v);
    }
    let mut out: Vec<(f32, &Item)> = theirs.iter().map(|x| (dot(&x.vec, &middle), *x)).collect();
    out.sort_by(|a, b| b.0.total_cmp(&a.0));
    out.into_iter().map(|(_, x)| x).collect()
}

/// What an answer put under a name without the person looking at it: settled beside the clip they were shown. A clip
/// they were shown another time, or named by hand, isn't here.
fn unseen(st: &Store) -> Result<HashSet<String>> {
    let (mut settled, mut looked) = (HashSet::new(), HashSet::new());
    for r in all(
        st,
        "SELECT guess, before FROM confirm_answers WHERE undone IS NULL AND ask IN ('person', 'voice', 'face') AND answer \
         IN ('yes', 'other')",
        &[],
    )? {
        let parse = |k: &str| serde_json::from_str::<Value>(&str_of(at(&r, k))).unwrap_or_default();
        let (guess, before) = (parse("guess"), parse("before"));
        looked.extend(guess["shown"].as_str().map(str::to_string));
        for (k, prefix) in [("speakers", 's'), ("faces", 'f')] {
            for w in before["was"][k].as_array().into_iter().flatten() {
                let id = w[0].as_i64().or_else(|| w["id"].as_i64());
                settled.extend(id.map(|id| format!("{prefix}{id}")));
            }
        }
    }
    settled.retain(|k| !looked.contains(k));
    Ok(settled)
}
