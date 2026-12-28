//! Fusion's metadata in the archive's copies (ADR-120). Every file the default store gets (recordings, and since
//! ADR-120 pictures, videos, sounds and documents of their own) is first written to a staging file with Fusion's
//! record inside it as XMP (fusion-xmp: internal ids, lineage, tags, people, homes, collections, the original's
//! SHA-256), then that staging file goes to the store; a format Fusion can't write inside gets the copy byte for
//! byte and `<copy>.xmp` beside it. The owner's original is only read. Each copy is noted in `archive_copies` with
//! the original's SHA-256, its format, and whether the metadata is inside or beside it.
//!
//! The staging file sits in `<home>/archive-staging` and is removed after each copy; when it can't be written (a
//! full disk), the original goes to the store as before, without the metadata, and the log says so.

use std::path::{Path, PathBuf};

use fusion_catalogue::extend::{Column, Schema, Step};
use fusion_catalogue::{Store, clock};
use fusion_config::{PyError, Result};
use fusion_reads::db::{self, at};
use fusion_reads::py::{int, s, str_or_empty};
use fusion_reads::storage as ST;
use fusion_xmp::{Person, Place, Record};
use pycompat::{Dict, Py};

/// The meta key a catalogue with the archive's own table has.
pub const KEY: &str = "fusion_archive";

const V1: &str = r#"
CREATE TABLE IF NOT EXISTS archive_copies (
  resource_id INTEGER NOT NULL REFERENCES resources(id) ON DELETE CASCADE,
  store TEXT NOT NULL,                -- the default store it went to (remote: or remote:folder)
  path TEXT,                          -- where in it
  size INTEGER,                       -- the copy's size
  sha256 TEXT,                        -- the ORIGINAL's SHA-256, read while the copy was made
  original_size INTEGER,
  format TEXT,                        -- jpeg|png|mp4|wav|mp3|pdf: the XMP is inside; NULL: beside it (<copy>.xmp)
  why TEXT,                           -- why it isn't inside
  at REAL, error TEXT, tries INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY (resource_id, store));
CREATE INDEX IF NOT EXISTS archive_copies_path ON archive_copies(store, path);
"#;

/// v2: what each copy carries, so a copy is written again when its tags, people, homes or collections change:
/// `record` is a fingerprint of the record inside it (see [`fingerprint`]), `checked` when it was last compared.
const V2: &str = "CREATE INDEX IF NOT EXISTS archive_copies_store ON archive_copies(store);";

const STEPS: &[Step] = &[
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
];
const COLUMNS: &[Column] = &[
    (2, "archive_copies", "record", "TEXT"),
    (2, "archive_copies", "checked", "REAL"),
];

pub const SCHEMA: Schema = Schema {
    key: KEY,
    steps: STEPS,
    columns: COLUMNS,
};

/// The kinds of file the default store takes beside recordings (their own files, not parts of others).
pub const KINDS: [&str; 4] = ["image", "video", "audio", "document"];

pub(crate) fn has_table(st: &Store, name: &str) -> Result<bool> {
    Ok(db::one(
        st,
        "SELECT 1 AS x FROM sqlite_master WHERE type = 'table' AND name = ?",
        &[s(name)],
    )?
    .is_some())
}

fn text(v: &Py) -> Option<String> {
    let t = str_or_empty(v);
    (!t.is_empty()).then_some(t)
}

/// Fusion's record of a file: the resource behind a recording (`media_id`) or the resource itself.
pub fn record_of(
    st: &Store,
    media_id: Option<i64>,
    resource_id: Option<i64>,
    original: &Path,
) -> Result<Record> {
    let mut rec = Record {
        media_id,
        resource_id,
        original_path: original.to_string_lossy().to_string(),
        original_name: original
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default(),
        archived_at: fusion_xmp::iso_utc(clock::time()),
        tool: format!("Fusion {}", fusion_config::VERSION),
        ..Record::default()
    };
    if let Some(m) = media_id {
        rec.kind = "audio".into();
        if let Some(r) = db::one(
            st,
            "SELECT content_key, dated FROM media WHERE id = ?",
            &[int(m)],
        )
        .ok()
        .flatten()
        {
            rec.content_key = text(at(&r, "content_key"));
            rec.dated = fusion_reads::py::number(at(&r, "dated")).map(fusion_xmp::iso_utc);
        }
    }
    let resources = has_table(st, "resources")?;
    if resources {
        let row = match (resource_id, media_id) {
            (Some(id), _) => db::one(st, "SELECT * FROM resources WHERE id = ?", &[int(id)])?,
            (None, Some(m)) => {
                db::one(st, "SELECT * FROM resources WHERE media_id = ?", &[int(m)])?
            }
            _ => None,
        };
        if let Some(r) = row {
            rec.resource_id = db::i(at(&r, "id"));
            rec.resource_uid = text(at(&r, "uid"));
            if let Some(k) = text(at(&r, "kind")) {
                rec.kind = k;
            }
            rec.origin = text(at(&r, "origin"));
            rec.title = text(at(&r, "title"));
            if rec.content_key.is_none() {
                rec.content_key = text(at(&r, "content_key"));
            }
            if let Some(d) = fusion_reads::py::number(at(&r, "dated")) {
                rec.dated = Some(fusion_xmp::iso_utc(d));
            }
            if let Some(p) = db::i(at(&r, "parent_id")) {
                rec.parent_uid = db::one(st, "SELECT uid FROM resources WHERE id = ?", &[int(p)])?
                    .and_then(|x| text(at(&x, "uid")));
            }
        }
    }
    let rid = rec.resource_id;
    // tags: the person's own facts row (ADR-066)
    if let Some(id) = rid
        && has_table(st, "resource_facts")?
    {
        for r in db::all(
            st,
            "SELECT data FROM resource_facts WHERE resource_id = ? AND source = 'user' ORDER BY at",
            &[int(id)],
        )? {
            if let Ok(Py::Dict(d)) = pycompat::json_loads(&at(&r, "data").to_str())
                && let Some(Py::List(tags)) = d.get(&s("tags"))
            {
                for t in tags {
                    let t = t.to_str();
                    if !t.is_empty() && !rec.tags.contains(&t) {
                        rec.tags.push(t);
                    }
                }
            }
        }
    }
    // people: one person record (a `voices` row) by voice, face or a tag; only people the owner named
    let add = |rec: &mut Record, rows: Vec<Dict>, how: &str| {
        for r in rows {
            let (Some(id), Some(name)) = (db::i(at(&r, "id")), text(at(&r, "name"))) else {
                continue;
            };
            if !rec.people.iter().any(|p| p.id == id && p.how == how) {
                rec.people.push(Person {
                    id,
                    name,
                    how: how.into(),
                });
            }
        }
    };
    if let Some(m) = media_id {
        let rows = db::all(
            st,
            "SELECT DISTINCT v.id, v.name FROM speakers sp JOIN voices v ON v.id = sp.voice_id WHERE sp.media_id = ? \
             AND COALESCE(v.auto, 0) = 0 ORDER BY v.name",
            &[int(m)],
        )?;
        add(&mut rec, rows, "voice");
    }
    if let Some(id) = rid {
        if has_table(st, "face_prints")? {
            let rows = db::all(
                st,
                "SELECT DISTINCT v.id, v.name FROM face_prints f JOIN voices v ON v.id = f.voice_id WHERE \
                 f.resource_id = ? AND COALESCE(v.auto, 0) = 0 ORDER BY v.name",
                &[int(id)],
            )?;
            add(&mut rec, rows, "face");
        }
        // a voice a workflow heard in it (a recording's own speakers are above)
        if has_table(st, "voice_prints")? {
            let rows = db::all(
                st,
                "SELECT DISTINCT v.id, v.name FROM voice_prints p JOIN voices v ON v.id = p.voice_id WHERE \
                 p.resource_id = ? AND COALESCE(v.auto, 0) = 0 ORDER BY v.name",
                &[int(id)],
            )?;
            add(&mut rec, rows, "voice");
        }
        if has_table(st, "tagged_people")? {
            let rows = db::all(
                st,
                "SELECT DISTINCT v.id, v.name FROM tagged_people t JOIN voices v ON v.id = t.voice_id WHERE \
                 t.resource_id = ? ORDER BY v.name",
                &[int(id)],
            )?;
            add(&mut rec, rows, "tagged");
        }
    }
    // homes (ADR-097): filed as m<media id> or x<resource id>, confirmed
    if has_table(st, "filings")? && has_table(st, "homes")? {
        let mut targets = Vec::new();
        if let Some(m) = media_id {
            targets.push(format!("m{m}"));
        }
        if let Some(id) = rid {
            targets.push(format!("x{id}"));
        }
        for t in targets {
            for r in db::all(
                st,
                "SELECT h.id, h.name, h.kind FROM filings f JOIN homes h ON h.id = f.home_id WHERE f.target = ? \
                 AND f.confirmed = 1",
                &[s(&t)],
            )? {
                let Some(id) = db::i(at(&r, "id")) else {
                    continue;
                };
                if !rec.homes.iter().any(|h| h.id == id) {
                    rec.homes.push(Place {
                        id,
                        name: str_or_empty(at(&r, "name")),
                        kind: str_or_empty(at(&r, "kind")),
                    });
                }
            }
        }
    }
    // collections: a recording's members row, or a resource's (not the ones taken out)
    let mut groups: Vec<Dict> = Vec::new();
    if let Some(m) = media_id {
        groups.extend(db::all(
            st,
            "SELECT c.id, c.name FROM collection_members cm JOIN collections c ON c.id = cm.collection_id WHERE \
             cm.media_id = ? ORDER BY c.name",
            &[int(m)],
        )?);
    }
    if let Some(id) = rid
        && has_table(st, "collection_resources")?
    {
        groups.extend(db::all(
            st,
            "SELECT c.id, c.name FROM collection_resources cr JOIN collections c ON c.id = cr.collection_id WHERE \
             cr.resource_id = ? AND cr.how != 'excluded' ORDER BY c.name",
            &[int(id)],
        )?);
    }
    for r in groups {
        let Some(id) = db::i(at(&r, "id")) else {
            continue;
        };
        if !rec.collections.iter().any(|c| c.id == id) {
            rec.collections.push(Place {
                id,
                name: str_or_empty(at(&r, "name")),
                kind: String::new(),
            });
        }
    }
    Ok(rec)
}

/// What putting a file in the store did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Archived {
    /// The copy's size.
    pub size: u64,
    /// The original's SHA-256 and size.
    pub sha256: Option<String>,
    pub original_size: Option<u64>,
    /// The format the metadata went inside, or None: beside it (or not written, see `why`).
    pub format: Option<String>,
    pub why: Option<String>,
}

fn staging(home: &Path) -> PathBuf {
    home.join("archive-staging")
}

/// `src` to `dest` in the store with Fusion's record inside it (or beside it). The original is only read.
pub fn put(
    c: &ST::Ctx,
    src: &Path,
    dest: &str,
    rec: &Record,
    log: Option<&(dyn Fn(&str) + Sync)>,
) -> Result<Archived> {
    let dir = staging(c.home);
    let name = src
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "copy".into());
    let staged = dir.join(format!("{:016x}-{name}", fastrand::u64(..)));
    let side = PathBuf::from(format!("{}.xmp", staged.to_string_lossy()));
    let clean = || {
        let _ = std::fs::remove_file(&staged);
        let _ = std::fs::remove_file(&side);
    };
    let written =
        std::fs::create_dir_all(&dir).and_then(|()| fusion_xmp::write_copy(src, &staged, rec));
    let w = match written {
        Ok(w) => w,
        Err(e) => {
            clean();
            // (a full disk, a file that went away while it was read): the original goes as before
            if !src.is_file() {
                return Err(PyError::new(
                    "FileNotFoundError",
                    "the file isn't here any more",
                ));
            }
            let why = format!("Fusion's metadata wasn't written: {e}");
            if let Some(l) = log {
                l(&format!("default store: {name}: {why}"));
            }
            let p = src.to_string_lossy().to_string();
            ST::run(c, &["copyto", &p, dest], 86400.0, true, Some("copy"))?;
            let size = std::fs::metadata(src).map(|m| m.len()).unwrap_or(0);
            return Ok(Archived {
                size,
                why: Some(why),
                ..Archived::default()
            });
        }
    };
    let went = (|| -> Result<u64> {
        let size = std::fs::metadata(&staged).map(|m| m.len()).unwrap_or(0);
        ST::run(
            c,
            &["copyto", &staged.to_string_lossy(), dest],
            86400.0,
            true,
            Some("copy"),
        )?;
        if let Some(packet) = &w.sidecar {
            std::fs::write(&side, packet).map_err(|e| PyError::new("OSError", e.to_string()))?;
            ST::run(
                c,
                &["copyto", &side.to_string_lossy(), &format!("{dest}.xmp")],
                3600.0,
                true,
                Some("copy"),
            )?;
        }
        Ok(size)
    })();
    clean();
    let size = went?;
    Ok(Archived {
        size,
        sha256: Some(w.sha256),
        original_size: Some(w.size),
        format: w.format.map(|f| f.name().to_string()),
        why: w.why,
    })
}

/// The copy noted with the original's checksum (only in catalogues with resources).
pub fn note(
    st: &Store,
    store: &str,
    resource_id: i64,
    dest: Option<&str>,
    got: std::result::Result<&Archived, &str>,
    tries: i64,
) -> Result<()> {
    SCHEMA.ensure(st)?;
    let (size, sha, osize, format, why, error) = match got {
        Ok(a) => (
            int(a.size as i64),
            a.sha256.clone().map(Py::Str).unwrap_or(Py::None),
            a.original_size.map(|n| int(n as i64)).unwrap_or(Py::None),
            a.format.clone().map(Py::Str).unwrap_or(Py::None),
            a.why.clone().map(Py::Str).unwrap_or(Py::None),
            Py::None,
        ),
        Err(e) => (Py::None, Py::None, Py::None, Py::None, Py::None, s(e)),
    };
    db::exec(
        st,
        "INSERT INTO archive_copies(resource_id, store, path, size, sha256, original_size, format, why, at, error, \
         tries) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) ON CONFLICT(resource_id, store) DO UPDATE SET path = \
         COALESCE(excluded.path, archive_copies.path), size = COALESCE(excluded.size, archive_copies.size), sha256 = \
         COALESCE(excluded.sha256, archive_copies.sha256), original_size = COALESCE(excluded.original_size, \
         archive_copies.original_size), format = excluded.format, why = excluded.why, at = excluded.at, error = \
         excluded.error, tries = excluded.tries",
        &[
            int(resource_id),
            s(store),
            dest.map(s).unwrap_or(Py::None),
            size,
            sha,
            osize,
            format,
            why,
            Py::Float(clock::time()),
            error,
            int(tries),
        ],
    )?;
    db::commit(st)
}

/// A fingerprint of what a copy says about its file that can change after it was copied: its title, lineage,
/// tags, people, homes and collections (not when or by which Fusion it was written, nor the original's checksum,
/// which a new copy measures again).
pub fn fingerprint(rec: &Record) -> String {
    use sha2::{Digest, Sha256};
    let mut tags = rec.tags.clone();
    tags.sort();
    let mut people: Vec<String> = rec
        .people
        .iter()
        .map(|p| format!("{}\u{1f}{}\u{1f}{}", p.id, p.name, p.how))
        .collect();
    people.sort();
    let places = |xs: &[Place]| {
        let mut v: Vec<String> = xs
            .iter()
            .map(|p| format!("{}\u{1f}{}\u{1f}{}", p.id, p.name, p.kind))
            .collect();
        v.sort();
        v.join("\u{1e}")
    };
    let parts = [
        rec.resource_uid.clone().unwrap_or_default(),
        rec.parent_uid.clone().unwrap_or_default(),
        rec.kind.clone(),
        rec.title.clone().unwrap_or_default(),
        rec.dated.clone().unwrap_or_default(),
        tags.join("\u{1e}"),
        people.join("\u{1e}"),
        places(&rec.homes),
        places(&rec.collections),
    ];
    let mut h = Sha256::new();
    h.update(parts.join("\u{1d}").as_bytes());
    let d = h.finalize();
    d.iter().take(16).map(|b| format!("{b:02x}")).collect()
}

/// The fingerprint of the record a copy was just written with, and that it was checked now.
pub fn note_record(st: &Store, store: &str, resource_id: i64, rec: &Record) -> Result<()> {
    SCHEMA.ensure(st)?;
    db::exec(
        st,
        "UPDATE archive_copies SET record = ?, checked = ? WHERE resource_id = ? AND store = ?",
        &[
            s(fingerprint(rec)),
            Py::Float(clock::time()),
            int(resource_id),
            s(store),
        ],
    )?;
    db::commit(st)
}

/// A copy compared now: with `rec`, that record's fingerprint taken as the one it carries (a copy made before
/// fingerprints were kept); without, only the time.
pub fn note_record_checked(
    st: &Store,
    store: &str,
    resource_id: i64,
    rec: Option<&Record>,
) -> Result<()> {
    match rec {
        Some(r) => note_record(st, store, resource_id, r),
        None => {
            db::exec(
                st,
                "UPDATE archive_copies SET checked = ? WHERE resource_id = ? AND store = ?",
                &[Py::Float(clock::time()), int(resource_id), s(store)],
            )?;
            db::commit(st)
        }
    }
}

/// Copies in the store to compare with what Fusion knows now, the longest unchecked first: each with its resource,
/// the recording it is (if one), where it went and the fingerprint it was written with.
pub fn to_check(st: &Store, store: &str, limit: i64) -> Result<Vec<Dict>> {
    if store.is_empty() || !has_table(st, "resources")? {
        return Ok(Vec::new());
    }
    SCHEMA.ensure(st)?;
    let media = has_table(st, "media")?;
    db::all(
        st,
        &format!(
            "SELECT a.resource_id, a.path AS dest, a.record, r.media_id, r.name, {} AS original FROM archive_copies a \
             JOIN resources r ON r.id = a.resource_id {} WHERE a.store = ? AND a.path IS NOT NULL AND a.error IS NULL \
             ORDER BY COALESCE(a.checked, 0), a.resource_id LIMIT ?",
            if media {
                "COALESCE(m.path, r.path)"
            } else {
                "r.path"
            },
            if media {
                "LEFT JOIN media m ON m.id = r.media_id"
            } else {
                ""
            },
        ),
        &[s(store), int(limit)],
    )
}

/// The resource behind a recording, when the catalogue has resources.
pub fn resource_of_media(st: &Store, media_id: i64) -> Result<Option<i64>> {
    if !has_table(st, "resources")? {
        return Ok(None);
    }
    Ok(db::one(
        st,
        "SELECT id FROM resources WHERE media_id = ?",
        &[int(media_id)],
    )?
    .and_then(|r| db::i(at(&r, "id"))))
}

/// Files of the other kinds not in the default store yet (failed ones wait longer each time), newest first. Copies
/// of a file archived before (the same content key) are left out, as recordings are.
pub fn pending(st: &Store, store: &str, limit: i64) -> Result<Vec<Dict>> {
    if store.is_empty() || !has_table(st, "resources")? {
        return Ok(Vec::new());
    }
    SCHEMA.ensure(st)?;
    let kinds: Vec<String> = KINDS.iter().map(|k| format!("'{k}'")).collect();
    let vault = crate::vault::left_out(st, "r.id", "resource_id")?;
    let rows = db::all(
        st,
        &format!(
            "SELECT r.id, r.path, r.name, r.dated, r.content_key, r.size, r.kind, a.path AS copied, a.at AS tried, \
             a.error, COALESCE(a.tries, 0) AS tries FROM resources r LEFT JOIN archive_copies a ON a.resource_id = \
             r.id AND a.store = ? WHERE r.media_id IS NULL AND r.parent_id IS NULL AND r.path IS NOT NULL AND \
             r.state = 'ok' AND r.kind IN ({}) {vault} AND (a.path IS NULL OR a.error IS NOT NULL) AND NOT EXISTS (SELECT 1 \
             FROM resources o WHERE o.content_key = r.content_key AND o.id < r.id AND o.path IS NOT NULL AND \
             o.media_id IS NULL AND o.parent_id IS NULL) ORDER BY r.dated DESC, r.id DESC LIMIT ?",
            kinds.join(", ")
        ),
        &[s(store), int(limit * 3)],
    )?;
    let now = clock::time();
    let mut out = Vec::new();
    for r in rows {
        if at(&r, "error").truthy() {
            let tried = fusion_reads::py::number(at(&r, "tried")).unwrap_or(0.0);
            let tries = db::i(at(&r, "tries")).unwrap_or(0).clamp(0, 8);
            if now - tried < (300.0 * 2f64.powi(tries as i32)).min(86400.0) {
                continue;
            }
        }
        out.push(r);
        if out.len() as i64 >= limit {
            break;
        }
    }
    Ok(out)
}

/// Where a file of another kind goes: its layout path, made unique when another file already has it.
pub fn place(
    st: &Store,
    cfg: &fusion_config::settings::Settings,
    store: &str,
    row: &Dict,
) -> Result<String> {
    let mut dest = crate::copies::join(store, &crate::copies::relative(cfg, row)?);
    let taken = db::one(
        st,
        "SELECT r.content_key FROM archive_copies a JOIN resources r ON r.id = a.resource_id WHERE a.store = ? AND \
         a.path = ? AND a.resource_id != ? UNION ALL SELECT m.content_key FROM copies c JOIN media m ON m.id = \
         c.media_id WHERE c.store = ? AND c.path = ?",
        &[
            s(store),
            s(&dest),
            at(row, "id").clone(),
            s(store),
            s(&dest),
        ],
    )?;
    if let Some(o) = taken
        && at(&o, "content_key") != at(row, "content_key")
    {
        let (stem, ext) = fusion_reads::mime::splitext(&dest);
        let key = match at(row, "content_key") {
            k if k.truthy() => k.to_str(),
            _ => at(row, "id").to_str(),
        };
        dest = format!("{stem}-{}{ext}", key.chars().take(8).collect::<String>());
    }
    Ok(dest)
}

/// What the archive's table says for the status: files of other kinds copied, failing, and how many copies carry
/// the metadata inside, beside, or not at all.
pub fn status(st: &Store, store: &str) -> Result<Dict> {
    let mut out = Dict::new();
    if store.is_empty() || !SCHEMA.present(st)? {
        return Ok(out);
    }
    let n = |sql: &str| -> Result<Py> {
        Ok(db::one(st, sql, &[s(store)])?
            .map(|r| at(&r, "n").clone())
            .unwrap_or(int(0)))
    };
    out.insert(
        s("metadata_inside"),
        n("SELECT COUNT(*) AS n FROM archive_copies WHERE store = ? AND error IS NULL AND format IS NOT NULL")?,
    );
    out.insert(
        s("metadata_beside"),
        n("SELECT COUNT(*) AS n FROM archive_copies WHERE store = ? AND error IS NULL AND format IS NULL AND sha256 IS \
           NOT NULL")?,
    );
    out.insert(
        s("metadata_missing"),
        n("SELECT COUNT(*) AS n FROM archive_copies WHERE store = ? AND error IS NULL AND sha256 IS NULL")?,
    );
    out.insert(
        s("other_copied"),
        n("SELECT COUNT(*) AS n FROM archive_copies a JOIN resources r ON r.id = a.resource_id WHERE a.store = ? AND \
           r.media_id IS NULL AND a.error IS NULL AND a.path IS NOT NULL")?,
    );
    out.insert(
        s("other_failing"),
        n("SELECT COUNT(*) AS n FROM archive_copies a JOIN resources r ON r.id = a.resource_id WHERE a.store = ? AND \
           r.media_id IS NULL AND a.error IS NOT NULL")?,
    );
    Ok(out)
}

#[cfg(all(test, unix))]
mod tests;
