//! How near a request's meaning is to each action's (ADR-154): Fusion's own embedding model (the one search by
//! meaning uses) reads what every action says it does and the ways people ask for it, once, and keeps the vectors in
//! `actions.vec` beside its models; a request is then compared with them in a few milliseconds.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use fusion_ml::textembed;
use sha2::{Digest, Sha256};

type Key = [u8; 16];
/// The actions' vectors, in [`fusion_actions::texts`]'s order.
static VECTORS: Mutex<Option<Vec<Vec<f32>>>> = Mutex::new(None);

fn key(text: &str) -> Key {
    let d = Sha256::digest(format!("{}\n{text}", textembed::GEMMA));
    let mut k = [0; 16];
    k.copy_from_slice(&d[..16]);
    k
}

/// `actions.vec`: for each text its key and vector, `16 + 4 * size` bytes each after the size. What doesn't read is
/// made again.
fn read(path: &Path) -> HashMap<Key, Vec<f32>> {
    let mut out = HashMap::new();
    let Ok(all) = std::fs::read(path) else {
        return out;
    };
    let Some((size, rest)) = all.split_first_chunk::<4>() else {
        return out;
    };
    let size = u32::from_le_bytes(*size) as usize;
    if size == 0 || size > 8192 {
        return out;
    }
    for row in rest.chunks_exact(16 + 4 * size) {
        let (k, v) = row.split_at(16);
        let mut key = [0; 16];
        key.copy_from_slice(k);
        let v = v
            .as_chunks::<4>()
            .0
            .iter()
            .map(|b| f32::from_le_bytes(*b))
            .collect();
        out.insert(key, v);
    }
    out
}

fn write(path: &Path, rows: &[(Key, Vec<f32>)]) {
    let size = rows.first().map_or(0, |r| r.1.len());
    let mut out = (size as u32).to_le_bytes().to_vec();
    for (k, v) in rows.iter().filter(|r| r.1.len() == size) {
        out.extend_from_slice(k);
        out.extend(v.iter().flat_map(|x| x.to_le_bytes()));
    }
    let part = path.with_extension("vec.part");
    // (not kept: they're made again the next time)
    let _ = std::fs::write(&part, out).and_then(|()| std::fs::rename(&part, path));
}

fn unit(mut v: Vec<f32>) -> Vec<f32> {
    let n = v.iter().map(|x| x * x).sum::<f32>().sqrt().max(1e-9);
    v.iter_mut().for_each(|x| *x /= n);
    v
}

fn embed(cache: &Path, prefix: &str, texts: &[String]) -> Option<Vec<Vec<f32>>> {
    let told: Vec<String> = texts.iter().map(|t| format!("{prefix}{t}")).collect();
    match textembed::fastembed(textembed::GEMMA, cache, &told)? {
        Ok(v) => Some(v.into_iter().map(unit).collect()),
        Err(e) => {
            eprintln!("fusion: actions are found by their words alone: {e}");
            None
        }
    }
}

fn vectors(cache: &Path) -> Option<Vec<Vec<f32>>> {
    let texts: Vec<String> = fusion_actions::texts().into_iter().map(|t| t.1).collect();
    let path = cache.join("actions.vec");
    let mut have = read(&path);
    let mut missing: Vec<String> = texts
        .iter()
        .filter(|t| !have.contains_key(&key(t)))
        .cloned()
        .collect();
    // (alike in length together: a batch is as slow as its longest)
    missing.sort_by_key(String::len);
    missing.dedup();
    if !missing.is_empty() {
        for some in missing.chunks(32) {
            for (t, v) in some.iter().zip(embed(cache, "title: none | text: ", some)?) {
                have.insert(key(t), v);
            }
        }
        let rows: Vec<(Key, Vec<f32>)> = texts
            .iter()
            .filter_map(|t| have.get(&key(t)).map(|v| (key(t), v.clone())))
            .collect();
        write(&path, &rows);
    }
    texts.iter().map(|t| have.get(&key(t)).cloned()).collect()
}

/// How near each request is to each of [`fusion_actions::texts`] (cosine), or None when the model can't be had.
/// `fetch`: download the model (314 MB) if it isn't here yet; else it's only used when it is.
pub fn near(cache: &Path, asked: &[String], fetch: bool) -> Option<Vec<Vec<f32>>> {
    if !fetch && !textembed::is_downloaded(textembed::GEMMA, cache) {
        return None;
    }
    let mut out = Vec::new();
    for some in asked.chunks(32) {
        out.extend(embed(cache, "task: search result | query: ", some)?);
    }
    let mut held = VECTORS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if held.is_none() {
        *held = vectors(cache);
    }
    let all = held.as_ref()?;
    Some(
        out.iter()
            .map(|q| {
                all.iter()
                    .map(|v| v.iter().zip(q).map(|(a, b)| a * b).sum())
                    .collect()
            })
            .collect(),
    )
}

/// Whether the actions' vectors are being made now.
static MAKING: AtomicBool = AtomicBool::new(false);

/// [`near`] for a person who waits: when the actions haven't been read yet (or the model isn't here), that goes on by
/// itself and after `most` this gives None, so the request is answered by its words meanwhile.
pub fn near_soon(
    cache: &Path,
    asked: &[String],
    fetch: bool,
    most: Duration,
) -> Option<Vec<Vec<f32>>> {
    if !fetch && !textembed::is_downloaded(textembed::GEMMA, cache) {
        return None;
    }
    let ready = || {
        VECTORS
            .try_lock()
            .is_ok_and(|v| v.as_ref().is_some_and(|v| !v.is_empty()))
    };
    if !ready() {
        if !MAKING.swap(true, Ordering::SeqCst) {
            let cache = cache.to_path_buf();
            std::thread::spawn(move || {
                let _ = textembed::hurried(|| near(&cache, &["a request".to_string()], true));
                MAKING.store(false, Ordering::SeqCst);
            });
        }
        let until = Instant::now() + most;
        while MAKING.load(Ordering::SeqCst) {
            if Instant::now() >= until {
                return None;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        if !ready() {
            return None;
        }
    }
    textembed::hurried(|| near(cache, asked, fetch))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vectors_are_kept_and_read_back() {
        let dir = std::env::temp_dir().join(format!("fusion-actions-vec-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("actions.vec");
        let rows = vec![(key("a"), vec![0.6, 0.8]), (key("b"), vec![1.0, 0.0])];
        write(&path, &rows);
        let back = read(&path);
        assert_eq!(back.get(&key("a")), Some(&vec![0.6, 0.8]));
        assert_eq!(back.len(), 2);
        // a file cut short gives what's whole in it
        let all = std::fs::read(&path).unwrap();
        std::fs::write(&path, &all[..all.len() - 3]).unwrap();
        assert_eq!(read(&path).len(), 1);
        assert!(read(&dir.join("none")).is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
