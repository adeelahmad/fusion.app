"""Garbled lines: found by how they read, repaired by cleaning their audio and hearing them again (kept only
when clearly better, as a History batch that undoes)."""

import asyncio
from pathlib import Path

from conftest import PROJECT  # noqa: F401  (sys.path)
from test_web import demo, run_web, settings, with_store, sse  # noqa: F401  (fixtures)


def test_scores():
    from pytts import repair as RP
    clean, _ = RP.score("Tariq sahab aaj shaam ko khana jaldi khayenge, Rashid sahab aa rahe hain")
    assert clean < 0.45
    bad, why = RP.score("Enttryries Asster Facerack Dbts per hype")
    assert bad >= 0.45 and any("unknown" in w for w in why)
    rep, why = RP.score("haan haan haan haan haan haan")
    assert any("repeats" in w for w in why)
    assert RP.score("Thanks for watching!")[0] >= 0.9
    assert RP.score("")[0] == 0.0


def test_ffmpeg_steps_and_repair(demo, monkeypatch):
    from pytts import repair as RP
    cfg = settings()

    async def go(store):
        await store.db.execute("UPDATE segments SET text = 'Enttryries Asster Facerack Dbts per hype' "
                               "WHERE media_id = 2 AND idx = 1")
        await store.db.commit()
        found = await RP.garbled(store, 2)
        assert [f["idx"] for f in found] == [1] and found[0]["reasons"]
        # the steps with ffmpeg (no cathar here): every one leaves a playable clip
        src = (await store._one("SELECT path FROM media WHERE id = 2"))["path"]
        import tempfile
        with tempfile.TemporaryDirectory() as t:
            clip = Path(t) / "c.wav"
            RP._cut(src, clip, 1.0, 3.0)
            cur = clip
            for step in ("denoise", "dehum", "declip", "declick", "isolate", "upscale", "level", "slow"):
                nxt = Path(t) / f"{step}.wav"
                tool = RP.apply_step(cfg, step, cur, nxt)
                assert tool and nxt.stat().st_size > 1000, step
                cur = nxt
            assert RP.apply_step(cfg, "dereverb", cur, Path(t) / "x.wav") == ""   # no ffmpeg dereverb: skipped

        # hearing it again: a clear line replaces the garbled one; one no better is left alone
        def clearer(cfg_, source, seg, steps, lang, work):
            return {"text": "the contractor quoted twelve lakh for the kitchen", "steps": ["denoise:ffmpeg"]}
        res = await RP.repair(store, cfg, 2, None, ["denoise", "level"], transcribe=clearer)
        assert res["changed"] == 1 and res["lines"][0]["kept"] and res["lines"][0]["after_score"] < 0.45
        row = await store._one("SELECT text FROM segments WHERE media_id = 2 AND idx = 1")
        assert row["text"].startswith("the contractor quoted")

        def worse(cfg_, source, seg, steps, lang, work):
            return {"text": "Gnrrrk zzbt", "steps": []}
        res = await RP.repair(store, cfg, 2, [1], ["denoise"], transcribe=worse)
        assert res["changed"] == 0 and not res["lines"][0]["kept"]
        hist = await store._all("SELECT source FROM edits WHERE media_id = 2 AND source = 'repair'")
        assert hist
    asyncio.run(with_store(go))


def test_repair_api(demo):
    async def go(c, H):
        g = await (await c.get("/api/files/2/garbled", headers=H)).json()
        assert g["lines"] == [] and g["mode"] == "ask" and "denoise" in g["steps"]
        t = await (await c.get("/api/repair/tools", headers=H)).json()
        assert t["ffmpeg"]["path"] and "cargo install cathar-cli" in t["cathar"]["install"]
        bad = await c.post("/api/repair/tools/install", headers=H, json={"tool": "nope"})
        assert bad.status == 400
        job = (await (await c.post("/api/files/2/repair", headers=H, json={"idxs": [0], "steps": ["level"]})).json())["job"]
        evs = await sse(c, H, job)
        assert evs[-1]["job"]["status"] in ("done", "failed")
    run_web(settings(), go)


def test_vocabulary_tables_dont_clash(demo):
    """2.6 and older made one segments_vocab table, as 'row' (repair) or 'col' (word clouds) by whichever ran
    first; the other then failed with "no such column: col". Each now has its own temp table."""
    from pytts import repair as RP, words as W

    async def legacy(store):
        await store.db.execute("CREATE VIRTUAL TABLE segments_vocab USING fts5vocab(segments_fts, 'row')")
        await store.db.commit()
    asyncio.run(with_store(legacy))

    async def go(store):
        assert not await store._one("SELECT 1 FROM sqlite_master WHERE name = 'segments_vocab'")  # dropped on open
        assert await RP.vocabulary(store)
        got = await W.counts(store, [2], mode="distinctive", top=5)
        assert got["words"] and got["mode"] == "distinctive"
        got = await W.counts(store, [2], field="translation", mode="distinctive", top=5)
        assert "words" in got
        assert await RP.vocabulary(store)          # and the other way round, same connection
    asyncio.run(with_store(go))
