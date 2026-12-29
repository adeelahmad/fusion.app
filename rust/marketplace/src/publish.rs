//! Publishing (ADR-124): a workflow (with the plugins it needs that aren't built in) or a plugin made into a
//! bundle, checked as an install would check it, then sent to a registry as a pull request through GitHub's REST
//! API: a fork when the publisher can't push to the registry, a branch, one commit, the pull request. Neither Git
//! nor GitHub's CLI is needed; the CLI's sign-in is used when it's there.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use base64::Engine as _;
use serde_json::{Value, json};

use crate::workflow::{Author, Need, Requires, Workflow};
use crate::{MAX_BUNDLE, MAX_FILE};

/// What the publisher says about what they publish.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Draft {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub author: Author,
    pub tags: Vec<String>,
    /// What changed, for the pull request.
    pub notes: String,
    /// The Fusion range it needs (`>=0.4`); left out: this Fusion's major and minor.
    pub fusion: Option<String>,
}

/// A plugin this Fusion has, as publishing sees it.
#[derive(Clone, Debug)]
pub struct HavePlugin {
    pub plugin: fusion_plugins::Plugin,
    /// Built into the binary (`plugins/.bundled`): required, never bundled.
    pub built_in: bool,
    /// Its secret values (a flow param equal to one refuses).
    pub secrets: Vec<String>,
}

/// A bundle: its files by path in the registry, and what it is.
#[derive(Clone, Debug, PartialEq)]
pub struct Bundle {
    /// `workflow` or `plugin`.
    pub kind: String,
    pub id: String,
    pub version: String,
    /// `workflows/<id>` or `plugins/<id>`.
    pub folder: String,
    pub files: BTreeMap<String, Vec<u8>>,
    pub bundled: Vec<String>,
    pub required: Vec<String>,
    /// Worth knowing, not stopping it (an absolute path in a param, a flow it runs that doesn't travel).
    pub warnings: Vec<String>,
}

impl Bundle {
    pub fn size(&self) -> u64 {
        self.files.values().map(|b| b.len() as u64).sum()
    }

    pub fn describe(&self) -> Value {
        json!({
            "kind": self.kind, "id": self.id, "version": self.version, "folder": self.folder,
            "files": self.files.iter().map(|(p, b)| json!({"path": p, "bytes": b.len()})).collect::<Vec<_>>(),
            "bundled": self.bundled, "required": self.required, "warnings": self.warnings,
            "bytes": self.size(),
        })
    }

    /// The bundle written into `dir` (`dir/<folder>/...`), for a dry run or a hand-made pull request.
    pub fn write(&self, dir: &Path) -> Result<PathBuf, String> {
        for (rel, bytes) in &self.files {
            let out = dir.join(rel);
            if let Some(p) = out.parent() {
                std::fs::create_dir_all(p).map_err(|e| format!("{}: {e}", p.display()))?;
            }
            std::fs::write(&out, bytes).map_err(|e| format!("{}: {e}", out.display()))?;
        }
        Ok(dir.join(&self.folder))
    }
}

fn skipped(name: &str) -> bool {
    name.starts_with('.') || matches!(name, "target" | "node_modules" | "__pycache__")
}

/// A plugin folder's files under `prefix`, leaving out what's built or hidden (`target`, dot files).
fn files_of(dir: &Path, prefix: &str, out: &mut BTreeMap<String, Vec<u8>>) -> Result<(), String> {
    let mut entries: Vec<_> = std::fs::read_dir(dir)
        .map_err(|e| format!("{}: {e}", dir.display()))?
        .flatten()
        .collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let name = e.file_name().to_string_lossy().into_owned();
        if skipped(&name) {
            continue;
        }
        let ty = e.file_type().map_err(|e| e.to_string())?;
        let rel = format!("{prefix}/{name}");
        if ty.is_symlink() {
            return Err(format!("`{rel}` is a link; a bundle can't hold links"));
        } else if ty.is_dir() {
            files_of(&e.path(), &rel, out)?;
        } else if ty.is_file() {
            let len = e.metadata().map(|m| m.len()).unwrap_or(0);
            if len > MAX_FILE {
                return Err(format!(
                    "`{rel}` is over {} MiB: a bundle's files are at most that",
                    MAX_FILE >> 20
                ));
            }
            let bytes = std::fs::read(e.path()).map_err(|err| format!("{rel}: {err}"))?;
            out.insert(rel, bytes);
        }
    }
    Ok(())
}

fn strings_in(v: &Value, out: &mut Vec<String>) {
    match v {
        Value::String(s) => out.push(s.clone()),
        Value::Array(a) => a.iter().for_each(|x| strings_in(x, out)),
        Value::Object(m) => m.values().for_each(|x| strings_in(x, out)),
        _ => {}
    }
}

fn default_range(fusion: &str) -> String {
    let mut parts = fusion.split('.');
    let major = parts.next().unwrap_or("0");
    let minor = parts.next().unwrap_or("0");
    format!(">={major}.{minor}")
}

fn check_draft(d: &Draft) -> Result<(), String> {
    if !crate::workflow::id_ok(&d.id) {
        return Err(format!(
            "`{}` isn't an id: lower-case letters, digits, `_` and `-`",
            d.id
        ));
    }
    if !crate::workflow::version_ok(&d.version) {
        return Err(format!("`{}` isn't a version (1.0.0)", d.version));
    }
    Ok(())
}

fn finish(mut b: Bundle) -> Result<Bundle, String> {
    if b.size() > MAX_BUNDLE {
        return Err(format!(
            "the bundle is {} MiB; a bundle is at most {} MiB",
            b.size() >> 20,
            MAX_BUNDLE >> 20
        ));
    }
    b.warnings.sort();
    b.warnings.dedup();
    Ok(b)
}

/// A flow (as `GET /api/flows/{id}` answers it) and the plugins this Fusion has, made into a workflow bundle.
pub fn workflow_bundle(
    flow: &Value,
    draft: &Draft,
    have: &[HavePlugin],
    fusion: &str,
) -> Result<Bundle, String> {
    check_draft(draft)?;
    let mut flow = flow.clone();
    // the published flow carries the workflow's id, starts at version 1 wherever it lands, and is on
    if let Some(o) = flow.as_object_mut() {
        o.insert("id".into(), json!(draft.id));
        o.insert("version".into(), json!(1));
        o.remove("enabled");
        if draft.name.trim().is_empty() {
        } else {
            o.insert("title".into(), json!(draft.name));
        }
    }
    serde_json::from_value::<fusion_flow::Flow>(flow.clone())
        .map_err(|e| format!("the flow doesn't read: {e}"))?;
    let mut warnings = Vec::new();
    // nothing secret leaves: a param equal to a plugin's secret refuses
    let mut values = Vec::new();
    strings_in(&flow["nodes"], &mut values);
    for h in have {
        for s in h.secrets.iter().filter(|s| s.len() >= 4) {
            if values.iter().any(|v| v.contains(s.as_str())) {
                return Err(format!(
                    "a node's settings hold the secret of the plugin `{}`: take it out of the flow (the plugin's \
                     settings keep it) and publish again",
                    h.plugin.id
                ));
            }
        }
    }
    for v in &values {
        let looks_local = v.starts_with("/Users/")
            || v.starts_with("/home/")
            || (v.len() > 2 && v.as_bytes()[1] == b':' && v.as_bytes()[2] == b'\\');
        if looks_local {
            warnings.push(format!(
                "a node's settings name a path on this computer (`{v}`): others won't have it"
            ));
        }
    }
    for f in crate::workflow::flows_used(&flow) {
        warnings.push(format!(
            "it runs the flow `{f}`, which isn't published with it: publish that too, or others' copies will wait for it"
        ));
    }
    let mut files = BTreeMap::new();
    let folder = format!("workflows/{}", draft.id);
    let mut bundled = Vec::new();
    let mut required = Vec::new();
    for used in crate::workflow::plugins_used(&flow) {
        let Some(h) = have.iter().find(|h| h.plugin.id == used) else {
            return Err(format!(
                "the flow uses the plugin `{used}`, which this Fusion doesn't have: install it, then publish"
            ));
        };
        if h.built_in {
            required.push(Need {
                id: used.clone(),
                version: (!h.plugin.version.is_empty()).then(|| format!(">={}", h.plugin.version)),
            });
        } else {
            files_of(
                &h.plugin.dir,
                &format!("{folder}/plugins/{used}"),
                &mut files,
            )?;
            bundled.push(used.clone());
        }
    }
    let w = Workflow {
        format: crate::FORMAT,
        id: draft.id.clone(),
        name: if draft.name.trim().is_empty() {
            draft.id.clone()
        } else {
            draft.name.clone()
        },
        version: draft.version.clone(),
        description: draft.description.clone(),
        author: draft.author.clone(),
        fusion: Some(
            draft
                .fusion
                .clone()
                .unwrap_or_else(|| default_range(fusion)),
        ),
        tags: draft.tags.clone(),
        requires: Requires {
            plugins: required.clone(),
        },
        flow,
    };
    files.insert(
        format!("{folder}/{}", crate::workflow::FILE),
        crate::workflow::to_yaml(&w)?.into_bytes(),
    );
    if !draft.description.trim().is_empty() {
        let readme = format!("# {}\n\n{}\n", w.name, draft.description.trim());
        files.insert(format!("{folder}/README.md"), readme.into_bytes());
    }
    finish(Bundle {
        kind: "workflow".into(),
        id: draft.id.clone(),
        version: draft.version.clone(),
        folder,
        files,
        bundled,
        required: required.into_iter().map(|n| n.id).collect(),
        warnings,
    })
}

/// A plugin this Fusion has made into a plugin bundle (`plugins/<id>/`).
pub fn plugin_bundle(h: &HavePlugin) -> Result<Bundle, String> {
    let p = &h.plugin;
    if h.built_in {
        return Err(format!(
            "`{}` is built into Fusion: everyone has it already",
            p.id
        ));
    }
    if !crate::workflow::version_ok(&p.version) {
        return Err(format!(
            "`{}` has no version others can compare (version: 1.0.0 in its plugin.yml)",
            p.id
        ));
    }
    let folder = format!("plugins/{}", p.id);
    let mut files = BTreeMap::new();
    files_of(&p.dir, &folder, &mut files)?;
    finish(Bundle {
        kind: "plugin".into(),
        id: p.id.clone(),
        version: p.version.clone(),
        folder,
        files,
        bundled: Vec::new(),
        required: Vec::new(),
        warnings: p.warnings.iter().map(ToString::to_string).collect(),
    })
}

/// A bundle checked as the registry's CI and an install would check it: written into a scratch registry, read.
pub fn check_bundle(b: &Bundle, scratch: &Path, fusion: &str) -> Result<(), String> {
    let _ = std::fs::remove_dir_all(scratch);
    std::fs::create_dir_all(scratch).map_err(|e| e.to_string())?;
    std::fs::write(
        scratch.join(crate::catalog::FILE),
        "format: 1\nname: check\n",
    )
    .map_err(|e| e.to_string())?;
    let dir = b.write(scratch)?;
    let item = match b.kind.as_str() {
        "workflow" => crate::catalog::workflow_item(&dir, "check", "local", fusion),
        _ => crate::catalog::plugin_item(&dir, "check", "local", fusion),
    };
    let _ = std::fs::remove_dir_all(scratch);
    if item.problems.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "the bundle doesn't pass the registry's checks: {}",
            item.problems.join("; ")
        ))
    }
}

/// GitHub's REST API, as publishing uses it.
pub trait GitHub {
    /// One call: `method` on `path` (`/repos/o/r`), with a JSON body; the status and the JSON answered.
    fn call(&self, method: &str, path: &str, body: Option<&Value>) -> Result<(u16, Value), String>;
}

/// GitHub's API reached over HTTPS with a token.
pub struct Api {
    pub token: String,
    pub base: String,
}

impl Api {
    pub fn new(token: &str) -> Api {
        Api {
            token: token.trim().into(),
            base: "https://api.github.com".into(),
        }
    }
}

impl GitHub for Api {
    fn call(&self, method: &str, path: &str, body: Option<&Value>) -> Result<(u16, Value), String> {
        let url = format!("{}{path}", self.base);
        let agent = crate::registry::agent(Duration::from_secs(60));
        let mut req = ureq::http::Request::builder()
            .method(method)
            .uri(&url)
            .header("Accept", "application/vnd.github+json")
            .header("X-GitHub-Api-Version", "2022-11-28")
            .header("User-Agent", "Fusion")
            .header("Authorization", format!("Bearer {}", self.token));
        let resp = match body {
            Some(b) => {
                req = req.header("Content-Type", "application/json");
                let r = req.body(b.to_string()).map_err(|e| e.to_string())?;
                agent.run(r)
            }
            None => {
                let r = req.body(()).map_err(|e| e.to_string())?;
                agent.run(r)
            }
        }
        .map_err(|e| format!("GitHub didn't answer: {e}"))?;
        let status = resp.status().as_u16();
        let text = resp.into_body().read_to_string().unwrap_or_default();
        let v = serde_json::from_str(&text).unwrap_or(Value::String(text));
        Ok((status, v))
    }
}

fn said(v: &Value) -> String {
    let msg = v["message"].as_str().unwrap_or("");
    let errs: Vec<String> = v["errors"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|e| {
            e["message"]
                .as_str()
                .map(str::to_string)
                .unwrap_or_else(|| e.to_string())
        })
        .collect();
    if errs.is_empty() {
        msg.to_string()
    } else {
        format!("{msg} ({})", errs.join("; "))
    }
}

fn ok(gh: &dyn GitHub, method: &str, path: &str, body: Option<&Value>) -> Result<Value, String> {
    let (status, v) = gh.call(method, path, body)?;
    match status {
        200..=299 => Ok(v),
        401 => Err("GitHub didn't take the token: sign in again on the Marketplace page, or run `gh auth login`".into()),
        403 if said(&v).contains("rate limit") => Err("GitHub's rate limit is reached: try again in an hour".into()),
        403 => Err(format!(
            "GitHub refused {method} {path}: the token needs the `public_repo` (or `repo`) scope: {}",
            said(&v)
        )),
        _ => Err(format!("GitHub answered {status} to {method} {path}: {}", said(&v))),
    }
}

/// Where a pull request was opened.
#[derive(Clone, Debug, PartialEq)]
pub struct Opened {
    pub url: String,
    pub number: u64,
    pub branch: String,
    /// The repository the branch is in (the publisher's fork, or the registry itself).
    pub head_repo: String,
}

/// `b` sent to `owner/repo` as a pull request. `title` and `body` describe it.
pub fn open_pr(
    gh: &dyn GitHub,
    owner: &str,
    repo: &str,
    b: &Bundle,
    title: &str,
    body: &str,
) -> Result<Opened, String> {
    let me = ok(gh, "GET", "/user", None)?;
    let login = me["login"]
        .as_str()
        .ok_or("GitHub didn't say who the token belongs to")?
        .to_string();
    let upstream = ok(gh, "GET", &format!("/repos/{owner}/{repo}"), None)?;
    let base = upstream["default_branch"]
        .as_str()
        .unwrap_or("main")
        .to_string();
    let can_push = upstream["permissions"]["push"].as_bool().unwrap_or(false);
    let head_repo = if can_push {
        format!("{owner}/{repo}")
    } else {
        let fork = ok(
            gh,
            "POST",
            &format!("/repos/{owner}/{repo}/forks"),
            Some(&json!({})),
        )?;
        let name = fork["full_name"]
            .as_str()
            .map(str::to_string)
            .unwrap_or_else(|| format!("{login}/{repo}"));
        // a fork takes a moment to be there; an old one may be behind
        let mut ready = false;
        for i in 0..20 {
            if let Ok((200, _)) =
                gh.call("GET", &format!("/repos/{name}/git/ref/heads/{base}"), None)
            {
                ready = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(500 * (i + 1).min(4)));
        }
        if !ready {
            return Err(format!(
                "GitHub made the fork {name} but it isn't ready yet: try again in a minute"
            ));
        }
        let _ = gh.call(
            "POST",
            &format!("/repos/{name}/merge-upstream"),
            Some(&json!({"branch": base})),
        );
        name
    };
    let up_ref = ok(
        gh,
        "GET",
        &format!("/repos/{owner}/{repo}/git/ref/heads/{base}"),
        None,
    )?;
    let parent = up_ref["object"]["sha"]
        .as_str()
        .ok_or("GitHub didn't say where the registry's branch is")?
        .to_string();
    let commit = ok(
        gh,
        "GET",
        &format!("/repos/{head_repo}/git/commits/{parent}"),
        None,
    )?;
    let base_tree = commit["tree"]["sha"]
        .as_str()
        .ok_or("GitHub didn't give the registry's tree")?
        .to_string();
    // files the item had before and doesn't now are taken away
    let tree_now = ok(
        gh,
        "GET",
        &format!("/repos/{head_repo}/git/trees/{base_tree}?recursive=1"),
        None,
    )?;
    let prefix = format!("{}/", b.folder);
    let old: BTreeSet<String> = tree_now["tree"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|e| e["type"] == "blob")
        .filter_map(|e| e["path"].as_str())
        .filter(|p| p.starts_with(&prefix))
        .map(str::to_string)
        .collect();
    let mut entries = Vec::new();
    for (path, bytes) in &b.files {
        let blob = ok(
            gh,
            "POST",
            &format!("/repos/{head_repo}/git/blobs"),
            Some(&json!({
                "content": base64::engine::general_purpose::STANDARD.encode(bytes),
                "encoding": "base64",
            })),
        )?;
        let sha = blob["sha"].as_str().ok_or("GitHub didn't keep a file")?;
        entries.push(json!({"path": path, "mode": "100644", "type": "blob", "sha": sha}));
    }
    for gone in old.iter().filter(|p| !b.files.contains_key(*p)) {
        entries.push(json!({"path": gone, "mode": "100644", "type": "blob", "sha": Value::Null}));
    }
    let tree = ok(
        gh,
        "POST",
        &format!("/repos/{head_repo}/git/trees"),
        Some(&json!({"base_tree": base_tree, "tree": entries})),
    )?;
    let tree_sha = tree["sha"].as_str().ok_or("GitHub didn't make the tree")?;
    let made = ok(
        gh,
        "POST",
        &format!("/repos/{head_repo}/git/commits"),
        Some(&json!({"message": title, "tree": tree_sha, "parents": [parent]})),
    )?;
    let commit_sha = made["sha"]
        .as_str()
        .ok_or("GitHub didn't make the commit")?;
    let branch = format!("fusion/publish/{}-{}-{}", b.kind, b.id, b.version);
    let (status, v) = gh.call(
        "POST",
        &format!("/repos/{head_repo}/git/refs"),
        Some(&json!({"ref": format!("refs/heads/{branch}"), "sha": commit_sha})),
    )?;
    match status {
        200..=299 => {}
        422 => {
            ok(
                gh,
                "PATCH",
                &format!("/repos/{head_repo}/git/refs/heads/{branch}"),
                Some(&json!({"sha": commit_sha, "force": true})),
            )?;
        }
        _ => {
            return Err(format!(
                "GitHub answered {status} making the branch: {}",
                said(&v)
            ));
        }
    }
    let head = if can_push {
        branch.clone()
    } else {
        format!("{}:{branch}", head_repo.split('/').next().unwrap_or(&login))
    };
    let (status, pr) = gh.call(
        "POST",
        &format!("/repos/{owner}/{repo}/pulls"),
        Some(&json!({"title": title, "head": head, "base": base, "body": body, "maintainer_can_modify": true})),
    )?;
    let pr = match status {
        200..=299 => pr,
        422 if said(&pr).contains("already exists") => {
            let list = ok(
                gh,
                "GET",
                &format!("/repos/{owner}/{repo}/pulls?state=open&head={head}"),
                None,
            )?;
            list.as_array()
                .and_then(|a| a.first())
                .cloned()
                .ok_or("GitHub says the pull request exists but didn't list it")?
        }
        _ => {
            return Err(format!(
                "GitHub answered {status} opening the pull request: {}",
                said(&pr)
            ));
        }
    };
    Ok(Opened {
        url: pr["html_url"].as_str().unwrap_or_default().to_string(),
        number: pr["number"].as_u64().unwrap_or(0),
        branch,
        head_repo,
    })
}

/// The pull request's title and text for a bundle.
pub fn pr_text(b: &Bundle, d: &Draft, asks: &Value) -> (String, String) {
    let verb = if d.notes.trim().is_empty() {
        "Add"
    } else {
        "Update"
    };
    let title = format!("{verb} {} {} {}", b.kind, b.id, b.version);
    let mut body = String::new();
    if !d.description.trim().is_empty() {
        body.push_str(d.description.trim());
        body.push_str("\n\n");
    }
    if !d.notes.trim().is_empty() {
        body.push_str("## What changed\n\n");
        body.push_str(d.notes.trim());
        body.push_str("\n\n");
    }
    body.push_str("## What it asks for\n\n");
    let list = |k: &str| -> String {
        let v: Vec<String> = asks[k]
            .as_array()
            .into_iter()
            .flatten()
            .map(|x| format!("`{}`", x.as_str().unwrap_or_default()))
            .collect();
        if v.is_empty() {
            "none".into()
        } else {
            v.join(", ")
        }
    };
    body.push_str(&format!("- Hosts it calls: {}\n", list("network")));
    body.push_str(&format!("- Programs it runs: {}\n", list("programs")));
    body.push_str(&format!("- Events it hooks: {}\n", list("hooks")));
    if !b.bundled.is_empty() {
        body.push_str(&format!("- Plugins it bundles: {}\n", b.bundled.join(", ")));
    }
    if !b.required.is_empty() {
        body.push_str(&format!("- Plugins it needs: {}\n", b.required.join(", ")));
    }
    body.push_str("\nPublished from Fusion.\n");
    (title, body)
}

/// A GitHub token: the one saved for the marketplace, else GitHub CLI's (`gh auth token`) when it's signed in,
/// else `GITHUB_TOKEN` or `GH_TOKEN`.
pub fn token(saved: Option<String>) -> Option<String> {
    if let Some(t) = saved.filter(|t| !t.trim().is_empty()) {
        return Some(t);
    }
    if fusion_plugins::folder::find_program("gh").is_some()
        && let Ok(out) = std::process::Command::new("gh")
            .args(["auth", "token"])
            .output()
        && out.status.success()
    {
        let t = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if !t.is_empty() {
            return Some(t);
        }
    }
    ["GITHUB_TOKEN", "GH_TOKEN"]
        .iter()
        .find_map(|k| std::env::var(k).ok().filter(|t| !t.trim().is_empty()))
}

/// One answer of a list or a file on GitHub.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Page {
    pub status: u16,
    pub body: Value,
    /// The next page's address.
    pub next: Option<String>,
    /// GitHub has said enough for now: when it answers again, in seconds since 1970.
    pub again: Option<i64>,
}

/// The address `rel="next"` has in a `Link` header, when it's on `base`.
fn next_in(link: &str, base: &str) -> Option<String> {
    link.split(',').find_map(|part| {
        let (url, rel) = part.split_once(';')?;
        let url = url.trim().strip_prefix('<')?.strip_suffix('>')?;
        (rel.contains("rel=\"next\"") && url.starts_with(&format!("{base}/")))
            .then(|| url.to_string())
    })
}

/// Reads from GitHub: `path` is `/repos/…`, or a whole address a page gave as its next. Without a token, only what's
/// public, and less often.
pub fn read(base: &str, token: Option<&str>, path: &str, accept: &str) -> Result<Page, String> {
    let url = if path.starts_with(&format!("{base}/")) {
        path.to_string()
    } else {
        format!("{base}{path}")
    };
    let mut req = crate::registry::agent(Duration::from_secs(90))
        .get(&url)
        .header("Accept", accept)
        .header("X-GitHub-Api-Version", "2022-11-28")
        .header("User-Agent", "Fusion");
    if let Some(t) = token.map(str::trim).filter(|t| !t.is_empty()) {
        req = req.header("Authorization", format!("Bearer {t}"));
    }
    let resp = req
        .call()
        .map_err(|e| format!("GitHub didn't answer: {e}"))?;
    let status = resp.status().as_u16();
    let head = |k: &str| {
        resp.headers()
            .get(k)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string)
    };
    let next = head("link").and_then(|l| next_in(&l, base));
    let number = |k: &str| head(k).and_then(|v| v.trim().parse::<i64>().ok());
    let again = if matches!(status, 403 | 429) {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(0));
        match (number("retry-after"), number("x-ratelimit-remaining")) {
            (Some(s), _) => Some(now + s),
            (None, Some(0)) => Some(number("x-ratelimit-reset").unwrap_or(now + 3600)),
            _ => None,
        }
    } else {
        None
    };
    let raw = accept.contains(".raw");
    let text = resp
        .into_body()
        .with_config()
        .limit(64 << 20)
        .read_to_string()
        .map_err(|e| format!("GitHub's answer broke off: {e}"))?;
    let body = if raw && status == 200 {
        Value::String(text)
    } else {
        serde_json::from_str(&text).unwrap_or(Value::String(text))
    };
    Ok(Page {
        status,
        body,
        next,
        again,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[test]
    fn the_next_page_is_only_ever_on_the_same_server() {
        let base = "https://api.github.com";
        let l = "<https://api.github.com/x?page=1>; rel=\"prev\", <https://api.github.com/x?page=3>; rel=\"next\"";
        assert_eq!(
            next_in(l, base).as_deref(),
            Some("https://api.github.com/x?page=3")
        );
        assert_eq!(
            next_in(
                "<https://api.github.com.evil.example/x>; rel=\"next\"",
                base
            ),
            None
        );
        assert_eq!(
            next_in("<https://api.github.com/x>; rel=\"last\"", base),
            None
        );
    }

    /// GitHub answered from a script: each call matched by method and path prefix, the calls kept.
    struct Fake {
        answers: Vec<(String, String, u16, Value)>,
        calls: Mutex<Vec<(String, String, Option<Value>)>>,
    }

    impl GitHub for Fake {
        fn call(
            &self,
            method: &str,
            path: &str,
            body: Option<&Value>,
        ) -> Result<(u16, Value), String> {
            if let Ok(mut c) = self.calls.lock() {
                c.push((method.into(), path.into(), body.cloned()));
            }
            // the longest matching path answers
            self.answers
                .iter()
                .filter(|(m, p, _, _)| m == method && path.starts_with(p.as_str()))
                .max_by_key(|(_, p, _, _)| p.len())
                .map(|(_, _, s, v)| (*s, v.clone()))
                .ok_or_else(|| format!("no answer for {method} {path}"))
        }
    }

    fn a(m: &str, p: &str, s: u16, v: Value) -> (String, String, u16, Value) {
        (m.into(), p.into(), s, v)
    }

    fn bundle() -> Bundle {
        let mut files = BTreeMap::new();
        files.insert(
            "workflows/notes/workflow.yml".to_string(),
            b"format: 1\n".to_vec(),
        );
        Bundle {
            kind: "workflow".into(),
            id: "notes".into(),
            version: "1.0.0".into(),
            folder: "workflows/notes".into(),
            files,
            bundled: vec![],
            required: vec![],
            warnings: vec![],
        }
    }

    fn common(push: bool) -> Vec<(String, String, u16, Value)> {
        vec![
            a("GET", "/user", 200, json!({"login": "sara"})),
            a(
                "GET",
                "/repos/fusion/market/git/ref/heads/main",
                200,
                json!({"object": {"sha": "p1"}}),
            ),
            a(
                "GET",
                "/repos/fusion/market",
                200,
                json!({"default_branch": "main", "permissions": {"push": push}}),
            ),
            a(
                "POST",
                "/repos/fusion/market/forks",
                202,
                json!({"full_name": "sara/market"}),
            ),
            a(
                "GET",
                "/repos/sara/market/git/ref/heads/main",
                200,
                json!({}),
            ),
            a("POST", "/repos/sara/market/merge-upstream", 200, json!({})),
            a(
                "GET",
                "/repos/fusion/market/git/commits/",
                200,
                json!({"tree": {"sha": "t0"}}),
            ),
            a(
                "GET",
                "/repos/sara/market/git/commits/",
                200,
                json!({"tree": {"sha": "t0"}}),
            ),
            a(
                "GET",
                "/repos/fusion/market/git/trees/",
                200,
                json!({"tree": []}),
            ),
            a(
                "GET",
                "/repos/sara/market/git/trees/",
                200,
                json!({"tree": []}),
            ),
            a(
                "POST",
                "/repos/fusion/market/pulls",
                201,
                json!({"html_url": "https://github.com/fusion/market/pull/7", "number": 7}),
            ),
            a("POST", "/repos/", 201, json!({"sha": "x1"})),
        ]
    }

    #[test]
    fn a_pull_request_is_opened_from_a_fork() {
        let mut answers = common(false);
        // the fork's tree has a file the item no longer has, and one outside it
        answers.retain(|(m, p, _, _)| !(m == "GET" && p == "/repos/sara/market/git/trees/"));
        answers.push(a(
            "GET",
            "/repos/sara/market/git/trees/",
            200,
            json!({"tree": [{"type": "blob", "path": "workflows/notes/old.txt"}, {"type": "blob", "path": "README.md"}]}),
        ));
        let gh = Fake {
            answers,
            calls: Mutex::new(Vec::new()),
        };
        let o = open_pr(
            &gh,
            "fusion",
            "market",
            &bundle(),
            "Add workflow notes 1.0.0",
            "body",
        );
        let o = match o {
            Ok(o) => o,
            Err(e) => panic!("{e}"),
        };
        assert_eq!(o.number, 7);
        assert_eq!(o.head_repo, "sara/market");
        assert_eq!(o.branch, "fusion/publish/workflow-notes-1.0.0");
        let calls = gh.calls.lock().map(|c| c.clone()).unwrap_or_default();
        let tree = calls
            .iter()
            .find(|(m, p, _)| m == "POST" && p.ends_with("/git/trees"))
            .and_then(|(_, _, b)| b.clone())
            .unwrap_or_default();
        let paths: Vec<(String, bool)> = tree["tree"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|e| {
                (
                    e["path"].as_str().unwrap_or("").to_string(),
                    e["sha"].is_null(),
                )
            })
            .collect();
        assert!(paths.contains(&("workflows/notes/workflow.yml".into(), false)));
        assert!(paths.contains(&("workflows/notes/old.txt".into(), true)));
        assert!(!paths.iter().any(|(p, _)| p == "README.md"));
        let pr = calls
            .iter()
            .find(|(m, p, _)| m == "POST" && p.ends_with("/pulls"))
            .and_then(|(_, _, b)| b.clone())
            .unwrap_or_default();
        assert_eq!(pr["head"], "sara:fusion/publish/workflow-notes-1.0.0");
    }

    #[test]
    fn a_publisher_who_can_push_needs_no_fork() {
        let gh = Fake {
            answers: common(true),
            calls: Mutex::new(Vec::new()),
        };
        let o = open_pr(&gh, "fusion", "market", &bundle(), "t", "b");
        assert!(
            matches!(&o, Ok(o) if o.head_repo == "fusion/market"),
            "{o:?}"
        );
        let calls = gh.calls.lock().map(|c| c.clone()).unwrap_or_default();
        assert!(!calls.iter().any(|(_, p, _)| p.ends_with("/forks")));
    }

    #[test]
    fn a_bad_token_says_what_to_do() {
        let gh = Fake {
            answers: vec![a(
                "GET",
                "/user",
                401,
                json!({"message": "Bad credentials"}),
            )],
            calls: Mutex::new(Vec::new()),
        };
        let e = open_pr(&gh, "o", "r", &bundle(), "t", "b")
            .err()
            .unwrap_or_default();
        assert!(e.contains("sign in again"), "{e}");
    }

    #[test]
    fn pr_text_lists_what_it_asks() {
        let (t, body) = pr_text(
            &bundle(),
            &Draft {
                description: "Notes from meetings.".into(),
                ..Draft::default()
            },
            &json!({"network": ["api.deepl.com"], "programs": [], "hooks": []}),
        );
        assert_eq!(t, "Add workflow notes 1.0.0");
        assert!(body.contains("`api.deepl.com`"));
        assert!(body.contains("Programs it runs: none"));
    }
}
