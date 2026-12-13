//! Label Studio run by Fusion (ADR-034, part 2): its official image in a microsandbox microVM (as the chat's shell,
//! ADR-031), started when the owner asks and kept running until they stop it or Fusion quits.
//!
//! - Image `heartexlabs/label-studio` pinned by digest (1.23.2), pulled on first use (about 1.5 GB).
//! - 2 CPUs, 2 GiB; port 8080 published on 127.0.0.1 only (a free port, kept in the setup); no way out to the
//!   network (egress denied), so the owner's pairs never leave the computer.
//! - Its data (a SQLite file, the tasks and answers) in `<home>/tune/label-studio`, mounted at
//!   `/label-studio/data`, so it outlives the VM.
//! - A login and a token made once ([`crate::labelstudio::sandbox_setup`]), handed in as Label Studio's own
//!   first-user settings.
//!
//! Builds without the sandbox say so; the owner can still give the address of a Label Studio they run.

use std::path::Path;
use std::sync::{Mutex, PoisonError};

use serde::Serialize;

/// The image, pinned (its index digest; 1.23.2, Apache-2.0).
pub const IMAGE: &str = "heartexlabs/label-studio@sha256:afcc516a22775a39d0d66f4c2ddc95d01be3e3d3862b21fcf4f9de34b4ad4e12";

/// The VM's name.
pub const NAME: &str = "fusion-label-studio";

/// Where the VM's start is.
#[derive(Debug, Clone, Default, Serialize, PartialEq, Eq)]
pub struct State {
    /// stopped | starting | running | failed
    pub state: String,
    pub message: String,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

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

/// Whether this build can run Label Studio itself.
pub fn available() -> bool {
    cfg!(feature = "sandbox")
}

/// Starts the VM in the background (a no-op while it starts or runs); [`state`] follows it.
pub fn start(home: &Path) -> fusion_config::Result<State> {
    if !available() {
        return Err(fusion_config::PyError::new(
            "ValueError",
            "this build of Fusion can't run Label Studio itself (it's built without the sandbox): give the address \
             and token of a Label Studio you run instead",
        ));
    }
    let now = state();
    if now.state == "starting" || now.state == "running" {
        return Ok(now);
    }
    let setup = crate::labelstudio::sandbox_setup(home)?;
    let data = crate::adapter::dir(home).join("label-studio");
    std::fs::create_dir_all(&data)
        .map_err(|e| fusion_config::path::os_error(&e, &data.to_string_lossy()))?;
    set(
        "starting",
        "starting Label Studio (the first time it downloads about 1.5 GB)",
    );
    let spawned = std::thread::Builder::new()
        .name("label-studio".into())
        .spawn(move || run(setup, data));
    if let Err(e) = spawned {
        set("failed", format!("couldn't start: {e}"));
    }
    Ok(state())
}

/// Stops the VM (its data stays).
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

static STOP: Mutex<Option<std::sync::mpsc::Sender<()>>> = Mutex::new(None);

#[cfg(not(feature = "sandbox"))]
fn run(_setup: crate::labelstudio::Setup, _data: std::path::PathBuf) {
    set("failed", "this build has no sandbox");
}

#[cfg(feature = "sandbox")]
fn run(setup: crate::labelstudio::Setup, data: std::path::PathBuf) {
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
    // the VM's memory from Fusion's memory limit (ADR-053), held while Label Studio runs
    let _room = match fusion_memory::admit(
        "Label Studio (a VM)",
        2048 * fusion_memory::MIB,
        std::time::Duration::ZERO,
    ) {
        Ok(r) => r,
        Err(e) => {
            set("failed", e.to_string());
            return;
        }
    };
    let (tx, rx) = std::sync::mpsc::channel::<()>();
    *STOP.lock().unwrap_or_else(PoisonError::into_inner) = Some(tx);
    let outcome = rt.block_on(async move {
        let config =
            microsandbox::config::config().map_err(|e| format!("the sandbox's settings: {e}"))?;
        microsandbox::setup::ensure_runtime(
            &config,
            microsandbox::setup::InstallOptions::default(),
        )
        .await
        .map_err(|e| format!("the sandbox's runtime couldn't be set up: {e}"))?;
        let mut policy = microsandbox::NetworkPolicy::none();
        policy.default_ingress = microsandbox::NetworkAction::allow();
        let sb = microsandbox::sandbox::Sandbox::builder(NAME)
            .image(IMAGE)
            .cpus(2)
            .memory(2048u32)
            .label("fusion.by", "tool")
            .label("fusion.what", "Label Studio (embedding fine-tuning)")
            .user("root")
            .port(setup.port, 8080)
            .network(move |n| n.policy(policy))
            .volume("/label-studio/data", move |v| v.bind(data))
            .env("LABEL_STUDIO_USERNAME", setup.email.clone())
            .env("LABEL_STUDIO_PASSWORD", setup.password.clone())
            .env("LABEL_STUDIO_USER_TOKEN", setup.token.clone())
            .env("LABEL_STUDIO_ENABLE_LEGACY_API_TOKEN", "true")
            .env("LABEL_STUDIO_DISABLE_SIGNUP_WITHOUT_LINK", "true")
            .env("LABEL_STUDIO_BASE_DATA_DIR", "/label-studio/data")
            .replace()
            .create()
            .await
            .map_err(|e| format!("Label Studio's VM couldn't start: {e}"))?;
        // it answers once its server is up (a minute or two the first time: it sets its database up)
        let client = crate::labelstudio::Client::new(&setup.url, &setup.token);
        let mut up = false;
        for _ in 0..240 {
            if rx.try_recv().is_ok() {
                let _ = sb.stop().await;
                return Ok(false);
            }
            if client.alive() {
                up = true;
                break;
            }
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        }
        if !up {
            let _ = sb.stop().await;
            return Err("Label Studio started but didn't answer within 8 minutes".to_string());
        }
        set("running", setup.url.clone());
        // kept until stopped (or Fusion quits, which ends the VM with it)
        loop {
            if rx.try_recv().is_ok() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        }
        let _ = sb.stop().await;
        Ok(true)
    });
    match outcome {
        Ok(_) => set("stopped", ""),
        Err(e) => {
            log::warn!("Label Studio: {e}");
            set("failed", e);
        }
    }
}
