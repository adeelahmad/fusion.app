//! audio.py's timelines: whisper hears compacted audio (the pauses cut out, or only the speech), and
//! subtitles need the original clock.

use crate::numpy::{py_max, py_min};

/// `bisect.bisect_right(a, x)`, CPython's loop as it is (so unsorted lists and NaN go as they go there).
pub fn bisect_right(a: &[f64], x: f64) -> usize {
    let (mut lo, mut hi) = (0usize, a.len());
    while lo < hi {
        let mid = (lo + hi) / 2;
        if x < a[mid] {
            hi = mid;
        } else {
            lo = mid + 1;
        }
    }
    lo
}

/// `bisect.bisect_left(a, x)`.
pub fn bisect_left(a: &[f64], x: f64) -> usize {
    let (mut lo, mut hi) = (0usize, a.len());
    while lo < hi {
        let mid = (lo + hi) / 2;
        if a[mid] < x {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    lo
}

/// `TimeMap(pieces)`: a piecewise map from a compacted timeline (pieces of a source laid back to back)
/// to the source's timeline. No pieces = identity.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TimeMap {
    pub dst: Vec<f64>,
    pub src: Vec<f64>,
    pub len: Vec<f64>,
    pub total: f64,
}

impl TimeMap {
    pub fn new(pieces: impl IntoIterator<Item = (f64, f64)>) -> TimeMap {
        let mut m = TimeMap::default();
        let mut t = 0.0;
        for (a, b) in pieces {
            if b > a {
                m.dst.push(t);
                m.src.push(a);
                m.len.push(b - a);
                t += b - a;
            }
        }
        m.total = t;
        m
    }

    /// `to_original(t, end)` (Python's `__call__`): on a junction a start belongs to the next piece and
    /// an end to the previous one, so a subtitle never stretches across a pause that was cut out.
    pub fn call(&self, t: f64, end: bool) -> f64 {
        if self.dst.is_empty() {
            return t;
        }
        let found = if end {
            bisect_left(&self.dst, t)
        } else {
            bisect_right(&self.dst, t)
        };
        let i = (found as i64 - 1).clamp(0, self.dst.len() as i64 - 1) as usize;
        self.src[i] + py_min(py_max(t - self.dst[i], 0.0), self.len[i])
    }

    /// `job.to_original(t, end)`: the same as [`TimeMap::call`], by the name pipeline.py calls it.
    pub fn to_original(&self, t: f64, end: bool) -> f64 {
        self.call(t, end)
    }

    /// `inverse(t)`: the compacted time of source time t (inside a removed gap: where the next piece
    /// starts).
    pub fn inverse(&self, t: f64) -> f64 {
        if self.dst.is_empty() {
            return t;
        }
        let Some(i) = bisect_right(&self.src, t).checked_sub(1) else {
            return 0.0;
        };
        if t <= self.src[i] + self.len[i] {
            return self.dst[i] + (t - self.src[i]);
        }
        self.dst.get(i + 1).copied().unwrap_or(self.total)
    }
}

/// `speech_pieces(spans, start, end)`: the sample ranges of [start, end) to transcribe: the VAD spans
/// clipped to it, or all of it.
pub fn speech_pieces(spans: Option<&[(i64, i64)]>, start: i64, end: i64) -> Vec<(i64, i64)> {
    let Some(spans) = spans else {
        return if end > start {
            vec![(start, end)]
        } else {
            Vec::new()
        };
    };
    spans
        .iter()
        .map(|&(a, b)| (a.max(start), b.min(end)))
        .filter(|(a, b)| b > a)
        .collect()
}

/// The probe cut may move this far (x probe length) to land on a pause.
pub const SPLIT_WINDOW: (f64, f64) = (0.8, 1.25);

/// `choose_split(target, total, cuts)`: where to end the language probe: the pause nearest `target`
/// (samples) inside SPLIT_WINDOW, else `target` itself. Cutting mid-word garbles the last probe line
/// and the first tail line.
pub fn choose_split(target: i64, total: i64, cuts: impl IntoIterator<Item = i64>) -> i64 {
    let (lo, hi) = (
        target as f64 * SPLIT_WINDOW.0,
        target as f64 * SPLIT_WINDOW.1,
    );
    let mut best: Option<i64> = None;
    for c in cuts {
        if lo <= c as f64 && c as f64 <= hi && 0 < c && c < total {
            // min() keeps the first of equals
            if best.is_none_or(|b| (c - target).abs() < (b - target).abs()) {
                best = Some(c);
            }
        }
    }
    best.unwrap_or(target.min(total))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn junctions_belong_to_the_next_piece_for_starts() {
        let m = TimeMap::new([(1.0, 3.0), (5.0, 6.0)]);
        assert_eq!(m.call(2.0, false), 5.0);
        assert_eq!(m.call(2.0, true), 3.0);
        assert_eq!(m.call(0.5, false), 1.5);
        assert_eq!(m.call(9.0, false), 6.0);
        assert_eq!(m.inverse(4.0), 2.0);
        assert_eq!(m.inverse(0.0), 0.0);
        assert_eq!(m.inverse(7.0), 3.0);
        assert_eq!(TimeMap::new([]).call(4.5, true), 4.5);
    }

    #[test]
    fn pieces_and_splits() {
        assert_eq!(speech_pieces(None, 5, 3), vec![]);
        assert_eq!(
            speech_pieces(Some(&[(0, 10), (12, 30)]), 5, 20),
            vec![(5, 10), (12, 20)]
        );
        assert_eq!(choose_split(100, 1000, [70, 90, 110, 130]), 90);
        assert_eq!(choose_split(100, 1000, [10]), 100);
        assert_eq!(choose_split(100, 50, []), 50);
    }
}
