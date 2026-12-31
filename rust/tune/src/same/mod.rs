//! "Same or not?" (ADR-082): the owner judges two faces, two voices or two pictures side by side, one key each, and
//! the answers teach Fusion what "the same" means to them.
//!
//! - **Pairs** are picked from the prints Fusion already has (face prints, the recordings' speakers, picture
//!   vectors), scored through the adapter in use: the ones it is least sure of, the near ones that belong to two
//!   different people (hard negatives), the nearest, and a few at random. Two faces of one picture are never asked
//!   about (they are never one person).
//! - **Answers** (same, not the same, skip; undo) are kept in the catalogue (`same_pairs`, `same_labels`), and put
//!   in a dataset of the owner's (`same-faces`, `same-voices`, `same-pictures`) as kept rows, split by anchor.
//!   What the person says about voices and faces on Review and in the games counts too ([`take_in`]).
//! - **Training** makes a linear adapter on the model's own prints ([`crate::train`], as for search by meaning), with
//!   the names the owner gave as free labels (weight 0.3), judged on answers it never saw ([`crate::eval`]).
//! - **Using it** ([`view`]) makes faces, voices and pictures compare their prints through it
//!   (`fusion_reads::rag::viewed`); the stored prints never change, so the model as it was is one switch away. Faces
//!   are grouped again after a switch (the page calls `POST /api/faces/regroup`).
//!
//! Nothing here judges a trait of a person: only whether two prints are the same person (faces, voices) or the same
//! kind of picture.

pub mod api;
mod confirmed;
pub mod view;

use std::collections::{HashMap, HashSet};
use std::path::Path;

use fusion_catalogue::Store;
use fusion_catalogue::sql::Row;
use fusion_config::{PyError, Result};
use pycompat::Py;
use serde_json::{Value, json};

pub use confirmed::take_in;

use crate::eval;
use crate::schema;
use crate::store::{blob, in_txn, lookup_error, now, unblob, value_error};
use crate::train::{self, Example, Options};

/// The fewest answers of the owner's to train on (same and not the same, each), and same pairs held out.
pub const MIN_EACH: usize = crate::fit::MIN_EACH;
pub const MIN_HELD: usize = crate::fit::MIN_HELD;
/// How much a free label (a name the owner gave) counts, against an answer.
pub const FREE_WEIGHT: f32 = 0.3;
/// The most prints looked at when picking pairs (a random sample beyond).
pub const MOST_ITEMS: usize = 4000;

/// What is judged.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    Face,
    Voice,
    Picture,
}

impl Kind {
    pub const ALL: [Kind; 3] = [Kind::Face, Kind::Voice, Kind::Picture];

    pub fn parse(s: &str) -> Option<Kind> {
        match s.trim().to_ascii_lowercase().as_str() {
            "face" | "faces" => Some(Kind::Face),
            "voice" | "voices" | "speaker" | "speakers" => Some(Kind::Voice),
            "picture" | "pictures" | "image" | "images" => Some(Kind::Picture),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Kind::Face => "face",
            Kind::Voice => "voice",
            Kind::Picture => "picture",
        }
    }

    /// A side's reference: `f<face print>`, `s<speaker>`, `p<picture vector>`.
    pub fn prefix(self) -> &'static str {
        match self {
            Kind::Face => "f",
            Kind::Voice => "s",
            Kind::Picture => "p",
        }
    }

    /// The dataset the answers go in.
    pub fn dataset(self) -> &'static str {
        match self {
            Kind::Face => "same-faces",
            Kind::Voice => "same-voices",
            Kind::Picture => "same-pictures",
        }
    }

    pub fn question(self) -> &'static str {
        match self {
            Kind::Face => "Same person?",
            Kind::Voice => "Same voice?",
            Kind::Picture => "Same kind of picture?",
        }
    }

    /// Where "the same" starts on the model as it is (cosine), until answers say otherwise.
    pub fn threshold(self) -> f32 {
        match self {
            Kind::Face => 0.40,
            Kind::Voice => 0.60,
            Kind::Picture => 0.80,
        }
    }

    fn of_ref(r: &str) -> Option<(Kind, i64)> {
        let (k, id) = r.split_at_checked(1)?;
        let kind = Kind::ALL.into_iter().find(|x| x.prefix() == k)?;
        Some((kind, id.parse().ok()?))
    }
}

/// An answer: the same, not the same, or skipped (asked, not counted).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    Same,
    NotSame,
    Skip,
}

impl Answer {
    pub fn parse(s: &str) -> Option<Answer> {
        match s
            .trim()
            .to_ascii_lowercase()
            .replace([' ', '-'], "_")
            .as_str()
        {
            "same" | "yes" | "similar" | "1" | "true" => Some(Answer::Same),
            "not_same" | "different" | "no" | "not_similar" | "0" | "false" => {
                Some(Answer::NotSame)
            }
            "skip" | "skipped" | "unsure" => Some(Answer::Skip),
            _ => None,
        }
    }

    pub fn code(self) -> i64 {
        match self {
            Answer::Same => 1,
            Answer::NotSame => 0,
            Answer::Skip => -1,
        }
    }

    pub fn name_of(code: i64) -> &'static str {
        match code {
            1 => "same",
            0 => "not_same",
            _ => "skip",
        }
    }
}

// ------------------------------------------------------------------------------------------------ rows

fn at<'a>(r: &'a Row, name: &str) -> &'a Py {
    r.names
        .iter()
        .position(|n| n == name)
        .and_then(|i| r.values.get(i))
        .unwrap_or(&Py::None)
}

fn int_of(v: &Py) -> Option<i64> {
    fusion_catalogue::store::as_i64(v)
}

fn str_of(v: &Py) -> String {
    match v {
        Py::None => String::new(),
        Py::Str(s) => s.clone(),
        other => other.to_str(),
    }
}

fn float_of(v: &Py) -> Option<f64> {
    match v {
        Py::None => None,
        other => fusion_catalogue::vec::number(other).ok(),
    }
}

fn i(v: i64) -> Py {
    Py::Int(v.into())
}

fn t(s: &str) -> Py {
    Py::Str(s.to_string())
}

fn all(st: &Store, sql: &str, args: &[Py]) -> Result<Vec<Row>> {
    st.with(|db| db.all(sql, args))
}

fn first(st: &Store, sql: &str, args: &[Py]) -> Result<Option<Row>> {
    st.with(|db| db.first(sql, args))
}

/// Whether a table is there (creates nothing).
pub fn has_table(st: &Store, name: &str) -> Result<bool> {
    Ok(first(
        st,
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?",
        &[t(name)],
    )?
    .is_some())
}

fn unit(mut v: Vec<f32>) -> Vec<f32> {
    let n = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if n > 0.0 {
        v.iter_mut().for_each(|x| *x /= n);
    }
    v
}

fn f32s(v: &Py) -> Vec<f32> {
    match v {
        Py::Bytes(b) => unblob(b),
        _ => Vec::new(),
    }
}

// ------------------------------------------------------------------------------------------------ the prints

/// A print that can be one side of a pair.
#[derive(Debug, Clone)]
pub struct Item {
    /// `f12`, `s3`, `p40`.
    pub key: String,
    /// Unit length, of the base model.
    pub vec: Vec<f32>,
    /// The person Fusion or the owner put it with (faces, voices).
    pub person: Option<i64>,
    /// The owner named it themselves (a free label), not Fusion.
    pub named: bool,
    /// What it is part of: its picture (faces, pictures) or recording (voices); faces of one picture are never asked
    /// about together.
    pub group: i64,
}

/// The base model whose prints the kind has most of ("" with none), and those prints (a random sample past
/// [`MOST_ITEMS`]).
pub fn items(st: &Store, kind: Kind, rng: &mut fastrand::Rng) -> Result<(String, Vec<Item>)> {
    let (table, model_col) = match kind {
        Kind::Face => ("face_prints", "model"),
        Kind::Voice => ("speakers", "COALESCE(model, '')"),
        Kind::Picture => ("picture_vectors", "model"),
    };
    if !has_table(st, table)? {
        return Ok((String::new(), Vec::new()));
    }
    let extra = if kind == Kind::Voice {
        " WHERE centroid IS NOT NULL"
    } else {
        ""
    };
    let Some(m) = first(
        st,
        &format!(
            "SELECT {model_col} AS m, COUNT(*) AS n FROM {table}{extra} GROUP BY 1 ORDER BY 2 DESC, 1 LIMIT 1"
        ),
        &[],
    )?
    else {
        return Ok((String::new(), Vec::new()));
    };
    let model = str_of(at(&m, "m"));
    let rows = match kind {
        Kind::Face => all(
            st,
            "SELECT id, resource_id AS grp, emb, voice_id, how FROM face_prints WHERE model = ?",
            &[t(&model)],
        )?,
        Kind::Voice => all(
            st,
            "SELECT sp.id, sp.media_id AS grp, sp.centroid AS emb, sp.voice_id, \
             CASE WHEN sp.voice_id IS NOT NULL AND COALESCE(v.auto, 0) = 0 THEN 'named' END AS how \
             FROM speakers sp LEFT JOIN voices v ON v.id = sp.voice_id \
             WHERE sp.centroid IS NOT NULL AND COALESCE(sp.model, '') = ?",
            &[t(&model)],
        )?,
        Kind::Picture => all(
            st,
            "SELECT id, resource_id AS grp, emb, NULL AS voice_id, NULL AS how FROM picture_vectors WHERE model = ?",
            &[t(&model)],
        )?,
    };
    let mut out: Vec<Item> = rows
        .iter()
        .filter_map(|r| {
            let id = int_of(at(r, "id"))?;
            let raw = match kind {
                // the recordings' voiceprints are float16, as the catalogue keeps them
                Kind::Voice => fusion_catalogue::vec::vec(at(r, "emb")).ok()?,
                _ => f32s(at(r, "emb")),
            };
            if raw.is_empty() {
                return None;
            }
            Some(Item {
                key: format!("{}{id}", kind.prefix()),
                vec: unit(raw),
                person: int_of(at(r, "voice_id")),
                named: str_of(at(r, "how")) == "named",
                group: int_of(at(r, "grp")).unwrap_or(-id),
            })
        })
        .collect();
    let dim = out.first().map_or(0, |x| x.vec.len());
    out.retain(|x| x.vec.len() == dim);
    if out.len() > MOST_ITEMS {
        rng.shuffle(&mut out);
        out.truncate(MOST_ITEMS);
    }
    Ok((model, out))
}

/// Why a pair was asked about.
pub const WHYS: [&str; 4] = ["uncertain", "hard", "near", "random"];

/// A pair to ask about: the two items (indices), the score through the adapter in use, why.
#[derive(Debug, Clone, PartialEq)]
pub struct Picked {
    pub a: usize,
    pub b: usize,
    pub score: f32,
    pub why: &'static str,
}

pub fn pair_key(kind: Kind, a: &str, b: &str) -> String {
    let (x, y) = if a <= b { (a, b) } else { (b, a) };
    format!("{}:{x}|{y}", kind.name())
}

fn dot(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

/// Up to `n` pairs not asked about before: of every ten, four the model is least sure of (closest to `threshold`),
/// three hard negatives (near, but Fusion or the owner put them with two different people; the nearest when there
/// are none), two nearest, one at random. `seen` are the vectors as they are compared now (through the adapter in
/// use). Two items of one picture are never paired for faces, nor frames of one video for pictures.
pub fn pick(
    kind: Kind,
    items: &[Item],
    seen: &[Vec<f32>],
    asked: &HashSet<String>,
    n: usize,
    threshold: f32,
    rng: &mut fastrand::Rng,
) -> Vec<Picked> {
    let mut out: Vec<Picked> = Vec::new();
    if items.len() < 2 || n == 0 {
        return out;
    }
    let mut taken: HashSet<String> = asked.clone();
    let mut anchors: Vec<usize> = (0..items.len()).collect();
    rng.shuffle(&mut anchors);
    let apart =
        |a: usize, b: usize| a != b && (kind == Kind::Voice || items[a].group != items[b].group);
    // round the anchors until there are `n`, or a whole round finds nothing new
    let mut idle = 0usize;
    for &a in anchors.iter().cycle() {
        if out.len() >= n || idle > items.len() {
            break;
        }
        idle += 1;
        let mut near: Vec<(f32, usize)> = (0..items.len())
            .filter(|&b| apart(a, b))
            .filter(|&b| !taken.contains(&pair_key(kind, &items[a].key, &items[b].key)))
            .map(|b| (dot(&seen[a], &seen[b]), b))
            .collect();
        if near.is_empty() {
            continue;
        }
        near.sort_by(|x, y| y.0.total_cmp(&x.0));
        let top = &near[..near.len().min(10)];
        let slot = out.len() % 10;
        let extra: Vec<usize> = (0..20).map(|_| rng.usize(..near.len())).collect();
        let any = near[rng.usize(..near.len())];
        let uncertain = || {
            // the top ten and a few at random, the closest to the line
            top.iter()
                .copied()
                .chain(extra.iter().map(|&k| near[k]))
                .min_by(|x, y| (x.0 - threshold).abs().total_cmp(&(y.0 - threshold).abs()))
        };
        let (got, why) = match slot {
            0..=3 => (uncertain(), "uncertain"),
            4..=6 => match top.iter().find(|(_, b)| {
                matches!((items[a].person, items[*b].person), (Some(x), Some(y)) if x != y)
            }) {
                Some(x) => (Some(*x), "hard"),
                None => (top.first().copied(), "near"),
            },
            7 | 8 => (top.first().copied(), "near"),
            _ => (Some(any), "random"),
        };
        if let Some((score, b)) = got {
            taken.insert(pair_key(kind, &items[a].key, &items[b].key));
            out.push(Picked { a, b, score, why });
            idle = 0;
        }
    }
    out
}

/// Free labels from what the owner already said: two prints they named as one person are the same, two they named
/// as two people are not; two faces of one picture are not one person. At most `most`, weighted [`FREE_WEIGHT`].
pub fn free(kind: Kind, items: &[Item], most: usize, rng: &mut fastrand::Rng) -> Vec<Example> {
    let mut out = Vec::new();
    if kind == Kind::Picture {
        return out;
    }
    let ex = |a: &Item, b: &Item, same: bool| Example {
        a: a.vec.clone(),
        b: b.vec.clone(),
        similar: same,
        weight: FREE_WEIGHT,
        a_key: a.key.clone(),
        b_key: b.key.clone(),
    };
    let mut by_person: HashMap<i64, Vec<&Item>> = HashMap::new();
    for x in items.iter().filter(|x| x.named) {
        if let Some(p) = x.person {
            by_person.entry(p).or_default().push(x);
        }
    }
    let mut people: Vec<i64> = by_person.keys().copied().collect();
    people.sort_unstable();
    for p in &people {
        let xs = &by_person[p];
        for w in xs.windows(2).take(20) {
            out.push(ex(w[0], w[1], true));
        }
        if people.len() > 1 {
            for x in xs.iter().take(20) {
                let other = people[rng.usize(..people.len())];
                if other != *p
                    && let Some(y) = by_person[&other].get(rng.usize(..by_person[&other].len()))
                {
                    out.push(ex(x, y, false));
                }
            }
        }
    }
    if kind == Kind::Face {
        let mut by_picture: HashMap<i64, Vec<&Item>> = HashMap::new();
        for x in items {
            by_picture.entry(x.group).or_default().push(x);
        }
        let mut groups: Vec<_> = by_picture.into_values().filter(|v| v.len() > 1).collect();
        groups.sort_by_key(|v| v[0].key.clone());
        for g in groups.iter().take(200) {
            out.push(ex(g[0], g[1], false));
        }
    }
    rng.shuffle(&mut out);
    out.truncate(most);
    out
}

// ------------------------------------------------------------------------------------------------ the catalogue

/// The pairs picked, put in: their ids.
pub fn put_picked(
    st: &Store,
    kind: Kind,
    model: &str,
    adapter: &str,
    items: &[Item],
    picked: &[Picked],
) -> Result<Vec<i64>> {
    schema::ensure(st)?;
    in_txn(st, |db| {
        let mut ids = Vec::new();
        for p in picked {
            let (a, b) = (&items[p.a], &items[p.b]);
            let key = pair_key(kind, &a.key, &b.key);
            db.execute(
                "INSERT INTO same_pairs(kind, pair_key, a_ref, b_ref, model, a_vec, b_vec, score, adapter, why, created) \
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) ON CONFLICT(pair_key) DO NOTHING",
                &[
                    t(kind.name()),
                    t(&key),
                    t(&a.key),
                    t(&b.key),
                    t(model),
                    Py::Bytes(blob(&a.vec)),
                    Py::Bytes(blob(&b.vec)),
                    Py::Float(f64::from(p.score)),
                    t(adapter),
                    t(p.why),
                    Py::Float(now()),
                ],
            )?;
            if let Some(r) = db.first("SELECT id FROM same_pairs WHERE pair_key = ?", &[t(&key)])?
                && let Some(id) = r.values.first().and_then(int_of)
            {
                ids.push(id);
            }
        }
        Ok(ids)
    })
}

/// Every pair key asked about for a kind.
pub fn asked(st: &Store, kind: Kind) -> Result<HashSet<String>> {
    if !schema::here(st)? || !has_table(st, "same_pairs")? {
        return Ok(HashSet::new());
    }
    Ok(all(
        st,
        "SELECT pair_key FROM same_pairs WHERE kind = ?",
        &[t(kind.name())],
    )?
    .iter()
    .map(|r| str_of(at(r, "pair_key")))
    .collect())
}

fn here(st: &Store) -> Result<bool> {
    Ok(schema::here(st)? && has_table(st, "same_pairs")?)
}

/// The pairs waiting for an answer (oldest first), or answered (newest first).
pub fn pairs(st: &Store, kind: Kind, answered: bool, limit: i64) -> Result<Vec<Value>> {
    if !here(st)? {
        return Ok(Vec::new());
    }
    let (cond, order) = if answered {
        ("l.pair_id IS NOT NULL", "l.at DESC")
    } else {
        ("l.pair_id IS NULL", "p.id")
    };
    let rows = all(
        st,
        &format!(
            "SELECT p.id, p.a_ref, p.b_ref, p.why, p.score, p.adapter, l.label, l.via, l.at FROM same_pairs p \
             LEFT JOIN same_labels l ON l.pair_id = p.id WHERE p.kind = ? AND {cond} ORDER BY {order} LIMIT ?"
        ),
        &[t(kind.name()), i(limit.clamp(1, 500))],
    )?;
    rows.iter()
        .map(|r| {
            let a = str_of(at(r, "a_ref"));
            let b = str_of(at(r, "b_ref"));
            Ok(json!({
                "id": int_of(at(r, "id")),
                "kind": kind.name(),
                "question": kind.question(),
                "a": side(st, &a)?,
                "b": side(st, &b)?,
                "why": str_of(at(r, "why")),
                "score": float_of(at(r, "score")).map(|s| (s * 1000.0).round() / 1000.0),
                "adapter": str_of(at(r, "adapter")),
                "answer": int_of(at(r, "label")).map(Answer::name_of),
                "via": match at(r, "via") { Py::None => Value::Null, v => Value::String(str_of(v)) },
            }))
        })
        .collect()
}

/// What a side shows: a face's crop, a voice's clip (its speaker's longest turn, 8 seconds at most), a picture or a
/// video's frame; the file it is in. Never the person's name: the owner judges blind. `gone` once it was forgotten.
pub fn side(st: &Store, r: &str) -> Result<Value> {
    let Some((kind, id)) = Kind::of_ref(r) else {
        return Ok(json!({"ref": r, "gone": true}));
    };
    let row = match kind {
        Kind::Face if has_table(st, "face_prints")? => first(
            st,
            "SELECT fp.resource_id, fp.derivative_id, COALESCE(r.title, r.name) AS title FROM face_prints fp \
             LEFT JOIN resources r ON r.id = fp.resource_id WHERE fp.id = ?",
            &[i(id)],
        )?,
        Kind::Voice => first(
            st,
            "SELECT sp.media_id, sp.label, sp.seconds, COALESCE(m.title, m.name) AS title, \
             (SELECT t0 FROM turns WHERE media_id = sp.media_id AND label = sp.label ORDER BY t1 - t0 DESC LIMIT 1) AS t0, \
             (SELECT t1 FROM turns WHERE media_id = sp.media_id AND label = sp.label ORDER BY t1 - t0 DESC LIMIT 1) AS t1 \
             FROM speakers sp LEFT JOIN media m ON m.id = sp.media_id WHERE sp.id = ?",
            &[i(id)],
        )?,
        Kind::Picture if has_table(st, "picture_vectors")? => first(
            st,
            "SELECT pv.resource_id, pv.key, COALESCE(r.title, r.name) AS title, \
             (SELECT d.id FROM derivatives d WHERE d.resource_id = pv.resource_id AND d.kind = 'keyframe' \
              AND d.key = pv.key AND pv.key != '' ORDER BY d.id DESC LIMIT 1) AS frame, \
             (SELECT d.t0 FROM derivatives d WHERE d.resource_id = pv.resource_id AND d.kind = 'keyframe' \
              AND d.key = pv.key AND pv.key != '' ORDER BY d.id DESC LIMIT 1) AS t \
             FROM picture_vectors pv LEFT JOIN resources r ON r.id = pv.resource_id WHERE pv.id = ?",
            &[i(id)],
        )?,
        _ => None,
    };
    let Some(row) = row else {
        return Ok(json!({"ref": r, "gone": true}));
    };
    let title = str_of(at(&row, "title"));
    Ok(match kind {
        Kind::Face => {
            let rid = int_of(at(&row, "resource_id")).unwrap_or(0);
            json!({
                "ref": r,
                "resource": format!("x{rid}"),
                "title": title,
                "image": int_of(at(&row, "derivative_id")).map(|d| format!("/api/resources/x{rid}/derivatives/{d}/file")),
                "open": format!("/resource/x{rid}"),
            })
        }
        Kind::Voice => {
            let mid = int_of(at(&row, "media_id")).unwrap_or(0);
            let t0 = float_of(at(&row, "t0")).unwrap_or(0.0);
            let t1 = float_of(at(&row, "t1")).map_or(t0 + 8.0, |x| x.min(t0 + 8.0));
            json!({
                "ref": r,
                "recording": format!("m{mid}"),
                "title": title,
                "speaker": str_of(at(&row, "label")),
                "seconds": float_of(at(&row, "seconds")),
                "audio": format!("/media/{mid}"),
                "t0": t0,
                "t1": t1,
                "open": format!("/file/{mid}?t={}", t0.floor()),
            })
        }
        Kind::Picture => {
            let rid = int_of(at(&row, "resource_id")).unwrap_or(0);
            let frame = int_of(at(&row, "frame"));
            json!({
                "ref": r,
                "resource": format!("x{rid}"),
                "title": title,
                "image": frame.map_or_else(|| format!("/api/resources/x{rid}/file"), |d| format!("/api/resources/x{rid}/derivatives/{d}/file")),
                "t": float_of(at(&row, "t")),
                "open": format!("/resource/x{rid}"),
            })
        }
    })
}

/// An answer given (`None`: taken back, the pair waits again): the pair's kind.
pub fn answer(st: &Store, id: i64, a: Option<Answer>, via: &str) -> Result<Kind> {
    if !here(st)? {
        return Err(lookup_error(format!("there's no pair {id}")));
    }
    let row = first(st, "SELECT kind FROM same_pairs WHERE id = ?", &[i(id)])?
        .ok_or_else(|| lookup_error(format!("there's no pair {id}")))?;
    let kind = Kind::parse(&str_of(at(&row, "kind")))
        .ok_or_else(|| value_error(format!("pair {id} is of a kind this Fusion doesn't know")))?;
    in_txn(st, |db| {
        match a {
            Some(a) => db.execute(
                "INSERT INTO same_labels(pair_id, label, by, via, at) VALUES (?, ?, 'owner', ?, ?) \
                 ON CONFLICT(pair_id) DO UPDATE SET label = excluded.label, via = excluded.via, at = excluded.at",
                &[i(id), i(a.code()), t(via), Py::Float(now())],
            )?,
            None => db.execute("DELETE FROM same_labels WHERE pair_id = ?", &[i(id)])?,
        };
        Ok(())
    })?;
    Ok(kind)
}

/// How many pairs and answers a kind has.
pub fn counts(st: &Store, kind: Kind) -> Result<Value> {
    take_in(st, kind)?;
    if !here(st)? {
        return Ok(json!({"pairs": 0, "waiting": 0, "same": 0, "not_same": 0, "skipped": 0}));
    }
    let r = first(
        st,
        "SELECT COUNT(*) AS pairs, SUM(l.pair_id IS NULL) AS waiting, SUM(l.label = 1) AS same, \
         SUM(l.label = 0) AS not_same, SUM(l.label = -1) AS skipped FROM same_pairs p \
         LEFT JOIN same_labels l ON l.pair_id = p.id WHERE p.kind = ?",
        &[t(kind.name())],
    )?;
    let g = |k: &str| r.as_ref().and_then(|r| int_of(at(r, k))).unwrap_or(0);
    Ok(json!({
        "pairs": g("pairs"), "waiting": g("waiting"), "same": g("same"), "not_same": g("not_same"),
        "skipped": g("skipped"),
    }))
}

/// An answered pair, as training and the dataset use it.
#[derive(Debug, Clone)]
pub struct Answered {
    pub id: i64,
    pub a_ref: String,
    pub b_ref: String,
    pub model: String,
    pub a_vec: Vec<f32>,
    pub b_vec: Vec<f32>,
    pub same: bool,
    pub why: String,
}

/// The owner's answers for a kind (skips left out), oldest first.
pub fn answered(st: &Store, kind: Kind) -> Result<Vec<Answered>> {
    take_in(st, kind)?;
    if !here(st)? {
        return Ok(Vec::new());
    }
    Ok(all(
        st,
        "SELECT p.id, p.a_ref, p.b_ref, p.model, p.a_vec, p.b_vec, p.why, l.label FROM same_pairs p \
         JOIN same_labels l ON l.pair_id = p.id WHERE p.kind = ? AND l.label IN (0, 1) ORDER BY p.id",
        &[t(kind.name())],
    )?
    .iter()
    .map(|r| Answered {
        id: int_of(at(r, "id")).unwrap_or(0),
        a_ref: str_of(at(r, "a_ref")),
        b_ref: str_of(at(r, "b_ref")),
        model: str_of(at(r, "model")),
        a_vec: f32s(at(r, "a_vec")),
        b_vec: f32s(at(r, "b_vec")),
        same: int_of(at(r, "label")) == Some(1),
        why: str_of(at(r, "why")),
    })
    .collect())
}

/// The adapters trained for a kind (all kinds with None), newest first.
pub fn adapters(st: &Store, kind: Option<Kind>) -> Result<Vec<Value>> {
    if !schema::here(st)? || !has_table(st, "same_adapters")? {
        return Ok(Vec::new());
    }
    let rows = all(
        st,
        "SELECT name, kind, base, dim, answers, report, created FROM same_adapters \
         WHERE ? = '' OR kind = ? ORDER BY id DESC",
        &[
            t(kind.map_or("", Kind::name)),
            t(kind.map_or("", Kind::name)),
        ],
    )?;
    Ok(rows
        .iter()
        .map(|r| {
            let parse =
                |k: &str| serde_json::from_str::<Value>(&str_of(at(r, k))).unwrap_or(Value::Null);
            json!({
                "name": str_of(at(r, "name")),
                "kind": str_of(at(r, "kind")),
                "base": str_of(at(r, "base")),
                "dim": int_of(at(r, "dim")),
                "answers": parse("answers"),
                "report": parse("report"),
                "created": float_of(at(r, "created")),
            })
        })
        .collect())
}

/// One adapter's kind and base, if there is one by that name.
pub fn adapter(st: &Store, name: &str) -> Result<Option<(Kind, String)>> {
    if !schema::here(st)? || !has_table(st, "same_adapters")? {
        return Ok(None);
    }
    Ok(first(
        st,
        "SELECT kind, base FROM same_adapters WHERE name = ?",
        &[t(name)],
    )?
    .and_then(|r| {
        Some((
            Kind::parse(&str_of(at(&r, "kind")))?,
            str_of(at(&r, "base")),
        ))
    }))
}

/// The first free name `<kind>s-<n>` (not taken by any adapter, search's included).
pub fn next_name(st: &Store, home: &Path, kind: Kind) -> Result<String> {
    for n in 1..10_000 {
        let name = format!("{}s-{n}", kind.name());
        if adapter(st, &name)?.is_none()
            && crate::store::adapter(st, &name)?.is_none()
            && !crate::adapter::folder(home, &name).exists()
        {
            return Ok(name);
        }
    }
    Err(value_error("no free adapter name: delete a few"))
}

pub fn forget_adapter(st: &Store, name: &str) -> Result<()> {
    in_txn(st, |db| {
        db.execute("DELETE FROM same_adapters WHERE name = ?", &[t(name)])?;
        Ok(())
    })
}

// ------------------------------------------------------------------------------------------------ training

/// The threshold to pick "uncertain" pairs by: halfway between the mean scores of the answered same and not-same
/// pairs (through the adapter in use), the kind's default until there are three of each.
pub fn threshold(st: &Store, kind: Kind, base: &str) -> Result<f32> {
    let w = fusion_reads::rag::view(base);
    let seen = |v: &[f32]| match &w {
        Some(a) => a.apply(v).unwrap_or_else(|| v.to_vec()),
        None => v.to_vec(),
    };
    let (mut yes, mut no) = (Vec::new(), Vec::new());
    for a in answered(st, kind)?.iter().filter(|a| a.model == base) {
        let s = dot(&seen(&a.a_vec), &seen(&a.b_vec));
        if a.same {
            yes.push(s);
        } else {
            no.push(s);
        }
    }
    if yes.len() < 3 || no.len() < 3 {
        return Ok(kind.threshold());
    }
    let mean = |v: &[f32]| v.iter().sum::<f32>() / v.len() as f32;
    Ok(f32::midpoint(mean(&yes), mean(&no)))
}

fn not_enough(yes: usize, no: usize, held: usize) -> String {
    format!(
        "not enough answers to train yet: {yes} the same and {no} not the same to learn from (at least {MIN_EACH} of \
         each), {held} the same kept aside to judge it by (at least {MIN_HELD}); answer a few more pairs"
    )
}

/// An adapter trained for `kind` from the owner's answers (and the names they gave), judged on answers it never saw,
/// saved, recorded and its answers put in the kind's dataset. Nothing switches: the owner picks it with
/// [`view::switch`].
pub fn fit(
    st: &Store,
    home: &Path,
    kind: Kind,
    name: Option<&str>,
    opts: &Options,
) -> Result<Value> {
    fit_against(st, home, kind, name, opts, false, None)
}

/// [`fit`], and the adapter in use now (`current`, when it is for the same base model) judged on the same held-out
/// answers, as `current: {name, side}` (the learning loop, ADR-102: a new adapter is compared with what is in use,
/// not only with the model as it was). With `made`, faces too few answers are there for are taught from the ones the
/// person named, and judged by named ones in other pictures (ADR-184).
pub fn fit_against(
    st: &Store,
    home: &Path,
    kind: Kind,
    name: Option<&str>,
    opts: &Options,
    made: bool,
    current: Option<(&str, &fusion_reads::rag::Adapter)>,
) -> Result<Value> {
    let name = match name {
        Some(n) => n.to_string(),
        None => next_name(st, home, kind)?,
    };
    crate::store::check_name(&name)?;
    if adapter(st, &name)?.is_some()
        || crate::store::adapter(st, &name)?.is_some()
        || crate::adapter::folder(home, &name).exists()
    {
        return Err(PyError::new(
            "FileExistsError",
            format!("there's already an adapter called {name}"),
        ));
    }
    let mut rng = fastrand::Rng::with_seed(0x5a3e);
    let (base, items) = items(st, kind, &mut rng)?;
    let dim = items.first().map_or(0, |x| x.vec.len());
    let all_answers = answered(st, kind)?;
    let usable: Vec<&Answered> = all_answers
        .iter()
        .filter(|a| a.model == base && a.a_vec.len() == dim && a.b_vec.len() == dim && dim > 0)
        .collect();
    let example = |a: &Answered| Example {
        a: a.a_vec.clone(),
        b: a.b_vec.clone(),
        similar: a.same,
        weight: 1.0,
        a_key: a.a_ref.clone(),
        b_key: a.b_ref.clone(),
    };
    let (mut tr, mut va, mut te) = (Vec::new(), Vec::new(), Vec::new());
    for a in &usable {
        match crate::store::split_of(&a.a_ref) {
            "test" => te.push(example(a)),
            "val" => va.push(example(a)),
            _ => tr.push(example(a)),
        }
    }
    let yes = tr.iter().filter(|e| e.similar).count();
    let no = tr.len() - yes;
    let held = te.iter().filter(|e| e.similar).count();
    let mut named_ones = false;
    let mut n_free = 0;
    if yes < MIN_EACH || no < MIN_EACH || held < MIN_HELD {
        let Some(parts) = (made && kind == Kind::Face)
            .then(|| crate::learn::made::faces(&items))
            .flatten()
        else {
            return Err(value_error(not_enough(yes, no, held)));
        };
        named_ones = true;
        // the few answers there are still count, all of them to learn from
        let few: Vec<Example> = tr.into_iter().chain(va).chain(te).collect();
        (tr, va, te) = parts;
        let judged: HashSet<&str> = te
            .iter()
            .flat_map(|e| [e.a_key.as_str(), e.b_key.as_str()])
            .collect();
        tr.extend(
            few.into_iter().filter(|e| {
                !judged.contains(e.a_key.as_str()) && !judged.contains(e.b_key.as_str())
            }),
        );
    } else {
        let free: Vec<Example> = free(kind, &items, 2000, &mut rng)
            .into_iter()
            .filter(|e| crate::store::split_of(&e.a_key) == "train")
            .collect();
        n_free = free.len();
        tr.extend(free);
    }
    let named: HashSet<&str> = usable
        .iter()
        .flat_map(|a| [a.a_ref.as_str(), a.b_ref.as_str()])
        .collect();
    let distractors: Vec<Vec<f32>> = items
        .iter()
        .filter(|x| !named.contains(x.key.as_str()) && !(named_ones && x.named))
        .take(500)
        .map(|x| x.vec.clone())
        .collect();
    let (n, d) = (tr.len() as u64, dim as u64);
    let need = (4 * n * d + 4 * n * n + 8 * d * d) * 4 + 64 * fusion_memory::MIB;
    let _room = fusion_memory::admit(
        "training the same-or-not adapter",
        need,
        std::time::Duration::from_secs(5 * 60),
    )
    .map_err(|e| value_error(e.to_string()))?;
    let trained = train::train(dim, &tr, &va, opts).map_err(value_error)?;
    let report = eval::report(&trained.weight, dim, &te, &distractors);
    let current = current.filter(|(_, a)| a.dim == dim && a.weight.len() == dim * dim);
    let sure = eval::sure_pairs(
        current.map(|(_, a)| a.weight.as_slice()),
        Some(&trained.weight),
        dim,
        &te,
    );
    let now_in_use = current.map(
        |(n, a)| json!({"name": n, "side": eval::side(Some(&a.weight), dim, &te, &distractors)}),
    );
    let answers = json!({
        "train": tr.len() - n_free, "val": va.len(), "test": te.len(), "free": n_free,
        "distractors": distractors.len(), "other_model": all_answers.len() - usable.len(),
        "from": if named_ones { "named" } else { "answers" },
    });
    let about = json!({
        "kind": kind.name(),
        "answers": answers,
        "report": report,
        "training": {"steps": trained.steps, "best_step": trained.best_step, "first_loss": trained.first_loss,
                     "last_loss": trained.last_loss},
    });
    let path = crate::adapter::save(home, &name, &base, dim, &trained.weight, &about)?;
    schema::ensure(st)?;
    in_txn(st, |db| {
        db.execute(
            "INSERT INTO same_adapters(name, kind, base, dim, path, answers, report, created) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
            &[
                t(&name),
                t(kind.name()),
                t(&base),
                i(dim as i64),
                t(&path.to_string_lossy()),
                t(&answers.to_string()),
                t(&json!(report).to_string()),
                Py::Float(now()),
            ],
        )?;
        Ok(())
    })?;
    let dataset = to_dataset(st, kind)?;
    Ok(json!({
        "name": name,
        "kind": kind.name(),
        "base": base,
        "dim": dim,
        "answers": answers,
        "report": report,
        "steps": trained.steps,
        "best_step": trained.best_step,
        "dataset": dataset,
        "current": now_in_use,
        "sure": sure,
    }))
}

// ------------------------------------------------------------------------------------------------ the dataset

/// The resource a side belongs to (a face's or picture's file; a voice's recording, when the recording is a
/// resource too), and its recording.
fn resource_of(st: &Store, r: &str) -> Result<(Option<i64>, Option<i64>)> {
    let Some((kind, id)) = Kind::of_ref(r) else {
        return Ok((None, None));
    };
    let row = match kind {
        Kind::Face if has_table(st, "face_prints")? => first(
            st,
            "SELECT resource_id, NULL AS media_id FROM face_prints WHERE id = ?",
            &[i(id)],
        )?,
        Kind::Picture if has_table(st, "picture_vectors")? => first(
            st,
            "SELECT resource_id, NULL AS media_id FROM picture_vectors WHERE id = ?",
            &[i(id)],
        )?,
        Kind::Voice if has_table(st, "resources")? => first(
            st,
            "SELECT (SELECT id FROM resources WHERE media_id = sp.media_id) AS resource_id, sp.media_id \
             FROM speakers sp WHERE sp.id = ?",
            &[i(id)],
        )?,
        _ => None,
    };
    Ok(row.map_or((None, None), |r| {
        (int_of(at(&r, "resource_id")), int_of(at(&r, "media_id")))
    }))
}

/// The owner's answers for a kind put in its dataset's draft as kept rows (`kind: same_pair`, input `a | b`, output
/// `same` or `not_same`, the split by anchor as training splits them), and a row whose answer the owner changed
/// or took back since dropped from the draft. Rows whose side belongs to no resource (a recording catalogued before resources)
/// are counted, not put in.
pub fn to_dataset(st: &Store, kind: Kind) -> Result<Value> {
    use fusion_datasets::rows::{At, Example as Row1, Row, Trace};
    use fusion_datasets::store as ds;
    let answers = answered(st, kind)?;
    if answers.is_empty() {
        return Ok(json!({"dataset": kind.dataset(), "added": 0, "dropped": 0, "left_out": 0}));
    }
    let mut by_origin: std::collections::BTreeMap<(i64, Option<i64>), Vec<Row1>> =
        std::collections::BTreeMap::new();
    let mut left_out = 0usize;
    let mut digests: HashSet<String> = HashSet::new();
    for a in &answers {
        let (ra, ma) = resource_of(st, &a.a_ref)?;
        let (rb, mb) = resource_of(st, &a.b_ref)?;
        let Some(res) = ra.or(rb) else {
            left_out += 1;
            continue;
        };
        let mut row = Row::new(
            "same_pair",
            format!("{} | {}", a.a_ref, a.b_ref),
            if a.same { "same" } else { "not_same" }.to_string(),
        );
        row.data = json!({
            "kind": kind.name(), "question": kind.question(), "pair": a.id, "model": a.model, "why": a.why,
            "a": {"ref": a.a_ref, "resource": ra.map(|r| format!("x{r}")), "recording": ma.map(|m| format!("m{m}"))},
            "b": {"ref": a.b_ref, "resource": rb.map(|r| format!("x{r}")), "recording": mb.map(|m| format!("m{m}"))},
        });
        let mut trace = Trace::default();
        trace.step("same.answer@1");
        trace.models.insert("print".into(), a.model.clone());
        let mut e = Row1::new(row, At::default(), trace, Some(kind.dataset().to_string()));
        e.split = Some(
            match crate::store::split_of(&a.a_ref) {
                "test" => "test",
                "val" => "validation",
                _ => "train",
            }
            .to_string(),
        );
        digests.insert(e.digest.clone());
        by_origin.entry((res, ma.or(mb))).or_default().push(e);
    }
    let fresh = ds::find(st, kind.dataset())?.is_none();
    let mut added = 0usize;
    let mut version: Option<(i64, i64)> = None;
    for ((res, media), examples) in &by_origin {
        let origin = ds::Origin {
            resource_id: *res,
            media_id: *media,
            run: None,
            flow: Some("same-or-not".into()),
        };
        let s = ds::stage(st, kind.dataset(), examples, &origin, ds::KEPT)?;
        added += s.added;
        version = Some((s.version, s.version_id));
    }
    let d = ds::find(st, kind.dataset())?;
    if fresh && let Some(d) = &d {
        let mut changes = serde_json::Map::new();
        changes.insert(
            "title".into(),
            json!(format!("Same or not: {}s", kind.name())),
        );
        changes.insert("description".into(), json!(format!(
            "Pairs of {}s you judged on the Same or not page ({}): same or not the same. Each row names both sides \
             (input) and your answer (output).", kind.name(), kind.question())));
        changes.insert("task".into(), json!("pair-classification"));
        ds::update(st, d.id, &changes)?;
    }
    // a pair the owner answered again or took back: its old row out of the draft (the draft follows the answers)
    let mut dropped = 0usize;
    if let (Some(d), Some((n, vid))) = (&d, version)
        && let Some(v) = ds::version(st, d.id, n)?
        && !v.frozen()
    {
        let stale: Vec<ds::Decision> = ds::members(st, vid, Some(ds::KEPT), None, 0, 1_000_000)?
            .iter()
            .filter(|m| m.get("kind").and_then(Value::as_str) == Some("same_pair"))
            .filter(|m| {
                let dg = m.get("digest").and_then(Value::as_str).unwrap_or("");
                !digests.contains(dg)
            })
            .filter_map(|m| m.get("digest").and_then(Value::as_str))
            .map(|dg| ds::Decision {
                row: dg.to_string(),
                keep: false,
                note: Some("the answer changed".into()),
            })
            .collect();
        if !stale.is_empty() {
            dropped = ds::decide(st, &v, &stale, None, "owner")?.changed;
        }
    }
    Ok(json!({
        "dataset": kind.dataset(),
        "version": version.map(|v| v.0),
        "added": added,
        "dropped": dropped,
        "left_out": left_out,
    }))
}
