//! The microVM on this machine (microsandbox, ADR-031): a plan's image, CPUs, memory, folders, network rules and
//! loopback ports. A command's VM is stopped when the command ends (kept on disk for the next one unless the plan
//! says to remove it); dropping the run stops it too.

use std::path::{Path, PathBuf};
use std::time::Duration;

use super::{DoneFuture, Exec, ExecFuture, IMAGE, Net, Output, Plan};

#[derive(Default)]
pub struct MicroVm {
    ready: tokio::sync::OnceCell<()>,
}

impl MicroVm {
    async fn runtime(&self) -> Result<(), String> {
        self.ready
            .get_or_try_init(|| async {
                let config = microsandbox::config::config()
                    .map_err(|e| format!("the sandbox's settings: {e}"))?;
                microsandbox::setup::ensure_runtime(
                    &config,
                    microsandbox::setup::InstallOptions::default(),
                )
                .await
                .map_err(|e| format!("the sandbox's runtime couldn't be set up: {e}"))?;
                warm(&config).await;
                Ok(())
            })
            .await
            .map(|_| ())
    }
}

/// Runs the runtime once, however long it takes (a minute at most). microsandbox gives it 2 seconds to say its
/// version, and macOS checks a program it hasn't seen before when it first starts: on a busy Mac that takes longer,
/// and the first VM failed with "upgrade required". What goes wrong here is said by the start that follows.
async fn warm(config: &microsandbox::config::GlobalConfig) {
    let Ok(msb) = config.resolve_msb_path() else {
        return;
    };
    let mut run = tokio::process::Command::new(msb);
    run.arg("--version")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true);
    let _ = tokio::time::timeout(Duration::from_secs(60), run.status()).await;
}

/// A folder the VM can bind: microsandbox refuses a host path holding ',', ':' or ';', so such a folder goes in
/// through a link in `links/<n>`.
fn bindable(host: &Path, links: &Path, n: usize) -> Result<PathBuf, String> {
    if !host.to_string_lossy().contains([',', ':', ';']) {
        return Ok(host.to_path_buf());
    }
    let link = links.join(n.to_string());
    if link.to_string_lossy().contains([',', ':', ';']) {
        return Err(format!(
            "the folder {} can't go into the sandbox: Fusion's home path holds ',', ':' or ';'",
            host.display()
        ));
    }
    std::fs::create_dir_all(links).map_err(|e| format!("the sandbox's folder: {e}"))?;
    let _ = std::fs::remove_file(&link);
    #[cfg(unix)]
    std::os::unix::fs::symlink(host, &link)
        .map_err(|e| format!("the sandbox's link to {}: {e}", host.display()))?;
    Ok(link)
}

fn free_port() -> Result<u16, String> {
    let l = std::net::TcpListener::bind("127.0.0.1:0").map_err(|e| format!("no free port: {e}"))?;
    l.local_addr().map(|a| a.port()).map_err(|e| e.to_string())
}

/// Stops the VM after a run, even when the run is dropped half-way.
struct StopOnDrop {
    name: String,
    remove: bool,
    armed: bool,
}

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let (name, remove) = (self.name.clone(), self.remove);
        if let Ok(h) = tokio::runtime::Handle::try_current() {
            h.spawn(async move {
                if let Ok(sb) = microsandbox::sandbox::Sandbox::get(&name).await {
                    let _ = sb.stop_with_timeout(Duration::from_secs(20)).await;
                }
                if remove {
                    let _ = microsandbox::sandbox::Sandbox::remove(&name).await;
                }
            });
        }
    }
}

impl Exec for MicroVm {
    fn run<'a>(&'a self, plan: &'a Plan, script: &'a str, timeout: Duration) -> ExecFuture<'a> {
        Box::pin(async move {
            self.runtime().await?;
            // the VM's memory from Fusion's memory limit (ADR-053), held while the command runs
            let what = plan.what();
            let mb = u64::from(plan.memory_mb());
            let _room = tokio::task::spawn_blocking(move || {
                fusion_memory::admit(
                    &format!("{what} (a VM)"),
                    mb * fusion_memory::MIB,
                    Duration::from_secs(60),
                )
            })
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| e.to_string())?;
            let work = plan.workdir();
            let mut b = microsandbox::sandbox::Sandbox::builder(plan.name.clone())
                .image(plan.image.as_deref().unwrap_or(IMAGE))
                .cpus(plan.cpus())
                .memory(plan.memory_mb())
                .workdir(work.clone());
            b = match &plan.net {
                Net::None => b.disable_network(),
                Net::Ingress => {
                    let mut policy = microsandbox::NetworkPolicy::none();
                    policy.default_ingress = microsandbox::NetworkAction::allow();
                    b.network(move |n| n.policy(policy))
                }
                Net::Https(hosts) => {
                    let hosts = hosts.clone();
                    let mut policy = microsandbox::NetworkPolicy::builder()
                        .default_deny()
                        .egress(|e| e.tcp().port(443).allow_domain_suffixes(hosts))
                        .build()
                        .map_err(|e| format!("the VM's network rules: {e}"))?;
                    // a service that fetches what it needs still answers on its published ports
                    if !plan.ports.is_empty() {
                        policy.default_ingress = microsandbox::NetworkAction::allow();
                    }
                    b.network(move |n| n.policy(policy))
                }
            };
            if let Some(u) = &plan.user {
                b = b.user(u.clone());
            }
            for (k, v) in &plan.env {
                b = b.env(k.clone(), v.clone());
            }
            for (k, v) in &plan.labels {
                b = b.label(k.clone(), v.clone());
            }
            for p in &plan.ports {
                let host = if p.host == 0 { free_port()? } else { p.host };
                b = b.port(host, p.guest);
            }
            let links = plan
                .bridge
                .as_ref()
                .map(|b| PathBuf::from(format!("{}.links", b.display())))
                .or_else(|| super::home().map(|h| h.join("sandbox-links").join(&plan.name)))
                .unwrap_or_else(|| PathBuf::from(".fusion-sandbox-links"));
            for (i, m) in plan.mounts.iter().enumerate() {
                let host = bindable(&m.host, &links, i)?;
                let write = m.write;
                let linked = host != m.host;
                b = b.volume(m.guest.clone(), move |v| {
                    let v = v.bind(host).follow_root_symlinks(linked);
                    if write { v } else { v.readonly() }
                });
            }
            if let Some(bridge) = plan.bridge.clone() {
                b = b.volume("/fusion", move |v| v.bind(bridge));
            }
            let sb = if plan.replace {
                b.replace().create().await
            } else {
                b.connect_or_create().await
            }
            .map_err(|e| format!("the sandbox couldn't start: {e}"))?;
            let mut guard = StopOnDrop {
                name: plan.name.clone(),
                remove: plan.remove_after,
                armed: true,
            };
            let bridge = plan.bridge.is_some();
            if script.trim().is_empty() {
                // a service: the image's own program runs; kept until the run is dropped or times out
                tokio::time::sleep(timeout).await;
                guard.armed = false;
                let _ = sb.stop().await;
                return Ok(Output::default());
            }
            let out = sb
                .shell_with(script.to_string(), |mut e| {
                    e = e.cwd(work.clone()).timeout(timeout);
                    if bridge {
                        e = e.env("FUSION_BRIDGE", "/fusion");
                    }
                    e
                })
                .await;
            guard.armed = false;
            let _ = sb.stop().await;
            if plan.remove_after {
                // its disk goes too; it may take a moment to be stopped
                for _ in 0..20 {
                    if microsandbox::sandbox::Sandbox::remove(&plan.name)
                        .await
                        .is_ok()
                    {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(500)).await;
                }
            }
            let out = out.map_err(|e| format!("the command failed to run: {e}"))?;
            Ok(Output {
                code: out.status().code,
                stdout: out
                    .stdout()
                    .unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into()),
                stderr: out
                    .stderr()
                    .unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into()),
            })
        })
    }

    fn stop<'a>(&'a self, name: &'a str) -> DoneFuture<'a> {
        Box::pin(async move {
            if let Ok(sb) = microsandbox::sandbox::Sandbox::get(name).await {
                sb.stop_with_timeout(Duration::from_secs(20))
                    .await
                    .map_err(|e| format!("{name} didn't stop: {e}"))?;
            }
            Ok(())
        })
    }

    fn about(&self) -> String {
        "a Linux microVM on this machine (Alpine: busybox sh, grep, sed, awk, find; no network)"
            .into()
    }
}
