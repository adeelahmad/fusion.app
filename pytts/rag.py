"""Asking a collection from an index (RAG): its recordings cut into passages of consecutive lines (about
rag_chunk_seconds each, with speakers, timestamps and translations), embedded, and kept in LanceDB; a
question finds the closest passages among the collection's recordings and the AI answers from them, citing
[#id @ hh:mm:ss].

One LanceDB table per embedding model holds every indexed recording, so a recording in several collections is
embedded once; a collection's index is "built" when all its members are in it, and building again only does
what changed (a transcript's digest). Embeddings come from the AI provider (OpenAI-style /embeddings: OpenAI,
Ollama, LM Studio...) or from fastembed on this machine."""

import hashlib
import json
import re
import time
from typing import Any, Callable, Dict, List, Optional, Sequence, Tuple

from . import settings as S

Progress = Optional[Callable[[Dict[str, Any]], None]]
DEFAULT_MODELS = {"openai": "text-embedding-3-small", "ollama": "nomic-embed-text",
                  "lmstudio": "text-embedding-nomic-embed-text-v1.5", "openrouter": "openai/text-embedding-3-small",
                  "fastembed": "sentence-transformers/paraphrase-multilingual-MiniLM-L12-v2"}
_FAST: Dict[str, Any] = {}

SCHEMA = """
CREATE TABLE IF NOT EXISTS rag_index (
  media_id INTEGER NOT NULL REFERENCES media(id) ON DELETE CASCADE, model TEXT NOT NULL, digest TEXT,
  chunks INTEGER, at REAL, PRIMARY KEY (media_id, model));
"""


class Embedder:
    """Text -> unit vectors, from the AI provider or fastembed (local)."""

    def __init__(self, cfg: Any):
        from .llm import Client
        self.cfg = cfg
        kind = (cfg.embed_provider or "auto").lower()
        provider = (cfg.ai_provider or "").lower()
        client = Client.from_settings(cfg)
        if kind == "auto":
            usable = ((provider in ("ollama", "lmstudio") and client.base_url) or
                      (provider in ("openai", "openrouter") and client.key) or
                      (provider == "custom" and client.base_url and cfg.embed_model))
            kind = "ai" if usable else "fastembed"
        if kind not in ("ai", "fastembed"):
            raise ValueError("embed_provider: auto, ai or fastembed")
        self.kind = kind
        self.client = client if kind == "ai" else None
        self.model = cfg.embed_model or DEFAULT_MODELS.get(provider if kind == "ai" else "fastembed") or ""
        if not self.model:
            raise ValueError(f"set embed_model (the {provider} embedding model to use)")
        self.id = f"{kind}:{provider + ':' if kind == 'ai' else ''}{self.model}"

    def __call__(self, texts: Sequence[str]):
        import numpy as np
        if not texts:
            return np.zeros((0, 0), np.float32)
        if self.kind == "ai":
            vecs = []
            for i in range(0, len(texts), 32):
                vecs += self.client.embed(list(texts[i:i + 32]), self.model)
            m = np.asarray(vecs, dtype=np.float32)
        else:
            if self.model not in _FAST:
                from .bootstrap import ensure
                why = ensure(["embed"]).get("embed")
                if why:
                    raise RuntimeError(f"local embeddings need fastembed: {why}")
                from fastembed import TextEmbedding
                _FAST[self.model] = TextEmbedding(self.model, cache_dir=str(S.HOME / "models" / "fastembed"))
            m = np.asarray(list(_FAST[self.model].embed(list(texts))), dtype=np.float32)
        return m / np.maximum(np.linalg.norm(m, axis=1, keepdims=True), 1e-9)


def _db():
    from .bootstrap import ensure
    why = ensure(["rag"]).get("rag")
    if why:
        raise RuntimeError(f"collection indexes need lancedb: {why}")
    import lancedb
    (S.HOME / "lancedb").mkdir(parents=True, exist_ok=True)
    return lancedb.connect(str(S.HOME / "lancedb"))


def _table_name(model_id: str) -> str:
    return "chunks_" + re.sub(r"[^A-Za-z0-9]+", "_", model_id).strip("_").lower()[:80]


def _table(db, model_id: str, dim: int, create: bool = True):
    import pyarrow as pa
    name = _table_name(model_id)
    if name in _names(db):
        return db.open_table(name)
    if not create:
        return None
    schema = pa.schema([("vector", pa.list_(pa.float32(), dim)), ("media_id", pa.int64()), ("t0", pa.float64()),
                        ("t1", pa.float64()), ("first", pa.int64()), ("last", pa.int64()), ("speakers", pa.string()),
                        ("text", pa.string())])
    return db.create_table(name, schema=schema)


def _names(db) -> List[str]:
    if hasattr(db, "list_tables"):  # newer LanceDB: a listing (with .tables), older: a list
        got = db.list_tables()
        got = getattr(got, "tables", got)
        return [getattr(t, "name", t) for t in got]
    return list(db.table_names())


def _stamp(t: Optional[float]) -> str:
    s = int(t or 0)
    return f"{s // 3600:02d}:{s % 3600 // 60:02d}:{s % 60:02d}"


async def _lines(store, media_id: int) -> List[Dict[str, Any]]:
    return await store._all(
        "SELECT s.idx, s.t0, s.t1, s.text, s.translation, COALESCE(v.name, s.speaker, '') AS speaker FROM segments s "
        "LEFT JOIN speakers sp ON sp.media_id = s.media_id AND sp.label = s.speaker LEFT JOIN voices v ON "
        "v.id = sp.voice_id WHERE s.media_id = ? AND s.text != '' ORDER BY s.idx", (media_id,))


def chunks(lines: List[Dict[str, Any]], seconds: float = 45.0, max_chars: int = 1400) -> List[Dict[str, Any]]:
    """Passages of consecutive lines (the last line of one starts the next, so nothing falls between)."""
    out: List[Dict[str, Any]] = []
    cur: List[Dict[str, Any]] = []
    size = 0

    def close():
        if cur:
            text = "\n".join(f"[{_stamp(l['t0'])}] {l['speaker'] + ': ' if l['speaker'] else ''}{l['text']}"
                             + (f" ({l['translation']})" if l.get("translation") else "") for l in cur)
            out.append({"t0": cur[0]["t0"] or 0.0, "t1": cur[-1]["t1"] or cur[-1]["t0"] or 0.0, "first": cur[0]["idx"],
                        "last": cur[-1]["idx"], "speakers": ", ".join(dict.fromkeys(l["speaker"] for l in cur if l["speaker"])),
                        "text": text})
    for l in lines:
        cur.append(l)
        size += len(l["text"]) + len(l.get("translation") or "")
        span = (l["t1"] or l["t0"] or 0) - (cur[0]["t0"] or 0)
        if span >= seconds or size >= max_chars:
            close()
            cur, size = [l], len(l["text"])
    if cur and (not out or cur[-1]["idx"] != out[-1]["last"]):
        close()
    return out


def _digest(lines: List[Dict[str, Any]], seconds: float) -> str:
    h = hashlib.sha1(f"{seconds}".encode())
    for l in lines:
        h.update(f"{l['idx']}|{l['speaker']}|{l['text']}|{l.get('translation') or ''}\n".encode())
    return h.hexdigest()[:20]


async def ensure_schema(store) -> None:
    await store.db.executescript(SCHEMA)


async def status(store, collection_id: Any, cfg: Any) -> Dict[str, Any]:
    from . import collect as K
    await ensure_schema(store)
    cid = await K.resolve(store, collection_id)
    ids = await K.member_ids(store, cid)
    try:
        emb = Embedder(cfg)
        model, problem = emb.id, ""
    except (ValueError, RuntimeError) as e:
        model, problem = "", str(e)
    done, stale, passages, last = 0, 0, 0, None
    if ids and model:
        rows = await store._all(f"SELECT x.media_id, x.digest, x.chunks, x.at FROM rag_index x WHERE x.model = ? AND "
                                f"x.media_id IN ({', '.join('?' * len(ids))})", [model, *ids])
        current = {r["media_id"]: r for r in rows}
        for mid in ids:
            r = current.get(mid)
            if not r:
                continue
            lines = await _lines(store, mid)
            if r["digest"] == _digest(lines, cfg.rag_chunk_seconds):
                done += 1
            else:
                stale += 1
            passages += r["chunks"] or 0
            last = max(last or 0, r["at"] or 0)
    return {"collection": cid, "recordings": len(ids), "indexed": done, "stale": stale, "missing": len(ids) - done - stale,
            "passages": passages, "model": model, "problem": problem, "built": last,
            "ready": bool(ids) and done == len(ids)}


async def build(store, collection_id: Any, cfg: Any, progress: Progress = None, force: bool = False) -> Dict[str, Any]:
    """Index the collection's recordings that aren't (or have changed since)."""
    import asyncio
    from . import collect as K
    await ensure_schema(store)
    cid = await K.resolve(store, collection_id)
    ids = await K.member_ids(store, cid)
    emb = Embedder(cfg)
    db = await asyncio.to_thread(_db)
    table = None
    added = skipped = passages = 0
    for n, mid in enumerate(ids, 1):
        lines = await _lines(store, mid)
        digest = _digest(lines, cfg.rag_chunk_seconds)
        row = await store._one("SELECT digest FROM rag_index WHERE media_id = ? AND model = ?", (mid, emb.id))
        if row and row["digest"] == digest and not force:
            skipped += 1
        else:
            parts = chunks(lines, cfg.rag_chunk_seconds)
            meta = await store._one("SELECT name, title, dated FROM media WHERE id = ?", (mid,))
            head = f"{(meta or {}).get('title') or (meta or {}).get('name', '')}\n"
            vecs = await asyncio.to_thread(emb, [head + p["text"] for p in parts]) if parts else None
            if table is None and vecs is not None and len(vecs):
                table = await asyncio.to_thread(_table, db, emb.id, int(vecs.shape[1]))
            if table is None:
                table = await asyncio.to_thread(_table, db, emb.id, 0, False)
            if table is not None:
                await asyncio.to_thread(table.delete, f"media_id = {int(mid)}")
                if parts:
                    await asyncio.to_thread(table.add, [{**p, "media_id": int(mid), "vector": v.tolist()}
                                                        for p, v in zip(parts, vecs)])
            await store.db.execute("INSERT INTO rag_index(media_id, model, digest, chunks, at) VALUES (?, ?, ?, ?, ?) "
                                   "ON CONFLICT(media_id, model) DO UPDATE SET digest = excluded.digest, chunks = "
                                   "excluded.chunks, at = excluded.at", (mid, emb.id, digest, len(parts), time.time()))
            await store.db.commit()
            added += 1
            passages += len(parts)
        if progress:
            progress({"type": "progress", "step": "indexing", "done": n, "total": len(ids)})
    return {"recordings": len(ids), "indexed": added, "unchanged": skipped, "passages": passages, "model": emb.id}


async def search(store, collection_id: Any, cfg: Any, query: str, k: int = 10, per_recording: int = 3) -> List[Dict[str, Any]]:
    """The passages closest to the query among the collection's recordings (best first)."""
    import asyncio
    from . import collect as K
    cid = await K.resolve(store, collection_id)
    ids = await K.member_ids(store, cid)
    if not ids or not query.strip():
        return []
    emb = Embedder(cfg)
    db = await asyncio.to_thread(_db)
    table = await asyncio.to_thread(_table, db, emb.id, 0, False)
    if table is None:
        raise LookupError("this collection isn't indexed yet: build its index first")
    qv = (await asyncio.to_thread(emb, [query]))[0]

    def run():
        q = table.search(qv.tolist())
        q = q.distance_type("cosine") if hasattr(q, "distance_type") else q.metric("cosine")
        return q.where(f"media_id IN ({', '.join(str(int(i)) for i in ids)})", prefilter=True).limit(k * 4).to_list()
    rows = await asyncio.to_thread(run)
    names = {r["id"]: r for r in await store._all(
        f"SELECT id, name, title, dated, duration FROM media WHERE id IN ({', '.join('?' * len(ids))})", ids)}
    out, per = [], {}
    for r in rows:
        mid = int(r["media_id"])
        if per.get(mid, 0) >= per_recording:
            continue
        per[mid] = per.get(mid, 0) + 1
        m = names.get(mid) or {}
        out.append({"media_id": mid, "name": m.get("name"), "title": m.get("title"), "dated": m.get("dated"),
                    "t0": r["t0"], "t1": r["t1"], "first": r["first"], "last": r["last"], "speakers": r["speakers"],
                    "text": r["text"], "score": round(1.0 - float(r.get("_distance", 1.0)), 4)})
        if len(out) >= k:
            break
    return out


ANSWER = ("Answer the question from these passages of recordings in the collection \"{name}\". Each passage starts "
          "with its recording as [#id]. Cite every claim as [#id @ hh:mm:ss] using the timestamps in the passages. "
          "If the passages don't hold the answer, say so plainly.")


def answer_messages(name: str, passages: List[Dict[str, Any]], history: List[Dict[str, str]], question: str,
                    system: str) -> List[Dict[str, str]]:
    ctx = []
    for p in passages:
        when = time.strftime("%Y-%m-%d", time.localtime(p["dated"])) if p.get("dated") else ""
        ctx.append(f"=== [#{p['media_id']}] {p.get('title') or p.get('name') or ''} {when} ===\n{p['text']}")
    return ([{"role": "system", "content": system + "\n\n" + ANSWER.replace("{name}", name)}]
            + [m for m in history if m.get("content")][-6:]
            + [{"role": "user", "content": "Passages:\n\n" + "\n\n".join(ctx) + f"\n\nQuestion: {question}"}])
