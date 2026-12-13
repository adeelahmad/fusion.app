"""Refining recordings' graphs with AI: the recordings you pick go through the AI model, a piece of transcript at a
time, for what words and rules can't tell - what kind of thing a name is, a line about it, and typed relations
("works at", "is the manager of", "will travel to") - each with the words that say so.

Only what's grounded stays: a name or a relation whose quote isn't in the lines (copied exactly, or near enough
once case and spaces are set aside) is dropped. Speakers are people: a relation to "Hina" the speaker is a relation
to Hina's voice. Refining again replaces what AI found before in that recording; what words and rules found, and
your edits, stay."""

import asyncio
import json
import re
import time
from typing import Any, Callable, Dict, List, Optional, Sequence, Tuple

from . import graph as G
from .dbpedia import key

SYSTEM = """You read a conversation transcript - numbered lines, each with who said it - and build a knowledge graph \
of what it mentions: people, organisations, places, occasions (events), dates, products and ideas, and how they are \
related.

Reply with one JSON object and nothing else:
{"entities": [{"name": "...", "original_name": "...", "type": "Person|Organization|Location|Event|Date|Product|Concept|Other", \
"description": "one short sentence, from what is said", "quotes": ["exact words from the lines"]}],
 "relations": [{"source": "a name", "target": "a name", "type": "a short verb phrase: works at, is the manager of, \
will travel to", "description": "...", "quote": "exact words from the lines", "stated": true}]}

Rules:
- Quotes are copied exactly from the lines (a few words up to a sentence), never paraphrased or translated.
- Names as said. A name in another script: a Latin spelling in "name", the original in "original_name".
- The speakers are people; use their names as shown before their lines.
- "stated": true when the words say it, false when you infer it.
- No filler words, pronouns or common nouns as entities; no relation without a quote."""


def _salvage(text: str) -> Dict[str, List[Dict[str, Any]]]:
    """The JSON object in a reply; when it's cut off or broken, the entities and relations that are complete."""
    t = re.sub(r"^```(?:json)?\s*|\s*```\s*$", "", (text or "").strip(), flags=re.S)
    start, end = t.find("{"), t.rfind("}")
    if start >= 0 and end > start:
        try:
            doc = json.loads(t[start:end + 1])
            if isinstance(doc, dict):
                return {"entities": [x for x in doc.get("entities") or [] if isinstance(x, dict)],
                        "relations": [x for x in doc.get("relations") or [] if isinstance(x, dict)]}
        except ValueError:
            pass
    out: Dict[str, List[Dict[str, Any]]] = {"entities": [], "relations": []}
    dec = json.JSONDecoder()
    for field in out:
        m = re.search(r'"%s"\s*:\s*\[' % field, t)
        if not m:
            continue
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
                out[field].append(obj)
    return out


def _norm(s: str) -> str:
    return re.sub(r"\s+", " ", (s or "").strip().lower())


def _squeeze(text: str) -> Tuple[str, List[int]]:
    """Lower case with runs of spaces as one, and where each character came from."""
    chars, pos, space = [], [], False
    for i, ch in enumerate(text):
        if ch.isspace():
            if space:
                continue
            chars.append(" ")
            space = True
        else:
            chars.append(ch.lower())
            space = False
        pos.append(i)
    return "".join(chars), pos


def ground(quote: str, lines: Sequence[Dict[str, Any]]) -> Optional[Tuple[Dict[str, Any], int, int]]:
    """Where a quote is in the lines: (line, start, end) - exactly, else ignoring case and runs of spaces."""
    q = (quote or "").strip().strip('"“”').strip()
    if len(q) < 2:
        return None
    for s in lines:
        i = (s["text"] or "").find(q)
        if i >= 0:
            return s, i, i + len(q)
    nq, _ = _squeeze(q)
    for s in lines:
        sq, pos = _squeeze(s["text"] or "")
        j = sq.find(nq)
        if j >= 0:
            return s, pos[j], pos[j + len(nq) - 1] + 1
    return None


def chunk(lines: Sequence[Dict[str, Any]], max_chars: int, overlap: int = 2) -> List[List[Dict[str, Any]]]:
    out, cur, size = [], [], 0
    for s in lines:
        n = len(s["shown"]) + 1
        if cur and size + n > max_chars:
            out.append(cur)
            cur = cur[-overlap:] if overlap else []
            size = sum(len(x["shown"]) + 1 for x in cur)
        cur.append(s)
        size += n
    if cur:
        out.append(cur)
    return out


async def _lines(store, media_id: int) -> Tuple[Dict[str, Any], List[Dict[str, Any]], Dict[str, Dict[str, Any]]]:
    m = await store._one("SELECT id, name, title, dated FROM media WHERE id = ?", (media_id,))
    if not m:
        raise LookupError("no such recording")
    rows = await store._all(
        "SELECT s.idx, s.t0, s.t1, s.speaker, s.text, sp.voice_id, v.name AS vname, COALESCE(v.auto, 0) AS auto "
        "FROM segments s LEFT JOIN speakers sp ON sp.media_id = s.media_id AND sp.label = s.speaker LEFT JOIN voices v "
        "ON v.id = sp.voice_id WHERE s.media_id = ? ORDER BY s.idx", (media_id,))
    speakers: Dict[str, Dict[str, Any]] = {}
    for r in rows:
        who = r["vname"] or r["speaker"] or "?"
        r["who"] = who
        r["shown"] = f"[{r['idx']}] {who}: {r['text']}"
        if r["speaker"] and who not in speakers:
            speakers[who] = {"label": r["speaker"], "voice_id": r["voice_id"], "named": bool(r["vname"]) and not r["auto"]}
    return m, rows, speakers


def _prompt(m: Dict[str, Any], speakers: Dict[str, Dict[str, Any]], known: List[Tuple[str, str]],
            piece: List[Dict[str, Any]], part: int, parts: int) -> str:
    import datetime as _dt
    named = [w for w, s in speakers.items() if s["named"]]
    others = [w for w, s in speakers.items() if not s["named"]]
    head = [f"Recording: {m['title'] or (m['name'] or '').rsplit('.', 1)[0]}"
            + (f", recorded {_dt.datetime.fromtimestamp(m['dated']).date().isoformat()}" if m.get("dated") else "")]
    if named or others:
        head.append("Speakers: " + ", ".join(named + [f"{o} (not named yet)" for o in others]))
    if known:
        head.append("Names found so far (use these names when it's them): "
                    + "; ".join(f"{n} ({t})" for n, t in known[:40]))
    if parts > 1:
        head.append(f"Part {part} of {parts} of the transcript.")
    return "\n".join(head) + "\n\nLines:\n" + "\n".join(s["shown"] for s in piece)


async def refine_file(store, cfg: Any, client, media_id: int, progress: Optional[Callable[[Dict[str, Any]], None]] = None,
                      ctx: Optional["G.Context"] = None) -> Dict[str, Any]:
    """One recording through the AI model; its AI-found entities and relations replaced."""
    await G.ensure(store)
    m, lines, speakers = await _lines(store, media_id)
    if not lines:
        return {"media_id": media_id, "entities": 0, "relations": 0, "note": "no transcript"}
    ctx = ctx or await G.context(store)
    known = [(r["name"], r["type"]) for r in await store._all(
        "SELECT e.name, e.type, COUNT(*) AS n FROM kg_evidence v JOIN kg_entities e ON e.id = v.entity_id WHERE "
        "v.media_id = ? AND e.voice_id IS NULL AND v.idx >= 0 GROUP BY e.id ORDER BY n DESC LIMIT 40", (media_id,))]
    pieces = chunk(lines, max(1000, int(getattr(cfg, "graph_refine_chars", 6000) or 6000)))
    max_tokens = max(3000, int(getattr(cfg, "ai_max_tokens", 2000) or 2000))
    found_e: List[Tuple[Dict[str, Any], List[Dict[str, Any]]]] = []
    found_r: List[Tuple[Dict[str, Any], List[Dict[str, Any]]]] = []
    seen_names: List[Tuple[str, str]] = list(known)
    dropped = 0

    async def ask(piece: List[Dict[str, Any]], part: int, parts: int, depth: int = 0) -> None:
        nonlocal dropped
        msgs = [{"role": "system", "content": SYSTEM},
                {"role": "user", "content": _prompt(m, speakers, seen_names[-40:], piece, part, parts)}]
        reply = await asyncio.to_thread(client.chat, msgs, None, None, max_tokens, 0.1, f"graph: {m['name']}")
        doc = _salvage(reply.content)
        if reply.finish == "length" and depth < 2 and len(piece) > 3:  # cut off: in halves
            half = len(piece) // 2
            await ask(piece[:half], part, parts, depth + 1)
            await ask(piece[half:], part, parts, depth + 1)
            return
        for e in doc["entities"]:
            found_e.append((e, piece))
            if e.get("name") and e.get("type"):
                seen_names.append((str(e["name"]), str(e["type"])))
        for r in doc["relations"]:
            found_r.append((r, piece))

    for i, piece in enumerate(pieces):
        await ask(piece, i + 1, len(pieces))
        if progress:
            progress({"type": "progress", "media_id": media_id, "part": i + 1, "parts": len(pieces)})
    before = {r["entity_id"] for r in await store._all(
        "SELECT DISTINCT entity_id FROM kg_evidence WHERE media_id = ? AND origin = 'llm' AND entity_id IS NOT NULL", (media_id,))}
    await store.db.execute("DELETE FROM kg_evidence WHERE media_id = ? AND origin = 'llm'", (media_id,))
    res = G._Resolver(store, ctx)
    t = time.time()
    names: Dict[str, int] = {}  # name key -> entity

    async def speaker_entity(name: str) -> Optional[int]:
        sp = speakers.get(name) or next((s for w, s in speakers.items() if key(w) == key(name)), None)
        if not sp or not sp["voice_id"]:
            return None
        row = await store._one("SELECT id FROM kg_entities WHERE voice_id = ? ORDER BY id LIMIT 1", (sp["voice_id"],))
        if row:
            return row["id"]
        v = await store._one("SELECT name FROM voices WHERE id = ?", (sp["voice_id"],))
        return await res._new(v["name"], "Person", key(v["name"]), None, None, "llm", voice_id=sp["voice_id"])

    rows: List[tuple] = []
    ents = 0
    for e, piece in found_e:
        name = re.sub(r"\s+", " ", str(e.get("name") or "")).strip()
        typ = str(e.get("type") or "Other").strip().title()
        typ = {"Organisation": "Organization", "Place": "Location", "Occasion": "Event", "Idea": "Concept"}.get(typ, typ)
        if typ not in G.TYPES:
            typ = "Other"
        if not name or key(name) in ctx.stop or key(name) in ctx.bans:
            dropped += 1
            continue
        where = []
        for q in [str(x) for x in (e.get("quotes") or []) if x][:6]:
            g = ground(q, piece)
            if g:
                where.append(g)
        if not where:  # no quote found: the name itself, said in the lines
            for n in (name, str(e.get("original_name") or "")):
                g = ground(n, piece) if n else None
                if g:
                    where.append(g)
                    break
        eid = await speaker_entity(name)
        if eid is None:
            if not where:
                dropped += 1
                continue
            value = G.resolve_date(name, m["dated"]) if typ == "Date" else None
            eid = await res.entity(name, typ, value, None, "llm", media_id)
            if eid is None:
                dropped += 1
                continue
        names[key(name)] = eid
        orig = str(e.get("original_name") or "").strip()
        if orig and key(orig) and key(orig) != key(name):
            names[key(orig)] = eid
            await res._alias(eid, orig, "original")
        desc = str(e.get("description") or "").strip()
        if desc:
            await store.db.execute("UPDATE kg_entities SET description = ?, updated = ? WHERE id = ? AND kept = 0 AND "
                                   "(description IS NULL OR origin = 'llm')", (desc[:500], t, eid))
        if typ not in ("Other", "Concept"):
            await store.db.execute("UPDATE kg_entities SET type = ? WHERE id = ? AND kept = 0 AND type IN ('Other', 'Concept')",
                                   (typ, eid))
        for s, a, b in where:
            rows.append((media_id, eid, None, s["idx"], a, b, s["t0"], (s["text"] or "")[a:b], s["speaker"], "llm", "mention", t))
        ents += 1
    rels = 0
    for r, piece in found_r:
        src = names.get(key(str(r.get("source") or ""))) or await speaker_entity(str(r.get("source") or ""))
        dst = names.get(key(str(r.get("target") or ""))) or await speaker_entity(str(r.get("target") or ""))
        typ = re.sub(r"\s+", " ", str(r.get("type") or "")).strip().lower()[:60]
        g = ground(str(r.get("quote") or ""), piece)
        if not src or not dst or src == dst or not typ or not g:
            dropped += 1
            continue
        rid = await G.relation(store, src, dst, typ, "llm", str(r.get("description") or "").strip()[:500] or None)
        s, a, b = g
        rows.append((media_id, None, rid, s["idx"], a, b, s["t0"], (s["text"] or "")[a:b], s["speaker"], "llm",
                     "stated" if r.get("stated", True) is not False else "inferred", t))
        rels += 1
    await store.db.executemany(
        "INSERT INTO kg_evidence(media_id, entity_id, relation_id, idx, a, b, t, quote, speaker, origin, how, created) "
        "VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)", rows)
    await G._tidy(store, before)
    await store.db.execute(
        "INSERT INTO kg_files(media_id, refined, refine_model) VALUES (?, ?, ?) ON CONFLICT(media_id) DO UPDATE SET "
        "refined = excluded.refined, refine_model = excluded.refine_model", (media_id, t, getattr(client, "model", "") or ""))
    await store.db.commit()
    return {"media_id": media_id, "entities": ents, "relations": rels, "dropped": dropped, "parts": len(pieces)}


async def refine(store, cfg: Any, client, ids: Sequence[int], progress: Optional[Callable[[Dict[str, Any]], None]] = None,
                 dbp=None) -> Dict[str, Any]:
    """The recordings picked, one after another: their graphs refined with AI (built with rules first if need be)."""
    ctx = await G.context(store, dbp)
    out = {"recordings": 0, "entities": 0, "relations": 0, "dropped": 0, "failed": []}
    for n, mid in enumerate(ids):
        try:
            if not await store._one("SELECT 1 FROM kg_files WHERE media_id = ? AND built IS NOT NULL", (mid,)):
                await G.build_file(store, mid, ctx)
            r = await refine_file(store, cfg, client, mid, progress, ctx)
            out["recordings"] += 1
            for k in ("entities", "relations", "dropped"):
                out[k] += r.get(k, 0)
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
    if dbp is not None and dbp.mode != "off":
        try:
            await G.link_pending(store, dbp, None, ctx, limit=100)
        except Exception:
            pass
    return out
