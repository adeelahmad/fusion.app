"""What the recording page shows beyond the catalogue record: chapters (yours, the AI's, or worked out from
the transcript), how sure each speaker's name is (and who else it may be), recordings like this one, and the
archival description that IIIF publishes (titles and summaries per language, people, subjects, rights,
attribution, provider, identifiers, links, Dublin Core terms) with who may see what."""

import json
import math
import re
from collections import Counter
from typing import Any, Dict, List, Optional, Sequence

from .words import STOPWORDS, tokens

CHAPTER_STOP = STOPWORDS | frozenset("""yeah okay right just like know think going really thing things then well
also want said says some much more there here been very good have this that what with from they them would could
should about into your youre dont didnt cant wont theyre were will haan nahi kya hai hain tha thi aur bhi kar karo
""".split())
_STAMP = re.compile(r"\[?\(?((?:\d{1,2}:)?\d{1,2}:\d{2})(?:\.\d+)?\)?\]?")


def _secs(stamp: str) -> float:
    t = 0.0
    for part in stamp.split(":"):
        t = t * 60 + float(part)
    return t


# --------------------------------------------------------------------------- #
# Chapters
# --------------------------------------------------------------------------- #
def auto_chapters(segments: Sequence[Dict[str, Any]], duration: Optional[float] = None) -> List[Dict[str, Any]]:
    """Chapters from the transcript alone: cut near even times at the longest pause (a change of speaker helps),
    each titled by the words that set it apart from the rest of the recording."""
    segs = [s for s in segments if (s.get("text") or "").strip() and s.get("t0") is not None]
    if not segs:
        return []
    total = float(duration or 0) or float(segs[-1].get("t1") or segs[-1]["t0"])
    n = 1 if total < 240 else max(2, min(12, round(total / 360)))
    cuts = [0]
    for k in range(1, n):
        target, window = k * total / n, total / n * 0.35
        best, score = None, -1e9
        for i in range(cuts[-1] + 1, len(segs)):
            t = segs[i]["t0"]
            if t < target - window:
                continue
            if t > target + window:
                break
            gap = max(0.0, t - float(segs[i - 1].get("t1") or segs[i - 1]["t0"]))
            s = min(gap, 8.0) + (1.0 if segs[i].get("speaker") != segs[i - 1].get("speaker") else 0.0) \
                - abs(t - target) / window * 0.75
            if s > score:
                best, score = i, s
        if best:
            cuts.append(best)
    parts = [segs[c:(cuts[j + 1] if j + 1 < len(cuts) else len(segs))] for j, c in enumerate(cuts)]
    counts = [Counter(tokens(" ".join(s["text"] for s in p), 4, CHAPTER_STOP)) for p in parts]
    df = Counter(w for c in counts for w in c)
    out = []
    for j, (p, c) in enumerate(zip(parts, counts)):
        ranked = sorted(c, key=lambda w: (-(c[w] * math.log(1.5 + len(parts) / df[w])), w))
        top = ranked[:3]
        title = ", ".join(top).capitalize() if top else f"Part {j + 1}"
        out.append({"t": float(p[0]["t0"]), "title": title, "text": ""})
    return out


def parse_chapters(markdown: str) -> List[Dict[str, Any]]:
    """'- **[00:12:34] Title** - one sentence' lines (the chapters workflow) -> chapters."""
    out = []
    for line in (markdown or "").splitlines():
        m = re.match(r"\s*(?:[-*+]|\d+[.)])\s*(.*)$", line)
        if not m:
            continue
        rest = m.group(1).strip()
        st = _STAMP.search(rest[:24])
        if not st:
            continue
        body = (rest[:st.start()] + rest[st.end():]).strip().strip("*").strip()
        body = re.sub(r"^\*+|\*+$", "", body).strip()
        parts = re.split(r"\*\*\s*[-–—:]?\s*|\s+[-–—]\s+", body, maxsplit=1)
        title = parts[0].strip(" *-–—:")
        text = parts[1].strip(" *") if len(parts) > 1 else ""
        if title:
            out.append({"t": _secs(st.group(1)), "title": title, "text": text})
    out.sort(key=lambda c: c["t"])
    return out


async def chapters(store, media_id: int) -> Dict[str, Any]:
    """Yours if you made them, else the newest AI chapters, else worked out from the transcript."""
    m = await store._one("SELECT duration, chapters FROM media WHERE id = ?", (media_id,))
    if not m:
        raise LookupError("no such recording")
    if m.get("chapters"):
        try:
            items = json.loads(m["chapters"])
            if items:
                return {"source": "yours", "items": items}
        except ValueError:
            pass
    doc = await store._one("SELECT id, content, model, created FROM ai_docs WHERE media_id = ? AND workflow = 'chapters' "
                           "ORDER BY created DESC LIMIT 1", (media_id,))
    if doc:
        items = parse_chapters(doc["content"] or "")
        if items:
            return {"source": "ai", "items": items, "doc": {k: doc[k] for k in ("id", "model", "created")}}
    segs = await store._all("SELECT t0, t1, speaker, text FROM segments WHERE media_id = ? ORDER BY idx", (media_id,))
    return {"source": "auto", "items": auto_chapters(segs, m.get("duration"))}


async def save_chapters(store, media_id: int, items: Optional[Sequence[Dict[str, Any]]]) -> Dict[str, Any]:
    """Your chapters (None or [] goes back to the AI's / the worked-out ones)."""
    clean = []
    for c in items or []:
        title = str(c.get("title") or "").strip()
        try:
            t = max(0.0, float(c.get("t") or 0))
        except (TypeError, ValueError):
            raise ValueError(f"chapter {title!r}: the time should be seconds") from None
        if title:
            clean.append({"t": round(t, 2), "title": title[:200], "text": str(c.get("text") or "").strip()[:1000]})
    clean.sort(key=lambda c: c["t"])
    await store.db.execute("UPDATE media SET chapters = ?, extra_at = NULL WHERE id = ?",
                           (json.dumps(clean, ensure_ascii=False) if clean else None, media_id))
    await store.db.commit()
    return await chapters(store, media_id)


# --------------------------------------------------------------------------- #
# Speakers: how sure, and who else it may be
# --------------------------------------------------------------------------- #
async def speaker_matches(store, media_id: int) -> Dict[str, Dict[str, Any]]:
    """For each speaker with a voiceprint: its likeness to the voice it's named as, and the closest others."""
    import numpy as np
    from .store import _vec
    sp = await store._all("SELECT sp.label, sp.centroid, sp.voice_id FROM speakers sp WHERE sp.media_id = ? AND "
                          "sp.centroid IS NOT NULL", (media_id,))
    if not sp:
        return {}
    vs = await store._all("SELECT id, name, centroid, COALESCE(auto, 0) AS auto FROM voices WHERE centroid IS NOT NULL")
    out: Dict[str, Dict[str, Any]] = {}
    for s in sp:
        x = _vec(s["centroid"]).astype(np.float32)
        nx = float(np.linalg.norm(x)) or 1.0
        scored = []
        for v in vs:
            y = _vec(v["centroid"]).astype(np.float32)
            if y.shape != x.shape:
                continue
            scored.append((float(np.dot(x, y) / (nx * (float(np.linalg.norm(y)) or 1.0))), v))
        scored.sort(key=lambda p: -p[0])
        own = next((sc for sc, v in scored if v["id"] == s["voice_id"]), None)
        out[s["label"]] = {"score": None if own is None else round(own, 2),
                           "alternatives": [{"name": v["name"], "score": round(sc, 2), "auto": bool(v["auto"])}
                                            for sc, v in scored if v["id"] != s["voice_id"]][:3]}
    return out


# --------------------------------------------------------------------------- #
# Recordings like this one
# --------------------------------------------------------------------------- #
async def similar(store, media_id: int, k: int = 8) -> List[Dict[str, Any]]:
    """The same people (by how long they speak in both), the same distinctive words, the same folder."""
    me = await store._one("SELECT m.id, m.dir, r.transcript FROM media m LEFT JOIN results r ON r.media_id = m.id "
                          "WHERE m.id = ?", (media_id,))
    if not me:
        raise LookupError("no such recording")
    score: Dict[int, float] = {}
    why: Dict[int, Dict[str, Any]] = {}
    people = await store._all(
        "SELECT o.media_id AS id, v.name, MIN(COALESCE(o.seconds, 0), COALESCE(sp.seconds, 0)) AS secs FROM speakers sp "
        "JOIN speakers o ON o.voice_id = sp.voice_id AND o.media_id != sp.media_id JOIN voices v ON v.id = sp.voice_id "
        "WHERE sp.media_id = ?", (media_id,))
    if people:
        top = max(p["secs"] for p in people) or 1.0
        for p in people:
            score[p["id"]] = score.get(p["id"], 0.0) + 0.6 * min(1.0, p["secs"] / top) + 0.15
            why.setdefault(p["id"], {}).setdefault("people", set()).add(p["name"])
    mine = Counter(tokens(me.get("transcript") or "", 4, CHAPTER_STOP))
    words = [w for w, n in mine.most_common(40) if n >= 2][:14]
    if words and store.fts:
        q = " OR ".join(f'"{w}"' for w in words)
        rows = await store._all(
            "SELECT s.media_id AS id, SUM(-segments_fts.rank) AS rel, COUNT(*) AS n FROM segments_fts JOIN segments s "
            "ON s.id = segments_fts.rowid WHERE segments_fts MATCH ? AND s.media_id != ? GROUP BY s.media_id "
            "ORDER BY rel DESC LIMIT 60", (q, media_id))
        if rows:
            best = max(r["rel"] for r in rows) or 1.0
            for r in rows:
                score[r["id"]] = score.get(r["id"], 0.0) + 0.5 * r["rel"] / best
    same_dir = {r["id"] for r in await store._all("SELECT id FROM media WHERE dir = ? AND id != ?", (me["dir"], media_id))}
    for i in list(score):
        if i in same_dir:
            score[i] += 0.1
            why.setdefault(i, {})["folder"] = True
    from .audioclass import MUSIC
    music = {r[0] for r in await store.db.execute_fetchall(f"SELECT media_id FROM media_class WHERE media_id IN {MUSIC}")}
    ids = sorted((i for i in score if i not in music), key=lambda i: -score[i])[:k]  # music: on its own page
    if not ids:
        return []
    marks = ",".join("?" * len(ids))
    rows = {r["id"]: r for r in await store._all(
        f"SELECT m.id, m.name, m.title, m.dated, m.duration, r.language, r.transcript FROM media m LEFT JOIN results r "
        f"ON r.media_id = m.id WHERE m.id IN ({marks})", ids)}
    out = []
    for i in ids:
        r = rows.get(i)
        if not r:
            continue
        theirs = set(tokens(r.pop("transcript") or "", 4, CHAPTER_STOP))
        shared = [w for w in words if w in theirs][:6]
        w = why.get(i, {})
        out.append({**r, "score": round(score[i], 3), "people": sorted(w.get("people", [])), "words": shared,
                    "same_folder": bool(w.get("folder"))})
    return out


# --------------------------------------------------------------------------- #
# The archival description (what IIIF publishes) and access
# --------------------------------------------------------------------------- #
RIGHTS = [
    ("http://creativecommons.org/licenses/by/4.0/", "CC BY 4.0 — Attribution 4.0"),
    ("http://creativecommons.org/licenses/by-sa/4.0/", "CC BY-SA 4.0 — Attribution-ShareAlike 4.0"),
    ("http://creativecommons.org/licenses/by-nc/4.0/", "CC BY-NC 4.0 — Attribution-NonCommercial 4.0"),
    ("http://creativecommons.org/licenses/by-nc-sa/4.0/", "CC BY-NC-SA 4.0 — Attribution-NonCommercial-ShareAlike 4.0"),
    ("http://creativecommons.org/licenses/by-nd/4.0/", "CC BY-ND 4.0 — Attribution-NoDerivatives 4.0"),
    ("http://creativecommons.org/licenses/by-nc-nd/4.0/", "CC BY-NC-ND 4.0 — Attribution-NonCommercial-NoDerivatives 4.0"),
    ("http://creativecommons.org/publicdomain/zero/1.0/", "CC0 1.0 — Public domain dedication"),
    ("http://creativecommons.org/publicdomain/mark/1.0/", "PDM 1.0 — Public domain mark"),
    ("http://rightsstatements.org/vocab/InC/1.0/", "InC — In Copyright"),
    ("http://rightsstatements.org/vocab/InC-EDU/1.0/", "InC-EDU — In Copyright, educational use permitted"),
    ("http://rightsstatements.org/vocab/InC-NC/1.0/", "InC-NC — In Copyright, non-commercial use permitted"),
    ("http://rightsstatements.org/vocab/InC-RUU/1.0/", "InC-RUU — In Copyright, rights-holder(s) unlocatable"),
    ("http://rightsstatements.org/vocab/NoC-US/1.0/", "NoC-US — No Copyright, United States"),
    ("http://rightsstatements.org/vocab/NoC-NC/1.0/", "NoC-NC — No Copyright, non-commercial use only"),
    ("http://rightsstatements.org/vocab/NoC-OKLR/1.0/", "NoC-OKLR — No Copyright, other known legal restrictions"),
    ("http://rightsstatements.org/vocab/NKC/1.0/", "NKC — No Known Copyright"),
    ("http://rightsstatements.org/vocab/CNE/1.0/", "CNE — Copyright Not Evaluated"),
    ("http://rightsstatements.org/vocab/UND/1.0/", "UND — Copyright Undetermined"),
]
DCTERMS = ["alternative", "abstract", "audience", "bibliographicCitation", "contributor", "coverage", "created",
           "creator", "date", "educationLevel", "extent", "isPartOf", "hasPart", "isVersionOf", "language", "medium",
           "provenance", "publisher", "references", "relation", "rightsHolder", "source", "spatial", "subject",
           "tableOfContents", "temporal", "type"]
ACCESS = ("private", "restricted", "public")
OPEN_PARTS = ("media", "text", "index")
_LANG = re.compile(r"^(none|[a-z]{2,3}(-[A-Za-z0-9]{2,8})*)$")


def _url(v: Any, what: str) -> str:
    v = str(v or "").strip()
    if v and not re.match(r"^https?://\S+$", v):
        raise ValueError(f"{what}: a web address (http:// or https://), not {v!r}")
    return v


def _langmap(v: Any, what: str) -> Dict[str, str]:
    if v in (None, ""):
        return {}
    if isinstance(v, str):
        return {"none": v.strip()} if v.strip() else {}
    if not isinstance(v, dict):
        raise ValueError(f"{what}: text per language, like {{\"en\": \"...\"}}")
    out = {}
    for k, text in v.items():
        k = str(k).strip() or "none"
        if not _LANG.match(k):
            raise ValueError(f"{what}: {k!r} isn't a language code (en, ur, ur-Latn, none)")
        if str(text or "").strip():
            out[k] = str(text).strip()
    return out


def clean_description(d: Dict[str, Any]) -> Dict[str, Any]:
    """Check and tidy an archival description; unknown keys are refused."""
    known = {"label", "summary", "navDate", "languages", "people", "subjects", "rights", "requiredStatement",
             "provider", "homepage", "identifiers", "related", "pairs", "dcterms", "open"}
    extra = set(d) - known
    if extra:
        raise ValueError(f"unknown parts: {', '.join(sorted(extra))}")
    out: Dict[str, Any] = {}
    if "label" in d:
        out["label"] = _langmap(d["label"], "titles")
    if "summary" in d:
        out["summary"] = _langmap(d["summary"], "summaries")
    if d.get("navDate"):
        from .select import parse_when
        try:
            parse_when(str(d["navDate"]))
        except ValueError:
            raise ValueError(f"date: {d['navDate']!r} isn't a date (2024-03-01, or with a time)") from None
        out["navDate"] = str(d["navDate"]).strip()
    if "languages" in d:
        langs = [str(x).strip() for x in d.get("languages") or [] if str(x).strip()]
        bad = [x for x in langs if not _LANG.match(x)]
        if bad:
            raise ValueError(f"languages: {', '.join(bad)} aren't language codes (en, ur, ur-Latn)")
        out["languages"] = list(dict.fromkeys(langs))
    if "people" in d:
        people = []
        for p in d.get("people") or []:
            name = str((p or {}).get("name") or "").strip()
            if not name:
                continue
            role = str(p.get("role") or "contributor").lower()
            if role not in ("creator", "contributor"):
                raise ValueError(f"{name}: creator or contributor, not {role!r}")
            people.append({"name": name, "role": role, **({"voice": str(p["voice"])} if p.get("voice") else {})})
        out["people"] = people
    if "subjects" in d:
        out["subjects"] = list(dict.fromkeys(str(x).strip() for x in d.get("subjects") or [] if str(x).strip()))
    if "rights" in d:
        r = str(d.get("rights") or "").strip()
        if r and not re.match(r"^https?://(creativecommons\.org/(licenses|publicdomain)/|rightsstatements\.org/vocab/)", r):
            raise ValueError("rights: a Creative Commons licence or a RightsStatements.org statement (its web address)")
        out["rights"] = r
    if "requiredStatement" in d:
        rs = d.get("requiredStatement") or {}
        if isinstance(rs, str):
            rs = {"label": "Attribution", "value": rs}
        out["requiredStatement"] = {"label": str(rs.get("label") or "Attribution").strip(),
                                    "value": str(rs.get("value") or "").strip()}
    if "provider" in d:
        pv = d.get("provider") or {}
        out["provider"] = {"label": str(pv.get("label") or "").strip(),
                           "homepage": _url(pv.get("homepage"), "provider's homepage"),
                           "logo": _url(pv.get("logo"), "provider's logo")}
    if "homepage" in d:
        out["homepage"] = _url(d.get("homepage"), "homepage")
    if "identifiers" in d:
        out["identifiers"] = [str(x).strip() for x in d.get("identifiers") or [] if str(x).strip()]
    if "related" in d:
        out["related"] = [{"label": str(x.get("label") or "").strip(), "url": _url(x.get("url"), "related link")}
                          for x in d.get("related") or [] if (x or {}).get("url")]
    if "pairs" in d:
        out["pairs"] = [{"label": str(x.get("label") or "").strip(), "value": str(x.get("value") or "").strip()}
                        for x in d.get("pairs") or [] if (x or {}).get("label") and (x or {}).get("value")]
    if "dcterms" in d:
        terms = []
        for x in d.get("dcterms") or []:
            term, value = str((x or {}).get("term") or "").strip(), str((x or {}).get("value") or "").strip()
            if not term or not value:
                continue
            if term not in DCTERMS:
                raise ValueError(f"dcterms:{term} isn't one this knows ({', '.join(DCTERMS)})")
            terms.append({"term": term, "value": value})
        out["dcterms"] = terms
    if "open" in d:
        op = d.get("open") or {}
        out["open"] = {k: bool(op.get(k, True)) for k in OPEN_PARTS}
    return out


async def description(store, media_id: int) -> Dict[str, Any]:
    m = await store._one("SELECT id, title, description, dated, date_set, language, descriptive, access FROM media m "
                         "LEFT JOIN results r ON r.media_id = m.id WHERE m.id = ?", (media_id,))
    if not m:
        raise LookupError("no such recording")
    try:
        d = json.loads(m["descriptive"] or "{}")
    except ValueError:
        d = {}
    d.setdefault("open", {k: True for k in OPEN_PARTS})
    return {"description": d, "access": m["access"] or "private", "rights": RIGHTS, "dcterms": DCTERMS,
            "title": m["title"], "summary": m["description"], "dated": m["dated"], "language": m["language"]}


async def describe(store, media_id: int, changes: Dict[str, Any]) -> Dict[str, Any]:
    """Merge changes into the archival description (a part set to null goes); access on its own key."""
    cur = (await description(store, media_id))["description"]
    access = changes.pop("access", None) if isinstance(changes, dict) else None
    if access is not None and access not in ACCESS:
        raise ValueError(f"access: {', '.join(ACCESS)}")
    gone = [k for k, v in changes.items() if v is None]
    new = {**cur, **clean_description({k: v for k, v in changes.items() if v is not None})}
    for k in gone:
        new.pop(k, None)
    await store.db.execute("UPDATE media SET descriptive = ?, extra_at = NULL" + (", access = ?" if access else "")
                           + " WHERE id = ?", (json.dumps(new, ensure_ascii=False), *([access] if access else []),
                                               media_id))
    await store.db.commit()
    return await description(store, media_id)


def description_text(d: Dict[str, Any]) -> str:
    """The searchable words of a description."""
    parts: List[str] = []
    for k in ("label", "summary"):
        parts += list((d.get(k) or {}).values())
    parts += [p["name"] for p in d.get("people") or []]
    parts += d.get("subjects") or []
    parts += d.get("identifiers") or []
    parts += [x["label"] for x in d.get("related") or [] if x.get("label")]
    parts += [f"{x['label']} {x['value']}" for x in d.get("pairs") or []]
    parts += [x["value"] for x in d.get("dcterms") or []]
    rs = d.get("requiredStatement") or {}
    parts += [rs.get("value") or "", (d.get("provider") or {}).get("label") or ""]
    return " ".join(p for p in parts if p)

