"""Operations on the knowledge graph beyond building and editing it (graph.py): the evidence behind one link (for
the walk through the map), shortest paths, neighbourhoods and centrality (for the map and the chat's tools),
exporting a selection as a zip, and snapshots of the whole graph to go back to.

Node ids are the map's: v<voice id> (a person, or a voice not named yet), s<recording id>:<label> (a speaker with no
voice), e<entity id> (what's mentioned), m<recording id> (a recording)."""

import csv
import io
import json
import time
import zipfile
import zlib
from collections import deque
from typing import Any, Dict, Iterable, List, Optional, Sequence, Set, Tuple

from . import graph as G

SNAPSHOT_TABLES = ("kg_entities", "kg_aliases", "kg_relations", "kg_evidence", "kg_files", "kg_merges", "kg_pairs",
                   "kg_bans", "kg_meta", "kg_groups", "kg_group_members", "kg_claims")
# Restored children-first in reverse (deleting) and parents-first (inserting), so foreign keys hold.
_RESTORE_ORDER = ("kg_entities", "kg_aliases", "kg_relations", "kg_evidence", "kg_claims", "kg_files", "kg_merges",
                  "kg_pairs", "kg_bans", "kg_meta", "kg_groups", "kg_group_members")


# --------------------------------------------------------------------------- #
# the evidence behind one link
# --------------------------------------------------------------------------- #
def _parse(nid: str) -> Tuple[str, Any]:
    nid = str(nid or "")
    kind = nid[:1]
    if kind == "s" and ":" in nid:
        mid, label = nid[1:].split(":", 1)
        return "s", (int(mid), label)
    if kind in ("v", "e", "m") and nid[1:].isdigit():
        return kind, int(nid[1:])
    raise ValueError(f"not a node of the map: {nid!r}")


async def _entities_of(store, nid: str) -> List[int]:
    kind, ref = _parse(nid)
    if kind == "e":
        return [ref]
    if kind == "v":
        return [r["id"] for r in await store._all("SELECT id FROM kg_entities WHERE voice_id = ?", (ref,))]
    return []


async def _speaker_clause(store, nid: str, alias: str = "ev") -> Tuple[str, List[Any]]:
    """SQL limiting evidence rows to what this person, speaker or recording said."""
    kind, ref = _parse(nid)
    if kind == "v":
        return (f"EXISTS (SELECT 1 FROM speakers sp WHERE sp.media_id = {alias}.media_id AND sp.label = {alias}.speaker "
                f"AND sp.voice_id = ?)", [ref])
    if kind == "s":
        return f"{alias}.media_id = ? AND {alias}.speaker = ?", [ref[0], ref[1]]
    if kind == "m":
        return f"{alias}.media_id = ?", [ref]
    return "0", []


_ITEM = ("SELECT ev.media_id, ev.idx, ev.t, ev.quote, ev.how, ev.origin, COALESCE(vo.name, ev.speaker) AS said_by, "
         "sg.text AS line, sg.t0, COALESCE(m.title, m.name) AS title, m.dated FROM kg_evidence ev "
         "JOIN media m ON m.id = ev.media_id LEFT JOIN speakers sp ON sp.media_id = ev.media_id AND sp.label = ev.speaker "
         "LEFT JOIN voices vo ON vo.id = sp.voice_id LEFT JOIN segments sg ON sg.media_id = ev.media_id AND sg.idx = ev.idx ")


def _tidy(rows: Iterable[Dict[str, Any]]) -> List[Dict[str, Any]]:
    out = []
    for r in rows:
        r = dict(r)
        if r.get("t") is None and r.get("t0") is not None:
            r["t"] = r["t0"]
        r.pop("t0", None)
        if r.get("title"):
            r["title"] = G._stem(r["title"]) if "." in r["title"][-6:] else r["title"]
        out.append(r)
    return out


async def link_evidence(store, source: str, target: str, kind: str, label: str = "", relation_id: Optional[int] = None,
                        limit: int = 12) -> Dict[str, Any]:
    """What a link of the map rests on: the lines that say it (with who said them and when), or the recordings two
    people were both in. {items: [{media_id, title, dated, idx, t, quote, line, said_by, how}], total, about}."""
    await G.ensure(store)
    limit = max(1, min(200, int(limit)))
    if kind == "relation" and relation_id:
        total = (await store._one("SELECT COUNT(*) AS n FROM kg_evidence WHERE relation_id = ?", (relation_id,)))["n"]
        rows = await store._all(_ITEM + "WHERE ev.relation_id = ? ORDER BY m.dated, ev.media_id, ev.idx LIMIT ?",
                                (relation_id, limit))
        rel = await store._one("SELECT r.type, r.description, r.origin, a.name AS a, b.name AS b FROM kg_relations r "
                               "JOIN kg_entities a ON a.id = r.src JOIN kg_entities b ON b.id = r.dst WHERE r.id = ?",
                               (relation_id,))
        return {"items": _tidy(rows), "total": total, "about": rel}
    if kind in ("mention", "meta"):
        ents = await _entities_of(store, target) or await _entities_of(store, source)
        other = source if await _entities_of(store, target) else target
        if not ents:
            return {"items": [], "total": 0}
        who, args = await _speaker_clause(store, other)
        where = (f"ev.entity_id IN ({','.join('?' * len(ents))}) AND "
                 + ("ev.idx < 0 AND " if kind == "meta" else "ev.idx >= 0 AND "))
        if kind == "meta" and _parse(other)[0] == "v":
            # a person's recordings' metadata: the recordings they spoke in
            who = "ev.media_id IN (SELECT media_id FROM speakers WHERE voice_id = ?)"
        total = (await store._one(f"SELECT COUNT(*) AS n FROM kg_evidence ev WHERE {where}{who}", (*ents, *args)))["n"]
        rows = await store._all(_ITEM + f"WHERE {where}{who} ORDER BY m.dated, ev.media_id, ev.idx LIMIT ?",
                                (*ents, *args, limit))
        return {"items": _tidy(rows), "total": total}
    if kind in ("talk", "spoke"):
        def media_of(nid: str) -> Tuple[str, List[Any]]:
            k, ref = _parse(nid)
            if k == "v":
                return "SELECT media_id FROM speakers WHERE voice_id = ?", [ref]
            if k == "s":
                return "SELECT ?", [ref[0]]
            if k == "m":
                return "SELECT ?", [ref]
            return "SELECT media_id FROM kg_evidence WHERE entity_id = ?", [ref]
        qa, aa = media_of(source)
        qb, ab = media_of(target)
        rows = await store._all(
            f"SELECT m.id AS media_id, COALESCE(m.title, m.name) AS title, m.dated, m.duration FROM media m "
            f"WHERE m.id IN ({qa}) AND m.id IN ({qb}) ORDER BY m.dated DESC LIMIT ?", (*aa, *ab, limit))
        total = (await store._one(f"SELECT COUNT(*) AS n FROM media m WHERE m.id IN ({qa}) AND m.id IN ({qb})",
                                  (*aa, *ab)))["n"]
        items = []
        for r in rows:
            first = await store._one("SELECT idx, t0 AS t, text AS line, speaker FROM segments WHERE media_id = ? "
                                     "ORDER BY idx LIMIT 1", (r["media_id"],))
            items.append({**r, **(first or {}), "title": G._stem(r["title"]) if r["title"] and "." in r["title"][-6:]
                          else r["title"]})
        return {"items": items, "total": total}
    raise ValueError("kind: relation, mention, meta, talk or spoke")


# --------------------------------------------------------------------------- #
# paths, neighbourhoods, centrality
# --------------------------------------------------------------------------- #
def adjacency(edges: Sequence[Dict[str, Any]], direction: str = "any") -> Dict[str, List[Tuple[str, Dict[str, Any]]]]:
    adj: Dict[str, List[Tuple[str, Dict[str, Any]]]] = {}
    for e in edges:
        a, b = e["source"], e["target"]
        if a == b:
            continue
        if direction != "in":
            adj.setdefault(a, []).append((b, e))
        if direction != "out":
            adj.setdefault(b, []).append((a, e))
    return adj


def shortest_path(edges: Sequence[Dict[str, Any]], start: str, goal: str, direction: str = "any",
                  avoid: Iterable[str] = ()) -> Optional[Dict[str, Any]]:
    """Fewest hops from start to goal (breadth-first): {nodes: [...], edges: [...]} or None."""
    if start == goal:
        return {"nodes": [start], "edges": []}
    adj = adjacency(edges, direction)
    avoid = set(avoid) - {start, goal}
    prev: Dict[str, Tuple[str, Dict[str, Any]]] = {}
    seen = {start}
    queue = deque([start])
    while queue:
        cur = queue.popleft()
        for nxt, e in sorted(adj.get(cur, []), key=lambda x: (-x[1].get("weight", 1), x[0])):
            if nxt in seen or nxt in avoid:
                continue
            seen.add(nxt)
            prev[nxt] = (cur, e)
            if nxt == goal:
                nodes, path_edges = [goal], []
                while nodes[-1] != start:
                    p, pe = prev[nodes[-1]]
                    path_edges.append(pe)
                    nodes.append(p)
                return {"nodes": nodes[::-1], "edges": path_edges[::-1]}
            queue.append(nxt)
    return None


def neighbourhood(edges: Sequence[Dict[str, Any]], start: str, depth: int = 1, direction: str = "any") -> Dict[str, int]:
    """Every node within `depth` hops: {node: hops}."""
    adj = adjacency(edges, direction)
    hops = {start: 0}
    queue = deque([start])
    while queue:
        cur = queue.popleft()
        if hops[cur] >= depth:
            continue
        for nxt, _ in adj.get(cur, []):
            if nxt not in hops:
                hops[nxt] = hops[cur] + 1
                queue.append(nxt)
    return hops


def pagerank(nodes: Sequence[str], edges: Sequence[Dict[str, Any]], damping: float = 0.85, rounds: int = 60) -> Dict[str, float]:
    """PageRank over the undirected, weighted graph (links both ways), normalised to sum 1."""
    ids = list(dict.fromkeys(nodes))
    if not ids:
        return {}
    at = {n: i for i, n in enumerate(ids)}
    out_w = [0.0] * len(ids)
    links: List[List[Tuple[int, float]]] = [[] for _ in ids]
    for e in edges:
        a, b = at.get(e["source"]), at.get(e["target"])
        if a is None or b is None or a == b:
            continue
        w = float(e.get("weight") or 1)
        links[b].append((a, w))
        links[a].append((b, w))
        out_w[a] += w
        out_w[b] += w
    n = len(ids)
    rank = [1.0 / n] * n
    for _ in range(rounds):
        dangling = sum(rank[i] for i in range(n) if out_w[i] == 0)
        new = [(1 - damping) / n + damping * dangling / n] * n
        for i in range(n):
            s = 0.0
            for j, w in links[i]:
                s += rank[j] * w / out_w[j]
            new[i] += damping * s
        diff = sum(abs(a - b) for a, b in zip(new, rank))
        rank = new
        if diff < 1e-9:
            break
    total = sum(rank) or 1
    return {ids[i]: rank[i] / total for i in range(n)}


def betweenness(nodes: Sequence[str], edges: Sequence[Dict[str, Any]], sample: int = 200) -> Dict[str, float]:
    """Brandes' betweenness (unweighted, undirected), from up to `sample` sources spread over the nodes, scaled to 0-1."""
    ids = list(dict.fromkeys(nodes))
    adj = {n: [m for m, _ in v] for n, v in adjacency(edges).items()}
    score = {n: 0.0 for n in ids}
    sources = ids if len(ids) <= sample else [ids[int(i * len(ids) / sample)] for i in range(sample)]
    for s in sources:
        stack: List[str] = []
        pred: Dict[str, List[str]] = {}
        sigma = {s: 1.0}
        dist = {s: 0}
        queue = deque([s])
        while queue:
            v = queue.popleft()
            stack.append(v)
            for w in adj.get(v, []):
                if w not in dist:
                    dist[w] = dist[v] + 1
                    queue.append(w)
                if dist[w] == dist[v] + 1:
                    sigma[w] = sigma.get(w, 0.0) + sigma[v]
                    pred.setdefault(w, []).append(v)
        delta: Dict[str, float] = {}
        while stack:
            w = stack.pop()
            for v in pred.get(w, []):
                delta[v] = delta.get(v, 0.0) + sigma[v] / sigma[w] * (1 + delta.get(w, 0.0))
            if w != s and w in score:
                score[w] += delta.get(w, 0.0)
    top = max(score.values() or [0]) or 1
    return {n: v / top for n, v in score.items()}


def components(nodes: Sequence[str], edges: Sequence[Dict[str, Any]]) -> List[List[str]]:
    """Connected components, largest first."""
    adj = adjacency(edges)
    seen: Set[str] = set()
    out = []
    for n in nodes:
        if n in seen:
            continue
        comp, queue = [], deque([n])
        seen.add(n)
        while queue:
            cur = queue.popleft()
            comp.append(cur)
            for nxt, _ in adj.get(cur, []):
                if nxt not in seen:
                    seen.add(nxt)
                    queue.append(nxt)
        out.append(comp)
    out.sort(key=len, reverse=True)
    return out


async def path_between(store, start: str, goal: str, scope: str = "all", ref: Any = None, direction: str = "any",
                       limit: int = 5000) -> Dict[str, Any]:
    """The shortest chain of links between two nodes of the map (in a scope), each link with its first evidence."""
    g = await G.view(store, scope, ref, min_links=1, limit=limit, recordings=False)
    names = {n["id"]: n for n in g["nodes"]}
    for nid in (start, goal):
        if nid not in names:
            raise LookupError(f"{nid} isn't on the map here")
    p = shortest_path(g["edges"], start, goal, direction)
    if p is None:
        return {"found": False, "nodes": [names[start], names[goal]], "edges": []}
    hops = []
    for e in p["edges"]:
        ev = await link_evidence(store, e["source"], e["target"], e["kind"], e.get("label", ""), e.get("relation_id"), 1)
        hops.append({**e, "evidence": ev["items"][:1]})
    return {"found": True, "nodes": [names[n] for n in p["nodes"]], "edges": hops}


async def centrality(store, scope: str = "all", ref: Any = None, limit: int = 3000, top: int = 30) -> Dict[str, Any]:
    """Who and what holds the graph together: most connected, PageRank, betweenness; and its components."""
    g = await G.view(store, scope, ref, min_links=1, limit=limit, recordings=False)
    ids = [n["id"] for n in g["nodes"]]
    byid = {n["id"]: n for n in g["nodes"]}
    pr = pagerank(ids, g["edges"])
    bt = betweenness(ids, g["edges"])
    comps = components(ids, g["edges"])

    def ranked(scores: Dict[str, float]) -> List[Dict[str, Any]]:
        return [{"id": n, "name": byid[n]["name"], "type": byid[n]["type"], "score": round(v, 6)}
                for n, v in sorted(scores.items(), key=lambda x: -x[1])[:top]]
    degree = {n["id"]: float(n["links"]) for n in g["nodes"]}
    m = len(g["edges"])
    n = len(ids)
    return {"nodes": n, "edges": m, "density": round(2 * m / (n * (n - 1)), 6) if n > 1 else 0,
            "components": len(comps), "largest": len(comps[0]) if comps else 0,
            "average_links": round(2 * m / n, 2) if n else 0,
            "most_connected": ranked(degree), "pagerank": ranked(pr), "betweenness": ranked(bt)}


# --------------------------------------------------------------------------- #
# a selection, as a zip
# --------------------------------------------------------------------------- #
async def export_selection(store, ids: Sequence[str], evidence_limit: int = 2000) -> Tuple[str, bytes]:
    """The picked people and things: each one's details, names, notes, connections and every line that says it,
    as JSON, CSV and Markdown, with a manifest. Returns (file name, zip bytes)."""
    await G.ensure(store)
    picked = list(dict.fromkeys(str(i) for i in ids))[:500]
    if not picked:
        raise ValueError("pick something first")
    out_entities, rows, md = [], [], ["# Selection from the pytts graph", ""]
    for nid in picked:
        kind, ref = _parse(nid)
        if kind == "m":
            m = await store._one("SELECT id, COALESCE(title, name) AS title, dated, duration FROM media WHERE id = ?", (ref,))
            if m:
                out_entities.append({"id": nid, "kind": "recording", **m})
                md += [f"## {m['title']} (recording)", ""]
            continue
        if kind == "s":
            out_entities.append({"id": nid, "kind": "speaker", "recording": ref[0], "label": ref[1]})
            continue
        if kind == "v":
            v = await store._one("SELECT id, name, COALESCE(auto, 0) AS auto FROM voices WHERE id = ?", (ref,))
            ents = await _entities_of(store, nid)
            if not v:
                continue
            info: Dict[str, Any] = {"id": nid, "kind": "person" if not v["auto"] else "voice", "name": v["name"],
                                    "recordings": [r["media_id"] for r in await store._all(
                                        "SELECT DISTINCT media_id FROM speakers WHERE voice_id = ?", (ref,))]}
            eid = ents[0] if ents else None
        else:
            eid, info = ref, {"id": nid, "kind": "entity"}
        if eid is not None:
            d = await G.entity(store, eid, evidence_limit)
            e = d["entity"]
            info.update({"name": info.get("name") or e["name"], "type": e["type"], "description": e.get("description"),
                         "notes": e.get("notes"), "dbpedia": e.get("uri"), "wikidata": e.get("wikidata"),
                         "aliases": [a["alias"] for a in d["aliases"]], "mentions": d["mentions"],
                         "connections": [{"type": r["type"], "to": r["other_name"], "to_type": r["other_type"],
                                          "direction": "out" if r["src"] == eid else "in", "lines": r["n"]}
                                         for r in d["relations"]]})
            for f in d["files"]:
                for it in f["items"]:
                    rows.append({"node": nid, "name": info["name"], "recording_id": f["media_id"], "recording": f["name"],
                                 "dated": time.strftime("%Y-%m-%d", time.localtime(f["dated"])) if f["dated"] else "",
                                 "line": it["idx"], "seconds": round(it["t"], 2) if it["t"] is not None else "",
                                 "said_by": it["said_by"] or "", "quote": it["quote"] or "", "text": it["line"] or "",
                                 "how": it["how"] or ""})
            md += [f"## {info['name']} ({info.get('type', '')})", ""]
            if info.get("aliases"):
                md.append(f"Also called: {', '.join(info['aliases'])}")
            if info.get("dbpedia"):
                md.append(f"DBpedia: {info['dbpedia']}")
            if info.get("notes"):
                md += ["", info["notes"]]
            if info.get("connections"):
                md += ["", "Connections:"] + [f"- {'→' if c['direction'] == 'out' else '←'} {c['type']} {c['to']}"
                                              for c in info["connections"][:60]]
            said = [r for r in rows if r["node"] == nid][:20]
            if said:
                md += ["", "Said:"] + [f"- {r['recording']} @ {r['seconds']}s, {r['said_by'] or 'someone'}: "
                                       f"“{(r['text'] or r['quote'])[:200]}”" for r in said]
            md.append("")
        out_entities.append(info)
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w", zipfile.ZIP_DEFLATED) as z:
        z.writestr("entities.json", json.dumps(out_entities, ensure_ascii=False, indent=2))
        s = io.StringIO()
        cols = ["node", "name", "recording_id", "recording", "dated", "line", "seconds", "said_by", "quote", "text", "how"]
        w = csv.DictWriter(s, fieldnames=cols)
        w.writeheader()
        w.writerows(rows)
        z.writestr("evidence.csv", s.getvalue())
        z.writestr("selection.md", "\n".join(md))
        z.writestr("manifest.json", json.dumps({"made": time.time(), "by": "pytts", "nodes": picked,
                                                "entities": len(out_entities), "evidence_rows": len(rows),
                                                "files": ["entities.json", "evidence.csv", "selection.md"]}, indent=2))
    name = f"pytts-graph-selection-{time.strftime('%Y%m%d-%H%M%S')}.zip"
    return name, buf.getvalue()


# --------------------------------------------------------------------------- #
# snapshots
# --------------------------------------------------------------------------- #
async def _table(store, table: str) -> Tuple[List[str], List[List[Any]]]:
    cur = await store.db.execute(f"SELECT * FROM {table}")
    cols = [d[0] for d in cur.description]
    rows = [list(r) for r in await cur.fetchall()]
    await cur.close()
    return cols, rows


async def snapshot(store, name: str, description: str = "") -> Dict[str, Any]:
    """The whole graph as it is now (names, connections, evidence, merges, decisions, groups, claims), kept to go
    back to. Recordings, transcripts and voices aren't in it: they stay as they are."""
    await G.ensure(store)
    if not (name or "").strip():
        raise ValueError("give the snapshot a name")
    data = {}
    for t in SNAPSHOT_TABLES:
        cols, rows = await _table(store, t)
        data[t] = {"columns": cols, "rows": rows}
    blob = zlib.compress(json.dumps(data, default=lambda v: v.decode("latin-1") if isinstance(v, bytes) else str(v))
                         .encode(), 6)
    counts = {t: len(data[t]["rows"]) for t in ("kg_entities", "kg_relations", "kg_evidence")}
    cur = await store.db.execute(
        "INSERT INTO kg_snapshots(name, description, created, entities, relations, evidence, data) VALUES (?, ?, ?, ?, ?, ?, ?)",
        (name.strip(), description or "", time.time(), counts["kg_entities"], counts["kg_relations"],
         counts["kg_evidence"], blob))
    await store.db.commit()
    return {"id": cur.lastrowid, "name": name.strip(), **counts, "bytes": len(blob)}


async def snapshots(store) -> List[Dict[str, Any]]:
    await G.ensure(store)
    return await store._all("SELECT id, name, description, created, entities, relations, evidence, LENGTH(data) AS bytes "
                            "FROM kg_snapshots ORDER BY created DESC")


async def delete_snapshot(store, sid: int) -> None:
    await store.db.execute("DELETE FROM kg_snapshots WHERE id = ?", (sid,))
    await store.db.commit()


async def revert(store, sid: int, keep_current: bool = True) -> Dict[str, Any]:
    """The graph as the snapshot has it (a snapshot of the current graph is kept first, unless told not to). Rows
    about recordings or voices that are gone since are left out. Done in one transaction on a connection of its own,
    so nothing else writing to the catalogue lands in the middle of it."""
    row = await store._one("SELECT name, data FROM kg_snapshots WHERE id = ?", (sid,))
    if not row:
        raise LookupError("no such snapshot")
    data = json.loads(zlib.decompress(row["data"]))
    saved = None
    if keep_current:
        saved = await snapshot(store, f"Before going back to “{row['name']}”", "kept automatically")
    import asyncio
    restored = await asyncio.to_thread(_restore, str(store.path), data)
    return {"restored": restored, "kept": saved}


def _restore(path: str, data: Dict[str, Any]) -> Dict[str, int]:
    import sqlite3
    from .store import busy_ms
    con = sqlite3.connect(path, timeout=busy_ms() / 1000, isolation_level=None)
    try:
        con.execute("PRAGMA foreign_keys=ON")
        con.execute(f"PRAGMA busy_timeout={busy_ms()}")
        con.execute("BEGIN IMMEDIATE")
        try:
            media = {r[0] for r in con.execute("SELECT id FROM media")}
            voices = {r[0] for r in con.execute("SELECT id FROM voices")}
            for t in reversed(_RESTORE_ORDER):
                con.execute(f"DELETE FROM {t}")
            restored = {}
            for t in _RESTORE_ORDER:
                part = data.get(t)
                if not part or not part["rows"]:
                    restored[t] = 0
                    continue
                cols = part["columns"]
                have = {r[1] for r in con.execute(f"PRAGMA table_info({t})")}
                use = [i for i, c in enumerate(cols) if c in have]
                rows = part["rows"]
                if "media_id" in cols and t in ("kg_evidence", "kg_files", "kg_claims"):
                    mi = cols.index("media_id")
                    rows = [r for r in rows if r[mi] in media]
                if t == "kg_entities" and "voice_id" in cols:
                    vi = cols.index("voice_id")
                    rows = [[*r[:vi], r[vi] if r[vi] in voices else None, *r[vi + 1:]] for r in rows]
                names = ", ".join(cols[i] for i in use)
                con.executemany(f"INSERT OR IGNORE INTO {t}({names}) VALUES ({', '.join('?' * len(use))})",
                                [[r[i] for i in use] for r in rows])
                restored[t] = len(rows)
            con.execute("COMMIT")
            return restored
        except BaseException:
            con.execute("ROLLBACK")
            raise
    finally:
        con.close()
