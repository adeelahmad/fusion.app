//! Lookalikes, neighbours and duplicates over pictures and video frames (ADR-078).
//!
//! `image.phash` keeps a 64-bit difference hash for every picture and every video keyframe in `picture_hashes`
//! (the `fusion_pictures` extension, version 2). From those, and from the resources' own digests, dates and places:
//!
//! - `GET /api/pictures/similar?resource=&key=&by=looks|copies&sort=`: pictures and video moments like one picture
//!   or keyframe: `looks` by what they show (CLIP), `copies` by their hashes (near-copies: resized, recompressed,
//!   lightly edited), closest first or sorted by date or name.
//! - `GET /api/pictures/nearby?resource=&key=&hours=&km=`: what was taken near it in time or place, and, for a video
//!   frame, the frames before and after it.
//! - `GET /api/library/duplicates?kind=&bits=`: the library's duplicates in groups: the same file twice (the same
//!   sha256, kept or worked out for files of one size, or the same size and ends for large media), pictures and keyframes that look alike, and videos whose
//!   keyframes are mostly the same. Each group is for the person to review: nothing is hidden or deleted here.
//! - `POST /api/library/duplicates/distinct {items, undo}`: "not duplicates", remembered (or forgotten again).
//! - `POST /api/library/duplicates/look {kind}`: a look as a job (kept as the last look); `GET
//!   /api/library/duplicates?cached=1` answers the last look at once (`never` when there was none).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use fusion_catalogue::Store;
use fusion_config::{PyError, Result};
use fusion_images::phash;
use fusion_reads::api::{Api, Reply, Request};
use fusion_reads::db;
use fusion_resources::model::py_of_json;
use pycompat::Py;
use serde_json::{Value, json};

use crate::pictures;

/// Bits of 64 at or under which two pictures are near-copies by default (`phash::NEAR` is the loosest).
pub const COPY_BITS: u32 = 8;

/// Keyframes at or under this many bits apart count as the same frame when two videos are compared.
pub const FRAME_BITS: u32 = 3;

/// Two videos are worth comparing (similar) when at least this share of the shorter one's keyframes are in the other.
pub const SIMILAR_SHARE: f64 = 0.5;

/// Two videos are the same video only when, in order, at least this share of the longer one's keyframes match.
pub const SAME_FRAMES: f64 = 0.9;

/// Two videos' lengths (and matched frames' times) agree within this many seconds, or [`SAME_SLACK`] of the
/// longer, whichever is more.
pub const SAME_SECONDS: f64 = 1.0;

/// See [`SAME_SECONDS`].
pub const SAME_SLACK: f64 = 0.01;

/// At most this many keyframes of each video are lined up in order (evenly picked beyond that).
pub const MAX_ALIGN: usize = 2_000;

/// At most this many pictures are compared pair by pair for lookalikes (the rest are left for the next pass).
pub const MAX_PICTURES: usize = 60_000;

// ------------------------------------------------------------------------------------------------ the hashes

/// Keeps a picture's (key "") or a keyframe's hash, replacing the one it had.
pub fn keep_hash(st: &Store, resource_id: i64, key: &str, hash: u64) -> Result<()> {
    pictures::ensure(st)?;
    db::exec(
        st,
        "INSERT INTO picture_hashes(resource_id, key, hash) VALUES (?, ?, ?) \
         ON CONFLICT(resource_id, key) DO UPDATE SET hash = excluded.hash",
        &[
            Py::Int(resource_id.into()),
            Py::Str(key.into()),
            Py::Int((hash as i64).into()),
        ],
    )?;
    db::commit(st)
}

/// One hashed picture or keyframe.
#[derive(Clone, Debug, PartialEq)]
pub struct Hashed {
    pub resource: i64,
    pub key: String,
    pub hash: u64,
}

/// Pictures whose hash is only a `phash` fact (looked at before the hashes were kept here) copied in.
pub fn catch_up(st: &Store) -> Result<usize> {
    let rows = db::all(
        st,
        "SELECT f.resource_id AS rid, json_extract(f.data, '$.phash') AS h FROM resource_facts f \
         WHERE json_extract(f.data, '$.phash') IS NOT NULL AND NOT EXISTS \
         (SELECT 1 FROM picture_hashes p WHERE p.resource_id = f.resource_id AND p.key = '')",
        &[],
    )?;
    let mut n = 0;
    for r in &rows {
        let (Some(rid), Some(h)) = (
            db::i(db::at(r, "rid")),
            phash::parse(&db::at(r, "h").to_str()),
        ) else {
            continue;
        };
        db::exec(
            st,
            "INSERT OR IGNORE INTO picture_hashes(resource_id, key, hash) VALUES (?, '', ?)",
            &[Py::Int(rid.into()), Py::Int((h as i64).into())],
        )?;
        n += 1;
    }
    if n > 0 {
        db::commit(st)?;
    }
    Ok(n)
}

fn hashed(st: &Store, extra: &str, args: &[Py]) -> Result<Vec<Hashed>> {
    pictures::ensure(st)?;
    catch_up(st)?;
    let rows = db::all(
        st,
        &format!("SELECT resource_id, key, hash FROM picture_hashes {extra}"),
        args,
    )?;
    Ok(rows
        .iter()
        .filter_map(|r| {
            Some(Hashed {
                resource: db::i(db::at(r, "resource_id"))?,
                key: db::at(r, "key").to_str(),
                hash: db::i(db::at(r, "hash"))? as u64,
            })
        })
        .collect())
}

// ------------------------------------------------------------------------------------------------ pure parts

/// The pairs of `hashes` at most `bits` apart: (i, j, distance), i < j.
pub fn near_pairs(hashes: &[u64], bits: u32) -> Vec<(usize, usize, u32)> {
    let mut out = Vec::new();
    for i in 0..hashes.len() {
        for j in i + 1..hashes.len() {
            let d = phash::distance(hashes[i], hashes[j]);
            if d <= bits {
                out.push((i, j, d));
            }
        }
    }
    out
}

/// Groups of `n` items joined by `edges` (union-find): only groups of two or more, each in order, smallest first.
pub fn groups(n: usize, edges: &[(usize, usize)]) -> Vec<Vec<usize>> {
    let mut parent: Vec<usize> = (0..n).collect();
    fn root(p: &mut [usize], mut x: usize) -> usize {
        while p[x] != x {
            p[x] = p[p[x]];
            x = p[x];
        }
        x
    }
    for &(a, b) in edges {
        let (ra, rb) = (root(&mut parent, a), root(&mut parent, b));
        if ra != rb {
            parent[ra.max(rb)] = ra.min(rb);
        }
    }
    let mut by: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for i in 0..n {
        let r = root(&mut parent, i);
        by.entry(r).or_default().push(i);
    }
    by.into_values().filter(|g| g.len() > 1).collect()
}

/// Videos that share keyframes: (a, b, share) with a < b, where share is the part of the shorter one's keyframes
/// that are within [`FRAME_BITS`] of one of the other's, at least [`SIMILAR_SHARE`]. This ignores order, length and
/// how many frames each has, so it only finds candidates: [`compare_videos`] says whether they are the same. Candidates come from 16-bit chunks of the
/// hashes (two hashes 3 bits apart share at least one of their four chunks), so no two videos' frames are all
/// compared.
pub fn same_videos(frames: &BTreeMap<i64, Vec<u64>>) -> Vec<(i64, i64, f64)> {
    let mut buckets: HashMap<(u8, u16), Vec<(i64, usize)>> = HashMap::new();
    for (&v, hs) in frames {
        for (i, h) in hs.iter().enumerate() {
            for c in 0..4u8 {
                let chunk = ((h >> (u32::from(c) * 16)) & 0xffff) as u16;
                buckets.entry((c, chunk)).or_default().push((v, i));
            }
        }
    }
    // for each pair of videos, which of each one's frames found a match in the other
    let mut hits: HashMap<(i64, i64), (HashSet<usize>, HashSet<usize>)> = HashMap::new();
    for list in buckets.values() {
        if list.len() < 2 || list.len() > 5_000 {
            continue; // a chunk every frame has (a flat picture) says nothing
        }
        for (x, &(va, ia)) in list.iter().enumerate() {
            for &(vb, ib) in &list[x + 1..] {
                if va == vb {
                    continue;
                }
                let (ha, hb) = (frames[&va][ia], frames[&vb][ib]);
                if phash::distance(ha, hb) > FRAME_BITS {
                    continue;
                }
                let (a, b, fa, fb) = if va < vb {
                    (va, vb, ia, ib)
                } else {
                    (vb, va, ib, ia)
                };
                let e = hits.entry((a, b)).or_default();
                e.0.insert(fa);
                e.1.insert(fb);
            }
        }
    }
    let mut out: Vec<(i64, i64, f64)> = hits
        .into_iter()
        .filter_map(|((a, b), (fa, fb))| {
            let (na, nb) = (frames[&a].len(), frames[&b].len());
            let share = if na <= nb {
                fa.len() as f64 / na.max(1) as f64
            } else {
                fb.len() as f64 / nb.max(1) as f64
            };
            (share >= SIMILAR_SHARE).then_some((a, b, (share * 1000.0).round() / 1000.0))
        })
        .collect();
    out.sort_by(|x, y| x.0.cmp(&y.0).then(x.1.cmp(&y.1)));
    out
}

/// One keyframe: its time in seconds (from its key, `t=000012.500`), if known, and its hash.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frame {
    pub t: Option<f64>,
    pub hash: u64,
}

/// The time in a keyframe's key (`t=000012.500` or `t=000012.500/face=000`).
pub fn key_time(key: &str) -> Option<f64> {
    key.strip_prefix("t=")?
        .split('/')
        .next()?
        .parse::<f64>()
        .ok()
        .filter(|t| t.is_finite())
}

/// How two videos compare, from their keyframes in order and their lengths.
#[derive(Clone, Debug, PartialEq)]
pub struct VideoMatch {
    /// The same video: the same frames in the same order at the same times, and the same length.
    pub same: bool,
    /// 0 to 1: the share of both videos' keyframes that line up in order, times how close their lengths are.
    pub score: f64,
    /// Keyframes that line up in order.
    pub matched: usize,
    /// Each video's keyframes.
    pub frames: (usize, usize),
    /// Each video's length in seconds, if known.
    pub seconds: (Option<f64>, Option<f64>),
    /// Why they are not the same video (empty when they are), in plain words.
    pub why: Vec<String>,
}

fn tolerance(longest: f64) -> f64 {
    SAME_SECONDS.max(SAME_SLACK * longest)
}

/// At most `n` of `frames`, evenly picked.
fn thin(frames: &[Frame], n: usize) -> Vec<Frame> {
    if frames.len() <= n {
        return frames.to_vec();
    }
    (0..n).map(|i| frames[i * frames.len() / n]).collect()
}

/// The longest run of keyframes the two videos have in the same order (each within [`FRAME_BITS`]): pairs (i, j).
fn in_order(a: &[Frame], b: &[Frame]) -> Vec<(usize, usize)> {
    let (n, m) = (a.len(), b.len());
    // lcs[i][j]: the longest common run of a[i..] and b[j..]
    let mut lcs = vec![0u32; (n + 1) * (m + 1)];
    let at = |i: usize, j: usize| i * (m + 1) + j;
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            lcs[at(i, j)] = if phash::distance(a[i].hash, b[j].hash) <= FRAME_BITS {
                lcs[at(i + 1, j + 1)] + 1
            } else {
                lcs[at(i + 1, j)].max(lcs[at(i, j + 1)])
            };
        }
    }
    let (mut i, mut j, mut out) = (0, 0, Vec::new());
    while i < n && j < m {
        if phash::distance(a[i].hash, b[j].hash) <= FRAME_BITS
            && lcs[at(i, j)] == lcs[at(i + 1, j + 1)] + 1
        {
            out.push((i, j));
            i += 1;
            j += 1;
        } else if lcs[at(i + 1, j)] >= lcs[at(i, j + 1)] {
            i += 1;
        } else {
            j += 1;
        }
    }
    out
}

fn clock(s: f64) -> String {
    let s = s.max(0.0).round() as u64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

/// Compares two videos by their keyframes and lengths. They are the same video only when all of these hold: both
/// lengths are known and agree (within [`SAME_SECONDS`] or [`SAME_SLACK`]), at least [`SAME_FRAMES`] of the longer
/// one's keyframes line up with the other's in the same order, and the frames that line up are at the same times.
/// Otherwise the score says how alike they are and `why` says what differs.
pub fn compare_videos(a: &[Frame], sa: Option<f64>, b: &[Frame], sb: Option<f64>) -> VideoMatch {
    let sorted = |f: &[Frame]| {
        let mut v = f.to_vec();
        v.sort_by(|x, y| x.t.unwrap_or(f64::MAX).total_cmp(&y.t.unwrap_or(f64::MAX)));
        thin(&v, MAX_ALIGN)
    };
    let (a, b) = (sorted(a), sorted(b));
    let (na, nb) = (a.len(), b.len());
    let pairs = in_order(&a, &b);
    let matched = pairs.len();
    let seconds = (sa.filter(|s| *s > 0.0), sb.filter(|s| *s > 0.0));
    let longest = seconds.0.unwrap_or(0.0).max(seconds.1.unwrap_or(0.0));
    let tol = tolerance(longest);
    let mut why = Vec::new();
    // lengths
    let length_ratio = match seconds {
        (Some(x), Some(y)) => {
            if (x - y).abs() > tol {
                why.push(format!("different lengths ({} and {})", clock(x), clock(y)));
            }
            x.min(y) / x.max(y)
        }
        _ => {
            why.push("a length isn't known".into());
            1.0
        }
    };
    // frames in order
    let most = na.max(nb).max(1);
    if (matched as f64) < SAME_FRAMES * most as f64 {
        let unordered = {
            let small = if na <= nb { &a } else { &b };
            let big = if na <= nb { &b } else { &a };
            small
                .iter()
                .filter(|f| {
                    big.iter()
                        .any(|g| phash::distance(f.hash, g.hash) <= FRAME_BITS)
                })
                .count()
        };
        if unordered > matched + matched / 10 {
            why.push("some shared frames come in a different order".into());
        }
        why.push(format!(
            "{matched} of {most} keyframes line up ({}%)",
            (100.0 * matched as f64 / most as f64).floor()
        ));
    }
    if na != nb && (na.abs_diff(nb) as f64) > (1.0 - SAME_FRAMES) * most as f64 {
        why.push(format!("{na} and {nb} keyframes"));
    }
    // times of the frames that line up
    let offsets: Vec<f64> = pairs
        .iter()
        .filter_map(|&(i, j)| Some(b[j].t? - a[i].t?))
        .collect();
    if offsets.len() < matched || matched == 0 {
        if matched > 0 {
            why.push("some keyframes' times aren't known".into());
        }
    } else {
        let mut sorted = offsets.clone();
        sorted.sort_by(f64::total_cmp);
        let median = sorted[sorted.len() / 2];
        let on_time = offsets
            .iter()
            .filter(|o| (*o - median).abs() <= tol)
            .count();
        if median.abs() > tol {
            why.push(format!("the same frames come {:.1} s apart", median.abs()));
        } else if (on_time as f64) < SAME_FRAMES * matched as f64 {
            why.push("the same frames come at different times".into());
        }
    }
    let score = (2.0 * matched as f64 / (na + nb).max(1) as f64) * length_ratio;
    VideoMatch {
        same: why.is_empty() && matched > 0,
        score: (score * 1000.0).round() / 1000.0,
        matched,
        frames: (na, nb),
        seconds,
        why,
    }
}

/// The great-circle distance in km.
pub fn km(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> f64 {
    let (p1, p2) = (lat1.to_radians(), lat2.to_radians());
    let (dp, dl) = ((lat2 - lat1).to_radians(), (lon2 - lon1).to_radians());
    let a = (dp / 2.0).sin().powi(2) + p1.cos() * p2.cos() * (dl / 2.0).sin().powi(2);
    6371.0 * 2.0 * a.sqrt().atan2((1.0 - a).sqrt())
}

/// Sorts hits by `sort`: `date` (oldest first), `name`, or anything else as they are (closest first).
pub fn sort_hits(hits: &mut [Value], sort: &str) {
    match sort {
        "date" => hits.sort_by(|a, b| {
            let d = |v: &Value| v["dated"].as_f64().unwrap_or(f64::MAX);
            d(a).total_cmp(&d(b))
        }),
        "name" => hits.sort_by(|a, b| {
            let n = |v: &Value| {
                v["title"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .or(v["name"].as_str())
                    .unwrap_or_default()
                    .to_lowercase()
            };
            n(a).cmp(&n(b))
        }),
        _ => {}
    }
}

// ------------------------------------------------------------------------------------------------ the catalogue

/// What a hit says about its resource: its ref, title, name, kind, size, date and place.
fn about(st: &Store, ids: &[i64]) -> Result<HashMap<i64, Value>> {
    let mut out = HashMap::new();
    for chunk in ids.chunks(500) {
        let marks = vec!["?"; chunk.len()].join(",");
        let args: Vec<Py> = chunk.iter().map(|i| Py::Int((*i).into())).collect();
        let rows = db::all(
            st,
            &format!(
                "SELECT id, title, name, kind, size, dated, lat, lon, path, digest FROM resources WHERE id IN ({marks})"
            ),
            &args,
        )?;
        for r in &rows {
            let Some(id) = db::i(db::at(r, "id")) else {
                continue;
            };
            let text = |k: &str| match db::at(r, k) {
                Py::None => Value::Null,
                v => json!(v.to_str()),
            };
            let num = |k: &str| match db::at(r, k) {
                Py::Float(f) => json!(f),
                Py::Int(_) => json!(db::i(db::at(r, k))),
                _ => Value::Null,
            };
            out.insert(
                id,
                json!({"resource": format!("x{id}"), "title": text("title"), "name": text("name"),
                       "kind": text("kind"), "size": num("size"), "dated": num("dated"), "lat": num("lat"),
                       "lon": num("lon"), "path": text("path")}),
            );
        }
    }
    Ok(out)
}

/// A keyframe's derivative id and time, by key.
fn keyframe(st: &Store, rid: i64, key: &str) -> Result<Option<(i64, Option<f64>)>> {
    if key.is_empty() {
        return Ok(None);
    }
    let row = db::one(
        st,
        "SELECT id, t0 FROM derivatives WHERE resource_id = ? AND kind = 'keyframe' AND key = ? ORDER BY id DESC LIMIT 1",
        &[Py::Int(rid.into()), Py::Str(key.into())],
    )?;
    Ok(row.and_then(|r| {
        let t = match db::at(&r, "t0") {
            Py::Float(f) => Some(*f),
            Py::Int(_) => db::i(db::at(&r, "t0")).map(|i| i as f64),
            _ => None,
        };
        db::i(db::at(&r, "id")).map(|id| (id, t))
    }))
}

/// A hit: the resource's facts, with the keyframe (`key`, `t`, `image`) when it is one.
fn hit(st: &Store, base: &Value, rid: i64, key: &str) -> Result<Value> {
    let mut v = base.clone();
    v["key"] = json!(key);
    v["t"] = Value::Null;
    v["image"] = Value::Null;
    if let Some((d, t)) = keyframe(st, rid, key)? {
        v["t"] = json!(t);
        v["image"] = json!(format!("/api/resources/x{rid}/derivatives/{d}/file"));
    }
    Ok(v)
}

/// Near-copies of one picture or keyframe (or, for a video without a key, of any of its keyframes): every other
/// resource once, at its closest picture or keyframe, closest first.
pub fn copies(st: &Store, rid: i64, key: Option<&str>, bits: u32, limit: usize) -> Result<Value> {
    let all = hashed(st, "", &[])?;
    let mine: Vec<u64> = all
        .iter()
        .filter(|h| h.resource == rid && key.is_none_or(|k| h.key == k))
        .map(|h| h.hash)
        .collect();
    if mine.is_empty() {
        return Err(PyError::new(
            "LookupError",
            format!(
                "x{rid} has no lookalike hash yet: run Look at my pictures or Look at my videos"
            ),
        ));
    }
    let mut best: HashMap<i64, (u32, String)> = HashMap::new();
    for h in all.iter().filter(|h| h.resource != rid) {
        let d = mine
            .iter()
            .map(|m| phash::distance(*m, h.hash))
            .min()
            .unwrap_or(64);
        if d > bits {
            continue;
        }
        if best.get(&h.resource).is_none_or(|(b, _)| d < *b) {
            best.insert(h.resource, (d, h.key.clone()));
        }
    }
    let mut found: Vec<(i64, u32, String)> =
        best.into_iter().map(|(r, (d, k))| (r, d, k)).collect();
    found.sort_by(|a, b| a.1.cmp(&b.1).then(a.0.cmp(&b.0)));
    found.truncate(limit);
    let ids: Vec<i64> = found.iter().map(|f| f.0).collect();
    let facts = about(st, &ids)?;
    let mut out = Vec::new();
    for (r, d, k) in found {
        let Some(base) = facts.get(&r) else { continue };
        let mut v = hit(st, base, r, &k)?;
        v["bits"] = json!(d);
        v["similarity"] = json!(((64 - d) as f64 / 64.0 * 1000.0).round() / 1000.0);
        out.push(v);
    }
    Ok(json!({"pictures": out, "by": "copies", "bits": bits}))
}

/// What was taken near a picture or video in time (within `hours`) or place (within `km`), nearest in time first,
/// and, for a keyframe, the video's keyframes within `around` seconds of it.
pub fn nearby(
    st: &Store,
    rid: i64,
    key: Option<&str>,
    hours: f64,
    within_km: f64,
    around: f64,
    limit: usize,
) -> Result<Value> {
    let me = about(st, &[rid])?
        .remove(&rid)
        .ok_or_else(|| PyError::new("LookupError", format!("x{rid}: no such file")))?;
    let (dated, lat, lon) = (me["dated"].as_f64(), me["lat"].as_f64(), me["lon"].as_f64());
    let mut found: Vec<Value> = Vec::new();
    if dated.is_some() || (lat.is_some() && lon.is_some()) {
        let span = hours.max(0.0) * 3600.0;
        let rows = db::all(
            st,
            "SELECT id, dated, lat, lon FROM resources WHERE kind IN ('image', 'video') AND id != ? AND state = 'ok' \
             AND ((dated IS NOT NULL AND ? IS NOT NULL AND abs(dated - ?) <= ?) OR (lat IS NOT NULL AND ? IS NOT NULL)) \
             LIMIT 20000",
            &[
                Py::Int(rid.into()),
                dated.map_or(Py::None, Py::Float),
                Py::Float(dated.unwrap_or(0.0)),
                Py::Float(span),
                lat.map_or(Py::None, Py::Float),
            ],
        )?;
        let mut near: Vec<(f64, i64, Option<f64>, Option<f64>)> = Vec::new();
        for r in &rows {
            let Some(id) = db::i(db::at(r, "id")) else {
                continue;
            };
            let f = |k: &str| match db::at(r, k) {
                Py::Float(x) => Some(*x),
                Py::Int(_) => db::i(db::at(r, k)).map(|i| i as f64),
                _ => None,
            };
            let apart_s = match (dated, f("dated")) {
                (Some(a), Some(b)) => Some((a - b).abs()),
                _ => None,
            };
            let apart_km = match (lat, lon, f("lat"), f("lon")) {
                (Some(a), Some(b), Some(c), Some(d)) => Some(km(a, b, c, d)),
                _ => None,
            };
            let in_time = apart_s.is_some_and(|s| s <= span);
            let in_place = apart_km.is_some_and(|k| k <= within_km);
            if !(in_time || in_place) {
                continue;
            }
            near.push((apart_s.unwrap_or(f64::MAX), id, apart_s, apart_km));
        }
        near.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        near.truncate(limit);
        let ids: Vec<i64> = near.iter().map(|n| n.1).collect();
        let facts = about(st, &ids)?;
        for (_, id, s, k) in near {
            let Some(base) = facts.get(&id) else { continue };
            let mut v = base.clone();
            v["seconds_apart"] = json!(s.map(f64::round));
            v["km_apart"] = json!(k.map(|k| (k * 100.0).round() / 100.0));
            found.push(v);
        }
    }
    // the frames around a keyframe, in the same video
    let mut frames = Vec::new();
    if let Some((_, Some(t))) = key.map(|k| keyframe(st, rid, k)).transpose()?.flatten() {
        let rows = db::all(
            st,
            "SELECT id, key, t0 FROM derivatives WHERE resource_id = ? AND kind = 'keyframe' AND t0 BETWEEN ? AND ? \
             ORDER BY t0",
            &[
                Py::Int(rid.into()),
                Py::Float(t - around),
                Py::Float(t + around),
            ],
        )?;
        for r in &rows {
            let (Some(d), t0) = (db::i(db::at(r, "id")), db::at(r, "t0")) else {
                continue;
            };
            let t0 = match t0 {
                Py::Float(x) => *x,
                _ => db::i(t0).unwrap_or(0) as f64,
            };
            frames.push(json!({"key": db::at(r, "key").to_str(), "t": t0,
                               "image": format!("/api/resources/x{rid}/derivatives/{d}/file")}));
        }
    }
    Ok(
        json!({"resource": format!("x{rid}"), "dated": me["dated"], "lat": me["lat"], "lon": me["lon"],
              "hours": hours, "km": within_km, "pictures": found, "frames": frames}),
    )
}

// ------------------------------------------------------------------------------------------------ duplicates

/// The pairs marked "not duplicates".
fn distinct(st: &Store) -> Result<HashSet<(i64, i64)>> {
    if !pictures::SCHEMA.present(st)? {
        return Ok(HashSet::new());
    }
    pictures::ensure(st)?;
    let rows = db::all(st, "SELECT a, b FROM lookalike_distinct", &[])?;
    Ok(rows
        .iter()
        .filter_map(|r| Some((db::i(db::at(r, "a"))?, db::i(db::at(r, "b"))?)))
        .collect())
}

fn pair(a: i64, b: i64) -> (i64, i64) {
    (a.min(b), a.max(b))
}

/// Marks every pair of `items` as not duplicates (or forgets that, `undo`).
pub fn mark_distinct(st: &Store, items: &[i64], undo: bool) -> Result<usize> {
    pictures::ensure(st)?;
    let mut n = 0;
    for (i, a) in items.iter().enumerate() {
        for b in &items[i + 1..] {
            if a == b {
                continue;
            }
            let (x, y) = pair(*a, *b);
            let sql = if undo {
                "DELETE FROM lookalike_distinct WHERE a = ? AND b = ?"
            } else {
                "INSERT OR IGNORE INTO lookalike_distinct(a, b) VALUES (?, ?)"
            };
            db::exec(st, sql, &[Py::Int(x.into()), Py::Int(y.into())])?;
            n += 1;
        }
    }
    db::commit(st)?;
    Ok(n)
}

/// The library's duplicates, in groups for review: `same file` (one sha256, or for large media one size and ends),
/// `looks alike` (pictures within `bits`), `same video` (the same keyframes in the same order at the same times, and
/// the same length: see [`compare_videos`]) and, apart from those, `similar video` (pairs that share many keyframes
/// but aren't the same video, best first, with a score and why). `kind` keeps only groups with a file of that kind.
/// Pairs marked not duplicates are left out.
pub fn duplicates(st: &Store, kind: Option<&str>, bits: u32, limit: usize) -> Result<Value> {
    duplicates_noted(st, kind, bits, limit, &|_| {})
}

/// [`duplicates`], saying what it is doing as it goes (`note`).
pub fn duplicates_noted(
    st: &Store,
    kind: Option<&str>,
    bits: u32,
    limit: usize,
    note: &dyn Fn(&str),
) -> Result<Value> {
    let not = distinct(st)?;
    note("Looking for the same file twice");
    let mut out: Vec<(String, Vec<i64>, Value)> = Vec::new();
    // the same file: one sha256 (kept, or worked out now for files of the same size that have none), else one content
    // key (size and ends, for large media)
    for (key, ids) in same_files(st)? {
        let edges: Vec<(usize, usize)> = (0..ids.len())
            .flat_map(|i| (i + 1..ids.len()).map(move |j| (i, j)))
            .filter(|&(i, j)| !not.contains(&pair(ids[i], ids[j])))
            .collect();
        for g in groups(ids.len(), &edges) {
            out.push((
                "same file".into(),
                g.iter().map(|&i| ids[i]).collect(),
                json!({"by": key}),
            ));
        }
    }
    // files already grouped as the same file aren't joined again by how they look
    let same_file: HashMap<i64, usize> = out
        .iter()
        .enumerate()
        .flat_map(|(g, x)| x.1.iter().map(move |r| (*r, g)))
        .collect();
    let skip = |a: i64, b: i64| {
        not.contains(&pair(a, b))
            || same_file
                .get(&a)
                .is_some_and(|g| same_file.get(&b) == Some(g))
    };
    let all = hashed(st, "", &[])?;
    note("Comparing pictures");
    // pictures that look alike
    let pics: Vec<&Hashed> = all
        .iter()
        .filter(|h| h.key.is_empty())
        .take(MAX_PICTURES)
        .collect();
    let hs: Vec<u64> = pics.iter().map(|h| h.hash).collect();
    let mut closest: HashMap<(usize, usize), u32> = HashMap::new();
    let edges: Vec<(usize, usize)> = near_pairs(&hs, bits)
        .into_iter()
        .filter(|&(i, j, _)| !skip(pics[i].resource, pics[j].resource))
        .map(|(i, j, d)| {
            closest.insert((i, j), d);
            (i, j)
        })
        .collect();
    for g in groups(pics.len(), &edges) {
        let worst = closest
            .iter()
            .filter(|((i, j), _)| g.contains(i) && g.contains(j))
            .map(|(_, d)| *d)
            .max()
            .unwrap_or(0);
        out.push((
            "looks alike".into(),
            g.iter().map(|&i| pics[i].resource).collect(),
            json!({"bits": worst, "score": f64::from(64 - worst.min(64)) / 64.0}),
        ));
    }
    note("Comparing videos");
    // videos: candidates share keyframes; only those with the same frames in the same order at the same times, and
    // the same length, are the same video; the rest are similar, with a score
    let mut timed: BTreeMap<i64, Vec<Frame>> = BTreeMap::new();
    for h in all.iter().filter(|h| !h.key.is_empty()) {
        timed.entry(h.resource).or_default().push(Frame {
            t: key_time(&h.key),
            hash: h.hash,
        });
    }
    let frames: BTreeMap<i64, Vec<u64>> = timed
        .iter()
        .map(|(v, f)| (*v, f.iter().map(|x| x.hash).collect()))
        .collect();
    let candidates: Vec<(i64, i64, f64)> = same_videos(&frames)
        .into_iter()
        .filter(|(a, b, _)| !skip(*a, *b))
        .collect();
    let lengths = seconds_of(
        st,
        &candidates
            .iter()
            .flat_map(|c| [c.0, c.1])
            .collect::<Vec<i64>>(),
    )?;
    let mut same: Vec<(i64, i64, VideoMatch)> = Vec::new();
    let mut similar: Vec<(i64, i64, f64, VideoMatch)> = Vec::new();
    for (a, b, share) in candidates {
        let m = compare_videos(
            &timed[&a],
            lengths.get(&a).copied(),
            &timed[&b],
            lengths.get(&b).copied(),
        );
        if m.same {
            same.push((a, b, m));
        } else {
            similar.push((a, b, share, m));
        }
    }
    let vids: Vec<i64> = timed.keys().copied().collect();
    let at: HashMap<i64, usize> = vids.iter().enumerate().map(|(i, v)| (*v, i)).collect();
    let edges: Vec<(usize, usize)> = same.iter().map(|(a, b, _)| (at[a], at[b])).collect();
    let grouped = groups(vids.len(), &edges);
    for g in &grouped {
        let ids: Vec<i64> = g.iter().map(|&i| vids[i]).collect();
        let score = same
            .iter()
            .filter(|(a, b, _)| ids.contains(a) && ids.contains(b))
            .map(|m| m.2.score)
            .fold(1.0_f64, f64::min);
        out.push((
            "same video".into(),
            ids,
            json!({"score": score, "share": score}),
        ));
    }
    // a similar pair already in one same-video group (joined through a third) isn't listed again
    let group_of: HashMap<i64, usize> = grouped
        .iter()
        .enumerate()
        .flat_map(|(n, g)| {
            let vids = &vids;
            g.iter().map(move |&i| (vids[i], n))
        })
        .collect();
    similar.retain(|(a, b, _, _)| !group_of.get(a).is_some_and(|g| group_of.get(b) == Some(g)));
    similar.sort_by(|x, y| {
        y.3.score
            .total_cmp(&x.3.score)
            .then(x.0.cmp(&y.0))
            .then(x.1.cmp(&y.1))
    });
    for (a, b, share, m) in similar {
        out.push((
            "similar video".into(),
            vec![a, b],
            json!({"score": m.score, "share": share, "matched": m.matched,
                   "frames": [m.frames.0, m.frames.1], "seconds": [m.seconds.0, m.seconds.1], "why": m.why}),
        ));
    }
    // what each group shows
    let ids: Vec<i64> = out.iter().flat_map(|g| g.1.iter().copied()).collect();
    let facts = about(st, &ids)?;
    let mut listed = Vec::new();
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for (how, members, extra) in out {
        let items: Vec<Value> = members
            .iter()
            .filter_map(|m| facts.get(m).cloned())
            .collect();
        if items.len() < 2 {
            continue;
        }
        if let Some(k) = kind
            && !items.iter().any(|i| i["kind"].as_str() == Some(k))
        {
            continue;
        }
        let first_frame = if how == "same video" || how == "similar video" {
            members
                .first()
                .map(|m| first_keyframe(st, *m))
                .transpose()?
                .flatten()
        } else {
            None
        };
        *counts.entry(how.clone()).or_default() += 1;
        let size: f64 = items
            .iter()
            .skip(1)
            .filter_map(|i| i["size"].as_f64())
            .sum();
        listed.push(json!({"how": how, "items": items, "detail": extra, "frame": first_frame,
                           "spare_bytes": if how == "same file" { json!(size) } else { Value::Null }}));
        if listed.len() >= limit {
            break;
        }
    }
    Ok(json!({"groups": listed, "counts": counts, "bits": bits}))
}

// ------------------------------------------------------------------------------------------------ the last look

fn now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}

/// Looks for the library's duplicates ([`duplicates_noted`]) and keeps what it found as the last look for `kind`,
/// with when (`at`) and how long it took (`seconds`).
pub fn look(
    st: &Store,
    kind: Option<&str>,
    bits: u32,
    limit: usize,
    note: &dyn Fn(&str),
) -> Result<Value> {
    let started = now();
    let mut found = duplicates_noted(st, kind, bits, limit, note)?;
    let at = now();
    let seconds = ((at - started) * 10.0).round() / 10.0;
    found["at"] = json!(at);
    found["seconds"] = json!(seconds);
    pictures::ensure(st)?;
    db::exec(
        st,
        "INSERT INTO lookalike_found(kind, at, seconds, result) VALUES (?, ?, ?, ?) \
         ON CONFLICT(kind) DO UPDATE SET at = excluded.at, seconds = excluded.seconds, result = excluded.result",
        &[
            Py::Str(kind.unwrap_or("").into()),
            Py::Float(at),
            Py::Float(seconds),
            Py::Str(found.to_string()),
        ],
    )?;
    db::commit(st)?;
    Ok(found)
}

/// The last look for `kind` as it was kept (`at`: when), or None if it was never looked for. Groups since marked
/// not duplicates are left out.
pub fn last_look(st: &Store, kind: Option<&str>) -> Result<Option<Value>> {
    pictures::ensure(st)?;
    let row = db::one(
        st,
        "SELECT result FROM lookalike_found WHERE kind = ?",
        &[Py::Str(kind.unwrap_or("").into())],
    )?;
    let Some(r) = row else { return Ok(None) };
    let Ok(mut found) = serde_json::from_str::<Value>(&db::at(&r, "result").to_str()) else {
        return Ok(None);
    };
    let not = distinct(st)?;
    if !not.is_empty()
        && let Some(groups) = found.get_mut("groups").and_then(Value::as_array_mut)
    {
        let ids = |g: &Value| -> Vec<i64> {
            g["items"]
                .as_array()
                .map(|i| {
                    i.iter()
                        .filter_map(|x| x["resource"].as_str()?.strip_prefix('x')?.parse().ok())
                        .collect()
                })
                .unwrap_or_default()
        };
        groups.retain(|g| {
            let r = ids(g);
            !r.iter()
                .enumerate()
                .all(|(i, a)| r[i + 1..].iter().all(|b| not.contains(&pair(*a, *b))))
                || r.len() < 2
        });
    }
    Ok(Some(found))
}

/// Files up to this size are hashed whole when their sha256 isn't kept; larger ones by size and their ends.
const HASH_WHOLE: u64 = 256 * 1024 * 1024;

/// A file's sha256 (`sha256`), or for a large one its size and first and last 64 KiB (`ends`); None if unreadable.
pub fn file_key(path: &std::path::Path) -> Option<(String, &'static str)> {
    use sha2::{Digest, Sha256};
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    let mut h = Sha256::new();
    if len <= HASH_WHOLE {
        let mut buf = vec![0u8; 1 << 20];
        loop {
            let n = f.read(&mut buf).ok()?;
            if n == 0 {
                break;
            }
            h.update(&buf[..n]);
        }
        return Some((format!("{:x}", h.finalize()), "sha256"));
    }
    let mut buf = vec![0u8; 64 * 1024];
    h.update(len.to_le_bytes());
    f.read_exact(&mut buf).ok()?;
    h.update(&buf);
    f.seek(SeekFrom::End(-(buf.len() as i64))).ok()?;
    f.read_exact(&mut buf).ok()?;
    h.update(&buf);
    Some((format!("{:x}", h.finalize()), "ends"))
}

/// A file's key (`sha256:<hex>` or `ends:<hex>`), worked out once and kept by path, size and modified time, so an
/// unchanged file isn't read again on the next look (the Duplicates page waited minutes on a big library). None when
/// the file isn't there or can't be read.
fn kept_file_key(st: &Store, path: &str) -> Result<Option<String>> {
    let p = std::path::Path::new(path);
    let Ok(meta) = std::fs::metadata(p) else {
        return Ok(None);
    };
    if !meta.is_file() {
        return Ok(None);
    }
    let size = i64::try_from(meta.len()).unwrap_or(i64::MAX);
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| i64::try_from(d.as_nanos()).unwrap_or(i64::MAX));
    let row = db::one(
        st,
        "SELECT key FROM lookalike_file_keys WHERE path = ? AND size = ? AND mtime_ns = ?",
        &[
            Py::Str(path.into()),
            Py::Int(size.into()),
            Py::Int(mtime.into()),
        ],
    )?;
    if let Some(r) = row {
        return Ok(Some(db::at(&r, "key").to_str()));
    }
    let Some((k, how)) = file_key(p) else {
        return Ok(None);
    };
    let key = format!("{}:{k}", if how == "sha256" { "sha256" } else { "ends" });
    db::exec(
        st,
        "INSERT INTO lookalike_file_keys(path, size, mtime_ns, key) VALUES (?, ?, ?, ?) \
         ON CONFLICT(path) DO UPDATE SET size = excluded.size, mtime_ns = excluded.mtime_ns, key = excluded.key",
        &[
            Py::Str(path.into()),
            Py::Int(size.into()),
            Py::Int(mtime.into()),
            Py::Str(key.clone()),
        ],
    )?;
    db::commit(st)?;
    Ok(Some(key))
}

/// Files that are the same: groups of resource ids by their kept digest, or, among files of one size with none kept,
/// by their sha256 (worked out once and kept in `lookalike_file_keys`), else by their content key.
fn same_files(st: &Store) -> Result<Vec<(String, Vec<i64>)>> {
    pictures::ensure(st)?;
    let rows = db::all(
        st,
        "SELECT r.id, r.digest, COALESCE(r.content_key, m.content_key) AS ck, COALESCE(r.path, m.path) AS p, \
         COALESCE(r.size, m.size) AS sz FROM resources r LEFT JOIN media m ON m.id = r.media_id \
         WHERE r.state = 'ok' AND r.parent_id IS NULL AND COALESCE(r.size, m.size) > 0 \
         AND COALESCE(r.size, m.size) IN (SELECT COALESCE(r2.size, m2.size) FROM resources r2 \
           LEFT JOIN media m2 ON m2.id = r2.media_id WHERE r2.state = 'ok' AND r2.parent_id IS NULL \
           GROUP BY 1 HAVING count(*) > 1) \
         LIMIT 50000",
        &[],
    )?;
    let text = |r: &pycompat::Dict, k: &str| match db::at(r, k) {
        Py::None => None,
        v => Some(v.to_str()).filter(|t| !t.is_empty()),
    };
    let mut by: BTreeMap<String, Vec<i64>> = BTreeMap::new();
    for r in &rows {
        let Some(id) = db::i(db::at(r, "id")) else {
            continue;
        };
        let size = db::i(db::at(r, "sz")).unwrap_or(0);
        let key = match text(r, "digest") {
            Some(d) => Some(format!("sha256:{d}")),
            None => text(r, "p")
                .map(|p| kept_file_key(st, &p))
                .transpose()?
                .flatten()
                .or_else(|| text(r, "ck").map(|c| format!("ck:{size}:{c}"))),
        };
        if let Some(k) = key {
            by.entry(k).or_default().push(id);
        }
    }
    Ok(by
        .into_iter()
        .filter(|(_, ids)| ids.len() > 1)
        .map(|(k, ids)| (k.split(':').next().unwrap_or("sha256").to_string(), ids))
        .collect())
}

/// Videos' lengths in seconds (their own, else their recording's), where known.
fn seconds_of(st: &Store, ids: &[i64]) -> Result<HashMap<i64, f64>> {
    let mut out = HashMap::new();
    let mut ids = ids.to_vec();
    ids.sort_unstable();
    ids.dedup();
    for chunk in ids.chunks(500) {
        let marks = vec!["?"; chunk.len()].join(",");
        let args: Vec<Py> = chunk.iter().map(|i| Py::Int((*i).into())).collect();
        let rows = db::all(
            st,
            &format!(
                "SELECT r.id, COALESCE(r.duration, m.duration) AS d FROM resources r \
                 LEFT JOIN media m ON m.id = r.media_id WHERE r.id IN ({marks})"
            ),
            &args,
        )?;
        for r in &rows {
            let d = match db::at(r, "d") {
                Py::Float(f) => Some(*f),
                Py::Int(_) => db::i(db::at(r, "d")).map(|i| i as f64),
                _ => None,
            };
            if let (Some(id), Some(d)) = (db::i(db::at(r, "id")), d.filter(|d| *d > 0.0)) {
                out.insert(id, d);
            }
        }
    }
    Ok(out)
}

fn first_keyframe(st: &Store, rid: i64) -> Result<Option<String>> {
    let row = db::one(
        st,
        "SELECT id FROM derivatives WHERE resource_id = ? AND kind = 'keyframe' AND file IS NOT NULL ORDER BY t0 LIMIT 1",
        &[Py::Int(rid.into())],
    )?;
    Ok(row
        .and_then(|r| db::i(db::at(&r, "id")))
        .map(|d| format!("/api/resources/x{rid}/derivatives/{d}/file")))
}

// ------------------------------------------------------------------------------------------------ the routes

pub const ROUTES: [&str; 4] = [
    "GET /api/pictures/nearby",
    "GET /api/library/duplicates",
    "POST /api/library/duplicates/distinct",
    "POST /api/library/duplicates/look",
];

fn resource_of(req: &Request) -> Result<i64> {
    match fusion_resources::Ref::parse(req.q("resource").unwrap_or_default())? {
        fusion_resources::Ref::Resource(rid) => Ok(rid),
        fusion_resources::Ref::Media(_) => Err(PyError::new(
            "ValueError",
            "resource: a picture's or a video's x<id>",
        )),
    }
}

fn float_q(req: &Request, k: &str, or: f64) -> Result<f64> {
    match req.q(k).map(str::trim).filter(|s| !s.is_empty()) {
        None => Ok(or),
        Some(t) => t
            .parse::<f64>()
            .ok()
            .filter(|x| x.is_finite() && *x >= 0.0)
            .ok_or_else(|| PyError::new("ValueError", format!("{k}: a number, 0 or more"))),
    }
}

fn ids_of(v: &Value) -> Result<Vec<i64>> {
    let items = v
        .get("items")
        .and_then(Value::as_array)
        .ok_or_else(|| PyError::new("ValueError", "items: the group's files, [\"x1\", \"x2\"]"))?;
    let mut out = Vec::new();
    for i in items {
        let text = i
            .as_str()
            .map(str::to_string)
            .unwrap_or_else(|| i.to_string());
        match fusion_resources::Ref::parse(&text)? {
            fusion_resources::Ref::Resource(r) => out.push(r),
            fusion_resources::Ref::Media(_) => {
                return Err(PyError::new("ValueError", "items: files' x<id>"));
            }
        }
    }
    if out.len() < 2 {
        return Err(PyError::new("ValueError", "items: two files or more"));
    }
    Ok(out)
}

/// The similar route's `by=copies` (the CLIP side stays in `pictures`).
pub fn similar_copies(st: &Store, req: &Request, limit: usize) -> Result<Value> {
    let rid = resource_of(req)?;
    let key = req.q("key").map(str::trim).filter(|k| !k.is_empty());
    let bits = req.int_query("bits", i64::from(phash::NEAR))?.clamp(0, 32) as u32;
    copies(st, rid, key, bits, limit)
}

/// A route of these, answered; None for any other.
pub fn route(api: &Arc<Api>, route: &str, req: &Request) -> Option<Result<Reply>> {
    if !ROUTES.contains(&route) {
        return None;
    }
    Some(answer(api, route, req))
}

fn answer(api: &Arc<Api>, route: &str, req: &Request) -> Result<Reply> {
    let st = api.store()?;
    // a library that hasn't kept a file yet has no resources tables: nothing is alike yet (not an error)
    let kind_q = || {
        req.q("kind")
            .map(str::trim)
            .filter(|k| !k.is_empty() && *k != "all")
            .map(String::from)
    };
    let bits_q =
        || -> Result<u32> { Ok(req.int_query("bits", i64::from(COPY_BITS))?.clamp(0, 20) as u32) };
    let limit_q = || -> Result<usize> { Ok(req.int_query("limit", 200)?.clamp(1, 2000) as usize) };
    // a library that hasn't kept a file yet has no resources tables: nothing is alike yet (not an error)
    if matches!(
        route,
        "GET /api/library/duplicates" | "POST /api/library/duplicates/look"
    ) && !fusion_resources::schema::here(&st)?.present()
    {
        let never = req.q("cached").is_some();
        return Ok(Reply::ok(py_of_json(
            &json!({"groups": [], "counts": {}, "bits": COPY_BITS, "never": never}),
        )));
    }
    // the last look, at once (the page opens with it); `never` when there was none
    if route == "GET /api/library/duplicates"
        && req.q("cached").is_some_and(|c| c == "1" || c == "true")
    {
        let found = last_look(&st, kind_q().as_deref())?.unwrap_or_else(
            || json!({"groups": [], "counts": {}, "bits": COPY_BITS, "never": true}),
        );
        return Ok(Reply::ok(py_of_json(&found)));
    }
    // a look as a job: the page follows it and isn't left waiting on one long request
    if route == "POST /api/library/duplicates/look" {
        let body: Value = if req.body.is_empty() {
            json!({})
        } else {
            serde_json::from_slice(&req.body)
                .map_err(|e| PyError::new("ValueError", format!("the body: {e}")))?
        };
        let kind = body["kind"]
            .as_str()
            .map(str::trim)
            .filter(|k| !k.is_empty() && *k != "all")
            .map(String::from);
        let bits = body["bits"]
            .as_u64()
            .map_or(COPY_BITS, |b| b.min(20) as u32);
        let limit = body["limit"]
            .as_u64()
            .map_or(200, |l| l.clamp(1, 2000) as usize);
        let a = Arc::clone(api);
        let work: fusion_reads::jobs::Work = Arc::new(move |job| {
            let st = a.store()?;
            let note = |m: &str| job.add(py_of_json(&json!({"type": "note", "text": m})));
            look(&st, kind.as_deref(), bits, limit, &note).map(|v| py_of_json(&v))
        });
        let job = fusion_reads::jobs::new_job(api, "duplicates", "Finding duplicates", work);
        return Ok(Reply::Json {
            status: 202,
            body: py_of_json(&json!({"job": job.id.as_str()})),
        });
    }
    let found = match route {
        "GET /api/pictures/nearby" => {
            let rid = resource_of(req)?;
            let key = req.q("key").map(str::trim).filter(|k| !k.is_empty());
            let limit = req.int_query("limit", 48)?.clamp(1, 500) as usize;
            nearby(
                &st,
                rid,
                key,
                float_q(req, "hours", 3.0)?,
                float_q(req, "km", 0.5)?,
                float_q(req, "around", 60.0)?,
                limit,
            )?
        }
        "GET /api/library/duplicates" => {
            look(&st, kind_q().as_deref(), bits_q()?, limit_q()?, &|_| {})?
        }
        _ => {
            let body: Value = serde_json::from_slice(&req.body)
                .map_err(|e| PyError::new("ValueError", format!("the body: {e}")))?;
            let ids = ids_of(&body)?;
            let undo = body.get("undo").and_then(Value::as_bool).unwrap_or(false);
            let n = mark_distinct(&st, &ids, undo)?;
            json!({"pairs": n, "undo": undo})
        }
    };
    Ok(Reply::ok(py_of_json(&found)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn near_pairs_and_groups_join_chains() {
        let hs = [0u64, 0b111, 0b111_1111, u64::MAX];
        let pairs = near_pairs(&hs, 4);
        assert_eq!(pairs, vec![(0, 1, 3), (1, 2, 4)]);
        let edges: Vec<(usize, usize)> = pairs.iter().map(|p| (p.0, p.1)).collect();
        assert_eq!(groups(4, &edges), vec![vec![0, 1, 2]]);
        assert!(groups(3, &[]).is_empty());
    }

    #[test]
    fn same_videos_needs_most_frames_alike() {
        let a: Vec<u64> = (0..10u64)
            .map(|i| i.wrapping_mul(0x9E37_79B9_7F4A_7C15))
            .collect();
        // b: a copy of a's first 8 frames with a bit flipped, and 2 frames of its own
        let mut b: Vec<u64> = a.iter().take(8).map(|h| h ^ 1).collect();
        b.extend([0x0123_4567_89ab_cdef, 0xfedc_ba98_7654_3210]);
        // c: unlike either
        let c: Vec<u64> = (0..10u64)
            .map(|i| !i.wrapping_mul(0x2545_F491_4F6C_DD1D))
            .collect();
        let frames: BTreeMap<i64, Vec<u64>> = [(1, a), (2, b), (3, c)].into_iter().collect();
        let got = same_videos(&frames);
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!((got[0].0, got[0].1), (1, 2));
        assert!((got[0].2 - 0.8).abs() < 1e-9);
    }

    /// Ten invented keyframes, 6 s apart, well apart from each other.
    fn clip() -> Vec<Frame> {
        (0..10u64)
            .map(|i| Frame {
                t: Some(i as f64 * 6.0),
                hash: i.wrapping_add(1).wrapping_mul(0x9E37_79B9_7F4A_7C15),
            })
            .collect()
    }

    #[test]
    fn key_times() {
        assert_eq!(key_time("t=000012.500"), Some(12.5));
        assert_eq!(key_time("t=000001.000/face=000"), Some(1.0));
        assert_eq!(key_time(""), None);
        assert_eq!(key_time("shot=001"), None);
    }

    #[test]
    fn a_reencoded_copy_is_the_same_video() {
        let a = clip();
        // recompressed: every hash a bit off, times a little off, the length a little off
        let b: Vec<Frame> = a
            .iter()
            .map(|f| Frame {
                t: f.t.map(|t| t + 0.2),
                hash: f.hash ^ 0b101,
            })
            .collect();
        let m = compare_videos(&a, Some(60.0), &b, Some(60.4));
        assert!(m.same, "{m:?}");
        assert!(m.why.is_empty());
        assert_eq!(m.matched, 10);
        assert!(m.score > 0.99, "{m:?}");
    }

    #[test]
    fn a_shorter_cut_is_similar_not_the_same() {
        // the old rule (60% of the shorter one's frames anywhere in the other) called this the same video
        let a = clip();
        let mut b: Vec<Frame> = a.iter().take(7).copied().collect();
        b.push(Frame {
            t: Some(42.0),
            hash: 0x0123_4567_89ab_cdef,
        });
        let m = compare_videos(&a, Some(60.0), &b, Some(45.0));
        assert!(!m.same, "{m:?}");
        assert!(
            m.why
                .iter()
                .any(|w| w.contains("different lengths (1:00 and 0:45)")),
            "{m:?}"
        );
        assert!(
            m.why
                .iter()
                .any(|w| w.contains("7 of 10 keyframes line up")),
            "{m:?}"
        );
        assert!(m.score > 0.4 && m.score < 0.8, "{m:?}");
    }

    #[test]
    fn the_same_frames_in_another_order_are_not_the_same_video() {
        let a = clip();
        // the second half first, at the same times as a's frames
        let mut b: Vec<Frame> = a[5..].iter().chain(&a[..5]).copied().collect();
        for (i, f) in b.iter_mut().enumerate() {
            f.t = Some(i as f64 * 6.0);
        }
        let m = compare_videos(&a, Some(60.0), &b, Some(60.0));
        assert!(!m.same, "{m:?}");
        assert!(m.why.iter().any(|w| w.contains("different order")), "{m:?}");
        assert_eq!(m.matched, 5);
    }

    #[test]
    fn the_same_frames_later_on_are_not_the_same_video() {
        // an intro added: every frame 12 s later, the length the same (the end cut)
        let a = clip();
        let b: Vec<Frame> = a
            .iter()
            .map(|f| Frame {
                t: f.t.map(|t| t + 12.0),
                hash: f.hash,
            })
            .collect();
        let m = compare_videos(&a, Some(60.0), &b, Some(60.0));
        assert!(!m.same, "{m:?}");
        assert!(m.why.iter().any(|w| w.contains("12.0 s apart")), "{m:?}");
    }

    #[test]
    fn without_a_length_two_videos_are_only_similar() {
        let a = clip();
        let m = compare_videos(&a, Some(60.0), &a, None);
        assert!(!m.same, "{m:?}");
        assert_eq!(m.why, vec!["a length isn't known".to_string()]);
        assert!(m.score > 0.99);
    }

    #[test]
    fn file_keys() {
        let d = std::env::temp_dir().join(format!("lookalike-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&d);
        let (a, b, c) = (d.join("a"), d.join("b"), d.join("c"));
        for (p, body) in [(&a, "same bytes"), (&b, "same bytes"), (&c, "other byte")] {
            assert!(std::fs::write(p, body).is_ok());
        }
        let ka = file_key(&a);
        assert_eq!(ka.as_ref().map(|k| k.1), Some("sha256"));
        assert_eq!(ka, file_key(&b));
        assert_ne!(ka, file_key(&c));
        assert!(file_key(&d.join("none")).is_none());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn km_and_sorting() {
        let d = km(51.5007, -0.1246, 48.8584, 2.2945);
        assert!((d - 340.0).abs() < 5.0, "{d}");
        let mut hits = vec![
            json!({"title": "b", "dated": 20.0}),
            json!({"title": "", "name": "A", "dated": 10.0}),
            json!({"title": "c", "dated": null}),
        ];
        sort_hits(&mut hits, "date");
        assert_eq!(hits[0]["dated"], json!(10.0));
        assert_eq!(hits[2]["title"], json!("c"));
        sort_hits(&mut hits, "name");
        assert_eq!(hits[0]["name"], json!("A"));
    }
}
