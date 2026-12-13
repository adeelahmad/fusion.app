"""Stand-in for inworld.voice_isolation (the Inworld Voice Isolator): same API surface pytts uses,
no model. Halves the signal so a test can tell it ran; logs each call to $ISOLATOR_LOG; insists on
48 kHz input, which is what pytts promises to hand it."""

import json
import os

import numpy as np

SR = 48000


def _log(event: dict) -> None:
    path = os.environ.get("ISOLATOR_LOG")
    if path:
        with open(path, "a") as f:
            f.write(json.dumps(event) + "\n")


class VoiceIsolator:
    def __init__(self, model="inworld/voice-isolator", device=None, **kw):
        self.model, self.device = str(model), device
        _log({"event": "load", "model": self.model, "device": None if device is None else str(device)})

    def isolate(self, audio, sample_rate, output_sample_rate=None, chunk_seconds=None, overlap_seconds=None):
        if sample_rate != SR:
            raise AssertionError(f"pytts should hand the isolator {SR} Hz, got {sample_rate}")
        x = np.asarray(audio, dtype=np.float32)
        _log({"event": "isolate", "seconds": round(len(x) / sample_rate, 3), "chunk_seconds": chunk_seconds,
              "overlap_seconds": overlap_seconds})
        return 0.5 * x
