//! The days found in files, for whoever makes something of one (the calendar): which day, the words it was read from,
//! and where they are. What a person said isn't in the file isn't given.

use fusion_catalogue::Store;
use fusion_config::Result;
use fusion_reads::db::{at, i as int_of};
use pycompat::Dict;

use crate::store::{self, i};

/// A day a file says.
#[derive(Debug, Clone, PartialEq)]
pub struct Said {
    /// The find, and the group it's asked about in.
    pub find: i64,
    pub group: i64,
    /// `2027-06-12`; `--06-12` when no year was said.
    pub date: String,
    /// As it was said ("12th of June"), and the words around it.
    pub label: String,
    pub text: String,
    /// The file: `m2` for a recording, `x3` for any other.
    pub target: String,
    pub name: String,
    /// When the file is from.
    pub dated: Option<f64>,
    /// The moment of a recording.
    pub t0: Option<f64>,
}

const OF: &str = "SELECT f.id, f.group_id, g.concept, f.label, f.text, f.t0, r.id AS rid, r.media_id, \
    COALESCE(m.dated, r.dated, r.first_seen) AS dated, COALESCE(NULLIF(m.title, ''), NULLIF(r.title, ''), m.name, r.name) \
    AS name FROM confirm_finds f JOIN confirm_groups g ON g.id = f.group_id JOIN resources r ON r.id = f.resource_id \
    LEFT JOIN media m ON m.id = r.media_id WHERE g.topic = 'dates' AND f.state != 'no' AND r.state != 'trashed' AND \
    LENGTH(g.concept) IN (7, 10) AND g.concept LIKE '%-__-__'";

fn said(r: &Dict) -> Said {
    let word = |k: &str| at(r, k).str_value().unwrap_or("").to_string();
    let n = |k: &str| int_of(at(r, k));
    Said {
        find: n("id").unwrap_or(0),
        group: n("group_id").unwrap_or(0),
        date: word("concept"),
        label: word("label"),
        text: word("text"),
        target: n("media_id").map_or_else(
            || format!("x{}", n("rid").unwrap_or(0)),
            |m| format!("m{m}"),
        ),
        name: word("name"),
        dated: store::number(at(r, "dated")),
        t0: store::number(at(r, "t0")),
    }
}

fn all(st: &Store, more: &str, id: i64) -> Result<Vec<Said>> {
    if !crate::schema::here(st)? {
        return Ok(Vec::new());
    }
    let rows = st.with(|db| {
        db.dicts(
            &format!("{OF} AND {more} ORDER BY f.t0, f.page, f.id LIMIT 500"),
            &[i(id)],
        )
    })?;
    Ok(rows.iter().map(said).collect())
}

/// The days one file says (its resource's id), as they come in it.
pub fn of(st: &Store, resource: i64) -> Result<Vec<Said>> {
    all(st, "f.resource_id = ?", resource)
}

/// One find, when it's a day.
pub fn one(st: &Store, find: i64) -> Result<Option<Said>> {
    Ok(all(st, "f.id = ?", find)?.pop())
}
