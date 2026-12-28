//! Pictures, video and sound searched by meaning (ADR-136): EmbeddingGemma 2 reads them into the same space as text, so
//! the words of a search are compared with a photo, a stretch of a video or half a minute of a recording as they are
//! with a passage. Kept beside the passages (rag.rs, rag_texts.rs) in `lancedb/vectors.db`, in tables of their own:
//!
//! - `media_chunks(model, resource_id, kind, t0, t1, key, vector)`: a picture, a stretch of a video (`key`: the
//!   keyframe in its middle), a stretch of sound;
//! - `media_index(model, resource_id, kind, digest, chunks, at)`: what they were made from, so a file is read again
//!   only when it changed.
//!
//! The `media.embed` node makes them. Another embedding model than EmbeddingGemma 2 reads text only: the index of
//! EmbeddingGemma 2 is then the one kept for these ([`model_for`]).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

use fusion_catalogue::Store;
use fusion_config::Result;
use pycompat::Py;

use crate::db::{self, at};
use crate::py::s;
use crate::rag::{GEMMA, sql_error, vectors};

/// What a vector is of.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Kind {
    Picture,
    Video,
    Sound,
}

impl Kind {
    pub const ALL: [Kind; 3] = [Kind::Picture, Kind::Video, Kind::Sound];

    pub fn name(self) -> &'static str {
        match self {
            Kind::Picture => "picture",
            Kind::Video => "video",
            Kind::Sound => "sound",
        }
    }

    pub fn of(name: &str) -> Option<Kind> {
        Kind::ALL.into_iter().find(|k| k.name() == name)
    }
}

/// One stretch kept (a picture has no times).
#[derive(Debug, Clone, PartialEq)]
pub struct Piece {
    pub t0: Option<f64>,
    pub t1: Option<f64>,
    pub key: String,
    pub vector: Vec<f32>,
}

/// The index pictures, videos and sounds are kept under, given the embedding model in use: its own when it's
/// EmbeddingGemma 2 (short vectors too), without an adapter (those are trained on text), else EmbeddingGemma 2's.
pub fn model_for(index: &str) -> String {
    let base = index.split_once('+').map_or(index, |x| x.0);
    let model = base.strip_prefix("fastembed:").unwrap_or_default();
    if crate::rag::gemma_two(model) {
        base.to_string()
    } else {
        format!("fastembed:{GEMMA}")
    }
}

pub(crate) fn tables(con: &rusqlite::Connection) -> Result<()> {
    con.execute_batch(
        "CREATE TABLE IF NOT EXISTS media_chunks (model TEXT NOT NULL, resource_id INTEGER NOT NULL, \
         kind TEXT NOT NULL, t0 REAL, t1 REAL, key TEXT NOT NULL DEFAULT '', vector BLOB NOT NULL); \
         CREATE INDEX IF NOT EXISTS media_chunks_by ON media_chunks(model, resource_id, kind); \
         CREATE TABLE IF NOT EXISTS media_index (model TEXT NOT NULL, resource_id INTEGER NOT NULL, \
         kind TEXT NOT NULL, digest TEXT, chunks INTEGER, at REAL, PRIMARY KEY (model, resource_id, kind));",
    )
    .map_err(|e| sql_error(&e))
}

fn open(home: &Path) -> Result<rusqlite::Connection> {
    let con = vectors(home)?;
    tables(&con)?;
    Ok(con)
}

/// How many stretches of a file are kept, when they were made from the same thing (`digest`).
pub fn kept(
    home: &Path,
    model: &str,
    resource_id: i64,
    kind: Kind,
    digest: &str,
) -> Result<Option<usize>> {
    if !crate::rag::vectors_path(home).is_file() {
        return Ok(None);
    }
    let con = open(home)?;
    match con.query_row(
        "SELECT chunks FROM media_index WHERE model = ? AND resource_id = ? AND kind = ? AND digest = ?",
        rusqlite::params![model, resource_id, kind.name(), digest],
        |r| r.get::<_, i64>(0),
    ) {
        Ok(n) => Ok(Some(usize::try_from(n).unwrap_or(0))),
        Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
        Err(e) => Err(sql_error(&e)),
    }
}

/// A file's stretches of one kind, in place of those it had.
pub fn keep(
    home: &Path,
    model: &str,
    resource_id: i64,
    kind: Kind,
    digest: &str,
    pieces: &[Piece],
) -> Result<()> {
    let mut con = open(home)?;
    let tx = con.transaction().map_err(|e| sql_error(&e))?;
    tx.execute(
        "DELETE FROM media_chunks WHERE model = ? AND resource_id = ? AND kind = ?",
        rusqlite::params![model, resource_id, kind.name()],
    )
    .map_err(|e| sql_error(&e))?;
    for p in pieces {
        let blob: Vec<u8> = p.vector.iter().flat_map(|x| x.to_le_bytes()).collect();
        tx.execute(
            "INSERT INTO media_chunks(model, resource_id, kind, t0, t1, key, vector) VALUES (?, ?, ?, ?, ?, ?, ?)",
            rusqlite::params![model, resource_id, kind.name(), p.t0, p.t1, p.key, blob],
        )
        .map_err(|e| sql_error(&e))?;
    }
    tx.execute(
        "INSERT INTO media_index(model, resource_id, kind, digest, chunks, at) VALUES (?, ?, ?, ?, ?, ?) \
         ON CONFLICT(model, resource_id, kind) DO UPDATE SET digest = excluded.digest, chunks = excluded.chunks, \
         at = excluded.at",
        rusqlite::params![
            model,
            resource_id,
            kind.name(),
            digest,
            i64::try_from(pieces.len()).unwrap_or(i64::MAX),
            fusion_catalogue::clock::time()
        ],
    )
    .map_err(|e| sql_error(&e))?;
    tx.commit().map_err(|e| sql_error(&e))
}

/// How many files of each kind an index has.
pub fn counts(home: &Path, model: &str) -> Result<BTreeMap<Kind, usize>> {
    let mut out: BTreeMap<Kind, usize> = Kind::ALL.into_iter().map(|k| (k, 0)).collect();
    if !crate::rag::vectors_path(home).is_file() {
        return Ok(out);
    }
    let con = open(home)?;
    let mut stmt = con
        .prepare("SELECT kind, COUNT(DISTINCT resource_id) FROM media_chunks WHERE model = ? GROUP BY kind")
        .map_err(|e| sql_error(&e))?;
    let rows = stmt
        .query_map(rusqlite::params![model], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
        })
        .map_err(|e| sql_error(&e))?;
    for row in rows {
        let (kind, n) = row.map_err(|e| sql_error(&e))?;
        if let Some(k) = Kind::of(&kind) {
            out.insert(k, usize::try_from(n).unwrap_or(0));
        }
    }
    Ok(out)
}

/// One vector of a file (the first of its kind, or the stretch `t` seconds is in), to find others like it.
pub fn vector_of(
    home: &Path,
    model: &str,
    resource_id: i64,
    kind: Option<Kind>,
    t: Option<f64>,
) -> Result<Option<Vec<f32>>> {
    if !crate::rag::vectors_path(home).is_file() {
        return Ok(None);
    }
    let con = open(home)?;
    let got = con.query_row(
        "SELECT vector FROM media_chunks WHERE model = ?1 AND resource_id = ?2 AND (?3 = '' OR kind = ?3) \
         ORDER BY CASE WHEN ?4 IS NULL OR t0 IS NULL THEN 0 WHEN ?4 >= t0 AND ?4 < t1 THEN 0 \
         ELSE MIN(ABS(t0 - ?4), ABS(t1 - ?4)) END, rowid LIMIT 1",
        rusqlite::params![model, resource_id, kind.map_or("", Kind::name), t],
        |r| r.get::<_, Vec<u8>>(0),
    );
    match got {
        Ok(blob) => Ok(Some(
            blob.as_chunks::<4>()
                .0
                .iter()
                .map(|b| f32::from_le_bytes(*b))
                .collect(),
        )),
        Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
        Err(e) => Err(sql_error(&e)),
    }
}

/// A picture, or a stretch of a video or a recording, found.
#[derive(Debug, Clone, PartialEq)]
pub struct Hit {
    pub kind: Kind,
    pub resource_id: i64,
    /// The recording behind it, if any.
    pub media_id: Option<i64>,
    pub name: String,
    pub title: String,
    pub dated: Option<f64>,
    pub t0: Option<f64>,
    pub t1: Option<f64>,
    /// A video's keyframe that shows it.
    pub key: String,
    pub score: f64,
}

/// The stretches of one kind closest to a vector, best first, at most `per_file` of one file; `only`: among these
/// files (None: every file whose state is ok).
#[expect(
    clippy::too_many_arguments,
    reason = "a search is what it looks in, what for, and how many"
)]
pub fn search(
    st: &Store,
    home: &Path,
    model: &str,
    qv: &[f32],
    kind: Kind,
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
            table: "media_chunks",
            owner: "resource_id",
            model,
            kind: Some(kind.name()),
        },
        qv,
        |r| only.is_none_or(|o| o.contains(&r)),
        k,
        per_file,
    )?;
    let mut stmt = con
        .prepare(&format!(
            "SELECT resource_id, t0, t1, key, vector FROM media_chunks WHERE {} AND kind = ?3 ORDER BY rowid",
            crate::coarse::narrowed(near.is_some())
        ))
        .map_err(|e| sql_error(&e))?;
    let mut rows = stmt
        .query(rusqlite::params![model, near, kind.name()])
        .map_err(|e| sql_error(&e))?;
    // (score, file, from, to, key): every file's best few, so one long video can't push the others out
    type Found = (f64, i64, Option<f64>, Option<f64>, String);
    let mut best: HashMap<i64, Vec<Found>> = HashMap::new();
    while let Some(r) = rows.next().map_err(|e| sql_error(&e))? {
        let rid: i64 = r.get(0).map_err(|e| sql_error(&e))?;
        if only.is_some_and(|o| !o.contains(&rid)) {
            continue;
        }
        let blob: Vec<u8> = r.get(4).map_err(|e| sql_error(&e))?;
        if blob.len() != qv.len() * 4 {
            continue;
        }
        let dot: f64 = blob
            .as_chunks::<4>()
            .0
            .iter()
            .map(|b| f32::from_le_bytes(*b))
            .zip(qv)
            .map(|(a, b)| f64::from(a) * f64::from(*b))
            .sum();
        let list = best.entry(rid).or_default();
        let place = list.partition_point(|h| h.0 >= dot);
        if place < per_file {
            list.insert(
                place,
                (
                    dot,
                    rid,
                    r.get(1).map_err(|e| sql_error(&e))?,
                    r.get(2).map_err(|e| sql_error(&e))?,
                    r.get(3).map_err(|e| sql_error(&e))?,
                ),
            );
            list.truncate(per_file);
        }
    }
    let mut all: Vec<Found> = best.into_values().flatten().collect();
    all.sort_by(|a, b| {
        b.0.total_cmp(&a.0)
            .then(a.1.cmp(&b.1))
            .then(a.2.unwrap_or(0.0).total_cmp(&b.2.unwrap_or(0.0)))
    });
    // (a file deleted, or gone, since it was read is left out: some more are looked up than asked for)
    all.truncate(k.saturating_mul(4).max(50));
    let ids: Vec<i64> = all.iter().map(|h| h.1).collect();
    let live: HashMap<i64, pycompat::Dict> = db::all(
        st,
        "SELECT r.id, r.media_id, COALESCE(m.name, r.name) AS name, COALESCE(m.title, r.title) AS title, \
         COALESCE(m.dated, r.dated) AS dated FROM resources r LEFT JOIN media m ON m.id = r.media_id \
         WHERE r.state = 'ok' AND r.id IN (SELECT value FROM json_each(?))",
        &[s(db::ids_json(&ids))],
    )?
    .into_iter()
    .filter_map(|r| db::i(at(&r, "id")).map(|i| (i, r)))
    .collect();
    let mut out = Vec::new();
    for (score, rid, t0, t1, key) in all {
        let Some(m) = live.get(&rid) else {
            continue;
        };
        let txt = |k: &str| match at(m, k) {
            Py::None => String::new(),
            v => v.to_str(),
        };
        out.push(Hit {
            kind,
            resource_id: rid,
            media_id: db::i(at(m, "media_id")),
            name: txt("name"),
            title: txt("title"),
            dated: crate::py::number(at(m, "dated")),
            t0,
            t1,
            key,
            score: pycompat::round_float(score, 4),
        });
        if out.len() >= k {
            break;
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn media_go_under_a_model_that_sees() {
        let full = format!("fastembed:{GEMMA}");
        assert_eq!(model_for(&full), full);
        assert_eq!(model_for(&format!("{full}-256d")), format!("{full}-256d"));
        assert_eq!(model_for(&format!("{full}+mine")), full);
        assert_eq!(model_for("fastembed:google/embeddinggemma-300m"), full);
        assert_eq!(model_for("ai:openai:text-embedding-3-small"), full);
    }

    #[test]
    fn stretches_are_kept_replaced_and_found_again() {
        let home = std::env::temp_dir().join(format!(
            "fusion-rag-media-{}-{}",
            std::process::id(),
            fusion_catalogue::clock::time().to_bits()
        ));
        let piece = |t: f64, v: [f32; 2]| Piece {
            t0: Some(t),
            t1: Some(t + 10.0),
            key: String::new(),
            vector: v.to_vec(),
        };
        let m = "fastembed:x";
        assert_eq!(kept(&home, m, 1, Kind::Sound, "a").ok(), Some(None));
        keep(
            &home,
            m,
            1,
            Kind::Sound,
            "a",
            &[piece(0.0, [1.0, 0.0]), piece(10.0, [0.0, 1.0])],
        )
        .expect("kept");
        assert_eq!(kept(&home, m, 1, Kind::Sound, "a").ok(), Some(Some(2)));
        assert_eq!(kept(&home, m, 1, Kind::Sound, "b").ok(), Some(None));
        assert_eq!(kept(&home, m, 1, Kind::Video, "a").ok(), Some(None));
        // the stretch a time is in, or the nearest one
        let at = |t: f64| {
            vector_of(&home, m, 1, Some(Kind::Sound), Some(t))
                .ok()
                .flatten()
        };
        assert_eq!(at(3.0), Some(vec![1.0, 0.0]));
        assert_eq!(at(12.0), Some(vec![0.0, 1.0]));
        assert_eq!(at(99.0), Some(vec![0.0, 1.0]));
        keep(&home, m, 1, Kind::Sound, "b", &[piece(0.0, [0.0, 1.0])]).expect("kept");
        assert_eq!(
            counts(&home, m)
                .ok()
                .and_then(|c| c.get(&Kind::Sound).copied()),
            Some(1)
        );
        assert_eq!(kept(&home, m, 1, Kind::Sound, "b").ok(), Some(Some(1)));
        let _ = std::fs::remove_dir_all(&home);
    }
}
