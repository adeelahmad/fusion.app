//! Everything known about one file, in one place: what the file itself says (when and where it was made), and what was
//! found in it, topic by topic, each confirmed, waiting or said not to be.

use fusion_catalogue::Store;
use fusion_config::Result;
use fusion_reads::db::at;
use pycompat::{Dict, Py};
use serde_json::{Value, json};

use crate::concepts::{self, TOPICS};
use crate::is;
use crate::store::{self, i};

/// The moments given of one find.
const MOMENTS: usize = 200;

/// What the file says of itself: nobody has to confirm these.
fn itself(st: &Store, resource: i64) -> Result<Value> {
    let row = st.with(|db| {
        db.one(
            "SELECT r.kind, COALESCE(m.dated, r.dated) AS dated, r.lat, r.lon, r.duration, r.language FROM resources r \
             LEFT JOIN media m ON m.id = r.media_id WHERE r.id = ?",
            &[i(resource)],
        )
    })?;
    let Some(r) = row else {
        return Ok(json!({}));
    };
    let place = st.with(|db| {
        db.first(
            "SELECT json_extract(data, '$.place') FROM resource_facts WHERE resource_id = ? AND \
             json_extract(data, '$.place') IS NOT NULL ORDER BY at DESC LIMIT 1",
            &[i(resource)],
        )
    })?;
    let place = place
        .and_then(|p| p.values.into_iter().next())
        .and_then(|p| p.str_value().map(str::to_string))
        .map(|p| match serde_json::from_str::<Value>(&p) {
            Ok(v @ Value::Object(_)) => v,
            _ => json!({"name": p}),
        });
    let get = |k: &str| pycompat::to_json(at(&r, k));
    Ok(
        json!({"kind": get("kind"), "dated": get("dated"), "lat": get("lat"), "lon": get("lon"),
              "place": place, "language": get("language")}),
    )
}

/// The group's state in this file: said or settled when all its finds are, else waiting.
fn state(finds: &[Dict]) -> &'static str {
    let is = |s: &str| finds.iter().any(|f| at(f, "state").str_value() == Some(s));
    if is("waiting") {
        "waiting"
    } else if is("yes") {
        "yes"
    } else {
        "no"
    }
}

/// `GET /api/questions/about/{ref}`, without the topics that are switched `off`.
pub fn of(st: &Store, target: &str, resource: i64, off: &[&str]) -> Result<Value> {
    let mut topics: Vec<Vec<(i64, f64, Value)>> = TOPICS.iter().map(|_| Vec::new()).collect();
    let mut waiting = 0;
    st.with(|db| {
        for (id, finds) in is::groups_in(db, resource)? {
            let g = is::group_by_id(db, id)?;
            let Some(slot) = TOPICS.iter().position(|t| *t == g.topic) else {
                continue;
            };
            if off.contains(&g.topic.as_str()) {
                continue;
            }
            let state = state(&finds);
            waiting += i64::from(state == "waiting");
            let words = matches!(g.topic.as_str(), "facts" | "questions" | "descriptions");
            let label = if words {
                finds.first().map_or(String::new(), |f| at(f, "label").to_str())
            } else if g.topic == "dates" {
                concepts::date(&g.concept)
            } else {
                g.concept.clone()
            };
            // (a find said not to be isn't shown among those that are)
            let shown: Vec<&Dict> = finds
                .iter()
                .filter(|f| state == "no" || at(f, "state").str_value() != Some("no"))
                .collect();
            let best = shown.first().and_then(|f| store::number(at(f, "sure"))).unwrap_or(0.0);
            let mut moments: Vec<Value> = shown.iter().take(MOMENTS).map(|f| is::find_json(f)).collect();
            moments.sort_by(|a, b| {
                let t = |v: &Value| v["t0"].as_f64().unwrap_or(-1.0);
                t(a).total_cmp(&t(b))
            });
            let by_you = finds.iter().any(|f| at(f, "node").str_value() == Some("you"));
            topics[slot].push((
                shown.len() as i64,
                best,
                json!({"group": id, "topic": g.topic, "label": label, "person": is::name_of(db, &g.who)?, "state": state,
                       "finds": shown.len(), "confidence": pycompat::to_json(shown.first().map_or(&Py::None, |f| at(f, "conf"))),
                       "yours": by_you, "at": moments}),
            ));
        }
        Ok(())
    })?;
    let found: Vec<Value> = TOPICS
        .iter()
        .zip(topics)
        .filter(|(_, l)| !l.is_empty())
        .map(|(t, mut l)| {
            l.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.total_cmp(&a.1)));
            json!({"topic": t, "items": l.into_iter().map(|x| x.2).collect::<Vec<_>>()})
        })
        .collect();
    Ok(json!({"ref": target, "itself": itself(st, resource)?, "found": found, "waiting": waiting}))
}
