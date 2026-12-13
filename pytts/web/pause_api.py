"""Pausing in the API: this node's work, another node's, or every node's at once - pause (what's in progress
finishes, nothing new starts) or pause now (it all stops where it is) - and resume."""

import asyncio
import json
import socket
from typing import Any, Dict, List, Optional

from aiohttp import web

from .. import nodes as N
from ..logs import log


def _ok(data: Any = None, status: int = 200) -> web.Response:
    from .server import ok
    return ok(data, status)


class PauseAPI:
    def __init__(self, server):
        self.s = server

    def register(self, r: web.UrlDispatcher) -> None:
        r.add_get("/api/pause", self.get)
        r.add_post("/api/pause", self.pause)
        r.add_post("/api/pause/resume", self.resume)
        r.add_get("/api/workers", self.workers)
        r.add_post("/api/workers", self.set_workers)

    def _workers(self) -> Dict[str, Any]:
        from .. import limit as LM
        return {"name": self._name(), **LM.view(self.s.cfg)}

    async def workers(self, request: web.Request) -> web.Response:
        """This node's workers - {limit: null | n, configured, schedule: [rows], active: the row in force (index) or
        null, now: {workers, cpu_workers, lanes, why, capped}, cpus} - or, with ?node=<id>, another node's (asked)."""
        node = request.query.get("node")
        if node and node != "here":
            return _ok(await self._node_workers(node, None))
        return _ok(self._workers())

    async def set_workers(self, request: web.Request) -> web.Response:
        """{limit: 1} - one file at a time (a run going narrows as it goes, the next runs start so); {limit: null} -
        as configured or scheduled. {schedule: [{days, from, to, workers, cpu_workers?, label?}]} - this node's
        schedule (empty: none). {node: <id>} - another node's, sent to it."""
        body = await request.json() if request.can_read_body else {}
        body = body or {}
        node = body.get("node")
        change = {k: body[k] for k in ("limit", "schedule") if k in body}
        if node and node != "here":
            return _ok(await self._node_workers(str(node), {**change, "by": self._name()}))
        out = self.apply_workers(change, str(body.get("by") or "app")[:40])
        return _ok(out)

    def apply_workers(self, change: Dict[str, Any], by: str) -> Dict[str, Any]:
        """A change to this node's workers (from the app here, or from another node)."""
        from .. import limit as LM
        if "limit" in change:
            v = change["limit"]
            try:
                lim = int(v) if v not in (None, "", 0, False) else None
            except (TypeError, ValueError):
                raise ValueError("limit: a number of files at once, or null for as configured") from None
            LM.save(self.s.cfg, lim, by=by)
            log.info("workers %s (from the %s)", f"limited to {lim}" if lim else "as configured", by)
        if "schedule" in change:
            rows = LM.save_schedule(self.s.cfg, change["schedule"], by=by)["schedule"]
            log.info("workers: schedule %s (from the %s)", "; ".join(f"{LM.describe(r)}: {r['workers']}" for r in rows)
                     or "none", by)
        out = self._workers()
        self.s.bus.publish({"type": "workers", **out})
        return out

    async def _node_workers(self, node: str, change: Optional[Dict[str, Any]]) -> Dict[str, Any]:
        nodes = await self._nodes()
        n = next((x for x in nodes if x["id"] == node), None)
        if n is None:
            raise KeyError("no such node")
        svc = await self.s.nodes.ready()
        try:
            r = await svc.ask(n["id"], {"t": "workers", **({"set": change} if change is not None else {})}, timeout=30)
        except Exception as e:
            raise ValueError(f"{n['name']} didn't answer: {e}") from None
        if r.get("error"):
            if "unknown request" in str(r["error"]):
                raise ValueError(f"{n['name']} runs an older pytts ({n.get('version') or '?'}) that can't show or "
                                 "take a schedule from here: update it (Nodes > Update)")
            raise ValueError(f"{n['name']}: {r['error']}")
        return {**(r.get("workers") or {}), "name": n["name"], "node": n["id"]}

    def _name(self) -> str:
        return getattr(self.s.cfg, "node_name", "") or socket.gethostname()

    async def _nodes(self) -> List[Dict[str, Any]]:
        if not await N.has_peers(self.s.store):
            return []
        out = []
        for p in await N.peers(self.s.store):
            info = p.get("info") or {}
            out.append({"id": p["id"], "name": p.get("name") or p["id"][:7], "status": p.get("status") or "",
                        "version": info.get("version"), "can_pause": "paused" in info,  # (an older pytts can't)
                        "paused": info.get("paused") if isinstance(info.get("paused"), dict) else {"paused": False}})
        return out

    async def get(self, request: web.Request) -> web.Response:
        """{here: {name, paused: {paused, mode, state, since, by, going, queued}}, nodes: [{id, name, status,
        paused, can_pause, version}]} - the other nodes as they said last (each sync, and each pause / resume)."""
        return _ok({"here": {"name": self._name(), "paused": self.s.pausing.status()}, "nodes": await self._nodes()})

    async def pause(self, request: web.Request) -> web.Response:
        """{mode: finish | now, where: here | everywhere | <node id>}"""
        body = await request.json() if request.can_read_body else {}
        mode = str(body.get("mode") or "finish")
        if mode not in ("finish", "now"):
            raise ValueError("mode is finish (what's in progress finishes) or now (it all stops where it is)")
        return _ok({"results": await self._everywhere(str(body.get("where") or "here"), {"t": "pause", "mode": mode})})

    async def resume(self, request: web.Request) -> web.Response:
        """{where: here | everywhere | <node id>}"""
        body = await request.json() if request.can_read_body else {}
        return _ok({"results": await self._everywhere(str(body.get("where") or "here"), {"t": "resume"})})

    async def _everywhere(self, where: str, msg: Dict[str, Any]) -> List[Dict[str, Any]]:
        out: List[Dict[str, Any]] = []
        if where in ("here", "everywhere"):
            p = self.s.pausing
            st = await (p.pause(msg["mode"], by="from the app") if msg["t"] == "pause" else p.resume(by="from the app"))
            out.append({"node": "here", "name": self._name(), "paused": st})
        if where != "here":
            nodes = await self._nodes()
            targets = [n for n in nodes if where == "everywhere" or n["id"] == where]
            if not targets and where != "everywhere":
                raise KeyError("no such node")
            out += await asyncio.gather(*(self._ask(n, {**msg, "by": self._name()}) for n in targets))
        self.s.bus.publish({"type": "pause", "results": out})
        return out

    async def _ask(self, n: Dict[str, Any], msg: Dict[str, Any]) -> Dict[str, Any]:
        res = {"node": n["id"], "name": n["name"]}
        try:
            svc = await self.s.nodes.ready()
            r = await svc.ask(n["id"], msg, timeout=30)
        except Exception as e:
            log.info("pause: %s %s: %s: %s", msg["t"], n["name"], type(e).__name__, e)
            return {**res, "error": f"{n['name']} didn't answer: {e}"}
        if r.get("error"):
            old = "unknown request" in str(r["error"])
            why = (f"{n['name']} runs an older pytts ({n.get('version') or '?'}) that can't be paused from here: "
                   f"update it (Nodes > Update)") if old else f"{n['name']}: {r['error']}"
            return {**res, "error": why}
        await self._remember(n["id"], r.get("paused"))
        return {**res, "paused": r.get("paused")}

    async def _remember(self, pid: str, paused: Any) -> None:
        """What the node said, kept with it (the next sync says it again)."""
        st = self.s.store
        try:
            row = await st._one("SELECT info FROM peers WHERE id = ?", (pid,))
            info = json.loads(row["info"]) if row and row.get("info") else {}
            info["paused"] = paused if isinstance(paused, dict) else {"paused": False}
            await st.db.execute("UPDATE peers SET info = ? WHERE id = ?", (json.dumps(info), pid))
            await st.db.commit()
        except Exception as e:  # shown as it was until the next sync
            log.info("pause: couldn't note %s's pause: %s", pid[:7], e)
