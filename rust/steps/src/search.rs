//! Search as nodes (ADR-066): the graph's people, places and things by a name, exactly, holding it, or spelled
//! otherwise (`search.graph`); and words anywhere (`search.content`): transcripts, what nodes found (labels, OCR and
//! other text, facts and metadata) and file names, spelled otherwise too. Both only read (role `query`); the other
//! searches over results stay where they are (`search.face`, `search.images`, `search.tags`, `voice.search`,
//! `face.search`).

use std::collections::HashSet;
use std::sync::Arc;

use fusion_catalogue::Store;
use fusion_flow::step::{Class, Inputs, Step, StepCtx, StepOutputs, StepSpec};
use fusion_flow::{Port, PortType, Role, StepError};
use fusion_reads::db;
use fusion_reads::dbpedia::key;
use fusion_reads::graph_dupes::jaro_winkler;
use pycompat::{Dict, Py};
use serde_json::{Value, json};

use crate::app_of;

pub fn steps() -> Vec<Arc<dyn Step>> {
    vec![Arc::new(Graph::new()), Arc::new(Content::new())]
}

pub(crate) const GROUP: &str = "search";

/// The words to look for: the `q` input, else the node's.
fn words_of(ctx: &StepCtx<'_>, inputs: &Inputs) -> String {
    match inputs.get("q") {
        Some(Value::String(s)) if !s.trim().is_empty() => s.trim().to_string(),
        Some(Value::Object(m)) => m
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_string(),
        _ => ctx.params["q"]
            .as_str()
            .unwrap_or_default()
            .trim()
            .to_string(),
    }
}

fn store_of(ctx: &StepCtx<'_>, kind: &str) -> Result<Arc<Store>, StepError> {
    let app = app_of(ctx.env)
        .ok_or_else(|| StepError::permanent(format!("{kind} runs only in the app")))?;
    app.api
        .store()
        .map_err(|e| StepError::transient(e.to_string()))
}

fn transient(e: impl ToString) -> StepError {
    StepError::transient(e.to_string())
}

// ------------------------------------------------------------------------------------------------ search.graph

/// How a name is matched.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Match {
    Exact,
    Contains,
    Fuzzy,
}

impl Match {
    fn parse(s: &str) -> Match {
        match s {
            "exact" => Match::Exact,
            "contains" => Match::Contains,
            _ => Match::Fuzzy,
        }
    }
}

/// One node of the graph found.
fn node_json(
    id: i64,
    voice: Option<i64>,
    name: &str,
    typ: &str,
    mentions: i64,
    similarity: f64,
    how: &str,
) -> Value {
    json!({
        "node": voice.map_or_else(|| format!("e{id}"), |v| format!("v{v}")),
        "id": id,
        "name": name,
        "type": typ,
        "mentions": mentions,
        "similarity": (similarity * 1000.0).round() / 1000.0,
        "how": how,
    })
}

/// How alike a name is to the one looked for, 0..1: the best of the whole names' and each word's (a name of several
/// words found by one of them).
pub fn alike(want: &str, name: &str) -> f64 {
    if want.is_empty() || name.is_empty() {
        return 0.0;
    }
    let whole = jaro_winkler(want, name, 0.1);
    let words: Vec<&str> = name.split_whitespace().collect();
    let wants: Vec<&str> = want.split_whitespace().collect();
    if words.len() < 2 && wants.len() < 2 {
        return whole;
    }
    // each word looked for against its best word in the name, averaged
    let per: f64 = wants
        .iter()
        .map(|w| {
            words
                .iter()
                .map(|n| jaro_winkler(w, n, 0.1))
                .fold(0.0, f64::max)
        })
        .sum::<f64>()
        / wants.len() as f64;
    whole.max(per * 0.98)
}

/// The graph's nodes by a name: exactly (case, accents and punctuation aside), holding it, or spelled otherwise
/// (similarity at least `min`); of a type when `typ` is given; the most alike, then the most heard, first.
pub fn find_nodes(
    st: &Store,
    q: &str,
    typ: &str,
    how: Match,
    min: f64,
    limit: usize,
) -> fusion_config::Result<Vec<Value>> {
    fusion_reads::graph::ensure(st)?;
    let k = key(q);
    if k.is_empty() {
        return Ok(Vec::new());
    }
    // ("city", "companies": an everyday word for a type of the graph is that type)
    let typ = fusion_reads::graph::type_named(typ).unwrap_or(typ);
    let t = key(typ);
    let typed = |e: &Dict| {
        t.is_empty()
            || key(&db::at(e, "type").to_str()).trim_end_matches('s') == t.trim_end_matches('s')
    };
    let mentions = |id: i64| -> fusion_config::Result<i64> {
        Ok(db::i(&db::scalar(
            st,
            "SELECT COUNT(*) FROM kg_evidence WHERE entity_id = ?",
            &[Py::Int(id.into())],
        )?)
        .unwrap_or(0))
    };
    let mut out: Vec<Value> = Vec::new();
    let mut seen: HashSet<i64> = HashSet::new();
    // exact, which every way of matching takes first
    for r in db::all(
        st,
        "SELECT e.id, e.voice_id, COALESCE(v.name, e.name) AS name, e.type FROM kg_entities e LEFT JOIN voices v \
         ON v.id = e.voice_id WHERE e.hidden = 0 AND (e.key = ? OR e.id IN (SELECT entity_id FROM kg_aliases WHERE \
         key = ?))",
        &[Py::Str(k.clone()), Py::Str(k.clone())],
    )? {
        let Some(id) = db::i(db::at(&r, "id")) else {
            continue;
        };
        if typed(&r) && seen.insert(id) {
            out.push(node_json(
                id,
                db::i(db::at(&r, "voice_id")),
                &db::at(&r, "name").to_str(),
                &db::at(&r, "type").to_str(),
                mentions(id)?,
                1.0,
                "exact",
            ));
        }
    }
    if how == Match::Exact {
        out.truncate(limit);
        return Ok(out);
    }
    // holding the words
    for f in fusion_reads::graph_walk::find(st, q, typ, None, limit.min(50))? {
        if f.node.starts_with('g') || !seen.insert(f.id) {
            continue;
        }
        let voice = f.node.strip_prefix('v').and_then(|v| v.parse().ok());
        out.push(node_json(
            f.id,
            voice,
            &f.name,
            &f.typ,
            f.mentions,
            alike(&k, &key(&f.name)),
            "contains",
        ));
    }
    if how == Match::Fuzzy {
        // every name and other name, spelled otherwise
        let mut near: Vec<(f64, i64, Option<i64>, String, String)> = Vec::new();
        for r in db::all(
            st,
            "SELECT e.id, e.voice_id, COALESCE(v.name, e.name) AS name, e.type, e.key AS k FROM kg_entities e \
             LEFT JOIN voices v ON v.id = e.voice_id WHERE e.hidden = 0 UNION ALL SELECT e.id, e.voice_id, \
             COALESCE(v.name, e.name), e.type, a.key FROM kg_aliases a JOIN kg_entities e ON e.id = a.entity_id \
             LEFT JOIN voices v ON v.id = e.voice_id WHERE e.hidden = 0",
            &[],
        )? {
            let Some(id) = db::i(db::at(&r, "id")) else {
                continue;
            };
            if seen.contains(&id) || !typed(&r) {
                continue;
            }
            let score = alike(&k, &db::at(&r, "k").to_str());
            if score >= min {
                near.push((
                    score,
                    id,
                    db::i(db::at(&r, "voice_id")),
                    db::at(&r, "name").to_str(),
                    db::at(&r, "type").to_str(),
                ));
            }
        }
        near.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
        for (score, id, voice, name, typ) in near {
            if out.len() >= limit * 2 {
                break;
            }
            if seen.insert(id) {
                out.push(node_json(
                    id,
                    voice,
                    &name,
                    &typ,
                    mentions(id)?,
                    score,
                    "fuzzy",
                ));
            }
        }
    }
    out.sort_by(|a, b| {
        let s = |v: &Value, k: &str| v[k].as_f64().unwrap_or(0.0);
        let exact = |v: &Value| v["how"] == "exact";
        exact(b)
            .cmp(&exact(a))
            .then(s(b, "similarity").total_cmp(&s(a, "similarity")))
            .then(s(b, "mentions").total_cmp(&s(a, "mentions")))
    });
    out.truncate(limit);
    Ok(out)
}

/// `search.graph`: people, places and things by a name.
pub struct Graph {
    spec: StepSpec,
}

impl Graph {
    fn new() -> Graph {
        Graph {
            spec: StepSpec::new("search.graph", 1, Class::Io)
                .title("Search the graph")
                .doc(
                    "People, places, organisations and things in the graph by a name: exactly (case, accents and \
                     punctuation aside), holding the words, or spelled otherwise (Fuzzy, the default: \"Muhamad\" \
                     finds Muhammad). Other names count. Type keeps one kind (person, location, organization, ...). \
                     The most alike come first, then the most heard.",
                )
                .group(GROUP)
                .role(Role::Query)
                .input(Port::new("q", PortType::Text).optional().doc("the name (none: the node's Name)"))
                .output(Port::new("nodes", PortType::Json).doc("[{node, id, name, type, mentions, similarity, how}]"))
                .output(Port::new("entities", PortType::Entities).doc("[{name, type}]"))
                .output(Port::new("count", PortType::Json))
                .params(json!({"type": "object", "properties": {
                    "q": {"type": "string", "default": "", "title": "Name"},
                    "match": {"type": "string", "enum": ["fuzzy", "contains", "exact"], "default": "fuzzy", "title": "Match"},
                    "type": {"type": "string", "default": "", "title": "Type", "description": "person, location, organization, ... or a word for one: people, city, company (empty: any)"},
                    "min_similarity": {"type": "number", "minimum": 0.5, "maximum": 1, "default": 0.85, "title": "Fuzzy: at least"},
                    "limit": {"type": "integer", "minimum": 1, "maximum": 500, "default": 20, "title": "At most"}
                }}))
                .memo(false),
        }
    }
}

#[async_trait::async_trait]
impl Step for Graph {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let q = words_of(&ctx, &inputs);
        if q.is_empty() {
            return Err(StepError::permanent(
                "say what to look for (the q input or the node's Name)",
            )
            .with_kind("params"));
        }
        let st = store_of(&ctx, "search.graph")?;
        let p = &ctx.params;
        let how = Match::parse(p["match"].as_str().unwrap_or("fuzzy"));
        let typ = p["type"].as_str().unwrap_or_default().to_string();
        let min = p["min_similarity"].as_f64().unwrap_or(0.85);
        let limit = p["limit"].as_u64().unwrap_or(20).clamp(1, 500) as usize;
        let nodes = crate::meta::blocking(&ctx, move || {
            find_nodes(&st, &q, &typ, how, min, limit).map_err(transient)
        })
        .await?;
        let entities: Vec<Value> = nodes
            .iter()
            .map(|n| json!({"name": n["name"], "type": n["type"]}))
            .collect();
        let count = nodes.len();
        Ok(StepOutputs::default()
            .value("nodes", Value::Array(nodes))
            .value("entities", Value::Array(entities))
            .value("count", json!(count)))
    }
}

// ------------------------------------------------------------------------------------------------ search.content

/// Where `search.content` looks.
pub const PLACES: [&str; 3] = ["transcripts", "results", "files"];

/// Whether `text` has a word like `word` (itself, a word it begins, or within its typos).
fn has_like(text: &str, word: &str) -> bool {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty())
        .any(|t| fusion_reads::near::like(word, t))
}

/// The words spelled otherwise a word is also looked for as: the words in the transcripts it begins, and its stem
/// (the hits then kept only when they hold a word like it).
fn variants(word: &str) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(idx) = fusion_reads::near::active() {
        out.extend(fusion_reads::near::suggest(&idx, word, 4));
    }
    let n = word.chars().count();
    if n >= 5 {
        out.push(word.chars().take((n - 2).max(4)).collect());
    }
    out.retain(|v| v != word);
    out
}

/// Words anywhere: the hits from each place, each with its `source`.
pub fn content(
    st: &Arc<Store>,
    q: &str,
    places: &[String],
    fuzzy: bool,
    limit: i64,
) -> fusion_config::Result<Vec<Value>> {
    let mut hits: Vec<Value> = Vec::new();
    let has = |p: &str| places.is_empty() || places.iter().any(|x| x == p);
    if has("transcripts") {
        let mut params = Dict::new();
        params.insert(Py::Str("q".into()), Py::Str(q.into()));
        params.insert(
            Py::Str("per".into()),
            Py::Str(limit.clamp(1, 200).to_string()),
        );
        params.insert(
            Py::Str("exact".into()),
            Py::Str(if fuzzy { "0" } else { "1" }.into()),
        );
        let mut query = fusion_reads::catalog::Query::from_params(&params)?;
        let found = pycompat::to_json(&fusion_reads::catalog::search(st, &mut query, false, 3)?);
        for r in found["results"].as_array().into_iter().flatten() {
            let id = r["id"].as_i64().unwrap_or(0);
            hits.push(json!({
                "source": "transcript",
                "ref": format!("m{id}"),
                "name": r.get("title").filter(|t| t.as_str().is_some_and(|t| !t.is_empty())).or(r.get("name")).cloned().unwrap_or(Value::Null),
                "lines": r["snippets"],
                "voices": r["voices"],
            }));
        }
    }
    if has("results") {
        let mut seen: HashSet<String> = HashSet::new();
        let mut take = |v: Value, hits: &mut Vec<Value>, filter: Option<&[&str]>| {
            for h in v["hits"].as_array().into_iter().flatten() {
                if let Some(words) = filter {
                    let text = format!(
                        "{} {} {}",
                        h["label"].as_str().unwrap_or_default(),
                        h["text"],
                        h["data"]
                    );
                    if !words.iter().all(|w| has_like(&text, w)) {
                        continue;
                    }
                }
                let id = format!(
                    "{}|{}|{}|{}|{}",
                    h["ref"], h["node"], h["kind"], h["label"], h["t0"]
                );
                if seen.insert(id) {
                    let mut h = h.clone();
                    h["source"] = json!(format!(
                        "result:{}",
                        h["source"].as_str().unwrap_or("derivative")
                    ));
                    hits.push(h);
                }
            }
        };
        let found = fusion_resources::results::search(
            st,
            q,
            None,
            fusion_resources::results::DEFAULT_THRESHOLD,
            limit,
        )?;
        take(pycompat::to_json(&found), &mut hits, None);
        if fuzzy {
            let words: Vec<&str> = q.split_whitespace().filter(|w| !w.contains(':')).collect();
            for (i, w) in words.iter().enumerate() {
                for v in variants(w) {
                    let mut alt: Vec<String> = words.iter().map(|x| (*x).to_string()).collect();
                    alt[i] = v;
                    let found = fusion_resources::results::search(
                        st,
                        &alt.join(" "),
                        None,
                        fusion_resources::results::DEFAULT_THRESHOLD,
                        limit,
                    )?;
                    take(pycompat::to_json(&found), &mut hits, Some(&words));
                }
            }
        }
    }
    if has("files") {
        let found = pycompat::to_json(&fusion_resources::read::search(st, q, &[], limit)?);
        let list = found
            .get("resources")
            .or_else(|| found.get("hits"))
            .or_else(|| found.get("results"))
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        for mut h in list {
            h["source"] = json!("file");
            hits.push(h);
        }
    }
    hits.truncate(usize::try_from(limit.clamp(1, 1000)).unwrap_or(50) * PLACES.len());
    Ok(hits)
}

/// `search.content`: words anywhere.
pub struct Content {
    spec: StepSpec,
}

impl Content {
    fn new() -> Content {
        Content {
            spec: StepSpec::new("search.content", 1, Class::Io)
                .title("Search everything")
                .doc(
                    "Words anywhere: in the transcripts (each recording with its lines), in what nodes found (labels, \
                     text read from pictures and pages, facts and metadata) and in file names. Fuzzy (on by default) \
                     also finds words spelled otherwise or cut short. The words take the search box's filters too \
                     (speaker:John, node:image.ocr, label:car, confidence:>0.8).",
                )
                .group(GROUP)
                .role(Role::Query)
                .input(Port::new("q", PortType::Text).optional().doc("the words (none: the node's Words)"))
                .output(Port::new("hits", PortType::Json).doc("[{source, ref, name, ...}]: source transcript, result:<kind> or file"))
                .output(Port::new("resources", PortType::Json).doc("the refs found, once each (x12, m5)"))
                .output(Port::new("count", PortType::Json))
                .params(json!({"type": "object", "properties": {
                    "q": {"type": "string", "default": "", "title": "Words"},
                    "fuzzy": {"type": "boolean", "default": true, "title": "Spelled otherwise too"},
                    "in": {"type": "array", "items": {"type": "string", "enum": PLACES}, "default": PLACES, "title": "Look in"},
                    "limit": {"type": "integer", "minimum": 1, "maximum": 500, "default": 50, "title": "At most, from each"}
                }}))
                .memo(false),
        }
    }
}

#[async_trait::async_trait]
impl Step for Content {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let q = words_of(&ctx, &inputs);
        if q.is_empty() {
            return Err(StepError::permanent(
                "say what to look for (the q input or the node's Words)",
            )
            .with_kind("params"));
        }
        let st = store_of(&ctx, "search.content")?;
        let p = &ctx.params;
        let fuzzy = p["fuzzy"].as_bool().unwrap_or(true);
        let places: Vec<String> = p["in"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect();
        let limit = p["limit"].as_i64().unwrap_or(50).clamp(1, 500);
        let hits = crate::meta::blocking(&ctx, move || {
            content(&st, &q, &places, fuzzy, limit).map_err(transient)
        })
        .await?;
        let mut refs: Vec<String> = Vec::new();
        for h in &hits {
            if let Some(r) = h["ref"].as_str()
                && !refs.iter().any(|x| x == r)
            {
                refs.push(r.to_string());
            }
        }
        let count = hits.len();
        Ok(StepOutputs::default()
            .value("hits", Value::Array(hits))
            .value("resources", json!(refs))
            .value("count", json!(count)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_spelled_otherwise_are_alike() {
        assert!(alike("muhamad", "muhammad") > 0.9);
        assert!(alike("ali", "ali raza") >= 0.85);
        assert!(alike("lahore", "karachi") < 0.7);
        assert_eq!(alike("", "x"), 0.0);
        assert!(has_like("Total due on the recipt", "receipt"));
        assert!(!has_like("nothing here", "receipt"));
        assert_eq!(variants("invoices"), vec!["invoic".to_string()]);
    }
}
