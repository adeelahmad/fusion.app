//! A dataset published to the Hugging Face Hub: a finished version as Parquet (a file per split, pictures inside),
//! with a card saying what it is, how many rows, and what was masked. Private unless the person says otherwise. Only
//! that version's rows go: they are the person's own text, so nothing here runs by itself.

use std::path::Path;

use fusion_catalogue::Store;
use fusion_config::{PyError, Result};
use fusion_datasets::export::{self, Exported};
use fusion_datasets::store::{Dataset, Version, kept_rows};
use serde_json::{Value, json};

use crate::hub::{Hub, Repo, check_repo, setup};

/// What one press sends at most: each file is held in memory while it goes.
const MOST: u64 = 4 << 30;

fn text<'a>(d: &'a Dataset, k: &str) -> &'a str {
    d.row
        .get(k)
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("")
}

/// The Hub's words for how many rows.
fn size(n: usize) -> &'static str {
    match n {
        0..1_000 => "n<1K",
        1_000..10_000 => "1K<n<10K",
        10_000..100_000 => "10K<n<100K",
        100_000..1_000_000 => "100K<n<1M",
        _ => "1M<n<10M",
    }
}

/// The license as the Hub's cards name it (`mit`, `cc-by-4.0`); None when it isn't such a name.
fn license(d: &Dataset) -> Option<String> {
    let l = text(d, "license").to_ascii_lowercase();
    (!l.is_empty()
        && l.len() <= 40
        && l.chars()
            .all(|c| c.is_ascii_alphanumeric() || "-.".contains(c)))
    .then_some(l)
}

/// What the rows are, counted: by kind, masked, with a picture.
#[derive(Debug, Default, PartialEq)]
pub struct About {
    pub kinds: Vec<(String, usize)>,
    pub masked: usize,
    pub pictures: usize,
}

pub fn about(rows: &[Value]) -> About {
    let mut a = About::default();
    for r in rows {
        let kind = r["kind"].as_str().unwrap_or("pair");
        match a.kinds.iter_mut().find(|(k, _)| k == kind) {
            Some((_, n)) => *n += 1,
            None => a.kinds.push((kind.to_string(), 1)),
        }
        a.masked += usize::from(r["pii"].as_array().is_some_and(|p| !p.is_empty()));
        a.pictures += usize::from(export::image_of(r).is_some());
    }
    a.kinds.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    a
}

/// The dataset card (`README.md`). Its head is what the Hub reads: which file is which split.
pub fn card(d: &Dataset, v: &Version, e: &Exported, a: &About) -> String {
    let rows: usize = e.files.iter().map(|f| f.rows).sum();
    let mut out = format!("---\npretty_name: {}\n", json!(d.title));
    if let Some(l) = license(d) {
        out.push_str(&format!("license: {l}\n"));
    }
    out.push_str(&format!(
        "size_categories:\n- {}\ntags:\n- fusion\n",
        size(rows)
    ));
    out.push_str("configs:\n- config_name: default\n  data_files:\n");
    for f in &e.files {
        out.push_str(&format!(
            "  - split: {}\n    path: data/{}\n",
            f.split, f.name
        ));
    }
    out.push_str(&format!("---\n\n# {}\n\n", d.title));
    let words = text(d, "description");
    if !words.is_empty() {
        out.push_str(&format!("{words}\n\n"));
    }
    out.push_str(&format!(
        "Version {}, {rows} rows, made with Fusion.\n\n| Part | Rows |\n|---|---|\n",
        v.version
    ));
    for f in &e.files {
        out.push_str(&format!("| {} | {} |\n", f.split, f.rows));
    }
    out.push_str("\n## Columns\n\n| Column | What it holds |\n|---|---|\n");
    out.push_str("| `input` | What is asked or given |\n| `output` | The answer wanted |\n");
    out.push_str("| `kind` | What sort of row it is |\n| `split` | Which part it belongs to |\n");
    if a.pictures > 0 {
        out.push_str("| `image` | The picture, for rows that have one |\n");
    }
    out.push_str("| `data` | Anything else about the row, as JSON |\n");
    out.push_str(
        "| `pii` | What was masked in the row and where, as JSON (never what was there) |\n",
    );
    out.push_str("| `source` | Which steps and models made it, as JSON |\n| `id` | SHA-256 of the row's content |\n");
    out.push_str("\n## What's in it\n\n");
    for (k, n) in &a.kinds {
        out.push_str(&format!("- `{k}`: {n}\n"));
    }
    out.push_str(&match a.masked {
        0 => "\nNo row has anything masked.\n".to_string(),
        1 => "\n1 row has personal details masked.\n".to_string(),
        n => format!("\n{n} rows have personal details masked.\n"),
    });
    out.push_str(&format!(
        "\nDigest of its rows: `{}`. The same rows in the same parts always give the same digest.\n",
        e.digest
    ));
    out.push_str("\n## Use\n\n```python\nfrom datasets import load_dataset\nds = load_dataset(\"owner/name\")\n```\n");
    out
}

/// The card as it would go up, and what goes with it, without sending anything.
pub fn preview(st: &Store, home: &Path, d: &Dataset, v: &Version, repo: &str) -> Result<Value> {
    let e = export::export(st, home, d, v, "parquet")?;
    let a = about(&kept_rows(st, v.id)?);
    Ok(json!({
        "card": card(d, v, &e, &a).replace("owner/name", repo), "files": e.files,
        "rows": e.files.iter().map(|f| f.rows).sum::<usize>(), "masked": a.masked, "pictures": a.pictures,
    }))
}

/// Version `v` published to `repo`: its address and the commit.
pub fn publish(
    st: &Store,
    home: &Path,
    d: &Dataset,
    v: &Version,
    repo: &str,
    private: bool,
) -> Result<(String, String)> {
    check_repo(repo)?;
    let hub = Hub::new(&setup(home))?;
    let e = export::export(st, home, d, v, "parquet")?;
    let bytes: u64 = e.files.iter().map(|f| f.bytes).sum();
    if bytes > MOST {
        return Err(PyError::new(
            "ValueError",
            format!(
                "this version is {} GB as Parquet, more than the 4 GB sent in one go. Its files are in {}: upload them with Hugging Face's own tool",
                bytes >> 30,
                e.dir.display()
            ),
        ));
    }
    let a = about(&kept_rows(st, v.id)?);
    let mut files = Vec::new();
    for f in &e.files {
        let p = e.dir.join(&f.name);
        let b = fusion_crypt::door::read(&p)
            .map_err(|x| fusion_config::path::os_error(&x, &p.to_string_lossy()))?;
        files.push((format!("data/{}", f.name), b));
    }
    files.push((
        "README.md".into(),
        card(d, v, &e, &a).replace("owner/name", repo).into_bytes(),
    ));
    hub.create(Repo::Dataset, repo, private)?;
    let commit = hub.commit(
        Repo::Dataset,
        repo,
        &files,
        &format!("Version {} from Fusion", v.version),
    )?;
    Ok((hub.url(Repo::Dataset, repo), commit))
}
