"""Word clouds: the words said most (or most distinctively) in a recording, a collection, a search, a
person's lines, or the whole archive - Roman Urdu and English stopwords left out - and an SVG of
them for sharing. Counting is plain Python over the lines in scope; the whole archive and the
"distinctive" weights read the full-text index's own vocabulary (fts5vocab), so both stay quick."""

import html
import math
import re
import unicodedata
from collections import Counter
from typing import Any, Dict, Iterable, List, Optional, Sequence

STOP_EN = frozenset("""
a about above after again against all also am an and any are aren't as at be because been before being below
between both but by can can't cannot could couldn't did didn't do does doesn't doing don't down during each few for
from further get got had hadn't has hasn't have haven't having he he'd he'll he's her here here's hers herself him
himself his how how's i i'd i'll i'm i've if in into is isn't it it's its itself just let's like me more most
mustn't my myself no nor not now of off ok okay on once one only or other ought our ours ourselves out over own
really same shan't she she'd she'll she's should shouldn't so some such than that that's the their theirs them
themselves then there there's these they they'd they'll they're they've this those through to too under until up
us very was wasn't we we'd we'll we're we've were weren't what what's when when's where where's which while who
who's whom why why's will with won't would wouldn't yeah yes you you'd you'll you're you've your yours yourself
yourselves um uh hmm hm oh ah right well know think going go gonna want said say also okay alright actually
""".split())
STOP_UR = frozenset("""
hai hain ho hon hona hota hoti hote hua hui hue huey tha thi the thay thin ka ke ki ko se mein main me mai mujhe
mujh mera meri mere hum ham hamara hamari hamare humara humari humare tum tumhara tumhari tumhare tumhe tumhein aap
ap apka apki apke aapka aapki aapke apna apni apne woh wo vo voh yeh ye yah is us in un iss uss inn unn isko usko
inko unko isne usne inhon unhon unho kya kia kyun kyon kiun kab kaise kaisa kaisi kahan kidhar kaun kis kisi koi
kuch kuchh sab sabhi bhi to toh na nahi nahin nai mat aur ya lekin magar par pe per tak liye liya lie diya diye
dena dene deti deta karo karna karne karte karta karti kar kiya kiye gaya gayi gaye gya gyi gye jana jane jata jati
jate raha rahi rahe rha rhi rhe ga gi ge sakta sakti sakte chahiye wala wali wale abhi ab jab tab phir fir yahan
wahan idhar udhar bas haan han ji jee acha accha achha theek thik thek yaar bhi hee hi ne jo jis jin jaise waise
aise vaise itna utna kitna bohat bahut zyada ziada thoda thora ek do teen hoga hogi honge hoge kahin kabhi sirf
lag lagta lagti rahi wali waala jab ke liye mai mein hy hay hn ha he
""".split())
STOPWORDS = STOP_EN | STOP_UR
TOKEN = re.compile(r"[^\W\d_]+(?:['’][^\W\d_]+)?", re.UNICODE)
FIELDS = {"text": ("s.text", "text"), "transcript": ("s.text", "text"),
          "translation": ("COALESCE(s.translation, '')", "translation"),
          "both": ("(s.text || ' ' || COALESCE(s.translation, ''))", None)}


def norm(word: str) -> str:
    """Lower case, Latin accents off (as the full-text index folds them)."""
    w = word.lower().replace("’", "'")
    if any(ord(c) < 0x250 for c in w):
        w = "".join(c for c in unicodedata.normalize("NFKD", w) if not unicodedata.combining(c))
    return w


def tokens(text: str, min_len: int = 3, stop: Iterable[str] = STOPWORDS) -> List[str]:
    stop = stop if isinstance(stop, (set, frozenset)) else set(stop)
    out = []
    for m in TOKEN.finditer(text or ""):
        w = norm(m.group(0))
        if len(w) >= min_len and w not in stop and w.split("'")[0] not in stop:
            out.append(w)
    return out


def extra_stopwords(setting: str) -> frozenset:
    return frozenset(norm(w) for w in re.split(r"[\s,;]+", setting or "") if w)


async def _vocab(store, column: Optional[str], terms: Optional[Sequence[str]] = None, limit: int = 3000):
    """(term -> lines containing it, term -> times said) from the full-text index."""
    # a temp table: per connection, nothing written to the catalogue (no write lock), and no clash with the
    # 'row' vocabulary repair reads (2.6 and older shared the name segments_vocab, so whichever came first won)
    await store.db.execute("CREATE VIRTUAL TABLE IF NOT EXISTS temp.vocab_col USING fts5vocab(main, segments_fts, 'col')")
    where, args = [], []
    if column:
        where.append("col = ?")
        args.append(column)
    if terms is not None:
        if not terms:
            return {}, {}
        where.append(f"term IN ({', '.join('?' * len(terms))})")
        args += list(terms)
    rows = await store.db.execute_fetchall(
        "SELECT term, SUM(doc), SUM(cnt) FROM temp.vocab_col" + (" WHERE " + " AND ".join(where) if where else "")
        + " GROUP BY term" + ("" if terms is not None else f" ORDER BY 3 DESC LIMIT {int(limit)}"), args)
    return {r[0]: r[1] for r in rows}, {r[0]: r[2] for r in rows}


async def counts(store, media_ids: Optional[Sequence[int]] = None, field: str = "text", top: int = 80,
                 mode: str = "frequent", speaker: Optional[str] = None, extra_stop: Iterable[str] = (),
                 min_len: int = 3, stop: Optional[Iterable[str]] = None) -> Dict[str, Any]:
    """The top words in scope: [{word, count, files, weight}] best first. mode 'distinctive' weighs each
    word by how rare it is across the archive (tf-idf over lines), so a collection's own words rise."""
    expr, column = FIELDS.get(field, FIELDS["text"])
    stop = (frozenset(stop) if stop is not None else STOPWORDS) | frozenset(extra_stop)
    db = store.db
    total_lines = (await db.execute_fetchall("SELECT COUNT(*) FROM segments"))[0][0] or 1
    count: Counter = Counter()
    files: Counter = Counter()
    lines = 0
    if media_ids is None and speaker is None and store.fts and total_lines > 150000:
        _, cnt = await _vocab(store, column)  # the whole archive, straight from the index
        for term, n in cnt.items():
            if len(term) >= min_len and term not in stop and not term.isdigit():
                count[term] = n
        lines = total_lines
    else:
        where, args = [], []
        if media_ids is not None:
            ids = list(media_ids)
            if not ids:
                return {"words": [], "lines": 0, "total": 0, "field": field, "mode": mode}
            where.append(f"s.media_id IN ({', '.join('?' * len(ids))})")
            args += ids
        else:  # the whole archive: music left out (it has its own page)
            from .audioclass import not_music
            where.append(not_music("s.media_id"))
        join = ""
        if speaker:
            join = (" LEFT JOIN speakers sp ON sp.media_id = s.media_id AND sp.label = s.speaker "
                    "LEFT JOIN voices v ON v.id = sp.voice_id")
            where.append("(v.name = ? COLLATE NOCASE OR (v.id IS NULL AND s.speaker = ?))")
            args += [speaker, speaker]
        # A page at a time, each read in one go: a query left open across many fetches kept this connection
        # reading the catalogue as it was, and any write on it meanwhile (another request's) was refused,
        # "database is locked", while other processes wrote.
        sql = (f"SELECT s.id, s.media_id, {expr} FROM segments s{join} WHERE s.id > ?" +
               "".join(" AND " + w for w in where) + " ORDER BY s.id LIMIT 5000")
        seen_in: Dict[str, set] = {}
        last = 0
        while True:
            batch = await db.execute_fetchall(sql, [last, *args])
            if not batch:
                break
            last = batch[-1][0]
            for _, mid, text in batch:
                lines += 1
                for w in tokens(text, min_len, stop):
                    count[w] += 1
                    seen_in.setdefault(w, set()).add(mid)
        files = Counter({w: len(s) for w, s in seen_in.items()})
    if not count:
        return {"words": [], "lines": lines, "total": 0, "field": field, "mode": mode}
    candidates = [w for w, _ in count.most_common(max(top * 6, 300))]
    if mode == "distinctive" and store.fts and (media_ids is not None or speaker):
        df, _ = await _vocab(store, column, candidates)
        scored = {w: count[w] * math.log((total_lines + 1) / (df.get(w, 0) + 1)) for w in candidates}
    else:
        mode = "frequent" if mode != "distinctive" else mode
        scored = {w: float(count[w]) for w in candidates}
    best = sorted(scored, key=lambda w: (-scored[w], w))[:top]
    hi = max(scored[w] for w in best) or 1.0
    words = [{"word": w, "count": count[w], "files": files.get(w), "weight": round(scored[w] / hi, 4)} for w in best]
    return {"words": words, "lines": lines, "total": sum(count.values()), "field": field, "mode": mode}


async def trend(store, word: str, media_ids: Optional[Sequence[int]] = None, field: str = "text") -> List[Dict[str, Any]]:
    """How often a word is said per month (lines with it, per 1000 lines that month)."""
    expr, column = FIELDS.get(field, FIELDS["text"])
    w = norm(word.strip())
    if not w:
        return []
    scope = ""
    args: List[Any] = []
    if media_ids is not None:
        scope = f" AND s.media_id IN ({', '.join('?' * len(media_ids))})"
        args += list(media_ids)
    else:  # the whole archive: music left out (it has its own page)
        from .audioclass import not_music
        scope = " AND " + not_music("s.media_id")
    month = "strftime('%Y-%m', m.dated, 'unixepoch', 'localtime')"
    totals = {r[0]: r[1] for r in await store.db.execute_fetchall(
        f"SELECT {month}, COUNT(*) FROM segments s JOIN media m ON m.id = s.media_id WHERE m.dated IS NOT NULL{scope} "
        f"GROUP BY 1", args)}
    if store.fts:
        q = (f"{column} : " if column else "") + '"' + w.replace('"', '""') + '"*'
        hits = await store.db.execute_fetchall(
            f"SELECT {month}, COUNT(*) FROM segments_fts JOIN segments s ON s.id = segments_fts.rowid JOIN media m ON "
            f"m.id = s.media_id WHERE segments_fts MATCH ? AND m.dated IS NOT NULL{scope} GROUP BY 1", [q, *args])
    else:
        hits = await store.db.execute_fetchall(
            f"SELECT {month}, COUNT(*) FROM segments s JOIN media m ON m.id = s.media_id WHERE lower({expr}) LIKE ? "
            f"AND m.dated IS NOT NULL{scope} GROUP BY 1", [f"%{w}%", *args])
    got = dict(hits)
    return [{"month": k, "lines": got.get(k, 0), "per_1000": round(1000 * got.get(k, 0) / v, 2) if v else 0}
            for k, v in sorted(totals.items())]


def svg(words: List[Dict[str, Any]], width: int = 900, height: int = 440, title: str = "",
        font: str = "Avenir Next, Avenir, Segoe UI, Helvetica, Arial, sans-serif") -> str:
    """A word cloud as SVG: bigger = said more; laid out on a spiral from the middle; no overlaps."""
    placed: List[tuple] = []
    parts = []
    lo, hi = 13.0, min(72.0, height / 5)
    cx, cy = width / 2, height / 2

    def fits(x0, y0, x1, y1):
        if x0 < 4 or y0 < 4 or x1 > width - 4 or y1 > height - 4:
            return False
        return all(x1 <= a or x0 >= c or y1 <= b or y0 >= d for a, b, c, d in placed)
    for i, w in enumerate(words):
        size = lo + (hi - lo) * math.sqrt(max(0.0, w.get("weight", 0)))
        tw = len(w["word"]) * size * 0.56 + 6  # a proportional face averages a bit over half an em per letter
        th = size * 1.05
        t = 0.0
        spot = None
        while t < 120:
            r = 3.2 * t
            x = cx + r * math.cos(t) * (width / height) - tw / 2
            y = cy + r * math.sin(t) - th / 2
            if fits(x, y, x + tw, y + th):
                spot = (x, y)
                break
            t += 0.07
        if spot is None:
            continue
        x, y = spot
        placed.append((x - 2, y - 1, x + tw + 2, y + th + 1))
        ink = "#0e5e63" if i < max(3, len(words) // 10) else "#3c474b"
        parts.append(f'<text x="{x + tw / 2:.1f}" y="{y + th * 0.8:.1f}" font-size="{size:.1f}" text-anchor="middle" '
                     f'fill="{ink}"><title>{html.escape(w["word"])}: {w["count"]}</title>{html.escape(w["word"])}</text>')
    head = f'<title>{html.escape(title)}</title>' if title else ""
    return (f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {width} {height}" width="{width}" height="{height}" '
            f'font-family="{html.escape(font)}" font-weight="600" role="img"><rect width="100%" height="100%" '
            f'fill="#f6f7f5"/>{head}{"".join(parts)}</svg>')
