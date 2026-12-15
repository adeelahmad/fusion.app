//! The tests, in the library's one test binary: masking's precision and recall on an invented corpus (corpus), and
//! datasets in a copy of the fixture's catalogue (catalogue): the extension made only by writers, rows put in with
//! no original kept, decisions, freezing and its digest, new versions, exports read back, the routes.

mod catalogue;
mod corpus;
mod demo;
mod edit;
mod kinds;
mod uses;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Once};

use fusion_config::{PyError, Result};
use fusion_reads::api::{Api, Reply, Request};

pub fn os(e: std::io::Error) -> PyError {
    PyError::new("OSError", e.to_string())
}

pub fn fail(m: impl Into<String>) -> PyError {
    PyError::new("AssertionError", m)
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
        "fusion-datasets-{name}-{}-{}",
        std::process::id(),
        fastrand::u32(..)
    ));
    std::fs::create_dir_all(&d).map_err(os)?;
    Ok(Dir(d))
}

/// A home with a copy of the fixture's catalogue (and its config.yml), and an `Api` over it with the datasets'
/// routes handled.
pub struct Home {
    pub dir: Dir,
    pub api: Arc<Api>,
}

impl Home {
    pub fn home(&self) -> PathBuf {
        self.dir.0.join("home")
    }
}

static HANDLED: Once = Once::new();

pub fn fixture(name: &str) -> Result<Home> {
    HANDLED.call_once(|| {
        fusion_reads::api::add_handler(crate::api::route);
        fusion_reads::api::add_handler(crate::kinds_api::route);
    });
    let dir = dir(name)?;
    let home = dir.0.join("home");
    std::fs::create_dir_all(&home).map_err(os)?;
    let fx = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../fixture/home"));
    std::fs::copy(fx.join("pytts.db"), home.join("pytts.db")).map_err(os)?;
    std::fs::copy(fx.join("config.yml"), home.join("config.yml")).map_err(os)?;
    let mut env = fusion_config::Env::default();
    env.set("HOME", &dir.0.to_string_lossy());
    env.set("PYTTS_HOME", &home.to_string_lossy());
    env.set("PYTTS_CACHE", &dir.0.join("cache").to_string_lossy());
    Ok(Home {
        dir,
        api: Arc::new(Api::new(env, None, None)),
    })
}

/// A request as the front door hands it over, answered through `fusion_reads::api::handle`: its status and JSON.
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
