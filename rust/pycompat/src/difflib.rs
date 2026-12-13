//! `difflib.SequenceMatcher` as CPython 3.11 has it (no `isjunk`): the same matching blocks, opcodes and
//! ratios, so what the original says is alike is alike here too. With `autojunk`, an element of `b` that's
//! in more than 1% of a `b` of 200 or more is left out of the matching (its runs are still extended over).

use std::collections::{HashMap, HashSet};
use std::hash::Hash;

/// A run of equal elements: `a[i..i + size] == b[j..j + size]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Match {
    pub i: usize,
    pub j: usize,
    pub size: usize,
}

/// What turns `a[i1..i2]` into `b[j1..j2]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tag {
    Replace,
    Delete,
    Insert,
    Equal,
}

impl Tag {
    pub fn as_str(self) -> &'static str {
        match self {
            Tag::Replace => "replace",
            Tag::Delete => "delete",
            Tag::Insert => "insert",
            Tag::Equal => "equal",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Opcode {
    pub tag: Tag,
    pub i1: usize,
    pub i2: usize,
    pub j1: usize,
    pub j2: usize,
}

pub struct SequenceMatcher<'a, T: Eq + Hash> {
    a: &'a [T],
    b: &'a [T],
    b2j: HashMap<&'a T, Vec<usize>>,
    blocks: Option<Vec<Match>>,
}

fn ratio_of(matches: usize, length: usize) -> f64 {
    if length == 0 {
        1.0
    } else {
        #[expect(
            clippy::cast_precision_loss,
            reason = "lengths of word lists, as Python's float division"
        )]
        let r = 2.0 * matches as f64 / length as f64;
        r
    }
}

impl<'a, T: Eq + Hash> SequenceMatcher<'a, T> {
    /// `SequenceMatcher(None, a, b, autojunk=autojunk)`.
    pub fn new(a: &'a [T], b: &'a [T], autojunk: bool) -> Self {
        let mut b2j: HashMap<&'a T, Vec<usize>> = HashMap::new();
        for (i, elt) in b.iter().enumerate() {
            b2j.entry(elt).or_default().push(i);
        }
        let n = b.len();
        if autojunk && n >= 200 {
            let ntest = n / 100 + 1;
            b2j.retain(|_, idxs| idxs.len() <= ntest);
        }
        SequenceMatcher {
            a,
            b,
            b2j,
            blocks: None,
        }
    }

    /// The longest matching block in `a[alo..ahi]` and `b[blo..bhi]`: of the longest, the one starting
    /// earliest in `a`, and of those the earliest in `b`.
    pub fn find_longest_match(&self, alo: usize, ahi: usize, blo: usize, bhi: usize) -> Match {
        let (a, b) = (self.a, self.b);
        let (mut besti, mut bestj, mut bestsize) = (alo, blo, 0usize);
        let mut j2len: HashMap<usize, usize> = HashMap::new();
        for (i, ai) in a.iter().enumerate().take(ahi).skip(alo) {
            let mut next: HashMap<usize, usize> = HashMap::new();
            if let Some(js) = self.b2j.get(ai) {
                for &j in js {
                    if j < blo {
                        continue;
                    }
                    if j >= bhi {
                        break;
                    }
                    let k = j
                        .checked_sub(1)
                        .and_then(|p| j2len.get(&p))
                        .copied()
                        .unwrap_or(0)
                        + 1;
                    next.insert(j, k);
                    if k > bestsize {
                        besti = i + 1 - k;
                        bestj = j + 1 - k;
                        bestsize = k;
                    }
                }
            }
            j2len = next;
        }
        // extended by equal elements on each side (no element is junk here: popular ones were only left
        // out of the lookup)
        while besti > alo && bestj > blo && a[besti - 1] == b[bestj - 1] {
            besti -= 1;
            bestj -= 1;
            bestsize += 1;
        }
        while besti + bestsize < ahi
            && bestj + bestsize < bhi
            && a[besti + bestsize] == b[bestj + bestsize]
        {
            bestsize += 1;
        }
        Match {
            i: besti,
            j: bestj,
            size: bestsize,
        }
    }

    /// The matching blocks in order, adjacent ones joined, ending with `(len(a), len(b), 0)`.
    pub fn matching_blocks(&mut self) -> Vec<Match> {
        if let Some(b) = &self.blocks {
            return b.clone();
        }
        let (la, lb) = (self.a.len(), self.b.len());
        let mut queue = vec![(0, la, 0, lb)];
        let mut blocks: Vec<Match> = Vec::new();
        while let Some((alo, ahi, blo, bhi)) = queue.pop() {
            let x = self.find_longest_match(alo, ahi, blo, bhi);
            if x.size > 0 {
                blocks.push(x);
                if alo < x.i && blo < x.j {
                    queue.push((alo, x.i, blo, x.j));
                }
                if x.i + x.size < ahi && x.j + x.size < bhi {
                    queue.push((x.i + x.size, ahi, x.j + x.size, bhi));
                }
            }
        }
        blocks.sort();
        let (mut i1, mut j1, mut k1) = (0, 0, 0);
        let mut joined: Vec<Match> = Vec::new();
        for m in blocks {
            if i1 + k1 == m.i && j1 + k1 == m.j {
                k1 += m.size;
            } else {
                if k1 > 0 {
                    joined.push(Match {
                        i: i1,
                        j: j1,
                        size: k1,
                    });
                }
                (i1, j1, k1) = (m.i, m.j, m.size);
            }
        }
        if k1 > 0 {
            joined.push(Match {
                i: i1,
                j: j1,
                size: k1,
            });
        }
        joined.push(Match {
            i: la,
            j: lb,
            size: 0,
        });
        self.blocks = Some(joined.clone());
        joined
    }

    pub fn opcodes(&mut self) -> Vec<Opcode> {
        let (mut i, mut j) = (0, 0);
        let mut out = Vec::new();
        for m in self.matching_blocks() {
            let tag = if i < m.i && j < m.j {
                Some(Tag::Replace)
            } else if i < m.i {
                Some(Tag::Delete)
            } else if j < m.j {
                Some(Tag::Insert)
            } else {
                None
            };
            if let Some(tag) = tag {
                out.push(Opcode {
                    tag,
                    i1: i,
                    i2: m.i,
                    j1: j,
                    j2: m.j,
                });
            }
            (i, j) = (m.i + m.size, m.j + m.size);
            if m.size > 0 {
                out.push(Opcode {
                    tag: Tag::Equal,
                    i1: m.i,
                    i2: i,
                    j1: m.j,
                    j2: j,
                });
            }
        }
        out
    }

    pub fn ratio(&mut self) -> f64 {
        let matches = self.matching_blocks().iter().map(|m| m.size).sum();
        ratio_of(matches, self.a.len() + self.b.len())
    }

    /// An upper bound on `ratio`: the elements in common, whatever their order.
    pub fn quick_ratio(&self) -> f64 {
        let mut full: HashMap<&T, i64> = HashMap::new();
        for elt in self.b {
            *full.entry(elt).or_insert(0) += 1;
        }
        let mut avail: HashMap<&T, i64> = HashMap::new();
        let mut matches = 0usize;
        for elt in self.a {
            let numb = match avail.get(elt) {
                Some(n) => *n,
                None => full.get(elt).copied().unwrap_or(0),
            };
            avail.insert(elt, numb - 1);
            if numb > 0 {
                matches += 1;
            }
        }
        ratio_of(matches, self.a.len() + self.b.len())
    }

    /// A rougher upper bound: the shorter's length.
    pub fn real_quick_ratio(&self) -> f64 {
        let (la, lb) = (self.a.len(), self.b.len());
        ratio_of(la.min(lb), la + lb)
    }

    /// The elements of `b` left out of the matching as popular (for the tests).
    pub fn popular(&self) -> HashSet<&T> {
        let kept: HashSet<&T> = self.b2j.keys().copied().collect();
        self.b.iter().filter(|e| !kept.contains(e)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(t: &str) -> Vec<String> {
        t.split_whitespace().map(str::to_string).collect()
    }

    #[test]
    fn as_cpython() {
        // values from CPython 3.11
        let (a, b) = (w("a b c d e f g"), w("a x c d y f g z"));
        let mut sm = SequenceMatcher::new(&a, &b, true);
        assert!((sm.ratio() - 0.666_666_666_666_666_6).abs() < 1e-15);
        let ops: Vec<String> = sm
            .opcodes()
            .iter()
            .map(|o| format!("{} {} {} {} {}", o.tag.as_str(), o.i1, o.i2, o.j1, o.j2))
            .collect();
        assert_eq!(
            ops,
            vec![
                "equal 0 1 0 1",
                "replace 1 2 1 2",
                "equal 2 4 2 4",
                "replace 4 5 4 5",
                "equal 5 7 5 7",
                "insert 7 7 7 8"
            ]
        );
        let empty: Vec<String> = Vec::new();
        assert!((SequenceMatcher::new(&empty, &empty, true).ratio() - 1.0).abs() < f64::EPSILON);
    }

    #[test]
    fn popular_elements_with_autojunk() {
        let mut b: Vec<String> = (0..300).map(|i| format!("w{i}")).collect();
        for i in 0..10 {
            b[i * 30] = "the".into();
        }
        let a = b.clone();
        let sm = SequenceMatcher::new(&a, &b, true);
        assert!(sm.popular().contains(&"the".to_string()));
        let sm = SequenceMatcher::new(&a, &b, false);
        assert!(sm.popular().is_empty());
    }
}
