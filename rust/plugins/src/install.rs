//! Installing plugins (P6 part 2, ADR-027's steps): from an index listed in plugins.json's `sources`, or a
//! zip file.
//!
//! - An index (Stash's format, YAML or JSON): a list of `{id, name, version, date, requires, path, sha256,
//!   metadata}`; `path` is the zip, relative to the index or a full URL. Sources are `https://` URLs or
//!   folders/files on this computer; none by default.
//! - Install: the zip fetched (at most 256 MiB), its sha256 checked against the index, unpacked into
//!   `plugins/.staging/<id>-<version>/` (no path leaving it, no links), the plugin checked. What it asks for
//!   (hosts it calls, programs it runs, events it hooks) is answered back, and it goes in only once the
//!   owner approves: always for a new plugin, again for an update only when it asks for more. Then the old
//!   one is kept in `plugins/.prev/<id>/` and the new one renamed into `plugins/<id>/`.
//! - Uninstall: moved to `plugins/.trash/`; what it made stays, tagged with its node.

use std::io::Read;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::folder::{Plugin, check};
use crate::home::{Home, problems_text};

/// The most a plugin's zip may be, and unpacked.
pub const MAX_ZIP: u64 = 256 << 20;
pub const MAX_UNPACKED: u64 = 512 << 20;

/// One plugin an index offers.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub date: String,
    #[serde(default)]
    pub requires: Vec<String>,
    pub path: String,
    pub sha256: String,
    #[serde(default)]
    pub metadata: Value,
    /// The index it came from (filled in when read).
    #[serde(default)]
    pub source: String,
}

/// What a plugin asks for: the hosts it calls, the programs it runs, the events it hooks, the calls of Fusion's API.
pub fn asks(p: &Plugin) -> Value {
    let programs: Vec<String> = p
        .nodes
        .iter()
        .filter(|n| n.runs_program())
        .filter_map(|n| n.program_line())
        .collect();
    let hooks: Vec<String> = p.hooks.iter().flat_map(|h| h.on.clone()).collect();
    json!({"network": p.permissions.network, "programs": programs, "hooks": hooks, "api": p.permissions.api})
}

/// Whether `new` asks for anything `old` didn't.
pub fn grew(old: &Value, new: &Value) -> bool {
    ["network", "programs", "hooks", "api"].iter().any(|k| {
        let had: Vec<&Value> = old[k]
            .as_array()
            .map(|a| a.iter().collect())
            .unwrap_or_default();
        new[k]
            .as_array()
            .into_iter()
            .flatten()
            .any(|v| !had.contains(&v))
    })
}

fn read_bytes(at: &str, cap: u64) -> Result<Vec<u8>, String> {
    if at.starts_with("http://") || at.starts_with("https://") {
        if !at.starts_with("https://")
            && crate::net::check_url(&["localhost".into(), "127.0.0.1".into()], at).is_err()
        {
            return Err(format!("`{at}`: only https is allowed"));
        }
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(std::time::Duration::from_secs(300)))
            .tls_config(
                ureq::tls::TlsConfig::builder()
                    .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                    .build(),
            )
            .build()
            .into();
        let resp = agent.get(at).call().map_err(|e| format!("{at}: {e}"))?;
        let mut buf = Vec::new();
        resp.into_body()
            .into_reader()
            .take(cap + 1)
            .read_to_end(&mut buf)
            .map_err(|e| format!("{at}: {e}"))?;
        if buf.len() as u64 > cap {
            return Err(format!("{at} is over {} MiB", cap >> 20));
        }
        return Ok(buf);
    }
    let path = at.strip_prefix("file://").unwrap_or(at);
    let size = std::fs::metadata(path)
        .map_err(|e| format!("{path}: {e}"))?
        .len();
    if size > cap {
        return Err(format!("{path} is over {} MiB", cap >> 20));
    }
    std::fs::read(path).map_err(|e| format!("{path}: {e}"))
}

/// `path` beside the index `source`, or itself when it's a full URL or path.
fn beside(source: &str, path: &str) -> String {
    if path.contains("://") || Path::new(path).is_absolute() {
        return path.to_string();
    }
    let source = source.trim_end_matches('/');
    if Path::new(source.strip_prefix("file://").unwrap_or(source)).is_dir() {
        return format!("{source}/{path}");
    }
    match source.rfind('/') {
        Some(i) => format!("{}/{path}", &source[..i]),
        None => path.to_string(),
    }
}

/// An index read: its entries.
pub fn read_index(source: &str) -> Result<Vec<Entry>, String> {
    let at = if Path::new(source.strip_prefix("file://").unwrap_or(source)).is_dir() {
        let dir = source.strip_prefix("file://").unwrap_or(source);
        ["index.yml", "index.yaml", "index.json"]
            .iter()
            .map(|n| format!("{}/{n}", dir.trim_end_matches('/')))
            .find(|p| Path::new(p).is_file())
            .ok_or_else(|| format!("{dir} has no index.yml"))?
    } else {
        source.to_string()
    };
    let bytes = read_bytes(&at, 16 << 20)?;
    let text = String::from_utf8(bytes).map_err(|_| format!("{at} isn't text"))?;
    let py = pycompat::safe_load(&text, "index").map_err(|e| format!("{at}: {e}"))?;
    let v = pycompat::to_json(&py);
    let list = v.as_array().cloned().unwrap_or_default();
    let mut out = Vec::new();
    for e in list {
        let mut e: Entry = serde_json::from_value(e).map_err(|e| format!("{at}: an entry: {e}"))?;
        e.path = beside(source, &e.path);
        e.source = source.to_string();
        out.push(e);
    }
    Ok(out)
}

/// Every plugin the home's sources offer, and the sources that didn't answer.
pub fn available(home: &Home) -> (Vec<Entry>, Vec<(String, String)>) {
    let mut entries = Vec::new();
    let mut failed = Vec::new();
    for s in home.config().map(|c| c.sources).unwrap_or_default() {
        match read_index(&s) {
            Ok(mut e) => entries.append(&mut e),
            Err(why) => failed.push((s, why)),
        }
    }
    (entries, failed)
}

/// A zip unpacked into `to` (a single top folder holding plugin.yml is taken as the plugin).
fn unpack(bytes: &[u8], to: &Path) -> Result<PathBuf, String> {
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes))
        .map_err(|e| format!("it isn't a zip: {e}"))?;
    let mut total = 0u64;
    for i in 0..zip.len() {
        let mut f = zip.by_index(i).map_err(|e| e.to_string())?;
        let name = f.name().map(|n| n.to_string()).unwrap_or_default();
        let rel = f
            .enclosed_name()
            .ok_or_else(|| format!("`{name}` leads out of the plugin's folder"))?;
        if f.is_symlink() {
            return Err(format!("`{name}` is a link; plugins can't hold links"));
        }
        let out = to.join(rel);
        if f.is_dir() {
            std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
            continue;
        }
        total += f.size();
        if total > MAX_UNPACKED {
            return Err(format!("it unpacks to over {} MiB", MAX_UNPACKED >> 20));
        }
        if let Some(parent) = out.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let mut w = std::fs::File::create(&out).map_err(|e| e.to_string())?;
        std::io::copy(&mut (&mut f).take(MAX_UNPACKED), &mut w).map_err(|e| e.to_string())?;
    }
    if to.join("plugin.yml").is_file() {
        return Ok(to.to_path_buf());
    }
    let tops: Vec<PathBuf> = std::fs::read_dir(to)
        .map_err(|e| e.to_string())?
        .flatten()
        .map(|e| e.path())
        .collect();
    match tops.as_slice() {
        [one] if one.join("plugin.yml").is_file() => Ok(one.clone()),
        _ => Err("the zip holds no plugin.yml".into()),
    }
}

/// How an install ended.
#[derive(Debug)]
pub enum Outcome {
    /// It's in `plugins/<id>/` (the one before, if any, in `.prev`).
    Installed {
        plugin: Box<Plugin>,
        asks: Value,
        replaced: bool,
    },
    /// It waits for the owner: what it asks for (and what the installed one asked, for an update).
    NeedsApproval {
        plugin: Box<Plugin>,
        asks: Value,
        before: Option<Value>,
    },
}

impl Outcome {
    pub fn describe(&self) -> Value {
        match self {
            Outcome::Installed {
                plugin,
                asks,
                replaced,
            } => json!({
                "installed": true, "id": plugin.id, "version": plugin.version, "asks": asks,
                "replaced": replaced,
            }),
            Outcome::NeedsApproval {
                plugin,
                asks,
                before,
            } => json!({
                "installed": false, "needs_approval": true, "id": plugin.id, "version": plugin.version,
                "name": plugin.name, "asks": asks, "before": before,
            }),
        }
    }
}

/// A plugin's zip installed (its bytes checked against `sha256` when given); `approve`: the owner has
/// seen what it asks for.
pub fn install_zip(
    home: &Home,
    bytes: &[u8],
    sha256: Option<&str>,
    approve: bool,
    version: &str,
) -> Result<Outcome, String> {
    if let Some(want) = sha256 {
        let got = format!("{:x}", Sha256::digest(bytes));
        if !got.eq_ignore_ascii_case(want.trim()) {
            return Err(format!(
                "its checksum doesn't match the index (sha256 {got}, the index says {want}): not installed"
            ));
        }
    }
    let staging = staging_dir(home)?;
    let done = |r: Result<Outcome, String>| {
        let _ = std::fs::remove_dir_all(&staging);
        r
    };
    let dir = match unpack(bytes, &staging) {
        Ok(d) => d,
        Err(e) => return done(Err(e)),
    };
    place(home, &staging, &dir, approve, version)
}

/// A plugin folder on this computer installed (copied in, then as a zip's would be: checked, approved, placed).
pub fn install_dir(
    home: &Home,
    src: &Path,
    approve: bool,
    version: &str,
) -> Result<Outcome, String> {
    let staging = staging_dir(home)?;
    let dir = staging.join("plugin");
    if let Err(e) = copy_tree(src, &dir) {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(e);
    }
    place(home, &staging, &dir, approve, version)
}

/// A folder copied whole into `to` (no links: a plugin can't hold one), at most [`MAX_UNPACKED`].
pub fn copy_tree(src: &Path, to: &Path) -> Result<u64, String> {
    fn walk(src: &Path, to: &Path, total: &mut u64) -> Result<(), String> {
        std::fs::create_dir_all(to).map_err(|e| format!("{}: {e}", to.display()))?;
        let mut entries: Vec<_> = std::fs::read_dir(src)
            .map_err(|e| format!("{}: {e}", src.display()))?
            .flatten()
            .collect();
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let ty = e.file_type().map_err(|e| e.to_string())?;
            let name = e.file_name();
            let out = to.join(&name);
            if ty.is_symlink() {
                return Err(format!(
                    "`{}` is a link; plugins can't hold links",
                    e.path().display()
                ));
            } else if ty.is_dir() {
                walk(&e.path(), &out, total)?;
            } else if ty.is_file() {
                *total += e.metadata().map(|m| m.len()).unwrap_or(0);
                if *total > MAX_UNPACKED {
                    return Err(format!("it's over {} MiB", MAX_UNPACKED >> 20));
                }
                std::fs::copy(e.path(), &out)
                    .map_err(|err| format!("{}: {err}", e.path().display()))?;
            }
        }
        Ok(())
    }
    let mut total = 0;
    walk(src, to, &mut total)?;
    Ok(total)
}

fn staging_dir(home: &Home) -> Result<PathBuf, String> {
    let staging_root = home.plugins_dir().join(".staging");
    std::fs::create_dir_all(&staging_root).map_err(|e| e.to_string())?;
    Ok(staging_root.join(format!(
        "new-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    )))
}

/// A plugin unpacked or copied to `dir` (inside `staging`) checked, approved and put in place.
fn place(
    home: &Home,
    staging: &Path,
    dir: &Path,
    approve: bool,
    version: &str,
) -> Result<Outcome, String> {
    let plugins = home.plugins_dir();
    let done = |r: Result<Outcome, String>| {
        let _ = std::fs::remove_dir_all(staging);
        r
    };
    let p = match check(dir, version) {
        Ok(p) => p,
        Err(ps) => {
            return done(Err(format!(
                "it isn't a plugin Fusion can use: {}",
                problems_text(&ps)
            )));
        }
    };
    let target = plugins.join(&p.id);
    let linked = home.config()?.links.iter().any(|l| {
        check(Path::new(l), version)
            .map(|q| q.id == p.id)
            .unwrap_or(false)
    });
    if linked {
        return done(Err(format!(
            "a linked folder already has the id `{}`: unlink it first",
            p.id
        )));
    }
    let new_asks = asks(&p);
    let before = check(&target, version).ok().map(|q| asks(&q));
    let must_ask = match &before {
        None => true,
        Some(old) => grew(old, &new_asks),
    };
    if must_ask && !approve {
        return done(Ok(Outcome::NeedsApproval {
            plugin: Box::new(p),
            asks: new_asks,
            before,
        }));
    }
    let replaced = target.exists();
    if replaced {
        let prev = plugins.join(".prev").join(&p.id);
        let _ = std::fs::remove_dir_all(&prev);
        std::fs::create_dir_all(plugins.join(".prev")).map_err(|e| e.to_string())?;
        if let Err(e) = std::fs::rename(&target, &prev) {
            return done(Err(format!("couldn't keep the old version: {e}")));
        }
    }
    if let Err(e) = std::fs::rename(dir, &target) {
        return done(Err(format!("couldn't put it in place: {e}")));
    }
    let _ = std::fs::remove_dir_all(staging);
    if approve {
        home.allow_api(&p.id, &p.permissions.api)?;
    }
    let plugin = check(&target, version).map_err(|ps| problems_text(&ps))?;
    Ok(Outcome::Installed {
        plugin: Box::new(plugin),
        asks: new_asks,
        replaced,
    })
}

/// A plugin installed from the home's sources by its id (the newest version offered).
pub fn install(home: &Home, id: &str, approve: bool, version: &str) -> Result<Outcome, String> {
    let (entries, failed) = available(home);
    let entry = entries
        .into_iter()
        .filter(|e| e.id == id)
        .max_by(|a, b| crate::folder::compare_versions(&a.version, &b.version))
        .ok_or_else(|| {
            if failed.is_empty() {
                format!("no source offers `{id}`")
            } else {
                format!(
                    "no source offers `{id}` ({} didn't answer)",
                    failed
                        .iter()
                        .map(|(s, _)| s.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            }
        })?;
    let bytes = read_bytes(&entry.path, MAX_ZIP)?;
    install_zip(home, &bytes, Some(&entry.sha256), approve, version)
}

/// A plugin installed in `plugins/<id>/` moved to `.trash`; Err when there's none there.
pub fn uninstall(home: &Home, id: &str) -> Result<PathBuf, String> {
    let plugins = home.plugins_dir();
    let dir = plugins.join(id);
    if id.is_empty() || id.starts_with('.') || id.contains(['/', '\\']) || !dir.is_dir() {
        return Err(format!("`{id}` isn't installed in {}", plugins.display()));
    }
    let trash = plugins.join(".trash");
    std::fs::create_dir_all(&trash).map_err(|e| e.to_string())?;
    let to = trash.join(format!(
        "{id}-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0)
    ));
    std::fs::rename(&dir, &to).map_err(|e| e.to_string())?;
    let _ = home.set_hooks(id, false);
    let _ = home.forget(id);
    Ok(to)
}
