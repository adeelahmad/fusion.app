//! Kinds of things (ADR-098): the ontology half of organising (ADR-097 was the homes half). A kind says what a thing
//! is (a person, an organisation, a place, an event...); a home says where it belongs for you. Every graph thing has
//! one kind or none ("Thing"); kinds nest (a Company is an Organisation); and things link to each other by typed
//! relations (works on, member of, located in), each going from one kind to another.
//!
//! The kinds are the ontology's classes (`onto_classes`, the `fusion_datasets` extension's v1) and the relations its
//! relations (`onto_relations`), so the Datasets page and this one share them. What's new is the catalogue extension
//! `fusion_kinds` (ADR-025's mechanism), made the first time a kind or link is written, never as the catalogue opens:
//!
//! - `onto_class_extra`: a kind's other words (aliases), examples and the DBpedia classes it covers;
//! - `onto_classing`: a thing's kind, when it's set (by you, or picked from a guess); otherwise a graph thing's kind
//!   is the one whose graph types hold its type (an Organization is an Organisation);
//! - `onto_links`: typed links between things (`src`, relation, `dst`), targets as homes use them (`e7`, `v3`, ...).
//!
//! Guesses are cheap rungs only (the thing's DBpedia classes; a kind's name or other word in the thing's name): nothing
//! is classed without you picking it.

use std::collections::{HashMap, HashSet};

use fusion_catalogue::Store;
use fusion_catalogue::extend::{Extension, Schema, Step};
use fusion_config::Result;
use fusion_reads::db::{self, at, i};
use fusion_reads::homes::{describe, fold, parse};
use fusion_reads::py::{dict, int, s, str_or_empty, strs};
use pycompat::{Dict, Py};

/// The meta key a catalogue with kinds has.
pub const KEY: &str = "fusion_kinds";

const V1: &str = r#"
CREATE TABLE IF NOT EXISTS onto_class_extra (
  class_id INTEGER PRIMARY KEY REFERENCES onto_classes(id) ON DELETE CASCADE,
  aliases TEXT,                          -- JSON: other words for the kind (guesses)
  examples TEXT,                         -- JSON: names of things of this kind
  dbpedia TEXT);                         -- JSON: DBpedia classes it covers (Place, Company...)
CREATE TABLE IF NOT EXISTS onto_classing (
  target TEXT PRIMARY KEY,               -- e7 | v3 | t9 | g3 | d4 | c2 | m12 | x45 | f:<id>
  class_id INTEGER NOT NULL REFERENCES onto_classes(id) ON DELETE CASCADE,
  by TEXT NOT NULL,                      -- you | dbpedia | alias
  score REAL, at REAL);
CREATE INDEX IF NOT EXISTS onto_classing_class ON onto_classing(class_id);
CREATE TABLE IF NOT EXISTS onto_links (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  src TEXT NOT NULL,
  relation_id INTEGER NOT NULL REFERENCES onto_relations(id) ON DELETE CASCADE,
  dst TEXT NOT NULL,
  by TEXT NOT NULL DEFAULT 'you', at REAL,
  UNIQUE (src, relation_id, dst));
CREATE INDEX IF NOT EXISTS onto_links_dst ON onto_links(dst);
"#;

/// v2: the AI model's guesses at what things with no kind are (a kind's id, or none fits), kept until kinds change.
const V2: &str = r#"
CREATE TABLE IF NOT EXISTS onto_guesses (
  target TEXT PRIMARY KEY,
  class_id INTEGER REFERENCES onto_classes(id) ON DELETE CASCADE,  -- NULL: the model saw no kind for it
  by TEXT NOT NULL,                      -- the model's name
  score REAL, why TEXT, at REAL);
"#;

pub const SCHEMA: Schema = Schema {
    key: KEY,
    steps: &[
        Step {
            version: 1,
            sql: V1,
            tolerate: false,
        },
        Step {
            version: 2,
            sql: V2,
            tolerate: false,
        },
    ],
    columns: &[],
};

pub const EXTENSION: Extension = Extension {
    name: "fusion_kinds",
    marker: KEY,
    ensure: ensure_for_salvage,
};

fn ensure_for_salvage(st: &Store) -> Result<()> {
    ensure(st)
}

/// The ontology's tables, then this extension's (writers call this before they write).
pub fn ensure(st: &Store) -> Result<()> {
    crate::schema::ensure(st)?;
    SCHEMA.ensure(st).map(|_| ())
}

fn there(st: &Store) -> Result<bool> {
    SCHEMA.present(st)
}

fn ontology_there(st: &Store) -> Result<bool> {
    Ok(crate::schema::here(st)?.ontology())
}

fn now() -> f64 {
    fusion_reads::graph::now()
}

/// Graph types that are never given a kind here (dates and times are when, not what).
const NO_KIND: [&str; 2] = ["Date", "Time"];

/// The kinds a new catalogue starts with: (name, graph types, other words, DBpedia classes, what it is).
/// A starter kind: (name, graph types, other words, DBpedia classes, what it is).
type Starter = (
    &'static str,
    &'static [&'static str],
    &'static [&'static str],
    &'static [&'static str],
    &'static str,
);

const STARTERS: [Starter; 7] = [
    (
        "Person",
        &["Person"],
        &[],
        &["Person"],
        "Someone you know of or talk about.",
    ),
    (
        "Organisation",
        &["Organization"],
        &[
            "company",
            "firm",
            "school",
            "university",
            "college",
            "bank",
            "hospital",
            "council",
            "agency",
            "ltd",
            "inc",
            "pty",
        ],
        &["Organisation", "Company", "EducationalInstitution"],
        "A company, school, club or any group with a name.",
    ),
    (
        "Place",
        &["Location"],
        &[
            "street", "road", "city", "town", "village", "park", "airport", "station", "beach",
        ],
        &["Place", "PopulatedPlace", "Location"],
        "Somewhere: a city, a street, a building.",
    ),
    (
        "Project",
        &["Project"],
        &["project"],
        &[],
        "Something being worked on, with an end.",
    ),
    (
        "Event",
        &["Event"],
        &[
            "wedding",
            "shaadi",
            "meeting",
            "conference",
            "party",
            "funeral",
            "festival",
            "trip",
            "birthday",
        ],
        &["Event", "SocietalEvent", "SportsEvent"],
        "Something that happened, or will: a meeting, a launch, a trip.",
    ),
    (
        "Product",
        &["Product"],
        &["app", "phone", "laptop", "car", "software"],
        &["Device", "Software", "Automobile"],
        "A thing made to be used or sold.",
    ),
    ("Concept", &["Concept"], &[], &[], "An idea or subject."),
];

/// The relations a new catalogue starts with: (name, from kind, to kind, what it means). None: any kind.
const STARTER_RELATIONS: [(&str, Option<&str>, Option<&str>, &str); 6] = [
    (
        "works_on",
        Some("Person"),
        Some("Project"),
        "Someone works on a project.",
    ),
    (
        "member_of",
        Some("Person"),
        Some("Organisation"),
        "Someone belongs to an organisation.",
    ),
    (
        "located_in",
        None,
        Some("Place"),
        "Something is in a place.",
    ),
    (
        "attended",
        Some("Person"),
        Some("Event"),
        "Someone was at an event.",
    ),
    (
        "knows",
        Some("Person"),
        Some("Person"),
        "Two people know each other.",
    ),
    (
        "part_of",
        None,
        None,
        "Something is a part of something else.",
    ),
];

// ───────────── kinds as read ─────────────

#[derive(Debug, Clone)]
struct Kind {
    id: i64,
    name: String,
    parent: Option<i64>,
    graph_types: Vec<String>,
    aliases: Vec<String>,
    dbpedia: Vec<String>,
    accepted: bool,
}

/// A JSON list of words held as text (anything else: none).
fn words_of(v: &Py) -> Vec<String> {
    match db::loads(v) {
        Some(Py::List(items)) => items
            .iter()
            .map(|x| x.to_str().trim().to_string())
            .filter(|x| !x.is_empty())
            .collect(),
        _ => Vec::new(),
    }
}

/// Words given as a list or a comma-separated text, as stored JSON (None: not given).
fn words_json(v: Option<&Py>, what: &str) -> Result<Option<String>> {
    let words: Vec<String> = match v {
        None => return Ok(None),
        Some(Py::None) => Vec::new(),
        Some(Py::List(items)) => items
            .iter()
            .map(|x| x.to_str().trim().to_string())
            .collect(),
        Some(Py::Str(t)) => t.split(',').map(|x| x.trim().to_string()).collect(),
        Some(_) => return Err(db::value_error(format!("{what} are a list of words"))),
    };
    let words: Vec<String> = words.into_iter().filter(|x| !x.is_empty()).collect();
    Ok(Some(db::dumps_u(&strs(&words))))
}

fn kinds(st: &Store) -> Result<Vec<Kind>> {
    if !ontology_there(st)? {
        return Ok(Vec::new());
    }
    let sql = if there(st)? {
        "SELECT c.id, c.name, c.parent_id, c.graph_types, c.state, x.aliases, x.dbpedia FROM onto_classes c \
         LEFT JOIN onto_class_extra x ON x.class_id = c.id ORDER BY c.name COLLATE NOCASE"
    } else {
        "SELECT id, name, parent_id, graph_types, state, NULL AS aliases, NULL AS dbpedia FROM onto_classes \
         ORDER BY name COLLATE NOCASE"
    };
    Ok(db::all(st, sql, &[])?
        .into_iter()
        .filter_map(|r| {
            Some(Kind {
                id: i(at(&r, "id"))?,
                name: str_or_empty(at(&r, "name")),
                parent: i(at(&r, "parent_id")),
                graph_types: words_of(at(&r, "graph_types")),
                aliases: words_of(at(&r, "aliases")),
                dbpedia: words_of(at(&r, "dbpedia")),
                accepted: str_or_empty(at(&r, "state")) != "rejected",
            })
        })
        .collect())
}

/// A kind and the kinds above it, nearest first (a loop stops it).
fn chain(ks: &HashMap<i64, &Kind>, id: i64) -> Vec<i64> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut at_ = Some(id);
    while let Some(c) = at_ {
        if !seen.insert(c) {
            break;
        }
        out.push(c);
        at_ = ks.get(&c).and_then(|k| k.parent);
    }
    out
}

/// The kind a graph type falls under: of the kinds whose graph types hold it, the deepest.
fn kind_for_type<'a>(all: &'a [Kind], typ: &str) -> Option<&'a Kind> {
    let by_id: HashMap<i64, &Kind> = all.iter().map(|k| (k.id, k)).collect();
    all.iter()
        .filter(|k| k.accepted && k.graph_types.iter().any(|t| t == typ))
        .max_by_key(|k| chain(&by_id, k.id).len())
}

fn get_kind(st: &Store, id: i64) -> Result<Dict> {
    if !ontology_there(st)? {
        return Err(db::lookup_error("no such kind"));
    }
    db::one(st, "SELECT * FROM onto_classes WHERE id = ?", &[int(id)])?
        .ok_or_else(|| db::lookup_error("no such kind"))
}

fn get_relation(st: &Store, id: i64) -> Result<Dict> {
    if !ontology_there(st)? {
        return Err(db::lookup_error("no such relation"));
    }
    db::one(st, "SELECT * FROM onto_relations WHERE id = ?", &[int(id)])?
        .ok_or_else(|| db::lookup_error("no such relation"))
}

fn text_field(d: &Dict, k: &str) -> Option<String> {
    match d.get_str(k) {
        None | Some(Py::None) => None,
        Some(v) => Some(v.to_str().trim().to_string()),
    }
}

/// `Some(None)`: given as null or empty (cleared); `None`: not given.
fn int_field(d: &Dict, k: &str) -> Result<Option<Option<i64>>> {
    match d.get_str(k) {
        None => Ok(None),
        Some(Py::None) => Ok(Some(None)),
        Some(Py::Str(t)) if t.trim().is_empty() => Ok(Some(None)),
        Some(v) => fusion_reads::py::py_int(v)
            .map(|n| Some(Some(n)))
            .map_err(|_| db::value_error(format!("{k} is a whole number"))),
    }
}

fn graph_types_json(v: Option<&Py>) -> Result<Option<String>> {
    let Some(text) = words_json(v, "graph types")? else {
        return Ok(None);
    };
    for t in words_of(&s(&text)) {
        if !fusion_reads::graph_review::TYPES.contains(&t.as_str()) {
            return Err(db::value_error(format!(
                "{t} isn't a graph type: use {}",
                fusion_reads::graph_review::TYPES.join(", ")
            )));
        }
    }
    Ok(Some(text))
}

// ───────────── a thing's kind ─────────────

/// A thing's kind as (kind id, how): its own (you, dbpedia, alias), else from its graph type ("type"), else None.
fn kind_of(st: &Store, all: &[Kind], target: &str) -> Result<Option<(i64, String)>> {
    if there(st)?
        && let Some(r) = db::one(
            st,
            "SELECT class_id, by FROM onto_classing WHERE target = ?",
            &[s(target)],
        )?
        && let Some(c) = i(at(&r, "class_id"))
    {
        return Ok(Some((c, str_or_empty(at(&r, "by")))));
    }
    let typ = match parse(target)? {
        fusion_reads::homes::Target::Row('e', id) => str_or_empty(&db::scalar(
            st,
            "SELECT type FROM kg_entities WHERE id = ?",
            &[int(id)],
        )?),
        fusion_reads::homes::Target::Row('v', _) => "Person".to_string(),
        _ => String::new(),
    };
    Ok(kind_for_type(all, &typ).map(|k| (k.id, "type".to_string())))
}

fn kind_brief(all: &[Kind], id: i64) -> Py {
    let by_id: HashMap<i64, &Kind> = all.iter().map(|k| (k.id, k)).collect();
    let Some(k) = by_id.get(&id) else {
        return Py::None;
    };
    let mut path: Vec<String> = chain(&by_id, id)
        .into_iter()
        .filter_map(|c| by_id.get(&c).map(|k| k.name.clone()))
        .collect();
    path.reverse();
    dict([
        ("id", int(k.id)),
        ("name", s(&k.name)),
        ("path", strs(&path)),
    ])
}

/// What a thing is: `{target, thing, kind: {id, name, path} | null, how}` (no kind: a "Thing").
pub fn class_of(st: &Store, target: &str) -> Result<Py> {
    let target = target.trim();
    parse(target)?;
    let all = kinds(st)?;
    let found = kind_of(st, &all, target)?;
    Ok(dict([
        ("target", s(target)),
        ("thing", describe(st, target)?.map_or(Py::None, Py::Dict)),
        (
            "kind",
            found
                .as_ref()
                .map_or(Py::None, |(c, _)| kind_brief(&all, *c)),
        ),
        ("how", found.map_or(Py::None, |(_, h)| s(h))),
    ]))
}

/// Things given a kind (or none, with no `class_id`). Your pick of a kind for a graph thing also sets its graph type,
/// when the kind (or one above it) says which types it covers and the thing's type isn't one of them. Each answer
/// says what it was before, for Undo. `typ`: set this graph type as well (Undo sends the type it was).
pub fn classify(
    st: &Store,
    targets: &[String],
    class_id: Option<i64>,
    by: &str,
    typ: Option<&str>,
) -> Result<Py> {
    if targets.is_empty() {
        return Err(db::value_error(
            "what should be given a kind? (target or targets)",
        ));
    }
    let parsed: Vec<String> = targets
        .iter()
        .map(|t| parse(t).map(|_| t.trim().to_string()))
        .collect::<Result<_>>()?;
    if let Some(c) = class_id {
        get_kind(st, c)?;
    }
    ensure(st)?;
    let all = kinds(st)?;
    let by_id: HashMap<i64, &Kind> = all.iter().map(|k| (k.id, k)).collect();
    // the graph types the kind covers: its own, else the nearest kind above it that says
    let covers: Vec<String> = class_id
        .map(|c| {
            chain(&by_id, c)
                .into_iter()
                .filter_map(|x| by_id.get(&x))
                .find(|k| !k.graph_types.is_empty())
                .map(|k| k.graph_types.clone())
                .unwrap_or_default()
        })
        .unwrap_or_default();
    let mut out = Vec::new();
    for t in parsed {
        let before = db::one(
            st,
            "SELECT class_id, by FROM onto_classing WHERE target = ?",
            &[s(&t)],
        )?;
        match class_id {
            Some(c) => {
                db::exec(
                    st,
                    "INSERT OR REPLACE INTO onto_classing(target, class_id, by, score, at) VALUES (?, ?, ?, NULL, ?)",
                    &[s(&t), int(c), s(by), Py::Float(now())],
                )?;
            }
            None => {
                db::exec(st, "DELETE FROM onto_classing WHERE target = ?", &[s(&t)])?;
            }
        }
        db::commit(st)?;
        let mut type_before = Py::None;
        if let fusion_reads::homes::Target::Row('e', eid) = parse(&t)? {
            let now_type = str_or_empty(&db::scalar(
                st,
                "SELECT type FROM kg_entities WHERE id = ?",
                &[int(eid)],
            )?);
            let want = match typ {
                Some(x) => Some(x.to_string()),
                None if by == "you" && !covers.is_empty() && !covers.contains(&now_type) => {
                    covers.first().cloned()
                }
                None => None,
            };
            if let Some(w) = want.filter(|w| *w != now_type && !now_type.is_empty()) {
                fusion_reads::graph_review::fix(st, eid, false, Some(&w))?;
                type_before = s(now_type);
            }
        }
        out.push(dict([
            ("target", s(&t)),
            ("class_id", class_id.map_or(Py::None, int)),
            (
                "before",
                before
                    .as_ref()
                    .and_then(|b| i(at(b, "class_id")))
                    .map_or(Py::None, int),
            ),
            ("type_before", type_before),
        ]));
    }
    Ok(dict([("classed", Py::List(out))]))
}

// ───────────── needs a kind ─────────────

/// The graph things with no kind: none of their own, and a graph type no kind covers. (id, name, type, DBpedia
/// classes), most mentioned first; and how many there are in all.
type Unkinded = (i64, String, String, String);

fn unkinded(st: &Store, all: &[Kind], limit: i64, offset: i64) -> Result<(i64, Vec<Unkinded>)> {
    if db::one(
        st,
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'kg_entities'",
        &[],
    )?
    .is_none()
    {
        return Ok((0, Vec::new()));
    }
    let mut skip: Vec<String> = NO_KIND.iter().map(|x| x.to_string()).collect();
    for k in all.iter().filter(|k| k.accepted) {
        skip.extend(k.graph_types.iter().cloned());
    }
    let mut args: Vec<Py> = skip.iter().map(s).collect();
    let classed = if there(st)? {
        " AND ('e' || e.id) NOT IN (SELECT target FROM onto_classing)"
    } else {
        ""
    };
    let wh = format!(
        "FROM kg_entities e WHERE COALESCE(e.hidden, 0) = 0 AND e.type NOT IN ({}){classed}",
        db::marks(skip.len())
    );
    let total = i(&db::scalar(st, &format!("SELECT count(*) {wh}"), &args)?).unwrap_or(0);
    if limit <= 0 {
        return Ok((total, Vec::new()));
    }
    args.push(int(limit));
    args.push(int(offset.max(0)));
    let rows = db::all(
        st,
        &format!(
            "SELECT e.id, e.name, e.type, COALESCE(e.uri_types, '') AS uri_types, \
             (SELECT count(*) FROM kg_evidence v WHERE v.entity_id = e.id) AS hits {wh} \
             ORDER BY hits DESC, e.name COLLATE NOCASE LIMIT ? OFFSET ?"
        ),
        &args,
    )?;
    Ok((
        total,
        rows.into_iter()
            .filter_map(|r| {
                Some((
                    i(at(&r, "id"))?,
                    str_or_empty(at(&r, "name")),
                    str_or_empty(at(&r, "type")),
                    str_or_empty(at(&r, "uri_types")),
                ))
            })
            .collect(),
    ))
}

/// A guess at a thing's kind: (kind id, kind name, how, score). DBpedia's classes first (most specific first), then a
/// kind's name or other word in the thing's name.
fn guess(all: &[Kind], name: &str, uri_types: &str) -> Option<(i64, String, &'static str, f64)> {
    for c in uri_types
        .split(',')
        .map(str::trim)
        .filter(|c| !c.is_empty())
    {
        if let Some(k) = all
            .iter()
            .find(|k| k.accepted && k.dbpedia.iter().any(|d| d.eq_ignore_ascii_case(c)))
        {
            return Some((k.id, k.name.clone(), "dbpedia", 0.9));
        }
    }
    let padded = format!(" {} ", fold(name));
    for k in all.iter().filter(|k| k.accepted) {
        let words = std::iter::once(&k.name).chain(k.aliases.iter());
        for w in words {
            let w = fold(w);
            if !w.is_empty() && padded.contains(&format!(" {w} ")) {
                return Some((k.id, k.name.clone(), "alias", 0.7));
            }
        }
    }
    None
}

/// "Needs a kind": graph things no kind covers yet, each with a guess when one is cheap.
pub fn needs(st: &Store, limit: i64, offset: i64) -> Result<Py> {
    let all = kinds(st)?;
    let (total, rows) = unkinded(st, &all, limit.clamp(1, 500), offset)?;
    let ai = ai_guesses(st, &all)?;
    let items: Vec<Py> = rows
        .into_iter()
        .map(|(id, name, typ, uri_types)| {
            let g = guess(&all, &name, &uri_types).or_else(|| ai.get(&format!("e{id}")).cloned());
            let target = format!("e{id}");
            let href = if typ == "Person" {
                format!("/graph/node/{target}")
            } else {
                format!("/datasets/topic/{target}")
            };
            dict([
                ("target", s(&target)),
                ("name", s(&name)),
                ("type", s(&typ)),
                ("href", s(href)),
                (
                    "guess",
                    g.map_or(Py::None, |(c, n, how, score)| {
                        dict([
                            ("class_id", int(c)),
                            ("name", s(n)),
                            ("how", s(how)),
                            ("score", Py::Float(score)),
                        ])
                    }),
                ),
            ])
        })
        .collect();
    Ok(dict([
        ("items", Py::List(items)),
        ("total", int(total)),
        ("kinds", int(all.len() as i64)),
    ]))
}

/// Every cheap guess taken, up to `limit` things: the answer lists them for Undo.
pub fn classify_guessed(st: &Store, limit: i64) -> Result<Py> {
    let all = kinds(st)?;
    let (_, rows) = unkinded(st, &all, limit.clamp(1, 5_000), 0)?;
    let ai = ai_guesses(st, &all)?;
    let guessed: Vec<(String, i64, &'static str, f64)> = rows
        .into_iter()
        .filter_map(|(id, name, _, u)| {
            let t = format!("e{id}");
            guess(&all, &name, &u)
                .or_else(|| ai.get(&t).cloned())
                .map(|(c, _, how, score)| (t, c, how, score))
        })
        .collect();
    if guessed.is_empty() {
        return Ok(dict([("classed", Py::List(Vec::new()))]));
    }
    ensure(st)?;
    let mut out = Vec::new();
    for (t, c, how, score) in guessed {
        db::exec(
            st,
            "INSERT OR IGNORE INTO onto_classing(target, class_id, by, score, at) VALUES (?, ?, ?, ?, ?)",
            &[s(&t), int(c), s(how), Py::Float(score), Py::Float(now())],
        )?;
        out.push(dict([
            ("target", s(&t)),
            ("class_id", int(c)),
            ("before", Py::None),
            ("type_before", Py::None),
        ]));
    }
    db::commit(st)?;
    Ok(dict([("classed", Py::List(out))]))
}

// ───────────── the AI rung ─────────────

/// Things asked of the model at a time.
pub const AI_BATCH: usize = 40;

const ASK_KINDS: &str = "You help someone sort the names in their own archive's knowledge graph into kinds of \
thing. For each numbered name, pick the one kind it clearly is, by the kind's id (the most specific kind that fits), \
or null when none fits or it isn't a real name: don't stretch. Answer with JSON only: {\"items\": [{\"n\": 1, \
\"kind\": 3, \"sure\": 0.8, \"why\": \"a few words\"}]}.";

/// A guess at a kind: (kind id, kind name, how, score).
type KindGuess = (i64, String, &'static str, f64);

/// The model's guesses that point at a kind still accepted: target to (kind id, kind name, "ai", score).
fn ai_guesses(st: &Store, all: &[Kind]) -> Result<HashMap<String, KindGuess>> {
    let mut out = HashMap::new();
    if !table_there(st, "onto_guesses")? {
        return Ok(out);
    }
    let names: HashMap<i64, &Kind> = all
        .iter()
        .filter(|k| k.accepted)
        .map(|k| (k.id, k))
        .collect();
    for r in db::all(
        st,
        "SELECT target, class_id, score FROM onto_guesses WHERE class_id IS NOT NULL",
        &[],
    )? {
        if let Some(k) = i(at(&r, "class_id")).and_then(|c| names.get(&c)) {
            out.insert(
                str_or_empty(at(&r, "target")),
                (
                    k.id,
                    k.name.clone(),
                    "ai",
                    fusion_reads::py::number(at(&r, "score")).unwrap_or(0.5),
                ),
            );
        }
    }
    Ok(out)
}

fn table_there(st: &Store, name: &str) -> Result<bool> {
    Ok(db::one(
        st,
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?",
        &[s(name)],
    )?
    .is_some())
}

/// One batch of graph things with no kind and no cheap guess (and not asked since the kinds last changed), asked of
/// the AI model; each answer is kept as a guess (or "none fits"). Nothing is classed. (asked, guessed); asked is 0
/// when nothing is left to ask.
pub fn ai_batch(
    st: &Store,
    ask: fusion_reads::graph_review::Ask<'_>,
    by: &str,
) -> Result<(usize, usize)> {
    let all = kinds(st)?;
    let open: Vec<&Kind> = all.iter().filter(|k| k.accepted).collect();
    if open.is_empty() {
        return Ok((0, 0));
    }
    ensure(st)?;
    let newest = fusion_reads::py::number(&db::scalar(
        st,
        "SELECT max(COALESCE(updated, created, 0)) FROM onto_classes",
        &[],
    )?)
    .unwrap_or(0.0);
    let mut picked: Vec<(String, String, String)> = Vec::new();
    let mut offset = 0;
    while picked.len() < AI_BATCH && offset < 5_000 {
        let (_, rows) = unkinded(st, &all, 200, offset)?;
        if rows.is_empty() {
            break;
        }
        offset += rows.len() as i64;
        for (id, name, typ, u) in rows {
            if picked.len() >= AI_BATCH {
                break;
            }
            let t = format!("e{id}");
            let asked = fusion_reads::py::number(&db::scalar(
                st,
                "SELECT at FROM onto_guesses WHERE target = ?",
                &[s(&t)],
            )?);
            if asked.is_some_and(|a| a >= newest) || guess(&all, &name, &u).is_some() {
                continue;
            }
            picked.push((t, name, typ));
        }
    }
    if picked.is_empty() {
        return Ok((0, 0));
    }
    let by_id: HashMap<i64, &Kind> = all.iter().map(|k| (k.id, k)).collect();
    let listed: Vec<String> = open
        .iter()
        .map(|k| {
            let mut path: Vec<String> = chain(&by_id, k.id)
                .into_iter()
                .filter_map(|c| by_id.get(&c).map(|x| x.name.clone()))
                .collect();
            path.reverse();
            let words = if k.aliases.is_empty() {
                String::new()
            } else {
                format!(" (other words: {})", k.aliases.join(", "))
            };
            format!("{}. {}{words}", k.id, path.join(" > "))
        })
        .collect();
    let mut things = Vec::new();
    for (k, (t, name, typ)) in picked.iter().enumerate() {
        let id = t[1..].parse::<i64>().unwrap_or(0);
        let q = fusion_reads::graph_review::quotes(st, id)?;
        let said = if q.is_empty() {
            String::new()
        } else {
            format!(": \"{}\"", q.join("\" | \""))
        };
        things.push(format!("{}. {name} (graph type {typ}){said}", k + 1));
    }
    let user = format!(
        "Kinds:\n{}\n\nNames:\n{}",
        listed.join("\n"),
        things.join("\n")
    );
    let answer = ask(ASK_KINDS, &user)?;
    let ids: HashSet<i64> = open.iter().map(|k| k.id).collect();
    let mut found: HashMap<usize, (i64, f64, String)> = HashMap::new();
    for item in fusion_reads::graph_ai::salvage(&answer, &["items"])?
        .shift_remove("items")
        .unwrap_or_default()
    {
        let n = fusion_reads::py::get(&item, "n").and_then(i).unwrap_or(0);
        if n < 1 || n as usize > picked.len() {
            continue;
        }
        if let Some(c) = fusion_reads::py::get(&item, "kind")
            .and_then(i)
            .filter(|c| ids.contains(c))
        {
            let sure = fusion_reads::py::get(&item, "sure")
                .and_then(fusion_reads::py::number)
                .unwrap_or(0.6)
                .clamp(0.0, 1.0);
            let why: String = fusion_reads::py::get(&item, "why")
                .map(Py::to_str)
                .unwrap_or_default()
                .chars()
                .take(200)
                .collect();
            found.insert(n as usize - 1, (c, sure, why));
        }
    }
    for (k, (t, _, _)) in picked.iter().enumerate() {
        let g = found.get(&k);
        db::exec(
            st,
            "INSERT OR REPLACE INTO onto_guesses(target, class_id, by, score, why, at) VALUES (?, ?, ?, ?, ?, ?)",
            &[
                s(t),
                g.map_or(Py::None, |x| int(x.0)),
                s(by),
                g.map_or(Py::None, |x| Py::Float(x.1)),
                g.map_or(Py::None, |x| s(&x.2)),
                Py::Float(now()),
            ],
        )?;
    }
    db::commit(st)?;
    Ok((picked.len(), found.len()))
}

/// The daily pass's share (`fusion_reads::graph_review::organise`): a few AI batches of names with no kind.
pub fn organise(
    st: &Store,
    ask: fusion_reads::graph_review::Ask<'_>,
    by: &str,
    batches: usize,
) -> Result<usize> {
    let out = ai_round(st, ask, by, batches, None)?;
    Ok(fusion_reads::py::get(&out, "asked")
        .and_then(i)
        .unwrap_or(0) as usize)
}

/// Up to `batches` AI batches, progress after each: `{asked, guessed}`.
pub fn ai_round(
    st: &Store,
    ask: fusion_reads::graph_review::Ask<'_>,
    by: &str,
    batches: usize,
    progress: Option<&dyn Fn(Py)>,
) -> Result<Py> {
    let (mut asked, mut guessed) = (0, 0);
    for _ in 0..batches {
        let (a, g) = ai_batch(st, &mut *ask, by)?;
        if a == 0 {
            break;
        }
        asked += a;
        guessed += g;
        if let Some(p) = progress {
            p(dict([
                ("type", s("progress")),
                ("asked", int(asked as i64)),
                ("guessed", int(guessed as i64)),
                (
                    "text",
                    s(format!("{asked} names asked about, {guessed} guessed")),
                ),
            ]));
        }
    }
    Ok(dict([
        ("asked", int(asked as i64)),
        ("guessed", int(guessed as i64)),
    ]))
}

// ───────────── kinds ─────────────

/// Every kind with how many things are of it, every relation with its links, and how many things have no kind.
pub fn overview(st: &Store) -> Result<Py> {
    let all = kinds(st)?;
    let has_kinds = there(st)?;
    let mut count: HashMap<i64, i64> = HashMap::new();
    if has_kinds {
        for r in db::rows(
            st,
            "SELECT class_id, count(*) FROM onto_classing GROUP BY class_id",
            &[],
        )? {
            if let (Some(c), Some(n)) = (r.first().and_then(i), r.get(1).and_then(i)) {
                *count.entry(c).or_default() += n;
            }
        }
    }
    let graph = db::one(
        st,
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'kg_entities'",
        &[],
    )?
    .is_some();
    if graph {
        let classed = if has_kinds {
            " AND ('e' || id) NOT IN (SELECT target FROM onto_classing)"
        } else {
            ""
        };
        for r in db::rows(
            st,
            &format!(
                "SELECT type, count(*) FROM kg_entities WHERE COALESCE(hidden, 0) = 0{classed} GROUP BY type"
            ),
            &[],
        )? {
            let typ = r.first().map(str_or_empty).unwrap_or_default();
            if let (Some(k), Some(n)) = (kind_for_type(&all, &typ), r.get(1).and_then(i)) {
                *count.entry(k.id).or_default() += n;
            }
        }
    }
    let rows = if ontology_there(st)? {
        let sql = if has_kinds {
            "SELECT c.*, x.aliases, x.examples, x.dbpedia FROM onto_classes c \
             LEFT JOIN onto_class_extra x ON x.class_id = c.id ORDER BY c.name COLLATE NOCASE"
        } else {
            "SELECT c.*, NULL AS aliases, NULL AS examples, NULL AS dbpedia FROM onto_classes c \
             ORDER BY c.name COLLATE NOCASE"
        };
        db::all(st, sql, &[])?
    } else {
        Vec::new()
    };
    let classes: Vec<Py> = rows
        .into_iter()
        .map(|mut r| {
            let id = i(at(&r, "id")).unwrap_or(0);
            for k in ["graph_types", "aliases", "examples", "dbpedia"] {
                let v = strs(&words_of(at(&r, k)));
                db::set(&mut r, k, v);
            }
            db::set(&mut r, "things", int(count.get(&id).copied().unwrap_or(0)));
            Py::Dict(r)
        })
        .collect();
    let relations = relations(st)?;
    let (needs, _) = unkinded(st, &all, 0, 0)?;
    let names: HashSet<String> = all.iter().map(|k| k.name.to_lowercase()).collect();
    let seedable = STARTERS
        .iter()
        .any(|(n, ..)| !names.contains(&n.to_lowercase()));
    Ok(dict([
        ("classes", Py::List(classes)),
        ("relations", Py::List(relations)),
        ("needs", int(needs)),
        ("seedable", Py::Bool(seedable)),
        ("graph_types", strs(&fusion_reads::graph_review::TYPES)),
    ]))
}

fn relations(st: &Store) -> Result<Vec<Py>> {
    if !ontology_there(st)? {
        return Ok(Vec::new());
    }
    let links = if there(st)? {
        "(SELECT count(*) FROM onto_links l WHERE l.relation_id = r.id)"
    } else {
        "0"
    };
    Ok(db::all(
        st,
        &format!(
            "SELECT r.id, r.name, r.domain_id, r.range_id, r.definition, r.state, r.by, \
             d.name AS domain, g.name AS range, {links} AS links FROM onto_relations r \
             LEFT JOIN onto_classes d ON d.id = r.domain_id LEFT JOIN onto_classes g ON g.id = r.range_id \
             ORDER BY r.name COLLATE NOCASE"
        ),
        &[],
    )?
    .into_iter()
    .map(Py::Dict)
    .collect())
}

/// The common kinds and relations added (those not there yet, by name): what was added.
pub fn seed(st: &Store) -> Result<Py> {
    ensure(st)?;
    let t = now();
    let mut added = Vec::new();
    for (name, types, aliases, dbpedia, definition) in STARTERS {
        let id = match i(&db::scalar(
            st,
            "SELECT id FROM onto_classes WHERE name = ? COLLATE NOCASE",
            &[s(name)],
        )?) {
            Some(id) => id,
            None => {
                added.push(s(name));
                db::exec(
                    st,
                    "INSERT INTO onto_classes(name, definition, graph_types, state, by, created, updated) \
                     VALUES (?, ?, ?, 'accepted', 'starter', ?, ?)",
                    &[
                        s(name),
                        s(definition),
                        s(db::dumps_u(&strs(types))),
                        Py::Float(t),
                        Py::Float(t),
                    ],
                )?
                .lastrowid
            }
        };
        db::exec(
            st,
            "INSERT OR IGNORE INTO onto_class_extra(class_id, aliases, examples, dbpedia) VALUES (?, ?, '[]', ?)",
            &[
                int(id),
                s(db::dumps_u(&strs(aliases))),
                s(db::dumps_u(&strs(dbpedia))),
            ],
        )?;
    }
    let mut rels = Vec::new();
    for (name, from, to, definition) in STARTER_RELATIONS {
        if db::one(
            st,
            "SELECT id FROM onto_relations WHERE name = ? COLLATE NOCASE",
            &[s(name)],
        )?
        .is_some()
        {
            continue;
        }
        let id_of = |k: Option<&str>| -> Result<Py> {
            Ok(match k {
                None => Py::None,
                Some(k) => db::scalar(
                    st,
                    "SELECT id FROM onto_classes WHERE name = ? COLLATE NOCASE",
                    &[s(k)],
                )?,
            })
        };
        db::exec(
            st,
            "INSERT INTO onto_relations(name, domain_id, range_id, definition, state, by, created, updated) \
             VALUES (?, ?, ?, ?, 'accepted', 'starter', ?, ?)",
            &[
                s(name),
                id_of(from)?,
                id_of(to)?,
                s(definition),
                Py::Float(t),
                Py::Float(t),
            ],
        )?;
        rels.push(s(name));
    }
    db::commit(st)?;
    Ok(dict([
        ("classes", Py::List(added)),
        ("relations", Py::List(rels)),
    ]))
}

/// The parent chain would loop: `parent` is `id` or a kind under it.
fn loops(st: &Store, id: i64, parent: i64) -> Result<bool> {
    let mut at_ = Some(parent);
    let mut seen = HashSet::new();
    while let Some(p) = at_ {
        if p == id || !seen.insert(p) {
            return Ok(true);
        }
        at_ = i(&db::scalar(
            st,
            "SELECT parent_id FROM onto_classes WHERE id = ?",
            &[int(p)],
        )?);
    }
    Ok(false)
}

fn shaped_kind(st: &Store, id: i64) -> Result<Py> {
    let all = kinds(st)?;
    let mut k = get_kind(st, id)?;
    let extra = if there(st)? {
        db::one(
            st,
            "SELECT aliases, examples, dbpedia FROM onto_class_extra WHERE class_id = ?",
            &[int(id)],
        )?
    } else {
        None
    };
    for key in ["aliases", "examples", "dbpedia"] {
        let v = extra
            .as_ref()
            .map(|e| words_of(at(e, key)))
            .unwrap_or_default();
        db::set(&mut k, key, strs(&v));
    }
    let gt = words_of(at(&k, "graph_types"));
    db::set(&mut k, "graph_types", strs(&gt));
    db::set(&mut k, "path", kind_brief(&all, id));
    Ok(Py::Dict(k))
}

fn put_extra(st: &Store, id: i64, d: &Dict) -> Result<()> {
    let fields = [
        ("aliases", words_json(d.get_str("aliases"), "other words")?),
        ("examples", words_json(d.get_str("examples"), "examples")?),
        (
            "dbpedia",
            words_json(d.get_str("dbpedia"), "DBpedia classes")?,
        ),
    ];
    if fields.iter().all(|(_, v)| v.is_none()) {
        return Ok(());
    }
    db::exec(
        st,
        "INSERT OR IGNORE INTO onto_class_extra(class_id, aliases, examples, dbpedia) VALUES (?, '[]', '[]', '[]')",
        &[int(id)],
    )?;
    for (k, v) in fields {
        if let Some(v) = v {
            db::exec(
                st,
                &format!("UPDATE onto_class_extra SET {k} = ? WHERE class_id = ?"),
                &[s(v), int(id)],
            )?;
        }
    }
    Ok(())
}

/// A new kind: `{name, parent_id?, definition?, graph_types?, aliases?, examples?, dbpedia?}`.
pub fn create_class(st: &Store, d: &Dict) -> Result<Py> {
    let name = text_field(d, "name").unwrap_or_default();
    if name.is_empty() {
        return Err(db::value_error("a kind needs a name"));
    }
    let parent = int_field(d, "parent_id")?.flatten();
    let graph_types = graph_types_json(d.get_str("graph_types"))?;
    ensure(st)?;
    if db::one(
        st,
        "SELECT id FROM onto_classes WHERE name = ? COLLATE NOCASE",
        &[s(&name)],
    )?
    .is_some()
    {
        return Err(db::value_error(format!(
            "there is already a kind called {name}"
        )));
    }
    if let Some(p) = parent {
        get_kind(st, p)?;
    }
    let t = now();
    let id = db::exec(
        st,
        "INSERT INTO onto_classes(name, parent_id, definition, graph_types, state, by, created, updated) \
         VALUES (?, ?, ?, ?, 'accepted', 'you', ?, ?)",
        &[
            s(&name),
            parent.map_or(Py::None, int),
            text_field(d, "definition")
                .filter(|x| !x.is_empty())
                .map_or(Py::None, s),
            graph_types.map_or(Py::None, s),
            Py::Float(t),
            Py::Float(t),
        ],
    )?
    .lastrowid;
    put_extra(st, id, d)?;
    db::commit(st)?;
    shaped_kind(st, id)
}

/// A kind changed: any of `{name, parent_id, definition, state, graph_types, aliases, examples, dbpedia}`.
pub fn edit_class(st: &Store, id: i64, d: &Dict) -> Result<Py> {
    get_kind(st, id)?;
    ensure(st)?;
    let mut sets: Vec<(&str, Py)> = Vec::new();
    if let Some(name) = text_field(d, "name") {
        if name.is_empty() {
            return Err(db::value_error("a kind needs a name"));
        }
        if db::one(
            st,
            "SELECT id FROM onto_classes WHERE name = ? COLLATE NOCASE AND id != ?",
            &[s(&name), int(id)],
        )?
        .is_some()
        {
            return Err(db::value_error(format!(
                "there is already a kind called {name}"
            )));
        }
        sets.push(("name", s(name)));
    }
    if let Some(parent) = int_field(d, "parent_id")? {
        if let Some(p) = parent {
            get_kind(st, p)?;
            if loops(st, id, p)? {
                return Err(db::value_error(
                    "a kind can't sit under itself or a kind under it",
                ));
            }
        }
        sets.push(("parent_id", parent.map_or(Py::None, int)));
    }
    if d.get_str("definition").is_some() {
        sets.push((
            "definition",
            text_field(d, "definition")
                .filter(|x| !x.is_empty())
                .map_or(Py::None, s),
        ));
    }
    if let Some(state) = text_field(d, "state") {
        if !["proposed", "accepted", "rejected"].contains(&state.as_str()) {
            return Err(db::value_error("state: proposed, accepted or rejected"));
        }
        sets.push(("state", s(state)));
    }
    if let Some(g) = graph_types_json(d.get_str("graph_types"))? {
        sets.push(("graph_types", s(g)));
    }
    for (k, v) in sets {
        db::exec(
            st,
            &format!("UPDATE onto_classes SET {k} = ?, by = 'you', updated = ? WHERE id = ?"),
            &[v, Py::Float(now()), int(id)],
        )?;
    }
    put_extra(st, id, d)?;
    db::commit(st)?;
    shaped_kind(st, id)
}

/// A kind deleted: the things of it have none of their own after, kinds under it move up, relations from or to it
/// go from or to any kind. The answer is what Undo sends back.
pub fn remove_class(st: &Store, id: i64) -> Result<Py> {
    let k = get_kind(st, id)?;
    let has = there(st)?;
    let ids = |sql: &str| -> Result<Vec<Py>> {
        Ok(db::rows(st, sql, &[int(id)])?
            .into_iter()
            .filter_map(|r| r.into_iter().next())
            .collect())
    };
    let children = ids("SELECT id FROM onto_classes WHERE parent_id = ? ORDER BY id")?;
    let domains = ids("SELECT id FROM onto_relations WHERE domain_id = ? ORDER BY id")?;
    let ranges = ids("SELECT id FROM onto_relations WHERE range_id = ? ORDER BY id")?;
    let (extra, classings) = if has {
        (
            db::one(
                st,
                "SELECT * FROM onto_class_extra WHERE class_id = ?",
                &[int(id)],
            )?,
            db::all(
                st,
                "SELECT * FROM onto_classing WHERE class_id = ?",
                &[int(id)],
            )?,
        )
    } else {
        (None, Vec::new())
    };
    db::exec(
        st,
        "UPDATE onto_classes SET parent_id = ? WHERE parent_id = ?",
        &[at(&k, "parent_id").clone(), int(id)],
    )?;
    db::exec(
        st,
        "UPDATE onto_relations SET domain_id = NULL WHERE domain_id = ?",
        &[int(id)],
    )?;
    db::exec(
        st,
        "UPDATE onto_relations SET range_id = NULL WHERE range_id = ?",
        &[int(id)],
    )?;
    if has {
        db::exec(
            st,
            "DELETE FROM onto_classing WHERE class_id = ?",
            &[int(id)],
        )?;
        db::exec(
            st,
            "DELETE FROM onto_class_extra WHERE class_id = ?",
            &[int(id)],
        )?;
    }
    db::exec(st, "DELETE FROM onto_classes WHERE id = ?", &[int(id)])?;
    db::commit(st)?;
    Ok(dict([
        ("class", Py::Dict(k)),
        ("extra", extra.map_or(Py::None, Py::Dict)),
        (
            "classings",
            Py::List(classings.into_iter().map(Py::Dict).collect()),
        ),
        ("children", Py::List(children)),
        ("domains", Py::List(domains)),
        ("ranges", Py::List(ranges)),
    ]))
}

fn restore_class(st: &Store, d: &Dict, k: &Dict) -> Result<Py> {
    ensure(st)?;
    let id = i(at(k, "id")).ok_or_else(|| db::value_error("the kind has no id"))?;
    let name = str_or_empty(at(k, "name"));
    let cols = [
        "id",
        "name",
        "parent_id",
        "definition",
        "graph_types",
        "state",
        "by",
        "created",
        "updated",
    ];
    let args: Vec<Py> = cols.iter().map(|c| at(k, c).clone()).collect();
    db::exec(
        st,
        &format!(
            "INSERT INTO onto_classes({}) VALUES ({})",
            cols.join(", "),
            db::marks(cols.len())
        ),
        &args,
    )
    .map_err(|_| {
        db::value_error(format!(
            "{name} can't come back: a kind with its name or id is there again"
        ))
    })?;
    if let Some(Py::Dict(x)) = d.get_str("extra") {
        db::exec(
            st,
            "INSERT OR REPLACE INTO onto_class_extra(class_id, aliases, examples, dbpedia) VALUES (?, ?, ?, ?)",
            &[
                int(id),
                at(x, "aliases").clone(),
                at(x, "examples").clone(),
                at(x, "dbpedia").clone(),
            ],
        )?;
    }
    if let Some(Py::List(cs)) = d.get_str("classings") {
        for c in cs {
            if let Py::Dict(c) = c {
                db::exec(
                    st,
                    "INSERT OR IGNORE INTO onto_classing(target, class_id, by, score, at) VALUES (?, ?, ?, ?, ?)",
                    &[
                        at(c, "target").clone(),
                        int(id),
                        at(c, "by").clone(),
                        at(c, "score").clone(),
                        at(c, "at").clone(),
                    ],
                )?;
            }
        }
    }
    for (key, sql) in [
        (
            "children",
            "UPDATE onto_classes SET parent_id = ? WHERE id = ?",
        ),
        (
            "domains",
            "UPDATE onto_relations SET domain_id = ? WHERE id = ?",
        ),
        (
            "ranges",
            "UPDATE onto_relations SET range_id = ? WHERE id = ?",
        ),
    ] {
        if let Some(Py::List(xs)) = d.get_str(key) {
            for x in xs.iter().filter_map(i) {
                db::exec(st, sql, &[int(id), int(x)])?;
            }
        }
    }
    db::commit(st)?;
    shaped_kind(st, id)
}

/// A deleted kind or relation back, as deleting it answered (`{class, ...}` or `{relation, links}`).
pub fn restore(st: &Store, d: &Dict) -> Result<Py> {
    if let Some(Py::Dict(k)) = d.get_str("class") {
        return restore_class(st, d, k);
    }
    if let Some(Py::Dict(r)) = d.get_str("relation") {
        return restore_relation(st, d, r);
    }
    Err(db::value_error(
        "send back what deleting the kind or relation answered",
    ))
}

// ───────────── relations ─────────────

fn relation_fields(st: &Store, d: &Dict) -> Result<Vec<(&'static str, Py)>> {
    let mut sets: Vec<(&'static str, Py)> = Vec::new();
    if let Some(name) = text_field(d, "name") {
        let name = name.replace(' ', "_");
        if name.is_empty() {
            return Err(db::value_error("a relation needs a name (works_on)"));
        }
        sets.push(("name", s(name)));
    }
    for k in ["domain_id", "range_id"] {
        if let Some(v) = int_field(d, k)? {
            if let Some(c) = v {
                get_kind(st, c)?;
            }
            sets.push((k, v.map_or(Py::None, int)));
        }
    }
    if d.get_str("definition").is_some() {
        sets.push((
            "definition",
            text_field(d, "definition")
                .filter(|x| !x.is_empty())
                .map_or(Py::None, s),
        ));
    }
    if let Some(state) = text_field(d, "state") {
        if !["proposed", "accepted", "rejected"].contains(&state.as_str()) {
            return Err(db::value_error("state: proposed, accepted or rejected"));
        }
        sets.push(("state", s(state)));
    }
    Ok(sets)
}

/// A new relation: `{name, domain_id?, range_id?, definition?}` (from one kind to another; none: any kind).
pub fn create_relation(st: &Store, d: &Dict) -> Result<Py> {
    ensure(st)?;
    let sets = relation_fields(st, d)?;
    let Some((_, name)) = sets.iter().find(|(k, _)| *k == "name") else {
        return Err(db::value_error("a relation needs a name (works_on)"));
    };
    if db::one(
        st,
        "SELECT id FROM onto_relations WHERE name = ? COLLATE NOCASE",
        std::slice::from_ref(name),
    )?
    .is_some()
    {
        return Err(db::value_error(format!(
            "there is already a relation called {}",
            name.to_str()
        )));
    }
    let t = now();
    let mut cols: Vec<&str> = sets.iter().map(|(k, _)| *k).collect();
    let mut args: Vec<Py> = sets.into_iter().map(|(_, v)| v).collect();
    if !cols.contains(&"state") {
        cols.push("state");
        args.push(s("accepted"));
    }
    cols.extend(["by", "created", "updated"]);
    args.extend([s("you"), Py::Float(t), Py::Float(t)]);
    let id = db::exec(
        st,
        &format!(
            "INSERT INTO onto_relations({}) VALUES ({})",
            cols.join(", "),
            db::marks(cols.len())
        ),
        &args,
    )?
    .lastrowid;
    db::commit(st)?;
    Ok(Py::Dict(get_relation(st, id)?))
}

/// A relation changed: any of `{name, domain_id, range_id, definition, state}`.
pub fn edit_relation(st: &Store, id: i64, d: &Dict) -> Result<Py> {
    get_relation(st, id)?;
    for (k, v) in relation_fields(st, d)? {
        if k == "name"
            && db::one(
                st,
                "SELECT id FROM onto_relations WHERE name = ? COLLATE NOCASE AND id != ?",
                &[v.clone(), int(id)],
            )?
            .is_some()
        {
            return Err(db::value_error(format!(
                "there is already a relation called {}",
                v.to_str()
            )));
        }
        db::exec(
            st,
            &format!("UPDATE onto_relations SET {k} = ?, by = 'you', updated = ? WHERE id = ?"),
            &[v, Py::Float(now()), int(id)],
        )?;
    }
    db::commit(st)?;
    Ok(Py::Dict(get_relation(st, id)?))
}

/// A relation deleted with its links; the answer is what Undo sends back.
pub fn remove_relation(st: &Store, id: i64) -> Result<Py> {
    let r = get_relation(st, id)?;
    let links = if there(st)? {
        let l = db::all(
            st,
            "SELECT * FROM onto_links WHERE relation_id = ?",
            &[int(id)],
        )?;
        db::exec(
            st,
            "DELETE FROM onto_links WHERE relation_id = ?",
            &[int(id)],
        )?;
        l
    } else {
        Vec::new()
    };
    db::exec(st, "DELETE FROM onto_relations WHERE id = ?", &[int(id)])?;
    db::commit(st)?;
    Ok(dict([
        ("relation", Py::Dict(r)),
        ("links", Py::List(links.into_iter().map(Py::Dict).collect())),
    ]))
}

fn restore_relation(st: &Store, d: &Dict, r: &Dict) -> Result<Py> {
    ensure(st)?;
    let id = i(at(r, "id")).ok_or_else(|| db::value_error("the relation has no id"))?;
    let cols = [
        "id",
        "name",
        "domain_id",
        "range_id",
        "link_types",
        "definition",
        "state",
        "by",
        "created",
        "updated",
    ];
    let args: Vec<Py> = cols.iter().map(|c| at(r, c).clone()).collect();
    db::exec(
        st,
        &format!(
            "INSERT INTO onto_relations({}) VALUES ({})",
            cols.join(", "),
            db::marks(cols.len())
        ),
        &args,
    )
    .map_err(|_| {
        db::value_error("that relation can't come back: one with its name or id is there again")
    })?;
    if let Some(Py::List(ls)) = d.get_str("links") {
        for l in ls {
            if let Py::Dict(l) = l {
                db::exec(
                    st,
                    "INSERT OR IGNORE INTO onto_links(id, src, relation_id, dst, by, at) VALUES (?, ?, ?, ?, ?, ?)",
                    &[
                        at(l, "id").clone(),
                        at(l, "src").clone(),
                        int(id),
                        at(l, "dst").clone(),
                        at(l, "by").clone(),
                        at(l, "at").clone(),
                    ],
                )?;
            }
        }
    }
    db::commit(st)?;
    Ok(Py::Dict(get_relation(st, id)?))
}

// ───────────── links ─────────────

/// A thing's links, both ways: `{target, out: [{id, relation, relation_id, other}], in: [...]}`.
pub fn links_of(st: &Store, target: &str) -> Result<Py> {
    let target = target.trim();
    parse(target)?;
    let mut out = Vec::new();
    let mut inn = Vec::new();
    if there(st)? {
        for (sql, other, into) in [
            (
                "SELECT l.id, l.relation_id, r.name AS relation, l.dst AS other, l.by FROM onto_links l \
                 JOIN onto_relations r ON r.id = l.relation_id WHERE l.src = ? ORDER BY r.name, l.id",
                "other",
                &mut out,
            ),
            (
                "SELECT l.id, l.relation_id, r.name AS relation, l.src AS other, l.by FROM onto_links l \
                 JOIN onto_relations r ON r.id = l.relation_id WHERE l.dst = ? ORDER BY r.name, l.id",
                "other",
                &mut inn,
            ),
        ] {
            for mut l in db::all(st, sql, &[s(target)])? {
                let o = str_or_empty(at(&l, other));
                let d = parse(&o)
                    .ok()
                    .map(|_| describe(st, &o))
                    .transpose()?
                    .flatten();
                db::set(&mut l, "thing", d.map_or(Py::None, Py::Dict));
                into.push(Py::Dict(l));
            }
        }
    }
    Ok(dict([
        ("target", s(target)),
        ("out", Py::List(out)),
        ("in", Py::List(inn)),
        ("suggested", Py::List(suggested_links(st, target)?)),
    ]))
}

/// Why a link of `rel` from `src` to `dst` doesn't fit their kinds (None: it fits). A thing with no kind fits.
fn misfit(
    st: &Store,
    all: &[Kind],
    rel: &Dict,
    src: (&str, &Dict),
    dst: (&str, &Dict),
) -> Result<Option<String>> {
    let rname = str_or_empty(at(rel, "name"));
    let by_id: HashMap<i64, &Kind> = all.iter().map(|k| (k.id, k)).collect();
    for ((target, thing), want, side) in [
        (src, i(at(rel, "domain_id")), "from"),
        (dst, i(at(rel, "range_id")), "to"),
    ] {
        let (Some(want), Some((has, _))) = (want, kind_of(st, all, target)?) else {
            continue;
        };
        if !chain(&by_id, has).contains(&want) {
            let name = |c: i64| by_id.get(&c).map_or(String::new(), |k| k.name.clone());
            return Ok(Some(format!(
                "{} is a {}, and {rname} goes {side} a {}",
                str_or_empty(at(thing, "name")),
                name(has),
                name(want)
            )));
        }
    }
    Ok(None)
}

/// Links the graph already suggests for a graph thing: its graph relations whose type is a relation's name (works
/// on, works_on) or one of its graph link types, that fit the kinds and aren't links yet. Nothing is linked.
fn suggested_links(st: &Store, target: &str) -> Result<Vec<Py>> {
    let Ok(fusion_reads::homes::Target::Row('e', id)) = parse(target) else {
        return Ok(Vec::new());
    };
    if !ontology_there(st)? || !table_there(st, "kg_relations")? {
        return Ok(Vec::new());
    }
    let rels = db::all(
        st,
        "SELECT * FROM onto_relations WHERE state != 'rejected'",
        &[],
    )?;
    if rels.is_empty() {
        return Ok(Vec::new());
    }
    let words = |r: &Dict| -> Vec<String> {
        let mut w = vec![fold(&str_or_empty(at(r, "name")))];
        w.extend(words_of(at(r, "link_types")).iter().map(|x| fold(x)));
        w.retain(|x| !x.is_empty());
        w
    };
    let all = kinds(st)?;
    let linked = there(st)?;
    let mut out = Vec::new();
    for g in db::all(
        st,
        "SELECT src, dst, type FROM kg_relations WHERE (src = ? OR dst = ?) AND COALESCE(hidden, 0) = 0 \
         AND src != dst ORDER BY id LIMIT 200",
        &[int(id), int(id)],
    )? {
        let typ = fold(&str_or_empty(at(&g, "type")));
        let Some(rel) = rels.iter().find(|r| words(r).contains(&typ)) else {
            continue;
        };
        let src = format!("e{}", i(at(&g, "src")).unwrap_or(0));
        let dst = format!("e{}", i(at(&g, "dst")).unwrap_or(0));
        let rid = i(at(rel, "id")).unwrap_or(0);
        if linked
            && db::one(
                st,
                "SELECT 1 FROM onto_links WHERE src = ? AND relation_id = ? AND dst = ?",
                &[s(&src), int(rid), s(&dst)],
            )?
            .is_some()
        {
            continue;
        }
        let (Some(a), Some(b)) = (describe(st, &src)?, describe(st, &dst)?) else {
            continue;
        };
        if misfit(st, &all, rel, (&src, &a), (&dst, &b))?.is_some() {
            continue;
        }
        let other = if src == target { b } else { a };
        out.push(dict([
            ("src", s(&src)),
            ("relation_id", int(rid)),
            ("relation", s(str_or_empty(at(rel, "name")))),
            ("dst", s(&dst)),
            ("thing", Py::Dict(other)),
        ]));
    }
    Ok(out)
}

/// A link made: `{src, relation_id | relation (its name), dst}`. A thing that has a kind must fit the relation's
/// kinds (or a kind under them): a Place can't work on a project.
pub fn link(st: &Store, d: &Dict) -> Result<Py> {
    let src = text_field(d, "src").unwrap_or_default();
    let dst = text_field(d, "dst").unwrap_or_default();
    parse(&src)?;
    parse(&dst)?;
    if src == dst {
        return Err(db::value_error("a thing can't link to itself"));
    }
    let rel = match (
        int_field(d, "relation_id")?.flatten(),
        text_field(d, "relation"),
    ) {
        (Some(id), _) => get_relation(st, id)?,
        (None, Some(name)) if ontology_there(st)? => db::one(
            st,
            "SELECT * FROM onto_relations WHERE name = ? COLLATE NOCASE",
            &[s(name.replace(' ', "_"))],
        )?
        .ok_or_else(|| db::lookup_error(format!("no relation called {name}")))?,
        _ => return Err(db::value_error("which relation? (relation_id or relation)")),
    };
    let rid = i(at(&rel, "id")).unwrap_or(0);
    let rname = str_or_empty(at(&rel, "name"));
    let src_thing =
        describe(st, &src)?.ok_or_else(|| db::lookup_error(format!("{src} isn't there")))?;
    let dst_thing =
        describe(st, &dst)?.ok_or_else(|| db::lookup_error(format!("{dst} isn't there")))?;
    let all = kinds(st)?;
    if let Some(why) = misfit(st, &all, &rel, (&src, &src_thing), (&dst, &dst_thing))? {
        return Err(db::value_error(why));
    }
    ensure(st)?;
    db::exec(
        st,
        "INSERT OR IGNORE INTO onto_links(src, relation_id, dst, by, at) VALUES (?, ?, ?, 'you', ?)",
        &[s(&src), int(rid), s(&dst), Py::Float(now())],
    )?;
    db::commit(st)?;
    let id = db::scalar(
        st,
        "SELECT id FROM onto_links WHERE src = ? AND relation_id = ? AND dst = ?",
        &[s(&src), int(rid), s(&dst)],
    )?;
    Ok(dict([
        ("id", id),
        ("src", s(&src)),
        ("relation_id", int(rid)),
        ("relation", s(rname)),
        ("dst", s(&dst)),
    ]))
}

/// A link taken away: the answer is what Undo sends back to make it again.
pub fn unlink(st: &Store, id: i64) -> Result<Py> {
    if !there(st)? {
        return Err(db::lookup_error("no such link"));
    }
    let l = db::one(st, "SELECT * FROM onto_links WHERE id = ?", &[int(id)])?
        .ok_or_else(|| db::lookup_error("no such link"))?;
    db::exec(st, "DELETE FROM onto_links WHERE id = ?", &[int(id)])?;
    db::commit(st)?;
    Ok(Py::Dict(l))
}

/// The targets a body names: `target` or `targets`.
pub fn targets_of(d: &Dict) -> Vec<String> {
    match d.get_str("targets") {
        Some(Py::List(ts)) => ts.iter().map(|t| t.to_str()).collect(),
        _ => text_field(d, "target").into_iter().collect(),
    }
}
