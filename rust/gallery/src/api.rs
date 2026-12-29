//! `/api/gallery…` (ADR-195), behind the API's guard as every route is. Nothing here changes a file.
//!
//! - `GET /api/gallery`: how many photos and videos, by day, newest first. `kind` = photo|video|screenshot, `starred=1`,
//!   `archived=1` (only what's put away), `album` (a collection's id), `person` (a name), `place` (as `…/explore` gives
//!   it), `from` and `to` (days, `20260131`).
//! - `GET /api/gallery/items`: the same choice, the photos themselves, newest first (`offset`, `limit`; `find=x12`: `at`
//!   says where in the choice it is).
//! - `POST /api/gallery/of` (`{refs}`): these photos, in this order (what a search found).
//! - `GET /api/gallery/item/{ref}`: one: where it was taken, how it's shown, whether it moves, its albums.
//! - `GET /api/gallery/small/{ref}?side=320`: a small copy as it's shown; `v` in the address lets a browser keep it.
//! - `GET /api/gallery/full/{ref}`: the whole picture as it's shown, to keep (`original=1`: as it was taken).
//! - `GET /api/gallery/live/{ref}`: the video that moves with a photo.
//! - `GET /api/gallery/memories`: this day in earlier years. `GET /api/gallery/explore`: people, places and albums.
//! - `POST /api/gallery/archive` (`{refs, on}`): out of the days, still in albums and search.
//! - `POST /api/gallery/look/{ref}` (`{edit}`): the picture with these changes, to look at; nothing is kept.
//! - `PUT /api/gallery/edit/{ref}` (`{edit}`; null: as it was taken): shown this way from now on.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};

use fusion_catalogue::Store;
use fusion_config::Result;
use fusion_reads::api::{Api, Reply, Request, fail, handle, safe_name};
use fusion_reads::db::{self, value_error};
use fusion_resources::model::py_of_json;
use pycompat::Py;
use serde_json::{Value, json};

use crate::edit::Edit;
use crate::index::{self, Index, Item, key};
use crate::when::day;
use crate::{schema, small};

pub const ROUTES: [&str; 12] = [
    "GET /api/gallery",
    "GET /api/gallery/items",
    "POST /api/gallery/of",
    "GET /api/gallery/item/{ref}",
    "GET /api/gallery/small/{ref}",
    "GET /api/gallery/full/{ref}",
    "GET /api/gallery/live/{ref}",
    "GET /api/gallery/memories",
    "GET /api/gallery/explore",
    "POST /api/gallery/archive",
    "POST /api/gallery/look/{ref}",
    "PUT /api/gallery/edit/{ref}",
];

/// The most photos in one answer.
const MOST: usize = 5000;

/// A route of these, answered; None for any other (`fusion_reads::api::Extra`).
pub fn route(api: &Arc<Api>, route: &str, req: &Request) -> Option<Result<Reply>> {
    ROUTES
        .contains(&route)
        .then(|| api.store().and_then(|st| answer(api, &st, route, req)))
}

fn answer(api: &Arc<Api>, st: &Arc<Store>, route: &str, req: &Request) -> Result<Reply> {
    match route {
        "GET /api/gallery" => days(st, req),
        "GET /api/gallery/items" => items(st, req),
        "POST /api/gallery/of" => of(st, req),
        "GET /api/gallery/item/{ref}" => one(api, st, req),
        "GET /api/gallery/small/{ref}" => small_copy(api, st, req),
        "GET /api/gallery/full/{ref}" => full(api, st, req),
        "GET /api/gallery/live/{ref}" => live(api, st, req),
        "GET /api/gallery/memories" => memories(st, req),
        "GET /api/gallery/explore" => explore(st),
        "POST /api/gallery/archive" => archive(api, st, req),
        "POST /api/gallery/look/{ref}" => look(api, st, req),
        _ => keep_edit(api, st, req),
    }
}

fn ok(v: &Value) -> Reply {
    Reply::ok(py_of_json(v))
}

fn body(req: &Request) -> Result<Value> {
    serde_json::from_slice(&req.body)
        .ok()
        .filter(Value::is_object)
        .ok_or_else(|| value_error("expected a JSON object"))
}

fn on(req: &Request, k: &str) -> bool {
    matches!(req.q_given(k), Some("1" | "true" | "yes"))
}

// ------------------------------------------------------------------------------------------------ which photos

/// The photos and videos asked for, newest first.
fn chosen<'a>(st: &Store, index: &'a Index, req: &Request) -> Result<Vec<&'a Item>> {
    let kind = req.q_given("kind").unwrap_or_default();
    if !["", "photo", "video", "screenshot"].contains(&kind) {
        return Err(value_error("kind: photo, video or screenshot"));
    }
    let (from, to) = (req.int_query("from", 0)?, req.int_query("to", i64::MAX)?);
    let mut within: Vec<HashSet<(bool, i64)>> = Vec::new();
    if req.q_given("album").is_some() {
        within.push(index::album(st, req.int_query("album", 0)?)?);
    }
    if let Some(name) = req.q_given("person") {
        let id = db::scalar(
            st,
            "SELECT id FROM voices WHERE name = ? COLLATE NOCASE",
            &[Py::Str(name.into())],
        )?;
        let id = db::i(&id).ok_or_else(|| db::lookup_error(format!("nobody is called {name}")))?;
        within.push(
            index::people(st, Some(id))?
                .into_iter()
                .map(|p| p.1)
                .collect(),
        );
    }
    let place = req.q_given("place");
    // (an album or a person shows what was put away too: that only leaves the days)
    let all = !within.is_empty();
    let (starred, archived) = (on(req, "starred"), on(req, "archived"));
    Ok(index
        .items
        .iter()
        .filter(|x| {
            let d = day(x.wall);
            from <= d
                && d <= to
                && match kind {
                    "photo" => !x.video && !x.screenshot,
                    "video" => x.video,
                    "screenshot" => x.screenshot,
                    _ => true,
                }
                && (!starred || x.star)
                && (archived == x.archived || (all && !archived))
                && within.iter().all(|w| w.contains(&(x.video, x.id)))
                && place.is_none_or(|p| x.at.and_then(place_of).is_some_and(|q| q.key == p))
        })
        .collect())
}

fn days(st: &Store, req: &Request) -> Result<Reply> {
    // (what the page asks first, also right after a photo went to the trash)
    index::recheck();
    let index = index::index(st)?;
    let mut out: Vec<(i64, usize)> = Vec::new();
    let (mut photos, mut videos) = (0, 0);
    for x in chosen(st, &index, req)? {
        *(if x.video { &mut videos } else { &mut photos }) += 1;
        let d = day(x.wall);
        match out.last_mut() {
            Some((last, n)) if *last == d => *n += 1,
            _ => out.push((d, 1)),
        }
    }
    Ok(ok(&json!({
        "photos": photos, "videos": videos, "days": out, "any": !index.items.is_empty(),
    })))
}

fn items(st: &Store, req: &Request) -> Result<Reply> {
    let index = index::index(st)?;
    let all = chosen(st, &index, req)?;
    let from = usize::try_from(req.int_query("offset", 0)?).unwrap_or_default();
    let most = usize::try_from(req.int_query("limit", MOST as i64)?)
        .unwrap_or(MOST)
        .min(MOST);
    // (where one of them is, for a page opened at it)
    let at = match req.q_given("find") {
        None => None,
        Some(r) => {
            let k = key(r).ok_or_else(|| value_error("find: a photo, such as x12"))?;
            all.iter().position(|x| (x.video, x.id) == k)
        }
    };
    let page: Vec<Value> = all.iter().skip(from).take(most).map(|x| x.json()).collect();
    Ok(ok(&json!({"total": all.len(), "items": page, "at": at})))
}

fn refs(b: &Value) -> Result<Vec<String>> {
    let list = b
        .get("refs")
        .and_then(Value::as_array)
        .ok_or_else(|| value_error("refs: a list of photos, such as [\"x12\", \"m3\"]"))?;
    if list.len() > MOST {
        return Err(value_error(format!("refs: at most {MOST} at a time")));
    }
    list.iter()
        .map(|r| {
            let r = r.as_str().unwrap_or_default();
            // (written one way: a bare number is a picture)
            key(r)
                .map(|(video, id)| format!("{}{id}", if video { 'm' } else { 'x' }))
                .ok_or_else(|| value_error(format!("{r:?} isn't a photo or a video")))
        })
        .collect()
}

fn of(st: &Store, req: &Request) -> Result<Reply> {
    let index = index::index(st)?;
    let mut seen = HashSet::new();
    let items: Vec<Value> = refs(&body(req)?)?
        .iter()
        .filter(|r| seen.insert((*r).clone()))
        .filter_map(|r| index.get(r))
        .map(Item::json)
        .collect();
    Ok(ok(&json!({"total": items.len(), "items": items})))
}

fn archive(api: &Arc<Api>, st: &Store, req: &Request) -> Result<Reply> {
    let b = body(req)?;
    let refs = refs(&b)?;
    let on = b.get("on").and_then(Value::as_bool).unwrap_or(true);
    schema::archive(st, &refs, on)?;
    changed(api);
    Ok(ok(&json!({"ok": true, "done": refs, "on": on})))
}

/// Read again, here and in every open window.
fn changed(api: &Arc<Api>) {
    index::stale();
    api.publish(&py_of_json(&json!({"type": "gallery"})));
}

// ------------------------------------------------------------------------------------------------ pictures

fn asked(req: &Request) -> Result<(bool, i64)> {
    key(req.param("ref")).ok_or_else(|| value_error("a photo is x12, a video is m3"))
}

fn picture(st: &Store, req: &Request) -> Result<small::Picture> {
    match asked(req)? {
        (false, id) => small::picture(st, id),
        _ => Err(value_error("a video can't be changed here")),
    }
}

/// A browser keeps a copy for good when its address says which version it is (`v`).
fn jpeg_file(path: PathBuf, req: &Request) -> Reply {
    let keep = if req.q_given("v").is_some() {
        "private, max-age=31536000, immutable"
    } else {
        "private, no-cache"
    };
    Reply::File {
        path,
        headers: vec![
            ("Content-Type".into(), "image/jpeg".into()),
            ("Cache-Control".into(), keep.into()),
        ],
    }
}

fn to(address: String) -> Reply {
    Reply::Raw {
        status: 307,
        headers: vec![("Location".into(), address)],
        body: Vec::new(),
    }
}

fn small_copy(api: &Arc<Api>, st: &Store, req: &Request) -> Result<Reply> {
    let side = small::side(req.int_query("side", 320)?);
    let (video, id) = asked(req)?;
    if video {
        let poster = handle(
            api,
            "GET /api/files/{id}/poster.jpg",
            &Request {
                method: "GET".into(),
                params: HashMap::from([("id".into(), id.to_string())]),
                ..Request::default()
            },
        )?;
        let Reply::File { path, .. } = &poster else {
            return Ok(poster);
        };
        // (a poster is 720 pixels high: for more there's nothing to make small)
        if side > 640 {
            return Ok(poster);
        }
        return small::of_poster(api, &format!("m{id}"), path, side).map(|p| jpeg_file(p, req));
    }
    let p = small::picture(st, id)?;
    if !Path::new(&p.path).is_file() && fusion_reads::storage::is_remote(&p.path, None) {
        return Ok(to(format!("/api/resources/x{id}/file")));
    }
    small::copy(api, &p, side).map(|p| jpeg_file(p, req))
}

/// The name a changed picture is saved under: what it's a JPEG of now.
fn saved_name(name: &str) -> String {
    let stem = name.rsplit_once('.').map_or(name, |(a, _)| a);
    format!("{}.jpg", safe_name(stem))
}

fn full(api: &Arc<Api>, st: &Store, req: &Request) -> Result<Reply> {
    let (video, id) = asked(req)?;
    if video {
        return Ok(to(format!("/api/files/{id}/audio?download=1")));
    }
    let p = small::picture(st, id)?;
    let as_file = |name: &str| {
        (
            "Content-Disposition".to_string(),
            format!("attachment; filename=\"{}\"", safe_name(name)),
        )
    };
    if p.edit.nothing() || on(req, "original") {
        let local = PathBuf::from(&p.path);
        if !local.is_file() && fusion_reads::storage::is_remote(&p.path, None) {
            return Ok(to(format!("/api/resources/x{id}/file")));
        }
        return Ok(Reply::File {
            path: local,
            headers: vec![
                ("Cache-Control".into(), "private, no-cache".into()),
                as_file(&p.name),
            ],
        });
    }
    Ok(Reply::Raw {
        status: 200,
        headers: vec![
            ("Content-Type".into(), "image/jpeg".into()),
            ("Cache-Control".into(), "private, no-cache".into()),
            as_file(&saved_name(&p.name)),
        ],
        body: small::jpeg(small::made(api, &p, 0)?, 92)?,
    })
}

fn edit_in(req: &Request) -> Result<Option<Edit>> {
    match body(req)?.get("edit") {
        None => Err(value_error("edit: the changes, or null for none")),
        Some(Value::Null) => Ok(None),
        Some(v) => serde_json::from_value::<Edit>(v.clone())
            .map(|e| Some(e.tidy()))
            .map_err(|e| value_error(format!("edit: {e}"))),
    }
}

fn look(api: &Arc<Api>, st: &Store, req: &Request) -> Result<Reply> {
    let mut p = picture(st, req)?;
    p.edit = edit_in(req)?.unwrap_or_default();
    let side = req.int_query("side", 1200)?.clamp(200, 2560) as u32;
    // (the picture without its changes, small: kept, so that moving a slider opens it only once)
    let base = small::Picture {
        edit: Edit::default(),
        ..p.clone()
    };
    let from = small::copy(
        api,
        &base,
        small::side(i64::from(p.edit.reads(side).max(side))),
    )?;
    let (img, icc) = small::open(api, &from.to_string_lossy(), 0)?;
    let img = small::fit(p.edit.apply(img), side);
    let headers = vec![
        ("Content-Type".into(), "image/jpeg".into()),
        ("Cache-Control".into(), "no-store".into()),
    ];
    Ok(Reply::Raw {
        status: 200,
        headers,
        body: small::jpeg((img, icc), 85)?,
    })
}

fn keep_edit(api: &Arc<Api>, st: &Store, req: &Request) -> Result<Reply> {
    let p = picture(st, req)?;
    let edit = edit_in(req)?.filter(|e| !e.nothing());
    let text = edit
        .as_ref()
        .map(serde_json::to_string)
        .transpose()
        .map_err(|e| value_error(format!("edit: {e}")))?;
    let r = format!("x{}", p.id);
    schema::set_edit(st, &r, text.as_deref())?;
    changed(api);
    let item = index::index(st)?.get(&r).map(Item::json);
    Ok(ok(&json!({"ok": true, "edit": edit, "item": item})))
}

// ------------------------------------------------------------------------------------------------ one photo

/// The folder beside photos that their moving parts are in, so that they don't show as videos of their own: the imports
/// put them there, and what a phone sends.
pub const APART: &str = "Live Photo videos";

/// The video that moves with a photo: beside it under the same name, or where the import from Apple put it.
fn moving(path: &str) -> Option<PathBuf> {
    let p = Path::new(path);
    let (dir, stem) = (p.parent()?, p.file_stem()?.to_string_lossy());
    [dir.to_path_buf(), dir.join(APART)].iter().find_map(|d| {
        ["mov", "MOV", "mp4", "MP4"]
            .iter()
            .map(|e| d.join(format!("{stem}.{e}")))
            .find(|f| f.is_file())
    })
}

fn live(api: &Arc<Api>, st: &Store, req: &Request) -> Result<Reply> {
    let p = picture(st, req)?;
    let _ = api;
    let Some(path) = moving(&p.path) else {
        return Ok(fail("this photo doesn't move", 404));
    };
    Ok(Reply::File {
        path,
        // (browsers other than Safari play a .mov only when it isn't called one)
        headers: vec![
            ("Content-Type".into(), "video/mp4".into()),
            ("Cache-Control".into(), "private".into()),
        ],
    })
}

fn one(api: &Arc<Api>, st: &Arc<Store>, req: &Request) -> Result<Reply> {
    let (video, id) = asked(req)?;
    let index = index::index(st)?;
    let r = format!("{}{id}", if video { 'm' } else { 'x' });
    let item = index.get(&r);
    let mut v = item.map_or_else(|| json!({"r": r, "t": 0, "n": "", "z": ""}), Item::json);
    if let Some(p) = item.and_then(|x| x.at) {
        v["at"] = json!([p.0, p.1]);
        v["place"] = json!(place_of(p).map(|q| q.name));
    }
    if !video {
        let p = small::picture(st, id)?;
        v["edit"] = if p.edit.nothing() {
            Value::Null
        } else {
            json!(p.edit)
        };
        v["moves"] = json!(moving(&p.path).is_some());
        v["n"] = json!(p.name);
    }
    let _ = api;
    Ok(ok(&v))
}

// ------------------------------------------------------------------------------------------------ this day, places

fn memories(st: &Store, req: &Request) -> Result<Reply> {
    let index = index::index(st)?;
    let today = match req.int_query("day", 0)? {
        0 => db::i(&db::scalar(
            st,
            "SELECT CAST(strftime('%Y%m%d', 'now', 'localtime') AS INTEGER)",
            &[],
        )?)
        .unwrap_or_default(),
        d => d,
    };
    let (year, date) = (today / 10_000, today % 10_000);
    let mut years: BTreeMap<i64, Vec<&Item>> = BTreeMap::new();
    for x in &index.items {
        let d = day(x.wall);
        if d % 10_000 == date && d / 10_000 < year && !x.archived && !x.screenshot {
            years.entry(year - d / 10_000).or_default().push(x);
        }
    }
    let out: Vec<Value> = years
        .iter()
        .map(|(ago, all)| {
            // (the cover is a favourite when there is one, else a photo rather than a video)
            let cover = all
                .iter()
                .find(|x| x.star)
                .or_else(|| all.iter().find(|x| !x.video))
                .or_else(|| all.first());
            json!({
                "ago": ago, "day": (year - ago) * 10_000 + date, "count": all.len(),
                "cover": cover.map(|x| x.json()),
            })
        })
        .collect();
    Ok(ok(&json!({"day": today, "years": out})))
}

/// Somewhere photos were taken.
#[derive(Debug, Clone, PartialEq)]
pub struct Spot {
    /// What the `place` filter takes: `NL/Amsterdam`.
    pub key: String,
    /// `Amsterdam, Netherlands`.
    pub name: String,
}

/// Coordinates about a kilometre apart share an answer.
type Spots = HashMap<(i32, i32), Option<Spot>>;
static SPOTS: LazyLock<Mutex<Spots>> = LazyLock::new(Mutex::default);

/// The town a photo was taken in or near, by the table inside Fusion: nothing is asked of anyone.
pub fn place_of((lat, lon): (f64, f64)) -> Option<Spot> {
    let cell = ((lat * 100.0).round() as i32, (lon * 100.0).round() as i32);
    let mut spots = SPOTS.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(s) = spots.get(&cell) {
        return s.clone();
    }
    let found = fusion_images::place::Gazetteer::embedded()
        .ok()
        .and_then(|g| g.town(lat, lon))
        .map(|(p, km)| {
            // (far from any town: the region says more than a town a hundred kilometres away)
            let town = if km <= 40.0 {
                p.name
            } else {
                p.region.unwrap_or_else(|| p.country.clone())
            };
            Spot {
                key: format!("{}/{town}", p.country_code),
                name: if town == p.country {
                    town
                } else {
                    format!("{town}, {}", p.country)
                },
            }
        });
    if spots.len() > 100_000 {
        spots.clear();
    }
    spots.insert(cell, found.clone());
    found
}

/// A group on the Explore side: its newest photo as the cover.
struct Group<'a> {
    count: usize,
    cover: &'a Item,
}

fn grouped<'a, K: std::hash::Hash + Eq>(
    pairs: impl Iterator<Item = (K, &'a Item)>,
) -> Vec<(K, Group<'a>)> {
    let mut all: HashMap<K, Group<'a>> = HashMap::new();
    for (k, x) in pairs {
        all.entry(k)
            .and_modify(|g| {
                g.count += 1;
                // (a photo before a video, a favourite before both, else the newest)
                if (x.star, !x.video, x.wall) > (g.cover.star, !g.cover.video, g.cover.wall) {
                    g.cover = x;
                }
            })
            .or_insert(Group { count: 1, cover: x });
    }
    let mut out: Vec<_> = all.into_iter().collect();
    out.sort_by_key(|a| std::cmp::Reverse((a.1.count, a.1.cover.wall)));
    out
}

fn explore(st: &Store) -> Result<Reply> {
    let index = index::index(st)?;
    let get = |k: &(bool, i64)| index.get(&format!("{}{}", if k.0 { 'm' } else { 'x' }, k.1));

    let places: Vec<Value> = grouped(
        index
            .items
            .iter()
            .filter(|x| !x.archived)
            .filter_map(|x| Some((place_of(x.at?).map(|s| (s.key, s.name))?, x))),
    )
    .into_iter()
    .map(
        |((k, name), g)| json!({"key": k, "name": name, "count": g.count, "cover": g.cover.json()}),
    )
    .collect();

    let names: HashMap<i64, String> = db::rows(
        st,
        "SELECT id, name FROM voices WHERE COALESCE(auto, 0) = 0",
        &[],
    )?
    .iter()
    .filter_map(|r| Some((db::i(&r[0])?, r[1].to_str())))
    .collect();
    let faces = faces(st)?;
    let mut in_one = HashSet::new();
    let who = index::people(st, None)?;
    let people: Vec<Value> = grouped(
        who.iter()
            .filter(|p| in_one.insert(**p))
            .filter_map(|(v, k)| Some((*v, get(k)?))),
    )
    .into_iter()
    .filter_map(|(v, g)| {
        Some(json!({
            "name": names.get(&v)?, "count": g.count, "cover": g.cover.json(), "face": faces.get(&v),
        }))
    })
    .collect();

    let mut in_album: HashSet<(i64, (bool, i64))> = HashSet::new();
    if index::has(st, "collection_resources")? {
        in_album.extend(
            db::rows(
                st,
                "SELECT collection_id, resource_id FROM collection_resources WHERE how != 'excluded'",
                &[],
            )?
            .iter()
            .filter_map(|r| Some((db::i(&r[0])?, (false, db::i(&r[1])?)))),
        );
    }
    in_album.extend(
        db::rows(
            st,
            "SELECT collection_id, media_id FROM collection_members",
            &[],
        )?
        .iter()
        .filter_map(|r| Some((db::i(&r[0])?, (true, db::i(&r[1])?)))),
    );
    let titles: HashMap<i64, String> = db::rows(st, "SELECT id, name FROM collections", &[])?
        .iter()
        .filter_map(|r| Some((db::i(&r[0])?, r[1].to_str())))
        .collect();
    let mut albums: Vec<(i64, Value)> = grouped(
        in_album.iter().filter_map(|(c, k)| Some((*c, get(k)?))),
    )
    .into_iter()
    .filter_map(|(c, g)| {
        Some((
            g.cover.wall,
            json!({"id": c, "name": titles.get(&c)?, "count": g.count, "cover": g.cover.json()}),
        ))
    })
    .collect();
    // (the album with the newest photo first)
    albums.sort_by_key(|a| std::cmp::Reverse(a.0));

    let count = |f: &dyn Fn(&Item) -> bool| index.items.iter().filter(|x| f(x)).count();
    Ok(ok(&json!({
        "people": people,
        "places": places,
        "albums": albums.into_iter().map(|a| a.1).collect::<Vec<_>>(),
        "starred": count(&|x| x.star),
        "videos": count(&|x| x.video && !x.archived),
        "screenshots": count(&|x| x.screenshot && !x.archived),
        "archived": count(&|x| x.archived),
    })))
}

/// Each person's clearest face, as the address of its cut-out.
fn faces(st: &Store) -> Result<HashMap<i64, String>> {
    if !index::has(st, "face_prints")? {
        return Ok(HashMap::new());
    }
    Ok(db::rows(
        st,
        "SELECT voice_id, resource_id, derivative_id, MAX(COALESCE(example, 0) * 10 + COALESCE(score, 0)) FROM \
         face_prints WHERE voice_id IS NOT NULL AND derivative_id IS NOT NULL GROUP BY voice_id",
        &[],
    )?
    .iter()
    .filter_map(|r| {
        Some((
            db::i(&r[0])?,
            format!(
                "/api/resources/x{}/derivatives/{}/file",
                db::i(&r[1])?,
                db::i(&r[2])?
            ),
        ))
    })
    .collect())
}
