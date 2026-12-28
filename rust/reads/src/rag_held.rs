//! The passages' vectors held in memory, for a locked database (ADR-150). A search by meaning looks at every vector
//! there is, and unlocking all of them each time takes about ten times as long as reading them. So they're read once,
//! kept as one byte a number (a quarter of their size), and read again only after something changed them. The best of
//! these are then looked up and scored exactly.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};

use rusqlite::{Connection, Result};

/// One model's passages, in the order of the table.
struct Held {
    rowids: Vec<i64>,
    media: Vec<i64>,
    /// What one step of a number stands for, for each passage.
    steps: Vec<f32>,
    /// Every passage's numbers, one after the other.
    numbers: Vec<i8>,
    dim: usize,
    /// Passages of another length (an older setting of the model): always looked up.
    odd: Vec<(i64, i64)>,
}

/// One database: a connection that notices changes others make, and what's held of each model.
struct Base {
    watch: Connection,
    version: i64,
    models: HashMap<String, Arc<Held>>,
}

static BASES: LazyLock<Mutex<HashMap<PathBuf, Base>>> = LazyLock::new(Mutex::default);

fn version(con: &Connection) -> Result<i64> {
    con.query_row("PRAGMA data_version", [], |r| r.get(0))
}

fn read(con: &Connection, model: &str) -> Result<Held> {
    let mut held = Held {
        rowids: Vec::new(),
        media: Vec::new(),
        steps: Vec::new(),
        numbers: Vec::new(),
        dim: 0,
        odd: Vec::new(),
    };
    let mut stmt =
        con.prepare("SELECT rowid, media_id, vector FROM chunks WHERE model = ? ORDER BY rowid")?;
    let mut rows = stmt.query([model])?;
    while let Some(r) = rows.next()? {
        let (rowid, media): (i64, i64) = (r.get(0)?, r.get(1)?);
        let v: Vec<f32> = r
            .get_ref(2)?
            .as_blob()?
            .as_chunks::<4>()
            .0
            .iter()
            .map(|b| f32::from_le_bytes(*b))
            .collect();
        if held.rowids.is_empty() {
            held.dim = v.len();
        }
        if v.len() != held.dim {
            held.odd.push((rowid, media));
            continue;
        }
        let step = v.iter().fold(0f32, |m, x| m.max(x.abs())) / 127.0;
        held.rowids.push(rowid);
        held.media.push(media);
        held.steps.push(step);
        held.numbers.extend(v.iter().map(|x| {
            if step > 0.0 {
                #[expect(
                    clippy::cast_possible_truncation,
                    reason = "between -127 and 127 by the step"
                )]
                let n = (x / step).round() as i8;
                n
            } else {
                0
            }
        }));
    }
    Ok(held)
}

/// What's held of a model, read again when the database changed since.
fn held(path: &Path, model: &str) -> Result<Arc<Held>> {
    let mut bases = BASES.lock().unwrap_or_else(|e| e.into_inner());
    // (another file in its place, as after a restore: the old connection would never notice)
    if !path.is_file() {
        bases.remove(path);
    }
    let fresh = match bases.get_mut(path) {
        Some(b) => {
            let now = version(&b.watch)?;
            if b.version != now {
                b.version = now;
                b.models.clear();
            }
            false
        }
        None => true,
    };
    if fresh {
        let watch = fusion_db::open(path)?;
        watch.busy_timeout(std::time::Duration::from_secs(30))?;
        let base = Base {
            version: version(&watch)?,
            watch,
            models: HashMap::new(),
        };
        bases.insert(path.to_path_buf(), base);
    }
    let Some(base) = bases.get_mut(path) else {
        return Err(rusqlite::Error::InvalidQuery); // (just put there)
    };
    if let Some(h) = base.models.get(model) {
        return Ok(h.clone());
    }
    let h = Arc::new(read(&base.watch, model)?);
    base.models.insert(model.to_string(), h.clone());
    Ok(h)
}

/// The passages most likely among the best `want` for `qv`, by rowid, only of the recordings `take` says yes to.
pub(crate) fn likely(
    path: &Path,
    model: &str,
    qv: &[f32],
    want: usize,
    take: &HashSet<i64>,
) -> Result<Vec<i64>> {
    let h = held(path, model)?;
    let mut out: Vec<i64> = h
        .odd
        .iter()
        .filter(|(_, m)| take.contains(m))
        .map(|(r, _)| *r)
        .collect();
    if h.dim == 0 {
        return Ok(out);
    }
    let mut scored: Vec<(f32, i64)> = h
        .numbers
        .chunks_exact(h.dim)
        .zip(&h.steps)
        .zip(h.media.iter().zip(&h.rowids))
        .filter(|(_, (m, _))| take.contains(m))
        .map(|((v, step), (_, rowid))| {
            let sum: f32 = v.iter().zip(qv).map(|(a, b)| f32::from(*a) * b).sum();
            (sum * step, *rowid)
        })
        .collect();
    // (more than asked for: rounding can swap neighbours, and the exact scores put them right)
    let n = want.saturating_mul(4).max(200);
    if scored.len() > n {
        scored.select_nth_unstable_by(n, |a, b| b.0.total_cmp(&a.0));
        scored.truncate(n);
    }
    out.extend(scored.into_iter().map(|(_, r)| r));
    out.sort_unstable();
    Ok(out)
}

/// Whether this database's vectors are worth holding.
pub(crate) fn wanted(path: &Path) -> bool {
    matches!(fusion_db::kind(path), Ok(fusion_db::Kind::Locked))
}

/// The passages with these rowids: the end of a query that has the model as its first value.
pub(crate) fn only(rowids: &[i64]) -> String {
    let list: Vec<String> = rowids.iter().map(i64::to_string).collect();
    format!("AND rowid IN ({})", list.join(","))
}

#[cfg(test)]
mod tests {
    use rusqlite::params;

    use super::*;

    /// Numbers that look random, the same each time.
    fn vector(seed: u64, dim: usize) -> Vec<f32> {
        let mut x = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
        let v: Vec<f32> = (0..dim)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                (x % 2001) as f32 / 1000.0 - 1.0
            })
            .collect();
        let n = v.iter().map(|x| x * x).sum::<f32>().sqrt();
        v.iter().map(|x| x / n).collect()
    }

    fn put(con: &Connection, media: i64, v: &[f32]) {
        let blob: Vec<u8> = v.iter().flat_map(|x| x.to_le_bytes()).collect();
        con.execute(
            "INSERT INTO chunks(model, media_id, vector) VALUES ('m', ?, ?)",
            params![media, blob],
        )
        .unwrap();
    }

    #[test]
    fn the_best_are_among_the_likely_and_changes_are_seen() {
        let dir = std::env::temp_dir().join(format!("rag-held-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("vectors.db");
        let con = fusion_db::open(&path).unwrap();
        con.execute_batch("PRAGMA journal_mode = WAL; CREATE TABLE chunks(model TEXT, media_id INTEGER, vector BLOB); BEGIN")
            .unwrap();
        let all: Vec<Vec<f32>> = (1..=3000).map(|i| vector(i, 64)).collect();
        for (i, v) in all.iter().enumerate() {
            put(&con, i as i64 % 10, v);
        }
        con.execute_batch("COMMIT").unwrap();
        let every: HashSet<i64> = (0..10).collect();
        for q in 0..20u64 {
            let qv = vector(1_000_000 + q, 64);
            let mut exact: Vec<(f64, i64)> = all
                .iter()
                .enumerate()
                .map(|(i, v)| {
                    let dot = v
                        .iter()
                        .zip(&qv)
                        .map(|(a, b)| f64::from(*a) * f64::from(*b));
                    (dot.sum(), i as i64 + 1)
                })
                .collect();
            exact.sort_by(|a, b| b.0.total_cmp(&a.0));
            let got = likely(&path, "m", &qv, 40, &every).unwrap();
            assert!(exact[..40].iter().all(|(_, r)| got.contains(r)));
        }
        // only the recordings asked for
        let got = likely(&path, "m", &all[0], 40, &HashSet::from([3])).unwrap();
        assert!(!got.is_empty() && got.iter().all(|r| (r - 1) % 10 == 3));
        // one added by someone else, and all gone
        let new = vector(77_777, 64);
        put(&con, 5, &new);
        assert!(likely(&path, "m", &new, 1, &every).unwrap().contains(&3001));
        con.execute("DELETE FROM chunks", []).unwrap();
        assert!(likely(&path, "m", &new, 1, &every).unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
