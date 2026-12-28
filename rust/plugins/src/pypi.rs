//! Packages for the Python node (ADR-161): a pure-Python wheel fetched from PyPI by name, with what it needs,
//! checked against the SHA-256 the index gives, and unpacked into `<home>/python/packages`.
//!
//! - Only wheels tagged for any Python 3 on any computer (`py3-none-any`): a package with compiled parts can't run
//!   in the sandbox, and is refused with those words before anything is written.
//! - Nothing in a package runs while it's installed (a wheel is a zip; there is no setup script).
//! - What a package needs is read from its own `Requires-Dist`, with the markers this Python answers (3.12, WASI);
//!   its extras are left out.
//! - Each package's `RECORD` says which files are its own; taking it away removes those and nothing else.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use serde::Serialize;
use serde_json::Value;

use crate::python::{packages_dir, sha256_hex};

/// Where packages come from.
pub const INDEX: &str = "https://pypi.org/pypi";
/// The Python the packages must run on.
const PYTHON: [u64; 2] = [3, 12];
const MAX_WHEEL: u64 = 64 << 20;
const MAX_UNPACKED: u64 = 256 << 20;
/// The most packages one install brings in (what it needs, and what those need).
const MAX_PACKAGES: usize = 40;

/// A package that is there.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Package {
    pub name: String,
    pub version: String,
    pub summary: String,
}

/// A name as the index compares them: lower case, runs of `-`, `_` and `.` as one `-`.
fn normal(name: &str) -> String {
    let mut out = String::new();
    for c in name.trim().chars() {
        if matches!(c, '-' | '_' | '.') {
            if !out.ends_with('-') {
                out.push('-');
            }
        } else {
            out.push(c.to_ascii_lowercase());
        }
    }
    out
}

/// A release's numbers (`2.31.0` → [2, 31, 0]); None for a pre-release or a development one.
fn release(v: &str) -> Option<Vec<u64>> {
    let v = v.trim();
    let v = v.split_once('+').map_or(v, |(a, _)| a);
    let v = v.split_once(".post").map_or(v, |(a, _)| a);
    v.split('.').map(|p| p.parse().ok()).collect()
}

fn cmp(a: &[u64], b: &[u64]) -> std::cmp::Ordering {
    let at = |v: &[u64], i: usize| v.get(i).copied().unwrap_or(0);
    (0..a.len().max(b.len()))
        .map(|i| at(a, i).cmp(&at(b, i)))
        .find(|o| o.is_ne())
        .unwrap_or(std::cmp::Ordering::Equal)
}

/// Whether a version meets a specifier (`>=1.2,<3,!=2.0.*`, `~=1.4`); one that doesn't read is met by nothing.
fn meets(version: &[u64], spec: &str) -> bool {
    spec.split(',')
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .all(|part| {
            let Some((op, v)) = ["~=", "===", "==", ">=", "<=", "!=", ">", "<"]
                .iter()
                .find_map(|op| part.strip_prefix(op).map(|v| (*op, v.trim())))
            else {
                return false;
            };
            let (v, any) = v.strip_suffix(".*").map_or((v, false), |v| (v, true));
            let Some(want) = release(v) else {
                return false;
            };
            let head = |n: usize| (0..n).all(|i| version.get(i).copied().unwrap_or(0) == want[i]);
            let o = cmp(version, &want);
            match op {
                "~=" => o.is_ge() && want.len() > 1 && head(want.len() - 1),
                "==" | "===" if any => head(want.len()),
                "!=" if any => !head(want.len()),
                "==" | "===" => o.is_eq(),
                "!=" => !o.is_eq(),
                ">=" => o.is_ge(),
                "<=" => o.is_le(),
                ">" => o.is_gt(),
                _ => o.is_lt(),
            }
        })
}

/// What was asked for: `python-dateutil`, `requests>=2.31,<3`, `idna==3.7`.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Want {
    name: String,
    spec: String,
}

fn want(text: &str) -> Result<Want, String> {
    let text = text.trim();
    let end = text
        .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')))
        .unwrap_or(text.len());
    let (name, rest) = text.split_at(end);
    let ok = name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && name.ends_with(|c: char| c.is_ascii_alphanumeric())
        && name.len() <= 100;
    if !ok {
        return Err(format!("`{text}` isn't a package's name"));
    }
    // `name[extra] (>=1.0)`: the extras are left out, the brackets of old metadata taken off
    let rest = rest.trim();
    let rest = match rest.strip_prefix('[') {
        Some(r) => r.split_once(']').map_or("", |(_, r)| r),
        None => rest,
    };
    let spec: String = rest
        .chars()
        .filter(|c| !c.is_whitespace() && !matches!(c, '(' | ')'))
        .collect();
    let starts = spec.is_empty() || spec.starts_with(['=', '>', '<', '!', '~']);
    if !starts {
        return Err(format!(
            "`{text}`: say a package's name, with a version if you need one (idna==3.7)"
        ));
    }
    Ok(Want {
        name: normal(name),
        spec,
    })
}

/// Whether a dependency's marker holds here (`python_version < "3.8" and sys_platform == "win32"`).
fn marker_holds(marker: &str) -> bool {
    let one = |atom: &str| -> bool {
        let atom = atom.trim().trim_matches(['(', ')']).trim();
        let ops = ["==", "!=", ">=", "<=", "~=", ">", "<", " not in ", " in "];
        let Some((op, at)) = ops
            .iter()
            .filter_map(|o| atom.find(o).map(|i| (*o, i)))
            .min_by_key(|(o, i)| (*i, std::cmp::Reverse(o.len())))
        else {
            return true;
        };
        let clean = |s: &str| s.trim().trim_matches(['"', '\'']).to_string();
        let (left, right) = (clean(&atom[..at]), clean(&atom[at + op.len()..]));
        let here = match left.as_str() {
            "python_version" | "python_full_version" => {
                return meets(&[PYTHON[0], PYTHON[1]], &format!("{op}{right}"));
            }
            "sys_platform" => "wasi",
            "os_name" => "posix",
            "platform_system" | "platform_machine" => "",
            "implementation_name" => "cpython",
            "platform_python_implementation" => "CPython",
            // an extra nobody asked for
            _ => return false,
        };
        match op {
            "==" => here == right,
            "!=" => here != right,
            " in " => !here.is_empty() && right.contains(here),
            " not in " => here.is_empty() || !right.contains(here),
            _ => false,
        }
    };
    marker.split(" or ").any(|all| all.split(" and ").all(one))
}

fn get(url: &str, cap: u64) -> Result<Vec<u8>, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(120)))
        .tls_config(
            ureq::tls::TlsConfig::builder()
                .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                .build(),
        )
        .build()
        .into();
    let resp = agent
        .get(url)
        .call()
        .map_err(|e| format!("{url} didn't answer: {e}"))?;
    let status = resp.status().as_u16();
    if status == 404 {
        return Err("there's no such package".into());
    }
    if !(200..300).contains(&status) {
        return Err(format!("{url} answered {status}"));
    }
    let mut buf = Vec::new();
    resp.into_body()
        .into_reader()
        .take(cap + 1)
        .read_to_end(&mut buf)
        .map_err(|e| format!("{url}: the download stopped: {e}"))?;
    if buf.len() as u64 > cap {
        return Err(format!("{url} is over {} MB", cap >> 20));
    }
    Ok(buf)
}

fn get_json(url: &str) -> Result<Value, String> {
    serde_json::from_slice(&get(url, 64 << 20)?).map_err(|e| format!("{url}: {e}"))
}

struct Chosen {
    version: String,
    url: String,
    sha256: String,
}

/// The newest release that fits: a pure-Python wheel this Python takes.
fn choose(info: &Value, want: &Want) -> Result<Chosen, String> {
    let mut best: Option<(Vec<u64>, Chosen)> = None;
    let mut fits = false;
    for (v, files) in info["releases"].as_object().into_iter().flatten() {
        let Some(n) = release(v) else { continue };
        if !meets(&n, &want.spec) {
            continue;
        }
        fits = true;
        let file = files.as_array().into_iter().flatten().find(|f| {
            let name = f["filename"].as_str().unwrap_or("");
            let tag = name
                .strip_suffix("-none-any.whl")
                .and_then(|n| n.rsplit('-').next())
                .unwrap_or("");
            let python = f["requires_python"].as_str().unwrap_or("");
            tag.split('.').any(|t| t == "py3")
                && f["yanked"].as_bool() != Some(true)
                && (python.is_empty() || meets(&PYTHON, python))
        });
        let Some(f) = file else { continue };
        if best.as_ref().is_none_or(|(b, _)| cmp(&n, b).is_gt()) {
            best = Some((
                n,
                Chosen {
                    version: v.clone(),
                    url: f["url"].as_str().unwrap_or("").to_string(),
                    sha256: f["digests"]["sha256"].as_str().unwrap_or("").to_string(),
                },
            ));
        }
    }
    match best {
        Some((_, c)) => Ok(c),
        None if fits => Err(format!(
            "`{}` has compiled parts, and the Python node runs pure Python only",
            want.name
        )),
        None => Err(format!("no release of `{}` fits {}", want.name, want.spec)),
    }
}

/// `text` (`idna`, `requests>=2.31`) and what it needs, fetched and put in the home's packages. The packages that
/// came in; those already there that fit are left as they are. Nothing is written unless everything was found.
pub fn install(home: &Path, text: &str) -> Result<Vec<Package>, String> {
    install_from(home, text, INDEX)
}

/// [`install`] from another index (tests).
pub fn install_from(home: &Path, text: &str, index: &str) -> Result<Vec<Package>, String> {
    let first = want(text)?;
    let there: BTreeMap<String, String> = list(home)
        .into_iter()
        .map(|p| (normal(&p.name), p.version))
        .collect();
    let mut todo = vec![first.clone()];
    let mut seen = BTreeSet::new();
    let mut wheels: Vec<(String, Vec<u8>)> = Vec::new();
    while let Some(w) = todo.pop() {
        if !seen.insert(w.name.clone()) {
            continue;
        }
        if seen.len() > MAX_PACKAGES {
            return Err(format!("`{text}` needs more than {MAX_PACKAGES} packages"));
        }
        let asked = w.name == first.name;
        let fits = there
            .get(&w.name)
            .and_then(|v| release(v))
            .is_some_and(|v| meets(&v, &w.spec));
        if fits && !asked {
            continue;
        }
        let named = |e: String| format!("{}: {e}", w.name);
        let info = get_json(&format!("{index}/{}/json", w.name)).map_err(named)?;
        let c = choose(&info, &w)?;
        let https = c.url.starts_with("https://") || index != INDEX;
        if !https || c.sha256.len() != 64 {
            return Err(named("the index gives no checked address for it".into()));
        }
        let bytes = get(&c.url, MAX_WHEEL).map_err(named)?;
        if !sha256_hex(&bytes).eq_ignore_ascii_case(&c.sha256) {
            return Err(named(
                "the download doesn't match the index's checksum, so it wasn't used".into(),
            ));
        }
        for need in needs_of(&bytes).map_err(named)? {
            todo.push(need);
        }
        log::info!("python: {} {} fetched", w.name, c.version);
        wheels.push((w.name.clone(), bytes));
    }
    let dir = packages_dir(home);
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    for (name, bytes) in &wheels {
        if there.contains_key(name) {
            remove(home, name)?;
        }
        unpack(bytes, &dir).map_err(|e| format!("{name}: {e}"))?;
    }
    let names: BTreeSet<&String> = wheels.iter().map(|(n, _)| n).collect();
    Ok(list(home)
        .into_iter()
        .filter(|p| names.contains(&normal(&p.name)))
        .collect())
}

type Wheel<'a> = zip::ZipArchive<std::io::Cursor<&'a [u8]>>;

fn open(bytes: &[u8]) -> Result<Wheel<'_>, String> {
    zip::ZipArchive::new(std::io::Cursor::new(bytes)).map_err(|e| format!("it isn't a wheel: {e}"))
}

/// What a wheel needs, by its `METADATA`; Err when it holds compiled code.
fn needs_of(bytes: &[u8]) -> Result<Vec<Want>, String> {
    let mut zip = open(bytes)?;
    let mut meta = String::new();
    for i in 0..zip.len() {
        let mut f = zip.by_index(i).map_err(|e| e.to_string())?;
        let name = f.name().map(|n| n.to_string()).unwrap_or_default();
        if [".so", ".pyd", ".dylib", ".dll"]
            .iter()
            .any(|e| name.ends_with(e))
        {
            return Err("it has compiled parts, and the Python node runs pure Python only".into());
        }
        if name.ends_with(".dist-info/METADATA") {
            (&mut f)
                .take(4 << 20)
                .read_to_string(&mut meta)
                .map_err(|e| format!("its METADATA: {e}"))?;
        }
    }
    let head = meta.split("\n\n").next().unwrap_or("");
    let mut out = Vec::new();
    for l in head.lines() {
        let Some(need) = l.trim_end().strip_prefix("Requires-Dist:") else {
            continue;
        };
        let (what, marker) = need.split_once(';').unwrap_or((need, ""));
        if marker.trim().is_empty() || marker_holds(marker) {
            out.push(want(what)?);
        }
    }
    Ok(out)
}

fn unpack(bytes: &[u8], to: &Path) -> Result<(), String> {
    let mut zip = open(bytes)?;
    let mut total = 0u64;
    for i in 0..zip.len() {
        let mut f = zip.by_index(i).map_err(|e| e.to_string())?;
        let rel = f
            .enclosed_name()
            .ok_or("a file of it leads out of the packages folder")?;
        if f.is_symlink() {
            return Err("it holds a link".into());
        }
        // scripts and data files for a real Python's folders: there are none here
        let top = rel.components().next().map(|c| c.as_os_str().to_owned());
        if f.is_dir() || top.is_some_and(|t| t.to_string_lossy().ends_with(".data")) {
            continue;
        }
        total += f.size();
        if total > MAX_UNPACKED {
            return Err(format!("it unpacks to over {} MB", MAX_UNPACKED >> 20));
        }
        let out = to.join(rel);
        if let Some(p) = out.parent() {
            std::fs::create_dir_all(p).map_err(|e| format!("{}: {e}", p.display()))?;
        }
        let mut w = std::fs::File::create(&out).map_err(|e| format!("{}: {e}", out.display()))?;
        std::io::copy(&mut (&mut f).take(MAX_UNPACKED), &mut w)
            .map_err(|e| format!("{}: {e}", out.display()))?;
    }
    Ok(())
}

/// The `*.dist-info` folders, each with the package it says it is.
fn infos(home: &Path) -> Vec<(PathBuf, Package)> {
    let mut out: Vec<(PathBuf, Package)> = std::fs::read_dir(packages_dir(home))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "dist-info"))
        .filter_map(|p| {
            let meta = std::fs::read_to_string(p.join("METADATA")).ok()?;
            let head = meta.split("\n\n").next()?.to_string();
            let field = |k: &str| {
                head.lines()
                    .find_map(|l| l.strip_prefix(k))
                    .map(|v| v.trim().to_string())
            };
            let package = Package {
                name: field("Name:")?,
                version: field("Version:").unwrap_or_default(),
                summary: field("Summary:").unwrap_or_default(),
            };
            Some((p, package))
        })
        .collect();
    out.sort_by_key(|(_, p)| normal(&p.name));
    out
}

/// The packages that are there, by name (ones copied in by hand without their `.dist-info` aren't listed).
pub fn list(home: &Path) -> Vec<Package> {
    infos(home).into_iter().map(|(_, p)| p).collect()
}

/// A package's own files taken away; false when it isn't there.
pub fn remove(home: &Path, name: &str) -> Result<bool, String> {
    let dir = packages_dir(home);
    let want = normal(name);
    let Some((info, _)) = infos(home)
        .into_iter()
        .find(|(_, p)| normal(&p.name) == want)
    else {
        return Ok(false);
    };
    let record = std::fs::read_to_string(info.join("RECORD")).unwrap_or_default();
    let mut folders = BTreeSet::new();
    for line in record.lines() {
        let rel = Path::new(line.split(',').next().unwrap_or("").trim_matches('"'));
        let plain = rel.components().all(|c| matches!(c, Component::Normal(_)));
        if !plain || rel.as_os_str().is_empty() {
            continue;
        }
        let file = dir.join(rel);
        match std::fs::remove_file(&file) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("{}: {e}", file.display())),
        }
        let mut up = rel.parent();
        while let Some(p) = up.filter(|p| !p.as_os_str().is_empty()) {
            folders.insert(p.to_path_buf());
            up = p.parent();
        }
    }
    // the folders it leaves empty, the deepest first
    for f in folders.iter().rev() {
        let _ = std::fs::remove_dir(dir.join(f));
    }
    if info.is_dir() {
        std::fs::remove_dir_all(&info).map_err(|e| format!("{}: {e}", info.display()))?;
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_and_specifiers() {
        let v = |s: &str| release(s).unwrap_or_default();
        assert!(meets(&v("2.31.0"), ">=2.31,<3"));
        assert!(!meets(&v("3.0"), ">=2.31,<3"));
        assert!(meets(&v("1.4.5"), "~=1.4"));
        assert!(!meets(&v("2.0"), "~=1.4"));
        assert!(meets(&v("1.4.5"), "==1.4.*"));
        assert!(!meets(&v("1.4.5"), "!=1.4.*"));
        assert!(meets(&v("1.0"), "==1"));
        assert!(meets(&[3, 12], ">=3.8, !=3.9.7"));
        assert_eq!(release("2.0rc1"), None);
        assert_eq!(release("2.0.dev3"), None);
        assert_eq!(release("1.2.post1"), Some(vec![1, 2]));
    }

    #[test]
    fn what_was_asked_for() {
        let w = |t: &str| want(t).map(|w| (w.name, w.spec));
        assert_eq!(
            w("Python_Dateutil"),
            Ok(("python-dateutil".into(), "".into()))
        );
        assert_eq!(
            w(" requests[socks] (>=2.31, <3) "),
            Ok(("requests".into(), ">=2.31,<3".into()))
        );
        for bad in ["", "../x", "a b", "https://x.org/a.whl", "-r file"] {
            assert!(want(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn markers_this_python_answers() {
        assert!(marker_holds("python_version >= \"3.8\""));
        assert!(!marker_holds("python_version < '3.11'"));
        assert!(!marker_holds("extra == 'dev'"));
        assert!(!marker_holds("python_version >= '3.8' and extra == 'x'"));
        assert!(!marker_holds("sys_platform == 'win32'"));
        assert!(marker_holds("sys_platform != 'win32' or extra == 'x'"));
    }
}
