//! The tests: the math on invented vectors (math), and the whole loop in a copy of the fixture's catalogue with an
//! invented embedding model (flow).

mod chat;
mod flow;
mod hub;
mod labelstudio;
mod learn;
mod math;
mod night;
mod prefer;
mod same;
mod sets;
mod speech;
mod teacher;
mod topicdata;
mod trial_local;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, Once, PoisonError};

use fusion_config::{PyError, Result};
use fusion_reads::api::{Api, Reply, Request};

/// Held by a test that gives Ask's loop a teacher, or runs every loop: the teacher is one for the whole process.
pub fn loops_alone() -> MutexGuard<'static, ()> {
    static ALONE: Mutex<()> = Mutex::new(());
    ALONE.lock().unwrap_or_else(PoisonError::into_inner)
}

pub fn os(e: std::io::Error) -> PyError {
    PyError::new("OSError", e.to_string())
}

/// A folder of the test's own (under TMPDIR), gone when dropped.
pub struct Dir(pub PathBuf);

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub fn dir(name: &str) -> Result<Dir> {
    let d = std::env::temp_dir().join(format!(
        "fusion-tune-{name}-{}-{}",
        std::process::id(),
        fastrand::u32(..)
    ));
    std::fs::create_dir_all(&d).map_err(os)?;
    Ok(Dir(d))
}

/// The model rag runs by default, here an invented one: 64 numbers, one per hashed word (so passages sharing words
/// are near), in this process.
pub fn fake_embed(
    model: &str,
    _cache: &Path,
    texts: &[String],
) -> Option<std::result::Result<Vec<Vec<f32>>, String>> {
    (model == "sentence-transformers/paraphrase-multilingual-MiniLM-L12-v2").then(|| {
        Ok(texts
            .iter()
            .map(|t| {
                let mut v = vec![0f32; 64];
                for w in t.to_lowercase().split(|c: char| !c.is_alphanumeric()) {
                    if w.chars().count() < 3 {
                        continue;
                    }
                    let h = w.bytes().fold(2166136261u32, |h, b| {
                        (h ^ u32::from(b)).wrapping_mul(16777619)
                    });
                    v[(h % 64) as usize] += 1.0;
                }
                v[63] += 0.01;
                v
            })
            .collect())
    })
}

pub struct Home {
    pub dir: Dir,
    pub api: Arc<Api>,
}

impl Home {
    pub fn home(&self) -> PathBuf {
        self.dir.0.join("home")
    }
}

static SET_UP: Once = Once::new();

/// A home with a copy of the fixture's catalogue (and its config.yml), the invented model, and an `Api` over it
/// with the tune routes handled.
pub fn fixture(name: &str) -> Result<Home> {
    SET_UP.call_once(|| {
        fusion_reads::api::add_handler(crate::api::route);
        fusion_reads::rag::set_local_embed(fake_embed);
        crate::register();
    });
    let dir = dir(name)?;
    let home = dir.0.join("home");
    std::fs::create_dir_all(&home).map_err(os)?;
    let fx = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../fixture/home"));
    std::fs::copy(fx.join("pytts.db"), home.join("pytts.db")).map_err(os)?;
    // the fixture's settings, with the local model for embeddings (whatever AI provider the computer has)
    let mut cfg = std::fs::read_to_string(fx.join("config.yml")).map_err(os)?;
    // the model before EmbeddingGemma 2, picked (ADR-125): these tests' adapters and cards are made on it
    cfg.push_str(
        "embed_provider: fastembed\nembed_model: sentence-transformers/paraphrase-multilingual-MiniLM-L12-v2\n",
    );
    std::fs::write(home.join("config.yml"), cfg).map_err(os)?;
    let mut env = fusion_config::Env::default();
    env.set("HOME", &dir.0.to_string_lossy());
    env.set("PYTTS_HOME", &home.to_string_lossy());
    env.set("PYTTS_CACHE", &dir.0.join("cache").to_string_lossy());
    env.set("PYTTS_PYTHON", "/nonexistent/python");
    Ok(Home {
        dir,
        api: Arc::new(Api::new(env, None, None)),
    })
}

/// A request as the front door hands it over: its status and JSON.
pub fn call(
    api: &Arc<Api>,
    route: &str,
    params: &[(&str, &str)],
    query: &[(&str, &str)],
    body: &str,
) -> (u16, serde_json::Value) {
    let req = Request {
        method: route.split(' ').next().unwrap_or("GET").to_string(),
        params: params
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect(),
        query: query
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect(),
        body: body.as_bytes().to_vec(),
        ..Request::default()
    };
    let reply = match fusion_reads::api::handle(api, route, &req) {
        Ok(r) => r,
        Err(e) => fusion_reads::api::failure(&e, ""),
    };
    let json = match &reply {
        Reply::Json { body, .. } => pycompat::to_json(body),
        _ => serde_json::Value::Null,
    };
    (reply.status(), json)
}

/// The catalogue's tables and views, sorted.
pub fn tables(api: &Api) -> Result<Vec<String>> {
    let st = api.store()?;
    let rows = fusion_reads::db::all(
        &st,
        "SELECT name FROM sqlite_master WHERE type IN ('table', 'view') ORDER BY name",
        &[],
    )?;
    Ok(rows
        .iter()
        .map(|r| fusion_reads::db::at(r, "name").to_str())
        .collect())
}
