//! What a resource is (ADR-025; research/fusion-plan-2026-12-02.md §3), and the writers: a recording's link, a
//! resource of its own, a part, facts (and the canonical columns they decide), a derivative, text. Each writer brings
//! the extension up to date first ([`crate::schema::ensure`]) and commits what it wrote.

use fusion_catalogue::Store;
use fusion_catalogue::clock;
use fusion_catalogue::sql::Row;
use fusion_catalogue::store::Db;
use fusion_config::{PyError, Result};
use fusion_reads::db;
use pycompat::{Dict, Py};

use crate::schema;

fn s(x: impl Into<String>) -> Py {
    Py::Str(x.into())
}

fn int(i: i64) -> Py {
    Py::Int(i.into())
}

fn opt_s(x: Option<&str>) -> Py {
    x.map_or(Py::None, s)
}

fn opt_i(x: Option<i64>) -> Py {
    x.map_or(Py::None, int)
}

fn opt_f(x: Option<f64>) -> Py {
    x.map_or(Py::None, Py::Float)
}

/// A value as the catalogue keeps JSON (facts, derivatives' data and boxes): keys sorted, `,` and `:` with no spaces,
/// non-ASCII kept (Python's `json.dumps(v, sort_keys=True, separators=(",", ":"), ensure_ascii=False)`). A storage
/// form only: memo keys are fusion-flow's ([`crate::memo`]).
pub fn json_text(v: &Py) -> Result<String> {
    pycompat::json_dumps_opts(
        v,
        &pycompat::JsonOpts {
            ensure_ascii: false,
            separators: Some((",", ":")),
            sort_keys: true,
            ..pycompat::JsonOpts::default()
        },
    )
    .map_err(|e| PyError::parse(&e, "TypeError"))
}

/// A JSON value as a Python value, plainly (no `$int`-style markers read).
pub fn py_of_json(v: &serde_json::Value) -> Py {
    match v {
        serde_json::Value::Null => Py::None,
        serde_json::Value::Bool(b) => Py::Bool(*b),
        serde_json::Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                Py::Int(i.into())
            } else if let Some(u) = n.as_u64() {
                Py::Int(u.into())
            } else {
                Py::Float(n.as_f64().unwrap_or(f64::NAN))
            }
        }
        serde_json::Value::String(s) => Py::Str(s.clone()),
        serde_json::Value::Array(items) => Py::List(items.iter().map(py_of_json).collect()),
        serde_json::Value::Object(map) => {
            let mut d = Dict::new();
            for (k, v) in map {
                d.insert(Py::Str(k.clone()), py_of_json(v));
            }
            Py::Dict(d)
        }
    }
}

/// `f` on the catalogue's connection, held for all of it, then committed; rolled back when it fails.
pub(crate) fn in_txn<T>(st: &Store, f: impl FnOnce(&mut Db) -> Result<T>) -> Result<T> {
    st.with(|db| match f(db) {
        Ok(out) => {
            db.commit()?;
            Ok(out)
        }
        Err(e) => {
            let _ = db.rollback();
            Err(e)
        }
    })
}

/// The first row's first value as a whole number.
fn first_i(row: Option<Row>) -> Option<i64> {
    row.and_then(|r| r.values.into_iter().next())
        .and_then(|v| fusion_catalogue::store::as_i64(&v))
}

/// What a resource is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Kind {
    Audio,
    Video,
    Image,
    Sequence,
    Document,
    Email,
    Mailbox,
    Webpage,
    Archive,
    Other,
}

impl Kind {
    pub const ALL: [Kind; 10] = [
        Kind::Audio,
        Kind::Video,
        Kind::Image,
        Kind::Sequence,
        Kind::Document,
        Kind::Email,
        Kind::Mailbox,
        Kind::Webpage,
        Kind::Archive,
        Kind::Other,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Audio => "audio",
            Kind::Video => "video",
            Kind::Image => "image",
            Kind::Sequence => "sequence",
            Kind::Document => "document",
            Kind::Email => "email",
            Kind::Mailbox => "mailbox",
            Kind::Webpage => "webpage",
            Kind::Archive => "archive",
            Kind::Other => "other",
        }
    }

    pub fn parse(text: &str) -> Option<Kind> {
        Kind::ALL.into_iter().find(|k| k.as_str() == text)
    }

    /// A recording's kind: video when it has a picture.
    pub fn of_media(has_video: bool) -> Kind {
        if has_video { Kind::Video } else { Kind::Audio }
    }
}

/// How a resource came to be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    Found,
    Part,
    Imported,
    Made,
}

impl Origin {
    pub const ALL: [Origin; 4] = [Origin::Found, Origin::Part, Origin::Imported, Origin::Made];

    pub fn as_str(self) -> &'static str {
        match self {
            Origin::Found => "found",
            Origin::Part => "part",
            Origin::Imported => "imported",
            Origin::Made => "made",
        }
    }

    pub fn parse(text: &str) -> Option<Origin> {
        Origin::ALL.into_iter().find(|o| o.as_str() == text)
    }
}

/// Where facts come from, best first: what the user said, what the file says of itself, a sidecar beside it, the
/// file system, what a step worked out, a model's guess.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Source {
    User,
    Embedded,
    Sidecar,
    Fs,
    Derived,
    Model,
}

impl Source {
    pub const ALL: [Source; 6] = [
        Source::User,
        Source::Embedded,
        Source::Sidecar,
        Source::Fs,
        Source::Derived,
        Source::Model,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Source::User => "user",
            Source::Embedded => "embedded",
            Source::Sidecar => "sidecar",
            Source::Fs => "fs",
            Source::Derived => "derived",
            Source::Model => "model",
        }
    }

    pub fn parse(text: &str) -> Option<Source> {
        Source::ALL.into_iter().find(|x| x.as_str() == text)
    }

    /// Its place in the precedence (0 first); a source this build doesn't know comes after all of them.
    pub fn rank_of(text: &str) -> usize {
        Source::ALL
            .iter()
            .position(|x| x.as_str() == text)
            .unwrap_or(Source::ALL.len())
    }
}

/// A resource as the API names it: `x<id>` (or the bare id) for a resource, `m<media id>` for a recording, whether
/// or not it has its link row yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Ref {
    Resource(i64),
    Media(i64),
}

impl Ref {
    pub fn parse(text: &str) -> Result<Ref> {
        let t = text.trim();
        let (media, digits) = match t.as_bytes().first() {
            Some(b'm') => (true, &t[1..]),
            Some(b'x') => (false, &t[1..]),
            _ => (false, t),
        };
        let id = (!digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
            .then(|| digits.parse::<i64>().ok())
            .flatten()
            .filter(|i| *i > 0);
        match id {
            Some(i) if media => Ok(Ref::Media(i)),
            Some(i) => Ok(Ref::Resource(i)),
            None => Err(PyError::new(
                "ValueError",
                format!(
                    "{} isn't a resource: x<id> (or the id) for a resource, m<id> for a recording",
                    pycompat::str_repr(text)
                ),
            )),
        }
    }

    /// From a JSON value: a number is a resource id, text as [`Ref::parse`] reads it.
    pub fn of_py(v: &Py) -> Result<Ref> {
        match v {
            Py::Int(_) => Ref::parse(&v.to_str()),
            Py::Str(t) => Ref::parse(t),
            other => Err(PyError::new(
                "ValueError",
                format!("{} isn't a resource", other.repr()),
            )),
        }
    }
}

impl std::fmt::Display for Ref {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Ref::Resource(i) => write!(f, "x{i}"),
            Ref::Media(i) => write!(f, "m{i}"),
        }
    }
}

/// 16 random hex digits: a resource's name outside the catalogue.
pub fn new_uid() -> String {
    let mut b = [0u8; 8];
    if getrandom::fill(&mut b).is_err() {
        b = fastrand::u64(..).to_le_bytes();
    }
    crate::memo::hex(&b)
}

fn key_error(message: impl Into<String>) -> PyError {
    PyError::new("KeyError", message)
}

/// The link row of a recording, if it has one.
pub fn link_of(st: &Store, media_id: i64) -> Result<Option<i64>> {
    if !schema::here(st)?.present() {
        return Ok(None);
    }
    Ok(db::one(
        st,
        "SELECT id FROM resources WHERE media_id = ?",
        &[int(media_id)],
    )?
    .and_then(|r| db::i(db::at(&r, "id"))))
}

/// `for_media`: the recording's resource, its link row made now if it has none (kind video or audio by its
/// picture, origin found).
pub fn for_media(st: &Store, media_id: i64) -> Result<i64> {
    schema::ensure(st)?;
    let Some(m) = db::one(
        st,
        "SELECT id, has_video, first_seen FROM media WHERE id = ?",
        &[int(media_id)],
    )?
    else {
        return Err(key_error(format!("no recording m{media_id}")));
    };
    let kind = Kind::of_media(db::i(db::at(&m, "has_video")) == Some(1));
    let now = clock::time();
    let seen = match db::at(&m, "first_seen") {
        Py::None => Py::Float(now),
        v => v.clone(),
    };
    for _ in 0..3 {
        if let Some(id) = link_of(st, media_id)? {
            return Ok(id);
        }
        // a file catalogued before it was transcribed (ADR-060: not transcribed then, or no speech model yet) is
        // the same resource: linked to its recording rather than made twice
        let adopted = db::exec(
            st,
            "UPDATE resources SET media_id = ?, kind = ?, updated = ? WHERE id = (SELECT r.id FROM resources r \
             JOIN media m ON m.path = r.path WHERE m.id = ? AND r.media_id IS NULL AND r.origin IN ('found', 'imported') \
             AND r.parent_id IS NULL LIMIT 1)",
            &[
                int(media_id),
                s(kind.as_str()),
                Py::Float(now),
                int(media_id),
            ],
        )?;
        if adopted.rowcount > 0 {
            db::commit(st)?;
            continue;
        }
        db::exec(
            st,
            "INSERT OR IGNORE INTO resources(uid, kind, origin, media_id, first_seen, updated) \
             VALUES (?, ?, 'found', ?, ?, ?)",
            &[
                s(new_uid()),
                s(kind.as_str()),
                int(media_id),
                seen.clone(),
                Py::Float(now),
            ],
        )?;
        db::commit(st)?;
    }
    link_of(st, media_id)?
        .ok_or_else(|| PyError::new("RuntimeError", format!("m{media_id}: no link row made")))
}

/// [`for_media`] for many recordings at once, in one transaction: (media id, resource id) for each that is still there,
/// in the order given (the engine pages recordings in by the hundred).
pub fn for_media_many(st: &Store, media_ids: &[i64]) -> Result<Vec<(i64, i64)>> {
    if media_ids.is_empty() {
        return Ok(Vec::new());
    }
    schema::ensure(st)?;
    let now = clock::time();
    in_txn(st, |db| {
        let mut out = Vec::with_capacity(media_ids.len());
        for part in media_ids.chunks(500) {
            let marks = db::marks(part.len());
            let ids = db::ints(part);
            let media = db.all(
                &format!("SELECT id, has_video, first_seen FROM media WHERE id IN ({marks})"),
                &ids,
            )?;
            for m in &media {
                let mid = m
                    .values
                    .first()
                    .and_then(fusion_catalogue::store::as_i64)
                    .unwrap_or(0);
                let video = m.values.get(1).and_then(fusion_catalogue::store::as_i64) == Some(1);
                let seen = match m.values.get(2) {
                    None | Some(Py::None) => Py::Float(now),
                    Some(v) => v.clone(),
                };
                // (a file catalogued before it was transcribed is the same resource: linked, ADR-060)
                db.execute(
                    "UPDATE resources SET media_id = ?, kind = ?, updated = ? WHERE id = (SELECT r.id FROM resources \
                     r JOIN media m ON m.path = r.path WHERE m.id = ? AND r.media_id IS NULL AND r.origin IN ('found', 'imported') \
                     AND r.parent_id IS NULL LIMIT 1) AND NOT EXISTS (SELECT 1 FROM resources WHERE media_id = ?)",
                    &[int(mid), s(Kind::of_media(video).as_str()), Py::Float(now), int(mid), int(mid)],
                )?;
                db.execute(
                    "INSERT OR IGNORE INTO resources(uid, kind, origin, media_id, first_seen, updated) \
                     VALUES (?, ?, 'found', ?, ?, ?)",
                    &[s(new_uid()), s(Kind::of_media(video).as_str()), int(mid), seen, Py::Float(now)],
                )?;
            }
            let linked: std::collections::HashMap<i64, i64> = db
                .all(
                    &format!("SELECT media_id, id FROM resources WHERE media_id IN ({marks})"),
                    &ids,
                )?
                .into_iter()
                .filter_map(|r| {
                    let mut v = r.values.into_iter();
                    let mid = v.next().and_then(|x| fusion_catalogue::store::as_i64(&x))?;
                    let rid = v.next().and_then(|x| fusion_catalogue::store::as_i64(&x))?;
                    Some((mid, rid))
                })
                .collect();
            out.extend(part.iter().filter_map(|m| linked.get(m).map(|r| (*m, *r))));
        }
        Ok(out)
    })
}

/// A resource of its own (not a recording, not a part).
#[derive(Debug, Clone, PartialEq)]
pub struct NewResource {
    pub kind: Kind,
    pub origin: Origin,
    /// Its file (unique): a resource with a path is found again by it.
    pub path: Option<String>,
    pub url: Option<String>,
    pub name: Option<String>,
    pub ext: Option<String>,
    pub mime: Option<String>,
    pub size: Option<i64>,
    pub mtime_ns: Option<i64>,
    pub digest: Option<String>,
    pub content_key: Option<String>,
    pub watch_path: Option<String>,
}

impl NewResource {
    pub fn new(kind: Kind, origin: Origin) -> NewResource {
        NewResource {
            kind,
            origin,
            path: None,
            url: None,
            name: None,
            ext: None,
            mime: None,
            size: None,
            mtime_ns: None,
            digest: None,
            content_key: None,
            watch_path: None,
        }
    }
}

/// A resource added, or (with a path already known) brought up to date: its id, and whether it is new.
pub fn add(st: &Store, r: &NewResource) -> Result<(i64, bool)> {
    schema::ensure(st)?;
    let now = clock::time();
    let mut last = PyError::new("RuntimeError", "no resource made");
    for _ in 0..3 {
        if let Some(path) = &r.path
            && let Some(row) = db::one(st, "SELECT id FROM resources WHERE path = ?", &[s(path)])?
        {
            let id = db::i(db::at(&row, "id")).unwrap_or(0);
            db::exec(
                st,
                "UPDATE resources SET kind = ?, url = COALESCE(?, url), name = COALESCE(?, name), \
                 ext = COALESCE(?, ext), mime = COALESCE(?, mime), size = COALESCE(?, size), \
                 digest = COALESCE(?, CASE WHEN COALESCE(?, mtime_ns) IS mtime_ns THEN digest END), \
                 content_key = COALESCE(?, CASE WHEN COALESCE(?, mtime_ns) IS mtime_ns THEN content_key END), \
                 mtime_ns = COALESCE(?, mtime_ns), watch_path = COALESCE(?, watch_path), state = 'ok', \
                 error = NULL, updated = ? WHERE id = ?",
                &[
                    s(r.kind.as_str()),
                    opt_s(r.url.as_deref()),
                    opt_s(r.name.as_deref()),
                    opt_s(r.ext.as_deref()),
                    opt_s(r.mime.as_deref()),
                    opt_i(r.size),
                    // (the file changed: what was computed from the one before isn't its own)
                    opt_s(r.digest.as_deref()),
                    opt_i(r.mtime_ns),
                    opt_s(r.content_key.as_deref()),
                    opt_i(r.mtime_ns),
                    opt_i(r.mtime_ns),
                    opt_s(r.watch_path.as_deref()),
                    Py::Float(now),
                    int(id),
                ],
            )?;
            db::commit(st)?;
            return Ok((id, false));
        }
        let done = db::exec(
            st,
            "INSERT INTO resources(uid, kind, origin, path, url, name, ext, mime, size, mtime_ns, digest, content_key, \
             watch_path, first_seen, updated) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            &[
                s(new_uid()),
                s(r.kind.as_str()),
                s(r.origin.as_str()),
                opt_s(r.path.as_deref()),
                opt_s(r.url.as_deref()),
                opt_s(r.name.as_deref()),
                opt_s(r.ext.as_deref()),
                opt_s(r.mime.as_deref()),
                opt_i(r.size),
                opt_i(r.mtime_ns),
                opt_s(r.digest.as_deref()),
                opt_s(r.content_key.as_deref()),
                opt_s(r.watch_path.as_deref()),
                Py::Float(now),
                Py::Float(now),
            ],
        );
        match done {
            Ok(d) => {
                db::commit(st)?;
                return Ok((d.lastrowid, true));
            }
            // (a uid taken already: another one; the path added meanwhile by another writer: found next time)
            Err(e)
                if e.kind == "sqlite3.IntegrityError"
                    && (e.message.contains("resources.uid")
                        || e.message.contains("resources.path")) =>
            {
                st.with(|d| d.rollback())?;
                last = e;
            }
            Err(e) => {
                st.with(|d| d.rollback())?;
                return Err(e);
            }
        }
    }
    Err(last)
}

/// [`add`] on an open transaction (the extension already up to date): its id. A resource with a path already known
/// is brought up to date.
pub(crate) fn add_in(db: &mut Db, r: &NewResource) -> Result<i64> {
    let now = clock::time();
    if let Some(path) = &r.path
        && let Some(id) = first_i(db.first("SELECT id FROM resources WHERE path = ?", &[s(path)])?)
    {
        db.execute(
            "UPDATE resources SET kind = ?, url = COALESCE(?, url), name = COALESCE(?, name), \
             ext = COALESCE(?, ext), mime = COALESCE(?, mime), size = COALESCE(?, size), \
             mtime_ns = COALESCE(?, mtime_ns), digest = COALESCE(?, digest), \
             content_key = COALESCE(?, content_key), watch_path = COALESCE(?, watch_path), state = 'ok', \
             error = NULL, updated = ? WHERE id = ?",
            &[
                s(r.kind.as_str()),
                opt_s(r.url.as_deref()),
                opt_s(r.name.as_deref()),
                opt_s(r.ext.as_deref()),
                opt_s(r.mime.as_deref()),
                opt_i(r.size),
                opt_i(r.mtime_ns),
                opt_s(r.digest.as_deref()),
                opt_s(r.content_key.as_deref()),
                opt_s(r.watch_path.as_deref()),
                Py::Float(now),
                int(id),
            ],
        )?;
        return Ok(id);
    }
    let done = db.execute(
        "INSERT INTO resources(uid, kind, origin, path, url, name, ext, mime, size, mtime_ns, digest, content_key, \
         watch_path, first_seen, updated) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        &[
            s(new_uid()),
            s(r.kind.as_str()),
            s(r.origin.as_str()),
            opt_s(r.path.as_deref()),
            opt_s(r.url.as_deref()),
            opt_s(r.name.as_deref()),
            opt_s(r.ext.as_deref()),
            opt_s(r.mime.as_deref()),
            opt_i(r.size),
            opt_i(r.mtime_ns),
            opt_s(r.digest.as_deref()),
            opt_s(r.content_key.as_deref()),
            opt_s(r.watch_path.as_deref()),
            Py::Float(now),
            Py::Float(now),
        ],
    )?;
    Ok(done.lastrowid)
}

/// A part of a resource (a message of a mailbox, an attachment, a page), found again by its parent and `part`.
pub fn add_part(
    st: &Store,
    parent: i64,
    part: &str,
    kind: Kind,
    name: Option<&str>,
) -> Result<i64> {
    schema::ensure(st)?;
    in_txn(st, |db| add_part_in(db, parent, part, kind, name))
}

/// [`add_part`] on an open transaction (the extension already up to date).
pub(crate) fn add_part_in(
    db: &mut Db,
    parent: i64,
    part: &str,
    kind: Kind,
    name: Option<&str>,
) -> Result<i64> {
    if db
        .first("SELECT 1 FROM resources WHERE id = ?", &[int(parent)])?
        .is_none()
    {
        return Err(key_error(format!("no resource x{parent}")));
    }
    let find = |db: &Db| -> Result<Option<i64>> {
        Ok(first_i(db.first(
            "SELECT id FROM resources WHERE parent_id = ? AND part = ?",
            &[int(parent), s(part)],
        )?))
    };
    if let Some(id) = find(db)? {
        return Ok(id);
    }
    let now = clock::time();
    for _ in 0..3 {
        db.execute(
            "INSERT OR IGNORE INTO resources(uid, kind, origin, parent_id, part, name, first_seen, updated) \
             VALUES (?, ?, 'part', ?, ?, ?, ?, ?)",
            &[
                s(new_uid()),
                s(kind.as_str()),
                int(parent),
                s(part),
                opt_s(name),
                Py::Float(now),
                Py::Float(now),
            ],
        )?;
        if let Some(id) = find(db)? {
            return Ok(id);
        }
    }
    Err(PyError::new(
        "RuntimeError",
        format!("x{parent}: no part {part:?} made"),
    ))
}

/// A resource found by a run with no resource (ADR-113): no parent, origin `imported`, found again by its `part` (the
/// step's name for it, such as `s3://bucket/key`), in an open transaction.
pub(crate) fn add_found_in(db: &mut Db, part: &str, kind: Kind, name: Option<&str>) -> Result<i64> {
    let find = |db: &Db| -> Result<Option<i64>> {
        Ok(first_i(db.first(
            "SELECT id FROM resources WHERE parent_id IS NULL AND origin = 'imported' AND part = ? \
             ORDER BY id LIMIT 1",
            &[s(part)],
        )?))
    };
    if let Some(id) = find(db)? {
        return Ok(id);
    }
    let now = clock::time();
    let done = db.execute(
        "INSERT INTO resources(uid, kind, origin, part, name, first_seen, updated) \
         VALUES (?, ?, 'imported', ?, ?, ?, ?)",
        &[
            s(new_uid()),
            s(kind.as_str()),
            s(part),
            opt_s(name),
            Py::Float(now),
            Py::Float(now),
        ],
    )?;
    Ok(done.lastrowid)
}

/// The canonical columns and the kind of value each takes.
const CANONICAL: [(&str, Value); 12] = [
    ("title", Value::Text),
    ("description", Value::Text),
    ("author", Value::Text),
    ("language", Value::Text),
    ("dated", Value::Real),
    ("lat", Value::Real),
    ("lon", Value::Real),
    ("width", Value::Whole),
    ("height", Value::Whole),
    ("duration", Value::Real),
    ("pages", Value::Whole),
    ("items", Value::Whole),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Value {
    Text,
    Real,
    Whole,
}

/// A fact's value as its column takes it, or None (missing, null, or the wrong kind of value).
fn as_column(v: &Py, want: Value) -> Option<Py> {
    match (want, v) {
        (Value::Text, Py::Str(t)) if !t.is_empty() => Some(v.clone()),
        (Value::Real, Py::Float(f)) if f.is_finite() => Some(v.clone()),
        (Value::Real, Py::Int(i)) => num_traits::ToPrimitive::to_f64(i).map(Py::Float),
        (Value::Whole, Py::Int(_)) => Some(v.clone()),
        (Value::Whole, Py::Float(f)) if f.is_finite() && f.fract() == 0.0 => Some(int(*f as i64)),
        _ => None,
    }
}

/// A resource's facts from one source and producer, kept (replacing that pair's earlier ones); then its canonical
/// columns worked out again from all its facts, best source first (then the newest, then by producer).
pub fn write_facts(
    st: &Store,
    resource_id: i64,
    source: Source,
    producer: &str,
    data: &Py,
    confidence: Option<f64>,
) -> Result<()> {
    schema::ensure(st)?;
    in_txn(st, |db| {
        write_facts_in(db, resource_id, source.as_str(), producer, data, confidence)
    })
}

/// [`write_facts`] on an open transaction (the extension already up to date). `source` is one of [`Source`]'s names.
pub(crate) fn write_facts_in(
    db: &mut Db,
    resource_id: i64,
    source: &str,
    producer: &str,
    data: &Py,
    confidence: Option<f64>,
) -> Result<()> {
    if !matches!(data, Py::Dict(_)) {
        return Err(PyError::new(
            "ValueError",
            "facts are an object of keys and values",
        ));
    }
    if producer.is_empty() {
        return Err(PyError::new("ValueError", "facts need their producer"));
    }
    if Source::parse(source).is_none() {
        return Err(PyError::new(
            "ValueError",
            format!(
                "facts' source: one of user, embedded, sidecar, fs, derived, model, not {source:?}"
            ),
        ));
    }
    if db
        .first("SELECT 1 FROM resources WHERE id = ?", &[int(resource_id)])?
        .is_none()
    {
        return Err(key_error(format!("no resource x{resource_id}")));
    }
    let text = json_text(data)?;
    db.execute(
        "INSERT INTO resource_facts(resource_id, source, producer, data, confidence, at) VALUES (?, ?, ?, ?, ?, ?) \
         ON CONFLICT(resource_id, source, producer) DO UPDATE SET data = excluded.data, \
         confidence = excluded.confidence, at = excluded.at",
        &[
            int(resource_id),
            s(source),
            s(producer),
            s(text),
            opt_f(confidence),
            Py::Float(clock::time()),
        ],
    )?;
    recompute_in(db, resource_id)
}

/// A resource's canonical columns worked out again from its facts (a stored language that isn't a BCP-47 tag yet
/// becomes one; ADR-121).
pub fn recompute(st: &Store, resource_id: i64) -> Result<()> {
    schema::ensure(st)?;
    in_txn(st, |db| recompute_in(db, resource_id))
}

/// What pictures' own facts call a column (EXIF and `.xmp` files, `fusion_images`), and how it's read.
fn as_pictures_say(data: &Py, column: &str) -> Option<Py> {
    let named = |k: &str| fusion_reads::py::get(data, k);
    match column {
        "dated" => {
            let text = named("taken")?.str_value()?.replace('Z', "+00:00");
            let at = pycompat::datetime::fromisoformat(&text)
                .and_then(|m| m.timestamp())
                .ok()?;
            as_column(&Py::Float(at), Value::Real)
        }
        "lat" => as_column(named("latitude")?, Value::Real),
        "lon" => as_column(named("longitude")?, Value::Real),
        _ => None,
    }
}

/// A picture's date or place: what a source gives under the column's own name, else as pictures say it. A note beside
/// the picture comes before the picture's own: it's written to put right what the camera got wrong.
fn picture_value(rows: &[(usize, f64, String, Py)], column: &str) -> Option<Py> {
    let (inside, beside) = (
        Source::rank_of(Source::Embedded.as_str()),
        Source::rank_of(Source::Sidecar.as_str()),
    );
    rows.iter()
        .filter_map(|(rank, _, _, data)| {
            let own = fusion_reads::py::get(data, column).and_then(|v| as_column(v, Value::Real));
            if let Some(v) = own {
                return Some((2 * rank, v));
            }
            let v = as_pictures_say(data, column)?;
            Some((
                if *rank == beside {
                    (2 * inside).saturating_sub(1)
                } else {
                    2 * rank
                },
                v,
            ))
        })
        .min_by_key(|(rank, _)| *rank)
        .map(|(_, v)| v)
}

/// Pictures taken in before their date and place were read from their facts (ADR-151) get them now: once, a few at a
/// time. How many were put right.
pub fn date_pictures(st: &Store) -> Result<usize> {
    const DONE: &str = "resources_pictures_dated";
    schema::ensure(st)?;
    if db::one(st, "SELECT 1 FROM meta WHERE key = ?", &[s(DONE)])?.is_some() {
        return Ok(0);
    }
    let (mut after, mut n) = (0, 0);
    loop {
        let ids: Vec<i64> = db::all(
            st,
            "SELECT DISTINCT f.resource_id AS id FROM resource_facts f JOIN resources r ON r.id = f.resource_id \
             WHERE f.resource_id > ? AND (r.dated IS NULL OR r.lat IS NULL) \
             AND (f.data LIKE '%\"taken\"%' OR f.data LIKE '%\"latitude\"%') ORDER BY f.resource_id LIMIT 200",
            &[int(after)],
        )?
        .iter()
        .filter_map(|r| db::i(db::at(r, "id")))
        .collect();
        let Some(last) = ids.last() else { break };
        after = *last;
        n += ids.len();
        in_txn(st, |db| ids.iter().try_for_each(|id| recompute_in(db, *id)))?;
    }
    in_txn(st, |db| {
        db.execute(
            "INSERT OR REPLACE INTO meta(key, value) VALUES (?, 'done')",
            &[s(DONE)],
        )
        .map(|_| ())
    })?;
    Ok(n)
}

/// The canonical columns from the facts.
fn recompute_in(db: &mut Db, resource_id: i64) -> Result<()> {
    let mut rows: Vec<(usize, f64, String, Py)> = db
        .dicts(
            "SELECT source, producer, data, at FROM resource_facts WHERE resource_id = ?",
            &[int(resource_id)],
        )?
        .into_iter()
        .map(|r| {
            (
                Source::rank_of(&db::at(&r, "source").to_str()),
                fusion_reads::py::number(db::at(&r, "at")).unwrap_or(0.0),
                db::at(&r, "producer").to_str(),
                db::loads(db::at(&r, "data")).unwrap_or(Py::None),
            )
        })
        .collect();
    rows.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.total_cmp(&a.1)).then(a.2.cmp(&b.2)));
    let mut sets = Vec::new();
    let mut params = Vec::new();
    for (column, want) in CANONICAL {
        if ["dated", "lat", "lon"].contains(&column) {
            sets.push(format!("{column} = ?"));
            params.push(picture_value(&rows, column).unwrap_or(Py::None));
            continue;
        }
        let value = rows
            .iter()
            .find_map(|(_, _, _, data)| {
                let v = fusion_reads::py::get(data, column).and_then(|v| as_column(v, want))?;
                // languages are BCP-47 tags (ADR-121), whatever label a source gave
                if column == "language" {
                    return fusion_reads::lang::tag(&v.to_str()).map(Py::Str);
                }
                Some(v)
            })
            .unwrap_or(Py::None);
        sets.push(format!("{column} = ?"));
        params.push(value);
    }
    // translations: every source's, as tags, the resource's own language left out (ADR-121)
    let own = params.get(3).map(Py::to_str);
    let mut translations: Vec<String> = Vec::new();
    for (_, _, _, data) in &rows {
        let said = match fusion_reads::py::get(data, "translations") {
            Some(Py::List(l)) => l.iter().map(Py::to_str).collect(),
            Some(Py::Str(t)) => t.split(',').map(str::to_string).collect(),
            _ => Vec::new(),
        };
        for t in said.iter().filter_map(|t| fusion_reads::lang::tag(t)) {
            if own.as_deref() != Some(t.as_str()) && !translations.contains(&t) {
                translations.push(t);
            }
        }
    }
    translations.sort();
    sets.push("translations = ?".into());
    params.push(if translations.is_empty() {
        Py::None
    } else {
        s(serde_json::to_string(&translations).unwrap_or_default())
    });
    params.push(Py::Float(clock::time()));
    params.push(int(resource_id));
    db.execute(
        &format!(
            "UPDATE resources SET {}, updated = ? WHERE id = ?",
            sets.join(", ")
        ),
        &params,
    )?;
    Ok(())
}

/// A derivative of a resource (a frame, a thumbnail, OCR blocks, an attachment).
#[derive(Debug, Clone, PartialEq)]
pub struct NewDerivative {
    pub resource_id: i64,
    pub kind: String,
    /// What tells it apart from its kind's others (`t=000123.456`, `page=3`); empty for the one of its kind.
    pub key: String,
    /// `<step>@<version>`.
    pub producer: String,
    pub t0: Option<f64>,
    pub t1: Option<f64>,
    pub page: Option<i64>,
    /// `[x, y, w, h]` in 0..1.
    pub boxed: Option<Py>,
    pub mime: Option<String>,
    /// Below the derived store's root ([`crate::derived::Stored::file`]).
    pub file: Option<String>,
    pub size: Option<i64>,
    pub digest: Option<String>,
    /// Inline JSON or text.
    pub data: Option<Py>,
    pub parent_id: Option<i64>,
    pub memo: Option<String>,
}

impl NewDerivative {
    pub fn new(resource_id: i64, kind: &str, key: &str, producer: &str) -> NewDerivative {
        NewDerivative {
            resource_id,
            kind: kind.to_string(),
            key: key.to_string(),
            producer: producer.to_string(),
            t0: None,
            t1: None,
            page: None,
            boxed: None,
            mime: None,
            file: None,
            size: None,
            digest: None,
            data: None,
            parent_id: None,
            memo: None,
        }
    }
}

/// A derivative kept (the same resource, kind, key and producer again replaces it): its id.
pub fn add_derivative(st: &Store, d: &NewDerivative) -> Result<i64> {
    if d.kind.is_empty() || d.producer.is_empty() {
        return Err(PyError::new(
            "ValueError",
            "a derivative needs its kind and its producer",
        ));
    }
    schema::ensure(st)?;
    in_txn(st, |db| add_derivative_in(db, d))
}

/// [`add_derivative`] on an open transaction (the extension already up to date).
pub(crate) fn add_derivative_in(db: &mut Db, d: &NewDerivative) -> Result<i64> {
    if d.kind.is_empty() || d.producer.is_empty() {
        return Err(PyError::new(
            "ValueError",
            "a derivative needs its kind and its producer",
        ));
    }
    let json = |v: &Option<Py>| -> Result<Py> {
        Ok(match v {
            None | Some(Py::None) => Py::None,
            Some(Py::Str(t)) => s(t.clone()),
            Some(other) => s(json_text(other)?),
        })
    };
    let boxed = json(&d.boxed)?;
    let data = json(&d.data)?;
    db.execute(
        "INSERT INTO derivatives(resource_id, kind, key, producer, t0, t1, page, box, mime, file, size, digest, data, \
         parent_id, memo, created) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) \
         ON CONFLICT(resource_id, kind, key, producer) DO UPDATE SET t0 = excluded.t0, t1 = excluded.t1, \
         page = excluded.page, box = excluded.box, mime = excluded.mime, file = excluded.file, size = excluded.size, \
         digest = excluded.digest, data = excluded.data, parent_id = excluded.parent_id, memo = excluded.memo, \
         created = excluded.created",
        &[
            int(d.resource_id),
            s(d.kind.clone()),
            s(d.key.clone()),
            s(d.producer.clone()),
            opt_f(d.t0),
            opt_f(d.t1),
            opt_i(d.page),
            boxed,
            opt_s(d.mime.as_deref()),
            opt_s(d.file.as_deref()),
            opt_i(d.size),
            opt_s(d.digest.as_deref()),
            data,
            opt_i(d.parent_id),
            opt_s(d.memo.as_deref()),
            Py::Float(clock::time()),
        ],
    )?;
    Ok(first_i(db.first(
        "SELECT id FROM derivatives WHERE resource_id = ? AND kind = ? AND key = ? AND producer = ?",
        &[int(d.resource_id), s(d.kind.clone()), s(d.key.clone()), s(d.producer.clone())],
    )?)
    .unwrap_or(0))
}

/// Text found in a resource (OCR, a caption, a page, a body), indexed for search: its id.
#[derive(Debug, Clone, PartialEq)]
pub struct NewText {
    pub resource_id: i64,
    pub derivative_id: Option<i64>,
    pub kind: String,
    pub t0: Option<f64>,
    pub page: Option<i64>,
    pub lang: Option<String>,
    pub text: String,
}

pub fn add_text(st: &Store, t: &NewText) -> Result<i64> {
    if t.kind.is_empty() {
        return Err(PyError::new("ValueError", "text needs its kind"));
    }
    schema::ensure(st)?;
    in_txn(st, |db| add_text_in(db, t))
}

/// [`add_text`] on an open transaction (the extension already up to date).
pub(crate) fn add_text_in(db: &mut Db, t: &NewText) -> Result<i64> {
    if t.kind.is_empty() {
        return Err(PyError::new("ValueError", "text needs its kind"));
    }
    let done = db.execute(
        "INSERT INTO resource_text(resource_id, derivative_id, kind, t0, page, lang, text) VALUES (?, ?, ?, ?, ?, ?, ?)",
        &[
            int(t.resource_id),
            opt_i(t.derivative_id),
            s(t.kind.clone()),
            opt_f(t.t0),
            opt_i(t.page),
            opt_s(t.lang.as_deref()),
            s(t.text.clone()),
        ],
    )?;
    Ok(done.lastrowid)
}

/// The facts of a resource, best source first: [{source, producer, data, confidence, at}].
pub fn facts(st: &Store, resource_id: i64) -> Result<Vec<Py>> {
    let mut rows: Vec<(usize, f64, String, Dict)> = db::all(
        st,
        "SELECT source, producer, data, confidence, at FROM resource_facts WHERE resource_id = ?",
        &[int(resource_id)],
    )?
    .into_iter()
    .map(|r| {
        let mut d = Dict::new();
        for k in ["source", "producer"] {
            db::set(&mut d, k, db::at(&r, k).clone());
        }
        db::set(
            &mut d,
            "data",
            db::loads(db::at(&r, "data")).unwrap_or(Py::None),
        );
        for k in ["confidence", "at"] {
            db::set(&mut d, k, db::at(&r, k).clone());
        }
        (
            Source::rank_of(&db::at(&r, "source").to_str()),
            fusion_reads::py::number(db::at(&r, "at")).unwrap_or(0.0),
            db::at(&r, "producer").to_str(),
            d,
        )
    })
    .collect();
    rows.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.total_cmp(&a.1)).then(a.2.cmp(&b.2)));
    Ok(rows.into_iter().map(|(_, _, _, d)| Py::Dict(d)).collect())
}

/// A kind for a file by its name and type (a mailbox, an email, a page, an archive, or its media type's).
pub fn kind_of_file(name: &str, mime: Option<&str>) -> Kind {
    let ext = name
        .rsplit_once('.')
        .map(|(_, e)| pycompat::lower(e))
        .unwrap_or_default();
    match ext.as_str() {
        "mbox" => return Kind::Mailbox,
        "eml" | "msg" => return Kind::Email,
        "html" | "htm" | "mhtml" | "mht" | "webarchive" => return Kind::Webpage,
        // (.trilium: notes exported from Trilium, a zip by another name)
        "zip" | "tar" | "gz" | "tgz" | "7z" | "rar" | "xz" | "trilium" => return Kind::Archive,
        "pdf" | "txt" | "md" | "rtf" | "doc" | "docx" | "odt" | "xls" | "xlsx" | "ods" | "ppt"
        | "pptx" | "odp" | "csv" | "epub" | "xps" | "oxps" | "vsdx" => return Kind::Document,
        _ => {}
    }
    match mime.and_then(|m| m.split('/').next()) {
        Some("audio") => Kind::Audio,
        Some("video") => Kind::Video,
        Some("image") => Kind::Image,
        Some("text") => Kind::Document,
        _ => Kind::Other,
    }
}

/// Whether a JSON file starts as Telegram Desktop's export does (its first bytes are enough): a chat, read as a
/// document.
pub fn is_telegram(head: &[u8]) -> bool {
    let h = String::from_utf8_lossy(head);
    let h = h.trim_start_matches('\u{feff}').trim_start();
    h.starts_with('{')
        && ((h.contains("\"messages\"") && h.contains("\"type\"") && h.contains("\"id\""))
            || (h.contains("\"about\"") && h.contains("Telegram")))
}

/// Whether a JSON file is a chat, read as a document: one exported from Telegram, or one Fusion keeps itself from a
/// chat app it's connected to (`{"fusion_chat": 1, …`).
pub fn is_chat(head: &[u8]) -> bool {
    let h = String::from_utf8_lossy(head);
    let own = h
        .trim_start_matches(['\u{feff}', ' ', '\t', '\r', '\n', '{'])
        .starts_with("\"fusion_chat\"");
    own || is_telegram(head)
}

/// How many of a file's first bytes [`ending_inside`] looks at.
pub const HEAD: usize = 64 * 1024;

/// The ending a file's name should have by its first bytes, for one whose name doesn't say what it is (`Scan 12`, a
/// download called `file`). None: it isn't sure, and the name stays as it is.
pub fn ending_inside(head: &[u8]) -> Option<&'static str> {
    let at = |i: usize, b: &[u8]| head.get(i..).is_some_and(|r| r.starts_with(b));
    let has = |b: &[u8]| head.windows(b.len()).any(|w| w == b);
    let known: [(usize, &[u8], &'static str); 21] = [
        (0, b"%PDF-", "pdf"),
        (0, b"\x89PNG\r\n\x1a\n", "png"),
        (0, b"\xff\xd8\xff", "jpg"),
        (0, b"GIF8", "gif"),
        (0, b"II*\0", "tif"),
        (0, b"MM\0*", "tif"),
        (8, b"WEBP", "webp"),
        (8, b"WAVE", "wav"),
        (8, b"AVI ", "avi"),
        (8, b"AIFF", "aiff"),
        (0, b"fLaC", "flac"),
        (0, b"ID3", "mp3"),
        (0, b"OggS", "ogg"),
        (0, b"caff", "caf"),
        (0, b"#!AMR", "amr"),
        (0, b"{\\rtf", "rtf"),
        (0, b"7z\xbc\xaf\x27\x1c", "7z"),
        (0, b"Rar!\x1a\x07", "rar"),
        (0, b"\x1f\x8b\x08", "gz"),
        (0, b"\xfd7zXZ\0", "xz"),
        (257, b"ustar", "tar"),
    ];
    if let Some((.., ending)) = known.iter().find(|(i, b, _)| at(*i, b)) {
        return Some(ending);
    }
    if at(4, b"ftyp") {
        return Some(match head.get(8..12) {
            Some(b"heic" | b"heix" | b"mif1" | b"msf1") => "heic",
            Some(b"avif" | b"avis") => "avif",
            Some(b"M4A " | b"M4B ") => "m4a",
            Some(b"qt  ") => "mov",
            Some(b"3gp4" | b"3gp5" | b"3gp6") => "3gp",
            _ => "mp4",
        });
    }
    if at(0, b"\x1a\x45\xdf\xa3") {
        return Some(if has(b"webm") { "webm" } else { "mkv" });
    }
    if at(0, b"PK\x03\x04") {
        // (Office and book files are zips that say so in their first names)
        let of: [(&[u8], &'static str); 7] = [
            (b"mimetypeapplication/epub+zip", "epub"),
            (b"opendocument.text", "odt"),
            (b"opendocument.spreadsheet", "ods"),
            (b"opendocument.presentation", "odp"),
            (b"word/", "docx"),
            (b"xl/", "xlsx"),
            (b"ppt/", "pptx"),
        ];
        return Some(of.iter().find(|(b, _)| has(b)).map_or("zip", |(_, e)| e));
    }
    // (words: a letter cut in two at the end of what was read is fine, a zero byte isn't)
    let text = match std::str::from_utf8(head) {
        Ok(t) => t,
        Err(e) if e.error_len().is_none() => {
            std::str::from_utf8(head.get(..e.valid_up_to())?).ok()?
        }
        Err(_) => return None,
    };
    let text = text.trim_start_matches('\u{feff}').trim_start();
    if text.is_empty()
        || text
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t' | '\x0c'))
    {
        return None;
    }
    let start: String = text
        .chars()
        .take(200)
        .collect::<String>()
        .to_ascii_lowercase();
    if start.starts_with("<!doctype html") || start.starts_with("<html") {
        return Some("html");
    }
    let headers = text
        .lines()
        .take_while(|l| !l.is_empty())
        .filter(|l| {
            [
                "from:",
                "to:",
                "subject:",
                "date:",
                "message-id:",
                "received:",
                "mime-version:",
            ]
            .iter()
            .any(|h| l.to_ascii_lowercase().starts_with(h))
        })
        .count();
    if text.starts_with("From ") && headers >= 2 {
        return Some("mbox");
    }
    if headers >= 3
        && text
            .lines()
            .any(|l| l.to_ascii_lowercase().starts_with("from:"))
    {
        return Some("eml");
    }
    // (a program's or a settings file's own format isn't something to read as a letter)
    if start.starts_with(['{', '[', '<']) || start.starts_with("#!") {
        return None;
    }
    Some("txt")
}

/// A file's kind, looking inside where its name doesn't say ([`is_chat`]).
pub fn kind_of_path(path: &std::path::Path) -> Kind {
    use std::io::Read;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let kind = kind_of_file(&name, fusion_reads::mime::guess_type(&name).as_deref());
    if kind == Kind::Other && pycompat::lower(&name).ends_with(".json") {
        let mut head = Vec::new();
        if let Ok(f) = fusion_crypt::door::open(path)
            && f.take(1024).read_to_end(&mut head).is_ok()
            && is_chat(&head)
        {
            return Kind::Document;
        }
    }
    kind
}

/// `POST /api/resources/find`: what the catalogue calls a file: its reference (a recording's `m<id>`, else the
/// resource's `x<id>`), and whether it was just added. Not known and `add`: catalogued as a resource of its own
/// (origin imported), its kind from its name and type; not known otherwise: KeyError.
pub fn find_path(st: &Store, path: &str, adding: bool) -> Result<Py> {
    let answer = |r: Ref, added: bool| {
        fusion_reads::py::dict([
            ("ref", s(r.to_string())),
            ("path", s(path)),
            ("added", Py::Bool(added)),
        ])
    };
    if let Some(row) = db::one(st, "SELECT id FROM media WHERE path = ?", &[s(path)])? {
        return Ok(answer(
            Ref::Media(db::i(db::at(&row, "id")).unwrap_or(0)),
            false,
        ));
    }
    if schema::here(st)?.present()
        && let Some(row) = db::one(st, "SELECT id FROM resources WHERE path = ?", &[s(path)])?
    {
        return Ok(answer(
            Ref::Resource(db::i(db::at(&row, "id")).unwrap_or(0)),
            false,
        ));
    }
    if !adding {
        return Err(PyError::new(
            "KeyError",
            format!("{path} isn't in the catalogue (add it, or watch its folder)"),
        ));
    }
    let p = std::path::Path::new(path);
    if !p.is_absolute() {
        return Err(PyError::new("ValueError", "path: the file's full path"));
    }
    let meta = std::fs::metadata(p)
        .map_err(|e| PyError::new("FileNotFoundError", format!("{path}: {e}")))?;
    if !meta.is_file() {
        return Err(PyError::new("ValueError", format!("{path} isn't a file")));
    }
    let name = p
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mime = fusion_reads::mime::guess_type(&name);
    let mut r = NewResource::new(kind_of_path(p), Origin::Imported);
    r.path = Some(path.to_string());
    r.ext = name.rsplit_once('.').map(|(_, e)| pycompat::lower(e));
    r.name = Some(name);
    r.mime = mime;
    r.size = i64::try_from(meta.len()).ok();
    r.mtime_ns = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .and_then(|d| i64::try_from(d.as_nanos()).ok());
    let (id, new) = add(st, &r)?;
    Ok(answer(Ref::Resource(id), new))
}
