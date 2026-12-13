"""Which files a run takes: discovery under the inputs, ignore globs, and the date / size / duration
filters. Everything here is cheap (names and stat) except the duration and recording-date filters,
which need each file's media info: that comes from the catalogue when it already has the file, else
from ffprobe, a few files at a time."""

import asyncio
import datetime as _dt
import json
import os
import re
import time
from pathlib import Path
from typing import Any, Callable, Dict, Iterator, List, Optional, Sequence, Set, Tuple

DATE_FIELDS = ("created", "modified", "recorded")
IGNORE_FILE = ".pyttsignore"
Counts = Dict[str, int]  # reason -> files left out ("ignored", "size", "date", "duration")

_UNITS_S = {"s": 1, "sec": 1, "secs": 1, "second": 1, "seconds": 1, "m": 60, "min": 60, "mins": 60,
            "minute": 60, "minutes": 60, "h": 3600, "hr": 3600, "hrs": 3600, "hour": 3600, "hours": 3600,
            "d": 86400, "day": 86400, "days": 86400, "w": 604800, "wk": 604800, "week": 604800,
            "weeks": 604800, "mo": 2629746, "mon": 2629746, "month": 2629746, "months": 2629746,
            "y": 31556952, "yr": 31556952, "year": 31556952, "years": 31556952}
_SIZE = {"": 1, "b": 1, "k": 1e3, "kb": 1e3, "m": 1e6, "mb": 1e6, "g": 1e9, "gb": 1e9, "t": 1e12, "tb": 1e12,
         "kib": 1024, "mib": 1024 ** 2, "gib": 1024 ** 3, "tib": 1024 ** 4}


# --------------------------------------------------------------------------- #
# Values
# --------------------------------------------------------------------------- #
def parse_size(text: str) -> int:
    """'500k', '20MB', '1.5G', '2GiB', '123' (bytes) -> bytes. k/M/G are powers of 1000 (as Finder shows)."""
    m = re.fullmatch(r"\s*([\d.]+)\s*([a-zA-Z]*)\s*", str(text))
    if not m or m[2].lower() not in _SIZE:
        raise ValueError(f"size {text!r}: use e.g. 500k, 20MB, 1.5G")
    return int(float(m[1]) * _SIZE[m[2].lower()])


def parse_seconds(text: str, default_unit: str = "s") -> float:
    """'90', '90s', '5m', '1.5h', '2h30m', '1:30:00', '45:10' -> seconds. Bare numbers use default_unit."""
    t = str(text).strip().lower()
    if re.fullmatch(r"\d+(:\d{1,2}){1,2}(\.\d+)?", t):
        parts = [float(p) for p in t.split(":")]
        return sum(p * 60 ** i for i, p in enumerate(reversed(parts)))
    if re.fullmatch(r"[\d.]+", t):
        return float(t) * _UNITS_S[default_unit]
    pieces = re.findall(r"([\d.]+)\s*([a-z]+)", t)
    if not pieces or re.sub(r"[\d.]+\s*[a-z]+", "", t).strip():
        raise ValueError(f"duration {text!r}: use e.g. 90s, 5m, 1.5h, 2h30m, 1:30:00")
    total = 0.0
    for num, unit in pieces:
        if unit not in _UNITS_S:
            raise ValueError(f"duration {text!r}: unknown unit {unit!r}")
        total += float(num) * _UNITS_S[unit]
    return total


def parse_when(text: str, now: Optional[float] = None) -> float:
    """A point in time (epoch seconds): '2024-03-01', '2024-03-01 14:30', '2024-03-01T14:30:00',
    'today', 'yesterday', or an age like '30d' / '6mo' / '1y' (that long ago). Local time."""
    now = time.time() if now is None else now
    t = str(text).strip()
    low = t.lower()
    midnight = _dt.datetime.fromtimestamp(now).replace(hour=0, minute=0, second=0, microsecond=0)
    if low == "today":
        return midnight.timestamp()
    if low == "yesterday":
        return (midnight - _dt.timedelta(days=1)).timestamp()
    if low == "now":
        return now
    if re.fullmatch(r"\d{4}-\d{2}-\d{2}([ t]\d{1,2}:\d{2}(:\d{2})?)?", low):
        d = _dt.datetime.fromisoformat(t.replace("t", "T").replace("T", " "))
        return d.timestamp()
    if re.fullmatch(r"\d{4}-\d{2}", low):
        return _dt.datetime.fromisoformat(t + "-01").timestamp()
    if re.fullmatch(r"\d{4}", low):
        return _dt.datetime(int(low), 1, 1).timestamp()
    try:
        return now - parse_seconds(t, default_unit="d")
    except ValueError:
        raise ValueError(f"date {text!r}: use e.g. 2024-03-01, '2024-03-01 14:30', today, or an age like 30d / "
                         "6mo / 1y") from None


def parse_media_date(value: Any) -> Optional[float]:
    """A container's creation tag ('2023-05-02T10:11:12.000000Z', '2023-05-02 10:11:12', '2023') -> epoch."""
    if not value:
        return None
    s = str(value).strip()
    try:
        d = _dt.datetime.fromisoformat(s.replace("Z", "+00:00").replace(" ", "T", 1) if "T" not in s and " " in s
                                       else s.replace("Z", "+00:00"))
        return d.timestamp()
    except ValueError:
        pass
    m = re.match(r"(\d{4})(?:[-:/](\d{2}))?(?:[-:/](\d{2}))?", s)
    if m:
        try:
            return _dt.datetime(int(m[1]), int(m[2] or 1), int(m[3] or 1)).timestamp()
        except ValueError:
            return None
    return None


def file_date(st: os.stat_result, field: str) -> float:
    """created: birth time where the OS keeps one (macOS, Windows), else modification time."""
    if field == "created":
        birth = getattr(st, "st_birthtime", None)
        if birth:
            return float(birth)
    return st.st_mtime


# --------------------------------------------------------------------------- #
# Ignore globs
# --------------------------------------------------------------------------- #
def _glob_regex(pattern: str) -> str:
    """Glob -> regex body: ** spans folders, * and ? stay inside one name, [..] is a class."""
    out, i, n = [], 0, len(pattern)
    while i < n:
        c = pattern[i]
        if c == "*":
            if pattern[i:i + 3] == "**/":
                out.append("(?:.*/)?")
                i += 3
                continue
            if pattern[i:i + 2] == "**":
                out.append(".*")
                i += 2
                continue
            out.append("[^/]*")
        elif c == "\\" and i + 1 < n and pattern[i + 1] in "*?[]#!\\":  # (gitignore's escapes: \# \! \*)
            out.append(re.escape(pattern[i + 1]))
            i += 2
            continue
        elif c == "?":
            out.append("[^/]")
        elif c == "[":
            j = pattern.find("]", i + 1)
            if j == -1:
                out.append(re.escape(c))
            else:
                body = pattern[i + 1:j]
                if body.startswith("!"):
                    body = "^" + body[1:]
                out.append(f"[{body}]")
                i = j
        else:
            out.append(re.escape(c))
        i += 1
    return "".join(out)


class Ignore:
    """gitignore-style globs, case-insensitive. A pattern without a slash matches a file or folder
    name at any depth (`*.tmp`, `Backups.backupdb`); one with a slash matches the path under the
    input folder (`2019/**`, `**/WhatsApp Audio/*.opus`); one starting with / is anchored there, or
    is an absolute path (`/Volumes/Disk/junk`). A trailing slash matches folders only (`cache/`).
    An ignored folder is not entered. `!pattern` brings back what an earlier pattern left out."""

    def __init__(self, patterns: Sequence[str] = ()):
        self.rules: List[Tuple[bool, bool, bool, Any, Any]] = []  # (negate, dir_only, by_name, rel_rx, abs_rx)
        for raw in patterns:
            self.add(raw)

    def add(self, raw: str) -> None:
        p = str(raw).strip()
        if not p or p.startswith("#"):
            return
        negate = p.startswith("!")
        p = os.path.expanduser(p[1:] if negate else p)
        if p.startswith(("\\#", "\\!")):  # a name that starts with # or ! (#recycle): \#recycle
            p = p[1:]
        dir_only = p.endswith("/")
        p = p.rstrip("/")
        if not p:
            return
        flags = re.IGNORECASE | re.DOTALL
        by_name = "/" not in p
        if by_name:
            self.rules.append((negate, dir_only, True, re.compile(_glob_regex(p), flags), None))
            return
        tail = "(?:/.*)?"  # a folder pattern covers everything below it
        if p.endswith("/**"):
            p = p[:-3]  # `2019/**`: the folder itself too, so it isn't walked for nothing
        rel_rx = re.compile(_glob_regex(p.lstrip("/")) + tail, flags)
        abs_rx = re.compile(_glob_regex(p) + tail, flags) if p.startswith("/") else None
        self.rules.append((negate, dir_only, False, rel_rx, abs_rx))

    def __bool__(self) -> bool:
        return bool(self.rules)

    def match(self, rel: str, is_dir: bool, absolute: str = "") -> bool:
        """rel: the path under the input folder, / separated. The last matching pattern decides."""
        hit = False
        name = rel.rsplit("/", 1)[-1]
        absolute = absolute.replace(os.sep, "/")
        for negate, dir_only, by_name, rel_rx, abs_rx in self.rules:
            if dir_only and not is_dir:
                continue
            if by_name:
                ok = rel_rx.fullmatch(name) is not None
            else:
                ok = rel_rx.fullmatch(rel) is not None or (
                    abs_rx is not None and bool(absolute) and abs_rx.fullmatch(absolute) is not None)
            if ok:
                hit = not negate
        return hit

    def extended(self, folder: Path, base_rel: str) -> "Ignore":
        """With the patterns of folder/.pyttsignore added (a pattern with a slash is relative to it)."""
        try:
            lines = (folder / IGNORE_FILE).read_text(encoding="utf-8", errors="replace").splitlines()
        except OSError:
            return self
        new = Ignore()
        new.rules = list(self.rules)
        for line in lines:
            line = line.strip()
            if not line or line.startswith("#"):
                continue
            neg = line.startswith("!")
            pat = line[1:] if neg else line
            if base_rel and "/" in pat.rstrip("/"):
                absolute = pat.startswith(("/", "~")) and Path(os.path.expanduser(pat.rstrip("/*"))).exists()
                if not absolute:
                    pat = f"{base_rel}/{pat.lstrip('/')}"
            new.add(("!" if neg else "") + pat)
        return new


# --------------------------------------------------------------------------- #
# Filters
# --------------------------------------------------------------------------- #
class Filters:
    """The date / size / duration limits of a run (from settings), and what each needs."""

    def __init__(self, cfg: Any, now: Optional[float] = None):
        now = time.time() if now is None else now
        self.field = (getattr(cfg, "date_field", "") or "created").lower()
        if self.field not in DATE_FIELDS:
            raise ValueError(f"date_field must be one of {', '.join(DATE_FIELDS)}")
        lo = hi = None
        if getattr(cfg, "within", ""):
            lo = now - parse_seconds(cfg.within, default_unit="d")
        if getattr(cfg, "after", ""):
            a = parse_when(cfg.after, now)
            lo = a if lo is None else max(lo, a)
        if getattr(cfg, "before", ""):
            hi = parse_when(cfg.before, now)
        self.date_lo, self.date_hi = lo, hi
        self.size_lo = parse_size(cfg.min_size) if getattr(cfg, "min_size", "") else None
        self.size_hi = parse_size(cfg.max_size) if getattr(cfg, "max_size", "") else None
        self.dur_lo = parse_seconds(cfg.min_duration, "s") if getattr(cfg, "min_duration", "") else None
        self.dur_hi = parse_seconds(cfg.max_duration, "s") if getattr(cfg, "max_duration", "") else None

    @property
    def dates(self) -> bool:
        return self.date_lo is not None or self.date_hi is not None

    @property
    def needs_media(self) -> bool:
        """Duration limits, or dates taken from the recording itself: these need media info."""
        return self.dur_lo is not None or self.dur_hi is not None or (self.dates and self.field == "recorded")

    def date_ok(self, when: Optional[float]) -> bool:
        if when is None:
            return True  # unknown: keep (a filter never drops a file for lack of a date)
        return (self.date_lo is None or when >= self.date_lo) and (self.date_hi is None or when < self.date_hi)

    def stat_reason(self, st: os.stat_result) -> str:
        """Why the file is left out by what stat tells ('' = keep)."""
        if self.size_lo is not None and st.st_size < self.size_lo:
            return "size"
        if self.size_hi is not None and st.st_size > self.size_hi:
            return "size"
        if self.dates and self.field != "recorded" and not self.date_ok(file_date(st, self.field)):
            return "date"
        return ""

    def media_reason(self, duration: Optional[float], recorded: Optional[float], st: os.stat_result) -> str:
        if duration is not None:
            if self.dur_lo is not None and duration < self.dur_lo:
                return "duration"
            if self.dur_hi is not None and duration > self.dur_hi:
                return "duration"
        if self.dates and self.field == "recorded":
            # no recording date in the file: fall back to its created date
            if not self.date_ok(recorded if recorded is not None else file_date(st, "created")):
                return "date"
        return ""

    def describe(self) -> str:
        bits = []
        fmt = lambda t: _dt.datetime.fromtimestamp(t).strftime("%Y-%m-%d %H:%M")  # noqa: E731
        if self.date_lo is not None:
            bits.append(f"{self.field} >= {fmt(self.date_lo)}")
        if self.date_hi is not None:
            bits.append(f"{self.field} < {fmt(self.date_hi)}")
        if self.size_lo is not None or self.size_hi is not None:
            bits.append(f"size {_human(self.size_lo) if self.size_lo else '0'}-{_human(self.size_hi) if self.size_hi else 'any'}")
        if self.dur_lo is not None or self.dur_hi is not None:
            bits.append(f"duration {_hms(self.dur_lo or 0)}-{_hms(self.dur_hi) if self.dur_hi else 'any'}")
        return ", ".join(bits)


def _human(n: Optional[float]) -> str:
    if n is None:
        return "?"
    for unit, k in (("G", 1e9), ("M", 1e6), ("k", 1e3)):
        if n >= k:
            return f"{n / k:g}{unit}"
    return f"{int(n)}"


def _hms(s: float) -> str:
    s = int(round(s))
    return f"{s // 3600}:{s % 3600 // 60:02d}:{s % 60:02d}" if s >= 3600 else f"{s // 60}:{s % 60:02d}"


def validate(cfg: Any) -> None:
    """Raise ValueError for a filter setting that doesn't parse."""
    Filters(cfg)


# --------------------------------------------------------------------------- #
# Discovery
# --------------------------------------------------------------------------- #
def discover(cfg: Any, counts: Optional[Counts] = None, output_suffixes: Sequence[str] = (),
             own_dirs: Sequence[str] = ()) -> Iterator[Path]:
    """Media files under cfg.inputs (recursive, sorted, deduplicated), minus ignored ones and those
    the cheap (stat) filters leave out. A file named on the command line is never ignored by a
    glob, but the size and date limits still apply to it."""
    counts = {} if counts is None else counts
    wanted = {"." + e for e in cfg.extensions}
    suffixes, own = tuple(output_suffixes), tuple(own_dirs)
    filters = Filters(cfg)
    base_ignore = Ignore(getattr(cfg, "ignore", []) or [])
    seen: Set[str] = set()

    def media_name(name: str) -> bool:
        if name.startswith("._") or (suffixes and name.endswith(suffixes)):
            return False  # macOS AppleDouble metadata / our own outputs
        if not cfg.include_hidden and name.startswith("."):
            return False
        return Path(name).suffix.lower() in wanted

    def left_out(reason: str) -> None:
        counts[reason] = counts.get(reason, 0) + 1

    def walk(d: str, real: str, rel_dir: str, ign: "Ignore") -> Iterator[Tuple[Path, str, Any]]:
        """Like os.walk (top-down, sorted, symlinked folders not followed) on os.scandir: (path, real path, entry)
        a file. Built for huge trees: no per-file realpath (a folder's real path is its parent's plus its name),
        and the entry's stat is the one the filters use."""
        try:
            with os.scandir(d) as it:
                entries = sorted(it, key=lambda e: e.name)
        except OSError:
            return
        if any(e.name == IGNORE_FILE for e in entries):  # this folder's own .pyttsignore covers its subtree
            ign = ign.extended(Path(d), rel_dir)
        subdirs = []
        for e in entries:
            try:
                is_dir = e.is_dir()
            except OSError:
                continue
            rel = f"{rel_dir}/{e.name}" if rel_dir else e.name
            if is_dir:
                if (not cfg.include_hidden and e.name.startswith(".")) or (own and e.name.endswith(own)):
                    continue
                if ign and ign.match(rel, True, e.path):
                    left_out("ignored")
                    continue
                subdirs.append((e, rel))
                continue
            if not media_name(e.name):
                continue
            if ign and ign.match(rel, False, e.path):
                left_out("ignored")
                continue
            try:
                key = os.path.realpath(e.path) if e.is_symlink() else os.path.join(real, e.name)
            except OSError:
                continue
            yield Path(e.path), key, e
        for e, rel in subdirs:
            try:
                if e.is_symlink():
                    continue  # (os.walk doesn't follow them either)
            except OSError:
                continue
            yield from walk(e.path, os.path.join(real, e.name), rel, ign)

    def candidates(raw: str) -> Iterator[Tuple[Path, str, Any]]:
        root = Path(os.path.expanduser(raw))
        if root.is_file():
            yield root, os.path.realpath(root), None  # named explicitly: whatever its extension or the globs
            return
        if not root.is_dir():
            counts["missing"] = counts.get("missing", 0) + 1
            return
        yield from walk(str(root), os.path.realpath(root), "", base_ignore)

    for raw in cfg.inputs or ["."]:
        for c, key, entry in candidates(raw):
            if key in seen:
                continue
            seen.add(key)
            try:
                st = entry.stat() if entry is not None else c.stat()
            except OSError:
                continue
            why = filters.stat_reason(st)
            if why:
                left_out(why)
                continue
            yield c


async def by_media(cfg: Any, files: List[Path], counts: Counts, store=None, log: Callable[[str], None] = print,
                   concurrency: int = 8) -> Tuple[List[Path], Dict[Path, float]]:
    """Apply the duration / recording-date limits. Media info comes from the catalogue when it has the
    file at its current size, else from ffprobe. Returns (files kept, durations learnt)."""
    filters = Filters(cfg)
    durations: Dict[Path, float] = {}
    if not filters.needs_media or not files:
        return files, durations
    from . import audio as A
    sem = asyncio.Semaphore(concurrency)
    done = 0
    last = time.time()
    if len(files) > 50:
        log(f"checking the duration{'s' if len(files) != 1 else ''} of {len(files)} files for the filters")

    async def info(src: Path) -> Tuple[Optional[float], Optional[float]]:
        st = src.stat()
        if store is not None:
            try:
                row = await store.media(str(src.resolve()))
            except Exception:
                row = None
            if row and row.get("size") == st.st_size and row.get("duration"):
                return row["duration"], parse_media_date(row.get("created"))
        if src.suffix.lower() == ".whisper":
            meta = A.archive_meta(src) or {}
            dur = meta.get("duration") if isinstance(meta, dict) else None
            return (float(dur) if isinstance(dur, (int, float)) else None), None
        cmd = A.probe_cmd(str(src))
        if not cmd:
            return None, None
        proc = await asyncio.create_subprocess_exec(*cmd, stdout=asyncio.subprocess.PIPE,
                                                    stderr=asyncio.subprocess.DEVNULL)
        out, _ = await proc.communicate()
        try:
            mi = A.media_info(json.loads(out or b"{}"))
        except ValueError:
            return None, None
        return mi.get("duration"), parse_media_date(mi.get("created"))

    async def one(src: Path) -> Optional[Path]:
        nonlocal done, last
        async with sem:
            try:
                dur, rec = await info(src)
                st = src.stat()
            except OSError:
                return None
            done += 1
            if time.time() - last > 15:
                last = time.time()
                log(f"  {done}/{len(files)} checked")
            if dur is not None:
                durations[src] = dur
            why = filters.media_reason(dur, rec, st)
            if why:
                counts[why] = counts.get(why, 0) + 1
                return None
            return src

    kept = await asyncio.gather(*(one(f) for f in files))
    return [k for k in kept if k is not None], durations


def summary(counts: Counts) -> str:
    """'12 ignored, 3 by date, 1 by size' (empty when nothing was left out)."""
    order = ("ignored", "date", "size", "duration")
    bits = []
    for k in order:
        n = counts.get(k, 0)
        if n:
            bits.append(f"{n} ignored" if k == "ignored" else f"{n} by {k}")
    return ", ".join(bits)
