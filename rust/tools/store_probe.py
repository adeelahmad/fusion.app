"""pytts's catalogue (store.py, dbcare.py, upkeep.py, sqlconsole.py) as the Rust port is held to it: rust-anything
records these functions and diffs the port.

The probe works on a copy of the HTTP fixture's catalogue (or a new empty one) in PARITY_FIXTURES/pytts-rust-store
(/home/claude/scratch/fixtures when PARITY_FIXTURES is unset; never /tmp), kept open between calls as the app keeps
it; `reset` starts again. It changes only what a recording can't carry: the catalogue code's clock (time.time() is
1800000000.0, a second later at each call), sys.argv (a run records it), Paths as strings, numpy vectors as lists,
blobs as {"blob": hex}, the catalogue file's size in MB (it depends on when SQLite checkpoints), and how salvage asks
who else has the catalogue open (offsite.in_use, as the port asks it: /proc's fd links alone). Arguments are
checked first, as the app's callers pass them (a list of ids is 64-bit ints, a vector is numbers, SQL the probe reads
with starts with SELECT or WITH, a folder it checks is its own): an argument the Rust bridge can't take fails before
anything is done, on both sides. Upkeep runs as fixed scenes (`upkeep_scene`): asyncio tasks only move while the loop
runs, so other timings can't be repeated. Run under rust/tools/settings_env.sh.

The cases name the folders they were first recorded in, /tmp/pytts-rust-store and the HTTP fixture's
/tmp/pytts-rust-fixture (data only: nothing is opened there). As rust/store/src/port.rs does: the fresh copy's
recordings are named in PARITY_FIXTURES/pytts-rust-fixture (its revision counter kept), the arguments naming either
folder go to the folders there are, and the answers name the recorded folders again.
"""

import asyncio
import functools
import os
import re
import shutil
import sqlite3
import sys
import time
from pathlib import Path
from typing import Any, Callable, Dict, List, Optional

REPO = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(REPO))
sys.argv = ["pytts", "probe"]

from pytts import dbcare as D  # noqa: E402
from pytts import offsite as O  # noqa: E402
from pytts import sqlconsole as Q  # noqa: E402
from pytts import store as S  # noqa: E402
from pytts import upkeep as U  # noqa: E402

RECORDED = "/tmp/pytts-rust-store"  # recorded-literal: the probe's folder when the cases were first recorded
RECORDED_FIXTURE = "/tmp/pytts-rust-fixture"  # recorded-literal: the HTTP fixture's recordings' folder then
FIXTURES = Path(os.environ.get("PARITY_FIXTURES", "").rstrip("/") or "/home/claude/scratch/fixtures")
WORK = FIXTURES / "pytts-rust-store"
FIXTURE_MEDIA = FIXTURES / "pytts-rust-fixture"
PLACES = ((RECORDED, str(WORK)), (RECORDED_FIXTURE, str(FIXTURE_MEDIA)))
FIXTURE = REPO / "rust" / "fixture" / "home"
START = 1800000000.0


def _swap(v: Any, old: str, new: str) -> Any:
    """`v` with every string (and key) naming `old` naming `new` instead."""
    if isinstance(v, str):
        return v.replace(old, new)
    if isinstance(v, list):
        return [_swap(x, old, new) for x in v]
    if isinstance(v, tuple):
        return tuple(_swap(x, old, new) for x in v)
    if isinstance(v, dict):
        return {_swap(k, old, new): _swap(x, old, new) for k, x in v.items()}
    return v


def _here(v: Any) -> Any:
    """An argument with each recorded folder as the one there is."""
    for recorded, now in PLACES:
        v = _swap(v, recorded, now)
    return v


def _as_recorded(v: Any) -> Any:
    """An answer with each folder there is named as recorded."""
    for recorded, now in PLACES:
        v = _swap(v, now, recorded)
    return v


def _recorded_names(fn: Callable[..., Any]) -> Callable[..., Any]:
    """The answer, or the error's text, naming the recorded folders (port.rs's `answer`)."""
    @functools.wraps(fn)
    def call(*args: Any, **kwargs: Any) -> Any:
        try:
            return _as_recorded(fn(*args, **kwargs))
        except Exception as e:  # noqa: BLE001 - raised again, as the same kind
            told = _as_recorded(str(e))
            if told == str(e):
                raise
            try:
                again = type(e)(told)
            except Exception:  # noqa: BLE001 - a kind that can't be made from its text: as it was
                raise e from None
            raise again from None
    return call


def _repoint(db: Path) -> None:
    """The fresh copy's recordings named where the HTTP fixture's are now, its revision counter kept as it was."""
    now, n = str(FIXTURE_MEDIA), len(RECORDED_FIXTURE)
    con = sqlite3.connect(str(db), timeout=5.0)
    try:
        revision = con.execute("SELECT value FROM meta WHERE key = 'revision'").fetchall()
        con.execute("UPDATE media SET path = ? || substr(path, ?), dir = ? || substr(dir, ?) WHERE substr(dir, 1, ?) = ?",
                    (now, n + 1, now, n + 1, n, RECORDED_FIXTURE))
        if revision:
            con.execute("UPDATE meta SET value = ? WHERE key = 'revision'", (revision[0][0],))
        con.commit()
    finally:
        con.close()


class _Clock:
    """time.time() of the catalogue code: a second later at each call; everything else is the time module's."""

    def __init__(self) -> None:
        self.now = START

    def time(self) -> float:
        self.now += 1.0
        return self.now

    def strftime(self, fmt: str, t: Any = None) -> str:
        return time.strftime(fmt, time.localtime(self.now) if t is None else t)

    def __getattr__(self, name: str) -> Any:
        return getattr(time, name)


CLOCK = _Clock()
S.time = CLOCK  # type: ignore[assignment]
D.time = CLOCK  # type: ignore[assignment]
shutil.rmtree(WORK, ignore_errors=True)  # every run starts from nothing (the generated cases run first)


def _in_use(db: Path) -> List[str]:
    """offsite.in_use (who else has the catalogue open, which salvage asks) as the port looks: each process's open
    files read from its /proc/<pid>/fd links alone. psutil also looks at each file a link names, which here means other
    programs' files in /tmp; the answer is the same (only a link naming the catalogue or its journal counts)."""
    names = {str(db), str(db) + "-wal"}
    out: List[str] = []
    try:
        procs = [e.name for e in os.scandir("/proc") if e.name.isdigit() and int(e.name) != os.getpid()]
    except OSError:
        return out
    for pid in procs:
        try:
            fds = os.listdir(f"/proc/{pid}/fd")
        except OSError:
            continue
        held = False
        for fd in fds:
            try:
                held = os.readlink(f"/proc/{pid}/fd/{fd}") in names
            except OSError:
                continue
            if held:
                break
        if not held:
            continue
        try:
            with open(f"/proc/{pid}/cmdline", "rb") as f:
                words = [w.decode(errors="replace") for w in f.read().split(b"\0") if w]
        except OSError:
            words = []
        out.append(" ".join(words[:4] or [pid]))
    return out


O.in_use = _in_use  # type: ignore[assignment]

_loop = asyncio.new_event_loop()
_st: Optional[S.Store] = None


def _run(coro: Any) -> Any:
    return _loop.run_until_complete(coro)


def _store() -> S.Store:
    if _st is None:
        raise RuntimeError("no catalogue open: reset first")
    return _st


def _db() -> Path:
    return WORK / "pytts.db"


def _plain(v: Any) -> Any:
    """What the recording carries: blobs as hex, vectors and tuples as lists."""
    if isinstance(v, (bytes, bytearray, memoryview)):
        return {"blob": bytes(v).hex()}
    if hasattr(v, "tolist") and not isinstance(v, (int, float, bool)):
        return v.tolist()
    if isinstance(v, (list, tuple)):
        return [_plain(x) for x in v]
    if isinstance(v, dict):
        return {k: _plain(x) for k, x in v.items()}
    return v


def _blobs(v: Any) -> Any:
    """{"blob": hex} back to bytes, for SQL arguments."""
    if isinstance(v, dict) and set(v) == {"blob"} and isinstance(v["blob"], str):
        return bytes.fromhex(v["blob"])
    if isinstance(v, list):
        return [_blobs(x) for x in v]
    return v


def _need(ok: Any, what: str) -> None:
    if not ok:
        raise ValueError(f"the probe passes {what}")


def _int64(x: Any) -> bool:
    return isinstance(x, int) and not isinstance(x, bool) and -2 ** 63 <= x < 2 ** 63


def _ids(xs: Any) -> None:
    _need(isinstance(xs, list) and all(_int64(x) for x in xs), "ids as lists of 64-bit ints")


def _number(x: Any) -> bool:
    return isinstance(x, (int, float)) and not isinstance(x, bool)


def _vector(v: Any) -> None:
    _need(isinstance(v, list) and all(_number(x) for x in v), "vectors as lists of numbers")


def _reading(sql: Any) -> None:
    _need(isinstance(sql, str) and re.match(r"\s*(SELECT|WITH)\b", sql, re.I), "SQL that starts with SELECT or WITH")


def _masked(found: Dict[str, Any]) -> Dict[str, Any]:
    """dbcare.check's answer with the file's size hidden (it depends on when SQLite checkpoints)."""
    if found.get("bytes"):
        found["bytes"] = "<bytes>"
    return found


# --------------------------------------------------------------------------------------------- the catalogue
@_recorded_names
def reset(source: str) -> Dict[str, Any]:
    """A fresh catalogue to work on: 'fixture' (a copy of the HTTP fixture's, with its DBpedia cache) or 'empty'."""
    global _st
    if source not in ("fixture", "empty"):
        raise ValueError("source is 'fixture' or 'empty'")
    if _st is not None:
        _run(_st.close())
        _st = None
    shutil.rmtree(WORK, ignore_errors=True)
    WORK.mkdir(parents=True)
    if source == "fixture":
        shutil.copy2(FIXTURE / "pytts.db", _db())
        shutil.copy2(FIXTURE / "pytts.dbpedia.db", WORK / "pytts.dbpedia.db")
        _repoint(_db())
    CLOCK.now = START
    _st = _run(S.Store(str(_db())).open())
    return {"fts": _st.fts, "path": str(_st.path)}


def close() -> None:
    global _st
    if _st is not None:
        _run(_st.close())
        _st = None


def schema() -> List[List[Any]]:
    """sqlite_master as the catalogue made it: [type, name, table, sql]."""
    return [list(r) for r in _run(_store().db.execute_fetchall("SELECT type, name, tbl_name, sql FROM sqlite_master "
                                                                "ORDER BY type, name"))]


def columns(table: str) -> List[List[Any]]:
    """PRAGMA table_info: [cid, name, type, notnull, default, pk]."""
    _need(isinstance(table, str) and re.fullmatch(r"[a-z_]{1,40}", table), "table names of a-z and _")
    return [list(r) for r in _run(_store().db.execute_fetchall(f'PRAGMA table_info("{table}")'))]


def one(sql: str, args: List[Any]) -> Any:
    _reading(sql)
    return _plain(_run(_store()._one(sql, _blobs(args))))


def rows(sql: str, args: List[Any]) -> List[Any]:
    _reading(sql)
    return _plain(_run(_store()._all(sql, _blobs(args))))


def side_one(sql: str) -> Any:
    """A row read through the second connection."""
    _reading(sql)

    async def go() -> Any:
        side = await _store().side()
        return await side._one(sql)
    return _plain(_run(go()))


# ------------------------------------------------------------------------------------------------------ runs
def begin_run(settings: Dict[str, Any]) -> int:
    _need(isinstance(settings, dict), "settings as a dict")
    return _run(_store().begin_run(settings))


def end_run(run_id: int, summary: Dict[str, Any]) -> None:
    _need(_int64(run_id) and isinstance(summary, dict), "a run id and a summary dict")
    _run(_store().end_run(run_id, summary))


def add_vitals(run_id: int, data: Dict[str, Any]) -> None:
    _need(_int64(run_id) and isinstance(data, dict), "a run id and a dict")
    _run(_store().add_vitals(run_id, data))


# ----------------------------------------------------------------------------------------- media, results
@_recorded_names
def done(path: str, size: int, mtime_ns: int) -> Any:
    return _plain(_run(_store().done(_here(path), size, mtime_ns)))


@_recorded_names
def voices_only(path: str, size: int, mtime_ns: int) -> Any:
    return _plain(_run(_store().voices_only(_here(path), size, mtime_ns)))


def known_voices_in(media_id: int) -> List[str]:
    return _run(_store().known_voices_in(media_id))


def named_voice_vectors() -> Any:
    return _plain(_run(_store().named_voice_vectors()))


def voice_vectors(ids: List[int]) -> Any:
    _ids(ids)
    return _plain(_run(_store().voice_vectors(ids)))


def voices_of(media_id: int) -> Any:
    return _plain(_run(_store().voices_of(media_id)))


@_recorded_names
def same_audio(key: str, path: str) -> Any:
    return _plain(_run(_store().same_audio(key, _here(path))))


@_recorded_names
def same_sound(audio_key: str, path: str) -> Any:
    return _plain(_run(_store().same_sound(audio_key, _here(path))))


def reuse_transcription(src_id: int, dst_id: int, audio_key: Optional[str] = None) -> int:
    _need(_int64(src_id) and _int64(dst_id), "64-bit ids")
    return _run(_store().reuse_transcription(src_id, dst_id, audio_key))


def set_audio_key(media_id: int, audio_key: str) -> None:
    _run(_store().set_audio_key(media_id, audio_key))


def media_id(path: str) -> Optional[int]:
    return _run(_store().media_id(_here(path)))


def upsert_media(path: str, fs: Dict[str, Any], info: Dict[str, Any], key: Optional[str] = None,
                 probe: Optional[Dict[str, Any]] = None, archive: Optional[Dict[str, Any]] = None,
                 audio_key: Optional[str] = None) -> int:
    _need(isinstance(fs, dict) and isinstance(info, dict), "fs and info as dicts")
    _need(probe is None or isinstance(probe, dict), "probe as a dict or None")
    _need(archive is None or isinstance(archive, dict), "archive as a dict or None")
    return _run(_store().upsert_media(Path(_here(path)), fs, info, key, probe, archive, audio_key))


def save_result(media_id: int, run_id: Optional[int], fields: Dict[str, Any]) -> None:
    _need(isinstance(fields, dict) and all(re.fullmatch(r"[a-z_]{1,30}", k) for k in fields),
          "fields as a dict with names of a-z and _")
    _run(_store().save_result(media_id, run_id, **fields))


def save_segments(media_id: int, segs: List[List[Any]], speakers: List[Any], languages: List[Any],
                  translations: Optional[List[Any]] = None) -> None:
    _need(isinstance(segs, list) and all(isinstance(x, list) for x in segs), "lines as lists")
    _need(isinstance(speakers, list) and isinstance(languages, list), "speakers and languages as lists")
    _need(translations is None or isinstance(translations, list), "translations as a list or None")
    _run(_store().save_segments(media_id, [tuple(s) for s in segs], speakers, languages, translations))


def set_outputs(media_id: int, outputs: List[str]) -> None:
    _need(isinstance(outputs, list), "outputs as a list")
    _run(_store().set_outputs(media_id, outputs))


def save_translation(media_id: int, lines: List[str]) -> None:
    _need(isinstance(lines, list) and all(isinstance(x, str) for x in lines), "lines as a list of text")
    _run(_store().save_translation(media_id, lines))


def has_voice(media_id: int) -> bool:
    return _run(_store().has_voice(media_id))


def save_voice(media_id: int, model: str, speakers: Dict[str, Dict[str, Any]], windows: List[List[Any]],
               turns: List[List[Any]]) -> None:
    _need(isinstance(model, str), "the model as text")
    _need(isinstance(speakers, dict) and all(isinstance(v, dict) for v in speakers.values()), "speakers as dicts")
    for sp in speakers.values():
        _vector(sp.get("centroid"))
    _need(isinstance(windows, list) and all(isinstance(w, list) and len(w) == 4 and isinstance(w[2], str)
                                            for w in windows), "windows as [t0, t1, label, vector]")
    for w in windows:
        _vector(w[3])
    _need(isinstance(turns, list) and all(isinstance(t, list) and len(t) == 3 for t in turns),
          "turns as [t0, t1, label]")
    _run(_store().save_voice(media_id, model, speakers, [tuple(w) for w in windows], [tuple(t) for t in turns]))


@_recorded_names
def media(path: str) -> Any:
    return _plain(_run(_store().media(_here(path))))


@_recorded_names
def media_many(paths: List[str]) -> Any:
    _need(isinstance(paths, list) and all(isinstance(x, str) for x in paths), "paths as a list of text")
    return _plain(_run(_store().media_many(_here(paths))))


def set_voice_model(media_id: int, model: Optional[str]) -> None:
    _run(_store().set_voice_model(media_id, model))


def set_speakers(media_id: int, speakers: List[Any]) -> None:
    _need(isinstance(speakers, list), "speakers as a list")
    _run(_store().set_speakers(media_id, speakers))


def segments(media_id: int) -> Any:
    return _plain(_run(_store().segments(media_id)))


def turns(media_id: int, label: Optional[str] = None) -> Any:
    return _plain(_run(_store().turns(media_id, label)))


@_recorded_names
def search(query: str, language: Optional[str] = None, speaker: Optional[str] = None,
           path_like: Optional[str] = None, limit: int = 20) -> Any:
    return _plain(_run(_store().search(query, language, speaker, _here(path_like), limit)))


@_recorded_names
def stats() -> Dict[str, Any]:
    out = _run(_store().stats())
    out["size_mb"] = "<size>" if isinstance(out.get("size_mb"), (int, float)) else out.get("size_mb")
    return out


def timings(runs: int = 5) -> Any:
    return _plain(_run(_store().timings(runs)))


# --------------------------------------------------------------------------------------- speakers, voices
@_recorded_names
def speakers(path: Optional[str] = None, unnamed: bool = False, voice: Optional[str] = None) -> Any:
    return _plain(_run(_store().speakers(_here(path), unnamed, voice)))


def voices() -> Any:
    return _plain(_run(_store().voices()))


@_recorded_names
def speaker_by_id(speaker_id: int) -> Any:
    return _plain(_run(_store().speaker_by_id(speaker_id)))


def unname_speakers(speaker_ids: List[int]) -> int:
    _ids(speaker_ids)
    return _run(_store().unname_speakers(speaker_ids))


def rename_voice(old: str, new: str) -> List[Any]:
    """The answer, and the merge it made (to offer undo)."""
    st = _store()
    st.last_merge = None
    return [_run(st.rename_voice(old, new)), st.last_merge]


def merges(into: Optional[str] = None, include_undone: bool = False) -> Any:
    return _plain(_run(_store().merges(into, include_undone)))


def unmerge(merge_id: int, name: Optional[str] = None) -> Any:
    return _plain(_run(_store().unmerge(merge_id, name)))


def delete_voice(name: str) -> int:
    return _run(_store().delete_voice(name))


@_recorded_names
def centroids() -> Any:
    return _plain(_run(_store().centroids()))


def windows(speaker_id: int) -> Any:
    return _plain(_run(_store().windows(speaker_id)))


@_recorded_names
def speaker(ref: str) -> Any:
    return _plain(_run(_store().speaker(_here(ref))))


def voice(name: str) -> Any:
    return _plain(_run(_store().voice(name)))


def name_speakers(name: str, speaker_ids: List[int]) -> int:
    _ids(speaker_ids)
    return _run(_store().name_speakers(name, speaker_ids))


def group_speakers(media_id: Optional[int] = None, sim: float = 0.70, min_seconds: float = 8.0,
                   regroup: bool = False) -> Dict[str, int]:
    _need(media_id is None or _int64(media_id), "a 64-bit media id or None")
    return _run(_store().group_speakers(media_id, sim, min_seconds, regroup))


# ------------------------------------------------------------------------------------------ module helpers
def fts_query(q: str) -> str:
    return S._fts_query(q)


def media_date(created: Any, birthtime: Optional[float], mtime_ns: Optional[int]) -> Optional[float]:
    return S.media_date(created, birthtime, mtime_ns)


def is_busy(text: str) -> bool:
    return S.is_busy(Exception(text))


def blob_of(vec: List[float]) -> Dict[str, str]:
    """A vector as the float16 blob the catalogue keeps."""
    _vector(vec)
    return _plain(S._blob(vec))


def vec_of(blob: Dict[str, str]) -> List[float]:
    return _plain(S._vec(_blobs(blob)))


# -------------------------------------------------------------------------------------------------- dbcare
def damage(index: str) -> int:
    """An index made unreadable: its data rows changed under it (what a crash mid-write leaves)."""
    if index not in ("segments_fts", "extra_fts"):
        raise ValueError("index is segments_fts or extra_fts")
    async def go() -> int:
        db = _store().db
        cur = await db.execute(f"UPDATE {index}_data SET block = x'00' WHERE id > 1")
        await db.commit()
        return cur.rowcount
    return _run(go())


def is_corrupt(kind: str, text: str) -> bool:
    errors = {"DatabaseError": _sqlite3_error("DatabaseError"), "OperationalError": _sqlite3_error("OperationalError"),
              "ValueError": ValueError}
    if kind not in errors:
        raise ValueError(f"kind is one of {', '.join(errors)}")
    return D.is_corrupt(errors[kind](text))


def _sqlite3_error(name: str) -> Any:
    import sqlite3
    return getattr(sqlite3, name)


@_recorded_names
def risky_place(path: str) -> Optional[str]:
    _need(isinstance(path, str) and path.startswith("/") and "\0" not in path, "absolute paths")
    return D.risky_place(Path(_here(path)))


@_recorded_names
def check(thorough: bool = False) -> Dict[str, Any]:
    return _masked(D.check(_db(), thorough))


@_recorded_names
def check_at(path: str, thorough: bool = False) -> Dict[str, Any]:
    # the folder as the cases name it (the probe's own, as recorded), then the one there is
    _need(isinstance(path, str) and re.fullmatch(r"/(tmp/pytts-rust-store|nonexistent)/[A-Za-z0-9._-]{1,60}", path),
          "a file in /tmp/pytts-rust-store or /nonexistent")
    return _masked(D.check(Path(_here(path)), thorough))


@_recorded_names
def rebuild_indexes(names: Optional[List[str]] = None) -> Dict[str, str]:
    _need(names is None or (isinstance(names, list) and all(isinstance(n, str) and re.fullmatch(r"[a-z_]{1,40}", n)
                                                            for n in names)), "index names of a-z and _")
    return D.rebuild_indexes(_db(), names, log=lambda _m: None)


@_recorded_names
def side_dbs() -> List[List[str]]:
    return [[what, str(p)] for what, p in D.side_dbs(_db())]


@_recorded_names
def check_side() -> List[Dict[str, Any]]:
    return D.check_side(_db())


@_recorded_names
def heal() -> Any:
    """A look at the indexes and a rebuild of the damaged ones (what heal_soon starts), waited for."""
    D._HEAL.update(task=None, at=0.0)
    _run(D._heal(_db()))
    last = D.last_heal()
    for k in ("before", "after"):
        if isinstance(last, dict) and isinstance(last.get(k), dict):
            _masked(last[k])
    return _plain(last)


@_recorded_names
def explain() -> str:
    return D.explain(_db())


@_recorded_names
def salvage(force: bool = False) -> Dict[str, Any]:
    """The catalogue copied row by row into a new file that takes its place (the probe's store is closed first
    and opened again after)."""
    global _st
    if _st is not None:
        _run(_st.close())
        _st = None
    try:
        return D.salvage(_db(), force, log=lambda _m: None)
    finally:
        _st = _run(S.Store(str(_db())).open())


def files() -> List[str]:
    """What the probe's folder holds."""
    return sorted(p.name for p in WORK.iterdir())


# ---------------------------------------------------------------------------------------------- sqlconsole
@_recorded_names
def sql(query: str, max_rows: int = 1000, timeout: float = 5.0) -> Dict[str, Any]:
    _need(_number(timeout) and (timeout == 0 or 0.1 <= timeout <= 10), "a timeout of 0 or 0.1 to 10 seconds")
    out = Q.run(str(_db()), query, max_rows, timeout)
    out["ms"] = 0
    return _plain(out)


@_recorded_names
def sql_tables() -> List[Dict[str, Any]]:
    return Q.tables(str(_db()))


# -------------------------------------------------------------------------------------------------- upkeep
def _work(seconds: float, fail: str) -> Any:
    async def work(side: S.Store) -> Any:
        await asyncio.sleep(seconds)
        if fail:
            raise RuntimeError(fail)
        return await side._one("SELECT COUNT(*) AS n FROM media")
    return work


def _soon(name: str, seconds: float, wait: float, fail: str = "") -> bool:
    return _run(U.soon(_store(), name, _work(seconds, fail), wait))


def _side_task(seconds: float, wait: float, fail: str = "") -> bool:
    return _run(U.side_task(_store(), _work(seconds, fail), wait))


def _settle(timeout: float) -> None:
    _run(U.settle(_store(), timeout))


# each step: what it returned; each scene starts from settled upkeep. The times leave wide margins: a task
# looked at again a few milliseconds later has not finished, one waited for has.
SCENES: Dict[str, Any] = {
    "quick": lambda: [_soon("a", 0.0, 2.0), _soon("a", 0.0, 2.0), _side_task(0.0, 2.0), _soon("a", 0.0, 0.0)],
    "slow": lambda: [_soon("b", 0.6, 0.05), _soon("b", 0.6, 2.0), _soon("c", 0.0, 2.0), _settle(5),
                     _soon("b", 0.0, 1.0), _soon("c", 0.0, 1.0)],
    "failing": lambda: [_side_task(0.0, 1.0, "boom"), _soon("c", 0.0, 1.0, "boom"), _soon("c", 0.0, 1.0),
                        _side_task(0.0, 0.0, "boom"), _settle(5)],
    "cancelled": lambda: [_soon("e", 2.0, 0.05), _settle(0.2), _soon("e", 0.0, 1.0), _side_task(2.0, 0.05),
                          _settle(0.2), _side_task(0.0, 1.0)],
}


def upkeep_scene(name: str) -> List[Any]:
    """A scene of upkeep.soon / side_task / settle calls on the store, from settled upkeep: what each returned."""
    _need(name in SCENES, "a scene: " + ", ".join(SCENES))
    _store()
    _settle(5)
    return SCENES[name]()


def _close_at_exit() -> None:
    """bench runs the functions out of order and can end with the catalogue open: aiosqlite's worker threads
    would then keep the process from exiting (threading runs this before it waits for them)."""
    try:
        close()
    except Exception:  # noqa: BLE001 - leaving anyway
        pass


import threading  # noqa: E402

threading._register_atexit(_close_at_exit)  # type: ignore[attr-defined]
