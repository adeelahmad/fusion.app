//! Outside-program nodes (`exec`): opt-in. A plugin's programs run only once the owner allows them
//! (`fusion plugin allow <id>`, or `POST /api/plugins/{id}/allow`); until then its program nodes wait,
//! blocked on `plugin:<id>:programs`.
//!
//! The program gets the job on stdin and answers on stdout; stderr is its log, and `progress` lines move
//! the bar as they come. Its environment is emptied but for PATH, HOME, LANG and TMPDIR (no keys from
//! Fusion's own); it's stopped at its time cap or when the item is cancelled. It runs as the owner, in the
//! system's sandbox when its plugin's is on ([`crate::confine`], ADR-162).

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, RwLock};
use std::time::Duration;

use fusion_flow::Readiness;
use fusion_flow::contract::{Exec, ExecFailure, Job, Reply, parse_progress};
use serde_json::{Map, Value};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio_util::sync::CancellationToken;

use crate::confine::Kept;
use crate::folder::find_program;
use crate::wasm::{STDOUT_MAX, tail};

/// The plugins whose programs the owner allowed (shared, so an allow takes effect at once).
pub type Allowed = Arc<RwLock<BTreeSet<String>>>;

/// What an item waits for while its plugin's programs aren't allowed.
pub fn needs(plugin: &str) -> String {
    format!("plugin:{plugin}:programs")
}

/// A program about to start in `cwd`, its environment emptied but for what every program needs, plus `env`.
pub(crate) fn command(
    program: &str,
    cwd: &Path,
    env: &Map<String, Value>,
    stderr: Stdio,
) -> tokio::process::Command {
    let mut cmd = tokio::process::Command::new(program);
    cmd.current_dir(cwd)
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(stderr)
        .kill_on_drop(true);
    for k in [
        "PATH",
        "HOME",
        "LANG",
        "TMPDIR",
        "SYSTEMROOT",
        "USERPROFILE",
    ] {
        if let Some(v) = std::env::var_os(k) {
            cmd.env(k, v);
        }
    }
    for (k, v) in env {
        cmd.env(k, crate::wrap::text_of(v));
    }
    cmd
}

pub struct ProgramExec {
    plugin: String,
    argv: Vec<String>,
    cwd: PathBuf,
    timeout: Duration,
    allowed: Allowed,
    /// What it declares it needs (MiB); the OS holds it to that where it can (ADR-053).
    memory_mb: Option<u64>,
    kept: Kept,
}

impl ProgramExec {
    /// `argv` with `{dir}` already filled in; `cwd` the plugin's folder.
    pub fn new(
        plugin: &str,
        argv: Vec<String>,
        cwd: PathBuf,
        timeout_s: Option<f64>,
        allowed: Allowed,
    ) -> ProgramExec {
        ProgramExec {
            plugin: plugin.to_string(),
            argv,
            cwd,
            timeout: Duration::from_secs_f64(timeout_s.unwrap_or(60.0).clamp(0.05, 86_400.0)),
            allowed,
            memory_mb: None,
            kept: Kept::default(),
        }
    }

    /// How the system keeps it.
    pub fn kept(mut self, kept: Kept) -> ProgramExec {
        self.kept = kept;
        self
    }

    /// Its memory cap (the node's `memory_mb`).
    pub fn memory_mb(mut self, mb: Option<u64>) -> ProgramExec {
        self.memory_mb = mb;
        self
    }

    /// The OS limit it gets: what it declares, else what's free under Fusion's memory limit (none without
    /// a limit).
    fn os_limit(&self) -> u64 {
        match self.memory_mb {
            Some(mb) => mb.saturating_mul(fusion_memory::MIB),
            None => fusion_memory::share_for_child().unwrap_or(0),
        }
    }

    fn is_allowed(&self) -> bool {
        self.allowed
            .read()
            .map(|a| a.contains(&self.plugin))
            .unwrap_or(false)
    }
}

#[async_trait::async_trait]
impl Exec for ProgramExec {
    async fn call(
        &self,
        job: &Job,
        cancel: &CancellationToken,
        progress: &(dyn Fn(f64) + Send + Sync),
    ) -> Result<Reply, ExecFailure> {
        if !self.is_allowed() {
            return Err(ExecFailure::Missing(needs(&self.plugin)));
        }
        let Some(program) = self.argv.first() else {
            return Err(ExecFailure::Missing("a program".into()));
        };
        let job = &crate::access::with_server(&self.plugin, job);
        std::fs::create_dir_all(&job.work)
            .map_err(|e| ExecFailure::Io(format!("work folder: {e}")))?;
        let make = |p: &str| command(p, &self.cwd, &Map::new(), Stdio::piped());
        let mut child = match self.kept.start(&self.argv, make, job) {
            Ok(c) => c,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err(ExecFailure::Missing(program.clone()));
            }
            Err(e) => return Err(ExecFailure::Io(format!("`{program}` didn't start: {e}"))),
        };
        // the OS's own memory limit where it has one (Linux, Windows; ADR-053)
        if let Some(pid) = child.id()
            && let Err(e) = fusion_memory::limit_pid(pid, self.os_limit())
        {
            log::warn!("plugin {}: {e}", self.plugin);
        }
        let body = serde_json::to_vec(job).map_err(|e| ExecFailure::Io(e.to_string()))?;
        let mut stdin = child.stdin.take();
        let mut stdout = child.stdout.take();
        let stderr = child.stderr.take();
        let feed = async move {
            if let Some(s) = stdin.as_mut() {
                // a program that doesn't read its stdin is fine
                let _ = s.write_all(&body).await;
                let _ = s.shutdown().await;
            }
        };
        let read_out = async move {
            let mut buf = Vec::new();
            if let Some(o) = stdout.as_mut() {
                let _ = o.take(STDOUT_MAX as u64).read_to_end(&mut buf).await;
            }
            buf
        };
        let read_err = async {
            let mut log = String::new();
            if let Some(e) = stderr {
                let mut lines = BufReader::new(e).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    if let Some(p) = parse_progress(&line) {
                        progress(p);
                    }
                    if log.len() < 1 << 20 {
                        log.push_str(&line);
                        log.push('\n');
                    }
                }
            }
            log
        };
        let all = async {
            let ((), out, log, status) = tokio::join!(feed, read_out, read_err, child.wait());
            (out, log, status)
        };
        let (out, log, status) = tokio::select! {
            r = tokio::time::timeout(self.timeout, all) => match r {
                Ok(done) => done,
                Err(_) => return Err(ExecFailure::Timeout(self.timeout.as_secs_f64())),
            },
            () = cancel.cancelled() => return Err(ExecFailure::Cancelled),
        };
        let status = status.map_err(|e| ExecFailure::Io(e.to_string()))?;
        let reply = serde_json::from_slice::<Reply>(&out);
        if status.success() {
            reply.map_err(|e| {
                let shown = String::from_utf8_lossy(&out[..out.len().min(200)]).into_owned();
                ExecFailure::BadReply(format!("{e} (it printed: {shown:?})"))
            })
        } else {
            Err(ExecFailure::Exit {
                code: status.code(),
                stderr: tail(&log),
                reply: reply.ok().map(Box::new),
            })
        }
    }

    fn ready(&self) -> Readiness {
        if !self.is_allowed() {
            return Readiness::Blocked(needs(&self.plugin));
        }
        match self.argv.first() {
            Some(p) if find_program(p).is_some() => Readiness::Ready,
            Some(p) => Readiness::Blocked(p.clone()),
            None => Readiness::Blocked("a program".into()),
        }
    }
}
