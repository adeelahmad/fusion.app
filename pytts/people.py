"""People: everything about one voice across the archive - where they speak (recordings and moments),
how much and with whom, the words that are theirs, and the tone of what they say over time.

Sentiment is estimated per line, from the English (the line itself, or its translation) with VADER
when it's installed, plus a small Roman Urdu word list for lines without English; it's kept in
line_scores and recomputed when a line changes. It's a rough reading of words, not of voices."""

import hashlib
import math
import re
from typing import Any, Dict, List, Optional, Tuple

from .audioclass import MUSIC

from . import words as W

UR_LEXICON = {
    # positive
    "khush": 2.0, "khushi": 2.0, "shukriya": 1.5, "shukria": 1.5, "shukar": 1.5, "alhamdulillah": 1.5, "mubarak": 2.0,
    "mubarakbaad": 2.0, "pyar": 2.0, "pyaar": 2.0, "pyara": 2.0, "pyari": 2.0, "khoobsurat": 2.0, "khubsurat": 2.0,
    "behtareen": 2.5, "behtar": 1.0, "zabardast": 2.5, "kamaal": 2.5, "kamal": 2.0, "umda": 2.0, "shandar": 2.5,
    "shaandaar": 2.5, "maza": 1.5, "mazaa": 1.5, "mazay": 1.5, "sukoon": 2.0, "aaram": 1.0, "barkat": 1.5,
    "waah": 2.0, "wah": 1.5, "badhiya": 2.0, "badiya": 2.0, "acha": 0.6, "accha": 0.6, "achha": 0.6, "achi": 0.8,
    "achay": 0.8, "theek": 0.3, "thik": 0.3, "bilkul": 0.4, "jeet": 1.5, "kamyab": 2.0, "kamiyab": 2.0, "dua": 1.0,
    "duaen": 1.0, "fikr": -1.0, "khair": 0.8, "haseen": 2.0, "dost": 0.8, "mohabbat": 2.0, "izzat": 1.5,
    "tareef": 1.5, "inaam": 1.5, "tohfa": 1.5, "jashn": 2.0, "shaadi": 0.5,
    # negative
    "bura": -2.0, "buri": -2.0, "buray": -2.0, "ghalat": -1.5, "galat": -1.5, "pareshan": -2.0, "pareshani": -2.0,
    "masla": -1.5, "masail": -1.5, "takleef": -2.0, "dukh": -2.5, "gham": -2.5, "udaas": -2.0, "udas": -2.0,
    "ghussa": -2.5, "gussa": -2.5, "naraz": -2.0, "naraaz": -2.0, "bekaar": -2.0, "bekar": -2.0, "bakwas": -2.5,
    "mushkil": -1.5, "darr": -2.0, "dar": -0.5, "khatra": -2.0, "khatarnak": -2.5, "beemar": -2.0, "bimar": -2.0,
    "beemari": -2.0, "bimari": -2.0, "nuqsan": -2.0, "nuksan": -2.0, "afsos": -2.0, "thakan": -1.0, "thaka": -1.0,
    "mehenga": -1.0, "mehnga": -1.0, "kharab": -2.0, "ganda": -2.0, "gandi": -2.0, "jhagra": -2.5, "jhagda": -2.5,
    "larai": -2.5, "ladai": -2.5, "tension": -1.5, "rona": -2.0, "ro": -1.0, "sharam": -1.5, "sharmindagi": -2.0,
    "maut": -3.0, "intiqal": -2.5, "haadsa": -3.0, "hadsa": -3.0, "chot": -2.0, "dard": -2.0, "kamzor": -1.0,
    "nafrat": -3.0, "jhoot": -2.0, "dhoka": -2.5, "chori": -2.5, "qarz": -1.0, "karz": -1.0,
}
NEGATORS = {"nahi", "nahin", "nai", "na", "mat", "not", "no", "never", "nhi"}
EN_FALLBACK = {"good": 1.9, "great": 3.1, "love": 3.2, "happy": 2.7, "thanks": 1.9, "thank": 1.5, "nice": 1.8,
               "beautiful": 2.9, "excellent": 2.7, "wonderful": 2.7, "glad": 2.0, "congratulations": 2.9, "fine": 0.8,
               "bad": -2.5, "sad": -2.1, "angry": -2.3, "problem": -1.7, "problems": -1.7, "worried": -1.9,
               "sorry": -0.3, "terrible": -2.1, "hate": -2.7, "sick": -1.9, "pain": -2.3, "expensive": -1.0,
               "late": -0.8, "wrong": -2.1, "difficult": -1.5, "afraid": -2.0, "upset": -1.6, "worse": -2.1}
_vader = None


def _analyzer():
    global _vader
    if _vader is None:
        try:
            from vaderSentiment.vaderSentiment import SentimentIntensityAnalyzer
            _vader = SentimentIntensityAnalyzer()
        except Exception:
            _vader = False
    return _vader or None


def _lexicon(text: str, lexicon: Dict[str, float]) -> Optional[float]:
    toks = [W.norm(t) for t in W.TOKEN.findall(text or "")]
    total, hits = 0.0, 0
    for i, t in enumerate(toks):
        v = lexicon.get(t)
        if v is None:
            continue
        near = set(toks[i + 1:i + 3]) | set(toks[max(0, i - 2):i])  # "acha nahi", "not good"
        if near & NEGATORS:
            v = -0.75 * v
        total += v
        hits += 1
    if not hits:
        return None
    return total / math.sqrt(total * total + 15)  # VADER's squash to -1..1


def score(text: str, translation: Optional[str] = None, language: Optional[str] = None) -> Tuple[float, str]:
    """(-1..1, how): English through VADER (or a small word list), Roman Urdu through its word list."""
    english = text if (language or "").startswith("en") or (not translation and not _lexicon(text, UR_LEXICON)) \
        else (translation or "")
    va = _analyzer()
    if english and va:
        s = va.polarity_scores(english)["compound"]
        if s or not translation:
            return round(float(s), 3), "vader"
    ur = _lexicon(text, UR_LEXICON)
    if ur is not None:
        return round(ur, 3), "lexicon"
    en = _lexicon(english or text, EN_FALLBACK)
    return (round(en, 3), "lexicon") if en is not None else (0.0, "neutral")


# --------------------------------------------------------------------------- #
# the profile
# --------------------------------------------------------------------------- #
async def _voice(store, name: str) -> Dict[str, Any]:
    v = await store._one("SELECT id, name, COALESCE(auto, 0) AS auto, created, updated FROM voices WHERE name = ? "
                         "COLLATE NOCASE", (name,))
    if not v:
        raise LookupError(f"no voice called {name!r}")
    return v


# music is left out (it has its own page)
LINES_OF = ("FROM segments s JOIN speakers sp ON sp.media_id = s.media_id AND sp.label = s.speaker "
            f"JOIN media m ON m.id = s.media_id WHERE sp.voice_id = ? AND s.text != '' AND s.media_id NOT IN {MUSIC}")


async def profile(store, name: str) -> Dict[str, Any]:
    v = await _voice(store, name)
    vid = v["id"]
    n_rec, secs, first, last = (await store.db.execute_fetchall(
        "SELECT COUNT(DISTINCT sp.media_id), COALESCE(SUM(sp.seconds), 0), MIN(m.dated), MAX(m.dated) FROM speakers sp "
        f"JOIN media m ON m.id = sp.media_id WHERE sp.voice_id = ? AND sp.media_id NOT IN {MUSIC}", (vid,)))[0]
    n_lines = (await store.db.execute_fetchall(f"SELECT COUNT(*) {LINES_OF}", (vid,)))[0][0]
    together = await store._all(
        "SELECT v2.name, COALESCE(v2.auto, 0) AS auto, COUNT(DISTINCT sp2.media_id) AS recordings, "
        "ROUND(SUM(sp2.seconds) / 60.0, 1) AS minutes FROM speakers sp JOIN speakers sp2 ON sp2.media_id = sp.media_id "
        "AND sp2.id != sp.id JOIN voices v2 ON v2.id = sp2.voice_id WHERE sp.voice_id = ? AND v2.id != ? "
        f"AND sp.media_id NOT IN {MUSIC} GROUP BY v2.id ORDER BY recordings DESC, minutes DESC LIMIT 12", (vid, vid))
    by_month = await store._all(
        "SELECT strftime('%Y-%m', m.dated, 'unixepoch', 'localtime') AS month, COUNT(DISTINCT sp.media_id) AS recordings, "
        "ROUND(SUM(sp.seconds) / 60.0, 1) AS minutes FROM speakers sp JOIN media m ON m.id = sp.media_id "
        f"WHERE sp.voice_id = ? AND m.dated IS NOT NULL AND sp.media_id NOT IN {MUSIC} GROUP BY 1 ORDER BY 1", (vid,))
    recordings = await store._all(
        "SELECT m.id, m.name, m.dated, m.duration, sp.seconds, sp.turns, sp.label, "
        "(SELECT COUNT(*) FROM segments s WHERE s.media_id = m.id AND s.speaker = sp.label) AS lines "
        f"FROM speakers sp JOIN media m ON m.id = sp.media_id WHERE sp.voice_id = ? AND sp.media_id NOT IN {MUSIC} "
        "ORDER BY m.dated DESC LIMIT 200", (vid,))
    share = await store._all(
        "SELECT sp.media_id, sp.seconds, (SELECT SUM(x.seconds) FROM speakers x WHERE x.media_id = sp.media_id) AS total "
        f"FROM speakers sp WHERE sp.voice_id = ? AND sp.media_id NOT IN {MUSIC}", (vid,))
    talk_share = round(100 * sum(r["seconds"] or 0 for r in share) / max(1e-9, sum(r["total"] or 0 for r in share)), 1) \
        if share else 0
    notes = await store._all("SELECT id, title, created, model FROM ai_docs WHERE voice = ? ORDER BY created DESC",
                             (v["name"],))
    return {"voice": v, "stats": {"recordings": n_rec, "seconds": secs, "lines": n_lines, "first": first, "last": last,
                                  "talk_share": talk_share},
            "together": together, "by_month": by_month, "recordings": recordings, "notes": notes}


async def feed(store, name: str, page: int = 1, per_page: int = 10, lines_each: int = 6,
               q: str = "") -> Dict[str, Any]:
    """Where they speak, newest recordings first: their lines with times (all that match `q`, else the first few)."""
    v = await _voice(store, name)
    total = (await store.db.execute_fetchall(
        f"SELECT COUNT(DISTINCT sp.media_id) FROM speakers sp WHERE sp.voice_id = ? AND sp.media_id NOT IN {MUSIC}",
        (v["id"],)))[0][0]
    recs = await store._all(
        "SELECT m.id, m.name, m.dated, m.duration, sp.label, sp.seconds FROM speakers sp JOIN media m ON m.id = sp.media_id "
        f"WHERE sp.voice_id = ? AND sp.media_id NOT IN {MUSIC} ORDER BY m.dated DESC, m.id DESC LIMIT ? OFFSET ?",
        (v["id"], per_page, (max(1, page) - 1) * per_page))
    for r in recs:
        args: List[Any] = [r["id"], r["label"]]
        extra = ""
        if q.strip():
            extra = " AND instr(lower(s.text), lower(?)) > 0"
            args.append(q.strip())
        r["lines"] = await store._all(f"SELECT s.idx, s.t0, s.t1, s.text, s.translation FROM segments s WHERE "
                                      f"s.media_id = ? AND s.speaker = ? AND s.text != ''{extra} ORDER BY s.idx LIMIT ?",
                                      [*args, lines_each])
        r["count"] = (await store.db.execute_fetchall(f"SELECT COUNT(*) FROM segments s WHERE s.media_id = ? AND "
                                                      f"s.speaker = ? AND s.text != ''{extra}", args))[0][0]
    return {"total": total, "page": page, "per_page": per_page, "recordings": recs}


async def sentiment(store, name: str, limit_lines: int = 20000) -> Dict[str, Any]:
    """Tone of their lines: per month and per recording, and their most positive / negative lines."""
    v = await _voice(store, name)
    rows = await store._all(
        f"SELECT s.media_id, s.idx, s.t0, s.text, s.translation, s.language, m.name, m.dated, ls.sentiment, ls.digest, "
        f"ls.method {LINES_OF.replace('WHERE', 'LEFT JOIN line_scores ls ON ls.media_id = s.media_id AND ls.idx = s.idx WHERE', 1)} "
        f"ORDER BY m.dated, s.idx LIMIT ?", (v["id"], limit_lines))
    fresh = []
    for r in rows:
        digest = hashlib.sha1(f"{r['text']}|{r['translation'] or ''}".encode()).hexdigest()[:16]
        if r["sentiment"] is None or r["digest"] != digest:
            s, how = score(r["text"], r["translation"], r["language"])
            r["sentiment"], r["method"] = s, how
            fresh.append((r["media_id"], r["idx"], s, how, digest))
    if fresh:
        await store.db.executemany("INSERT INTO line_scores(media_id, idx, sentiment, method, digest) VALUES "
                                   "(?, ?, ?, ?, ?) ON CONFLICT(media_id, idx) DO UPDATE SET sentiment = excluded.sentiment,"
                                   " method = excluded.method, digest = excluded.digest", fresh)
        await store.db.commit()
    import time as _t
    months: Dict[str, List[float]] = {}
    recs: Dict[int, Dict[str, Any]] = {}
    for r in rows:
        if r["dated"]:
            months.setdefault(_t.strftime("%Y-%m", _t.localtime(r["dated"])), []).append(r["sentiment"])
        rec = recs.setdefault(r["media_id"], {"id": r["media_id"], "name": r["name"], "dated": r["dated"], "scores": []})
        rec["scores"].append(r["sentiment"])
    scored = [r for r in rows if r["method"] != "neutral"]
    methods: Dict[str, int] = {}
    for r in rows:
        methods[r["method"]] = methods.get(r["method"], 0) + 1

    def line(r):
        return {"media_id": r["media_id"], "name": r["name"], "idx": r["idx"], "t0": r["t0"], "text": r["text"],
                "translation": r["translation"], "sentiment": r["sentiment"]}
    return {
        "lines": len(rows), "scored": len(scored), "methods": methods, "vader": bool(_analyzer()),
        "average": round(sum(r["sentiment"] for r in scored) / len(scored), 3) if scored else 0.0,
        "by_month": [{"month": k, "average": round(sum(v_) / len(v_), 3), "lines": len(v_),
                      "positive": sum(1 for x in v_ if x >= 0.05), "negative": sum(1 for x in v_ if x <= -0.05)}
                     for k, v_ in sorted(months.items())],
        "by_recording": sorted(({"id": x["id"], "name": x["name"], "dated": x["dated"], "lines": len(x["scores"]),
                                 "average": round(sum(x["scores"]) / len(x["scores"]), 3)} for x in recs.values()),
                               key=lambda x: -(x["dated"] or 0))[:60],
        "most_positive": [line(r) for r in sorted(scored, key=lambda r: -r["sentiment"])[:8] if r["sentiment"] > 0],
        "most_negative": [line(r) for r in sorted(scored, key=lambda r: r["sentiment"])[:8] if r["sentiment"] < 0],
    }


async def lines_for_ai(store, name: str, limit_chars: int = 400000) -> List[str]:
    """Their lines as '[#id @ hh:mm:ss] text', oldest first, for an AI profile."""
    from .text import hms
    v = await _voice(store, name)
    out, size = [], 0
    for r in await store._all(f"SELECT s.media_id, s.t0, s.text, m.name, m.dated {LINES_OF} ORDER BY m.dated, s.idx",
                              (v["id"],)):
        line = f"[#{r['media_id']} @ {hms(r['t0'])}] {r['text']}"
        size += len(line) + 1
        if size > limit_chars:
            break
        out.append(line)
    return out


def _unused(x: str) -> str:
    return re.sub("", "", x)
