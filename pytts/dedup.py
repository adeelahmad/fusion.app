"""Duplicates across the library: recordings that are the same file, the same sound once decoded, or whose
transcripts say the same thing - over the whole library, a search's results, or some collections.

Transcripts are compared word for word (the share of words that line up, in order: 1.0 is the same text). Pairs at
dedup_same (0.97) or more are duplicates: each group keeps one (transcribed, not a copy of another's transcript,
edited by hand, then the oldest) and the others can be hidden in one go. Pairs from dedup_review (0.80) up to it
are for you to look at side by side, or for the AI, which reads both and says whether they're the same conversation
and which to keep. "Not duplicates" is remembered: that pair isn't asked about again.

A hidden duplicate stays in the catalogue, with what it's a duplicate of (media_dupes); its class is 'duplicate'
while it's hidden, so it's left out of search, the library, collections, people, the graph and the dashboard as music
is (audioclass.MUSIC). Undo puts it back as it was.

Finding pairs to compare without comparing every pair: each transcript's word pairs as a MinHash signature, put in
buckets by bands of it (locality-sensitive hashing); recordings sharing a bucket, of about the same length, whose
signatures agree enough, are compared."""

import difflib
import hashlib
import json
import re
import time
import unicodedata
from typing import Any, Callable, Dict, Iterable, List, Optional, Sequence, Set, Tuple

import numpy as np

from .audioclass import MUSIC

WORD = re.compile(r"[^\W_]+", re.U)
PERMS, BANDS = 60, 20          # 20 bands of 3: a pair whose word pairs are half the same shares a bucket 93% of the time
ROWS = PERMS // BANDS
ESTIMATE = 0.25                # signatures agreeing less than this aren't compared
LENGTH = 0.6                   # nor recordings one of which is less than this share of the other's length
MAX_PAIRS = 200000
MASK = (1 << 61) - 1
_rng = np.random.default_rng(20261130)
_A = _rng.integers(1, MASK, PERMS, dtype=np.uint64)
_B = _rng.integers(0, MASK, PERMS, dtype=np.uint64)
Log = Callable[[str], None]


def words(text: str) -> List[str]:
    return WORD.findall(unicodedata.normalize("NFKC", text or "").casefold())


def signature(ws: Sequence[str]) -> Optional[np.ndarray]:
    """MinHash over the transcript's word pairs (None: too short to say)."""
    if len(ws) < 8:
        return None
    grams = {" ".join(ws[i:i + 2]) for i in range(len(ws) - 1)}
    h = np.fromiter((int.from_bytes(hashlib.blake2b(g.encode(), digest_size=8).digest(), "little") & MASK
                     for g in grams), dtype=np.uint64, count=len(grams))
    # (a*h + b) mod p, kept below 2^61 with Python ints for the products' size: numpy's uint64 overflows, so the
    # hash is folded to 32 bits first and the arithmetic done in uint64 without overflow
    h32 = (h ^ (h >> np.uint64(32))) & np.uint64(0xFFFFFFFF)
    a32 = _A & np.uint64(0xFFFFFFFF)
    b32 = _B & np.uint64(0xFFFFFFFF)
    vals = (h32[:, None] * a32[None, :] + b32[None, :]) % np.uint64((1 << 61) - 1)
    return vals.min(axis=0)


def candidates(sigs: Dict[int, np.ndarray], lengths: Dict[int, int]) -> List[Tuple[int, int, float]]:
    """Pairs worth comparing: sharing a bucket, of about the same length, signatures agreeing enough."""
    buckets: Dict[Tuple[int, bytes], List[int]] = {}
    for mid, sig in sigs.items():
        for b in range(BANDS):
            buckets.setdefault((b, sig[b * ROWS:(b + 1) * ROWS].tobytes()), []).append(mid)
    seen: Set[Tuple[int, int]] = set()
    out: List[Tuple[int, int, float]] = []
    for ids in buckets.values():
        if len(ids) < 2 or len(ids) > 500:  # (a bucket everyone is in says nothing)
            continue
        for i in range(len(ids)):
            for j in range(i + 1, len(ids)):
                a, b = min(ids[i], ids[j]), max(ids[i], ids[j])
                if (a, b) in seen:
                    continue
                seen.add((a, b))
                la, lb = lengths[a], lengths[b]
                if min(la, lb) < LENGTH * max(la, lb):
                    continue
                est = float(np.mean(sigs[a] == sigs[b]))
                if est >= ESTIMATE:
                    out.append((a, b, est))
                if len(out) >= MAX_PAIRS:
                    return out
    return out


def similarity(a: Sequence[str], b: Sequence[str]) -> float:
    """The share of words that line up, in order (1.0: the same words)."""
    if not a and not b:
        return 1.0
    sm = difflib.SequenceMatcher(None, a, b, autojunk=len(a) + len(b) > 6000)
    if sm.real_quick_ratio() < 0.3 or sm.quick_ratio() < 0.3:
        return sm.quick_ratio()
    return sm.ratio()


# --------------------------------------------------------------------------- the catalogue
async def transcribed(store, ids: Optional[Sequence[int]] = None) -> List[Dict[str, Any]]:
    """The recordings to look at: transcribed, not set apart (music, hidden duplicates); all, or of these."""
    cond, args = "", []
    if ids is not None:
        ids = list(ids)
        if not ids:
            return []
        cond = f" AND m.id IN ({', '.join('?' * len(ids))})"
        args = ids
    return await store._all(
        "SELECT m.id, m.name, m.title, m.dir, m.dated, m.duration, m.size, m.content_key, m.audio_key, r.kind, "
        f"r.reused_from, r.edited FROM media m JOIN results r ON r.media_id = m.id WHERE r.kind IN ('ok', 'english') "
        f"AND m.id NOT IN {MUSIC}{cond} ORDER BY m.id", args)


async def texts(store, ids: Sequence[int]) -> Dict[int, List[str]]:
    out: Dict[int, List[str]] = {i: [] for i in ids}
    ids = list(ids)
    for k in range(0, len(ids), 400):
        part = ids[k:k + 400]
        rows = await store.db.execute_fetchall(
            f"SELECT media_id, text FROM segments WHERE media_id IN ({', '.join('?' * len(part))}) "
            "ORDER BY media_id, idx", part)
        for mid, text in rows:
            out[mid].extend(words(text))
    return out


def _keeper_order(r: Dict[str, Any]) -> Tuple:
    """Which of a group stays: transcribed, its own transcript (not a copy of another's), edited by hand, oldest."""
    return (r["kind"] != "ok", r.get("reused_from") is not None, not r.get("edited"), r["id"])


async def distinct_pairs(store) -> Set[Tuple[int, int]]:
    return {(r[0], r[1]) for r in await store.db.execute_fetchall(
        "SELECT a, b FROM dupe_pairs WHERE verdict = 'distinct'")}


async def scan(store, ids: Optional[Sequence[int]] = None, same: float = 0.97, review: float = 0.80,
               log: Log = lambda m: None, progress: Optional[Callable[[int, int], None]] = None) -> Dict[str, Any]:
    """Duplicates among these recordings (all transcribed ones when None): {groups: [{keep, copies, items, why}],
    maybe: [{a, b, score}], ...}."""
    t0 = time.time()
    rows = await transcribed(store, ids)
    info = {r["id"]: r for r in rows}
    told_apart = await distinct_pairs(store)
    pairs: Dict[Tuple[int, int], Tuple[float, str]] = {}
    # the same file, the same sound: duplicates whatever the transcripts say
    for key in ("content_key", "audio_key"):
        by: Dict[str, List[int]] = {}
        for r in rows:
            if r[key]:
                by.setdefault(r[key], []).append(r["id"])
        for group in by.values():
            for i in range(len(group)):
                for j in range(i + 1, len(group)):
                    a, b = min(group[i], group[j]), max(group[i], group[j])
                    pairs[(a, b)] = (1.0, "same file" if key == "content_key" else "same sound")
    log(f"reading {len(rows)} transcripts")
    words_of = await texts(store, [r["id"] for r in rows])
    sigs = {mid: s for mid, ws in words_of.items() if (s := signature(ws)) is not None}
    lengths = {mid: len(ws) for mid, ws in words_of.items()}
    cands = candidates(sigs, lengths)
    log(f"comparing {len(cands)} pairs of transcripts that look alike")
    for n, (a, b, _est) in enumerate(cands):
        if (a, b) in pairs or (a, b) in told_apart:
            continue
        score = similarity(words_of[a], words_of[b])
        if score >= review:
            pairs[(a, b)] = (round(score, 4), "same words" if score >= 0.9999 else "alike")
        if progress and n % 20 == 0:
            progress(n, len(cands))
    if progress:
        progress(len(cands), len(cands))
    # duplicates: grouped (union of the pairs at `same` or more); the rest to look at
    up: Dict[int, int] = {}

    def top(i: int) -> int:
        while up.get(i, i) != i:
            up[i] = up.get(up[i], up[i])
            i = up[i]
        return i
    maybe = []
    for (a, b), (score, how) in sorted(pairs.items()):
        if score >= same and (a, b) not in told_apart:
            ra, rb = top(a), top(b)
            if ra != rb:
                up[max(ra, rb)] = min(ra, rb)
        elif (a, b) not in told_apart:
            keep, other = sorted((info[a], info[b]), key=_keeper_order)
            maybe.append({"a": a, "b": b, "score": score, "how": how, "keep": keep["id"],
                          "items": [_item(info[a]), _item(info[b])]})
    members: Dict[int, List[Dict[str, Any]]] = {}
    for (a, b), (score, how) in pairs.items():
        if score >= same and (a, b) not in told_apart:
            for x in (a, b):
                members.setdefault(top(x), [])
    for x in list(info):
        root = top(x)
        if root in members and info[x] not in members[root]:
            members[root].append(info[x])
    groups = []
    for root, ms in members.items():
        if len(ms) < 2:
            continue
        ms.sort(key=_keeper_order)
        keep = ms[0]["id"]
        best = {}
        for m in ms[1:]:
            a, b = min(keep, m["id"]), max(keep, m["id"])
            got = pairs.get((a, b))
            if got is None:  # (in the group through another copy)
                got = next(((s, h) for (x, y), (s, h) in pairs.items() if m["id"] in (x, y) and s >= same), (same, "alike"))
            best[m["id"]] = {"score": got[0], "how": got[1]}
        groups.append({"keep": keep, "copies": [m["id"] for m in ms[1:]], "items": [_item(m) for m in ms],
                       "scores": best})
    groups.sort(key=lambda g: g["keep"])
    going = {c for g in groups for c in g["copies"]}  # (a copy about to be hidden isn't asked about as well)
    maybe = [m for m in maybe if m["a"] not in going and m["b"] not in going]
    maybe.sort(key=lambda p: -p["score"])
    return {"groups": groups, "maybe": maybe, "copies": sum(len(g["copies"]) for g in groups),
            "recordings": len(rows), "compared": len(cands), "same": same, "review": review,
            "seconds": round(time.time() - t0, 1)}


def _item(r: Dict[str, Any]) -> Dict[str, Any]:
    return {k: r.get(k) for k in ("id", "name", "title", "dir", "dated", "duration", "size", "kind", "reused_from",
                                  "edited")}


async def compare(store, a: int, b: int) -> Dict[str, Any]:
    """Two transcripts side by side: the stretches that are the same and those that differ, in order."""
    from .audioclass import CLASS
    rows = {r["id"]: r for r in await store._all(
        f"SELECT m.id, m.name, m.title, m.dir, m.dated, m.duration, m.size, r.kind, r.reused_from, r.edited, "
        f"r.language, {CLASS} AS class FROM media m LEFT JOIN results r ON r.media_id = m.id WHERE m.id IN (?, ?)",
        (a, b))}
    if a not in rows or b not in rows:
        raise LookupError("no such recording")
    speakers = {}
    for mid in (a, b):
        speakers[mid] = [r[0] for r in await store.db.execute_fetchall(
            "SELECT COALESCE(v.name, sp.label) FROM speakers sp LEFT JOIN voices v ON v.id = sp.voice_id "
            "WHERE sp.media_id = ? ORDER BY sp.seconds DESC", (mid,))]
    raw = {}
    for mid in (a, b):
        raw[mid] = " ".join(r[0] for r in await store.db.execute_fetchall(
            "SELECT text FROM segments WHERE media_id = ? AND text != '' ORDER BY idx", (mid,)))
    ta, tb = raw[a].split(), raw[b].split()
    ka, kb = [words(w) for w in ta], [words(w) for w in tb]
    na, nb = [" ".join(x) for x in ka], [" ".join(x) for x in kb]
    sm = difflib.SequenceMatcher(None, na, nb, autojunk=len(na) + len(nb) > 6000)
    parts = []
    for op, i1, i2, j1, j2 in sm.get_opcodes():
        parts.append({"op": op, "a": " ".join(ta[i1:i2]), "b": " ".join(tb[j1:j2])})
    score = similarity([w for x in ka for w in x], [w for x in kb for w in x])
    left, right = rows[a], rows[b]
    return {"a": {**_item(left), "language": left["language"], "class": left["class"], "speakers": speakers[a],
                  "words": len(ta)},
            "b": {**_item(right), "language": right["language"], "class": right["class"], "speakers": speakers[b],
                  "words": len(tb)},
            "score": round(score, 4), "parts": parts,
            "keep": sorted((left, right), key=_keeper_order)[0]["id"]}


# --------------------------------------------------------------------------- the AI's view
JUDGE = """Two transcripts of recordings follow, A and B, with what's known about each. Say whether they are the
same conversation: one recorded twice (two phones, a copy, a re-encoding), or transcribed twice - not two different
conversations about the same things. Small differences in wording, spelling (Roman Urdu is spelled many ways),
speaker labels and where it starts or ends are expected of the same conversation.

Answer with JSON only: {"same": true or false, "confidence": 0 to 1, "keep": "A" or "B" (the better one to keep:
complete, better transcribed, the original), "why": "one or two sentences"}."""


def _excerpt(text: str, limit: int = 9000) -> str:
    if len(text) <= limit:
        return text
    half = limit // 2
    return text[:half] + "\n[...]\n" + text[-half:]


def judge(client, pair: Dict[str, Any]) -> Dict[str, Any]:
    """The AI's verdict on a pair (compare()'s answer): {same, confidence, keep: id, why}."""
    a, b = pair["a"], pair["b"]

    def side(name: str, r: Dict[str, Any], text: str) -> str:
        facts = [f"name: {r.get('title') or r.get('name')}", f"length: {round((r.get('duration') or 0) / 60, 1)} min",
                 f"words: {r.get('words')}", f"speakers: {', '.join(r.get('speakers') or []) or 'unknown'}"]
        if r.get("dated"):
            facts.append("date: " + time.strftime("%Y-%m-%d %H:%M", time.localtime(r["dated"])))
        return f"## {name}\n" + "; ".join(facts) + "\n\n" + _excerpt(text)
    ta = " ".join(p["a"] for p in pair["parts"] if p["a"])
    tb = " ".join(p["b"] for p in pair["parts"] if p["b"])
    reply = client.chat([{"role": "system", "content": JUDGE},
                         {"role": "user", "content": side("A", a, ta) + "\n\n" + side("B", b, tb)}],
                        max_tokens=400, temperature=0, what="Duplicates: are these the same?")
    text = (reply.content or "").strip()
    m = re.search(r"\{.*\}", text, re.S)
    try:
        doc = json.loads(m.group(0) if m else text)
    except (ValueError, AttributeError):
        raise ValueError(f"the AI's answer wasn't JSON: {text[:200]}") from None
    keep = a["id"] if str(doc.get("keep", "A")).strip().upper().startswith("A") else b["id"]
    try:
        conf = max(0.0, min(1.0, float(doc.get("confidence", 0.5))))
    except (TypeError, ValueError):
        conf = 0.5
    return {"a": a["id"], "b": b["id"], "same": bool(doc.get("same")), "confidence": conf, "keep": keep,
            "why": str(doc.get("why") or "")[:500]}


# --------------------------------------------------------------------------- hiding, and undoing it
async def hide(store, pairs: Iterable[Dict[str, Any]], by: str = "you") -> int:
    """Hide each copy as a duplicate of what it's kept for: [{copy, keep, how?, score?}]."""
    n = 0
    now = time.time()
    for p in pairs:
        copy, keep = int(p["copy"]), int(p["keep"])
        if copy == keep:
            continue
        row = await store._one("SELECT chosen FROM media_class WHERE media_id = ?", (copy,))
        already = await store._one("SELECT prior FROM media_dupes WHERE media_id = ?", (copy,))
        prior = already["prior"] if already else (row["chosen"] if row else None)
        exists = await store._one("SELECT id FROM media WHERE id = ?", (copy,))
        if exists is None:
            continue
        await store.db.execute(
            "INSERT INTO media_dupes(media_id, of_id, how, score, by, at, prior) VALUES (?, ?, ?, ?, ?, ?, ?) "
            "ON CONFLICT(media_id) DO UPDATE SET of_id = excluded.of_id, how = excluded.how, score = excluded.score, "
            "by = excluded.by, at = excluded.at",
            (copy, keep, str(p.get("how") or "alike")[:40], p.get("score"), by[:20], now, prior))
        await store.db.execute(
            "INSERT INTO media_class(media_id, chosen, chosen_at) VALUES (?, 'duplicate', ?) ON CONFLICT(media_id) "
            "DO UPDATE SET chosen = 'duplicate', chosen_at = excluded.chosen_at", (copy, now))
        for table in ("kg_evidence", "kg_claims", "kg_files"):  # out of the graph (built again if it's put back)
            await store.db.execute(f"DELETE FROM {table} WHERE media_id = ?", (copy,))
        n += 1
    await store.db.commit()
    return n


async def undo(store, ids: Optional[Iterable[int]] = None) -> int:
    """Put hidden duplicates back as they were (these, or all)."""
    if ids is None:
        rows = await store._all("SELECT media_id, prior FROM media_dupes")
    else:
        ids = [int(i) for i in ids]
        if not ids:
            return 0
        rows = await store._all(f"SELECT media_id, prior FROM media_dupes WHERE media_id IN "
                                f"({', '.join('?' * len(ids))})", ids)
    for r in rows:
        await store.db.execute("UPDATE media_class SET chosen = ?, chosen_at = ? WHERE media_id = ?",
                               (r["prior"], time.time() if r["prior"] else None, r["media_id"]))
        await store.db.execute("DELETE FROM media_dupes WHERE media_id = ?", (r["media_id"],))
    await store.db.commit()
    return len(rows)


async def tell_apart(store, pairs: Iterable[Sequence[int]]) -> int:
    """These pairs aren't duplicates: not asked about again."""
    n = 0
    for a, b in pairs:
        a, b = min(int(a), int(b)), max(int(a), int(b))
        if a == b:
            continue
        await store.db.execute("INSERT INTO dupe_pairs(a, b, verdict, at) VALUES (?, ?, 'distinct', ?) "
                               "ON CONFLICT(a, b) DO UPDATE SET verdict = 'distinct', at = excluded.at", (a, b, time.time()))
        n += 1
    await store.db.commit()
    return n


async def hidden(store) -> List[Dict[str, Any]]:
    """The hidden duplicates, newest first, with what each is a duplicate of."""
    return await store._all(
        "SELECT d.media_id AS id, m.name, m.title, m.dated, m.duration, d.of_id, o.name AS of_name, o.title AS of_title, "
        "d.how, d.score, d.by, d.at FROM media_dupes d JOIN media m ON m.id = d.media_id "
        "LEFT JOIN media o ON o.id = d.of_id ORDER BY d.at DESC, d.media_id")


async def of(store, media_id: int) -> Optional[Dict[str, Any]]:
    """Whether a recording is hidden as a duplicate, and of what."""
    return await store._one(
        "SELECT d.media_id AS id, d.of_id, o.name AS of_name, o.title AS of_title, d.how, d.score, d.by, d.at "
        "FROM media_dupes d LEFT JOIN media o ON o.id = d.of_id WHERE d.media_id = ?", (media_id,))
