"""SenseVoice's proof (rust/ml/src/sensevoice.rs: sherpa-onnx's C API, statically linked as releases ship it) against
the original's lines.listen way of hearing lines (the sherpa-onnx wheel): LibriSpeech utterances in one file, each a
line, 16 at a time and one at a time. Every line's emotion, event and language must be the same.
    cd rust/ml && CARGO_TARGET_DIR=../app/target cargo build --release --example sensevoice_probe
    python3.11 -I rust/tools/sensevoice_parity.py
"""
import os
import tempfile
import sys, glob, json, subprocess, numpy as np, soundfile as sf
import sherpa_onnx
M = os.environ.get("SENSEVOICE_DIR", "/home/claude/scratch/models/sensevoice") + "/"
PROBE = os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), "app", "target", "release", "examples", "sensevoice_probe")
files = sorted(glob.glob(os.path.join(os.environ.get("SILERO_SPEECH", "/home/claude/tb/speech"), "*.wav")))
xs, spans, t = [], [], 0.0
rng = np.random.default_rng(3)
for f in files:
    x, sr = sf.read(f, dtype="float32")
    xs.append(x); spans.append((len(spans), t + 0.05, t + len(x) / sr - 0.05)); t += len(x) / sr
    gap = (0.3 * rng.standard_normal(8000) * 0.01).astype(np.float32); xs.append(gap); t += 0.5
RAW = os.path.join(tempfile.gettempdir(), "sv_real.f32")  # (in TMPDIR, not /tmp itself)
x = np.concatenate(xs).astype(np.float32); x.tofile(RAW)
rec = sherpa_onnx.OfflineRecognizer.from_sense_voice(model=M + "model.int8.onnx", tokens=M + "tokens.txt", num_threads=2)
def py(batch):
    out = []
    for i in range(0, len(spans), batch):
        ss = []
        for _, t0, t1 in spans[i:i + batch]:
            a, b = max(0, int((t0 - 0.1) * 16000)), min(len(x), int((t1 + 0.1) * 16000))
            s = rec.create_stream(); s.accept_waveform(16000, x[a:b] if b - a >= 1600 else x[a:a + 1600]); ss.append(s)
        rec.decode_streams(ss)
        out += [(r.result.emotion.strip("<|>").lower(), r.result.event.strip("<|>").lower(), r.result.lang.strip("<|>").lower(), r.result.text) for r in ss]
    return out
FAILS = []
args = [str(v) for _, t0, t1 in spans for v in (t0, t1)]
for b in (16, 1):
    want = py(b)
    got = [l.split(" ") for l in subprocess.run([PROBE, M + "model.int8.onnx", M + "tokens.txt", RAW, str(b)] + args, capture_output=True, text=True).stdout.splitlines()]
    diff = [i for i, (g, w) in enumerate(zip(got, want)) if g[:3] != list(w[:3])]
    print(f"{'same  ' if not diff else 'DIFFER'} real speech, {b} at a time: {len(spans)} lines" + (f", differ at {diff}: {[(got[i], want[i][:3]) for i in diff[:3]]}" if diff else ""))
    FAILS += diff
sys.exit(1 if FAILS else 0)
