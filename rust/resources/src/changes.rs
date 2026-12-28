//! What came in or changed since another program last asked (`GET /api/changes`, plan P12's `out.changes`). The
//! program keeps the `next` it was given, and asks again with it, so a restart on either side loses nothing. For news
//! as it happens there is `GET /api/events`.

use std::time::{SystemTime, UNIX_EPOCH};

use fusion_catalogue::Store;
use fusion_config::{PyError, Result};
use fusion_reads::{db, py};
use pycompat::Py;

use crate::schema;

const MOST: i64 = 1000;
/// Younger changes wait for the next question: one that started earlier may still be being written.
const SETTLE: f64 = 2.0;

/// `<updated>~<id>` of the last one given.
fn cursor(after: &str) -> Result<(f64, i64)> {
    if after.is_empty() {
        return Ok((0.0, 0));
    }
    after
        .split_once('~')
        .and_then(|(t, i)| Some((t.parse::<f64>().ok()?, i.parse().ok()?)))
        .filter(|(t, _)| t.is_finite())
        .ok_or_else(|| PyError::new("ValueError", "after: the `next` of the answer before"))
}

/// `{changes: [...], next, more}`, oldest first. `what` is `new` when it hasn't changed since it came in, `gone` when
/// its file isn't there any more, else `changed`.
pub fn since(st: &Store, after: &str, limit: i64) -> Result<Py> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64());
    since_at(st, after, limit, now)
}

fn since_at(st: &Store, after: &str, limit: i64, now: f64) -> Result<Py> {
    let (t, id) = cursor(after)?;
    let limit = limit.clamp(1, MOST);
    let rows = if schema::present(st)? {
        db::all(
            st,
            "SELECT 'x' || r.id AS ref, r.kind, r.origin, COALESCE(NULLIF(r.title, ''), m.title, r.name, m.name) AS title, \
             CASE WHEN r.state = 'gone' THEN 'gone' WHEN r.updated <= r.first_seen THEN 'new' ELSE 'changed' END AS what, \
             r.first_seen, r.updated, r.id FROM resources r LEFT JOIN media m ON m.id = r.media_id \
             WHERE (r.updated > ? OR (r.updated = ? AND r.id > ?)) AND r.updated <= ? ORDER BY r.updated, r.id LIMIT ?",
            &[
                Py::Float(t),
                Py::Float(t),
                Py::Int(id.into()),
                Py::Float(now - SETTLE),
                Py::Int((limit + 1).into()),
            ],
        )?
    } else {
        Vec::new()
    };
    let most = usize::try_from(limit).unwrap_or(1);
    let more = rows.len() > most;
    let given = &rows[..rows.len().min(most)];
    let next = match given.last() {
        Some(r) => {
            let r = Py::Dict(r.clone());
            match (py::get_or_none(&r, "updated"), py::get_or_none(&r, "id")) {
                (Py::Float(t), Py::Int(i)) => format!("{t}~{i}"),
                _ => after.to_string(),
            }
        }
        None => after.to_string(),
    };
    Ok(py::dict([
        (
            "changes",
            Py::List(given.iter().cloned().map(Py::Dict).collect()),
        ),
        ("next", Py::Str(next)),
        ("more", Py::Bool(more)),
    ]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{fixture, get, list};

    #[test]
    fn asked_again_from_where_it_was() -> Result<()> {
        let h = fixture("changes")?;
        let st = h.store()?;
        assert_eq!(list(&since_at(&st, "", 10, 1e10)?, "changes").len(), 0);
        crate::schema::ensure(&st)?;
        st.with(|db| {
            for (n, seen, updated) in [(1, 5.0, 5.0), (2, 6.0, 7.25), (3, 7.25, 7.25), (4, 8.0, 99.5)] {
                db.execute(
                    "INSERT INTO resources(id, uid, kind, name, path, first_seen, updated) VALUES (?, ?, 'image', ?, ?, ?, ?)",
                    &[
                        Py::Int((9000 + n).into()),
                        Py::Str(format!("u{n}")),
                        Py::Str(format!("{n}.png")),
                        Py::Str(format!("/pictures/{n}.png")),
                        Py::Float(seen),
                        Py::Float(updated),
                    ],
                )?;
            }
            Ok(())
        })?;
        let a = since_at(&st, "", 2, 100.0)?;
        assert_eq!(list(&a, "changes").len(), 2);
        assert_eq!(get(&a, "more"), &Py::Bool(true));
        let Py::Str(next) = get(&a, "next") else {
            return Err(crate::tests::fail("no next"));
        };
        assert_eq!(next, "7.25~9002");
        let b = since_at(&st, next, 10, 100.0)?;
        assert_eq!(list(&b, "changes").len(), 1, "the fourth is too young");
        let Py::Str(next) = get(&b, "next") else {
            return Err(crate::tests::fail("no next"));
        };
        assert_eq!(list(&since_at(&st, next, 10, 200.0)?, "changes").len(), 1);
        assert!(since(&st, "yesterday", 10).is_err());
        Ok(())
    }
}
