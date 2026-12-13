"""Downloads saved by pytts itself, for the desktop app: its window (a system web view) doesn't always download what a
link or an export gives (WebKit shows a text file instead of saving it, and doesn't save a file the page made), so
the app asks pytts, on the same computer, to save it to the Downloads folder (downloads_dir) - a link of the API
(fetched here with the token, streamed to the file: an export of many GB never passes through the page), or bytes
the page made (a picture of the graph, a CSV). It says where it went; Show in Finder opens the folder on it.

A browser on another computer downloads the usual way (the app tells which one it is: /api/info's `desktop`)."""

import asyncio
import os
import re
import subprocess
import sys
import time
import urllib.parse
from pathlib import Path
from typing import Any, Optional, Set

from aiohttp import ClientSession, ClientTimeout, web

from ..logs import log


def _ok(data: Any = None, status: int = 200) -> web.Response:
    from .server import ok
    return ok(data, status)


def downloads_dir(cfg: Any) -> Path:
    """Where downloads go: downloads_dir, else this user's Downloads folder (made when there's none)."""
    raw = str(getattr(cfg, "downloads_dir", "") or "").strip()
    d = Path(raw).expanduser() if raw else Path.home() / "Downloads"
    d.mkdir(parents=True, exist_ok=True)
    return d


def clean_name(name: str, fallback: str = "download") -> str:
    """A file name safe on every system: no folders, no control or reserved characters, not too long."""
    name = os.path.basename(str(name or "").replace("\\", "/")).strip().strip(".")
    name = re.sub(r'[\x00-\x1f<>:"/\\|?*]', "_", name)
    if not name:
        name = fallback
    stem, dot, ext = name.rpartition(".")
    if dot and len(ext) <= 12 and stem:
        return stem[:180] + "." + ext
    return name[:200]


def free_path(folder: Path, name: str) -> Path:
    """`name` in the folder, or `name (2)`, `name (3)`... when it's taken."""
    p = folder / name
    if not p.exists():
        return p
    stem, ext = os.path.splitext(name)
    for n in range(2, 10000):
        p = folder / f"{stem} ({n}){ext}"
        if not p.exists():
            return p
    return folder / f"{stem} ({int(time.time())}){ext}"


def name_from(disposition: str) -> Optional[str]:
    """The file name a Content-Disposition gives (filename*=UTF-8''... first)."""
    m = re.search(r"filename\*\s*=\s*([^;]+)", disposition or "", re.I)
    if m:
        v = m.group(1).strip().strip('"')
        if "''" in v:
            v = v.split("''", 1)[1]
        return urllib.parse.unquote(v)
    m = re.search(r'filename\s*=\s*"([^"]*)"', disposition or "", re.I) or \
        re.search(r"filename\s*=\s*([^;]+)", disposition or "", re.I)
    return m.group(1).strip() if m else None


def reveal(path: Path) -> None:
    """Show the file in the file manager (Finder, Explorer, or the folder on Linux)."""
    if sys.platform == "darwin":
        cmd = ["open", "-R", str(path)]
    elif os.name == "nt":
        cmd = ["explorer", f"/select,{path}"]
    else:
        cmd = ["xdg-open", str(path.parent)]
    subprocess.Popen(cmd, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True)


async def _write(target: Path, stream) -> int:
    """A stream into the file, by way of target.part (so a half-saved download never has the real name)."""
    part = target.with_name(target.name + ".part")
    size = 0
    try:
        f = await asyncio.to_thread(open, part, "wb")
        try:
            async for chunk in stream.iter_chunked(1 << 20):
                await asyncio.to_thread(f.write, chunk)
                size += len(chunk)
        finally:
            await asyncio.to_thread(f.close)
        await asyncio.to_thread(os.replace, part, target)
    finally:
        part.unlink(missing_ok=True)
    return size


class DownloadsAPI:
    def __init__(self, server):
        self.s = server
        self.saved: Set[str] = set()  # (only these are shown in the file manager on request)

    def register(self, r: web.UrlDispatcher) -> None:
        r.add_post("/api/downloads/save", self.save)
        r.add_post("/api/downloads/reveal", self.reveal)

    @staticmethod
    def _desktop_only(request: web.Request) -> None:
        """Saving onto this computer is for the desktop app here (its requests carry the token; a browser - maybe
        on another computer - has the cookie, and downloads the usual way)."""
        from .server import COOKIE
        desktop = request.headers.get("X-Pytts-Desktop") == "1" or (
            request.headers.get("Authorization", "").startswith("Bearer ") and not request.cookies.get(COOKIE))
        if not desktop:
            raise PermissionError("a browser downloads the file itself; this saves files for the desktop app")

    async def save(self, request: web.Request) -> web.Response:
        """{url: /api/... (fetched here, with the token), name?} or the file's bytes (?name=...): saved to the
        Downloads folder; {path, name, folder, bytes}."""
        self._desktop_only(request)
        folder = await asyncio.to_thread(downloads_dir, self.s.cfg)
        if request.content_type == "application/json":
            d = await self.s.body(request)
            url = str(d.get("url") or "")
            if not re.match(r"^/(api|media)/", url) or url.startswith("/api/downloads/"):
                raise ValueError("url: a link of this pytts (/api/... or /media/...)")
            target, size = await self._fetch(request, url, folder, d.get("name"))
        else:
            target = free_path(folder, clean_name(request.query.get("name", ""), "download"))
            size = await _write(target, request.content)
        self.saved.add(str(target))
        log.info("downloads: saved %s (%d bytes)", target, size)
        return _ok({"path": str(target), "name": target.name, "folder": str(folder), "bytes": size})

    async def _fetch(self, request: web.Request, url: str, folder: Path, name: Optional[str]):
        """The link, asked of this API where the request came in (its port, or its file socket), with the token."""
        where = request.transport.get_extra_info("sockname") if request.transport else None
        if isinstance(where, (tuple, list)) and len(where) >= 2:
            host = str(where[0])
            host = "127.0.0.1" if host in ("0.0.0.0", "") else "::1" if host == "::" else host
            shown = f"[{host}]" if ":" in host else host
            base, connector, host_header = f"http://{shown}:{where[1]}", None, f"{shown}:{where[1]}"
        elif isinstance(where, str) and where:  # the API's file socket
            from aiohttp import UnixConnector
            base, connector, host_header = "http://localhost", UnixConnector(path=where), "localhost"
        else:
            port = self.s.cfg.api_port
            base, connector, host_header = f"http://127.0.0.1:{port}", None, f"127.0.0.1:{port}"
        headers = {"Authorization": f"Bearer {self.s.token}", "X-Pytts": "1", "Host": host_header}
        async with ClientSession(connector=connector,
                                 timeout=ClientTimeout(total=None, sock_read=600, connect=10)) as session:
            async with session.get(base + url, headers=headers, allow_redirects=False) as up:
                if up.status != 200:
                    try:
                        why = (await up.json()).get("error")
                    except Exception:
                        why = None
                    raise ValueError(why or f"that link answered {up.status}")
                fallback = url.split("?", 1)[0].rstrip("/").rsplit("/", 1)[-1] or "download"
                target = free_path(folder, clean_name(name or name_from(up.headers.get("Content-Disposition", ""))
                                                      or fallback))
                size = await _write(target, up.content)
        return target, size

    async def reveal(self, request: web.Request) -> web.Response:
        """{path}: a file saved here, shown in the file manager."""
        self._desktop_only(request)
        d = await self.s.body(request)
        p = str(d.get("path") or "")
        if p not in self.saved or not Path(p).exists():
            raise KeyError("that download isn't there (only ones saved here can be shown)")
        await asyncio.to_thread(reveal, Path(p))
        return _ok()
