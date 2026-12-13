"""only_known_voices: who speaks decides whether a file is transcribed (watched folders can ask for it)."""

import asyncio
import types
from pathlib import Path

import numpy as np

from conftest import PROJECT  # noqa: F401  (sys.path)


def _vp(vectors, seconds=20.0):
    """Voiceprints for a file: one speaker per vector, a few windows each."""
    embs, labels, turns = [], [], []
    t = 0.0
    for i, v in enumerate(vectors):
        lab = f"S{i + 1}"
        for _ in range(4):
            embs.append(np.asarray(v, np.float32) + np.random.default_rng(i).normal(0, 0.01, len(v)))
            labels.append(lab)
        turns.append((t, t + seconds, lab))
        t += seconds
    return {"embs": embs, "labels": labels, "turns_s": turns, "windows_s": [(0, 1)] * len(embs), "model": "test"}


def _unit(seed, n=32):
    v = np.random.default_rng(seed).normal(size=n).astype(np.float32)
    return v / np.linalg.norm(v)


async def _store(tmp_path):
    from pytts.store import Store
    store = await Store(str(tmp_path / "p.db")).open()
    return store


async def _media(store, name):
    from pytts.store import Store  # noqa: F401
    p = Path("/rec") / name
    return await store.upsert_media(p, {"size": 10, "mtime_ns": 1}, {"duration": 60.0}, f"k-{name}")


def test_known_voices_and_waiting_files(tmp_path):
    from pytts import pipeline
    from pytts.store import _blob

    async def go():
        store = await _store(tmp_path)
        try:
            ali, sara, stranger = _unit(1), _unit(2), _unit(3)
            mid = await _media(store, "a.wav")
            await store.save_voice(mid, "test", {"S1": {"seconds": 30, "turns": 3, "centroid": ali},
                                                 "S2": {"seconds": 30, "turns": 3, "centroid": sara}}, [], [])
            await store.group_speakers(mid)
            await store.rename_voice("Unknown 1", "Ali")  # Ali has a name; Sara is still "Unknown 2"
            cfg = types.SimpleNamespace(group_sim=0.7)
            fake = types.SimpleNamespace(store=store, cfg=cfg)
            known = lambda vp: pipeline.Batch.known_voices(fake, vp)  # noqa: E731
            assert await known(_vp([stranger, ali])) == ["Ali"]
            assert await known(_vp([stranger])) == []
            assert await known(_vp([sara])) == []                      # unnamed voices don't count
            assert await known(_vp([ali], seconds=2.0)) == []           # a couple of seconds isn't enough
            # a file catalogued with voices only waits until one of its voices is named
            other = await _media(store, "b.wav")
            await store.save_result(other, None, kind="voices", status="voices indexed, not transcribed")
            await store.save_voice(other, "test", {"S1": {"seconds": 30, "turns": 3, "centroid": sara}}, [], [])
            await store.group_speakers(other)
            row = await store.voices_only("/rec/b.wav", 10, 1)
            assert row and await store.known_voices_in(row["id"]) == []
            await store.rename_voice("Unknown 2", "Sara")
            assert await store.known_voices_in(row["id"]) == ["Sara"]
            assert await store.done("/rec/b.wav", 10, 1) is None       # not "done": a run may transcribe it
        finally:
            await store.close()
    asyncio.run(go())


def test_watch_folders_choose_known_only(tmp_path):
    from pytts import settings as S
    from pytts.watch import Watcher
    cfg, _ = S.load({"db": ""}, None)
    w = Watcher(cfg, use_db=False)
    assert w.known_only({"options": {}}) is False
    assert w.known_only({"options": {"only_known_voices": True}}) is True
    cfg2 = cfg.__class__(**{**cfg.__dict__, "watch_only_known_voices": True})
    w2 = Watcher(cfg2, use_db=False)
    assert w2.known_only({"options": {}}) is True and w2.known_only({"options": {"only_known_voices": False}}) is False
    assert w.command("list.txt", True)[-1] == "--only-known-voices"
    assert w.command("list.txt", False)[-1] == "--no-only-known-voices"
