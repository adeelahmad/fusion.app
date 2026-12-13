"""inaVAMOS in Rust (fusion-candle) against the original: the same segments, labels and boundaries.

    cd rust/candle-models && cargo build --release --example inavamos_probe
    python3.11 -I rust/candle-models/tools/inavamos_parity.py [--cache DIR] [--long /tmp/a.wav /tmp/b.wav]

The audio: the LibriSpeech clips in /home/claude/tb/speech (FLAC, rewritten as 16-bit WAV: the same
samples), the long files given with --long, and synthesised ones (music, music under speech, speech then
music, silence, noise, a tone, and lengths around the 30 s window and the 400-sample receptive field).
The original runs as pytts runs it: Segmenter(device="cpu", batch_size=...)(audio) on the float32 samples
soundfile reads. Prints every segment that differs, the largest probability difference and the frames whose
smoothed decision differs, and the time per minute of audio of each side. Exit status 1 when a segment
differs.
"""

import argparse
import glob
import json
import os
import subprocess
import sys
import tempfile
import time
from pathlib import Path

import numpy as np
import soundfile as sf

HERE = Path(__file__).resolve().parent
TARGET = Path(os.environ.get("CARGO_TARGET_DIR", HERE.parents[1] / "app" / "target"))
SR = 16000


def music(seconds, rng, bpm=120.0):
    """Chords with harmonics, a bass line, a kick and hi-hats: something a music detector should hear."""
    t = np.arange(int(seconds * SR)) / SR
    beat = 60.0 / bpm
    chords = [(261.63, 329.63, 392.00), (196.00, 246.94, 293.66), (220.00, 261.63, 329.63), (174.61, 220.00, 261.63)]
    out = np.zeros_like(t)
    for i, start in enumerate(np.arange(0, seconds, 4 * beat)):
        a, b = int(start * SR), min(len(t), int((start + 4 * beat) * SR))
        tt = t[a:b] - start
        env = np.minimum(1.0, tt * 20) * np.exp(-tt * 0.6)
        for f in chords[i % 4]:
            for h, g in ((1, 1.0), (2, 0.5), (3, 0.25), (4, 0.12)):
                out[a:b] += 0.08 * g * env * np.sin(2 * np.pi * f * h * tt)
        out[a:b] += 0.15 * env * np.sin(2 * np.pi * chords[i % 4][0] / 2 * tt)
    for k, start in enumerate(np.arange(0, seconds, beat / 2)):
        a = int(start * SR)
        n = min(len(t) - a, int(0.25 * SR))
        tt = np.arange(n) / SR
        if k % 2 == 0:
            out[a:a + n] += 0.5 * np.exp(-tt * 18) * np.sin(2 * np.pi * (50 + 60 * np.exp(-tt * 30)) * tt)
        out[a:a + n] += 0.05 * rng.standard_normal(n) * np.exp(-tt * 60)
    return (out / max(1e-9, np.abs(out).max()) * 0.5).astype(np.float32)


def speech(paths, seconds):
    parts, total = [], 0
    for p in paths:
        a, _ = sf.read(p, dtype="float32")
        parts.append(a)
        total += len(a)
        if total >= seconds * SR:
            break
    return np.concatenate(parts)[: int(seconds * SR)]


def prepare(work, clips, longs):
    rng = np.random.default_rng(1234)
    files = []
    for p in clips:
        a, sr = sf.read(p, dtype="int16")
        dest = work / (Path(p).stem + ".wav")
        sf.write(dest, a, sr, subtype="PCM_16")
        files.append(str(dest))
    talk = sorted(clips)
    made = {
        "music_60s": music(60, rng),
        "music_slow_45s": music(45, rng, bpm=72),
        "music_under_speech_40s": 0.3 * music(40, rng) + speech(talk[:6], 40),
        "speech_music_speech_70s": np.concatenate([speech(talk[6:10], 25), music(20, rng), speech(talk[10:14], 25)]),
        "silence_10s": np.zeros(10 * SR, np.float32),
        "noise_10s": (0.01 * rng.standard_normal(10 * SR)).astype(np.float32),
        "tone_440_5s": (0.3 * np.sin(2 * np.pi * 440 * np.arange(5 * SR) / SR)).astype(np.float32),
        "len_1": np.full(1, 0.1, np.float32),
        "len_399": speech(talk[:1], 1)[:399],
        "len_720": speech(talk[:1], 1)[:720],
        "len_30s_exact": speech(talk[14:20], 30)[: 30 * SR],
        "len_30s_plus_1": np.concatenate([speech(talk[14:20], 30)[: 30 * SR], np.zeros(1, np.float32)]),
        "len_50s_odd": np.concatenate([speech(talk[20:28], 40), music(10, rng)])[: 50 * SR + 123],
        "len_95s_mixed": np.concatenate([music(30, rng), speech(talk[28:40], 65)]),
    }
    for name, a in made.items():
        dest = work / f"{name}.wav"
        sf.write(dest, np.clip(a, -1, 1), SR, subtype="PCM_16")
        files.append(str(dest))
    return files + list(longs)


def python_side(files, batch, probs_dir):
    from inavamos import Segmenter
    seg = Segmenter(device="cpu", batch_size=batch)
    seg(np.zeros(SR, np.float32))  # warm-up (torch and librosa's numba compile on first use)
    out = {}
    for p in files:
        audio, _ = sf.read(p, dtype="float32")
        if audio.ndim > 1:
            audio = audio.mean(axis=1)
        t = time.perf_counter()
        res = seg.process(audio)
        segments = res.timeline()
        took = time.perf_counter() - t
        name = Path(p).name
        for d in seg.detectors:
            res.probabilities[d].astype("<f4").tofile(probs_dir / f"{name}.{d}.f32")
            res.decisions[d].astype(np.uint8).tofile(probs_dir / f"{name}.{d}.u8")
        out[p] = {"segments": [list(s) for s in segments], "seconds": took, "samples": len(audio)}
    return out


def rust_side(probe, cache, files, batch, probs_dir):
    proc = subprocess.run([str(probe), "--cache", str(cache), "--batch-size", str(batch), "--probs", str(probs_dir),
                           *files], capture_output=True, text=True)
    if proc.returncode:
        sys.exit(f"the probe failed: {proc.stderr.strip()}")
    return {r["path"]: r for r in map(json.loads, proc.stdout.splitlines())}


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--cache", default="/home/claude/scratch/models", help="the Rust side's model cache")
    ap.add_argument("--probe", default=str(TARGET / "release" / "examples" / "inavamos_probe"))
    ap.add_argument("--clips", default="/home/claude/tb/speech/*.wav")
    ap.add_argument("--long", nargs="*", default=["/tmp/a.wav", "/tmp/b.wav"])
    ap.add_argument("--batch-size", type=int, default=8, help="pytts's classify_batch_size")
    ap.add_argument("--save", help="write both sides' segments here (JSON)")
    args = ap.parse_args()
    with tempfile.TemporaryDirectory(prefix="candle-agent.") as tmp:
        work = Path(tmp)
        (work / "py").mkdir()
        (work / "rs").mkdir()
        files = prepare(work, sorted(glob.glob(args.clips)), [p for p in args.long if Path(p).is_file()])
        rust = rust_side(args.probe, args.cache, files, args.batch_size, work / "rs")
        py = python_side(files, args.batch_size, work / "py")
        report(files, py, rust, work)
        if args.save:
            Path(args.save).write_text(json.dumps({"python": py, "rust": rust}, indent=1))
        differ = sum(py[p]["segments"] != rust[p]["segments"] for p in files)
    sys.exit(1 if differ else 0)


def report(files, py, rust, work):
    same = 0
    worst = {"speech": 0.0, "music": 0.0}
    frames = flips = 0
    for p in files:
        a, b = py[p]["segments"], rust[p]["segments"]
        name = Path(p).name
        for d in worst:
            pp = np.fromfile(work / "py" / f"{name}.{d}.f32", "<f4")
            rp = np.fromfile(work / "rs" / f"{name}.{d}.f32", "<f4")
            pd = np.fromfile(work / "py" / f"{name}.{d}.u8", np.uint8)
            rd = np.fromfile(work / "rs" / f"{name}.{d}.u8", np.uint8)
            if len(pp) != len(rp):
                print(f"{name} {d}: {len(pp)} frames in python, {len(rp)} in rust")
                continue
            if len(pp):
                worst[d] = max(worst[d], float(np.abs(pp - rp).max()))
            frames += len(pd)
            flips += int((pd != rd).sum())
            for i in np.flatnonzero(pd != rd)[:5]:
                print(f"  {name} {d} frame {i}: python p={pp[i]:.6f} {pd[i]}, rust p={rp[i]:.6f} {rd[i]}")
        if a == b:
            same += 1
            continue
        print(f"DIFFERS {name}: python {len(a)} segments, rust {len(b)}")
        for i, (x, y) in enumerate(zip(a, b)):
            if x != y:
                print(f"  #{i}: python {x}  rust {y}")
        for x in a[len(b):]:
            print(f"  python only: {x}")
        for y in b[len(a):]:
            print(f"  rust only: {y}")
    print(f"{same} of {len(files)} files: the same segments (labels and boundaries)")
    print(f"frame decisions: {frames - flips} of {frames} the same; largest probability difference: "
          + ", ".join(f"{d} {v:.2e}" for d, v in worst.items()))
    minutes = lambda fs, side: sum(side[f]["samples"] for f in fs) / SR / 60
    for label, fs in (("all files", files), ("the long files", [f for f in files if py[f]["samples"] > 20 * 60 * SR])):
        if not fs:
            continue
        m = minutes(fs, py)
        pt = sum(py[f]["seconds"] for f in fs)
        rt = sum(rust[f]["seconds"] for f in fs)
        print(f"{label}: {m:.1f} min of audio; seconds per minute (CPU): python {pt / m:.2f}, rust {rt / m:.2f} "
              f"({pt / rt:.2f}x)")


if __name__ == "__main__":
    main()
