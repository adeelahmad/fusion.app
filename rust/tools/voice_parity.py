"""Unit 10's proof for speakers from voiceprints: fusion-ml (rust/ml/src/voice.rs: windows, the quiet ones left out,
CAM++, clustering, turns) against the original's voice.voiceprint (windows backend) and voice.centroids, on
conversations made of LibriSpeech utterances by two to four speakers taking turns (with pauses, overlapping talk
cut short, room noise), one speaker alone, speech spans given or not, and silence.

    cd rust/ml && CARGO_TARGET_DIR=../app/target cargo build --release --example voice_probe
    python3.11 -I rust/tools/voice_parity.py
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
PROBE = os.path.join(ROOT, "rust", "app", "target", "release", "examples", "voice_probe")
MODEL = os.environ.get("CAMPPLUS", "/home/claude/tb/models/campplus.onnx")
SPEECH = os.environ.get("SILERO_SPEECH", "/home/claude/tb/speech")
sys.path.insert(0, ROOT)

from pytts import voice as V  # noqa: E402


def by_speaker():
    out = {}
    for f in sorted(glob.glob(os.path.join(SPEECH, "*.wav"))):
        out.setdefault(os.path.basename(f).split("_")[0], []).append(sf.read(f, dtype="float32")[0])
    return out


def conversation(voices, speakers, turns, seed, noise=0.003):
    rng = np.random.default_rng(seed)
    parts, spans, at = [], [], 0
    for t in range(turns):
        who = speakers[t % len(speakers)] if rng.random() < 0.8 else speakers[rng.integers(len(speakers))]
        u = voices[who][rng.integers(len(voices[who]))]
        gap = np.zeros(int(rng.uniform(0.2, 1.2) * 16000), np.float32)
        parts += [u, gap]
        spans.append([at, at + len(u)])
        at += len(u) + len(gap)
    x = np.concatenate(parts)
    return (x + noise * rng.standard_normal(len(x)).astype(np.float32)).astype(np.float32), spans


def main():
    voices = by_speaker()
    names = sorted(voices)
    cases = []
    for k, (n, turns) in enumerate([(2, 12), (3, 18), (4, 24), (2, 30), (3, 10)]):
        for with_spans in (True, False):
            x, spans = conversation(voices, names[k % 3:k % 3 + n], turns, seed=100 + k)
            cases.append((f"{n} speakers, {turns} turns, spans {'given' if with_spans else 'not given'}", x,
                          spans if with_spans else None))
    x, spans = conversation(voices, names[:1], 8, seed=7)
    cases.append(("one speaker alone", x, spans))
    cases.append(("silence", np.zeros(5 * 16000, np.float32), None))
    work = tempfile.mkdtemp(prefix="voice-parity-")
    args = []
    for i, (_, x, spans) in enumerate(cases):
        raw, wav = os.path.join(work, f"{i}.f32"), os.path.join(work, f"{i}.wav")
        x.tofile(raw)
        sf.write(wav, x, 16000, subtype="FLOAT")
        sj = "-"
        if spans is not None:
            sj = os.path.join(work, f"{i}.json")
            with open(sj, "w") as fh:
                json.dump(spans, fh)
        args += [raw, sj]
    res = subprocess.run([PROBE, MODEL] + args, capture_output=True, text=True, check=True)
    got_all = [json.loads(l) for l in res.stdout.splitlines()]
    fails = []
    for i, ((name, x, spans), got) in enumerate(zip(cases, got_all)):
        V._EMBEDDER = None
        want = V.voiceprint(os.path.join(work, f"{i}.wav"), [tuple(s) for s in spans] if spans else None, MODEL, "cpu", 1)
        same = (want["windows"] == [tuple(w) for w in got["windows"]] and want["labels"] == got["labels"]
                and [list(t) for t in want["turns"]] == got["turns"])
        cw = V.centroids(want["embs"], want["labels"]) if want["labels"] else {}
        gap = max((float(np.abs(np.asarray(cw[l], np.float32) - np.asarray(c, np.float32)).max())
                   for l, c in got["centroids"]), default=0.0)
        same = same and gap < 2e-3  # (the original keeps float16 prints: its centroids are of rounded values)
        speakers = len(set(want["labels"]))
        print(f"{'same  ' if same else 'DIFFER'} {name:42s} {len(want['windows']):3d} windows, {speakers} speakers, "
              f"{len(want['turns'])} turns; centroids within {gap:.1e}")
        if not same:
            fails.append(name)
            print(f"   python labels {want['labels'][:40]}\n   rust   labels {got['labels'][:40]}")
    shutil.rmtree(work, ignore_errors=True)
    if fails:
        print(f"\n{len(fails)} differ: {fails}")
        sys.exit(1)
    print("\nall the same")


if __name__ == "__main__":
    main()
