//! Invented people only, in a copy of the fixture's catalogue.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Once};

use fusion_catalogue::Store;
use fusion_reads::api::{Api, Reply, Request};
use pycompat::Py;
use serde_json::{Value, json};

mod cards;
mod contacts;
mod far;
mod files;
mod sync;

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

pub fn home() -> Home {
    SET_UP.call_once(|| {
        fusion_reads::api::add_handler(crate::api::route);
        crate::register();
        fusion_papers::register();
    });
    let dir = std::env::temp_dir().join(format!(
        "fusion-contacts-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    let home = dir.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let fx = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../fixture/home"));
    for f in ["pytts.db", "config.yml"] {
        std::fs::copy(fx.join(f), home.join(f)).unwrap();
    }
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

impl Home {
    pub fn path(&self) -> PathBuf {
        self.dir.join("home")
    }

    pub fn st(&self) -> Arc<Store> {
        self.api.store().unwrap()
    }

    /// A request answered: its status and what it says.
    pub fn ask(&self, route: &str, id: &str, query: &[(&str, &str)], body: Value) -> (u16, Value) {
        let raw = if body.is_null() {
            Vec::new()
        } else {
            body.to_string().into_bytes()
        };
        self.raw(route, id, query, raw)
    }

    pub fn raw(
        &self,
        route: &str,
        id: &str,
        query: &[(&str, &str)],
        body: Vec<u8>,
    ) -> (u16, Value) {
        let r = self.reply(route, id, query, body);
        (
            r.status(),
            serde_json::from_slice(&r.bytes()).unwrap_or(Value::Null),
        )
    }

    pub fn reply(&self, route: &str, id: &str, query: &[(&str, &str)], body: Vec<u8>) -> Reply {
        let req = Request {
            method: route.split(' ').next().unwrap().into(),
            params: ["id", "card", "name"]
                .iter()
                .map(|k| ((*k).to_string(), id.to_string()))
                .collect(),
            query: query
                .iter()
                .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
                .collect(),
            body,
            ..Request::default()
        };
        fusion_reads::api::handle(&self.api, route, &req)
            .unwrap_or_else(|e| fusion_reads::api::failure(&e, ""))
    }

    /// The same, that has to work.
    pub fn yes(&self, route: &str, id: &str, body: Value) -> Value {
        let (s, v) = self.ask(route, id, &[], body);
        assert_eq!(s, 200, "{route}: {v}");
        v
    }

    pub fn import(&self, text: &str) -> Value {
        let (s, v) = self.raw(
            "POST /api/contacts/import",
            "",
            &[],
            text.as_bytes().to_vec(),
        );
        assert_eq!(s, 200, "{v}");
        v
    }

    pub fn list(&self) -> Vec<Value> {
        self.yes("GET /api/contacts", "", Value::Null)["items"]
            .as_array()
            .unwrap()
            .clone()
    }

    pub fn names(&self) -> Vec<String> {
        self.list()
            .iter()
            .map(|v| v["name"].as_str().unwrap().to_string())
            .collect()
    }

    /// The contact of this name, whole.
    pub fn one(&self, name: &str) -> Value {
        let k = self
            .list()
            .iter()
            .find(|v| v["name"] == name)
            .unwrap_or_else(|| panic!("nobody called {name}: {:?}", self.names()))["ref"]
            .as_str()
            .unwrap()
            .to_string();
        self.yes("GET /api/contacts/{id}", &k, Value::Null)
    }

    pub fn birthday(&self, name: &str) -> Option<String> {
        fusion_papers::days::list(
            &self.st(),
            &fusion_papers::days::Filter {
                person: Some(name.into()),
                ..Default::default()
            },
        )
        .unwrap()
        .first()
        .map(|v| v["date"].as_str().unwrap().to_string())
    }
}

pub fn run(st: &Store, sql: &str, args: &[Py]) {
    crate::store::run(st, sql, args).unwrap();
}

pub fn person(st: &Store, name: &str) -> i64 {
    fusion_resources::people::person(st, name).unwrap()
}

pub fn vcard(name: &str, more: &[&str]) -> String {
    let mut s = format!("BEGIN:VCARD\r\nVERSION:3.0\r\nFN:{name}\r\n");
    let (g, f) = name.rsplit_once(' ').unwrap_or((name, ""));
    s.push_str(&format!("N:{f};{g};;;\r\n"));
    for m in more {
        s.push_str(m);
        s.push_str("\r\n");
    }
    s.push_str("END:VCARD\r\n");
    s
}

pub fn email(v: &str, label: &str) -> Value {
    json!({"kind": "email", "value": v, "label": label})
}
