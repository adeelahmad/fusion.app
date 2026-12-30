//! Which note is under which: their order, icons, stars, templates and the trash.

use std::collections::HashSet;

use fusion_catalogue::{Store, clock};
use fusion_config::Result;
use fusion_reads::db::{self, at, i};
use fusion_reads::py::{int, s};
use pycompat::{Dict, Py};
use serde_json::{Value, json};

use crate::SCHEMA;
use crate::save::{num, text_of};

/// Room left between two notes, so one can go in between.
const STEP: f64 = 1024.0;
/// How far up or down the tree is followed.
const DEEP: usize = 64;
/// The most notes one answer has.
const MANY: i64 = 2000;

/// A note or a folder, as it's told.
const ROW: &str = "SELECT n.id, n.resource_id, n.key, n.parent, n.position, n.icon, n.starred, n.trashed, n.template, \
    n.day, n.sha, n.stamp, n.written, n.created, r.path, r.first_seen, \
    COALESCE(CASE WHEN n.sha IS NOT NULL THEN NULLIF(p.title, '') END, NULLIF(r.title, ''), NULLIF(n.title, ''), r.name) AS title, \
    COALESCE(CASE WHEN n.sha IS NOT NULL THEN p.updated END, r.mtime_ns / 1e9, n.created) AS changed, \
    (SELECT COUNT(*) FROM note_tree k WHERE k.parent = n.id AND k.trashed IS NULL) AS kids \
    FROM note_tree n LEFT JOIN resources r ON r.id = n.resource_id LEFT JOIN pages p ON p.target = 'x' || n.resource_id";

/// Not one whose file was taken away by hand, with nothing written in Fusion.
const HERE: &str = "(n.resource_id IS NULL OR n.sha IS NOT NULL OR r.state = 'ok')";

/// What a note without a name is called.
pub const UNTITLED: &str = "Untitled";

#[derive(Debug, Clone, Default)]
pub struct Note {
    pub id: i64,
    pub resource: Option<i64>,
    pub key: String,
    pub parent: Option<i64>,
    pub position: f64,
    pub title: String,
    pub icon: String,
    pub starred: bool,
    pub trashed: Option<f64>,
    pub template: String,
    pub day: String,
    pub sha: String,
    pub stamp: String,
    pub written: Option<f64>,
    pub path: String,
    pub created: Option<f64>,
    pub changed: Option<f64>,
    pub kids: i64,
}

impl Note {
    fn of(r: &Dict) -> Note {
        let title = text_of(r, "title");
        // (a file nobody has read a title from yet goes by its name)
        let title = title.strip_suffix(".md").unwrap_or(&title).trim();
        Note {
            id: i(at(r, "id")).unwrap_or(0),
            resource: i(at(r, "resource_id")),
            key: text_of(r, "key"),
            parent: i(at(r, "parent")),
            position: num(r, "position").unwrap_or(0.0),
            title: if title.is_empty() { UNTITLED } else { title }.into(),
            icon: text_of(r, "icon"),
            starred: num(r, "starred").is_some(),
            trashed: num(r, "trashed"),
            template: text_of(r, "template"),
            day: text_of(r, "day"),
            sha: text_of(r, "sha"),
            stamp: text_of(r, "stamp"),
            written: num(r, "written"),
            path: text_of(r, "path"),
            created: num(r, "created").or_else(|| num(r, "first_seen")),
            changed: num(r, "changed"),
            kids: i(at(r, "kids")).unwrap_or(0),
        }
    }

    /// `x12`, or `n5` for a folder.
    pub fn name(&self) -> String {
        match self.resource {
            Some(r) => format!("x{r}"),
            None => format!("n{}", self.id),
        }
    }

    /// The app it was brought from (`notion`), or nothing for the person's own.
    pub fn app(&self) -> &str {
        match self.key.split_once(':') {
            Some((a, _)) if a != "own" => a,
            _ => "",
        }
    }

    pub fn json(&self) -> Value {
        json!({
            "ref": self.name(), "title": self.title, "icon": self.icon, "kids": self.kids,
            "folder": self.resource.is_none(), "starred": self.starred, "trashed": self.trashed,
            "template": self.template, "day": self.day, "app": self.app(), "changed": self.changed,
            "href": self.resource.map(|r| format!("/notes/x{r}")),
        })
    }
}

/// The tree's tables, and the resources they're about.
pub fn ensure(st: &Store) -> Result<()> {
    fusion_resources::schema::ensure(st)?;
    SCHEMA.ensure(st).map(|_| ())
}

pub fn present(st: &Store) -> Result<bool> {
    Ok(SCHEMA.present(st)? && fusion_resources::schema::present(st)?)
}

fn rows(st: &Store, rest: &str, args: &[Py]) -> Result<Vec<Note>> {
    if !present(st)? {
        return Ok(Vec::new());
    }
    Ok(db::all(st, &format!("{ROW} {rest}"), args)?
        .iter()
        .map(Note::of)
        .collect())
}

pub fn by_id(st: &Store, id: i64) -> Result<Option<Note>> {
    Ok(rows(st, "WHERE n.id = ?", &[int(id)])?.pop())
}

pub fn by_path(st: &Store, p: &std::path::Path) -> Result<Option<Note>> {
    let p = s(p.to_string_lossy().into_owned());
    Ok(rows(st, "WHERE r.path = ?", &[p])?.pop())
}

/// The note `x12` or the folder `n5`.
pub fn find(st: &Store, name: &str) -> Result<Option<Note>> {
    let name = name.trim();
    let id = |t: &str| t.parse::<i64>().ok().filter(|n| *n > 0);
    if let Some(n) = name.strip_prefix('x').and_then(id) {
        return Ok(rows(st, "WHERE n.resource_id = ?", &[int(n)])?.pop());
    }
    match name.strip_prefix('n').and_then(id) {
        Some(n) => by_id(st, n),
        None => Ok(None),
    }
}

/// The same, or that it isn't there.
pub fn get(st: &Store, name: &str) -> Result<Note> {
    find(st, name)?.ok_or_else(|| db::lookup_error(format!("{name} isn't one of your notes.")))
}

/// What's under a note, or at the top.
pub fn under(st: &Store, parent: Option<i64>) -> Result<Vec<Note>> {
    let (what, mut args) = match parent {
        Some(p) => ("n.parent = ?", vec![int(p)]),
        None => ("n.parent IS NULL", vec![]),
    };
    args.push(int(MANY));
    rows(
        st,
        &format!("WHERE {what} AND n.trashed IS NULL AND {HERE} ORDER BY n.position, n.id LIMIT ?"),
        &args,
    )
}

pub fn starred(st: &Store) -> Result<Vec<Note>> {
    rows(
        st,
        "WHERE n.starred IS NOT NULL AND n.trashed IS NULL ORDER BY n.starred LIMIT 200",
        &[],
    )
}

pub fn recent(st: &Store, n: i64) -> Result<Vec<Note>> {
    rows(
        st,
        &format!(
            "WHERE n.resource_id IS NOT NULL AND n.trashed IS NULL AND n.template IS NULL AND {HERE} ORDER BY changed DESC LIMIT ?"
        ),
        &[int(n)],
    )
}

/// The person's own templates.
pub fn templates(st: &Store) -> Result<Vec<Note>> {
    rows(
        st,
        "WHERE n.template IS NOT NULL AND n.trashed IS NULL ORDER BY title COLLATE NOCASE LIMIT 200",
        &[],
    )
}

/// What was done in Files is so here too: a note's file put in the trash there, taken out of it, or deleted for good.
pub fn settle(st: &Store) -> Result<()> {
    ensure(st)?;
    let odd = db::all(
        st,
        "SELECT n.id, n.resource_id, n.parent, n.trashed, r.id AS there FROM note_tree n LEFT JOIN resources r \
         ON r.id = n.resource_id WHERE n.resource_id IS NOT NULL AND ((r.id IS NOT NULL AND \
         (n.trashed IS NOT NULL) != (r.state = 'trashed')) OR (r.id IS NULL AND n.trashed IS NOT NULL))",
        &[],
    )?;
    if odd.is_empty() {
        return Ok(());
    }
    let now = Py::Float(fusion_catalogue::clock::time());
    for r in &odd {
        let id = at(r, "id").clone();
        if i(at(r, "there")).is_none() {
            let target = s(format!("x{}", at(r, "resource_id").to_str()));
            for t in ["pages", "page_links", "page_versions"] {
                db::exec(
                    st,
                    &format!("DELETE FROM {t} WHERE target = ?"),
                    std::slice::from_ref(&target),
                )?;
            }
            db::exec(
                st,
                "UPDATE note_tree SET parent = NULL WHERE parent = ?",
                std::slice::from_ref(&id),
            )?;
            db::exec(st, "DELETE FROM note_tree WHERE id = ?", &[id])?;
        } else if num(r, "trashed").is_some() {
            db::exec(
                st,
                "UPDATE note_tree SET trashed = NULL, parent = (SELECT u.id FROM note_tree u WHERE \
                 u.id = note_tree.parent AND u.trashed IS NULL) WHERE id = ?",
                &[id],
            )?;
        } else {
            // (only the one: the notes under it stay, a level up)
            db::exec(
                st,
                "UPDATE note_tree SET trashed = ? WHERE id = ?",
                &[now.clone(), id.clone()],
            )?;
            db::exec(
                st,
                "UPDATE note_tree SET parent = ? WHERE parent = ? AND trashed IS NULL",
                &[at(r, "parent").clone(), id],
            )?;
        }
    }
    db::commit(st)
}

/// What was put in the trash: each once, not what went with it.
pub fn trash(st: &Store) -> Result<Vec<Note>> {
    rows(
        st,
        "WHERE n.trashed IS NOT NULL AND NOT EXISTS (SELECT 1 FROM note_tree u WHERE u.id = n.parent AND \
         u.trashed = n.trashed) ORDER BY n.trashed DESC LIMIT 500",
        &[],
    )
}

/// How many notes there are.
pub fn count(st: &Store) -> Result<i64> {
    if !present(st)? {
        return Ok(0);
    }
    Ok(db::one(
        st,
        "SELECT COUNT(*) AS n FROM note_tree WHERE resource_id IS NOT NULL AND trashed IS NULL",
        &[],
    )?
    .and_then(|r| i(at(&r, "n")))
    .unwrap_or(0))
}

/// Notes by their title, those that begin with it first.
pub fn named(st: &Store, q: &str, n: i64) -> Result<Vec<Note>> {
    let q = q.trim().to_lowercase();
    if q.is_empty() {
        return recent(st, n);
    }
    let like = plain(&q);
    if !present(st)? {
        return Ok(Vec::new());
    }
    let mut found: Vec<Note> = db::all(
        st,
        &format!(
            "SELECT * FROM ({ROW} WHERE n.trashed IS NULL AND n.resource_id IS NOT NULL) \
             WHERE lower(title) LIKE ? ESCAPE '\\' ORDER BY changed DESC LIMIT 500"
        ),
        &[s(format!("%{like}%"))],
    )?
    .iter()
    .map(Note::of)
    .collect();
    found.sort_by_key(|x| {
        let t = x.title.to_lowercase();
        if t == q {
            0
        } else if t.starts_with(&q) {
            1
        } else {
            2
        }
    });
    found.truncate(usize::try_from(n).unwrap_or(20));
    Ok(found)
}

/// Which notes the list of all of them has, and in what order.
#[derive(Debug, Clone, Default)]
pub struct Wanted {
    /// Words of the title.
    pub q: String,
    pub tag: String,
    pub collection: Option<i64>,
    /// `own`, or the app it came from.
    pub app: String,
    pub starred: bool,
    /// `changed`, `created` or `title`.
    pub sort: String,
    /// The other way round: oldest first, Z to A.
    pub back: bool,
    pub from: i64,
    pub most: i64,
}

/// The tags a person gave a file (`fusion_resources::metadata`), one row each.
const TAGS: &str = "resource_facts f, json_each(f.data, '$.tags') t WHERE f.source = 'user' AND f.producer = 'user' \
    AND json_valid(f.data) AND t.type = 'text'";
/// Notes that are the person's to read: not in the trash, not a folder.
const ONES: &str = "n.trashed IS NULL AND n.resource_id IS NOT NULL";

/// The notes asked for, a page of them, and how many there are in all.
pub fn listed(st: &Store, w: &Wanted) -> Result<(Vec<Note>, i64)> {
    let mut sql = format!("SELECT * FROM ({ROW} WHERE {ONES} AND {HERE}");
    let mut args = Vec::new();
    if !w.tag.is_empty() {
        sql.push_str(&format!(
            " AND EXISTS (SELECT 1 FROM {TAGS} AND f.resource_id = n.resource_id AND lower(t.value) = ?)"
        ));
        args.push(s(w.tag.to_lowercase()));
    }
    if let Some(c) = w.collection {
        sql.push_str(
            " AND EXISTS (SELECT 1 FROM collection_resources c WHERE c.collection_id = ? AND \
             c.resource_id = n.resource_id AND c.how != 'excluded')",
        );
        args.push(int(c));
    }
    if w.app == "own" {
        sql.push_str(" AND (n.key IS NULL OR n.key LIKE 'own:%')");
    } else if !w.app.is_empty() {
        sql.push_str(" AND n.key LIKE ? ESCAPE '\\'");
        args.push(s(format!("{}:%", plain(&w.app))));
    }
    if w.starred {
        sql.push_str(" AND n.starred IS NOT NULL");
    }
    sql.push(')');
    if !w.q.trim().is_empty() {
        sql.push_str(" WHERE lower(title) LIKE ? ESCAPE '\\'");
        args.push(s(format!("%{}%", plain(&w.q.trim().to_lowercase()))));
    }
    let n = db::one(st, &format!("SELECT COUNT(*) AS n FROM ({sql})"), &args)?
        .and_then(|r| i(at(&r, "n")))
        .unwrap_or(0);
    let (by, down) = match w.sort.as_str() {
        "title" => ("title COLLATE NOCASE", w.back),
        "created" => ("COALESCE(created, first_seen)", !w.back),
        _ => ("changed", !w.back),
    };
    sql.push_str(&format!(
        " ORDER BY {by} {}, id DESC LIMIT ? OFFSET ?",
        if down { "DESC" } else { "ASC" }
    ));
    args.extend([int(w.most.clamp(1, 500)), int(w.from.max(0))]);
    let all = db::all(st, &sql, &args)?.iter().map(Note::of).collect();
    Ok((all, n))
}

/// Text with nothing in it that LIKE reads as a sign.
fn plain(q: &str) -> String {
    q.chars()
        .flat_map(|c| match c {
            '%' | '_' | '\\' => vec!['\\', c],
            c => vec![c],
        })
        .collect()
}

/// A note's tags.
pub fn tags(st: &Store, n: &Note) -> Result<Vec<String>> {
    let Some(r) = n.resource else {
        return Ok(Vec::new());
    };
    Ok(db::all(
        st,
        &format!("SELECT t.value AS tag FROM {TAGS} AND f.resource_id = ?"),
        &[int(r)],
    )?
    .iter()
    .map(|r| text_of(r, "tag"))
    .collect())
}

/// What the notes can be narrowed to: the tags, collections and apps some of them have, and how many.
pub fn kinds(st: &Store) -> Result<Value> {
    let count = |sql: &str| -> Result<Vec<Value>> {
        Ok(db::all(st, sql, &[])?
            .iter()
            .map(|r| json!({"id": text_of(r, "id"), "name": text_of(r, "name"), "notes": i(at(r, "n")).unwrap_or(0)}))
            .collect())
    };
    let app = "CASE WHEN n.key IS NULL OR n.key LIKE 'own:%' THEN 'own' ELSE substr(n.key, 1, instr(n.key, ':') - 1) END";
    Ok(json!({
        "tags": count(&format!("SELECT lower(t.value) AS id, t.value AS name, COUNT(DISTINCT f.resource_id) AS n FROM {TAGS} \
            AND f.resource_id IN (SELECT n.resource_id FROM note_tree n WHERE {ONES}) GROUP BY lower(t.value) \
            ORDER BY n DESC, name LIMIT 200"))?,
        "collections": count(&format!("SELECT c.id AS id, c.name AS name, COUNT(*) AS n FROM collection_resources x \
            JOIN collections c ON c.id = x.collection_id JOIN note_tree n ON n.resource_id = x.resource_id \
            WHERE x.how != 'excluded' AND {ONES} GROUP BY c.id ORDER BY c.name COLLATE NOCASE LIMIT 200"))?,
        "apps": count(&format!("SELECT {app} AS id, {app} AS name, COUNT(*) AS n FROM note_tree n WHERE {ONES} GROUP BY 1 ORDER BY 3 DESC"))?,
    }))
}

/// The notes of the days from one to another.
pub fn days(st: &Store, from: &str, to: &str) -> Result<Vec<Note>> {
    rows(
        st,
        "WHERE n.day BETWEEN ? AND ? AND n.trashed IS NULL ORDER BY n.day LIMIT 400",
        &[s(from), s(to)],
    )
}

/// What a note is in, from the top down.
pub fn above(st: &Store, n: &Note) -> Result<Vec<Note>> {
    let mut out: Vec<Note> = Vec::new();
    let mut up = n.parent;
    while let Some(p) = up {
        if p == n.id || out.len() >= DEEP || out.iter().any(|x| x.id == p) {
            break;
        }
        let Some(x) = by_id(st, p)? else { break };
        up = x.parent;
        out.push(x);
    }
    out.reverse();
    Ok(out)
}

/// A note and everything under it, itself first. `trashed`: only what went to the trash then.
pub fn whole(st: &Store, id: i64, trashed: Option<f64>) -> Result<Vec<Note>> {
    let mut out = Vec::new();
    let mut seen = HashSet::from([id]);
    let mut next = vec![id];
    while let Some(at) = next.pop() {
        let Some(n) = by_id(st, at)? else { continue };
        let (what, args) = match trashed {
            Some(t) => ("n.trashed = ?", vec![int(at), Py::Float(t)]),
            None => ("n.trashed IS NULL", vec![int(at)]),
        };
        let kids = rows(
            st,
            &format!("WHERE n.parent = ? AND {what} ORDER BY n.position DESC, n.id DESC"),
            &args,
        )?;
        next.extend(kids.iter().map(|k| k.id).filter(|k| seen.insert(*k)));
        out.push(n);
    }
    Ok(out)
}

/// The place after the last one there.
fn last(st: &Store, parent: Option<i64>) -> Result<f64> {
    let r = db::one(
        st,
        "SELECT MAX(position) AS p FROM note_tree WHERE parent IS ?",
        &[parent.map_or(Py::None, int)],
    )?;
    Ok(r.and_then(|r| num(&r, "p")).unwrap_or(0.0) + STEP)
}

/// A file as a note, last under `parent`.
pub fn place(
    st: &Store,
    resource: i64,
    key: Option<&str>,
    parent: Option<i64>,
    icon: &str,
    day: Option<&str>,
) -> Result<i64> {
    ensure(st)?;
    let at = last(st, parent)?;
    let id = db::exec(
        st,
        "INSERT INTO note_tree(resource_id, key, parent, position, icon, day, created) VALUES (?, ?, ?, ?, ?, ?, ?)",
        &[
            int(resource),
            key.map_or(Py::None, s),
            parent.map_or(Py::None, int),
            Py::Float(at),
            if icon.is_empty() { Py::None } else { s(icon) },
            day.map_or(Py::None, s),
            Py::Float(clock::time()),
        ],
    )?
    .lastrowid;
    db::commit(st)?;
    Ok(id)
}

/// A folder by its key, made the first time.
pub fn folder(st: &Store, key: &str, title: &str, icon: &str) -> Result<i64> {
    ensure(st)?;
    if let Some(r) = db::one(
        st,
        "SELECT id, trashed FROM note_tree WHERE key = ?",
        &[s(key)],
    )? {
        let id = i(at(&r, "id")).unwrap_or(0);
        if num(&r, "trashed").is_some() {
            db::exec(
                st,
                "UPDATE note_tree SET trashed = NULL WHERE id = ?",
                &[int(id)],
            )?;
            db::commit(st)?;
        }
        return Ok(id);
    }
    let at = last(st, None)?;
    let id = db::exec(
        st,
        "INSERT INTO note_tree(key, title, icon, position, created) VALUES (?, ?, ?, ?, ?)",
        &[
            s(key),
            s(title),
            s(icon),
            Py::Float(at),
            Py::Float(clock::time()),
        ],
    )?
    .lastrowid;
    db::commit(st)?;
    Ok(id)
}

/// A note brought from another app: where it was there.
#[derive(Debug, Clone, Default)]
pub struct Brought {
    pub key: String,
    pub parent: Option<String>,
    /// None: a folder.
    pub resource: Option<i64>,
    pub title: String,
    pub position: f64,
}

/// Notes brought from another app, put where they were there: under what they were under, once that has come too.
/// One that's here already stays where the person has put it since.
pub fn bring(st: &Store, app: &str, name: &str, all: &[Brought]) -> Result<usize> {
    if all.is_empty() {
        return Ok(0);
    }
    let top = folder(st, &format!("{app}:"), name, "📥")?;
    let mut new = 0;
    for b in all {
        let there = db::one(
            st,
            "SELECT id, resource_id FROM note_tree WHERE key = ?1 OR (?2 IS NOT NULL AND resource_id = ?2)",
            &[s(b.key.clone()), b.resource.map_or(Py::None, int)],
        )?;
        if let Some(r) = there {
            if i(at(&r, "resource_id")).is_none()
                && let Some(x) = b.resource
            {
                db::exec(
                    st,
                    "UPDATE note_tree SET resource_id = ? WHERE id = ?",
                    &[int(x), at(&r, "id").clone()],
                )?;
            }
            continue;
        }
        db::exec(
            st,
            "INSERT INTO note_tree(resource_id, key, parent, parent_key, title, position, created) VALUES (?, ?, ?, ?, ?, ?, ?)",
            &[
                b.resource.map_or(Py::None, int),
                s(b.key.clone()),
                int(top),
                b.parent.clone().map_or(Py::None, s),
                s(b.title.clone()),
                Py::Float(b.position),
                Py::Float(clock::time()),
            ],
        )?;
        new += 1;
    }
    // each under its own, now that it may be here
    db::exec(
        st,
        "UPDATE note_tree SET parent = (SELECT u.id FROM note_tree u WHERE u.key = note_tree.parent_key), \
         parent_key = NULL WHERE parent_key IN (SELECT key FROM note_tree WHERE key IS NOT NULL)",
        &[],
    )?;
    db::commit(st)?;
    Ok(new)
}

/// Moves a note under another (None: to the top), before `next` or last.
pub fn put(st: &Store, n: &Note, parent: Option<i64>, next: Option<&Note>) -> Result<()> {
    if let Some(p) = parent {
        let up =
            by_id(st, p)?.ok_or_else(|| db::lookup_error("That note isn't there any more."))?;
        if up.id == n.id || above(st, &up)?.iter().any(|x| x.id == n.id) {
            return Err(db::value_error(format!(
                "“{}” is inside “{}”, so “{}” can't go in there.",
                up.title, n.title, n.title
            )));
        }
        if up.trashed.is_some() {
            return Err(db::value_error(format!(
                "“{}” is in the trash. Put it back first.",
                up.title
            )));
        }
    }
    let place = match next {
        None => last(st, parent)?,
        Some(x) => {
            let all: Vec<Note> = under(st, parent)?
                .into_iter()
                .filter(|k| k.id != n.id)
                .collect();
            let j = all
                .iter()
                .position(|k| k.id == x.id)
                .ok_or_else(|| db::lookup_error("That note was moved meanwhile. Try again."))?;
            let before = if j == 0 {
                all[0].position - 2.0 * STEP
            } else {
                all[j - 1].position
            };
            let after = all[j].position;
            if after - before > 1e-3 {
                f64::midpoint(before, after)
            } else {
                // no room left in between: all of them spread out again
                let mut order: Vec<i64> = all.iter().map(|k| k.id).collect();
                order.insert(j, n.id);
                let spread: Vec<Vec<Py>> = order
                    .iter()
                    .enumerate()
                    .map(|(k, id)| vec![Py::Float((k + 1) as f64 * STEP), int(*id)])
                    .collect();
                db::many(
                    st,
                    "UPDATE note_tree SET position = ? WHERE id = ?",
                    &spread,
                )?;
                (j + 1) as f64 * STEP
            }
        }
    };
    db::exec(
        st,
        "UPDATE note_tree SET parent = ?, parent_key = NULL, position = ? WHERE id = ?",
        &[parent.map_or(Py::None, int), Py::Float(place), int(n.id)],
    )?;
    db::commit(st)
}

/// Sets one column of a note.
pub fn set(st: &Store, id: i64, column: &'static str, v: Py) -> Result<()> {
    db::exec(
        st,
        &format!("UPDATE note_tree SET {column} = ? WHERE id = ?"),
        &[v, int(id)],
    )?;
    db::commit(st)
}
