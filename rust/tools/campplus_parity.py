"""Unit 13's proof for CAM++ voiceprints: fusion-ml (rust/ml/src/campplus.rs, the fbank in Rust and the model through
ort) against the original's voice.fbank and voice.Embedder (numpy and onnxruntime): the features of each clip, its
voiceprint alone, and all of them embedded together (the same lengths batched), on LibriSpeech utterances, cuts of
them of the pipeline's window lengths (3 s, 1.5-3 s, exactly 400 samples, one under), silence and noise.

    cd rust/ml && CARGO_TARGET_DIR=../app/target cargo build --release --example campplus_probe
    python3.11 -I rust/tools/campplus_parity.py
"""

import glob
import json
import os
import shutil
import subprocess
import sys
import tempfile

import numpy as np
import soundfile as sf

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
PROBE = os.path.join(ROOT, "rust", "app", "target", "release", "examples", "campplus_probe")
MODEL = os.environ.get("CAMPPLUS", "/home/claude/tb/models/campplus.onnx")
SPEECH = os.environ.get("SILERO_SPEECH", "/home/claude/tb/speech")
sys.path.insert(0, ROOT)

from pytts import voice as V  # noqa: E402


def clips():
    out = {}
    utts = sorted(glob.glob(os.path.join(SPEECH, "*.wav")))[:6]
    for f in utts:
        x, sr = sf.read(f, dtype="float32")
        name = os.path.basename(f)
        out[name] = x
        out[name + "@3s"] = x[: 3 * 16000]
        out[name + "@2.2s"] = x[16000: 16000 + 35200]
    rng = np.random.default_rng(7)
    out["400 samples"] = (rng.standard_normal(400) * 0.1).astype(np.float32)
    out["399 samples"] = (rng.standard_normal(399) * 0.1).astype(np.float32)
    out["silence 2 s"] = np.zeros(32000, np.float32)
    out["noise 3 s"] = (rng.standard_normal(48000) * 0.05).astype(np.float32)
    out["empty"] = np.zeros(0, np.float32)
    return out


def gap(a, b) -> float:
    """The largest difference, NaN where both are NaN counting as none (CAM++ on one frame gives NaN)."""
    a, b = np.asarray(a, np.float64), np.asarray(b, np.float64)
    both = np.isnan(a) & np.isnan(b)
    if (np.isnan(a) ^ np.isnan(b)).any():
        return float("inf")
    return float(np.abs(np.where(both, 0, a - b)).max()) if a.size else 0.0


def main():
    work = tempfile.mkdtemp(prefix="campplus-parity-")
    data = clips()
    files = []
    for i, (name, x) in enumerate(data.items()):
        p = os.path.join(work, f"{i:02d}.f32")
        np.asarray(x, np.float32).tofile(p)
        files.append((name, p))
    res = subprocess.run([PROBE, MODEL] + [p for _, p in files], capture_output=True, text=True, check=True)
    lines = [json.loads(l) for l in res.stdout.splitlines()]
    emb = V.Embedder(MODEL)
    fails, worst_f, worst_e = [], 0.0, 0.0
    for (name, _), got in zip(files, lines):
        x = data[name]
        want_f = V.fbank(x)
        got_f = np.asarray(got["fbank"], np.float32).reshape(-1, 80)
        if want_f.shape != got_f.shape:
            fails.append(f"{name}: fbank shape {got_f.shape} != {want_f.shape}")
            continue
        df = float(np.abs(want_f - got_f).max()) if want_f.size else 0.0
        worst_f = max(worst_f, df)
        want_e = emb.embed([x])[0]
        got_e = np.asarray([np.nan if v is None else v for v in got["emb"]] if got["emb"] else np.zeros_like(want_e), np.float32)
        de = gap(want_e, got_e)
        worst_e = max(worst_e, de)
        ok = df < 1e-3 and de < 1e-4
        print(f"{'same  ' if ok else 'DIFFER'} {name:32s} frames {got_f.shape[0]:4d}  fbank {df:.2e}  voiceprint {de:.2e}")
        if not ok:
            fails.append(name)
    together = np.asarray([[np.nan if v is None else v for v in row] for row in lines[-1]["together"]], np.float32)
    want_t = emb.embed([data[n] for n, _ in files], batch=2)
    dt = gap(want_t, together)
    print(f"{'same  ' if dt < 1e-4 else 'DIFFER'} all together (batched by length)  {dt:.2e}")
    if dt >= 1e-4:
        fails.append("together")
    shutil.rmtree(work, ignore_errors=True)
    print(f"\nworst: fbank {worst_f:.2e}, voiceprints {worst_e:.2e}")
    if fails:
        print(f"{len(fails)} differ: {fails}")
        sys.exit(1)
    print("all the same (within 1e-3 for features, 1e-4 for voiceprints)")


if __name__ == "__main__":
    main()
