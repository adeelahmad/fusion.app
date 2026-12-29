//! Eval sets (2026-12-07): rows held out of training, carved from a frozen version, to measure a base model against
//! a fine-tuned one on.
//!
//! A set is the version's `test` rows (or `validation`'s, when asked): the split already keeps a recording's rows
//! together (`shape::split_of`), so no recording is in both. Rows whose question also appears in the train split
//! (the same words, spaces and case aside) are left out too, so a model can't score by remembering one. Up to `size`
//! rows are kept, picked by a fixed seed (the same version, split, size and seed always give the same set).
//!
//! A set is written once to `<home>/evals/sets/<id>/`: `set.jsonl` (`{id, input, output, kind}` per row) and
//! `manifest.json` (the dataset, the version and its digest, the split, seed and size, the rows, the rows left out
//! and why, and the set's own digest). Asked again, the same files.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use fusion_catalogue::Store;
use fusion_config::{PyError, Result};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::export;
use crate::keys::hex;
use crate::store::{Dataset, Version};

/// What a set is carved by.
#[derive(Clone, Debug, PartialEq)]
pub struct Options {
    /// `test` (the default) or `validation`.
    pub split: String,
    /// At most this many rows (1 to 5000).
    pub size: usize,
    pub seed: String,
}

impl Default for Options {
    fn default() -> Options {
        Options {
            split: "test".into(),
            size: 100,
            seed: "fusion".into(),
        }
    }
}

/// A set, as written.
#[derive(Clone, Debug, PartialEq)]
pub struct EvalSet {
    pub id: String,
    pub dir: PathBuf,
    pub rows: usize,
    pub manifest: Value,
}

impl EvalSet {
    pub fn file(&self) -> PathBuf {
        self.dir.join("set.jsonl")
    }

    pub fn to_json(&self) -> Value {
        let mut m = self.manifest.clone();
        m["id"] = json!(self.id);
        m["dir"] = json!(self.dir.to_string_lossy());
        m["file"] = json!(self.file().to_string_lossy());
        m
    }

    /// The set's rows (`{id, input, output, kind}`).
    pub fn read(&self) -> Result<Vec<Value>> {
        read_rows(&self.file())
    }
}

pub fn read_rows(file: &Path) -> Result<Vec<Value>> {
    let text = fusion_crypt::door::read_to_string(file)
        .map_err(|e| PyError::new("OSError", format!("can't read {}: {e}", file.display())))?;
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| {
            serde_json::from_str(l)
                .map_err(|e| PyError::new("ValueError", format!("{}: {e}", file.display())))
        })
        .collect()
}

pub fn dir(home: &Path) -> PathBuf {
    home.join("evals").join("sets")
}

/// A question as compared for leaks (and an answer as scored): its words, lower-case, single-spaced, without the
/// punctuation around them ("Run it!" is "run it").
pub fn normalized(s: &str) -> String {
    s.split_whitespace()
        .map(|w| {
            w.trim_matches(|c: char| !c.is_alphanumeric())
                .to_lowercase()
        })
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn sha(s: &str) -> String {
    hex(&Sha256::digest(s.as_bytes()))
}

/// Picks the set from a version's exported rows (`{id, split, input, output, kind}` each): Ok((kept, left out for
/// leaking)). Pure, so it's tested alone.
pub fn carve(rows: &[Value], o: &Options) -> (Vec<Value>, usize) {
    let trained: BTreeSet<String> = rows
        .iter()
        .filter(|r| r["split"] == "train")
        .filter_map(|r| r["input"].as_str().map(normalized))
        .collect();
    let mut leaked = 0;
    let mut held: Vec<(String, Value)> = rows
        .iter()
        .filter(|r| r["split"] == json!(o.split))
        .filter(|r| {
            r["input"].as_str().is_some_and(|s| !s.trim().is_empty())
                && r["output"].as_str().is_some_and(|s| !s.trim().is_empty())
        })
        .filter(|r| {
            let leak = trained.contains(&normalized(r["input"].as_str().unwrap_or("")));
            leaked += usize::from(leak);
            !leak
        })
        .map(|r| {
            let id = r["id"].as_str().unwrap_or("").to_string();
            (
                sha(&format!("{}:{id}", o.seed)),
                json!({"id": id, "input": r["input"], "output": r["output"], "kind": r["kind"]}),
            )
        })
        .collect();
    held.sort_by(|a, b| a.0.cmp(&b.0));
    held.truncate(o.size.clamp(1, 5000));
    let mut kept: Vec<Value> = held.into_iter().map(|h| h.1).collect();
    kept.sort_by(|a, b| a["id"].as_str().cmp(&b["id"].as_str()));
    (kept, leaked)
}

/// The set for a frozen version (made, or the one made before with the same options).
pub fn build(st: &Store, home: &Path, d: &Dataset, v: &Version, o: &Options) -> Result<EvalSet> {
    if !matches!(o.split.as_str(), "test" | "validation") {
        return Err(PyError::new(
            "ValueError",
            format!(
                "an eval set is carved from the test or validation split, not `{}`",
                o.split
            ),
        ));
    }
    let digest = v.digest.clone().unwrap_or_default();
    let id = format!(
        "{}-v{}-{}-{}",
        d.slug,
        v.version,
        o.split,
        &sha(&format!("{digest}:{}:{}:{}", o.split, o.size, o.seed))[..10]
    );
    let to = dir(home).join(&id);
    if let Ok(m) = fusion_crypt::door::read(to.join("manifest.json"))
        && let Ok(manifest) = serde_json::from_slice::<Value>(&m)
        && to.join("set.jsonl").is_file()
    {
        let rows = manifest["rows"].as_u64().unwrap_or(0) as usize;
        return Ok(EvalSet {
            id,
            dir: to,
            rows,
            manifest,
        });
    }
    let e = export::export(st, home, d, v, "jsonl")?;
    let jsonl = export::exporter("jsonl")
        .ok_or_else(|| PyError::new("ValueError", "there's no JSON Lines exporter"))?;
    let mut rows = Vec::new();
    for f in &e.files {
        rows.extend(
            jsonl
                .read(&e.dir.join(&f.name))
                .map_err(|m| PyError::new("ValueError", m))?,
        );
    }
    let (kept, leaked) = carve(&rows, o);
    if kept.is_empty() {
        return Err(PyError::new(
            "ValueError",
            format!(
                "version {} of '{}' has no {} rows to hold out{}: split it again with some rows in {}",
                v.version,
                d.title,
                o.split,
                if leaked > 0 {
                    format!(" ({leaked} were left out: their questions are in train too)")
                } else {
                    String::new()
                },
                o.split
            ),
        ));
    }
    let mut text = String::new();
    for r in &kept {
        text.push_str(&r.to_string());
        text.push('\n');
    }
    let manifest = json!({
        "format": "fusion-eval-set/1", "dataset": d.slug, "title": d.title, "version": v.version,
        "version_digest": digest, "split": o.split, "seed": o.seed, "size": o.size, "rows": kept.len(),
        "left_out": {"in_train": leaked}, "digest": sha(&text),
    });
    std::fs::create_dir_all(&to)
        .map_err(|e| PyError::new("OSError", format!("can't make {}: {e}", to.display())))?;
    for (name, body) in [
        ("set.jsonl", text),
        (
            "manifest.json",
            serde_json::to_string_pretty(&manifest).unwrap_or_default(),
        ),
    ] {
        let part = to.join(format!("{name}.part"));
        fusion_crypt::door::put(&part, body)
            .and_then(|()| std::fs::rename(&part, to.join(name)))
            .map_err(|e| PyError::new("OSError", format!("can't write {name}: {e}")))?;
    }
    Ok(EvalSet {
        id,
        dir: to,
        rows: kept.len(),
        manifest,
    })
}

/// The newest frozen version of a dataset.
pub fn latest_frozen(st: &Store, d: &Dataset) -> Result<Option<Version>> {
    Ok(crate::store::versions(st, d.id)?
        .into_iter()
        .filter(Version::frozen)
        .max_by_key(|v| v.version))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: &str, split: &str, input: &str) -> Value {
        json!({"id": id, "split": split, "input": input, "output": "an answer", "kind": "qa"})
    }

    #[test]
    fn held_out_rows_only_none_that_leak_and_a_fixed_pick() {
        let rows = vec![
            row("a", "train", "How do I restart nginx?"),
            row("b", "test", "how do I   RESTART nginx?"),
            row("c", "test", "What port does it use?"),
            row("d", "test", "Where are the logs?"),
            row("e", "validation", "Which user runs it?"),
            json!({"id": "f", "split": "test", "input": "no answer", "output": ""}),
        ];
        let o = Options::default();
        let (kept, leaked) = carve(&rows, &o);
        assert_eq!(leaked, 1);
        let ids: Vec<&str> = kept.iter().map(|r| r["id"].as_str().unwrap()).collect();
        assert_eq!(ids, ["c", "d"]);
        let (small, _) = carve(
            &rows,
            &Options {
                size: 1,
                ..o.clone()
            },
        );
        let (again, _) = carve(
            &rows,
            &Options {
                size: 1,
                ..o.clone()
            },
        );
        assert_eq!(small, again);
        assert_eq!(small.len(), 1);
        let (val, _) = carve(
            &rows,
            &Options {
                split: "validation".into(),
                ..o
            },
        );
        assert_eq!(val[0]["id"], "e");
    }
}
