"""One person or thing, in depth: the lines around each place it's said (for stepping through them), and a profile
written by AI from what the recordings say about it - its lines, its connections, the claims about it - where every
statement cites the line it comes from. A citation that points at no line is taken out, so the profile says nothing
the recordings don't."""

import asyncio
import json
import re
import time
from typing import Any, Dict, List, Optional

from . import graph as G

SYSTEM = """You write a short profile of one person or thing from what recorded conversations say about it: who or \
what it is, what is said about it, how it is connected to others, what happened when. Use only the numbered lines and \
facts given; cite each statement with the numbers of the lines it comes from, like [3] or [3][7]. Say plainly when \
something is unclear or the lines disagree. Write in Markdown: a one-sentence summary first, then short sections. No \
preamble, no guesses beyond the lines."""


async def context(store, media_id: int, idx: int, around: int = 3) -> Dict[str, Any]:
    """The lines around one line of a recording (who said each, when), for reading a mention in its place."""
    around = max(0, min(20, int(around)))
    rows = await store._all(
        "SELECT s.idx, s.t0, s.t1, s.speaker, s.text, COALESCE(v.name, s.speaker) AS who FROM segments s LEFT JOIN speakers "
        "sp ON sp.media_id = s.media_id AND sp.label = s.speaker LEFT JOIN voices v ON v.id = sp.voice_id WHERE "
        "s.media_id = ? AND s.idx BETWEEN ? AND ? ORDER BY s.idx", (int(media_id), int(idx) - around, int(idx) + around))
    m = await store._one("SELECT id, COALESCE(title, name) AS title, dated FROM media WHERE id = ?", (int(media_id),))
    if not m:
        raise LookupError("no such recording")
    return {"media_id": m["id"], "title": G._stem(m["title"] or ""), "dated": m["dated"], "idx": int(idx), "lines": rows}


async def _material(store, eid: int, limit: int = 80) -> Dict[str, Any]:
    e = await G.entity(store, eid, evidence_limit=400)
    lines: List[Dict[str, Any]] = []
    seen = set()
    # spread over its recordings: a few lines from each, oldest first, up to the limit
    files = e["files"]
    per = max(2, limit // max(1, len(files)))
    for f in files:
        for it in f["items"][:per]:
            if it["idx"] < 0 or (f["media_id"], it["idx"]) in seen or not it.get("line"):
                continue
            seen.add((f["media_id"], it["idx"]))
            lines.append({"n": len(lines) + 1, "media_id": f["media_id"], "title": f["name"], "dated": f["dated"],
                          "idx": it["idx"], "t": it["t"], "who": it["said_by"], "text": it["line"]})
            if len(lines) >= limit:
                break
        if len(lines) >= limit:
            break
    claims = await store._all(
        "SELECT c.claim, c.status, c.date, c.said_by, COALESCE(m.title, m.name) AS title FROM kg_claims c JOIN media m ON "
        "m.id = c.media_id WHERE c.subject_id = ? OR c.object_id = ? ORDER BY m.dated LIMIT 30", (eid, eid))
    return {"entity": e, "lines": lines, "claims": claims}


async def profile(store, cfg: Any, client, eid: int) -> Dict[str, Any]:
    """Write (or write again) the profile of entity `eid`; kept with the entity: {text, sources, model, written}."""
    import datetime as _dt
    await G.ensure(store)
    mat = await _material(store, eid)
    e = mat["entity"]["entity"]
    if not mat["lines"]:
        raise ValueError("nothing is said about it in the recordings yet")
    day = lambda ts: _dt.datetime.fromtimestamp(ts).date().isoformat() if ts else "undated"  # noqa: E731
    rels = [f"- {e['name']} {r['type']} {r['other_name']}" if r["src"] == e["id"] else f"- {r['other_name']} {r['type']} {e['name']}"
            for r in mat["entity"]["relations"][:40] if not r["hidden"]]
    text = (f"About: {e['name']} ({e['type']})" + (f", also called {', '.join(a['alias'] for a in mat['entity']['aliases'][:8])}"
                                                   if mat["entity"]["aliases"] else "")
            + (f"\nYour notes: {e['notes']}" if e.get("notes") else "")
            + "\n\nLines:\n" + "\n".join(f"[{x['n']}] {day(x['dated'])}, {x['title']}, {x['who'] or '?'}: {x['text']}"
                                         for x in mat["lines"])
            + ("\n\nConnections:\n" + "\n".join(rels) if rels else "")
            + ("\n\nClaims read from the recordings:\n" + "\n".join(
                f"- {c['claim']} ({'stated' if c['status'] == 'true' else 'denied' if c['status'] == 'false' else 'uncertain'}"
                f", {c['said_by'] or '?'} in {G._stem(c['title'] or '')})" for c in mat["claims"]) if mat["claims"] else ""))
    max_tokens = max(1200, int(getattr(cfg, "ai_max_tokens", 2000) or 2000))
    msgs = [{"role": "system", "content": SYSTEM}, {"role": "user", "content": text}]
    reply = await asyncio.to_thread(client.chat, msgs, None, None, max_tokens, 0.2, f"profile: {e['name']}")
    body = re.sub(r"^```(?:markdown)?\s*|\s*```\s*$", "", (reply.content or "").strip(), flags=re.S)
    known = {x["n"] for x in mat["lines"]}
    dropped = 0

    def keep(m: "re.Match[str]") -> str:
        nonlocal dropped
        if int(m.group(1)) in known:
            return m.group(0)
        dropped += 1
        return ""
    body = re.sub(r"\[(\d+)\]", keep, body)
    body = re.sub(r"[ \t]+([.,;:!?])", r"\1", body).strip()  # where a citation was taken out
    cited = sorted({int(n) for n in re.findall(r"\[(\d+)\]", body)})
    sources = [{k: x[k] for k in ("n", "media_id", "title", "dated", "idx", "t", "who", "text")} for x in mat["lines"]
               if x["n"] in cited]
    out = {"text": body, "sources": sources, "model": getattr(client, "model", "") or "", "written": time.time(),
           "dropped_citations": dropped}
    await store.db.execute("UPDATE kg_entities SET profile = ?, profiled = ? WHERE id = ?", (json.dumps(out), out["written"], eid))
    await store.db.commit()
    return out


def read_profile(e: Dict[str, Any]) -> Optional[Dict[str, Any]]:
    try:
        return json.loads(e["profile"]) if e.get("profile") else None
    except (ValueError, TypeError):
        return None
