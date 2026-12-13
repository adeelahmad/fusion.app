"""Synthetic media for the transcribe_batch harness: tone bursts with known times/frequencies."""
import io
import json
import subprocess
import zipfile
from pathlib import Path

import numpy as np
import soundfile as sf

SR_GEN = 44100


def burst_plan(total_s, base, specials=None, start=1.0, long_gaps=True):
    """Deterministic burst layout: (start, end, freq). Gaps alternate short/long."""
    specials = specials or {}
    out, t, k = [], start, 0
    gaps = [0.7, 2.6, 1.0, 3.5] if long_gaps else [0.7, 1.0]
    while True:
        dur = 2.0 + (k % 3) * 0.7
        if t + dur > total_s - 1.0:
            break
        out.append((round(t, 3), round(t + dur, 3), specials.get(k, base + (k % 40))))
        t += dur + gaps[k % len(gaps)]
        k += 1
    return out


def render(plan, total_s, sr=SR_GEN, noise_db=-60.0, amp=0.3, channels=1, seed=0, texture=False):
    """Tone bursts over a little noise. texture: in each burst a slight tremolo and three streams of short faint
    partials (600-1300, 1300-2500, 2500-3800 Hz, 20 dB under the tone), like the formants of speech, so the sound
    has landmarks to find a copy of it by (prints.py); the fake whisper and the speech/music stand-ins still hear
    the tone."""
    rng = np.random.default_rng(seed)
    n = int(total_s * sr)
    x = rng.normal(0, 10 ** (noise_db / 20), n).astype(np.float32)
    fade = int(0.01 * sr)
    for a, b, f in plan:
        i, j = int(a * sr), int(b * sr)
        tt = np.arange(j - i) / sr
        tone = amp * np.sin(2 * np.pi * f * tt)
        if texture:
            tone *= 1 + 0.06 * np.sin(2 * np.pi * rng.uniform(2.5, 4.5) * tt + rng.uniform(0, 6.28))
        env = np.ones(j - i)
        env[:fade] = np.linspace(0, 1, fade)
        env[-fade:] = np.linspace(1, 0, fade)
        x[i:j] += (tone * env).astype(np.float32)
        for lo, hi in ((600, 1300), (1300, 2500), (2500, 3800)) if texture else ():
            p = i + int(rng.uniform(0.02, 0.08) * sr)
            while p < j - int(0.05 * sr):
                k = min(int(rng.uniform(0.04, 0.12) * sr), j - p)
                part = np.hanning(k) * np.sin(2 * np.pi * rng.uniform(lo, hi) * np.arange(k) / sr + rng.uniform(0, 6.28))
                x[p:p + k] += (part * amp * 0.1 * rng.uniform(0.5, 1.0)).astype(np.float32)
                p += int(rng.uniform(0.06, 0.14) * sr)
    if channels == 2:
        x = np.stack([x, x * 0.9], axis=1)
    return x


def ffmpeg(*args):
    subprocess.run(["ffmpeg", "-nostdin", "-hide_banner", "-loglevel", "error", "-y", *args], check=True)


def write(path: Path, plan, total_s, truth_dir: Path, **kw):
    path.parent.mkdir(parents=True, exist_ok=True)
    x = render(plan, total_s, **kw)
    if path.suffix == ".wav":
        sf.write(path, x, SR_GEN, subtype="PCM_16")
    elif path.suffix == ".flac":
        sf.write(path, x, SR_GEN, format="FLAC")
    else:
        tmp = path.with_suffix(".src.wav")
        sf.write(tmp, x, SR_GEN, subtype="PCM_16")
        codec = {".mp3": ["-c:a", "libmp3lame", "-b:a", "128k"], ".m4a": ["-c:a", "aac", "-b:a", "128k"]}
        ffmpeg("-i", str(tmp), *codec.get(path.suffix, []), str(path))
        tmp.unlink()
    truth_dir.mkdir(parents=True, exist_ok=True)
    (truth_dir / (path.name + ".json")).write_text(json.dumps(plan))
    return path


def make_basic(root: Path, truth: Path):
    """The functional set: Urdu, English (deferred), short, music, silence, no-audio video,
    quiet speech (Silero misses it), .whisper archive, video with audio, hidden, nested."""
    root.mkdir(parents=True, exist_ok=True)
    write(root / "urdu_long.wav", burst_plan(400, 440, specials={10: 660, 12: 330, 14: 550}), 400, truth,
          channels=2)
    write(root / "english_long.flac", burst_plan(400, 880), 400, truth)
    write(root / "short.mp3", burst_plan(60, 440), 60, truth)
    x = 0.2 * np.sin(2 * np.pi * 3000 * np.arange(90 * SR_GEN) / SR_GEN) \
        + 0.1 * np.sin(2 * np.pi * 3500 * np.arange(90 * SR_GEN) / SR_GEN)
    sf.write(root / "music.wav", x.astype(np.float32), SR_GEN, subtype="PCM_16")
    sf.write(root / "silence.wav", np.zeros(30 * 16000, dtype=np.float32), 16000, subtype="PCM_16")
    ffmpeg("-f", "lavfi", "-i", "testsrc=duration=3:size=160x120:rate=10", "-c:v", "mpeg4",
           str(root / "noaudio.mp4"))
    write(root / "quiet.wav", burst_plan(120, 200), 120, truth)
    # .whisper archive (MacWhisper): zip of originalAudio + metadata.json + version
    m4a = write(root / "_arch_src.m4a", burst_plan(40, 440), 40, truth)
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w") as z:
        z.writestr("originalAudio", m4a.read_bytes())
        z.writestr("metadata.json", json.dumps({"originalMediaExtension": "m4a"}))
        z.writestr("version", "1")
    (root / "archive.whisper").write_bytes(buf.getvalue())
    (truth / "archive.whisper.json").write_text((truth / "_arch_src.m4a.json").read_text())
    m4a.unlink()
    a = write(root / "_vid_audio.m4a", burst_plan(30, 440), 30, truth)
    ffmpeg("-f", "lavfi", "-i", "testsrc=duration=30:size=160x120:rate=10", "-i", str(a), "-c:v", "mpeg4",
           "-c:a", "copy", "-shortest", str(root / "video.mp4"))
    (truth / "video.mp4.json").write_text((truth / "_vid_audio.m4a.json").read_text())
    a.unlink()
    write(root / ".hidden.wav", burst_plan(10, 440), 10, truth)
    write(root / "sub" / "nested.wav", burst_plan(30, 440), 30, truth)


def make_many(root: Path, truth: Path, n=12, seconds=20):
    for i in range(n):
        write(root / f"many_{i:02d}.wav", burst_plan(seconds, 440, long_gaps=False), seconds, truth, seed=i)


SPEECH = Path(__import__("os").environ.get("PYTTS_TEST_SPEECH", "/tmp/pytts_test_speech"))
VOICES = {  # name -> LibriSpeech speaker id in SPEECH/meta.json
    "A": 6930, "B": 2094, "C": 1320, "D": 7127, "E": 3575}
CONVERSATIONS = {  # file -> [(voice, utterance index)], 0.6 s apart
    "conv_ab.wav": [("A", 1), ("B", 0), ("A", 3), ("B", 2), ("A", 4)],
    "conv_bc.wav": [("B", 3), ("C", 1), ("B", 6), ("C", 2), ("C", 4)],
    "solo_a.wav": [("A", 5), ("A", 2)],
    "conv_de.wav": [("D", 0), ("E", 0), ("D", 1), ("E", 3), ("E", 5), ("D", 3)],
}
QUERY = [("A", 6), ("A", 0), ("A", 7)]  # utterances of A that are in no conversation


def _utterances():
    meta = json.loads((SPEECH / "meta.json").read_text())
    by = {}
    for m in meta:
        by.setdefault(m["speaker"], []).append(SPEECH / m["file"])
    return by


def make_voices(root: Path, truth: Path, gap: float = 0.6, seed: int = 0):
    """Conversations of real voices (LibriSpeech) with known turns: truth/<file>.json = [[t0, t1, voice]]."""
    rng = np.random.default_rng(seed)
    by = _utterances()
    root.mkdir(parents=True, exist_ok=True)
    truth.mkdir(parents=True, exist_ok=True)

    def build(parts):
        sr, chunks, turns, t = 16000, [], [], 0.0
        for voice, i in parts:
            x, sr = sf.read(by[VOICES[voice]][i], dtype="float32")
            pad = rng.normal(0, 1e-3, int(gap * sr)).astype(np.float32)
            chunks += [x, pad]
            turns.append([round(t, 3), round(t + len(x) / sr, 3), voice])
            t += (len(x) + len(pad)) / sr
        return np.concatenate(chunks), sr, turns

    for name, parts in CONVERSATIONS.items():
        x, sr, turns = build(parts)
        sf.write(root / name, x, sr, subtype="PCM_16")
        (truth / (name + ".json")).write_text(json.dumps(turns))
    x, sr, turns = build(QUERY)
    sf.write(truth / "query_a.wav", x, sr, subtype="PCM_16")
    return truth / "query_a.wav"
