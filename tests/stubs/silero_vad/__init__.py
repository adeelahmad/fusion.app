"""Silero VAD stand-in: band energy (300-1500 Hz) over 512-sample windows, Silero-style
padding/merging. Misses 200 Hz bursts on purpose (the 'quiet speech' case inaVAMOS catches).
SILERO_LOG=<file> appends one line per call with the audio length, to count passes."""
import json
import os

import numpy as np

WIN = 512


def load_silero_vad():
    return object()


def _band_db(audio, sr, lo, hi):
    n = len(audio) // WIN
    if n == 0:
        return np.zeros(0)
    frames = audio[:n * WIN].reshape(n, WIN) * np.hanning(WIN)
    spec = np.abs(np.fft.rfft(frames, axis=1)) ** 2
    freqs = np.fft.rfftfreq(WIN, 1 / sr)
    band = spec[:, (freqs >= lo) & (freqs <= hi)].sum(axis=1)
    return 10 * np.log10(band / (WIN * WIN / 8) + 1e-12)


def get_speech_timestamps(audio, model, sampling_rate=16000, min_silence_duration_ms=100,
                          speech_pad_ms=30, **_):
    audio = np.asarray(audio, dtype=np.float32)
    if os.environ.get("SILERO_LOG"):
        with open(os.environ["SILERO_LOG"], "a") as f:
            f.write(json.dumps({"pid": os.getpid(), "seconds": len(audio) / sampling_rate}) + "\n")
    db = _band_db(audio, sampling_rate, 300, 1500)
    voiced = db > -35
    spans, start = [], None
    for i, v in enumerate(voiced):
        if v and start is None:
            start = i
        elif not v and start is not None:
            spans.append([start * WIN, i * WIN])
            start = None
    if start is not None:
        spans.append([start * WIN, len(voiced) * WIN])
    gap = int(min_silence_duration_ms * sampling_rate / 1000)
    merged = []
    for s, e in spans:
        if merged and s - merged[-1][1] < gap:
            merged[-1][1] = e
        else:
            merged.append([s, e])
    pad = int(speech_pad_ms * sampling_rate / 1000)
    out = []
    for s, e in merged:
        s, e = max(0, s - pad), min(len(audio), e + pad)
        if out and s <= out[-1]["end"]:
            out[-1]["end"] = e
        else:
            out.append({"start": s, "end": e})
    return out
