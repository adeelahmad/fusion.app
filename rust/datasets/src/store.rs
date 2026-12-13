//! Datasets in the catalogue: making them, their versions (one draft at a time, then frozen for good), putting rows
//! in (content-addressed, with where they came from), the owner's decisions, freezing, and reading them back.
//!
//! A draft is where rows go: the newest version while it's a draft, else a new one started from the newest frozen
//! version (its rows copied with their splits, states and decisions, so a row decided before isn't asked about again).
//! Rows come in waiting for review; a decision keeps or drops them. Freezing takes the kept rows' (digest, split) into
//! the version's digest (rows.rs) and makes the version immutable; it's refused while rows wait, unless the owner says
//! to leave those out.

use std::collections::BTreeMap;

use fusion_catalogue::Store;
use fusion_catalogue::store::Db;
use fusion_config::{PyError, Result};
use pycompat::Py;
use serde_json::{Value, json};

use crate::rows::{Example, Row, version_digest};
use crate::schema;
use crate::sql::{
    Obj, f, get_f, get_i, get_json, get_s, i, in_txn, int, j, now, obj, objs, opt_i, opt_t, t,
};

/// The datasets Fusion knows from the start (the built-in flows' own): made with these words the first time rows go
/// into them.
pub const BUILT_IN: [(&str, &str, &str, &str); 1] = [(
    "work-tech-qa",
    "Work and tech Q&A (my voice)",
    "Questions and answers from what I said about work and technology in my recordings, with names, numbers and \
     addresses masked.",
    "sft",
)];

/// The member states.
pub const REVIEW: &str = "review";
pub const KEPT: &str = "kept";
pub const DROPPED: &str = "dropped";

pub fn value_error(m: impl Into<String>) -> PyError {
    PyError::new("ValueError", m)
}

pub fn lookup_error(m: impl Into<String>) -> PyError {
    PyError::new("LookupError", m)
}

/// A slug: 1-64 lower-case letters, digits, `-` and `_`, starting with a letter or digit. It never changes (a
/// dataset's pseudonyms are made from it).
pub fn slug_ok(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.chars()
            .next()
            .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        && s.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
}

#[derive(Clone, Debug, PartialEq)]
pub struct Dataset {
    pub id: i64,
    pub slug: String,
    pub title: String,
    pub row: Obj,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Version {
    pub id: i64,
    pub dataset_id: i64,
    pub version: i64,
    pub state: String,
    pub digest: Option<String>,
    pub row: Obj,
}

impl Version {
    pub fn frozen(&self) -> bool {
        self.state == "frozen"
    }
}

fn dataset_of(o: Obj) -> Dataset {
    Dataset {
        id: get_i(&o, "id").unwrap_or(0),
        slug: get_s(&o, "slug"),
        title: get_s(&o, "title"),
        row: o,
    }
}

fn version_of(o: Obj) -> Version {
    Version {
        id: get_i(&o, "id").unwrap_or(0),
        dataset_id: get_i(&o, "dataset_id").unwrap_or(0),
        version: get_i(&o, "version").unwrap_or(0),
        state: get_s(&o, "state"),
        digest: o.get("digest").and_then(Value::as_str).map(str::to_string),
        row: o,
    }
}

/// A dataset by its id or slug (None: no such dataset, or no datasets at all). Reads only.
pub fn find(st: &Store, which: &str) -> Result<Option<Dataset>> {
    if !schema::here(st)?.datasets() {
        return Ok(None);
    }
    st.with(|db| find_in(db, which))
}

fn find_in(db: &Db, which: &str) -> Result<Option<Dataset>> {
    let by_id = which.trim().parse::<i64>().ok();
    let o = match by_id {
        Some(id) => obj(db, "SELECT * FROM datasets WHERE id = ?", &[i(id)])?,
        None => obj(
            db,
            "SELECT * FROM datasets WHERE slug = ?",
            &[t(which.trim())],
        )?,
    };
    Ok(o.map(dataset_of))
}

/// A dataset by slug, made (with a built-in dataset's words, else the slug's) when it isn't there yet.
pub fn ensure_dataset(st: &Store, slug: &str) -> Result<Dataset> {
    if !slug_ok(slug) {
        return Err(value_error(format!(
            "'{slug}' can't be a dataset's name: use lower-case letters, digits, - and _"
        )));
    }
    schema::ensure(st)?;
    if let Some(d) = st.with(|db| find_in(db, slug))? {
        return Ok(d);
    }
    let (title, description, task) = BUILT_IN
        .iter()
        .find(|b| b.0 == slug)
        .map_or((slug.to_string(), None, None), |b| {
            (b.1.to_string(), Some(b.2), Some(b.3))
        });
    in_txn(st, |db| {
        let now = now();
        db.execute(
            "INSERT OR IGNORE INTO datasets(slug, title, description, task, created, updated) VALUES (?, ?, ?, ?, ?, ?)",
            &[t(slug), t(&title), opt_t(description), opt_t(task), f(now), f(now)],
        )?;
        Ok(())
    })?;
    st.with(|db| find_in(db, slug))?
        .ok_or_else(|| PyError::new("RuntimeError", format!("the dataset '{slug}' wasn't made")))
}

/// A new dataset (refused when the slug is taken).
pub fn create(
    st: &Store,
    slug: &str,
    title: &str,
    description: Option<&str>,
    task: Option<&str>,
    license: Option<&str>,
) -> Result<Dataset> {
    if !slug_ok(slug) {
        return Err(value_error(format!(
            "'{slug}' can't be a dataset's name: use lower-case letters, digits, - and _ (64 at most)"
        )));
    }
    schema::ensure(st)?;
    if st.with(|db| find_in(db, slug))?.is_some() {
        return Err(PyError::new(
            "FileExistsError",
            format!("there's a dataset '{slug}' already"),
        ));
    }
    let title = if title.trim().is_empty() {
        slug
    } else {
        title.trim()
    };
    in_txn(st, |db| {
        let now = now();
        db.execute(
            "INSERT INTO datasets(slug, title, description, task, license, created, updated) VALUES (?, ?, ?, ?, ?, ?, ?)",
            &[t(slug), t(title), opt_t(description), opt_t(task), opt_t(license), f(now), f(now)],
        )?;
        Ok(())
    })?;
    st.with(|db| find_in(db, slug))?
        .ok_or_else(|| PyError::new("RuntimeError", format!("the dataset '{slug}' wasn't made")))
}

/// Changes a dataset's words (title, description, task, license, card); its slug never changes.
pub fn update(st: &Store, id: i64, changes: &Obj) -> Result<()> {
    const FIELDS: [&str; 5] = ["title", "description", "task", "license", "card"];
    in_txn(st, |db| {
        for (k, v) in changes {
            if !FIELDS.contains(&k.as_str()) {
                return Err(value_error(if k == "slug" {
                    "a dataset's slug never changes (its pseudonyms are made from it): make a new dataset instead"
                        .to_string()
                } else {
                    format!("{k} isn't one of a dataset's words ({})", FIELDS.join(", "))
                }));
            }
            let val = match v {
                Value::Null => Py::None,
                Value::String(s) if k == "title" && s.trim().is_empty() => {
                    return Err(value_error("a dataset's title can't be empty"));
                }
                Value::String(s) => t(s.trim()),
                _ => return Err(value_error(format!("{k}: text"))),
            };
            db.execute(
                &format!("UPDATE datasets SET {k} = ?, updated = ? WHERE id = ?"),
                &[val, f(now()), i(id)],
            )?;
        }
        Ok(())
    })
}

/// A dataset gone, with its versions, members, decisions and exports' rows; rows no version holds any more go too
/// (the exported files stay where they are).
pub fn delete(st: &Store, id: i64) -> Result<bool> {
    in_txn(st, |db| {
        let n = db
            .execute("DELETE FROM datasets WHERE id = ?", &[i(id)])?
            .rowcount;
        db.execute(
            "DELETE FROM dataset_rows WHERE id NOT IN (SELECT row_id FROM dataset_members)",
            &[],
        )?;
        Ok(n > 0)
    })
}

/// Every dataset, newest first, each with its newest version's state and counts.
pub fn list(st: &Store) -> Result<Vec<Value>> {
    if !schema::here(st)?.datasets() {
        return Ok(Vec::new());
    }
    st.with(|db| {
        let all = objs(
            db,
            "SELECT * FROM datasets ORDER BY updated DESC, id DESC",
            &[],
        )?;
        let mut out = Vec::new();
        for d in all {
            let id = get_i(&d, "id").unwrap_or(0);
            let latest = obj(
                db,
                "SELECT * FROM dataset_versions WHERE dataset_id = ? ORDER BY version DESC LIMIT 1",
                &[i(id)],
            )?
            .map(version_of);
            let versions = int(
                db,
                "SELECT COUNT(*) FROM dataset_versions WHERE dataset_id = ?",
                &[i(id)],
            )?;
            let mut v = dataset_json(&d);
            if let Some(o) = v.as_object_mut() {
                o.insert("versions".into(), json!(versions.unwrap_or(0)));
                o.insert(
                    "latest".into(),
                    match &latest {
                        Some(l) => version_json(l, Some(counts_in(db, l.id)?)),
                        None => Value::Null,
                    },
                );
            }
            out.push(v);
        }
        Ok(out)
    })
}

pub fn dataset_json(d: &Obj) -> Value {
    json!({
        "id": get_i(d, "id"), "slug": get_s(d, "slug"), "title": get_s(d, "title"),
        "description": d.get("description").cloned().unwrap_or(Value::Null),
        "task": d.get("task").cloned().unwrap_or(Value::Null),
        "license": d.get("license").cloned().unwrap_or(Value::Null),
        "card": d.get("card").cloned().unwrap_or(Value::Null),
        "created": get_f(d, "created"), "updated": get_f(d, "updated"),
    })
}

pub fn version_json(v: &Version, counts: Option<Value>) -> Value {
    json!({
        "id": v.id, "version": v.version, "state": v.state, "digest": v.digest,
        "parent": get_i(&v.row, "parent_id"),
        "recipe": get_json(&v.row, "recipe", json!({})),
        "counts": counts.unwrap_or_else(|| get_json(&v.row, "counts", json!({}))),
        "note": v.row.get("note").cloned().unwrap_or(Value::Null),
        "created": get_f(&v.row, "created"), "frozen": get_f(&v.row, "frozen"),
    })
}

/// A version's rows by state and split: `{kept, dropped, review, total, splits: {train: n, ...}}` (splits of the kept).
pub fn counts_in(db: &Db, version_id: i64) -> Result<Value> {
    let rows = objs(
        db,
        "SELECT state, split, COUNT(*) AS n FROM dataset_members WHERE version_id = ? GROUP BY state, split",
        &[i(version_id)],
    )?;
    let mut by_state: BTreeMap<String, i64> = BTreeMap::new();
    let mut splits: BTreeMap<String, i64> = BTreeMap::new();
    let mut total = 0;
    for r in rows {
        let n = get_i(&r, "n").unwrap_or(0);
        total += n;
        *by_state.entry(get_s(&r, "state")).or_default() += n;
        if get_s(&r, "state") == KEPT {
            *splits.entry(get_s(&r, "split")).or_default() += n;
        }
    }
    Ok(json!({
        "kept": by_state.get(KEPT).copied().unwrap_or(0),
        "dropped": by_state.get(DROPPED).copied().unwrap_or(0),
        "review": by_state.get(REVIEW).copied().unwrap_or(0),
        "total": total, "splits": splits,
    }))
}

pub fn counts(st: &Store, version_id: i64) -> Result<Value> {
    st.with(|db| counts_in(db, version_id))
}

/// A dataset's versions, newest first.
pub fn versions(st: &Store, dataset_id: i64) -> Result<Vec<Version>> {
    st.with(|db| {
        Ok(objs(
            db,
            "SELECT * FROM dataset_versions WHERE dataset_id = ? ORDER BY version DESC",
            &[i(dataset_id)],
        )?
        .into_iter()
        .map(version_of)
        .collect())
    })
}

/// One of a dataset's versions by its number.
pub fn version(st: &Store, dataset_id: i64, n: i64) -> Result<Option<Version>> {
    st.with(|db| {
        Ok(obj(
            db,
            "SELECT * FROM dataset_versions WHERE dataset_id = ? AND version = ?",
            &[i(dataset_id), i(n)],
        )?
        .map(version_of))
    })
}

/// The dataset's draft, in an open transaction (the caller's): the newest version while it's a draft, else a new one
/// from the newest frozen version, its members copied (decisions carry over).
fn draft_in(db: &mut Db, dataset_id: i64, recipe_run: Option<&Value>) -> Result<Version> {
    // (a write first, so this transaction holds the catalogue's write lock while it looks)
    db.execute(
        "UPDATE datasets SET updated = ? WHERE id = ?",
        &[f(now()), i(dataset_id)],
    )?;
    let latest = obj(
        db,
        "SELECT * FROM dataset_versions WHERE dataset_id = ? ORDER BY version DESC LIMIT 1",
        &[i(dataset_id)],
    )?
    .map(version_of);
    let v = match latest {
        Some(v) if !v.frozen() => v,
        other => {
            let (n, parent) = match &other {
                Some(p) => (p.version + 1, Some(p.id)),
                None => (1, None),
            };
            let recipe = json!({"from": other.as_ref().map(|p| p.version), "runs": []});
            let id = db
                .execute(
                    "INSERT INTO dataset_versions(dataset_id, version, parent_id, state, recipe, created) \
                     VALUES (?, ?, ?, 'draft', ?, ?)",
                    &[i(dataset_id), i(n), opt_i(parent), j(&recipe), f(now())],
                )?
                .lastrowid;
            if let Some(p) = parent {
                db.execute(
                    "INSERT INTO dataset_members(version_id, row_id, seq, split, state, resource_id, note) \
                     SELECT ?, row_id, seq, split, state, resource_id, note FROM dataset_members WHERE version_id = ?",
                    &[i(id), i(p)],
                )?;
            }
            obj(db, "SELECT * FROM dataset_versions WHERE id = ?", &[i(id)])?
                .map(version_of)
                .ok_or_else(|| PyError::new("RuntimeError", "the new draft wasn't made"))?
        }
    };
    if let Some(run) = recipe_run {
        let mut recipe = get_json(&v.row, "recipe", json!({}));
        if !recipe.is_object() {
            recipe = json!({});
        }
        let runs = recipe
            .as_object_mut()
            .map(|o| o.entry("runs").or_insert_with(|| json!([])));
        if let Some(Value::Array(rs)) = runs
            && !rs.contains(run)
        {
            rs.push(run.clone());
            db.execute(
                "UPDATE dataset_versions SET recipe = ? WHERE id = ?",
                &[j(&recipe), i(v.id)],
            )?;
        }
    }
    Ok(v)
}

/// A new draft, from the newest version or the frozen version `from` (refused while the dataset has a draft).
pub fn new_version(
    st: &Store,
    dataset_id: i64,
    from: Option<i64>,
    note: Option<&str>,
) -> Result<Version> {
    in_txn(st, |db| {
        db.execute(
            "UPDATE datasets SET updated = ? WHERE id = ?",
            &[f(now()), i(dataset_id)],
        )?;
        if let Some(d) = obj(
            db,
            "SELECT version FROM dataset_versions WHERE dataset_id = ? AND state = 'draft' ORDER BY version DESC LIMIT 1",
            &[i(dataset_id)],
        )? {
            return Err(PyError::new(
                "FileExistsError",
                format!(
                    "version {} is a draft already: freeze it first",
                    get_i(&d, "version").unwrap_or(0)
                ),
            ));
        }
        let parent = match from {
            Some(n) => Some(
                obj(
                    db,
                    "SELECT * FROM dataset_versions WHERE dataset_id = ? AND version = ?",
                    &[i(dataset_id), i(n)],
                )?
                .map(version_of)
                .ok_or_else(|| lookup_error(format!("no version {n}")))?,
            ),
            None => obj(
                db,
                "SELECT * FROM dataset_versions WHERE dataset_id = ? ORDER BY version DESC LIMIT 1",
                &[i(dataset_id)],
            )?
            .map(version_of),
        };
        let n = int(
            db,
            "SELECT COALESCE(MAX(version), 0) + 1 FROM dataset_versions WHERE dataset_id = ?",
            &[i(dataset_id)],
        )?
        .unwrap_or(1);
        let recipe = json!({"from": parent.as_ref().map(|p| p.version), "runs": []});
        let id = db
            .execute(
                "INSERT INTO dataset_versions(dataset_id, version, parent_id, state, recipe, note, created) \
                 VALUES (?, ?, ?, 'draft', ?, ?, ?)",
                &[i(dataset_id), i(n), opt_i(parent.as_ref().map(|p| p.id)), j(&recipe), opt_t(note), f(now())],
            )?
            .lastrowid;
        if let Some(p) = &parent {
            db.execute(
                "INSERT INTO dataset_members(version_id, row_id, seq, split, state, resource_id, note) \
                 SELECT ?, row_id, seq, split, state, resource_id, note FROM dataset_members WHERE version_id = ?",
                &[i(id), i(p.id)],
            )?;
        }
        obj(db, "SELECT * FROM dataset_versions WHERE id = ?", &[i(id)])?
            .map(version_of)
            .ok_or_else(|| PyError::new("RuntimeError", "the new version wasn't made"))
    })
}

/// Where staged rows came from: the resource (and recording) whose run made them (0: none, the rows aren't made
/// from the library), the run and its flow.
#[derive(Clone, Debug, Default)]
pub struct Origin {
    pub resource_id: i64,
    pub media_id: Option<i64>,
    pub run: Option<String>,
    pub flow: Option<String>,
}

/// What staging did: the dataset, the draft's number and id, and each example's member state and split there.
#[derive(Clone, Debug, Default)]
pub struct Staged {
    pub dataset: String,
    pub version: i64,
    pub version_id: i64,
    /// digest -> (state, split)
    pub members: BTreeMap<String, (String, String)>,
    /// Rows new to the draft.
    pub added: usize,
}

/// Examples put into the dataset's draft: each row stored once (by digest) with where it came from; a row new to the
/// draft becomes a member in `state` with the example's split (train when it has none); one already there keeps its
/// state and split (a row dropped before stays dropped).
pub fn stage(
    st: &Store,
    slug: &str,
    examples: &[Example],
    origin: &Origin,
    state: &str,
) -> Result<Staged> {
    let d = ensure_dataset(st, slug)?;
    let run = origin
        .run
        .as_ref()
        .map(|r| json!({"run": r, "flow": origin.flow}));
    // 0: rows made from no resource of the library (a model writing about a topic in general, ADR-092)
    let resource = (origin.resource_id > 0).then_some(origin.resource_id);
    in_txn(st, |db| {
        let v = draft_in(db, d.id, run.as_ref())?;
        let mut seq = int(
            db,
            "SELECT COALESCE(MAX(seq), 0) FROM dataset_members WHERE version_id = ?",
            &[i(v.id)],
        )?
        .unwrap_or(0);
        let mut out = Staged {
            dataset: d.slug.clone(),
            version: v.version,
            version_id: v.id,
            ..Staged::default()
        };
        let now = now();
        for e in examples {
            let row = &e.row;
            let source = json!({
                "resource": origin.resource_id, "media": origin.media_id,
                "idx0": e.at.idx0, "idx1": e.at.idx1, "t0": e.at.t0, "t1": e.at.t1,
                "steps": e.trace.steps, "models": e.trace.models, "run": origin.run, "flow": origin.flow,
            });
            db.execute(
                "INSERT OR IGNORE INTO dataset_rows(digest, kind, input, output, data, source, pii, created) \
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
                &[
                    t(&e.digest),
                    t(&row.kind),
                    t(&row.input),
                    t(&row.output),
                    j(&row.to_value()["data"]),
                    j(&source),
                    j(&row.to_value()["pii"]),
                    f(now),
                ],
            )?;
            let row_id = int(
                db,
                "SELECT id FROM dataset_rows WHERE digest = ?",
                &[t(&e.digest)],
            )?
            .ok_or_else(|| PyError::new("RuntimeError", "a row wasn't stored"))?;
            db.execute(
                "INSERT OR IGNORE INTO dataset_provenance(row_id, resource_id, media_id, idx0, idx1, t0, t1, steps, \
                 models, run, flow, created) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                &[
                    i(row_id),
                    opt_i(resource),
                    opt_i(origin.media_id),
                    opt_i(e.at.idx0),
                    opt_i(e.at.idx1),
                    e.at.t0.map_or(Py::None, f),
                    e.at.t1.map_or(Py::None, f),
                    j(&json!(e.trace.steps)),
                    j(&json!(e.trace.models)),
                    opt_t(origin.run.as_deref()),
                    opt_t(origin.flow.as_deref()),
                    f(now),
                ],
            )?;
            let had = obj(
                db,
                "SELECT state, split FROM dataset_members WHERE version_id = ? AND row_id = ?",
                &[i(v.id), i(row_id)],
            )?;
            let (state_now, split_now) = match had {
                Some(m) => (get_s(&m, "state"), get_s(&m, "split")),
                None => {
                    seq += 1;
                    let split = e.split.clone().unwrap_or_else(|| "train".to_string());
                    db.execute(
                        "INSERT INTO dataset_members(version_id, row_id, seq, split, state, resource_id) VALUES (?, ?, ?, ?, ?, ?)",
                        &[i(v.id), i(row_id), i(seq), t(&split), t(state), opt_i(resource)],
                    )?;
                    if state != REVIEW {
                        db.execute(
                            "INSERT INTO dataset_reviews(dataset_id, version_id, row_id, resource_id, decision, by, note, at) \
                             VALUES (?, ?, ?, ?, ?, 'flow', 'put in by the flow without a review', ?)",
                            &[i(d.id), i(v.id), i(row_id), opt_i(resource), t(if state == KEPT { "keep" } else { "drop" }), f(now)],
                        )?;
                    }
                    out.added += 1;
                    (state.to_string(), split)
                }
            };
            out.members.insert(e.digest.clone(), (state_now, split_now));
        }
        Ok(out)
    })
}

/// The member states of these rows (by digest) in a version: digest -> (state, split); rows not in it are left out.
pub fn member_states(
    st: &Store,
    version_id: i64,
    digests: &[String],
) -> Result<BTreeMap<String, (String, String)>> {
    st.with(|db| {
        let mut out = BTreeMap::new();
        for d in digests {
            if let Some(m) = obj(
                db,
                "SELECT m.state, m.split FROM dataset_members m JOIN dataset_rows r ON r.id = m.row_id \
                 WHERE m.version_id = ? AND r.digest = ?",
                &[i(version_id), t(d)],
            )? {
                out.insert(d.clone(), (get_s(&m, "state"), get_s(&m, "split")));
            }
        }
        Ok(out)
    })
}

/// A decision on a row.
#[derive(Clone, Debug)]
pub struct Decision {
    /// The row's id or digest.
    pub row: String,
    pub keep: bool,
    pub note: Option<String>,
}

/// What a decision did: rows changed, and the resources whose rows in the version are all decided now.
#[derive(Clone, Debug, Default)]
pub struct Decided {
    pub changed: usize,
    pub resources: Vec<i64>,
}

fn row_id_in(db: &Db, version_id: i64, which: &str) -> Result<Option<i64>> {
    let w = which.trim();
    let id = match w.parse::<i64>() {
        Ok(n) => Some(n),
        Err(_) => int(db, "SELECT id FROM dataset_rows WHERE digest = ?", &[t(w)])?,
    };
    let Some(id) = id else { return Ok(None) };
    int(
        db,
        "SELECT row_id FROM dataset_members WHERE version_id = ? AND row_id = ?",
        &[i(version_id), i(id)],
    )
}

/// The owner's decisions on rows of a draft (`by` who decided: owner, gate, flow, freeze), and on what's left of a
/// resource's rows waiting (`rest`: keep or drop them all). Refused on a frozen version.
pub fn decide(
    st: &Store,
    version: &Version,
    decisions: &[Decision],
    rest: Option<(i64, bool)>,
    by: &str,
) -> Result<Decided> {
    if version.frozen() {
        return Err(PyError::new(
            "PermissionError",
            format!(
                "version {} is frozen: its rows can't change (make a new version)",
                version.version
            ),
        ));
    }
    in_txn(st, |db| {
        db.execute(
            "UPDATE dataset_versions SET note = note WHERE id = ?",
            &[i(version.id)],
        )?;
        let now = now();
        let mut out = Decided::default();
        let mut touched: Vec<i64> = Vec::new();
        let mut put = |db: &mut Db, row_id: i64, keep: bool, note: Option<&str>| -> Result<()> {
            let res = int(
                db,
                "SELECT resource_id FROM dataset_members WHERE version_id = ? AND row_id = ?",
                &[i(version.id), i(row_id)],
            )?;
            let state = if keep { KEPT } else { DROPPED };
            let n = db
                .execute(
                    "UPDATE dataset_members SET state = ?, note = ? WHERE version_id = ? AND row_id = ? AND state <> ?",
                    &[t(state), opt_t(note), i(version.id), i(row_id), t(state)],
                )?
                .rowcount;
            if n > 0 {
                db.execute(
                    "INSERT INTO dataset_reviews(dataset_id, version_id, row_id, resource_id, decision, by, note, at) \
                     VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
                    &[i(version.dataset_id), i(version.id), i(row_id), opt_i(res), t(if keep { "keep" } else { "drop" }), t(by), opt_t(note), f(now)],
                )?;
                out.changed += 1;
                if let Some(r) = res
                    && !touched.contains(&r)
                {
                    touched.push(r);
                }
            }
            Ok(())
        };
        for d in decisions {
            let Some(row_id) = row_id_in(db, version.id, &d.row)? else {
                return Err(lookup_error(format!(
                    "no row {} in version {}",
                    d.row, version.version
                )));
            };
            put(db, row_id, d.keep, d.note.as_deref())?;
        }
        if let Some((resource, keep)) = rest {
            let waiting: Vec<i64> = objs(
                db,
                "SELECT row_id FROM dataset_members WHERE version_id = ? AND resource_id = ? AND state = 'review'",
                &[i(version.id), i(resource)],
            )?
            .iter()
            .filter_map(|o| get_i(o, "row_id"))
            .collect();
            for row_id in waiting {
                put(
                    db,
                    row_id,
                    keep,
                    Some(if keep {
                        "kept with the rest of its recording"
                    } else {
                        "dropped with the rest of its recording"
                    }),
                )?;
            }
            if !touched.contains(&resource) {
                touched.push(resource);
            }
        }
        for r in touched {
            let left = int(
                db,
                "SELECT COUNT(*) FROM dataset_members WHERE version_id = ? AND resource_id = ? AND state = 'review'",
                &[i(version.id), i(r)],
            )?
            .unwrap_or(0);
            if left == 0 {
                out.resources.push(r);
            }
        }
        Ok(out)
    })
}

/// A version's kept rows' (digest, split), for its digest.
fn kept_in(db: &Db, version_id: i64) -> Result<Vec<(String, String)>> {
    Ok(objs(
        db,
        "SELECT r.digest, m.split FROM dataset_members m JOIN dataset_rows r ON r.id = m.row_id \
         WHERE m.version_id = ? AND m.state = 'kept'",
        &[i(version_id)],
    )?
    .iter()
    .map(|o| (get_s(o, "digest"), get_s(o, "split")))
    .collect())
}

/// A row a refine brings back (ADR-056): the row, its split and state, and the row it was made from (its digest).
#[derive(Clone, Debug, PartialEq)]
pub struct Refined {
    pub row: Row,
    pub split: String,
    pub state: String,
    pub from: Option<String>,
}

/// What a refine did to a version: rows as they were, changed, new, and left out.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RefineCounts {
    pub same: usize,
    pub changed: usize,
    pub added: usize,
    pub removed: usize,
}

impl RefineCounts {
    pub fn to_json(&self) -> Value {
        json!({"same": self.same, "changed": self.changed, "added": self.added, "removed": self.removed})
    }
}

/// The rows a refine brought back as a version of their own (ADR-056). Version `from` was opened: when it's the
/// dataset's draft, the draft's rows become these (a draft can change); when it's frozen, a new draft holds them
/// (refused while the dataset has another draft). Every row is stored once by its digest; a row made from another
/// keeps that row's provenance (the recordings and lines it came from) and its member's resource; a row left out is
/// a decision (`drop`, by the owner, "left out in <how>"). `refine` (what was done: the operations, the script) goes
/// into the version's recipe, under `refine`, a list, newest last.
pub fn refined_version(
    st: &Store,
    dataset_id: i64,
    from: i64,
    rows: &[Refined],
    refine: &Value,
    how: &str,
) -> Result<(Version, RefineCounts)> {
    crate::schema::ensure(st)?;
    in_txn(st, |db| {
        db.execute(
            "UPDATE datasets SET updated = ? WHERE id = ?",
            &[f(now()), i(dataset_id)],
        )?;
        let opened = obj(
            db,
            "SELECT * FROM dataset_versions WHERE dataset_id = ? AND version = ?",
            &[i(dataset_id), i(from)],
        )?
        .map(version_of)
        .ok_or_else(|| lookup_error(format!("no version {from}")))?;
        let draft = obj(
            db,
            "SELECT * FROM dataset_versions WHERE dataset_id = ? AND state = 'draft' ORDER BY version DESC LIMIT 1",
            &[i(dataset_id)],
        )?
        .map(version_of);
        // the members as they were, by digest: (row id, resource)
        let before: BTreeMap<String, (i64, Option<i64>, String, String)> = objs(
            db,
            "SELECT r.digest, m.row_id, m.resource_id, m.split, m.state FROM dataset_members m \
             JOIN dataset_rows r ON r.id = m.row_id WHERE m.version_id = ?",
            &[i(opened.id)],
        )?
        .iter()
        .map(|o| {
            (
                get_s(o, "digest"),
                (
                    get_i(o, "row_id").unwrap_or(0),
                    get_i(o, "resource_id"),
                    get_s(o, "split"),
                    get_s(o, "state"),
                ),
            )
        })
        .collect();
        let target = if !opened.frozen() {
            db.execute(
                "DELETE FROM dataset_members WHERE version_id = ?",
                &[i(opened.id)],
            )?;
            opened.clone()
        } else {
            if let Some(d) = &draft {
                return Err(PyError::new(
                    "FileExistsError",
                    format!(
                        "version {} is a draft already: freeze it (or refine the draft itself) first",
                        d.version
                    ),
                ));
            }
            let n = int(
                db,
                "SELECT COALESCE(MAX(version), 0) + 1 FROM dataset_versions WHERE dataset_id = ?",
                &[i(dataset_id)],
            )?
            .unwrap_or(1);
            let recipe = json!({"from": from, "runs": []});
            let id = db
                .execute(
                    "INSERT INTO dataset_versions(dataset_id, version, parent_id, state, recipe, note, created) \
                     VALUES (?, ?, ?, 'draft', ?, ?, ?)",
                    &[
                        i(dataset_id),
                        i(n),
                        i(opened.id),
                        j(&recipe),
                        t(&format!("refined from version {from} in {how}")),
                        f(now()),
                    ],
                )?
                .lastrowid;
            obj(db, "SELECT * FROM dataset_versions WHERE id = ?", &[i(id)])?
                .map(version_of)
                .ok_or_else(|| PyError::new("RuntimeError", "the new version wasn't made"))?
        };
        let now = now();
        let mut counts = RefineCounts::default();
        let mut seen: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
        let mut seq = 0i64;
        for r in rows {
            let digest = r.row.digest();
            if !seen.insert(digest.clone()) {
                continue; // (the same row twice: once)
            }
            let origin = r.from.as_ref().and_then(|d| before.get(d));
            let v = r.row.to_value();
            let source = json!({"refined_from": r.from, "how": how});
            db.execute(
                "INSERT OR IGNORE INTO dataset_rows(digest, kind, input, output, data, source, pii, created) \
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
                &[
                    t(&digest),
                    t(&r.row.kind),
                    t(&r.row.input),
                    t(&r.row.output),
                    j(&v["data"]),
                    j(&source),
                    j(&v["pii"]),
                    f(now),
                ],
            )?;
            let row_id = int(
                db,
                "SELECT id FROM dataset_rows WHERE digest = ?",
                &[t(&digest)],
            )?
            .ok_or_else(|| PyError::new("RuntimeError", "a row wasn't stored"))?;
            if let Some((old, _, _, _)) = origin
                && *old != row_id
            {
                db.execute(
                    "INSERT OR IGNORE INTO dataset_provenance(row_id, resource_id, media_id, idx0, idx1, t0, t1, \
                     steps, models, run, flow, created) SELECT ?, resource_id, media_id, idx0, idx1, t0, t1, steps, \
                     models, run, flow, ? FROM dataset_provenance WHERE row_id = ?",
                    &[i(row_id), f(now), i(*old)],
                )?;
            }
            seq += 1;
            db.execute(
                "INSERT INTO dataset_members(version_id, row_id, seq, split, state, resource_id, note) \
                 VALUES (?, ?, ?, ?, ?, ?, ?)",
                &[
                    i(target.id),
                    i(row_id),
                    i(seq),
                    t(&r.split),
                    t(&r.state),
                    opt_i(origin.and_then(|o| o.1)),
                    t(&format!("from {how}")),
                ],
            )?;
            match (r.from.as_ref(), origin) {
                (Some(d), Some(_)) if *d == digest => counts.same += 1,
                (_, Some(_)) => counts.changed += 1,
                _ => counts.added += 1,
            }
            if let Some(d) = &r.from {
                seen.insert(format!("from:{d}"));
            }
            if let Some((_, res, _, state)) = origin
                && state != &r.state
                && r.state != REVIEW
            {
                db.execute(
                    "INSERT INTO dataset_reviews(dataset_id, version_id, row_id, resource_id, decision, by, note, at) \
                     VALUES (?, ?, ?, ?, ?, 'owner', ?, ?)",
                    &[
                        i(dataset_id),
                        i(target.id),
                        i(row_id),
                        opt_i(*res),
                        t(if r.state == KEPT { "keep" } else { "drop" }),
                        t(&format!("set to {} in {how}", r.state)),
                        f(now),
                    ],
                )?;
            }
        }
        for (d, (row_id, res, _, state)) in &before {
            if seen.contains(&format!("from:{d}")) || seen.contains(d) || state == DROPPED {
                continue;
            }
            counts.removed += 1;
            db.execute(
                "INSERT INTO dataset_reviews(dataset_id, version_id, row_id, resource_id, decision, by, note, at) \
                 VALUES (?, ?, ?, ?, 'drop', 'owner', ?, ?)",
                &[
                    i(dataset_id),
                    i(target.id),
                    i(*row_id),
                    opt_i(*res),
                    t(&format!("left out in {how}")),
                    f(now),
                ],
            )?;
        }
        // the recipe: what was done, kept for replay
        let fresh = obj(
            db,
            "SELECT * FROM dataset_versions WHERE id = ?",
            &[i(target.id)],
        )?
        .map(version_of)
        .ok_or_else(|| PyError::new("RuntimeError", "the version went"))?;
        let mut recipe = get_json(&fresh.row, "recipe", json!({}));
        if !recipe.is_object() {
            recipe = json!({});
        }
        if let Some(o) = recipe.as_object_mut() {
            let list = o.entry("refine").or_insert_with(|| json!([]));
            if !list.is_array() {
                *list = json!([]);
            }
            if let Value::Array(xs) = list {
                let mut entry = refine.clone();
                if let Value::Object(e) = &mut entry {
                    e.insert("from".into(), json!(from));
                    e.insert("how".into(), json!(how));
                    e.insert("at".into(), json!(now));
                    e.insert("counts".into(), counts.to_json());
                }
                xs.push(entry);
            }
        }
        db.execute(
            "UPDATE dataset_versions SET recipe = ? WHERE id = ?",
            &[j(&recipe), i(target.id)],
        )?;
        let out = obj(
            db,
            "SELECT * FROM dataset_versions WHERE id = ?",
            &[i(target.id)],
        )?
        .map(version_of)
        .ok_or_else(|| PyError::new("RuntimeError", "the version went"))?;
        Ok((out, counts))
    })
}

/// The version's digest worked out from its rows now.
pub fn digest_now(st: &Store, version_id: i64) -> Result<String> {
    st.with(|db| Ok(version_digest(&kept_in(db, version_id)?)))
}

/// What freezing found.
#[derive(Clone, Debug, PartialEq)]
pub enum Freeze {
    /// Frozen now (or before: `already`), with its digest and counts.
    Frozen {
        digest: String,
        counts: Value,
        already: bool,
    },
    /// Rows still wait for a decision.
    Waiting(i64),
}

/// The version frozen: its digest over the kept rows, its counts, immutable from now. Refused while rows wait for
/// review unless `drop_waiting` (they're dropped, the decision recorded). A version frozen before answers with its
/// digest, checked against its rows.
pub fn freeze(st: &Store, version: &Version, drop_waiting: bool) -> Result<Freeze> {
    if version.frozen() {
        let stored = version.digest.clone().unwrap_or_default();
        let now_digest = digest_now(st, version.id)?;
        if now_digest != stored {
            return Err(PyError::new(
                "RuntimeError",
                format!(
                    "version {} was frozen with the digest {stored}, and its rows now give {now_digest}: the catalogue \
                     was changed outside Fusion",
                    version.version
                ),
            ));
        }
        return Ok(Freeze::Frozen {
            digest: stored,
            counts: get_json(&version.row, "counts", json!({})),
            already: true,
        });
    }
    in_txn(st, |db| {
        db.execute(
            "UPDATE dataset_versions SET note = note WHERE id = ?",
            &[i(version.id)],
        )?;
        let state = obj(
            db,
            "SELECT state FROM dataset_versions WHERE id = ?",
            &[i(version.id)],
        )?
        .map(|o| get_s(&o, "state"))
        .unwrap_or_default();
        if state != "draft" {
            return Err(PyError::new(
                "RuntimeError",
                format!("version {} isn't a draft any more", version.version),
            ));
        }
        let waiting = int(
            db,
            "SELECT COUNT(*) FROM dataset_members WHERE version_id = ? AND state = 'review'",
            &[i(version.id)],
        )?
        .unwrap_or(0);
        if waiting > 0 && !drop_waiting {
            return Ok(Freeze::Waiting(waiting));
        }
        let now = now();
        if waiting > 0 {
            db.execute(
                "INSERT INTO dataset_reviews(dataset_id, version_id, row_id, resource_id, decision, by, note, at) \
                 SELECT ?, version_id, row_id, resource_id, 'drop', 'freeze', 'left out when the version was frozen', ? \
                 FROM dataset_members WHERE version_id = ? AND state = 'review'",
                &[i(version.dataset_id), f(now), i(version.id)],
            )?;
            db.execute(
                "UPDATE dataset_members SET state = 'dropped', note = 'left out when the version was frozen' \
                 WHERE version_id = ? AND state = 'review'",
                &[i(version.id)],
            )?;
        }
        let digest = version_digest(&kept_in(db, version.id)?);
        let counts = counts_in(db, version.id)?;
        db.execute(
            "UPDATE dataset_versions SET state = 'frozen', digest = ?, counts = ?, frozen = ? WHERE id = ? AND state = 'draft'",
            &[t(&digest), j(&counts), f(now), i(version.id)],
        )?;
        Ok(Freeze::Frozen {
            digest,
            counts,
            already: false,
        })
    })
}

/// A member as the API shows it: the row (masked), its member state and split, where it came from.
pub(crate) fn member_json(o: &Obj) -> Value {
    json!({
        "id": get_i(o, "row_id"), "digest": get_s(o, "digest"), "seq": get_i(o, "seq"),
        "split": get_s(o, "split"), "state": get_s(o, "state"), "note": o.get("note").cloned().unwrap_or(Value::Null),
        "kind": get_s(o, "kind"), "input": get_s(o, "input"), "output": get_s(o, "output"),
        "data": get_json(o, "data", json!({})), "pii": get_json(o, "pii", json!([])),
        "resource": get_i(o, "resource_id"),
        "source": {
            "resource": get_i(o, "p_resource"), "media": get_i(o, "p_media"),
            "recording": get_i(o, "p_media").map(|m| format!("m{m}")),
            "idx0": get_i(o, "p_idx0"), "idx1": get_i(o, "p_idx1"), "t0": get_f(o, "p_t0"), "t1": get_f(o, "p_t1"),
            "steps": get_json(o, "p_steps", json!([])), "models": get_json(o, "p_models", json!({})),
        },
    })
}

pub(crate) const MEMBER_SELECT: &str = "SELECT m.row_id, m.seq, m.split, m.state, m.note, m.resource_id, r.digest, r.kind, \
     r.input, r.output, r.data, r.pii, p.resource_id AS p_resource, p.media_id AS p_media, p.idx0 AS p_idx0, \
     p.idx1 AS p_idx1, p.t0 AS p_t0, p.t1 AS p_t1, p.steps AS p_steps, p.models AS p_models \
     FROM dataset_members m JOIN dataset_rows r ON r.id = m.row_id \
     LEFT JOIN dataset_provenance p ON p.id = (SELECT MIN(id) FROM dataset_provenance WHERE row_id = m.row_id)";

/// A version's rows, `after` a seq (keyset), by state and split.
pub fn members(
    st: &Store,
    version_id: i64,
    state: Option<&str>,
    split: Option<&str>,
    after: i64,
    limit: usize,
) -> Result<Vec<Value>> {
    st.with(|db| {
        let mut sql = format!("{MEMBER_SELECT} WHERE m.version_id = ? AND m.seq > ?");
        let mut args = vec![i(version_id), i(after)];
        if let Some(s) = state {
            sql.push_str(" AND m.state = ?");
            args.push(t(s));
        }
        if let Some(s) = split {
            sql.push_str(" AND m.split = ?");
            args.push(t(s));
        }
        sql.push_str(" ORDER BY m.seq LIMIT ?");
        args.push(i(limit as i64));
        Ok(objs(db, &sql, &args)?.iter().map(member_json).collect())
    })
}

/// Rows waiting for review in a dataset's draft, by seq after `after`.
pub fn waiting(st: &Store, version_id: i64, after: i64, limit: usize) -> Result<Vec<Value>> {
    members(st, version_id, Some(REVIEW), None, after, limit)
}

/// The resources with rows waiting in a version, with how many each.
pub fn waiting_by_resource(st: &Store, version_id: i64) -> Result<Vec<(i64, i64)>> {
    st.with(|db| {
        Ok(objs(
            db,
            "SELECT resource_id, COUNT(*) AS n FROM dataset_members WHERE version_id = ? AND state = 'review' \
             AND resource_id IS NOT NULL GROUP BY resource_id ORDER BY MIN(seq)",
            &[i(version_id)],
        )?
        .iter()
        .filter_map(|o| Some((get_i(o, "resource_id")?, get_i(o, "n").unwrap_or(0))))
        .collect())
    })
}

/// The decisions on a dataset's rows, newest first, before `before` (an id; 0: from the newest).
pub fn decisions(st: &Store, dataset_id: i64, before: i64, limit: usize) -> Result<Vec<Value>> {
    st.with(|db| {
        Ok(objs(
            db,
            "SELECT d.id, d.decision, d.by, d.note, d.at, d.resource_id, d.row_id, r.digest, v.version FROM dataset_reviews d \
             LEFT JOIN dataset_rows r ON r.id = d.row_id LEFT JOIN dataset_versions v ON v.id = d.version_id \
             WHERE d.dataset_id = ? AND (? = 0 OR d.id < ?) ORDER BY d.id DESC LIMIT ?",
            &[i(dataset_id), i(before), i(before), i(limit as i64)],
        )?
        .into_iter()
        .map(Value::Object)
        .collect())
    })
}

/// A frozen version's kept rows, each with its split and where it came from, sorted by digest (an export's order).
pub fn kept_rows(st: &Store, version_id: i64) -> Result<Vec<Value>> {
    st.with(|db| {
        let rows = objs(
            db,
            &format!(
                "{MEMBER_SELECT} WHERE m.version_id = ? AND m.state = 'kept' ORDER BY r.digest"
            ),
            &[i(version_id)],
        )?;
        Ok(rows.iter().map(member_json).collect())
    })
}
