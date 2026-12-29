//! To-dos (ADR-163): what the owner wants to get done, a line each, in a project or an area ([`crate::homes`]) or in
//! none. The smallest list that can be added to from anywhere: a phone, a Watch, Siri, a link, the assistant.
//!
//! - Each has a `uid`, made where it was written, maybe with no connection. The same uid again is the same to-do, so
//!   one sent twice is there once, and one deleted since doesn't come back.
//! - A deleted one stays as a row with the time it went, so other devices hear of it.
//! - `updated` is this computer's clock, never a device's.
//!
//! The table is the catalogue extension `fusion_todos` (ADR-025's mechanism), made with the first to-do. A home that's
//! deleted leaves its to-dos with no home; brought back, they are in it again (home ids are never reused).

use fusion_catalogue::Store;
use fusion_catalogue::extend::{Extension, Schema, Step};
use fusion_config::Result;
use pycompat::{Dict, Py};

use crate::db::{self, at, i};
use crate::homes;
use crate::py::{dict, int, s, str_or_empty};

/// The meta key a catalogue with to-dos has.
pub const KEY: &str = "fusion_todos";

const V1: &str = r#"
CREATE TABLE IF NOT EXISTS todos (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  uid TEXT NOT NULL UNIQUE,              -- made where it was written
  text TEXT NOT NULL,
  home_id INTEGER,                       -- a project, an area or a resource (homes.id); NULL: none
  due TEXT,                              -- YYYY-MM-DD
  by TEXT NOT NULL DEFAULT 'you',        -- you, or the device it came from
  done REAL,                             -- when it was ticked off
  deleted REAL,                          -- when it was deleted
  created REAL NOT NULL, updated REAL NOT NULL);
CREATE INDEX IF NOT EXISTS todos_updated ON todos(updated);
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

pub const EXTENSION: Extension = Extension {
    name: "fusion_todos",
    marker: KEY,
    ensure: ensure_for_salvage,
};

/// What the program does as it starts: salvage learns the extension. Touches no file.
pub fn register() {
    fusion_catalogue::extend::register(EXTENSION);
}

fn ensure_for_salvage(st: &Store) -> Result<()> {
    SCHEMA.ensure(st).map(|_| ())
}

/// The longest to-do, in characters: more is a note.
pub const LONGEST: usize = 2000;
/// The most done ones listed.
const DONE_SHOWN: i64 = 200;

fn with_homes(st: &Store) -> Result<bool> {
    homes::SCHEMA.present(st)
}

fn select(st: &Store) -> Result<&'static str> {
    Ok(if with_homes(st)? {
        "SELECT t.id, t.uid, t.text, h.id AS home_id, h.name AS home, h.kind AS home_kind, t.due, t.by, t.done, \
         t.deleted, t.created, t.updated FROM todos t LEFT JOIN homes h ON h.id = t.home_id"
    } else {
        "SELECT t.id, t.uid, t.text, NULL AS home_id, NULL AS home, NULL AS home_kind, t.due, t.by, t.done, \
         t.deleted, t.created, t.updated FROM todos t"
    })
}

/// The row a path names: by its uid, else by its number.
fn find(st: &Store, which: &str) -> Result<Dict> {
    let gone = || db::lookup_error("no such to-do");
    if !SCHEMA.present(st)? {
        return Err(gone());
    }
    let sql = select(st)?;
    if let Some(d) = db::one(st, &format!("{sql} WHERE t.uid = ?"), &[s(which)])? {
        return Ok(read(d));
    }
    let id = which.parse::<i64>().map_err(|_| gone())?;
    db::one(st, &format!("{sql} WHERE t.id = ?"), &[int(id)])?
        .map(read)
        .ok_or_else(gone)
}

/// One to-do, for its own page.
pub fn one(st: &Store, which: &str) -> Result<Py> {
    let d = find(st, which)?;
    if matches!(at(&d, "deleted"), Py::None) {
        Ok(Py::Dict(d))
    } else {
        Err(db::lookup_error("no such to-do"))
    }
}

/// A to-do as it reads: `text` is plain, for a phone, a Watch or Siri to show and say; `written` has its links (ADR-197)
/// and is there only when it has some.
fn read(mut d: Dict) -> Dict {
    let written = str_or_empty(at(&d, "text"));
    let plain = crate::pages::plain(&written);
    if plain != written {
        db::set(&mut d, "text", s(plain));
        db::set(&mut d, "written", s(written));
    }
    d
}

/// The to-dos: open ones, the soonest due first, then the oldest; with `done`, the ones ticked off after them, the
/// newest first. `home`: only what's in it.
pub fn list(st: &Store, home: Option<i64>, done: bool) -> Result<Py> {
    let (mut todos, mut open) = (Vec::new(), 0);
    if SCHEMA.present(st)? {
        let sql = select(st)?;
        let (within, args) = match home {
            Some(h) => (" AND t.home_id = ?", vec![int(h)]),
            None => ("", Vec::new()),
        };
        let of = |sql: String| -> Result<Vec<Py>> {
            Ok(db::all(st, &sql, &args)?
                .into_iter()
                .map(|d| Py::Dict(read(d)))
                .collect())
        };
        todos = of(format!(
            "{sql} WHERE t.deleted IS NULL AND t.done IS NULL{within} ORDER BY t.due IS NULL, t.due, t.id"
        ))?;
        open = todos.len() as i64;
        if done {
            todos.extend(of(format!(
                "{sql} WHERE t.deleted IS NULL AND t.done IS NOT NULL{within} ORDER BY t.done DESC, t.id DESC \
                 LIMIT {DONE_SHOWN}"
            ))?);
        }
    }
    Ok(dict([("todos", Py::List(todos)), ("open", int(open))]))
}

fn text_of(d: &Dict) -> Result<Option<String>> {
    let Some(v) = d.get_str("text") else {
        return Ok(None);
    };
    let text = str_or_empty(v)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if text.is_empty() {
        return Err(db::value_error("Say what there is to do."));
    }
    if crate::pages::plain(&text).chars().count() > LONGEST {
        return Err(db::value_error(
            "This is too long for a to-do. Add it as a note.",
        ));
    }
    Ok(Some(text))
}

fn due_of(d: &Dict) -> Result<Option<Py>> {
    let Some(v) = d.get_str("due") else {
        return Ok(None);
    };
    let day = str_or_empty(v);
    let day = day.trim();
    if day.is_empty() {
        return Ok(Some(Py::None));
    }
    if !is_day(day) {
        return Err(db::value_error("due is a day, as 2027-01-31"));
    }
    Ok(Some(s(day)))
}

fn is_day(t: &str) -> bool {
    let parts: Vec<&str> = t.split('-').collect();
    let [y, m, d] = parts.as_slice() else {
        return false;
    };
    let n = |x: &str, len: usize| {
        (x.len() == len && x.bytes().all(|b| b.is_ascii_digit()))
            .then(|| x.parse::<u32>().ok())
            .flatten()
    };
    let (Some(y), Some(m), Some(d)) = (n(y, 4), n(m, 2), n(d, 2)) else {
        return false;
    };
    let most = match m {
        2 if y.is_multiple_of(4) && (!y.is_multiple_of(100) || y.is_multiple_of(400)) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        1..=12 => 31,
        _ => return false,
    };
    (1..=most).contains(&d)
}

/// The home a to-do is for: by its number, or as someone says its name (its other words count too; a project before
/// an area before a resource). The name when there's no such home.
fn home_of(st: &Store, d: &Dict) -> Result<Option<(Py, Option<String>)>> {
    if let Some(v) = d.get_str("home_id") {
        if matches!(v, Py::None) {
            return Ok(Some((Py::None, None)));
        }
        let id =
            crate::py::py_int(v).map_err(|_| db::value_error("home_id is a home's id, or null"))?;
        let there = with_homes(st)?
            && db::one(st, "SELECT 1 FROM homes WHERE id = ?", &[int(id)])?.is_some();
        return if there {
            Ok(Some((int(id), None)))
        } else {
            Err(db::lookup_error("no such home"))
        };
    }
    let Some(v) = d.get_str("home") else {
        return Ok(None);
    };
    let said = str_or_empty(v).trim().to_string();
    let want = homes::fold(&said);
    if want.is_empty() {
        return Ok(Some((Py::None, None)));
    }
    if with_homes(st)? {
        let all = db::all(
            st,
            "SELECT id, name, aliases FROM homes WHERE archived = 0 ORDER BY \
             CASE kind WHEN 'project' THEN 0 WHEN 'area' THEN 1 ELSE 2 END, id",
            &[],
        )?;
        let named = all
            .iter()
            .find(|h| homes::fold(&str_or_empty(at(h, "name"))) == want);
        let found = named.or_else(|| {
            all.iter().find(|h| {
                matches!(db::loads(at(h, "aliases")), Some(Py::List(words))
                    if words.iter().any(|w| homes::fold(&w.to_str()) == want))
            })
        });
        if let Some(h) = found {
            return Ok(Some((at(h, "id").clone(), None)));
        }
    }
    Ok(Some((Py::None, Some(said))))
}

/// A new to-do: `{text, uid?, home_id? or home?, due?, by?}`. `home_missing` in the answer is a home's name nothing
/// has. A uid that's known already answers the to-do as it is now.
pub fn add(st: &Store, d: &Dict) -> Result<Py> {
    let text = text_of(d)?.ok_or_else(|| db::value_error("Say what there is to do."))?;
    let uid = str_or_empty(crate::db::at(d, "uid")).trim().to_string();
    let uid = if uid.is_empty() {
        format!("{:032x}", fastrand::u128(..))
    } else if uid.len() >= 8
        && uid.len() <= 64
        && uid.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    {
        uid
    } else {
        return Err(db::value_error(
            "a to-do's uid is 8 to 64 letters, digits and hyphens",
        ));
    };
    let due = due_of(d)?.unwrap_or(Py::None);
    let (home, missing) = home_of(st, d)?.unwrap_or((Py::None, None));
    SCHEMA.ensure(st)?;
    let by = str_or_empty(crate::db::at(d, "by"));
    let by: String = by.trim().chars().take(60).collect();
    let t = Py::Float(crate::graph::now());
    db::exec(
        st,
        "INSERT INTO todos(uid, text, home_id, due, by, created, updated) VALUES (?, ?, ?, ?, ?, ?, ?) \
         ON CONFLICT(uid) DO NOTHING",
        &[
            s(&uid),
            s(text),
            home,
            due,
            s(if by.is_empty() { "you".into() } else { by }),
            t.clone(),
            t,
        ],
    )?;
    db::commit(st)?;
    let mut out = find(st, &uid)?;
    if let Some(name) = missing {
        db::set(&mut out, "home_missing", s(name));
    }
    Ok(Py::Dict(out))
}

/// A to-do changed, by its number or uid: only what's named of `{text, home_id or home, due, done, deleted}`; `done`
/// and `deleted` are true or false.
pub fn change(st: &Store, which: &str, d: &Dict) -> Result<Py> {
    let was = find(st, which)?;
    let now = Py::Float(crate::graph::now());
    let mut sets: Vec<(&str, Py)> = Vec::new();
    // (a phone sends back the plain words it was given: the links in them stay)
    if let Some(text) = text_of(d)?.filter(|t| *t != str_or_empty(at(&was, "text"))) {
        sets.push(("text", s(text)));
    }
    if let Some(due) = due_of(d)? {
        sets.push(("due", due));
    }
    let mut missing = None;
    if let Some((home, name)) = home_of(st, d)? {
        // (a name nothing has leaves it where it is)
        if name.is_none() {
            sets.push(("home_id", home));
        }
        missing = name;
    }
    for k in ["done", "deleted"] {
        if let Some(v) = d.get_str(k) {
            // (ticked twice, it keeps its first time)
            let on = v.truthy();
            if on != !matches!(at(&was, k), Py::None) {
                sets.push((k, if on { now.clone() } else { Py::None }));
            }
        }
    }
    let id = i(at(&was, "id")).unwrap_or_default();
    if !sets.is_empty() {
        let cols: Vec<String> = sets.iter().map(|(k, _)| format!("{k} = ?")).collect();
        let mut args: Vec<Py> = sets.into_iter().map(|(_, v)| v).collect();
        args.extend([now, int(id)]);
        db::exec(
            st,
            &format!(
                "UPDATE todos SET {}, updated = ? WHERE id = ?",
                cols.join(", ")
            ),
            &args,
        )?;
        db::commit(st)?;
    }
    let mut out = find(st, &id.to_string())?;
    if let Some(name) = missing {
        db::set(&mut out, "home_missing", s(name));
    }
    Ok(Py::Dict(out))
}

/// A to-do deleted. `change` with `deleted: false` brings it back.
pub fn remove(st: &Store, which: &str) -> Result<Py> {
    let mut d = Dict::new();
    db::set(&mut d, "deleted", Py::Bool(true));
    change(st, which, &d)
}

#[cfg(test)]
#[path = "todos_tests.rs"]
mod tests;
