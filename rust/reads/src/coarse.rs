//! Searching by meaning when there is a lot: a first look that picks the few thousand passages worth comparing in
//! full. The vectors stay in `vectors.db` as they are; this keeps one bit per number of each in memory (above or
//! below the average there: 1 million passages of 768 numbers are 100 MB), scores them all against the question
//! with a table per byte, and the caller compares the best of those exactly, so the scores and their order are the
//! real ones. Under [`ENOUGH`] passages nothing is kept and everything is compared, as before.
//!
//! What's kept follows the file: each search asks the index which passages there are, reads the new ones and drops
//! those gone. Nothing is written, and nothing here outlives the program.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use fusion_config::Result;
use rusqlite::{Connection, OptionalExtension};

use crate::rag::sql_error;

/// With fewer passages than this, comparing them all takes a moment.
pub const ENOUGH: i64 = 40_000;
/// Vectors the average is taken over.
const SAMPLE: usize = 4096;
/// Passages compared in full for each one asked for, and at least this many.
const OVER: usize = 40;
const LEAST: usize = 1500;

/// Which vectors: a table of `vectors.db`, the column saying whose each is, the model, and one kind when the table
/// has several.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Which<'a> {
    pub table: &'a str,
    pub owner: &'a str,
    pub model: &'a str,
    pub kind: Option<&'a str>,
}

impl Which<'_> {
    fn sql(&self, what: &str) -> String {
        format!(
            "SELECT {what} FROM {} WHERE model = ?1 AND (?2 IS NULL{})",
            self.table,
            if self.kind.is_some() {
                " OR kind = ?2"
            } else {
                ""
            }
        )
    }
}

#[derive(Default)]
struct Kept {
    /// Bytes per passage.
    width: usize,
    mean: Vec<f32>,
    rows: Vec<i64>,
    owners: Vec<i64>,
    bits: Vec<u8>,
}

fn floats(blob: &[u8]) -> impl Iterator<Item = f32> + '_ {
    blob.as_chunks::<4>()
        .0
        .iter()
        .map(|b| f32::from_le_bytes(*b))
}

impl Kept {
    /// One bit for each number: above the average or not.
    fn push(&mut self, row: i64, owner: i64, v: &[u8]) {
        self.rows.push(row);
        self.owners.push(owner);
        let at = self.bits.len();
        self.bits.resize(at + self.width, 0);
        for (i, (x, m)) in floats(v).zip(&self.mean).enumerate() {
            if x > *m {
                self.bits[at + i / 8] |= 1 << (i % 8);
            }
        }
    }

    /// Up to date with the file: the passages there now, the new ones read.
    fn follow(&mut self, con: &Connection, w: &Which<'_>, dim: usize) -> Result<()> {
        let e = |e: rusqlite::Error| sql_error(&e);
        let now: Vec<(i64, i64)> = con
            .prepare(&w.sql(&format!("rowid, {}", w.owner)))
            .map_err(e)?
            .query_map(rusqlite::params![w.model, w.kind], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .map_err(e)?
            .collect::<rusqlite::Result<_>>()
            .map_err(e)?;
        if self.mean.len() != dim {
            *self = Kept {
                width: dim.div_ceil(8),
                mean: vec![0.0; dim],
                ..Kept::default()
            };
            let mut n = 0f32;
            let step = (now.len() / SAMPLE).max(1);
            let mut one = con
                .prepare(&format!("SELECT vector FROM {} WHERE rowid = ?", w.table))
                .map_err(e)?;
            for (row, _) in now.iter().step_by(step) {
                let v: Vec<u8> = one.query_row([row], |r| r.get(0)).map_err(e)?;
                if v.len() == dim * 4 {
                    n += 1.0;
                    self.mean
                        .iter_mut()
                        .zip(floats(&v))
                        .for_each(|(m, x)| *m += x);
                }
            }
            self.mean.iter_mut().for_each(|m| *m /= n.max(1.0));
        }
        let had: HashSet<(i64, i64)> = self
            .rows
            .iter()
            .copied()
            .zip(self.owners.iter().copied())
            .collect();
        let there: HashSet<(i64, i64)> = now.iter().copied().collect();
        if had.iter().any(|x| !there.contains(x)) {
            let old = std::mem::take(self);
            self.width = old.width;
            self.mean = old.mean;
            for (i, (r, o)) in old.rows.into_iter().zip(old.owners).enumerate() {
                if there.contains(&(r, o)) {
                    self.rows.push(r);
                    self.owners.push(o);
                    self.bits
                        .extend_from_slice(&old.bits[i * self.width..(i + 1) * self.width]);
                }
            }
        }
        let new = now.iter().filter(|x| !had.contains(x)).count();
        if new == 0 {
            return Ok(());
        }
        // all of them in one pass when most are new, else each by its number
        let mut take = |r: &rusqlite::Row<'_>| -> rusqlite::Result<()> {
            let (row, owner): (i64, i64) = (r.get(0)?, r.get(1)?);
            let v = r.get_ref(2)?.as_blob()?;
            if v.len() == dim * 4 && !had.contains(&(row, owner)) {
                self.push(row, owner, v);
            }
            Ok(())
        };
        if new * 4 > now.len() {
            let mut all = con
                .prepare(&w.sql(&format!("rowid, {}, vector", w.owner)))
                .map_err(e)?;
            let mut rows = all.query(rusqlite::params![w.model, w.kind]).map_err(e)?;
            while let Some(r) = rows.next().map_err(e)? {
                take(r).map_err(e)?;
            }
        } else {
            let mut one = con
                .prepare(&format!(
                    "SELECT rowid, {}, vector FROM {} WHERE rowid = ?",
                    w.owner, w.table
                ))
                .map_err(e)?;
            for (row, _) in now.iter().filter(|x| !had.contains(x)) {
                let mut rows = one.query([row]).map_err(e)?;
                if let Some(r) = rows.next().map_err(e)? {
                    take(r).map_err(e)?;
                }
            }
        }
        Ok(())
    }

    /// The passages nearest by their bits, best first: at most `want`, at most `each` of one owner.
    fn nearest(
        &self,
        qv: &[f32],
        only: impl Fn(i64) -> bool + Sync,
        want: usize,
        each: usize,
    ) -> Vec<i64> {
        // what each byte of a passage adds to its score, for each of its 256 values
        let tables: Vec<[f32; 256]> = qv
            .chunks(8)
            .map(|q| {
                let mut t = [0f32; 256];
                for (b, x) in t.iter_mut().enumerate() {
                    *x = q
                        .iter()
                        .enumerate()
                        .map(|(i, v)| if b >> i & 1 == 1 { *v } else { -*v })
                        .sum();
                }
                t
            })
            .collect();
        let threads = std::thread::available_parallelism()
            .map_or(1, std::num::NonZero::get)
            .min(8);
        let part = self.rows.len().div_ceil(threads).max(1);
        // more than are wanted, so one long file's don't use up all the places
        let keep = want.saturating_mul(4);
        let mut best: Vec<(f32, usize)> = std::thread::scope(|s| {
            let work: Vec<_> = (0..threads)
                .map(|n| {
                    let (tables, only) = (&tables, &only);
                    s.spawn(move || {
                        let (from, to) = (n * part, ((n + 1) * part).min(self.rows.len()));
                        let mut out: Vec<(f32, usize)> = Vec::new();
                        for i in from..to {
                            if !only(self.owners[i]) {
                                continue;
                            }
                            let b = &self.bits[i * self.width..(i + 1) * self.width];
                            let score = b.iter().zip(tables).map(|(b, t)| t[usize::from(*b)]).sum();
                            out.push((score, i));
                            if out.len() >= keep * 4 {
                                cut(&mut out, keep);
                            }
                        }
                        cut(&mut out, keep);
                        out
                    })
                })
                .collect();
            work.into_iter()
                .flat_map(|w| w.join().unwrap_or_default())
                .collect()
        });
        best.sort_unstable_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
        let mut per: HashMap<i64, usize> = HashMap::new();
        best.into_iter()
            .filter(|(_, i)| {
                let n = per.entry(self.owners[*i]).or_insert(0);
                *n += 1;
                *n <= each
            })
            .take(want)
            .map(|(_, i)| self.rows[i])
            .collect()
    }
}

fn cut(v: &mut Vec<(f32, usize)>, keep: usize) {
    if v.len() > keep {
        v.select_nth_unstable_by(keep, |a, b| b.0.total_cmp(&a.0));
        v.truncate(keep);
    }
}

/// The rows to compare: `?1` is the model, `?2` what [`rows`] gave.
pub fn narrowed(near: bool) -> &'static str {
    if near {
        "rowid IN (SELECT value FROM json_each(?2)) AND +model = ?1"
    } else {
        "model = ?1 AND ?2 IS NULL"
    }
}

type Key = (PathBuf, String, String, Option<String>);
type Shared = Arc<Mutex<Kept>>;
static KEPT: Mutex<Vec<(Key, Shared)>> = Mutex::new(Vec::new());
/// Sets of vectors kept at once (recordings, files, pictures, sounds, of the model in use and one before it).
const SETS: usize = 6;

/// The rows of `which` worth comparing with `qv` in full, as a JSON list for `rowid IN (SELECT value FROM
/// json_each(?))`; None: all of them (there aren't many). `k`: passages wanted in the end, `each`: at most this
/// many of one owner.
pub fn rows(
    con: &Connection,
    home: &Path,
    which: &Which<'_>,
    qv: &[f32],
    only: impl Fn(i64) -> bool + Sync,
    k: usize,
    each: usize,
) -> Result<Option<String>> {
    rows_from(con, home, which, qv, only, k, each, ENOUGH)
}

#[expect(
    clippy::too_many_arguments,
    reason = "what is searched, what for, how many"
)]
fn rows_from(
    con: &Connection,
    home: &Path,
    w: &Which<'_>,
    qv: &[f32],
    only: impl Fn(i64) -> bool + Sync,
    k: usize,
    each: usize,
    enough: i64,
) -> Result<Option<String>> {
    // (whether there are that many, without counting them all)
    let many: Option<i64> = con
        .query_row(
            &format!("{} LIMIT 1 OFFSET {enough}", w.sql("1")),
            rusqlite::params![w.model, w.kind],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| sql_error(&e))?;
    if many.is_none() {
        return Ok(None);
    }
    let key: Key = (
        home.to_path_buf(),
        w.table.to_string(),
        w.model.to_string(),
        w.kind.map(str::to_string),
    );
    let kept = {
        let mut all = KEPT.lock().unwrap_or_else(PoisonError::into_inner);
        let had = all
            .iter()
            .position(|(k, _)| *k == key)
            .map(|i| all.remove(i).1);
        let one = had.unwrap_or_default();
        // the last used at the end; the first goes when there are too many
        all.push((key, one.clone()));
        if all.len() > SETS {
            all.remove(0);
        }
        one
    };
    let mut kept = kept.lock().unwrap_or_else(PoisonError::into_inner);
    kept.follow(con, w, qv.len())?;
    let want = k.saturating_mul(OVER).max(LEAST);
    let found = kept.nearest(qv, only, want, each.saturating_mul(16).max(32));
    Ok(Some(format!(
        "[{}]",
        found
            .iter()
            .map(i64::to_string)
            .collect::<Vec<_>>()
            .join(",")
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIM: usize = 128;

    struct Dice(u64);
    impl Dice {
        /// About normal, around 0.
        fn roll(&mut self) -> f32 {
            (0..4)
                .map(|_| {
                    self.0 ^= self.0 << 13;
                    self.0 ^= self.0 >> 7;
                    self.0 ^= self.0 << 17;
                    (self.0 >> 40) as f32 / (1u64 << 24) as f32 - 0.5
                })
                .sum()
        }
    }

    fn unit(v: Vec<f32>) -> Vec<f32> {
        let n = v.iter().map(|x| x * x).sum::<f32>().sqrt();
        v.into_iter().map(|x| x / n).collect()
    }

    fn bytes(v: &[f32]) -> Vec<u8> {
        v.iter().flat_map(|x| x.to_le_bytes()).collect()
    }

    /// Passages about 40 things, all leaning one way as real embeddings do.
    fn passage(d: &mut Dice, topics: &[Vec<f32>], n: usize) -> Vec<f32> {
        let t = &topics[n % topics.len()];
        unit((0..DIM).map(|i| 0.6 + t[i] + 0.8 * d.roll()).collect())
    }

    #[test]
    fn the_first_look_finds_what_comparing_all_finds() -> Result<()> {
        let e = |e: rusqlite::Error| sql_error(&e);
        let con = Connection::open_in_memory().map_err(e)?;
        con.execute_batch("CREATE TABLE c (model TEXT, file INTEGER, vector BLOB); CREATE INDEX c_by ON c(model, file); BEGIN")
            .map_err(e)?;
        let mut d = Dice(88172645463325252);
        let topics: Vec<Vec<f32>> = (0..40)
            .map(|_| (0..DIM).map(|_| d.roll()).collect())
            .collect();
        let mut all = Vec::new();
        for n in 0..6000 {
            let v = passage(&mut d, &topics, n);
            con.execute(
                "INSERT INTO c VALUES ('m', ?, ?)",
                rusqlite::params![n as i64 / 5, bytes(&v)],
            )
            .map_err(e)?;
            all.push(v);
        }
        con.execute("INSERT INTO c VALUES ('other', 1, x'00')", [])
            .map_err(e)?;
        let w = Which {
            table: "c",
            owner: "file",
            model: "m",
            kind: None,
        };
        let home = Path::new("a test's own");
        let look = |q: &[f32], only: Option<i64>, enough| -> Result<Option<Vec<i64>>> {
            Ok(rows_from(
                &con,
                home,
                &w,
                q,
                |f| only.is_none_or(|o| f == o),
                5,
                5,
                enough,
            )?
            .map(|t| serde_json::from_str(&t).unwrap_or_default()))
        };
        assert_eq!(
            look(&all[0], None, 6000)?,
            None,
            "not many: all are compared"
        );
        let (mut hit, mut asked) = (0, 0);
        for q in 0..20 {
            let q = passage(&mut d, &topics, q);
            let mut exact: Vec<(f32, i64)> = all
                .iter()
                .enumerate()
                .map(|(i, v)| (v.iter().zip(&q).map(|(a, b)| a * b).sum(), i as i64 + 1))
                .collect();
            exact.sort_by(|a, b| b.0.total_cmp(&a.0));
            let found = look(&q, None, 100)?.unwrap_or_default();
            assert!(found.len() <= LEAST);
            asked += 10;
            hit += exact[..10]
                .iter()
                .filter(|(_, i)| found.contains(i))
                .count();
        }
        assert!(hit * 100 >= asked * 98, "{hit} of {asked}");
        // among one file's only
        let mut mine = look(&all[0], Some(7), 100)?.unwrap_or_default();
        mine.sort_unstable();
        assert_eq!(mine, [36, 37, 38, 39, 40]);
        // it follows the file: one gone, one new
        con.execute("DELETE FROM c WHERE rowid = 36", [])
            .map_err(e)?;
        con.execute(
            "INSERT INTO c(rowid, model, file, vector) VALUES (9000, 'm', 7, ?)",
            [bytes(&all[0])],
        )
        .map_err(e)?;
        let mine = look(&all[0], Some(7), 100)?.unwrap_or_default();
        assert_eq!(mine[0], 9000, "the same words come first");
        assert!(!mine.contains(&36) && mine.len() == 5);
        Ok(())
    }
}
