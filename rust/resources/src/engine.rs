//! What Fusion's flow engine (fusion-flow, ADR-025) reads and writes in the catalogue:
//!
//! - [`CatalogueOutputs`], its `OutputStore`: memo hits ([`OutputStore::lookup`] reads `flow_memo`), and each batch of
//!   items' outputs written in one transaction ([`OutputStore::commit`]). A step that ran has its derivatives (their
//!   files moved out of its work folder into the derived store), facts (producer `<step>@<version>`), text, the
//!   resources it found (parts, which enter the run) and the things it made written, then its memo row. A memo hit on
//!   another copy has the derivatives, facts and text the memo stands for cloned onto it (the files are shared), its
//!   shards' (`parts`) too.
//! - [`CatalogueResources`], its `Resources`: views of resources (`resources_all`'s columns, the facts with their
//!   sources, collections), the pages of a run's scope (everything, a collection, a search) and of the live feeds
//!   behind their cursors (`resources.id`, `media.id`, `results.updated`; recordings get their link row as they are
//!   paged in), and where each live feed ends now.
//!
//! Both work on the engine's own connection to the catalogue (as upkeep has its own), never on the API's.
//!
//! The memo row's `outputs` (JSON): `{"values": {port: value}, "from": <resource id>, "derivatives": <how many it
//! made there under the key>, "facts": [{"source", "data", "confidence"}], "texts": [<text ids>], "children": [{"id",
//! "part", "kind", "name", "mime", "digest", "size"}], "parts": [<shards' keys>], "cost": <number or null>}`. A memo
//! whose resource, derivatives, text or children are gone (the resource was forgotten) is no hit: the step runs again.

use std::collections::{BTreeMap, HashMap};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use fusion_catalogue::Store;
use fusion_catalogue::store::Db;
use fusion_config::{PyError, Result};
use fusion_flow::predicate::{Fact, FactSource, Predicate, ResourceView};
use fusion_flow::step::RunId;
use fusion_flow::step::{MetaChange, StepOutputs, Values};
use fusion_flow::store::{Commit, Committed, Feed, Landed, OutputStore, Page, Resources, Scope};
use fusion_flow::{MemoKey, NO_RESOURCE};
use fusion_reads::db;
use pycompat::Py;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::derived::{DerivedStore, Stored};
use crate::memo;
use crate::metadata;
use crate::model::{self, Kind, NewDerivative, NewText, py_of_json};
use crate::schema;

fn s(x: impl Into<String>) -> Py {
    Py::Str(x.into())
}

fn int(i: i64) -> Py {
    Py::Int(i.into())
}

fn opt_s(x: Option<&str>) -> Py {
    x.map_or(Py::None, s)
}

fn said(e: PyError) -> String {
    format!("{}: {}", e.kind, e.message)
}

fn value_error(message: impl Into<String>) -> PyError {
    PyError::new("ValueError", message)
}

/// A row's value as a whole number.
fn as_i(v: &Py) -> Option<i64> {
    fusion_catalogue::store::as_i64(v)
}

/// The catalogue as the engine opens it: a connection of its own (the API keeps its own).
pub fn open(db_path: &str) -> Result<Arc<Store>> {
    Ok(Arc::new(Store::new(db_path)?.open()?))
}

// ------------------------------------------------------------------------------------------------ the output store

/// One fact set as the memo keeps it (cloned onto another copy on a hit).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct KeptFacts {
    source: String,
    data: Value,
    #[serde(default)]
    confidence: Option<f64>,
}

/// A resource a step found, as the memo keeps it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct KeptChild {
    id: i64,
    part: String,
    kind: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    mime: Option<String>,
    #[serde(default)]
    digest: Option<String>,
    #[serde(default)]
    size: Option<i64>,
}

/// `flow_memo.outputs`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
struct Kept {
    values: Values,
    #[serde(default)]
    from: Option<i64>,
    #[serde(default)]
    derivatives: i64,
    #[serde(default)]
    facts: Vec<KeptFacts>,
    #[serde(default)]
    texts: Vec<i64>,
    #[serde(default)]
    children: Vec<KeptChild>,
    #[serde(default)]
    parts: Vec<String>,
    #[serde(default)]
    cost: Option<f64>,
    /// The resource's own metadata and tags it changed (made again on a copy's hit).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    meta: Option<MetaChange>,
}

/// The files of one commit, in the stores before its rows are written (a commit tried again finds them there).
#[derive(Default)]
struct Placed {
    derivatives: Vec<Option<Stored>>,
    children: Vec<Option<Stored>>,
    made: Vec<Stored>,
}

/// The engine's output store over the catalogue (fusion_flow's `OutputStore`).
pub struct CatalogueOutputs {
    st: Arc<Store>,
    derived: DerivedStore,
    made: DerivedStore,
    room: Option<RoomFn>,
    events: Option<EventFn>,
}

/// Where the commits' events go (the app's bus): `tag.added` for each tag new to a resource (ADR-066).
pub type EventFn = Arc<dyn Fn(&Value) + Send + Sync>;

/// Asked for room for this many more bytes before a commit's files are placed: Err (the local storage limit's
/// StorageFull, which says what to do) when there is none.
pub type RoomFn = Arc<dyn Fn(u64) -> Result<()> + Send + Sync>;

/// A file a step named, inside its work folder (relative to it, or absolute under it); anything else is refused.
fn in_work(work: &Path, f: &Path) -> Result<PathBuf> {
    if f.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(value_error(format!(
            "{} isn't in the step's work folder",
            f.display()
        )));
    }
    let p = if f.is_absolute() {
        f.to_path_buf()
    } else {
        work.join(f)
    };
    if work.as_os_str().is_empty() || !p.starts_with(work) {
        return Err(value_error(format!(
            "{} isn't in the step's work folder",
            f.display()
        )));
    }
    Ok(p)
}

/// The names files take in their memo folder: their own, `<n>-<name>` from the second of a name on.
fn names_of(files: &[Option<&PathBuf>]) -> Vec<Option<String>> {
    let mut seen: HashMap<String, usize> = HashMap::new();
    files
        .iter()
        .map(|f| {
            let base = (*f)?.file_name()?.to_string_lossy().into_owned();
            let n = seen.entry(base.clone()).or_insert(0);
            *n += 1;
            Some(if *n == 1 { base } else { format!("{n}-{base}") })
        })
        .collect()
}

/// The derivative of these outputs a `parent` (or a text's `derivative`) names: `<kind>:<key>`, or a key alone (the
/// first other derivative with it).
fn named(made: &[(String, String, i64)], spec: &str, not: Option<i64>) -> Option<i64> {
    if let Some((kind, key)) = spec.split_once(':')
        && let Some((_, _, id)) = made.iter().find(|(k, x, _)| k == kind && x == key)
    {
        return Some(*id);
    }
    made.iter()
        .find(|(_, x, id)| x == spec && Some(*id) != not)
        .map(|(_, _, id)| *id)
}

/// A derivative another step made on this resource that a `parent` names as `<kind>:<key>` (the OCR of a keyframe
/// `video.keyframes` kept): the newest of that kind and key.
fn earlier(db: &Db, rid: i64, spec: &str) -> Result<Option<i64>> {
    let Some((kind, key)) = spec.split_once(':') else {
        return Ok(None);
    };
    Ok(db
        .first(
            "SELECT id FROM derivatives WHERE resource_id = ? AND kind = ? AND key = ? ORDER BY id DESC LIMIT 1",
            &[int(rid), s(kind), s(key)],
        )?
        .and_then(|r| r.values.first().and_then(as_i)))
}

fn producer_of(c: &Commit) -> String {
    format!("{}@{}", c.step, c.version)
}

/// The steps whose newer version takes the place of what an older one found. Not every step: a person may have named a
/// face or corrected a text that an older version of another one found.
const LOOKS_AGAIN: [&str; 3] = ["image.detect", "image.ocr", "see.happening"];

/// What earlier versions of a step found in a resource goes when a newer one has looked again: kept beside it, the
/// same thing would be there twice, and what the newer one no longer sees would stay. Files they made stay, and so does
/// what other steps' results hang off.
fn drop_older(db: &mut Db, rid: i64, step: &str, version: u32) -> Result<()> {
    if !LOOKS_AGAIN.contains(&step) {
        return Ok(());
    }
    for v in 1..version {
        let producer = s(format!("{step}@{v}"));
        db.execute(
            "DELETE FROM derivatives WHERE resource_id = ? AND producer = ? AND file IS NULL AND NOT EXISTS \
             (SELECT 1 FROM derivatives c WHERE c.parent_id = derivatives.id)",
            &[int(rid), producer.clone()],
        )?;
        db.execute(
            "DELETE FROM resource_facts WHERE resource_id = ? AND producer = ?",
            &[int(rid), producer],
        )?;
    }
    Ok(())
}

fn exists(db: &Db, rid: i64) -> Result<bool> {
    Ok(db
        .first("SELECT 1 FROM resources WHERE id = ?", &[int(rid)])?
        .is_some())
}

fn count(db: &Db, sql: &str, args: &[Py]) -> Result<i64> {
    Ok(db
        .first(sql, args)?
        .and_then(|r| r.values.first().and_then(as_i))
        .unwrap_or(0))
}

impl CatalogueOutputs {
    /// `derived`: where derivatives' files go (`<home>/derived`, or flows.json's `derived_dir`); `made`: where made
    /// things' files go (`<home>/made`, or `made_dir`).
    pub fn new(st: Arc<Store>, derived: DerivedStore, made: DerivedStore) -> CatalogueOutputs {
        CatalogueOutputs {
            st,
            derived,
            made,
            room: None,
            events: None,
        }
    }

    /// Where the events of what was committed go (`tag.added`).
    #[must_use]
    pub fn with_events(mut self, events: EventFn) -> CatalogueOutputs {
        self.events = Some(events);
        self
    }

    /// Room asked for before each commit's files are placed (the local storage limit).
    #[must_use]
    pub fn with_room(mut self, room: RoomFn) -> CatalogueOutputs {
        self.room = Some(room);
        self
    }

    fn kept(db: &Db, key: &str) -> Result<Option<Kept>> {
        let row = db.first("SELECT outputs FROM flow_memo WHERE key = ?", &[s(key)])?;
        let text = row
            .and_then(|r| r.values.into_iter().next())
            .map(|v| v.to_str());
        // (a row this build can't read is no hit: the step runs again and writes it anew)
        Ok(text.and_then(|t| serde_json::from_str::<Kept>(&t).ok()))
    }

    /// Whether what a memo row stands for is all still in the catalogue.
    fn whole(db: &Db, key: &str, k: &Kept) -> Result<bool> {
        let needs_from = k.derivatives > 0 || !k.texts.is_empty() || !k.children.is_empty();
        let Some(from) = k.from else {
            return Ok(!needs_from);
        };
        if !needs_from {
            return Ok(true);
        }
        if !exists(db, from)? {
            return Ok(false);
        }
        if k.derivatives > 0
            && count(
                db,
                "SELECT COUNT(*) FROM derivatives WHERE resource_id = ? AND memo = ?",
                &[int(from), s(key)],
            )? < k.derivatives
        {
            return Ok(false);
        }
        for part in k.texts.chunks(500) {
            let n = count(
                db,
                &format!(
                    "SELECT COUNT(*) FROM resource_text WHERE resource_id = ? AND id IN ({})",
                    db::marks(part.len())
                ),
                &std::iter::once(int(from))
                    .chain(part.iter().map(|i| int(*i)))
                    .collect::<Vec<_>>(),
            )?;
            if n < part.len() as i64 {
                return Ok(false);
            }
        }
        for c in &k.children {
            if db
                .first(
                    "SELECT 1 FROM resources WHERE id = ? AND parent_id = ?",
                    &[int(c.id), int(from)],
                )?
                .is_none()
            {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn lookup_py(&self, key: &MemoKey) -> Result<Option<Values>> {
        if !memo::is_key(key.as_str()) || !schema::here(&self.st)?.present() {
            return Ok(None);
        }
        self.st.with(|db| {
            let Some(k) = Self::kept(db, key.as_str())? else {
                return Ok(None);
            };
            if !Self::whole(db, key.as_str(), &k)? {
                return Ok(None);
            }
            for p in &k.parts {
                match Self::kept(db, p)? {
                    Some(pk) if Self::whole(db, p, &pk)? => {}
                    _ => return Ok(None),
                }
            }
            Ok(Some(k.values))
        })
    }

    /// A commit's files moved into the stores (outside the transaction: they are named by its rows).
    fn place(&self, c: &Commit) -> Result<Placed> {
        let Committed::Ran {
            outputs, work_dir, ..
        } = &c.what
        else {
            return Ok(Placed::default());
        };
        if outputs.derivatives.iter().all(|d| d.file.is_none())
            && outputs.children.iter().all(|ch| ch.path.is_none())
            && outputs.made.is_empty()
        {
            return Ok(Placed::default());
        }
        if let Some(room) = &self.room {
            let bytes: u64 = outputs
                .derivatives
                .iter()
                .filter_map(|d| d.file.as_ref())
                .chain(outputs.children.iter().filter_map(|ch| ch.path.as_ref()))
                .chain(outputs.made.iter().map(|m| &m.file))
                .filter_map(|f| in_work(work_dir, f).ok())
                .filter_map(|f| std::fs::metadata(f).ok())
                .map(|m| m.len())
                .sum();
            room(bytes)?;
        }
        let folder = self.folder_of(c);
        let mut out = Placed::default();
        // (derivatives' and found resources' files share the memo's folder: their names are told apart together)
        let files: Vec<Option<&PathBuf>> = outputs
            .derivatives
            .iter()
            .map(|d| d.file.as_ref().filter(|_| c.resource != NO_RESOURCE))
            .chain(outputs.children.iter().map(|ch| ch.path.as_ref()))
            .collect();
        let split = outputs.derivatives.len();
        for (i, (f, name)) in files.iter().zip(names_of(&files)).enumerate() {
            let stored = match (f, name) {
                (Some(f), Some(name)) => Some(self.derived.adopt_again(
                    &folder,
                    &name,
                    &in_work(work_dir, f)?,
                )?),
                (Some(f), None) => {
                    return Err(value_error(format!("{} has no file name", f.display())));
                }
                _ => None,
            };
            if i < split {
                out.derivatives.push(stored);
            } else {
                out.children.push(stored);
            }
        }
        let files: Vec<Option<&PathBuf>> = outputs.made.iter().map(|m| Some(&m.file)).collect();
        for (f, name) in files.iter().zip(names_of(&files)) {
            let (Some(f), Some(name)) = (f, name) else {
                return Err(value_error("a made thing has no file name"));
            };
            out.made.push(
                self.made
                    .adopt_again(&folder, &name, &in_work(work_dir, f)?)?,
            );
        }
        Ok(out)
    }

    /// The folder a commit's files go in: its memo key, or the item's own key when it isn't memoized.
    fn folder_of(&self, c: &Commit) -> MemoKey {
        match &c.memo {
            Some(k) if memo::is_key(k.as_str()) => k.clone(),
            _ => memo::for_item(c.run.as_str(), c.item, &c.shard),
        }
    }

    fn commit_py(&self, batch: &[Commit]) -> Result<Vec<Vec<i64>>> {
        if batch.is_empty() {
            return Ok(Vec::new());
        }
        schema::ensure(&self.st)?;
        // what the ledger has already (the engine stopped after our transaction, before its own): nothing written
        // again, its files left where they are (the engine clears its work folder)
        let keys: Vec<(RunId, i64)> = batch.iter().map(|c| (c.run.clone(), c.item)).collect();
        let taken: HashMap<(String, i64), Vec<i64>> = self
            .st
            .with(|db| ledger_rows(db, &keys))?
            .into_iter()
            .map(|l| ((l.run.0, l.item), l.children))
            .collect();
        let placed = batch
            .iter()
            .map(|c| match taken.contains_key(&(c.run.0.clone(), c.item)) {
                true => Ok(Placed::default()),
                false => self.place(c),
            })
            .collect::<Result<Vec<_>>>()?;
        let now = fusion_catalogue::clock::time();
        let mut added: Vec<metadata::Added> = Vec::new();
        let out = model::in_txn(&self.st, |db| {
            added.clear();
            let mut out = Vec::with_capacity(batch.len());
            for (c, files) in batch.iter().zip(placed) {
                if let Some(children) = taken.get(&(c.run.0.clone(), c.item)) {
                    out.push(children.clone());
                    continue;
                }
                let children = match &c.what {
                    Committed::Ran {
                        inputs,
                        outputs,
                        parts,
                        ..
                    } => self.ran(db, c, inputs, outputs, parts, files, &mut added)?,
                    Committed::Cached => self.cached(db, c, &mut added)?,
                };
                let vals = match &c.what {
                    Committed::Ran { outputs, .. } => s(to_text(&outputs.values)),
                    Committed::Cached => Py::None,
                };
                db.execute(
                    "INSERT OR REPLACE INTO flow_commits(run, item, node, resource_id, vals, memo, children, at) \
                     VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
                    &[
                        s(c.run.as_str()),
                        int(c.item),
                        s(c.node.as_str()),
                        int(c.resource),
                        vals,
                        opt_s(c.memo.as_ref().map(MemoKey::as_str)),
                        s(to_text(&children)),
                        Py::Float(now),
                    ],
                )?;
                out.push(children);
            }
            db.execute(
                "DELETE FROM flow_commits WHERE at < ?",
                &[Py::Float(now - LEDGER_KEPT_S)],
            )?;
            Ok(out)
        })?;
        if let Some(events) = &self.events {
            for a in &added {
                events(&a.event());
            }
        }
        Ok(out)
    }

    fn landed_py(&self, items: &[(RunId, i64)]) -> Result<Vec<Landed>> {
        if items.is_empty() || !schema::here(&self.st)?.has(6) {
            return Ok(Vec::new());
        }
        self.st.with(|db| ledger_rows(db, items))
    }

    /// A step that ran: its outputs, then its memo row.
    #[expect(
        clippy::too_many_arguments,
        reason = "a commit's parts, and the tags it added for the events"
    )]
    fn ran(
        &self,
        db: &mut Db,
        c: &Commit,
        inputs: &Value,
        outputs: &StepOutputs,
        parts: &[MemoKey],
        files: Placed,
        added: &mut Vec<metadata::Added>,
    ) -> Result<Vec<i64>> {
        let rid = c.resource;
        // a run with no resource (ADR-113): what it says of the resource has nowhere to go; what it finds is kept
        let none = rid == NO_RESOURCE;
        if !none && !exists(db, rid)? {
            return Ok(Vec::new()); // (forgotten while its step ran: nothing to keep)
        }
        let producer = producer_of(c);
        let folder = self.folder_of(c);
        let now = fusion_catalogue::clock::time();
        if !none && c.shard.is_empty() {
            drop_older(db, rid, &c.step, c.version)?;
        }
        // derivatives, then their parents (by their keys in these outputs)
        let mut made: Vec<(String, String, i64)> = Vec::new();
        for (i, d) in outputs.derivatives.iter().enumerate().filter(|_| !none) {
            let stored = files.derivatives.get(i).and_then(Option::as_ref);
            let mut nd = NewDerivative::new(rid, &d.kind, &d.key, &producer);
            nd.t0 = d.t0;
            nd.t1 = d.t1;
            nd.page = d.page;
            nd.boxed = d
                .r#box
                .map(|b| Py::List(b.iter().map(|x| Py::Float(*x)).collect()));
            nd.mime = d.mime.clone();
            nd.data = d.data.as_ref().map(py_of_json);
            nd.memo = Some(folder.as_str().to_string());
            if let Some(f) = stored {
                nd.file = Some(f.file.clone());
                nd.size = i64::try_from(f.size).ok();
                nd.digest = Some(f.digest.clone());
            }
            let id = model::add_derivative_in(db, &nd)?;
            // (its earlier text goes with the derivative it was read from)
            db.execute(
                "DELETE FROM resource_text WHERE derivative_id = ?",
                &[int(id)],
            )?;
            made.push((d.kind.clone(), d.key.clone(), id));
        }
        for (d, (_, _, id)) in outputs.derivatives.iter().zip(made.iter()) {
            let parent = d.parent.as_deref().and_then(|p| {
                named(&made, p, Some(*id)).or_else(|| earlier(db, rid, p).ok().flatten())
            });
            if let Some(parent) = parent {
                db.execute(
                    "UPDATE derivatives SET parent_id = ? WHERE id = ?",
                    &[int(parent), int(*id)],
                )?;
            }
        }
        let mut kept = Kept {
            values: outputs.values.clone(),
            from: Some(rid),
            derivatives: made.len() as i64,
            cost: outputs.cost,
            parts: parts.iter().map(|p| p.as_str().to_string()).collect(),
            ..Kept::default()
        };
        for f in outputs.facts.iter().filter(|_| !none) {
            let source = fact_source_name(f.source);
            model::write_facts_in(
                db,
                rid,
                source,
                &producer,
                &py_of_json(&f.data),
                f.confidence,
            )?;
            kept.facts.push(KeptFacts {
                source: source.to_string(),
                data: f.data.clone(),
                confidence: f.confidence,
            });
        }
        if let Some(m) = outputs.meta.as_ref().filter(|m| !none && !m.is_empty()) {
            added.extend(metadata::change_in(
                db,
                rid,
                m,
                &format!("step:{}", c.step),
            )?);
            kept.meta = Some(m.clone());
        }
        for t in outputs.texts.iter().filter(|_| !none) {
            let id = model::add_text_in(
                db,
                &NewText {
                    resource_id: rid,
                    derivative_id: t.derivative.as_deref().and_then(|k| named(&made, k, None)),
                    kind: t.kind.clone(),
                    t0: t.t0,
                    page: t.page,
                    lang: t.lang.clone(),
                    text: t.text.clone(),
                },
            )?;
            kept.texts.push(id);
        }
        let mut children = Vec::new();
        for (i, ch) in outputs.children.iter().enumerate() {
            let stored = files.children.get(i).and_then(Option::as_ref);
            let kind = Kind::parse(&ch.kind).unwrap_or(Kind::Other);
            let part = ch.part.clone().unwrap_or_else(|| format!("found:{i}"));
            let cid = match none {
                true => model::add_found_in(db, &part, kind, ch.name.as_deref())?,
                false => model::add_part_in(db, rid, &part, kind, ch.name.as_deref())?,
            };
            let (digest, size) = stored.as_ref().map_or((None, None), |f| {
                (Some(f.digest.clone()), i64::try_from(f.size).ok())
            });
            db.execute(
                "UPDATE resources SET mime = COALESCE(?, mime), digest = COALESCE(?, digest), size = COALESCE(?, size), \
                 updated = ? WHERE id = ?",
                &[
                    opt_s(ch.mime.as_deref()),
                    opt_s(digest.as_deref()),
                    size.map_or(Py::None, int),
                    Py::Float(now),
                    int(cid),
                ],
            )?;
            if let Some(f) = stored {
                let mut nd = NewDerivative::new(cid, "content", "", &producer);
                nd.mime = ch.mime.clone();
                nd.file = Some(f.file.clone());
                nd.size = i64::try_from(f.size).ok();
                nd.digest = Some(f.digest.clone());
                nd.memo = Some(folder.as_str().to_string());
                model::add_derivative_in(db, &nd)?;
            }
            if let Some(facts) = ch.facts.as_ref().filter(|f| f.is_object()) {
                model::write_facts_in(db, cid, "derived", &producer, &py_of_json(facts), None)?;
            }
            kept.children.push(KeptChild {
                id: cid,
                part,
                kind: kind.as_str().to_string(),
                name: ch.name.clone(),
                mime: ch.mime.clone(),
                digest,
                size,
            });
            children.push(cid);
        }
        for (m, stored) in outputs.made.iter().zip(files.made.iter()) {
            let kind = Kind::parse(&m.kind).unwrap_or(Kind::Other);
            let path = stored.path.to_string_lossy().into_owned();
            let name = stored
                .path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned());
            let ext = stored
                .path
                .extension()
                .map(|e| format!(".{}", e.to_string_lossy().to_ascii_lowercase()));
            let mut nr = model::NewResource::new(kind, model::Origin::Made);
            nr.path = Some(path);
            nr.name = name;
            nr.ext = ext;
            nr.size = i64::try_from(stored.size).ok();
            nr.digest = Some(stored.digest.clone());
            let made = model::add_in(db, &nr)?;
            db.execute(
                "INSERT INTO generations(resource_id, run_id, node, step, executor, model, prompt, params, inputs, seed, \
                 cost, consent, created) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                &[
                    int(made),
                    s(c.run.as_str()),
                    s(c.node.clone()),
                    s(producer.clone()),
                    s(m.executor.clone()),
                    opt_s(m.model.as_deref()),
                    opt_s(m.prompt.as_deref()),
                    m.params.as_ref().map_or(Py::None, |p| s(memo::canonical(p))),
                    s(memo::canonical(inputs)),
                    m.seed.map_or(Py::None, int),
                    m.cost.map_or(Py::None, Py::Float),
                    opt_s(m.consent.as_deref()),
                    Py::Float(now),
                ],
            )?;
        }
        if let Some(key) = c
            .memo
            .as_ref()
            .filter(|k| !none && memo::is_key(k.as_str()))
        {
            let outputs = serde_json::to_value(&kept).map_err(|e| value_error(e.to_string()))?;
            db.execute(
                "INSERT INTO flow_memo(key, step, version, inputs, shard, outputs, at) VALUES (?, ?, ?, ?, ?, ?, ?) \
                 ON CONFLICT(key) DO UPDATE SET step = excluded.step, version = excluded.version, \
                 inputs = excluded.inputs, shard = excluded.shard, outputs = excluded.outputs, at = excluded.at",
                &[
                    s(key.as_str()),
                    s(c.step.clone()),
                    int(i64::from(c.version)),
                    s(memo::canonical(inputs)),
                    s(c.shard.clone()),
                    s(memo::canonical(&outputs)),
                    Py::Float(now),
                ],
            )?;
        }
        Ok(children)
    }

    /// A memo hit: what the memo stands for, onto this resource (from the copy it was made on, and its shards').
    fn cached(
        &self,
        db: &mut Db,
        c: &Commit,
        added: &mut Vec<metadata::Added>,
    ) -> Result<Vec<i64>> {
        let rid = c.resource;
        let Some(key) = c.memo.as_ref().filter(|k| memo::is_key(k.as_str())) else {
            return Ok(Vec::new());
        };
        if !exists(db, rid)? {
            return Ok(Vec::new());
        }
        let Some(k) = Self::kept(db, key.as_str())? else {
            return Ok(Vec::new());
        };
        let producer = producer_of(c);
        let mut children = Vec::new();
        if k.from == Some(rid) {
            // (its own memo: everything is here already; what it found enters this run again)
            for ch in &k.children {
                if exists(db, ch.id)? {
                    children.push(ch.id);
                }
            }
            return Ok(children);
        }
        let from = k.from.unwrap_or(0);
        let map = clone_derivatives(db, from, rid, key.as_str())?;
        for f in &k.facts {
            model::write_facts_in(
                db,
                rid,
                &f.source,
                &producer,
                &py_of_json(&f.data),
                f.confidence,
            )?;
        }
        clone_texts(db, from, rid, &k.texts, &map)?;
        if let Some(m) = &k.meta {
            added.extend(metadata::change_in(
                db,
                rid,
                m,
                &format!("step:{}", c.step),
            )?);
        }
        for ch in &k.children {
            let kind = Kind::parse(&ch.kind).unwrap_or(Kind::Other);
            let cid = model::add_part_in(db, rid, &ch.part, kind, ch.name.as_deref())?;
            db.execute(
                "UPDATE resources SET mime = COALESCE(?, mime), digest = COALESCE(?, digest), size = COALESCE(?, size) \
                 WHERE id = ?",
                &[
                    opt_s(ch.mime.as_deref()),
                    opt_s(ch.digest.as_deref()),
                    ch.size.map_or(Py::None, int),
                    int(cid),
                ],
            )?;
            clone_derivatives(db, ch.id, cid, key.as_str())?;
            children.push(cid);
        }
        for p in &k.parts {
            if let Some(pk) = Self::kept(db, p)? {
                let pfrom = pk.from.unwrap_or(0);
                let pmap = clone_derivatives(db, pfrom, rid, p)?;
                for f in &pk.facts {
                    model::write_facts_in(
                        db,
                        rid,
                        &f.source,
                        &producer,
                        &py_of_json(&f.data),
                        f.confidence,
                    )?;
                }
                clone_texts(db, pfrom, rid, &pk.texts, &pmap)?;
            }
        }
        Ok(children)
    }
}

fn fact_source_name(f: FactSource) -> &'static str {
    match f {
        FactSource::User => "user",
        FactSource::Embedded => "embedded",
        FactSource::Sidecar => "sidecar",
        FactSource::Fs => "fs",
        FactSource::Derived => "derived",
        FactSource::Model => "model",
    }
}

/// The derivatives a memo key made on `from`, onto `to` (the same files; a row of the same kind, key and producer
/// there replaced), parents mapped: the old ids to the new.
fn clone_derivatives(db: &mut Db, from: i64, to: i64, key: &str) -> Result<HashMap<i64, i64>> {
    let mut map = HashMap::new();
    if from == to || from == 0 {
        return Ok(map);
    }
    let rows = db.all(
        "SELECT id, kind, key, producer, parent_id FROM derivatives WHERE resource_id = ? AND memo = ? ORDER BY id",
        &[int(from), s(key)],
    )?;
    if rows.is_empty() {
        return Ok(map);
    }
    db.execute(
        "INSERT INTO derivatives(resource_id, kind, key, producer, t0, t1, page, box, mime, file, size, digest, data, \
         parent_id, memo, created) SELECT ?, kind, key, producer, t0, t1, page, box, mime, file, size, digest, data, \
         NULL, memo, ? FROM derivatives WHERE resource_id = ? AND memo = ? \
         ON CONFLICT(resource_id, kind, key, producer) DO UPDATE SET t0 = excluded.t0, t1 = excluded.t1, \
         page = excluded.page, box = excluded.box, mime = excluded.mime, file = excluded.file, size = excluded.size, \
         digest = excluded.digest, data = excluded.data, parent_id = NULL, memo = excluded.memo, \
         created = excluded.created",
        &[int(to), Py::Float(fusion_catalogue::clock::time()), int(from), s(key)],
    )?;
    let new: HashMap<(String, String, String), i64> = db
        .all(
            "SELECT id, kind, key, producer FROM derivatives WHERE resource_id = ? AND memo = ?",
            &[int(to), s(key)],
        )?
        .into_iter()
        .filter_map(|r| {
            let v = r.values;
            Some((
                (v.get(1)?.to_str(), v.get(2)?.to_str(), v.get(3)?.to_str()),
                v.first().and_then(as_i)?,
            ))
        })
        .collect();
    for r in &rows {
        let v = &r.values;
        let (Some(old), Some(kind), Some(k), Some(producer)) =
            (v.first().and_then(as_i), v.get(1), v.get(2), v.get(3))
        else {
            continue;
        };
        if let Some(n) = new.get(&(kind.to_str(), k.to_str(), producer.to_str())) {
            map.insert(old, *n);
        }
    }
    for r in &rows {
        let v = &r.values;
        let (Some(old), Some(parent)) = (v.first().and_then(as_i), v.get(4).and_then(as_i)) else {
            continue;
        };
        let Some(n) = map.get(&old) else {
            continue;
        };
        // a parent in the same memo maps across; one another step made (a keyframe) is found on `to` by kind and key
        let np = match map.get(&parent) {
            Some(np) => Some(*np),
            None => {
                let named = db.first(
                    "SELECT kind, key FROM derivatives WHERE id = ?",
                    &[int(parent)],
                )?;
                match named {
                    Some(row) => {
                        let (k, x) = (
                            row.values.first().map(Py::to_str).unwrap_or_default(),
                            row.values.get(1).map(Py::to_str).unwrap_or_default(),
                        );
                        earlier(db, to, &format!("{k}:{x}"))?
                    }
                    None => None,
                }
            }
        };
        if let Some(np) = np {
            db.execute(
                "UPDATE derivatives SET parent_id = ? WHERE id = ?",
                &[int(np), int(*n)],
            )?;
        }
    }
    Ok(map)
}

/// Text a memo kept (rows of `from`), onto `to`, read from the cloned derivatives; a row it has already is kept once.
fn clone_texts(
    db: &mut Db,
    from: i64,
    to: i64,
    ids: &[i64],
    map: &HashMap<i64, i64>,
) -> Result<()> {
    if from == to || ids.is_empty() {
        return Ok(());
    }
    for part in ids.chunks(500) {
        let rows = db.dicts(
            &format!(
                "SELECT derivative_id, kind, t0, page, lang, text FROM resource_text WHERE resource_id = ? AND id IN ({}) \
                 ORDER BY id",
                db::marks(part.len())
            ),
            &std::iter::once(int(from)).chain(part.iter().map(|i| int(*i))).collect::<Vec<_>>(),
        )?;
        for r in rows {
            let derivative = db::i(db::at(&r, "derivative_id")).and_then(|d| map.get(&d).copied());
            let t = NewText {
                resource_id: to,
                derivative_id: derivative,
                kind: db::at(&r, "kind").to_str(),
                t0: fusion_reads::py::number(db::at(&r, "t0")),
                page: db::i(db::at(&r, "page")),
                lang: match db::at(&r, "lang") {
                    Py::None => None,
                    v => Some(v.to_str()),
                },
                text: db::at(&r, "text").to_str(),
            };
            let have = db
                .first(
                    "SELECT 1 FROM resource_text WHERE resource_id = ? AND kind = ? AND derivative_id IS ? AND \
                     page IS ? AND t0 IS ? AND text = ?",
                    &[
                        int(to),
                        s(t.kind.clone()),
                        t.derivative_id.map_or(Py::None, int),
                        t.page.map_or(Py::None, int),
                        t.t0.map_or(Py::None, Py::Float),
                        s(t.text.clone()),
                    ],
                )?
                .is_some();
            if !have {
                model::add_text_in(db, &t)?;
            }
        }
    }
    Ok(())
}

impl OutputStore for CatalogueOutputs {
    fn lookup(&self, key: &MemoKey) -> std::result::Result<Option<Values>, String> {
        self.lookup_py(key).map_err(said)
    }

    fn commit(&self, batch: &[Commit]) -> std::result::Result<Vec<Vec<i64>>, String> {
        self.commit_py(batch).map_err(said)
    }

    fn landed(&self, items: &[(RunId, i64)]) -> std::result::Result<Vec<Landed>, String> {
        self.landed_py(items).map_err(said)
    }
}

/// How long the commit ledger keeps a row: long past any restart that would ask for it.
const LEDGER_KEPT_S: f64 = 30.0 * 86_400.0;

fn to_text<T: Serialize>(v: &T) -> String {
    serde_json::to_string(v).unwrap_or_else(|_| "null".into())
}

/// The ledger's rows for these items (run, item), those it has.
fn ledger_rows(db: &Db, items: &[(RunId, i64)]) -> Result<Vec<Landed>> {
    let mut out = Vec::new();
    for (run, item) in items {
        let Some(row) = db.first(
            "SELECT vals, memo, children FROM flow_commits WHERE run = ? AND item = ?",
            &[s(run.as_str()), int(*item)],
        )?
        else {
            continue;
        };
        let v = row.values;
        let text = |i: usize| match v.get(i) {
            Some(Py::Str(t)) => Some(t.clone()),
            _ => None,
        };
        out.push(Landed {
            run: run.clone(),
            item: *item,
            values: text(0).and_then(|t| serde_json::from_str::<Values>(&t).ok()),
            memo: text(1).map(MemoKey),
            children: text(2)
                .and_then(|t| serde_json::from_str::<Vec<i64>>(&t).ok())
                .unwrap_or_default(),
        });
    }
    Ok(out)
}

// ------------------------------------------------------------------------------------------------ the resources

/// What a search found, kept a while (a run pages through it).
struct Found {
    at: Instant,
    media: Vec<i64>,
    resources: Vec<i64>,
}

/// How long a run's search is kept before it is asked again.
const SEARCH_KEPT: Duration = Duration::from_secs(600);
/// At most this many recordings and this many resources from a search.
const SEARCH_MOST: i64 = 10_000;

/// The engine's resources over the catalogue (fusion_flow's `Resources`).
pub struct CatalogueResources {
    st: Arc<Store>,
    searches: Mutex<HashMap<String, Arc<Found>>>,
}

/// Whether a resource of `kind` may be taken by `p`: false only when `p` surely refuses it (pages leave out what
/// can't match, never what can).
pub fn may_take(p: &Predicate, kind: &str) -> bool {
    fn tri(p: &Predicate, kind: &str) -> Option<bool> {
        match p {
            Predicate::Always => Some(true),
            Predicate::Kind { any } => Some(any.iter().any(|k| k.eq_ignore_ascii_case(kind))),
            Predicate::Not { of } => tri(of, kind).map(|b| !b),
            Predicate::All { of } => {
                let mut unknown = false;
                for q in of {
                    match tri(q, kind) {
                        Some(false) => return Some(false),
                        None => unknown = true,
                        Some(true) => {}
                    }
                }
                if unknown { None } else { Some(true) }
            }
            Predicate::Any { of } => {
                let mut unknown = false;
                for q in of {
                    match tri(q, kind) {
                        Some(true) => return Some(true),
                        None => unknown = true,
                        Some(false) => {}
                    }
                }
                if unknown { None } else { Some(false) }
            }
            _ => None,
        }
    }
    tri(p, kind) != Some(false)
}

fn recordings_wanted(takes: &Predicate) -> bool {
    may_take(takes, "audio") || may_take(takes, "video")
}

/// A number in a cursor object.
fn cur_i(c: Option<&Value>, k: &str) -> i64 {
    c.and_then(|c| c.get(k))
        .and_then(Value::as_i64)
        .unwrap_or(0)
}

fn cur_f(c: Option<&Value>, k: &str) -> f64 {
    c.and_then(|c| c.get(k))
        .and_then(Value::as_f64)
        .unwrap_or(0.0)
}

fn ids_of(rows: Vec<fusion_catalogue::sql::Row>) -> Vec<i64> {
    rows.into_iter()
        .filter_map(|r| r.values.first().and_then(as_i))
        .collect()
}

/// A JSON value from a column holding JSON text (as the catalogue keeps facts).
fn json_of(v: &Py) -> Option<Value> {
    match v {
        Py::Str(t) => serde_json::from_str(t).ok(),
        _ => None,
    }
}

fn py_json(v: &Py) -> Value {
    match v {
        Py::None => Value::Null,
        Py::Bool(b) => Value::Bool(*b),
        Py::Int(_) => as_i(v).map_or(Value::Null, Value::from),
        Py::Float(f) => serde_json::Number::from_f64(*f).map_or(Value::Null, Value::Number),
        Py::Str(t) => Value::String(t.clone()),
        other => pycompat::to_json(other),
    }
}

impl CatalogueResources {
    pub fn new(st: Arc<Store>) -> CatalogueResources {
        CatalogueResources {
            st,
            searches: Mutex::new(HashMap::new()),
        }
    }

    fn views_py(&self, ids: &[i64]) -> Result<Vec<ResourceView>> {
        let here = schema::here(&self.st)?;
        if ids.is_empty() || !here.present() {
            return Ok(Vec::new());
        }
        let mut found: HashMap<i64, ResourceView> = HashMap::new();
        for part in ids.chunks(500) {
            let marks = db::marks(part.len());
            let args = db::ints(part);
            let rows = db::all(
                &self.st,
                &format!(
                    "SELECT r.id, r.kind, r.origin, r.media_id, r.parent_id, COALESCE(m.path, r.path) AS path, \
                     COALESCE(m.name, r.name) AS name, COALESCE(m.ext, r.ext) AS ext, r.mime, \
                     COALESCE(m.size, r.size) AS size, r.digest, COALESCE(m.content_key, r.content_key) AS content_key, \
                     m.duration AS m_duration, m.dated AS m_dated, m.title AS m_title, m.has_video AS m_has_video, \
                     m.codec AS m_codec, m.sample_rate AS m_sample_rate, m.channels AS m_channels, \
                     m.format_name AS m_format_name FROM resources r LEFT JOIN media m ON m.id = r.media_id \
                     WHERE r.id IN ({marks})"
                ),
                &args,
            )?;
            for r in &rows {
                let Some(id) = db::i(db::at(r, "id")) else {
                    continue;
                };
                let text = |k: &str| match db::at(r, k) {
                    Py::None => None,
                    v => Some(v.to_str()),
                };
                let mut facts: BTreeMap<String, Fact> = BTreeMap::new();
                if db::i(db::at(r, "media_id")).is_some() {
                    // a recording's own facts, where no fact row has the key (below)
                    for (k, col, source) in [
                        ("duration", "m_duration", FactSource::Embedded),
                        ("title", "m_title", FactSource::Embedded),
                        ("dated", "m_dated", FactSource::Fs),
                        ("codec", "m_codec", FactSource::Embedded),
                        ("sample_rate", "m_sample_rate", FactSource::Embedded),
                        ("channels", "m_channels", FactSource::Embedded),
                        ("format_name", "m_format_name", FactSource::Embedded),
                    ] {
                        let v = py_json(db::at(r, col));
                        if !v.is_null() {
                            facts.insert(k.to_string(), Fact { value: v, source });
                        }
                    }
                    if let Some(v) = db::i(db::at(r, "m_has_video")) {
                        facts.insert(
                            "has_video".into(),
                            Fact {
                                value: Value::Bool(v == 1),
                                source: FactSource::Embedded,
                            },
                        );
                    }
                }
                found.insert(
                    id,
                    ResourceView {
                        id,
                        kind: db::at(r, "kind").to_str(),
                        origin: db::at(r, "origin").to_str(),
                        media_id: db::i(db::at(r, "media_id")),
                        parent_id: db::i(db::at(r, "parent_id")),
                        path: text("path"),
                        name: text("name"),
                        ext: text("ext").map(|e| e.trim_start_matches('.').to_ascii_lowercase()),
                        mime: text("mime"),
                        size: db::i(db::at(r, "size")).and_then(|n| u64::try_from(n).ok()),
                        digest: text("digest").filter(|d| !d.is_empty()),
                        content_key: text("content_key").filter(|d| !d.is_empty()),
                        facts,
                        collections: Vec::new(),
                    },
                );
            }
            // facts, best source first (then the newest, then by producer): each key from the best row that has it
            let mut rows: Vec<(i64, usize, f64, String, Option<FactSource>, Value)> = db::all(
                &self.st,
                &format!("SELECT resource_id, source, producer, data, at FROM resource_facts WHERE resource_id IN ({marks})"),
                &args,
            )?
            .into_iter()
            .filter_map(|r| {
                let source = db::at(&r, "source").to_str();
                Some((
                    db::i(db::at(&r, "resource_id"))?,
                    crate::model::Source::rank_of(&source),
                    fusion_reads::py::number(db::at(&r, "at")).unwrap_or(0.0),
                    db::at(&r, "producer").to_str(),
                    FactSource::parse(&source),
                    json_of(db::at(&r, "data"))?,
                ))
            })
            .collect();
            rows.sort_by(|a, b| {
                a.0.cmp(&b.0)
                    .then(a.1.cmp(&b.1))
                    .then(b.2.total_cmp(&a.2))
                    .then(a.3.cmp(&b.3))
            });
            let mut seen: HashMap<i64, std::collections::HashSet<String>> = HashMap::new();
            for (rid, _, _, _, source, data) in rows {
                let (Some(source), Some(view), Value::Object(map)) =
                    (source, found.get_mut(&rid), data)
                else {
                    continue;
                };
                let taken = seen.entry(rid).or_default();
                for (k, v) in map {
                    if taken.insert(k.clone()) {
                        view.facts.insert(k, Fact { value: v, source });
                    }
                }
            }
            // collections: a recording's members' lists, a resource's own (not excluded)
            for r in db::all(
                &self.st,
                &format!(
                    "SELECT r.id AS rid, c.collection_id AS cid FROM resources r JOIN collection_members c \
                     ON c.media_id = r.media_id WHERE r.id IN ({marks})"
                ),
                &args,
            )? {
                if let (Some(rid), Some(cid)) = (db::i(db::at(&r, "rid")), db::i(db::at(&r, "cid")))
                    && let Some(v) = found.get_mut(&rid)
                {
                    v.collections.push(cid);
                }
            }
            if here.has(4) {
                for r in db::all(
                    &self.st,
                    &format!(
                        "SELECT resource_id AS rid, collection_id AS cid FROM collection_resources \
                         WHERE resource_id IN ({marks}) AND how != 'excluded'"
                    ),
                    &args,
                )? {
                    if let (Some(rid), Some(cid)) =
                        (db::i(db::at(&r, "rid")), db::i(db::at(&r, "cid")))
                        && let Some(v) = found.get_mut(&rid)
                    {
                        v.collections.push(cid);
                    }
                }
            }
        }
        Ok(ids
            .iter()
            .filter_map(|i| {
                found.remove(i).map(|mut v| {
                    v.collections.sort_unstable();
                    v.collections.dedup();
                    v
                })
            })
            .collect())
    }

    /// Recordings (by media id, in order) as their resources.
    fn link(&self, media: &[i64]) -> Result<Vec<i64>> {
        Ok(model::for_media_many(&self.st, media)?
            .into_iter()
            .map(|(_, r)| r)
            .collect())
    }

    /// A page of two sources one after the other: recordings past `m` (`media`), then resources of their own past
    /// `x` (`resources`); the cursor `{"m", "x"}`.
    fn two_part(
        &self,
        cursor: Option<&Value>,
        limit: usize,
        media: Option<&dyn Fn(i64, usize) -> Result<Vec<i64>>>,
        resources: Option<&dyn Fn(i64, usize) -> Result<Vec<i64>>>,
    ) -> Result<Page> {
        let (mut m, mut x) = (cur_i(cursor, "m"), cur_i(cursor, "x"));
        let mut ids = Vec::new();
        let mut media_done = media.is_none()
            || cursor
                .and_then(|c| c.get("media_done"))
                .and_then(Value::as_bool)
                == Some(true);
        if !media_done && let Some(next) = media {
            let got = next(m, limit + 1)?;
            media_done = got.len() <= limit;
            let take: Vec<i64> = got.into_iter().take(limit).collect();
            if let Some(last) = take.last() {
                m = *last;
            }
            ids.extend(self.link(&take)?);
        }
        let mut done = media_done;
        if media_done && ids.len() < limit {
            done = match resources {
                Some(next) => {
                    let want = limit - ids.len();
                    let got = next(x, want + 1)?;
                    let more = got.len() > want;
                    let take: Vec<i64> = got.into_iter().take(want).collect();
                    if let Some(last) = take.last() {
                        x = *last;
                    }
                    ids.extend(take);
                    !more
                }
                None => true,
            };
        } else if media_done {
            done = false;
        }
        Ok(Page {
            ids,
            cursor: Some(json!({"m": m, "x": x, "media_done": media_done})),
            done,
        })
    }

    fn search(&self, q: &str) -> Result<Arc<Found>> {
        {
            let kept = self.searches.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(f) = kept.get(q).filter(|f| f.at.elapsed() < SEARCH_KEPT) {
                return Ok(f.clone());
            }
        }
        let st = &self.st;
        let mut media: Vec<i64> = Vec::new();
        let mut page = 1;
        loop {
            let mut params = pycompat::Dict::new();
            params.insert(s("q"), Py::List(vec![s(q)]));
            params.insert(s("per"), Py::List(vec![s("200")]));
            params.insert(s("page"), Py::List(vec![s(page.to_string())]));
            let mut query = fusion_reads::catalog::Query::from_params(&params)?;
            let res = fusion_reads::catalog::search(st, &mut query, false, 0)?;
            let rows = match fusion_reads::py::get_or_none(&res, "results") {
                Py::List(l) => l.clone(),
                _ => Vec::new(),
            };
            let n = rows.len();
            media.extend(
                rows.iter()
                    .filter_map(|r| db::i(fusion_reads::py::get_or_none(r, "id"))),
            );
            if n < 200 || media.len() as i64 >= SEARCH_MOST {
                break;
            }
            page += 1;
        }
        let mut resources: Vec<i64> = Vec::new();
        if schema::here(st)?.present() {
            let hits = crate::read::search(st, q, &[], crate::read::MAX_LIMIT)?;
            if let Py::List(hits) = fusion_reads::py::get_or_none(&hits, "hits") {
                for h in hits {
                    // (text found in a recording, a video's frames: by its recording, as the words found above)
                    match db::i(fusion_reads::py::get_or_none(h, "media_id")) {
                        Some(mid) => media.push(mid),
                        None => {
                            resources.extend(db::i(fusion_reads::py::get_or_none(h, "resource_id")))
                        }
                    }
                }
            }
        }
        media.sort_unstable();
        media.dedup();
        resources.sort_unstable();
        resources.dedup();
        let f = Arc::new(Found {
            at: Instant::now(),
            media,
            resources,
        });
        let mut kept = self.searches.lock().unwrap_or_else(|e| e.into_inner());
        kept.retain(|_, v| v.at.elapsed() < SEARCH_KEPT);
        kept.insert(q.to_string(), f.clone());
        Ok(f)
    }

    fn revision(&self) -> Result<String> {
        Ok(db::scalar(
            &self.st,
            "SELECT value FROM meta WHERE key = 'revision'",
            &[],
        )?
        .to_str())
    }

    fn page_py(
        &self,
        feed: &Feed,
        takes: &Predicate,
        cursor: Option<&Value>,
        limit: usize,
    ) -> Result<Page> {
        let limit = limit.max(1);
        let here = schema::here(&self.st)?;
        let st = self.st.clone();
        let own = here.present();
        let recordings = recordings_wanted(takes);
        match feed {
            Feed::Scope { scope } => match scope {
                Scope::All => {
                    let media = |after: i64, n: usize| -> Result<Vec<i64>> {
                        Ok(ids_of(st.with(|db| {
                            db.all(
                                "SELECT id FROM media WHERE id > ? ORDER BY id LIMIT ?",
                                &[int(after), int(n as i64)],
                            )
                        })?))
                    };
                    let resources = |after: i64, n: usize| -> Result<Vec<i64>> {
                        Ok(ids_of(st.with(|db| {
                            db.all(
                                "SELECT id FROM resources WHERE media_id IS NULL AND id > ? ORDER BY id LIMIT ?",
                                &[int(after), int(n as i64)],
                            )
                        })?))
                    };
                    self.two_part(
                        cursor,
                        limit,
                        recordings.then_some(&media as &dyn Fn(i64, usize) -> Result<Vec<i64>>),
                        own.then_some(&resources as &dyn Fn(i64, usize) -> Result<Vec<i64>>),
                    )
                }
                Scope::Collection { id } => {
                    let cid = *id;
                    let media = |after: i64, n: usize| -> Result<Vec<i64>> {
                        Ok(ids_of(st.with(|db| {
                            db.all(
                                "SELECT media_id FROM collection_members WHERE collection_id = ? AND media_id > ? \
                                 ORDER BY media_id LIMIT ?",
                                &[int(cid), int(after), int(n as i64)],
                            )
                        })?))
                    };
                    let resources = |after: i64, n: usize| -> Result<Vec<i64>> {
                        Ok(ids_of(st.with(|db| {
                            db.all(
                                "SELECT resource_id FROM collection_resources WHERE collection_id = ? AND \
                                 how != 'excluded' AND resource_id > ? ORDER BY resource_id LIMIT ?",
                                &[int(cid), int(after), int(n as i64)],
                            )
                        })?))
                    };
                    self.two_part(
                        cursor,
                        limit,
                        recordings.then_some(&media as &dyn Fn(i64, usize) -> Result<Vec<i64>>),
                        here.has(4)
                            .then_some(&resources as &dyn Fn(i64, usize) -> Result<Vec<i64>>),
                    )
                }
                Scope::Search { q } => {
                    if q.trim().is_empty() {
                        return Err(value_error("a search scope needs its words (q)"));
                    }
                    let found = self.search(q.trim())?;
                    let after = |list: &[i64], from: i64, n: usize| -> Vec<i64> {
                        list.iter().copied().filter(|i| *i > from).take(n).collect()
                    };
                    let media = |from: i64, n: usize| -> Result<Vec<i64>> {
                        Ok(after(&found.media, from, n))
                    };
                    let resources = |from: i64, n: usize| -> Result<Vec<i64>> {
                        Ok(after(&found.resources, from, n))
                    };
                    self.two_part(
                        cursor,
                        limit,
                        recordings.then_some(&media as &dyn Fn(i64, usize) -> Result<Vec<i64>>),
                        Some(&resources as &dyn Fn(i64, usize) -> Result<Vec<i64>>),
                    )
                }
                // (the engine pages these itself; a run with no resource has its one item from the engine too)
                Scope::Ids { .. } | Scope::None => Ok(Page {
                    ids: Vec::new(),
                    cursor: cursor.cloned(),
                    done: true,
                }),
            },
            Feed::ResourceAdded => {
                let x = cur_i(cursor, "x");
                if !own {
                    return Ok(Page {
                        ids: Vec::new(),
                        cursor: Some(json!({"x": x})),
                        done: false,
                    });
                }
                let ids = ids_of(st.with(|db| {
                    db.all(
                        "SELECT id FROM resources WHERE media_id IS NULL AND id > ? ORDER BY id LIMIT ?",
                        &[int(x), int(limit as i64)],
                    )
                })?);
                let x = ids.last().copied().unwrap_or(x);
                Ok(Page {
                    ids,
                    cursor: Some(json!({"x": x})),
                    done: false,
                })
            }
            Feed::MediaAdded => {
                let m = cur_i(cursor, "m");
                let media = ids_of(st.with(|db| {
                    db.all(
                        "SELECT id FROM media WHERE id > ? ORDER BY id LIMIT ?",
                        &[int(m), int(limit as i64)],
                    )
                })?);
                let m = media.last().copied().unwrap_or(m);
                // (a flow that takes no recordings: the cursor moves on, no link rows are made)
                let ids = if recordings {
                    self.link(&media)?
                } else {
                    Vec::new()
                };
                Ok(Page {
                    ids,
                    cursor: Some(json!({"m": m})),
                    done: false,
                })
            }
            Feed::MediaTranscribed => {
                let (u, m) = (cur_f(cursor, "u"), cur_i(cursor, "m"));
                let rev = self.revision()?;
                // nothing has changed since the last look that found nothing: no need to read the results again
                let unchanged = cursor
                    .and_then(|c| c.get("rev"))
                    .and_then(Value::as_str)
                    .is_some_and(|r| r == rev);
                if unchanged {
                    return Ok(Page {
                        ids: Vec::new(),
                        cursor: cursor.cloned(),
                        done: false,
                    });
                }
                let rows = st.with(|db| {
                    db.all(
                        "SELECT media_id, updated FROM results WHERE kind = 'ok' AND updated IS NOT NULL AND \
                         (updated > ? OR (updated = ? AND media_id > ?)) ORDER BY updated, media_id LIMIT ?",
                        &[Py::Float(u), Py::Float(u), int(m), int(limit as i64)],
                    )
                })?;
                let full = rows.len() >= limit;
                let mut last = (u, m);
                let mut media = Vec::with_capacity(rows.len());
                for r in &rows {
                    let (Some(mid), Some(at)) = (
                        r.values.first().and_then(as_i),
                        r.values.get(1).and_then(fusion_reads::py::number),
                    ) else {
                        continue;
                    };
                    media.push(mid);
                    last = (at, mid);
                }
                let ids = if recordings {
                    self.link(&media)?
                } else {
                    Vec::new()
                };
                // (the revision is kept only once this look has caught up: a full page means there may be more)
                let mut c = json!({"u": last.0, "m": last.1});
                if !full && let Some(o) = c.as_object_mut() {
                    o.insert("rev".into(), Value::String(rev));
                }
                Ok(Page {
                    ids,
                    cursor: Some(c),
                    done: false,
                })
            }
        }
    }

    fn head_py(&self, feed: &Feed) -> Result<Option<Value>> {
        Ok(match feed {
            Feed::Scope { .. } => None,
            Feed::ResourceAdded => {
                let x = if schema::here(&self.st)?.present() {
                    db::i(&db::scalar(
                        &self.st,
                        "SELECT MAX(id) FROM resources WHERE media_id IS NULL",
                        &[],
                    )?)
                    .unwrap_or(0)
                } else {
                    0
                };
                Some(json!({"x": x}))
            }
            Feed::MediaAdded => Some(
                json!({"m": db::i(&db::scalar(&self.st, "SELECT MAX(id) FROM media", &[])?).unwrap_or(0)}),
            ),
            Feed::MediaTranscribed => {
                let rev = self.revision()?;
                let row = db::one(
                    &self.st,
                    "SELECT media_id, updated FROM results WHERE kind = 'ok' AND updated IS NOT NULL \
                     ORDER BY updated DESC, media_id DESC LIMIT 1",
                    &[],
                )?;
                let (u, m) = row.map_or((0.0, 0), |r| {
                    (
                        fusion_reads::py::number(db::at(&r, "updated")).unwrap_or(0.0),
                        db::i(db::at(&r, "media_id")).unwrap_or(0),
                    )
                });
                Some(json!({"u": u, "m": m, "rev": rev}))
            }
        })
    }
}

impl Resources for CatalogueResources {
    fn views(&self, ids: &[i64]) -> std::result::Result<Vec<ResourceView>, String> {
        self.views_py(ids).map_err(said)
    }

    fn page(
        &self,
        feed: &Feed,
        takes: &Predicate,
        cursor: Option<&Value>,
        limit: usize,
    ) -> std::result::Result<Page, String> {
        self.page_py(feed, takes, cursor, limit).map_err(said)
    }

    fn head(&self, feed: &Feed) -> std::result::Result<Option<Value>, String> {
        self.head_py(feed).map_err(said)
    }
}
