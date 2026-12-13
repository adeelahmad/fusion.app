"""Groups in the graph (communities): people, what they talk about and the recordings they're in that hang
together, found with Leiden (modularity, over who talks with whom, who mentions what, relations, and which
recordings each is in), in levels: a group larger than max_size is split again, up to max_levels deep. Groups
smaller than min_size aren't kept (their members are "loose ends"). Each group is named after its most connected
members and spans its recordings' dates; what it's about is written by AI when you ask (kept until its members
change)."""

import asyncio
import hashlib
import json
import math
import random
import time
from typing import Any, Dict, List, Optional, Sequence, Tuple

from . import graph as G

SPLIT_ABOVE = 40
DEFAULTS = {"max_size": 40, "min_size": 3, "max_levels": 4, "seed": 42, "recordings": True, "resolution": 1.0}
Adj = List[Dict[int, float]]


def louvain(n: int, weights: Dict[Tuple[int, int], float], resolution: float = 1.0) -> List[int]:
    """Communities of nodes 0..n-1 over undirected weighted edges (i, j): a community number for each node (Leiden,
    kept under its old name for callers)."""
    return leiden(n, weights, resolution=resolution)


def _adjacency(n: int, weights: Dict[Tuple[int, int], float]) -> Adj:
    adj: Adj = [dict() for _ in range(n)]
    for (i, j), w in weights.items():
        if w <= 0:
            continue
        if i == j:
            adj[i][i] = adj[i].get(i, 0.0) + w
            continue
        adj[i][j] = adj[i].get(j, 0.0) + w
        adj[j][i] = adj[j].get(i, 0.0) + w
    return adj


def _strength(adj: Adj) -> List[float]:
    return [sum(w * (2 if j == i else 1) for j, w in a.items()) for i, a in enumerate(adj)]


def _move_fast(adj: Adj, comm: List[int], k: List[float], m2: float, gamma: float, rng: random.Random) -> bool:
    """Leiden's fast local moving: each node to the neighbouring community with the best modularity gain (or a
    community of its own when that's better); the neighbours of a node that moved are looked at again. Returns
    whether anything moved."""
    n = len(adj)
    tot: Dict[int, float] = {}
    size: Dict[int, int] = {}
    for i in range(n):
        tot[comm[i]] = tot.get(comm[i], 0.0) + k[i]
        size[comm[i]] = size.get(comm[i], 0) + 1
    free = [c for c in range(n) if c not in size]
    queue = list(range(n))
    rng.shuffle(queue)
    queued = set(queue)
    moved = False
    head = 0
    while head < len(queue):
        i = queue[head]
        head += 1
        queued.discard(i)
        ci = comm[i]
        wto: Dict[int, float] = {}
        for j, w in adj[i].items():
            if j != i:
                wto[comm[j]] = wto.get(comm[j], 0.0) + w
        tot[ci] -= k[i]
        size[ci] -= 1
        best, gain = ci, wto.get(ci, 0.0) - gamma * tot[ci] * k[i] / m2
        for c in sorted(wto):
            g = wto[c] - gamma * tot.get(c, 0.0) * k[i] / m2
            if g > gain + 1e-12:
                best, gain = c, g
        if gain < -1e-12:  # alone is better than any neighbouring community
            if size[ci] == 0:
                best = ci
            elif free:
                best = free.pop()
        tot[best] = tot.get(best, 0.0) + k[i]
        size[best] = size.get(best, 0) + 1
        if size[ci] == 0 and ci != best:
            free.append(ci)
        if best != ci:
            comm[i] = best
            moved = True
            for j in adj[i]:
                if j != i and comm[j] != best and j not in queued:
                    queue.append(j)
                    queued.add(j)
    return moved


def _refine(adj: Adj, comm: List[int], k: List[float], m2: float, gamma: float, rng: random.Random,
            theta: float = 0.01) -> List[int]:
    """Leiden's refinement: inside each community, nodes start alone and merge (at random, favouring the better
    gain) into well-connected sub-communities, so every community found is connected."""
    n = len(adj)
    ref = list(range(n))
    members: Dict[int, List[int]] = {}
    for i in range(n):
        members.setdefault(comm[i], []).append(i)
    for c, ms in members.items():
        if len(ms) == 1:
            continue
        inside = set(ms)
        kc = sum(k[i] for i in ms)
        tot = {i: k[i] for i in ms}                       # sub-community -> its strength
        out_w = {i: sum(w for j, w in adj[i].items() if j in inside and j != i) for i in ms}  # -> to the rest of c
        alone = set(ms)
        order = list(ms)
        rng.shuffle(order)
        for v in order:
            if v not in alone:
                continue
            if out_w[v] < gamma * k[v] * (kc - k[v]) / m2:
                continue  # not well connected to its community: stays alone
            wto: Dict[int, float] = {}
            for j, w in adj[v].items():
                if j in inside and j != v:
                    wto[ref[j]] = wto.get(ref[j], 0.0) + w
            cands = []
            for t, w in wto.items():
                if t == v or out_w[t] < gamma * tot[t] * (kc - tot[t]) / m2:
                    continue  # that sub-community isn't well connected
                gain = w - gamma * k[v] * tot[t] / m2
                if gain >= 0:
                    cands.append((t, gain))
            if not cands:
                continue
            top = max(g for _, g in cands)
            weights = [math.exp(max(-50.0, (g - top) / theta)) for _, g in cands]
            r = rng.random() * sum(weights)
            pick = cands[-1][0]
            for (t, _), w in zip(cands, weights):
                r -= w
                if r <= 0:
                    pick = t
                    break
            ref[v] = pick
            alone.discard(v)
            alone.discard(pick)
            out_w[pick] += out_w[v] - 2 * wto[pick]
            tot[pick] += k[v]
            tot[v] = 0.0
            out_w[v] = 0.0
    return ref


def leiden(n: int, weights: Dict[Tuple[int, int], float], resolution: float = 1.0, seed: int = 42,
           max_rounds: int = 30) -> List[int]:
    """Communities of nodes 0..n-1 (Traag, Waltman and van Eck's Leiden algorithm, modularity): a community number
    for each node, numbered from 0 by size. Deterministic for a given seed."""
    if n == 0:
        return []
    rng = random.Random(seed)
    adj = _adjacency(n, weights)
    member = list(range(n))            # original node -> node of the current (aggregated) graph
    comm = list(range(n))              # node of the current graph -> its community
    for rnd in range(max_rounds):
        k = _strength(adj)
        m2 = sum(k)
        if m2 <= 0:
            break
        moved = _move_fast(adj, comm, k, m2, resolution, rng)
        if not moved and rnd > 0:
            break
        ref = _refine(adj, comm, k, m2, resolution, rng)
        renum: Dict[int, int] = {}
        for r in ref:
            renum.setdefault(r, len(renum))
        if len(renum) == len(adj):  # refinement merged nothing: aggregate on the communities themselves
            ref = comm[:]
            renum = {}
            for r in ref:
                renum.setdefault(r, len(renum))
            if len(renum) == len(adj):
                break
        new: Adj = [dict() for _ in range(len(renum))]
        start = [0] * len(renum)
        for i, a in enumerate(adj):
            ri = renum[ref[i]]
            start[ri] = comm[i]
            for j, w in a.items():
                rj = renum[ref[j]]
                # an edge inside an aggregate node is seen from both ends: half each, so it's counted once
                add = w if j == i else (w / 2 if ri == rj else w)
                new[ri][rj] = new[ri].get(rj, 0.0) + add
        member = [renum[ref[m]] for m in member]
        cmap: Dict[int, int] = {}
        comm = [cmap.setdefault(c, len(cmap)) for c in start]
        adj = new
    final = [comm[m] for m in member]
    sizes: Dict[int, int] = {}
    for c in final:
        sizes[c] = sizes.get(c, 0) + 1
    order = {c: i for i, c in enumerate(sorted(sizes, key=lambda c: (-sizes[c], c)))}
    return [order[c] for c in final]


def modularity(n: int, weights: Dict[Tuple[int, int], float], comm: Sequence[int], resolution: float = 1.0) -> float:
    adj = _adjacency(n, weights)
    k = _strength(adj)
    m2 = sum(k)
    if m2 <= 0:
        return 0.0
    inner: Dict[int, float] = {}
    tot: Dict[int, float] = {}
    for i, a in enumerate(adj):
        tot[comm[i]] = tot.get(comm[i], 0.0) + k[i]
        for j, w in a.items():
            if comm[j] == comm[i]:
                inner[comm[i]] = inner.get(comm[i], 0.0) + (w * 2 if j == i else w)
    return sum(inner.get(c, 0.0) / m2 - resolution * (tot[c] / m2) ** 2 for c in tot)


def _title(members: Sequence[str], nodes: Dict[str, Dict[str, Any]], inner: Dict[str, float]) -> str:
    people_things = [m for m in members if nodes[m]["kind"] in ("voice", "entity")]
    ranked = sorted(people_things or members, key=lambda x: (-inner.get(x, 0.0), -nodes[x]["weight"], x))
    return " · ".join(nodes[x]["name"] for x in ranked[:3] if nodes[x].get("name")) or "Unnamed"


def _q(xs: Sequence[float], p: float) -> float:
    if not xs:
        return 0
    s = sorted(xs)
    return s[min(len(s) - 1, int(p * len(s)))]


async def build(store, progress=None, **options: Any) -> Dict[str, Any]:
    """The groups, found again over the whole graph (level 0), large ones split (levels 1 and on). Summaries already
    written stay with a group whose members didn't change."""
    o = {**DEFAULTS, **{k: v for k, v in options.items() if v is not None}}
    g = await G.view(store, "all", min_links=1, limit=10 ** 9, recordings=False)
    nodes = {n["id"]: n for n in g["nodes"]}
    weights_by_id: Dict[Tuple[str, str], float] = {}

    def add(a: str, b: str, w: float) -> None:
        if a == b or w <= 0:
            return
        k = (a, b) if a < b else (b, a)
        weights_by_id[k] = weights_by_id.get(k, 0.0) + w
    for e in g["edges"]:
        add(e["source"], e["target"], float(e["weight"]))
    dated: Dict[int, Optional[float]] = {}
    if o["recordings"]:
        # each recording is a member too, linked to who speaks in it and what's said in it (at most 3 for either)
        for r in await store._all("SELECT media_id, voice_id, label, COUNT(*) AS n FROM speakers GROUP BY 1, 2, 3"):
            nid = f"v{r['voice_id']}" if r["voice_id"] else f"s{r['media_id']}:{r['label']}"
            if nid in nodes:
                add(nid, f"m{r['media_id']}", 1.0)
        for r in await store._all("SELECT ev.entity_id, ev.media_id, e.voice_id, COUNT(*) AS n FROM kg_evidence ev JOIN "
                                  "kg_entities e ON e.id = ev.entity_id WHERE e.hidden = 0 GROUP BY 1, 2"):
            nid = f"v{r['voice_id']}" if r["voice_id"] else f"e{r['entity_id']}"
            if nid in nodes:
                add(nid, f"m{r['media_id']}", float(min(3, r["n"])))
        mids = sorted({int(x[1:]) for k in weights_by_id for x in k if x.startswith("m")})
        for i in range(0, len(mids), 900):
            part = mids[i:i + 900]
            for r in await store._all(f"SELECT id, COALESCE(title, name) AS title, dated FROM media WHERE id IN "
                                      f"({','.join('?' * len(part))})", part):
                nodes[f"m{r['id']}"] = {"id": f"m{r['id']}", "kind": "recording", "name": G._stem(r["title"] or ""),
                                        "type": "Recording", "weight": 0}
                dated[r["id"]] = r["dated"]
    present = {x for k in weights_by_id for x in k}
    ids = sorted(present)
    at = {nid: i for i, nid in enumerate(ids)}
    weights = {(at[a], at[b]): w for (a, b), w in weights_by_id.items()}
    adj_id: Dict[str, Dict[str, float]] = {}
    for (a, b), w in weights_by_id.items():
        adj_id.setdefault(a, {})[b] = w
        adj_id.setdefault(b, {})[a] = w
    rec_of: Dict[str, set] = {}
    for r in await store._all("SELECT DISTINCT ev.entity_id, e.voice_id, ev.media_id FROM kg_evidence ev JOIN kg_entities e "
                              "ON e.id = ev.entity_id"):
        rec_of.setdefault(f"v{r['voice_id']}" if r["voice_id"] else f"e{r['entity_id']}", set()).add(r["media_id"])
    for r in await store._all("SELECT DISTINCT voice_id, media_id FROM speakers WHERE voice_id IS NOT NULL"):
        rec_of.setdefault(f"v{r['voice_id']}", set()).add(r["media_id"])
    missing = sorted({m for s in rec_of.values() for m in s} - set(dated))
    for i in range(0, len(missing), 900):
        part = missing[i:i + 900]
        for r in await store._all(f"SELECT id, dated FROM media WHERE id IN ({','.join('?' * len(part))})", part):
            dated[r["id"]] = r["dated"]

    def split(members: List[str], seed: int) -> List[List[str]]:
        local = {nid: i for i, nid in enumerate(members)}
        sub_w = {}
        for nid in members:
            for other, w in adj_id.get(nid, {}).items():
                if other in local and nid < other:
                    sub_w[(local[nid], local[other])] = w
        comm = leiden(len(members), sub_w, o["resolution"], seed)
        parts: Dict[int, List[str]] = {}
        for i, c in enumerate(comm):
            parts.setdefault(c, []).append(members[i])
        return list(parts.values())

    old = {r["digest"]: r for r in await store._all("SELECT digest, summary, summarized FROM kg_groups WHERE summary IS NOT NULL")}
    await store.db.execute("DELETE FROM kg_group_members")
    await store.db.execute("DELETE FROM kg_groups")
    t = time.time()
    made: List[Dict[str, Any]] = []

    async def save(level: int, parent: Optional[int], members: List[str]) -> int:
        digest = hashlib.sha1("\n".join(sorted(members)).encode()).hexdigest()[:20]
        keep = old.get(digest) or {}
        inside = set(members)
        inner = {m: sum(w for o2, w in adj_id.get(m, {}).items() if o2 in inside) for m in members}
        recs = [int(m[1:]) for m in members if m.startswith("m")]
        span = set(recs) or {r for m in members for r in rec_of.get(m, set())}
        ds = sorted(d for d in (dated.get(r) for r in span) if d)
        ents = sum(1 for m in members if not m.startswith("m"))
        cur = await store.db.execute(
            "INSERT INTO kg_groups(level, parent, title, size, digest, summary, summarized, built, recs, entities, "
            "period_from, period_to) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            (level, parent, _title(members, nodes, inner), len(members), digest, keep.get("summary"),
             keep.get("summarized"), t, len(recs), ents, ds[0] if ds else None, ds[-1] if ds else None))
        gid = cur.lastrowid
        await store.db.executemany("INSERT INTO kg_group_members(group_id, node) VALUES (?, ?)", [(gid, m) for m in members])
        made.append({"id": gid, "level": level, "size": len(members), "recs": len(recs), "span": len(span)})
        return gid

    async def recurse(groups: List[List[str]], level: int, parent: Optional[int]) -> None:
        for members in sorted(groups, key=len, reverse=True):
            if len(members) < o["min_size"]:
                continue
            gid = await save(level, parent, members)
            if len(members) > o["max_size"] and level + 1 < o["max_levels"]:
                subs = await asyncio.to_thread(split, members, o["seed"] + level + 1)
                if len(subs) > 1:
                    await recurse(subs, level + 1, gid)
    top = await asyncio.to_thread(leiden, len(ids), weights, o["resolution"], o["seed"]) if ids else []
    q = await asyncio.to_thread(modularity, len(ids), weights, top, o["resolution"]) if ids else 0.0
    first: Dict[int, List[str]] = {}
    for i, c in enumerate(top):
        first.setdefault(c, []).append(ids[i])
    await recurse(list(first.values()), 0, None)
    levels: Dict[str, Any] = {}
    for lv in sorted({m["level"] for m in made}):
        at_lv = [m for m in made if m["level"] == lv]
        sizes = [m["size"] for m in at_lv]
        levels[str(lv)] = {"count": len(at_lv), "sizes": {"min": min(sizes), "median": _q(sizes, 0.5),
                                                         "p90": _q(sizes, 0.9), "max": max(sizes)},
                           "multi_source": sum(1 for m in at_lv if m["span"] >= 2),
                           "with_recordings": sum(1 for m in at_lv if m["recs"])}
    grouped = {r["node"] for r in await store._all("SELECT m.node FROM kg_group_members m JOIN kg_groups g ON "
                                                     "g.id = m.group_id WHERE g.level = 0")}
    stats = {"built": t, "nodes": len(ids), "links": len(weights), "modularity": round(q, 4), "groups": len(made),
             "levels": levels, "loose_ends": len(set(ids) - grouped), "options": o}
    await store.db.execute("INSERT INTO kg_meta(key, value) VALUES ('groups_stats', ?) ON CONFLICT(key) DO UPDATE SET "
                           "value = excluded.value", (json.dumps(stats),))
    await store.db.commit()
    return {"groups": len(made), "nodes": len(ids), "modularity": round(q, 4), "levels": levels}


async def stats(store) -> Optional[Dict[str, Any]]:
    row = await store._one("SELECT value FROM kg_meta WHERE key = 'groups_stats'")
    return json.loads(row["value"]) if row else None


async def membership(store, level: int = 0) -> Dict[str, int]:
    """node -> its group at this level (or the deepest group above it, for nodes in groups that weren't split)."""
    rows = await store._all("SELECT m.node, g.id, g.level FROM kg_group_members m JOIN kg_groups g ON g.id = m.group_id "
                            "WHERE g.level <= ? ORDER BY g.level", (level,))
    out: Dict[str, int] = {}
    for r in rows:
        out[r["node"]] = r["id"]  # deeper levels come later and win
    return out


async def listing(store, level: int = 0, parent: Optional[int] = None) -> List[Dict[str, Any]]:
    cols = ("id, level, parent, title, size, recs, entities, period_from, period_to, summary IS NOT NULL AS summarized, "
            "(SELECT COUNT(*) FROM kg_groups c WHERE c.parent = kg_groups.id) AS children")
    if parent is not None:
        return await store._all(f"SELECT {cols} FROM kg_groups WHERE parent = ? ORDER BY size DESC", (parent,))
    return await store._all(f"SELECT {cols} FROM kg_groups WHERE level = ? ORDER BY size DESC", (level,))


async def members(store, gid: int, nodes: Optional[Dict[str, Dict[str, Any]]] = None) -> Dict[str, Any]:
    g = await store._one("SELECT * FROM kg_groups WHERE id = ?", (gid,))
    if not g:
        raise LookupError("no such group")
    ms = [r["node"] for r in await store._all("SELECT node FROM kg_group_members WHERE group_id = ?", (gid,))]
    names: List[Dict[str, Any]] = []
    vids = [int(m[1:]) for m in ms if m.startswith("v")]
    eids = [int(m[1:]) for m in ms if m.startswith("e")]
    if vids:
        names += [{"id": f"v{r['id']}", "name": r["name"], "type": "Person", "kind": "voice"} for r in await store._all(
            "SELECT id, name FROM voices WHERE id IN (SELECT value FROM json_each(?))", (json.dumps(vids),))]
    if eids:
        names += [{"id": f"e{r['id']}", "name": r["name"], "type": r["type"], "kind": "entity"} for r in await store._all(
            "SELECT id, name, type FROM kg_entities WHERE id IN (SELECT value FROM json_each(?))", (json.dumps(eids),))]
    names += [{"id": m, "name": m, "type": "Person", "kind": "speaker"} for m in ms if m.startswith("s")]
    subs = await listing(store, parent=gid)
    return {"group": g, "members": names, "groups": subs}


async def summarize(store, cfg: Any, client, gid: int, force: bool = False) -> str:
    """What a group is about, in a few sentences, from its members, their relations and what's said about them."""
    info = await members(store, gid)
    g = info["group"]
    if g["summary"] and not force:
        return g["summary"]
    eids = [int(m["id"][1:]) for m in info["members"] if m["id"].startswith("e")]
    vids = [int(m["id"][1:]) for m in info["members"] if m["id"].startswith("v")]
    person_eids = [r["id"] for r in await store._all(
        "SELECT id FROM kg_entities WHERE voice_id IN (SELECT value FROM json_each(?))", (json.dumps(vids),))]
    all_e = eids + person_eids
    rels = await store._all(
        "SELECT a.name AS a, r.type, b.name AS b FROM kg_relations r JOIN kg_entities a ON a.id = r.src JOIN kg_entities b "
        "ON b.id = r.dst WHERE r.src IN (SELECT value FROM json_each(?)) AND r.dst IN (SELECT value FROM json_each(?)) "
        "AND r.hidden = 0 LIMIT 60", (json.dumps(all_e), json.dumps(all_e)))
    quotes = await store._all(
        "SELECT e.name, v.quote, sg.text AS line FROM kg_evidence v JOIN kg_entities e ON e.id = v.entity_id LEFT JOIN "
        "segments sg ON sg.media_id = v.media_id AND sg.idx = v.idx WHERE v.entity_id IN (SELECT value FROM json_each(?)) "
        "AND v.idx >= 0 ORDER BY v.id DESC LIMIT 40", (json.dumps(all_e),))
    text = ("Members: " + "; ".join(f"{m['name']} ({m['type']})" for m in info["members"][:80]) + "\n\nRelations:\n"
            + "\n".join(f"- {r['a']} {r['type']} {r['b']}" for r in rels) + "\n\nSaid:\n"
            + "\n".join(f"- ({q['name']}) {(q['line'] or q['quote'] or '')[:200]}" for q in quotes))
    msgs = [{"role": "system", "content": "You describe a group in a knowledge graph built from recorded conversations: "
                                          "who and what it's about, in 2-4 plain sentences, only from what's given."},
            {"role": "user", "content": text}]
    reply = await asyncio.to_thread(client.chat, msgs, None, None, 400, 0.2, f"group: {g['title']}")
    summary = (reply.content or "").strip()
    await store.db.execute("UPDATE kg_groups SET summary = ?, summarized = ? WHERE id = ?", (summary, time.time(), gid))
    await store.db.commit()
    return summary
