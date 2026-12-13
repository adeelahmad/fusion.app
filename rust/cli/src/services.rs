//! The app's services (manage.py): `pytts serve` keeps the API and the web app running together as two
//! child processes of this binary (`pytts api`, `pytts ui`), restarting one that stops unexpectedly;
//! `pytts api` and `pytts ui` parse their arguments here, as the original does, before the binary
//! serves them.

use std::path::Path;
use std::process::{Child, Command};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use fusion_config::path::PurePath;
use fusion_config::settings::Settings;
use fusion_config::{Env, PyError, ports};
use pycompat::Py;
use pycompat::argparse::{Into as To, Kind, Opts, Parser, Type};

use crate::common::{self as C, Ctx, Done, Fail, arg, text};

fn api_parser() -> Parser {
    let mut p = C::parser(
        "api",
        "The API service on its own: JSON, event streams and media for the web app (fusion ui), scripts and \
         other clients. Needs the access token (Bearer header or the sign-in cookie).",
    );
    p.add(
        &["--host"],
        Opts::new().help("address to listen on (default 127.0.0.1)"),
    );
    p.add(
        &["--port"],
        Opts::new().typ(Type::Int).help("default 8767 (api_port)"),
    );
    p.add(
        &["--watch"],
        Opts::new()
            .kind(Kind::StoreTrue)
            .help("also watch folders and transcribe new recordings"),
    );
    p.add(
        &["--new-token"],
        Opts::new()
            .kind(Kind::StoreTrue)
            .help("make a new access token (signs every browser out)"),
    );
    p
}

fn ui_parser() -> Parser {
    let mut p = C::parser(
        "ui",
        "The web app service on its own: serves the app and forwards /api and /media to fusion api. --build \
         rebuilds the app from web/ (a source checkout; needs Node.js 20+).",
    );
    p.add(
        &["--host"],
        Opts::new().help("address to listen on (default 127.0.0.1; 0.0.0.0 = other machines too, still token-protected by the API)"),
    );
    p.add(
        &["--port"],
        Opts::new().typ(Type::Int).help("default 8765 (web_port)"),
    );
    p.add(
        &["--api"],
        Opts::new()
            .metavar("URL")
            .help("where fusion api is (default http://127.0.0.1:8767)"),
    );
    p.add(
        &["--build"],
        Opts::new()
            .kind(Kind::StoreTrue)
            .help("build the web app (npm ci && npm run build in web/), then exit"),
    );
    p
}

fn serve_parser() -> Parser {
    let mut p = C::parser(
        "serve",
        "The web app and its API, as two services started (and kept running) together: fusion api (JSON, media, \
         jobs) and pytts ui (the app, forwarding to the API). Private: localhost and an access token by default.",
    );
    p.add(
        &["--host"],
        Opts::new().help("the web app's address (default 127.0.0.1; 0.0.0.0 = other machines too, still token-protected)"),
    );
    p.add(
        &["--port"],
        Opts::new()
            .typ(Type::Int)
            .help("the web app's port (default 8765)"),
    );
    p.add(
        &["--api-port"],
        Opts::new()
            .typ(Type::Int)
            .help("the API's port (default 8767; it stays on 127.0.0.1)"),
    );
    p.add(
        &["--watch"],
        Opts::new()
            .kind(Kind::StoreTrue)
            .help("also watch folders and transcribe new recordings"),
    );
    p.add(
        &["--open"],
        Opts::new()
            .kind(Kind::StoreTrue)
            .help("open it in the browser"),
    );
    p.add(
        &["--new-token"],
        Opts::new()
            .kind(Kind::StoreTrue)
            .help("make a new access token (signs every browser out)"),
    );
    let g = p.add_mutually_exclusive_group(false);
    p.add_to(
        To::Mutex(g, None),
        &["--api-only"],
        Opts::new()
            .kind(Kind::StoreTrue)
            .help("just the API (= fusion api)"),
    );
    p.add_to(
        To::Mutex(g, None),
        &["--ui-only"],
        Opts::new()
            .kind(Kind::StoreTrue)
            .help("just the web app (= fusion ui)"),
    );
    p
}

/// `pytts api ...` and `pytts ui ...` parsed as the original parses them, then written out again in
/// one spelling (`--host=H`, `--port=N`, the switches given) for the binary that serves them. Err: its
/// help or its usage error was printed; the status to exit with.
pub fn spelled(ctx: &Ctx, cmd: &str, argv: &[String]) -> Result<Vec<String>, i32> {
    let p = match cmd {
        "api" => api_parser(),
        "ui" => ui_parser(),
        _ => return Ok(argv.to_vec()),
    };
    let ns = match C::parse(&p, argv, ctx) {
        Ok(ns) => ns,
        Err(Fail::Parse(x)) => {
            print!("{}", x.stdout);
            eprint!("{}", x.stderr);
            return Err(x.status);
        }
        Err(_) => return Ok(argv.to_vec()),
    };
    let mut out = Vec::new();
    for (k, flag) in [
        ("host", "--host"),
        ("port", "--port"),
        ("api", "--api"),
        ("db", "--db"),
        ("config", "--config"),
    ] {
        match arg(&ns, k) {
            Py::None => {}
            v => out.push(format!("{flag}={}", v.to_str())),
        }
    }
    for (k, flag) in [
        ("watch", "--watch"),
        ("new_token", "--new-token"),
        ("build", "--build"),
        ("json", "--json"),
    ] {
        if arg(&ns, k).truthy() {
            out.push(flag.to_string());
        }
    }
    Ok(out)
}

/// `_shown(host)`: an address to open (a wildcard is this machine).
fn shown(host: &str) -> String {
    if matches!(host, "0.0.0.0" | "::" | "") {
        "127.0.0.1".into()
    } else {
        host.to_string()
    }
}

/// `server.socket_path(cfg)`: the API's file socket (api_socket): auto = api.sock beside the catalogue
/// (Windows: a named pipe of this user); empty = none.
pub fn socket_path(cfg: &Settings, env: &Env) -> Result<String, PyError> {
    let raw = match cfg.get("api_socket") {
        v if v.truthy() => v.to_str(),
        _ => String::new(),
    };
    let raw = pycompat::strip(&raw).to_string();
    let lower = raw.to_lowercase();
    if raw.is_empty() || matches!(lower.as_str(), "off" | "no" | "false" | "0") {
        return Ok(String::new());
    }
    if lower == "auto" {
        if cfg!(windows) {
            let user = env.non_empty("USERNAME").unwrap_or("me");
            let user: String = user.chars().filter(|c| pycompat::is_alnum(*c)).collect();
            return Ok(format!(r"\\.\pipe\pytts-api-{user}"));
        }
        let db = match cfg.get("db") {
            v if v.truthy() => v.to_str(),
            _ => String::new(),
        };
        let base = if db.is_empty() {
            fusion_config::brand::home(env)
        } else {
            PurePath::new(&db).expanduser(env)?.parent()
        };
        return Ok(base.join("api.sock").to_string());
    }
    if raw.starts_with("\\\\") {
        return Ok(raw);
    }
    Ok(PurePath::new(&raw).expanduser(env)?.to_string())
}

/// `server.socket_url(cfg)`: how the web app reaches the API through its file socket: unix:/path, or
/// pipe: and a named pipe on Windows ('' without one).
pub fn socket_url(cfg: &Settings, env: &Env) -> Result<String, PyError> {
    let at = socket_path(cfg, env)?;
    Ok(if at.is_empty() {
        at
    } else if cfg!(windows) {
        format!("pipe:{at}")
    } else {
        format!("unix:{at}")
    })
}

/// `server.token(rotate)`: the access token in web.token (a new one when there's none or when asked).
pub fn token(home: &Path, rotate: bool) -> Result<String, PyError> {
    let file = home.join("web.token");
    if !rotate && let Ok(t) = std::fs::read_to_string(&file) {
        let t = pycompat::strip(&t).to_string();
        if !t.is_empty() {
            return Ok(t);
        }
    }
    let t = fusion_reads::storage::token_urlsafe(24)?;
    let os = |e: std::io::Error, p: &Path| fusion_config::path::os_error(&e, &p.to_string_lossy());
    std::fs::create_dir_all(home).map_err(|e| os(e, home))?;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut f = options.open(&file).map_err(|e| os(e, &file))?;
    std::io::Write::write_all(&mut f, format!("{t}\n").as_bytes()).map_err(|e| os(e, &file))?;
    Ok(t)
}

/// `_running_version(host, port, token)`: the version of the pytts API answering there (None when none does).
fn running_version(host: &str, port: &str, tok: &str) -> Option<String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(3)))
        .build()
        .into();
    let mut answer = agent
        .get(&format!("http://{}:{port}/api/info", shown(host)))
        .header("Authorization", &format!("Bearer {tok}"))
        .header(fusion_config::brand::HEADER, "1")
        .header("X-Pytts", "1")
        .call()
        .ok()?;
    let body = answer.body_mut().read_to_string().ok()?;
    match pycompat::json_loads(&body).ok()? {
        Py::Dict(d) => match d.get_str("version") {
            Some(v) if v.truthy() => Some(v.to_str()).filter(|v| !v.is_empty()),
            _ => None,
        },
        _ => None,
    }
}

/// `webbrowser.open(url)`, quietly.
fn open(url: &str) {
    let opener = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let _ = Command::new(opener)
        .arg(url)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
}

/// One service run as `pytts api|ui ...` (this binary), restarted if it stops unexpectedly.
struct Service {
    name: &'static str,
    args: Vec<String>,
    env: Vec<(String, String)>,
    proc: Option<Child>,
    starts: Vec<Instant>,
}

impl Service {
    fn start(&mut self, counted: bool) -> Result<(), Fail> {
        let now = Instant::now();
        self.starts
            .retain(|t| now.duration_since(*t) < Duration::from_secs(60));
        if counted {
            self.starts.push(now);
        }
        let exe = std::env::current_exe()
            .map_err(|e| Fail::Error(fusion_config::path::os_error(&e, "pytts")))?;
        let mut command = Command::new(&exe);
        // the services by the name serve was started with (`pytts` through the old name's link)
        #[cfg(unix)]
        if let Some(name) = std::env::args_os().next() {
            std::os::unix::process::CommandExt::arg0(&mut command, name);
        }
        let child = command
            .arg(self.name)
            .args(&self.args)
            .env_clear()
            .envs(self.env.iter().map(|(k, v)| (k.as_str(), v.as_str())))
            .spawn()
            .map_err(|e| Fail::Error(fusion_config::path::os_error(&e, &exe.to_string_lossy())))?;
        self.proc = Some(child);
        Ok(())
    }

    /// None while it runs; otherwise restart it (or say why not).
    fn check(&mut self) -> Result<Option<String>, Fail> {
        let Some(proc) = self.proc.as_mut() else {
            return Ok(None);
        };
        let Ok(Some(status)) = proc.try_wait() else {
            return Ok(None);
        };
        #[cfg(unix)]
        let code = status.code().unwrap_or_else(|| {
            -std::os::unix::process::ExitStatusExt::signal(&status).unwrap_or(0)
        });
        #[cfg(not(unix))]
        let code = status.code().unwrap_or(1);
        let name = self.name;
        if code == ports::RESTART {
            C::say(&format!("{name} restarting"));
            self.start(false)?;
            return Ok(None);
        }
        if code == 0 {
            return Ok(Some(format!("Fusion {name} stopped")));
        }
        if code == ports::IN_USE {
            return Ok(Some(format!(
                "Fusion {name} couldn't start: its port is taken (above)"
            )));
        }
        if self.starts.len() >= 5 {
            return Ok(Some(format!(
                "Fusion {name} keeps stopping (exit {code}); giving up"
            )));
        }
        C::say(&format!("{name} stopped (exit {code}); starting it again"));
        self.start(true)?;
        Ok(None)
    }

    fn stop(&mut self) {
        if let Some(proc) = self.proc.as_mut()
            && matches!(proc.try_wait(), Ok(None))
        {
            ports::stop(proc.id(), Duration::from_secs(30));
        }
    }
}

/// `pytts serve`: both services, or one of them in this process (`Fail::Run`).
pub fn serve(ctx: &Ctx, argv: &[String], root: &str) -> Done {
    let p = serve_parser();
    let ns = C::parse(&p, argv, ctx)?;
    let cfg = C::settings(ctx, &ns, &[])?;
    let mut common: Vec<String> = Vec::new();
    for k in ["config", "db"] {
        if arg(&ns, k).truthy() {
            common.push(format!("--{k}"));
            common.push(text(&ns, k));
        }
    }
    let api_port = match arg(&ns, "api_port") {
        v if v.truthy() => v.clone(),
        _ => cfg.get("api_port").clone(),
    };
    let watch = arg(&ns, "watch").truthy();
    let new_token = arg(&ns, "new_token").truthy();
    if arg(&ns, "api_only").truthy() {
        let mut run = vec!["api".to_string()];
        run.extend(common);
        run.extend(["--port".to_string(), api_port.to_str()]);
        if watch {
            run.push("--watch".into());
        }
        if new_token {
            run.push("--new-token".into());
        }
        return Err(Fail::Run(run));
    }
    let api_host = cfg.get("api_host").to_str();
    let sock = socket_url(&cfg, &ctx.env)?;
    let api_url = if sock.is_empty() {
        format!("http://{}:{}", shown(&api_host), api_port.to_str())
    } else {
        sock
    };
    if arg(&ns, "ui_only").truthy() {
        let mut run = vec!["ui".to_string()];
        run.extend(common);
        if arg(&ns, "host").truthy() {
            run.extend(["--host".to_string(), text(&ns, "host")]);
        }
        if arg(&ns, "port").truthy() {
            run.extend(["--port".to_string(), arg(&ns, "port").to_str()]);
        }
        run.extend(["--api".to_string(), api_url]);
        return Err(Fail::Run(run));
    }
    let tok = token(&ctx.home(), new_token)?;
    let host = match arg(&ns, "host") {
        v if v.truthy() => v.to_str(),
        _ => cfg.get("web_host").to_str(),
    };
    let port = match arg(&ns, "port") {
        v if v.truthy() => v.clone(),
        _ => cfg.get("web_port").clone(),
    };
    let url = format!("http://{}:{}/?token={tok}", shown(&host), port.to_str());
    let port_of = |v: &Py, what: &str| -> Result<u16, Fail> {
        match v {
            Py::Int(n) => n.to_string().parse::<u16>().map_err(|_| {
                Fail::Error(PyError::new(
                    "OverflowError",
                    format!("{what}: bind(): port must be 0-65535."),
                ))
            }),
            other => Err(Fail::Error(PyError::new(
                "TypeError",
                format!(
                    "'{}' object cannot be interpreted as an integer",
                    other.type_name()
                ),
            ))),
        }
    };
    let (ap, wp) = (
        port_of(&api_port, "the API")?,
        port_of(&port, "the web app")?,
    );
    if !ports::free(&api_host, i64::from(ap))? {
        let h = ports::holder(ap);
        let running = match &h {
            Some(h) if matches!(h.pytts.as_str(), "api" | "serve") => {
                running_version(&api_host, &ap.to_string(), &tok)
            }
            _ => None,
        };
        if let Some(h) = &h {
            if running.as_deref() == Some(fusion_config::VERSION)
                && !ports::free(&host, i64::from(wp))?
                && ports::holder(wp).is_some_and(|u| u.pytts == "ui")
            {
                println!(
                    "Fusion {} is already running (pid {}): {url}",
                    fusion_config::VERSION,
                    h.pid
                );
                if arg(&ns, "open").truthy() {
                    open(&url);
                }
                return Ok(0);
            }
            if let Some(r) = running {
                return Err(Fail::System(format!(
                    "Fusion {r} is still running (pid {}: Fusion {}): stop it first - Ctrl-C where it runs, or kill {}; if \
                     it's the background service: fusion service uninstall",
                    h.pid, h.pytts, h.pid
                )));
            }
        }
    }
    ports::claim(&api_host, ap, "the API", "--api-port")?;
    ports::claim(&host, wp, "the web app", "--port")?;
    let mut env: Vec<(String, String)> = ctx
        .env
        .iter()
        .filter(|(k, _)| !matches!(*k, "PYTHONPATH" | "PYTTS_SUPERVISOR"))
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    let pythonpath = [Some(root), ctx.env.get("PYTHONPATH")]
        .into_iter()
        .flatten()
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join(":");
    env.push(("PYTHONPATH".into(), pythonpath));
    env.push(("PYTTS_SUPERVISOR".into(), std::process::id().to_string())); // the services stop if this does
    let mut api_args = common.clone();
    api_args.extend(["--port".to_string(), ap.to_string()]);
    if watch {
        api_args.push("--watch".into());
    }
    let mut ui_args = common;
    ui_args.extend([
        "--host".to_string(),
        host.clone(),
        "--port".into(),
        wp.to_string(),
        "--api".into(),
        api_url.clone(),
    ]);
    let mut services = [
        Service {
            name: "api",
            args: api_args,
            env: env.clone(),
            proc: None,
            starts: Vec::new(),
        },
        Service {
            name: "ui",
            args: ui_args,
            env,
            proc: None,
            starts: Vec::new(),
        },
    ];
    let stopping = Arc::new(AtomicBool::new(false));
    let flag = stopping.clone();
    ports::leave_with_parent(&ctx.env, move || flag.store(true, Ordering::SeqCst));
    let rt = C::runtime()?;
    let flag = stopping.clone();
    rt.spawn(async move {
        #[cfg(unix)]
        {
            use tokio::signal::unix::{SignalKind, signal};
            if let (Ok(mut int), Ok(mut term)) = (
                signal(SignalKind::interrupt()),
                signal(SignalKind::terminate()),
            ) {
                loop {
                    tokio::select! {
                        _ = int.recv() => {}
                        _ = term.recv() => {}
                    }
                    flag.store(true, Ordering::SeqCst);
                }
            }
        }
        #[cfg(not(unix))]
        {
            loop {
                let _ = tokio::signal::ctrl_c().await;
                flag.store(true, Ordering::SeqCst);
            }
        }
    });
    let outcome = (|| -> Result<(), Fail> {
        for s in services.iter_mut() {
            s.start(true)?;
        }
        let wide = matches!(host.as_str(), "0.0.0.0" | "::");
        println!(
            "Fusion {}: {url}{}",
            fusion_config::VERSION,
            if wide {
                " (also reachable from other machines)"
            } else {
                ""
            }
        );
        C::say(&format!(
            "two services: the web app on {host}:{wp}, the API on {}:{ap}{}{}. Ctrl-C stops both",
            shown(&api_host),
            if api_url.starts_with("http") {
                String::new()
            } else {
                format!(" and {}", &api_url[5..])
            },
            if watch { "; watching folders" } else { "" }
        ));
        if arg(&ns, "open").truthy() {
            open(&url);
        }
        while !stopping.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(500));
            for s in services.iter_mut() {
                if let Some(why) = s.check()? {
                    C::say(&why);
                    stopping.store(true, Ordering::SeqCst);
                    break;
                }
            }
        }
        Ok(())
    })();
    for s in services.iter_mut().rev() {
        s.stop();
    }
    rt.shutdown_background();
    outcome.map(|()| 0)
}
