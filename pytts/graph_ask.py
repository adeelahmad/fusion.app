"""Asking the graph: answers from the recordings with each claim's source - a line, who said it, when.

  passages  the lines that best match the question (the full-text index, BM25; a collection's own index too when
            it has one, the two rankings fused)
  local     those lines, plus the people and things the question names, their connections one step out and what
            was said about them
  global    the groups (graph_groups) the question is about, each summarised, then one answer from them
  drift     a global first pass, then up to two follow-up questions answered locally, then one answer
  auto      overviews ("what are the main...", "themes") global; questions naming someone or something local;
            the rest passages

Sources are numbered [S1], [S2]...; the answer cites them, and every citation is a line that's really there."""

import asyncio
import json
import re
from typing import Any, Callable, Dict, List, Optional, Sequence, Tuple

from .audioclass import MUSIC

from . import graph as G
from .dbpedia import key

MODES = ("auto", "passages", "local", "global", "drift")
OVERVIEW = re.compile(r"\b(overall|overview|themes?|main (topics|things|people|ideas)|summari[sz]e|in general|"
                      r"what (is|are) (this|these|the) (archive|recordings|collection) about|big picture|patterns?)\b", re.I)


def _terms(question: str) -> List[str]:
    from . import stopwords as SW
    stop = SW.words("search") | SW.words("clouds")
    return [w for w in re.findall(r"[^\W_]+", question.lower()) if len(w) > 2 and w not in stop][:12]


async def named_in(store, question: str, limit: int = 8) -> List[Dict[str, Any]]:
    """The entities (and people) the question names, by their names and aliases, longest first."""
    toks = [(m.start(), m.end()) for m in re.finditer(r"\w+", question)]
    hits: Dict[int, Dict[str, Any]] = {}
    taken: List[Tuple[int, int]] = []
    for n in range(4, 0, -1):
        for i in range(0, len(toks) - n + 1):
            a, b = toks[i][0], toks[i + n - 1][1]
            if any(a < y and x < b for x, y in taken):
                continue
            k = key(question[a:b])
            if len(k) < 3:
                continue
            rows = await store._all(
                "SELECT e.id, COALESCE(v.name, e.name) AS name, e.type, e.voice_id FROM kg_entities e LEFT JOIN voices v "
                "ON v.id = e.voice_id WHERE e.key = ? OR e.id IN (SELECT entity_id FROM kg_aliases WHERE key = ?) "
                "OR e.voice_id IN (SELECT id FROM voices WHERE lower(name) = ?) LIMIT 3", (k, k, k))
            for r in rows:
                hits.setdefault(r["id"], r)
            if rows:
                taken.append((a, b))
    return list(hits.values())[:limit]


def route(question: str, named: Sequence[Dict[str, Any]]) -> str:
    if OVERVIEW.search(question):
        return "global"
    if named:
        return "local"
    return "passages"


async def passages(store, cfg: Any, question: str, media: Optional[Sequence[int]] = None, k: int = 8,
                   collection: Optional[int] = None) -> List[Dict[str, Any]]:
    """Lines matching the question, best first, each with the line before and after."""
    terms = _terms(question)
    ranked: Dict[Tuple[int, int], float] = {}
    if terms:
        match = " OR ".join(f'"{t}"*' for t in terms)
        where, args = G._in("s.media_id", media)
        if media is None:  # the whole archive: music left out (it has its own page)
            where = f"s.media_id NOT IN {MUSIC}"
        try:
            rows = await store._all(
                f"SELECT s.media_id, s.idx, bm25(segments_fts) AS score FROM segments_fts JOIN segments s ON "
                f"s.id = segments_fts.rowid WHERE segments_fts MATCH ? AND {where} ORDER BY score LIMIT 60",
                (match, *args))
        except Exception:
            rows = []
        for rank, r in enumerate(rows):
            ranked[(r["media_id"], r["idx"])] = ranked.get((r["media_id"], r["idx"]), 0.0) + 1.0 / (60 + rank)
    if collection is not None:  # the collection's own index, when it has one: the two rankings fused
        try:
            from . import rag
            for rank, p in enumerate(await rag.search(store, collection, cfg, question, k=20)):
                at = (p["media_id"], int(p.get("first", 0)))
                ranked[at] = ranked.get(at, 0.0) + 1.0 / (60 + rank)
        except Exception:
            pass
    best = sorted(ranked, key=lambda x: -ranked[x])
    out: List[Dict[str, Any]] = []
    used: set = set()
    for mid, idx in best:
        if len(out) >= k:
            break
        if (mid, idx) in used:
            continue
        rows = await store._all(
            "SELECT s.idx, s.t0, s.text, COALESCE(v.name, s.speaker) AS who, m.name AS file, m.title, m.dated FROM segments s "
            "JOIN media m ON m.id = s.media_id LEFT JOIN speakers sp ON sp.media_id = s.media_id AND sp.label = s.speaker "
            "LEFT JOIN voices v ON v.id = sp.voice_id WHERE s.media_id = ? AND s.idx BETWEEN ? AND ? ORDER BY s.idx",
            (mid, idx - 1, idx + 1))
        if not rows:
            continue
        for r in rows:
            used.add((mid, r["idx"]))
        hit = next((r for r in rows if r["idx"] == idx), rows[0])
        out.append({"media_id": mid, "idx": idx, "t": hit["t0"], "who": hit["who"], "quote": hit["text"],
                    "file": hit["title"] or (hit["file"] or "").rsplit(".", 1)[0], "dated": hit["dated"],
                    "context": "\n".join(f"{r['who'] or '?'}: {r['text']}" for r in rows)})
    return out


async def local_facts(store, named: Sequence[Dict[str, Any]], media: Optional[Sequence[int]] = None,
                      per_entity: int = 4) -> Tuple[List[str], List[Dict[str, Any]]]:
    """What the graph knows about the named: connections one step out, and lines said about them."""
    facts: List[str] = []
    said: List[Dict[str, Any]] = []
    where, args = G._in("v.media_id", media)
    for e in named:
        for r in await store._all(
                "SELECT a.name AS a, r.type, b.name AS b, (SELECT COUNT(*) FROM kg_evidence x WHERE x.relation_id = r.id) AS n "
                "FROM kg_relations r JOIN kg_entities a ON a.id = r.src JOIN kg_entities b ON b.id = r.dst WHERE "
                "(r.src = ? OR r.dst = ?) AND r.hidden = 0 ORDER BY (r.type = 'mentioned with'), n DESC LIMIT 12",
                (e["id"], e["id"])):
            facts.append(f"{r['a']} — {r['type']} — {r['b']}" + (f" ({r['n']}×)" if r["n"] > 1 else ""))
        if e.get("voice_id"):
            talks = await store._all(
                "SELECT COALESCE(vo.name, o.label) AS name, COUNT(DISTINCT o.media_id) AS n FROM speakers me JOIN speakers o "
                "ON o.media_id = me.media_id AND o.label != me.label LEFT JOIN voices vo ON vo.id = o.voice_id WHERE "
                "me.voice_id = ? GROUP BY 1 ORDER BY n DESC LIMIT 8", (e["voice_id"],))
            if talks:
                facts.append(f"{e['name']} talks with: " + ", ".join(f"{t['name']} ({t['n']} recordings)" for t in talks))
        for r in await store._all(
                f"SELECT v.media_id, v.idx, v.t, sg.text, COALESCE(vo.name, v.speaker) AS who, m.name AS file, m.title, m.dated "
                f"FROM kg_evidence v JOIN media m ON m.id = v.media_id LEFT JOIN segments sg ON sg.media_id = v.media_id AND "
                f"sg.idx = v.idx LEFT JOIN speakers sp ON sp.media_id = v.media_id AND sp.label = v.speaker LEFT JOIN "
                f"voices vo ON vo.id = sp.voice_id WHERE v.entity_id = ? AND v.idx >= 0 AND {where} "
                f"ORDER BY m.dated DESC LIMIT ?", (e["id"], *args, per_entity)):
            said.append({"media_id": r["media_id"], "idx": r["idx"], "t": r["t"], "who": r["who"], "quote": r["text"],
                         "file": r["title"] or (r["file"] or "").rsplit(".", 1)[0], "dated": r["dated"],
                         "context": f"{r['who'] or '?'}: {r['text']}"})
    return facts, said


ANSWER = ("You answer questions about an archive of recorded conversations, only from the sources given. Cite each "
          "claim with its source tag, like [S2]; several tags are fine. If the sources don't say, say so. Answer in the "
          "language of the question, plainly and briefly.")


def _sources_text(sources: Sequence[Dict[str, Any]]) -> str:
    import datetime as _dt
    out = []
    for i, s in enumerate(sources, 1):
        when = _dt.datetime.fromtimestamp(s["dated"]).date().isoformat() if s.get("dated") else ""
        out.append(f"[S{i}] {s['file']}{' (' + when + ')' if when else ''}:\n{s['context']}")
    return "\n\n".join(out)


def cite(answer: str, sources: Sequence[Dict[str, Any]]) -> Tuple[List[Dict[str, Any]], int]:
    """The sources the answer cites, in order, and how many of its tags point at nothing."""
    used, bad = [], 0
    for m in re.finditer(r"\[S(\d+)\]", answer or ""):
        n = int(m.group(1))
        if 1 <= n <= len(sources):
            s = dict(sources[n - 1], source=f"S{n}")
            if not any(u["source"] == s["source"] for u in used):
                used.append(s)
        else:
            bad += 1
    return used, bad


async def ask(store, cfg: Any, client, question: str, mode: str = "auto", scope: str = "all", ref: Any = None,
              k: int = 8, max_followups: int = 2, emit: Optional[Callable[[Dict[str, Any]], None]] = None) -> Dict[str, Any]:
    """An answer with its citations, the entities and groups it used."""
    question = (question or "").strip()
    if not question:
        raise ValueError("ask a question")
    mode = mode if mode in MODES else "auto"
    media = await G.scope_media(store, scope, ref)
    collection = None
    if scope == "collection":
        from . import collect as K
        collection = await K.resolve(store, ref)
    named = await named_in(store, question)
    if mode == "auto":
        mode = route(question, named)
    say = emit or (lambda ev: None)
    say({"type": "step", "text": f"Mode: {mode}"})
    calls = 0

    async def chat(messages: List[Dict[str, Any]], what: str, max_tokens: int = 900) -> str:
        nonlocal calls
        calls += 1
        reply = await asyncio.to_thread(client.chat, messages, None, None, max_tokens, 0.2, what)
        return (reply.content or "").strip()

    sources: List[Dict[str, Any]] = []
    facts: List[str] = []
    groups_used: List[Dict[str, Any]] = []
    followups: List[str] = []
    if mode in ("passages", "local"):
        sources = await passages(store, cfg, question, media, k, collection)
    if mode == "local":
        facts, said = await local_facts(store, named, media)
        seen = {(s["media_id"], s["idx"]) for s in sources}
        sources += [s for s in said if (s["media_id"], s["idx"]) not in seen]
    if mode in ("global", "drift"):
        from . import graph_groups as GG
        gs = await GG.listing(store, 0)
        terms = _terms(question)
        if terms:
            scored = []
            for g in gs:
                info = await GG.members(store, g["id"])
                text = key(g["title"] + " " + " ".join(m["name"] for m in info["members"]))
                scored.append((sum(text.count(t) for t in terms), g))
            hit = [g for s, g in sorted(scored, key=lambda x: -x[0]) if s > 0]
            gs = hit or gs
        for g in gs[:3]:
            summary = await GG.summarize(store, cfg, client, g["id"])
            calls += 1
            groups_used.append({"id": g["id"], "title": g["title"], "summary": summary})
        if not groups_used:
            sources = await passages(store, cfg, question, media, k, collection)
    if mode in ("global", "drift") and groups_used:
        primer = await chat([{"role": "system", "content": "You answer from summaries of groups in a knowledge graph of "
                                                           "recorded conversations. Answer in the language of the question."},
                             {"role": "user", "content": "\n\n".join(f"Group: {g['title']}\n{g['summary']}" for g in groups_used)
                              + f"\n\nQuestion: {question}"}], "graph: global")
        if mode == "global":
            sources = sources or await passages(store, cfg, question, media, min(k, 6), collection)
            facts = [f"Overview: {primer}"]
        else:
            raw = await chat([{"role": "system", "content": "Write up to two short follow-up questions that would make "
                                                            "this answer more specific, one per line, nothing else."},
                              {"role": "user", "content": f"Question: {question}\nFirst answer: {primer}"}], "graph: follow-ups", 120)
            followups = [re.sub(r"^[\s\-*\d.)]+", "", x).strip() for x in raw.splitlines() if x.strip()][:max_followups]
            facts = [f"First pass: {primer}"]
            for f in followups:
                n2 = await named_in(store, f)
                more = await passages(store, cfg, f, media, 4, collection)
                f2, said = await local_facts(store, n2, media, 2)
                facts += f2
                seen = {(s["media_id"], s["idx"]) for s in sources}
                sources += [s for s in more + said if (s["media_id"], s["idx"]) not in seen]
    sources = sources[:max(k, 12)]
    if not sources and not facts:
        return {"answer": "Nothing in the recordings matches that.", "citations": [], "unverified_citations": 0,
                "entities": named, "groups": groups_used, "followups": followups, "mode": mode, "model_calls": calls}
    say({"type": "step", "text": f"Reading {len(sources)} sources"})
    user = (("What the graph knows:\n" + "\n".join(f"- {f}" for f in facts) + "\n\n") if facts else "") \
        + "Sources:\n" + _sources_text(sources) + f"\n\nQuestion: {question}"
    answer = await chat([{"role": "system", "content": ANSWER}, {"role": "user", "content": user}], "graph: answer", 1200)
    used, bad = cite(answer, sources)
    return {"answer": answer, "citations": used, "sources": sources, "unverified_citations": bad, "entities": named,
            "groups": groups_used, "followups": followups, "facts": facts, "mode": mode, "model_calls": calls}
