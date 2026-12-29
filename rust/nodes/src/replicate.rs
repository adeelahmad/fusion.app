//! pytts/replicate.py: active-active replication between pytts nodes, the CouchDB way.
//!
//! What a node changes becomes documents with revisions ("3-9f1c..": the generation and a hash of the
//! content): a recording (by its content key), a voice, a field, a collection, a watched folder, a
//! claim on a file being transcribed. Each node keeps a changes feed and pulls the others' feeds from
//! where it stopped last time, asking only for revisions it doesn't have. A revision that descends
//! from the one here replaces it; when two nodes changed the same document while apart, both pick the
//! same winner (the longer history, then the higher hash) and the losing transcript is kept in the
//! recording's History. The documents and their hashes are the original's byte for byte, so Rust and
//! Python nodes sync with each other.

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use base64::Engine;
use fusion_catalogue::Store;
use fusion_catalogue::clock;
use fusion_catalogue::store::{busy_ms, is_busy, who_writes};
use fusion_config::path::PurePath;
use fusion_config::{PyError, Result};
use fusion_reads::db::{self, at};
use fusion_reads::py::{int, s};
use pycompat::{Dict, Py};
use sha2::{Digest, Sha256};

use crate::peer::{Handler, Session, described};

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// `Busy`: the catalogue here was locked by another writer for longer than pytts waits.
pub fn busy(st: &Store, doing: &str) -> PyError {
    PyError::new(
        "Busy",
        format!(
            "its catalogue was busy while {doing}: {} held it for over {:.0} s",
            who_writes(Some(&st.path), st.db_key()),
            busy_ms() as f64 / 1000.0
        ),
    )
}

pub const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS node_docs (
  id TEXT PRIMARY KEY, rev TEXT NOT NULL, revs TEXT NOT NULL, body TEXT, deleted INTEGER DEFAULT 0,
  seq INTEGER NOT NULL);
CREATE INDEX IF NOT EXISTS node_docs_seq ON node_docs(seq);
CREATE TABLE IF NOT EXISTS node_dirty (kind TEXT NOT NULL, ref TEXT NOT NULL, PRIMARY KEY (kind, ref));
CREATE TABLE IF NOT EXISTS node_checkpoints (peer TEXT PRIMARY KEY, since INTEGER DEFAULT 0, at REAL);
CREATE TABLE IF NOT EXISTS node_claims (fp TEXT PRIMARY KEY, node TEXT NOT NULL, at REAL, until REAL);
CREATE TABLE IF NOT EXISTS node_retry (peer TEXT NOT NULL, id TEXT NOT NULL, error TEXT, at REAL, tries INTEGER DEFAULT 0,
  PRIMARY KEY (peer, id));
CREATE TABLE IF NOT EXISTS peers (
  id TEXT PRIMARY KEY, name TEXT, pubkey TEXT NOT NULL UNIQUE, addresses TEXT, options TEXT, added REAL,
  last_seen REAL, last_sync REAL, status TEXT, error TEXT, info TEXT);
";

pub const COLUMNS: [(&str, &str, &str); 5] = [
    ("media", "origin_node", "TEXT"),
    ("media", "origin_path", "TEXT"),
    ("voices", "uid", "TEXT"),
    ("collections", "uid", "TEXT"),
    ("watches", "uid", "TEXT"),
];

pub const TRIGGERS_VERSION: &str = "3";

/// (table, when, kind, ref, condition) of each trigger that notes a change.
pub fn triggers() -> Vec<(&'static str, String, &'static str, String, String)> {
    let row = |w: &str| if w != "DELETE" { "NEW" } else { "OLD" };
    let mut t = Vec::new();
    for table in [
        "segments",
        "results",
        "speakers",
        "turns",
        "notes",
        "highlights",
        "field_values",
        "line_tags",
    ] {
        for w in ["INSERT", "UPDATE", "DELETE"] {
            t.push((
                table,
                w.into(),
                "rec",
                format!("{}.media_id", row(w)),
                String::new(),
            ));
        }
    }
    for w in ["INSERT", "UPDATE", "DELETE"] {
        t.push((
            "ai_docs",
            w.into(),
            "rec",
            format!("{}.media_id", row(w)),
            format!("WHEN {}.media_id IS NOT NULL", row(w)),
        ));
    }
    let fixed: [(&str, &str, &str, &str, &str); 22] = [
        ("media", "INSERT", "rec", "NEW.id", ""),
        (
            "media",
            "UPDATE OF title, description, notes, date_set, dated, chapters, descriptive, access, remote, duration",
            "rec",
            "NEW.id",
            "",
        ),
        (
            "media",
            "DELETE",
            "recgone",
            "OLD.content_key",
            "WHEN OLD.content_key IS NOT NULL",
        ),
        ("voices", "INSERT", "voice", "NEW.id", ""),
        ("voices", "UPDATE", "voice", "NEW.id", ""),
        (
            "voices",
            "DELETE",
            "voicegone",
            "OLD.uid",
            "WHEN OLD.uid IS NOT NULL",
        ),
        ("fields", "INSERT", "field", "NEW.name", ""),
        ("fields", "UPDATE", "field", "NEW.name", ""),
        ("fields", "DELETE", "fieldgone", "OLD.name", ""),
        ("collections", "INSERT", "collection", "NEW.id", ""),
        (
            "collections",
            "UPDATE OF name, description, rules, uid",
            "collection",
            "NEW.id",
            "",
        ),
        (
            "collections",
            "DELETE",
            "collectiongone",
            "OLD.uid",
            "WHEN OLD.uid IS NOT NULL",
        ),
        (
            "collection_items",
            "INSERT",
            "collection",
            "NEW.collection_id",
            "",
        ),
        (
            "collection_items",
            "UPDATE",
            "collection",
            "NEW.collection_id",
            "",
        ),
        (
            "collection_items",
            "DELETE",
            "collection",
            "OLD.collection_id",
            "",
        ),
        ("watches", "INSERT", "watch", "NEW.id", ""),
        (
            "watches",
            "UPDATE OF path, enabled, options, uid",
            "watch",
            "NEW.id",
            "",
        ),
        (
            "watches",
            "DELETE",
            "watchgone",
            "OLD.uid",
            "WHEN OLD.uid IS NOT NULL",
        ),
        ("node_claims", "INSERT", "claim", "NEW.fp", ""),
        ("node_claims", "UPDATE", "claim", "NEW.fp", ""),
        ("copies", "INSERT", "rec", "NEW.media_id", ""),
        ("copies", "UPDATE OF path", "rec", "NEW.media_id", ""),
    ];
    for (table, when, kind, r, cond) in fixed {
        t.push((table, when.into(), kind, r.into(), cond.into()));
    }
    t
}

/// Not INSERT OR IGNORE: an upsert that fires a trigger overrides the trigger's OR IGNORE.
fn mark(kind: &str, r: &str) -> String {
    format!(
        "INSERT INTO node_dirty(kind, ref) SELECT '{kind}', CAST({r} AS TEXT) WHERE NOT EXISTS \
         (SELECT 1 FROM node_dirty WHERE kind = '{kind}' AND ref = CAST({r} AS TEXT));"
    )
}

/// The stores replication is set up on (`store._replication_ready`).
static READY: Mutex<Vec<u64>> = Mutex::new(Vec::new());

/// Tables, columns and the triggers that note what changed (once per database connection).
pub fn ensure(st: &Store) -> Result<()> {
    if lock(&READY).contains(&st.id) {
        return Ok(());
    }
    let _turn = turn(st);
    if lock(&READY).contains(&st.id) {
        return Ok(()); // (another thread did, meanwhile)
    }
    st.with(|d| d.executescript(SCHEMA))?;
    for (table, col, decl) in COLUMNS {
        let cols = db::rows(st, &format!("PRAGMA table_info({table})"), &[])?;
        if !cols.iter().any(|r| r.get(1) == Some(&s(col))) {
            db::exec(
                st,
                &format!("ALTER TABLE {table} ADD COLUMN {col} {decl}"),
                &[],
            )?;
        }
    }
    let have = db::one(
        st,
        "SELECT value FROM meta WHERE key = 'node_triggers'",
        &[],
    )?;
    if have.is_none_or(|h| *at(&h, "value") != s(TRIGGERS_VERSION)) {
        // made by an older pytts: made again
        for r in db::all(
            st,
            "SELECT name FROM sqlite_master WHERE type = 'trigger' AND name LIKE 'node\\_%' ESCAPE '\\'",
            &[],
        )? {
            db::exec(
                st,
                &format!("DROP TRIGGER IF EXISTS {}", at(&r, "name").to_str()),
                &[],
            )?;
        }
        db::exec(
            st,
            "INSERT INTO meta(key, value) VALUES ('node_triggers', ?) ON CONFLICT(key) DO UPDATE \
             SET value = excluded.value",
            &[s(TRIGGERS_VERSION)],
        )?;
    }
    for (i, (table, when, kind, r, cond)) in triggers().into_iter().enumerate() {
        db::exec(
            st,
            &format!(
                "CREATE TRIGGER IF NOT EXISTS node_{table}_{i} AFTER {when} ON {table} {cond} BEGIN {} END",
                mark(kind, &r)
            ),
            &[],
        )?;
    }
    // everything there before replication started is a change to publish once
    if db::rows(st, "SELECT 1 FROM node_docs LIMIT 1", &[])?.is_empty()
        && db::rows(st, "SELECT 1 FROM meta WHERE key = 'node_seeded'", &[])?.is_empty()
    {
        db::exec(
            st,
            "INSERT OR IGNORE INTO meta(key, value) VALUES ('node_seeded', '1')",
            &[],
        )?;
        db::exec(
            st,
            "INSERT OR IGNORE INTO node_dirty SELECT 'rec', id FROM media",
            &[],
        )?;
        for sql in [
            "SELECT 'voice', id FROM voices",
            "SELECT 'field', name FROM fields",
            "SELECT 'collection', id FROM collections",
            "SELECT 'watch', id FROM watches",
        ] {
            db::exec(st, &format!("INSERT OR IGNORE INTO node_dirty {sql}"), &[])?;
        }
    }
    db::commit(st)?;
    lock(&READY).push(st.id);
    Ok(())
}

/// The store forgotten as set up (`store._replication_ready = False`).
pub fn forget_ready(st: &Store) {
    lock(&READY).retain(|x| *x != st.id);
}

// --------------------------------------------------------------------------------- values

/// `json.dumps(body, sort_keys=True, separators=(",", ":"), ensure_ascii=False)`.
pub fn canonical(body: &Py) -> Result<String> {
    pycompat::json_dumps_opts(
        body,
        &pycompat::JsonOpts {
            ensure_ascii: false,
            separators: Some((",", ":")),
            sort_keys: true,
            ..pycompat::JsonOpts::default()
        },
    )
    .map_err(|e| PyError::parse(&e, "TypeError"))
}

/// The content's hash in a revision: the canonical text's SHA-256, 16 hex digits.
pub fn h(body: &Py) -> Result<String> {
    let digest = Sha256::digest(canonical(body)?.as_bytes());
    Ok(crate::peer::hex(&digest)[..16].to_string())
}

fn split_rev(rev: &str) -> Result<(&str, &str)> {
    rev.split_once('-')
        .ok_or_else(|| PyError::new("IndexError", "list index out of range"))
}

/// The generation of a revision.
pub fn gen_of(rev: &str) -> Result<i64> {
    let head = rev.split_once('-').map_or(rev, |(g, _)| g);
    db_int(&s(head))
}

fn db_int(v: &Py) -> Result<i64> {
    fusion_reads::py::py_int(v).map_err(|e| PyError::parse(&e, "ValueError"))
}

fn db_float(v: &Py) -> Result<f64> {
    fusion_reads::py::py_float(v).map_err(|e| PyError::parse(&e, "ValueError"))
}

/// Both nodes pick the same: the longer history, then the higher hash.
pub fn winner<'a>(a: &'a str, b: &'a str) -> Result<&'a str> {
    let key = |r: &'a str| -> Result<(i64, &'a str)> { Ok((gen_of(r)?, split_rev(r)?.1)) };
    Ok(if key(b)? > key(a)? { b } else { a })
}

/// `round(float(x), 3)`, None kept.
fn r3(v: &Py) -> Result<Py> {
    Ok(match v {
        Py::None => Py::None,
        x => Py::Float(pycompat::round_float(db_float(x)?, 3)),
    })
}

fn b64(blob: &Py) -> Result<Py> {
    Ok(match blob {
        Py::Bytes(b) if !b.is_empty() => s(base64::engine::general_purpose::STANDARD.encode(b)),
        v if !v.truthy() => Py::None,
        v => {
            return Err(PyError::new(
                "TypeError",
                format!("a bytes-like object is required, not '{}'", v.type_name()),
            ));
        }
    })
}

fn unb64(v: Option<&Py>) -> Result<Py> {
    Ok(match v {
        Some(Py::Str(t)) if !t.is_empty() => Py::Bytes(
            base64::engine::general_purpose::STANDARD
                .decode(t.as_bytes())
                .map_err(|e| PyError::new("binascii.Error", e.to_string()))?,
        ),
        _ => Py::None,
    })
}

/// `json.loads(v)` of a stored text, the text itself when it isn't JSON, None for nothing.
fn json_of(v: &Py) -> Py {
    match v {
        Py::None => Py::None,
        Py::Str(t) if t.is_empty() => Py::None,
        Py::Str(t) => pycompat::json_loads(t).unwrap_or_else(|_| v.clone()),
        other => other.clone(),
    }
}

/// `int(v or 0)`.
fn int_or_0(v: &Py) -> Result<Py> {
    Ok(int(if v.truthy() { db_int(v)? } else { 0 }))
}

fn d(pairs: Vec<(&str, Py)>) -> Dict {
    let mut out = Dict::new();
    for (k, v) in pairs {
        out.insert(s(k), v);
    }
    out
}

fn get<'a>(d: &'a Dict, key: &str) -> &'a Py {
    d.get_str(key).unwrap_or(&Py::None)
}

/// `d[key]`: KeyError when it's not there.
fn need<'a>(d: &'a Dict, key: &str) -> Result<&'a Py> {
    d.get_str(key)
        .ok_or_else(|| PyError::new("KeyError", pycompat::str_repr(key)))
}

fn items(v: &Py) -> Vec<Py> {
    match v {
        Py::List(x) | Py::Tuple(x) => x.clone(),
        _ => Vec::new(),
    }
}

/// `text[n:]` by characters.
fn skip(t: &str, n: usize) -> String {
    t.chars().skip(n).collect()
}

/// `text[:n]` by characters.
pub fn head(t: &str, n: usize) -> String {
    t.chars().take(n).collect()
}

fn sha1_hex(text: &str) -> String {
    let mut hasher = sha1::Sha1::new();
    sha1::Digest::update(&mut hasher, text.as_bytes());
    crate::peer::hex(&sha1::Digest::finalize(hasher))
}

/// `content_key(path)`: the same recording under another name or folder: size + the first and
/// last 64 KiB.
pub fn content_key(path: &Path, size: Option<u64>) -> std::io::Result<String> {
    use std::io::{Read, Seek, SeekFrom};
    const CHUNK: u64 = 65536;
    let size = match size {
        Some(n) => n,
        None => std::fs::metadata(path)?.len(),
    };
    let mut hasher = sha1::Sha1::new();
    sha1::Digest::update(&mut hasher, size.to_string().as_bytes());
    let mut f = std::fs::File::open(path)?;
    let mut buf = Vec::new();
    (&mut f).take(CHUNK).read_to_end(&mut buf)?;
    sha1::Digest::update(&mut hasher, &buf);
    if size > 2 * CHUNK {
        f.seek(SeekFrom::Start(size - CHUNK))?;
        buf.clear();
        (&mut f).take(CHUNK).read_to_end(&mut buf)?;
        sha1::Digest::update(&mut hasher, &buf);
    }
    Ok(crate::peer::hex(&sha1::Digest::finalize(hasher)))
}

// --------------------------------------------------------------------------------- documents

/// The text SQLite gives a value in `a || '|' || b` (None for NULL), REALs as the reference
/// platform's SQLite writes them (fusion_catalogue::sql::real_text).
fn sql_text(v: &Py) -> Option<String> {
    match v {
        Py::None => None,
        Py::Float(f) => Some(fusion_catalogue::sql::real_text(*f)),
        Py::Bytes(b) => Some(String::from_utf8_lossy(b).to_string()),
        other => Some(other.to_str()),
    }
}

/// A stable id for a row other nodes will refer to (the same for copies of one catalogue): the
/// SHA-1 of `name|created|id` (`path|added|id` for a watched folder).
pub fn uid(st: &Store, table: &str, rowid: &Py) -> Result<String> {
    let (first, when) = if table == "watches" {
        ("path", "added")
    } else {
        ("name", "created")
    };
    let row = db::one(
        st,
        &format!("SELECT uid, {first} AS a, {when} AS b, id FROM {table} WHERE id = ?"),
        std::slice::from_ref(rowid),
    )?;
    if let Some(r) = &row
        && at(r, "uid").truthy()
    {
        return Ok(at(r, "uid").to_str());
    }
    let seed = match &row {
        Some(r) => match (sql_text(at(r, "a")), sql_text(at(r, "id"))) {
            (Some(a), Some(id)) => format!("{a}|{}|{id}", sql_text(at(r, "b")).unwrap_or_default()),
            _ => "None".into(),
        },
        None => rowid.to_str(),
    };
    let uid = head(&sha1_hex(&seed), 32);
    db::exec(
        st,
        &format!("UPDATE {table} SET uid = ? WHERE id = ?"),
        &[s(&uid), rowid.clone()],
    )?;
    Ok(uid)
}

/// (document id, body) for a change noted as (kind, ref); body None: it was deleted.
pub fn build(
    st: &Store,
    self_id: &str,
    kind: &str,
    r: &str,
) -> Result<(Option<String>, Option<Dict>)> {
    if kind == "recgone" {
        let left = db::one(
            st,
            "SELECT id FROM media WHERE content_key = ? ORDER BY id LIMIT 1",
            &[s(r)],
        )?;
        if let Some(l) = left {
            // one copy of the file went; another copy here is the recording now
            return build_rec(st, self_id, at(&l, "id"));
        }
        return Ok((Some(format!("rec:{r}")), None));
    }
    if let Some(base) = kind.strip_suffix("gone") {
        return Ok((Some(format!("{base}:{r}")), None));
    }
    match kind {
        "rec" => build_rec(st, self_id, &int(db_int(&s(r))?)),
        "voice" => {
            let Some(v) = db::one(
                st,
                "SELECT * FROM voices WHERE id = ?",
                &[int(db_int(&s(r))?)],
            )?
            else {
                return Ok((None, None));
            };
            let u = match at(&v, "uid") {
                x if x.truthy() => x.to_str(),
                _ => uid(st, "voices", at(&v, "id"))?,
            };
            let body = d(vec![
                ("type", s("voice")),
                ("uid", s(&u)),
                ("name", at(&v, "name").clone()),
                ("auto", int_or_0(at(&v, "auto"))?),
                ("centroid", b64(at(&v, "centroid"))?),
                ("model", at(&v, "model").clone()),
            ]);
            Ok((Some(format!("voice:{u}")), Some(body)))
        }
        "field" => {
            let Some(f) = db::one(st, "SELECT * FROM fields WHERE name = ?", &[s(r)])? else {
                return Ok((Some(format!("field:{}", pycompat::lower(r))), None));
            };
            let name = at(&f, "name").to_str();
            let body = d(vec![
                ("type", s("field")),
                ("name", at(&f, "name").clone()),
                ("label", at(&f, "label").clone()),
                ("ftype", at(&f, "type").clone()),
                ("options", json_of(at(&f, "options"))),
                ("help", at(&f, "help").clone()),
                (
                    "position",
                    if at(&f, "position").truthy() {
                        at(&f, "position").clone()
                    } else {
                        int(0)
                    },
                ),
            ]);
            Ok((
                Some(format!("field:{}", pycompat::lower(&name))),
                Some(body),
            ))
        }
        "collection" => build_collection(st, r),
        "watch" => {
            let Some(w) = db::one(
                st,
                "SELECT * FROM watches WHERE id = ?",
                &[int(db_int(&s(r))?)],
            )?
            else {
                return Ok((None, None));
            };
            let u = match at(&w, "uid") {
                x if x.truthy() => x.to_str(),
                _ => uid(st, "watches", at(&w, "id"))?,
            };
            let options = match json_of(at(&w, "options")) {
                x if x.truthy() => x,
                _ => Py::Dict(Dict::new()),
            };
            let body = d(vec![
                ("type", s("watch")),
                ("uid", s(&u)),
                ("path", at(&w, "path").clone()),
                ("enabled", int_or_0(at(&w, "enabled"))?),
                ("options", options),
                ("from", s(self_id)),
            ]);
            Ok((Some(format!("watch:{u}")), Some(body)))
        }
        "claim" => {
            let Some(c) = db::one(st, "SELECT * FROM node_claims WHERE fp = ?", &[s(r)])? else {
                return Ok((Some(format!("claim:{r}")), None));
            };
            let body = d(vec![
                ("type", s("claim")),
                ("fp", s(r)),
                ("node", at(&c, "node").clone()),
                ("at", r3(at(&c, "at"))?),
                ("until", r3(at(&c, "until"))?),
            ]);
            Ok((Some(format!("claim:{r}")), Some(body)))
        }
        _ => Ok((None, None)),
    }
}

fn build_collection(st: &Store, r: &str) -> Result<(Option<String>, Option<Dict>)> {
    let Some(c) = db::one(
        st,
        "SELECT * FROM collections WHERE id = ?",
        &[int(db_int(&s(r))?)],
    )?
    else {
        return Ok((None, None));
    };
    let u = match at(&c, "uid") {
        x if x.truthy() => x.to_str(),
        _ => uid(st, "collections", at(&c, "id"))?,
    };
    let rows = db::all(
        st,
        "SELECT m.content_key AS fp, i.how FROM collection_items i JOIN media m ON \
         m.id = i.media_id WHERE i.collection_id = ? AND m.content_key IS NOT NULL \
         ORDER BY m.content_key",
        &[at(&c, "id").clone()],
    )?;
    let mut body = d(vec![
        ("type", s("collection")),
        ("uid", s(&u)),
        ("name", at(&c, "name").clone()),
        ("description", at(&c, "description").clone()),
        ("rules", json_of(at(&c, "rules"))),
        (
            "items",
            Py::List(
                rows.iter()
                    .map(|i| Py::List(vec![at(i, "fp").clone(), at(i, "how").clone()]))
                    .collect(),
            ),
        ),
    ]);
    if at(&c, "voice_policy").truthy() {
        // its voice rule, the voices it names by their uids (the same on every node)
        let mut p = fusion_reads::voicerules::parse(at(&c, "voice_policy"));
        let mut uids = Vec::new();
        for vid in items(get(&p, "chosen")) {
            if let Some(v) = db::one(st, "SELECT id, uid FROM voices WHERE id = ?", &[vid])? {
                uids.push(match at(&v, "uid") {
                    x if x.truthy() => x.clone(),
                    _ => s(uid(st, "voices", at(&v, "id"))?),
                });
            }
        }
        p.insert(s("chosen"), Py::List(uids));
        body.insert(s("voice_policy"), Py::Dict(p));
    }
    Ok((Some(format!("collection:{u}")), Some(body)))
}

/// Python's `<` on the values sorting keys hold (numbers, text, None only equal to None).
fn py_cmp(a: &Py, b: &Py) -> Result<std::cmp::Ordering> {
    use std::cmp::Ordering;
    if a == b {
        return Ok(Ordering::Equal);
    }
    match (a, b) {
        (Py::Str(x), Py::Str(y)) => Ok(x.cmp(y)),
        (Py::List(x), Py::List(y)) => {
            for (p, q) in x.iter().zip(y) {
                if p != q {
                    return py_cmp(p, q);
                }
            }
            Ok(x.len().cmp(&y.len()))
        }
        _ => match (
            fusion_reads::py::number(&bool_num(a)),
            fusion_reads::py::number(&bool_num(b)),
        ) {
            (Some(x), Some(y)) => Ok(x.partial_cmp(&y).unwrap_or(Ordering::Equal)),
            _ => Err(PyError::new(
                "TypeError",
                format!(
                    "'<' not supported between instances of '{}' and '{}'",
                    a.type_name(),
                    b.type_name()
                ),
            )),
        },
    }
}

fn bool_num(v: &Py) -> Py {
    match v {
        Py::Bool(b) => int(i64::from(*b)),
        other => other.clone(),
    }
}

/// `sorted(xs, key=key)`: stable, and a TypeError where Python's would raise one.
fn sorted_by_key(xs: Vec<Py>, key: impl Fn(&Py) -> Vec<Py>) -> Result<Vec<Py>> {
    let mut keyed: Vec<(Py, Py)> = xs.into_iter().map(|x| (Py::List(key(&x)), x)).collect();
    let mut err = None;
    keyed.sort_by(|a, b| match py_cmp(&a.0, &b.0) {
        Ok(o) => o,
        Err(e) => {
            err.get_or_insert(e);
            std::cmp::Ordering::Equal
        }
    });
    match err {
        Some(e) => Err(e),
        None => Ok(keyed.into_iter().map(|(_, x)| x).collect()),
    }
}

fn or0(v: &Py) -> Py {
    if v.truthy() { v.clone() } else { int(0) }
}

fn nth(v: &Py, i: usize) -> Py {
    items(v).get(i).cloned().unwrap_or(Py::None)
}

fn build_rec(st: &Store, self_id: &str, mid: &Py) -> Result<(Option<String>, Option<Dict>)> {
    let Some(mut m) = db::one(
        st,
        "SELECT * FROM media WHERE id = ?",
        std::slice::from_ref(mid),
    )?
    else {
        return Ok((None, None));
    };
    let mut fp = at(&m, "content_key").clone();
    let path = at(&m, "path").to_str();
    if !fp.truthy() && Path::new(&path).is_file() {
        let key = content_key(Path::new(&path), None)
            .map_err(|e| fusion_config::path::os_error(&e, &path))?;
        fp = s(&key);
        db::exec(
            st,
            "UPDATE media SET content_key = ? WHERE id = ?",
            &[fp.clone(), mid.clone()],
        )?;
    }
    if !fp.truthy() {
        return Ok((None, None)); // can't be told apart on another machine
    }
    if db::one(
        st,
        "SELECT 1 FROM media WHERE content_key = ? AND id < ? LIMIT 1",
        &[fp.clone(), mid.clone()],
    )?
    .is_some()
    {
        return Ok((None, None)); // another copy of the same file here is the recording the other nodes know
    }
    if !at(&m, "origin_node").truthy() {
        db::exec(
            st,
            "UPDATE media SET origin_node = ?, origin_path = ? WHERE id = ?",
            &[s(self_id), at(&m, "path").clone(), mid.clone()],
        )?;
        let p = at(&m, "path").clone();
        m.insert(s("origin_node"), s(self_id));
        m.insert(s("origin_path"), p);
    }
    let r = db::one(
        st,
        "SELECT kind, status, language, urdu_share, model, transcript, translation, source, voice_model, \
         edited, updated FROM results WHERE media_id = ?",
        std::slice::from_ref(mid),
    )?;
    let segs = db::all(
        st,
        "SELECT idx, t0, t1, speaker, language, text, translation FROM segments WHERE media_id = ? \
         ORDER BY idx",
        std::slice::from_ref(mid),
    )?;
    let mut sps = db::all(
        st,
        "SELECT sp.label, sp.seconds, sp.turns, sp.centroid, sp.model, sp.grouped, v.uid AS voice, \
         v.id AS vid FROM speakers sp LEFT JOIN voices v ON v.id = sp.voice_id WHERE sp.media_id = ? \
         ORDER BY sp.label",
        std::slice::from_ref(mid),
    )?;
    for sp in &mut sps {
        if at(sp, "vid").truthy() && !at(sp, "voice").truthy() {
            let u = uid(st, "voices", at(sp, "vid"))?;
            sp.insert(s("voice"), s(u));
        }
    }
    let turns = db::all(
        st,
        "SELECT label, t0, t1 FROM turns WHERE media_id = ? ORDER BY t0, label",
        std::slice::from_ref(mid),
    )?;
    let notes = db::all(
        st,
        "SELECT idx, t, text, created FROM notes WHERE media_id = ? AND highlight_id IS NULL",
        std::slice::from_ref(mid),
    )?;
    let marks = db::all(
        st,
        "SELECT id, idx0, off0, idx1, off1, quote, prefix, suffix, color, t0, t1, created \
         FROM highlights WHERE media_id = ?",
        std::slice::from_ref(mid),
    )?;
    let mut said: Vec<(Py, Vec<Py>)> = Vec::new();
    for n in db::all(
        st,
        "SELECT highlight_id, text, created FROM notes WHERE media_id = ? AND \
         highlight_id IS NOT NULL",
        std::slice::from_ref(mid),
    )? {
        let item = Py::List(vec![at(&n, "text").clone(), r3(at(&n, "created"))?]);
        let hid = at(&n, "highlight_id").clone();
        match said.iter_mut().find(|(k, _)| *k == hid) {
            Some((_, v)) => v.push(item),
            None => said.push((hid, vec![item])),
        }
    }
    let fields = db::all(
        st,
        "SELECT f.name, v.value FROM field_values v JOIN fields f ON f.id = v.field_id \
         WHERE v.media_id = ? ORDER BY f.name",
        std::slice::from_ref(mid),
    )?;
    let docs = db::all(
        st,
        "SELECT kind, title, workflow, prompt, model, content, meta, created FROM ai_docs \
         WHERE media_id = ?",
        std::slice::from_ref(mid),
    )?;
    let tags = db::all(
        st,
        "SELECT idx, emotion, events, lang, method FROM line_tags WHERE media_id = ? ORDER BY idx",
        std::slice::from_ref(mid),
    )?;
    let result = match &r {
        None => Py::None,
        Some(r) => {
            let mut out = Dict::new();
            for (k, v) in r.iter() {
                out.insert(
                    k.clone(),
                    if matches!(v, Py::Float(_)) {
                        r3(v)?
                    } else {
                        v.clone()
                    },
                );
            }
            Py::Dict(out)
        }
    };
    let mut seg_rows = Vec::new();
    for x in &segs {
        seg_rows.push(Py::List(vec![
            at(x, "idx").clone(),
            r3(at(x, "t0"))?,
            r3(at(x, "t1"))?,
            at(x, "speaker").clone(),
            at(x, "language").clone(),
            at(x, "text").clone(),
            at(x, "translation").clone(),
        ]));
    }
    let mut speakers = Vec::new();
    for x in &sps {
        speakers.push(Py::Dict(d(vec![
            ("label", at(x, "label").clone()),
            ("seconds", r3(at(x, "seconds"))?),
            ("turns", at(x, "turns").clone()),
            ("centroid", b64(at(x, "centroid"))?),
            ("model", at(x, "model").clone()),
            ("voice", at(x, "voice").clone()),
            ("grouped", int_or_0(at(x, "grouped"))?),
        ])));
    }
    let mut turn_rows = Vec::new();
    for t in &turns {
        turn_rows.push(Py::List(vec![
            at(t, "label").clone(),
            r3(at(t, "t0"))?,
            r3(at(t, "t1"))?,
        ]));
    }
    let mut note_rows = Vec::new();
    for n in &notes {
        note_rows.push(Py::List(vec![
            at(n, "idx").clone(),
            r3(at(n, "t"))?,
            at(n, "text").clone(),
            r3(at(n, "created"))?,
        ]));
    }
    let line_notes = sorted_by_key(note_rows, |n| {
        let first = nth(n, 0);
        vec![
            if matches!(first, Py::None) {
                int(-1)
            } else {
                first
            },
            or0(&nth(n, 1)),
            nth(n, 2),
        ]
    })?;
    let mut field_map = Dict::new();
    for f in &fields {
        field_map.insert(at(f, "name").clone(), at(f, "value").clone());
    }
    let mut hl_rows = Vec::new();
    for x in &marks {
        let notes_of = said
            .iter()
            .find(|(k, _)| k == at(x, "id"))
            .map(|(_, v)| v.clone())
            .unwrap_or_default();
        let notes_of = sorted_by_key(notes_of, |n| vec![or0(&nth(n, 1)), nth(n, 0)])?;
        hl_rows.push(Py::List(vec![
            at(x, "idx0").clone(),
            at(x, "off0").clone(),
            at(x, "idx1").clone(),
            at(x, "off1").clone(),
            at(x, "quote").clone(),
            at(x, "prefix").clone(),
            at(x, "suffix").clone(),
            at(x, "color").clone(),
            r3(at(x, "t0"))?,
            r3(at(x, "t1"))?,
            r3(at(x, "created"))?,
            Py::List(notes_of),
        ]));
    }
    let highlights = sorted_by_key(hl_rows, |h| {
        vec![nth(h, 0), nth(h, 1), nth(h, 2), nth(h, 3), or0(&nth(h, 10))]
    })?;
    let mut doc_rows = Vec::new();
    for x in &docs {
        let mut dd = x.clone();
        dd.insert(s("created"), r3(at(x, "created"))?);
        doc_rows.push(Py::Dict(dd));
    }
    let ai_docs = sorted_by_key(doc_rows, |x| {
        let x = match x {
            Py::Dict(d) => d.clone(),
            _ => Dict::new(),
        };
        let title = at(&x, "title");
        vec![
            or0(at(&x, "created")),
            if title.truthy() { title.clone() } else { s("") },
        ]
    })?;
    let line_tags: Vec<Py> = tags
        .iter()
        .map(|t| {
            Py::List(vec![
                at(t, "idx").clone(),
                at(t, "emotion").clone(),
                at(t, "events").clone(),
                at(t, "lang").clone(),
                at(t, "method").clone(),
            ])
        })
        .collect();
    let mut body = d(vec![
        ("type", s("rec")),
        ("fp", fp.clone()),
        ("name", at(&m, "name").clone()),
        ("ext", at(&m, "ext").clone()),
        ("size", at(&m, "size").clone()),
        ("duration", r3(at(&m, "duration"))?),
        ("dated", r3(at(&m, "dated"))?),
        ("has_video", int_or_0(at(&m, "has_video"))?),
        ("title", at(&m, "title").clone()),
        ("description", at(&m, "description").clone()),
        ("notes", at(&m, "notes").clone()),
        ("date_set", r3(at(&m, "date_set"))?),
        ("chapters", json_of(at(&m, "chapters"))),
        ("descriptive", json_of(at(&m, "descriptive"))),
        ("access", at(&m, "access").clone()),
        ("remote", at(&m, "remote").clone()),
        (
            "origin",
            Py::Dict(d(vec![
                ("node", at(&m, "origin_node").clone()),
                ("path", at(&m, "origin_path").clone()),
            ])),
        ),
        ("result", result),
        ("segments", Py::List(seg_rows)),
        ("speakers", Py::List(speakers)),
        ("turns", Py::List(turn_rows)),
        ("line_notes", Py::List(line_notes)),
        ("fields", Py::Dict(field_map)),
        ("highlights", Py::List(highlights)),
        ("ai_docs", Py::List(ai_docs)),
        ("line_tags", Py::List(line_tags)),
    ]);
    // where it's kept in the default store (every node can play it from there)
    let kept = db::all(
        st,
        "SELECT store, path FROM copies WHERE media_id = ? AND path IS NOT NULL AND \
         error IS NULL ORDER BY store",
        std::slice::from_ref(mid),
    )
    .unwrap_or_default();
    if !kept.is_empty() {
        body.insert(
            s("copies"),
            Py::List(
                kept.iter()
                    .map(|c| Py::List(vec![at(c, "store").clone(), at(c, "path").clone()]))
                    .collect(),
            ),
        );
    }
    Ok((Some(format!("rec:{}", fp.to_str())), Some(body)))
}

// --------------------------------------------------------------------------------- the feed

fn next_seq(st: &Store) -> Result<Py> {
    db::scalar(st, "SELECT COALESCE(MAX(seq), 0) + 1 FROM node_docs", &[])
}

/// Documents per transaction while publishing.
pub const PUBLISH_CHUNK: usize = 25;
/// ... or seconds: then it's committed, so other writers get their turn.
pub const PUBLISH_HOLD: f64 = 0.5;

/// The stores publishing now (one publish at a time per connection).
static PUBLISHING: Mutex<Vec<u64>> = Mutex::new(Vec::new());

/// One change at a time on a connection. Everything a node does writes through the same one: two pulls (this node's,
/// and the one the other asks for), publishing, claims, a node's status. Without a turn each, one's commit or rollback
/// ends another's transaction halfway. Hold it from a change's first write to its commit or rollback; a thread that
/// has it already may take it again.
pub struct Turn {
    held: Option<(u64, Arc<Taken>)>,
}

#[derive(Default)]
struct Taken {
    taken: Mutex<bool>,
    free: std::sync::Condvar,
}

thread_local! {
    static MINE: std::cell::RefCell<Vec<u64>> = const { std::cell::RefCell::new(Vec::new()) };
}

pub fn turn(st: &Store) -> Turn {
    static ALL: Mutex<Vec<(u64, std::sync::Weak<Taken>)>> = Mutex::new(Vec::new());
    if MINE.with_borrow(|m| m.contains(&st.id)) {
        return Turn { held: None };
    }
    let t = {
        let mut all = lock(&ALL);
        all.retain(|(_, w)| w.strong_count() > 0);
        match all
            .iter()
            .find(|(id, _)| *id == st.id)
            .and_then(|(_, w)| w.upgrade())
        {
            Some(t) => t,
            None => {
                let t = Arc::new(Taken::default());
                all.push((st.id, Arc::downgrade(&t)));
                t
            }
        }
    };
    let mut taken = lock(&t.taken);
    while *taken {
        taken = t.free.wait(taken).unwrap_or_else(|e| e.into_inner());
    }
    *taken = true;
    drop(taken);
    MINE.with_borrow_mut(|m| m.push(st.id));
    Turn {
        held: Some((st.id, t)),
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        if let Some((id, t)) = self.held.take() {
            MINE.with_borrow_mut(|m| m.retain(|x| *x != id));
            *lock(&t.taken) = false;
            t.free.notify_one();
        }
    }
}

fn rollback(st: &Store) {
    let _ = st.with(|d| d.rollback());
}

fn note_busy(st: &Store, doing: &str) {
    fusion_reads::logs::info(&format!(
        "nodes: {} (tried again with the next sync)",
        busy(st, doing).message
    ));
}

/// Turn what changed into new revisions (a change that changed nothing makes none), in short
/// transactions. `seconds`: stop after about that long. A busy catalogue stops it (logged); the rest
/// is published with the next sync.
pub fn publish(st: &Store, self_id: &str, limit: i64, seconds: Option<f64>) -> Result<i64> {
    {
        let mut p = lock(&PUBLISHING);
        if p.contains(&st.id) {
            return Ok(0);
        }
        p.push(st.id);
    }
    let out = publish_now(st, self_id, limit, seconds);
    lock(&PUBLISHING).retain(|x| *x != st.id);
    out
}

fn publish_now(st: &Store, self_id: &str, limit: i64, seconds: Option<f64>) -> Result<i64> {
    if let Err(e) = ensure(st) {
        if !is_busy(&e.message) {
            return Err(e);
        }
        let _turn = turn(st);
        rollback(st);
        note_busy(st, "publishing");
        return Ok(0);
    }
    let rows = db::rows(
        st,
        "SELECT kind, ref FROM node_dirty LIMIT ?",
        &[int(limit)],
    )?;
    let mut made = 0;
    let mut n = 0;
    let start = Instant::now();
    let mut began = start;
    let mut held = Some(turn(st));
    let mut go = || -> Result<()> {
        for row in &rows {
            let kind = row.first().map(Py::to_str).unwrap_or_default();
            let r = row.get(1).map(Py::to_str).unwrap_or_default();
            let (doc_id, body) = build(st, self_id, &kind, &r)?;
            db::exec(
                st,
                "DELETE FROM node_dirty WHERE kind = ? AND ref = ?",
                &[
                    row.first().cloned().unwrap_or(Py::None),
                    row.get(1).cloned().unwrap_or(Py::None),
                ],
            )?;
            if let Some(doc_id) = doc_id {
                made += put_local(st, &doc_id, body.map(Py::Dict).as_ref())?;
            }
            n += 1;
            if n >= PUBLISH_CHUNK || began.elapsed().as_secs_f64() > PUBLISH_HOLD {
                db::commit(st)?;
                // (others' changes in between)
                held = None;
                held = Some(turn(st));
                n = 0;
                began = Instant::now();
                if seconds.is_some_and(|t| began.duration_since(start).as_secs_f64() > t) {
                    break;
                }
            }
        }
        db::commit(st)
    };
    if let Err(e) = go() {
        if !is_busy(&e.message) {
            return Err(e);
        }
        rollback(st); // this chunk's marks stay: published next time
        note_busy(st, "publishing");
    }
    Ok(made)
}

/// A new revision of a document here, unless it's the same as the one here.
pub fn put_local(st: &Store, doc_id: &str, body: Option<&Py>) -> Result<i64> {
    let cur = db::one(
        st,
        "SELECT rev, revs, deleted FROM node_docs WHERE id = ?",
        &[s(doc_id)],
    )?;
    if body.is_none() && cur.as_ref().is_none_or(|c| at(c, "deleted").truthy()) {
        return Ok(0);
    }
    let hash = match body {
        Some(b) => h(b)?,
        None => "0".repeat(16),
    };
    if let Some(c) = &cur {
        let rev = at(c, "rev").to_str();
        if split_rev(&rev)?.1 == hash && at(c, "deleted").truthy() == body.is_none() {
            return Ok(0);
        }
    }
    let rev = match &cur {
        Some(c) => format!("{}-{hash}", gen_of(&at(c, "rev").to_str())? + 1),
        None => format!("1-{hash}"),
    };
    let mut revs = vec![s(&rev)];
    if let Some(c) = &cur {
        let old = items(&db::loads(at(c, "revs")).unwrap_or(Py::None));
        revs.extend(old.into_iter().take(63));
    }
    let text = match body {
        Some(b) => s(canonical(b)?),
        None => Py::None,
    };
    let seq = next_seq(st)?;
    db::exec(
        st,
        "INSERT INTO node_docs(id, rev, revs, body, deleted, seq) VALUES (?, ?, ?, ?, ?, ?) \
         ON CONFLICT(id) DO UPDATE SET rev = excluded.rev, revs = excluded.revs, body = excluded.body, \
         deleted = excluded.deleted, seq = excluded.seq",
        &[
            s(doc_id),
            s(&rev),
            s(db::dumps(&Py::List(revs))),
            text,
            int(i64::from(body.is_none())),
            seq,
        ],
    )?;
    Ok(1)
}

/// The changes feed after `since`.
pub fn changes(st: &Store, since: i64, limit: i64) -> Result<Dict> {
    let mut rows = db::all(
        st,
        "SELECT id, rev, revs, deleted, seq FROM node_docs WHERE seq > ? ORDER BY seq LIMIT ?",
        &[int(since), int(limit + 1)],
    )?;
    let more = rows.len() as i64 > limit;
    rows.truncate(usize::try_from(limit.max(0)).unwrap_or(0));
    let last = rows
        .last()
        .map_or_else(|| int(since), |r| at(r, "seq").clone());
    let out: Vec<Py> = rows
        .iter()
        .map(|r| {
            Py::Dict(d(vec![
                ("id", at(r, "id").clone()),
                ("rev", at(r, "rev").clone()),
                ("revs", db::loads(at(r, "revs")).unwrap_or(Py::None)),
                ("deleted", Py::Bool(at(r, "deleted").truthy())),
            ]))
        })
        .collect();
    Ok(d(vec![
        ("rows", Py::List(out)),
        ("last", last),
        ("more", Py::Bool(more)),
    ]))
}

/// The documents with these ids, as stored here.
pub fn docs(st: &Store, ids: &[Py]) -> Result<Vec<Py>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let marks = vec!["?"; ids.len()].join(", ");
    let rows = db::all(
        st,
        &format!("SELECT id, rev, revs, body, deleted FROM node_docs WHERE id IN ({marks})"),
        ids,
    )?;
    Ok(rows
        .iter()
        .map(|r| {
            Py::Dict(d(vec![
                ("id", at(r, "id").clone()),
                ("rev", at(r, "rev").clone()),
                ("revs", db::loads(at(r, "revs")).unwrap_or(Py::None)),
                ("deleted", Py::Bool(at(r, "deleted").truthy())),
                (
                    "body",
                    if at(r, "body").truthy() {
                        db::loads(at(r, "body")).unwrap_or(Py::None)
                    } else {
                        Py::None
                    },
                ),
            ]))
        })
        .collect())
}

/// A document here, as `decide` reads it: its revision and history.
pub struct Local {
    pub rev: Py,
    pub revs: Vec<Py>,
    pub body: Py,
}

/// take | keep | same | take-conflict | keep-conflict
pub fn decide(local: Option<&Local>, incoming: &Dict) -> Result<&'static str> {
    let Some(local) = local else {
        return Ok("take");
    };
    let rev = need(incoming, "rev")?;
    if local.rev == *rev {
        return Ok("same");
    }
    let theirs = items(need(incoming, "revs")?);
    if theirs.contains(&local.rev) {
        return Ok("take");
    }
    if local.revs.contains(rev) {
        return Ok("keep");
    }
    let (mine, rev) = (local.rev.to_str(), rev.to_str());
    Ok(if winner(&mine, &rev)? == rev {
        "take-conflict"
    } else {
        "keep-conflict"
    })
}

// --------------------------------------------------------------------------------- applying

/// Where another node's files are here: `[{"there": "/mnt/nas", "here": "/Volumes/nas"}]`.
#[derive(Clone, Debug, Default)]
pub struct PathMap {
    pairs: Vec<(String, String)>,
}

impl PathMap {
    pub fn new(pairs: &Py) -> PathMap {
        let mut out: Vec<(String, String)> = items(pairs)
            .iter()
            .filter_map(|p| match p {
                Py::Dict(p) => {
                    let (there, here) = (get(p, "there"), get(p, "here"));
                    (there.truthy() && here.truthy()).then(|| {
                        (
                            there.to_str().trim_end_matches('/').to_string(),
                            here.to_str().trim_end_matches('/').to_string(),
                        )
                    })
                }
                _ => None,
            })
            .collect();
        out.sort_by_key(|p| std::cmp::Reverse(p.0.chars().count()));
        PathMap { pairs: out }
    }

    pub fn here(&self, path: &str) -> Option<String> {
        self.pairs.iter().find_map(|(there, here)| {
            (path == there || path.starts_with(&format!("{there}/")))
                .then(|| format!("{here}{}", &path[there.len()..]))
        })
    }

    pub fn there(&self, path: &str) -> Option<String> {
        self.pairs.iter().find_map(|(there, here)| {
            (path == here || path.starts_with(&format!("{here}/")))
                .then(|| format!("{there}{}", &path[here.len()..]))
        })
    }
}

fn placeholder(uid: &str) -> String {
    format!("Voice {}", head(uid, 6))
}

fn is_placeholder(doc_id: &str, body: &Py) -> bool {
    match body {
        Py::Dict(b) if !b.is_empty() => {
            doc_id.starts_with("voice:") && *get(b, "name") == s(placeholder(&skip(doc_id, 6)))
        }
        _ => false,
    }
}

/// `list(dict.fromkeys(xs))`.
fn unique(xs: Vec<Py>) -> Vec<Py> {
    let mut out: Vec<Py> = Vec::with_capacity(xs.len());
    for x in xs {
        if !out.contains(&x) {
            out.push(x);
        }
    }
    out
}

/// Bring one document here (deciding against what's here first). Returns what happened.
pub fn apply(
    st: &Store,
    doc: &Dict,
    peer_id: &str,
    paths: &PathMap,
    self_id: &str,
) -> Result<String> {
    let id = need(doc, "id")?.to_str();
    let local = db::one(
        st,
        "SELECT rev, revs, body, deleted FROM node_docs WHERE id = ?",
        &[s(&id)],
    )?
    .map(|l| Local {
        rev: at(&l, "rev").clone(),
        revs: items(&db::loads(at(&l, "revs")).unwrap_or(Py::None)),
        body: at(&l, "body").clone(),
    });
    let mut what = decide(local.as_ref(), doc)?;
    if what == "same" || what == "keep" {
        return Ok(what.into());
    }
    let body = get(doc, "body").clone();
    if let Some(l) = &local
        && id.starts_with("voice:")
    {
        // a stand-in name never wins over a real one
        let mine = if l.body.truthy() {
            db::loads(&l.body).unwrap_or(Py::None)
        } else {
            Py::None
        };
        if what == "keep-conflict" && is_placeholder(&id, &mine) && !is_placeholder(&id, &body) {
            what = "take-conflict";
        } else if what == "take-conflict"
            && is_placeholder(&id, &body)
            && mine.truthy()
            && !is_placeholder(&id, &mine)
        {
            what = "keep-conflict";
        }
    }
    let short = head(peer_id, 7);
    let their_revs = items(need(doc, "revs")?);
    if what == "keep-conflict" {
        // ours wins: theirs goes to History; our revision now counts theirs as an ancestor
        let l = local
            .as_ref()
            .ok_or_else(|| PyError::new("TypeError", "'NoneType' object is not subscriptable"))?;
        if id.starts_with("rec:") && body.truthy() {
            keep_version(
                st,
                &body,
                &format!("Their version from another node ({short}), not kept"),
            )?;
        }
        let mut revs = vec![l.rev.clone()];
        let rest: Vec<Py> = l
            .revs
            .iter()
            .skip(1)
            .cloned()
            .chain(their_revs.iter().cloned())
            .collect();
        revs.extend(rest.into_iter().filter(|r| *r != l.rev).take(63));
        let seq = next_seq(st)?;
        db::exec(
            st,
            "UPDATE node_docs SET revs = ?, seq = ? WHERE id = ?",
            &[s(db::dumps(&Py::List(unique(revs)))), seq, s(&id)],
        )?;
        db::commit(st)?;
        return Ok(what.into());
    }
    if what == "take-conflict"
        && let Some(l) = &local
        && l.body.truthy()
        && id.starts_with("rec:")
    {
        let theirs = db::loads(&l.body).unwrap_or(Py::None);
        keep_version(
            st,
            &theirs,
            &format!("This node's version before a sync with {short}"),
        )?;
    }
    let kind = id.split(':').next().unwrap_or_default().to_string();
    let deleted = get(doc, "deleted").truthy();
    let gone = |b: &Py| if deleted { Py::None } else { b.clone() };
    let dirty: Vec<(String, Py)> = match kind.as_str() {
        "rec" => apply_rec(st, &skip(&id, 4), &gone(&body), paths, peer_id)?,
        "voice" => apply_voice(st, &skip(&id, 6), &gone(&body))?,
        "field" => apply_field(st, &gone(&body), &skip(&id, 6))?,
        "collection" => apply_collection(st, &skip(&id, 11), &gone(&body))?,
        "watch" => apply_watch(st, &skip(&id, 6), &gone(&body), paths, self_id)?,
        "claim" => {
            let fp = skip(&id, 6);
            match &body {
                Py::Dict(b) if !deleted && !b.is_empty() => {
                    db::exec(
                        st,
                        "INSERT INTO node_claims(fp, node, at, until) VALUES (?, ?, ?, ?) ON CONFLICT(fp) DO \
                         UPDATE SET node = excluded.node, at = excluded.at, until = excluded.until",
                        &[
                            need(b, "fp")?.clone(),
                            need(b, "node")?.clone(),
                            need(b, "at")?.clone(),
                            need(b, "until")?.clone(),
                        ],
                    )?;
                }
                _ => {
                    db::exec(st, "DELETE FROM node_claims WHERE fp = ?", &[s(&fp)])?;
                }
            }
            vec![("claim".into(), s(fp))]
        }
        _ => Vec::new(),
    };
    let mut revs = their_revs;
    if let Some(l) = &local
        && what == "take-conflict"
    {
        revs.push(l.rev.clone());
    }
    let mut revs = unique(revs);
    revs.truncate(64);
    let text = if body.truthy() {
        s(canonical(&body)?)
    } else {
        Py::None
    };
    let seq = next_seq(st)?;
    db::exec(
        st,
        "INSERT INTO node_docs(id, rev, revs, body, deleted, seq) VALUES (?, ?, ?, ?, ?, ?) \
         ON CONFLICT(id) DO UPDATE SET rev = excluded.rev, revs = excluded.revs, body = excluded.body, \
         deleted = excluded.deleted, seq = excluded.seq",
        &[
            s(&id),
            need(doc, "rev")?.clone(),
            s(db::dumps(&Py::List(revs))),
            text,
            int(i64::from(deleted)),
            seq,
        ],
    )?;
    for (k, r) in dirty {
        // what applying it touched isn't a change of ours
        db::exec(
            st,
            "DELETE FROM node_dirty WHERE kind = ? AND ref = ?",
            &[s(k), s(r.to_str())],
        )?;
    }
    db::commit(st)?;
    Ok(what.into())
}

fn keep_version(st: &Store, body: &Py, label: &str) -> Result<()> {
    let Py::Dict(b) = body else {
        return Ok(());
    };
    let Some(m) = db::one(
        st,
        "SELECT id FROM media WHERE content_key = ? ORDER BY id LIMIT 1",
        &[get(b, "fp").clone()],
    )?
    else {
        return Ok(());
    };
    let rows: Vec<Dict> = items(get(b, "segments"))
        .iter()
        .map(|x| {
            d(vec![
                ("idx", nth(x, 0)),
                ("t0", nth(x, 1)),
                ("t1", nth(x, 2)),
                ("speaker", nth(x, 3)),
                ("language", nth(x, 4)),
                ("text", nth(x, 5)),
                ("translation", nth(x, 6)),
            ])
        })
        .collect();
    let mid = db_int(at(&m, "id"))?;
    fusion_reads::versions::snapshot(st, mid, label, "sync", Some(rows), None)?;
    Ok(())
}

fn voice_id(st: &Store, u: &Py) -> Result<Py> {
    if !u.truthy() {
        return Ok(Py::None);
    }
    if let Some(v) = db::one(
        st,
        "SELECT id FROM voices WHERE uid = ?",
        std::slice::from_ref(u),
    )? {
        return Ok(at(&v, "id").clone());
    }
    let done = db::exec(
        st,
        "INSERT INTO voices(name, auto, uid, created, updated) VALUES (?, 1, ?, ?, ?)",
        &[
            s(placeholder(&u.to_str())),
            u.clone(),
            Py::Float(clock::time()),
            Py::Float(clock::time()),
        ],
    )?;
    // a stand-in until the voice's own document comes: never published from here
    db::exec(
        st,
        "DELETE FROM node_dirty WHERE kind = 'voice' AND ref = ?",
        &[s(done.lastrowid.to_string())],
    )?;
    Ok(int(done.lastrowid))
}

/// The stand-in voice a recording's speaker gets until the voice's own document comes.
pub fn stand_in_voice(st: &Store, u: &str) -> Result<Py> {
    voice_id(st, &s(u))
}

fn dumps_or_none(v: &Py) -> Py {
    if matches!(v, Py::None) {
        Py::None
    } else {
        s(db::dumps(v))
    }
}

fn row_of(head: &Py, x: &Py) -> Vec<Py> {
    let mut out = vec![head.clone()];
    out.extend(items(x));
    out
}

fn as_dict(v: &Py) -> Dict {
    match v {
        Py::Dict(d) => d.clone(),
        _ => Dict::new(),
    }
}

fn apply_rec(
    st: &Store,
    fp: &str,
    body: &Py,
    paths: &PathMap,
    peer_id: &str,
) -> Result<Vec<(String, Py)>> {
    let m = db::one(
        st,
        "SELECT id, path FROM media WHERE content_key = ? ORDER BY id LIMIT 1",
        &[s(fp)],
    )?;
    let Py::Dict(body) = body else {
        if let Some(m) = m {
            db::exec(
                st,
                "DELETE FROM media WHERE id = ?",
                &[at(&m, "id").clone()],
            )?;
            return Ok(vec![
                ("recgone".into(), s(fp)),
                ("rec".into(), at(&m, "id").clone()),
            ]);
        }
        return Ok(vec![("recgone".into(), s(fp))]);
    };
    let origin = as_dict(get(body, "origin"));
    let mid: Py = match m {
        Some(m) => at(&m, "id").clone(),
        None => {
            let op = match get(&origin, "path") {
                x if x.truthy() => x.to_str(),
                _ => String::new(),
            };
            // sent from here to be transcribed there: the recording here
            let mine = crate::sends::sent_path(st, fp)?;
            let here = match mine {
                Some(p) => Some(p),
                None if !op.is_empty() => Some(
                    paths
                        .here(&op)
                        .filter(|m| !m.is_empty())
                        .unwrap_or_else(|| op.clone()),
                ),
                None => None,
            };
            let path = match here {
                Some(h) if Path::new(&h).is_file() => h,
                _ => {
                    let node = match get(&origin, "node") {
                        x if x.truthy() => x.to_str(),
                        _ => peer_id.to_string(),
                    };
                    format!("node:{}:{op}", head(&node, 7))
                }
            };
            if let Some(dup) = db::one(st, "SELECT id FROM media WHERE path = ?", &[s(&path)])? {
                db::exec(
                    st,
                    "UPDATE media SET content_key = ? WHERE id = ?",
                    &[s(fp), at(&dup, "id").clone()],
                )?;
                at(&dup, "id").clone()
            } else {
                let p_text = [get(&origin, "path"), get(body, "name")]
                    .into_iter()
                    .find(|v| v.truthy())
                    .map_or_else(|| fp.to_string(), Py::to_str);
                let p = PurePath::new(&p_text);
                let name = match get(body, "name") {
                    x if x.truthy() => x.clone(),
                    _ => s(p.name()),
                };
                let dir = if path.starts_with("node:") {
                    p.parent().to_string()
                } else {
                    PurePath::new(&path).parent().to_string()
                };
                let inserted = db::exec(
                    st,
                    "INSERT INTO media(path, name, ext, dir, size, duration, has_video, dated, content_key, first_seen) \
                     VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                    &[
                        s(&path),
                        name,
                        get(body, "ext").clone(),
                        s(dir),
                        get(body, "size").clone(),
                        get(body, "duration").clone(),
                        get(body, "has_video").clone(),
                        get(body, "dated").clone(),
                        s(fp),
                        Py::Float(clock::time()),
                    ],
                );
                match inserted {
                    Ok(done) => int(done.lastrowid),
                    // that path is taken after all (it differs only in a way the lookup missed)
                    Err(e) if e.message.contains("UNIQUE") => {
                        let Some(row) = db::one(
                            st,
                            "SELECT id FROM media WHERE path = ? OR lower(path) = lower(?) LIMIT 1",
                            &[s(&path), s(&path)],
                        )?
                        else {
                            return Err(e);
                        };
                        db::exec(
                            st,
                            "UPDATE media SET content_key = ? WHERE id = ?",
                            &[s(fp), at(&row, "id").clone()],
                        )?;
                        at(&row, "id").clone()
                    }
                    Err(e) => return Err(e),
                }
            }
        }
    };
    db::exec(
        st,
        "UPDATE media SET title = ?, description = ?, notes = ?, date_set = ?, dated = COALESCE(?, dated), chapters = ?, \
         descriptive = ?, access = ?, remote = ?, duration = COALESCE(?, duration), origin_node = ?, origin_path = ?, \
         extra_at = NULL WHERE id = ?",
        &[
            get(body, "title").clone(),
            get(body, "description").clone(),
            get(body, "notes").clone(),
            get(body, "date_set").clone(),
            get(body, "dated").clone(),
            dumps_or_none(get(body, "chapters")),
            dumps_or_none(get(body, "descriptive")),
            get(body, "access").clone(),
            get(body, "remote").clone(),
            get(body, "duration").clone(),
            get(&origin, "node").clone(),
            get(&origin, "path").clone(),
            mid.clone(),
        ],
    )?;
    db::exec(
        st,
        "DELETE FROM results WHERE media_id = ?",
        std::slice::from_ref(&mid),
    )?;
    if let Py::Dict(r) = get(body, "result")
        && !r.is_empty()
    {
        let mut args = vec![mid.clone()];
        for k in [
            "kind",
            "status",
            "language",
            "urdu_share",
            "model",
            "transcript",
            "translation",
            "source",
            "voice_model",
            "edited",
            "updated",
        ] {
            args.push(get(r, k).clone());
        }
        db::exec(
            st,
            "INSERT INTO results(media_id, kind, status, language, urdu_share, model, transcript, translation, source, \
             voice_model, edited, updated) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            &args,
        )?;
    }
    db::exec(
        st,
        "DELETE FROM segments WHERE media_id = ?",
        std::slice::from_ref(&mid),
    )?;
    let segs: Vec<Vec<Py>> = items(get(body, "segments"))
        .iter()
        .map(|x| row_of(&mid, x))
        .collect();
    db::many(
        st,
        "INSERT INTO segments(media_id, idx, t0, t1, speaker, language, text, translation) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
        &segs,
    )?;
    db::exec(
        st,
        "DELETE FROM speakers WHERE media_id = ?",
        std::slice::from_ref(&mid),
    )?;
    for x in items(get(body, "speakers")) {
        let x = as_dict(&x);
        let voice = voice_id(st, get(&x, "voice"))?;
        db::exec(
            st,
            "INSERT INTO speakers(media_id, label, seconds, turns, centroid, model, voice_id, grouped) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
            &[
                mid.clone(),
                need(&x, "label")?.clone(),
                get(&x, "seconds").clone(),
                get(&x, "turns").clone(),
                unb64(x.get_str("centroid"))?,
                get(&x, "model").clone(),
                voice,
                x.get_str("grouped").cloned().unwrap_or_else(|| int(1)),
            ],
        )?;
    }
    db::exec(
        st,
        "DELETE FROM turns WHERE media_id = ?",
        std::slice::from_ref(&mid),
    )?;
    let turns: Vec<Vec<Py>> = items(get(body, "turns"))
        .iter()
        .map(|x| row_of(&mid, x))
        .collect();
    db::many(
        st,
        "INSERT INTO turns(media_id, label, t0, t1) VALUES (?, ?, ?, ?)",
        &turns,
    )?;
    db::exec(
        st,
        "DELETE FROM notes WHERE media_id = ?",
        std::slice::from_ref(&mid),
    )?;
    db::exec(
        st,
        "DELETE FROM highlights WHERE media_id = ?",
        std::slice::from_ref(&mid),
    )?;
    let notes: Vec<Vec<Py>> = items(get(body, "line_notes"))
        .iter()
        .map(|n| {
            vec![
                mid.clone(),
                nth(n, 0),
                nth(n, 1),
                nth(n, 2),
                nth(n, 3),
                nth(n, 3),
            ]
        })
        .collect();
    db::many(
        st,
        "INSERT INTO notes(media_id, idx, t, text, created, updated) VALUES (?, ?, ?, ?, ?, ?)",
        &notes,
    )?;
    for hl in items(get(body, "highlights")) {
        let parts = items(&hl);
        let mut args = vec![mid.clone()];
        args.extend((0..11).map(|i| parts.get(i).cloned().unwrap_or(Py::None)));
        args.push(nth(&hl, 10));
        let hid = db::exec(
            st,
            "INSERT INTO highlights(media_id, idx0, off0, idx1, off1, quote, prefix, suffix, color, t0, t1, created, \
             updated) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            &args,
        )?
        .lastrowid;
        let said: Vec<Vec<Py>> = items(&nth(&hl, 11))
            .iter()
            .map(|n| {
                vec![
                    mid.clone(),
                    nth(&hl, 0),
                    nth(&hl, 8),
                    nth(n, 0),
                    nth(n, 1),
                    nth(n, 1),
                    int(hid),
                ]
            })
            .collect();
        db::many(
            st,
            "INSERT INTO notes(media_id, idx, t, text, created, updated, highlight_id) VALUES (?, ?, ?, ?, ?, ?, ?)",
            &said,
        )?;
    }
    db::exec(
        st,
        "DELETE FROM field_values WHERE media_id = ?",
        std::slice::from_ref(&mid),
    )?;
    if let Py::Dict(fields) = get(body, "fields") {
        for (name, value) in fields.iter() {
            let fid = match db::one(
                st,
                "SELECT id FROM fields WHERE name = ?",
                std::slice::from_ref(name),
            )? {
                Some(f) => at(&f, "id").clone(),
                None => int(db::exec(
                    st,
                    "INSERT INTO fields(name, label, type, created) VALUES (?, ?, 'text', ?)",
                    &[name.clone(), name.clone(), Py::Float(clock::time())],
                )?
                .lastrowid),
            };
            db::exec(
                st,
                "INSERT INTO field_values(media_id, field_id, value, updated) VALUES (?, ?, ?, ?)",
                &[mid.clone(), fid, value.clone(), Py::Float(clock::time())],
            )?;
        }
    }
    db::exec(
        st,
        "DELETE FROM ai_docs WHERE media_id = ?",
        std::slice::from_ref(&mid),
    )?;
    for x in items(get(body, "ai_docs")) {
        let x = as_dict(&x);
        let mut args = vec![mid.clone()];
        for k in [
            "kind", "title", "workflow", "prompt", "model", "content", "meta", "created",
        ] {
            args.push(get(&x, k).clone());
        }
        db::exec(
            st,
            "INSERT INTO ai_docs(media_id, kind, title, workflow, prompt, model, content, meta, created) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
            &args,
        )?;
    }
    db::exec(
        st,
        "DELETE FROM line_tags WHERE media_id = ?",
        std::slice::from_ref(&mid),
    )?;
    let tags: Vec<Vec<Py>> = items(get(body, "line_tags"))
        .iter()
        .map(|x| row_of(&mid, x))
        .collect();
    db::many(
        st,
        "INSERT INTO line_tags(media_id, idx, emotion, events, lang, method) VALUES (?, ?, ?, ?, ?, ?)",
        &tags,
    )?;
    for c in items(get(body, "copies")) {
        // copies in the default store another node made
        db::exec(
            st,
            "INSERT INTO copies(media_id, store, path, at) VALUES (?, ?, ?, ?) ON CONFLICT(media_id, \
             store) DO UPDATE SET path = excluded.path, error = NULL",
            &[
                mid.clone(),
                nth(&c, 0),
                nth(&c, 1),
                Py::Float(clock::time()),
            ],
        )?;
    }
    Ok(vec![("rec".into(), mid)])
}

fn apply_voice(st: &Store, u: &str, body: &Py) -> Result<Vec<(String, Py)>> {
    let v = db::one(st, "SELECT id FROM voices WHERE uid = ?", &[s(u)])?;
    let Py::Dict(body) = body else {
        if let Some(v) = &v {
            db::exec(
                st,
                "DELETE FROM voices WHERE id = ?",
                &[at(v, "id").clone()],
            )?;
        }
        let mut out = vec![("voicegone".to_string(), s(u))];
        if let Some(v) = v {
            out.push(("voice".into(), at(&v, "id").clone()));
        }
        return Ok(out);
    };
    let name = need(body, "name")?.clone();
    let same_name = db::one(
        st,
        "SELECT id, uid FROM voices WHERE name = ? AND (uid IS NULL OR uid != ?)",
        &[name.clone(), s(u)],
    )?;
    let auto = body.get_str("auto").cloned().unwrap_or_else(|| int(0));
    if let Some(same) = &same_name
        && v.is_none()
    {
        // the same person named on both nodes while apart: one voice, the smaller uid
        let theirs = match at(same, "uid") {
            x if x.truthy() => x.to_str(),
            _ => u.to_string(),
        };
        let keep = if theirs.as_str() < u {
            theirs
        } else {
            u.to_string()
        };
        db::exec(
            st,
            "UPDATE voices SET uid = ?, centroid = ?, model = ?, auto = ? WHERE id = ?",
            &[
                s(&keep),
                unb64(body.get_str("centroid"))?,
                get(body, "model").clone(),
                auto,
                at(same, "id").clone(),
            ],
        )?;
        if keep != u {
            return Ok(Vec::new()); // ours stays: it gets published under the kept uid
        }
        return Ok(vec![("voice".into(), at(same, "id").clone())]);
    }
    if let Some(same) = &same_name {
        db::exec(
            st,
            "UPDATE voices SET name = name || ' (' || substr(uid, 1, 4) || ')' WHERE id = ?",
            &[at(same, "id").clone()],
        )?;
    }
    if let Some(v) = &v {
        db::exec(
            st,
            "UPDATE voices SET name = ?, auto = ?, centroid = ?, model = ?, updated = ? WHERE id = ?",
            &[
                name,
                auto,
                unb64(body.get_str("centroid"))?,
                get(body, "model").clone(),
                Py::Float(clock::time()),
                at(v, "id").clone(),
            ],
        )?;
        return Ok(vec![("voice".into(), at(v, "id").clone())]);
    }
    let done = db::exec(
        st,
        "INSERT INTO voices(name, auto, centroid, model, uid, created, updated) VALUES (?, ?, ?, ?, ?, ?, ?)",
        &[
            name,
            auto,
            unb64(body.get_str("centroid"))?,
            get(body, "model").clone(),
            s(u),
            Py::Float(clock::time()),
            Py::Float(clock::time()),
        ],
    )?;
    Ok(vec![("voice".into(), int(done.lastrowid))])
}

fn apply_field(st: &Store, body: &Py, name: &str) -> Result<Vec<(String, Py)>> {
    let Py::Dict(body) = body else {
        db::exec(st, "DELETE FROM fields WHERE name = ?", &[s(name)])?;
        return Ok(vec![("fieldgone".into(), s(name))]);
    };
    let opts = dumps_or_none(get(body, "options"));
    let ftype = match get(body, "ftype") {
        x if x.truthy() => x.clone(),
        _ => s("text"),
    };
    db::exec(
        st,
        "INSERT INTO fields(name, label, type, options, help, position, created) VALUES (?, ?, ?, ?, ?, ?, ?) \
         ON CONFLICT(name) DO UPDATE SET label = excluded.label, type = excluded.type, \
         options = excluded.options, help = excluded.help, position = excluded.position",
        &[
            need(body, "name")?.clone(),
            get(body, "label").clone(),
            ftype,
            opts,
            get(body, "help").clone(),
            body.get_str("position").cloned().unwrap_or_else(|| int(0)),
            Py::Float(clock::time()),
        ],
    )?;
    Ok(vec![("field".into(), need(body, "name")?.clone())])
}

fn apply_collection(st: &Store, u: &str, body: &Py) -> Result<Vec<(String, Py)>> {
    let mut c = db::one(st, "SELECT id FROM collections WHERE uid = ?", &[s(u)])?;
    let Py::Dict(body) = body else {
        if let Some(c) = &c {
            db::exec(
                st,
                "DELETE FROM collections WHERE id = ?",
                &[at(c, "id").clone()],
            )?;
        }
        return Ok(vec![("collectiongone".into(), s(u))]);
    };
    let rules = dumps_or_none(get(body, "rules"));
    let name = need(body, "name")?.clone();
    let clash = db::one(
        st,
        "SELECT id FROM collections WHERE name = ? AND (uid IS NULL OR uid != ?)",
        &[name.clone(), s(u)],
    )?;
    if let Some(clash) = clash
        && c.is_none()
    {
        db::exec(
            st,
            "UPDATE collections SET uid = ? WHERE id = ?",
            &[s(u), at(&clash, "id").clone()],
        )?;
        c = Some(clash);
    }
    let cid = match &c {
        Some(c) => {
            db::exec(
                st,
                "UPDATE collections SET name = ?, description = ?, rules = ?, updated = ?, revision = -1 \
                 WHERE id = ?",
                &[
                    name,
                    get(body, "description").clone(),
                    rules,
                    Py::Float(clock::time()),
                    at(c, "id").clone(),
                ],
            )?;
            at(c, "id").clone()
        }
        None => int(db::exec(
            st,
            "INSERT INTO collections(name, description, rules, created, updated, uid) \
                 VALUES (?, ?, ?, ?, ?, ?)",
            &[
                name,
                get(body, "description").clone(),
                rules,
                Py::Float(clock::time()),
                Py::Float(clock::time()),
                s(u),
            ],
        )?
        .lastrowid),
    };
    if let Some(policy) = body.get_str("voice_policy") {
        let mut p = fusion_reads::voicerules::parse(policy);
        let mut ids = Vec::new();
        for x in items(get(&as_dict(policy), "chosen")) {
            if let Some(v) = db::one(st, "SELECT id FROM voices WHERE uid = ?", &[x])? {
                ids.push(at(&v, "id").clone());
            }
        }
        p.insert(s("chosen"), Py::List(ids));
        db::exec(
            st,
            "UPDATE collections SET voice_policy = ? WHERE id = ?",
            &[s(db::dumps(&Py::Dict(p))), cid.clone()],
        )?;
    }
    db::exec(
        st,
        "DELETE FROM collection_items WHERE collection_id = ?",
        std::slice::from_ref(&cid),
    )?;
    for it in items(get(body, "items")) {
        let (fp, how) = (nth(&it, 0), nth(&it, 1));
        if let Some(m) = db::one(
            st,
            "SELECT id FROM media WHERE content_key = ? ORDER BY id LIMIT 1",
            &[fp],
        )? {
            db::exec(
                st,
                "INSERT OR REPLACE INTO collection_items(collection_id, media_id, how, at) \
                 VALUES (?, ?, ?, ?)",
                &[
                    cid.clone(),
                    at(&m, "id").clone(),
                    how,
                    Py::Float(clock::time()),
                ],
            )?;
        }
    }
    Ok(vec![("collection".into(), cid)])
}

fn apply_watch(
    st: &Store,
    u: &str,
    body: &Py,
    paths: &PathMap,
    self_id: &str,
) -> Result<Vec<(String, Py)>> {
    let w = db::one(st, "SELECT id FROM watches WHERE uid = ?", &[s(u)])?;
    let Py::Dict(body) = body else {
        if let Some(w) = &w {
            db::exec(
                st,
                "DELETE FROM watches WHERE id = ?",
                &[at(w, "id").clone()],
            )?;
        }
        return Ok(vec![("watchgone".into(), s(u))]);
    };
    let mut path = need(body, "path")?.to_str();
    let mut note = Py::None;
    let options = get(body, "options");
    let nodes = match options {
        Py::Dict(o) => get(o, "nodes").clone(),
        _ => Py::None,
    };
    // `not nodes or self_id in nodes`
    let for_us = !nodes.truthy()
        || match &nodes {
            Py::Str(t) => t.contains(self_id),
            Py::Dict(n) => n.get_str(self_id).is_some(),
            other => items(other).contains(&s(self_id)),
        };
    if !fusion_reads::storage::is_remote(&path, None) || Path::new(&path).is_dir() {
        let mapped = paths
            .here(&path)
            .filter(|m| !m.is_empty())
            .unwrap_or_else(|| path.clone());
        if !Path::new(&mapped).is_dir() && for_us {
            note = s(format!(
                "not reachable on this node ({path}): map the path in Nodes"
            ));
        }
        path = mapped;
    }
    let enabled = if matches!(note, Py::None) && for_us {
        db_int(body.get_str("enabled").unwrap_or(&int(1)))?
    } else {
        0
    };
    let empty = Py::Dict(Dict::new());
    let opts = s(db::dumps(if options.truthy() { options } else { &empty }));
    if let Some(w) = &w {
        db::exec(
            st,
            "UPDATE watches SET path = ?, enabled = ?, options = ?, note = ? WHERE id = ?",
            &[s(&path), int(enabled), opts, note, at(w, "id").clone()],
        )?;
        return Ok(vec![("watch".into(), at(w, "id").clone())]);
    }
    if let Some(clash) = db::one(st, "SELECT id FROM watches WHERE path = ?", &[s(&path)])? {
        db::exec(
            st,
            "UPDATE watches SET uid = ?, options = ?, note = ? WHERE id = ?",
            &[s(u), opts, note, at(&clash, "id").clone()],
        )?;
        return Ok(vec![("watch".into(), at(&clash, "id").clone())]);
    }
    let done = db::exec(
        st,
        "INSERT INTO watches(path, enabled, options, added, note, uid) VALUES (?, ?, ?, ?, ?, ?)",
        &[
            s(&path),
            int(enabled),
            opts,
            Py::Float(clock::time()),
            note,
            s(u),
        ],
    )?;
    Ok(vec![("watch".into(), int(done.lastrowid))])
}

// --------------------------------------------------------------------------------- claims

/// A node that can't be reached goes on with the files it claimed: its claims hold this much longer (ADR-156).
const AWAY_HOURS: f64 = 24.0;

/// Claim a file for this node; false when another node holds a live claim on it.
pub fn claim(st: &Store, fp: &str, self_id: &str, hours: f64) -> Result<bool> {
    ensure(st)?;
    let _turn = turn(st);
    let now = clock::time();
    if let Some(c) = db::one(
        st,
        "SELECT node, until FROM node_claims WHERE fp = ?",
        &[s(fp)],
    )? && *at(&c, "node") != s(self_id)
    {
        let until = db_float(&or0(at(&c, "until")))?;
        let away = || -> Result<bool> {
            let p = db::one(
                st,
                "SELECT last_seen FROM peers WHERE id = ?",
                &[at(&c, "node").clone()],
            )?;
            Ok(match p {
                Some(p) => db_float(&or0(at(&p, "last_seen")))? < now - 900.0,
                None => false,
            })
        };
        if until > now || (until + AWAY_HOURS * 3600.0 > now && away()?) {
            return Ok(false);
        }
    }
    db::exec(
        st,
        "INSERT INTO node_claims(fp, node, at, until) VALUES (?, ?, ?, ?) ON CONFLICT(fp) DO UPDATE \
         SET node = excluded.node, at = excluded.at, until = excluded.until",
        &[
            s(fp),
            s(self_id),
            Py::Float(now),
            Py::Float(now + hours * 3600.0),
        ],
    )?;
    db::commit(st)?;
    Ok(true)
}

// --------------------------------------------------------------------------------- a sync

/// Runs blocking catalogue work off the async threads.
pub async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| PyError::new("RuntimeError", e.to_string()))?
}

/// Answers another node's replication requests: changes, get, hello.
pub fn handler(st: Arc<Store>, self_id: String) -> Handler {
    Arc::new(move |msg: Dict| {
        let (st, self_id) = (st.clone(), self_id.clone());
        Box::pin(async move { handle(st, self_id, msg).await })
    })
}

pub async fn handle(st: Arc<Store>, self_id: String, msg: Dict) -> Result<Dict> {
    let t = get(&msg, "t").clone();
    match t.str_value() {
        Some("changes") => {
            let since = db_int(&or0(get(&msg, "since")))?;
            let limit = db_int(&match get(&msg, "limit") {
                x if x.truthy() => x.clone(),
                _ => int(500),
            })?
            .min(2000);
            blocking(move || {
                // (in time for the request; a busy catalogue: what was published already is served)
                publish(&st, &self_id, 5000, Some(30.0))?;
                changes(&st, since, limit)
            })
            .await
        }
        Some("get") => {
            let ids: Vec<Py> = items(get(&msg, "ids")).into_iter().take(2000).collect();
            let out = blocking(move || docs(&st, &ids)).await?;
            Ok(d(vec![("docs", Py::List(out))]))
        }
        Some("hello") => Ok(d(vec![("node", s(self_id))])),
        _ => Ok(d(vec![(
            "error",
            s(format!("unknown request {}", t.repr())),
        )])),
    }
}

/// One document; one that can't be brought here doesn't stop the rest: it's noted, and tried again
/// with the next sync (and logged, with why).
pub fn apply_safely(
    st: &Store,
    doc: &Dict,
    peer_id: &str,
    paths: &PathMap,
    self_id: &str,
) -> Result<String> {
    let _turn = turn(st);
    let tried = apply(st, doc, peer_id, paths, self_id).and_then(|what| {
        db::exec(
            st,
            "DELETE FROM node_retry WHERE peer = ? AND id = ?",
            &[s(peer_id), get(doc, "id").clone()],
        )?;
        Ok(what)
    });
    let e = match tried {
        Ok(what) => return Ok(what),
        Err(e) => e,
    };
    rollback(st);
    if is_busy(&e.message) {
        // the catalogue, not this document: stop here, it comes with the next sync
        return Err(busy(st, "taking changes"));
    }
    fusion_reads::logs::warning(&format!(
        "sync with {}: couldn't bring {} here: {}",
        head(peer_id, 7),
        get(doc, "id").to_str(),
        described(&e)
    ));
    db::exec(
        st,
        "INSERT INTO node_retry(peer, id, error, at, tries) VALUES (?, ?, ?, ?, 1) \
         ON CONFLICT(peer, id) DO UPDATE SET error = excluded.error, at = excluded.at, \
         tries = node_retry.tries + 1",
        &[
            s(peer_id),
            get(doc, "id").clone(),
            s(head(&described(&e), 500)),
            Py::Float(clock::time()),
        ],
    )?;
    db::commit(st)?;
    Ok("failed".into())
}

fn order_of(doc: &Py) -> i64 {
    let id = match doc {
        Py::Dict(d) => get(d, "id").to_str(),
        _ => String::new(),
    };
    match id.split(':').next().unwrap_or_default() {
        "voice" => 0,
        "field" => 1,
        "rec" => 2,
        "collection" => 3,
        "watch" => 4,
        "claim" => 5,
        _ => 9,
    }
}

/// What happened to each document of a pull: take, keep, take-conflict, failed, busy...
pub type Counts = Vec<(String, i64)>;

pub fn bump(counts: &mut Counts, what: &str) {
    match counts.iter_mut().find(|(k, _)| k == what) {
        Some((_, n)) => *n += 1,
        None => counts.push((what.to_string(), 1)),
    }
}

pub fn counts_dict(counts: &Counts) -> Dict {
    let mut out = Dict::new();
    for (k, n) in counts {
        out.insert(s(k), int(*n));
    }
    out
}

/// Recordings that came only in part, or not at all, while their document says they're here: up to December 2026 two
/// pulls at once could undo each other's work ([`turn`]). Brought again from the document itself, once for each node.
/// How many.
fn mend(st: &Store, peer_id: &str, paths: &PathMap) -> Result<usize> {
    let done = s(format!("node_mended:{peer_id}"));
    if db::one(
        st,
        "SELECT 1 FROM meta WHERE key = ?",
        std::slice::from_ref(&done),
    )?
    .is_some()
    {
        return Ok(0);
    }
    // one changed or deleted here since has a mark: that's this node's own change, never undone
    let part = db::rows(
        st,
        "WITH m AS (SELECT content_key AS fp, MIN(id) AS id FROM media WHERE content_key IS NOT NULL GROUP BY content_key), \
         seg AS (SELECT media_id, COUNT(*) AS n FROM segments GROUP BY media_id), \
         spk AS (SELECT media_id, COUNT(*) AS n FROM speakers GROUP BY media_id) \
         SELECT n.id, m.id FROM node_docs n LEFT JOIN m ON m.fp = substr(n.id, 5) \
         LEFT JOIN seg ON seg.media_id = m.id LEFT JOIN spk ON spk.media_id = m.id \
         LEFT JOIN results r ON r.media_id = m.id \
         WHERE n.id LIKE 'rec:%' AND NOT n.deleted AND n.body IS NOT NULL \
         AND (m.id IS NULL \
              OR (r.media_id IS NULL AND COALESCE(json_extract(n.body, '$.result'), '{}') != '{}') \
              OR COALESCE(seg.n, 0) < COALESCE(json_array_length(n.body, '$.segments'), 0) \
              OR COALESCE(spk.n, 0) < COALESCE(json_array_length(n.body, '$.speakers'), 0)) \
         AND NOT EXISTS (SELECT 1 FROM node_dirty WHERE (kind = 'recgone' AND ref = substr(n.id, 5)) \
                         OR (kind = 'rec' AND ref = CAST(m.id AS TEXT))) \
         AND (json_extract(n.body, '$.origin.node') = ? \
              OR COALESCE(json_extract(n.body, '$.origin.node'), '') NOT IN (SELECT id FROM peers))",
        &[s(peer_id)],
    )?;
    let mut mended = 0;
    let taken = |body: &Py| -> Result<bool> {
        let op = get(&as_dict(get(&as_dict(body), "origin")), "path").to_str();
        let here = paths.here(&op).unwrap_or_else(|| op.clone());
        let n = db::scalar(
            st,
            "SELECT COUNT(*) FROM media WHERE path IN (?, ?)",
            &[s(op), s(here)],
        )?;
        Ok(n != int(0))
    };
    for row in &part {
        let id = row.first().map(Py::to_str).unwrap_or_default();
        let _turn = turn(st);
        let tried = (|| -> Result<bool> {
            let Some(l) = db::one(
                st,
                "SELECT body FROM node_docs WHERE id = ? AND NOT deleted",
                &[s(&id)],
            )?
            else {
                return Ok(false);
            };
            let body = db::loads(at(&l, "body")).unwrap_or(Py::None);
            if !body.truthy() {
                return Ok(false);
            }
            // (its file is here with other contents: this document is of what it was before)
            if matches!(row.get(1), Some(Py::None)) && taken(&body)? {
                return Ok(false);
            }
            for (k, r) in apply_rec(st, &skip(&id, 4), &body, paths, peer_id)? {
                db::exec(
                    st,
                    "DELETE FROM node_dirty WHERE kind = ? AND ref = ?",
                    &[s(k), s(r.to_str())],
                )?;
            }
            db::commit(st)?;
            Ok(true)
        })();
        match tried {
            Ok(true) => mended += 1,
            Ok(false) => {}
            Err(e) => {
                rollback(st);
                if is_busy(&e.message) {
                    return Err(busy(st, "bringing back what came in part"));
                }
                fusion_reads::logs::warning(&format!(
                    "sync with {}: {id} came only in part, and couldn't be brought again: {}",
                    head(peer_id, 7),
                    described(&e)
                ));
            }
        }
    }
    let _turn = turn(st);
    db::exec(
        st,
        "INSERT INTO meta(key, value) VALUES (?, '1') ON CONFLICT(key) DO NOTHING",
        &[done],
    )?;
    db::commit(st)?;
    if mended > 0 {
        fusion_reads::logs::info(&format!(
            "sync with {}: {mended} recordings that had come only in part are whole again",
            head(peer_id, 7)
        ));
    }
    Ok(mended)
}

/// Everything the other node changed since last time, brought here (and what failed to come last
/// time). A catalogue too busy to write stops it: what came over stays, `counts["busy"]` says so
/// and `notes` gets why.
/// `feed` is the name its changes feed is remembered by ([`crate::turn::Turns::feed`]).
pub async fn pull(
    st: &Arc<Store>,
    session: &Session,
    (peer_id, feed): (&str, &str),
    self_id: &str,
    paths: &PathMap,
    notes: Option<&mut Vec<String>>,
) -> Result<Counts> {
    let mut counts = Counts::new();
    match pull_now(st, session, (peer_id, feed), self_id, paths, &mut counts).await {
        Ok(()) => Ok(counts),
        Err(e) => {
            if e.kind != "Busy" && !is_busy(&e.message) {
                return Err(e);
            }
            let st2 = st.clone();
            blocking(move || {
                let _turn = turn(&st2);
                rollback(&st2);
                Ok(())
            })
            .await?;
            let why = if e.kind == "Busy" {
                e.message
            } else {
                busy(st, "taking changes").message
            };
            fusion_reads::logs::info(&format!(
                "sync with {}: stopped for now, {why} (the rest comes with the next sync)",
                head(peer_id, 7)
            ));
            bump(&mut counts, "busy");
            if let Some(n) = notes {
                n.push(why);
            }
            Ok(counts)
        }
    }
}

async fn bring(
    st: &Arc<Store>,
    got: Vec<Py>,
    peer_id: &str,
    self_id: &str,
    paths: &PathMap,
    counts: &mut Counts,
) -> Result<()> {
    let mut got = got;
    got.sort_by_key(order_of);
    let (st, peer, me, paths) = (
        st.clone(),
        peer_id.to_string(),
        self_id.to_string(),
        paths.clone(),
    );
    let (whats, stopped) = blocking(move || {
        let mut out = Vec::new();
        for doc in &got {
            match apply_safely(&st, &as_dict(doc), &peer, &paths, &me) {
                Ok(what) => out.push(what),
                Err(e) => return Ok((out, Some(e))),
            }
        }
        Ok((out, None))
    })
    .await?;
    for what in whats {
        bump(counts, &what);
    }
    stopped.map_or(Ok(()), Err)
}

async fn pull_now(
    st: &Arc<Store>,
    session: &Session,
    (peer_id, feed): (&str, &str),
    self_id: &str,
    paths: &PathMap,
    counts: &mut Counts,
) -> Result<()> {
    let (st2, peer, maps) = (st.clone(), peer_id.to_string(), paths.clone());
    blocking(move || {
        ensure(&st2)?;
        mend(&st2, &peer, &maps)
    })
    .await?;
    let (st2, peer, feed_id) = (st.clone(), peer_id.to_string(), feed.to_string());
    let feed_id2 = feed_id.clone();
    let (mut since, again) = blocking(move || {
        ensure(&st2)?;
        let row = db::one(
            &st2,
            "SELECT since FROM node_checkpoints WHERE peer = ?",
            &[s(&feed_id2)],
        )?;
        let since = row.map_or(Ok(0), |r| db_int(at(&r, "since")))?;
        let again: Vec<Py> = db::all(
            &st2,
            "SELECT id FROM node_retry WHERE peer = ? AND tries < 50 LIMIT 500",
            &[s(&peer)],
        )?
        .iter()
        .map(|r| at(r, "id").clone())
        .collect();
        Ok((since, again))
    })
    .await?;
    if !again.is_empty() {
        let got = session
            .request(d(vec![("t", s("get")), ("ids", Py::List(again))]), 600.0)
            .await?;
        bring(
            st,
            items(need(&got, "docs")?),
            peer_id,
            self_id,
            paths,
            counts,
        )
        .await?;
    }
    loop {
        let feed = session
            .request(
                d(vec![
                    ("t", s("changes")),
                    ("since", int(since)),
                    ("limit", int(500)),
                ]),
                120.0,
            )
            .await?;
        let rows = items(need(&feed, "rows")?);
        let st2 = st.clone();
        let want: Vec<Py> = blocking(move || {
            let mut want = Vec::new();
            for r in &rows {
                let r = as_dict(r);
                let id = need(&r, "id")?.clone();
                let local = db::one(
                    &st2,
                    "SELECT rev, revs FROM node_docs WHERE id = ?",
                    std::slice::from_ref(&id),
                )?
                .map(|l| Local {
                    rev: at(&l, "rev").clone(),
                    revs: items(&db::loads(at(&l, "revs")).unwrap_or(Py::None)),
                    body: Py::None,
                });
                let what = decide(local.as_ref(), &r)?;
                if what != "same" && what != "keep" {
                    want.push(id);
                }
            }
            Ok(want)
        })
        .await?;
        // voices and fields first: recordings refer to them
        for chunk in want.chunks(200) {
            let got = session
                .request(
                    d(vec![("t", s("get")), ("ids", Py::List(chunk.to_vec()))]),
                    600.0,
                )
                .await?;
            bring(
                st,
                items(need(&got, "docs")?),
                peer_id,
                self_id,
                paths,
                counts,
            )
            .await?;
        }
        since = db_int(need(&feed, "last")?)?;
        let (st2, peer) = (st.clone(), feed_id.clone());
        blocking(move || {
            let _turn = turn(&st2);
            db::exec(
                &st2,
                "INSERT INTO node_checkpoints(peer, since, at) VALUES (?, ?, ?) ON CONFLICT(peer) DO \
                 UPDATE SET since = excluded.since, at = excluded.at",
                &[s(&peer), int(since), Py::Float(clock::time())],
            )?;
            db::commit(&st2)
        })
        .await?;
        if !need(&feed, "more")?.truthy() {
            break;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn revisions() {
        assert_eq!(winner("2-aa", "1-ff").unwrap(), "2-aa");
        assert_eq!(winner("2-aa", "2-ab").unwrap(), "2-ab");
        assert_eq!(winner("2-aa", "2-aa").unwrap(), "2-aa");
        let mut b = Dict::new();
        b.insert(s("b"), Py::Float(1.5));
        b.insert(s("a"), s("ü"));
        assert_eq!(canonical(&Py::Dict(b)).unwrap(), "{\"a\":\"ü\",\"b\":1.5}");
    }

    #[test]
    fn path_maps() {
        let mut p = Dict::new();
        p.insert(s("there"), s("/Users/a/NAS"));
        p.insert(s("here"), s("/mnt/nas/"));
        let m = PathMap::new(&Py::List(vec![Py::Dict(p)]));
        assert_eq!(
            m.here("/Users/a/NAS/calls/x.m4a").as_deref(),
            Some("/mnt/nas/calls/x.m4a")
        );
        assert_eq!(m.here("/Users/a/NASA/x"), None);
        assert_eq!(m.there("/mnt/nas/y").as_deref(), Some("/Users/a/NAS/y"));
    }

    #[test]
    fn a_node_that_is_away_keeps_its_claims_longer() {
        let h = std::env::temp_dir().join(format!("fusion-claims-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&h);
        std::fs::create_dir_all(&h).unwrap();
        let db = h.join("a.db").to_string_lossy().into_owned();
        let st = Store::new(&db).unwrap().open().unwrap();
        ensure(&st).unwrap();
        let now = clock::time();
        let seen = |ago: f64, over: f64| {
            db::exec(
                &st,
                "INSERT OR REPLACE INTO peers(id, pubkey, last_seen) VALUES ('GPU', 'k', ?)",
                &[Py::Float(now - ago)],
            )
            .unwrap();
            db::exec(
                &st,
                "INSERT OR REPLACE INTO node_claims(fp, node, until) VALUES ('f', 'GPU', ?)",
                &[Py::Float(now - over)],
            )
            .unwrap();
        };
        // its claim ran out an hour ago, and it can't be reached: it's still at it
        seen(3600.0, 3600.0);
        assert!(!claim(&st, "f", "MAC", 1.0).unwrap());
        // but not for ever
        seen(90_000.0, AWAY_HOURS * 3600.0 + 1.0);
        assert!(claim(&st, "f", "MAC", 1.0).unwrap());
        // one that was here a minute ago gave it up
        seen(60.0, 3600.0);
        assert!(claim(&st, "f", "MAC", 1.0).unwrap());
        let _ = std::fs::remove_dir_all(&h);
    }

    /// Two pulls of the same changes at once (this node's, and the one the other node asked for), while the node's
    /// status is written and given up: every recording comes whole, at the first try.
    #[test]
    fn two_pulls_at_once_dont_break_each_other() {
        let h = std::env::temp_dir().join(format!("fusion-pulls-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&h);
        std::fs::create_dir_all(&h).unwrap();
        let open = |n: &str| {
            let st = Store::new(&h.join(n).to_string_lossy())
                .unwrap()
                .open()
                .unwrap();
            ensure(&st).unwrap();
            st
        };
        let (there, here) = (open("there.db"), open("here.db"));
        let many = 60;
        for i in 1..=many {
            for (sql, args) in [
                (
                    "INSERT INTO media(id, path, name, content_key, first_seen) VALUES (?, ?, 'call', ?, 1)",
                    vec![int(i), s(format!("/calls/{i}.m4a")), s(format!("{i:040x}"))],
                ),
                (
                    "INSERT INTO results(media_id, kind, status, transcript) VALUES (?, 'speech', 'done', 'hello')",
                    vec![int(i)],
                ),
                (
                    "INSERT INTO segments(media_id, idx, t0, t1, text) VALUES (?, 0, 0, 1, 'hello')",
                    vec![int(i)],
                ),
                (
                    "INSERT INTO speakers(media_id, label, seconds, turns) VALUES (?, 'S1', 1, 1)",
                    vec![int(i)],
                ),
            ] {
                db::exec(&there, sql, &args).unwrap();
            }
        }
        db::commit(&there).unwrap();
        publish(&there, "THERE", 5000, None).unwrap();
        let ids: Vec<Py> = (1..=many).map(|i| s(format!("rec:{i:040x}"))).collect();
        let got = docs(&there, &ids).unwrap();
        assert_eq!(got.len(), ids.len());
        db::exec(
            &here,
            "INSERT INTO peers(id, pubkey) VALUES ('THERE', 'k')",
            &[],
        )
        .unwrap();
        db::commit(&here).unwrap();

        let paths = PathMap::new(&Py::None);
        let failed = std::sync::atomic::AtomicUsize::new(0);
        let over = std::sync::atomic::AtomicBool::new(false);
        let seqcst = std::sync::atomic::Ordering::SeqCst;
        std::thread::scope(|sc| {
            let pulls: Vec<_> = (0..2)
                .map(|_| {
                    sc.spawn(|| {
                        for doc in &got {
                            let what = apply_safely(&here, &as_dict(doc), "THERE", &paths, "HERE");
                            if !["take", "same"].contains(&what.unwrap_or_default().as_str()) {
                                failed.fetch_add(1, seqcst);
                            }
                        }
                    })
                })
                .collect();
            sc.spawn(|| {
                while !over.load(seqcst) {
                    let _turn = turn(&here);
                    db::exec(
                        &here,
                        "UPDATE peers SET status = 'online' WHERE id = 'THERE'",
                        &[],
                    )
                    .unwrap();
                    rollback(&here);
                }
            });
            for p in pulls {
                p.join().unwrap();
            }
            over.store(true, seqcst);
        });
        assert_eq!(failed.load(seqcst), 0, "documents that couldn't be brought");
        for table in ["media", "results", "segments", "speakers"] {
            let n = db::scalar(&here, &format!("SELECT COUNT(*) FROM {table}"), &[]).unwrap();
            assert_eq!(n, int(many), "{table}");
        }

        // what an older Fusion left: one gone, one without its result, one without its speaker; and one deleted here
        for sql in [
            "DELETE FROM media WHERE id IN (1, 4)",
            "DELETE FROM results WHERE media_id = 2",
            "DELETE FROM speakers WHERE media_id = 3",
            "UPDATE media SET content_key = 'newer', path = '/calls/5.m4a' WHERE id = 5",
            "DELETE FROM node_dirty WHERE ref != printf('%040x', 4)",
        ] {
            db::exec(&here, sql, &[]).unwrap();
        }
        db::commit(&here).unwrap();
        let count =
            |table: &str| db::scalar(&here, &format!("SELECT COUNT(*) FROM {table}"), &[]).unwrap();
        assert_eq!(mend(&here, "THERE", &paths).unwrap(), 3);
        for table in ["media", "results", "segments", "speakers"] {
            assert_eq!(count(table), int(many - 1), "{table}");
        }
        let kept = "SELECT content_key FROM media WHERE path = '/calls/5.m4a'";
        assert_eq!(db::scalar(&here, kept, &[]).unwrap(), s("newer"));
        // it stays deleted, nothing brought back is sent as a change of this node's, and it's done once
        let marks = db::rows(&here, "SELECT kind, ref FROM node_dirty", &[]).unwrap();
        assert!(
            !marks.is_empty() && marks.iter().all(|m| m[1] == s(format!("{:040x}", 4))),
            "{marks:?}"
        );
        db::exec(&here, "DELETE FROM results WHERE media_id = 2", &[]).unwrap();
        db::commit(&here).unwrap();
        assert_eq!(mend(&here, "THERE", &paths).unwrap(), 0);
        let _ = std::fs::remove_dir_all(&h);
    }
}
