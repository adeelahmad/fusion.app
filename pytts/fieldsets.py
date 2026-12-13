"""Fields on everything: recordings, collections, people, names in the graph and the links between them, each kind
with its own set of fields (and names in the graph by type, links by type: "works at" can have fields of its own).

Recordings' fields are metadata.py's (the fields table: one set for every recording, plus the ones a collection
gives its members, with a default value they inherit). The other kinds keep theirs here: field_defs (the set, per
kind and sub-type) and field_data (the values, by target: c3 a collection, v5 a person, e7 a name in the graph,
r9 a link). A value is stored as metadata.clean leaves it, so every kind has the same types: text, numbers, dates,
yes/no, one or several of a list, tags, and links to recordings, people, names or collections (ref)."""

import json
import re
import time
from typing import Any, Dict, Iterable, List, Optional, Tuple

from . import metadata as MD

SCOPES = {"recording": "Recordings", "collection": "Collections", "person": "People", "entity": "Names in the graph",
          "link": "Links"}
PREFIX = {"m": "recording", "c": "collection", "v": "person", "e": "entity", "r": "link"}
TARGET = re.compile(r"^([mcver])([1-9][0-9]*)$")


def parse(target: str) -> Tuple[str, int]:
    """'e12' -> ('entity', 12)."""
    m = TARGET.match((target or "").strip())
    if not m:
        raise ValueError("a target is like m12 (a recording), c3 (a collection), v5 (a person), e7 (a name in the "
                         "graph) or r9 (a link)")
    return PREFIX[m.group(1)], int(m.group(2))


def _scope(scope: str) -> str:
    if scope not in SCOPES:
        raise ValueError(f"which kind? {', '.join(SCOPES)}")
    return scope


# --------------------------------------------------------------------------- what a link points at
async def resolve(store, refs: Iterable[str]) -> Dict[str, Dict[str, Any]]:
    """{ref: {ref, kind, name, href}} for recordings, collections, people, names and links (unknown ones left out)."""
    by: Dict[str, List[int]] = {}
    for r in dict.fromkeys(refs):
        m = TARGET.match(str(r))
        if m:
            by.setdefault(m.group(1), []).append(int(m.group(2)))
    out: Dict[str, Dict[str, Any]] = {}

    async def rows(sql: str, ids: List[int]) -> List[Dict[str, Any]]:
        return await store._all(sql + " IN (SELECT value FROM json_each(?))", (json.dumps(ids),))
    if by.get("m"):
        for r in await rows("SELECT id, COALESCE(title, name) AS name, dated FROM media WHERE id", by["m"]):
            out[f"m{r['id']}"] = {"ref": f"m{r['id']}", "kind": "recording", "name": _stem(r["name"]),
                                  "href": f"/file/{r['id']}"}
    if by.get("c"):
        for r in await rows("SELECT id, name FROM collections WHERE id", by["c"]):
            out[f"c{r['id']}"] = {"ref": f"c{r['id']}", "kind": "collection", "name": r["name"],
                                  "href": f"/collections/{r['id']}"}
    if by.get("v"):
        for r in await rows("SELECT id, name FROM voices WHERE id", by["v"]):
            out[f"v{r['id']}"] = {"ref": f"v{r['id']}", "kind": "person", "name": r["name"],
                                  "href": f"/people/{_quote(r['name'])}"}
    if by.get("e"):
        for r in await rows("SELECT id, name, type, voice_id FROM kg_entities WHERE id", by["e"]):
            out[f"e{r['id']}"] = {"ref": f"e{r['id']}", "kind": "entity", "name": r["name"], "type": r["type"],
                                  "href": f"/graph/node/{'v' + str(r['voice_id']) if r['voice_id'] else 'e' + str(r['id'])}"}
    if by.get("r"):
        for r in await rows("SELECT r.id, r.type, a.name AS a, b.name AS b FROM kg_relations r JOIN kg_entities a ON "
                            "a.id = r.src JOIN kg_entities b ON b.id = r.dst WHERE r.id", by["r"]):
            out[f"r{r['id']}"] = {"ref": f"r{r['id']}", "kind": "link", "name": f"{r['a']} {r['type']} {r['b']}",
                                  "href": None}
    return out


def _stem(name: str) -> str:
    n = name or ""
    return n.rsplit(".", 1)[0] if re.search(r"\.[A-Za-z0-9]{2,4}$", n) else n


def _quote(s: str) -> str:
    from urllib.parse import quote
    return quote(s, safe="")


async def subtype_of(store, scope: str, ident: int) -> str:
    """What decides a target's own fields: a name's type (Person, Location...) or a link's type ("works at")."""
    if scope == "entity":
        r = await store._one("SELECT type FROM kg_entities WHERE id = ?", (ident,))
        return r["type"] if r else ""
    if scope == "link":
        r = await store._one("SELECT type FROM kg_relations WHERE id = ?", (ident,))
        return r["type"] if r else ""
    return ""


# --------------------------------------------------------------------------- the sets
def _row(r: Dict[str, Any]) -> Dict[str, Any]:
    r["options"] = json.loads(r["options"]) if r.get("options") else {}
    return r


async def defs(store, scope: str, subtype: Optional[str] = None) -> List[Dict[str, Any]]:
    """A kind's fields: all of them (subtype None), or those a sub-type has (its own and the kind's)."""
    _scope(scope)
    if scope == "recording":
        return await MD.fields(store)
    where, args = "d.scope = ?", [scope]
    if subtype is not None:
        where += " AND (d.subtype = '' OR d.subtype = ? COLLATE NOCASE)"
        args.append(subtype)
    rows = await store._all(f"SELECT d.*, (SELECT COUNT(*) FROM field_data v WHERE v.def_id = d.id) AS used FROM "
                            f"field_defs d WHERE {where} ORDER BY d.subtype != '', d.subtype, d.position, d.id", args)
    return [_row(r) for r in rows]


async def def_by_name(store, scope: str, name: str, subtype: str = "") -> Optional[Dict[str, Any]]:
    r = await store._one("SELECT * FROM field_defs WHERE scope = ? AND subtype = ? COLLATE NOCASE AND name = ? "
                         "COLLATE NOCASE", (scope, subtype or "", name))
    return _row(r) if r else None


async def add_def(store, scope: str, label: str, ftype: str = "text", options: Optional[Dict[str, Any]] = None,
                  help_: str = "", name: str = "", subtype: str = "") -> Dict[str, Any]:
    _scope(scope)
    if scope == "recording":
        raise ValueError("recordings' fields are added through metadata (POST /api/fields)")
    label = (label or name or "").strip()
    if not label:
        raise ValueError("a field needs a name")
    if ftype not in MD.TYPES:
        raise ValueError(f"type: {', '.join(MD.TYPES)}")
    name = (name or MD.slug(label)).strip()
    if not MD.NAME.match(name):
        raise ValueError("a field's short name is letters, digits, _ or -, starting with a letter")
    subtype = (subtype or "").strip()
    if await def_by_name(store, scope, name, subtype) or (subtype and await def_by_name(store, scope, name, "")):
        raise ValueError(f"{SCOPES[scope].lower()} have a field called {name} already")
    top = await store._one("SELECT COALESCE(MAX(position), 0) + 1 AS n FROM field_defs WHERE scope = ?", (scope,))
    await store.db.execute(
        "INSERT INTO field_defs(scope, subtype, name, label, type, options, help, position, created) VALUES "
        "(?, ?, ?, ?, ?, ?, ?, ?, ?)", (scope, subtype, name, label, ftype, json.dumps(MD._with_default(ftype, options)),
                                        help_ or "", top["n"], time.time()))
    await store.db.commit()
    return await def_by_name(store, scope, name, subtype)


async def update_def(store, def_id: int, **kw: Any) -> Dict[str, Any]:
    cur = await store._one("SELECT * FROM field_defs WHERE id = ?", (def_id,))
    if not cur:
        raise LookupError("no such field")
    sets: Dict[str, Any] = {}
    if str(kw.get("label") or "").strip():
        sets["label"] = str(kw["label"]).strip()
    if "help" in kw:
        sets["help"] = str(kw["help"] or "")
    if "position" in kw:
        sets["position"] = int(kw["position"])
    ftype = kw.get("type") or cur["type"]
    if "options" in kw:
        sets["options"] = json.dumps(MD._with_default(ftype, kw["options"]))
    if ftype != cur["type"]:
        if ftype not in MD.TYPES:
            raise ValueError(f"type: {', '.join(MD.TYPES)}")
        opts = kw.get("options") or (json.loads(cur["options"]) if cur.get("options") else {})
        for r in await store._all("SELECT target, value FROM field_data WHERE def_id = ?", (def_id,)):
            try:
                v = MD.clean(ftype, json.loads(r["value"]) if r["value"] else None, opts)
            except (ValueError, TypeError):
                v = MD.clean(ftype, MD.shown(cur["type"], r["value"]), opts) if ftype in ("text", "longtext") else None
            if v is None:
                await store.db.execute("DELETE FROM field_data WHERE def_id = ? AND target = ?", (def_id, r["target"]))
            else:
                await store.db.execute("UPDATE field_data SET value = ? WHERE def_id = ? AND target = ?",
                                       (v, def_id, r["target"]))
        sets["type"] = ftype
    if sets:
        await store.db.execute(f"UPDATE field_defs SET {', '.join(k + ' = ?' for k in sets)} WHERE id = ?",
                               [*sets.values(), def_id])
        await store.db.commit()
    return _row(await store._one("SELECT * FROM field_defs WHERE id = ?", (def_id,)))


async def delete_def(store, def_id: int) -> int:
    n = (await store._one("SELECT COUNT(*) AS n FROM field_data WHERE def_id = ?", (def_id,)))["n"]
    await store.db.execute("DELETE FROM field_data WHERE def_id = ?", (def_id,))
    await store.db.execute("DELETE FROM field_defs WHERE id = ?", (def_id,))
    await store.db.commit()
    return n


# --------------------------------------------------------------------------- values
async def get(store, target: str) -> Dict[str, Any]:
    """The fields a target has, set or not, with its values (links resolved): {target, scope, subtype, fields}."""
    scope, ident = parse(target)
    if scope == "recording":
        return {"target": target, "scope": scope, "subtype": "", "fields": await MD.values(store, ident)}
    subtype = await subtype_of(store, scope, ident)
    rows = await store._all(
        "SELECT d.id, d.name, d.label, d.type, d.options, d.help, d.subtype, v.value, v.updated FROM field_defs d "
        "LEFT JOIN field_data v ON v.def_id = d.id AND v.target = ? WHERE d.scope = ? AND (d.subtype = '' OR "
        "d.subtype = ? COLLATE NOCASE) ORDER BY d.subtype != '', d.position, d.id", (target, scope, subtype))
    for r in rows:
        _row(r)
        r["value"] = json.loads(r["value"]) if r.get("value") else None
        r["inherited"] = False
        if r["value"] is None and r["options"].get("default") not in (None, "", []):
            r["value"] = r["options"]["default"]
            r["inherited"] = True
    await MD.with_refs(store, rows)
    return {"target": target, "scope": scope, "subtype": subtype, "fields": rows}


async def put(store, target: str, changes: Dict[str, Any]) -> Dict[str, Any]:
    """{field name: value} on one target (None or "" removes it); a field it doesn't have is refused."""
    if not isinstance(changes, dict) or not changes:
        raise ValueError("changes: {field name: value}")
    scope, ident = parse(target)
    if scope == "recording":
        mine = {f["name"].lower() for f in await MD.values(store, ident)}
        missing = [k for k in changes if k.lower() not in mine and MD.slug(k) not in mine]
        if missing:
            raise LookupError(f"this recording has no field {', '.join(missing)}")
        return await MD.set_values(store, [ident], changes, create=False)
    await _exists(store, scope, ident)
    subtype = await subtype_of(store, scope, ident)
    now = time.time()
    done: Dict[str, Any] = {}
    for key, value in changes.items():
        d = (await def_by_name(store, scope, key, subtype) or await def_by_name(store, scope, key, "")
             or await def_by_name(store, scope, MD.slug(key), subtype) or await def_by_name(store, scope, MD.slug(key), ""))
        if d is None:
            raise LookupError(f"{SCOPES[scope].lower()} have no field {key}" + (f" (for {subtype})" if subtype else ""))
        stored = MD.clean(d["type"], value, d["options"])
        if stored is None:
            await store.db.execute("DELETE FROM field_data WHERE def_id = ? AND target = ?", (d["id"], target))
        else:
            await store.db.execute("INSERT INTO field_data(def_id, target, value, updated) VALUES (?, ?, ?, ?) ON "
                                   "CONFLICT(def_id, target) DO UPDATE SET value = excluded.value, updated = "
                                   "excluded.updated", (d["id"], target, stored, now))
        done[d["name"]] = json.loads(stored) if stored else None
    await store.db.commit()
    return {"target": target, "fields": done}


async def _exists(store, scope: str, ident: int) -> None:
    table = {"collection": "collections", "person": "voices", "entity": "kg_entities", "link": "kg_relations"}[scope]
    if not await store._one(f"SELECT 1 FROM {table} WHERE id = ?", (ident,)):
        raise LookupError(f"no such {scope}")


async def move(store, gone: str, kept: str) -> None:
    """When two become one (a merge): the gone one's values move to the kept one where it has none of its own."""
    await store.db.execute("UPDATE OR IGNORE field_data SET target = ? WHERE target = ?", (kept, gone))
    await store.db.execute("DELETE FROM field_data WHERE target = ?", (gone,))


async def forget(store, target: str) -> None:
    """A target that's gone (a collection deleted, a link removed): its values go too."""
    await store.db.execute("DELETE FROM field_data WHERE target = ?", (target,))
