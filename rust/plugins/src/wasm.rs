//! WebAssembly nodes: a WASI command run in wasmtime, inside the binary.
//!
//! - stdin is the job, stdout the reply (at most 16 MiB), stderr its log (at most 1 MiB; `progress`
//!   lines are read when it ends).
//! - It sees `/work` (its work folder, read-write), `/plugin` (the plugin's folder, read-only) and
//!   `/input` (the item's file, read-only, linked or copied in for the call); the job's `work`, `dir` and
//!   `resource.path` name those, and a reply's paths under `/work/` come back relative to it.
//! - No sockets (WASI preview 1 has none and none are given): it calls out through the host's `fusion.http`,
//!   to its plugin's declared hosts only ([`crate::net`]). No environment, one argument (the node's id). A time cap (the node's `timeout_s`, 60 s if left out) and a memory cap (`memory_mb`,
//!   1024 if left out); a cancelled item stops it at once.
//! - The module is compiled once, on its first call, and kept.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use fusion_flow::Readiness;
use fusion_flow::contract::{Exec, ExecFailure, Job, Reply, parse_progress};
use tokio_util::sync::CancellationToken;
use wasmtime::{Config, Engine, Linker, Module, Store, StoreLimits, StoreLimitsBuilder, Trap};
use wasmtime_wasi::p1::{self, WasiP1Ctx};
use wasmtime_wasi::p2::pipe::{MemoryInputPipe, MemoryOutputPipe};
use wasmtime_wasi::{FsPerms, I32Exit, WasiCtxBuilder};

/// What a reply may be, at most.
pub const STDOUT_MAX: usize = 16 << 20;
pub const STDERR_MAX: usize = 1 << 20;
/// The item's file is copied in when it can't be linked, up to this size.
pub const COPY_MAX: u64 = 512 << 20;
const TICK: Duration = Duration::from_millis(20);

/// The one engine (epoch interruption on, ticked every 20 ms by a thread of its own).
pub fn engine() -> Result<&'static Engine, String> {
    static ENGINE: OnceLock<Result<Engine, String>> = OnceLock::new();
    ENGINE
        .get_or_init(|| {
            let mut c = Config::new();
            c.epoch_interruption(true);
            let e = Engine::new(&c).map_err(|e| format!("the WebAssembly engine: {e}"))?;
            let ticker = e.clone();
            std::thread::Builder::new()
                .name("fusion-wasm-epoch".into())
                .spawn(move || {
                    loop {
                        std::thread::sleep(TICK);
                        ticker.increment_epoch();
                    }
                })
                .map_err(|e| format!("the WebAssembly clock: {e}"))?;
            Ok(e)
        })
        .as_ref()
        .map_err(Clone::clone)
}

struct State {
    wasi: WasiP1Ctx,
    limits: StoreLimits,
    /// The hosts its plugin declares, the last call's reply, and the calls made.
    network: Arc<Vec<String>>,
    /// Its plugin's id (the cost layer writes priced calls under it, ADR-112).
    plugin: Arc<str>,
    /// Its work folder on this computer (for `body_file` and `save_to`, ADR-041), when it has one.
    work: Option<PathBuf>,
    /// The item's file's folder (`/input`), which `body_file` may also send from (read only).
    input: Option<PathBuf>,
    last: Vec<u8>,
    calls: u32,
}

/// A module's memory, as bytes.
fn memory(caller: &mut wasmtime::Caller<'_, State>) -> Option<wasmtime::Memory> {
    caller.get_export("memory").and_then(|e| e.into_memory())
}

/// `fusion.http` and `fusion.http_read` ([`crate::net`]).
fn add_net(linker: &mut Linker<State>) -> wasmtime::Result<()> {
    linker.func_wrap(
        "fusion",
        "http",
        |mut caller: wasmtime::Caller<'_, State>, ptr: i32, len: i32| -> i32 {
            let Some(mem) = memory(&mut caller) else {
                return -1;
            };
            let (Ok(ptr), Ok(len)) = (usize::try_from(ptr), usize::try_from(len)) else {
                return -1;
            };
            let mut req = vec![0u8; len];
            if mem.read(&caller, ptr, &mut req).is_err() {
                return -1;
            }
            let state = caller.data_mut();
            state.calls += 1;
            let reply = if state.calls > crate::net::MAX_CALLS {
                serde_json::json!({"status": 0, "error": "too many calls in one job"})
            } else {
                crate::net::call_for(
                    &state.plugin,
                    &state.network,
                    state.work.as_deref(),
                    state.input.as_deref(),
                    &req,
                )
            };
            state.last = serde_json::to_vec(&reply).unwrap_or_default();
            i32::try_from(state.last.len()).unwrap_or(-1)
        },
    )?;
    linker.func_wrap(
        "fusion",
        "http_read",
        |mut caller: wasmtime::Caller<'_, State>, dst: i32, cap: i32| -> i32 {
            let Some(mem) = memory(&mut caller) else {
                return -1;
            };
            let (Ok(dst), Ok(cap)) = (usize::try_from(dst), usize::try_from(cap)) else {
                return -1;
            };
            let bytes = std::mem::take(&mut caller.data_mut().last);
            let n = bytes.len().min(cap);
            let ok = mem.write(&mut caller, dst, &bytes[..n]).is_ok();
            caller.data_mut().last = bytes;
            if ok {
                i32::try_from(n).unwrap_or(-1)
            } else {
                -1
            }
        },
    )?;
    Ok(())
}

/// A node that is a WebAssembly module.
pub struct WasmExec {
    file: PathBuf,
    network: Arc<Vec<String>>,
    timeout: Duration,
    memory: usize,
    module: Mutex<Option<Module>>,
}

impl WasmExec {
    /// `file` is the module; `timeout_s` and `memory_mb` the node's caps (60 s and 1024 MiB if None).
    pub fn new(file: PathBuf, timeout_s: Option<f64>, memory_mb: Option<u64>) -> WasmExec {
        WasmExec {
            file,
            network: Arc::new(Vec::new()),
            timeout: Duration::from_secs_f64(timeout_s.unwrap_or(60.0).clamp(0.05, 86_400.0)),
            memory: (memory_mb.unwrap_or(1024).clamp(1, 16 * 1024) as usize) << 20,
            module: Mutex::new(None),
        }
    }

    /// The hosts it may call through `fusion.http` (its plugin's `permissions.network`).
    pub fn network(mut self, hosts: Vec<String>) -> WasmExec {
        self.network = Arc::new(hosts);
        self
    }

    /// The module, compiled on first use.
    pub fn module(&self) -> Result<Module, ExecFailure> {
        let mut m = self.module.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(m) = &*m {
            return Ok(m.clone());
        }
        if !self.file.is_file() {
            return Err(ExecFailure::Missing(self.file.display().to_string()));
        }
        let engine = engine().map_err(ExecFailure::Io)?;
        let module = Module::from_file(engine, &self.file).map_err(|e| ExecFailure::Exit {
            code: None,
            stderr: format!("{e:#}"),
            reply: Some(Box::new(Reply {
                error: Some(format!(
                    "{} isn't a WebAssembly module Fusion can run",
                    self.file.display()
                )),
                ..Reply::default()
            })),
        })?;
        *m = Some(module.clone());
        Ok(module)
    }
}

/// The item's file, put in `input` for the call (a hard link, else a copy up to [`COPY_MAX`]); its path
/// inside the module, or None when it can't be handed over.
fn stage(input: &Path, path: &str) -> Option<String> {
    let src = Path::new(path);
    let name = src.file_name()?.to_string_lossy().into_owned();
    let to = input.join(&name);
    let linked = std::fs::hard_link(src, &to).is_ok();
    if !linked {
        let size = std::fs::metadata(src).ok()?.len();
        if size > COPY_MAX || std::fs::copy(src, &to).is_err() {
            return None;
        }
    }
    Some(format!("/input/{name}"))
}

/// A path the module gave back, relative to its work folder when it's under `/work/`.
fn from_guest(p: &str) -> String {
    p.strip_prefix("/work/").unwrap_or(p).to_string()
}

pub(crate) enum End {
    Exit(i32),
    Trap(String),
    /// It used up its fuel (its CPU allowance).
    OutOfFuel,
}

/// One run of a WASI command in the sandbox: what it gets, and its caps.
pub(crate) struct Sandbox {
    pub engine: &'static Engine,
    pub module: Module,
    pub stdin: Vec<u8>,
    pub args: Vec<String>,
    /// Host folder, where the module sees it, and whether it may write there.
    pub dirs: Vec<(PathBuf, String, bool)>,
    pub memory: usize,
    pub timeout: Duration,
    /// Instructions it may run (the engine must consume fuel), None for no fuel cap.
    pub fuel: Option<u64>,
    pub network: Arc<Vec<String>>,
    /// Whose calls out these are, for the cost layer (the job's kind: `plugin.<id>.<node>`).
    pub plugin: Arc<str>,
}

/// How a sandboxed run went.
pub(crate) struct Ran {
    pub end: End,
    pub stdout: Vec<u8>,
    pub stderr: String,
    pub stopped: bool,
    pub timed_out: bool,
}

/// `sb` run on a blocking thread; a cancelled `cancel` stops it at once.
pub(crate) async fn run_sandboxed(
    sb: Sandbox,
    cancel: &CancellationToken,
) -> Result<Ran, ExecFailure> {
    let stopped = Arc::new(AtomicBool::new(false));
    let timed_out = Arc::new(AtomicBool::new(false));
    let stdout = MemoryOutputPipe::new(STDOUT_MAX);
    let stderr = MemoryOutputPipe::new(STDERR_MAX);
    let (out2, err2) = (stdout.clone(), stderr.clone());
    let (stop2, late2) = (stopped.clone(), timed_out.clone());
    let run = tokio::task::spawn_blocking(move || -> Result<End, String> {
        let Sandbox {
            engine,
            module,
            stdin,
            args,
            dirs,
            memory,
            timeout,
            fuel,
            network,
            plugin,
        } = sb;
        let mut b = WasiCtxBuilder::new();
        b.stdin(MemoryInputPipe::new(stdin))
            .stdout(out2)
            .stderr(err2);
        for a in &args {
            b.arg(a);
        }
        for (host, guest, write) in &dirs {
            let perms = if *write {
                FsPerms::ReadWrite
            } else {
                FsPerms::ReadOnly
            };
            b.preopened_dir(host, guest, perms)
                .map_err(|e| format!("{guest}: {e}"))?;
        }
        let work = dirs
            .iter()
            .find(|(_, guest, write)| guest == "/work" && *write)
            .map(|(host, _, _)| host.clone());
        let input = dirs
            .iter()
            .find(|(_, guest, _)| guest == "/input")
            .map(|(host, _, _)| host.clone());
        let state = State {
            wasi: b.build_p1(),
            limits: StoreLimitsBuilder::new()
                .memory_size(memory)
                .instances(4)
                .tables(16)
                .memories(4)
                .build(),
            network,
            plugin,
            work,
            input,
            last: Vec::new(),
            calls: 0,
        };
        let mut store = Store::new(engine, state);
        store.limiter(|s| &mut s.limits);
        if let Some(f) = fuel {
            store
                .set_fuel(f)
                .map_err(|e| format!("the CPU allowance: {e}"))?;
        }
        let deadline = Instant::now() + timeout;
        store.set_epoch_deadline(1);
        store.epoch_deadline_callback(move |_| {
            if stop2.load(Ordering::SeqCst) {
                return Err(wasmtime::Error::msg("stopped"));
            }
            if Instant::now() >= deadline {
                late2.store(true, Ordering::SeqCst);
                return Err(wasmtime::Error::msg("ran past its time"));
            }
            Ok(wasmtime::UpdateDeadline::Continue(1))
        });
        let mut linker: Linker<State> = Linker::new(engine);
        p1::add_to_linker_sync(&mut linker, |s| &mut s.wasi).map_err(|e| format!("WASI: {e}"))?;
        add_net(&mut linker).map_err(|e| format!("fusion.http: {e}"))?;
        let instance = match linker.instantiate(&mut store, &module) {
            Ok(i) => i,
            Err(e) => return Ok(End::Trap(format!("{e:#}"))),
        };
        let start = instance
            .get_typed_func::<(), ()>(&mut store, "_start")
            .map_err(|_| "it isn't a WASI command (no _start)".to_string())?;
        Ok(match start.call(&mut store, ()) {
            Ok(()) => End::Exit(0),
            Err(e) => match e.downcast_ref::<I32Exit>() {
                Some(I32Exit(code)) => End::Exit(*code),
                None if e.downcast_ref::<Trap>() == Some(&Trap::OutOfFuel) => End::OutOfFuel,
                None => End::Trap(format!("{e:#}")),
            },
        })
    });
    let watch = {
        let stopped = stopped.clone();
        let cancel = cancel.clone();
        tokio::spawn(async move {
            cancel.cancelled().await;
            stopped.store(true, Ordering::SeqCst);
        })
    };
    let ended = run.await;
    watch.abort();
    let end = match ended {
        Ok(Ok(end)) => end,
        Ok(Err(why)) => return Err(ExecFailure::Io(why)),
        Err(e) => return Err(ExecFailure::Io(format!("the module's thread: {e}"))),
    };
    Ok(Ran {
        end,
        stdout: stdout.contents().to_vec(),
        stderr: String::from_utf8_lossy(&stderr.contents()).into_owned(),
        stopped: stopped.load(Ordering::SeqCst),
        timed_out: timed_out.load(Ordering::SeqCst),
    })
}

/// A sandboxed run's reply, as the engine takes it: its last `progress` line passed on, a stop or a
/// time-out as such, the reply's paths under `/work/` made relative to the work folder.
pub(crate) fn reply_of(
    ran: Ran,
    timeout: Duration,
    fuel_words: &str,
    progress: &(dyn Fn(f64) + Send + Sync),
) -> Result<Reply, ExecFailure> {
    let Ran {
        end,
        stdout: out,
        stderr: err_text,
        stopped,
        timed_out,
    } = ran;
    let mut last = None;
    for line in err_text.lines() {
        if let Some(p) = parse_progress(line) {
            last = Some(p);
        }
    }
    if let Some(p) = last {
        progress(p);
    }
    if stopped {
        return Err(ExecFailure::Cancelled);
    }
    if timed_out {
        return Err(ExecFailure::Timeout(timeout.as_secs_f64()));
    }
    let reply = serde_json::from_slice::<Reply>(&out).map(|mut r| {
        for f in &mut r.files {
            f.path = from_guest(&f.path);
        }
        for c in &mut r.resources {
            if let Some(p) = c.path.take() {
                c.path = Some(PathBuf::from(from_guest(&p.to_string_lossy())));
            }
        }
        r
    });
    match end {
        End::Exit(0) => reply.map_err(|e| {
            let shown = String::from_utf8_lossy(&out[..out.len().min(200)]).into_owned();
            ExecFailure::BadReply(format!("{e} (it printed: {shown:?})"))
        }),
        End::Exit(code) => Err(ExecFailure::Exit {
            code: Some(code),
            stderr: tail(&err_text),
            reply: reply.ok().map(Box::new),
        }),
        End::OutOfFuel => Err(ExecFailure::Exit {
            code: None,
            stderr: tail(&err_text),
            reply: Some(Box::new(Reply {
                error: Some(format!(
                    "it used up its CPU allowance ({fuel_words}); raise the node's CPU cap if it needs more"
                )),
                ..Reply::default()
            })),
        }),
        End::Trap(why) => Err(ExecFailure::Exit {
            code: None,
            stderr: tail(&format!("{err_text}\n{why}")),
            reply: Some(Box::new(Reply {
                error: Some(format!(
                    "the module stopped: {}",
                    why.lines().next().unwrap_or("a trap")
                )),
                ..Reply::default()
            })),
        }),
    }
}

/// The item's file staged in a fresh `<work>-input` folder: the folder, and the file's path inside the
/// module (None when there's none, or it can't be handed over).
pub(crate) fn stage_input(job: &Job) -> Result<(PathBuf, Option<String>), ExecFailure> {
    let input = PathBuf::from(format!("{}-input", job.work));
    let _ = std::fs::remove_dir_all(&input);
    std::fs::create_dir_all(&input).map_err(|e| ExecFailure::Io(format!("input folder: {e}")))?;
    let path = job.resource.path.as_deref().and_then(|p| stage(&input, p));
    Ok((input, path))
}

#[async_trait::async_trait]
impl Exec for WasmExec {
    async fn call(
        &self,
        job: &Job,
        cancel: &CancellationToken,
        progress: &(dyn Fn(f64) + Send + Sync),
    ) -> Result<Reply, ExecFailure> {
        let module = self.module()?;
        let work = PathBuf::from(&job.work);
        std::fs::create_dir_all(&work).map_err(|e| ExecFailure::Io(format!("work folder: {e}")))?;
        let (input, staged) = stage_input(job)?;

        let mut guest = job.clone();
        guest.work = "/work".into();
        guest.dir = "/plugin".into();
        guest.resource.path = staged;
        let stdin = serde_json::to_vec(&guest).map_err(|e| ExecFailure::Io(e.to_string()))?;

        let plugin_dir = PathBuf::from(&job.dir);
        let mut dirs = vec![(work, "/work".to_string(), true)];
        if plugin_dir.is_dir() {
            dirs.push((plugin_dir, "/plugin".to_string(), false));
        }
        dirs.push((input.clone(), "/input".to_string(), false));
        let ran = run_sandboxed(
            Sandbox {
                engine: engine().map_err(ExecFailure::Io)?,
                module,
                stdin,
                args: vec![job.node.clone()],
                dirs,
                memory: self.memory,
                timeout: self.timeout,
                fuel: None,
                network: self.network.clone(),
                plugin: Arc::from(job.kind.as_str()),
            },
            cancel,
        )
        .await;
        let _ = std::fs::remove_dir_all(&input);
        reply_of(ran?, self.timeout, "", progress)
    }

    fn ready(&self) -> Readiness {
        if self.file.is_file() {
            Readiness::Ready
        } else {
            Readiness::Blocked(self.file.display().to_string())
        }
    }
}

/// The last 4 KiB of a log.
pub fn tail(s: &str) -> String {
    let s = s.trim();
    let mut start = s.len().saturating_sub(4096);
    while !s.is_char_boundary(start) {
        start += 1;
    }
    s[start..].to_string()
}
