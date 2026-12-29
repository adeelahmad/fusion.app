//! What every command shares (commands.py's `_parser`, `_settings`, `_out`, `_store`): the parser
//! with --db, --config and --json, the settings with the command's flags over them, the output
//! (JSON with --json), the catalogue, and how a command stops.

use std::sync::Arc;

use fusion_catalogue::Store;
use fusion_config::settings::{Paths, Settings};
use fusion_config::{Env, PyError};
use pycompat::argparse::{Exit, Kind, Namespace, Opts, Parser};
use pycompat::{Dict, Py};

/// How a command ends.
#[derive(Debug)]
pub enum Fail {
    /// Help, a version, or a parse error: already worded, with its status.
    Parse(Exit),
    /// `raise SystemExit(text)`: the text on stderr, status 1.
    System(String),
    /// An exception the command doesn't catch.
    Error(PyError),
    /// The binary itself runs this command line instead (`pytts serve --api-only` is `pytts api ...`).
    Run(Vec<String>),
}

impl From<PyError> for Fail {
    fn from(e: PyError) -> Fail {
        if e.kind == "SystemExit" {
            Fail::System(e.message)
        } else {
            Fail::Error(e)
        }
    }
}

pub type Done = Result<i32, Fail>;

/// The process: its environment, pytts's home, and argparse's width.
pub struct Ctx {
    pub env: Env,
    pub paths: Paths,
    pub width: usize,
    /// The log this command writes to (cli, watch...).
    pub role: String,
}

impl Ctx {
    pub fn from_process() -> Ctx {
        let env = Env::process();
        let paths = Paths::from_env(&env);
        let terminal = terminal_size::terminal_size_of(std::io::stdout())
            .map(|(w, _)| usize::from(w.0))
            .filter(|w| *w > 0);
        let width = pycompat::argparse::width_from(env.get("COLUMNS"), terminal);
        Ctx {
            env,
            paths,
            width,
            role: "cli".into(),
        }
    }

    pub fn home(&self) -> std::path::PathBuf {
        std::path::PathBuf::from(self.paths.home.to_string())
    }
}

/// The program's name in help and usage: as it was started (`fusion`, or `pytts` through the old
/// name's link: fusion_config::brand::invoked_as), then the command's (`fusion search`).
pub fn prog(cmd: &str) -> String {
    let me = fusion_config::brand::invoked_as();
    if cmd.is_empty() {
        me.to_string()
    } else {
        format!("{me} {cmd}")
    }
}

/// `_parser(cmd, help)`.
pub fn parser(cmd: &str, help: &str) -> Parser {
    let mut p = Parser::new(&prog(cmd)).description(help);
    p.add(
        &["--db"],
        Opts::new().help("catalogue (default ~/.config/pytts/pytts.db)"),
    );
    p.add(&["--config"], Opts::new());
    p.add(
        &["--json"],
        Opts::new().kind(Kind::StoreTrue).help("JSON on stdout"),
    );
    p
}

pub fn parse(p: &Parser, argv: &[String], ctx: &Ctx) -> Result<Namespace, Fail> {
    p.parse_args(argv, ctx.width).map_err(Fail::Parse)
}

pub fn arg<'a>(ns: &'a Namespace, k: &str) -> &'a Py {
    ns.get(k).unwrap_or(&Py::None)
}

pub fn text(ns: &Namespace, k: &str) -> String {
    match arg(ns, k) {
        Py::None => String::new(),
        v => v.to_str(),
    }
}

/// `_settings(args, **flags)`: the settings with --db and the command's flags over them.
pub fn settings(ctx: &Ctx, ns: &Namespace, flags: &[(&str, Py)]) -> Result<Settings, Fail> {
    let mut d = Dict::new();
    d.insert(Py::Str("db".into()), arg(ns, "db").clone());
    for (k, v) in flags {
        d.insert(Py::Str((*k).to_string()), v.clone());
    }
    let config = match arg(ns, "config") {
        Py::Str(c) => Some(c.clone()),
        _ => None,
    };
    let (cfg, _) =
        fusion_config::settings::load(&Py::Dict(d), config.as_deref(), &ctx.paths, &ctx.env)?;
    apply_logs(ctx, &cfg);
    Ok(cfg)
}

/// `logs.apply(cfg)`: the log level and folder the settings say.
pub fn apply_logs(ctx: &Ctx, cfg: &Settings) {
    let level = fusion_reads::logs::wanted_level(
        &ctx.env,
        &fusion_reads::py::str_or_empty(cfg.get("log_level")),
    );
    let dir = fusion_reads::logs::folder_for(
        &fusion_reads::py::str_or_empty(cfg.get("log_dir")),
        &ctx.paths.home.to_string(),
        &ctx.env,
    );
    fusion_reads::logs::setup(&ctx.role, &dir, level);
    crash_log(ctx, &dir);
}

/// `logs._crash_log`: crash.log gets this process's line, and a panic's story goes there.
fn crash_log(ctx: &Ctx, dir: &std::path::Path) {
    static OPENED: std::sync::Mutex<Option<std::path::PathBuf>> = std::sync::Mutex::new(None);
    let mut opened = OPENED.lock().unwrap_or_else(|e| e.into_inner());
    if opened.as_deref() == Some(dir) || std::fs::create_dir_all(dir).is_err() {
        return;
    }
    let path = dir.join("crash.log");
    let line = format!(
        "\n--- {} Fusion {} pid {} ---\n",
        pycompat::datetime::local_strftime("%Y-%m-%d %H:%M:%S", fusion_catalogue::clock::time()),
        ctx.role,
        std::process::id()
    );
    use std::io::Write as _;
    fusion_reads::logs::to_write_on(&path);
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        let _ = f.write_all(line.as_bytes());
        let to = path.clone();
        let before = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            fusion_reads::logs::to_write_on(&to);
            if let Ok(mut f) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&to)
            {
                let _ = writeln!(f, "{info}");
            }
            before(info);
        }));
        *opened = Some(dir.to_path_buf());
    }
}

/// `json.dumps(data, ensure_ascii=False, indent=1, default=str)`.
pub fn dumps(data: &Py) -> String {
    let o = pycompat::JsonOpts {
        ensure_ascii: false,
        indent: Some(1),
        separators: None,
        sort_keys: false,
    };
    pycompat::json_dumps_opts(data, &o).unwrap_or_default()
}

/// `_out(args, data, text)`.
pub fn out(ns: &Namespace, data: &Py, text: &str) {
    if arg(ns, "json").truthy() {
        println!("{}", dumps(data));
    } else if !text.is_empty() {
        println!("{text}");
    }
}

/// `print(f"pytts: {m}", file=sys.stderr)`.
pub fn say(m: &str) {
    eprintln!("fusion: {m}");
}

/// `_store(cfg, must_exist)`.
pub fn open_store(cfg: &Settings, must_exist: bool) -> Result<Arc<Store>, Fail> {
    let db = fusion_reads::py::str_or_empty(cfg.get("db"));
    if db.is_empty() {
        return Err(Fail::System("no database configured (db: off)".into()));
    }
    if must_exist && !std::path::Path::new(&db).is_file() {
        return Err(Fail::System(format!(
            "no catalogue yet at {db}: run Fusion on some recordings first"
        )));
    }
    Ok(Arc::new(Store::new(&db)?.open()?))
}

pub fn d(pairs: Vec<(&str, Py)>) -> Dict {
    let mut out = Dict::new();
    for (k, v) in pairs {
        out.insert(Py::Str(k.to_string()), v);
    }
    out
}

pub fn s(t: impl Into<String>) -> Py {
    Py::Str(t.into())
}

pub fn int(i: i64) -> Py {
    Py::Int(i.into())
}

pub fn get<'a>(m: &'a Dict, k: &str) -> &'a Py {
    m.get_str(k).unwrap_or(&Py::None)
}

/// A tokio runtime for the commands that need one.
pub fn runtime() -> Result<tokio::runtime::Runtime, Fail> {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| Fail::Error(PyError::new("RuntimeError", e.to_string())))
}
