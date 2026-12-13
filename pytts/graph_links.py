"""Links between names in the graph, as kinds of link: a kind can be two-way ("works with": no arrow, followed
both ways, kept once whichever way it was said), or one of a pair with its reverse ("is the manager of" and "reports
to": one link, read from either side). A pair is kept under one of its two names (the one whose settings
name the other): "Sara reports to Hina" is kept as "Hina is the manager of Sara" and shown from Sara's side as
"reports to Hina". "mentioned with" is two-way from the start.

Each link can also say when it held (valid_from, valid_to: a year, a month or a day) and how sure it is
(confidence, 0-1), besides the fields of fieldsets.py (scope "link", by kind)."""

import re
import time
from typing import Any, Dict, Optional, Tuple

BUILT_IN_TWO_WAY = ("mentioned with",)
DATE = re.compile(r"^\d{4}(-\d{2}(-\d{2})?)?$")


def norm(typ: str) -> str:
    return re.sub(r"\s+", " ", str(typ or "")).strip().lower()[:60]


async def kinds(store) -> Dict[str, Dict[str, Any]]:
    """{type: {two_way, reverse, canonical}} for every kind with settings (and the built-in two-way ones)."""
    out: Dict[str, Dict[str, Any]] = {t: {"type": t, "two_way": True, "reverse": None, "canonical": True, "built_in": True}
                                      for t in BUILT_IN_TWO_WAY}
    for r in await store._all("SELECT type, two_way, reverse, help FROM kg_link_types"):
        out[r["type"].lower()] = {"type": r["type"].lower(), "two_way": bool(r["two_way"]), "help": r["help"] or "",
                                  "reverse": r["reverse"].lower() if r["reverse"] else None, "canonical": True}
        if r["reverse"]:
            out[r["reverse"].lower()] = {"type": r["reverse"].lower(), "two_way": False, "reverse": r["type"].lower(),
                                         "canonical": False, "help": ""}
    return out


async def canonical(store, typ: str) -> Tuple[str, bool, bool]:
    """(the type it's kept as, swap src and dst?, two-way?) for a link of this type."""
    t = norm(typ)
    if t in BUILT_IN_TWO_WAY:
        return t, False, True
    own = await store._one("SELECT type, two_way FROM kg_link_types WHERE type = ? COLLATE NOCASE", (t,))
    if own:
        return t, False, bool(own["two_way"])
    rev = await store._one("SELECT type FROM kg_link_types WHERE reverse = ? COLLATE NOCASE", (t,))
    if rev:
        return rev["type"].lower(), True, False
    return t, False, False


async def two_way_types(store) -> set:
    return {*BUILT_IN_TWO_WAY, *(r["type"].lower() for r in await store._all(
        "SELECT type FROM kg_link_types WHERE two_way = 1"))}


async def reverse_of(store) -> Dict[str, str]:
    """{kept type: its reverse}: what a link reads as from its other end."""
    return {r["type"].lower(): r["reverse"].lower() for r in await store._all(
        "SELECT type, reverse FROM kg_link_types WHERE reverse IS NOT NULL AND reverse != ''")}


async def set_kind(store, typ: str, two_way: Optional[bool] = None, reverse: Optional[str] = None,
                   help_: Optional[str] = None) -> Dict[str, Any]:
    """A kind's settings: two-way, or its reverse ("" clears it). The links already kept are brought in line: a
    two-way kind's links said both ways become one, a reverse kind's links are turned round into this kind."""
    t = norm(typ)
    if not t:
        raise ValueError("which kind of link?")
    if t in BUILT_IN_TWO_WAY:
        raise ValueError(f"“{t}” is always two-way")
    row = await store._one("SELECT * FROM kg_link_types WHERE type = ? COLLATE NOCASE", (t,))
    is_reverse = await store._one("SELECT type FROM kg_link_types WHERE reverse = ? COLLATE NOCASE", (t,))
    if is_reverse:
        raise ValueError(f"“{t}” is the reverse of “{is_reverse['type']}”: change it there")
    now = time.time()
    tw = bool(row["two_way"]) if row and two_way is None else bool(two_way)
    rv = (row["reverse"] if row else None) if reverse is None else (norm(reverse) or None)
    if tw and rv:
        raise ValueError("a two-way kind is its own reverse: it can't have another")
    if rv:
        if rv == t:
            raise ValueError("a kind can't be its own reverse: make it two-way instead")
        if rv in BUILT_IN_TWO_WAY:
            raise ValueError(f"“{rv}” is two-way, so it can't be a reverse")
        other = await store._one("SELECT type, reverse FROM kg_link_types WHERE (type = ? COLLATE NOCASE AND "
                                 "(two_way = 1 OR COALESCE(reverse, '') != '')) OR (reverse = ? COLLATE NOCASE AND "
                                 "type != ? COLLATE NOCASE)", (rv, rv, t))
        if other:
            raise ValueError(f"“{rv}” has settings of its own already (with “{other['type']}”)")
    await store.db.execute(
        "INSERT INTO kg_link_types(type, two_way, reverse, help, created, updated) VALUES (?, ?, ?, ?, ?, ?) ON "
        "CONFLICT(type) DO UPDATE SET two_way = excluded.two_way, reverse = excluded.reverse, help = COALESCE(?, "
        "kg_link_types.help), updated = excluded.updated", (t, int(tw), rv, help_ or "", now, now, help_))
    moved = 0
    if rv:
        moved += await _turn_round(store, rv, t)
    if tw:
        moved += await _one_way_each(store, t)
    await store.db.commit()
    return {"type": t, "two_way": tw, "reverse": rv, "brought_in_line": moved}


async def clear_kind(store, typ: str) -> None:
    await store.db.execute("DELETE FROM kg_link_types WHERE type = ? COLLATE NOCASE", (norm(typ),))
    await store.db.commit()


async def _merge_into(store, gone: int, kept: int) -> None:
    """A link folded into another: its lines, fields and your settings (when the kept one has none) go with it."""
    g = await store._one("SELECT * FROM kg_relations WHERE id = ?", (gone,))
    k = await store._one("SELECT * FROM kg_relations WHERE id = ?", (kept,))
    await store.db.execute("UPDATE kg_evidence SET relation_id = ? WHERE relation_id = ?", (kept, gone))
    sets = {c: g[c] for c in ("description", "valid_from", "valid_to", "confidence") if g.get(c) is not None
            and k.get(c) is None}
    if g["origin"] == "yours" and k["origin"] != "yours":
        sets["origin"] = "yours"
    if sets:
        await store.db.execute(f"UPDATE kg_relations SET {', '.join(c + ' = ?' for c in sets)} WHERE id = ?",
                               [*sets.values(), kept])
    from . import fieldsets as FS
    await FS.move(store, f"r{gone}", f"r{kept}")
    await store.db.execute("DELETE FROM kg_relations WHERE id = ?", (gone,))


async def _turn_round(store, rev: str, kept_as: str) -> int:
    """Links of the reverse kind become links of the kind kept, the other way round."""
    n = 0
    for r in await store._all("SELECT id, src, dst FROM kg_relations WHERE type = ? COLLATE NOCASE", (rev,)):
        same = await store._one("SELECT id FROM kg_relations WHERE src = ? AND dst = ? AND type = ?",
                                (r["dst"], r["src"], kept_as))
        if same:
            await _merge_into(store, r["id"], same["id"])
        else:
            await store.db.execute("UPDATE kg_relations SET src = ?, dst = ?, type = ?, updated = ? WHERE id = ?",
                                   (r["dst"], r["src"], kept_as, time.time(), r["id"]))
        n += 1
    return n


async def _one_way_each(store, typ: str) -> int:
    """A two-way kind said both ways (A→B and B→A) is kept once."""
    n = 0
    for r in await store._all("SELECT a.id AS a, b.id AS b FROM kg_relations a JOIN kg_relations b ON a.src = b.dst AND "
                              "a.dst = b.src AND a.type = b.type WHERE a.type = ? AND a.id < b.id", (typ,)):
        if await store._one("SELECT 1 FROM kg_relations WHERE id = ?", (r["b"],)):
            await _merge_into(store, r["b"], r["a"])
            n += 1
    return n


def clean_date(v: Any) -> Optional[str]:
    """A year, a month or a day (2024, 2024-03, 2024-03-02); empty clears it."""
    s = str(v or "").strip()
    if not s:
        return None
    if not DATE.match(s):
        raise ValueError(f"a date like 2024, 2024-03 or 2024-03-02, not {v!r}")
    return s


def clean_confidence(v: Any) -> Optional[float]:
    """0-1 (or a percentage, 0-100); empty clears it."""
    if v is None or str(v).strip() == "":
        return None
    try:
        x = float(str(v).strip().rstrip("%"))
    except ValueError:
        raise ValueError(f"how sure, from 0 to 1 (or a percentage), not {v!r}") from None
    if x > 1:
        x /= 100
    if not 0 <= x <= 1:
        raise ValueError("how sure: from 0 to 1 (or 0 to 100%)")
    return round(x, 3)
