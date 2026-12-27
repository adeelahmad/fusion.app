//! `pytts doctor` (commands.py's `doctor`): what this machine has of what pytts runs on, line for line
//! and key for key as the original reports it, but checking what this program uses. The original's
//! pip packages are part of it (Silero VAD and CAM++ on ONNX Runtime, GTCRN through sherpa-onnx,
//! inaVAMOS and the translator on candle, the restoration extras as cathar's DSP, whisper.cpp linked in
//! through whisper-rs, macmon for Apple Silicon's clocks), so:
//!
//! - `python` / `executable` / `environment`: always None. Fusion runs no Python (the single binary, unit
//!   SB); the keys stay so the report keeps the original's shape.
//! - `outside` (new): the programs outside the binary Fusion can still call, where each is and what it's
//!   for. Unit SB's measure: when it's done this lists nothing Fusion needs.
//! - `torch`: not used; what runs the original's PyTorch models here (candle) and on which device.
//! - `onnxruntime`: the library this program loads (fusion_ml::library: ORT_DYLIB_PATH, PYTTS_ORT_LIB, the
//!   Python environment's onnxruntime, a system install), its version from the file's name, the
//!   provider it runs with (the CPU's) and, new, `library`: where it is, or "built in" when fusion_ml
//!   runs on the ONNX Runtime linked in with sherpa-onnx (its version then from ONNX Runtime itself).
//! - `whisper_cli`: whisper.cpp is built in unless PYTTS_WHISPER_ENGINE=program (then whisper_bin must
//!   be there); `engine` (new) says which.
//! - `translator`: the files the Rust translator reads (export/model.pt, export/tokenizer_joint.json),
//!   not serve.py.
//! - `features`: vad and voice need ONNX Runtime (and voice its model); classify, gtcrn, isolate, lavasr,
//!   vocals and soc are built in; pyannote and audiosep aren't in this build.

use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use fusion_config::path::PurePath;
use fusion_reads::py::str_or_empty;
use pycompat::{Dict, Py};

use crate::common::{self as C, Ctx, Done, d, s};
use crate::listen::{fix_path, which};

/// voice.py's MODEL_FILE: the CAM++ model a default run fetches.
pub const MODEL_FILE: &str = "wespeaker_en_voxceleb_CAM++.onnx";

/// `settings.CACHE_DIR`: PYTTS_CACHE, else the home's cache folder.
pub fn cache_dir(ctx: &Ctx) -> PurePath {
    match ctx.env.non_empty("PYTTS_CACHE") {
        Some(c) => PurePath::new(c)
            .expanduser(&ctx.env)
            .unwrap_or_else(|_| PurePath::new(c)),
        None => ctx.paths.home.join("cache"),
    }
}

/// What a program printed, as `subprocess.run(cmd, capture_output=True, text=True, timeout=...)` gives
/// it; None when it couldn't start or ran past the limit (then it's killed).
pub fn output_within(cmd: &[&str], limit: Duration) -> Option<(i32, String, String)> {
    let (program, rest) = cmd.split_first()?;
    let mut child = Command::new(program)
        .args(rest)
        .env("PATH", fusion_reads::tools::path())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .ok()?;
    let until = Instant::now() + limit;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() < until => std::thread::sleep(Duration::from_millis(10)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let out = child.wait_with_output().ok()?;
    let text = |b: &[u8]| String::from_utf8_lossy(b).replace("\r\n", "\n");
    Some((
        out.status.code().unwrap_or(-1),
        text(&out.stdout),
        text(&out.stderr),
    ))
}

/// `_version_of(cmd)`: the first line a program prints about itself (100 characters at most).
fn version_of(cmd: &[&str]) -> String {
    let Some((_, out, err)) = output_within(cmd, Duration::from_secs(20)) else {
        return String::new();
    };
    let said = if out.is_empty() { err } else { out };
    pycompat::splitlines(pycompat::strip(&said))
        .first()
        .map(|l| l.chars().take(100).collect())
        .unwrap_or_default()
}

/// The programs outside the binary Fusion can still call (unit SB moves each inside, makes it a pinned
/// download, or keeps it opt-in): the name, what it's for, and whether Fusion needs it or it's opt-in.
pub const OUTSIDE: [(&str, &str, bool); 5] = [
    (
        "ffmpeg",
        "video, and the audio formats Fusion doesn't decode itself (downloaded on first use)",
        true,
    ),
    ("ffprobe", "a file's streams and tags", false),
    ("rclone", "remote folders", false),
    ("untrunc", "repairing cut-off recordings", false),
    ("cloudflared", "remote access to the MCP server", false),
];

/// Where each outside program is (`ffmpeg_path` for ffmpeg), as `outside` reports it.
pub fn outside(ffmpeg_setting: &str) -> Dict {
    let mut out = Dict::new();
    for (name, what, needed) in OUTSIDE {
        let at = match name {
            "ffmpeg" => fusion_reads::tools::find(name, ffmpeg_setting),
            "untrunc" => fusion_audio::tools::untrunc_exe(),
            _ => fusion_reads::tools::find(name, ""),
        };
        out.insert(
            s(name),
            Py::Dict(d(vec![
                ("path", at.map_or(Py::None, s)),
                ("for", s(what)),
                ("needed", Py::Bool(needed)),
            ])),
        );
    }
    out
}

/// `outside`'s line: each program found, then those not here.
fn outside_line(out: &Dict) -> String {
    let (mut here, mut not) = (Vec::new(), Vec::new());
    for (name, v) in out.iter() {
        let found = matches!(v, Py::Dict(x) if matches!(x.get_str("path"), Some(Py::Str(_))));
        if found {
            here.push(name.to_str());
        } else {
            not.push(name.to_str());
        }
    }
    let list = |v: &[String]| {
        if v.is_empty() {
            "none".to_string()
        } else {
            v.join(", ")
        }
    };
    format!(
        "outside the binary: {} here; {} not here",
        list(&here),
        list(&not)
    )
}

/// The models Fusion uses on its own (fusion-ml `models`): each one's use, licence and where it comes from.
pub fn models() -> Py {
    use fusion_ml::models::{MODELS, Source};
    Py::List(
        MODELS
            .iter()
            .map(|m| {
                let from = match m.source {
                    Source::Inside => "inside the binary".to_string(),
                    Source::Download { url, .. } => url.to_string(),
                    Source::Elsewhere { pinned_in } => pinned_in.to_string(),
                };
                Py::Dict(d(vec![
                    ("id", s(m.id)),
                    ("for", s(m.what)),
                    ("licence", s(m.licence)),
                    ("licence_url", s(m.licence_url)),
                    ("from", s(&from)),
                ]))
            })
            .collect(),
    )
}

/// `models`' line: each model and its licence, short.
fn models_line() -> String {
    let each: Vec<String> = fusion_ml::models::MODELS
        .iter()
        .map(|m| {
            let short = m.licence.split([' ', ':']).next().unwrap_or(m.licence);
            format!("{} {short}", m.id)
        })
        .collect();
    format!("model licences: {}", each.join(" · "))
}

/// Where ONNX Runtime comes from when no library on this machine is loaded: the one linked into this
/// program with sherpa-onnx.
pub const BUILT_IN_RUNTIME: &str = "built in (linked with sherpa-onnx)";

/// ONNX Runtime as this program loads it: (the library, and the version its name gives) or why it
/// can't; the built-in one (and its own version) when fusion_ml runs without a library from this machine.
pub fn onnx_runtime() -> Result<(String, Option<String>), String> {
    match fusion_ml::environment() {
        Ok(_) => Ok(match fusion_ml::loaded_library() {
            Some(p) => {
                let lib = p.to_string_lossy().into_owned();
                let version = version_in_name(&lib).or_else(fusion_ml::loaded_version);
                (lib, version)
            }
            None => (BUILT_IN_RUNTIME.to_string(), fusion_ml::built_in_version()),
        }),
        Err(e) => Err(e.0),
    }
}

/// The version in a library's file name (the link's target when it's a link): libonnxruntime.so.1.22.0,
/// libonnxruntime.1.22.0.dylib.
fn version_in_name(lib: &str) -> Option<String> {
    let real = std::fs::canonicalize(lib).unwrap_or_else(|_| Path::new(lib).to_path_buf());
    let name = real.file_name()?.to_string_lossy().into_owned();
    let start = name.find(|c: char| c.is_ascii_digit())?;
    let run: String = name[start..]
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .collect();
    let v = run.trim_end_matches('.');
    (v.matches('.').count() >= 2).then(|| v.to_string())
}

fn is_file(p: &str) -> bool {
    fusion_config::path::is_file(p)
}

fn size_of(p: &str) -> f64 {
    std::fs::metadata(p).map_or(0.0, |m| m.len() as f64)
}

/// The machine is Apple Silicon (bootstrap.apple_silicon).
pub fn apple_silicon() -> bool {
    cfg!(all(target_os = "macos", target_arch = "aarch64"))
}

/// The features a run can use, each "ok" or what's missing (with the original's names and order).
fn features(
    ctx: &Ctx,
    cfg: &fusion_config::Settings,
    ort: &Result<(String, Option<String>), String>,
) -> Dict {
    let t = |k: &str| str_or_empty(cfg.get(k));
    let onnx = match ort {
        Ok(_) => "ok".to_string(),
        Err(why) => why.clone(),
    };
    let mut feats = Dict::new();
    let mut put = |k: &str, v: String| {
        feats.insert(s(k), s(v));
    };
    put("vad", onnx.clone());
    put("classify", "ok".into());
    let vm = if t("voice_model").is_empty() {
        cache_dir(ctx).join("models").join(MODEL_FILE)
    } else {
        PurePath::new(&t("voice_model"))
    };
    let mut voice = onnx;
    if voice == "ok" && !is_file(&vm.to_string()) {
        voice = format!("model not downloaded yet ({vm}) -> fusion setup models");
    }
    if t("diarize") == "off" {
        voice.push_str("  (diarize: off in your settings)");
    }
    put("voice", voice);
    put("gtcrn", "ok".into());
    put(
        "isolate",
        "ok (built in: cathar's voice isolation, not Inworld's model)".into(),
    );
    put(
        "lavasr",
        "ok (built in: cathar's bandwidth extension, not LavaSR)".into(),
    );
    put(
        "vocals",
        "ok (built in: cathar's voice isolation, not Demucs)".into(),
    );
    put(
        "pyannote",
        "not in this build: speaker turns come from CAM++ clustering".into(),
    );
    put("audiosep", fusion_audio::restore::AUDIOSEP_MISSING.into());
    if apple_silicon() {
        put("soc", "ok (built in: macmon)".into());
    }
    feats
}

pub fn doctor(ctx: &Ctx, argv: &[String]) -> Done {
    let p = C::parser(
        "doctor",
        "Check this machine: Python, GPU, tools, models, optional features, catalogue.",
    );
    let ns = C::parse(&p, argv, ctx)?;
    let cfg = C::settings(ctx, &ns, &[])?;
    fix_path();
    let t = |k: &str| str_or_empty(cfg.get(k));
    let config_file = ctx.paths.config_file().to_string();
    let opt = |v: Option<&String>| v.map_or(Py::None, s);
    // no Python: Fusion is one binary (unit SB); the keys stay, as the original's report has them
    let mut rep = d(vec![
        ("pytts", s(fusion_config::VERSION)),
        ("python", Py::None),
        ("executable", Py::None),
        ("environment", Py::None),
        ("home", s(ctx.paths.home.to_string())),
        ("root", cfg.get("root").clone()),
        ("device", cfg.get("device").clone()),
    ]);
    let models_on = fusion_candle::device_name(&fusion_candle::pick_device(&t("device"), true));
    let torch = format!("not used (candle: {models_on})");
    rep.insert(s("torch"), s(&torch));
    let ort = onnx_runtime();
    let onnx_line = match &ort {
        Ok((lib, version)) => {
            rep.insert(
                s("onnxruntime"),
                Py::Dict(d(vec![
                    ("version", opt(version.as_ref())),
                    ("providers", Py::List(vec![s("CPUExecutionProvider")])),
                    ("library", s(lib)),
                ])),
            );
            "CPUExecutionProvider".to_string()
        }
        Err(_) => {
            rep.insert(s("onnxruntime"), s("not installed"));
            "not installed".to_string()
        }
    };
    let tools = fusion_audio::tool_report(&t("ffmpeg_path"));
    let found = |which: &str, k: &str| -> Option<String> {
        match tools.get_str(which) {
            Some(Py::Dict(x)) => match x.get_str(k) {
                Some(Py::Str(v)) => Some(v.clone()),
                _ => None,
            },
            _ => None,
        }
    };
    let ff = found("ffmpeg", "path");
    let how = found("ffmpeg", "how").unwrap_or_default();
    rep.insert(
        s("ffmpeg"),
        Py::Dict(d(vec![
            ("path", opt(ff.as_ref())),
            ("found", s(&how)),
            (
                "version",
                s(ff.as_deref()
                    .map_or(String::new(), |f| version_of(&[f, "-version"]))),
            ),
            ("ffprobe", opt(found("ffprobe", "path").as_ref())),
        ])),
    );
    let engine_program = ctx
        .env
        .get("PYTTS_WHISPER_ENGINE")
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("program"));
    let whisper_bin = t("whisper_bin");
    let whisper_ok = !engine_program || is_file(&whisper_bin);
    rep.insert(
        s("whisper_cli"),
        Py::Dict(d(vec![
            ("path", cfg.get("whisper_bin").clone()),
            ("ok", Py::Bool(whisper_ok)),
            (
                "engine",
                s(if engine_program {
                    "program"
                } else {
                    "built in"
                }),
            ),
        ])),
    );
    let model = t("model");
    let model_file = is_file(&model);
    // the default model (or turbo), downloaded already or with the first transcription
    let own = fusion_config::speech_model::own(&model).filter(|_| !model_file);
    let own_here = own.and_then(|_| {
        fusion_config::speech_model::here(&model, &fusion_config::speech_model::cache_dir())
    });
    let model_ok = model.starts_with("hf:") || model_file;
    rep.insert(
        s("model"),
        Py::Dict(d(vec![
            ("path", cfg.get("model").clone()),
            ("ok", Py::Bool(model_ok)),
            (
                "mb",
                if model_file {
                    C::int((size_of(&model) / 1e6).round_ties_even() as i64)
                } else {
                    Py::None
                },
            ),
        ])),
    );
    let tr = PurePath::new(&t("translator_dir")).to_string();
    let tr_ok = fusion_pipeline::preflight::translator_ready(&cfg).is_empty();
    rep.insert(
        s("translator"),
        Py::Dict(d(vec![("dir", s(&tr)), ("ok", Py::Bool(tr_ok))])),
    );
    let feats = features(ctx, &cfg, &ort);
    rep.insert(s("features"), Py::Dict(feats.clone()));
    let db = t("db");
    let db_mb = if !db.is_empty() && is_file(&db) {
        Some(pycompat::round_float(size_of(&db) / 1e6, 1))
    } else {
        None
    };
    rep.insert(
        s("db"),
        Py::Dict(d(vec![
            ("path", cfg.get("db").clone()),
            ("mb", db_mb.map_or(Py::None, Py::Float)),
        ])),
    );
    let config = if is_file(&config_file) {
        config_file.clone()
    } else {
        format!("{config_file} (none; fusion config --init)")
    };
    rep.insert(s("config"), s(&config));
    let on_path = which("pytts");
    rep.insert(s("on_path"), opt(on_path.as_ref()));
    let programs = outside(&t("ffmpeg_path"));
    rep.insert(s("outside"), Py::Dict(programs.clone()));
    rep.insert(s("models"), models());

    let first = format!("Fusion {} · one binary, no Python", fusion_config::VERSION);
    let whisper_line = if engine_program {
        format!(
            "whisper.cpp: {whisper_bin} {}",
            if whisper_ok {
                "ok"
            } else {
                "MISSING -> fusion setup whisper"
            }
        )
    } else {
        "whisper.cpp: built in (whisper-rs) ok".to_string()
    };
    let mut lines = vec![
        first,
        format!(
            "device: {} · torch: {torch} · onnxruntime: {onnx_line}",
            cfg.get("device").to_str()
        ),
        format!(
            "ffmpeg: {}",
            match &ff {
                Some(f) => format!("{f} ({how})"),
                None => format!("MISSING - {}", fusion_reads::tools::ffmpeg_missing()),
            }
        ),
        whisper_line,
        format!(
            "model: {model} {}",
            if model_ok || own_here.is_some() {
                "ok".to_string()
            } else if let Some(o) = own {
                format!(
                    "not here yet: {} ({}) downloads with the first transcription",
                    o.file, o.size
                )
            } else {
                format!("MISSING -> set model: in {config_file}")
            }
        ),
        format!(
            "translator: {tr} {}",
            if tr_ok {
                "ok"
            } else {
                "not found (translation off)"
            }
        ),
    ];
    for (f, v) in feats.iter() {
        lines.push(format!("  {:<9} {}", f.to_str(), v.to_str()));
    }
    lines.push(format!(
        "catalogue: {}{}",
        if db.is_empty() { "off" } else { &db },
        db_mb.map_or(String::new(), |mb| format!(
            " ({} MB)",
            pycompat::float_repr(mb)
        ))
    ));
    lines.push(format!("config: {config}"));
    lines.push(outside_line(&programs));
    lines.push(models_line());
    lines.push(format!(
        "on PATH: {}",
        on_path.as_deref().unwrap_or("no (fusion install)")
    ));
    C::out(&ns, &Py::Dict(rep), &lines.join("\n"));
    Ok(if whisper_ok && model_ok && ff.is_some() {
        0
    } else {
        1
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_library_names_its_version() {
        assert_eq!(
            version_in_name("/x/libonnxruntime.so.1.32.0").as_deref(),
            Some("1.32.0")
        );
        assert_eq!(
            version_in_name("/opt/homebrew/lib/libonnxruntime.1.22.0.dylib").as_deref(),
            Some("1.22.0")
        );
        assert_eq!(version_in_name("C:/ort/onnxruntime.dll"), None);
        assert_eq!(version_in_name("/x/libonnxruntime.so"), None);
    }

    #[test]
    fn outside_programs_are_listed_found_or_not() {
        let mut out = Dict::new();
        out.insert(
            s("ffmpeg"),
            Py::Dict(d(vec![("path", s("/usr/bin/ffmpeg"))])),
        );
        out.insert(s("rclone"), Py::Dict(d(vec![("path", Py::None)])));
        assert_eq!(
            outside_line(&out),
            "outside the binary: ffmpeg here; rclone not here"
        );
        assert_eq!(
            outside_line(&Dict::new()),
            "outside the binary: none here; none not here"
        );
        let listed = outside("/nonexistent/ffmpeg");
        assert_eq!(listed.len(), OUTSIDE.len());
        assert!(listed.get_str("python").is_none() && listed.get_str("python3").is_none());
    }

    #[test]
    fn every_model_is_listed_with_its_licence() {
        let line = models_line();
        assert!(
            line.starts_with("model licences: silero-vad MIT · "),
            "{line}"
        );
        assert!(line.contains("inavamos Pantagruel"), "{line}");
        let listed = match models() {
            Py::List(v) => v.len(),
            _ => 0,
        };
        assert_eq!(listed, fusion_ml::models::MODELS.len());
    }

    #[test]
    fn a_program_that_isnt_there_has_no_version() {
        assert_eq!(version_of(&["/nonexistent/ffmpeg", "-version"]), "");
    }
}
