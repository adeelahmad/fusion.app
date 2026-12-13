//! What refining does (ADR-056): a version opened in OpenRefine, brought back as rows of a version, replayed from
//! its history, or fixed by a Python script. Every way back goes through [`bring_rows`]: the lines read back, their
//! changed fields masked again, a version made of them (the draft itself when the draft was opened, else a new
//! draft), and what was done kept in its recipe (`refine`: OpenRefine's operations, or the script) for replay.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use fusion_catalogue::Store;
use fusion_datasets::store::{self, Dataset, Refined, Version};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::client::Client;
use crate::table::{self, Edited, MaskFn, Member};

/// A refine's error: what happened and what to do, with how the API should answer (400, 404, 409, 503).
#[derive(Debug, Clone, PartialEq)]
pub struct Failure {
    pub status: u16,
    pub message: String,
}

impl Failure {
    pub fn new(status: u16, m: impl Into<String>) -> Failure {
        Failure {
            status,
            message: m.into(),
        }
    }
    pub fn bad(m: impl Into<String>) -> Failure {
        Failure::new(400, m)
    }
}

impl From<fusion_config::PyError> for Failure {
    fn from(e: fusion_config::PyError) -> Failure {
        let status = match e.kind {
            "ValueError" => 400,
            "PermissionError" => 403,
            "LookupError" | "KeyError" => 404,
            "FileExistsError" => 409,
            _ => 500,
        };
        Failure::new(status, e.message)
    }
}

pub type Done<T> = Result<T, Failure>;

fn unavailable(e: String) -> Failure {
    Failure::new(503, e)
}

/// A dataset and one of its versions, by slug (or id) and number.
pub fn version_of(st: &Store, which: &str, n: i64) -> Done<(Dataset, Version)> {
    let d = store::find(st, which)?
        .ok_or_else(|| Failure::new(404, format!("no dataset '{which}'")))?;
    let v = store::version(st, d.id, n)?
        .ok_or_else(|| Failure::new(404, format!("'{}' has no version {n}", d.slug)))?;
    Ok((d, v))
}

/// Every member of a version, in order.
pub fn members_of(st: &Store, version_id: i64) -> Done<Vec<Member>> {
    let mut out = Vec::new();
    let mut after = 0i64;
    loop {
        let page = store::members(st, version_id, None, None, after, 5000)?;
        let n = page.len();
        for m in &page {
            after = after.max(m.get("seq").and_then(Value::as_i64).unwrap_or(after));
            out.push(Member::from_json(m));
        }
        if n < 5000 {
            break;
        }
    }
    Ok(out)
}

/// What came back, made into the dataset's version: the rows (changed fields masked again), rows added to the
/// opened draft since it was opened kept as they are, and `entry` (what was done) in the recipe. Its answer: the
/// version, the counts, and how many new masks went in.
#[expect(
    clippy::too_many_arguments,
    reason = "each is a different part of one bring-back"
)]
pub fn bring_rows(
    st: &Store,
    d: &Dataset,
    opened: &Version,
    opened_rows: Option<&[String]>,
    edited: &[Edited],
    mask: &MaskFn<'_>,
    entry: &Value,
    how: &str,
) -> Done<Value> {
    let now = members_of(st, opened.id)?;
    let originals: HashMap<String, Member> =
        now.iter().map(|m| (m.digest.clone(), m.clone())).collect();
    let mut rows: Vec<Refined> = Vec::with_capacity(edited.len());
    let mut masked = 0usize;
    for e in edited {
        let orig = e.from.as_ref().and_then(|f| originals.get(f));
        let (row, fresh) = table::rebuild(e, orig, mask);
        masked += fresh;
        rows.push(Refined {
            row,
            split: e.split.clone(),
            state: e.state.clone(),
            from: e.from.clone(),
        });
    }
    let mut kept_new = 0usize;
    if let Some(was) = opened_rows {
        let was: std::collections::HashSet<&str> = was.iter().map(String::as_str).collect();
        for m in &now {
            if !was.contains(m.digest.as_str()) {
                kept_new += 1;
                rows.push(Refined {
                    row: m.row(),
                    split: m.split.clone(),
                    state: m.state.clone(),
                    from: Some(m.digest.clone()),
                });
            }
        }
    }
    let (v, counts) = store::refined_version(st, d.id, opened.version, &rows, entry, how)?;
    let c = store::counts(st, v.id)?;
    Ok(json!({
        "dataset": d.slug,
        "from": opened.version,
        "version": store::version_json(&v, Some(c)),
        "counts": counts.to_json(),
        "masked": masked,
        "kept_as_they_were": kept_new,
    }))
}

// ------------------------------------------------------------------------------------------------ OpenRefine projects

/// A project Fusion opened in OpenRefine: which version it holds, and the rows it held then.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Session {
    pub project: i64,
    pub dataset: String,
    pub version: i64,
    #[serde(default)]
    pub rows: Vec<String>,
    #[serde(default)]
    pub opened: f64,
    /// The OpenRefine it's in.
    #[serde(default)]
    pub url: String,
}

fn sessions_path(home: &Path) -> PathBuf {
    crate::host::dir(home).join("projects.json")
}

/// The projects open now.
pub fn sessions(home: &Path) -> Vec<Session> {
    std::fs::read_to_string(sessions_path(home))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

fn save_sessions(home: &Path, all: &[Session]) -> Done<()> {
    let p = sessions_path(home);
    if let Some(dir) = p.parent() {
        std::fs::create_dir_all(dir).map_err(|e| Failure::new(500, e.to_string()))?;
    }
    let text = serde_json::to_string_pretty(all).map_err(|e| Failure::new(500, e.to_string()))?;
    std::fs::write(&p, text).map_err(|e| Failure::new(500, format!("{}: {e}", p.display())))
}

fn now_secs() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}

/// The project's name in OpenRefine.
pub fn project_name(slug: &str, n: i64) -> String {
    format!("Fusion: {slug} v{n}")
}

/// A version opened in OpenRefine: a project holding its rows (one line a row). Its answer: the project and where
/// to work on it.
pub fn open(st: &Store, home: &Path, client: &Client, which: &str, n: i64) -> Done<Value> {
    let (d, v) = version_of(st, which, n)?;
    let members = members_of(st, v.id)?;
    let csv = table::to_csv(&members).map_err(|e| Failure::new(500, e))?;
    let project = client
        .create(&project_name(&d.slug, n), &csv)
        .map_err(unavailable)?;
    let mut all = sessions(home);
    all.retain(|s| s.project != project);
    all.push(Session {
        project,
        dataset: d.slug.clone(),
        version: v.version,
        rows: members.iter().map(|m| m.digest.clone()).collect(),
        opened: now_secs(),
        url: client.url().to_string(),
    });
    save_sessions(home, &all)?;
    Ok(json!({
        "project": project, "dataset": d.slug, "version": v.version, "rows": members.len(),
        "url": client.project_url(project),
    }))
}

/// The session of an open project.
pub fn session(home: &Path, project: i64) -> Done<Session> {
    sessions(home)
        .into_iter()
        .find(|s| s.project == project)
        .ok_or_else(|| {
            Failure::new(
                404,
                format!("Fusion didn't open OpenRefine project {project} (or it was brought back already)"),
            )
        })
}

/// A project brought back: its rows as the dataset's version, its history in the recipe. The project is deleted
/// from OpenRefine unless `keep`.
pub fn bring_back(
    st: &Store,
    home: &Path,
    client: &Client,
    project: i64,
    mask: &MaskFn<'_>,
    keep: bool,
) -> Done<Value> {
    let s = session(home, project)?;
    let (d, v) = version_of(st, &s.dataset, s.version)?;
    let operations = client.operations(project).map_err(unavailable)?;
    let csv = client.export_csv(project).map_err(unavailable)?;
    let originals: HashMap<String, Member> = members_of(st, v.id)?
        .into_iter()
        .map(|m| (m.digest.clone(), m))
        .collect();
    let edited = table::from_csv(&csv, &originals).map_err(Failure::bad)?;
    let entry = json!({
        "tool": "openrefine", "openrefine": client.version().unwrap_or_default(),
        "project": project, "operations": operations,
    });
    let mut out = bring_rows(
        st,
        &d,
        &v,
        Some(&s.rows),
        &edited,
        mask,
        &entry,
        "OpenRefine",
    )?;
    let mut all = sessions(home);
    all.retain(|x| x.project != project);
    save_sessions(home, &all)?;
    if !keep && let Err(e) = client.delete(project) {
        log::warn!("refine: project {project} stays in OpenRefine: {e}");
    }
    if let Value::Object(o) = &mut out {
        o.insert("operations".into(), json!(operations.len()));
    }
    Ok(out)
}

/// A project closed without bringing anything back (deleted from OpenRefine).
pub fn discard(home: &Path, client: &Client, project: i64) -> Done<Value> {
    session(home, project)?;
    let mut all = sessions(home);
    all.retain(|x| x.project != project);
    save_sessions(home, &all)?;
    client.delete(project).map_err(unavailable)?;
    Ok(json!({"discarded": project}))
}

// ------------------------------------------------------------------------------------------------ history and replay

/// What was done to make a version: its recipe's `refine` entries, oldest first.
pub fn history(v: &Version) -> Vec<Value> {
    let recipe: Value = match v.row.get("recipe") {
        Some(Value::String(s)) => serde_json::from_str(s).unwrap_or(Value::Null),
        Some(other) => other.clone(),
        None => Value::Null,
    };
    recipe
        .get("refine")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

/// The OpenRefine operations that made a version, in order (every OpenRefine entry of its history).
pub fn saved_operations(v: &Version) -> Vec<Value> {
    history(v)
        .iter()
        .filter(|e| e.get("tool").and_then(Value::as_str) == Some("openrefine"))
        .flat_map(|e| {
            e.get("operations")
                .map(crate::client::operations_in)
                .unwrap_or_default()
        })
        .collect()
}

/// The Python scripts that made a version, in order.
pub fn saved_scripts(v: &Version) -> Vec<String> {
    history(v)
        .iter()
        .filter(|e| e.get("tool").and_then(Value::as_str) == Some("python"))
        .filter_map(|e| e.get("code").and_then(Value::as_str).map(str::to_string))
        .collect()
}

/// OpenRefine operations replayed on a version: a project of its rows, the operations applied there, the rows
/// brought back as a version (the project deleted after).
pub fn replay(
    st: &Store,
    home: &Path,
    client: &Client,
    which: &str,
    n: i64,
    operations: &[Value],
    mask: &MaskFn<'_>,
) -> Done<Value> {
    if operations.is_empty() {
        return Err(Failure::bad(
            "no operations to replay (OpenRefine's Undo/Redo › Extract gives them, or name a version refined in OpenRefine)",
        ));
    }
    let opened = open(st, home, client, which, n)?;
    let project = opened.get("project").and_then(Value::as_i64).unwrap_or(0);
    if let Err(e) = client.apply(project, operations) {
        let _ = discard(home, client, project);
        return Err(Failure::bad(e));
    }
    let s = session(home, project)?;
    let (d, v) = version_of(st, &s.dataset, s.version)?;
    let csv = client.export_csv(project).map_err(unavailable)?;
    let originals: HashMap<String, Member> = members_of(st, v.id)?
        .into_iter()
        .map(|m| (m.digest.clone(), m))
        .collect();
    let edited = table::from_csv(&csv, &originals).map_err(Failure::bad);
    let _ = discard(home, client, project);
    let entry = json!({
        "tool": "openrefine", "openrefine": client.version().unwrap_or_default(),
        "replayed": true, "operations": operations,
    });
    bring_rows(
        st,
        &d,
        &v,
        Some(&s.rows),
        &edited?,
        mask,
        &entry,
        "OpenRefine (replayed)",
    )
}

// ------------------------------------------------------------------------------------------------ Python

/// What a script is given: `job['inputs']['input']`.
pub fn script_input(slug: &str, n: i64, members: &[Member]) -> Value {
    json!({
        "dataset": slug, "version": n,
        "rows": members.iter().map(table::to_json).collect::<Vec<_>>(),
    })
}

/// The rows in what a script returned: a list of rows, or `{rows: [...]}`.
pub fn script_rows(out: &Value) -> Result<Vec<Value>, String> {
    match out {
        Value::Array(xs) => Ok(xs.clone()),
        Value::Object(o) => match o.get("rows") {
            Some(Value::Array(xs)) => Ok(xs.clone()),
            _ => Err("the script's run(job) returns the rows: a list, or {\"rows\": [...]}".into()),
        },
        _ => Err("the script's run(job) returns the rows: a list, or {\"rows\": [...]}".into()),
    }
}

/// A Python script run over a version's rows, its rows brought back as a version.
pub async fn python(
    st: &Store,
    home: &Path,
    which: &str,
    n: i64,
    code: &str,
    params: Value,
    mask: &MaskFn<'_>,
) -> Done<Value> {
    let exec = fusion_plugins::python::PythonExec::new(home);
    python_with(exec, st, which, n, code, params, mask).await
}

/// [`python`] with a given executor (tests share one runtime).
pub async fn python_with(
    exec: fusion_plugins::python::PythonExec,
    st: &Store,
    which: &str,
    n: i64,
    code: &str,
    params: Value,
    mask: &MaskFn<'_>,
) -> Done<Value> {
    let home = exec.home.clone();
    if code.trim().is_empty() {
        return Err(Failure::bad("code: the Python to run (def run(job): ...)"));
    }
    let (d, v) = version_of(st, which, n)?;
    let members = members_of(st, v.id)?;
    let input = script_input(&d.slug, n, &members);
    let work =
        crate::host::dir(&home)
            .join("python")
            .join(format!("{}-{}", d.slug, std::process::id()));
    let ran = fusion_plugins::python::try_code_with(exec, code, input, params, &work).await;
    let _ = std::fs::remove_dir_all(&work);
    let reply = ran.map_err(|e| Failure::bad(explain(e)))?;
    let out = reply.outputs.get("out").cloned().unwrap_or(Value::Null);
    let rows = script_rows(&out).map_err(Failure::bad)?;
    let originals: HashMap<String, Member> = members
        .iter()
        .map(|m| (m.digest.clone(), m.clone()))
        .collect();
    let edited = table::from_json(&rows, &originals).map_err(Failure::bad)?;
    let opened: Vec<String> = members.iter().map(|m| m.digest.clone()).collect();
    let entry = json!({
        "tool": "python", "code": code,
        "sha256": fusion_plugins::python::sha256_hex(code.as_bytes()),
    });
    bring_rows(st, &d, &v, Some(&opened), &edited, mask, &entry, "Python")
}

/// A script's failure in words.
pub fn explain(e: fusion_flow::contract::ExecFailure) -> String {
    use fusion_flow::contract::ExecFailure as F;
    match e {
        F::Exit { reply, stderr, .. } => {
            let what = reply
                .and_then(|r| r.error)
                .unwrap_or_else(|| "the script failed".into());
            let tail: Vec<&str> = stderr.lines().rev().take(8).collect();
            let tail: Vec<&str> = tail.into_iter().rev().collect();
            if tail.is_empty() {
                what
            } else {
                format!("{what}: {}", tail.join(" | "))
            }
        }
        F::Timeout(s) => format!("the script ran past its {s} s (raise its time cap)"),
        other => format!("the script couldn't run: {other:?}"),
    }
}
