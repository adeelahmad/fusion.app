"""inaVAMOS stand-in: 20 ms frames; 100-1500 Hz energy = speech, >2 kHz = music. Takes a path or a
16 kHz signal like the real one; INAVAMOS_LOG=<file> appends the seconds of each call."""
import json
import os

import numpy as np
import soundfile as sf

HOP = 320


class Segmenter:
    def __init__(self, device="cpu", batch_size=32):
        self.device = device

    def __call__(self, media):
        if isinstance(media, np.ndarray):
            audio, sr = np.asarray(media, dtype=np.float32), 16000
        else:
            audio, sr = sf.read(media, dtype="float32")
        if audio.ndim > 1:
            audio = audio.mean(axis=1)
        if os.environ.get("INAVAMOS_LOG"):
            with open(os.environ["INAVAMOS_LOG"], "a") as f:
                f.write(json.dumps({"seconds": round(len(audio) / sr, 2)}) + "\n")
        n = len(audio) // HOP
        labels = []
        freqs = np.fft.rfftfreq(HOP, 1 / sr)
        for i in range(n):
            spec = np.abs(np.fft.rfft(audio[i * HOP:(i + 1) * HOP] * np.hanning(HOP))) ** 2
            total = spec.sum() + 1e-12
            db = 10 * np.log10(total / (HOP * HOP / 8) + 1e-12)
            if db < -40:
                labels.append("noEnergy")
            elif spec[freqs > 2000].sum() / total > 0.5:
                labels.append("music")
            elif spec[(freqs >= 100) & (freqs <= 1500)].sum() / total > 0.5:
                labels.append("speech")
            else:
                labels.append("noise")
        out, start = [], 0
        for i in range(1, n + 1):
            if i == n or labels[i] != labels[start]:
                out.append((labels[start], start * HOP / sr, i * HOP / sr))
                start = i
        return out
