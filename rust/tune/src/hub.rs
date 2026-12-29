//! An adapter published to the Hugging Face Hub (ADR-034, part 3): a model repository, private unless the owner
//! says otherwise, holding `adapter.safetensors`, `adapter.json` and a model card (`README.md`) with the base model,
//! how it was trained and its held-out evaluation. Never the answers or any text from the owner's recordings: only
//! the matrix and numbers about it.
//!
//! The Hub's own upload protocol (what huggingface_hub does): `POST /api/repos/create`, `POST
//! /api/models/{repo}/preupload/main` (which files go through LFS), the LFS batch API and a `PUT` per LFS object,
//! then one commit, `POST /api/models/{repo}/commit/main` as NDJSON. The token is the owner's write token, kept in
//! `<home>/tune/hub.json` (owner-only) and never shown back; `HF_TOKEN` in the environment works too.

use std::path::{Path, PathBuf};
use std::time::Duration;

use fusion_config::{PyError, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::store::value_error;

pub const ENDPOINT: &str = "https://huggingface.co";

/// `<home>/tune/hub.json`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Setup {
    #[serde(default)]
    pub token: String,
    /// The account the token belongs to (from whoami).
    #[serde(default)]
    pub user: String,
    /// Another Hub (tests; a mirror); empty: huggingface.co.
    #[serde(default)]
    pub endpoint: String,
}

/// The setup's name in the home (fusion_config::vault keeps it in the OS's secret store when the home uses one).
const REL: &str = "tune/hub.json";

fn path(home: &Path) -> PathBuf {
    crate::adapter::dir(home).join("hub.json")
}

pub fn setup(home: &Path) -> Setup {
    let mut s: Setup = fusion_config::vault::read_to_string(home, REL)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    if s.token.is_empty()
        && let Ok(t) = std::env::var("HF_TOKEN")
    {
        s.token = t.trim().to_string();
    }
    s
}

pub fn save(home: &Path, s: &Setup) -> Result<()> {
    let p = path(home);
    let text = serde_json::to_string_pretty(s).map_err(|e| value_error(e.to_string()))?;
    // the OS's secret store when the home keeps its secrets there, else the file (owner-only)
    fusion_config::vault::write_or_disk(home, REL, text.as_bytes())
        .map_err(|e| fusion_config::path::os_error(&e, &p.to_string_lossy()))
}

/// The kinds of repository Fusion makes there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Repo {
    Model,
    Dataset,
}

impl Repo {
    fn word(self) -> &'static str {
        match self {
            Repo::Model => "model",
            Repo::Dataset => "dataset",
        }
    }
}

pub struct Hub {
    endpoint: String,
    token: String,
    agent: ureq::Agent,
}

fn unreachable(e: impl std::fmt::Display) -> PyError {
    PyError::new(
        "ConnectionError",
        format!("the Hugging Face Hub isn't answering: {e}"),
    )
}

impl Hub {
    pub fn new(s: &Setup) -> Result<Hub> {
        if s.token.is_empty() {
            return Err(value_error(
                "no Hugging Face token yet: add a write token (huggingface.co › Settings › Access Tokens)",
            ));
        }
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_connect(Some(Duration::from_secs(20)))
            .timeout_recv_response(Some(Duration::from_secs(300)))
            .http_status_as_error(false)
            .tls_config(
                ureq::tls::TlsConfig::builder()
                    .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                    .build(),
            )
            .build()
            .into();
        Ok(Hub {
            endpoint: if s.endpoint.is_empty() {
                ENDPOINT.into()
            } else {
                s.endpoint.trim_end_matches('/').to_string()
            },
            token: s.token.clone(),
            agent,
        })
    }

    fn done(
        &self,
        what: &str,
        r: std::result::Result<ureq::http::Response<ureq::Body>, ureq::Error>,
        ok_also: &[u16],
    ) -> Result<Value> {
        let mut r = r.map_err(unreachable)?;
        let status = r.status().as_u16();
        let text = r.body_mut().read_to_string().unwrap_or_default();
        if status == 401 || status == 403 {
            return Err(PyError::new(
                "PermissionError",
                format!("the Hub refused the token ({what}): it needs write access"),
            ));
        }
        if !(200..300).contains(&status) && !ok_also.contains(&status) {
            let short: String = text.chars().take(300).collect();
            return Err(PyError::new(
                "RuntimeError",
                format!("the Hub said {status} to {what}: {short}"),
            ));
        }
        Ok(serde_json::from_str(&text).unwrap_or(Value::Null))
    }

    fn post(
        &self,
        url: &str,
        ctype: &str,
        body: &[u8],
        what: &str,
        ok_also: &[u16],
    ) -> Result<Value> {
        let r = self
            .agent
            .post(url)
            .header("Authorization", &format!("Bearer {}", self.token))
            .header("Content-Type", ctype)
            .header(
                "Accept",
                if ctype.contains("lfs") {
                    ctype
                } else {
                    "application/json"
                },
            )
            .send(body);
        self.done(what, r, ok_also)
    }

    /// Who the token belongs to.
    pub fn whoami(&self) -> Result<String> {
        let r = self
            .agent
            .get(&format!("{}/api/whoami-v2", self.endpoint))
            .header("Authorization", &format!("Bearer {}", self.token))
            .call();
        let v = self.done("who am I", r, &[])?;
        v.get("name")
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| PyError::new("RuntimeError", "the Hub didn't say whose token it is"))
    }

    /// The repository made (one already there is fine).
    pub fn create(&self, kind: Repo, repo: &str, private: bool) -> Result<()> {
        let (org, name) = repo.split_once('/').unwrap_or(("", repo));
        let mut body = json!({"type": kind.word(), "name": name, "private": private});
        if !org.is_empty() {
            body["organization"] = json!(org);
        }
        self.post(
            &format!("{}/api/repos/create", self.endpoint),
            "application/json",
            body.to_string().as_bytes(),
            "making the repository",
            &[409],
        )
        .map(|_| ())
    }

    /// Files committed in one commit: `(path in the repo, bytes)`.
    pub fn commit(
        &self,
        kind: Repo,
        repo: &str,
        files: &[(String, Vec<u8>)],
        summary: &str,
    ) -> Result<String> {
        let api = format!("{}/api/{}s/{repo}", self.endpoint, kind.word());
        // which go through LFS
        let pre = self.post(
            &format!("{api}/preupload/main"),
            "application/json",
            json!({"files": files.iter().map(|(p, b)| json!({
                "path": p, "size": b.len(), "sample": b64(&b[..b.len().min(512)]),
            })).collect::<Vec<_>>()})
            .to_string()
            .as_bytes(),
            "checking the files",
            &[],
        )?;
        let lfs: Vec<&str> = pre
            .get("files")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[])
            .iter()
            .filter(|f| f.get("uploadMode").and_then(Value::as_str) == Some("lfs"))
            .filter_map(|f| f.get("path").and_then(Value::as_str))
            .collect();
        let mut lines =
            vec![json!({"key": "header", "value": {"summary": summary, "description": ""}})];
        let mut objects = Vec::new();
        for (p, b) in files {
            if lfs.contains(&p.as_str()) {
                let oid = hex(&Sha256::digest(b));
                objects.push((oid.clone(), b));
                lines.push(json!({"key": "lfsFile", "value": {"path": p, "algo": "sha256", "oid": oid, "size": b.len()}}));
            } else {
                lines.push(json!({"key": "file", "value": {"path": p, "content": b64(b), "encoding": "base64"}}));
            }
        }
        if !objects.is_empty() {
            let batch = self.post(
                &format!("{}.git/info/lfs/objects/batch", self.url(kind, repo)),
                "application/vnd.git-lfs+json",
                json!({"operation": "upload", "transfers": ["basic"], "hash_algo": "sha256",
                       "objects": objects.iter().map(|(o, b)| json!({"oid": o, "size": b.len()})).collect::<Vec<_>>()})
                .to_string()
                .as_bytes(),
                "starting the upload",
                &[],
            )?;
            for obj in batch
                .get("objects")
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or(&[])
            {
                let oid = obj.get("oid").and_then(Value::as_str).unwrap_or("");
                let Some((_, bytes)) = objects.iter().find(|(o, _)| o == oid) else {
                    continue;
                };
                if let Some(e) = obj.get("error") {
                    return Err(PyError::new(
                        "RuntimeError",
                        format!("the Hub refused a file: {e}"),
                    ));
                }
                // no upload action: the Hub has it already
                let Some(up) = obj.pointer("/actions/upload") else {
                    continue;
                };
                let href = up.get("href").and_then(Value::as_str).unwrap_or("");
                let mut put = self.agent.put(href);
                for (k, v) in up
                    .get("header")
                    .and_then(Value::as_object)
                    .into_iter()
                    .flatten()
                {
                    put = put.header(k, v.as_str().unwrap_or(""));
                }
                self.done("uploading", put.send(bytes.as_slice()), &[])?;
                if let Some(verify) = obj.pointer("/actions/verify") {
                    let href = verify.get("href").and_then(Value::as_str).unwrap_or("");
                    self.post(
                        href,
                        "application/vnd.git-lfs+json",
                        json!({"oid": oid, "size": bytes.len()})
                            .to_string()
                            .as_bytes(),
                        "checking the upload",
                        &[],
                    )?;
                }
            }
        }
        let ndjson: String = lines.iter().map(|l| format!("{l}\n")).collect();
        let done = self.post(
            &format!("{api}/commit/main"),
            "application/x-ndjson",
            ndjson.as_bytes(),
            "committing",
            &[],
        )?;
        Ok(done
            .get("commitOid")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string())
    }

    pub fn url(&self, kind: Repo, repo: &str) -> String {
        match kind {
            Repo::Model => format!("{}/{repo}", self.endpoint),
            Repo::Dataset => format!("{}/datasets/{repo}", self.endpoint),
        }
    }
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Standard base64 with padding.
pub fn b64(b: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(b.len().div_ceil(3) * 4);
    for c in b.chunks(3) {
        let n = (u32::from(c[0]) << 16)
            | (u32::from(*c.get(1).unwrap_or(&0)) << 8)
            | u32::from(*c.get(2).unwrap_or(&0));
        for k in 0..4 {
            if k <= c.len() {
                out.push(T[((n >> (18 - 6 * k)) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// A repository name the Hub takes: `owner/name`, letters, digits, `-`, `_`, `.`.
pub fn check_repo(repo: &str) -> Result<()> {
    let ok = |s: &str| {
        !s.is_empty()
            && s.len() <= 96
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
            && !s.starts_with(['-', '.'])
    };
    match repo.split_once('/') {
        Some((o, n)) if ok(o) && ok(n) => Ok(()),
        _ => Err(value_error("repo: owner/name, letters, digits, -, _ and .")),
    }
}

/// The model card: what it is, how it was made, how it does, how to use it. No text from the owner's recordings.
pub fn card(about: &Value, repo: &str) -> String {
    let base = about.get("base").and_then(Value::as_str).unwrap_or("");
    let model = base.strip_prefix("fastembed:").unwrap_or(base);
    let dim = about.get("dim").and_then(Value::as_u64).unwrap_or(0);
    let r = |p: &str| about.pointer(p).and_then(Value::as_f64).unwrap_or(0.0);
    let n = |p: &str| about.pointer(p).and_then(Value::as_u64).unwrap_or(0);
    let hf_base = base.starts_with("fastembed:sentence-transformers/");
    let mut head = String::from(
        "---\nlibrary_name: fusion\ntags:\n- sentence-similarity\n- embedding-adapter\n- fusion\n",
    );
    if hf_base {
        head.push_str(&format!("base_model: {model}\n"));
    }
    head.push_str("---\n\n");
    format!(
        "{head}# {repo}\n\nA linear adapter for the embedding model `{model}`, made with Fusion from its owner's own answers \
         to \"are these two similar?\". It maps the model's unit vectors (`{dim}` numbers): `y = W x`, then unit length \
         again (`W` is `weight` in `adapter.safetensors`, `[{dim}, {dim}]`, float32: the layout of a bias-free linear \
         layer).\n\n## How it was made\n\n- {train} answers to learn from ({graph} of them free labels from a knowledge \
         graph), {val} to pick the training step, {test} kept aside to judge it.\n- Trained from the identity with \
         CoSENT, in-batch negatives and a pull back to the model (Fusion, ADR-034).\n- The answers and the texts they \
         were about are not published; only the matrix and these numbers are.\n\n## How it does on answers it never \
         saw\n\n| | Before | After |\n|---|---|---|\n| Found first (recall@1) | {b1:.3} | {a1:.3} |\n| Found in the top 5 \
         | {b5:.3} | {a5:.3} |\n| Mean reciprocal rank | {bm:.3} | {am:.3} |\n| AUC of the pairs | {ba:.3} | {aa:.3} \
         |\n\n{q} queries, each among {c} candidates. Few answers make these numbers rough.\n\n## Use\n\n```python\n\
         from safetensors.numpy import load_file\nimport numpy as np\nW = load_file(\"adapter.safetensors\")[\"weight\"]\n\
         def adapt(v):  # v: the model's embeddings, one per row\n    v = v / np.linalg.norm(v, axis=1, keepdims=True)\n    \
         y = v @ W.T\n    return y / np.linalg.norm(y, axis=1, keepdims=True)\n```\n\nIn sentence-transformers it is a \
         `Dense({dim}, {dim}, bias=False, activation_function=Identity)` after the model's pooling, then `Normalize`.\n",
        train = n("/answers/train"),
        graph = n("/answers/graph"),
        val = n("/answers/val"),
        test = n("/answers/test"),
        b1 = r("/report/before/retrieval/recall_at_1"),
        a1 = r("/report/after/retrieval/recall_at_1"),
        b5 = r("/report/before/retrieval/recall_at_5"),
        a5 = r("/report/after/retrieval/recall_at_5"),
        bm = r("/report/before/retrieval/mrr"),
        am = r("/report/after/retrieval/mrr"),
        ba = r("/report/before/pairs/auc"),
        aa = r("/report/after/pairs/auc"),
        q = n("/report/after/retrieval/queries"),
        c = n("/report/after/retrieval/candidates"),
    )
}

/// Adapter `name` published to `repo`: its address and the commit.
pub fn publish(home: &Path, name: &str, repo: &str, private: bool) -> Result<(String, String)> {
    check_repo(repo)?;
    let hub = Hub::new(&setup(home))?;
    let folder = crate::adapter::folder(home, name);
    let read = |f: &str| {
        let p = folder.join(f);
        fusion_crypt::door::read(&p)
            .map_err(|e| fusion_config::path::os_error(&e, &p.to_string_lossy()))
    };
    let weights = read("adapter.safetensors")?;
    let desc = read("adapter.json")?;
    let about: Value = serde_json::from_slice(&desc).unwrap_or(Value::Null);
    hub.create(Repo::Model, repo, private)?;
    let commit = hub.commit(
        Repo::Model,
        repo,
        &[
            ("adapter.safetensors".into(), weights),
            ("adapter.json".into(), desc),
            ("README.md".into(), card(&about, repo).into_bytes()),
        ],
        &format!("Fusion adapter {name}"),
    )?;
    Ok((hub.url(Repo::Model, repo), commit))
}
