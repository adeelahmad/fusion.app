//! Exports of frozen versions (ADR-028; plan §4): a registry of formats ([`Exporter`]): JSON Lines, and Parquet
//! ([`crate::parquet_file`]), the files Hugging Face, pandas and DuckDB open. What's around a format (frozen only, one file per split,
//! written under another name and renamed into place, read back and checked against the version's digest, recorded in
//! `dataset_exports`) is [`export`]'s and stays the same.
//!
//! Files go to `<home>/datasets/<slug>/v<N>/`: `<split>.<ext>` per split with rows, and `manifest.json` (the
//! dataset, the version, its digest, each file's rows, bytes and SHA-256). Rows are in digest order (the same version
//! always gives the same bytes). Each row is `{id, split, kind, input, output, data, pii, source}`: `id` is the row's
//! digest, `source` where it came from (a recording by its id and times, the steps and models): never a name or a
//! path. The folder is made again, not backed up (as the derived store). A row with a picture (`data.image`, a screen
//! dataset's frame: `images/<sha256>.<ext>`) has it copied from the derived store into `images/`, listed in the
//! manifest's `images` with its size and SHA-256 (ADR-052).

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use fusion_catalogue::Store;
use fusion_config::{PyError, Result};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::keys::hex;
use crate::rows::{Row, SPLITS, version_digest};
use crate::sql::{f, get_json, get_s, i, in_txn, j, now, obj, t};
use crate::store::{Dataset, Version, kept_rows};

/// A format a frozen version can be written in.
pub trait Exporter: Send + Sync {
    /// Its word in the API and in `dataset_exports.format`: `jsonl`.
    fn format(&self) -> &'static str;
    fn title(&self) -> &'static str;
    /// Its files' extension.
    fn extension(&self) -> &'static str;
    /// One split's rows (each an export row object) written out. `dir`: the export's folder, with the rows' pictures
    /// already in its `images/`.
    fn write(
        &self,
        rows: &[Value],
        dir: &Path,
        out: &mut (dyn Write + Send),
    ) -> std::result::Result<(), String>;
    /// A file it wrote, read back into the same row objects.
    fn read(&self, path: &Path) -> std::result::Result<Vec<Value>, String>;
}

/// JSON Lines: one row object per line, UTF-8, `\n` after each.
pub struct Jsonl;

impl Exporter for Jsonl {
    fn format(&self) -> &'static str {
        "jsonl"
    }

    fn title(&self) -> &'static str {
        "JSON Lines"
    }

    fn extension(&self) -> &'static str {
        "jsonl"
    }

    fn write(
        &self,
        rows: &[Value],
        _dir: &Path,
        out: &mut (dyn Write + Send),
    ) -> std::result::Result<(), String> {
        for r in rows {
            let line = serde_json::to_string(r).map_err(|e| e.to_string())?;
            out.write_all(line.as_bytes())
                .and_then(|()| out.write_all(b"\n"))
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    fn read(&self, path: &Path) -> std::result::Result<Vec<Value>, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("can't read {}: {e}", path.display()))?;
        text.lines()
            .enumerate()
            .filter(|(_, l)| !l.trim().is_empty())
            .map(|(n, l)| {
                serde_json::from_str(l)
                    .map_err(|e| format!("{} line {}: {e}", path.display(), n + 1))
            })
            .collect()
    }
}

static JSONL: Jsonl = Jsonl;
static PARQUET: crate::parquet_file::Parquet = crate::parquet_file::Parquet;

/// The formats there are.
pub fn exporters() -> Vec<&'static dyn Exporter> {
    vec![&JSONL, &PARQUET]
}

pub fn exporter(format: &str) -> Option<&'static dyn Exporter> {
    exporters().into_iter().find(|e| e.format() == format)
}

/// One file of an export.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FileInfo {
    pub split: String,
    pub name: String,
    pub rows: usize,
    pub bytes: u64,
    pub sha256: String,
}

/// An export, as recorded.
#[derive(Clone, Debug, PartialEq)]
pub struct Exported {
    pub id: i64,
    pub format: String,
    pub dir: PathBuf,
    pub files: Vec<FileInfo>,
    pub digest: String,
    /// It was there already (made before, its files as they were written).
    pub already: bool,
}

impl Exported {
    pub fn to_json(&self) -> Value {
        json!({"id": self.id, "format": self.format, "dir": self.dir.to_string_lossy(), "files": self.files,
               "digest": self.digest, "already": self.already})
    }
}

/// Exports are written one at a time in this process (a flow's items ask for the same one at once).
static WRITING: Mutex<()> = Mutex::new(());

/// Where a version's exports go.
pub fn dir_for(home: &Path, slug: &str, version: i64) -> PathBuf {
    home.join("datasets").join(slug).join(format!("v{version}"))
}

fn sha256_file(p: &Path) -> std::result::Result<(String, u64), String> {
    let bytes = std::fs::read(p).map_err(|e| format!("can't read {}: {e}", p.display()))?;
    Ok((hex(&Sha256::digest(&bytes)), bytes.len() as u64))
}

/// A file written under another name in its folder, flushed to disk, then renamed into place.
fn write_atomically(
    dir: &Path,
    name: &str,
    fill: impl FnOnce(&mut (dyn Write + Send)) -> std::result::Result<(), String>,
) -> std::result::Result<(), String> {
    let tmp = dir.join(format!(
        ".{name}.{}-{:08x}.tmp",
        std::process::id(),
        fastrand::u32(..)
    ));
    let done = (|| {
        let file = std::fs::File::create(&tmp)
            .map_err(|e| format!("can't write {}: {e}", tmp.display()))?;
        let mut w = std::io::BufWriter::new(file);
        fill(&mut w)?;
        let file = w
            .into_inner()
            .map_err(|e| format!("can't write {}: {e}", tmp.display()))?;
        file.sync_all()
            .map_err(|e| format!("can't write {}: {e}", tmp.display()))?;
        std::fs::rename(&tmp, dir.join(name)).map_err(|e| format!("can't put {name} in place: {e}"))
    })();
    if done.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    done
}

/// An export row from a kept member (`store::kept_rows`).
fn export_row(m: &Value) -> Value {
    let s = &m["source"];
    let mut source = Map::new();
    for k in [
        "recording",
        "media",
        "resource",
        "idx0",
        "idx1",
        "t0",
        "t1",
        "steps",
        "models",
    ] {
        if let Some(v) = s.get(k).filter(|v| !v.is_null()) {
            source.insert(k.into(), v.clone());
        }
    }
    json!({
        "id": m["digest"], "split": m["split"], "kind": m["kind"], "input": m["input"], "output": m["output"],
        "data": m["data"], "pii": m["pii"], "source": [Value::Object(source)],
    })
}

/// A row's picture (`data.image`): `images/<64 hex>.<jpg|png|webp>`, nothing else (a row can't name a path).
pub fn image_of(row: &Value) -> Option<&str> {
    let name = row.get("data")?.get("image")?.as_str()?;
    let rest = name.strip_prefix("images/")?;
    let (hexed, ext) = rest.split_once('.')?;
    let ok = hexed.len() == 64
        && hexed
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        && matches!(ext, "jpg" | "png" | "webp");
    ok.then_some(name)
}

/// The pictures the rows name, copied from the derived store (found by their SHA-256 among the derivatives) into the
/// export's folder under their names, each checked after the copy; one already there with the right content is kept.
fn copy_images(
    st: &Store,
    home: &Path,
    dir: &Path,
    rows: &[Value],
) -> std::result::Result<Vec<Value>, String> {
    let mut names: Vec<&str> = rows.iter().filter_map(image_of).collect();
    names.sort_unstable();
    names.dedup();
    if names.is_empty() {
        return Ok(Vec::new());
    }
    let store = fusion_resources::DerivedStore::for_home(home, &fusion_config::Env::process());
    std::fs::create_dir_all(dir.join("images"))
        .map_err(|e| format!("can't make the images folder: {e}"))?;
    let mut out = Vec::new();
    for name in names {
        let sha =
            &name["images/".len()..name.len() - name.rsplit('.').next().map_or(0, |e| e.len() + 1)];
        let dest = dir.join(name);
        let here = sha256_file(&dest).ok().filter(|(s, _)| s == sha);
        let bytes = match here {
            Some((_, bytes)) => bytes,
            None => {
                let row = st
                    .with(|db| {
                        obj(
                            db,
                            "SELECT file FROM derivatives WHERE digest = ? AND file IS NOT NULL ORDER BY id DESC LIMIT 1",
                            &[t(sha)],
                        )
                    })
                    .map_err(|e| format!("can't look up the picture {name}: {}", e.message))?;
                let file = row.map(|r| get_s(&r, "file")).unwrap_or_default();
                let from = store
                    .path_of(&file)
                    .map_err(|_| format!("the picture {name} is gone (its video's keyframes were removed); make the version again"))?;
                let tmp = dest.with_extension("partial");
                fusion_crypt::door::open(&from)
                    .and_then(|mut c| std::io::copy(&mut c, &mut std::fs::File::create(&tmp)?))
                    .map_err(|e| format!("can't copy the picture {name}: {e}"))?;
                let (got, bytes) = sha256_file(&tmp)?;
                if got != sha {
                    let _ = std::fs::remove_file(&tmp);
                    return Err(format!(
                        "the picture {name} changed since it was kept; make the version again"
                    ));
                }
                std::fs::rename(&tmp, &dest)
                    .map_err(|e| format!("can't put {name} in place: {e}"))?;
                bytes
            }
        };
        out.push(json!({"name": name, "bytes": bytes, "sha256": sha}));
    }
    Ok(out)
}

/// What reading an export back found wrong (empty: nothing).
pub fn check_files(
    ex: &dyn Exporter,
    dir: &Path,
    files: &[FileInfo],
    want_digest: &str,
) -> std::result::Result<(), String> {
    let mut kept = Vec::new();
    for fi in files {
        let p = dir.join(&fi.name);
        let (sha, bytes) = sha256_file(&p)?;
        if sha != fi.sha256 || bytes != fi.bytes {
            return Err(format!(
                "{} isn't as it was written (its SHA-256 or size changed)",
                fi.name
            ));
        }
        let rows = ex.read(&p)?;
        if rows.len() != fi.rows {
            return Err(format!(
                "{} has {} rows, not {}",
                fi.name,
                rows.len(),
                fi.rows
            ));
        }
        for (n, r) in rows.iter().enumerate() {
            let row = Row::from_value(r).map_err(|e| format!("{} row {}: {e}", fi.name, n + 1))?;
            let id = r.get("id").and_then(Value::as_str).unwrap_or("");
            if row.digest() != id {
                return Err(format!(
                    "{} row {}: its content doesn't give its id",
                    fi.name,
                    n + 1
                ));
            }
            if r.get("split").and_then(Value::as_str) != Some(fi.split.as_str()) {
                return Err(format!(
                    "{} row {}: it's not in the file's split",
                    fi.name,
                    n + 1
                ));
            }
            kept.push((id.to_string(), fi.split.clone()));
        }
    }
    let got = version_digest(&kept);
    if got != want_digest {
        return Err(format!(
            "the files' rows give the digest {got}, not the version's {want_digest}"
        ));
    }
    Ok(())
}

/// The newest finished export of a version in a format, when its files are there as written.
pub fn existing(
    st: &Store,
    home: &Path,
    d: &Dataset,
    v: &Version,
    format: &str,
) -> Result<Option<Exported>> {
    let Some(ex) = exporter(format) else {
        return Ok(None);
    };
    let row = st.with(|db| {
        obj(
            db,
            "SELECT id, target, files FROM dataset_exports WHERE version_id = ? AND format = ? AND state = 'done' \
             ORDER BY id DESC LIMIT 1",
            &[i(v.id), t(format)],
        )
    })?;
    let Some(row) = row else { return Ok(None) };
    let dir = PathBuf::from(get_s(&row, "target"));
    let files: Vec<FileInfo> =
        serde_json::from_value(get_json(&row, "files", json!([]))).unwrap_or_default();
    let digest = v.digest.clone().unwrap_or_default();
    if dir != dir_for(home, &d.slug, v.version) || check_files(ex, &dir, &files, &digest).is_err() {
        return Ok(None);
    }
    Ok(Some(Exported {
        id: row.get("id").and_then(Value::as_i64).unwrap_or(0),
        format: format.to_string(),
        dir,
        files,
        digest,
        already: true,
    }))
}

/// A frozen version written in `format`: one file per split and the manifest, each written in full and renamed into
/// place, read back and checked (every row's content gives its id, every file's split, the rows' digest is the
/// version's); recorded in `dataset_exports` (a failure too, with why, the files it wrote removed). An export already
/// made whose files are as written is answered again.
pub fn export(st: &Store, home: &Path, d: &Dataset, v: &Version, format: &str) -> Result<Exported> {
    let Some(ex) = exporter(format) else {
        let known: Vec<&str> = exporters().iter().map(|e| e.format()).collect();
        return Err(PyError::new(
            "ValueError",
            format!(
                "there's no {format:?} export (there's {})",
                known.join(", ")
            ),
        ));
    };
    if !v.frozen() {
        return Err(PyError::new(
            "PermissionError",
            format!(
                "version {} isn't frozen: only a frozen version can be exported (freeze it first)",
                v.version
            ),
        ));
    }
    let _one = WRITING.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(e) = existing(st, home, d, v, format)? {
        return Ok(e);
    }
    let digest = v.digest.clone().unwrap_or_default();
    let dir = dir_for(home, &d.slug, v.version);
    let rows: Vec<Value> = kept_rows(st, v.id)?.iter().map(export_row).collect();
    // a row made before its number was hidden (ADR-148): the version can't change, so it isn't written out
    let shows = rows
        .iter()
        .filter(|r| fusion_config::screen::holds(&r.to_string()))
        .count();
    if shows > 0 {
        return Err(PyError::new(
            "PermissionError",
            format!(
                "{shows} example(s) hold a number you keep hidden on a document: edit them in a new version, or stop \
                 hiding it on the document"
            ),
        ));
    }
    let mut splits: Vec<String> = SPLITS.iter().map(|s| s.to_string()).collect();
    for r in &rows {
        let s = r["split"].as_str().unwrap_or("train").to_string();
        if !splits.contains(&s) {
            splits.push(s);
        }
    }
    let written = (|| -> std::result::Result<Vec<FileInfo>, String> {
        std::fs::create_dir_all(&dir).map_err(|e| format!("can't make {}: {e}", dir.display()))?;
        let images = copy_images(st, home, &dir, &rows)?;
        let mut files = Vec::new();
        for s in &splits {
            let mine: Vec<Value> = rows
                .iter()
                .filter(|r| r["split"] == json!(s))
                .cloned()
                .collect();
            if mine.is_empty() {
                continue;
            }
            let name = format!("{s}.{}", ex.extension());
            write_atomically(&dir, &name, |w| ex.write(&mine, &dir, w))?;
            let (sha256, bytes) = sha256_file(&dir.join(&name))?;
            files.push(FileInfo {
                split: s.clone(),
                name,
                rows: mine.len(),
                bytes,
                sha256,
            });
        }
        let manifest = json!({
            "format": "fusion-dataset-export/1", "export": ex.format(), "dataset": d.slug, "title": d.title,
            "version": v.version, "digest": digest, "rows": rows.len(), "files": files, "images": images,
            "row": "{id, split, kind, input, output, data, pii, source}; id is the SHA-256 of the canonical row \
                    {kind, input, output, data, pii}",
        });
        write_atomically(&dir, "manifest.json", |w| {
            let text = serde_json::to_string_pretty(&manifest).map_err(|e| e.to_string())?;
            w.write_all(text.as_bytes()).map_err(|e| e.to_string())
        })?;
        check_files(ex, &dir, &files, &digest)?;
        Ok(files)
    })();
    match written {
        Ok(files) => {
            let id = in_txn(st, |db| {
                Ok(db
                    .execute(
                        "INSERT INTO dataset_exports(version_id, format, target, files, state, at) VALUES (?, ?, ?, ?, 'done', ?)",
                        &[i(v.id), t(ex.format()), t(&dir.to_string_lossy()), j(&json!(files)), f(now())],
                    )?
                    .lastrowid)
            })?;
            Ok(Exported {
                id,
                format: ex.format().to_string(),
                dir,
                files,
                digest,
                already: false,
            })
        }
        Err(why) => {
            for s in &splits {
                let _ = std::fs::remove_file(dir.join(format!("{s}.{}", ex.extension())));
            }
            let _ = in_txn(st, |db| {
                db.execute(
                    "INSERT INTO dataset_exports(version_id, format, target, state, error, at) VALUES (?, ?, ?, 'failed', ?, ?)",
                    &[i(v.id), t(ex.format()), t(&dir.to_string_lossy()), t(&why), f(now())],
                )?;
                Ok(())
            });
            Err(PyError::new(
                "OSError",
                format!(
                    "the {} export of version {} failed: {why}",
                    ex.title(),
                    v.version
                ),
            ))
        }
    }
}

/// A version's exports, newest first.
pub fn list(st: &Store, version_id: i64) -> Result<Vec<Value>> {
    st.with(|db| {
        Ok(crate::sql::objs(
            db,
            "SELECT id, format, target, files, state, error, at FROM dataset_exports WHERE version_id = ? ORDER BY id DESC",
            &[i(version_id)],
        )?
        .into_iter()
        .map(|o| {
            json!({"id": o.get("id"), "format": get_s(&o, "format"), "dir": get_s(&o, "target"),
                   "files": get_json(&o, "files", json!([])), "state": get_s(&o, "state"),
                   "error": o.get("error").cloned().unwrap_or(Value::Null), "at": o.get("at")})
        })
        .collect())
    })
}
