//! pytts/audioclass.py: what each recording is (a conversation, music, or a mix of both), as the
//! speech check found it (`media_class.auto`, kept by trigger from results.speech) and as you set
//! it (`chosen`, which wins). Music is kept out of everything else and listed on its own page.

use fusion_catalogue::Store;
use fusion_config::Result;
use pycompat::{Dict, Py};

use crate::db::{self, at};
use crate::py::{dict, int, s};

pub const CLASSES: [&str; 3] = ["conversation", "mixed", "music"];
/// A recording's class in a query over media m (NULL: not checked and not set).
pub const CLASS: &str =
    "(SELECT COALESCE(c.chosen, c.auto) FROM media_class c WHERE c.media_id = m.id)";
const TAG_KEYS: [&str; 3] = ["title", "artist", "album"];
const SELECT: &str = "SELECT m.id, r.kind, r.status, r.speech, c.auto, c.chosen, c.chosen_at FROM media m \
                      LEFT JOIN results r ON r.media_id = m.id LEFT JOIN media_class c ON c.media_id = m.id";

/// `col NOT IN (the music)`.
pub fn not_music(col: &str) -> String {
    format!("{col} NOT IN {}", fusion_catalogue::MUSIC)
}

/// results.speech as a dict (anything else: empty).
fn speech(raw: &Py) -> Dict {
    let v = match raw {
        Py::Dict(d) => return d.clone(),
        Py::Str(t) if !t.is_empty() => pycompat::json_loads(t).unwrap_or(Py::None),
        _ => Py::None,
    };
    match v {
        Py::Dict(d) => d,
        _ => Dict::new(),
    }
}

fn or_none(d: &Dict, k: &str) -> Py {
    d.get_str(k).cloned().unwrap_or(Py::None)
}

/// The class of a recording (row: id, kind, status, speech, auto, chosen, chosen_at) as the API
/// gives it.
pub fn shape(row: &Dict) -> Py {
    let sp = speech(at(row, "speech"));
    let category = match or_none(&sp, "category") {
        Py::Str(c) => Py::Str(c),
        _ => Py::None,
    };
    let (chosen, auto) = (at(row, "chosen"), at(row, "auto"));
    let class = if chosen.truthy() {
        chosen.clone()
    } else if auto.truthy() {
        auto.clone()
    } else {
        s("conversation")
    };
    let skipped = matches!(at(row, "kind"), Py::Str(k) if k == "no speech")
        && matches!(&category, Py::Str(c) if c == "music_likely");
    dict([
        ("id", at(row, "id").clone()),
        ("class", class),
        ("auto", auto.clone()),
        ("chosen", chosen.clone()),
        ("chosen_at", at(row, "chosen_at").clone()),
        ("category", category),
        ("speech_s", or_none(&sp, "inavamos_speech_s")),
        ("kind", at(row, "kind").clone()),
        ("status", at(row, "status").clone()),
        ("skipped_as_music", Py::Bool(skipped)),
    ])
}

pub fn get(st: &Store, media_id: i64) -> Result<Py> {
    match db::one(st, &format!("{SELECT} WHERE m.id = ?"), &[int(media_id)])? {
        Some(row) => Ok(shape(&row)),
        None => Err(db::key_error("no such file")),
    }
}

/// The class a recording would have with `cls` chosen (None: what the speech check found).
fn would_be(now: &Py, cls: Option<&str>) -> String {
    match cls {
        Some(c) => c.to_string(),
        None => match crate::py::get(now, "auto") {
            Some(Py::Str(a)) if !a.is_empty() => a.clone(),
            _ => "conversation".into(),
        },
    }
}

/// Whether choosing `cls` means transcribing it (it was skipped as music and won't be music).
pub fn needs_transcribing(st: &Store, media_id: i64, cls: Option<&str>) -> Result<bool> {
    check(cls)?;
    let now = get(st, media_id)?;
    Ok(matches!(
        crate::py::get(&now, "skipped_as_music"),
        Some(Py::Bool(true))
    ) && would_be(&now, cls) != "music")
}

fn check(cls: Option<&str>) -> Result<()> {
    match cls {
        Some(c) if !CLASSES.contains(&c) => Err(db::value_error(format!(
            "a class is one of: {} (or auto)",
            CLASSES.join(", ")
        ))),
        _ => Ok(()),
    }
}

/// `choose(store, media_id, cls)`: set a recording's class; out of the graph too when it's music.
pub fn choose(st: &Store, media_id: i64, cls: Option<&str>) -> Result<Py> {
    check(cls)?;
    get(st, media_id)?;
    db::exec(
        st,
        "INSERT INTO media_class(media_id, chosen, chosen_at) VALUES (?, ?, ?) ON CONFLICT(media_id) DO UPDATE SET \
         chosen = excluded.chosen, chosen_at = excluded.chosen_at",
        &[
            int(media_id),
            cls.map_or(Py::None, s),
            if cls.is_some() {
                Py::Float(fusion_catalogue::clock::time())
            } else {
                Py::None
            },
        ],
    )?;
    let mut out = get(st, media_id)?;
    if crate::py::get(&out, "class").map(Py::to_str).as_deref() == Some("music") {
        for table in ["kg_evidence", "kg_claims", "kg_files"] {
            db::exec(
                st,
                &format!("DELETE FROM {table} WHERE media_id = ?"),
                &[int(media_id)],
            )?;
        }
    }
    db::commit(st)?;
    let transcribe = matches!(
        crate::py::get(&out, "skipped_as_music"),
        Some(Py::Bool(true))
    ) && crate::py::get(&out, "class").map(Py::to_str).as_deref() != Some("music");
    crate::py::set(&mut out, "transcribe", Py::Bool(transcribe));
    Ok(out)
}

/// title, artist and album from a recording's container tags (any case), as edited.
fn tags(raw: &Py, edits: &[(String, Py)]) -> Py {
    let parsed = match raw {
        Py::Str(t) if !t.is_empty() => pycompat::json_loads(t).unwrap_or(Py::None),
        _ => Py::None,
    };
    let mut lowered: Vec<(String, Py)> = Vec::new();
    let mut put = |k: String, v: Py, over: bool| {
        if let Some(slot) = lowered.iter_mut().find(|(n, _)| *n == k) {
            if over {
                slot.1 = v;
            }
        } else {
            lowered.push((k, v));
        }
    };
    if let Py::Dict(d) = &parsed {
        for (k, v) in d.iter() {
            if let Py::Str(k) = k
                && !k.contains('.')
            {
                put(pycompat::lower(k), v.clone(), false);
            }
        }
    }
    for (k, v) in edits {
        put(pycompat::lower(k), v.clone(), true);
    }
    let mut out = Dict::new();
    for k in TAG_KEYS {
        if let Some((_, v)) = lowered.iter().find(|(n, _)| n == k)
            && !matches!(v, Py::None)
            && !matches!(v, Py::Str(t) if t.is_empty())
        {
            out.insert(s(k), s(v.to_str()));
        }
    }
    Py::Dict(out)
}

/// `music(store, q, page, per)`: the recordings that are music, newest first.
pub fn music(st: &Store, q: &str, page: i64, per: i64) -> Result<Py> {
    let page = page.max(1);
    let per = per.clamp(1, 200);
    let mut where_ = String::from("WHERE COALESCE(c.chosen, c.auto) = 'music'");
    let mut args: Vec<Py> = Vec::new();
    let q = pycompat::strip(q).to_string();
    if !q.is_empty() {
        let like = s(format!("%{q}%"));
        where_.push_str(
            " AND (m.name LIKE ? OR COALESCE(m.title, '') LIKE ? OR COALESCE(m.tags, '') LIKE ? OR EXISTS \
             (SELECT 1 FROM media_tag_edits e WHERE e.media_id = m.id AND e.value LIKE ?))",
        );
        args.extend([like.clone(), like.clone(), like.clone(), like]);
    }
    let frm = "FROM media_class c JOIN media m ON m.id = c.media_id LEFT JOIN results r ON r.media_id = m.id";
    let total = db::scalar(st, &format!("SELECT COUNT(*) {frm} {where_}"), &args)?;
    let mut all_args = args.clone();
    all_args.push(int(per));
    all_args.push(int((page - 1).saturating_mul(per)));
    let rows = db::all(
        st,
        &format!(
            "SELECT m.id, m.path, m.name, m.title, m.dir, m.ext, m.duration, m.dated, m.size, m.tags, r.kind, r.status, \
             r.speech, c.auto, c.chosen, c.chosen_at {frm} {where_} ORDER BY m.dated DESC, m.id DESC LIMIT ? OFFSET ?"
        ),
        &all_args,
    )?;
    let ids: Vec<i64> = rows.iter().filter_map(|r| db::i(at(r, "id"))).collect();
    let mut edits: Vec<(i64, Vec<(String, Py)>)> = Vec::new();
    if !ids.is_empty() {
        for e in db::all(
            st,
            &format!(
                "SELECT media_id, key, value FROM media_tag_edits WHERE media_id IN ({}) ORDER BY media_id, key",
                db::marks(ids.len())
            ),
            &db::ints(&ids),
        )? {
            let mid = db::i(at(&e, "media_id")).unwrap_or_default();
            let item = (at(&e, "key").to_str(), at(&e, "value").clone());
            match edits.iter_mut().find(|(m, _)| *m == mid) {
                Some((_, l)) => l.push(item),
                None => edits.push((mid, vec![item])),
            }
        }
    }
    let mut out: Vec<Py> = Vec::new();
    for r in &rows {
        let c = shape(r);
        let g = |k: &str| crate::py::get_or_none(&c, k).clone();
        let mid = db::i(at(r, "id")).unwrap_or_default();
        let mine = edits
            .iter()
            .find(|(m, _)| *m == mid)
            .map_or(&[][..], |(_, l)| l.as_slice());
        out.push(dict([
            ("id", at(r, "id").clone()),
            ("path", at(r, "path").clone()),
            ("name", at(r, "name").clone()),
            ("title", at(r, "title").clone()),
            ("dir", at(r, "dir").clone()),
            ("ext", at(r, "ext").clone()),
            ("duration", at(r, "duration").clone()),
            ("dated", at(r, "dated").clone()),
            ("size", at(r, "size").clone()),
            ("kind", at(r, "kind").clone()),
            ("status", at(r, "status").clone()),
            ("class", g("class")),
            ("auto", g("auto")),
            ("chosen", g("chosen")),
            ("chosen_at", g("chosen_at")),
            ("category", g("category")),
            ("skipped_as_music", g("skipped_as_music")),
            ("tags", tags(at(r, "tags"), mine)),
        ]));
    }
    Ok(dict([
        ("total", total),
        ("page", int(page)),
        ("per_page", int(per)),
        ("q", s(q)),
        ("results", Py::List(out)),
    ]))
}

/// How many recordings are in each class (not checked and not set: conversation).
pub fn counts(st: &Store) -> Result<Py> {
    let mut out = Dict::new();
    for k in CLASSES {
        out.insert(s(k), int(0));
    }
    for r in db::rows(
        st,
        "SELECT COALESCE(c.chosen, c.auto, 'conversation'), COUNT(*) FROM media m LEFT JOIN media_class c \
         ON c.media_id = m.id GROUP BY 1",
        &[],
    )? {
        let k = r.first().cloned().unwrap_or(Py::None);
        let n = r.get(1).and_then(db::i).unwrap_or(0);
        let before = out.get(&k).and_then(db::i).unwrap_or(0);
        out.insert(k, int(before + n));
    }
    Ok(Py::Dict(out))
}
