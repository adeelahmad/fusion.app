"""Unit 13's proof for Silero VAD: fusion-ml (rust/ml/src/silero.rs, silero-vad's ONNX model through ort) against
the original's `pipeline._silero_spans` (silero-vad's TorchScript model): the speech spans with the run's settings,
and the probabilities of the one-stream pass and of the batched one, on recordings made of LibriSpeech utterances
with pauses and room noise (short ones take the one-stream pass, long ones the batched), the fixture's recordings,
and edge cases (nothing, under one window, silence, noise).

    cd rust/ml && CARGO_TARGET_DIR=../app/target cargo build --release --example silero_probe
    python3.11 -I rust/tools/silero_parity.py
"""

import glob
import json
import os
import shutil
import subprocess
import sys
import tempfile
import types

import numpy as np
import soundfile as sf

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
PROBE = os.path.join(ROOT, "rust", "app", "target", "release", "examples", "silero_probe")
SPEECH = os.environ.get("SILERO_SPEECH", "/home/claude/tb/speech")  # LibriSpeech utterances, 16 kHz
MIN_SILENCE, PAD = 500, 200
sys.path.insert(0, ROOT)


def mixture(seconds, seed, noise=0.01):
    rng = np.random.default_rng(seed)
    utts = [sf.read(f, dtype="float32")[0] for f in sorted(glob.glob(os.path.join(SPEECH, "*.wav")))]
    parts, total, sr = [], 0, 16000
    while total < seconds * sr:
        u = utts[rng.integers(len(utts))] * rng.uniform(0.3, 1.0)
        gap = np.zeros(int(rng.choice([rng.uniform(0.2, 1.0), rng.uniform(1.5, 8.0)], p=[0.7, 0.3]) * sr), np.float32)
        parts += [u, gap]
        total += len(u) + len(gap)
    x = np.concatenate(parts)[: int(seconds * sr)]
    n = rng.standard_normal(len(x)).astype(np.float32)
    x = x + np.convolve(n, np.ones(8) / 8, "same").astype(np.float32) * noise
    return x.astype(np.float32)


def cases():
    out = []
    if glob.glob(os.path.join(SPEECH, "*.wav")):
        for secs, seed in ((20, 1), (75, 2), (240, 3), (299, 4), (301, 5), (480, 6), (1200, 7)):
            out.append((f"speech {secs}s", mixture(secs, seed)))
        out.append(("speech, loud noise", mixture(120, 8, noise=0.08)))
    # the HTTP fixture's recordings (rust/tools/original.sh copies these; read here where they're kept, not in /tmp)
    for f in sorted(glob.glob(os.path.join(ROOT, "rust", "fixture", "media", "*.wav"))):
        a, sr = sf.read(f, dtype="float32")
        if sr == 16000:
            out.append((os.path.basename(f), a.mean(axis=1) if a.ndim > 1 else a))
    rng = np.random.default_rng(9)
    out += [("nothing", np.zeros(0, np.float32)), ("under a window", rng.uniform(-0.5, 0.5, 300).astype(np.float32)),
            ("silence", np.zeros(16000 * 30, np.float32)),
            ("noise", (rng.standard_normal(16000 * 40) * 0.1).astype(np.float32))]
    return out


def main():
    if not os.path.exists(PROBE):
        raise SystemExit(f"build it first: {PROBE}")
    from pytts import pipeline as P
    P._CFG = types.SimpleNamespace(vad_min_silence_ms=MIN_SILENCE, vad_speech_pad_ms=PAD)
    from silero_vad import load_silero_vad
    jit = load_silero_vad()
    tmp = tempfile.mkdtemp(prefix="silero-parity-")
    files, want = [], []
    for name, audio in cases():
        path = os.path.join(tmp, f"{len(files)}.f32")
        audio.astype("<f4").tofile(path)
        files.append(path)
        spans = [(int(s["start"]), int(s["end"])) for s in P._silero_spans(audio, 16000)] if len(audio) else []
        one = []
        if len(audio):
            jit.reset_states()
            import torch
            for i in range(0, len(audio), 512):
                ch = audio[i:i + 512]
                if len(ch) < 512:
                    ch = np.pad(ch, (0, 512 - len(ch)))
                one.append(jit(torch.from_numpy(ch), 16000).item())
            jit.reset_states()
        batched = P._silero_probs(jit, audio) if len(audio) >= 512 else []
        want.append((name, spans, one, batched, len(audio) / 16000))
    got = subprocess.run([PROBE, str(MIN_SILENCE), str(PAD), *files], capture_output=True, text=True, timeout=3600)
    if got.returncode:
        raise SystemExit(got.stderr)
    rust = [json.loads(line) for line in got.stdout.splitlines()]
    fails = 0
    for (name, spans, one, batched, secs), r in zip(want, rust):
        rs = [tuple(x) for x in r["spans"]]
        d1 = max((abs(a - b) for a, b in zip(one, r["one"])), default=0.0)
        d2 = max((abs(a - b) for a, b in zip(batched, r["batched"])), default=0.0)
        same = rs == spans and len(one) == len(r["one"]) and len(batched) == len(r["batched"]) and d1 < 1e-5 and d2 < 1e-5
        fails += not same
        print(f"{'same  ' if same else 'DIFFER'} {name} ({secs:.0f} s): {len(spans)} spans, |p| one {d1:.1e}, batched {d2:.1e}")
        if rs != spans:
            print(f"  python {spans[:8]}\n  rust   {rs[:8]}")
    shutil.rmtree(tmp, ignore_errors=True)
    print("\nall the same" if not fails else f"\n{fails} differ")
    sys.exit(1 if fails else 0)


main()
