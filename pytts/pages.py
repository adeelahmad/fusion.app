"""A page of notes on anything - a recording, a collection, a person, a name in the graph - written in BlockSuite (the
editor AFFiNE is made of): blocks, an endless canvas, @ and # links to other things, attachments.

The page itself is a Yjs document; the browser sends its whole state when it changes (pytts keeps it as it comes),
with its words (for search), its title, which view it was left in (page or canvas) and what it links to (for "linked
from" on the other side). Attachments are kept by key (BlockSuite names them by their contents), apart from pages,
so a picture used twice is kept once."""

import base64
import json
import re
import time
import uuid
from typing import Any, Dict, Iterable, List, Optional

from . import fieldsets as FS

KEY = re.compile(r"^[A-Za-z0-9_\-=.]{1,160}$")
MAX_STATE = 32 * 1024 * 1024
MAX_BLOB = 64 * 1024 * 1024


def _target(target: str) -> str:
    scope, _ = FS.parse(target)
    if scope == "link":
        raise ValueError("links don't have pages of notes")
    return target


async def get(store, target: str) -> Dict[str, Any]:
    """The page (its state as base64, or null when it hasn't been written yet: the browser starts it), and the pages
    that link here."""
    _target(target)
    row = await store._one("SELECT * FROM pages WHERE target = ?", (target,))
    if not row:
        doc_id = uuid.uuid4().hex[:16]
        t = time.time()
        await store.db.execute("INSERT OR IGNORE INTO pages(target, doc_id, created, updated) VALUES (?, ?, ?, ?)",
                               (target, doc_id, t, t))
        await store.db.commit()
        row = await store._one("SELECT * FROM pages WHERE target = ?", (target,))
    return {"target": target, "doc_id": row["doc_id"], "mode": row["mode"] or "page", "title": row["title"] or "",
            "state": base64.b64encode(row["state"]).decode() if row["state"] else None, "updated": row["updated"],
            "words": len((row["text"] or "").split()), "linked_from": await linked_from(store, target)}


async def put(store, target: str, state: Optional[str] = None, text: Optional[str] = None,
              title: Optional[str] = None, mode: Optional[str] = None, links: Optional[Iterable[str]] = None) -> Dict[str, Any]:
    """Keep the page as the browser has it now (any of: state, words, title, view, links)."""
    _target(target)
    await get(store, target)  # made if it wasn't
    sets: Dict[str, Any] = {"updated": time.time()}
    if state is not None:
        try:
            raw = base64.b64decode(state, validate=True)
        except ValueError:
            raise ValueError("state: the page's Yjs state, base64") from None
        if len(raw) > MAX_STATE:
            raise ValueError(f"a page can be at most {MAX_STATE // (1024 * 1024)} MB")
        sets["state"] = raw
    if text is not None:
        sets["text"] = str(text)[:2_000_000]
    if title is not None:
        sets["title"] = str(title).strip()[:300]
    if mode is not None:
        if mode not in ("page", "edgeless"):
            raise ValueError("mode: page or edgeless")
        sets["mode"] = mode
    await store.db.execute(f"UPDATE pages SET {', '.join(k + ' = ?' for k in sets)} WHERE target = ?",
                           [*sets.values(), target])
    if links is not None:
        refs = [r for r in dict.fromkeys(str(x) for x in links) if FS.TARGET.match(r) and r != target][:2000]
        await store.db.execute("DELETE FROM page_links WHERE target = ?", (target,))
        await store.db.executemany("INSERT OR IGNORE INTO page_links(target, ref, how) VALUES (?, ?, 'link')",
                                   [(target, r) for r in refs])
    if target.startswith("m") and ("text" in sets or "title" in sets):
        await store.db.execute("UPDATE media SET extra_at = NULL WHERE id = ?", (int(target[1:]),))
    await store.db.commit()
    return {"target": target, "saved": sorted(k for k in sets if k != "updated")}


async def linked_from(store, ref: str) -> List[Dict[str, Any]]:
    """The pages whose notes link to this (with what they're the notes of)."""
    rows = await store._all("SELECT l.target, p.title FROM page_links l LEFT JOIN pages p ON p.target = l.target "
                            "WHERE l.ref = ? ORDER BY l.target LIMIT 200", (ref,))
    names = await FS.resolve(store, [r["target"] for r in rows])
    return [{**(names.get(r["target"]) or {"ref": r["target"], "name": r["target"], "href": None}),
             "page_title": r["title"] or ""} for r in rows]


async def search(store, q: str, limit: int = 8) -> List[Dict[str, Any]]:
    """Pages whose words or title have this, for Cmd-K."""
    like = f"%{q.strip()}%"
    rows = await store._all("SELECT target, title, substr(text, max(1, instr(lower(text), lower(?)) - 40), 120) AS bit "
                            "FROM pages WHERE text LIKE ? OR title LIKE ? ORDER BY updated DESC LIMIT ?",
                            (q.strip(), like, like, limit))
    names = await FS.resolve(store, [r["target"] for r in rows])
    return [{"target": r["target"], "title": r["title"] or "", "bit": re.sub(r"\s+", " ", r["bit"] or "").strip(),
             "of": names.get(r["target"])} for r in rows]


async def text_of(store, target: str) -> str:
    r = await store._one("SELECT title, text FROM pages WHERE target = ?", (target,))
    return " ".join(x for x in (r["title"], r["text"]) if x) if r else ""


# --------------------------------------------------------------------------- attachments
async def put_blob(store, key: str, data: bytes, mime: str = "application/octet-stream") -> str:
    if not KEY.match(key or ""):
        raise ValueError("an attachment's key is letters, digits, - _ = .")
    if len(data) > MAX_BLOB:
        raise ValueError(f"an attachment can be at most {MAX_BLOB // (1024 * 1024)} MB")
    await store.db.execute("INSERT OR REPLACE INTO page_blobs(key, mime, size, data, created) VALUES (?, ?, ?, ?, ?)",
                           (key, (mime or "application/octet-stream")[:120], len(data), data, time.time()))
    await store.db.commit()
    return key


async def get_blob(store, key: str) -> Optional[Dict[str, Any]]:
    if not KEY.match(key or ""):
        raise ValueError("an attachment's key is letters, digits, - _ = .")
    return await store._one("SELECT key, mime, size, data FROM page_blobs WHERE key = ?", (key,))


async def delete_blob(store, key: str) -> None:
    await store.db.execute("DELETE FROM page_blobs WHERE key = ?", (key,))
    await store.db.commit()


async def blob_keys(store) -> List[str]:
    return [r["key"] for r in await store._all("SELECT key FROM page_blobs ORDER BY created")]


def dumps(obj: Any) -> str:
    return json.dumps(obj, ensure_ascii=False)
