"""The API for the knowledge graph (graph.py): views at every scope, a node in full, your edits (names, types, merges
and undo, relations, removing), possible duplicates, groups, building and refining with AI, asking it, export;
DBpedia; and the stop words (stopwords.py). Keeps the graph built as transcripts are done (graph_auto)."""

import asyncio
import json
from typing import Any, Dict, List, Optional

from aiohttp import web

from .. import graph as G
from .. import stopwords as SW


def _ok(data: Any = None, status: int = 200) -> web.Response:
    from .server import ok
    return ok(data, status)


RECS_IN_COMPACT = 6000   # beyond this many nodes, each node's recordings are asked for when needed (/api/graph/recs)
NODE_FIELDS = ("id", "name", "type", "kind", "links", "weight", "recs", "first", "last", "group", "named", "mentions",
               "entity_id", "voice_id", "media_id", "uri", "value", "dated")


def compact(g: Dict[str, Any], recs: bool = True) -> Dict[str, Any]:
    """The view as columns (a list per field) with links as node positions and kind/label tables: a big map is a
    fraction of the size, and quick for the browser to read."""
    nodes = g["nodes"]
    at = {n["id"]: i for i, n in enumerate(nodes)}
    cols: Dict[str, List[Any]] = {f: [n.get(f) for n in nodes] for f in NODE_FIELDS}
    if recs:
        cols["rec_ids"] = [n.get("rec_ids") or [] for n in nodes]
    kinds: Dict[str, int] = {}
    labels: Dict[str, int] = {}
    e_s, e_t, e_k, e_l, e_w, e_r, e_b = [], [], [], [], [], [], []
    extra: Dict[str, List[Any]] = {}  # the few links with dates or how sure: {position: [from, to, confidence]}
    for e in g["edges"]:
        if e["source"] not in at or e["target"] not in at:
            continue
        if any(e.get(k) is not None for k in ("valid_from", "valid_to", "confidence")):
            extra[str(len(e_s))] = [e.get("valid_from"), e.get("valid_to"), e.get("confidence")]
        e_s.append(at[e["source"]])
        e_t.append(at[e["target"]])
        e_k.append(kinds.setdefault(e["kind"], len(kinds)))
        e_l.append(labels.setdefault(e["label"], len(labels)))
        e_w.append(round(float(e["weight"]), 3))
        e_r.append(e.get("relation_id") or 0)
        e_b.append(1 if e.get("both") else 0)
    out = {k: v for k, v in g.items() if k not in ("nodes", "edges")}
    out.update({"compact": 1, "nodes": cols, "edges": {"s": e_s, "t": e_t, "k": e_k, "l": e_l, "w": e_w, "r": e_r,
                                                        "b": e_b, "x": extra},
                "kinds": list(kinds), "labels": list(labels), "has_recs": recs})
    return out


def _big(data: Any) -> web.Response:
    """JSON, gzipped when the browser takes it and it's worth it (a big map: a tenth of the bytes)."""
    from .server import _dumps
    text = _dumps(data)
    resp = web.Response(text=text, content_type="application/json")
    if len(text) > 64 * 1024:
        resp.enable_compression()
    return resp


def _num(v: Any, default: Optional[float] = None) -> Optional[float]:
    try:
        return float(v) if v not in (None, "") else default
    except (TypeError, ValueError):
        return default


class GraphAPI:
    def __init__(self, server):
        self.s = server
        self.dbp = None
        self.task: Optional[asyncio.Task] = None
        self.poke = asyncio.Event()
        self.link_pause = 0.0

    @property
    def store(self):
        return self.s.store

    @property
    def cfg(self):
        return self.s.cfg

    def register(self, r: web.UrlDispatcher) -> None:
        for method, path, fn in (
                ("GET", "/api/graph", self.view), ("GET", "/api/graph/status", self.status), ("GET", "/api/graph/reading", self.reading),
                ("GET", "/api/graph/frequent", self.frequent), ("PUT", "/api/graph/hidden-names", self.set_hidden_names),
                ("GET", "/api/graph/recs", self.recs), ("GET", "/api/graph/in-recording", self.in_recording),
                ("GET", "/api/graph/node/{nid}", self.node), ("GET", "/api/graph/search", self.search),
                ("PATCH", "/api/graph/entities/{id}", self.edit), ("DELETE", "/api/graph/entities/{id}", self.forget),
                ("POST", "/api/graph/merge", self.merge), ("GET", "/api/graph/merges", self.merges),
                ("POST", "/api/graph/merges/{id}/undo", self.undo),
                ("POST", "/api/graph/relations", self.add_relation), ("PATCH", "/api/graph/relations/{id}", self.edit_relation),
                ("DELETE", "/api/graph/relations/{id}", self.delete_relation),
                ("GET", "/api/graph/pairs", self.pairs), ("POST", "/api/graph/pairs/find", self.find_pairs),
                ("POST", "/api/graph/pairs/{a}/{b}", self.settle),
                ("GET", "/api/graph/bans", self.bans), ("DELETE", "/api/graph/bans", self.unban),
                ("POST", "/api/graph/build", self.build), ("POST", "/api/graph/refine", self.refine),
                ("POST", "/api/graph/link", self.link),
                ("GET", "/api/graph/groups/membership", self.group_membership),
                ("GET", "/api/graph/groups/stats", self.group_stats),
                ("GET", "/api/graph/groups", self.groups), ("POST", "/api/graph/groups", self.make_groups),
                ("GET", "/api/graph/groups/{id}", self.group), ("POST", "/api/graph/groups/{id}/summary", self.summary),
                ("POST", "/api/graph/ask", self.ask), ("GET", "/api/graph/export", self.export),
                ("GET", "/api/graph/dbpedia", self.dbpedia),
                ("GET", "/api/graph/link-evidence", self.link_evidence), ("GET", "/api/graph/path", self.path),
                ("GET", "/api/graph/centrality", self.centrality),
                ("POST", "/api/graph/export-selection", self.export_selection),
                ("GET", "/api/graph/snapshots", self.snapshots), ("POST", "/api/graph/snapshots", self.take_snapshot),
                ("POST", "/api/graph/snapshots/{id}/revert", self.revert_snapshot),
                ("DELETE", "/api/graph/snapshots/{id}", self.delete_snapshot),
                ("GET", "/api/graph/duplicates", self.duplicates),
                ("POST", "/api/graph/duplicates/compute", self.compute_duplicates),
                ("POST", "/api/graph/duplicates/undo", self.undo_duplicate),
                ("POST", "/api/graph/duplicates/{a}/{b}", self.decide_duplicate),
                ("GET", "/api/graph/link-types", self.link_types), ("PUT", "/api/graph/link-types", self.set_link_type),
                ("DELETE", "/api/graph/link-types", self.clear_link_type),
                ("GET", "/api/graph/context", self.context), ("POST", "/api/graph/entities/{id}/profile", self.profile),
                ("GET", "/api/graph/claims", self.claims), ("POST", "/api/graph/claims/extract", self.extract_claims),
                ("PATCH", "/api/graph/claims/{id}", self.claim_status), ("DELETE", "/api/graph/claims/{id}", self.delete_claim),
                ("GET", "/api/stopwords", self.stopwords), ("PUT", "/api/stopwords", self.set_stopwords)):
            r.add_route(method, path, fn)

    # ------------------------------------------------------------------ keeping it built
    async def start(self) -> None:
        from ..dbpedia import DBpedia
        SW.configure(self.cfg)
        try:
            self.dbp = DBpedia(self.cfg)
        except Exception as e:  # no cache file: DBpedia off, the graph still builds
            self.s.note(f"graph: DBpedia cache: {type(e).__name__}: {e}")
            self.dbp = None
        await G.ensure(self.store)
        self.task = self.s.spawn(self._keep(), "keeping the graph built")

    def reload(self) -> None:
        SW.configure(self.cfg)
        if self.dbp is not None:
            self.dbp.cfg = self.cfg
        self.poke.set()

    async def stop(self) -> None:
        if self.task is not None and not self.task.done():
            self.task.cancel()
            try:
                await self.task
            except (asyncio.CancelledError, Exception):
                pass
        if self.dbp is not None:
            self.dbp.close()

    async def _keep(self) -> None:
        await asyncio.sleep(3)
        while not self.s.closing:
            more = False
            paused = getattr(self.s, "pausing", None) is not None and self.s.pausing.active
            if getattr(self.cfg, "graph_auto", True) and not paused:
                try:
                    import time as _t
                    dbp = self.dbp if _t.time() >= self.link_pause else None  # DBpedia down: left alone a while
                    r = await G.catch_up(self.store, self.cfg, dbp, limit=25)
                    if r.get("dbpedia_down"):
                        self.link_pause = _t.time() + 600
                        self.s.note("graph: DBpedia can't be reached; names are linked when it can (tried again in 10 minutes)")
                    if r["built"] or r["linked"]:
                        self.s.bus.publish({"type": "graph", **r})
                    more = r["built"] + r["unchanged"] + r["failed"] >= 25
                except asyncio.CancelledError:
                    raise
                except Exception as e:
                    self.s.note(f"graph: {type(e).__name__}: {e}")
            self.poke.clear()
            try:
                await asyncio.wait_for(self.poke.wait(), 1 if more else 20)
            except asyncio.TimeoutError:
                pass

    # ------------------------------------------------------------------ views
    async def view(self, request: web.Request) -> web.Response:
        q = request.query
        scope = q.get("scope", "all")
        if scope not in ("all", "file", "collection", "voice", "person", "group"):
            raise ValueError("scope: all, file, collection, voice or group")
        ref = q.get("ref") or q.get("id") or q.get("name")
        if scope != "all" and not ref:
            raise ValueError(f"which {scope}?")
        types = [t for t in q.get("types", "").split(",") if t] or None
        rec = q.get("recordings")
        flag = lambda k: q.get(k) in ("1", "true", "yes", "on")  # noqa: E731
        rules = flag("rules")
        hide = {k: q.get(f"hide_{k}") not in ("0", "false", "no", "off")
                for k in ("owner", "listed", "type_words", "calendar", "short")}
        g = await G.view(self.store, scope, ref, min_links=int(q["min"]) if q.get("min") else None, types=types,
                         q=q.get("q", ""), limit=max(1, min(500000, int(q.get("limit", 300)))),
                         recordings=None if rec in (None, "") else rec in ("1", "true", "yes"),
                         hidden=flag("hidden"), date_from=_num(q.get("from")), date_to=_num(q.get("to")),
                         rules=rules, min_recs=int(q["min_recs"]) if q.get("min_recs") else None, hide=hide,
                         owner_names=list(getattr(self.cfg, "graph_owner_names", []) or []),
                         group_level=int(q.get("group_level", 0) or 0))
        if rules:
            g["owner_names"] = list(getattr(self.cfg, "graph_owner_names", []) or [])
        if q.get("format") == "compact":
            g = compact(g, recs=len(g["nodes"]) <= RECS_IN_COMPACT or flag("recs"))
        return _big(g)

    async def recs(self, request: web.Request) -> web.Response:
        """{ids: "v3,e12,..."} -> {node: [recording ids]}: for a big map, asked for when the walk ranks next steps."""
        ids = [x for x in request.query.get("ids", "").split(",") if x][:500]
        return _ok(await G.recordings_of(self.store, ids))

    async def in_recording(self, request: web.Request) -> web.Response:
        """The nodes one recording contributes (for "what this recording contributed" on a big map)."""
        return _ok(await G.nodes_in_recording(self.store, int(request.query.get("media_id", 0))))

    async def frequent(self, request: web.Request) -> web.Response:
        """Names in more than graph_frequent_share of the recordings: tick the ones the map should leave out."""
        return _ok(await G.frequent(self.store, float(getattr(self.cfg, "graph_frequent_share", 0.25) or 0.25)))

    async def set_hidden_names(self, request: web.Request) -> web.Response:
        """{names: [...]}: the whole list of ticked names (replaces it); the map's "Hide ticked names" rule uses it."""
        d = await self.s.body(request)
        names = d.get("names")
        if not isinstance(names, list):
            raise ValueError("send names: [...]")
        kept = await G.set_hidden_names(self.store, [str(n) for n in names])
        self.s.bus.publish({"type": "graph", "hidden_names": len(kept)})
        return _ok({"hidden_names": kept})

    async def status(self, request: web.Request) -> web.Response:
        out = await G.status(self.store, self.dbp)
        out["auto"] = bool(getattr(self.cfg, "graph_auto", True))
        out["dbpedia_mode"] = getattr(self.cfg, "graph_dbpedia", "names")
        from ..llm import Client
        try:
            out["ai"] = not Client.from_settings(self.cfg).problem()
        except Exception:
            out["ai"] = False
        return _ok(out)

    async def reading(self, request: web.Request) -> web.Response:
        """What the graph is reading: the jobs reading recordings now, the recordings waiting to be read (new, or
        changed since), the ones that failed (with why) and the last ones read (what each added)."""
        await G.ensure(self.store)
        n = max(1, min(int(request.query.get("limit", 20)), 100))
        waiting = await self.store._all(
            "SELECT m.id AS media_id, COALESCE(m.title, m.name) AS name, m.dated, k.media_id IS NOT NULL AS changed FROM media m "
            "JOIN results r ON r.media_id = m.id LEFT JOIN kg_files k ON k.media_id = m.id WHERE r.kind IN ('ok', 'english') "
            "AND (k.media_id IS NULL OR k.dirty = 1) ORDER BY m.dated DESC LIMIT ?", (n,))
        failed = await self.store._all(
            "SELECT k.media_id, COALESCE(m.title, m.name) AS name, k.error, k.built FROM kg_files k JOIN media m ON m.id = "
            "k.media_id WHERE k.error IS NOT NULL ORDER BY k.built DESC LIMIT ?", (n,))
        done = await self.store._all(
            "SELECT k.media_id, COALESCE(m.title, m.name) AS name, k.built, k.entities, k.relations, k.refined FROM kg_files k "
            "JOIN media m ON m.id = k.media_id WHERE k.error IS NULL AND k.built IS NOT NULL ORDER BY k.built DESC LIMIT 5")
        counts = await self.store._one(
            "SELECT (SELECT COUNT(*) FROM media m JOIN results r ON r.media_id = m.id LEFT JOIN kg_files k ON k.media_id = m.id "
            "WHERE r.kind IN ('ok', 'english') AND (k.media_id IS NULL OR k.dirty = 1)) AS waiting_n, "
            "(SELECT COUNT(*) FROM kg_files WHERE error IS NOT NULL) AS failed_n")
        jobs = [j.view(events=False) for j in sorted(self.s.jobs.values(), key=lambda j: -j.created)
                if j.kind == "graph" and j.status in ("running", "queued")][:10]
        for rows in (waiting, failed, done):
            for r in rows:
                r["name"] = G._stem(r["name"] or "")
        return _ok({"running": jobs, "waiting": waiting, "failed": failed, "done": done, **counts})

    async def node(self, request: web.Request) -> web.Response:
        return _ok(await G.node(self.store, request.match_info["nid"]))

    async def search(self, request: web.Request) -> web.Response:
        return _ok(await G.search(self.store, request.query.get("q", ""), int(request.query.get("limit", 20))))

    # ------------------------------------------------------------------ edits
    async def edit(self, request: web.Request) -> web.Response:
        return _ok(await G.edit(self.store, int(request.match_info["id"]), await self.s.body(request)))

    async def forget(self, request: web.Request) -> web.Response:
        await G.forget(self.store, int(request.match_info["id"]), ban=request.query.get("ban", "1") != "0")
        return _ok()

    async def merge(self, request: web.Request) -> web.Response:
        d = await self.s.body(request)
        try:
            keep, ids = int(d["keep"]), [int(x) for x in d.get("ids") or []]
        except (KeyError, TypeError, ValueError):
            raise ValueError("keep (an entity) and ids (the ones merged into it)") from None
        return _ok({"merged": await G.merge(self.store, keep, ids)})

    async def merges(self, request: web.Request) -> web.Response:
        return _ok(await G.merges(self.store))

    async def undo(self, request: web.Request) -> web.Response:
        return _ok({"id": await G.undo_merge(self.store, int(request.match_info["id"]))})

    async def add_relation(self, request: web.Request) -> web.Response:
        d = await self.s.body(request)
        try:
            src, dst = int(d["src"]), int(d["dst"])
        except (KeyError, TypeError, ValueError):
            raise ValueError("src and dst (entities) and type") from None
        return _ok({"id": await G.add_relation(self.store, src, dst, str(d.get("type") or ""), str(d.get("description") or ""))})

    async def edit_relation(self, request: web.Request) -> web.Response:
        await G.edit_relation(self.store, int(request.match_info["id"]), await self.s.body(request))
        return _ok()

    async def delete_relation(self, request: web.Request) -> web.Response:
        await G.delete_relation(self.store, int(request.match_info["id"]))
        return _ok()

    async def pairs(self, request: web.Request) -> web.Response:
        return _ok(await G.pairs(self.store, request.query.get("state", "open"), int(request.query.get("limit", 200))))

    async def find_pairs(self, request: web.Request) -> web.Response:
        return _ok({"found": await G.find_pairs(self.store)})

    async def settle(self, request: web.Request) -> web.Response:
        d = await self.s.body(request)
        await G.settle_pair(self.store, int(request.match_info["a"]), int(request.match_info["b"]), str(d.get("action") or ""),
                            int(d["keep"]) if d.get("keep") is not None else None)
        return _ok()

    async def bans(self, request: web.Request) -> web.Response:
        return _ok(await G.bans(self.store))

    async def unban(self, request: web.Request) -> web.Response:
        await G.unban(self.store, request.query.get("key", ""))
        self.poke.set()
        return _ok()

    # ------------------------------------------------------------------ jobs
    def _client(self):
        from ..llm import Client
        client = Client.from_settings(self.cfg)
        problem = client.problem()
        if problem:
            raise ValueError(f"AI isn't set up: {problem} (Settings > AI)")
        return client

    async def _ids(self, d: Dict[str, Any]) -> List[int]:
        drop = {int(x) for x in d.get("except") or []}
        if d.get("ids"):
            return [int(x) for x in d["ids"]]
        if d.get("collection") not in (None, ""):
            return [i for i in await G.scope_media(self.store, "collection", d["collection"]) or [] if i not in drop]
        if d.get("query"):
            return await self.s.archive.ids_of({"query": d["query"], "except": list(drop)}, limit=50000)
        return []

    async def build(self, request: web.Request) -> web.Response:
        d = await self.s.body(request)
        everything = bool(d.get("all"))
        ids = None if everything else await self._ids(d)
        if not everything and not ids:
            raise ValueError("which recordings? (ids, collection, query or all)")
        force = bool(d.get("force", True))

        async def work(job):
            if ids is None:
                await self.store.db.execute("UPDATE kg_files SET dirty = 1")
                await self.store.db.commit()
                total = {"built": 0, "unchanged": 0, "failed": 0, "linked": 0}
                while True:
                    r = await G.catch_up(self.store, self.cfg, self.dbp, limit=100, force=force)
                    for k in total:
                        total[k] += r.get(k, 0)
                    job.add({"type": "progress", **total})
                    if r["built"] + r["unchanged"] + r["failed"] < 100:
                        break
                return total
            return await G.catch_up(self.store, self.cfg, self.dbp, ids=ids, force=force, progress=job.add)
        job = self.s.new_job("graph", "Building the graph" + (f" for {len(ids)} recordings" if ids else ""), work)
        return _ok({"job": job.id})

    async def refine(self, request: web.Request) -> web.Response:
        d = await self.s.body(request)
        ids = await self._ids(d)
        if not ids:
            raise ValueError("which recordings? (ids, collection or query)")
        client = self._client()
        from .. import graph_llm as GL

        async def work(job):
            emit = self.s.threadsafe(job)
            r = await GL.refine(self.store, self.cfg, client, ids, emit, self.dbp)
            self.s.bus.publish({"type": "graph", "refined": r["recordings"]})
            return r
        job = self.s.new_job("graph", f"Refining the graph of {len(ids)} recording{'s' if len(ids) != 1 else ''} with AI", work)
        return _ok({"job": job.id})

    async def link(self, request: web.Request) -> web.Response:
        if self.dbp is None or self.dbp.mode == "off":
            raise ValueError("DBpedia is off (Settings > Knowledge graph)")
        d = await self.s.body(request) if request.can_read_body else {}

        async def work(job):
            if d.get("again"):
                await self.store.db.execute("UPDATE kg_entities SET link_state = NULL WHERE link_state = 'unlinked'")
                await self.store.db.commit()
            total = 0
            while True:
                ctx = await G.context(self.store, self.dbp)
                n = await G.link_pending(self.store, self.dbp, None, ctx, limit=100)
                total += n
                job.add({"type": "progress", "linked": total})
                if ctx.link_down:
                    raise RuntimeError("DBpedia can't be reached now: try again later")
                left = await self.store._one("SELECT COUNT(*) AS n FROM kg_entities WHERE link_state IS NULL AND uri IS NULL "
                                             "AND voice_id IS NULL AND kept = 0 AND type != 'Date'")
                if not left["n"] or n == 0 and left["n"] < 100:
                    break
            return {"linked": total}
        job = self.s.new_job("graph", "Linking names to DBpedia", work)
        return _ok({"job": job.id})

    async def groups(self, request: web.Request) -> web.Response:
        from .. import graph_groups as GG
        parent = request.query.get("parent")
        return _ok(await GG.listing(self.store, int(request.query.get("level", 0)), int(parent) if parent else None))

    async def make_groups(self, request: web.Request) -> web.Response:
        """{max_size, min_size, max_levels, seed, recordings}: Leiden, level by level (all optional)."""
        from .. import graph_groups as GG
        d = await self.s.body(request) if request.can_read_body else {}
        opts = {k: d.get(k) for k in ("max_size", "min_size", "max_levels", "seed", "resolution") if d.get(k) is not None}
        opts = {k: (float(v) if k == "resolution" else int(v)) for k, v in opts.items()}
        if "recordings" in d:
            opts["recordings"] = bool(d["recordings"])

        async def work(job):
            out = await GG.build(self.store, **opts)
            self.s.bus.publish({"type": "graph", "groups": out["groups"]})
            return out
        job = self.s.new_job("graph", "Finding groups in the graph", work)
        return _ok({"job": job.id})

    async def group_membership(self, request: web.Request) -> web.Response:
        from .. import graph_groups as GG
        return _ok(await GG.membership(self.store, int(request.query.get("level", 0))))

    async def group_stats(self, request: web.Request) -> web.Response:
        from .. import graph_groups as GG
        return _ok(await GG.stats(self.store) or {})

    async def group(self, request: web.Request) -> web.Response:
        from .. import graph_groups as GG
        return _ok(await GG.members(self.store, int(request.match_info["id"])))

    async def summary(self, request: web.Request) -> web.Response:
        from .. import graph_groups as GG
        client = self._client()
        gid = int(request.match_info["id"])

        async def work(job):
            return {"summary": await GG.summarize(self.store, self.cfg, client, gid, force=True)}
        job = self.s.new_job("graph", "Describing a group", work)
        return _ok({"job": job.id})

    async def ask(self, request: web.Request) -> web.Response:
        d = await self.s.body(request)
        question = str(d.get("question") or "").strip()
        if not question:
            raise ValueError("ask a question")
        client = self._client()
        from .. import graph_ask as GA

        async def work(job):
            return await GA.ask(self.store, self.cfg, client, question, str(d.get("mode") or "auto"),
                                str(d.get("scope") or "all"), d.get("ref"), int(d.get("top_k") or 8),
                                int(d.get("max_followups") or 2), emit=job.add)
        job = self.s.new_job("ask", question[:80], work)
        return _ok({"job": job.id})

    async def export(self, request: web.Request) -> web.Response:
        q = request.query
        scope = q.get("scope", "all")
        g = await G.view(self.store, scope, q.get("ref") or None, min_links=int(q.get("min", 1)), limit=10 ** 9,
                         recordings=q.get("recordings") in ("1", "true"))
        name = f"pytts-graph-{scope}{'-' + str(q.get('ref')) if q.get('ref') else ''}"
        fmt = q.get("format", "json")
        if fmt == "graphml":
            return web.Response(text=G.graphml(g), content_type="application/xml",
                                headers={"Content-Disposition": f'attachment; filename="{name}.graphml"'})
        if fmt in ("nodes.csv", "edges.csv"):
            import csv
            import io
            buf = io.StringIO()
            w = csv.writer(buf)
            if fmt == "nodes.csv":
                w.writerow(["id", "name", "type", "kind", "links", "mentions", "recordings", "group", "dbpedia"])
                for n in g["nodes"]:
                    w.writerow([n["id"], n["name"], n["type"], n["kind"], n.get("links", ""), n.get("mentions", ""),
                                n.get("recs", ""), n.get("group") or "", n.get("uri") or ""])
            else:
                names = {n["id"]: n["name"] for n in g["nodes"]}
                w.writerow(["source", "source_name", "target", "target_name", "kind", "label", "weight"])
                for e in g["edges"]:
                    w.writerow([e["source"], names.get(e["source"], ""), e["target"], names.get(e["target"], ""),
                                e["kind"], e["label"], e["weight"]])
            return web.Response(text=buf.getvalue(), content_type="text/csv",
                                headers={"Content-Disposition": f'attachment; filename="{name}-{fmt}"'})
        if fmt == "mermaid":
            return web.Response(text=G.mermaid(g), content_type="text/plain",
                                headers={"Content-Disposition": f'attachment; filename="{name}.mmd"'})
        return web.Response(text=json.dumps(g, ensure_ascii=False, indent=1), content_type="application/json",
                            headers={"Content-Disposition": f'attachment; filename="{name}.json"'})

    # ------------------------------------------------------------------ walking it, paths, what holds it together
    async def link_evidence(self, request: web.Request) -> web.Response:
        """What one link of the map rests on: the lines that say it, or the recordings two people were both in."""
        from .. import graph_ops as GO
        q = request.query
        rid = q.get("relation_id")
        return _ok(await GO.link_evidence(self.store, q.get("source", ""), q.get("target", ""), q.get("kind", ""),
                                          q.get("label", ""), int(rid) if rid else None, int(q.get("limit", 12))))

    async def path(self, request: web.Request) -> web.Response:
        from .. import graph_ops as GO
        q = request.query
        if not q.get("from") or not q.get("to"):
            raise ValueError("from and to: two nodes of the map")
        return _ok(await GO.path_between(self.store, q["from"], q["to"], q.get("scope", "all"), q.get("ref") or None,
                                         q.get("direction", "any")))

    async def centrality(self, request: web.Request) -> web.Response:
        from .. import graph_ops as GO
        q = request.query
        return _ok(await GO.centrality(self.store, q.get("scope", "all"), q.get("ref") or None))

    async def export_selection(self, request: web.Request) -> web.Response:
        """{nodes: [...]}: the picked people and things as a zip (details, names, notes, connections, every line)."""
        from .. import graph_ops as GO
        d = await self.s.body(request)
        nodes = d.get("nodes") or []
        if not isinstance(nodes, list) or not nodes:
            raise ValueError("send nodes: [ids of the map]")
        name, data = await GO.export_selection(self.store, [str(x) for x in nodes])
        from .. import activity as Act
        await Act.log(self.store, "export", enabled=self.cfg.activity, detail={"graph_selection": len(nodes)})
        return web.Response(body=data, content_type="application/zip",
                            headers={"Content-Disposition": f'attachment; filename="{name}"'})

    # ------------------------------------------------------------------ snapshots
    async def snapshots(self, request: web.Request) -> web.Response:
        from .. import graph_ops as GO
        return _ok(await GO.snapshots(self.store))

    async def take_snapshot(self, request: web.Request) -> web.Response:
        from .. import graph_ops as GO
        d = await self.s.body(request)
        return _ok(await GO.snapshot(self.store, str(d.get("name") or ""), str(d.get("description") or "")))

    async def revert_snapshot(self, request: web.Request) -> web.Response:
        from .. import graph_ops as GO
        d = await self.s.body(request)
        out = await GO.revert(self.store, int(request.match_info["id"]), keep_current=d.get("keep", True) is not False)
        self.s.bus.publish({"type": "graph", "reverted": int(request.match_info["id"])})
        return _ok(out)

    async def delete_snapshot(self, request: web.Request) -> web.Response:
        from .. import graph_ops as GO
        await GO.delete_snapshot(self.store, int(request.match_info["id"]))
        return _ok({"deleted": True})

    # ------------------------------------------------------------------ possible duplicates (tiers A-C)
    async def duplicates(self, request: web.Request) -> web.Response:
        from .. import graph_dupes as GD
        q = request.query
        return _ok(await GD.listing(self.store, q.get("section", "people"), q.get("state", "open"),
                                    max(1, int(q.get("page", 1))), max(5, min(200, int(q.get("per", 50))))))

    async def compute_duplicates(self, request: web.Request) -> web.Response:
        from .. import graph_dupes as GD
        out = await GD.compute(self.store, list(getattr(self.cfg, "graph_owner_names", []) or []))
        self.s.bus.publish({"type": "graph", "duplicates": out["found"]})
        return _ok(out)

    async def decide_duplicate(self, request: web.Request) -> web.Response:
        from .. import graph_dupes as GD
        d = await self.s.body(request)
        keep = d.get("keep")
        out = await GD.decide(self.store, int(request.match_info["a"]), int(request.match_info["b"]),
                              str(d.get("action", "")), int(keep) if keep not in (None, "") else None)
        self.s.bus.publish({"type": "graph", "decided": out["state"]})
        return _ok(out)

    async def undo_duplicate(self, request: web.Request) -> web.Response:
        from .. import graph_dupes as GD
        out = await GD.undo_last(self.store)
        if out is None:
            raise LookupError("nothing to take back")
        self.s.bus.publish({"type": "graph", "undone": True})
        return _ok(out)

    # ------------------------------------------------------------------ kinds of link
    async def link_types(self, request: web.Request) -> web.Response:
        """Every kind of link in the graph (how many, each one's settings: two-way, its reverse) and their fields."""
        from .. import fieldsets as FS, graph_links as GLK
        await G.ensure(self.store)
        settings = await GLK.kinds(self.store)
        rows = await self.store._all("SELECT type, COUNT(*) AS n, SUM(origin = 'yours') AS yours FROM kg_relations "
                                     "WHERE hidden = 0 GROUP BY type ORDER BY n DESC")
        seen = {r["type"] for r in rows}
        kinds = [{**r, **settings.get(r["type"], {"two_way": False, "reverse": None, "canonical": True})} for r in rows]
        kinds += [{"type": t, "n": 0, "yours": 0, **v} for t, v in settings.items() if t not in seen]
        return _ok({"kinds": kinds, "fields": await FS.defs(self.store, "link")})

    async def set_link_type(self, request: web.Request) -> web.Response:
        """{type, two_way, reverse, help}: a kind's settings; the links already kept are brought in line."""
        from .. import graph_links as GLK
        d = await self.s.body(request)
        out = await GLK.set_kind(self.store, str(d.get("type") or ""), d.get("two_way") if "two_way" in d else None,
                                 d.get("reverse") if "reverse" in d else None, d.get("help"))
        self.s.bus.publish({"type": "graph", "link_type": out["type"]})
        return _ok(out)

    async def clear_link_type(self, request: web.Request) -> web.Response:
        from .. import graph_links as GLK
        await GLK.clear_kind(self.store, request.query.get("type", ""))
        self.s.bus.publish({"type": "graph", "link_type": request.query.get("type", "")})
        return _ok()

    # ------------------------------------------------------------------ one in depth
    async def context(self, request: web.Request) -> web.Response:
        """The lines around a mention: ?media_id=&idx=&around=3."""
        from .. import graph_profile as GP
        q = request.query
        return _ok(await GP.context(self.store, int(q.get("media_id", 0)), int(q.get("idx", 0)), int(q.get("around", 3))))

    async def profile(self, request: web.Request) -> web.Response:
        """A profile of one person or thing, written by AI from its lines, connections and claims (each statement
        cites its line)."""
        from .. import graph_profile as GP
        eid = int(request.match_info["id"])
        client = self._client()

        async def work(job):
            out = await GP.profile(self.store, self.cfg, client, eid)
            self.s.bus.publish({"type": "graph", "profile": eid})
            return out
        job = self.s.new_job("graph", "Writing a profile", work)
        return _ok({"job": job.id})

    # ------------------------------------------------------------------ claims
    async def claims(self, request: web.Request) -> web.Response:
        from .. import graph_claims as GC
        q = request.query
        return _ok(await GC.listing(self.store, q.get("q", ""), int(q["media_id"]) if q.get("media_id") else None,
                                    int(q["entity"]) if q.get("entity") else None, q.get("status", ""), q.get("type", ""),
                                    max(1, int(q.get("page", 1))), max(5, min(200, int(q.get("per", 50))))))

    async def extract_claims(self, request: web.Request) -> web.Response:
        """{ids | collection | query | all}: what the recordings claim, read by AI (only claims whose words are in
        the lines stay)."""
        from .. import graph_claims as GC
        d = await self.s.body(request)
        if d.get("all"):
            ids = [r["media_id"] for r in await self.store._all(
                "SELECT k.media_id FROM kg_files k JOIN media m ON m.id = k.media_id ORDER BY m.dated DESC")]
            if d.get("only_new"):
                done = {r["media_id"] for r in await self.store._all("SELECT DISTINCT media_id FROM kg_claims")}
                ids = [i for i in ids if i not in done]
        else:
            ids = await self._ids(d)
        if not ids:
            raise ValueError("which recordings? (ids, collection, query or all)")
        client = self._client()

        async def work(job):
            emit = self.s.threadsafe(job)
            r = await GC.extract(self.store, self.cfg, client, ids, emit)
            self.s.bus.publish({"type": "graph", "claims": r["claims"]})
            return r
        job = self.s.new_job("graph", f"Reading the claims in {len(ids)} recording{'s' if len(ids) != 1 else ''}", work)
        return _ok({"job": job.id, "recordings": len(ids)})

    async def claim_status(self, request: web.Request) -> web.Response:
        from .. import graph_claims as GC
        d = await self.s.body(request)
        return _ok(await GC.set_status(self.store, int(request.match_info["id"]), str(d.get("status", ""))))

    async def delete_claim(self, request: web.Request) -> web.Response:
        from .. import graph_claims as GC
        await GC.delete(self.store, int(request.match_info["id"]))
        return _ok({"deleted": True})

    async def dbpedia(self, request: web.Request) -> web.Response:
        uri = request.query.get("uri", "")
        if self.dbp is None or self.dbp.mode == "off":
            return _ok({})
        try:
            return _ok(await asyncio.to_thread(self.dbp.about, uri))
        except Exception as e:
            return _ok({"error": str(e)})

    # ------------------------------------------------------------------ stop words
    async def stopwords(self, request: web.Request) -> web.Response:
        return _ok(SW.view(self.cfg))

    async def set_stopwords(self, request: web.Request) -> web.Response:
        from .. import settings as S
        d = await self.s.body(request)
        values = SW.changes(self.cfg, d.get("add"), d.get("keep"), d.get("use"), d.get("leave_out"), d.get("count"))
        await asyncio.to_thread(S.check, values, self.s.config_path)
        S.set_config_values(values)
        await self.s.reload()
        await self.store.db.execute("UPDATE kg_files SET dirty = 1")  # names the graph picks out change with them
        await self.store.db.commit()
        return _ok(SW.view(self.cfg))
