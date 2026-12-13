"""Re-processing recordings done before: rewrite the files next to them with the speaker names the catalogue
has now, match their unnamed speakers to the people named since, outline their waveforms, and (through
a run in its own process) transcribe them again. AI summaries are done by the caller with ai.Runner."""

from typing import Any, Callable, Dict, List, Optional, Sequence

from . import catalog as C

ACTIONS = ("files", "voices", "waveforms", "transcribe", "summary", "emotions")
Progress = Optional[Callable[[Dict[str, Any]], None]]


async def stale(store, ids: Optional[Sequence[int]] = None) -> List[int]:
    """Recordings whose speaker names changed after their files were last written."""
    where = "r.names_at IS NOT NULL AND r.names_at > COALESCE(r.outputs_at, 0)"
    args: List[Any] = []
    if ids is not None:
        where += f" AND r.media_id IN ({', '.join('?' * len(ids))})"
        args += list(ids)
    return [r[0] for r in await store.db.execute_fetchall(f"SELECT r.media_id FROM results r WHERE {where}", args)]


async def rewrite_files(store, ids: Sequence[int], progress: Progress = None) -> Dict[str, Any]:
    written, skipped = 0, []
    for n, mid in enumerate(ids, 1):
        got = await C.write_sidecars(store, mid)
        if got:
            written += 1
        else:
            row = await store._one("SELECT name FROM media WHERE id = ?", (mid,))
            skipped.append((row or {}).get("name", f"#{mid}"))
        if progress:
            progress({"type": "progress", "step": "files", "done": n, "total": len(ids)})
    return {"rewritten": written, "skipped": skipped}


async def rematch(store, ids: Sequence[int], min_sim: float = 0.62, group_sim: float = 0.70,
                  progress: Progress = None) -> Dict[str, Any]:
    """Unnamed speakers in these recordings that sound like someone named since get that name; the rest are
    grouped again across files ("Unknown N"). Their files are rewritten with the names."""
    wanted = set(ids)
    grouped = await store.group_speakers(None, sim=group_sim)
    sugg = await C.suggestions(store, min_sim=min_sim)
    rows = await store._all(f"SELECT id, media_id FROM speakers WHERE media_id IN ({', '.join('?' * len(wanted))})",
                            list(wanted)) if wanted else []
    by_voice: Dict[str, List[int]] = {}
    for r in rows:
        s = sugg.get(r["id"])
        if s:
            by_voice.setdefault(s["voice"], []).append(r["id"])
    named = 0
    for voice, sids in by_voice.items():
        named += await store.name_speakers(voice, sids)
    if progress:
        progress({"type": "progress", "step": "voices", "done": len(ids), "total": len(ids)})
    files = await rewrite_files(store, sorted({r["media_id"] for r in rows}))
    return {"named": named, "people": sorted(by_voice), "grouped": grouped, **files}


async def waveforms(store, ids: Sequence[int], progress: Progress = None) -> Dict[str, Any]:
    from . import waveform
    made, missing = 0, 0
    for n, mid in enumerate(ids, 1):
        try:
            got = await waveform.get(store, mid)
            made += bool(got)
            missing += not got
        except LookupError:
            missing += 1
        if progress:
            progress({"type": "progress", "step": "waveforms", "done": n, "total": len(ids)})
    return {"waveforms": made, "missing": missing}


async def paths(store, ids: Sequence[int]) -> List[str]:
    if not ids:
        return []
    rows = await store._all(f"SELECT path FROM media WHERE id IN ({', '.join('?' * len(ids))})", list(ids))
    return [r["path"] for r in rows]


async def forget(store, ids: Sequence[int]) -> int:
    """Take recordings out of the catalogue (their files and transcripts on disk stay)."""
    if not ids:
        return 0
    cur = await store.db.execute(f"DELETE FROM media WHERE id IN ({', '.join('?' * len(ids))})", list(ids))
    await store.db.commit()
    return cur.rowcount
