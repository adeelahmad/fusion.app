//! Warm sandboxes: one per function, started by its first invocation, kept for the next ones until it's idle for
//! the function's `idle_s`, replaced when the function's settings or code change, and replaced after a timeout (a
//! fresh execution environment, as Lambda does). One invocation at a time per sandbox.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex as StdMutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use fusion_sandbox::{Exec, Mount, Net as SbNet, Output, Place, Plan, Publish};
use serde_json::Value;
use tokio::sync::Mutex;
use tokio::task::JoinHandle;

use crate::runtimes::{RIE, TASK_ROOT};
use crate::store::{self, Function, Net};
use crate::wire::{self, INVOKE};
use crate::{FnError, Invoked, NOT_FOUND, SERVICE, TIMED_OUT};

/// The port the emulator listens on inside the sandbox.
pub const GUEST_PORT: u16 = 8080;
/// Where the function's log folder is inside the sandbox.
pub const GUEST_LOGS: &str = "/var/log/fusion";
/// The longest a sandbox lives, even when busy.
const MAX_LIFE: Duration = Duration::from_secs(12 * 3600);
/// How long a sandbox may take to answer the first time (its image may be fetched first: a few hundred MB).
const FIRST_START: Duration = Duration::from_secs(900);
/// A log over this is started afresh when its sandbox starts.
const MAX_LOG: u64 = 16 << 20;

/// Where things are for the emulator.
#[derive(Debug, Clone, PartialEq)]
pub enum Layout {
    /// In AWS's image, in a sandbox (the real thing).
    Sandbox,
    /// On this machine with an emulator built here and the function's own `bootstrap` (tests, with
    /// [`fusion_sandbox::HostShell`]).
    Host { rie: PathBuf },
}

struct Warm {
    version: String,
    port: u16,
    task: JoinHandle<Result<Output, String>>,
    /// One invocation at a time.
    turn: Mutex<()>,
    last: StdMutex<Instant>,
    log: PathBuf,
    /// Its runner and VM name, to stop it and wait for that.
    exec: Arc<dyn Exec>,
    vm: String,
}

impl Warm {
    fn alive(&self) -> bool {
        !self.task.is_finished()
    }

    fn touch(&self) {
        *self.last.lock().unwrap_or_else(PoisonError::into_inner) = Instant::now();
    }

    fn idle_for(&self) -> Duration {
        self.last
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .elapsed()
    }
}

type Slot = Arc<Mutex<Option<Arc<Warm>>>>;

/// The warm sandboxes.
pub struct Pool {
    /// A fixed runner (tests); None: the one for the function's `run_on`.
    exec: Option<Arc<dyn Exec>>,
    layout: Layout,
    slots: StdMutex<HashMap<String, Slot>>,
}

/// The runtime the sandboxes live on, so they outlast the run or request that started them (None: it couldn't
/// start).
fn background() -> Option<&'static tokio::runtime::Handle> {
    static RT: OnceLock<Option<tokio::runtime::Handle>> = OnceLock::new();
    RT.get_or_init(|| {
        let (tx, rx) = std::sync::mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("fusion-functions".into())
            .spawn(move || {
                match tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(2)
                    .thread_name("fusion-functions")
                    .enable_all()
                    .build()
                {
                    Ok(rt) => {
                        let _ = tx.send(Some(rt.handle().clone()));
                        rt.block_on(std::future::pending::<()>());
                    }
                    Err(_) => {
                        let _ = tx.send(None);
                    }
                }
            });
        spawned.ok().and_then(|_| rx.recv().ok().flatten())
    })
    .as_ref()
}

/// Runs `work` on the sandboxes' runtime and waits for it (None: the runtime is gone). Not from inside an async
/// task: use the async calls there.
pub fn on_background<T: Send + 'static>(
    work: impl std::future::Future<Output = T> + Send + 'static,
) -> Option<T> {
    let (tx, rx) = std::sync::mpsc::channel();
    background()?.spawn(async move {
        let _ = tx.send(work.await);
    });
    rx.recv().ok()
}

/// Starts `work` on the sandboxes' runtime and doesn't wait for it (false: the runtime is gone).
pub fn spawn_background(work: impl std::future::Future<Output = ()> + Send + 'static) -> bool {
    background().map(|rt| rt.spawn(work)).is_some()
}

impl Pool {
    pub fn new(exec: Option<Arc<dyn Exec>>, layout: Layout) -> Pool {
        Pool {
            exec,
            layout,
            slots: StdMutex::new(HashMap::new()),
        }
    }

    /// The pool every caller shares (the flows' node, the API, the command line).
    pub fn shared() -> &'static Pool {
        static P: OnceLock<Pool> = OnceLock::new();
        P.get_or_init(|| Pool::new(None, Layout::Sandbox))
    }

    fn slot(&self, key: &str) -> Slot {
        let mut g = self.slots.lock().unwrap_or_else(PoisonError::into_inner);
        g.entry(key.to_string()).or_default().clone()
    }

    /// The functions with a warm sandbox now: `(home's function key, version, idle seconds)`.
    pub async fn warm(&self) -> Vec<(String, String, u64)> {
        let slots: Vec<(String, Slot)> = self
            .slots
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        let mut out = Vec::new();
        for (k, s) in slots {
            if let Some(w) = s.lock().await.as_ref().filter(|w| w.alive()) {
                out.push((k, w.version.clone(), w.idle_for().as_secs()));
            }
        }
        out.sort();
        out
    }

    /// Stops the function's warm sandbox, if it has one.
    pub async fn stop(&self, home: &Path, name: &str) {
        let slot = self.slot(&key(home, name));
        if let Some(w) = slot.lock().await.take() {
            w.task.abort();
            // and wait for the VM to stop, so a process that ends next leaves none behind
            let _ = w.exec.stop(&w.vm).await;
        }
    }

    /// Runs the function with `payload`.
    pub async fn invoke(
        &self,
        home: &Path,
        given: &str,
        payload: &Value,
    ) -> Result<Invoked, FnError> {
        let name = crate::bare_name(given);
        let f = store::get(home, name).map_err(|e| {
            if store::exists(home, name) {
                FnError::service(e)
            } else {
                FnError::new(NOT_FOUND, e)
            }
        })?;
        f.check().map_err(FnError::service)?;
        let version = store::version(home, name, &f);
        let slot = self.slot(&key(home, name));
        let (warm, cold) = {
            let mut g = slot.lock().await;
            match g.as_ref() {
                Some(w) if w.alive() && w.version == version => (w.clone(), false),
                _ => {
                    if let Some(old) = g.take() {
                        old.task.abort();
                    }
                    let w = Arc::new(self.start(home, name, &f, &version).await?);
                    reap_when_idle(slot.clone(), w.clone(), f.idle());
                    *g = Some(w.clone());
                    (w, true)
                }
            }
        };
        let _turn = warm.turn.lock().await;
        warm.touch();
        let from = std::fs::metadata(&warm.log).map_or(0, |m| m.len());
        let body = serde_json::to_vec(payload).map_err(|e| FnError::service(e.to_string()))?;
        let started = Instant::now();
        let limit = Duration::from_secs(u64::from(f.timeout_s) + 15);
        let answer = wire::request(warm.port, "POST", INVOKE, &body, limit).await;
        let duration_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        warm.touch();
        // the emulator writes its REPORT line just after answering
        tokio::time::sleep(Duration::from_millis(60)).await;
        let logs = read_from(&warm.log, from);
        let out = match answer {
            Ok(a) => wire::outcome(&a, f.timeout_s),
            Err(e) if e == "timed out" => Err(FnError::new(
                TIMED_OUT,
                format!("Task timed out after {}.00 seconds", f.timeout_s),
            )),
            Err(e) => Err(FnError::service(if warm.alive() {
                e
            } else {
                format!("the function's sandbox stopped: {e}")
            })),
        };
        match out {
            Ok(result) => Ok(Invoked {
                result,
                logs,
                duration_ms,
                cold,
            }),
            Err(mut e) => {
                if e.error_type == TIMED_OUT || e.error_type == SERVICE {
                    // a fresh sandbox for the next invocation
                    warm.task.abort();
                    let mut g = slot.lock().await;
                    if g.as_ref().is_some_and(|w| Arc::ptr_eq(w, &warm)) {
                        *g = None;
                    }
                }
                e.logs = logs;
                Err(e)
            }
        }
    }

    async fn start(
        &self,
        home: &Path,
        name: &str,
        f: &Function,
        version: &str,
    ) -> Result<Warm, FnError> {
        let exec = match self.exec.clone() {
            Some(e) => e,
            None => fusion_sandbox::exec_for(&Place::parse(&f.run_on))
                .map_err(|e| FnError::service(format!("the function can't run: {e}")))?,
        };
        let logs = store::dir(home, name).join("logs");
        std::fs::create_dir_all(&logs)
            .map_err(|e| FnError::service(format!("{}: {e}", logs.display())))?;
        let log = logs.join("invocations.log");
        if std::fs::metadata(&log).is_ok_and(|m| m.len() > MAX_LOG) {
            let _ = std::fs::remove_file(&log);
        }
        // its layers, laid into its own opt/ (mounted at /opt)
        crate::layers::build_opt(home, name, f).map_err(FnError::service)?;
        let port = free_port().map_err(FnError::service)?;
        let (plan, script) = plan(home, name, f, port, &self.layout)?;
        let (runner, vm) = (exec.clone(), plan.name.clone());
        let life = MAX_LIFE;
        let rt = background()
            .ok_or_else(|| FnError::service("the functions' runner couldn't start a thread"))?;
        let task = rt.spawn(async move { exec.run(&plan, &script, life).await });
        let deadline = Instant::now() + FIRST_START;
        loop {
            if task.is_finished() {
                let why = match task.await {
                    Ok(Ok(o)) => {
                        let tail = log_tail(&log);
                        let said = [o.stderr.trim(), o.stdout.trim(), tail.trim()]
                            .into_iter()
                            .find(|s| !s.is_empty())
                            .unwrap_or("")
                            .to_string();
                        format!("the function's sandbox ended (code {}): {said}", o.code)
                    }
                    Ok(Err(e)) => format!("the function's sandbox couldn't start: {e}"),
                    Err(e) => format!("the function's sandbox couldn't start: {e}"),
                };
                return Err(FnError::service(why.trim_end_matches(": ").to_string()));
            }
            // the emulator answers anything but a POST with 404 or 405 once it listens
            if wire::request(port, "GET", INVOKE, b"", Duration::from_secs(3))
                .await
                .is_ok()
            {
                break;
            }
            if Instant::now() > deadline {
                task.abort();
                return Err(FnError::service(format!(
                    "the function's sandbox didn't answer within {} minutes",
                    FIRST_START.as_secs() / 60
                )));
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        Ok(Warm {
            version: version.to_string(),
            port,
            task,
            turn: Mutex::new(()),
            last: StdMutex::new(Instant::now()),
            log,
            exec: runner,
            vm,
        })
    }
}

fn key(home: &Path, name: &str) -> String {
    format!("{}#{name}", home.display())
}

fn free_port() -> Result<u16, String> {
    let l = std::net::TcpListener::bind("127.0.0.1:0").map_err(|e| format!("no free port: {e}"))?;
    l.local_addr().map(|a| a.port()).map_err(|e| e.to_string())
}

/// Stops the sandbox once it's been idle long enough (never during an invocation).
fn reap_when_idle(slot: Slot, w: Arc<Warm>, idle_s: u32) {
    let idle = Duration::from_secs(u64::from(idle_s.max(1)));
    let Some(rt) = background() else {
        return;
    };
    rt.spawn(async move {
        loop {
            tokio::time::sleep(idle.min(Duration::from_secs(15))).await;
            if !w.alive() {
                break;
            }
            if w.idle_for() >= idle && w.turn.try_lock().is_ok() {
                let mut g = slot.lock().await;
                if g.as_ref().is_some_and(|x| Arc::ptr_eq(x, &w)) {
                    *g = None;
                }
                w.task.abort();
                break;
            }
        }
    });
}

fn read_from(path: &Path, from: u64) -> String {
    let Ok(bytes) = std::fs::read(path) else {
        return String::new();
    };
    let start = usize::try_from(from).unwrap_or(usize::MAX).min(bytes.len());
    let text = String::from_utf8_lossy(&bytes[start..]);
    let text = text.trim_end();
    // the most kept: the last 64 KB
    let cut = text.len().saturating_sub(64 * 1024);
    let mut i = cut;
    while !text.is_char_boundary(i) {
        i += 1;
    }
    text[i..].to_string()
}

fn log_tail(path: &Path) -> String {
    let len = std::fs::metadata(path).map_or(0, |m| m.len());
    let t = read_from(path, len.saturating_sub(2048));
    t.lines()
        .rev()
        .take(15)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect::<Vec<_>>()
        .join("\n")
}

/// Quotes `s` for a POSIX shell.
fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// The function's sandbox and the command that starts its emulator.
pub fn plan(
    home: &Path,
    name: &str,
    f: &Function,
    port: u16,
    layout: &Layout,
) -> Result<(Plan, String), FnError> {
    let rt = f.rt().map_err(FnError::service)?;
    let code = store::code_dir(home, name);
    let logs = store::dir(home, name).join("logs");
    let mut env: Vec<(String, String)> = vec![
        ("AWS_LAMBDA_FUNCTION_NAME".into(), name.into()),
        ("AWS_LAMBDA_FUNCTION_VERSION".into(), "$LATEST".into()),
        (
            "AWS_LAMBDA_FUNCTION_MEMORY_SIZE".into(),
            f.memory_mb.to_string(),
        ),
        (
            "AWS_LAMBDA_FUNCTION_TIMEOUT".into(),
            f.timeout_s.to_string(),
        ),
        ("AWS_EXECUTION_ENV".into(), format!("AWS_Lambda_{}", rt.id)),
    ];
    if !f.env.contains_key("AWS_REGION") {
        let region = f
            .env
            .get("AWS_DEFAULT_REGION")
            .cloned()
            .unwrap_or_else(|| "us-east-1".into());
        env.push(("AWS_REGION".into(), region));
    }
    if !f.env.contains_key("AWS_DEFAULT_REGION") {
        let region = f
            .env
            .get("AWS_REGION")
            .cloned()
            .unwrap_or_else(|| "us-east-1".into());
        env.push(("AWS_DEFAULT_REGION".into(), region));
    }
    env.extend(f.env.iter().map(|(k, v)| (k.clone(), v.clone())));
    let (script, ports, mounts, image) = match layout {
        Layout::Sandbox => {
            let script = format!(
                "export _HANDLER={h} LAMBDA_TASK_ROOT={TASK_ROOT} LAMBDA_RUNTIME_DIR=/var/runtime \
                 PATH=/var/lang/bin:/usr/local/bin:/usr/bin/:/bin:/opt/bin \
                 LD_LIBRARY_PATH=/var/lang/lib:/lib64:/usr/lib64:/var/runtime:/var/runtime/lib:/var/task:/var/task/lib:/opt/lib; \
                 cd {TASK_ROOT} && exec {RIE} --runtime-interface-emulator-address 0.0.0.0:{GUEST_PORT} {boot} \
                 >> {GUEST_LOGS}/invocations.log 2>&1",
                h = quote(&f.handler),
                boot = rt.bootstrap,
            );
            let mut mounts = vec![
                Mount::read(&code, TASK_ROOT),
                Mount::write(&logs, GUEST_LOGS),
            ];
            if !f.layers.is_empty() {
                mounts.push(Mount::read(
                    crate::layers::opt_dir(home, name),
                    crate::layers::GUEST_OPT,
                ));
            }
            (
                script,
                vec![Publish {
                    guest: GUEST_PORT,
                    host: port,
                }],
                mounts,
                Some(rt.reference()),
            )
        }
        Layout::Host { rie } => {
            // on one machine the runtime API needs its own port too (in a sandbox it's the VM's 9001)
            let api = free_port().map_err(FnError::service)?;
            // (no /opt on this machine: a test's bootstrap finds the layers at FUSION_OPT)
            let script = format!(
                "export _HANDLER={h} LAMBDA_TASK_ROOT={c} FUSION_OPT={o}; cd {c} && exec {r} --runtime-api-address \
                 127.0.0.1:{api} --runtime-interface-emulator-address 127.0.0.1:{port} {c}/bootstrap >> {l} 2>&1",
                h = quote(&f.handler),
                c = quote(&code.to_string_lossy()),
                o = quote(&crate::layers::opt_dir(home, name).to_string_lossy()),
                r = quote(&rie.to_string_lossy()),
                l = quote(&logs.join("invocations.log").to_string_lossy()),
            );
            (script, Vec::new(), Vec::new(), None)
        }
    };
    let plan = Plan {
        name: format!("fusion-fn-{}", name.to_ascii_lowercase().replace('_', "-")),
        mounts,
        image,
        labels: vec![
            ("fusion.by".into(), "function".into()),
            ("fusion.what".into(), format!("the function {name}")),
            ("fusion.function".into(), name.into()),
        ],
        // Lambda gives a second CPU from 1,769 MB
        cpus: if f.memory_mb >= 1769 { 2 } else { 1 },
        memory_mb: f.memory_mb.max(256),
        env,
        net: match &f.net {
            Net::None => SbNet::Ingress,
            Net::Https(hosts) => SbNet::Https(hosts.clone()),
        },
        ports,
        workdir: Some(TASK_ROOT.into()),
        replace: true,
        ..Plan::default()
    };
    Ok((plan, script))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sandbox_is_awss_image_with_the_code_read_only() {
        let home = PathBuf::from("/h");
        let mut f = Function {
            handler: "app.handler".into(),
            memory_mb: 2048,
            ..Function::default()
        };
        f.env.insert("TABLE".into(), "orders".into());
        let (p, script) = plan(&home, "Orders_API", &f, 4321, &Layout::Sandbox)
            .unwrap_or_else(|_| (Plan::default(), String::new()));
        assert_eq!(p.name, "fusion-fn-orders-api");
        assert!(
            p.image
                .as_deref()
                .is_some_and(|i| i.starts_with("public.ecr.aws/lambda/python@sha256:"))
        );
        assert_eq!(p.mounts[0].guest, TASK_ROOT);
        assert!(!p.mounts[0].write);
        assert_eq!(
            p.ports,
            vec![Publish {
                guest: 8080,
                host: 4321
            }]
        );
        assert_eq!((p.cpus, p.memory_mb), (2, 2048));
        assert_eq!(p.net, SbNet::Ingress);
        assert!(p.env.contains(&("TABLE".into(), "orders".into())));
        assert!(p.env.contains(&("AWS_REGION".into(), "us-east-1".into())));
        assert!(script.contains("exec /usr/local/bin/aws-lambda-rie --runtime-interface-emulator-address 0.0.0.0:8080 /var/runtime/bootstrap"));
        assert!(script.contains("_HANDLER='app.handler'"));
        f.runtime = "provided.al2023".into();
        let (_, script) = plan(&home, "x", &f, 1, &Layout::Sandbox)
            .unwrap_or_else(|_| (Plan::default(), String::new()));
        assert!(script.contains(" /var/task/bootstrap "));
        assert_eq!(p.mounts.len(), 2, "no layers: no /opt");
        f.layers = vec!["pandas".into()];
        let (p, _) = plan(&home, "x", &f, 1, &Layout::Sandbox)
            .unwrap_or_else(|_| (Plan::default(), String::new()));
        let opt = p.mounts.iter().find(|m| m.guest == "/opt");
        assert!(opt.is_some_and(|m| !m.write && m.host.ends_with("functions/x/opt")));
    }
}
