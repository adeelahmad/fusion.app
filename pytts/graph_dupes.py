"""Possible duplicates: one thing under two names. Record linkage without a model: cheap keys decide which pairs of
names are compared (blocking rules B1-B8), string similarity (Jaro-Winkler) and shared context (recordings both are
in, things both link to) score them, and each pair gets a tier:

  A  the same name written differently (B1: the same letters; B8: one's name or other name is the other's)
  B  very alike (0.95+), or the only longer name a short one or initials fit, AND they share a recording or a link
  C  alike (0.93+, or 0.88+ for two people), or a rare short name that fits several longer ones ("could be any of")

Names with numbers that differ (versions, dates, quarters) are never paired. Two voices are never paired here (the
People page merges voices). Nothing is merged by finding pairs: you say same (merged, undoable) or different."""

import json
import re
import time
import unicodedata
from typing import Any, Dict, Iterable, List, Optional, Sequence, Set, Tuple

from . import graph as G

RARE_TOKEN_MAX = 20       # a word in at most this many names may pair names (B2, B3) or group a short name
SIMILAR_MIN = 0.88        # B5-B7 keep a pair from here; two people reach tier C from here
TIER_B_SIMILARITY = 0.95
TIER_C_SIMILARITY = 0.93
STOP = {"of", "the", "and", "for", "in", "on", "at", "to", "a", "an", "de", "ka", "ki", "ke", "se"}
DATE_PARTS = set(G.CALENDAR) | {"mon", "tue", "tues", "wed", "thu", "thur", "thurs", "fri", "sat", "sun", "jan", "feb",
                                "mar", "apr", "jun", "jul", "aug", "sep", "sept", "oct", "nov", "dec"}
RULES = {
    "B1": "the same letters (spacing, case and accents aside)",
    "B2": "the same uncommon first word",
    "B3": "the same uncommon last word",
    "B4": "one is the other's initials",
    "B5": "the same first four letters, and alike",
    "B6": "the same first three letters, and alike",
    "B7": "the same last four letters, and alike",
    "B8": "one's name or other name is the other's",
}


def _norm(name: str) -> str:
    s = unicodedata.normalize("NFKD", (name or "").lower())
    s = "".join(c for c in s if not unicodedata.combining(c))
    return " ".join(re.findall(r"[^\W_]+", s))


def jaro_winkler(a: str, b: str, p: float = 0.1) -> float:
    if a == b:
        return 1.0 if a else 0.0
    la, lb = len(a), len(b)
    if not la or not lb:
        return 0.0
    rng = max(0, max(la, lb) // 2 - 1)
    am, bm = [False] * la, [False] * lb
    m = 0
    for i, ch in enumerate(a):
        lo, hi = max(0, i - rng), min(lb, i + rng + 1)
        for j in range(lo, hi):
            if not bm[j] and b[j] == ch:
                am[i] = bm[j] = True
                m += 1
                break
    if not m:
        return 0.0
    k = t = 0
    for i in range(la):
        if am[i]:
            while not bm[k]:
                k += 1
            if a[i] != b[k]:
                t += 1
            k += 1
    jaro = (m / la + m / lb + (m - t / 2) / m) / 3
    prefix = 0
    for x, y in zip(a[:4], b[:4]):
        if x != y:
            break
        prefix += 1
    return jaro + prefix * p * (1 - jaro)


class _Name:
    __slots__ = ("id", "name", "type", "voice", "norm", "compact", "tokens", "first", "last", "initials",
                 "initials_ns", "numbers", "keys")

    def __init__(self, row: Dict[str, Any], aliases: Iterable[str]):
        self.id, self.name, self.type, self.voice = row["id"], row["name"], row["type"], row["voice_id"]
        self.norm = _norm(self.name)
        self.compact = self.norm.replace(" ", "")
        self.tokens = self.norm.split()
        self.first, self.last = self.tokens[0], self.tokens[-1]
        self.initials = "".join(t[0] for t in self.tokens)
        self.initials_ns = "".join(t[0] for t in self.tokens if t not in STOP)
        self.numbers = sorted({t for t in self.tokens if re.search(r"\d", t)})
        self.keys = {self.norm} | {_norm(a) for a in aliases if _norm(a)}


def _junk(name: str, norm: str, listed: Set[str]) -> bool:
    low = name.strip().lower()
    if len(name.strip()) <= 2 or not norm or low in listed or low in G.TYPE_WORDS or low in G.CALENDAR:
        return True
    toks = norm.split()
    if any(re.search(r"\d", t) for t in toks) and all(re.fullmatch(r"\d+(st|nd|rd|th)?", t) or t in DATE_PARTS
                                                      for t in toks):
        return True  # a date ("Nov 18", "2026")
    return False


async def compute(store, owner_names: Sequence[str] = ()) -> Dict[str, Any]:
    """Find the pairs again. Decisions already made (same, different) stay; open pairs are replaced."""
    await G.ensure(store)
    listed = {n.strip().lower() for n in await G.hidden_names(store)}
    owners = {G.owner_key(o) for o in owner_names if G.owner_key(o)}
    rows = await store._all("SELECT id, name, type, voice_id FROM kg_entities WHERE hidden = 0 AND type != 'Date' "
                            "ORDER BY id LIMIT 60000")
    aliases: Dict[int, List[str]] = {}
    for r in await store._all("SELECT entity_id, alias FROM kg_aliases"):
        aliases.setdefault(r["entity_id"], []).append(r["alias"])
    ents: Dict[int, _Name] = {}
    for r in rows:
        if _junk(r["name"], _norm(r["name"]), listed):
            continue
        ents[r["id"]] = _Name(r, aliases.get(r["id"], []))
    # rare words
    names_with: Dict[str, int] = {}
    for e in ents.values():
        for t in set(e.tokens):
            names_with[t] = names_with.get(t, 0) + 1
    pairs: Dict[Tuple[int, int], Set[str]] = {}

    def add(a: _Name, b: _Name, rule: str) -> None:
        if a.id == b.id:
            return
        x, y = (a.id, b.id) if a.id < b.id else (b.id, a.id)
        pairs.setdefault((x, y), set()).add(rule)

    def blocks(keyf, rule: str, cond=None, limit: int = 300) -> None:
        groups: Dict[str, List[_Name]] = {}
        for e in ents.values():
            k = keyf(e)
            if k:
                groups.setdefault(k, []).append(e)
        for g in groups.values():
            if len(g) < 2 or len(g) > limit:
                continue
            for i in range(len(g)):
                for j in range(i + 1, len(g)):
                    if cond is None or cond(g[i], g[j]):
                        add(g[i], g[j], rule)
    by_key: Dict[str, List[_Name]] = {}
    for e in ents.values():
        for k in e.keys:
            by_key.setdefault(k, []).append(e)
    for g in by_key.values():
        for i in range(len(g)):
            for j in range(i + 1, len(g)):
                add(g[i], g[j], "B8")
    blocks(lambda e: e.compact, "B1")
    blocks(lambda e: e.first if names_with.get(e.first, 0) <= RARE_TOKEN_MAX else "", "B2")
    blocks(lambda e: e.last if names_with.get(e.last, 0) <= RARE_TOKEN_MAX else "", "B3")
    alike = lambda a, b: jaro_winkler(a.norm, b.norm) >= SIMILAR_MIN  # noqa: E731
    blocks(lambda e: e.compact[:4] if len(e.compact) >= 4 else "", "B5", alike)
    blocks(lambda e: e.compact[:3] if len(e.compact) >= 3 else "", "B6", alike)
    blocks(lambda e: e.compact[-4:] if len(e.compact) >= 4 else "", "B7", alike)
    singles: Dict[str, List[_Name]] = {}
    for e in ents.values():
        if len(e.tokens) == 1 and len(e.compact) >= 2:
            singles.setdefault(e.compact, []).append(e)
    initials_of: Dict[int, Set[int]] = {}
    for e in ents.values():
        if len(e.tokens) >= 2:
            for ini in {e.initials, e.initials_ns}:
                for s in singles.get(ini, []):
                    add(s, e, "B4")
                    initials_of.setdefault(s.id, set()).add(e.id)
    # context: things each links to (not the owner, not junk), recordings each is in
    links: Dict[int, Set[int]] = {}
    for r in await store._all("SELECT src, dst FROM kg_relations WHERE hidden = 0"):
        if r["src"] != r["dst"]:
            links.setdefault(r["src"], set()).add(r["dst"])
            links.setdefault(r["dst"], set()).add(r["src"])
    owner_ids = {e.id for e in ents.values() if owners and G.owner_key(e.name) in owners}
    recs: Dict[int, Set[int]] = {}
    for r in await store._all("SELECT DISTINCT entity_id, media_id FROM kg_evidence WHERE entity_id IS NOT NULL"):
        recs.setdefault(r["entity_id"], set()).add(r["media_id"])
    # short names: how many longer names hold all their words
    by_token: Dict[str, Set[int]] = {}
    for e in ents.values():
        for t in set(e.tokens):
            by_token.setdefault(t, set()).add(e.id)

    def longer(s: _Name) -> int:
        cands = by_token.get(s.first, set())
        return sum(1 for c in cands if len(ents[c].tokens) > len(s.tokens) and set(s.tokens) <= set(ents[c].tokens))
    found = []
    for (a_id, b_id), rules in pairs.items():
        a, b = ents[a_id], ents[b_id]
        if a.voice and b.voice:
            continue  # two voices: the People page merges voices
        if a.numbers and b.numbers and a.numbers != b.numbers:
            continue
        sim = jaro_winkler(a.norm, b.norm)
        sa, sb = set(a.tokens), set(b.tokens)
        short = a if len(a.tokens) < len(b.tokens) and sa <= sb else b if len(b.tokens) < len(a.tokens) and sb <= sa else None
        ini = a if "B4" in rules and len(a.tokens) == 1 else b if "B4" in rules else None
        types = "same" if a.type.lower() == b.type.lower() else "unknown" if "Other" in (a.type, b.type) else "conflict"
        nb = (links.get(a.id, set()) - owner_ids - {b.id}) & (links.get(b.id, set()) - owner_ids - {a.id})
        docs = recs.get(a.id, set()) & recs.get(b.id, set())
        people = a.type == "Person" and b.type == "Person"
        short_n = longer(short) if short else None
        ini_n = len(initials_of.get(ini.id, set())) if ini else None
        rare_short = (short or ini) is not None and names_with.get((short or ini).first, 0) <= RARE_TOKEN_MAX
        tier = None
        if "B1" in rules or "B8" in rules:
            tier = "A"
        elif (sim >= TIER_B_SIMILARITY or short_n == 1 or ini_n == 1) and (nb or docs):
            tier = "B"
        elif sim >= TIER_C_SIMILARITY or (people and sim >= SIMILAR_MIN):
            tier = "C"
        elif ((short_n or 0) >= 2 or (ini_n or 0) >= 2) and rare_short:
            tier = "C"
        if not tier:
            continue
        several = (short_n if (short_n or 0) >= 2 else ini_n if (ini_n or 0) >= 2 else None) if rare_short else None
        found.append((a.id, b.id, tier, sorted(rules), sim, len(docs), len(nb), types, several, int(people)))
    old = {(r["a"], r["b"]) for r in await store._all("SELECT a, b FROM kg_pairs WHERE state != 'open'")}
    await store.db.execute("DELETE FROM kg_pairs WHERE state = 'open'")
    t = time.time()
    strength = {"A": "strong", "B": "possible", "C": "weak"}
    rows_in = [(a, b, strength[tier], _why(rules, sim, docs, nb, types, several), t, tier, json.dumps(rules), round(sim, 4),
                docs, nb, types, several, people)
               for a, b, tier, rules, sim, docs, nb, types, several, people in found if (a, b) not in old]
    await store.db.executemany(
        "INSERT OR IGNORE INTO kg_pairs(a, b, strength, why, state, created, tier, rules, sim, shared_docs, shared_links, "
        "types, several, people) VALUES (?, ?, ?, ?, 'open', ?, ?, ?, ?, ?, ?, ?, ?, ?)", rows_in)
    await store.db.execute("INSERT INTO kg_meta(key, value) VALUES ('pairs_at', ?) ON CONFLICT(key) DO UPDATE SET "
                           "value = excluded.value", (str(t),))
    await store.db.commit()
    tiers = {k: sum(1 for r in rows_in if r[5] == k) for k in "ABC"}
    return {"found": len(rows_in), "tiers": tiers, "compared": len(pairs), "names": len(ents)}


def _why(rules: Sequence[str], sim: float, docs: int, nb: int, types: str, several: Optional[int]) -> str:
    parts = [RULES[r] for r in rules if r in RULES][:2]
    parts.append(f"{round(sim * 100)}% alike")
    if docs:
        parts.append(f"both in {docs} recording{'s' * (docs != 1)}")
    if nb:
        parts.append(f"both linked to {nb} thing{'s' * (nb != 1)}")
    if several:
        parts.append(f"could be any of {several} longer names")
    if types == "conflict":
        parts.append("types differ")
    return "; ".join(parts)


async def listing(store, section: str = "people", state: str = "open", page: int = 1, per: int = 50) -> Dict[str, Any]:
    """One page of pairs: people (both people) or other; tier A first, then B, then C."""
    await G.ensure(store)
    people = 1 if section == "people" else 0
    where = "p.state = ? AND COALESCE(p.people, 0) = ?"
    total = (await store._one(f"SELECT COUNT(*) AS n FROM kg_pairs p WHERE {where}", (state, people)))["n"]
    tiers = {r["tier"] or "?": r["n"] for r in await store._all(
        f"SELECT p.tier, COUNT(*) AS n FROM kg_pairs p WHERE {where} GROUP BY p.tier", (state, people))}
    rows = await store._all(
        "SELECT p.a, p.b, p.tier, p.rules, p.sim, p.shared_docs, p.shared_links, p.types, p.several, p.why, p.strength, "
        "p.state, p.decided, ea.name AS a_name, ea.type AS a_type, ea.voice_id AS a_voice, eb.name AS b_name, "
        "eb.type AS b_type, eb.voice_id AS b_voice, "
        "(SELECT COUNT(*) FROM kg_evidence v WHERE v.entity_id = p.a) AS a_mentions, "
        "(SELECT COUNT(*) FROM kg_evidence v WHERE v.entity_id = p.b) AS b_mentions FROM kg_pairs p "
        "JOIN kg_entities ea ON ea.id = p.a JOIN kg_entities eb ON eb.id = p.b "
        f"WHERE {where} ORDER BY COALESCE(p.tier, 'Z'), p.sim DESC, p.a LIMIT ? OFFSET ?",
        (state, people, per, max(0, page - 1) * per))
    for r in rows:
        try:
            r["rules"] = json.loads(r["rules"] or "[]")
        except ValueError:
            r["rules"] = []
        r["a_node"] = f"v{r['a_voice']}" if r["a_voice"] else f"e{r['a']}"
        r["b_node"] = f"v{r['b_voice']}" if r["b_voice"] else f"e{r['b']}"
    at = await store._one("SELECT value FROM kg_meta WHERE key = 'pairs_at'")
    decided = (await store._one("SELECT COUNT(*) AS n FROM kg_pairs WHERE state != 'open'"))["n"]
    return {"pairs": rows, "total": total, "tiers": tiers, "page": page, "per": per, "computed": float(at["value"]) if at
            else None, "decided": decided, "rules": RULES}


async def decide(store, a: int, b: int, action: str, keep: Optional[int] = None) -> Dict[str, Any]:
    """same (the other is merged into `keep`, undoable) or different (not asked again)."""
    a, b = min(a, b), max(a, b)
    t = time.time()
    if action in ("same", "merge"):
        keep = keep if keep in (a, b) else a
        row = await store._one("SELECT * FROM kg_pairs WHERE a = ? AND b = ?", (a, b)) or {"a": a, "b": b}
        await G.merge(store, keep, [b if keep == a else a], rule="you said they're the same")
        row = {**row, "state": "same", "decided": t}  # (merging drops the gone one's pairs: this one is kept, decided)
        cols = [c for c in row if c in {"a", "b", "strength", "why", "state", "created", "tier", "rules", "sim",
                                        "shared_docs", "shared_links", "types", "several", "people", "decided"}]
        await store.db.execute(f"INSERT OR REPLACE INTO kg_pairs({', '.join(cols)}) VALUES ({', '.join('?' * len(cols))})",
                               [row[c] for c in cols])
    elif action in ("different", "dismiss"):
        await store.db.execute("UPDATE kg_pairs SET state = 'dismissed', decided = ? WHERE a = ? AND b = ?", (t, a, b))
    else:
        raise ValueError("same or different")
    await store.db.commit()
    return {"a": a, "b": b, "state": "same" if action in ("same", "merge") else "dismissed"}


async def undo_last(store) -> Optional[Dict[str, Any]]:
    """Take back the last decision: a "different" is asked again; a "same" is un-merged."""
    last = await store._one("SELECT a, b, state FROM kg_pairs WHERE state != 'open' AND decided IS NOT NULL "
                            "ORDER BY decided DESC LIMIT 1")
    if not last:
        return None
    if last["state"] == "same":
        m = await store._one("SELECT id FROM kg_merges WHERE kept IN (?, ?) AND undone IS NULL AND rule = "
                             "'you said they''re the same' ORDER BY created DESC LIMIT 1", (last["a"], last["b"]))
        if m:
            await G.undo_merge(store, m["id"])
    await store.db.execute("UPDATE kg_pairs SET state = 'open', decided = NULL WHERE a = ? AND b = ?",
                           (last["a"], last["b"]))
    await store.db.commit()
    return {"a": last["a"], "b": last["b"], "was": last["state"]}
