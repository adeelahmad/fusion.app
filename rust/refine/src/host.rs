//! OpenRefine run by Fusion (ADR-056): its release in a microsandbox microVM (as Label Studio, ADR-034), started when
//! the owner asks and kept until they stop it or Fusion quits. Nothing Java on the computer itself.
//!
//! - **OpenRefine** 3.10.1 (BSD-3-Clause): the Linux release, downloaded once into `<home>/refine/openrefine-3.10.1`
//!   (149 MB, pinned by SHA-256), mounted read-only at `/opt/openrefine`.
//! - **Java**: the VM's image, Eclipse Temurin 21 JRE (`eclipse-temurin:21-jre`, pinned by its index digest), pulled
//!   on first use. It runs only inside the VM.
//! - **The VM**: 2 CPUs, the memory set (2 GiB by default, taken from Fusion's memory limit, ADR-053; Java gets all
//!   but 512 MiB of it); port 3333 published on 127.0.0.1 only (a free port, kept in the setup); no way out to the
//!   network; OpenRefine's workspace in `<home>/refine/workspace`, so projects outlive the VM.
//!
//! Builds without the sandbox say so; the owner can still give the address of an OpenRefine they run.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// OpenRefine's version.
pub const VERSION: &str = "3.10.1";
/// Its Linux release.
pub const RELEASE_URL: &str = "https://github.com/OpenRefine/OpenRefine/releases/download/3.10.1/openrefine-linux-3.10.1.tar.gz";
/// The release's SHA-256 and size (checked 2026-12-04).
pub const RELEASE_SHA256: &str = "806e38e415fa98c2dee400de575992514557a4e37e82c670b7cd2e34d667c4ba";
pub const RELEASE_SIZE: u64 = 148_777_227;
/// The folder the release unpacks to.
pub const RELEASE_DIR: &str = "openrefine-3.10.1";

/// The VM's image: Eclipse Temurin 21 JRE (its index digest, 2026-12-04; linux/amd64 and linux/arm64).
pub const IMAGE: &str =
    "eclipse-temurin@sha256:6685f53f44eb3e4878625c6995e05384066e9d400df2eb18fcc7888740492ec7";

/// The VM's name.
pub const NAME: &str = "fusion-openrefine";
/// OpenRefine's port inside the VM.
pub const GUEST_PORT: u16 = 3333;
/// The VM's memory by default (MiB).
pub const MEMORY_MB: u32 = 2048;

/// Where OpenRefine is.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Where {
    /// In a microsandbox VM Fusion runs.
    #[default]
    Sandbox,
    /// At an address the owner gave.
    Address,
}

/// `<home>/refine/openrefine.json` (no secrets: OpenRefine has no login).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Setup {
    #[serde(default)]
    pub mode: Where,
    /// The address (an owner's own; Fusion's is `http://127.0.0.1:<port>`).
    #[serde(default)]
    pub url: String,
    /// The host port the VM's OpenRefine is published on (127.0.0.1 only).
    #[serde(default)]
    pub port: u16,
    /// The VM's memory (MiB); 0: [`MEMORY_MB`].
    #[serde(default)]
    pub memory_mb: u32,
    /// Where the VM runs: "" (Settings › Sandboxes), `here` or `node:<id>` (ADR-100). On a node its workspace
    /// stays there and Fusion reaches it here at `127.0.0.1:<port>` over the nodes' link.
    #[serde(default)]
    pub run_on: String,
}

impl Setup {
    pub fn memory(&self) -> u32 {
        if self.memory_mb == 0 {
            MEMORY_MB
        } else {
            self.memory_mb.clamp(1024, 64 * 1024)
        }
    }
}

/// Fusion's refine folder (`<home>/refine`).
pub fn dir(home: &Path) -> PathBuf {
    home.join("refine")
}

fn setup_path(home: &Path) -> PathBuf {
    dir(home).join("openrefine.json")
}

/// The setup as saved (a default one when there's none).
pub fn setup(home: &Path) -> Setup {
    std::fs::read_to_string(setup_path(home))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

pub fn save(home: &Path, s: &Setup) -> Result<(), String> {
    let p = setup_path(home);
    std::fs::create_dir_all(dir(home)).map_err(|e| format!("{}: {e}", dir(home).display()))?;
    let text = serde_json::to_string_pretty(s).map_err(|e| e.to_string())?;
    std::fs::write(&p, text).map_err(|e| format!("{}: {e}", p.display()))
}

/// The address OpenRefine answers on now (Fusion's VM's, or the owner's), if it has one.
pub fn url(home: &Path) -> Option<String> {
    let s = setup(home);
    match s.mode {
        Where::Address => Some(s.url).filter(|u| !u.is_empty()),
        Where::Sandbox => (s.port != 0).then(|| format!("http://127.0.0.1:{}", s.port)),
    }
}

fn free_port() -> Result<u16, String> {
    let l = std::net::TcpListener::bind("127.0.0.1:0")
        .map_err(|e| format!("no free port for OpenRefine: {e}"))?;
    l.local_addr().map(|a| a.port()).map_err(|e| e.to_string())
}

// ------------------------------------------------------------------------------------------------ the release

/// The unpacked release (`<home>/refine/openrefine-3.10.1`), when it's there.
pub fn release(home: &Path) -> Option<PathBuf> {
    let d = dir(home).join(RELEASE_DIR);
    d.join(".fusion-ok").is_file().then_some(d)
}

/// Whether downloads are allowed (`FUSION_MODEL_DOWNLOAD=0` stops them, as for models).
pub fn download_allowed() -> bool {
    std::env::var("FUSION_MODEL_DOWNLOAD").map_or(true, |v| v.trim() != "0")
}

static FETCHING: Mutex<()> = Mutex::new(());

/// The release downloaded (or taken from `file://…`) and unpacked once, checked against its SHA-256.
pub fn fetch(home: &Path, url: &str) -> Result<PathBuf, String> {
    let _one = FETCHING.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(d) = release(home) {
        return Ok(d);
    }
    if !url.starts_with("file://") && !download_allowed() {
        return Err(format!(
            "OpenRefine isn't downloaded and downloads are off (FUSION_MODEL_DOWNLOAD=0): put {RELEASE_URL} in {}",
            dir(home).display()
        ));
    }
    let root = dir(home);
    std::fs::create_dir_all(&root).map_err(|e| format!("{}: {e}", root.display()))?;
    let tgz = root.join(format!(".openrefine-{}.tgz.part", std::process::id()));
    let made = download(url, &tgz).and_then(|()| unpack(&tgz, &root));
    let _ = std::fs::remove_file(&tgz);
    made?;
    let d = root.join(RELEASE_DIR);
    std::fs::write(d.join(".fusion-ok"), RELEASE_SHA256).map_err(|e| e.to_string())?;
    Ok(d)
}

fn download(url: &str, to: &Path) -> Result<(), String> {
    let mut body: Box<dyn Read> = if let Some(local) = url.strip_prefix("file://") {
        Box::new(std::fs::File::open(local).map_err(|e| format!("couldn't open {local}: {e}"))?)
    } else {
        let tls = ureq::tls::TlsConfig::builder()
            .root_certs(ureq::tls::RootCerts::PlatformVerifier)
            .build();
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .tls_config(tls)
            .timeout_connect(Some(Duration::from_secs(30)))
            .timeout_recv_body(Some(Duration::from_secs(1800)))
            .build()
            .into();
        let resp = agent
            .get(url)
            .call()
            .map_err(|e| format!("the download from {url} failed: {e}"))?;
        Box::new(
            resp.into_body()
                .into_with_config()
                .limit(RELEASE_SIZE + 1)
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
        if got > RELEASE_SIZE {
            return Err(format!(
                "the download is bigger than the {RELEASE_SIZE} bytes expected"
            ));
        }
        hash.update(&buf[..n]);
        std::io::Write::write_all(&mut out, &buf[..n]).map_err(|e| e.to_string())?;
    }
    let sum: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if sum != RELEASE_SHA256 {
        return Err(format!(
            "OpenRefine's release isn't the one Fusion pins (SHA-256 {sum}, expected {RELEASE_SHA256})"
        ));
    }
    Ok(())
}

/// The archive unpacked under `root` (only paths inside `openrefine-3.10.1/`).
fn unpack(tgz: &Path, root: &Path) -> Result<(), String> {
    let f = std::fs::File::open(tgz).map_err(|e| e.to_string())?;
    let mut a = tar::Archive::new(flate2::read::GzDecoder::new(f));
    let part = root.join(format!(".{RELEASE_DIR}.part"));
    let _ = std::fs::remove_dir_all(&part);
    std::fs::create_dir_all(&part).map_err(|e| e.to_string())?;
    for e in a.entries().map_err(|e| format!("the archive: {e}"))? {
        let mut e = e.map_err(|e| format!("the archive: {e}"))?;
        let path = e.path().map_err(|e| e.to_string())?.into_owned();
        let Ok(rel) = path.strip_prefix(RELEASE_DIR) else {
            continue;
        };
        if rel
            .components()
            .any(|c| !matches!(c, std::path::Component::Normal(_)))
        {
            continue;
        }
        let to = part.join(rel);
        if let Some(p) = to.parent() {
            std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
        }
        if e.header().entry_type().is_dir() {
            std::fs::create_dir_all(&to).map_err(|e| e.to_string())?;
        } else if e.header().entry_type().is_file() {
            e.unpack(&to)
                .map_err(|err| format!("{}: {err}", to.display()))?;
        }
    }
    let d = root.join(RELEASE_DIR);
    let _ = std::fs::remove_dir_all(&d);
    std::fs::rename(&part, &d).map_err(|e| format!("couldn't put OpenRefine in place: {e}"))
}

/// The command the VM runs: Java started as OpenRefine's own `refine` script starts it, headless, on all of the VM's
/// interfaces, taking requests for 127.0.0.1 only (OpenRefine's host check; the port is published there).
pub fn command(memory_mb: u32) -> String {
    let heap = memory_mb.saturating_sub(512).max(512);
    format!(
        "exec java -Xms256M -Xmx{heap}M -Drefine.memory={heap}M -Drefine.headless=true -Drefine.autoreload=false \
         -Drefine.data_dir=/data -Drefine.webapp=/opt/openrefine/webapp -Drefine.port={GUEST_PORT} \
         -Drefine.interface=0.0.0.0 -Drefine.host=127.0.0.1 -Drefine.max_form_content_size=1048576000 \
         -Djava.awt.headless=true -cp '/opt/openrefine/server/classes:/opt/openrefine/server/target/lib/*' \
         com.google.refine.Refine > /data/openrefine.log 2>&1"
    )
}

// ------------------------------------------------------------------------------------------------ the VM

/// Where the VM's start is.
#[derive(Debug, Clone, Default, Serialize, PartialEq, Eq)]
pub struct State {
    /// stopped | starting | running | failed
    pub state: String,
    pub message: String,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);
static STOP: Mutex<Option<std::sync::mpsc::Sender<()>>> = Mutex::new(None);

pub fn state() -> State {
    STATE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
        .unwrap_or(State {
            state: "stopped".into(),
            message: String::new(),
        })
}

fn set(state: &str, message: impl Into<String>) {
    *STATE.lock().unwrap_or_else(PoisonError::into_inner) = Some(State {
        state: state.into(),
        message: message.into(),
    });
}

/// Whether OpenRefine can run in a sandbox (here, or on a node).
pub fn available() -> bool {
    fusion_sandbox::any()
}

/// OpenRefine's VM: the release read-only, its workspace kept where it runs, its port at 127.0.0.1 here.
pub fn plan(dist: &Path, work: &Path, setup: &Setup) -> fusion_sandbox::Plan {
    use fusion_sandbox::{Mount, Net, Plan, Publish};
    Plan {
        name: NAME.into(),
        image: Some(IMAGE.into()),
        cpus: 2,
        memory_mb: setup.memory(),
        user: Some("root".into()),
        labels: vec![
            ("fusion.by".into(), "tool".into()),
            ("fusion.what".into(), "OpenRefine (dataset refining)".into()),
        ],
        net: Net::Ingress,
        ports: vec![Publish {
            guest: GUEST_PORT,
            host: setup.port,
        }],
        mounts: vec![
            Mount::read(dist, "/opt/openrefine"),
            Mount::staying(work, "/data"),
        ],
        workdir: Some("/data".into()),
        replace: true,
        ..Plan::default()
    }
}

/// Starts the VM in the background (a no-op while it starts or runs); [`state`] follows it. The release downloads
/// first when it isn't there.
pub fn start(home: &Path) -> Result<State, String> {
    let place = fusion_sandbox::Place::parse(&setup(home).run_on);
    if let Err(e) = fusion_sandbox::exec_for(&place) {
        return Err(format!(
            "OpenRefine can't run in a sandbox ({e}): give the address of an OpenRefine you run instead"
        ));
    }
    let now = state();
    if now.state == "starting" || now.state == "running" {
        return Ok(now);
    }
    let mut s = setup(home);
    s.mode = Where::Sandbox;
    if s.port == 0 {
        s.port = free_port()?;
    }
    s.url = format!("http://127.0.0.1:{}", s.port);
    save(home, &s)?;
    let work = dir(home).join("workspace");
    std::fs::create_dir_all(&work).map_err(|e| format!("{}: {e}", work.display()))?;
    set(
        "starting",
        "starting OpenRefine (the first time it downloads about 150 MB, and Java's image, about 100 MB)",
    );
    let home = home.to_path_buf();
    let spawned = std::thread::Builder::new()
        .name("openrefine".into())
        .spawn(move || run(home, s, work));
    if let Err(e) = spawned {
        set("failed", format!("couldn't start: {e}"));
    }
    Ok(state())
}

/// Stops the VM (its workspace stays).
pub fn stop() -> State {
    let mut g = STOP.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(tx) = g.take() {
        let _ = tx.send(());
    }
    drop(g);
    if state().state != "failed" {
        set("stopped", "");
    }
    state()
}

fn run(home: PathBuf, setup: Setup, work: PathBuf) {
    let place = fusion_sandbox::Place::parse(&setup.run_on);
    let exec = match fusion_sandbox::exec_for(&place) {
        Ok(e) => e,
        Err(e) => {
            set("failed", e);
            return;
        }
    };
    let dist = match fetch(&home, RELEASE_URL) {
        Ok(d) => d,
        Err(e) => {
            set("failed", e);
            return;
        }
    };
    let rt = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            set("failed", format!("couldn't start: {e}"));
            return;
        }
    };
    let memory = setup.memory();
    let (tx, rx) = std::sync::mpsc::channel::<()>();
    *STOP.lock().unwrap_or_else(PoisonError::into_inner) = Some(tx);
    let url = format!("http://127.0.0.1:{}", setup.port);
    let log_at = if fusion_sandbox::resolve(&place).is_remote() {
        "openrefine.log in the node's sandbox-remote/keep folder"
    } else {
        "refine/workspace/openrefine.log"
    };
    let plan = plan(&dist, &work, &setup);
    let outcome = rt.block_on(async move {
        // the VM takes its memory from Fusion's memory limit where it runs (ADR-053)
        let script = command(memory);
        let mut shell = exec.run(&plan, &script, Duration::from_secs(365 * 24 * 3600));
        let client = crate::client::Client::new(&url);
        let started = std::time::Instant::now();
        let mut up = false;
        let ended = loop {
            tokio::select! {
                o = &mut shell => break Some(o),
                () = tokio::time::sleep(Duration::from_millis(1000)) => {
                    if rx.try_recv().is_ok() {
                        break None;
                    }
                    if !up {
                        if client.alive() {
                            up = true;
                            set("running", url.clone());
                            // items of data.openrefine waiting for it go on
                            if let Some(r) = fusion_flow::runner() {
                                r.hook(fusion_flow::HookEvent::Capability {
                                    needs: Some(crate::steps::NEED.to_string()),
                                });
                            }
                        } else if started.elapsed() > Duration::from_secs(900) {
                            let _ = exec.stop(NAME).await;
                            return Err(format!("OpenRefine started but didn't answer within 15 minutes (see {log_at})"));
                        }
                    }
                }
            }
        };
        match ended {
            None => {
                drop(shell);
                let _ = exec.stop(NAME).await;
                Ok(())
            }
            Some(Ok(o)) => Err(format!(
                "OpenRefine stopped by itself (exit {}; see {log_at})",
                o.code
            )),
            Some(Err(e)) => Err(format!("OpenRefine's VM: {e}")),
        }
    });
    *STOP.lock().unwrap_or_else(PoisonError::into_inner) = None;
    match outcome {
        Ok(()) => set("stopped", ""),
        Err(e) => {
            log::warn!("OpenRefine: {e}");
            set("failed", e);
        }
    }
}
