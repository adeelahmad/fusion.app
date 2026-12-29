//! The read model `/api/resources…` answers from. It only reads: without the extension it answers from `media` (every
//! recording is a resource) or empty, and makes no table (the SQL console's list, and every recorded answer, stay as
//! they were).
//!
//! The list's order: when a resource was made (`dated`, newest first, the undated last), recordings before other
//! resources of the same moment, then the newest id first. Pages go by a cursor (`after`), so a page deep in a
//! million recordings costs what the first does: each source is read in that order through its index
//! (`media_dated`, `resources_kind`) and the two are merged.

use std::cmp::Ordering;
use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};

use fusion_catalogue::Store;
use fusion_config::{PyError, Result};
use fusion_reads::db;
use pycompat::{Dict, Py};

use crate::derived::DerivedStore;
use crate::model::{Kind, Origin, Ref};
use crate::schema::{self, Here};

pub const DEFAULT_LIMIT: i64 = 100;
pub const MAX_LIMIT: i64 = 500;

fn s(x: impl Into<String>) -> Py {
    Py::Str(x.into())
}

fn int(i: i64) -> Py {
    Py::Int(i.into())
}

fn key_error(message: impl Into<String>) -> PyError {
    PyError::new("KeyError", message)
}

fn value_error(message: impl Into<String>) -> PyError {
    PyError::new("ValueError", message)
}

/// What the list is narrowed to.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Filter {
    /// None: every kind.
    pub kinds: Vec<Kind>,
    pub origins: Vec<Origin>,
    /// Parts (messages, attachments, pages) too, not only the resources they belong to.
    pub parts: bool,
    /// BCP-47 ranges (ADR-121): `ur` takes `ur` and `ur-Latn`. None: every language.
    pub languages: Vec<String>,
}

/// `(col = ? OR col LIKE ?)` for each range, joined by OR (`1` when there are none).
fn language_sql(col: &str, ranges: &[String], params: &mut Vec<Py>) -> String {
    if ranges.is_empty() {
        return "1".into();
    }
    let mut parts = Vec::new();
    for r in ranges {
        params.push(s(r.clone()));
        params.push(s(format!("{}-%", r.replace(['%', '_'], ""))));
        parts.push(format!("{col} = ? COLLATE NOCASE OR {col} LIKE ?"));
    }
    format!("({})", parts.join(" OR "))
}

/// The recordings whose transcript's language falls under one of the ranges (`1` when there are none), or None when
/// no recording's does.
fn recording_language_sql(
    st: &Store,
    ranges: &[String],
    params: &mut Vec<Py>,
) -> Result<Option<String>> {
    if ranges.is_empty() {
        return Ok(Some("1".into()));
    }
    let mut labels = Vec::new();
    for r in ranges {
        labels.extend(crate::language::recording_labels(st, r)?);
    }
    if labels.is_empty() {
        return Ok(None);
    }
    params.extend(labels.iter().map(|l| s(l.clone())));
    Ok(Some(format!(
        "m.id IN (SELECT media_id FROM results WHERE language IN ({}))",
        db::marks(labels.len())
    )))
}

/// Which source a row of the list comes from: recordings first among rows of the same moment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Src {
    Media,
    Resource,
}

/// Where a page of the list starts: after this row (`<dated>~<m|x><id>`, `n` for undated).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Cursor {
    dated: Option<f64>,
    src: Src,
    id: i64,
}

impl Cursor {
    pub fn parse(text: &str) -> Result<Cursor> {
        let bad = || {
            value_error(format!(
                "not a place in the list: {}",
                pycompat::str_repr(text)
            ))
        };
        let (d, r) = text.split_once('~').ok_or_else(bad)?;
        let dated = if d == "n" {
            None
        } else {
            Some(
                d.parse::<f64>()
                    .ok()
                    .filter(|x| x.is_finite())
                    .ok_or_else(bad)?,
            )
        };
        let (src, id) = match Ref::parse(r).map_err(|_| bad())? {
            Ref::Media(i) if r.starts_with('m') => (Src::Media, i),
            Ref::Resource(i) if r.starts_with('x') => (Src::Resource, i),
            _ => return Err(bad()),
        };
        Ok(Cursor { dated, src, id })
    }

    fn text(&self) -> String {
        let d = self
            .dated
            .map_or_else(|| "n".to_string(), |d| d.to_string());
        let r = match self.src {
            Src::Media => 'm',
            Src::Resource => 'x',
        };
        format!("{d}~{r}{}", self.id)
    }

    fn order(&self, other: &Cursor) -> Ordering {
        let by_date = match (self.dated, other.dated) {
            (Some(a), Some(b)) => b.total_cmp(&a),
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => Ordering::Equal,
        };
        by_date
            .then(self.src.cmp(&other.src))
            .then(other.id.cmp(&self.id))
    }
}

/// The rows of `me` that come after the cursor, as SQL (its parameters pushed).
fn after_sql(c: Option<&Cursor>, me: Src, dated: &str, id: &str, params: &mut Vec<Py>) -> String {
    let Some(c) = c else {
        return "1".into();
    };
    let tail = match me.cmp(&c.src) {
        Ordering::Equal => format!("{id} < ?"),
        Ordering::Greater => "1".into(),
        Ordering::Less => "0".into(),
    };
    let same = me == c.src;
    match c.dated {
        Some(d) => {
            params.push(Py::Float(d));
            params.push(Py::Float(d));
            if same {
                params.push(int(c.id));
            }
            format!("({dated} < ? OR ({dated} = ? AND {tail}) OR {dated} IS NULL)")
        }
        None => {
            if same {
                params.push(int(c.id));
            }
            format!("({dated} IS NULL AND {tail})")
        }
    }
}

/// `col IN (?, …)` of these values (`1` when there are none: no narrowing).
fn one_of(col: &str, values: &[&str], params: &mut Vec<Py>) -> String {
    if values.is_empty() {
        return "1".into();
    }
    params.extend(values.iter().map(|v| s(*v)));
    format!("{col} IN ({})", db::marks(values.len()))
}

fn number(v: &Py) -> Option<f64> {
    fusion_reads::py::number(v)
}

/// The SQL for a recording's columns, the link's when the extension is there (else NULLs).
fn media_select(here: &Here) -> String {
    let link = if here.present() {
        "r.id AS rid, r.uid, r.kind AS rkind, r.origin AS rorigin, r.parent_id AS rparent, r.part AS rpart, \
         r.mime AS rmime, r.title AS rtitle, r.dated AS rdated, r.state AS rstate, r.description AS rdescription, \
         r.duration AS rduration, r.url, r.author, r.language, r.lat, r.lon, r.width, r.height, r.pages, r.items, \
         r.digest, r.error, r.watch_path, r.updated AS rupdated"
    } else {
        "NULL AS rid, NULL AS uid, NULL AS rkind, NULL AS rorigin, NULL AS rparent, NULL AS rpart, NULL AS rmime, \
         NULL AS rtitle, NULL AS rdated, NULL AS rstate, NULL AS rdescription, NULL AS rduration, NULL AS url, \
         NULL AS author, NULL AS language, NULL AS lat, NULL AS lon, NULL AS width, NULL AS height, NULL AS pages, \
         NULL AS items, NULL AS digest, NULL AS error, NULL AS watch_path, NULL AS rupdated"
    };
    let join = if here.present() {
        " LEFT JOIN resources r ON r.media_id = m.id"
    } else {
        ""
    };
    format!(
        "SELECT m.id AS mid, m.path, m.name, m.ext, m.size, m.content_key, m.title AS mtitle, m.dated AS mdated, \
         m.first_seen AS mseen, m.has_video, m.duration AS mduration, m.description AS mdescription, m.mtime_ns, \
         (SELECT x.language FROM results x WHERE x.media_id = m.id) AS mlanguage, \
         (SELECT COALESCE(x.translation, '') != '' FROM results x WHERE x.media_id = m.id) AS mtranslated, \
         {link} FROM media m{join}"
    )
}

fn kind_of_media(here: &Here) -> &'static str {
    if here.present() {
        "COALESCE(r.kind, CASE WHEN m.has_video = 1 THEN 'video' ELSE 'audio' END)"
    } else {
        "(CASE WHEN m.has_video = 1 THEN 'video' ELSE 'audio' END)"
    }
}

fn origin_of_media(here: &Here) -> &'static str {
    if here.present() {
        "COALESCE(r.origin, 'found')"
    } else {
        "'found'"
    }
}

/// A row of the list for a recording (its link's columns where it has one).
fn media_row(r: &Dict) -> Dict {
    let mid = db::i(db::at(r, "mid")).unwrap_or(0);
    let has_video = db::i(db::at(r, "has_video")) == Some(1);
    let either = |a: &str, b: &str| match db::at(r, a) {
        Py::None => db::at(r, b).clone(),
        v => v.clone(),
    };
    let mut d = Dict::new();
    db::set(&mut d, "ref", s(Ref::Media(mid).to_string()));
    db::set(&mut d, "resource_id", db::at(r, "rid").clone());
    db::set(&mut d, "uid", db::at(r, "uid").clone());
    let kind = match db::at(r, "rkind") {
        Py::None => s(Kind::of_media(has_video).as_str()),
        k => k.clone(),
    };
    db::set(&mut d, "kind", kind);
    let origin = match db::at(r, "rorigin") {
        Py::None => s("found"),
        o => o.clone(),
    };
    db::set(&mut d, "origin", origin);
    db::set(&mut d, "media_id", int(mid));
    db::set(&mut d, "parent_id", db::at(r, "rparent").clone());
    db::set(&mut d, "part", db::at(r, "rpart").clone());
    for k in ["path", "name", "ext"] {
        db::set(&mut d, k, db::at(r, k).clone());
    }
    db::set(&mut d, "mime", db::at(r, "rmime").clone());
    for k in ["size", "content_key"] {
        db::set(&mut d, k, db::at(r, k).clone());
    }
    db::set(&mut d, "title", either("mtitle", "rtitle"));
    db::set(&mut d, "dated", either("mdated", "rdated"));
    let state = match db::at(r, "rstate") {
        Py::None => s("ok"),
        v => v.clone(),
    };
    db::set(&mut d, "state", state);
    db::set(&mut d, "first_seen", db::at(r, "mseen").clone());
    let (language, translations) = media_language(r);
    db::set(&mut d, "language", language);
    db::set(&mut d, "translations", translations);
    d
}

/// A recording's language: its link's when it has one, else its transcript's, as a tag; translated into English when
/// it has a translation (ADR-121).
fn media_language(r: &Dict) -> (Py, Py) {
    let own = match db::at(r, "language") {
        Py::Str(l) => fusion_reads::lang::tag(l),
        _ => None,
    }
    .or_else(|| crate::language::of_recording(db::at(r, "mlanguage")));
    let mut translations = Vec::new();
    if db::i(db::at(r, "mtranslated")) == Some(1) && own.as_deref() != Some("en") {
        translations.push(s("en"));
    }
    (own.map_or(Py::None, s), Py::List(translations))
}

/// A resource's language and translations, as stored (ADR-121).
fn resource_language(r: &Dict) -> (Py, Py) {
    let own = match db::at(r, "language") {
        Py::Str(l) => fusion_reads::lang::tag(l),
        _ => None,
    };
    let translations = crate::language::translations_of(db::at(r, "translations"))
        .into_iter()
        .map(s)
        .collect();
    (own.map_or(Py::None, s), Py::List(translations))
}

/// The name of a tag (or None), for people to read.
fn language_name(v: &Py) -> Py {
    match v {
        Py::Str(t) => s(fusion_reads::lang::name(t)),
        _ => Py::None,
    }
}

const RESOURCE_COLUMNS: &str = "r.id AS rid, r.uid, r.kind, r.origin, r.media_id, r.parent_id, r.part, r.path, \
    r.name, r.ext, r.mime, r.size, r.content_key, r.title, r.dated, r.state, r.first_seen, r.language";

/// `r.translations`, or NULL before the step that added it.
fn translations_col(here: &Here) -> &'static str {
    if here.has(schema::LANGUAGE_STEP) {
        "r.translations"
    } else {
        "NULL AS translations"
    }
}

/// A row of the list for a resource of its own.
fn resource_row(r: &Dict) -> Dict {
    let rid = db::i(db::at(r, "rid")).unwrap_or(0);
    let mut d = Dict::new();
    db::set(&mut d, "ref", s(Ref::Resource(rid).to_string()));
    db::set(&mut d, "resource_id", int(rid));
    for k in [
        "uid",
        "kind",
        "origin",
        "media_id",
        "parent_id",
        "part",
        "path",
        "name",
        "ext",
        "mime",
        "size",
        "content_key",
        "title",
        "dated",
        "state",
        "first_seen",
    ] {
        db::set(&mut d, k, db::at(r, k).clone());
    }
    let (language, translations) = resource_language(r);
    db::set(&mut d, "language", language);
    db::set(&mut d, "translations", translations);
    d
}

/// A recording (`m`) that isn't in the trash.
const NOT_IN_TRASH: &str =
    "m.id NOT IN (SELECT media_id FROM media_class WHERE chosen = 'trashed')";

/// `GET /api/resources`: a page of resources, recordings among them, and where the next page starts.
pub fn list(st: &Store, f: &Filter, limit: i64, after: Option<&Cursor>) -> Result<Py> {
    let limit = limit.clamp(1, MAX_LIMIT);
    let here = schema::here(st)?;
    let kinds: Vec<&str> = f.kinds.iter().map(|k| k.as_str()).collect();
    let origins: Vec<&str> = f.origins.iter().map(|o| o.as_str()).collect();
    let mut rows: Vec<(Cursor, Dict)> = Vec::new();
    // recordings: audio or video, found (a link row says so too); not read at all when the filter rules them out,
    // or it would walk every recording to find none
    let recordings_wanted = (kinds.is_empty()
        || kinds.iter().any(|k| *k == "audio" || *k == "video"))
        && (origins.is_empty() || origins.contains(&"found"));
    if recordings_wanted {
        let mut params = Vec::new();
        let kind_sql = one_of(kind_of_media(&here), &kinds, &mut params);
        let origin_sql = one_of(origin_of_media(&here), &origins, &mut params);
        let language_sql = recording_language_sql(st, &f.languages, &mut params)?;
        let after_m = after_sql(after, Src::Media, "m.dated", "m.id", &mut params);
        params.push(int(limit + 1));
        let sql = format!(
            "{} WHERE {NOT_IN_TRASH} AND {kind_sql} AND {origin_sql} AND {} AND {after_m} ORDER BY m.dated DESC, m.id DESC LIMIT ?",
            media_select(&here),
            language_sql.as_deref().unwrap_or("0")
        );
        for r in db::all(st, &sql, &params)? {
            let key = Cursor {
                dated: number(db::at(&r, "mdated")),
                src: Src::Media,
                id: db::i(db::at(&r, "mid")).unwrap_or(0),
            };
            rows.push((key, media_row(&r)));
        }
    }
    // the resources of their own
    if here.present() {
        let mut params = Vec::new();
        let kind_sql = one_of("r.kind", &kinds, &mut params);
        let origin_sql = one_of("r.origin", &origins, &mut params);
        let parts = if f.parts { "1" } else { "r.parent_id IS NULL" };
        let lang_sql = language_sql("r.language", &f.languages, &mut params);
        let after_r = after_sql(after, Src::Resource, "r.dated", "r.id", &mut params);
        params.push(int(limit + 1));
        let sql = format!(
            "SELECT {RESOURCE_COLUMNS}, {} FROM resources r WHERE r.media_id IS NULL AND r.state != 'trashed' AND {parts} AND {kind_sql} AND \
             {origin_sql} AND {lang_sql} AND {after_r} ORDER BY r.dated DESC, r.id DESC LIMIT ?",
            translations_col(&here)
        );
        for r in db::all(st, &sql, &params)? {
            let key = Cursor {
                dated: number(db::at(&r, "dated")),
                src: Src::Resource,
                id: db::i(db::at(&r, "rid")).unwrap_or(0),
            };
            rows.push((key, resource_row(&r)));
        }
    }
    rows.sort_by(|a, b| a.0.order(&b.0));
    let more = rows.len() as i64 > limit;
    rows.truncate(limit as usize);
    let next = match rows.last() {
        Some((k, _)) if more => s(k.text()),
        _ => Py::None,
    };
    let mut out = Dict::new();
    db::set(
        &mut out,
        "resources",
        Py::List(rows.into_iter().map(|(_, d)| Py::Dict(d)).collect()),
    );
    db::set(&mut out, "next", next);
    db::set(&mut out, "limit", int(limit));
    Ok(Py::Dict(out))
}

/// The recordings' counts by kind, kept while the catalogue's revision stays (a full count of media is a scan).
static MEDIA_KINDS: Mutex<Option<(String, i64, i64, i64)>> = Mutex::new(None);

fn media_kinds(st: &Store) -> Result<(i64, i64)> {
    let revision = fusion_reads::collect::revision(st)?;
    if let Some((path, rev, audio, video)) = MEDIA_KINDS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        && *path == st.path
        && *rev == revision
    {
        return Ok((*audio, *video));
    }
    let (mut audio, mut video) = (0, 0);
    for r in db::rows(
        st,
        "SELECT has_video = 1, COUNT(*) FROM media GROUP BY 1",
        &[],
    )? {
        let n = r.get(1).and_then(db::i).unwrap_or(0);
        if r.first().and_then(db::i) == Some(1) {
            video += n;
        } else {
            audio += n;
        }
    }
    *MEDIA_KINDS.lock().unwrap_or_else(PoisonError::into_inner) =
        Some((st.path.clone(), revision, audio, video));
    Ok((audio, video))
}

/// `GET /api/resources/kinds`: how many of each kind (parts apart), and how the extension stands.
pub fn kinds(st: &Store) -> Result<Py> {
    let here = schema::here(st)?;
    let (audio, video) = media_kinds(st)?;
    let mut counts: Vec<(String, i64)> = Kind::ALL
        .iter()
        .map(|k| (k.as_str().to_string(), 0))
        .collect();
    let mut add = |kind: &str, n: i64| match counts.iter_mut().find(|(k, _)| k == kind) {
        Some((_, c)) => *c += n,
        None => counts.push((kind.to_string(), n)),
    };
    add("audio", audio);
    add("video", video);
    let mut parts = 0;
    if here.present() {
        for r in db::rows(
            st,
            "SELECT kind, COUNT(*) FROM resources WHERE media_id IS NULL AND parent_id IS NULL AND state != 'trashed' GROUP BY kind \
             ORDER BY kind",
            &[],
        )? {
            add(
                &r.first().map(Py::to_str).unwrap_or_default(),
                r.get(1).and_then(db::i).unwrap_or(0),
            );
        }
        parts = db::i(&db::scalar(
            st,
            "SELECT COUNT(*) FROM resources WHERE parent_id IS NOT NULL",
            &[],
        )?)
        .unwrap_or(0);
    }
    let mut ext = Dict::new();
    db::set(
        &mut ext,
        "version",
        int(here.version.min(i64::from(u32::MAX))),
    );
    db::set(&mut ext, "latest", int(schema::SCHEMA.latest()));
    db::set(&mut ext, "fts", Py::Bool(here.fts));
    let mut out = Dict::new();
    db::set(
        &mut out,
        "kinds",
        Py::List(
            counts
                .into_iter()
                .map(|(k, n)| {
                    let mut d = Dict::new();
                    db::set(&mut d, "kind", s(k));
                    db::set(&mut d, "count", int(n));
                    Py::Dict(d)
                })
                .collect(),
        ),
    );
    db::set(&mut out, "parts", int(parts));
    db::set(&mut out, "extension", Py::Dict(ext));
    Ok(Py::Dict(out))
}

/// A reference resolved: the resource's id (None for a recording without its link), and the recording's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Found {
    pub resource_id: Option<i64>,
    pub media_id: Option<i64>,
}

/// What a reference names; KeyError when nothing.
pub fn resolve(st: &Store, here: &Here, r: Ref) -> Result<Found> {
    match r {
        Ref::Media(mid) => {
            if db::one(st, "SELECT 1 FROM media WHERE id = ?", &[int(mid)])?.is_none() {
                return Err(key_error("no such recording"));
            }
            let rid = if here.present() {
                db::one(
                    st,
                    "SELECT id FROM resources WHERE media_id = ?",
                    &[int(mid)],
                )?
                .and_then(|row| db::i(db::at(&row, "id")))
            } else {
                None
            };
            Ok(Found {
                resource_id: rid,
                media_id: Some(mid),
            })
        }
        Ref::Resource(rid) => {
            if !here.present() {
                return Err(key_error("no such resource"));
            }
            let row = db::one(
                st,
                "SELECT media_id FROM resources WHERE id = ?",
                &[int(rid)],
            )?
            .ok_or_else(|| key_error("no such resource"))?;
            Ok(Found {
                resource_id: Some(rid),
                media_id: db::i(db::at(&row, "media_id")),
            })
        }
    }
}

/// `GET /api/resources/{id}`: one resource with its facts, what's derived from it (counts by kind), its parts and
/// text (counts) and the collections it's in.
pub fn get(st: &Store, r: Ref) -> Result<Py> {
    let here = schema::here(st)?;
    let found = resolve(st, &here, r)?;
    let mut d = match found.media_id {
        Some(mid) => {
            let row = db::one(
                st,
                &format!("{} WHERE m.id = ?", media_select(&here)),
                &[int(mid)],
            )?
            .ok_or_else(|| key_error("no such recording"))?;
            let mut d = media_row(&row);
            let either = |a: &str, b: &str| match db::at(&row, a) {
                Py::None => db::at(&row, b).clone(),
                v => v.clone(),
            };
            db::set(
                &mut d,
                "description",
                either("mdescription", "rdescription"),
            );
            db::set(&mut d, "duration", either("mduration", "rduration"));
            db::set(
                &mut d,
                "has_video",
                Py::Bool(db::i(db::at(&row, "has_video")) == Some(1)),
            );
            db::set(&mut d, "mtime_ns", db::at(&row, "mtime_ns").clone());
            for k in [
                "url",
                "author",
                "lat",
                "lon",
                "width",
                "height",
                "pages",
                "items",
                "digest",
                "error",
                "watch_path",
            ] {
                db::set(&mut d, k, db::at(&row, k).clone());
            }
            db::set(&mut d, "updated", db::at(&row, "rupdated").clone());
            d
        }
        None => {
            let rid = found.resource_id.unwrap_or(0);
            let row = db::one(
                st,
                &format!(
                    "SELECT {RESOURCE_COLUMNS}, r.url, r.description, r.author, r.lat, r.lon, r.width, \
                     r.height, r.duration, r.pages, r.items, r.digest, r.mtime_ns, r.error, r.watch_path, r.updated, \
                     {} FROM resources r WHERE r.id = ?",
                    translations_col(&here)
                ),
                &[int(rid)],
            )?
            .ok_or_else(|| key_error("no such resource"))?;
            let mut d = resource_row(&row);
            for k in [
                "description",
                "duration",
                "mtime_ns",
                "url",
                "author",
                "lat",
                "lon",
                "width",
                "height",
                "pages",
                "items",
                "digest",
                "error",
                "watch_path",
                "updated",
            ] {
                db::set(&mut d, k, db::at(&row, k).clone());
            }
            d
        }
    };
    let name = language_name(db::at(&d, "language"));
    db::set(&mut d, "language_name", name);
    let rid = found.resource_id;
    let facts = match rid {
        Some(rid) => crate::model::facts(st, rid)?,
        None => Vec::new(),
    };
    db::set(&mut d, "facts", Py::List(facts));
    let mut derived = Dict::new();
    if let Some(rid) = rid {
        for row in db::rows(
            st,
            "SELECT kind, COUNT(*) FROM derivatives WHERE resource_id = ? GROUP BY kind ORDER BY kind",
            &[int(rid)],
        )? {
            derived.insert(
                row.first().cloned().unwrap_or(Py::None),
                row.get(1).cloned().unwrap_or(Py::None),
            );
        }
    }
    db::set(&mut d, "derivatives", Py::Dict(derived));
    let count = |sql: &str, id: i64| -> Result<i64> {
        Ok(db::i(&db::scalar(st, sql, &[int(id)])?).unwrap_or(0))
    };
    let parts = match rid {
        Some(rid) => count("SELECT COUNT(*) FROM resources WHERE parent_id = ?", rid)?,
        None => 0,
    };
    db::set(&mut d, "parts", int(parts));
    let texts = match rid {
        Some(rid) if here.has(2) => count(
            "SELECT COUNT(*) FROM resource_text WHERE resource_id = ?",
            rid,
        )?,
        _ => 0,
    };
    db::set(&mut d, "texts", int(texts));
    let collections: Vec<Py> = match (found.media_id, rid) {
        (Some(mid), _) => db::rows(
            st,
            "SELECT collection_id FROM collection_members WHERE media_id = ? ORDER BY collection_id",
            &[int(mid)],
        )?,
        (None, Some(rid)) if here.has(4) => db::rows(
            st,
            "SELECT collection_id FROM collection_resources WHERE resource_id = ? AND how != 'excluded' \
             ORDER BY collection_id",
            &[int(rid)],
        )?,
        _ => Vec::new(),
    }
    .into_iter()
    .filter_map(|r| r.into_iter().next())
    .collect();
    db::set(&mut d, "collections", Py::List(collections));
    Ok(Py::Dict(d))
}

/// Stored JSON read back: an object or a list as itself, anything else as the text it is.
fn stored(v: &Py) -> Py {
    match v {
        Py::Str(t) => match pycompat::json_loads(t) {
            Ok(j @ (Py::Dict(_) | Py::List(_))) => j,
            _ => v.clone(),
        },
        other => other.clone(),
    }
}

/// `GET /api/resources/{id}/derivatives`: a page of what's derived from a resource (`kind`: only these, commas
/// between them), by kind, then time, then page.
pub fn derivatives(st: &Store, r: Ref, kind: Option<&str>, offset: i64, limit: i64) -> Result<Py> {
    let here = schema::here(st)?;
    let found = resolve(st, &here, r)?;
    let limit = limit.clamp(1, MAX_LIMIT);
    let offset = offset.max(0);
    let (mut items, mut total) = (Vec::new(), 0);
    if let Some(rid) = found.resource_id {
        let mut params = vec![int(rid)];
        let narrow = match kind {
            Some(k) => {
                let kinds: Vec<Py> = k.split(',').map(|k| s(k.trim())).collect();
                let marks = db::marks(kinds.len());
                params.extend(kinds);
                format!(" AND kind IN ({marks})")
            }
            None => String::new(),
        };
        total = db::i(&db::scalar(
            st,
            &format!("SELECT COUNT(*) FROM derivatives WHERE resource_id = ?{narrow}"),
            &params,
        )?)
        .unwrap_or(0);
        params.push(int(limit));
        params.push(int(offset));
        for row in db::all(
            st,
            &format!(
                "SELECT id, kind, key, producer, t0, t1, page, box, mime, file, size, digest, data, parent_id, memo, \
                 created FROM derivatives WHERE resource_id = ?{narrow} ORDER BY kind, t0, page, id LIMIT ? OFFSET ?"
            ),
            &params,
        )? {
            let mut d = Dict::new();
            for (k, v) in row.iter() {
                let v = match k.to_str().as_str() {
                    "box" | "data" => stored(v),
                    _ => v.clone(),
                };
                d.insert(k.clone(), v);
            }
            let url = match db::at(&row, "file") {
                Py::None => Py::None,
                _ => s(format!(
                    "/api/resources/{r}/derivatives/{}/file",
                    db::at(&row, "id").to_str()
                )),
            };
            db::set(&mut d, "url", url);
            items.push(Py::Dict(d));
        }
    }
    let mut out = Dict::new();
    db::set(&mut out, "resource", s(r.to_string()));
    db::set(&mut out, "derivatives", Py::List(items));
    db::set(&mut out, "total", int(total));
    db::set(&mut out, "offset", int(offset));
    db::set(&mut out, "limit", int(limit));
    Ok(Py::Dict(out))
}

/// A keyframe as `frames` lists it: its time, its file's URL, and who was speaking then (the line's speaker label, the
/// voice it is linked to, and the line), from the recording's transcript.
fn frame_row(row: &Dict, r: &str) -> Py {
    let mut d = Dict::new();
    for k in ["id", "key", "t0", "size"] {
        db::set(&mut d, k, db::at(row, k).clone());
    }
    db::set(&mut d, "data", stored(db::at(row, "data")));
    db::set(
        &mut d,
        "url",
        s(format!(
            "/api/resources/{r}/derivatives/{}/file",
            db::at(row, "id").to_str()
        )),
    );
    for k in [
        "speaker", "person", "voice_id", "line", "line_t0", "line_t1", "text",
    ] {
        db::set(&mut d, k, db::at(row, k).clone());
    }
    Py::Dict(d)
}

/// The line spoken at a keyframe's time: segments of the recording that hold it, the one that started last; its
/// speaker's voice (a person) when the speaker is linked to one.
const SPOKEN: &str = "LEFT JOIN segments g ON g.id = (SELECT g2.id FROM segments g2 WHERE g2.media_id = r.media_id \
     AND g2.t0 <= d.t0 AND d.t0 < g2.t1 ORDER BY g2.t0 DESC LIMIT 1) \
     LEFT JOIN speakers sp ON sp.media_id = r.media_id AND sp.label = g.speaker \
     LEFT JOIN voices v ON v.id = sp.voice_id";

const FRAME_COLUMNS: &str = "d.id, d.key, d.t0, d.size, d.data, r.id AS rid, r.media_id, g.speaker AS speaker, \
     v.name AS person, v.id AS voice_id, g.text AS line, g.t0 AS line_t0, g.t1 AS line_t1, \
     (SELECT group_concat(t.text, char(10)) FROM derivatives o JOIN resource_text t ON t.derivative_id = o.id \
      WHERE o.parent_id = d.id AND o.kind = 'ocr' AND t.kind = 'ocr') AS text";

/// `GET /api/resources/{id}/frames`: a video's keyframes in time order, each with who was speaking when it was on
/// screen (read from the transcript now, so a voice named later shows on every frame) and the text read on it
/// (`text`: `image.ocr`'s lines, null when none).
pub fn frames(st: &Store, r: Ref, offset: i64, limit: i64) -> Result<Py> {
    let here = schema::here(st)?;
    let found = resolve(st, &here, r)?;
    let limit = limit.clamp(1, MAX_LIMIT);
    let offset = offset.max(0);
    let (mut items, mut total) = (Vec::new(), 0);
    if let Some(rid) = found.resource_id {
        total = db::i(&db::scalar(
            st,
            "SELECT COUNT(*) FROM derivatives WHERE resource_id = ? AND kind = 'keyframe'",
            &[int(rid)],
        )?)
        .unwrap_or(0);
        for row in db::all(
            st,
            &format!(
                "SELECT {FRAME_COLUMNS} FROM derivatives d JOIN resources r ON r.id = d.resource_id {SPOKEN} \
                 WHERE d.resource_id = ? AND d.kind = 'keyframe' ORDER BY d.t0, d.id LIMIT ? OFFSET ?"
            ),
            &[int(rid), int(limit), int(offset)],
        )? {
            items.push(frame_row(&row, &r.to_string()));
        }
    }
    let mut out = Dict::new();
    db::set(&mut out, "resource", s(r.to_string()));
    db::set(&mut out, "frames", Py::List(items));
    db::set(&mut out, "total", int(total));
    db::set(&mut out, "offset", int(offset));
    db::set(&mut out, "limit", int(limit));
    Ok(Py::Dict(out))
}

/// `GET /api/resources/frames?person=<name>`: keyframes from every video taken while this person (a voice, by name)
/// was speaking, newest recording first: what was on screen when they spoke.
pub fn person_frames(st: &Store, person: &str, offset: i64, limit: i64) -> Result<Py> {
    let person = person.trim();
    if person.is_empty() {
        return Err(value_error("person: a voice's name"));
    }
    let voice = db::one(
        st,
        "SELECT id, name FROM voices WHERE name = ? COLLATE NOCASE",
        &[s(person)],
    )?
    .ok_or_else(|| key_error(format!("no voice named {}", pycompat::str_repr(person))))?;
    let vid = db::i(db::at(&voice, "id")).unwrap_or(0);
    let limit = limit.clamp(1, MAX_LIMIT);
    let offset = offset.max(0);
    let here = schema::here(st)?;
    let mut items = Vec::new();
    if here.present() {
        for row in db::all(
            st,
            &format!(
                "SELECT {FRAME_COLUMNS}, m.name AS recording FROM derivatives d JOIN resources r ON r.id = d.resource_id \
                 JOIN media m ON m.id = r.media_id {SPOKEN} \
                 WHERE d.kind = 'keyframe' AND v.id = ? ORDER BY r.media_id DESC, d.t0 LIMIT ? OFFSET ?"
            ),
            &[int(vid), int(limit), int(offset)],
        )? {
            let rf = format!("m{}", db::at(&row, "media_id").to_str());
            let mut f = frame_row(&row, &rf);
            if let Py::Dict(d) = &mut f {
                db::set(d, "recording", s(rf));
                db::set(d, "recording_name", db::at(&row, "recording").clone());
            }
            items.push(f);
        }
    }
    let mut out = Dict::new();
    db::set(&mut out, "person", db::at(&voice, "name").clone());
    db::set(&mut out, "voice_id", int(vid));
    db::set(&mut out, "frames", Py::List(items));
    db::set(&mut out, "offset", int(offset));
    db::set(&mut out, "limit", int(limit));
    Ok(Py::Dict(out))
}

/// `GET /api/resources/{id}/derivatives/{did}/file`: the derivative's file in the derived store, and its type.
/// A file moved to the default store to keep local storage within its limit is let through when `back` says it can
/// be had from there (the caller streams it).
pub fn derivative_file(
    st: &Store,
    store: &DerivedStore,
    r: Ref,
    did: i64,
    back: &dyn Fn(&std::path::Path) -> Result<bool>,
) -> Result<(PathBuf, Option<String>)> {
    let here = schema::here(st)?;
    let found = resolve(st, &here, r)?;
    let Some(rid) = found.resource_id else {
        return Err(key_error("no such derivative"));
    };
    let row = db::one(
        st,
        "SELECT file, mime FROM derivatives WHERE id = ? AND resource_id = ?",
        &[int(did), int(rid)],
    )?
    .ok_or_else(|| key_error("no such derivative"))?;
    let Py::Str(file) = db::at(&row, "file") else {
        return Err(key_error("that derivative has no file: its data is inline"));
    };
    let path = store.path_of(file)?;
    if !path.is_file() && !back(&path)? {
        return Err(key_error("its file is gone from the derived store"));
    }
    fusion_reads::budget::touch(&path);
    let mime = match db::at(&row, "mime") {
        Py::Str(m) if !m.is_empty() => Some(m.clone()),
        _ => None,
    };
    Ok((path, mime))
}

/// What the page of a recording makes from it when asked (ADR-166): these can be deleted again, for the space they
/// take; what Fusion worked out about a file (its keyframes, its text) can't be taken away one by one.
pub const COPIES: [&str; 10] = [
    "call",
    "converted",
    "cut",
    "enlarged",
    "part",
    "redacted",
    "restored",
    "sound",
    "spotlight",
    "subtitled",
];

/// `DELETE /api/resources/{id}/derivatives/{did}`: a copy made from a recording deleted, its file with it (and the
/// subtitle file written beside a subtitled one). Asked for again, it is made again.
pub fn delete_copy(st: &Store, store: &DerivedStore, r: Ref, did: i64) -> Result<Py> {
    let gone = || key_error("no such copy");
    let rid = resolve(st, &schema::here(st)?, r)?
        .resource_id
        .ok_or_else(gone)?;
    let row = db::one(
        st,
        "SELECT kind, file, memo FROM derivatives WHERE id = ? AND resource_id = ?",
        &[int(did), int(rid)],
    )?
    .ok_or_else(gone)?;
    let kind = db::at(&row, "kind").to_str();
    if !COPIES.contains(&kind.as_str()) {
        return Err(PyError::new(
            "ValueError",
            "only a copy made from this file can be deleted here",
        ));
    }
    let mut rows = vec![(did, db::at(&row, "file").clone())];
    if kind == "subtitled" {
        for d in db::all(
            st,
            "SELECT id, file FROM derivatives WHERE resource_id = ? AND kind = 'subtitles' AND memo = ?",
            &[int(rid), db::at(&row, "memo").clone()],
        )? {
            rows.push((
                db::i(db::at(&d, "id")).unwrap_or(0),
                db::at(&d, "file").clone(),
            ));
        }
    }
    // the rows first, committed (an open transaction would hold up every run); then the files no row names any more
    crate::model::in_txn(st, |db| {
        for (id, _) in &rows {
            db.execute("DELETE FROM derivatives WHERE id = ?", &[int(*id)])?;
        }
        Ok(())
    })?;
    let mut bytes = 0;
    for (_, file) in rows {
        // a file another row still names (the same video in the library twice) stays
        let Py::Str(file) = &file else { continue };
        let named = db::one(
            st,
            "SELECT id FROM derivatives WHERE file = ? LIMIT 1",
            &[s(file.clone())],
        )?;
        if named.is_none() {
            let path = store.path_of(file)?;
            bytes += path.metadata().map_or(0, |m| m.len());
            // (already gone: that's what was asked for; a folder with something still in it stays)
            let _ = std::fs::remove_file(&path);
            if let Some(d) = path.parent() {
                let _ = std::fs::remove_dir(d);
            }
        }
    }
    let mut out = Dict::new();
    db::set(&mut out, "deleted", int(did));
    db::set(&mut out, "bytes", int(i64::try_from(bytes).unwrap_or(0)));
    Ok(Py::Dict(out))
}

/// `GET /api/resources/{id}/parts`: a page of a resource's parts, in the order they were found.
pub fn parts(st: &Store, r: Ref, offset: i64, limit: i64) -> Result<Py> {
    let here = schema::here(st)?;
    let found = resolve(st, &here, r)?;
    let limit = limit.clamp(1, MAX_LIMIT);
    let offset = offset.max(0);
    let (mut items, mut total) = (Vec::new(), 0);
    if let Some(rid) = found.resource_id {
        total = db::i(&db::scalar(
            st,
            "SELECT COUNT(*) FROM resources WHERE parent_id = ?",
            &[int(rid)],
        )?)
        .unwrap_or(0);
        for row in db::all(
            st,
            &format!(
                "SELECT {RESOURCE_COLUMNS} FROM resources r WHERE r.parent_id = ? ORDER BY r.id LIMIT ? OFFSET ?"
            ),
            &[int(rid), int(limit), int(offset)],
        )? {
            items.push(Py::Dict(resource_row(&row)));
        }
    }
    let mut out = Dict::new();
    db::set(&mut out, "resource", s(r.to_string()));
    db::set(&mut out, "parts", Py::List(items));
    db::set(&mut out, "total", int(total));
    db::set(&mut out, "offset", int(offset));
    db::set(&mut out, "limit", int(limit));
    Ok(Py::Dict(out))
}

/// `%text%` for LIKE, its own `%`, `_` and `\` taken as themselves (with `ESCAPE '\'`).
fn like(text: &str) -> String {
    let mut out = String::from("%");
    for c in text.chars() {
        if matches!(c, '%' | '_' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('%');
    out
}

fn hit(row: &Dict, matched: &str) -> Py {
    let rid = db::i(db::at(row, "rid")).unwrap_or(0);
    let mid = db::i(db::at(row, "media_id"));
    let either = |a: &str, b: &str| match db::at(row, a) {
        Py::None => db::at(row, b).clone(),
        v => v.clone(),
    };
    let mut d = Dict::new();
    let r = match mid {
        Some(m) => Ref::Media(m),
        None => Ref::Resource(rid),
    };
    db::set(&mut d, "ref", s(r.to_string()));
    db::set(&mut d, "resource_id", int(rid));
    db::set(&mut d, "media_id", mid.map_or(Py::None, int));
    db::set(&mut d, "kind", db::at(row, "kind").clone());
    db::set(&mut d, "name", either("mname", "name"));
    db::set(&mut d, "title", either("mtitle", "title"));
    db::set(&mut d, "path", either("mpath", "path"));
    db::set(&mut d, "match", s(matched));
    let language = match db::at(row, "language") {
        Py::Str(l) => fusion_reads::lang::tag(l).map_or(Py::None, s),
        _ => Py::None,
    };
    db::set(&mut d, "language", language);
    for k in ["text_id", "text_kind", "t0", "page", "snippet", "score"] {
        db::set(&mut d, k, db::at(row, k).clone());
    }
    Py::Dict(d)
}

/// `GET /api/resources/search`: text found in resources (OCR, captions, pages, mail; through the full-text index,
/// else LIKE), then resources of their own by name, title, description or author. Recordings' transcripts are
/// `/api/search`'s: a recording comes here only for text found in it (a video's frames).
pub fn search(st: &Store, q: &str, kinds: &[Kind], limit: i64) -> Result<Py> {
    search_in(st, q, kinds, &[], limit)
}

/// [`search`] narrowed to resources in these languages (BCP-47 ranges; ADR-121).
pub fn search_in(
    st: &Store,
    q: &str,
    kinds: &[Kind],
    languages: &[String],
    limit: i64,
) -> Result<Py> {
    let q = q.trim();
    if q.is_empty() {
        return Err(value_error("give the words to look for (q)"));
    }
    let limit = limit.clamp(1, MAX_LIMIT);
    let here = schema::here(st)?;
    let kinds: Vec<&str> = kinds.iter().map(|k| k.as_str()).collect();
    let mut hits = Vec::new();
    const TEXT_HIT: &str = "t.id AS text_id, t.kind AS text_kind, t.t0, t.page, t.resource_id AS rid, r.media_id, r.kind, \
        r.name, r.title, r.path, r.language, m.name AS mname, m.title AS mtitle, m.path AS mpath";
    if here.has(2) {
        let mut params = Vec::new();
        let sql = if here.fts {
            params.push(s(fusion_catalogue::store::fts_query(q)));
            let kind_sql = one_of("r.kind", &kinds, &mut params);
            let lang_sql = language_sql("r.language", languages, &mut params);
            format!(
                "SELECT {TEXT_HIT}, snippet(resource_fts, 0, '[', ']', '…', 12) AS snippet, \
                 bm25(resource_fts) AS score FROM resource_fts JOIN resource_text t ON t.id = resource_fts.rowid \
                 JOIN resources r ON r.id = t.resource_id LEFT JOIN media m ON m.id = r.media_id \
                 WHERE resource_fts MATCH ? AND r.state != 'trashed' AND {kind_sql} AND {lang_sql} ORDER BY score LIMIT ?"
            )
        } else {
            params.push(s(like(q)));
            let kind_sql = one_of("r.kind", &kinds, &mut params);
            let lang_sql = language_sql("r.language", languages, &mut params);
            format!(
                "SELECT {TEXT_HIT}, substr(t.text, 1, 200) AS snippet, 0 AS score FROM resource_text t \
                 JOIN resources r ON r.id = t.resource_id LEFT JOIN media m ON m.id = r.media_id \
                 WHERE t.text LIKE ? ESCAPE '\\' AND r.state != 'trashed' AND {kind_sql} AND {lang_sql} ORDER BY t.id LIMIT ?"
            )
        };
        params.push(int(limit));
        let rows = match db::all(st, &sql, &params) {
            Ok(rows) => rows,
            // (FTS5's own syntax, given as typed: "unterminated string", "fts5: syntax error near …")
            Err(e)
                if here.fts
                    && e.kind == "sqlite3.OperationalError"
                    && !fusion_catalogue::store::is_busy(&e.message)
                    && !fusion_catalogue::dbcare::is_corrupt(&e) =>
            {
                return Err(value_error(format!(
                    "the search's words can't be read: {}",
                    e.message
                )));
            }
            Err(e) => return Err(e),
        };
        hits.extend(rows.iter().map(|r| hit(r, "text")));
    }
    if here.present() && (hits.len() as i64) < limit {
        let mut params = Vec::new();
        let pattern = like(q);
        for _ in 0..4 {
            params.push(s(pattern.clone()));
        }
        let kind_sql = one_of("r.kind", &kinds, &mut params);
        let lang_sql = language_sql("r.language", languages, &mut params);
        params.push(int(limit - hits.len() as i64));
        let rows = db::all(
            st,
            &format!(
                "SELECT r.id AS rid, r.media_id, r.kind, r.name, r.title, r.path, r.language, NULL AS mname, NULL AS mtitle, \
                 NULL AS mpath, NULL AS text_id, NULL AS text_kind, NULL AS t0, NULL AS page, NULL AS snippet, \
                 0 AS score FROM resources r WHERE r.media_id IS NULL AND r.state != 'trashed' AND (r.name LIKE ? ESCAPE '\\' OR \
                 r.title LIKE ? ESCAPE '\\' OR r.description LIKE ? ESCAPE '\\' OR r.author LIKE ? ESCAPE '\\') \
                 AND {kind_sql} AND {lang_sql} ORDER BY r.dated DESC, r.id DESC LIMIT ?"
            ),
            &params,
        )?;
        hits.extend(rows.iter().map(|r| hit(r, "name")));
    }
    let mut out = Dict::new();
    db::set(&mut out, "query", s(q));
    db::set(&mut out, "fts", Py::Bool(here.fts));
    db::set(&mut out, "hits", Py::List(hits));
    Ok(Py::Dict(out))
}

/// `GET /api/resources/collections/{id}`: the collection's members that aren't recordings (its recordings are the
/// collection's own routes': counted here), or those excluded from it.
pub fn members(st: &Store, cid: i64, excluded: bool, offset: i64, limit: i64) -> Result<Py> {
    let here = schema::here(st)?;
    let head = db::one(
        st,
        "SELECT id, name FROM collections WHERE id = ?",
        &[int(cid)],
    )?
    .ok_or_else(|| PyError::new("LookupError", format!("no collection {cid}")))?;
    let limit = limit.clamp(1, MAX_LIMIT);
    let offset = offset.max(0);
    let recordings = db::i(&db::scalar(
        st,
        "SELECT COUNT(*) FROM collection_members WHERE collection_id = ?",
        &[int(cid)],
    )?)
    .unwrap_or(0);
    let (mut items, mut total) = (Vec::new(), 0);
    if here.has(4) {
        let which = if excluded {
            "c.how = 'excluded'"
        } else {
            "c.how != 'excluded'"
        };
        let which = format!(
            "{which} AND c.resource_id NOT IN (SELECT id FROM resources WHERE state = 'trashed')"
        );
        total = db::i(&db::scalar(
            st,
            &format!(
                "SELECT COUNT(*) FROM collection_resources c WHERE c.collection_id = ? AND {which}"
            ),
            &[int(cid)],
        )?)
        .unwrap_or(0);
        for row in db::all(
            st,
            &format!(
                "SELECT {RESOURCE_COLUMNS}, c.how, c.at FROM collection_resources c JOIN resources r \
                 ON r.id = c.resource_id WHERE c.collection_id = ? AND {which} ORDER BY c.at DESC, r.id DESC \
                 LIMIT ? OFFSET ?"
            ),
            &[int(cid), int(limit), int(offset)],
        )? {
            let mut d = resource_row(&row);
            db::set(&mut d, "how", db::at(&row, "how").clone());
            db::set(&mut d, "at", db::at(&row, "at").clone());
            items.push(Py::Dict(d));
        }
    }
    let mut out = Dict::new();
    db::set(&mut out, "collection", Py::Dict(head));
    db::set(&mut out, "recordings", int(recordings));
    db::set(&mut out, "resources", Py::List(items));
    db::set(&mut out, "total", int(total));
    db::set(&mut out, "excluded", Py::Bool(excluded));
    db::set(&mut out, "offset", int(offset));
    db::set(&mut out, "limit", int(limit));
    Ok(Py::Dict(out))
}

/// `POST /api/resources/collect`: resources added to a collection, removed, excluded or let back in. Recordings go
/// through the collection's own items (rules, members, the Ask scope and its revision are recordings' only); the
/// others through `collection_resources`.
pub fn collect(st: &Store, cid: i64, action: &str, refs: &[Ref]) -> Result<Py> {
    if !["add", "remove", "exclude", "include"].contains(&action) {
        return Err(value_error("action: add, remove, exclude or include"));
    }
    if db::one(st, "SELECT 1 FROM collections WHERE id = ?", &[int(cid)])?.is_none() {
        return Err(PyError::new("LookupError", format!("no collection {cid}")));
    }
    let here = schema::here(st)?;
    let (mut recordings, mut others) = (Vec::new(), Vec::new());
    for r in refs {
        let found = resolve(st, &here, *r)?;
        match (found.media_id, found.resource_id) {
            (Some(mid), _) => {
                if !recordings.contains(&mid) {
                    recordings.push(mid);
                }
            }
            (None, Some(rid)) => {
                if !others.contains(&rid) {
                    others.push(rid);
                }
            }
            (None, None) => {}
        }
    }
    let mut out = Dict::new();
    let recorded = if recordings.is_empty() {
        Py::None
    } else {
        let none: [i64; 0] = [];
        let pick = |k: &str| {
            if action == k {
                &recordings[..]
            } else {
                &none[..]
            }
        };
        fusion_reads::collect::set_items(
            st,
            cid,
            pick("add"),
            pick("remove"),
            pick("exclude"),
            pick("include"),
        )?
    };
    db::set(&mut out, "recordings", recorded);
    let (mut added, mut removed, mut excluded, mut included) = (0, 0, 0, 0);
    if !others.is_empty() {
        schema::ensure(st)?;
        let now = Py::Float(fusion_catalogue::clock::time());
        for rid in &others {
            let at = [int(cid), int(*rid)];
            match action {
                "add" => {
                    db::exec(
                        st,
                        "INSERT INTO collection_resources(collection_id, resource_id, how, at) VALUES (?, ?, 'added', ?) \
                         ON CONFLICT(collection_id, resource_id) DO UPDATE SET how = 'added', at = excluded.at",
                        &[at[0].clone(), at[1].clone(), now.clone()],
                    )?;
                    added += 1;
                }
                "remove" => {
                    // (one a flow or a rule added is kept out, so that doesn't bring it back)
                    db::exec(
                        st,
                        "DELETE FROM collection_resources WHERE collection_id = ? AND resource_id = ? AND how = 'added'",
                        &at,
                    )?;
                    db::exec(
                        st,
                        "UPDATE collection_resources SET how = 'excluded', at = ? WHERE collection_id = ? AND \
                         resource_id = ? AND (how LIKE 'flow:%' OR how = 'rule')",
                        &[now.clone(), at[0].clone(), at[1].clone()],
                    )?;
                    removed += 1;
                }
                "exclude" => {
                    db::exec(
                        st,
                        "INSERT INTO collection_resources(collection_id, resource_id, how, at) VALUES (?, ?, 'excluded', ?) \
                         ON CONFLICT(collection_id, resource_id) DO UPDATE SET how = 'excluded', at = excluded.at",
                        &[at[0].clone(), at[1].clone(), now.clone()],
                    )?;
                    excluded += 1;
                }
                _ => {
                    db::exec(
                        st,
                        "DELETE FROM collection_resources WHERE collection_id = ? AND resource_id = ? AND how = 'excluded'",
                        &at,
                    )?;
                    included += 1;
                }
            }
        }
        db::commit(st)?;
    }
    let mut res = Dict::new();
    db::set(&mut res, "added", int(added));
    db::set(&mut res, "removed", int(removed));
    db::set(&mut res, "excluded", int(excluded));
    db::set(&mut res, "included", int(included));
    db::set(&mut out, "resources", Py::Dict(res));
    Ok(Py::Dict(out))
}
