//! Fusion's released builds on GitHub: what a node of another platform gets by default. Node setup asks
//! GitHub for this Fusion's own release (same version), else the newest release, that has a build for
//! the node's platform (`fusion-Linux-X64.tar.gz`, the
//! name CI gives it, see [`crossbuild::artifact_name`]), pre-releases included (every public alpha is
//! one), checks it against the release's SHA-256, keeps it in `<home>/node-builds/releases/<tag>/` and
//! copies that to the node. Building there from source (crossbuild.rs) is only the fallback, when there's
//! no release, no build for that platform, no checksum, or GitHub can't be reached.
//!
//! The releases come from the public repository, so no sign-in is needed. When `FUSION_RELEASES_REPO`
//! names another (a private one), the request carries a GitHub token when one is found: `GH_TOKEN` or
//! `GITHUB_TOKEN`, else what `gh auth token` prints (the GitHub CLI the owner is signed in to). The token
//! is sent only to api.github.com and never logged.

use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::time::Duration;

use pycompat::Py;
use sha2::{Digest as _, Sha256};

use crate::crossbuild;

/// The repository whose releases nodes get (public); `FUSION_RELEASES_REPO` (owner/name) changes it.
pub const REPO: &str = "adeelahmad/fusion.app";

/// How many of the newest releases are looked through for one with the platform's build.
const LOOK_BACK: usize = 30;

/// A release's build for one platform, with the checksum it was published with.
#[derive(Debug, Clone, PartialEq)]
pub struct Asset {
    pub tag: String,
    pub name: String,
    /// The API URL that downloads it (works for private repositories with a token).
    pub url: String,
    pub sha256: Option<String>,
    /// Where the checksum is when it's in its own file: (API URL, file name).
    pub sum_url: Option<(String, String)>,
}

fn field<'a>(v: &'a Py, key: &str) -> Option<&'a Py> {
    match v {
        Py::Dict(d) => d.get(&Py::Str(key.to_string())),
        _ => None,
    }
}

fn text(v: &Py, key: &str) -> Option<String> {
    match field(v, key)? {
        Py::Str(s) => Some(s.clone()),
        Py::Int(i) => Some(i.to_string()),
        _ => None,
    }
}

/// The checksum for `name` in a checksum file: `<hex>  <name>` lines (sha256sum's format, `*name` too),
/// or a lone hex digest (a `<name>.sha256` file).
pub fn sum_in(file: &str, name: &str) -> Option<String> {
    let is_hex = |h: &str| h.len() == 64 && h.chars().all(|c| c.is_ascii_hexdigit());
    let mut lone = None;
    for line in file.lines() {
        let mut parts = line.split_whitespace();
        let Some(hex) = parts.next() else { continue };
        if !is_hex(hex) {
            continue;
        }
        match parts.next() {
            Some(n) if n.trim_start_matches('*').rsplit('/').next() == Some(name) => {
                return Some(hex.to_ascii_lowercase());
            }
            Some(_) => {}
            None => lone = lone.or_else(|| Some(hex.to_ascii_lowercase())),
        }
    }
    lone
}

/// The build named `name` in a release (GitHub's JSON for it), with where its checksum is: the asset's
/// own `digest` ("sha256:..."), else a `<name>.sha256` asset, else a SHA256SUMS-style asset.
pub fn pick(release: &Py, name: &str) -> Option<Asset> {
    let tag = text(release, "tag_name").unwrap_or_default();
    let Some(Py::List(assets)) = field(release, "assets") else {
        return None;
    };
    let named = |n: &str| {
        assets
            .iter()
            .find(|a| text(a, "name").as_deref() == Some(n))
    };
    let build = named(name)?;
    let url = text(build, "url")?;
    let sha256 =
        text(build, "digest").and_then(|d| d.strip_prefix("sha256:").map(str::to_ascii_lowercase));
    let sums = named(&format!("{name}.sha256")).or_else(|| {
        assets.iter().find(|a| {
            let n = text(a, "name").unwrap_or_default().to_ascii_lowercase();
            n == "sha256sums"
                || n == "sha256sums.txt"
                || n == "checksums.txt"
                || n.ends_with(".sha256sums")
        })
    });
    let sum_url = sums.and_then(|a| Some((text(a, "url")?, text(a, "name")?)));
    Some(Asset {
        tag,
        name: name.to_string(),
        url,
        sha256,
        sum_url,
    })
}

/// A GitHub token, when this machine has one: the environment's, else the GitHub CLI's.
pub fn token() -> Option<String> {
    for k in ["GH_TOKEN", "GITHUB_TOKEN"] {
        if let Ok(t) = std::env::var(k)
            && !t.trim().is_empty()
        {
            return Some(t.trim().to_string());
        }
    }
    // an app started from Finder has a short PATH: look where Homebrew and the installers put gh too
    let mut tries: Vec<PathBuf> = vec![PathBuf::from("gh")];
    for d in ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin"] {
        tries.push(Path::new(d).join("gh"));
    }
    for gh in tries {
        let Ok(out) = std::process::Command::new(&gh)
            .args(["auth", "token"])
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .output()
        else {
            continue;
        };
        let t = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if out.status.success() && !t.is_empty() {
            return Some(t);
        }
    }
    None
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(20)))
        .build()
        .into()
}

fn get(
    url: &str,
    token: Option<&str>,
    accept: &str,
) -> std::result::Result<ureq::http::Response<ureq::Body>, String> {
    let mut req = agent()
        .get(url)
        .header("User-Agent", "fusion-node-setup")
        .header("Accept", accept)
        .header("X-GitHub-Api-Version", "2022-11-28");
    if let Some(t) = token {
        // GitHub's asset downloads redirect to storage; ureq drops this header on another host
        req = req.header("Authorization", &format!("Bearer {t}"));
    }
    req.call().map_err(|e| match e {
        ureq::Error::StatusCode(404) if token.is_none() => format!(
            "GitHub said not found: {} has no releases, or is private and no GitHub token was found \
             here (sign in with `gh auth login`, or set GH_TOKEN)",
            repo()
        ),
        ureq::Error::StatusCode(403) | ureq::Error::StatusCode(429) if token.is_none() => {
            "GitHub is limiting requests from this address for now; try again in an hour".to_string()
        }
        ureq::Error::StatusCode(404) => "GitHub has no release yet".to_string(),
        ureq::Error::StatusCode(401) | ureq::Error::StatusCode(403) => {
            "GitHub refused the token found here (sign in again with `gh auth login`, or set GH_TOKEN)"
                .to_string()
        }
        e => format!("GitHub couldn't be reached ({e})"),
    })
}

fn repo() -> String {
    std::env::var("FUSION_RELEASES_REPO")
        .ok()
        .filter(|r| r.contains('/'))
        .unwrap_or_else(|| REPO.to_string())
}

/// The newest release in GitHub's list (newest first) that has `name`: drafts skipped, pre-releases
/// taken.
pub fn newest(releases: &Py, name: &str) -> std::result::Result<Asset, String> {
    let Py::List(list) = releases else {
        return Err("GitHub's answer isn't a list of releases".to_string());
    };
    let published = list
        .iter()
        .filter(|r| !matches!(field(r, "draft"), Some(Py::Bool(true))));
    let mut seen = 0;
    for r in published {
        seen += 1;
        if let Some(a) = pick(r, name) {
            return Ok(a);
        }
    }
    if seen == 0 {
        Err("GitHub has no release yet".to_string())
    } else {
        Err(format!("none of the {seen} newest releases has {name}"))
    }
}

/// This Fusion's own release (tag `v<version>` or `<version>`) when it has `name`, so a node runs the
/// same version as this machine; else the newest release that has it.
pub fn matching_or_newest(
    releases: &Py,
    name: &str,
    version: &str,
) -> std::result::Result<Asset, String> {
    if let Py::List(list) = releases {
        let same = list.iter().find(|r| {
            !matches!(field(r, "draft"), Some(Py::Bool(true)))
                && text(r, "tag_name").is_some_and(|t| t.strip_prefix('v').unwrap_or(&t) == version)
        });
        if let Some(a) = same.and_then(|r| pick(r, name)) {
            return Ok(a);
        }
    }
    newest(releases, name)
}

/// The build for `os`/`arch` of this Fusion's own release, else of the newest release, as published
/// (not yet downloaded).
pub fn latest(os: &str, arch: &str, token: Option<&str>) -> std::result::Result<Asset, String> {
    let url = format!(
        "https://api.github.com/repos/{}/releases?per_page={LOOK_BACK}",
        repo()
    );
    let body = get(&url, token, "application/vnd.github+json")?
        .into_body()
        .read_to_string()
        .map_err(|e| format!("GitHub's answer couldn't be read ({e})"))?;
    let releases =
        pycompat::json_loads(&body).map_err(|e| format!("GitHub's answer isn't JSON ({e})"))?;
    matching_or_newest(
        &releases,
        &crossbuild::artifact_name(os, arch),
        fusion_config::VERSION,
    )
}

/// The token for the releases' repository: none for the public one, so a stale sign-in can't get in
/// the way.
fn token_for_repo() -> Option<String> {
    if repo().eq_ignore_ascii_case(REPO) {
        None
    } else {
        token()
    }
}

/// The hex SHA-256 of a file.
pub fn sha256_of(path: &Path) -> std::io::Result<String> {
    let mut f = std::fs::File::open(path)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(format!("{:x}", h.finalize()))
}

/// The checksum the release publishes for `asset`, from its digest or its checksum file.
pub fn expected_sum(asset: &Asset, token: Option<&str>) -> std::result::Result<String, String> {
    if let Some(s) = &asset.sha256 {
        return Ok(s.clone());
    }
    let (url, file) = asset.sum_url.as_ref().ok_or_else(|| {
        format!(
            "the release {} publishes no SHA-256 for {}, so it isn't used",
            asset.tag, asset.name
        )
    })?;
    let body = get(url, token, "application/octet-stream")?
        .into_body()
        .read_to_string()
        .map_err(|e| format!("{file} couldn't be read ({e})"))?;
    sum_in(&body, &asset.name).ok_or_else(|| format!("{file} has no SHA-256 for {}", asset.name))
}

/// The release build for `os`/`arch` in `<home>/node-builds/releases/<tag>/`, downloaded when it
/// isn't there yet and checked against the release's SHA-256 either way. `log` hears what happens.
pub fn fetch(
    home: &Path,
    os: &str,
    arch: &str,
    log: &dyn Fn(&str),
) -> std::result::Result<(PathBuf, String), String> {
    let token = token_for_repo();
    let asset = latest(os, arch, token.as_deref())?;
    let want = expected_sum(&asset, token.as_deref())?;
    let safe_tag: String = asset
        .tag
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let dir = home
        .join("node-builds")
        .join("releases")
        .join(if safe_tag.is_empty() {
            "latest"
        } else {
            &safe_tag
        });
    let dest = dir.join(&asset.name);
    if dest.is_file() && sha256_of(&dest).ok().as_deref() == Some(want.as_str()) {
        log(&format!(
            "Using Fusion {} for {os} on {arch}, downloaded before",
            asset.tag
        ));
        return Ok((dest, asset.tag));
    }
    std::fs::create_dir_all(&dir)
        .map_err(|e| format!("{} couldn't be made ({e})", dir.display()))?;
    log(&format!(
        "Downloading Fusion {} for {os} on {arch} from GitHub",
        asset.tag
    ));
    let part = dir.join(format!("{}.partial", asset.name));
    let got = (|| -> std::result::Result<(), String> {
        let resp = get(&asset.url, token.as_deref(), "application/octet-stream")?;
        let mut body = resp.into_body();
        let mut reader = body.as_reader();
        let mut f = std::fs::File::create(&part).map_err(|e| e.to_string())?;
        let mut buf = vec![0u8; 1 << 20];
        loop {
            let n = reader
                .read(&mut buf)
                .map_err(|e| format!("the download stopped ({e})"))?;
            if n == 0 {
                break;
            }
            f.write_all(&buf[..n]).map_err(|e| e.to_string())?;
        }
        f.flush().map_err(|e| e.to_string())
    })();
    if let Err(e) = got {
        let _ = std::fs::remove_file(&part);
        return Err(e);
    }
    let sum = sha256_of(&part).map_err(|e| e.to_string())?;
    if sum != want {
        let _ = std::fs::remove_file(&part);
        return Err(format!(
            "the download of {} {} doesn't match its published SHA-256, so it wasn't used",
            asset.name, asset.tag
        ));
    }
    std::fs::rename(&part, &dest).map_err(|e| e.to_string())?;
    Ok((dest, asset.tag))
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEX: &str = "3cb3dd247b6a1de2d0f4b20c6fd4326c9024e894cebc9dc8699758887e566ca7";

    fn release(assets: &str) -> Py {
        pycompat::json_loads(&format!(
            r#"{{"tag_name": "v2.18.0", "assets": [{assets}]}}"#
        ))
        .unwrap_or(Py::None)
    }

    #[test]
    fn checksums_in_files() {
        let file = format!(
            "{HEX}  fusion-Linux-X64.tar.gz\n{}  fusion-macOS-ARM64.tar.gz\n",
            "a".repeat(64)
        );
        assert_eq!(
            sum_in(&file, "fusion-Linux-X64.tar.gz").as_deref(),
            Some(HEX)
        );
        assert_eq!(
            sum_in(&file, "fusion-macOS-ARM64.tar.gz"),
            Some("a".repeat(64))
        );
        assert_eq!(
            sum_in(
                &format!("{HEX} *dist/fusion-Linux-X64.tar.gz"),
                "fusion-Linux-X64.tar.gz"
            )
            .as_deref(),
            Some(HEX)
        );
        assert_eq!(
            sum_in(&format!("{HEX}\n"), "fusion-Linux-X64.tar.gz").as_deref(),
            Some(HEX)
        );
        assert_eq!(sum_in("not a sum\n", "x"), None);
        assert_eq!(
            sum_in(&format!("{HEX}  other.tar.gz"), "fusion-Linux-X64.tar.gz"),
            None
        );
    }

    #[test]
    fn picks_the_platforms_build_and_its_checksum() {
        let r = release(&format!(
            r#"{{"name": "fusion-Linux-X64.tar.gz", "url": "https://api/1", "digest": "sha256:{}"}},
               {{"name": "fusion-macOS-ARM64.tar.gz", "url": "https://api/2"}}"#,
            HEX.to_uppercase()
        ));
        let a = pick(&r, "fusion-Linux-X64.tar.gz");
        assert_eq!(a.as_ref().map(|a| a.url.as_str()), Some("https://api/1"));
        assert_eq!(a.as_ref().and_then(|a| a.sha256.as_deref()), Some(HEX));
        assert_eq!(a.map(|a| a.tag), Some("v2.18.0".to_string()));
        assert_eq!(pick(&r, "fusion-Linux-ARM64.tar.gz"), None);

        let r = release(
            r#"{"name": "fusion-Linux-X64.tar.gz", "url": "https://api/1"},
               {"name": "SHA256SUMS", "url": "https://api/9"}"#,
        );
        let a = pick(&r, "fusion-Linux-X64.tar.gz");
        assert_eq!(a.as_ref().and_then(|a| a.sha256.clone()), None);
        assert_eq!(
            a.and_then(|a| a.sum_url),
            Some(("https://api/9".to_string(), "SHA256SUMS".to_string()))
        );

        let r = release(
            r#"{"name": "fusion-Linux-X64.tar.gz.sha256", "url": "https://api/8"},
               {"name": "fusion-Linux-X64.tar.gz", "url": "https://api/1"}"#,
        );
        assert_eq!(
            pick(&r, "fusion-Linux-X64.tar.gz")
                .and_then(|a| a.sum_url)
                .map(|s| s.0),
            Some("https://api/8".to_string())
        );
    }

    #[test]
    fn takes_the_newest_release_with_the_build_pre_releases_too() {
        let list = pycompat::json_loads(
            r#"[
              {"tag_name": "v0.3.0", "draft": true, "prerelease": false,
               "assets": [{"name": "fusion-Linux-X64.tar.gz", "url": "https://api/draft"}]},
              {"tag_name": "v0.2.0", "draft": false, "prerelease": true,
               "assets": [{"name": "fusion-macOS-ARM64.tar.gz", "url": "https://api/mac"}]},
              {"tag_name": "v0.1.1", "draft": false, "prerelease": true,
               "assets": [{"name": "fusion-Linux-X64.tar.gz", "url": "https://api/011"}]},
              {"tag_name": "v0.1.0", "draft": false, "prerelease": false,
               "assets": [{"name": "fusion-Linux-X64.tar.gz", "url": "https://api/010"}]}
            ]"#,
        )
        .unwrap_or(Py::None);
        let a = newest(&list, "fusion-Linux-X64.tar.gz");
        assert_eq!(
            a.as_ref().map(|a| (a.tag.as_str(), a.url.as_str())),
            Ok(("v0.1.1", "https://api/011"))
        );
        assert_eq!(
            newest(&list, "fusion-macOS-ARM64.tar.gz").map(|a| a.tag),
            Ok("v0.2.0".to_string())
        );
        assert_eq!(
            newest(&list, "fusion-Linux-ARM64.tar.gz").map(|a| a.tag),
            Err("none of the 3 newest releases has fusion-Linux-ARM64.tar.gz".to_string())
        );
        let none = pycompat::json_loads("[]").unwrap_or(Py::None);
        assert!(newest(&none, "x").is_err_and(|e| e.contains("no release yet")));
    }

    #[test]
    fn takes_this_fusions_own_release_first() {
        let list = pycompat::json_loads(
            r#"[
              {"tag_name": "v0.5.0", "draft": false, "prerelease": true,
               "assets": [{"name": "fusion-Linux-X64.tar.gz", "url": "https://api/050"}]},
              {"tag_name": "v0.4.0", "draft": false, "prerelease": true,
               "assets": [{"name": "fusion-Linux-X64.tar.gz", "url": "https://api/040"}]},
              {"tag_name": "v0.3.0", "draft": false, "prerelease": true,
               "assets": [{"name": "fusion-macOS-ARM64.tar.gz", "url": "https://api/mac"}]}
            ]"#,
        )
        .unwrap_or(Py::None);
        let tag = |v: &str| matching_or_newest(&list, "fusion-Linux-X64.tar.gz", v).map(|a| a.tag);
        assert_eq!(tag("0.4.0"), Ok("v0.4.0".to_string()));
        // no release of this version, or it has no build for that platform: the newest
        assert_eq!(tag("2.19.1"), Ok("v0.5.0".to_string()));
        assert_eq!(tag("0.3.0"), Ok("v0.5.0".to_string()));
    }

    #[test]
    fn the_public_repository_needs_no_sign_in() {
        assert_eq!(REPO, "adeelahmad/fusion.app");
    }

    #[test]
    fn sha256_of_a_file() {
        let dir = std::env::temp_dir().join(format!("fusion-releases-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let p = dir.join("x");
        let _ = std::fs::write(&p, b"abc");
        assert_eq!(
            sha256_of(&p).ok().as_deref(),
            Some("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
