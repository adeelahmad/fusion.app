//! Today's facts from every part of Fusion that reads files, as [`crate::links`] puts them together.

use fusion_catalogue::Store;
use fusion_catchup::when::Day;
use fusion_config::Result;
use serde_json::{Value, json};

use crate::schema;
use crate::store::{Obj, all, num, real, text};

/// Where something is written or said.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Place {
    /// `m12` a recording, `x34` any other file.
    pub file: String,
    /// recording | email | document | picture
    pub kind: &'static str,
    pub title: String,
    /// The day the file is from.
    pub day: Option<Day>,
    pub t0: Option<f64>,
    pub page: Option<i64>,
    /// Who said or sent it; None when that isn't known.
    pub by: Option<String>,
    pub by_me: bool,
}

/// One fact from [`crate::facts`].
#[derive(Debug, Clone)]
pub struct Fact {
    pub id: i64,
    pub kind: String,
    pub data: Value,
    pub quote: String,
    pub at: Place,
}

/// A promise, or something coming up in someone's life, from Catch up.
#[derive(Debug, Clone)]
pub struct Said {
    pub id: i64,
    pub news: bool,
    pub topic: String,
    pub what: String,
    pub quote: String,
    pub due: Option<Day>,
    /// Whose news it is, or who promised.
    pub by: Option<String>,
    pub by_me: bool,
    pub to: Option<String>,
    pub line: i64,
    pub at: Place,
}

/// A passport from Documents. Its number is never read here.
#[derive(Debug, Clone)]
pub struct Passport {
    pub names: Vec<String>,
    pub expires: Day,
    pub at: Place,
}

pub struct Board {
    pub today: Day,
    pub me: Vec<String>,
    pub facts: Vec<Fact>,
    pub said: Vec<Said>,
    pub passports: Vec<Passport>,
}

impl Board {
    pub fn of<'a>(&'a self, kind: &'a str) -> impl Iterator<Item = &'a Fact> {
        self.facts.iter().filter(move |f| f.kind == kind)
    }

    pub fn is_me(&self, name: &str) -> bool {
        self.me.iter().any(|m| same_person(m, name))
    }
}

fn words(name: &str) -> Vec<String> {
    name.to_lowercase()
        .split(|c: char| !c.is_alphanumeric() && c != '\'')
        .filter(|w| !w.is_empty() && !["mr", "mrs", "ms", "miss", "dr", "master"].contains(w))
        .map(str::to_string)
        .collect()
}

/// "Theo" and "Theo Hartley", "HARTLEY Theo" and "Theo James Hartley": every word of the shorter name in the longer.
pub fn same_person(a: &str, b: &str) -> bool {
    let (a, b) = (words(a), words(b));
    let (few, many) = if a.len() <= b.len() {
        (&a, &b)
    } else {
        (&b, &a)
    };
    !few.is_empty() && few.iter().all(|w| many.contains(w))
}

fn kind_name(kind: &str) -> &'static str {
    match kind {
        "email" => "email",
        "image" => "picture",
        "document" => "document",
        _ => "recording",
    }
}

fn name_of(o: &Obj, k: &str) -> Option<String> {
    o.get(k)
        .and_then(Value::as_str)
        .filter(|n| !n.is_empty())
        .map(str::to_string)
}

pub fn load(st: &Store, me: &[i64], me_names: &[String], today: Day) -> Result<Board> {
    let mine = |o: &Obj, k: &str| num(o, k).is_some_and(|v| me.contains(&v));
    let mut facts = Vec::new();
    if schema::here(st)? {
        for o in all(
            st,
            "SELECT f.id, f.kind, f.data, f.quote, f.t0, f.page, f.media_id, f.resource_id, \
             COALESCE(NULLIF(m.title, ''), m.name, NULLIF(r.title, ''), r.name, '') AS title, \
             COALESCE(r.kind, 'recording') AS source, \
             date(COALESCE(m.dated, r.dated), 'unixepoch', 'localtime') AS day, \
             CASE WHEN COALESCE(v.auto, 0) = 0 THEN v.name END AS by_name, v.id AS by_voice \
             FROM noticed_facts f LEFT JOIN media m ON m.id = f.media_id LEFT JOIN resources r ON r.id = f.resource_id \
             LEFT JOIN speakers sp ON sp.media_id = f.media_id AND sp.label = f.label LEFT JOIN voices v ON v.id = sp.voice_id \
             WHERE f.state = 'ok' ORDER BY f.id",
            &[],
        )? {
            let Ok(data) = serde_json::from_str::<Value>(text(&o, "data")) else {
                continue;
            };
            let by = name_of(&o, "by_name").or_else(|| {
                // a trip's "from" is its first day
                data["from"]
                    .as_str()
                    .filter(|_| text(&o, "kind") != "trip")
                    .map(str::to_string)
            });
            facts.push(Fact {
                id: num(&o, "id").unwrap_or(0),
                kind: text(&o, "kind").to_string(),
                quote: text(&o, "quote").to_string(),
                at: Place {
                    file: match num(&o, "media_id") {
                        Some(m) => format!("m{m}"),
                        None => format!("x{}", num(&o, "resource_id").unwrap_or(0)),
                    },
                    kind: kind_name(text(&o, "source")),
                    title: text(&o, "title").to_string(),
                    day: Day::parse(text(&o, "day")),
                    t0: real(&o, "t0"),
                    page: num(&o, "page"),
                    by,
                    by_me: mine(&o, "by_voice"),
                },
                data,
            });
        }
    }
    let mut said = Vec::new();
    if fusion_catchup::schema::here(st)? {
        for o in all(
            st,
            "SELECT c.id, c.kind, c.topic, c.text, c.quote, c.due, c.idx, c.t0, c.media_id, \
             COALESCE(NULLIF(m.title, ''), m.name) AS title, date(m.dated, 'unixepoch', 'localtime') AS day, \
             a.id AS from_voice, CASE WHEN COALESCE(a.auto, 0) = 0 THEN a.name END AS from_name, \
             CASE WHEN COALESCE(b.auto, 0) = 0 THEN b.name END AS to_name \
             FROM catchup_items c JOIN media m ON m.id = c.media_id \
             LEFT JOIN speakers sf ON sf.media_id = c.media_id AND sf.label = c.label LEFT JOIN voices a ON a.id = sf.voice_id \
             LEFT JOIN speakers st ON st.media_id = c.media_id AND st.label = c.to_label LEFT JOIN voices b ON b.id = st.voice_id \
             WHERE c.state = 'open' ORDER BY c.id",
            &[],
        )? {
            let by = name_of(&o, "from_name");
            let by_me = mine(&o, "from_voice");
            said.push(Said {
                id: num(&o, "id").unwrap_or(0),
                news: text(&o, "kind") == "news",
                topic: text(&o, "topic").to_string(),
                what: fusion_reads::pages::plain(text(&o, "text")),
                quote: text(&o, "quote").to_string(),
                due: Day::parse(text(&o, "due")),
                to: name_of(&o, "to_name"),
                line: num(&o, "idx").unwrap_or(0),
                at: Place {
                    file: format!("m{}", num(&o, "media_id").unwrap_or(0)),
                    kind: "recording",
                    title: text(&o, "title").to_string(),
                    day: Day::parse(text(&o, "day")),
                    t0: real(&o, "t0"),
                    page: None,
                    by: by.clone(),
                    by_me,
                },
                by,
                by_me,
            });
        }
    }
    let mut passports = Vec::new();
    for p in fusion_papers::store::list(st, &fusion_papers::store::Filter::default())? {
        if text(&p, "type") != "passport" || text(&p, "state") == "no" || p["old"] == json!(true) {
            continue;
        }
        let Some(expires) = Day::parse(text(&p, "expires")) else {
            continue;
        };
        let mut names: Vec<String> = p["people"]
            .as_array()
            .into_iter()
            .flatten()
            .chain(
                p["fields"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|f| f["key"] == "name")
                    .map(|f| &f["value"]),
            )
            .filter_map(|n| n.as_str().map(str::to_string))
            .collect();
        names.dedup();
        passports.push(Passport {
            names,
            expires,
            at: Place {
                file: text(&p, "ref").to_string(),
                kind: kind_name(text(&p, "kind")),
                title: text(&p, "title").to_string(),
                day: None,
                ..Place::default()
            },
        });
    }
    Ok(Board {
        today,
        me: me_names.to_vec(),
        facts,
        said,
        passports,
    })
}
