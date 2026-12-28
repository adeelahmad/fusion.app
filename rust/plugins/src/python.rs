//! The Python node (plan P6b, ADR-038): Python code on the canvas, or a `.py` file, run inside the binary.
//!
//! - **The runtime** is CPython 3.12.0 built for WASI by VMware Labs (Apache-2.0, the standard library
//!   inside the module), downloaded once on first use from the npm registry and pinned by size and
//!   SHA-256 (the archive and the module both), into `<home>/runtimes/python-3.12.0/`. Its compiled form is
//!   kept beside it, so it is compiled once. Nothing is downloaded when `<home>/python.json` says
//!   `"download": false`. No Python install, no pip: pure-Python code and packages only.
//! - **The sandbox** is the plugins' WebAssembly one ([`crate::wasm`]), the same on every OS: the code
//!   sees `/code` (its code, read-only), `/work` (its work folder), `/input` (the item's file, read-only)
//!   and `/packages` (`<home>/python/packages`, read-only, when it's there), nothing else: no sockets, no
//!   environment, no keys. Caps: time (`timeout_s`, 60 s), memory (`memory_mb`, 512 MiB) and CPU
//!   (`cpu`, in billions of WebAssembly instructions, 200 by default; fuel).
//! - **Calls out** (ADR-161): only to the hosts its `network` param names, made by Fusion for it
//!   (`import fusion; fusion.http(url)`): HTTPS, no redirects followed, the plugins' own rules ([`crate::net`]). The
//!   hosts are part of what is approved, so approved code can't be pointed somewhere else.
//! - **Ports** (ADR-161): the `inputs` and `outputs` params give a node ports of its own, with types, in place of
//!   `input` and `out`.
//! - **Approval:** code runs only once the owner approved it (by its SHA-256). A node whose code isn't
//!   approved waits, blocked on `python:<first 12 of the hash>`, and the code shows under "waiting" in
//!   `fusion python` and `/api/python` until approved or refused. Code the owner runs directly (`fusion
//!   python run`, `POST /api/python/run`) and code saved from the canvas are approved as they go.
//! - **The memo key** covers the code (a param, or the file's text), the packages (their names, sizes and
//!   times) and the runtime's version, so a change to any of them is new work.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use fusion_flow::contract::{Exec, ExecFailure, ExecStep, Job, Reply};
use fusion_flow::step::{Class, Inputs, StepCtx, StepEnv, StepOutputs, StepSpec, Values};
use fusion_flow::{Port, PortType};
use fusion_flow::{Readiness, ResourceView, Role, Step, StepError};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio_util::sync::CancellationToken;
use wasmtime::{Config, Engine, Module};

use crate::wasm::{Sandbox, reply_of, run_sandboxed, stage_input};

/// The CPython version of the pinned runtime (its folder's name carries it, so a new pin is a new folder).
pub const VERSION: &str = "3.12.0";
/// The step's kind.
pub const KIND: &str = "code.python";
/// What a hash is called in a blocked item's `needs`: `python:` and the hash's first 12 characters.
pub const NEEDS_PREFIX: &str = "python:";

/// One pinned download: a gzipped tar holding the module.
#[derive(Clone, Debug)]
pub struct Pin {
    pub url: &'static str,
    pub size: u64,
    pub sha256: &'static str,
    /// The module's path inside the archive, its size and SHA-256.
    pub member: &'static str,
    pub wasm_size: u64,
    pub wasm_sha256: &'static str,
}

/// `@antonz/python-wasi` 3.12.0 on the npm registry: VMware Labs' `python-3.12.0.wasm` (Apache-2.0).
/// Checksums taken on 2026-12-04.
pub const PIN: Pin = Pin {
    url: "https://registry.npmjs.org/@antonz/python-wasi/-/python-wasi-3.12.0.tgz",
    size: 11_863_708,
    sha256: "4dd16bb7749748d5cf712828e2ea999eff33e254cecf9f1b7a153cbdf9cd9628",
    member: "package/dist/python.wasm",
    wasm_size: 26_267_204,
    wasm_sha256: "e5dc5a398b07b54ea8fdb503bf68fb583d533f10ec3f930963e02b9505f7a763",
};

/// The runner the code is called through (`/code/_fusion_run.py`).
pub const RUNNER: &str = include_str!("python_runner.py");
/// What `import fusion` gives the code (`/code/fusion.py`).
pub const HELPER: &str = include_str!("python_fusion.py");

/// CPU caps are counted in billions of instructions.
const BILLION: u64 = 1_000_000_000;

pub fn sha256_hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    Sha256::digest(bytes)
        .iter()
        .fold(String::with_capacity(64), |mut s, b| {
            let _ = write!(s, "{b:02x}");
            s
        })
}

/// The hosts a node's code may call: its `network` param, in order, each once, lower case.
pub fn hosts_of(params: &Value) -> Vec<String> {
    let mut out: Vec<String> = params
        .get("network")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(|h| h.trim().trim_end_matches('.').to_ascii_lowercase())
        .filter(|h| !h.is_empty())
        .collect();
    out.sort();
    out.dedup();
    out
}

/// What the owner approves: the code, and the hosts it may call when there are any (code without them has the hash
/// it always had).
pub fn approval_text(code: &str, params: &Value) -> String {
    let hosts = hosts_of(params);
    if hosts.is_empty() {
        code.to_string()
    } else {
        format!("# May call: {}\n{code}", hosts.join(", "))
    }
}

/// What a blocked item waits for, for code of this hash.
pub fn needs(hash: &str) -> String {
    format!("{NEEDS_PREFIX}{}", &hash[..hash.len().min(12)])
}

// ------------------------------------------------------------------------------------------------ the runtime

/// The runtime under a home.
#[derive(Clone, Debug)]
pub struct Runtime {
    pub dir: PathBuf,
}

/// The engine Python runs on: epoch interruption (time caps, stops) and fuel (the CPU cap).
pub fn engine() -> Result<&'static Engine, String> {
    static ENGINE: OnceLock<Result<Engine, String>> = OnceLock::new();
    ENGINE
        .get_or_init(|| {
            let mut c = Config::new();
            c.epoch_interruption(true);
            c.consume_fuel(true);
            let e = Engine::new(&c).map_err(|e| format!("the Python engine: {e}"))?;
            let ticker = e.clone();
            std::thread::Builder::new()
                .name("fusion-python-epoch".into())
                .spawn(move || {
                    loop {
                        std::thread::sleep(Duration::from_millis(20));
                        ticker.increment_epoch();
                    }
                })
                .map_err(|e| format!("the Python clock: {e}"))?;
            Ok(e)
        })
        .as_ref()
        .map_err(Clone::clone)
}

static FETCHING: Mutex<()> = Mutex::new(());
static COMPILED: Mutex<Option<(PathBuf, Module)>> = Mutex::new(None);

impl Runtime {
    pub fn in_home(home: &Path) -> Runtime {
        Runtime {
            dir: home.join("runtimes").join(format!("python-{VERSION}")),
        }
    }

    pub fn wasm(&self) -> PathBuf {
        self.dir.join("python.wasm")
    }

    pub fn is_there(&self) -> bool {
        self.wasm().is_file()
    }

    /// The runtime, downloading it now from the pinned address if it isn't there yet.
    pub fn fetch(&self) -> Result<PathBuf, String> {
        self.fetch_pinned(&PIN, PIN.url)
    }

    /// The runtime from `url` (`file://` for a local copy), checked against `pin`.
    pub fn fetch_pinned(&self, pin: &Pin, url: &str) -> Result<PathBuf, String> {
        let _one = FETCHING
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let target = self.wasm();
        if target.is_file() {
            return Ok(target);
        }
        std::fs::create_dir_all(&self.dir)
            .map_err(|e| format!("couldn't make {}: {e}", self.dir.display()))?;
        let tag = std::process::id();
        let tgz = self.dir.join(format!(".python-{tag}.tgz.part"));
        let part = self.dir.join(format!(".python-{tag}.wasm.part"));
        let made = download(pin, url, &tgz)
            .and_then(|()| unpack(pin, &tgz, &part))
            .and_then(|()| {
                std::fs::rename(&part, &target)
                    .map_err(|e| format!("couldn't put it in place: {e}"))
            });
        let _ = std::fs::remove_file(&tgz);
        if made.is_err() {
            let _ = std::fs::remove_file(&part);
        }
        made.map(|()| target)
    }

    /// The compiled module: kept in memory, and on disk beside the runtime (`python-<engine>.cwasm`), so
    /// it's compiled once per Fusion version.
    pub fn module(&self) -> Result<Module, String> {
        let wasm = self.wasm();
        let mut kept = COMPILED
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some((p, m)) = &*kept
            && *p == wasm
        {
            return Ok(m.clone());
        }
        let engine = engine()?;
        let tag = {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            engine.precompile_compatibility_hash().hash(&mut h);
            h.finish()
        };
        let cwasm = self.dir.join(format!("python-{tag:016x}.cwasm"));
        let module = match load_compiled(engine, &cwasm) {
            Some(m) => m,
            None => {
                let m = Module::from_file(engine, &wasm)
                    .map_err(|e| format!("the Python runtime doesn't load: {e:#}"))?;
                if let Ok(bytes) = m.serialize() {
                    let part = cwasm.with_extension("cwasm.part");
                    if std::fs::write(&part, bytes).is_ok() {
                        let _ = std::fs::rename(&part, &cwasm);
                    }
                }
                m
            }
        };
        *kept = Some((wasm, module.clone()));
        Ok(module)
    }
}

/// The compiled module Fusion wrote earlier, if it's there and this engine takes it.
fn load_compiled(engine: &Engine, cwasm: &Path) -> Option<Module> {
    if !cwasm.is_file() {
        return None;
    }
    Engine::detect_precompiled_file(cwasm).ok()??;
    // SAFETY: the file is one Fusion itself serialized from the pinned runtime with this engine's
    // configuration (its name carries the engine's compatibility hash), in the owner's own home folder;
    // anyone who can replace it can replace the fusion binary as well (threat model, P6b).
    unsafe { Module::deserialize_file(engine, cwasm) }.ok()
}

fn download(pin: &Pin, url: &str, to: &Path) -> Result<(), String> {
    let mut body: Box<dyn Read> = if let Some(local) = url.strip_prefix("file://") {
        Box::new(std::fs::File::open(local).map_err(|e| format!("couldn't open {local}: {e}"))?)
    } else {
        let tls = ureq::tls::TlsConfig::builder()
            .root_certs(ureq::tls::RootCerts::PlatformVerifier)
            .build();
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .tls_config(tls)
            .timeout_connect(Some(Duration::from_secs(30)))
            .timeout_recv_body(Some(Duration::from_secs(600)))
            .build()
            .into();
        let resp = agent
            .get(url)
            .call()
            .map_err(|e| format!("the download from {url} failed: {e}"))?;
        Box::new(
            resp.into_body()
                .into_with_config()
                .limit(pin.size + 1)
                .reader(),
        )
    };
    let mut out =
        std::fs::File::create(to).map_err(|e| format!("couldn't write {}: {e}", to.display()))?;
    let mut hash = Sha256::new();
    let mut got = 0u64;
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let n = body
            .read(&mut buf)
            .map_err(|e| format!("the download stopped: {e}"))?;
        if n == 0 {
            break;
        }
        got += n as u64;
        if got > pin.size {
            return Err(format!(
                "the download is bigger than the {} bytes expected",
                pin.size
            ));
        }
        hash.update(&buf[..n]);
        out.write_all(&buf[..n])
            .map_err(|e| format!("couldn't write {}: {e}", to.display()))?;
    }
    out.flush()
        .map_err(|e| format!("couldn't write {}: {e}", to.display()))?;
    if got != pin.size {
        return Err(format!(
            "the download is {got} bytes, not the {} expected",
            pin.size
        ));
    }
    let sum = hex(&hash.finalize());
    if sum != pin.sha256 {
        return Err(format!(
            "the download's SHA-256 is {sum}, not the pinned {}, so it wasn't used",
            pin.sha256
        ));
    }
    Ok(())
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes.iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

/// The module taken out of the archive, checked against its own pin.
fn unpack(pin: &Pin, tgz: &Path, to: &Path) -> Result<(), String> {
    let f = std::fs::File::open(tgz).map_err(|e| format!("couldn't read the download: {e}"))?;
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(f));
    let entries = archive
        .entries()
        .map_err(|e| format!("the download isn't a tar archive: {e}"))?;
    for entry in entries {
        let mut entry = entry.map_err(|e| format!("the download doesn't unpack: {e}"))?;
        let is_it = entry
            .path()
            .map(|p| p.to_string_lossy() == pin.member)
            .unwrap_or(false);
        if !is_it {
            continue;
        }
        let mut out = std::fs::File::create(to)
            .map_err(|e| format!("couldn't write {}: {e}", to.display()))?;
        let mut hash = Sha256::new();
        let mut got = 0u64;
        let mut buf = vec![0u8; 1 << 16];
        loop {
            let n = entry
                .read(&mut buf)
                .map_err(|e| format!("the download doesn't unpack: {e}"))?;
            if n == 0 {
                break;
            }
            got += n as u64;
            if got > pin.wasm_size {
                return Err("the runtime is bigger than expected".into());
            }
            hash.update(&buf[..n]);
            out.write_all(&buf[..n])
                .map_err(|e| format!("couldn't write {}: {e}", to.display()))?;
        }
        out.flush()
            .map_err(|e| format!("couldn't write {}: {e}", to.display()))?;
        let sum = hex(&hash.finalize());
        if got != pin.wasm_size || sum != pin.wasm_sha256 {
            return Err(format!(
                "the runtime in the download ({got} bytes, SHA-256 {sum}) isn't the pinned one, so it wasn't used"
            ));
        }
        return Ok(());
    }
    Err(format!("the download has no {}", pin.member))
}

// ------------------------------------------------------------------------------------------------ settings and approvals

/// `<home>/python.json`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    /// Whether the runtime may be downloaded on first use (yes when left out).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub download: Option<bool>,
    /// The hashes of the code the owner approved.
    #[serde(default)]
    pub approved: Vec<String>,
    /// Code that waits for the owner's word: its hash, and what it looks like.
    #[serde(default)]
    pub waiting: BTreeMap<String, Waiting>,
    #[serde(flatten)]
    pub rest: serde_json::Map<String, Value>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Waiting {
    /// The code's first lines (at most 2000 characters).
    pub preview: String,
    /// The flows' nodes it was met in (`flow/node`).
    #[serde(default)]
    pub nodes: Vec<String>,
}

/// The Python settings of a home (`python.json`), read and written whole, one writer at a time.
#[derive(Clone, Debug)]
pub struct Approvals {
    pub file: PathBuf,
}

static WRITING: Mutex<()> = Mutex::new(());

impl Approvals {
    pub fn in_home(home: &Path) -> Approvals {
        Approvals {
            file: home.join("python.json"),
        }
    }

    /// python.json (empty when it isn't there; Err when it doesn't read, so it's never overwritten).
    pub fn read(&self) -> Result<Settings, String> {
        match std::fs::read_to_string(&self.file) {
            Ok(t) => serde_json::from_str(&t)
                .map_err(|e| format!("{} doesn't read: {e}", self.file.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Settings::default()),
            Err(e) => Err(format!("{}: {e}", self.file.display())),
        }
    }

    fn change(&self, f: impl FnOnce(&mut Settings)) -> Result<Settings, String> {
        let _one = WRITING
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut s = self.read()?;
        f(&mut s);
        let tmp = self.file.with_extension("json.new");
        if let Some(dir) = self.file.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let text = serde_json::to_string_pretty(&s).map_err(|e| e.to_string())? + "\n";
        std::fs::write(&tmp, text).map_err(|e| format!("{}: {e}", tmp.display()))?;
        std::fs::rename(&tmp, &self.file).map_err(|e| format!("{}: {e}", self.file.display()))?;
        Ok(s)
    }

    pub fn download_allowed(&self) -> bool {
        self.read().ok().and_then(|s| s.download).unwrap_or(true)
    }

    pub fn set_download(&self, on: bool) -> Result<(), String> {
        self.change(|s| s.download = Some(on)).map(|_| ())
    }

    pub fn is_approved(&self, hash: &str) -> bool {
        self.read()
            .map(|s| s.approved.iter().any(|h| h == hash))
            .unwrap_or(false)
    }

    /// Code approved (its hash, or the first 12 or more characters of it), or refused; the full hashes
    /// it named. A refused hash is only taken off the waiting list: its node stays blocked.
    pub fn decide(&self, what: &str, ok: bool) -> Result<Vec<String>, String> {
        let what = what.trim().trim_start_matches(NEEDS_PREFIX).to_lowercase();
        if what.len() < 12 || !what.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err("name the code by its hash (at least its first 12 characters)".into());
        }
        let mut named = Vec::new();
        self.change(|s| {
            named = s
                .waiting
                .keys()
                .filter(|h| h.starts_with(&what))
                .cloned()
                .collect();
            if named.is_empty() && what.len() == 64 {
                named.push(what.clone());
            }
            for h in &named {
                s.waiting.remove(h);
                if ok && !s.approved.contains(h) {
                    s.approved.push(h.clone());
                }
                if !ok {
                    s.approved.retain(|a| a != h);
                }
            }
        })?;
        if named.is_empty() {
            return Err(format!("no code waiting has a hash starting {what}"));
        }
        Ok(named)
    }

    /// Code approved as it is (the owner ran or saved it); its hash.
    pub fn approve_code(&self, code: &str) -> Result<String, String> {
        let hash = sha256_hex(code.as_bytes());
        if !self.is_approved(&hash) {
            self.change(|s| {
                s.waiting.remove(&hash);
                s.approved.push(hash.clone());
            })?;
        }
        Ok(hash)
    }

    /// Code put on the waiting list (once), with where it was met.
    pub fn ask(&self, hash: &str, code: &str, at: &str) -> Result<(), String> {
        let preview: String = code.chars().take(2000).collect();
        self.change(|s| {
            let w = s
                .waiting
                .entry(hash.to_string())
                .or_insert_with(|| Waiting {
                    preview,
                    nodes: Vec::new(),
                });
            if !w.nodes.iter().any(|n| n == at) {
                w.nodes.push(at.to_string());
            }
        })
        .map(|_| ())
    }
}

/// The Python code of every `code.python` node in a flow (inline code only: a file is read when it
/// runs), with the hosts it may call ([`approval_text`]): the code saved from the canvas, to be approved as it's
/// saved.
pub fn codes_in(flow: &Value) -> Vec<String> {
    flow.get("nodes")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|n| n.get("step").and_then(Value::as_str) == Some(KIND))
        .filter_map(|n| {
            let code = n.pointer("/params/code").and_then(Value::as_str)?;
            Some(approval_text(code, &n["params"]))
        })
        .collect()
}

// ------------------------------------------------------------------------------------------------ the executor

/// Where Python code runs: the runtime, the home's packages, the caps.
pub struct PythonExec {
    pub home: PathBuf,
    pub runtime: Runtime,
}

/// A node's caps, from its params.
struct Caps {
    timeout: Duration,
    memory: usize,
    fuel: u64,
}

fn caps(params: &Value) -> Caps {
    let num = |k: &str| {
        params
            .get(k)
            .and_then(Value::as_f64)
            .filter(|v| v.is_finite())
    };
    Caps {
        timeout: Duration::from_secs_f64(num("timeout_s").unwrap_or(60.0).clamp(0.05, 86_400.0)),
        memory: (num("memory_mb").unwrap_or(512.0).clamp(16.0, 16.0 * 1024.0) as usize) << 20,
        fuel: (num("cpu").unwrap_or(200.0).clamp(0.01, 100_000.0) * BILLION as f64) as u64,
    }
}

/// A node's code: its `code` param, or its `file`'s text.
pub fn code_of(params: &Value) -> Result<String, String> {
    if let Some(c) = params
        .get("code")
        .and_then(Value::as_str)
        .filter(|c| !c.trim().is_empty())
    {
        return Ok(c.to_string());
    }
    match params
        .get("file")
        .and_then(Value::as_str)
        .filter(|f| !f.trim().is_empty())
    {
        Some(f) => std::fs::read_to_string(f).map_err(|e| format!("the code file {f}: {e}")),
        None => Err("the node has no code: write some in Code, or name a .py file in File".into()),
    }
}

/// The packages folder (`<home>/python/packages`).
pub fn packages_dir(home: &Path) -> PathBuf {
    home.join("python").join("packages")
}

/// What the packages folder holds, as a digest of every file's path, size and time (empty: none).
pub fn packages_digest(home: &Path) -> String {
    fn walk(dir: &Path, base: &Path, out: &mut Vec<String>) {
        let Ok(rd) = std::fs::read_dir(dir) else {
            return;
        };
        for e in rd.flatten() {
            let p = e.path();
            let Ok(m) = e.metadata() else { continue };
            if m.is_dir() {
                walk(&p, base, out);
            } else {
                let t = m
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_nanos())
                    .unwrap_or(0);
                let rel = p
                    .strip_prefix(base)
                    .unwrap_or(&p)
                    .to_string_lossy()
                    .into_owned();
                out.push(format!("{rel}\t{}\t{t}", m.len()));
            }
        }
    }
    let dir = packages_dir(home);
    let mut files = Vec::new();
    walk(&dir, &dir, &mut files);
    if files.is_empty() {
        return String::new();
    }
    files.sort();
    sha256_hex(files.join("\n").as_bytes())
}

impl PythonExec {
    pub fn new(home: &Path) -> PythonExec {
        PythonExec::with_runtime(home, Runtime::in_home(home))
    }

    /// With the runtime kept elsewhere (tests share one).
    pub fn with_runtime(home: &Path, runtime: Runtime) -> PythonExec {
        PythonExec {
            home: home.to_path_buf(),
            runtime,
        }
    }

    /// One call with `code` (already checked for approval).
    pub async fn run_code(
        &self,
        code: &str,
        job: &Job,
        cancel: &CancellationToken,
        progress: &(dyn Fn(f64) + Send + Sync),
    ) -> Result<Reply, ExecFailure> {
        let rt = self.runtime.clone();
        let module = tokio::task::spawn_blocking(move || rt.module())
            .await
            .map_err(|e| ExecFailure::Io(e.to_string()))?
            .map_err(ExecFailure::Io)?;
        let caps = caps(&job.params);
        let work = PathBuf::from(&job.work);
        std::fs::create_dir_all(&work).map_err(|e| ExecFailure::Io(format!("work folder: {e}")))?;
        let code_dir = PathBuf::from(format!("{}-code", job.work));
        let _ = std::fs::remove_dir_all(&code_dir);
        std::fs::create_dir_all(&code_dir)
            .map_err(|e| ExecFailure::Io(format!("code folder: {e}")))?;
        std::fs::write(code_dir.join("main.py"), code)
            .and_then(|()| std::fs::write(code_dir.join("_fusion_run.py"), RUNNER))
            .and_then(|()| std::fs::write(code_dir.join("fusion.py"), HELPER))
            .map_err(|e| ExecFailure::Io(format!("code folder: {e}")))?;
        let (input, staged) = stage_input(job)?;

        let mut guest = job.clone();
        guest.work = "/work".into();
        guest.dir = "/code".into();
        guest.resource.path = staged;
        guest.settings = json!({});
        let stdin = serde_json::to_vec(&guest).map_err(|e| ExecFailure::Io(e.to_string()))?;

        let mut dirs = vec![
            (work, "/work".to_string(), true),
            (code_dir.clone(), "/code".to_string(), false),
            (input.clone(), "/input".to_string(), false),
        ];
        let packages = packages_dir(&self.home);
        if packages.is_dir() {
            dirs.push((packages, "/packages".to_string(), false));
        }
        // its calls out: files in a folder of their own, answered by a thread here ([`Calls`])
        let hosts = hosts_of(&job.params);
        let calls = if hosts.is_empty() {
            None
        } else {
            let net = PathBuf::from(format!("{}-net", job.work));
            let _ = std::fs::remove_dir_all(&net);
            std::fs::create_dir_all(&net)
                .map_err(|e| ExecFailure::Io(format!("calls folder: {e}")))?;
            dirs.push((net.clone(), "/net".to_string(), true));
            Some(Calls::answer(
                net,
                hosts,
                PathBuf::from(&job.work),
                input.clone(),
            )?)
        };
        let ran = run_sandboxed(
            Sandbox {
                engine: engine().map_err(ExecFailure::Io)?,
                module,
                stdin,
                args: vec!["python".into(), "-B".into(), "/code/_fusion_run.py".into()],
                dirs,
                memory: caps.memory,
                timeout: caps.timeout,
                fuel: Some(caps.fuel),
                network: Arc::new(Vec::new()),
                plugin: Arc::from("python"),
            },
            cancel,
        )
        .await;
        drop(calls);
        let _ = std::fs::remove_dir_all(&input);
        let _ = std::fs::remove_dir_all(&code_dir);
        let words = format!("{} billion instructions", caps.fuel / BILLION);
        reply_of(ran?, caps.timeout, &words, progress)
    }
}

/// The code's calls out, answered while it runs. This CPython build has no way to call the host, so a call is a
/// file: the code writes `/net/<n>.ask` (JSON, as [`crate::net`] reads it) and waits for `/net/<n>.reply`. The
/// thread stops, and the folder goes, when this is dropped.
struct Calls {
    dir: PathBuf,
    stop: Arc<std::sync::atomic::AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Calls {
    fn answer(
        dir: PathBuf,
        hosts: Vec<String>,
        work: PathBuf,
        input: PathBuf,
    ) -> Result<Calls, ExecFailure> {
        use std::sync::atomic::{AtomicBool, Ordering};
        let stop = Arc::new(AtomicBool::new(false));
        let (at, over) = (dir.clone(), stop.clone());
        let thread = std::thread::Builder::new()
            .name("fusion-python-calls".into())
            .spawn(move || {
                let mut n = 1u32;
                while !over.load(Ordering::SeqCst) {
                    let ask = at.join(format!("{n}.ask"));
                    let Ok(req) = std::fs::read(&ask) else {
                        std::thread::sleep(Duration::from_millis(5));
                        continue;
                    };
                    let reply = if n > crate::net::MAX_CALLS {
                        json!({"status": 0, "error": "too many calls in one job"})
                    } else {
                        crate::net::call_for(KIND, &hosts, Some(&work), Some(&input), &req)
                    };
                    let part = at.join(format!("{n}.part"));
                    let wrote = std::fs::write(&part, reply.to_string())
                        .and_then(|()| std::fs::rename(&part, at.join(format!("{n}.reply"))));
                    if let Err(e) = wrote {
                        log::warn!("python: a call's answer couldn't be handed over: {e}");
                        return;
                    }
                    let _ = std::fs::remove_file(&ask);
                    n += 1;
                }
            })
            .map_err(|e| ExecFailure::Io(format!("the calls' thread: {e}")))?;
        Ok(Calls {
            dir,
            stop,
            thread: Some(thread),
        })
    }
}

impl Drop for Calls {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::SeqCst);
        // a call still going ends by itself (its own time cap); the thread sweeps up after it
        let (dir, thread) = (self.dir.clone(), self.thread.take());
        let sweep = move || {
            if let Some(t) = thread {
                let _ = t.join();
            }
            let _ = std::fs::remove_dir_all(&dir);
        };
        let _ = std::thread::Builder::new()
            .name("fusion-python-sweep".into())
            .spawn(sweep);
    }
}

#[async_trait::async_trait]
impl Exec for PythonExec {
    async fn call(
        &self,
        job: &Job,
        cancel: &CancellationToken,
        progress: &(dyn Fn(f64) + Send + Sync),
    ) -> Result<Reply, ExecFailure> {
        let code = code_of(&job.params).map_err(ExecFailure::BadReply)?;
        self.run_code(&code, job, cancel, progress).await
    }
}

// ------------------------------------------------------------------------------------------------ the step

/// `code.python` as the engine's step.
pub struct PythonStep {
    inner: ExecStep<PythonExec>,
    approvals: Approvals,
}

fn port_schema(input: bool) -> Value {
    let types: Vec<String> = fusion_flow::types::SCALARS
        .iter()
        .map(ToString::to_string)
        .collect();
    let mut s = json!({
        "type": "object",
        "required": ["name"],
        "properties": {
            "name": {"type": "string", "minLength": 1, "maxLength": 40, "pattern": "^[a-z][a-z0-9_]*$"},
            "type": {"type": "string", "default": "Any", "x-types": types},
        }
    });
    if input {
        s["properties"]["optional"] = json!({"type": "boolean", "default": false});
    }
    s
}

/// The ports a param (`inputs`, `outputs`) names; None when it names none, or one that doesn't read.
fn ports_of(params: &Value, key: &str) -> Option<Vec<Port>> {
    let list = params.get(key)?.as_array().filter(|a| !a.is_empty())?;
    list.iter()
        .map(|p| {
            let mut p = p.clone();
            if let Some(o) = p.as_object_mut() {
                o.entry("type").or_insert_with(|| json!("Any"));
            }
            serde_json::from_value::<Port>(p).ok()
        })
        .collect()
}

/// The step's spec with a node's own ports, and nothing kept when its code calls out (the answer may change).
fn spec_for(params: &Value) -> Option<StepSpec> {
    let (inputs, outputs) = (ports_of(params, "inputs"), ports_of(params, "outputs"));
    let calls = !hosts_of(params).is_empty();
    if inputs.is_none() && outputs.is_none() && !calls {
        return None;
    }
    let mut s = spec();
    if let Some(mut mine) = inputs {
        mine.extend(s.inputs.iter().filter(|p| p.name == "resource").cloned());
        s.inputs = mine;
    }
    if let Some(mine) = outputs {
        s.outputs = mine;
    }
    s.memo = !calls;
    s.check().is_empty().then_some(s)
}

/// The step's spec.
pub fn spec() -> StepSpec {
    StepSpec::new(KIND, 1, Class::Cpu)
        .title("Python")
        .doc(
            "Python code run inside Fusion, in its sandbox: define run(job) and return what the node gives \
             (or set `result`). job holds inputs, params and resource (its file at resource.path, read-only); \
             files written to the work folder can be returned under files. Pure Python only (CPython 3.12, \
             its standard library, and the packages added under Settings › Plugins › Python); it calls only the \
             sites you name, has no keys, and is capped in time, memory and CPU. New code runs once the owner approves it.",
        )
        .group("code/python")
        .role(Role::Extract)
        .input(
            Port::new("input", PortType::Any)
                .optional()
                .doc("job['inputs']['input']"),
        )
        .input(
            Port::new("resource", PortType::Resource)
                .optional()
                .doc("job['resource']"),
        )
        .output(Port::new("out", PortType::Any).doc("what run(job) returns"))
        .params(json!({
            "type": "object",
            "properties": {
                "code": {"type": "string", "default": "", "title": "Code", "format": "python",
                         "description": "Python: def run(job): return ..."},
                "file": {"type": "string", "default": "", "title": "File",
                         "description": "A .py file to run instead of Code (read each time it runs)."},
                "inputs": {"type": "array", "default": [], "maxItems": 12, "title": "Inputs", "x-pick": "ports",
                           "items": port_schema(true),
                           "description": "What it's given, by name and type; job[\"inputs\"][name] in the code. None: one input called input, of any type."},
                "outputs": {"type": "array", "default": [], "maxItems": 12, "title": "Outputs", "x-pick": "ports",
                            "items": port_schema(false),
                            "description": "What it gives, by name and type: run(job) returns a dict of them. None: one output called out, of any type."},
                "network": {"type": "array", "default": [], "maxItems": 20, "title": "Sites it may call",
                            "items": {"type": "string", "minLength": 1, "maxLength": 253,
                                      "pattern": "^(\\*\\.)?[A-Za-z0-9.-]+$"},
                            "description": "Hosts, such as api.example.org or *.example.org. The code calls them with fusion.http(url). None: no network."},
                "timeout_s": {"type": "number", "exclusiveMinimum": 0, "maximum": 86400, "default": 60,
                              "title": "Time cap (s)"},
                "memory_mb": {"type": "integer", "minimum": 16, "maximum": 16384, "default": 512,
                              "title": "Memory cap (MiB)"},
                "cpu": {"type": "number", "exclusiveMinimum": 0, "maximum": 100000, "default": 200,
                        "title": "CPU cap (billions of instructions)"}
            }
        }))
}

impl PythonStep {
    pub fn new(home: &Path) -> PythonStep {
        PythonStep::with_runtime(home, Runtime::in_home(home))
    }

    /// With the runtime kept elsewhere (tests share one).
    pub fn with_runtime(home: &Path, runtime: Runtime) -> PythonStep {
        PythonStep::with_spec(home, runtime, spec())
    }

    fn with_spec(home: &Path, runtime: Runtime, spec: StepSpec) -> PythonStep {
        PythonStep {
            inner: ExecStep::new(
                spec,
                PythonExec::with_runtime(home, runtime),
                json!({}),
                home.to_path_buf(),
            ),
            approvals: Approvals::in_home(home),
        }
    }

    fn exec(&self) -> &PythonExec {
        self.inner.exec()
    }
}

#[async_trait::async_trait]
impl Step for PythonStep {
    fn spec(&self) -> &StepSpec {
        self.inner.spec()
    }

    fn fitted(&self, params: &Value) -> Option<Arc<dyn Step>> {
        let exec = self.exec();
        Some(Arc::new(PythonStep::with_spec(
            &exec.home,
            exec.runtime.clone(),
            spec_for(params)?,
        )))
    }

    /// Its memory cap, and the interpreter's own (ADR-053).
    fn memory_mb(&self, params: &Value) -> Option<u64> {
        let cap = params
            .get("memory_mb")
            .and_then(Value::as_f64)
            .unwrap_or(512.0)
            .clamp(16.0, 16.0 * 1024.0) as u64;
        Some(cap + 64)
    }

    fn ready(&self, _env: &StepEnv) -> Readiness {
        if self.exec().runtime.is_there() || self.approvals.download_allowed() {
            Readiness::Ready
        } else {
            Readiness::Blocked(format!("python-{VERSION}"))
        }
    }

    fn memo_extra(
        &self,
        params: &Value,
        _resource: &ResourceView,
        _inputs: &Values,
        _env: &StepEnv,
    ) -> Option<Value> {
        let code = code_of(params).ok().map(|c| sha256_hex(c.as_bytes()));
        Some(json!({
            "python": VERSION,
            "runtime": PIN.wasm_sha256,
            "code": code,
            "packages": packages_digest(&self.exec().home),
        }))
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let code = code_of(ctx.params).map_err(|e| StepError::permanent(e).with_kind("code"))?;
        let shown = approval_text(&code, ctx.params);
        let hash = sha256_hex(shown.as_bytes());
        if !self.approvals.is_approved(&hash) {
            let at = format!("{}/{}", ctx.run.0, ctx.node);
            if let Err(e) = self.approvals.ask(&hash, &shown, &at) {
                log::warn!("python: {e}");
            }
            return Err(StepError::blocked(
                needs(&hash),
                format!(
                    "this Python code hasn't been approved to run yet: approve it under Settings › Plugins › Python, \
                     or run `fusion python approve {}`",
                    &hash[..12]
                ),
            )
            .with_kind("approval"));
        }
        if !self.exec().runtime.is_there() {
            if !self.approvals.download_allowed() {
                return Err(StepError::blocked(
                    format!("python-{VERSION}"),
                    "the Python runtime isn't downloaded, and downloading it is off: run `fusion python fetch`",
                ));
            }
            let rt = self.exec().runtime.clone();
            tokio::task::spawn_blocking(move || rt.fetch())
                .await
                .map_err(|e| StepError::transient(e.to_string()))?
                .map_err(|e| {
                    StepError::transient(format!("the Python runtime: {e}")).with_kind("download")
                })?;
        }
        self.inner.run(ctx, inputs).await
    }
}

/// One run of `code` outside any flow, asked for by the owner (so it counts as approved): the reply.
pub async fn try_code(
    home: &Path,
    code: &str,
    input: Value,
    params: Value,
    work: &Path,
) -> Result<Reply, ExecFailure> {
    try_code_with(PythonExec::new(home), code, input, params, work).await
}

/// [`try_code`] with a given executor (tests share one runtime).
pub async fn try_code_with(
    exec: PythonExec,
    code: &str,
    input: Value,
    params: Value,
    work: &Path,
) -> Result<Reply, ExecFailure> {
    let approvals = Approvals::in_home(&exec.home);
    approvals
        .approve_code(&approval_text(code, &params))
        .map_err(ExecFailure::Io)?;
    if !exec.runtime.is_there() {
        let rt = exec.runtime.clone();
        tokio::task::spawn_blocking(move || rt.fetch())
            .await
            .map_err(|e| ExecFailure::Io(e.to_string()))?
            .map_err(ExecFailure::Io)?;
    }
    // (a node with inputs of its own takes them by name)
    let inputs = match (ports_of(&params, "inputs"), input) {
        (_, Value::Null) => Inputs::new(),
        (Some(_), Value::Object(named)) => named.into_iter().collect(),
        (_, one) => Inputs::from_iter([("input".to_string(), one)]),
    };
    let job = Job {
        node: "python".into(),
        kind: KIND.into(),
        run: "try".into(),
        item: 0,
        attempt: 1,
        resource: ResourceView::default(),
        inputs,
        params,
        settings: json!({}),
        dir: String::new(),
        work: work.to_string_lossy().into_owned(),
        shard: String::new(),
        checkpoint: None,
        server: None,
        role: Some(Role::Extract),
        idempotency_key: None,
    };
    exec.run_code(code, &job, &CancellationToken::new(), &|_| {})
        .await
}
