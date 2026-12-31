//! Search by meaning over the text found in files (ADR-075): documents' pages, emails' subjects and bodies, the
//! text read from pictures, scanned pages and video keyframes (OCR) and captions, all kept in the catalogue's
//! `resource_text` (fusion-resources). The same embedding model and the same `lancedb/vectors.db` as the
//! recordings' passages (rag.rs), in tables of their own:
//!
//! - `text_chunks(model, resource_id, page, t0, kinds, text, vector)`: one row per passage;
//! - `text_index(model, resource_id, digest, chunks, at)`: what each file's passages were made from, so a file is
//!   embedded again only when its text changed.
//!
//! A file's rows are taken in order (page, time, id), the same text twice in a row once (keyframes repeat what's on
//! screen), and packed into passages of about [`MAX_CHARS`] characters with the file's title or name at their head.
//! The `text.embed` node keeps a file's passages as its flow runs; [`build`] brings everything up to date (Settings ›
//! Ask, and the backfill the app starts when the embedding model costs nothing).

use std::collections::{HashMap, HashSet};

use fusion_catalogue::Store;
use fusion_config::Result;
use pycompat::Py;
use sha1::{Digest, Sha1};

use crate::db::{self, at};
use crate::py::{int, s};
use crate::rag::{Embedder, sql_error, vectors};

/// The text kinds searched by meaning (labels, cells and the like are words for search by words only).
pub const KINDS: [&str; 5] = ["page", "body", "subject", "ocr", "caption"];

/// True (1) in SQL for a row `t` of `resource_text` that only lists words found in a file (key phrases, labels, names, links).
/// Such a short list holds the word looked for more densely than any page, so it ranks first unless it's put last.
pub const IS_LIST: &str =
    "(t.kind IN ('keyword', 'tag', 'label', 'entity', 'link', 'tracks', 'sidecar'))";

/// About this many characters in a passage.
pub const MAX_CHARS: usize = 1400;
/// The most passages one file is given: some four million characters, a shelf of books.
const MOST: usize = 4_000_000 / MAX_CHARS;

/// The files' passages, made and kept.
fn tables(con: &rusqlite::Connection) -> Result<()> {
    con.execute_batch(
        "CREATE TABLE IF NOT EXISTS text_chunks (model TEXT NOT NULL, resource_id INTEGER NOT NULL, page INTEGER, \
         t0 REAL, kinds TEXT, text TEXT, vector BLOB NOT NULL); \
         CREATE INDEX IF NOT EXISTS text_chunks_by ON text_chunks(model, resource_id); \
         CREATE TABLE IF NOT EXISTS text_index (model TEXT NOT NULL, resource_id INTEGER NOT NULL, digest TEXT, \
         chunks INTEGER, at REAL, PRIMARY KEY (model, resource_id));",
    )
    .map_err(|e| sql_error(&e))
}

fn open(home: &std::path::Path) -> Result<rusqlite::Connection> {
    let con = vectors(home)?;
    tables(&con)?;
    Ok(con)
}

/// Whether the catalogue has found text at all (fusion-resources' tables are made on first use).
pub fn has_texts(st: &Store) -> bool {
    db::one(
        st,
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'resource_text'",
        &[],
    )
    .ok()
    .flatten()
    .is_some()
}

fn kinds_sql() -> String {
    KINDS
        .iter()
        .map(|k| format!("'{k}'"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// The files with text to search by meaning (whose state is ok), in order.
pub fn candidates(st: &Store) -> Result<Vec<i64>> {
    if !has_texts(st) {
        return Ok(Vec::new());
    }
    Ok(db::all(
        st,
        &format!(
            "SELECT DISTINCT t.resource_id AS id FROM resource_text t JOIN resources r ON r.id = t.resource_id \
             WHERE r.state = 'ok' AND t.kind IN ({}) AND trim(t.text) != '' ORDER BY t.resource_id",
            kinds_sql()
        ),
        &[],
    )?
    .iter()
    .filter_map(|r| db::i(at(r, "id")))
    .collect())
}

/// One row of a file's text.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub kind: String,
    pub page: Option<i64>,
    pub t0: Option<f64>,
    pub text: String,
}

/// A file's text to search by meaning, in order (page, time, id).
pub fn rows(st: &Store, resource_id: i64) -> Result<Vec<Row>> {
    if !has_texts(st) {
        return Ok(Vec::new());
    }
    Ok(db::all(
        st,
        &format!(
            "SELECT kind, page, t0, text FROM resource_text WHERE resource_id = ? AND kind IN ({}) AND trim(text) != '' \
             ORDER BY CASE kind WHEN 'subject' THEN 0 ELSE 1 END, page, t0, id",
            kinds_sql()
        ),
        &[int(resource_id)],
    )?
    .iter()
    .map(|r| Row {
        kind: at(r, "kind").to_str(),
        page: db::i(at(r, "page")),
        t0: crate::py::number(at(r, "t0")),
        text: at(r, "text").to_str(),
    })
    .collect())
}

/// A passage: where it starts, the kinds of text in it, and the text.
#[derive(Debug, Clone, PartialEq)]
pub struct Passage {
    pub page: Option<i64>,
    pub t0: Option<f64>,
    pub kinds: String,
    pub text: String,
}

/// The rows packed into passages of about `max_chars` (a longer row is cut at whitespace), the same text twice in a
/// row taken once. A new page starts a new passage once the one before has half its room filled.
pub fn passages(rows: &[Row], max_chars: usize) -> Vec<Passage> {
    let max_chars = max_chars.max(100);
    let mut out: Vec<Passage> = Vec::new();
    let mut cur: Option<Passage> = None;
    let mut last = String::new();
    let push = |cur: &mut Option<Passage>, out: &mut Vec<Passage>| {
        if let Some(p) = cur.take()
            && !p.text.trim().is_empty()
        {
            out.push(p);
        }
    };
    for r in rows {
        let t = r.text.trim();
        if t.is_empty() || t == last {
            continue;
        }
        last = t.to_string();
        for piece in cut(t, max_chars) {
            let n = piece.chars().count();
            let fits = cur.as_ref().is_some_and(|c| {
                let have = c.text.chars().count();
                have + 1 + n <= max_chars && (c.page == r.page || have < max_chars / 2)
            });
            if !fits {
                push(&mut cur, &mut out);
            }
            let c = cur.get_or_insert_with(|| Passage {
                page: r.page,
                t0: r.t0,
                kinds: String::new(),
                text: String::new(),
            });
            if !c.text.is_empty() {
                c.text.push('\n');
            }
            c.text.push_str(&piece);
            if !c.kinds.split(',').any(|k| k == r.kind) {
                if !c.kinds.is_empty() {
                    c.kinds.push(',');
                }
                c.kinds.push_str(&r.kind);
            }
        }
    }
    push(&mut cur, &mut out);
    out
}

/// A text cut into pieces of at most `max` characters, at whitespace where there is some. The last two share what's left:
/// a passage of one word is near everything, so it would come up in every search.
fn cut(text: &str, max: usize) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= max {
        return vec![text.to_string()];
    }
    let mut out = Vec::new();
    let mut start = 0;
    while start < chars.len() {
        let rest = chars.len() - start;
        let most = match rest {
            r if r <= max => r,
            r if r < 2 * max => r.div_ceil(2),
            _ => max,
        };
        let mut end = start + most;
        if end < chars.len()
            && let Some(sp) = chars[start..end].iter().rposition(|c| c.is_whitespace())
            && sp > most / 2
        {
            end = start + sp;
        }
        let piece: String = chars[start..end].iter().collect();
        if !piece.trim().is_empty() {
            out.push(piece.trim().to_string());
        }
        start = end;
    }
    out
}

/// What a file's passages are made from (the rows' text and places, the head, the passage size).
pub fn digest(head: &str, rows: &[Row]) -> String {
    let mut h = Sha1::new();
    h.update(format!("v1|{MAX_CHARS}|{head}\u{1}").as_bytes());
    for r in rows {
        h.update(
            format!(
                "{}|{:?}|{:?}|{}\u{1}",
                r.kind,
                r.page,
                r.t0.map(f64::to_bits),
                r.text
            )
            .as_bytes(),
        );
    }
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// A file's name as search shows it: its title, else its name.
pub fn head_of(st: &Store, resource_id: i64) -> Result<String> {
    let r = db::one(
        st,
        "SELECT COALESCE(m.title, r.title) AS title, COALESCE(m.name, r.name) AS name FROM resources r \
         LEFT JOIN media m ON m.id = r.media_id WHERE r.id = ?",
        &[int(resource_id)],
    )?;
    Ok(match r {
        Some(r) if at(&r, "title").truthy() => at(&r, "title").to_str(),
        Some(r) if at(&r, "name").truthy() => at(&r, "name").to_str(),
        _ => String::new(),
    })
}

/// How one file went.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct One {
    /// Embedded now (false: already up to date, or no text).
    pub made: bool,
    pub passages: usize,
}

/// The longest a file's passages wait for an answer being written.
const ANSWER: std::time::Duration = std::time::Duration::from_secs(120);

/// One file's passages made and embedded (again only when its text changed, or with `force`); a file with no
/// text left has its passages taken away.
pub fn build_one(st: &Store, emb: &Embedder, resource_id: i64, force: bool) -> Result<One> {
    build_while(st, emb, resource_id, force, &mut |_, _| true).map(|o| o.unwrap_or_default())
}

/// How many passages are embedded and kept at a time.
const BATCH: usize = 32;
/// What a file's digest starts with while only some of its passages are kept.
const PART: &str = "part:";

/// Passages in, their vectors out.
type Embed<'a> = &'a mut dyn FnMut(&[Passage]) -> Result<Vec<Vec<f32>>>;

/// As [`build_one`], a few passages at a time: `go_on(done, of)` says whether to go on, and a long report stopped half
/// way (None) goes on from there the next time, not from its first page.
pub fn build_while(
    st: &Store,
    emb: &Embedder,
    resource_id: i64,
    force: bool,
    go_on: &mut dyn FnMut(usize, usize) -> bool,
) -> Result<Option<One>> {
    let rs = rows(st, resource_id)?;
    let head = head_of(st, resource_id)?;
    let dg = digest(&head, &rs);
    let con = open(&emb.home)?;
    let kept: Option<String> = con
        .query_row(
            "SELECT digest FROM text_index WHERE model = ? AND resource_id = ?",
            rusqlite::params![emb.id, resource_id],
            |r| r.get(0),
        )
        .ok();
    if !force && kept.as_deref() == Some(dg.as_str()) {
        return Ok(Some(One::default()));
    }
    drop(con);
    let part = format!("{PART}{dg}");
    let resumed = kept.as_deref() == Some(part.as_str());
    let mut parts = passages(&rs, MAX_CHARS);
    // (one file can be a whole export; search by words still finds all of it)
    parts.truncate(MOST);
    build_parts(
        &emb.home,
        &emb.id,
        resource_id,
        (&dg, resumed),
        &parts,
        &mut |ps| {
            let texts: Vec<String> = ps
                .iter()
                .map(|p| {
                    if head.is_empty() {
                        p.text.clone()
                    } else {
                        format!("{head}\n{}", p.text)
                    }
                })
                .collect();
            // (an answer somebody waits for goes first)
            crate::rest::after_answers(ANSWER);
            emb.embed(&texts)
        },
        go_on,
    )
}

/// A digest, and whether what's kept is the first part of the same passages.
type Made<'a> = (&'a str, bool);

fn build_parts(
    home: &std::path::Path,
    model: &str,
    resource_id: i64,
    (digest, resumed): Made<'_>,
    parts: &[Passage],
    embed: Embed<'_>,
    go_on: &mut dyn FnMut(usize, usize) -> bool,
) -> Result<Option<One>> {
    let mut con = open(home)?;
    let mut done: usize = if resumed {
        con.query_row(
            "SELECT COUNT(*) FROM text_chunks WHERE model = ? AND resource_id = ?",
            rusqlite::params![model, resource_id],
            |r| r.get::<_, i64>(0),
        )
        .map_err(|e| sql_error(&e))?
        .try_into()
        .unwrap_or(0)
    } else {
        0
    };
    if done > parts.len() {
        done = 0;
    }
    // (what was kept of its earlier words stays found until the first of the new ones are in)
    let mut fresh = done == 0;
    loop {
        if done < parts.len() && !go_on(done, parts.len()) {
            return Ok(None);
        }
        let next = &parts[done..parts.len().min(done + BATCH)];
        let vecs = if next.is_empty() {
            Vec::new()
        } else {
            embed(next)?
        };
        let tx = con.transaction().map_err(|e| sql_error(&e))?;
        if fresh {
            tx.execute(
                "DELETE FROM text_chunks WHERE model = ? AND resource_id = ?",
                rusqlite::params![model, resource_id],
            )
            .map_err(|e| sql_error(&e))?;
            fresh = false;
        }
        for (p, v) in next.iter().zip(&vecs) {
            let blob: Vec<u8> = v.iter().flat_map(|x| x.to_le_bytes()).collect();
            tx.execute(
                "INSERT INTO text_chunks(model, resource_id, page, t0, kinds, text, vector) VALUES (?, ?, ?, ?, ?, ?, ?)",
                rusqlite::params![model, resource_id, p.page, p.t0, p.kinds, p.text, blob],
            )
            .map_err(|e| sql_error(&e))?;
        }
        done += next.len();
        let whole = done >= parts.len();
        let mark = if whole {
            digest.to_string()
        } else {
            format!("{PART}{digest}")
        };
        tx.execute(
            "INSERT INTO text_index(model, resource_id, digest, chunks, at) VALUES (?, ?, ?, ?, ?) \
             ON CONFLICT(model, resource_id) DO UPDATE SET digest = excluded.digest, chunks = excluded.chunks, at = excluded.at",
            rusqlite::params![model, resource_id, mark, done as i64, fusion_catalogue::clock::time()],
        )
        .map_err(|e| sql_error(&e))?;
        tx.commit().map_err(|e| sql_error(&e))?;
        if whole {
            return Ok(Some(One {
                made: true,
                passages: parts.len(),
            }));
        }
    }
}

/// Where a vector is from (file, page, time), and the vector.
pub type Vector = (i64, Option<i64>, Option<f64>, Vec<f32>);

/// The vectors kept for these files' passages: recordings' (by media id) or other files' (by resource id).
pub fn kept_vectors(
    home: &std::path::Path,
    model: &str,
    recordings: bool,
    ids: &[i64],
) -> Result<Vec<Vector>> {
    if !crate::rag::vectors_path(home).is_file() {
        return Ok(Vec::new());
    }
    let con = open(home)?;
    let (table, id, page) = if recordings {
        ("chunks", "media_id", "NULL")
    } else {
        ("text_chunks", "resource_id", "page")
    };
    let mut st = con
        .prepare(&format!(
            "SELECT {page}, t0, vector FROM {table} WHERE model = ? AND {id} = ? ORDER BY rowid"
        ))
        .map_err(|e| sql_error(&e))?;
    let mut out = Vec::new();
    for i in ids {
        let rows = st
            .query_map(rusqlite::params![model, i], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get_ref(2)?.as_blob().map(<[u8]>::to_vec)?,
                ))
            })
            .map_err(|e| sql_error(&e))?;
        for r in rows {
            let (page, t0, b): (_, _, Vec<u8>) = r.map_err(|e| sql_error(&e))?;
            let v = b
                .as_chunks::<4>()
                .0
                .iter()
                .map(|x| f32::from_le_bytes(*x))
                .collect();
            out.push((*i, page, t0, v));
        }
    }
    Ok(out)
}

/// The files whose passages are kept for a model.
pub fn indexed(home: &std::path::Path, model: &str) -> Result<HashSet<i64>> {
    if !crate::rag::vectors_path(home).is_file() {
        return Ok(HashSet::new());
    }
    let con = open(home)?;
    let mut stmt = con
        .prepare("SELECT resource_id FROM text_index WHERE model = ? AND chunks > 0")
        .map_err(|e| sql_error(&e))?;
    let ids = stmt
        .query_map(rusqlite::params![model], |r| r.get::<_, i64>(0))
        .map_err(|e| sql_error(&e))?
        .collect::<std::result::Result<_, _>>()
        .map_err(|e| sql_error(&e))?;
    Ok(ids)
}

/// The files with text, and how many of them have their passages for a model.
pub fn coverage(st: &Store, home: &std::path::Path, model: &str) -> Result<(usize, usize)> {
    let ids = candidates(st)?;
    if ids.is_empty() {
        return Ok((0, 0));
    }
    let have = indexed(home, model)?;
    Ok((ids.len(), ids.iter().filter(|i| have.contains(i)).count()))
}

/// The same for these files alone (a collection's).
pub fn coverage_of(
    st: &Store,
    home: &std::path::Path,
    model: &str,
    files: &[i64],
) -> Result<(usize, usize)> {
    let mut ids = candidates(st)?;
    ids.retain(|i| files.contains(i));
    if ids.is_empty() {
        return Ok((0, 0));
    }
    let have = indexed(home, model)?;
    Ok((ids.len(), ids.iter().filter(|i| have.contains(i)).count()))
}

/// How a build of every file's passages went.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Built {
    pub files: usize,
    pub indexed: usize,
    pub passages: usize,
    pub stopped: bool,
}

/// Every file with text brought up to date (with `force`, all made again), checking `stop` before each and telling
/// `progress` (done, total) after each.
pub fn build(
    st: &Store,
    emb: &Embedder,
    force: bool,
    stop: &dyn Fn() -> bool,
    progress: &dyn Fn(usize, usize),
) -> Result<Built> {
    let ids = candidates(st)?;
    let mut b = Built {
        files: ids.len(),
        ..Built::default()
    };
    for (n, id) in ids.iter().enumerate() {
        if stop() {
            b.stopped = true;
            break;
        }
        let one = build_one(st, emb, *id, force)?;
        b.indexed += usize::from(one.made);
        b.passages += one.passages;
        progress(n + 1, ids.len());
    }
    Ok(b)
}

/// The files with text that aren't up to date for this embedder (no passages yet, or their text changed).
pub fn stale(st: &Store, emb: &Embedder) -> Result<Vec<i64>> {
    let ids = candidates(st)?;
    if ids.is_empty() {
        return Ok(ids);
    }
    let con = open(&emb.home)?;
    let mut stmt = con
        .prepare("SELECT resource_id, digest FROM text_index WHERE model = ?")
        .map_err(|e| sql_error(&e))?;
    let kept: HashMap<i64, String> = stmt
        .query_map(rusqlite::params![emb.id], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
        })
        .map_err(|e| sql_error(&e))?
        .collect::<std::result::Result<_, _>>()
        .map_err(|e| sql_error(&e))?;
    let mut out = Vec::new();
    for id in ids {
        match kept.get(&id) {
            None => out.push(id),
            Some(d) => {
                let rs = rows(st, id)?;
                if *d != digest(&head_of(st, id)?, &rs) {
                    out.push(id);
                }
            }
        }
    }
    Ok(out)
}

/// A passage found by meaning.
#[derive(Debug, Clone, PartialEq)]
pub struct Hit {
    pub resource_id: i64,
    /// The recording behind it (a video's keyframes), if any.
    pub media_id: Option<i64>,
    pub kind: String,
    pub name: String,
    pub title: String,
    pub dated: Option<f64>,
    pub page: Option<i64>,
    pub t0: Option<f64>,
    pub kinds: String,
    pub text: String,
    pub score: f64,
}

impl Hit {
    /// How it's cited: `x12`, with its page or time.
    pub fn cite(&self) -> String {
        match (self.page, self.t0) {
            (Some(p), _) => format!("[x{} p.{p}]", self.resource_id),
            (None, Some(t)) => format!("[x{} @ {}]", self.resource_id, hms(t)),
            _ => format!("[x{}]", self.resource_id),
        }
    }
}

fn hms(t: f64) -> String {
    let t = t.max(0.0) as i64;
    format!("{:02}:{:02}:{:02}", t / 3600, (t / 60) % 60, t % 60)
}

/// Close in meaning: the vector a query is compared with, kept apart from the embedder so the recordings' and the
/// files' searches embed the query once; `only`: among these files (None: all).
pub fn search_vec(
    st: &Store,
    home: &std::path::Path,
    model: &str,
    qv: &[f32],
    only: Option<&HashSet<i64>>,
    k: usize,
    per_file: usize,
) -> Result<Vec<Hit>> {
    if k == 0 || qv.is_empty() || !crate::rag::vectors_path(home).is_file() {
        return Ok(Vec::new());
    }
    let con = open(home)?;
    let near = crate::coarse::rows(
        &con,
        home,
        &crate::coarse::Which {
            table: "text_chunks",
            owner: "resource_id",
            model,
            kind: None,
        },
        qv,
        |r| only.is_none_or(|o| o.contains(&r)),
        k,
        per_file,
    )?;
    let mut stmt = con
        .prepare(&format!(
            "SELECT resource_id, page, t0, kinds, text, vector FROM text_chunks WHERE {} ORDER BY rowid",
            crate::coarse::narrowed(near.is_some())
        ))
        .map_err(|e| sql_error(&e))?;
    let mut rows = stmt
        .query(rusqlite::params![model, near])
        .map_err(|e| sql_error(&e))?;
    let cap = k.saturating_mul(4);
    // (score, file, page, time, kinds, text)
    type Found = (f64, i64, Option<i64>, Option<f64>, String, String);
    let mut hits: Vec<Found> = Vec::new();
    while let Some(r) = rows.next().map_err(|e| sql_error(&e))? {
        if let Some(o) = only
            && !o.contains(&r.get(0).map_err(|e| sql_error(&e))?)
        {
            continue;
        }
        let blob: Vec<u8> = r.get(5).map_err(|e| sql_error(&e))?;
        let dot: f64 = blob
            .as_chunks::<4>()
            .0
            .iter()
            .map(|b| f32::from_le_bytes(*b))
            .zip(qv)
            .map(|(a, b)| f64::from(a) * f64::from(*b))
            .sum();
        if hits.len() >= cap && hits.last().is_some_and(|w| w.0 >= dot) {
            continue;
        }
        let at_ = hits.partition_point(|h| h.0 >= dot);
        hits.insert(
            at_,
            (
                dot,
                r.get(0).map_err(|e| sql_error(&e))?,
                r.get(1).map_err(|e| sql_error(&e))?,
                r.get(2).map_err(|e| sql_error(&e))?,
                r.get::<_, Option<String>>(3)
                    .map_err(|e| sql_error(&e))?
                    .unwrap_or_default(),
                r.get::<_, Option<String>>(4)
                    .map_err(|e| sql_error(&e))?
                    .unwrap_or_default(),
            ),
        );
        hits.truncate(cap);
    }
    let found: Vec<i64> = hits.iter().map(|h| h.1).collect();
    let live: HashMap<i64, pycompat::Dict> = db::all(
        st,
        "SELECT r.id, r.kind, r.media_id, COALESCE(m.name, r.name) AS name, COALESCE(m.title, r.title) AS title, \
         COALESCE(m.dated, r.dated) AS dated FROM resources r LEFT JOIN media m ON m.id = r.media_id \
         WHERE r.state = 'ok' AND r.id IN (SELECT value FROM json_each(?))",
        &[s(db::ids_json(&found))],
    )?
    .into_iter()
    .filter_map(|r| db::i(at(&r, "id")).map(|i| (i, r)))
    .collect();
    let mut per: HashMap<i64, usize> = HashMap::new();
    let mut out = Vec::new();
    for (score, rid, page, t0, kinds, text) in hits {
        // (a file deleted, or gone, since its passages were made)
        let Some(m) = live.get(&rid) else {
            continue;
        };
        let seen = per.entry(rid).or_insert(0);
        if *seen >= per_file {
            continue;
        }
        *seen += 1;
        let txt = |k: &str| match at(m, k) {
            Py::None => String::new(),
            v => v.to_str(),
        };
        out.push(Hit {
            resource_id: rid,
            media_id: db::i(at(m, "media_id")),
            kind: txt("kind"),
            name: txt("name"),
            title: txt("title"),
            dated: crate::py::number(at(m, "dated")),
            page,
            t0,
            kinds,
            text,
            score: pycompat::round_float(score, 4),
        });
        if out.len() >= k {
            break;
        }
    }
    Ok(out)
}

/// The passages of files closest in meaning to the query, best first, at most `per_file` from one file.
pub fn search(
    st: &Store,
    emb: &Embedder,
    query: &str,
    k: usize,
    per_file: usize,
) -> Result<Vec<Hit>> {
    search_in(st, emb, query, None, k, per_file)
}

/// The same among these files only (None: every file).
pub fn search_in(
    st: &Store,
    emb: &Embedder,
    query: &str,
    only: Option<&HashSet<i64>>,
    k: usize,
    per_file: usize,
) -> Result<Vec<Hit>> {
    if pycompat::strip(query).is_empty() {
        return Ok(Vec::new());
    }
    let qv = emb
        .embed_query(&[query.to_string()])?
        .into_iter()
        .next()
        .unwrap_or_default();
    search_vec(st, &emb.home, &emb.id, &qv, only, k, per_file)
}

/// One index of meanings: every passage kept for one embedding model (ADR-125). Indexes of several models are
/// kept side by side, so a change of model never throws the old vectors away.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Index {
    /// The model id ("fastembed:google/embeddinggemma-2", "ai:ollama:nomic-embed-text", "+<adapter>" when made
    /// through one).
    pub model: String,
    pub recordings: usize,
    pub files: usize,
    pub passages: usize,
    /// Pictures, videos and sounds read into it (`rag_media`).
    pub media: usize,
}

/// Every index kept here, by model id.
pub fn indexes(home: &std::path::Path) -> Result<Vec<Index>> {
    if !crate::rag::vectors_path(home).is_file() {
        return Ok(Vec::new());
    }
    let con = open(home)?;
    crate::rag_media::tables(&con)?;
    let mut by: std::collections::BTreeMap<String, Index> = std::collections::BTreeMap::new();
    for (n, sql) in [
        "SELECT model, COUNT(DISTINCT media_id), COUNT(*) FROM chunks GROUP BY model",
        "SELECT model, COUNT(DISTINCT resource_id), COUNT(*) FROM text_chunks GROUP BY model",
        "SELECT model, COUNT(DISTINCT resource_id), COUNT(*) FROM media_chunks GROUP BY model",
    ]
    .into_iter()
    .enumerate()
    {
        let mut stmt = con.prepare(sql).map_err(|e| sql_error(&e))?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                ))
            })
            .map_err(|e| sql_error(&e))?;
        for row in rows {
            let (model, things, passages) = row.map_err(|e| sql_error(&e))?;
            let i = by.entry(model.clone()).or_insert_with(|| Index {
                model,
                ..Index::default()
            });
            let things = usize::try_from(things).unwrap_or(0);
            match n {
                0 => i.recordings = things,
                1 => i.files = things,
                _ => i.media = things,
            }
            i.passages += usize::try_from(passages).unwrap_or(0);
        }
    }
    Ok(by.into_values().collect())
}

/// An index thrown away: every passage and vector kept for `model`, the recordings' and the files'. The others
/// stay as they are.
pub fn remove_index(st: &Store, home: &std::path::Path, model: &str) -> Result<usize> {
    let mut gone = 0;
    if crate::rag::vectors_path(home).is_file() {
        let con = open(home)?;
        crate::rag_media::tables(&con)?;
        for sql in [
            "DELETE FROM chunks WHERE model = ?",
            "DELETE FROM text_chunks WHERE model = ?",
            "DELETE FROM text_index WHERE model = ?",
            "DELETE FROM media_chunks WHERE model = ?",
            "DELETE FROM media_index WHERE model = ?",
        ] {
            gone += con
                .execute(sql, rusqlite::params![model])
                .map_err(|e| sql_error(&e))?;
        }
    }
    crate::rag::ensure_schema(st)?;
    db::exec(st, "DELETE FROM rag_index WHERE model = ?", &[s(model)])?;
    Ok(gone)
}

/// Every index thrown away, and the room it took given back: how many passages went.
pub fn remove_all(st: &Store, home: &std::path::Path) -> Result<usize> {
    let mut gone = 0;
    if crate::rag::vectors_path(home).is_file() {
        let con = open(home)?;
        crate::rag_media::tables(&con)?;
        for table in [
            "chunks",
            "text_chunks",
            "text_index",
            "media_chunks",
            "media_index",
        ] {
            gone += con
                .execute(&format!("DELETE FROM {table}"), [])
                .map_err(|e| sql_error(&e))?;
        }
        // (a search reading now keeps the file as large as it is until the next time)
        let _ = con.execute_batch("VACUUM; PRAGMA wal_checkpoint(TRUNCATE);");
    }
    crate::rag::ensure_schema(st)?;
    db::exec(st, "DELETE FROM rag_index", &[])?;
    Ok(gone)
}

/// Whether embedding with this model id costs nothing: the built-in local model, or one served on this computer
/// (Ollama, LM Studio). An AI provider's embeddings may be charged for, so they're made only when the owner asks.
pub fn free(model_id: &str) -> bool {
    let mut p = model_id.split(':');
    match (p.next(), p.next()) {
        (Some("fastembed"), _) => true,
        (Some("ai"), Some(provider)) => matches!(provider, "ollama" | "lmstudio"),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(kind: &str, page: Option<i64>, text: &str) -> Row {
        Row {
            kind: kind.into(),
            page,
            t0: None,
            text: text.into(),
        }
    }

    #[test]
    fn no_passage_is_one_word_left_over() {
        let text = format!("{}ladder.", "the lock is closed ".repeat(20));
        for max in [100, 190, 380, 385] {
            let p = cut(text.trim(), max);
            assert!(p.iter().all(|x| x.chars().count() <= max), "{max}: {p:?}");
            assert!(
                p.iter().all(|x| x.chars().count() > max / 4),
                "{max}: {p:?}"
            );
            assert_eq!(
                p.join(" ").split_whitespace().count(),
                text.split_whitespace().count()
            );
        }
        assert_eq!(cut("short", 100), ["short"]);
    }

    #[test]
    fn rows_pack_into_passages() {
        let rs = vec![
            row("subject", None, "Invoice for March"),
            row("body", None, "Please find the invoice attached."),
            row("body", None, "Please find the invoice attached."),
        ];
        let p = passages(&rs, MAX_CHARS);
        assert_eq!(p.len(), 1);
        assert_eq!(
            p[0].text,
            "Invoice for March\nPlease find the invoice attached."
        );
        assert_eq!(p[0].kinds, "subject,body");
    }

    #[test]
    fn long_text_is_cut_at_whitespace() {
        let long = "word ".repeat(700);
        let p = passages(&[row("page", Some(1), &long)], 400);
        assert!(p.len() >= 8);
        assert!(p.iter().all(|x| x.text.chars().count() <= 400));
        assert!(p.iter().all(|x| x.page == Some(1)));
    }

    #[test]
    fn a_new_page_starts_a_passage_once_half_full() {
        let a = "a ".repeat(400);
        let rs = vec![row("page", Some(1), &a), row("page", Some(2), "short")];
        let p = passages(&rs, 1000);
        assert_eq!(p.len(), 2);
        assert_eq!(p[1].page, Some(2));
        let rs = vec![row("page", Some(1), "tiny"), row("page", Some(2), "short")];
        assert_eq!(passages(&rs, 1000).len(), 1);
    }

    #[test]
    fn digest_follows_the_text() {
        let a = vec![row("page", Some(1), "one")];
        let b = vec![row("page", Some(1), "two")];
        assert_ne!(digest("x", &a), digest("x", &b));
        assert_eq!(digest("x", &a), digest("x", &a));
        assert_ne!(digest("x", &a), digest("y", &a));
    }

    #[test]
    fn local_models_are_free() {
        assert!(free(
            "fastembed:sentence-transformers/paraphrase-multilingual-MiniLM-L12-v2"
        ));
        assert!(free("ai:ollama:nomic-embed-text"));
        assert!(free("ai:lmstudio:x+adapter"));
        assert!(!free("ai:openai:text-embedding-3-small"));
        assert!(!free("ai:openrouter:openai/text-embedding-3-small"));
    }

    #[test]
    fn citations() {
        let mut h = Hit {
            resource_id: 12,
            media_id: None,
            kind: "document".into(),
            name: "a.pdf".into(),
            title: String::new(),
            dated: None,
            page: Some(3),
            t0: None,
            kinds: "page".into(),
            text: String::new(),
            score: 0.5,
        };
        assert_eq!(h.cite(), "[x12 p.3]");
        h.page = None;
        h.t0 = Some(75.0);
        assert_eq!(h.cite(), "[x12 @ 00:01:15]");
    }

    #[test]
    fn a_long_report_stopped_halfway_goes_on_from_there() {
        let home = std::env::temp_dir().join(format!("fusion-parts-{}", std::process::id()));
        std::fs::create_dir_all(&home).unwrap();
        let parts: Vec<Passage> = (0..80)
            .map(|n| Passage {
                page: Some(n),
                t0: None,
                kinds: "page".into(),
                text: format!("page {n}"),
            })
            .collect();
        let asked = std::cell::RefCell::new(Vec::new());
        let mut embed = |ps: &[Passage]| {
            asked.borrow_mut().push(ps[0].page.unwrap());
            Ok(ps.iter().map(|_| vec![1.0f32, 0.0]).collect())
        };
        let kept = || -> (i64, String) {
            open(&home)
                .unwrap()
                .query_row(
                    "SELECT (SELECT COUNT(*) FROM text_chunks), digest FROM text_index",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .unwrap()
        };
        let one = build_parts(
            &home,
            "m",
            7,
            ("abc", false),
            &parts,
            &mut embed,
            &mut |d, _| d < 32,
        );
        assert_eq!(one.unwrap(), None);
        assert_eq!(kept(), (32, "part:abc".to_string()));
        let one = build_parts(
            &home,
            "m",
            7,
            ("abc", true),
            &parts,
            &mut embed,
            &mut |_, _| true,
        );
        assert_eq!(
            one.unwrap(),
            Some(One {
                made: true,
                passages: 80
            })
        );
        assert_eq!(kept(), (80, "abc".to_string()));
        assert_eq!(*asked.borrow(), [0, 32, 64]);
        // other words now, and none at all: nothing of the old ones is left
        build_parts(
            &home,
            "m",
            7,
            ("def", false),
            &parts[..1],
            &mut embed,
            &mut |_, _| true,
        )
        .unwrap();
        assert_eq!(kept(), (1, "def".to_string()));
        build_parts(&home, "m", 7, ("", false), &[], &mut embed, &mut |_, _| {
            true
        })
        .unwrap();
        assert_eq!(kept().0, 0);
        std::fs::remove_dir_all(&home).unwrap();
    }
}
