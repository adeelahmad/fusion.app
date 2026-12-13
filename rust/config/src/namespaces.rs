//! Namespaces (ADR-076): separate spaces in one install, such as *Work* and *Home*, each a home folder of its own,
//! so each keeps its own sources, catalogue, people, flows, settings, chats and datasets.
//!
//! - The top home ([`crate::brand::root_home`]) is the namespace `default`: nothing in it moves.
//! - Others are `<top home>/spaces/<id>/`, each a full home, made when the namespace is made.
//! - `<top home>/namespaces.json` lists them: the active one, the order the switcher shows, and each one's name and
//!   colour. Ids are lowercase slugs, picked from the name and never changed; names, colours and order may change.
//! - Downloaded models, the Python runtime, the web app's sign-in token and the node key are the install's, not a
//!   namespace's: a new namespace links to the top home's (`models/`, `whisper.cpp/`, `python/`, `web.token`,
//!   `node.key`), so nothing is downloaded twice and signing in works in every namespace.
//! - A process works in one namespace for its whole life ([`home_for`] pins it the first time it's asked):
//!   switching writes `active` and restarts the server. `FUSION_NAMESPACE=<id>` picks one for a process.
//! - Deleting moves the folder to `spaces/.trash/` and keeps the entry under `trash`, so it can be undone.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde_json::{Map, Value, json};

/// The id of the top home's namespace.
pub const DEFAULT: &str = "default";
/// The list of namespaces, in the top home.
pub const FILE: &str = "namespaces.json";
/// The folder the other namespaces' homes are in, in the top home.
pub const DIR: &str = "spaces";
/// Where a deleted namespace's folder goes (inside [`DIR`]).
pub const TRASH: &str = ".trash";
/// The variable that picks a namespace for one process (FUSION_NAMESPACE, PYTTS_NAMESPACE).
pub const VAR: &str = "NAMESPACE";
/// The install's own things a namespace links to instead of keeping its own: folders, then files.
pub const SHARED_DIRS: &[&str] = &["models", "whisper.cpp", "python"];
pub const SHARED_FILES: &[&str] = &["web.token", "node.key"];
/// The most namespaces (the switcher's keys go to 9; this keeps the list a list).
pub const MOST: usize = 32;

/// One namespace as the switcher shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Space {
    pub id: String,
    pub name: String,
    pub color: String,
}

impl Space {
    pub fn to_json(&self) -> Value {
        json!({"id": self.id, "name": self.name, "color": self.color})
    }
}

/// A deleted namespace, kept so the delete can be undone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Trashed {
    pub space: Space,
    /// Its folder now, relative to [`DIR`] (`.trash/<id>-<seconds>`).
    pub dir: String,
}

/// `namespaces.json`, read from a top home (or the one namespace there is when it's missing).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Registry {
    pub root: PathBuf,
    pub active: String,
    spaces: Vec<Space>,
    trash: Vec<Trashed>,
}

/// The name the top home's namespace has until it's renamed.
pub const DEFAULT_NAME: &str = "Main";

fn default_space() -> Space {
    Space {
        id: DEFAULT.into(),
        name: DEFAULT_NAME.into(),
        color: String::new(),
    }
}

/// A namespace's id from its name: lowercase letters, digits and `-`, at most 32, never empty (`space` then).
pub fn slug(name: &str) -> String {
    let mut out = String::new();
    for c in name.trim().chars().flat_map(char::to_lowercase) {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    let mut out: String = out.trim_end_matches('-').chars().take(32).collect();
    while out.ends_with('-') {
        out.pop();
    }
    if out.is_empty() { "space".into() } else { out }
}

/// Whether `id` is a namespace id as [`slug`] makes them (or `default`).
pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 32
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && !id.starts_with('-')
}

fn color_ok(c: &str) -> bool {
    c.is_empty()
        || (c.len() == 7 && c.starts_with('#') && c[1..].bytes().all(|b| b.is_ascii_hexdigit()))
}

fn space_of(id: &str, v: &Value) -> Option<Space> {
    if !valid_id(id) {
        return None;
    }
    let name = v.get("name").and_then(Value::as_str).unwrap_or(id).trim();
    let color = v.get("color").and_then(Value::as_str).unwrap_or_default();
    Some(Space {
        id: id.into(),
        name: if name.is_empty() {
            id.into()
        } else {
            name.into()
        },
        color: if color_ok(color) {
            color.into()
        } else {
            String::new()
        },
    })
}

impl Registry {
    /// The list in `root` (a top home). A missing file is the one namespace `default`; a file that can't be read
    /// is an error, so nothing is written over it.
    pub fn load(root: &Path) -> Result<Registry, String> {
        let path = root.join(FILE);
        let text = match std::fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Registry {
                    root: root.to_path_buf(),
                    active: DEFAULT.into(),
                    spaces: vec![default_space()],
                    trash: Vec::new(),
                });
            }
            Err(e) => return Err(format!("could not read {}: {e}", path.display())),
        };
        let doc: Value = serde_json::from_str(&text)
            .map_err(|e| format!("{} isn't readable JSON: {e}", path.display()))?;
        let empty = Map::new();
        let listed = doc
            .get("spaces")
            .and_then(Value::as_object)
            .unwrap_or(&empty);
        let mut spaces: Vec<Space> = Vec::new();
        let order: Vec<&str> = doc
            .get("order")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        // in the order given, then any listed but not ordered
        for id in order
            .iter()
            .copied()
            .chain(listed.keys().map(String::as_str))
        {
            if spaces.iter().any(|s| s.id == id) {
                continue;
            }
            if let Some(v) = listed.get(id)
                && let Some(s) = space_of(id, v)
            {
                spaces.push(s);
            }
        }
        if !spaces.iter().any(|s| s.id == DEFAULT) {
            spaces.insert(0, default_space());
        }
        let trash = doc
            .get("trash")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|t| {
                        let id = t.get("id").and_then(Value::as_str)?;
                        let dir = t.get("dir").and_then(Value::as_str)?;
                        Some(Trashed {
                            space: space_of(id, t)?,
                            dir: dir.into(),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        let active = doc
            .get("active")
            .and_then(Value::as_str)
            .filter(|a| spaces.iter().any(|s| s.id == *a))
            .unwrap_or(DEFAULT)
            .to_string();
        Ok(Registry {
            root: root.to_path_buf(),
            active,
            spaces,
            trash,
        })
    }

    /// The namespaces in the switcher's order.
    pub fn spaces(&self) -> &[Space] {
        &self.spaces
    }

    /// Deleted namespaces that can be brought back.
    pub fn trash(&self) -> &[Trashed] {
        &self.trash
    }

    pub fn get(&self, id: &str) -> Option<&Space> {
        self.spaces.iter().find(|s| s.id == id)
    }

    /// The namespace `want` names: its id, or its name (any case).
    pub fn find(&self, want: &str) -> Option<&Space> {
        let w = want.trim();
        self.get(w)
            .or_else(|| self.spaces.iter().find(|s| s.name.eq_ignore_ascii_case(w)))
    }

    /// The home of namespace `id` (the top home for `default`).
    pub fn home_of(&self, id: &str) -> PathBuf {
        home_in(&self.root, id)
    }

    pub fn to_json(&self) -> Value {
        let mut spaces = Map::new();
        for s in &self.spaces {
            let mut v = Map::new();
            v.insert("name".into(), json!(s.name));
            if !s.color.is_empty() {
                v.insert("color".into(), json!(s.color));
            }
            spaces.insert(s.id.clone(), Value::Object(v));
        }
        let trash: Vec<Value> = self
            .trash
            .iter()
            .map(|t| {
                json!({"id": t.space.id, "name": t.space.name, "color": t.space.color, "dir": t.dir})
            })
            .collect();
        json!({
            "version": 1,
            "active": self.active,
            "order": self.spaces.iter().map(|s| s.id.clone()).collect::<Vec<_>>(),
            "spaces": spaces,
            "trash": trash,
        })
    }

    /// Write the list (a new file put in place, so a reader never sees half of it).
    pub fn save(&self) -> Result<(), String> {
        let path = self.root.join(FILE);
        let text = serde_json::to_string_pretty(&self.to_json()).map_err(|e| e.to_string())?;
        let tmp = self
            .root
            .join(format!(".{FILE}.{}.tmp", std::process::id()));
        std::fs::write(&tmp, text + "\n")
            .map_err(|e| format!("could not write {}: {e}", tmp.display()))?;
        std::fs::rename(&tmp, &path).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            format!("could not write {}: {e}", path.display())
        })
    }

    /// Make a namespace named `name` (its id from the name, `-2`, `-3`... when taken), its home and its links to
    /// the install's models; the list isn't saved (call [`Registry::save`]).
    pub fn create(&mut self, name: &str, color: &str) -> Result<Space, String> {
        let name = name.trim();
        if name.is_empty() {
            return Err("give the namespace a name".into());
        }
        if self.spaces.len() >= MOST {
            return Err(format!("there are already {MOST} namespaces"));
        }
        if !color_ok(color) {
            return Err(format!("{color} isn't a colour like #3a7bd5"));
        }
        if self.find(name).is_some() {
            return Err(format!("there's already a namespace called {name}"));
        }
        let base = slug(name);
        let taken = |id: &str| {
            id == DEFAULT
                || id == TRASH.trim_start_matches('.')
                || self.get(id).is_some()
                || self.trash.iter().any(|t| t.space.id == id)
                || self.root.join(DIR).join(id).exists()
        };
        let mut id = base.clone();
        let mut n = 2;
        while taken(&id) {
            let tail = format!("-{n}");
            let keep = 32usize.saturating_sub(tail.len());
            id = format!(
                "{}{tail}",
                base.chars()
                    .take(keep)
                    .collect::<String>()
                    .trim_end_matches('-')
            );
            n += 1;
        }
        let home = self.home_of(&id);
        std::fs::create_dir_all(&home)
            .map_err(|e| format!("could not make {}: {e}", home.display()))?;
        link_shared(&self.root, &home);
        let s = Space {
            id,
            name: name.into(),
            color: color.into(),
        };
        self.spaces.push(s.clone());
        Ok(s)
    }

    pub fn rename(&mut self, id: &str, name: &str) -> Result<(), String> {
        let name = name.trim();
        if name.is_empty() {
            return Err("give the namespace a name".into());
        }
        if self
            .spaces
            .iter()
            .any(|s| s.id != id && s.name.eq_ignore_ascii_case(name))
        {
            return Err(format!("there's already a namespace called {name}"));
        }
        let s = self
            .spaces
            .iter_mut()
            .find(|s| s.id == id)
            .ok_or_else(|| format!("there's no namespace {id}"))?;
        s.name = name.into();
        Ok(())
    }

    pub fn set_color(&mut self, id: &str, color: &str) -> Result<(), String> {
        if !color_ok(color) {
            return Err(format!("{color} isn't a colour like #3a7bd5"));
        }
        let s = self
            .spaces
            .iter_mut()
            .find(|s| s.id == id)
            .ok_or_else(|| format!("there's no namespace {id}"))?;
        s.color = color.into();
        Ok(())
    }

    /// Put the namespaces in this order (ids left out keep their places after the ones given).
    pub fn reorder(&mut self, ids: &[String]) -> Result<(), String> {
        if let Some(bad) = ids.iter().find(|id| self.get(id).is_none()) {
            return Err(format!("there's no namespace {bad}"));
        }
        let mut next: Vec<Space> = Vec::new();
        for id in ids {
            if next.iter().all(|s| &s.id != id)
                && let Some(s) = self.get(id)
            {
                next.push(s.clone());
            }
        }
        for s in &self.spaces {
            if next.iter().all(|n| n.id != s.id) {
                next.push(s.clone());
            }
        }
        self.spaces = next;
        Ok(())
    }

    pub fn set_active(&mut self, id: &str) -> Result<(), String> {
        if self.get(id).is_none() {
            return Err(format!("there's no namespace {id}"));
        }
        let home = self.home_of(id);
        if id != DEFAULT {
            std::fs::create_dir_all(&home)
                .map_err(|e| format!("could not make {}: {e}", home.display()))?;
            link_shared(&self.root, &home);
        }
        self.active = id.into();
        Ok(())
    }

    /// Move namespace `id`'s folder to the trash and take it off the list (kept under `trash` for
    /// [`Registry::restore`]). Not `default`, not the one open now.
    pub fn delete(&mut self, id: &str, open_now: &str) -> Result<Trashed, String> {
        if id == DEFAULT {
            return Err("the main namespace can't be deleted (rename it instead)".into());
        }
        if id == open_now || id == self.active {
            return Err("switch to another namespace before deleting this one".into());
        }
        let at = self
            .spaces
            .iter()
            .position(|s| s.id == id)
            .ok_or_else(|| format!("there's no namespace {id}"))?;
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or_default();
        let rel = format!("{TRASH}/{id}-{secs}");
        let from = self.home_of(id);
        let to = self.root.join(DIR).join(&rel);
        if from.exists() {
            if let Some(p) = to.parent() {
                std::fs::create_dir_all(p)
                    .map_err(|e| format!("could not make {}: {e}", p.display()))?;
            }
            std::fs::rename(&from, &to)
                .map_err(|e| format!("could not move {} aside: {e}", from.display()))?;
        }
        let space = self.spaces.remove(at);
        let t = Trashed { space, dir: rel };
        self.trash.push(t.clone());
        Ok(t)
    }

    /// Bring a deleted namespace back (the last one deleted with that id), at the end of the list.
    pub fn restore(&mut self, id: &str) -> Result<Space, String> {
        let at = self
            .trash
            .iter()
            .rposition(|t| t.space.id == id)
            .ok_or_else(|| format!("there's no deleted namespace {id}"))?;
        if self.get(id).is_some() {
            return Err(format!("there's already a namespace {id}"));
        }
        let t = self.trash[at].clone();
        let from = self.root.join(DIR).join(&t.dir);
        let to = self.home_of(id);
        if to.exists() {
            return Err(format!("{} is in the way", to.display()));
        }
        if from.exists() {
            std::fs::rename(&from, &to)
                .map_err(|e| format!("could not bring {} back: {e}", from.display()))?;
        }
        self.trash.remove(at);
        self.spaces.push(t.space.clone());
        Ok(t.space)
    }
}

/// The home of namespace `id` under top home `root`.
pub fn home_in(root: &Path, id: &str) -> PathBuf {
    if id == DEFAULT {
        root.to_path_buf()
    } else {
        root.join(DIR).join(id)
    }
}

/// Whether `home` is a namespace's home other than the top one (`<top>/spaces/<id>`, a list beside it).
pub fn is_space_home(home: &Path) -> bool {
    let Some(parent) = home.parent() else {
        return false;
    };
    parent.file_name().is_some_and(|n| n == DIR)
        && parent.parent().is_some_and(|top| top.join(FILE).is_file())
}

/// Link `home`'s shared things to the top home's (`models/` made there first; anything else is linked once the
/// top home has it). Something already in `home` stays as it is. Where links can't be made (Windows without
/// the right), files are copied and folders left out (models then download again).
pub fn link_shared(root: &Path, home: &Path) {
    for d in SHARED_DIRS {
        let target = root.join(d);
        let here = home.join(d);
        if here.symlink_metadata().is_ok() {
            continue;
        }
        // models/ is made if need be (it's made on the first download anyway); the others are linked once the
        // top home has them (a whisper.cpp built there, the Python node's packages)
        let there = if *d == "models" {
            std::fs::create_dir_all(&target).is_ok()
        } else {
            target.is_dir()
        };
        if there {
            let _ = symlink_dir(&target, &here);
        }
    }
    for f in SHARED_FILES {
        let target = root.join(f);
        let here = home.join(f);
        if here.symlink_metadata().is_ok() || !target.is_file() {
            continue;
        }
        if symlink_file(&target, &here).is_err() {
            let _ = std::fs::copy(&target, &here);
        }
    }
}

#[cfg(unix)]
fn symlink_dir(target: &Path, link: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

#[cfg(unix)]
fn symlink_file(target: &Path, link: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

#[cfg(windows)]
fn symlink_dir(target: &Path, link: &Path) -> std::io::Result<()> {
    std::os::windows::fs::symlink_dir(target, link)
}

#[cfg(windows)]
fn symlink_file(target: &Path, link: &Path) -> std::io::Result<()> {
    std::os::windows::fs::symlink_file(target, link)
}

#[cfg(not(any(unix, windows)))]
fn symlink_dir(_: &Path, _: &Path) -> std::io::Result<()> {
    Err(std::io::Error::other("no links here"))
}

#[cfg(not(any(unix, windows)))]
fn symlink_file(_: &Path, _: &Path) -> std::io::Result<()> {
    Err(std::io::Error::other("no links here"))
}

/// The namespace each top home's process works in, pinned the first time it's asked.
static PINNED: Mutex<Vec<(PathBuf, String)>> = Mutex::new(Vec::new());

/// The namespace `env` picks (FUSION_NAMESPACE, PYTTS_NAMESPACE), when it picks one.
pub fn chosen(env: &crate::Env) -> Option<String> {
    crate::brand::var_names(VAR)
        .iter()
        .find_map(|n| env.non_empty(n).map(|v| v.trim().to_string()))
        .filter(|v| !v.is_empty())
}

/// The namespace this process works in under top home `root`: FUSION_NAMESPACE's when given, else the list's
/// active one when the process first asked (kept for the process's life, so a switch written meanwhile waits for
/// the restart). `default` whenever there's no list.
pub fn current(env: &crate::Env, root: &Path) -> String {
    if let Some(id) = chosen(env) {
        return id;
    }
    if !root.join(FILE).is_file() {
        return DEFAULT.into();
    }
    let mut pinned = PINNED.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, id)) = pinned.iter().find(|(r, _)| r == root) {
        return id.clone();
    }
    let id = Registry::load(root)
        .map(|r| r.active)
        .unwrap_or_else(|_| DEFAULT.into());
    pinned.push((root.to_path_buf(), id.clone()));
    id
}

/// The home this process works in under top home `root` (see [`current`]): the top home for `default` or a name
/// the list doesn't have (said nowhere: a namespace deleted under a running process keeps its folder's place).
pub fn home_for(env: &crate::Env, root: &Path) -> PathBuf {
    let id = current(env, root);
    if id == DEFAULT || !valid_id(&id) {
        return root.to_path_buf();
    }
    let mut home = home_in(root, &id);
    if !home.is_dir() {
        // a namespace picked by name in FUSION_NAMESPACE: its id
        if let Ok(r) = Registry::load(root)
            && let Some(s) = r.find(&id)
        {
            home = home_in(root, &s.id.clone());
        } else {
            let _ = std::fs::create_dir_all(&home);
        }
    }
    // (what the top home has gained since, a whisper.cpp built there, is linked as the namespace opens)
    link_shared(root, &home);
    home
}

/// An environment like `env` that works in namespace `id` of top home `root`: its home given outright, so
/// whatever reads the home (the catalogue, the indexes, the settings) reads that namespace's. For searching
/// another namespace from this process.
pub fn env_for(env: &crate::Env, root: &Path, id: &str) -> crate::Env {
    let mut e = env.clone();
    let home = home_in(root, id).to_string_lossy().into_owned();
    for n in crate::brand::var_names("HOME") {
        e.set(&n, &home);
    }
    for n in crate::brand::var_names(VAR) {
        e.set(&n, DEFAULT);
    }
    e
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let base = std::env::var_os("TMPDIR").map_or_else(std::env::temp_dir, PathBuf::from);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or_default();
        let d = base.join(format!("ns-{name}-{}-{nanos}", std::process::id()));
        let _ = std::fs::create_dir_all(&d);
        d
    }

    #[test]
    fn slugs_from_names() {
        assert_eq!(slug("Work"), "work");
        assert_eq!(slug("  My Home!  "), "my-home");
        assert_eq!(slug("Café / Shop"), "caf-shop");
        assert_eq!(slug("!!!"), "space");
        assert_eq!(slug(&"a".repeat(40)).len(), 32);
        assert!(valid_id("work-2"));
        assert!(!valid_id("Work"));
        assert!(!valid_id("../x"));
        assert!(!valid_id(""));
    }

    #[test]
    fn no_list_is_one_namespace_and_nothing_is_written() -> Result<(), String> {
        let root = temp("none");
        let r = Registry::load(&root)?;
        assert_eq!(r.active, DEFAULT);
        assert_eq!(r.spaces().len(), 1);
        assert_eq!(r.home_of(DEFAULT), root);
        assert!(!root.join(FILE).exists());
        let env = crate::Env::default();
        assert_eq!(home_for(&env, &root), root);
        let _ = std::fs::remove_dir_all(&root);
        Ok(())
    }

    #[test]
    fn make_rename_reorder_switch_delete_and_undo() -> Result<(), String> {
        let root = temp("life");
        std::fs::write(root.join("web.token"), "tok").map_err(|e| e.to_string())?;
        std::fs::write(root.join("pytts.db"), "main").map_err(|e| e.to_string())?;
        let mut r = Registry::load(&root)?;
        let work = r.create("Work", "#3a7bd5")?;
        assert_eq!(work.id, "work");
        let again = r.create("Work stuff", "")?;
        assert_eq!(again.id, "work-stuff");
        assert!(r.create("work", "").is_err(), "names are unique, any case");
        assert!(r.create("Other", "blue").is_err(), "colours are #rrggbb");
        let home = r.home_of("work");
        assert_eq!(home, root.join("spaces/work"));
        assert!(home.is_dir());
        // models and the token are the install's
        assert_eq!(
            std::fs::read_to_string(home.join("web.token"))
                .ok()
                .as_deref(),
            Some("tok")
        );
        assert!(home.join("models").is_dir());
        assert!(root.join("models").is_dir());
        // the catalogue isn't
        assert!(!home.join("pytts.db").exists());
        r.rename(DEFAULT, "Home")?;
        r.reorder(&["work".into(), DEFAULT.into()])?;
        r.set_active("work")?;
        r.save()?;
        let back = Registry::load(&root)?;
        assert_eq!(back, r);
        let ids: Vec<_> = back.spaces().iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, ["work", DEFAULT, "work-stuff"]);
        assert_eq!(back.get(DEFAULT).map(|s| s.name.as_str()), Some("Home"));
        assert_eq!(back.find("home").map(|s| s.id.as_str()), Some(DEFAULT));
        // a process pins the active one; FUSION_NAMESPACE picks another
        let env = crate::Env::default();
        assert_eq!(home_for(&env, &root), home);
        let mut picked = crate::Env::default();
        picked.set("FUSION_NAMESPACE", DEFAULT);
        assert_eq!(home_for(&picked, &root), root);
        // an env for reading another namespace from here
        let other = env_for(&env, &root, "work-stuff");
        assert_eq!(
            crate::brand::home(&other).to_string(),
            root.join("spaces/work-stuff").to_string_lossy()
        );
        // deleting: not the main one, not the open one; undone from the trash
        let mut r = back;
        assert!(r.delete(DEFAULT, "work").is_err());
        assert!(r.delete("work", "work").is_err());
        std::fs::write(r.home_of("work-stuff").join("pytts.db"), "kept")
            .map_err(|e| e.to_string())?;
        let t = r.delete("work-stuff", "work")?;
        assert!(!root.join("spaces/work-stuff").exists());
        assert!(root.join(DIR).join(&t.dir).join("pytts.db").is_file());
        r.save()?;
        let mut r = Registry::load(&root)?;
        assert_eq!(r.trash().len(), 1);
        r.restore("work-stuff")?;
        assert_eq!(
            std::fs::read_to_string(root.join("spaces/work-stuff/pytts.db"))
                .ok()
                .as_deref(),
            Some("kept")
        );
        assert!(r.trash().is_empty());
        // the main namespace's files never moved
        assert_eq!(
            std::fs::read_to_string(root.join("pytts.db"))
                .ok()
                .as_deref(),
            Some("main")
        );
        assert!(is_space_home(&root.join("spaces/work")));
        assert!(!is_space_home(&root));
        let _ = std::fs::remove_dir_all(&root);
        Ok(())
    }

    #[test]
    fn a_broken_list_is_an_error_not_overwritten() {
        let root = temp("broken");
        let _ = std::fs::write(root.join(FILE), "{not json");
        assert!(Registry::load(&root).is_err());
        // a process still starts, in the main namespace
        assert_eq!(home_for(&crate::Env::default(), &root), root);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn unknown_or_bad_entries_are_left_out() -> Result<(), String> {
        let root = temp("odd");
        let _ = std::fs::write(
            root.join(FILE),
            r##"{"active":"gone","order":["../x","work"],"spaces":{"work":{"name":"Work","color":"red"},"Bad":{}}}"##,
        );
        let r = Registry::load(&root)?;
        assert_eq!(r.active, DEFAULT);
        let ids: Vec<_> = r.spaces().iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, [DEFAULT, "work"]);
        assert_eq!(r.get("work").map(|s| s.color.as_str()), Some(""));
        let _ = std::fs::remove_dir_all(&root);
        Ok(())
    }
}
