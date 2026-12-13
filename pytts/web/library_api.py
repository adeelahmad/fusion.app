"""The API for what a recording is and how it's labelled: its class (conversation, mixed, music: the music page
lists the music, kept out of everything else), its cover (album art: uploaded, in the file, or beside it) and
your changes to its tags (kept in the catalogue: the file is never written)."""

import dataclasses
from typing import Any

from aiohttp import web

from .. import audioclass as AC
from .. import covers as CV
from .. import tagedits as TE


def _ok(data: Any = None, status: int = 200) -> web.Response:
    from .server import ok
    return ok(data, status)


class LibraryAPI:
    def __init__(self, server):
        self.s = server

    @property
    def store(self):
        return self.s.store

    def register(self, r: web.UrlDispatcher) -> None:
        for method, path, fn in (
                ("GET", "/api/music", self.music), ("GET", "/api/classes", self.classes),
                ("GET", "/api/files/{id}/class", self.get_class), ("PUT", "/api/files/{id}/class", self.set_class),
                ("GET", "/api/files/{id}/cover", self.cover), ("GET", "/api/files/{id}/cover/info", self.cover_info),
                ("PUT", "/api/files/{id}/cover", self.upload_cover), ("DELETE", "/api/files/{id}/cover", self.remove_cover),
                ("GET", "/api/files/{id}/tags", self.tags), ("PATCH", "/api/files/{id}/tags", self.edit_tags)):
            r.add_route(method, path, fn)

    # ------------------------------------------------------------------ class
    async def music(self, request: web.Request) -> web.Response:
        """?q=words&page=1&per=50: the recordings that are music, newest first."""
        q = request.query
        return _ok(await AC.music(self.store, q.get("q", ""), int(q.get("page") or 1), int(q.get("per") or 50)))

    async def classes(self, request: web.Request) -> web.Response:
        """How many recordings are conversations, mixed and music."""
        return _ok(await AC.counts(self.store))

    async def get_class(self, request: web.Request) -> web.Response:
        return _ok(await AC.get(self.store, int(request.match_info["id"])))

    async def set_class(self, request: web.Request) -> web.Response:
        """{class: conversation | mixed | music | auto}: auto goes back to what the speech check found. A recording
        skipped as music that isn't music any more is transcribed (a job: `job` in the answer)."""
        mid = int(request.match_info["id"])
        d = await self.s.body(request)
        cls = d.get("class")
        out = await AC.choose(self.store, mid, None if cls in (None, "", "auto") else str(cls))
        await self.s.archive.log("edit", media_id=mid, detail={"class": out["class"]})
        if out["transcribe"]:
            out["job"] = self._transcribe(mid)
        return _ok(out)

    def _transcribe(self, mid: int) -> str:
        """Transcribe a recording the speech check skipped as music, without that check this time."""
        from .server import Job

        async def work(job: Job):
            from ..watch import Watcher
            import shlex
            row = await self.store._one("SELECT path FROM media WHERE id = ?", (mid,))
            if not row:
                raise KeyError("no such file")
            extra = ["--overwrite", "--no-classify"]
            cfg = dataclasses.replace(self.s.cfg, watch_args=f"{self.s.cfg.watch_args} {shlex.join(extra)}".strip())
            w = Watcher(cfg, log=lambda m: job.add({"type": "log", "message": m}), on_event=job.add, use_db=False)
            self.s.transcribing[row["path"]] = "running"
            try:
                code = await w.run_batch([row["path"]])
            finally:
                self.s.transcribing.pop(row["path"], None)
            if code != 0:
                raise RuntimeError(f"the run ended with code {code}")
            return {"file_id": mid}
        name = f"#{mid}"
        return self.s.new_job("transcribe", f"Transcribe {name} (not music after all)", work).id

    # ------------------------------------------------------------------ cover
    async def cover(self, request: web.Request) -> web.StreamResponse:
        data, kind, source = await CV.get(self.store, int(request.match_info["id"]))
        return web.Response(body=data, content_type=kind,
                            headers={"X-Cover-Source": source, "Cache-Control": "private, no-cache"})

    async def cover_info(self, request: web.Request) -> web.Response:
        return _ok(await CV.info(self.store, int(request.match_info["id"])))

    async def upload_cover(self, request: web.Request) -> web.Response:
        """The picture as the body (image/jpeg, image/png, image/gif, image/webp), or {data: a data: URL or
        base64}; at most 10 MB. Kept in the catalogue: the recording's file isn't changed."""
        mid = int(request.match_info["id"])
        raw = await self.s.meta._read(request, CV.MAX_BYTES * 4 // 3 + 4096)
        if (request.content_type or "").startswith("image/"):
            data = raw
        else:
            import json
            try:
                body = json.loads(raw.decode("utf-8")) if raw else {}
            except (UnicodeDecodeError, ValueError):
                raise ValueError("expected a picture, or {data: a data: URL or base64}") from None
            if not isinstance(body, dict):
                raise ValueError("expected a JSON object")
            data = CV.decode(body)
        out = await CV.upload(self.store, mid, data)
        await self.s.archive.log("edit", media_id=mid, detail={"cover": "uploaded"})
        return _ok(out)

    async def remove_cover(self, request: web.Request) -> web.Response:
        mid = int(request.match_info["id"])
        out = await CV.remove(self.store, mid)
        await self.s.archive.log("edit", media_id=mid, detail={"cover": "removed"})
        return _ok(out)

    # ------------------------------------------------------------------ tags
    async def tags(self, request: web.Request) -> web.Response:
        return _ok(await TE.get(self.store, int(request.match_info["id"])))

    async def edit_tags(self, request: web.Request) -> web.Response:
        """{set: {tag: value}, remove: [tag], reset: true | [tag]}: kept in the catalogue, the file is never
        written."""
        mid = int(request.match_info["id"])
        d = await self.s.body(request)
        set_ = d.get("set") or {}
        remove = d.get("remove") or []
        if not isinstance(set_, dict) or not isinstance(remove, list):
            raise ValueError("set is {tag: value} and remove is [tag]")
        reset = d.get("reset")
        if reset is not None and not isinstance(reset, (bool, list)):
            raise ValueError("reset is true (every change) or [tag]")
        out = await TE.edit(self.store, mid, set_, remove, reset or None)
        await self.s.archive.log("edit", media_id=mid, detail={"tags": sorted(set(set_) | set(map(str, remove)))})
        return _ok(out)
