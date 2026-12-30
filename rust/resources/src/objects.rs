//! The Objects tab (ADR-057's `objects`, asked for 14 December): the things found in a picture or a video, one entry
//! for each kind of thing with how many there are and where (its boxes, and in a video the moments it's seen), and the
//! other files that have the same thing.
//!
//! What counts as an object is what a node keeps as one: `image.detect`'s `objects`, `image.find`'s `found`, and a
//! plugin's `detections`. Reading only: nothing here looks at a picture.

use std::collections::BTreeMap;

use fusion_catalogue::Store;
use fusion_config::{PyError, Result};
use fusion_reads::db;
use fusion_reads::py::{get_or_none, number};
use pycompat::{Dict, Py};

use crate::model::Ref;
use crate::read;
use crate::results;
use crate::schema;

/// The kinds of derivative that hold objects.
const KINDS: [&str; 3] = ["objects", "found", "detections"];
/// The kinds of text that name them (`dog ×2, person`).
const TEXTS: &str = "('objects', 'found')";
/// The most boxes read for one file (the surest first; the rest: `more`).
pub const MAX_BOXES: i64 = 20_000;
/// The most moments given for one thing (the first ones; how many there are is `moments`).
pub const MAX_MOMENTS: usize = 500;
/// Other files with a thing: how many are given unless asked, and at most.
pub const ELSEWHERE: i64 = 24;
pub const MAX_ELSEWHERE: i64 = 200;

fn s(x: impl Into<String>) -> Py {
    Py::Str(x.into())
}

fn int(i: i64) -> Py {
    Py::Int(i.into())
}

/// One thing at one moment: its boxes, by who found them and in which look.
#[derive(Default)]
struct Moment {
    t0: Option<f64>,
    page: Option<i64>,
    frame: Option<i64>,
    looks: BTreeMap<(String, i64), Vec<Py>>,
}

impl Moment {
    /// Two nodes that saw the same three cups saw three, not six: the look that found the most.
    fn boxes(self) -> Vec<Py> {
        self.looks
            .into_values()
            .reduce(|a, b| if b.len() > a.len() { b } else { a })
            .unwrap_or_default()
    }
}

/// One kind of thing in a file.
#[derive(Default)]
struct Thing {
    label: String,
    sure: Option<f64>,
    at: BTreeMap<(i64, i64), Moment>,
}

/// `GET /api/resources/{id}/objects`: what was found in a file. `looked` is false when no node has looked yet, so
/// "nothing there" and "not looked at" can be told apart.
pub fn of(st: &Store, r: Ref) -> Result<Py> {
    let here = schema::here(st)?;
    let found = read::resolve(st, &here, r)?;
    let mut things: BTreeMap<String, Thing> = BTreeMap::new();
    let mut frames = Vec::new();
    let mut looked = false;
    let mut more = false;
    if let Some(rid) = found.resource_id {
        let mut hits = results::of_kinds(st, rid, &KINDS, MAX_BOXES + 1)?;
        more = hits.len() as i64 > MAX_BOXES;
        hits.truncate(MAX_BOXES as usize);
        looked = !hits.is_empty() || was_looked_at(st, rid)?;
        for h in hits {
            let label = get_or_none(&h, "label").to_str();
            if matches!(get_or_none(&h, "label"), Py::None) || label.trim().is_empty() {
                continue;
            }
            let label = label.trim().to_string();
            let t0 = number(get_or_none(&h, "t0"));
            let page = db::i(get_or_none(&h, "page"));
            let sure = number(get_or_none(&h, "confidence"));
            let thing = things.entry(pycompat::lower(&label)).or_default();
            if thing.label.is_empty() {
                thing.label = label;
            }
            // (the surest come first)
            thing.sure = thing.sure.or(sure);
            let key = (
                t0.map_or(-1, |t| (t * 1000.0).round() as i64),
                page.unwrap_or(-1),
            );
            let m = thing.at.entry(key).or_default();
            m.t0 = t0;
            m.page = page;
            m.frame = m.frame.or(db::i(get_or_none(&h, "parent_id")));
            let look = (
                get_or_none(&h, "producer").to_str(),
                db::i(get_or_none(&h, "derivative_id")).unwrap_or(0),
            );
            let mut b = Dict::new();
            db::set(&mut b, "box", get_or_none(&h, "box").clone());
            db::set(&mut b, "confidence", sure.map_or(Py::None, Py::Float));
            m.looks.entry(look).or_default().push(Py::Dict(b));
        }
        let parents: Vec<i64> = things
            .values()
            .flat_map(|t| t.at.values().take(MAX_MOMENTS))
            .filter_map(|m| m.frame)
            .collect();
        frames = results::frames(st, r, rid, &parents)?;
    }
    let mut list: Vec<(usize, usize, Py)> = things
        .into_values()
        .map(|t| {
            let moments = t.at.len();
            let mut most = 0;
            let mut at = Vec::new();
            for (n, m) in t.at.into_values().enumerate() {
                let (t0, page, frame) = (m.t0, m.page, m.frame);
                let boxes = m.boxes();
                most = most.max(boxes.len());
                if n >= MAX_MOMENTS {
                    continue;
                }
                let mut d = Dict::new();
                db::set(&mut d, "t0", t0.map_or(Py::None, Py::Float));
                db::set(&mut d, "page", page.map_or(Py::None, int));
                db::set(&mut d, "frame", frame.map_or(Py::None, int));
                db::set(&mut d, "boxes", Py::List(boxes));
                at.push(Py::Dict(d));
            }
            let mut d = Dict::new();
            db::set(&mut d, "label", s(t.label));
            db::set(&mut d, "most", int(most as i64));
            db::set(&mut d, "moments", int(moments as i64));
            db::set(&mut d, "confidence", t.sure.map_or(Py::None, Py::Float));
            db::set(&mut d, "at", Py::List(at));
            (moments, most, Py::Dict(d))
        })
        .collect();
    // what's seen the most first; the names keep their order where that's the same
    list.sort_by_key(|(moments, most, _)| std::cmp::Reverse((*moments, *most)));
    let mut out = Dict::new();
    db::set(&mut out, "resource", s(r.to_string()));
    db::set(&mut out, "looked", Py::Bool(looked));
    db::set(
        &mut out,
        "objects",
        Py::List(list.into_iter().map(|(_, _, d)| d).collect()),
    );
    db::set(&mut out, "frames", Py::List(frames));
    db::set(&mut out, "more", Py::Bool(more));
    Ok(Py::Dict(out))
}

/// Objects were looked for, though none may have been found: `image.detect` says how many of each, even of none.
fn was_looked_at(st: &Store, rid: i64) -> Result<bool> {
    Ok(db::one(
        st,
        "SELECT 1 FROM resource_facts WHERE resource_id = ? AND producer LIKE 'image.detect@%'",
        &[int(rid)],
    )?
    .is_some())
}

/// How many of `label` a list of them says there are (`dog ×2, person`).
fn counted(text: &str, label: &str) -> i64 {
    let want = pycompat::lower(label);
    text.split(", ")
        .find_map(|part| {
            let (name, n) = match part.rsplit_once(" ×") {
                Some((name, n)) => (name, n.trim().parse().unwrap_or(1)),
                None => (part, 1),
            };
            (pycompat::lower(name.trim()) == want).then_some(n)
        })
        .unwrap_or(1)
}

/// `GET /api/resources/objects?label=dog&not=x12`: the files that have this very thing (`car` isn't `carrot`), the
/// newest first, each with a picture of it and, in a video, the first moment it's seen. `total` counts them all.
pub fn elsewhere(st: &Store, label: &str, not: Option<Ref>, limit: i64) -> Result<Py> {
    let label = label.trim();
    if label.is_empty() {
        return Err(PyError::new(
            "ValueError",
            "label: the thing to look for, such as dog",
        ));
    }
    let limit = limit.clamp(1, MAX_ELSEWHERE);
    let here = schema::here(st)?;
    let mut total = Py::Int(0.into());
    let mut files = Vec::new();
    if here.has(2) {
        let mut params = Vec::new();
        let mut wheres = vec![
            format!("t.kind IN {TEXTS}"),
            "r.state != 'trashed'".to_string(),
        ];
        let from = if here.fts {
            wheres.push("resource_fts MATCH ?".into());
            params.push(s(format!("\"{}\"", label.replace('"', "\"\""))));
            "resource_fts JOIN resource_text t ON t.id = resource_fts.rowid"
        } else {
            "resource_text t"
        };
        // the whole name, alone or with how many: the index finds its words anywhere in the list
        let name = results::escaped(label);
        wheres.push(
            "((', ' || t.text || ',') LIKE ? ESCAPE '\\' OR (', ' || t.text) LIKE ? ESCAPE '\\')"
                .into(),
        );
        params.push(s(format!("%, {name},%")));
        params.push(s(format!("%, {name} ×%")));
        if let Some(r) = not
            && let Some(rid) = read::resolve(st, &here, r)?.resource_id
        {
            wheres.push("t.resource_id != ?".into());
            params.push(int(rid));
        }
        let wheres = wheres.join(" AND ");
        total = db::scalar(
            st,
            &format!(
                "SELECT COUNT(DISTINCT t.resource_id) FROM {from} JOIN resources r ON r.id = t.resource_id WHERE {wheres}"
            ),
            &params,
        )?;
        params.push(int(limit));
        // (with MIN, SQLite gives the other columns from the row that has it: the first moment's)
        let rows = db::all(
            st,
            &format!(
                "SELECT g.*, r.media_id, r.kind AS rkind, r.path, COALESCE(m.name, r.name) AS name, \
                 COALESCE(m.title, r.title) AS title, f.id AS frame FROM \
                 (SELECT t.resource_id AS rid, MIN(t.t0) AS t0, COUNT(*) AS moments, t.text, t.derivative_id AS did, r.dated \
                 FROM {from} JOIN resources r ON r.id = t.resource_id WHERE {wheres} \
                 GROUP BY t.resource_id ORDER BY r.dated IS NULL, r.dated DESC, t.resource_id DESC LIMIT ?) g \
                 JOIN resources r ON r.id = g.rid LEFT JOIN media m ON m.id = r.media_id \
                 LEFT JOIN derivatives d ON d.id = g.did LEFT JOIN derivatives f ON f.id = d.parent_id AND f.file IS NOT NULL \
                 ORDER BY g.dated IS NULL, g.dated DESC, g.rid DESC"
            ),
            &params,
        )?;
        for row in &rows {
            let rid = db::i(db::at(row, "rid")).unwrap_or(0);
            let r = db::i(db::at(row, "media_id")).map_or(Ref::Resource(rid), Ref::Media);
            let kind = db::at(row, "rkind").to_str();
            let image = match db::i(db::at(row, "frame")) {
                Some(f) => s(format!("/api/resources/{r}/derivatives/{f}/file")),
                None if kind == "image" && !matches!(db::at(row, "path"), Py::None) => {
                    s(format!("/api/gallery/small/{r}?side=320"))
                }
                None => Py::None,
            };
            let mut d = Dict::new();
            db::set(&mut d, "ref", s(r.to_string()));
            db::set(&mut d, "kind", s(kind));
            for k in ["name", "title", "t0", "moments"] {
                db::set(&mut d, k, db::at(row, k).clone());
            }
            let n = counted(&db::at(row, "text").to_str(), label);
            db::set(&mut d, "count", int(n));
            db::set(&mut d, "image", image);
            files.push(Py::Dict(d));
        }
    }
    let mut out = Dict::new();
    db::set(&mut out, "label", s(label));
    db::set(&mut out, "total", total);
    db::set(&mut out, "files", Py::List(files));
    Ok(Py::Dict(out))
}

#[cfg(test)]
mod tests {
    use super::counted;

    #[test]
    fn how_many_is_read_from_the_list() {
        assert_eq!(counted("dog ×2, person", "Dog"), 2);
        assert_eq!(counted("dog ×2, person", "person"), 1);
        assert_eq!(counted("carrot ×4, car", "car"), 1);
    }
}
