//! Every photo and video there is, by the moment it was taken: read from the catalogue once, kept in memory, and read
//! again when something changed. A hundred thousand of them take about 20 MB and a third of a second to read.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use fusion_catalogue::{MUSIC, Store};
use fusion_config::Result;
use fusion_reads::db;
use fusion_reads::py::{int, number};
use fusion_resources::model::Ref;
use pycompat::Py;
use serde_json::{Value, json};

use crate::schema;
use crate::when::{self, Wall};

/// Smaller than this on its longer side is an icon or a tracking dot, not a photo.
const LEAST: i64 = 100;
/// A video this short beside a photo of the same name is the photo's own moving part (a Live Photo).
const LIVE: f64 = 4.0;
/// How long an answer is given again without asking the catalogue whether something changed.
const FRESH: Duration = Duration::from_millis(1500);

#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    /// A video (`m3`) rather than a picture (`x12`).
    pub video: bool,
    pub id: i64,
    pub wall: Wall,
    pub name: String,
    pub w: i64,
    pub h: i64,
    pub seconds: f64,
    pub at: Option<(f64, f64)>,
    pub star: bool,
    pub archived: bool,
    pub screenshot: bool,
    /// Changes when the file or how it's shown does.
    pub stamp: String,
    /// The video that moves with a photo.
    pub live: Option<i64>,
}

impl Item {
    pub fn ref_(&self) -> String {
        format!("{}{}", if self.video { 'm' } else { 'x' }, self.id)
    }

    /// As the page reads it: short names, and only what's there.
    pub fn json(&self) -> Value {
        let mut v = json!({"r": self.ref_(), "t": self.wall, "n": self.name, "z": self.stamp});
        if self.video {
            v["v"] = json!((self.seconds * 10.0).round() / 10.0);
        }
        if self.w > 0 && self.h > 0 {
            v["w"] = json!(self.w);
            v["h"] = json!(self.h);
        }
        for (k, on) in [("s", self.star), ("a", self.archived)] {
            if on {
                v[k] = json!(1);
            }
        }
        if let Some(m) = self.live {
            v["l"] = json!(format!("m{m}"));
        }
        v
    }
}

pub struct Index {
    /// Newest first.
    pub items: Vec<Item>,
    by: HashMap<(bool, i64), usize>,
}

impl Index {
    pub fn get(&self, r: &str) -> Option<&Item> {
        self.by.get(&key(r)?).and_then(|i| self.items.get(*i))
    }
}

/// `x12` as (false, 12), `m3` as (true, 3).
pub fn key(r: &str) -> Option<(bool, i64)> {
    match Ref::parse(r).ok()? {
        Ref::Media(id) => Some((true, id)),
        Ref::Resource(id) => Some((false, id)),
    }
}

struct Held {
    store: u64,
    /// What the catalogue looked like when it was read.
    print: String,
    asked: Instant,
    index: Arc<Index>,
}

static HELD: Mutex<Option<Held>> = Mutex::new(None);

/// Whether the catalogue has this table.
pub fn has(st: &Store, table: &str) -> Result<bool> {
    Ok(db::one(
        st,
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?",
        &[Py::Str(table.into())],
    )?
    .is_some())
}

fn print(st: &Store) -> Result<String> {
    let mut out = String::new();
    for (table, sql) in [
        ("media", "SELECT COUNT(*), MAX(updated), MAX(id) FROM media"),
        (
            "media_class",
            "SELECT COUNT(*), SUM(chosen IS NOT NULL), SUM(CASE chosen WHEN 'trashed' THEN media_id END) FROM media_class",
        ),
        (
            "resources",
            "SELECT COUNT(*), MAX(updated), SUM(CASE state WHEN 'ok' THEN id END) FROM resources WHERE kind = 'image'",
        ),
        (
            "gallery_items",
            "SELECT COUNT(*), MAX(updated), 0 FROM gallery_items",
        ),
        ("files_star", "SELECT COUNT(*), MAX(at), 0 FROM files_star"),
    ] {
        if has(st, table)? {
            for row in db::rows(st, sql, &[])? {
                for v in row {
                    out.push_str(&v.to_str());
                    out.push(' ');
                }
            }
        }
        out.push('|');
    }
    Ok(out)
}

/// Reads it again next time, whatever the clock says (after a change made here).
pub fn stale() {
    if let Some(h) = HELD.lock().unwrap_or_else(PoisonError::into_inner).as_mut() {
        h.print.clear();
        h.asked = Instant::now()
            .checked_sub(FRESH * 2)
            .unwrap_or_else(Instant::now);
    }
}

/// Looks at the catalogue again next time, and reads it only when something changed (the Files page has the trash and
/// the stars, and says nothing here).
pub fn recheck() {
    if let Some(h) = HELD.lock().unwrap_or_else(PoisonError::into_inner).as_mut() {
        h.asked = Instant::now()
            .checked_sub(FRESH * 2)
            .unwrap_or_else(Instant::now);
    }
}

/// Every photo and video, as the catalogue has them now.
pub fn index(st: &Store) -> Result<Arc<Index>> {
    // (held while it's read: pages asking at once wait for one reading rather than each doing it)
    let mut held = HELD.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(h) = held.as_ref()
        && h.store == st.id
        && !h.print.is_empty()
        && h.asked.elapsed() < FRESH
    {
        return Ok(Arc::clone(&h.index));
    }
    let now = print(st)?;
    if let Some(h) = held.as_mut()
        && h.store == st.id
        && h.print == now
    {
        h.asked = Instant::now();
        return Ok(Arc::clone(&h.index));
    }
    let index = Arc::new(read(st)?);
    *held = Some(Held {
        store: st.id,
        print: now,
        asked: Instant::now(),
        index: Arc::clone(&index),
    });
    Ok(index)
}

pub fn stamp(parts: &[&str]) -> String {
    // FNV-1a: a short name for "this file, shown this way"
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for p in parts {
        for b in p.bytes().chain([0]) {
            h = (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
        }
    }
    format!("{h:016x}")
}

/// SQL for a moment (seconds) as local digits.
fn local(col: &str) -> String {
    format!("CAST(strftime('%Y%m%d%H%M%S', {col}, 'unixepoch', 'localtime') AS INTEGER)")
}

/// The last part of a path without its ending, with the folder: what a photo and its moving part share.
pub fn stem(path: &str) -> String {
    let name = path.rfind(['/', '\\']).map_or(0, |i| i + 1);
    let end = path[name..].rfind('.').map_or(path.len(), |i| name + i);
    path[..end].to_lowercase()
}

/// Where a video's own words say it was taken (`+52.3702+004.8952/`).
fn place_in(tags: &Py) -> Option<(f64, f64)> {
    let tags: Value = serde_json::from_str(&tags.to_str()).ok()?;
    tags.as_object()?.iter().find_map(|(k, v)| {
        if !k.to_lowercase().contains("location") {
            return None;
        }
        let (lat, lon, _) = fusion_images::place::parse_iso6709(v.as_str()?)?;
        fusion_images::place::plausible(lat, lon).then_some((lat, lon))
    })
}

fn read(st: &Store) -> Result<Index> {
    let kept = schema::all(st)?;
    let starred: HashSet<String> = if has(st, "files_star")? {
        db::rows(st, "SELECT ref FROM files_star", &[])?
            .iter()
            .filter_map(|r| r.first().map(Py::to_str))
            .collect()
    } else {
        HashSet::new()
    };
    let mut items = Vec::new();
    let mut stems: HashMap<String, usize> = HashMap::new();
    if has(st, "resources")? {
        let sql = format!(
            "SELECT id, COALESCE(name, ''), {}, {}, {}, COALESCE(width, 0), COALESCE(height, 0), lat, lon, \
             COALESCE(mtime_ns, 0), COALESCE(size, 0), COALESCE(path, '') FROM resources WHERE kind = 'image' AND \
             media_id IS NULL AND parent_id IS NULL AND state = 'ok' AND path IS NOT NULL AND origin IN ('found', \
             'imported') AND (width IS NULL OR MAX(width, COALESCE(height, 0)) >= {LEAST})",
            local("dated"),
            local("mtime_ns / 1000000000"),
            local("first_seen"),
        );
        for r in db::rows(st, &sql, &[])? {
            let Some(id) = db::i(&r[0]) else { continue };
            let name = r[1].to_str();
            let wall = db::i(&r[2])
                .or_else(|| when::in_name(&name))
                .or_else(|| db::i(&r[3]))
                .or_else(|| db::i(&r[4]))
                .unwrap_or_default();
            let ref_ = format!("x{id}");
            let k = kept.get(&ref_);
            let edit = k.and_then(|k| k.edit.as_deref()).unwrap_or_default();
            stems.insert(stem(&r[11].to_str()), items.len());
            items.push(Item {
                video: false,
                id,
                wall,
                w: db::i(&r[5]).unwrap_or_default(),
                h: db::i(&r[6]).unwrap_or_default(),
                seconds: 0.0,
                at: number(&r[7])
                    .zip(number(&r[8]))
                    .filter(|(a, o)| fusion_images::place::plausible(*a, *o)),
                star: starred.contains(&ref_),
                archived: k.is_some_and(|k| k.archived),
                screenshot: when::screenshot(&name),
                stamp: stamp(&[&r[9].to_str(), &r[10].to_str(), edit]),
                live: None,
                name,
            });
        }
    }
    let sql = format!(
        "SELECT m.id, COALESCE(m.name, ''), {}, {}, {}, COALESCE(m.duration, 0), m.tags, COALESCE(m.mtime_ns, 0), \
         COALESCE(m.size, 0), m.path FROM media m WHERE m.has_video = 1 AND m.id NOT IN {MUSIC}",
        local("m.dated"),
        local("m.mtime_ns / 1000000000"),
        local("m.first_seen"),
    );
    for r in db::rows(st, &sql, &[])? {
        let Some(id) = db::i(&r[0]) else { continue };
        let seconds = number(&r[5]).unwrap_or_default();
        if seconds <= LIVE
            && let Some(photo) = stems
                .get(&stem(&r[9].to_str()))
                .and_then(|i| items.get_mut(*i))
        {
            photo.live = Some(id);
            continue;
        }
        let name = r[1].to_str();
        let ref_ = format!("m{id}");
        items.push(Item {
            video: true,
            id,
            wall: db::i(&r[2])
                .or_else(|| when::in_name(&name))
                .or_else(|| db::i(&r[3]))
                .or_else(|| db::i(&r[4]))
                .unwrap_or_default(),
            w: 0,
            h: 0,
            seconds,
            at: place_in(&r[6]),
            star: starred.contains(&ref_),
            archived: kept.get(&ref_).is_some_and(|k| k.archived),
            screenshot: false,
            stamp: stamp(&[&r[7].to_str(), &r[8].to_str()]),
            live: None,
            name,
        });
    }
    items.sort_by(|a, b| {
        b.wall
            .cmp(&a.wall)
            .then_with(|| b.name.cmp(&a.name))
            .then_with(|| (b.video, b.id).cmp(&(a.video, a.id)))
    });
    let by = items
        .iter()
        .enumerate()
        .map(|(i, x)| ((x.video, x.id), i))
        .collect();
    Ok(Index { items, by })
}

/// The photos and videos of an album (a collection), its rules' files among them.
pub fn album(st: &Store, id: i64) -> Result<HashSet<(bool, i64)>> {
    let mut out: HashSet<(bool, i64)> = fusion_reads::shelf::files(st, id)?
        .iter()
        .map(|f| (false, f.id))
        .collect();
    out.extend(
        db::rows(
            st,
            "SELECT media_id FROM collection_members WHERE collection_id = ?",
            &[int(id)],
        )?
        .iter()
        .filter_map(|r| Some((true, db::i(r.first()?)?))),
    );
    Ok(out)
}

/// Which of the tables that say who is in a file are there, as SQL: `rid`, `vid`.
fn people_sql(st: &Store) -> Result<String> {
    let mut parts = Vec::new();
    for t in ["face_prints", "tagged_people", "resource_people"] {
        if has(st, t)? {
            parts.push(format!(
                "SELECT resource_id AS rid, voice_id AS vid FROM {t} WHERE voice_id IS NOT NULL"
            ));
        }
    }
    Ok(parts.join(" UNION "))
}

/// Who is in what: (a person's id, a photo or video).
pub fn people(st: &Store, only: Option<i64>) -> Result<Vec<(i64, (bool, i64))>> {
    let who = people_sql(st)?;
    if who.is_empty() {
        return Ok(Vec::new());
    }
    let (filter, args) = match only {
        Some(v) => ("WHERE p.vid = ?", vec![int(v)]),
        None => ("", Vec::new()),
    };
    Ok(db::rows(
        st,
        &format!(
            "SELECT p.vid, r.media_id, r.id FROM ({who}) p JOIN resources r ON r.id = p.rid {filter}"
        ),
        &args,
    )?
    .iter()
    .filter_map(|r| {
        let v = db::i(&r[0])?;
        Some((
            v,
            match db::i(&r[1]) {
                Some(m) => (true, m),
                None => (false, db::i(&r[2])?),
            },
        ))
    })
    .collect())
}
