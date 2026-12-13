"""Progress: one shared State the pipeline updates, and three ways to show it.

  live   rich live view (TTY): overall bar in hours of audio, x-realtime, ETA, one row per busy lane
         (stage + whisper.cpp's own percentage), translation queue, system vitals
  plain  per-file lines + a status line every 30 s (no TTY: nohup, logs)
  json   JSON lines on stdout: file / progress / vitals / log / summary events (--json)
"""

import json
import sys
import time
from collections import deque
from dataclasses import dataclass, field
from typing import Any, Deque, Dict, Optional, Tuple

from .vitals import summary_line


def dur(seconds: Optional[float]) -> str:
    if seconds is None or seconds != seconds or seconds == float("inf"):
        return "?"
    s = int(max(0, seconds))
    h, rem = divmod(s, 3600)
    m, s = divmod(rem, 60)
    return f"{h}h{m:02d}m" if h else f"{m}m{s:02d}s"


@dataclass
class Lane:
    file: str = ""
    stage: str = ""
    frac: Optional[float] = None
    audio_s: float = 0.0
    since: float = field(default_factory=time.time)


class State:
    """Everything the progress views show. Audio-seconds are the unit of work, so a 2 h file
    counts 240x a 30 s voice note and the ETA means something."""

    def __init__(self, total_files: int):
        self.started = time.time()
        self.total_files = total_files
        self.counts = {"ok": 0, "skipped": 0, "no speech": 0, "english": 0, "deferred": 0, "voices": 0, "failed": 0}
        self.reused = 0                 # of those, done as another file before: its transcript reused
        self.finished = 0
        self.audio_total = 0.0          # media seconds of the files that need work (grows as durations arrive)
        self.audio_known = 0            # files whose duration is in audio_total
        self.audio_done = 0.0
        self.lanes: Dict[int, Lane] = {}
        self.translate_running = 0
        self.translate_waiting = 0
        self.vitals: Dict[str, Any] = {}
        self.history: Deque[Tuple[float, float]] = deque(maxlen=600)
        self.stopping = ""

    def lane(self, key: int, file: str = "", stage: str = "", frac: Optional[float] = None,
             audio_s: Optional[float] = None) -> None:
        cur = self.lanes.get(key)
        if cur is None or (file and cur.file != file):
            cur = self.lanes[key] = Lane(file=file)
        if stage:
            cur.stage = stage
        cur.frac = frac
        if audio_s is not None:
            cur.audio_s = audio_s

    def clear(self, key: int) -> None:
        self.lanes.pop(key, None)

    def done_effective(self) -> float:
        partial = sum((l.frac or 0.0) * l.audio_s for l in self.lanes.values() if l.stage.startswith("whisper"))
        return self.audio_done + partial

    def rate(self) -> Optional[float]:
        """Media seconds per wall second over the last ~5 minutes (x realtime)."""
        now, done = time.time(), self.done_effective()
        self.history.append((now, done))
        while len(self.history) > 2 and now - self.history[0][0] > 300:
            self.history.popleft()
        t0, d0 = self.history[0]
        if now - t0 < 5 or done <= d0:
            elapsed = now - self.started
            return done / elapsed if elapsed > 5 and done > 0 else None
        return (done - d0) / (now - t0)

    def snapshot(self) -> Dict[str, Any]:
        r = self.rate()
        left = max(0.0, self.audio_total - self.done_effective())
        return {"files_done": self.finished, "files_total": self.total_files, "counts": dict(self.counts),
                "reused": self.reused,
                "audio_done_h": round(self.done_effective() / 3600, 3), "audio_total_h": round(self.audio_total / 3600, 3),
                "x_realtime": round(r, 2) if r else None, "eta_s": round(left / r) if r else None,
                "elapsed_s": round(time.time() - self.started), "lanes": [
                    {"file": l.file, "stage": l.stage, "pct": None if l.frac is None else round(l.frac * 100)}
                    for l in self.lanes.values()], "translating": self.translate_running,
                "translation_queue": self.translate_waiting}


class Reporter:
    def __init__(self, state: State, quiet: bool = False):
        self.state, self.quiet = state, quiet

    def start(self) -> None: ...
    def stop(self) -> None: ...
    def tick(self) -> None: ...
    def vitals(self, sample: Dict[str, Any]) -> None:
        self.state.vitals = sample

    def file(self, rec: Dict[str, Any]) -> None:
        if (rec["kind"] == "skipped" and not rec.get("audio_seconds")) or (self.quiet and rec["kind"] != "failed"):
            return  # plain skips are noise; a skipped file whose voices were just indexed is shown
        self.line(f"{rec['status'][:72]:72s} {rec['seconds']:7.1f}s  {rec['file']}")

    def line(self, msg: str) -> None:
        try:
            print(msg, file=sys.stderr, flush=True)
        except (OSError, ValueError):
            pass

    def log(self, msg: str) -> None:
        self.line(msg)

    def summary(self, data: Dict[str, Any]) -> None: ...


class PlainReporter(Reporter):
    def __init__(self, state: State, quiet: bool = False):
        super().__init__(state, quiet)
        self.last = time.time()  # first status line after 30 s, not an empty one at the start

    def tick(self) -> None:
        if time.time() - self.last >= 30:
            self.last = time.time()
            s = self.state.snapshot()
            self.line(f"[{dur(s['elapsed_s'])}] {s['files_done']}/{s['files_total']} files · "
                      f"{s['audio_done_h']:.2f}/{s['audio_total_h']:.2f} h · "
                      f"{(s['x_realtime'] or 0):.1f}x · ETA {dur(s['eta_s'])} · {summary_line(self.state.vitals)}")


class JsonReporter(Reporter):
    def __init__(self, state: State, quiet: bool = False):
        super().__init__(state, quiet)
        self.last = 0.0

    def emit(self, event: str, data: Dict[str, Any]) -> None:
        try:
            print(json.dumps({"event": event, **data}, ensure_ascii=False, default=str), flush=True)
        except (OSError, ValueError):
            pass

    def file(self, rec: Dict[str, Any]) -> None:
        self.emit("file", rec)

    def log(self, msg: str) -> None:
        self.emit("log", {"message": msg})

    def vitals(self, sample: Dict[str, Any]) -> None:
        super().vitals(sample)

    def tick(self) -> None:
        if time.time() - self.last >= 10:
            self.last = time.time()
            self.emit("progress", {**self.state.snapshot(), "vitals": self.state.vitals})

    def summary(self, data: Dict[str, Any]) -> None:
        self.emit("summary", data)


class LiveReporter(Reporter):
    def __init__(self, state: State, quiet: bool = False):
        super().__init__(state, quiet)
        from rich.console import Console
        from rich.live import Live
        self.console = Console(stderr=True, highlight=False)
        self.live = Live(console=self.console, refresh_per_second=4, transient=True, get_renderable=self.render)

    def start(self) -> None:
        self.live.start()

    def stop(self) -> None:
        try:
            self.live.stop()
        except Exception:
            pass

    def line(self, msg: str) -> None:
        try:
            self.console.print(msg, markup=False, highlight=False, soft_wrap=True)
        except (OSError, ValueError):
            pass

    def render(self):
        from rich.console import Group
        from rich.progress_bar import ProgressBar
        from rich.table import Table
        from rich.text import Text
        st = self.state
        s = st.snapshot()
        c = st.counts
        head = Text.assemble(
            ("pytts ", "bold"), f"{s['files_done']}/{s['files_total']} files · ",
            (f"{s['audio_done_h']:.2f}", "bold"), f"/{s['audio_total_h']:.2f} h audio",
            (f"{'' if st.audio_known >= st.total_files else '+'}", "dim"), " · ",
            (f"{(s['x_realtime'] or 0):.1f}x" if s["x_realtime"] else "measuring", "cyan"), " · ETA ",
            (dur(s["eta_s"]), "bold cyan"), f" · {dur(s['elapsed_s'])} elapsed")
        counts = Text.assemble(
            ("ok ", "green"), str(c["ok"]), *(((f" ({st.reused} reused)", "dim"),) if st.reused else ()), "  ",
            ("skipped ", "dim"), str(c["skipped"]), "  ",
            ("no speech ", "yellow"), str(c["no speech"]), "  ", ("english ", "magenta"), str(c["english"]), "  ",
            ("deferred ", "magenta"), str(c["deferred"]), "  ",
            *((("voices only ", "blue"), str(c["voices"]), "  ") if c.get("voices") else ()), ("failed ", "red"), str(c["failed"]))
        total = max(st.audio_total, 1e-9)
        bar = ProgressBar(total=100, completed=min(100.0, 100 * st.done_effective() / total) if st.audio_total else 0,
                          width=None)
        lanes = Table.grid(padding=(0, 1), expand=True)
        lanes.add_column(width=12, style="cyan", no_wrap=True)
        lanes.add_column(ratio=1, no_wrap=True, overflow="ellipsis")
        lanes.add_column(width=22, no_wrap=True)
        lanes.add_column(width=7, justify="right", style="dim")
        lanes.add_column(width=7, justify="right", style="dim")
        for key in sorted(st.lanes):
            l = st.lanes[key]
            if l.frac is not None:
                filled = int(round(l.frac * 14))
                prog = Text.assemble(("█" * filled, "green"), ("░" * (14 - filled), "dim"), f" {l.frac * 100:3.0f}%")
            else:
                prog = Text("")
            lanes.add_row(l.stage[:12], l.file, prog, dur(l.audio_s) if l.audio_s else "", dur(time.time() - l.since))
        rows = [head, counts, bar, lanes]
        if st.translate_running or st.translate_waiting:
            rows.append(Text(f"translate    {st.translate_running} running · {st.translate_waiting} waiting", style="dim"))
        if st.vitals:
            v = st.vitals
            hot = v.get("throttle") or v.get("thermal") in ("serious", "critical")
            rows.append(Text(summary_line(v), style="bold red" if hot else
                             ("yellow" if v.get("thermal") == "fair" else "dim")))
        if st.stopping:
            rows.append(Text(st.stopping, style="bold yellow"))
        return Group(*rows)


def make_reporter(state: State, json_mode: bool, quiet: bool) -> Reporter:
    if json_mode:
        return JsonReporter(state, quiet)
    if sys.stderr.isatty():
        try:
            import rich  # noqa: F401
            return LiveReporter(state, quiet)
        except ImportError:
            pass
    return PlainReporter(state, quiet)
