//! Invented people only, in a copy of the fixture's catalogue.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Once};

use fusion_catalogue::Store;
use fusion_reads::api::{Api, Reply, Request};
use pycompat::Py;
use serde_json::Value;

mod cues;
mod days;
mod family;
mod papers;
mod setup;

pub struct Home {
    dir: PathBuf,
    pub api: Arc<Api>,
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

static N: AtomicU32 = AtomicU32::new(0);
static SET_UP: Once = Once::new();

pub fn home(owner: &str) -> Home {
    SET_UP.call_once(|| {
        fusion_reads::api::add_handler(crate::api::route);
        crate::register();
    });
    let dir = std::env::temp_dir().join(format!(
        "fusion-papers-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    let home = dir.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let fx = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../fixture/home"));
    std::fs::copy(fx.join("pytts.db"), home.join("pytts.db")).unwrap();
    let mut cfg = std::fs::read_to_string(fx.join("config.yml")).unwrap();
    if !owner.is_empty() {
        cfg.push_str(&format!("\ngraph_owner_names: [{owner}]\n"));
    }
    std::fs::write(home.join("config.yml"), cfg).unwrap();
    let mut env = fusion_config::Env::default();
    env.set("HOME", &dir.to_string_lossy());
    env.set("PYTTS_HOME", &home.to_string_lossy());
    env.set("PYTTS_CACHE", &dir.join("cache").to_string_lossy());
    env.set("PYTTS_PYTHON", "/nonexistent/python");
    Home {
        dir,
        api: Arc::new(Api::new(env, None, None)),
    }
}

pub fn run(st: &Store, sql: &str, args: &[Py]) {
    st.with(|db| {
        db.execute(sql, args)?;
        db.commit()
    })
    .unwrap();
}

pub fn person(st: &Store, name: &str) {
    run(
        st,
        "INSERT INTO voices(name, auto) VALUES (?, 0)",
        &[Py::Str(name.into())],
    );
}

/// An invented file with its words; its id.
pub fn file(st: &Store, kind: &str, name: &str, body: &str) -> i64 {
    fusion_resources::schema::ensure(st).unwrap();
    let n = N.fetch_add(1, Ordering::SeqCst);
    let title = if kind == "email" { name } else { "" };
    run(
        st,
        "INSERT INTO resources(uid, kind, name, title, state, first_seen, updated) VALUES (?, ?, ?, NULLIF(?, ''), 'ok', 1, 1)",
        &[
            Py::Str(format!("u{n:015}")),
            Py::Str(kind.into()),
            Py::Str(name.into()),
            Py::Str(title.into()),
        ],
    );
    let id = crate::store::all(st, "SELECT MAX(id) AS id FROM resources", &[]).unwrap()[0]["id"]
        .as_i64()
        .unwrap();
    let part = match kind {
        "email" => "body",
        "image" => "ocr",
        _ => "page",
    };
    run(
        st,
        "INSERT INTO resource_text(resource_id, kind, page, text) VALUES (?, ?, 1, ?)",
        &[
            Py::Int(id.into()),
            Py::Str(part.into()),
            Py::Str(body.into()),
        ],
    );
    id
}

pub fn call(h: &Home, route: &str, params: &[(&str, &str)], body: &str) -> (u16, Value) {
    let req = Request {
        method: route.split(' ').next().unwrap_or("GET").to_string(),
        params: params
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect(),
        body: body.as_bytes().to_vec(),
        ..Request::default()
    };
    let reply = fusion_reads::api::handle(&h.api, route, &req)
        .unwrap_or_else(|e| fusion_reads::api::failure(&e, ""));
    let json = match &reply {
        Reply::Json { body, .. } => pycompat::to_json(body),
        _ => Value::Null,
    };
    (reply.status(), json)
}
