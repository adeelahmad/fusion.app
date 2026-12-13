"""Waveforms: the loudness outline of a recording (peaks per slice of time, 0-255) for the players -
worked out once with ffmpeg at a low sample rate and kept in the catalogue (peaks table) until the
file changes."""

import asyncio
import subprocess
import time
from typing import Any, Dict, List, Optional

RATE = 2000  # samples per second read: plenty for an outline


def compute(path: str, n: int = 1600, duration: Optional[float] = None) -> List[int]:
    import numpy as np
    from . import audio as A
    ff = A.need_ffmpeg()
    proc = subprocess.Popen([ff, "-nostdin", "-hide_banner", "-v", "error", "-i", path, "-vn", "-ac", "1", "-ar",
                             str(RATE), "-f", "s16le", "-"], stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
    assert proc.stdout is not None
    if duration and duration > 0:  # stream: each slice's peak as samples arrive
        per = max(1, int(duration * RATE / n) + 1)
        peaks = np.zeros(n, dtype=np.float32)
        pos = 0
        while True:
            buf = proc.stdout.read(1 << 20)
            if not buf:
                break
            x = np.abs(np.frombuffer(buf[: len(buf) // 2 * 2], dtype=np.int16).astype(np.float32))
            idx = np.minimum((pos + np.arange(len(x))) // per, n - 1)
            np.maximum.at(peaks, idx, x)
            pos += len(x)
        proc.wait()
        used = min(n, pos // per + 1) if pos else 0
        peaks = peaks[:used] if used else peaks[:0]
    else:
        data = proc.stdout.read()
        proc.wait()
        x = np.abs(np.frombuffer(data[: len(data) // 2 * 2], dtype=np.int16).astype(np.float32))
        if not len(x):
            return []
        per = max(1, len(x) // n)
        cut = len(x) // per * per
        peaks = x[:cut].reshape(-1, per).max(axis=1)
    if not len(peaks):
        return []
    top = float(np.percentile(peaks, 99.5)) or float(peaks.max()) or 1.0
    return [int(v) for v in np.clip(peaks / top * 255.0, 0, 255).astype(np.uint8)]


async def get(store, media_id: int, n: int = 1600, compute_missing: bool = True) -> Optional[Dict[str, Any]]:
    """The outline, from the catalogue when it's still right for the file, else worked out now."""
    m = await store._one("SELECT path, size, mtime_ns, duration FROM media WHERE id = ?", (media_id,))
    if not m:
        raise LookupError(f"no recording #{media_id}")
    row = await store._one("SELECT n, data, size, mtime_ns FROM peaks WHERE media_id = ?", (media_id,))
    if row and row["size"] == m["size"] and row["mtime_ns"] == m["mtime_ns"] and row["n"] == n and row["data"]:
        return {"n": n, "peaks": list(row["data"]), "duration": m["duration"]}
    if not compute_missing:
        return None
    from pathlib import Path
    if not Path(m["path"]).is_file():
        return None
    peaks = await asyncio.to_thread(compute, m["path"], n, m["duration"])
    if not peaks:
        return None
    await store.db.execute("INSERT INTO peaks(media_id, n, data, size, mtime_ns, made) VALUES (?, ?, ?, ?, ?, ?) "
                           "ON CONFLICT(media_id) DO UPDATE SET n = excluded.n, data = excluded.data, size = excluded.size, "
                           "mtime_ns = excluded.mtime_ns, made = excluded.made",
                           (media_id, n, bytes(peaks), m["size"], m["mtime_ns"], time.time()))  # n as asked
    await store.db.commit()
    return {"n": len(peaks), "peaks": peaks, "duration": m["duration"]}
