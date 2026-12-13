"""The API for encrypted backups (pytts/backup.py): the passphrase (and the recovery key, shown once), the places
backups go (what's in them, when, how many are kept, how often they're checked), backing up and checking now,
the backups at a place - this computer's or another's - and putting one back."""

import asyncio
from typing import Any, Dict

from aiohttp import web

from .. import backup as BK


def _ok(data: Any = None, status: int = 200) -> web.Response:
    from .server import ok
    return ok(data, status)


class BackupAPI:
    def __init__(self, server):
        self.s = server

    def register(self, r: web.UrlDispatcher) -> None:
        for method, path, fn in (
                ("GET", "/api/backups", self.overview), ("POST", "/api/backups/install", self.install),
                ("POST", "/api/backups/passphrase", self.passphrase), ("POST", "/api/backups/places", self.add),
                ("PATCH", "/api/backups/places/{id}", self.change), ("DELETE", "/api/backups/places/{id}", self.forget),
                ("POST", "/api/backups/places/{id}/now", self.now), ("POST", "/api/backups/places/{id}/check", self.check),
                ("POST", "/api/backups/browse", self.browse), ("POST", "/api/backups/restore", self.restore),
                ("POST", "/api/backups/apply", self.apply)):
            r.add_route(method, path, fn)

    def _progress(self, job, what: str):
        """Progress for a job's bar, every tenth of the way: "12 of 230 MB read"."""
        last = [-1]

        def progress(done: int, total: int) -> None:
            step = int(done * 10 / total) if total else 10
            if step == last[0]:
                return
            last[0] = step
            mb = lambda b: f"{b / 1e6:,.0f}" if b >= 1e6 else f"{b / 1e6:.1f}"  # noqa: E731
            self.s.loop.call_soon_threadsafe(job.add, {"type": "progress", "done": done, "total": total,
                                                       "text": f"{mb(done)} of {mb(total)} MB {what}"})
        return progress

    def _view(self) -> Dict[str, Any]:
        st = BK.status(self.s.cfg)
        runner = getattr(self.s, "backups", None)
        st["running"] = getattr(runner, "running", None)
        return st

    async def overview(self, request: web.Request) -> web.Response:
        return _ok(await asyncio.to_thread(self._view))

    async def install(self, request: web.Request) -> web.Response:
        """cryptography, which the encryption needs (a job: it can take a minute)."""
        from ..bootstrap import ensure

        async def work(job):
            why = (await asyncio.to_thread(ensure, ["backup"], "", True,
                                           lambda m: self.s.loop.call_soon_threadsafe(job.add, {"type": "note", "text": m})
                                           )).get("backup")
            if why:
                raise RuntimeError(why)
            return {"ready": True}
        job = self.s.new_job("install", "Installing what backups need", work)
        return _ok({"job": job.id}, 202)

    async def passphrase(self, request: web.Request) -> web.Response:
        """{passphrase} the first time (the answer has the recovery key: shown once); later {passphrase, old} or
        {passphrase, recovery_key} changes it (the places get the new keys.json with their next backup)."""
        d = await self.s.body(request)
        if BK.ready():
            return _ok({"error": BK.ready()}, 409)
        try:
            r = await asyncio.to_thread(BK.set_passphrase, str(d.get("passphrase") or ""), str(d.get("old") or ""),
                                        str(d.get("recovery_key") or ""))
        except BK.BackupError as e:
            return _ok({"error": str(e)}, 400)
        return _ok({**r, "status": await asyncio.to_thread(self._view)})

    async def add(self, request: web.Request) -> web.Response:
        """A place backups go: {name, target, contents: [...], schedule: {kind, hours, at, day}, keep: {last, daily,
        weekly, monthly}, verify_days}. It's checked first: the keys go there (refused when it holds another key's)."""
        d = await self.s.body(request)
        try:
            dest = BK.clean_destination(d, keep_id=False)
            if BK.local() is None:
                raise BK.BackupError("set a passphrase first")
            if any(x["target"].rstrip("/") == dest["target"].rstrip("/") for x in BK.destinations()):
                raise BK.BackupError(f"backups go to {dest['target']} already")
            have = BK.local()
            await asyncio.to_thread(BK._ensure_place, BK.Target(self.s.cfg, dest["target"]), have["doc"],
                                    have["key_id"], BK.machine())
        except BK.BackupError as e:
            return _ok({"error": str(e)}, 400)
        BK.save_destinations(BK.destinations() + [dest])
        return _ok({"place": dest, "status": await asyncio.to_thread(self._view)}, 201)

    async def change(self, request: web.Request) -> web.Response:
        d = await self.s.body(request)
        ds = BK.destinations()
        i = next((k for k, x in enumerate(ds) if x["id"] == request.match_info["id"]), None)
        if i is None:
            return _ok({"error": "no such backup place"}, 404)
        try:
            merged = {**ds[i], **{k: v for k, v in d.items() if k != "id"}}
            if isinstance(d.get("schedule"), dict):
                merged["schedule"] = {**ds[i]["schedule"], **d["schedule"]}
            if isinstance(d.get("keep"), dict):
                merged["keep"] = {**ds[i]["keep"], **d["keep"]}
            new = BK.clean_destination(merged)
            if new["target"] != ds[i]["target"]:
                raise BK.BackupError("where a place's backups go stays: add another place instead")
        except BK.BackupError as e:
            return _ok({"error": str(e)}, 400)
        ds[i] = new
        BK.save_destinations(ds)
        return _ok({"place": new, "status": await asyncio.to_thread(self._view)})

    async def forget(self, request: web.Request) -> web.Response:
        """Stop backing up there (what's there stays: delete it there yourself)."""
        ds = BK.destinations()
        left = [x for x in ds if x["id"] != request.match_info["id"]]
        if len(left) == len(ds):
            return _ok({"error": "no such backup place"}, 404)
        BK.save_destinations(left)
        return _ok(await asyncio.to_thread(self._view))

    def _dest(self, request: web.Request) -> Dict[str, Any]:
        try:
            return BK.destination(request.match_info["id"])
        except LookupError:
            raise web.HTTPNotFound(text='{"error": "no such backup place"}', content_type="application/json")

    async def now(self, request: web.Request) -> web.Response:
        dest = self._dest(request)
        runner = getattr(self.s, "backups", None)
        if runner is None:
            return _ok({"error": "backups are starting"}, 503)
        if runner.running:
            return _ok({"error": "a backup is under way already"}, 409)

        async def work(job):
            return await runner.now(dest, log=lambda m: job.add({"type": "note", "text": m}),
                                    progress=self._progress(job, "read"))
        job = self.s.new_job("backup", f"Backing up to {dest['name']}", work)
        return _ok({"job": job.id}, 202)

    async def check(self, request: web.Request) -> web.Response:
        """{full: true}: every piece fetched and opened (else 50 of them, and that each is there)."""
        dest = self._dest(request)
        d = await self.s.body(request) if request.can_read_body else {}
        runner = getattr(self.s, "backups", None)
        if runner is None:
            return _ok({"error": "backups are starting"}, 503)

        async def work(job):
            return await runner.check(dest, bool(d.get("full")))
        job = self.s.new_job("backup", f"Checking the backups at {dest['name']}", work)
        return _ok({"job": job.id}, 202)

    async def browse(self, request: web.Request) -> web.Response:
        """{target}: the computers with backups there. {target, machine, passphrase|recovery_key}: its backups,
        newest first, with what each holds (this computer's own open with the key kept here)."""
        d = await self.s.body(request)
        target = str(d.get("target") or "").strip()
        if not target:
            return _ok({"error": "where: a folder here or an rclone remote:path"}, 400)
        cfg = self.s.cfg
        try:
            if not d.get("machine"):
                return _ok({"machines": await asyncio.to_thread(BK.machines, cfg, target), "this": BK.machine()})

            def listing():
                keys = BK.open_place(cfg, target, str(d["machine"]), str(d.get("passphrase") or ""),
                                     str(d.get("recovery_key") or ""))
                out = []
                for i, name in enumerate(BK.snapshots(cfg, target, str(d["machine"]))):
                    row: Dict[str, Any] = {"name": name}
                    if i < 20:
                        m = BK.manifest(cfg, target, name, keys, str(d["machine"]))
                        row.update({k: m.get(k) for k in ("made", "host", "bytes", "counts", "contents", "pytts")})
                    out.append(row)
                return out
            return _ok({"backups": await asyncio.to_thread(listing)})
        except BK.BackupError as e:
            return _ok({"error": str(e)}, 400)

    async def restore(self, request: web.Request) -> web.Response:
        """{target, machine?, name?, what: [catalogue, settings, transcripts, recordings], to?, overwrite?,
        passphrase?, recovery_key?}: a job. Recordings and transcript files go back now; the catalogue and settings
        when the API restarts (POST /api/backups/apply)."""
        d = await self.s.body(request)
        target = str(d.get("target") or "").strip()
        what = [w for w in (d.get("what") or []) if w in BK.CONTENTS]
        if not target or not what:
            return _ok({"error": "target, and what to put back"}, 400)
        cfg = self.s.cfg
        folder = str(d.get("machine") or "") or BK.machine()
        try:
            keys = await asyncio.to_thread(BK.open_place, cfg, target, folder, str(d.get("passphrase") or ""),
                                           str(d.get("recovery_key") or ""))
        except BK.BackupError as e:
            return _ok({"error": str(e)}, 400)

        async def work(job):
            progress = self._progress(job, "put back")

            def note(m):
                self.s.loop.call_soon_threadsafe(job.add, {"type": "note", "text": m})
            return await asyncio.to_thread(BK.restore, cfg, target, keys, str(d.get("name") or ""), folder, what,
                                           str(d.get("to") or ""), bool(d.get("overwrite")), note, progress)
        job = self.s.new_job("restore", "Putting a backup back", work)
        return _ok({"job": job.id}, 202)

    async def apply(self, request: web.Request) -> web.Response:
        """The restored catalogue and settings in place: the API restarts (and puts them in place as it starts)."""
        if BK.pending() is None:
            return _ok({"error": "nothing restored is waiting"}, 409)
        system = getattr(self.s, "system", None)
        if system is not None:
            system.restart = True
        asyncio.get_running_loop().call_later(0.4, self.s._stop_asked)
        return _ok({"restarting": True}, 202)
