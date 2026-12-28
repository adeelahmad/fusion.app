//! pytts/settings.py: the settings from every layer (defaults < config.yml < --config FILE (or
//! PYTTS_CONFIG / WFT_CONFIG) < secrets.yml < PYTTS_<KEY> / WFT__BATCH__<KEY> < flags), checked and
//! worked out (`finalize`), the settings page's description, and the writes the web UI makes
//! (config.yml in place, secrets.yml). Values stay Python values, as the original's do.

use std::sync::LazyLock;
use std::time::{Duration, Instant};

use pycompat::{DumpOptions, Py, safe_dump, safe_load, str_repr};
use serde_json::{Map, Value};

use crate::filters;
use crate::path::{PurePath, expanduser, is_dir, is_file, read_text, splitlines, which};
use crate::py::{self, or, s};
use crate::table::{Kind, TABLE};
use crate::{Env, PyError, Result, brand};

/// Where pytts keeps its files, as the original works them out when it starts.
#[derive(Debug, Clone)]
pub struct Paths {
    pub home: PurePath,
    pub root: PurePath,
}

impl Paths {
    /// The home by [`brand::home`]'s rule (FUSION_HOME, else PYTTS_HOME, else ~/.config/fusion or
    /// ~/.config/pytts, whichever is there) and PYTTS_ROOT (default: the checkout this program runs
    /// from, or the nearest folder above it with runs/ or whisper.cpp/; the home when it isn't
    /// running from a checkout).
    pub fn from_env(env: &Env) -> Paths {
        let home = brand::home(env);
        let root = match env.non_empty("PYTTS_ROOT") {
            Some(r) => PurePath::new(r)
                .expanduser(env)
                .unwrap_or_else(|_| PurePath::new(r)),
            None => find_root().unwrap_or_else(|| home.clone()),
        };
        Paths { home, root }
    }

    pub fn config_file(&self) -> PurePath {
        self.home.join("config.yml")
    }

    pub fn secrets_file(&self) -> PurePath {
        self.home.join("secrets.yml")
    }

    pub fn default_db(&self) -> PurePath {
        self.home.join("pytts.db")
    }
}

/// The checkout (the folder with pyproject.toml above the program), or a folder up to three above it
/// with runs/ or whisper.cpp/ in it.
fn find_root() -> Option<PurePath> {
    let exe = std::env::current_exe().ok()?;
    let start = exe
        .ancestors()
        .skip(1)
        .find(|d| d.join("pyproject.toml").is_file() && d.join("pytts").is_dir())?;
    let found = start
        .ancestors()
        .take(4)
        .find(|d| d.join("runs").is_dir() || d.join("whisper.cpp").is_dir())
        .unwrap_or(start);
    Some(PurePath::new(&found.to_string_lossy()))
}

/// The process's paths, worked out once.
pub static PATHS: LazyLock<Paths> = LazyLock::new(|| Paths::from_env(&Env::process()));

/// One `Settings` object: every field's value, in the fields' order.
#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    values: Vec<Py>,
    /// What only this run was asked for, by names that aren't settings (`fill_gaps`): read like the rest, never
    /// saved or shown.
    run: Vec<(String, Py)>,
}

const NONE: Py = Py::None;

/// `default_of(name)`: KeyError for a name that isn't a setting.
pub fn default_of(name: &str, paths: &Paths) -> Result<Py> {
    let field = TABLE
        .field(name)
        .ok_or_else(|| PyError::new("KeyError", str_repr(name)))?;
    Ok(field
        .default
        .clone()
        .unwrap_or_else(|| s(&paths.default_db().to_string())))
}

impl Settings {
    pub fn defaults(paths: &Paths) -> Settings {
        let values = TABLE
            .fields
            .iter()
            .map(|f| {
                f.default
                    .clone()
                    .unwrap_or_else(|| s(&paths.default_db().to_string()))
            })
            .collect();
        Settings {
            values,
            run: Vec::new(),
        }
    }

    /// `Settings(**kwargs)`.
    pub fn from_kwargs(kwargs: &Py, paths: &Paths) -> Result<Settings> {
        let Py::Dict(d) = kwargs else {
            return Err(PyError::new(
                "TypeError",
                format!(
                    "pytts.settings.Settings() argument after ** must be a mapping, not {}",
                    kwargs.type_name()
                ),
            ));
        };
        let mut out = Settings::defaults(paths);
        for (k, v) in d.iter() {
            let Some(name) = k.str_value() else {
                return Err(PyError::new("TypeError", "keywords must be strings"));
            };
            let Some(i) = TABLE.position(name) else {
                return Err(PyError::new(
                    "TypeError",
                    format!(
                        "Settings.__init__() got an unexpected keyword argument {}",
                        str_repr(name)
                    ),
                ));
            };
            out.values[i] = v.clone();
        }
        Ok(out)
    }

    pub fn get(&self, name: &str) -> &Py {
        match TABLE.position(name) {
            Some(i) => &self.values[i],
            None => self
                .run
                .iter()
                .find(|(n, _)| n == name)
                .map_or(&NONE, |(_, v)| v),
        }
    }

    /// Sets a setting, or, for a name that isn't one, what this run was asked for: never dropped silently.
    pub fn set(&mut self, name: &str, value: Py) {
        if let Some(i) = TABLE.position(name) {
            self.values[i] = value;
        } else if let Some(x) = self.run.iter_mut().find(|(n, _)| n == name) {
            x.1 = value;
        } else {
            self.run.push((name.to_string(), value));
        }
    }

    /// `dataclasses.asdict(s)`.
    pub fn to_dict(&self) -> pycompat::Dict {
        let mut d = pycompat::Dict::new();
        for (f, v) in TABLE.fields.iter().zip(&self.values) {
            d.insert(s(&f.name), v.clone());
        }
        d
    }

    /// `as_dict(s)`: the fields with the secrets masked.
    pub fn as_dict(&self) -> pycompat::Dict {
        let mut d = self.to_dict();
        for k in &TABLE.secret_fields {
            if d.get_str(k).is_some_and(Py::truthy) {
                d.insert(s(k), s("***"));
            }
        }
        d
    }
}

fn exit(message: String) -> PyError {
    PyError::exit(message)
}

/// `_coerce(name, value)`: a value as its setting's type.
pub fn coerce(name: &str, value: &Py) -> Result<Py> {
    let field = TABLE
        .field(name)
        .ok_or_else(|| PyError::new("KeyError", str_repr(name)))?;
    let words = |v: &str| {
        v.split(',')
            .map(pycompat::strip)
            .filter(|w| !w.is_empty())
            .map(s)
            .collect()
    };
    match field.kind {
        Kind::Bool => Ok(match value {
            Py::Bool(b) => Py::Bool(*b),
            v => Py::Bool(matches!(
                pycompat::lower(pycompat::strip(&v.to_str())).as_str(),
                "1" | "true" | "yes" | "on" | "y"
            )),
        }),
        Kind::Int => py::int(value),
        Kind::Float => py::float(value),
        Kind::List => Ok(match value {
            Py::List(items) | Py::Tuple(items) => Py::List(
                items
                    .iter()
                    .map(|x| pycompat::strip(&x.to_str()).to_string())
                    .filter(|x| !x.is_empty())
                    .map(Py::Str)
                    .collect(),
            ),
            v => Py::List(words(&v.to_str())),
        }),
        Kind::Items => {
            let mut v = value.clone();
            if let Py::Str(text) = value {
                v = if pycompat::strip(text).is_empty() {
                    Py::List(Vec::new())
                } else {
                    match safe_load(text, "<unicode string>") {
                        Ok(doc) => doc,
                        Err(e)
                            if e.kind == pycompat::YamlErrorKind::Value
                                || e.kind == pycompat::YamlErrorKind::Key =>
                        {
                            return Err(e.into());
                        }
                        Err(e) => {
                            return Err(PyError::new(
                                "ValueError",
                                format!("{name}: not a list ({e})"),
                            ));
                        }
                    }
                };
            }
            match v {
                Py::None => Ok(Py::List(Vec::new())),
                Py::List(items) | Py::Tuple(items) => Ok(Py::List(items)),
                _ => Err(PyError::new(
                    "ValueError",
                    format!("{name}: expected a list"),
                )),
            }
        }
        Kind::Text => Ok(match value {
            Py::Bool(true) => s(if name == "enhance" || name == "diarize" {
                "auto"
            } else {
                "on"
            }),
            Py::Bool(false) => s("off"),
            Py::None => s(""),
            v => Py::Str(v.to_str()),
        }),
    }
}

/// `_yaml(path)`: a settings file's mapping (top level, or under `pytts:` / `batch:`).
pub fn read_yaml(path: &str) -> Result<pycompat::Dict> {
    let text = read_text(path)?;
    let doc = safe_load(&text, path)?;
    let doc = if doc.truthy() {
        doc
    } else {
        Py::Dict(pycompat::Dict::new())
    };
    let Py::Dict(doc) = doc else {
        return Err(exit(format!("{path}: expected a mapping of settings")));
    };
    for section in ["pytts", "batch"] {
        if let Some(Py::Dict(inner)) = doc.get_str(section) {
            return Ok(inner.clone());
        }
    }
    Ok(doc)
}

/// The setting a `PYTTS_<KEY>` / `WFT__BATCH__<KEY>` variable sets.
fn env_field(key: &str) -> Option<String> {
    ["WFT__BATCH__", "PYTTS_"].iter().find_map(|prefix| {
        let name = pycompat::lower(key.strip_prefix(prefix)?);
        TABLE.field(&name).is_some().then_some(name)
    })
}

/// `--config FILE`, else PYTTS_CONFIG, else WFT_CONFIG.
fn explicit_config<'a>(config: Option<&'a str>, env: &'a Env) -> Option<&'a str> {
    config
        .filter(|c| !c.is_empty())
        .or_else(|| env.non_empty("PYTTS_CONFIG"))
        .or_else(|| env.non_empty("WFT_CONFIG"))
}

/// secrets.yml's name in the home (vault.rs keeps it in the OS's secret store when the home uses one).
const SECRETS: &str = "secrets.yml";

/// secrets.yml's text: on disk, or in the OS's secret store (None when it's in neither or doesn't read).
fn secrets_text(paths: &Paths) -> Option<String> {
    let home = std::path::PathBuf::from(paths.home.to_string());
    crate::vault::read(&home, SECRETS)
        .ok()
        .flatten()
        .and_then(|b| String::from_utf8(b).ok())
}

/// `read_secrets()`: secrets.yml's secret settings that are set (nothing when it doesn't read).
pub fn read_secrets(paths: &Paths) -> pycompat::Dict {
    let file = paths.secrets_file().to_string();
    let mut out = pycompat::Dict::new();
    let Some(text) = secrets_text(paths) else {
        return out;
    };
    let Ok(Py::Dict(doc)) = safe_load(&text, &file).map_err(PyError::from) else {
        return out;
    };
    for (k, v) in doc.iter() {
        if k.str_value().is_some_and(|k| TABLE.is_secret(k)) && v.truthy() {
            out.insert(k.clone(), v.clone());
        }
    }
    out
}

/// `load(flags, config)`: the settings from every layer, worked out, and notes about keys ignored.
pub fn load(
    flags: &Py,
    config: Option<&str>,
    paths: &Paths,
    env: &Env,
) -> Result<(Settings, Vec<String>)> {
    let mut data = pycompat::Dict::new();
    let mut notes = Vec::new();
    let mut layers = Vec::new();
    let config_file = paths.config_file();
    if is_file(&config_file.to_string()) {
        layers.push(config_file);
    }
    if let Some(explicit) = explicit_config(config, env) {
        let p = PurePath::new(explicit).expanduser(env)?;
        if !is_file(&p.to_string()) {
            return Err(exit(format!("config file not found: {p}")));
        }
        layers.push(p);
    }
    // the settings kept in the plist or the registry (prefs.rs), in config.yml's place when it isn't on disk
    if let Some(native) = crate::prefs::read(paths) {
        for (k, v) in native?.iter() {
            data.insert(k.clone(), v.clone());
        }
    }
    for path in &layers {
        for (k, v) in read_yaml(&path.to_string())?.iter() {
            if k.str_value().is_some_and(|k| TABLE.field(k).is_some()) {
                data.insert(k.clone(), v.clone());
            } else {
                notes.push(format!(
                    "{}: unknown setting {} ignored",
                    path.name(),
                    k.repr()
                ));
            }
        }
    }
    for (k, v) in read_secrets(paths).iter() {
        data.insert(k.clone(), v.clone());
    }
    for (key, value) in env.iter() {
        if let Some(name) = env_field(key) {
            data.insert(s(&name), s(value));
        }
    }
    let Py::Dict(flags) = flags else {
        return Err(py::attribute_error(flags, "items"));
    };
    for (k, v) in flags.iter() {
        if !matches!(v, Py::None) && k.str_value().is_some_and(|k| TABLE.field(k).is_some()) {
            data.insert(k.clone(), v.clone());
        }
    }
    let mut coerced = pycompat::Dict::new();
    for (k, v) in data.iter() {
        let name = k.str_value().unwrap_or_default();
        match coerce(name, v) {
            Ok(c) => coerced.insert(k.clone(), c),
            Err(e) if e.is(&["TypeError", "ValueError"]) => {
                return Err(exit(format!("bad setting: {e}")));
            }
            Err(e) => return Err(e),
        }
    }
    let s = Settings::from_kwargs(&Py::Dict(coerced), paths)?;
    Ok((finalize(s, paths, env)?, notes))
}

/// `resolve_path(p, root)`: `p` with `~` expanded, under `root` unless it is absolute ("" for "").
pub fn resolve_path(p: &Py, root: &PurePath, env: &Env) -> Result<String> {
    if !p.truthy() {
        return Ok(String::new());
    }
    let path = PurePath::new(&expanduser(py::fspath(p)?, env));
    Ok(if path.is_absolute() {
        path.to_string()
    } else {
        root.join(&path.to_string()).to_string()
    })
}

/// `built_whisper(checkout)`: whisper-cli in a whisper.cpp build (Ninja/Make, or Visual Studio's).
pub fn built_whisper(checkout: &PurePath) -> Option<String> {
    TABLE
        .whisper_built
        .iter()
        .map(|rel| checkout.join(rel).to_string())
        .find(|p| is_file(p))
}

/// `find_whisper(setting, root)`: the setting (under root), else one pytts built, else on PATH.
pub fn find_whisper(setting: &Py, root: &PurePath, paths: &Paths, env: &Env) -> Result<String> {
    let first = resolve_path(setting, root, env)?;
    if !first.is_empty() && is_file(&first) {
        return Ok(first);
    }
    let exe = format!("{first}.exe");
    if !first.is_empty() && is_file(&exe) {
        return Ok(exe);
    }
    let candidates = [
        built_whisper(&paths.home.join("whisper.cpp")),
        which("whisper-cli", env),
        which("whisper-cpp", env),
    ];
    Ok(candidates
        .into_iter()
        .flatten()
        .find(|c| is_file(c))
        .unwrap_or(first))
}

/// `detect_device()`: cuda when an NVIDIA GPU answers, mps on Apple Silicon, else cpu.
pub fn detect_device(env: &Env) -> String {
    if let Some(smi) = which("nvidia-smi", env) {
        let started = std::process::Command::new(&smi)
            .arg("-L")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
        if let Ok(mut child) = started {
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                match child.try_wait() {
                    Ok(Some(status)) if status.success() => return "cuda".into(),
                    Ok(Some(_)) | Err(_) => break,
                    Ok(None) if Instant::now() >= deadline => {
                        let _ = child.kill();
                        let _ = child.wait();
                        break;
                    }
                    Ok(None) => std::thread::sleep(Duration::from_millis(20)),
                }
            }
        }
    }
    if cfg!(target_os = "macos") && std::env::consts::ARCH == "aarch64" {
        "mps".into()
    } else {
        "cpu".into()
    }
}

/// `os.cpu_count()`: sysconf(_SC_NPROCESSORS_ONLN) on Linux (the CPUs online, whatever this process may
/// use); elsewhere the standard library's count, which on macOS is that same sysconf call.
pub fn cpu_count() -> Option<u64> {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        use nix::unistd::{SysconfVar, sysconf};
        sysconf(SysconfVar::_NPROCESSORS_ONLN)
            .ok()
            .flatten()
            .and_then(|n| u64::try_from(n).ok())
            .filter(|&n| n > 0)
    }
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    {
        std::thread::available_parallelism()
            .ok()
            .map(|n| n.get() as u64)
    }
}

fn one_of(value: &str, choices: &[String]) -> bool {
    choices.iter().any(|c| c == value)
}

fn str_list(items: &[String]) -> Py {
    Py::List(items.iter().map(|x| s(x)).collect())
}

/// `finalize(s)`: the settings checked (SystemExit on one that can't be used) and worked out.
pub fn finalize(mut st: Settings, paths: &Paths, env: &Env) -> Result<Settings> {
    let get = |st: &Settings, name: &str| st.get(name).clone();
    let root = if st.get("root").truthy() {
        let r = st.get("root");
        let text = r.str_value().ok_or_else(|| {
            PyError::new(
                "TypeError",
                format!(
                    "argument should be a str or an os.PathLike object where __fspath__ returns a str, not {}",
                    str_repr(r.type_name())
                ),
            )
        })?;
        PurePath::new(text).expanduser(env)?
    } else {
        paths.root.clone()
    };
    let one = Py::Int(1.into());
    let workers = py::max(one.clone(), st.get("workers"))?;
    let cpu_workers = py::max(one.clone(), or(st.get("cpu_workers"), &workers))?;
    let existing = if st.get("overwrite").truthy() {
        "overwrite".into()
    } else {
        py::lower(or(st.get("existing"), &s("skip")))?
    };
    if !one_of(&existing, &TABLE.existing) {
        return Err(exit(format!(
            "existing must be one of {}",
            TABLE.existing.join(", ")
        )));
    }
    let same = pycompat::lower(&py::strip(or(st.get("same_recording"), &s("reuse")))?);
    if !one_of(&same, &TABLE.same_recording) {
        return Err(exit(format!(
            "same_recording must be one of {}",
            TABLE.same_recording.join(", ")
        )));
    }
    let engine = pycompat::lower(&py::strip(or(st.get("search_engine"), &s("auto")))?);
    if !matches!(engine.as_str(), "auto" | "sonic" | "sqlite") {
        return Err(exit("search_engine must be auto, sonic or sqlite".into()));
    }
    let diarize = py::lower(or(st.get("diarize"), &s("off")))?;
    if !one_of(&diarize, &TABLE.diarize) {
        return Err(exit(format!(
            "diarize must be one of {}",
            TABLE.diarize.join(", ")
        )));
    }
    let device = py::lower(or(st.get("device"), &s("auto")))?;
    if !one_of(&device, &TABLE.devices) {
        return Err(exit(format!(
            "device must be one of {}",
            TABLE.devices.join(", ")
        )));
    }
    let mut outputs = Vec::new();
    for o in py::iterate(st.get("outputs"))? {
        if o.truthy() {
            outputs.push(py::lower(&o)?);
        }
    }
    let mut bad: Vec<String> = outputs
        .iter()
        .filter(|o| !one_of(o, &TABLE.output_kinds))
        .cloned()
        .collect();
    bad.sort();
    bad.dedup();
    if !bad.is_empty() {
        return Err(exit(format!(
            "unknown outputs {}; choose from {}",
            str_list(&bad).repr(),
            TABLE.output_kinds.join(", ")
        )));
    }
    let mut presets = Vec::new();
    for x in py::iterate(or(st.get("watch_ignore_presets"), &Py::List(Vec::new())))? {
        let text = pycompat::strip(&x.to_str()).to_string();
        if !text.is_empty() {
            presets.push(pycompat::lower(&text));
        }
    }
    let mut bad: Vec<String> = presets
        .iter()
        .filter(|p| !one_of(p, &TABLE.watch_presets))
        .cloned()
        .collect();
    bad.sort();
    bad.dedup();
    if !bad.is_empty() {
        return Err(exit(format!(
            "unknown watch_ignore_presets {}; choose from {}",
            str_list(&bad).repr(),
            TABLE.watch_presets.join(", ")
        )));
    }
    st.set("watch_ignore_presets", str_list(&presets));
    let db_value = get(&st, "db");
    let db = if matches!(
        pycompat::lower(&py::strip(&db_value)?).as_str(),
        "" | "off" | "none" | "false" | "0"
    ) {
        String::new()
    } else {
        expanduser(py::text(&db_value, "strip")?, env)
    };
    let date_field = pycompat::lower(&py::strip(or(st.get("date_field"), &s("created")))?);
    st.set("date_field", s(&date_field));
    if !one_of(&date_field, &TABLE.date_fields) {
        return Err(exit(format!(
            "date_field must be one of {}",
            TABLE.date_fields.join(", ")
        )));
    }
    filters::check(|name| get(&st, name)).map_err(|e| {
        if e.kind == "ValueError" {
            exit(e.message)
        } else {
            e
        }
    })?;
    let denoiser = pycompat::lower(&py::strip(or(st.get("denoiser"), &s("gtcrn")))?);
    let denoiser = match denoiser.as_str() {
        "isolator" | "voice-isolator" | "inworld" => "isolate".to_string(),
        "denoise" => "gtcrn".to_string(),
        _ => denoiser,
    };
    if !one_of(&denoiser, &TABLE.denoisers) {
        return Err(exit(format!(
            "denoiser must be one of {}",
            TABLE.denoisers.join(", ")
        )));
    }
    py::strip(or(st.get("ffmpeg_path"), &s("")))?; // tools.configure(ffmpeg=...)
    let translate_workers = py::max(one.clone(), or(st.get("translate_workers"), &cpu_workers))?;
    let threads = if st.get("threads").truthy() {
        get(&st, "threads")
    } else {
        let cpus = Py::Int(cpu_count().unwrap_or(4).into());
        py::max(
            one,
            &py::min(Py::Int(8.into()), &py::floordiv(&cpus, &workers)?)?,
        )?
    };
    let model = get(&st, "model");
    let model = if py::text(&model, "startswith")?.starts_with("hf:") {
        model
    } else {
        let alias = TABLE
            .model_aliases
            .iter()
            .find(|(k, _)| Some(k.as_str()) == model.str_value());
        s(&resolve_path(
            &alias.map_or(model.clone(), |(_, v)| s(v)),
            &root,
            env,
        )?)
    };
    let whisper_bin = find_whisper(st.get("whisper_bin"), &root, paths, env)?;
    let translator_dir = resolve_path(st.get("translator_dir"), &root, env)?;
    let mut audiosep_dir = resolve_path(st.get("audiosep_dir"), &root, env)?;
    if audiosep_dir.is_empty() {
        let own = paths.home.join("audiosep").to_string();
        if is_dir(&own) {
            audiosep_dir = own;
        }
    }
    let voice_model = resolve_path(st.get("voice_model"), &root, env)?;
    let whisper_args = py::strip(or(st.get("whisper_args"), &s("")))?;
    let device = if device == "auto" {
        detect_device(env)
    } else {
        device
    };
    let mut outs = vec!["txt".to_string()];
    for o in outputs {
        if o != "txt" && !outs[1..].contains(&o) {
            outs.push(o);
        }
    }
    let mut extensions = Vec::new();
    for e in py::iterate(st.get("extensions"))? {
        let stripped = py::strip(&e)?;
        if !stripped.is_empty() {
            extensions.push(pycompat::lower(stripped.trim_start_matches('.')));
        }
    }
    let report = get(&st, "report");
    let report = if report.truthy() {
        expanduser(py::fspath(&report)?, env)
    } else {
        String::new()
    };
    let enhance = py::strip(or(st.get("enhance"), &s("off")))?;
    for (name, value) in [
        ("root", s(&root.to_string())),
        ("workers", workers),
        ("cpu_workers", cpu_workers),
        ("translate_workers", translate_workers),
        ("threads", threads),
        ("model", model),
        ("whisper_bin", s(&whisper_bin)),
        ("translator_dir", s(&translator_dir)),
        ("audiosep_dir", s(&audiosep_dir)),
        ("voice_model", s(&voice_model)),
        ("whisper_args", s(&whisper_args)),
        ("overwrite", Py::Bool(existing == "overwrite")),
        ("existing", s(&existing)),
        ("same_recording", s(&same)),
        ("search_engine", s(&engine)),
        ("diarize", s(&diarize)),
        ("device", s(&device)),
        ("outputs", str_list(&outs)),
        ("extensions", str_list(&extensions)),
        ("db", s(&db)),
        ("report", s(&report)),
        ("enhance", s(&enhance)),
        ("denoiser", s(&denoiser)),
    ] {
        st.set(name, value);
    }
    Ok(st)
}

/// One write of secrets.yml at a time in this program (each reads it, changes it and writes it whole).
static SECRETS_WRITE: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// secrets.yml's mapping with every key in it: the settings' secrets (ai_api_key) and those other parts of
/// pytts keep beside them (the MCP server's tokens). Empty when there's no file; an error when it's there
/// but doesn't read or isn't a mapping, so that nothing writes over it.
pub fn secrets_doc(paths: &Paths) -> Result<pycompat::Dict> {
    let file = paths.secrets_file().to_string();
    let home = std::path::PathBuf::from(paths.home.to_string());
    let text = match crate::vault::read(&home, SECRETS) {
        Ok(None) => return Ok(pycompat::Dict::new()),
        Ok(Some(b)) => String::from_utf8(b)
            .map_err(|_| PyError::new("UnicodeDecodeError", format!("{file} isn't UTF-8")))?,
        Err(e) => return Err(crate::path::os_error(&e, &file)),
    };
    match safe_load(&text, &file).map_err(PyError::from)? {
        Py::Dict(doc) => Ok(doc),
        Py::None => Ok(pycompat::Dict::new()),
        other => Err(PyError::new(
            "ValueError",
            format!("{file} isn't a mapping ({})", other.type_name()),
        )),
    }
}

/// `write_secret(name, value)`: secrets.yml with it set (or removed when empty), readable by you only.
/// What other parts of pytts keep there (the MCP server's tokens, which aren't settings) stays as it
/// is: Python's write_secret predates them and kept the settings' secrets alone.
pub fn write_secret(name: &str, value: &str, paths: &Paths) -> Result<()> {
    if !TABLE.is_secret(name) {
        return Err(PyError::new("KeyError", str_repr(name)));
    }
    let _one = SECRETS_WRITE.lock().unwrap_or_else(|e| e.into_inner());
    let mut doc = read_secrets(paths);
    if let Ok(all) = secrets_doc(paths) {
        for (k, v) in all.iter() {
            if !k.str_value().is_some_and(|k| TABLE.is_secret(k)) {
                doc.insert(k.clone(), v.clone());
            }
        }
    }
    if value.is_empty() {
        doc.remove_str(name);
    } else {
        doc.insert(s(name), s(value));
    }
    save_secrets(doc, paths)
}

/// Secrets that aren't settings, kept in secrets.yml beside them (the MCP server's tokens): each set, or
/// removed when its value is empty; the rest of the file stays. A file that's there but doesn't read is
/// left as it is (an error). The settings' own secrets are `write_secret`'s (KeyError here).
pub fn write_other_secrets(values: &[(&str, &str)], paths: &Paths) -> Result<()> {
    if let Some((name, _)) = values
        .iter()
        .find(|(n, _)| n.is_empty() || TABLE.is_secret(n))
    {
        return Err(PyError::new("KeyError", str_repr(name)));
    }
    let _one = SECRETS_WRITE.lock().unwrap_or_else(|e| e.into_inner());
    let mut doc = secrets_doc(paths)?;
    for (name, value) in values {
        if value.is_empty() {
            doc.remove_str(name);
        } else {
            doc.insert(s(name), s(value));
        }
    }
    save_secrets(doc, paths)
}

/// secrets.yml written whole (a temporary file renamed over it), readable by you only.
fn save_secrets(doc: pycompat::Dict, paths: &Paths) -> Result<()> {
    let home = paths.home.to_string();
    std::fs::create_dir_all(&home).map_err(|e| crate::path::os_error(&e, &home))?;
    let tmp = paths.home.join("secrets.tmp").to_string();
    let target = paths.secrets_file().to_string();
    let text = safe_dump(&Py::Dict(doc), DumpOptions::default());
    // kept in the OS's secret store when the home uses it (vault.rs), else the file as always
    if crate::vault::write(std::path::Path::new(&home), SECRETS, text.as_bytes())
        .map_err(|e| crate::path::os_error(&e, &target))?
    {
        return Ok(());
    }
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let written = options
        .open(&tmp)
        .and_then(|mut f| std::io::Write::write_all(&mut f, text.as_bytes()));
    written.map_err(|e| crate::path::os_error(&e, &tmp))?;
    std::fs::rename(&tmp, &target).map_err(|e| crate::path::os_error(&e, &tmp))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o600))
            .map_err(|e| crate::path::os_error(&e, &target))?;
    }
    Ok(())
}

/// `_comment(code)`: the comment ending a line: a `#` outside quotes, at the start or after a space.
pub fn comment(code: &str) -> String {
    let chars: Vec<char> = code.chars().collect();
    let mut quote = None;
    for (i, &ch) in chars.iter().enumerate() {
        match quote {
            Some(q) => {
                if ch == q {
                    quote = None;
                }
            }
            None if ch == '\'' || ch == '"' => quote = Some(ch),
            None if ch == '#' && (i == 0 || chars[i - 1] == ' ' || chars[i - 1] == '\t') => {
                return pycompat::strip(&chars[i + 1..].iter().collect::<String>()).to_string();
            }
            None => {}
        }
    }
    String::new()
}

/// `set_config_values(values)`: top-level keys changed in config.yml in place (comments and other keys
/// stay; a new key goes at the end). Returns the file written.
pub fn set_config_values(values: &Py, paths: &Paths) -> Result<PurePath> {
    let keys = py::iterate(values)?;
    let mut bad = Vec::new();
    for k in &keys {
        py::hashable(k)?;
        if k.str_value()
            .is_none_or(|k| TABLE.field(k).is_none() || TABLE.is_secret(k))
        {
            bad.push(k.clone());
        }
    }
    if !bad.is_empty() {
        if let Some((i, k)) = bad
            .iter()
            .enumerate()
            .find(|(_, k)| k.str_value().is_none())
        {
            return Err(PyError::new(
                "TypeError",
                format!(
                    "sequence item {i}: expected str instance, {} found",
                    k.type_name()
                ),
            ));
        }
        let names: Vec<String> = bad.iter().map(Py::to_str).collect();
        return Err(PyError::new("KeyError", str_repr(&names.join(", "))));
    }
    let Py::Dict(values) = values else {
        return Err(py::attribute_error(values, "items"));
    };
    for (k, v) in values.iter() {
        coerce(k.str_value().unwrap_or_default(), v)?;
    }
    // kept in the plist or the registry when the home keeps its settings there (prefs.rs)
    if let Some(native) = crate::prefs::read(paths) {
        let mut all = native?;
        for (k, v) in values.iter() {
            all.insert(k.clone(), v.clone());
        }
        crate::prefs::write(paths, &all)?;
        return Ok(PurePath::new(&crate::prefs::location()));
    }
    let file = paths.config_file().to_string();
    let text = if is_file(&file) {
        read_text(&file)?
    } else {
        String::new()
    };
    let mut lines: Vec<String> = splitlines(&text).into_iter().map(String::from).collect();
    let flow = DumpOptions {
        flow: true,
        allow_unicode: true,
        width: 10_000,
        sort_keys: true,
    };
    for (k, v) in values.iter() {
        let key = k.str_value().unwrap_or_default();
        let mut one = pycompat::Dict::new();
        one.insert(k.clone(), v.clone());
        let dumped = pycompat::strip(&safe_dump(&Py::Dict(one), flow)).to_string();
        let dumped = match dumped.strip_prefix('{').and_then(|d| d.strip_suffix('}')) {
            Some(inner) => inner.to_string(),
            None => dumped,
        };
        let matches = |line: &str| {
            line.strip_prefix(key)
                .is_some_and(|rest| rest.trim_start_matches(pycompat::is_space).starts_with(':'))
        };
        match lines.iter().position(|l| matches(l)) {
            Some(i) => {
                let mut end = i + 1;
                while end < lines.len()
                    && !pycompat::strip(&lines[end]).is_empty()
                    && lines[end].starts_with([' ', '\t', '-'])
                {
                    end += 1;
                }
                let note = comment(lines[i].split_once(':').map_or("", |(_, after)| after));
                let replacement = if note.is_empty() {
                    dumped
                } else {
                    format!("{dumped}  # {note}")
                };
                lines.splice(i..end, [replacement]);
            }
            None => lines.push(dumped),
        }
    }
    let home = paths.home.to_string();
    std::fs::create_dir_all(&home).map_err(|e| crate::path::os_error(&e, &home))?;
    let tmp = paths.home.join("config.tmp").to_string();
    std::fs::write(&tmp, lines.join("\n") + "\n").map_err(|e| crate::path::os_error(&e, &tmp))?;
    std::fs::rename(&tmp, &file).map_err(|e| crate::path::os_error(&e, &tmp))?;
    Ok(paths.config_file())
}

/// `describe(providers)`: every setting for the settings page, in its sections' order.
pub fn describe(providers: Option<&[String]>, paths: &Paths) -> Vec<Map<String, Value>> {
    let mut out: Vec<(usize, Map<String, Value>)> = Vec::new();
    for f in &TABLE.fields {
        let mut d = Map::new();
        d.insert("key".into(), Value::String(f.name.clone()));
        let mut rest = f.page.clone().into_iter();
        for (k, v) in rest.by_ref().take(4) {
            d.insert(k, v); // label, group, help, type
        }
        let default = f
            .default
            .clone()
            .unwrap_or_else(|| s(&paths.default_db().to_string()));
        d.insert("default".into(), pycompat::to_json(&default));
        if let Some(p) = providers.filter(|p| f.name == "ai_provider" && !p.is_empty()) {
            d.insert(
                "choices".into(),
                Value::Array(p.iter().cloned().map(Value::String).collect()),
            );
        }
        d.extend(rest);
        let group = d.get("group").and_then(Value::as_str).unwrap_or("");
        let order = TABLE
            .group_order
            .iter()
            .position(|g| g == group)
            .unwrap_or(TABLE.group_order.len());
        out.push((order, d));
    }
    out.sort_by_key(|(order, _)| *order);
    out.into_iter().map(|(_, d)| d).collect()
}

/// `GROUP_ORDER`: the page's sections, in order.
pub fn group_order() -> Vec<String> {
    TABLE.group_order.clone()
}

/// `RESTART`: the settings that take effect when pytts starts again.
pub const RESTART: [&str; 9] = [
    "web_host",
    "web_port",
    "api_host",
    "api_port",
    "api_socket",
    "node_enabled",
    "node_host",
    "node_port",
    "db",
];

/// `raw_values(config)`: each setting as set, before pytts works anything out, and where it's set:
/// default, config, file:<path>, secrets or env:<VARIABLE>. ValueError when a file doesn't read.
pub fn raw_values(
    config: Option<&str>,
    paths: &Paths,
    env: &Env,
) -> Result<(pycompat::Dict, Vec<(String, String)>)> {
    let mut values: Vec<(String, Py)> = TABLE
        .fields
        .iter()
        .map(|f| {
            (
                f.name.clone(),
                default_of(&f.name, paths).unwrap_or(Py::None),
            )
        })
        .collect();
    let mut source: Vec<(String, String)> = TABLE
        .fields
        .iter()
        .map(|f| (f.name.clone(), "default".into()))
        .collect();
    let config_file = paths.config_file();
    let mut layers = Vec::new();
    if is_file(&config_file.to_string()) {
        layers.push(config_file.clone());
    }
    if let Some(explicit) = explicit_config(config, env) {
        let p = PurePath::new(explicit).expanduser(env)?;
        if is_file(&p.to_string()) {
            layers.push(p);
        }
    }
    let mut set = |values: &mut Vec<(String, Py)>, name: &str, v: Py, from: String| {
        if let Some(i) = TABLE.position(name) {
            values[i].1 = v;
            source[i].1 = from;
        }
    };
    if let Some(Ok(native)) = crate::prefs::read(paths) {
        for (k, v) in native.iter() {
            if let Some(name) = k.str_value() {
                set(&mut values, name, v.clone(), "config".into());
            }
        }
    }
    for path in &layers {
        let doc = read_yaml(&path.to_string()).map_err(|e| match e.kind {
            "SystemExit" => PyError::new("ValueError", e.message),
            _ => PyError::new("ValueError", format!("{path}: {e}")),
        })?;
        let from = if *path == config_file {
            "config".to_string()
        } else {
            format!("file:{path}")
        };
        for (k, v) in doc.iter() {
            if let Some(name) = k.str_value() {
                set(&mut values, name, v.clone(), from.clone());
            }
        }
    }
    for (k, v) in read_secrets(paths).iter() {
        set(
            &mut values,
            k.str_value().unwrap_or_default(),
            v.clone(),
            "secrets".into(),
        );
    }
    for (key, value) in env.iter() {
        if let Some(name) = env_field(key) {
            set(&mut values, &name, s(value), format!("env:{key}"));
        }
    }
    let mut out = pycompat::Dict::new();
    for (k, v) in values {
        let c = match coerce(&k, &v) {
            Ok(c) => c,
            Err(e) if e.is(&["TypeError", "ValueError"]) => v,
            Err(e) => return Err(e),
        };
        out.insert(s(&k), c);
    }
    Ok((out, source))
}

/// `check(values, config)`: would the settings still load with these changed? ValueError saying
/// what's wrong; nothing is written.
pub fn check(values: &Py, config: Option<&str>, paths: &Paths, env: &Env) -> Result<()> {
    let Py::Dict(values) = values else {
        return Err(py::attribute_error(values, "items"));
    };
    for (k, v) in values.iter() {
        let name = k.str_value().filter(|n| TABLE.field(n).is_some());
        let Some(name) = name else {
            return Err(PyError::new(
                "ValueError",
                format!("no setting called {}", k.to_str()),
            ));
        };
        if let Err(e) = coerce(name, v) {
            if !e.is(&["TypeError", "ValueError"]) {
                return Err(e);
            }
            let label = TABLE.labels.get(name).map_or(name, String::as_str);
            return Err(PyError::new("ValueError", format!("{label}: {e}")));
        }
    }
    let (mut raw, source) = raw_values(config, paths, env)?;
    for (k, v) in values.iter() {
        let name = k.str_value().unwrap_or_default();
        let from = TABLE.position(name).map_or("", |i| source[i].1.as_str());
        if !from.starts_with("env:") && !from.starts_with("file:") {
            raw.insert(k.clone(), coerce(name, v)?);
        }
    }
    let settings = Settings::from_kwargs(&Py::Dict(raw), paths);
    match settings.and_then(|s| finalize(s, paths, env)) {
        Ok(_) => Ok(()),
        Err(e) if e.is(&["SystemExit", "TypeError", "ValueError"]) => {
            Err(PyError::new("ValueError", e.message))
        }
        Err(e) => Err(e),
    }
}

/// `editable()`: the settings the settings page may change (not the secrets).
pub fn editable() -> Vec<String> {
    TABLE
        .fields
        .iter()
        .filter(|f| !TABLE.is_secret(&f.name))
        .map(|f| f.name.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn home(name: &str) -> (Paths, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("fusion-config-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let p = PurePath::new(&dir.to_string_lossy());
        (
            Paths {
                home: p.clone(),
                root: p,
            },
            dir,
        )
    }

    /// What a run is asked for by a name that isn't a setting reaches it, and is never saved as one.
    #[test]
    fn a_name_that_isnt_a_setting_is_kept_for_the_run() {
        let (paths, _) = home("run");
        let mut st = Settings::defaults(&paths);
        assert!(!st.get("fill_gaps").truthy());
        st.set("fill_gaps", Py::Bool(true));
        assert!(st.get("fill_gaps").truthy());
        assert!(st.to_dict().get_str("fill_gaps").is_none());
        st.set("fill_gaps", Py::Bool(false));
        assert!(!st.get("fill_gaps").truthy());
    }

    #[test]
    fn other_secrets_live_beside_the_settings_secrets() -> Result<()> {
        let (paths, dir) = home("secrets");
        let file = dir.join("secrets.yml");
        write_secret("ai_api_key", "sk-test-123", &paths)?;
        // as the original writes it, while nothing else is kept there
        assert_eq!(
            read_text(&file.to_string_lossy())?,
            "ai_api_key: sk-test-123\n"
        );
        write_other_secrets(
            &[
                ("mcp_token", "fake-mcp"),
                ("cloudflare_api_token", "fake-cf"),
            ],
            &paths,
        )?;
        let doc = secrets_doc(&paths)?;
        assert_eq!(
            doc.get_str("mcp_token").and_then(Py::str_value),
            Some("fake-mcp")
        );
        // the settings read only their own; the AI key's writes keep the others
        assert_eq!(read_secrets(&paths).len(), 1);
        write_secret("ai_api_key", "sk-again", &paths)?;
        write_secret("ai_api_key", "", &paths)?;
        assert_eq!(
            read_text(&file.to_string_lossy())?,
            "cloudflare_api_token: fake-cf\nmcp_token: fake-mcp\n"
        );
        write_other_secrets(&[("cloudflare_api_token", "")], &paths)?;
        assert_eq!(read_text(&file.to_string_lossy())?, "mcp_token: fake-mcp\n");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&file).map(|m| m.permissions().mode() & 0o777);
            assert_eq!(mode.ok(), Some(0o600));
        }
        // the settings' own secret isn't written this way; a file that doesn't read isn't written over
        assert!(write_other_secrets(&[("ai_api_key", "x")], &paths).is_err());
        std::fs::write(&file, "[not, a, mapping]\n")
            .map_err(|e| crate::path::os_error(&e, "secrets"))?;
        assert!(write_other_secrets(&[("mcp_token", "x")], &paths).is_err());
        assert_eq!(read_text(&file.to_string_lossy())?, "[not, a, mapping]\n");
        let _ = std::fs::remove_dir_all(dir);
        Ok(())
    }
}
