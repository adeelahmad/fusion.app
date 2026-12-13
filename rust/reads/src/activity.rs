//! pytts/activity.py: what people do with the archive (recordings viewed, played, downloaded,
//! edited, searches, AI runs...), kept in the catalogue's activity table next to what the catalogue
//! knows by itself (recordings added and transcribed, hand edits). `activity: false` stops it.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use fusion_catalogue::{Store, clock, upkeep};
use fusion_config::Result;
use pycompat::{Dict, Py};

use crate::db::{self, at, i, set};
use crate::py::{dict, int, s};

pub const ACTIONS: [(&str, &str); 15] = [
    ("view", "viewed"),
    ("play", "played"),
    ("download", "downloaded"),
    ("export", "exported"),
    ("search", "searched"),
    ("edit", "edited"),
    ("ai_fix", "fixed with AI"),
    ("revert", "restored a version"),
    ("name", "named a speaker"),
    ("ai", "ran AI"),
    ("ask", "asked the archive"),
    ("collection", "changed a collection"),
    ("reprocess", "re-processed"),
    ("forget", "removed from the catalogue"),
    ("watch", "changed watched folders"),
];

/// Repeats within this are one event.
fn dedupe_seconds(action: &str) -> Option<f64> {
    match action {
        "view" | "play" => Some(600.0),
        "search" => Some(60.0),
        _ => None,
    }
}

/// What one action names.
#[derive(Debug, Clone)]
pub struct Entry {
    pub action: String,
    /// The recording, as given (None for none).
    pub media_id: Py,
    pub detail: Option<Py>,
    pub collection_id: Option<i64>,
    pub source: String,
    pub many: Option<Vec<i64>>,
}

impl Entry {
    pub fn new(action: &str) -> Entry {
        Entry {
            action: action.to_string(),
            media_id: Py::None,
            detail: None,
            collection_id: None,
            source: "web".into(),
            many: None,
        }
    }

    pub fn media(mut self, id: i64) -> Entry {
        self.media_id = int(id);
        self
    }

    pub fn media_as_given(mut self, id: Py) -> Entry {
        self.media_id = id;
        self
    }

    pub fn detail(mut self, d: Py) -> Entry {
        self.detail = Some(d);
        self
    }

    pub fn collection(mut self, id: i64) -> Entry {
        self.collection_id = Some(id);
        self
    }

    pub fn many(mut self, ids: Vec<i64>) -> Entry {
        self.many = Some(ids);
        self
    }
}

/// Record an action (on one recording, several, or none). Never fails: written on the store's
/// side connection and waited for briefly.
pub fn log(st: &Arc<Store>, e: Entry, enabled: bool) {
    if !enabled || !st.is_open() {
        return;
    }
    upkeep::side_task(
        st,
        Box::new(move |side: &Store, _c: &upkeep::Cancel| {
            if log_now(side, &e).is_err() {
                // (a recording gone meanwhile fails the insert: its transaction mustn't stay open and hold
                // every write)
                let _ = side.with(|d| d.rollback());
            }
            Ok(Py::None)
        }),
        2.0,
    );
}

fn log_now(st: &Store, e: &Entry) -> Result<()> {
    let now = clock::time();
    let ids: Vec<Py> = match &e.many {
        Some(m) => m.iter().map(|&x| int(x)).collect(),
        None => vec![e.media_id.clone()],
    };
    let gap = dedupe_seconds(&e.action);
    let payload = match e.detail.as_ref().filter(|d| d.truthy()) {
        Some(d) => s(db::dumps_u(d)),
        None => Py::None,
    };
    let mut rows: Vec<Vec<Py>> = Vec::new();
    for mid in ids {
        if let Some(gap) = gap
            && !matches!(mid, Py::None)
        {
            let last = db::one(
                st,
                "SELECT at FROM activity WHERE action = ? AND media_id = ? ORDER BY at DESC LIMIT 1",
                &[s(e.action.clone()), mid.clone()],
            )?;
            if let Some(l) = last
                && now - crate::py::number(at(&l, "at")).unwrap_or(0.0) < gap
            {
                continue;
            }
        }
        if let Some(gap) = gap
            && matches!(mid, Py::None)
            && e.action == "search"
            && e.detail.as_ref().is_some_and(Py::truthy)
        {
            let last = db::one(
                st,
                "SELECT at, detail FROM activity WHERE action = 'search' ORDER BY at DESC LIMIT 1",
                &[],
            )?;
            if let Some(l) = last
                && now - crate::py::number(at(&l, "at")).unwrap_or(0.0) < gap
                && *at(&l, "detail") == payload
            {
                continue;
            }
        }
        rows.push(vec![
            Py::Float(now),
            s(e.action.clone()),
            mid,
            e.collection_id.map_or(Py::None, int),
            payload.clone(),
            s(e.source.clone()),
        ]);
    }
    if !rows.is_empty() {
        db::many(
            st,
            "INSERT INTO activity(at, action, media_id, collection_id, detail, source) VALUES (?, ?, ?, ?, ?, ?)",
            &rows,
        )?;
        db::commit(st)?;
    }
    Ok(())
}

/// Newest first: logged actions, plus recordings added / transcribed and hand edits from the
/// catalogue.
pub fn feed(
    st: &Store,
    limit: i64,
    media_id: Option<i64>,
    action: Option<&str>,
    before: Option<f64>,
    include_catalogue: bool,
) -> Result<Vec<Dict>> {
    let action = action.filter(|a| !a.is_empty());
    let before = before.filter(|b| *b != 0.0);
    let mut where_: Vec<&str> = Vec::new();
    let mut args: Vec<Py> = Vec::new();
    if let Some(m) = media_id {
        where_.push("a.media_id = ?");
        args.push(int(m));
    }
    if let Some(a) = action {
        where_.push("a.action = ?");
        args.push(s(a));
    }
    if let Some(b) = before {
        where_.push("a.at < ?");
        args.push(Py::Float(b));
    }
    args.push(int(limit));
    let mut rows = db::all(
        st,
        &format!(
            "SELECT a.at, a.action, a.media_id, a.collection_id, a.detail, a.source, m.name, c.name AS collection \
             FROM activity a LEFT JOIN media m ON m.id = a.media_id LEFT JOIN collections c ON c.id = a.collection_id{} \
             ORDER BY a.at DESC LIMIT ?",
            if where_.is_empty() {
                String::new()
            } else {
                format!(" WHERE {}", where_.join(" AND "))
            }
        ),
        &args,
    )?;
    for r in rows.iter_mut() {
        let d = at(r, "detail");
        if !d.truthy() {
            set(r, "detail", Py::None);
        } else if let Some(v) = db::loads(d) {
            set(r, "detail", v);
        }
    }
    if include_catalogue && matches!(action, None | Some("added" | "transcribed" | "edit")) {
        let scope = if media_id.is_some() {
            " AND m.id = ?"
        } else {
            ""
        };
        let cut = |col: &str| {
            if before.is_some() {
                format!(" AND {col} < ?")
            } else {
                String::new()
            }
        };
        let mut extra: Vec<Py> = media_id.map(int).into_iter().collect();
        extra.extend(before.map(Py::Float));
        extra.push(int(limit));
        if matches!(action, None | Some("added")) {
            rows.extend(db::all(
                st,
                &format!(
                    "SELECT m.first_seen AS at, 'added' AS action, m.id AS media_id, m.name FROM media m \
                     WHERE m.first_seen IS NOT NULL{scope}{} ORDER BY m.first_seen DESC LIMIT ?",
                    cut("m.first_seen")
                ),
                &extra,
            )?);
        }
        if matches!(action, None | Some("transcribed")) {
            rows.extend(db::all(
                st,
                &format!(
                    "SELECT r.updated AS at, 'transcribed' AS action, m.id AS media_id, m.name, \
                     r.kind AS detail FROM results r JOIN media m ON m.id = r.media_id WHERE \
                     r.updated IS NOT NULL{scope}{} ORDER BY r.updated DESC LIMIT ?",
                    cut("r.updated")
                ),
                &extra,
            )?);
        }
        if matches!(action, None | Some("edit")) {
            let logged: HashSet<(i64, Option<i64>)> = rows
                .iter()
                .filter(|r| *at(r, "action") == s("edit"))
                .map(|r| (round_at(at(r, "at")), i(at(r, "media_id"))))
                .collect();
            for e in db::all(
                st,
                &format!(
                    "SELECT e.at, 'edit' AS action, e.media_id, m.name, e.source FROM edits e JOIN \
                     media m ON m.id = e.media_id WHERE 1 = 1{scope}{} \
                     GROUP BY e.media_id, COALESCE(e.batch, e.id) ORDER BY e.at DESC LIMIT ?",
                    cut("e.at")
                ),
                &extra,
            )? {
                if !logged.contains(&(round_at(at(&e, "at")), i(at(&e, "media_id")))) {
                    rows.push(e);
                }
            }
        }
    }
    rows.sort_by(|a, b| {
        let key = |r: &Dict| {
            let t = at(r, "at");
            if t.truthy() {
                crate::py::number(t).unwrap_or(0.0)
            } else {
                0.0
            }
        };
        key(b)
            .partial_cmp(&key(a))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    rows.truncate(usize::try_from(limit.max(0)).unwrap_or(0));
    Ok(rows)
}

/// `round(at)`: to the nearest whole second, ties to even.
fn round_at(v: &Py) -> i64 {
    crate::py::number(v).map_or(0, |x| x.round_ties_even() as i64)
}

pub fn stats(st: &Store, media_id: i64) -> Result<Py> {
    let rows = db::all(
        st,
        "SELECT action, COUNT(*) AS n, MAX(at) AS last FROM activity WHERE media_id = ? GROUP BY action",
        &[int(media_id)],
    )?;
    let mut out = Dict::new();
    for r in rows {
        out.insert(
            at(&r, "action").clone(),
            dict([
                ("count", at(&r, "n").clone()),
                ("last", at(&r, "last").clone()),
            ]),
        );
    }
    Ok(Py::Dict(out))
}

fn iso_day(m: &pycompat::datetime::Moment) -> String {
    format!("{:04}-{:02}-{:02}", m.year, m.month, m.day)
}

/// The numbers for the dashboard's Activity section: each day of the period, and the period
/// before it (to compare against).
pub fn analytics(st: &Store, days: i64) -> Result<Py> {
    let now = clock::time();
    let since = now - days as f64 * 86400.0;
    let before = since - days as f64 * 86400.0;
    let day = |col: &str| format!("strftime('%Y-%m-%d', {col}, 'unixepoch', 'localtime')");
    const KEYS: [&str; 7] = [
        "viewed",
        "played",
        "exported",
        "added",
        "transcribed",
        "audio_hours",
        "edited",
    ];
    let mut per_day: Vec<(String, HashMap<&str, Py>)> = Vec::new();
    let mut add = |sql: String, key: &'static str| -> Result<()> {
        for r in db::rows(st, &sql, &[Py::Float(before)])? {
            let d = r.first().map(Py::to_str).unwrap_or_default();
            let n = r.get(1).cloned().unwrap_or(Py::None);
            match per_day.iter_mut().find(|(k, _)| *k == d) {
                Some(slot) => {
                    slot.1.insert(key, n);
                }
                None => per_day.push((d, HashMap::from([(key, n)]))),
            }
        }
        Ok(())
    };
    // music is left out (it has its own page)
    let music_ids = fusion_catalogue::MUSIC;
    let music = format!("(media_id IS NULL OR media_id NOT IN {music_ids})");
    add(
        format!(
            "SELECT {}, COUNT(*) FROM activity WHERE at >= ? AND action = 'view' AND {music} GROUP BY 1",
            day("at")
        ),
        "viewed",
    )?;
    add(
        format!(
            "SELECT {}, COUNT(*) FROM activity WHERE at >= ? AND action = 'play' AND {music} GROUP BY 1",
            day("at")
        ),
        "played",
    )?;
    add(
        format!(
            "SELECT {}, COUNT(*) FROM activity WHERE at >= ? AND action IN ('download', 'export') AND {music} GROUP BY 1",
            day("at")
        ),
        "exported",
    )?;
    add(
        format!(
            "SELECT {}, COUNT(*) FROM media WHERE first_seen >= ? AND id NOT IN {music_ids} GROUP BY 1",
            day("first_seen")
        ),
        "added",
    )?;
    add(
        format!(
            "SELECT {}, COUNT(*) FROM results WHERE updated >= ? AND kind = 'ok' AND {music} GROUP BY 1",
            day("updated")
        ),
        "transcribed",
    )?;
    add(
        format!(
            "SELECT {}, ROUND(COALESCE(SUM(m.duration), 0) / 3600.0, 3) FROM results r \
             JOIN media m ON m.id = r.media_id WHERE r.updated >= ? AND r.kind = 'ok' AND m.id NOT IN {music_ids} GROUP BY 1",
            day("r.updated")
        ),
        "audio_hours",
    )?;
    add(
        format!(
            "SELECT {}, COUNT(DISTINCT media_id || '-' || COALESCE(batch, id)) FROM edits WHERE at >= ? GROUP BY 1",
            day("at")
        ),
        "edited",
    )?;
    let today = pycompat::datetime::fromtimestamp(clock::time())
        .map_err(|e| fusion_config::PyError::new("ValueError", e))?
        .midnight();
    let get = |d: &str, k: &str| -> Py {
        per_day
            .iter()
            .find(|(x, _)| x == d)
            .and_then(|(_, m)| m.get(k).cloned())
            .unwrap_or(int(0))
    };
    let mut series = Vec::new();
    for k in (0..days).rev() {
        let d = iso_day(&today.add_days(-k));
        let mut row = Dict::new();
        set(&mut row, "day", s(d.clone()));
        for key in KEYS {
            set(&mut row, key, get(&d, key));
        }
        series.push(Py::Dict(row));
    }
    let first = series
        .first()
        .map(|r| crate::py::get_or_none(r, "day").to_str())
        .unwrap_or_else(|| iso_day(&today));
    let start = iso_day(&today.add_days(-(2 * days - 1)));
    let mut previous = Dict::new();
    for key in KEYS {
        let mut total_i: i64 = 0;
        let mut total_f: f64 = 0.0;
        let mut float = false;
        for (d, v) in &per_day {
            if start.as_str() <= d.as_str() && d.as_str() < first.as_str() {
                match v.get(key) {
                    Some(Py::Float(f)) => {
                        float = true;
                        total_f += f;
                    }
                    Some(Py::Int(n)) => total_i += pycompat::int_to_f64(n) as i64,
                    _ => {}
                }
            }
        }
        let value = if float {
            Py::Float(pycompat::round_float(total_f + total_i as f64, 3))
        } else {
            int(total_i)
        };
        set(&mut previous, key, value);
    }
    let mut totals = Dict::new();
    for r in db::all(
        st,
        "SELECT action, COUNT(*) AS n FROM activity WHERE at >= ? GROUP BY action",
        &[Py::Float(since)],
    )? {
        totals.insert(at(&r, "action").clone(), at(&r, "n").clone());
    }
    let most_viewed = db::all(
        st,
        &format!(
            "SELECT m.id, m.name, COUNT(*) AS views, MAX(a.at) AS last FROM activity a JOIN media m ON m.id = a.media_id \
             WHERE a.action = 'view' AND a.at >= ? AND m.id NOT IN {music_ids} GROUP BY m.id ORDER BY views DESC, last DESC LIMIT 12"
        ),
        &[Py::Float(since)],
    )?;
    let most_played = db::all(
        st,
        &format!(
            "SELECT m.id, m.name, COUNT(*) AS plays FROM activity a JOIN media m ON m.id = a.media_id \
             WHERE a.action = 'play' AND a.at >= ? AND m.id NOT IN {music_ids} GROUP BY m.id ORDER BY plays DESC LIMIT 12"
        ),
        &[Py::Float(since)],
    )?;
    let mut searches: Vec<(String, i64)> = Vec::new();
    for r in db::rows(
        st,
        "SELECT detail FROM activity WHERE action = 'search' AND at >= ? ORDER BY at DESC LIMIT 5000",
        &[Py::Float(since)],
    )? {
        let detail = r.first().cloned().unwrap_or(Py::None);
        let q = match &detail {
            Py::Str(t) => match pycompat::json_loads(t) {
                Ok(v) if v.truthy() => match crate::py::get(&v, "q") {
                    Some(Py::Str(q)) => pycompat::lower(pycompat::strip(q)),
                    _ => String::new(),
                },
                _ => String::new(),
            },
            _ => String::new(),
        };
        if !q.is_empty() {
            match searches.iter_mut().find(|(x, _)| *x == q) {
                Some(slot) => slot.1 += 1,
                None => searches.push((q, 1)),
            }
        }
    }
    searches.sort_by_key(|kv| std::cmp::Reverse(kv.1));
    let top_searches: Vec<Py> = searches
        .into_iter()
        .take(15)
        .map(|(q, n)| dict([("q", s(q)), ("count", int(n))]))
        .collect();
    let never = db::scalar(
        st,
        &format!(
            "SELECT COUNT(*) FROM media m JOIN results r ON r.media_id = m.id WHERE r.kind = 'ok' AND NOT EXISTS \
             (SELECT 1 FROM activity a WHERE a.media_id = m.id AND a.action = 'view') AND m.id NOT IN {music_ids}"
        ),
        &[],
    )?;
    let dicts = |v: Vec<Dict>| Py::List(v.into_iter().map(Py::Dict).collect());
    Ok(dict([
        ("days", int(days)),
        ("series", Py::List(series)),
        ("previous", Py::Dict(previous)),
        ("totals", Py::Dict(totals)),
        ("most_viewed", dicts(most_viewed)),
        ("most_played", dicts(most_played)),
        ("top_searches", Py::List(top_searches)),
        ("never_viewed", never),
    ]))
}

pub fn clear(st: &Store, before: Option<f64>) -> Result<i64> {
    let done = match before.filter(|b| *b != 0.0) {
        Some(b) => db::exec(st, "DELETE FROM activity WHERE at < ?", &[Py::Float(b)])?,
        None => db::exec(st, "DELETE FROM activity", &[])?,
    };
    db::commit(st)?;
    Ok(done.rowcount)
}
