"""System in the API: the workers inside pytts (the folder watcher and its transcription run with each of the
run's lanes, the node service, the copies to the default store, the API and web app services), started,
stopped or restarted from the app; and the logs - read, filtered, followed, downloaded one by one or as one zip
with the versions and settings to send when asking for help. Errors in the browser are written to api.log."""

import asyncio
import os
import signal
import sys
import time
from pathlib import Path
from typing import Any, Dict, List, Optional, Tuple

from aiohttp import web

from .. import __version__
from .. import audio as A
from .. import logs as L
from .. import settings as S


def _ok(data: Any = None, status: int = 200) -> web.Response:
    from .server import ok
    return ok(data, status)


WORKERS = ("watcher", "run", "nodes", "copier", "sender", "ai", "search", "api", "ui")
# the settings each worker goes by (shown, and changed, in its details)
SETTINGS = {
    "watcher": ["watch_interval", "watch_settle", "watch_batch_files", "watch_only_known_voices", "watch_on_start",
                "watch_skip", "watch_args"],
    "run": ["workers", "cpu_workers", "translate_workers", "threads", "worker_memory_gb", "device", "model",
            "language", "diarize", "translate", "checkpoint_minutes"],
    "nodes": ["node_enabled", "node_name", "node_sync_seconds", "node_defer_minutes", "node_weight", "node_port",
              "node_inbox"],
    "sender": ["node_inbox"],
    "copier": ["archive_store", "archive_layout", "archive_outputs"],
    "ai": ["ai_concurrent", "ai_per_minute", "ai_retries", "ai_retry_forever", "ai_backoff_max", "ai_call_timeout",
           "ai_timeout"],
    "search": ["search_engine", "sonic_bin", "sonic_port"],
    "api": ["api_port", "log_level", "log_dir", "activity"],
    "ui": ["web_host", "web_port"],
}
STAGES = ("decode", "quality", "restore", "prepare", "classify", "speech_check", "vad", "whisper", "diarize",
          "voiceprints", "translate", "tags")
STARTED = time.time()


def _ai_view(s: Any) -> Dict[str, Any]:
    from ..llm import Client
    from ..llmgate import GATE
    out = GATE.view()
    try:
        c = Client.from_settings(s.cfg)
        out["provider"], out["model"], out["problem"] = c.provider, c.model, c.problem()
    except Exception as e:  # (an unknown provider: said, not raised)
        out["problem"] = str(e)
    return out


class SystemAPI:
    def __init__(self, server):
        self.s = server
        self.restart = False   # the API restarts once it has stopped (serve_api looks)
        self.client_errors = 0

    def register(self, r: web.UrlDispatcher) -> None:
        for method, path, fn in (
                ("GET", "/api/system", self.overview),
                ("GET", "/api/system/performance", self.performance),
                ("GET", "/api/catalogue/check", self.catalogue_check), ("POST", "/api/catalogue/repair", self.catalogue_repair),
                ("POST", "/api/watch/queue", self.queue), ("POST", "/api/watch/add", self.add),
                ("GET", "/api/failed", self.failed), ("POST", "/api/failed/retry", self.retry),
                ("GET", "/api/failed/{id}", self.failure),
                ("POST", "/api/tools/find", self.find_tools),
                ("POST", "/api/sql", self.sql), ("GET", "/api/sql/tables", self.sql_tables),
                ("POST", "/api/system/{worker}/{action}", self.act),
                ("GET", "/api/logs", self.logs),
                ("GET", "/api/logs/bundle", self.bundle),
                ("PUT", "/api/logs/level", self.level),
                ("POST", "/api/logs/client", self.client),
                ("GET", "/api/logs/runs/{name}", self.read_run),
                ("GET", "/api/logs/runs/{name}/download", self.download_run),
                ("GET", "/api/logs/{name}", self.read),
                ("GET", "/api/logs/{name}/download", self.download)):
            r.add_route(method, path, fn)

    # ------------------------------------------------------------------ read-only SQL (sql_console)
    def _sql_on(self) -> None:
        if not getattr(self.s.cfg, "sql_console", False):
            raise PermissionError("the SQL console is off (Settings > Archive > Read-only SQL on the System page)")

    async def sql(self, request: web.Request) -> web.Response:
        """{query}: one read-only statement over the catalogue; at most 1000 rows, 5 seconds."""
        from .. import sqlconsole as SQ
        self._sql_on()
        d = await self.s.body(request)
        out = await asyncio.to_thread(SQ.run, self.s.cfg.db, str(d.get("query") or ""))
        from .server import ok
        return ok(out)

    async def sql_tables(self, request: web.Request) -> web.Response:
        from .. import sqlconsole as SQ
        from .server import ok
        self._sql_on()
        return ok({"tables": await asyncio.to_thread(SQ.tables, self.s.cfg.db)})

    # ------------------------------------------------------------------ workers
    async def overview(self, request: web.Request) -> web.Response:
        s = self.s
        w = s.watcher
        st = w.status() if w is not None else None
        nodes = s.nodes.service
        copier = getattr(s, "copier", None)
        mem = None
        try:
            import psutil
            mem = round(psutil.Process().memory_info().rss / 1024 / 1024)
        except Exception:
            pass
        ui = None
        try:
            from .. import ports
            h = await asyncio.to_thread(ports.holder, int(s.cfg.web_port))
            if h:
                ui = {"pid": h["pid"], "role": h.get("pytts"), "port": int(s.cfg.web_port)}
        except Exception:
            pass
        run = None
        if st and st.get("running"):
            run = {**st["running"], "pid": w.proc.pid if w.proc is not None else None}
        return _ok({
            "api": {"pid": os.getpid(), "version": __version__, "started": STARTED, "memory_mb": mem,
                    "supervised": bool(os.environ.get("PYTTS_SUPERVISOR")), "port": int(s.cfg.api_port),
                    "python": sys.version.split()[0], "log": "api.log"},
            "ui": ui and {**ui, "can_restart": os.name != "nt" and ui.get("role") == "ui", "log": "ui.log"},
            "watcher": {"on": w is not None, "status": st and {k: v for k, v in st.items() if k != "recent"},
                        "log": "api.log"},
            "run": run,
            "runs": (w.run_logs[:15] if w is not None else []) or
                    [{"log": f["name"], "started": f["modified"], "size": f["size"]} for f in L.files(s.cfg, "runs")[:15]],
            "nodes": {"on": nodes is not None, "enabled": bool(s.cfg.node_enabled),
                      "listening": bool(nodes and nodes.server), "port": int(s.cfg.node_port),
                      "syncing": list((nodes.syncing if nodes else {}).keys()), "log": "api.log"},
            "sender": await self._sender(),
            "copier": {"on": bool(copier and copier.task and not copier.task.done()),
                       "store": (s.cfg.archive_store or "").strip(), "last": copier.last if copier else {},
                       "log": "api.log"},
            "logging": {"level": L.level_name(), "folder": str(L.folder(s.cfg)), "debug": L.DEBUG},
            "pause": s.pausing.status(),
            "ai": _ai_view(s),
            "search": await s.sonic.status() if getattr(s, "sonic", None) is not None else {"state": "off"},
            "tools": await asyncio.to_thread(A.tool_report),
            "queue": w.queue_view() if w is not None else [],
            "in_run": (w.running or {}).get("list", []) if w is not None else [],
            "settings": SETTINGS,
        })

    async def find_tools(self, request: web.Request) -> web.Response:
        """Look for ffmpeg again (after installing it): the login shell is asked afresh."""
        from .. import tools
        tools.forget()
        return _ok(await asyncio.to_thread(A.tool_report))

    async def queue(self, request: web.Request) -> web.Response:
        """The files waiting for the next run: {order: [file, ...]} puts these first (drag and drop), {top: file},
        {skip: [file, ...]} takes them out (not transcribed unless they change)."""
        w = self.s.watcher
        if w is None:
            raise ValueError("not watching")
        data = await self.s.body(request)
        skipped = 0
        if data.get("order"):
            w.reorder([str(x) for x in data["order"]])
        if data.get("top"):
            w.reorder([str(data["top"])])
        if data.get("skip"):
            skipped = w.skip([str(x) for x in data["skip"]])
        return _ok({"queue": w.queue_view(), "skipped": skipped})

    async def add(self, request: web.Request) -> web.Response:
        """{files: [path, ...]} - recordings (or folders of them) to transcribe next: first in the watcher's queue,
        the watcher started if it isn't running (paused: they wait for Resume)."""
        from pathlib import Path
        data = await self.s.body(request)
        raw = [str(x) for x in data.get("files") or [] if str(x).strip()]
        if not raw:
            raise ValueError("files: the recordings (or folders) to transcribe")
        wanted = {"." + e.lower().lstrip(".") for e in self.s.cfg.extensions}
        files, missing = [], []
        for x in raw:
            p = Path(x).expanduser()
            if p.is_dir():
                files += sorted(str(q) for q in p.rglob("*") if q.is_file() and q.suffix.lower() in wanted
                                and not any(part.startswith(".") for part in q.relative_to(p).parts))
            elif p.is_file():
                files.append(str(p))
            else:
                missing.append(x)
        if not files:
            raise ValueError("those files can't be found here" if missing else "no recordings in those folders")
        if self.s.watcher is None:
            self.s.start_watch()
        n = self.s.watcher.retry(files)
        L.log.info("added %d recording(s) to the queue (from %s)", n, data.get("by") or "the app")
        self.s.bus.publish({"type": "watch.queue", "added": n})
        return _ok({"added": n, "missing": missing, "paused": self.s.watcher.paused, "queue": self.s.watcher.queue_view()})

    # ------------------------------------------------------------------ failed recordings
    async def failed(self, request: web.Request) -> web.Response:
        """Recordings whose last run failed: why (the message), when, and the run log that tells it in full."""
        limit = max(1, min(1000, int(request.query.get("limit", 200))))
        rows = await self.s.store._all(
            "SELECT m.id, m.path, m.name, r.status, r.updated AS at, r.error IS NOT NULL AS has_trace FROM results r "
            "JOIN media m ON m.id = r.media_id WHERE r.kind = 'failed' ORDER BY r.updated DESC LIMIT ?", (limit,))
        total = (await self.s.store._one("SELECT COUNT(*) AS n FROM results WHERE kind = 'failed'"))["n"]
        w = self.s.watcher
        for r in rows:
            r["log"] = (w.file_logs.get(r["path"]) if w is not None else None)
            r["queued"] = bool(w is not None and (r["path"] in w.queue or r["path"] in w.in_run))
        return _ok({"failed": rows, "total": total})

    def _excerpt(self, path: str, log: Optional[str]) -> Tuple[Optional[str], List[str]]:
        """The lines of a run's log about this file (its error and traceback), from its run or the newest that has it."""
        folder = L.folder(self.s.cfg) / "runs"
        names = [log] if log else [f["name"] for f in L.files(self.s.cfg, "runs")[:60]]
        name = Path(path).name
        for n in names:
            p = folder / n
            try:
                lines = p.read_text(encoding="utf-8", errors="replace").splitlines()
            except OSError:
                continue
            hits = [i for i, ln in enumerate(lines) if name in ln]
            if not hits:
                continue
            keep: List[int] = []
            for i in hits:
                keep += range(max(0, i - 2), min(len(lines), i + 40))
            out, last = [], -2
            for i in sorted(set(keep)):
                if i != last + 1 and out:
                    out.append("…")
                out.append(lines[i])
                last = i
            return n, out[-400:]
        return None, []

    async def failure(self, request: web.Request) -> web.Response:
        mid = int(request.match_info["id"])
        r = await self.s.store._one("SELECT m.id, m.path, m.name, r.kind, r.status, r.error, r.updated AS at FROM media m "
                                    "JOIN results r ON r.media_id = m.id WHERE m.id = ?", (mid,))
        if not r:
            raise KeyError("no such recording")
        w = self.s.watcher
        log, lines = await asyncio.to_thread(self._excerpt, r["path"], w.file_logs.get(r["path"]) if w else None)
        return _ok({**r, "log": log, "excerpt": lines})

    async def retry(self, request: web.Request) -> web.Response:
        """Transcribe failed recordings again: {ids: [...]} or {all: true}. With the watcher on they go first in its
        queue; otherwise a run of their own starts (a job)."""
        d = await self.s.body(request)
        if d.get("all") or d.get("folder"):
            sql, args = ("SELECT m.id, m.path, m.remote FROM results r JOIN media m ON m.id = r.media_id "
                         "WHERE r.kind = 'failed'"), []
            if d.get("folder"):  # those under one watched folder (a remote one: by where they came from)
                folder = str(d["folder"])
                remote = ":" in folder and not Path(folder).is_dir()
                prefix = folder.rstrip("/") + "/" if remote else folder.rstrip("/\\") + os.sep
                sql += f" AND {'m.remote' if remote else 'm.path'} LIKE ? ESCAPE '\\'"
                args.append(prefix.replace("\\", "\\\\").replace("%", "\\%").replace("_", "\\_") + "%")
            rows = await self.s.store._all(sql, args)
        else:
            ids = [int(x) for x in d.get("ids") or []]
            if not ids:
                raise ValueError("which recordings? (ids, folder, or all)")
            rows = await self.s.store._all(f"SELECT id, path, remote FROM media WHERE id IN ({', '.join('?' * len(ids))})",
                                           ids)
        w = self.s.watcher
        paths = [r["path"] for r in rows if Path(r["path"]).is_file()]
        # on a remote and not here (any more): the watcher fetches it again
        far = [r["remote"] for r in rows if r.get("remote") and not Path(r["path"]).is_file()] if w is not None else []
        gone = len(rows) - len(paths) - len(far)
        if not paths and not far:
            raise ValueError("their files can't be reached from here" if rows else "nothing failed")
        L.log.info("retrying %d failed recording(s) (from the app)", len(paths) + len(far))
        if w is not None:
            n = w.retry(paths + far)
            return _ok({"queued": n, "via": "queue", "unreachable": gone, "paused": w.paused})
        from ..watch import Watcher

        async def work(job):
            run = Watcher(self.s.cfg, log=lambda m: job.add({"type": "log", "message": m}), on_event=job.add, use_db=False)
            self.s.transcribing.update({p: "running" for p in paths})
            try:
                code = await run.run_batch(paths)
            finally:
                for p in paths:
                    self.s.transcribing.pop(p, None)
            if code != 0:
                raise RuntimeError(f"the run ended with code {code} (its log: System > Logs > runs)")
            return {"files": len(paths)}
        job = self.s.new_job("transcribe", f"Transcribing {len(paths)} recording{'s' * (len(paths) != 1)} again", work)
        return _ok({"job": job.id, "via": "job", "unreachable": gone})

    async def catalogue_check(self, request: web.Request) -> web.Response:
        """?thorough=1: the catalogue file read through (quick_check, or integrity_check), each search index checked
        against what it indexes, whether its folder is a safe place for it, and the last time pytts mended it."""
        from .. import dbcare as DC
        if not self.s.cfg.db:
            raise LookupError("this pytts runs without a catalogue")
        thorough = request.query.get("thorough") in ("1", "true", "yes")
        loop = asyncio.get_running_loop()
        found = await loop.run_in_executor(None, DC.check, Path(self.s.cfg.db), thorough)
        side = await loop.run_in_executor(None, DC.check_side, Path(self.s.cfg.db))
        return _ok({**found, "side": side, "last_heal": DC.last_heal()})

    async def catalogue_repair(self, request: web.Request) -> web.Response:
        """Rebuild the search indexes from what they index (with pytts running; nothing is lost). A damaged file
        needs pytts stopped: `pytts db repair --salvage`."""
        from .. import dbcare as DC
        if not self.s.cfg.db:
            raise LookupError("this pytts runs without a catalogue")
        db = Path(self.s.cfg.db)

        async def work(job):
            loop = asyncio.get_running_loop()
            done = await loop.run_in_executor(None, DC.rebuild_indexes, db)
            after = await loop.run_in_executor(None, DC.check, db)
            return {"rebuilt": done, "after": after}
        job = self.s.new_job("catalogue", "Rebuilding the search indexes", work)
        return _ok({"job": job.id})

    async def performance(self, request: web.Request) -> web.Response:
        """For the charts: recordings done per day (files, hours of audio, hours of work), the last ones with how
        fast each went and the time in each stage, and the run's progress and vitals over time."""
        import json
        days = max(1, min(366, int(request.query.get("days", 30))))
        since = time.time() - days * 86400
        rows = await self.s.store._all(
            "SELECT r.updated AS at, r.kind, r.timings, m.duration, m.name FROM results r JOIN media m ON m.id = r.media_id "
            "WHERE r.updated >= ? AND r.kind IN ('ok', 'english', 'voices') ORDER BY r.updated", (since,))
        daily: Dict[str, Dict[str, Any]] = {}
        recent = []
        totals: Dict[str, float] = {}
        for r in rows:
            try:
                t = json.loads(r["timings"]) if r["timings"] else {}
            except ValueError:
                t = {}
            stages = {k: float(v) for k, v in (t or {}).items() if isinstance(v, (int, float)) and not k.startswith("whisper_")
                      and not k.endswith("_pieces")}
            work = sum(stages.values())
            day = time.strftime("%Y-%m-%d", time.localtime(r["at"]))
            d = daily.setdefault(day, {"day": day, "files": 0, "audio_h": 0.0, "work_h": 0.0})
            d["files"] += 1
            d["audio_h"] += (r["duration"] or 0) / 3600
            d["work_h"] += work / 3600
            if stages:
                recent.append({"name": r["name"], "at": r["at"], "audio_s": r["duration"], "work_s": round(work, 1),
                               "speed": round((r["duration"] or 0) / work, 2) if work else None, "stages": stages})
        for x in recent[-200:]:
            for k, v in x["stages"].items():
                totals[k] = totals.get(k, 0.0) + v
        order = {k: i for i, k in enumerate(STAGES)}
        stages = sorted(({"stage": k, "seconds": round(v, 1)} for k, v in totals.items()),
                        key=lambda x: order.get(x["stage"], 99))
        w = self.s.watcher
        series = (w.series or w.last_series) if w is not None else []
        # every day in the range, the quiet ones too
        out_days = []
        for i in range(days - 1, -1, -1):
            day = time.strftime("%Y-%m-%d", time.localtime(time.time() - i * 86400))
            d = daily.get(day, {"day": day, "files": 0, "audio_h": 0.0, "work_h": 0.0})
            out_days.append({**d, "audio_h": round(d["audio_h"], 2), "work_h": round(d["work_h"], 2)})
        return _ok({"daily": out_days, "recent": recent[-60:], "stages": stages, "series": series[-720:],
                    "live": bool(w and w.series)})

    async def _sender(self) -> Dict[str, Any]:
        snd = getattr(self.s, "sender", None)
        counts: Dict[str, int] = {}
        try:
            from .. import sends as SN
            await SN.ensure(self.s.store)
            for r in await self.s.store._all("SELECT status, COUNT(*) AS n FROM node_sends GROUP BY status"):
                counts[r["status"]] = r["n"]
        except Exception:
            pass
        return {"on": bool(snd and snd.task and not snd.task.done()), "current": snd.current if snd else None,
                "last": snd.last if snd else {}, "counts": counts, "log": "api.log"}

    async def act(self, request: web.Request) -> web.Response:
        worker, action = request.match_info["worker"], request.match_info["action"]
        if worker not in WORKERS:
            raise KeyError(f"no worker {worker}")
        s = self.s
        L.log.info("system: %s %s (from the app)", action, worker)
        if worker == "watcher":
            if action in ("pause", "resume", "drain"):
                if s.watcher is None:
                    raise ValueError("not watching")
                if action == "pause":
                    s.watcher.pause()
                elif action == "resume" and s.pausing.active:
                    await s.pausing.resume(by="from the app")  # one pause: resuming the watcher resumes the node
                elif action == "resume":
                    s.watcher.resume()
                else:
                    s.watcher.draining = True  # the run going finishes; then paused
                    s.watcher.poke()
            elif action in ("stop", "restart", "start", "now"):
                if action in ("stop", "restart"):
                    await s.stop_watch()
                if action != "stop":
                    s.start_watch()
                    s.watcher.poke()
            else:
                raise ValueError("the watcher can start, stop, restart, pause, resume, drain or look now")
        elif worker == "run":
            w = s.watcher
            if w is None or w.proc is None:
                raise ValueError("no run going")
            if action == "pause":
                if not w.suspend_run():
                    raise ValueError("this run can't be paused here")
            elif action == "resume":
                w.resume_run()
            elif action in ("stop", "drain"):     # the files on the GPU finish, the rest wait; no new run until Resume
                await w.drain_run(then_pause=True)
            elif action == "restart":             # the same, and a new run starts right away (new settings apply)
                await w.drain_run(then_pause=False)
            elif action == "kill":                # now; what it hadn't finished waits in the queue
                w.draining = True
                await w.kill_run()
            else:
                raise ValueError("a run can pause, resume, drain, restart, stop or be stopped now (kill)")
        elif worker == "nodes":
            if action == "now":
                svc = await s.nodes.ready()
                svc.poke()
            elif action in ("restart", "stop", "start"):
                if action != "start":
                    await s.nodes.stop()
                    s.nodes.service = None
                if action != "stop":
                    await s.nodes.start()
            else:
                raise ValueError("nodes can start, stop, restart or sync now")
        elif worker == "copier":
            from ..copies import Copier
            if action in ("restart", "stop") and getattr(s, "copier", None) is not None:
                await s.copier.stop()
            if action in ("restart", "start"):
                s.copier = Copier(s.cfg, log=s.note)
                s.copier.paused = s.pausing.active
            if action in ("restart", "start", "now"):
                if not (s.cfg.archive_store or "").strip():
                    raise ValueError("no default store set (Storage > Default store)")
                s.copier.poke()
        elif worker == "sender":
            from ..sends import Sender
            if action in ("restart", "stop") and getattr(s, "sender", None) is not None:
                await s.sender.stop()
            if action in ("restart", "start"):
                s.sender = Sender(s.cfg, s.nodes, log=s.note)
                s.sender.paused = s.pausing.active
                if s.watcher is not None:
                    s.watcher.on_send = s.sender.poke
            if action in ("restart", "start", "now"):
                s.sender.poke()
            elif action != "stop":
                raise ValueError("sending can start, stop, restart or go now")
        elif worker == "ai":
            from ..llmgate import GATE
            body = await request.json() if request.can_read_body else {}
            ticket = int(body["id"]) if body.get("id") is not None else None
            if action == "now":  # the waits to try again cut short
                return _ok({"tried": GATE.try_now(ticket)})
            if action == "cancel":
                if ticket is None or not GATE.cancel(ticket):
                    raise KeyError("no such call waiting")
            elif action == "pause":
                GATE.pause(True)
            elif action == "resume":
                GATE.pause(False)
            else:
                raise ValueError("AI calls can be tried now, cancelled while waiting, paused or resumed")
        elif worker == "search":
            if action == "install":
                return _ok({"job": s.install_sonic().id})
            from .. import sonic as SN
            if action in ("start", "restart"):
                if not SN.exe(s.cfg):
                    raise ValueError("Sonic isn't installed here: Install it first")
                await s.restart_sonic()
                s.sonic.start()
            elif action == "stop":
                await s.sonic.stop()
            elif action == "reindex":
                if s.sonic.state != "running":
                    raise ValueError("Sonic isn't running")
                await s.sonic.reindex()
            elif action == "now":
                s.sonic.poke()
            else:
                raise ValueError("the search engine can install, start, stop, restart, look now or index again")
        elif worker == "api":
            if action != "restart":
                raise ValueError("the API can restart")
            self.restart = True
            # as a first Ctrl-C: a signal while it's handled (pytts serve's, the desktop app's) doesn't cut the
            # cleanup short - that kept the catalogue open and the process, with the node port, alive
            asyncio.get_running_loop().call_later(0.4, s._stop_asked)
        elif worker == "ui":
            if action != "restart":
                raise ValueError("the web app can restart")
            if os.name == "nt":
                raise ValueError("on Windows, restart pytts serve itself")
            from .. import ports
            h = await asyncio.to_thread(ports.holder, int(s.cfg.web_port))
            if not h or h.get("pytts") != "ui":
                raise ValueError("the web app isn't running as its own service here (pytts ui)")
            os.kill(h["pid"], signal.SIGUSR2)
        return _ok({"ok": True, "worker": worker, "action": action})

    # ------------------------------------------------------------------ logs
    async def logs(self, request: web.Request) -> web.Response:
        cfg = self.s.cfg
        return _ok({"level": L.level_name(), "folder": str(L.folder(cfg)), "debug": L.DEBUG,
                    "files": L.files(cfg), "runs": L.files(cfg, "runs")[:50], "choices": list(L.LEVELS)})

    def _read(self, request: web.Request, sub: str) -> Dict[str, Any]:
        q = request.query
        return L.read(request.match_info["name"], int(q.get("lines", 500)), q.get("level", ""), q.get("q", ""),
                      self.s.cfg, sub)

    async def read(self, request: web.Request) -> web.Response:
        return _ok(await asyncio.to_thread(self._read, request, ""))

    async def read_run(self, request: web.Request) -> web.Response:
        return _ok(await asyncio.to_thread(self._read, request, "runs"))

    def _file(self, request: web.Request, sub: str) -> web.StreamResponse:
        p = L.path_of(request.match_info["name"], sub, self.s.cfg)
        if not p.is_file():
            raise KeyError("no such log")
        return web.FileResponse(p, headers={"Content-Type": "text/plain; charset=utf-8",
                                            "Content-Disposition": f'attachment; filename="{p.name}"'})

    async def download(self, request: web.Request) -> web.StreamResponse:
        return self._file(request, "")

    async def download_run(self, request: web.Request) -> web.StreamResponse:
        return self._file(request, "runs")

    async def bundle(self, request: web.Request) -> web.Response:
        cfg = self.s.cfg
        extra: Dict[str, Any] = {}
        try:
            ov = await self.overview(request)
            import json
            extra["workers"] = json.loads(ov.text)
        except Exception as e:
            extra["workers"] = f"{type(e).__name__}: {e}"
        data = await asyncio.to_thread(L.bundle, cfg, S.as_dict(cfg), extra)
        name = time.strftime("pytts-logs-%Y%m%d-%H%M.zip")
        return web.Response(body=data, headers={"Content-Type": "application/zip",
                                                "Content-Disposition": f'attachment; filename="{name}"'})

    async def level(self, request: web.Request) -> web.Response:
        data = await self.s.body(request)
        name = str(data.get("level", "")).strip().lower()
        if name not in L.LEVELS:
            raise ValueError(f"log level is one of {', '.join(L.LEVELS)}")
        if data.get("save", True):
            await asyncio.to_thread(S.set_config_values, {"log_level": name})
        import dataclasses
        self.s.cfg = dataclasses.replace(self.s.cfg, log_level=name)
        got = L.set_level(name)
        L.log.info("log level: %s (from the app)", got)
        return _ok({"level": got, "debug": L.DEBUG})

    async def client(self, request: web.Request) -> web.Response:
        """An error in the web app (the browser), into api.log; a few a minute at most."""
        self.client_errors += 1
        if self.client_errors > 200:
            return _ok({"ok": False})
        try:
            data = await request.json()
        except Exception:
            data = {}
        msg = str(data.get("message", ""))[:2000]
        if "ResizeObserver loop" in msg:  # a browser notice, harmless (older web apps sent it)
            return _ok({"ok": False})
        stack = str(data.get("stack", ""))[:6000]
        where = str(data.get("url", ""))[:300]
        L.log.warning("web app error at %s: %s%s", L.masked(where), msg, ("\n" + stack) if stack else "")
        return _ok({"ok": True})
