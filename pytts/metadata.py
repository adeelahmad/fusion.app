"""Your metadata on recordings: a title, date, language, description and notes you set; fields you add (any
type, any value); notes on lines or moments. All of it - with AI notes, earlier versions and the wording edits
replaced - goes into a second full-text index (extra_fts), so search finds it next to the transcript and the
translation lines (segments_fts)."""

import datetime as _dt
import json
import re
import time
from typing import Any, Dict, Iterable, List, Optional, Sequence, Tuple

TYPES = ("text", "longtext", "number", "date", "boolean", "url", "choice", "multichoice", "tags", "ref", "person",
         "json")
TYPE_LABELS = {"text": "Text", "longtext": "Long text", "number": "Number", "date": "Date", "boolean": "Yes / no",
               "url": "Web link", "choice": "One of a list", "multichoice": "Several of a list", "tags": "Tags",
               "ref": "Links to recordings, people, names or collections", "person": "Person", "json": "JSON"}
# what a ref field can point at: m12 a recording, c3 a collection, v5 a person (a voice), e7 a name in the graph
REF = re.compile(r"^[mcve][1-9][0-9]*$")
REF_KINDS = {"recording": "m", "collection": "c", "person": "v", "entity": "e"}
NAME = re.compile(r"^[A-Za-z][A-Za-z0-9_\-]{0,63}$")
EDITABLE = ("title", "description", "notes", "date", "language")


def slug(label: str) -> str:
    s = re.sub(r"[^A-Za-z0-9]+", "_", label.strip()).strip("_").lower()
    if not s or not s[0].isalpha():
        s = "f_" + s
    return s[:64]


def _bool(v: Any) -> bool:
    if isinstance(v, bool):
        return v
    s = str(v).strip().lower()
    if s in ("1", "true", "yes", "y", "on", "haan", "ji"):
        return True
    if s in ("0", "false", "no", "n", "off", "nahi", ""):
        return False
    raise ValueError(f"yes or no, not {v!r}")


def clean(ftype: str, value: Any, options: Optional[Dict[str, Any]] = None) -> Optional[str]:
    """A value for a field of this type, as stored (JSON); None removes it."""
    if value is None or (isinstance(value, str) and not value.strip() and ftype != "boolean") or value == []:
        return None
    if ftype in ("text", "longtext", "person"):
        out: Any = str(value).strip()
    elif ftype == "url":
        out = str(value).strip()
        if not re.match(r"^[a-z][a-z0-9+.\-]*:", out, re.I):
            out = "https://" + out
    elif ftype == "number":
        try:
            n = float(str(value).replace(",", "").strip())
        except ValueError:
            raise ValueError(f"a number, not {value!r}") from None
        out = int(n) if n.is_integer() else n
    elif ftype == "date":
        s = str(value).strip()
        try:
            out = (_dt.date.fromisoformat(s[:10]).isoformat() if len(s) <= 10 else
                   _dt.datetime.fromisoformat(s.replace("Z", "+00:00")).isoformat())
        except ValueError:
            raise ValueError(f"a date like 2024-03-02, not {value!r}") from None
    elif ftype == "boolean":
        out = _bool(value)
    elif ftype == "choice":
        out = str(value).strip()
        choices = (options or {}).get("choices") or []
        if choices and out not in choices:
            raise ValueError(f"one of {', '.join(choices)}")
    elif ftype == "tags":
        items = value if isinstance(value, list) else str(value).split(",")
        out = list(dict.fromkeys(str(t).strip() for t in items if str(t).strip()))
        if not out:
            return None
    elif ftype == "multichoice":
        items = value if isinstance(value, list) else str(value).split(",")
        out = list(dict.fromkeys(str(t).strip() for t in items if str(t).strip()))
        choices = (options or {}).get("choices") or []
        wrong = [x for x in out if choices and x not in choices]
        if wrong:
            raise ValueError(f"{', '.join(wrong)}: not in the list ({', '.join(choices)})")
        if not out:
            return None
    elif ftype == "ref":
        items = value if isinstance(value, list) else str(value).replace(";", ",").split(",")
        out = list(dict.fromkeys(str(t).strip() for t in items if str(t).strip()))
        kinds = (options or {}).get("kinds") or list(REF_KINDS)
        allowed = {REF_KINDS[k] for k in kinds if k in REF_KINDS}
        bad = [x for x in out if not REF.match(x) or x[0] not in allowed]
        if bad:
            raise ValueError(f"{', '.join(bad)}: links are like m12 (a recording), c3 (a collection), v5 (a person) or "
                             f"e7 (a name in the graph), of the kinds this field takes ({', '.join(kinds)})")
        if not (options or {}).get("multiple", True):
            out = out[:1]
        if not out:
            return None
    elif ftype == "json":
        if isinstance(value, str):
            try:
                out = json.loads(value)
            except ValueError:
                raise ValueError("not valid JSON") from None
        else:
            out = value
    else:
        raise ValueError(f"unknown field type {ftype!r}: {', '.join(TYPES)}")
    return json.dumps(out, ensure_ascii=False)


def guess_type(value: Any) -> str:
    if isinstance(value, bool):
        return "boolean"
    if isinstance(value, (int, float)):
        return "number"
    if isinstance(value, list):
        return "tags"
    if isinstance(value, dict):
        return "json"
    s = str(value).strip()
    if re.fullmatch(r"\d{4}-\d{2}-\d{2}", s):
        return "date"
    if re.match(r"^https?://", s):
        return "url"
    if re.fullmatch(r"-?\d+(\.\d+)?", s):
        return "number"
    return "longtext" if len(s) > 120 or "\n" in s else "text"


def shown(ftype: str, stored: Optional[str]) -> str:
    """A stored value as words (for search and the IIIF manifest)."""
    if stored is None:
        return ""
    try:
        v = json.loads(stored)
    except ValueError:
        return str(stored)
    if isinstance(v, bool):
        return "yes" if v else "no"
    if isinstance(v, list):
        return ", ".join(str(x) for x in v)
    if isinstance(v, dict):
        return json.dumps(v, ensure_ascii=False)
    return str(v)


# --------------------------------------------------------------------------- fields
async def fields(store, collection: Optional[int] = None) -> List[Dict[str, Any]]:
    """Recordings' fields: every one (each with the collection it comes from, if one gives it to its members), or
    only those a collection gives (collection=id)."""
    where, args = ("WHERE f.collection_id = ?", (collection,)) if collection else ("", ())
    rows = await store._all("SELECT f.*, c.name AS collection, (SELECT COUNT(*) FROM field_values v WHERE "
                            "v.field_id = f.id) AS used FROM fields f LEFT JOIN collections c ON c.id = f.collection_id "
                            f"{where} ORDER BY f.collection_id IS NOT NULL, f.position, f.id", args)
    for r in rows:
        r["options"] = json.loads(r["options"]) if r.get("options") else {}
    return rows


async def field_by_name(store, name: str) -> Optional[Dict[str, Any]]:
    r = await store._one("SELECT * FROM fields WHERE name = ? COLLATE NOCASE", (name,))
    if r:
        r["options"] = json.loads(r["options"]) if r.get("options") else {}
    return r


def _with_default(ftype: str, options: Optional[Dict[str, Any]]) -> Dict[str, Any]:
    """Options with a default value (what members show until they're given their own) stored as the type wants."""
    opts = dict(options or {})
    if opts.get("default") in (None, "", []):
        opts.pop("default", None)
    else:
        stored = clean(ftype, opts["default"], opts)
        opts["default"] = json.loads(stored) if stored else None
    return opts


async def add_field(store, label: str, ftype: str = "text", options: Optional[Dict[str, Any]] = None,
                    help_: str = "", name: str = "", collection_id: Optional[int] = None) -> Dict[str, Any]:
    label = (label or name or "").strip()
    if not label:
        raise ValueError("a field needs a name")
    if ftype not in TYPES:
        raise ValueError(f"type: {', '.join(TYPES)}")
    name = (name or slug(label)).strip()
    if not NAME.match(name):
        raise ValueError("a field's short name is letters, digits, _ or -, starting with a letter")
    if name.lower() in ("title", "description", "notes", "date", "language", "anything"):
        raise ValueError(f"{name} is built in already")
    same = await field_by_name(store, name)
    if same:
        where = await store._one("SELECT name FROM collections WHERE id = ?", (same["collection_id"],)) \
            if same.get("collection_id") else None
        raise ValueError(f"there's a field called {name} already" + (f" (the collection {where['name']} gives it)"
                                                                       if where else ""))
    if collection_id is not None and not await store._one("SELECT 1 FROM collections WHERE id = ?", (collection_id,)):
        raise LookupError("no such collection")
    top = await store._one("SELECT COALESCE(MAX(position), 0) + 1 AS n FROM fields")
    await store.db.execute("INSERT INTO fields(name, label, type, options, help, position, created, collection_id) VALUES "
                           "(?, ?, ?, ?, ?, ?, ?, ?)", (name, label, ftype, json.dumps(_with_default(ftype, options)),
                                                        help_ or "", top["n"], time.time(), collection_id))
    await store.db.commit()
    return await field_by_name(store, name)


async def update_field(store, field_id: int, **kw: Any) -> Dict[str, Any]:
    cur = await store._one("SELECT * FROM fields WHERE id = ?", (field_id,))
    if not cur:
        raise LookupError("no such field")
    sets: Dict[str, Any] = {}
    if "label" in kw and str(kw["label"]).strip():
        sets["label"] = str(kw["label"]).strip()
    if "help" in kw:
        sets["help"] = str(kw["help"] or "")
    if "options" in kw:
        sets["options"] = json.dumps(_with_default(kw.get("type") or cur["type"], kw["options"]))
    if "position" in kw:
        sets["position"] = int(kw["position"])
    if "type" in kw and kw["type"] != cur["type"]:
        if kw["type"] not in TYPES:
            raise ValueError(f"type: {', '.join(TYPES)}")
        # keep the values that make sense in the new type
        opts = kw.get("options") or (json.loads(cur["options"]) if cur.get("options") else {})
        for r in await store._all("SELECT media_id, value FROM field_values WHERE field_id = ?", (field_id,)):
            try:
                v = clean(kw["type"], json.loads(r["value"]) if r["value"] else None, opts)
            except (ValueError, TypeError):
                v = clean(kw["type"], shown(cur["type"], r["value"]), opts) if kw["type"] in ("text", "longtext") else None
            if v is None:
                await store.db.execute("DELETE FROM field_values WHERE media_id = ? AND field_id = ?",
                                       (r["media_id"], field_id))
            else:
                await store.db.execute("UPDATE field_values SET value = ? WHERE media_id = ? AND field_id = ?",
                                       (v, r["media_id"], field_id))
        sets["type"] = kw["type"]
    if sets:
        await store.db.execute(f"UPDATE fields SET {', '.join(k + ' = ?' for k in sets)} WHERE id = ?",
                               [*sets.values(), field_id])
        await store.db.execute("UPDATE media SET extra_at = NULL WHERE id IN (SELECT media_id FROM field_values "
                               "WHERE field_id = ?)", (field_id,))
        await store.db.commit()
    return (await store._one("SELECT * FROM fields WHERE id = ?", (field_id,)))


async def delete_field(store, field_id: int) -> int:
    n = (await store._one("SELECT COUNT(*) AS n FROM field_values WHERE field_id = ?", (field_id,)))["n"]
    await store.db.execute("UPDATE media SET extra_at = NULL WHERE id IN (SELECT media_id FROM field_values "
                           "WHERE field_id = ?)", (field_id,))
    await store.db.execute("DELETE FROM field_values WHERE field_id = ?", (field_id,))
    await store.db.execute("DELETE FROM fields WHERE id = ?", (field_id,))
    await store.db.commit()
    return n


# --------------------------------------------------------------------------- values
async def values(store, media_id: int) -> List[Dict[str, Any]]:
    """Every field this recording has (set or not) with its value: the ones every recording has, and the ones its
    collections give their members (with the collection; a value it hasn't got of its own is the collection's
    default, marked inherited). Links (ref fields) come with what they point at."""
    from . import collect as K
    mine = [c["id"] for c in await K.of_media(store, media_id) if c["member"]]
    rows = await store._all(
        "SELECT f.id, f.name, f.label, f.type, f.options, f.help, f.collection_id, c.name AS collection, v.value, "
        "v.updated FROM fields f LEFT JOIN collections c ON c.id = f.collection_id LEFT JOIN field_values v ON "
        "v.field_id = f.id AND v.media_id = ? WHERE f.collection_id IS NULL OR f.collection_id IN "
        "(SELECT value FROM json_each(?)) ORDER BY f.collection_id IS NOT NULL, f.position, f.id",
        (media_id, json.dumps(mine)))
    for r in rows:
        r["options"] = json.loads(r["options"]) if r.get("options") else {}
        r["value"] = json.loads(r["value"]) if r.get("value") else None
        r["inherited"] = False
        if r["value"] is None and r["options"].get("default") not in (None, "", []):
            r["value"] = r["options"]["default"]
            r["inherited"] = True
    await with_refs(store, rows)
    return rows


async def with_refs(store, rows: List[Dict[str, Any]]) -> List[Dict[str, Any]]:
    """Each ref field's value with what it points at: [{ref, kind, name, href}] in "refs"."""
    from . import fieldsets as FS
    want = [x for r in rows if r.get("type") == "ref" and isinstance(r.get("value"), list) for x in r["value"]]
    names = await FS.resolve(store, want) if want else {}
    for r in rows:
        if r.get("type") == "ref" and isinstance(r.get("value"), list):
            r["refs"] = [names.get(x) or {"ref": x, "kind": "", "name": x, "href": None} for x in r["value"]]
    return rows


async def set_values(store, media_ids: Sequence[int], changes: Dict[str, Any], create: bool = True,
                     types: Optional[Dict[str, str]] = None) -> Dict[str, Any]:
    """{field name or label: value} on every recording given (None removes). Unknown fields are made when
    create is on, with the type given in types or guessed from the value."""
    if not media_ids:
        raise ValueError("no recordings")
    now = time.time()
    done: Dict[str, int] = {}
    for key, value in changes.items():
        f = await field_by_name(store, key) or await field_by_name(store, slug(key))
        if f is None:
            if not create:
                raise LookupError(f"no field {key}")
            f = await add_field(store, key, (types or {}).get(key) or guess_type(value))
        stored = clean(f["type"], value, f["options"])
        for mid in media_ids:
            if stored is None:
                await store.db.execute("DELETE FROM field_values WHERE media_id = ? AND field_id = ?", (mid, f["id"]))
            else:
                await store.db.execute("INSERT INTO field_values(media_id, field_id, value, updated) VALUES (?, ?, ?, ?) "
                                       "ON CONFLICT(media_id, field_id) DO UPDATE SET value = excluded.value, "
                                       "updated = excluded.updated", (mid, f["id"], stored, now))
        done[f["name"]] = len(media_ids)
    await store.db.execute(f"UPDATE media SET extra_at = NULL WHERE id IN ({', '.join('?' * len(media_ids))})",
                           list(media_ids))
    await store.db.commit()
    return {"fields": done, "recordings": len(media_ids)}


async def edit_media(store, media_ids: Sequence[int], changes: Dict[str, Any]) -> Dict[str, Any]:
    """The built-in metadata: title, description, notes, date (YYYY-MM-DD[ HH:MM]; empty = the file's own
    again) and language (of the transcript)."""
    unknown = [k for k in changes if k not in EDITABLE]
    if unknown:
        raise ValueError(f"can't change {', '.join(unknown)} here (title, description, notes, date, language; "
                         f"anything else is a field)")
    ids = list(media_ids)
    if not ids:
        raise ValueError("no recordings")
    marks = ", ".join("?" * len(ids))
    for key in ("title", "description", "notes"):
        if key in changes:
            v = changes[key]
            v = str(v).strip() if v is not None else None
            await store.db.execute(f"UPDATE media SET {key} = ? WHERE id IN ({marks})", [v or None, *ids])
    if "date" in changes:
        v = str(changes["date"] or "").strip()
        if v:
            try:
                d = _dt.datetime.fromisoformat(v.replace("Z", "+00:00")) if len(v) > 10 else \
                    _dt.datetime.combine(_dt.date.fromisoformat(v), _dt.time(12))
            except ValueError:
                raise ValueError(f"a date like 2024-03-02 or 2024-03-02 19:30, not {v!r}") from None
            epoch = d.timestamp()
            await store.db.execute(f"UPDATE media SET date_set = ?, dated = ? WHERE id IN ({marks})", [epoch, epoch, *ids])
        else:  # back to the file's own date
            from .store import media_date
            await store.db.execute(f"UPDATE media SET date_set = NULL WHERE id IN ({marks})", ids)
            for r in await store._all(f"SELECT id, created, birthtime, mtime_ns FROM media WHERE id IN ({marks})", ids):
                await store.db.execute("UPDATE media SET dated = ? WHERE id = ?",
                                       (media_date(r["created"], r["birthtime"], r["mtime_ns"]), r["id"]))
    if "language" in changes:
        v = str(changes["language"] or "").strip().lower() or None
        await store.db.execute(f"UPDATE results SET language = ? WHERE media_id IN ({marks})", [v, *ids])
    await store.db.execute(f"UPDATE media SET extra_at = NULL WHERE id IN ({marks})", ids)
    await store.db.commit()
    return {"changed": sorted(changes), "recordings": len(ids)}


# --------------------------------------------------------------------------- notes
async def notes(store, media_id: int) -> List[Dict[str, Any]]:
    """A recording's notes: on it, on a line (idx), or on a highlight (highlight_id, with its quote and colour)."""
    return await store._all("SELECT n.*, s.text AS line, h.quote AS quote, h.color AS color FROM notes n "
                            "LEFT JOIN segments s ON s.media_id = n.media_id AND s.idx = n.idx "
                            "LEFT JOIN highlights h ON h.id = n.highlight_id "
                            "WHERE n.media_id = ? ORDER BY COALESCE(n.t, -1), n.id", (media_id,))


async def add_note(store, media_id: int, text: str, idx: Optional[int] = None, t: Optional[float] = None,
                   highlight_id: Optional[int] = None) -> int:
    """A note on the recording, on a line (idx), or on a highlight (a comment on it: its place is the highlight's)."""
    text = (text or "").strip()
    if not text:
        raise ValueError("an empty note")
    if not await store._one("SELECT id FROM media WHERE id = ?", (media_id,)):
        raise LookupError("no such recording")
    if highlight_id is not None:
        h = await store._one("SELECT idx0, t0 FROM highlights WHERE id = ? AND media_id = ?", (highlight_id, media_id))
        if not h:
            raise LookupError("no such highlight")
        idx, t = h["idx0"], h["t0"]
    if idx is not None and t is None:
        row = await store._one("SELECT t0 FROM segments WHERE media_id = ? AND idx = ?", (media_id, idx))
        t = row["t0"] if row else None
    now = time.time()
    cur = await store.db.execute("INSERT INTO notes(media_id, idx, t, text, created, updated, highlight_id) "
                                 "VALUES (?, ?, ?, ?, ?, ?, ?)", (media_id, idx, t, text, now, now, highlight_id))
    await store.db.execute("UPDATE media SET extra_at = NULL WHERE id = ?", (media_id,))
    await store.db.commit()
    return cur.lastrowid


async def edit_note(store, note_id: int, text: str) -> None:
    text = (text or "").strip()
    if not text:
        raise ValueError("an empty note (delete it instead)")
    row = await store._one("SELECT media_id FROM notes WHERE id = ?", (note_id,))
    if not row:
        raise LookupError("no such note")
    await store.db.execute("UPDATE notes SET text = ?, updated = ? WHERE id = ?", (text, time.time(), note_id))
    await store.db.execute("UPDATE media SET extra_at = NULL WHERE id = ?", (row["media_id"],))
    await store.db.commit()


async def delete_note(store, note_id: int) -> None:
    row = await store._one("SELECT media_id FROM notes WHERE id = ?", (note_id,))
    if not row:
        raise LookupError("no such note")
    await store.db.execute("DELETE FROM notes WHERE id = ?", (note_id,))
    await store.db.execute("UPDATE media SET extra_at = NULL WHERE id = ?", (row["media_id"],))
    await store.db.commit()


# --------------------------------------------------------------------------- highlights
COLORS = ("yellow", "green", "blue", "pink", "purple")
AROUND = 32  # characters kept before and after a highlight, to tell it apart and find it again after an edit


def _at(seg: Dict[str, Any], off: int) -> Optional[float]:
    """The time of a character in a line: its share of the line's time (lines have no per-word times here)."""
    t0, t1 = seg.get("t0"), seg.get("t1")
    if t0 is None:
        return None
    if t1 is None or t1 <= t0:
        return float(t0)
    return round(float(t0) + (float(t1) - float(t0)) * off / max(1, len(seg["text"])), 3)


def _span(lines: Dict[int, Dict[str, Any]], idx0: int, off0: int, idx1: int, off1: int) -> List[str]:
    """The highlighted text of each line it covers."""
    out = []
    for idx in sorted(i for i in lines if idx0 <= i <= idx1):
        text = lines[idx]["text"]
        out.append(text[off0 if idx == idx0 else 0:off1 if idx == idx1 else len(text)])
    return out


def anchor(h: Dict[str, Any], lines: Dict[int, Dict[str, Any]]) -> Dict[str, Any]:
    """A highlight on the lines as they are now: where it was if its text is still there; moved within its line(s)
    when an edit shifted it (the occurrence nearest where it was, its surroundings to tell like ones apart);
    stale when its text is gone (the lines were edited or transcribed again)."""
    h = dict(h, stale=False)
    first, last = lines.get(h["idx0"]), lines.get(h["idx1"])
    if first is None or last is None:
        return dict(h, stale=True)
    parts = h["quote"].split("\n")
    if _span(lines, h["idx0"], h["off0"], h["idx1"], h["off1"]) == parts:
        return h
    if h["idx0"] == h["idx1"]:
        text, q = first["text"], h["quote"]
        found = [i for i in range(len(text)) if text.startswith(q, i)] if q else []
        if found:
            def score(i: int) -> Tuple[int, int]:
                fits = (text[max(0, i - len(h.get("prefix") or "")):i] == (h.get("prefix") or "")) + \
                       (text[i + len(q):i + len(q) + len(h.get("suffix") or "")] == (h.get("suffix") or ""))
                return (-fits, abs(i - h["off0"]))
            i = min(found, key=score)
            return dict(h, off0=i, off1=i + len(q))
    elif len(parts) >= 2 and first["text"].endswith(parts[0]) and last["text"].startswith(parts[-1]):
        return dict(h, off0=len(first["text"]) - len(parts[0]), off1=len(parts[-1]))  # whole middle lines between
    return dict(h, stale=True)


async def _lines(store, media_id: int, idx0: int, idx1: int) -> Dict[int, Dict[str, Any]]:
    rows = await store._all("SELECT idx, t0, t1, text FROM segments WHERE media_id = ? AND idx BETWEEN ? AND ? "
                            "ORDER BY idx", (media_id, idx0, idx1))
    return {r["idx"]: r for r in rows}


async def highlights(store, media_id: int) -> List[Dict[str, Any]]:
    """A recording's highlights, each where it is in the lines now (anchor) with its comments (notes)."""
    rows = await store._all("SELECT * FROM highlights WHERE media_id = ? ORDER BY idx0, off0, id", (media_id,))
    if not rows:
        return []
    lines = await _lines(store, media_id, min(r["idx0"] for r in rows), max(r["idx1"] for r in rows))
    comments: Dict[int, List[Dict[str, Any]]] = {}
    for n in await store._all("SELECT id, highlight_id, text, created, updated FROM notes WHERE media_id = ? AND "
                              "highlight_id IS NOT NULL ORDER BY created, id", (media_id,)):
        comments.setdefault(n["highlight_id"], []).append({k: n[k] for k in ("id", "text", "created", "updated")})
    out = []
    for r in rows:
        h = anchor(r, lines)
        if not h["stale"]:  # its time where it is now
            h["t0"], h["t1"] = _at(lines[h["idx0"]], h["off0"]), _at(lines[h["idx1"]], h["off1"])
        out.append(dict(h, notes=comments.get(r["id"], [])))
    return out


async def add_highlight(store, media_id: int, idx0: int, off0: int, idx1: int, off1: int, color: str = "yellow",
                        note: Optional[str] = None) -> int:
    """A highlight from character off0 of line idx0 to character off1 (not included) of line idx1, with a first
    comment (note) when one is given."""
    color = color or "yellow"
    if color not in COLORS:
        raise ValueError(f"a highlight is {', '.join(COLORS)}")
    if (idx1, off1) <= (idx0, off0):
        raise ValueError("a highlight ends after it starts")
    lines = await _lines(store, media_id, idx0, idx1)
    if idx0 not in lines or idx1 not in lines:
        if not await store._one("SELECT id FROM media WHERE id = ?", (media_id,)):
            raise LookupError("no such recording")
        raise ValueError("those lines aren't in the transcript")
    off0 = max(0, min(int(off0), len(lines[idx0]["text"])))
    off1 = max(0, min(int(off1), len(lines[idx1]["text"])))
    parts = _span(lines, idx0, off0, idx1, off1)
    quote = "\n".join(parts)
    if not quote.strip():
        raise ValueError("nothing to highlight there")
    prefix = lines[idx0]["text"][max(0, off0 - AROUND):off0]
    suffix = lines[idx1]["text"][off1:off1 + AROUND]
    now = time.time()
    cur = await store.db.execute(
        "INSERT INTO highlights(media_id, idx0, off0, idx1, off1, quote, prefix, suffix, color, t0, t1, created, updated) "
        "VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        (media_id, idx0, off0, idx1, off1, quote, prefix, suffix, color, _at(lines[idx0], off0),
         _at(lines[idx1], off1), now, now))
    hid = cur.lastrowid
    await store.db.commit()
    if note and note.strip():
        await add_note(store, media_id, note, highlight_id=hid)
    return hid


async def set_highlight(store, highlight_id: int, color: str) -> int:
    """A highlight's colour; returns its recording."""
    if color not in COLORS:
        raise ValueError(f"a highlight is {', '.join(COLORS)}")
    row = await store._one("SELECT media_id FROM highlights WHERE id = ?", (highlight_id,))
    if not row:
        raise LookupError("no such highlight")
    await store.db.execute("UPDATE highlights SET color = ?, updated = ? WHERE id = ?", (color, time.time(), highlight_id))
    await store.db.commit()
    return row["media_id"]


async def delete_highlight(store, highlight_id: int) -> int:
    """A highlight gone, with its comments; returns its recording."""
    row = await store._one("SELECT media_id FROM highlights WHERE id = ?", (highlight_id,))
    if not row:
        raise LookupError("no such highlight")
    await store.db.execute("DELETE FROM notes WHERE highlight_id = ?", (highlight_id,))
    await store.db.execute("DELETE FROM highlights WHERE id = ?", (highlight_id,))
    await store.db.execute("UPDATE media SET extra_at = NULL WHERE id = ?", (row["media_id"],))
    await store.db.commit()
    return row["media_id"]


# --------------------------------------------------------------------------- the second search index
def _stamp(t: Optional[float]) -> str:
    if t is None:
        return ""
    s = int(t)
    return f"{s // 3600:02d}:{s % 3600 // 60:02d}:{s % 60:02d}"


async def _docs_for(store, mid: int) -> List[tuple]:
    """(kind, ref, label, text) rows for one recording."""
    from .versions import _unpack
    m = await store._one("SELECT * FROM media WHERE id = ?", (mid,))
    if not m:
        return []
    out: List[tuple] = []
    tags = ""
    for col in ("tags", "archive"):
        if m.get(col):
            try:
                tags += " " + " ".join(str(v) for v in json.loads(m[col]).values() if isinstance(v, (str, int, float)))
            except (ValueError, AttributeError):
                pass
    voices = " ".join(r["name"] for r in await store._all(
        "SELECT DISTINCT v.name FROM speakers sp JOIN voices v ON v.id = sp.voice_id WHERE sp.media_id = ?", (mid,)))
    out.append(("meta", "", "Name and details", " ".join(filter(None, [
        m["name"].rsplit(".", 1)[0].replace("_", " "), m.get("title"), m.get("description"), m.get("dir"), tags, voices]))))
    if m.get("notes"):
        out.append(("notes", "", "Notes", m["notes"]))
    if m.get("chapters"):
        try:
            out.append(("chapters", "", "Chapters", " ".join(c.get("title", "") + " " + c.get("text", "")
                                                             for c in json.loads(m["chapters"]))))
        except (ValueError, AttributeError):
            pass
    if m.get("descriptive"):
        from .detail import description_text
        try:
            text = description_text(json.loads(m["descriptive"]))
        except (ValueError, AttributeError):
            text = ""
        if text:
            out.append(("description", "", "Archival description", text))
    for n in await store._all("SELECT id, t, text FROM notes WHERE media_id = ?", (mid,)):
        out.append(("note", str(n["id"]), f"Note{' at ' + _stamp(n['t']) if n['t'] is not None else ''}", n["text"]))
    for f in await store._all("SELECT f.name, f.label, f.type, v.value FROM field_values v JOIN fields f ON "
                              "f.id = v.field_id WHERE v.media_id = ?", (mid,)):
        text = shown(f["type"], f["value"])
        if f["type"] == "ref":
            from . import fieldsets as FS
            try:
                refs = json.loads(f["value"]) or []
            except ValueError:
                refs = []
            names = await FS.resolve(store, refs)
            text = ", ".join(names[r]["name"] if r in names else r for r in refs)
        out.append(("field", f["name"], f["label"] or f["name"], text))
    page = await store._one("SELECT title, text FROM pages WHERE target = ?", (f"m{mid}",))
    if page and (page["text"] or page["title"]):
        out.append(("page", "", "Notes page", " ".join(x for x in (page["title"], page["text"]) if x)))
    for d in await store._all("SELECT id, title, content FROM ai_docs WHERE media_id = ?", (mid,)):
        out.append(("ai", str(d["id"]), d["title"] or "AI notes", d["content"] or ""))
    now = {r["text"] for r in await store._all("SELECT text FROM segments WHERE media_id = ?", (mid,))}
    for v in await store._all("SELECT id, label, data FROM versions WHERE media_id = ? ORDER BY at", (mid,)):
        try:
            lines = [r.get("text") or "" for r in _unpack(v["data"])]
        except Exception:
            continue
        gone = [l for l in dict.fromkeys(lines) if l and l not in now]
        if gone:
            out.append(("version", str(v["id"]), v["label"] or "An earlier version", "\n".join(gone)))
    old = [r["old"] for r in await store._all("SELECT DISTINCT old FROM edits WHERE media_id = ? AND field = 'text' "
                                              "AND old IS NOT NULL", (mid,))]
    gone = [o for o in old if o and o not in now]
    if gone:
        out.append(("version", "edits", "Earlier wording", "\n".join(gone)))
    return [r for r in out if r[3] and r[3].strip()]


async def index(store, media_ids: Iterable[int]) -> int:
    if not getattr(store, "fts", True):
        return 0
    n = 0
    now = time.time()
    for mid in media_ids:
        await store.db.execute("DELETE FROM extra_fts WHERE media_id = ?", (mid,))
        rows = await _docs_for(store, mid)
        await store.db.executemany("INSERT INTO extra_fts(text, kind, ref, label, media_id) VALUES (?, ?, ?, ?, ?)",
                                   [(t, k, r, l, mid) for k, r, l, t in rows])
        await store.db.execute("UPDATE media SET extra_at = ? WHERE id = ?", (now, mid))
        n += 1
        if n % 50 == 0:
            await store.db.commit()  # short transactions: others write in between
    await store.db.commit()
    return n


async def refresh(store, limit: int = 5000) -> int:
    """Index what changed since it was last indexed (only looks when the catalogue's revision moved)."""
    if not getattr(store, "fts", True):
        return 0
    rev = await store._one("SELECT value FROM meta WHERE key = 'revision'")
    seen = await store._one("SELECT value FROM meta WHERE key = 'extra_rev'")
    if rev and seen and rev["value"] == seen["value"]:
        return 0
    rows = await store._all(
        "SELECT m.id FROM media m LEFT JOIN results r ON r.media_id = m.id WHERE m.extra_at IS NULL OR m.extra_at < "
        "MAX(COALESCE(m.updated, 0), COALESCE(r.updated, 0), COALESCE(r.names_at, 0), COALESCE(r.edited, 0), "
        "COALESCE((SELECT MAX(updated) FROM notes n WHERE n.media_id = m.id), 0), "
        "COALESCE((SELECT MAX(updated) FROM field_values v WHERE v.media_id = m.id), 0), "
        "COALESCE((SELECT MAX(created) FROM ai_docs d WHERE d.media_id = m.id), 0), "
        "COALESCE((SELECT MAX(at) FROM versions x WHERE x.media_id = m.id), 0)) LIMIT ?", (limit,))
    n = await index(store, [r["id"] for r in rows])
    if len(rows) < limit and rev:
        await store.db.execute("INSERT INTO meta(key, value) VALUES ('extra_rev', ?) ON CONFLICT(key) DO UPDATE SET "
                               "value = excluded.value", (rev["value"],))
        await store.db.commit()
    return n


async def elsewhere(store, media_ids: Sequence[int], fts_q: str, per: int = 3) -> Dict[int, List[Dict[str, Any]]]:
    """Where else (besides transcript lines) each recording matches: notes, fields, AI notes, versions..."""
    if not media_ids or not getattr(store, "fts", True):
        return {}
    marks = ", ".join("?" * len(media_ids))
    try:
        rows = await store._all(
            f"SELECT media_id, kind, ref, label, snippet(extra_fts, 0, '<mark>', '</mark>', '…', 14) AS html "
            f"FROM extra_fts WHERE extra_fts MATCH ? AND media_id IN ({marks}) ORDER BY rank", [fts_q, *media_ids])
    except Exception:
        return {}
    out: Dict[int, List[Dict[str, Any]]] = {}
    for r in rows:
        lst = out.setdefault(int(r["media_id"]), [])
        if len(lst) < per:
            lst.append({"kind": r["kind"], "ref": r["ref"], "label": r["label"], "html": _escape_marks(r["html"])})
    return out


def _escape_marks(html: str) -> str:
    """Escape the text and keep only our <mark> tags."""
    parts = re.split(r"(</?mark>)", html or "")
    return "".join(p if p in ("<mark>", "</mark>") else
                   p.replace("&", "&amp;").replace("<", "&lt;").replace(">", "&gt;") for p in parts)
