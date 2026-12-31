//! `pytts [run] FILES...` (cli.py's `run`, `build_parser`, `settings_from_args`, `print_summary`,
//! `dry_run`): the transcription run, in Rust (fusion-pipeline).

use std::io::Write;
use std::sync::Arc;

use fusion_config::settings::Settings;
use fusion_pipeline::batch::{Batch, Features};
use fusion_pipeline::outputs::{is_marker, outputs};
use pycompat::argparse::{Into as To, Kind, Nargs, Opts, Parser, Type};
use pycompat::{Dict, Py};

use crate::common::{Ctx, Done, Fail, arg, parse};

/// cli.py's COMMANDS: a first word that isn't one of them is a file to transcribe.
pub const COMMANDS: [&str; 30] = [
    "run", "search", "db", "graph", "rag", "repair", "node", "store", "backup", "logs", "voice",
    "voices", "listen", "speakers", "name", "show", "extract", "restore", "stats", "config",
    "doctor", "setup", "install", "serve", "api", "ui", "ai", "watch", "service", "update",
];

fn s(v: &str) -> Py {
    Py::Str(v.into())
}

/// `build_parser()`.
pub fn parser() -> Parser {
    let epilog = format!(
        "other commands: {}  (fusion COMMAND --help)\nCtrl-C once: finish what's on the GPU and stop; twice: stop now.\n\
         --debug (any command): debug logging, on the terminal and in ~/.config/pytts/logs (fusion logs).",
        COMMANDS[1..].join(", ")
    );
    let mut p = Parser::new(&crate::common::prog(""))
        .raw_description()
        .description(
            "Transcribe Roman Urdu / English recordings with whisper.cpp; catalogue everything in a database; \
             find speakers by voice; repair poor recordings.",
        )
        .epilog(&epilog);
    let flag = || Opts::new().kind(Kind::BooleanOptional);
    // Every default is None so only flags you actually pass override config.yml / env.
    p.add(
        &["inputs"],
        Opts::new()
            .nargs(Nargs::ZeroOrMore)
            .help("files/folders (default: the current folder)"),
    );
    p.add(
        &["--files-from"],
        Opts::new()
            .metavar("LIST")
            .help("also take the files/folders listed in this file, one per line ('-' = stdin)"),
    );
    p.add(
        &["--config"],
        Opts::new().help("extra YAML settings file (on top of ~/.config/pytts/config.yml)"),
    );
    let g = To::Group(p.add_argument_group(Some("hardware"), None));
    p.add_to(
        g,
        &["-j", "--workers", "--jobs"],
        Opts::new()
            .dest("workers")
            .typ(Type::Int)
            .help("files transcribing at once on the GPU (default 2)"),
    );
    p.add_to(
        g,
        &["--cpu-workers"],
        Opts::new()
            .typ(Type::Int)
            .help("VAD/voice/restore processes (default: --workers)"),
    );
    p.add_to(
        g,
        &["--translate-workers"],
        Opts::new().typ(Type::Int).help("translation processes"),
    );
    p.add_to(
        g,
        &["-t", "--threads"],
        Opts::new()
            .typ(Type::Int)
            .help("CPU threads per job (0 = auto)"),
    );
    p.add_to(
        g,
        &["--device"],
        Opts::new()
            .str_choices(&["auto", "cuda", "mps", "cpu"])
            .help("for the torch/ONNX models (default auto)"),
    );
    p.add_to(
        g,
        &["--worker-memory-gb"],
        Opts::new()
            .typ(Type::Float)
            .help("restart worker processes past this much memory (default max(8, 15%% of RAM))"),
    );
    let g = To::Group(p.add_argument_group(Some("files"), None));
    p.add_to(
        g,
        &["-e", "--ext"],
        Opts::new()
            .dest("extensions")
            .kind(Kind::Append)
            .help("extensions to include (repeat or comma-separate)"),
    );
    p.add_to(
        g,
        &["-H", "--hidden"],
        flag().dest("include_hidden").help("include dot-files"),
    );
    p.add_to(
        g,
        &["--ignore"],
        Opts::new().kind(Kind::Append).metavar("GLOB").help(
            "leave out matching files/folders (repeat or comma-separate): '*.tmp', Backups.backupdb, '2019/**', \
             'cache/'. Adds to ignore: in the config; .pyttsignore files work too",
        ),
    );
    p.add_to(
        g,
        &["--within"],
        Opts::new()
            .metavar("AGE")
            .help("only files dated in the last AGE: 36h, 7d, 2w, 6mo, 1y (date: --date-field)"),
    );
    p.add_to(
        g,
        &["--after"],
        Opts::new().metavar("DATE").help(
            "only files dated on/after: 2024-01-31, '2024-01-31 14:00', yesterday, or an age (30d)",
        ),
    );
    p.add_to(
        g,
        &["--before"],
        Opts::new()
            .metavar("DATE")
            .help("only files dated before DATE"),
    );
    p.add_to(
        g,
        &["--date-field"],
        Opts::new().str_choices(&["created", "modified", "recorded"]).help(
            "the date the filters use: created (default; birth time where the OS keeps it, else modified), \
             modified, or recorded (the recording's own date tag)",
        ),
    );
    p.add_to(
        g,
        &["--min-size"],
        Opts::new()
            .metavar("SIZE")
            .help("only files at least this big: 100k, 20MB, 1G"),
    );
    p.add_to(
        g,
        &["--max-size"],
        Opts::new()
            .metavar("SIZE")
            .help("only files at most this big"),
    );
    p.add_to(
        g,
        &["--min-duration"],
        Opts::new()
            .metavar("TIME")
            .help("only recordings at least this long: 30s, 5m, 1:30:00"),
    );
    p.add_to(
        g,
        &["--max-duration"],
        Opts::new()
            .metavar("TIME")
            .help("only recordings at most this long"),
    );
    p.add_to(
        g,
        &["--existing"],
        Opts::new().str_choices(&["skip", "backup", "overwrite"]).help(
            "files done before: skip (default), backup (rename old outputs to *.bak-TIME and redo), overwrite",
        ),
    );
    p.add_to(
        g,
        &["--backup"],
        Opts::new()
            .dest("existing")
            .kind(Kind::StoreConst)
            .konst(s("backup"))
            .help("= --existing backup"),
    );
    p.add_to(
        g,
        &["--overwrite"],
        Opts::new()
            .dest("existing")
            .kind(Kind::StoreConst)
            .konst(s("overwrite"))
            .help("= --existing overwrite"),
    );
    p.add_to(
        g,
        &["--fill-gaps"],
        flag().help(
            "transcribe only what the recordings' lines don't cover yet and merge it in, keeping the lines \
             and corrections already there (for recordings voice rules transcribed in part; implies --overwrite)",
        ),
    );
    p.add_to(
        g,
        &["--partial"],
        Opts::new().kind(Kind::StoreTrue).help(
            "every partly transcribed recording in the catalogue (voice rules left parts out), with --fill-gaps",
        ),
    );
    p.add_to(
        g,
        &["--skip-min-bytes"],
        Opts::new().typ(Type::Int).help(
            "a transcript at least this big counts as done (default 1; smaller ones are backed up and redone)",
        ),
    );
    p.add_to(
        g,
        &["--backfill-voices"],
        flag().help(
            "index the voices of files transcribed before, without re-transcribing (default on)",
        ),
    );
    p.add_to(
        g,
        &["--same-recording"],
        Opts::new().str_choices(&["reuse", "skip", "transcribe"]).help(
            "a copy of a recording done before (the same file elsewhere, or the same sound in another file): \
             reuse its transcript as the copy's own (default), skip the copy, or transcribe it",
        ),
    );
    p.add_to(
        g,
        &["--reuse-parts"],
        flag().help(
            "take the lines of parts heard in a recording done before from it, transcribe only the rest (default on)",
        ),
    );
    let g = To::Group(p.add_argument_group(Some("transcription"), None));
    p.add_to(
        g,
        &["-m", "--model"],
        Opts::new().help("large-v3 | turbo | light | path to ggml .bin | hf:user/repo/file"),
    );
    p.add_to(
        g,
        &["-l", "--language"],
        Opts::new().help("whisper language token (default en)"),
    );
    p.add_to(g, &["--beam-size"], Opts::new().typ(Type::Int));
    p.add_to(g, &["--with-context"], flag());
    p.add_to(g, &["--whisper-bin"], Opts::new());
    p.add_to(
        g,
        &["--whisper-args"],
        Opts::new().help("extra whisper.cpp flags: --whisper-args=\"-fa\""),
    );
    p.add_to(
        g,
        &["--only-known-voices"],
        flag().help(
            "transcribe a file only when a named voice speaks in it; the others are catalogued with their voices \
             indexed (name a voice later and they're transcribed then)",
        ),
    );
    p.add_to(
        g,
        &["--only-urdu"],
        flag()
            .help("transcribe Roman Urdu only; English files are probed and left for a later run"),
    );
    p.add_to(
        g,
        &["--language-probe-seconds", "--probe-seconds"],
        Opts::new()
            .typ(Type::Float)
            .help("opening transcribed first to tell Urdu from English (default 150; 0 = off)"),
    );
    p.add_to(
        g,
        &["--cleanup"],
        flag().help("drop hallucinations, collapse stutters (default on)"),
    );
    p.add_to(
        g,
        &["--checkpoint-minutes"],
        Opts::new().typ(Type::Float).metavar("MIN").help(
            "long files go in pieces of about this much audio, each saved as it finishes, so a stopped run resumes \
             there; pieces of one file can share the GPU slots (default 15; 0 = one go)",
        ),
    );
    let g = To::Group(p.add_argument_group(Some("audio"), None));
    p.add_to(
        g,
        &["--prepare"],
        flag().help("denoise + silence removal + level (default on)"),
    );
    p.add_to(
        g,
        &["--enhance"],
        Opts::new().help(
            "repair before transcribing: off | auto | declick,declip,dehum,gtcrn,isolate,lavasr,vocals,audiosep:<what \
             to keep>",
        ),
    );
    p.add_to(
        g,
        &["--denoiser"],
        Opts::new().str_choices(&["gtcrn", "isolate"]).help(
            "what --enhance auto uses on noisy audio: gtcrn (fast, default) or isolate (Inworld voice isolator; \
             wants a GPU)",
        ),
    );
    p.add_to(
        g,
        &["--save-restored"],
        flag().help("also write <file>.restored.flac"),
    );
    p.add_to(
        g,
        &["--classify"],
        flag().help("inaVAMOS: skip music-only files (default on)"),
    );
    p.add_to(
        g,
        &["--classify-device"],
        Opts::new().str_choices(&["auto", "cpu", "mps", "cuda"]),
    );
    p.add_to(
        g,
        &["--classify-sample-minutes"],
        Opts::new().typ(Type::Float).metavar("MIN").help(
            "long files: the music/speech check hears this much of each, spread over it (default 10; 0 = all of it)",
        ),
    );
    p.add_to(g, &["--vad"], flag().help("Silero VAD (default on)"));
    p.add_to(g, &["--vad-min-silence-ms"], Opts::new().typ(Type::Int));
    p.add_to(g, &["--vad-speech-pad-ms"], Opts::new().typ(Type::Int));
    p.add_to(
        g,
        &["--vad-threshold"],
        Opts::new().typ(Type::Float).metavar("P").help(
            "how sure the speech finder must be: lower hears quieter speech (default 0.5; 0.3: sensitive)",
        ),
    );
    p.add_to(
        g,
        &["--denoise"],
        Opts::new()
            .str_choices(&["light", "off"])
            .help("the light noise filter before the silence cut and the lift (default light)"),
    );
    p.add_to(
        g,
        &["--level"],
        Opts::new().str_choices(&["auto", "normal", "strong", "whisper", "off"]).help(
            "lift quiet voices: normal (+18 dB), strong (+24), whisper (+30); auto picks strong or whisper when the \
             speech sits close to the noise (default auto)",
        ),
    );
    p.add_to(
        g,
        &["--silence"],
        Opts::new().str_choices(&["auto", "normal", "gentle", "off"]).help(
            "cut pauses: gentle cuts only long, clearly silent ones (keeps whispers); auto: gentle with a strong lift \
             (default auto)",
        ),
    );
    let g = To::Group(p.add_argument_group(Some("speakers"), None));
    p.add_to(
        g,
        &["--diarize"],
        Opts::new()
            .str_choices(&["off", "auto", "windows", "pyannote"])
            .help("speaker turns + voiceprints (default auto)"),
    );
    p.add_to(
        g,
        &["--no-diarize"],
        Opts::new()
            .dest("diarize")
            .kind(Kind::StoreConst)
            .konst(s("off")),
    );
    p.add_to(
        g,
        &["--voice-model"],
        Opts::new().help("CAM++ ONNX (default: downloaded once)"),
    );
    p.add_to(
        g,
        &["--group-voices"],
        flag().help(
            "same person across files -> one voice, \"Unknown N\" until you name it (default on)",
        ),
    );
    p.add_to(
        g,
        &["--group-sim"],
        Opts::new()
            .typ(Type::Float)
            .help("similarity to count as the same person (0.70)"),
    );
    let g = To::Group(p.add_argument_group(Some("translation"), None));
    p.add_to(
        g,
        &["--translate"],
        flag().help("English translation (default on)"),
    );
    p.add_to(
        g,
        &["--translate-device"],
        Opts::new().str_choices(&["auto", "cpu", "mps", "cuda"]),
    );
    p.add_to(g, &["--translator-dir"], Opts::new());
    let g = To::Group(p.add_argument_group(Some("output"), None));
    p.add_to(
        g,
        &["-o", "--outputs"],
        Opts::new().help("comma list of txt,srt,dialog,json (default txt,srt,dialog)"),
    );
    p.add_to(g, &["--srt"], flag().suppress_help());
    p.add_to(
        g,
        &["--db"],
        Opts::new().help("catalogue database (default ~/.config/pytts/pytts.db)"),
    );
    p.add_to(
        g,
        &["--no-db"],
        Opts::new()
            .dest("db")
            .kind(Kind::StoreConst)
            .konst(s("off")),
    );
    p.add_to(
        g,
        &["--report"],
        Opts::new().help("append one JSON line per finished file to this path"),
    );
    p.add_to(
        g,
        &["--json"],
        Opts::new()
            .kind(Kind::StoreTrue)
            .help("JSON lines on stdout (file / progress / summary events)"),
    );
    p.add_to(
        g,
        &["-q", "--quiet"],
        Opts::new()
            .kind(Kind::StoreTrue)
            .help("progress + failures + summary only"),
    );
    p.add_to(
        g,
        &["--dry-run"],
        Opts::new()
            .kind(Kind::StoreTrue)
            .help("show what would be done to each file, then stop"),
    );
    p.add_to(
        g,
        &["--auto-install"],
        flag().help("fetch missing packages/tools a requested feature needs (default on)"),
    );
    p.add_to(
        g,
        &["-V", "--version"],
        Opts::new().kind(Kind::Version(format!(
            "{} {}",
            fusion_config::brand::invoked_as(),
            fusion_config::VERSION
        ))),
    );
    p
}

/// The flags that become settings (`settings_from_args`'s list, in its order).
const FLAGS: [&str; 55] = [
    "within",
    "after",
    "before",
    "date_field",
    "min_size",
    "max_size",
    "min_duration",
    "max_duration",
    "workers",
    "cpu_workers",
    "translate_workers",
    "threads",
    "device",
    "worker_memory_gb",
    "include_hidden",
    "existing",
    "skip_min_bytes",
    "backfill_voices",
    "same_recording",
    "reuse_parts",
    "model",
    "language",
    "beam_size",
    "with_context",
    "whisper_bin",
    "whisper_args",
    "only_urdu",
    "only_known_voices",
    "language_probe_seconds",
    "checkpoint_minutes",
    "cleanup",
    "prepare",
    "enhance",
    "denoise",
    "level",
    "silence",
    "vad_threshold",
    "denoiser",
    "save_restored",
    "classify",
    "classify_device",
    "classify_sample_minutes",
    "vad",
    "vad_min_silence_ms",
    "vad_speech_pad_ms",
    "diarize",
    "voice_model",
    "group_voices",
    "group_sim",
    "translate",
    "translate_device",
    "translator_dir",
    "db",
    "report",
    "auto_install",
];

/// `settings_from_args`: the settings with the flags over them, and the notes loading them made.
fn settings_from_args(
    ctx: &Ctx,
    ns: &pycompat::argparse::Namespace,
) -> Result<(Settings, Vec<String>), Fail> {
    let list = |k: &str| match arg(ns, k) {
        Py::List(v) => v.iter().map(Py::to_str).collect::<Vec<_>>(),
        _ => Vec::new(),
    };
    let exts: Py = if arg(ns, "extensions").truthy() {
        Py::List(
            list("extensions")
                .iter()
                .flat_map(|raw| raw.split(',').map(str::to_string).collect::<Vec<_>>())
                .filter(|e| !pycompat::strip(e).is_empty())
                .map(|e| {
                    s(&pycompat::lower(
                        pycompat::strip(&e).trim_start_matches('.'),
                    ))
                })
                .collect(),
        )
    } else {
        Py::None
    };
    let mut outputs = arg(ns, "outputs").clone();
    if !matches!(arg(ns, "srt"), Py::None) {
        // the old --srt / --no-srt
        let base: Vec<String> = match &outputs {
            Py::Str(o) if !o.is_empty() => o.split(',').map(str::to_string).collect(),
            _ => vec!["txt".into(), "srt".into(), "dialog".into()],
        };
        let mut base: Vec<String> = base.into_iter().filter(|o| o != "srt").collect();
        if arg(ns, "srt").truthy() {
            base.push("srt".into());
        }
        outputs = s(&base.join(","));
    }
    let mut flags = Dict::new();
    for k in FLAGS {
        flags.insert(s(k), arg(ns, k).clone());
    }
    let mut inputs = list("inputs");
    if let Py::Str(from) = arg(ns, "files_from") {
        let text = if from == "-" {
            let mut t = String::new();
            let _ = std::io::Read::read_to_string(&mut std::io::stdin(), &mut t);
            t
        } else {
            let p = fusion_reads::select::expanduser(from);
            std::fs::read(&p)
                .map(|b| String::from_utf8_lossy(&b).into_owned())
                .map_err(|e| Fail::Error(fusion_config::path::os_error(&e, &p)))?
        };
        inputs.extend(
            text.split_inclusive('\n')
                .filter(|l| !pycompat::strip(l).is_empty())
                .map(|l| l.trim_end_matches(['\r', '\n']).to_string()),
        );
        if inputs.is_empty() {
            return Err(Fail::System(format!("{from}: no paths in it")));
        }
    }
    flags.insert(
        s("inputs"),
        if inputs.is_empty() {
            Py::None
        } else {
            Py::List(inputs.iter().map(|i| s(i)).collect())
        },
    );
    flags.insert(s("extensions"), exts);
    flags.insert(s("outputs"), outputs);
    let config = match arg(ns, "config") {
        Py::Str(c) => Some(c.clone()),
        _ => None,
    };
    if arg(ns, "partial").truthy() {
        // every partly transcribed recording in the catalogue (ADR-133)
        let (probe, _) = fusion_config::settings::load(
            &Py::Dict(flags.clone()),
            config.as_deref(),
            &ctx.paths,
            &ctx.env,
        )?;
        let st = crate::common::open_store(&probe, true)?;
        let rows = fusion_reads::gaps::partial(&st, None, 0)?;
        if rows.is_empty() {
            return Err(Fail::System(
                "no recording is partly transcribed: nothing to fill in".into(),
            ));
        }
        let mut all = match flags.get_str("inputs") {
            Some(Py::List(v)) => v.clone(),
            _ => Vec::new(),
        };
        all.extend(rows.iter().filter_map(|r| r.get_str("path").cloned()));
        flags.insert(s("inputs"), Py::List(all));
    }
    let (mut cfg, notes) =
        fusion_config::settings::load(&Py::Dict(flags), config.as_deref(), &ctx.paths, &ctx.env)?;
    crate::common::apply_logs(ctx, &cfg);
    if arg(ns, "fill_gaps").truthy() || arg(ns, "partial").truthy() {
        // only the parts no line covers yet, merged in (ADR-133): every file is worked on again
        cfg.set("fill_gaps", Py::Bool(true));
        cfg.set("existing", s("overwrite"));
    }
    if arg(ns, "ignore").truthy() {
        // flags add to the config's globs
        let mut globs: Vec<String> = match cfg.get("ignore") {
            Py::List(v) => v.iter().map(Py::to_str).collect(),
            _ => Vec::new(),
        };
        for raw in list("ignore") {
            for g in raw.split(',') {
                let g = pycompat::strip(g);
                if !g.is_empty() && !globs.iter().any(|x| x == g) {
                    globs.push(g.to_string());
                }
            }
        }
        cfg.set("ignore", Py::List(globs.iter().map(|g| s(g)).collect()));
    }
    Ok((cfg, notes))
}

/// Messages before the progress view exists (stderr, or JSON log events with --json).
fn say(json_mode: bool, msg: &str) {
    if json_mode {
        let mut d = Dict::new();
        d.insert(s("event"), s("log"));
        d.insert(s("message"), s(msg));
        let mut out = std::io::stdout().lock();
        let _ = writeln!(
            out,
            "{}",
            pycompat::json_dumps(&Py::Dict(d), false).unwrap_or_default()
        );
        let _ = out.flush();
    } else {
        eprintln!("fusion: {msg}");
    }
}

fn runtime() -> Result<tokio::runtime::Runtime, Fail> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| Fail::System(format!("fusion: {e}")))
}

/// A run an app started ends when that app does: what's transcribed so far is saved, and the app started next carries
/// on from it. (Windows says nothing of a parent that went; there the run finishes its files.)
fn stop_with_the_app() {
    #[cfg(unix)]
    {
        let Some(app) = std::env::var(fusion_reads::limit::APP_ENV)
            .ok()
            .and_then(|v| v.parse::<u32>().ok())
        else {
            return;
        };
        // (started through another program, such as a node's: that one says when to stop)
        if std::os::unix::process::parent_id() != app {
            return;
        }
        std::thread::spawn(move || {
            while std::os::unix::process::parent_id() == app {
                std::thread::sleep(std::time::Duration::from_secs(2));
            }
            std::process::exit(130);
        });
    }
}

/// `pytts [run] ...`.
pub fn run(ctx: &Ctx, argv: &[String]) -> Done {
    let ns = parse(&parser(), argv, ctx)?;
    stop_with_the_app();
    let json_mode = arg(&ns, "json").truthy();
    let (mut cfg, notes) = settings_from_args(ctx, &ns)?;
    for n in &notes {
        say(json_mode, n);
    }
    let rt = runtime()?;
    let local = tokio::task::LocalSet::new();
    if arg(&ns, "dry_run").truthy() {
        return local.block_on(&rt, dry_run(cfg, json_mode));
    }
    let (features, voice_model) =
        fusion_pipeline::preflight::check(&mut cfg, &|m| say(json_mode, m))
            .map_err(Fail::System)?;
    for stage in ["vad", "classify", "voice", "translate"] {
        let why = features.why(stage);
        if !why.is_empty() && why != "off" {
            say(json_mode, &format!("{stage} off: {why}"));
        }
    }
    let (files, filtered, durations) = local.block_on(
        &rt,
        fusion_pipeline::select::select_files(&cfg, &|m| say(json_mode, m)),
    )?;
    let missing = filtered
        .iter()
        .find(|(k, _)| k == "missing")
        .map_or(0, |(_, n)| *n);
    if missing != 0 {
        say(
            json_mode,
            &format!(
                "{missing} input path{} not found",
                if missing != 1 { "s" } else { "" }
            ),
        );
    }
    let left = fusion_pipeline::select::summary(&filtered);
    if files.is_empty() {
        let inputs: Vec<String> = match cfg.get("inputs") {
            Py::List(v) => v.iter().map(Py::to_str).collect(),
            _ => Vec::new(),
        };
        let left = if left.is_empty() {
            String::new()
        } else {
            format!(" ({left} left out)")
        };
        say(
            json_mode,
            &format!("no media files under {}{left}", inputs.join(", ")),
        );
        return Ok(0);
    }
    if !left.is_empty() {
        say(
            json_mode,
            &format!("{} files to look at; left out: {left}", files.len()),
        );
    }
    let batch = Batch::new(
        cfg,
        files,
        json_mode,
        arg(&ns, "quiet").truthy(),
        features,
        &voice_model,
    );
    *batch.filtered.borrow_mut() = filtered;
    *batch.known_durations.borrow_mut() = durations;
    let t0 = fusion_pipeline::report::now();
    let mut code = local.block_on(&rt, {
        let b = batch.clone();
        async move { b.run().await }
    });
    let summary = batch.summary();
    if json_mode {
        batch.ui.summary(summary.clone());
    } else {
        print_summary(&summary, fusion_pipeline::report::now() - t0);
    }
    if code == 0 && summary.get_str("failed").is_some_and(Py::truthy) {
        code = 1;
    }
    Ok(code)
}

fn num(d: &Dict, k: &str) -> f64 {
    match d.get_str(k) {
        Some(Py::Int(i)) => pycompat::int_to_f64(i),
        Some(Py::Float(x)) => *x,
        _ => 0.0,
    }
}

/// The summary on stderr.
pub fn print_summary(sm: &Dict, elapsed: f64) {
    let n = |k: &str| num(sm, k) as i64;
    let mut parts = vec![
        format!("{} transcribed", n("ok")),
        format!("{} skipped", n("skipped")),
        format!("{} no speech", n("no speech")),
    ];
    if n("reused") != 0 {
        parts[0] += &format!(
            " ({} by reusing the transcript of the same recording)",
            n("reused")
        );
    }
    if n("reused_parts") != 0 {
        parts[0] += &format!(
            " ({} partly from recordings heard before)",
            n("reused_parts")
        );
    }
    if n("english") != 0 {
        parts.push(format!("{} english (left for later)", n("english")));
    }
    if n("deferred") != 0 {
        parts.push(format!("{} deferred", n("deferred")));
    }
    if n("not_run") != 0 {
        parts.push(format!("{} not run", n("not_run")));
    }
    parts.push(format!("{} failed", n("failed")));
    let speed = match sm.get_str("x_realtime") {
        Some(v) if v.truthy() => format!(" ({}x realtime)", v.to_str()),
        _ => String::new(),
    };
    let mut lines = vec![format!(
        "done: {} · {:.2} h audio in {}{speed}",
        parts.join(", "),
        num(sm, "audio_hours"),
        fusion_pipeline::report::dur(Some(elapsed))
    )];
    let failures: Vec<Dict> = match sm.get_str("failures") {
        Some(Py::List(v)) => v
            .iter()
            .filter_map(|f| match f {
                Py::Dict(d) => Some(d.clone()),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    };
    for f in failures.iter().take(20) {
        let t = |k: &str| f.get_str(k).map(Py::to_str).unwrap_or_default();
        lines.push(format!("  {}  {}", t("status"), t("file")));
    }
    if failures.len() > 20 {
        lines.push(format!(
            "  … {} more failures (see --report or the database)",
            failures.len() - 20
        ));
    }
    let voices_off = sm
        .get_str("voices_off")
        .filter(|v| v.truthy())
        .map(Py::to_str);
    if let Some(v) = voices_off.filter(|v| v != "off") {
        lines.push(format!(
            "voices NOT indexed: {v}  (fix, then rerun: fusion setup models)"
        ));
    } else if n("voices_indexed") != 0 {
        let g = match sm.get_str("grouping") {
            Some(Py::Dict(d)) => d.clone(),
            _ => Dict::new(),
        };
        let (linked, new) = (num(&g, "linked") as i64, num(&g, "new") as i64);
        let extra = if linked != 0 || new != 0 {
            format!(
                ": {linked} speaker{} matched to known voices, {new} new Unknown",
                if linked != 1 { "s" } else { "" }
            )
        } else {
            String::new()
        };
        let k = n("voices_indexed");
        lines.push(format!(
            "voices indexed for {k} file{}{extra} (fusion voices to listen and name them)",
            if k != 1 { "s" } else { "" }
        ));
    }
    if n("stopped_part_way") != 0 {
        let k = n("stopped_part_way");
        lines.push(format!(
            "{k} long file{} stopped part-way: progress saved, the next run resumes there",
            if k != 1 { "s" } else { "" }
        ));
    }
    if let Some(Py::Dict(left)) = sm.get_str("left_out") {
        let counts: Vec<(String, i64)> = left
            .iter()
            .map(|(k, v)| (k.to_str(), fusion_reads::db::i(v).unwrap_or(0)))
            .collect();
        let text = fusion_pipeline::select::summary(&counts);
        if !text.is_empty() {
            lines.push(format!("left out by your filters: {text}"));
        }
    }
    let hours = num(sm, "audio_hours");
    if let Some(Py::Dict(stages)) = sm.get_str("stage_seconds")
        && hours != 0.0
        && !stages.is_empty()
    {
        let mut per_h: Vec<(f64, String)> = stages
            .iter()
            .filter_map(|(k, v)| {
                let v = match v {
                    Py::Float(x) => *x,
                    Py::Int(i) => pycompat::int_to_f64(i),
                    _ => return None,
                };
                (v >= 1.0).then(|| (v / hours / 60.0, k.to_str()))
            })
            .collect();
        per_h.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
        per_h.truncate(5);
        let busy = match sm.get_str("gpu_busy_pct") {
            Some(Py::Float(x)) => format!("GPU busy {x:.0}% · "),
            _ => String::new(),
        };
        let mins: Vec<String> = per_h
            .iter()
            .map(|(m, k)| format!("{} {m:.1}", k.replace('_', " ")))
            .collect();
        lines.push(format!(
            "{busy}minutes per hour of audio: {}",
            mins.join(", ")
        ));
    }
    if let Some(h) = sm.get_str("halted").filter(|v| v.truthy()) {
        lines.push(format!("halted: {}", h.to_str()));
    }
    if let Some(db) = sm.get_str("db").filter(|v| v.truthy()) {
        lines.push(format!(
            "catalogue: {}  (fusion search / voice / show)",
            db.to_str()
        ));
    }
    let mut err = std::io::stderr().lock();
    let _ = writeln!(err, "{}", lines.join("\n"));
    let _ = err.flush();
}

/// Each file's verdict under the current policy, without touching anything.
async fn dry_run(cfg: Settings, json_mode: bool) -> Done {
    let (files, filtered, _) =
        fusion_pipeline::select::select_files(&cfg, &|m| eprintln!("fusion: {m}")).await?;
    let db = fusion_pipeline::work::text(cfg.get("db"));
    let existing = fusion_pipeline::work::text(cfg.get("existing"));
    let batch = Batch::new(cfg, files.clone(), true, true, Features::default(), "");
    if !db.is_empty() {
        let store = fusion_catalogue::Store::new(&db).and_then(fusion_catalogue::Store::open)?;
        *batch.store.borrow_mut() = Some(Arc::new(store));
    }
    let mut counts: Vec<(String, i64)> = Vec::new();
    for f in &files {
        let out = outputs(f);
        let (mut verdict, mut why) = match batch.decide(f, &out).await {
            Ok(v) => v,
            Err(fusion_pipeline::batch::Stop::Failed(e)) => {
                return Err(Fail::Error(fusion_config::PyError::new(
                    "OSError", e.message,
                )));
            }
            Err(_) => ("work".to_string(), String::new()),
        };
        let old = out.all().iter().any(|p| p.is_file() && !is_marker(p));
        if verdict == "work" && existing == "skip" && old {
            (verdict, why) = (
                "redo".into(),
                "transcript below skip_min_bytes: old outputs are backed up".into(),
            );
        }
        if verdict == "work" && existing == "backup" && out.transcript.is_file() {
            (verdict, why) = ("redo".into(), "old outputs are backed up".into());
        }
        if verdict == "work" && existing == "overwrite" && out.transcript.is_file() {
            (verdict, why) = ("redo".into(), "old outputs are overwritten".into());
        }
        if verdict == "work"
            && let Some(part) = batch.load_partial(f).filter(|p| !p.done.is_empty())
        {
            let secs = part.seconds();
            why = format!(
                "resumes: {}m{:02}s done in an earlier run",
                (secs / 60.0).floor() as i64,
                (secs.rem_euclid(60.0)) as i64
            );
        }
        match counts.iter_mut().find(|(k, _)| *k == verdict) {
            Some(e) => e.1 += 1,
            None => counts.push((verdict.clone(), 1)),
        }
        if json_mode {
            let mut d = Dict::new();
            d.insert(s("event"), s("plan"));
            d.insert(s("file"), s(&f.to_string_lossy()));
            d.insert(s("action"), s(&verdict));
            d.insert(s("why"), s(&why));
            println!(
                "{}",
                pycompat::json_dumps(&Py::Dict(d), true).unwrap_or_default()
            );
        } else if matches!(verdict.as_str(), "work" | "redo" | "reuse") {
            let why = if why.is_empty() {
                String::new()
            } else {
                format!("  ({why})")
            };
            println!("{verdict:<5} {}{why}", f.display());
        }
    }
    if let Some(st) = batch.store() {
        let _ = st.close();
    }
    let mut sorted = counts.clone();
    sorted.sort();
    let line = sorted
        .iter()
        .map(|(k, n)| format!("{n} {k}"))
        .collect::<Vec<_>>()
        .join(", ");
    let line = if line.is_empty() {
        "no media files".to_string()
    } else {
        line
    };
    let left = fusion_pipeline::select::summary(&filtered);
    if json_mode {
        let mut plan = Dict::new();
        for (k, n) in &counts {
            plan.insert(s(k), Py::Int((*n).into()));
        }
        let mut lo = Dict::new();
        for (k, n) in &filtered {
            lo.insert(s(k), Py::Int((*n).into()));
        }
        let mut d = Dict::new();
        d.insert(s("event"), s("summary"));
        d.insert(s("plan"), Py::Dict(plan));
        d.insert(s("left_out"), Py::Dict(lo));
        println!(
            "{}",
            pycompat::json_dumps(&Py::Dict(d), true).unwrap_or_default()
        );
    } else {
        let left = if left.is_empty() {
            String::new()
        } else {
            format!(" · left out: {left}")
        };
        eprintln!("{} files: {line}{left}", files.len());
    }
    Ok(0)
}

/// What the first word of a command line makes it: (command, its arguments).
pub fn command(words: &[String]) -> (&str, &[String]) {
    match words.first() {
        Some(w) if COMMANDS.contains(&w.as_str()) => (w.as_str(), &words[1..]),
        _ => ("run", words),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_first_word_that_isnt_a_command_is_a_file() {
        let w = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(command(&w(&["a.mp3", "-j", "2"])).0, "run");
        assert_eq!(command(&w(&["search", "x"])).0, "search");
        assert_eq!(command(&w(&[])).0, "run");
    }
}
