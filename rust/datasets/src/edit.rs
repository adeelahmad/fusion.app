//! The Datasets page's viewer (Dec 2026 redesign): rows found by words, kind, state, split and what made them; a
//! version's stats; rows the owner writes, pastes or imports; a row edited in a draft; rows moved between splits; and
//! a version's rows (any version, drafts too) as JSON Lines.
//!
//! Nothing here changes a stored shape: rows stay content-addressed (`rows.rs`), so an edit is a new row put in the
//! old one's place in the draft (same seq, split and state), the old one kept in the store and named in the decision
//! recorded (`edit`, by the owner). What made a row is its provenance's steps: `hand`, `import` or `build:<mode>`
//! for rows added here (flows name their steps `kind@version`).

use std::collections::BTreeMap;

use fusion_catalogue::Store;
use fusion_config::{PyError, Result};
use pycompat::Py;
use serde_json::{Map, Value, json};

use crate::rows::{At, Example, Row, SPLITS, Trace};
use crate::sql::{f, get_i, get_s, i, in_txn, int, j, now, obj, objs, opt_i, t};
use crate::store::{
    self, DROPPED, Dataset, KEPT, MEMBER_SELECT, Origin, REVIEW, Staged, Version, lookup_error,
    member_json, value_error,
};

/// What made a row, as the page's "Made by" filter names it.
pub const MADE: [&str; 4] = ["flow", "build", "hand", "import"];

/// Rows of a version that match all of these (None: any).
#[derive(Clone, Debug, Default)]
pub struct Filter {
    pub state: Option<String>,
    pub split: Option<String>,
    pub kind: Option<String>,
    /// Words looked for in the input and the output (case ignored, as SQLite's LIKE does for ASCII).
    pub q: Option<String>,
    /// flow, build, hand or import.
    pub made: Option<String>,
}

impl Filter {
    /// Checked: a state, split and made-by from their lists.
    pub fn checked(self) -> Result<Filter> {
        if let Some(s) = &self.state
            && ![REVIEW, KEPT, DROPPED].contains(&s.as_str())
        {
            return Err(value_error("state: review, kept or dropped"));
        }
        if let Some(s) = &self.split
            && !SPLITS.contains(&s.as_str())
        {
            return Err(value_error("split: train, validation or test"));
        }
        if let Some(m) = &self.made
            && !MADE.contains(&m.as_str())
        {
            return Err(value_error("made: flow, build, hand or import"));
        }
        Ok(self)
    }

    fn sql(&self, out: &mut String, args: &mut Vec<Py>) {
        if let Some(s) = &self.state {
            out.push_str(" AND m.state = ?");
            args.push(t(s));
        }
        if let Some(s) = &self.split {
            out.push_str(" AND m.split = ?");
            args.push(t(s));
        }
        if let Some(k) = &self.kind {
            out.push_str(" AND r.kind = ?");
            args.push(t(k));
        }
        if let Some(q) = self.q.as_deref().map(str::trim).filter(|q| !q.is_empty()) {
            let like = format!(
                "%{}%",
                q.replace('\\', "\\\\")
                    .replace('%', "\\%")
                    .replace('_', "\\_")
            );
            out.push_str(" AND (r.input LIKE ? ESCAPE '\\' OR r.output LIKE ? ESCAPE '\\')");
            args.push(t(&like));
            args.push(t(&like));
        }
        match self.made.as_deref() {
            Some("hand") => out.push_str(" AND p.steps LIKE '%\"hand\"%'"),
            Some("import") => out.push_str(" AND p.steps LIKE '%\"import\"%'"),
            Some("build") => out.push_str(" AND p.steps LIKE '%\"build:%'"),
            Some("flow") => out.push_str(
                " AND (p.steps IS NULL OR (p.steps NOT LIKE '%\"hand\"%' AND p.steps NOT LIKE '%\"import\"%' \
                 AND p.steps NOT LIKE '%\"build:%'))",
            ),
            _ => {}
        }
    }
}

/// A version's rows matching `filter`, `after` a seq (keyset), at most `limit`.
pub fn find(
    st: &Store,
    version_id: i64,
    filter: &Filter,
    after: i64,
    limit: usize,
) -> Result<Vec<Value>> {
    st.with(|db| {
        let mut sql = format!("{MEMBER_SELECT} WHERE m.version_id = ? AND m.seq > ?");
        let mut args = vec![i(version_id), i(after)];
        filter.sql(&mut sql, &mut args);
        sql.push_str(" ORDER BY m.seq LIMIT ?");
        args.push(i(limit as i64));
        Ok(objs(db, &sql, &args)?.iter().map(member_json).collect())
    })
}

/// One row of a version, by its id or digest.
pub fn one(st: &Store, version_id: i64, which: &str) -> Result<Value> {
    let w = which.trim();
    st.with(|db| {
        let o = obj(
            db,
            &format!("{MEMBER_SELECT} WHERE m.version_id = ? AND (r.digest = ? OR m.row_id = ?)"),
            &[i(version_id), t(w), i(w.parse::<i64>().unwrap_or(-1))],
        )?
        .ok_or_else(|| lookup_error(format!("no row {w} in this version")))?;
        Ok(member_json(&o))
    })
}

/// How many of a version's rows match `filter`.
pub fn count(st: &Store, version_id: i64, filter: &Filter) -> Result<i64> {
    st.with(|db| {
        let mut sql = "SELECT COUNT(*) FROM dataset_members m JOIN dataset_rows r ON r.id = m.row_id \
             LEFT JOIN dataset_provenance p ON p.id = (SELECT MIN(id) FROM dataset_provenance WHERE row_id = m.row_id) \
             WHERE m.version_id = ?"
            .to_string();
        let mut args = vec![i(version_id)];
        filter.sql(&mut sql, &mut args);
        Ok(int(db, &sql, &args)?.unwrap_or(0))
    })
}

fn words(s: &str) -> usize {
    s.split_whitespace().count()
}

fn median(mut xs: Vec<usize>) -> usize {
    if xs.is_empty() {
        return 0;
    }
    xs.sort_unstable();
    xs[xs.len() / 2]
}

/// An output that means to be JSON (it starts with `{` or `[`) but doesn't parse.
pub fn bad_json(output: &str) -> bool {
    let s = output.trim_start();
    (s.starts_with('{') || s.starts_with('['))
        && serde_json::from_str::<Value>(output.trim()).is_err()
}

/// A version's stats over every row (any state): states, kinds (most first), kept rows by split, what made them,
/// median words in the input and the output, and outputs that mean to be JSON but don't parse.
pub fn stats(st: &Store, version_id: i64) -> Result<Value> {
    st.with(|db| {
        let rows = objs(
            db,
            "SELECT m.state, m.split, r.kind, r.input, r.output, p.steps FROM dataset_members m \
             JOIN dataset_rows r ON r.id = m.row_id \
             LEFT JOIN dataset_provenance p ON p.id = (SELECT MIN(id) FROM dataset_provenance WHERE row_id = m.row_id) \
             WHERE m.version_id = ?",
            &[i(version_id)],
        )?;
        let mut states: BTreeMap<String, i64> = BTreeMap::new();
        let mut kinds: BTreeMap<String, i64> = BTreeMap::new();
        let mut splits: BTreeMap<String, i64> = BTreeMap::new();
        let mut made: BTreeMap<&str, i64> = BTreeMap::new();
        let (mut ins, mut outs) = (Vec::new(), Vec::new());
        let mut bad = 0;
        for r in &rows {
            let state = get_s(r, "state");
            *states.entry(state.clone()).or_default() += 1;
            *kinds.entry(get_s(r, "kind")).or_default() += 1;
            if state == KEPT {
                *splits.entry(get_s(r, "split")).or_default() += 1;
            }
            *made.entry(made_by(&get_s(r, "steps"))).or_default() += 1;
            let output = get_s(r, "output");
            ins.push(words(&get_s(r, "input")));
            outs.push(words(&output));
            if bad_json(&output) {
                bad += 1;
            }
        }
        let mut kinds: Vec<(String, i64)> = kinds.into_iter().collect();
        kinds.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        Ok(json!({
            "rows": rows.len(),
            "states": states,
            "kinds": kinds.iter().map(|(k, n)| json!({"kind": k, "rows": n})).collect::<Vec<_>>(),
            "splits": splits,
            "made": made,
            "words": {"input": median(ins), "output": median(outs)},
            "bad_json": bad,
        }))
    })
}

/// What made a row, from its provenance's steps (JSON text).
pub fn made_by(steps: &str) -> &'static str {
    if steps.contains("\"hand\"") {
        "hand"
    } else if steps.contains("\"import\"") {
        "import"
    } else if steps.contains("\"build:") {
        "build"
    } else {
        "flow"
    }
}

/// The split a row added here goes in when none is given: from its digest, about 80% train, 10% validation and
/// 10% test, the same row always the same split.
pub fn split_for(digest: &str) -> &'static str {
    let b = digest
        .get(..2)
        .and_then(|h| u8::from_str_radix(h, 16).ok())
        .unwrap_or(0);
    match b {
        0..=204 => "train",
        205..=229 => "validation",
        _ => "test",
    }
}

/// A row the page sends: `{kind, input, output, data?, split?}` (a JSON Lines line too; `prompt`/`answer` and
/// `type`, the prototype's names, are taken for input, output and kind; an answer that isn't text is kept as its
/// JSON).
pub fn row_from(v: &Value) -> std::result::Result<(Row, Option<String>), String> {
    let o = v.as_object().ok_or("each row is a JSON object")?;
    let text = |keys: &[&str]| -> Option<String> {
        keys.iter().find_map(|k| match o.get(*k) {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) => Some(s.clone()),
            Some(other) => Some(other.to_string()),
        })
    };
    let kind = text(&["kind", "type"]).unwrap_or_else(|| "pair".into());
    let kind = kind.trim().to_string();
    if kind.is_empty() || kind.len() > 64 {
        return Err("a row's kind is a short word (pair, tool_call...)".into());
    }
    let input = text(&["input", "prompt"]).unwrap_or_default();
    let output = text(&["output", "answer"]).unwrap_or_default();
    if input.trim().is_empty() && output.trim().is_empty() {
        return Err("a row needs an input or an output".into());
    }
    let mut data = match o.get("data") {
        None | Some(Value::Null) => Map::new(),
        Some(Value::Object(m)) => m.clone(),
        Some(_) => return Err("a row's data is an object".into()),
    };
    // (the prototype's other keys, such as format, flow or guardrail, kept in data)
    for (k, val) in o {
        if ![
            "kind", "type", "input", "prompt", "output", "answer", "data", "split", "pii", "state",
        ]
        .contains(&k.as_str())
        {
            data.insert(k.clone(), val.clone());
        }
    }
    let split = match o.get("split") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) if SPLITS.contains(&s.as_str()) => Some(s.clone()),
        Some(_) => return Err("a row's split is train, validation or test".into()),
    };
    let mut row = Row::new(&kind, input, output);
    row.data = Value::Object(data);
    Ok((row, split))
}

/// Rows put into a dataset's draft (a new draft when the newest version is frozen), each in its split (given, or
/// [`split_for`]), as `state` (kept: the owner wrote or picked them), made by `made` (`hand`, `import` or
/// `build:<mode>`), with the model that wrote them, if one did. A row already in the draft keeps its state.
pub fn add(
    st: &Store,
    d: &Dataset,
    rows: Vec<(Row, Option<String>)>,
    made: &str,
    model: Option<&str>,
    state: &str,
) -> Result<Staged> {
    add_from(st, d, rows, made, model, state, 0)
}

/// [`add`], for rows that came from a file of the library (`resource_id`; 0: from none): each says where it's from.
pub fn add_from(
    st: &Store,
    d: &Dataset,
    rows: Vec<(Row, Option<String>)>,
    made: &str,
    model: Option<&str>,
    state: &str,
    resource_id: i64,
) -> Result<Staged> {
    if ![REVIEW, KEPT].contains(&state) {
        return Err(value_error("state: review or kept"));
    }
    let mut trace = Trace::default();
    trace.step(made);
    if let Some(m) = model {
        trace.models.insert(made.to_string(), m.to_string());
    }
    let examples: Vec<Example> = rows
        .into_iter()
        .map(|(row, split)| {
            let mut e = Example::new(row, At::default(), trace.clone(), Some(d.slug.clone()));
            e.split = Some(split.unwrap_or_else(|| split_for(&e.digest).to_string()));
            e
        })
        .collect();
    if examples.is_empty() {
        return Err(value_error("rows: at least one row"));
    }
    // (rows from no resource still name the resources table in their foreign keys: a home that has never made a
    // resource gets its tables first, as a writer may)
    fusion_resources::schema::ensure(st)?;
    let origin = Origin {
        resource_id,
        ..Origin::default()
    };
    store::stage(st, &d.slug, &examples, &origin, state)
}

fn refuse_frozen(v: &Version) -> Result<()> {
    if v.frozen() {
        return Err(PyError::new(
            "PermissionError",
            format!(
                "version {} is frozen: its rows can't change (make a new version)",
                v.version
            ),
        ));
    }
    Ok(())
}

fn member_id(db: &fusion_catalogue::store::Db, version_id: i64, which: &str) -> Result<i64> {
    let w = which.trim();
    let id = match w.parse::<i64>() {
        Ok(n) => Some(n),
        Err(_) => int(db, "SELECT id FROM dataset_rows WHERE digest = ?", &[t(w)])?,
    };
    let found = match id {
        Some(id) => int(
            db,
            "SELECT row_id FROM dataset_members WHERE version_id = ? AND row_id = ?",
            &[i(version_id), i(id)],
        )?,
        None => None,
    };
    found.ok_or_else(|| lookup_error(format!("no row {w} in this version")))
}

/// A row of a draft changed: the new row takes the old one's place (seq, split, state); the old one stays stored and
/// the decision says what it was. `app`: an app changed it over MCP (its name), not the owner: the decision is the
/// app's and the row waits for the owner's review again (ADR-127). Returns the new row as the rows route gives it.
pub fn edit(st: &Store, v: &Version, which: &str, row: Row, app: Option<&str>) -> Result<Value> {
    refuse_frozen(v)?;
    let digest = row.digest();
    in_txn(st, |db| {
        let old = member_id(db, v.id, which)?;
        let old_row = obj(
            db,
            "SELECT r.digest, p.steps, p.models FROM dataset_rows r LEFT JOIN dataset_provenance p \
             ON p.id = (SELECT MIN(id) FROM dataset_provenance WHERE row_id = r.id) WHERE r.id = ?",
            &[i(old)],
        )?
        .ok_or_else(|| lookup_error("the row isn't stored"))?;
        let old_digest = get_s(&old_row, "digest");
        if old_digest == digest {
            return Ok(None);
        }
        let now = now();
        let by = app.map_or_else(|| "owner".to_string(), |a| format!("app:{a}"));
        let v_row = row.to_value();
        db.execute(
            "INSERT OR IGNORE INTO dataset_rows(digest, kind, input, output, data, source, pii, created) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
            &[
                t(&digest),
                t(&row.kind),
                t(&row.input),
                t(&row.output),
                j(&v_row["data"]),
                j(&json!({"edited_from": old_digest})),
                j(&v_row["pii"]),
                f(now),
            ],
        )?;
        let new = int(
            db,
            "SELECT id FROM dataset_rows WHERE digest = ?",
            &[t(&digest)],
        )?
        .ok_or_else(|| PyError::new("RuntimeError", "the edited row wasn't stored"))?;
        if int(
            db,
            "SELECT 1 FROM dataset_members WHERE version_id = ? AND row_id = ?",
            &[i(v.id), i(new)],
        )?
        .is_some()
        {
            return Err(PyError::new(
                "FileExistsError",
                "a row exactly like that is in this version already: drop this one instead",
            ));
        }
        // what made the old row made this one too, and the owner's edit
        let mut steps: Vec<String> =
            serde_json::from_str(&get_s(&old_row, "steps")).unwrap_or_default();
        if !steps.iter().any(|s| s == "edit") {
            steps.push("edit".into());
        }
        let models: Value =
            serde_json::from_str(&get_s(&old_row, "models")).unwrap_or_else(|_| json!({}));
        db.execute(
            "INSERT OR IGNORE INTO dataset_provenance(row_id, resource_id, media_id, idx0, idx1, t0, t1, steps, models, \
             run, flow, created) SELECT ?, resource_id, media_id, idx0, idx1, t0, t1, ?, ?, run, flow, ? \
             FROM dataset_provenance WHERE id = (SELECT MIN(id) FROM dataset_provenance WHERE row_id = ?)",
            &[i(new), j(&json!(steps)), j(&models), f(now), i(old)],
        )?;
        if int(
            db,
            "SELECT COUNT(*) FROM dataset_provenance WHERE row_id = ?",
            &[i(new)],
        )?
        .unwrap_or(0)
            == 0
        {
            db.execute(
                "INSERT INTO dataset_provenance(row_id, steps, models, created) VALUES (?, ?, ?, ?)",
                &[i(new), j(&json!(steps)), j(&models), f(now)],
            )?;
        }
        let res = int(
            db,
            "SELECT resource_id FROM dataset_members WHERE version_id = ? AND row_id = ?",
            &[i(v.id), i(old)],
        )?;
        db.execute(
            "UPDATE dataset_members SET row_id = ? WHERE version_id = ? AND row_id = ?",
            &[i(new), i(v.id), i(old)],
        )?;
        db.execute(
            "INSERT INTO dataset_reviews(dataset_id, version_id, row_id, resource_id, decision, by, note, at) \
             VALUES (?, ?, ?, ?, 'edit', ?, ?, ?)",
            &[
                i(v.dataset_id),
                i(v.id),
                i(new),
                opt_i(res),
                t(&by),
                t(&format!("edited: was {}", &old_digest[..old_digest.len().min(12)])),
                f(now),
            ],
        )?;
        if app.is_some() {
            db.execute(
                "UPDATE dataset_members SET state = 'review', note = ? WHERE version_id = ? AND row_id = ?",
                &[t(&format!("changed by {by}: keep or drop it")), i(v.id), i(new)],
            )?;
        }
        Ok(Some(new))
    })?;
    st.with(|db| {
        let o = obj(
            db,
            &format!("{MEMBER_SELECT} WHERE m.version_id = ? AND r.digest = ?"),
            &[i(v.id), t(&digest)],
        )?
        .ok_or_else(|| lookup_error("the edited row isn't in the version"))?;
        Ok(member_json(&o))
    })
}

/// Rows of a draft moved to `split`; how many moved.
pub fn move_split(st: &Store, v: &Version, rows: &[String], split: &str) -> Result<usize> {
    refuse_frozen(v)?;
    if !SPLITS.contains(&split) {
        return Err(value_error("split: train, validation or test"));
    }
    in_txn(st, |db| {
        let mut n = 0;
        let now = now();
        for w in rows {
            let id = member_id(db, v.id, w)?;
            let changed = db
                .execute(
                    "UPDATE dataset_members SET split = ? WHERE version_id = ? AND row_id = ? AND split <> ?",
                    &[t(split), i(v.id), i(id), t(split)],
                )?
                .rowcount;
            if changed > 0 {
                db.execute(
                    "INSERT INTO dataset_reviews(dataset_id, version_id, row_id, decision, by, note, at) \
                     VALUES (?, ?, ?, 'split', 'owner', ?, ?)",
                    &[
                        i(v.dataset_id),
                        i(v.id),
                        i(id),
                        t(&format!("moved to {split}")),
                        f(now),
                    ],
                )?;
                n += 1;
            }
        }
        Ok(n)
    })
}

/// A version's rows matching `filter` as JSON Lines: `{kind, input, output, data, split, state}` per line, in seq
/// order (a draft's rows can change; a frozen version's formal export is `export.rs`'s).
pub fn jsonl(st: &Store, version_id: i64, filter: &Filter) -> Result<String> {
    let mut out = String::new();
    let mut after = 0;
    loop {
        let page = find(st, version_id, filter, after, 1000)?;
        for r in &page {
            let line = json!({
                "kind": r["kind"], "input": r["input"], "output": r["output"], "data": r["data"],
                "split": r["split"], "state": r["state"],
            });
            out.push_str(&line.to_string());
            out.push('\n');
        }
        match page.last().and_then(|r| r["seq"].as_i64()) {
            Some(s) if page.len() == 1000 => after = s,
            _ => break,
        }
    }
    Ok(out)
}

/// The kinds in a version, most rows first (for the Kind filter).
pub fn kinds(st: &Store, version_id: i64) -> Result<Vec<String>> {
    st.with(|db| {
        Ok(objs(
            db,
            "SELECT r.kind, COUNT(*) AS n FROM dataset_members m JOIN dataset_rows r ON r.id = m.row_id \
             WHERE m.version_id = ? GROUP BY r.kind ORDER BY n DESC, r.kind",
            &[i(version_id)],
        )?
        .iter()
        .filter(|o| get_i(o, "n").unwrap_or(0) > 0)
        .map(|o| get_s(o, "kind"))
        .collect())
    })
}
