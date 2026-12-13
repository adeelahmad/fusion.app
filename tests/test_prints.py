"""The landmark index (prints.py): what goes in is found again, through the log, runs, merges and vacuuming; a copy
of a recording through lossy codecs, cut anywhere, is found where it is; unrelated sound isn't."""

import subprocess
import threading

import numpy as np
import pytest

from conftest import HAVE_SPEECH, SPEECH
from pytts import prints as P


def fake(rng, seconds=120.0, rate=6.0):
    """A made-up print: random hashes at random frames."""
    n = int(seconds * rate)
    t = np.sort(rng.integers(0, int(seconds * P.FPS), n)).astype(np.uint32)
    h = rng.integers(0, 1 << 32, n, dtype=np.uint64).astype(np.uint32)
    return {"h": h.astype("<u4").tobytes(), "t": t.astype("<u4").tobytes(), "seconds": seconds, "layout": P.LAYOUT}


def clip(made, rng, start, end, shift_frames, keep=0.35, noise=200):
    """Part of a print as a copy would print: some of its hashes, moved in time, plus hashes of its own."""
    h, t = P.unpack(made)
    a, b = int(start * P.FPS), int(end * P.FPS)
    sel = (t >= a) & (t < b) & (rng.random(len(t)) < keep)
    hh = np.concatenate([h[sel], rng.integers(0, 1 << 32, noise, dtype=np.uint64).astype(np.uint32)])
    tt = np.concatenate([t[sel] - a + shift_frames, rng.integers(0, b - a, noise).astype(np.uint32)])
    o = np.argsort(tt, kind="stable")
    return {"h": hh[o].astype("<u4").tobytes(), "t": tt[o].astype("<u4").tobytes(), "seconds": end - start,
            "layout": P.LAYOUT}


def reference(stored, h):
    """Brute force: (doc, frame) of every stored entry with one of these hashes."""
    want = set(h.tolist())
    return sorted((d, int(t)) for d, made in stored.items() for hh, t in zip(*P.unpack(made)) if int(hh) in want)


@pytest.fixture
def small(monkeypatch):
    monkeypatch.setattr(P, "FLUSH_AT", 3000)
    monkeypatch.setattr(P, "CHUNK", 1500)
    monkeypatch.setattr(P, "MERGE", 3)
    monkeypatch.setattr(P, "VACUUM_MIN", 1000)


def test_bloom_has_no_false_negatives_and_few_false_positives():
    rng = np.random.default_rng(0)
    keys = rng.integers(0, 1 << 32, 50_000, dtype=np.uint64).astype(np.uint32)
    words = P.bloom_build(keys)
    assert P.bloom_maybe(words, keys).all()
    other = rng.integers(0, 1 << 32, 50_000, dtype=np.uint64).astype(np.uint32)
    other = other[~np.isin(other, keys)]
    assert P.bloom_maybe(words, other).mean() < 0.03


def test_what_goes_in_is_found_through_flushes_and_merges(tmp_path, small):
    rng = np.random.default_rng(1)
    ix = P.Prints(tmp_path / "x.prints")
    stored = {}
    for mid in range(1, 41):
        made = fake(rng, seconds=60)
        ix.save(mid, f"k{mid}", made)
        stored[ix.get(mid)["doc"]] = made
        if ix.due():
            assert ix.compact()
    st = ix.stats()
    assert st["recordings"] == 40 and st["runs"] >= 2 and st["pending"] < P.FLUSH_AT
    assert st["in_runs"] + st["pending"] == st["entries"]
    levels = [r[0] for r in ix._db().execute("SELECT level FROM runs")]
    assert max(levels) >= 1  # merged at least once
    q = rng.choice(np.concatenate([P.unpack(m)[0] for m in stored.values()]), 3000)
    q = np.unique(np.concatenate([q, rng.integers(0, 1 << 32, 3000, dtype=np.uint64).astype(np.uint32)]))
    d, theirs, _ = ix.hits(q, np.zeros(len(q), np.uint32))
    assert sorted(zip(d.tolist(), theirs.tolist())) == reference(stored, q)
    # files no run lists, and a merge that never finished, are cleared by the next compaction
    (tmp_path / "x.prints" / "runs" / "junk.merge").mkdir()
    ix.flush()
    assert not (tmp_path / "x.prints" / "runs" / "junk.merge").exists()
    assert ix.stats()["pending"] == 0
    d2, theirs2, _ = ix.hits(q, np.zeros(len(q), np.uint32))
    assert sorted(zip(d2.tolist(), theirs2.tolist())) == reference(stored, q)
    ix.close()


def test_a_clip_is_found_where_it_is_and_noise_isnt(tmp_path, small):
    rng = np.random.default_rng(2)
    ix = P.Prints(tmp_path / "x.prints")
    talks = {mid: fake(rng, seconds=300) for mid in range(1, 25)}
    for mid, made in talks.items():
        ix.save(mid, None, made)
    ix.flush()
    for mid, start, end, at in ((7, 40.0, 100.0, 12.5), (19, 0.0, 30.0, 0.0), (3, 200.0, 290.0, 61.0)):
        found = P.find(ix, clip(talks[mid], rng, start, end, int(at * P.FPS)))
        assert found and found[0][0] == mid, found
        m, a, z, shift = found[0]
        assert abs(shift - (start - at)) < 0.02  # here + shift = there
        assert a == pytest.approx(at, abs=3) and z == pytest.approx(at + end - start, abs=3)
        assert P.find(ix, clip(talks[mid], rng, start, end, 0), exclude=[mid]) == []
    assert P.find(ix, fake(rng, seconds=300)) == []


def test_forgotten_recordings_go_and_a_vacuum_clears_them(tmp_path, small, monkeypatch):
    rng = np.random.default_rng(3)
    ix = P.Prints(tmp_path / "x.prints")
    talks = {mid: fake(rng, seconds=120) for mid in range(1, 13)}
    for mid, made in talks.items():
        ix.save(mid, None, made)
    ix.flush()
    probe = clip(talks[5], rng, 10, 70, 0)
    assert P.find(ix, probe)[0][0] == 5
    held = ix.stats()["in_runs"]
    ix.forget(range(1, 9))
    assert P.find(ix, probe) == []  # gone at once, though its entries are still in the runs
    st = ix.stats()
    assert st["recordings"] == 4 and st["forgotten"] > 0.25 * held
    assert ix.due()
    ix.compact(wait=True)
    st = ix.stats()
    assert st["forgotten"] == 0 and st["in_runs"] == sum(len(P.unpack(talks[m])[0]) for m in range(9, 13))
    assert P.find(ix, clip(talks[11], rng, 10, 70, 0))[0][0] == 11
    # printed again: the old print is forgotten, the new one found
    again = fake(rng, seconds=120)
    ix.save(11, "new", again)
    assert ix.get(11)["content_key"] == "new"
    assert P.find(ix, clip(again, rng, 0, 60, 0))[0][0] == 11
    assert P.find(ix, clip(talks[11], rng, 10, 70, 0)) == []
    ix.close()


def test_writers_share_the_index_and_a_merge_stops_when_closed(tmp_path, small, monkeypatch):
    rng = np.random.default_rng(4)
    a, b = P.Prints(tmp_path / "x.prints"), P.Prints(tmp_path / "x.prints")
    talks = {mid: fake(rng, seconds=90) for mid in range(1, 31)}
    errors = []

    def write(ix, mids):
        try:
            for mid in mids:
                ix.save(mid, None, talks[mid])
                if ix.due():
                    ix.compact()
        except Exception as e:  # pragma: no cover - reported below
            errors.append(e)
    ts = [threading.Thread(target=write, args=(a, range(1, 31, 2))), threading.Thread(target=write, args=(b, range(2, 31, 2)))]
    for t in ts:
        t.start()
    for t in ts:
        t.join()
    assert not errors
    a.flush()
    assert a.count() == b.count() == 30
    for mid in (1, 2, 29, 30):
        assert P.find(b, clip(talks[mid], rng, 5, 65, 0))[0][0] == mid
    # closing stops a merge at its next slice: dropped, the runs it would have replaced still there
    for mid in range(31, 60):
        a.save(mid, None, fake(rng, seconds=90))
    a.flush()
    before = a.stats()
    b.stopping.set()
    with pytest.raises(P.Stopped):
        b._rewrite([r[0] for r in b._db().execute("SELECT name FROM runs")], 9)
    assert b.stats()["runs"] == before["runs"] and not list((tmp_path / "x.prints" / "runs").glob("*.merge"))
    a.close()
    b.close()


def test_another_layout_starts_over(tmp_path):
    rng = np.random.default_rng(5)
    ix = P.Prints(tmp_path / "x.prints")
    ix.save(1, None, fake(rng))
    ix.flush()
    ix._db().execute("UPDATE meta SET value = 'landmarks-0' WHERE key = 'layout'")
    ix._db().commit()
    ix.close()
    (tmp_path / "x.prints.db").write_text("2.10's prints")
    ix = P.Prints(tmp_path / "x.prints")
    assert ix.count() == 0 and ix.stats()["runs"] == 0 and not (tmp_path / "x.prints.db").exists()
    ix.close()


@pytest.mark.skipif(not HAVE_SPEECH, reason="needs PYTTS_TEST_SPEECH")
def test_real_speech_through_codecs(tmp_path):
    """Two minutes of speech; a copy of it inside a longer recording, through MP3 / AAC / Opus."""
    import json
    import soundfile as sf
    meta = json.loads((SPEECH / "meta.json").read_text())
    a = np.concatenate([sf.read(SPEECH / m["file"], dtype="float32")[0] for m in meta[:12]])[:16000 * 90]
    other = np.concatenate([sf.read(SPEECH / m["file"], dtype="float32")[0] for m in meta[30:44]])[:16000 * 90]
    sf.write(tmp_path / "a.wav", a, 16000, subtype="PCM_16")
    sf.write(tmp_path / "other.wav", other, 16000, subtype="PCM_16")
    lead = int(7.3 * 16000) + 123
    sf.write(tmp_path / "b.wav", np.concatenate([other[:lead], a[16000 * 20:16000 * 80], other[lead:lead + 16000 * 15]]),
             16000, subtype="PCM_16")
    ix = P.Prints(tmp_path / "x.prints")
    ix.save(1, None, P.compute(str(tmp_path / "a.wav")))
    ix.save(2, None, P.compute(str(tmp_path / "other.wav")))
    for codec in (["-b:a", "96k", "b.mp3"], ["-c:a", "aac", "-b:a", "64k", "b.m4a"], ["-c:a", "libopus", "-b:a", "24k", "b.ogg"]):
        out = tmp_path / codec[-1]
        subprocess.run(["ffmpeg", "-v", "error", "-y", "-i", str(tmp_path / "b.wav"), *codec[:-1], str(out)], check=True)
        back = tmp_path / (codec[-1] + ".wav")
        subprocess.run(["ffmpeg", "-v", "error", "-y", "-i", str(out), "-ar", "16000", "-ac", "1", str(back)], check=True)
        found = [f for f in P.find(ix, P.compute(str(back))) if f[0] == 1]
        assert found, codec
        _, start, end, shift = found[0]
        assert abs(shift - (20 - lead / 16000)) < 0.03, (codec, found)
        assert start == pytest.approx(lead / 16000, abs=3) and end == pytest.approx(lead / 16000 + 60, abs=4), found
    ix.close()
