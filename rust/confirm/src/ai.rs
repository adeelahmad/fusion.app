//! The person's own AI: the name and the look they gave it, how big it is, and how often it's right (ADR-224). Kept in
//! one place (`your-ai.json` in the home), so the games, the chats and the phone all show the same one.
//!
//! It grows with what the person taught it: the finds their answers settled, and each time a model that learned from
//! them did better on answers it hadn't seen and was put in use (`learn_runs`, ADR-103). It never gets smaller.

use std::path::Path;

use fusion_catalogue::Store;
use fusion_config::{PyError, Result};
use fusion_reads::db::{at, i as int_of};
use pycompat::Py;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::is;
use crate::store::{self, value_error};

pub const FILE: &str = "your-ai.json";
pub const SHAPES: [&str; 3] = ["drop", "block", "cloud"];
pub const COLOURS: [&str; 5] = ["coral", "sun", "mint", "sky", "pink"];
/// Finds settled for each size after the first.
const SIZES: [i64; 11] = [
    10, 30, 100, 300, 1_000, 2_500, 5_000, 10_000, 25_000, 50_000, 100_000,
];
const LONGEST: usize = 24;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Yours {
    /// Empty: not named yet.
    pub name: String,
    pub shape: String,
    pub colour: String,
    /// The biggest it has been, 1 to 12.
    pub size: usize,
}

impl Default for Yours {
    fn default() -> Yours {
        Yours {
            name: String::new(),
            shape: SHAPES[0].into(),
            colour: COLOURS[0].into(),
            size: 1,
        }
    }
}

/// As it was given; a file that can't be read is the plain one (nothing but a look is lost).
pub fn read(home: &Path) -> Yours {
    std::fs::read_to_string(home.join(FILE))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

fn write(home: &Path, y: &Yours) -> Result<()> {
    let failed = |e: std::io::Error| {
        PyError::new(
            "OSError",
            format!("your AI's name and look weren't saved: {e}"),
        )
    };
    let text =
        serde_json::to_string_pretty(y).map_err(|e| PyError::new("ValueError", e.to_string()))?;
    let part = home.join(format!("{FILE}.part"));
    std::fs::write(&part, text + "\n").map_err(failed)?;
    std::fs::rename(&part, home.join(FILE)).map_err(failed)
}

/// `name`, `shape`, `colour`: any of them.
pub fn set(home: &Path, b: &Map<String, Value>) -> Result<()> {
    let mut y = read(home);
    for (k, v) in b {
        let v = v
            .as_str()
            .ok_or_else(|| value_error(format!("{k}: a word")))?;
        let one_of = |all: &[&str]| {
            all.contains(&v)
                .then(|| v.to_string())
                .ok_or_else(|| value_error(format!("{k}: one of {}, not {v}", all.join(", "))))
        };
        match k.as_str() {
            "name" => {
                let name = pycompat::split_words(v).join(" ");
                if name.chars().count() > LONGEST {
                    return Err(value_error(format!("a name has at most {LONGEST} letters")));
                }
                y.name = name;
            }
            "shape" => y.shape = one_of(&SHAPES)?,
            "colour" => y.colour = one_of(&COLOURS)?,
            _ => {
                return Err(value_error(format!(
                    "{k}: only name, shape and colour can be changed"
                )));
            }
        }
    }
    write(home, &y)
}

/// The size for so many finds settled and so many times a model did better.
fn size(knows: i64, better: usize) -> usize {
    (1 + SIZES.iter().filter(|n| knows >= **n).count() + better).min(SIZES.len() + 1)
}

/// The times a model that learned from the answers was put in use for doing better on ones it hadn't seen.
fn better(st: &Store) -> Result<Vec<Value>> {
    st.with(|db| {
        let there = store::count(
            db,
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'learn_runs'",
            &[],
        )?;
        if there == 0 {
            return Ok(Vec::new());
        }
        Ok(db
            .dicts(
                "SELECT kind, current_score AS was, candidate_score AS now, ended AS at FROM learn_runs WHERE state = 'switched' \
                 AND candidate_score > current_score ORDER BY id DESC LIMIT 50",
                &[],
            )?
            .iter()
            .map(|r| {
                let get = |k: &str| pycompat::to_json(at(r, k));
                json!({"kind": get("kind"), "was": get("was"), "now": get("now"), "at": get("at")})
            })
            .collect())
    })
}

/// `GET /api/your-ai`.
pub fn view(st: &Store, home: &Path) -> Result<Value> {
    let taught = st.with(|db| {
        db.one(
            "SELECT COALESCE(SUM(settled), 0) AS knows, COUNT(*) AS answers, \
             COALESCE(SUM(CASE WHEN date(at, 'unixepoch', 'localtime') = date('now', 'localtime') THEN settled END), 0) AS today, \
             COALESCE(SUM(date(at, 'unixepoch', 'localtime') = date('now', 'localtime')), 0) AS answers_today \
             FROM confirm_answers WHERE undone IS NULL AND answer NOT IN ('unsure', 'clear')",
            &[],
        )
    })?;
    let n = |k: &str| taught.as_ref().and_then(|r| int_of(at(r, k))).unwrap_or(0);
    let knows = n("knows");
    let better = better(st)?;
    let mut y = read(home);
    let now = size(knows, better.len());
    if now > y.size {
        y.size = now;
        // (its size is worked out again next time if it can't be kept now)
        let _ = write(home, &y);
    }
    let next = SIZES
        .get(y.size.saturating_sub(1 + better.len()))
        .map(|n| (n - knows).max(0));
    Ok(json!({
        "name": Some(&y.name).filter(|n| !n.is_empty()), "shape": y.shape, "colour": y.colour,
        "size": y.size, "sizes": SIZES.len() + 1, "next": next, "knows": knows, "answers": n("answers"),
        "today": {"settled": n("today"), "answers": n("answers_today")}, "better": better, "right": is::right(st)?,
        "shapes": SHAPES, "colours": COLOURS,
    }))
}

/// Who the person knows, with how much of each is confirmed (`known`) and how much waits, and how they're linked.
pub fn town(st: &Store) -> Result<Value> {
    let mut people = Vec::new();
    for k in crate::kinds::all() {
        people.extend(k.people(st)?);
    }
    let ids: Vec<i64> = people.iter().filter_map(|p| p["id"].as_i64()).collect();
    // (which thing in the graph each is, for saying it's them in a link)
    if !ids.is_empty() {
        let things = st.with(|db| {
            db.dicts(
                &format!(
                    "SELECT voice_id AS v, MIN(id) AS e FROM kg_entities WHERE COALESCE(hidden, 0) = 0 AND voice_id IN ({}) \
                     GROUP BY voice_id",
                    store::list(&ids)
                ),
                &[],
            )
        })?;
        for p in &mut people {
            let of = things
                .iter()
                .find(|r| int_of(at(r, "v")) == p["id"].as_i64());
            p["thing"] = json!(of.and_then(|r| int_of(at(r, "e"))));
        }
    }
    let links = if ids.is_empty() {
        Vec::new()
    } else {
        st.with(|db| {
            db.dicts(
                &format!(
                    "SELECT a.voice_id AS a, b.voice_id AS b, l.type AS what, l.id AS link, (g.yes_at IS NOT NULL OR \
                     COALESCE(l.origin, '') = 'yours') AS known FROM kg_relations l JOIN kg_entities a ON a.id = l.src JOIN \
                     kg_entities b ON b.id = l.dst LEFT JOIN confirm_groups g ON g.topic = 'links' AND g.who = '' AND g.concept = \
                     a.key || '|' || l.type || '|' || b.key WHERE COALESCE(l.hidden, 0) = 0 AND a.voice_id IN ({0}) AND \
                     b.voice_id IN ({0}) AND a.voice_id != b.voice_id AND l.type != 'mentioned with' ORDER BY known DESC, l.id LIMIT 60",
                    store::list(&ids)
                ),
                &[],
            )
        })?
    };
    let links: Vec<Value> = links
        .iter()
        .map(|r| {
            let get = |k: &str| pycompat::to_json(at(r, k));
            json!({"a": get("a"), "b": get("b"), "what": get("what"), "link": get("link"),
                   "known": *at(r, "known") == Py::Int(1.into())})
        })
        .collect();
    Ok(json!({"people": people, "links": links}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_grows_with_what_it_was_taught() {
        assert_eq!(size(0, 0), 1);
        assert_eq!(size(10, 0), 2);
        assert_eq!(size(99, 0), 3);
        assert_eq!(size(99, 2), 5);
        assert_eq!(size(1_000_000, 9), 12);
    }

    #[test]
    fn a_name_and_a_look_are_kept() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(read(d.path()), Yours::default());
        let b = |v: Value| v.as_object().cloned().unwrap();
        set(
            d.path(),
            &b(json!({"name": "  Pip  the first ", "colour": "mint"})),
        )
        .unwrap();
        let y = read(d.path());
        assert_eq!(
            (y.name.as_str(), y.colour.as_str(), y.shape.as_str()),
            ("Pip the first", "mint", "drop")
        );
        for wrong in [
            json!({"shape": "dragon"}),
            json!({"size": "9"}),
            json!({"name": 3}),
            json!({"name": "a name much longer than any AI needs"}),
        ] {
            assert!(set(d.path(), &b(wrong)).is_err());
        }
        assert_eq!(read(d.path()), y);
    }
}
