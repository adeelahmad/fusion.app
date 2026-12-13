"""Hear a voice: a short sample of a speaker (or a named voice) cut from the original recording, and a
player that works without extra installs (afplay on macOS; ffplay / paplay / aplay / play elsewhere).
PYTTS_PLAYER overrides the player command (the file path is appended)."""

import os
import shlex
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path
from typing import Any, Dict, List, Optional, Sequence, Tuple

from . import audio as A

SAMPLE_RATE = 24000
GAP_S = 0.3


def pick_turns(turns: Sequence[Tuple[float, float]], seconds: float) -> List[Tuple[float, float]]:
    """The longest turns, up to `seconds` in total (the last one trimmed), back in time order."""
    chosen, total = [], 0.0
    for a, b in sorted(turns, key=lambda t: t[0] - t[1]):  # longest first
        if total >= seconds:
            break
        take = min(b - a, seconds - total)
        if take >= 0.5:
            chosen.append((a, a + take))
            total += take
    return sorted(chosen)


def chunks(turns: Sequence[Tuple[float, float]], seconds: float) -> List[List[Tuple[float, float]]]:
    """All of a speaker's speech as consecutive samples of ~`seconds`: the longest (clearest) turns
    first, long turns split; each sample in time order. Every turn lands in exactly one sample."""
    pieces = []
    for a, b in sorted(turns, key=lambda t: t[0] - t[1]):
        while b - a >= 0.5:
            pieces.append((a, min(b, a + seconds)))
            a += seconds
    out: List[List[Tuple[float, float]]] = []
    cur, total = [], 0.0
    for a, b in pieces:
        cur.append((a, b))
        total += b - a
        if total >= seconds * 0.8:
            out.append(sorted(cur))
            cur, total = [], 0.0
    if cur:
        out.append(sorted(cur))
    return out


def plan(sources: Sequence[Dict[str, Any]], seconds: float) -> List[Dict[str, Any]]:
    """Samples for a speaker (its own, in order) or a voice (round-robin over its speakers, so the
    next sample is usually another recording)."""
    per = [[{"speaker": src["speaker"], "turns": c} for c in chunks(src["turns"], seconds)] for src in sources]
    out = []
    for i in range(max((len(p) for p in per), default=0)):
        out += [p[i] for p in per if i < len(p)]
    return out


def make_sample(media: str, turns: Sequence[Tuple[float, float]], out_wav: str, seconds: float = 12.0,
                exact: bool = False) -> float:
    """Cut turns out of the media (seeking per turn: fast on long files) into one WAV, with short gaps
    between them: the longest up to `seconds`, or exactly these (exact). Returns its length in seconds."""
    import numpy as np
    import soundfile as sf
    ff = A.need_ffmpeg()
    src = Path(media)
    with tempfile.TemporaryDirectory(prefix="pytts_l_") as t:
        if src.suffix.lower() == ".whisper":
            src = A.extract_whisper_audio(src, Path(t))
        pieces = []
        for a, b in (sorted(turns) if exact else pick_turns(turns, seconds)):
            p = subprocess.run([ff, "-nostdin", "-v", "error", "-ss", f"{a:.3f}", "-t", f"{b - a:.3f}", "-i", str(src),
                                "-vn", "-ac", "1", "-ar", str(SAMPLE_RATE), "-f", "f32le", "-"], capture_output=True)
            if p.returncode == 0 and p.stdout:
                x = np.frombuffer(p.stdout, dtype=np.float32).copy()
                fade = min(len(x) // 2, int(0.01 * SAMPLE_RATE))
                if fade:
                    x[:fade] *= np.linspace(0, 1, fade, dtype=np.float32)
                    x[-fade:] *= np.linspace(1, 0, fade, dtype=np.float32)
                pieces += [x, np.zeros(int(GAP_S * SAMPLE_RATE), np.float32)]
        if not pieces:
            raise RuntimeError(f"couldn't cut any audio from {media}")
        y = np.concatenate(pieces[:-1])
        peak = float(np.abs(y).max()) or 1.0
        sf.write(out_wav, (y * min(1.0, 0.9 / peak)).astype(np.float32), SAMPLE_RATE, subtype="PCM_16")
        return len(y) / SAMPLE_RATE


def player_command() -> Optional[List[str]]:
    custom = os.environ.get("PYTTS_PLAYER")
    if custom:
        return shlex.split(custom)
    if sys.platform == "darwin" and shutil.which("afplay"):
        return ["afplay"]
    for cmd in (["ffplay", "-nodisp", "-autoexit", "-loglevel", "quiet"], ["paplay"], ["aplay", "-q"], ["play", "-q"]):
        if shutil.which(cmd[0]):
            return cmd
    return None


class Player:
    """One sound at a time; play() replaces whatever is playing."""

    def __init__(self):
        self.proc: Optional[subprocess.Popen] = None

    def play(self, wav: str) -> None:
        self.stop()
        cmd = player_command()
        if cmd is None:
            raise RuntimeError("no audio player found (macOS has afplay; elsewhere install ffmpeg's ffplay or "
                               "pulseaudio-utils), or set PYTTS_PLAYER")
        self.proc = subprocess.Popen([*cmd, wav], stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                                     stderr=subprocess.DEVNULL, start_new_session=True)

    @property
    def playing(self) -> bool:
        return self.proc is not None and self.proc.poll() is None

    def wait(self) -> None:
        if self.proc is not None:
            self.proc.wait()

    def stop(self) -> None:
        if self.playing:
            self.proc.terminate()
            try:
                self.proc.wait(2)
            except subprocess.TimeoutExpired:
                self.proc.kill()
        self.proc = None


def title(sp: Dict[str, Any]) -> str:
    return f"{sp['voice'] + ' · ' if sp.get('voice') else ''}{sp['label']} · {Path(sp['path']).name}"


async def sources(store, ref: str) -> List[Dict[str, Any]]:
    """What a reference plays: a speaker (id or path:S1) -> that speaker; a voice name -> each of its
    speakers, most audio first. [{speaker row, turns}]"""
    rows = []
    if ref.isdigit():
        rows = [await store.speaker_by_id(int(ref))]
    elif ":" in ref and Path(ref.rpartition(":")[0]).expanduser().exists():
        row = await store.speaker(ref)
        rows = [await store.speaker_by_id(row["id"])] if row else []
    else:
        found = sorted(await store.speakers(voice=ref), key=lambda r: -(r["seconds"] or 0))
        rows = [await store.speaker_by_id(r["id"]) for r in found]
    out = []
    for sp in rows:
        if sp:
            turns = [(t["t0"], t["t1"]) for t in await store.turns(sp["media_id"], sp["label"])]
            if turns:
                out.append({"speaker": sp, "turns": turns})
    if not out:
        raise LookupError(f"no speaker or named voice {ref!r} with stored turns (pytts voices lists them)")
    return out


async def resolve(store, ref: str) -> Dict[str, Any]:
    """The first source of a reference (its longest speaker for a voice). -> {speaker row, turns, title}"""
    first = (await sources(store, ref))[0]
    return {**first, "title": title(first["speaker"])}
