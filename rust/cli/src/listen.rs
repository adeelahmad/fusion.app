//! `pytts listen` (commands.py's `listen`, listen.py's `Player`): a short sample of a speaker or a
//! named voice, cut from the original recording (fusion_reads::listen) and played by the program the
//! original plays it with: PYTTS_PLAYER when set, afplay on macOS, else ffplay, paplay, aplay or play,
//! whichever is installed. One sound at a time; the voices screen plays through the same Player.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use fusion_config::PyError;
use fusion_reads::listen as L;
use pycompat::Py;
use pycompat::argparse::{Kind, Opts, Type};

use crate::common::{self as C, Ctx, Done, Fail, arg, d, int, s, text};

const NO_PLAYER: &str = "no audio player found (macOS has afplay; elsewhere install ffmpeg's ffplay or \
                         pulseaudio-utils), or set PYTTS_PLAYER";

/// `tools.fix_path()`, the first thing the original's CLI does: the usual install folders (Homebrew's
/// and the like) that exist go at the end of PATH, for finding programs and for what pytts starts.
pub fn fix_path() {
    fusion_reads::tools::add_to_path(&fusion_reads::tools::usual_dirs());
}

/// `shutil.which(name)` on PATH as the original has it after `fix_path`.
pub fn which(name: &str) -> Option<String> {
    let mut env = fusion_config::Env::default();
    env.set("PATH", &fusion_reads::tools::path());
    fusion_config::path::which(name, &env)
}

/// `player_command()`: the program a sample is played with (the file's path goes after it).
pub fn player_command(env: &fusion_config::Env) -> Result<Option<Vec<String>>, PyError> {
    if let Some(custom) = env.non_empty("PYTTS_PLAYER") {
        return shlex::split(custom)
            .map(Some)
            .ok_or_else(|| PyError::new("ValueError", "No closing quotation"));
    }
    if cfg!(target_os = "macos") && which("afplay").is_some() {
        return Ok(Some(vec!["afplay".into()]));
    }
    let candidates: [&[&str]; 4] = [
        &["ffplay", "-nodisp", "-autoexit", "-loglevel", "quiet"],
        &["paplay"],
        &["aplay", "-q"],
        &["play", "-q"],
    ];
    Ok(candidates
        .iter()
        .find(|c| which(c[0]).is_some())
        .map(|c| c.iter().map(|a| a.to_string()).collect()))
}

/// listen.py's `Player`: one sound at a time; `play` replaces whatever is playing.
#[derive(Default)]
pub struct Player {
    child: Option<Child>,
}

impl Player {
    pub fn new() -> Player {
        Player::default()
    }

    /// The sample played by the player program, in a process group of its own (Ctrl-C in the
    /// terminal is pytts's to handle). RuntimeError when there's no player; the program's own OSError
    /// when it can't start.
    pub fn play(&mut self, wav: &Path, env: &fusion_config::Env) -> Result<(), PyError> {
        self.stop();
        let Some(mut cmd) = player_command(env)? else {
            return Err(PyError::new("RuntimeError", NO_PLAYER));
        };
        // (`[*cmd, wav]`: with an empty PYTTS_PLAYER command, the sample itself, as the original runs it)
        cmd.push(wav.to_string_lossy().into_owned());
        let program = cmd[0].clone();
        let mut c = Command::new(&program);
        c.args(&cmd[1..])
            .env("PATH", fusion_reads::tools::path())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut c, 0);
        let child = c
            .spawn()
            .map_err(|e| fusion_config::path::os_error(&e, &program))?;
        self.child = Some(child);
        Ok(())
    }

    pub fn playing(&mut self) -> bool {
        self.child
            .as_mut()
            .is_some_and(|c| matches!(c.try_wait(), Ok(None)))
    }

    pub fn wait(&mut self) {
        if let Some(c) = self.child.as_mut() {
            let _ = c.wait();
        }
    }

    /// Stops the sound: terminated, killed when it hasn't ended within 2 s.
    pub fn stop(&mut self) {
        if self.playing()
            && let Some(c) = self.child.as_mut()
        {
            terminate(c);
            let until = Instant::now() + Duration::from_secs(2);
            loop {
                match c.try_wait() {
                    Ok(None) if Instant::now() < until => {
                        std::thread::sleep(Duration::from_millis(20));
                    }
                    Ok(None) => {
                        let _ = c.kill();
                        let _ = c.wait();
                        break;
                    }
                    _ => break,
                }
            }
        }
        self.child = None;
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.stop();
    }
}

/// `Popen.terminate()`: SIGTERM (TerminateProcess on Windows).
fn terminate(c: &mut Child) {
    #[cfg(unix)]
    {
        if let Ok(pid) = i32::try_from(c.id()) {
            let _ = nix::sys::signal::kill(
                nix::unistd::Pid::from_raw(pid),
                nix::sys::signal::Signal::SIGTERM,
            );
        }
    }
    #[cfg(not(unix))]
    {
        let _ = c.kill();
    }
}

/// `shlex.quote(s)`, as Python quotes for a shell.
pub fn shell_quote(t: &str) -> String {
    if t.is_empty() {
        return "''".into();
    }
    let safe = |c: char| c.is_ascii_alphanumeric() || "_@%+=:,./-".contains(c);
    if t.chars().all(safe) {
        return t.to_string();
    }
    format!("'{}'", t.replace('\'', "'\"'\"'"))
}

/// A Python number as `float()` takes it.
fn float_of(v: &Py) -> f64 {
    fusion_reads::py::number(v).unwrap_or(0.0)
}

/// `format(value, spec)`, an f-string's `{value:spec}`.
pub fn pf(v: &Py, spec: &str) -> Result<String, Fail> {
    fusion_reads::pyfmt::format(v, spec).map_err(|e| {
        Fail::Error(match e {
            fusion_reads::pyfmt::FmtError::Hard(kind, m) => PyError::new(kind, m),
            fusion_reads::pyfmt::FmtError::Soft(m) => PyError::new("ValueError", m),
        })
    })
}

/// `audio.need_ffmpeg()` with the original's exception class (raised uncaught, as there).
pub fn need_ffmpeg(setting: &str) -> Result<String, PyError> {
    fusion_reads::tools::need_ffmpeg(setting).map_err(|e| {
        if e.kind == "ToolMissing" {
            PyError::new("pytts.audio.ToolMissing", e.message)
        } else {
            e
        }
    })
}

/// A temporary folder (tempfile.TemporaryDirectory), removed when dropped.
pub struct TempDir(pub PathBuf);

impl TempDir {
    pub fn new(prefix: &str) -> Result<TempDir, PyError> {
        Ok(TempDir(fusion_reads::files_api::mkdtemp(prefix)?))
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Ctrl-C while a sample plays (the original's KeyboardInterrupt): a flag the signal sets.
fn interrupt_flag() -> Arc<AtomicBool> {
    let flag = Arc::new(AtomicBool::new(false));
    let _ = signal_hook::flag::register(signal_hook::consts::SIGINT, flag.clone());
    flag
}

pub fn listen(ctx: &Ctx, argv: &[String]) -> Done {
    let mut p = C::parser(
        "listen",
        "Hear a speaker or a named voice: a short sample cut from the original recording.",
    );
    p.add(
        &["ref"],
        Opts::new().help("speaker id, path:S1, or a voice name"),
    );
    p.add(
        &["--seconds"],
        Opts::new()
            .typ(Type::Float)
            .default_value(Py::Float(12.0))
            .help("length of each sample (default 12)"),
    );
    p.add(
        &["-n", "--sample"],
        Opts::new().typ(Type::Int).default_value(int(1)).help(
            "which sample: 1 = the clearest; 2, 3, ... = the next ones (a voice moves through its \
             recordings)",
        ),
    );
    p.add(
        &["--each"],
        Opts::new()
            .kind(Kind::StoreTrue)
            .help("play every sample in turn (Ctrl-C to stop)"),
    );
    p.add(
        &["--save"],
        Opts::new()
            .metavar("FILE.wav")
            .help("write the sample instead of playing it"),
    );
    let ns = C::parse(&p, argv, ctx)?;
    let cfg = C::settings(ctx, &ns, &[])?;
    fix_path();
    let reference = text(&ns, "ref");
    let seconds = float_of(arg(&ns, "seconds"));
    let st = C::open_store(&cfg, true)?;
    let found = L::sources(&st, &reference);
    let _ = st.close();
    let sources = match found {
        Ok(x) => x,
        Err(e) if e.is_a("LookupError") => return Err(Fail::System(e.message)),
        Err(e) => return Err(e.into()),
    };
    let samples = L::plan(&sources, seconds);
    let n = samples.len();
    // (an int too big for i64 is out of range either way)
    let wanted = match arg(&ns, "sample") {
        Py::Int(i) => i.to_string().parse::<i64>().unwrap_or(i64::MIN),
        _ => 1,
    };
    if !(1..=n as i64).contains(&wanted) {
        return Err(Fail::System(format!(
            "{} has {n} sample{} of ~{}s",
            pycompat::str_repr(&reference),
            if n != 1 { "s" } else { "" },
            pf(&Py::Float(seconds), ".0f")?
        )));
    }
    let first = (wanted - 1) as usize;
    let each = arg(&ns, "each").truthy();
    let save = match arg(&ns, "save") {
        Py::Str(f) => Some(f.clone()),
        _ => None,
    };
    let todo = first..if each { n } else { first + 1 };
    let ffmpeg = need_ffmpeg(&fusion_reads::py::str_or_empty(cfg.get("ffmpeg_path")));
    let mut player = Player::new();
    let tmp = TempDir::new("pytts_l_")?;
    let mut interrupted: Option<Arc<AtomicBool>> = None;
    for i in todo {
        let (speaker, turns) = &samples[i];
        let wav = save
            .clone()
            .map_or_else(|| tmp.0.join(format!("sample{i}.wav")), PathBuf::from);
        let media = fusion_reads::py::str_or_empty(C::get(speaker, "path"));
        let made = L::make_sample(ffmpeg.clone()?.as_str(), &media, turns, &wav, seconds, true);
        if interrupted
            .as_ref()
            .is_some_and(|f| f.swap(false, Ordering::SeqCst))
        {
            // (Ctrl-C while the next sample was being cut: the original's CLI says so)
            eprintln!("\npytts: interrupted");
            return Ok(130);
        }
        let secs = made?;
        let label = format!("{} · sample {}/{n}", L::title(speaker), i + 1);
        if let Some(file) = &save {
            C::out(
                &ns,
                &Py::Dict(d(vec![
                    ("file", s(file)),
                    ("seconds", Py::Float(pycompat::round_float(secs, 1))),
                    ("speaker", s(&label)),
                    ("sample", int(i as i64 + 1)),
                    ("samples", int(n as i64)),
                ])),
                &format!("{file} ({}s) {label}", pf(&Py::Float(secs), ".0f")?),
            );
            return Ok(0);
        }
        let next = if i + 1 < n && !each {
            format!(
                "  · next: fusion listen {} -n {}",
                shell_quote(&reference),
                i + 2
            )
        } else {
            String::new()
        };
        eprintln!("▶ {label} ({}s){next}", pf(&Py::Float(secs), ".0f")?);
        let flag = interrupted.get_or_insert_with(interrupt_flag).clone();
        match player.play(&wav, &ctx.env) {
            Ok(()) => {}
            Err(e) if e.is_a("RuntimeError") => return Err(Fail::System(e.message)),
            Err(e) => return Err(e.into()),
        }
        while player.playing() {
            if flag.swap(false, Ordering::SeqCst) {
                player.stop();
                return Ok(130);
            }
            std::thread::sleep(Duration::from_millis(30));
        }
        player.wait();
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoted_as_python_quotes() {
        // python3.11 -c "import shlex; print([shlex.quote(x) for x in ['', 'Ali', 'Unknown 2', \"it's\", 'é', 'a/b:S1']])"
        assert_eq!(shell_quote(""), "''");
        assert_eq!(shell_quote("Ali"), "Ali");
        assert_eq!(shell_quote("Unknown 2"), "'Unknown 2'");
        assert_eq!(shell_quote("it's"), "'it'\"'\"'s'");
        assert_eq!(shell_quote("é"), "'é'");
        assert_eq!(shell_quote("a/b:S1"), "a/b:S1");
    }

    #[test]
    fn the_player_is_the_one_asked_for() {
        let mut env = fusion_config::Env::default();
        env.set("PYTTS_PLAYER", "myplayer --quiet 'a b'");
        assert_eq!(
            player_command(&env).ok().flatten(),
            Some(vec!["myplayer".into(), "--quiet".into(), "a b".into()])
        );
        env.set("PYTTS_PLAYER", "broken 'quote");
        assert_eq!(
            player_command(&env).err().map(|e| e.message),
            Some("No closing quotation".into())
        );
    }

    #[test]
    fn a_player_that_cant_start_says_why() {
        let mut env = fusion_config::Env::default();
        env.set("PYTTS_PLAYER", "/nonexistent/player");
        let mut p = Player::new();
        let e = p.play(Path::new("x.wav"), &env).err();
        assert_eq!(e.map(|e| e.kind), Some("FileNotFoundError"));
        assert!(!p.playing());
    }

    #[cfg(unix)]
    #[test]
    fn stop_ends_what_plays() {
        let mut env = fusion_config::Env::default();
        // (a "player" that plays for a minute: `sleep 60`)
        env.set("PYTTS_PLAYER", "sleep");
        let mut p = Player::new();
        let started = Instant::now();
        assert!(p.play(Path::new("60"), &env).is_ok());
        assert!(p.playing());
        p.stop();
        assert!(!p.playing());
        assert!(started.elapsed() < Duration::from_secs(5));
    }
}
