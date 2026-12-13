"""Transcript history: every change is kept. Single edits and batches (an AI fix, a revert) live in the
edits table; whole-transcript versions (as transcribed, before each batch, ones saved by hand) are
snapshots. Any version can be restored and any batch reverted - both are changes themselves, so they
can be undone too. Nothing in the history is ever deleted by these operations."""

import hashlib
import json
import time
import uuid
import zlib
from typing import Any, Dict, List, Optional, Sequence

from . import catalog as C

FIELDS = ("idx", "t0", "t1", "speaker", "text", "translation")


async def _lines(store, media_id: int) -> List[Dict[str, Any]]:
    return await store._all("SELECT idx, t0, t1, speaker, text, translation FROM segments WHERE media_id = ? "
                            "ORDER BY idx", (media_id,))


def _pack(rows: Sequence[Dict[str, Any]]):
    raw = json.dumps([[r[k] for k in FIELDS] for r in rows], ensure_ascii=False).encode()
    return zlib.compress(raw, 6), hashlib.sha1(raw).hexdigest()


def _unpack(blob: bytes) -> List[Dict[str, Any]]:
    return [dict(zip(FIELDS, row)) for row in json.loads(zlib.decompress(blob))]


async def snapshot(store, media_id: int, label: str, source: str = "auto",
                   rows: Optional[Sequence[Dict[str, Any]]] = None, at: Optional[float] = None) -> Optional[int]:
    """Keep the transcript as it is now (or `rows`); nothing new is kept if it's the same as the latest version."""
    rows = list(rows) if rows is not None else await _lines(store, media_id)
    if not rows:
        return None
    data, digest = _pack(rows)
    last = await store._one("SELECT id, digest FROM versions WHERE media_id = ? ORDER BY at DESC, id DESC LIMIT 1",
                            (media_id,))
    if last and last["digest"] == digest:
        return last["id"]
    cur = await store.db.execute(
        "INSERT INTO versions(media_id, at, label, source, lines, chars, digest, data) VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
        (media_id, at or time.time(), label, source, sum(1 for r in rows if r["text"]),
         sum(len(r["text"] or "") for r in rows), digest, data))
    await store.db.commit()
    return cur.lastrowid


async def ensure_original(store, media_id: int) -> None:
    """The first time a transcript changes: keep it as transcribed (rebuilt from older edits if there are any)."""
    if await store._one("SELECT 1 FROM versions WHERE media_id = ? LIMIT 1", (media_id,)):
        return
    rows = await _lines(store, media_id)
    if not rows:
        return
    first: Dict[tuple, Any] = {}
    for e in await store._all("SELECT idx, field, old FROM edits WHERE media_id = ? ORDER BY id", (media_id,)):
        first.setdefault((e["idx"], e["field"]), e["old"])
    for r in rows:
        for field in ("text", "speaker"):
            if (r["idx"], field) in first:
                r[field] = first[(r["idx"], field)]
    res = await store._one("SELECT updated FROM results WHERE media_id = ?", (media_id,))
    await snapshot(store, media_id, "As transcribed", "transcribed", rows, at=(res or {}).get("updated"))


async def history(store, media_id: int) -> Dict[str, Any]:
    """Versions (snapshots) and changes (batches of edits), newest first."""
    versions = await store._all("SELECT id, at, label, source, lines, chars FROM versions WHERE media_id = ? "
                                "ORDER BY at DESC, id DESC", (media_id,))
    batches = await store._all(
        "SELECT COALESCE(batch, 'e' || id) AS batch, MIN(at) AS at, MAX(source) AS source, COUNT(*) AS edits, "
        "COUNT(DISTINCT idx) AS lines, MAX(undone) AS undone, GROUP_CONCAT(DISTINCT field) AS fields "
        "FROM edits WHERE media_id = ? GROUP BY COALESCE(batch, 'e' || id) ORDER BY MIN(at) DESC, MAX(id) DESC",
        (media_id,))
    for b in batches:
        sample = await store._all("SELECT idx, field, old, new FROM edits WHERE media_id = ? AND "
                                  "COALESCE(batch, 'e' || id) = ? ORDER BY idx LIMIT 3", (media_id, b["batch"]))
        b["sample"] = sample
    return {"versions": versions, "changes": batches}


async def version(store, version_id: int) -> Dict[str, Any]:
    row = await store._one("SELECT * FROM versions WHERE id = ?", (version_id,))
    if not row:
        raise LookupError(f"no version #{version_id}")
    row["segments"] = _unpack(row.pop("data"))
    return row


async def compare(store, media_id: int, version_id: int) -> List[Dict[str, Any]]:
    """Lines that differ between a version and the transcript now."""
    v = await version(store, version_id)
    if v["media_id"] != media_id:
        raise LookupError("that version belongs to another recording")
    now = {r["idx"]: r for r in await _lines(store, media_id)}
    out = []
    for r in v["segments"]:
        cur = now.get(r["idx"])
        if cur is None or (cur["text"] or "") != (r["text"] or "") or (cur["speaker"] or "") != (r["speaker"] or ""):
            out.append({"idx": r["idx"], "t0": r["t0"], "then": r["text"], "now": cur["text"] if cur else None,
                        "speaker_then": r["speaker"], "speaker_now": cur["speaker"] if cur else None})
    then_idx = {r["idx"] for r in v["segments"]}
    for idx, cur in now.items():
        if idx not in then_idx:
            out.append({"idx": idx, "t0": cur["t0"], "then": None, "now": cur["text"]})
    return sorted(out, key=lambda d: d["idx"])


async def apply_changes(store, media_id: int, changes: Sequence[Dict[str, Any]], source: str = "hand",
                        label: str = "") -> Dict[str, Any]:
    """Change several lines as one batch (kept as a version first, so it can be undone or reverted)."""
    await ensure_original(store, media_id)
    if label:
        await snapshot(store, media_id, f"Before {label}", "auto")
    batch = uuid.uuid4().hex[:12]
    changed = 0
    for ch in changes:
        text = ch.get("text")
        if text is not None and not " ".join(str(text).split()):
            continue
        res = await C.edit_segment(store, media_id, int(ch["idx"]), text=text, speaker=ch.get("speaker"), batch=batch,
                                   source=source, finish=False)
        changed += bool(res["changed"])
    if changed:
        now = time.time()
        await C._touch(store, media_id, now)
        await store.db.commit()
        await C.write_sidecars(store, media_id)
    return {"batch": batch, "changed": changed}


async def revert_batch(store, media_id: int, batch: str) -> Dict[str, Any]:
    """Put back what a batch changed, as a new change (so the revert itself can be undone)."""
    edits = await store._all("SELECT idx, field, old FROM edits WHERE media_id = ? AND COALESCE(batch, 'e' || id) = ? "
                             "ORDER BY id DESC", (media_id, batch))
    if not edits:
        raise LookupError("no such change")
    first_old: Dict[tuple, Any] = {}
    for e in edits:  # oldest value per line and field
        first_old[(e["idx"], e["field"])] = e["old"]
    changes: Dict[int, Dict[str, Any]] = {}
    for (idx, field), old in first_old.items():
        changes.setdefault(idx, {"idx": idx})[field] = old if field != "text" or old else None
    return await apply_changes(store, media_id, list(changes.values()), "revert", "reverting a change")


async def restore(store, media_id: int, version_id: int) -> Dict[str, Any]:
    """Make the transcript what it was in a version (kept first as it is now)."""
    v = await version(store, version_id)
    if v["media_id"] != media_id:
        raise LookupError("that version belongs to another recording")
    now = await _lines(store, media_id)
    same_lines = [r["idx"] for r in now] == [r["idx"] for r in v["segments"]]
    await ensure_original(store, media_id)
    await snapshot(store, media_id, f"Before restoring “{v['label']}”", "auto")
    if same_lines:
        cur = {r["idx"]: r for r in now}
        changes = []
        for r in v["segments"]:
            c = cur[r["idx"]]
            ch: Dict[str, Any] = {"idx": r["idx"]}
            if (c["text"] or "") != (r["text"] or "") and r["text"]:
                ch["text"] = r["text"]
            if (c["speaker"] or "") != (r["speaker"] or ""):
                ch["speaker"] = r["speaker"] or ""
            if len(ch) > 1:
                changes.append(ch)
        res = await apply_changes(store, media_id, changes, "restore")
        blanks = [r["idx"] for r in v["segments"] if not r["text"] and cur[r["idx"]]["text"]]
        for idx in blanks:  # lines that were removed in that version
            await C.delete_segment(store, media_id, idx)
        return {**res, "changed": res["changed"] + len(blanks)}
    # a different segmentation (it was transcribed again since): put the whole version back
    segs = v["segments"]
    await store.save_segments(media_id, [(r["t0"], r["t1"], r["text"]) for r in segs], [r["speaker"] for r in segs],
                              [None] * len(segs), [r["translation"] for r in segs])
    await store.db.execute("INSERT INTO edits(media_id, idx, field, old, new, at, batch, source) VALUES "
                           "(?, NULL, 'restore', NULL, ?, ?, ?, 'restore')",
                           (media_id, v["label"], time.time(), uuid.uuid4().hex[:12]))
    await C._touch(store, media_id, time.time())
    await store.db.commit()
    await C.write_sidecars(store, media_id)
    return {"changed": len(segs), "replaced": True}


async def undo(store, media_id: int) -> Optional[Dict[str, Any]]:
    """Undo the most recent change still in effect (it stays in the history, marked undone)."""
    last = await store._one("SELECT COALESCE(batch, 'e' || id) AS batch FROM edits WHERE media_id = ? AND undone IS NULL "
                            "AND field != 'restore' ORDER BY id DESC LIMIT 1", (media_id,))
    if not last:
        return None
    edits = await store._all("SELECT id, idx, field, old FROM edits WHERE media_id = ? AND "
                             "COALESCE(batch, 'e' || id) = ? ORDER BY id DESC", (media_id, last["batch"]))
    for e in edits:  # newest first, so each line ends at its oldest value
        col = "text" if e["field"] == "text" else "speaker"
        await store.db.execute(f"UPDATE segments SET {col} = ? WHERE media_id = ? AND idx = ?",
                               (e["old"] if col == "speaker" else (e["old"] or ""), media_id, e["idx"]))
    now = time.time()
    await store.db.execute("UPDATE edits SET undone = ? WHERE media_id = ? AND COALESCE(batch, 'e' || id) = ?",
                           (now, media_id, last["batch"]))
    left = (await store.db.execute_fetchall("SELECT COUNT(*) FROM edits WHERE media_id = ? AND undone IS NULL",
                                            (media_id,)))[0][0]
    await C._touch(store, media_id, now if left else None)
    await store.db.commit()
    await C.write_sidecars(store, media_id)
    return {"batch": last["batch"], "lines": len({e["idx"] for e in edits})}
