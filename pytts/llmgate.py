"""Every call to the AI from this pytts process goes through one gate:

- how many at once (ai_concurrent) and how many start a minute (ai_per_minute); the rest wait their turn, in
  order - a question someone is waiting on (a chat, an archive question) ahead of work started from a page
  (summaries, fixes, profiles), and that ahead of work that runs on its own (indexing);
- a call that fails in a way trying again can mend - the server busy or rate-limiting (429, 5xx), not
  reachable, the answer cut off, no complete answer in ai_call_timeout seconds (it's given up: "auto fail") -
  waits and tries again, longer each time (2 s, 4 s, 8 s ... up to ai_backoff_max, or as long as the server
  asks), ai_retries times, or without end with ai_retry_forever;
- a call that can't succeed (a bad key, a model the server doesn't have, a request it refuses) fails at once.

While a call waits its turn or to try again, the job it's part of hears so (its progress says "Waiting for
the AI: 2 ahead" / "The AI server is busy (429): trying again in 30 s"); a cancelled job's call stops
waiting. The gate keeps what's going, waiting and failing for the System page, where waits can be cut short.
"""

import contextvars
import itertools
import random
import threading
import time
from collections import deque
from dataclasses import dataclass, field
from typing import Any, Callable, Deque, Dict, List, Optional

PRIORITY = {"interactive": 0, "normal": 1, "background": 2}
NAMES = {0: "someone's waiting", 1: "started from a page", 2: "in the background"}


@dataclass
class Caller:
    """Who's asking (set for a job, read in its worker threads): what for, how urgent, where to tell."""
    what: str = ""
    priority: str = "normal"
    note: Optional[Callable[[Dict[str, Any]], None]] = None  # events for the job (callable from any thread)
    cancelled: threading.Event = field(default_factory=threading.Event)
    retries: Optional[int] = None  # tries again at most this often, whatever's set (a connection test: 0)


CALLER: "contextvars.ContextVar[Optional[Caller]]" = contextvars.ContextVar("pytts_ai_caller", default=None)


@dataclass
class Ticket:
    id: int
    what: str
    kind: str                # chat | embed
    priority: int
    caller: Optional[Caller]
    queued: float            # when it asked (time.time())
    state: str = "waiting"   # waiting | running | retrying
    started: float = 0.0
    tries: int = 0           # failed tries so far
    next_try: float = 0.0
    error: str = ""
    now: threading.Event = field(default_factory=threading.Event)  # cut a wait to try again short

    def view(self) -> Dict[str, Any]:
        return {"id": self.id, "what": self.what, "kind": self.kind, "priority": NAMES.get(self.priority, ""),
                "state": self.state, "queued": self.queued, "started": self.started or None, "tries": self.tries,
                "next_try": self.next_try or None, "error": self.error}


class Cancelled(Exception):
    pass


class Gate:
    def __init__(self) -> None:
        self.cv = threading.Condition()
        self.waiting: List[Ticket] = []
        self.running: Dict[int, Ticket] = {}
        self.retrying: Dict[int, Ticket] = {}
        self.starts: Deque[float] = deque()       # when calls started, this last minute
        self.ids = itertools.count(1)
        self.concurrent, self.per_minute = 2, 0
        self.retries, self.forever = 5, False
        self.backoff_max, self.call_timeout = 300.0, 900.0
        self.paused = False                       # (this node paused: only calls someone waits on go)
        self.done = self.failed = self.retried = 0
        self.recent: Deque[Dict[str, Any]] = deque(maxlen=40)

    # ------------------------------------------------------------------ settings
    def configure(self, cfg: Any) -> None:
        def num(name: str, default: float) -> float:
            try:
                return float(getattr(cfg, name, default))
            except (TypeError, ValueError):
                return default
        with self.cv:
            self.concurrent = max(0, int(num("ai_concurrent", 2)))
            self.per_minute = max(0, int(num("ai_per_minute", 0)))
            self.retries = max(0, int(num("ai_retries", 5)))
            self.forever = bool(getattr(cfg, "ai_retry_forever", False))
            self.backoff_max = max(0.01, num("ai_backoff_max", 300))
            self.call_timeout = max(0.0, num("ai_call_timeout", 900))
            self.cv.notify_all()

    # ------------------------------------------------------------------ a call
    def run(self, fn: Callable[[Ticket], Any], what: str = "", kind: str = "chat",
            on_retry: Optional[Callable[[], None]] = None) -> Any:
        """fn(ticket) makes the call once; LLMErrors it raises with .retryable are tried again."""
        from .llm import LLMError
        caller = CALLER.get()
        base = caller.what if caller and caller.what else ""
        name = f"{base}: {what}" if base and what else base or what or ("an answer" if kind == "chat" else "embeddings")
        t = Ticket(next(self.ids), name, kind, PRIORITY.get(caller.priority if caller else "normal", 1), caller,
                   time.time())
        began = time.monotonic()
        try:
            while True:
                self._enter(t)
                try:
                    out = fn(t)
                except LLMError as e:
                    self._leave(t)
                    if not getattr(e, "retryable", False):
                        raise
                    t.tries += 1
                    own = caller.retries if caller is not None and caller.retries is not None else None
                    if own is not None and t.tries > own:
                        raise
                    if own is None and not self.forever and t.tries > self.retries:
                        raise LLMError(f"{e} - gave up after {t.tries} {'try' if t.tries == 1 else 'tries'} "
                                       f"(ai_retries: {self.retries}; ai_retry_forever keeps trying)",
                                       getattr(e, "status", 0)) from None
                    if on_retry is not None:
                        on_retry()
                    self._back_off(t, e)
                    continue
                except BaseException:
                    self._leave(t)
                    raise
                self._leave(t)
                self._finished(t, began, "")
                return out
        except Cancelled:
            self._finished(t, began, "cancelled")
            raise LLMError("cancelled") from None
        except BaseException as e:
            self._finished(t, began, str(e) or type(e).__name__)
            raise

    def _cancelled(self, t: Ticket) -> bool:
        return bool(t.caller and t.caller.cancelled.is_set())

    def _ahead(self, t: Ticket) -> int:
        return sum(1 for o in self.waiting if (o.priority, o.id) < (t.priority, t.id))

    def _rate_wait(self) -> float:
        if not self.per_minute:
            return 0.0
        now = time.monotonic()
        while self.starts and now - self.starts[0] >= 60:
            self.starts.popleft()
        return 0.0 if len(self.starts) < self.per_minute else 60 - (now - self.starts[0])

    def _note(self, t: Ticket, ev: Dict[str, Any]) -> None:
        note = t.caller.note if t.caller else None
        if note is not None:
            try:
                note(ev)
            except Exception:
                pass

    def _enter(self, t: Ticket) -> None:
        told: Optional[tuple] = None
        with self.cv:
            t.state, t.next_try = "waiting", 0.0
            self.waiting.append(t)
            try:
                while True:
                    if self._cancelled(t):
                        raise Cancelled()
                    ahead = self._ahead(t)
                    room = not self.concurrent or len(self.running) < self.concurrent
                    rate = self._rate_wait()
                    held = self.paused and t.priority > 0
                    if not held and not ahead and room and rate <= 0:
                        self.waiting.remove(t)
                        t.state, t.started = "running", time.time()
                        self.running[t.id] = t
                        self.starts.append(time.monotonic())
                        return
                    why = ("paused" if held else "ahead" if ahead or not room else "rate", ahead, len(self.running))
                    if why != told:
                        told = why
                        self._note(t, {"type": "ai.waiting", "ahead": ahead, "going": len(self.running),
                                       "paused": held, "rate": rate > 0, "per_minute": self.per_minute})
                    self.cv.wait(timeout=min(1.0, rate) if rate > 0 else 1.0)
            except BaseException:
                if t in self.waiting:
                    self.waiting.remove(t)
                self.cv.notify_all()
                raise

    def _leave(self, t: Ticket) -> None:
        with self.cv:
            self.running.pop(t.id, None)
            t.state = "done"
            self.cv.notify_all()

    def _back_off(self, t: Ticket, e: Exception) -> None:
        from .logs import log
        asked = getattr(e, "retry_after", None)
        if asked:
            wait = min(float(asked), 3600.0)  # (as long as the server asks, within reason)
        else:
            wait = min(self.backoff_max, 2.0 * 2 ** (t.tries - 1)) * random.uniform(0.85, 1.15)
        with self.cv:
            t.state, t.error, t.next_try = "retrying", str(e), time.time() + wait
            self.retrying[t.id] = t
            self.retried += 1
        of = "" if self.forever else f" of {self.retries + 1}"
        log.info("AI: %s: %s - trying again in %.0f s (try %d%s)", t.what, e, wait, t.tries + 1, of)
        self._note(t, {"type": "ai.retry", "in": round(wait), "try": t.tries + 1, "of": None if self.forever else self.retries + 1,
                       "why": str(e)[:200]})
        end = time.monotonic() + wait
        try:
            while not t.now.is_set():
                left = end - time.monotonic()
                if left <= 0:
                    break
                if self._cancelled(t):
                    raise Cancelled()
                t.now.wait(min(left, 1.0))
        finally:
            t.now.clear()
            with self.cv:
                self.retrying.pop(t.id, None)

    def _finished(self, t: Ticket, began: float, error: str) -> None:
        with self.cv:
            if error:
                self.failed += 1
            else:
                self.done += 1
            self.recent.appendleft({"what": t.what, "kind": t.kind, "at": time.time(), "took": round(time.monotonic() - began, 1),
                                    "tries": t.tries + 1, "error": error[:300]})

    # ------------------------------------------------------------------ the System page
    def try_now(self, ticket: Optional[int] = None) -> int:
        """Cut the waits to try again short (one, or all); how many."""
        with self.cv:
            ts = [t for t in self.retrying.values() if ticket is None or t.id == ticket]
        for t in ts:
            t.now.set()
        return len(ts)

    def cancel(self, ticket: int) -> bool:
        """A call still waiting (its turn, or to try again) stops waiting and fails ("cancelled")."""
        with self.cv:
            t = next((x for x in self.waiting + list(self.retrying.values()) if x.id == ticket), None)
            if t is None:
                return False
            if t.caller is None:
                t.caller = Caller(what=t.what)
            t.caller.cancelled.set()
            t.now.set()
            self.cv.notify_all()
            return True

    def pause(self, on: bool) -> None:
        with self.cv:
            self.paused = on
            self.cv.notify_all()

    def view(self) -> Dict[str, Any]:
        with self.cv:
            waiting = sorted(self.waiting, key=lambda t: (t.priority, t.id))
            return {"concurrent": self.concurrent, "per_minute": self.per_minute, "retries": self.retries,
                    "forever": self.forever, "backoff_max": self.backoff_max, "call_timeout": self.call_timeout,
                    "paused": self.paused, "running": [t.view() for t in self.running.values()],
                    "waiting": [t.view() for t in waiting],
                    "retrying": [t.view() for t in sorted(self.retrying.values(), key=lambda t: t.next_try)],
                    "started_last_minute": len([s for s in self.starts if time.monotonic() - s < 60]),
                    "done": self.done, "failed": self.failed, "retried": self.retried, "recent": list(self.recent)}


GATE = Gate()
