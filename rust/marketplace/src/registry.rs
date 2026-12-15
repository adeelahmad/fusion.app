//! The registries a home uses, and fetching one.
//!
//! `<home>/marketplace.json`: `{"registries": [{"name", "url"}], "official_off": false, "installed": {...}}`.
//! `official` (`github:adeelahmad/fusion-marketplace`) is always listed first unless the owner takes it away.
//! A registry is fetched into `<home>/marketplace/cache/<name>/<commit>/`, and `current` there names the one in
//! use, so the marketplace still reads when GitHub doesn't answer.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::{OFFICIAL_NAME, OFFICIAL_URL};

/// The most a registry's tarball may be, and unpacked.
pub const MAX_TARBALL: u64 = 256 << 20;
pub const MAX_UNPACKED: u64 = 1 << 30;

/// One registry: its name in this home, and where it is.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Registry {
    pub name: String,
    pub url: String,
}

/// Something installed from a registry.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Installed {
    pub kind: String,
    pub id: String,
    pub version: String,
    pub registry: String,
    #[serde(default)]
    pub commit: String,
    /// Seconds since 1970.
    #[serde(default)]
    pub at: u64,
}

/// `<home>/marketplace.json`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Config {
    #[serde(default)]
    pub registries: Vec<Registry>,
    /// The owner took `official` away.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub official_off: bool,
    /// By `<kind>:<id>`.
    #[serde(default)]
    pub installed: BTreeMap<String, Installed>,
}

/// Where a registry is.
#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    GitHub {
        owner: String,
        repo: String,
        reference: String,
    },
    Tarball(String),
    Folder(PathBuf),
}

fn name_ok(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
}

fn gh_part_ok(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 100
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        && s != "."
        && s != ".."
}

/// Where `url` says a registry is: `github:<owner>/<repo>[#<ref>]` (or its github.com address), an `https://`
/// `.tar.gz`, or a folder on this computer.
pub fn source(url: &str) -> Result<Source, String> {
    let url = url.trim();
    let gh = url
        .strip_prefix("github:")
        .or_else(|| url.strip_prefix("https://github.com/"));
    if let Some(rest) = gh {
        let (path, reference) = match rest.split_once('#') {
            Some((p, r)) => (p, r.to_string()),
            None => (rest, "main".to_string()),
        };
        let path = path.trim_end_matches('/').trim_end_matches(".git");
        let Some((owner, repo)) = path.split_once('/') else {
            return Err(format!(
                "`{url}` names no repository (github:<owner>/<repo>)"
            ));
        };
        if !gh_part_ok(owner) || !gh_part_ok(repo) || reference.is_empty() {
            return Err(format!("`{url}` isn't a GitHub repository"));
        }
        return Ok(Source::GitHub {
            owner: owner.into(),
            repo: repo.into(),
            reference,
        });
    }
    if url.starts_with("https://") {
        if !(url.ends_with(".tar.gz") || url.ends_with(".tgz")) {
            return Err(format!(
                "`{url}`: a registry at a web address is a .tar.gz of its folder (or github:<owner>/<repo>)"
            ));
        }
        return Ok(Source::Tarball(url.into()));
    }
    if url.starts_with("http://") {
        return Err(format!("`{url}`: only https is allowed"));
    }
    let p = PathBuf::from(url.strip_prefix("file://").unwrap_or(url));
    if !p.is_absolute() {
        return Err(format!(
            "`{url}` isn't a registry: github:<owner>/<repo>, an https .tar.gz, or a folder's full path"
        ));
    }
    Ok(Source::Folder(p))
}

/// A registry's files on this computer, and the commit (or checksum) they are.
#[derive(Clone, Debug, PartialEq)]
pub struct Fetched {
    pub dir: PathBuf,
    pub commit: String,
}

/// A home's marketplace.
#[derive(Clone, Debug)]
pub struct Market {
    pub home: PathBuf,
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub(crate) fn agent(timeout: Duration) -> ureq::Agent {
    ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(timeout))
        .tls_config(
            ureq::tls::TlsConfig::builder()
                .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                .build(),
        )
        .build()
        .into()
}

fn get_bytes(url: &str, accept: &str, cap: u64) -> Result<Vec<u8>, String> {
    let resp = agent(Duration::from_secs(300))
        .get(url)
        .header("Accept", accept)
        .header("User-Agent", "Fusion")
        .call()
        .map_err(|e| format!("{url}: {e}"))?;
    let status = resp.status().as_u16();
    let mut buf = Vec::new();
    resp.into_body()
        .into_reader()
        .take(cap + 1)
        .read_to_end(&mut buf)
        .map_err(|e| format!("{url}: {e}"))?;
    if status == 404 {
        return Err(format!(
            "{url} isn't there (404): check the registry's name and that it's public"
        ));
    }
    if !(200..300).contains(&status) {
        let said: String = String::from_utf8_lossy(&buf).chars().take(200).collect();
        return Err(format!("{url} answered {status}: {said}"));
    }
    if buf.len() as u64 > cap {
        return Err(format!("{url} is over {} MiB", cap >> 20));
    }
    Ok(buf)
}

/// A gzipped tar unpacked into `to`, its one top folder taken away (as GitHub's tarballs have one); no links, no
/// path leaving `to`.
pub fn unpack_tarball(bytes: &[u8], to: &Path) -> Result<(), String> {
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(bytes));
    let entries = archive
        .entries()
        .map_err(|e| format!("the download isn't a tar archive: {e}"))?;
    let mut total = 0u64;
    for e in entries {
        let mut e = e.map_err(|e| format!("the archive: {e}"))?;
        let ty = e.header().entry_type();
        let path = e.path().map_err(|e| e.to_string())?.into_owned();
        let mut parts = path.components();
        // GitHub's tarballs hold `<repo>-<sha>/...`
        if !matches!(parts.next(), Some(Component::Normal(_))) {
            continue;
        }
        let rel: PathBuf = parts.collect();
        if rel.as_os_str().is_empty() {
            continue;
        }
        if rel.components().any(|c| !matches!(c, Component::Normal(_))) {
            return Err(format!(
                "`{}` leads out of the registry's folder",
                path.display()
            ));
        }
        let out = to.join(&rel);
        if ty.is_dir() {
            std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
        } else if ty.is_file() {
            total += e.size();
            if total > MAX_UNPACKED {
                return Err(format!("it unpacks to over {} MiB", MAX_UNPACKED >> 20));
            }
            if let Some(parent) = out.parent() {
                std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            let mut w = std::fs::File::create(&out).map_err(|e| e.to_string())?;
            std::io::copy(&mut e, &mut w).map_err(|e| e.to_string())?;
        }
        // links and the rest are left out: a registry can't hold links
    }
    Ok(())
}

impl Market {
    pub fn new(home: impl Into<PathBuf>) -> Market {
        Market { home: home.into() }
    }

    pub fn config_file(&self) -> PathBuf {
        self.home.join("marketplace.json")
    }

    pub fn cache_dir(&self) -> PathBuf {
        self.home.join("marketplace").join("cache")
    }

    /// Where bundles are written for publishing.
    pub fn outbox_dir(&self) -> PathBuf {
        self.home.join("marketplace").join("outbox")
    }

    pub fn config(&self) -> Result<Config, String> {
        match std::fs::read(self.config_file()) {
            Ok(b) => serde_json::from_slice(&b)
                .map_err(|e| format!("{}: {e}", self.config_file().display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
            Err(e) => Err(format!("{}: {e}", self.config_file().display())),
        }
    }

    pub fn save(&self, c: &Config) -> Result<(), String> {
        std::fs::create_dir_all(&self.home).map_err(|e| e.to_string())?;
        let path = self.config_file();
        let tmp = path.with_extension("json.new");
        let body = serde_json::to_vec_pretty(c).map_err(|e| e.to_string())?;
        std::fs::write(&tmp, body).map_err(|e| format!("{}: {e}", tmp.display()))?;
        std::fs::rename(&tmp, &path).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// The registries in use: `official` first (unless taken away), then the owner's, in the order added.
    pub fn registries(&self) -> Vec<Registry> {
        let c = self.config().unwrap_or_default();
        let mut out = Vec::new();
        if !c.official_off {
            out.push(Registry {
                name: OFFICIAL_NAME.into(),
                url: OFFICIAL_URL.into(),
            });
        }
        out.extend(c.registries.into_iter().filter(|r| r.name != OFFICIAL_NAME));
        out
    }

    pub fn registry(&self, name: &str) -> Option<Registry> {
        self.registries().into_iter().find(|r| r.name == name)
    }

    /// A registry added (or `official` put back, with its own address).
    pub fn add(&self, name: &str, url: &str) -> Result<Registry, String> {
        if !name_ok(name) {
            return Err(format!(
                "`{name}` isn't a registry name: lower-case letters, digits, `-` and `_`"
            ));
        }
        let mut c = self.config()?;
        if name == OFFICIAL_NAME {
            c.official_off = false;
            self.save(&c)?;
            return Ok(Registry {
                name: name.into(),
                url: OFFICIAL_URL.into(),
            });
        }
        source(url)?;
        if c.registries.iter().any(|r| r.name == name) {
            return Err(format!("there's already a registry called `{name}`"));
        }
        let r = Registry {
            name: name.into(),
            url: url.trim().into(),
        };
        c.registries.push(r.clone());
        self.save(&c)?;
        Ok(r)
    }

    /// A registry taken away; what came from it stays installed.
    pub fn remove(&self, name: &str) -> Result<bool, String> {
        let mut c = self.config()?;
        let had = if name == OFFICIAL_NAME {
            let was = !c.official_off;
            c.official_off = true;
            was
        } else {
            let n = c.registries.len();
            c.registries.retain(|r| r.name != name);
            n != c.registries.len()
        };
        self.save(&c)?;
        let _ = std::fs::remove_dir_all(self.cache_dir().join(name));
        Ok(had)
    }

    /// Something installed, written down.
    pub fn record(
        &self,
        kind: &str,
        id: &str,
        version: &str,
        registry: &str,
        commit: &str,
    ) -> Result<(), String> {
        let mut c = self.config()?;
        c.installed.insert(
            format!("{kind}:{id}"),
            Installed {
                kind: kind.into(),
                id: id.into(),
                version: version.into(),
                registry: registry.into(),
                commit: commit.into(),
                at: now(),
            },
        );
        self.save(&c)
    }

    /// The copy of a registry in use, if it was ever fetched.
    pub fn cached(&self, r: &Registry) -> Option<Fetched> {
        if let Ok(Source::Folder(p)) = source(&r.url) {
            return p.is_dir().then(|| Fetched {
                dir: p,
                commit: "local".into(),
            });
        }
        let base = self.cache_dir().join(&r.name);
        let commit = std::fs::read_to_string(base.join("current")).ok()?;
        let commit = commit.trim().to_string();
        let dir = base.join(&commit);
        dir.is_dir().then_some(Fetched { dir, commit })
    }

    /// A registry fetched (again when `refresh`, or when it never was).
    pub fn fetch(&self, r: &Registry, refresh: bool) -> Result<Fetched, String> {
        let src = source(&r.url)?;
        if let Source::Folder(p) = &src {
            if !p.is_dir() {
                return Err(format!("the registry folder {} isn't there", p.display()));
            }
            return Ok(Fetched {
                dir: p.clone(),
                commit: "local".into(),
            });
        }
        if !refresh && let Some(f) = self.cached(r) {
            return Ok(f);
        }
        let (commit, bytes) = match &src {
            Source::GitHub {
                owner,
                repo,
                reference,
            } => {
                let sha = get_bytes(
                    &format!("https://api.github.com/repos/{owner}/{repo}/commits/{reference}"),
                    "application/vnd.github.sha",
                    4096,
                )?;
                let sha = String::from_utf8_lossy(&sha).trim().to_string();
                if sha.len() < 7 || !sha.chars().all(|c| c.is_ascii_hexdigit()) {
                    return Err(format!("GitHub didn't say which commit `{reference}` is"));
                }
                if let Some(f) = self.cached(r).filter(|f| f.commit == sha) {
                    return Ok(f);
                }
                let tar = get_bytes(
                    &format!("https://codeload.github.com/{owner}/{repo}/tar.gz/{sha}"),
                    "application/gzip",
                    MAX_TARBALL,
                )?;
                (sha, tar)
            }
            Source::Tarball(url) => {
                let tar = get_bytes(url, "application/gzip", MAX_TARBALL)?;
                (format!("{:x}", Sha256::digest(&tar)), tar)
            }
            Source::Folder(_) => return Err("a folder isn't fetched".into()),
        };
        self.unpack_as(r, &commit, &bytes)
    }

    /// A registry's tarball put in the cache as `commit` and made the one in use.
    pub fn unpack_as(&self, r: &Registry, commit: &str, tarball: &[u8]) -> Result<Fetched, String> {
        let base = self.cache_dir().join(&r.name);
        let dir = base.join(commit);
        let tmp = base.join(format!(".new-{}-{commit}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
        if let Err(e) = unpack_tarball(tarball, &tmp) {
            let _ = std::fs::remove_dir_all(&tmp);
            return Err(e);
        }
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::rename(&tmp, &dir).map_err(|e| e.to_string())?;
        // the copies before this one go
        if let Ok(rd) = std::fs::read_dir(&base) {
            for e in rd.flatten() {
                let n = e.file_name().to_string_lossy().into_owned();
                if e.path().is_dir() && n != commit {
                    let _ = std::fs::remove_dir_all(e.path());
                }
            }
        }
        std::fs::write(base.join("current"), commit).map_err(|e| e.to_string())?;
        Ok(Fetched {
            dir,
            commit: commit.into(),
        })
    }

    /// As `GET /api/marketplace/registries` shows them.
    pub fn describe(&self) -> Value {
        let list: Vec<Value> = self
            .registries()
            .into_iter()
            .map(|r| {
                let cached = self.cached(&r);
                serde_json::json!({
                    "name": r.name, "url": r.url, "official": r.name == OFFICIAL_NAME,
                    "commit": cached.map(|c| c.commit),
                })
            })
            .collect();
        serde_json::json!({ "registries": list })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sources_are_read() {
        assert_eq!(
            source("github:adeelahmad/fusion-marketplace"),
            Ok(Source::GitHub {
                owner: "adeelahmad".into(),
                repo: "fusion-marketplace".into(),
                reference: "main".into()
            })
        );
        assert!(matches!(
            source("https://github.com/a/b.git#v1"),
            Ok(Source::GitHub { reference, .. }) if reference == "v1"
        ));
        assert!(matches!(
            source("https://x.org/r.tar.gz"),
            Ok(Source::Tarball(_))
        ));
        assert!(source("https://x.org/r.zip").is_err());
        assert!(source("http://x.org/r.tar.gz").is_err());
        assert!(source("github:a").is_err());
        assert!(source("github:a/../b").is_err());
        assert!(source("relative/path").is_err());
        assert!(matches!(source("/abs/path"), Ok(Source::Folder(_))));
    }
}
