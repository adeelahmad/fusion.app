//! Similarity sets (ADR-117): the owner chooses passages (lines in Search, whole recordings or files), Fusion finds
//! the passages nearest to each with the model search by meaning uses, and shows them two at a time on the Same or
//! not? page (Passages): the chosen passage on the left, a near one on the right.
//!
//! - **Not similar** brings the next nearest passage for that chosen passage (up to [`MOST_TRIES`]); **similar**
//!   closes it (its other waiting candidates are taken away, never having been shown).
//! - The answers are search by meaning's own (`tune_pairs`, `tune_labels`, ADR-034): training an adapter
//!   ([`crate::fit`]) uses them with every other passage answer, and [`to_dataset`] puts them in the owner's
//!   `similar-passages` dataset, versioned there, each row tracing back to both passages' files.
//! - Every answer given or taken back is kept in order (`tune_label_log`): [`crate::store::history`].
//!
//! A passage is `m<recording>:<first line>-<last line>` (the recording index's passage), `x<file>:c<passage>` (a
//! document's, email's or picture's text passage) or `w:<digest>` (words given as they are).

use std::collections::{HashMap, HashSet};
use std::path::Path;

use fusion_catalogue::Store;
use fusion_config::{PyError, Result};
use fusion_reads::rag;
use pycompat::Py;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::pick::{Item, Picked, Why, pair_key};
use crate::schema;
use crate::store::{self, Label, blob, in_txn, lookup_error, now, objs, unblob, value_error};

/// The dataset the answers about passages go in.
pub const DATASET: &str = "similar-passages";
/// How many near passages are asked about first for each chosen passage.
pub const FIRST: usize = 2;
/// The most near passages asked about for one chosen passage, before Fusion stops looking.
pub const MOST_TRIES: i64 = 12;
/// The most passages one set starts from.
pub const MOST_SEEDS: usize = 200;
/// The passages a whole recording or file adds (spread over it).
pub const PER_RESOURCE: usize = 3;

pub const ROUTES: [&str; 6] = [
    "GET /api/tune/sets",
    "POST /api/tune/sets",
    "GET /api/tune/sets/{id}",
    "GET /api/tune/sets/{id}/pairs",
    "POST /api/tune/dataset",
    "GET /api/tune/pairs/{id}/history",
];

fn sql(e: &rusqlite::Error) -> PyError {
    PyError::new("sqlite3.OperationalError", e.to_string())
}

fn i(v: i64) -> Py {
    Py::Int(v.into())
}

fn t(s: &str) -> Py {
    Py::Str(s.to_string())
}

fn dot(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

fn unit(mut v: Vec<f32>) -> Vec<f32> {
    let n = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if n > 0.0 {
        for x in &mut v {
            *x /= n;
        }
    }
    v
}

/// The adapter in use for `model` (search by meaning's, ADR-034): what "near" means now.
type Seen = Option<std::sync::Arc<rag::Adapter>>;

fn seen(w: &Seen, v: &[f32]) -> Vec<f32> {
    match w {
        Some(a) => a.apply(v).unwrap_or_else(|| v.to_vec()),
        None => v.to_vec(),
    }
}

/// What a set starts from, as the page or an agent asks: lines of recordings (`{media_id, idx}`), whole recordings
/// or files (`m12`, `x40`), and passages given as words (`{text, ref?}`).
#[derive(Debug, Default, Clone)]
pub struct Ask {
    pub name: String,
    pub lines: Vec<(i64, i64)>,
    pub resources: Vec<String>,
    pub texts: Vec<(String, String)>,
    pub by: String,
}

impl Ask {
    /// From a request's body.
    pub fn of(b: &Map<String, Value>) -> Result<Ask> {
        let mut ask = Ask {
            name: b
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string(),
            by: b
                .get("by")
                .and_then(Value::as_str)
                .unwrap_or("owner")
                .to_string(),
            ..Ask::default()
        };
        for l in b
            .get("lines")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let m = l.get("media_id").and_then(Value::as_i64);
            let x = l.get("idx").and_then(Value::as_i64);
            match (m, x) {
                (Some(m), Some(x)) => ask.lines.push((m, x)),
                _ => return Err(value_error("lines: each {media_id, idx}")),
            }
        }
        for r in b
            .get("resources")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let r = r.as_str().unwrap_or("").trim();
            if parse_resource(r).is_none() {
                return Err(value_error(format!(
                    "resources: m<recording> or x<file>, not {r:?}"
                )));
            }
            ask.resources.push(r.to_string());
        }
        for p in b
            .get("passages")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let text = p
                .get("text")
                .and_then(Value::as_str)
                .or_else(|| p.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            if text.is_empty() {
                return Err(value_error("passages: each has its text"));
            }
            let r = p
                .get("ref")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            ask.texts.push((r, text));
        }
        if ask.lines.is_empty() && ask.resources.is_empty() && ask.texts.is_empty() {
            return Err(value_error(
                "choose some lines, recordings, files or passages to build the set from",
            ));
        }
        Ok(ask)
    }
}

fn parse_resource(r: &str) -> Option<(char, i64)> {
    let (k, id) = r.split_at_checked(1)?;
    let c = k.chars().next()?;
    if !matches!(c, 'm' | 'x') {
        return None;
    }
    Some((c, id.parse().ok()?))
}

/// A recording's passage, as the index keeps it.
fn chunk_item(media: i64, first: i64, last: i64, text: String, vec: &[u8]) -> Item {
    Item {
        key: crate::sources::passage_key(media, first, last),
        text,
        vec: unit(unblob(vec)),
        group: format!("m{media}"),
    }
}

fn has_texts_table(con: &rusqlite::Connection) -> bool {
    con.query_row(
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'text_chunks'",
        [],
        |_| Ok(()),
    )
    .is_ok()
}

/// Up to `n` of a list, spread over it.
fn spread<T: Clone>(xs: &[T], n: usize) -> Vec<T> {
    if xs.len() <= n {
        return xs.to_vec();
    }
    (0..n).map(|k| xs[k * xs.len() / n].clone()).collect()
}

/// The chosen passages, with their vectors (the index's, else the words embedded once now). One chosen twice is
/// kept once.
pub fn seeds(
    st: &Store,
    home: &Path,
    model: &str,
    embed: crate::sources::Embed,
    ask: &Ask,
) -> Result<Vec<Item>> {
    let con = crate::sources::vectors(home)?;
    let mut out: Vec<Item> = Vec::new();
    let mut words: Vec<(String, String, String)> = Vec::new(); // (key, text, group)
    for &(media, idx) in &ask.lines {
        let found = match &con {
            Some(con) => con
                .query_row(
                    "SELECT first, last, text, vector FROM chunks WHERE model = ? AND media_id = ? AND first <= ? \
                     AND last >= ? ORDER BY last - first LIMIT 1",
                    rusqlite::params![model, media, idx, idx],
                    |r| {
                        Ok((
                            r.get::<_, i64>(0)?,
                            r.get::<_, i64>(1)?,
                            r.get::<_, Option<String>>(2)?,
                            r.get::<_, Vec<u8>>(3)?,
                        ))
                    },
                )
                .ok(),
            None => None,
        };
        match found {
            Some((first, last, text, vec)) => {
                out.push(chunk_item(
                    media,
                    first,
                    last,
                    text.unwrap_or_default(),
                    &vec,
                ));
            }
            None => {
                // not indexed yet: the line's own words
                let line = rag::lines(st, media)?
                    .into_iter()
                    .find(|d| fusion_reads::db::i(fusion_reads::db::at(d, "idx")) == Some(idx));
                let text = line
                    .map(|d| fusion_reads::db::at(&d, "text").to_str())
                    .unwrap_or_default();
                if text.trim().is_empty() {
                    return Err(lookup_error(format!(
                        "recording {media} has no line {idx} with words"
                    )));
                }
                words.push((
                    crate::sources::passage_key(media, idx, idx),
                    text,
                    format!("m{media}"),
                ));
            }
        }
    }
    for r in &ask.resources {
        let Some((k, id)) = parse_resource(r) else {
            continue;
        };
        let Some(con) = &con else {
            return Err(value_error(format!(
                "{r} isn't indexed for search by meaning yet: build the index first (Settings › Ask)"
            )));
        };
        let got: Vec<Item> = if k == 'm' {
            let mut s = con
                .prepare(
                    "SELECT first, last, text, vector FROM chunks WHERE model = ? AND media_id = ? ORDER BY first",
                )
                .map_err(|e| sql(&e))?;
            s.query_map(rusqlite::params![model, id], |r| {
                Ok(chunk_item(
                    id,
                    r.get::<_, Option<i64>>(0)?.unwrap_or(0),
                    r.get::<_, Option<i64>>(1)?.unwrap_or(0),
                    r.get::<_, Option<String>>(2)?.unwrap_or_default(),
                    &r.get::<_, Vec<u8>>(3)?,
                ))
            })
            .map_err(|e| sql(&e))?
            .filter_map(std::result::Result::ok)
            .collect()
        } else if has_texts_table(con) {
            let mut s = con
                .prepare(
                    "SELECT rowid, text, vector FROM text_chunks WHERE model = ? AND resource_id = ? ORDER BY rowid",
                )
                .map_err(|e| sql(&e))?;
            s.query_map(rusqlite::params![model, id], |r| {
                Ok(Item {
                    key: format!("x{id}:c{}", r.get::<_, i64>(0)?),
                    text: r.get::<_, Option<String>>(1)?.unwrap_or_default(),
                    vec: unit(unblob(&r.get::<_, Vec<u8>>(2)?)),
                    group: format!("x{id}"),
                })
            })
            .map_err(|e| sql(&e))?
            .filter_map(std::result::Result::ok)
            .collect()
        } else {
            Vec::new()
        };
        let got: Vec<Item> = got
            .into_iter()
            .filter(|x| !x.text.trim().is_empty())
            .collect();
        if got.is_empty() {
            return Err(value_error(format!(
                "{r} has no passages indexed for search by meaning yet: build the index first (Settings › Ask)"
            )));
        }
        out.extend(spread(&got, PER_RESOURCE));
    }
    for (r, text) in &ask.texts {
        let key = if r.is_empty() || r.contains('|') {
            let h = Sha256::digest(text.as_bytes());
            format!(
                "w:{}",
                h[..6]
                    .iter()
                    .map(|b| format!("{b:02x}"))
                    .collect::<String>()
            )
        } else {
            r.clone()
        };
        words.push((key.clone(), text.clone(), key));
    }
    if !words.is_empty() {
        let texts: Vec<String> = words.iter().map(|w| w.1.clone()).collect();
        let vecs = embed(&texts)?;
        for ((key, text, group), v) in words.into_iter().zip(vecs) {
            out.push(Item {
                key,
                text,
                vec: unit(v),
                group,
            });
        }
    }
    let mut keys = HashSet::new();
    out.retain(|x| keys.insert(x.key.clone()));
    if out.len() > MOST_SEEDS {
        return Err(value_error(format!(
            "that's {} passages: a set starts from at most {MOST_SEEDS}",
            out.len()
        )));
    }
    Ok(out)
}

/// Whether two passages overlap: the same recording's lines, or the same passage.
fn overlaps(a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    let lines = |k: &str| -> Option<(String, i64, i64)> {
        let (m, r) = k.split_once(':')?;
        let (f, l) = r.split_once('-')?;
        Some((m.to_string(), f.parse().ok()?, l.parse().ok()?))
    };
    match (lines(a), lines(b)) {
        (Some((ma, fa, la)), Some((mb, fb, lb))) => ma == mb && fa <= lb && fb <= la,
        _ => false,
    }
}

/// The passages nearest to each seed (through the adapter in use), best first, at most `k` each, none in `skip`
/// (pair keys already asked) and none overlapping its seed. One pass over the index for all of them.
pub fn nearest(
    st: &Store,
    home: &Path,
    model: &str,
    seeds: &[Item],
    k: usize,
    skip: &HashSet<String>,
) -> Result<Vec<Vec<(f32, Item)>>> {
    let mut out: Vec<Vec<(f32, Item)>> = vec![Vec::new(); seeds.len()];
    let Some(con) = crate::sources::vectors(home)? else {
        return Ok(out);
    };
    if seeds.is_empty() || k == 0 {
        return Ok(out);
    }
    let w: Seen = rag::active_adapter(home, model);
    let qs: Vec<Vec<f32>> = seeds.iter().map(|s| seen(&w, &s.vec)).collect();
    // a few more than asked, for the ones already asked about or overlapping
    let room = k + 8;
    // (score, source 0 recordings / 1 files, rowid)
    let mut tops: Vec<Vec<(f32, u8, i64)>> = vec![Vec::new(); seeds.len()];
    let alive = crate::sources::live(st)?;
    let mut scan = |src: u8, q: &str, keep: &dyn Fn(i64) -> bool| -> Result<()> {
        let mut s = con.prepare(q).map_err(|e| sql(&e))?;
        let mut rows = s.query(rusqlite::params![model]).map_err(|e| sql(&e))?;
        while let Some(r) = rows.next().map_err(|e| sql(&e))? {
            let owner: i64 = r.get(1).map_err(|e| sql(&e))?;
            if !keep(owner) {
                continue;
            }
            let rowid: i64 = r.get(0).map_err(|e| sql(&e))?;
            let v = seen(
                &w,
                &unit(unblob(&r.get::<_, Vec<u8>>(2).map_err(|e| sql(&e))?)),
            );
            for (n, q) in qs.iter().enumerate() {
                let d = dot(q, &v);
                let top = &mut tops[n];
                if top.len() >= room && top.last().is_some_and(|x| x.0 >= d) {
                    continue;
                }
                let at = top.partition_point(|x| x.0 >= d);
                top.insert(at, (d, src, rowid));
                top.truncate(room);
            }
        }
        Ok(())
    };
    scan(
        0,
        "SELECT rowid, media_id, vector FROM chunks WHERE model = ?",
        &|m| alive.contains(&m),
    )?;
    if has_texts_table(&con) {
        let files: HashSet<i64> =
            fusion_reads::db::all(st, "SELECT id FROM resources WHERE state = 'ok'", &[])
                .unwrap_or_default()
                .iter()
                .filter_map(|r| fusion_reads::db::i(fusion_reads::db::at(r, "id")))
                .collect();
        scan(
            1,
            "SELECT rowid, resource_id, vector FROM text_chunks WHERE model = ?",
            &|x| files.contains(&x),
        )?;
    }
    let mut cache: HashMap<(u8, i64), Option<Item>> = HashMap::new();
    for (n, top) in tops.into_iter().enumerate() {
        for (score, src, rowid) in top {
            if out[n].len() >= k {
                break;
            }
            let item = match cache.get(&(src, rowid)) {
                Some(x) => x.clone(),
                None => {
                    let x = if src == 0 {
                        con.query_row(
                            "SELECT media_id, first, last, text, vector FROM chunks WHERE rowid = ?",
                            [rowid],
                            |r| {
                                Ok(chunk_item(
                                    r.get(0)?,
                                    r.get::<_, Option<i64>>(1)?.unwrap_or(0),
                                    r.get::<_, Option<i64>>(2)?.unwrap_or(0),
                                    r.get::<_, Option<String>>(3)?.unwrap_or_default(),
                                    &r.get::<_, Vec<u8>>(4)?,
                                ))
                            },
                        )
                        .ok()
                    } else {
                        con.query_row(
                            "SELECT resource_id, text, vector FROM text_chunks WHERE rowid = ?",
                            [rowid],
                            |r| {
                                let id: i64 = r.get(0)?;
                                Ok(Item {
                                    key: format!("x{id}:c{rowid}"),
                                    text: r.get::<_, Option<String>>(1)?.unwrap_or_default(),
                                    vec: unit(unblob(&r.get::<_, Vec<u8>>(2)?)),
                                    group: format!("x{id}"),
                                })
                            },
                        )
                        .ok()
                    };
                    cache.insert((src, rowid), x.clone());
                    x
                }
            };
            let Some(item) = item else {
                continue;
            };
            let s = &seeds[n];
            if item.text.trim().is_empty()
                || overlaps(&s.key, &item.key)
                || item.text.trim() == s.text.trim()
                || skip.contains(&pair_key(&s.key, &item.key, false))
            {
                continue;
            }
            out[n].push((score, item));
        }
    }
    Ok(out)
}

fn first_row(st: &Store, sql_: &str, args: &[Py]) -> Result<Option<Map<String, Value>>> {
    st.with(|db| Ok(objs(db, sql_, args)?.into_iter().next()))
}

/// The pairs of a seed's nearest put in, linked to the set: their count.
fn link(
    st: &Store,
    set: i64,
    model: &str,
    adapter: &str,
    seed: &Item,
    near: &[(f32, Item)],
) -> Result<usize> {
    if near.is_empty() {
        return Ok(0);
    }
    let picked: Vec<Picked> = near
        .iter()
        .map(|(score, b)| Picked {
            a: seed.clone(),
            b: b.clone(),
            topic: false,
            why: Why::Seed,
            score: *score,
        })
        .collect();
    let ids = store::put_picked(st, &picked, model, adapter)?;
    in_txn(st, |db| {
        let tried = db
            .first(
                "SELECT tried FROM tune_set_seeds WHERE set_id = ? AND seed_ref = ?",
                &[i(set), t(&seed.key)],
            )?
            .and_then(|r| r.values.first().and_then(fusion_catalogue::store::as_i64))
            .unwrap_or(0);
        let mut n = 0i64;
        for id in &ids {
            n += 1;
            db.execute(
                "INSERT OR IGNORE INTO tune_set_pairs(set_id, pair_id, seed_ref, rank) VALUES (?, ?, ?, ?)",
                &[i(set), i(*id), t(&seed.key), i(tried + n)],
            )?;
        }
        db.execute(
            "UPDATE tune_set_seeds SET tried = tried + ? WHERE set_id = ? AND seed_ref = ?",
            &[i(n), i(set), t(&seed.key)],
        )?;
        Ok(())
    })?;
    Ok(ids.len())
}

/// Every pair key asked about, either way round.
fn asked(st: &Store) -> Result<HashSet<String>> {
    store::seen(st)
}

/// A set made: the seeds kept with their vectors, and the [`FIRST`] passages nearest to each put in as pairs.
pub fn make(
    st: &Store,
    home: &Path,
    model: &str,
    embed: crate::sources::Embed,
    ask: &Ask,
) -> Result<Value> {
    let seeds = seeds(st, home, model, embed, ask)?;
    if seeds.is_empty() {
        return Err(value_error("none of those has words to compare"));
    }
    schema::ensure(st)?;
    let adapter = rag::active_adapter(home, model)
        .map(|a| a.name.clone())
        .unwrap_or_default();
    let name = if ask.name.is_empty() {
        let first: String = seeds[0].text.chars().take(48).collect();
        let more = if seeds.len() > 1 {
            format!(" and {} more", seeds.len() - 1)
        } else {
            String::new()
        };
        format!("“{}”{more}", first.trim())
    } else {
        ask.name.clone()
    };
    let set = in_txn(st, |db| {
        db.execute(
            "INSERT INTO tune_sets(name, model, adapter, by, created) VALUES (?, ?, ?, ?, ?)",
            &[
                t(&name),
                t(model),
                t(&adapter),
                t(&ask.by),
                Py::Float(now()),
            ],
        )?;
        let id = db
            .first("SELECT last_insert_rowid()", &[])?
            .and_then(|r| r.values.first().and_then(fusion_catalogue::store::as_i64))
            .ok_or_else(|| value_error("the set wasn't made"))?;
        for (n, s) in seeds.iter().enumerate() {
            db.execute(
                "INSERT INTO tune_set_seeds(set_id, seed_ref, ord, text, vec) VALUES (?, ?, ?, ?, ?)",
                &[
                    i(id),
                    t(&s.key),
                    i(n as i64),
                    t(&s.text),
                    Py::Bytes(blob(&s.vec)),
                ],
            )?;
        }
        Ok(id)
    })?;
    let near = nearest(st, home, model, &seeds, FIRST, &asked(st)?)?;
    let mut pairs = 0usize;
    for (s, n) in seeds.iter().zip(&near) {
        pairs += link(st, set, model, &adapter, s, n)?;
        if n.is_empty() {
            close(st, set, &s.key)?;
        }
    }
    let mut v = get(st, set)?;
    if let Some(o) = v.as_object_mut() {
        o.insert("made".into(), json!({"seeds": seeds.len(), "pairs": pairs}));
    }
    Ok(v)
}

fn close(st: &Store, set: i64, seed: &str) -> Result<()> {
    in_txn(st, |db| {
        db.execute(
            "UPDATE tune_set_seeds SET done = 1 WHERE set_id = ? AND seed_ref = ?",
            &[i(set), t(seed)],
        )?;
        Ok(())
    })
}

fn here(st: &Store) -> Result<bool> {
    Ok(schema::version(st)? >= 6)
}

/// A set as the page shows it: its name, model, and how far it got (passages chosen, closed, answers).
pub fn get(st: &Store, set: i64) -> Result<Value> {
    if !here(st)? {
        return Err(lookup_error(format!("there's no similarity set {set}")));
    }
    let row = first_row(
        st,
        "SELECT id, name, model, adapter, by, created FROM tune_sets WHERE id = ?",
        &[i(set)],
    )?
    .ok_or_else(|| lookup_error(format!("there's no similarity set {set}")))?;
    let c = first_row(
        st,
        "SELECT (SELECT COUNT(*) FROM tune_set_seeds WHERE set_id = ?1) AS passages, \
         (SELECT COUNT(*) FROM tune_set_seeds WHERE set_id = ?1 AND done = 1) AS closed, \
         (SELECT COUNT(*) FROM tune_set_pairs sp JOIN tune_labels l ON l.pair_id = sp.pair_id \
          WHERE sp.set_id = ?1 AND l.label = 1) AS similar, \
         (SELECT COUNT(*) FROM tune_set_pairs sp JOIN tune_labels l ON l.pair_id = sp.pair_id \
          WHERE sp.set_id = ?1 AND l.label = 0) AS not_similar, \
         (SELECT COUNT(*) FROM tune_set_pairs sp LEFT JOIN tune_labels l ON l.pair_id = sp.pair_id \
          JOIN tune_set_seeds s ON s.set_id = sp.set_id AND s.seed_ref = sp.seed_ref \
          WHERE sp.set_id = ?1 AND l.pair_id IS NULL AND s.done = 0) AS waiting",
        &[i(set)],
    )?
    .unwrap_or_default();
    let mut o = row;
    for k in ["passages", "closed", "similar", "not_similar", "waiting"] {
        o.insert(k.into(), c.get(k).cloned().unwrap_or(json!(0)));
    }
    Ok(Value::Object(o))
}

/// Every set, newest first.
pub fn list(st: &Store) -> Result<Vec<Value>> {
    if !here(st)? {
        return Ok(Vec::new());
    }
    let ids: Vec<i64> = st.with(|db| {
        Ok(objs(
            db,
            "SELECT id FROM tune_sets ORDER BY id DESC LIMIT 200",
            &[],
        )?
        .iter()
        .filter_map(|o| o.get("id").and_then(Value::as_i64))
        .collect())
    })?;
    ids.into_iter().map(|id| get(st, id)).collect()
}

/// The pairs to ask about next: for each passage of the set not closed yet, in the order they were chosen, its
/// nearest candidate not answered yet.
pub fn next(st: &Store, set: i64, limit: i64) -> Result<Vec<Value>> {
    get(st, set)?;
    let rows = st.with(|db| {
        objs(
            db,
            "SELECT sp.pair_id, sp.seed_ref, sp.rank FROM tune_set_pairs sp \
             JOIN tune_set_seeds s ON s.set_id = sp.set_id AND s.seed_ref = sp.seed_ref \
             LEFT JOIN tune_labels l ON l.pair_id = sp.pair_id \
             WHERE sp.set_id = ? AND s.done = 0 AND l.pair_id IS NULL ORDER BY s.ord, sp.rank",
            &[i(set)],
        )
    })?;
    let mut by_seed = HashSet::new();
    let mut out = Vec::new();
    for r in rows {
        let seed = r
            .get("seed_ref")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        if !by_seed.insert(seed.clone()) {
            continue;
        }
        let Some(id) = r.get("pair_id").and_then(Value::as_i64) else {
            continue;
        };
        if let Some(p) = store::pair(st, id)? {
            let mut j = store::pair_json(&p);
            if let Some(o) = j.as_object_mut() {
                o.insert("set".into(), json!(set));
                o.insert("seed".into(), json!(seed));
                o.insert("rank".into(), r.get("rank").cloned().unwrap_or(Value::Null));
            }
            out.push(j);
        }
        if out.len() as i64 >= limit {
            break;
        }
    }
    Ok(out)
}

/// After an answer (or one taken back, `None`) about a pair in a set: similar closes its passage (the candidates
/// not shown yet are taken away); not similar or skipped brings the next nearest when none is waiting; taken back
/// opens the passage again when nothing else said similar.
pub fn after(st: &Store, home: &Path, model: &str, pair: i64, label: Option<Label>) -> Result<()> {
    if !here(st)? {
        return Ok(());
    }
    let links = st.with(|db| {
        objs(
            db,
            "SELECT sp.set_id, sp.seed_ref, s.done, s.tried, s.text, s.vec FROM tune_set_pairs sp \
             JOIN tune_set_seeds s ON s.set_id = sp.set_id AND s.seed_ref = sp.seed_ref WHERE sp.pair_id = ?",
            &[i(pair)],
        )
    })?;
    for l in links {
        let set = l.get("set_id").and_then(Value::as_i64).unwrap_or(0);
        let seed = l
            .get("seed_ref")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        match label {
            Some(Label::Similar) => {
                in_txn(st, |db| {
                    db.execute(
                        "UPDATE tune_set_seeds SET done = 1 WHERE set_id = ? AND seed_ref = ?",
                        &[i(set), t(&seed)],
                    )?;
                    // never shown: taken away (a pair another set also asks about stays)
                    db.execute(
                        "DELETE FROM tune_pairs WHERE id IN (SELECT sp.pair_id FROM tune_set_pairs sp \
                         LEFT JOIN tune_labels l ON l.pair_id = sp.pair_id WHERE sp.set_id = ? AND sp.seed_ref = ? \
                         AND l.pair_id IS NULL AND sp.pair_id != ? AND (SELECT COUNT(*) FROM tune_set_pairs o \
                         WHERE o.pair_id = sp.pair_id) = 1)",
                        &[i(set), t(&seed), i(pair)],
                    )?;
                    db.execute(
                        "DELETE FROM tune_set_pairs WHERE set_id = ? AND seed_ref = ? AND pair_id NOT IN \
                         (SELECT id FROM tune_pairs)",
                        &[i(set), t(&seed)],
                    )?;
                    Ok(())
                })?;
            }
            Some(Label::NotSimilar | Label::Skipped) => {
                let waiting = first_row(
                    st,
                    "SELECT COUNT(*) AS n FROM tune_set_pairs sp LEFT JOIN tune_labels l ON l.pair_id = sp.pair_id \
                     WHERE sp.set_id = ? AND sp.seed_ref = ? AND l.pair_id IS NULL",
                    &[i(set), t(&seed)],
                )?
                .and_then(|r| r.get("n").and_then(Value::as_i64))
                .unwrap_or(0);
                let tried = l.get("tried").and_then(Value::as_i64).unwrap_or(0);
                if waiting == 0 && l.get("done").and_then(Value::as_i64) == Some(0) {
                    if tried >= MOST_TRIES {
                        close(st, set, &seed)?;
                        continue;
                    }
                    let vec = st.with(|db| {
                        Ok(db
                            .first(
                                "SELECT vec FROM tune_set_seeds WHERE set_id = ? AND seed_ref = ?",
                                &[i(set), t(&seed)],
                            )?
                            .and_then(|r| match r.values.into_iter().next() {
                                Some(Py::Bytes(b)) => Some(unblob(&b)),
                                _ => None,
                            })
                            .unwrap_or_default())
                    })?;
                    let item = Item {
                        key: seed.clone(),
                        text: l
                            .get("text")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string(),
                        vec,
                        group: String::new(),
                    };
                    let adapter = rag::active_adapter(home, model)
                        .map(|a| a.name.clone())
                        .unwrap_or_default();
                    let near =
                        nearest(st, home, model, std::slice::from_ref(&item), 1, &asked(st)?)?;
                    let got = near.into_iter().next().unwrap_or_default();
                    if got.is_empty() {
                        close(st, set, &seed)?;
                    } else {
                        link(st, set, model, &adapter, &item, &got)?;
                    }
                }
            }
            None => {
                let similar = first_row(
                    st,
                    "SELECT COUNT(*) AS n FROM tune_set_pairs sp JOIN tune_labels l ON l.pair_id = sp.pair_id \
                     WHERE sp.set_id = ? AND sp.seed_ref = ? AND l.label = 1",
                    &[i(set), t(&seed)],
                )?
                .and_then(|r| r.get("n").and_then(Value::as_i64))
                .unwrap_or(0);
                if similar == 0 {
                    in_txn(st, |db| {
                        db.execute(
                            "UPDATE tune_set_seeds SET done = 0 WHERE set_id = ? AND seed_ref = ?",
                            &[i(set), t(&seed)],
                        )?;
                        Ok(())
                    })?;
                }
            }
        }
    }
    Ok(())
}

// ------------------------------------------------------------------------------------------------ the dataset

/// The resource a passage is in (a file `x<id>`, or a recording's resource), and its recording (`m<id>`).
fn origin_of(st: &Store, r: &str) -> Result<(Option<i64>, Option<i64>)> {
    let head = r.split(':').next().unwrap_or("");
    if let Some(rest) = head.strip_prefix('x')
        && let Ok(id) = rest.parse::<i64>()
    {
        return Ok((Some(id), None));
    }
    if let Some(rest) = head.strip_prefix('m')
        && let Ok(id) = rest.parse::<i64>()
    {
        // the recording's resource (made now if it has none yet: a recording catalogued before resources)
        let res = fusion_resources::model::for_media(st, id).ok();
        return Ok((res, Some(id)));
    }
    Ok((None, None))
}

/// The owner's answers about two passages (similar or not, from sets and from the passages Fusion picked) put in
/// the `similar-passages` dataset's draft as kept rows (`kind: text_pair`; `data.sentence1`, `data.sentence2`,
/// `data.label` 1 or 0, as sentence-transformers reads pairs), split by the left passage as training splits them; a
/// row whose answer changed or was taken back since is dropped from the draft. Rows whose passages belong to no file
/// are counted, not put in.
pub fn to_dataset(st: &Store) -> Result<Value> {
    use fusion_datasets::rows::{At, Example as Row1, Row, Trace};
    use fusion_datasets::store as ds;
    let answers: Vec<store::Answered> = store::answered(st)?
        .into_iter()
        .filter(|a| a.owner)
        .collect();
    if answers.is_empty() {
        return Ok(json!({"dataset": DATASET, "added": 0, "dropped": 0, "left_out": 0}));
    }
    let sets: HashMap<i64, Vec<i64>> = if here(st)? {
        let mut m: HashMap<i64, Vec<i64>> = HashMap::new();
        st.with(|db| {
            for o in objs(db, "SELECT pair_id, set_id FROM tune_set_pairs", &[])? {
                if let (Some(p), Some(s)) = (
                    o.get("pair_id").and_then(Value::as_i64),
                    o.get("set_id").and_then(Value::as_i64),
                ) {
                    m.entry(p).or_default().push(s);
                }
            }
            Ok(())
        })?;
        m
    } else {
        HashMap::new()
    };
    let topics: HashSet<i64> = st.with(|db| {
        Ok(objs(
            db,
            "SELECT id FROM tune_pairs WHERE b_kind != 'passage'",
            &[],
        )?
        .iter()
        .filter_map(|o| o.get("id").and_then(Value::as_i64))
        .collect())
    })?;
    let mut by_origin: std::collections::BTreeMap<(i64, Option<i64>), Vec<Row1>> =
        std::collections::BTreeMap::new();
    let mut left_out = 0usize;
    let mut digests: HashSet<String> = HashSet::new();
    for a in answers.iter().filter(|a| !topics.contains(&a.id)) {
        let (ra, ma) = origin_of(st, &a.a_ref)?;
        let (rb, mb) = origin_of(st, &a.b_ref)?;
        let Some(res) = ra.or(rb) else {
            left_out += 1;
            continue;
        };
        let label = if a.similar { "similar" } else { "not_similar" };
        let mut row = Row::new("text_pair", a.a_text.clone(), label.to_string());
        row.data = json!({
            "sentence1": a.a_text, "sentence2": a.b_text, "label": i64::from(a.similar),
            "pair": a.id, "model": a.model, "sets": sets.get(&a.id).cloned().unwrap_or_default(),
            "a": {"ref": a.a_ref, "resource": ra.map(|r| format!("x{r}")), "recording": ma.map(|m| format!("m{m}"))},
            "b": {"ref": a.b_ref, "resource": rb.map(|r| format!("x{r}")), "recording": mb.map(|m| format!("m{m}"))},
        });
        let mut trace = Trace::default();
        trace.step("similar.answer@1");
        trace.models.insert("embed".into(), a.model.clone());
        let mut e = Row1::new(row, At::default(), trace, Some(DATASET.to_string()));
        e.split = Some(
            match store::split_of(&a.a_ref) {
                "test" => "test",
                "val" => "validation",
                _ => "train",
            }
            .to_string(),
        );
        digests.insert(e.digest.clone());
        by_origin.entry((res, ma.or(mb))).or_default().push(e);
    }
    let fresh = ds::find(st, DATASET)?.is_none();
    let mut added = 0usize;
    let mut version: Option<(i64, i64)> = None;
    for ((res, media), examples) in &by_origin {
        let origin = ds::Origin {
            resource_id: *res,
            media_id: *media,
            run: None,
            flow: Some("similarity-set".into()),
        };
        let s = ds::stage(st, DATASET, examples, &origin, ds::KEPT)?;
        added += s.added;
        version = Some((s.version, s.version_id));
    }
    let d = ds::find(st, DATASET)?;
    if fresh && let Some(d) = &d {
        let mut changes = Map::new();
        changes.insert("title".into(), json!("Similar passages"));
        changes.insert(
            "description".into(),
            json!(
                "Pairs of passages you judged on the Same or not page (Passages): similar or not. Each row has \
                 both passages (sentence1, sentence2) and your answer (label 1 or 0), for fine-tuning an \
                 embedding model."
            ),
        );
        changes.insert("task".into(), json!("pair-classification"));
        ds::update(st, d.id, &changes)?;
    }
    let mut dropped = 0usize;
    if let (Some(d), Some((n, vid))) = (&d, version)
        && let Some(v) = ds::version(st, d.id, n)?
        && !v.frozen()
    {
        let stale: Vec<ds::Decision> = ds::members(st, vid, Some(ds::KEPT), None, 0, 1_000_000)?
            .iter()
            .filter(|m| m.get("kind").and_then(Value::as_str) == Some("text_pair"))
            .filter_map(|m| m.get("digest").and_then(Value::as_str))
            .filter(|dg| !digests.contains(*dg))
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
        "dataset": DATASET,
        "version": version.map(|v| v.0),
        "added": added,
        "dropped": dropped,
        "left_out": left_out,
    }))
}

// ------------------------------------------------------------------------------------------------ the routes

pub fn answer(
    api: &std::sync::Arc<fusion_reads::api::Api>,
    route: &str,
    req: &fusion_reads::api::Request,
) -> Result<fusion_reads::api::Reply> {
    use crate::api::{body, ok};
    let st = api.store()?;
    let id = || {
        req.param("id")
            .parse::<i64>()
            .map_err(|_| value_error("a set or pair is its number"))
    };
    match route {
        "GET /api/tune/sets" => Ok(ok(json!({"sets": list(&st)?}))),
        "POST /api/tune/sets" => {
            let ask = Ask::of(&body(req)?)?;
            let home = fusion_reads::api::home(api);
            let emb = rag::Embedder::base(&*api.cfg()?, &home)?;
            let embed = |texts: &[String]| emb.embed(texts);
            let set = make(&st, &home, &emb.id, &embed, &ask)?;
            api.publish(&fusion_resources::model::py_of_json(
                &json!({"type": "tune", "what": "set", "set": set.get("id")}),
            ));
            Ok(ok(json!({"set": set})))
        }
        "GET /api/tune/sets/{id}" => Ok(ok(json!({"set": get(&st, id()?)?}))),
        "GET /api/tune/sets/{id}/pairs" => {
            let limit = req.int_query("limit", 20)?;
            let set = id()?;
            Ok(ok(
                json!({"set": get(&st, set)?, "pairs": next(&st, set, limit)?}),
            ))
        }
        "POST /api/tune/dataset" => Ok(ok(json!({"dataset": to_dataset(&st)?}))),
        "GET /api/tune/pairs/{id}/history" => {
            let p = id()?;
            store::pair(&st, p)?.ok_or_else(|| lookup_error(format!("there's no pair {p}")))?;
            Ok(ok(json!({"pair": p, "history": store::history(&st, p)?})))
        }
        _ => Err(lookup_error(route.to_string())),
    }
}
