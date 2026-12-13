"""Duplicates (pytts/dedup.py and its API): transcripts compared, pairs found without comparing every pair, groups
and pairs to look at, side by side, the AI's view, hiding copies (out of search and collections, kept in the
catalogue), telling pairs apart, and undoing it."""

import asyncio
import time

import pytest

from test_web import demo, settings, with_store  # noqa: F401  (fixtures)
from pytts import dedup as D


def test_words_and_how_alike():
    assert D.words("Hina ne KAHA: party-card?") == ["hina", "ne", "kaha", "party", "card"]
    a = "the contractor quoted twelve lakh for the kitchen and bathroom we need a second quote".split()
    b = list(a)
    b[3] = "eleven"
    assert D.similarity(a, a) == 1.0
    assert 0.9 < D.similarity(a, b) < 1.0
    assert D.similarity(a, "something else entirely about the weather today and tomorrow".split()) < 0.3


def test_pairs_found_without_comparing_every_pair():
    import random
    rng = random.Random(4)
    vocab = [f"w{i}" for i in range(3000)]
    base = [rng.choice(vocab) for _ in range(600)]
    texts = {1: base, 2: list(base), 3: [rng.choice(vocab) for _ in range(600)]}
    texts[2][10:20] = ["x"] * 10  # a few words differ
    for i in range(4, 60):  # others, unlike them
        texts[i] = [rng.choice(vocab) for _ in range(600)]
    sigs = {k: D.signature(v) for k, v in texts.items()}
    pairs = {(a, b) for a, b, _ in D.candidates(sigs, {k: len(v) for k, v in texts.items()})}
    assert (1, 2) in pairs and len(pairs) < 10
    assert D.signature(["too", "short"]) is None


def _copy_recording(db, src, edit=None, name="copy"):
    """A new recording with src's transcript (each line passed through edit), as if transcribed."""
    import sqlite3
    con = sqlite3.connect(db)
    try:
        m = con.execute("SELECT name, dir, duration, dated FROM media WHERE id = ?", (src,)).fetchone()
        cur = con.execute("INSERT INTO media(path, name, dir, duration, dated, first_seen) VALUES (?, ?, ?, ?, ?, ?)",
                          (f"/tmp/dedup-{name}-{src}.m4a", f"{name} of {m[0]}", m[1], m[2], m[3], time.time()))
        mid = cur.lastrowid
        con.execute("INSERT INTO results(media_id, kind, status, language, updated) VALUES (?, 'ok', 'transcribed', "
                    "'english', ?)", (mid, time.time()))
        for idx, t0, t1, speaker, text in con.execute(
                "SELECT idx, t0, t1, speaker, text FROM segments WHERE media_id = ? ORDER BY idx", (src,)).fetchall():
            con.execute("INSERT INTO segments(media_id, idx, t0, t1, speaker, text) VALUES (?, ?, ?, ?, ?, ?)",
                        (mid, idx, t0, t1, speaker, edit(idx, text) if edit else text))
        con.commit()
        return mid
    finally:
        con.close()


def _changed(idx, text):
    ws = text.split()
    if len(ws) > 3:  # a word of each line heard otherwise
        ws[1] = "changed"
    return " ".join(ws)


def test_finding_comparing_hiding_and_undoing(demo, monkeypatch):  # noqa: F811
    cfg = settings()
    same = _copy_recording(cfg.db, 1)                       # word for word: a duplicate
    alike = _copy_recording(cfg.db, 2, _changed, "alike")   # some words differ: one to look at
    from aiohttp.test_utils import TestClient, TestServer
    from pytts.web.server import Server

    async def wait(c, H, job):
        for _ in range(400):
            j = await (await c.get(f"/api/jobs/{job}", headers=H)).json()
            if j["status"] != "running":
                return j
            await asyncio.sleep(0.05)
        raise AssertionError("still running")

    async def go():
        srv = Server(cfg, access_token="tok")
        c = TestClient(TestServer(srv.app, host="127.0.0.1"))
        await c.start_server()
        H = {"Authorization": "Bearer tok", "X-Pytts": "1"}
        try:
            job = (await (await c.post("/api/dedup/scan", headers=H, json={"scope": "library", "review": 0.5})).json())["job"]
            j = await wait(c, H, job)
            assert j["status"] == "done", j
            r = j["result"]
            group = next(g for g in r["groups"] if same in g["copies"])
            assert group["keep"] == 1 and group["scores"][str(same)]["score"] == 1.0  # (JSON: the ids as keys)
            pair = next(p for p in r["maybe"] if {p["a"], p["b"]} == {2, alike})
            assert 0.5 <= pair["score"] < 0.97 and pair["keep"] == 2
            assert (await c.post("/api/dedup/scan", headers=H, json={"same": 0.5, "review": 0.9})).status == 400
            # side by side
            cmp = await (await c.get(f"/api/dedup/compare?a=2&b={alike}", headers=H)).json()
            assert cmp["a"]["id"] == 2 and cmp["b"]["id"] == alike and cmp["score"] == pair["score"]
            assert any(p["op"] == "replace" and "changed" in p["b"] for p in cmp["parts"])
            assert "".join(p["a"] for p in cmp["parts"] if p["op"] == "equal")
            # the AI's view (a stand-in that answers as asked)
            from pytts.llm import Client, Reply
            monkeypatch.setattr(Client, "problem", lambda self: "")
            monkeypatch.setattr(Client, "chat", lambda self, messages, **kw: Reply(
                content='{"same": true, "confidence": 0.8, "keep": "A", "why": "The same call, a few words heard otherwise."}'))
            job = (await (await c.post("/api/dedup/judge", headers=H, json={"pairs": [[2, alike]]})).json())["job"]
            j = await wait(c, H, job)
            v = j["result"]["verdicts"][0]
            assert j["status"] == "done" and v["same"] and v["keep"] == 2 and "same call" in v["why"]
            # hidden: out of search and the library, kept in the catalogue, its page says of what
            before = (await (await c.get("/api/search?per=100", headers=H)).json())["total"]
            r = await (await c.post("/api/dedup/hide", headers=H, json={"pairs": [{"copy": same, "keep": 1,
                                                                                     "how": "same words", "score": 1.0}]})).json()
            assert r == {"hidden": 1}
            hits = await (await c.get("/api/search?per=100", headers=H)).json()
            assert hits["total"] == before - 1 and same not in [h["id"] for h in hits["results"]]
            dup = await (await c.get("/api/search?per=100&f.class=duplicate", headers=H)).json()
            assert [h["id"] for h in dup["results"]] == [same]
            d = (await (await c.get(f"/api/files/{same}/duplicate", headers=H)).json())["duplicate"]
            assert d["of_id"] == 1 and d["how"] == "same words" and d["by"] == "you"
            assert (await (await c.get("/api/files/1/duplicate", headers=H)).json())["duplicate"] is None
            listed = (await (await c.get("/api/dedup/hidden", headers=H)).json())["hidden"]
            assert [x["id"] for x in listed] == [same] and listed[0]["of_id"] == 1
            dash = await (await c.get("/api/dashboard", headers=H)).json()
            assert dash["totals"]["music"] == 0  # (not counted as music)
            # a scan doesn't find it again; a pair told apart isn't asked about again
            assert (await (await c.post("/api/dedup/distinct", headers=H, json={"pairs": [[alike, 2]]})).json()) == {"told_apart": 1}
            job = (await (await c.post("/api/dedup/scan", headers=H, json={"scope": "library", "review": 0.5})).json())["job"]
            r = (await wait(c, H, job))["result"]
            assert not any(same in g["copies"] for g in r["groups"])
            assert not any({p["a"], p["b"]} == {2, alike} for p in r["maybe"])
            # a collection's recordings only
            cid = (await (await c.post("/api/collections", headers=H, json={"name": "Two", "ids": [1, 3]})).json())["id"]
            job = (await (await c.post("/api/dedup/scan", headers=H, json={"scope": "collections",
                                                                             "collections": [cid]})).json())["job"]
            r = (await wait(c, H, job))["result"]
            assert r["recordings"] == 2 and not r["groups"]
            # undone: back as it was
            assert (await (await c.post("/api/dedup/undo", headers=H, json={"ids": [same]})).json()) == {"put_back": 1}
            hits = await (await c.get("/api/search?per=100", headers=H)).json()
            assert hits["total"] == before
            assert (await (await c.get("/api/dedup/hidden", headers=H)).json())["hidden"] == []
        finally:
            await c.close()
    asyncio.run(go())


def test_hiding_keeps_a_chosen_class(demo):  # noqa: F811
    cfg = settings()
    copy = _copy_recording(cfg.db, 1)

    async def go(store):
        from pytts import audioclass as AC
        await AC.choose(store, copy, "mixed")
        assert await D.hide(store, [{"copy": copy, "keep": 1}]) == 1
        assert (await store._one("SELECT chosen FROM media_class WHERE media_id = ?", (copy,)))["chosen"] == "duplicate"
        assert await D.undo(store) == 1
        return (await store._one("SELECT chosen FROM media_class WHERE media_id = ?", (copy,)))["chosen"]
    assert asyncio.run(with_store(go)) == "mixed"
