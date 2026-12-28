//! Fixing the archive from a conversation, when the person allowed it for that conversation (its
//! `fixes` setting, off by default): a transcript's misheard words and wrong speakers, and the knowledge
//! graph's names, types, duplicates and relations. Every change goes through the same code as the
//! person's own edits (`fusion_reads::catalog::edit_segment`, `graph_edit`), is kept in their history
//! (lines by batch, merges in the merge log) and can be undone with `undo_fix`. A conversation kept to a
//! collection or a recording changes only those recordings' lines.

use pycompat::{Dict, Py};
use serde_json::{Value, json};

use crate::finding::Scope;
use crate::recordings::{Recordings, hms};
use crate::tools::function;

/// The edits' source in the history: what changed them.
pub const SOURCE: &str = "ask";
/// The most lines `fix_words` changes at once.
pub const MAX_LINES: usize = 200;

/// The fixing tools (with the recordings, when the conversation allows fixes).
pub fn specs() -> Vec<Value> {
    vec![
        function(
            "fix_line",
            "Correct one line of a recording's transcript: its words (misheard words, names spelled wrong) and/or its speaker label. Find the line first (read_recording, search_words): give its time as it shows ('00:12:34') or its number ('#57'), and a few of the words it has now so the right one is changed. The change is kept in the edit history and can be undone with undo_fix.",
            json!({"file_id": {"type": "integer"}, "at": {"type": "string", "description": "the line's time ('00:12:34') or number ('#57')"}, "now": {"type": "string", "description": "a few words the line has now"}, "text": {"type": "string", "description": "the corrected words of the whole line"}, "speaker": {"type": "string", "description": "the corrected speaker label (S1, S2, ...)"}, "why": {"type": "string"}}),
            &["file_id", "at"],
        ),
        function(
            "fix_words",
            "Correct the same misheard word or name everywhere in one recording's transcript (whole words, any case): first without apply, to see the lines it would change, then with apply=true to change them, all as one batch (undo_fix puts them back).",
            json!({"file_id": {"type": "integer"}, "find": {"type": "string"}, "replace": {"type": "string"}, "apply": {"type": "boolean", "description": "change them (default: only show them)"}}),
            &["file_id", "find", "replace"],
        ),
        function(
            "graph_fix",
            "Correct a thing in the knowledge graph (an id from graph_find, e12): its name, type (Person, Location, Organization, Event, Date, Product, Concept), description or notes.",
            json!({"id": {"type": "string"}, "name": {"type": "string"}, "type": {"type": "string"}, "description": {"type": "string"}, "notes": {"type": "string"}}),
            &["id"],
        ),
        function(
            "graph_merge",
            "Merge things in the knowledge graph that are one and the same (the same person under two spellings): the others go into keep, with their mentions, relations and names (kept as other names). Undo with undo_fix.",
            json!({"keep": {"type": "string", "description": "e12"}, "others": {"type": "array", "items": {"type": "string"}, "description": "e13, e14"}}),
            &["keep", "others"],
        ),
        function(
            "graph_link",
            "Add a relation between two things in the knowledge graph (from, to, type: e.g. 'parent of', 'works at', 'lives in'), or take one out (remove: the relation's id, r5, as graph_walk shows it).",
            json!({"from": {"type": "string"}, "to": {"type": "string"}, "type": {"type": "string"}, "description": {"type": "string"}, "remove": {"type": "string"}}),
            &[],
        ),
        function(
            "graph_forget",
            "Take a thing out of the knowledge graph (not a person: something picked out by mistake), with its mentions and relations; ban=true keeps that name from being picked out again.",
            json!({"id": {"type": "string"}, "ban": {"type": "boolean"}}),
            &["id"],
        ),
        function(
            "undo_fix",
            "Undo a change made here: a transcript batch (file_id and batch, as fix_line or fix_words gave them) or a merge (merge, as graph_merge gave it).",
            json!({"file_id": {"type": "integer"}, "batch": {"type": "string"}, "merge": {"type": "integer"}}),
            &[],
        ),
    ]
}

pub fn is_fix(name: &str) -> bool {
    matches!(
        name,
        "fix_line"
            | "fix_words"
            | "graph_fix"
            | "graph_merge"
            | "graph_link"
            | "graph_forget"
            | "undo_fix"
    )
}

fn s<'a>(a: &'a Value, k: &str) -> &'a str {
    a.get(k).and_then(Value::as_str).unwrap_or_default().trim()
}

fn n(a: &Value, k: &str) -> Option<i64> {
    match a.get(k) {
        Some(Value::Number(x)) => x.as_i64(),
        Some(Value::String(t)) => t.trim().trim_start_matches('#').parse().ok(),
        _ => None,
    }
}

/// `e12`, `12`, `#12`: an entity's id.
fn entity(v: &str) -> Result<i64, String> {
    v.trim()
        .trim_start_matches(['e', 'E', '#'])
        .parse()
        .map_err(|_| format!("{v:?} isn't a thing's id (like e12: graph_find gives them)"))
}

fn err(e: fusion_config::PyError) -> String {
    e.message
}

fn in_scope(scope: Option<&Scope>, file: i64) -> Result<(), String> {
    match scope {
        Some(sc) if !sc.ids.contains(&file) => Err(format!(
            "#{file} isn't in {}: this conversation changes only its recordings",
            sc.name
        )),
        _ => Ok(()),
    }
}

fn entity_name(rec: &Recordings, id: i64) -> Result<String, String> {
    let rows = rec.rows(
        "SELECT name FROM kg_entities WHERE id = ?",
        &[Py::Int(id.into())],
    )?;
    rows.first()
        .and_then(|r| r.get_str("name"))
        .map(Py::to_str)
        .ok_or_else(|| format!("no e{id} in the graph"))
}

struct Line {
    idx: i64,
    t0: f64,
    speaker: String,
    text: String,
}

fn lines(rec: &Recordings, file: i64) -> Result<Vec<Line>, String> {
    let rows = rec.rows(
        "SELECT idx, t0, speaker, text FROM segments WHERE media_id = ? AND text != '' ORDER BY idx",
        &[Py::Int(file.into())],
    )?;
    if rows.is_empty() {
        return Err(format!("#{file} has no transcript"));
    }
    Ok(rows
        .iter()
        .map(|r| Line {
            idx: r
                .get_str("idx")
                .and_then(fusion_reads::py::number)
                .unwrap_or(-1.0) as i64,
            t0: r
                .get_str("t0")
                .and_then(fusion_reads::py::number)
                .unwrap_or(0.0),
            speaker: r
                .get_str("speaker")
                .filter(|v| v.truthy())
                .map(Py::to_str)
                .unwrap_or_default(),
            text: r.get_str("text").map(Py::to_str).unwrap_or_default(),
        })
        .collect())
}

fn show(l: &Line) -> String {
    format!(
        "#{} [{}] {}{}",
        l.idx,
        hms(l.t0),
        if l.speaker.is_empty() {
            String::new()
        } else {
            format!("{}: ", l.speaker)
        },
        l.text
    )
}

/// The line meant by `at` ('#57', or a time) and `now` (words it has).
fn pick<'a>(all: &'a [Line], at: &str, now: &str) -> Result<&'a Line, String> {
    let now = now.to_lowercase();
    let has = |l: &Line| now.is_empty() || l.text.to_lowercase().contains(&now);
    if let Some(i) = at.strip_prefix('#') {
        let i: i64 = i
            .trim()
            .parse()
            .map_err(|_| format!("at: {at:?} isn't a line number"))?;
        let l = all
            .iter()
            .find(|l| l.idx == i)
            .ok_or_else(|| format!("no line #{i}"))?;
        if !has(l) {
            return Err(format!(
                "line #{i} doesn't have {now:?}; it is: {}",
                show(l)
            ));
        }
        return Ok(l);
    }
    let t = crate::recordings::time_of(&json!(at))
        .ok_or_else(|| format!("at: {at:?}: a time (00:12:34) or a line number (#57)"))?;
    // the times shown are whole seconds: the lines that start in that second, else the one playing then
    let mut near: Vec<&Line> = all
        .iter()
        .filter(|l| l.t0 >= t - 0.5 && l.t0 < t + 1.0)
        .collect();
    if near.is_empty()
        && let Some(l) = all.iter().rev().find(|l| l.t0 <= t)
    {
        near.push(l);
    }
    let fits: Vec<&Line> = near.iter().copied().filter(|l| has(l)).collect();
    match fits.as_slice() {
        [one] => Ok(one),
        [] if near.is_empty() => Err(format!("no line at {at}")),
        [] => Err(format!(
            "no line at {at} has {now:?}; there: {}",
            near.iter().map(|l| show(l)).collect::<Vec<_>>().join(" | ")
        )),
        many => Err(format!(
            "{} lines at {at}: give its number (#..) or words it has: {}",
            many.len(),
            many.iter().map(|l| show(l)).collect::<Vec<_>>().join(" | ")
        )),
    }
}

fn whole_word(find: &str) -> Result<regex::Regex, String> {
    let w = find.trim();
    if w.is_empty() {
        return Err("find: the word or words to correct".into());
    }
    regex::RegexBuilder::new(&format!(r"(?i)\b{}\b", regex::escape(w)))
        .build()
        .map_err(|e| format!("find: {e}"))
}

/// Run a fixing tool (blocking: the catalogue).
pub fn run(
    rec: &Recordings,
    scope: Option<&Scope>,
    name: &str,
    a: &Value,
) -> Result<String, String> {
    run_noting(rec, scope, name, a, &mut Vec::new())
}

/// [`run`], which also gives how to put back what it changed: steps for [`put_back`], in the order they're done.
/// Empty: nothing changed.
pub fn run_noting(
    rec: &Recordings,
    scope: Option<&Scope>,
    name: &str,
    a: &Value,
    undo: &mut Vec<Value>,
) -> Result<String, String> {
    let st = rec.store();
    match name {
        "fix_line" => {
            let file = n(a, "file_id").ok_or("file_id: the recording's id")?;
            in_scope(scope, file)?;
            let (text, speaker) = (s(a, "text"), s(a, "speaker"));
            if text.is_empty() && speaker.is_empty() {
                return Err("say what the line should be: text and/or speaker".into());
            }
            let all = lines(rec, file)?;
            let l = pick(&all, s(a, "at"), s(a, "now"))?;
            let before = show(l);
            let out = fusion_reads::catalog::edit_segment(
                st,
                file,
                l.idx,
                (!text.is_empty()).then(|| text.to_string()),
                (!speaker.is_empty()).then(|| speaker.to_string()),
                None,
                SOURCE,
                true,
            )
            .map_err(err)?;
            let out = pycompat::to_json(&out);
            if out["changed"].as_array().is_none_or(Vec::is_empty) {
                return Ok(format!("unchanged: the line already says that: {before}"));
            }
            let after = lines(rec, file)?
                .into_iter()
                .find(|x| x.idx == l.idx)
                .map(|x| show(&x))
                .unwrap_or_default();
            undo.push(
                json!({"tool": "undo_fix", "args": {"file_id": file, "batch": out["batch"]}}),
            );
            Ok(format!(
                "changed in #{file} (batch {}; undo_fix file_id={file} batch={} puts it back):\nwas: {before}\nnow: {after} [#{file} @ {}]",
                out["batch"].as_str().unwrap_or_default(),
                out["batch"].as_str().unwrap_or_default(),
                hms(l.t0)
            ))
        }
        "fix_words" => {
            let file = n(a, "file_id").ok_or("file_id: the recording's id")?;
            in_scope(scope, file)?;
            let re = whole_word(s(a, "find"))?;
            let replace = s(a, "replace");
            if replace.is_empty() {
                return Err(
                    "replace: what it should say (to take a line out, ask the person)".into(),
                );
            }
            let all = lines(rec, file)?;
            let hits: Vec<(&Line, String)> = all
                .iter()
                .filter(|l| re.is_match(&l.text))
                .map(|l| {
                    (
                        l,
                        re.replace_all(&l.text, regex::NoExpand(replace))
                            .into_owned(),
                    )
                })
                .filter(|(l, new)| *new != l.text)
                .collect();
            if hits.is_empty() {
                return Ok(format!(
                    "no line of #{file} has {:?} as a word",
                    s(a, "find")
                ));
            }
            if hits.len() > MAX_LINES {
                return Err(format!(
                    "{} lines have it: at most {MAX_LINES} at once (make find more exact)",
                    hits.len()
                ));
            }
            let listing = hits
                .iter()
                .take(30)
                .map(|(l, new)| format!("#{} [{}] {}  ->  {new}", l.idx, hms(l.t0), l.text))
                .collect::<Vec<_>>()
                .join("\n");
            let more = if hits.len() > 30 {
                format!("\n... and {} more", hits.len() - 30)
            } else {
                String::new()
            };
            if a.get("apply").and_then(Value::as_bool) != Some(true) {
                return Ok(format!(
                    "{} line{} of #{file} would change (nothing changed yet; call again with apply=true):\n{listing}{more}",
                    hits.len(),
                    if hits.len() == 1 { "" } else { "s" }
                ));
            }
            fusion_reads::versions::ensure_original(st, file).map_err(err)?;
            let batch = fusion_reads::catalog::new_batch();
            for (l, new) in &hits {
                fusion_reads::catalog::edit_segment(
                    st,
                    file,
                    l.idx,
                    Some(new.clone()),
                    None,
                    Some(&batch),
                    SOURCE,
                    false,
                )
                .map_err(err)?;
            }
            fusion_reads::catalog::touch(st, file, None).map_err(err)?;
            fusion_reads::db::commit(st).map_err(err)?;
            fusion_reads::catalog::write_sidecars(st, file).map_err(err)?;
            undo.push(json!({"tool": "undo_fix", "args": {"file_id": file, "batch": batch}}));
            Ok(format!(
                "changed {} line{} of #{file} (batch {batch}; undo_fix file_id={file} batch={batch} puts them back):\n{listing}{more}",
                hits.len(),
                if hits.len() == 1 { "" } else { "s" }
            ))
        }
        "graph_fix" => {
            let id = entity(s(a, "id"))?;
            let before = entity_name(rec, id)?;
            let mut changes = Dict::new();
            for k in ["name", "type", "description", "notes"] {
                if let Some(v) = a.get(k).and_then(Value::as_str) {
                    changes.insert(Py::Str(k.into()), Py::Str(v.trim().into()));
                }
            }
            if changes.is_empty() {
                return Err("say what to change: name, type, description or notes".into());
            }
            let old = rec.rows(
                "SELECT name, type, description, notes FROM kg_entities WHERE id = ?",
                &[Py::Int(id.into())],
            )?;
            fusion_reads::graph_edit::edit(st, id, &changes).map_err(err)?;
            if let Some(old) = old.first() {
                let mut args = json!({"id": format!("e{id}")});
                for (k, _) in changes.iter() {
                    let k = k.to_str();
                    args[&k] = match old.get_str(&k) {
                        Some(v) if v.truthy() => json!(v.to_str()),
                        _ => json!(""),
                    };
                }
                undo.push(json!({"tool": "graph_fix", "args": args}));
            }
            let r = rec.rows(
                "SELECT name, type FROM kg_entities WHERE id = ?",
                &[Py::Int(id.into())],
            )?;
            let now = r
                .first()
                .map(|r| {
                    format!(
                        "{} ({})",
                        r.get_str("name").map(Py::to_str).unwrap_or_default(),
                        r.get_str("type").map(Py::to_str).unwrap_or_default()
                    )
                })
                .unwrap_or_default();
            Ok(format!("e{id} was {before:?}, now {now}"))
        }
        "graph_merge" => {
            let keep = entity(s(a, "keep"))?;
            let others: Vec<i64> = match a.get("others") {
                Some(Value::Array(v)) => v
                    .iter()
                    .map(|x| match x {
                        Value::Number(n) => n.as_i64().ok_or_else(|| x.to_string()),
                        _ => entity(x.as_str().unwrap_or_default()),
                    })
                    .collect::<Result<_, _>>()?,
                Some(Value::String(t)) => t
                    .split([',', ' '])
                    .filter(|x| !x.trim().is_empty())
                    .map(entity)
                    .collect::<Result<_, _>>()?,
                _ => Vec::new(),
            };
            let others: Vec<i64> = others.into_iter().filter(|o| *o != keep).collect();
            if others.is_empty() {
                return Err("others: the things to merge into keep (e13, e14)".into());
            }
            let kept = entity_name(rec, keep)?;
            let names = others
                .iter()
                .map(|o| entity_name(rec, *o).map(|n| format!("e{o} {n:?}")))
                .collect::<Result<Vec<_>, _>>()?;
            let done = fusion_reads::graph_edit::merge(st, keep, &others, SOURCE).map_err(err)?;
            let logs = rec.rows(
                "SELECT id FROM kg_merges WHERE kept = ? ORDER BY id DESC LIMIT ?",
                &[Py::Int(keep.into()), Py::Int((done.len() as i64).into())],
            )?;
            let ids: Vec<String> = logs
                .iter()
                .filter_map(|r| r.get_str("id").map(Py::to_str))
                .collect();
            // the last merge comes apart first
            for m in ids.iter().filter_map(|m| m.parse::<i64>().ok()) {
                undo.push(json!({"tool": "undo_fix", "args": {"merge": m}}));
            }
            Ok(format!(
                "merged {} into e{keep} {kept:?} (undo_fix merge=<id> puts one back; merge ids: {})",
                names.join(", "),
                ids.join(", ")
            ))
        }
        "graph_link" => {
            if !s(a, "remove").is_empty() {
                let rid: i64 = s(a, "remove")
                    .trim_start_matches(['r', 'R', '#'])
                    .parse()
                    .map_err(|_| "remove: the relation's id (r5)".to_string())?;
                let old = rec.rows(
                    "SELECT src, dst, type, description FROM kg_relations WHERE id = ?",
                    &[Py::Int(rid.into())],
                )?;
                fusion_reads::graph_edit::delete_relation(st, rid).map_err(err)?;
                if let Some(o) = old.first() {
                    let t = |k: &str| {
                        o.get_str(k)
                            .filter(|v| v.truthy())
                            .map(Py::to_str)
                            .unwrap_or_default()
                    };
                    undo.push(json!({"tool": "graph_link", "args": {
                        "from": format!("e{}", t("src")), "to": format!("e{}", t("dst")),
                        "type": t("type"), "description": t("description")}}));
                }
                return Ok(format!("took out relation r{rid}"));
            }
            let (from, to) = (entity(s(a, "from"))?, entity(s(a, "to"))?);
            let typ = s(a, "type");
            let (fname, tname) = (entity_name(rec, from)?, entity_name(rec, to)?);
            let rid =
                fusion_reads::graph_edit::add_relation(st, from, to, typ, s(a, "description"))
                    .map_err(err)?;
            undo.push(json!({"tool": "graph_link", "args": {"remove": format!("r{rid}")}}));
            Ok(format!(
                "added r{rid}: e{from} {fname:?} -{typ}-> e{to} {tname:?} (graph_link remove=r{rid} takes it out)"
            ))
        }
        "graph_forget" => {
            let id = entity(s(a, "id"))?;
            let r = rec.rows(
                "SELECT name, type FROM kg_entities WHERE id = ?",
                &[Py::Int(id.into())],
            )?;
            let Some(row) = r.first() else {
                return Err(format!("no e{id} in the graph"));
            };
            let (name, typ) = (
                row.get_str("name").map(Py::to_str).unwrap_or_default(),
                row.get_str("type").map(Py::to_str).unwrap_or_default(),
            );
            if typ == "Person" {
                return Err(format!(
                    "e{id} {name:?} is a person: people stay unless the person removes them (merge a duplicate instead)"
                ));
            }
            let ban = a.get("ban").and_then(Value::as_bool) == Some(true);
            let kept = fusion_reads::graph_edit::forgotten(st, id).map_err(err)?;
            fusion_reads::graph_edit::forget(st, id, ban).map_err(err)?;
            undo.push(json!({"tool": "bring_back", "args": {"kept": kept}}));
            Ok(format!(
                "took e{id} {name:?} ({typ}) out of the graph{}",
                if ban {
                    "; the name won't be picked out again"
                } else {
                    ""
                }
            ))
        }
        "undo_fix" => {
            if let Some(m) = n(a, "merge") {
                let back = fusion_reads::graph_edit::undo_merge(st, m).map_err(err)?;
                return Ok(format!("merge {m} undone: e{back} is back"));
            }
            let file = n(a, "file_id").ok_or("file_id and batch, or merge")?;
            in_scope(scope, file)?;
            let batch = s(a, "batch");
            if batch.is_empty() {
                return Err("batch: as fix_line or fix_words gave it".into());
            }
            let out = fusion_reads::versions::revert_batch(st, file, batch).map_err(err)?;
            let out = pycompat::to_json(&out);
            Ok(format!("put back batch {batch} of #{file}: {out}"))
        }
        other => Err(format!("unknown tool {other}")),
    }
}

/// A value as plain words.
pub(crate) fn word(v: &Value) -> String {
    match v {
        Value::String(s) => s.trim().to_string(),
        Value::Null => String::new(),
        v => v.to_string(),
    }
}

/// A change as the conversation's list of changes says it: a title, and what it was and is now.
pub(crate) fn said(tool: &str, args: &Value, text: &str) -> (String, String) {
    let file = word(&args["file_id"]);
    let label = match tool {
        "fix_line" => format!("Corrected a line of recording #{file}"),
        "fix_words" => format!(
            "Corrected “{}” to “{}” in recording #{file}",
            word(&args["find"]),
            word(&args["replace"])
        ),
        "graph_fix" => "Corrected a name in the graph".into(),
        "graph_merge" => "Merged names in the graph".into(),
        "graph_link" if args["remove"].is_null() => "Added a relation to the graph".into(),
        "graph_link" => "Took a relation out of the graph".into(),
        "graph_forget" => "Took a name out of the graph".into(),
        t => t.replace('_', " "),
    };
    // the first line of a transcript fix is for the model (its batch, how to undo it)
    let text = match text.split_once('\n') {
        Some((_, rest)) if tool.starts_with("fix_") => rest,
        _ => text,
    };
    // so is what a graph tool says in brackets about undoing
    let mut detail = text.to_string();
    for hint in [" (undo_fix ", " (graph_link remove="] {
        if let Some(a) = detail.find(hint)
            && let Some(b) = detail[a..].rfind(')')
        {
            detail.replace_range(a..=a + b, "");
        }
    }
    (label, detail)
}

/// Puts a change back, from the steps [`run_noting`] gave.
pub fn put_back(rec: &Recordings, steps: &[Value]) -> Result<String, String> {
    let mut said = Vec::new();
    for st in steps {
        let args = &st["args"];
        said.push(match st["tool"].as_str().unwrap_or_default() {
            "bring_back" => {
                let id = fusion_reads::graph_edit::bring_back(
                    rec.store(),
                    args["kept"].as_str().unwrap_or_default(),
                )
                .map_err(err)?;
                format!("e{id} is back")
            }
            tool => run(rec, None, tool, args)?,
        });
    }
    Ok(said.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fx {
        dir: std::path::PathBuf,
        rec: Recordings,
    }

    impl Drop for Fx {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    /// A copy of the fixture catalogue, its recordings moved into the copy's own folder (edits rewrite
    /// the transcript files beside them).
    fn fx() -> Fx {
        let dir = std::env::temp_dir().join(format!("fusion-fix-{}", fastrand::u64(..)));
        std::fs::create_dir_all(dir.join("media")).unwrap();
        let db = dir.join("pytts.db");
        std::fs::copy(
            concat!(env!("CARGO_MANIFEST_DIR"), "/../fixture/home/pytts.db"),
            &db,
        )
        .unwrap();
        let rec = Recordings::open(&db.to_string_lossy()).unwrap();
        let media = dir.join("media").to_string_lossy().to_string();
        rec.store()
            .with(|d| {
                d.execute(
                    "UPDATE media SET path = ? || '/' || name, dir = ?",
                    &[Py::Str(media.clone()), Py::Str(media.clone())],
                )?;
                d.commit()
            })
            .unwrap_or_else(|e| panic!("{}", e.message));
        Fx { dir, rec }
    }

    fn text_of(rec: &Recordings, file: i64, idx: i64) -> String {
        lines(rec, file)
            .unwrap()
            .into_iter()
            .find(|l| l.idx == idx)
            .map(|l| l.text)
            .unwrap()
    }

    #[test]
    fn a_line_is_corrected_and_put_back() {
        let f = fx();
        let out = run(
            &f.rec,
            None,
            "fix_line",
            &json!({"file_id": 1, "at": "00:00:06", "now": "Sara", "text": "aur Saira ko bhi bata dena ke party ka card aa gaya hai"}),
        )
        .unwrap();
        assert!(out.contains("now: #2 [00:00:06] S1: aur Saira"), "{out}");
        assert_eq!(
            text_of(&f.rec, 1, 2),
            "aur Saira ko bhi bata dena ke party ka card aa gaya hai"
        );
        let batch = out
            .split("batch ")
            .nth(1)
            .and_then(|x| x.split(';').next())
            .unwrap()
            .to_string();
        let undo = run(
            &f.rec,
            None,
            "undo_fix",
            &json!({"file_id": 1, "batch": batch}),
        )
        .unwrap();
        assert!(undo.starts_with("put back"), "{undo}");
        assert!(text_of(&f.rec, 1, 2).contains(" Sara "));
        // by number, and the wrong words are refused
        assert!(
            run(
                &f.rec,
                None,
                "fix_line",
                &json!({"file_id": 1, "at": "#2", "now": "zzz", "text": "x"})
            )
            .unwrap_err()
            .contains("doesn't have")
        );
        assert!(
            run(&f.rec, None, "fix_line", &json!({"file_id": 1, "at": "#2"}))
                .unwrap_err()
                .contains("say what")
        );
        // a conversation kept to #3 doesn't change #1
        let sc = Scope::new("the recording #3", vec![3], None, Some(3));
        assert!(
            run(
                &f.rec,
                Some(&sc),
                "fix_line",
                &json!({"file_id": 1, "at": "#2", "text": "x y"})
            )
            .unwrap_err()
            .contains("isn't in")
        );
    }

    #[test]
    fn a_word_is_corrected_everywhere_in_a_recording_after_a_look() {
        let f = fx();
        let all = lines(&f.rec, 1).unwrap();
        let n = all
            .iter()
            .filter(|l| whole_word("party").unwrap().is_match(&l.text))
            .count();
        assert!(n >= 1);
        let look = run(
            &f.rec,
            None,
            "fix_words",
            &json!({"file_id": 1, "find": "PARTY", "replace": "parti"}),
        )
        .unwrap();
        assert!(look.contains("nothing changed yet"), "{look}");
        assert!(text_of(&f.rec, 1, 2).contains("party"));
        let done = run(
            &f.rec,
            None,
            "fix_words",
            &json!({"file_id": 1, "find": "party", "replace": "parti", "apply": true}),
        )
        .unwrap();
        assert!(done.starts_with(&format!("changed {n} line")), "{done}");
        assert!(text_of(&f.rec, 1, 2).contains(" parti "));
        // the transcript file beside the recording was rewritten
        assert!(
            std::fs::read_dir(f.dir.join("media"))
                .unwrap()
                .flatten()
                .any(|e| e.path().extension().is_some_and(|x| x == "txt"))
        );
        let batch = done
            .split("batch ")
            .nth(1)
            .and_then(|x| x.split(';').next())
            .unwrap()
            .to_string();
        run(
            &f.rec,
            None,
            "undo_fix",
            &json!({"file_id": 1, "batch": batch}),
        )
        .unwrap();
        assert!(text_of(&f.rec, 1, 2).contains(" party "));
    }

    #[test]
    fn the_graph_is_corrected_merged_linked_and_put_back() {
        let f = fx();
        let out = run(
            &f.rec,
            None,
            "graph_fix",
            &json!({"id": "e5", "name": "Saira"}),
        )
        .unwrap();
        assert!(out.contains("was \"Sara\", now Saira (Person)"), "{out}");
        let link = run(
            &f.rec,
            None,
            "graph_link",
            &json!({"from": "e4", "to": "e5", "type": "parent of"}),
        )
        .unwrap();
        assert!(link.contains("-parent of-> e5 \"Saira\""), "{link}");
        let rid = link
            .split("added r")
            .nth(1)
            .and_then(|x| x.split(':').next())
            .unwrap()
            .to_string();
        run(
            &f.rec,
            None,
            "graph_link",
            &json!({"remove": format!("r{rid}")}),
        )
        .unwrap();
        let merged = run(
            &f.rec,
            None,
            "graph_merge",
            &json!({"keep": "e3", "others": ["e1"]}),
        )
        .unwrap();
        assert!(merged.contains("merged e1 \"Tariq\" into e3"), "{merged}");
        assert!(entity_name(&f.rec, 1).is_err());
        let m: i64 = merged
            .rsplit("merge ids: ")
            .next()
            .and_then(|x| x.trim_end_matches(')').parse().ok())
            .unwrap();
        run(&f.rec, None, "undo_fix", &json!({"merge": m})).unwrap();
        assert_eq!(entity_name(&f.rec, 1).unwrap(), "Tariq");
        // people aren't forgotten; other things are
        assert!(
            run(&f.rec, None, "graph_forget", &json!({"id": "e4"}))
                .unwrap_err()
                .contains("is a person")
        );
        let gone = run(&f.rec, None, "graph_forget", &json!({"id": "e2"})).unwrap();
        assert!(gone.contains("took e2"), "{gone}");
        assert!(entity_name(&f.rec, 2).is_err());
    }

    /// Each fix gives the steps that put it back, and they do.
    #[test]
    fn every_change_gives_its_way_back() {
        let f = fx();
        let entities = |f: &Fx| -> Vec<String> {
            ["kg_entities", "kg_relations", "kg_evidence"]
                .iter()
                .flat_map(|t| {
                    let cols = if *t == "kg_entities" {
                        "id || name || type"
                    } else {
                        "id"
                    };
                    f.rec
                        .rows(&format!("SELECT {cols} AS x FROM {t} ORDER BY id"), &[])
                        .unwrap()
                        .into_iter()
                        .map(move |r| format!("{t}:{}", r.get_str("x").unwrap().to_str()))
                })
                .collect()
        };
        let before = entities(&f);
        let thing = f
            .rec
            .rows(
                "SELECT id FROM kg_entities WHERE type != 'Person' ORDER BY id LIMIT 1",
                &[],
            )
            .unwrap()[0]
            .get_str("id")
            .unwrap()
            .to_str();
        let todo = [
            (
                "graph_fix",
                json!({"id": "e5", "name": "Saira", "notes": "x"}),
            ),
            (
                "graph_link",
                json!({"from": "e4", "to": "e5", "type": "parent of"}),
            ),
            ("graph_merge", json!({"keep": "e4", "others": ["e5"]})),
            ("graph_forget", json!({"id": thing, "ban": true})),
        ];
        for (tool, args) in todo {
            let mut undo = Vec::new();
            let text = run_noting(&f.rec, None, tool, &args, &mut undo).unwrap();
            assert!(!undo.is_empty(), "{tool}: {text}");
            assert_ne!(entities(&f), before, "{tool}");
            let (_, detail) = said(tool, &args, &text);
            assert!(!detail.contains("undo_fix"), "{detail}");
            put_back(&f.rec, &undo).unwrap();
            assert_eq!(entities(&f), before, "{tool}");
        }
        let mut undo = Vec::new();
        let args = json!({"file_id": 1, "find": "party", "replace": "parti", "apply": true});
        let text = run_noting(&f.rec, None, "fix_words", &args, &mut undo).unwrap();
        assert!(said("fix_words", &args, &text).1.contains("->"), "{text}");
        put_back(&f.rec, &undo).unwrap();
        assert!(text_of(&f.rec, 1, 2).contains(" party "));
    }
}
