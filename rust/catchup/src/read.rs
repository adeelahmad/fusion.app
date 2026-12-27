//! Conversations read by the rules ([`crate::cues`]) and kept up to date: a recording is read once, and again when its
//! lines change (corrected, transcribed again) or the rules do. What the owner said of a find (done, not a promise,
//! their own words for it) stays through every read, by the words it was found in.

use std::collections::HashMap;

use fusion_catalogue::{MUSIC, Store};
use fusion_config::Result;

use crate::cues::{Found, Kind, Said, find};
use crate::schema;
use crate::store::{all, f, i, in_txn, now, num, objs, opt_t, real, t, text};
use crate::when::Day;

/// Read again when this changes.
const RULES: i64 = 1;

/// Recordings with two or more speakers, and what their lines are now.
fn sql(one: bool) -> String {
    format!(
        "SELECT s.media_id AS id, 'r{RULES}:' || COUNT(*) || ':' || SUM(LENGTH(s.text)) || ':' || \
         SUM(LENGTH(COALESCE(s.translation, ''))) || ':' || \
         COALESCE((SELECT MAX(e.at) FROM edits e WHERE e.media_id = s.media_id), '') || ':' || \
         COUNT(DISTINCT s.speaker) AS sig \
         FROM segments s WHERE {} s.media_id NOT IN {MUSIC} \
         GROUP BY s.media_id HAVING COUNT(DISTINCT s.speaker) > 1",
        if one { "s.media_id = ? AND" } else { "" }
    )
}

/// How many conversations were never read (cheap: asked each time the page opens).
pub fn waiting(st: &Store) -> Result<i64> {
    let read = if schema::here(st)? {
        "AND sp.media_id NOT IN (SELECT media_id FROM catchup_reads)"
    } else {
        ""
    };
    let r = all(
        st,
        &format!(
            "SELECT COUNT(*) AS n FROM (SELECT sp.media_id FROM speakers sp WHERE sp.media_id NOT IN {MUSIC} {read} \
             GROUP BY sp.media_id HAVING COUNT(*) > 1 AND EXISTS \
             (SELECT 1 FROM segments s WHERE s.media_id = sp.media_id))"
        ),
        &[],
    )?;
    Ok(r.first().and_then(|r| num(r, "n")).unwrap_or(0))
}

/// The recordings that need reading, newest first: new ones, and ones whose lines changed.
pub fn due(st: &Store) -> Result<Vec<(i64, String)>> {
    let known: HashMap<i64, String> = if schema::here(st)? {
        all(st, "SELECT media_id, sig FROM catchup_reads", &[])?
            .iter()
            .filter_map(|r| Some((num(r, "media_id")?, text(r, "sig").to_string())))
            .collect()
    } else {
        HashMap::new()
    };
    let mut out: Vec<(i64, String)> = all(st, &sql(false), &[])?
        .iter()
        .filter_map(|r| Some((num(r, "id")?, text(r, "sig").to_string())))
        .filter(|(id, sig)| known.get(id) != Some(sig))
        .collect();
    out.sort_by_key(|(id, _)| -id);
    Ok(out)
}

/// A conversation as the rules read it: its lines, its speakers' labels, the day it was.
pub struct Talk {
    pub lines: Vec<Said>,
    pub labels: Vec<String>,
    pub day: Option<Day>,
}

pub fn talk(st: &Store, media_id: i64) -> Result<Talk> {
    let day = all(
        st,
        "SELECT date(dated, 'unixepoch', 'localtime') AS d FROM media WHERE id = ?",
        &[i(media_id)],
    )?;
    let mut labels: Vec<String> = Vec::new();
    let mut lines = Vec::new();
    for r in all(
        st,
        "SELECT idx, t0, speaker, text, translation FROM segments WHERE media_id = ? AND speaker IS NOT NULL ORDER BY idx",
        &[i(media_id)],
    )? {
        let label = text(&r, "speaker");
        let who = labels.iter().position(|l| l == label).unwrap_or_else(|| {
            labels.push(label.to_string());
            labels.len() - 1
        });
        lines.push(Said {
            idx: num(&r, "idx").unwrap_or(0),
            t0: real(&r, "t0"),
            who,
            text: text(&r, "text").to_string(),
            english: Some(text(&r, "translation").trim().to_string()).filter(|x| !x.is_empty()),
        });
    }
    Ok(Talk {
        lines,
        labels,
        day: day.first().and_then(|r| Day::parse(text(r, "d"))),
    })
}

fn kind(k: Kind) -> &'static str {
    match k {
        Kind::Promise => "promise",
        Kind::News => "news",
    }
}

/// What was found put in place of what was found before; what the owner decided stays. `model`: the AI model that
/// found it, else the rules did.
pub(crate) fn put(
    st: &Store,
    media_id: i64,
    sig: &str,
    k: &Talk,
    found: &[Found],
    model: Option<&str>,
) -> Result<i64> {
    schema::ensure(st)?;
    in_txn(st, |db| {
        let at = now();
        let kept = objs(
            db,
            "SELECT id, kind, quote, label FROM catchup_items WHERE media_id = ? AND (state != 'open' OR source = 'owner')",
            &[i(media_id)],
        )?;
        db.execute(
            "DELETE FROM catchup_items WHERE media_id = ? AND state = 'open' AND source != 'owner'",
            &[i(media_id)],
        )?;
        let mut n = 0;
        for x in found {
            let Some(l) = k.lines.get(x.line) else {
                continue;
            };
            let label = k.labels.get(x.from).map(String::as_str);
            let same = kept.iter().find(|o| {
                text(o, "kind") == kind(x.kind)
                    && text(o, "quote") == x.quote
                    && Some(text(o, "label")) == label
            });
            if let Some(o) = same {
                // the line may have moved: the owner's word on it goes with it
                db.execute(
                    "UPDATE catchup_items SET idx = ?, t0 = ? WHERE id = ?",
                    &[i(l.idx), f(l.t0), i(num(o, "id").unwrap_or(0))],
                )?;
                continue;
            }
            db.execute(
                "INSERT INTO catchup_items(kind, media_id, idx, t0, label, to_label, text, shape, quote, topic, due, \
                 source, model, created, updated) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                &[
                    t(kind(x.kind)),
                    i(media_id),
                    i(l.idx),
                    f(l.t0),
                    opt_t(label),
                    opt_t(x.to.and_then(|w| k.labels.get(w)).map(String::as_str)),
                    t(&x.text),
                    t(x.shape.name()),
                    t(&x.quote),
                    opt_t(Some(x.topic.as_str()).filter(|x| !x.is_empty())),
                    opt_t(x.due.map(Day::text).as_deref()),
                    t(if model.is_some() { "model" } else { "rule" }),
                    opt_t(model),
                    pycompat::Py::Float(at),
                    pycompat::Py::Float(at),
                ],
            )?;
            n += 1;
        }
        db.execute(
            "INSERT INTO catchup_reads(media_id, sig, found, model, at) VALUES (?, ?, ?, ?, ?) ON CONFLICT(media_id) \
             DO UPDATE SET sig = excluded.sig, found = excluded.found, model = excluded.model, at = excluded.at",
            &[i(media_id), t(sig), i(n), opt_t(model), pycompat::Py::Float(at)],
        )?;
        Ok(n)
    })
}

/// One recording read when its lines are new or changed: how many things were found (None: nothing to do).
pub fn one(st: &Store, media_id: i64) -> Result<Option<i64>> {
    let r = all(st, &sql(true), &[i(media_id)])?;
    let Some(sig) = r.first().map(|r| text(r, "sig").to_string()) else {
        return Ok(None);
    };
    if schema::here(st)? {
        let k = all(
            st,
            "SELECT sig FROM catchup_reads WHERE media_id = ?",
            &[i(media_id)],
        )?;
        if k.first().is_some_and(|k| text(k, "sig") == sig) {
            return Ok(None);
        }
    }
    let k = talk(st, media_id)?;
    let found = find(&k.lines, k.labels.len(), k.day);
    put(st, media_id, &sig, &k, &found, None).map(Some)
}

/// Every conversation that needs it read: (how many, how many things were found). `step` hears how far it is, and
/// stops it by answering false (what's done is kept).
pub fn catch_up(st: &Store, step: &dyn Fn(usize, usize) -> bool) -> Result<(usize, i64)> {
    schema::ensure(st)?;
    let list = due(st)?;
    let (mut done, mut found) = (0, 0);
    for (n, (id, sig)) in list.iter().enumerate() {
        if !step(n, list.len()) {
            break;
        }
        let k = talk(st, *id)?;
        found += put(
            st,
            *id,
            sig,
            &k,
            &find(&k.lines, k.labels.len(), k.day),
            None,
        )?;
        done += 1;
    }
    Ok((done, found))
}

/// The signature a recording has now (for the AI model's read).
pub(crate) fn sig(st: &Store, media_id: i64) -> Result<Option<String>> {
    Ok(all(st, &sql(true), &[i(media_id)])?
        .first()
        .map(|r| text(r, "sig").to_string()))
}
