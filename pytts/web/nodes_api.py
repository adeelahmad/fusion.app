"""Nodes in the API: this node, the nodes it syncs with (status, what they have), adding one over SSH (a job
with the set-up's log), changing its device / environment / path mappings, syncing now, forgetting one."""

import asyncio
from typing import Any

from aiohttp import web

from .. import nodes as N


def _ok(data: Any = None, status: int = 200) -> web.Response:
    from .server import ok
    return ok(data, status)


class NodesAPI:
    def __init__(self, server):
        self.s = server
        self.service: N.NodeService = None  # type: ignore[assignment]

    @property
    def store(self):
        return self.s.store

    def register(self, r: web.UrlDispatcher) -> None:
        for method, path, fn in (
                ("GET", "/api/nodes", self.overview), ("POST", "/api/nodes", self.add),
                ("POST", "/api/nodes/install", self.install),
                ("POST", "/api/nodes/trust", self.trust), ("PATCH", "/api/nodes/{id}", self.change),
                ("DELETE", "/api/nodes/{id}", self.forget), ("POST", "/api/nodes/{id}/sync", self.sync),
                ("POST", "/api/nodes/{id}/update", self.update),
                ("POST", "/api/nodes/sync", self.sync_all)):
            r.add_route(method, path, fn)

    async def start(self) -> None:
        """With the API: the node service (it listens once there's a node to talk to)."""
        if not getattr(self.s.cfg, "node_enabled", True):
            return
        from ..peer import noise_ready
        if noise_ready():
            if not await self._has_peers():
                return  # nothing to sync with; Noise is fetched when the first node is added
            from ..bootstrap import ensure
            await asyncio.to_thread(ensure, ["nodes"])
            if noise_ready():
                return
        N.load_env()
        if not await self._has_peers():
            return  # it starts when the first node is added
        self.service = N.NodeService(self.s.cfg, await self._own_store(),
                                     log=self.s.note, on_event=self.s.node_event)
        self.service.control = getattr(self.s, "pausing", None)
        await self.service.start()

    async def _own_store(self):
        """Syncing gets its own connection: its writes waiting on another process's lock don't hold up the pages."""
        from ..store import Store
        if getattr(self, "_store", None) is None:
            self._store = await Store(self.s.cfg.db).open()
        return self._store

    async def _has_peers(self) -> bool:
        return await N.has_peers(self.store)

    async def stop(self) -> None:
        if self.service is not None:
            await self.service.stop()
        if getattr(self, "_store", None) is not None:
            await self._store.close()
            self._store = None

    async def ready(self) -> N.NodeService:
        if self.service is None:
            from ..bootstrap import ensure
            missing = (await asyncio.to_thread(ensure, ["nodes"])).get("nodes")
            if missing:
                raise ValueError(f"nodes talk over the Noise protocol: {missing}")
            self.service = N.NodeService(self.s.cfg, await self._own_store(),
                                         log=self.s.note, on_event=self.s.node_event)
            self.service.control = getattr(self.s, "pausing", None)
            await self.service.start(listen=True)
        return self.service

    async def overview(self, request: web.Request) -> web.Response:
        from ..peer import noise_missing, noise_ready
        me = N.identity()  # needs nothing installed: Noise itself is added with the first node (or Install)
        return _ok({"self": {"id": me.id, "pubkey": me.pubkey, "port": int(self.s.cfg.node_port),
                             "listening": bool(self.service and self.service.server),
                             "listen_error": (self.service.not_listening if self.service else "") or None,
                             "info": N.hello_info(self.s.cfg),
                             "enabled": bool(self.s.cfg.node_enabled), "noise": noise_ready(),
                             "noise_missing": noise_missing()},
                    "nodes": await N.peers(self.store)})

    async def install(self, request: web.Request) -> web.Response:
        """Add what Noise needs (noiseprotocol, cryptography) to this pytts's Python now, rather than with the
        first node."""
        say = self.s.threadsafe_emit

        async def work(job):
            from ..bootstrap import ensure
            from ..peer import noise_ready
            note = say(job.add)
            why = (await asyncio.to_thread(ensure, ["nodes"], "", True,
                                           lambda m: note({"type": "note", "text": m}))).get("nodes")
            left = noise_ready()
            if why or left:
                raise RuntimeError(why or left)
            return {"noise": ""}
        job = self.s.new_job("nodes", "Installing node support", work)
        return _ok({"job": job.id})

    async def add(self, request: web.Request) -> web.Response:
        spec = dict(await self.s.body(request))
        service = await self.ready()

        async def work(job):
            res = await N.setup_node(self.s.cfg, self.store, spec, job.add, service)
            await self.s.archive.log("settings", detail={"node": res["id"], "host": spec.get("host")})
            return res
        job = self.s.new_job("node", f"Setting up {spec.get('name') or spec.get('host')}", work)
        return _ok({"job": job.id})

    async def trust(self, request: web.Request) -> web.Response:
        d = await self.s.body(request)
        pid = await N.add_peer(self.store, str(d.get("pubkey", "")), str(d.get("name", "")),
                               [str(a) for a in d.get("addresses") or []], dict(d.get("options") or {}))
        (await self.ready()).poke()
        return _ok({"id": pid})

    async def change(self, request: web.Request) -> web.Response:
        d = await self.s.body(request)
        pid = request.match_info["id"]
        cur = next((p for p in await N.peers(self.store) if p["id"] == pid), None)
        if not cur:
            raise KeyError(f"no node {pid}")
        opts = {**cur["options"], **{k: d[k] for k in ("paths", "transcribe", "device", "env") if k in d}}
        await N.update_peer(self.store, pid, **{k: d[k] for k in ("name", "addresses") if k in d}, options=opts)
        return _ok(next(p for p in await N.peers(self.store) if p["id"] == pid))

    async def update(self, request: web.Request) -> web.Response:
        """Copy this pytts to a node set up from here, and restart it (a job with its log)."""
        pid = request.match_info["id"]
        p = next((x for x in await N.peers(self.store) if x["id"] == pid), None)
        if not p:
            raise KeyError(f"no node {pid}")
        try:
            d = await request.json()
        except Exception:
            d = {}
        service = await self.ready()

        async def work(job):
            return await N.update_node(self.s.cfg, self.store, p, job.add, str((d or {}).get("password") or ""), service)
        job = self.s.new_job("node", f"Updating {p.get('name') or pid[:7]}", work)
        return _ok({"job": job.id})

    async def forget(self, request: web.Request) -> web.Response:
        await N.remove_peer(self.store, request.match_info["id"])
        return _ok()

    async def sync(self, request: web.Request) -> web.Response:
        pid = request.match_info["id"]
        p = next((x for x in await N.peers(self.store) if x["id"] == pid), None)
        if not p:
            raise KeyError(f"no node {pid}")
        return _ok(await (await self.ready()).sync_peer(p))

    async def sync_all(self, request: web.Request) -> web.Response:
        return _ok(await (await self.ready()).sync_all())
