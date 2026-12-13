//! `pytts setup` and `pytts install` (commands.py, bootstrap.py, provision.py): what pytts fetches or
//! builds for itself, and the command put on PATH. The parsers, the messages and the exit statuses are
//! the original's; what a target does is what this program needs, which is less than the original
//! (everything pip installed is part of it):
//!
//! - base: nothing to install; reports what a run needs and this program can't carry: ffmpeg (base
//!   fails without it, as runs refuse to start) and ONNX Runtime (VAD and voiceprints run without it).
//! - whisper: builds whisper-cli as the original does (git or the branch's tarball, cmake, Ninja when
//!   there, CUDA with nvcc), for PYTTS_WHISPER_ENGINE=program; the built-in engine needs nothing. No
//!   pip fallback for cmake: without it, the message says how to install it.
//! - models: the CAM++ voice model and the GTCRN model, downloaded as the original downloads them.
//! - gtcrn: its model (sherpa-onnx runs it); isolate, lavasr, vocals, soc: built in (cathar's DSP,
//!   macmon), nothing to fetch; pyannote and audiosep: not in this build (fail with the reason);
//!   sonic: built in (the catalogue's own index of words spelled differently).
//!
//! `install` links this program (the running binary) into the folder chosen as the original chooses
//! it, where the original linked its shell launcher (bin/pytts).

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use fusion_config::PyError;
use fusion_config::path::{PurePath, os_error};
use pycompat::Py;
use pycompat::argparse::{Kind, Nargs, Opts, Parser};

use crate::common::{self as C, Ctx, Done, Fail, arg, s};
use crate::doctor::{MODEL_FILE, apple_silicon, cache_dir, onnx_runtime};
use crate::listen::{fix_path, which};

const SETUP_TARGETS: [&str; 12] = [
    "base", "whisper", "models", "gtcrn", "isolate", "lavasr", "vocals", "pyannote", "audiosep",
    "soc", "all", "sonic",
];
const ALL: [&str; 9] = [
    "base", "whisper", "models", "gtcrn", "isolate", "lavasr", "vocals", "pyannote", "audiosep",
];
const WHISPER_REPO: &str = "https://github.com/ggml-org/whisper.cpp";

/// `_log(msg)`: "pytts: msg" on stderr.
fn log(m: &str) {
    C::say(m);
}

/// Why a target can't be set up (the original's SetupError or OSError text).
type Why = String;

fn os(e: &std::io::Error, path: &Path) -> Why {
    os_error(e, &path.to_string_lossy()).message
}

pub fn setup(ctx: &Ctx, argv: &[String]) -> Done {
    let mut p = Parser::new(&crate::common::prog("setup"))
        .description("Install or build what Fusion can fetch itself.");
    p.add(
        &["targets"],
        Opts::new()
            .nargs(Nargs::ZeroOrMore)
            .default_value(Py::List(vec![s("base")]))
            .str_choices(&SETUP_TARGETS)
            .help(
                "base: packages for a default run · whisper: build whisper.cpp · models: CAM++ + GTCRN · \
                 gtcrn/isolate/lavasr/vocals/pyannote/audiosep: restoration and diarization extras · \
                 soc: Apple Silicon clocks/throttle/bandwidth (actop) · sonic: the search engine that finds \
                 words spelled differently (Homebrew's, the official build, or built with cargo) · all",
            ),
    );
    p.add(
        &["--device"],
        Opts::new().str_choices(&["auto", "cuda", "mps", "cpu"]),
    );
    p.add(
        &["--rebuild"],
        Opts::new()
            .kind(Kind::StoreTrue)
            .help("whisper: rebuild even if it's there"),
    );
    let ns = C::parse(&p, argv, ctx)?;
    fix_path();
    let dev = match arg(&ns, "device") {
        Py::Str(d) if d != "auto" => d.clone(),
        _ => fusion_config::settings::detect_device(&ctx.env),
    };
    let mut targets: Vec<String> = Vec::new();
    if let Py::List(v) = arg(&ns, "targets") {
        for t in v {
            let t = t.to_str();
            if !targets.contains(&t) {
                targets.push(t);
            }
        }
    }
    if targets.iter().any(|t| t == "all") {
        targets = ALL.iter().map(|t| t.to_string()).collect();
    }
    let cache = PathBuf::from(cache_dir(ctx).to_string());
    let mut failed: Vec<String> = Vec::new();
    for t in &targets {
        let done: Result<(), Why> = match t.as_str() {
            "base" => {
                if base(&dev) != 0 {
                    failed.push(t.clone());
                }
                Ok(())
            }
            "whisper" => {
                let dest = PathBuf::from(ctx.paths.home.join("whisper.cpp").to_string());
                let build = dest.join("build");
                let cleared = if arg(&ns, "rebuild").truthy() && build.is_dir() {
                    std::fs::remove_dir_all(&build).map_err(|e| os(&e, &build))
                } else {
                    Ok(())
                };
                cleared
                    .and_then(|()| build_whisper(&dev, &dest))
                    .map(|b| println!("whisper.cpp: {b}"))
            }
            "models" => voice_model(&cache).and_then(|vm| {
                println!("voice model: {}", vm.display());
                gtcrn(&cache).map(|g| println!("gtcrn model: {}", g.display()))
            }),
            "gtcrn" => gtcrn(&cache).map(|_| ()),
            "isolate" => {
                println!("isolate: built in (cathar's voice isolation: no model to fetch)");
                Ok(())
            }
            "lavasr" | "vocals" | "soc" => Ok(()),
            "pyannote" => Err("not in this build: speaker turns come from CAM++ clustering".into()),
            "audiosep" => Err(fusion_audio::restore::AUDIOSEP_MISSING.to_string()),
            _ => {
                println!(
                    "sonic: built in (the catalogue's own index of words spelled differently): fusion serve \
                     keeps it (search_engine: auto)"
                );
                Ok(())
            }
        };
        if let Err(why) = done {
            eprintln!("{t}: {why}");
            failed.push(t.clone());
        }
    }
    if !failed.is_empty() {
        eprintln!("not set up: {}", failed.join(", "));
    }
    Ok(if failed.is_empty() { 0 } else { 1 })
}

/// bootstrap.base: what a default run uses. All of it is part of this program but ffmpeg (a program
/// pytts runs) and ONNX Runtime (a library it loads); what's missing is said, as the original says it.
fn base(_device: &str) -> i32 {
    let ort_why = onnx_runtime().err().unwrap_or_default();
    let mut status: Vec<(&str, String)> = vec![
        ("core", String::new()),
        ("vad", ort_why.clone()),
        ("classify", String::new()),
        ("voice", ort_why),
    ];
    let ffmpeg = fusion_reads::tools::find("ffmpeg", "").is_some();
    if apple_silicon() {
        status.push(("soc", String::new()));
    }
    for (f, why) in &status {
        if !why.is_empty() {
            log(&format!(
                "{f}: not installed ({why}); Fusion runs without it"
            ));
        }
    }
    if !ffmpeg {
        log(&format!("ffmpeg missing: {}", fusion_audio::FFMPEG_MISSING));
        return 1;
    }
    0
}

/// voice.py's `ensure_model('', cache)`: CAM++, downloaded into the cache the first time.
fn voice_model(cache: &Path) -> Result<PathBuf, Why> {
    let dest = cache.join("models").join(MODEL_FILE);
    if !(dest.is_file() && dest.metadata().is_ok_and(|m| m.len() > 100_000)) {
        let url = match fusion_ml::models::model("campplus-voxceleb").map(|m| m.source) {
            Some(fusion_ml::models::Source::Download { url, .. }) => url,
            _ => MODEL_FILE,
        };
        fusion_reads::logs::warning(&format!("downloading {url}"));
    }
    // pinned: a fixed revision, its size and SHA-256 (fusion-ml `models`)
    fusion_ml::models::get("campplus-voxceleb", &dest, 100_001, &|m: &str| {
        fusion_reads::logs::warning(m)
    })
    .map_err(|e| e.0)
}

/// restore.py's `gtcrn_path(cache)`.
fn gtcrn(cache: &Path) -> Result<PathBuf, Why> {
    fusion_audio::restore::gtcrn_path(cache).map_err(|e| e.message)
}

/// `_run(cmd, log, cwd)`: the command shown, then run with its output on stderr.
fn run(cmd: &[String], cwd: Option<&Path>) -> Result<(), Why> {
    log(&format!("$ {}", cmd.join(" ")));
    let Some((program, rest)) = cmd.split_first() else {
        return Err("nothing to run".into());
    };
    let mut c = Command::new(program);
    c.args(rest)
        .env("PATH", fusion_reads::tools::path())
        .stdout(Stdio::from(std::io::stderr()))
        .stderr(Stdio::from(std::io::stderr()));
    if let Some(dir) = cwd {
        c.current_dir(dir);
    }
    let status = c.status().map_err(|e| os(&e, Path::new(program)))?;
    if status.success() {
        return Ok(());
    }
    Err(format!(
        "{} failed (exit {})",
        PurePath::new(program).name(),
        exit_code(status)
    ))
}

/// Python's returncode: the exit status, or minus the signal that ended it.
fn exit_code(status: std::process::ExitStatus) -> i32 {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(sig) = status.signal() {
            return -sig;
        }
    }
    status.code().unwrap_or(-1)
}

/// `_checkout(repo, dest, branch)`: git clone --depth 1, or the branch's tarball when git isn't
/// installed. Nothing when dest is a folder with something in it.
fn checkout(repo: &str, dest: &Path, branch: &str) -> Result<(), Why> {
    if dest.is_dir() && std::fs::read_dir(dest).is_ok_and(|mut d| d.next().is_some()) {
        return Ok(());
    }
    if let Some(git) = which("git") {
        return run(
            &[
                git,
                "clone".into(),
                "--depth".into(),
                "1".into(),
                repo.into(),
                dest.to_string_lossy().into_owned(),
            ],
            None,
        );
    }
    let t = crate::listen::TempDir::new("tmp").map_err(|e| e.message)?;
    let tgz = fusion_ml::fetch::fetch(
        &format!("{repo}/archive/refs/heads/{branch}.tar.gz"),
        &t.0.join("src.tgz"),
        &log,
    )
    .map_err(|e| e.0)?;
    let file = std::fs::File::open(&tgz).map_err(|e| os(&e, &tgz))?;
    tar::Archive::new(flate2::read::GzDecoder::new(file))
        .unpack(&t.0)
        .map_err(|e| e.to_string())?;
    let top = std::fs::read_dir(&t.0)
        .map_err(|e| os(&e, &t.0))?
        .flatten()
        .map(|e| e.path())
        .find(|p| p.is_dir())
        .ok_or_else(|| "StopIteration".to_string())?;
    if std::fs::rename(&top, dest).is_err() {
        copy_tree(&top, dest).map_err(|e| os(&e, dest))?;
    }
    Ok(())
}

/// `shutil.move` across file systems: the tree copied (the temporary one goes with its folder).
fn copy_tree(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_tree(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}

fn nvcc() -> Option<String> {
    which("nvcc")
        .into_iter()
        .chain([
            "/usr/local/cuda/bin/nvcc".to_string(),
            "/opt/cuda/bin/nvcc".to_string(),
        ])
        .find(|c| Path::new(c).is_file())
}

fn compiler() -> Option<&'static str> {
    let names: &[&'static str] = if cfg!(windows) {
        &["c++", "clang++", "g++", "cl"]
    } else {
        &["c++", "clang++", "g++"]
    };
    names.iter().copied().find(|n| which(n).is_some())
}

/// `whisper_fix()`: how to get a compiler here.
fn whisper_fix() -> &'static str {
    if cfg!(target_os = "macos") {
        "xcode-select --install   (then run: fusion setup whisper)"
    } else if cfg!(windows) {
        "Visual Studio Build Tools with 'Desktop development with C++', then run fusion setup whisper from a \
         'Developer PowerShell'; or set whisper_bin to a whisper-cli.exe you have"
    } else {
        "sudo apt-get install -y build-essential git   (or your distro's compiler; then: fusion setup whisper)"
    }
}

/// How to get cmake here (the original installs the cmake and ninja wheels with pip instead).
fn cmake_fix() -> &'static str {
    if cfg!(target_os = "macos") {
        "brew install cmake"
    } else if cfg!(windows) {
        "winget install Kitware.CMake"
    } else {
        "sudo apt-get install -y cmake, or your distro's package"
    }
}

/// `build_whisper(device, dest)`: whisper.cpp's CLI cloned and built (CUDA when nvcc is installed,
/// Metal on macOS); the binary.
fn build_whisper(device: &str, dest: &Path) -> Result<String, Why> {
    let checkout_at = PurePath::new(&dest.to_string_lossy());
    if let Some(b) = fusion_config::settings::built_whisper(&checkout_at) {
        return Ok(b);
    }
    if compiler().is_none() {
        return Err(format!(
            "building whisper.cpp needs a C/C++ compiler; install one: {}",
            whisper_fix()
        ));
    }
    let Some(cmake) = which("cmake") else {
        return Err(format!(
            "building whisper.cpp needs cmake (not found: {})",
            cmake_fix()
        ));
    };
    let beside = Path::new(&cmake).with_file_name("ninja");
    let ninja = which("ninja").or_else(|| {
        beside
            .is_file()
            .then(|| beside.to_string_lossy().into_owned())
    });
    log(&format!(
        "building whisper.cpp in {} (one-off, a few minutes)",
        dest.display()
    ));
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent).map_err(|e| os(&e, parent))?;
    }
    checkout(WHISPER_REPO, dest, "master")?;
    let mut flags: Vec<String> = vec![
        "-DCMAKE_BUILD_TYPE=Release".into(),
        "-DWHISPER_BUILD_TESTS=OFF".into(),
        "-DWHISPER_BUILD_EXAMPLES=ON".into(),
    ];
    if let Some(n) = &ninja {
        flags.extend([
            "-G".into(),
            "Ninja".into(),
            format!("-DCMAKE_MAKE_PROGRAM={n}"),
        ]);
    }
    let build = dest.join("build");
    if device == "cuda" {
        match nvcc() {
            Some(nv) => flags.extend([
                "-DGGML_CUDA=ON".into(),
                format!("-DCMAKE_CUDA_COMPILER={nv}"),
            ]),
            None => log(&format!(
                "no CUDA toolkit (nvcc) found: building whisper.cpp for CPU. For the GPU build install the \
                 toolkit (e.g. sudo apt-get install -y nvidia-cuda-toolkit), delete {} and run: fusion setup whisper",
                build.display()
            )),
        }
    }
    let path = |p: &Path| p.to_string_lossy().into_owned();
    let mut configure = vec![
        cmake.clone(),
        "-S".into(),
        path(dest),
        "-B".into(),
        path(&build),
    ];
    configure.extend(flags);
    run(&configure, None)?;
    let cpus = fusion_config::settings::cpu_count().unwrap_or(4).max(1);
    run(
        &[
            cmake,
            "--build".into(),
            path(&build),
            "--config".into(),
            "Release".into(),
            "-j".into(),
            cpus.to_string(),
            "--target".into(),
            "whisper-cli".into(),
        ],
        None,
    )?;
    fusion_config::settings::built_whisper(&checkout_at).ok_or_else(|| {
        format!(
            "whisper.cpp built but there's no whisper-cli in {}",
            build.join("bin").display()
        )
    })
}

// ------------------------------------------------------------------------------------- install

/// `os.access(d, os.W_OK)`.
fn writable(d: &Path) -> bool {
    #[cfg(unix)]
    {
        nix::unistd::access(d, nix::unistd::AccessFlags::W_OK).is_ok()
    }
    #[cfg(not(unix))]
    {
        d.metadata().is_ok_and(|m| !m.permissions().readonly())
    }
}

/// `dest.symlink_to(target)` (on Windows, where links need a privilege, a hard link).
fn link(target: &Path, dest: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, dest)
    }
    #[cfg(windows)]
    {
        std::os::windows::fs::symlink_file(target, dest)
            .or_else(|_| std::fs::hard_link(target, dest))
    }
    #[cfg(not(any(unix, windows)))]
    {
        std::fs::hard_link(target, dest)
    }
}

fn realpath(p: &Path) -> PathBuf {
    std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())
}

pub fn install(ctx: &Ctx, argv: &[String]) -> Done {
    let mut p = Parser::new(&crate::common::prog("install"))
        .description("Put the Fusion command on your PATH.");
    p.add(
        &["--dir"],
        Opts::new()
            .help("where to put it (default: /usr/local/bin if writable, else ~/.local/bin)"),
    );
    p.add(
        &["--force"],
        Opts::new()
            .kind(Kind::StoreTrue)
            .help("replace an existing Fusion there"),
    );
    let ns = C::parse(&p, argv, ctx)?;
    fix_path();
    let launcher =
        std::env::current_exe().map_err(|e| Fail::Error(PyError::new("OSError", e.to_string())))?;
    let home = PurePath::new(&fusion_config::path::expanduser("~", &ctx.env));
    let local = home.join(".local").join("bin");
    let given = match arg(&ns, "dir") {
        Py::Str(d) => Some(d.clone()),
        _ => None,
    };
    let candidates: Vec<PurePath> = match &given {
        Some(d) => vec![PurePath::new(d).expanduser(&ctx.env)?],
        None => vec![
            PurePath::new("/usr/local/bin"),
            PurePath::new("/opt/homebrew/bin"),
            local.clone(),
        ],
    };
    let Some(dest_dir) = candidates.into_iter().find(|d| {
        let p = d.to_string();
        given.is_some() || (Path::new(&p).is_dir() && writable(Path::new(&p))) || *d == local
    }) else {
        return Err(Fail::Error(PyError::new("AssertionError", "")));
    };
    let dir = PathBuf::from(dest_dir.to_string());
    std::fs::create_dir_all(&dir).map_err(|e| Fail::Error(os_error(&e, &dir.to_string_lossy())))?;
    let dest = dir.join(if cfg!(windows) { "pytts.exe" } else { "pytts" });
    let shown = dest_dir.join(if cfg!(windows) { "pytts.exe" } else { "pytts" });
    if let Ok(meta) = dest.symlink_metadata() {
        let same = meta.file_type().is_symlink() && realpath(&dest) == realpath(&launcher);
        if !same && !arg(&ns, "force").truthy() {
            return Err(Fail::System(format!(
                "{shown} exists and isn't this Fusion; --force replaces it"
            )));
        }
        std::fs::remove_file(&dest).map_err(|e| Fail::Error(os_error(&e, &shown.to_string())))?;
    }
    link(&launcher, &dest).map_err(|e| Fail::Error(os_error(&e, &shown.to_string())))?;
    println!("installed {shown} -> {}", launcher.display());
    let path_dirs: Vec<PurePath> = fusion_reads::tools::path()
        .split(':')
        .filter(|d| !d.is_empty())
        .map(PurePath::new)
        .collect();
    if !path_dirs.contains(&dest_dir) {
        let rc = if ctx.env.get("SHELL").unwrap_or_default().contains("zsh") {
            "~/.zshrc"
        } else {
            "~/.bashrc"
        };
        println!(
            "{dest_dir} isn't on your PATH; add it with:\n  echo 'export PATH=\"{dest_dir}:$PATH\"' >> {rc} \
             && exec $SHELL\nor link it system-wide instead:\n  sudo ln -sf {} /usr/local/bin/fusion",
            launcher.display()
        );
    }
    if let Some(other) = which("pytts")
        && realpath(Path::new(&other)) != realpath(&dest)
    {
        println!("note: another Fusion comes first on PATH: {other}");
    }
    Ok(0)
}
