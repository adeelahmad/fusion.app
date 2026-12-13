"""Activity: what people do with the archive - recordings viewed, played, downloaded, exported, edited,
fixed with AI, speakers named, searches, AI runs, collections changed, re-processing - kept in the
catalogue (activity table) next to what the catalogue already knows by itself (recordings added and
transcribed, hand edits). Local only; `activity: false` in the settings stops the logging."""

import json
import time
from typing import Any, Dict, Iterable, List, Optional

ACTIONS = {"view": "viewed", "play": "played", "download": "downloaded", "export": "exported", "search": "searched",
           "edit": "edited", "ai_fix": "fixed with AI", "revert": "restored a version", "name": "named a speaker",
           "ai": "ran AI", "ask": "asked the archive", "collection": "changed a collection",
           "reprocess": "re-processed", "forget": "removed from the catalogue", "watch": "changed watched folders"}
DEDUPE_SECONDS = {"view": 600, "play": 600, "search": 60}  # repeats within this are one event


async def log(store, action: str, media_id: Optional[int] = None, detail: Optional[Dict[str, Any]] = None,
              collection_id: Optional[int] = None, source: str = "web", enabled: bool = True,
              many: Optional[Iterable[int]] = None) -> None:
    """Record an action (on one recording, several, or none). Never raises: activity is a by-product, written on
    the store's side connection and waited for briefly (a busy catalogue never holds up a page for it)."""
    if not enabled or store is None or store.db is None:
        return
    from . import upkeep as U
    await U.side_task(store, lambda side: _log(side, action, media_id, detail, collection_id, source, many), 2.0)


async def _log(store, action: str, media_id: Optional[int], detail: Optional[Dict[str, Any]],
               collection_id: Optional[int], source: str, many: Optional[Iterable[int]]) -> None:
    try:
        now = time.time()
        ids = list(many) if many is not None else [media_id]
        gap = DEDUPE_SECONDS.get(action)
        payload = json.dumps(detail, ensure_ascii=False, default=str) if detail else None
        rows = []
        for mid in ids:
            if gap and mid is not None:
                last = await store._one("SELECT at FROM activity WHERE action = ? AND media_id = ? ORDER BY at DESC "
                                        "LIMIT 1", (action, mid))
                if last and now - last["at"] < gap:
                    continue
            if gap and mid is None and action == "search" and detail:
                last = await store._one("SELECT at, detail FROM activity WHERE action = 'search' ORDER BY at DESC LIMIT 1")
                if last and now - last["at"] < gap and last["detail"] == payload:
                    continue
            rows.append((now, action, mid, collection_id, payload, source))
        if rows:
            await store.db.executemany("INSERT INTO activity(at, action, media_id, collection_id, detail, source) "
                                       "VALUES (?, ?, ?, ?, ?, ?)", rows)
            await store.db.commit()
    except Exception:
        # (a recording gone meanwhile fails the insert: its transaction mustn't stay open and hold every write)
        try:
            await store.db.rollback()
        except Exception:
            pass


async def feed(store, limit: int = 100, media_id: Optional[int] = None, action: Optional[str] = None,
               before: Optional[float] = None, include_catalogue: bool = True) -> List[Dict[str, Any]]:
    """Newest first: logged actions, plus recordings added / transcribed and hand edits from the catalogue."""
    where, args = [], []
    if media_id is not None:
        where.append("a.media_id = ?")
        args.append(media_id)
    if action:
        where.append("a.action = ?")
        args.append(action)
    if before:
        where.append("a.at < ?")
        args.append(before)
    rows = await store._all(
        "SELECT a.at, a.action, a.media_id, a.collection_id, a.detail, a.source, m.name, c.name AS collection "
        "FROM activity a LEFT JOIN media m ON m.id = a.media_id LEFT JOIN collections c ON c.id = a.collection_id"
        + (" WHERE " + " AND ".join(where) if where else "") + " ORDER BY a.at DESC LIMIT ?", args + [limit])
    for r in rows:
        try:
            r["detail"] = json.loads(r["detail"]) if r["detail"] else None
        except ValueError:
            pass
    if include_catalogue and action in (None, "added", "transcribed", "edit"):
        scope = " AND m.id = ?" if media_id is not None else ""
        cut = " AND {col} < ?" if before else ""
        extra = [media_id] if media_id is not None else []
        if action in (None, "added"):
            rows += await store._all(f"SELECT m.first_seen AS at, 'added' AS action, m.id AS media_id, m.name FROM media m "
                                     f"WHERE m.first_seen IS NOT NULL{scope}{cut.format(col='m.first_seen')} "
                                     f"ORDER BY m.first_seen DESC LIMIT ?", extra + ([before] if before else []) + [limit])
        if action in (None, "transcribed"):
            rows += await store._all(f"SELECT r.updated AS at, 'transcribed' AS action, m.id AS media_id, m.name, "
                                     f"r.kind AS detail FROM results r JOIN media m ON m.id = r.media_id WHERE "
                                     f"r.updated IS NOT NULL{scope}{cut.format(col='r.updated')} ORDER BY r.updated DESC "
                                     f"LIMIT ?", extra + ([before] if before else []) + [limit])
        if action in (None, "edit"):
            logged = {(round(r["at"]), r["media_id"]) for r in rows if r["action"] == "edit"}
            for e in await store._all(f"SELECT e.at, 'edit' AS action, e.media_id, m.name, e.source FROM edits e JOIN "
                                      f"media m ON m.id = e.media_id WHERE 1 = 1{scope}{cut.format(col='e.at')} "
                                      f"GROUP BY e.media_id, COALESCE(e.batch, e.id) ORDER BY e.at DESC LIMIT ?",
                                      extra + ([before] if before else []) + [limit]):
                if (round(e["at"]), e["media_id"]) not in logged:
                    rows.append(e)
    rows.sort(key=lambda r: -(r["at"] or 0))
    return rows[:limit]


async def stats(store, media_id: int) -> Dict[str, Any]:
    rows = await store._all("SELECT action, COUNT(*) AS n, MAX(at) AS last FROM activity WHERE media_id = ? "
                            "GROUP BY action", (media_id,))
    return {r["action"]: {"count": r["n"], "last": r["last"]} for r in rows}


async def analytics(store, days: int = 90) -> Dict[str, Any]:
    """The numbers for the dashboard's Activity section: each day of the period, and the period before it (to
    compare against)."""
    since = time.time() - days * 86400
    before = since - days * 86400  # the previous period, for "up 12% on the 30 days before"
    day = "strftime('%Y-%m-%d', {col}, 'unixepoch', 'localtime')"
    per_day: Dict[str, Dict[str, float]] = {}

    async def add(sql: str, key: str, args=()):
        for d, n in await store.db.execute_fetchall(sql, args):
            per_day.setdefault(d, {})[key] = n
    from .audioclass import MUSIC
    music = f"(media_id IS NULL OR media_id NOT IN {MUSIC})"  # music is left out (it has its own page)
    await add(f"SELECT {day.format(col='at')}, COUNT(*) FROM activity WHERE at >= ? AND action = 'view' AND {music} "
              f"GROUP BY 1", "viewed", (before,))
    await add(f"SELECT {day.format(col='at')}, COUNT(*) FROM activity WHERE at >= ? AND action = 'play' AND {music} "
              f"GROUP BY 1", "played", (before,))
    await add(f"SELECT {day.format(col='at')}, COUNT(*) FROM activity WHERE at >= ? AND action IN ('download', 'export') "
              f"AND {music} GROUP BY 1", "exported", (before,))
    await add(f"SELECT {day.format(col='first_seen')}, COUNT(*) FROM media WHERE first_seen >= ? AND id NOT IN {MUSIC} "
              f"GROUP BY 1", "added", (before,))
    await add(f"SELECT {day.format(col='updated')}, COUNT(*) FROM results WHERE updated >= ? AND kind = 'ok' AND {music} "
              f"GROUP BY 1", "transcribed", (before,))
    await add(f"SELECT {day.format(col='r.updated')}, ROUND(COALESCE(SUM(m.duration), 0) / 3600.0, 3) FROM results r "
              f"JOIN media m ON m.id = r.media_id WHERE r.updated >= ? AND r.kind = 'ok' AND m.id NOT IN {MUSIC} "
              f"GROUP BY 1", "audio_hours", (before,))
    await add(f"SELECT {day.format(col='at')}, COUNT(DISTINCT media_id || '-' || COALESCE(batch, id)) FROM edits "
              f"WHERE at >= ? GROUP BY 1", "edited", (before,))
    import datetime as _dt
    today = _dt.date.today()
    keys = ("viewed", "played", "exported", "added", "transcribed", "audio_hours", "edited")
    series = []
    for i in range(days - 1, -1, -1):
        d = (today - _dt.timedelta(days=i)).isoformat()
        series.append({"day": d, **{k: per_day.get(d, {}).get(k, 0) for k in keys}})
    first = series[0]["day"] if series else today.isoformat()
    start = (today - _dt.timedelta(days=2 * days - 1)).isoformat()
    previous = {k: round(sum(v.get(k, 0) for d, v in per_day.items() if start <= d < first), 3) for k in keys}
    totals = {r["action"]: r["n"] for r in await store._all(
        "SELECT action, COUNT(*) AS n FROM activity WHERE at >= ? GROUP BY action", (since,))}
    most_viewed = await store._all(
        "SELECT m.id, m.name, COUNT(*) AS views, MAX(a.at) AS last FROM activity a JOIN media m ON m.id = a.media_id "
        f"WHERE a.action = 'view' AND a.at >= ? AND m.id NOT IN {MUSIC} GROUP BY m.id ORDER BY views DESC, last DESC "
        "LIMIT 12", (since,))
    most_played = await store._all(
        "SELECT m.id, m.name, COUNT(*) AS plays FROM activity a JOIN media m ON m.id = a.media_id "
        f"WHERE a.action = 'play' AND a.at >= ? AND m.id NOT IN {MUSIC} GROUP BY m.id ORDER BY plays DESC LIMIT 12",
        (since,))
    searches: Dict[str, int] = {}
    for (detail,) in await store.db.execute_fetchall(
            "SELECT detail FROM activity WHERE action = 'search' AND at >= ? ORDER BY at DESC LIMIT 5000", (since,)):
        try:
            q = (json.loads(detail) or {}).get("q", "").strip().lower()
        except (ValueError, AttributeError):
            q = ""
        if q:
            searches[q] = searches.get(q, 0) + 1
    top_searches = [{"q": q, "count": n} for q, n in sorted(searches.items(), key=lambda kv: -kv[1])[:15]]
    never = (await store.db.execute_fetchall(
        "SELECT COUNT(*) FROM media m JOIN results r ON r.media_id = m.id WHERE r.kind = 'ok' AND NOT EXISTS "
        f"(SELECT 1 FROM activity a WHERE a.media_id = m.id AND a.action = 'view') AND m.id NOT IN {MUSIC}"))[0][0]
    return {"days": days, "series": series, "previous": previous, "totals": totals, "most_viewed": most_viewed,
            "most_played": most_played, "top_searches": top_searches, "never_viewed": never}


async def clear(store, before: Optional[float] = None) -> int:
    cur = await store.db.execute("DELETE FROM activity" + (" WHERE at < ?" if before else ""),
                                 (before,) if before else ())
    await store.db.commit()
    return cur.rowcount
