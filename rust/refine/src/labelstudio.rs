//! A dataset version opened in Label Studio (ADR-092), as it opens in OpenRefine: a project of its own holding one
//! task a row, labelled with a template the owner picks (or changes, or writes), and brought back as a version of the
//! dataset through [`crate::work::bring_rows`] (changed fields masked again, what was done in the recipe).
//!
//! Label Studio is the one Datasets › Fine-tune already runs (`fusion_tune::labelstudio`: Fusion's own VM or the
//! owner's address, its token kept owner-only).
//!
//! What a template's controls mean on the way back, by their `name`:
//! - `keep` (Choices `Keep`/`Drop`): the row's state (kept or dropped); a row left unlabelled keeps its state.
//! - `fixed_input`, `fixed_output` (TextArea): the row's input or output, when something was typed.
//! - anything else: `data.<name>`: a choice (a list when several), a rating's number, a text, a number.

use std::path::{Path, PathBuf};

use fusion_catalogue::Store;
use fusion_datasets::store::{DROPPED, KEPT};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::table::{Edited, MaskFn, Member};
use crate::work::{self, Done, Failure};

/// A template: its key, its name, what it's for, its labelling screen (Label Studio's XML).
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Template {
    pub key: &'static str,
    pub name: &'static str,
    pub about: &'static str,
    pub config: String,
}

const KEEP: &str = r#"  <Choices name="keep" toName="input" choice="single-radio" showInline="true">
    <Choice value="Keep" hotkey="1"/>
    <Choice value="Drop" hotkey="2"/>
  </Choices>"#;

/// The templates offered. `labels` are the choices of the "Label each row" template.
pub fn templates(labels: &[String]) -> Vec<Template> {
    let labels: Vec<String> = if labels.iter().any(|l| !l.trim().is_empty()) {
        labels
            .iter()
            .map(|l| l.trim().to_string())
            .filter(|l| !l.is_empty())
            .collect()
    } else {
        vec!["Good".into(), "Needs work".into(), "Off topic".into()]
    };
    let choices: String = labels
        .iter()
        .map(|l| format!("    <Choice value=\"{}\"/>\n", xml_escape(l)))
        .collect();
    vec![
        Template {
            key: "review",
            name: "Keep or drop, fix the answer",
            about: "Keep or drop each row (1 or 2); type a better answer when it needs one.",
            config: format!(
                "<View>\n  <Header value=\"$kind\" size=\"6\"/>\n  <Text name=\"input\" value=\"$input\"/>\n  \
                 <Header value=\"Answer\" size=\"5\"/>\n  <Text name=\"output\" value=\"$output\"/>\n{KEEP}\n  \
                 <TextArea name=\"fixed_output\" toName=\"input\" placeholder=\"A better answer (empty: keep it as \
                 it is)\" editable=\"true\" maxSubmissions=\"1\" rows=\"4\"/>\n</View>"
            ),
        },
        Template {
            key: "fix",
            name: "Fix both sides",
            about: "Keep or drop each row; rewrite the question or input, the answer or output, or both.",
            config: format!(
                "<View>\n  <Text name=\"input\" value=\"$input\"/>\n  <Text name=\"output\" value=\"$output\"/>\n\
                 {KEEP}\n  <TextArea name=\"fixed_input\" toName=\"input\" placeholder=\"The input, rewritten \
                 (empty: as it is)\" editable=\"true\" maxSubmissions=\"1\"/>\n  <TextArea name=\"fixed_output\" \
                 toName=\"input\" placeholder=\"The output, rewritten (empty: as it is)\" editable=\"true\" \
                 maxSubmissions=\"1\" rows=\"4\"/>\n</View>"
            ),
        },
        Template {
            key: "rate",
            name: "Rate each row",
            about: "A rating from 1 to 5 (kept in data.rating), and keep or drop.",
            config: format!(
                "<View>\n  <Text name=\"input\" value=\"$input\"/>\n  <Text name=\"output\" value=\"$output\"/>\n  \
                 <Rating name=\"rating\" toName=\"input\" maxRating=\"5\" icon=\"star\" size=\"medium\"/>\n{KEEP}\n\
                 </View>"
            ),
        },
        Template {
            key: "label",
            name: "Label each row",
            about: "One label of yours for each row (kept in data.label), and keep or drop.",
            config: format!(
                "<View>\n  <Text name=\"input\" value=\"$input\"/>\n  <Text name=\"output\" value=\"$output\"/>\n  \
                 <Choices name=\"label\" toName=\"input\" choice=\"single-radio\" showInline=\"true\">\n{choices}  \
                 </Choices>\n{KEEP}\n</View>"
            ),
        },
    ]
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// The labelling screen for a template key (or the owner's own XML, which wins when given).
pub fn config_for(template: &str, labels: &[String], own: Option<&str>) -> Done<String> {
    if let Some(x) = own.map(str::trim).filter(|x| !x.is_empty()) {
        if !x.starts_with("<View") {
            return Err(Failure::bad(
                "config: Label Studio's labelling screen, starting <View>",
            ));
        }
        return Ok(x.to_string());
    }
    templates(labels)
        .into_iter()
        .find(|t| t.key == template)
        .map(|t| t.config)
        .ok_or_else(|| Failure::bad(format!("there's no template '{template}'")))
}

/// One task a row: `data.row` its digest, then its fields (`kind`, `input`, `output`, and each `data` key that holds
/// text or a number, as `d_<key>`).
pub fn tasks_of(members: &[Member]) -> Vec<Value> {
    members
        .iter()
        .map(|m| {
            let mut data = Map::new();
            data.insert("row".into(), json!(m.digest));
            data.insert("kind".into(), json!(m.kind));
            data.insert("split".into(), json!(m.split));
            data.insert("state".into(), json!(m.state));
            data.insert("input".into(), json!(m.input));
            data.insert("output".into(), json!(m.output));
            for (k, v) in &m.data {
                if matches!(v, Value::String(_) | Value::Number(_) | Value::Bool(_)) {
                    data.insert(format!("d_{k}"), v.clone());
                }
            }
            json!({"data": data})
        })
        .collect()
}

/// The newest answer of a task (an annotation not cancelled): its results.
fn results(task: &Value) -> Option<Vec<Value>> {
    let anns = task.get("annotations").and_then(Value::as_array)?;
    anns.iter()
        .filter(|a| {
            !a.get("was_cancelled")
                .and_then(Value::as_bool)
                .unwrap_or(false)
        })
        .max_by_key(|a| a.get("id").and_then(Value::as_i64).unwrap_or(0))
        .and_then(|a| a.get("result").and_then(Value::as_array).cloned())
}

/// A result's value, as `data` keeps it: a choice (a list when several), a rating, a text, a number.
fn value_of(r: &Value) -> Option<Value> {
    let v = r.get("value")?;
    if let Some(c) = v.get("choices").and_then(Value::as_array) {
        return Some(if c.len() == 1 {
            c[0].clone()
        } else {
            Value::Array(c.clone())
        });
    }
    if let Some(n) = v.get("rating") {
        return Some(n.clone());
    }
    if let Some(n) = v.get("number") {
        return Some(n.clone());
    }
    if let Some(t) = v.get("text") {
        return Some(match t {
            Value::Array(a) => Value::String(
                a.iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join("\n"),
            ),
            other => other.clone(),
        });
    }
    if let Some(l) = v.get("labels") {
        return Some(l.clone());
    }
    None
}

/// The rows as the export says to make them: every member of the version opened, each changed by its task's newest
/// answer (a task with none leaves its row as it was). Also how many rows were answered.
pub fn apply(members: &[Member], export: &Value) -> (Vec<Edited>, usize) {
    let mut answers: std::collections::HashMap<String, Vec<Value>> = Default::default();
    for task in export.as_array().map(Vec::as_slice).unwrap_or(&[]) {
        if let (Some(row), Some(rs)) = (
            task.pointer("/data/row").and_then(Value::as_str),
            results(task),
        ) {
            answers.insert(row.to_string(), rs);
        }
    }
    let mut answered = 0;
    let out = members
        .iter()
        .map(|m| {
            let mut e = Edited {
                from: Some(m.digest.clone()),
                kind: m.kind.clone(),
                split: m.split.clone(),
                state: m.state.clone(),
                input: m.input.clone(),
                output: m.output.clone(),
                data: m.data.clone(),
            };
            if let Some(rs) = answers.get(&m.digest) {
                answered += 1;
                for r in rs {
                    let name = r.get("from_name").and_then(Value::as_str).unwrap_or("");
                    let Some(v) = value_of(r) else { continue };
                    match name {
                        "keep" => match v.as_str() {
                            Some("Keep") => e.state = KEPT.into(),
                            Some("Drop") => e.state = DROPPED.into(),
                            _ => {}
                        },
                        "fixed_input" | "fixed_output" => {
                            let t = v.as_str().unwrap_or("").trim().to_string();
                            if !t.is_empty() {
                                if name == "fixed_input" {
                                    e.input = t;
                                } else {
                                    e.output = t;
                                }
                            }
                        }
                        "" => {}
                        other => {
                            e.data.insert(other.to_string(), v);
                        }
                    }
                }
            }
            e
        })
        .collect();
    (out, answered)
}

// ------------------------------------------------------------------------------------------------ projects

/// A project Fusion opened in Label Studio: which version it holds, the rows it held then, the screen it used.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Session {
    pub project: i64,
    pub dataset: String,
    pub version: i64,
    #[serde(default)]
    pub rows: Vec<String>,
    #[serde(default)]
    pub template: String,
    #[serde(default)]
    pub config: String,
    #[serde(default)]
    pub opened: f64,
}

fn sessions_path(home: &Path) -> PathBuf {
    crate::host::dir(home).join("labelstudio-projects.json")
}

/// The Label Studio projects open now.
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

/// What talks to Label Studio: the real one, or a test's stand-in.
pub trait Studio {
    fn create_project(&self, title: &str, about: &str, config: &str) -> Result<i64, String>;
    fn import_tasks(&self, project: i64, tasks: &[Value]) -> Result<usize, String>;
    fn export(&self, project: i64) -> Result<Value, String>;
    fn project_url(&self, project: i64) -> String;
}

impl Studio for fusion_tune::labelstudio::Client {
    fn create_project(&self, title: &str, about: &str, config: &str) -> Result<i64, String> {
        fusion_tune::labelstudio::Client::create_project(self, title, about, config)
            .map_err(|e| e.message)
    }
    fn import_tasks(&self, project: i64, tasks: &[Value]) -> Result<usize, String> {
        fusion_tune::labelstudio::Client::import_tasks(self, project, tasks).map_err(|e| e.message)
    }
    fn export(&self, project: i64) -> Result<Value, String> {
        fusion_tune::labelstudio::Client::export(self, project).map_err(|e| e.message)
    }
    fn project_url(&self, project: i64) -> String {
        fusion_tune::labelstudio::Client::project_url(self, project)
    }
}

/// A version opened in Label Studio with this screen: a project of its own, one task a row. Its answer: the project
/// and where to label it.
pub fn open(
    st: &Store,
    home: &Path,
    studio: &dyn Studio,
    which: &str,
    n: i64,
    template: &str,
    config: &str,
) -> Done<Value> {
    let (d, v) = work::version_of(st, which, n)?;
    let members = work::members_of(st, v.id)?;
    if members.is_empty() {
        return Err(Failure::bad(format!(
            "version {n} of {} has no rows",
            d.slug
        )));
    }
    let title = format!("Fusion: {} v{n}", d.slug);
    let project = studio
        .create_project(
            &title,
            "Rows of a Fusion dataset version. Label them, then go back to Fusion: it brings your labels back as a \
             version of the dataset.",
            config,
        )
        .map_err(|e| Failure::new(503, e))?;
    let tasks = tasks_of(&members);
    studio
        .import_tasks(project, &tasks)
        .map_err(|e| Failure::new(503, e))?;
    let mut all = sessions(home);
    all.retain(|s| s.project != project);
    all.push(Session {
        project,
        dataset: d.slug.clone(),
        version: v.version,
        rows: members.iter().map(|m| m.digest.clone()).collect(),
        template: template.to_string(),
        config: config.to_string(),
        opened: now_secs(),
    });
    save_sessions(home, &all)?;
    Ok(json!({
        "project": project, "dataset": d.slug, "version": v.version, "rows": members.len(),
        "url": studio.project_url(project), "tool": "labelstudio",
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
                format!("Fusion didn't open Label Studio project {project} (or it was brought back already)"),
            )
        })
}

/// How many of a project's tasks have an answer now (to tell whether anything was done).
pub fn answered(studio: &dyn Studio, project: i64) -> Done<usize> {
    let export = studio.export(project).map_err(|e| Failure::new(503, e))?;
    Ok(export
        .as_array()
        .map_or(0, |a| a.iter().filter(|t| results(t).is_some()).count()))
}

/// A project brought back: its labels as the dataset's version (the draft itself when the draft was opened, else a
/// new draft), what was done in the recipe. The project stays in Label Studio.
pub fn bring_back(
    st: &Store,
    home: &Path,
    studio: &dyn Studio,
    project: i64,
    mask: &MaskFn<'_>,
) -> Done<Value> {
    let s = session(home, project)?;
    let (d, v) = work::version_of(st, &s.dataset, s.version)?;
    let members = work::members_of(st, v.id)?;
    let opened: Vec<Member> = members
        .iter()
        .filter(|m| s.rows.contains(&m.digest))
        .cloned()
        .collect();
    let export = studio.export(project).map_err(|e| Failure::new(503, e))?;
    let (edited, answered) = apply(&opened, &export);
    let entry = json!({"tool": "labelstudio", "project": project, "template": s.template,
                       "config": s.config, "answered": answered});
    let mut out = work::bring_rows(
        st,
        &d,
        &v,
        Some(&s.rows),
        &edited,
        mask,
        &entry,
        "Label Studio",
    )?;
    let mut all = sessions(home);
    all.retain(|x| x.project != project);
    save_sessions(home, &all)?;
    if let Value::Object(o) = &mut out {
        o.insert("answered".into(), json!(answered));
    }
    Ok(out)
}

/// A project closed without bringing anything back (it stays in Label Studio).
pub fn discard(home: &Path, project: i64) -> Done<Value> {
    session(home, project)?;
    let mut all = sessions(home);
    all.retain(|x| x.project != project);
    save_sessions(home, &all)?;
    Ok(json!({"discarded": project}))
}
