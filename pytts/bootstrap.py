"""Dependencies, installed on demand. Standard library only: the launcher runs this before anything
else exists.

  python -m pytts.bootstrap base    what a default run needs on this machine (the launcher's first run);
                                    marks the environment ready so later starts skip all checks
  ensure(["vad", "voice"], device)  from pytts itself: add what the requested features lack

Packages go into the interpreter pytts runs under, and only when that is a virtual (or conda)
environment: never into a system Python. uv is used when present (the launcher fetches it), else pip.
Torch comes in the build for the machine: CUDA on NVIDIA (PyPI's Linux wheels), Metal/MPS on Apple
Silicon (PyPI's macOS wheels), the small CPU build elsewhere (PyTorch's CPU index).
"""

import importlib
import importlib.util
import os
import shutil
import subprocess
import sys
from pathlib import Path
from typing import Callable, Dict, Iterable, List, Optional, Sequence, Tuple

from .settings import HOME, detect_device

BASE_TAG = "3"  # the launcher's BASE_TAG must match: bump both when the base set changes
LAVASR_PIP = "git+https://github.com/ysharma3501/LavaSR.git"
TORCH_CPU_INDEX = "https://download.pytorch.org/whl/cpu"
TORCH_FAMILY = ("torch", "torchaudio", "torchvision")

Req = Tuple[str, str]  # (import name, pip requirement)
CORE: Tuple[Req, ...] = (("numpy", "numpy"), ("soundfile", "soundfile"), ("scipy", "scipy"), ("soxr", "soxr"),
                         ("aiosqlite", "aiosqlite"), ("rich", "rich"), ("psutil", "psutil"), ("yaml", "pyyaml"),
                         ("certifi", "certifi"), ("truststore", "truststore"))
TORCH: Tuple[Req, ...] = (("torch", "torch"),)
TORCHAUDIO: Tuple[Req, ...] = (("torchaudio", "torchaudio"),)
ONNX: Tuple[Req, ...] = (("onnxruntime", "onnxruntime"),)
FEATURES: Dict[str, Tuple[Req, ...]] = {
    "core": CORE,
    "ffmpeg": (("imageio_ffmpeg", "imageio-ffmpeg"),),          # only when there's no ffmpeg on PATH
    "vad": TORCH + (("silero_vad", "silero-vad"),),
    "classify": TORCH + (("inavamos", "inavamos"),),
    "voice": ONNX,
    "gtcrn": ONNX,
    "translate": TORCH,
    "pyannote": TORCH + TORCHAUDIO + (("pyannote.audio", "pyannote.audio"),),
    "lavasr": TORCH + (("LavaSR", LAVASR_PIP),),
    "vocals": TORCH + TORCHAUDIO + (("demucs", "demucs"),),
    "isolate": TORCH + TORCHAUDIO + (("inworld.voice_isolation", "inworld-voice-isolation"),),  # Python 3.10+
    "audiosep": TORCH + TORCHAUDIO + (
        ("torchvision", "torchvision"), ("lightning", "lightning"), ("transformers", "transformers"),
        ("torchlibrosa", "torchlibrosa"), ("librosa", "librosa"), ("ftfy", "ftfy"), ("braceexpand", "braceexpand"),
        ("webdataset", "webdataset"), ("h5py", "h5py"), ("pandas", "pandas"), ("huggingface_hub", "huggingface_hub")),
    "build": (("cmake", "cmake"), ("ninja", "ninja")),          # to build whisper.cpp when they're missing
    "soc": (("actop", "actop"),),                               # Apple Silicon clocks/throttle/bandwidth (3.11+)
    "tui": (("textual", "textual"),),                           # pytts voices
    "web": (("aiohttp", "aiohttp"),),                           # pytts serve
    "pdf": (("fpdf", "fpdf2"),),                                # PDF exports
    "sentiment": (("vaderSentiment", "vaderSentiment"),),       # sentiment of what people say
    "rag": (("lancedb", "lancedb"), ("pyarrow", "pyarrow")),    # asking collections (retrieval)
    "embed": (("fastembed", "fastembed"),),                     # local embeddings for retrieval
    "nodes": (("cryptography", "cryptography"), ("noise.connection", "noiseprotocol")),  # other nodes (Noise)
    "backup": (("cryptography", "cryptography"),),  # encrypted backups (AES-GCM)
    "sensevoice": (("sherpa_onnx", "sherpa-onnx"),),            # emotions and sounds in each line (SenseVoice)
}
BASE = ("core", "vad", "classify", "voice")


def apple_silicon() -> bool:
    import platform
    return sys.platform == "darwin" and platform.machine() == "arm64"


def base_features() -> List[str]:
    from . import tools
    feats = list(BASE) + (["ffmpeg"] if tools.find("ffmpeg") is None else [])
    if apple_silicon() and sys.version_info >= (3, 11):
        feats.append("soc")
    return feats

Log = Callable[[str], None]


def _log(msg: str) -> None:
    try:
        print(f"pytts: {msg}", file=sys.stderr, flush=True)
    except (OSError, ValueError):
        pass


def have(module: str) -> bool:
    try:
        return importlib.util.find_spec(module) is not None
    except (ImportError, ValueError):
        return False


def missing(features: Iterable[str]) -> List[Req]:
    out: Dict[str, Req] = {}
    for f in features:
        for mod, req in FEATURES[f]:
            if mod not in out and not have(mod):
                out[mod] = (mod, req)
    return list(out.values())


def in_env() -> bool:
    return sys.prefix != sys.base_prefix or os.environ.get("CONDA_PREFIX") == sys.prefix


def can_install() -> Tuple[bool, str]:
    if os.environ.get("PYTTS_NO_INSTALL"):
        return False, "PYTTS_NO_INSTALL is set"
    if in_env() or os.environ.get("PYTTS_ALLOW_PIP"):
        return True, ""
    return False, (f"{sys.executable} is a system Python; run pytts through its launcher (bin/pytts), "
                   "or set PYTTS_PYTHON to a virtualenv's python")


def uv_exe() -> Optional[str]:
    for cand in (os.environ.get("PYTTS_UV"), str(HOME / "bin" / "uv"), shutil.which("uv")):
        if cand and Path(cand).is_file() and os.access(cand, os.X_OK):
            return cand
    return None


def installer() -> Optional[List[str]]:
    uv = uv_exe()
    if uv and sys.prefix != sys.base_prefix:
        return [uv, "pip", "install", "--python", sys.executable]
    if have("pip"):
        return [sys.executable, "-m", "pip", "install", "--disable-pip-version-check"]
    if uv:
        return [uv, "pip", "install", "--python", sys.executable, "--system"]
    return None


def pip_command(reqs: Sequence[str], device: str) -> List[List[str]]:
    """The install command(s) for these requirements on this device: torch first (from the right
    index), then the rest (which then see torch as already satisfied)."""
    base = installer() or [sys.executable, "-m", "pip", "install"]
    torch_like = [r for r in reqs if r in TORCH_FAMILY]
    rest = [("onnxruntime-gpu" if r == "onnxruntime" and device == "cuda" and sys.platform != "darwin" else r)
            for r in reqs if r not in TORCH_FAMILY]
    cmds = []
    if torch_like:
        index = os.environ.get("PYTTS_TORCH_INDEX") or (
            TORCH_CPU_INDEX if device == "cpu" and sys.platform.startswith("linux") else "")
        cmds.append(base + torch_like + (["--index-url", index] if index else []))
    if rest:
        cmds.append(base + rest)
    return cmds


def install(reqs: Sequence[str], device: str, log: Log = _log) -> str:
    """Install requirements into this interpreter; '' on success, else why not."""
    ok, why = can_install()
    if not ok:
        return why
    if installer() is None:
        return f"no installer: {sys.executable} has no pip and uv isn't available"
    for cmd in pip_command(reqs, device):
        log("installing " + " ".join(a for a in cmd[cmd.index("install") + 1:] if not a.startswith("-")
                                      and "://" not in a and a != sys.executable))
        try:
            r = subprocess.run(cmd, stdout=sys.stderr, stderr=sys.stderr)
        except OSError as e:
            return f"{cmd[0]}: {e}"
        if r.returncode != 0:
            return f"install failed (exit {r.returncode}): {' '.join(cmd)}"
    importlib.invalidate_caches()
    return ""


def fix_hint(reqs: Sequence[str], device: str) -> str:
    return " && ".join(" ".join(c) for c in pip_command(reqs, device))


def ensure(features: Iterable[str], device: str = "", auto: bool = True, log: Log = _log) -> Dict[str, str]:
    """feature -> '' when ready, else what's missing and the command that fixes it."""
    features = list(dict.fromkeys(features))
    device = device or detect_device()
    need = missing(features)
    failed = ""
    if need and auto:
        failed = install([r for _, r in need], device, log)
        if failed:
            log(failed)
    out = {}
    for f in features:
        lacking = [req for mod, req in FEATURES[f] if not have(mod)]
        if not lacking:
            out[f] = ""
        else:
            out[f] = f"needs {', '.join(lacking)}: {fix_hint(lacking, device)}"
    return out


def base(device: str = "", log: Log = _log) -> int:
    """The launcher's first-run install: everything a default run uses."""
    device = device or detect_device()
    feats = base_features()
    need = missing(feats)
    if need:
        log(f"setting up for {device.upper() if device != 'mps' else 'Apple Silicon (MPS)'}: "
            f"{len(need)} package{'s' * (len(need) != 1)} to install (first run only)")
    status = ensure(feats, device, True, log)
    if status["core"]:
        log(f"core packages missing: {status['core']}")
        return 1
    for f, why in status.items():
        if why:
            log(f"{f}: not installed ({why}); pytts runs without it")
    if in_env():
        try:
            (Path(sys.prefix) / ".pytts-base").write_text(BASE_TAG + "\n")
        except OSError:
            pass
    return 0


def main(argv: Optional[List[str]] = None) -> int:
    argv = sys.argv[1:] if argv is None else argv
    if argv[:1] == ["base"]:
        return base(argv[1] if len(argv) > 1 else "")
    print("usage: python -m pytts.bootstrap base [cuda|mps|cpu]", file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main())
