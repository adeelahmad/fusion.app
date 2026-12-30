//! One person, whatever points at them (ADR-093). A person is a `voices` row; their faces, the voices flows found,
//! the people tagged in pictures, their email addresses, their place in the graph and the "not them" answers all
//! point at it by `voice_id`. Merging two people used to move only the speakers and then delete the other row, so
//! everything else lost its person (`ON DELETE SET NULL`) or was deleted with it (`ON DELETE CASCADE`).
//!
//! A merge now moves every such row to the person kept and writes down which rows it moved, in the catalogue
//! extension `fusion_people`; Unmerge moves the ones still there back to the person it brings back. A row the kept
//! person already had (the same picture tagged for both, say) can't be moved: it is set aside as it was, in JSON,
//! and put back on Unmerge. The reads layer adds the graph: the entity of the person merged in joins the kept
//! person's entity (with its names and mentions) through the graph's own merge, whose id is written down here too.

use fusion_config::{PyError, Result};
use pycompat::Py;

use crate::clock;
use crate::extend::{Extension, Schema, Step};
use crate::store::{Db, Store, as_i64, at, int, j, loads, text};

/// The meta key a catalogue with the extension has.
pub const KEY: &str = "fusion_people";

const V1: &str = r#"
CREATE TABLE IF NOT EXISTS person_merge_links (
  id INTEGER PRIMARY KEY,
  merge_id INTEGER NOT NULL,          -- voice_merges.id: the merge that moved it
  tbl TEXT NOT NULL,                  -- the table it is in (see LINKS), or kg_merges for the graph's merge
  row_id INTEGER,                     -- the row moved (its rowid), or the kg_merges row
  data TEXT,                          -- else: a row the kept person already had, set aside as it was (JSON)
  created REAL);
CREATE INDEX IF NOT EXISTS person_merge_links_merge ON person_merge_links(merge_id);
"#;

pub const SCHEMA: Schema = Schema {
    key: KEY,
    steps: &[Step {
        version: 1,
        sql: V1,
        tolerate: false,
    }],
    columns: &[],
};

/// Every table whose rows point at a person, with the column that does. A table a catalogue doesn't have yet is
/// skipped.
pub const LINKS: [(&str, &str); 15] = [
    ("face_prints", "voice_id"),
    ("face_rejects", "voice_id"),
    ("tagged_people", "voice_id"),
    ("voice_prints", "voice_id"),
    ("speaker_rejects", "voice_id"),
    ("voice_print_rejects", "voice_id"),
    ("mail_addresses", "voice_id"),
    ("kg_entities", "voice_id"),
    ("catchup_items", "voice_id"),
    ("catchup_people", "voice_id"),
    // who a file is about, and whose document it seems to be (ADR-148)
    ("resource_people", "voice_id"),
    ("paper_people", "voice_id"),
    // their birthday and other days, and the ones said no to (ADR-193)
    ("person_dates", "voice_id"),
    ("person_date_answers", "voice_id"),
    // how to reach them (ADR-203)
    ("contact_cards", "voice_id"),
];

/// Tables that point at a person another way: from two columns, or as text (`v12`, as homes and links name things).
/// `(table, column, whether it's text)`; written down as `table.column`.
const MORE: [(&str, &str, bool); 9] = [
    ("tie_answers", "src", false),
    ("tie_answers", "dst", false),
    ("onto_links", "src", true),
    ("onto_links", "dst", true),
    ("onto_classing", "target", true),
    ("filings", "target", true),
    // links to them: from pages of notes, and made by hand (ADR-197)
    ("page_links", "ref", true),
    ("thing_links", "a", true),
    ("thing_links", "b", true),
];

/// Where the owner's words can mention a person, `[@Anna Lee](/graph/node/v5)`: the table, and the column of words. A
/// merge writes the kept person's address in them (ADR-197), so a mention never opens nobody.
const SAID: [(&str, &str); 11] = [
    ("notes", "text"),
    ("media", "notes"),
    ("media", "description"),
    // (captions of pictures, inside JSON, where a link is written the same)
    ("resource_facts", "data"),
    ("resource_comments", "text"),
    ("todos", "text"),
    ("homes", "note"),
    ("collections", "description"),
    ("papers", "note"),
    ("catchup_items", "text"),
    ("person_dates", "note"),
];

/// How a mention of a person ends.
fn mention(id: &Py) -> String {
    format!("](/graph/node/v{})", id.to_str())
}

/// Before a person is forgotten: what mentions them keeps the name and loses the link, or it would open whoever is
/// given that number next.
pub(crate) fn unsay(db: &mut Db, id: &Py) -> Result<()> {
    let end = mention(id);
    for (tbl, col) in SAID {
        for (row, mut said) in saying(db, tbl, col, id)? {
            while let Some(at) = said.find(&end) {
                said.replace_range(at..at + end.len(), "");
                if let Some(open) = said[..at].rfind("[@") {
                    said.remove(open);
                }
            }
            db.execute(
                &format!("UPDATE {tbl} SET {col} = ? WHERE rowid = ?"),
                &[text(&said), row],
            )?;
        }
    }
    Ok(())
}

/// The rows whose words mention this person, with those words.
fn saying(db: &Db, tbl: &str, col: &str, id: &Py) -> Result<Vec<(Py, String)>> {
    if !has_table(db, tbl)? {
        return Ok(Vec::new());
    }
    Ok(db
        .dicts(
            &format!("SELECT rowid AS _rowid_, {col} AS said FROM {tbl} WHERE instr({col}, ?) > 0"),
            &[text(&mention(id))],
        )?
        .iter()
        .map(|r| (at(r, "_rowid_").clone(), at(r, "said").to_str()))
        .collect())
}

/// One column that points at a person.
struct Link {
    /// How `person_merge_links` names it.
    key: String,
    tbl: &'static str,
    col: &'static str,
    text: bool,
}

impl Link {
    /// A person's id as this column holds it.
    fn value(&self, id: &Py) -> Py {
        if self.text {
            text(&format!("v{}", id.to_str()))
        } else {
            id.clone()
        }
    }
}

fn links() -> Vec<Link> {
    let mut out: Vec<Link> = LINKS
        .iter()
        .map(|(tbl, col)| Link {
            key: (*tbl).to_string(),
            tbl,
            col,
            text: false,
        })
        .collect();
    out.extend(MORE.iter().map(|(tbl, col, text)| Link {
        key: format!("{tbl}.{col}"),
        tbl,
        col,
        text: *text,
    }));
    out
}

/// Whether the owner said something of a person that isn't in a recording: whose document it is, their birthday, who
/// they're related to, what they're linked with, where they're mentioned. Such a person stays when their last recording
/// goes to someone else.
pub(crate) fn held(db: &Db, id: &Py) -> Result<bool> {
    let v = text(&format!("v{}", id.to_str()));
    for (tbl, sql, args) in [
        (
            "resource_people",
            "SELECT 1 AS x FROM resource_people WHERE voice_id = ? LIMIT 1",
            vec![id.clone()],
        ),
        (
            "person_dates",
            "SELECT 1 AS x FROM person_dates WHERE voice_id = ? LIMIT 1",
            vec![id.clone()],
        ),
        (
            "contact_cards",
            "SELECT 1 AS x FROM contact_cards WHERE voice_id = ? AND gone IS NULL LIMIT 1",
            vec![id.clone()],
        ),
        (
            "onto_links",
            "SELECT 1 AS x FROM onto_links WHERE src = ? OR dst = ? LIMIT 1",
            vec![v.clone(), v.clone()],
        ),
        (
            "thing_links",
            "SELECT 1 AS x FROM thing_links WHERE a = ? OR b = ? LIMIT 1",
            vec![v.clone(), v],
        ),
    ] {
        if has_table(db, tbl)? && db.one(sql, &args)?.is_some() {
            return Ok(true);
        }
    }
    for (tbl, col) in SAID {
        if !saying(db, tbl, col, id)?.is_empty() {
            return Ok(true);
        }
    }
    Ok(false)
}

/// For a query on `voices`: ` AND ...` that leaves out people Fusion has only a contact of, under one word (Mum, Sam).
/// Their name in a text says too little to be them. Empty where there are no contacts.
pub fn told_apart(st: &Store) -> Result<&'static str> {
    Ok(if st.with(|db| has_table(db, "contact_cards"))? {
        " AND NOT (instr(trim(name), ' ') = 0 AND id IN (SELECT voice_id FROM contact_cards WHERE made = 1 \
         AND voice_id IS NOT NULL) AND id NOT IN (SELECT voice_id FROM speakers WHERE voice_id IS NOT NULL))"
    } else {
        ""
    })
}

/// A person that was made for something that's gone, forgotten when nothing else is known of them: no recording, face,
/// document, day or link. Whether they were. (An address Fusion matched by their name isn't something known.)
pub fn forget_empty(st: &Store, id: i64) -> Result<bool> {
    st.with(|db| {
        let v = int(id);
        if held(db, &v)?
            || db
                .one(
                    "SELECT 1 AS x FROM speakers WHERE voice_id = ? LIMIT 1",
                    std::slice::from_ref(&v),
                )?
                .is_some()
        {
            return Ok(false);
        }
        for l in links() {
            let (tbl, col) = (l.tbl, l.col);
            if !has_table(db, tbl)? {
                continue;
            }
            let but = match tbl {
                "mail_addresses" => " AND COALESCE(how, '') = 'named'",
                "contact_cards" => " AND gone IS NULL",
                _ => "",
            };
            if db
                .one(
                    &format!("SELECT 1 AS x FROM {tbl} WHERE {col} = ?{but} LIMIT 1"),
                    &[l.value(&v)],
                )?
                .is_some()
            {
                return Ok(false);
            }
        }
        db.execute("DELETE FROM voices WHERE id = ?", &[v])?;
        forget_gone(db)?;
        db.commit()?;
        Ok(true)
    })
}

/// After people are deleted: what names them as text goes too, so a person made later with the same number doesn't
/// find someone else's family.
pub(crate) fn forget_gone(db: &mut Db) -> Result<()> {
    for (tbl, col, _) in MORE.iter().filter(|m| m.2) {
        if has_table(db, tbl)? {
            db.execute(
                &format!(
                    "DELETE FROM {tbl} WHERE {col} GLOB 'v[0-9]*' AND CAST(substr({col}, 2) AS INTEGER) NOT IN \
                     (SELECT id FROM voices)"
                ),
                &[],
            )?;
        }
    }
    Ok(())
}

/// The graph's merge, as `tbl` writes it.
pub const GRAPH: &str = "kg_merges";

pub const EXTENSION: Extension = Extension {
    name: "fusion_people",
    marker: KEY,
    ensure: ensure_for_salvage,
};

/// What the program does as it starts: salvage learns the extension. Touches no file.
pub fn register() {
    crate::extend::register(EXTENSION);
}

fn ensure_for_salvage(st: &Store) -> Result<()> {
    SCHEMA.ensure(st).map(|_| ())
}

/// The table made: before a merge, outside any open transaction.
pub fn ensure(st: &Store) -> Result<()> {
    SCHEMA.ensure(st).map(|_| ())
}

/// Before renaming `old` onto `new`: when that merges two people and the one merged in has anything beyond speakers,
/// the table that writes it down is made. Nothing is made otherwise, so a catalogue without faces, prints or a graph
/// keeps the tables it had.
pub fn prepare(st: &Store, old: &str, new: &str) -> Result<()> {
    let new = pycompat::strip(new);
    if old == new {
        return Ok(());
    }
    let wanted = st.with(|db| {
        let (Some(src), Some(_)) = (
            db.one("SELECT id FROM voices WHERE name = ?", &[text(old)])?,
            db.one("SELECT id FROM voices WHERE name = ?", &[text(new)])?,
        ) else {
            return Ok(false);
        };
        for l in links() {
            let (tbl, col) = (l.tbl, l.col);
            if has_table(db, tbl)?
                && db
                    .one(
                        &format!("SELECT 1 AS x FROM {tbl} WHERE {col} = ? LIMIT 1"),
                        &[l.value(at(&src, "id"))],
                    )?
                    .is_some()
            {
                return Ok(true);
            }
        }
        for (tbl, col) in SAID {
            if !saying(db, tbl, col, at(&src, "id"))?.is_empty() {
                return Ok(true);
            }
        }
        Ok(false)
    })?;
    if wanted { ensure(st) } else { Ok(()) }
}

fn link_of(key: &str) -> Option<Link> {
    links().into_iter().find(|l| l.key == key)
}

pub(crate) fn has_table(db: &Db, name: &str) -> Result<bool> {
    Ok(db
        .one(
            "SELECT 1 AS x FROM sqlite_master WHERE type = 'table' AND name = ?",
            &[text(name)],
        )?
        .is_some())
}

fn note(db: &mut Db, merge_id: i64, tbl: &str, row_id: Py, data: Py) -> Result<()> {
    db.execute(
        "INSERT INTO person_merge_links(merge_id, tbl, row_id, data, created) VALUES (?, ?, ?, ?, ?)",
        &[int(merge_id), text(tbl), row_id, data, Py::Float(clock::time())],
    )?;
    Ok(())
}

/// Inside the merge's transaction, before the person merged in (`gone`) is deleted: every row pointing at them now
/// points at `into`, each written down under `merge_id`. How many moved or were set aside. Nothing is written when
/// the extension's table isn't there (a catalogue [`ensure`] wasn't run on: the bridges, the parity builds).
pub(crate) fn move_links(db: &mut Db, merge_id: i64, gone: &Py, into: &Py) -> Result<i64> {
    if !has_table(db, "person_merge_links")? {
        return Ok(0);
    }
    let mut n = 0;
    for l in links() {
        let (tbl, col, key) = (l.tbl, l.col, l.key.as_str());
        if !has_table(db, tbl)? {
            continue;
        }
        let rows = db.dicts(
            &format!("SELECT rowid AS _rowid_, * FROM {tbl} WHERE {col} = ?"),
            &[l.value(gone)],
        )?;
        for mut r in rows {
            let rid = r.remove_str("_rowid_").unwrap_or(Py::None);
            let done = db.execute(
                &format!("UPDATE OR IGNORE {tbl} SET {col} = ? WHERE rowid = ?"),
                &[l.value(into), rid.clone()],
            )?;
            if done.rowcount > 0 {
                note(db, merge_id, key, rid, Py::None)?;
            } else {
                // the kept person already has this one: it goes with the person merged in, kept here to come back
                note(db, merge_id, key, Py::None, j(&Py::Dict(r))?)?;
            }
            n += 1;
        }
    }
    // what the owner wrote about them, kept as it was too: only words not changed since go back
    for (tbl, col) in SAID {
        for (rid, was) in saying(db, tbl, col, gone)? {
            db.execute(
                &format!("UPDATE {tbl} SET {col} = ? WHERE rowid = ?"),
                &[
                    text(&was.replace(&mention(gone), &mention(into))),
                    rid.clone(),
                ],
            )?;
            let mut d = pycompat::Dict::new();
            d.insert(text("gone"), gone.clone());
            d.insert(text("said"), text(&was));
            note(
                db,
                merge_id,
                &format!("{SAYS}{tbl}.{col}"),
                rid,
                j(&Py::Dict(d))?,
            )?;
            n += 1;
        }
    }
    Ok(n)
}

/// Before the table and column, for words a merge changed.
const SAYS: &str = "said:";

/// On Unmerge: words the merge changed, and nobody since, mention the person brought back.
fn say_back(db: &mut Db, key: &str, row: &Py, data: &Py, into: &Py, back: &Py) -> Result<i64> {
    let Some((tbl, col)) = SAID
        .iter()
        .find(|(t, c)| key.strip_prefix(SAYS).and_then(|k| k.split_once('.')) == Some((*t, *c)))
    else {
        return Ok(0);
    };
    let Py::Dict(d) = loads(data)? else {
        return Ok(0);
    };
    if !has_table(db, tbl)? {
        return Ok(0);
    }
    let (gone, was) = (mention(at(&d, "gone")), at(&d, "said").to_str());
    let done = db.execute(
        &format!("UPDATE {tbl} SET {col} = ? WHERE rowid = ? AND {col} = ?"),
        &[
            text(&was.replace(&gone, &mention(back))),
            row.clone(),
            text(&was.replace(&gone, &mention(into))),
        ],
    )?;
    Ok(done.rowcount.max(0))
}

/// What a merge moved that can still go back: rows still with the person it went into (or with nobody since), and
/// the rows set aside.
pub(crate) fn restorable(db: &Db, merge_id: &Py, into: &Py) -> Result<i64> {
    if !has_table(db, "person_merge_links")? {
        return Ok(0);
    }
    let mut n = 0;
    for r in db.dicts(
        "SELECT tbl, row_id, data FROM person_merge_links WHERE merge_id = ? AND tbl != ?",
        &[merge_id.clone(), text(GRAPH)],
    )? {
        let key = at(&r, "tbl").to_str();
        if key.starts_with(SAYS) {
            n += 1;
            continue;
        }
        let Some(l) = link_of(&key) else {
            continue;
        };
        let (tbl, col) = (l.tbl, l.col);
        if !has_table(db, tbl)? {
            continue;
        }
        let set_aside = at(&r, "data").truthy();
        if set_aside
            || db
                .one(
                    &format!(
                        "SELECT 1 AS x FROM {tbl} WHERE rowid = ? AND ({col} = ? OR {col} IS NULL)"
                    ),
                    &[at(&r, "row_id").clone(), l.value(into)],
                )?
                .is_some()
        {
            n += 1;
        }
    }
    // a graph entity joined into the kept person's comes back when its graph merge is undone
    if has_table(db, GRAPH)? {
        n += db
            .one(
                "SELECT COUNT(*) AS n FROM person_merge_links l JOIN kg_merges k ON k.id = l.row_id \
                 WHERE l.merge_id = ? AND l.tbl = ? AND k.undone IS NULL",
                &[merge_id.clone(), text(GRAPH)],
            )?
            .and_then(|r| as_i64(at(&r, "n")))
            .unwrap_or(0);
    }
    Ok(n)
}

fn identifier(c: &str) -> bool {
    !c.is_empty() && c.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
}

/// Inside Unmerge's transaction, once the person is back as `back`: what the merge moved goes to them (rows still
/// with `into`, or with nobody), and the rows set aside are put back. How many.
pub(crate) fn move_back(db: &mut Db, merge_id: &Py, into: &Py, back: &Py) -> Result<i64> {
    if !has_table(db, "person_merge_links")? {
        return Ok(0);
    }
    let mut n = 0;
    for r in db.dicts(
        "SELECT tbl, row_id, data FROM person_merge_links WHERE merge_id = ? AND tbl != ? ORDER BY id",
        &[merge_id.clone(), text(GRAPH)],
    )? {
        let key = at(&r, "tbl").to_str();
        if key.starts_with(SAYS) {
            n += say_back(db, &key, at(&r, "row_id"), at(&r, "data"), into, back)?;
            continue;
        }
        let Some(l) = link_of(&key) else {
            continue;
        };
        let (tbl, col) = (l.tbl, l.col);
        if !has_table(db, tbl)? {
            continue;
        }
        if at(&r, "data").truthy() {
            let Py::Dict(row) = loads(at(&r, "data"))? else {
                continue;
            };
            let mut cols: Vec<String> = Vec::new();
            let mut vals: Vec<Py> = Vec::new();
            for (k, v) in row.iter() {
                let k = k.to_str();
                if !identifier(&k) {
                    return Err(PyError::new("ValueError", format!("a set-aside row of {tbl} has a column {k:?}")));
                }
                vals.push(if k == col {
                    l.value(back)
                } else {
                    v.clone()
                });
                cols.push(k);
            }
            if cols.is_empty() {
                continue;
            }
            let done = db.execute(
                &format!(
                    "INSERT OR IGNORE INTO {tbl}({}) VALUES ({})",
                    cols.join(", "),
                    vec!["?"; cols.len()].join(", ")
                ),
                &vals,
            )?;
            n += done.rowcount.max(0);
        } else {
            let done = db.execute(
                &format!("UPDATE OR IGNORE {tbl} SET {col} = ? WHERE rowid = ? AND ({col} = ? OR {col} IS NULL)"),
                &[l.value(back), at(&r, "row_id").clone(), l.value(into)],
            )?;
            n += done.rowcount.max(0);
        }
    }
    Ok(n)
}

/// The rows of `tbl` a merge moved (their rowids), in order: the graph's merges (`kg_merges`) or its entities.
pub fn moved(st: &Store, merge_id: i64, tbl: &str) -> Result<Vec<i64>> {
    st.with(|db| {
        if !has_table(db, "person_merge_links")? {
            return Ok(Vec::new());
        }
        Ok(db
            .dicts(
                "SELECT row_id FROM person_merge_links WHERE merge_id = ? AND tbl = ? AND row_id IS NOT NULL ORDER BY id",
                &[int(merge_id), text(tbl)],
            )?
            .iter()
            .filter_map(|r| as_i64(at(r, "row_id")))
            .collect())
    })
}

/// The graph's merge `kg_merge_id` was part of merge `merge_id` (undone first on Unmerge).
pub fn note_graph(st: &Store, merge_id: i64, kg_merge_id: i64) -> Result<()> {
    st.with(|db| {
        note(db, merge_id, GRAPH, int(kg_merge_id), Py::None)?;
        db.commit()
    })
}

/// How many rows each merge brought beyond its speakers, for the merges list.
pub(crate) fn counts(db: &Db, merge_id: &Py) -> Result<i64> {
    if !has_table(db, "person_merge_links")? {
        return Ok(0);
    }
    Ok(db
        .one(
            "SELECT COUNT(*) AS n FROM person_merge_links WHERE merge_id = ? AND tbl != ?",
            &[merge_id.clone(), text(GRAPH)],
        )?
        .and_then(|r| as_i64(at(&r, "n")))
        .unwrap_or(0))
}
