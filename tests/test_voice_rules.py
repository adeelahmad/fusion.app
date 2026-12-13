"""Collections' voice rules: when one of a collection's voices speaks (picked, or everyone in its recordings),
transcribe the recording (whole, or just their parts) or don't (whole, or leave their parts out); what's known for
only_known_voices; muting what isn't to be transcribed; files waiting with their voices only; the API; merges."""

import asyncio
import types
from pathlib import Path

import numpy as np

from conftest import PROJECT  # noqa: F401  (sys.path)
from test_known_voices import _media, _store, _unit, _vp
from test_web import demo, run_web, settings  # noqa: F401  (fixtures)


async def _people(store):
    """Ali (named), Sara (named) and an Unknown, each in a recording of their own."""
    ali, sara, other = _unit(1), _unit(2), _unit(3)
    ids = {}
    for name, vec in (("Ali", ali), ("Sara", sara), (None, other)):
        mid = await _media(store, f"{name or 'x'}.wav")
        await store.save_voice(mid, "test", {"S1": {"seconds": 30, "turns": 3, "centroid": vec}}, [], [])
        await store.group_speakers(mid)
        v = (await store._all("SELECT v.id, v.name FROM speakers sp JOIN voices v ON v.id = sp.voice_id "
                              "WHERE sp.media_id = ?", (mid,)))[0]
        if name:
            await store.rename_voice(v["name"], name)
        ids[name or "other"] = v["id"]
    return ids, (ali, sara, other)


def _batch(store, rules, only_known=True, known="named"):
    from pytts import pipeline
    b = types.SimpleNamespace(store=store, voice_rules=rules,
                              cfg=types.SimpleNamespace(group_sim=0.7, only_known_voices=only_known, known_voices=known))
    for m in ("rule_hits", "voice_decision", "known_voices", "named_count"):
        setattr(b, m, getattr(pipeline.Batch, m).__get__(b))
    return b


def test_what_gets_transcribed(tmp_path):
    async def go():
        store = await _store(tmp_path)
        try:
            ids, (ali, sara, other) = await _people(store)
            rule = lambda action, scope, *who: {"collection": 1, "name": "R", "action": action, "scope": scope,  # noqa
                                                "voices": [ids[w] for w in who]}
            info = {}
            # a don't-transcribe rule wins: the whole recording isn't
            b = _batch(store, [rule("skip", "file", "Sara"), rule("transcribe", "file", "other")])
            keep, drop, why = await b.voice_decision(_vp([other, sara]), False, info)
            assert "Sara" in why and "don't transcribe" in why
            # leave Sara's parts out; Ali is named, so the rest is transcribed
            b = _batch(store, [rule("skip", "parts", "Sara")])
            keep, drop, why = await b.voice_decision(_vp([ali, sara]), False, info)
            assert not why and keep is None and drop == {"S2"}
            # only known voices, and no one named speaks: a transcribe rule's voice makes it known
            b = _batch(store, [rule("transcribe", "parts", "other")])
            keep, drop, why = await b.voice_decision(_vp([other, _unit(9)]), False, info)
            assert not why and keep == {"S1"} and info["known_voices"] == [next(
                v["name"] for v in await store.voices() if v["id"] == ids["other"])]
            keep, drop, why = await b.voice_decision(_vp([_unit(9)]), False, info)
            assert why == "no known voice speaks in it"
            # with a named voice there too, the whole recording
            keep, drop, why = await b.voice_decision(_vp([other, ali]), False, info)
            assert not why and keep is None
            # known voices = only the collections' ones: Ali being named isn't enough
            b = _batch(store, [rule("transcribe", "file", "Sara")], known="collections")
            assert (await b.voice_decision(_vp([ali]), False, info))[2] == "no known voice speaks in it"
            assert (await b.voice_decision(_vp([sara]), False, info))[2] == ""
            # not gated by known voices: everything, less what's left out
            b = _batch(store, [rule("skip", "parts", "Ali")], only_known=False)
            assert await b.voice_decision(_vp([ali, _unit(9)]), False, info) == (None, {"S1"}, "")
            # 3 s of Sara is enough to leave her out, not to make a recording transcribed
            b = _batch(store, [rule("skip", "parts", "Sara")], only_known=False)
            assert (await b.voice_decision(_vp([sara], seconds=3.0), False, info))[1] == {"S1"}
            b = _batch(store, [rule("transcribe", "file", "Sara")], known="collections")
            assert (await b.voice_decision(_vp([sara], seconds=3.0), False, info))[2] == "no known voice speaks in it"
            # resuming (an earlier run chose to transcribe it): only leaving out still applies
            b = _batch(store, [rule("skip", "parts", "Sara")])
            assert await b.voice_decision(_vp([_unit(9), sara]), True, info) == (None, {"S2"}, "")
        finally:
            await store.close()
    asyncio.run(go())


def test_mute_silences_what_isnt_transcribed(tmp_path):
    import soundfile as sf
    from pytts import pipeline
    sr = 16000
    tmp = tmp_path / "work"
    tmp.mkdir()
    prepared = tmp / "prepared.wav"
    sf.write(str(prepared), np.full(4 * sr, 0.5, dtype=np.float32), sr, subtype="PCM_16")
    job = types.SimpleNamespace(tmp=tmp, prepared=prepared)
    vp = {"turns": [(0, sr, "S1"), (sr, 2 * sr, "S2"), (2 * sr, 4 * sr, "S1")]}
    asyncio.run(pipeline.Batch.mute(None, job, vp, None, {"S2"}))
    a, _ = sf.read(str(prepared), dtype="float32")
    pad = int(0.25 * sr)
    assert np.all(a[sr - pad:2 * sr + pad] == 0) and np.all(a[:sr - pad] > 0.4) and np.all(a[2 * sr + pad:] > 0.4)
    sf.write(str(prepared), np.full(4 * sr, 0.5, dtype=np.float32), sr, subtype="PCM_16")
    asyncio.run(pipeline.Batch.mute(None, job, vp, {"S2"}, set()))  # keep only S2: the rest goes quiet
    a, _ = sf.read(str(prepared), dtype="float32")
    assert np.all(a[:sr - pad] == 0) and np.all(a[sr:2 * sr] > 0.4) and np.all(a[2 * sr + pad:] == 0)
    outside = tmp_path / "original.wav"  # never anything but the working copy
    sf.write(str(outside), np.full(sr, 0.5, dtype=np.float32), sr)
    asyncio.run(pipeline.Batch.mute(None, types.SimpleNamespace(tmp=tmp, prepared=outside), vp, None, {"S1"}))
    assert np.all(sf.read(str(outside), dtype="float32")[0] > 0.4)


def test_waiting_files_and_merges(tmp_path):
    from pytts import voicerules as VR

    async def go():
        store = await _store(tmp_path)
        try:
            ids, _ = await _people(store)
            sara_file = (await store._all("SELECT media_id FROM speakers WHERE voice_id = ?", (ids["Sara"],)))[0]["media_id"]
            other_file = (await store._all("SELECT media_id FROM speakers WHERE voice_id = ?", (ids["other"],)))[0]["media_id"]
            skip = [{"collection": 1, "name": "Private", "action": "skip", "scope": "file", "voices": [ids["Sara"]]}]
            assert "Sara speaks in it" in await VR.waiting(store, sara_file, skip, False, True)
            assert await VR.waiting(store, other_file, skip, False, True) == ""        # takes everything: go
            assert await VR.waiting(store, other_file, skip, True, True) != ""         # no known voice: wait
            tr = [{"collection": 2, "name": "Them", "action": "transcribe", "scope": "file", "voices": [ids["other"]]}]
            assert await VR.waiting(store, other_file, tr, True, True) == ""
            parts = [{"collection": 3, "name": "Q", "action": "skip", "scope": "parts", "voices": [ids["other"]]}]
            assert "leave out" in await VR.waiting(store, other_file, parts, False, True)  # nothing would be left
            # a collection's picked voice follows a merge
            await store.db.execute("INSERT INTO collections(name, created) VALUES ('Clients', 0)")
            await store.db.commit()
            cid = (await store._one("SELECT id FROM collections WHERE name = 'Clients'"))["id"]
            await VR.put(store, cid, {"action": "skip", "scope": "parts", "chosen": [ids["Sara"]]})
            await store.rename_voice("Sara", "Ali")  # merged into Ali
            got = await VR.get(store, cid)
            assert got["policy"]["chosen"] == [ids["Ali"]] and [v["name"] for v in got["voices"]] == ["Ali"]
            act = await VR.active(store)
            assert act == [{"collection": cid, "name": "Clients", "action": "skip", "scope": "parts", "voices": [ids["Ali"]]}]
        finally:
            await store.close()
    asyncio.run(go())


def test_voice_rules_api(demo):
    async def go(c, H):
        made = await c.post("/api/collections", headers=H, json={"name": "Budget talks", "ids": [1, 2, 3, 4, 5]})
        cid = (await made.json())["id"]
        r = await c.get(f"/api/collections/{cid}/voices", headers=H)
        d = await r.json()
        assert r.status == 200 and d["policy"]["action"] == "none" and d["voices"] == []
        r = await c.put(f"/api/collections/{cid}/voices", headers=H, json={"action": "maybe"})
        assert r.status == 400
        r = await c.put(f"/api/collections/{cid}/voices", headers=H,
                        json={"action": "skip", "scope": "file", "voices": "members", "named_only": True})
        d = await r.json()
        assert r.status == 200 and d["voices"] and all(not v["auto"] for v in d["voices"])  # its named people
        rules = await (await c.get("/api/voice-rules", headers=H)).json()
        assert rules["rules"][0]["label"].endswith("don't transcribe")
        assert set(rules["rules"][0]["voice_names"]) == {v["name"] for v in d["voices"]}
        assert rules["only_known_voices"] is False and rules["known_voices"] == "named"
    run_web(settings(), go)
