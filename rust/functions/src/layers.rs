//! Layers (Lambda's): shared code and libraries a function takes besides its own, kept once and used by many.
//!
//! A layer is a folder, `<home>/functions/.layers/<name>/`: `layer.json` (its description, the runtimes it's made
//! for, a version counted up on each new content) and `content/` (the layer's .zip, unpacked). A function names up
//! to five in `function.json`'s `layers`; when its sandbox starts, their contents are laid one over the other, in
//! that order (a later layer's file wins), into the function's own `opt/` and mounted read-only at `/opt`, where
//! Lambda puts them: AWS's images already look there (`/opt/python`, `/opt/nodejs/node_modules`, `/opt/bin`,
//! `/opt/lib`, `/opt/java/lib`, `/opt/ruby/gems`, …). A layer's content changing gives its functions a fresh sandbox.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::store::{self, Function};

/// The most layers a function may use (Lambda's limit).
pub const MAX_PER_FUNCTION: usize = 5;
/// Where a function's layers are inside its sandbox.
pub const GUEST_OPT: &str = "/opt";

/// `layer.json`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Layer {
    /// For people.
    pub description: String,
    /// The runtime ids it's made for (`python3.12`, …); empty: any.
    pub compatible_runtimes: Vec<String>,
    /// Counted up each time its content is replaced (Lambda's layer version; only the latest is kept here).
    pub version: u32,
}

/// The folder of all layers.
pub fn root(home: &Path) -> PathBuf {
    store::root(home).join(".layers")
}

/// A layer's folder.
pub fn dir(home: &Path, name: &str) -> PathBuf {
    root(home).join(name)
}

/// Its files.
pub fn content_dir(home: &Path, name: &str) -> PathBuf {
    dir(home, name).join("content")
}

/// The layer's name from what a function or a caller gives: `name`, `name:version`, or a layer ARN
/// (`arn:aws:lambda:<region>:<account>:layer:<name>[:<version>]`). The version is ignored: one is kept.
pub fn bare_name(given: &str) -> &str {
    let g = given.trim();
    let g = match g.split_once(":layer:") {
        Some((head, rest)) if head.starts_with("arn:") => rest,
        _ => g,
    };
    g.split(':').next().unwrap_or(g)
}

/// Whether a name is one Lambda accepts for a layer (letters, digits, - and _, up to 64 here).
pub fn check_name(name: &str) -> Result<(), String> {
    let ok = !name.is_empty()
        && name.len() <= 64
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    if ok {
        Ok(())
    } else {
        Err(format!(
            "\"{name}\" isn't a layer name: use letters, digits, - and _ (up to 64)"
        ))
    }
}

/// The layer of this name.
pub fn get(home: &Path, name: &str) -> Result<Layer, String> {
    check_name(name)?;
    let p = dir(home, name).join("layer.json");
    let text = std::fs::read_to_string(&p).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            format!("there's no layer called {name}")
        } else {
            format!("{}: {e}", p.display())
        }
    })?;
    serde_json::from_str(&text).map_err(|e| format!("{}: {e}", p.display()))
}

/// Whether a layer of this name exists.
pub fn exists(home: &Path, name: &str) -> bool {
    check_name(name).is_ok() && dir(home, name).join("layer.json").is_file()
}

/// Every layer, by name.
pub fn list(home: &Path) -> Vec<(String, Result<Layer, String>)> {
    let mut out: Vec<(String, Result<Layer, String>)> = std::fs::read_dir(root(home))
        .map(|rd| {
            rd.filter_map(Result::ok)
                .filter(|e| e.path().join("layer.json").is_file())
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| check_name(n).is_ok())
                .map(|n| {
                    let l = get(home, &n);
                    (n, l)
                })
                .collect()
        })
        .unwrap_or_default();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

/// Saves `layer.json` (its description and runtimes; the version is kept as it is).
pub fn save(home: &Path, name: &str, l: &Layer) -> Result<Layer, String> {
    check_name(name)?;
    for r in &l.compatible_runtimes {
        if crate::runtimes::find(r).is_none() {
            return Err(format!(
                "the runtime \"{r}\" isn't one Fusion runs; use one of {}",
                crate::runtimes::ids()
            ));
        }
    }
    let mut l = l.clone();
    l.version = get(home, name).map_or(0, |old| old.version);
    write(home, name, &l)?;
    Ok(l)
}

fn write(home: &Path, name: &str, l: &Layer) -> Result<(), String> {
    let d = dir(home, name);
    std::fs::create_dir_all(d.join("content")).map_err(|e| format!("{}: {e}", d.display()))?;
    let body = serde_json::to_string_pretty(l).map_err(|e| e.to_string())?;
    let tmp = d.join("layer.json.new");
    std::fs::write(&tmp, body + "\n").map_err(|e| format!("{}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, d.join("layer.json")).map_err(|e| format!("{}: {e}", d.display()))
}

/// Replaces the layer's content with a .zip (as Lambda takes one: `python/…`, `nodejs/node_modules/…`, `bin/…`),
/// making the layer when it's new. Its version goes up by one.
pub fn put_zip(home: &Path, name: &str, zip_bytes: &[u8]) -> Result<(Layer, usize), String> {
    check_name(name)?;
    let fresh = dir(home, name).join("content.new");
    let n = store::unpack(zip_bytes, &fresh)?;
    swap(home, name, &fresh)?;
    Ok((bump(home, name)?, n))
}

/// Replaces the layer's content with a copy of a folder.
pub fn put_dir(home: &Path, name: &str, from: &Path) -> Result<(Layer, usize), String> {
    check_name(name)?;
    if !from.is_dir() {
        return Err(format!("{} isn't a folder", from.display()));
    }
    let fresh = dir(home, name).join("content.new");
    let _ = std::fs::remove_dir_all(&fresh);
    let n = store::copy_tree(from, &fresh)?;
    swap(home, name, &fresh)?;
    Ok((bump(home, name)?, n))
}

fn bump(home: &Path, name: &str) -> Result<Layer, String> {
    let mut l = get(home, name).unwrap_or_default();
    l.version += 1;
    write(home, name, &l)?;
    Ok(l)
}

fn swap(home: &Path, name: &str, fresh: &Path) -> Result<(), String> {
    let content = content_dir(home, name);
    let old = dir(home, name).join("content.old");
    let _ = std::fs::remove_dir_all(&old);
    if content.exists() {
        std::fs::rename(&content, &old).map_err(|e| format!("{}: {e}", content.display()))?;
    }
    std::fs::rename(fresh, &content).map_err(|e| format!("{}: {e}", content.display()))?;
    let _ = std::fs::remove_dir_all(&old);
    Ok(())
}

/// The functions that use the layer.
pub fn used_by(home: &Path, name: &str) -> Vec<String> {
    store::list(home)
        .into_iter()
        .filter(|(_, f)| {
            f.as_ref()
                .is_ok_and(|f| f.layers.iter().any(|l| bare_name(l) == name))
        })
        .map(|(n, _)| n)
        .collect()
}

/// Removes the layer, unless a function still uses it.
pub fn remove(home: &Path, name: &str) -> Result<(), String> {
    check_name(name)?;
    let d = dir(home, name);
    if !d.join("layer.json").is_file() {
        return Err(format!("there's no layer called {name}"));
    }
    let users = used_by(home, name);
    if !users.is_empty() {
        return Err(format!(
            "the layer {name} is used by {}: take it out of their settings first",
            users.join(", ")
        ));
    }
    std::fs::remove_dir_all(&d).map_err(|e| format!("{}: {e}", d.display()))
}

/// What's wrong with a function's list of layers, said plainly.
pub fn check_for(home: &Path, f: &Function) -> Result<(), String> {
    if f.layers.len() > MAX_PER_FUNCTION {
        return Err(format!(
            "a function may use at most {MAX_PER_FUNCTION} layers; it names {}",
            f.layers.len()
        ));
    }
    for given in &f.layers {
        let name = bare_name(given);
        let l = get(home, name).map_err(|_| {
            format!("the function uses the layer {name}, and there's no layer called that; add it under Functions › Layers")
        })?;
        if !l.compatible_runtimes.is_empty() && !l.compatible_runtimes.contains(&f.runtime) {
            return Err(format!(
                "the layer {name} is made for {}, not {}",
                l.compatible_runtimes.join(", "),
                f.runtime
            ));
        }
    }
    Ok(())
}

/// The function's own `opt/`: its layers' contents laid over each other in order, mounted at `/opt`.
pub fn opt_dir(home: &Path, function: &str) -> PathBuf {
    store::dir(home, function).join("opt")
}

/// Lays the function's layers into its `opt/` afresh (None: it uses none, and any old `opt/` is removed).
pub fn build_opt(home: &Path, function: &str, f: &Function) -> Result<Option<PathBuf>, String> {
    let opt = opt_dir(home, function);
    let fresh = store::dir(home, function).join("opt.new");
    let _ = std::fs::remove_dir_all(&fresh);
    if f.layers.is_empty() {
        let _ = std::fs::remove_dir_all(&opt);
        return Ok(None);
    }
    check_for(home, f)?;
    std::fs::create_dir_all(&fresh).map_err(|e| format!("{}: {e}", fresh.display()))?;
    for given in &f.layers {
        let src = content_dir(home, bare_name(given));
        if src.is_dir() {
            store::copy_tree(&src, &fresh)?;
        }
    }
    let _ = std::fs::remove_dir_all(&opt);
    std::fs::rename(&fresh, &opt).map_err(|e| format!("{}: {e}", opt.display()))?;
    Ok(Some(opt))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn home(tag: &str) -> PathBuf {
        let base = std::env::var_os("TMPDIR").map_or_else(std::env::temp_dir, PathBuf::from);
        let d = base.join(format!("ffn-layers-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let _ = std::fs::create_dir_all(&d);
        d
    }

    fn zip_of(files: &[(&str, &str)]) -> Vec<u8> {
        use std::io::Write as _;
        let mut buf = std::io::Cursor::new(Vec::new());
        {
            let mut z = zip::ZipWriter::new(&mut buf);
            for (p, t) in files {
                let _ = z.start_file(*p, zip::write::SimpleFileOptions::default());
                let _ = z.write_all(t.as_bytes());
            }
            let _ = z.finish();
        }
        buf.into_inner()
    }

    #[test]
    fn names_come_bare_from_layer_arns() {
        assert_eq!(bare_name("pandas"), "pandas");
        assert_eq!(bare_name("pandas:3"), "pandas");
        assert_eq!(
            bare_name("arn:aws:lambda:eu-west-1:123456789012:layer:pandas:3"),
            "pandas"
        );
        assert!(check_name("../x").is_err());
    }

    #[test]
    fn layers_lay_over_each_other_in_order_into_opt() {
        let h = home("opt");
        let (l, n) = put_zip(
            &h,
            "base",
            &zip_of(&[("python/shared.py", "A = 1\n"), ("bin/tool", "v1")]),
        )
        .unwrap_or_default();
        assert_eq!((l.version, n), (1, 2));
        let (l, _) = put_zip(
            &h,
            "base",
            &zip_of(&[("python/shared.py", "A = 2\n"), ("bin/tool", "v1")]),
        )
        .unwrap_or_default();
        assert_eq!(l.version, 2, "a new content is a new version");
        let _ = put_zip(&h, "patch", &zip_of(&[("bin/tool", "v2")]));
        let mut f = Function {
            layers: vec![
                "base".into(),
                "arn:aws:lambda:us-east-1:123456789012:layer:patch:1".into(),
            ],
            ..Function::default()
        };
        assert!(store::save(&h, "fn", &f).is_ok());
        let opt = build_opt(&h, "fn", &f).ok().flatten().unwrap_or_default();
        assert_eq!(
            std::fs::read_to_string(opt.join("python/shared.py")).unwrap_or_default(),
            "A = 2\n"
        );
        assert_eq!(
            std::fs::read_to_string(opt.join("bin/tool")).unwrap_or_default(),
            "v2",
            "the later layer wins"
        );
        // in use: not removed
        assert!(remove(&h, "patch").is_err_and(|e| e.contains("used by fn")));
        // runtimes it's made for
        let _ = save(
            &h,
            "node-only",
            &Layer {
                compatible_runtimes: vec!["nodejs22.x".into()],
                ..Layer::default()
            },
        );
        f.layers = vec!["node-only".into()];
        assert!(check_for(&h, &f).is_err_and(|e| e.contains("made for nodejs22.x")));
        f.layers = vec!["missing".into()];
        assert!(check_for(&h, &f).is_err_and(|e| e.contains("no layer called that")));
        f.layers = (0..6).map(|i| format!("l{i}")).collect();
        assert!(check_for(&h, &f).is_err_and(|e| e.contains("at most 5")));
        // none: no opt
        f.layers.clear();
        assert!(build_opt(&h, "fn", &f).is_ok_and(|o| o.is_none()));
        assert!(!opt_dir(&h, "fn").exists());
        assert!(
            save(
                &h,
                "bad",
                &Layer {
                    compatible_runtimes: vec!["cobol".into()],
                    ..Layer::default()
                }
            )
            .is_err()
        );
        let _ = std::fs::remove_dir_all(&h);
    }
}
