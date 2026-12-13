"""Unit 13's proof for the GTCRN denoiser: fusion-ml (rust/ml/src/gtcrn.rs: sherpa-onnx's OfflineSpeechDenoiser, the
same model streamed frame by frame with its caches) against the original's restore._gtcrn (numpy and onnxruntime), on LibriSpeech
utterances mixed with noise and hum, a long one (many frames: the caches carried through), exactly one frame, one
sample short of a frame, silence.

    cd rust/ml && CARGO_TARGET_DIR=../app/target cargo build --release --example gtcrn_probe
    python3.11 -I rust/tools/gtcrn_parity.py
"""

import glob
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

import numpy as np
import soundfile as sf

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
PROBE = os.path.join(ROOT, "rust", "app", "target", "release", "examples", "gtcrn_probe")
MODEL = os.environ.get("GTCRN", "/home/claude/tb/models/gtcrn_simple.onnx")
SPEECH = os.environ.get("SILERO_SPEECH", "/home/claude/tb/speech")
sys.path.insert(0, ROOT)

from pytts import restore as R  # noqa: E402

R.gtcrn_path = lambda cache: Path(MODEL)


def clips():
    rng = np.random.default_rng(11)
    out = {}
    utts = sorted(glob.glob(os.path.join(SPEECH, "*.wav")))[:4]
    for f in utts:
        x, _ = sf.read(f, dtype="float32")
        t = np.arange(len(x)) / 16000
        noisy = x + 0.03 * rng.standard_normal(len(x)) + 0.02 * np.sin(2 * np.pi * 50 * t)
        out[os.path.basename(f) + " + noise and hum"] = noisy.astype(np.float32)
    long = np.concatenate([sf.read(f, dtype="float32")[0] for f in utts] * 3)
    out["long (all of them, 3 times)"] = (long + 0.02 * rng.standard_normal(len(long))).astype(np.float32)
    out["one frame"] = (rng.standard_normal(512) * 0.1).astype(np.float32)
    out["one sample short"] = (rng.standard_normal(511) * 0.1).astype(np.float32)
    out["silence 1 s"] = np.zeros(16000, np.float32)
    return out


def main():
    work = tempfile.mkdtemp(prefix="gtcrn-parity-")
    data = clips()
    files = []
    for i, (name, x) in enumerate(data.items()):
        p = os.path.join(work, f"{i:02d}.f32")
        x.tofile(p)
        files.append((name, p))
    subprocess.run([PROBE, MODEL] + [p for _, p in files], check=True)
    fails, worst = [], 0.0
    for name, p in files:
        x = data[name]
        want = R._gtcrn(x, Path(work), 1)
        got = np.fromfile(p + ".out", dtype=np.float32)
        if got.shape != want.shape:
            fails.append(f"{name}: length {got.shape} != {want.shape}")
            print(f"DIFFER {name}: length {got.shape} != {want.shape}")
            continue
        d = float(np.abs(got - want).max()) if len(want) else 0.0
        rel = d / max(float(np.abs(want).max()), 1e-9)
        worst = max(worst, d)
        ok = rel < 1e-3  # sherpa-onnx's STFT is float32, the original's float64: within -60 dB of the peak
        print(f"{'same  ' if ok else 'DIFFER'} {name:40s} {len(x) / 16000:6.2f} s  largest difference {d:.2e} ({rel:.1e} of the peak)")
        if not ok:
            fails.append(name)
    shutil.rmtree(work, ignore_errors=True)
    if fails:
        print(f"\n{len(fails)} differ: {fails}")
        sys.exit(1)
    print(f"\nall the same (within 1e-3 of the peak; worst {worst:.2e})")


if __name__ == "__main__":
    main()
