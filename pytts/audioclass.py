"""What each recording is: a conversation, music, or a mix of both, as the speech check found it and as you set it.

The speech check (inaVAMOS, while transcribing) tells music from speech and skips music-only recordings; what it
found is in results.speech, and the catalogue keeps it as the recording's class (media_class.auto, by trigger).
You can set another (media_class.chosen), which wins. Music is kept out of everything else (search, the library,
collections, people, the graph, the dashboard, words, questions) and listed on its own page (Settings > Music);
moving a recording out of music transcribes it when it was skipped as music."""

import json
import time
from typing import Any, Dict, Optional

CLASSES = ("conversation", "mixed", "music")
# the recordings set apart, for `m.id NOT IN {MUSIC}`: the music, and copies hidden as duplicates (dedup.py: their
# class is 'duplicate' while hidden)
MUSIC = "(SELECT media_id FROM media_class WHERE COALESCE(chosen, auto) IN ('music', 'duplicate'))"
# the music alone (how many there are)
MUSIC_ONLY = "(SELECT media_id FROM media_class WHERE COALESCE(chosen, auto) = 'music')"
SET_APART = ("music", "duplicate")
# a recording's class in a query over media m (NULL: not checked and not set, so taken as a conversation)
CLASS = "(SELECT COALESCE(c.chosen, c.auto) FROM media_class c WHERE c.media_id = m.id)"
TAG_KEYS = ("title", "artist", "album")


def not_music(col: str = "m.id") -> str:
    return f"{col} NOT IN {MUSIC}"


def _speech(raw: Any) -> Dict[str, Any]:
    if isinstance(raw, dict):
        return raw
    try:
        v = json.loads(raw) if raw else {}
    except (TypeError, ValueError):
        return {}
    return v if isinstance(v, dict) else {}


def shape(row: Dict[str, Any]) -> Dict[str, Any]:
    """The class of a recording (row: id, kind, status, speech, auto, chosen, chosen_at) as the API gives it."""
    sp = _speech(row.get("speech"))
    category = sp.get("category")
    return {"id": row["id"], "class": row.get("chosen") or row.get("auto") or "conversation",
            "auto": row.get("auto"), "chosen": row.get("chosen"), "chosen_at": row.get("chosen_at"),
            "category": category if isinstance(category, str) else None, "speech_s": sp.get("inavamos_speech_s"),
            "kind": row.get("kind"), "status": row.get("status"),
            "skipped_as_music": row.get("kind") == "no speech" and category == "music_likely"}


SELECT = ("SELECT m.id, r.kind, r.status, r.speech, c.auto, c.chosen, c.chosen_at FROM media m "
          "LEFT JOIN results r ON r.media_id = m.id LEFT JOIN media_class c ON c.media_id = m.id")


async def get(store, media_id: int) -> Dict[str, Any]:
    row = await store._one(f"{SELECT} WHERE m.id = ?", (media_id,))
    if not row:
        raise KeyError("no such file")
    return shape(row)


async def choose(store, media_id: int, cls: Optional[str]) -> Dict[str, Any]:
    """Set a recording's class (None: go back to what the speech check found). Gives the class as get() does,
    with `transcribe`: whether it needs transcribing now (it was skipped as music and isn't music any more)."""
    if cls is not None and cls not in CLASSES:
        raise ValueError(f"a class is one of: {', '.join(CLASSES)} (or auto)")
    await get(store, media_id)
    await store.db.execute(
        "INSERT INTO media_class(media_id, chosen, chosen_at) VALUES (?, ?, ?) ON CONFLICT(media_id) DO UPDATE SET "
        "chosen = excluded.chosen, chosen_at = excluded.chosen_at", (media_id, cls, time.time() if cls else None))
    out = await get(store, media_id)
    if out["class"] == "music":  # out of the graph too (built again from its transcript if it stops being music)
        for table in ("kg_evidence", "kg_claims", "kg_files"):
            await store.db.execute(f"DELETE FROM {table} WHERE media_id = ?", (media_id,))
    await store.db.commit()
    out["transcribe"] = out["skipped_as_music"] and out["class"] != "music"
    return out


def _tags(raw: Any, edits: Dict[str, Optional[str]]) -> Dict[str, str]:
    """title, artist and album from a recording's container tags (any case), as edited."""
    try:
        tags = json.loads(raw) if isinstance(raw, str) and raw else {}
    except ValueError:
        tags = {}
    lowered = {}
    if isinstance(tags, dict):
        for k, v in tags.items():
            if isinstance(k, str) and "." not in k:
                lowered.setdefault(k.lower(), v)
    for k, v in edits.items():
        lowered[k.lower()] = v
    return {k: str(lowered[k]) for k in TAG_KEYS if lowered.get(k) not in (None, "")}


async def music(store, q: str = "", page: int = 1, per: int = 50) -> Dict[str, Any]:
    """The recordings that are music (newest first), for the music page; q: in their name, title or tags."""
    page, per = max(1, int(page)), max(1, min(200, int(per)))
    where, args = "WHERE COALESCE(c.chosen, c.auto) = 'music'", []
    q = (q or "").strip()
    if q:
        like = f"%{q}%"
        where += (" AND (m.name LIKE ? OR COALESCE(m.title, '') LIKE ? OR COALESCE(m.tags, '') LIKE ? OR EXISTS "
                  "(SELECT 1 FROM media_tag_edits e WHERE e.media_id = m.id AND e.value LIKE ?))")
        args += [like, like, like, like]
    frm = "FROM media_class c JOIN media m ON m.id = c.media_id LEFT JOIN results r ON r.media_id = m.id"
    total = (await store.db.execute_fetchall(f"SELECT COUNT(*) {frm} {where}", args))[0][0]
    rows = await store._all(
        f"SELECT m.id, m.path, m.name, m.title, m.dir, m.ext, m.duration, m.dated, m.size, m.tags, r.kind, r.status, "
        f"r.speech, c.auto, c.chosen, c.chosen_at {frm} {where} ORDER BY m.dated DESC, m.id DESC LIMIT ? OFFSET ?",
        args + [per, (page - 1) * per])
    ids = [r["id"] for r in rows]
    edits: Dict[int, Dict[str, Optional[str]]] = {}
    if ids:
        for e in await store._all(f"SELECT media_id, key, value FROM media_tag_edits WHERE media_id IN "
                                  f"({', '.join('?' * len(ids))}) ORDER BY media_id, key", ids):
            edits.setdefault(e["media_id"], {})[e["key"]] = e["value"]
    out = []
    for r in rows:
        c = shape(r)
        out.append({"id": r["id"], "path": r["path"], "name": r["name"], "title": r["title"], "dir": r["dir"],
                    "ext": r["ext"], "duration": r["duration"], "dated": r["dated"], "size": r["size"],
                    "kind": r["kind"], "status": r["status"], "class": c["class"], "auto": c["auto"],
                    "chosen": c["chosen"], "chosen_at": c["chosen_at"], "category": c["category"],
                    "skipped_as_music": c["skipped_as_music"], "tags": _tags(r["tags"], edits.get(r["id"], {}))})
    return {"total": total, "page": page, "per_page": per, "q": q, "results": out}


async def counts(store) -> Dict[str, int]:
    """How many recordings are in each class (not checked and not set: conversation)."""
    rows = await store.db.execute_fetchall(
        "SELECT COALESCE(c.chosen, c.auto, 'conversation'), COUNT(*) FROM media m LEFT JOIN media_class c "
        "ON c.media_id = m.id GROUP BY 1")
    out = {k: 0 for k in CLASSES}
    for k, n in rows:
        out[k] = out.get(k, 0) + n
    return out
