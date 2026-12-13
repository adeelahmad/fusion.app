"""Your changes to a recording's tags (title, artist, album, ...), kept in the catalogue: the file itself is never
written. media.tags keeps what the file holds (every container and stream tag, as read when it was catalogued);
media_tag_edits holds a value you set for a tag, or NULL for one you took away."""

import json
import time
from typing import Any, Dict, Iterable, List, Optional

MAX_KEY, MAX_VALUE = 64, 4000
# the tags offered first when adding one (any other name works too)
COMMON = ("title", "artist", "album", "album_artist", "date", "genre", "track", "disc", "composer", "comment",
          "language", "publisher", "copyright", "lyrics")


def original(raw: Any) -> Dict[str, str]:
    """The file's own tags as catalogued: the container's (a stream's tags are listed under codec_type+index.key,
    and kept out here: they repeat the container's or are about the stream)."""
    try:
        tags = json.loads(raw) if isinstance(raw, str) and raw else (raw or {})
    except ValueError:
        return {}
    if not isinstance(tags, dict):
        return {}
    return {str(k): "" if v is None else str(v) for k, v in tags.items() if "." not in str(k)}


async def get(store, media_id: int) -> Dict[str, Any]:
    row = await store._one("SELECT tags FROM media WHERE id = ?", (media_id,))
    if row is None:
        raise KeyError("no such file")
    orig = original(row["tags"])
    edits = {e["key"]: e["value"] for e in await store._all(
        "SELECT key, value FROM media_tag_edits WHERE media_id = ? ORDER BY key", (media_id,))}
    at = (await store.db.execute_fetchall("SELECT MAX(at) FROM media_tag_edits WHERE media_id = ?", (media_id,)))[0][0]
    tags: Dict[str, str] = {}
    for k, v in orig.items():
        if k in edits:
            if edits[k] is not None:
                tags[k] = edits[k]
        else:
            tags[k] = v
    for k, v in edits.items():
        if k not in orig and v is not None:
            tags[k] = v
    return {"id": media_id, "original": orig, "edited": edits, "tags": tags, "changed_at": at,
            "common": list(COMMON)}


def _key(k: Any) -> str:
    k = str(k or "").strip()
    if not k or len(k) > MAX_KEY or "." in k or any(ord(ch) < 32 for ch in k):
        raise ValueError(f"a tag's name is 1 to {MAX_KEY} characters, without dots or line breaks")
    return k


async def edit(store, media_id: int, set_: Optional[Dict[str, Any]] = None, remove: Iterable[Any] = (),
               reset: Any = None) -> Dict[str, Any]:
    """set_: {tag: value} (a value set here, the file's own left as it is); remove: tags taken away (here only);
    reset: true (every change undone) or [tags] (those back to the file's own)."""
    await get(store, media_id)
    now = time.time()
    rows: List[tuple] = []
    for k, v in (set_ or {}).items():
        v = "" if v is None else str(v)
        if len(v) > MAX_VALUE:
            raise ValueError(f"a tag's value is at most {MAX_VALUE} characters")
        rows.append((media_id, _key(k), v, now))
    for k in remove or ():
        rows.append((media_id, _key(k), None, now))
    if reset is True:
        await store.db.execute("DELETE FROM media_tag_edits WHERE media_id = ?", (media_id,))
    elif reset:
        keys = [_key(k) for k in reset]
        await store.db.execute(f"DELETE FROM media_tag_edits WHERE media_id = ? AND key IN "
                               f"({', '.join('?' * len(keys))})", [media_id, *keys])
    if rows:
        await store.db.executemany(
            "INSERT INTO media_tag_edits(media_id, key, value, at) VALUES (?, ?, ?, ?) ON CONFLICT(media_id, key) "
            "DO UPDATE SET value = excluded.value, at = excluded.at", rows)
    await store.db.commit()
    return await get(store, media_id)
