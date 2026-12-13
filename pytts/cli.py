"""pytts command line.

  pytts [PATH...] [options]       transcribe (no paths: the current directory)
  pytts search TEXT               full-text search over every transcript
  pytts rag build|search|ask C    a collection's semantic index: build it, search it, answer from it
  pytts repair REC [--fix]        garbled lines: list them, or clean their audio and hear them again
  pytts node id|peers|sync        this machine as a node (add nodes in the app), sync with them now
  pytts store status|copy         the default store: what's copied there, copy what's missing now
  pytts logs [NAME] [-f] [--zip F] what pytts logged (api, ui, run, watch, crash...); --debug on any command
  pytts voice CLIP | --like ID    find where a voice speaks, by sound
  pytts voices                    browse, listen to, name / rename / forget voices (terminal UI)
  pytts listen SPEAKER|NAME       hear a speaker or a named voice
  pytts speakers / name / show / extract / restore / stats / config / doctor / setup / install

`pytts COMMAND --help` for each; --json on any of them for machine-readable output.
"""

import argparse
import dataclasses
import asyncio
import logging
import os
import sys
import time
from typing import Any, Dict, List, Optional

from . import __version__

COMMANDS = ("run", "search", "db", "graph", "rag", "repair", "node", "store", "backup", "logs", "voice", "voices", "listen", "speakers", "name", "show", "extract", "restore", "stats",
            "config", "doctor", "setup", "install", "serve", "api", "ui", "ai", "watch", "service", "update")


def build_parser() -> argparse.ArgumentParser:
    flag = argparse.BooleanOptionalAction
    p = argparse.ArgumentParser(
        prog="pytts", formatter_class=argparse.RawDescriptionHelpFormatter,
        description="Transcribe Roman Urdu / English recordings with whisper.cpp; catalogue everything in a "
                    "database; find speakers by voice; repair poor recordings.",
        epilog="other commands: " + ", ".join(COMMANDS[1:]) + "  (pytts COMMAND --help)\n"
               "Ctrl-C once: finish what's on the GPU and stop; twice: stop now.\n"
               "--debug (any command): debug logging, on the terminal and in ~/.config/pytts/logs (pytts logs).")
    # Every default is None so only flags you actually pass override config.yml / env.
    p.add_argument("inputs", nargs="*", default=None, help="files/folders (default: the current folder)")
    p.add_argument("--files-from", default=None, metavar="LIST",
                   help="also take the files/folders listed in this file, one per line ('-' = stdin)")
    p.add_argument("--config", default=None, help="extra YAML settings file (on top of ~/.config/pytts/config.yml)")
    g = p.add_argument_group("hardware")
    g.add_argument("-j", "--workers", "--jobs", dest="workers", type=int, default=None,
                   help="files transcribing at once on the GPU (default 2)")
    g.add_argument("--cpu-workers", type=int, default=None, help="VAD/voice/restore processes (default: --workers)")
    g.add_argument("--translate-workers", type=int, default=None, help="translation processes")
    g.add_argument("-t", "--threads", type=int, default=None, help="CPU threads per job (0 = auto)")
    g.add_argument("--device", default=None, choices=("auto", "cuda", "mps", "cpu"),
                   help="for the torch/ONNX models (default auto)")
    g.add_argument("--worker-memory-gb", type=float, default=None,
                   help="restart worker processes past this much memory (default max(8, 15%% of RAM))")
    g = p.add_argument_group("files")
    g.add_argument("-e", "--ext", dest="extensions", action="append", default=None,
                   help="extensions to include (repeat or comma-separate)")
    g.add_argument("-H", "--hidden", dest="include_hidden", action=flag, default=None, help="include dot-files")
    g.add_argument("--ignore", action="append", default=None, metavar="GLOB",
                   help="leave out matching files/folders (repeat or comma-separate): '*.tmp', Backups.backupdb, "
                        "'2019/**', 'cache/'. Adds to ignore: in the config; .pyttsignore files work too")
    g.add_argument("--within", default=None, metavar="AGE",
                   help="only files dated in the last AGE: 36h, 7d, 2w, 6mo, 1y (date: --date-field)")
    g.add_argument("--after", default=None, metavar="DATE", help="only files dated on/after: 2024-01-31, '2024-01-31 "
                                                                 "14:00', yesterday, or an age (30d)")
    g.add_argument("--before", default=None, metavar="DATE", help="only files dated before DATE")
    g.add_argument("--date-field", default=None, choices=("created", "modified", "recorded"),
                   help="the date the filters use: created (default; birth time where the OS keeps it, else "
                        "modified), modified, or recorded (the recording's own date tag)")
    g.add_argument("--min-size", default=None, metavar="SIZE", help="only files at least this big: 100k, 20MB, 1G")
    g.add_argument("--max-size", default=None, metavar="SIZE", help="only files at most this big")
    g.add_argument("--min-duration", default=None, metavar="TIME", help="only recordings at least this long: 30s, "
                                                                        "5m, 1:30:00")
    g.add_argument("--max-duration", default=None, metavar="TIME", help="only recordings at most this long")
    g.add_argument("--existing", default=None, choices=("skip", "backup", "overwrite"),
                   help="files done before: skip (default), backup (rename old outputs to *.bak-TIME and redo), "
                        "overwrite")
    g.add_argument("--backup", dest="existing", action="store_const", const="backup", help="= --existing backup")
    g.add_argument("--overwrite", dest="existing", action="store_const", const="overwrite",
                   help="= --existing overwrite")
    g.add_argument("--skip-min-bytes", type=int, default=None,
                   help="a transcript at least this big counts as done (default 1; smaller ones are backed up "
                        "and redone)")
    g.add_argument("--backfill-voices", action=flag, default=None,
                   help="index the voices of files transcribed before, without re-transcribing (default on)")
    g.add_argument("--same-recording", default=None, choices=("reuse", "skip", "transcribe"),
                   help="a copy of a recording done before (the same file elsewhere, or the same sound in another "
                        "file): reuse its transcript as the copy's own (default), skip the copy, or transcribe it")
    g.add_argument("--reuse-parts", action=flag, default=None,
                   help="take the lines of parts heard in a recording done before from it, transcribe only the rest "
                        "(default on)")
    g = p.add_argument_group("transcription")
    g.add_argument("-m", "--model", default=None, help="large-v3 | turbo | path to ggml .bin | hf:user/repo/file")
    g.add_argument("-l", "--language", default=None, help="whisper language token (default en)")
    g.add_argument("--beam-size", type=int, default=None)
    g.add_argument("--with-context", action=flag, default=None)
    g.add_argument("--whisper-bin", default=None)
    g.add_argument("--whisper-args", default=None, help='extra whisper.cpp flags: --whisper-args="-fa"')
    g.add_argument("--only-known-voices", action=flag, default=None,
                   help="transcribe a file only when a named voice speaks in it; the others are catalogued with "
                        "their voices indexed (name a voice later and they're transcribed then)")
    g.add_argument("--only-urdu", action=flag, default=None,
                   help="transcribe Roman Urdu only; English files are probed and left for a later run")
    g.add_argument("--language-probe-seconds", "--probe-seconds", type=float, default=None,
                   help="opening transcribed first to tell Urdu from English (default 150; 0 = off)")
    g.add_argument("--cleanup", action=flag, default=None, help="drop hallucinations, collapse stutters (default on)")
    g.add_argument("--checkpoint-minutes", type=float, default=None, metavar="MIN",
                   help="long files go in pieces of about this much audio, each saved as it finishes, so a stopped "
                        "run resumes there; pieces of one file can share the GPU slots (default 15; 0 = one go)")
    g = p.add_argument_group("audio")
    g.add_argument("--prepare", action=flag, default=None, help="denoise + silence removal + level (default on)")
    g.add_argument("--enhance", default=None,
                   help="repair before transcribing: off | auto | declick,declip,dehum,gtcrn,isolate,lavasr,vocals,"
                        "audiosep:<what to keep>")
    g.add_argument("--denoiser", default=None, choices=("gtcrn", "isolate"),
                   help="what --enhance auto uses on noisy audio: gtcrn (fast, default) or isolate (Inworld voice "
                        "isolator; wants a GPU)")
    g.add_argument("--save-restored", action=flag, default=None, help="also write <file>.restored.flac")
    g.add_argument("--classify", action=flag, default=None, help="inaVAMOS: skip music-only files (default on)")
    g.add_argument("--classify-device", default=None, choices=("auto", "cpu", "mps", "cuda"))
    g.add_argument("--classify-sample-minutes", type=float, default=None, metavar="MIN",
                   help="long files: the music/speech check hears this much of each, spread over it (default 10; "
                        "0 = all of it)")
    g.add_argument("--vad", action=flag, default=None, help="Silero VAD (default on)")
    g.add_argument("--vad-min-silence-ms", type=int, default=None)
    g.add_argument("--vad-speech-pad-ms", type=int, default=None)
    g.add_argument("--vad-threshold", type=float, default=None, metavar="P",
                   help="how sure the speech finder must be: lower hears quieter speech (default 0.5; 0.3: sensitive)")
    g.add_argument("--denoise", default=None, choices=("light", "off"),
                   help="the light noise filter before the silence cut and the lift (default light)")
    g.add_argument("--level", default=None, choices=("auto", "normal", "strong", "whisper", "off"),
                   help="lift quiet voices: normal (+18 dB), strong (+24), whisper (+30); auto picks strong or whisper "
                        "when the speech sits close to the noise (default auto)")
    g.add_argument("--silence", default=None, choices=("auto", "normal", "gentle", "off"),
                   help="cut pauses: gentle cuts only long, clearly silent ones (keeps whispers); auto: gentle with a "
                        "strong lift (default auto)")
    g = p.add_argument_group("speakers")
    g.add_argument("--diarize", default=None, choices=("off", "auto", "windows", "pyannote"),
                   help="speaker turns + voiceprints (default auto)")
    g.add_argument("--no-diarize", dest="diarize", action="store_const", const="off")
    g.add_argument("--voice-model", default=None, help="CAM++ ONNX (default: downloaded once)")
    g.add_argument("--group-voices", action=flag, default=None,
                   help="same person across files -> one voice, \"Unknown N\" until you name it (default on)")
    g.add_argument("--group-sim", type=float, default=None, help="similarity to count as the same person (0.70)")
    g = p.add_argument_group("translation")
    g.add_argument("--translate", action=flag, default=None, help="English translation (default on)")
    g.add_argument("--translate-device", default=None, choices=("auto", "cpu", "mps", "cuda"))
    g.add_argument("--translator-dir", default=None)
    g = p.add_argument_group("output")
    g.add_argument("-o", "--outputs", default=None, help="comma list of txt,srt,dialog,json (default txt,srt,dialog)")
    g.add_argument("--srt", action=flag, default=None, help=argparse.SUPPRESS)
    g.add_argument("--db", default=None, help="catalogue database (default ~/.config/pytts/pytts.db)")
    g.add_argument("--no-db", dest="db", action="store_const", const="off")
    g.add_argument("--report", default=None, help="append one JSON line per finished file to this path")
    g.add_argument("--json", action="store_true", help="JSON lines on stdout (file / progress / summary events)")
    g.add_argument("-q", "--quiet", action="store_true", help="progress + failures + summary only")
    g.add_argument("--dry-run", action="store_true", help="show what would be done to each file, then stop")
    g.add_argument("--auto-install", action=flag, default=None,
                   help="fetch missing packages/tools a requested feature needs (default on)")
    g.add_argument("-V", "--version", action="version", version=f"pytts {__version__}")
    return p


def settings_from_args(args: argparse.Namespace):
    from . import settings
    exts = None
    if args.extensions:
        exts = [e.strip().lstrip(".").lower() for raw in args.extensions for e in raw.split(",") if e.strip()]
    outputs = args.outputs
    if args.srt is not None:  # the old --srt / --no-srt
        base = (outputs.split(",") if outputs else ["txt", "srt", "dialog"])
        base = [o for o in base if o != "srt"] + (["srt"] if args.srt else [])
        outputs = ",".join(base)
    flags: Dict[str, Any] = {k: getattr(args, k) for k in (
        "within", "after", "before", "date_field", "min_size", "max_size", "min_duration", "max_duration",
        "workers", "cpu_workers", "translate_workers", "threads", "device", "worker_memory_gb", "include_hidden",
        "existing",
        "skip_min_bytes", "backfill_voices", "same_recording", "reuse_parts", "model", "language", "beam_size", "with_context", "whisper_bin",
        "whisper_args", "only_urdu", "only_known_voices", "language_probe_seconds", "checkpoint_minutes", "cleanup", "prepare", "enhance",
        "denoise", "level", "silence", "vad_threshold",
        "denoiser", "save_restored",
        "classify", "classify_device", "classify_sample_minutes", "vad", "vad_min_silence_ms", "vad_speech_pad_ms", "diarize", "voice_model",
        "group_voices", "group_sim",
        "translate", "translate_device", "translator_dir", "db", "report", "auto_install")}
    inputs = list(args.inputs or [])
    if args.files_from:
        src = sys.stdin if args.files_from == "-" else open(os.path.expanduser(args.files_from), encoding="utf-8")
        with src:
            inputs += [ln.rstrip("\r\n") for ln in src if ln.strip()]
        if not inputs:
            raise SystemExit(f"{args.files_from}: no paths in it")
    flags.update(inputs=inputs or None, extensions=exts, outputs=outputs)
    cfg, notes = settings.load(flags, args.config)
    from . import logs
    logs.apply(cfg)
    if args.ignore:  # flags add to the config's globs
        extra = [g.strip() for raw in args.ignore for g in raw.split(",") if g.strip()]
        cfg = dataclasses.replace(cfg, ignore=list(dict.fromkeys(cfg.ignore + extra)))
    return cfg, notes


class Say:
    """Messages before the progress view exists (stderr, or JSON log events with --json)."""

    def __init__(self, json_mode: bool):
        self.json_mode = json_mode

    def __call__(self, msg: str) -> None:
        import json
        try:
            if self.json_mode:
                print(json.dumps({"event": "log", "message": msg}, ensure_ascii=False), flush=True)
            else:
                print(f"pytts: {msg}", file=sys.stderr, flush=True)
        except (OSError, ValueError):
            pass


def run(argv: List[str]) -> int:
    args = build_parser().parse_args(argv)
    say = Say(args.json)
    cfg, notes = settings_from_args(args)
    for n in notes:
        say(n)
    from . import pipeline, select
    if args.dry_run:
        return asyncio.run(dry_run(cfg, args.json))
    from . import preflight
    cfg, features, voice_model = preflight.check(cfg, say)
    for stage in ("vad", "classify", "voice", "translate"):
        why = features.get(stage)
        if why and why != "off":
            say(f"{stage} off: {why}")
    files, filtered, durations = asyncio.run(pipeline.select_files(cfg, say))
    if filtered.get("missing"):
        say(f"{filtered['missing']} input path{'s' * (filtered['missing'] != 1)} not found")
    if not files:
        left = select.summary(filtered)
        say(f"no media files under {', '.join(cfg.inputs)}" + (f" ({left} left out)" if left else ""))
        return 0
    if select.summary(filtered):
        say(f"{len(files)} files to look at; left out: {select.summary(filtered)}")
    batch = pipeline.Batch(cfg, files, json_mode=args.json, quiet=args.quiet, features=features)
    batch.filtered, batch.known_durations = filtered, durations
    batch.voice_model = voice_model
    t0 = time.time()
    code = asyncio.run(batch.run())
    summary = batch.summary()
    if args.json:
        batch.ui.summary(summary)
    else:
        print_summary(summary, time.time() - t0)
    if code == 0 and summary["failed"]:
        code = 1
    return code


def print_summary(s: Dict[str, Any], elapsed: float) -> None:
    from .ui import dur
    parts = [f"{s['ok']} transcribed", f"{s['skipped']} skipped", f"{s['no speech']} no speech"]
    if s.get("reused"):
        parts[0] += f" ({s['reused']} by reusing the transcript of the same recording)"
    if s.get("reused_parts"):
        parts[0] += f" ({s['reused_parts']} partly from recordings heard before)"
    if s["english"]:
        parts.append(f"{s['english']} english (left for later)")
    if s["deferred"]:
        parts.append(f"{s['deferred']} deferred")
    if s["not_run"]:
        parts.append(f"{s['not_run']} not run")
    parts.append(f"{s['failed']} failed")
    speed = f" ({s['x_realtime']}x realtime)" if s.get("x_realtime") else ""
    lines = [f"done: {', '.join(parts)} · {s['audio_hours']:.2f} h audio in {dur(elapsed)}{speed}"]
    for f in s["failures"][:20]:
        lines.append(f"  {f['status']}  {f['file']}")
    if len(s["failures"]) > 20:
        lines.append(f"  … {len(s['failures']) - 20} more failures (see --report or the database)")
    if s.get("voices_off") and s["voices_off"] != "off":
        lines.append(f"voices NOT indexed: {s['voices_off']}  (fix, then rerun: pytts setup models)")
    elif s.get("voices_indexed"):
        g = s.get("grouping") or {}
        extra = ""
        if g.get("linked") or g.get("new"):
            extra = (f": {g.get('linked', 0)} speaker{'s' * (g.get('linked', 0) != 1)} matched to known voices, "
                     f"{g.get('new', 0)} new Unknown")
        lines.append(f"voices indexed for {s['voices_indexed']} file{'s' * (s['voices_indexed'] != 1)}{extra} "
                     "(pytts voices to listen and name them)")
    if s.get("stopped_part_way"):
        n = s["stopped_part_way"]
        lines.append(f"{n} long file{'s' * (n != 1)} stopped part-way: progress saved, the next run resumes there")
    if s.get("left_out"):
        from .select import summary as left_out
        if left_out(s["left_out"]):
            lines.append(f"left out by your filters: {left_out(s['left_out'])}")
    stages = s.get("stage_seconds") or {}
    if s.get("audio_hours") and stages:
        per_h = sorted(((v / s["audio_hours"] / 60, k) for k, v in stages.items() if v >= 1), reverse=True)[:5]
        busy = f"GPU busy {s['gpu_busy_pct']:.0f}% · " if s.get("gpu_busy_pct") is not None else ""
        lines.append(busy + "minutes per hour of audio: " + ", ".join(f"{k.replace('_', ' ')} {m:.1f}" for m, k in per_h))
    if s.get("halted"):
        lines.append(f"halted: {s['halted']}")
    if s.get("db"):
        lines.append(f"catalogue: {s['db']}  (pytts search / voice / show)")
    print("\n".join(lines), file=sys.stderr, flush=True)


async def dry_run(cfg, json_mode: bool) -> int:
    """Each file's verdict under the current policy, without touching anything."""
    import json
    from .pipeline import MARKERS, Batch, outputs, select_files
    from .select import summary as left_out
    files, filtered, _ = await select_files(cfg, lambda m: print(f"pytts: {m}", file=sys.stderr, flush=True))
    batch = Batch(cfg, files, json_mode=True, quiet=True)
    counts: Dict[str, int] = {}
    if cfg.db:
        from .store import Store
        batch.store = await Store(cfg.db).open()
    try:
        for f in files:
            verdict, why = await batch.decide(f, outputs(f))
            if verdict == "work" and cfg.existing == "skip" and any(p.is_file() for p in outputs(f)
                                                                     if p.suffix not in MARKERS):
                verdict, why = "redo", "transcript below skip_min_bytes: old outputs are backed up"
            if verdict == "work" and cfg.existing == "backup" and outputs(f).transcript.is_file():
                verdict, why = "redo", "old outputs are backed up"
            if verdict == "work" and cfg.existing == "overwrite" and outputs(f).transcript.is_file():
                verdict, why = "redo", "old outputs are overwritten"
            if verdict == "work":
                part = batch.load_partial(f)
                if part is not None and part.done:
                    why = f"resumes: {int(part.seconds() // 60)}m{int(part.seconds() % 60):02d}s done in an earlier run"
            counts[verdict] = counts.get(verdict, 0) + 1
            if json_mode:
                print(json.dumps({"event": "plan", "file": str(f), "action": verdict, "why": why}), flush=True)
            elif verdict in ("work", "redo", "reuse"):
                print(f"{verdict:5s} {f}" + (f"  ({why})" if why else ""))
    finally:
        if batch.store is not None:
            await batch.store.close()
    line = ", ".join(f"{n} {k}" for k, n in sorted(counts.items())) or "no media files"
    left = left_out(filtered)
    if json_mode:
        print(json.dumps({"event": "summary", "plan": counts, "left_out": filtered}), flush=True)
    else:
        print(f"{len(files)} files: {line}" + (f" · left out: {left}" if left else ""), file=sys.stderr)
    return 0


def main(argv: Optional[List[str]] = None) -> int:
    argv = list(sys.argv[1:] if argv is None else argv)
    from . import front_door
    front_door.hand_over(argv)  # serve, api and ui: the Rust front door's when it's built (it doesn't come back)
    if "--debug" in argv:  # any command; what it starts (watched runs, the services) inherits it
        argv = [a for a in argv if a != "--debug"]
        os.environ["PYTTS_DEBUG"] = "1"
    # After a hard stop (second Ctrl-C) multiprocessing's resource tracker frees the pools' semaphores
    # and warns about each; that's expected, so keep it quiet (the tracker inherits this).
    quiet = "ignore:resource_tracker:UserWarning"
    if quiet not in os.environ.get("PYTHONWARNINGS", ""):
        os.environ["PYTHONWARNINGS"] = ",".join(filter(None, [os.environ.get("PYTHONWARNINGS"), quiet]))
    # Started from the Finder, launchd, systemd or cron, PATH is short: Homebrew's and the like go on it here, so
    # ffmpeg and the rest are found (and so is what pytts starts: watched runs, workers).
    from . import tools
    tools.fix_path()
    cmd = "run"
    if argv and argv[0] in COMMANDS:
        cmd, argv = argv[0], argv[1:]
    from . import logs
    logs.setup({"run": "run", "serve": "serve", "api": "api", "ui": "ui", "watch": "watch"}.get(cmd, "cli"))
    logs.log.debug("pytts %s %s (pid %d)", cmd, logs.command_line(argv), os.getpid())
    try:
        if cmd == "run":
            return run(argv)
        from . import commands
        return commands.dispatch(cmd, argv)
    except KeyboardInterrupt:
        print("\npytts: interrupted", file=sys.stderr)
        return 130
    except BrokenPipeError:  # `pytts search … | head`
        try:
            sys.stdout = None  # type: ignore[assignment]
        except Exception:
            pass
        return 0


if __name__ == "__main__":
    sys.exit(main())
