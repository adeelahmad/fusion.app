//! `find`: the stretches of a recording that are the same sound as part of a printed one, from the
//! index's hits voting for (recording, offset).

use std::collections::{BTreeMap, HashSet};

use fusion_config::Result;

use crate::{DT_MAX, FPS, GAP, MIN_DENSITY, MIN_SECONDS, MIN_VOTES, Print, Prints};

/// A stretch found: `[start, end)` seconds of this recording is `[start + shift, end + shift)` of
/// recording `media_id` (start, end rounded to 3 places, shift to 4).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Found {
    pub media_id: i64,
    pub start: f64,
    pub end: f64,
    pub shift: f64,
}

fn round(x: f64, n: usize) -> f64 {
    pycompat::round_float(x, n)
}

/// `find(prints, made, exclude)`: the stretches of a recording (its print) that are the same sound as
/// part of a printed one, longest first, the ones overlapping a longer one left out; recordings in
/// `exclude` aren't looked at.
pub fn find(prints: &Prints, made: &Print, exclude: &[i64]) -> Result<Vec<Found>> {
    if made.h.is_empty() {
        return Ok(Vec::new());
    }
    let hits = prints.hits(&made.h, &made.t)?;
    if hits.is_empty() {
        return Ok(Vec::new());
    }
    let mut docs: Vec<i64> = hits.iter().map(|x| x.0).collect();
    docs.sort_unstable();
    docs.dedup();
    let media = prints.media_of(&docs)?;
    let skip: HashSet<i64> = exclude.iter().copied().collect();
    // votes for (doc, offset): doc * 2^32 + offset + 2^31, as int64
    let mut vote: BTreeMap<i64, i64> = BTreeMap::new();
    for &(d, theirs, ours) in &hits {
        let key = d
            .wrapping_mul(1 << 32)
            .wrapping_add(theirs - ours + (1 << 31));
        *vote.entry(key).or_default() += 1;
    }
    let mut order: Vec<(i64, i64)> = vote.iter().map(|(k, n)| (*k, *n)).collect();
    order.sort_by_key(|&(_, n)| std::cmp::Reverse(n)); // stable: ties in key order
    let mut found: Vec<(Found, i64)> = Vec::new();
    let mut seen: HashSet<(i64, i64)> = HashSet::new();
    for (k, n) in order {
        let total =
            n + vote.get(&(k - 1)).copied().unwrap_or(0) + vote.get(&(k + 1)).copied().unwrap_or(0);
        if total < MIN_VOTES {
            continue;
        }
        let (doc, o) = (k.div_euclid(1 << 32), k.rem_euclid(1 << 32) - (1 << 31));
        let Some(&mid) = media.get(&doc) else {
            continue;
        };
        if skip.contains(&mid) || [-1, 0, 1].iter().any(|d| seen.contains(&(doc, o + d))) {
            continue;
        }
        seen.insert((doc, o));
        let mut times: Vec<i64> = hits
            .iter()
            .filter(|x| x.0 == doc && (x.1 - x.2 - o).abs() <= 1)
            .map(|x| x.2)
            .collect();
        times.sort_unstable();
        // stretches: hits no more than GAP apart
        let mut a = 0;
        for b in 1..=times.len() {
            if b < times.len() && (times[b] - times[b - 1]) as f64 <= GAP * FPS {
                continue;
            }
            let n = (b - a) as i64;
            let start = times[a] as f64 / FPS;
            let end = (times[b - 1] + DT_MAX) as f64 / FPS;
            if n >= MIN_VOTES
                && end - start >= MIN_SECONDS
                && n as f64 / (end - start) >= MIN_DENSITY
            {
                let f = Found {
                    media_id: mid,
                    start: round(start, 3),
                    end: round(end, 3),
                    shift: round(o as f64 / FPS, 4),
                };
                found.push((f, n));
            }
            a = b;
        }
    }
    // longest first (then the most votes)
    found.sort_by(|(x, nx), (y, ny)| {
        (x.start - x.end)
            .partial_cmp(&(y.start - y.end))
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(ny.cmp(nx))
    });
    let mut chosen: Vec<Found> = Vec::new();
    for (m, _) in found {
        if chosen.iter().all(|c| m.end <= c.start || m.start >= c.end) {
            chosen.push(m);
        }
    }
    Ok(chosen)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pycompat::Py;
    use std::path::PathBuf;

    fn scratch(name: &str) -> PathBuf {
        let base = std::env::var_os("TMPDIR").map_or_else(std::env::temp_dir, PathBuf::from);
        let d = base.join(format!("prints-find-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// A print with one hash every `every` frames from frame `from`, hashes counted from `seed`.
    fn print_of(seed: u32, from: u32, n: u32, every: u32) -> Print {
        Print {
            h: (0..n).map(|i| (seed + i) << 4).collect(),
            t: (0..n).map(|i| from + i * every).collect(),
            seconds: f64::from(from + n * every) / FPS,
        }
    }

    #[test]
    fn a_shared_stretch_is_found_where_it_is() {
        let d = scratch("stretch");
        let p = Prints::new(d.join("cat.prints"));
        // recording 10: 200 hashes, one every 20 frames (6 a second) from frame 0
        p.save(10, &Py::None, &print_of(0, 0, 200, 20)).unwrap();
        // this one has hashes 50..150 of it, 1000 frames (8 s) later than there
        let me = Print {
            h: (50..150).map(|i| i << 4).collect(),
            t: (50..150).map(|i| 1000 + i * 20).collect(),
            seconds: 40.0,
        };
        let got = find(&p, &me, &[]).unwrap();
        assert_eq!(got.len(), 1);
        let f = got[0];
        assert_eq!(f.media_id, 10);
        assert_eq!(f.shift, -8.0);
        assert_eq!((f.start, f.end), (16.0, 32.608)); // 2000 / 125 .. (3980 + 96) / 125
        // ... and not when that recording is excluded, or when it's too short
        assert!(find(&p, &me, &[10]).unwrap().is_empty());
        let short = Print {
            h: me.h[..30].to_vec(),
            t: me.t[..30].to_vec(),
            seconds: 5.0,
        };
        assert!(find(&p, &short, &[]).unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn overlapping_stretches_give_way_to_the_longest() {
        let d = scratch("overlap");
        let p = Prints::new(d.join("cat.prints"));
        p.save(1, &Py::None, &print_of(0, 0, 300, 20)).unwrap();
        p.save(2, &Py::None, &print_of(100, 0, 60, 20)).unwrap();
        let me = print_of(0, 0, 300, 20);
        let got = find(&p, &me, &[]).unwrap();
        // recording 1 covers all of it; recording 2's stretch is inside that one
        assert_eq!(got.iter().map(|f| f.media_id).collect::<Vec<_>>(), vec![1]);
        let _ = std::fs::remove_dir_all(&d);
    }
}
