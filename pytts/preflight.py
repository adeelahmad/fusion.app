"""Before a run: make sure the tools and models exist (fetching or building what's missing when
auto_install is on), and decide which optional stages can run. A stage that can't is switched off
with a one-line reason rather than failing every file."""

import dataclasses
import shlex
import subprocess
import sys
from pathlib import Path
from typing import Any, Callable, Dict, List, Tuple

from . import audio as A
from . import bootstrap, provision
from .settings import CACHE_DIR, CONFIG_FILE, Settings

Log = Callable[[str], None]


def explicit_steps(cfg: Settings) -> List[str]:
    spec = (cfg.enhance or "off").strip().lower()
    if spec in ("", "off", "none", "auto"):
        return []
    return [s.split(":")[0] for s in A.parse_steps(cfg.enhance)]


def check(cfg: Settings, log: Log, need_whisper: bool = True) -> Tuple[Settings, Dict[str, Any], str]:
    """Returns (settings with resolved tool paths, features {stage: '' | why off}, voice model path)."""
    auto = cfg.auto_install
    dev = cfg.device
    if not A.ffmpeg_exe():
        why = bootstrap.ensure(["ffmpeg"], dev, auto, log)["ffmpeg"]
        if not A.ffmpeg_exe():
            raise SystemExit("ffmpeg not found. Install it (macOS: brew install ffmpeg; Debian/Ubuntu: "
                             f"sudo apt-get install -y ffmpeg) or let pytts add its own ({why})")
    if need_whisper:
        if not Path(cfg.whisper_bin).is_file():
            if not auto:
                raise SystemExit(f"whisper.cpp not found at {cfg.whisper_bin}. Build it with: pytts setup whisper "
                                 "(or set whisper_bin)")
            try:
                cfg = dataclasses.replace(cfg, whisper_bin=str(provision.build_whisper(dev, log=log)))
            except provision.SetupError as e:
                raise SystemExit(f"whisper.cpp isn't available: {e}") from None
        if cfg.model.startswith("hf:"):
            try:
                cfg = dataclasses.replace(cfg, model=str(provision.hf_model(cfg.model, log)))
            except provision.SetupError as e:
                raise SystemExit(str(e)) from None
        if not Path(cfg.model).is_file():
            raise SystemExit(f"model not found: {cfg.model}\n  set it once in {CONFIG_FILE} (model: /path/to/ggml.bin "
                             "or hf:<user>/<repo>/<file>), or pass -m; large-v3/turbo resolve under the folder "
                             "holding runs/ (PYTTS_ROOT)")
        try:
            shlex.split(cfg.whisper_args)
        except ValueError as e:
            raise SystemExit(f"can't parse whisper_args {cfg.whisper_args!r}: {e}") from None

    wanted = []
    if cfg.vad:
        wanted.append("vad")
    if cfg.classify:
        wanted.append("classify")
    if cfg.diarize != "off":
        wanted.append("voice")
        if cfg.diarize == "pyannote":
            wanted.append("pyannote")
    if cfg.translate:
        wanted.append("translate")
    steps = explicit_steps(cfg)
    if (cfg.enhance or "").strip().lower() == "auto":
        steps = list(dict.fromkeys([cfg.denoiser, "gtcrn", "lavasr"]))
    wanted += [s for s in steps if s in bootstrap.FEATURES]
    status = bootstrap.ensure(wanted, dev, auto, log) if wanted else {}

    features: Dict[str, Any] = {}
    features["vad"] = status.get("vad", "") if cfg.vad else "off"
    features["classify"] = status.get("classify", "") if cfg.classify else "off"
    features["voice"] = status.get("voice", "") if cfg.diarize != "off" else "off"
    features["translate"] = status.get("translate", "") if cfg.translate else "off"
    voice_model = ""
    if not features["voice"]:
        from .voice import ensure_model
        try:
            voice_model = str(ensure_model(cfg.voice_model, CACHE_DIR))
        except Exception as e:  # offline, or a bad path
            features["voice"] = f"no voice model ({type(e).__name__}: {e})"
    if cfg.diarize == "pyannote" and status.get("pyannote"):
        log(f"pyannote: {status['pyannote']}; speaker turns will come from CAM++ clustering")
    if not features["translate"]:
        features["translate"] = translator_ready(cfg, auto, log)

    restore = {s: "" for s in A.DSP_STEPS}
    for s in A.MODEL_STEPS:
        restore[s] = status.get(s, "") if s in status else ("" if bootstrap.have(_module(s)) else "not installed")
    if "audiosep" in steps and not restore["audiosep"]:
        if not provision.audiosep_ready(cfg.audiosep_dir):
            if auto:
                try:
                    cfg = dataclasses.replace(cfg, audiosep_dir=str(provision.setup_audiosep(device=dev, log=log)))
                except provision.SetupError as e:
                    restore["audiosep"] = str(e)
            else:
                restore["audiosep"] = "audiosep_dir has no checkpoints: pytts setup audiosep"
    features["restore"] = restore
    for s in explicit_steps(cfg):
        if restore.get(s):
            raise SystemExit(f"enhance step {s} can't run: {restore[s]}")
    if "isolate" in steps and not restore.get("isolate"):
        warn_isolate_cpu(cfg.device, log)
    return cfg, features, voice_model


def warn_isolate_cpu(device: str, log: Log) -> None:
    """The isolator is GPU-sized: on a CPU it runs tens of times slower than real time."""
    try:
        from .restore import isolate_device
        where, why = isolate_device(device)
    except Exception as e:  # torch itself broken: the step will say so when it runs
        log(f"isolate: can't check its device ({type(e).__name__}: {e})")
        return
    if where != "cpu":
        return
    fix = ""
    if "older than" in why:
        cmd = bootstrap.installer()
        if cmd:
            fix = " · upgrade: " + " ".join(shlex.quote(c) for c in cmd + ["-U", "torch>=2.6", "torchaudio"])
    log(f"isolate will run on the CPU ({why}): expect it to take far longer than the audio; "
        f"enhance gtcrn is the fast denoiser{fix}")


def _module(step: str) -> str:
    return {"gtcrn": "onnxruntime", "isolate": "inworld.voice_isolation", "lavasr": "LavaSR", "vocals": "demucs",
            "audiosep": "torchlibrosa"}[step]


def translator_ready(cfg: Settings, auto: bool, log: Log) -> str:
    d = Path(cfg.translator_dir)
    if not (d / "serve.py").is_file() or not (d / "export").is_dir():
        return f"translator not found at {d} (set translator_dir)"
    # Loading it once in a throwaway process catches a broken install before any file waits on it;
    # remembered per interpreter + translator version so later runs don't pay for the check.
    stamp = CACHE_DIR / "translator.ok"
    sig = f"{sys.executable}|{d.resolve()}|{(d / 'serve.py').stat().st_mtime_ns}|{(d / 'export').stat().st_mtime_ns}"
    try:
        if stamp.read_text() == sig:
            return ""
    except OSError:
        pass
    probe = [sys.executable, "-c", "import sys; sys.path.insert(0, sys.argv[1]); import serve", str(d)]
    try:
        r = subprocess.run(probe, capture_output=True, text=True, timeout=300)
    except (OSError, subprocess.SubprocessError) as e:
        return f"translator check failed: {e}"
    if r.returncode == 0:
        _remember(stamp, sig)
        return ""
    req = d / "requirements.txt"
    if "ModuleNotFoundError" in r.stderr and req.is_file() and auto and bootstrap.can_install()[0]:
        cmd = (bootstrap.installer() or [sys.executable, "-m", "pip", "install"]) + ["-r", str(req)]
        log(f"installing the translator's requirements ({req})")
        subprocess.run(cmd, stdout=sys.stderr, stderr=sys.stderr)
        r = subprocess.run(probe, capture_output=True, text=True, timeout=300)
        if r.returncode == 0:
            _remember(stamp, sig)
            return ""
    last = [l for l in r.stderr.splitlines() if l.strip()][-1:] or ["?"]
    return f"translator doesn't load: {last[0][:160]}"


def _remember(stamp: Path, sig: str) -> None:
    try:
        stamp.parent.mkdir(parents=True, exist_ok=True)
        stamp.write_text(sig)
    except OSError:
        pass
