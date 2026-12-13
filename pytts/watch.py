"""Watched folders: new recordings are transcribed on their own.

Folders are polled (file-system events don't reach SMB / NFS shares, which is where recordings often
land). A file is taken once it has stayed unchanged for `watch_settle` seconds (still being copied or
recorded otherwise). Ready files go to an ordinary pytts run in a child process (`pytts --json
--files-from LIST`), one run at a time, so the watcher outlives anything a run does; files done before
are skipped by the run itself. Stopping sends the run a Ctrl-C: long files keep their saved pieces.

A folder can be set to transcribe only recordings where a named voice speaks (option only_known_voices,
default watch_only_known_voices): the others are catalogued with their voices indexed, and are taken again
by themselves once one of their voices gets a name.

With nodes: a folder can be watched on one node only (option nodes: [node id]), and its recordings can be
sent to another node to be transcribed there (option send_to: node id; copied over the nodes' encrypted link,
checked, and kept here too). Recordings sent here land in the inbox (node_inbox), watched by itself.

The watcher keeps looking while a run goes (new files queue for the next run). A folder inside another is
looked at once, with its own settings; watch_skip (~/Library, ...) and pytts' own folders never are. Each run
writes its own log (logs/runs/watch-*.log: the run's errors and what it did with each file).

What a folder takes: the file types, the ignore list and the ready-made lists in watch_ignore_presets (system files,
NAS folders, files still arriving, sync tools' folders), the size limits, and the folder's own rules on top (options
ignore, only, min_size, max_size, global_ignore) - see watchfilter.

A folder on an rclone remote (remote:path) is listed every remote_poll_minutes (option poll_minutes), with the same
rules (folders they leave out aren't even listed). A new recording there, once unchanged, is taken by a node with
room (with other nodes about: one whose queue isn't full and isn't running; it claims it, so the others leave it),
and fetched to the mirror only as its run starts, within the mirror's size; its outputs are copied back next to it
(option upload_outputs) and the copy in the mirror goes when the mirror needs the room. A download that fails is
tried again later (after 5, 10, 20... minutes; given up after 5 tries)."""

import asyncio
import json
import os
import shlex
import signal
import sys
import tempfile
import time
from pathlib import Path
from typing import Any, Callable, Dict, List, Optional, Sequence, Tuple

from . import watchfilter as WF

Event = Callable[[Dict[str, Any]], None]
WINDOWS = os.name == "nt"


def spawn_options() -> Dict[str, Any]:
    """The child run gets its own process group, so a Ctrl-C meant for it can be sent on its own."""
    if WINDOWS:
        import subprocess
        return {"creationflags": getattr(subprocess, "CREATE_NEW_PROCESS_GROUP", 0)}
    return {"start_new_session": True}


def interrupt(proc: Any) -> None:
    """Ask a run to stop the graceful way (as one Ctrl-C would): long files keep their saved pieces."""
    if proc is None or proc.returncode is not None:
        return
    try:
        if WINDOWS:
            proc.send_signal(getattr(signal, "CTRL_BREAK_EVENT", signal.SIGTERM))
        else:
            os.killpg(proc.pid, signal.SIGINT)
    except (ProcessLookupError, PermissionError, OSError, ValueError, AttributeError):
        try:
            proc.terminate()
        except (ProcessLookupError, OSError):
            pass


class Watcher:
    def __init__(self, cfg: Any, dirs: Optional[List[str]] = None, log: Callable[[str], None] = print,
                 on_event: Optional[Event] = None, use_db: bool = True):
        self.cfg = cfg
        self.fixed_dirs = [d if _remote_path(d) else str(Path(d).expanduser().resolve()) for d in (dirs or [])]
        self.log = log
        self.on_event = on_event or (lambda e: None)
        self.use_db = use_db and bool(cfg.db)
        self.seen: Dict[str, Tuple[int, int, float]] = {}  # path -> (size, mtime_ns, unchanged since)
        self.handled: Dict[str, Tuple[int, int]] = {}      # path -> (size, mtime_ns) given to a run (or sent)
        self.queue: List[str] = []
        self.in_run: set = set()                           # files the run going now was given
        self.proc: Optional[asyncio.subprocess.Process] = None
        self.run_task: Optional[asyncio.Task] = None
        self.running: Optional[Dict[str, Any]] = None
        self.recent: List[Dict[str, Any]] = []
        self.run_logs: List[Dict[str, Any]] = []           # the last runs: log, started, finished, files, code
        self.run_log: Any = None                           # the run going now's log (text, appended to)
        self.last_scan = 0.0
        self.scanning = 0.0                                # when the look going now began (0: none)
        self.settling = 0
        self.settling_files: List[Dict[str, Any]] = []
        self.elsewhere: Dict[str, Dict[str, Any]] = {}     # file -> why another node has it (a claim, deferring)
        self.per_folder: Dict[str, int] = {}
        self.failed_sig: Dict[str, Tuple[int, int]] = {}  # path -> (size, mtime) of a recording that failed then
        self.stopping = False
        self.wake = asyncio.Event()
        self.runs = 0
        self.errors: List[str] = []
        self.gated: Dict[str, bool] = {}                   # path -> its folder transcribes known voices only
        self.prep_of: Dict[str, Tuple[str, ...]] = {}      # path -> its folder's before-transcribing flags
        self.remote_of: Dict[str, Tuple[str, bool]] = {}    # mirror path -> (remote:path, copy outputs back)
        self.on_send: Optional[Callable[[], None]] = None   # files were queued to be sent to a node
        self._me: Optional[str] = None
        self._bad: Dict[str, str] = {}   # files a look couldn't handle, and why (said once)
        self.file_logs: Dict[str, str] = {}  # a file that failed in a run -> that run's log
        self.paused = False          # no looks and no new runs (Pause)
        self.draining = False        # the run going finishes, then no new one (Drain): paused after
        self.suspended = False       # the run's processes are stopped where they are (Pause on the run)
        self.front: List[str] = []   # files a stopped run didn't get to: first in the queue after it
        self.series: List[Dict[str, Any]] = []   # the run's progress and vitals over time (charts)
        self.last_series: List[Dict[str, Any]] = []
        # folders on remotes
        self.remote_state: Dict[str, Dict[str, Any]] = {}  # remote folder -> its last listing: rows, skipped, when, error
        self.remote_files: Dict[str, Dict[str, Any]] = {}  # remote:path queued -> size, modified, back, folder
        self.local_of: Dict[str, str] = {}      # remote:path -> its copy in the mirror (fetched for a run)
        self.uri_of: Dict[str, str] = {}        # a copy in the mirror -> its remote:path (a retry fetches it again)
        self.waiting: List[str] = []            # remote recordings ready, left for a node with room (this one's busy)
        self.fetching: Optional[Dict[str, Any]] = None
        self.fetch_failures: Dict[str, Dict[str, Any]] = {}  # remote:path -> error, tries, next try
        self.list_now = False                   # the next look lists the remote folders again (Look now)
        self.inline_lists = False               # listings within the look (one pass: pytts watch --once)
        self._peers: Optional[bool] = None

    def me(self) -> str:
        """This node's id ('' when it can't be had)."""
        if self._me is None:
            try:
                from . import nodes as N
                self._me = N.identity().id
            except Exception:
                self._me = ""
        return self._me

    def error(self, msg: str) -> None:
        from .logs import log
        log.warning("watch: %s", msg)
        self.errors = (self.errors + [f"{time.strftime('%H:%M:%S')} {msg}"])[-20:]
        self.on_event({"type": "watch.error", "message": msg})

    # ------------------------------------------------------------------ folders
    async def folders(self) -> List[Dict[str, Any]]:
        """Watched folders: the ones given, else config watch_dirs + the catalogue's (web UI / pytts watch --add),
        and the inbox's (recordings other nodes sent here)."""
        if self.fixed_dirs:
            return [{"id": None, "path": d, "enabled": 1, "options": {}} for d in self.fixed_dirs]
        out: Dict[str, Dict[str, Any]] = {}
        for d in self.cfg.watch_dirs:
            p = str(Path(d).expanduser().resolve())
            out[p] = {"id": None, "path": p, "enabled": 1, "options": {}, "source": "config"}
        if self.use_db:
            from . import catalog as C
            from .store import Store
            store = await Store(self.cfg.db).open()
            try:
                for w in await C.watches(store):
                    out[w["path"]] = {**w, "source": "catalogue"}
            finally:
                await store.close()
        try:
            from . import sends as SN
            for f in SN.inbox_folders(self.cfg):
                out.setdefault(f["path"], f)
        except Exception as e:
            self.error(f"inbox: {type(e).__name__}: {e}")
        return list(out.values())

    def known_only(self, folder: Dict[str, Any]) -> bool:
        opt = (folder.get("options") or {}).get("only_known_voices")
        return bool(self.cfg.watch_only_known_voices or self.cfg.only_known_voices) if opt is None else bool(opt)

    def skip_patterns(self) -> List[str]:
        """Never looked in: watch_skip, and pytts' own folders (its settings, the remote mirror, logs)."""
        from . import settings as S
        out = [os.path.expanduser(str(p)) for p in (getattr(self.cfg, "watch_skip", None) or [])]
        for own in (S.HOME, getattr(self.cfg, "remote_cache_dir", "") or Path(S.HOME) / "remote_cache"):
            try:
                out.append(str(Path(own).expanduser().resolve()))
            except OSError:
                pass
        return out

    def assigned_elsewhere(self, folder: Dict[str, Any]) -> bool:
        nodes = (folder.get("options") or {}).get("nodes")
        return bool(nodes) and bool(self.me()) and self.me() not in nodes

    def sends_to(self, folder: Dict[str, Any]) -> str:
        to = str((folder.get("options") or {}).get("send_to") or "")
        return to if to and to != self.me() else ""

    # ------------------------------------------------------------------ scanning
    async def scan(self) -> List[str]:
        """One pass: returns files that just became ready (stable, not handed to a run before)."""
        self.scanning = time.time()
        claims = {"store": None}
        try:
            return await self._scan(claims)
        finally:
            self.scanning = 0.0
            if claims["store"] is not None:
                await claims["store"].close()

    def folder_cfg(self, f: Dict[str, Any], never: List[str]) -> Any:
        """The settings a look at a folder here goes by: the global rules (or not: global_ignore false) and its own."""
        import dataclasses
        o = f.get("options") or {}
        ignore: List[str] = []
        if o.get("global_ignore", True):
            ignore += list(self.cfg.ignore or []) + WF.preset_patterns(getattr(self.cfg, "watch_ignore_presets",
                                                                               WF.DEFAULT_PRESETS))
        ignore += WF.clean_patterns(o.get("ignore")) + list(never)
        return dataclasses.replace(self.cfg, inputs=[f["path"]], ignore=ignore,
                                   min_size=str(o.get("min_size") or self.cfg.min_size or ""),
                                   max_size=str(o.get("max_size") or self.cfg.max_size or ""))

    async def _scan(self, claims: Dict[str, Any]) -> List[str]:
        from . import pipeline
        now = time.time()
        self._peers = None
        waiting: List[str] = []
        settle = float(self.cfg.watch_settle)
        ready: List[str] = []
        found_any = set()
        every = [f for f in await self.folders() if f.get("enabled", 1)]
        folders = [f for f in every if not self.assigned_elsewhere(f)]
        known = await self.catalogued([f["path"] for f in folders]) if self.use_db else set()
        self.failed_sig = await self.failed_here([f["path"] for f in folders]) if self.use_db else {}
        per_folder: Dict[str, int] = {f["path"]: -2 for f in every if self.assigned_elsewhere(f)}
        local = [f["path"] for f in every if ":" not in f["path"] or Path(f["path"]).is_dir()]
        skip = self.skip_patterns()
        settling: List[Dict[str, Any]] = []
        to_send: List[Tuple[str, Dict[str, Any], Tuple[int, int]]] = []
        elsewhere: Dict[str, Dict[str, Any]] = {}
        remote_names = None
        # deepest first: a folder inside another is looked at once, with its own settings
        for f in sorted(folders, key=lambda f: -len(Path(f["path"]).parts)):
            if ":" in f["path"] and not Path(f["path"]).is_dir():
                from . import storage as ST
                if remote_names is None:
                    try:
                        remote_names = [r["name"] for r in await asyncio.to_thread(ST.remotes, self.cfg)]
                    except Exception as e:
                        remote_names = []
                        self.error(f"rclone: {e}")
                if ST.is_remote(f["path"], remote_names):
                    got = await self.scan_remote(f, now, known, found_any, claims, elsewhere, waiting, len(ready))
                    per_folder[f["path"]] = got[0]
                    ready += got[1]
                    continue
                if ST.looks_remote(f["path"]):  # (a remote another node has, not set up here)
                    per_folder[f["path"]] = -3
                    continue
            if not Path(f["path"]).is_dir():
                per_folder[f["path"]] = -1
                continue
            inner = [d for d in local if d != f["path"] and _inside(d, f["path"])]
            cfg = self.folder_cfg(f, skip + inner)
            files = await asyncio.to_thread(lambda: list(pipeline.discover(cfg)))
            only = WF.clean_patterns((f.get("options") or {}).get("only"))
            if only:  # "take only": the rest of the folder is left alone
                from .select import Ignore
                take, root = Ignore(only), Path(f["path"])
                files = [p for p in files if take.match(_rel(p, root), False)]
            per_folder[f["path"]] = len(files)
            gated = self.known_only(f)
            send = self.sends_to(f)
            inbox = f.get("source") == "inbox"
            for p in files:
                key = str(p)
                if key in found_any:
                    continue
                found_any.add(key)
                try:
                    got = await self._look_at(p, key, f, now, settle, known, gated, send, inbox, claims,
                                              settling, to_send, elsewhere)
                except OSError as e:  # one odd file (a name too long, gone meanwhile) doesn't stop the look
                    msg = f"{p.name}: {e.strerror or e}"
                    if self._bad.get(key) != msg:  # (said once, not at every look)
                        self._bad[key] = msg
                        self.error(msg)
                    continue
                if got:
                    ready.append(key)
        if to_send:
            await self.queue_sends(to_send)
        if self.use_db:
            # files only indexed (no known voice then, or a voice rule) that would be transcribed now: again
            for key in await self.newly_known([(f["path"], self.known_only(f)) for f in folders
                                               if not self.sends_to(f)]):
                if key in found_any and key not in self.queue and key not in ready and key in self.handled \
                        and key not in self.in_run:
                    self.handled.pop(key, None)
                    info = self.remote_info(key)
                    if info is not None:  # a remote one: fetched again for its run
                        self.remote_files[key] = info
                    ready.append(key)
        self.waiting = waiting
        self.list_now = False
        self._finish_scan(found_any, ready, settling, elsewhere, per_folder, now, folders)
        if self.use_db:
            await self._record(folders, per_folder, len(ready))
        self.publish_load(len(ready))
        self.on_event({"type": "watch.scan", "ready": len(ready), "settling": self.settling, "folders": per_folder,
                       "elsewhere": len(elsewhere), "sent": len(to_send), "waiting": len(waiting), "at": now})
        from .logs import log
        log.debug("watch: looked at %d folders: %d ready, %d settling, %d with another node, %d to send, %d queued, "
                  "%s", len(folders), len(ready), len(settling), len(elsewhere), len(to_send), len(self.queue),
                  "a run going" if self.in_run else "no run going")
        return ready

    async def _look_at(self, p: Path, key: str, f: Dict[str, Any], now: float, settle: float, known: set, gated: bool,
                       send: str, inbox: bool, claims: Dict[str, Any], settling: List[Dict[str, Any]],
                       to_send: List[Tuple[str, Dict[str, Any], Tuple[int, int]]], elsewhere: Dict[str, Dict[str, Any]]) -> bool:
        """One file of a look: True when it's ready for a run."""
        self.gated[key] = gated
        self.prep_of[key] = self.prep_for(f)
        try:
            st = p.stat()
        except FileNotFoundError:
            return False
        sig = (st.st_size, st.st_mtime_ns)
        prev = self.seen.get(key)
        if prev is None or (prev[0], prev[1]) != sig:
            # new or changed: settled already if it was last written long enough ago
            since = min(now, st.st_mtime) if prev is None else now
            self.seen[key] = (sig[0], sig[1], since)
            prev = self.seen[key]
        if self.handled.get(key) == sig or key in self.queue or key in self.in_run:
            return False
        if now - prev[2] < settle or now - st.st_mtime < settle:
            settling.append({"file": key, "size": st.st_size,
                             "left": round(max(settle - (now - prev[2]), settle - (now - st.st_mtime)))})
            return False
        if send:  # transcribed on another node: copied there (and kept here)
            if self.done(p) or key in known:  # done here before: only "Send what's there now" sends it
                self.handled[key] = sig
            else:
                to_send.append((key, f, sig))
            return False
        if self.done(p) and (not self.use_db or key in known or str(p.resolve()) in known):
            self.handled[key] = sig  # transcribed before (and in the catalogue): nothing to run
            return False
        if self.failed_sig and sig in (self.failed_sig.get(key), self.failed_sig.get(str(p.resolve()))):
            self.handled[key] = sig  # failed before, and unchanged since: tried again only when you ask (Retry)
            return False
        if self.use_db and not inbox:
            why: Dict[str, Any] = {}
            if not await self.claimed_here(p, prev[2], claims, why):
                elsewhere[key] = why
                return False  # another node transcribes it (or is given first go)
        return True

    def _finish_scan(self, found_any: set, ready: List[str], settling: List[Dict[str, Any]],
                     elsewhere: Dict[str, Dict[str, Any]], per_folder: Dict[str, int], now: float,
                     folders: List[Dict[str, Any]]) -> None:
        for gone in set(self.seen) - found_any:
            self.seen.pop(gone, None)
            if gone not in self.queue and gone not in self.in_run and gone not in self.front:
                self.gated.pop(gone, None)
                self.prep_of.pop(gone, None)
        keep = set(self.queue) | set(self.in_run) | set(self.front) | found_any
        for gone in [k for k in self.remote_files if k not in keep]:
            self.remote_files.pop(gone, None)
        for gone in [k for k in self.fetch_failures if k not in keep]:  # (no longer there: nothing to try again)
            self.fetch_failures.pop(gone, None)
        live = {f["path"] for f in folders}
        for gone in [k for k in self.remote_state if k not in live]:
            self.remote_state.pop(gone, None)
        self.settling = len(settling)
        self.settling_files = sorted(settling, key=lambda x: x["left"])[:20]
        self.elsewhere = elsewhere
        self.per_folder = per_folder
        self.last_scan = now

    async def claimed_here(self, p: Path, first_seen: float, claims: Optional[Dict[str, Any]] = None,
                           why: Optional[Dict[str, Any]] = None) -> bool:
        """With other nodes about: a claim, so a file both can see is transcribed once."""
        if not getattr(self.cfg, "node_enabled", True):
            return True
        try:
            from . import nodes as N
            from .store import Store
            own = claims is None
            claims = {"store": None} if claims is None else claims
            if claims.get("store") is None:
                claims["store"] = await Store(self.cfg.db).open()  # one connection for the whole look
            try:
                return await N.may_transcribe(claims["store"], self.cfg, p, first_seen, why)
            finally:
                if own:
                    await claims["store"].close()
        except Exception as e:  # nodes trouble never stops a watch
            self.error(f"claim: {type(e).__name__}: {e}")
            return True

    async def queue_sends(self, items: List[Tuple[str, Dict[str, Any], Tuple[int, int]]]) -> None:
        """Recordings of folders sent to another node: queued for the sender (in the API)."""
        from . import sends as SN
        from .store import Store
        store = await Store(self.cfg.db).open()
        try:
            n = await SN.enqueue(store, [(key, self.sends_to(f), f.get("uid") or f["path"], f["path"], sig)
                                         for key, f, sig in items])
        finally:
            await store.close()
        for key, f, sig in items:
            self.handled[key] = sig
        if n:
            self.log(f"watch: {n} recording{'s' * (n != 1)} queued to be sent to another node")
            if self.on_send:
                self.on_send()

    # ------------------------------------------------------------------ folders on remotes
    def remote_filter(self, f: Dict[str, Any]) -> Any:
        return WF.FolderFilter.of(self.cfg, f.get("options") or {})

    def poll_seconds(self, f: Dict[str, Any]) -> float:
        o = f.get("options") or {}
        return max(60.0, float(o.get("poll_minutes") or getattr(self.cfg, "remote_poll_minutes", 5) or 5) * 60)

    async def list_remote(self, f: Dict[str, Any], now: float) -> Dict[str, Any]:
        """A remote folder's listing: the one from its last poll; a new one when it's due (or Look now) is made in the
        background (a big remote takes minutes: the other folders and the runs don't wait), except the first."""
        fresh = {"rows": {}, "skipped": {}, "listed": 0.0, "error": "", "seen": 0, "ok": False, "task": None}
        st = self.remote_state.setdefault(f["path"], fresh)
        st["poll"] = self.poll_seconds(f)
        due = self.list_now or not st["listed"] or now - st["listed"] >= st["poll"]
        if due and st.get("task") is None:
            if not st["listed"] or self.inline_lists:
                await self._list(f, st)
            else:
                st["task"] = asyncio.ensure_future(self._list(f, st, wake=True))
        return st

    async def _list(self, f: Dict[str, Any], st: Dict[str, Any], wake: bool = False) -> None:
        from . import storage as ST
        st["listing"] = time.time()
        try:
            got = await asyncio.to_thread(ST.list_folder, self.cfg, f["path"], self.remote_filter(f), "watch-list")
        except Exception as e:  # unreachable for now: what it listed last stays (no new claims from it)
            msg = str(e)
            if st.get("error") != msg:
                self.error(f"{f['path']}: {msg}")
            st.update(error=msg, listed=time.time(), ok=False, listing=None, task=None)
            return
        note = got.get("note") or ""
        if note and st.get("note") != note:  # (some of its folders couldn't be read: said once, the rest is watched)
            self.error(f"{f['path']}: {note}")
        st.update(rows={it["uri"]: (it["size"], it["modified"]) for it in got["files"]}, skipped=got["skipped"],
                  seen=got["listed"], listed=time.time(), error="", note=note, ok=True, listing=None, task=None)
        if wake and not self.stopping:
            self.wake.set()  # a look now goes by the new listing

    async def scan_remote(self, f: Dict[str, Any], now: float, known: set, found_any: set,
                          claims: Optional[Dict[str, Any]] = None, elsewhere: Optional[Dict[str, Dict[str, Any]]] = None,
                          waiting: Optional[List[str]] = None, pending: int = 0) -> Tuple[int, List[str]]:
        """A folder on an rclone remote: recordings not yet in the catalogue, once unchanged for watch_settle (between
        two listings), go to the queue - with other nodes about, only while this node has room, and claimed (so a
        node with room takes each); they're fetched to the mirror as their run starts (fetch_remote)."""
        st = await self.list_remote(f, now)
        at = st["listed"]  # what's known of a remote file is as of its last listing
        back = bool((f.get("options") or {}).get("upload_outputs", True))
        gated = self.known_only(f)
        settle = float(self.cfg.watch_settle)
        ready: List[str] = []
        due: List[Tuple[float, str, Tuple[int, float]]] = []
        for key, (size, modified) in st["rows"].items():
            sig = (int(size), int(modified * 1e9))
            found_any.add(key)
            prev = self.seen.get(key)
            if prev is None or (prev[0], prev[1]) != sig:
                self.seen[key] = (sig[0], sig[1], min(at, modified) if prev is None else at)
                prev = self.seen[key]
            if self.handled.get(key) == sig or key in known:
                self.handled[key] = sig
                continue
            if key in self.queue or key in self.in_run or key in self.front:
                continue
            if at - prev[2] < settle or at - modified < settle:
                continue  # changed lately: another listing tells whether it's still changing
            fail = self.fetch_failures.get(key)
            if fail and fail.get("sig") == sig and now < fail["next"]:
                continue
            due.append((prev[2], key, (int(size), modified)))
        if not due or not st["ok"]:
            return len(st["rows"]), ready
        peers = await self.with_peers(claims)
        room = self.room(pending) if peers else len(due)
        for since, key, (size, modified) in sorted(due):
            if room <= 0:  # busy: left for a node with room (unless another node has it already)
                held = await self.held_remote(key, size, modified, claims) if peers else None
                if held and elsewhere is not None:
                    elsewhere[key] = held
                elif waiting is not None:
                    waiting.append(key)
                continue
            if peers:
                why: Dict[str, Any] = {}
                if not await self.claim_remote(key, size, modified, since, claims, why):
                    if elsewhere is not None:
                        elsewhere[key] = why
                    continue
            self.remote_files[key] = {"size": size, "modified": modified, "back": back, "folder": f["path"]}
            self.gated[key] = gated
            self.prep_of[key] = self.prep_for(f)
            ready.append(key)
            room -= 1
        return len(st["rows"]), ready

    async def with_peers(self, claims: Optional[Dict[str, Any]] = None) -> bool:
        """Other nodes to share remote recordings with (asked once a look)."""
        if self._peers is None:
            self._peers = False
            if self.use_db and getattr(self.cfg, "node_enabled", True):
                try:
                    from . import nodes as N
                    from .store import Store
                    claims = {"store": None} if claims is None else claims
                    if claims.get("store") is None:
                        claims["store"] = await Store(self.cfg.db).open()
                    self._peers = await N.has_peers(claims["store"])
                except Exception as e:
                    self.error(f"nodes: {type(e).__name__}: {e}")
        return bool(self._peers)

    async def claim_remote(self, uri: str, size: int, modified: float, since: float,
                           claims: Optional[Dict[str, Any]] = None, why: Optional[Dict[str, Any]] = None) -> bool:
        try:
            from . import nodes as N
            from .store import Store
            own = claims is None
            claims = {"store": None} if claims is None else claims
            if claims.get("store") is None:
                claims["store"] = await Store(self.cfg.db).open()
            try:
                return await N.may_take(claims["store"], self.cfg, N.remote_fp(uri, size, modified), since, why,
                                        hours=24.0)
            finally:
                if own:
                    await claims["store"].close()
                    claims["store"] = None
        except Exception as e:  # nodes trouble never stops a watch
            self.error(f"claim: {type(e).__name__}: {e}")
            return True

    async def held_remote(self, uri: str, size: int, modified: float,
                          claims: Optional[Dict[str, Any]] = None) -> Optional[Dict[str, Any]]:
        try:
            from . import nodes as N
            from .store import Store
            claims = {"store": None} if claims is None else claims
            if claims.get("store") is None:
                claims["store"] = await Store(self.cfg.db).open()
            return await N.held_elsewhere(claims["store"], N.remote_fp(uri, size, modified))
        except Exception:
            return None

    def room(self, pending: int = 0) -> int:
        """How many more remote recordings this node takes now, with other nodes about: a run's worth while it's free
        (no run going, the queue short of a run), none while busy - a node with room takes them meanwhile."""
        if self.paused or self.draining or self.stopping or self.run_going():
            return 0
        n = int(getattr(self.cfg, "watch_batch_files", 0) or 0) or 20
        return max(0, n - len(self.queue) - pending)

    def publish_load(self, pending: int = 0) -> None:
        """How busy this node is, in its hello to the others (a faster node that's busy isn't waited for)."""
        try:
            from . import nodes as N
            N.LOAD.update(free=self.room(pending) > 0, queued=len(self.queue) + pending, running=self.run_going(),
                          at=time.time())
        except Exception:
            pass

    def remote_info(self, uri: str) -> Optional[Dict[str, Any]]:
        """What's known of a remote recording (to fetch it): from the queue, else from its folder's last listing."""
        if uri in self.remote_files:
            return self.remote_files[uri]
        for folder, st in self.remote_state.items():
            if uri in st.get("rows", {}):
                size, modified = st["rows"][uri]
                return {"size": size, "modified": modified, "back": True, "folder": folder}
        return None

    def key_of(self, path: str) -> str:
        """A file a run had: its remote:path when it's a copy in the mirror."""
        return self.uri_of.get(path, path)

    async def fetch_remote(self, part: List[str]) -> Tuple[List[str], List[str]]:
        """Remote recordings of a run, fetched to the mirror now (within its size: what doesn't fit waits for the next
        run, as do they all when the disk is full): (the run's files, the ones left for later)."""
        from . import storage as ST
        out: List[str] = []
        later: List[str] = []
        cap = float(getattr(self.cfg, "remote_cache_gb", 20) or 20) * 1024 ** 3
        used = 0
        fetched: List[str] = []
        remote = [k for k in part if self.remote_info(k) is not None or (ST.is_remote(k) and not Path(k).exists())]
        for key in part:
            if key not in remote:
                out.append(key)
                continue
            info = self.remote_info(key) or {"size": None, "modified": 0, "back": True, "folder": None}
            size = int(info.get("size") or 0)
            if self.stopping or self.paused or self.draining or (fetched and used + size > cap):
                later.append(key)
                continue
            try:
                await asyncio.to_thread(ST.evict, self.cfg, fetched, size)
                if ST.mirror_free(self.cfg) < size + 256 * 1024 ** 2:
                    full = (f"no room on the mirror's disk ({ST.mirror_dir(self.cfg)}) for {size / 1024 ** 3:.1f} GB: "
                            "free some space there, or set Storage > Caches > Mirror folder to a bigger disk")
                    self.fetch_failed(key, info, RuntimeError(full), count=False)
                    continue
                local = str(await self._fetch(key, info, len(fetched), len(remote)))
            except asyncio.CancelledError:
                ST.drop_partial(self.cfg, key)
                raise
            except Exception as e:
                ST.drop_partial(self.cfg, key)
                if self.stopping or self.paused or self.draining:
                    later.append(key)  # stopped meanwhile: not a failure
                    continue
                self.fetch_failed(key, info, e)
                continue
            self.fetch_failures.pop(key, None)
            self.local_of[key] = local
            self.uri_of[local] = key
            if len(self.uri_of) > 5000:
                self.uri_of.pop(next(iter(self.uri_of)))
            self.remote_of[local] = (key, bool(info.get("back", True)))
            self.gated[local] = self.gated.get(key, False)
            self.prep_of[local] = self.prep_of.get(key, ())
            fetched.append(local)
            used += size
            out.append(local)
        return out, later

    async def _fetch(self, uri: str, info: Dict[str, Any], i: int, n: int) -> Path:
        """One recording to the mirror, its progress told as it comes (watch.fetch)."""
        from . import storage as ST
        self.fetching = {"file": uri, "size": info.get("size"), "bytes": 0, "index": i + 1, "count": n,
                         "started": time.time()}
        self._runlog(f"fetching {uri}" + (f" ({info['size'] / 1024 ** 2:.1f} MB)" if info.get("size") else ""))
        self.on_event({"type": "watch.fetch", **self.fetching})
        task = asyncio.ensure_future(asyncio.to_thread(ST.fetch, self.cfg, uri, info.get("size"), "watch-fetch"))
        told = t0 = time.time()
        try:
            while True:
                done, _ = await asyncio.wait({task}, timeout=1.0)
                if done:
                    break
                self.fetching["bytes"] = await asyncio.to_thread(ST.arrived, self.cfg, uri)
                if time.time() - told >= 2:
                    told = time.time()
                    self.on_event({"type": "watch.fetch", **self.fetching})
            local = task.result()
        except asyncio.CancelledError:
            ST.stop_running("watch-fetch")
            raise
        finally:
            self.fetching = None
        took = time.time() - t0
        from .logs import log
        log.info("watch: fetched %s (%s bytes)", uri, info.get("size"))
        self.on_event({"type": "watch.fetched", "file": uri, "local": str(local), "seconds": round(took, 1)})
        return local

    def fetch_failed(self, uri: str, info: Dict[str, Any], e: Exception, count: bool = True) -> None:
        """A download that failed: tried again after 5, 10, 20, 40 minutes; after 5 tries, left (Retry takes it).
        count False: not the download's fault (no room for it): tried again in 10 minutes, as often as it takes."""
        f = self.fetch_failures.get(uri) or {"tries": 0}
        tries = int(f.get("tries", 0)) + (1 if count else 0)
        sig = (int(info.get("size") or 0), int(float(info.get("modified") or 0) * 1e9))
        msg = str(e).strip().splitlines()[-1] if str(e).strip() else type(e).__name__
        wait = 300 * 2 ** max(0, tries - 1) if count else 600
        self.fetch_failures[uri] = {"error": msg, "tries": tries, "sig": sig, "at": time.time(), "next": time.time() + wait}
        if len(self.fetch_failures) > 2000:
            self.fetch_failures.pop(next(iter(self.fetch_failures)))
        if count and tries >= 5:
            self.handled[uri] = sig
            self.error(f"gave up fetching {uri} after {tries} tries: {msg} (Retry takes it again)")
        elif count or f.get("error") != msg:
            self.error(f"fetching {uri}: {msg}; tried again in {wait // 60} minutes")

    async def after_remote(self, files: List[str]) -> None:
        """Mirrored recordings just transcribed: the catalogue knows where they live; outputs go back."""
        from . import storage as ST
        mine = [(p, *self.remote_of.pop(p)) for p in files if p in self.remote_of]
        for p, uri, _ in mine:
            self.local_of.pop(uri, None)
        if not mine:
            return
        from .store import Store
        from . import fsmeta
        store = await Store(self.cfg.db).open() if self.use_db else None
        try:
            for local, uri, back in mine:
                outs: List[str] = []
                if store is not None:
                    # what the remote says of it (owner, mode, times... where its backend keeps them), asked before
                    # the catalogue is written to: no write lock held over the network
                    source = await asyncio.to_thread(fsmeta.remote_stat, self.cfg, uri)
                    await store.db.execute("UPDATE media SET remote = ? WHERE path = ?", (uri, str(Path(local).resolve())))
                    got = await store._one("SELECT id FROM media WHERE path = ?", (str(Path(local).resolve()),))
                    if got and source:
                        try:
                            await fsmeta.save_source(store, got["id"], source, commit=False)
                        except Exception as e:
                            from .logs import log
                            log.debug("remote metadata of %s: %s", uri, e)
                    row = await store._one("SELECT r.outputs FROM media m JOIN results r ON r.media_id = m.id "
                                           "WHERE m.path = ?", (str(Path(local).resolve()),))
                    await store.db.commit()  # before any upload: a write lock held over the network holds up everyone
                    try:
                        o = json.loads(row["outputs"]) if row and row["outputs"] else []
                        outs = o if isinstance(o, list) else [x for v in o.values() for x in (v if isinstance(v, list) else [v])]
                    except (ValueError, AttributeError):
                        outs = []
                if back:
                    stem = Path(local).stem
                    outs = outs or [str(p) for p in Path(local).parent.glob(stem + ".*") if p != Path(local)]
                    try:
                        await asyncio.to_thread(ST.upload_outputs, self.cfg, Path(local), uri, outs)
                    except Exception as e:
                        self.error(f"copy back {uri}: {e}")
            if store is not None:
                await store.db.commit()
        finally:
            if store is not None:
                await store.close()
        await asyncio.to_thread(ST.evict, self.cfg, [m[0] for m in mine])

    def done(self, p: Path) -> bool:
        """Transcribed (or set aside) by an earlier run: what a run itself would skip."""
        if self.cfg.existing != "skip":
            return False
        from .pipeline import outputs, size
        out = outputs(p)
        try:
            return out.skipped.is_file() or size(out.transcript) >= max(2, self.cfg.skip_min_bytes)
        except OSError:
            return False

    async def catalogued(self, dirs: List[str]) -> set:  # (and every remote recording it knows)
        """Paths under these folders the catalogue has a result for (a done file it lacks still goes to
        a run once: the run catalogues it without transcribing again)."""
        from .store import Store
        store = await Store(self.cfg.db).open()
        try:
            out = set()
            for d in dirs:
                prefix = d.rstrip("/\\") + os.sep
                like = prefix.replace("\\", "\\\\").replace("%", "\\%").replace("_", "\\_") + "%"
                rows = await store._all("SELECT m.path FROM media m JOIN results r ON r.media_id = m.id "
                                        "WHERE m.path LIKE ? ESCAPE '\\'", (like,))
                out.update(r["path"] for r in rows)
            if any(":" in d and not Path(d).is_dir() for d in dirs):
                out.update(r["remote"] for r in await store._all(
                    "SELECT m.remote FROM media m JOIN results r ON r.media_id = m.id WHERE m.remote IS NOT NULL"))
            return out
        finally:
            await store.close()

    async def failed_here(self, dirs: List[str]) -> Dict[str, Tuple[int, int]]:
        """Recordings under these (local) folders whose last run failed: their size and modified time then. One
        that hasn't changed since isn't taken again by itself (Retry takes it)."""
        from .store import Store
        local = [d for d in dirs if ":" not in d or Path(d).is_dir()]
        if not local:
            return {}
        store = await Store(self.cfg.db).open()
        try:
            out: Dict[str, Tuple[int, int]] = {}
            for d in local:
                prefix = d.rstrip("/\\") + os.sep
                like = prefix.replace("\\", "\\\\").replace("%", "\\%").replace("_", "\\_") + "%"
                for r in await store._all("SELECT m.path, m.size, m.mtime_ns FROM media m JOIN results r ON "
                                          "r.media_id = m.id WHERE r.kind = 'failed' AND m.path LIKE ? ESCAPE '\\'",
                                          (like,)):
                    out[r["path"]] = (r["size"], r["mtime_ns"])
            return out
        finally:
            await store.close()

    async def newly_known(self, dirs: List[Tuple[str, bool]]) -> List[str]:
        """Catalogued-but-not-transcribed files (voices only) under these folders (and whether each takes only
        recordings with a known voice) that would be transcribed now: a known voice speaks in them (one you've
        named, or one a collection's voice rule says to transcribe), or the folder takes everything, and no voice
        a rule leaves out speaks."""
        if not dirs:
            return []
        from . import voicerules as VR
        from .store import Store
        store = await Store(self.cfg.db).open()
        try:
            rules = await VR.active(store)
            named = (getattr(self.cfg, "known_voices", "named") or "named") != "collections"
            out: List[str] = []
            for d, known_only in dirs:
                remote = ":" in d and not Path(d).is_dir()
                prefix = (d if d.endswith((":", "/")) else d + "/") if remote else d.rstrip("/\\") + os.sep
                like = prefix.replace("\\", "\\\\").replace("%", "\\%").replace("_", "\\_") + "%"
                col = "remote" if remote else "path"
                rows = await store._all(
                    f"SELECT DISTINCT m.id, m.{col} AS key FROM media m JOIN results r ON r.media_id = m.id JOIN speakers "
                    "sp ON sp.media_id = m.id WHERE r.kind = 'voices' AND sp.voice_id IS NOT NULL AND "
                    f"m.{col} LIKE ? ESCAPE '\\'", (like,))
                for r in rows:
                    if not await VR.waiting(store, r["id"], rules, known_only, named):
                        out.append(r["key"])
            return out
        finally:
            await store.close()

    async def _record(self, folders, per_folder, ready) -> None:
        from . import catalog as C
        from .store import Store
        store = await Store(self.cfg.db).open()
        try:
            for f in folders:
                if f.get("id"):
                    n = per_folder.get(f["path"], 0)
                    err = (self.remote_state.get(f["path"]) or {}).get("error") or ""
                    note = (f"can't be listed: {err}"[:500] if err else
                            "its remote isn't set up on this node (Storage)" if n == -3 else
                            "folder not found" if n < 0 else "")
                    await C.set_watch(store, f["id"], last_scan=self.last_scan, files=max(n, 0), note=note)
        finally:
            await store.close()

    # ------------------------------------------------------------------ runs
    def command(self, list_file: str, known_only: bool = False, prep: Sequence[str] = ()) -> List[str]:
        cmd = [sys.executable, "-m", "pytts", "--json", "--files-from", list_file]
        if self.cfg.db:
            cmd += ["--db", self.cfg.db]
        if self.cfg.watch_args:
            cmd += shlex.split(self.cfg.watch_args)
        if os.environ.get("PYTTS_CONFIG"):
            cmd += ["--config", os.environ["PYTTS_CONFIG"]]
        cmd += list(prep)  # the folder's before-transcribing options (over the settings' own)
        cmd += ["--only-known-voices" if known_only else "--no-only-known-voices"]
        return cmd

    @staticmethod
    def prep_for(f: Dict[str, Any]) -> Tuple[str, ...]:
        """A folder's before-transcribing options, as a run's flags (none: the settings' own)."""
        from .prep import flags
        return tuple(flags((f.get("options") or {}).get("prep")))

    def _runlog(self, line: str) -> None:
        if self.run_log is not None:
            try:
                self.run_log.write(f"{time.strftime('%Y-%m-%d %H:%M:%S')} {line}\n")
            except (OSError, ValueError):
                pass

    async def run_batch(self, files: List[str], known_only: bool = False, prep: Sequence[str] = ()) -> int:
        """Transcribe files in a child pytts run; returns its exit code. Its errors and what it did with each file
        go to logs/runs/watch-<when>.log."""
        from . import __version__
        from . import logs as L
        with tempfile.NamedTemporaryFile("w", suffix=".txt", prefix="pytts_watch_", delete=False,
                                         encoding="utf-8") as f:
            f.write("\n".join(files) + "\n")
            list_file = f.name
        self.runs += 1
        cmd = self.command(list_file, known_only, prep) if prep else self.command(list_file, known_only)
        runs_dir = L.folder(self.cfg) / "runs"
        name = time.strftime("watch-%Y%m%d-%H%M%S") + f"-{self.runs}.log"
        err = None
        try:
            runs_dir.mkdir(parents=True, exist_ok=True)
            err = open(runs_dir / name, "ab")
            self.run_log = open(runs_dir / name, "a", encoding="utf-8", buffering=1)
            self._runlog(f"pytts {__version__}: transcribing {len(files)} file{'s' * (len(files) != 1)}"
                         + (" (only those with a known voice; the others get their voices indexed)" if known_only else ""))
            self._runlog("command: " + L.command_line(cmd))
            for p in files[:500]:
                self._runlog(f"  {p}" + (f"  (fetched from {self.uri_of[p]})" if p in self.uri_of else ""))
            if len(files) > 500:
                self._runlog(f"  ... and {len(files) - 500} more")
        except OSError as e:
            self.error(f"can't write the run's log in {runs_dir}: {e}")
            err = None
        info: Dict[str, Any] = {"log": name if err else None, "started": time.time(), "finished": None,
                                "files": len(files), "done": 0, "failed": 0, "code": None, "known_only": known_only}
        self.run_logs = ([info] + self.run_logs)[:30]
        self.running = {"files": len(files), "started": time.time(), "done": 0, "current": "", "progress": None,
                        "pid": None, "log": info["log"], "known_only": known_only, "list": files[:500]}
        self.series = []
        self.suspended = False
        self.on_event({"type": "watch.run", "files": len(files), "known_only": known_only, "log": info["log"]})
        self.log(f"watch: transcribing {len(files)} file{'s' * (len(files) != 1)}"
                 + (" (those with a named voice; the others get their voices indexed)" if known_only else ""))
        code = -1
        try:
            env = dict(os.environ, PYTHONUNBUFFERED="1")
            self.proc = await asyncio.create_subprocess_exec(*cmd, stdout=asyncio.subprocess.PIPE,
                                                             stderr=err if err is not None else asyncio.subprocess.DEVNULL,
                                                             env=env, **spawn_options())
            self.running["pid"] = self.proc.pid
            self._runlog(f"started: pid {self.proc.pid}")
            assert self.proc.stdout is not None
            async for raw in self.proc.stdout:
                try:
                    ev = json.loads(raw.decode("utf-8", "replace"))
                except ValueError:
                    self._runlog(raw.decode("utf-8", "replace").rstrip())
                    continue
                self._event(ev)
            code = await self.proc.wait()
        except BaseException:
            interrupt(self.proc)  # cancelled: the run mustn't carry on on its own
            raise
        finally:
            self.proc = None
            try:
                os.unlink(list_file)
            except OSError:
                pass
            finished = set((self.running or {}).get("finished") or ())
            stopped = code in (130, -2, -9, -15, 137, 143)  # stopped or killed: what it didn't get to is taken again
            if stopped:
                self.front = [p for p in files if p not in finished] + [p for p in self.front if p not in files]
            self.last_series, self.series = self.series, []
            self.suspended = False
            for p in files:
                if stopped and p not in finished:
                    continue
                try:
                    st = Path(p).stat()
                    self.handled[p] = (st.st_size, st.st_mtime_ns)
                except OSError:
                    self.handled[p] = (-1, -1)
            info.update(code=code, finished=time.time(), done=(self.running or {}).get("done", 0))
            took = info["finished"] - info["started"]
            self._runlog(f"finished: exit {code} after {int(took // 3600)}h{int(took % 3600 // 60):02d}m"
                         f"{int(took % 60):02d}s, {info['done']} of {len(files)} files")
            for h in (self.run_log, err):
                try:
                    if h is not None:
                        h.close()
                except OSError:
                    pass
            self.run_log = None
            _prune(runs_dir, 40)
            self.running = None
            L.log.info("watch run: %d files -> exit %s in %.0f s (log: runs/%s)", len(files), code, took, name)
            self.on_event({"type": "watch.done", "code": code, "log": info["log"]})
        await self.after_remote(files)
        if code not in (0, 1, 130):
            self.error(f"run exited {code} (its log: runs/{name})")
        return code

    def _event(self, ev: Dict[str, Any]) -> None:
        kind = ev.get("event")
        if kind == "file":
            if self.running is not None:
                self.running["done"] = self.running.get("done", 0) + 1
                self.running["current"] = ev.get("file", "")
                self.running.setdefault("finished", []).append(str(ev.get("file", "")))
            rec = {k: ev.get(k) for k in ("file", "kind", "status", "seconds", "audio_seconds")}
            rec["at"] = time.time()  # (the run says when as text; the app wants a number)
            if str(ev.get("file")) in self.uri_of:
                rec["remote"] = self.uri_of[str(ev.get("file"))]
            self.recent = ([rec] + self.recent)[:50]
            secs = ev.get("seconds")
            self._runlog(f"{ev.get('kind') or 'done'}: {ev.get('status') or ''}"
                         + (f" ({float(secs):.0f} s)" if isinstance(secs, (int, float)) else "") + f" - {ev.get('file')}")
            if ev.get("kind") == "failed" and self.run_logs:
                self.run_logs[0]["failed"] = self.run_logs[0].get("failed", 0) + 1
                if self.run_logs[0].get("log"):  # where its error is told in full
                    self.file_logs[str(ev.get("file"))] = self.run_logs[0]["log"]
                    if len(self.file_logs) > 1000:
                        self.file_logs.pop(next(iter(self.file_logs)))
            self.on_event({"type": "watch.file", **rec})
        elif kind == "progress" and self.running is not None:
            self.running["progress"] = {k: v for k, v in ev.items() if k not in ("event", "vitals")}
            vit = ev.get("vitals") or {}
            point: Dict[str, Any] = {"t": round(time.time(), 1), "files": ev.get("files_done"),
                                     "hours": ev.get("audio_done_h"), "speed": ev.get("x_realtime"),
                                     "lanes": len(ev.get("lanes") or [])}
            if isinstance(vit, dict):
                keep = ("cpu_pct", "ram_used_gb", "ram_total_gb", "rss_gb", "swap_used_gb", "gpu_pct", "gpu_mem_gb",
                        "gpu_mem_total_gb", "load1", "cpu_temp_c", "gpu_temp_c")
                self.running["vitals"] = {k: vit.get(k) for k in keep if vit.get(k) is not None}
                point.update(self.running["vitals"])
            self.series = (self.series + [point])[-1440:]  # 4 h at one point every 10 s
            now = time.time()
            if now - self.running.get("logged", 0) >= 300:  # what each lane does, every 5 minutes
                self.running["logged"] = now
                lanes = ", ".join(f"{Path(str(l.get('file') or '')).name}: {l.get('stage')}"
                                  + (f" {l['pct']}%" if l.get("pct") is not None else "")
                                  for l in self.running["progress"].get("lanes") or [])
                self._runlog(f"progress: {self.running['progress'].get('files_done')}/"
                             f"{self.running['progress'].get('files_total')} files" + (f" - {lanes}" if lanes else ""))
            self.on_event({"type": "watch.progress", **self.running["progress"]})
        elif kind == "log":
            self._runlog(str(ev.get("message")))
            self.on_event({"type": "watch.log", "message": ev.get("message")})
        elif kind == "summary":
            self._runlog("summary: " + json.dumps({k: v for k, v in ev.items() if k != "event"}, default=str)[:2000])
            self.on_event({"type": "watch.summary", "summary": ev})

    async def stop_run(self) -> None:
        if self.suspended:
            self.resume_run()  # a stopped process can't take the Ctrl-C
        interrupt(self.proc)
        if self.fetching is not None:  # a download going for the run: stopped too (it goes back to the queue)
            from . import storage as ST
            ST.stop_running("watch-fetch")

    def _tree(self) -> List[Any]:
        try:
            import psutil
            top = psutil.Process(self.proc.pid)
            return [top] + top.children(recursive=True)
        except Exception:
            return []

    def suspend_run(self) -> bool:
        """Pause the run: it and its worker processes stop where they are (memory kept) until resumed."""
        if self.proc is None or self.proc.returncode is not None:
            return False
        tree = self._tree()
        if tree:
            for p in reversed(tree):
                try:
                    p.suspend()
                except Exception:
                    pass
        elif not WINDOWS:
            try:
                os.killpg(self.proc.pid, signal.SIGSTOP)
            except (ProcessLookupError, PermissionError, OSError):
                return False  # it ended meanwhile
        else:
            return False
        self.suspended = True
        self._runlog("paused (from the app)")
        return True

    def resume_run(self) -> bool:
        if self.proc is None or self.proc.returncode is not None:
            return False
        tree = self._tree()
        if tree:
            for p in tree:
                try:
                    p.resume()
                except Exception:
                    pass
        elif not WINDOWS:
            try:
                os.killpg(self.proc.pid, signal.SIGCONT)
            except (ProcessLookupError, PermissionError, OSError):
                pass  # it ended meanwhile
        self.suspended = False
        self._runlog("resumed (from the app)")
        return True

    async def drain_run(self, then_pause: bool = True) -> None:
        """Finish the files on the GPU now, then end the run; the rest go back to the front of the queue (and with
        then_pause, no new run starts until Resume)."""
        if then_pause:
            self.draining = True
        await self.stop_run()

    def pause(self) -> None:
        self.paused, self.draining = True, False
        self._runlog("watcher paused: no new runs until resumed")

    def resume(self) -> None:
        self.paused = self.draining = False
        if self.suspended:
            self.resume_run()
        self.wake.set()

    # ------------------------------------------------------------------ the queue
    def queue_view(self) -> List[Dict[str, Any]]:
        out = []
        for p in self.queue[:500]:
            s = self.seen.get(p)
            out.append({"file": p, "size": s[0] if s else None, "known_only": self.gated.get(p, False)})
        return out

    def retry(self, files: List[str]) -> int:
        """Take these again, first in the queue (a run going isn't interrupted; a paused watcher waits)."""
        front = []
        for p in dict.fromkeys(self.key_of(f) for f in files):
            self.handled.pop(p, None)
            self._bad.pop(p, None)
            self.fetch_failures.pop(p, None)
            info = self.remote_info(p)
            if info is not None:
                self.remote_files[p] = info
            if p not in self.in_run:
                front.append(p)
        self.queue = front + [q for q in self.queue if q not in front]
        self.wake.set()
        return len(front)

    def reorder(self, order: List[str]) -> None:
        """These first, in this order; the rest after, as they were."""
        first = [p for p in dict.fromkeys(order) if p in self.queue]
        self.queue = first + [p for p in self.queue if p not in first]

    def skip(self, files: List[str]) -> int:
        """Out of the queue, and not taken again unless they change (or the watcher restarts)."""
        n = 0
        for p in files:
            if p in self.queue:
                self.queue.remove(p)
                s = self.seen.get(p)
                self.handled[p] = (s[0], s[1]) if s else (-1, -1)
                n += 1
        return n

    async def kill_run(self) -> None:
        """Stop the run now: it and its worker processes (a run's pieces saved so far are kept)."""
        p = self.proc
        if p is None or p.returncode is not None:
            return
        self._runlog("killed (from the app)")
        self.suspended = False  # (a stopped process is killed all the same)
        try:
            if WINDOWS:
                p.kill()
            else:
                os.killpg(p.pid, signal.SIGKILL)
        except (ProcessLookupError, PermissionError, OSError):
            try:
                p.kill()
            except (ProcessLookupError, OSError):
                pass

    # ------------------------------------------------------------------ loop
    async def _runs(self, batch: List[str]) -> None:
        left = list(batch)
        self.publish_load()
        try:
            # folders that transcribe known voices only, then the rest; each set of before-transcribing options
            # in a run of its own
            groups = [(known_only, prep) for known_only in (True, False)
                      for prep in dict.fromkeys(self.prep_of.get(f, ()) for f in batch
                                                if self.gated.get(f, False) == known_only)]
            for known_only, prep in groups:
                part = [f for f in batch if self.gated.get(f, False) == known_only and self.prep_of.get(f, ()) == prep]
                if not part:
                    continue
                if self.stopping or self.paused or self.draining or self.front:
                    break  # stopped: this part goes back to the queue
                left = [f for f in left if f not in part]
                files, later = await self.fetch_remote(part)
                left = later + left
                if not files:
                    continue
                copies = {key: self.local_of[key] for key in part if key in self.local_of}
                try:
                    if prep:
                        await self.run_batch(files, known_only, prep)
                    else:  # (the settings' own: as before)
                        await self.run_batch(files, known_only)
                finally:
                    stopped = set(self.front)
                    for key, local in copies.items():  # a remote recording the run had: done (or failed) unless stopped
                        if local in files and local not in stopped and key in self.seen:
                            self.handled[key] = self.seen[key][:2]
                    self.front = [self.key_of(p) for p in self.front]
        except Exception as e:
            self.error(f"run: {type(e).__name__}: {e}")
        finally:
            self.in_run = set()
            back = list(dict.fromkeys(self.front + left))  # what a stopped run didn't get to: first in the queue
            self.queue = back + [p for p in self.queue if p not in back]
            self.front = []
            self.publish_load()
            self.wake.set()  # look again right away: more may have arrived meanwhile

    def run_going(self) -> bool:
        return self.run_task is not None and not self.run_task.done()

    async def run_forever(self, once: bool = False) -> None:
        self.inline_lists = once
        while not self.stopping:
            if self.paused and not once:
                self.wake.clear()
                try:
                    await asyncio.wait_for(self.wake.wait(), timeout=self.cfg.watch_interval)
                except asyncio.TimeoutError:
                    pass
                continue
            try:
                ready = await self.scan()
            except Exception as e:  # a vanished share shouldn't end the watch
                self.error(f"scan failed: {type(e).__name__}: {e}")
                ready = []
            self.queue += [r for r in ready if r not in self.queue]
            if self.draining and not self.run_going():
                self.paused, self.draining = True, False
            if self.queue and not self.stopping and not self.run_going() and not self.paused:
                n = int(getattr(self.cfg, "watch_batch_files", 0) or 0)
                batch, self.queue = (self.queue[:n], self.queue[n:]) if n > 0 else (self.queue, [])
                self.in_run = set(batch)
                self.run_task = asyncio.ensure_future(self._runs(batch))
            if once:
                if self.run_going():
                    await self.run_task
                    continue
                if self.settling:  # one pass: what's still being copied or recorded waits for the next one
                    self.log(f"watch: {self.settling} file{'s' * (self.settling != 1)} still changing "
                             f"(taken once unchanged for {self.cfg.watch_settle:.0f}s)")
                break
            self.wake.clear()
            try:
                await asyncio.wait_for(self.wake.wait(), timeout=self.cfg.watch_interval)
            except asyncio.TimeoutError:
                pass
        if self.run_going():  # stopping: the run was asked to stop; wait for it
            try:
                await self.run_task
            except (asyncio.CancelledError, Exception):
                pass

    def poke(self) -> None:
        self.wake.set()

    async def stop(self) -> None:
        self.stopping = True
        self.wake.set()
        await self.stop_run()
        if any(st.get("task") for st in self.remote_state.values()):
            from . import storage as ST
            ST.stop_running("watch-list")

    def status(self) -> Dict[str, Any]:
        run = {k: v for k, v in self.running.items() if k not in ("finished", "list")} if self.running else None
        if run is not None:
            run["suspended"] = self.suspended
        return {"paused": self.paused, "draining": self.draining, "batch": int(getattr(self.cfg, "watch_batch_files", 0) or 0),
                "last_scan": self.last_scan or None, "scanning": self.scanning or None, "settling": self.settling,
                "settling_files": self.settling_files, "queued": len(self.queue), "queued_files": self.queue[:20],
                "queue": self.queue_view(),
                "running": run, "recent": self.recent[:20], "runs": self.runs, "run_logs": self.run_logs[:10],
                "errors": self.errors[-8:], "interval": self.cfg.watch_interval, "settle": self.cfg.watch_settle,
                "elsewhere": [{"file": k, **v} for k, v in list(self.elsewhere.items())[:20]],
                "elsewhere_count": len(self.elsewhere), "folders": self.per_folder,
                "next_scan": (self.last_scan + float(self.cfg.watch_interval)) if self.last_scan else None,
                "fetching": dict(self.fetching) if self.fetching else None,
                "waiting": len(self.waiting), "waiting_files": self.waiting[:20],
                "fetch_failed": [{"file": k, **{x: v[x] for x in ("error", "tries", "next", "at")}}
                                 for k, v in list(self.fetch_failures.items())[-20:]],
                "remote": self.remote_view()}

    def remote_view(self) -> Dict[str, Any]:
        """Each remote folder: when it was listed and will be again, what it has, what its rules left out."""
        out = {}
        for path, st in self.remote_state.items():
            out[path] = {"listed": st.get("listed") or None, "listing": st.get("listing") or None,
                         "files": len(st.get("rows") or {}), "seen": st.get("seen", 0),
                         "skipped": st.get("skipped") or {}, "error": st.get("error") or "",
                         "next": (st.get("listed") or 0) + float(st.get("poll") or 300) if st.get("listed") else None}
        return out


def _remote_path(d: str) -> bool:
    """remote:path (pytts watch gdrive:Recordings), not a folder here."""
    from .storage import looks_remote
    return looks_remote(d)


def _rel(p: Path, root: Path) -> str:
    try:
        return p.relative_to(root).as_posix()
    except ValueError:
        try:
            return p.resolve().relative_to(root.resolve()).as_posix()
        except (ValueError, OSError):
            return p.name


def _inside(child: str, parent: str) -> bool:
    try:
        return Path(child).resolve().is_relative_to(Path(parent).resolve())  # type: ignore[attr-defined]
    except (AttributeError, OSError, ValueError):
        c, p = os.path.abspath(child), os.path.abspath(parent)
        return c.startswith(p.rstrip(os.sep) + os.sep)


def _prune(folder: Path, keep: int) -> None:
    """The newest `keep` run logs stay."""
    try:
        logs = sorted(folder.glob("watch-*.log"), key=lambda p: p.stat().st_mtime, reverse=True)
    except OSError:
        return
    for old in logs[keep:]:
        try:
            old.unlink()
        except OSError:
            pass
