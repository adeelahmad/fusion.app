//! Functions as files (ADR-106): `<home>/functions/<name>/function.json` says how it runs, `code/` holds the code as
//! a Lambda deployment package would (unzipped). Nothing else keeps them: copy the folder and the function goes too.

use std::collections::BTreeMap;
use std::io::Read as _;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use crate::runtimes;

/// The most a function's memory and time may be (Lambda's own limits).
pub const MAX_MEMORY_MB: u32 = 10_240;
pub const MAX_TIMEOUT_S: u32 = 900;
/// The most a deployment package may unpack to here (Lambda's is 250 MB; a sandbox has room for more).
pub const MAX_CODE_BYTES: u64 = 1 << 30;

/// What a function may reach.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Net {
    /// `"none"`: nothing outside (it still answers its invocations).
    #[default]
    #[serde(with = "none_text")]
    None,
    /// `["api.example.com"]`: HTTPS to these domains and their subdomains only.
    Https(Vec<String>),
}

mod none_text {
    use serde::{Deserialize as _, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str("none")
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<(), D::Error> {
        let t = String::deserialize(d)?;
        if t == "none" || t.is_empty() {
            Ok(())
        } else {
            Err(serde::de::Error::custom(format!(
                "net is \"none\" or a list of HTTPS hosts, not \"{t}\""
            )))
        }
    }
}

/// `function.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Function {
    /// AWS's runtime id (`python3.12`, `nodejs22.x`, `provided.al2023`, …).
    pub runtime: String,
    /// AWS's handler (`app.handler`).
    pub handler: String,
    /// Memory in MB (Lambda's 128..10240). The sandbox gets at least 256.
    pub memory_mb: u32,
    /// The time one invocation may take, in seconds (1..900).
    pub timeout_s: u32,
    /// Environment variables the function sees.
    pub env: BTreeMap<String, String>,
    pub net: Net,
    /// Where its sandbox runs (ADR-100): `""` (Settings › Sandboxes), `here`, `node:<id>`.
    pub run_on: String,
    /// For people.
    pub description: String,
    /// How long a warm sandbox waits for the next invocation before it stops, in seconds (0: 300).
    pub idle_s: u32,
    /// Its layers (up to 5, by name or layer ARN), laid over each other in this order at `/opt` ([`crate::layers`]).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub layers: Vec<String>,
    /// How many sandboxes it may have at once, so how many invocations run side by side (1..[`MAX_CONCURRENCY`]);
    /// more wait their turn.
    #[serde(skip_serializing_if = "is_one")]
    pub concurrency: u32,
    /// How many times an asynchronous invocation (`Event`) that failed is run again (0..2, Lambda's own limit).
    #[serde(skip_serializing_if = "is_two")]
    pub event_retries: u32,
}

/// The most sandboxes one function may have: each is a VM with the function's memory on one person's machine.
pub const MAX_CONCURRENCY: u32 = 20;
/// The most times an `Event` invocation is run again, Lambda's own limit (and its default).
pub const MAX_EVENT_RETRIES: u32 = 2;

// (left out of function.json when they're the defaults, so folders written before these fields read the same)
#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde calls it with a reference"
)]
fn is_one(n: &u32) -> bool {
    *n == 1
}

#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde calls it with a reference"
)]
fn is_two(n: &u32) -> bool {
    *n == MAX_EVENT_RETRIES
}

impl Default for Function {
    fn default() -> Function {
        Function {
            runtime: "python3.12".into(),
            handler: "app.handler".into(),
            memory_mb: 512,
            timeout_s: 30,
            env: BTreeMap::new(),
            net: Net::None,
            run_on: String::new(),
            description: String::new(),
            idle_s: 0,
            layers: Vec::new(),
            concurrency: 1,
            event_retries: MAX_EVENT_RETRIES,
        }
    }
}

impl Function {
    /// What's wrong with it, said plainly.
    pub fn check(&self) -> Result<(), String> {
        let Some(rt) = runtimes::find(&self.runtime) else {
            return Err(format!(
                "the runtime \"{}\" isn't one Fusion runs; use one of {}",
                self.runtime,
                runtimes::ids()
            ));
        };
        if self.handler.trim().is_empty() && !rt.custom() {
            return Err(format!(
                "the function needs a handler, such as {}",
                rt.handler_hint
            ));
        }
        if !(128..=MAX_MEMORY_MB).contains(&self.memory_mb) {
            return Err(format!(
                "memory is {} MB; it must be from 128 to {MAX_MEMORY_MB} MB",
                self.memory_mb
            ));
        }
        if !(1..=MAX_TIMEOUT_S).contains(&self.timeout_s) {
            return Err(format!(
                "the time limit is {} s; it must be from 1 to {MAX_TIMEOUT_S} s",
                self.timeout_s
            ));
        }
        if !(1..=MAX_CONCURRENCY).contains(&self.concurrency) {
            return Err(format!(
                "sandboxes at once is {}; it must be from 1 to {MAX_CONCURRENCY}",
                self.concurrency
            ));
        }
        if self.event_retries > MAX_EVENT_RETRIES {
            return Err(format!(
                "retries for background calls is {}; it must be from 0 to {MAX_EVENT_RETRIES}",
                self.event_retries
            ));
        }
        for k in self.env.keys() {
            let ok = !k.is_empty()
                && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                && !k.starts_with(|c: char| c.is_ascii_digit());
            if !ok {
                return Err(format!(
                    "the environment variable name \"{k}\" isn't valid (letters, digits and _)"
                ));
            }
            if RESERVED.contains(&k.as_str()) {
                return Err(format!(
                    "the environment variable {k} is set by the runtime; pick another name"
                ));
            }
        }
        if let Net::Https(https) = &self.net {
            for h in https {
                if h.is_empty() || h.contains(['/', ':', ' ']) {
                    return Err(format!(
                        "\"{h}\" isn't a domain; give names such as api.example.com"
                    ));
                }
            }
        }
        Ok(())
    }

    /// The runtime (checked by [`Function::check`]).
    pub fn rt(&self) -> Result<&'static runtimes::Runtime, String> {
        runtimes::find(&self.runtime).ok_or_else(|| {
            format!(
                "the runtime \"{}\" isn't one Fusion runs; use one of {}",
                self.runtime,
                runtimes::ids()
            )
        })
    }

    /// How many sandboxes it may have at once.
    pub fn sandboxes(&self) -> usize {
        self.concurrency.clamp(1, MAX_CONCURRENCY) as usize
    }

    /// How long a warm sandbox waits, in seconds.
    pub fn idle(&self) -> u32 {
        if self.idle_s == 0 { 300 } else { self.idle_s }
    }
}

/// Variables the runtime sets itself (Lambda's reserved names).
pub const RESERVED: &[&str] = &[
    "_HANDLER",
    "AWS_EXECUTION_ENV",
    "AWS_LAMBDA_FUNCTION_NAME",
    "AWS_LAMBDA_FUNCTION_MEMORY_SIZE",
    "AWS_LAMBDA_FUNCTION_VERSION",
    "AWS_LAMBDA_FUNCTION_TIMEOUT",
    "AWS_LAMBDA_RUNTIME_API",
    "LAMBDA_TASK_ROOT",
    "LAMBDA_RUNTIME_DIR",
];

/// The folder of all functions.
pub fn root(home: &Path) -> PathBuf {
    home.join("functions")
}

/// A function's folder.
pub fn dir(home: &Path, name: &str) -> PathBuf {
    root(home).join(name)
}

/// Its code.
pub fn code_dir(home: &Path, name: &str) -> PathBuf {
    dir(home, name).join("code")
}

/// Whether a name is one Lambda accepts (letters, digits, - and _, up to 64).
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
            "\"{name}\" isn't a function name: use letters, digits, - and _ (up to 64)"
        ))
    }
}

/// The function of this name.
pub fn get(home: &Path, name: &str) -> Result<Function, String> {
    check_name(name)?;
    let p = dir(home, name).join("function.json");
    let text = std::fs::read_to_string(&p).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            format!("there's no function called {name}")
        } else {
            format!("{}: {e}", p.display())
        }
    })?;
    serde_json::from_str(&text).map_err(|e| format!("{}: {e}", p.display()))
}

/// Whether a function of this name exists.
pub fn exists(home: &Path, name: &str) -> bool {
    check_name(name).is_ok() && dir(home, name).join("function.json").is_file()
}

/// Every function, by name.
pub fn list(home: &Path) -> Vec<(String, Result<Function, String>)> {
    let mut out: Vec<(String, Result<Function, String>)> = std::fs::read_dir(root(home))
        .map(|rd| {
            rd.filter_map(Result::ok)
                .filter(|e| e.path().join("function.json").is_file())
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| check_name(n).is_ok())
                .map(|n| {
                    let f = get(home, &n);
                    (n, f)
                })
                .collect()
        })
        .unwrap_or_default();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

/// Saves `function.json` (checked first); the code folder is made when missing.
pub fn save(home: &Path, name: &str, f: &Function) -> Result<(), String> {
    check_name(name)?;
    f.check()?;
    crate::layers::check_for(home, f)?;
    let d = dir(home, name);
    std::fs::create_dir_all(d.join("code")).map_err(|e| format!("{}: {e}", d.display()))?;
    let body = serde_json::to_string_pretty(f).map_err(|e| e.to_string())?;
    let tmp = d.join("function.json.new");
    std::fs::write(&tmp, body + "\n").map_err(|e| format!("{}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, d.join("function.json")).map_err(|e| format!("{}: {e}", d.display()))
}

/// Removes the function and its code.
pub fn remove(home: &Path, name: &str) -> Result<(), String> {
    check_name(name)?;
    let d = dir(home, name);
    if !d.join("function.json").is_file() {
        return Err(format!("there's no function called {name}"));
    }
    std::fs::remove_dir_all(&d).map_err(|e| format!("{}: {e}", d.display()))
}

/// Replaces the function's code with a deployment package (a .zip, as Lambda takes it).
pub fn put_zip(home: &Path, name: &str, zip_bytes: &[u8]) -> Result<usize, String> {
    check_name(name)?;
    let fresh = dir(home, name).join("code.new");
    let files = unpack(zip_bytes, &fresh)?;
    swap_code(home, name, &fresh)?;
    Ok(files)
}

/// Unpacks a .zip into `fresh` (made afresh), refusing paths that climb out and more than [`MAX_CODE_BYTES`].
pub(crate) fn unpack(zip_bytes: &[u8], fresh: &Path) -> Result<usize, String> {
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(zip_bytes))
        .map_err(|e| format!("the code isn't a .zip file: {e}"))?;
    let _ = std::fs::remove_dir_all(fresh);
    std::fs::create_dir_all(fresh).map_err(|e| format!("{}: {e}", fresh.display()))?;
    let mut total: u64 = 0;
    let mut files = 0;
    for i in 0..z.len() {
        let mut entry = z
            .by_index(i)
            .map_err(|e| format!("the .zip file is damaged: {e}"))?;
        let Some(rel) = entry.enclosed_name() else {
            let _ = std::fs::remove_dir_all(fresh);
            return Err(format!(
                "the .zip file names a path outside its folder ({}); it was not unpacked",
                entry.name().unwrap_or_default()
            ));
        };
        let out = fresh.join(&rel);
        if entry.is_dir() {
            std::fs::create_dir_all(&out).map_err(|e| format!("{}: {e}", out.display()))?;
            continue;
        }
        if let Some(p) = out.parent() {
            std::fs::create_dir_all(p).map_err(|e| format!("{}: {e}", p.display()))?;
        }
        total += entry.size();
        if total > MAX_CODE_BYTES {
            let _ = std::fs::remove_dir_all(fresh);
            return Err(format!(
                "the code unpacks to more than {} MB",
                MAX_CODE_BYTES >> 20
            ));
        }
        let mut buf = Vec::with_capacity(usize::try_from(entry.size()).unwrap_or(0));
        entry
            .read_to_end(&mut buf)
            .map_err(|e| format!("{}: {e}", rel.display()))?;
        std::fs::write(&out, &buf).map_err(|e| format!("{}: {e}", out.display()))?;
        #[cfg(unix)]
        if let Some(mode) = entry.unix_mode() {
            use std::os::unix::fs::PermissionsExt as _;
            let _ = std::fs::set_permissions(
                &out,
                std::fs::Permissions::from_mode(mode & 0o755 | 0o444),
            );
        }
        files += 1;
    }
    Ok(files)
}

/// Replaces the function's code with a copy of a folder.
pub fn put_dir(home: &Path, name: &str, from: &Path) -> Result<usize, String> {
    check_name(name)?;
    if !from.is_dir() {
        return Err(format!("{} isn't a folder", from.display()));
    }
    let fresh = dir(home, name).join("code.new");
    let _ = std::fs::remove_dir_all(&fresh);
    let n = copy_tree(from, &fresh)?;
    swap_code(home, name, &fresh)?;
    Ok(n)
}

fn swap_code(home: &Path, name: &str, fresh: &Path) -> Result<(), String> {
    let code = code_dir(home, name);
    let old = dir(home, name).join("code.old");
    let _ = std::fs::remove_dir_all(&old);
    if code.exists() {
        std::fs::rename(&code, &old).map_err(|e| format!("{}: {e}", code.display()))?;
    }
    std::fs::rename(fresh, &code).map_err(|e| format!("{}: {e}", code.display()))?;
    let _ = std::fs::remove_dir_all(&old);
    Ok(())
}

pub(crate) fn copy_tree(from: &Path, to: &Path) -> Result<usize, String> {
    std::fs::create_dir_all(to).map_err(|e| format!("{}: {e}", to.display()))?;
    let mut n = 0;
    let rd = std::fs::read_dir(from).map_err(|e| format!("{}: {e}", from.display()))?;
    for e in rd.filter_map(Result::ok) {
        let t = e.file_type().map_err(|e| e.to_string())?;
        let dst = to.join(e.file_name());
        if t.is_dir() {
            n += copy_tree(&e.path(), &dst)?;
        } else if t.is_file() {
            std::fs::copy(e.path(), &dst)
                .map_err(|err| format!("{}: {err}", e.path().display()))?;
            n += 1;
        }
    }
    Ok(n)
}

/// A digest of the function's settings and code (names, sizes, times): a warm sandbox of another version is
/// replaced.
pub fn version(home: &Path, name: &str, f: &Function) -> String {
    let mut h = Sha256::new();
    h.update(serde_json::to_vec(f).unwrap_or_default());
    let mut files = Vec::new();
    walk(&code_dir(home, name), Path::new(""), &mut files);
    files.sort();
    for line in files {
        h.update(line.as_bytes());
        h.update(b"\n");
    }
    // and its layers' files, in its order
    for given in &f.layers {
        let layer = crate::layers::bare_name(given);
        let mut files = Vec::new();
        walk(
            &crate::layers::content_dir(home, layer),
            Path::new(""),
            &mut files,
        );
        files.sort();
        h.update(format!("layer {layer}\n").as_bytes());
        for line in files {
            h.update(line.as_bytes());
            h.update(b"\n");
        }
    }
    let d = h.finalize();
    d.iter().take(8).map(|b| format!("{b:02x}")).collect()
}

fn walk(base: &Path, rel: &Path, out: &mut Vec<String>) {
    let Ok(rd) = std::fs::read_dir(base.join(rel)) else {
        return;
    };
    for e in rd.filter_map(Result::ok) {
        let r = rel.join(e.file_name());
        if r.components().any(|c| matches!(c, Component::ParentDir)) {
            continue;
        }
        match e.metadata() {
            Ok(m) if m.is_dir() => walk(base, &r, out),
            Ok(m) => {
                let t = m
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map_or(0, |d| d.as_nanos());
                out.push(format!("{}\t{}\t{t}", r.display(), m.len()));
            }
            Err(_) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn home(tag: &str) -> PathBuf {
        let base = std::env::var_os("TMPDIR").map_or_else(std::env::temp_dir, PathBuf::from);
        let d = base.join(format!("ffn-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let _ = std::fs::create_dir_all(&d);
        d
    }

    #[test]
    fn function_json_reads_and_writes() {
        let h = home("json");
        let mut f = Function::default();
        f.env.insert("TABLE".into(), "orders".into());
        f.net = Net::Https(vec!["api.example.com".into()]);
        assert!(save(&h, "orders-api", &f).is_ok());
        assert_eq!(get(&h, "orders-api").ok(), Some(f.clone()));
        let text = std::fs::read_to_string(dir(&h, "orders-api").join("function.json"))
            .unwrap_or_default();
        assert!(text.contains("\"api.example.com\""), "{text}");
        f.net = Net::None;
        assert!(save(&h, "orders-api", &f).is_ok());
        let text = std::fs::read_to_string(dir(&h, "orders-api").join("function.json"))
            .unwrap_or_default();
        assert!(text.contains("\"net\": \"none\""), "{text}");
        // a hand-written file with only what matters
        let _ = std::fs::create_dir_all(dir(&h, "tiny"));
        let _ = std::fs::write(
            dir(&h, "tiny").join("function.json"),
            r#"{"runtime": "nodejs22.x", "handler": "index.handler"}"#,
        );
        let tiny = get(&h, "tiny").unwrap_or_default();
        assert_eq!((tiny.runtime.as_str(), tiny.timeout_s), ("nodejs22.x", 30));
        assert_eq!(list(&h).len(), 2);
        assert!(remove(&h, "tiny").is_ok());
        assert!(get(&h, "tiny").is_err_and(|e| e.contains("no function called tiny")));
        let _ = std::fs::remove_dir_all(&h);
    }

    #[test]
    fn bad_settings_say_what_to_do() {
        let bad = |f: Function| f.check().err().unwrap_or_default();
        assert!(
            bad(Function {
                runtime: "python2.7".into(),
                ..Function::default()
            })
            .contains("python3.12")
        );
        assert!(
            bad(Function {
                timeout_s: 0,
                ..Function::default()
            })
            .contains("from 1 to 900")
        );
        let mut f = Function::default();
        f.env.insert("AWS_LAMBDA_RUNTIME_API".into(), "x".into());
        assert!(bad(f).contains("set by the runtime"));
        assert!(check_name("../x").is_err());
        assert!(check_name("ok_name-1").is_ok());
        assert!(
            Function {
                runtime: "provided.al2023".into(),
                handler: String::new(),
                ..Function::default()
            }
            .check()
            .is_ok()
        );
    }

    #[test]
    fn code_comes_from_a_zip_or_a_folder_and_changes_the_version() {
        use std::io::Write as _;
        let h = home("zip");
        assert!(save(&h, "f", &Function::default()).is_ok());
        let v0 = version(&h, "f", &Function::default());
        let mut buf = std::io::Cursor::new(Vec::new());
        {
            let mut z = zip::ZipWriter::new(&mut buf);
            let o = zip::write::SimpleFileOptions::default();
            let _ = z.start_file("app.py", o);
            let _ = z.write_all(b"def handler(e, c):\n    return e\n");
            let _ = z.start_file("lib/util.py", o);
            let _ = z.write_all(b"X = 1\n");
            let _ = z.finish();
        }
        assert_eq!(put_zip(&h, "f", buf.get_ref()).ok(), Some(2));
        assert!(code_dir(&h, "f").join("lib/util.py").is_file());
        let v1 = version(&h, "f", &Function::default());
        assert_ne!(v0, v1);
        // a zip that climbs out is refused
        let mut evil = std::io::Cursor::new(Vec::new());
        {
            let mut z = zip::ZipWriter::new(&mut evil);
            let _ = z.start_file("../../escape.txt", zip::write::SimpleFileOptions::default());
            let _ = z.write_all(b"x");
            let _ = z.finish();
        }
        assert!(put_zip(&h, "f", evil.get_ref()).is_err());
        assert!(!h.join("escape.txt").exists());
        assert!(
            code_dir(&h, "f").join("app.py").is_file(),
            "the old code stays"
        );
        let src = h.join("src");
        let _ = std::fs::create_dir_all(&src);
        let _ = std::fs::write(
            src.join("index.mjs"),
            "export const handler = async e => e;",
        );
        assert_eq!(put_dir(&h, "f", &src).ok(), Some(1));
        assert!(!code_dir(&h, "f").join("app.py").exists());
        let _ = std::fs::remove_dir_all(&h);
    }
}
