"""A recording's cover (album art), from the first place that has one: a picture you uploaded (kept in the
catalogue, never written into the file), the picture the file holds (an MP3's APIC, an M4A's covr, a FLAC or
Ogg picture: ffmpeg reads each as an attached picture), or a picture beside it in its folder (cover.jpg,
folder.jpg, front.jpg, album.jpg, ...)."""

import base64
import binascii
import json
import os
import subprocess
import time
from pathlib import Path
from typing import Any, Dict, List, Optional, Tuple

MAX_BYTES = 10 * 1024 * 1024
FOLDER_NAMES = ("cover", "folder", "front", "album", "albumart", "albumartlarge", "albumartsmall")
FOLDER_EXTS = (".jpg", ".jpeg", ".png", ".webp", ".gif")


def sniff(data: bytes) -> Optional[str]:
    """The picture's type from its first bytes (JPEG, PNG, GIF, WebP), else None."""
    if data[:3] == b"\xff\xd8\xff":
        return "image/jpeg"
    if data[:8] == b"\x89PNG\r\n\x1a\n":
        return "image/png"
    if data[:6] in (b"GIF87a", b"GIF89a"):
        return "image/gif"
    if data[:4] == b"RIFF" and data[8:12] == b"WEBP":
        return "image/webp"
    return None


def picture_stream(probe: Any) -> Optional[int]:
    """The index of the file's attached picture in ffprobe's JSON, else None."""
    try:
        doc = json.loads(probe) if isinstance(probe, str) and probe else (probe or {})
    except ValueError:
        return None
    for s in (doc.get("streams") if isinstance(doc, dict) else None) or []:
        if isinstance(s, dict) and s.get("codec_type") == "video" and (s.get("disposition") or {}).get("attached_pic"):
            idx = s.get("index")
            return idx if isinstance(idx, int) else None
    return None


def folder_picture(path: str) -> Optional[Path]:
    """A cover picture beside the recording: cover, folder, front, album... (.jpg, .png, .webp, .gif), any case,
    in that order of names."""
    d = Path(path).parent
    try:
        names = {e.name.lower(): e.name for e in os.scandir(d) if e.is_file()}
    except OSError:
        return None
    for stem in FOLDER_NAMES:
        for ext in FOLDER_EXTS:
            if stem + ext in names:
                return d / names[stem + ext]
    return None


def embedded(path: str, index: int) -> Optional[bytes]:
    """The file's attached picture as it is stored (copied out by ffmpeg, not re-encoded), else None."""
    from . import audio as A
    ff = A.ffmpeg_exe()
    if not ff or not Path(path).is_file():
        return None
    try:
        p = subprocess.run([ff, "-v", "error", "-nostdin", "-i", path, "-map", f"0:{index}", "-c", "copy",
                            "-frames:v", "1", "-f", "image2pipe", "-"], capture_output=True, timeout=30)
    except (OSError, subprocess.TimeoutExpired):
        return None
    data = p.stdout
    return data if p.returncode == 0 and data and sniff(data) else None


async def _row(store, media_id: int) -> Dict[str, Any]:
    row = await store._one("SELECT m.path, m.probe, c.mime, c.size, c.at FROM media m LEFT JOIN media_covers c "
                           "ON c.media_id = m.id WHERE m.id = ?", (media_id,))
    if not row:
        raise KeyError("no such file")
    return row


async def info(store, media_id: int) -> Dict[str, Any]:
    """Where its cover comes from (source: uploaded | embedded | folder | None) and what each place has."""
    row = await _row(store, media_id)
    idx = picture_stream(row["probe"])
    pic = folder_picture(row["path"])
    sources: List[str] = []
    if row["mime"]:
        sources.append("uploaded")
    if idx is not None:
        sources.append("embedded")
    if pic is not None:
        sources.append("folder")
    return {"id": media_id, "source": sources[0] if sources else None, "sources": sources,
            "uploaded": {"type": row["mime"], "size": row["size"], "at": row["at"]} if row["mime"] else None,
            "embedded_stream": idx, "folder_file": pic.name if pic is not None else None}


async def get(store, media_id: int) -> Tuple[bytes, str, str]:
    """(picture, its type, where it came from), from the first place that has one; LookupError when none does."""
    row = await _row(store, media_id)
    if row["mime"]:
        data = (await store._one("SELECT data FROM media_covers WHERE media_id = ?", (media_id,)))["data"]
        return bytes(data), row["mime"], "uploaded"
    idx = picture_stream(row["probe"])
    if idx is not None:
        import asyncio
        data = await asyncio.to_thread(embedded, row["path"], idx)
        if data:
            return data, sniff(data) or "application/octet-stream", "embedded"
    pic = folder_picture(row["path"])
    if pic is not None:
        try:
            data = pic.read_bytes()[:MAX_BYTES + 1]
        except OSError:
            data = b""
        kind = sniff(data)
        if kind and len(data) <= MAX_BYTES:
            return data, kind, "folder"
    raise LookupError("no cover: none uploaded, none in the file and none beside it")


def decode(body: Dict[str, Any]) -> bytes:
    """{data: a data: URL or base64} -> the picture's bytes."""
    raw = body.get("data")
    if not isinstance(raw, str) or not raw:
        raise ValueError("send the picture: {data: a data: URL or base64}, or the picture itself as the body")
    if raw.startswith("data:"):
        raw = raw.split(",", 1)[1] if "," in raw else ""
    try:
        return base64.b64decode(raw, validate=True)
    except (binascii.Error, ValueError):
        raise ValueError("that isn't base64") from None


async def upload(store, media_id: int, data: bytes) -> Dict[str, Any]:
    await _row(store, media_id)
    if len(data) > MAX_BYTES:
        raise ValueError(f"too big: a cover is at most {MAX_BYTES // (1024 * 1024)} MB")
    kind = sniff(data)
    if not kind:
        raise ValueError("a cover is a JPEG, PNG, GIF or WebP picture")
    await store.db.execute(
        "INSERT INTO media_covers(media_id, mime, size, data, at) VALUES (?, ?, ?, ?, ?) ON CONFLICT(media_id) DO "
        "UPDATE SET mime = excluded.mime, size = excluded.size, data = excluded.data, at = excluded.at",
        (media_id, kind, len(data), data, time.time()))
    await store.db.commit()
    return await info(store, media_id)


async def remove(store, media_id: int) -> Dict[str, Any]:
    await _row(store, media_id)
    await store.db.execute("DELETE FROM media_covers WHERE media_id = ?", (media_id,))
    await store.db.commit()
    return await info(store, media_id)
