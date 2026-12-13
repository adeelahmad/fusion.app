"""Claims: what the recordings say is (or isn't, or might be) so - "the shop will open in March", "she denied taking
the loan" - each about someone or something on the graph, with the words that say it, who said it and when.

The AI model reads a recording a piece at a time and lists the claims in it. Only grounded ones stay: a claim whose
quote isn't in the lines (copied exactly, or near enough once case and spaces are set aside) is dropped, so nothing
is made up. Its subject and object are matched to the graph's names (or their other names, or the speakers).
Extracting a recording again replaces its claims; a status you set by hand is kept when the same claim comes back."""

import asyncio
import json
import re
import time
from typing import Any, Callable, Dict, List, Optional, Sequence

from . import graph as G
from .dbpedia import key
from .graph_llm import _lines, chunk, ground

STATUSES = ("true", "false", "suspected")

SYSTEM = """You read a conversation transcript - numbered lines, each with who said it - and list its claims: \
statements that something is, was or will be so (facts, plans, promises, accusations, denials, opinions stated as \
fact, amounts of money, dates of events).

Reply with one JSON object and nothing else:
{"claims": [{"subject": "who or what the claim is about", "object": "the other person or thing it involves, or \
empty", "type": "one or two words: plan, promise, fact, accusation, denial, opinion, money, event, health, work...", \
"claim": "the claim in one plain sentence", "status": "true|false|suspected", "date": "when it is (was, will be) \
so, as said, or empty", "value": "an amount or number it states, or empty", "quote": "exact words from the lines", \
"line": the line number}]}

Rules:
- status: true when it is stated as so, false when it is denied, suspected when it is doubtful, hearsay or a guess.
- The quote is copied exactly from one line (a few words up to a sentence), never paraphrased or translated.
- Subjects and objects by name as said; the speakers are people, named as shown before their lines.
- Only claims with substance: no greetings, small talk or questions."""


def _claims(text: str) -> List[Dict[str, Any]]:
    """The claims in a reply; when the JSON is cut off or broken, the ones that are complete."""
    t = re.sub(r"^```(?:json)?\s*|\s*```\s*$", "", (text or "").strip(), flags=re.S)
    start, end = t.find("{"), t.rfind("}")
    if start >= 0 and end > start:
        try:
            doc = json.loads(t[start:end + 1])
            if isinstance(doc, dict):
                return [x for x in doc.get("claims") or [] if isinstance(x, dict)]
        except ValueError:
            pass
    out: List[Dict[str, Any]] = []
    m = re.search(r'"claims"\s*:\s*\[', t)
    if not m:
        return out
    dec = json.JSONDecoder()
    i = m.end()
    while True:
        while i < len(t) and t[i] in " \t\r\n,":
            i += 1
        if i >= len(t) or t[i] != "{":
            break
        try:
            obj, i = dec.raw_decode(t, i)
        except ValueError:
            break
        if isinstance(obj, dict):
            out.append(obj)
    return out


async def _entity(store, name: str, speakers: Dict[str, Dict[str, Any]]) -> Optional[int]:
    """The graph's entity for a name: by its key, another name of it, or the speaker's voice."""
    k = key(name or "")
    if not k:
        return None
    row = await store._one("SELECT id FROM kg_entities WHERE key = ? AND hidden = 0 ORDER BY voice_id IS NULL, id LIMIT 1", (k,))
    if row:
        return row["id"]
    row = await store._one("SELECT a.entity_id AS id FROM kg_aliases a JOIN kg_entities e ON e.id = a.entity_id WHERE "
                           "a.key = ? AND e.hidden = 0 LIMIT 1", (k,))
    if row:
        return row["id"]
    sp = speakers.get(name) or next((s for w, s in speakers.items() if key(w) == k), None)
    if sp and sp.get("voice_id"):
        row = await store._one("SELECT id FROM kg_entities WHERE voice_id = ? ORDER BY id LIMIT 1", (sp["voice_id"],))
        if row:
            return row["id"]
    return None


def _prompt(m: Dict[str, Any], speakers: Dict[str, Dict[str, Any]], piece: List[Dict[str, Any]], part: int,
            parts: int) -> str:
    import datetime as _dt
    head = [f"Recording: {m['title'] or (m['name'] or '').rsplit('.', 1)[0]}"
            + (f", recorded {_dt.datetime.fromtimestamp(m['dated']).date().isoformat()}" if m.get("dated") else "")]
    if speakers:
        head.append("Speakers: " + ", ".join(w + ("" if s["named"] else " (not named yet)") for w, s in speakers.items()))
    if parts > 1:
        head.append(f"Part {part} of {parts} of the transcript.")
    return "\n".join(head) + "\n\nLines:\n" + "\n".join(s["shown"] for s in piece)


async def extract_file(store, cfg: Any, client, media_id: int,
                       progress: Optional[Callable[[Dict[str, Any]], None]] = None) -> Dict[str, Any]:
    """One recording's claims, through the AI model; what it had before is replaced (statuses you set are kept)."""
    await G.ensure(store)
    m, lines, speakers = await _lines(store, media_id)
    if not lines:
        return {"media_id": media_id, "claims": 0, "dropped": 0, "note": "no transcript"}
    pieces = chunk(lines, max(1000, int(getattr(cfg, "graph_refine_chars", 6000) or 6000)))
    max_tokens = max(3000, int(getattr(cfg, "ai_max_tokens", 2000) or 2000))
    found: List[tuple] = []

    async def ask(piece: List[Dict[str, Any]], part: int, parts: int, depth: int = 0) -> None:
        msgs = [{"role": "system", "content": SYSTEM}, {"role": "user", "content": _prompt(m, speakers, piece, part, parts)}]
        reply = await asyncio.to_thread(client.chat, msgs, None, None, max_tokens, 0.1, f"claims: {m['name']}")
        if reply.finish == "length" and depth < 2 and len(piece) > 3:  # cut off: in halves
            half = len(piece) // 2
            await ask(piece[:half], part, parts, depth + 1)
            await ask(piece[half:], part, parts, depth + 1)
            return
        for c in _claims(reply.content):
            found.append((c, piece))

    for i, piece in enumerate(pieces):
        await ask(piece, i + 1, len(pieces))
        if progress:
            progress({"type": "progress", "media_id": media_id, "part": i + 1, "parts": len(pieces)})
    kept_status = {(r["claim"] or "").strip().lower(): r["status"] for r in await store._all(
        "SELECT claim, status FROM kg_claims WHERE media_id = ? AND model = 'you'", (media_id,))}
    await store.db.execute("DELETE FROM kg_claims WHERE media_id = ?", (media_id,))
    t = time.time()
    model = getattr(client, "model", "") or ""
    rows, dropped, seen = [], 0, set()
    for c, piece in found:
        claim = re.sub(r"\s+", " ", str(c.get("claim") or "")).strip()
        g = ground(str(c.get("quote") or ""), piece)
        if not claim or not g:
            dropped += 1
            continue
        s, a, b = g
        dedup = (claim.lower(), s["idx"])
        if dedup in seen:
            continue
        seen.add(dedup)
        status = str(c.get("status") or "true").strip().lower()
        status = status if status in STATUSES else "suspected"
        mine = kept_status.get(claim.lower())
        subject = re.sub(r"\s+", " ", str(c.get("subject") or "")).strip()[:200]
        obj = re.sub(r"\s+", " ", str(c.get("object") or "")).strip()[:200]
        rows.append((media_id, s["idx"], s["t0"], subject or None, obj or None,
                     await _entity(store, subject, speakers) if subject else None,
                     await _entity(store, obj, speakers) if obj else None,
                     re.sub(r"\s+", " ", str(c.get("type") or "")).strip().lower()[:40] or None, claim[:1000],
                     str(c.get("value") or "").strip()[:200] or None, str(c.get("date") or "").strip()[:100] or None,
                     mine or status, (s["text"] or "")[a:b], 1, s.get("who") or s["speaker"], "you" if mine else model, t))
    await store.db.executemany(
        "INSERT INTO kg_claims(media_id, idx, t, subject, object, subject_id, object_id, type, claim, value, date, status, "
        "quote, verified, said_by, model, created) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)", rows)
    await store.db.commit()
    return {"media_id": media_id, "claims": len(rows), "dropped": dropped, "parts": len(pieces)}


async def extract(store, cfg: Any, client, ids: Sequence[int],
                  progress: Optional[Callable[[Dict[str, Any]], None]] = None) -> Dict[str, Any]:
    """The recordings picked, one after another."""
    out: Dict[str, Any] = {"recordings": 0, "claims": 0, "dropped": 0, "failed": []}
    for n, mid in enumerate(ids):
        try:
            r = await extract_file(store, cfg, client, mid, progress)
            out["recordings"] += 1
            out["claims"] += r["claims"]
            out["dropped"] += r["dropped"]
            if progress:
                progress({"type": "file", "done": n + 1, "total": len(ids), **r})
        except LookupError:
            continue
        except Exception as e:
            try:
                await store.db.rollback()
            except Exception:
                pass
            out["failed"].append({"media_id": mid, "error": f"{type(e).__name__}: {e}"})
            if progress:
                progress({"type": "file", "done": n + 1, "total": len(ids), "media_id": mid, "error": str(e)})
            if type(e).__name__ == "LLMError" and "not set up" in str(e).lower():
                break
    return out


async def listing(store, q: str = "", media_id: Optional[int] = None, entity: Optional[int] = None,
                  status: str = "", kind: str = "", page: int = 1, per: int = 50) -> Dict[str, Any]:
    """A page of claims, newest recordings first: matching words (in the claim, its quote, subject or object), one
    recording, one entity (as subject or object), a status or a type."""
    await G.ensure(store)
    where, args = ["1"], []
    if q.strip():
        like = f"%{q.strip()}%"
        where.append("(c.claim LIKE ? OR c.quote LIKE ? OR c.subject LIKE ? OR c.object LIKE ?)")
        args += [like] * 4
    if media_id:
        where.append("c.media_id = ?")
        args.append(int(media_id))
    if entity:
        where.append("(c.subject_id = ? OR c.object_id = ?)")
        args += [int(entity), int(entity)]
    if status in STATUSES:
        where.append("c.status = ?")
        args.append(status)
    if kind:
        where.append("c.type = ?")
        args.append(kind)
    w = " AND ".join(where)
    total = (await store._one(f"SELECT COUNT(*) AS n FROM kg_claims c WHERE {w}", args))["n"]
    rows = await store._all(
        f"SELECT c.*, COALESCE(m.title, m.name) AS title, m.dated, es.name AS subject_name, eo.name AS object_name FROM "
        f"kg_claims c JOIN media m ON m.id = c.media_id LEFT JOIN kg_entities es ON es.id = c.subject_id LEFT JOIN "
        f"kg_entities eo ON eo.id = c.object_id WHERE {w} ORDER BY m.dated DESC, c.media_id DESC, c.idx LIMIT ? OFFSET ?",
        [*args, per, max(0, page - 1) * per])
    for r in rows:
        r["title"] = G._stem(r["title"] or "")
    counts = {r["status"] or "?": r["n"] for r in await store._all(
        "SELECT status, COUNT(*) AS n FROM kg_claims GROUP BY status")}
    types = await store._all("SELECT type, COUNT(*) AS n FROM kg_claims WHERE type IS NOT NULL GROUP BY type "
                             "ORDER BY n DESC LIMIT 30")
    done = (await store._one("SELECT COUNT(DISTINCT media_id) AS n FROM kg_claims"))["n"]
    return {"claims": rows, "total": total, "page": page, "per": per, "statuses": counts, "types": types,
            "recordings": done}


async def set_status(store, cid: int, status: str) -> Dict[str, Any]:
    """Your say on a claim (true, false or suspected): kept when its recording is read again."""
    if status not in STATUSES:
        raise ValueError("status: true, false or suspected")
    cur = await store.db.execute("UPDATE kg_claims SET status = ?, model = 'you' WHERE id = ?", (status, int(cid)))
    if not cur.rowcount:
        raise LookupError("no such claim")
    await store.db.commit()
    return {"id": int(cid), "status": status}


async def delete(store, cid: int) -> None:
    await store.db.execute("DELETE FROM kg_claims WHERE id = ?", (int(cid),))
    await store.db.commit()
