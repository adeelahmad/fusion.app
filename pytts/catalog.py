"""Reading and editing the catalogue for people (web UI, CLI) and for the AI tools: faceted search in
the style of Blacklight, a file's full record, hand edits to transcripts (kept as history, written
back to the files next to the recording), voices and speakers, and the numbers behind the dashboard."""

import html
import json
import time
from pathlib import Path
from typing import Any, Dict, List, Optional, Sequence, Tuple

from . import text as T

HIT_OPEN, HIT_CLOSE = "\x02", "\x03"  # FTS snippet markers, turned into <mark> after escaping

DATE = "m.dated"
# queued or being transcribed now (the processing table, kept by the API from its watcher and runs), else the
# last result: ok (completed), failed, skipped, no speech, english (left for later), voices (only), unprocessed
STATUS = ("CASE WHEN EXISTS (SELECT 1 FROM processing w WHERE w.path = m.path) THEN 'in progress' "
          "ELSE COALESCE(r.kind, 'unprocessed') END")
VIEWS = "(SELECT COUNT(*) FROM activity a WHERE a.media_id = m.id AND a.action = 'view')"
VIEW_BUCKETS = (("not viewed yet", 0, 0), ("viewed once", 1, 1), ("2-5 views", 2, 5), ("6-20 views", 6, 20),
                ("more than 20 views", 21, None))
# conversation, mixed or music (music is left out unless asked for: it has its own page)
CLASS = "COALESCE((SELECT COALESCE(c.chosen, c.auto) FROM media_class c WHERE c.media_id = m.id), 'conversation')"
FACETS: Dict[str, Dict[str, Any]] = {
    "kind": {"label": "Status", "expr": STATUS},
    "class": {"label": "Type", "expr": CLASS},
    "views": {"label": "Views", "expr": "CASE " + " ".join(
        f"WHEN {VIEWS} {'= ' + str(lo) if hi == lo else ('BETWEEN ' + str(lo) + ' AND ' + str(hi)) if hi else '>= ' + str(lo)} "
        f"THEN '{name}'" for name, lo, hi in VIEW_BUCKETS) + " END", "order": f"MIN({VIEWS})"},
    "language": {"label": "Language", "expr": "r.language"},
    "voice": {"label": "Speaker", "multi": True},
    "year": {"label": "Year", "expr": f"strftime('%Y', {DATE}, 'unixepoch', 'localtime')", "order": "value DESC"},
    "month": {"label": "Month", "expr": f"strftime('%Y-%m', {DATE}, 'unixepoch', 'localtime')", "order": "value DESC",
              "limit": 24},
    "length": {"label": "Length", "expr": ("CASE WHEN m.duration IS NULL THEN NULL WHEN m.duration < 60 THEN '< 1 min' "
                                          "WHEN m.duration < 300 THEN '1-5 min' WHEN m.duration < 900 THEN '5-15 min' "
                                          "WHEN m.duration < 3600 THEN '15-60 min' ELSE '> 1 h' END"),
               "order": "MIN(m.duration)"},
    "folder": {"label": "Folder", "expr": "m.dir", "limit": 30},
    "format": {"label": "Format", "expr": "m.ext"},
    "media": {"label": "Media", "expr": "CASE WHEN m.has_video = 1 THEN 'video' ELSE 'audio' END"},
    "edited": {"label": "Edited", "expr": "CASE WHEN r.edited IS NOT NULL THEN 'edited by hand' ELSE NULL END"},
    "ai": {"label": "AI notes", "expr": ("CASE WHEN EXISTS (SELECT 1 FROM ai_docs d WHERE d.media_id = m.id) "
                                        "THEN 'has AI notes' ELSE NULL END")},
    "collection": {"label": "Collection", "multi": True},
    "stale": {"label": "Files next to it", "expr": ("CASE WHEN r.names_at IS NOT NULL AND r.names_at > "
                                                   "COALESCE(r.outputs_at, 0) THEN 'speaker names changed since' "
                                                   "ELSE NULL END")},
}
MULTI = {  # many values per recording: every chosen value must be there
    "voice": ("EXISTS (SELECT 1 FROM speakers sp JOIN voices v ON v.id = sp.voice_id WHERE sp.media_id = m.id "
              "AND v.name = ?)",
              "SELECT v.name AS value, COUNT(DISTINCT m.id) AS n, MAX(COALESCE(v.auto, 0)) AS auto {frm} "
              "JOIN speakers sp ON sp.media_id = m.id JOIN voices v ON v.id = sp.voice_id{where} "
              "GROUP BY v.name ORDER BY auto, n DESC, v.name LIMIT 40"),
    "collection": ("EXISTS (SELECT 1 FROM collection_members cm JOIN collections c ON c.id = cm.collection_id "
                   "WHERE cm.media_id = m.id AND c.name = ? COLLATE NOCASE)",
                   "SELECT c.name AS value, COUNT(DISTINCT m.id) AS n {frm} JOIN collection_members cm ON "
                   "cm.media_id = m.id JOIN collections c ON c.id = cm.collection_id{where} GROUP BY c.name "
                   "ORDER BY n DESC, c.name LIMIT 60"),
}
# a recording that came into the collection named after `since` (a collection's page: what came in since you last
# opened it)
NEW_IN = ("EXISTS (SELECT 1 FROM collection_members cm JOIN collections c ON c.id = cm.collection_id "
          "WHERE cm.media_id = m.id AND c.name = ? COLLATE NOCASE AND cm.at > ?)")
SORTS = {"relevance": "COALESCE(h.score, 0) ASC", "newest": f"{DATE} DESC", "oldest": f"{DATE} ASC",
         "longest": "m.duration DESC", "shortest": "m.duration ASC", "name": "m.name COLLATE NOCASE ASC",
         "name_desc": "m.name COLLATE NOCASE DESC", "updated": "r.updated DESC",
         "viewed": "(SELECT COUNT(*) FROM activity a WHERE a.media_id = m.id AND a.action = 'view') DESC",
         "recently_viewed": "(SELECT MAX(at) FROM activity a WHERE a.media_id = m.id AND a.action = 'view') DESC",
         "edited": "r.edited DESC", "language": "r.language ASC", "size": "m.size DESC",
         # each column's other way, and more orders (dates of the file and of the catalogue, title, type...)
         "modified": "m.mtime_ns DESC",
         "modified_asc": "m.mtime_ns ASC",
         "created": "COALESCE(m.birthtime, m.mtime_ns / 1e9) DESC",
         "created_asc": "COALESCE(m.birthtime, m.mtime_ns / 1e9) ASC",
         "added": "m.first_seen DESC",
         "added_asc": "m.first_seen ASC",
         "updated_asc": "r.updated ASC",
         "edited_asc": "r.edited ASC",
         "title": "COALESCE(NULLIF(m.title, ''), m.name) COLLATE NOCASE ASC",
         "title_desc": "COALESCE(NULLIF(m.title, ''), m.name) COLLATE NOCASE DESC",
         "type": "m.ext COLLATE NOCASE ASC",
         "type_desc": "m.ext COLLATE NOCASE DESC",
         "folder": "m.dir COLLATE NOCASE ASC",
         "folder_desc": "m.dir COLLATE NOCASE DESC",
         "language_desc": "r.language DESC",
         "size_asc": "m.size ASC",
         "speakers": "(SELECT COUNT(*) FROM speakers sp WHERE sp.media_id = m.id) DESC",
         "speakers_asc": "(SELECT COUNT(*) FROM speakers sp WHERE sp.media_id = m.id) ASC",
         "viewed_asc": "(SELECT COUNT(*) FROM activity a WHERE a.media_id = m.id AND a.action = 'view') ASC"}


# more about each recording a list can show as columns: when it was transcribed, its file's modified and created
# times, when the catalogue first saw it, and how many speakers it has
LIST_EXTRA = ("r.updated AS transcribed, m.mtime_ns, m.birthtime, m.first_seen, "
              "(SELECT COUNT(*) FROM speakers sp WHERE sp.media_id = m.id) AS speakers")
PATH_SCORE = -1000000.0  # a recording whose name or path has the search in it: ranked before any line match


def like_pattern(text: str) -> str:
    """LIKE '%text%' with text taken as it is (ESCAPE '\\')."""
    return "%" + text.replace("\\", "\\\\").replace("%", "\\%").replace("_", "\\_") + "%"


def fts_query(q: str) -> str:
    """Plain words -> each prefix-matched; quoted phrases and FTS operators pass through."""
    q = q.strip()
    if any(op in q for op in ('"', " OR ", " AND ", " NOT ", "NEAR(")):
        return q
    words = [w for w in q.replace("'", " ").replace("-", " ").split() if w]
    return " ".join(f'"{w}"*' for w in words) or '""'


def _parse_day(s: str) -> Optional[float]:
    from .select import parse_when
    try:
        return parse_when(s)
    except ValueError:
        return None


class Query:
    """A search: words, selected facet values, date / length ranges, sort and page."""

    def __init__(self, q: str = "", filters: Optional[Dict[str, Sequence[str]]] = None, date_from: str = "",
                 date_to: str = "", min_minutes: Optional[float] = None, max_minutes: Optional[float] = None,
                 sort: str = "", page: int = 1, per_page: int = 20, media_ids: Optional[Sequence[int]] = None,
                 fuzzy: bool = True, since: Optional[float] = None, new_first: bool = False):
        from . import rules as R
        self.q = (q or "").strip()
        self.fuzzy = fuzzy  # also words spelled differently, when Sonic runs here (exact=1 in a query string: not)
        self.near: Dict[str, Tuple[Dict[int, List[int]], List[int]]] = {}  # word -> Sonic's (lines, recordings)
        self.engine = ""
        self.filters = {k: [v for v in vs if v not in (None, "")] for k, vs in (filters or {}).items() if k in FACETS}
        self.date_from, self.date_to = date_from, date_to
        self.min_minutes, self.max_minutes = min_minutes, max_minutes
        # one plain word: straight to the word index. Anything else is the search language: AND / OR / NOT, ( ),
        # "phrases", -word, field:value, comparisons; several words must all be somewhere in the recording
        # plain words (no operators): the stop words among them ("what did sara say about the budget") aren't
        # required, when that leaves something to look for (Settings > Stop words)
        q = self.q
        self.dropped: List[str] = []
        if R.is_boolean(q) and not R.has_operators(q):
            from .stopwords import drop_from_query
            ws = q.split()
            kept = drop_from_query(ws)
            if len(kept) < len(ws):
                self.dropped = [w for w in ws if w not in kept]
                q = " ".join(kept)
        self.boolean = R.is_boolean(q)
        self.rule: Optional[Dict[str, Any]] = None
        self.words: List[str] = [q] if q and not self.boolean else []
        self.warning = ""
        self._compiled: Optional[Tuple[str, List[Any]]] = None
        self.fts = True
        if self.boolean:
            try:
                self.rule, self.words = R.parse_search(q)
            except R.RuleError as e:  # the parser is forgiving: this is unusual
                self.warning = f"{e}: searched for the words instead"
                self.rule, self.words = R.parse_search(R.plain_words(q))
        self.match = (R.search_fts(self.words) if self.boolean else fts_query(q)) if self.words else ""
        # the search as typed is also looked for in file names and paths (dots, dashes and slashes as they are),
        # those first: not with operators or fields (name: and path: are for those)
        self.path_like = self.q if self.match and not R.has_operators(self.q) else ""
        self.sort = sort if sort in SORTS else ("relevance" if self.match else "newest")
        if self.sort == "relevance" and not self.match:
            self.sort = "newest"
        self._sort_given = sort in SORTS
        self.page, self.per_page = max(1, int(page)), max(1, min(200, int(per_page)))
        self.media_ids = list(media_ids) if media_ids else None
        # with one collection: what came into it after `since` is new (marked; first with new_first)
        self.since = since if since is not None and len(self.filters.get("collection", [])) == 1 else None
        self.new_first = bool(new_first) and self.since is not None

    def new_rule(self) -> Tuple[str, List[Any]]:
        """The SQL that holds for a recording new in the collection, and its arguments."""
        return NEW_IN, [self.filters["collection"][0], self.since]

    @classmethod
    def from_params(cls, params: Dict[str, Any]) -> "Query":
        """From a query string: q, f.<facet>=value (repeatable), from, to, min, max, sort, page, per."""
        def get(k, default=""):
            v = params.get(k, default)
            return v[0] if isinstance(v, list) else v
        filters: Dict[str, List[str]] = {}
        for k in params:
            if k.startswith("f."):
                v = params[k]
                filters[k[2:]] = list(v) if isinstance(v, (list, tuple)) else [v]

        def num(k):
            try:
                return float(get(k)) if get(k) not in ("", None) else None
            except ValueError:
                return None
        return cls(get("q"), filters, get("from"), get("to"), num("min"), num("max"), get("sort"),
                   int(num("page") or 1), int(num("per") or 20),
                   fuzzy=str(get("exact")).lower() not in ("1", "true", "yes", "on"), since=num("since"),
                   new_first=str(get("new_first")).lower() in ("1", "true", "yes", "on"))

    @property
    def ranked(self) -> bool:
        """Has words to rank by (and to mark in the lines shown)."""
        return bool(self.match)

    async def prepare(self, store) -> "Query":
        """Check the search against this catalogue: words for fields that don't exist, the SQL for the rule."""
        from . import rules as R
        self.fts = bool(store.fts)
        if self.rule is not None and R.custom_fields_in(self.rule):
            known = [r["name"] for r in await store._all("SELECT name FROM fields")]
            self.rule, missing = R.replace_unknown_fields(self.rule, known)
            if missing:
                self.words = R.positive_words(self.rule)
                self.match = R.search_fts(self.words) if self.words else ""
                if self.sort == "newest" and self.match and not self._sort_given:
                    self.sort = "relevance"
                self.warning = (f"no field called {', '.join(sorted(set(missing)))}: searched for the words instead"
                                + (f" (your fields: {', '.join(known[:8])})" if known else ""))
        await self._near()
        self._compiled = None
        try:
            self.compiled()
        except R.RuleError as e:
            self.warning = f"{e}: searched for the words instead"
            self.rule, self.words = R.parse_search(R.plain_words(self.q))
            self.match = R.search_fts(self.words) if self.words else ""
            self._compiled = None
            self.compiled()
        return self

    async def _near(self) -> None:
        """Each plain word, asked of Sonic (when it runs here): the lines and recordings with it spelled
        differently or cut short, which count as matches too."""
        from . import rules as R
        from . import sonic as SN
        self.near, self.engine = {}, ""
        engine = SN.active() if self.fuzzy else None
        if engine is None or not self.words:
            return
        try:
            for w in self.words:
                try:
                    ts = R.terms(w)
                except R.RuleError:
                    continue
                for t, phrase in ts:
                    t = t.strip('"').lower()
                    if phrase or len(t) < 3 or t in self.near:
                        continue
                    self.near[t] = await engine.find(t)
            self.engine = "sonic"
        except Exception as e:  # Sonic restarting: the catalogue's own index answers alone
            from .logs import log
            log.info("search: Sonic didn't answer (%s): words as written only", e)
            self.near = {}

    def near_ids(self) -> Dict[str, List[int]]:
        return {w: list(dict.fromkeys(list(lines) + recs)) for w, (lines, recs) in self.near.items()}

    def _near_scores(self) -> Dict[str, List[float]]:
        """{recording: [score, lines]} for Sonic's finds: after every match of the words as written (whose scores
        are negative), in Sonic's order."""
        out: Dict[str, List[float]] = {}
        for lines, recs in self.near.values():
            for rank, mid in enumerate(list(lines) + [r for r in recs if r not in lines]):
                cur = out.setdefault(str(mid), [1.0 + rank / 100000.0, 0.0])
                cur[0] = min(cur[0], 1.0 + rank / 100000.0)
                cur[1] += len(lines.get(mid, ()))
        return out

    def compiled(self) -> Optional[Tuple[str, List[Any]]]:
        if self.rule is None:
            return None
        if self._compiled is None:
            from . import rules as R
            c = R.compile_rule(self.rule, self.fts, near=self.near_ids())
            self._compiled = (c.sql, list(c.args))
        return self._compiled

    def hits_cte(self, fts: bool) -> Tuple[str, List[Any]]:
        if not self.match:
            return "", []
        near, near_args = "", []
        if self.near:  # what Sonic found spelled otherwise: ranked after the words as written
            near = (" UNION ALL SELECT CAST(key AS INTEGER), json_extract(value, '$[0]'), json_extract(value, '$[1]') "
                    "FROM json_each(?)")
            near_args = [json.dumps(self._near_scores())]
        if self.path_like:  # a file name or path with the search in it: first, before any line
            near += f" UNION ALL SELECT id, {PATH_SCORE}, 0 FROM media WHERE path LIKE ? ESCAPE '\\'"
            near_args.append(like_pattern(self.path_like))
        if fts:
            # transcript and translation lines, and everything else about a recording (its metadata, your fields
            # and notes, AI notes, earlier versions): a line match counts for more than one elsewhere
            q = self.match
            return ("WITH h AS (SELECT media_id, MIN(score) AS score, SUM(n) AS n FROM (SELECT s.media_id AS media_id, "
                    "segments_fts.rank AS score, 1 AS n FROM segments_fts JOIN segments s ON s.id = segments_fts.rowid "
                    "WHERE segments_fts MATCH ? UNION ALL SELECT CAST(media_id AS INTEGER), rank * 0.5, 0 "
                    f"FROM extra_fts WHERE extra_fts MATCH ?{near}) GROUP BY media_id) ", [q, q] + near_args)
        like = self.like_word()
        return ("WITH h AS (SELECT media_id, MIN(score) AS score, SUM(n) AS n FROM (SELECT media_id, -COUNT(*) AS score, "
                f"COUNT(*) AS n FROM segments WHERE text LIKE ? GROUP BY media_id{near}) GROUP BY media_id) ",
                [f"%{like}%"] + near_args)

    def like_word(self) -> str:
        w = self.words[0] if self.words else self.q
        return w.strip('"')

    def where(self, skip: str = "") -> Tuple[str, List[Any]]:
        from .audioclass import not_music
        conds, args = [], []
        if not set(self.filters.get("class", [])) & {"music", "duplicate"}:
            conds.append(not_music())
        if skip != "kind" and not self.filters.get("kind"):  # failed ones only when asked for (Status: failed)
            conds.append(f"({STATUS}) != 'failed'")
        for name, values in self.filters.items():
            if name == skip or not values:
                continue
            spec = FACETS[name]
            if spec.get("multi"):
                for v in values:  # every chosen speaker / collection must hold the file
                    conds.append(MULTI[name][0])
                    args.append(v)
            else:
                conds.append(f"({spec['expr']}) IN ({', '.join('?' * len(values))})")
                args += values
        lo, hi = _parse_day(self.date_from) if self.date_from else None, _parse_day(self.date_to) if self.date_to else None
        if lo is not None:
            conds.append(f"{DATE} >= ?")
            args.append(lo)
        if hi is not None:
            conds.append(f"{DATE} < ?")
            args.append(hi + (86400 if len(self.date_to.strip()) == 10 else 0))  # a day: through its end
        if self.min_minutes is not None:
            conds.append("m.duration >= ?")
            args.append(self.min_minutes * 60)
        if self.max_minutes is not None:
            conds.append("m.duration <= ?")
            args.append(self.max_minutes * 60)
        if self.media_ids is not None:
            conds.append(f"m.id IN ({', '.join('?' * len(self.media_ids))})")
            args += self.media_ids
        rule = self.compiled() if self.boolean else None
        if rule is not None:
            if self.path_like:  # several words: also a file whose name or path has them as typed
                conds.append(f"(({rule[0]}) OR m.path LIKE ? ESCAPE '\\')")
                args += rule[1] + [like_pattern(self.path_like)]
            else:
                conds.append(rule[0])
                args += rule[1]
        return (" WHERE " + " AND ".join(conds)) if conds else "", args

    def from_clause(self) -> str:
        if not self.match:
            return "FROM media m LEFT JOIN results r ON r.media_id = m.id"
        # one word: the matches are the recordings. An expression: its rule decides, the words only rank
        return ("FROM media m LEFT JOIN results r ON r.media_id = m.id"
                + (" LEFT JOIN h ON h.media_id = m.id" if self.boolean else " JOIN h ON h.media_id = m.id"))


async def search(store, query: Query, facets: bool = True, snippets: int = 3) -> Dict[str, Any]:
    """Files matching the query (best first), with their best matching lines, and facet counts."""
    from .collect import up_to_date
    from . import audioclass as AC, metadata as MD, upkeep as U
    # metadata, notes, versions... indexed and collections up to date (cheap when nothing changed), on the side
    # connection and waited for briefly: a busy catalogue answers with what it has
    if query.q:
        await U.soon(store, "index", MD.refresh, 2.0)
    await up_to_date(store, wait=2.0)
    await query.prepare(store)
    db = store.db
    cte, cte_args = query.hits_cte(store.fts)
    where, args = query.where()
    base = f"{cte}SELECT COUNT(*) {query.from_clause()}{where}"
    total = (await db.execute_fetchall(base, cte_args + args))[0][0]
    order = SORTS[query.sort] + ", m.id DESC"
    order_args: List[Any] = []
    if query.new_first:
        new_sql, order_args = query.new_rule()
        order = f"({new_sql}) DESC, {order}"
    offset = (query.page - 1) * query.per_page
    rows = await store._all(
        f"{cte}SELECT m.id, m.path, m.name, m.title, m.dir, m.ext, m.duration, m.dated, m.has_video, m.size, r.kind, r.status, "
        f"r.language, r.edited, {LIST_EXTRA}, {AC.CLASS} AS class{', COALESCE(h.n, 0) AS hits, h.score' if query.ranked else ''} "
        f"{query.from_clause()}{where} "
        f"ORDER BY {order} LIMIT ? OFFSET ?", cte_args + args + order_args + [query.per_page, offset])
    ids = [r["id"] for r in rows]
    voices = await _voices_of(store, ids)
    snips = await _snippets(store, query, ids, snippets) if query.ranked and ids and snippets else {}
    variants: List[str] = []
    if query.near and ids and snippets:
        variants = await _near_snippets(store, query, ids, snippets, snips)
    more = await MD.elsewhere(store, ids, query.match) if query.ranked and ids and store.fts else {}
    how: Dict[int, str] = {}
    if len(query.filters.get("collection", [])) == 1 and ids:
        from .collect import how_in, resolve
        try:
            how = await how_in(store, await resolve(store, query.filters["collection"][0]), ids)
        except LookupError:
            how = {}
    peaks = {r[0] for r in await db.execute_fetchall(
        f"SELECT media_id FROM peaks WHERE media_id IN ({', '.join('?' * len(ids))})", ids)} if ids else set()
    fresh: Optional[set] = None
    new_total = 0
    if query.since is not None:
        new_sql, new_args = query.new_rule()
        new_total = (await db.execute_fetchall(
            f"{base} {'AND' if where else 'WHERE'} {new_sql}", cte_args + args + new_args))[0][0]
        fresh = {r[0] for r in await db.execute_fetchall(
            f"SELECT m.id FROM media m WHERE m.id IN ({', '.join('?' * len(ids))}) AND {new_sql}",
            ids + new_args)} if ids else set()
    for r in rows:
        r["voices"] = voices.get(r["id"], [])
        r["snippets"] = snips.get(r["id"], [])
        r["elsewhere"] = more.get(r["id"], [])
        r["peaks"] = r["id"] in peaks
        if how:
            r["in_by"] = how.get(r["id"])
        if fresh is not None:
            r["new"] = r["id"] in fresh
    out: Dict[str, Any] = {"total": total, "page": query.page, "per_page": query.per_page, "sort": query.sort,
                           "results": rows, "q": query.q, "filters": query.filters, "words": query.words,
                           "expression": query.rule if query.boolean else None, "warning": query.warning,
                           "engine": query.engine or "sqlite", "fuzzy": query.fuzzy, "variants": variants,
                           "sonic": _sonic_here()}
    if query.since is not None:
        out.update({"since": query.since, "new": new_total, "new_first": query.new_first})
    if facets:
        out["facets"] = await facet_counts(store, query)
    return out


def _sonic_here() -> bool:
    from . import sonic as SN
    return SN.active() is not None


async def facet_counts(store, query: Query, names: Optional[Sequence[str]] = None) -> Dict[str, Any]:
    out: Dict[str, Any] = {}
    await query.prepare(store)
    cte, cte_args = query.hits_cte(store.fts)
    for name in names or FACETS:
        spec = FACETS[name]
        if spec.get("multi"):
            where, args = query.where()
            sql = cte + MULTI[name][1].format(frm=query.from_clause(), where=where)
        else:
            where, args = query.where(skip=name)  # other values of this facet stay visible
            expr = spec["expr"]
            sql = (f"{cte}SELECT {expr} AS value, COUNT(*) AS n {query.from_clause()}{where} "
                   f"GROUP BY 1 HAVING value IS NOT NULL AND value != '' "
                   f"ORDER BY {spec.get('order', 'n DESC')} LIMIT {int(spec.get('limit', 40))}")
        rows = await store._all(sql, cte_args + args)
        chosen = set(query.filters.get(name, []))
        out[name] = {"label": spec["label"], "multi": bool(spec.get("multi")),
                     "values": [{"value": r["value"], "count": r["n"], "selected": r["value"] in chosen,
                                 **({"auto": bool(r["auto"])} if "auto" in r else {})} for r in rows]}
    return out


async def _voices_of(store, ids: Sequence[int]) -> Dict[int, List[str]]:
    if not ids:
        return {}
    rows = await store._all(
        f"SELECT sp.media_id, v.name, SUM(sp.seconds) AS secs FROM speakers sp JOIN voices v ON v.id = sp.voice_id "
        f"WHERE sp.media_id IN ({', '.join('?' * len(ids))}) GROUP BY sp.media_id, v.name ORDER BY secs DESC", list(ids))
    out: Dict[int, List[str]] = {}
    for r in rows:
        out.setdefault(r["media_id"], []).append(r["name"])
    return out


async def _near_snippets(store, query: "Query", ids: Sequence[int], per_file: int,
                         snips: Dict[int, List[Dict[str, Any]]]) -> List[str]:
    """Lines Sonic found (the word spelled otherwise) added to each recording's shown lines, the words that
    matched marked. Returns those spellings (the ones that aren't the words as written)."""
    from . import sonic as SN
    words = list(query.near)
    want: Dict[int, List[int]] = {}
    for mid in ids:
        shown = {s["idx"] for s in snips.get(mid, [])}
        room = per_file - len(shown)
        if room <= 0:
            continue
        idxs: List[int] = []
        for lines, _ in query.near.values():
            for i in lines.get(mid, ()):
                if i not in shown and i not in idxs:
                    idxs.append(i)
        if idxs:
            want[mid] = idxs[:room]
    if not want:
        return []
    pairs = [[mid, i] for mid, idxs in want.items() for i in idxs]
    rows = await store._all(
        "SELECT s.media_id, s.idx, s.t0, COALESCE(v.name, s.speaker) AS speaker, s.text, s.translation "
        "FROM json_each(?) j JOIN segments s ON s.media_id = json_extract(j.value, '$[0]') AND "
        "s.idx = json_extract(j.value, '$[1]') LEFT JOIN speakers sp ON sp.media_id = s.media_id AND "
        "sp.label = s.speaker LEFT JOIN voices v ON v.id = sp.voice_id", (json.dumps(pairs),))
    found: List[str] = []
    for r in rows:
        html_, hits = SN.marked(r["text"] or "", words)
        if not hits and r["translation"]:  # matched in its translation
            html_, hits = SN.marked(r["translation"], words)
        found += hits
        snips.setdefault(r["media_id"], []).append({"idx": r["idx"], "t0": r["t0"], "speaker": r["speaker"],
                                                    "html": html_, "near": True})
    for lst in snips.values():
        lst.sort(key=lambda s: (s["t0"] is None, s["t0"] or 0))
    return [w for w in dict.fromkeys(found) if not any(w.startswith(q) for q in words)]


def mark(snippet: str) -> str:
    """Escape a snippet for HTML, keeping the match markers as <mark>."""
    return html.escape(snippet or "").replace(HIT_OPEN, "<mark>").replace(HIT_CLOSE, "</mark>")


async def _snippets(store, query: "Query", ids: Sequence[int], per_file: int) -> Dict[int, List[Dict[str, Any]]]:
    marks = ", ".join("?" * len(ids))
    q = query.like_word()
    if store.fts:
        rows = await store._all(
            f"SELECT s.media_id, s.idx, s.t0, COALESCE(v.name, s.speaker) AS speaker, "
            f"snippet(segments_fts, 0, '{HIT_OPEN}', '{HIT_CLOSE}', '…', 18) AS snip, bm25(segments_fts) AS score "
            f"FROM segments_fts JOIN segments s ON s.id = segments_fts.rowid "
            f"LEFT JOIN speakers sp ON sp.media_id = s.media_id AND sp.label = s.speaker "
            f"LEFT JOIN voices v ON v.id = sp.voice_id "
            f"WHERE segments_fts MATCH ? AND s.media_id IN ({marks}) ORDER BY s.media_id, score LIMIT 2000",
            [query.match, *ids])
    else:
        rows = await store._all(f"SELECT s.media_id, s.idx, s.t0, COALESCE(v.name, s.speaker) AS speaker, s.text AS snip "
                                f"FROM segments s LEFT JOIN speakers sp ON sp.media_id = s.media_id AND sp.label = s.speaker "
                                f"LEFT JOIN voices v ON v.id = sp.voice_id WHERE s.text LIKE ? AND "
                                f"s.media_id IN ({marks}) LIMIT 2000", [f"%{q}%", *ids])
    out: Dict[int, List[Dict[str, Any]]] = {}
    for r in rows:
        lst = out.setdefault(r["media_id"], [])
        if len(lst) < per_file:
            lst.append({"idx": r["idx"], "t0": r["t0"], "speaker": r["speaker"], "html": mark(r["snip"])})
    for lst in out.values():
        lst.sort(key=lambda s: (s["t0"] is None, s["t0"] or 0))
    return out


# --------------------------------------------------------------------------- #
# One file
# --------------------------------------------------------------------------- #
async def file_doc(store, media_id: int) -> Optional[Dict[str, Any]]:
    m = await store._one("SELECT m.*, r.kind, r.status, r.language, r.urdu_share, r.model, r.quality, r.speech, "
                         "r.restore, r.timings, r.outputs, r.source, r.voice_model, r.edited, r.updated AS result_updated, "
                         "r.names_at, r.outputs_at, r.reused_from, r.reused_parts, "
                         "(SELECT o.name FROM media o WHERE o.id = r.reused_from) AS reused_from_name "
                         "FROM media m LEFT JOIN results r ON r.media_id = m.id WHERE m.id = ?", (media_id,))
    if not m:
        return None
    for k in ("quality", "speech", "restore", "timings", "outputs", "tags", "archive", "reused_parts"):
        if isinstance(m.get(k), str):
            try:
                m[k] = json.loads(m[k])
            except ValueError:
                pass
    m.pop("probe", None)
    speakers = await store._all(
        "SELECT sp.id, sp.label, sp.seconds, sp.turns, v.name AS voice, COALESCE(v.auto, 0) AS auto FROM speakers sp "
        "LEFT JOIN voices v ON v.id = sp.voice_id WHERE sp.media_id = ? ORDER BY sp.label", (media_id,))
    segs = await store._all("SELECT idx, t0, t1, speaker, language, text, translation FROM segments WHERE media_id = ? "
                            "ORDER BY idx", (media_id,))
    docs = await store._all("SELECT id, kind, title, workflow, model, created FROM ai_docs WHERE media_id = ? "
                            "ORDER BY created DESC", (media_id,))
    edited = [r[0] for r in await store.db.execute_fetchall("SELECT DISTINCT idx FROM edits WHERE undone IS NULL AND media_id = ? AND "
                                                             "field = 'text'", (media_id,))]
    edits = (await store.db.execute_fetchall("SELECT COUNT(*) FROM edits WHERE media_id = ? AND undone IS NULL",
                                             (media_id,)))[0][0]
    turns = await store._all("SELECT label, t0, t1 FROM turns WHERE media_id = ? ORDER BY t0", (media_id,))
    from .collect import of_media
    stale = bool(m.get("names_at") and m["names_at"] > (m.get("outputs_at") or 0))
    from . import metadata as MD
    tags = await store._all("SELECT idx, emotion, events FROM line_tags WHERE media_id = ?", (media_id,))
    return {"media": m, "speakers": speakers, "segments": segs, "ai_docs": docs, "edits": edits, "edited_lines": edited,
            "turns": turns, "collections": await of_media(store, media_id), "names_changed": stale,
            "fields": await MD.values(store, media_id), "notes": await MD.notes(store, media_id),
            "highlights": await MD.highlights(store, media_id),
            "line_tags": {t["idx"]: {"emotion": t["emotion"], "events": json.loads(t["events"]) if t["events"] else []}
                          for t in tags}}


async def transcript_lines(store, media_id: int, start: Optional[float] = None, end: Optional[float] = None,
                           names: bool = True) -> List[str]:
    """'[00:12:34] Name: text' lines (speaker names where the voice is known), for people and models."""
    rows = await store._all(
        "SELECT s.t0, s.speaker, s.text, v.name AS voice FROM segments s LEFT JOIN speakers sp ON sp.media_id = s.media_id "
        "AND sp.label = s.speaker LEFT JOIN voices v ON v.id = sp.voice_id WHERE s.media_id = ? ORDER BY s.idx",
        (media_id,))
    out = []
    for r in rows:
        t = r["t0"]
        if start is not None and t is not None and t < start:
            continue
        if end is not None and t is not None and t >= end:
            break
        who = (r["voice"] if names and r["voice"] else r["speaker"]) or ""
        out.append(f"[{T.hms(t)}] {who + ': ' if who else ''}{r['text']}")
    return out


# --------------------------------------------------------------------------- #
# Edits
# --------------------------------------------------------------------------- #
async def edit_segment(store, media_id: int, idx: int, text: Optional[str] = None,
                       speaker: Optional[str] = None, batch: Optional[str] = None, source: str = "hand",
                       finish: bool = True) -> Dict[str, Any]:
    """Change a line's text and/or speaker; the old value is kept in the edit history and the files
    next to the recording are rewritten. Edits made together share a batch (undone together); with
    finish=False the caller commits and rewrites the files once at the end."""
    row = await store._one("SELECT text, speaker FROM segments WHERE media_id = ? AND idx = ?", (media_id, idx))
    if not row:
        raise KeyError(f"no line {idx} in file {media_id}")
    import uuid
    batch = batch or uuid.uuid4().hex[:12]
    if finish:
        from .versions import ensure_original
        await ensure_original(store, media_id)
    now = time.time()
    changes = []
    if text is not None:
        text = " ".join(text.split())
        if not text:
            raise ValueError("empty text (delete the line instead)")
        if text != row["text"]:
            changes.append(("text", row["text"], text))
    if speaker is not None and speaker != (row["speaker"] or ""):
        changes.append(("speaker", row["speaker"], speaker or None))
    for field, old, new in changes:
        await store.db.execute(f"UPDATE segments SET {field} = ? WHERE media_id = ? AND idx = ?", (new, media_id, idx))
        await store.db.execute("INSERT INTO edits(media_id, idx, field, old, new, at, batch, source) VALUES "
                               "(?, ?, ?, ?, ?, ?, ?, ?)", (media_id, idx, field, old, new, now, batch, source))
    if changes and finish:
        await _touch(store, media_id, now)
        await store.db.commit()
        await write_sidecars(store, media_id)
    return {"changed": [c[0] for c in changes], "batch": batch}


async def delete_segment(store, media_id: int, idx: int) -> None:
    row = await store._one("SELECT text FROM segments WHERE media_id = ? AND idx = ?", (media_id, idx))
    if not row:
        raise KeyError(f"no line {idx} in file {media_id}")
    import uuid
    from .versions import ensure_original
    await ensure_original(store, media_id)
    now = time.time()
    await store.db.execute("UPDATE segments SET text = '' WHERE media_id = ? AND idx = ?", (media_id, idx))
    await store.db.execute("INSERT INTO edits(media_id, idx, field, old, new, at, batch, source) VALUES "
                           "(?, ?, 'text', ?, '', ?, ?, 'hand')", (media_id, idx, row["text"], now, uuid.uuid4().hex[:12]))
    await _touch(store, media_id, now)
    await store.db.commit()
    await write_sidecars(store, media_id)


async def undo_edit(store, media_id: int) -> Optional[Dict[str, Any]]:
    """Put back the most recent change (a line, or a batch such as an AI fix); it stays in the history, marked undone."""
    from .versions import undo
    return await undo(store, media_id)


async def _touch(store, media_id: int, when: Optional[float]) -> None:
    rows = await store.db.execute_fetchall("SELECT text FROM segments WHERE media_id = ? AND text != '' ORDER BY idx",
                                           (media_id,))
    await store.db.execute("UPDATE results SET edited = ?, transcript = ?, updated = ? WHERE media_id = ?",
                           (when, "\n".join(r[0] for r in rows), time.time(), media_id))


async def write_sidecars(store, media_id: int) -> List[str]:
    """Rewrite the transcript files next to the recording from the catalogue (after edits or naming).
    Only the kinds already there are rewritten; the .txt always. Returns what was written."""
    from .pipeline import outputs, write_atomic
    m = await store._one("SELECT path FROM media WHERE id = ?", (media_id,))
    if not m:
        return []
    src = Path(m["path"])
    out = outputs(src)
    rows = await store._all("SELECT s.t0, s.t1, s.text, s.speaker, s.translation, v.name AS voice FROM segments s "
                            "LEFT JOIN speakers sp ON sp.media_id = s.media_id AND sp.label = s.speaker "
                            "LEFT JOIN voices v ON v.id = sp.voice_id WHERE s.media_id = ? AND s.text != '' "
                            "ORDER BY s.idx", (media_id,))
    segs = [(r["t0"], r["t1"], r["text"]) for r in rows]
    labels = [r["speaker"] for r in rows]
    names = {r["speaker"]: r["voice"] for r in rows if r["speaker"] and r["voice"]}
    written = []
    try:
        if not src.parent.is_dir():
            return []
        write_atomic(out.transcript, "\n".join(s[2] for s in segs) + "\n")
        written.append(out.transcript)
        if out.srt.is_file():
            write_atomic(out.srt, T.to_srt(segs))
            written.append(out.srt)
        if out.dialog.is_file() or (any(labels) and out.srt.is_file()):
            if any(labels):
                write_atomic(out.dialog, T.to_dialog(segs, labels, names))
                written.append(out.dialog)
        if out.json.is_file():
            try:
                extra = {k: v for k, v in json.loads(out.json.read_text(encoding="utf-8")).items()
                         if k not in ("file", "segments")}
            except (OSError, ValueError):
                extra = {}
            translations = [r["translation"] or "" for r in rows] if any(r["translation"] for r in rows) else None
            extra["names"] = names
            write_atomic(out.json, T.transcript_doc(src, segs, labels, translations, extra))
            written.append(out.json)
    except OSError:
        pass  # a read-only folder: the catalogue still has the edit
    if written:
        await store.db.execute("UPDATE results SET outputs_at = ? WHERE media_id = ?", (time.time(), media_id))
        await store.db.commit()
    return [str(p) for p in written]


# --------------------------------------------------------------------------- #
# Voices
# --------------------------------------------------------------------------- #
async def voices_overview(store) -> Dict[str, Any]:
    voices = await store.voices()
    from .audioclass import MUSIC
    unnamed = (await store.db.execute_fetchall("SELECT COUNT(*), COALESCE(SUM(seconds), 0) FROM speakers "
                                               f"WHERE voice_id IS NULL AND media_id NOT IN {MUSIC}"))[0]
    return {"voices": voices, "unnamed": {"speakers": unnamed[0], "minutes": round(unnamed[1] / 60, 1)}}


async def speakers_list(store, voice: Optional[str] = None, unnamed: bool = False, media_id: Optional[int] = None,
                        limit: int = 500) -> List[Dict[str, Any]]:
    where, args = [], []
    if voice:
        where.append("v.name = ?")
        args.append(voice)
    if unnamed:
        where.append("sp.voice_id IS NULL")
    if media_id is not None:
        where.append("sp.media_id = ?")
        args.append(media_id)
    else:  # music is left out (it has its own page)
        from .audioclass import not_music
        where.append(not_music("sp.media_id"))
    sql = ("SELECT sp.id, sp.media_id, m.name AS file, m.path, m.dated, sp.label, sp.seconds, sp.turns, "
           "v.name AS voice, COALESCE(v.auto, 0) AS auto FROM speakers sp JOIN media m ON m.id = sp.media_id "
           "LEFT JOIN voices v ON v.id = sp.voice_id" + (" WHERE " + " AND ".join(where) if where else "")
           + " ORDER BY sp.seconds DESC LIMIT ?")
    return await store._all(sql, args + [limit])


async def similar_speakers(store, speaker_id: Optional[int] = None, voice: Optional[str] = None,
                           limit: int = 30) -> List[Dict[str, Any]]:
    """Speakers that sound most like a speaker (or a voice's print), best first, with the similarity."""
    import numpy as np
    from .store import _vec
    rows, mat = await store.centroids()
    if not rows:
        return []
    if voice:
        v = await store.voice(voice)
        if not v or v.get("centroid") is None:
            return []
        q = _vec(v["centroid"])
    else:
        idx = next((i for i, r in enumerate(rows) if r["id"] == speaker_id), None)
        if idx is None:
            return []
        q = mat[idx]
    q = q / max(float(np.linalg.norm(q)), 1e-9)
    norms = np.maximum(np.linalg.norm(mat, axis=1), 1e-9)
    sims = (mat @ q) / norms
    order = np.argsort(-sims)
    out = []
    for i in order:
        r = rows[int(i)]
        if r["id"] == speaker_id or (voice and r.get("voice") == voice):
            continue
        out.append({**r, "file": Path(r["path"]).name, "similarity": round(float(sims[int(i)]), 3)})
        if len(out) >= limit:
            break
    return out


async def suggestions(store, min_sim: float = 0.45) -> Dict[int, Dict[str, Any]]:
    """For unnamed speakers: the named voice each sounds most like (when it's close enough)."""
    import numpy as np
    from .store import _vec
    rows, mat = await store.centroids()
    named = [v for v in await store.voices() if not v.get("auto")]
    cents = []
    for v in named:
        full = await store.voice(v["name"])
        if full and full.get("centroid") is not None:
            c = _vec(full["centroid"])
            cents.append((v["name"], c / max(float(np.linalg.norm(c)), 1e-9)))
    out: Dict[int, Dict[str, Any]] = {}
    if not cents or not rows:
        return out
    for i, r in enumerate(rows):
        if r["voice"]:
            continue
        c = mat[i] / max(float(np.linalg.norm(mat[i])), 1e-9)
        name, sim = max(((n, float(v @ c)) for n, v in cents), key=lambda t: t[1])
        if sim >= min_sim:
            out[r["id"]] = {"voice": name, "similarity": round(sim, 3)}
    return out


# --------------------------------------------------------------------------- #
# Dashboard
# --------------------------------------------------------------------------- #
async def dashboard(store) -> Dict[str, Any]:
    db = store.db

    async def one(sql, args=()):
        return (await db.execute_fetchall(sql, args))[0]
    from .audioclass import MUSIC, MUSIC_ONLY
    # music is left out (it has its own page): only how many there are
    files, hours = await one(f"SELECT COUNT(*), COALESCE(SUM(m.duration), 0) / 3600.0 FROM media m "
                             f"WHERE m.id NOT IN {MUSIC}")
    done, done_h = await one(f"SELECT COUNT(*), COALESCE(SUM(m.duration), 0) / 3600.0 FROM media m JOIN results r "
                             f"ON r.media_id = m.id WHERE r.kind = 'ok' AND m.id NOT IN {MUSIC}")
    music, = await one(f"SELECT COUNT(*) FROM media m WHERE m.id IN {MUSIC_ONLY}")
    seg_n, = await one(f"SELECT COUNT(*) FROM segments WHERE media_id NOT IN {MUSIC}")
    spk_n, spk_named = await one(f"SELECT COUNT(*), COALESCE(SUM(voice_id IS NOT NULL), 0) FROM speakers "
                                 f"WHERE media_id NOT IN {MUSIC}")
    voices_named, voices_auto = await one("SELECT COALESCE(SUM(COALESCE(auto, 0) = 0), 0), COALESCE(SUM(auto = 1), 0) "
                                          "FROM voices")
    edited, = await one(f"SELECT COUNT(*) FROM results WHERE edited IS NOT NULL AND media_id NOT IN {MUSIC}")
    docs, = await one("SELECT COUNT(*) FROM ai_docs")
    by_kind = await store._all(f"SELECT COALESCE(r.kind, 'unprocessed') AS label, COUNT(*) AS files, "
                               f"ROUND(COALESCE(SUM(m.duration), 0) / 3600.0, 2) AS hours FROM media m LEFT JOIN results r "
                               f"ON r.media_id = m.id WHERE m.id NOT IN {MUSIC} GROUP BY 1 ORDER BY files DESC")
    by_lang = await store._all(f"SELECT r.language AS label, COUNT(*) AS files, ROUND(SUM(m.duration) / 3600.0, 2) AS hours "
                               f"FROM results r JOIN media m ON m.id = r.media_id WHERE r.kind = 'ok' AND r.language IS "
                               f"NOT NULL AND m.id NOT IN {MUSIC} GROUP BY 1 ORDER BY hours DESC")
    by_month = await store._all(
        f"SELECT strftime('%Y-%m', {DATE}, 'unixepoch', 'localtime') AS label, COUNT(*) AS files, "
        f"ROUND(COALESCE(SUM(m.duration), 0) / 3600.0, 2) AS hours FROM media m JOIN results r ON r.media_id = m.id "
        f"WHERE r.kind = 'ok' AND {DATE} IS NOT NULL AND m.id NOT IN {MUSIC} GROUP BY 1 ORDER BY 1 DESC LIMIT 36")
    top_voices = await store._all(
        f"SELECT v.name AS label, COALESCE(v.auto, 0) AS auto, COUNT(DISTINCT sp.media_id) AS files, "
        f"ROUND(SUM(sp.seconds) / 60.0, 1) AS minutes FROM speakers sp JOIN voices v ON v.id = sp.voice_id "
        f"WHERE sp.media_id NOT IN {MUSIC} GROUP BY v.id ORDER BY minutes DESC LIMIT 15")
    runs = []
    for rid, started, finished, summary in await db.execute_fetchall(
            "SELECT id, started, finished, summary FROM runs WHERE summary IS NOT NULL ORDER BY id DESC LIMIT 30"):
        try:
            sm = json.loads(summary) or {}
        except ValueError:
            continue
        reused = int(sm.get("reused") or 0)
        runs.append({"id": rid, "started": started, "finished": finished, "seconds": sm.get("seconds"),
                     "files": sm.get("files"), "ok": sm.get("ok"), "failed": sm.get("failed"),
                     "audio_hours": sm.get("audio_hours"), "x_realtime": sm.get("x_realtime"),
                     "gpu_busy_pct": sm.get("gpu_busy_pct"),
                     # what each file came to: transcribed now, its transcript taken from the same recording done
                     # before, left as it was, voices only, waiting for another node, no speech, not got to
                     "outcomes": {"transcribed": max(0, int(sm.get("ok") or 0) - reused), "reused": reused,
                                  "skipped": int(sm.get("skipped") or 0), "voices": int(sm.get("voices") or 0),
                                  "deferred": int(sm.get("deferred") or 0),
                                  "no_speech": int(sm.get("no speech") or 0) + int(sm.get("english") or 0),
                                  "not_run": int(sm.get("not_run") or 0), "failed": int(sm.get("failed") or 0)}})
    recent = await store._all(f"SELECT m.id, m.name, m.duration, r.kind, r.status, r.updated FROM results r JOIN media m "
                              f"ON m.id = r.media_id WHERE m.id NOT IN {MUSIC} ORDER BY r.updated DESC LIMIT 12")
    return {"totals": {"files": files, "hours": round(hours, 2), "transcribed": done, "transcribed_hours": round(done_h, 2),
                       "segments": seg_n, "speakers": spk_n, "speakers_named": spk_named, "voices": voices_named,
                       "unknown_voices": voices_auto, "edited": edited, "ai_docs": docs, "music": music,
                       "db_mb": round(store.path.stat().st_size / 1e6, 1) if store.path.exists() else 0},
            "by_kind": by_kind, "by_language": by_lang, "by_month": list(reversed(by_month)), "top_voices": top_voices,
            "runs": list(reversed(runs)), "timings": await store.timings(runs=0), "recent": recent}


# --------------------------------------------------------------------------- #
# AI documents and chats
# --------------------------------------------------------------------------- #
async def save_doc(store, media_id: Optional[int], kind: str, title: str, content: str, workflow: str = "",
                   prompt: str = "", model: str = "", meta: Optional[Dict[str, Any]] = None,
                   collection_id: Optional[int] = None, voice: Optional[str] = None) -> int:
    cur = await store.db.execute(
        "INSERT INTO ai_docs(media_id, kind, title, workflow, prompt, model, content, meta, created, collection_id, voice) "
        "VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        (media_id, kind, title, workflow, prompt, model, content, json.dumps(meta or {}, ensure_ascii=False), time.time(),
         collection_id, voice))
    await store.db.commit()
    return cur.lastrowid


async def docs(store, media_id: Optional[int] = None, kind: Optional[str] = None, limit: int = 100,
               collection_id: Optional[int] = None, voice: Optional[str] = None) -> List[Dict[str, Any]]:
    where, args = [], []
    for col, val in (("d.media_id", media_id), ("d.collection_id", collection_id), ("d.voice", voice)):
        if val is not None:
            where.append(f"{col} = ?")
            args.append(val)
    if kind:
        where.append("d.kind = ?")
        args.append(kind)
    return await store._all("SELECT d.id, d.media_id, m.name AS file, d.kind, d.title, d.workflow, d.model, d.created, "
                            "d.prompt, d.collection_id, d.voice, length(d.content) AS chars FROM ai_docs d "
                            "LEFT JOIN media m ON m.id = d.media_id"
                            + (" WHERE " + " AND ".join(where) if where else "") + " ORDER BY d.created DESC LIMIT ?",
                            args + [limit])


async def doc(store, doc_id: int) -> Optional[Dict[str, Any]]:
    d = await store._one("SELECT d.*, m.name AS file FROM ai_docs d LEFT JOIN media m ON m.id = d.media_id "
                         "WHERE d.id = ?", (doc_id,))
    if d and d.get("meta"):
        try:
            d["meta"] = json.loads(d["meta"])
        except ValueError:
            pass
    return d


async def delete_doc(store, doc_id: int) -> None:
    await store.db.execute("UPDATE media SET extra_at = NULL WHERE id = (SELECT media_id FROM ai_docs WHERE id = ?)",
                           (doc_id,))  # its words leave the search index
    await store.db.execute("DELETE FROM ai_docs WHERE id = ?", (doc_id,))
    await store.db.commit()


async def new_chat(store, media_id: Optional[int], title: str, collection_id: Optional[int] = None) -> int:
    now = time.time()
    cur = await store.db.execute("INSERT INTO chats(media_id, title, created, updated, collection_id) VALUES "
                                 "(?, ?, ?, ?, ?)", (media_id, title[:200], now, now, collection_id))
    await store.db.commit()
    return cur.lastrowid


async def chat_messages(store, chat_id: int) -> List[Dict[str, Any]]:
    rows = await store._all("SELECT role, content, meta, at FROM chat_messages WHERE chat_id = ? ORDER BY id", (chat_id,))
    for r in rows:
        try:
            r["meta"] = json.loads(r["meta"]) if r.get("meta") else {}
        except ValueError:
            r["meta"] = {}
    return rows


async def add_message(store, chat_id: int, role: str, content: str, meta: Optional[Dict[str, Any]] = None) -> None:
    now = time.time()
    await store.db.execute("INSERT INTO chat_messages(chat_id, role, content, meta, at) VALUES (?, ?, ?, ?, ?)",
                           (chat_id, role, content, json.dumps(meta or {}, ensure_ascii=False), now))
    await store.db.execute("UPDATE chats SET updated = ? WHERE id = ?", (now, chat_id))
    await store.db.commit()


async def chats(store, media_id: Optional[int] = None, limit: int = 50,
                collection_id: Optional[int] = None) -> List[Dict[str, Any]]:
    cols = ("SELECT c.*, (SELECT COUNT(*) FROM chat_messages x WHERE x.chat_id = c.id AND x.role = 'user') AS questions "
            "FROM chats c")
    if collection_id is not None:
        return await store._all(f"{cols} WHERE c.collection_id = ? ORDER BY c.updated DESC LIMIT ?", (collection_id, limit))
    if media_id is None:
        return await store._all(f"{cols} WHERE c.media_id IS NULL AND c.collection_id IS NULL ORDER BY c.updated DESC "
                                f"LIMIT ?", (limit,))
    return await store._all(f"{cols} WHERE c.media_id = ? ORDER BY c.updated DESC LIMIT ?", (media_id, limit))


# --------------------------------------------------------------------------- #
# Watched folders
# --------------------------------------------------------------------------- #
async def watches(store) -> List[Dict[str, Any]]:
    rows = await store._all("SELECT * FROM watches ORDER BY path")
    for r in rows:
        try:
            r["options"] = json.loads(r["options"]) if r.get("options") else {}
        except ValueError:
            r["options"] = {}
    return rows


async def add_watch(store, path: str, options: Optional[Dict[str, Any]] = None, as_given: bool = False) -> int:
    """as_given: a folder on another node (its path there, kept as typed)."""
    import re as _re
    remote = bool(_re.match(r"^[A-Za-z0-9_][A-Za-z0-9_. -]*:", path)) and not Path(path).expanduser().is_dir() \
        and not _re.match(r"^[A-Za-z]:[\\/]", path)
    p = path.strip() if remote or as_given else str(Path(path).expanduser().resolve())  # remote:path stays as it is
    await store.db.execute("INSERT INTO watches(path, enabled, options, added) VALUES (?, 1, ?, ?) "
                           "ON CONFLICT(path) DO UPDATE SET enabled = 1, options = excluded.options",
                           (p, json.dumps(options or {}), time.time()))
    await store.db.commit()
    return (await store._one("SELECT id FROM watches WHERE path = ?", (p,)))["id"]


async def set_watch(store, watch_id: int, **fields: Any) -> None:
    allowed = {"enabled", "options", "last_scan", "files", "queued", "done", "note"}
    sets = {k: (json.dumps(v) if k == "options" else v) for k, v in fields.items() if k in allowed}
    if not sets:
        return
    await store.db.execute(f"UPDATE watches SET {', '.join(f'{k} = ?' for k in sets)} WHERE id = ?",
                           [*sets.values(), watch_id])
    await store.db.commit()


async def remove_watch(store, watch_id: int) -> None:
    await store.db.execute("DELETE FROM watches WHERE id = ?", (watch_id,))
    await store.db.commit()
