"""Active-active replication between pytts nodes, the CouchDB way.

Every node holds the whole catalogue and changes it on its own (transcribes, you edit, names voices...).
What it changes becomes documents with revisions ("3-9f1c..": the generation and a hash of the content):
a recording (by its content key, so the same file under other paths is one document: its transcript and
translation lines, speakers and turns, notes, your fields and title, chapters, description, AI notes, mood
tags), a voice, a field, a collection, a watched folder, a claim on a file being transcribed. Each node
keeps a changes feed (a sequence number per change), and pulls the others' feeds from where it stopped
last time (a checkpoint per node), asking only for revisions it doesn't have.

A revision that descends from the one here replaces it. When two nodes changed the same document while
apart, both pick the same winner (the longer history, then the higher hash) and nothing is lost: the
losing transcript is kept in the recording's History on the node where it lost.

Local-only: History versions, the undo list, voiceprint windows, runs and caches, where the file lives on
each machine (a recording's origin is replicated; each node maps it to its own path). Copies of one file here
(the same bytes under other paths, each with the transcript of the first as its own) are one recording to the
other nodes: the first copy catalogued here is the one they get."""

import base64
import hashlib
import json
import time
from pathlib import Path
from typing import Any, Callable, Dict, List, Optional, Sequence, Tuple

class Busy(RuntimeError):
    """The catalogue here was locked by another writer for longer than pytts waits: the sync stops where it is
    and goes on with the next one (nothing is lost; what came over stays)."""


def _busy(store, doing: str) -> Busy:
    from .store import busy_ms, who_writes
    return Busy(f"its catalogue was busy while {doing}: {who_writes(store.path, store.db)} held it for over "
                f"{busy_ms() / 1000:.0f} s")


SCHEMA = """
CREATE TABLE IF NOT EXISTS node_docs (
  id TEXT PRIMARY KEY, rev TEXT NOT NULL, revs TEXT NOT NULL, body TEXT, deleted INTEGER DEFAULT 0,
  seq INTEGER NOT NULL);
CREATE INDEX IF NOT EXISTS node_docs_seq ON node_docs(seq);
CREATE TABLE IF NOT EXISTS node_dirty (kind TEXT NOT NULL, ref TEXT NOT NULL, PRIMARY KEY (kind, ref));
CREATE TABLE IF NOT EXISTS node_checkpoints (peer TEXT PRIMARY KEY, since INTEGER DEFAULT 0, at REAL);
CREATE TABLE IF NOT EXISTS node_claims (fp TEXT PRIMARY KEY, node TEXT NOT NULL, at REAL, until REAL);
CREATE TABLE IF NOT EXISTS node_retry (peer TEXT NOT NULL, id TEXT NOT NULL, error TEXT, at REAL, tries INTEGER DEFAULT 0,
  PRIMARY KEY (peer, id));
CREATE TABLE IF NOT EXISTS peers (
  id TEXT PRIMARY KEY, name TEXT, pubkey TEXT NOT NULL UNIQUE, addresses TEXT, options TEXT, added REAL,
  last_seen REAL, last_sync REAL, status TEXT, error TEXT, info TEXT);
"""
COLUMNS = (("media", "origin_node", "TEXT"), ("media", "origin_path", "TEXT"), ("voices", "uid", "TEXT"),
           ("collections", "uid", "TEXT"), ("watches", "uid", "TEXT"))
# Not INSERT OR IGNORE: an upsert (INSERT ... ON CONFLICT DO UPDATE) that fires a trigger overrides the trigger's
# OR IGNORE, so marking a change already marked failed ("UNIQUE constraint failed: node_dirty.kind, node_dirty.ref").
_MARK = ("INSERT INTO node_dirty(kind, ref) SELECT '{kind}', CAST({ref} AS TEXT) WHERE NOT EXISTS "
         "(SELECT 1 FROM node_dirty WHERE kind = '{kind}' AND ref = CAST({ref} AS TEXT));")
TRIGGERS_VERSION = "3"
_TRIGGERS = [
    # what a recording's document holds
    *[(t, w, "rec", f"{'NEW' if w != 'DELETE' else 'OLD'}.media_id", "") for t in
      ("segments", "results", "speakers", "turns", "notes", "highlights", "field_values", "line_tags")
      for w in ("INSERT", "UPDATE", "DELETE")],
    *[("ai_docs", w, "rec", f"{'NEW' if w != 'DELETE' else 'OLD'}.media_id",
       f"WHEN {'NEW' if w != 'DELETE' else 'OLD'}.media_id IS NOT NULL") for w in ("INSERT", "UPDATE", "DELETE")],
    ("media", "INSERT", "rec", "NEW.id", ""),
    ("media", "UPDATE OF title, description, notes, date_set, dated, chapters, descriptive, access, remote, duration",
     "rec", "NEW.id", ""),
    ("media", "DELETE", "recgone", "OLD.content_key", "WHEN OLD.content_key IS NOT NULL"),
    ("voices", "INSERT", "voice", "NEW.id", ""), ("voices", "UPDATE", "voice", "NEW.id", ""),
    ("voices", "DELETE", "voicegone", "OLD.uid", "WHEN OLD.uid IS NOT NULL"),
    ("fields", "INSERT", "field", "NEW.name", ""), ("fields", "UPDATE", "field", "NEW.name", ""),
    ("fields", "DELETE", "fieldgone", "OLD.name", ""),
    ("collections", "INSERT", "collection", "NEW.id", ""), ("collections", "UPDATE OF name, description, rules, uid",
                                                            "collection", "NEW.id", ""),
    ("collections", "DELETE", "collectiongone", "OLD.uid", "WHEN OLD.uid IS NOT NULL"),
    ("collection_items", "INSERT", "collection", "NEW.collection_id", ""),
    ("collection_items", "UPDATE", "collection", "NEW.collection_id", ""),
    ("collection_items", "DELETE", "collection", "OLD.collection_id", ""),
    ("watches", "INSERT", "watch", "NEW.id", ""), ("watches", "UPDATE OF path, enabled, options, uid", "watch", "NEW.id", ""),
    ("watches", "DELETE", "watchgone", "OLD.uid", "WHEN OLD.uid IS NOT NULL"),
    ("node_claims", "INSERT", "claim", "NEW.fp", ""), ("node_claims", "UPDATE", "claim", "NEW.fp", ""),
    ("copies", "INSERT", "rec", "NEW.media_id", ""), ("copies", "UPDATE OF path", "rec", "NEW.media_id", ""),
]


async def ensure(store) -> None:
    """Tables, columns and the triggers that note what changed (once per database)."""
    if getattr(store, "_replication_ready", False):
        return
    await store.db.executescript(SCHEMA)
    for table, col, decl in COLUMNS:
        cols = {r[1] for r in await store.db.execute_fetchall(f"PRAGMA table_info({table})")}
        if col not in cols:
            await store.db.execute(f"ALTER TABLE {table} ADD COLUMN {col} {decl}")
    have = await store._one("SELECT value FROM meta WHERE key = 'node_triggers'")
    if not have or have["value"] != TRIGGERS_VERSION:  # made by an older pytts: made again
        for r in await store._all("SELECT name FROM sqlite_master WHERE type = 'trigger' AND name LIKE 'node\\_%' "
                                  "ESCAPE '\\'"):
            await store.db.execute(f"DROP TRIGGER IF EXISTS {r['name']}")
        await store.db.execute("INSERT INTO meta(key, value) VALUES ('node_triggers', ?) ON CONFLICT(key) DO UPDATE "
                               "SET value = excluded.value", (TRIGGERS_VERSION,))
    for i, (table, when, kind, ref, cond) in enumerate(_TRIGGERS):
        name = f"node_{table}_{i}"
        await store.db.execute(f"CREATE TRIGGER IF NOT EXISTS {name} AFTER {when} ON {table} {cond} BEGIN "
                               + _MARK.format(kind=kind, ref=ref) + " END")
    # everything there before replication started is a change to publish once
    if not (await store.db.execute_fetchall("SELECT 1 FROM node_docs LIMIT 1")) and \
            not (await store.db.execute_fetchall("SELECT 1 FROM meta WHERE key = 'node_seeded'")):
        await store.db.execute("INSERT OR IGNORE INTO meta(key, value) VALUES ('node_seeded', '1')")
        await store.db.execute("INSERT OR IGNORE INTO node_dirty SELECT 'rec', id FROM media")
        for kind, sql in (("voice", "SELECT 'voice', id FROM voices"), ("field", "SELECT 'field', name FROM fields"),
                          ("collection", "SELECT 'collection', id FROM collections"),
                          ("watch", "SELECT 'watch', id FROM watches")):
            await store.db.execute(f"INSERT OR IGNORE INTO node_dirty {sql}")
    await store.db.commit()
    store._replication_ready = True


def canonical(body: Any) -> str:
    return json.dumps(body, sort_keys=True, separators=(",", ":"), ensure_ascii=False)


def _h(body: Any) -> str:
    return hashlib.sha256(canonical(body).encode()).hexdigest()[:16]


def _gen(rev: str) -> int:
    return int(rev.split("-", 1)[0])


def winner(a: str, b: str) -> str:
    """Both nodes pick the same: the longer history, then the higher hash."""
    return max(a, b, key=lambda r: (_gen(r), r.split("-", 1)[1]))


def _r(x: Optional[float]) -> Optional[float]:
    return None if x is None else round(float(x), 3)


def _b64(blob: Optional[bytes]) -> Optional[str]:
    return base64.b64encode(blob).decode() if blob else None


def _unb64(s: Optional[str]) -> Optional[bytes]:
    return base64.b64decode(s) if s else None


def _json(v: Any) -> Any:
    if v is None or v == "":
        return None
    try:
        return json.loads(v)
    except (TypeError, ValueError):
        return v


# --------------------------------------------------------------------------- #
# Building documents from the catalogue
# --------------------------------------------------------------------------- #
_UID_FROM = {"voices": "name || '|' || COALESCE(created, '') || '|' || id",
             "collections": "name || '|' || COALESCE(created, '') || '|' || id",
             "watches": "path || '|' || COALESCE(added, '') || '|' || id"}


async def _uid(store, table: str, rowid: int) -> str:
    """A stable id for a row other nodes will refer to (the same for copies of one catalogue)."""
    row = await store._one(f"SELECT uid, {_UID_FROM[table]} AS seed FROM {table} WHERE id = ?", (rowid,))
    if row and row["uid"]:
        return row["uid"]
    uid = hashlib.sha1(str(row["seed"] if row else rowid).encode()).hexdigest()[:32]
    await store.db.execute(f"UPDATE {table} SET uid = ? WHERE id = ?", (uid, rowid))
    return uid


async def build(store, self_id: str, kind: str, ref: str) -> Tuple[Optional[str], Optional[Dict[str, Any]]]:
    """(document id, body) for a change noted as (kind, ref); body None: it was deleted."""
    if kind == "recgone":
        left = await store._one("SELECT id FROM media WHERE content_key = ? ORDER BY id LIMIT 1", (ref,))
        if left:  # one copy of the file went; another copy here is the recording now
            return await _build_rec(store, self_id, left["id"])
        return f"rec:{ref}", None
    if kind.endswith("gone"):
        return f"{kind[:-4]}:{ref}", None
    if kind == "rec":
        return await _build_rec(store, self_id, int(ref))
    if kind == "voice":
        v = await store._one("SELECT * FROM voices WHERE id = ?", (int(ref),))
        if not v:
            return None, None
        uid = v["uid"] or await _uid(store, "voices", v["id"])
        return f"voice:{uid}", {"type": "voice", "uid": uid, "name": v["name"], "auto": int(v["auto"] or 0),
                                "centroid": _b64(v["centroid"]), "model": v["model"]}
    if kind == "field":
        f = await store._one("SELECT * FROM fields WHERE name = ?", (ref,))
        if not f:
            return f"field:{ref.lower()}", None
        return f"field:{f['name'].lower()}", {"type": "field", "name": f["name"], "label": f["label"], "ftype": f["type"],
                                              "options": _json(f["options"]), "help": f["help"],
                                              "position": f["position"] or 0}
    if kind == "collection":
        c = await store._one("SELECT * FROM collections WHERE id = ?", (int(ref),))
        if not c:
            return None, None
        uid = c["uid"] or await _uid(store, "collections", c["id"])
        items = await store._all("SELECT m.content_key AS fp, i.how FROM collection_items i JOIN media m ON "
                                 "m.id = i.media_id WHERE i.collection_id = ? AND m.content_key IS NOT NULL "
                                 "ORDER BY m.content_key", (c["id"],))
        body = {"type": "collection", "uid": uid, "name": c["name"], "description": c["description"],
                "rules": _json(c["rules"]), "items": [[i["fp"], i["how"]] for i in items]}
        if c.get("voice_policy"):  # its voice rule, the voices it names by their uids (the same on every node)
            from . import voicerules as VR
            p = VR.parse(c["voice_policy"])
            uids = []
            for vid in p["chosen"]:
                v = await store._one("SELECT id, uid FROM voices WHERE id = ?", (vid,))
                if v:
                    uids.append(v["uid"] or await _uid(store, "voices", v["id"]))
            body["voice_policy"] = {**p, "chosen": uids}
        return f"collection:{uid}", body
    if kind == "watch":
        w = await store._one("SELECT * FROM watches WHERE id = ?", (int(ref),))
        if not w:
            return None, None
        uid = w["uid"] or await _uid(store, "watches", w["id"])
        return f"watch:{uid}", {"type": "watch", "uid": uid, "path": w["path"], "enabled": int(w["enabled"] or 0),
                                "options": _json(w["options"]) or {}, "from": self_id}
    if kind == "claim":
        c = await store._one("SELECT * FROM node_claims WHERE fp = ?", (ref,))
        if not c:
            return f"claim:{ref}", None
        return f"claim:{ref}", {"type": "claim", "fp": ref, "node": c["node"], "at": _r(c["at"]), "until": _r(c["until"])}
    return None, None


async def _build_rec(store, self_id: str, mid: int):
    m = await store._one("SELECT * FROM media WHERE id = ?", (mid,))
    if not m:
        return None, None
    fp = m.get("content_key")
    if not fp and Path(m["path"]).is_file():
        from .audio import content_key
        fp = content_key(Path(m["path"]))
        await store.db.execute("UPDATE media SET content_key = ? WHERE id = ?", (fp, mid))
    if not fp:
        return None, None  # can't be told apart on another machine
    if await store._one("SELECT 1 FROM media WHERE content_key = ? AND id < ? LIMIT 1", (fp, mid)):
        return None, None  # another copy of the same file here is the recording the other nodes know
    if not m.get("origin_node"):
        await store.db.execute("UPDATE media SET origin_node = ?, origin_path = ? WHERE id = ?", (self_id, m["path"], mid))
        m["origin_node"], m["origin_path"] = self_id, m["path"]
    r = await store._one("SELECT kind, status, language, urdu_share, model, transcript, translation, source, voice_model, "
                         "edited, updated FROM results WHERE media_id = ?", (mid,))
    segs = await store._all("SELECT idx, t0, t1, speaker, language, text, translation FROM segments WHERE media_id = ? "
                            "ORDER BY idx", (mid,))
    sps = await store._all("SELECT sp.label, sp.seconds, sp.turns, sp.centroid, sp.model, sp.grouped, v.uid AS voice, "
                           "v.id AS vid FROM speakers sp LEFT JOIN voices v ON v.id = sp.voice_id WHERE sp.media_id = ? "
                           "ORDER BY sp.label", (mid,))
    for s in sps:
        if s["vid"] and not s["voice"]:
            s["voice"] = await _uid(store, "voices", s["vid"])
    turns = await store._all("SELECT label, t0, t1 FROM turns WHERE media_id = ? ORDER BY t0, label", (mid,))
    notes = await store._all("SELECT idx, t, text, created FROM notes WHERE media_id = ? AND highlight_id IS NULL", (mid,))
    marks = await store._all("SELECT id, idx0, off0, idx1, off1, quote, prefix, suffix, color, t0, t1, created "
                             "FROM highlights WHERE media_id = ?", (mid,))
    said: Dict[int, List[List[Any]]] = {}
    for n in await store._all("SELECT highlight_id, text, created FROM notes WHERE media_id = ? AND "
                              "highlight_id IS NOT NULL", (mid,)):
        said.setdefault(n["highlight_id"], []).append([n["text"], _r(n["created"])])
    fields = await store._all("SELECT f.name, v.value FROM field_values v JOIN fields f ON f.id = v.field_id "
                              "WHERE v.media_id = ? ORDER BY f.name", (mid,))
    docs = await store._all("SELECT kind, title, workflow, prompt, model, content, meta, created FROM ai_docs "
                            "WHERE media_id = ?", (mid,))
    tags = await store._all("SELECT idx, emotion, events, lang, method FROM line_tags WHERE media_id = ? ORDER BY idx", (mid,))
    body = {
        "type": "rec", "fp": fp, "name": m["name"], "ext": m["ext"], "size": m["size"], "duration": _r(m["duration"]),
        "dated": _r(m["dated"]), "has_video": int(m["has_video"] or 0), "title": m.get("title"),
        "description": m.get("description"), "notes": m.get("notes"), "date_set": _r(m.get("date_set")),
        "chapters": _json(m.get("chapters")), "descriptive": _json(m.get("descriptive")), "access": m.get("access"),
        "remote": m.get("remote"), "origin": {"node": m["origin_node"], "path": m["origin_path"]},
        "result": None if not r else {k: (_r(v) if isinstance(v, float) else v) for k, v in r.items()},
        "segments": [[s["idx"], _r(s["t0"]), _r(s["t1"]), s["speaker"], s["language"], s["text"], s["translation"]]
                     for s in segs],
        "speakers": [{"label": s["label"], "seconds": _r(s["seconds"]), "turns": s["turns"], "centroid": _b64(s["centroid"]),
                      "model": s["model"], "voice": s["voice"], "grouped": int(s["grouped"] or 0)} for s in sps],
        "turns": [[t["label"], _r(t["t0"]), _r(t["t1"])] for t in turns],
        "line_notes": sorted([[n["idx"], _r(n["t"]), n["text"], _r(n["created"])] for n in notes],
                        key=lambda n: (n[0] if n[0] is not None else -1, n[1] or 0, n[2])),
        "fields": {f["name"]: f["value"] for f in fields},
        "highlights": sorted([[h["idx0"], h["off0"], h["idx1"], h["off1"], h["quote"], h["prefix"], h["suffix"],
                               h["color"], _r(h["t0"]), _r(h["t1"]), _r(h["created"]),
                               sorted(said.get(h["id"], []), key=lambda n: (n[1] or 0, n[0]))] for h in marks],
                             key=lambda h: (h[0], h[1], h[2], h[3], h[10] or 0)),
        "ai_docs": sorted([{**d, "created": _r(d["created"])} for d in docs],
                          key=lambda d: (d["created"] or 0, d["title"] or "")),
        "line_tags": [[t["idx"], t["emotion"], t["events"], t["lang"], t["method"]] for t in tags],
    }
    try:  # where it's kept in the default store (every node can play it from there)
        kept = await store._all("SELECT store, path FROM copies WHERE media_id = ? AND path IS NOT NULL AND "
                                "error IS NULL ORDER BY store", (mid,))
    except Exception:
        kept = []
    if kept:
        body["copies"] = [[c["store"], c["path"]] for c in kept]
    return f"rec:{fp}", body


# --------------------------------------------------------------------------- #
# The changes feed
# --------------------------------------------------------------------------- #
async def _next_seq(store) -> int:
    row = await store.db.execute_fetchall("SELECT COALESCE(MAX(seq), 0) + 1 FROM node_docs")
    return row[0][0]


PUBLISH_CHUNK = 25       # documents per transaction while publishing
PUBLISH_HOLD = 0.5       # ... or seconds: then it's committed, so other writers get their turn


async def publish(store, self_id: str, limit: int = 5000, seconds: Optional[float] = None) -> int:
    """Turn what changed into new revisions (a change that changed nothing makes none). In short
    transactions: a recording's document is read whole (every line), and one transaction for thousands of them
    held the catalogue's write lock for minutes - every other writer (a transcription run, the other direction
    of a sync) waited, and past pytts's wait failed with "database is locked". When another writer holds it
    too long here, publishing stops (logged) and the rest is published with the next sync.
    `seconds`: stop after about that long (a request answers in time; the rest goes next time). One publish at
    a time per connection: a second caller meanwhile doesn't do the same work again."""
    import asyncio
    from .store import is_busy
    lock = getattr(store, "_publishing", None)
    if lock is None:
        lock = store._publishing = asyncio.Lock()
    if lock.locked():
        return 0
    async with lock:
        try:
            await ensure(store)
        except Exception as e:
            if not is_busy(e):
                raise
            await _rollback(store)
            _note_busy(store, "publishing", e)
            return 0
        rows = await store.db.execute_fetchall("SELECT kind, ref FROM node_dirty LIMIT ?", (limit,))
        made, n, start = 0, 0, time.monotonic()
        began = start
        try:
            for kind, ref in rows:
                doc_id, body = await build(store, self_id, kind, ref)
                await store.db.execute("DELETE FROM node_dirty WHERE kind = ? AND ref = ?", (kind, ref))
                if doc_id:
                    made += await _put_local(store, doc_id, body)
                n += 1
                if n >= PUBLISH_CHUNK or time.monotonic() - began > PUBLISH_HOLD:
                    await store.db.commit()
                    n, began = 0, time.monotonic()
                    if seconds is not None and began - start > seconds:
                        break
            await store.db.commit()
        except Exception as e:
            if not is_busy(e):
                raise
            await _rollback(store)  # this chunk's marks stay: published next time
            _note_busy(store, "publishing", e)
        return made


async def _rollback(store) -> None:
    try:
        await store.db.rollback()
    except Exception:
        pass


def _note_busy(store, doing: str, e: BaseException) -> None:
    from .logs import log
    log.info("nodes: %s (tried again with the next sync)", _busy(store, doing))


async def _put_local(store, doc_id: str, body: Optional[Dict[str, Any]]) -> int:
    cur = await store._one("SELECT rev, revs, deleted FROM node_docs WHERE id = ?", (doc_id,))
    if body is None and (not cur or cur["deleted"]):
        return 0
    h = _h(body) if body is not None else "0" * 16
    if cur and cur["rev"].split("-", 1)[1] == h and bool(cur["deleted"]) == (body is None):
        return 0
    rev = f"{_gen(cur['rev']) + 1 if cur else 1}-{h}"
    revs = [rev] + (json.loads(cur["revs"]) if cur else [])[:63]
    await store.db.execute("INSERT INTO node_docs(id, rev, revs, body, deleted, seq) VALUES (?, ?, ?, ?, ?, ?) "
                           "ON CONFLICT(id) DO UPDATE SET rev = excluded.rev, revs = excluded.revs, body = excluded.body, "
                           "deleted = excluded.deleted, seq = excluded.seq",
                           (doc_id, rev, json.dumps(revs), canonical(body) if body is not None else None,
                            int(body is None), await _next_seq(store)))
    return 1


async def changes(store, since: int, limit: int = 500) -> Dict[str, Any]:
    rows = await store._all("SELECT id, rev, revs, deleted, seq FROM node_docs WHERE seq > ? ORDER BY seq LIMIT ?",
                            (since, limit + 1))
    more = len(rows) > limit
    rows = rows[:limit]
    return {"rows": [{"id": r["id"], "rev": r["rev"], "revs": json.loads(r["revs"]), "deleted": bool(r["deleted"])}
                     for r in rows], "last": rows[-1]["seq"] if rows else since, "more": more}


async def docs(store, ids: Sequence[str]) -> List[Dict[str, Any]]:
    if not ids:
        return []
    rows = await store._all(f"SELECT id, rev, revs, body, deleted FROM node_docs WHERE id IN ({', '.join('?' * len(ids))})",
                            list(ids))
    return [{"id": r["id"], "rev": r["rev"], "revs": json.loads(r["revs"]), "deleted": bool(r["deleted"]),
             "body": json.loads(r["body"]) if r["body"] else None} for r in rows]


def decide(local: Optional[Dict[str, Any]], incoming: Dict[str, Any]) -> str:
    """take | keep | same | take-conflict | keep-conflict"""
    if local is None:
        return "take"
    if local["rev"] == incoming["rev"]:
        return "same"
    if local["rev"] in incoming["revs"]:
        return "take"
    if incoming["rev"] in local["revs"]:
        return "keep"
    return "take-conflict" if winner(local["rev"], incoming["rev"]) == incoming["rev"] else "keep-conflict"


# --------------------------------------------------------------------------- #
# Applying another node's documents here
# --------------------------------------------------------------------------- #
class PathMap:
    """Where another node's files are here: [{"there": "/mnt/nas", "here": "/Volumes/nas"}]."""

    def __init__(self, pairs: Sequence[Dict[str, str]] = ()):
        self.pairs = sorted([(p.get("there", "").rstrip("/"), p.get("here", "").rstrip("/")) for p in pairs or []
                             if p.get("there") and p.get("here")], key=lambda p: -len(p[0]))

    def here(self, path: str) -> Optional[str]:
        for there, here in self.pairs:
            if path == there or path.startswith(there + "/"):
                return here + path[len(there):]
        return None

    def there(self, path: str) -> Optional[str]:
        for there, here in self.pairs:
            if path == here or path.startswith(here + "/"):
                return there + path[len(here):]
        return None


async def apply(store, doc: Dict[str, Any], peer_id: str, paths: PathMap, self_id: str) -> str:
    """Bring one document here (deciding against what's here first). Returns what happened."""
    local = await store._one("SELECT rev, revs, body, deleted FROM node_docs WHERE id = ?", (doc["id"],))
    if local:
        local = {**local, "revs": json.loads(local["revs"])}
    what = decide(local, doc)
    if what in ("same", "keep"):
        return what
    if local is not None and doc["id"].startswith("voice:"):  # a stand-in name never wins over a real one
        mine = json.loads(local["body"]) if local.get("body") else None
        if what == "keep-conflict" and _is_placeholder(doc["id"], mine) and not _is_placeholder(doc["id"], doc.get("body")):
            what = "take-conflict"
        elif what == "take-conflict" and _is_placeholder(doc["id"], doc.get("body")) and mine \
                and not _is_placeholder(doc["id"], mine):
            what = "keep-conflict"
    if what == "keep-conflict":
        # ours wins: theirs goes to History; our revision now counts theirs as an ancestor
        if doc["id"].startswith("rec:") and doc.get("body"):
            await _keep_version(store, doc["body"], f"Their version from another node ({peer_id[:7]}), not kept")
        revs = [local["rev"]] + [r for r in local["revs"][1:] + doc["revs"] if r != local["rev"]][:63]
        await store.db.execute("UPDATE node_docs SET revs = ?, seq = ? WHERE id = ?",
                               (json.dumps(list(dict.fromkeys(revs))), await _next_seq(store), doc["id"]))
        await store.db.commit()
        return what
    if what == "take-conflict" and local and local.get("body") and doc["id"].startswith("rec:"):
        await _keep_version(store, json.loads(local["body"]), f"This node's version before a sync with {peer_id[:7]}")
    kind = doc["id"].split(":", 1)[0]
    body = doc.get("body")
    dirty: List[Tuple[str, str]] = []
    if kind == "rec":
        dirty = await _apply_rec(store, doc["id"][4:], body if not doc["deleted"] else None, paths, peer_id)
    elif kind == "voice":
        dirty = await _apply_voice(store, doc["id"][6:], body if not doc["deleted"] else None)
    elif kind == "field":
        dirty = await _apply_field(store, body if not doc["deleted"] else None, doc["id"][6:])
    elif kind == "collection":
        dirty = await _apply_collection(store, doc["id"][11:], body if not doc["deleted"] else None)
    elif kind == "watch":
        dirty = await _apply_watch(store, doc["id"][6:], body if not doc["deleted"] else None, paths, self_id)
    elif kind == "claim":
        if doc["deleted"] or not body:
            await store.db.execute("DELETE FROM node_claims WHERE fp = ?", (doc["id"][6:],))
        else:
            await store.db.execute("INSERT INTO node_claims(fp, node, at, until) VALUES (?, ?, ?, ?) ON CONFLICT(fp) DO "
                                   "UPDATE SET node = excluded.node, at = excluded.at, until = excluded.until",
                                   (body["fp"], body["node"], body["at"], body["until"]))
        dirty = [("claim", doc["id"][6:])]
    revs = list(dict.fromkeys(doc["revs"] + ([local["rev"]] if local and what == "take-conflict" else [])))[:64]
    await store.db.execute("INSERT INTO node_docs(id, rev, revs, body, deleted, seq) VALUES (?, ?, ?, ?, ?, ?) "
                           "ON CONFLICT(id) DO UPDATE SET rev = excluded.rev, revs = excluded.revs, body = excluded.body, "
                           "deleted = excluded.deleted, seq = excluded.seq",
                           (doc["id"], doc["rev"], json.dumps(revs), canonical(body) if body else None,
                            int(bool(doc["deleted"])), await _next_seq(store)))
    for k, ref in dirty:  # what applying it touched isn't a change of ours
        await store.db.execute("DELETE FROM node_dirty WHERE kind = ? AND ref = ?", (k, str(ref)))
    await store.db.commit()
    return what


async def _keep_version(store, body: Dict[str, Any], label: str) -> None:
    from . import versions as V
    m = await store._one("SELECT id FROM media WHERE content_key = ? ORDER BY id LIMIT 1", (body.get("fp"),))
    if not m:
        return
    rows = [{"idx": s[0], "t0": s[1], "t1": s[2], "speaker": s[3], "language": s[4], "text": s[5], "translation": s[6]}
            for s in body.get("segments") or []]
    await V.snapshot(store, m["id"], label, "sync", rows=rows)


async def _voice_id(store, uid: Optional[str]) -> Optional[int]:
    if not uid:
        return None
    v = await store._one("SELECT id FROM voices WHERE uid = ?", (uid,))
    if v:
        return v["id"]
    cur = await store.db.execute("INSERT INTO voices(name, auto, uid, created, updated) VALUES (?, 1, ?, ?, ?)",
                                 (_placeholder(uid), uid, time.time(), time.time()))
    # a stand-in until the voice's own document comes: never published from here (it would fight the real name)
    await store.db.execute("DELETE FROM node_dirty WHERE kind = 'voice' AND ref = ?", (str(cur.lastrowid),))
    return cur.lastrowid


def _placeholder(uid: str) -> str:
    return f"Voice {uid[:6]}"


def _is_placeholder(doc_id: str, body: Optional[Dict[str, Any]]) -> bool:
    return bool(body) and doc_id.startswith("voice:") and body.get("name") == _placeholder(doc_id[6:])


async def _apply_rec(store, fp: str, body: Optional[Dict[str, Any]], paths: PathMap, peer_id: str):
    m = await store._one("SELECT id, path FROM media WHERE content_key = ? ORDER BY id LIMIT 1", (fp,))
    if body is None:
        if m:
            await store.db.execute("DELETE FROM media WHERE id = ?", (m["id"],))
            return [("recgone", fp), ("rec", m["id"])]
        return [("recgone", fp)]
    origin = body.get("origin") or {}
    if not m:
        from .sends import sent_path
        op = origin.get("path") or ""
        mine = await sent_path(store, fp)  # sent from here to be transcribed there: the recording here
        here = mine or ((paths.here(op) or op) if op else None)  # its path here (mapped), or the same path
        path = here if here and Path(here).is_file() else f"node:{(origin.get('node') or peer_id)[:7]}:{op}"
        dup = await store._one("SELECT id FROM media WHERE path = ?", (path,))
        if dup:
            mid = dup["id"]
            await store.db.execute("UPDATE media SET content_key = ? WHERE id = ?", (fp, mid))
        else:
            p = Path(origin.get("path") or body.get("name") or fp)
            try:
                cur = await store.db.execute(
                    "INSERT INTO media(path, name, ext, dir, size, duration, has_video, dated, content_key, first_seen) "
                    "VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)", (path, body.get("name") or p.name, body.get("ext"),
                                                             str(Path(path).parent) if not path.startswith("node:") else
                                                             str(p.parent), body.get("size"), body.get("duration"),
                                                             body.get("has_video"), body.get("dated"), fp, time.time()))
                mid = cur.lastrowid
            except Exception as e:  # that path is taken after all (it differs only in a way the lookup missed)
                if "UNIQUE" not in str(e):
                    raise
                row = await store._one("SELECT id FROM media WHERE path = ? OR lower(path) = lower(?) LIMIT 1",
                                       (path, path))
                if not row:
                    raise
                mid = row["id"]
                await store.db.execute("UPDATE media SET content_key = ? WHERE id = ?", (fp, mid))
    else:
        mid = m["id"]
    await store.db.execute(
        "UPDATE media SET title = ?, description = ?, notes = ?, date_set = ?, dated = COALESCE(?, dated), chapters = ?, "
        "descriptive = ?, access = ?, remote = ?, duration = COALESCE(?, duration), origin_node = ?, origin_path = ?, "
        "extra_at = NULL WHERE id = ?",
        (body.get("title"), body.get("description"), body.get("notes"), body.get("date_set"), body.get("dated"),
         json.dumps(body["chapters"]) if body.get("chapters") is not None else None,
         json.dumps(body["descriptive"]) if body.get("descriptive") is not None else None, body.get("access"),
         body.get("remote"), body.get("duration"), origin.get("node"), origin.get("path"), mid))
    await store.db.execute("DELETE FROM results WHERE media_id = ?", (mid,))
    if body.get("result"):
        r = body["result"]
        await store.db.execute(
            "INSERT INTO results(media_id, kind, status, language, urdu_share, model, transcript, translation, source, "
            "voice_model, edited, updated) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            (mid, r.get("kind"), r.get("status"), r.get("language"), r.get("urdu_share"), r.get("model"),
             r.get("transcript"), r.get("translation"), r.get("source"), r.get("voice_model"), r.get("edited"),
             r.get("updated")))
    await store.db.execute("DELETE FROM segments WHERE media_id = ?", (mid,))
    await store.db.executemany("INSERT INTO segments(media_id, idx, t0, t1, speaker, language, text, translation) "
                               "VALUES (?, ?, ?, ?, ?, ?, ?, ?)", [(mid, *s) for s in body.get("segments") or []])
    await store.db.execute("DELETE FROM speakers WHERE media_id = ?", (mid,))
    for s in body.get("speakers") or []:
        await store.db.execute("INSERT INTO speakers(media_id, label, seconds, turns, centroid, model, voice_id, grouped) "
                               "VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
                               (mid, s["label"], s.get("seconds"), s.get("turns"), _unb64(s.get("centroid")),
                                s.get("model"), await _voice_id(store, s.get("voice")), s.get("grouped", 1)))
    await store.db.execute("DELETE FROM turns WHERE media_id = ?", (mid,))
    await store.db.executemany("INSERT INTO turns(media_id, label, t0, t1) VALUES (?, ?, ?, ?)",
                               [(mid, *t) for t in body.get("turns") or []])
    await store.db.execute("DELETE FROM notes WHERE media_id = ?", (mid,))
    await store.db.execute("DELETE FROM highlights WHERE media_id = ?", (mid,))
    await store.db.executemany("INSERT INTO notes(media_id, idx, t, text, created, updated) VALUES (?, ?, ?, ?, ?, ?)",
                               [(mid, n[0], n[1], n[2], n[3], n[3]) for n in body.get("line_notes") or []])
    for h in body.get("highlights") or []:
        hid = (await store.db.execute(
            "INSERT INTO highlights(media_id, idx0, off0, idx1, off1, quote, prefix, suffix, color, t0, t1, created, "
            "updated) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)", (mid, *h[:11], h[10]))).lastrowid
        await store.db.executemany(
            "INSERT INTO notes(media_id, idx, t, text, created, updated, highlight_id) VALUES (?, ?, ?, ?, ?, ?, ?)",
            [(mid, h[0], h[8], n[0], n[1], n[1], hid) for n in h[11] or []])
    await store.db.execute("DELETE FROM field_values WHERE media_id = ?", (mid,))
    for name, value in (body.get("fields") or {}).items():
        f = await store._one("SELECT id FROM fields WHERE name = ?", (name,))
        fid = f["id"] if f else (await store.db.execute(
            "INSERT INTO fields(name, label, type, created) VALUES (?, ?, 'text', ?)", (name, name, time.time()))).lastrowid
        await store.db.execute("INSERT INTO field_values(media_id, field_id, value, updated) VALUES (?, ?, ?, ?)",
                               (mid, fid, value, time.time()))
    await store.db.execute("DELETE FROM ai_docs WHERE media_id = ?", (mid,))
    for d in body.get("ai_docs") or []:
        await store.db.execute("INSERT INTO ai_docs(media_id, kind, title, workflow, prompt, model, content, meta, created) "
                               "VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
                               (mid, d.get("kind"), d.get("title"), d.get("workflow"), d.get("prompt"), d.get("model"),
                                d.get("content"), d.get("meta"), d.get("created")))
    await store.db.execute("DELETE FROM line_tags WHERE media_id = ?", (mid,))
    await store.db.executemany("INSERT INTO line_tags(media_id, idx, emotion, events, lang, method) VALUES (?, ?, ?, ?, ?, ?)",
                               [(mid, *t) for t in body.get("line_tags") or []])
    for where, path in body.get("copies") or []:  # copies in the default store another node made
        await store.db.execute("INSERT INTO copies(media_id, store, path, at) VALUES (?, ?, ?, ?) ON CONFLICT(media_id, "
                               "store) DO UPDATE SET path = excluded.path, error = NULL", (mid, where, path, time.time()))
    return [("rec", mid)]


async def _apply_voice(store, uid: str, body: Optional[Dict[str, Any]]):
    v = await store._one("SELECT id FROM voices WHERE uid = ?", (uid,))
    if body is None:
        if v:
            await store.db.execute("DELETE FROM voices WHERE id = ?", (v["id"],))
        return [("voicegone", uid)] + ([("voice", v["id"])] if v else [])
    same_name = await store._one("SELECT id, uid FROM voices WHERE name = ? AND (uid IS NULL OR uid != ?)",
                                 (body["name"], uid))
    if same_name and not v:
        # the same person named on both nodes while apart: one voice, the smaller uid (both nodes choose it)
        keep = min(uid, same_name["uid"] or uid)
        await store.db.execute("UPDATE voices SET uid = ?, centroid = ?, model = ?, auto = ? WHERE id = ?",
                               (keep, _unb64(body.get("centroid")), body.get("model"), body.get("auto", 0),
                                same_name["id"]))
        out = [("voice", same_name["id"])]
        if keep != uid:  # ours stays: it gets published under the kept uid
            out = []
        return out
    if same_name and v:
        await store.db.execute("UPDATE voices SET name = name || ' (' || substr(uid, 1, 4) || ')' WHERE id = ?",
                               (same_name["id"],))
    if v:
        await store.db.execute("UPDATE voices SET name = ?, auto = ?, centroid = ?, model = ?, updated = ? WHERE id = ?",
                               (body["name"], body.get("auto", 0), _unb64(body.get("centroid")), body.get("model"),
                                time.time(), v["id"]))
        return [("voice", v["id"])]
    cur = await store.db.execute("INSERT INTO voices(name, auto, centroid, model, uid, created, updated) "
                                 "VALUES (?, ?, ?, ?, ?, ?, ?)", (body["name"], body.get("auto", 0),
                                                                  _unb64(body.get("centroid")), body.get("model"), uid,
                                                                  time.time(), time.time()))
    return [("voice", cur.lastrowid)]


async def _apply_field(store, body: Optional[Dict[str, Any]], name: str):
    if body is None:
        await store.db.execute("DELETE FROM fields WHERE name = ?", (name,))
        return [("fieldgone", name)]
    opts = json.dumps(body.get("options")) if body.get("options") is not None else None
    await store.db.execute("INSERT INTO fields(name, label, type, options, help, position, created) VALUES (?, ?, ?, ?, ?, ?, ?) "
                           "ON CONFLICT(name) DO UPDATE SET label = excluded.label, type = excluded.type, "
                           "options = excluded.options, help = excluded.help, position = excluded.position",
                           (body["name"], body.get("label"), body.get("ftype") or "text", opts, body.get("help"),
                            body.get("position", 0), time.time()))
    return [("field", body["name"])]


async def _apply_collection(store, uid: str, body: Optional[Dict[str, Any]]):
    c = await store._one("SELECT id FROM collections WHERE uid = ?", (uid,))
    if body is None:
        if c:
            await store.db.execute("DELETE FROM collections WHERE id = ?", (c["id"],))
        return [("collectiongone", uid)]
    rules = json.dumps(body["rules"]) if body.get("rules") is not None else None
    name = body["name"]
    clash = await store._one("SELECT id FROM collections WHERE name = ? AND (uid IS NULL OR uid != ?)", (name, uid))
    if clash and not c:
        c = clash
        await store.db.execute("UPDATE collections SET uid = ? WHERE id = ?", (uid, c["id"]))
    if c:
        await store.db.execute("UPDATE collections SET name = ?, description = ?, rules = ?, updated = ?, revision = -1 "
                               "WHERE id = ?", (name, body.get("description"), rules, time.time(), c["id"]))
        cid = c["id"]
    else:
        cid = (await store.db.execute("INSERT INTO collections(name, description, rules, created, updated, uid) "
                                      "VALUES (?, ?, ?, ?, ?, ?)", (name, body.get("description"), rules, time.time(),
                                                                    time.time(), uid))).lastrowid
    if "voice_policy" in body:
        from . import voicerules as VR
        p = VR.parse(body["voice_policy"])
        ids = []
        for u in body["voice_policy"].get("chosen") or []:
            v = await store._one("SELECT id FROM voices WHERE uid = ?", (u,))
            if v:
                ids.append(v["id"])
        await store.db.execute("UPDATE collections SET voice_policy = ? WHERE id = ?",
                               (json.dumps({**p, "chosen": ids}), cid))
    await store.db.execute("DELETE FROM collection_items WHERE collection_id = ?", (cid,))
    for fp, how in body.get("items") or []:
        m = await store._one("SELECT id FROM media WHERE content_key = ? ORDER BY id LIMIT 1", (fp,))
        if m:
            await store.db.execute("INSERT OR REPLACE INTO collection_items(collection_id, media_id, how, at) "
                                   "VALUES (?, ?, ?, ?)", (cid, m["id"], how, time.time()))
    return [("collection", cid)]


async def _apply_watch(store, uid: str, body: Optional[Dict[str, Any]], paths: PathMap, self_id: str):
    w = await store._one("SELECT id FROM watches WHERE uid = ?", (uid,))
    if body is None:
        if w:
            await store.db.execute("DELETE FROM watches WHERE id = ?", (w["id"],))
        return [("watchgone", uid)]
    path = body["path"]
    note = None
    nodes = (body.get("options") or {}).get("nodes")
    from .storage import is_remote
    if not is_remote(path) or Path(path).is_dir():
        mapped = paths.here(path) or path
        if not Path(mapped).is_dir() and (not nodes or self_id in nodes):
            note = f"not reachable on this node ({path}): map the path in Nodes"
        path = mapped
    enabled = int(body.get("enabled", 1)) if not note and (not nodes or self_id in nodes) else 0
    opts = json.dumps(body.get("options") or {})
    if w:
        await store.db.execute("UPDATE watches SET path = ?, enabled = ?, options = ?, note = ? WHERE id = ?",
                               (path, enabled, opts, note, w["id"]))
        return [("watch", w["id"])]
    clash = await store._one("SELECT id FROM watches WHERE path = ?", (path,))
    if clash:
        await store.db.execute("UPDATE watches SET uid = ?, options = ?, note = ? WHERE id = ?",
                               (uid, opts, note, clash["id"]))
        return [("watch", clash["id"])]
    cur = await store.db.execute("INSERT INTO watches(path, enabled, options, added, note, uid) VALUES (?, ?, ?, ?, ?, ?)",
                                 (path, enabled, opts, time.time(), note, uid))
    return [("watch", cur.lastrowid)]


# --------------------------------------------------------------------------- #
# Claims: who transcribes a file both can see
# --------------------------------------------------------------------------- #
async def claim(store, fp: str, self_id: str, hours: float = 6.0) -> bool:
    """Claim a file for this node; False when another node holds a live claim on it."""
    await ensure(store)
    now = time.time()
    c = await store._one("SELECT node, until FROM node_claims WHERE fp = ?", (fp,))
    if c and c["node"] != self_id and (c["until"] or 0) > now:
        return False
    await store.db.execute("INSERT INTO node_claims(fp, node, at, until) VALUES (?, ?, ?, ?) ON CONFLICT(fp) DO UPDATE "
                           "SET node = excluded.node, at = excluded.at, until = excluded.until",
                           (fp, self_id, now, now + hours * 3600))
    await store.db.commit()
    return True


# --------------------------------------------------------------------------- #
# A sync with one node (over a peer.Session)
# --------------------------------------------------------------------------- #
def handler(store, self_id: str) -> Callable:
    async def handle(msg: Dict[str, Any]) -> Dict[str, Any]:
        t = msg.get("t")
        if t == "changes":
            # (in time for the request; a busy catalogue: what was published already is served)
            await publish(store, self_id, seconds=30)
            return await changes(store, int(msg.get("since") or 0), min(2000, int(msg.get("limit") or 500)))
        if t == "get":
            return {"docs": await docs(store, list(msg.get("ids") or [])[:2000])}
        if t == "hello":
            return {"node": self_id}
        return {"error": f"unknown request {t!r}"}
    return handle


async def _apply_safely(store, d: Dict[str, Any], peer_id: str, paths: PathMap, self_id: str) -> str:
    """One document; one that can't be brought here doesn't stop the rest: it's noted, and tried again with the
    next sync (and logged, with why)."""
    from .store import is_busy
    try:
        what = await apply(store, d, peer_id, paths, self_id)
        await store.db.execute("DELETE FROM node_retry WHERE peer = ? AND id = ?", (peer_id, d["id"]))
        return what
    except Exception as e:
        try:
            await store.db.rollback()
        except Exception:
            pass
        if is_busy(e):  # the catalogue, not this document: stop here, it comes with the next sync
            raise _busy(store, "taking changes") from e
        from .logs import log
        log.warning("sync with %s: couldn't bring %s here: %s: %s", peer_id[:7], d["id"], type(e).__name__, e,
                    exc_info=True)
        await store.db.execute("INSERT INTO node_retry(peer, id, error, at, tries) VALUES (?, ?, ?, ?, 1) "
                               "ON CONFLICT(peer, id) DO UPDATE SET error = excluded.error, at = excluded.at, "
                               "tries = node_retry.tries + 1", (peer_id, d["id"], f"{type(e).__name__}: {e}"[:500],
                                                                time.time()))
        await store.db.commit()
        return "failed"


async def pull(store, session, peer_id: str, self_id: str, paths: PathMap,
               progress: Optional[Callable[[Dict[str, Any]], None]] = None,
               notes: Optional[List[str]] = None) -> Dict[str, int]:
    """Everything the other node changed since last time, brought here (and what failed to come last time).
    When the catalogue here is too busy to write (another writer held it past pytts's wait), it stops: what
    came over stays, the checkpoint stays before what didn't, counts["busy"] says so and `notes` gets why."""
    from .store import is_busy
    counts: Dict[str, int] = {}
    try:
        return await _pull(store, session, peer_id, self_id, paths, progress, counts)
    except Exception as e:
        if not isinstance(e, Busy) and not is_busy(e):
            raise
        await _rollback(store)
        why = e if isinstance(e, Busy) else _busy(store, "taking changes")
        from .logs import log
        log.info("sync with %s: stopped for now, %s (the rest comes with the next sync)", peer_id[:7], why)
        counts["busy"] = counts.get("busy", 0) + 1
        if notes is not None:
            notes.append(str(why))
        return counts


async def _pull(store, session, peer_id: str, self_id: str, paths: PathMap,
                progress: Optional[Callable[[Dict[str, Any]], None]], counts: Dict[str, int]) -> Dict[str, int]:
    await ensure(store)
    row = await store._one("SELECT since FROM node_checkpoints WHERE peer = ?", (peer_id,))
    since = row["since"] if row else 0
    again = [r["id"] for r in await store._all("SELECT id FROM node_retry WHERE peer = ? AND tries < 50 LIMIT 500",
                                               (peer_id,))]
    if again:
        got = (await session.request({"t": "get", "ids": again}, timeout=600))["docs"]
        order0 = {"voice": 0, "field": 1, "rec": 2, "collection": 3, "watch": 4, "claim": 5}
        for d in sorted(got, key=lambda d: order0.get(d["id"].split(":", 1)[0], 9)):
            what = await _apply_safely(store, d, peer_id, paths, self_id)
            counts[what] = counts.get(what, 0) + 1
    while True:
        feed = await session.request({"t": "changes", "since": since, "limit": 500})
        want = []
        for r in feed["rows"]:
            local = await store._one("SELECT rev, revs FROM node_docs WHERE id = ?", (r["id"],))
            if local:
                local = {"rev": local["rev"], "revs": json.loads(local["revs"])}
            if decide(local, r) not in ("same", "keep"):
                want.append(r["id"])
        # voices and fields first: recordings refer to them
        order = {"voice": 0, "field": 1, "rec": 2, "collection": 3, "watch": 4, "claim": 5}
        for i in range(0, len(want), 200):
            got = (await session.request({"t": "get", "ids": want[i:i + 200]}, timeout=600))["docs"]
            for d in sorted(got, key=lambda d: order.get(d["id"].split(":", 1)[0], 9)):
                what = await _apply_safely(store, d, peer_id, paths, self_id)
                counts[what] = counts.get(what, 0) + 1
        since = feed["last"]
        await store.db.execute("INSERT INTO node_checkpoints(peer, since, at) VALUES (?, ?, ?) ON CONFLICT(peer) DO "
                               "UPDATE SET since = excluded.since, at = excluded.at", (peer_id, since, time.time()))
        await store.db.commit()
        if progress:
            progress({"type": "progress", "step": "syncing", "done": since})
        if not feed["more"]:
            break
    return counts
