//! pytts/tagedits.py: your changes to a recording's tags, kept in the catalogue (the file itself is
//! never written): media_tag_edits holds a value you set, or NULL for a tag you took away.

use fusion_catalogue::Store;
use fusion_config::Result;
use pycompat::{Dict, Py};

use crate::db::{self, at};
use crate::py::{dict, int, s};

const MAX_KEY: usize = 64;
const MAX_VALUE: usize = 4000;
const COMMON: [&str; 14] = [
    "title",
    "artist",
    "album",
    "album_artist",
    "date",
    "genre",
    "track",
    "disc",
    "composer",
    "comment",
    "language",
    "publisher",
    "copyright",
    "lyrics",
];

/// The file's own (container) tags as catalogued: a stream's (`codec_type+index.key`) left out.
pub fn original(raw: &Py) -> Dict {
    let tags = match raw {
        Py::Str(t) if !t.is_empty() => match pycompat::json_loads(t) {
            Ok(v) => v,
            Err(_) => return Dict::new(),
        },
        other if other.truthy() => other.clone(),
        _ => Py::Dict(Dict::new()),
    };
    let mut out = Dict::new();
    if let Py::Dict(d) = tags {
        for (k, v) in d.iter() {
            let k = k.to_str();
            if k.contains('.') {
                continue;
            }
            let v = match v {
                Py::None => String::new(),
                other => other.to_str(),
            };
            out.insert(s(k), s(v));
        }
    }
    out
}

pub fn get(st: &Store, media_id: i64) -> Result<Py> {
    let Some(row) = db::one(st, "SELECT tags FROM media WHERE id = ?", &[int(media_id)])? else {
        return Err(db::key_error("no such file"));
    };
    let orig = original(at(&row, "tags"));
    let mut edits = Dict::new();
    for e in db::all(
        st,
        "SELECT key, value FROM media_tag_edits WHERE media_id = ? ORDER BY key",
        &[int(media_id)],
    )? {
        edits.insert(at(&e, "key").clone(), at(&e, "value").clone());
    }
    let changed_at = db::scalar(
        st,
        "SELECT MAX(at) FROM media_tag_edits WHERE media_id = ?",
        &[int(media_id)],
    )?;
    let mut tags = Dict::new();
    for (k, v) in orig.iter() {
        match edits.get(k) {
            Some(Py::None) => {}
            Some(e) => tags.insert(k.clone(), e.clone()),
            None => tags.insert(k.clone(), v.clone()),
        }
    }
    for (k, v) in edits.iter() {
        if orig.get(k).is_none() && !matches!(v, Py::None) {
            tags.insert(k.clone(), v.clone());
        }
    }
    Ok(dict([
        ("id", int(media_id)),
        ("original", Py::Dict(orig)),
        ("edited", Py::Dict(edits)),
        ("tags", Py::Dict(tags)),
        ("changed_at", changed_at),
        ("common", crate::py::strs(&COMMON)),
    ]))
}

/// `_key(k)`: a tag's name, checked.
fn key(k: &Py) -> Result<String> {
    let k = if k.truthy() {
        k.to_str()
    } else {
        String::new()
    };
    let k = pycompat::strip(&k).to_string();
    if k.is_empty()
        || k.chars().count() > MAX_KEY
        || k.contains('.')
        || k.chars().any(|c| (c as u32) < 32)
    {
        return Err(db::value_error(format!(
            "a tag's name is 1 to {MAX_KEY} characters, without dots or line breaks"
        )));
    }
    Ok(k)
}

/// `edit(store, media_id, set_, remove, reset)`: reset is `Some(None)` for every change, or the
/// tags to put back to the file's own.
pub fn edit(
    st: &Store,
    media_id: i64,
    set_: &Dict,
    remove: &[Py],
    reset: Option<Option<&[Py]>>,
) -> Result<Py> {
    get(st, media_id)?;
    let now = Py::Float(fusion_catalogue::clock::time());
    let mut rows: Vec<Vec<Py>> = Vec::new();
    for (k, v) in set_.iter() {
        let v = match v {
            Py::None => String::new(),
            other => other.to_str(),
        };
        if v.chars().count() > MAX_VALUE {
            return Err(db::value_error(format!(
                "a tag's value is at most {MAX_VALUE} characters"
            )));
        }
        rows.push(vec![int(media_id), s(key(k)?), s(v), now.clone()]);
    }
    for k in remove {
        rows.push(vec![int(media_id), s(key(k)?), Py::None, now.clone()]);
    }
    match reset {
        Some(None) => {
            db::exec(
                st,
                "DELETE FROM media_tag_edits WHERE media_id = ?",
                &[int(media_id)],
            )?;
        }
        Some(Some(keys)) if !keys.is_empty() => {
            let mut args = vec![int(media_id)];
            for k in keys {
                args.push(s(key(k)?));
            }
            db::exec(
                st,
                &format!(
                    "DELETE FROM media_tag_edits WHERE media_id = ? AND key IN ({})",
                    db::marks(keys.len())
                ),
                &args,
            )?;
        }
        _ => {}
    }
    if !rows.is_empty() {
        db::many(
            st,
            "INSERT INTO media_tag_edits(media_id, key, value, at) VALUES (?, ?, ?, ?) ON CONFLICT(media_id, key) \
             DO UPDATE SET value = excluded.value, at = excluded.at",
            &rows,
        )?;
    }
    db::commit(st)?;
    get(st, media_id)
}
