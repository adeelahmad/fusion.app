//! An adapter on disk, and search by meaning switched to it (ADR-034).
//!
//! - `<home>/tune/adapters/<name>/adapter.safetensors`: one tensor, `weight`, float32 `[dim, dim]`, `y = W x` (the
//!   layout of a bias-free linear layer, so a sentence-transformers `Dense` module reads it as it is);
//!   `adapter.json`: `{format: "fusion-embed-adapter/1", name, base, dim, created, answers, report}`.
//! - `<home>/tune/active.json`: `{base, adapter}`, the adapter in use for that base model. Written under another name
//!   and renamed; gone when the model as it is is in use.
//!
//! Switching to an adapter copies the index's vectors of the base model through it under the adapted model id
//! (`<base>+<name>`), with the catalogue's `rag_index` rows, so search works at once and nothing is embedded again;
//! switching back removes those copies. The base model's own vectors are never touched.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::SystemTime;

use candle_core::{DType, Device, Tensor};
use fusion_catalogue::Store;
use fusion_config::{PyError, Result};
use fusion_reads::rag::{self, Adapter};
use pycompat::Py;
use serde_json::{Value, json};

use crate::store::{lookup_error, value_error};

pub const FORMAT: &str = "fusion-embed-adapter/1";

fn os(e: &std::io::Error, p: &Path) -> PyError {
    fusion_config::path::os_error(e, &p.to_string_lossy())
}

pub fn dir(home: &Path) -> PathBuf {
    home.join("tune")
}

pub fn folder(home: &Path, name: &str) -> PathBuf {
    dir(home).join("adapters").join(name)
}

fn active_path(home: &Path) -> PathBuf {
    dir(home).join("active.json")
}

/// Bytes written under another name and renamed into place.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d).map_err(|e| os(&e, d))?;
    }
    let tmp = path.with_extension(format!("part-{}", std::process::id()));
    fusion_crypt::door::put(&tmp, bytes).map_err(|e| os(&e, &tmp))?;
    std::fs::rename(&tmp, path).map_err(|e| os(&e, path))
}

/// The adapter's files written: the weights and the description.
pub fn save(
    home: &Path,
    name: &str,
    base: &str,
    dim: usize,
    weight: &[f32],
    about: &Value,
) -> Result<PathBuf> {
    let f = folder(home, name);
    std::fs::create_dir_all(&f).map_err(|e| os(&e, &f))?;
    let t = Tensor::from_vec(weight.to_vec(), (dim, dim), &Device::Cpu)
        .map_err(|e| value_error(format!("the adapter: {e}")))?;
    let tmp = f.join(format!("adapter.part-{}.safetensors", std::process::id()));
    let mut m = HashMap::new();
    m.insert("weight".to_string(), t);
    candle_core::safetensors::save(&m, &tmp)
        .map_err(|e| PyError::new("OSError", format!("the adapter couldn't be saved: {e}")))?;
    fusion_crypt::door::keep(&tmp).map_err(|e| os(&e, &tmp))?;
    let file = f.join("adapter.safetensors");
    std::fs::rename(&tmp, &file).map_err(|e| os(&e, &file))?;
    let mut desc = json!({"format": FORMAT, "name": name, "base": base, "dim": dim, "created": crate::store::now()});
    if let (Some(d), Some(extra)) = (desc.as_object_mut(), about.as_object()) {
        for (k, v) in extra {
            d.insert(k.clone(), v.clone());
        }
    }
    write_atomic(
        &f.join("adapter.json"),
        serde_json::to_string_pretty(&desc)
            .unwrap_or_default()
            .as_bytes(),
    )?;
    Ok(f)
}

/// An adapter's weights read back.
pub fn load(home: &Path, name: &str) -> Result<Adapter> {
    let file = folder(home, name).join("adapter.safetensors");
    let cant = |e: String| {
        lookup_error(format!(
            "the adapter {name} couldn't be read ({}): {e}",
            file.display()
        ))
    };
    let b = fusion_crypt::door::read(&file).map_err(|e| cant(e.to_string()))?;
    let m =
        candle_core::safetensors::load_buffer(&b, &Device::Cpu).map_err(|e| cant(e.to_string()))?;
    let w = m
        .get("weight")
        .ok_or_else(|| value_error(format!("the adapter {name} has no weight")))?;
    let (r, c) = w
        .dims2()
        .map_err(|e| value_error(format!("the adapter {name}: {e}")))?;
    if r != c {
        return Err(value_error(format!("the adapter {name} isn't square")));
    }
    let weight = w
        .to_dtype(DType::F32)
        .and_then(|w| w.flatten_all())
        .and_then(|w| w.to_vec1::<f32>())
        .map_err(|e| value_error(format!("the adapter {name}: {e}")))?;
    Ok(Adapter {
        name: name.to_string(),
        dim: r,
        weight,
    })
}

/// What `active.json` says: (base, adapter).
pub fn active(home: &Path) -> Option<(String, String)> {
    let text = fusion_crypt::door::read_to_string(active_path(home)).ok()?;
    let v: Value = serde_json::from_str(&text).ok()?;
    Some((
        v.get("base")?.as_str()?.to_string(),
        v.get("adapter")?.as_str()?.to_string(),
    ))
}

type Cached = (PathBuf, SystemTime, Option<(String, Arc<Adapter>)>);

static CACHE: Mutex<Option<Cached>> = Mutex::new(None);

/// rag's hook ([`crate::register`]): the adapter in use in `home` for `base`, read again only when `active.json`
/// changes.
pub fn active_for(home: &Path, base: &str) -> Option<Arc<Adapter>> {
    let p = active_path(home);
    let stamp = std::fs::metadata(&p).and_then(|m| m.modified()).ok()?;
    let mut c = CACHE.lock().unwrap_or_else(PoisonError::into_inner);
    let got = match c.as_ref() {
        Some((cp, cs, got)) if *cp == p && *cs == stamp => got.clone(),
        _ => {
            let got = active(home).and_then(|(b, name)| match load(home, &name) {
                Ok(a) => Some((b, Arc::new(a))),
                Err(e) => {
                    log::warn!("the adapter in use can't be read: {}", e.message);
                    None
                }
            });
            *c = Some((p, stamp, got.clone()));
            got
        }
    };
    got.filter(|(b, _)| b == base).map(|(_, a)| a)
}

fn sql(e: &rusqlite::Error) -> PyError {
    PyError::new("sqlite3.OperationalError", e.to_string())
}

/// Removes every copy of the index made through an adapter of `base` (vectors and `rag_index` rows).
fn drop_adapted(st: &Store, home: &Path, base: &str) -> Result<()> {
    let pattern = format!("{}+%", base.replace('%', "\\%").replace('_', "\\_"));
    let p = rag::vectors_path(home);
    if p.is_file() {
        let con = fusion_db::open(&p).map_err(|e| sql(&e))?;
        con.busy_timeout(std::time::Duration::from_secs(30))
            .map_err(|e| sql(&e))?;
        con.execute(
            "DELETE FROM chunks WHERE model LIKE ? ESCAPE '\\'",
            rusqlite::params![pattern],
        )
        .map_err(|e| sql(&e))?;
    }
    rag::ensure_schema(st)?;
    crate::store::in_txn(st, |db| {
        db.execute(
            "DELETE FROM rag_index WHERE model LIKE ? ESCAPE '\\'",
            &[Py::Str(pattern.clone())],
        )?;
        Ok(())
    })
}

/// What switching did.
#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct Switched {
    pub adapter: Option<String>,
    pub model: String,
    pub passages: usize,
    pub recordings: usize,
}

/// Search by meaning switched to adapter `name` of `base` (None: back to the model as it is).
pub fn switch(st: &Store, home: &Path, base: &str, name: Option<&str>) -> Result<Switched> {
    let Some(name) = name else {
        drop_adapted(st, home, base)?;
        let p = active_path(home);
        if p.exists() {
            std::fs::remove_file(&p).map_err(|e| os(&e, &p))?;
        }
        return Ok(Switched {
            adapter: None,
            model: base.to_string(),
            ..Switched::default()
        });
    };
    let a = load(home, name)?;
    let about: Value = fusion_crypt::door::read_to_string(folder(home, name).join("adapter.json"))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or(Value::Null);
    if about.get("base").and_then(Value::as_str) != Some(base) {
        return Err(value_error(format!(
            "the adapter {name} was trained for {}, and search by meaning uses {base} now",
            about
                .get("base")
                .and_then(Value::as_str)
                .unwrap_or("another model")
        )));
    }
    drop_adapted(st, home, base)?;
    let model = rag::adapted_id(base, name);
    let mut passages = 0usize;
    let mut media: std::collections::HashSet<i64> = std::collections::HashSet::new();
    let p = rag::vectors_path(home);
    if p.is_file() {
        let mut con = fusion_db::open(&p).map_err(|e| sql(&e))?;
        con.busy_timeout(std::time::Duration::from_secs(30))
            .map_err(|e| sql(&e))?;
        let tx = con.transaction().map_err(|e| sql(&e))?;
        {
            let mut read = tx
                .prepare(
                    "SELECT media_id, t0, t1, first, last, speakers, text, vector FROM chunks WHERE model = ? ORDER BY rowid",
                )
                .map_err(|e| sql(&e))?;
            let mut put = tx
                .prepare(
                    "INSERT INTO chunks(model, media_id, t0, t1, first, last, speakers, text, vector) VALUES (?, ?, ?, ?, \
                     ?, ?, ?, ?, ?)",
                )
                .map_err(|e| sql(&e))?;
            let mut rows = read.query(rusqlite::params![base]).map_err(|e| sql(&e))?;
            while let Some(r) = rows.next().map_err(|e| sql(&e))? {
                let v: Vec<u8> = r.get(7).map_err(|e| sql(&e))?;
                let y = a.apply(&crate::store::unblob(&v)).ok_or_else(|| {
                    value_error(format!(
                        "the adapter {name} takes {} numbers and the index has vectors of {}",
                        a.dim,
                        v.len() / 4
                    ))
                })?;
                let m: i64 = r.get(0).map_err(|e| sql(&e))?;
                media.insert(m);
                put.execute(rusqlite::params![
                    model,
                    m,
                    r.get::<_, Option<f64>>(1).map_err(|e| sql(&e))?,
                    r.get::<_, Option<f64>>(2).map_err(|e| sql(&e))?,
                    r.get::<_, Option<i64>>(3).map_err(|e| sql(&e))?,
                    r.get::<_, Option<i64>>(4).map_err(|e| sql(&e))?,
                    r.get::<_, Option<String>>(5).map_err(|e| sql(&e))?,
                    r.get::<_, Option<String>>(6).map_err(|e| sql(&e))?,
                    crate::store::blob(&y),
                ])
                .map_err(|e| sql(&e))?;
                passages += 1;
            }
        }
        tx.commit().map_err(|e| sql(&e))?;
    }
    rag::ensure_schema(st)?;
    crate::store::in_txn(st, |db| {
        db.execute(
            "INSERT OR REPLACE INTO rag_index(media_id, model, digest, chunks, at) SELECT media_id, ?, digest, chunks, at \
             FROM rag_index WHERE model = ?",
            &[Py::Str(model.clone()), Py::Str(base.to_string())],
        )?;
        Ok(())
    })?;
    write_atomic(
        &active_path(home),
        json!({"base": base, "adapter": name})
            .to_string()
            .as_bytes(),
    )?;
    Ok(Switched {
        adapter: Some(name.to_string()),
        model,
        passages,
        recordings: media.len(),
    })
}
