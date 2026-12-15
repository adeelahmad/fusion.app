//! Partly transcribed recordings and filling them in (ADR-133).
//!
//! With `only_known_voices` and a collection's "transcribe only these voices" rule, or a "leave these
//! voices out" rule, a run transcribes only some speakers' parts of a recording: the rest is muted
//! before whisper. Such a result's settings carry `voice_rules.applied`. "Transcribe the rest" runs
//! the recording again with `--fill-gaps`: only the spans no line covers are transcribed, and the new
//! lines are merged in among the old ones. The old lines, their corrections, notes, tags, highlights
//! and graph evidence stay as they are (their line numbers move up past the new lines).

use fusion_catalogue::Store;
use fusion_config::Result;
use pycompat::{Dict, Py};

use crate::db::{self, at, i};
use crate::py::{dict, int, s};

/// SQL over `results r`: a recording whose voice rules left parts of it out, not filled in since.
pub const PARTIAL_WHERE: &str = "r.kind = 'ok' AND json_valid(r.settings) \
     AND (COALESCE(json_array_length(r.settings, '$.voice_rules.applied'), 0) > 0 \
          OR COALESCE(json_extract(r.settings, '$.voice_rules.lines_left_out'), 0) > 0) \
     AND json_extract(r.settings, '$.filled_gaps') IS NULL";

/// Tables whose rows point at a line of a recording by its number.
const LINE_REFS: [(&str, &str); 9] = [
    ("edits", "idx"),
    ("line_scores", "idx"),
    ("line_tags", "idx"),
    ("notes", "idx"),
    ("highlights", "idx0"),
    ("highlights", "idx1"),
    ("kg_evidence", "idx"),
    ("kg_claims", "idx"),
    ("segments", "idx"),
];

/// One new line to merge in.
#[derive(Clone, Debug, PartialEq)]
pub struct NewLine {
    pub t0: f64,
    pub t1: f64,
    pub text: String,
    pub speaker: Option<String>,
    pub language: Option<String>,
}

/// Is this recording partly transcribed (its parts left out by voice rules, not filled in since)?
pub fn is_partial(st: &Store, media_id: i64) -> Result<bool> {
    Ok(db::one(
        st,
        &format!("SELECT 1 FROM results r WHERE r.media_id = ? AND {PARTIAL_WHERE}"),
        &[int(media_id)],
    )?
    .is_some())
}

/// Partly transcribed recordings, newest first: id, name, path, duration, lines left out and what
/// left them out. `ids`: only these.
pub fn partial(st: &Store, ids: Option<&[i64]>, limit: i64) -> Result<Vec<Dict>> {
    let mut sql = format!(
        "SELECT m.id, m.name, m.path, m.duration, \
         json_extract(r.settings, '$.voice_rules.lines_left_out') AS lines_left_out, \
         json_extract(r.settings, '$.voice_rules.applied') AS applied \
         FROM results r JOIN media m ON m.id = r.media_id WHERE {PARTIAL_WHERE}"
    );
    let mut args = Vec::new();
    if let Some(ids) = ids {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        sql += &format!(" AND m.id IN ({})", vec!["?"; ids.len()].join(", "));
        args.extend(ids.iter().map(|x| int(*x)));
    }
    sql += " ORDER BY COALESCE(m.birthtime, m.mtime_ns / 1e9) DESC, m.id DESC";
    if limit > 0 {
        sql += &format!(" LIMIT {limit}");
    }
    let mut rows = db::all(st, &sql, &args)?;
    for r in &mut rows {
        let applied = match pycompat::json_loads(&at(r, "applied").to_str()) {
            Ok(v @ Py::List(_)) => v,
            _ => Py::List(Vec::new()),
        };
        db::set(r, "applied", applied);
    }
    Ok(rows)
}

/// How many recordings are partly transcribed.
pub fn count(st: &Store) -> Result<i64> {
    let row = db::one(
        st,
        &format!("SELECT COUNT(*) AS n FROM results r WHERE {PARTIAL_WHERE}"),
        &[],
    )?;
    Ok(row.and_then(|r| i(at(&r, "n"))).unwrap_or(0))
}

/// The times (seconds) of a recording's lines, in order.
pub fn covered(st: &Store, media_id: i64) -> Result<Vec<(f64, f64)>> {
    let rows = db::rows(
        st,
        "SELECT t0, t1 FROM segments WHERE media_id = ? AND t0 IS NOT NULL AND t1 IS NOT NULL ORDER BY t0",
        &[int(media_id)],
    )?;
    Ok(rows
        .iter()
        .filter_map(|r| Some((num(r.first()?)?, num(r.get(1)?)?)))
        .collect())
}

/// A recording's speaker turns (seconds, label) as its catalogue keeps them.
pub fn turns(st: &Store, media_id: i64) -> Result<Vec<(f64, f64, String)>> {
    let rows = db::rows(
        st,
        "SELECT t0, t1, label FROM turns WHERE media_id = ? ORDER BY t0",
        &[int(media_id)],
    )?;
    Ok(rows
        .iter()
        .filter_map(|r| Some((num(r.first()?)?, num(r.get(1)?)?, r.get(2)?.to_str())))
        .collect())
}

fn num(v: &Py) -> Option<f64> {
    match v {
        Py::Float(x) => Some(*x),
        Py::Int(_) => i(v).map(|x| x as f64),
        _ => None,
    }
}

/// How much of `a..b` the covered spans cover (0..1).
pub fn overlap(covered: &[(f64, f64)], a: f64, b: f64) -> f64 {
    let len = b - a;
    if len <= 0.0 {
        return if covered.iter().any(|(x, y)| *x <= a && a <= *y) {
            1.0
        } else {
            0.0
        };
    }
    let mut spans: Vec<(f64, f64)> = covered
        .iter()
        .map(|(x, y)| (x.max(a), y.min(b)))
        .filter(|(x, y)| y > x)
        .collect();
    spans.sort_by(|p, q| p.0.total_cmp(&q.0));
    let (mut total, mut end) = (0.0, a);
    for (x, y) in spans {
        let x = x.max(end);
        if y > x {
            total += y - x;
            end = y;
        }
    }
    total / len
}

/// The new lines that aren't already there: a line mostly inside an old line's time is dropped.
pub fn only_new(covered: &[(f64, f64)], lines: Vec<NewLine>) -> Vec<NewLine> {
    lines
        .into_iter()
        .filter(|l| !l.text.trim().is_empty() && overlap(covered, l.t0, l.t1) < 0.5)
        .collect()
}

/// Where each old line goes and where the new ones go once merged by time. Old lines keep their
/// order; a new line goes before the first old line that starts after it.
fn plan(old: &[(i64, f64)], new: &[NewLine]) -> (Vec<(i64, i64)>, Vec<i64>) {
    let mut new_order: Vec<usize> = (0..new.len()).collect();
    new_order.sort_by(|&a, &b| new[a].t0.total_cmp(&new[b].t0));
    let mut moves = Vec::new();
    let mut slots = vec![0; new.len()];
    let (mut oi, mut ni, mut at_) = (0, 0, 0i64);
    while oi < old.len() || ni < new_order.len() {
        let take_new = match (old.get(oi), new_order.get(ni)) {
            (Some(o), Some(&n)) => new[n].t0 < o.1,
            (None, Some(_)) => true,
            _ => false,
        };
        if take_new {
            slots[new_order[ni]] = at_;
            ni += 1;
        } else {
            moves.push((old[oi].0, at_));
            oi += 1;
        }
        at_ += 1;
    }
    (moves, slots)
}

/// Merge new lines into a recording's transcript by time, keeping every old line as it is. Keeps a
/// version first ("Before transcribing the rest"), so it can be restored. Returns how many lines
/// were added. The caller commits and rewrites the files next to the recording.
pub fn merge(st: &Store, media_id: i64, lines: &[NewLine]) -> Result<i64> {
    if lines.is_empty() {
        return Ok(0);
    }
    crate::versions::ensure_original(st, media_id)?;
    crate::versions::snapshot(
        st,
        media_id,
        "Before transcribing the rest",
        "auto",
        None,
        None,
    )?;
    let old: Vec<(i64, f64)> = db::rows(
        st,
        "SELECT idx, COALESCE(t0, 0) FROM segments WHERE media_id = ? ORDER BY idx",
        &[int(media_id)],
    )?
    .iter()
    .filter_map(|r| Some((i(r.first()?)?, num(r.get(1)?)?)))
    .collect();
    // old lines out of time order (an edit moved one): keep their order, place new lines by the
    // latest start seen so far
    let mut seen = f64::MIN;
    let old: Vec<(i64, f64)> = old
        .into_iter()
        .map(|(idx, t)| {
            seen = seen.max(t);
            (idx, seen)
        })
        .collect();
    let (moves, slots) = plan(&old, lines);
    // highest first: a line's new number is never below its old one, so the slot it moves to is free
    for (from, to) in moves.iter().rev() {
        if from == to {
            continue;
        }
        for (table, col) in LINE_REFS {
            db::exec(
                st,
                &format!("UPDATE {table} SET {col} = ? WHERE media_id = ? AND {col} = ?"),
                &[int(*to), int(media_id), int(*from)],
            )?;
        }
    }
    for (l, idx) in lines.iter().zip(&slots) {
        db::exec(
            st,
            "INSERT INTO segments(media_id, idx, t0, t1, speaker, language, text, translation) \
             VALUES (?, ?, ?, ?, ?, ?, ?, NULL)",
            &[
                int(media_id),
                int(*idx),
                Py::Float(l.t0),
                Py::Float(l.t1),
                l.speaker.as_deref().map_or(Py::None, s),
                l.language.as_deref().map_or(Py::None, s),
                s(&l.text),
            ],
        )?;
    }
    Ok(lines.len() as i64)
}

/// Mark a recording as filled in: it's no longer partly transcribed.
pub fn mark_filled(st: &Store, media_id: i64, added: i64) -> Result<()> {
    db::exec(
        st,
        "UPDATE results SET settings = json_set(CASE WHEN json_valid(settings) THEN settings ELSE '{}' END, \
         '$.filled_gaps', json(?)) WHERE media_id = ?",
        &[
            Py::Str(
                pycompat::json_dumps(
                    &dict([
                        ("at", Py::Float(fusion_catalogue::clock::time())),
                        ("lines_added", int(added)),
                    ]),
                    false,
                )
                .unwrap_or_else(|_| "{}".into()),
            ),
            int(media_id),
        ],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(t0: f64, t1: f64, text: &str) -> NewLine {
        NewLine {
            t0,
            t1,
            text: text.into(),
            speaker: None,
            language: None,
        }
    }

    #[test]
    fn overlap_counts_covered_time_once() {
        let c = [(0.0, 2.0), (1.0, 3.0), (5.0, 6.0)];
        assert!((overlap(&c, 0.0, 4.0) - 0.75).abs() < 1e-9);
        assert_eq!(overlap(&c, 3.0, 5.0), 0.0);
        assert_eq!(overlap(&c, 5.2, 5.8), 1.0);
    }

    #[test]
    fn lines_already_there_are_dropped() {
        let c = [(10.0, 20.0)];
        let kept = only_new(
            &c,
            vec![
                line(0.0, 5.0, "new"),
                line(11.0, 19.0, "again"),
                line(18.0, 30.0, "mostly new"),
                line(40.0, 41.0, "  "),
            ],
        );
        let texts: Vec<&str> = kept.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(texts, ["new", "mostly new"]);
    }

    #[test]
    fn plan_places_new_lines_by_time_and_moves_old_ones_up() {
        let old = [(0, 10.0), (1, 20.0), (2, 30.0)];
        let new = [
            line(25.0, 26.0, "b"),
            line(1.0, 2.0, "a"),
            line(40.0, 41.0, "c"),
        ];
        let (moves, slots) = plan(&old, &new);
        assert_eq!(moves, [(0, 1), (1, 2), (2, 4)]);
        assert_eq!(slots, [3, 0, 5]);
    }

    fn store(name: &str) -> std::sync::Arc<Store> {
        let base = std::env::var("TMPDIR").unwrap_or_else(|_| {
            format!("{}/scratch/tmp", std::env::var("HOME").unwrap_or_default())
        });
        let dir = std::path::Path::new(&base).join(format!("gaps-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap_or_else(|e| panic!("{e}"));
        let path = dir.join("pytts.db").to_string_lossy().into_owned();
        std::sync::Arc::new(
            Store::new(&path)
                .and_then(Store::open)
                .unwrap_or_else(|e| panic!("{e}")),
        )
    }

    fn run(st: &Store, sql: &str) {
        st.with(|db| db.executescript(sql))
            .unwrap_or_else(|e| panic!("{e}"));
    }

    fn texts(st: &Store) -> Vec<String> {
        db::rows(
            st,
            "SELECT text FROM segments WHERE media_id = 1 ORDER BY idx",
            &[],
        )
        .unwrap_or_else(|e| panic!("{e}"))
        .iter()
        .map(|r| r[0].to_str())
        .collect()
    }

    #[test]
    fn merging_keeps_old_lines_their_edits_and_notes() {
        let st = store("merge");
        run(
            &st,
            "INSERT INTO media(id, path, name) VALUES (1, '/x/a.m4a', 'a.m4a');
             INSERT INTO results(media_id, kind, settings) VALUES (1, 'ok',
               '{\"voice_rules\": {\"applied\": [\"Transcribe only Ali\"], \"lines_left_out\": 2}}');
             INSERT INTO segments(media_id, idx, t0, t1, speaker, text) VALUES
               (1, 0, 10, 12, 'S1', 'one'), (1, 1, 20, 22, 'S1', 'two fixed'), (1, 2, 30, 32, 'S1', 'three');
             INSERT INTO edits(media_id, idx, field, old, new, at) VALUES (1, 1, 'text', 'two', 'two fixed', 1);
             INSERT INTO notes(media_id, idx, t, text) VALUES (1, 2, 30, 'a note');",
        );
        assert!(is_partial(&st, 1).unwrap_or(false));
        assert_eq!(count(&st).unwrap_or(0), 1);
        let have = covered(&st, 1).unwrap_or_default();
        let new = only_new(
            &have,
            vec![
                line(0.0, 5.0, "zero"),
                line(20.5, 21.5, "dup"),
                line(25.0, 28.0, "two and a half"),
            ],
        );
        let added = merge(&st, 1, &new).unwrap_or_else(|e| panic!("{e}"));
        mark_filled(&st, 1, added).unwrap_or_else(|e| panic!("{e}"));
        db::commit(&st).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(added, 2);
        assert_eq!(
            texts(&st),
            ["zero", "one", "two fixed", "two and a half", "three"]
        );
        let n = |sql: &str| {
            db::one(&st, sql, &[])
                .unwrap_or_else(|e| panic!("{e}"))
                .and_then(|r| i(at(&r, "n")))
                .unwrap_or(-1)
        };
        assert_eq!(n("SELECT idx AS n FROM edits WHERE media_id = 1"), 2);
        assert_eq!(n("SELECT idx AS n FROM notes WHERE media_id = 1"), 4);
        assert_eq!(
            n("SELECT COUNT(*) AS n FROM versions WHERE media_id = 1"),
            2
        );
        assert!(!is_partial(&st, 1).unwrap_or(true));
        assert!(partial(&st, None, 0).unwrap_or_default().is_empty());
    }
}
