"""One pause for a node's work: watched runs (transcription), sending recordings to other nodes, and copies
to the default store. Two ways to pause:

- finish: what's in progress finishes - the files a run is on, the recording being sent, the copy going -
  and nothing new starts.
AI calls wait too (those going finish), except a chat's: someone's waiting on it.

- now: it all stops where it is. A run's processes are stopped (Resume carries them on from the same place,
  their memory kept); a send stops (it carries on from what the other node has of it); a copy stops (it's
  copied again).

Resume starts everything again. A pause outlasts a restart (it's kept in paused.json beside the catalogue):
pytts starts paused, and Resume is still what ends it. Other nodes can pause and resume this one over the
node connection (they're the nodes it trusts: they already share its catalogue).
"""

import asyncio
import json
import os
import sqlite3
import time
from pathlib import Path
from typing import Any, Dict, List, Optional

from .logs import log

MODES = ("finish", "now")


def state_file(cfg: Any) -> Path:
    return Path(str(cfg.db)).expanduser().parent / "paused.json"


def load(cfg: Any) -> Optional[Dict[str, Any]]:
    try:
        d = json.loads(state_file(cfg).read_text())
    except (OSError, ValueError):
        return None
    return d if isinstance(d, dict) and d.get("mode") in MODES else None


def save(cfg: Any, state: Optional[Dict[str, Any]]) -> None:
    p = state_file(cfg)
    try:
        if state is None:
            p.unlink(missing_ok=True)
            return
        p.parent.mkdir(parents=True, exist_ok=True)
        tmp = p.with_name(p.name + ".tmp")
        tmp.write_text(json.dumps(state))
        os.replace(tmp, p)
    except OSError as e:  # the pause still holds until pytts restarts
        log.warning("pause: couldn't keep it in %s: %s", p, e)


def catalogue_free(db: str, wait: float = 1.0) -> bool:
    """Whether the catalogue's write lock can be had (taken and let go at once)."""
    try:
        con = sqlite3.connect(str(db), timeout=wait, isolation_level=None)
    except sqlite3.Error:
        return True
    try:
        con.execute("BEGIN IMMEDIATE")
        con.execute("ROLLBACK")
        return True
    except sqlite3.OperationalError:
        return False
    finally:
        con.close()


class Pausing:
    """This node's pause, held over the watcher, the sender and the copier (as they are, and as they start)."""

    def __init__(self, server: Any):
        self.s = server
        self.state: Optional[Dict[str, Any]] = load(server.cfg)
        if self.state:
            log.info("pause: this node's work is paused (since %s, %s); Resume ends it",
                     time.strftime("%Y-%m-%d %H:%M", time.localtime(self.state.get("since") or 0)),
                     self.state.get("by") or "from the app")

    @property
    def active(self) -> bool:
        return self.state is not None

    # ------------------------------------------------------------------ what it holds
    def going(self) -> List[str]:
        """What's still at work: finishing (a pause to finish) or stopped where it is (a pause now)."""
        out = []
        w = getattr(self.s, "watcher", None)
        if w is not None and w.run_going():
            n = len(getattr(w, "in_run", ()) or ())
            what = f"a transcription run ({n} file{'s' * (n != 1)})" if n else "a transcription run"
            out.append(f"{what}, stopped where it is" if w.suspended else what)
        snd = getattr(self.s, "sender", None)
        if snd is not None and snd.current:
            out.append(f"sending {Path(snd.current['path']).name} to {snd.current['peer']}")
        cp = getattr(self.s, "copier", None)
        if cp is not None and cp.copying:
            out.append(f"copying {cp.copying} to the default store")
        return out

    def status(self) -> Dict[str, Any]:
        if not self.state:
            return {"paused": False}
        going = self.going()
        still = [g for g in going if not g.endswith("stopped where it is")]  # finishing, not held
        w = getattr(self.s, "watcher", None)
        return {"paused": True, "mode": self.state["mode"], "since": self.state.get("since"),
                "by": self.state.get("by") or "", "state": "pausing" if still else "paused", "going": going,
                "queued": len(getattr(w, "queue", ()) or ()) if w is not None else 0}

    # ------------------------------------------------------------------ pause / resume
    async def pause(self, mode: str = "finish", by: str = "") -> Dict[str, Any]:
        if mode not in MODES:
            raise ValueError("a pause either finishes what's in progress (finish) or stops it all now (now)")
        if self.state and self.state["mode"] == "now" and mode == "finish":
            return self.status()  # stopped already: a gentler pause changes nothing
        self.state = {"mode": mode, "since": (self.state or {}).get("since") or time.time(), "by": by}
        save(self.s.cfg, self.state)
        log.info("pause: %s (%s)", "finishing what's in progress, then paused" if mode == "finish" else
                 "stopped where it is", by or "from the app")
        from .llmgate import GATE
        GATE.pause(True)  # AI calls: those going finish, the rest wait (a chat still goes: someone's waiting)
        await self.hold()
        self._tell()
        return self.status()

    async def resume(self, by: str = "") -> Dict[str, Any]:
        was = self.state
        self.state = None
        save(self.s.cfg, None)
        from .llmgate import GATE
        GATE.pause(False)
        w = getattr(self.s, "watcher", None)
        if w is not None:
            w.resume()  # (a run stopped where it was carries on)
        for x in (getattr(self.s, "sender", None), getattr(self.s, "copier", None)):
            if x is not None:
                x.resume()
        if was:
            log.info("pause: resumed (%s)", by or "from the app")
        self._tell()
        return self.status()

    async def hold(self) -> None:
        """Hold the workers to the pause: at once (pause), and again when one starts (a watcher, sending,
        copying started while paused starts paused)."""
        if not self.state:
            return
        now = self.state["mode"] == "now"
        w = getattr(self.s, "watcher", None)
        if w is not None:
            if now:
                w.pause()  # no looks, no new runs
                if w.run_going() and not w.suspended:
                    await self._stop_where_it_is(w)
            elif w.run_going():
                if not w.draining and not w.paused:
                    await w.drain_run(then_pause=True)  # the files it's on finish; the rest wait in the queue
            else:
                w.pause()
        for x in (getattr(self.s, "sender", None), getattr(self.s, "copier", None)):
            if x is not None:
                x.pause(now)

    async def _stop_where_it_is(self, w: Any) -> None:
        """Stop the run's processes where they are - but never in the middle of writing to the catalogue (a run
        stopped holding the write lock would hold up every other writer, "database is locked"): it's let go
        on a moment and stopped again; if it can't be stopped clear of a write, it's stopped for good instead
        (what it hadn't finished waits in the queue)."""
        for _ in range(5):
            if not w.suspend_run():  # can't stop processes here (Windows)
                break
            await asyncio.sleep(0.2)
            if await asyncio.to_thread(catalogue_free, self.s.cfg.db):
                return
            w.resume_run()
            await asyncio.sleep(0.3)
        log.info("pause: the run couldn't be stopped where it was; it's stopped, its files wait in the queue")
        await w.kill_run()

    def _tell(self) -> None:
        bus = getattr(self.s, "bus", None)
        if bus is not None:
            bus.publish({"type": "pause", "status": self.status()})
