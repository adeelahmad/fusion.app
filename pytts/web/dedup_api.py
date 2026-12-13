"""The API for duplicates (pytts/dedup.py): looking for them over the library, a search's results or some
collections; two transcripts side by side; the AI's view of pairs; hiding copies, telling pairs apart, and the
hidden ones (undo)."""

import asyncio
from typing import Any, Dict, List, Optional

from aiohttp import web

from .. import dedup as D


def _ok(data: Any = None, status: int = 200) -> web.Response:
    from .server import ok
    return ok(data, status)


class DedupAPI:
    def __init__(self, server):
        self.s = server

    @property
    def store(self):
        return self.s.store

    def register(self, r: web.UrlDispatcher) -> None:
        for method, path, fn in (
                ("POST", "/api/dedup/scan", self.scan), ("GET", "/api/dedup/compare", self.compare),
                ("POST", "/api/dedup/judge", self.judge), ("POST", "/api/dedup/hide", self.hide),
                ("POST", "/api/dedup/distinct", self.distinct), ("GET", "/api/dedup/hidden", self.hidden),
                ("POST", "/api/dedup/undo", self.undo), ("GET", "/api/files/{id}/duplicate", self.of)):
            r.add_route(method, path, fn)

    async def _scope(self, d: Dict[str, Any]) -> Optional[List[int]]:
        """None: the whole library; else the recordings of a search ({query: {...}}) or of collections."""
        scope = d.get("scope") or "library"
        if scope == "library":
            return None
        if scope == "search":
            return await self.s.archive.ids_of({"query": d.get("query") or {}}, limit=50000)
        if scope == "collections":
            from .. import collect as K
            ids: List[int] = []
            for c in d.get("collections") or []:
                ids += await K.member_ids(self.store, await K.resolve(self.store, c))
            return sorted(set(ids))
        raise ValueError("scope: library, search (with query) or collections (with collections)")

    async def scan(self, request: web.Request) -> web.Response:
        """{scope: library|search|collections, query?, collections?, same?, review?}: a job; its result is what
        dedup.scan finds."""
        d = await self.s.body(request)
        cfg = self.s.cfg
        try:
            same = float(d.get("same") or getattr(cfg, "dedup_same", 0.97))
            review = float(d.get("review") or getattr(cfg, "dedup_review", 0.80))
        except (TypeError, ValueError):
            return _ok({"error": "same and review are numbers from 0 to 1"}, 400)
        if not (0 < review <= same <= 1):
            return _ok({"error": "review (ask me from) is at most same (duplicates from), both from 0 to 1"}, 400)
        try:
            ids = await self._scope(d)
        except (ValueError, LookupError) as e:
            return _ok({"error": str(e)}, 400)
        where = {"library": "the whole library", "search": "these search results",
                 "collections": "these collections"}.get(d.get("scope") or "library", "")

        async def work(job):
            def progress(done, total):
                self.s.loop.call_soon_threadsafe(job.add, {"type": "progress", "done": done, "total": total,
                                                           "text": f"{done:,} of {total:,} pairs compared"})
            out = await D.scan(self.store, ids, same, review, log=lambda m: job.add({"type": "note", "text": m}),
                               progress=progress)
            out["scope"] = d.get("scope") or "library"
            if out["copies"] or out["maybe"]:
                tell = getattr(self.s, "_tell", None)
                if tell:
                    tell("duplicates", f"Duplicates in {where}: {out['copies']} copies, {len(out['maybe'])} to look at",
                         "", "/duplicates")
            return out
        job = self.s.new_job("dedup", f"Looking for duplicates in {where}", work)
        return _ok({"job": job.id}, 202)

    async def compare(self, request: web.Request) -> web.Response:
        try:
            a, b = int(request.query["a"]), int(request.query["b"])
        except (KeyError, ValueError):
            return _ok({"error": "a and b: two recordings' ids"}, 400)
        try:
            return _ok(await D.compare(self.store, a, b))
        except LookupError as e:
            return _ok({"error": str(e)}, 404)

    async def judge(self, request: web.Request) -> web.Response:
        """{pairs: [[a, b], ...]}: a job asking the AI about each; its result {verdicts: [...]}."""
        d = await self.s.body(request)
        pairs = [(int(p[0]), int(p[1])) for p in d.get("pairs") or [] if isinstance(p, (list, tuple)) and len(p) == 2]
        if not pairs:
            return _ok({"error": "pairs: [[a, b], ...]"}, 400)
        from ..llm import Client
        client = Client.from_settings(self.s.cfg)
        if client.problem():
            return _ok({"error": f"AI isn't set up: {client.problem()} (Settings)"}, 409)

        async def work(job):
            verdicts, failed = [], []
            for n, (a, b) in enumerate(pairs, 1):
                try:
                    pair = await D.compare(self.store, a, b)
                    verdicts.append(await asyncio.to_thread(D.judge, client, pair))
                except Exception as e:  # one pair's failure doesn't end the others
                    failed.append({"a": a, "b": b, "error": f"{type(e).__name__}: {e}"[:300]})
                job.add({"type": "progress", "done": n, "total": len(pairs), "text": f"{n} of {len(pairs)} pairs"})
            if not verdicts and failed:
                raise RuntimeError(failed[0]["error"])
            return {"verdicts": verdicts, "failed": failed}
        job = self.s.new_job("ai", f"The AI on {len(pairs)} possible duplicate{'s' * (len(pairs) != 1)}", work)
        return _ok({"job": job.id}, 202)

    async def hide(self, request: web.Request) -> web.Response:
        """{pairs: [{copy, keep, how?, score?}], by?: you|ai}: each copy hidden as a duplicate of what's kept."""
        d = await self.s.body(request)
        try:
            pairs = [{"copy": int(p["copy"]), "keep": int(p["keep"]), "how": p.get("how"), "score": p.get("score")}
                     for p in d.get("pairs") or []]
        except (KeyError, TypeError, ValueError):
            return _ok({"error": "pairs: [{copy, keep}]"}, 400)
        by = "ai" if d.get("by") == "ai" else "you"
        n = await D.hide(self.store, pairs, by)
        from .. import collect as K
        await K.up_to_date(self.store)
        return _ok({"hidden": n})

    async def distinct(self, request: web.Request) -> web.Response:
        """{pairs: [[a, b]]}: not duplicates (not asked about again)."""
        d = await self.s.body(request)
        try:
            pairs = [(int(p[0]), int(p[1])) for p in d.get("pairs") or []]
        except (TypeError, ValueError, IndexError):
            return _ok({"error": "pairs: [[a, b]]"}, 400)
        return _ok({"told_apart": await D.tell_apart(self.store, pairs)})

    async def hidden(self, request: web.Request) -> web.Response:
        return _ok({"hidden": await D.hidden(self.store)})

    async def undo(self, request: web.Request) -> web.Response:
        """{ids: [...]} or {all: true}: hidden duplicates put back as they were."""
        d = await self.s.body(request)
        n = await D.undo(self.store, None if d.get("all") else [int(i) for i in d.get("ids") or []])
        from .. import collect as K
        await K.up_to_date(self.store)
        return _ok({"put_back": n})

    async def of(self, request: web.Request) -> web.Response:
        try:
            mid = int(request.match_info["id"])
        except ValueError:
            return _ok({"error": "no such recording"}, 404)
        return _ok({"duplicate": await D.of(self.store, mid)})
