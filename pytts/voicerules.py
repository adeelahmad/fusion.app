"""Voice rules, set on a collection: when one of its voices speaks in a recording, transcribe it (the whole
recording, or just their parts) or don't (the whole recording, or leave their parts out). Its voices are the
ones you pick, or everyone who speaks in its recordings (only the ones you've named, if you like).

A transcribe rule makes its voices count as known wherever only recordings with a known voice are transcribed
(only_known_voices, or a watched folder set that way); a don't rule always applies, and wins over the rest.
Leaving parts out happens before whisper hears them: those stretches are silenced, and any line still
attributed to those voices is dropped. Rules are read when a run starts."""

import json
import time
from typing import Any, Dict, List

ACTIONS = ("none", "transcribe", "skip")
SCOPES = ("file", "parts")
SOURCES = ("chosen", "members")
DEFAULT: Dict[str, Any] = {"action": "none", "scope": "file", "voices": "chosen", "named_only": True, "chosen": []}


def parse(text: Any) -> Dict[str, Any]:
    try:
        p = json.loads(text) if isinstance(text, str) and text else (text if isinstance(text, dict) else {})
    except ValueError:
        p = {}
    out = dict(DEFAULT)
    out.update({k: v for k, v in p.items() if k in DEFAULT})
    return out


def clean(policy: Dict[str, Any]) -> Dict[str, Any]:
    p = parse(policy)
    if p["action"] not in ACTIONS:
        raise ValueError(f"action: one of {', '.join(ACTIONS)}")
    if p["scope"] not in SCOPES:
        raise ValueError(f"scope: file or parts")
    if p["voices"] not in SOURCES:
        raise ValueError(f"voices: chosen or members")
    p["named_only"] = bool(p["named_only"])
    try:
        p["chosen"] = list(dict.fromkeys(int(v) for v in p["chosen"] or []))
    except (TypeError, ValueError):
        raise ValueError("chosen: voice ids") from None
    return p


async def voice_ids(store, cid: int, p: Dict[str, Any]) -> List[int]:
    """The voices a rule covers now (ids)."""
    if p["voices"] == "chosen":
        ids = p["chosen"]
        if not ids:
            return []
        rows = await store._all(f"SELECT id FROM voices WHERE id IN ({','.join('?' * len(ids))})", ids)
        return sorted(r["id"] for r in rows)
    rows = await store._all(
        "SELECT DISTINCT v.id FROM collection_members cm JOIN speakers sp ON sp.media_id = cm.media_id "
        "JOIN voices v ON v.id = sp.voice_id WHERE cm.collection_id = ?"
        + (" AND COALESCE(v.auto, 0) = 0" if p["named_only"] else ""), (cid,))
    return sorted(r["id"] for r in rows)


async def get(store, cid: int) -> Dict[str, Any]:
    """A collection's voice rule, and the voices it covers now (with how many recordings each is in)."""
    from . import collect as K
    row = await store._one("SELECT id, name, voice_policy FROM collections WHERE id = ?", (cid,))
    if not row:
        raise LookupError(f"no collection #{cid}")
    p = parse(row["voice_policy"])
    if p["voices"] == "members":
        await K.up_to_date(store)
    ids = await voice_ids(store, cid, p)
    voices: List[Dict[str, Any]] = []
    if ids:
        voices = await store._all(
            f"SELECT v.id, v.name, COALESCE(v.auto, 0) AS auto, (SELECT COUNT(DISTINCT sp.media_id) FROM speakers sp "
            f"WHERE sp.voice_id = v.id) AS recordings FROM voices v WHERE v.id IN ({','.join('?' * len(ids))}) "
            f"ORDER BY COALESCE(v.auto, 0), v.name COLLATE NOCASE", ids)
    return {"collection": cid, "name": row["name"], "policy": p, "voices": voices}


async def put(store, cid: int, policy: Dict[str, Any]) -> Dict[str, Any]:
    p = clean(policy)
    if not await store._one("SELECT 1 FROM collections WHERE id = ?", (cid,)):
        raise LookupError(f"no collection #{cid}")
    await store.db.execute("UPDATE collections SET voice_policy = ?, updated = ? WHERE id = ?",
                           (json.dumps(p), time.time(), cid))
    if await store._one("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'node_dirty'"):
        await store.db.execute("INSERT OR IGNORE INTO node_dirty(kind, ref) VALUES ('collection', ?)", (str(cid),))
    await store.db.commit()
    return await get(store, cid)


async def active(store, refresh: bool = True) -> List[Dict[str, Any]]:
    """The rules that do something: collection, name, action, scope and its voices' ids now."""
    from . import collect as K
    rows = await store._all("SELECT id, name, voice_policy FROM collections WHERE voice_policy IS NOT NULL "
                            "ORDER BY name COLLATE NOCASE")
    rules = [(r, parse(r["voice_policy"])) for r in rows]
    rules = [(r, p) for r, p in rules if p["action"] != "none"]
    if refresh and any(p["voices"] == "members" for _, p in rules):
        await K.ensure_fresh(store)
    out = []
    for r, p in rules:
        ids = await voice_ids(store, r["id"], p)
        if ids:
            out.append({"collection": r["id"], "name": r["name"], "action": p["action"], "scope": p["scope"],
                        "voices": ids})
    return out


def describe(rule: Dict[str, Any]) -> str:
    what = {("transcribe", "file"): "transcribe", ("transcribe", "parts"): "transcribe their parts",
            ("skip", "file"): "don't transcribe", ("skip", "parts"): "leave their parts out"}[(rule["action"], rule["scope"])]
    return f"“{rule['name']}”: {what}"


async def waiting(store, media_id: int, rules: List[Dict[str, Any]], known_only: bool, named_count: bool) -> str:
    """For a recording catalogued with its voices only: why it still isn't transcribed ('' when it now would be)."""
    voices = await store.voices_of(media_id)
    ids = {v["id"] for v in voices}
    for r in rules:
        if r["action"] == "skip" and r["scope"] == "file" and ids & set(r["voices"]):
            names = ", ".join(v["name"] for v in voices if v["id"] in r["voices"])
            return f"voices indexed; {names} speaks in it and {describe(r)}"
    left_out = set().union(*[set(r["voices"]) for r in rules if r["action"] == "skip"])
    if ids and ids <= left_out:
        return "voices indexed; only voices the voice rules leave out speak in it"
    if not known_only:
        return ""
    if named_count and any(not v["auto"] for v in voices):
        return ""
    if any(r["action"] == "transcribe" and ids & set(r["voices"]) for r in rules):
        return ""
    return "voices indexed; no known voice speaks in it yet"
