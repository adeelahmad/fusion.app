"""Collections: named sets of recordings, by hand (added / excluded) and by rules (rules.py). Who is in a
collection is kept in collection_members and brought up to date on use whenever the catalogue has
changed since (meta.revision, bumped by triggers on every change a rule could see), so facets, word
clouds, summaries and exports read it cheaply. A rule may name other collections: those refresh first."""

import asyncio
import time
from typing import Any, Dict, Iterable, List, Optional, Sequence

from . import rules as R
from . import upkeep as U

_locks: Dict[str, asyncio.Lock] = {}


def _lock(store, cid: int) -> asyncio.Lock:
    key = f"{store.path}:{cid}"
    if key not in _locks:
        _locks[key] = asyncio.Lock()
    return _locks[key]


async def revision(store) -> int:
    row = await store._one("SELECT value FROM meta WHERE key = 'revision'")
    try:
        return int(row["value"]) if row else 0
    except (TypeError, ValueError):
        return 0


async def resolve(store, ref: Any) -> int:
    """'#3', 3, '3' or a name (any case) -> id."""
    text = str(ref).strip()
    if text.lstrip("#").isdigit():
        row = await store._one("SELECT id FROM collections WHERE id = ?", (int(text.lstrip("#")),))
        if row:
            return row["id"]
    row = await store._one("SELECT id FROM collections WHERE name = ? COLLATE NOCASE", (text,))
    if not row:
        raise LookupError(f"no collection {text!r}")
    return row["id"]


def _rule_of(row: Dict[str, Any]) -> Optional[R.Node]:
    return R.loads(row.get("rules"))


async def refresh(store, cid: int, rev: Optional[int] = None, _seen: Optional[set] = None) -> None:
    """Recompute who's in the collection: rule matches + added by hand - excluded by hand."""
    rev = await revision(store) if rev is None else rev
    seen = (_seen or set()) | {cid}
    row = await store._one("SELECT id, name, rules FROM collections WHERE id = ?", (cid,))
    if not row:
        return
    node = _rule_of(row)
    comp = R.compile_rule(node, store.fts) if node else None
    if comp and comp.collections:  # it reads other collections: bring those up to date first
        names = {n.lower() for n in comp.collections if n != "*"}
        others = await store._all("SELECT id, name, revision FROM collections WHERE id != ?", (cid,))
        for o in others:
            if "*" not in comp.collections and o["name"].lower() not in names:
                continue
            if o["id"] in seen:
                raise R.RuleError(f"collections refer to each other ({row['name']} and {o['name']})")
            if o["revision"] != rev:
                await refresh(store, o["id"], rev, seen)
    async with _lock(store, cid):
        db = store.db
        # The rule is worked out first, reading only: a rule can take a while (a pattern over every transcript)
        # and a write transaction open meanwhile would hold up every other writer to the catalogue - a
        # transcription run, syncing with nodes ("database is locked"). Then the members are written in one
        # short transaction. Anything that changed in between bumps the revision, so it's brought up to date
        # again next time.
        members = set()
        if comp:
            members = {r[0] for r in await db.execute_fetchall(
                f"SELECT m.id FROM media m LEFT JOIN results r ON r.media_id = m.id WHERE ({comp.sql}) AND m.id NOT IN "
                f"(SELECT media_id FROM collection_items WHERE collection_id = ? AND how = 'excluded')",
                [*comp.args, cid])}
        members |= {r[0] for r in await db.execute_fetchall(
            "SELECT media_id FROM collection_items WHERE collection_id = ? AND how = 'added'", (cid,))}
        have = {r[0] for r in await db.execute_fetchall(
            "SELECT media_id FROM collection_members WHERE collection_id = ?", (cid,))}
        gone, new = have - members, members - have
        if gone:
            await db.executemany("DELETE FROM collection_members WHERE collection_id = ? AND media_id = ?",
                                 [(cid, m) for m in gone])
        if new:
            now = time.time()  # (when they came in: the sidebar counts those since the collection was last opened)
            await db.executemany("INSERT OR IGNORE INTO collection_members(collection_id, media_id, at) VALUES (?, ?, ?)",
                                 [(cid, m, now) for m in new])
        n, secs = (await db.execute_fetchall(
            "SELECT COUNT(*), COALESCE(SUM(m.duration), 0) FROM collection_members cm JOIN media m ON m.id = cm.media_id "
            "WHERE cm.collection_id = ?", (cid,)))[0]
        await db.execute("UPDATE collections SET revision = ?, refreshed = ?, members = ?, seconds = ?, error = NULL "
                         "WHERE id = ?", (rev, time.time(), n, secs, cid))
        await db.commit()


async def up_to_date(store, wait: float = 5.0) -> bool:
    """For pages: stale collections brought up to date on the side connection, waited for up to `wait` seconds
    (past that, or when the catalogue is busy, the members as they are)."""
    return await U.soon(store, "collections", ensure_fresh, wait)


async def ensure_fresh(store, cid: Optional[int] = None) -> None:
    """Refresh what's stale (all collections, or one); a rule that can't run keeps its old members and says why."""
    rev = await revision(store)
    rows = await store._all("SELECT id FROM collections WHERE revision != ?" + (" AND id = ?" if cid else ""),
                            (rev, cid) if cid else (rev,))
    for r in rows:
        try:
            await refresh(store, r["id"], rev)
        except R.RuleError as e:
            await store.db.execute("UPDATE collections SET error = ?, revision = ? WHERE id = ?", (str(e), rev, r["id"]))
            await store.db.commit()


# --------------------------------------------------------------------------- #
# reading
# --------------------------------------------------------------------------- #
def _view(row: Dict[str, Any]) -> Dict[str, Any]:
    node = _rule_of(row)
    out = dict(row)
    out["rules"] = node
    out["text"] = R.to_text(node)
    return out


async def listing(store) -> List[Dict[str, Any]]:
    await up_to_date(store)
    rows = await store._all(
        "SELECT c.id, c.name, c.description, c.rules, c.members, c.seconds, c.created, c.updated, c.error, "
        "(SELECT COUNT(*) FROM collection_items i WHERE i.collection_id = c.id AND i.how = 'added') AS added, "
        "(SELECT COUNT(*) FROM collection_items i WHERE i.collection_id = c.id AND i.how = 'excluded') AS excluded, "
        "(SELECT MIN(m.dated) FROM collection_members cm JOIN media m ON m.id = cm.media_id WHERE cm.collection_id = c.id) "
        "AS first, (SELECT MAX(m.dated) FROM collection_members cm JOIN media m ON m.id = cm.media_id "
        "WHERE cm.collection_id = c.id) AS last, (SELECT COUNT(*) FROM ai_docs d WHERE d.collection_id = c.id) AS docs, "
        "c.starred, c.seen_at, (SELECT COUNT(*) FROM collection_members cm WHERE cm.collection_id = c.id AND "
        "cm.at > COALESCE(c.seen_at, c.created, 0)) AS new "
        "FROM collections c ORDER BY c.name COLLATE NOCASE")
    return [_view(r) for r in rows]


async def get(store, cid: int) -> Dict[str, Any]:
    rows = [r for r in await listing(store) if r["id"] == cid]
    if not rows:
        raise LookupError(f"no collection #{cid}")
    out = rows[0]
    out["items"] = await store._all(
        "SELECT i.media_id, i.how, i.at, m.name, m.dated, m.duration FROM collection_items i JOIN media m ON "
        "m.id = i.media_id WHERE i.collection_id = ? ORDER BY i.how, m.name", (cid,))
    return out


async def member_ids(store, cid: int) -> List[int]:
    await up_to_date(store)
    rows = await store.db.execute_fetchall(
        "SELECT cm.media_id FROM collection_members cm JOIN media m ON m.id = cm.media_id WHERE cm.collection_id = ? "
        "ORDER BY m.dated, m.id", (cid,))
    return [r[0] for r in rows]


async def of_media(store, media_id: int) -> List[Dict[str, Any]]:
    """The collections a recording is in (and how), and the ones it was taken out of."""
    await up_to_date(store, wait=1.0)
    return await store._all(
        "SELECT c.id, c.name, i.how, CASE WHEN cm.media_id IS NOT NULL THEN 1 ELSE 0 END AS member, "
        "c.rules IS NOT NULL AS has_rules FROM collections c "
        "LEFT JOIN collection_members cm ON cm.collection_id = c.id AND cm.media_id = ? "
        "LEFT JOIN collection_items i ON i.collection_id = c.id AND i.media_id = ? "
        "WHERE cm.media_id IS NOT NULL OR i.media_id IS NOT NULL ORDER BY c.name COLLATE NOCASE", (media_id, media_id))


async def how_in(store, cid: int, ids: Sequence[int]) -> Dict[int, str]:
    """For members: 'added' by hand, else 'rules'."""
    if not ids:
        return {}
    rows = await store.db.execute_fetchall(
        f"SELECT media_id FROM collection_items WHERE collection_id = ? AND how = 'added' AND media_id IN "
        f"({', '.join('?' * len(ids))})", (cid, *ids))
    added = {r[0] for r in rows}
    return {i: ("added" if i in added else "rules") for i in ids}


async def duplicates(store, cid: int) -> Dict[str, Any]:
    """Copies among a collection's recordings: the same file (its bytes), or the same sound once decoded (in
    another container, tagged otherwise). Each group keeps one: transcribed (not a copy of another's transcript),
    edited by hand, then the oldest; the others are its copies, to take out of the collection.
    {"groups": [{"why", "keep", "copies": [ids], "items": [...]}], "copies": n, "recordings": n}"""
    await up_to_date(store)
    rows = await store._all(
        "SELECT m.id, m.name, m.dir, m.dated, m.duration, m.size, m.content_key, m.audio_key, r.kind, r.reused_from, "
        "r.edited FROM collection_members cm JOIN media m ON m.id = cm.media_id "
        "LEFT JOIN results r ON r.media_id = m.id WHERE cm.collection_id = ? ORDER BY m.id", (cid,))
    up: Dict[int, int] = {}

    def top(i: int) -> int:
        while up.get(i, i) != i:
            up[i] = up.get(up[i], up[i])
            i = up[i]
        return i
    first: Dict[str, int] = {}
    for r in rows:
        for kind in ("content_key", "audio_key"):
            key = r[kind]
            if not key:
                continue
            key = f"{kind}:{key}"
            if key in first:
                a, b = top(first[key]), top(r["id"])
                if a != b:
                    up[max(a, b)] = min(a, b)
            else:
                first[key] = r["id"]
    by: Dict[int, List[Dict[str, Any]]] = {}
    for r in rows:
        by.setdefault(top(r["id"]), []).append(r)
    groups = []
    for members in by.values():
        if len(members) < 2:
            continue
        members.sort(key=lambda r: (r["kind"] != "ok", r["reused_from"] is not None, not r["edited"], r["id"]))
        same_file = len({r["content_key"] for r in members}) == 1 and members[0]["content_key"]
        items = [{k: r[k] for k in ("id", "name", "dir", "dated", "duration", "size", "kind", "reused_from", "edited")}
                 for r in members]
        groups.append({"why": "same file" if same_file else "same sound", "keep": members[0]["id"],
                       "copies": [r["id"] for r in members[1:]], "items": items})
    groups.sort(key=lambda g: g["keep"])
    return {"groups": groups, "copies": sum(len(g["copies"]) for g in groups), "recordings": len(rows)}


# --------------------------------------------------------------------------- #
# changing
# --------------------------------------------------------------------------- #
def _name(name: Any) -> str:
    n = " ".join(str(name or "").split())
    if not n:
        raise ValueError("a collection needs a name")
    if len(n) > 80:
        raise ValueError("keep the name under 80 characters")
    return n


def _rules_in(rules: Any = None, text: Optional[str] = None) -> Optional[R.Node]:
    node = R.parse(text) if text is not None and str(text).strip() else rules
    if node in ("", {}, []):
        node = None
    return R.check(node)


async def create(store, name: str, description: str = "", rules: Any = None, text: Optional[str] = None,
                 add: Iterable[int] = ()) -> int:
    n = _name(name)
    if await store._one("SELECT id FROM collections WHERE name = ? COLLATE NOCASE", (n,)):
        raise ValueError(f"there's already a collection called {n!r}")
    node = _rules_in(rules, text)
    now = time.time()
    cur = await store.db.execute("INSERT INTO collections(name, description, rules, created, updated) VALUES "
                                 "(?, ?, ?, ?, ?)", (n, description or "", R.dumps(node), now, now))
    cid = cur.lastrowid
    await store.db.commit()
    ids = list(add)
    if ids:
        await set_items(store, cid, add=ids)
    else:
        await refresh(store, cid)
    await seen(store, cid)  # what it starts with isn't new
    return cid


async def seen(store, cid: int) -> None:
    """Opened: what's in it now is no longer new."""
    await store.db.execute("UPDATE collections SET seen_at = ? WHERE id = ?", (time.time(), cid))
    await store.db.commit()


async def star(store, cid: int, on: bool) -> None:
    await store.db.execute("UPDATE collections SET starred = ? WHERE id = ?", (time.time() if on else None, cid))
    await store.db.commit()


_UNSET: Any = object()


async def update(store, cid: int, name: Any = _UNSET, description: Any = _UNSET, rules: Any = _UNSET,
                 text: Any = _UNSET) -> None:
    sets, args = [], []
    if name is not _UNSET:
        n = _name(name)
        other = await store._one("SELECT id FROM collections WHERE name = ? COLLATE NOCASE AND id != ?", (n, cid))
        if other:
            raise ValueError(f"there's already a collection called {n!r}")
        sets.append("name = ?")
        args.append(n)
    if description is not _UNSET:
        sets.append("description = ?")
        args.append(description or "")
    if rules is not _UNSET or text is not _UNSET:
        node = _rules_in(None if rules is _UNSET else rules, None if text is _UNSET else text)
        sets.append("rules = ?")
        args.append(R.dumps(node))
    if not sets:
        return
    sets.append("updated = ?")
    args.append(time.time())
    await store.db.execute(f"UPDATE collections SET {', '.join(sets)} WHERE id = ?", (*args, cid))
    await store.db.commit()
    await refresh(store, cid)


async def delete(store, cid: int) -> None:
    """The collection goes (its recordings stay), with its own fields' values, the fields it gave its members (and
    their values: field_values cascade) and its page of notes."""
    from . import fieldsets as FS
    await store.db.execute("UPDATE ai_docs SET collection_id = NULL WHERE collection_id = ?", (cid,))
    await FS.forget(store, f"c{cid}")
    await store.db.execute("DELETE FROM field_values WHERE field_id IN (SELECT id FROM fields WHERE collection_id = ?)",
                           (cid,))
    await store.db.execute("DELETE FROM fields WHERE collection_id = ?", (cid,))
    await store.db.execute("DELETE FROM pages WHERE target = ?", (f"c{cid}",))
    await store.db.execute("DELETE FROM page_links WHERE target = ?", (f"c{cid}",))
    await store.db.execute("DELETE FROM collections WHERE id = ?", (cid,))
    await store.db.commit()


async def set_items(store, cid: int, add: Iterable[int] = (), remove: Iterable[int] = (),
                    exclude: Iterable[int] = (), include: Iterable[int] = ()) -> Dict[str, int]:
    """add: in by hand. remove: out (undoes an add; a rule match is excluded). exclude: out even if a rule
    matches. include: undo an exclusion."""
    db, now = store.db, time.time()
    done = {"added": 0, "removed": 0, "excluded": 0, "included": 0}
    for mid in add:
        await db.execute("INSERT INTO collection_items(collection_id, media_id, how, at) VALUES (?, ?, 'added', ?) "
                         "ON CONFLICT(collection_id, media_id) DO UPDATE SET how = 'added', at = excluded.at",
                         (cid, int(mid), now))
        done["added"] += 1
    rule_ids = None
    for mid in remove:
        mid = int(mid)
        row = await store._one("SELECT how FROM collection_items WHERE collection_id = ? AND media_id = ?", (cid, mid))
        if row and row["how"] == "added":
            await db.execute("DELETE FROM collection_items WHERE collection_id = ? AND media_id = ?", (cid, mid))
        if rule_ids is None:
            rule_ids = await _rule_matches(store, cid)
        if mid in rule_ids:
            exclude = list(exclude) + [mid]
        done["removed"] += 1
    for mid in exclude:
        await db.execute("INSERT INTO collection_items(collection_id, media_id, how, at) VALUES (?, ?, 'excluded', ?) "
                         "ON CONFLICT(collection_id, media_id) DO UPDATE SET how = 'excluded', at = excluded.at",
                         (cid, int(mid), now))
        done["excluded"] += 1
    for mid in include:
        await db.execute("DELETE FROM collection_items WHERE collection_id = ? AND media_id = ? AND how = 'excluded'",
                         (cid, int(mid)))
        done["included"] += 1
    await db.execute("UPDATE collections SET updated = ? WHERE id = ?", (now, cid))
    await db.commit()
    await refresh(store, cid)
    return done


async def _rule_matches(store, cid: int) -> set:
    row = await store._one("SELECT rules FROM collections WHERE id = ?", (cid,))
    node = _rule_of(row or {})
    if not node:
        return set()
    comp = R.compile_rule(node, store.fts)
    rows = await store.db.execute_fetchall(f"SELECT m.id FROM media m LEFT JOIN results r ON r.media_id = m.id "
                                           f"WHERE {comp.sql}", comp.args)
    return {r[0] for r in rows}


# --------------------------------------------------------------------------- #
# trying a rule
# --------------------------------------------------------------------------- #
async def preview(store, rules: Any = None, text: Optional[str] = None, limit: int = 8) -> Dict[str, Any]:
    """How many recordings a rule takes, the newest few, and the lines that made them match."""
    node = _rules_in(rules, text)
    if node is None:
        return {"rules": None, "text": "", "count": 0, "seconds": 0, "results": []}
    comp = R.compile_rule(node, store.fts)
    if comp.collections:
        await up_to_date(store)
    base = f"FROM media m LEFT JOIN results r ON r.media_id = m.id WHERE {comp.sql}"
    count, secs = (await store.db.execute_fetchall(f"SELECT COUNT(*), COALESCE(SUM(m.duration), 0) {base}",
                                                   comp.args))[0]
    rows = await store._all(f"SELECT m.id, m.name, m.dated, m.duration, r.language, r.kind {base} "
                            f"ORDER BY m.dated DESC, m.id DESC LIMIT ?", [*comp.args, limit])
    hint = R.line_hint(node, store.fts)
    if hint and rows:
        ids = [r["id"] for r in rows]
        lines = await store._all(
            f"SELECT s.media_id, s.idx, s.t0, COALESCE(lv.name, s.speaker) AS speaker, s.text FROM segments s "
            f"LEFT JOIN speakers lsp ON lsp.media_id = s.media_id AND lsp.label = s.speaker "
            f"LEFT JOIN voices lv ON lv.id = lsp.voice_id JOIN media m ON m.id = s.media_id "
            f"LEFT JOIN results r ON r.media_id = m.id WHERE s.media_id IN ({', '.join('?' * len(ids))}) "
            f"AND {hint.sql} ORDER BY s.media_id, s.idx LIMIT 400", [*ids, *hint.args])
        per: Dict[int, List[Dict[str, Any]]] = {}
        for ln in lines:
            lst = per.setdefault(ln["media_id"], [])
            if len(lst) < 2:
                lst.append({"idx": ln["idx"], "t0": ln["t0"], "speaker": ln["speaker"], "text": ln["text"]})
        for r in rows:
            r["lines"] = per.get(r["id"], [])
    return {"rules": node, "text": R.to_text(node), "count": count, "seconds": secs, "results": rows}
