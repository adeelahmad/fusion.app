"""A recording's listening copy: AAC audio for the player, when the original is heavy to play (a video, or audio
over HEAVY_KBPS such as WAV, AIFF or FLAC at full rate) or one the browser can't play (other formats, .whisper
archives). Made once and kept in the cache (web/media/<id>-<mtime_ns>.m4a): when the recording is transcribed
(the file is at hand then, a remote one in the mirror) and when it's first played. It's played even when the
original isn't at hand (on a remote, another node's, its volume not mounted), so a long video on a NAS isn't
streamed again just to be heard; ?original=1 asks for the original."""

import asyncio
import os
from pathlib import Path
from typing import Any, Dict, Optional, Set, Union

from . import settings as S

HEAVY_KBPS = 320            # above this (MP3's most), a recording is heavy to play: a copy is played instead
BITRATE = "96k"             # the copy's: mono AAC, plenty for speech
# Clean voices (the player's Clean noise): rumble and hiss cut, the noise taken down, then speech evened out -
# speechnorm lifts quiet half-cycles up to 25x (whispers and far voices come up to the level of the rest) after the
# noise is gone, so it isn't lifted with them; a limiter keeps the peaks in.
CLEAN = ("highpass=f=80,lowpass=f=8000,afftdn=nr=18:nf=-50:tn=1,speechnorm=e=25:r=0.0001:l=1,"
         "alimiter=limit=0.95:level=false")
DIRECT = {"mp3", "m4a", "m4b", "aac", "mp4", "m4v", "mov", "wav", "flac", "webm", "ogg", "oga", "opus"}


def path_for(media_id: int, mtime_ns: Any) -> Path:
    """Where a recording's copy is kept (the file it was made from: its mtime)."""
    return S.CACHE_DIR / "web" / "media" / f"{media_id}-{mtime_ns or 0}.m4a"


def kbps(row: Dict[str, Any]) -> float:
    """Its bit rate: what ffprobe said, else its size over its length."""
    try:
        if row.get("bit_rate"):
            return float(row["bit_rate"]) / 1000
        if row.get("size") and row.get("duration"):
            return float(row["size"]) * 8 / float(row["duration"]) / 1000
    except (TypeError, ValueError, ZeroDivisionError):
        pass
    return 0.0


def playable(row: Dict[str, Any]) -> bool:
    """The browser plays the original as it is (its format)."""
    return (row.get("ext") or "") in DIRECT and not str(row.get("path") or "").lower().endswith(".whisper")


def heavy(row: Dict[str, Any]) -> bool:
    """A video, or audio over HEAVY_KBPS."""
    return bool(row.get("has_video")) or kbps(row) > HEAVY_KBPS


def wanted(row: Dict[str, Any]) -> bool:
    """A copy is what's played: the original is heavy, or the browser can't play it."""
    return heavy(row) or not playable(row)


def clean_path_for(media_id: int, mtime_ns: Any) -> Path:
    """Where a recording's clean-voices copy is kept."""
    return S.CACHE_DIR / "web" / "media" / f"{media_id}-{mtime_ns or 0}.clean.m4a"


def ready(media_id: int, mtime_ns: Any, clean: bool = False) -> Optional[Path]:
    p = (clean_path_for if clean else path_for)(media_id, mtime_ns)
    try:
        return p if p.is_file() and p.stat().st_size > 0 else None
    except OSError:
        return None


async def make(src: Union[Path, str], dest: Path, af: str = "") -> Path:
    """The copy, from a file or a URL (rclone serve's): ffmpeg, audio only (through the filters `af` when given);
    written beside and moved in."""
    from . import audio as A
    dest.parent.mkdir(parents=True, exist_ok=True)
    part = dest.with_suffix(".part.m4a")
    tmpdir = None
    if str(src).lower().endswith(".whisper"):
        import tempfile
        tmpdir = tempfile.mkdtemp(prefix="pytts_w_")
        src = await asyncio.to_thread(A.extract_whisper_audio, Path(src), Path(tmpdir))
    try:
        proc = await asyncio.create_subprocess_exec(
            A.need_ffmpeg(), "-nostdin", "-v", "error", "-y", "-i", str(src), "-vn", "-ac", "1",
            *(["-af", af] if af else []), "-c:a", "aac", "-b:a", BITRATE, "-movflags", "+faststart", str(part),
            stderr=asyncio.subprocess.PIPE)
        _, err = await proc.communicate()
    finally:
        if tmpdir:
            import shutil
            shutil.rmtree(tmpdir, ignore_errors=True)
    if proc.returncode != 0:
        try:
            part.unlink()
        except OSError:
            pass
        raise ValueError(f"can't convert it for the browser: {err.decode(errors='replace')[-200:]}")
    os.replace(part, dest)
    return dest


_making: Set[Any] = set()
failed: Dict[int, str] = {}  # the clean copies that couldn't be made, and why (for the player to say)


def making(media_id: int, clean: bool = False) -> bool:
    return ((media_id, "clean") if clean else media_id) in _making


def soon(media_id: int, mtime_ns: Any, src: Union[Path, str], log=None, clean: bool = False) -> None:
    """Make the copy (or the clean-voices copy) in the background (the original plays meanwhile); once at a time
    per recording."""
    key = (media_id, "clean") if clean else media_id
    if key in _making:
        return
    _making.add(key)
    if clean:
        failed.pop(media_id, None)

    async def go():
        try:
            if clean:
                await make(src, clean_path_for(media_id, mtime_ns), CLEAN)
            else:
                await make(src, path_for(media_id, mtime_ns))
        except Exception as e:  # the original still plays
            if clean:
                failed[media_id] = str(e)
            if log:
                log(f"{'clean voices' if clean else 'listening copy'} of #{media_id}: {e}")
        finally:
            _making.discard(key)
    asyncio.ensure_future(go())
