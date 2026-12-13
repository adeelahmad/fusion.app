"""The knowledge graph: who talks with whom, and what they talk about.

People are the voices - named, or not yet ("Unknown 4", or a speaker no voice was found for) - connected when they
talk in the same recording. What they mention - people, places, organisations, occasions, dates - is read from
the lines with words and rules (lines.mentions, capitalised names, your named voices, names the graph already
knows), DBpedia (what a name is and its resource: dbpedia.py) and each recording's own metadata (its date, its
place, subjects and tags, the people in its description). Every link keeps where it was heard: the recording, the
line, the words, who said them. Recordings you pick can be refined with AI (graph_llm.py): typed relations
("works at", "works with") with the words that say so.

Views: one recording, a collection, a person (their conversations and what they and others say about them),
everything. Built as transcripts are done (graph_auto), again when a transcript, its speakers or its metadata
change; your edits (names, types, merges, what you removed) stay."""

import asyncio
import datetime as _dt
import hashlib
import json
import re
import time
from typing import Any, Callable, Dict, Iterable, List, Optional, Sequence, Set, Tuple

from .audioclass import MUSIC

from . import lines as L
from .dbpedia import LinkDown, key

TYPES = ("Person", "Organization", "Location", "Event", "Date", "Product", "Concept", "Other")
KIND_TYPE = {"person": "Person", "family": "Person", "place": "Location", "event": "Event", "date": "Date"}
CONNECT = {"of", "the", "de", "ul", "bin", "bint", "al", "e", "van", "von", "da", "di", "le", "la"}
META_HOW = {"recorded on": "on", "recorded at": "at", "about": "about", "creator": "made", "contributor": "took part",
            "dated": "on", "person": "about"}
PLACE_FIELD = re.compile(r"place|location|venue|city|country|where|town|village|address|area|region", re.I)
LINKABLE = {"Location", "Organization", "Event", "Product", "Other", "Concept"}
ORIGINS_REBUILT = ("rules", "dbpedia", "metadata")
_READY: Set[int] = set()


# --------------------------------------------------------------------------- #
# setting up
# --------------------------------------------------------------------------- #
async def ensure(store) -> None:
    """Triggers that mark a recording's graph out of date when its lines, speakers or metadata change."""
    if id(store) in _READY:
        return
    db = store.db
    script = []
    for name, when, ref in (("seg_i", "INSERT ON segments", "NEW.media_id"),
                            ("seg_u", "UPDATE OF text, speaker ON segments", "NEW.media_id"),
                            ("seg_d", "DELETE ON segments", "OLD.media_id"),
                            ("spk_i", "INSERT ON speakers", "NEW.media_id"),
                            ("fv_i", "INSERT ON field_values", "NEW.media_id"),
                            ("fv_u", "UPDATE ON field_values", "NEW.media_id"),
                            ("fv_d", "DELETE ON field_values", "OLD.media_id"),
                            ("media_u", "UPDATE OF title, dated, descriptive ON media", "NEW.id")):
        script.append(f"CREATE TRIGGER IF NOT EXISTS kg_dirty_{name} AFTER {when} BEGIN UPDATE kg_files SET dirty = 1 "
                      f"WHERE media_id = {ref} AND dirty = 0; END;")
    try:
        await db.executescript("\n".join(script))
    except Exception:  # an older catalogue without one of those columns: rebuilt on demand instead
        pass
    _READY.add(id(store))


def now() -> float:
    return time.time()


# --------------------------------------------------------------------------- #
# reading names out of a line
# --------------------------------------------------------------------------- #
_TOK = re.compile(r"[^\W\d_][\w'’-]*", re.U)
_END = re.compile(r"[.!?…:]\s*$")
_TITLE_DOT = re.compile(r"\b(?:mr|mrs|ms|dr|prof|st|sr|jr)\.\s*$", re.I)
TITLES = {"mr", "mrs", "ms", "dr", "prof", "sir", "st", "jr", "sr", "madam", "miss"}


def capitalised(text: str, taken: Sequence[Tuple[int, int]], stop: Iterable[str]) -> List[Tuple[int, int, str]]:
    """Capitalised names in a line (runs of capitalised words, 'of'/'the'/'bin'... inside them), not at the start of
    a sentence when they're one word, not stop words, not where something else was found."""
    stop = set(stop)
    toks = [(m.start(), m.end(), m.group(0)) for m in _TOK.finditer(text or "")]
    out: List[Tuple[int, int, str]] = []
    i = 0
    while i < len(toks):
        a, b, w = toks[i]
        if not w[:1].isupper() or len(w.strip("'’-")) < 2:
            i += 1
            continue
        j, end = i, b
        while j + 1 < len(toks):
            a2, b2, w2 = toks[j + 1]
            if text[end:a2].strip():
                break  # punctuation between: a name ends there
            if w2[:1].isupper() and w2.lower().strip(".") not in TITLES:
                j, end = j + 1, b2
                continue
            if w2.lower() in CONNECT and j + 2 < len(toks) and toks[j + 2][2][:1].isupper() \
                    and not text[b2:toks[j + 2][0]].strip():
                j, end = j + 2, toks[j + 2][1]
                continue
            break
        name = text[a:end].rstrip("'’-")
        if name.endswith(("'s", "’s")):
            name = name[:-2]
        lead = re.match(r"(?:(?:mr|mrs|ms|dr|prof|sir|madam|miss)\.?\s+)+", name, re.I)
        if lead and lead.end() < len(name):
            a, name = a + lead.end(), name[lead.end():]
        words = name.split()
        start = not text[:a].strip() or (bool(_END.search(text[:a])) and not _TITLE_DOT.search(text[:a]))
        if all(x.lower().strip(".") in TITLES for x in words):
            i = j + 1
            continue
        if not (start and len(words) == 1) and not all(x.lower().strip("'’") in stop for x in words) \
                and not any(a < y and x < a + len(name) for x, y in taken) and len(name) >= 2:
            out.append((a, a + len(name), name))
        i = j + 1
    return out


NUMBERS = {"ek": 1, "do": 2, "teen": 3, "char": 4, "chaar": 4, "panch": 5, "paanch": 5, "chay": 6, "chhe": 6,
           "chhay": 6, "saat": 7, "aath": 8, "nau": 9, "das": 10, "gyarah": 11, "gyara": 11, "barah": 12,
           "baara": 12, "bara": 12, "terah": 13, "tera": 13, "chaudah": 14, "chauda": 14, "pandrah": 15,
           "pandra": 15, "solah": 16, "sola": 16, "satrah": 17, "satra": 17, "atharah": 18, "athara": 18,
           "unnees": 19, "unees": 19, "bees": 20, "ikkees": 21, "baees": 22, "bais": 22, "teyees": 23, "teis": 23,
           "chaubees": 24, "chobees": 24, "pachees": 25, "pachis": 25, "chabbees": 26, "chabees": 26,
           "sattaees": 27, "sattais": 27, "atthaees": 28, "athais": 28, "untees": 29, "unatees": 29, "tees": 30,
           "iktees": 31, "ikattees": 31}
MONTH_NUM = {m: i for i, names in enumerate(
    (("january", "jan"), ("february", "feb"), ("march", "mar"), ("april", "apr"), ("may",), ("june", "jun"),
     ("july", "jul"), ("august", "aug"), ("september", "sep", "sept"), ("october", "oct"), ("november", "nov"),
     ("december", "dec")), start=1) for m in names}
WEEKDAY = {"monday": 0, "peer": 0, "pir": 0, "somvar": 0, "tuesday": 1, "mangal": 1, "wednesday": 2, "budh": 2,
           "thursday": 3, "jumeraat": 3, "jumerat": 3, "friday": 4, "jumma": 4, "juma": 4, "saturday": 5,
           "sunday": 6, "itwar": 6, "itwaar": 6, "ithwar": 6}


def _day(y: int, m: int, d: int) -> Optional[_dt.date]:
    try:
        return _dt.date(y, m, d)
    except ValueError:
        return None


def _months(d: _dt.date, n: int) -> Tuple[int, int]:
    k = d.year * 12 + (d.month - 1) + n
    return k // 12, k % 12 + 1


def resolve_date(text: str, base: Optional[float]) -> Optional[str]:
    """A date as said, as ISO (YYYY-MM-DD, or YYYY-MM / YYYY when that's all it says), against the recording's own
    date for 'Friday', 'tomorrow', 'pandrah tareekh', 'agle mahine'. None when it can't be pinned down."""
    t = re.sub(r"\s+", " ", (text or "").strip().lower())
    b = _dt.datetime.fromtimestamp(base).date() if base else None
    m = re.fullmatch(r"(\d{4})-(\d{2})-(\d{2})", t)
    if m:
        d = _day(int(m.group(1)), int(m.group(2)), int(m.group(3)))
        return d.isoformat() if d else None
    m = re.fullmatch(r"(\d{1,2})[/.-](\d{1,2})[/.-](\d{2,4})", t)
    if m:
        y = int(m.group(3))
        y = y + 2000 if y < 100 else y
        d = _day(y, int(m.group(2)), int(m.group(1))) or _day(y, int(m.group(1)), int(m.group(2)))
        return d.isoformat() if d else None
    m = re.fullmatch(r"(\d{1,2})(?:st|nd|rd|th)? (?:of )?([a-z]+)(?:,? (\d{4}))?", t) or None
    if m and m.group(2) in MONTH_NUM:
        y = int(m.group(3)) if m.group(3) else (b.year if b else None)
        d = _day(y, MONTH_NUM[m.group(2)], int(m.group(1))) if y else None
        return d.isoformat() if d else None
    m = re.fullmatch(r"([a-z]+) (\d{1,2})(?:st|nd|rd|th)?(?:,? (\d{4}))?", t)
    if m and m.group(1) in MONTH_NUM:
        y = int(m.group(3)) if m.group(3) else (b.year if b else None)
        d = _day(y, MONTH_NUM[m.group(1)], int(m.group(2))) if y else None
        return d.isoformat() if d else None
    m = re.fullmatch(r"([a-z]+)(?: (\d{4}))?", t)
    if m and m.group(1) in MONTH_NUM and (m.group(2) or b):
        return f"{int(m.group(2)) if m.group(2) else b.year:04d}-{MONTH_NUM[m.group(1)]:02d}"
    if not b:
        return None
    if t in ("today", "aaj", "tonight", "aaj raat"):
        return b.isoformat()
    if t == "tomorrow":
        return (b + _dt.timedelta(days=1)).isoformat()
    if t == "yesterday":
        return (b - _dt.timedelta(days=1)).isoformat()
    if t in WEEKDAY:
        return (b + _dt.timedelta(days=(WEEKDAY[t] - b.weekday()) % 7)).isoformat()
    m = re.fullmatch(r"(\w+) tareekh", t)
    if m:
        n = NUMBERS.get(m.group(1)) or (int(m.group(1)) if m.group(1).isdigit() else 0)
        if 1 <= n <= 31:
            y, mo = (b.year, b.month) if n >= b.day else _months(b, 1)
            d = _day(y, mo, n)
            return d.isoformat() if d else None
    m = re.fullmatch(r"(agle|next|pichle|last|is|this) (mahine|month|saal|year)", t)
    if m:
        step = 1 if m.group(1) in ("agle", "next") else -1 if m.group(1) in ("pichle", "last") else 0
        if m.group(2) in ("mahine", "month"):
            y, mo = _months(b, step)
            return f"{y:04d}-{mo:02d}"
        return f"{b.year + step:04d}"
    return None


def date_name(iso: str) -> str:
    try:
        if len(iso) == 10:
            return _dt.date.fromisoformat(iso).strftime("%-d %b %Y")
        if len(iso) == 7:
            return _dt.date.fromisoformat(iso + "-01").strftime("%b %Y")
    except ValueError:
        pass
    return iso


# --------------------------------------------------------------------------- #
# one recording's graph from its lines and metadata
# --------------------------------------------------------------------------- #
class Context:
    """What builds share: the people (named voices), the names the graph knows, bans, stop words, DBpedia."""

    def __init__(self, people: Dict[str, Tuple[int, str]], known: Dict[str, Tuple[int, str, str]], bans: Set[str],
                 stop: frozenset, dbp=None):
        self.people, self.known, self.bans, self.stop, self.dbp = people, known, bans, stop, dbp
        names = sorted({n for _, n in people.values()}, key=len, reverse=True)
        self.people_names = names
        self.known_words = max([len(k.split()) for k in known] or [0])
        self.link_down = False


async def context(store, dbp=None) -> Context:
    from . import stopwords as SW
    await ensure(store)
    people: Dict[str, Tuple[int, str]] = {}
    for v in await store._all("SELECT id, name FROM voices WHERE COALESCE(auto, 0) = 0"):
        k = key(v["name"])
        if k:
            people[k] = (v["id"], v["name"])
    for a in await store._all("SELECT a.key, e.voice_id, v.name FROM kg_aliases a JOIN kg_entities e ON e.id = a.entity_id "
                              "JOIN voices v ON v.id = e.voice_id WHERE COALESCE(v.auto, 0) = 0"):
        people.setdefault(a["key"], (a["voice_id"], a["name"]))
    known: Dict[str, Tuple[int, str, str]] = {}
    for e in await store._all("SELECT id, name, type, key FROM kg_entities WHERE hidden = 0 AND voice_id IS NULL "
                              "AND type NOT IN ('Date') AND (kept = 1 OR uri IS NOT NULL OR origin = 'llm' OR "
                              "id IN (SELECT entity_id FROM kg_evidence GROUP BY entity_id HAVING COUNT(DISTINCT media_id) > 1))"):
        known[e["key"]] = (e["id"], e["name"], e["type"])
    bans = {r["key"] for r in await store._all("SELECT key FROM kg_bans")}
    return Context(people, known, bans, SW.words("graph"), dbp)


def _digest(segs: Sequence[Dict[str, Any]], meta: Dict[str, Any]) -> str:
    h = hashlib.sha1()
    for s in segs:
        h.update(f"{s['idx']}|{s.get('speaker') or ''}|{s['text']}\n".encode())
    h.update(json.dumps(meta, sort_keys=True, default=str).encode())
    return h.hexdigest()[:20]


async def _metadata(store, media_id: int, m: Dict[str, Any]) -> List[Dict[str, Any]]:
    """Names in the recording's metadata: its date, place, subjects, tags, the people of its description and your
    person / date / place fields: [{name, type, value, how, quote}]."""
    out: List[Dict[str, Any]] = []
    if m.get("dated"):
        iso = _dt.datetime.fromtimestamp(m["dated"]).date().isoformat()
        out.append({"name": date_name(iso), "type": "Date", "value": iso, "how": "recorded on", "quote": "Recorded " + iso})
    try:
        d = json.loads(m.get("descriptive") or "{}")
    except ValueError:
        d = {}
    for p in d.get("people") or []:
        if isinstance(p, dict) and p.get("name"):
            out.append({"name": str(p["name"]), "type": "Person", "how": p.get("role") if p.get("role") in ("creator", "contributor") else "about",
                        "quote": f"{(p.get('role') or 'person').capitalize()}: {p['name']}"})
    for sub in d.get("subjects") or []:
        if isinstance(sub, str) and sub.strip():
            out.append({"name": sub.strip(), "type": "Concept", "how": "about", "quote": f"Subject: {sub.strip()}"})
    for x in d.get("dcterms") or []:
        term, value = (x or {}).get("term"), str((x or {}).get("value") or "").strip()
        if not value:
            continue
        if term in ("spatial", "coverage"):
            out.append({"name": value, "type": "Location", "how": "recorded at", "quote": f"dcterms:{term}: {value}"})
        elif term == "subject":
            out.append({"name": value, "type": "Concept", "how": "about", "quote": f"dcterms:subject: {value}"})
        elif term in ("created", "date"):
            iso = resolve_date(value, None)
            if iso:
                out.append({"name": date_name(iso), "type": "Date", "value": iso, "how": "recorded on",
                            "quote": f"dcterms:{term}: {value}"})
    for f in await store._all("SELECT f.name, f.label, f.type, v.value FROM field_values v JOIN fields f ON "
                              "f.id = v.field_id WHERE v.media_id = ?", (media_id,)):
        try:
            val = json.loads(f["value"]) if isinstance(f["value"], str) else f["value"]
        except ValueError:
            val = f["value"]
        label = f["label"] or f["name"]
        vals = val if isinstance(val, list) else [val]
        for v in vals:
            if v in (None, "", True, False):
                continue
            v = str(v).strip()
            if f["type"] == "person":
                out.append({"name": v, "type": "Person", "how": "about", "quote": f"{label}: {v}"})
            elif f["type"] == "date":
                iso = resolve_date(v[:10], None)
                if iso:
                    out.append({"name": date_name(iso), "type": "Date", "value": iso, "how": "dated", "quote": f"{label}: {v}"})
            elif f["type"] == "tags":
                out.append({"name": v, "type": "Concept", "how": "about", "quote": f"{label}: {v}"})
            elif f["type"] in ("text", "choice") and PLACE_FIELD.search(f"{f['name']} {label}"):
                out.append({"name": v, "type": "Location", "how": "recorded at", "quote": f"{label}: {v}"})
    return out


def _found_in_line(text: str, ctx: Context) -> List[Dict[str, Any]]:
    """What one line names: [{a, b, name, type, how}] (no overlaps)."""
    found: List[Dict[str, Any]] = []
    taken: List[Tuple[int, int]] = []
    for m in L.mentions(text, ctx.people_names):
        if m["kind"] in ("number", "money", "phone", "email", "link", "time"):
            taken.append((m["start"], m["end"]))
            continue
        typ = KIND_TYPE.get(m["kind"])
        if not typ:
            continue
        name = m["text"]
        if typ == "Date" and name.lower() in L.MONTHS.split("|") and not name[:1].isupper():
            continue  # "may", "mar": a word, not a month
        if typ in ("Person", "Location", "Event") and name.islower():
            name = name.title()
        found.append({"a": m["start"], "b": m["end"], "name": name, "type": typ,
                      "how": "family" if m["kind"] == "family" else "mention"})
        taken.append((m["start"], m["end"]))
    if ctx.known:  # names the graph already knows (looked up a few words at a time)
        toks = [(m.start(), m.end()) for m in re.finditer(r"\w+", text)]
        i = 0
        while i < len(toks):
            hit_n = 0
            for n in range(min(ctx.known_words, len(toks) - i), 0, -1):
                a, b = toks[i][0], toks[i + n - 1][1]
                if any(a < y and x < b for x, y in taken):
                    continue
                hit = ctx.known.get(key(text[a:b]))
                if hit and len(text[a:b]) >= 3:
                    found.append({"a": a, "b": b, "name": text[a:b], "type": hit[2], "how": "mention"})
                    taken.append((a, b))
                    hit_n = n
                    break
            i += hit_n or 1
    for a, b, name in capitalised(text, taken, ctx.stop):
        found.append({"a": a, "b": b, "name": name, "type": "Other", "how": "mention"})
        taken.append((a, b))
    return sorted(found, key=lambda f: f["a"])


class _Resolver:
    """Names to entity ids: the same DBpedia resource, then the same name (or alias) of a type that fits, then new."""

    def __init__(self, store, ctx: Context):
        self.store, self.ctx = store, ctx
        self.cache: Dict[Tuple[str, str, str], int] = {}
        self.created: List[int] = []

    async def entity(self, name: str, typ: str, value: Optional[str] = None, uri: Optional[str] = None,
                     origin: str = "rules", media_id: Optional[int] = None, how: str = "") -> Optional[int]:
        db = self.store
        name = re.sub(r"\s+", " ", name).strip(" '\"’,.;:-")
        if typ == "Date":
            if value:
                k = "date " + value
            else:
                k = "date " + key(name) + (f" @{media_id}" if media_id else "")
        else:
            k = key(name)
        if not k or k in self.ctx.bans or (typ != "Date" and (len(k) < 2 or k in self.ctx.stop or k.isdigit())):
            return None
        ck = (k, typ if typ in ("Date",) else "", uri or "")
        if ck in self.cache:
            return self.cache[ck]
        eid = None
        if typ == "Person" and k in self.ctx.people:
            vid, vname = self.ctx.people[k]
            row = await db._one("SELECT id FROM kg_entities WHERE voice_id = ? ORDER BY id LIMIT 1", (vid,))
            if row:
                eid = row["id"]
            else:
                eid = await self._new(vname, "Person", key(vname), None, None, origin, voice_id=vid)
                if key(vname) != k:
                    await self._alias(eid, name, "said")
        if eid is None and uri:
            row = await db._one("SELECT id FROM kg_entities WHERE uri = ? ORDER BY id LIMIT 1", (uri,))
            eid = row["id"] if row else None
        if eid is None:
            rows = await db._all("SELECT id, type, voice_id FROM kg_entities WHERE key = ? UNION "
                                 "SELECT e.id, e.type, e.voice_id FROM kg_aliases a JOIN kg_entities e ON e.id = a.entity_id "
                                 "WHERE a.key = ?", (k, k))
            if typ == "Date":
                rows = [r for r in rows if r["type"] == "Date"]
            else:
                rows = [r for r in rows if r["type"] != "Date"]
            same = [r for r in rows if r["type"] == typ]
            loose = [r for r in rows if r["type"] in ("Other", "Concept") or typ in ("Other", "Concept")]
            pick = (same or loose or [])
            if pick:
                eid = min(pick, key=lambda r: (r["voice_id"] is None, r["id"]))["id"]
                if typ not in ("Other", "Concept"):  # a name first seen untyped gets its type
                    await db.db.execute("UPDATE kg_entities SET type = ?, updated = ? WHERE id = ? AND type IN ('Other', 'Concept') "
                                        "AND kept = 0", (typ, now(), eid))
        if eid is None:
            shown = date_name(value) if typ == "Date" and value else name
            eid = await self._new(shown, typ, k, value, uri, origin)
            if typ == "Date" and value and key(name) != key(shown):
                await self._alias(eid, name, "said")
        self.cache[ck] = eid
        return eid

    async def _new(self, name: str, typ: str, k: str, value: Optional[str], uri: Optional[str], origin: str,
                   voice_id: Optional[int] = None) -> int:
        t = now()
        cur = await self.store.db.execute(
            "INSERT INTO kg_entities(name, type, key, value, uri, voice_id, origin, created, updated) "
            "VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)", (name, typ, k, value, uri, voice_id, origin, t, t))
        self.created.append(cur.lastrowid)
        return cur.lastrowid

    async def _alias(self, eid: int, alias: str, origin: str) -> None:
        k = key(alias)
        if k:
            await self.store.db.execute("INSERT OR IGNORE INTO kg_aliases(entity_id, alias, key, origin) VALUES (?, ?, ?, ?)",
                                        (eid, alias, k, origin))


async def relation(store, src: int, dst: int, typ: str, origin: str, description: Optional[str] = None,
                   undirected: bool = False) -> int:
    """A link, kept the way its kind says: a reverse kind turned round into the kind it's kept as, a two-way kind
    once whichever way it was said (graph_links)."""
    from . import graph_links as GLK
    typ, swap, both = await GLK.canonical(store, typ)
    if swap:
        src, dst = dst, src
    if (undirected or both) and src > dst:
        src, dst = dst, src
    if both:
        row = await store._one("SELECT id, origin, description FROM kg_relations WHERE type = ? AND ((src = ? AND "
                               "dst = ?) OR (src = ? AND dst = ?))", (typ, src, dst, dst, src))
    else:
        row = await store._one("SELECT id, origin, description FROM kg_relations WHERE src = ? AND dst = ? AND type = ?",
                               (src, dst, typ))
    if row:
        if description and not row["description"]:
            await store.db.execute("UPDATE kg_relations SET description = ?, updated = ? WHERE id = ?",
                                   (description, now(), row["id"]))
        return row["id"]
    t = now()
    cur = await store.db.execute("INSERT INTO kg_relations(src, dst, type, description, origin, created, updated) "
                                 "VALUES (?, ?, ?, ?, ?, ?, ?)", (src, dst, typ, description, origin, t, t))
    return cur.lastrowid


async def _tidy(store, entity_ids: Iterable[int]) -> int:
    """Entities left with nothing that says them (and none of yours: notes, edits, a voice) go, with their relations;
    relations from rules left without evidence go."""
    ids = sorted(set(entity_ids))
    gone = 0
    for i in range(0, len(ids), 500):
        part = ids[i:i + 500]
        marks = ",".join("?" * len(part))
        rows = await store._all(
            f"SELECT e.id FROM kg_entities e WHERE e.id IN ({marks}) AND e.kept = 0 AND e.voice_id IS NULL AND "
            f"COALESCE(e.notes, '') = '' AND NOT EXISTS (SELECT 1 FROM kg_evidence v WHERE v.entity_id = e.id)", part)
        if rows:
            dead = [r["id"] for r in rows]
            await store.db.execute(f"DELETE FROM kg_entities WHERE id IN ({','.join('?' * len(dead))})", dead)
            gone += len(dead)
    await store.db.execute("DELETE FROM kg_relations WHERE origin IN ('rules', 'llm') AND NOT EXISTS "
                           "(SELECT 1 FROM kg_evidence v WHERE v.relation_id = kg_relations.id)")
    return gone


async def build_file(store, media_id: int, ctx: Optional[Context] = None, force: bool = False,
                     cfg: Any = None) -> Dict[str, Any]:
    """One recording's graph from words and rules (+ DBpedia, + its metadata): replaces what rules found there
    before; what AI found (refine) and your edits stay."""
    ctx = ctx or await context(store)
    m = await store._one("SELECT m.id, m.name, m.title, m.dated, m.descriptive, r.language FROM media m LEFT JOIN "
                         "results r ON r.media_id = m.id WHERE m.id = ?", (media_id,))
    if not m:
        raise LookupError("no such recording")
    segs = await store._all("SELECT idx, t0, t1, speaker, text FROM segments WHERE media_id = ? ORDER BY idx", (media_id,))
    meta = await _metadata(store, media_id, m)
    digest = _digest(segs, {"meta": meta, "people": sorted(ctx.people), "bans": len(ctx.bans)})
    have = await store._one("SELECT digest, dirty FROM kg_files WHERE media_id = ?", (media_id,))
    if have and have["digest"] == digest and not force:
        await store.db.execute("UPDATE kg_files SET dirty = 0 WHERE media_id = ?", (media_id,))
        await store.db.commit()
        return {"media_id": media_id, "skipped": True}
    before = {r["entity_id"] for r in await store._all(
        "SELECT DISTINCT entity_id FROM kg_evidence WHERE media_id = ? AND entity_id IS NOT NULL", (media_id,))}
    res = _Resolver(store, ctx)
    found: List[Tuple[Dict[str, Any], Dict[str, Any]]] = []  # (line, thing)
    for s in segs:
        for f in _found_in_line(s["text"] or "", ctx):
            found.append((s, f))
    # DBpedia Spotlight on the text (graph_dbpedia: text): more names, linked
    spots: Dict[Tuple[int, int], Dict[str, Any]] = {}
    dbp = ctx.dbp
    if dbp is not None and dbp.mode == "text" and not ctx.link_down and segs:
        try:
            spots = await asyncio.to_thread(_spot_lines, dbp, segs)
        except LinkDown:
            ctx.link_down = True
    seen_spans = {(s["idx"], f["a"], f["b"]) for s, f in found}
    by_idx = {s["idx"]: s for s in segs}
    for (idx, a), sp in spots.items():
        s = by_idx[idx]
        b = a + len(sp["surface"])
        if any(i == idx and a < y and x < b for i, x, y in seen_spans):
            # a name the rules found too: the link and type
            for s2, f in found:
                if s2["idx"] == idx and f["a"] < b and a < f["b"]:
                    f.setdefault("uri", sp["uri"])
                    if f["type"] == "Other" and sp["type"]:
                        f["type"] = sp["type"]
            continue
        if not sp["type"] and not sp["surface"][:1].isupper():
            continue  # an untyped common word ("budget"): not a name
        found.append((s, {"a": a, "b": b, "name": sp["surface"], "type": sp["type"] or "Concept", "how": "mention",
                          "uri": sp["uri"], "origin": "dbpedia"}))
    await store.db.execute("DELETE FROM kg_evidence WHERE media_id = ? AND origin IN ('rules', 'dbpedia', 'metadata')",
                           (media_id,))
    t = now()
    rows: List[tuple] = []
    per_line: Dict[int, List[int]] = {}
    for s, f in found:
        value = resolve_date(f["name"], m["dated"]) if f["type"] == "Date" else None
        if f["type"] == "Date" and value is None and not re.search(r"\d|tareekh", f["name"], re.I):
            continue  # "agle hafte", "kal": a when that can't be pinned down isn't a date to link
        eid = await res.entity(f["name"], f["type"], value, f.get("uri"), f.get("origin", "rules"), media_id)
        if eid is None:
            continue
        tt = s["t0"]
        if s["t0"] is not None and s["t1"] is not None and s["text"]:
            tt = round(s["t0"] + (s["t1"] - s["t0"]) * f["a"] / max(1, len(s["text"])), 3)
        rows.append((media_id, eid, None, s["idx"], f["a"], f["b"], tt, f["name"], s["speaker"],
                     f.get("origin", "rules"), f["how"], t))
        if eid not in per_line.setdefault(s["idx"], []):
            per_line[s["idx"]].append(eid)
    for x in meta:
        eid = await res.entity(x["name"], x["type"], x.get("value"), None, "metadata", media_id)
        if eid is not None:
            rows.append((media_id, eid, None, -1, None, None, None, x["quote"], None, "metadata", x["how"], t))
    await store.db.executemany(
        "INSERT INTO kg_evidence(media_id, entity_id, relation_id, idx, a, b, t, quote, speaker, origin, how, created) "
        "VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)", rows)
    # things named together in a line: "mentioned with"
    rel_rows = []
    for idx, ents in per_line.items():
        ents = ents[:6]
        s = by_idx[idx]
        for i in range(len(ents)):
            for j in range(i + 1, len(ents)):
                rid = await relation(store, ents[i], ents[j], "mentioned with", "rules", undirected=True)
                rel_rows.append((media_id, None, rid, idx, None, None, s["t0"], (s["text"] or "")[:280], s["speaker"],
                                 "rules", "together", t))
    await store.db.executemany(
        "INSERT INTO kg_evidence(media_id, entity_id, relation_id, idx, a, b, t, quote, speaker, origin, how, created) "
        "VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)", rel_rows)
    gone = await _tidy(store, before)
    ents = len({r[1] for r in rows})
    await store.db.execute(
        "INSERT INTO kg_files(media_id, digest, built, entities, relations, dirty, error) VALUES (?, ?, ?, ?, ?, 0, NULL) "
        "ON CONFLICT(media_id) DO UPDATE SET digest = excluded.digest, built = excluded.built, entities = excluded.entities, "
        "relations = excluded.relations, dirty = 0, error = NULL, tries = NULL, error_at = NULL",
        (media_id, digest, t, ents, len(rel_rows)))
    await store.db.commit()
    linked = 0
    if dbp is not None and dbp.mode in ("names", "text") and not ctx.link_down:
        linked = await link_pending(store, dbp, [r[1] for r in rows], ctx)
    return {"media_id": media_id, "entities": ents, "relations": len(rel_rows), "removed": gone, "linked": linked,
            "new": len(res.created)}


def _spot_lines(dbp, segs: Sequence[Dict[str, Any]]) -> Dict[Tuple[int, int], Dict[str, Any]]:
    """Spotlight over the lines in pieces of about 3000 characters: (line, offset) -> the spot."""
    out: Dict[Tuple[int, int], Dict[str, Any]] = {}
    piece: List[Dict[str, Any]] = []
    size = 0

    def send(lines_: List[Dict[str, Any]]) -> None:
        starts, text, at = [], [], 0
        for s in lines_:
            starts.append((at, s["idx"], len(s["text"] or "")))
            text.append(s["text"] or "")
            at += len(s["text"] or "") + 1
        for sp in dbp.spot("\n".join(text)):
            for a0, idx, n in starts:
                if a0 <= sp["offset"] < a0 + n + 1:
                    if sp["offset"] - a0 + len(sp["surface"]) <= n:
                        out[(idx, sp["offset"] - a0)] = sp
                    break
    for s in segs:
        n = len(s["text"] or "")
        if piece and size + n > 3000:
            send(piece)
            piece, size = [], 0
        piece.append(s)
        size += n + 1
    if piece:
        send(piece)
    return out


async def link_pending(store, dbp, entity_ids: Optional[Sequence[int]] = None, ctx: Optional[Context] = None,
                       limit: int = 200) -> int:
    """Entities not yet tried against DBpedia (by name: Lookup), linked when one resource is called exactly that and
    its type fits. A first name of a person (or one of the voices) isn't linked: it's someone you know."""
    if dbp is None or dbp.mode == "off":
        return 0
    where = "link_state IS NULL AND uri IS NULL AND voice_id IS NULL AND kept = 0 AND type != 'Date'"
    args: List[Any] = []
    if entity_ids is not None:
        ids = sorted(set(entity_ids))
        if not ids:
            return 0
        where += " AND id IN (SELECT value FROM json_each(?))"
        args.append(json.dumps(ids))
    rows = await store._all(f"SELECT id, name, type FROM kg_entities WHERE {where} LIMIT ?", (*args, limit))
    # asked first, written after: no write lock is held while DBpedia answers
    answers: List[Tuple[Dict[str, Any], Optional[Dict[str, Any]], str]] = []
    for e in rows:
        if e["type"] == "Person" and len(e["name"].split()) < 2:
            answers.append((e, None, "personal"))
            continue
        try:
            best = await asyncio.to_thread(dbp.best, e["name"], e["type"] if e["type"] in LINKABLE | {"Person"} else None)
        except LinkDown:
            if ctx is not None:
                ctx.link_down = True
            break
        answers.append((e, best, "linked" if best else "unlinked"))
    linked = 0
    same: List[Tuple[int, int]] = []
    for e, best, state in answers:
        if not await store._one("SELECT 1 FROM kg_entities WHERE id = ? AND link_state IS NULL", (e["id"],)):
            continue  # changed meanwhile (merged, removed, linked by hand)
        if not best:
            await store.db.execute("UPDATE kg_entities SET link_state = ? WHERE id = ?", (state, e["id"]))
            continue
        other = await store._one("SELECT id FROM kg_entities WHERE uri = ? AND id != ? ORDER BY id LIMIT 1",
                                 (best["uri"], e["id"]))
        typ = best["type"] if e["type"] in ("Other", "Concept") and best["type"] else e["type"]
        await store.db.execute("UPDATE kg_entities SET uri = ?, uri_types = ?, type = ?, link_state = 'linked', "
                               "link_score = ?, description = COALESCE(description, ?), updated = ? WHERE id = ?",
                               (best["uri"], ",".join(best["classes"]), typ, 1.0, best.get("comment") or None, now(), e["id"]))
        linked += 1
        if other:
            same.append((other["id"], e["id"]))
    await store.db.commit()
    for keep, gone in same:  # the same resource under another name: one entity
        if await store._one("SELECT 1 FROM kg_entities WHERE id = ?", (gone,)):
            await merge(store, keep, [gone], rule="same DBpedia resource")
    return linked


# --------------------------------------------------------------------------- #
# keeping up
# --------------------------------------------------------------------------- #
RETRY_READS = (600, 3600, 6 * 3600)  # a read that failed is tried again 10 min, an hour and 6 hours after


async def stale(store, limit: int = 50) -> List[int]:
    """Recordings with a transcript whose graph is missing or out of date - and ones whose read failed, once their
    wait is over (RETRY_READS: three more tries; then they wait for a change, or Read again)."""
    await ensure(store)
    w1, w2, w3 = RETRY_READS
    return [r["id"] for r in await store._all(
        "SELECT m.id FROM media m JOIN results r ON r.media_id = m.id LEFT JOIN kg_files k ON k.media_id = m.id "
        f"WHERE r.kind IN ('ok', 'english') AND m.id NOT IN {MUSIC} AND (k.media_id IS NULL OR k.dirty = 1 OR (k.error IS NOT NULL AND "
        "COALESCE(k.tries, 1) <= ? AND COALESCE(k.error_at, 0) < ? - CASE COALESCE(k.tries, 1) WHEN 1 THEN ? "
        "WHEN 2 THEN ? ELSE ? END)) AND "
        "EXISTS (SELECT 1 FROM segments s WHERE s.media_id = m.id) ORDER BY k.error IS NOT NULL, m.id LIMIT ?",
        (len(RETRY_READS), time.time(), w1, w2, w3, limit))]


async def _people_changed(store) -> None:
    """Voices named (or renamed) since the last build: the recordings that say those names are built again."""
    names = sorted(r["name"] for r in await store._all("SELECT name FROM voices WHERE COALESCE(auto, 0) = 0"))
    sig = hashlib.sha1("\n".join(names).encode()).hexdigest()[:16]
    row = await store._one("SELECT value FROM kg_meta WHERE key = 'people'")
    if row and row["value"] == sig:
        return
    if row:
        try:
            old = set(json.loads((await store._one("SELECT value FROM kg_meta WHERE key = 'people_names'") or {}).get("value") or "[]"))
        except ValueError:
            old = set()
        for n in set(names) - old:
            words = [w for w in re.findall(r"\w+", n) if len(w) > 1]
            if not words:
                continue
            q = " ".join(f'"{w}"' for w in words)
            try:
                await store.db.execute(
                    "UPDATE kg_files SET dirty = 1 WHERE media_id IN (SELECT s.media_id FROM segments_fts f JOIN "
                    "segments s ON s.id = f.rowid WHERE segments_fts MATCH ?)", (q,))
            except Exception:
                await store.db.execute("UPDATE kg_files SET dirty = 1")
    await store.db.execute("INSERT OR REPLACE INTO kg_meta(key, value) VALUES ('people', ?)", (sig,))
    await store.db.execute("INSERT OR REPLACE INTO kg_meta(key, value) VALUES ('people_names', ?)", (json.dumps(names),))
    await store.db.commit()


async def catch_up(store, cfg: Any = None, dbp=None, limit: int = 25, ids: Optional[Sequence[int]] = None,
                   force: bool = False, progress: Optional[Callable[[Dict[str, Any]], None]] = None) -> Dict[str, Any]:
    """Build the graphs that are missing or out of date (or the ones given), then link what's still unlinked."""
    await ensure(store)
    if ids is None:
        await _people_changed(store)
        ids = await stale(store, limit)
    if not ids:  # nothing to build: only what's still to link (and nothing at all to read when there's none)
        none = {"built": 0, "unchanged": 0, "failed": 0, "linked": 0, "dbpedia_down": False}
        if dbp is None or dbp.mode == "off" or not await store._one(
                "SELECT 1 FROM kg_entities WHERE link_state IS NULL AND uri IS NULL AND voice_id IS NULL AND kept = 0 "
                "AND type != 'Date' LIMIT 1"):
            return none
        quiet = Context({}, {}, set(), frozenset(), dbp)
        none["linked"] = await link_pending(store, dbp, None, quiet, limit=50)
        none["dbpedia_down"] = quiet.link_down
        return none
    ctx = await context(store, dbp)
    done, skipped, failed = 0, 0, 0
    for i, mid in enumerate(ids):
        try:
            r = await build_file(store, mid, ctx, force=force, cfg=cfg)
            skipped += 1 if r.get("skipped") else 0
            done += 0 if r.get("skipped") else 1
        except LookupError:
            continue
        except Exception as e:  # one recording's trouble doesn't stop the rest
            failed += 1
            try:
                await store.db.rollback()
            except Exception:
                pass
            await store.db.execute(
                "INSERT INTO kg_files(media_id, error, dirty, tries, error_at) VALUES (?, ?, 0, 1, ?) ON CONFLICT(media_id) "
                "DO UPDATE SET error = excluded.error, dirty = 0, error_at = excluded.error_at, "
                "tries = CASE WHEN kg_files.error IS NULL THEN 1 ELSE COALESCE(kg_files.tries, 1) + 1 END",
                (mid, f"{type(e).__name__}: {e}", time.time()))
            await store.db.commit()
        if progress:
            progress({"type": "progress", "done": i + 1, "total": len(ids)})
    linked = 0
    if dbp is not None and dbp.mode != "off" and not ctx.link_down:
        linked = await link_pending(store, dbp, None, ctx, limit=50)
    return {"built": done, "unchanged": skipped, "failed": failed, "linked": linked, "dbpedia_down": ctx.link_down}


# --------------------------------------------------------------------------- #
# views
# --------------------------------------------------------------------------- #
def _in(col: str, media: Optional[Sequence[int]]) -> Tuple[str, List[Any]]:
    if media is None:
        return "1", []
    return f"{col} IN (SELECT value FROM json_each(?))", [json.dumps(list(media))]


async def scope_media(store, scope: str, ref: Any = None, date_from: Optional[float] = None,
                      date_to: Optional[float] = None) -> Optional[List[int]]:
    from . import collect as K
    if scope == "file":
        ids: Optional[List[int]] = [int(ref)]
    elif scope == "collection":
        cid = await K.resolve(store, ref)
        await K.ensure_fresh(store, cid)
        ids = await K.member_ids(store, cid)
    elif scope in ("voice", "person"):
        vid = await voice_id(store, ref)
        ids = [r["media_id"] for r in await store._all(
            "SELECT media_id FROM speakers WHERE voice_id = ? UNION SELECT v.media_id FROM kg_evidence v JOIN kg_entities e "
            "ON e.id = v.entity_id WHERE e.voice_id = ?", (vid, vid))]
    else:
        ids = None
    if date_from is not None or date_to is not None:
        lo, hi = date_from or 0, date_to or 1e12
        where, args = _in("id", ids)
        ids = [r["id"] for r in await store._all(f"SELECT id FROM media WHERE {where} AND dated BETWEEN ? AND ?",
                                                 (*args, lo, hi))]
    return ids


async def voice_id(store, ref: Any) -> int:
    if isinstance(ref, int) or (isinstance(ref, str) and ref.isdigit()):
        row = await store._one("SELECT id FROM voices WHERE id = ?", (int(ref),))
    else:
        row = await store._one("SELECT id FROM voices WHERE name = ? COLLATE NOCASE", (str(ref),))
    if not row:
        raise LookupError(f"no voice {ref!r}")
    return row["id"]


def _stem(name: str) -> str:
    return (name or "").rsplit(".", 1)[0]


# The map's view rules (rules=True): what's left out, each counted under the first rule that catches it.
TYPE_WORDS = {"entity", "concept", "person", "organization", "organisation", "location", "place", "product", "tool",
              "product/tool", "project", "event", "document", "node", "people", "thing", "date", "recording", "voice",
              "speaker", "other", "unknown", "idea", "occasion", "name"}
CALENDAR = {"monday", "tuesday", "wednesday", "thursday", "friday", "saturday", "sunday", "january", "february",
            "march", "april", "may", "june", "july", "august", "september", "october", "november", "december",
            "peer", "pir", "somvar", "mangal", "budh", "jumeraat", "jumerat", "jumma", "juma", "hafta", "itwar",
            "itwaar", "ithwar"}
RULES = ("recordings", "owner", "listed", "type_words", "calendar", "short", "min_recs")
REC_IDS_MAX = 400   # recording ids sent per node (for "in this recording" and shared recordings)


def owner_key(name: str) -> str:
    return re.sub(r"[^\w]+|_", "", (name or "").lower())


async def hidden_names(store) -> List[str]:
    await ensure(store)
    row = await store._one("SELECT value FROM kg_meta WHERE key = 'hidden_names'")
    try:
        names = json.loads(row["value"]) if row else []
    except ValueError:
        names = []
    return [str(n) for n in names if str(n).strip()]


async def set_hidden_names(store, names: Sequence[str]) -> List[str]:
    keep = sorted({str(n).strip() for n in names if str(n).strip()}, key=str.lower)
    await store.db.execute("INSERT INTO kg_meta(key, value) VALUES ('hidden_names', ?) ON CONFLICT(key) DO UPDATE SET "
                           "value = excluded.value", (json.dumps(keep),))
    await store.db.commit()
    return keep


async def frequent(store, share: float = 0.25, limit: int = 300) -> Dict[str, Any]:
    """Names said in more than `share` of the recordings in the graph: candidates to hide (they link to everything and
    say little). Nothing is hidden until you tick it."""
    await ensure(store)
    total = (await store._one("SELECT COUNT(*) AS n FROM kg_files WHERE error IS NULL"))["n"] or 0
    floor = max(2, int(total * share) + 1)
    rows = await store._all(
        "SELECT e.id, e.name, e.type, e.voice_id, COUNT(DISTINCT v.media_id) AS recs FROM kg_evidence v JOIN kg_entities e "
        "ON e.id = v.entity_id WHERE e.hidden = 0 GROUP BY e.id HAVING recs >= ? ORDER BY recs DESC, e.name LIMIT ?",
        (floor, limit))
    voices = await store._all(
        "SELECT v.id, v.name, COUNT(DISTINCT s.media_id) AS recs FROM voices v JOIN speakers s ON s.voice_id = v.id "
        "GROUP BY v.id HAVING recs >= ? ORDER BY recs DESC LIMIT ?", (floor, limit))
    names = {n.lower() for n in await hidden_names(store)}
    out = [{"id": f"v{r['voice_id']}" if r["voice_id"] else f"e{r['id']}", "name": r["name"], "type": r["type"],
            "recs": r["recs"], "hidden": r["name"].strip().lower() in names} for r in rows]
    seen = {o["id"] for o in out}
    out += [{"id": f"v{r['id']}", "name": r["name"], "type": "Person", "recs": r["recs"],
             "hidden": r["name"].strip().lower() in names} for r in voices if f"v{r['id']}" not in seen]
    out.sort(key=lambda o: (-o["recs"], o["name"].lower()))
    return {"recordings": total, "share": share, "entities": out[:limit], "hidden_names": sorted(names)}


async def view(store, scope: str = "all", ref: Any = None, min_links: Optional[int] = None,
               types: Optional[Sequence[str]] = None, q: str = "", limit: int = 300, recordings: Optional[bool] = None,
               hidden: bool = False, date_from: Optional[float] = None, date_to: Optional[float] = None,
               rules: bool = False, min_recs: Optional[int] = None, hide: Optional[Dict[str, bool]] = None,
               owner_names: Sequence[str] = (), group_level: int = 0) -> Dict[str, Any]:
    """The graph in a scope: {nodes, edges, stats}. Nodes: voices (v<id>: a person, or a voice not named yet),
    speakers without a voice (s<recording>:<label>), what's mentioned (e<id>; a person who is one of the voices is
    that voice's node), recordings (m<id>, when shown). Edges: talked with, mentioned, relations, metadata.

    Each node carries the recordings it's in (recs, rec_ids) and their first and last dates. With rules, what's
    left out is counted by the first rule that catches it (RULES): recordings unless shown, your own names, names
    you ticked as too frequent, type words used as names, days and months, 1-2 letter names, and what's in fewer
    than min_recs recordings (named people always show)."""
    await ensure(store)
    group_nodes: Optional[Set[str]] = None
    if scope == "group":  # one group (community): its members, over everything
        group_nodes = {r["node"] for r in await store._all("SELECT node FROM kg_group_members WHERE group_id = ?",
                                                           (int(ref),))}
        if not group_nodes:
            raise LookupError("no such group")
        if recordings is None:
            recordings = any(n.startswith("m") for n in group_nodes)
        scope_for_media = "all"
    else:
        scope_for_media = scope
    media = await scope_media(store, scope_for_media, ref, date_from, date_to)
    focus: Optional[str] = None
    if scope in ("voice", "person"):
        focus = f"v{await voice_id(store, ref)}"
    if min_links is None:
        min_links = 0 if rules else (2 if scope == "all" else 1)
    if min_recs is None:
        min_recs = 2 if scope == "all" else 1
    if recordings is None:
        recordings = scope == "file" or (media is not None and len(media) <= 40 and scope == "collection")
    nodes: Dict[str, Dict[str, Any]] = {}
    edges: Dict[Tuple[str, str, str, str], Dict[str, Any]] = {}
    recs_of: Dict[str, Set[int]] = {}

    def node(nid: str, **kw) -> Dict[str, Any]:
        n = nodes.get(nid)
        if n is None:
            n = nodes[nid] = {"id": nid, "weight": 0, **kw}
        return n

    def edge(a: str, b: str, kind: str, label: str, w: float = 1.0, undirected: bool = False, **kw) -> None:
        if a == b:
            return
        if undirected and a > b:
            a, b = b, a
        k = (a, b, kind, label)
        e = edges.get(k)
        if e is None:
            e = edges[k] = {"source": a, "target": b, "kind": kind, "label": label, "weight": 0.0, **kw}
            if undirected:
                e["both"] = True
        e["weight"] += w

    where, args = _in("sp.media_id", media)
    speakers = await store._all(
        f"SELECT sp.media_id, sp.label, sp.voice_id, v.name AS vname, COALESCE(v.auto, 0) AS auto, sp.seconds, "
        f"m.name AS mname, m.title, m.dated FROM speakers sp JOIN media m ON m.id = sp.media_id LEFT JOIN voices v ON "
        f"v.id = sp.voice_id WHERE {where}", args)
    who: Dict[Tuple[int, str], str] = {}
    in_media: Dict[int, List[str]] = {}
    dated: Dict[int, Optional[float]] = {}
    for s in speakers:
        if s["voice_id"]:
            nid = f"v{s['voice_id']}"
            node(nid, kind="voice", name=s["vname"], type="Person", named=not s["auto"], voice_id=s["voice_id"])
        else:
            nid = f"s{s['media_id']}:{s['label']}"
            node(nid, kind="speaker", name=f"{s['label']} in {s['title'] or _stem(s['mname'])}", type="Person",
                 named=False, media_id=s["media_id"])
        who[(s["media_id"], s["label"])] = nid
        recs_of.setdefault(nid, set()).add(s["media_id"])
        dated[s["media_id"]] = s["dated"]
        if nid not in in_media.setdefault(s["media_id"], []):
            in_media[s["media_id"]].append(nid)
    for mid, people in in_media.items():
        for i in range(len(people)):
            for j in range(i + 1, len(people)):
                edge(people[i], people[j], "talk", "talked with", 1.0, undirected=True)
    rec_rows = {}
    if recordings or rules:
        wm, am = _in("id", media)
        for r in await store._all(f"SELECT id, name, title, dated FROM media WHERE {wm} AND id IN "
                                  f"(SELECT media_id FROM kg_files UNION SELECT media_id FROM speakers)", am):
            rec_rows[r["id"]] = r
            dated[r["id"]] = r["dated"]
            node(f"m{r['id']}", kind="recording", name=r["title"] or _stem(r["name"]), type="Recording",
                 media_id=r["id"], dated=r["dated"])
            recs_of.setdefault(f"m{r['id']}", set()).add(r["id"])
        for mid, people in in_media.items():
            if recordings and mid in rec_rows:
                for p in people:
                    edge(p, f"m{mid}", "spoke", "spoke in", 1.0)
    we, ae = _in("ev.media_id", media)
    agg = await store._all(
        f"SELECT ev.entity_id, ev.media_id, ev.speaker, CASE WHEN ev.idx < 0 THEN ev.how END AS meta, COUNT(*) AS n "
        f"FROM kg_evidence ev WHERE ev.entity_id IS NOT NULL AND {we} GROUP BY 1, 2, 3, 4", ae)
    ent_ids = sorted({r["entity_id"] for r in agg})
    rels = await store._all(
        f"SELECT r.id, r.src, r.dst, r.type, r.origin, r.valid_from, r.valid_to, r.confidence, COUNT(ev.id) AS n FROM "
        f"kg_relations r JOIN kg_evidence ev ON ev.relation_id = r.id WHERE {we} AND (r.hidden = 0 OR ?) GROUP BY r.id",
        (*ae, int(hidden)))
    present = set(ent_ids)
    seen_rel = {r["id"] for r in rels}
    from . import graph_links as GLK
    both_ways = await GLK.two_way_types(store)
    for r in await store._all("SELECT id, src, dst, type, origin, valid_from, valid_to, confidence, 1 AS n FROM "
                              "kg_relations WHERE origin = 'yours' AND (hidden = 0 OR ?)", (int(hidden),)):
        if r["id"] not in seen_rel and (media is None or (r["src"] in present and r["dst"] in present)):
            rels.append(r)
    ent_ids = sorted(present | {r["src"] for r in rels} | {r["dst"] for r in rels})
    ents: Dict[int, Dict[str, Any]] = {}
    for i in range(0, len(ent_ids), 900):
        part = ent_ids[i:i + 900]
        for e in await store._all(
                f"SELECT e.id, e.name, e.type, e.voice_id, e.uri, e.hidden, e.value, v.name AS vname, "
                f"COALESCE(v.auto, 0) AS auto FROM kg_entities e LEFT JOIN voices v ON v.id = e.voice_id "
                f"WHERE e.id IN ({','.join('?' * len(part))})", part):
            ents[e["id"]] = e

    def ent_node(eid: int) -> Optional[str]:
        e = ents.get(eid)
        if not e or (e["hidden"] and not hidden):
            return None
        if e["voice_id"]:
            nid = f"v{e['voice_id']}"
            n = node(nid, kind="voice", name=e["vname"] or e["name"], type="Person", named=not e["auto"],
                     voice_id=e["voice_id"])
            n["entity_id"] = eid
            return nid
        nid = f"e{eid}"
        node(nid, kind="entity", name=e["name"], type=e["type"], entity_id=eid, uri=e["uri"], value=e["value"])
        return nid

    for r in agg:
        target = ent_node(r["entity_id"])
        if target is None:
            continue
        nodes[target]["mentions"] = nodes[target].get("mentions", 0) + r["n"]
        recs_of.setdefault(target, set()).add(r["media_id"])
        if r["meta"]:
            label = META_HOW.get(r["meta"], r["meta"])
            if recordings and r["media_id"] in rec_rows:
                edge(f"m{r['media_id']}", target, "meta", r["meta"], r["n"])
            else:
                for p in in_media.get(r["media_id"], []):
                    edge(p, target, "meta", label, r["n"])
            continue
        src = who.get((r["media_id"], r["speaker"] or ""))
        if src is None and recordings and r["media_id"] in rec_rows:
            src = f"m{r['media_id']}"
        if src is not None:
            edge(src, target, "mention", "mentioned", r["n"])
    for r in rels:
        a, b = ent_node(r["src"]), ent_node(r["dst"])
        if a and b:
            extra = {k: r[k] for k in ("valid_from", "valid_to", "confidence") if r.get(k) is not None}
            edge(a, b, "relation", r["type"], max(1, r["n"]), undirected=r["type"] in both_ways,
                 relation_id=r["id"], origin=r["origin"], **extra)
    # "maybe the same": the open possible duplicates among what's here (the strongest ones; a dashed line apiece)
    by_ent = {n["entity_id"]: nid for nid, n in nodes.items() if n.get("entity_id")}
    if len(by_ent) > 1:
        try:
            pairs = await store._all(
                "SELECT a, b, COALESCE(tier, '') AS tier, strength FROM kg_pairs WHERE state = 'open' "
                "AND (tier IN ('A', 'B') OR (tier IS NULL AND strength IN ('strong', 'possible'))) "
                "AND a IN (SELECT value FROM json_each(?)) AND b IN (SELECT value FROM json_each(?)) LIMIT 5000",
                (json.dumps(list(by_ent)), json.dumps(list(by_ent))))
        except Exception:
            pairs = []
        for p in pairs:
            na, nb = by_ent.get(p["a"]), by_ent.get(p["b"])
            if na and nb and na != nb:
                edge(na, nb, "same", "maybe the same", 1.0, undirected=True)
    missing = sorted({m for ms in recs_of.values() for m in ms} - set(dated))
    for i in range(0, len(missing), 900):
        for r in await store._all(f"SELECT id, dated FROM media WHERE id IN ({','.join('?' * len(missing[i:i + 900]))})",
                                  missing[i:i + 900]):
            dated[r["id"]] = r["dated"]
    for nid, n in nodes.items():
        ms = recs_of.get(nid, set())
        n["recs"] = len(ms)
        ds = sorted(d for d in (dated.get(m) for m in ms) if d)
        n["first"], n["last"] = (ds[0], ds[-1]) if ds else (None, None)
    total_nodes, total_edges = len(nodes), len(edges)
    neigh: Dict[str, Set[str]] = {n: set() for n in nodes}
    for e in edges.values():
        neigh[e["source"]].add(e["target"])
        neigh[e["target"]].add(e["source"])
        nodes[e["source"]]["weight"] += e["weight"]
        nodes[e["target"]]["weight"] += e["weight"]
    keep = set(nodes)
    counts = {k: 0 for k in RULES}
    if rules:
        hide = {**{k: True for k in ("owner", "listed", "type_words", "calendar", "short")}, **(hide or {})}
        owners = {owner_key(o) for o in owner_names if owner_key(o)}
        listed = {n.strip().lower() for n in await hidden_names(store)} if hide.get("listed") else set()

        def rule(n: Dict[str, Any]) -> Optional[str]:
            if n["kind"] == "recording":
                return None if recordings else "recordings"
            name = (n.get("name") or "").strip()
            low = name.lower()
            if hide.get("owner") and owners and owner_key(name) in owners:
                return "owner"
            if low in listed:
                return "listed"
            if hide.get("type_words") and low in TYPE_WORDS:
                return "type_words"
            if hide.get("calendar") and low in CALENDAR:
                return "calendar"
            if hide.get("short") and len(name) <= 2 and n["kind"] == "entity":
                return "short"
            if n["recs"] < min_recs and n["id"] != focus and not (n["kind"] == "voice" and n.get("named")):
                return "min_recs"
            return None
        for nid in list(keep):
            why = rule(nodes[nid])
            if why:
                counts[why] += 1
                keep.discard(nid)
    elif not recordings:
        keep = {n for n in keep if nodes[n]["kind"] != "recording"}
    if group_nodes is not None:
        keep &= group_nodes
    if types:
        want = set(types)
        keep = {n for n in keep if nodes[n]["type"] in want or (nodes[n]["kind"] in ("voice", "speaker") and
                                                                ("Voice" in want or "Person" in want))}
    if focus:
        keep &= neigh.get(focus, set()) | {focus}
    if min_links > 1:
        keep = {n for n in keep if len(neigh[n] & keep) >= min_links or n == focus or
                (nodes[n]["kind"] == "voice" and nodes[n].get("named"))}
    if q.strip():
        k = key(q)
        hit = {n for n in keep if k in key(nodes[n].get("name") or "")}
        keep &= hit | {m for h in hit for m in neigh[h]}
    capped = None
    if len(keep) > limit:
        capped = {"shown": limit, "total": len(keep)}
        ranked = sorted(keep, key=lambda n: (n != focus, -nodes[n]["weight"], n))
        keep = set(ranked[:limit])
    groups = await _groups_of(store, keep, group_level)
    out_nodes = []
    for n in sorted(keep):
        x = dict(nodes[n])
        x["links"] = len(neigh[n] & keep)
        x["group"] = groups.get(n)
        x["rec_ids"] = sorted(recs_of.get(n, set()))[:REC_IDS_MAX]
        out_nodes.append(x)
    out_edges = [e for e in edges.values() if e["source"] in keep and e["target"] in keep]
    shown_recs = sorted({m for n in keep for m in recs_of.get(n, set())})
    rec_list = []
    for i in range(0, min(len(shown_recs), 2000), 900):
        part = shown_recs[i:i + 900]
        rec_list += await store._all(f"SELECT id, COALESCE(title, name) AS title, name, dated FROM media WHERE id IN "
                                     f"({','.join('?' * len(part))})", part)
    for r in rec_list:
        r["title"] = r["title"] if r["title"] != r["name"] else _stem(r["name"])
        r.pop("name", None)
    rec_list.sort(key=lambda r: (-(r["dated"] or 0), r["title"]))
    built = await store._one("SELECT COUNT(*) AS n FROM kg_files WHERE error IS NULL")
    waiting = await store._one(
        "SELECT COUNT(*) AS n FROM media m JOIN results r ON r.media_id = m.id LEFT JOIN kg_files k ON k.media_id = m.id "
        f"WHERE r.kind IN ('ok', 'english') AND m.id NOT IN {MUSIC} AND (k.media_id IS NULL OR k.dirty = 1)")
    out = {"nodes": out_nodes, "edges": out_edges, "scope": scope, "ref": ref, "focus": focus,
           "recordings": rec_list[:500],
           "stats": {"nodes": total_nodes, "edges": total_edges, "shown": len(out_nodes), "shown_edges": len(out_edges),
                     "recordings": len(media) if media is not None else None, "built": built["n"],
                     "waiting": waiting["n"], "min_links": min_links, "min_recs": min_recs}}
    if rules:
        out["hidden"] = counts
        out["view"] = {"min_recs": min_recs, "recordings": bool(recordings), **(hide or {})}
    if capped:
        out["capped"] = capped
    return out


async def recordings_of(store, ids: Sequence[str]) -> Dict[str, List[int]]:
    """node -> the recordings it's in (voices: where they speak or are named; speakers: theirs; things: where said)."""
    out: Dict[str, List[int]] = {}
    for nid in ids:
        kind, rest = nid[:1], nid[1:]
        if kind == "v" and rest.isdigit():
            rows = await store._all("SELECT media_id FROM speakers WHERE voice_id = ? UNION SELECT ev.media_id FROM "
                                    "kg_evidence ev JOIN kg_entities e ON e.id = ev.entity_id WHERE e.voice_id = ?",
                                    (int(rest), int(rest)))
        elif kind == "e" and rest.isdigit():
            rows = await store._all("SELECT DISTINCT media_id FROM kg_evidence WHERE entity_id = ?", (int(rest),))
        elif kind == "s" and ":" in rest:
            rows = [{"media_id": int(rest.split(":", 1)[0])}]
        elif kind == "m" and rest.isdigit():
            rows = [{"media_id": int(rest)}]
        else:
            continue
        out[nid] = sorted({r["media_id"] for r in rows})[:REC_IDS_MAX]
    return out


async def nodes_in_recording(store, media_id: int) -> List[str]:
    """The map's nodes one recording contributes: who speaks in it and what's said in it."""
    ids = {f"m{media_id}"}
    for r in await store._all("SELECT label, voice_id FROM speakers WHERE media_id = ?", (media_id,)):
        ids.add(f"v{r['voice_id']}" if r["voice_id"] else f"s{media_id}:{r['label']}")
    for r in await store._all("SELECT DISTINCT e.id, e.voice_id FROM kg_evidence ev JOIN kg_entities e ON e.id = "
                              "ev.entity_id WHERE ev.media_id = ?", (media_id,)):
        ids.add(f"v{r['voice_id']}" if r["voice_id"] else f"e{r['id']}")
    return sorted(ids)


async def _groups_of(store, ids: Iterable[str], level: int = 0) -> Dict[str, int]:
    """Each node's group at this level (or the deepest group above it, where a group wasn't split that far)."""
    ids = list(ids)
    if not ids:
        return {}
    rows = await store._all("SELECT m.node, m.group_id FROM kg_group_members m JOIN kg_groups g ON g.id = m.group_id "
                            "WHERE g.level <= ? AND m.node IN (SELECT value FROM json_each(?)) ORDER BY g.level",
                            (level, json.dumps(ids)))
    return {r["node"]: r["group_id"] for r in rows}


# --------------------------------------------------------------------------- #
# one node, in full
# --------------------------------------------------------------------------- #
async def entity(store, eid: int, evidence_limit: int = 300) -> Dict[str, Any]:
    await ensure(store)
    e = await store._one("SELECT e.*, v.name AS voice_name FROM kg_entities e LEFT JOIN voices v ON v.id = e.voice_id "
                         "WHERE e.id = ?", (eid,))
    if not e:
        raise LookupError("no such entity")
    aliases = await store._all("SELECT alias, origin FROM kg_aliases WHERE entity_id = ? ORDER BY alias", (eid,))
    rels = await store._all(
        "SELECT r.id, r.type, r.description, r.origin, r.hidden, r.src, r.dst, r.valid_from, r.valid_to, r.confidence, "
        "o.id AS other, o.name AS other_name, o.type AS other_type, o.voice_id AS other_voice, (SELECT COUNT(*) FROM "
        "kg_evidence v WHERE v.relation_id = r.id) AS n FROM kg_relations r JOIN kg_entities o ON o.id = CASE WHEN "
        "r.src = ? THEN r.dst ELSE r.src END WHERE r.src = ? OR r.dst = ? ORDER BY n DESC, r.type LIMIT 300",
        (eid, eid, eid))
    from . import graph_links as GLK
    both_ways = await GLK.two_way_types(store)
    rev = await GLK.reverse_of(store)
    for r in rels:  # what the link says from this side: "is the manager of Sara", or from Sara's "reports to Hina"
        r["two_way"] = r["type"] in both_ways
        r["outgoing"] = r["src"] == eid
        r["seen_as"] = r["type"] if (r["outgoing"] or r["two_way"]) else rev.get(r["type"])
    ev = await store._all(
        "SELECT v.id, v.media_id, v.idx, v.a, v.b, v.t, v.quote, v.speaker, v.origin, v.how, m.name AS file, m.title, "
        "m.dated, COALESCE(vo.name, v.speaker) AS said_by, sg.text AS line FROM kg_evidence v JOIN media m ON m.id = v.media_id "
        "LEFT JOIN speakers sp ON sp.media_id = v.media_id AND sp.label = v.speaker LEFT JOIN voices vo ON vo.id = sp.voice_id "
        "LEFT JOIN segments sg ON sg.media_id = v.media_id AND sg.idx = v.idx "
        "WHERE v.entity_id = ? ORDER BY m.dated, v.media_id, v.idx LIMIT ?", (eid, evidence_limit))
    files: Dict[int, Dict[str, Any]] = {}
    for r in ev:
        f = files.setdefault(r["media_id"], {"media_id": r["media_id"], "name": r["title"] or _stem(r["file"]),
                                             "dated": r["dated"], "items": []})
        f["items"].append({k: r[k] for k in ("id", "idx", "a", "b", "t", "quote", "said_by", "origin", "how", "line")})
    by = await store._all(
        "SELECT COALESCE(vo.name, v.speaker) AS name, sp.voice_id, COUNT(*) AS n FROM kg_evidence v LEFT JOIN speakers sp "
        "ON sp.media_id = v.media_id AND sp.label = v.speaker LEFT JOIN voices vo ON vo.id = sp.voice_id "
        "WHERE v.entity_id = ? AND v.idx >= 0 AND v.speaker IS NOT NULL GROUP BY 1, 2 ORDER BY n DESC LIMIT 30", (eid,))
    total = await store._one("SELECT COUNT(*) AS n, COUNT(DISTINCT media_id) AS files FROM kg_evidence WHERE entity_id = ?", (eid,))
    group = await store._one("SELECT g.id, g.title FROM kg_group_members m JOIN kg_groups g ON g.id = m.group_id WHERE "
                             "g.level = 0 AND m.node = ?", (f"v{e['voice_id']}" if e["voice_id"] else f"e{eid}",))
    return {"entity": e, "aliases": aliases, "relations": rels, "files": list(files.values()), "said_by": by,
            "mentions": total["n"], "recordings": total["files"], "group": group}


async def node(store, nid: str) -> Dict[str, Any]:
    """A node of a view, in full: an entity, a voice (and the person entity it is), a speaker, a recording."""
    await ensure(store)
    if nid.startswith("e"):
        return {"kind": "entity", **await entity(store, int(nid[1:]))}
    if nid.startswith("v"):
        vid = int(nid[1:])
        v = await store._one("SELECT id, name, COALESCE(auto, 0) AS auto FROM voices WHERE id = ?", (vid,))
        if not v:
            raise LookupError("no such voice")
        e = await store._one("SELECT id FROM kg_entities WHERE voice_id = ? ORDER BY id LIMIT 1", (vid,))
        talks = await store._all(
            "SELECT o.voice_id, COALESCE(vo.name, o.label) AS name, COUNT(DISTINCT o.media_id) AS n FROM speakers me "
            "JOIN speakers o ON o.media_id = me.media_id AND o.label != me.label LEFT JOIN voices vo ON vo.id = o.voice_id "
            "WHERE me.voice_id = ? AND (o.voice_id IS NULL OR o.voice_id != ?) GROUP BY 1, 2 ORDER BY n DESC LIMIT 40",
            (vid, vid))
        said = await store._all(
            "SELECT e.id, e.name, e.type, e.voice_id, COUNT(*) AS n FROM kg_evidence v JOIN speakers sp ON "
            "sp.media_id = v.media_id AND sp.label = v.speaker JOIN kg_entities e ON e.id = v.entity_id WHERE "
            "sp.voice_id = ? AND v.idx >= 0 GROUP BY e.id ORDER BY n DESC LIMIT 60", (vid,))
        recs = await store._one("SELECT COUNT(DISTINCT media_id) AS n, SUM(seconds) AS secs FROM speakers WHERE voice_id = ?",
                                (vid,))
        return {"kind": "voice", "voice": {"id": v["id"], "name": v["name"], "named": not v["auto"],
                                           "recordings": recs["n"], "seconds": recs["secs"]},
                "talks_with": talks, "mentions": said,
                "person": await entity(store, e["id"]) if e else None}
    if nid.startswith("s"):
        mid, label = nid[1:].split(":", 1)
        m = await store._one("SELECT id, name, title, dated FROM media WHERE id = ?", (int(mid),))
        if not m:
            raise LookupError("no such recording")
        said = await store._all(
            "SELECT e.id, e.name, e.type, COUNT(*) AS n FROM kg_evidence v JOIN kg_entities e ON e.id = v.entity_id "
            "WHERE v.media_id = ? AND v.speaker = ? AND v.idx >= 0 GROUP BY e.id ORDER BY n DESC LIMIT 60", (int(mid), label))
        return {"kind": "speaker", "label": label, "recording": m, "mentions": said}
    if nid.startswith("m"):
        m = await store._one("SELECT id, name, title, dated, duration FROM media WHERE id = ?", (int(nid[1:]),))
        if not m:
            raise LookupError("no such recording")
        f = await store._one("SELECT * FROM kg_files WHERE media_id = ?", (m["id"],))
        return {"kind": "recording", "recording": m, "graph": f}
    raise LookupError("no such node")


async def search(store, q: str, limit: int = 20) -> List[Dict[str, Any]]:
    k = key(q)
    if not k:
        return []
    like = f"%{k}%"
    return await store._all(
        "SELECT e.id, COALESCE(v.name, e.name) AS name, e.type, e.voice_id, (SELECT COUNT(*) FROM kg_evidence x WHERE "
        "x.entity_id = e.id) AS mentions FROM kg_entities e LEFT JOIN voices v ON v.id = e.voice_id WHERE e.key LIKE ? OR "
        "e.id IN (SELECT entity_id FROM kg_aliases WHERE key LIKE ?) ORDER BY (e.key = ?) DESC, mentions DESC LIMIT ?",
        (like, like, k, limit))


# --------------------------------------------------------------------------- #
# your edits
# --------------------------------------------------------------------------- #
async def edit(store, eid: int, changes: Dict[str, Any]) -> Dict[str, Any]:
    """Name, type, description, notes, hidden, the voice it is, its DBpedia resource (null: unlinked)."""
    e = await store._one("SELECT * FROM kg_entities WHERE id = ?", (eid,))
    if not e:
        raise LookupError("no such entity")
    sets, args = ["kept = 1", "updated = ?"], [now()]
    if "name" in changes:
        name = re.sub(r"\s+", " ", str(changes["name"] or "")).strip()
        if not name:
            raise ValueError("a name can't be empty")
        if name != e["name"]:
            await store.db.execute("INSERT OR IGNORE INTO kg_aliases(entity_id, alias, key, origin) VALUES (?, ?, ?, 'old name')",
                                   (eid, e["name"], key(e["name"])))
            sets += ["name = ?", "key = ?"]
            args += [name, key(name)]
    if "type" in changes:
        if changes["type"] not in TYPES:
            raise ValueError(f"a type is one of {', '.join(TYPES)}")
        sets.append("type = ?")
        args.append(changes["type"])
    for col in ("description", "notes"):
        if col in changes:
            sets.append(f"{col} = ?")
            args.append(str(changes[col] or "") or None)
    if "hidden" in changes:
        sets.append("hidden = ?")
        args.append(1 if changes["hidden"] else 0)
    if "voice" in changes:
        vid = await voice_id(store, changes["voice"]) if changes["voice"] not in (None, "") else None
        if vid:
            other = await store._one("SELECT id FROM kg_entities WHERE voice_id = ? AND id != ?", (vid, eid))
            if other:  # that voice already has its person: they're one
                await merge(store, other["id"], [eid], rule="the same voice")
                return {"merged_into": other["id"]}
            sets.append("type = 'Person'")
        sets.append("voice_id = ?")
        args.append(vid)
    if "uri" in changes:
        uri = str(changes["uri"] or "").strip() or None
        if uri and not re.match(r"^https?://", uri):
            raise ValueError("a DBpedia resource is an address (http://dbpedia.org/resource/...)")
        sets += ["uri = ?", "link_state = ?", "link_score = ?"]
        args += [uri, "yours" if uri else "unlinked", 1.0 if uri else None]
    await store.db.execute(f"UPDATE kg_entities SET {', '.join(sets)} WHERE id = ?", (*args, eid))
    await store.db.commit()
    return {"id": eid}


async def forget(store, eid: int, ban: bool = True) -> None:
    """Remove an entity (its evidence and relations); banned: the rules don't pick that name out again."""
    e = await store._one("SELECT name, key FROM kg_entities WHERE id = ?", (eid,))
    if not e:
        raise LookupError("no such entity")
    if ban:
        await store.db.execute("INSERT OR REPLACE INTO kg_bans(key, name, created) VALUES (?, ?, ?)", (e["key"], e["name"], now()))
    await store.db.execute("DELETE FROM kg_entities WHERE id = ?", (eid,))
    await store.db.execute("DELETE FROM kg_pairs WHERE a = ? OR b = ?", (eid, eid))
    await store.db.commit()


async def bans(store) -> List[Dict[str, Any]]:
    return await store._all("SELECT key, name, created FROM kg_bans ORDER BY name")


async def unban(store, k: str) -> None:
    await store.db.execute("DELETE FROM kg_bans WHERE key = ?", (k,))
    await store.db.execute("UPDATE kg_files SET dirty = 1")  # that name is picked out again where it's said
    await store.db.commit()


async def merge(store, keep: int, others: Sequence[int], rule: str = "yours") -> List[int]:
    """Others into keep: their evidence, relations, aliases (their names too), notes, link. Logged with what's needed
    to undo each one."""
    k = await store._one("SELECT * FROM kg_entities WHERE id = ?", (keep,))
    if not k:
        raise LookupError("no such entity")
    from . import fieldsets as FS, graph_links as GLK
    both_ways = await GLK.two_way_types(store)
    done = []
    for oid in others:
        if oid == keep:
            continue
        o = await store._one("SELECT * FROM kg_entities WHERE id = ?", (oid,))
        if not o:
            continue
        data: Dict[str, Any] = {"entity": o, "aliases": await store._all("SELECT * FROM kg_aliases WHERE entity_id = ?", (oid,)),
                                "evidence": [r["id"] for r in await store._all("SELECT id FROM kg_evidence WHERE entity_id = ?", (oid,))],
                                "keep_before": {c: k[c] for c in ("notes", "uri", "uri_types", "wikidata", "voice_id",
                                                                  "description", "link_state")},
                                "moved": [], "collapsed": []}
        for r in await store._all("SELECT * FROM kg_relations WHERE src = ? OR dst = ?", (oid, oid)):
            src = keep if r["src"] == oid else r["src"]
            dst = keep if r["dst"] == oid else r["dst"]
            if src == dst:  # a relation between the two: it goes
                ev = [x["id"] for x in await store._all("SELECT id FROM kg_evidence WHERE relation_id = ?", (r["id"],))]
                data["collapsed"].append({"relation": r, "into": None, "evidence": ev})
                await store.db.execute("UPDATE kg_evidence SET relation_id = NULL WHERE relation_id = ?", (r["id"],))
                await store.db.execute("DELETE FROM kg_relations WHERE id = ?", (r["id"],))
                continue
            same = await store._one("SELECT id FROM kg_relations WHERE src = ? AND dst = ? AND type = ? AND id != ?",
                                    (src, dst, r["type"], r["id"]))
            if same is None and r["type"] in both_ways:
                same = await store._one("SELECT id FROM kg_relations WHERE src = ? AND dst = ? AND type = ?",
                                        (dst, src, r["type"]))
            if same:
                ev = [x["id"] for x in await store._all("SELECT id FROM kg_evidence WHERE relation_id = ?", (r["id"],))]
                data["collapsed"].append({"relation": r, "into": same["id"], "evidence": ev})
                await store.db.execute("UPDATE kg_evidence SET relation_id = ? WHERE relation_id = ?", (same["id"], r["id"]))
                await store.db.execute("DELETE FROM kg_relations WHERE id = ?", (r["id"],))
            else:
                data["moved"].append({"id": r["id"], "src": r["src"], "dst": r["dst"]})
                await store.db.execute("UPDATE kg_relations SET src = ?, dst = ? WHERE id = ?", (src, dst, r["id"]))
        await store.db.execute("UPDATE kg_evidence SET entity_id = ? WHERE entity_id = ?", (keep, oid))
        added = []
        for alias in [o["name"]] + [a["alias"] for a in data["aliases"]]:
            ak = key(alias)
            if ak and ak != k["key"]:
                cur = await store.db.execute("INSERT OR IGNORE INTO kg_aliases(entity_id, alias, key, origin) VALUES (?, ?, ?, ?)",
                                             (keep, alias, ak, "merged"))
                if cur.rowcount:
                    added.append(ak)
        data["aliases_added"] = added
        notes = "\n\n".join(x for x in (k["notes"], o["notes"]) if x)
        await store.db.execute(
            "UPDATE kg_entities SET notes = ?, uri = COALESCE(uri, ?), uri_types = COALESCE(uri_types, ?), "
            "wikidata = COALESCE(wikidata, ?), voice_id = COALESCE(voice_id, ?), description = COALESCE(description, ?), "
            "link_state = CASE WHEN uri IS NULL AND ? IS NOT NULL THEN ? ELSE link_state END, updated = ? WHERE id = ?",
            (notes or None, o["uri"], o["uri_types"], o["wikidata"], o["voice_id"], o["description"], o["uri"],
             o["link_state"], now(), keep))
        await FS.move(store, f"e{oid}", f"e{keep}")
        await store.db.execute("DELETE FROM kg_entities WHERE id = ?", (oid,))
        await store.db.execute("DELETE FROM kg_pairs WHERE a = ? OR b = ?", (oid, oid))
        await store.db.execute("INSERT INTO kg_merges(kept, gone_name, gone_type, rule, data, created) VALUES (?, ?, ?, ?, ?, ?)",
                               (keep, o["name"], o["type"], rule, json.dumps(data, default=str), now()))
        k = await store._one("SELECT * FROM kg_entities WHERE id = ?", (keep,))
        done.append(oid)
    await store.db.commit()
    return done


async def merges(store, limit: int = 100) -> List[Dict[str, Any]]:
    return await store._all("SELECT m.id, m.kept, e.name AS kept_name, m.gone_name, m.gone_type, m.rule, m.created, "
                            "m.undone FROM kg_merges m LEFT JOIN kg_entities e ON e.id = m.kept ORDER BY m.id DESC LIMIT ?",
                            (limit,))


async def undo_merge(store, merge_id: int) -> int:
    """Put a merged entity back as it was: its name, aliases, evidence and relations."""
    row = await store._one("SELECT * FROM kg_merges WHERE id = ?", (merge_id,))
    if not row or row["undone"]:
        raise LookupError("no such merge to undo")
    data = json.loads(row["data"])
    o = data["entity"]
    keep = row["kept"]
    if not await store._one("SELECT 1 FROM kg_entities WHERE id = ?", (keep,)):
        raise ValueError("the entity it was merged into is gone")
    cols = [c for c in o.keys()]
    free = not await store._one("SELECT 1 FROM kg_entities WHERE id = ?", (o["id"],))
    vals = dict(o)
    if not free:
        vals.pop("id")
        cols = [c for c in cols if c != "id"]
    cur = await store.db.execute(f"INSERT INTO kg_entities({', '.join(cols)}) VALUES ({', '.join('?' * len(cols))})",
                                 [vals[c] for c in cols])
    oid = o["id"] if free else cur.lastrowid
    for a in data["aliases"]:
        await store.db.execute("INSERT OR IGNORE INTO kg_aliases(entity_id, alias, key, origin) VALUES (?, ?, ?, ?)",
                               (oid, a["alias"], a["key"], a["origin"]))
    if data["aliases_added"]:
        await store.db.execute(f"DELETE FROM kg_aliases WHERE entity_id = ? AND origin = 'merged' AND key IN "
                               f"({','.join('?' * len(data['aliases_added']))})", (keep, *data["aliases_added"]))
    ev = data["evidence"]
    for i in range(0, len(ev), 500):
        part = ev[i:i + 500]
        await store.db.execute(f"UPDATE kg_evidence SET entity_id = ? WHERE id IN ({','.join('?' * len(part))})", (oid, *part))
    for mv in data["moved"]:
        await store.db.execute("UPDATE kg_relations SET src = ?, dst = ? WHERE id = ?",
                               (oid if mv["src"] == o["id"] else mv["src"], oid if mv["dst"] == o["id"] else mv["dst"], mv["id"]))
    for c in data["collapsed"]:
        r = dict(c["relation"])
        r["src"] = oid if r["src"] == o["id"] else r["src"]
        r["dst"] = oid if r["dst"] == o["id"] else r["dst"]
        rcols = [x for x in r.keys() if not (x == "id" and await store._one("SELECT 1 FROM kg_relations WHERE id = ?", (r["id"],)))]
        try:
            cur = await store.db.execute(f"INSERT INTO kg_relations({', '.join(rcols)}) VALUES ({', '.join('?' * len(rcols))})",
                                         [r[x] for x in rcols])
        except Exception:
            continue
        rid = r["id"] if "id" in rcols else cur.lastrowid
        if c["evidence"]:
            await store.db.execute(f"UPDATE kg_evidence SET relation_id = ? WHERE id IN ({','.join('?' * len(c['evidence']))})",
                                   (rid, *c["evidence"]))
    kb = data.get("keep_before") or {}
    if kb:
        await store.db.execute("UPDATE kg_entities SET notes = ?, uri = ?, uri_types = ?, wikidata = ?, voice_id = ?, "
                               "description = ?, link_state = ? WHERE id = ?",
                               (kb.get("notes"), kb.get("uri"), kb.get("uri_types"), kb.get("wikidata"), kb.get("voice_id"),
                                kb.get("description"), kb.get("link_state"), keep))
    await store.db.execute("UPDATE kg_merges SET undone = ? WHERE id = ?", (now(), merge_id))
    await store.db.commit()
    return oid


async def add_relation(store, src: int, dst: int, typ: str, description: str = "") -> int:
    typ = re.sub(r"\s+", " ", typ or "").strip().lower()
    if not typ:
        raise ValueError("say how they're related")
    for x in (src, dst):
        if not await store._one("SELECT 1 FROM kg_entities WHERE id = ?", (x,)):
            raise LookupError("no such entity")
    rid = await relation(store, src, dst, typ, "yours", description or None)
    await store.db.execute("UPDATE kg_relations SET origin = 'yours', hidden = 0 WHERE id = ?", (rid,))
    await store.db.commit()
    return rid


async def edit_relation(store, rid: int, changes: Dict[str, Any]) -> None:
    from . import graph_links as GLK
    r = await store._one("SELECT * FROM kg_relations WHERE id = ?", (rid,))
    if not r:
        raise LookupError("no such relation")
    attrs = {}
    for k, fix in (("valid_from", GLK.clean_date), ("valid_to", GLK.clean_date), ("confidence", GLK.clean_confidence)):
        if k in changes:
            attrs[k] = fix(changes[k])
    vf = attrs["valid_from"] if "valid_from" in attrs else r.get("valid_from")
    vt = attrs["valid_to"] if "valid_to" in attrs else r.get("valid_to")
    if vf and vt and vt[:min(len(vf), len(vt))] < vf[:min(len(vf), len(vt))]:
        raise ValueError("it can't end before it starts")
    if attrs:
        await store.db.execute(f"UPDATE kg_relations SET {', '.join(k + ' = ?' for k in attrs)}, updated = ? WHERE id = ?",
                               [*attrs.values(), now(), rid])
    if "type" in changes:
        typ = re.sub(r"\s+", " ", str(changes["type"] or "")).strip().lower()
        if not typ:
            raise ValueError("say how they're related")
        typ, swap, _both = await GLK.canonical(store, typ)
        if swap:  # said as a reverse kind: kept the other way round
            await store.db.execute("UPDATE kg_relations SET src = ?, dst = ? WHERE id = ?", (r["dst"], r["src"], rid))
            r = await store._one("SELECT * FROM kg_relations WHERE id = ?", (rid,))
        clash = await store._one("SELECT id FROM kg_relations WHERE src = ? AND dst = ? AND type = ? AND id != ?",
                                 (r["src"], r["dst"], typ, rid))
        if clash:
            await store.db.execute("UPDATE kg_evidence SET relation_id = ? WHERE relation_id = ?", (clash["id"], rid))
            await store.db.execute("DELETE FROM kg_relations WHERE id = ?", (rid,))
            rid = clash["id"]
        else:
            await store.db.execute("UPDATE kg_relations SET type = ?, origin = 'yours', updated = ? WHERE id = ?",
                                   (typ, now(), rid))
    if "description" in changes:
        await store.db.execute("UPDATE kg_relations SET description = ?, updated = ? WHERE id = ?",
                               (str(changes["description"] or "") or None, now(), rid))
    if "hidden" in changes:
        await store.db.execute("UPDATE kg_relations SET hidden = ?, updated = ? WHERE id = ?",
                               (1 if changes["hidden"] else 0, now(), rid))
    await store.db.commit()


async def delete_relation(store, rid: int) -> None:
    """Yours: deleted. Found by rules or AI: hidden (it would only come back)."""
    r = await store._one("SELECT origin FROM kg_relations WHERE id = ?", (rid,))
    if not r:
        raise LookupError("no such relation")
    if r["origin"] == "yours":
        from . import fieldsets as FS
        await FS.forget(store, f"r{rid}")
        await store.db.execute("DELETE FROM kg_relations WHERE id = ?", (rid,))
    else:
        await store.db.execute("UPDATE kg_relations SET hidden = 1, updated = ? WHERE id = ?", (now(), rid))
    await store.db.commit()


# --------------------------------------------------------------------------- #
# the same thing under two names?
# --------------------------------------------------------------------------- #
def sound(name: str) -> str:
    """A spelling-blind key for Roman Urdu and English names: theek / thik, Khan sahab / Khan sahib."""
    s = key(name)
    for a, b in (("sahib", "sahab"), ("saheb", "sahab"), ("ph", "f"), ("kh", "k"), ("gh", "g"), ("sh", "s"),
                 ("ch", "c"), ("th", "t"), ("dh", "d"), ("bh", "b"), ("w", "v"), ("z", "j"), ("q", "k"), ("ck", "k"),
                 ("y", "i"), ("ee", "i"), ("oo", "u"), ("ou", "u"), ("aa", "a"), ("h", "")):
        s = s.replace(a, b)
    s = re.sub(r"(.)\1+", r"\1", s)
    return s[:1] + re.sub(r"[aeiou]", "", s[1:]) if s else s


def _edits(a: str, b: str, most: int = 2) -> int:
    if abs(len(a) - len(b)) > most:
        return most + 1
    prev = list(range(len(b) + 1))
    for i, ca in enumerate(a, 1):
        cur = [i] + [0] * len(b)
        for j, cb in enumerate(b, 1):
            cur[j] = min(prev[j] + 1, cur[j - 1] + 1, prev[j - 1] + (ca != cb))
        if min(cur) > most:
            return most + 1
        prev = cur
    return prev[-1]


async def find_pairs(store, limit: int = 5000) -> int:
    """Candidates for one thing under two names, strongest first in words: 'Strong match' (spelled alike, or one
    letter or two apart in a long name), 'Possible match' (one name inside the other), 'Weak match' (the same
    first word, said in the same recordings). Merged or dismissed pairs aren't asked again."""
    await ensure(store)
    ents = await store._all(
        "SELECT e.id, e.name, e.type, e.key, e.voice_id, e.uri FROM kg_entities e WHERE e.hidden = 0 AND e.type != 'Date' "
        "ORDER BY e.id LIMIT 50000")
    files: Dict[int, Set[int]] = {}
    for r in await store._all("SELECT entity_id, media_id FROM kg_evidence WHERE entity_id IS NOT NULL GROUP BY 1, 2"):
        files.setdefault(r["entity_id"], set()).add(r["media_id"])
    have = {(r["a"], r["b"]) for r in await store._all("SELECT a, b FROM kg_pairs")}
    blocks: Dict[str, List[Dict[str, Any]]] = {}
    for e in ents:
        e["sound"] = sound(e["name"])
        for b in {e["sound"][:3], (e["key"].split() or [""])[0]}:
            if b:
                blocks.setdefault(b, []).append(e)
    found: Dict[Tuple[int, int], Tuple[str, str]] = {}
    for group in blocks.values():
        if len(group) > 400:
            continue
        for i in range(len(group)):
            for j in range(i + 1, len(group)):
                x, y = group[i], group[j]
                a, b = (x, y) if x["id"] < y["id"] else (y, x)
                pk = (a["id"], b["id"])
                if pk in have or pk in found:
                    continue
                if a["voice_id"] and b["voice_id"]:
                    continue  # two voices are two people (merging voices is done on the People page)
                if a["uri"] and b["uri"] and a["uri"] != b["uri"]:
                    continue
                types_differ = a["type"] != b["type"] and "Other" not in (a["type"], b["type"])
                shared = len(files.get(a["id"], set()) & files.get(b["id"], set()))
                why = []
                strength = None
                if a["key"] == b["key"]:
                    strength, why = "strong", ["Same name"]
                elif a["sound"] == b["sound"] and min(len(a["key"]), len(b["key"])) >= 4 \
                        and abs(len(a["key"]) - len(b["key"])) <= 3:
                    strength = "strong" if min(len(a["key"]), len(b["key"])) >= 6 else "possible"
                    why = ["Spelled differently, sounds the same"]
                elif min(len(a["key"]), len(b["key"])) >= 8 and not re.search(r"\d", a["key"] + b["key"]) \
                        and _edits(a["key"], b["key"]) <= 2:
                    strength, why = "strong", ["A letter or two apart"]
                elif re.search(r"\b" + re.escape(a["key"]) + r"\b", b["key"]) or \
                        re.search(r"\b" + re.escape(b["key"]) + r"\b", a["key"]):
                    strength, why = "possible", ["One name is inside the other"]
                elif (a["key"].split() or [""])[0] == (b["key"].split() or [""])[0] and shared:
                    strength, why = "weak", ["Same first word"]
                if not strength:
                    continue
                if shared:
                    why.append(f"Both in {shared} of the same recording{'s' if shared != 1 else ''}")
                if types_differ:
                    why.append("Types differ")
                    strength = {"strong": "possible", "possible": "weak", "weak": "weak"}[strength]
                found[pk] = (strength, "; ".join(why))
                if len(found) >= limit:
                    break
    t = now()
    await store.db.executemany("INSERT OR IGNORE INTO kg_pairs(a, b, strength, why, state, created) VALUES (?, ?, ?, ?, 'open', ?)",
                               [(a, b, s, w, t) for (a, b), (s, w) in found.items()])
    await store.db.commit()
    return len(found)


async def pairs(store, state: str = "open", limit: int = 200) -> List[Dict[str, Any]]:
    order = "CASE p.strength WHEN 'strong' THEN 0 WHEN 'possible' THEN 1 ELSE 2 END"
    rows = await store._all(
        f"SELECT p.a, p.b, p.strength, p.why, p.state, ea.name AS a_name, ea.type AS a_type, eb.name AS b_name, "
        f"eb.type AS b_type, (SELECT COUNT(*) FROM kg_evidence v WHERE v.entity_id = p.a) AS a_mentions, "
        f"(SELECT COUNT(*) FROM kg_evidence v WHERE v.entity_id = p.b) AS b_mentions FROM kg_pairs p "
        f"JOIN kg_entities ea ON ea.id = p.a JOIN kg_entities eb ON eb.id = p.b WHERE p.state = ? "
        f"ORDER BY {order}, p.created LIMIT ?", (state, limit))
    label = {"strong": "Strong match", "possible": "Possible match", "weak": "Weak match"}
    for r in rows:
        r["label"] = label.get(r["strength"], r["strength"])
    return rows


async def settle_pair(store, a: int, b: int, action: str, keep: Optional[int] = None) -> None:
    a, b = min(a, b), max(a, b)
    if action == "merge":
        keep = keep if keep in (a, b) else a
        await merge(store, keep, [b if keep == a else a], rule="you said they're the same")
    elif action == "dismiss":
        await store.db.execute("UPDATE kg_pairs SET state = 'dismissed' WHERE a = ? AND b = ?", (a, b))
        await store.db.commit()
    else:
        raise ValueError("merge or dismiss")


# --------------------------------------------------------------------------- #
# taking it elsewhere
# --------------------------------------------------------------------------- #
def graphml(g: Dict[str, Any]) -> str:
    from xml.sax.saxutils import escape, quoteattr
    out = ['<?xml version="1.0" encoding="UTF-8"?>',
           '<graphml xmlns="http://graphml.graphdrawing.org/xmlns">',
           '<key id="name" for="node" attr.name="name" attr.type="string"/>',
           '<key id="type" for="node" attr.name="type" attr.type="string"/>',
           '<key id="kind" for="node" attr.name="kind" attr.type="string"/>',
           '<key id="label" for="edge" attr.name="label" attr.type="string"/>',
           '<key id="weight" for="edge" attr.name="weight" attr.type="double"/>',
           '<graph id="pytts" edgedefault="directed">']
    for n in g["nodes"]:
        out.append(f'<node id={quoteattr(n["id"])}><data key="name">{escape(str(n.get("name") or ""))}</data>'
                   f'<data key="type">{escape(str(n.get("type") or ""))}</data><data key="kind">{escape(n["kind"])}</data></node>')
    for i, e in enumerate(g["edges"]):
        out.append(f'<edge id="e{i}" source={quoteattr(e["source"])} target={quoteattr(e["target"])}>'
                   f'<data key="label">{escape(e["label"])}</data><data key="weight">{e["weight"]}</data></edge>')
    out += ["</graph>", "</graphml>"]
    return "\n".join(out)


def mermaid(g: Dict[str, Any]) -> str:
    """A Mermaid flowchart of the view (for Markdown documents and wikis)."""
    def safe(text: Any) -> str:
        return re.sub(r'["\[\]{}()|<>]', " ", str(text or "")).strip() or "?"
    ids = {n["id"]: f"n{i}" for i, n in enumerate(g["nodes"])}
    out = ["graph LR"]
    for n in g["nodes"]:
        out.append(f'  {ids[n["id"]]}["{safe(n.get("name"))} ({safe(n.get("type"))})"]')
    for e in g["edges"]:
        if e["source"] in ids and e["target"] in ids:
            arrow = "---" if e.get("kind") in ("talk",) or e.get("label") == "mentioned with" else "-->"
            out.append(f'  {ids[e["source"]]} {arrow}|{safe(e.get("label"))}| {ids[e["target"]]}')
    return "\n".join(out) + "\n"


async def status(store, dbp=None) -> Dict[str, Any]:
    await ensure(store)
    one = await store._one(
        "SELECT (SELECT COUNT(*) FROM kg_entities) AS entities, (SELECT COUNT(*) FROM kg_relations) AS relations, "
        "(SELECT COUNT(*) FROM kg_evidence) AS evidence, (SELECT COUNT(*) FROM kg_files WHERE error IS NULL) AS built, "
        "(SELECT COUNT(*) FROM kg_files WHERE refined IS NOT NULL) AS refined, (SELECT COUNT(*) FROM kg_files WHERE "
        "error IS NOT NULL) AS failed, (SELECT COUNT(*) FROM kg_entities WHERE uri IS NOT NULL) AS linked, "
        "(SELECT COUNT(*) FROM kg_pairs WHERE state = 'open') AS pairs, (SELECT COUNT(*) FROM kg_groups) AS groups, "
        "(SELECT COUNT(*) FROM kg_bans) AS bans")
    waiting = await store._one(
        "SELECT COUNT(*) AS n FROM media m JOIN results r ON r.media_id = m.id LEFT JOIN kg_files k ON k.media_id = m.id "
        f"WHERE r.kind IN ('ok', 'english') AND m.id NOT IN {MUSIC} AND (k.media_id IS NULL OR k.dirty = 1)")
    types = await store._all("SELECT type, COUNT(*) AS n FROM kg_entities GROUP BY type ORDER BY n DESC")
    out = {**one, "waiting": waiting["n"], "types": types}
    if dbp is not None:
        out["dbpedia"] = await asyncio.to_thread(dbp.counts)
    return out
