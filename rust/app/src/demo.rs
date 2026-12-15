//! The demo (the first-run screen's "Explore the demo"): invented meetings with neutral names, their transcripts,
//! speakers and knowledge graph, in a namespace of their own called *Demo* (ADR-076), so nothing of the user's is
//! touched and deleting the namespace removes it all. The pack is built by `rust/tools/make_demo.py` and embedded
//! (about 0.8 MB).
//!
//! - `fusion demo load [--use]`, `POST /api/demo` (`{open?: true}`): makes (or refills) the Demo namespace and, when
//!   asked, opens it (the app restarts on it).
//! - `GET /api/demo`: `{id, exists, open, recordings}`.
//! - Other parts add to a fresh demo through [`SEEDERS`] (one line each), e.g. the learning loop's answered pairs and
//!   a frozen chat dataset ("Demo: meeting Q&A", so Datasets › Fine-tune › Chat model can start at once).

use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use fusion_config::Env;
use fusion_config::namespaces::{self as ns, Registry};
use fusion_reads::api::{Api, Reply, Request};
use serde_json::{Value, json};

/// The pack (`home/` and `media/`), from `rust/tools/make_demo.py`.
pub static PACK: &[u8] = include_bytes!("../../demo/pack.tar.gz");

/// The namespace's name, and its colour in the switcher.
pub const NAME: &str = "Demo";
pub const COLOR: &str = "#8a63d2";

/// Where the catalogue's recordings point before the pack is unpacked.
const MARK: &str = "@DEMO_MEDIA@";

/// What else a fresh demo home gets, after the pack is in place: each is given the demo's home.
pub type Seeder = fn(&Path) -> fusion_config::Result<()>;
pub static SEEDERS: &[Seeder] = &[fusion_tune::learn::demo::seed, fusion_datasets::demo::seed];

pub const ROUTES: [&str; 2] = ["GET /api/demo", "POST /api/demo"];

fn root(env: &Env) -> PathBuf {
    crate::namespaces::root(env)
}

/// The Demo namespace's id, when there is one.
fn existing(env: &Env) -> Result<Option<(String, PathBuf)>, String> {
    let reg = Registry::load(&root(env))?;
    Ok(reg.find(NAME).map(|s| (s.id.clone(), reg.home_of(&s.id))))
}

/// Unpacks the pack into `home` (the media into `home/demo-media`) and points the catalogue at it.
pub fn unpack(home: &Path) -> Result<PathBuf, String> {
    let media = home.join("demo-media");
    std::fs::create_dir_all(&media).map_err(|e| format!("{}: {e}", media.display()))?;
    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(PACK));
    let entries = tar.entries().map_err(|e| format!("the demo pack: {e}"))?;
    for entry in entries {
        let mut entry = entry.map_err(|e| format!("the demo pack: {e}"))?;
        let path = entry
            .path()
            .map_err(|e| format!("the demo pack: {e}"))?
            .into_owned();
        let mut parts = path.components();
        let (Some(top), Some(name)) = (parts.next(), parts.next()) else {
            continue;
        };
        if parts.next().is_some() {
            continue; // the pack is flat: home/<file>, media/<file>
        }
        let name = PathBuf::from(name.as_os_str());
        let dest = match top.as_os_str().to_str() {
            Some("home") => home.join(&name),
            Some("media") => media.join(&name),
            _ => continue,
        };
        let mut bytes = Vec::new();
        entry
            .read_to_end(&mut bytes)
            .map_err(|e| format!("the demo pack: {e}"))?;
        if name == Path::new("config.yml") && dest.exists() {
            // the namespace's own settings (the install's addresses) stay; the demo's are added after them
            let mut had = std::fs::read_to_string(&dest).unwrap_or_default();
            if !had.ends_with('\n') && !had.is_empty() {
                had.push('\n');
            }
            had.push_str(&String::from_utf8_lossy(&bytes));
            bytes = had.into_bytes();
        }
        std::fs::write(&dest, bytes).map_err(|e| format!("{}: {e}", dest.display()))?;
    }
    let db = home.join("pytts.db");
    let conn = fusion_catalogue::sql::Conn::open(&db.to_string_lossy(), 30.0, false)
        .map_err(|e| format!("the demo's catalogue: {}", e.message))?;
    let to = media.to_string_lossy().to_string();
    for sql in [
        "UPDATE media SET path = replace(path, ?1, ?2) WHERE path LIKE '@DEMO_MEDIA@%'",
        "UPDATE media SET dir = ?2 WHERE dir = ?1",
    ] {
        conn.execute(
            sql,
            &[
                pycompat::Py::Str(MARK.into()),
                pycompat::Py::Str(to.clone()),
            ],
        )
        .map_err(|e| format!("the demo's catalogue: {}", e.message))?;
    }
    conn.commit()
        .map_err(|e| format!("the demo's catalogue: {}", e.message))?;
    drop(conn);
    for seed in SEEDERS {
        seed(home).map_err(|e| format!("the demo: {}", e.message))?;
    }
    Ok(media)
}

/// Makes the Demo namespace (or fills an empty one) and, with `open`, makes it the one the next start opens.
pub fn load(env: &Env, open: bool) -> Result<Value, String> {
    let (id, home) = match existing(env)? {
        Some(x) => x,
        None => {
            let made = crate::namespaces::create(env, NAME, COLOR, false)?;
            let id = made["space"]["id"].as_str().unwrap_or_default().to_string();
            let home = ns::home_in(&root(env), &id);
            (id, home)
        }
    };
    let filled = crate::namespaces::count(&home) > 0;
    if !filled {
        unpack(&home)?;
    }
    if open {
        crate::namespaces::choose(env, &id)?;
    }
    Ok(json!({
        "id": id,
        "made": !filled,
        "recordings": crate::namespaces::count(&home),
        "open_next": open,
    }))
}

fn state(env: &Env) -> Result<Value, String> {
    let open = crate::namespaces::open_now(env);
    Ok(match existing(env)? {
        Some((id, home)) => json!({
            "exists": true, "id": id, "open": open == id, "recordings": crate::namespaces::count(&home)
        }),
        None => json!({"exists": false, "id": Value::Null, "open": false, "recordings": 0}),
    })
}

fn reply(v: Value) -> Reply {
    Reply::Json {
        status: 200,
        body: fusion_resources::model::py_of_json(&v),
    }
}

/// `/api/demo` (`fusion_reads::api::Extra`).
pub fn route(api: &Arc<Api>, route: &str, req: &Request) -> Option<fusion_config::Result<Reply>> {
    if !ROUTES.contains(&route) {
        return None;
    }
    let env = api.env.clone();
    let out = match route {
        "GET /api/demo" => state(&env),
        _ => {
            let open = serde_json::from_slice::<Value>(&req.body)
                .ok()
                .and_then(|v| v.get("open").and_then(Value::as_bool))
                .unwrap_or(true);
            load(&env, open).inspect(|_| {
                if open {
                    crate::namespaces::restart_soon();
                }
            })
        }
    };
    Some(Ok(match out {
        Ok(v) => reply(v),
        Err(e) => fusion_reads::api::fail(&e, 400),
    }))
}

const USAGE: &str = "fusion demo: invented meetings to try Fusion with, in a namespace of their own (Demo)
  fusion demo load [--use]   make the Demo namespace (--use: open it; the running app restarts on it)
  fusion ns delete demo      remove it again";

/// `fusion demo …`.
pub fn command(words: &[String]) -> std::process::ExitCode {
    let env = Env::process();
    match words.first().map(String::as_str) {
        Some("load") => match load(&env, words.iter().any(|w| w == "--use")) {
            Ok(v) => {
                println!(
                    "The demo is in the namespace {} ({} recordings).{}",
                    v["id"].as_str().unwrap_or_default(),
                    v["recordings"],
                    if v["open_next"] == true {
                        " Fusion opens it at its next start (`fusion ns use demo` switches a running one)."
                    } else {
                        " Open it with `fusion ns use demo`."
                    }
                );
                std::process::ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("fusion demo: {e}");
                std::process::ExitCode::FAILURE
            }
        },
        _ => {
            println!("{USAGE}");
            std::process::ExitCode::from(u8::from(!words.is_empty()) * 2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pack_unpacks_into_a_home_with_its_recordings_found() {
        let home = std::env::temp_dir().join(format!("fusion-demo-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        assert!(std::fs::create_dir_all(&home).is_ok());
        assert!(std::fs::write(home.join("config.yml"), "web_port: 9000\n").is_ok());
        let media = unpack(&home).unwrap_or_default();
        assert!(media.join("2024-03-02 Launch planning.mp3").is_file());
        assert!(crate::namespaces::count(&home) >= 5);
        let cfg = std::fs::read_to_string(home.join("config.yml")).unwrap_or_default();
        assert!(cfg.starts_with("web_port: 9000\n") && cfg.contains("graph_dbpedia"));
        let conn =
            fusion_catalogue::sql::Conn::open(&home.join("pytts.db").to_string_lossy(), 5.0, false);
        let row = conn.ok().and_then(|c| {
            c.first(
                "SELECT COUNT(*) AS n FROM media WHERE path LIKE '@DEMO%'",
                &[],
            )
            .ok()
            .flatten()
        });
        assert_eq!(row.map(|r| r.get("n").to_str()), Some("0".to_string()));
        // one frozen chat dataset, which the chat fine-tune takes (its train and validation rows)
        let st = fusion_catalogue::Store::new(&home.join("pytts.db").to_string_lossy())
            .and_then(|s| s.open());
        assert!(st.is_ok());
        if let Ok(st) = st {
            let sets = fusion_datasets::store::list(&st).unwrap_or_default();
            assert_eq!(sets.len(), 1);
            assert_eq!(sets[0]["slug"], fusion_datasets::demo::SLUG);
            assert_eq!(sets[0]["latest"]["state"], "frozen");
            let files = fusion_tune::chat::write_files(
                &st,
                &home,
                fusion_datasets::demo::SLUG,
                1,
                "",
                &home.join("chat-files"),
            );
            assert!(
                matches!(files, Ok((train, validation, tokens, _)) if train > 0 && validation > 0 && tokens > 0),
                "{files:?}"
            );
            let _ = st.close();
        }
        let _ = std::fs::remove_dir_all(&home);
    }
}
