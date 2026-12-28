//! The repair tools (pytts/repair.py `tools`): the programs here, and the restoration models, which run in
//! this program (fusion-audio's restore steps: GTCRN through fusion-ml, cathar's DSP for the original's
//! PyTorch-only models).

use std::sync::Arc;

use fusion_config::Result;
use fusion_reads::api::{Api, Reply};
use fusion_reads::py::{dict, list, s};
use pycompat::{Dict, Py};

/// The restoration models this program runs: name -> '' when ready, else what's missing (AudioSep).
fn available(_api: &Api) -> Dict {
    let mut out = Dict::new();
    for (k, why) in fusion_audio::restore::available() {
        out.insert(s(k), s(why));
    }
    out
}

fn executable(p: &std::path::Path) -> bool {
    let Ok(m) = std::fs::metadata(p) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        m.is_file() && m.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    m.is_file()
}

/// A repair program: its setting, on PATH, beside this program, in ~/.cargo/bin.
fn which(api: &Api, cfg: &fusion_config::Settings, name: &str) -> String {
    let setting = if name == "cathar" {
        fusion_reads::py::str_or_empty(cfg.get("cathar_path"))
    } else {
        String::new()
    };
    let path = api.env.get("PATH").unwrap_or_default().to_string();
    let mut cand: Vec<std::path::PathBuf> = vec![std::path::PathBuf::from(setting)];
    cand.extend(
        std::env::split_paths(&path)
            .map(|d| d.join(name))
            .filter(|p| executable(p))
            .take(1),
    );
    if let Some(dir) = std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(std::path::Path::to_path_buf))
    {
        cand.push(dir.join(name));
    }
    if let Some(home) = api.env.get("HOME") {
        cand.push(
            std::path::Path::new(home)
                .join(".cargo")
                .join("bin")
                .join(name),
        );
    }
    cand.into_iter()
        .find(|c| !c.as_os_str().is_empty() && executable(c))
        .map(|c| c.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// repair_tools: `{name, step, command}` with {in} and {out} in the command.
fn custom(cfg: &fusion_config::Settings) -> Vec<Py> {
    let raw = match cfg.get("repair_tools") {
        Py::Str(t) => pycompat::json_loads(t).unwrap_or(Py::None),
        v => v.clone(),
    };
    let Py::List(items) = raw else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|t| {
            let Py::Dict(d) = t else {
                return None;
            };
            let name = d.get_str("name").filter(|v| v.truthy())?;
            let command = d.get_str("command").filter(|v| v.truthy())?.to_str();
            if !command.contains("{in}") || !command.contains("{out}") {
                return None;
            }
            let step = match d.get_str("step") {
                Some(v) if v.truthy() => v.to_str(),
                _ => "restore".into(),
            };
            Some(dict([
                ("name", s(name.to_str())),
                ("step", s(step)),
                ("command", s(command)),
            ]))
        })
        .collect()
}

/// `tools(cfg)`: the programs and models each repair step can use here.
pub fn tools(api: &Api) -> Result<Py> {
    let cfg = api.cfg()?;
    let models = available(api);
    let model = |k: &str| models.get_str(k).map(Py::to_str).unwrap_or_default();
    let tool = |path: String, install: &str, about: &str| {
        dict([
            ("path", s(path)),
            ("install", s(install)),
            ("about", s(about)),
        ])
    };
    let built = |k: &str| {
        if model(k).is_empty() {
            "built in".to_string()
        } else {
            String::new()
        }
    };
    let ffmpeg = fusion_reads::tools::find(
        "ffmpeg",
        &fusion_reads::py::str_or_empty(cfg.get("ffmpeg_path")),
    )
    .unwrap_or_default();
    Ok(dict([
        (
            "cathar",
            tool(
                which(api, &cfg, "cathar"),
                "cargo install cathar-cli (Rust: https://rustup.rs)",
                "restore, enhance and level, in pure Rust (denoise, de-hum, de-clip, de-click, de-reverb, voice isolation, \
                 bandwidth extension, loudness)",
            ),
        ),
        (
            "audiomaister",
            tool(
                which(api, &cfg, "audiomaister"),
                "a Python program (AGPL-3.0) Fusion doesn't install: used only if it's already on this computer",
                "VoiceFixer-based restoration of noisy, distorted, low-volume speech",
            ),
        ),
        (
            "cleantake",
            tool(
                which(api, &cfg, "cleantake"),
                "the CleanTake app or CLI (github.com/pavangupta352/cleantake)",
                "repairs a bad interval from another microphone that recorded the same moment",
            ),
        ),
        (
            "lavasr",
            tool(
                built("lavasr"),
                &model("lavasr"),
                "restores speech bandwidth (Fusion's restoration model)",
            ),
        ),
        (
            "isolate",
            tool(
                built("isolate"),
                &model("isolate"),
                "separates the voice from music and noise (Fusion's isolation model)",
            ),
        ),
        (
            "ffmpeg",
            tool(ffmpeg, "ffmpeg", "filters every step falls back to"),
        ),
        ("custom", list(custom(&cfg))),
    ]))
}

pub fn route(api: &Arc<Api>, route: &str) -> Option<Result<Reply>> {
    (route == "GET /api/repair/tools").then(|| tools(api).map(Reply::ok))
}

// --------------------------------------------------------------------------- repairing lines (repair.py `repair`)

const STEPS: [&str; 10] = [
    "denoise", "dehum", "declip", "declick", "dereverb", "isolate", "restore", "upscale", "level",
    "slow",
];
const DEFAULT_STEPS: [&str; 6] = ["denoise", "dehum", "declip", "isolate", "level", "slow"];

fn runtime_error(m: impl Into<String>) -> fusion_config::PyError {
    fusion_config::PyError::new("RuntimeError", m)
}

/// Hears a 16 kHz mono clip (the settings, the clip, the language): the built-in whisper.cpp, which the program that
/// holds it sets at start ([`HEAR`]), so this crate needn't build it.
pub type Hear =
    fn(&fusion_config::Settings, &std::path::Path, &str) -> Result<Vec<fusion_reads::text::Seg>>;
/// Set once at start; unset, `whisper_bin` is run.
pub static HEAR: std::sync::OnceLock<Hear> = std::sync::OnceLock::new();

/// `_run(cmd, timeout)`: a program run to its end; its last line of error when it fails.
fn run(cmd: &[String], timeout: f64) -> Result<()> {
    use std::io::Read as _;
    let Some(prog) = cmd.first() else {
        return Err(runtime_error("nothing to run"));
    };
    let mut child = std::process::Command::new(prog)
        .args(&cmd[1..])
        .env("PATH", fusion_reads::tools::path())
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| fusion_config::path::os_error(&e, prog))?;
    let reader = |p: Option<Box<dyn std::io::Read + Send>>| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(mut p) = p {
                let _ = p.read_to_end(&mut buf);
            }
            String::from_utf8_lossy(&buf).into_owned()
        })
    };
    let out = reader(
        child
            .stdout
            .take()
            .map(|x| Box::new(x) as Box<dyn std::io::Read + Send>),
    );
    let err = reader(
        child
            .stderr
            .take()
            .map(|x| Box::new(x) as Box<dyn std::io::Read + Send>),
    );
    let start = std::time::Instant::now();
    let status = loop {
        if let Some(st) = child
            .try_wait()
            .map_err(|e| fusion_config::path::os_error(&e, prog))?
        {
            break st;
        }
        if start.elapsed().as_secs_f64() > timeout {
            let _ = child.kill();
            let _ = child.wait();
            let shown = Py::List(cmd.iter().map(|c| s(c.as_str())).collect()).repr();
            return Err(fusion_config::PyError::new(
                "subprocess.TimeoutExpired",
                format!(
                    "Command '{shown}' timed out after {} seconds",
                    pycompat::float_repr(timeout).trim_end_matches(".0")
                ),
            ));
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    };
    let (out, err) = (
        out.join().unwrap_or_default(),
        err.join().unwrap_or_default(),
    );
    if status.success() {
        return Ok(());
    }
    let text = if err.is_empty() { out } else { err };
    let lines: Vec<&str> = pycompat::strip(&text).lines().collect();
    let name = fusion_config::path::PurePath::new(prog).name().to_string();
    #[cfg_attr(
        not(unix),
        expect(
            clippy::unnecessary_lazy_evaluations,
            reason = "a closure for Unix's signal"
        )
    )]
    let code = status.code().unwrap_or_else(|| {
        #[cfg(unix)]
        {
            use std::os::unix::process::ExitStatusExt as _;
            -status.signal().unwrap_or(0)
        }
        #[cfg(not(unix))]
        {
            -1
        }
    });
    Err(runtime_error(format!(
        "{name}: {}",
        lines
            .last()
            .map_or_else(|| format!("exit {code}"), |l| (*l).to_string())
    )))
}

struct Mend<'a> {
    api: &'a Api,
    cfg: &'a fusion_config::Settings,
}

impl Mend<'_> {
    fn path(p: &std::path::Path) -> String {
        p.to_string_lossy().into_owned()
    }

    /// `_ffmpeg(cfg, src, dst, af, rate)`.
    fn ffmpeg(
        &self,
        src: &std::path::Path,
        dst: &std::path::Path,
        af: &str,
        rate: Option<u32>,
    ) -> Result<()> {
        let ff = fusion_reads::tools::need_ffmpeg(&fusion_reads::py::str_or_empty(
            self.cfg.get("ffmpeg_path"),
        ))?;
        let mut cmd: Vec<String> = [
            ff.as_str(),
            "-nostdin",
            "-hide_banner",
            "-y",
            "-v",
            "error",
            "-i",
        ]
        .iter()
        .map(|x| (*x).to_string())
        .collect();
        cmd.extend([
            Mend::path(src),
            "-af".into(),
            af.into(),
            "-ac".into(),
            "1".into(),
        ]);
        if let Some(r) = rate {
            cmd.extend(["-ar".into(), r.to_string()]);
        }
        cmd.extend(["-c:a".into(), "pcm_s16le".into(), Mend::path(dst)]);
        run(&cmd, 900.0)
    }

    /// A restoration model's step (restore.py `run_steps`, as the original's repair runs it: the device
    /// setting, the cache beside the catalogue, the other arguments their defaults), in this program.
    fn model(&self, step: &str, src: &std::path::Path, dst: &std::path::Path) -> bool {
        if !available(self.api)
            .get_str(step)
            .is_some_and(|v| v.to_str().is_empty())
        {
            return false;
        }
        let cache = std::path::Path::new(&self.api.db_path())
            .parent()
            .map(|p| p.join("cache"))
            .unwrap_or_default();
        let device = match self.cfg.get("device") {
            Py::None => "auto".to_string(),
            v => v.to_str(),
        };
        let o = fusion_audio::restore::Options {
            device,
            cache,
            audiosep_dir: String::new(),
            bandwidth_hz: None,
            threads: 1,
            hum_hz: None,
        };
        fusion_audio::restore::run_steps(src, dst, &[step.to_string()], &o).is_ok()
    }

    /// `apply_step(cfg, step, src, dst, slow)`: one step with the best tool here; which did it ('' when skipped).
    fn step(
        &self,
        step: &str,
        src: &std::path::Path,
        dst: &std::path::Path,
        slow: f64,
    ) -> Result<String> {
        let cathar = which(self.api, self.cfg, "cathar");
        let hz = match fusion_reads::py::number(self.cfg.get("mains_hz")) {
            Some(x) if x != 0.0 => x.trunc() as i64,
            _ => 50,
        };
        let slow_g = fusion_reads::pyfmt::format(&Py::Float(slow), "g").unwrap_or_default();
        for t in custom(self.cfg) {
            let get = |k: &str| fusion_reads::py::get_or_none(&t, k).to_str();
            if get("step") == step {
                let cmd: Vec<String> = fusion_watch::shlex_split(&get("command"))
                    .into_iter()
                    .map(|x| {
                        x.replace("{in}", &Mend::path(src))
                            .replace("{out}", &Mend::path(dst))
                            .replace("{rate}", "48000")
                    })
                    .collect();
                run(&cmd, 3600.0)?;
                return Ok(get("name"));
            }
        }
        if !cathar.is_empty() {
            let args: Option<Vec<String>> = match step {
                "denoise" => Some(vec!["denoise".into(), "--wiener".into()]),
                "dehum" => Some(vec![
                    "dehum".into(),
                    "--freq".into(),
                    hz.to_string(),
                    "--adaptive".into(),
                ]),
                "declip" => Some(vec!["declip".into()]),
                "declick" => Some(vec!["declick".into()]),
                "dereverb" => Some(vec!["dereverb".into(), "--strength".into(), "2".into()]),
                "isolate" => Some(vec!["voiceisolate".into()]),
                "upscale" => Some(vec!["enhance".into(), "--rate".into(), "48000".into()]),
                "level" => Some(vec!["normalize".into(), "--target".into(), "-16".into()]),
                "slow" => Some(vec![
                    "tempo".into(),
                    "--factor".into(),
                    slow_g.clone(),
                    "--mode".into(),
                    "wsola".into(),
                ]),
                _ => None,
            };
            if let Some(a) = args {
                let mut cmd = vec![cathar.clone(), a[0].clone(), Mend::path(src)];
                cmd.extend(a[1..].iter().cloned());
                cmd.extend(["--out".into(), Mend::path(dst)]);
                run(&cmd, 900.0)?;
                return Ok("cathar".into());
            }
        }
        if step == "restore" {
            let am = which(self.api, self.cfg, "audiomaister");
            if !am.is_empty() {
                let mut cmd = vec![
                    am,
                    "--input_file".into(),
                    Mend::path(src),
                    "--output_file".into(),
                    Mend::path(dst),
                ];
                if self.cfg.get("device").to_str().starts_with("cuda") {
                    cmd.push("--accelerator=cuda".into());
                }
                run(&cmd, 3600.0)?;
                return Ok("audiomaister".into());
            }
            return Ok(if self.model("lavasr", src, dst) {
                "lavasr".into()
            } else {
                String::new()
            });
        }
        if step == "isolate" {
            if self.model("isolate", src, dst) {
                return Ok("isolate".into());
            }
            self.ffmpeg(
                src,
                dst,
                "highpass=f=100,lowpass=f=7000,agate=threshold=0.02:ratio=2",
                None,
            )?;
            return Ok("ffmpeg".into());
        }
        let dehum: Vec<String> = (1..5)
            .map(|k| format!("bandreject=f={}:width_type=h:w=4", hz * k))
            .collect();
        let filter = match step {
            "denoise" => "afftdn=nr=18:nf=-40:tn=1".to_string(),
            "dehum" => dehum.join(","),
            "declip" => "adeclip".into(),
            "declick" => "adeclick".into(),
            "upscale" => "aresample=48000:resampler=soxr".into(),
            "level" => "loudnorm=I=-16:TP=-1.5:LRA=11".into(),
            "slow" => format!("atempo={slow_g}"),
            _ => return Ok(String::new()), // dereverb has no ffmpeg fallback
        };
        self.ffmpeg(src, dst, &filter, (step == "upscale").then_some(48000))?;
        Ok("ffmpeg".into())
    }

    /// `transcribe_clip(cfg, wav, language)`: the same whisper.cpp model on one clip.
    fn transcribe(
        &self,
        wav: &std::path::Path,
        language: &str,
    ) -> Result<Vec<fusion_reads::text::Seg>> {
        let out = wav.with_extension("");
        let get = |k: &str| self.cfg.get(k).to_str();
        let lang = if language.is_empty() {
            get("language")
        } else {
            language.to_string()
        };
        // the whisper.cpp in this program, unless whisper-cli is asked for (WHISPER_ENGINE=program)
        let program = fusion_config::brand::var("WHISPER_ENGINE")
            .is_some_and(|v| v.trim().eq_ignore_ascii_case("program"));
        if let Some(hear) = HEAR.get().filter(|_| !program) {
            return hear(self.cfg, wav, &lang);
        }
        let mut cmd = vec![
            get("whisper_bin"),
            "-m".into(),
            get("model"),
            "-l".into(),
            lang,
            "-t".into(),
            get("threads"),
            "-bs".into(),
            get("beam_size"),
            "-np".into(),
            "-otxt".into(),
            "-oj".into(),
            "-of".into(),
            Mend::path(&out),
            "-mc".into(),
            "0".into(),
        ];
        cmd.extend(fusion_watch::shlex_split(&fusion_reads::py::str_or_empty(
            self.cfg.get("whisper_args"),
        )));
        cmd.extend(["-f".into(), Mend::path(wav)]);
        run(&cmd, 1800.0)?;
        fusion_reads::text::read_whisper_output(&Mend::path(&out))
    }

    /// `repair_clip(cfg, source, seg, steps, language, work)`: the line's clip cleaned and heard again.
    fn clip(
        &self,
        source: &str,
        seg: &Dict,
        steps: &[String],
        language: &str,
        work: &std::path::Path,
    ) -> Result<Dict> {
        let (pad, slow) = (0.4, 0.85);
        let num = |k: &str| -> Result<f64> {
            let v = seg.get_str(k).cloned().unwrap_or(Py::None);
            fusion_reads::py::number(&v).ok_or_else(|| {
                fusion_config::PyError::new(
                    "TypeError",
                    format!(
                        "float() argument must be a string or a real number, not '{}'",
                        v.type_name()
                    ),
                )
            })
        };
        let (t0, t1) = (num("t0")?, num("t1")?);
        let idx = seg.get_str("idx").map(Py::to_str).unwrap_or_default();
        let start = (t0 - pad).max(0.0);
        let clip = work.join(format!("l{idx}.wav"));
        let ff = fusion_reads::tools::need_ffmpeg(&fusion_reads::py::str_or_empty(
            self.cfg.get("ffmpeg_path"),
        ))?;
        run(
            &[
                ff,
                "-nostdin".into(),
                "-hide_banner".into(),
                "-y".into(),
                "-v".into(),
                "error".into(),
                "-ss".into(),
                format!("{:.3}", start.max(0.0)),
                "-to".into(),
                format!("{:.3}", t1 + pad),
                "-i".into(),
                source.into(),
                "-vn".into(),
                "-ac".into(),
                "1".into(),
                "-ar".into(),
                "48000".into(),
                "-c:a".into(),
                "pcm_s16le".into(),
                Mend::path(&clip),
            ],
            900.0,
        )?;
        let (mut used, mut cur) = (Vec::<String>::new(), clip);
        for (i, step) in steps.iter().enumerate() {
            let nxt = work.join(format!("l{idx}.{i}.{step}.wav"));
            let tool = self.step(step, &cur, &nxt, slow)?;
            if !tool.is_empty() && nxt.is_file() {
                used.push(format!("{step}:{tool}"));
                cur = nxt;
            }
        }
        let fin = work.join(format!("l{idx}.final.wav"));
        self.ffmpeg(&cur, &fin, "anull", Some(16000))?;
        let factor = if used.iter().any(|u| u.starts_with("slow:")) {
            slow
        } else {
            1.0
        };
        let stretch = if factor == 1.0 { 1.0 } else { 1.0 / factor };
        let (lo, hi) = ((t0 - start) * stretch, (t1 - start) * stretch);
        let keep: Vec<String> = self
            .transcribe(&fin, language)?
            .into_iter()
            .filter(|(a, b, _)| match (a, b) {
                (Some(a), Some(b)) => {
                    (b.min(hi) - a.max(lo)) > 0.25 * f64::max(0.01, f64::min(b - a, hi - lo))
                }
                _ => true,
            })
            .map(|(_, _, t)| t)
            .collect();
        let text = keep
            .join(" ")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        let mut out = Dict::new();
        out.insert(s("text"), s(text));
        out.insert(s("steps"), fusion_reads::py::strs(&used));
        out.insert(s("clip"), s(Mend::path(&cur)));
        Ok(out)
    }
}

/// `Path(d).rglob("*.wav")`.
fn walk_wavs(d: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    let mut todo = vec![d.to_path_buf()];
    while let Some(dir) = todo.pop() {
        for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() {
                todo.push(p);
            } else if p.extension().is_some_and(|x| x == "wav") {
                out.push(p);
            }
        }
    }
    out
}

/// `repair(store, cfg, media_id, idxs, steps, progress, backups=...)`: the garbled lines (all found, or idxs)
/// cleaned and heard again; a line changes only when its new words read clearly better (one History batch).
/// `backups`: other recordings of the same moment (other microphones): CleanTake mends the main one from them
/// first, and the lines are heard again from its mix.
pub fn repair_lines(
    api: &Api,
    st: &Arc<fusion_catalogue::Store>,
    mid: i64,
    idxs: &[i64],
    steps: &[String],
    progress: &dyn Fn(Py),
    backups: &[String],
) -> Result<Py> {
    use fusion_reads::{db, repair as R};
    let cfg = api.cfg()?;
    let Some(m) = db::one(
        st,
        "SELECT m.path, m.remote, r.language FROM media m LEFT JOIN results r ON r.media_id = m.id WHERE m.id = ?",
        &[fusion_reads::py::int(mid)],
    )?
    else {
        return Err(fusion_config::PyError::new(
            "LookupError",
            "no such recording",
        ));
    };
    let mp = Py::Dict(m.clone());
    let mut src = fusion_reads::py::get_or_none(&mp, "path").to_str();
    fusion_reads::vault::refuse(&src)?;
    if !std::path::Path::new(&src).is_file() {
        let remote = fusion_reads::py::get_or_none(&mp, "remote");
        if !remote.truthy() {
            return Err(fusion_config::PyError::new(
                "ValueError",
                "the recording's file isn't here, so its audio can't be repaired",
            ));
        }
        let home = fusion_reads::api::home(api);
        let c = fusion_reads::storage::Ctx {
            cfg: &cfg,
            env: &api.env,
            home: &home,
        };
        src = fusion_reads::storage::fetch(&c, &remote.to_str(), None, None)?
            .to_string_lossy()
            .into_owned();
    }
    let mut steps: Vec<String> = steps.to_vec();
    if steps.is_empty() {
        steps = DEFAULT_STEPS.iter().map(|x| (*x).to_string()).collect();
    }
    steps.retain(|x| STEPS.contains(&x.as_str()));
    let mut mended: Option<std::path::PathBuf> = None;
    if !backups.is_empty() {
        let ct = which(api, &cfg, "cleantake");
        if ct.is_empty() {
            return Err(fusion_config::PyError::new(
                "ValueError",
                "repairing from other microphones needs CleanTake (github.com/pavangupta352/cleantake)",
            ));
        }
        let dir = fusion_reads::files_api::mkdtemp("pytts_cleantake_")?;
        let out_dir = dir.join("export");
        mended = Some(dir);
        let mut cmd = vec![ct, "repair".to_string(), src.clone()];
        cmd.extend(backups.iter().cloned());
        cmd.extend(
            [
                "--output",
                &Mend::path(&out_dir),
                "--accept-confident",
                "--min-confidence",
                "0.9",
            ]
            .map(String::from),
        );
        let ran = run(&cmd, 7200.0);
        if let Err(e) = ran {
            if let Some(d) = &mended {
                let _ = std::fs::remove_dir_all(d);
            }
            return Err(e);
        }
        // the mix (or the repaired file) first, then the biggest
        let mut wavs: Vec<(bool, std::cmp::Reverse<u64>, String)> = walk_wavs(&out_dir)
            .into_iter()
            .map(|p| {
                let name = p
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let size = std::fs::metadata(&p).map_or(0, |m| m.len());
                (
                    !name.contains("mix") && !name.contains("repair"),
                    std::cmp::Reverse(size),
                    Mend::path(&p),
                )
            })
            .collect();
        wavs.sort();
        if let Some((_, _, first)) = wavs.into_iter().next() {
            src = first;
        }
    }
    let vocab = R::vocabulary(st)?;
    let found: Vec<Dict> = if idxs.is_empty() {
        match R::garbled(st, mid, 0.45)? {
            Py::List(v) => v
                .into_iter()
                .filter_map(|x| if let Py::Dict(d) = x { Some(d) } else { None })
                .collect(),
            _ => Vec::new(),
        }
    } else {
        let q = format!(
            "SELECT idx, t0, t1, text FROM segments WHERE media_id = ? AND idx IN ({})",
            vec!["?"; idxs.len()].join(", ")
        );
        let mut args = vec![fusion_reads::py::int(mid)];
        args.extend(db::ints(idxs));
        db::all(st, &q, &args)?
            .into_iter()
            .filter(|r| !matches!(r.get_str("t0"), None | Some(Py::None)))
            .map(|mut r| {
                let text = fusion_reads::py::str_or_empty(r.get_str("text").unwrap_or(&Py::None));
                r.insert(s("score"), Py::Float(R::score(&text, &vocab).0));
                r
            })
            .collect()
    };
    let language = pycompat::lower(&fusion_reads::py::str_or_empty(
        fusion_reads::py::get_or_none(&mp, "language"),
    ));
    let lang = match language.as_str() {
        "roman-urdu" | "urdu" => "ur".to_string(),
        "english" => "en".to_string(),
        "mixed" => "auto".to_string(),
        // (its first part: Whisper's languages have no script or region)
        l => fusion_reads::lang::tag(l)
            .and_then(|t| t.split('-').next().map(str::to_string))
            .unwrap_or_else(|| cfg.get("language").to_str()),
    };
    let total = found.len();
    let n_py = |n: usize| fusion_reads::py::int(i64::try_from(n).unwrap_or(0));
    let note = |done: usize| {
        progress(dict([
            ("type", s("progress")),
            ("step", s("repairing")),
            ("done", n_py(done)),
            ("total", n_py(total)),
        ]));
    };
    let work = std::env::temp_dir().join(format!(
        "pytts_repair_{}_{}",
        std::process::id(),
        fastrand_u64()
    ));
    std::fs::create_dir_all(&work)
        .map_err(|e| fusion_config::path::os_error(&e, &work.to_string_lossy()))?;
    let mend = Mend { api, cfg: &cfg };
    let (mut results, mut changes) = (Vec::new(), Vec::new());
    for (n, seg) in found.iter().enumerate() {
        note(n);
        let before = seg.get_str("text").cloned().unwrap_or(Py::None);
        let idx = seg.get_str("idx").cloned().unwrap_or(Py::None);
        let got = match mend.clip(&src, seg, &steps, &lang, &work) {
            Ok(g) => g,
            Err(e) => {
                results.push(dict([
                    ("idx", idx),
                    ("before", before),
                    ("error", s(e.message)),
                ]));
                continue;
            }
        };
        let text = got.get_str("text").map(Py::to_str).unwrap_or_default();
        let (after, _) = R::score(&text, &vocab);
        let was =
            fusion_reads::py::number(seg.get_str("score").unwrap_or(&Py::None)).unwrap_or(0.0);
        let better =
            !text.is_empty() && Some(&s(text.as_str())) != Some(&before) && after <= was - 0.15;
        results.push(dict([
            ("idx", idx.clone()),
            ("before", before),
            ("after", s(text.as_str())),
            (
                "before_score",
                seg.get_str("score").cloned().unwrap_or(Py::None),
            ),
            ("after_score", Py::Float(after)),
            ("kept", Py::Bool(better)),
            (
                "steps",
                got.get_str("steps")
                    .cloned()
                    .unwrap_or(Py::List(Vec::new())),
            ),
        ]));
        if better {
            let mut c = Dict::new();
            c.insert(s("idx"), idx);
            c.insert(s("text"), s(text));
            changes.push(c);
        }
    }
    let _ = std::fs::remove_dir_all(&work);
    if let Some(d) = &mended {
        let _ = std::fs::remove_dir_all(d);
    }
    if !changes.is_empty() {
        fusion_reads::versions::apply_changes(
            st,
            mid,
            &changes,
            "repair",
            "repair of garbled lines",
        )?;
    }
    note(total);
    Ok(dict([
        ("lines", Py::List(results)),
        ("changed", n_py(changes.len())),
        ("steps", fusion_reads::py::strs(&steps)),
    ]))
}

fn fastrand_u64() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| {
            u64::try_from(d.as_nanos() % u128::from(u64::MAX)).unwrap_or(0)
        })
}

/// `int(x)` of each, as the handler reads idxs.
fn ints_of(v: Option<&Py>) -> Result<Vec<i64>> {
    fusion_reads::py::iter_or_empty(v.filter(|x| x.truthy()))?
        .iter()
        .map(|x| {
            fusion_reads::py::py_int(x).map_err(|e| fusion_config::PyError::parse(&e, "ValueError"))
        })
        .collect()
}

/// POST /api/files/{id}/repair (meta_api.py `repair`, `start_repair`).
fn start(api: &Arc<Api>, req: &fusion_reads::api::Request) -> Result<Reply> {
    use fusion_config::settings as S;
    let d = req.json()?;
    if d.get_str("always").is_some_and(Py::truthy) {
        // "repair them, and from now on without asking"
        S::set_config_values(&dict([("repair_garbled", s("auto"))]), &api.paths)?;
        crate::server_api::reload(api)?;
    }
    let mid = req.int_param("id")?;
    let idxs = ints_of(d.get_str("idxs"))?;
    let given: Vec<String> =
        fusion_reads::py::iter_or_empty(d.get_str("steps").filter(|x| x.truthy()))?
            .iter()
            .map(fusion_reads::graph::pstr)
            .collect();
    let cfg = api.cfg()?;
    let steps = if given.is_empty() {
        fusion_reads::py::str_or_empty(cfg.get("repair_steps"))
            .split(',')
            .filter(|x| STEPS.contains(x))
            .map(String::from)
            .collect()
    } else {
        given
    };
    let a = api.clone();
    let work: fusion_reads::jobs::Work = Arc::new(move |job: &Arc<fusion_reads::jobs::Job>| {
        let st = a.store()?;
        let res = repair_lines(&a, &st, mid, &idxs, &steps, &|ev| job.add(ev), &[])?;
        let lines = match fusion_reads::py::get_or_none(&res, "lines") {
            Py::List(v) => v.len(),
            _ => 0,
        };
        a.log(
            &st,
            fusion_reads::activity::Entry::new("edit")
                .media(mid)
                .detail(dict([
                    (
                        "repaired",
                        fusion_reads::py::get_or_none(&res, "changed").clone(),
                    ),
                    (
                        "lines",
                        fusion_reads::py::int(i64::try_from(lines).unwrap_or(0)),
                    ),
                ])),
        );
        Ok(res)
    });
    let job = fusion_reads::jobs::new_job(api, "repair", "Repairing garbled lines", work);
    Ok(Reply::ok(dict([("job", s(job.id.as_str()))])))
}

/// POST /api/repair/tools/install: cathar (cargo), as a job. AudiomAIster (Python) is refused: Fusion runs no
/// Python (unit SB).
fn install(api: &Arc<Api>, req: &fusion_reads::api::Request) -> Result<Reply> {
    let d = req.json()?;
    let tool = match d.get_str("tool") {
        Some(v) if v.truthy() => fusion_reads::graph::pstr(v),
        _ => String::new(),
    };
    let cmd: Vec<String> = if tool == "cathar" {
        let on_path = std::env::split_paths(&api.env.get("PATH").unwrap_or_default().to_string())
            .map(|d| d.join("cargo"))
            .find(|p| executable(p));
        let home = api.env.get("HOME").unwrap_or_default().to_string();
        let cargo = on_path.unwrap_or_else(|| {
            std::path::Path::new(&home)
                .join(".cargo")
                .join("bin")
                .join("cargo")
        });
        if !cargo.is_file() {
            return Err(fusion_config::PyError::new(
                "ValueError",
                "cathar is built with Rust's cargo, which isn't here: install Rust from https://rustup.rs \
                 (curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh), then try again",
            ));
        }
        vec![
            cargo.to_string_lossy().into_owned(),
            "install".into(),
            "cathar-cli".into(),
        ]
    } else if tool == "audiomaister" {
        // AudiomAIster is a Python program, and Fusion runs no Python (the single binary, unit SB): it's
        // used when it's already on this computer, never installed from here
        return Err(fusion_config::PyError::new(
            "ValueError",
            "AudiomAIster is a Python program, and Fusion doesn't install Python programs. Fusion uses it if \
             it's already on this computer (or set its path in repair_tools); otherwise Restore uses the built-in model",
        ));
    } else {
        return Err(fusion_config::PyError::new(
            "ValueError",
            "Fusion installs cathar only; add other tools as repair_tools",
        ));
    };
    let t = tool.clone();
    let work: fusion_reads::jobs::Work = Arc::new(move |job: &Arc<fusion_reads::jobs::Job>| {
        use std::io::BufRead as _;
        let mut child = std::process::Command::new(&cmd[0])
            .args(&cmd[1..])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .map_err(|e| fusion_config::path::os_error(&e, &cmd[0]))?;
        // stderr into the same lines (the original reads them as one stream)
        let err = child.stderr.take().map(|e| {
            let j = job.clone();
            std::thread::spawn(move || {
                for line in std::io::BufReader::new(e)
                    .lines()
                    .map_while(std::result::Result::ok)
                {
                    let line: String = line.trim_end().chars().take(300).collect();
                    j.add(dict([("type", s("log")), ("message", s(line))]));
                }
            })
        });
        if let Some(out) = child.stdout.take() {
            for line in std::io::BufReader::new(out)
                .lines()
                .map_while(std::result::Result::ok)
            {
                let line: String = line.trim_end().chars().take(300).collect();
                job.add(dict([("type", s("log")), ("message", s(line))]));
            }
        }
        if let Some(e) = err {
            let _ = e.join();
        }
        let status = child
            .wait()
            .map_err(|e| fusion_config::path::os_error(&e, &cmd[0]))?;
        if !status.success() {
            return Err(runtime_error(format!(
                "{} failed (exit {})",
                cmd.iter().take(3).cloned().collect::<Vec<_>>().join(" "),
                status.code().unwrap_or(-1)
            )));
        }
        Ok(dict([("tool", s(t.as_str()))]))
    });
    let job = fusion_reads::jobs::new_job(api, "install", &format!("Installing {tool}"), work);
    Ok(Reply::ok(dict([("job", s(job.id.as_str()))])))
}

/// The repair routes that start work: a recording's lines, the tools installed.
pub fn route_jobs(
    api: &Arc<Api>,
    route: &str,
    req: &fusion_reads::api::Request,
) -> Option<Result<Reply>> {
    Some(match route {
        "POST /api/files/{id}/repair" => start(api, req),
        "POST /api/repair/tools/install" => install(api, req),
        _ => return None,
    })
}
