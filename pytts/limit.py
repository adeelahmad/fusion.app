"""How many files this node works on at once. Three things decide it, in order:

- the configured numbers (workers, cpu_workers, translate_workers: Settings, config.yml - each node has its own);
- a schedule, if one is set: rows like "Saturday and Sunday, all day: 10 workers" or "weekdays 22:00-07:00: 6
  workers" - the first row that matches the time now replaces the configured numbers while it lasts;
- a limit set from the app ("Limit workers to 1": the menu bar, Pause > Workers), which caps whatever the others say.

Never more than the node's CPU count: workers, cpu_workers and the files in flight (workers + cpu_workers) are each
capped there, whatever the settings or the schedule say.

Kept in workers.json beside the catalogue, so it holds for a run going now (a run looks every two seconds and narrows
or widens as it goes - up to the most any schedule row allows, which it's sized for: what's under way finishes) and
for the runs after."""

import json
import os
import time
from datetime import datetime
from pathlib import Path
from typing import Any, Dict, List, Optional

DAYS = ("mon", "tue", "wed", "thu", "fri", "sat", "sun")
DAY_NAMES = {"mon": "Monday", "tue": "Tuesday", "wed": "Wednesday", "thu": "Thursday", "fri": "Friday",
             "sat": "Saturday", "sun": "Sunday"}
SHORTHAND = {"weekdays": DAYS[:5], "weekend": DAYS[5:], "weekends": DAYS[5:], "every day": DAYS, "daily": DAYS,
             "all": DAYS}


def path_for(cfg: Any) -> Path:
    db = getattr(cfg, "db", "") or ""
    base = Path(db).expanduser().parent if db else Path(os.environ.get("PYTTS_HOME", "~/.config/pytts")).expanduser()
    return base / "workers.json"


def cpus() -> int:
    """This node's CPU count: the most workers it ever runs at once."""
    return max(1, os.cpu_count() or 1)


def load(cfg: Any) -> Dict[str, Any]:
    try:
        d = json.loads(path_for(cfg).read_text())
        if isinstance(d, dict):
            return d
    except (OSError, ValueError):
        pass
    return {"limit": None}


def _write(cfg: Any, d: Dict[str, Any]) -> Dict[str, Any]:
    p = path_for(cfg)
    p.parent.mkdir(parents=True, exist_ok=True)
    tmp = p.with_suffix(".tmp")
    tmp.write_text(json.dumps(d, indent=1))
    os.replace(tmp, p)
    return d


def limit(cfg: Any) -> Optional[int]:
    v = load(cfg).get("limit")
    try:
        return max(1, int(v)) if v not in (None, "", 0) else None
    except (TypeError, ValueError):
        return None


def save(cfg: Any, value: Optional[int], by: str = "") -> Dict[str, Any]:
    """The limit set from the app (None: as configured, or as the schedule says). The schedule stays."""
    d = load(cfg)
    d.update({"limit": max(1, int(value)) if value else None, "since": time.time(), "by": by})
    return _write(cfg, d)


# --------------------------------------------------------------------------- the schedule
def _minutes(v: Any, what: str) -> int:
    text = str(v or "").strip()
    try:
        h, m = (text.split(":") + ["0"])[:2]
        h, m = int(h), int(m)
    except ValueError:
        raise ValueError(f"{what}: a time like 07:30 (24-hour clock), not {text!r}") from None
    if not (0 <= h <= 24 and 0 <= m < 60) or (h == 24 and m):
        raise ValueError(f"{what}: a time from 00:00 to 24:00, not {text!r}")
    return h * 60 + m


def _days(v: Any) -> List[str]:
    if v in (None, "", []):
        return list(DAYS)
    items = [v] if isinstance(v, str) else list(v)
    out: List[str] = []
    for item in items:
        k = str(item).strip().lower()
        if k in SHORTHAND:
            out += SHORTHAND[k]
            continue
        k = k[:3]
        if k not in DAYS:
            raise ValueError(f"days: mon, tue, wed, thu, fri, sat, sun (or weekdays, weekend), not {item!r}")
        out.append(k)
    return [d for d in DAYS if d in out]


def clean_schedule(rows: Any) -> List[Dict[str, Any]]:
    """Schedule rows as given (from the app or workers.json), checked: [{days, from, to, workers, cpu_workers?,
    label?}]. A row that runs past midnight (22:00 to 06:00) is fine."""
    if rows in (None, ""):
        return []
    if not isinstance(rows, list):
        raise ValueError("schedule: a list of rows like {days: [sat, sun], from: '00:00', to: '24:00', workers: 10}")
    out = []
    for i, r in enumerate(rows, 1):
        if not isinstance(r, dict):
            raise ValueError(f"schedule row {i}: days, from, to and workers")
        start, end = _minutes(r.get("from", "00:00"), f"row {i}: from"), _minutes(r.get("to", "24:00"), f"row {i}: to")
        try:
            workers = int(r.get("workers"))
        except (TypeError, ValueError):
            raise ValueError(f"row {i}: workers is a number (files on the GPU at once)") from None
        if workers < 1:
            raise ValueError(f"row {i}: at least 1 worker (pause pytts to stop work for a while)")
        row: Dict[str, Any] = {"days": _days(r.get("days")), "from": f"{start // 60:02d}:{start % 60:02d}",
                               "to": f"{end // 60:02d}:{end % 60:02d}", "workers": workers}
        if r.get("cpu_workers") not in (None, ""):
            try:
                row["cpu_workers"] = max(0, int(r["cpu_workers"]))
            except (TypeError, ValueError):
                raise ValueError(f"row {i}: cpu_workers is a number") from None
        if r.get("label"):
            row["label"] = str(r["label"])[:60]
        if not row["days"]:
            raise ValueError(f"row {i}: pick at least one day")
        out.append(row)
    return out


def schedule(cfg: Any) -> List[Dict[str, Any]]:
    try:
        return clean_schedule(load(cfg).get("schedule") or [])
    except ValueError:
        return []  # (a hand-edited file that doesn't parse: as configured, and the app says so when it's opened)


def save_schedule(cfg: Any, rows: Any, by: str = "") -> Dict[str, Any]:
    d = load(cfg)
    d.update({"schedule": clean_schedule(rows), "schedule_by": by, "schedule_since": time.time()})
    return _write(cfg, d)


def matches(row: Dict[str, Any], now: datetime) -> bool:
    """Whether a row covers this moment: its days, from its start up to (not including) its end; a row that runs
    past midnight covers the early hours of the day after each of its days."""
    start, end = _minutes(row["from"], "from"), _minutes(row["to"], "to")
    m = now.hour * 60 + now.minute
    today, yesterday = DAYS[now.weekday()], DAYS[(now.weekday() - 1) % 7]
    if start < end:
        return today in row["days"] and start <= m < end
    if start == end:  # all day
        return today in row["days"]
    return (today in row["days"] and m >= start) or (yesterday in row["days"] and m < end)


def active(cfg: Any, now: Optional[datetime] = None) -> Optional[int]:
    """The index of the schedule row in force now (the first that matches), or None."""
    now = now or datetime.now()
    for i, row in enumerate(schedule(cfg)):
        if matches(row, now):
            return i
    return None


def describe(row: Dict[str, Any]) -> str:
    days = row["days"]
    if list(days) == list(DAYS):
        when = "every day"
    elif list(days) == list(DAYS[:5]):
        when = "weekdays"
    elif list(days) == list(DAYS[5:]):
        when = "weekends"
    else:
        when = ", ".join(DAY_NAMES[d][:3] for d in days)
    hours = "all day" if row["from"] == "00:00" and row["to"] in ("24:00", "00:00") else f"{row['from']}-{row['to']}"
    return f"{row.get('label') or when} {hours}"


def planned(cfg: Any, now: Optional[datetime] = None) -> Dict[str, Any]:
    """What the settings and the schedule ask for now, capped at the CPU count."""
    rows = schedule(cfg)
    i = active(cfg, now)
    w, c, t = int(cfg.workers), int(cfg.cpu_workers), int(cfg.translate_workers)
    why = "settings"
    if i is not None:
        w = int(rows[i]["workers"])
        c = int(rows[i].get("cpu_workers", c))
        why = f"schedule: {describe(rows[i])}"
    return _capped({"workers": w, "cpu_workers": c, "translate_workers": t}, why, i)


def _capped(d: Dict[str, Any], why: str, row: Optional[int]) -> Dict[str, Any]:
    n = cpus()
    w, c, t = max(1, d["workers"]), max(0, d["cpu_workers"]), max(0, d["translate_workers"])
    asked = w + c
    w, c, t = min(w, n), min(c, n), min(t, n)
    lanes = min(w + c, n)
    return {"workers": w, "cpu_workers": c, "translate_workers": t, "lanes": lanes, "why": why, "row": row,
            "cpus": n, "capped": asked > lanes or d["workers"] > n or d["cpu_workers"] > n}


def capacity(cfg: Any) -> Dict[str, int]:
    """The most a run may need, for sizing it at its start (its lanes and worker pools): the settings and every
    schedule row, each capped at the CPU count."""
    options = [planned(cfg, None)]
    base = {"workers": int(cfg.workers), "cpu_workers": int(cfg.cpu_workers), "translate_workers": int(cfg.translate_workers)}
    options.append(_capped(base, "settings", None))
    for row in schedule(cfg):
        options.append(_capped({"workers": row["workers"], "cpu_workers": row.get("cpu_workers", base["cpu_workers"]),
                                "translate_workers": base["translate_workers"]}, "schedule", None))
    return {k: max(o[k] for o in options) for k in ("workers", "cpu_workers", "translate_workers", "lanes")}


def effective(cfg: Any, lim: Optional[int] = None, now: Optional[datetime] = None) -> Dict[str, Any]:
    """What a run uses now: the settings or the schedule row in force, capped at the CPU count, then every number
    down to the app's limit when one is set."""
    lim = limit(cfg) if lim is None else lim
    p = planned(cfg, now)
    if not lim:
        return p
    return {**p, "workers": min(p["workers"], lim), "cpu_workers": min(p["cpu_workers"], lim),
            "translate_workers": min(p["translate_workers"], lim) if p["translate_workers"] else 0,
            "lanes": min(p["lanes"], lim), "why": f"limited to {lim} from the app"}


def view(cfg: Any) -> Dict[str, Any]:
    """Everything the app shows about this node's workers."""
    d = load(cfg)
    lim = limit(cfg)
    problem = ""
    try:
        clean_schedule(d.get("schedule") or [])
    except ValueError as e:
        problem = f"workers.json's schedule doesn't read ({e}): as configured until it's saved again"
    eff = effective(cfg, lim)
    return {"limit": lim, "since": d.get("since") if lim else None, "by": d.get("by") if lim else None,
            "configured": {"workers": int(cfg.workers), "cpu_workers": int(cfg.cpu_workers),
                           "translate_workers": int(cfg.translate_workers)},
            "schedule": schedule(cfg), "active": eff.get("row"), "now": eff, "cpus": cpus(), "problem": problem}


class Resizable:
    """A semaphore whose size can change while it's held: narrowing waits for those inside to come out."""

    def __init__(self, size: int):
        import asyncio
        self.size = max(1, int(size))
        self.used = 0
        self.cond = asyncio.Condition()

    async def __aenter__(self):
        async with self.cond:
            await self.cond.wait_for(lambda: self.used < self.size)
            self.used += 1
        return self

    async def __aexit__(self, *exc):
        async with self.cond:
            self.used -= 1
            self.cond.notify_all()

    async def resize(self, size: int) -> None:
        async with self.cond:
            self.size = max(1, int(size))
            self.cond.notify_all()
