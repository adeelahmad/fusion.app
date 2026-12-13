"""Model-based restoration steps (run in a worker process; each keeps the signal sample-aligned):

  gtcrn      GTCRN denoiser (24K params, ONNX, streaming; 16 kHz)          ~15x realtime on 1 CPU core
  lavasr     LavaSR bandwidth extension to 48 kHz (+ its own denoiser)      pip: git+https://github.com/ysharma3501/LavaSR.git
  vocals     Demucs htdemucs vocal stem (music / TV under speech)          pip: demucs
  audiosep   AudioSep: keep what a text query describes ("audiosep:speech")  repo + checkpoint/ at audiosep_dir

Measured on LibriSpeech with white noise: gtcrn 10 -> 17.8 dB and 2 -> 12.9 dB SNR, lag 0.
"""

import logging
import os
import sys
from pathlib import Path
from typing import Any, Dict, List, Optional

from .audio import fit_length, resample

logger = logging.getLogger("pytts")

GTCRN_URL = "https://github.com/k2-fsa/sherpa-onnx/releases/download/speech-enhancement-models/gtcrn_simple.onnx"
LAVASR_PIP = "git+https://github.com/ysharma3501/LavaSR.git"
N_FFT, HOP = 512, 256
_MODELS: Dict[str, Any] = {}


def gtcrn_path(cache: Path) -> Path:
    dest = cache / "models" / "gtcrn_simple.onnx"
    if not dest.is_file():
        from .voice import download
        download(GTCRN_URL, dest)
    return dest


def _gtcrn(x, cache: Path, threads: int):
    """Streaming GTCRN over a 16 kHz signal: sqrt-hann STFT (512/256), one frame at a time with caches."""
    import numpy as np
    import onnxruntime as ort
    sess = _MODELS.get("gtcrn")
    if sess is None:
        so = ort.SessionOptions()
        so.intra_op_num_threads = 1
        so.inter_op_num_threads = 1
        sess = _MODELS["gtcrn"] = ort.InferenceSession(str(gtcrn_path(cache)), so, providers=["CPUExecutionProvider"])
    meta = sess.get_modelmeta().custom_metadata_map
    if len(x) < N_FFT:
        return np.asarray(x, np.float32)
    win = np.sqrt(0.5 - 0.5 * np.cos(2 * np.pi * np.arange(N_FFT) / N_FFT))
    xp = np.pad(np.asarray(x, np.float64), (HOP, HOP), mode="reflect")
    n = 1 + (len(xp) - N_FFT) // HOP
    caches = {k: np.zeros([int(v) for v in meta[k + "_shape"].split(",")], np.float32)
              for k in ("conv_cache", "tra_cache", "inter_cache")}
    mix = np.empty((1, 257, 1, 2), np.float32)
    out = np.zeros(N_FFT + HOP * (n - 1))
    block = 4096  # frames per vectorised STFT block (bounded memory for hour-long files)
    for b0 in range(0, n, block):
        idx = np.arange(N_FFT)[None, :] + HOP * np.arange(b0, min(n, b0 + block))[:, None]
        spec = np.fft.rfft(xp[idx] * win, axis=1)
        enh_all = np.empty_like(spec)
        for t in range(len(spec)):
            mix[0, :, 0, 0], mix[0, :, 0, 1] = spec[t].real, spec[t].imag
            enh, c1, c2, c3 = sess.run(None, {"mix": mix, **caches})
            caches = {"conv_cache": c1, "tra_cache": c2, "inter_cache": c3}
            enh_all[t] = enh[0, :, 0, 0] + 1j * enh[0, :, 0, 1]
        frames = np.fft.irfft(enh_all, N_FFT, axis=1) * win
        for t in range(len(frames)):
            s = (b0 + t) * HOP
            out[s:s + N_FFT] += frames[t]
    return out[HOP:HOP + len(x)].astype(np.float32)


def _lavasr(x16, cutoff: int, device: str, denoise: bool):
    """LavaSR v2 bandwidth extension: 16 kHz in, 48 kHz out, in 30 s chunks with 1 s crossfades."""
    import numpy as np
    import torch
    from LavaSR.enhancer.linkwitz_merge import FastLRMerge
    from LavaSR.model import LavaEnhance2
    model = _MODELS.get("lavasr")
    if model is None:
        model = _MODELS["lavasr"] = LavaEnhance2("YatharthS/LavaSR", device)
    model.bwe_model.lr_refiner = FastLRMerge(device=device, cutoff=int(cutoff), transition_bins=1024)
    chunk, over = 30 * 16000, 16000
    out = np.zeros(len(x16) * 3, np.float32)
    weight = np.zeros_like(out)
    for start in range(0, len(x16), chunk - over):
        piece = x16[start:start + chunk]
        if not len(piece):
            break
        with torch.inference_mode():
            y = model.enhance(torch.from_numpy(np.ascontiguousarray(piece))[None].to(device), enhance=True,
                              denoise=denoise).float().cpu().numpy().reshape(-1)
        y = fit_length(y, len(piece) * 3)
        w = np.ones(len(y), np.float32)
        ramp = min(over * 3, len(y))
        if start:
            w[:ramp] = np.linspace(0, 1, ramp, dtype=np.float32)
        out[start * 3:start * 3 + len(y)] += y * w
        weight[start * 3:start * 3 + len(y)] += w
        if start + chunk >= len(x16):
            break
    return (out / np.maximum(weight, 1e-6)).astype(np.float32)


def _demucs_vocals(x, sr: int, device: str):
    import numpy as np
    import torch
    from demucs.apply import apply_model
    from demucs.pretrained import get_model
    model = _MODELS.get("demucs")
    if model is None:
        model = _MODELS["demucs"] = get_model("htdemucs").eval()
    msr = model.samplerate
    y = resample(x, sr, msr)
    wav = torch.from_numpy(np.stack([y, y]))
    ref = wav.mean(0)
    mean, std = ref.mean(), ref.std() + 1e-8
    with torch.inference_mode():
        stems = apply_model(model, ((wav - mean) / std)[None], device=device, split=True, overlap=0.25,
                            progress=False)[0]
    voc = (stems[model.sources.index("vocals")] * std + mean).mean(0).cpu().numpy()
    return fit_length(voc.astype(np.float32), len(y)), msr


def _audiosep(x, sr: int, query: str, device: str, repo: str):
    """AudioSep (Separate Anything You Describe): keep the sound the query describes, at 32 kHz."""
    import numpy as np
    import torch
    root = Path(repo).expanduser()
    ckpt = root / "checkpoint" / "audiosep_base_4M_steps.ckpt"
    if not ckpt.is_file():
        raise RuntimeError(f"AudioSep checkpoint missing: {ckpt} (clone github.com/Audio-AGI/AudioSep and put "
                           "the two files from huggingface.co/spaces/Audio-AGI/AudioSep/tree/main/checkpoint in it)")
    model = _MODELS.get("audiosep")
    if model is None:
        sys.path.insert(0, str(root))
        here = os.getcwd()
        os.chdir(root)  # its CLAP encoder loads checkpoint/... relative to the working directory
        try:
            from pipeline import build_audiosep
            model = _MODELS["audiosep"] = build_audiosep(config_yaml=str(root / "config" / "audiosep_base.yaml"),
                                                         checkpoint_path=str(ckpt), device=device)
        finally:
            os.chdir(here)
    y = resample(x, sr, 32000)
    with torch.no_grad():
        cond = model.query_encoder.get_query_embed(modality="text", text=[query or "speech"], device=device)
        batch = {"mixture": torch.from_numpy(np.ascontiguousarray(y))[None, None].to(device), "condition": cond}
        if len(y) > 32000 * 30:
            sep = np.squeeze(model.ss_model.chunk_inference(batch))
        else:
            sep = model.ss_model(batch)["waveform"].squeeze().cpu().numpy()
    return fit_length(np.asarray(sep, np.float32), len(y)), 32000


_ISOLATOR = None
ISOLATE_BLOCK_S = 300.0   # outer blocks: long recordings never sit on the device whole
ISOLATE_OVERLAP_S = 4.0   # crossfaded; inside each block the model runs its own 8 s windows


def isolate_device(device: str):
    """Where the Inworld isolator will run, and why not on a GPU: ('cuda'|'mps'|'cpu', reason)."""
    import torch
    mps = getattr(torch.backends, "mps", None)
    cuda, has_mps = torch.cuda.is_available(), bool(mps is not None and mps.is_available())
    if not (cuda or has_mps):
        return "cpu", "no GPU"
    if device == "cpu":
        return "cpu", "device: cpu in your settings"
    if cuda:
        return "cuda", ""
    try:
        from inworld.voice_isolation import isolator as iso
        if torch.torch_version.TorchVersion(torch.__version__) < iso.MPS_MIN_TORCH:
            return "cpu", f"torch {torch.__version__} is older than {iso.MPS_MIN_TORCH}, the first that runs it on MPS"
        return ("mps", "") if iso.default_device().type == "mps" else ("cpu", "this macOS's Metal FFT is missing or wrong")
    except Exception as e:  # a newer package layout: let it pick
        return "mps", f"({type(e).__name__})"


def _isolate(x, sr: int, device: str, arg: str = ""):
    """Inworld Voice Isolator (offline v1, 64M params, 48 kHz, Apache-2.0): the voice kept, noise and
    music removed. Sample-aligned; returns (audio at 48 kHz, 48000). `arg` = the model's window in
    seconds (default its own 8 s; smaller needs less memory). Device: CUDA, else the Apple GPU when
    torch >= 2.6 and its FFT works, else the CPU (works, but tens of times slower than real time)."""
    global _ISOLATOR
    import numpy as np
    from inworld import voice_isolation as vi
    if _ISOLATOR is None:
        from .provision import SetupError, isolator_model
        try:
            weights = str(isolator_model())
        except SetupError:
            weights = "inworld/voice-isolator"  # its own Hub download
        dev = device if device in ("cuda", "cpu") else None   # None: its own CUDA > MPS > CPU check
        _ISOLATOR = vi.VoiceIsolator(weights, device=dev)
    win = {}
    if arg.strip():
        try:
            w = float(arg.strip().rstrip("s"))
        except ValueError:
            raise ValueError(f"isolate:<window seconds>, got {arg!r}") from None
        win = {"chunk_seconds": w, "overlap_seconds": w / 4}
    out_sr = int(vi.SR)
    x = resample(np.asarray(x, np.float32), sr, out_sr)
    block, ov = int(ISOLATE_BLOCK_S * out_sr), int(ISOLATE_OVERLAP_S * out_sr)

    def run(seg):
        y = np.asarray(_ISOLATOR.isolate(seg, out_sr, **win), dtype=np.float32).reshape(-1)
        return fit_length(y, len(seg))
    if len(x) <= block:
        return run(x), out_sr
    return blend_blocks(x, run, block, ov), out_sr


def blend_blocks(x, fn, block: int, overlap: int):
    """fn over overlapping blocks of x, crossfaded linearly; output aligned with x, same length."""
    import numpy as np
    n = len(x)
    out = np.zeros(n, np.float32)
    wsum = np.zeros(n, np.float32)
    start = 0
    while True:
        end = min(start + block, n)
        y = fit_length(np.asarray(fn(x[start:end]), np.float32), end - start)
        w = np.ones(end - start, np.float32)
        f = min(overlap, end - start)
        if start > 0:
            w[:f] = np.linspace(0, 1, f, dtype=np.float32)
        if end < n:
            w[-f:] = np.linspace(1, 0, f, dtype=np.float32)
        out[start:end] += y * w
        wsum[start:end] += w
        if end == n:
            break
        start = end - overlap
    return out / np.maximum(wsum, 1e-6)


def run_steps(in_wav: str, out_wav: str, steps: List[str], device: str, cache: str, audiosep_dir: str = "",
              bandwidth_hz: Optional[int] = None, threads: int = 1) -> Dict[str, Any]:
    """Apply the model steps in order to a mono WAV; writes out_wav at the last step's rate.
    Returns {"sample_rate", "seconds", "steps": [...applied...]}."""
    import numpy as np
    import soundfile as sf
    from .settings import torch_device
    x, sr = sf.read(in_wav, dtype="float32")
    if x.ndim > 1:
        x = x.mean(axis=1)
    n_seconds = len(x) / sr
    done = []
    for step in steps:
        name, _, arg = step.partition(":")
        if name == "gtcrn":
            x = _gtcrn(resample(x, sr, 16000), Path(cache), threads)
            sr = 16000
        elif name == "lavasr":
            cutoff = min(sr // 2, int(bandwidth_hz or sr // 2), 8000)
            x16 = resample(x, sr, 16000)
            x = _lavasr(x16, max(cutoff, 2000), torch_device(device), denoise=arg.lower() in ("denoise", "1", "true"))
            sr = 48000
        elif name == "isolate":
            x, sr = _isolate(x, sr, device, arg)
        elif name == "vocals":
            x, sr = _demucs_vocals(x, sr, torch_device(device))
        elif name == "audiosep":
            if not audiosep_dir:
                raise RuntimeError("audiosep needs audiosep_dir (a clone of github.com/Audio-AGI/AudioSep)")
            x, sr = _audiosep(x, sr, arg, torch_device(device), audiosep_dir)
        else:
            continue
        done.append(step)
    x = fit_length(x, int(round(n_seconds * sr)))
    peak = float(np.abs(x).max()) if len(x) else 0.0
    if peak > 0.999:  # models can overshoot; keep it from clipping in 16-bit
        x = x * (0.98 / peak)
    sf.write(out_wav, x, sr, subtype="PCM_16")
    return {"sample_rate": sr, "seconds": round(len(x) / sr, 3), "steps": done}


def available() -> Dict[str, str]:
    """Which model steps can run here (name -> '' if ready, else what's missing)."""
    import importlib.util
    out = {}
    out["gtcrn"] = "" if importlib.util.find_spec("onnxruntime") else "pip install onnxruntime"
    out["lavasr"] = "" if importlib.util.find_spec("LavaSR") else f"pip install {LAVASR_PIP}"
    out["vocals"] = "" if importlib.util.find_spec("demucs") else "pip install demucs"
    try:
        out["isolate"] = "" if importlib.util.find_spec("inworld.voice_isolation") else "pip install inworld-voice-isolation"
    except (ImportError, ValueError):
        out["isolate"] = "pip install inworld-voice-isolation"
    out["audiosep"] = "" if importlib.util.find_spec("torch") else "pip install torch (+ audiosep_dir)"
    return out
