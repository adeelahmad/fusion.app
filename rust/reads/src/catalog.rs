//! pytts/catalog.py: reading and editing the catalogue for people and the AI tools: faceted search,
//! a file's full record, hand edits to transcripts (kept as history, written back to the files next
//! to the recording), voices and speakers, the dashboard, AI documents and chats, watched folders.
//!
//! Words spelled otherwise and cut short (what Sonic found) come from `near.rs` (fst over the catalogue's own
//! words) once its index is built: they count after the words as written (`engine` "sonic" then).

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, LazyLock};

use fusion_catalogue::{Store, clock, upkeep};
use fusion_config::{PyError, Result};
use indexmap::IndexMap;
use pycompat::{Dict, Py};

use crate::db::{self, at, i, set};
use crate::py::{dict, int, s, str_or_empty};
use crate::rules::{self as rl, RuleError};
use crate::{collect, metadata, sidecars, text as tx, versions};

/// FTS snippet markers, turned into `<mark>` after escaping.
pub const HIT_OPEN: &str = "\u{2}";
pub const HIT_CLOSE: &str = "\u{3}";

pub const DATE: &str = "m.dated";
/// Queued or being transcribed now (the processing table), else the last result's kind.
pub const STATUS: &str = "CASE WHEN EXISTS (SELECT 1 FROM processing w WHERE w.path = m.path) THEN 'in progress' \
                          ELSE COALESCE(r.kind, 'unprocessed') END";
const VIEWS: &str =
    "(SELECT COUNT(*) FROM activity a WHERE a.media_id = m.id AND a.action = 'view')";
/// Conversation, mixed or music (music is left out unless asked for: it has its own page).
pub const CLASS: &str = "COALESCE((SELECT COALESCE(c.chosen, c.auto) FROM media_class c WHERE c.media_id = m.id), 'conversation')";

#[derive(Debug, Clone)]
pub struct Facet {
    pub name: &'static str,
    pub label: &'static str,
    pub expr: String,
    pub multi: bool,
    pub order: Option<String>,
    pub limit: Option<i64>,
}

fn views_expr() -> String {
    let whens: Vec<String> = rl::VIEW_BUCKETS
        .iter()
        .map(|(name, lo, hi)| {
            let test = if *hi == Some(*lo) {
                format!("= {lo}")
            } else {
                match hi {
                    Some(h) if *h != 0 => format!("BETWEEN {lo} AND {h}"),
                    _ => format!(">= {lo}"),
                }
            };
            format!("WHEN {VIEWS} {test} THEN '{name}'")
        })
        .collect();
    format!("CASE {} END", whens.join(" "))
}

pub static FACETS: LazyLock<Vec<Facet>> = LazyLock::new(|| {
    let f = |name, label, expr: &str, order: Option<&str>, limit| Facet {
        name,
        label,
        expr: expr.to_string(),
        multi: false,
        order: order.map(str::to_string),
        limit,
    };
    let multi = |name, label| Facet {
        name,
        label,
        expr: String::new(),
        multi: true,
        order: None,
        limit: None,
    };
    vec![
        f("kind", "Status", STATUS, None, None),
        f("class", "Type", CLASS, None, None),
        f(
            "views",
            "Views",
            &views_expr(),
            Some(&format!("MIN({VIEWS})")),
            None,
        ),
        f("language", "Language", "r.language", None, None),
        multi("voice", "Speaker"),
        f(
            "year",
            "Year",
            &format!("strftime('%Y', {DATE}, 'unixepoch', 'localtime')"),
            Some("value DESC"),
            None,
        ),
        f(
            "month",
            "Month",
            &format!("strftime('%Y-%m', {DATE}, 'unixepoch', 'localtime')"),
            Some("value DESC"),
            Some(24),
        ),
        f(
            "length",
            "Length",
            "CASE WHEN m.duration IS NULL THEN NULL WHEN m.duration < 60 THEN '< 1 min' \
             WHEN m.duration < 300 THEN '1-5 min' WHEN m.duration < 900 THEN '5-15 min' \
             WHEN m.duration < 3600 THEN '15-60 min' ELSE '> 1 h' END",
            Some("MIN(m.duration)"),
            None,
        ),
        f("folder", "Folder", "m.dir", None, Some(30)),
        f("format", "Format", "m.ext", None, None),
        f(
            "media",
            "Media",
            "CASE WHEN m.has_video = 1 THEN 'video' ELSE 'audio' END",
            None,
            None,
        ),
        f(
            "edited",
            "Edited",
            "CASE WHEN r.edited IS NOT NULL THEN 'edited by hand' ELSE NULL END",
            None,
            None,
        ),
        f(
            "ai",
            "AI notes",
            "CASE WHEN EXISTS (SELECT 1 FROM ai_docs d WHERE d.media_id = m.id) THEN 'has AI notes' ELSE NULL END",
            None,
            None,
        ),
        multi("collection", "Collection"),
        f(
            "stale",
            "Files next to it",
            "CASE WHEN r.names_at IS NOT NULL AND r.names_at > COALESCE(r.outputs_at, 0) \
             THEN 'speaker names changed since' ELSE NULL END",
            None,
            None,
        ),
    ]
});

pub fn facet(name: &str) -> Option<&'static Facet> {
    FACETS.iter().find(|f| f.name == name)
}

/// Many values per recording: every chosen value must be there. (the condition, the counts' SQL)
pub fn multi(name: &str) -> Option<(&'static str, &'static str)> {
    match name {
        "voice" => Some((
            "EXISTS (SELECT 1 FROM speakers sp JOIN voices v ON v.id = sp.voice_id WHERE sp.media_id = m.id \
             AND v.name = ?)",
            "SELECT v.name AS value, COUNT(DISTINCT m.id) AS n, MAX(COALESCE(v.auto, 0)) AS auto {frm} \
             JOIN speakers sp ON sp.media_id = m.id JOIN voices v ON v.id = sp.voice_id{where} \
             GROUP BY v.name ORDER BY auto, n DESC, v.name LIMIT 40",
        )),
        "collection" => Some((
            "EXISTS (SELECT 1 FROM collection_members cm JOIN collections c ON c.id = cm.collection_id \
             WHERE cm.media_id = m.id AND c.name = ? COLLATE NOCASE)",
            "SELECT c.name AS value, COUNT(DISTINCT m.id) AS n {frm} JOIN collection_members cm ON \
             cm.media_id = m.id JOIN collections c ON c.id = cm.collection_id{where} GROUP BY c.name \
             ORDER BY n DESC, c.name LIMIT 60",
        )),
        _ => None,
    }
}

pub const SORTS: [(&str, &str); 32] = [
    ("relevance", "COALESCE(h.score, 0) ASC"),
    ("newest", "m.dated DESC"),
    ("oldest", "m.dated ASC"),
    ("longest", "m.duration DESC"),
    ("shortest", "m.duration ASC"),
    ("name", "m.name COLLATE NOCASE ASC"),
    ("name_desc", "m.name COLLATE NOCASE DESC"),
    ("updated", "r.updated DESC"),
    (
        "viewed",
        "(SELECT COUNT(*) FROM activity a WHERE a.media_id = m.id AND a.action = 'view') DESC",
    ),
    (
        "recently_viewed",
        "(SELECT MAX(at) FROM activity a WHERE a.media_id = m.id AND a.action = 'view') DESC",
    ),
    ("edited", "r.edited DESC"),
    ("language", "r.language ASC"),
    ("size", "m.size DESC"),
    // each column's other way, and more orders (dates of the file and of the catalogue, title, type...)
    ("modified", "m.mtime_ns DESC"),
    ("modified_asc", "m.mtime_ns ASC"),
    ("created", "COALESCE(m.birthtime, m.mtime_ns / 1e9) DESC"),
    ("created_asc", "COALESCE(m.birthtime, m.mtime_ns / 1e9) ASC"),
    ("added", "m.first_seen DESC"),
    ("added_asc", "m.first_seen ASC"),
    ("updated_asc", "r.updated ASC"),
    ("edited_asc", "r.edited ASC"),
    (
        "title",
        "COALESCE(NULLIF(m.title, ''), m.name) COLLATE NOCASE ASC",
    ),
    (
        "title_desc",
        "COALESCE(NULLIF(m.title, ''), m.name) COLLATE NOCASE DESC",
    ),
    ("type", "m.ext COLLATE NOCASE ASC"),
    ("type_desc", "m.ext COLLATE NOCASE DESC"),
    ("folder", "m.dir COLLATE NOCASE ASC"),
    ("folder_desc", "m.dir COLLATE NOCASE DESC"),
    ("language_desc", "r.language DESC"),
    ("size_asc", "m.size ASC"),
    (
        "speakers",
        "(SELECT COUNT(*) FROM speakers sp WHERE sp.media_id = m.id) DESC",
    ),
    (
        "speakers_asc",
        "(SELECT COUNT(*) FROM speakers sp WHERE sp.media_id = m.id) ASC",
    ),
    (
        "viewed_asc",
        "(SELECT COUNT(*) FROM activity a WHERE a.media_id = m.id AND a.action = 'view') ASC",
    ),
];

fn sort_sql(name: &str) -> Option<&'static str> {
    SORTS.iter().find(|(k, _)| *k == name).map(|(_, v)| *v)
}

/// More about each recording a list can show as columns: when it was transcribed, its file's
/// modified and created times, when the catalogue first saw it, and how many speakers it has.
pub const LIST_EXTRA: &str = "r.updated AS transcribed, m.mtime_ns, m.birthtime, m.first_seen, \
                              (SELECT COUNT(*) FROM speakers sp WHERE sp.media_id = m.id) AS speakers";

/// A recording whose name or path has the search in it: ranked before any line match.
pub const PATH_SCORE: f64 = -1000000.0;

/// `LIKE '%text%'` with the text taken as it is (`ESCAPE '\\'`).
pub fn like_pattern(text: &str) -> String {
    format!(
        "%{}%",
        text.replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_")
    )
}

/// Plain words -> each prefix-matched; quoted phrases and FTS operators pass through.
pub fn fts_query(q: &str) -> String {
    let q = pycompat::strip(q);
    if ["\"", " OR ", " AND ", " NOT ", "NEAR("]
        .iter()
        .any(|op| q.contains(op))
    {
        return q.to_string();
    }
    let plain = q.replace(['\'', '-'], " ");
    let words: Vec<String> = pycompat::split_words(&plain)
        .into_iter()
        .map(|w| format!("\"{w}\"*"))
        .collect();
    if words.is_empty() {
        "\"\"".into()
    } else {
        words.join(" ")
    }
}

/// A recording a search matches, before its page is read: [`matching`].
#[derive(Debug, Clone, PartialEq)]
pub struct Match {
    pub id: i64,
    pub video: bool,
    pub dated: Option<f64>,
    pub name: String,
    pub title: String,
}

/// Every recording a search matches, in the search's order, with nothing read about them: the search over every kind
/// of file puts them in one list with the files (ADR-141).
pub fn matching(st: &Arc<Store>, query: &mut Query) -> Result<Vec<Match>> {
    collect::up_to_date(st, 2.0);
    query.prepare(st)?;
    let (cte, mut args) = query.hits_cte(st.fts());
    let (where_, more) = query.where_("")?;
    args.extend(more);
    let order = sort_sql(&query.sort).unwrap_or("m.dated DESC");
    Ok(db::all(
        st,
        &format!(
            "{cte}SELECT m.id, m.has_video, m.dated, m.name, m.title {}{where_} ORDER BY {order}, m.id DESC",
            query.from_clause()
        ),
        &args,
    )?
    .iter()
    .filter_map(|r| {
        Some(Match {
            id: i(at(r, "id"))?,
            video: at(r, "has_video").truthy(),
            dated: crate::py::number(at(r, "dated")),
            name: str_or_empty(at(r, "name")),
            title: str_or_empty(at(r, "title")),
        })
    })
    .collect())
}

fn parse_day(t: &str) -> Option<f64> {
    fusion_config::filters::parse_when(&s(t), clock::time()).ok()
}

/// A Python exception the original lets out of a RuleError-catching block.
fn rule_err(e: RuleError) -> PyError {
    collect::rule_error(e)
}

/// "Kind: message" from the Python-style helpers, as an error.
fn py_err(e: String) -> PyError {
    for kind in ["ValueError", "TypeError", "OverflowError"] {
        if let Some(m) = e.strip_prefix(kind).and_then(|m| m.strip_prefix(": ")) {
            return PyError::new(kind, m);
        }
    }
    PyError::new("ValueError", e)
}

/// A search: words, selected facet values, date / length ranges, sort and page.
#[derive(Debug, Clone)]
pub struct Query {
    pub q: String,
    /// Every recording there is: the music, the hidden copies and the failed ones too (a list of all files).
    pub whole: bool,
    pub fuzzy: bool,
    pub engine: String,
    /// word -> the lines and recordings found with it spelled otherwise (`near.rs`)
    pub near: IndexMap<String, crate::near::Found>,
    pub filters: Vec<(String, Vec<Py>)>,
    pub date_from: String,
    pub date_to: String,
    pub min_minutes: Option<f64>,
    pub max_minutes: Option<f64>,
    pub dropped: Vec<String>,
    pub boolean: bool,
    pub rule: Option<Py>,
    pub words: Vec<String>,
    pub warning: String,
    compiled: Option<(String, Vec<Py>)>,
    pub fts: bool,
    pub match_: String,
    /// The search as typed, also looked for in file names and paths ('' with operators or fields).
    pub path_like: String,
    pub sort: String,
    sort_given: bool,
    pub page: i64,
    pub per_page: i64,
    pub media_ids: Option<Vec<i64>>,
    /// With one collection: what came into it after this is new (marked; first with `new_first`).
    pub since: Option<f64>,
    pub new_first: bool,
}

/// A recording that came into the collection named after `since` (a collection's page: what came in
/// since you last opened it).
pub const NEW_IN: &str = "EXISTS (SELECT 1 FROM collection_members cm JOIN collections c ON c.id = cm.collection_id \
                          WHERE cm.media_id = m.id AND c.name = ? COLLATE NOCASE AND cm.at > ?)";

/// The arguments of `Query(...)` past the words.
#[derive(Debug, Clone, Default)]
pub struct Ask {
    pub filters: Vec<(String, Vec<Py>)>,
    pub date_from: String,
    pub date_to: String,
    pub min_minutes: Option<f64>,
    pub max_minutes: Option<f64>,
    pub sort: String,
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub media_ids: Option<Vec<i64>>,
    pub exact: bool,
    pub since: Option<f64>,
    pub new_first: bool,
}

impl Query {
    pub fn new(q: &str, a: Ask) -> Query {
        let q_full = pycompat::strip(q).to_string();
        let filters: Vec<(String, Vec<Py>)> = a
            .filters
            .into_iter()
            .filter(|(k, _)| facet(k).is_some())
            .map(|(k, vs)| {
                let vs = vs
                    .into_iter()
                    .filter(|v| !matches!(v, Py::None) && *v != s(""))
                    .collect();
                (k, vs)
            })
            .collect();
        let mut q = q_full.clone();
        let mut dropped = Vec::new();
        if rl::is_boolean(&q) && !rl::has_operators(&q) {
            let ws: Vec<String> = pycompat::split_words(&q)
                .into_iter()
                .map(str::to_string)
                .collect();
            let kept = crate::stopwords::drop_from_query(&ws);
            if kept.len() < ws.len() {
                dropped = ws.iter().filter(|w| !kept.contains(w)).cloned().collect();
                q = kept.join(" ");
            }
        }
        let boolean = rl::is_boolean(&q);
        let mut rule = None;
        let mut words: Vec<String> = if !q.is_empty() && !boolean {
            vec![q.clone()]
        } else {
            Vec::new()
        };
        if boolean {
            let (r, w) = rl::parse_search(&q);
            rule = Some(rl::for_recordings(&r));
            words = w;
        }
        let match_ = if words.is_empty() {
            String::new()
        } else if boolean {
            rl::search_fts(&words)
        } else {
            fts_query(&q)
        };
        // the search as typed is also looked for in file names and paths (dots, dashes and slashes as
        // they are), those first: not with operators or fields (name: and path: are for those)
        let path_like = if !match_.is_empty() && !rl::has_operators(&q_full) {
            q_full.clone()
        } else {
            String::new()
        };
        let sort_given = sort_sql(&a.sort).is_some();
        let mut sort = if sort_given {
            a.sort.clone()
        } else if !match_.is_empty() {
            "relevance".into()
        } else {
            "newest".into()
        };
        if sort == "relevance" && match_.is_empty() {
            sort = "newest".into();
        }
        let one_collection = filters
            .iter()
            .any(|(k, vs)| k == "collection" && vs.len() == 1);
        let since = a.since.filter(|_| one_collection);
        Query {
            q: q_full,
            whole: false,
            fuzzy: !a.exact,
            engine: String::new(),
            near: IndexMap::new(),
            filters,
            date_from: a.date_from,
            date_to: a.date_to,
            min_minutes: a.min_minutes,
            max_minutes: a.max_minutes,
            dropped,
            boolean,
            rule,
            words,
            warning: String::new(),
            compiled: None,
            fts: true,
            match_,
            path_like,
            sort,
            sort_given,
            page: a.page.unwrap_or(1).max(1),
            per_page: a.per_page.unwrap_or(20).clamp(1, 200),
            media_ids: a.media_ids.filter(|m| !m.is_empty()),
            since,
            new_first: a.new_first && since.is_some(),
        }
    }

    /// The SQL that holds for a recording new in the collection, and its arguments.
    pub fn new_rule(&self) -> (&'static str, Vec<Py>) {
        let name = self
            .filter("collection")
            .first()
            .cloned()
            .unwrap_or(Py::None);
        (NEW_IN, vec![name, Py::Float(self.since.unwrap_or(0.0))])
    }

    /// From a query string: q, f.<facet>=value (repeatable), from, to, min, max, sort, page, per.
    /// A value is text, or a list of texts (the first counts, but for f.*).
    pub fn from_params(params: &Dict) -> Result<Query> {
        let get = |k: &str| -> Py {
            match params.get_str(k) {
                Some(Py::List(l)) => l.first().cloned().unwrap_or(Py::None),
                Some(v) => v.clone(),
                None => s(""),
            }
        };
        let mut filters: Vec<(String, Vec<Py>)> = Vec::new();
        for (k, v) in params.iter() {
            let k = k.to_str();
            if let Some(name) = k.strip_prefix("f.") {
                let vs = match v {
                    Py::List(l) | Py::Tuple(l) => l.clone(),
                    other => vec![other.clone()],
                };
                match filters.iter_mut().find(|(n, _)| n == name) {
                    Some(slot) => slot.1 = vs,
                    None => filters.push((name.to_string(), vs)),
                }
            }
        }
        let num = |k: &str| -> Result<Option<f64>> {
            let v = get(k);
            if matches!(v, Py::None) || v == s("") {
                return Ok(None);
            }
            match crate::py::py_float(&v) {
                Ok(x) => Ok(Some(x)),
                Err(e) if e.starts_with("ValueError") => Ok(None),
                Err(e) => Err(py_err(e)),
            }
        };
        let whole = |x: Option<f64>, default: i64| -> Result<i64> {
            match x.filter(|&v| v != 0.0) {
                None => Ok(default),
                Some(v) => crate::py::py_int(&Py::Float(v)).map_err(py_err),
            }
        };
        let text = |k: &str| -> String {
            match get(k) {
                Py::None => String::new(),
                v => v.to_str(),
            }
        };
        let min_minutes = num("min")?;
        let max_minutes = num("max")?;
        let page = whole(num("page")?, 1)?;
        let per_page = whole(num("per")?, 20)?;
        let exact = pycompat::lower(&get("exact").to_str());
        let since = num("since")?;
        let new_first = pycompat::lower(&get("new_first").to_str());
        let q = match get("q") {
            Py::None => String::new(),
            v => v.to_str(),
        };
        Ok(Query::new(
            &q,
            Ask {
                filters,
                date_from: text("from"),
                date_to: text("to"),
                min_minutes,
                max_minutes,
                sort: text("sort"),
                page: Some(page),
                per_page: Some(per_page),
                media_ids: None,
                exact: ["1", "true", "yes", "on"].contains(&exact.as_str()),
                since,
                new_first: ["1", "true", "yes", "on"].contains(&new_first.as_str()),
            },
        ))
    }

    /// Has words to rank by (and to mark in the lines shown).
    pub fn ranked(&self) -> bool {
        !self.match_.is_empty()
    }

    /// Check the search against this catalogue: words for fields that don't exist, the SQL for the
    /// rule.
    pub fn prepare(&mut self, st: &Store) -> Result<()> {
        self.fts = st.fts();
        if let Some(rule) = &self.rule
            && !rl::custom_fields_in(rule).is_empty()
        {
            let known: Vec<String> = db::all(st, "SELECT name FROM fields", &[])?
                .iter()
                .map(|r| at(r, "name").to_str())
                .collect();
            let (rule, missing) = rl::replace_unknown_fields(rule, &known);
            self.rule = Some(rule);
            if !missing.is_empty() {
                self.words = rl::positive_words(self.rule.as_ref().unwrap_or(&Py::None));
                self.match_ = if self.words.is_empty() {
                    String::new()
                } else {
                    rl::search_fts(&self.words)
                };
                if self.sort == "newest" && !self.match_.is_empty() && !self.sort_given {
                    self.sort = "relevance".into();
                }
                let mut names: Vec<String> = missing
                    .into_iter()
                    .collect::<HashSet<_>>()
                    .into_iter()
                    .collect();
                names.sort();
                self.warning = format!(
                    "no field called {}: searched for the words instead{}",
                    names.join(", "),
                    if known.is_empty() {
                        String::new()
                    } else {
                        format!(
                            " (your fields: {})",
                            known.iter().take(8).cloned().collect::<Vec<_>>().join(", ")
                        )
                    }
                );
            }
        }
        self.near_lookup(st);
        self.compiled = None;
        match self.compiled() {
            Ok(_) => {}
            Err(e) if e.kind == "RuleError" => {
                self.warning = format!("{e}: searched for the words instead");
                let (rule, words) = rl::parse_search(&rl::plain_words(&self.q));
                self.rule = Some(rl::for_recordings(&rule));
                self.words = words;
                self.match_ = if self.words.is_empty() {
                    String::new()
                } else {
                    rl::search_fts(&self.words)
                };
                self.compiled = None;
                self.compiled().map_err(rule_err)?;
            }
            Err(e) => return Err(rule_err(e)),
        }
        Ok(())
    }

    /// `_near()`: each plain word asked of the spelling index (when it's built here): the lines and recordings
    /// with it spelled differently or cut short, which count as matches too.
    fn near_lookup(&mut self, st: &Store) {
        self.near.clear();
        self.engine = String::new();
        let Some(idx) = crate::near::active().filter(|_| self.fuzzy) else {
            return;
        };
        if self.words.is_empty() {
            return;
        }
        let mut got: IndexMap<String, crate::near::Found> = IndexMap::new();
        for w in self.words.clone() {
            let Ok(ts) = rl::terms(&s(w)) else {
                continue;
            };
            for (t, phrase) in ts {
                let t = pycompat::lower(t.trim_matches('"'));
                if phrase || t.chars().count() < 3 || got.contains_key(&t) {
                    continue;
                }
                match crate::near::find(st, &idx, &t, 1000) {
                    Ok(f) => {
                        got.insert(t, f);
                    }
                    Err(e) => {
                        crate::logs::info(&format!(
                            "search: the words spelled otherwise didn't answer ({}): words as written only",
                            e.message
                        ));
                        return;
                    }
                }
            }
        }
        self.near = got;
        self.engine = "sonic".into();
    }

    /// `near_ids()`: word -> the recordings found with it (its lines' first, then the details').
    pub fn near_ids(&self) -> HashMap<String, Vec<i64>> {
        self.near
            .iter()
            .map(|(w, (lines, recs))| {
                let mut ids: Vec<i64> = lines.keys().copied().collect();
                for r in recs {
                    if !ids.contains(r) {
                        ids.push(*r);
                    }
                }
                (w.clone(), ids)
            })
            .collect()
    }

    /// `_near_scores()`: {recording: [score, lines]} for what was found spelled otherwise: after every match of
    /// the words as written (their scores are negative), in the order found.
    fn near_scores(&self) -> Py {
        let mut out: IndexMap<String, (f64, f64)> = IndexMap::new();
        for (lines, recs) in self.near.values() {
            let mut order: Vec<i64> = lines.keys().copied().collect();
            order.extend(recs.iter().filter(|r| !lines.contains_key(*r)));
            for (rank, mid) in order.iter().enumerate() {
                let score = 1.0 + rank as f64 / 100000.0;
                let cur = out.entry(mid.to_string()).or_insert((score, 0.0));
                cur.0 = cur.0.min(score);
                cur.1 += lines.get(mid).map_or(0, Vec::len) as f64;
            }
        }
        let mut d = Dict::new();
        for (k, (a, b)) in out {
            d.insert(s(k), Py::List(vec![Py::Float(a), Py::Float(b)]));
        }
        Py::Dict(d)
    }

    fn compiled(&mut self) -> std::result::Result<Option<(String, Vec<Py>)>, RuleError> {
        let near = (!self.near.is_empty()).then(|| self.near_ids());
        let Some(rule) = &self.rule else {
            return Ok(None);
        };
        if self.compiled.is_none() {
            let c = rl::compile_rule(rule, self.fts, None, near.as_ref())?;
            self.compiled = Some((c.sql, c.args));
        }
        Ok(self.compiled.clone())
    }

    pub fn hits_cte(&self, fts: bool) -> (String, Vec<Py>) {
        if self.match_.is_empty() {
            return (String::new(), Vec::new());
        }
        // what was found spelled otherwise: ranked after the words as written
        let (mut named, mut named_args) = if self.near.is_empty() {
            (String::new(), Vec::new())
        } else {
            (
                " UNION ALL SELECT CAST(key AS INTEGER), json_extract(value, '$[0]'), json_extract(value, '$[1]') \
                 FROM json_each(?)"
                    .to_string(),
                vec![s(pycompat::json_dumps(&self.near_scores(), true).unwrap_or_default())],
            )
        };
        // a file name or path with the search in it: first, before any line
        if !self.path_like.is_empty() {
            named.push_str(&format!(
                " UNION ALL SELECT id, {PATH_SCORE:?}, 0 FROM media WHERE path LIKE ? ESCAPE '\\'"
            ));
            named_args.push(s(like_pattern(&self.path_like)));
        }
        if fts {
            // transcript and translation lines, and everything else about a recording: a line
            // match counts for more than one elsewhere
            let q = s(self.match_.clone());
            let mut args = vec![q.clone(), q];
            args.extend(named_args);
            return (
                format!(
                    "WITH h AS (SELECT media_id, MIN(score) AS score, SUM(n) AS n FROM (SELECT s.media_id AS media_id, \
                     segments_fts.rank AS score, 1 AS n FROM segments_fts JOIN segments s ON s.id = segments_fts.rowid \
                     WHERE segments_fts MATCH ? UNION ALL SELECT CAST(media_id AS INTEGER), rank * 0.5, 0 \
                     FROM extra_fts WHERE extra_fts MATCH ?{named}) GROUP BY media_id) "
                ),
                args,
            );
        }
        let mut args = vec![s(format!("%{}%", self.like_word()))];
        args.extend(named_args);
        (
            format!(
                "WITH h AS (SELECT media_id, MIN(score) AS score, SUM(n) AS n FROM (SELECT media_id, -COUNT(*) AS score, \
                 COUNT(*) AS n FROM segments WHERE text LIKE ? GROUP BY media_id{named}) GROUP BY media_id) "
            ),
            args,
        )
    }

    pub fn like_word(&self) -> String {
        let w = self.words.first().unwrap_or(&self.q);
        w.trim_matches('"').to_string()
    }

    pub fn filter(&self, name: &str) -> &[Py] {
        self.filters
            .iter()
            .find(|(n, _)| n == name)
            .map_or(&[], |(_, v)| v.as_slice())
    }

    pub fn where_(&mut self, skip: &str) -> Result<(String, Vec<Py>)> {
        let mut conds: Vec<String> = Vec::new();
        let mut args: Vec<Py> = Vec::new();
        if !self.whole
            && !self
                .filter("class")
                .iter()
                .any(|v| matches!(v.to_str().as_str(), "music" | "duplicate"))
        {
            conds.push(crate::audioclass::not_music("m.id"));
        }
        // what's in the trash is in no list, whatever is asked for (ADR-194)
        conds.push(format!(
            "m.id NOT IN (SELECT media_id FROM media_class WHERE COALESCE(chosen, auto) = '{}')",
            fusion_catalogue::TRASHED
        ));
        // failed ones and invalid source files only when asked for (Status: failed / invalid)
        if !self.whole && skip != "kind" && self.filter("kind").is_empty() {
            conds.push(format!(
                "({STATUS}) NOT IN ('failed', '{}')",
                fusion_catalogue::invalid::KIND
            ));
        }
        for (name, values) in &self.filters {
            if name == skip || values.is_empty() {
                continue;
            }
            let Some(spec) = facet(name) else {
                continue;
            };
            if spec.multi {
                // every chosen speaker / collection must hold the file
                let cond = multi(name).map_or("", |m| m.0);
                for v in values {
                    conds.push(cond.to_string());
                    args.push(v.clone());
                }
            } else {
                conds.push(format!(
                    "({}) IN ({})",
                    spec.expr,
                    vec!["?"; values.len()].join(", ")
                ));
                args.extend(values.iter().cloned());
            }
        }
        let lo = if self.date_from.is_empty() {
            None
        } else {
            parse_day(&self.date_from)
        };
        let hi = if self.date_to.is_empty() {
            None
        } else {
            parse_day(&self.date_to)
        };
        if let Some(lo) = lo {
            conds.push(format!("{DATE} >= ?"));
            args.push(Py::Float(lo));
        }
        if let Some(hi) = hi {
            conds.push(format!("{DATE} < ?"));
            // a day: through its end
            let day = pycompat::strip(&self.date_to).chars().count() == 10;
            args.push(Py::Float(hi + if day { 86400.0 } else { 0.0 }));
        }
        if let Some(m) = self.min_minutes {
            conds.push("m.duration >= ?".into());
            args.push(Py::Float(m * 60.0));
        }
        if let Some(m) = self.max_minutes {
            conds.push("m.duration <= ?".into());
            args.push(Py::Float(m * 60.0));
        }
        if let Some(ids) = &self.media_ids {
            conds.push(format!("m.id IN ({})", vec!["?"; ids.len()].join(", ")));
            args.extend(db::ints(ids));
        }
        if self.boolean
            && let Some((sql, a)) = self.compiled().map_err(rule_err)?
        {
            if self.path_like.is_empty() {
                conds.push(sql);
                args.extend(a);
            } else {
                // several words: also a file whose name or path has them as typed
                conds.push(format!("(({sql}) OR m.path LIKE ? ESCAPE '\\')"));
                args.extend(a);
                args.push(s(like_pattern(&self.path_like)));
            }
        }
        Ok((
            if conds.is_empty() {
                String::new()
            } else {
                format!(" WHERE {}", conds.join(" AND "))
            },
            args,
        ))
    }

    pub fn from_clause(&self) -> String {
        if self.match_.is_empty() {
            return "FROM media m LEFT JOIN results r ON r.media_id = m.id".into();
        }
        // one word: the matches are the recordings. An expression: its rule decides, the words only rank
        format!(
            "FROM media m LEFT JOIN results r ON r.media_id = m.id{}",
            if self.boolean {
                " LEFT JOIN h ON h.media_id = m.id"
            } else {
                " JOIN h ON h.media_id = m.id"
            }
        )
    }

    fn filters_py(&self) -> Py {
        let mut d = Dict::new();
        for (k, v) in &self.filters {
            d.insert(s(k.clone()), Py::List(v.clone()));
        }
        Py::Dict(d)
    }
}

fn concat(a: &[Py], b: &[Py]) -> Vec<Py> {
    a.iter().chain(b).cloned().collect()
}

/// Files matching the query (best first), with their best matching lines, and facet counts.
pub fn search(st: &Arc<Store>, query: &mut Query, facets: bool, snippets: usize) -> Result<Py> {
    // metadata, notes, versions... indexed and collections up to date (cheap when nothing
    // changed), on the side connection and waited for briefly
    if !query.q.is_empty() {
        upkeep::soon(
            st,
            "index",
            Box::new(|side: &Store, _c: &upkeep::Cancel| metadata::refresh(side, 5000).map(int)),
            2.0,
        );
    }
    collect::up_to_date(st, 2.0);
    query.prepare(st)?;
    let (cte, cte_args) = query.hits_cte(st.fts());
    let (where_, args) = query.where_("")?;
    let base = format!("{cte}SELECT COUNT(*) {}{where_}", query.from_clause());
    let total = db::scalar(st, &base, &concat(&cte_args, &args))?;
    let mut order = format!(
        "{}, m.id DESC",
        sort_sql(&query.sort).unwrap_or("m.dated DESC")
    );
    let mut all_args = concat(&cte_args, &args);
    if query.new_first {
        let (new_sql, new_args) = query.new_rule();
        order = format!("({new_sql}) DESC, {order}");
        all_args.extend(new_args);
    }
    let offset = (query.page - 1).saturating_mul(query.per_page);
    all_args.push(int(query.per_page));
    all_args.push(int(offset));
    let mut rows = db::all(
        st,
        &format!(
            "{cte}SELECT m.id, m.path, m.name, m.title, m.dir, m.ext, m.duration, m.dated, m.has_video, m.size, \
             r.kind, r.status, r.language, r.edited, {LIST_EXTRA}, {} AS class{} {}{where_} ORDER BY {order} \
             LIMIT ? OFFSET ?",
            crate::audioclass::CLASS,
            if query.ranked() {
                ", COALESCE(h.n, 0) AS hits, h.score"
            } else {
                ""
            },
            query.from_clause()
        ),
        &all_args,
    )?;
    let ids: Vec<i64> = rows.iter().filter_map(|r| i(at(r, "id"))).collect();
    let voices = voices_of(st, &ids)?;
    let mut snips = if query.ranked() && !ids.is_empty() && snippets > 0 {
        snippets_of(st, query, &ids, snippets)?
    } else {
        HashMap::new()
    };
    let variants = if !query.near.is_empty() && !ids.is_empty() && snippets > 0 {
        near_snippets(st, query, &ids, snippets, &mut snips)?
    } else {
        Vec::new()
    };
    let more = if query.ranked() && !ids.is_empty() && st.fts() {
        metadata::elsewhere(st, &ids, &query.match_, 3)
    } else {
        HashMap::new()
    };
    let mut how: HashMap<i64, String> = HashMap::new();
    let chosen = query.filter("collection");
    if chosen.len() == 1 && !ids.is_empty() {
        let found = collect::resolve(st, &chosen[0]).and_then(|cid| collect::how_in(st, cid, &ids));
        how = match found {
            Ok(h) => h,
            Err(e) if e.kind == "LookupError" || e.kind == "KeyError" => HashMap::new(),
            Err(e) => return Err(e),
        };
    }
    let peaks: HashSet<i64> = if ids.is_empty() {
        HashSet::new()
    } else {
        db::rows(
            st,
            &format!(
                "SELECT media_id FROM peaks WHERE media_id IN ({})",
                db::marks(ids.len())
            ),
            &db::ints(&ids),
        )?
        .iter()
        .filter_map(|r| r.first().and_then(i))
        .collect()
    };
    // what came into the collection since it was last opened
    let mut fresh: Option<HashSet<i64>> = None;
    let mut new_total = Py::Int(0.into());
    if query.since.is_some() {
        let (new_sql, new_args) = query.new_rule();
        let joint = if where_.is_empty() { "WHERE" } else { "AND" };
        let mut count_args = concat(&cte_args, &args);
        count_args.extend(new_args.iter().cloned());
        new_total = db::scalar(st, &format!("{base} {joint} {new_sql}"), &count_args)?;
        fresh = Some(if ids.is_empty() {
            HashSet::new()
        } else {
            let mut id_args = db::ints(&ids);
            id_args.extend(new_args);
            db::rows(
                st,
                &format!(
                    "SELECT m.id FROM media m WHERE m.id IN ({}) AND {new_sql}",
                    db::marks(ids.len())
                ),
                &id_args,
            )?
            .iter()
            .filter_map(|r| r.first().and_then(i))
            .collect()
        });
    }
    for r in rows.iter_mut() {
        let id = i(at(r, "id")).unwrap_or(0);
        set(
            r,
            "voices",
            Py::List(voices.get(&id).cloned().unwrap_or_default()),
        );
        set(
            r,
            "snippets",
            Py::List(snips.get(&id).cloned().unwrap_or_default()),
        );
        set(
            r,
            "elsewhere",
            Py::List(more.get(&id).cloned().unwrap_or_default()),
        );
        set(r, "peaks", Py::Bool(peaks.contains(&id)));
        if !how.is_empty() {
            set(r, "in_by", how.get(&id).map_or(Py::None, |h| s(h.clone())));
        }
        if let Some(fresh) = &fresh {
            set(r, "new", Py::Bool(fresh.contains(&id)));
        }
    }
    let mut out = Dict::new();
    set(&mut out, "total", total);
    set(&mut out, "page", int(query.page));
    set(&mut out, "per_page", int(query.per_page));
    set(&mut out, "sort", s(query.sort.clone()));
    set(
        &mut out,
        "results",
        Py::List(rows.into_iter().map(Py::Dict).collect()),
    );
    set(&mut out, "q", s(query.q.clone()));
    set(&mut out, "filters", query.filters_py());
    set(&mut out, "words", crate::py::strs(&query.words));
    set(
        &mut out,
        "expression",
        if query.boolean {
            query.rule.clone().unwrap_or(Py::None)
        } else {
            Py::None
        },
    );
    set(&mut out, "warning", s(query.warning.clone()));
    set(
        &mut out,
        "engine",
        s(if query.engine.is_empty() {
            "sqlite".to_string()
        } else {
            query.engine.clone()
        }),
    );
    set(&mut out, "fuzzy", Py::Bool(query.fuzzy));
    set(&mut out, "variants", crate::py::strs(&variants));
    set(&mut out, "sonic", Py::Bool(crate::near::active().is_some()));
    if let Some(since) = query.since {
        set(&mut out, "since", Py::Float(since));
        set(&mut out, "new", new_total);
        set(&mut out, "new_first", Py::Bool(query.new_first));
    }
    if facets {
        set(&mut out, "facets", facet_counts(st, query, None)?);
    }
    Ok(Py::Dict(out))
}

pub fn facet_counts(st: &Store, query: &mut Query, names: Option<&[String]>) -> Result<Py> {
    let mut out = Dict::new();
    query.prepare(st)?;
    let (cte, cte_args) = query.hits_cte(st.fts());
    let all: Vec<String> = match names {
        Some(n) if !n.is_empty() => n.to_vec(),
        _ => FACETS.iter().map(|f| f.name.to_string()).collect(),
    };
    for name in all {
        let Some(spec) = facet(&name) else {
            return Err(db::key_error(name));
        };
        let (sql, args) = if spec.multi {
            let (where_, args) = query.where_("")?;
            let tpl = multi(&name).map_or("", |m| m.1);
            (
                format!(
                    "{cte}{}",
                    tpl.replace("{frm}", &query.from_clause())
                        .replace("{where}", &where_)
                ),
                args,
            )
        } else {
            // other values of this facet stay visible
            let (where_, args) = query.where_(&name)?;
            (
                format!(
                    "{cte}SELECT {} AS value, COUNT(*) AS n {}{where_} GROUP BY 1 HAVING value IS NOT NULL AND \
                     value != '' ORDER BY {} LIMIT {}",
                    spec.expr,
                    query.from_clause(),
                    spec.order.as_deref().unwrap_or("n DESC"),
                    spec.limit.unwrap_or(40)
                ),
                args,
            )
        };
        let rows = db::all(st, &sql, &concat(&cte_args, &args))?;
        let chosen = query.filter(&name).to_vec();
        let values: Vec<Py> = rows
            .iter()
            .map(|r| {
                let mut v = Dict::new();
                set(&mut v, "value", at(r, "value").clone());
                set(&mut v, "count", at(r, "n").clone());
                set(
                    &mut v,
                    "selected",
                    Py::Bool(chosen.contains(at(r, "value"))),
                );
                if let Some(a) = r.get_str("auto") {
                    set(&mut v, "auto", Py::Bool(a.truthy()));
                }
                Py::Dict(v)
            })
            .collect();
        out.insert(
            s(name),
            dict([
                ("label", s(spec.label)),
                ("multi", Py::Bool(spec.multi)),
                ("values", Py::List(values)),
            ]),
        );
    }
    Ok(Py::Dict(out))
}

fn voices_of(st: &Store, ids: &[i64]) -> Result<HashMap<i64, Vec<Py>>> {
    let mut out: HashMap<i64, Vec<Py>> = HashMap::new();
    if ids.is_empty() {
        return Ok(out);
    }
    let rows = db::all(
        st,
        &format!(
            "SELECT sp.media_id, v.name, SUM(sp.seconds) AS secs FROM speakers sp JOIN voices v ON v.id = sp.voice_id \
             WHERE sp.media_id IN ({}) GROUP BY sp.media_id, v.name ORDER BY secs DESC",
            db::marks(ids.len())
        ),
        &db::ints(ids),
    )?;
    for r in rows {
        out.entry(i(at(&r, "media_id")).unwrap_or(0))
            .or_default()
            .push(at(&r, "name").clone());
    }
    Ok(out)
}

/// Escape a snippet for HTML, keeping the match markers as `<mark>`.
pub fn mark(snippet: &str) -> String {
    pycompat::html_escape(snippet, true)
        .replace(HIT_OPEN, "<mark>")
        .replace(HIT_CLOSE, "</mark>")
}

/// Lines in time order, the ones without a time last (a stable sort).
fn by_time(lst: &mut [Py]) {
    lst.sort_by(|a, b| {
        let key = |x: &Py| {
            let t = crate::py::get_or_none(x, "t0");
            (
                matches!(t, Py::None),
                crate::py::number(t).filter(|v| *v != 0.0).unwrap_or(0.0),
            )
        };
        let (ka, kb) = (key(a), key(b));
        ka.0.cmp(&kb.0)
            .then(ka.1.partial_cmp(&kb.1).unwrap_or(std::cmp::Ordering::Equal))
    });
}

fn snippets_of(
    st: &Store,
    query: &Query,
    ids: &[i64],
    per_file: usize,
) -> Result<HashMap<i64, Vec<Py>>> {
    let marks = db::marks(ids.len());
    let rows = if st.fts() {
        let mut args = vec![s(query.match_.clone())];
        args.extend(db::ints(ids));
        db::all(
            st,
            &format!(
                "SELECT s.media_id, s.idx, s.t0, COALESCE(v.name, s.speaker) AS speaker, \
                 snippet(segments_fts, 0, '{HIT_OPEN}', '{HIT_CLOSE}', '…', 18) AS snip, bm25(segments_fts) AS score \
                 FROM segments_fts JOIN segments s ON s.id = segments_fts.rowid \
                 LEFT JOIN speakers sp ON sp.media_id = s.media_id AND sp.label = s.speaker \
                 LEFT JOIN voices v ON v.id = sp.voice_id \
                 WHERE segments_fts MATCH ? AND s.media_id IN ({marks}) ORDER BY s.media_id, score LIMIT 2000"
            ),
            &args,
        )?
    } else {
        let mut args = vec![s(format!("%{}%", query.like_word()))];
        args.extend(db::ints(ids));
        db::all(
            st,
            &format!(
                "SELECT s.media_id, s.idx, s.t0, COALESCE(v.name, s.speaker) AS speaker, s.text AS snip \
                 FROM segments s LEFT JOIN speakers sp ON sp.media_id = s.media_id AND sp.label = s.speaker \
                 LEFT JOIN voices v ON v.id = sp.voice_id WHERE s.text LIKE ? AND \
                 s.media_id IN ({marks}) LIMIT 2000"
            ),
            &args,
        )?
    };
    let mut out: HashMap<i64, Vec<Py>> = HashMap::new();
    for r in rows {
        let lst = out.entry(i(at(&r, "media_id")).unwrap_or(0)).or_default();
        if lst.len() < per_file {
            lst.push(dict([
                ("idx", at(&r, "idx").clone()),
                ("t0", at(&r, "t0").clone()),
                ("speaker", at(&r, "speaker").clone()),
                ("html", s(mark(&str_or_empty(at(&r, "snip"))))),
            ]));
        }
    }
    for lst in out.values_mut() {
        by_time(lst);
    }
    Ok(out)
}

/// `_near_snippets`: lines found with the word spelled otherwise added to each recording's shown lines, the
/// words that matched marked; those spellings (the ones that aren't the words as written).
fn near_snippets(
    st: &Store,
    query: &Query,
    ids: &[i64],
    per_file: usize,
    snips: &mut HashMap<i64, Vec<Py>>,
) -> Result<Vec<String>> {
    let words: Vec<String> = query.near.keys().cloned().collect();
    let mut want: IndexMap<i64, Vec<i64>> = IndexMap::new();
    for mid in ids {
        let shown: HashSet<i64> = snips
            .get(mid)
            .map(|l| {
                l.iter()
                    .filter_map(|x| i(crate::py::get_or_none(x, "idx")))
                    .collect()
            })
            .unwrap_or_default();
        let room = per_file.saturating_sub(shown.len());
        if room == 0 {
            continue;
        }
        let mut idxs: Vec<i64> = Vec::new();
        for (lines, _) in query.near.values() {
            for x in lines.get(mid).map(Vec::as_slice).unwrap_or(&[]) {
                if !shown.contains(x) && !idxs.contains(x) {
                    idxs.push(*x);
                }
            }
        }
        if !idxs.is_empty() {
            idxs.truncate(room);
            want.insert(*mid, idxs);
        }
    }
    if want.is_empty() {
        return Ok(Vec::new());
    }
    let pairs: Vec<Py> = want
        .iter()
        .flat_map(|(mid, idxs)| idxs.iter().map(move |x| Py::List(vec![int(*mid), int(*x)])))
        .collect();
    let rows = db::all(
        st,
        "SELECT s.media_id, s.idx, s.t0, COALESCE(v.name, s.speaker) AS speaker, s.text, s.translation \
         FROM json_each(?) j JOIN segments s ON s.media_id = json_extract(j.value, '$[0]') AND \
         s.idx = json_extract(j.value, '$[1]') LEFT JOIN speakers sp ON sp.media_id = s.media_id AND \
         sp.label = s.speaker LEFT JOIN voices v ON v.id = sp.voice_id",
        &[s(
            pycompat::json_dumps(&Py::List(pairs), true).unwrap_or_default()
        )],
    )?;
    let mut found: Vec<String> = Vec::new();
    for r in rows {
        let (mut html, mut hits) = crate::near::marked(&str_or_empty(at(&r, "text")), &words);
        let tr = at(&r, "translation");
        if hits.is_empty() && tr.truthy() {
            (html, hits) = crate::near::marked(&tr.to_str(), &words);
        }
        for h in hits {
            if !found.contains(&h) {
                found.push(h);
            }
        }
        snips
            .entry(i(at(&r, "media_id")).unwrap_or(0))
            .or_default()
            .push(dict([
                ("idx", at(&r, "idx").clone()),
                ("t0", at(&r, "t0").clone()),
                ("speaker", at(&r, "speaker").clone()),
                ("html", s(html)),
                ("near", Py::Bool(true)),
            ]));
    }
    for lst in snips.values_mut() {
        by_time(lst);
    }
    Ok(found
        .into_iter()
        .filter(|w| !words.iter().any(|q| w.starts_with(q.as_str())))
        .collect())
}

// --------------------------------------------------------------------------- one file

pub fn file_doc(st: &Arc<Store>, media_id: i64) -> Result<Option<Py>> {
    let Some(mut m) = db::one(
        st,
        "SELECT m.*, r.kind, r.status, r.language, r.urdu_share, r.model, r.quality, r.speech, \
         r.restore, r.timings, r.outputs, r.source, r.voice_model, r.edited, r.updated AS result_updated, \
         r.names_at, r.outputs_at, r.reused_from, r.reused_parts, \
         (SELECT o.name FROM media o WHERE o.id = r.reused_from) AS reused_from_name \
         FROM media m LEFT JOIN results r ON r.media_id = m.id WHERE m.id = ?",
        &[int(media_id)],
    )?
    else {
        return Ok(None);
    };
    for k in [
        "quality",
        "speech",
        "restore",
        "timings",
        "outputs",
        "tags",
        "archive",
        "reused_parts",
    ] {
        if let Some(Py::Str(t)) = m.get_str(k)
            && let Ok(v) = pycompat::json_loads(t)
        {
            set(&mut m, k, v);
        }
    }
    m.remove_str("probe");
    let id = [int(media_id)];
    let speakers = db::all(
        st,
        "SELECT sp.id, sp.label, sp.seconds, sp.turns, v.name AS voice, COALESCE(v.auto, 0) AS auto FROM speakers sp \
         LEFT JOIN voices v ON v.id = sp.voice_id WHERE sp.media_id = ? ORDER BY sp.label",
        &id,
    )?;
    let segs = db::all(
        st,
        "SELECT idx, t0, t1, speaker, language, text, translation FROM segments WHERE media_id = ? ORDER BY idx",
        &id,
    )?;
    let docs = db::all(
        st,
        "SELECT id, kind, title, workflow, model, created FROM ai_docs WHERE media_id = ? ORDER BY created DESC",
        &id,
    )?;
    let edited: Vec<Py> = db::rows(
        st,
        "SELECT DISTINCT idx FROM edits WHERE undone IS NULL AND media_id = ? AND field = 'text'",
        &id,
    )?
    .into_iter()
    .filter_map(|r| r.into_iter().next())
    .collect();
    let edits = db::scalar(
        st,
        "SELECT COUNT(*) FROM edits WHERE media_id = ? AND undone IS NULL",
        &id,
    )?;
    let turns = db::all(
        st,
        "SELECT label, t0, t1 FROM turns WHERE media_id = ? ORDER BY t0",
        &id,
    )?;
    let names_at = at(&m, "names_at");
    let stale = names_at.truthy() && {
        let outputs_at = at(&m, "outputs_at");
        let o = if outputs_at.truthy() {
            outputs_at.clone()
        } else {
            int(0)
        };
        matches!(
            pycompat_cmp(names_at, &o),
            Some(std::cmp::Ordering::Greater)
        )
    };
    let tags = db::all(
        st,
        "SELECT idx, emotion, events FROM line_tags WHERE media_id = ?",
        &id,
    )?;
    let collections = collect::of_media(st, media_id)?;
    let fields = metadata::values(st, media_id)?;
    let notes = metadata::notes(st, media_id)?;
    let highlights = metadata::highlights(st, media_id)?;
    let mut line_tags = Dict::new();
    for t in &tags {
        let events = db::loads_or(at(t, "events"), Py::List(Vec::new()))?;
        line_tags.insert(
            at(t, "idx").clone(),
            dict([("emotion", at(t, "emotion").clone()), ("events", events)]),
        );
    }
    let dicts = |v: Vec<Dict>| Py::List(v.into_iter().map(Py::Dict).collect());
    let mut out = Dict::new();
    set(&mut out, "media", Py::Dict(m));
    set(&mut out, "speakers", dicts(speakers));
    set(&mut out, "segments", dicts(segs));
    set(&mut out, "ai_docs", dicts(docs));
    set(&mut out, "edits", edits);
    set(&mut out, "edited_lines", Py::List(edited));
    set(&mut out, "turns", dicts(turns));
    set(&mut out, "collections", dicts(collections));
    set(&mut out, "names_changed", Py::Bool(stale));
    set(&mut out, "fields", dicts(fields));
    set(&mut out, "notes", dicts(notes));
    set(&mut out, "highlights", dicts(highlights));
    set(&mut out, "line_tags", Py::Dict(line_tags));
    Ok(Some(Py::Dict(out)))
}

/// `a > b` of two numbers from the catalogue.
fn pycompat_cmp(a: &Py, b: &Py) -> Option<std::cmp::Ordering> {
    let (x, y) = (crate::py::number(a)?, crate::py::number(b)?);
    x.partial_cmp(&y)
}

/// '[00:12:34] Name: text' lines (speaker names where the voice is known), for people and models.
pub fn transcript_lines(
    st: &Store,
    media_id: i64,
    start: Option<f64>,
    end: Option<f64>,
    names: bool,
) -> Result<Vec<String>> {
    let rows = db::all(
        st,
        "SELECT s.t0, s.speaker, s.text, v.name AS voice FROM segments s LEFT JOIN speakers sp ON sp.media_id = s.media_id \
         AND sp.label = s.speaker LEFT JOIN voices v ON v.id = sp.voice_id WHERE s.media_id = ? ORDER BY s.idx",
        &[int(media_id)],
    )?;
    let mut out = Vec::new();
    for r in rows {
        let t = crate::py::number(at(&r, "t0"));
        if let (Some(start), Some(t)) = (start, t)
            && t < start
        {
            continue;
        }
        if let (Some(end), Some(t)) = (end, t)
            && t >= end
        {
            break;
        }
        let voice = at(&r, "voice");
        let who = if names && voice.truthy() {
            voice
        } else {
            at(&r, "speaker")
        };
        let who = str_or_empty(who);
        out.push(format!(
            "[{}] {}{}",
            tx::hms(t, false),
            if who.is_empty() {
                String::new()
            } else {
                format!("{who}: ")
            },
            at(&r, "text").to_str()
        ));
    }
    Ok(out)
}

// --------------------------------------------------------------------------- edits

/// `uuid.uuid4().hex[:12]`: a batch's name.
pub fn new_batch() -> String {
    (0..12)
        .map(|_| char::from_digit(fastrand::u32(0..16), 16).unwrap_or('0'))
        .collect()
}

/// Change a line's text and/or speaker; the old value is kept in the edit history and the files
/// next to the recording are rewritten. Edits made together share a batch (undone together); with
/// finish false the caller commits and rewrites the files once at the end.
#[expect(clippy::too_many_arguments, reason = "the original's signature")]
pub fn edit_segment(
    st: &Store,
    media_id: i64,
    idx: i64,
    text: Option<String>,
    speaker: Option<String>,
    batch: Option<&str>,
    source: &str,
    finish: bool,
) -> Result<Py> {
    let Some(row) = db::one(
        st,
        "SELECT text, speaker FROM segments WHERE media_id = ? AND idx = ?",
        &[int(media_id), int(idx)],
    )?
    else {
        return Err(db::key_error(format!("no line {idx} in file {media_id}")));
    };
    let batch = match batch.filter(|b| !b.is_empty()) {
        Some(b) => b.to_string(),
        None => new_batch(),
    };
    if finish {
        versions::ensure_original(st, media_id)?;
    }
    let now = clock::time();
    let mut changes: Vec<(&str, Py, Py)> = Vec::new();
    if let Some(text) = text {
        let text = pycompat::split_words(&text).join(" ");
        if text.is_empty() {
            return Err(db::value_error("empty text (delete the line instead)"));
        }
        if s(text.clone()) != *at(&row, "text") {
            changes.push(("text", at(&row, "text").clone(), s(text)));
        }
    }
    if let Some(speaker) = speaker
        && speaker != str_or_empty(at(&row, "speaker"))
    {
        let new = if speaker.is_empty() {
            Py::None
        } else {
            s(speaker)
        };
        changes.push(("speaker", at(&row, "speaker").clone(), new));
    }
    for (field, old, new) in &changes {
        db::exec(
            st,
            &format!("UPDATE segments SET {field} = ? WHERE media_id = ? AND idx = ?"),
            &[new.clone(), int(media_id), int(idx)],
        )?;
        db::exec(
            st,
            "INSERT INTO edits(media_id, idx, field, old, new, at, batch, source) VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
            &[
                int(media_id),
                int(idx),
                s(*field),
                old.clone(),
                new.clone(),
                Py::Float(now),
                s(batch.clone()),
                s(source),
            ],
        )?;
    }
    if !changes.is_empty() && finish {
        touch(st, media_id, Some(now))?;
        db::commit(st)?;
        write_sidecars(st, media_id)?;
    }
    Ok(dict([
        (
            "changed",
            crate::py::strs(&changes.iter().map(|c| c.0).collect::<Vec<_>>()),
        ),
        ("batch", s(batch)),
    ]))
}

pub fn delete_segment(st: &Store, media_id: i64, idx: i64) -> Result<()> {
    let Some(row) = db::one(
        st,
        "SELECT text FROM segments WHERE media_id = ? AND idx = ?",
        &[int(media_id), int(idx)],
    )?
    else {
        return Err(db::key_error(format!("no line {idx} in file {media_id}")));
    };
    versions::ensure_original(st, media_id)?;
    let now = clock::time();
    db::exec(
        st,
        "UPDATE segments SET text = '' WHERE media_id = ? AND idx = ?",
        &[int(media_id), int(idx)],
    )?;
    db::exec(
        st,
        "INSERT INTO edits(media_id, idx, field, old, new, at, batch, source) VALUES \
         (?, ?, 'text', ?, '', ?, ?, 'hand')",
        &[
            int(media_id),
            int(idx),
            at(&row, "text").clone(),
            Py::Float(now),
            s(new_batch()),
        ],
    )?;
    touch(st, media_id, Some(now))?;
    db::commit(st)?;
    write_sidecars(st, media_id)?;
    Ok(())
}

/// Put back the most recent change (a line, or a batch such as an AI fix); it stays in the
/// history, marked undone.
pub fn undo_edit(st: &Arc<Store>, media_id: i64) -> Result<Py> {
    versions::undo(st, media_id)
}

/// `_touch`: the result's transcript from its lines, edited at `when`.
pub fn touch(st: &Store, media_id: i64, when: Option<f64>) -> Result<()> {
    let rows = db::rows(
        st,
        "SELECT text FROM segments WHERE media_id = ? AND text != '' ORDER BY idx",
        &[int(media_id)],
    )?;
    let transcript = rows
        .iter()
        .map(|r| r.first().map(Py::to_str).unwrap_or_default())
        .collect::<Vec<_>>()
        .join("\n");
    db::exec(
        st,
        "UPDATE results SET edited = ?, transcript = ?, updated = ? WHERE media_id = ?",
        &[
            when.map_or(Py::None, Py::Float),
            s(transcript),
            Py::Float(clock::time()),
            int(media_id),
        ],
    )?;
    Ok(())
}

/// Rewrite the transcript files next to the recording from the catalogue (after edits or
/// naming). Only the kinds already there are rewritten; the .txt always. Returns what was written.
pub fn write_sidecars(st: &Store, media_id: i64) -> Result<Vec<String>> {
    let Some(m) = db::one(st, "SELECT path FROM media WHERE id = ?", &[int(media_id)])? else {
        return Ok(Vec::new());
    };
    let src_text = at(&m, "path").to_str();
    let src = Path::new(&src_text);
    if fusion_crypt::door::is_ours(src) {
        // (in the vault, where nothing readable is written: they're brought up to date when it's taken out)
        db::exec(
            st,
            "UPDATE vault SET edited = 1 WHERE media_id = ?",
            &[int(media_id)],
        )?;
        db::exec(
            st,
            "UPDATE results SET outputs_at = ? WHERE media_id = ?",
            &[Py::Float(clock::time()), int(media_id)],
        )?;
        db::commit(st)?;
        return Ok(Vec::new());
    }
    let out = sidecars::outputs(src);
    let rows = db::all(
        st,
        "SELECT s.t0, s.t1, s.text, s.speaker, s.translation, v.name AS voice FROM segments s \
         LEFT JOIN speakers sp ON sp.media_id = s.media_id AND sp.label = s.speaker \
         LEFT JOIN voices v ON v.id = sp.voice_id WHERE s.media_id = ? AND s.text != '' \
         ORDER BY s.idx",
        &[int(media_id)],
    )?;
    let segs: Vec<tx::Seg> = rows
        .iter()
        .map(|r| {
            (
                crate::py::number(at(r, "t0")),
                crate::py::number(at(r, "t1")),
                at(r, "text").to_str(),
            )
        })
        .collect();
    let labels: Vec<Option<String>> = rows
        .iter()
        .map(|r| match at(r, "speaker") {
            Py::None => None,
            v => Some(v.to_str()),
        })
        .collect();
    let mut names: Vec<(String, String)> = Vec::new();
    for r in &rows {
        let (spk, voice) = (at(r, "speaker"), at(r, "voice"));
        if spk.truthy() && voice.truthy() {
            let k = spk.to_str();
            match names.iter_mut().find(|(n, _)| *n == k) {
                Some(slot) => slot.1 = voice.to_str(),
                None => names.push((k, voice.to_str())),
            }
        }
    }
    let names_map: HashMap<String, String> = names.iter().cloned().collect();
    let any_label = labels
        .iter()
        .any(|l| l.as_deref().is_some_and(|t| !t.is_empty()));
    let mut written: Vec<String> = Vec::new();
    let parent_ok = src.parent().is_some_and(|p| {
        if p.as_os_str().is_empty() {
            Path::new(".").is_dir()
        } else {
            p.is_dir()
        }
    });
    let attempt = (|| -> std::io::Result<()> {
        if !parent_ok {
            return Ok(());
        }
        let body = segs
            .iter()
            .map(|g| g.2.as_str())
            .collect::<Vec<_>>()
            .join("\n")
            + "\n";
        sidecars::write_atomic(&out.transcript, &body)?;
        written.push(out.transcript.display().to_string());
        if out.srt.is_file() {
            sidecars::write_atomic(&out.srt, &tx::to_srt(&segs))?;
            written.push(out.srt.display().to_string());
        }
        if (out.dialog.is_file() || (any_label && out.srt.is_file())) && any_label {
            sidecars::write_atomic(
                &out.dialog,
                &tx::to_dialog(&segs, &labels, Some(&names_map)),
            )?;
            written.push(out.dialog.display().to_string());
        }
        if out.json.is_file() {
            let mut extra = Dict::new();
            if let Ok(t) = std::fs::read_to_string(&out.json)
                && let Ok(Py::Dict(d)) = pycompat::json_loads(&t)
            {
                for (k, v) in d.iter() {
                    let key = k.to_str();
                    if key != "file" && key != "segments" {
                        extra.insert(k.clone(), v.clone());
                    }
                }
            }
            let any_translation = rows.iter().any(|r| at(r, "translation").truthy());
            let translations: Option<Vec<String>> = any_translation.then(|| {
                rows.iter()
                    .map(|r| str_or_empty(at(r, "translation")))
                    .collect()
            });
            let mut nd = Dict::new();
            for (k, v) in &names {
                nd.insert(s(k.clone()), s(v.clone()));
            }
            set(&mut extra, "names", Py::Dict(nd));
            sidecars::write_atomic(
                &out.json,
                &tx::transcript_doc(
                    &src_text,
                    &segs,
                    &labels,
                    translations.as_deref(),
                    Some(&extra),
                ),
            )?;
            written.push(out.json.display().to_string());
        }
        Ok(())
    })();
    // a read-only folder: the catalogue still has the edit
    let _ = attempt;
    if !written.is_empty() {
        db::exec(
            st,
            "UPDATE results SET outputs_at = ? WHERE media_id = ?",
            &[Py::Float(clock::time()), int(media_id)],
        )?;
        db::commit(st)?;
    }
    Ok(written)
}

// --------------------------------------------------------------------------- voices

pub fn voices_overview(st: &Store) -> Result<Py> {
    let voices = st.voices()?;
    let unnamed = db::rows(
        st,
        &format!(
            "SELECT COUNT(*), COALESCE(SUM(seconds), 0) FROM speakers WHERE voice_id IS NULL AND media_id NOT IN {}",
            fusion_catalogue::MUSIC
        ),
        &[],
    )?
    .into_iter()
    .next()
    .unwrap_or_default();
    let n = unnamed.first().cloned().unwrap_or(int(0));
    let secs = unnamed.get(1).and_then(crate::py::number).unwrap_or(0.0);
    Ok(dict([
        (
            "voices",
            Py::List(voices.into_iter().map(Py::Dict).collect()),
        ),
        (
            "unnamed",
            dict([
                ("speakers", n),
                ("minutes", Py::Float(pycompat::round_float(secs / 60.0, 1))),
            ]),
        ),
    ]))
}

pub fn speakers_list(
    st: &Store,
    voice: Option<&str>,
    unnamed: bool,
    media_id: Option<i64>,
    limit: i64,
) -> Result<Vec<Dict>> {
    let mut where_: Vec<&str> = Vec::new();
    let mut args: Vec<Py> = Vec::new();
    if let Some(v) = voice.filter(|v| !v.is_empty()) {
        where_.push("v.name = ?");
        args.push(s(v));
    }
    if unnamed {
        where_.push("sp.voice_id IS NULL");
    }
    let music = crate::audioclass::not_music("sp.media_id");
    if let Some(m) = media_id {
        where_.push("sp.media_id = ?");
        args.push(int(m));
    } else {
        // music is left out (it has its own page)
        where_.push(&music);
    }
    args.push(int(limit));
    let sql = format!(
        "SELECT sp.id, sp.media_id, m.name AS file, m.path, m.dated, sp.label, sp.seconds, sp.turns, \
         v.name AS voice, COALESCE(v.auto, 0) AS auto FROM speakers sp JOIN media m ON m.id = sp.media_id \
         LEFT JOIN voices v ON v.id = sp.voice_id{} ORDER BY sp.seconds DESC LIMIT ?",
        if where_.is_empty() {
            String::new()
        } else {
            format!(" WHERE {}", where_.join(" AND "))
        }
    );
    db::all(st, &sql, &args)
}

/// numpy's `add.reduce` of float32 (pairwise, eight running sums): `np.linalg.norm(m, axis=1)`.
fn pairwise32(a: &[f32]) -> f32 {
    let n = a.len();
    if n < 8 {
        let mut res = 0.0f32;
        for x in a {
            res += x;
        }
        res
    } else if n <= 128 {
        let mut r = [0.0f32; 8];
        r.copy_from_slice(&a[..8]);
        let mut i = 8;
        while i < n - (n % 8) {
            for j in 0..8 {
                r[j] += a[i + j];
            }
            i += 8;
        }
        let mut res = ((r[0] + r[1]) + (r[2] + r[3])) + ((r[4] + r[5]) + (r[6] + r[7]));
        while i < n {
            res += a[i];
            i += 1;
        }
        res
    } else {
        let mut n2 = n / 2;
        n2 -= n2 % 8;
        pairwise32(&a[..n2]) + pairwise32(&a[n2..])
    }
}

/// Speakers that sound most like a speaker (or a voice's print), best first, with the similarity.
pub fn similar_speakers(
    st: &Store,
    speaker_id: Option<i64>,
    voice: Option<&str>,
    limit: usize,
) -> Result<Vec<Py>> {
    use fusion_catalogue::vec as v;
    let (rows, mat) = st.centroids()?;
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    let voice = voice.filter(|v| !v.is_empty());
    let q: Vec<f32> = if let Some(name) = voice {
        let Some(found) = st.voice(&s(name))? else {
            return Ok(Vec::new());
        };
        let c = at(&found, "centroid");
        if matches!(c, Py::None) {
            return Ok(Vec::new());
        }
        v::vec(c)?
    } else {
        let Some(k) = rows
            .iter()
            .position(|r| speaker_id.is_some_and(|id| i(at(r, "id")) == Some(id)))
        else {
            return Ok(Vec::new());
        };
        mat[k].clone()
    };
    let q = v::unit32(&q);
    let mut sims: Vec<f32> = Vec::with_capacity(mat.len());
    for row in &mat {
        let sq: Vec<f32> = row.iter().map(|x| x * x).collect();
        let norm = pairwise32(&sq).sqrt();
        let norm = if f64::from(norm) > 1e-9 {
            norm
        } else {
            1e-9f64 as f32
        };
        sims.push(v::dot32(row, &q)? / norm);
    }
    let mut order: Vec<usize> = (0..sims.len()).collect();
    order.sort_by(|&a, &b| {
        sims[b]
            .partial_cmp(&sims[a])
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let mut out = Vec::new();
    for k in order {
        let r = &rows[k];
        if speaker_id.is_some_and(|id| i(at(r, "id")) == Some(id))
            || voice.is_some_and(|name| *at(r, "voice") == s(name))
        {
            continue;
        }
        let mut d = r.clone();
        let path = at(r, "path").to_str();
        let file = Path::new(&path)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        set(&mut d, "file", s(file));
        set(
            &mut d,
            "similarity",
            Py::Float(pycompat::round_float(f64::from(sims[k]), 3)),
        );
        out.push(Py::Dict(d));
        if out.len() >= limit {
            break;
        }
    }
    Ok(out)
}

/// For unnamed speakers: the named voice each sounds most like (when it's close enough).
pub fn suggestions(st: &Store, min_sim: f64) -> Result<Dict> {
    use fusion_catalogue::vec as v;
    let (rows, mat) = st.centroids()?;
    let named: Vec<Dict> = st
        .voices()?
        .into_iter()
        .filter(|x| !at(x, "auto").truthy())
        .collect();
    let mut cents: Vec<(Py, Vec<f32>)> = Vec::new();
    for x in &named {
        if let Some(full) = st.voice(at(x, "name"))? {
            let c = at(&full, "centroid");
            if !matches!(c, Py::None) {
                cents.push((at(x, "name").clone(), v::unit32(&v::vec(c)?)));
            }
        }
    }
    let mut out = Dict::new();
    if cents.is_empty() || rows.is_empty() {
        return Ok(out);
    }
    for (k, r) in rows.iter().enumerate() {
        if at(r, "voice").truthy() {
            continue;
        }
        let c = v::unit32(&mat[k]);
        let mut best: Option<(&Py, f64)> = None;
        for (name, vec_) in &cents {
            let sim = f64::from(v::dot32(vec_, &c)?);
            if best.is_none_or(|(_, b)| sim > b) {
                best = Some((name, sim));
            }
        }
        if let Some((name, sim)) = best
            && sim >= min_sim
        {
            out.insert(
                at(r, "id").clone(),
                dict([
                    ("voice", name.clone()),
                    ("similarity", Py::Float(pycompat::round_float(sim, 3))),
                ]),
            );
        }
    }
    Ok(out)
}

// --------------------------------------------------------------------------- dashboard

pub fn dashboard(st: &Store) -> Result<Py> {
    let one = |sql: &str| -> Result<Vec<Py>> {
        Ok(db::rows(st, sql, &[])?
            .into_iter()
            .next()
            .unwrap_or_default())
    };
    let col = |r: &[Py], k: usize| r.get(k).cloned().unwrap_or(Py::None);
    let f = |p: Py| crate::py::number(&p).unwrap_or(0.0);
    // music is left out (it has its own page): only how many there are
    let music = fusion_catalogue::MUSIC;
    let music_only = fusion_catalogue::MUSIC_ONLY;
    let r1 = one(&format!(
        "SELECT COUNT(*), COALESCE(SUM(m.duration), 0) / 3600.0 FROM media m WHERE m.id NOT IN {music}"
    ))?;
    let r2 = one(&format!(
        "SELECT COUNT(*), COALESCE(SUM(m.duration), 0) / 3600.0 FROM media m JOIN results r \
         ON r.media_id = m.id WHERE r.kind = 'ok' AND m.id NOT IN {music}"
    ))?;
    let music_n = one(&format!(
        "SELECT COUNT(*) FROM media m WHERE m.id IN {music_only}"
    ))?;
    let seg_n = one(&format!(
        "SELECT COUNT(*) FROM segments WHERE media_id NOT IN {music}"
    ))?;
    let spk = one(&format!(
        "SELECT COUNT(*), COALESCE(SUM(voice_id IS NOT NULL), 0) FROM speakers WHERE media_id NOT IN {music}"
    ))?;
    let vo = one(
        "SELECT COALESCE(SUM(COALESCE(auto, 0) = 0), 0), COALESCE(SUM(auto = 1), 0) FROM voices",
    )?;
    let edited = one(&format!(
        "SELECT COUNT(*) FROM results WHERE edited IS NOT NULL AND media_id NOT IN {music}"
    ))?;
    let docs_n = one("SELECT COUNT(*) FROM ai_docs")?;
    let dicts = |v: Vec<Dict>| -> Vec<Py> { v.into_iter().map(Py::Dict).collect() };
    let by_kind = db::all(
        st,
        &format!(
            "SELECT COALESCE(r.kind, 'unprocessed') AS label, COUNT(*) AS files, \
             ROUND(COALESCE(SUM(m.duration), 0) / 3600.0, 2) AS hours FROM media m LEFT JOIN results r \
             ON r.media_id = m.id WHERE m.id NOT IN {music} GROUP BY 1 ORDER BY files DESC"
        ),
        &[],
    )?;
    let by_lang = db::all(
        st,
        &format!(
            "SELECT r.language AS label, COUNT(*) AS files, ROUND(SUM(m.duration) / 3600.0, 2) AS hours \
             FROM results r JOIN media m ON m.id = r.media_id WHERE r.kind = 'ok' AND r.language IS \
             NOT NULL AND m.id NOT IN {music} GROUP BY 1 ORDER BY hours DESC"
        ),
        &[],
    )?;
    let by_month = db::all(
        st,
        &format!(
            "SELECT strftime('%Y-%m', {DATE}, 'unixepoch', 'localtime') AS label, COUNT(*) AS files, \
             ROUND(COALESCE(SUM(m.duration), 0) / 3600.0, 2) AS hours FROM media m JOIN results r ON r.media_id = m.id \
             WHERE r.kind = 'ok' AND {DATE} IS NOT NULL AND m.id NOT IN {music} GROUP BY 1 ORDER BY 1 DESC LIMIT 36"
        ),
        &[],
    )?;
    let top_voices = db::all(
        st,
        &format!(
            "SELECT v.name AS label, COALESCE(v.auto, 0) AS auto, COUNT(DISTINCT sp.media_id) AS files, \
             ROUND(SUM(sp.seconds) / 60.0, 1) AS minutes FROM speakers sp JOIN voices v ON v.id = sp.voice_id \
             WHERE sp.media_id NOT IN {music} GROUP BY v.id ORDER BY minutes DESC LIMIT 15"
        ),
        &[],
    )?;
    let mut runs: Vec<Py> = Vec::new();
    for r in db::rows(
        st,
        "SELECT id, started, finished, summary FROM runs WHERE summary IS NOT NULL ORDER BY id DESC LIMIT 30",
        &[],
    )? {
        let summary = col(&r, 3);
        let sm = match &summary {
            Py::Str(t) => match pycompat::json_loads(t) {
                Ok(v) => v,
                Err(_) => continue,
            },
            other => {
                return Err(PyError::new(
                    "TypeError",
                    format!(
                        "the JSON object must be str, bytes or bytearray, not {}",
                        other.type_name()
                    ),
                ));
            }
        };
        let sm = if sm.truthy() {
            sm
        } else {
            Py::Dict(Dict::new())
        };
        let g = |k: &str| crate::py::get_attr(&sm, k).cloned();
        let n = |k: &str| -> Result<i64> {
            let v = g(k)?;
            if v.truthy() {
                crate::py::py_int(&v).map_err(py_err)
            } else {
                Ok(0)
            }
        };
        let reused = n("reused")?;
        let mut outcomes = dict([
            ("transcribed", int((n("ok")? - reused).max(0))),
            ("reused", int(reused)),
            ("skipped", int(n("skipped")?)),
            ("voices", int(n("voices")?)),
            ("deferred", int(n("deferred")?)),
            ("no_speech", int(n("no speech")? + n("english")?)),
            ("not_run", int(n("not_run")?)),
            ("failed", int(n("failed")?)),
        ]);
        // invalid source files (ADR-104): their own outcome, never a failure; only when a run had any
        let invalid = n(fusion_catalogue::invalid::KIND)?;
        if invalid > 0
            && let Py::Dict(o) = &mut outcomes
        {
            o.insert(s(fusion_catalogue::invalid::KIND), int(invalid));
        }
        runs.push(dict([
            ("id", col(&r, 0)),
            ("started", col(&r, 1)),
            ("finished", col(&r, 2)),
            ("seconds", g("seconds")?),
            ("files", g("files")?),
            ("ok", g("ok")?),
            ("failed", g("failed")?),
            ("audio_hours", g("audio_hours")?),
            ("x_realtime", g("x_realtime")?),
            ("gpu_busy_pct", g("gpu_busy_pct")?),
            ("outcomes", outcomes),
        ]));
    }
    let recent = db::all(
        st,
        &format!(
            "SELECT m.id, m.name, m.duration, r.kind, r.status, r.updated FROM results r JOIN media m \
             ON m.id = r.media_id WHERE m.id NOT IN {music} ORDER BY r.updated DESC LIMIT 12"
        ),
        &[],
    )?;
    let db_mb = match std::fs::metadata(&st.path) {
        Ok(md) => Py::Float(pycompat::round_float(md.len() as f64 / 1e6, 1)),
        Err(_) => int(0),
    };
    let totals = dict([
        ("files", col(&r1, 0)),
        ("hours", Py::Float(pycompat::round_float(f(col(&r1, 1)), 2))),
        ("transcribed", col(&r2, 0)),
        (
            "transcribed_hours",
            Py::Float(pycompat::round_float(f(col(&r2, 1)), 2)),
        ),
        ("segments", col(&seg_n, 0)),
        ("speakers", col(&spk, 0)),
        ("speakers_named", col(&spk, 1)),
        ("voices", col(&vo, 0)),
        ("unknown_voices", col(&vo, 1)),
        ("edited", col(&edited, 0)),
        ("ai_docs", col(&docs_n, 0)),
        ("music", col(&music_n, 0)),
        ("db_mb", db_mb),
    ]);
    let mut by_month = dicts(by_month);
    by_month.reverse();
    runs.reverse();
    let timings = st.timings(&int(0))?;
    Ok(dict([
        ("totals", totals),
        ("by_kind", Py::List(dicts(by_kind))),
        ("by_language", Py::List(dicts(by_lang))),
        ("by_month", Py::List(by_month)),
        ("top_voices", Py::List(dicts(top_voices))),
        ("runs", Py::List(runs)),
        ("timings", Py::Dict(timings)),
        ("recent", Py::List(dicts(recent))),
    ]))
}

// --------------------------------------------------------------------------- AI documents and chats

pub struct NewDoc<'a> {
    pub media_id: Option<i64>,
    pub kind: &'a str,
    pub title: &'a str,
    pub content: &'a str,
    pub workflow: &'a str,
    pub prompt: &'a str,
    pub model: &'a str,
    pub meta: Option<&'a Py>,
    pub collection_id: Option<i64>,
    pub voice: Option<&'a str>,
}

fn opt_int(v: Option<i64>) -> Py {
    v.map_or(Py::None, int)
}

fn meta_json(meta: Option<&Py>) -> String {
    match meta.filter(|m| m.truthy()) {
        Some(m) => db::dumps_u(m),
        None => "{}".into(),
    }
}

pub fn save_doc(st: &Store, d: &NewDoc<'_>) -> Result<i64> {
    let done = db::exec(
        st,
        "INSERT INTO ai_docs(media_id, kind, title, workflow, prompt, model, content, meta, created, collection_id, voice) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        &[
            opt_int(d.media_id),
            s(d.kind),
            s(d.title),
            s(d.workflow),
            s(d.prompt),
            s(d.model),
            s(d.content),
            s(meta_json(d.meta)),
            Py::Float(clock::time()),
            opt_int(d.collection_id),
            d.voice.map_or(Py::None, s),
        ],
    )?;
    db::commit(st)?;
    Ok(done.lastrowid)
}

pub fn docs(
    st: &Store,
    media_id: Option<i64>,
    kind: Option<&str>,
    limit: i64,
    collection_id: Option<i64>,
    voice: Option<&str>,
) -> Result<Vec<Dict>> {
    let mut where_: Vec<String> = Vec::new();
    let mut args: Vec<Py> = Vec::new();
    for (column, val) in [
        ("d.media_id", media_id.map(int)),
        ("d.collection_id", collection_id.map(int)),
        ("d.voice", voice.map(s)),
    ] {
        if let Some(v) = val {
            where_.push(format!("{column} = ?"));
            args.push(v);
        }
    }
    if let Some(k) = kind.filter(|k| !k.is_empty()) {
        where_.push("d.kind = ?".into());
        args.push(s(k));
    }
    args.push(int(limit));
    db::all(
        st,
        &format!(
            "SELECT d.id, d.media_id, m.name AS file, d.kind, d.title, d.workflow, d.model, d.created, \
             d.prompt, d.collection_id, d.voice, length(d.content) AS chars FROM ai_docs d \
             LEFT JOIN media m ON m.id = d.media_id{} ORDER BY d.created DESC LIMIT ?",
            if where_.is_empty() {
                String::new()
            } else {
                format!(" WHERE {}", where_.join(" AND "))
            }
        ),
        &args,
    )
}

pub fn doc(st: &Store, doc_id: i64) -> Result<Option<Dict>> {
    let Some(mut d) = db::one(
        st,
        "SELECT d.*, m.name AS file FROM ai_docs d LEFT JOIN media m ON m.id = d.media_id WHERE d.id = ?",
        &[int(doc_id)],
    )?
    else {
        return Ok(None);
    };
    if at(&d, "meta").truthy()
        && let Some(v) = db::loads(at(&d, "meta"))
    {
        set(&mut d, "meta", v);
    }
    Ok(Some(d))
}

pub fn delete_doc(st: &Store, doc_id: i64) -> Result<()> {
    // its words leave the search index
    db::exec(
        st,
        "UPDATE media SET extra_at = NULL WHERE id = (SELECT media_id FROM ai_docs WHERE id = ?)",
        &[int(doc_id)],
    )?;
    db::exec(st, "DELETE FROM ai_docs WHERE id = ?", &[int(doc_id)])?;
    db::commit(st)
}

pub fn new_chat(
    st: &Store,
    media_id: Option<i64>,
    title: &str,
    collection_id: Option<i64>,
) -> Result<i64> {
    let now = clock::time();
    let done = db::exec(
        st,
        "INSERT INTO chats(media_id, title, created, updated, collection_id) VALUES (?, ?, ?, ?, ?)",
        &[
            opt_int(media_id),
            s(title.chars().take(200).collect::<String>()),
            Py::Float(now),
            Py::Float(now),
            opt_int(collection_id),
        ],
    )?;
    db::commit(st)?;
    Ok(done.lastrowid)
}

pub fn chat_messages(st: &Store, chat_id: i64) -> Result<Vec<Dict>> {
    let mut rows = db::all(
        st,
        "SELECT role, content, meta, at FROM chat_messages WHERE chat_id = ? ORDER BY id",
        &[int(chat_id)],
    )?;
    for r in rows.iter_mut() {
        let meta = if at(r, "meta").truthy() {
            db::loads(at(r, "meta")).unwrap_or(Py::Dict(Dict::new()))
        } else {
            Py::Dict(Dict::new())
        };
        set(r, "meta", meta);
    }
    Ok(rows)
}

pub fn add_message(
    st: &Store,
    chat_id: i64,
    role: &str,
    content: &str,
    meta: Option<&Py>,
) -> Result<()> {
    let now = clock::time();
    db::exec(
        st,
        "INSERT INTO chat_messages(chat_id, role, content, meta, at) VALUES (?, ?, ?, ?, ?)",
        &[
            int(chat_id),
            s(role),
            s(content),
            s(meta_json(meta)),
            Py::Float(now),
        ],
    )?;
    db::exec(
        st,
        "UPDATE chats SET updated = ? WHERE id = ?",
        &[Py::Float(now), int(chat_id)],
    )?;
    db::commit(st)
}

pub fn chats(
    st: &Store,
    media_id: Option<i64>,
    limit: i64,
    collection_id: Option<i64>,
) -> Result<Vec<Dict>> {
    let cols = "SELECT c.*, (SELECT COUNT(*) FROM chat_messages x WHERE x.chat_id = c.id AND x.role = 'user') AS questions \
                FROM chats c";
    if let Some(cid) = collection_id {
        return db::all(
            st,
            &format!("{cols} WHERE c.collection_id = ? ORDER BY c.updated DESC LIMIT ?"),
            &[int(cid), int(limit)],
        );
    }
    match media_id {
        None => db::all(
            st,
            &format!(
                "{cols} WHERE c.media_id IS NULL AND c.collection_id IS NULL ORDER BY c.updated DESC LIMIT ?"
            ),
            &[int(limit)],
        ),
        Some(m) => db::all(
            st,
            &format!("{cols} WHERE c.media_id = ? ORDER BY c.updated DESC LIMIT ?"),
            &[int(m), int(limit)],
        ),
    }
}

// --------------------------------------------------------------------------- watched folders

pub fn watches(st: &Store) -> Result<Vec<Dict>> {
    let mut rows = db::all(st, "SELECT * FROM watches ORDER BY path", &[])?;
    for r in rows.iter_mut() {
        let options = if at(r, "options").truthy() {
            db::loads(at(r, "options")).unwrap_or(Py::Dict(Dict::new()))
        } else {
            Py::Dict(Dict::new())
        };
        set(r, "options", options);
    }
    Ok(rows)
}

/// `as_given`: a folder on another node (its path there, kept as typed).
pub fn add_watch(st: &Store, path: &str, options: Option<&Py>, as_given: bool) -> Result<i64> {
    let env = fusion_config::Env::process();
    let expanded = fusion_config::path::expanduser(path, &env);
    let remote = pycompat::re!(r"^[A-Za-z0-9_][A-Za-z0-9_. -]*:")
        .match_start(path)
        .is_some()
        && !Path::new(&expanded).is_dir()
        && pycompat::re!(r"^[A-Za-z]:[\\/]")
            .match_start(path)
            .is_none();
    // remote:path stays as it is
    let p = if remote || as_given {
        pycompat::strip(path).to_string()
    } else {
        fusion_config::path::resolve(&expanded)?
    };
    let options = match options.filter(|o| o.truthy()) {
        Some(o) => db::dumps(o),
        None => "{}".into(),
    };
    db::exec(
        st,
        "INSERT INTO watches(path, enabled, options, added) VALUES (?, 1, ?, ?) \
         ON CONFLICT(path) DO UPDATE SET enabled = 1, options = excluded.options",
        &[s(p.clone()), s(options), Py::Float(clock::time())],
    )?;
    db::commit(st)?;
    let row = db::one(st, "SELECT id FROM watches WHERE path = ?", &[s(p)])?;
    Ok(row.and_then(|r| i(at(&r, "id"))).unwrap_or(0))
}

pub fn set_watch(st: &Store, watch_id: i64, fields: &Dict) -> Result<()> {
    const ALLOWED: [&str; 7] = [
        "enabled",
        "options",
        "last_scan",
        "files",
        "queued",
        "done",
        "note",
    ];
    let mut sets: Vec<(String, Py)> = Vec::new();
    for (k, v) in fields.iter() {
        let k = k.to_str();
        if ALLOWED.contains(&k.as_str()) {
            let v = if k == "options" {
                s(db::dumps(v))
            } else {
                v.clone()
            };
            match sets.iter_mut().find(|(n, _)| *n == k) {
                Some(slot) => slot.1 = v,
                None => sets.push((k, v)),
            }
        }
    }
    if sets.is_empty() {
        return Ok(());
    }
    let cols = sets
        .iter()
        .map(|(k, _)| format!("{k} = ?"))
        .collect::<Vec<_>>()
        .join(", ");
    let mut args: Vec<Py> = sets.into_iter().map(|(_, v)| v).collect();
    args.push(int(watch_id));
    db::exec(
        st,
        &format!("UPDATE watches SET {cols} WHERE id = ?"),
        &args,
    )?;
    db::commit(st)
}

pub fn remove_watch(st: &Store, watch_id: i64) -> Result<()> {
    db::exec(st, "DELETE FROM watches WHERE id = ?", &[int(watch_id)])?;
    db::commit(st)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fts_words() {
        assert_eq!(fts_query("hina's party"), "\"hina\"* \"s\"* \"party\"*");
        assert_eq!(fts_query("  "), "\"\"");
        assert_eq!(fts_query("a OR b"), "a OR b");
    }

    #[test]
    fn view_buckets_sql() {
        let e = views_expr();
        assert!(e.starts_with("CASE WHEN (SELECT COUNT(*)"));
        assert!(e.contains("= 0 THEN 'not viewed yet'"));
        assert!(e.contains("BETWEEN 2 AND 5 THEN '2-5 views'"));
        assert!(e.ends_with(">= 21 THEN 'more than 20 views' END"));
    }

    #[test]
    fn marks_escaped() {
        assert_eq!(mark("a <b> \u{2}c\u{3}"), "a &lt;b&gt; <mark>c</mark>");
    }

    #[test]
    fn pairwise_as_numpy() {
        let v: Vec<f32> = (0..200).map(|k| (k as f32) * 0.1).collect();
        let seq: f32 = v.iter().sum();
        assert!((pairwise32(&v) - seq).abs() < 1e-2);
    }
}
