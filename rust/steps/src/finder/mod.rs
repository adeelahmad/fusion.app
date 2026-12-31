//! Search like Google's over everything the owner has (ADR-141): one ranked list of recordings, videos, pictures,
//! documents, web pages and email, with a tab for each kind and its count.
//!
//! - `GET /api/search/all?q=`: the results. The words are the search box's language (`fusion_reads::rules`): every
//!   operator works on every kind of file, and one that a kind can't have (who speaks in a PDF) holds for none of it.
//!   Tools narrow it (`when`, `from`, `to`, `type`, `person`, `folder`, `site`, `lang`, `collection`, `tag`,
//!   `filetype`, `min`, `max`), `exact=1` is the words as written, `tab=`, `sort=`, `page=` and `per=` pick what is
//!   shown, `by=words|meaning` leaves the other half out, `every=1` lists everything when nothing is asked.
//! - `GET /api/search/language`: the operators, tools, tabs and Advanced search fields; `GET /api/search/compose`:
//!   that form as a search; `GET /api/search/complete`: suggestions for the box.
//!
//! Words and meaning are ranked apart and put together by reciprocal rank fusion (what several lists agree on comes
//! first): their scores aren't one measure, and neither are a recording's and a document's. Meaning is only asked when
//! that costs nothing (a model on this computer) and something has been read by it.

pub mod complete;
pub mod files;
pub mod language;
pub mod plain;
mod show;
pub use show::type_of;
pub mod sources;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use fusion_catalogue::Store;
use fusion_config::{PyError, Result};
use fusion_reads::activity::Entry;
use fusion_reads::api::{Api, Reply, Request};
use fusion_reads::catalog::{self, Query};
use fusion_reads::py::{dict, get, get_or_none, has, list, number, s};
use fusion_reads::rag::{self, Embedder};
use fusion_reads::rag_media::{self, Kind};
use fusion_reads::rules::{self as rl, RuleError};
use fusion_reads::{db, rag_texts};
use fusion_resources::model::py_of_json;
use pycompat::Py;
use serde_json::{Value, json};

/// What rank a list's first result counts as: the constant reciprocal rank fusion was published with.
const FUSION: f64 = 60.0;
/// A list found by meaning counts for this much of a list found by words: the owner's own words come first.
const MEANING: f64 = 0.5;
/// And one found by some of the words, when no file has them all, for this much.
const SOME: f64 = 0.7;
/// Of those, only files that match at least this much as well as the best one.
const NEARLY: f64 = 0.5;
/// A question that fewer files than this hold every word of is looked for by some of them too.
const FEW: usize = 10;
/// How much closer the best passage may be than the last one shown (its score times this).
const NEAR_ENOUGH: f64 = 0.85;
/// The most files each kind of meaning adds.
const BY_MEANING: usize = 20;

/// Orders by what a file is: (name, column, largest first).
const BY: [(&str, &str, bool); 5] = [
    ("largest", "size", true),
    ("smallest", "size", false),
    ("longest", "duration", true),
    ("shortest", "duration", false),
    ("name", "name", false),
];

/// One file found, whichever half of the catalogue it's in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Doc {
    Recording(i64),
    File(i64),
}

impl Doc {
    /// `m5` or `x12`.
    pub fn name(self) -> String {
        match self {
            Doc::Recording(i) => format!("m{i}"),
            Doc::File(i) => format!("x{i}"),
        }
    }

    pub fn parse(text: &str) -> Option<Doc> {
        let t = text.trim();
        let id = |t: &str| t.parse::<i64>().ok().filter(|i| *i > 0);
        match t.strip_prefix('x') {
            Some(n) => id(n).map(Doc::File),
            None => id(t.strip_prefix('m').unwrap_or(t)).map(Doc::Recording),
        }
    }
}

/// What the results were narrowed to beside the words. Empty: everything.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Tools {
    pub when: String,
    pub from: String,
    pub to: String,
    pub kind: String,
    pub filetype: String,
    pub person: String,
    pub folder: String,
    pub site: String,
    pub lang: String,
    pub collection: String,
    pub tag: String,
    pub min: String,
    pub max: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Ask {
    pub q: String,
    pub tab: String,
    pub tools: Tools,
    /// The words as written: no other spellings, no word cut short, nothing by meaning.
    pub exact: bool,
    pub words: bool,
    pub meaning: bool,
    /// "big videos from last month" read as what it asks for ([`plain`]), not as five words.
    pub plain: bool,
    /// Plain words behind these operators ([`plain`] put them there): when no file has every word, some of them do.
    pub loose: bool,
    /// relevance (''), newest, oldest, added (what came in last, first), or one of [`BY`].
    pub sort: String,
    /// With nothing asked, everything (a library to look through), not nothing.
    pub every: bool,
    pub page: usize,
    pub per: usize,
}

impl Ask {
    pub fn new(q: &str) -> Ask {
        Ask {
            q: q.trim().to_string(),
            tab: "all".into(),
            words: true,
            meaning: true,
            page: 1,
            per: 10,
            ..Ask::default()
        }
    }

    pub fn of(req: &Request) -> Result<Ask> {
        let q = |k: &str| req.q(k).unwrap_or_default().trim().to_string();
        let tab = match q("tab") {
            t if t.is_empty() => "all".to_string(),
            t if language::TABS.iter().any(|(id, _)| *id == t) => t,
            t => {
                return Err(bad(format!(
                    "there's no tab {t}: pick from {}",
                    language::TABS.map(|(id, _)| id).join(", ")
                )));
            }
        };
        let sort = match q("sort").as_str() {
            "" | "relevance" => String::new(),
            t @ ("newest" | "oldest" | "added") => t.to_string(),
            t if BY.iter().any(|b| b.0 == t) => t.to_string(),
            t => {
                return Err(bad(format!(
                    "sort can't be {t}: pick relevance, newest, oldest, added, {}",
                    BY.map(|b| b.0).join(", ")
                )));
            }
        };
        let by = q("by");
        if !matches!(by.as_str(), "" | "both" | "words" | "meaning") {
            return Err(bad(format!(
                "by can't be {by}: pick words, meaning or both"
            )));
        }
        let first = |a: String, b: String| if a.is_empty() { b } else { a };
        Ok(Ask {
            q: q("q"),
            tab,
            tools: Tools {
                when: q("when"),
                from: q("from"),
                to: q("to"),
                kind: q("type"),
                filetype: q("filetype"),
                person: q("person"),
                folder: q("folder"),
                site: q("site"),
                lang: q("lang"),
                collection: first(q("collection"), q("in")),
                tag: q("tag"),
                min: q("min"),
                max: q("max"),
            },
            exact: matches!(q("exact").as_str(), "1" | "true"),
            words: by != "meaning",
            meaning: by != "words",
            plain: q("plain") != "0",
            loose: false,
            sort,
            every: matches!(q("every").as_str(), "1" | "true"),
            page: req.int_query("page", 1)?.clamp(1, 1000) as usize,
            per: req.int_query("per", 10)?.clamp(1, 100) as usize,
        })
    }
}

/// Files as results show them, with no search behind it.
pub fn cards(st: &Arc<Store>, page: &[Doc]) -> Result<Vec<Value>> {
    // (a catalogue that never had a file beside recordings has no tables for them yet)
    fusion_resources::schema::ensure(st)?;
    show::results(
        st,
        None,
        &[],
        page,
        &HashMap::new(),
        &HashSet::new(),
        &mut Vec::new(),
    )
}

fn bad(m: impl Into<String>) -> PyError {
    PyError::new("ValueError", m.into())
}

fn cond(field: &str, op: &str, value: impl Into<String>) -> Py {
    dict([("field", s(field)), ("op", s(op)), ("value", s(value))])
}

fn all_of(mut nodes: Vec<Py>) -> Py {
    nodes.retain(Py::truthy);
    if nodes.len() == 1 {
        nodes.remove(0)
    } else {
        dict([("all", list(nodes))])
    }
}

/// `{key, label, value}` of a tool in use, and its condition.
struct Narrowed {
    key: &'static str,
    label: String,
    rule: Py,
}

impl Tools {
    fn narrowed(&self) -> Result<Vec<Narrowed>> {
        let mut out = Vec::new();
        let mut add =
            |key: &'static str, label: String, rule: Py| out.push(Narrowed { key, label, rule });
        if !self.when.is_empty() && self.when != "custom" {
            let (_, label, age) = language::WHEN
                .iter()
                .find(|(id, ..)| *id == self.when)
                .ok_or_else(|| {
                    bad(format!(
                        "when can't be {}: pick {}",
                        self.when,
                        language::WHEN.map(|(id, ..)| id).join(", ")
                    ))
                })?;
            add("when", (*label).into(), cond("date", "within", *age));
        }
        if !self.from.is_empty() {
            add(
                "from",
                format!("Since {}", self.from),
                cond("date", "after", &self.from),
            );
        }
        if !self.to.is_empty() {
            add(
                "to",
                format!("Until {}", self.to),
                cond("date", "until", &self.to),
            );
        }
        if !self.kind.is_empty() {
            let kind = rl::file_type(&self.kind).ok_or_else(|| {
                bad(format!(
                    "type can't be {}: pick recording, video, picture, document, page or email",
                    self.kind
                ))
            })?;
            add("type", format!("Kind: {kind}"), cond(rl::TYPE, "is", kind));
        }
        for (key, label, value, field, op) in [
            ("person", "Person", &self.person, rl::PERSON, "is"),
            ("filetype", "File type", &self.filetype, "format", "is"),
            ("folder", "Folder", &self.folder, "folder", "contains"),
            ("site", "Site", &self.site, rl::SITE, "is"),
            ("lang", "Language", &self.lang, "language", "is"),
            (
                "collection",
                "Collection",
                &self.collection,
                "collection",
                "is",
            ),
            ("tag", "Tag", &self.tag, rl::TAG, "is"),
        ] {
            if !value.is_empty() {
                add(key, format!("{label}: {value}"), cond(field, op, value));
            }
        }
        for (key, value, op, how) in [
            ("min", &self.min, ">=", "At least"),
            ("max", &self.max, "<=", "At most"),
        ] {
            if value.is_empty() {
                continue;
            }
            let n: f64 = value
                .parse()
                .map_err(|_| bad(format!("{key} is a number of minutes, not {value}")))?;
            add(
                key,
                format!("{how} {n} minute{}", if n == 1.0 { "" } else { "s" }),
                cond("duration", op, format!("{n}m")),
            );
        }
        Ok(out)
    }
}

/// A rule with some of its conditions changed (`f` gives the new one, None: as it is).
fn changed(n: &Py, f: &mut dyn FnMut(&Py) -> Result<Option<Py>>) -> Result<Py> {
    let Py::Dict(d) = n else {
        return Ok(n.clone());
    };
    if has(n, "field") {
        return Ok(f(n)?.unwrap_or_else(|| n.clone()));
    }
    let mut out = Py::Dict(d.clone());
    for k in ["all", "any"] {
        if let Some(Py::List(items)) = get(n, k) {
            let kids = items
                .iter()
                .map(|x| changed(x, f))
                .collect::<Result<Vec<_>>>()?;
            fusion_reads::py::set(&mut out, k, list(kids));
        }
    }
    if let Some(inner) = get(n, "not") {
        let inner = changed(inner, f)?;
        fusion_reads::py::set(&mut out, "not", inner);
    }
    Ok(out)
}

fn is_words(n: &Py) -> bool {
    matches!(
        get_or_none(n, "field").to_str().as_str(),
        "search" | "around" | "transcript" | "said" | "translation"
    )
}

/// What a rule asks beside its words (None: nothing): what a file found by meaning must hold too. Words left out
/// (`-draft`) stay.
fn beside_the_words(n: &Py) -> Option<Py> {
    if has(n, "field") {
        return (!is_words(n)).then(|| n.clone());
    }
    if let Some(Py::List(kids)) = get(n, "all") {
        let kept: Vec<Py> = kids.iter().filter_map(beside_the_words).collect();
        return (!kept.is_empty()).then(|| all_of(kept));
    }
    if let Some(Py::List(kids)) = get(n, "any") {
        let kept: Option<Vec<Py>> = kids.iter().map(beside_the_words).collect();
        return kept.map(|k| dict([("any", list(k))]));
    }
    n.truthy().then(|| n.clone())
}

/// The rule with any of its words enough, not every one; what's beside them must still hold.
fn some_of(r: &Read) -> Py {
    let words = r
        .words
        .iter()
        .map(|w| cond("search", "contains", w.as_str()));
    let mut nodes = vec![dict([("any", list(words.collect::<Vec<_>>()))])];
    nodes.extend(beside_the_words(&r.rule));
    all_of(nodes)
}

fn mentions(n: &Py, field: &str) -> bool {
    let kids = ["all", "any"]
        .iter()
        .filter_map(|k| get(n, k))
        .filter_map(|v| match v {
            Py::List(l) => Some(l),
            _ => None,
        })
        .flatten()
        .any(|k| mentions(k, field));
    kids || get(n, "not").is_some_and(|x| mentions(x, field))
        || *get_or_none(n, "field") == s(field)
}

/// A rule the way recordings can answer it: the owner's tags, a person's face, a language by any of its names, and
/// words read in a video's pictures (signs, slides, captions) count too.
fn recordings_rule(st: &Store, fts: bool, rule: &Py) -> Result<Py> {
    let tables = files::tables(st)?;
    let people = files::people_sql(&tables);
    let fields: Vec<String> = db::all(st, "SELECT name FROM fields", &[])?
        .iter()
        .map(|r| db::at(r, "name").to_str().to_lowercase())
        .collect();
    let among = |sql: &str, arg: Py| -> Result<Py> {
        let ids: Vec<i64> = db::rows(
            st,
            &format!(
                "SELECT DISTINCT media_id FROM resources WHERE media_id IS NOT NULL AND id IN ({sql})"
            ),
            &[arg],
        )?
        .iter()
        .filter_map(|r| r.first().and_then(db::i))
        .collect();
        Ok(dict([
            ("field", s("among")),
            ("op", s("is")),
            ("value", list(db::ints(&ids))),
        ]))
    };
    let either = |a: Py, b: Py| {
        if get_or_none(&b, "value").truthy() {
            dict([("any", list(vec![a, b]))])
        } else {
            a
        }
    };
    let seen = "SELECT t.resource_id FROM resource_fts JOIN resource_text t ON t.id = resource_fts.rowid WHERE \
                resource_fts MATCH ?";
    let widened = changed(rule, &mut |n| {
        let field = get_or_none(n, "field").to_str();
        let value = get_or_none(n, "value");
        Ok(Some(match field.as_str() {
            f if f == rl::TAG => either(
                rl::for_recordings(n),
                among(files::TAGGED, s(value.to_str().to_lowercase()))?,
            ),
            f if f == rl::PERSON && !people.is_empty() => either(
                rl::for_recordings(n),
                among(
                    &format!(
                        "SELECT w.rid FROM ({people}) w JOIN voices v ON v.id = w.vid WHERE v.name = ? COLLATE NOCASE"
                    ),
                    value.clone(),
                )?,
            ),
            "language" => {
                let said = value.to_str();
                let mut names = fusion_resources::language::recording_labels(
                    st,
                    &fusion_reads::lang::tag(&said).unwrap_or_else(|| said.clone()),
                )?;
                if !names.iter().any(|n| n.eq_ignore_ascii_case(&said)) {
                    names.push(said);
                }
                dict([(
                    "any",
                    list(
                        names
                            .into_iter()
                            .map(|l| cond("language", "is", l))
                            .collect(),
                    ),
                )])
            }
            "search" if fts => {
                let any = get_or_none(n, "op").to_str() == "has any";
                let parts = rl::terms(value)
                    .map_err(fusion_reads::collect::rule_error)?
                    .into_iter()
                    .map(|(t, phrase)| {
                        let word = if phrase {
                            format!("\"{t}\"")
                        } else {
                            t.clone()
                        };
                        Ok(either(
                            cond("search", "has", word),
                            among(seen, s(rl::fts_either(&t, phrase)))?,
                        ))
                    })
                    .collect::<Result<Vec<_>>>()?;
                if parts.is_empty() {
                    return Ok(None);
                }
                dict([(if any { "any" } else { "all" }, list(parts))])
            }
            // a property only files have: no recording has it (its value isn't searched as words)
            f if f
                .to_lowercase()
                .strip_prefix("field.")
                .is_some_and(|k| !fields.iter().any(|n| n == k)) =>
            {
                dict([("any", list(vec![]))])
            }
            _ => return Ok(None),
        }))
    })?;
    Ok(rl::for_recordings(&widened))
}

/// What a search comes to before it's ranked.
struct Read {
    /// The words and operators and the tools, as one rule (None: everything).
    rule: Py,
    /// What ranks and marks.
    words: Vec<String>,
    /// Plain words, as typed: no operator.
    plain: bool,
    narrowed: Vec<Narrowed>,
    warning: String,
    /// Words too common to look for, left out.
    dropped: Vec<String>,
}

fn read(st: &Store, a: &Ask) -> Result<Read> {
    let narrowed = a.tools.narrowed()?;
    let tools = || narrowed.iter().map(|n| n.rule.clone()).collect::<Vec<_>>();
    let mut dropped = Vec::new();
    let mut q = a.q.clone();
    let plain = !rl::has_operators(&q);
    if plain && !a.exact {
        let words: Vec<String> = pycompat::split_words(&q)
            .into_iter()
            .map(str::to_string)
            .collect();
        let kept = fusion_reads::stopwords::drop_from_query(&words);
        dropped = words.into_iter().filter(|w| !kept.contains(w)).collect();
        q = kept.join(" ");
    }
    let (mut rule, mut words) = rl::parse_search(&q);
    let mut warning = String::new();
    if !rl::custom_fields_in(&rule).is_empty() {
        let mut known: Vec<String> = db::all(st, "SELECT name FROM fields", &[])?
            .iter()
            .map(|r| db::at(r, "name").to_str())
            .collect();
        // and the properties given to files
        let given = fusion_resources::metadata::properties(st, "", 1000)?;
        known.extend(
            given["properties"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|p| p["key"].as_str().map(str::to_string)),
        );
        let (known_only, mut missing) = rl::replace_unknown_fields(&rule, &known);
        if !missing.is_empty() {
            rule = known_only;
            words = rl::positive_words(&rule);
            missing.sort();
            missing.dedup();
            warning = format!(
                "There's no field called {}, so those are searched as words.",
                missing.join(", ")
            );
        }
    }
    if a.exact {
        let as_written = |t: &str| -> Result<String> {
            Ok(rl::terms(&s(t))
                .map_err(fusion_reads::collect::rule_error)?
                .iter()
                .map(|(t, _)| format!("\"{t}\""))
                .collect::<Vec<_>>()
                .join(" "))
        };
        rule = changed(&rule, &mut |n| {
            if !is_words(n) {
                return Ok(None);
            }
            let mut out = n.clone();
            let v = as_written(&get_or_none(n, "value").to_str())?;
            fusion_reads::py::set(&mut out, "value", s(v));
            Ok(Some(out))
        })?;
        words = words.iter().map(|w| as_written(w)).collect::<Result<_>>()?;
    }
    let whole = |rule: Py| {
        let mut nodes = vec![rule];
        nodes.extend(tools());
        all_of(nodes)
    };
    let compiles = |rule: &Py| -> std::result::Result<(), RuleError> {
        rl::compile_rule(&rl::for_recordings(rule), st.fts(), None, None).map(|_| ())
    };
    // a value that can't be read: in a tool it's said, in the words they're searched as words
    compiles(&whole(Py::None)).map_err(|e| bad(e.message))?;
    let mut full = whole(rule);
    if let Err(e) = compiles(&full) {
        warning = format!("{}, so the words were searched for instead.", e.message);
        let plain: Vec<String> = rl::typed(&a.q)
            .into_iter()
            .map(|t| t.field.map_or(t.text, |(_, _, value)| value))
            .collect();
        let (rule, w) = rl::parse_search(&rl::plain_words(&plain.join(" ")));
        words = w;
        full = whole(rule);
    }
    Ok(Read {
        rule: full,
        words,
        plain,
        narrowed,
        warning,
        dropped,
    })
}

/// What is known of a file before its page is read.
#[derive(Debug, Clone, Default)]
struct Known {
    tab: &'static str,
    /// When it was made; one that doesn't say goes by when it was added.
    dated: Option<f64>,
    named: String,
}

fn tab_of(kind: &str) -> &'static str {
    match kind {
        "audio" => "recordings",
        "video" => "videos",
        "image" | "sequence" => "pictures",
        "email" | "mailbox" => "email",
        _ => "documents",
    }
}

/// Where in a file meaning found it.
#[derive(Debug, Clone, Default)]
pub(crate) struct Moment {
    pub text: String,
    pub t0: Option<f64>,
    pub page: Option<i64>,
    pub key: String,
}

/// Lists of files, best first, with where each was found and how much the list counts.
type Lists = Vec<(Vec<(Doc, Moment)>, f64)>;

#[derive(Default)]
struct Found {
    known: HashMap<Doc, Known>,
    score: HashMap<Doc, f64>,
    by_words: HashSet<Doc>,
    moments: HashMap<Doc, Moment>,
}

impl Found {
    fn list(&mut self, docs: impl IntoIterator<Item = Doc>, weight: f64) {
        for (rank, d) in docs.into_iter().enumerate() {
            *self.score.entry(d).or_default() += weight / (FUSION + 1.0 + rank as f64);
        }
    }
}

fn found_recordings(st: &Arc<Store>, a: &Ask, r: &Read) -> Result<(Vec<catalog::Match>, Query)> {
    let mut q = Query::new(
        &a.q,
        catalog::Ask {
            // (an order of BY is made once everything is found)
            sort: if BY.iter().any(|b| b.0 == a.sort) {
                "newest".into()
            } else {
                a.sort.clone()
            },
            exact: a.exact,
            ..catalog::Ask::default()
        },
    );
    q.rule = Some(recordings_rule(st, fts_here(st)?, &r.rule)?);
    q.boolean = true;
    q.words.clone_from(&r.words);
    q.match_ = if r.words.is_empty() {
        String::new()
    } else {
        rl::search_fts(&r.words)
    };
    q.whole = a.every && r.words.is_empty();
    if a.sort.is_empty() {
        q.sort = if r.words.is_empty() {
            "newest"
        } else {
            "relevance"
        }
        .into();
    }
    // (a path as typed counts as a match by itself: only when nothing else narrows the search)
    if !r.plain || !r.narrowed.is_empty() || r.words.is_empty() {
        q.path_like = String::new();
    }
    Ok((catalog::matching(st, &mut q)?, q))
}

fn fts_here(st: &Store) -> Result<bool> {
    Ok(fusion_resources::schema::here(st)?.fts)
}

/// A file that isn't a recording: (id, kind, dated, its name and title).
type FileRow = (i64, String, Option<f64>, String);

fn found_files(st: &Store, a: &Ask, r: &Read, rule: &Py) -> Result<Vec<FileRow>> {
    if !a.tools.collection.is_empty() || a.q.contains("in:") || a.q.contains("collection:") {
        // (what a collection's rules pick, brought up to date before it's asked what's in it)
        for cid in fusion_reads::shelf::with_rule_files(st)? {
            crate::shelf::pick_files(st, cid)?;
        }
    }
    let mut f = files::Files::new(st)?;
    let sql = f.node(rule).map_err(fusion_reads::collect::rule_error)?;
    let order = if a.sort == "oldest" { "ASC" } else { "DESC" };
    let mut rows: Vec<FileRow> = db::all(
        st,
        &format!(
            "SELECT r.id, r.kind, COALESCE(r.dated, r.first_seen) AS dated, r.name, r.title {} AND {sql} \
             ORDER BY COALESCE(r.dated, r.first_seen) {order}, r.id DESC",
            files::FROM
        ),
        &f.args,
    )?
    .iter()
    .filter_map(|row| {
        let text = |k: &str| fusion_reads::py::str_or_empty(db::at(row, k));
        Some((
            db::i(db::at(row, "id"))?,
            text("kind"),
            number(db::at(row, "dated")),
            format!("{} {}", text("title"), text("name")).to_lowercase(),
        ))
    })
    .collect();
    if !a.sort.is_empty() || r.words.is_empty() || !fts_here(st)? {
        return Ok(rows);
    }
    let best = telling(st, &r.words)?;
    // (the date's order stays among equals: a stable sort)
    let score = |id: &i64| best.get(id).copied().unwrap_or(0.0);
    rows.sort_by(|x, y| score(&x.0).total_cmp(&score(&y.0)));
    Ok(rows)
}

/// How well each file's text matches the words, the rare ones counting most (lower is better, as SQLite ranks).
fn telling(st: &Store, words: &[String]) -> Result<HashMap<i64, f64>> {
    let mut best: HashMap<i64, f64> = HashMap::new();
    for row in db::rows(
        st,
        "SELECT t.resource_id, resource_fts.rank FROM resource_fts JOIN resource_text t ON t.id = resource_fts.rowid \
         WHERE resource_fts MATCH ?",
        &[s(rl::search_fts(words))],
    )? {
        if let (Some(id), Some(score)) = (row.first().and_then(db::i), row.get(1).and_then(number))
        {
            let b = best.entry(id).or_insert(score);
            *b = b.min(score);
        }
    }
    Ok(best)
}

/// What meaning adds, and why it doesn't when it doesn't.
struct ByMeaning {
    state: &'static str,
    problem: String,
    /// The passages found are only the closest there is: none is close enough to be surely about the words.
    closest: bool,
}

struct Reach {
    recordings: Option<Vec<i64>>,
    files: Option<HashSet<i64>>,
}

/// The files that hold what the search asks beside its words (None: all of them).
fn reach(st: &Arc<Store>, a: &Ask, r: &Read) -> Result<Reach> {
    let Some(rule) = beside_the_words(&r.rule) else {
        return Ok(Reach {
            recordings: None,
            files: None,
        });
    };
    let only = Read {
        rule: rule.clone(),
        words: Vec::new(),
        plain: false,
        narrowed: Vec::new(),
        warning: String::new(),
        dropped: Vec::new(),
    };
    let unsorted = Ask {
        sort: String::new(),
        ..a.clone()
    };
    let (recordings, _) = found_recordings(st, &unsorted, &only)?;
    let recordings: Vec<i64> = recordings.iter().map(|m| m.id).collect();
    let mut ids: HashSet<i64> = found_files(st, &unsorted, &only, &rule)?
        .iter()
        .map(|f| f.0)
        .collect();
    ids.extend(
        db::rows(
            st,
            "SELECT id FROM resources WHERE media_id IN (SELECT value FROM json_each(?))",
            &[s(db::ids_json(&recordings))],
        )?
        .iter()
        .filter_map(|r| r.first().and_then(db::i)),
    );
    Ok(Reach {
        recordings: Some(recordings),
        files: Some(ids),
    })
}

/// Keep what is close (`far` or more) and nearly as close as the closest, once for each file. `best`: how close the closest of all is, when these
/// are only some of them (else the only email would do for any words).
fn close(hits: Vec<(Doc, f64, Moment)>, best: f64, far: f64) -> Vec<(Doc, Moment)> {
    let best = hits.first().map_or(best, |h| h.1.max(best));
    let mut seen = HashSet::new();
    hits.into_iter()
        .filter(|h| h.1 > 0.0 && h.1 >= far && h.1 >= best * NEAR_ENOUGH)
        .filter(|h| seen.insert(h.0))
        .take(BY_MEANING)
        .map(|(d, _, m)| (d, m))
        .collect()
}

fn by_meaning(api: &Api, st: &Arc<Store>, a: &Ask, r: &Read, out: &mut Lists) -> Result<ByMeaning> {
    let state = |state| {
        Ok(ByMeaning {
            state,
            problem: String::new(),
            closest: false,
        })
    };
    let asked = r.words.join(" ");
    if !a.meaning {
        return state("off");
    }
    if a.exact || asked.trim().is_empty() || asked.contains('"') || mentions(&r.rule, "around") {
        // words asked for as written: a passage that means the same isn't what was asked
        return state("not_asked");
    }
    let home = fusion_reads::api::home(api);
    let cfg = api.cfg()?;
    let emb = Embedder::new(&cfg, &home)?;
    let media = rag_media::model_for(&emb.id);
    let texts = rag_texts::free(&emb.id)
        && (rag::has_vectors(&home, &emb.id, None)
            || !rag_texts::indexed(&home, &emb.id)?.is_empty());
    let pictures =
        rag_texts::free(&media) && rag_media::counts(&home, &media)?.values().any(|n| *n > 0);
    if !texts && !pictures {
        return state(if rag_texts::free(&emb.id) {
            "not_indexed"
        } else {
            "costs"
        });
    }
    // the words as typed when they're plain ("how much was the rent"): a sentence means more than its words
    let text = [if r.plain { a.q.clone() } else { asked }];
    let first = |v: Vec<Vec<f32>>| v.into_iter().next().unwrap_or_default();
    let reach = reach(st, a, r)?;
    let doc = |resource: i64, media: Option<i64>| media.map_or(Doc::File(resource), Doc::Recording);
    let enough = rag::close_enough(&emb.id);
    let mut nearest = 0.0_f64;
    let mut as_text = Vec::new();
    if texts {
        as_text = first(emb.embed_query(&text)?);
        let narrowed = reach.files.is_some();
        let best = if narrowed {
            let all = rag_texts::search_vec(st, &home, &emb.id, &as_text, None, 1, 1)?;
            all.first().map_or(0.0, |h| h.score)
        } else {
            0.0
        };
        let hits = rag_texts::search_vec(
            st,
            &home,
            &emb.id,
            &as_text,
            reach.files.as_ref(),
            BY_MEANING * 2,
            1,
        )?;
        nearest = nearest.max(hits.first().map_or(0.0, |h| h.score));
        out.push((
            close(
                hits.into_iter()
                    .map(|h| {
                        (
                            doc(h.resource_id, h.media_id),
                            h.score,
                            Moment {
                                text: h.text,
                                t0: h.t0,
                                page: h.page,
                                key: String::new(),
                            },
                        )
                    })
                    .collect(),
                best,
                enough.any,
            ),
            MEANING,
        ));
        let best = if narrowed {
            match rag::search_vec(st, None, &home, &emb.id, &as_text, 1, 1)? {
                Py::List(l) => l
                    .first()
                    .and_then(|h| number(get_or_none(h, "score")))
                    .unwrap_or(0.0),
                _ => 0.0,
            }
        } else {
            0.0
        };
        // (more ids than SQLite binds at once: found among all of them, then kept)
        let few = reach.recordings.as_ref().filter(|r| r.len() < 30_000);
        let found = rag::search_vec(
            st,
            few.map(Vec::as_slice),
            &home,
            &emb.id,
            &as_text,
            BY_MEANING * 2,
            1,
        )?;
        let Py::List(found) = found else {
            return state("used");
        };
        let allowed: Option<HashSet<i64>> = reach.recordings.map(|r| r.into_iter().collect());
        let hits: Vec<(Doc, f64, Moment)> = found
            .iter()
            .filter_map(|h| {
                let id = db::i(get_or_none(h, "media_id"))?;
                allowed.as_ref().is_none_or(|o| o.contains(&id)).then(|| {
                    (
                        Doc::Recording(id),
                        number(get_or_none(h, "score")).unwrap_or(0.0),
                        Moment {
                            text: fusion_reads::py::str_or_empty(get_or_none(h, "text")),
                            t0: number(get_or_none(h, "t0")),
                            ..Moment::default()
                        },
                    )
                })
            })
            .collect();
        nearest = nearest.max(hits.first().map_or(0.0, |h| h.1));
        out.push((close(hits, best, enough.any), MEANING));
    }
    if pictures {
        let v = if media == emb.id && !as_text.is_empty() {
            as_text
        } else {
            first(emb.of_index(&media).embed_query(&text)?)
        };
        for kind in Kind::ALL {
            let best = if reach.files.is_some() {
                rag_media::search(st, &home, &media, &v, kind, None, 1, 1)?
                    .first()
                    .map_or(0.0, |h| h.score)
            } else {
                0.0
            };
            let hits = rag_media::search(
                st,
                &home,
                &media,
                &v,
                kind,
                reach.files.as_ref(),
                BY_MEANING,
                1,
            )?;
            let hits = hits
                .into_iter()
                .map(|h| {
                    (
                        doc(h.resource_id, h.media_id),
                        h.score,
                        Moment {
                            text: String::new(),
                            t0: h.t0,
                            page: None,
                            key: h.key,
                        },
                    )
                })
                .collect();
            out.push((close(hits, best, 0.0), MEANING * 0.7));
        }
    }
    Ok(ByMeaning {
        state: "used",
        problem: String::new(),
        closest: nearest >= enough.any && nearest < enough.sure,
    })
}

/// What's known of files found by meaning alone.
fn know(st: &Store, docs: &[Doc], known: &mut HashMap<Doc, Known>) -> Result<()> {
    let ids = |f: fn(Doc) -> Option<i64>| -> Vec<i64> {
        docs.iter()
            .filter(|d| !known.contains_key(d))
            .filter_map(|d| f(*d))
            .collect()
    };
    let recordings = ids(|d| matches!(d, Doc::Recording(_)).then(|| d.id()));
    let files = ids(|d| matches!(d, Doc::File(_)).then(|| d.id()));
    for (sql, ids, recording) in [
        (
            "SELECT id, CASE WHEN has_video = 1 THEN 'video' ELSE 'audio' END AS kind, dated, title, name FROM media \
             WHERE id IN (SELECT value FROM json_each(?))",
            recordings,
            true,
        ),
        (
            "SELECT id, kind, COALESCE(dated, first_seen) AS dated, title, name FROM resources WHERE state = 'ok' AND id IN (SELECT value FROM \
             json_each(?))",
            files,
            false,
        ),
    ] {
        if ids.is_empty() {
            continue;
        }
        for r in db::all(st, sql, &[s(db::ids_json(&ids))])? {
            let text = |k: &str| fusion_reads::py::str_or_empty(db::at(&r, k));
            let Some(id) = db::i(db::at(&r, "id")) else {
                continue;
            };
            known.insert(
                if recording {
                    Doc::Recording(id)
                } else {
                    Doc::File(id)
                },
                Known {
                    tab: tab_of(&text("kind")),
                    dated: number(db::at(&r, "dated")),
                    named: format!("{} {}", text("title"), text("name")).to_lowercase(),
                },
            );
        }
    }
    Ok(())
}

impl Doc {
    pub fn id(self) -> i64 {
        match self {
            Doc::Recording(i) | Doc::File(i) => i,
        }
    }
}

/// `related:x12`, on its own.
fn related(q: &str) -> Option<&str> {
    q.trim()
        .strip_prefix("related:")
        .map(str::trim)
        .filter(|r| Doc::parse(r).is_some())
}

/// Files like one: what meaning finds near it.
fn like(api: &Api, st: &Arc<Store>, one: Doc) -> Result<Lists> {
    let resource = match one {
        Doc::File(i) => i,
        Doc::Recording(i) => db::i(&db::scalar(
            st,
            "SELECT id FROM resources WHERE media_id = ?",
            &[Py::Int(i.into())],
        )?)
        .ok_or_else(|| PyError::new("LookupError", format!("there's no recording m{i}")))?,
    };
    let cfg = api.cfg()?;
    let emb = Embedder::new(&cfg, &fusion_reads::api::home(api))?;
    let found = crate::everything::search(
        st,
        &emb,
        &crate::everything::Query::Like {
            resource,
            kind: None,
            t: None,
        },
        &[],
        &crate::everything::Narrow::default(),
        BY_MEANING,
    )?;
    let mut out = Vec::new();
    for g in found["groups"].as_array().into_iter().flatten() {
        let hits = g["hits"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|h| {
                let doc = match h["media_id"].as_i64() {
                    Some(m) => Doc::Recording(m),
                    None => Doc::parse(h["resource"].as_str()?)?,
                };
                (doc != one).then(|| {
                    (
                        doc,
                        h["score"].as_f64().unwrap_or(0.0),
                        Moment {
                            text: h["text"].as_str().unwrap_or_default().into(),
                            t0: h["t0"].as_f64(),
                            page: h["page"].as_i64(),
                            key: h["key"].as_str().unwrap_or_default().into(),
                        },
                    )
                })
            })
            .collect();
        out.push((close(hits, 0.0, 0.0), MEANING));
    }
    Ok(out)
}

/// The results for the page. Files with every word, or, when there are none, files with some of them (`any` says so).
pub fn page(api: &Api, st: &Arc<Store>, a: &Ask) -> Result<Value> {
    if a.plain
        && !a.exact
        && !rl::has_operators(&a.q)
        && let Some(found) = in_plain_words(api, st, a)?
    {
        return Ok(found);
    }
    find(api, st, a)
}

/// A search in plain words, read as what it asks for. None: there's nothing in it but words, or nothing was found that
/// way (then it's looked for as typed).
fn in_plain_words(api: &Api, st: &Arc<Store>, a: &Ask) -> Result<Option<Value>> {
    let people: Vec<String> = db::rows(
        st,
        "SELECT name FROM voices WHERE COALESCE(auto, 0) = 0",
        &[],
    )?
    .into_iter()
    .filter_map(|r| r.into_iter().next())
    .map(|v| v.to_str())
    .collect();
    let Some(p) = plain::read(&a.q, chrono::Local::now().date_naive(), &people) else {
        return Ok(None);
    };
    let words = plain::Plain {
        words: fusion_reads::stopwords::drop_from_query(&p.words),
        ..p.clone()
    };
    let read = Ask {
        q: words.query(),
        plain: false,
        loose: true,
        sort: if a.sort.is_empty() {
            p.sort.to_string()
        } else {
            a.sort.clone()
        },
        every: a.every || p.words.is_empty(),
        ..a.clone()
    };
    let mut out = find(api, st, &read)?;
    // (a question's "this year" is about what a file says, not when the file is from, unless one of those says it all)
    let guessed = out["any"] == true && fusion_reads::stopwords::asks(&a.q);
    if out["tabs"][0]["count"] == 0 || guessed {
        return Ok(None);
    }
    let mut chips: Vec<Value> = out["chips"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|c| c["param"].is_string())
        .cloned()
        .collect();
    chips.extend(p.pieces.iter().enumerate().map(|(i, piece)| {
        json!({
            "text": piece.said, "label": piece.label, "without": p.but(i),
            "sort": if piece.operator.is_empty() { "" } else { p.sort },
        })
    }));
    out["chips"] = json!(chips);
    out["read"] = json!(read.q);
    out["q"] = json!(a.q);
    Ok(Some(out))
}

/// How big, how long or what each file is called, for an order of [`BY`].
fn by_column(st: &Store, column: &str) -> Result<HashMap<Doc, Py>> {
    let mut out = HashMap::new();
    for (sql, doc) in [
        (
            format!("SELECT id, {column} FROM media"),
            Doc::Recording as fn(i64) -> Doc,
        ),
        (
            format!("SELECT id, {column} FROM resources WHERE media_id IS NULL"),
            Doc::File,
        ),
    ] {
        for row in db::rows(st, &sql, &[])? {
            let mut row = row.into_iter();
            if let (Some(id), Some(v)) = (row.next().as_ref().and_then(db::i), row.next()) {
                out.insert(doc(id), v);
            }
        }
    }
    Ok(out)
}

/// When each file came in.
fn came_in(st: &Store) -> Result<HashMap<Doc, f64>> {
    let mut out = HashMap::new();
    for row in db::rows(
        st,
        "SELECT 1, id, first_seen FROM media UNION ALL \
         SELECT 0, id, first_seen FROM resources WHERE media_id IS NULL",
        &[],
    )? {
        if let (Some(id), Some(at)) = (row.get(1).and_then(db::i), row.get(2).and_then(number)) {
            let recording = row.first().and_then(db::i) == Some(1);
            out.insert(
                if recording {
                    Doc::Recording(id)
                } else {
                    Doc::File(id)
                },
                at,
            );
        }
    }
    Ok(out)
}

/// The results of a search.
pub fn find(api: &Api, st: &Arc<Store>, a: &Ask) -> Result<Value> {
    fusion_resources::schema::ensure(st)?;
    let mut found = Found::default();
    let mut lists = Vec::new();
    let mut r = read(st, a)?;
    let mut any = false;
    let mut variants = Vec::new();
    let mut looked = None;
    let alike = related(&a.q).and_then(Doc::parse);
    let meaning = if let Some(one) = alike {
        lists = like(api, st, one)?;
        ByMeaning {
            state: "used",
            problem: String::new(),
            closest: false,
        }
    } else {
        // (nothing typed and nothing picked: nothing to look for; an order alone, or `every`, asks for everything in it)
        if a.tab == "all"
            && !a.every
            && a.sort.is_empty()
            && (!r.rule.truthy() || get(&r.rule, "all").is_some_and(|l| !l.truthy()))
        {
            return show::nothing(a);
        }
        let (mut recordings, mut q) = found_recordings(st, a, &r)?;
        if a.words || r.words.is_empty() {
            let mut files = found_files(st, a, &r, &r.rule)?;
            // a question is rarely all in one file, word for word, and the one that has every word may not be the one
            // that answers it: the files with the most telling of its words too
            let none = recordings.is_empty() && files.is_empty();
            let few = recordings.len() + files.len() < FEW;
            let mut some = (Vec::new(), Vec::new());
            if (none || few && fusion_reads::stopwords::asks(&a.q))
                && !a.exact
                && (r.plain || a.loose)
                && r.words.len() > 1
            {
                let rule = some_of(&r);
                let strict = std::mem::replace(&mut r.rule, rule);
                let (heard, how) = found_recordings(st, a, &r)?;
                let mut more = found_files(st, a, &r, &r.rule)?;
                if a.sort.is_empty() && fts_here(st)? {
                    // (one common word of a question is in half the library: only what says nearly as much as the best)
                    let said = telling(st, &r.words)?;
                    let of = |f: &FileRow| said.get(&f.0).copied().unwrap_or(0.0);
                    let best = more.iter().map(of).fold(0.0, f64::min);
                    more.retain(|f| of(f) <= best * NEARLY);
                }
                r.rule = strict;
                if none {
                    any = !heard.is_empty() || !more.is_empty();
                    (recordings, files, q) = (heard, more, how);
                } else {
                    some = (heard, more);
                }
            }
            let all = recordings.len();
            recordings.extend(
                some.0
                    .into_iter()
                    .filter(|m| !recordings.iter().any(|x| x.id == m.id))
                    .collect::<Vec<_>>(),
            );
            let every = files.len();
            files.extend(
                some.1
                    .into_iter()
                    .filter(|f| !files.iter().any(|x| x.0 == f.0))
                    .collect::<Vec<_>>(),
            );
            for m in &recordings {
                found.known.insert(
                    Doc::Recording(m.id),
                    Known {
                        tab: if m.video { "videos" } else { "recordings" },
                        dated: m.dated,
                        named: format!("{} {}", m.title, m.name).to_lowercase(),
                    },
                );
            }
            for (id, kind, dated, named) in &files {
                found.known.insert(
                    Doc::File(*id),
                    Known {
                        tab: tab_of(kind),
                        dated: *dated,
                        named: named.clone(),
                    },
                );
            }
            found.by_words = found.known.keys().copied().collect();
            let weight = if any { SOME } else { 1.0 };
            let (all, more) = recordings.split_at(all);
            found.list(all.iter().map(|m| Doc::Recording(m.id)), weight);
            found.list(more.iter().map(|m| Doc::Recording(m.id)), SOME);
            let (every, more) = files.split_at(every);
            found.list(every.iter().map(|f| Doc::File(f.0)), weight);
            found.list(more.iter().map(|f| Doc::File(f.0)), SOME);
        }
        looked = Some(q);
        // by date, it's what the words match: a passage that's only close would come first for being new
        if a.words && !a.sort.is_empty() {
            ByMeaning {
                state: "not_asked",
                problem: String::new(),
                closest: false,
            }
        } else {
            by_meaning(api, st, a, &r, &mut lists).unwrap_or_else(|e| {
                lists.clear();
                ByMeaning {
                    state: "failed",
                    problem: format!("Searching by meaning didn't work: {}", e.message),
                    closest: false,
                }
            })
        }
    };
    for (docs, weight) in lists {
        let ids: Vec<Doc> = docs.iter().map(|d| d.0).collect();
        know(st, &ids, &mut found.known)?;
        found.list(
            ids.iter()
                .copied()
                .filter(|d| found.known.contains_key(d))
                .collect::<Vec<_>>(),
            weight,
        );
        for (d, m) in docs {
            found.moments.entry(d).or_insert(m);
        }
    }
    found.score.retain(|d, _| found.known.contains_key(d));
    // the words in a title or a name: that file is most likely the one looked for
    let terms: Vec<String> = r
        .words
        .iter()
        .flat_map(|w| rl::terms(&s(w.clone())).unwrap_or_default())
        .map(|(t, _)| t.to_lowercase())
        .collect();
    if !terms.is_empty() {
        for (d, k) in &found.known {
            let named = terms
                .iter()
                .filter(|t| k.named.contains(t.as_str()))
                .count();
            if (named == terms.len() || any && named * 2 >= terms.len())
                && let Some(x) = found.score.get_mut(d)
            {
                *x += named as f64 / terms.len() as f64 / FUSION;
            }
        }
    }
    let mut order: Vec<(Doc, f64)> = found.score.iter().map(|(d, x)| (*d, *x)).collect();
    let dated = |d: &Doc| found.known.get(d).and_then(|k| k.dated);
    let newest_first = |x: &Doc, y: &Doc| {
        let key = |d: &Doc| dated(d).unwrap_or(f64::NEG_INFINITY);
        key(y).total_cmp(&key(x)).then_with(|| y.cmp(x))
    };
    let by_date = !a.sort.is_empty() || (r.words.is_empty() && alike.is_none());
    let added = if a.sort == "added" {
        came_in(st)?
    } else {
        HashMap::new()
    };
    if let Some((_, column, down)) = BY.iter().find(|b| b.0 == a.sort) {
        let of = by_column(st, column)?;
        let name = |d: &Doc| {
            of.get(d)
                .map(|v| v.to_str().to_lowercase())
                .unwrap_or_default()
        };
        let size = |d: &Doc| of.get(d).and_then(number);
        order.sort_by(|x, y| {
            let (a, b) = (size(&x.0), size(&y.0));
            match (a, b) {
                _ if *column == "name" => name(&x.0).cmp(&name(&y.0)),
                (Some(a), Some(b)) if *down => b.total_cmp(&a),
                (Some(a), Some(b)) => a.total_cmp(&b),
                // (one that has none, such as a picture's length, comes last either way)
                _ => b.is_some().cmp(&a.is_some()),
            }
            .then_with(|| newest_first(&x.0, &y.0))
        });
    } else {
        order.sort_by(|x, y| match (by_date, a.sort.as_str()) {
            (true, "added") => {
                let key = |d: &Doc| added.get(d).copied().unwrap_or(f64::NEG_INFINITY);
                key(&y.0).total_cmp(&key(&x.0)).then_with(|| y.0.cmp(&x.0))
            }
            (true, "oldest") => {
                let key = |d: &Doc| dated(d).unwrap_or(f64::INFINITY);
                key(&x.0).total_cmp(&key(&y.0)).then_with(|| x.0.cmp(&y.0))
            }
            (true, _) => newest_first(&x.0, &y.0),
            _ => y.1.total_cmp(&x.1).then_with(|| newest_first(&x.0, &y.0)),
        });
    }
    let people = show::people(st, a, &terms)?;
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for (d, _) in &order {
        *counts.entry(found.known[d].tab).or_default() += 1;
    }
    counts.insert("all", order.len());
    counts.insert("people", people.len());
    if a.tab != "all" {
        order.retain(|(d, _)| found.known[d].tab == a.tab);
    }
    let total = order.len();
    let page: Vec<Doc> = order
        .into_iter()
        .skip((a.page - 1) * a.per)
        .take(a.per)
        .map(|(d, _)| d)
        .collect();
    let mut results = show::results(
        st,
        looked.as_mut(),
        &r.words,
        &page,
        &found.moments,
        &found.by_words,
        &mut variants,
    )?;
    if a.sort == "added" {
        for card in &mut results {
            let d = card["ref"].as_str().and_then(Doc::parse);
            card["added"] = json!(d.and_then(|d| added.get(&d)));
        }
    }
    let mut out = json!({
        "q": a.q,
        "tab": a.tab,
        "tabs": language::TABS.iter().map(|(id, label)| json!({
            "id": id, "label": label, "count": counts.get(id).copied().unwrap_or(0),
        })).collect::<Vec<_>>(),
        "total": total,
        "page": a.page,
        "per": a.per,
        "more": a.page * a.per < total,
        "sort": if by_date && a.sort.is_empty() { "newest" } else if a.sort.is_empty() { "relevance" } else { &a.sort },
        "results": results,
        "people": people,
        "things": show::things(st, a, &terms)?,
        "chips": show::chips(a, &r.narrowed.iter().map(|n| (n.key, n.label.clone())).collect::<Vec<_>>()),
        "words": r.words,
        "dropped": r.dropped,
        "variants": variants,
        "warning": r.warning,
        "meaning": {"state": meaning.state, "problem": meaning.problem, "closest": meaning.closest && found.by_words.is_empty() && total > 0},
    });
    if any {
        out["any"] = json!(true);
    }
    Ok(out)
}

// ------------------------------------------------------------------------------------------------ the routes

pub const ROUTES: [&str; 4] = [
    "GET /api/search/all",
    "GET /api/search/language",
    "GET /api/search/compose",
    "GET /api/search/complete",
];

/// A route of these, answered; None for any other (`fusion_reads::api::Extra`).
pub fn route(api: &Arc<Api>, route: &str, req: &Request) -> Option<Result<Reply>> {
    let done = |v: Value| Reply::ok(py_of_json(&v));
    Some(match route {
        "GET /api/search/all" => all(api, req).map(done),
        "GET /api/search/language" => Ok(done(language::describe())),
        "GET /api/search/compose" => Ok(done(json!({
            "q": language::compose(|k| req.q(k).unwrap_or_default().to_string()),
        }))),
        "GET /api/search/complete" => api
            .store()
            .and_then(|st| {
                complete::suggest(
                    &st,
                    req.q("q").unwrap_or_default(),
                    req.int_query("limit", 10)?.clamp(1, 30) as usize,
                )
            })
            .map(done),
        _ => return None,
    })
}

/// These files as results show them (`?refs=m1,x12`, in that order): a file put in a page of notes. One that's gone is
/// left out.
fn these(st: &Arc<Store>, refs: &str) -> Result<Value> {
    fusion_resources::schema::ensure(st)?;
    let mut page: Vec<Doc> = Vec::new();
    for d in refs.split(',').filter_map(Doc::parse).take(100) {
        if !page.contains(&d) {
            page.push(d);
        }
    }
    let cards = show::results(
        st,
        None,
        &[],
        &page,
        &HashMap::new(),
        &HashSet::new(),
        &mut Vec::new(),
    )?;
    Ok(json!({"total": cards.len(), "results": cards}))
}

fn all(api: &Arc<Api>, req: &Request) -> Result<Value> {
    if let Some(refs) = req.q("refs").filter(|r| !r.is_empty()) {
        return these(&api.store()?, refs);
    }
    let a = Ask::of(req)?;
    let st = api.store()?;
    let started = std::time::Instant::now();
    let mut out = page(api, &st, &a)?;
    out["seconds"] = json!((started.elapsed().as_secs_f64() * 1000.0).round() / 1000.0);
    // kept with the owner's other searches, for the box's suggestions; `quiet=1`: a search the page makes by itself
    if !a.q.is_empty() && a.page == 1 && a.tab == "all" && req.q("quiet").unwrap_or_default() != "1"
    {
        api.log(
            &st,
            Entry::new("search").detail(dict([
                ("q", s(a.q.clone())),
                (
                    "results",
                    Py::Int(out["total"].as_i64().unwrap_or(0).into()),
                ),
            ])),
        );
    }
    Ok(out)
}
