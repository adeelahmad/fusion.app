"""Things pytts can fetch or build for itself (standard library only):

  whisper.cpp   cloned and built into ~/.config/pytts/whisper.cpp (CUDA when nvcc is there, Metal on macOS)
  AudioSep      cloned into ~/.config/pytts/audiosep with its two checkpoints from the authors' HF Space
  models        hf:<user>/<repo>/<path> -> downloaded into the cache (HF_TOKEN for private repos)
"""

import os
import shutil
import subprocess
import sys
import tarfile
import tempfile
import time
import urllib.parse
import urllib.request
from pathlib import Path
from typing import Callable, List, Optional

from .settings import CACHE_DIR, HOME, built_whisper, detect_device

WHISPER_REPO = "https://github.com/ggml-org/whisper.cpp"
AUDIOSEP_REPO = "https://github.com/Audio-AGI/AudioSep"
AUDIOSEP_CKPT = "https://huggingface.co/spaces/Audio-AGI/AudioSep/resolve/main/checkpoint/"
AUDIOSEP_FILES = ("audiosep_base_4M_steps.ckpt", "music_speech_audioset_epoch_15_esc_89.98.pt")

Log = Callable[[str], None]


class SetupError(RuntimeError):
    """Can't set this up here; the message says why and what would fix it."""


def _log(msg: str) -> None:
    print(f"pytts: {msg}", file=sys.stderr, flush=True)


def ssl_context():
    """Certificates for downloads: the OS trust store on macOS/Windows (truststore: Keychain, incl. any
    company CA), else OpenSSL's defaults (SSL_CERT_FILE honoured) plus certifi's bundle. Standalone
    Pythons (uv's, python.org's) often can't verify anything without this."""
    import ssl
    if sys.platform in ("darwin", "win32"):
        try:
            import truststore
            return truststore.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
        except Exception:
            pass
    ctx = ssl.create_default_context()
    try:
        import certifi
        ctx.load_verify_locations(certifi.where())
    except Exception:
        pass
    return ctx


def fetch(url: str, dest: Path, log: Log = _log, token: Optional[str] = None) -> Path:
    """Download url to dest (atomically), reporting progress for big files."""
    dest.parent.mkdir(parents=True, exist_ok=True)
    tmp = dest.with_name(dest.name + ".partial")
    req = urllib.request.Request(url, headers={"User-Agent": "pytts"})
    if token:
        req.add_header("Authorization", f"Bearer {token}")
    try:
        with urllib.request.urlopen(req, timeout=120, context=ssl_context()) as r, open(tmp, "wb") as f:
            total = int(r.headers.get("Content-Length") or 0)
            done, last = 0, 0.0
            while True:
                block = r.read(1 << 20)
                if not block:
                    break
                f.write(block)
                done += len(block)
                if total > 20 << 20 and time.time() - last > 5:
                    last = time.time()
                    log(f"  {dest.name}: {done >> 20} / {total >> 20} MB")
    except Exception as e:
        try:
            tmp.unlink()
        except OSError:
            pass
        raise SetupError(f"download failed: {url}: {e}") from None
    os.replace(tmp, dest)
    return dest


def _run(cmd: List[str], log: Log, cwd: Optional[Path] = None) -> None:
    log("$ " + " ".join(str(c) for c in cmd))
    r = subprocess.run([str(c) for c in cmd], cwd=cwd, stdout=sys.stderr, stderr=sys.stderr)
    if r.returncode != 0:
        raise SetupError(f"{Path(str(cmd[0])).name} failed (exit {r.returncode})")


def _checkout(repo: str, dest: Path, branch: str, log: Log) -> None:
    """git clone --depth 1, or the branch tarball when git isn't installed."""
    if dest.is_dir() and any(dest.iterdir()):
        return
    git = shutil.which("git")
    if git:
        _run([git, "clone", "--depth", "1", repo, str(dest)], log)
        return
    with tempfile.TemporaryDirectory() as t:
        tgz = fetch(f"{repo}/archive/refs/heads/{branch}.tar.gz", Path(t) / "src.tgz", log)
        with tarfile.open(tgz) as tar:
            try:
                tar.extractall(t, filter="data")
            except TypeError:  # Python < 3.12
                tar.extractall(t)
        top = next(p for p in Path(t).iterdir() if p.is_dir())
        shutil.move(str(top), str(dest))


# --------------------------------------------------------------------------- #
# whisper.cpp
# --------------------------------------------------------------------------- #
def _nvcc() -> Optional[str]:
    for cand in (shutil.which("nvcc"), "/usr/local/cuda/bin/nvcc", "/opt/cuda/bin/nvcc"):
        if cand and Path(cand).is_file():
            return cand
    return None


def _compiler() -> Optional[str]:
    for name in ("c++", "clang++", "g++") + (("cl",) if os.name == "nt" else ()):
        if shutil.which(name):
            return name
    return None


def whisper_fix() -> str:
    if sys.platform == "darwin":
        return "xcode-select --install   (then run: pytts setup whisper)"
    if os.name == "nt":
        return ("Visual Studio Build Tools with 'Desktop development with C++', then run pytts setup whisper from a "
                "'Developer PowerShell'; or set whisper_bin to a whisper-cli.exe you have")
    return "sudo apt-get install -y build-essential git   (or your distro's compiler; then: pytts setup whisper)"


def build_whisper(device: str = "", dest: Optional[Path] = None, log: Log = _log) -> Path:
    """Clone and build whisper.cpp's CLI; returns the binary. GPU: CUDA when nvcc is installed
    (else a CPU build and a note), Metal on macOS (whisper.cpp's default there)."""
    dest = dest or HOME / "whisper.cpp"
    binary = built_whisper(dest)
    if binary is not None:
        return binary
    device = device or detect_device()
    if not _compiler():
        raise SetupError(f"building whisper.cpp needs a C/C++ compiler; install one: {whisper_fix()}")
    cmake = shutil.which("cmake")
    if not cmake:  # the cmake/ninja PyPI wheels carry the binaries
        from .bootstrap import ensure
        status = ensure(["build"], device, True, log)
        bindir = Path(sys.executable).parent
        cmake = shutil.which("cmake") or (str(bindir / "cmake") if (bindir / "cmake").is_file() else None)
        if not cmake:
            raise SetupError(f"building whisper.cpp needs cmake ({status['build'] or 'not found'})")
    ninja = shutil.which("ninja") or (str(Path(cmake).with_name("ninja")) if Path(cmake).with_name("ninja").is_file()
                                       else None)
    log(f"building whisper.cpp in {dest} (one-off, a few minutes)")
    dest.parent.mkdir(parents=True, exist_ok=True)
    _checkout(WHISPER_REPO, dest, "master", log)
    flags = ["-DCMAKE_BUILD_TYPE=Release", "-DWHISPER_BUILD_TESTS=OFF", "-DWHISPER_BUILD_EXAMPLES=ON"]
    if ninja:
        flags += ["-G", "Ninja", f"-DCMAKE_MAKE_PROGRAM={ninja}"]
    if device == "cuda":
        nvcc = _nvcc()
        if nvcc:
            flags += ["-DGGML_CUDA=ON", f"-DCMAKE_CUDA_COMPILER={nvcc}"]
        else:
            log("no CUDA toolkit (nvcc) found: building whisper.cpp for CPU. For the GPU build install the "
                "toolkit (e.g. sudo apt-get install -y nvidia-cuda-toolkit), delete "
                f"{dest / 'build'} and run: pytts setup whisper")
    _run([cmake, "-S", str(dest), "-B", str(dest / "build"), *flags], log)
    _run([cmake, "--build", str(dest / "build"), "--config", "Release", "-j", str(os.cpu_count() or 4),
          "--target", "whisper-cli"], log)
    binary = built_whisper(dest)
    if binary is None:
        raise SetupError(f"whisper.cpp built but there's no whisper-cli in {dest / 'build' / 'bin'}")
    return binary


# --------------------------------------------------------------------------- #
# AudioSep
# --------------------------------------------------------------------------- #
def audiosep_ready(path: str) -> bool:
    return bool(path) and all((Path(path) / "checkpoint" / f).is_file() for f in AUDIOSEP_FILES)


def setup_audiosep(dest: Optional[Path] = None, device: str = "", log: Log = _log) -> Path:
    dest = dest or HOME / "audiosep"
    log(f"setting up AudioSep in {dest} (code + ~1.5 GB of checkpoints)")
    _checkout(AUDIOSEP_REPO, dest, "main", log)
    for name in AUDIOSEP_FILES:
        target = dest / "checkpoint" / name
        if not target.is_file():
            fetch(AUDIOSEP_CKPT + urllib.parse.quote(name), target, log)
    from .bootstrap import ensure
    why = ensure(["audiosep"], device, True, log)["audiosep"]
    if why:
        raise SetupError(f"AudioSep's packages: {why}")
    return dest


# --------------------------------------------------------------------------- #
# Inworld voice isolator
# --------------------------------------------------------------------------- #
def isolator_model(log: Log = _log) -> Path:
    """The voice isolator's offline weights (256 MB), fetched once into pytts's cache with pytts's own
    certificates and checked against the sha256 its package pins. Falls back to the package's own
    Hugging Face download when its registry looks different."""
    try:
        from inworld.voice_isolation import registry
    except ImportError as e:
        raise SetupError(f"inworld-voice-isolation isn't installed ({e}): pytts setup isolate") from None
    try:
        entry = registry.MODELS[registry.MODE_MODELS["offline"]]
        repo, name, rev, sha = entry["repo_id"], entry["filename"], entry["revision"], entry["sha256"]
    except (AttributeError, KeyError, TypeError):
        try:
            return Path(registry.resolve(registry.REPO_ID, "offline"))
        except Exception as e:
            raise SetupError(f"voice isolator weights: {e}") from None
    dest = CACHE_DIR / "models" / "inworld" / rev[:12] / name
    if dest.is_file() and dest.stat().st_size > 0:
        return dest
    log(f"downloading the Inworld voice isolator ({repo}/{name}, 256 MB)")
    fetch(f"https://huggingface.co/{repo}/resolve/{rev}/{urllib.parse.quote(name)}", dest, log,
          token=os.environ.get("HF_TOKEN") or os.environ.get("HUGGINGFACE_TOKEN"))
    if sha and registry.sha256_file(str(dest)) != sha:
        dest.unlink()
        raise SetupError(f"voice isolator weights from {repo} don't match the checksum its package pins")
    return dest


# --------------------------------------------------------------------------- #
# Hugging Face model files
# --------------------------------------------------------------------------- #
def hf_model(spec: str, log: Log = _log) -> Path:
    """hf:<user>/<repo>/<path/in/repo>[@revision] -> a local file in the cache."""
    ref = spec[3:].strip().strip("/")
    ref, _, rev = ref.partition("@")
    parts = ref.split("/")
    if len(parts) < 3:
        raise SetupError(f"model {spec!r}: expected hf:<user>/<repo>/<file>")
    repo, path = "/".join(parts[:2]), "/".join(parts[2:])
    dest = CACHE_DIR / "models" / "hf" / repo / (rev or "main") / path
    if dest.is_file() and dest.stat().st_size > 0:
        return dest
    url = f"https://huggingface.co/{repo}/resolve/{rev or 'main'}/{urllib.parse.quote(path)}"
    log(f"downloading {repo}/{path}")
    return fetch(url, dest, log, token=os.environ.get("HF_TOKEN") or os.environ.get("HUGGINGFACE_TOKEN"))
