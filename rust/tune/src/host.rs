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
    fusion_sandbox::any()
}

/// Label Studio's VM: its image's own server, its data kept where it runs, its port at 127.0.0.1 here.
pub fn plan(setup: &crate::labelstudio::Setup, data: &Path) -> fusion_sandbox::Plan {
    use fusion_sandbox::{Mount, Net, Plan, Publish};
    Plan {
        name: NAME.into(),
        image: Some(IMAGE.into()),
        cpus: 2,
        memory_mb: 2048,
        user: Some("root".into()),
        labels: vec![
            ("fusion.by".into(), "tool".into()),
            (
                "fusion.what".into(),
                "Label Studio (embedding fine-tuning)".into(),
            ),
        ],
        net: Net::Ingress,
        ports: vec![Publish {
            guest: 8080,
            host: setup.port,
        }],
        mounts: vec![Mount::staying(data, "/label-studio/data")],
        env: vec![
            ("LABEL_STUDIO_USERNAME".into(), setup.email.clone()),
            ("LABEL_STUDIO_PASSWORD".into(), setup.password.clone()),
            ("LABEL_STUDIO_USER_TOKEN".into(), setup.token.clone()),
            ("LABEL_STUDIO_ENABLE_LEGACY_API_TOKEN".into(), "true".into()),
            (
                "LABEL_STUDIO_DISABLE_SIGNUP_WITHOUT_LINK".into(),
                "true".into(),
            ),
            (
                "LABEL_STUDIO_BASE_DATA_DIR".into(),
                "/label-studio/data".into(),
            ),
        ],
        replace: true,
        ..Plan::default()
    }
}

/// Starts the VM in the background (a no-op while it starts or runs); [`state`] follows it.
pub fn start(home: &Path) -> fusion_config::Result<State> {
    let place = fusion_sandbox::Place::parse(&crate::labelstudio::setup(home).run_on);
    if let Err(e) = fusion_sandbox::exec_for(&place) {
        return Err(fusion_config::PyError::new(
            "ValueError",
            format!(
                "Label Studio can't run in a sandbox ({e}): give the address and token of a Label Studio you run instead"
            ),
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

fn run(setup: crate::labelstudio::Setup, data: std::path::PathBuf) {
    let exec = match fusion_sandbox::exec_for(&fusion_sandbox::Place::parse(&setup.run_on)) {
        Ok(e) => e,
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
    let (tx, rx) = std::sync::mpsc::channel::<()>();
    *STOP.lock().unwrap_or_else(PoisonError::into_inner) = Some(tx);
    let plan = plan(&setup, &data);
    let outcome = rt.block_on(async move {
        // its image's own server; the VM takes its memory from Fusion's limit where it runs (ADR-053)
        let mut server = exec.run(&plan, "", std::time::Duration::from_secs(365 * 24 * 3600));
        // it answers once its server is up (a minute or two the first time: it sets its database up)
        let client = crate::labelstudio::Client::new(&setup.url, &setup.token);
        let started = std::time::Instant::now();
        let mut up = false;
        let ended = loop {
            tokio::select! {
                o = &mut server => break Some(o),
                () = tokio::time::sleep(std::time::Duration::from_millis(1000)) => {
                    if rx.try_recv().is_ok() {
                        break None;
                    }
                    if !up {
                        if client.alive() {
                            up = true;
                            set("running", setup.url.clone());
                        } else if started.elapsed() > std::time::Duration::from_secs(900) {
                            let _ = exec.stop(NAME).await;
                            return Err("Label Studio started but didn't answer within 15 minutes".to_string());
                        }
                    }
                }
            }
        };
        match ended {
            None => {
                drop(server);
                let _ = exec.stop(NAME).await;
                Ok(true)
            }
            Some(Ok(_)) => Err("Label Studio's VM stopped by itself".to_string()),
            Some(Err(e)) => Err(format!("Label Studio's VM couldn't start: {e}")),
        }
    });
    *STOP.lock().unwrap_or_else(PoisonError::into_inner) = None;
    match outcome {
        Ok(_) => set("stopped", ""),
        Err(e) => {
            log::warn!("Label Studio: {e}");
            set("failed", e);
        }
    }
}
