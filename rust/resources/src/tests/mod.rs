//! The tests, in the library's one test binary. What they share: a home with a copy of a catalogue (the HTTP
//! fixture's, always there; or the transcribed one PYTTS_TEST_CATALOGUE names), requests through the API as the front
//! door hands them over, and the table list.

mod api;
mod cascade;
mod engine;
mod highlights;
mod inside;
mod language;
mod objects;
mod people;
mod results;
mod salvage;
mod schema;
mod store;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Once};

use fusion_catalogue::Store;
use fusion_config::{PyError, Result};
use fusion_reads::api::{Api, Reply, Request};
use pycompat::Py;

pub fn os(e: std::io::Error) -> PyError {
    PyError::new("OSError", e.to_string())
}

pub fn fail(m: impl Into<String>) -> PyError {
    PyError::new("AssertionError", m)
}

/// A folder of the test's own, gone when dropped.
pub struct Dir(pub PathBuf);

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub fn dir(name: &str) -> Result<Dir> {
    let d = std::env::temp_dir().join(format!(
        "fusion-resources-{name}-{}-{}",
        std::process::id(),
        fastrand::u32(..)
    ));
    std::fs::create_dir_all(&d).map_err(os)?;
    Ok(Dir(d))
}

/// A home holding a copy of this catalogue (and the fixture's config.yml), an `Api` over it, and the resources'
/// routes handled.
pub struct Home {
    pub dir: Dir,
    pub api: Arc<Api>,
}

impl Home {
    pub fn home(&self) -> PathBuf {
        self.dir.0.join("home")
    }

    pub fn db(&self) -> String {
        self.home().join("pytts.db").to_string_lossy().into_owned()
    }

    pub fn store(&self) -> Result<Arc<Store>> {
        self.api.store()
    }
}

static HANDLED: Once = Once::new();

pub fn fixture_db() -> PathBuf {
    Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../fixture/home/pytts.db"
    ))
    .to_path_buf()
}

pub fn home_with(name: &str, catalogue: &Path) -> Result<Home> {
    HANDLED.call_once(|| fusion_reads::api::add_handler(crate::api::route));
    let dir = dir(name)?;
    let home = dir.0.join("home");
    std::fs::create_dir_all(&home).map_err(os)?;
    std::fs::copy(catalogue, home.join("pytts.db")).map_err(os)?;
    let config = Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../fixture/home/config.yml"
    ));
    std::fs::copy(config, home.join("config.yml")).map_err(os)?;
    let mut env = fusion_config::Env::default();
    env.set("HOME", &dir.0.to_string_lossy());
    env.set("PYTTS_HOME", &home.to_string_lossy());
    env.set("PYTTS_CACHE", &dir.0.join("cache").to_string_lossy());
    Ok(Home {
        dir,
        api: Arc::new(Api::new(env, None, None)),
    })
}

/// The HTTP fixture's catalogue (six recordings, none of them video, a graph, two collections).
pub fn fixture(name: &str) -> Result<Home> {
    home_with(name, &fixture_db())
}

/// The transcribed catalogue PYTTS_TEST_CATALOGUE names (else the 30-minute recording's), or None when it isn't
/// here.
pub fn transcribed(name: &str) -> Result<Option<Home>> {
    let src = fusion_config::brand::var("TEST_CATALOGUE")
        .unwrap_or_else(|| "/home/claude/scratch/e2e/home/full3.db".into());
    if !Path::new(&src).is_file() {
        eprintln!("skipped: no transcribed catalogue at {src} (set PYTTS_TEST_CATALOGUE)");
        return Ok(None);
    }
    home_with(name, Path::new(&src)).map(Some)
}

/// A request as the front door hands it to the handlers, answered through `fusion_reads::api::handle`.
pub fn ask(
    api: &Arc<Api>,
    route: &str,
    params: &[(&str, &str)],
    query: &[(&str, &str)],
    body: &str,
) -> Result<Reply> {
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
    fusion_reads::api::handle(api, route, &req)
}

/// The status and JSON an answer (or the guard's answer to its error) would give.
pub fn answer(
    api: &Arc<Api>,
    route: &str,
    params: &[(&str, &str)],
    query: &[(&str, &str)],
    body: &str,
) -> (u16, Py) {
    let reply = match ask(api, route, params, query, body) {
        Ok(r) => r,
        Err(e) => fusion_reads::api::failure(&e, ""),
    };
    let body = match &reply {
        Reply::Json { body, .. } => body.clone(),
        _ => Py::None,
    };
    (reply.status(), body)
}

/// A 200's JSON.
pub fn ok(
    api: &Arc<Api>,
    route: &str,
    params: &[(&str, &str)],
    query: &[(&str, &str)],
) -> Result<Py> {
    let (status, body) = answer(api, route, params, query, "");
    if status != 200 {
        return Err(fail(format!(
            "{route} {params:?} {query:?}: {status} {body:?}"
        )));
    }
    Ok(body)
}

pub fn get<'a>(v: &'a Py, k: &str) -> &'a Py {
    fusion_reads::py::get_or_none(v, k)
}

pub fn list<'a>(v: &'a Py, k: &str) -> &'a [Py] {
    match get(v, k) {
        Py::List(l) => l,
        _ => &[],
    }
}

pub fn s(x: &str) -> Py {
    Py::Str(x.to_string())
}

pub fn int(i: i64) -> Py {
    Py::Int(i.into())
}

/// The SQL console's list of tables and views (what recorded answers hold).
pub fn tables(db: &str) -> Result<Vec<String>> {
    Ok(fusion_catalogue::console::tables(db)?
        .into_iter()
        .map(|d| d.get_str("name").map(Py::to_str).unwrap_or_default())
        .collect())
}

/// Every name in sqlite_master (tables, views, indexes, triggers).
pub fn objects(st: &Store) -> Result<Vec<String>> {
    st.with(|db| {
        Ok(db
            .all("SELECT name FROM sqlite_master ORDER BY name", &[])?
            .into_iter()
            .map(|r| r.values[0].to_str())
            .collect())
    })
}

/// The extension's tables and views found here.
pub fn extension_objects(st: &Store) -> Result<Vec<String>> {
    Ok(objects(st)?
        .into_iter()
        .filter(|n| crate::schema::OBJECTS.contains(&n.as_str()))
        .collect())
}

pub fn scalar(st: &Store, sql: &str, args: &[Py]) -> Result<Py> {
    fusion_reads::db::scalar(st, sql, args)
}

/// JSON text as a value.
pub fn json(text: &str) -> Result<Py> {
    pycompat::json_loads(text).map_err(|e| PyError::new("ValueError", e))
}
