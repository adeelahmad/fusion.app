//! Homes (ADR-097): where things belong for you, the PARA way (projects, areas, resources), organised just enough.
//!
//! A home is a project, an area or a resource; homes nest (a sub-project, a resource under an area) and hold no
//! content of their own: a home's page is a view of what is filed into it. A thing is filed into at most one home
//! (`filings`, by its target: `e7` a graph thing, `t9` an ontology topic, `g3` a graph group, `v3` a person, `d4` a
//! dataset, `c2` a collection, `m12` a recording, `x45` a file, `f:<id>` a workflow). Recordings and files are rarely
//! filed by hand: they take their home from their topics, the graph things they mention most (`kg_evidence`) and the
//! topics they're assigned to (`onto_assign`). What has no home yet is in "Needs a home", a view, not a table.
//!
//! The tables are the catalogue extension `fusion_homes` (ADR-025's mechanism), made the first time a home is made or
//! a thing filed, never as the catalogue opens: readers ask [`SCHEMA`]`.present` and answer "no homes yet" without it.
//! Filing suggestions are cheap rungs only (a home's name or alias in the thing's name; a graph neighbour already
//! filed): nothing is filed without you picking it.

use std::collections::{HashMap, HashSet};

use fusion_catalogue::Store;
use fusion_catalogue::extend::{Extension, Schema, Step};
use fusion_config::Result;
use pycompat::{Dict, Py};

use crate::db::{self, at, i};
use crate::py::{dict, int, list, s, str_or_empty};

/// The meta key a catalogue with homes has.
pub const KEY: &str = "fusion_homes";

const V1: &str = r#"
CREATE TABLE IF NOT EXISTS homes (
  id INTEGER PRIMARY KEY AUTOINCREMENT,  -- never reused: an undone delete comes back with its id
  kind TEXT NOT NULL,                    -- project | area | resource
  name TEXT NOT NULL,
  parent_id INTEGER REFERENCES homes(id) ON DELETE SET NULL,
  status TEXT,                           -- projects: active | paused | done
  archived INTEGER NOT NULL DEFAULT 0,   -- hidden, with all it holds, from the default views
  review_every_days INTEGER,             -- projects: look at it again every N days (Homes › Review)
  last_reviewed REAL,
  aliases TEXT,                          -- JSON: other words that mean this home (filing suggestions)
  note TEXT,
  by TEXT NOT NULL DEFAULT 'you',        -- you | upgrade
  created REAL, updated REAL);
CREATE UNIQUE INDEX IF NOT EXISTS homes_kind_name ON homes(kind, name COLLATE NOCASE);
CREATE INDEX IF NOT EXISTS homes_parent ON homes(parent_id);
CREATE TABLE IF NOT EXISTS filings (
  target TEXT PRIMARY KEY,               -- e7 | t9 | g3 | v3 | d4 | c2 | m12 | x45 | f:<id>
  home_id INTEGER NOT NULL REFERENCES homes(id) ON DELETE CASCADE,
  by TEXT NOT NULL,                      -- you | alias | graph | upgrade
  score REAL,
  confirmed INTEGER NOT NULL DEFAULT 1,  -- 0: suggested by Fusion and not looked at yet
  at REAL);
CREATE INDEX IF NOT EXISTS filings_home ON filings(home_id);
"#;

/// v2: the AI model's guesses at where things with no home go (a home's id, or none fits), kept until homes change.
const V2: &str = r#"
CREATE TABLE IF NOT EXISTS home_guesses (
  target TEXT PRIMARY KEY,
  home_id INTEGER REFERENCES homes(id) ON DELETE CASCADE,  -- NULL: the model saw no home for it
  by TEXT NOT NULL,                      -- the model's name
  score REAL, why TEXT, at REAL);
"#;

pub const SCHEMA: Schema = Schema {
    key: KEY,
    steps: &[
        Step {
            version: 1,
            sql: V1,
            tolerate: false,
        },
        Step {
            version: 2,
            sql: V2,
            tolerate: false,
        },
    ],
    columns: &[],
};

pub const EXTENSION: Extension = Extension {
    name: "fusion_homes",
    marker: KEY,
    ensure: ensure_for_salvage,
};

/// What the program does as it starts: salvage learns the extension. Touches no file.
pub fn register() {
    fusion_catalogue::extend::register(EXTENSION);
    crate::graph_review::add_organiser("homes", organise);
}

/// The daily pass's share: a few AI batches of things with no home (guesses only).
fn organise(
    st: &Store,
    ask: crate::graph_review::Ask<'_>,
    by: &str,
    batches: usize,
) -> Result<usize> {
    let out = ai_round(st, ask, by, batches, None)?;
    Ok(crate::py::get(&out, "asked").and_then(i).unwrap_or(0) as usize)
}

fn ensure_for_salvage(st: &Store) -> Result<()> {
    SCHEMA.ensure(st).map(|_| ())
}

/// The kinds of home, in the order pages show them.
pub const KINDS: [&str; 3] = ["project", "area", "resource"];
/// A project's statuses.
pub const STATUSES: [&str; 3] = ["active", "paused", "done"];
/// How often a new project asks to be looked at again, in days.
pub const REVIEW_DAYS: i64 = 7;
/// Graph things that are never topics (people have their own pages and are filed as people; dates are when).
const NOT_TOPICS: [&str; 3] = ["Person", "Date", "Time"];
const DAY: f64 = 86_400.0;

fn now() -> f64 {
    crate::graph::now()
}

fn there(st: &Store) -> Result<bool> {
    SCHEMA.present(st)
}

fn table_there(st: &Store, name: &str) -> Result<bool> {
    Ok(db::one(
        st,
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?",
        &[s(name)],
    )?
    .is_some())
}

/// Words folded for matching: lower case, letters and digits, one space between.
pub fn fold(text: &str) -> String {
    text.chars()
        .map(|c| {
            if c.is_alphanumeric() {
                c.to_lowercase().next().unwrap_or(c)
            } else {
                ' '
            }
        })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

// ───────────── targets ─────────────

/// A target split into its kind letter and id (`f:` workflows keep their id as text).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    Row(char, i64),
    Workflow(String),
}

/// What a target is, as words (for pages and errors).
pub fn kind_word(prefix: char) -> &'static str {
    match prefix {
        'e' | 't' => "topic",
        'g' => "group",
        'v' => "person",
        'd' => "dataset",
        'c' => "collection",
        'm' => "recording",
        'k' => "clip",
        'x' => "file",
        _ => "thing",
    }
}

pub fn parse(target: &str) -> Result<Target> {
    let t = target.trim();
    if let Some(id) = t.strip_prefix("f:") {
        if id.is_empty() {
            return Err(db::value_error("a workflow is f:<its id>"));
        }
        return Ok(Target::Workflow(id.to_string()));
    }
    let mut chars = t.chars();
    let prefix = chars.next().unwrap_or(' ');
    let id = chars.as_str().parse::<i64>().ok().filter(|n| *n > 0);
    match (prefix, id) {
        ('e' | 't' | 'g' | 'v' | 'd' | 'c' | 'm' | 'k' | 'x', Some(n)) => {
            Ok(Target::Row(prefix, n))
        }
        _ => Err(db::value_error(format!(
            "{t:?} isn't something that can be filed: use e7 (a graph thing), t9 (a topic), g3 (a group), v3 (a \
             person), d4 (a dataset), c2 (a collection), m12 (a recording), k5 (a clip), x45 (a file) or f:<id> (a workflow)"
        ))),
    }
}

/// A thing's name, kind and page, or None when it's gone.
pub fn describe(st: &Store, target: &str) -> Result<Option<Dict>> {
    let t = parse(target)?;
    let row = |sql: &str, id: i64, table: &str| -> Result<Option<Dict>> {
        if !table_there(st, table)? {
            return Ok(None);
        }
        db::one(st, sql, &[int(id)])
    };
    let (name, detail, href) = match t {
        Target::Workflow(id) => (id.clone(), String::new(), format!("/workflows/{id}")),
        Target::Row(p, id) => {
            let found = match p {
                'e' => row(
                    "SELECT name, type AS detail FROM kg_entities WHERE id = ?",
                    id,
                    "kg_entities",
                )?,
                't' => row(
                    "SELECT name, '' AS detail FROM onto_topics WHERE id = ?",
                    id,
                    "onto_topics",
                )?,
                'g' => row(
                    "SELECT title AS name, '' AS detail FROM kg_groups WHERE id = ?",
                    id,
                    "kg_groups",
                )?,
                'v' => row(
                    "SELECT name, '' AS detail FROM voices WHERE id = ?",
                    id,
                    "voices",
                )?,
                'd' => row(
                    "SELECT COALESCE(NULLIF(title, ''), slug) AS name, slug AS detail FROM datasets WHERE id = ?",
                    id,
                    "datasets",
                )?,
                'c' => row(
                    "SELECT name, '' AS detail FROM collections WHERE id = ?",
                    id,
                    "collections",
                )?,
                'm' => row(
                    "SELECT name, '' AS detail FROM media WHERE id = ?",
                    id,
                    "media",
                )?,
                'k' => crate::moments::get(st, id)?.map(|k| {
                    let mut d = Dict::new();
                    db::set(&mut d, "name", at(&k, "title").clone());
                    db::set(
                        &mut d,
                        "detail",
                        s(format!(
                            "{}?t={}",
                            str_or_empty(at(&k, "media_id")),
                            crate::py::number(at(&k, "t0")).unwrap_or_default() as i64
                        )),
                    );
                    d
                }),
                _ => row(
                    "SELECT COALESCE(NULLIF(title, ''), name) AS name, kind AS detail FROM resources WHERE id = ?",
                    id,
                    "resources",
                )?,
            };
            let Some(r) = found else {
                return Ok(None);
            };
            let name = str_or_empty(at(&r, "name"));
            let detail = str_or_empty(at(&r, "detail"));
            let href = match p {
                'v' => format!("/people/{}", db::quote(&name)),
                'e' if detail == "Person" => format!("/graph/node/e{id}"),
                'e' | 't' | 'g' => format!("/datasets/topic/{p}{id}"),
                'd' => format!("/datasets/{}", db::quote(&detail)),
                'c' => format!("/collections/{id}"),
                'm' => format!("/file/{id}"),
                'k' => format!("/file/{detail}"),
                _ => format!("/resource/x{id}"),
            };
            (name, detail, href)
        }
    };
    let prefix = target.trim().chars().next().unwrap_or(' ');
    let kind = if target.trim().starts_with("f:") {
        "workflow"
    } else {
        kind_word(prefix)
    };
    let mut d = Dict::new();
    db::set(&mut d, "target", s(target.trim()));
    db::set(&mut d, "name", s(name));
    db::set(&mut d, "kind", s(kind));
    db::set(&mut d, "detail", s(detail));
    db::set(&mut d, "href", s(href));
    Ok(Some(d))
}

// ───────────── homes ─────────────

fn text_field(d: &Dict, k: &str) -> Option<String> {
    match d.get_str(k) {
        None | Some(Py::None) => None,
        Some(v) => Some(v.to_str().trim().to_string()),
    }
}

fn int_field(d: &Dict, k: &str) -> Result<Option<i64>> {
    match d.get_str(k) {
        None | Some(Py::None) => Ok(None),
        Some(Py::Str(t)) if t.trim().is_empty() => Ok(None),
        Some(v) => crate::py::py_int(v)
            .map(Some)
            .map_err(|_| db::value_error(format!("{k} is a whole number"))),
    }
}

fn check_kind(kind: &str) -> Result<()> {
    if KINDS.contains(&kind) {
        Ok(())
    } else {
        Err(db::value_error(
            "a home is a project, an area or a resource (kind: project | area | resource)",
        ))
    }
}

fn check_status(status: &str) -> Result<()> {
    if STATUSES.contains(&status) {
        Ok(())
    } else {
        Err(db::value_error(
            "a project is active, paused or done (status)",
        ))
    }
}

fn aliases_json(v: Option<&Py>) -> Result<Option<String>> {
    match v {
        None | Some(Py::None) => Ok(None),
        Some(Py::List(items)) => {
            let words: Vec<String> = items
                .iter()
                .map(|x| x.to_str().trim().to_string())
                .filter(|x| !x.is_empty())
                .collect();
            Ok(Some(db::dumps_u(&crate::py::strs(&words))))
        }
        Some(Py::Str(t)) => {
            let words: Vec<String> = t
                .split(',')
                .map(|x| x.trim().to_string())
                .filter(|x| !x.is_empty())
                .collect();
            Ok(Some(db::dumps_u(&crate::py::strs(&words))))
        }
        Some(_) => Err(db::value_error("aliases are a list of words")),
    }
}

fn get_home(st: &Store, id: i64) -> Result<Dict> {
    if !there(st)? {
        return Err(db::lookup_error("no such home"));
    }
    db::one(st, "SELECT * FROM homes WHERE id = ?", &[int(id)])?
        .ok_or_else(|| db::lookup_error("no such home"))
}

/// A home as pages read it: aliases as a list, archived as a bool, when it's next due for a look.
fn shaped(mut h: Dict) -> Dict {
    let aliases = db::loads(at(&h, "aliases")).unwrap_or(Py::List(Vec::new()));
    db::set(&mut h, "aliases", aliases);
    let archived = at(&h, "archived").truthy();
    db::set(&mut h, "archived", Py::Bool(archived));
    let due = next_review(&h);
    db::set(&mut h, "next_review", due.map_or(Py::None, Py::Float));
    let is_due = !archived && due.is_some_and(|t| t <= now());
    db::set(&mut h, "due", Py::Bool(is_due));
    h
}

fn next_review(h: &Dict) -> Option<f64> {
    if str_or_empty(at(h, "kind")) != "project" || str_or_empty(at(h, "status")) == "done" {
        return None;
    }
    let every = i(at(h, "review_every_days")).filter(|d| *d > 0)?;
    let from = crate::py::number(at(h, "last_reviewed"))
        .or_else(|| crate::py::number(at(h, "created")))?;
    Some(from + every as f64 * DAY)
}

/// The parent chain would loop: `parent` is `id` or one of its children.
fn loops(st: &Store, id: i64, parent: i64) -> Result<bool> {
    let mut at_ = Some(parent);
    let mut seen = HashSet::new();
    while let Some(p) = at_ {
        if p == id || !seen.insert(p) {
            return Ok(true);
        }
        at_ = i(&db::scalar(
            st,
            "SELECT parent_id FROM homes WHERE id = ?",
            &[int(p)],
        )?);
    }
    Ok(false)
}

/// Every home with how much is filed in it, plus what's waiting: things with no home, projects due for a look, and
/// what an upgrade could make homes of.
pub fn overview(st: &Store) -> Result<Py> {
    let homes: Vec<Py> = if there(st)? {
        db::all(
            st,
            "SELECT h.*, (SELECT count(*) FROM filings f WHERE f.home_id = h.id) AS filed, \
             (SELECT count(*) FROM homes c WHERE c.parent_id = h.id) AS children \
             FROM homes h ORDER BY CASE h.kind WHEN 'project' THEN 0 WHEN 'area' THEN 1 ELSE 2 END, \
             h.name COLLATE NOCASE",
            &[],
        )?
        .into_iter()
        .map(|h| Py::Dict(shaped(h)))
        .collect()
    } else {
        Vec::new()
    };
    let due = homes
        .iter()
        .filter(|h| crate::py::get(h, "due").is_some_and(Py::truthy))
        .count();
    let (waiting, _) = unfiled(st, None, 0, 0)?;
    Ok(dict([
        ("homes", Py::List(homes)),
        ("kinds", crate::py::strs(&KINDS)),
        ("statuses", crate::py::strs(&STATUSES)),
        ("needs", int(waiting)),
        ("due", int(due as i64)),
        ("seed", seedable(st)?),
    ]))
}

/// A new home: `{kind, name, parent_id?, status?, review_every_days?, aliases?, note?}`. With `same_ok`, one of that
/// kind and name that's there already is the answer: a phone may send the same one twice.
pub fn create(st: &Store, d: &Dict) -> Result<Py> {
    let kind = text_field(d, "kind").unwrap_or_default();
    check_kind(&kind)?;
    let name = text_field(d, "name").unwrap_or_default();
    if name.is_empty() {
        return Err(db::value_error("a home needs a name"));
    }
    SCHEMA.ensure(st)?;
    let same = db::one(
        st,
        "SELECT id FROM homes WHERE kind = ? AND name = ? COLLATE NOCASE",
        &[s(&kind), s(&name)],
    )?;
    if let Some(h) = same {
        if d.get_str("same_ok").is_some_and(Py::truthy) {
            return Ok(Py::Dict(shaped(get_home(
                st,
                i(at(&h, "id")).unwrap_or_default(),
            )?)));
        }
        return Err(db::value_error(format!(
            "there is already a {kind} called {name}"
        )));
    }
    let parent = int_field(d, "parent_id")?;
    if let Some(p) = parent {
        get_home(st, p)?;
    }
    let project = kind == "project";
    let status = text_field(d, "status").filter(|x| !x.is_empty());
    if let Some(x) = &status {
        check_status(x)?;
    }
    let status = status.or_else(|| project.then(|| "active".to_string()));
    let every = int_field(d, "review_every_days")?.or(project.then_some(REVIEW_DAYS));
    let t = now();
    let id = db::exec(
        st,
        "INSERT INTO homes(kind, name, parent_id, status, archived, review_every_days, aliases, note, by, created, \
         updated) VALUES (?, ?, ?, ?, 0, ?, ?, ?, ?, ?, ?)",
        &[
            s(&kind),
            s(&name),
            parent.map_or(Py::None, int),
            status.map_or(Py::None, s),
            every.filter(|x| *x > 0).map_or(Py::None, int),
            aliases_json(d.get_str("aliases"))?.map_or(Py::None, s),
            text_field(d, "note")
                .filter(|x| !x.is_empty())
                .map_or(Py::None, s),
            s(text_field(d, "by").unwrap_or_else(|| "you".into())),
            Py::Float(t),
            Py::Float(t),
        ],
    )?
    .lastrowid;
    db::commit(st)?;
    Ok(Py::Dict(shaped(get_home(st, id)?)))
}

/// A home changed: any of `{name, kind, parent_id, status, archived, review_every_days, aliases, note}`.
pub fn edit(st: &Store, id: i64, d: &Dict) -> Result<Py> {
    let h = get_home(st, id)?;
    let mut sets: Vec<(&str, Py)> = Vec::new();
    let kind = match text_field(d, "kind") {
        Some(k) => {
            check_kind(&k)?;
            sets.push(("kind", s(&k)));
            k
        }
        None => str_or_empty(at(&h, "kind")),
    };
    if let Some(n) = text_field(d, "name") {
        if n.is_empty() {
            return Err(db::value_error("a home needs a name"));
        }
        sets.push(("name", s(n)));
    }
    if d.get_str("parent_id").is_some() {
        let p = int_field(d, "parent_id")?;
        if let Some(p) = p {
            get_home(st, p)?;
            if loops(st, id, p)? {
                return Err(db::value_error(
                    "a home can't sit inside itself or one of its own homes",
                ));
            }
        }
        sets.push(("parent_id", p.map_or(Py::None, int)));
    }
    if d.get_str("status").is_some() {
        let x = text_field(d, "status").filter(|x| !x.is_empty());
        if let Some(x) = &x {
            check_status(x)?;
        }
        sets.push(("status", x.map_or(Py::None, s)));
    }
    if let Some(a) = d.get_str("archived") {
        sets.push(("archived", int(i64::from(a.truthy()))));
    }
    if d.get_str("review_every_days").is_some() {
        let every = int_field(d, "review_every_days")?.filter(|x| *x > 0);
        sets.push(("review_every_days", every.map_or(Py::None, int)));
    }
    if d.get_str("aliases").is_some() {
        sets.push((
            "aliases",
            aliases_json(d.get_str("aliases"))?.map_or(Py::None, s),
        ));
    }
    if d.get_str("note").is_some() {
        sets.push((
            "note",
            text_field(d, "note")
                .filter(|x| !x.is_empty())
                .map_or(Py::None, s),
        ));
    }
    if kind == "project" && at(&h, "kind") != &s("project") && d.get_str("status").is_none() {
        sets.push(("status", s("active")));
    }
    if !sets.is_empty() {
        let name = sets
            .iter()
            .find(|(k, _)| *k == "name")
            .map_or_else(|| str_or_empty(at(&h, "name")), |(_, v)| v.to_str());
        if db::one(
            st,
            "SELECT id FROM homes WHERE kind = ? AND name = ? COLLATE NOCASE AND id != ?",
            &[s(&kind), s(&name), int(id)],
        )?
        .is_some()
        {
            return Err(db::value_error(format!(
                "there is already a {kind} called {name}"
            )));
        }
        let cols = sets
            .iter()
            .map(|(k, _)| format!("{k} = ?"))
            .collect::<Vec<_>>()
            .join(", ");
        let mut args: Vec<Py> = sets.into_iter().map(|(_, v)| v).collect();
        args.push(Py::Float(now()));
        args.push(int(id));
        db::exec(
            st,
            &format!("UPDATE homes SET {cols}, updated = ? WHERE id = ?"),
            &args,
        )?;
        db::commit(st)?;
    }
    Ok(Py::Dict(shaped(get_home(st, id)?)))
}

/// A home deleted. What is filed in it goes back to "Needs a home" and its homes move up to its parent. The answer
/// holds everything [`restore`] needs to undo it.
pub fn remove(st: &Store, id: i64) -> Result<Py> {
    let h = get_home(st, id)?;
    let filings = db::all(st, "SELECT * FROM filings WHERE home_id = ?", &[int(id)])?;
    let children: Vec<Py> = db::rows(
        st,
        "SELECT id FROM homes WHERE parent_id = ? ORDER BY id",
        &[int(id)],
    )?
    .into_iter()
    .filter_map(|r| r.into_iter().next())
    .collect();
    db::exec(
        st,
        "UPDATE homes SET parent_id = ? WHERE parent_id = ?",
        &[at(&h, "parent_id").clone(), int(id)],
    )?;
    db::exec(st, "DELETE FROM filings WHERE home_id = ?", &[int(id)])?;
    db::exec(st, "DELETE FROM homes WHERE id = ?", &[int(id)])?;
    db::commit(st)?;
    Ok(dict([
        ("home", Py::Dict(h)),
        (
            "filings",
            Py::List(filings.into_iter().map(Py::Dict).collect()),
        ),
        ("children", Py::List(children)),
    ]))
}

/// A deleted home back, as [`remove`] answered: its id, what was filed in it (where nothing was filed since) and its
/// homes.
pub fn restore(st: &Store, d: &Dict) -> Result<Py> {
    let Some(Py::Dict(h)) = d.get_str("home") else {
        return Err(db::value_error(
            "send back what deleting the home answered ({home, filings, children})",
        ));
    };
    SCHEMA.ensure(st)?;
    let id = i(at(h, "id")).ok_or_else(|| db::value_error("the home has no id"))?;
    let kind = str_or_empty(at(h, "kind"));
    check_kind(&kind)?;
    let cols = [
        "id",
        "kind",
        "name",
        "parent_id",
        "status",
        "archived",
        "review_every_days",
        "last_reviewed",
        "aliases",
        "note",
        "by",
        "created",
        "updated",
    ];
    let args: Vec<Py> = cols.iter().map(|c| at(h, c).clone()).collect();
    db::exec(
        st,
        &format!(
            "INSERT INTO homes({}) VALUES ({})",
            cols.join(", "),
            db::marks(cols.len())
        ),
        &args,
    )
    .map_err(|_| {
        db::value_error(format!(
            "that home can't come back: a {kind} with its name or id is there again"
        ))
    })?;
    if let Some(Py::List(fs)) = d.get_str("filings") {
        for f in fs {
            if let Py::Dict(f) = f {
                db::exec(
                    st,
                    "INSERT OR IGNORE INTO filings(target, home_id, by, score, confirmed, at) VALUES (?, ?, ?, ?, ?, ?)",
                    &[
                        at(f, "target").clone(),
                        int(id),
                        at(f, "by").clone(),
                        at(f, "score").clone(),
                        at(f, "confirmed").clone(),
                        at(f, "at").clone(),
                    ],
                )?;
            }
        }
    }
    if let Some(Py::List(cs)) = d.get_str("children") {
        for c in cs {
            if let Some(c) = i(c) {
                db::exec(
                    st,
                    "UPDATE homes SET parent_id = ? WHERE id = ?",
                    &[int(id), int(c)],
                )?;
            }
        }
    }
    db::commit(st)?;
    Ok(Py::Dict(shaped(get_home(st, id)?)))
}

/// A project looked at: its next look is in its review_every_days.
pub fn reviewed(st: &Store, id: i64) -> Result<Py> {
    get_home(st, id)?;
    db::exec(
        st,
        "UPDATE homes SET last_reviewed = ? WHERE id = ?",
        &[Py::Float(now()), int(id)],
    )?;
    db::commit(st)?;
    Ok(Py::Dict(shaped(get_home(st, id)?)))
}

// ───────────── filing ─────────────

/// Things filed (or unfiled, with no `home`). Each answer says where it was before, for Undo.
pub fn file(st: &Store, targets: &[String], home: Option<i64>, by: &str) -> Result<Py> {
    if targets.is_empty() {
        return Err(db::value_error("what should be filed? (target or targets)"));
    }
    let parsed: Vec<String> = targets
        .iter()
        .map(|t| parse(t).map(|_| t.trim().to_string()))
        .collect::<Result<_>>()?;
    if home.is_none() && !there(st)? {
        return Ok(dict([("filed", Py::List(Vec::new()))]));
    }
    SCHEMA.ensure(st)?;
    if let Some(h) = home {
        get_home(st, h)?;
    }
    let mut out = Vec::new();
    for t in parsed {
        let before = i(&db::scalar(
            st,
            "SELECT home_id FROM filings WHERE target = ?",
            &[s(&t)],
        )?);
        match home {
            Some(h) => {
                db::exec(
                    st,
                    "INSERT OR REPLACE INTO filings(target, home_id, by, score, confirmed, at) VALUES (?, ?, ?, NULL, 1, ?)",
                    &[s(&t), int(h), s(by), Py::Float(now())],
                )?;
            }
            None => {
                db::exec(st, "DELETE FROM filings WHERE target = ?", &[s(&t)])?;
            }
        }
        out.push(dict([
            ("target", s(&t)),
            ("home_id", home.map_or(Py::None, int)),
            ("before", before.map_or(Py::None, int)),
        ]));
    }
    db::commit(st)?;
    Ok(dict([("filed", Py::List(out))]))
}

/// Where a thing belongs: its own filing, else (recordings and files) the home of the topics it's most about.
pub fn home_of(st: &Store, target: &str) -> Result<Py> {
    let t = parse(target)?;
    let target = target.trim();
    let none = || dict([("target", s(target)), ("home", Py::None), ("how", Py::None)]);
    if !there(st)? {
        return Ok(none());
    }
    if let Some(h) = i(&db::scalar(
        st,
        "SELECT home_id FROM filings WHERE target = ?",
        &[s(target)],
    )?) {
        return Ok(dict([
            ("target", s(target)),
            ("home", Py::Dict(shaped(get_home(st, h)?))),
            ("how", s("filed")),
        ]));
    }
    let Target::Row(p @ ('m' | 'x'), id) = t else {
        return Ok(none());
    };
    let mut votes: HashMap<i64, f64> = HashMap::new();
    if p == 'm' && table_there(st, "kg_evidence")? {
        for r in db::rows(
            st,
            "SELECT f.home_id, count(*) FROM kg_evidence v JOIN filings f ON f.target = 'e' || v.entity_id \
             WHERE v.media_id = ? GROUP BY f.home_id",
            &[int(id)],
        )? {
            if let (Some(h), Some(n)) = (r.first().and_then(i), r.get(1).and_then(i)) {
                *votes.entry(h).or_default() += n as f64;
            }
        }
    }
    if table_there(st, "onto_assign")? {
        for r in db::rows(
            st,
            "SELECT f.home_id, SUM(COALESCE(a.score, 1)) FROM onto_assign a JOIN filings f ON f.target = 't' || \
             a.topic_id WHERE a.target = ? GROUP BY f.home_id",
            &[s(target)],
        )? {
            if let (Some(h), Some(n)) =
                (r.first().and_then(i), r.get(1).and_then(crate::py::number))
            {
                *votes.entry(h).or_default() += n;
            }
        }
    }
    let best = votes
        .into_iter()
        .max_by(|a, b| a.1.total_cmp(&b.1).then(b.0.cmp(&a.0)));
    Ok(match best {
        Some((h, _)) => dict([
            ("target", s(target)),
            ("home", Py::Dict(shaped(get_home(st, h)?))),
            ("how", s("topics")),
        ]),
        None => none(),
    })
}

// ───────────── needs a home ─────────────

/// The things that can need a home, as (prefix, SQL of `id, name, weight`), where their table is there.
fn candidates(st: &Store) -> Result<Vec<(char, String)>> {
    let skip = NOT_TOPICS
        .iter()
        .map(|t| format!("'{t}'"))
        .collect::<Vec<_>>()
        .join(", ");
    let all = [
        (
            'e',
            "kg_entities",
            format!(
                "SELECT e.id, e.name, (SELECT count(*) FROM kg_evidence v WHERE v.entity_id = e.id) AS weight \
                 FROM kg_entities e WHERE COALESCE(e.hidden, 0) = 0 AND e.type NOT IN ({skip})"
            ),
        ),
        (
            't',
            "onto_topics",
            "SELECT id, name, 0 AS weight FROM onto_topics WHERE state != 'rejected'".to_string(),
        ),
        (
            'g',
            "kg_groups",
            "SELECT id, title AS name, COALESCE(size, 0) AS weight FROM kg_groups WHERE COALESCE(title, '') != ''"
                .to_string(),
        ),
        (
            'v',
            "voices",
            "SELECT id, name, (SELECT count(*) FROM speakers p WHERE p.voice_id = voices.id) AS weight FROM voices \
             WHERE COALESCE(auto, 0) = 0"
                .to_string(),
        ),
        (
            'd',
            "datasets",
            "SELECT id, COALESCE(NULLIF(title, ''), slug) AS name, 0 AS weight FROM datasets".to_string(),
        ),
        (
            'c',
            "collections",
            "SELECT id, name, COALESCE(members, 0) AS weight FROM collections".to_string(),
        ),
    ];
    let mut out = Vec::new();
    for (p, table, sql) in all {
        if table_there(st, table)? {
            out.push((p, sql));
        }
    }
    Ok(out)
}

/// A thing with no home: (target, name, weight).
type Unfiled = (String, String, i64);
/// A guess: (home id, home name, by, score, why).
type Guess = (i64, String, &'static str, f64, String);

/// How many things have no home (of one kind letter, or all), and a page of them, the weightiest first:
/// (total, [(target, name, weight)]).
fn unfiled(st: &Store, only: Option<char>, limit: i64, offset: i64) -> Result<(i64, Vec<Unfiled>)> {
    let filed = there(st)?;
    let parts: Vec<String> = candidates(st)?
        .into_iter()
        .filter(|(p, _)| only.is_none_or(|o| o == *p))
        .map(|(p, sql)| {
            let not_filed = if filed {
                format!("WHERE NOT EXISTS (SELECT 1 FROM filings f WHERE f.target = '{p}' || q.id)")
            } else {
                String::new()
            };
            format!("SELECT '{p}' || q.id AS target, q.name, q.weight FROM ({sql}) q {not_filed}")
        })
        .collect();
    if parts.is_empty() {
        return Ok((0, Vec::new()));
    }
    let union = parts.join(" UNION ALL ");
    let total = i(&db::scalar(
        st,
        &format!("SELECT count(*) FROM ({union})"),
        &[],
    )?)
    .unwrap_or(0);
    if limit <= 0 {
        return Ok((total, Vec::new()));
    }
    let page = db::rows(
        st,
        &format!(
            "SELECT target, name, weight FROM ({union}) ORDER BY weight DESC, name COLLATE NOCASE LIMIT ? OFFSET ?"
        ),
        &[int(limit), int(offset)],
    )?
    .into_iter()
    .map(|r| {
        (
            r.first().map(str_or_empty).unwrap_or_default(),
            r.get(1).map(str_or_empty).unwrap_or_default(),
            r.get(2).and_then(i).unwrap_or(0),
        )
    })
    .collect();
    Ok((total, page))
}

/// A home's words for matching: its name and aliases, folded (archived homes never suggest).
fn home_words(st: &Store) -> Result<Vec<(i64, String, Vec<String>)>> {
    if !there(st)? {
        return Ok(Vec::new());
    }
    Ok(db::all(
        st,
        "SELECT id, name, aliases FROM homes WHERE archived = 0",
        &[],
    )?
    .into_iter()
    .filter_map(|h| {
        let id = i(at(&h, "id"))?;
        let name = str_or_empty(at(&h, "name"));
        let mut words = vec![fold(&name)];
        if let Some(Py::List(a)) = db::loads(at(&h, "aliases")) {
            words.extend(a.iter().map(|x| fold(&x.to_str())));
        }
        words.retain(|w| !w.is_empty());
        Some((id, name, words))
    })
    .collect())
}

/// The cheapest guess at a thing's home: a home's name or alias is the thing's name, or a whole-word part of it
/// (`alias`); else a graph thing it's linked to is filed (`graph`). None when nothing is sure enough.
fn suggest_one(
    st: &Store,
    target: &str,
    name: &str,
    words: &[(i64, String, Vec<String>)],
) -> Result<Option<Guess>> {
    let folded = format!(" {} ", fold(name));
    for (id, hname, ws) in words {
        for w in ws {
            if folded.trim() == w {
                return Ok(Some((
                    *id,
                    hname.clone(),
                    "alias",
                    1.0,
                    format!("its name is {hname}"),
                )));
            }
        }
    }
    for (id, hname, ws) in words {
        for w in ws {
            if w.chars().count() >= 4 && folded.contains(&format!(" {w} ")) {
                return Ok(Some((
                    *id,
                    hname.clone(),
                    "alias",
                    0.8,
                    format!("its name has {w:?} in it"),
                )));
            }
        }
    }
    if let Ok(Target::Row('e', id)) = parse(target)
        && there(st)?
        && table_there(st, "kg_relations")?
        && let Some(r) = db::one(
            st,
            "SELECT f.home_id, h.name AS home, nb.name AS via, count(*) AS hits FROM kg_relations r \
             JOIN filings f ON f.target = 'e' || CASE WHEN r.src = ? THEN r.dst ELSE r.src END \
             JOIN homes h ON h.id = f.home_id AND h.archived = 0 \
             JOIN kg_entities nb ON nb.id = CASE WHEN r.src = ? THEN r.dst ELSE r.src END \
             WHERE (r.src = ? OR r.dst = ?) AND COALESCE(r.hidden, 0) = 0 \
             GROUP BY f.home_id ORDER BY hits DESC LIMIT 1",
            &[int(id), int(id), int(id), int(id)],
        )?
        && let Some(h) = i(at(&r, "home_id"))
    {
        return Ok(Some((
            h,
            str_or_empty(at(&r, "home")),
            "graph",
            0.6,
            format!("it's linked to {}", str_or_empty(at(&r, "via"))),
        )));
    }
    Ok(None)
}

/// "Needs a home": things with no home, the weightiest first, each with Fusion's guess where it goes (if any).
/// `kind`: one letter (e t g v d c) or none for all.
pub fn needs(st: &Store, kind: Option<&str>, limit: i64, offset: i64) -> Result<Py> {
    let only = match kind.map(str::trim).filter(|k| !k.is_empty()) {
        None => None,
        Some(k) if k.len() == 1 && "etgvdc".contains(k) => k.chars().next(),
        Some(_) => {
            return Err(db::value_error(
                "kind is one of e (graph things), t (topics), g (groups), v (people), d (datasets), c (collections)",
            ));
        }
    };
    let (total, page) = unfiled(st, only, limit.clamp(1, 500), offset.max(0))?;
    let words = home_words(st)?;
    let mut items = Vec::new();
    for (target, name, weight) in page {
        let mut d = describe(st, &target)?.unwrap_or_default();
        db::set(&mut d, "weight", int(weight));
        let guess = match suggest_one(st, &target, &name, &words)? {
            Some(g) => Some(g),
            None => ai_guess(st, &target)?,
        };
        db::set(
            &mut d,
            "suggested",
            match guess {
                Some((h, hname, by, score, why)) => dict([
                    ("home_id", int(h)),
                    ("home", s(hname)),
                    ("by", s(by)),
                    ("score", Py::Float(score)),
                    ("why", s(why)),
                ]),
                None => Py::None,
            },
        );
        items.push(Py::Dict(d));
    }
    let mut counts = Dict::new();
    for p in ['e', 't', 'g', 'v', 'd', 'c'] {
        if only.is_none_or(|o| o == p) {
            let (n, _) = unfiled(st, Some(p), 0, 0)?;
            if n > 0 {
                db::set(&mut counts, &p.to_string(), int(n));
            }
        }
    }
    Ok(dict([
        ("total", int(total)),
        ("counts", Py::Dict(counts)),
        ("items", Py::List(items)),
    ]))
}

/// Every guess on the first `limit` things with no home filed as guessed (you asked for it: they count as yours).
pub fn file_suggested(st: &Store, limit: i64) -> Result<Py> {
    let (_, page) = unfiled(st, None, limit.clamp(1, 5000), 0)?;
    let words = home_words(st)?;
    if words.is_empty() {
        return Ok(dict([("filed", int(0))]));
    }
    let mut n = 0;
    for (target, name, _) in page {
        let guess = match suggest_one(st, &target, &name, &words)? {
            Some(g) => Some(g),
            None => ai_guess(st, &target)?,
        };
        if let Some((h, _, by, score, _)) = guess {
            db::exec(
                st,
                "INSERT OR IGNORE INTO filings(target, home_id, by, score, confirmed, at) VALUES (?, ?, ?, ?, 1, ?)",
                &[
                    s(&target),
                    int(h),
                    s(by),
                    Py::Float(score),
                    Py::Float(now()),
                ],
            )?;
            n += 1;
        }
    }
    db::commit(st)?;
    Ok(dict([("filed", int(n))]))
}

// ───────────── the AI rung ─────────────

/// Things asked of the model at a time.
pub const AI_BATCH: usize = 40;

const ASK_HOMES: &str = "You help someone organise their own archive the PARA way. Their homes are projects \
(things they finish), areas (parts of life or work they keep up) and resources (subjects they collect). For each \
numbered thing, pick the one home it clearly belongs in, by the home's id, or null when none fits well: don't \
stretch. Answer with JSON only: {\"items\": [{\"n\": 1, \"home\": 12, \"sure\": 0.8, \"why\": \"a few \
words\"}]}.";

/// The model's guess at a thing's home, when it saw one and the home is still open.
fn ai_guess(st: &Store, target: &str) -> Result<Option<Guess>> {
    if !table_there(st, "home_guesses")? {
        return Ok(None);
    }
    let Some(r) = db::one(
        st,
        "SELECT g.home_id, h.name AS home, g.score, g.why FROM home_guesses g \
         JOIN homes h ON h.id = g.home_id AND h.archived = 0 WHERE g.target = ?",
        &[s(target)],
    )?
    else {
        return Ok(None);
    };
    let Some(h) = i(at(&r, "home_id")) else {
        return Ok(None);
    };
    let why = str_or_empty(at(&r, "why"));
    Ok(Some((
        h,
        str_or_empty(at(&r, "home")),
        "ai",
        crate::py::number(at(&r, "score")).unwrap_or(0.5),
        if why.is_empty() {
            "the AI model's guess".to_string()
        } else {
            format!("the AI model: {why}")
        },
    )))
}

/// A thing's words for the model: its kind and, for graph things, up to two places it's said.
fn context_of(st: &Store, target: &str) -> Result<String> {
    let kind = kind_word(target.chars().next().unwrap_or(' '));
    if let Ok(Target::Row('e', id)) = parse(target)
        && table_there(st, "kg_evidence")?
    {
        let q = crate::graph_review::quotes(st, id)?;
        if !q.is_empty() {
            return Ok(format!("{kind}: \"{}\"", q.join("\" | \"")));
        }
    }
    Ok(kind.to_string())
}

/// One batch of things with no home and no cheap guess (and not asked since the homes last changed), asked of the
/// AI model; each answer is kept as a guess (or "none fits"). Nothing is filed. (asked, guessed); asked is 0 when
/// nothing is left to ask.
pub fn ai_batch(st: &Store, ask: crate::graph_review::Ask<'_>, by: &str) -> Result<(usize, usize)> {
    if !there(st)? {
        return Ok((0, 0));
    }
    let homes = db::all(
        st,
        "SELECT id, kind, name, aliases, note, COALESCE(updated, created, 0) AS changed FROM homes \
         WHERE archived = 0 ORDER BY id",
        &[],
    )?;
    if homes.is_empty() {
        return Ok((0, 0));
    }
    SCHEMA.ensure(st)?;
    let newest = homes
        .iter()
        .filter_map(|h| crate::py::number(at(h, "changed")))
        .fold(0.0, f64::max);
    let words = home_words(st)?;
    let mut picked: Vec<(String, String)> = Vec::new();
    let mut offset = 0;
    while picked.len() < AI_BATCH && offset < 5_000 {
        let (_, page) = unfiled(st, None, 200, offset)?;
        if page.is_empty() {
            break;
        }
        offset += page.len() as i64;
        for (t, name, _) in page {
            if picked.len() >= AI_BATCH {
                break;
            }
            let asked = crate::py::number(&db::scalar(
                st,
                "SELECT at FROM home_guesses WHERE target = ?",
                &[s(&t)],
            )?);
            if asked.is_some_and(|a| a >= newest) || suggest_one(st, &t, &name, &words)?.is_some() {
                continue;
            }
            picked.push((t, name));
        }
    }
    if picked.is_empty() {
        return Ok((0, 0));
    }
    let listed: Vec<String> = homes
        .iter()
        .map(|h| {
            let aliases = match db::loads(at(h, "aliases")) {
                Some(Py::List(a)) if !a.is_empty() => format!(
                    "; other words: {}",
                    a.iter().map(Py::to_str).collect::<Vec<_>>().join(", ")
                ),
                _ => String::new(),
            };
            let note = crate::pages::plain(&str_or_empty(at(h, "note")));
            format!(
                "{}. {} ({}{aliases}){}",
                i(at(h, "id")).unwrap_or(0),
                str_or_empty(at(h, "name")),
                str_or_empty(at(h, "kind")),
                if note.is_empty() {
                    String::new()
                } else {
                    format!(": {note}")
                }
            )
        })
        .collect();
    let mut things = Vec::new();
    for (k, (t, name)) in picked.iter().enumerate() {
        things.push(format!("{}. {name} ({})", k + 1, context_of(st, t)?));
    }
    let user = format!(
        "Homes:\n{}\n\nThings:\n{}",
        listed.join("\n"),
        things.join("\n")
    );
    let answer = ask(ASK_HOMES, &user)?;
    let ids: HashSet<i64> = homes.iter().filter_map(|h| i(at(h, "id"))).collect();
    let mut found: HashMap<usize, (i64, f64, String)> = HashMap::new();
    for item in crate::graph_ai::salvage(&answer, &["items"])?
        .shift_remove("items")
        .unwrap_or_default()
    {
        let n = crate::py::get(&item, "n").and_then(i).unwrap_or(0);
        let home = crate::py::get(&item, "home").and_then(i);
        if n < 1 || n as usize > picked.len() {
            continue;
        }
        if let Some(h) = home.filter(|h| ids.contains(h)) {
            let sure = crate::py::get(&item, "sure")
                .and_then(crate::py::number)
                .unwrap_or(0.6)
                .clamp(0.0, 1.0);
            let why: String = crate::py::get(&item, "why")
                .map(Py::to_str)
                .unwrap_or_default()
                .chars()
                .take(200)
                .collect();
            found.insert(n as usize - 1, (h, sure, why));
        }
    }
    for (k, (t, _)) in picked.iter().enumerate() {
        let g = found.get(&k);
        db::exec(
            st,
            "INSERT OR REPLACE INTO home_guesses(target, home_id, by, score, why, at) VALUES (?, ?, ?, ?, ?, ?)",
            &[
                s(t),
                g.map_or(Py::None, |x| int(x.0)),
                s(by),
                g.map_or(Py::None, |x| Py::Float(x.1)),
                g.map_or(Py::None, |x| s(&x.2)),
                Py::Float(now()),
            ],
        )?;
    }
    db::commit(st)?;
    Ok((picked.len(), found.len()))
}

/// Up to `batches` AI batches, progress after each: `{asked, guessed}`.
pub fn ai_round(
    st: &Store,
    ask: crate::graph_review::Ask<'_>,
    by: &str,
    batches: usize,
    progress: Option<&dyn Fn(Py)>,
) -> Result<Py> {
    let (mut asked, mut guessed) = (0, 0);
    for _ in 0..batches {
        let (a, g) = ai_batch(st, &mut *ask, by)?;
        if a == 0 {
            break;
        }
        asked += a;
        guessed += g;
        if let Some(p) = progress {
            p(dict([
                ("type", s("progress")),
                ("asked", int(asked as i64)),
                ("guessed", int(guessed as i64)),
                (
                    "text",
                    s(format!("{asked} things asked about, {guessed} guessed")),
                ),
            ]));
        }
    }
    Ok(dict([
        ("asked", int(asked as i64)),
        ("guessed", int(guessed as i64)),
    ]))
}

// ───────────── a home's page ─────────────

/// The home and every home under it.
fn subtree(st: &Store, id: i64) -> Result<Vec<i64>> {
    let mut out = vec![id];
    let mut k = 0;
    while k < out.len() {
        for r in db::rows(
            st,
            "SELECT id FROM homes WHERE parent_id = ?",
            &[int(out[k])],
        )? {
            if let Some(c) = r.first().and_then(i)
                && !out.contains(&c)
            {
                out.push(c);
            }
        }
        k += 1;
    }
    Ok(out)
}

/// A home's page: the home, where it sits, its homes, what's filed in it (and in its homes), the recordings about
/// it (they mention its topics) and the people heard in them.
pub fn page(st: &Store, id: i64, limit: i64) -> Result<Py> {
    let h = shaped(get_home(st, id)?);
    let mut path = Vec::new();
    let mut up = i(at(&h, "parent_id"));
    let mut seen = HashSet::new();
    while let Some(p) = up {
        if !seen.insert(p) {
            break;
        }
        let Some(r) = db::one(
            st,
            "SELECT id, kind, name, parent_id FROM homes WHERE id = ?",
            &[int(p)],
        )?
        else {
            break;
        };
        up = i(at(&r, "parent_id"));
        path.insert(0, Py::Dict(r));
    }
    let children: Vec<Py> = db::all(
        st,
        "SELECT h.*, (SELECT count(*) FROM filings f WHERE f.home_id = h.id) AS filed, \
         (SELECT count(*) FROM homes c WHERE c.parent_id = h.id) AS children \
         FROM homes h WHERE h.parent_id = ? ORDER BY h.archived, h.name COLLATE NOCASE",
        &[int(id)],
    )?
    .into_iter()
    .map(|c| Py::Dict(shaped(c)))
    .collect();
    let tree = subtree(st, id)?;
    let ids = db::marks(tree.len());
    let mut filed = Vec::new();
    for f in db::all(
        st,
        &format!(
            "SELECT f.target, f.home_id, f.by, f.confirmed, f.at, h.name AS home FROM filings f JOIN homes h ON \
             h.id = f.home_id WHERE f.home_id IN ({ids}) ORDER BY f.at DESC"
        ),
        &db::ints(&tree),
    )? {
        let target = str_or_empty(at(&f, "target"));
        let Some(mut d) = describe(st, &target)? else {
            continue; // (the thing is gone)
        };
        for k in ["home_id", "home", "by", "confirmed", "at"] {
            db::set(&mut d, k, at(&f, k).clone());
        }
        filed.push(Py::Dict(d));
    }
    let limit = limit.clamp(1, 500);
    let mut recordings = Vec::new();
    let mut people = Vec::new();
    if table_there(st, "kg_evidence")? {
        let about = format!(
            "SELECT v.media_id, count(*) AS n FROM kg_evidence v JOIN filings f ON f.target = 'e' || v.entity_id \
             WHERE f.home_id IN ({ids}) GROUP BY v.media_id"
        );
        recordings = db::all(
            st,
            &format!(
                "SELECT m.id, m.name, m.duration, m.created, a.n AS mentions FROM ({about}) a JOIN media m ON m.id = \
                 a.media_id ORDER BY a.n DESC, m.id DESC LIMIT ?"
            ),
            &[db::ints(&tree), vec![int(limit)]].concat(),
        )?
        .into_iter()
        .map(|mut r| {
            let mid = i(at(&r, "id")).unwrap_or(0);
            db::set(&mut r, "target", s(format!("m{mid}")));
            db::set(&mut r, "href", s(format!("/file/{mid}")));
            Py::Dict(r)
        })
        .collect();
        people = db::all(
            st,
            &format!(
                "SELECT o.id, o.name, count(DISTINCT p.media_id) AS recordings FROM ({about}) a JOIN speakers p ON \
                 p.media_id = a.media_id JOIN voices o ON o.id = p.voice_id WHERE COALESCE(o.auto, 0) = 0 GROUP BY \
                 o.id ORDER BY recordings DESC, o.name LIMIT 24"
            ),
            &db::ints(&tree),
        )?
        .into_iter()
        .map(|mut r| {
            let name = str_or_empty(at(&r, "name"));
            db::set(&mut r, "href", s(format!("/people/{}", db::quote(&name))));
            Py::Dict(r)
        })
        .collect();
    }
    Ok(dict([
        ("home", Py::Dict(h)),
        ("path", Py::List(path)),
        ("children", Py::List(children)),
        ("filed", Py::List(filed)),
        ("recordings", Py::List(recordings)),
        ("people", Py::List(people)),
    ]))
}

// ───────────── homes from what's there ─────────────

/// What [`seed`] would make homes of: ontology topics marked project, area or resource, and the graph's projects.
fn seed_rows(st: &Store) -> Result<Vec<(String, String, bool, String)>> {
    let mut out = Vec::new();
    if table_there(st, "onto_topics")? {
        for r in db::all(
            st,
            "SELECT id, name, area FROM onto_topics WHERE state != 'rejected' AND area IN ('project', 'area', \
             'resource', 'archive')",
            &[],
        )? {
            let area = str_or_empty(at(&r, "area"));
            let (kind, archived) = if area == "archive" {
                ("resource".to_string(), true)
            } else {
                (area, false)
            };
            out.push((
                kind,
                str_or_empty(at(&r, "name")),
                archived,
                format!("t{}", i(at(&r, "id")).unwrap_or(0)),
            ));
        }
    }
    if table_there(st, "kg_entities")? {
        for r in db::all(
            st,
            "SELECT id, name FROM kg_entities WHERE type = 'Project' AND COALESCE(hidden, 0) = 0",
            &[],
        )? {
            out.push((
                "project".into(),
                str_or_empty(at(&r, "name")),
                false,
                format!("e{}", i(at(&r, "id")).unwrap_or(0)),
            ));
        }
    }
    out.retain(|(_, name, _, _)| !name.trim().is_empty());
    Ok(out)
}

/// How many homes [`seed`] would make (none already there).
fn seedable(st: &Store) -> Result<Py> {
    let rows = seed_rows(st)?;
    let filed = there(st)?;
    let mut topics = 0;
    let mut projects = 0;
    for (kind, name, _, target) in &rows {
        if filed
            && db::one(
                st,
                "SELECT 1 FROM homes WHERE kind = ? AND name = ? COLLATE NOCASE",
                &[s(kind), s(name)],
            )?
            .is_some()
        {
            continue;
        }
        if target.starts_with('t') {
            topics += 1;
        } else {
            projects += 1;
        }
    }
    Ok(dict([("topics", int(topics)), ("projects", int(projects))]))
}

/// Homes made from what's there: each ontology topic marked project, area or resource (archive: an archived
/// resource) and each project the graph found becomes a home of that name, with the topic filed into it. Safe to
/// run twice: a home already there is kept, a thing already filed stays where it is.
pub fn seed(st: &Store) -> Result<Py> {
    let rows = seed_rows(st)?;
    if rows.is_empty() {
        return Ok(dict([("made", int(0)), ("filed", int(0))]));
    }
    SCHEMA.ensure(st)?;
    let t = now();
    let (mut made, mut filed) = (0, 0);
    for (kind, name, archived, target) in rows {
        let project = kind == "project";
        let n = db::exec(
            st,
            "INSERT OR IGNORE INTO homes(kind, name, status, archived, review_every_days, by, created, updated) \
             VALUES (?, ?, ?, ?, ?, 'upgrade', ?, ?)",
            &[
                s(&kind),
                s(&name),
                if project { s("active") } else { Py::None },
                int(i64::from(archived)),
                if project { int(REVIEW_DAYS) } else { Py::None },
                Py::Float(t),
                Py::Float(t),
            ],
        )?;
        made += n.rowcount.max(0);
        let Some(h) = i(&db::scalar(
            st,
            "SELECT id FROM homes WHERE kind = ? AND name = ? COLLATE NOCASE",
            &[s(&kind), s(&name)],
        )?) else {
            continue;
        };
        let f = db::exec(
            st,
            "INSERT OR IGNORE INTO filings(target, home_id, by, score, confirmed, at) VALUES (?, ?, 'upgrade', NULL, \
             1, ?)",
            &[s(&target), int(h), Py::Float(t)],
        )?;
        filed += f.rowcount.max(0);
    }
    db::commit(st)?;
    Ok(dict([("made", int(made)), ("filed", int(filed))]))
}

/// The list of things a handler takes: `targets` (a list) or `target` (one).
pub fn targets_of(d: &Dict) -> Vec<String> {
    match d.get_str("targets") {
        Some(Py::List(items)) => items
            .iter()
            .map(|x| x.to_str().trim().to_string())
            .filter(|x| !x.is_empty())
            .collect(),
        _ => text_field(d, "target")
            .filter(|x| !x.is_empty())
            .into_iter()
            .collect(),
    }
}

/// The page of homes for a model (MCP): names, kinds and how much is in each, nested.
pub fn brief(st: &Store) -> Result<Py> {
    let o = overview(st)?;
    let homes = crate::py::get(&o, "homes")
        .cloned()
        .unwrap_or(list(Vec::new()));
    Ok(dict([
        ("homes", homes),
        (
            "needs_a_home",
            crate::py::get(&o, "needs").cloned().unwrap_or(int(0)),
        ),
    ]))
}

#[cfg(test)]
mod tests;
