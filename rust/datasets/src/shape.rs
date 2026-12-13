//! The dataset steps' pure work: cutting a selection into passages around what the owner said, scoring topics by
//! their keywords, and a split for a group that's the same every time (a fixed seed), so no recording's rows land in
//! two splits.

use sha2::{Digest, Sha256};

use crate::mask::name_words;
use crate::rows::{Line, Passage, Selection};

/// How passages are cut.
#[derive(Clone, Debug, PartialEq)]
pub struct WindowParams {
    /// The owner's lines a passage holds at most.
    pub lines: usize,
    /// Lines of others kept before the owner's first line (what they were answering).
    pub context: usize,
    /// Characters a passage holds at most (a line is never cut).
    pub max_chars: usize,
    /// A passage needs at least this many characters the owner said.
    pub min_me_chars: usize,
    /// Seconds of silence between lines that start a new passage.
    pub gap_s: f64,
}

impl Default for WindowParams {
    fn default() -> WindowParams {
        WindowParams {
            lines: 6,
            context: 2,
            max_chars: 1600,
            min_me_chars: 60,
            gap_s: 60.0,
        }
    }
}

fn text_of(lines: &[&Line]) -> String {
    lines
        .iter()
        .map(|l| format!("{}: {}", l.label(), l.text))
        .collect::<Vec<_>>()
        .join("\n")
}

fn passage(n: usize, lines: &[&Line]) -> Passage {
    let me_chars = lines
        .iter()
        .filter(|l| l.is_me())
        .map(|l| l.text.chars().count())
        .sum();
    Passage {
        n,
        text: text_of(lines),
        idx0: lines.first().map(|l| l.idx),
        idx1: lines.last().map(|l| l.idx),
        t0: lines.first().and_then(|l| l.t0),
        t1: lines.last().and_then(|l| l.t1.or(l.t0)),
        me_chars,
        ..Passage::default()
    }
}

/// Passages around what the owner said: each opens with up to `context` lines of others before the owner's first
/// line, takes the owner's lines and the others' between them, and closes after `lines` of the owner's, at
/// `max_chars`, or at a silence longer than `gap_s`; at most `context` of others' lines are kept after the owner's
/// last. Passages with less than `min_me_chars` of the owner's are left out.
pub fn windows(sel: &Selection, p: &WindowParams) -> Vec<Passage> {
    let mut out: Vec<Passage> = Vec::new();
    let mut cur: Vec<&Line> = Vec::new();
    let mut me = 0usize;
    let mut chars = 0usize;
    let flush = |cur: &mut Vec<&Line>, out: &mut Vec<Passage>| {
        // others' lines after the owner's last: at most `context`
        if let Some(last_me) = cur.iter().rposition(|l| l.is_me()) {
            cur.truncate((last_me + 1 + p.context).min(cur.len()));
            let ps = passage(out.len(), cur);
            if ps.me_chars >= p.min_me_chars.max(1) {
                out.push(ps);
            }
        }
        cur.clear();
    };
    let lines = &sel.lines;
    for (k, l) in lines.iter().enumerate() {
        if let Some(prev) = cur.last() {
            let gap = match (prev.t1.or(prev.t0), l.t0) {
                (Some(a), Some(b)) => b - a,
                _ => 0.0,
            };
            if gap > p.gap_s {
                flush(&mut cur, &mut out);
                me = 0;
                chars = 0;
            }
        }
        if l.is_me() {
            if cur.is_empty() {
                // what the others said just before (no further back than a silence)
                let mut before: Vec<&Line> = Vec::new();
                for prev in lines[..k].iter().rev() {
                    if prev.is_me() || before.len() >= p.context {
                        break;
                    }
                    let after = before.last().copied().unwrap_or(l);
                    let gap = match (prev.t1.or(prev.t0), after.t0) {
                        (Some(a), Some(b)) => b - a,
                        _ => 0.0,
                    };
                    if gap > p.gap_s {
                        break;
                    }
                    before.push(prev);
                }
                before.reverse();
                chars = before.iter().map(|x| x.text.chars().count() + 10).sum();
                cur.extend(before);
            }
            cur.push(l);
            me += 1;
            chars += l.text.chars().count() + 4;
            if me >= p.lines.max(1) || chars >= p.max_chars {
                flush(&mut cur, &mut out);
                me = 0;
                chars = 0;
            }
        } else if !cur.is_empty() {
            cur.push(l);
            chars += l.text.chars().count() + 10;
            if chars >= p.max_chars {
                flush(&mut cur, &mut out);
                me = 0;
                chars = 0;
            }
        }
    }
    flush(&mut cur, &mut out);
    out
}

/// How often the keywords (words or phrases, case aside) come in `text`, whole words only.
pub fn keyword_hits(text: &str, keywords: &[String]) -> i64 {
    let words: Vec<String> = name_words(text).split(' ').map(str::to_string).collect();
    let mut hits = 0;
    for k in keywords {
        let kw: Vec<String> = name_words(k)
            .split(' ')
            .filter(|w| !w.is_empty())
            .map(str::to_string)
            .collect();
        if kw.is_empty() || kw.len() > words.len() {
            continue;
        }
        hits += words
            .windows(kw.len())
            .filter(|w| *w == kw.as_slice())
            .count() as i64;
    }
    hits
}

/// The split of a group (a recording, a conversation): the first 8 bytes of SHA-256(`<seed>\n<group>`), as a number,
/// mod 10000, against the percentages given (train first, then validation, the rest test). The same seed and group
/// always give the same split.
pub fn split_of(seed: &str, group: &str, train_pct: u32, validation_pct: u32) -> &'static str {
    let h = Sha256::digest(format!("{seed}\n{group}").as_bytes());
    let mut first = [0u8; 8];
    first.copy_from_slice(&h[..8]);
    let b = u64::from_be_bytes(first) % 10_000;
    let train = u64::from(train_pct.min(100)) * 100;
    let validation = train + u64::from(validation_pct.min(100)) * 100;
    if b < train {
        "train"
    } else if b < validation {
        "validation"
    } else {
        "test"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(idx: i64, t0: f64, who: &str, text: &str) -> Line {
        Line {
            idx,
            t0: Some(t0),
            t1: Some(t0 + 2.0),
            who: who.into(),
            text: text.into(),
        }
    }

    #[test]
    fn passages_hold_the_owner_and_what_came_before() {
        let sel = Selection {
            kind: "transcript".into(),
            lines: vec![
                line(0, 0.0, "other 1", "hello there"),
                line(1, 3.0, "other 1", "how is the migration going?"),
                line(
                    2,
                    6.0,
                    "me",
                    "we moved the lineage service to the new cluster last week",
                ),
                line(3, 9.0, "other 2", "and the costs?"),
                line(
                    4,
                    12.0,
                    "me",
                    "about the same, the GPU nodes are the expensive part",
                ),
                line(5, 15.0, "other 1", "ok"),
                line(6, 18.0, "other 1", "thanks"),
                line(7, 21.0, "other 1", "bye"),
                // a long silence: a new passage
                line(
                    8,
                    300.0,
                    "me",
                    "next topic: the review of the data pipeline went well overall",
                ),
            ],
            me_lines: 3,
            others: 2,
            topics: Vec::new(),
        };
        let p = windows(
            &sel,
            &WindowParams {
                lines: 6,
                context: 2,
                min_me_chars: 20,
                ..WindowParams::default()
            },
        );
        assert_eq!(p.len(), 2, "{p:?}");
        assert_eq!((p[0].idx0, p[0].idx1), (Some(0), Some(6)));
        assert!(p[0].text.starts_with(
            "Other 1: hello there\nOther 1: how is the migration going?\nMe: we moved"
        ));
        assert!(
            p[0].text.ends_with("Other 1: ok\nOther 1: thanks"),
            "{}",
            p[0].text
        );
        assert_eq!((p[1].idx0, p[1].idx1, p[1].n), (Some(8), Some(8), 1));
        assert!(p[1].text.starts_with("Me: next topic"));
        // too little of the owner: nothing
        let none = windows(
            &sel,
            &WindowParams {
                min_me_chars: 1000,
                ..WindowParams::default()
            },
        );
        assert!(none.is_empty());
        // one owner line per passage
        let each = windows(
            &sel,
            &WindowParams {
                lines: 1,
                context: 0,
                min_me_chars: 1,
                ..WindowParams::default()
            },
        );
        assert_eq!(each.len(), 3);
        assert!(each.iter().all(|x| x.text.starts_with("Me: ")));
    }

    #[test]
    fn keywords_count_whole_words() {
        let kw = vec![
            "budget".to_string(),
            "action items".to_string(),
            "AI".to_string(),
        ];
        assert_eq!(
            keyword_hits(
                "The budget, the BUDGET and action items; said again: action  items.",
                &kw
            ),
            4
        );
        assert_eq!(keyword_hits("budgetary aims", &kw), 0);
        assert_eq!(keyword_hits("AI and ai", &kw), 2);
    }

    #[test]
    fn splits_are_fixed_by_seed_and_group() {
        let a = split_of("fusion-1", "ck:abc", 80, 10);
        for _ in 0..3 {
            assert_eq!(split_of("fusion-1", "ck:abc", 80, 10), a);
        }
        let mut seen = std::collections::BTreeMap::new();
        for g in 0..2000 {
            *seen
                .entry(split_of("fusion-1", &format!("g{g}"), 80, 10))
                .or_insert(0) += 1;
        }
        let (train, val, test) = (seen["train"], seen["validation"], seen["test"]);
        assert!(
            (1500..1700).contains(&train)
                && (140..260).contains(&val)
                && (140..260).contains(&test),
            "{seen:?}"
        );
        assert_eq!(split_of("s", "g", 100, 0), "train");
        assert_eq!(split_of("s", "g", 0, 0), "test");
    }
}
