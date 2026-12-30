//! A collection as one place for anything (ADR-175): recordings, videos, pictures, documents, web pages and email side
//! by side with people, topics, datasets, workflows and other collections, sorted, filtered, grouped and in your own
//! order, with columns you make.
//!
//! - `GET /api/collections/{id}/things`: what's in it, a page at a time, each thing as a search result's card
//!   (`crate::finder`) with its `type`, `how` it got in and its columns' `values`. `type=`, `q=`, `filter=` (JSON) and
//!   `sort=`, `dir=`, `group=` arrange it: `order` (your own), `title`, `type`, `dated`, `added`, `duration`, `size`,
//!   `folder` or `field:<column>`.
//! - `POST` there: `{action: add|remove|exclude|include, refs}`, or `{action: rules, files}` for its rules to pick
//!   files too.
//! - `PUT …/order` moves things, `PUT …/values` fills columns in, `…/columns` and `…/views` make them.
//! - `GET /api/collections/kinds`: how many of each kind every collection has.
//! - `GET /api/collections/of/{ref}`: the collections one thing is in, with its values in each one's columns.
//!
//! What it keeps is in `fusion_reads::shelf`. Columns come from three places and look the same: this collection's own
//! (`field_defs`), the fields it already gave its recordings (`fields.collection_id`), and what a notes import wrote
//! on a file (`resource_facts`, `fields` of `notes.import`), until somebody types a value over it.

use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use fusion_catalogue::Store;
use fusion_config::Result;
use fusion_reads::api::{Api, Reply, Request};
use fusion_reads::py::{dict, number, s, str_or_empty};
use fusion_reads::{collect, db, fieldsets, homes, metadata as md, rules, shelf};
use fusion_resources::model::{Ref, py_of_json};
use pycompat::{Dict, Py, to_json};
use serde_json::{Map, Value, json};

use crate::finder::{self, Doc, files, type_of};

pub const ROUTES: [&str; 14] = [
    "GET /api/collections/of/{ref}",
    "GET /api/collections/kinds",
    "GET /api/collections/{id}/things",
    "POST /api/collections/{id}/things",
    "PUT /api/collections/{id}/order",
    "PUT /api/collections/{id}/values",
    "GET /api/collections/{id}/columns",
    "POST /api/collections/{id}/columns",
    "PATCH /api/collections/{id}/columns/{column}",
    "DELETE /api/collections/{id}/columns/{column}",
    "GET /api/collections/{id}/views",
    "POST /api/collections/{id}/views",
    "PATCH /api/collections/{id}/views/{view}",
    "DELETE /api/collections/{id}/views/{view}",
];

/// The kinds of thing a collection holds, in the order pages show them.
pub const TYPES: [&str; 13] = [
    "recording",
    "video",
    "clip",
    "picture",
    "document",
    "page",
    "email",
    "collection",
    "person",
    "topic",
    "group",
    "dataset",
    "workflow",
];

/// The space between two places when an order is written out, so a thing can go between them for a long time.
const STEP: f64 = 1024.0;

pub fn route(api: &Arc<Api>, route: &str, req: &Request) -> Option<Result<Reply>> {
    ROUTES
        .contains(&route)
        .then(|| answer(api, route, req).map(|v| Reply::ok(py_of_json(&v))))
}

fn answer(api: &Arc<Api>, route: &str, req: &Request) -> Result<Value> {
    let st = api.store()?;
    if route == "GET /api/collections/kinds" {
        return kinds(&st);
    }
    if route == "GET /api/collections/of/{ref}" {
        return holding(&st, req.param("ref"));
    }
    let cid = collect::resolve(&st, &s(req.param("id")))?;
    let changed = |v: Value| {
        api.publish(&dict([("type", s("collections"))]));
        v
    };
    Ok(match route {
        "GET /api/collections/{id}/things" => page(&st, cid, &Ask::of(req)?)?,
        "POST /api/collections/{id}/things" => changed(act(&st, cid, &req.json()?)?),
        "PUT /api/collections/{id}/order" => changed(order(&st, cid, &req.json()?)?),
        "PUT /api/collections/{id}/values" => changed(values(&st, cid, &req.json()?)?),
        "GET /api/collections/{id}/columns" => {
            let all = Shelf::read(&st, cid)?;
            json!({"columns": all.columns.iter().map(Column::json).collect::<Vec<_>>()})
        }
        "POST /api/collections/{id}/columns" => changed(add_column(&st, cid, &req.json()?)?),
        "PATCH /api/collections/{id}/columns/{column}" => {
            changed(edit_column(&st, cid, req.param("column"), &req.json()?)?)
        }
        "DELETE /api/collections/{id}/columns/{column}" => {
            changed(delete_column(&st, cid, req.param("column"))?)
        }
        "GET /api/collections/{id}/views" => json!({"views": views(&st, cid)?}),
        "POST /api/collections/{id}/views" => {
            changed(to_json(&Py::Dict(shelf::add_view(&st, cid, &req.json()?)?)))
        }
        "PATCH /api/collections/{id}/views/{view}" => changed(to_json(&Py::Dict(
            shelf::edit_view(&st, cid, req.int_param("view")?, &req.json()?)?,
        ))),
        _ => {
            shelf::delete_view(&st, cid, req.int_param("view")?)?;
            changed(json!({"deleted": req.int_param("view")?}))
        }
    })
}

fn views(st: &Store, cid: i64) -> Result<Vec<Value>> {
    Ok(shelf::views(st, cid)?
        .into_iter()
        .map(|v| to_json(&Py::Dict(v)))
        .collect())
}

// ───────────── what's in it ─────────────

/// Where a column comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum From {
    /// Made on this collection.
    Own,
    /// A field the collection gives its recordings (Settings › Fields).
    Recordings,
    /// Read from what a notes import wrote; typing in it makes it an own column.
    Imported,
}

#[derive(Debug, Clone)]
struct Column {
    /// Its short name: what `field:<name>` and `values` call it.
    name: String,
    label: String,
    ftype: String,
    options: Value,
    help: String,
    /// Its row, when it has one (none: imported).
    id: Option<i64>,
    from: From,
}

impl Column {
    fn json(&self) -> Value {
        json!({
            "name": self.name, "label": self.label, "type": self.ftype, "options": self.options, "help": self.help,
            "from": match self.from { From::Own => "own", From::Recordings => "recordings", From::Imported => "imported" },
        })
    }

    fn choices(&self) -> Vec<&str> {
        self.options["choices"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect()
    }
}

#[derive(Debug, Clone, Default)]
struct Thing {
    target: String,
    kind: &'static str,
    title: String,
    name: String,
    /// What there is to open and show of one that isn't a file.
    card: Option<Value>,
    dated: Option<f64>,
    added: Option<f64>,
    duration: Option<f64>,
    size: Option<f64>,
    how: String,
    folder: String,
    /// Your own order, else the place a notes import gave it.
    position: Option<f64>,
    noted: Option<f64>,
    values: BTreeMap<String, Value>,
}

struct Shelf {
    things: Vec<Thing>,
    columns: Vec<Column>,
}

fn opt_text(r: &Dict, k: &str) -> String {
    str_or_empty(db::at(r, k))
}

fn json_text(v: &Py) -> Value {
    match v {
        Py::Str(t) => serde_json::from_str(t).unwrap_or(Value::Null),
        _ => Value::Null,
    }
}

impl Shelf {
    fn read(st: &Arc<Store>, cid: i64) -> Result<Shelf> {
        collect::up_to_date(st, 5.0);
        pick_files(st, cid)?;
        let mut things = Vec::new();
        for r in db::all(
            st,
            "SELECT m.id, COALESCE(NULLIF(m.title, ''), m.name) AS title, m.name, m.dated, m.duration, m.size, \
             m.has_video, cm.at, i.how FROM collection_members cm JOIN media m ON m.id = cm.media_id \
             LEFT JOIN collection_items i ON i.collection_id = cm.collection_id AND i.media_id = m.id \
             WHERE cm.collection_id = ? ORDER BY cm.at, m.dated, m.id",
            &[Py::Int(cid.into())],
        )? {
            let Some(id) = db::i(db::at(&r, "id")) else {
                continue;
            };
            things.push(Thing {
                target: format!("m{id}"),
                kind: if db::at(&r, "has_video").truthy() {
                    "video"
                } else {
                    "recording"
                },
                how: if opt_text(&r, "how") == "added" {
                    "added"
                } else {
                    "rule"
                }
                .into(),
                ..Thing::of(&r)
            });
        }
        if files::tables(st)?.contains("collection_resources") {
            for r in db::all(
                st,
                "SELECT r.id, COALESCE(NULLIF(r.title, ''), r.name) AS title, r.name, r.kind, r.dated, r.duration, \
                 r.size, c.at, c.how FROM collection_resources c JOIN resources r ON r.id = c.resource_id \
                 WHERE c.collection_id = ? AND c.how != 'excluded' AND r.media_id IS NULL AND r.state = 'ok' \
                 ORDER BY c.at, r.id",
                &[Py::Int(cid.into())],
            )? {
                let Some(id) = db::i(db::at(&r, "id")) else {
                    continue;
                };
                things.push(Thing {
                    target: format!("x{id}"),
                    kind: type_of(&opt_text(&r, "kind")),
                    how: opt_text(&r, "how"),
                    ..Thing::of(&r)
                });
            }
        }
        for (target, at) in shelf::things(st, cid)? {
            // (one that's gone since isn't shown)
            let Some(d) = homes::describe(st, &target)? else {
                continue;
            };
            let kind = opt_text(&d, "kind");
            let title = opt_text(&d, "name");
            // (a clip plays where it is: its recording, from when to when)
            let clip = match target.strip_prefix('k').and_then(|n| n.parse().ok()) {
                Some(id) => fusion_reads::moments::get(st, id)?
                    .map_or(Value::Null, |k| to_json(&Py::Dict(k))),
                None => Value::Null,
            };
            let length = clip["t1"]
                .as_f64()
                .zip(clip["t0"].as_f64())
                .map(|(b, a)| b - a);
            things.push(Thing {
                kind: TYPES
                    .iter()
                    .find(|t| **t == kind)
                    .copied()
                    .unwrap_or("topic"),
                card: Some(json!({
                    "ref": target, "title": title, "name": title, "href": opt_text(&d, "href"),
                    "description": match kind.as_str() {
                        "topic" => opt_text(&d, "detail"),
                        "clip" => clip["note"].as_str().unwrap_or_default().to_string(),
                        _ => String::new(),
                    },
                    "people": [], "snippets": [], "labels": [], "image": Value::Null,
                    "duration": length, "clip": clip,
                })),
                duration: length,
                name: title.clone(),
                title,
                target,
                added: at,
                how: "added".into(),
                ..Thing::default()
            });
        }
        let mut places = shelf::positions(st, cid)?;
        for t in &mut things {
            t.position = places.remove(&t.target);
        }
        let mut out = Shelf {
            things,
            columns: Vec::new(),
        };
        out.columns(st, cid)?;
        Ok(out)
    }

    /// The columns and their values.
    fn columns(&mut self, st: &Arc<Store>, cid: i64) -> Result<()> {
        let at: HashMap<String, usize> = self
            .things
            .iter()
            .enumerate()
            .map(|(i, t)| (t.target.clone(), i))
            .collect();
        // what a notes import wrote
        let mut seen: Vec<(String, String)> = Vec::new();
        let mut types: HashMap<String, String> = HashMap::new();
        for r in db::all(
            st,
            "SELECT f.resource_id AS rid, json_extract(f.data, '$.fields') AS fields, json_extract(f.data, '$.note') \
             AS note FROM resource_facts f JOIN collection_resources c ON c.resource_id = f.resource_id \
             WHERE c.collection_id = ? AND f.producer LIKE 'notes.import@%' AND json_valid(f.data)",
            &[Py::Int(cid.into())],
        )
        .or_else(|e| {
            // (a catalogue from before other files were kept has no such tables)
            if e.message.contains("no such table") {
                Ok(Vec::new())
            } else {
                Err(e)
            }
        })? {
            let Some(t) = db::i(db::at(&r, "rid"))
                .and_then(|id| at.get(&format!("x{id}")))
                .and_then(|i| self.things.get_mut(*i))
            else {
                continue;
            };
            let note = json_text(db::at(&r, "note"));
            t.noted = note["position"].as_f64();
            t.folder = note["folder"].as_str().unwrap_or_default().to_string();
            for (k, v) in note["types"].as_object().into_iter().flatten() {
                if let Some(v) = v.as_str().filter(|v| md::TYPES.contains(v)) {
                    types.insert(md::slug(k), v.to_string());
                }
            }
            let Value::Object(fields) = json_text(db::at(&r, "fields")) else {
                continue;
            };
            for (label, v) in fields {
                let name = md::slug(&label);
                if !seen.iter().any(|(n, _)| *n == name) {
                    seen.push((name.clone(), label));
                }
                if !is_empty(&v) {
                    t.values.insert(name, v);
                }
            }
        }
        for (name, label) in seen {
            let values = || {
                self.things
                    .iter()
                    .filter_map(|t| t.values.get(&name))
                    .collect::<Vec<_>>()
            };
            let ftype = types
                .get(&name)
                .cloned()
                .unwrap_or_else(|| guess(&values()).to_string());
            let choices: Vec<Value> = if ftype == "choice" || ftype == "multichoice" {
                let mut c: Vec<String> = values()
                    .iter()
                    .flat_map(|v| texts(v))
                    .collect::<HashSet<_>>()
                    .into_iter()
                    .collect();
                c.sort_by_key(|x| x.to_lowercase());
                c.into_iter().map(Value::String).collect()
            } else {
                Vec::new()
            };
            self.columns.push(Column {
                name,
                label,
                ftype,
                options: if choices.is_empty() {
                    json!({})
                } else {
                    json!({"choices": choices})
                },
                help: String::new(),
                id: None,
                from: From::Imported,
            });
        }
        // the fields it gives its recordings
        for f in md::fields(st, Some(cid))? {
            let Some(id) = db::i(db::at(&f, "id")) else {
                continue;
            };
            let c = Column::of(&f, id, From::Recordings);
            let default = c.options["default"].clone();
            for t in self.things.iter_mut().filter(|t| t.target.starts_with('m')) {
                if !default.is_null() {
                    t.values.insert(c.name.clone(), default.clone());
                }
            }
            for r in db::rows(
                st,
                "SELECT media_id, value FROM field_values WHERE field_id = ?",
                &[Py::Int(id.into())],
            )? {
                if let Some(t) = db::i(&r[0])
                    .and_then(|m| at.get(&format!("m{m}")))
                    .and_then(|i| self.things.get_mut(*i))
                {
                    t.values.insert(c.name.clone(), json_text(&r[1]));
                }
            }
            self.columns.retain(|x| x.name != c.name);
            self.columns.push(c);
        }
        // its own: what's typed wins over what was imported
        for f in fieldsets::defs(st, fieldsets::ITEM, Some(&format!("c{cid}")))? {
            let Some(id) = db::i(db::at(&f, "id")) else {
                continue;
            };
            let c = Column::of(&f, id, From::Own);
            for r in db::rows(
                st,
                "SELECT target, value FROM field_data WHERE def_id = ?",
                &[Py::Int(id.into())],
            )? {
                if let Some(t) = at.get(&r[0].to_str()).and_then(|i| self.things.get_mut(*i)) {
                    match json_text(&r[1]) {
                        // (an imported value somebody cleared)
                        Value::Null => t.values.remove(&c.name),
                        v => t.values.insert(c.name.clone(), v),
                    };
                }
            }
            match self.columns.iter_mut().find(|x| x.name == c.name) {
                Some(x) => *x = c,
                None => self.columns.push(c),
            }
        }
        Ok(())
    }

    fn column(&self, name: &str) -> Option<&Column> {
        self.columns
            .iter()
            .find(|c| c.name.eq_ignore_ascii_case(name) || c.label.eq_ignore_ascii_case(name))
            .or_else(|| {
                let name = md::slug(name);
                self.columns.iter().find(|c| c.name == name)
            })
    }

    /// Your own order: what you placed, then what a notes import placed, then the rest as it came in.
    fn by_hand(&mut self) {
        self.things.sort_by(|a, b| {
            last(a.position, b.position)
                .then_with(|| last(a.noted, b.noted))
                .then_with(|| last(a.added, b.added))
        });
    }

    /// `by` as this shelf can sort and group: a built-in, or `field:<column>`.
    fn key<'a>(&'a self, by: &str) -> Result<By<'a>> {
        if let Some(name) = by.strip_prefix("field:") {
            return self
                .column(name)
                .map(By::Column)
                .ok_or_else(|| no_column(name));
        }
        Ok(match by {
            "title" => By::Title,
            "type" => By::Type,
            "dated" => By::Dated,
            "added" => By::Added,
            "duration" => By::Duration,
            "size" => By::Size,
            "folder" => By::Folder,
            _ => {
                return Err(db::value_error(format!(
                    "This can't be sorted or grouped by {by}: pick order, title, type, dated, added, duration, size, \
                     folder or field:<column>."
                )));
            }
        })
    }
}

fn no_column(name: &str) -> fusion_config::PyError {
    db::lookup_error(format!("This collection has no column called {name}."))
}

impl Column {
    fn of(f: &Dict, id: i64, from: From) -> Column {
        Column {
            name: opt_text(f, "name"),
            label: opt_text(f, "label"),
            ftype: opt_text(f, "type"),
            options: match to_json(db::at(f, "options")) {
                Value::Object(o) => Value::Object(o),
                _ => json!({}),
            },
            help: opt_text(f, "help"),
            id: Some(id),
            from,
        }
    }
}

impl Thing {
    fn of(r: &Dict) -> Thing {
        Thing {
            title: opt_text(r, "title"),
            name: opt_text(r, "name"),
            dated: number(db::at(r, "dated")),
            added: number(db::at(r, "at")),
            duration: number(db::at(r, "duration")),
            size: number(db::at(r, "size")),
            ..Thing::default()
        }
    }
}

fn is_empty(v: &Value) -> bool {
    match v {
        Value::Null => true,
        Value::String(t) => t.trim().is_empty(),
        Value::Array(a) => a.is_empty(),
        _ => false,
    }
}

/// A value's texts: a list's each, or its one.
fn texts(v: &Value) -> Vec<String> {
    match v {
        Value::Null => Vec::new(),
        Value::String(t) => vec![t.clone()],
        Value::Array(a) => a.iter().flat_map(texts).collect(),
        other => vec![other.to_string()],
    }
}

/// What kind of column holds these values.
fn guess(values: &[&Value]) -> &'static str {
    let all = |f: &dyn Fn(&Value) -> bool| !values.is_empty() && values.iter().all(|v| f(v));
    let text = |f: &dyn Fn(&str) -> bool| all(&|v| v.as_str().is_some_and(f));
    if all(&Value::is_boolean) {
        "boolean"
    } else if all(&Value::is_number) {
        "number"
    } else if values.iter().any(|v| v.is_array()) {
        "tags"
    } else if text(&|t| t.starts_with("https://") || t.starts_with("http://")) {
        "url"
    } else if text(&|t| {
        t.len() == 10
            && t.char_indices().all(|(i, c)| {
                if i == 4 || i == 7 {
                    c == '-'
                } else {
                    c.is_ascii_digit()
                }
            })
    }) {
        "date"
    } else {
        "text"
    }
}

// ───────────── sorting ─────────────

enum By<'a> {
    Title,
    Type,
    Dated,
    Added,
    Duration,
    Size,
    Folder,
    Column(&'a Column),
}

#[derive(Debug, PartialEq)]
enum Key {
    Number(f64),
    Text(String),
}

/// Two that may be missing: the missing one last, whichever way the rest goes.
fn last<T: PartialOrd>(a: Option<T>, b: Option<T>) -> Ordering {
    match (a, b) {
        (Some(a), Some(b)) => a.partial_cmp(&b).unwrap_or(Ordering::Equal),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}

/// Texts as a person sorts them: no case, and `Part 2` before `Part 10`.
fn natural(a: &str, b: &str) -> Ordering {
    let (mut a, mut b) = (a.chars().peekable(), b.chars().peekable());
    let digits = |it: &mut std::iter::Peekable<std::str::Chars<'_>>| {
        let mut t = String::new();
        while let Some(c) = it.next_if(char::is_ascii_digit) {
            if !(t.is_empty() && c == '0') {
                t.push(c);
            }
        }
        t
    };
    loop {
        match (a.peek().copied(), b.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, _) => return Ordering::Less,
            (_, None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let (x, y) = (digits(&mut a), digits(&mut b));
                let o = x.len().cmp(&y.len()).then_with(|| x.cmp(&y));
                if o != Ordering::Equal {
                    return o;
                }
            }
            (Some(x), Some(y)) => {
                let o = x.to_lowercase().cmp(y.to_lowercase());
                if o != Ordering::Equal {
                    return o;
                }
                a.next();
                b.next();
            }
        }
    }
}

impl By<'_> {
    fn of(&self, t: &Thing) -> Option<Key> {
        let n = |v: Option<f64>| v.map(Key::Number);
        match self {
            By::Title => Some(Key::Text(t.title.clone())),
            By::Type => TYPES
                .iter()
                .position(|k| *k == t.kind)
                .map(|i| Key::Number(i as f64)),
            By::Dated => n(t.dated),
            By::Added => n(t.added),
            By::Duration => n(t.duration),
            By::Size => n(t.size),
            By::Folder => (!t.folder.is_empty()).then(|| Key::Text(t.folder.clone())),
            By::Column(c) => {
                let v = t.values.get(&c.name)?;
                match v {
                    Value::Bool(b) => Some(Key::Number(f64::from(u8::from(*b)))),
                    Value::Number(x) => n(x.as_f64()),
                    v => {
                        let first = texts(v).into_iter().next()?;
                        // a choice sorts as its list is written
                        match c.choices().iter().position(|x| *x == first) {
                            Some(i) => Some(Key::Number(i as f64)),
                            None => Some(Key::Text(first)),
                        }
                    }
                }
            }
        }
    }

    /// The group a thing is in, as a value and what to call it.
    fn group(&self, t: &Thing) -> Option<String> {
        match self {
            By::Title => t
                .title
                .chars()
                .find(|c| c.is_alphanumeric())
                .map(|c| c.to_uppercase().to_string()),
            By::Type => Some(t.kind.to_string()),
            By::Dated => t.dated.and_then(month),
            By::Added => t.added.and_then(month),
            By::Duration | By::Size => None,
            By::Folder => (!t.folder.is_empty()).then(|| t.folder.clone()),
            By::Column(c) => {
                let v = texts(t.values.get(&c.name)?).into_iter().next()?;
                Some(if c.ftype == "date" {
                    v.chars().take(7).collect()
                } else {
                    v
                })
            }
        }
    }
}

fn compare(a: Option<&Key>, b: Option<&Key>, down: bool) -> Ordering {
    let (Some(x), Some(y)) = (a, b) else {
        return b.is_some().cmp(&a.is_some());
    };
    let o = match (x, y) {
        (Key::Number(x), Key::Number(y)) => x.partial_cmp(y).unwrap_or(Ordering::Equal),
        (Key::Text(x), Key::Text(y)) => natural(x, y),
        (Key::Number(_), Key::Text(_)) => Ordering::Less,
        (Key::Text(_), Key::Number(_)) => Ordering::Greater,
    };
    if down { o.reverse() } else { o }
}

/// A time's day, `2026-05-01`.
fn day(at: f64) -> Option<String> {
    Some(pycompat::datetime::local_strftime("%Y-%m-%d", at)).filter(|d| !d.is_empty())
}

fn month(at: f64) -> Option<String> {
    day(at).map(|d| d.chars().take(7).collect())
}

// ───────────── asking for a page of it ─────────────

#[derive(Debug, Default)]
struct Ask {
    q: String,
    types: Vec<String>,
    filters: Vec<Filter>,
    sort: String,
    down: bool,
    group: String,
    page: usize,
    per: usize,
}

#[derive(Debug)]
struct Filter {
    by: String,
    op: String,
    value: String,
}

const OPS: [&str; 8] = [
    "is", "isnt", "has", "lacks", "set", "unset", "over", "under",
];

impl Ask {
    fn of(req: &Request) -> Result<Ask> {
        let q = |k: &str| req.q(k).unwrap_or_default().trim().to_string();
        let types: Vec<String> = q("type")
            .split(',')
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(str::to_string)
            .collect();
        if let Some(t) = types.iter().find(|t| !TYPES.contains(&t.as_str())) {
            return Err(db::value_error(format!(
                "There's no kind called {t}: pick from {}.",
                TYPES.join(", ")
            )));
        }
        let mut filters = Vec::new();
        let given = q("filter");
        if !given.is_empty() {
            let Ok(Value::Array(list)) = serde_json::from_str::<Value>(&given) else {
                return Err(db::value_error("filter: [{\"by\", \"op\", \"value\"}]"));
            };
            for f in list {
                let f = Filter {
                    by: f["by"].as_str().unwrap_or_default().to_string(),
                    op: f["op"].as_str().unwrap_or("is").to_string(),
                    value: texts(&f["value"]).join(", "),
                };
                if !OPS.contains(&f.op.as_str()) {
                    return Err(db::value_error(format!(
                        "A filter can't be {}: pick {}.",
                        f.op,
                        OPS.join(", ")
                    )));
                }
                filters.push(f);
            }
        }
        Ok(Ask {
            q: q("q").to_lowercase(),
            types,
            filters,
            sort: match q("sort") {
                t if t.is_empty() => "order".into(),
                t => t,
            },
            down: q("dir") == "desc",
            group: q("group"),
            page: req.int_query("page", 1)?.clamp(1, 100_000) as usize,
            per: req.int_query("per", 50)?.clamp(1, 500) as usize,
        })
    }
}

impl Filter {
    fn keeps(&self, all: &Shelf, t: &Thing) -> Result<bool> {
        let by = all.key(&self.by)?;
        let have: Vec<String> = match &by {
            By::Dated => t.dated.and_then(day).into_iter().collect(),
            By::Added => t.added.and_then(day).into_iter().collect(),
            By::Duration => t
                .duration
                .map(|d| (d / 60.0).to_string())
                .into_iter()
                .collect(),
            By::Size => t.size.map(|d| (d / 1e6).to_string()).into_iter().collect(),
            By::Title => vec![t.title.clone()],
            By::Type | By::Folder => by.group(t).into_iter().collect(),
            By::Column(c) => t.values.get(&c.name).map(texts).unwrap_or_default(),
        };
        let want = self.value.to_lowercase();
        let same = || have.iter().any(|h| h.to_lowercase() == want);
        let within = || have.iter().any(|h| h.to_lowercase().contains(&want));
        let than = |o: Ordering| {
            have.iter().any(|h| {
                let got = match (h.parse::<f64>(), want.parse::<f64>()) {
                    (Ok(a), Ok(b)) => a.partial_cmp(&b).unwrap_or(Ordering::Less),
                    _ => natural(h, &want),
                };
                got == o || got == Ordering::Equal
            })
        };
        Ok(match self.op.as_str() {
            "is" => same(),
            "isnt" => !same(),
            "has" => within(),
            "lacks" => !within(),
            "set" => !have.is_empty(),
            "unset" => have.is_empty(),
            "over" => than(Ordering::Greater),
            _ => than(Ordering::Less),
        })
    }
}

fn page(st: &Arc<Store>, cid: i64, a: &Ask) -> Result<Value> {
    let mut all = Shelf::read(st, cid)?;
    let count = all.things.len();
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for t in &all.things {
        *counts.entry(t.kind).or_default() += 1;
    }
    all.by_hand();
    let folders = all.things.iter().any(|t| !t.folder.is_empty());
    let arranged = all
        .things
        .iter()
        .any(|t| t.position.is_some() || t.noted.is_some());

    // what's asked for
    let words: Vec<&str> = a.q.split_whitespace().collect();
    let mut keep = Vec::with_capacity(count);
    for t in &all.things {
        let mut ok = a.types.is_empty() || a.types.iter().any(|k| k == t.kind);
        if ok && !words.is_empty() {
            let mut text = format!("{} {}", t.title, t.name);
            for v in t.values.values().flat_map(texts) {
                text.push(' ');
                text.push_str(&v);
            }
            let text = text.to_lowercase();
            ok = words.iter().all(|w| text.contains(w));
        }
        for f in &a.filters {
            ok = ok && f.keeps(&all, t)?;
        }
        keep.push(ok);
    }
    let mut shown: Vec<usize> = (0..count).filter(|i| keep[*i]).collect();
    if a.sort == "order" {
        if a.down {
            shown.reverse();
        }
    } else {
        let by = all.key(&a.sort)?;
        let keys: Vec<Option<Key>> = all.things.iter().map(|t| by.of(t)).collect();
        shown.sort_by(|x, y| {
            compare(keys[*x].as_ref(), keys[*y].as_ref(), a.down)
                .then_with(|| natural(&all.things[*x].title, &all.things[*y].title))
        });
    }
    let mut groups: Vec<(Option<String>, usize)> = Vec::new();
    let mut of: HashMap<usize, usize> = HashMap::new();
    if !a.group.is_empty() {
        let by = all.key(&a.group)?;
        let newest_first = matches!(by, By::Dated | By::Added);
        // a choice has a group for each of its values, used or not; a kind, in the order of kinds
        let known: Vec<String> = match &by {
            By::Column(c) => c.choices().iter().map(|c| (*c).to_string()).collect(),
            By::Type => TYPES.iter().map(|t| (*t).to_string()).collect(),
            _ => Vec::new(),
        };
        groups = known.iter().map(|k| (Some(k.clone()), 0)).collect();
        let mut rest: Vec<Option<String>> = shown
            .iter()
            .map(|i| by.group(&all.things[*i]))
            .collect::<HashSet<_>>()
            .into_iter()
            .filter(|g| g.as_ref().is_none_or(|g| !known.contains(g)))
            .collect();
        rest.sort_by(|x, y| match (x, y) {
            (Some(x), Some(y)) if newest_first => natural(y, x),
            (Some(x), Some(y)) => natural(x, y),
            (x, y) => y.is_some().cmp(&x.is_some()),
        });
        groups.extend(rest.into_iter().map(|g| (g, 0)));
        let at: HashMap<Option<String>, usize> = groups
            .iter()
            .enumerate()
            .map(|(i, (g, _))| (g.clone(), i))
            .collect();
        for i in &shown {
            let g = at[&by.group(&all.things[*i])];
            groups[g].1 += 1;
            of.insert(*i, g);
        }
        shown.sort_by_key(|i| of.get(i).copied());
        if matches!(by, By::Type) {
            groups.retain(|(_, n)| *n > 0);
        }
    }
    let total = shown.len();
    let start = (a.page - 1).saturating_mul(a.per);
    let here: Vec<usize> = shown.into_iter().skip(start).take(a.per).collect();
    let docs: Vec<Doc> = here
        .iter()
        .filter(|i| all.things[**i].card.is_none())
        .filter_map(|i| Doc::parse(&all.things[*i].target))
        .collect();
    let mut cards: HashMap<String, Value> = finder::cards(st, &docs)?
        .into_iter()
        .filter_map(|c| Some((c["ref"].as_str()?.to_string(), c)))
        .collect();
    let grouped = if a.group.is_empty() {
        None
    } else {
        Some(all.key(&a.group)?)
    };
    let mut items = Vec::with_capacity(here.len());
    let mut links: HashSet<String> = HashSet::new();
    for i in here {
        let t = &all.things[i];
        let Some(mut card) = t.card.clone().or_else(|| cards.remove(&t.target)) else {
            continue;
        };
        card["type"] = json!(t.kind);
        card["how"] = json!(t.how);
        card["at"] = json!(t.added);
        card["values"] = json!(t.values);
        if !t.folder.is_empty() {
            card["folder"] = json!(t.folder);
        }
        if let Some(by) = &grouped {
            card["group"] = json!(by.group(t));
        }
        for c in all.columns.iter().filter(|c| c.ftype == "ref") {
            links.extend(t.values.get(&c.name).map(texts).unwrap_or_default());
        }
        items.push(card);
    }
    let links: Map<String, Value> = fieldsets::resolve(st, &links.into_iter().collect::<Vec<_>>())?
        .iter()
        .map(|(k, v)| (k.clone(), to_json(v)))
        .collect();
    let head = db::one(
        st,
        "SELECT id, name, rules FROM collections WHERE id = ?",
        &[Py::Int(cid.into())],
    )?
    .unwrap_or_default();
    Ok(json!({
        "collection": {"id": cid, "name": opt_text(&head, "name")},
        "count": count, "counts": counts, "total": total,
        "page": a.page, "per": a.per, "more": start + a.per < total,
        "items": items, "links": links,
        "groups": groups.iter().map(|(g, n)| json!({"group": g, "count": n})).collect::<Vec<_>>(),
        "columns": all.columns.iter().map(Column::json).collect::<Vec<_>>(),
        "views": views(st, cid)?,
        "sort": a.sort, "dir": if a.down { "desc" } else { "asc" },
        "folders": folders, "arranged": arranged,
        "rules": {"any": db::at(&head, "rules").truthy(), "files": shelf::rule_files(st, cid)?},
    }))
}

/// The collections a thing is in, each with its columns and what this one has in them.
fn holding(st: &Arc<Store>, target: &str) -> Result<Value> {
    let (kind, id) = target.split_at_checked(1).unwrap_or_default();
    let id = Py::Int(id.parse::<i64>().unwrap_or_default().into());
    let mut found = match kind {
        "m" => db::all(
            st,
            "SELECT DISTINCT collection_id AS c FROM collection_members WHERE media_id = ?",
            &[id],
        )?,
        "x" if files::tables(st)?.contains("collection_resources") => db::all(
            st,
            "SELECT collection_id AS c FROM collection_resources WHERE resource_id = ? AND how != 'excluded' ORDER BY at",
            &[id],
        )?,
        "x" => Vec::new(),
        _ => shelf::holding(st, target)?,
    };
    found.truncate(12);
    let mut out = Vec::new();
    for r in &found {
        let Some(cid) = db::i(db::at(r, "c")) else {
            continue;
        };
        let all = Shelf::read(st, cid)?;
        let Some(t) = all.things.iter().find(|t| t.target == target) else {
            continue;
        };
        let name = db::one(
            st,
            "SELECT name FROM collections WHERE id = ?",
            &[Py::Int(cid.into())],
        )?
        .map(|r| opt_text(&r, "name"));
        out.push(json!({
            "id": cid, "name": name, "values": t.values,
            "columns": all.columns.iter().map(Column::json).collect::<Vec<_>>(),
        }));
    }
    Ok(json!({"ref": target, "collections": out}))
}

/// How many of each kind every collection has: `{collections: {"3": {count, counts}}}`.
fn kinds(st: &Arc<Store>) -> Result<Value> {
    collect::up_to_date(st, 5.0);
    for cid in shelf::with_rule_files(st)? {
        pick_files(st, cid)?;
    }
    let mut out: BTreeMap<i64, BTreeMap<&str, i64>> = BTreeMap::new();
    let mut add = |rows: Vec<Vec<Py>>, kind: &dyn Fn(&Py) -> &'static str| {
        for r in rows {
            if let (Some(c), Some(n)) = (db::i(&r[0]), db::i(&r[2])) {
                *out.entry(c).or_default().entry(kind(&r[1])).or_default() += n;
            }
        }
    };
    add(
        db::rows(
            st,
            "SELECT cm.collection_id, COALESCE(m.has_video, 0), COUNT(*) FROM collection_members cm \
             JOIN media m ON m.id = cm.media_id GROUP BY 1, 2",
            &[],
        )?,
        &|v| if v.truthy() { "video" } else { "recording" },
    );
    let here = files::tables(st)?;
    if here.contains("collection_resources") {
        add(
            db::rows(
                st,
                "SELECT c.collection_id, r.kind, COUNT(*) FROM collection_resources c JOIN resources r ON \
                 r.id = c.resource_id WHERE c.how != 'excluded' AND r.media_id IS NULL AND r.state = 'ok' GROUP BY 1, 2",
                &[],
            )?,
            &|v| type_of(&v.to_str()),
        );
    }
    if here.contains("collection_things") {
        add(
            db::rows(
                st,
                "SELECT collection_id, substr(target, 1, 1), COUNT(*) FROM collection_things GROUP BY 1, 2",
                &[],
            )?,
            &|v| match v.to_str().as_str() {
                "f" => "workflow",
                p => homes::kind_word(p.chars().next().unwrap_or(' ')),
            },
        );
    }
    let all: Map<String, Value> = out
        .into_iter()
        .map(|(c, k)| {
            (
                c.to_string(),
                json!({"count": k.values().sum::<i64>(), "counts": k}),
            )
        })
        .collect();
    Ok(json!({"collections": all}))
}

// ───────────── rules that pick files ─────────────

/// The files a collection's rules pick, brought up to date in `collection_resources` (`how` is `rule`), where every
/// reader of members finds them. Only when asked for ([`shelf::rule_files`]): a collection made before keeps to
/// recordings until somebody says otherwise. A rule that can't be used changes nothing.
pub fn pick_files(st: &Store, cid: i64) -> Result<()> {
    if !shelf::rule_files(st, cid)? {
        return Ok(());
    }
    let head = db::one(
        st,
        "SELECT rules FROM collections WHERE id = ?",
        &[Py::Int(cid.into())],
    )?
    .unwrap_or_default();
    let rule = match db::at(&head, "rules") {
        Py::Str(t) => rules::loads(Some(t)),
        _ => Py::None,
    };
    let mut picked: HashSet<i64> = HashSet::new();
    fusion_resources::schema::ensure(st)?;
    if rule.truthy() {
        let mut f = files::Files::new(st)?;
        let Ok(sql) = f.node(&rule) else {
            return Ok(());
        };
        picked = db::rows(
            st,
            &format!("SELECT r.id {} AND {sql}", files::FROM),
            &f.args,
        )?
        .iter()
        .filter_map(|r| db::i(&r[0]))
        .collect();
    }
    let mut have: HashMap<i64, String> = HashMap::new();
    for r in db::rows(
        st,
        "SELECT resource_id, how FROM collection_resources WHERE collection_id = ?",
        &[Py::Int(cid.into())],
    )? {
        if let Some(i) = db::i(&r[0]) {
            have.insert(i, r[1].to_str());
        }
    }
    let row = |i: i64| vec![Py::Int(cid.into()), Py::Int(i.into())];
    let mut new: Vec<i64> = picked
        .iter()
        .filter(|i| !have.contains_key(i))
        .copied()
        .collect();
    let gone: Vec<i64> = have
        .iter()
        .filter(|(i, how)| *how == "rule" && !picked.contains(i))
        .map(|(i, _)| *i)
        .collect();
    if new.is_empty() && gone.is_empty() {
        return Ok(());
    }
    new.sort_unstable();
    let now = Py::Float(fusion_catalogue::clock::time());
    db::many(
        st,
        "INSERT OR IGNORE INTO collection_resources(collection_id, resource_id, how, at) VALUES (?, ?, 'rule', ?)",
        &new.into_iter()
            .map(|i| {
                let mut r = row(i);
                r.push(now.clone());
                r
            })
            .collect::<Vec<_>>(),
    )?;
    db::many(
        st,
        "DELETE FROM collection_resources WHERE collection_id = ? AND resource_id = ? AND how = 'rule'",
        &gone.into_iter().map(row).collect::<Vec<_>>(),
    )?;
    db::commit(st)
}

// ───────────── changing it ─────────────

/// The things a body names, as this collection keeps them: a recording is `m<id>` however it was named.
fn refs(st: &Store, d: &Dict) -> Result<Vec<String>> {
    let Py::List(l) = db::at(d, "refs") else {
        return Err(db::value_error("refs: [\"m12\", \"x45\", \"c3\"]"));
    };
    let mut out = Vec::new();
    for v in l {
        let t = named(st, &v.to_str())?;
        if !out.contains(&t) {
            out.push(t);
        }
    }
    if out.is_empty() {
        return Err(db::value_error("Pick at least one thing."));
    }
    Ok(out)
}

fn named(st: &Store, text: &str) -> Result<String> {
    let t = text.trim();
    homes::parse(t)?;
    if let Some(Doc::File(id)) = t.starts_with('x').then(|| Doc::parse(t)).flatten()
        && let Some(r) = db::one(
            st,
            "SELECT media_id FROM resources WHERE id = ?",
            &[Py::Int(id.into())],
        )?
        && let Some(m) = db::i(db::at(&r, "media_id"))
    {
        return Ok(format!("m{m}"));
    }
    Ok(t.to_string())
}

fn act(st: &Arc<Store>, cid: i64, d: &Dict) -> Result<Value> {
    let action = opt_text(d, "action");
    if action == "rules" {
        shelf::set_rule_files(st, cid, db::at(d, "files").truthy())?;
        // turned off, what they picked goes; turned on, it comes in now
        if db::at(d, "files").truthy() {
            pick_files(st, cid)?;
        } else if files::tables(st)?.contains("collection_resources") {
            db::exec(
                st,
                "DELETE FROM collection_resources WHERE collection_id = ? AND how = 'rule'",
                &[Py::Int(cid.into())],
            )?;
            db::commit(st)?;
        }
        return Ok(json!({"files": shelf::rule_files(st, cid)?}));
    }
    if !["add", "remove", "exclude", "include"].contains(&action.as_str()) {
        return Err(db::value_error(
            "action: add, remove, exclude, include or rules",
        ));
    }
    let all = refs(st, d)?;
    let (found, others): (Vec<String>, Vec<String>) = all
        .iter()
        .cloned()
        .partition(|t| t.starts_with('m') || t.starts_with('x'));
    let found: Vec<Ref> = found.iter().map(|t| Ref::parse(t)).collect::<Result<_>>()?;
    if action == "add" {
        shelf::add_things(st, cid, &others)?;
    }
    if !found.is_empty() {
        fusion_resources::read::collect(st, cid, &action, &found)?;
        if action == "remove" && shelf::rule_files(st, cid)? {
            // added by hand and picked by a rule too: out means out
            pick_files(st, cid)?;
            fusion_resources::read::collect(st, cid, &action, &found)?;
        }
    }
    if action == "remove" || action == "exclude" {
        shelf::drop_things(st, cid, &all)?;
    }
    Ok(json!({"action": action, "refs": all, "count": Shelf::read(st, cid)?.things.len()}))
}

/// `{refs, before | after}` moves things next to another one (with neither, to the end; `first`, to the start);
/// `{sort, dir}` makes how it's sorted now your own order.
fn order(st: &Arc<Store>, cid: i64, d: &Dict) -> Result<Value> {
    let mut all = Shelf::read(st, cid)?;
    all.by_hand();
    let sort = opt_text(d, "sort");
    if !sort.is_empty() {
        let mut places: Vec<(Option<Key>, String, String)> = {
            let by = all.key(&sort)?;
            all.things
                .iter()
                .map(|t| (by.of(t), t.title.clone(), t.target.clone()))
                .collect()
        };
        let down = opt_text(d, "dir") == "desc";
        places.sort_by(|a, b| {
            compare(a.0.as_ref(), b.0.as_ref(), down).then_with(|| natural(&a.1, &b.1))
        });
        let places: Vec<(String, f64)> = places
            .into_iter()
            .enumerate()
            .map(|(i, (_, _, t))| (t, (i + 1) as f64 * STEP))
            .collect();
        shelf::place(st, cid, &places)?;
        return Ok(json!({"order": places.into_iter().map(|(t, _)| t).collect::<Vec<_>>()}));
    }
    let moving = refs(st, d)?;
    let mut rest: Vec<(String, Option<f64>)> = all
        .things
        .iter()
        .map(|t| (t.target.clone(), t.position))
        .collect();
    let here = |rest: &[(String, Option<f64>)], t: &str| rest.iter().position(|(x, _)| x == t);
    if let Some(t) = moving.iter().find(|t| here(&rest, t).is_none()) {
        return Err(db::lookup_error(format!("{t} isn't in this collection.")));
    }
    rest.retain(|(t, _)| !moving.contains(t));
    let next_to = |k: &str| -> Result<Option<usize>> {
        let t = opt_text(d, k);
        if t.is_empty() {
            return Ok(None);
        }
        let t = named(st, &t)?;
        here(&rest, &t)
            .map(Some)
            .ok_or_else(|| db::lookup_error(format!("{t} isn't in this collection.")))
    };
    let at = if let Some(i) = next_to("before")? {
        i
    } else if let Some(i) = next_to("after")? {
        i + 1
    } else if db::at(d, "first").truthy() {
        0
    } else {
        rest.len()
    };
    let n = moving.len() as f64;
    let before = if at == 0 { Some(0.0) } else { rest[at - 1].1 };
    let after = match rest.get(at) {
        Some((_, p)) => *p,
        None => before.map(|b| b + STEP * (n + 1.0)),
    };
    let whole = rest.iter().all(|(_, p)| p.is_some());
    let places: Vec<(String, f64)> = match (before, after) {
        // room between its new neighbours: only what moved is written
        (Some(b), Some(a)) if whole && (a - b) / (n + 1.0) > 1e-3 => moving
            .iter()
            .enumerate()
            .map(|(i, t)| (t.clone(), b + (a - b) / (n + 1.0) * (i + 1) as f64))
            .collect(),
        _ => {
            let mut order: Vec<String> = rest.into_iter().map(|(t, _)| t).collect();
            order.splice(at..at, moving.iter().cloned());
            order
                .into_iter()
                .enumerate()
                .map(|(i, t)| (t, (i + 1) as f64 * STEP))
                .collect()
        }
    };
    shelf::place(st, cid, &places)?;
    Ok(json!({"moved": moving}))
}

/// `{refs, values: {column: value}}`: the same values on every one of these (null clears).
fn values(st: &Arc<Store>, cid: i64, d: &Dict) -> Result<Value> {
    let all = Shelf::read(st, cid)?;
    let on = refs(st, d)?;
    let Py::Dict(given) = db::at(d, "values") else {
        return Err(db::value_error("values: {column: value}"));
    };
    if let Some(t) = on
        .iter()
        .find(|t| !all.things.iter().any(|x| x.target == **t))
    {
        return Err(db::lookup_error(format!("{t} isn't in this collection.")));
    }
    let mut done = Map::new();
    for (name, value) in given.iter() {
        let name = name.to_str();
        let c = all.column(&name).ok_or_else(|| no_column(&name))?;
        if c.from == From::Recordings {
            let media: Vec<i64> = on
                .iter()
                .filter_map(|t| t.strip_prefix('m').and_then(|n| n.parse().ok()))
                .collect();
            if media.len() < on.len() {
                return Err(db::value_error(format!(
                    "{} is a field of recordings, so other files can't have it. Add a column of your own for those.",
                    c.label
                )));
            }
            let mut one = Dict::new();
            db::set(&mut one, &c.name, value.clone());
            let out = to_json(&md::set_values(st, &media, &one, false, None)?);
            done.insert(c.name.clone(), out);
            continue;
        }
        let options = match py_of_json(&c.options) {
            Py::Dict(o) => o,
            _ => Dict::new(),
        };
        let stored = md::clean(&c.ftype, value, Some(&options))?;
        // typing in an imported column makes it this collection's own
        let id = match c.id {
            Some(id) => id,
            None => adopt(st, cid, c)?,
        };
        let now = Py::Float(fusion_catalogue::clock::time());
        for t in &on {
            // (cleared is kept as such, so an imported value doesn't come back)
            db::exec(
                st,
                "INSERT INTO field_data(def_id, target, value, updated) VALUES (?, ?, ?, ?) ON CONFLICT(def_id, target) \
                 DO UPDATE SET value = excluded.value, updated = excluded.updated",
                &[
                    Py::Int(id.into()),
                    s(t.clone()),
                    s(stored.clone().unwrap_or_else(|| "null".into())),
                    now.clone(),
                ],
            )?;
        }
        done.insert(
            c.name.clone(),
            stored
                .and_then(|v| serde_json::from_str(&v).ok())
                .unwrap_or(Value::Null),
        );
    }
    db::commit(st)?;
    Ok(json!({"refs": on, "values": done}))
}

/// An imported column as one of this collection's own, with its label and type: its id.
fn adopt(st: &Store, cid: i64, c: &Column) -> Result<i64> {
    let made = fieldsets::add_def(
        st,
        fieldsets::ITEM,
        &c.label,
        &c.ftype,
        &py_of_json(&c.options),
        "",
        &c.name,
        &format!("c{cid}"),
    )?;
    fusion_reads::py::get(&made, "id")
        .and_then(db::i)
        .ok_or_else(|| no_column(&c.label))
}

fn add_column(st: &Arc<Store>, cid: i64, d: &Dict) -> Result<Value> {
    let label = opt_text(d, "label");
    let all = Shelf::read(st, cid)?;
    if all.columns.iter().any(|c| c.name == md::slug(&label)) {
        return Err(db::value_error(format!(
            "This collection already has a column called {}.",
            label.trim()
        )));
    }
    let ftype = match opt_text(d, "type") {
        t if t.is_empty() => "text".to_string(),
        t => t,
    };
    fieldsets::add_def(
        st,
        fieldsets::ITEM,
        &label,
        &ftype,
        db::at(d, "options"),
        &opt_text(d, "help"),
        "",
        &format!("c{cid}"),
    )?;
    column_of(st, cid, &md::slug(&label))
}

fn column_of(st: &Arc<Store>, cid: i64, name: &str) -> Result<Value> {
    let all = Shelf::read(st, cid)?;
    all.column(name)
        .map(Column::json)
        .ok_or_else(|| no_column(name))
}

/// A column that can be changed here: its id, made this collection's own first when it was imported.
fn own_column(st: &Arc<Store>, cid: i64, name: &str) -> Result<i64> {
    let all = Shelf::read(st, cid)?;
    let c = all.column(name).ok_or_else(|| no_column(name))?;
    match (c.from, c.id) {
        (From::Own, Some(id)) => Ok(id),
        (From::Imported, _) => adopt(st, cid, c),
        _ => Err(db::value_error(format!(
            "{} is a field of recordings: change it under Fields.",
            c.label
        ))),
    }
}

fn delete_column(st: &Arc<Store>, cid: i64, name: &str) -> Result<Value> {
    let all = Shelf::read(st, cid)?;
    let c = all.column(name).ok_or_else(|| no_column(name))?;
    if c.from == From::Imported {
        return Err(db::value_error(format!(
            "{} came with the notes you imported, so it can't be deleted. Hide it in the view instead.",
            c.label
        )));
    }
    let id = own_column(st, cid, name)?;
    Ok(json!({"values": to_json(&fieldsets::delete_def(st, id)?)}))
}

fn edit_column(st: &Arc<Store>, cid: i64, name: &str, d: &Dict) -> Result<Value> {
    let id = own_column(st, cid, name)?;
    let out = fieldsets::update_def(st, id, d)?;
    let name = fusion_reads::py::get(&out, "name").map_or(name.to_string(), Py::to_str);
    column_of(st, cid, &name)
}
