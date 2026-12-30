//! The finds gathered from where the nodes keep them: a derivative's items (labels with a confidence, a time, a box),
//! and the facts and questions read from texts. Only what changed since the last look is read, a batch at a time, so a
//! library of a million finds is gathered over many short looks and never holds a page up.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use fusion_catalogue::Store;
use fusion_catalogue::store::Db;
use fusion_config::Result;
use fusion_reads::db::{at, i as int_of};
use pycompat::{Dict, Py};
use serde_json::Value;

use crate::concepts::{self, SOURCES};
use crate::schema;
use crate::store::{self, f, i, t};

/// Derivatives read in one transaction.
const BATCH: i64 = 400;
/// How long a page's look goes on for.
pub const A_LOOK: Duration = Duration::from_millis(1200);

/// The marks: how far each source was read.
const RESULTS: &str = "results";
const PEOPLE: &str = "people";
const FACTS: &str = "facts";
const TIDY: &str = "tidy";

/// The kinds whose finds are about a person: gathered again when who is who changes.
const ABOUT_PEOPLE: &str = "('looks', 'voices-told')";

/// A find, before it's in a group.
struct New {
    topic: &'static str,
    concept: String,
    who: String,
    resource: i64,
    derivative: Option<i64>,
    item: Option<i64>,
    src: String,
    node: String,
    label: String,
    kind: &'static str,
    conf: Option<f64>,
    sure: f64,
    t0: Option<f64>,
    t1: Option<f64>,
    page: Option<i64>,
    r#box: Option<String>,
    frame: Option<i64>,
    text: Option<String>,
}

fn table(db: &Db, name: &str) -> Result<bool> {
    Ok(db
        .first(
            "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?",
            &[t(name)],
        )?
        .is_some())
}

fn mark(db: &Db, k: &str) -> Result<(f64, i64, String)> {
    let row = db.one("SELECT a, b, note FROM confirm_marks WHERE k = ?", &[t(k)])?;
    Ok(row.map_or((0.0, 0, String::new()), |r| {
        (
            store::number(at(&r, "a")).unwrap_or(0.0),
            int_of(at(&r, "b")).unwrap_or(0),
            at(&r, "note").str_value().unwrap_or("").to_string(),
        )
    }))
}

fn set_mark(db: &mut Db, k: &str, a: f64, b: i64, note: &str) -> Result<()> {
    db.execute(
        "INSERT INTO confirm_marks(k, a, b, note) VALUES (?, ?, ?, ?) ON CONFLICT(k) DO UPDATE SET a = excluded.a, \
         b = excluded.b, note = excluded.note",
        &[t(k), Py::Float(a), i(b), t(note)],
    )?;
    Ok(())
}

/// Everything new taken in, for at most `most`: whether that was all of it.
pub fn catch_up(st: &Store, most: Duration) -> Result<bool> {
    schema::ensure(st)?;
    let from = Instant::now();
    who_changed(st)?;
    loop {
        let left = store::in_txn(st, results)?;
        if !left {
            break;
        }
        if from.elapsed() > most {
            return Ok(false);
        }
    }
    loop {
        let left = store::in_txn(st, facts)?;
        if !left {
            break;
        }
        if from.elapsed() > most {
            return Ok(false);
        }
    }
    store::in_txn(st, tidy)?;
    Ok(true)
}

/// Finds whose result is gone (a node looked again and found less, a file was forgotten) go with it, now and then.
fn tidy(db: &mut Db) -> Result<()> {
    let (last, _, _) = mark(db, TIDY)?;
    let now = store::now();
    if (now - last).abs() < 600.0 {
        return Ok(());
    }
    db.execute(
        "DELETE FROM confirm_finds WHERE derivative_id IS NOT NULL AND NOT EXISTS \
         (SELECT 1 FROM derivatives d WHERE d.id = confirm_finds.derivative_id)",
        &[],
    )?;
    set_mark(db, TIDY, now, 0, "")
}

/// Someone was named, or two people became one: whose each find is, is worked out again.
fn who_changed(st: &Store) -> Result<()> {
    store::in_txn(st, |db| {
        let mut now = Vec::new();
        for (name, cols) in [
            (
                "speakers",
                "COUNT(voice_id), TOTAL(voice_id * (id % 9973 + 1))",
            ),
            (
                "face_prints",
                "COUNT(voice_id), TOTAL(voice_id * (id % 9973 + 1)) + TOTAL(grp * (id % 9967 + 1))",
            ),
        ] {
            if table(db, name)? {
                let r = db.first(&format!("SELECT {cols} FROM {name}"), &[])?;
                now.push(r.map_or(String::new(), |r| {
                    r.values
                        .iter()
                        .map(Py::to_str)
                        .collect::<Vec<_>>()
                        .join(",")
                }));
            }
        }
        let now = now.join(";");
        let (a, _, before) = mark(db, PEOPLE)?;
        if before == now {
            return Ok(());
        }
        set_mark(db, PEOPLE, a, 0, &now)?;
        if before.is_empty() {
            return Ok(());
        }
        let ids: Vec<i64> = db
            .all(
                &format!("SELECT id FROM derivatives WHERE kind IN {ABOUT_PEOPLE}"),
                &[],
            )?
            .iter()
            .filter_map(|r| r.values.first().and_then(int_of))
            .collect();
        for part in ids.chunks(500) {
            let rows = derivatives(db, &format!("d.id IN ({})", store::list(part)), &[], 500)?;
            put_all(db, &rows)?;
        }
        Ok(())
    })
}

fn derivatives(db: &Db, wheres: &str, args: &[Py], limit: i64) -> Result<Vec<Dict>> {
    let mut args = args.to_vec();
    args.push(i(limit));
    db.dicts(
        &format!(
            "SELECT d.id, d.resource_id, d.kind, d.key, d.producer, d.t0, d.t1, d.page, d.box, d.data, d.parent_id, \
             d.created, r.kind AS rkind, r.media_id FROM derivatives d JOIN resources r ON r.id = d.resource_id \
             WHERE {wheres} ORDER BY d.created, d.id LIMIT ?"
        ),
        &args,
    )
}

/// The next batch of results: whether there may be more.
fn results(db: &mut Db) -> Result<bool> {
    let (a, b, _) = mark(db, RESULTS)?;
    let kinds = SOURCES
        .iter()
        .map(|s| format!("'{}'", s.kind))
        .collect::<Vec<_>>()
        .join(", ");
    let rows = derivatives(
        db,
        &format!("(d.created, d.id) > (?, ?) AND d.kind IN ({kinds})"),
        &[Py::Float(a), i(b)],
        BATCH,
    )?;
    let Some(last) = rows.last() else {
        return Ok(false);
    };
    let to = (
        store::number(at(last, "created")).unwrap_or(a),
        int_of(at(last, "id")).unwrap_or(b),
    );
    put_all(db, &rows)?;
    set_mark(db, RESULTS, to.0, to.1, "")?;
    Ok(rows.len() as i64 == BATCH)
}

/// A derivative's items, as `fusion_resources::results` reads them: (its place, the item).
fn items(data: &str) -> Vec<(i64, Value)> {
    let v: Value = serde_json::from_str(data).unwrap_or_else(|_| Value::String(data.to_string()));
    let list = match v {
        Value::Array(a) => a,
        Value::Object(o) => match o.get("items") {
            Some(Value::Array(a)) => a.clone(),
            _ => vec![Value::Object(o)],
        },
        Value::String(s) => vec![serde_json::json!({"text": s})],
        _ => Vec::new(),
    };
    list.into_iter()
        .enumerate()
        .map(|(n, v)| (n as i64, v))
        .collect()
}

fn word<'a>(v: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter()
        .find_map(|k| v.get(k).and_then(Value::as_str))
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn put_all(db: &mut Db, rows: &[Dict]) -> Result<()> {
    let mut groups: HashMap<(&'static str, String, String), i64> = HashMap::new();
    for d in rows {
        let did = int_of(at(d, "id")).unwrap_or(0);
        db.execute(
            "DELETE FROM confirm_finds WHERE derivative_id = ?",
            &[i(did)],
        )?;
        for n in finds_of(db, d)? {
            put(db, &mut groups, &n)?;
        }
    }
    Ok(())
}

fn finds_of(db: &Db, d: &Dict) -> Result<Vec<New>> {
    let kind = at(d, "kind").to_str();
    let Some(source) = concepts::source(&kind) else {
        return Ok(Vec::new());
    };
    let resource = int_of(at(d, "resource_id")).unwrap_or(0);
    let key = at(d, "key").str_value().unwrap_or("").to_string();
    let producer = at(d, "producer").to_str();
    let shown = if source.heard {
        "sound"
    } else if at(d, "rkind").str_value() == Some("image") {
        "picture"
    } else {
        "video"
    };
    let mut out = Vec::new();
    for (n, v) in items(at(d, "data").str_value().unwrap_or("")) {
        let Some(label) = word(&v, &["label", "name", "caption", "text"]) else {
            continue;
        };
        let topic = word(&v, &["topic"])
            .and_then(|t| concepts::TOPICS.iter().copied().find(|x| *x == t))
            .unwrap_or(source.topic);
        // (what's asked about can be a tidier form of the words shown: 2024-06-12 for "12th June")
        let Some((topic, concept)) = concepts::of(topic, word(&v, &["value"]).unwrap_or(label))
        else {
            continue;
        };
        let conf = ["confidence", "score", "conf"]
            .iter()
            .find_map(|k| v.get(k).and_then(Value::as_f64));
        let Some(sure) = concepts::sure(conf, source.floor) else {
            continue;
        };
        let t0 = v
            .get("t0")
            .and_then(Value::as_f64)
            .or_else(|| store::number(at(d, "t0")));
        let text = word(&v, &["quote", "text", "caption"]).map(str::to_string);
        let where_ = word(&v, &["speaker", "face"]);
        out.push(New {
            who: if topic == "gender" {
                whose(db, resource, int_of(at(d, "media_id")), &v)?
            } else {
                String::new()
            },
            topic,
            concept,
            resource,
            derivative: Some(did(d)),
            item: Some(n),
            src: format!(
                "{kind}/{key}/{}/{}",
                where_.unwrap_or(""),
                t0.map_or(String::new(), |t| format!("{:.1}", t))
            ),
            node: fusion_resources::results::node_of(&producer).to_string(),
            label: label.to_string(),
            kind: if topic == "dates" { "text" } else { shown },
            conf,
            sure,
            t0,
            t1: v
                .get("t1")
                .and_then(Value::as_f64)
                .or_else(|| store::number(at(d, "t1"))),
            page: v
                .get("page")
                .and_then(Value::as_i64)
                .or_else(|| int_of(at(d, "page"))),
            r#box: v
                .get("box")
                .filter(|b| b.is_array())
                .map(Value::to_string)
                .or_else(|| at(d, "box").str_value().map(str::to_string)),
            frame: v
                .get("frame_id")
                .and_then(Value::as_i64)
                .or_else(|| int_of(at(d, "parent_id"))),
            text,
        });
    }
    Ok(out)
}

fn did(d: &Dict) -> i64 {
    int_of(at(d, "id")).unwrap_or(0)
}

/// Who a find is about: a person (`v12`), a group of lookalike faces nobody named (`g7`), a voice in one recording
/// (`x3:S1`), or someone in this file (`x3`).
fn whose(db: &Db, resource: i64, media: Option<i64>, v: &Value) -> Result<String> {
    if let Some(label) = word(v, &["speaker"]) {
        let voice = match media {
            Some(m) => db
                .first(
                    "SELECT voice_id FROM speakers WHERE media_id = ? AND label = ?",
                    &[i(m), t(label)],
                )?
                .and_then(|r| r.values.first().and_then(int_of)),
            None => None,
        };
        return Ok(voice.map_or_else(|| format!("x{resource}:{label}"), |v| format!("v{v}")));
    }
    if let Some(face) = word(v, &["face"])
        && table(db, "face_prints")?
        && let Some(r) = db.first(
            "SELECT voice_id, grp FROM face_prints WHERE resource_id = ? AND face = ?",
            &[i(resource), t(face)],
        )?
    {
        if let Some(p) = r.values.first().and_then(int_of) {
            return Ok(format!("v{p}"));
        }
        if let Some(g) = r.values.get(1).and_then(int_of) {
            return Ok(format!("g{g}"));
        }
    }
    Ok(format!("x{resource}"))
}

fn put(
    db: &mut Db,
    seen: &mut HashMap<(&'static str, String, String), i64>,
    n: &New,
) -> Result<()> {
    let k = (n.topic, n.concept.clone(), n.who.clone());
    let g = match seen.get(&k) {
        Some(g) => *g,
        None => {
            let g = store::group(db, n.topic, &n.concept, &n.who)?;
            seen.insert(k, g);
            g
        }
    };
    db.execute(
        "INSERT INTO confirm_finds(group_id, resource_id, derivative_id, item, src, node, label, kind, conf, sure, t0, \
         t1, page, box, frame, text, state) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'waiting')",
        &[
            i(g),
            i(n.resource),
            n.derivative.map_or(Py::None, i),
            n.item.map_or(Py::None, i),
            t(&n.src),
            t(&n.node),
            t(&n.label),
            t(n.kind),
            f(n.conf),
            Py::Float(n.sure),
            f(n.t0),
            f(n.t1),
            n.page.map_or(Py::None, i),
            n.r#box.as_deref().map_or(Py::None, t),
            n.frame.map_or(Py::None, i),
            n.text.as_deref().map_or(Py::None, t),
        ],
    )?;
    let id = db
        .first("SELECT last_insert_rowid()", &[])?
        .and_then(|r| r.values.first().and_then(int_of))
        .unwrap_or(0);
    // what was said about this very find, or about everyone's: a person named since keeps their answer
    let own = store::own(db, n.resource, n.topic, &n.concept, &n.src)?;
    if n.topic == "gender" && concepts::one_person(&n.who) && own.is_some() {
        let col = if own.as_deref() == Some("yes") {
            "yes_at = COALESCE(yes_at, 0.0)"
        } else {
            "no_at = COALESCE(no_at, 2.0)"
        };
        db.execute(
            &format!(
                "UPDATE confirm_groups SET {col} WHERE id = ? AND yes_at IS NULL AND no_at IS NULL"
            ),
            &[i(g)],
        )?;
        return store::settle(db, g);
    }
    store::settle_one(db, id)
}

/// Facts and questions read from texts (ADR-118), each asked about by itself: whether there may be more.
fn facts(db: &mut Db) -> Result<bool> {
    if !table(db, "facts_items")? {
        return Ok(false);
    }
    let (a, b, _) = mark(db, FACTS)?;
    let rows = db.dicts(
        "SELECT f.id, f.resource_id, f.media_id, f.kind, f.text, f.answer, f.context, f.at, f.score, f.source, f.state, \
         f.updated FROM facts_items f JOIN resources r ON r.id = f.resource_id WHERE (f.updated, f.id) > (?, ?) \
         ORDER BY f.updated, f.id LIMIT ?",
        &[Py::Float(a), i(b), i(BATCH)],
    )?;
    let Some(last) = rows.last() else {
        return Ok(false);
    };
    let to = (
        store::number(at(last, "updated")).unwrap_or(a),
        int_of(at(last, "id")).unwrap_or(b),
    );
    let mut groups = HashMap::new();
    for r in &rows {
        let id = int_of(at(r, "id")).unwrap_or(0);
        let src = format!("fact/{id}");
        let resource = int_of(at(r, "resource_id")).unwrap_or(0);
        let state = at(r, "state").to_str();
        let kept = db.first(
            "SELECT 1 FROM confirm_finds WHERE resource_id = ? AND src = ? AND state = 'no'",
            &[i(resource), t(&src)],
        )?;
        // (one taken out because of an answer here stays listed, so Undo finds it)
        if state == "removed" && kept.is_some() {
            continue;
        }
        db.execute(
            "DELETE FROM confirm_finds WHERE resource_id = ? AND src = ?",
            &[i(resource), t(&src)],
        )?;
        // what the person wrote or changed themselves needs no asking
        if state != "auto" {
            continue;
        }
        let text = at(r, "text").to_str();
        let answer = at(r, "answer").str_value().unwrap_or("").to_string();
        let question = at(r, "kind").str_value() == Some("question");
        let at_ = store::number(at(r, "at"));
        let recording = int_of(at(r, "media_id")).is_some();
        let words = if question {
            format!("{text}\n{answer}")
        } else {
            text.clone()
        };
        let Some((topic, concept)) =
            concepts::of(if question { "questions" } else { "facts" }, &words)
        else {
            continue;
        };
        put(
            db,
            &mut groups,
            &New {
                topic,
                concept,
                who: String::new(),
                resource,
                derivative: None,
                item: None,
                src,
                node: "facts".into(),
                label: words,
                kind: "text",
                conf: store::number(at(r, "score")),
                sure: concepts::sure(store::number(at(r, "score")).map(|s| s.max(0.5)), 0.5)
                    .unwrap_or(0.5),
                t0: at_.filter(|_| recording),
                t1: None,
                page: at_.filter(|_| !recording).map(|p| p as i64),
                r#box: None,
                frame: None,
                text: at(r, "context").str_value().map(str::to_string),
            },
        )?;
    }
    set_mark(db, FACTS, to.0, to.1, "")?;
    Ok(rows.len() as i64 == BATCH)
}
