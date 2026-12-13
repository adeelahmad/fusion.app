"""pytts api: the JSON API, the event streams and the media (aiohttp). The web app is a separate service
(pytts ui, in pytts/webapp) that serves the React app and forwards /api and /media here; `pytts serve` runs both.

Private by default: it listens on 127.0.0.1 and every request needs the access token (kept in
~/.config/pytts/web.token): as a Bearer header, or the cookie POST /api/login sets. Requests must name this
machine as their Host (no DNS rebinding) and changes need the X-Pytts header (no cross-site forms). Media is
served by catalogue id only, never by path. Long work (AI workflows, archive questions, transcription runs)
runs as jobs whose events stream over server-sent events."""

import asyncio
import dataclasses
import json
import mimetypes
import os
import re
import secrets
import subprocess
import sys
import time
from pathlib import Path
from typing import Any, Dict, List, Optional, Tuple

from aiohttp import web

from .. import __version__
from .. import catalog as C
from .. import settings as S
from .. import text as T
from ..audio import ToolMissing

TOKEN_FILE = S.HOME / "web.token"
COOKIE = "pytts_token"


def peer_uri(cfg: Any, path: str) -> Optional[str]:
    """A recording kept on another node (node:<id>:<its path there>) as remote:path on the rclone remote that
    reaches that node's files (peer_remotes), or None."""
    if not path.startswith("node:") or path.count(":") < 2:
        return None
    _, node, there = path.split(":", 2)
    for p in getattr(cfg, "peer_remotes", None) or []:
        if p.get("remote") and str(p.get("node") or "")[:7] == node[:7]:
            return f"{p['remote']}:{there.lstrip('/')}"
    return None


from ..listening import DIRECT  # what the browser plays as it is
LOCAL_HOSTS = {"127.0.0.1", "localhost", "::1", "[::1]"}
SETTABLE = tuple(S.editable())  # every setting but the API key (that one goes to the secrets file)


def token(rotate: bool = False) -> str:
    if TOKEN_FILE.is_file() and not rotate:
        t = TOKEN_FILE.read_text().strip()
        if t:
            return t
    t = secrets.token_urlsafe(24)
    TOKEN_FILE.parent.mkdir(parents=True, exist_ok=True)
    fd = os.open(str(TOKEN_FILE), os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
    with os.fdopen(fd, "w") as f:
        f.write(t + "\n")
    return t


def _dumps(o: Any) -> str:
    return json.dumps(o, ensure_ascii=False, default=str)



def rust_owns() -> set:
    """What the Rust front door runs itself (PYTTS_RUST_OWNS, a comma list it sets when it starts this server):
    those parts aren't started here (ADR-019, the lift)."""
    return {w.strip() for w in os.environ.get("PYTTS_RUST_OWNS", "").split(",") if w.strip()}

def ok(data: Any = None, status: int = 200) -> web.Response:
    return web.json_response({"ok": True} if data is None else data, status=status, dumps=_dumps)


def fail(message: str, status: int = 400) -> web.Response:
    return web.json_response({"error": message}, status=status, dumps=_dumps)


# --------------------------------------------------------------------------- #
# jobs (AI work, transcription runs) and the event bus
# --------------------------------------------------------------------------- #
# background actions tried again by themselves when they fail for a passing reason (Server.retryable), and when
RETRY_KINDS = {"graph", "index", "repair", "listen", "profile", "copies", "snapshot", "storage", "workflow", "catalogue",
               "ai_fix"}
RETRY_WAITS = (60, 300, 1800)


class Job:
    def __init__(self, jid: str, kind: str, title: str):
        self.id, self.kind, self.title = jid, kind, title
        self.status, self.result, self.error = "running", None, ""
        self.retry: Optional[Dict[str, Any]] = None  # {attempt, of, at, error} while waiting to try again
        self.wake = asyncio.Event()                  # Try now: the wait ends
        self.factory = None                          # (a failed one can be run again: Try again)
        self.events: List[Dict[str, Any]] = []
        self.created, self.finished = time.time(), 0.0
        self.changed = asyncio.Event()
        self.task: Optional[asyncio.Task] = None

    def add(self, ev: Dict[str, Any]) -> None:
        if ev.get("type") == "text" and self.events and self.events[-1].get("type") == "text":
            self.events[-1] = {"type": "text", "text": self.events[-1]["text"] + ev["text"]}  # stream: one growing event
        elif ev.get("type") == "restart":  # an AI call tried again: what it had written so far goes
            while self.events and self.events[-1].get("type") == "text":
                self.events.pop()
            self.events.append(ev)
        else:
            self.events.append(ev)
        self.changed.set()

    def view(self, events: bool = True) -> Dict[str, Any]:
        out = {"id": self.id, "kind": self.kind, "title": self.title, "status": self.status, "error": self.error,
               "created": self.created, "finished": self.finished or None, "result": self.result, "retry": self.retry}
        if events:
            out["events"] = self.events
        return out


class Bus:
    def __init__(self):
        self.queues: List[asyncio.Queue] = []

    def publish(self, ev: Dict[str, Any]) -> None:
        for q in list(self.queues):
            if q.qsize() < 500:
                q.put_nowait(ev)

    def end(self) -> None:
        """Every event stream ends (pytts api stopping; the browsers reconnect to the next one)."""
        for q in list(self.queues):
            q.put_nowait(None)


# --------------------------------------------------------------------------- #
# the app
# --------------------------------------------------------------------------- #
class Server:
    def __init__(self, cfg: S.Settings, config_path: Optional[str] = None, watch: bool = False,
                 access_token: Optional[str] = None):
        self.cfg, self.config_path = cfg, config_path
        self.token = access_token or token()
        self.store = None
        self.jobs: Dict[str, Job] = {}
        self.bus = Bus()
        self.want_watch = watch
        self.watcher = None
        self.closing = False  # set first thing on shutdown: nothing new starts that would need the database
        self.transcribing: Dict[str, str] = {}  # recordings transcribed by a job of their own now (path -> state)
        self.background: set = set()  # follow-up tasks (after a watched run), finished or cancelled before the store closes
        self.watch_task: Optional[asyncio.Task] = None
        self.loop: Optional[asyncio.AbstractEventLoop] = None
        self.app = self.build()

    # ------------------------------------------------------------------ setup
    def build(self) -> web.Application:
        app = web.Application(middlewares=[self.guard], client_max_size=4 * 1024 * 1024)
        r = app.router
        r.add_get("/media/{id}", self.media)
        r.add_get("/api/files/{id}/clean", self.clean_voices)
        r.add_post("/api/login", self.login)
        r.add_post("/api/logout", self.logout)
        r.add_get("/api/info", self.info)
        r.add_route("*", "/api/ask", self.ask_elsewhere)
        r.add_route("*", "/api/ask/{tail:.*}", self.ask_elsewhere)
        r.add_get("/api/search", self.search)
        r.add_get("/api/search/suggest", self.suggest)
        r.add_get("/api/find", self.find)
        r.add_get("/api/sonic", self.sonic_status)
        r.add_post("/api/sonic/{action}", self.sonic_act)
        r.add_get("/api/files/{id}", self.file)
        r.add_patch("/api/files/{id}/segments/{idx}", self.edit)
        r.add_delete("/api/files/{id}/segments/{idx}", self.delete_line)
        r.add_post("/api/files/{id}/undo", self.undo)
        r.add_get("/api/files/{id}/export", self.export)
        r.add_post("/api/files/{id}/retranscribe", self.retranscribe)
        r.add_get("/api/dashboard", self.dashboard)
        r.add_get("/api/voices", self.voices)
        r.add_post("/api/voices/regroup", self.regroup)
        r.add_post("/api/voices/{name}/rename", self.rename_voice)
        r.add_get("/api/voices/{name}/merges", self.voice_merges)
        r.add_get("/api/merges", self.voice_merges)
        r.add_post("/api/merges/{id}/undo", self.unmerge)
        r.add_delete("/api/voices/{name}", self.delete_voice)
        r.add_get("/api/speakers", self.speakers)
        r.add_get("/api/speakers/{id}/similar", self.similar)
        r.add_post("/api/speakers/name", self.name_speakers)
        r.add_post("/api/speakers/unname", self.unname_speakers)
        r.add_get("/api/sample", self.sample)
        r.add_get("/api/ai/status", self.ai_status)
        r.add_get("/api/ai/workflows", self.ai_workflows)
        r.add_get("/api/ai/models", self.ai_models)
        r.add_post("/api/ai/test", self.ai_test)
        r.add_post("/api/ai/run", self.ai_run)
        r.add_post("/api/ai/chat", self.ai_chat)
        r.add_post("/api/ai/ask", self.ai_ask)
        r.add_get("/api/docs", self.docs)
        r.add_get("/api/docs/{id}", self.doc)
        r.add_delete("/api/docs/{id}", self.delete_doc)
        r.add_get("/api/docs/{id}/download", self.download_doc)
        r.add_get("/api/chats", self.chats)
        r.add_get("/api/chats/{id}", self.chat)
        r.add_get("/api/jobs", self.job_list)
        r.add_post("/api/jobs/{id}/retry", self.job_retry)
        r.add_get("/api/jobs/{id}", self.job)
        r.add_get("/api/jobs/{id}/events", self.job_events)
        r.add_post("/api/jobs/{id}/cancel", self.job_cancel)
        r.add_get("/api/settings", self.get_settings)
        r.add_post("/api/settings", self.post_settings)
        r.add_post("/api/settings/secret", self.post_secret)
        r.add_get("/api/watch", self.watch_status)
        r.add_post("/api/watch", self.watch_add)
        r.add_patch("/api/watch/{id}", self.watch_change)
        r.add_delete("/api/watch/{id}", self.watch_remove)
        r.add_post("/api/watch/scan", self.watch_scan)
        r.add_post("/api/watch/stop", self.watch_stop)
        r.add_post("/api/watch/{id}/send", self.watch_send)
        r.add_get("/api/watch/filters", self.watch_filters)
        r.add_post("/api/watch/filters/test", self.watch_filter_test)
        r.add_get("/api/watch/remote-folder", self.watch_remote_folder)
        r.add_post("/api/watch/retry", self.watch_retry)
        r.add_get("/api/events", self.events)
        from .archive_api import ArchiveAPI
        self.archive = ArchiveAPI(self)
        self.archive.register(r)
        from .meta_api import MetaAPI
        self.meta = MetaAPI(self)
        self.meta.register(r)
        from .library_api import LibraryAPI
        LibraryAPI(self).register(r)
        from .storage_api import StorageAPI
        self.storage = StorageAPI(self)
        self.storage.register(r)
        from .nodes_api import NodesAPI
        self.nodes = NodesAPI(self)
        self.nodes.register(r)
        from .system_api import SystemAPI
        self.system = SystemAPI(self)
        self.system.register(r)
        from .graph_api import GraphAPI
        self.graph = GraphAPI(self)
        self.graph.register(r)
        from .downloads_api import DownloadsAPI
        self.downloads = DownloadsAPI(self)
        self.downloads.register(r)
        from .notify_api import NotifyAPI
        NotifyAPI(self).register(r)
        from .backup_api import BackupAPI
        BackupAPI(self).register(r)
        from .dedup_api import DedupAPI
        DedupAPI(self).register(r)
        from ..pausing import Pausing
        from .pause_api import PauseAPI
        self.pausing = Pausing(self)
        PauseAPI(self).register(r)
        from ..llmgate import GATE
        GATE.configure(self.cfg)
        GATE.pause(self.pausing.active)
        app.on_startup.append(self.startup)
        app.on_shutdown.append(self.shutting_down)
        app.on_cleanup.append(self.cleanup)
        return app

    def _stop_asked(self) -> None:
        """Ctrl-C / SIGTERM, as pytts api runs it: the first stops gracefully; a second (pytts serve sends its
        own as the first is handled) must not cut the cleanup short - the catalogue would stay open and its
        thread hold the exit up; a third stops at once (SQLite keeps the catalogue whole either way)."""
        self.stops = getattr(self, "stops", 0) + 1
        if self.stops == 1:
            from aiohttp.web_runner import GracefulExit
            self._deadline()
            raise GracefulExit()
        if self.stops >= 3:
            os._exit(1)

    async def startup(self, app) -> None:
        from ..store import Store
        self.loop = asyncio.get_running_loop()
        if getattr(self, "own_signals", False):  # (replaces aiohttp's handlers, which a second signal cuts short)
            import signal as _signal
            for sig in (_signal.SIGINT, _signal.SIGTERM):
                try:
                    self.loop.add_signal_handler(sig, self._stop_asked)
                except (NotImplementedError, RuntimeError, ValueError):
                    pass
        from .. import logs as L
        L.loop_errors(self.loop)
        L.log.info("api %s starting (pid %d, port %s, log level %s)", __version__, os.getpid(), self.cfg.api_port,
                   L.level_name())
        if not self.cfg.db:
            raise SystemExit("pytts serve needs the catalogue (db is off)")
        try:  # a restored catalogue and settings go in place before the catalogue opens (the front door's, when it runs backups)
            from .. import backup as BK
            if "backup" not in rust_owns() and BK.pending() is not None:
                put = BK.apply_pending(self.cfg, log=lambda m: L.log.info("%s", m))
                if put and any(f.startswith("settings/") for f in put.get("files") or []):
                    from .. import settings as _S
                    self.cfg, _notes = _S.load({"db": self.cfg.db}, self.config_path)
        except Exception as e:  # (left waiting; the API starts with what's here)
            L.log.warning("restore: couldn't put the restored catalogue in place: %s: %s", type(e).__name__, e)
        self.store = await Store(self.cfg.db).open()
        if "notify" in rust_owns():  # the Rust front door's: what happens here goes to its inbox
            self.notifier = None
        else:
            try:
                from ..notify import Notifier
                self.notifier = Notifier(S.HOME, publish=self.bus.publish)
                self.spawn(self._notifications(), "notifications")
            except Exception as e:  # notifications mustn't keep the API from starting
                self.notifier = None
                self.note(f"notifications: {type(e).__name__}: {e}")
        self.spawn(self._keep_processing(), "keeping what's in progress")
        self.spawn(self._find_tools(), "looking for ffmpeg")
        try:
            await self.graph.start()
        except Exception as e:  # the graph mustn't keep the API from starting
            self.note(f"graph: {type(e).__name__}: {e}")
        self.start_sonic()
        from ..sends import Sender, pending
        self.sender = Sender(self.cfg, self.nodes, log=self.note)
        self.sender.paused = self.pausing.active  # (paused when pytts stopped: it starts paused)
        if self.want_watch or (getattr(self.cfg, "watch_on_start", True) and await self.has_folders()):
            self.start_watch()
        try:
            if await pending(self.store, 1):
                self.sender.poke()  # what was still to send when the API stopped
        except Exception as e:
            self.note(f"sending to nodes: {type(e).__name__}: {e}")
        from ..copies import Copier
        self.copier = Copier(self.cfg, log=self.note)
        self.copier.paused = self.pausing.active
        if (self.cfg.archive_store or "").strip():
            self.copier.poke()
        from ..offsite import Snapshotter
        self.snapshots = Snapshotter(self.cfg, log=self.note, engine=lambda: getattr(self, "sonic", None),
                                     paused=lambda: getattr(self, "pausing", None) is not None and self.pausing.active)
        self.snapshots.start()
        if "backup" in rust_owns():  # the Rust front door's: its own schedule, and its routes
            self.backups = None
        else:
            from ..backup import Backups
            self.backups = Backups(self.cfg, log=self.note, engine=lambda: getattr(self, "sonic", None),
                                   paused=lambda: getattr(self, "pausing", None) is not None and self.pausing.active,
                                   tell=self._tell)
            self.backups.start()
        try:
            await self.nodes.start()
        except Exception as e:  # a node problem mustn't keep the API from starting
            self.note(f"nodes: {type(e).__name__}: {e}")

    async def shutting_down(self, app) -> None:
        """Stopping, before aiohttp waits for the requests still open: the node port is let go at once (kept
        until the cleanup, a cleanup cut short kept it from the next pytts api), and the event streams end (the
        browsers reconnect to the next one) instead of holding the stop up for the whole shutdown_timeout."""
        self.closing = True
        self._deadline()
        service = getattr(getattr(self, "nodes", None), "service", None)
        if service is not None and service.server is not None:
            service.server.close()
        self.bus.end()

    def _deadline(self) -> None:
        """However the stop goes, it ends within STOP_DEADLINE seconds (a stuck one kept the node port from the
        next pytts api for good)."""
        if not getattr(self, "own_signals", False):  # (only the process pytts api runs: not an app in tests)
            return
        from .. import ports
        restart = bool(getattr(getattr(self, "system", None), "restart", False))
        ports.exit_within(STOP_DEADLINE, ports.RESTART if restart else 0, restart)

    async def cleanup(self, app) -> None:
        from .. import logs as L
        from .. import storage as ST
        self.closing = True

        async def step(what: str, fn) -> None:  # one that fails doesn't keep the others (the catalogue) open
            try:
                r = fn()
                if asyncio.iscoroutine(r):
                    await r
            except Exception as e:
                L.log.warning("api: stopping %s: %s: %s", what, type(e).__name__, e)

        await step("nodes", self.nodes.stop)  # first: its port is free for the next pytts api
        await step("streaming", ST.SERVED.stop)  # rclone serve processes started for streaming
        for name in ("sonic", "sender", "copier", "snapshots", "backups"):
            if getattr(self, name, None) is not None:
                await step(name, getattr(self, name).stop)
        await step("graph", self.graph.stop)
        if self.watcher is not None:
            await step("watcher", self.watcher.stop)
        if self.watch_task is not None:
            try:
                await asyncio.wait_for(self.watch_task, 120)
            except (asyncio.TimeoutError, asyncio.CancelledError, Exception):
                pass
        for j in self.jobs.values():
            if j.task and not j.task.done():
                j.task.cancel()
        # follow-ups the watcher's last events started, and the jobs just cancelled, are done with the
        # database before it closes ("Cannot operate on a closed database" otherwise)
        pending = [t for t in self.background if not t.done()]
        if pending:
            await asyncio.wait(pending, timeout=10)
            for t in pending:
                if not t.done():
                    t.cancel()
        busy = [j.task for j in self.jobs.values() if j.task and not j.task.done()] + [t for t in pending if not t.done()]
        if busy:
            await asyncio.wait(busy, timeout=5)
        if getattr(self, "notifier", None) is not None:
            await step("notifications", self.notifier.close)
        if self.store is not None:
            await self.store.close()

    # ------------------------------------------------------------------ Sonic (search engine)
    def start_sonic(self) -> None:
        """pytts's Sonic, as search_engine says: running (auto: when it's installed here; sonic: installed first if
        it isn't), or not."""
        from .. import sonic as SN
        if getattr(self, "sonic", None) is None:
            self.sonic = SN.Engine(self.cfg, self.store, note=self.note,
                                   paused=lambda: getattr(self, "pausing", None) is not None and self.pausing.active)
        engine = (getattr(self.cfg, "search_engine", "auto") or "auto").lower()
        if engine == "sqlite":
            return
        if SN.exe(self.cfg):
            self.sonic.start()
        elif engine == "sonic":
            self.install_sonic()

    def install_sonic(self) -> "Job":
        from .. import sonic as SN

        async def work(job):
            path = await asyncio.to_thread(SN.install, self.cfg, lambda m: job.add({"type": "note", "text": m}))
            self.sonic.cfg = self.cfg
            self.sonic.start()
            return {"path": path, "version": await asyncio.to_thread(SN.version_of, path)}
        for j in self.jobs.values():
            if j.kind == "sonic" and j.status == "running":
                return j
        return self.new_job("sonic", "Installing Sonic (the search engine)", work)

    async def restart_sonic(self) -> None:
        from .. import sonic as SN
        if getattr(self, "sonic", None) is not None:
            await self.sonic.stop()
        self.sonic = SN.Engine(self.cfg, self.store, note=self.note,
                               paused=lambda: getattr(self, "pausing", None) is not None and self.pausing.active)
        self.start_sonic()

    async def sonic_status(self, request: web.Request) -> web.Response:
        e = getattr(self, "sonic", None)
        if e is None:
            return ok({"state": "off"})
        return ok(await e.status())

    async def sonic_act(self, request: web.Request) -> web.Response:
        action = request.match_info["action"]
        from .. import sonic as SN
        if action == "install":
            return ok({"job": self.install_sonic().id})
        if action in ("start", "restart"):
            if not SN.exe(self.cfg):
                raise ValueError("Sonic isn't installed here: Install it first")
            if action == "restart" or self.sonic.task is None or self.sonic.task.done():
                await self.restart_sonic()
            self.sonic.start()
        elif action == "stop":
            await self.sonic.stop()
        elif action == "reindex":
            if self.sonic.state != "running":
                raise ValueError("Sonic isn't running")
            await self.sonic.reindex()
        else:
            raise ValueError("Sonic can install, start, stop, restart or reindex")
        return ok(await self.sonic.status())

    async def suggest(self, request: web.Request) -> web.Response:
        """Words in the transcripts that begin like the last word typed (Sonic), for the search box."""
        from .. import sonic as SN
        q = request.query.get("q", "")
        m = re.search(r"([^\W_][\w'’]*)$", q)
        e = SN.active()
        if not m or e is None or len(m.group(1)) < 2:
            return ok({"words": [], "engine": "sonic" if e is not None else "sqlite"})
        try:
            words = await e.suggest(m.group(1), int(request.query.get("limit", 8)))
        except Exception:
            words = []
        return ok({"words": words, "word": m.group(1), "engine": "sonic"})

    async def find(self, request: web.Request) -> web.Response:
        """Find anything by name, for the Cmd/Ctrl-K box: recordings (title or file name), people (voices), names in the
        graph, collections, and claims; a few of each."""
        from .. import graph as G
        q = request.query.get("q", "").strip()
        n = max(1, min(int(request.query.get("limit", 6)), 20))
        if len(q) < 2:
            return ok({"q": q, "recordings": [], "people": [], "graph": [], "collections": [], "claims": [], "pages": []})
        like = f"%{q}%"
        from ..audioclass import MUSIC
        recs = await self.store._all(  # music: on its own page
            "SELECT id, COALESCE(title, name) AS title, name, dated FROM media WHERE (title LIKE ? OR name LIKE ?) "
            f"AND id NOT IN {MUSIC} ORDER BY (title LIKE ?) DESC, dated DESC LIMIT ?", (like, like, f"{q}%", n))
        people = await self.store._all(
            "SELECT v.name, COALESCE(v.auto, 0) AS auto, (SELECT COUNT(DISTINCT media_id) FROM speakers s WHERE s.voice_id = v.id) "
            "AS files FROM voices v WHERE v.name LIKE ? ORDER BY (v.name LIKE ?) DESC, files DESC LIMIT ?", (like, f"{q}%", n))
        cols = await self.store._all("SELECT id, name FROM collections WHERE name LIKE ? ORDER BY name LIMIT ?", (like, n))
        try:
            graph = await G.search(self.store, q, n)
            claims = await self.store._all(
                "SELECT c.id, c.claim, c.media_id, c.t FROM kg_claims c WHERE c.claim LIKE ? OR c.quote LIKE ? LIMIT ?",
                (like, like, n))
        except Exception:  # no graph yet
            graph, claims = [], []
        from .. import pages as PG
        try:
            pages = await PG.search(self.store, q, n)
        except Exception:
            pages = []
        return ok({"q": q, "recordings": recs, "people": people, "collections": cols, "pages": pages,
                   "graph": [{**g, "node": f"v{g['voice_id']}" if g.get("voice_id") else f"e{g['id']}"} for g in graph],
                   "claims": claims})

    async def has_folders(self) -> bool:
        """Anything to watch: folders in the catalogue or the config, or recordings other nodes sent here."""
        if self.cfg.watch_dirs:
            return True
        if await self.store._one("SELECT 1 FROM watches WHERE enabled = 1 LIMIT 1"):
            return True
        from ..sends import inbox_folders
        return bool(inbox_folders(self.cfg))

    def node_event(self, ev: Dict[str, Any]) -> None:
        """From the node service: to the app; a recording another node sent here gets watched (transcribed)."""
        self.bus.publish(ev)
        if ev.get("type") == "node.received":
            self.start_watch()
            self.watcher.poke()

    async def _find_tools(self) -> None:
        """Where ffmpeg is, in the log (looking may ask the login shell: a few seconds, once, off the loop)."""
        from .. import audio as A
        from .. import logs as L
        ff = (await asyncio.to_thread(A.tool_report))["ffmpeg"]
        if ff["path"]:
            L.log.info("ffmpeg: %s (%s)", ff["path"], ff["how"])
        else:
            L.log.warning("%s", A.FFMPEG_MISSING)

    def note(self, message: str) -> None:
        """A line for the app's activity strip, and the log."""
        from .. import logs as L
        L.log.info("%s", message)
        self.bus.publish({"type": "log", "message": message})

    async def stop_watch(self, wait: float = 20.0) -> None:
        """Stop watching (a run going is asked to stop as Ctrl-C would, then stopped now, then killed)."""
        w, task = self.watcher, self.watch_task
        if w is None:
            return
        await w.stop()
        if task is not None:
            for step in ("again", "kill", None):
                try:
                    await asyncio.wait_for(asyncio.shield(task), wait)
                    break
                except asyncio.TimeoutError:
                    if step == "again":
                        await w.stop_run()   # a second Ctrl-C: stop now
                    elif step == "kill":
                        await w.kill_run()
                    else:
                        task.cancel()
                except (asyncio.CancelledError, Exception):
                    break
        self.watcher, self.watch_task = None, None
        self.bus.publish({"type": "watch.stopped"})

    def start_watch(self) -> None:
        from ..watch import Watcher
        if self.watcher is not None:
            return
        def on_event(ev: Dict[str, Any]) -> None:
            self.bus.publish(ev)
            if ev.get("type") == "watch.run":
                self.watch_started = time.time()
            elif ev.get("type") == "watch.done":
                self.spawn(self.after_watch_run(getattr(self, "watch_started", time.time() - 3600)), "after a watched run")
                if getattr(self, "copier", None) is not None and (self.cfg.archive_store or "").strip() \
                        and not self.closing:
                    self.copier.poke()  # what that run transcribed goes to the default store
        self.watcher = Watcher(self.cfg, log=self.note, on_event=on_event)
        if getattr(self, "sender", None) is not None:
            self.watcher.on_send = self.sender.poke
        if getattr(self, "pausing", None) is not None and self.pausing.active:
            self.watcher.paused = True  # this node's work is paused: no looks, no runs until Resume
        self.watch_task = asyncio.ensure_future(self.watcher.run_forever())

    def in_progress(self) -> Dict[str, str]:
        """Recordings queued or being transcribed now (path -> queued | running): the watcher's queue and run,
        and runs of their own (re-transcribing, trying failed ones again)."""
        out: Dict[str, str] = {}
        w = self.watcher
        if w is not None:
            for p in [*getattr(w, "queue", []), *(getattr(w, "front", None) or [])]:
                out[str(p)] = "queued"
            for p in list(getattr(w, "in_run", None) or ()):
                out[str(p)] = "running"
        out.update(self.transcribing)
        return out

    async def _keep_processing(self) -> None:
        """The processing table follows in_progress() (the Status facet's "in progress", and the status rule);
        it's emptied as pytts starts and stops."""
        from .. import logs as L
        db = self.store.db
        last: Dict[str, str] = {}
        try:
            await db.execute("DELETE FROM processing")
            await db.commit()
            while not self.closing:
                now = self.in_progress()
                if now != last:
                    try:
                        gone = [(p,) for p in last if p not in now]
                        new = [(p, st, time.time()) for p, st in now.items() if last.get(p) != st]
                        if gone:
                            await db.executemany("DELETE FROM processing WHERE path = ?", gone)
                        if new:
                            await db.executemany("INSERT INTO processing(path, state, since) VALUES (?, ?, ?) "
                                                 "ON CONFLICT(path) DO UPDATE SET state = excluded.state", new)
                        await db.commit()
                        last = now
                    except Exception as e:  # (a busy catalogue: next time)
                        L.log.debug("processing: %s", e)
                await asyncio.sleep(2)
        finally:
            try:
                await db.execute("DELETE FROM processing")
                await db.commit()
            except Exception:
                pass

    def spawn(self, coro, what: str) -> Optional[asyncio.Task]:
        """A follow-up task the server keeps track of: its failure is logged (never "Task exception was never
        retrieved"), and shutdown waits for it, or cancels it, before the database closes."""
        if self.closing:
            coro.close()
            return None
        task = asyncio.ensure_future(coro)
        self.background.add(task)

        def done(t: asyncio.Task) -> None:
            self.background.discard(t)
            if t.cancelled():
                return
            e = t.exception()
            if e is not None and not self.closing:
                from .. import logs as L
                L.log.warning("%s failed: %s: %s", what, type(e).__name__, e, exc_info=e)
        task.add_done_callback(done)
        return task

    async def after_watch_run(self, since: float) -> None:
        """Recordings a watched run just transcribed: garbled lines repaired (repair_garbled: auto) or offered (ask)."""
        if getattr(self, "sonic", None) is not None:
            self.sonic.poke()  # what the run transcribed, searchable by spelling soon
        mode = (self.cfg.repair_garbled or "ask").lower()
        if mode == "off" or self.closing or (getattr(self, "pausing", None) is not None and self.pausing.active):
            return
        from .. import repair as RP
        rows = await self.store._all("SELECT media_id FROM results WHERE updated >= ? AND kind IN ('ok', 'english')",
                                     (since - 5,))
        for r in rows:
            found = await RP.garbled(self.store, r["media_id"])
            if not found:
                continue
            if mode == "auto":
                self.meta.start_repair(r["media_id"], None, None, "Repairing garbled lines (auto)")
            else:
                self.bus.publish({"type": "repair.suggest", "media_id": r["media_id"], "lines": len(found)})

    # ------------------------------------------------------------------ security
    def authorised(self, request: web.Request) -> bool:
        given = request.cookies.get(COOKIE) or ""
        auth = request.headers.get("Authorization", "")
        if auth.startswith("Bearer "):
            given = auth[7:].strip()
        return bool(given) and secrets.compare_digest(given, self.token)

    @web.middleware
    async def guard(self, request: web.Request, handler):
        host = (request.host or "").rsplit(":", 1)[0] if not (request.host or "").startswith("[") else \
            (request.host or "").split("]")[0] + "]"
        if self.cfg.api_host in LOCAL_HOSTS and host not in LOCAL_HOSTS:
            return fail("pytts: this server only answers to localhost", 403)
        path = request.path
        if request.method not in ("GET", "HEAD") and request.headers.get("X-Pytts") != "1":
            return fail("missing X-Pytts header", 403)
        public = request.method in ("GET", "HEAD", "OPTIONS") and (path.startswith("/iiif/") or path.startswith("/public/"))
        if path != "/api/login" and not public and not self.authorised(request):
            return fail("not signed in: open the link pytts serve printed, or send the token", 401)
        from .. import logs as L
        t = time.monotonic()
        try:
            resp = await handler(request)
            if request.method not in ("GET", "HEAD", "OPTIONS") and getattr(self, "sonic", None) is not None:
                self.sonic.poke()  # (an edit may have changed what search finds: Sonic looks soon, if it did)
            if L.DEBUG and not path.startswith(("/api/events", "/api/jobs/")):
                L.log.debug("%s %s %s %.0f ms", request.method, L.masked(request.path_qs), getattr(resp, "status", ""),
                            (time.monotonic() - t) * 1000)
            return resp
        except web.HTTPException:
            raise
        except (KeyError, LookupError) as e:
            L.log.debug("%s %s 404: %s", request.method, request.path, e)
            return fail(str(e).strip("'\""), 404)
        except ToolMissing as e:  # not a bug: something to install (the message says what)
            L.log.warning("%s %s: %s", request.method, L.masked(request.path_qs), e)
            return fail(str(e), 503)
        except PermissionError as e:  # turned off in Settings (the message says where)
            return fail(str(e), 403)
        except ValueError as e:
            L.log.info("%s %s 400: %s", request.method, request.path, e)
            return fail(str(e), 400)
        except (ConnectionResetError, asyncio.CancelledError):
            raise
        except Exception as e:  # a bug, or the catalogue in a state it shouldn't be: the traceback is in api.log
            from ..store import busy_ms, is_busy, who_writes
            if is_busy(e):  # not a bug: another writer held the catalogue past pytts's wait
                who = who_writes(self.cfg.db)
                L.log.warning("%s %s: the catalogue was busy - %s held it for over %.0f s", request.method,
                              L.masked(request.path_qs), who, busy_ms() / 1000)
                return fail(f"The catalogue is busy: {who} held it for over {busy_ms() / 1000:.0f} s. Try again in "
                            "a moment (System > Logs > api.log says more).", 503)
            L.log.error("%s %s failed: %s: %s", request.method, L.masked(request.path_qs), type(e).__name__, e,
                        exc_info=True)
            from .. import dbcare as DC
            if DC.is_corrupt(e) and self.cfg.db:  # a damaged index (rebuilt by itself) or a damaged file
                DC.heal_soon(Path(self.cfg.db))
                return fail(DC.explain(Path(self.cfg.db)), 500)
            return fail(f"{type(e).__name__}: {e} (the details are in System > Logs > api.log)", 500)

    def set_cookie(self, resp: web.StreamResponse) -> None:
        resp.set_cookie(COOKIE, self.token, httponly=True, samesite="Strict", max_age=400 * 86400, path="/")

    async def login(self, request: web.Request) -> web.Response:
        """The web app signs in with the token (from the link pytts serve prints, or typed); a cookie keeps it."""
        try:
            given = str((await request.json()).get("token", "")).strip()
        except (ValueError, AttributeError):
            given = ""
        if not given or not secrets.compare_digest(given, self.token):
            await asyncio.sleep(0.5)  # no quick guessing
            return fail("that token isn't right", 401)
        resp = ok({"ok": True, "version": __version__})
        self.set_cookie(resp)
        return resp

    async def logout(self, request: web.Request) -> web.Response:
        resp = ok()
        resp.del_cookie(COOKIE, path="/")
        return resp

    # ------------------------------------------------------------------ helpers
    async def body(self, request: web.Request) -> Dict[str, Any]:
        try:
            data = await request.json()
        except (ValueError, json.JSONDecodeError):
            raise ValueError("expected a JSON body") from None
        if not isinstance(data, dict):
            raise ValueError("expected a JSON object")
        return data

    def retryable(self, kind: str, e: BaseException) -> bool:
        """A failed action that's worth trying again by itself: a background one (not a transcription - a watched
        folder's next look does those - nor a question, a chat or an install), failing for a reason that can pass
        (the network, a busy catalogue or AI, a timeout), not because something must be set or fixed first."""
        if kind not in RETRY_KINDS or not getattr(self.cfg, "retry_failed", True):
            return False
        from .. import dbcare as DC
        if isinstance(e, (ValueError, LookupError, PermissionError, NotImplementedError, ToolMissing)) or DC.is_corrupt(e):
            return False
        return True

    def new_job(self, kind: str, title: str, coro_factory) -> Job:
        jid = secrets.token_hex(6)
        job = Job(jid, kind, title)
        self.jobs[jid] = job
        if len(self.jobs) > 200:  # keep the newest
            for old in sorted(self.jobs.values(), key=lambda j: j.created)[:len(self.jobs) - 200]:
                if old.status != "running":
                    self.jobs.pop(old.id, None)

        from ..llmgate import CALLER, Caller
        caller = Caller(what=title, priority="interactive" if kind in ("chat", "ask") else
                        "background" if kind == "index" else "normal", note=self.threadsafe(job))

        async def run():
            CALLER.set(caller)  # (its AI calls: their turn, and the waits they hear about, are this job's)
            tries = 0
            try:
                while True:
                    try:
                        job.result = await coro_factory(job)
                        job.status = "done"
                        break
                    except asyncio.CancelledError:
                        raise
                    except Exception as e:  # shown to the person, not raised
                        why = f"{type(e).__name__}: {e}" if not isinstance(e, RuntimeError) else str(e)
                        if tries < len(RETRY_WAITS) and self.retryable(kind, e) and not self.closing:
                            # failed for now: tried again in 1, 5, then 30 minutes (still "running" meanwhile)
                            wait = RETRY_WAITS[tries]
                            tries += 1
                            job.retry = {"attempt": tries, "of": len(RETRY_WAITS), "at": time.time() + wait, "error": why}
                            job.add({"type": "retry", **job.retry})
                            from .. import logs as L
                            L.log.info("job %s (%s) failed, trying again in %d min (%d of %d): %s", job.id, kind,
                                       wait // 60, tries, len(RETRY_WAITS), why)
                            self.bus.publish({"type": "job", "job": job.view(events=False)})
                            job.wake.clear()
                            try:
                                await asyncio.wait_for(job.wake.wait(), wait)  # (Try now ends the wait)
                            except asyncio.TimeoutError:
                                pass
                            job.retry = None
                            job.add({"type": "retrying", "attempt": tries})
                            self.bus.publish({"type": "job", "job": job.view(events=False)})
                            continue
                        job.status, job.error = "failed", why + (f" (tried {tries + 1} times)" if tries else "")
                        from .. import dbcare as DC
                        if DC.is_corrupt(e) and self.cfg.db:
                            from .. import logs as L
                            L.log.error("job %s failed: %s", job.id, e, exc_info=True)
                            DC.heal_soon(Path(self.cfg.db))
                            job.error = DC.explain(Path(self.cfg.db))
                        break
            except asyncio.CancelledError:
                caller.cancelled.set()  # its AI calls still waiting stop waiting
                job.status, job.error, job.retry = "cancelled", "cancelled", None
            finally:
                job.finished = time.time()
                job.changed.set()
                self.bus.publish({"type": "job", "job": job.view(events=False)})
                notifier = getattr(self, "notifier", None)
                if job.status in ("done", "failed"):
                    try:
                        if notifier is not None:
                            notifier.job(kind, title, job.status, job.error)
                        elif "notify" in rust_owns():
                            from .. import notify as N
                            if kind in N.AI_JOBS:
                                N.post(S.HOME, "job", {"kind": kind, "title": title, "status": job.status,
                                                       "error": job.error or ""})
                    except Exception:  # (a notification isn't worth more than the work)
                        pass
        if kind in RETRY_KINDS:
            job.factory = coro_factory
        job.task = asyncio.ensure_future(run())
        self.bus.publish({"type": "job", "job": job.view(events=False)})
        return job

    def _tell(self, kind: str, title: str, body: str = "", link: str = "/system/backups") -> None:
        """A notification of the server's own (backups): as the settings say."""
        notifier = getattr(self, "notifier", None)
        try:
            if notifier is not None:
                notifier.add(kind, f"{kind}:{title}", lambda n, d: (title, body, link), {"names": [title]})
            elif "notify" in rust_owns():
                from .. import notify as N
                N.post(S.HOME, kind, {"title": title, "body": body, "link": link, "key": f"{kind}:{title}"})
        except Exception:  # (a notification isn't worth more than the work)
            pass

    async def _notifications(self) -> None:
        """What changed, as notifications: a look every 15 seconds (the first after a short wait)."""
        await asyncio.sleep(3)
        while not self.closing and self.notifier is not None:
            await self.notifier.look(self.store, self.cfg)
            await asyncio.sleep(15)

    def threadsafe(self, job: Job):
        loop = self.loop

        def emit(ev: Dict[str, Any]) -> None:
            loop.call_soon_threadsafe(job.add, ev)
        return emit

    # ------------------------------------------------------------------ catalogue
    async def ask_elsewhere(self, request: web.Request) -> web.Response:
        """Ask is the Rust front door's (ADR-016): this API alone has none, so it says how to get it."""
        from ..front_door import binary
        app = Path(__file__).resolve().parents[2] / "rust" / "app"
        if os.environ.get("PYTTS_FRONT_DOOR", "").strip() == "0":
            how = "PYTTS_FRONT_DOOR=0 keeps it off; start pytts without it"
        elif binary():
            how = "start pytts again (it starts the Rust server when it's built)"
        else:
            how = f"build it once (cd '{app}' && cargo build --release), then start pytts again"
        return ok({"error": f"Ask runs in pytts's Rust server, which isn't running: {how}"}, 503)

    async def info(self, request: web.Request) -> web.Response:
        from ..llm import Client
        problem = Client.from_settings(self.cfg).problem()
        # the desktop app's window signs every request with the token (its own proxy); a browser has the cookie
        desktop = request.headers.get("X-Pytts-Desktop") == "1" or (
            request.headers.get("Authorization", "").startswith("Bearer ") and not request.cookies.get(COOKIE))
        return ok({"version": __version__, "db": self.cfg.db, "ai": {"ready": not problem, "problem": problem,
                   "provider": self.cfg.ai_provider, "model": self.cfg.ai_model},
                   "watch": self.watcher is not None, "host": self.cfg.web_host, "desktop": desktop,
                   "cpus": os.cpu_count() or 1, "platform": sys.platform})

    async def search(self, request: web.Request) -> web.Response:
        params: Dict[str, Any] = {}
        for k in request.query.keys():
            params[k] = request.query.getall(k)
        q = C.Query.from_params(params)
        res = await C.search(self.store, q)
        if q.q and q.page == 1:
            from .. import activity as Act
            await Act.log(self.store, "search", detail={"q": q.q, "results": res["total"]}, enabled=self.cfg.activity)
        return ok(res)

    async def file(self, request: web.Request) -> web.Response:
        doc = await C.file_doc(self.store, int(request.match_info["id"]))
        if not doc:
            raise KeyError("no such file")
        doc["media"]["playable"] = doc["media"].get("ext") in DIRECT
        doc["media"]["exists"] = Path(doc["media"]["path"]).is_file() or bool(peer_uri(self.cfg, doc["media"]["path"]))
        return ok(doc)

    async def edit(self, request: web.Request) -> web.Response:
        data = await self.body(request)
        mid = int(request.match_info["id"])
        res = await C.edit_segment(self.store, mid, int(request.match_info["idx"]), data.get("text"), data.get("speaker"))
        if res["changed"]:
            await self.archive.log("edit", media_id=mid, detail={"line": int(request.match_info["idx"]),
                                                                 "fields": res["changed"]})
        return ok(res)

    async def delete_line(self, request: web.Request) -> web.Response:
        await C.delete_segment(self.store, int(request.match_info["id"]), int(request.match_info["idx"]))
        await self.archive.log("edit", media_id=int(request.match_info["id"]), detail={"deleted": True})
        return ok()

    async def undo(self, request: web.Request) -> web.Response:
        e = await C.undo_edit(self.store, int(request.match_info["id"]))
        return ok({"undone": e})

    async def export(self, request: web.Request) -> web.StreamResponse:
        from .. import export as X
        import tempfile
        mid = int(request.match_info["id"])
        fmt = request.query.get("format", "txt")
        if fmt == "iiif":
            raise web.HTTPFound(f"/api/files/{mid}/iiif?download=1")
        if fmt not in X.FORMATS:
            raise ValueError(f"format: {', '.join(X.FORMATS)}")
        tmp = Path(tempfile.mkdtemp(prefix="pytts_dl_"))
        try:
            name, path = await X.one(self.store, mid, fmt, tmp, self.cfg.pdf_font)
            data = path.read_bytes() if path.stat().st_size < 50_000_000 or tmp in path.parents else None
            await self.archive.log("download", media_id=mid, detail={"format": fmt})
            disp = {"Content-Disposition": f'attachment; filename="{_safe(Path(name).stem)}{Path(name).suffix}"'}
            if data is None:  # a big original: stream it from where it is
                return web.FileResponse(path, headers=disp)
            ctype = X.TYPES.get(fmt) or mimetypes.guess_type(name)[0] or "application/octet-stream"
            return web.Response(body=data, content_type=ctype, headers=disp)
        finally:
            import shutil
            shutil.rmtree(tmp, ignore_errors=True)

    async def media(self, request: web.Request) -> web.StreamResponse:
        """A recording to play: its listening copy when the original is heavy (a video, audio over 320 kbps) or
        one the browser can't play (listening.py), else the file; streamed from where it is when it isn't here.
        A heavy one without its copy yet plays as it is while the copy is made."""
        from .. import listening as LC
        mid = int(request.match_info["id"])
        row = await self.store._one("SELECT path, ext, mtime_ns, has_video, bit_rate, size, duration, remote "
                                    "FROM media WHERE id = ?", (mid,))
        if not row:
            raise KeyError("no such file")
        original = bool(request.query.get("original"))
        if request.query.get("clean") and not original:
            clean = LC.ready(mid, row["mtime_ns"], clean=True)
            if clean:  # the player's Clean noise (GET /api/files/{id}/clean makes it)
                return self.audio_file(clean)
        wanted = not original and LC.wanted(row)
        copy = LC.ready(mid, row["mtime_ns"]) if wanted else None
        if copy:
            return self.audio_file(copy)
        path = Path(row["path"])
        if not path.is_file():
            via = row["remote"] or peer_uri(self.cfg, row["path"])  # its remote, or another node's through one
            if not via:
                from ..copies import where
                via = await where(self.store, mid, self.cfg)  # its copy in the default store
            if not via:
                return fail("the recording isn't there any more (moved, or its volume isn't mounted)", 404)
            if wanted:
                from .. import storage as ST
                url = await asyncio.to_thread(ST.SERVED.url, self.cfg, via)
                if not LC.playable(row):
                    return self.audio_file(await LC.make(url, LC.path_for(mid, row["mtime_ns"])))
                LC.soon(mid, row["mtime_ns"], url, self.note)
            return await self.stream_remote(request, via)
        if request.query.get("transcode") or (wanted and not LC.playable(row)):
            return self.audio_file(await self.playable_copy(mid, path, row["mtime_ns"]))
        if wanted:
            LC.soon(mid, row["mtime_ns"], path, self.note)
        ctype = mimetypes.guess_type(str(path))[0] or "application/octet-stream"
        if path.suffix.lower() in (".m4a", ".m4b"):
            ctype = "audio/mp4"
        return web.FileResponse(path, chunk_size=256 * 1024, headers={"Content-Type": ctype, "Cache-Control": "private"})

    async def clean_voices(self, request: web.Request) -> web.Response:
        """The player's Clean noise: whether the recording's clean-voices copy (listening.CLEAN: noise down,
        whispers and far voices up) is ready; asking starts it (again=1: again after it failed)."""
        from .. import listening as LC
        mid = int(request.match_info["id"])
        row = await self.store._one("SELECT path, mtime_ns, remote FROM media WHERE id = ?", (mid,))
        if not row:
            raise KeyError("no such file")
        if LC.ready(mid, row["mtime_ns"], clean=True):
            return ok({"ready": True, "making": False, "error": None})
        if request.query.get("again"):
            LC.failed.pop(mid, None)
        if not LC.making(mid, clean=True) and mid not in LC.failed:
            src: Any = LC.ready(mid, row["mtime_ns"])  # the listening copy: lighter to read than a video
            if src is None and Path(row["path"]).is_file():
                src = Path(row["path"])
            if src is None:
                via = row["remote"] or peer_uri(self.cfg, row["path"])
                if not via:
                    from ..copies import where
                    via = await where(self.store, mid, self.cfg)
                if not via:
                    return ok({"ready": False, "making": False,
                               "error": "the recording isn't there any more (moved, or its volume isn't mounted)"})
                from .. import storage as ST
                src = await asyncio.to_thread(ST.SERVED.url, self.cfg, via)
            LC.soon(mid, row["mtime_ns"], src, self.note, clean=True)
        return ok({"ready": False, "making": LC.making(mid, clean=True), "error": LC.failed.get(mid)})

    def audio_file(self, path: Path) -> web.FileResponse:
        return web.FileResponse(path, chunk_size=256 * 1024, headers={"Content-Type": "audio/mp4",
                                                                       "Cache-Control": "private"})

    async def stream_remote(self, request: web.Request, uri: str) -> web.StreamResponse:
        """From rclone serve http (VFS cache: what was played stays near for vfs_cache_hours)."""
        from aiohttp import ClientSession
        from .. import storage as ST
        url = await asyncio.to_thread(ST.SERVED.url, self.cfg, uri)
        headers = {k: v for k, v in request.headers.items() if k.lower() in ("range", "if-range")}
        async with ClientSession() as session:
            async with session.get(url, headers=headers) as up:
                resp = web.StreamResponse(status=up.status)
                for k in ("Content-Type", "Content-Length", "Content-Range", "Accept-Ranges"):
                    if k in up.headers:
                        resp.headers[k] = up.headers[k]
                resp.headers["Cache-Control"] = "private"
                await resp.prepare(request)
                try:
                    async for chunk in up.content.iter_chunked(256 * 1024):
                        await resp.write(chunk)
                except ConnectionError:
                    pass
                return resp

    async def playable_copy(self, mid: int, path: Path, mtime_ns: Optional[int]) -> Path:
        """An AAC copy the browser can play (made once, kept in the cache: the listening copy)."""
        from .. import listening as LC
        return LC.ready(mid, mtime_ns) or await LC.make(path, LC.path_for(mid, mtime_ns))

    async def retranscribe(self, request: web.Request) -> web.Response:
        mid = int(request.match_info["id"])
        row = await self.store._one("SELECT path, name FROM media WHERE id = ?", (mid,))
        if not row:
            raise KeyError("no such file")
        data = await self.body(request) if request.can_read_body else {}
        from .. import prep as PR
        PR.clean(data.get("prep"))  # (what's wrong with them, said now)
        extra = (["--overwrite"] + (["--enhance", str(data["enhance"])] if data.get("enhance") else [])
                 + PR.flags(data.get("prep")))

        async def work(job: Job):
            from ..watch import Watcher
            import shlex
            cfg = dataclasses.replace(self.cfg, watch_args=f"{self.cfg.watch_args} {shlex.join(extra)}".strip())
            w = Watcher(cfg, log=lambda m: job.add({"type": "log", "message": m}), on_event=job.add, use_db=False)
            self.transcribing[row["path"]] = "running"
            try:
                code = await w.run_batch([row["path"]])
            finally:
                self.transcribing.pop(row["path"], None)
            if code not in (0,):
                raise RuntimeError(f"the run ended with code {code}")
            return {"file_id": mid}
        job = self.new_job("transcribe", f"Re-transcribe {row['name']}", work)
        return ok({"job": job.id})

    async def dashboard(self, request: web.Request) -> web.Response:
        return ok(await C.dashboard(self.store))

    # ------------------------------------------------------------------ voices
    async def voices(self, request: web.Request) -> web.Response:
        return ok(await C.voices_overview(self.store))

    async def regroup(self, request: web.Request) -> web.Response:
        res = await self.store.group_speakers(None, self.cfg.group_sim, regroup=True)
        return ok(res)

    async def rename_voice(self, request: web.Request) -> web.Response:
        data = await self.body(request)
        new = str(data.get("to", "")).strip()
        if not new:
            raise ValueError("a name is needed")
        self.store.last_merge = None
        res = await self.store.rename_voice(request.match_info["name"], new)
        await self.refresh_files(voice=new)
        return ok({"result": res, "merge": self.store.last_merge if res == "merged" else None})

    async def voice_merges(self, request: web.Request) -> web.Response:
        name = request.match_info.get("name")
        return ok(await self.store.merges(name, include_undone=request.query.get("all") == "1"))

    async def unmerge(self, request: web.Request) -> web.Response:
        data = await self.body(request)
        res = await self.store.unmerge(int(request.match_info["id"]), str(data.get("name") or "").strip() or None)
        await self.refresh_files(ids=res["media_ids"])
        await self.archive.log("name", detail={"unmerged": res["name"], "from": res["into"],
                                               "speakers": res["speakers"]})
        return ok(res)

    async def delete_voice(self, request: web.Request) -> web.Response:
        name = request.match_info["name"]
        files = [s["media_id"] for s in await C.speakers_list(self.store, voice=name)]
        n = await self.store.delete_voice(name)
        await self.refresh_files(ids=files)
        return ok({"speakers": n})

    async def speakers(self, request: web.Request) -> web.Response:
        q = request.query
        rows = await C.speakers_list(self.store, voice=q.get("voice") or None, unnamed=q.get("unnamed") == "1",
                                     media_id=int(q["file"]) if q.get("file") else None)
        if q.get("unnamed") == "1":
            sug = await C.suggestions(self.store)
            for r in rows:
                if r["id"] in sug:
                    r["suggestion"] = sug[r["id"]]
        return ok(rows)

    async def similar(self, request: web.Request) -> web.Response:
        return ok(await C.similar_speakers(self.store, int(request.match_info["id"])))

    async def name_speakers(self, request: web.Request) -> web.Response:
        data = await self.body(request)
        ids = [int(i) for i in data.get("ids") or []]
        name = str(data.get("name", "")).strip()
        if not ids or not name:
            raise ValueError("speaker ids and a name are needed")
        await self.store.name_speakers(name, ids)
        await self.refresh_files(speakers=ids)
        await self.archive.log("name", detail={"name": name, "speakers": len(ids)})
        return ok()

    async def unname_speakers(self, request: web.Request) -> web.Response:
        data = await self.body(request)
        ids = [int(i) for i in data.get("ids") or []]
        n = await self.store.unname_speakers(ids)
        await self.refresh_files(speakers=ids)
        return ok({"speakers": n})

    async def refresh_files(self, voice: Optional[str] = None, speakers: Optional[List[int]] = None,
                            ids: Optional[List[int]] = None) -> None:
        """Names changed: rewrite the dialog/json files of the recordings involved."""
        media = set(ids or [])
        if voice:
            media |= {s["media_id"] for s in await C.speakers_list(self.store, voice=voice)}
        for sid in speakers or []:
            sp = await self.store.speaker_by_id(sid)
            if sp:
                media.add(sp["media_id"])
        for mid in list(media)[:500]:
            await C.write_sidecars(self.store, mid)

    async def sample(self, request: web.Request) -> web.StreamResponse:
        from .. import listen
        q = request.query
        n = max(0, int(q.get("n", "0")))
        ref = q.get("speaker") or q.get("voice")
        if not ref:
            raise ValueError("speaker or voice")
        srcs = await listen.sources(self.store, ref)
        plan = listen.plan(srcs, 12.0)
        if not plan:
            raise LookupError("no speech stored for that")
        item = plan[n % len(plan)]
        sp = item["speaker"]
        key = f"{sp['id']}-{n % len(plan)}-{abs(hash(tuple(item['turns']))) % 10**8}"
        dest = S.CACHE_DIR / "web" / "samples" / f"{key}.wav"
        if not dest.is_file():
            dest.parent.mkdir(parents=True, exist_ok=True)
            await asyncio.to_thread(listen.make_sample, sp["path"], item["turns"], str(dest), 12.0, True)
        return web.FileResponse(dest, headers={"Content-Type": "audio/wav", "X-Sample-Of": str(len(plan)),
                                               "X-Sample-File": _safe(Path(sp["path"]).name),
                                               "X-Sample-Label": str(sp["label"]),
                                               "X-Sample-Start": str(item["turns"][0][0] if item["turns"] else 0),
                                               "X-Sample-Media": str(sp["media_id"])})

    # ------------------------------------------------------------------ AI
    def client(self):
        from ..llm import Client
        return Client.from_settings(self.cfg)

    async def ai_status(self, request: web.Request) -> web.Response:
        c = self.client()
        out = {"ready": not c.problem(), "problem": c.problem(), "describe": c.describe(), "provider": c.provider,
               "model": c.model, "thinking": c.effort() or "model default"}
        if request.query.get("server") and not c.problem():
            out["server_context"] = await asyncio.to_thread(c.server_context)
            out["context"] = c.context_tokens(self.cfg.ai_context_tokens)
        return ok(out)

    async def ai_workflows(self, request: web.Request) -> web.Response:
        from ..ai import workflows
        return ok([w.summary() for w in workflows().values()])

    async def ai_models(self, request: web.Request) -> web.Response:
        try:
            return ok({"models": await asyncio.to_thread(self.client().models)})
        except Exception as e:
            return fail(str(e), 502)

    async def ai_test(self, request: web.Request) -> web.Response:
        c = self.client()
        if c.problem():
            return fail(c.problem())
        try:
            t = time.time()
            from ..llmgate import CALLER, Caller
            CALLER.set(Caller(what="a test of the connection", priority="interactive", retries=0))  # an answer now
            r = await asyncio.to_thread(c.chat, [{"role": "user", "content": "Reply with the single word: ready"}],
                                        None, None, 20)
            seconds = round(time.time() - t, 2)
            return ok({"reply": r.content.strip()[:200], "model": r.model, "seconds": seconds,
                       "server_context": await asyncio.to_thread(c.server_context)})
        except Exception as e:
            return fail(str(e), 502)

    def need_ai(self):
        c = self.client()
        if c.problem():
            raise ValueError(f"AI isn't set up: {c.problem()} (Settings)")
        return c

    async def ai_run(self, request: web.Request) -> web.Response:
        from ..ai import Recording, Runner, get_workflow
        data = await self.body(request)
        client = self.need_ai()
        cid = data.get("collection_id")
        mid = int(data["file_id"]) if data.get("file_id") is not None else None
        if mid is None and cid is None:
            raise ValueError("file_id or collection_id")
        default = "collection_summary" if cid is not None else "summary"
        wf = get_workflow(str(data.get("workflow") or data.get("prompt") or default))
        save = data.get("save", True)

        async def work(job: Job):
            if cid is not None:
                from .. import collect as K
                col = await K.resolve(self.store, cid)
                rec = await Recording.collection(self.store, col, bool(data.get("use_summaries", True)))
                job.add({"type": "note", "text": f"{rec.extra['count']} recordings"
                                                 f"{', ' + str(rec.extra['summaries_used']) + ' by their summaries' if rec.extra['summaries_used'] else ''}"})
            else:
                col, rec = None, await Recording.load(self.store, mid)
            from ..llmgate import CALLER
            caller = CALLER.get()
            if caller is not None:  # (its AI calls, as the System page lists them)
                caller.what = f"{wf.title} - {rec.title}"
            runner = Runner(client, self.cfg, self.threadsafe(job))
            res = await asyncio.to_thread(runner.run, wf, rec)
            doc_id = None
            if save:
                doc_id = await C.save_doc(self.store, mid, "collection" if col else "workflow", f"{wf.title} - {rec.title}",
                                          res["content"], wf.name, data.get("prompt", ""), client.model,
                                          {"calls": res["calls"], "chunks": res["chunks"]}, collection_id=col)
            await self.archive.log("ai", media_id=mid, collection_id=col, detail={"workflow": wf.name})
            return {"content": res["content"], "doc_id": doc_id, "calls": res["calls"], "chunks": res["chunks"]}
        job = self.new_job("workflow", f"{wf.title}", work)
        return ok({"job": job.id})

    async def ai_chat(self, request: web.Request) -> web.Response:
        from ..ai import Recording, Runner, chat_answer
        data = await self.body(request)
        client = self.need_ai()
        mid = int(data["file_id"])
        question = str(data.get("message", "")).strip()
        if not question:
            raise ValueError("empty message")
        chat_id = data.get("chat_id")

        async def work(job: Job):
            nonlocal chat_id
            rec = await Recording.load(self.store, mid)
            if not chat_id:
                chat_id = await C.new_chat(self.store, mid, question)
            history = [{"role": m["role"], "content": m["content"]} for m in await C.chat_messages(self.store, chat_id)]
            await C.add_message(self.store, chat_id, "user", question)
            summary = await self.store._one("SELECT content FROM ai_docs WHERE media_id = ? AND workflow = 'summary' "
                                            "ORDER BY created DESC LIMIT 1", (mid,))
            runner = Runner(client, self.cfg, self.threadsafe(job))
            answer = await asyncio.to_thread(chat_answer, runner, rec, history, question,
                                             (summary or {}).get("content", ""))
            await C.add_message(self.store, chat_id, "assistant", answer, {"model": client.model})
            return {"chat_id": chat_id, "answer": answer}
        job = self.new_job("chat", question[:80], work)
        return ok({"job": job.id})

    async def ai_ask(self, request: web.Request) -> web.Response:
        from ..ai import Agent
        data = await self.body(request)
        client = self.need_ai()
        question = str(data.get("question", "")).strip()
        if not question:
            raise ValueError("empty question")
        deep = bool(data.get("deep"))
        max_calls = int(data.get("max_calls") or (self.cfg.ai_deep_tool_calls if deep else self.cfg.ai_tool_calls))
        want_report = bool(data.get("report"))
        chat_id = data.get("chat_id")
        col = data.get("collection_id")

        async def work(job: Job):
            nonlocal chat_id
            scope, scope_name, cid = None, "", None
            if col is not None:
                from .. import collect as K
                cid = await K.resolve(self.store, col)
                scope, scope_name = await K.member_ids(self.store, cid), (await K.get(self.store, cid))["name"]
            if not chat_id:
                chat_id = await C.new_chat(self.store, None, question, collection_id=cid)
            history = [{"role": m["role"], "content": m["content"]} for m in await C.chat_messages(self.store, chat_id)]
            await C.add_message(self.store, chat_id, "user", question, {"deep": deep})
            steps: List[Dict[str, Any]] = []

            def keep(ev: Dict[str, Any]) -> None:
                if ev.get("type") in ("tool", "result", "thinking", "note"):
                    steps.append({k: (v[:1500] if isinstance(v, str) else v) for k, v in ev.items()})
                job.add(ev)
            if data.get("rag") and cid is not None:
                res = await self.rag_answer(client, cid, scope_name, question, history, keep)
                await C.add_message(self.store, chat_id, "assistant", res["answer"],
                                    {"sources": res["sources"], "rag": True, "passages": res["passages"]})
                await self.archive.log("ask", detail={"q": question[:200], "rag": True})
                return {**res, "chat_id": chat_id}
            agent = Agent(self.store, client, self.cfg, keep, max_calls, deep, scope, scope_name)
            res = await agent.run(question, history)
            await C.add_message(self.store, chat_id, "assistant", res["answer"],
                                {"tool_calls": res["tool_calls"], "sources": res["sources"], "steps": steps[-80:],
                                 "deep": deep})
            await self.archive.log("ask", detail={"q": question[:200], "tool_calls": res["tool_calls"]})
            out = {**res, "chat_id": chat_id}
            if want_report:
                md = await agent.report(question, res)
                out["report_id"] = await C.save_doc(self.store, None, "report", _title(md, question), md, "",
                                                    question, client.model,
                                                    {"question": question, "tool_calls": res["tool_calls"],
                                                     "sources": res["sources"], "deep": deep})
                out["report"] = md
            return out
        job = self.new_job("ask", question[:80], work)
        return ok({"job": job.id})

    async def rag_answer(self, client, cid: int, name: str, question: str, history, emit) -> Dict[str, Any]:
        """Answer from the collection's index: the closest passages, then one call that cites them."""
        from .. import rag as G
        from ..ai import Runner, SYSTEM
        emit({"type": "tool", "name": "semantic_search", "args": {"query": question}})
        passages = await G.search(self.store, cid, self.cfg, question, k=int(self.cfg.rag_passages or 12))
        emit({"type": "result", "name": "semantic_search",
              "text": f"{len(passages)} passages from {len({p['media_id'] for p in passages})} recordings"})
        if not passages:
            return {"answer": "Nothing in this collection's index is close to that question.", "sources": [],
                    "passages": [], "tool_calls": 1}
        runner = Runner(client, self.cfg, self.threadsafe_emit(emit))
        answer = await asyncio.to_thread(runner.call, G.answer_messages(name, passages, history, question, SYSTEM),
                                         "answer", True)
        sources = [{"file_id": p["media_id"], "name": p.get("title") or p.get("name"), "t": p["t0"],
                    "text": p["text"][:300], "score": p["score"]} for p in passages]
        return {"answer": answer, "sources": sources, "passages": len(passages), "tool_calls": 1}

    def threadsafe_emit(self, emit):
        loop = asyncio.get_running_loop()
        return lambda ev: loop.call_soon_threadsafe(emit, ev)

    async def docs(self, request: web.Request) -> web.Response:
        q = request.query
        return ok(await C.docs(self.store, int(q["file"]) if q.get("file") else None, q.get("kind") or None,
                               collection_id=int(q["collection"]) if q.get("collection") else None,
                               voice=q.get("voice") or None))

    async def doc(self, request: web.Request) -> web.Response:
        d = await C.doc(self.store, int(request.match_info["id"]))
        if not d:
            raise KeyError("no such document")
        return ok(d)

    async def delete_doc(self, request: web.Request) -> web.Response:
        await C.delete_doc(self.store, int(request.match_info["id"]))
        return ok()

    async def download_doc(self, request: web.Request) -> web.Response:
        from ..ai import CITE
        d = await C.doc(self.store, int(request.match_info["id"]))
        if not d:
            raise KeyError("no such document")
        base = (f"{request.headers.get('X-Forwarded-Proto') or request.scheme}://"
                f"{request.headers.get('X-Forwarded-Host') or request.host}")

        def sub(m):
            t = m.group(2)
            secs = sum(int(p) * 60 ** i for i, p in enumerate(reversed(t.split(":")))) if t else None
            return f"[#{m.group(1)}{' @ ' + t if t else ''}]({base}/file/{m.group(1)}{f'?t={secs}' if secs is not None else ''})"
        md = CITE.sub(sub, d["content"] or "")
        return web.Response(text=md, content_type="text/markdown", charset="utf-8", headers={
            "Content-Disposition": f'attachment; filename="{_safe(d["title"] or "report")}.md"'})

    async def chats(self, request: web.Request) -> web.Response:
        q = request.query
        return ok(await C.chats(self.store, int(q["file"]) if q.get("file") else None,
                                collection_id=int(q["collection"]) if q.get("collection") else None))

    async def chat(self, request: web.Request) -> web.Response:
        cid = int(request.match_info["id"])
        head = await self.store._one("SELECT * FROM chats WHERE id = ?", (cid,))
        if not head:
            raise KeyError("no such chat")
        return ok({**head, "messages": await C.chat_messages(self.store, cid)})

    # ------------------------------------------------------------------ jobs
    async def job_list(self, request: web.Request) -> web.Response:
        return ok([{**j.view(events=False), "can_retry": j.factory is not None}
                   for j in sorted(self.jobs.values(), key=lambda j: -j.created)][:50])

    async def job_retry(self, request: web.Request) -> web.Response:
        """A job waiting to try again: now. A background one that failed: run again (a new job)."""
        j = self.jobs.get(request.match_info["id"])
        if not j:
            raise KeyError("no such job")
        if j.retry is not None:
            j.wake.set()
            return ok(j.view(events=False))
        if j.status != "failed" or j.factory is None:
            raise ValueError("only a failed background action can be tried again")
        again = self.new_job(j.kind, j.title, j.factory)
        return ok(again.view(events=False))

    async def job(self, request: web.Request) -> web.Response:
        j = self.jobs.get(request.match_info["id"])
        if not j:
            raise KeyError("no such job")
        return ok(j.view())

    async def job_cancel(self, request: web.Request) -> web.Response:
        j = self.jobs.get(request.match_info["id"])
        if j and j.task and not j.task.done():
            j.task.cancel()
        return ok()

    async def job_events(self, request: web.Request) -> web.StreamResponse:
        j = self.jobs.get(request.match_info["id"])
        if not j:
            raise KeyError("no such job")
        resp = web.StreamResponse(headers={"Content-Type": "text/event-stream", "Cache-Control": "no-cache",
                                           "X-Accel-Buffering": "no"})
        await resp.prepare(request)
        sent, last_text = 0, ""
        try:
            while True:
                j.changed.clear()
                while sent < len(j.events):
                    await resp.write(f"data: {_dumps(j.events[sent])}\n\n".encode())
                    if j.events[sent].get("type") == "text":
                        last_text = j.events[sent]["text"]
                    sent += 1
                if sent and j.events and j.events[-1].get("type") == "text" and j.events[-1]["text"] != last_text:
                    grown = j.events[-1]["text"]  # the last text event grew: send the new part
                    await resp.write(f"data: {_dumps({'type': 'text', 'text': grown[len(last_text):]})}\n\n".encode())
                    last_text = grown
                if j.status != "running":
                    await resp.write(f"data: {_dumps({'type': 'end', 'job': j.view(events=False)})}\n\n".encode())
                    break
                try:
                    await asyncio.wait_for(j.changed.wait(), 15)
                except asyncio.TimeoutError:
                    await resp.write(b": keep-alive\n\n")
        except (ConnectionError, asyncio.CancelledError):  # the browser went away
            pass
        return resp

    async def events(self, request: web.Request) -> web.StreamResponse:
        resp = web.StreamResponse(headers={"Content-Type": "text/event-stream", "Cache-Control": "no-cache"})
        await resp.prepare(request)
        q: asyncio.Queue = asyncio.Queue()
        self.bus.queues.append(q)
        try:
            await resp.write(f"data: {_dumps({'type': 'hello', 'version': __version__})}\n\n".encode())
            while True:
                try:
                    ev = await asyncio.wait_for(q.get(), 20)
                    if ev is None:  # stopping
                        break
                    await resp.write(f"data: {_dumps(ev)}\n\n".encode())
                except asyncio.TimeoutError:
                    await resp.write(b": keep-alive\n\n")
        except (ConnectionError, asyncio.CancelledError):  # the browser went away
            pass
        finally:
            if q in self.bus.queues:
                self.bus.queues.remove(q)
        return resp

    # ------------------------------------------------------------------ settings
    async def get_settings(self, request: web.Request) -> web.Response:
        """Every setting as it's set (auto stays auto), where it's set, what pytts made of it when that differs
        (auto -> mps), and the page's description of each (label, section, help, type, choices, limits)."""
        from ..llm import PRESETS, api_key
        raw, source = await asyncio.to_thread(S.raw_values, self.config_path)
        d = {k: raw[k] for k in SETTABLE}
        d["ai_api_key"] = "set" if self.cfg.ai_api_key else ""
        d["ai_key_from_env"] = bool(api_key(self.cfg.ai_provider)) and not self.cfg.ai_api_key
        now = {}
        for k in SETTABLE:
            v = getattr(self.cfg, k, None)
            if json.dumps(v, default=str, sort_keys=True) != json.dumps(raw[k], default=str, sort_keys=True):
                now[k] = v
        return ok({"settings": d, "now": now, "source": {k: v for k, v in source.items() if v != "default"},
                   "schema": S.describe(list(PRESETS)), "groups": S.GROUP_ORDER, "providers": list(PRESETS),
                   "config_file": str(S.CONFIG_FILE), "secrets_file": str(S.SECRETS_FILE)})

    async def post_settings(self, request: web.Request) -> web.Response:
        data = await self.body(request)
        values = {k: v for k, v in data.items() if k in SETTABLE}
        ignored = [k for k in data if k not in SETTABLE]
        if not values:
            raise ValueError(f"nothing to change{' (not settings: ' + ', '.join(ignored) + ')' if ignored else ''}")
        if values.get("ai_base_url"):
            from ..llm import normalize_url
            values["ai_base_url"] = normalize_url(str(values.get("ai_provider") or self.cfg.ai_provider),
                                                  str(values["ai_base_url"]))
        await asyncio.to_thread(S.check, values, self.config_path)  # nothing is written when it wouldn't load
        S.set_config_values(values)
        await self.reload()
        return ok({"saved": list(values), "ignored": ignored, "config_file": str(S.CONFIG_FILE),
                   "restart": [k for k in values if k in S.RESTART]})

    async def post_secret(self, request: web.Request) -> web.Response:
        data = await self.body(request)
        S.write_secret("ai_api_key", str(data.get("ai_api_key", "")).strip())
        await self.reload()
        return ok()

    async def reload(self) -> None:
        try:
            cfg, _ = S.load({"db": self.cfg.db}, self.config_path)
        except SystemExit as e:  # a config that doesn't load mustn't stop the server: say why, keep the old one
            raise ValueError(f"the settings don't load: {e}") from None
        before = self.cfg.log_level
        sonic_before = tuple(getattr(self.cfg, k, None) for k in ("search_engine", "sonic_bin", "sonic_port"))
        self.cfg = dataclasses.replace(cfg, api_host=self.cfg.api_host, api_port=self.cfg.api_port)
        from .. import logs as L
        if (self.cfg.log_level or "info") != (before or "info"):
            L.set_level(self.cfg.log_level or "info")
        else:
            L.apply(self.cfg)
        from ..llmgate import GATE
        GATE.configure(self.cfg)  # AI calls: the limits and retries as set now (waiting calls go by them too)
        if self.watcher is not None:
            self.watcher.cfg = cfg
        if getattr(self, "copier", None) is not None:
            self.copier.cfg = self.cfg
            if (self.cfg.archive_store or "").strip():
                self.copier.poke()
        if getattr(self, "snapshots", None) is not None:
            self.snapshots.cfg = self.cfg
        if getattr(self, "graph", None) is not None:
            self.graph.reload()
        if getattr(self, "sonic", None) is not None:
            if tuple(getattr(self.cfg, k, None) for k in ("search_engine", "sonic_bin", "sonic_port")) != sonic_before:
                await self.restart_sonic()  # search_engine sqlite: stopped; sonic / auto: (re)started
            else:
                self.sonic.cfg = self.cfg

    # ------------------------------------------------------------------ watch
    async def watch_status(self, request: web.Request) -> web.Response:
        from .. import nodes as N, sends as SN
        rows = await C.watches(self.store)
        cfg_dirs = [str(Path(d).expanduser().resolve()) for d in self.cfg.watch_dirs]
        st = self.watcher.status() if self.watcher else None
        try:
            sending = await SN.status(self.store)
        except Exception:
            sending = {}
        remote_view = (st or {}).get("remote") or {}
        from .. import storage as ST
        progress = await self._progress(rows)
        for r in rows:
            r["sending"] = sending.get(r.get("uid") or "") or sending.get(r["path"])
            r["seen"] = ((st or {}).get("folders") or {}).get(r["path"])
            r["kind"] = "remote" if ST.looks_remote(str(r["path"])) else "local"
            if r["path"] in remote_view:
                r["remote"] = remote_view[r["path"]]
            r["progress"] = progress.get(str(r["path"]))
            if r["progress"] is not None and isinstance(r["seen"], int) and r["seen"] >= 0:
                p = r["progress"]  # the rest of what the last look found: not done yet
                p["waiting"] = max(0, r["seen"] - p["done"] - p["failed"] - p["voices"] - p["other"])
        inbox = SN.inbox_folders(self.cfg)
        recent = list((st or {}).get("recent") or [])
        if len(recent) < 25:  # (the watcher keeps only what it did since it started)
            recent += await self._recent(rows + inbox, 25 - len(recent), {r.get("file") for r in recent})
        me, nodes = None, []
        if await N.has_peers(self.store):
            me = {"id": N.identity().id, "name": N.hello_info(self.cfg)["name"]}
            nodes = [{"id": p["id"], "name": p["name"] or p["id"][:7], "status": p.get("status"),
                      "last_seen": p.get("last_seen")} for p in await N.peers(self.store)]
        sender = getattr(self, "sender", None)
        return ok({"active": self.watcher is not None, "folders": rows, "config_folders": cfg_dirs,
                   "status": {**st, "recent": recent} if st else None, "recent": recent, "nodes": nodes, "me": me,
                   "inbox": inbox, "inbox_root": str(SN.inbox_root(self.cfg)),
                   "sending_now": sender.current if sender else None,
                   "skip": list(getattr(self.cfg, "watch_skip", []) or [])})

    async def _progress(self, folders: List[Dict[str, Any]]) -> Dict[str, Dict[str, int]]:
        """How far each folder is, from the catalogue: transcribed (or no speech in it), failed, voices indexed
        only, and the rest it set aside (left for another node, skipped). Worked out every 15 s at most."""
        now = time.time()
        keyed = tuple(sorted(str(f["path"]) for f in folders))
        cached = getattr(self, "_progress_cache", None)
        if cached and cached[0] == keyed and now - cached[1] < 15:
            return {k: dict(v) for k, v in cached[2].items()}

        def esc(x: str) -> str:
            return x.replace("\\", "\\\\").replace("%", "\\%").replace("_", "\\_")
        out: Dict[str, Dict[str, int]] = {}
        for p in keyed:
            remote = ":" in p and not Path(p).is_dir()
            prefix = p.rstrip("/") + "/" if remote else p.rstrip("/\\") + os.sep
            rows = await self.store._all(
                f"SELECT r.kind AS kind, COUNT(*) AS n FROM media m JOIN results r ON r.media_id = m.id "
                f"WHERE {'m.remote' if remote else 'm.path'} LIKE ? ESCAPE '\\' GROUP BY r.kind", (esc(prefix) + "%",))
            c = {r["kind"]: int(r["n"]) for r in rows}
            done, failed, voices = c.get("ok", 0) + c.get("no speech", 0), c.get("failed", 0), c.get("voices", 0)
            out[p] = {"done": done, "failed": failed, "voices": voices,
                      "other": sum(c.values()) - done - failed - voices, "waiting": 0}
        self._progress_cache = (keyed, now, out)
        return {k: dict(v) for k, v in out.items()}

    async def _recent(self, folders: List[Dict[str, Any]], n: int, skip: set) -> List[Dict[str, Any]]:
        """What was done lately with recordings in these folders, from the catalogue (and what was sent)."""
        def esc(x: str) -> str:
            return x.replace("\\", "\\\\").replace("%", "\\%").replace("_", "\\_")
        likes, args = [], []
        for f in folders:
            p = str(f["path"])
            if ":" in p and not Path(p).is_dir():
                likes.append("m.remote LIKE ? ESCAPE '\\'")
                args.append(esc(p.rstrip("/") + "/") + "%")
            else:
                likes.append("m.path LIKE ? ESCAPE '\\'")
                args.append(esc(p.rstrip("/\\") + os.sep) + "%")
        out: List[Dict[str, Any]] = []
        if likes:
            out = await self.store._all(
                "SELECT m.path AS file, r.kind, r.status, r.updated AS at FROM results r JOIN media m ON m.id = r.media_id "
                f"WHERE r.updated IS NOT NULL AND ({' OR '.join(likes)}) ORDER BY r.updated DESC LIMIT ?",
                [*args, n + len(skip)])
        try:
            from .. import sends as SN
            await SN.ensure(self.store)
            names = {p["id"]: p["name"] for p in await self.store._all("SELECT id, name FROM peers")}
            out += [{"file": r["path"], "kind": "sent" if r["status"] == "sent" else r["status"],
                     "status": (f"sent to {names.get(r['peer']) or r['peer'][:7]}" if r["status"] == "sent" else
                                f"{r['status']}: {r['error'] or ''}".strip(": ")), "at": r["at"]}
                    for r in await self.store._all("SELECT path, peer, status, error, at FROM node_sends WHERE at IS NOT NULL "
                                                   "ORDER BY at DESC LIMIT ?", (n,))]
        except Exception:
            pass
        out = [dict(r) for r in out if r["file"] not in skip]
        return sorted(out, key=lambda r: -(r.get("at") or 0))[:n]

    async def _watch_options(self, raw_path: str, opts: Dict[str, Any]) -> Tuple[Dict[str, Any], bool]:
        """A folder's options, checked (its filters, and the node ones): (options, whether the folder is on another
        node only)."""
        from .. import nodes as N
        from .. import watchfilter as WF
        opts = WF.clean_options({k: v for k, v in (opts or {}).items() if v is not None})
        if "prep" in opts:  # its before-transcribing options (none: the settings' own)
            from .. import prep as PR
            opts["prep"] = PR.clean(opts["prep"])
            if not opts["prep"]:
                opts.pop("prep")
        from .. import storage as ST
        on_remote = ST.looks_remote(raw_path)
        if on_remote and opts.get("send_to"):
            raise ValueError("a folder on a remote isn't sent: a node with room fetches each new recording itself (with "
                             "the same remote set up there); Send to is for folders on this computer")
        if not on_remote:
            for k in ("poll_minutes", "upload_outputs"):
                opts.pop(k, None)
        nodes = [str(x) for x in (opts.get("nodes") or []) if x]
        send_to = str(opts.get("send_to") or "")
        if not nodes:
            opts.pop("nodes", None)
        else:
            opts["nodes"] = nodes
        if not send_to:
            opts.pop("send_to", None)
        if not nodes and not send_to:
            return opts, False
        known = {p["id"]: p for p in await N.peers(self.store)}
        me = N.identity().id
        for x in nodes + ([send_to] if send_to else []):
            if x != me and x not in known:
                raise ValueError(f"no such node: {x}")
        elsewhere = bool(nodes) and me not in nodes
        if send_to and elsewhere:
            raise ValueError("a folder watched on another node can't send from here: send from that node, or "
                             "watch it here")
        return opts, elsewhere

    async def watch_add(self, request: web.Request) -> web.Response:
        data = await self.body(request)
        raw = str(data.get("path", "")).strip()
        opts, elsewhere = await self._watch_options(raw, data.get("options") or {})
        path = Path(raw).expanduser()
        note = ""
        if elsewhere:  # a folder on another node: it should be there
            if not (raw.startswith(("/", "~")) or (len(raw) > 2 and raw[1] == ":")):
                raise ValueError("give the folder's full path on that node (/Volumes/..., ~/Recordings, D:\\Calls)")
            try:
                svc = await self.nodes.ready()
                got = await svc.ask(opts["nodes"][0], {"t": "folder", "path": raw}, 15)
                if not got.get("exists"):
                    raise ValueError(f"that node has no folder {raw}")
            except ValueError:
                raise
            except Exception as e:  # offline: watched there once it's back
                note = f"not checked: {type(e).__name__}: {e}"
            wid = await C.add_watch(self.store, raw, opts, as_given=True)
        else:
            if not path.is_dir():
                from .. import storage as ST
                names = [r["name"] for r in await asyncio.to_thread(ST.remotes, self.cfg)] if ":" in raw else []
                if not ST.is_remote(raw, names):
                    raise ValueError(f"not a folder here, nor a remote's (remote:path): {raw}")
                test = await asyncio.to_thread(ST.test, self.cfg, raw)
                if not test["ok"]:
                    raise ValueError(f"{raw}: {test['error']}")
                path = raw  # type: ignore[assignment]
            wid = await C.add_watch(self.store, str(path), opts)
        if data.get("start", True):
            self.start_watch()
        if self.watcher:
            self.watcher.poke()
        return ok({"id": wid, "note": note})

    async def watch_change(self, request: web.Request) -> web.Response:
        data = await self.body(request)
        wid = int(request.match_info["id"])
        if "options" in data:
            w = await self.store._one("SELECT path FROM watches WHERE id = ?", (wid,))
            if not w:
                raise KeyError("no such folder")
            data["options"], _ = await self._watch_options(w["path"], data.get("options") or {})
        await C.set_watch(self.store, wid, **{k: v for k, v in data.items() if k in ("enabled", "options")})
        if self.watcher:
            self.watcher.poke()
        return ok()

    async def watch_send(self, request: web.Request) -> web.Response:
        """Send what's in a folder now to a node (its send_to, or the one given): copies, kept here too."""
        from .. import pipeline, sends as SN
        from ..replicate import _uid, ensure
        wid = int(request.match_info["id"])
        w = await self.store._one("SELECT * FROM watches WHERE id = ?", (wid,))
        if not w:
            raise KeyError("no such folder")
        try:
            data = await request.json()
        except Exception:
            data = {}
        opts = json.loads(w["options"]) if w.get("options") else {}
        to = str((data or {}).get("to") or opts.get("send_to") or "")
        if not to:
            raise ValueError("choose the node to send to first (Send to)")
        await self._watch_options(w["path"], {"send_to": to})
        if not Path(w["path"]).is_dir():
            raise ValueError(f"{w['path']} isn't a folder here")
        await ensure(self.store)
        uid = w.get("uid") or await _uid(self.store, "watches", wid)
        skip = list(getattr(self.cfg, "watch_skip", []) or [])
        cfg = dataclasses.replace(self.cfg, inputs=[w["path"]], ignore=list(self.cfg.ignore or []) +
                                  [os.path.expanduser(str(x)) for x in skip])
        files = await asyncio.to_thread(lambda: list(pipeline.discover(cfg)))
        items = []
        for p in files:
            try:
                st = p.stat()
            except OSError:
                continue
            items.append((str(p), to, uid, w["path"], (st.st_size, st.st_mtime_ns)))
        n = await SN.enqueue(self.store, items, again=bool((data or {}).get("again")))
        if n:
            self.sender.poke()
        self.note(f"{n} recording{'s' * (n != 1)} of {w['path']} queued to be sent ({len(files) - n} sent before)")
        return ok({"queued": n, "files": len(files)})

    async def watch_remove(self, request: web.Request) -> web.Response:
        wid = int(request.match_info["id"])
        w = await self.store._one("SELECT path FROM watches WHERE id = ?", (wid,))
        await C.remove_watch(self.store, wid)
        if self.watcher is not None and w:  # what it had queued from there isn't transcribed now
            root = str(w["path"])
            prefixes = (root if root.endswith((":", "/")) else root + "/", root.rstrip("/\\") + os.sep)
            self.watcher.queue = [p for p in self.watcher.queue if not p.startswith(prefixes)]
            self.watcher.front = [p for p in self.watcher.front if not p.startswith(prefixes)]
            self.watcher.waiting = [p for p in self.watcher.waiting if not p.startswith(prefixes)]
            self.watcher.remote_state.pop(root, None)
        return ok()

    async def watch_scan(self, request: web.Request) -> web.Response:
        """Look now (remote folders are listed again too)."""
        self.start_watch()
        self.watcher.list_now = True
        self.watcher.poke()
        return ok()

    async def watch_retry(self, request: web.Request) -> web.Response:
        """{files: [path or remote:path]}: taken again, first in the queue (a download that failed, a skipped file)."""
        data = await self.body(request)
        files = [str(x) for x in data.get("files") or [] if str(x).strip()]
        if not files:
            raise ValueError("files: which ones")
        self.start_watch()
        n = self.watcher.retry(files)
        self.watcher.poke()
        return ok({"queued": n, "paused": self.watcher.paused})

    async def watch_filters(self, request: web.Request) -> web.Response:
        """What every watched folder leaves out: the ready-made lists (and which are on), the global rules (the
        settings they come from: watch_ignore_presets, ignore, watch_skip, extensions, min_size, max_size,
        include_hidden; saved with POST /api/settings)."""
        from .. import watchfilter as WF
        keys = ("watch_ignore_presets", "ignore", "watch_skip", "extensions", "min_size", "max_size", "include_hidden",
                "remote_poll_minutes", "watch_settle", "watch_interval")
        return ok({"presets": [{"id": k, **v} for k, v in WF.PRESETS.items()],
                   "settings": {k: getattr(self.cfg, k) for k in keys},
                   "defaults": {k: S.default_of(k) for k in keys}})

    async def watch_filter_test(self, request: web.Request) -> web.Response:
        """{path, folder?: id, size?}: would a watched folder take it, and why not? path: under the folder (or the
        whole path: the folder it's in is found)."""
        from .. import watchfilter as WF
        from ..select import Ignore, parse_size
        data = await self.body(request)
        raw = str(data.get("path") or "").strip().replace("\\", "/")
        if not raw:
            raise ValueError("path: a file's path (in a watched folder, or under one)")
        if raw.startswith("~"):
            raw = os.path.expanduser(raw)
        size = data.get("size")
        size = parse_size(str(size)) if size not in (None, "") else None
        folders = await C.watches(self.store)
        f = None
        if data.get("folder"):
            f = next((x for x in folders if x["id"] == int(data["folder"])), None)
            if f is None:
                raise KeyError("no such folder")
        else:
            best = 0
            for x in folders:  # the deepest watched folder the path is in
                root = str(x["path"]).rstrip("/")
                if (raw == root or raw.startswith(root + "/") or raw.startswith(root + ":")) and len(root) > best:
                    f, best = x, len(root)
        rel = raw
        if f is not None:
            root = str(f["path"])
            base = root if root.endswith((":", "/")) else root + "/"
            rel = raw[len(base):] if raw.startswith(base) else raw
        rel = rel.lstrip("/")
        out = WF.explain(self.cfg, rel, size, (f or {}).get("options") or {})
        never = [os.path.expanduser(str(x)) for x in (getattr(self.cfg, "watch_skip", None) or [])]
        if out["taken"] and never and Ignore(never).match(rel, False, raw if raw.startswith("/") else ""):
            out.update(taken=False, reason="never", why="it's in a folder never looked in (Never look in)")
        out.update(folder=(f or {}).get("path"), relative=rel)
        return ok(out)

    async def watch_remote_folder(self, request: web.Request) -> web.Response:
        """?path=remote:folder - its folders, and how many recordings (and other files) are right in it, to pick a
        folder to watch."""
        from .. import storage as ST
        path = str(request.query.get("path") or "").strip()
        names = [r["name"] for r in await asyncio.to_thread(ST.remotes, self.cfg)]
        if not ST.is_remote(path, names):
            raise ValueError(f"not a remote set up here (remote:path): {path}")
        try:
            rows = await asyncio.to_thread(ST.browse, self.cfg, path)
        except ST.RcloneError as e:
            raise ValueError(str(e)) from None
        from .. import watchfilter as WF
        exts = {e.lower().lstrip(".") for e in self.cfg.extensions}
        files = [r for r in rows if not r["dir"]]
        media = [r for r in files if r["name"].rsplit(".", 1)[-1].lower() in exts and not r["name"].startswith("._")]
        rules = WF.FolderFilter.of(self.cfg)  # (a folder every watched folder leaves out, wherever it is)
        return ok({"path": path, "folders": [{"name": r["name"], "path": r["path"], "left_out": rules.dir_skipped(r["name"])}
                                             for r in rows if r["dir"]],
                   "recordings": len(media), "other": len(files) - len(media),
                   "examples": [r["name"] for r in media[:5]]})

    async def watch_stop(self, request: web.Request) -> web.Response:
        """Stop this run: the files on the GPU finish, the rest go back to the queue, and no new run starts until
        Resume (System, or Watched folders)."""
        if self.watcher:
            await self.watcher.drain_run()
        return ok()


def _safe(name: str) -> str:
    return "".join(c if c.isalnum() or c in " ._-()" else "_" for c in name)[:120] or "file"


def _title(md: str, fallback: str) -> str:
    for line in md.splitlines():
        if line.startswith("# "):
            return line[2:].strip()[:200]
    return fallback[:200]


def serve_api(cfg: S.Settings, config_path: Optional[str] = None, host: str = "", port: int = 0, watch: bool = False,
              rotate_token: bool = False, quiet: bool = False) -> None:
    """Run the API service (pytts api) until stopped."""
    host = host or cfg.api_host
    port = port or cfg.api_port
    cfg = dataclasses.replace(cfg, api_host=host, api_port=port)
    if config_path:
        os.environ["PYTTS_CONFIG"] = str(Path(config_path).expanduser().resolve())  # the runs it starts use it too
    srv = Server(cfg, config_path, watch, token(rotate_token))
    srv.own_signals = True
    if not quiet:
        print(f"pytts api {__version__}: http://{host}:{port}/api (token in {TOKEN_FILE})"
              + ("; watching folders" if watch else ""), flush=True)
    if cfg.db:
        from .. import dbcare as DC
        risky = DC.risky_place(Path(cfg.db))
        if risky:
            from .. import logs as L
            L.log.warning("catalogue: %s", risky)
            if not quiet:
                print(f"pytts: warning: {risky}", flush=True)
    from aiohttp.web_runner import GracefulExit
    from .. import ports
    ports.leave_with_parent()
    where, made = socket_path(cfg), False
    try:
        if where and os.name == "nt":
            asyncio.run(_serve_with_pipe(srv.app, host, port, where, quiet))
        else:
            socks = [_unix_socket(where)] if where else []
            made = bool(socks)
            if socks and not quiet:
                print(f"pytts api: also on the file socket {where}", flush=True)
            web.run_app(srv.app, host=host, port=port, print=None, handle_signals=True, shutdown_timeout=30,
                        access_log=None, sock=socks or None)
    except SocketInUse as e:
        print(f"pytts api: {e}", file=sys.stderr, flush=True)
        raise SystemExit(ports.IN_USE) from None
    except OSError as e:
        if not ports.in_use(e):
            raise
        print(f"pytts api: port {port} on {host} is taken (pytts api --port N for another)", file=sys.stderr, flush=True)
        raise SystemExit(ports.IN_USE) from None
    except GracefulExit:  # a stop while the last one was handled: what's left of the cleanup is below
        pass
    finally:
        if made:
            try:
                Path(where).unlink()
            except OSError:
                pass
    restart = bool(getattr(srv.system, "restart", False))
    if getattr(srv.store, "db", None) is not None:
        _leave_now(restart)
    if restart:  # System > API > Restart
        ports.restart_self("api")


STOP_DEADLINE = 45  # seconds a stop may take before the process leaves anyway


def _leave_now(restart: bool) -> None:
    """The cleanup was cut short and the catalogue is still open: its thread would hold the exit up for good
    (and with it the node port, so the next pytts api can't listen). Leave at once: SQLite keeps the catalogue
    whole, as after a third Ctrl-C."""
    import logging
    from .. import logs as L
    from .. import ports
    L.log.warning("api: stopped before its cleanup was done; leaving now")
    logging.shutdown()
    sys.stdout.flush()
    sys.stderr.flush()
    if restart and not os.environ.get("PYTTS_SUPERVISOR"):
        os.execv(sys.executable, [sys.executable, "-m", "pytts", *sys.argv[1:]])
    os._exit(ports.RESTART if restart else 0)


def socket_path(cfg: Any) -> str:
    """The API's file socket (api_socket): auto = api.sock beside the catalogue (Windows: a named pipe of this user);
    empty = none."""
    raw = str(getattr(cfg, "api_socket", "") or "").strip()
    if not raw or raw.lower() in ("off", "no", "false", "0"):
        return ""
    if raw.lower() == "auto":
        if os.name == "nt":
            return r"\\.\pipe\pytts-api-" + "".join(c for c in (os.environ.get("USERNAME") or "me") if c.isalnum())
        db = getattr(cfg, "db", "") or ""
        base = Path(db).expanduser().parent if db else Path(os.environ.get("PYTTS_HOME", "~/.config/pytts")).expanduser()
        return str(base / "api.sock")
    return raw if raw.startswith("\\\\") else str(Path(raw).expanduser())


def socket_url(cfg: Any) -> str:
    """How the web app reaches the API through it: unix:/path, or pipe: and a named pipe ('' without one)."""
    where = socket_path(cfg)
    return "" if not where else (f"pipe:{where}" if os.name == "nt" else f"unix:{where}")


class SocketInUse(OSError):
    """The file socket is another live API's (or isn't a socket at all): left alone."""


def _unix_socket(path: str):
    """A listening file socket only this user can use (a stale one from a crash is replaced; one in use isn't)."""
    import socket as _socket
    import stat as _stat
    p = Path(path)
    p.parent.mkdir(parents=True, exist_ok=True)
    if p.exists() or p.is_symlink():
        if not _stat.S_ISSOCK(p.lstat().st_mode):
            raise SocketInUse(f"{p} is there and isn't a socket: set api_socket to another path")
        probe = _socket.socket(_socket.AF_UNIX, _socket.SOCK_STREAM)
        try:
            probe.connect(str(p))
        except (ConnectionRefusedError, FileNotFoundError):
            p.unlink(missing_ok=True)  # left by an API that was killed: nobody answers on it
        else:
            raise SocketInUse(f"the file socket {p} is in use (another pytts api is running?)")
        finally:
            probe.close()
    sock = _socket.socket(_socket.AF_UNIX, _socket.SOCK_STREAM)
    old = os.umask(0o177)
    try:
        sock.bind(str(p))
    finally:
        os.umask(old)
    os.chmod(p, 0o600)
    sock.listen(128)
    sock.setblocking(False)
    return sock


async def _serve_with_pipe(app, host: str, port: int, pipe: str, quiet: bool) -> None:
    """Windows: the port and a named pipe (what run_app can't do), until Ctrl-C or a stop."""
    import signal as _signal
    runner = web.AppRunner(app, access_log=None, handle_signals=False)
    await runner.setup()
    await web.TCPSite(runner, host, port, shutdown_timeout=30).start()
    try:
        await web.NamedPipeSite(runner, pipe).start()
        if not quiet:
            print(f"pytts api: also on the named pipe {pipe}", flush=True)
    except Exception as e:  # (a ProactorEventLoop is needed: the default on Windows)
        print(f"pytts api: no named pipe ({type(e).__name__}: {e}); the port still works", file=sys.stderr, flush=True)
    stop = asyncio.Event()
    loop = asyncio.get_running_loop()
    for sig in (_signal.SIGINT, getattr(_signal, "SIGBREAK", None), _signal.SIGTERM):
        if sig is not None:
            _signal.signal(sig, lambda *_: loop.call_soon_threadsafe(stop.set))
    from aiohttp.web_runner import GracefulExit
    try:
        await stop.wait()
    except GracefulExit:
        pass
    await runner.cleanup()
