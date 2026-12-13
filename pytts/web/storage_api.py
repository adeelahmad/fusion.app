"""Storage in the API: rclone (install, version), remotes set up from the app (the backends' own questions,
OAuth sign-ins included), secure stores (crypt over chunker), browsing, testing, and the caches."""

import asyncio
from typing import Any

from aiohttp import web

from .. import storage as ST


def _ok(data: Any = None, status: int = 200) -> web.Response:
    from .server import ok
    return ok(data, status)


class StorageAPI:
    def __init__(self, server):
        self.s = server

    @property
    def cfg(self):
        return self.s.cfg

    def register(self, r: web.UrlDispatcher) -> None:
        for method, path, fn in (
                ("GET", "/api/storage", self.overview), ("POST", "/api/storage/rclone/install", self.install),
                ("GET", "/api/storage/providers", self.providers),
                ("POST", "/api/storage/remotes", self.create), ("PATCH", "/api/storage/remotes/{name}", self.update),
                ("GET", "/api/storage/remotes/{name}", self.detail),
                ("POST", "/api/storage/remotes/{name}/share", self.share),
                ("DELETE", "/api/storage/remotes/{name}", self.delete),
                ("POST", "/api/storage/remotes/{name}/continue", self.answer),
                ("POST", "/api/storage/remotes/{name}/test", self.test),
                ("GET", "/api/storage/browse", self.browse),
                ("POST", "/api/storage/stores", self.make_store), ("GET", "/api/storage/stores/{name}/keys", self.keys),
                ("POST", "/api/storage/cache/clear", self.clear), ("POST", "/api/storage/cache/evict", self.evict),
                ("GET", "/api/storage/copies", self.copies), ("POST", "/api/storage/copies/run", self.copy_now),
                ("GET", "/api/storage/snapshots", self.snapshots), ("POST", "/api/storage/snapshots/now", self.snapshot_now),
                ("GET", "/api/storage/download", self.download), ("POST", "/api/storage/upload", self.upload),
                ("POST", "/api/storage/copy", self.copy), ("POST", "/api/storage/mkdir", self.mkdir)):
            r.add_route(method, path, fn)

    async def call(self, fn, *args):
        try:
            return await asyncio.to_thread(fn, *args)
        except ST.RcloneError as e:
            raise ValueError(str(e)) from None

    async def overview(self, request: web.Request) -> web.Response:
        exe = ST.exe(self.cfg)
        out = {"rclone": {"path": exe, "version": await asyncio.to_thread(ST.version, self.cfg) if exe else "",
                          "config": str(ST.conf(self.cfg)),
                          "yours": await asyncio.to_thread(ST.user_config, self.cfg) if exe else None},
               "remotes": await self.call(ST.remotes, self.cfg) if exe else [],
               "nodes": await self._node_count(),
               "usage": await asyncio.to_thread(ST.usage, self.cfg),
               "settings": {k: getattr(self.cfg, k) for k in ("archive_store", "archive_layout", "archive_outputs",
                                                               "remote_cache_gb", "remote_cache_days", "vfs_cache_gb",
                                                              "vfs_cache_hours", "rclone_path", "rclone_config",
                                                              "snapshot_minutes", "snapshot_keep", "snapshot_store")}}
        return _ok(out)

    async def _node_count(self) -> int:
        from .. import nodes as N
        try:
            return len(await N.peers(self.s.store)) if await N.has_peers(self.s.store) else 0
        except Exception:
            return 0

    async def install(self, request: web.Request) -> web.Response:
        async def work(job):
            path = await asyncio.to_thread(ST.install, lambda m: job.add({"type": "note", "text": m}))
            return {"path": path, "version": await asyncio.to_thread(ST.version, self.cfg)}
        job = self.s.new_job("rclone", "Installing rclone", work)
        return _ok({"job": job.id})

    async def copies(self, request: web.Request) -> web.Response:
        """The default store: what's copied there, what's failing, and the copier's last round."""
        from .. import copies as CP
        out = await CP.status(self.s.store, self.cfg)
        copier = getattr(self.s, "copier", None)
        out.update(layout=self.cfg.archive_layout, outputs=bool(self.cfg.archive_outputs),
                   running=bool(copier and copier.task and not copier.task.done()), last=(copier.last if copier else {}))
        return _ok(out)

    async def copy_now(self, request: web.Request) -> web.Response:
        """Copy everything that's missing to the default store now (a job with its progress)."""
        from .. import copies as CP
        from ..store import Store
        CP.store_of(self.cfg)  # (a bad setting says so before anything starts)
        if not (self.cfg.archive_store or "").strip():
            raise ValueError("no default store yet: pick one first")

        async def work(job):
            st = await Store(self.cfg.db).open()  # its own connection: waiting to write holds up nothing else
            total = {"copied": 0, "updated": 0, "failed": 0, "errors": []}
            try:
                todo = len(await CP.pending(st, self.cfg, 1000000)) or None
                job.add({"type": "progress", "done": 0, "total": todo})
                while True:
                    res = await CP.run(st, self.cfg, lambda m: job.add({"type": "note", "text": m}), limit=50,
                                       progress=lambda d, n: job.add({"type": "progress", "done": total["copied"]
                                                                      + total["updated"] + total["failed"] + d,
                                                                      "total": todo}))
                    for k in ("copied", "updated", "failed"):
                        total[k] += res.get(k, 0)
                    total["errors"] += res.get("errors", [])[:20]
                    if not (res.get("copied") or res.get("updated")):
                        break
                return {**total, **await CP.status(st, self.cfg)}
            finally:
                await st.close()
        job = self.s.new_job("copies", f"Copying to {self.cfg.archive_store}", work)
        return _ok({"job": job.id})

    # ------------------------------------------------------------------ snapshots of the catalogue and indexes
    async def snapshots(self, request: web.Request) -> web.Response:
        """Where snapshots go, the last one (or what went wrong), and this machine's snapshots there
        (?all=1: every machine's)."""
        from .. import offsite as O
        out = await asyncio.to_thread(O.status, self.cfg)
        snap = getattr(self.s, "snapshots", None)
        out["taking"] = bool(snap and snap.taking)
        out["list"] = []
        if out["place"] and ST.exe(self.cfg):
            try:
                out["list"] = await self.call(O.everywhere if request.query.get("all") else O.listing, self.cfg)
            except ValueError as e:
                out["list_error"] = str(e)
        return _ok(out)

    async def snapshot_now(self, request: web.Request) -> web.Response:
        """A snapshot now, whether or not anything changed (a job with its progress)."""
        from .. import offsite as O
        if not O.place(self.cfg):
            raise ValueError("no place for snapshots yet: pick a default store first (or set snapshot_store)")
        snap = getattr(self.s, "snapshots", None)
        if snap is None:
            raise ValueError("snapshots aren't running in this app")

        async def work(job):
            job.add({"type": "progress", "done": 0, "total": None})
            emit = self.s.threadsafe(job)  # (the snapshot is taken in a thread)
            try:
                return await snap.now(force=True, log=lambda m: emit({"type": "note", "text": m}),
                                      progress=lambda d, n: emit({"type": "progress", "done": d, "total": n}))
            except (O.OffsiteError, ST.RcloneError) as e:
                raise ValueError(str(e)) from None
        job = self.s.new_job("snapshot", "Snapshot of the catalogue", work)
        return _ok({"job": job.id})

    # ------------------------------------------------------------------ exploring a remote
    async def _remote_path(self, path: str, folder: bool = False) -> str:
        """A path in one of the remotes set up here (remote:path), nothing else."""
        path = (path or "").strip()
        names = [r["name"] for r in await asyncio.to_thread(ST.remotes, self.cfg)]
        if not ST.is_remote(path, names):
            raise ValueError(f"not a path in a remote set up here (remote:path): {path}")
        remote, rest = ST.split(path)
        if any(p == ".." for p in rest.split("/")):
            raise ValueError("no .. in paths")
        if not folder and not rest:
            raise ValueError("a file, not the remote itself")
        return path

    async def download(self, request: web.Request) -> web.StreamResponse:
        """A file from a remote, streamed through rclone (rclone cat): saved by the browser."""
        path = await self._remote_path(request.query.get("path", ""))
        rc = ST.exe(self.cfg)
        if not rc:
            raise ValueError("rclone isn't installed (Storage > Install rclone)")
        name = path.rsplit("/", 1)[-1].split(":", 1)[-1] or "file"
        size = None
        try:
            st = await asyncio.to_thread(ST.run, self.cfg, "lsjson", "--stat", "--no-mimetype", path, json_out=True,
                                         timeout=60)
            size = int(st.get("Size")) if isinstance(st, dict) and st.get("Size") is not None and not st.get("IsDir") else None
            if isinstance(st, dict) and st.get("IsDir"):
                raise ValueError("that's a folder: download its files, or copy it")
        except ST.RcloneError as e:
            raise KeyError(f"can't find {path}: {e}") from None
        proc = await asyncio.create_subprocess_exec(rc, "--config", str(ST.conf(self.cfg)), "cat", path,
                                                    stdout=asyncio.subprocess.PIPE, stderr=asyncio.subprocess.PIPE)
        from urllib.parse import quote
        resp = web.StreamResponse(headers={"Content-Type": "application/octet-stream",
                                           "Content-Disposition": f"attachment; filename*=UTF-8''{quote(name)}"})
        if size is not None:
            resp.content_length = size
        await resp.prepare(request)
        try:
            assert proc.stdout is not None
            while True:
                chunk = await proc.stdout.read(256 * 1024)
                if not chunk:
                    break
                await resp.write(chunk)
            await proc.wait()
        except (ConnectionError, asyncio.CancelledError):
            if proc.returncode is None:
                proc.kill()
            raise
        await resp.write_eof()
        return resp

    async def upload(self, request: web.Request) -> web.Response:
        """Files from the browser into a remote folder (?path=remote:folder), streamed to rclone rcat."""
        folder = await self._remote_path(request.query.get("path", ""), folder=True)
        rc = ST.exe(self.cfg)
        if not rc:
            raise ValueError("rclone isn't installed (Storage > Install rclone)")
        reader = await request.multipart()
        done = []
        while True:
            part = await reader.next()
            if part is None:
                break
            if not getattr(part, "filename", None):
                continue
            from urllib.parse import unquote
            name = unquote(part.filename).replace("\\", "/").rsplit("/", 1)[-1].strip()
            if not name or name in (".", ".."):
                continue
            dest = folder + ("" if folder.endswith((":", "/")) else "/") + name
            proc = await asyncio.create_subprocess_exec(rc, "--config", str(ST.conf(self.cfg)), "rcat", dest,
                                                        stdin=asyncio.subprocess.PIPE, stdout=asyncio.subprocess.PIPE,
                                                        stderr=asyncio.subprocess.PIPE)
            n = 0
            assert proc.stdin is not None
            try:
                while True:
                    chunk = await part.read_chunk(256 * 1024)
                    if not chunk:
                        break
                    proc.stdin.write(chunk)
                    await proc.stdin.drain()
                    n += len(chunk)
                proc.stdin.close()
                _, err = await proc.communicate()
            except BaseException:
                proc.kill()
                raise
            if proc.returncode != 0:
                raise ValueError(f"rclone rcat {dest}: {(err or b'').decode(errors='replace').strip()[-300:]}")
            done.append({"path": dest, "size": n})
        from ..logs import log
        log.info("storage: uploaded %d file(s) to %s", len(done), folder)
        return _ok({"uploaded": done})

    async def copy(self, request: web.Request) -> web.Response:
        """Copy files or folders between remotes (or within one): {paths: [...], to: "remote:folder"} (a job)."""
        d = await self.s.body(request)
        srcs = [await self._remote_path(str(p)) for p in (d.get("paths") or [])]
        to = await self._remote_path(str(d.get("to") or ""), folder=True)
        if not srcs:
            raise ValueError("nothing to copy")

        async def work(job):
            done = []
            for i, src in enumerate(srcs):
                job.add({"type": "progress", "done": i, "total": len(srcs)})
                name = src.rsplit("/", 1)[-1].split(":", 1)[-1]
                dest = to + ("" if to.endswith((":", "/")) else "/") + name
                st = await asyncio.to_thread(ST.run, self.cfg, "lsjson", "--stat", "--no-mimetype", src, json_out=True,
                                             timeout=60)
                verb = "copy" if isinstance(st, dict) and st.get("IsDir") else "copyto"
                job.add({"type": "note", "text": f"{src} -> {dest}"})
                await asyncio.to_thread(ST.run, self.cfg, verb, src, dest, timeout=24 * 3600)
                done.append(dest)
            job.add({"type": "progress", "done": len(srcs), "total": len(srcs)})
            return {"copied": done}
        job = self.s.new_job("storage", f"Copying {len(srcs)} item{'s' * (len(srcs) != 1)} to {to}", work)
        return _ok({"job": job.id})

    async def mkdir(self, request: web.Request) -> web.Response:
        d = await self.s.body(request)
        path = await self._remote_path(str(d.get("path") or ""))
        await self.call(ST.run, self.cfg, "mkdir", path)
        return _ok({"path": path})

    async def providers(self, request: web.Request) -> web.Response:
        return _ok(await self.call(ST.providers, self.cfg))

    async def create(self, request: web.Request) -> web.Response:
        d = await self.s.body(request)
        return _ok(await self.call(ST.create, self.cfg, str(d.get("name", "")), str(d.get("type", "")),
                                   dict(d.get("params") or {})))

    async def answer(self, request: web.Request) -> web.Response:
        d = await self.s.body(request)
        return _ok(await self.call(ST.answer, self.cfg, request.match_info["name"], str(d.get("state", "")),
                                   d.get("result")))

    async def update(self, request: web.Request) -> web.Response:
        """{params: {option: value}, clear: [option]}: a secret left empty (or KEEP) stays as it is."""
        d = await self.s.body(request)
        return _ok(await self.call(ST.update, self.cfg, request.match_info["name"], dict(d.get("params") or {}),
                                   [str(x) for x in d.get("clear") or []]))

    async def share(self, request: web.Request) -> web.Response:
        """Set this remote (and the ones it's built on) up on every node, or those given ({nodes: [id], replace}), over
        the nodes' encrypted link: so any of them can watch folders on it. {nodes: [{id, name, results | error}]}."""
        from .. import nodes as N
        d = await self.s.body(request)
        sections = await self.call(ST.export_remote, self.cfg, request.match_info["name"])
        peers = await N.peers(self.s.store)
        want = {str(x) for x in d.get("nodes") or []}
        peers = [p for p in peers if not want or p["id"] in want]
        if not peers:
            raise ValueError("no nodes to share it with (Nodes adds them)")
        svc = await self.s.nodes.ready()
        out = []
        for p in peers:
            row = {"id": p["id"], "name": p.get("name") or p["id"][:7]}
            try:
                got = await svc.ask(p["id"], {"t": "remotes", "sections": sections, "replace": bool(d.get("replace"))}, 120)
                if got.get("error"):
                    row["error"] = str(got["error"])
                else:
                    row["results"] = got.get("results") or {}
            except Exception as e:  # offline, or an older pytts there
                row["error"] = f"{type(e).__name__}: {e}"
            out.append(row)
        return _ok({"nodes": out})

    async def detail(self, request: web.Request) -> web.Response:
        """One remote as set (secrets left out: secret_set names those that have a value), to edit it."""
        try:
            return _ok(await self.call(ST.detail, self.cfg, request.match_info["name"]))
        except KeyError as e:
            raise KeyError(str(e).strip("'\"")) from None

    async def delete(self, request: web.Request) -> web.Response:
        await self.call(ST.delete, self.cfg, request.match_info["name"])
        return _ok()

    async def test(self, request: web.Request) -> web.Response:
        """Can it be reached (?room=1: and how much space it has, when its backend says)."""
        room = request.query.get("room") in ("1", "true", "yes")
        return _ok(await asyncio.to_thread(ST.test, self.cfg, request.match_info["name"], room))

    async def browse(self, request: web.Request) -> web.Response:
        dirs = request.query.get("dirs") in ("1", "true", "yes")
        return _ok(await self.call(ST.browse, self.cfg, request.query.get("path", ""), dirs))

    async def make_store(self, request: web.Request) -> web.Response:
        d = await self.s.body(request)
        out = await self.call(ST.make_store, self.cfg, str(d.get("name", "")), str(d.get("base", "")),
                              str(d.get("chunk_size") or "64M"))
        await self.s.archive.log("settings", detail={"store": out["name"], "base": out["base"]})
        return _ok(out)

    async def keys(self, request: web.Request) -> web.Response:
        return _ok(ST.store_keys(request.match_info["name"]))

    async def clear(self, request: web.Request) -> web.Response:
        ST.SERVED.stop()
        return _ok({"files": await asyncio.to_thread(ST.clear_cache, self.cfg)})

    async def evict(self, request: web.Request) -> web.Response:
        return _ok(await asyncio.to_thread(ST.evict, self.cfg))
