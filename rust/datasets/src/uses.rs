//! The datasets that use a resource (`GET /api/resources/{id}/datasets`, the Datasets tab of a recording's and a
//! file's page): every dataset with a row made from it, directly or through what belongs to it. A resource's
//! derivatives (its transcript lines, keyframes, OCR, subtitles, captions, faces) are the resource's own, so a row made
//! from any of them names the resource (and the recording) in `dataset_provenance`; its parts (an e-mail's messages
//! and attachments, a document's pages: `resources.parent_id`, at any depth) and the files the flows catalogued from
//! it (`flow_commits.children`) are resources of their own, looked for too. A row a run over the resource put in
//! (`dataset_members.resource_id`) counts even when its provenance names somewhere else.
//!
//! Reads only: without the datasets' tables the list is empty, without the resources' tables only the recording is
//! looked for.

use std::collections::{BTreeMap, HashMap};

use fusion_catalogue::Store;
use fusion_catalogue::store::Db;
use fusion_config::Result;
use fusion_resources::model::Ref;
use pycompat::Py;
use serde_json::{Value, json};

use crate::schema;
use crate::sql::{Obj, get_i, get_s, i, int, objs};

/// How many related resources are looked for at most (a mailbox's parts can be many).
const MOST_RELATED: usize = 2000;

/// A dataset's first row (its fields), each version's state and count of these rows, the rows shown, and the total.
type Gathered = (Obj, BTreeMap<i64, (String, i64)>, Vec<Value>, usize);

/// A resource looked for, and how it belongs to the one asked about.
#[derive(Clone, Debug, PartialEq)]
pub struct Related {
    pub resource: i64,
    /// `this` | `part` (its parts, at any depth) | `made` (a file a flow catalogued from it, or that file's parts)
    pub how: &'static str,
    pub kind: String,
    pub name: String,
}

fn table_there(db: &Db, name: &str) -> Result<bool> {
    Ok(int(
        db,
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?",
        &[Py::Str(name.into())],
    )?
    .unwrap_or(0)
        > 0)
}

/// The resource and recording an address names (either may be missing: a recording with no resource row yet, a
/// resource that isn't a recording).
fn resolve(db: &Db, target: Ref, resources: bool) -> Result<(Option<i64>, Option<i64>)> {
    Ok(match target {
        Ref::Media(m) => {
            let rid = if resources {
                int(db, "SELECT id FROM resources WHERE media_id = ?", &[i(m)])?
            } else {
                None
            };
            (rid, Some(m))
        }
        Ref::Resource(r) => {
            if !resources {
                return Ok((None, None));
            }
            let row = objs(
                db,
                "SELECT id, media_id FROM resources WHERE id = ?",
                &[i(r)],
            )?;
            match row.first() {
                Some(o) => (get_i(o, "id"), get_i(o, "media_id")),
                None => (None, None),
            }
        }
    })
}

/// The resource, its parts, and the files the flows catalogued from it (with their parts), each once.
pub fn related(db: &Db, root: i64) -> Result<Vec<Related>> {
    let describe = |o: &Obj, how: &'static str| Related {
        resource: get_i(o, "id").unwrap_or(0),
        how,
        kind: get_s(o, "kind"),
        name: get_s(o, "name"),
    };
    let tree = |start: i64| -> Result<Vec<Obj>> {
        objs(
            db,
            "WITH RECURSIVE t(id, depth) AS (SELECT id, 0 FROM resources WHERE id = ? \
             UNION SELECT r.id, t.depth + 1 FROM resources r JOIN t ON r.parent_id = t.id WHERE t.depth < 20) \
             SELECT r.id, r.kind, COALESCE(r.name, '') AS name, t.depth FROM t JOIN resources r ON r.id = t.id \
             ORDER BY t.depth, r.id LIMIT ?",
            &[i(start), i(MOST_RELATED as i64)],
        )
    };
    let mut out: Vec<Related> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for o in tree(root)? {
        let how = if get_i(&o, "depth") == Some(0) {
            "this"
        } else {
            "part"
        };
        let r = describe(&o, how);
        if seen.insert(r.resource) {
            out.push(r);
        }
    }
    if table_there(db, "flow_commits")? {
        let ids: Vec<i64> = out.iter().map(|r| r.resource).collect();
        let marks = vec!["?"; ids.len()].join(", ");
        let made = objs(
            db,
            &format!(
                "SELECT DISTINCT CAST(j.value AS INTEGER) AS id FROM flow_commits c, json_each(c.children) j \
                 WHERE c.resource_id IN ({marks}) AND json_valid(c.children)"
            ),
            &ids.iter().map(|x| i(*x)).collect::<Vec<_>>(),
        )?;
        for m in made {
            let Some(id) = get_i(&m, "id") else { continue };
            if seen.contains(&id) {
                continue;
            }
            for o in tree(id)? {
                let r = describe(&o, "made");
                if out.len() < MOST_RELATED && seen.insert(r.resource) {
                    out.push(r);
                }
            }
        }
    }
    Ok(out)
}

fn snip(s: &str, most: usize) -> String {
    let s = s.trim();
    if s.chars().count() <= most {
        return s.to_string();
    }
    let mut t: String = s.chars().take(most).collect();
    t.push('…');
    t
}

/// The datasets that use what `target` names (`x<id>` a resource, `m<id>` a recording), each with its versions'
/// counts of these rows and up to `most` of the rows: where each came from (`via`) and its place in the version.
pub fn uses(st: &Store, target: Ref, most: usize) -> Result<Value> {
    let here = schema::here(st)?;
    st.with(|db| {
        let resources = table_there(db, "resources")?;
        let (rid, mid) = resolve(db, target, resources)?;
        let related = match rid {
            Some(r) => related(db, r)?,
            None => Vec::new(),
        };
        let related_json: Vec<Value> = related
            .iter()
            .map(|r| json!({"resource": format!("x{}", r.resource), "how": r.how, "kind": r.kind, "name": r.name}))
            .collect();
        let base = json!({
            "target": target.to_string(),
            "resource": rid.map(|r| format!("x{r}")),
            "recording": mid,
            "related": related_json,
            "datasets": [],
        });
        if !here.datasets() || (rid.is_none() && mid.is_none()) {
            return Ok(base);
        }
        let ids: Vec<i64> = related.iter().map(|r| r.resource).collect();
        // `IN ()` matches nothing in SQLite; a recording with no resource row is looked for by its media id alone
        let marks = vec!["?"; ids.len()].join(", ");
        let in_res = |col: &str| {
            if ids.is_empty() {
                "0".to_string()
            } else {
                format!("{col} IN ({marks})")
            }
        };
        let prov_where = format!(
            "({} OR (p.media_id IS NOT NULL AND p.media_id = ?))",
            in_res("p.resource_id")
        );
        let sql = format!(
            "SELECT d.id AS dataset_id, d.slug, d.title, d.task, v.version, v.state AS version_state, \
             m.seq, m.split, m.state, m.resource_id AS member_resource, r.id AS row_id, r.kind, r.input, r.output, \
             p.resource_id AS via_resource, p.media_id AS via_media, p.idx0, p.idx1, p.t0, p.t1, p.flow \
             FROM dataset_members m \
             JOIN dataset_versions v ON v.id = m.version_id \
             JOIN datasets d ON d.id = v.dataset_id \
             JOIN dataset_rows r ON r.id = m.row_id \
             LEFT JOIN dataset_provenance p ON p.id = (SELECT p.id FROM dataset_provenance p \
               WHERE p.row_id = m.row_id AND {prov_where} ORDER BY p.id LIMIT 1) \
             WHERE p.id IS NOT NULL OR {} \
             ORDER BY d.updated DESC, d.id DESC, v.version DESC, m.seq",
            in_res("m.resource_id")
        );
        let mut args: Vec<Py> = ids.iter().map(|x| i(*x)).collect();
        args.push(mid.map_or(Py::None, i));
        args.extend(ids.iter().map(|x| i(*x)));
        let rows = objs(db, &sql, &args)?;
        let how_of: HashMap<i64, &'static str> =
            related.iter().map(|r| (r.resource, r.how)).collect();

        // in order of first appearance (newest dataset first)
        let mut order: Vec<i64> = Vec::new();
        let mut by: BTreeMap<i64, Gathered> = BTreeMap::new();
        for o in &rows {
            let did = get_i(o, "dataset_id").unwrap_or(0);
            let e = by.entry(did).or_insert_with(|| {
                order.push(did);
                (o.clone(), BTreeMap::new(), Vec::new(), 0)
            });
            let version = get_i(o, "version").unwrap_or(0);
            e.1.entry(version)
                .or_insert_with(|| (get_s(o, "version_state"), 0))
                .1 += 1;
            e.3 += 1;
            if e.2.len() >= most {
                continue;
            }
            let via_res = get_i(o, "via_resource");
            let via_media = get_i(o, "via_media");
            let how = match via_res.and_then(|r| how_of.get(&r)) {
                Some(h) => *h,
                None if via_media.is_some() && via_media == mid => "this",
                None => "run",
            };
            let via_at = if how == "run" {
                get_i(o, "member_resource")
            } else {
                via_res
            };
            e.2.push(json!({
                "row": get_i(o, "row_id"),
                "kind": get_s(o, "kind"),
                "input": snip(&get_s(o, "input"), 240),
                "output": snip(&get_s(o, "output"), 240),
                "version": version,
                "seq": get_i(o, "seq"),
                "split": get_s(o, "split"),
                "state": get_s(o, "state"),
                "via": {
                    "how": how,
                    "resource": via_at.map(|r| format!("x{r}")),
                    "recording": via_media,
                    "lines": match (get_i(o, "idx0"), get_i(o, "idx1")) {
                        (Some(a), Some(b)) => json!([a, b]),
                        (Some(a), None) => json!([a, a]),
                        _ => Value::Null,
                    },
                    "t0": o.get("t0").cloned().unwrap_or(Value::Null),
                    "t1": o.get("t1").cloned().unwrap_or(Value::Null),
                    "flow": o.get("flow").cloned().unwrap_or(Value::Null),
                },
            }));
        }
        let mut out = Vec::new();
        for did in order {
            let Some((d, versions, rows, total)) = by.remove(&did) else {
                continue;
            };
            let slug = get_s(&d, "slug");
            let enc = urlencoding(&slug);
            out.push(json!({
                "id": did,
                "slug": slug,
                "title": get_s(&d, "title"),
                "task": d.get("task").cloned().unwrap_or(Value::Null),
                "href": format!("/datasets/{enc}"),
                "rows_total": total,
                "versions": versions.iter().rev().map(|(v, (state, n))| json!({
                    "version": v, "state": state, "rows": n,
                    "href": format!("/datasets/{enc}?v={v}&tab=rows"),
                })).collect::<Vec<_>>(),
                "rows": rows,
            }));
        }
        let mut base = base;
        if let Some(o) = base.as_object_mut() {
            o.insert("datasets".into(), Value::Array(out));
        }
        Ok(base)
    })
}

/// A slug in an address: kept as is when it is plain (they are lowercase words and dashes), escaped otherwise.
fn urlencoding(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}
