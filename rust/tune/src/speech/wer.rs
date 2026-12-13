//! Word error rate (and characters'): the words a transcript gets wrong (swapped, missing, extra) over the words
//! the corrected line has, after both are put the same way (lower case, no punctuation, single spaces), as
//! Whisper's papers count it.

use serde::{Deserialize, Serialize};

/// Lower case, punctuation and symbols out (letters, digits and marks of every script kept, and an apostrophe
/// inside a word), spaces collapsed.
pub fn normalize(s: &str) -> String {
    let lower = s.to_lowercase();
    let chars: Vec<char> = lower.chars().collect();
    let mut out = String::with_capacity(lower.len());
    for (i, c) in chars.iter().enumerate() {
        let inside = |j: usize| chars.get(j).is_some_and(|c| c.is_alphanumeric());
        let keep = c.is_alphanumeric()
            || is_mark(*c)
            || ((*c == '\'' || *c == '’') && i > 0 && inside(i - 1) && inside(i + 1));
        if keep {
            out.push(if *c == '’' { '\'' } else { *c });
        } else {
            out.push(' ');
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Combining marks (Urdu's and Hindi's vowel signs, accents written apart): part of a word.
fn is_mark(c: char) -> bool {
    matches!(c as u32, 0x0300..=0x036F | 0x0610..=0x061A | 0x064B..=0x065F | 0x0670 | 0x06D6..=0x06ED | 0x0900..=0x0903 | 0x093A..=0x094F | 0x0951..=0x0957 | 0x0962..=0x0963)
}

/// The edits that turn `hyp` into `reference`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Count {
    /// Words (or characters) in the reference.
    pub n: usize,
    pub sub: usize,
    pub del: usize,
    pub ins: usize,
}

impl Count {
    pub fn errors(&self) -> usize {
        self.sub + self.del + self.ins
    }

    /// The rate (0 when there's nothing to compare: neither has a word).
    pub fn rate(&self) -> f64 {
        if self.n == 0 {
            return if self.ins == 0 { 0.0 } else { 1.0 };
        }
        self.errors() as f64 / self.n as f64
    }

    pub fn add(&mut self, o: Count) {
        self.n += o.n;
        self.sub += o.sub;
        self.del += o.del;
        self.ins += o.ins;
    }
}

/// Levenshtein between two sequences, with which kind each edit is.
pub fn align<T: PartialEq>(r: &[T], h: &[T]) -> Count {
    // (cost, sub, del, ins) per cell of the last row
    let mut prev: Vec<(usize, usize, usize, usize)> = (0..=h.len()).map(|j| (j, 0, 0, j)).collect();
    for i in 1..=r.len() {
        let mut cur = Vec::with_capacity(h.len() + 1);
        cur.push((i, 0, i, 0));
        for j in 1..=h.len() {
            let same = r[i - 1] == h[j - 1];
            let d = prev[j - 1];
            let diag = (d.0 + usize::from(!same), d.1 + usize::from(!same), d.2, d.3);
            let up = prev[j];
            let del = (up.0 + 1, up.1, up.2 + 1, up.3);
            let left: (usize, usize, usize, usize) = cur[j - 1];
            let ins = (left.0 + 1, left.1, left.2, left.3 + 1);
            let best = [diag, del, ins]
                .into_iter()
                .min_by_key(|c| c.0)
                .unwrap_or(diag);
            cur.push(best);
        }
        prev = cur;
    }
    let last = prev[h.len()];
    Count {
        n: r.len(),
        sub: last.1,
        del: last.2,
        ins: last.3,
    }
}

/// Word errors of `hyp` against `reference` (both normalized first).
pub fn words(reference: &str, hyp: &str) -> Count {
    let r = normalize(reference);
    let h = normalize(hyp);
    let r: Vec<&str> = r.split_whitespace().collect();
    let h: Vec<&str> = h.split_whitespace().collect();
    align(&r, &h)
}

/// Character errors (spaces left out), for scripts written without them and for near misses.
pub fn chars(reference: &str, hyp: &str) -> Count {
    let r: Vec<char> = normalize(reference).chars().filter(|c| *c != ' ').collect();
    let h: Vec<char> = normalize(hyp).chars().filter(|c| *c != ' ').collect();
    align(&r, &h)
}
