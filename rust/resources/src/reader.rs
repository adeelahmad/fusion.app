//! A document read like a transcript (ADR-121): `GET /api/resources/{id}/reader` gives the text Fusion read in a
//! document, an email or a web page, piece by piece in page order (its pages, its body, OCR of scanned pages), each
//! with the names the graph found in it (`kg_resource_evidence`) marked where they are; and every name it says, most
//! said first, for its People and Mentioned panels. Offsets are UTF-16 code units, as the web page counts.
//!
//! [`graph_one`] reads a resource's names into the graph (`fusion_reads::graph_build::build_resource`) and keeps that
//! it did as a fact of producer [`GRAPH_PRODUCER`]; [`graph_stale`] lists what hasn't been read yet.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};

use fusion_catalogue::Store;
use fusion_config::Result;
use fusion_reads::{db, graph_names};
use pycompat::{Dict, Py};

use crate::model::{self, Ref, Source};
use crate::read::resolve;
use crate::schema;

/// The producer of the fact that says a resource's names were read into the graph.
pub const GRAPH_PRODUCER: &str = "graph.document@2";
/// What an earlier version found: read again once, and its fact goes.
const GRAPH_BEFORE: &str = "graph.document@1";
/// Said in that fact when the names model couldn't be had: the document is read again once it's here.
const BY_RULES: &str = "names_by_rules";
/// The kinds of resource read for names: documents, mail and web pages.
pub const GRAPH_KINDS: &str = "'document', 'email', 'webpage'";
/// Pieces of text in one answer, at most.
pub const MAX_PIECES: i64 = 2000;

fn s(x: impl Into<String>) -> Py {
    Py::Str(x.into())
}

fn int(n: i64) -> Py {
    Py::Int(n.into())
}

/// A character offset as UTF-16 code units.
fn utf16_at(text: &str, chars: usize) -> i64 {
    text.chars().take(chars).map(|c| c.len_utf16() as i64).sum()
}

fn has_evidence(st: &Store) -> Result<bool> {
    Ok(schema::here(st)?.has(5))
}

/// `GET /api/resources/{id}/reader`.
pub fn reader(st: &Store, r: Ref, offset: i64, limit: i64) -> Result<Py> {
    let here = schema::here(st)?;
    let found = resolve(st, &here, r)?;
    let Some(rid) = found.resource_id else {
        return Err(db::lookup_error(
            "a recording is read on its own page (its transcript)",
        ));
    };
    let about = match crate::read::get(st, Ref::Resource(rid))? {
        Py::Dict(d) => d,
        _ => Dict::new(),
    };
    let limit = limit.clamp(1, MAX_PIECES);
    let offset = offset.max(0);
    let (pieces, total) = if here.has(2) {
        (
            db::all(
                st,
                "SELECT id, kind, page, t0, lang, text FROM resource_text WHERE resource_id = ? AND kind IN \
                 ('subject', 'page', 'body', 'cell', 'ocr', 'caption') ORDER BY CASE kind WHEN 'subject' THEN 0 \
                 ELSE 1 END, COALESCE(page, 0), id LIMIT ? OFFSET ?",
                &[int(rid), int(limit), int(offset)],
            )?,
            db::i(&db::scalar(
                st,
                "SELECT COUNT(*) FROM resource_text WHERE resource_id = ? AND kind IN \
                 ('subject', 'page', 'body', 'cell', 'ocr', 'caption')",
                &[int(rid)],
            )?)
            .unwrap_or(0),
        )
    } else {
        (Vec::new(), 0)
    };
    let mut marks: HashMap<i64, Vec<Dict>> = HashMap::new();
    let mut names: Vec<Py> = Vec::new();
    if has_evidence(st)? {
        let ids: Vec<i64> = pieces
            .iter()
            .filter_map(|p| db::i(db::at(p, "id")))
            .collect();
        if !ids.is_empty() {
            for m in db::all(
                st,
                &format!(
                    "SELECT x.text_id, x.a, x.b, x.entity_key AS key, x.entity_type AS type, x.quote FROM \
                     kg_resource_evidence x WHERE x.resource_id = ? AND x.text_id IN ({}) ORDER BY x.text_id, x.a",
                    db::marks(ids.len())
                ),
                &[vec![int(rid)], db::ints(&ids)].concat(),
            )? {
                if let Some(t) = db::i(db::at(&m, "text_id")) {
                    marks.entry(t).or_default().push(m);
                }
            }
        }
        for n in db::all(
            st,
            "SELECT x.entity_key AS key, MIN(x.entity_type) AS type, COUNT(*) AS said, MIN(x.text_id) AS first, \
             (SELECT e.id FROM kg_entities e WHERE e.key = x.entity_key ORDER BY e.id LIMIT 1) AS entity_id, \
             (SELECT e.name FROM kg_entities e WHERE e.key = x.entity_key ORDER BY e.id LIMIT 1) AS name, \
             MIN(x.quote) AS quote FROM kg_resource_evidence x WHERE x.resource_id = ? GROUP BY x.entity_key \
             ORDER BY said DESC, name LIMIT 300",
            &[int(rid)],
        )? {
            let mut d = Dict::new();
            for k in ["key", "type", "said", "first", "entity_id"] {
                db::set(&mut d, k, db::at(&n, k).clone());
            }
            let name = match db::at(&n, "name") {
                Py::None => db::at(&n, "quote").clone(),
                v => v.clone(),
            };
            db::set(&mut d, "name", name);
            names.push(Py::Dict(d));
        }
    }
    let blocks: Vec<Py> = pieces
        .iter()
        .map(|p| {
            let id = db::i(db::at(p, "id")).unwrap_or(0);
            let text = match db::at(p, "text") {
                Py::Str(t) => t.clone(),
                _ => String::new(),
            };
            let mut d = Dict::new();
            for k in ["id", "kind", "page", "t0", "text"] {
                db::set(&mut d, k, db::at(p, k).clone());
            }
            let piece_lang = match db::at(p, "lang") {
                Py::Str(l) => fusion_reads::lang::tag(l).map_or(Py::None, s),
                _ => Py::None,
            };
            db::set(&mut d, "lang", piece_lang);
            let these = marks
                .get(&id)
                .map(|ms| {
                    ms.iter()
                        .map(|m| {
                            let a = db::i(db::at(m, "a")).unwrap_or(0).max(0) as usize;
                            let b = db::i(db::at(m, "b")).unwrap_or(0).max(0) as usize;
                            let mut x = Dict::new();
                            db::set(&mut x, "a", int(utf16_at(&text, a)));
                            db::set(&mut x, "b", int(utf16_at(&text, b)));
                            for k in ["key", "type", "quote"] {
                                db::set(&mut x, k, db::at(m, k).clone());
                            }
                            Py::Dict(x)
                        })
                        .collect()
                })
                .unwrap_or_default();
            db::set(&mut d, "marks", Py::List(these));
            Py::Dict(d)
        })
        .collect();
    let mut out = Dict::new();
    for k in [
        "ref",
        "resource_id",
        "kind",
        "title",
        "name",
        "mime",
        "path",
        "pages",
        "author",
        "dated",
        "language",
        "language_name",
        "translations",
        "parent_id",
    ] {
        db::set(&mut out, k, db::at(&about, k).clone());
    }
    db::set(&mut out, "total", int(total));
    db::set(&mut out, "offset", int(offset));
    db::set(&mut out, "blocks", Py::List(blocks));
    db::set(&mut out, "names", Py::List(names));
    Ok(Py::Dict(out))
}

/// Documents, mail and web pages with text whose names haven't been read into the graph, oldest first.
pub fn graph_stale(st: &Store, limit: i64) -> Result<Vec<i64>> {
    let here = schema::here(st)?;
    if !here.has(5) {
        return Ok(Vec::new());
    }
    // (while the names model can't be had, what an older Fusion read is left as it is)
    let also = if graph_names::away() {
        GRAPH_BEFORE
    } else {
        GRAPH_PRODUCER
    };
    Ok(db::rows(
        st,
        &format!(
            "SELECT r.id FROM resources r WHERE r.kind IN ({GRAPH_KINDS}) AND EXISTS (SELECT 1 FROM resource_text t \
             WHERE t.resource_id = r.id AND t.kind IN ('page', 'body', 'subject', 'cell', 'ocr')) AND NOT EXISTS \
             (SELECT 1 FROM resource_facts f WHERE f.resource_id = r.id AND f.producer IN (?, ?)) ORDER BY r.id LIMIT ?"
        ),
        &[s(GRAPH_PRODUCER), s(also), int(limit.max(1))],
    )?
    .into_iter()
    .filter_map(|r| r.first().and_then(db::i))
    .collect())
}

/// A resource's names read into the graph, and that kept as its fact: `(names, people)`.
pub fn graph_one(
    st: &Store,
    resource_id: i64,
    ctx: &fusion_reads::graph_build::Context,
) -> Result<(i64, i64)> {
    schema::ensure(st)?;
    let (names, people) = fusion_reads::graph_build::build_resource(st, resource_id, ctx)?;
    db::exec(
        st,
        "DELETE FROM resource_facts WHERE resource_id = ? AND producer = ?",
        &[int(resource_id), s(GRAPH_BEFORE)],
    )?;
    let mut data = Dict::new();
    db::set(&mut data, "names_found", int(names));
    db::set(&mut data, "people_found", int(people));
    if graph_names::away() {
        db::set(&mut data, BY_RULES, int(1));
    }
    model::write_facts(
        st,
        resource_id,
        Source::Derived,
        GRAPH_PRODUCER,
        &Py::Dict(data),
        None,
    )?;
    Ok((names, people))
}

/// Up to `limit` documents' names read into the graph: `{read, names, people, left}`.
pub fn graph_backfill(st: &Store, limit: i64) -> Result<Py> {
    static ASKED: AtomicBool = AtomicBool::new(false);
    let ids = if graph_names::go_on() {
        if graph_names::here() && schema::here(st)?.has(5) && !ASKED.swap(true, Ordering::Relaxed) {
            db::exec(
                st,
                "DELETE FROM resource_facts WHERE producer = ? AND data LIKE ?",
                &[s(GRAPH_PRODUCER), s(format!("%\"{BY_RULES}\"%"))],
            )?;
            db::commit(st)?;
        }
        graph_stale(st, limit)?
    } else {
        Vec::new() // (the names model is on its way)
    };
    let (mut names, mut people) = (0, 0);
    if !ids.is_empty() {
        let ctx = fusion_reads::graph_build::context(st, None)?;
        for id in &ids {
            let (n, p) = graph_one(st, *id, &ctx)?;
            names += n;
            people += p;
        }
    }
    let left = if ids.len() as i64 >= limit {
        graph_stale(st, i64::MAX)?.len() as i64
    } else {
        0
    };
    let mut out = Dict::new();
    db::set(&mut out, "read", int(ids.len() as i64));
    db::set(&mut out, "names", int(names));
    db::set(&mut out, "people", int(people));
    db::set(&mut out, "left", int(left));
    Ok(Py::Dict(out))
}
