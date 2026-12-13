"""Speakers and voice search on real voices (LibriSpeech conversations, CAM++ for real)."""

import json

import pytest

from conftest import HAVE_SPEECH, HAVE_VOICE_MODEL, Pytts, media_set

pytestmark = pytest.mark.skipif(not (HAVE_SPEECH and HAVE_VOICE_MODEL), reason="needs LibriSpeech + CAM++")


@pytest.fixture(scope="module")
def world(tmp_path_factory, model_cache):
    pt = Pytts(tmp_path_factory.mktemp("voices"), model_cache)
    media = media_set("voices", pt.work)
    pt.run(media, "--no-translate", "--no-group-voices")  # naming by hand here; grouping has its own test
    assert pt.code == 0, pt.err
    return pt, media


def _truth(pt, name):
    return json.loads((pt.work / "truth" / (name + ".json")).read_text())


def test_turns_follow_the_speakers(world):
    pt, media = world
    for name in ("conv_ab.wav", "conv_bc.wav", "conv_de.wav"):
        show = pt.json("show", media / name)
        assert len(show["speakers"]) == 2, name
        # each true turn is (mostly) one label, and the two voices get different labels
        label_of = {}
        for t0, t1, voice in _truth(pt, name):
            cover = {}
            for t in show["turns"]:
                o = min(t1, t["t1"]) - max(t0, t["t0"])
                if o > 0:
                    cover[t["label"]] = cover.get(t["label"], 0) + o
            best = max(cover, key=cover.get)
            # pure (one label), and covering most of the turn (pauses inside are cut out)
            assert cover[best] / sum(cover.values()) > 0.9, (name, t0, t1, cover)
            assert sum(cover.values()) / (t1 - t0) > 0.6, (name, t0, t1, cover)
            assert label_of.setdefault(voice, best) == best
        assert len(set(label_of.values())) == 2
    assert len(pt.json("show", media / "solo_a.wav")["speakers"]) == 1


def test_search_by_clip_finds_that_voice_only(world):
    pt, media = world
    res = pt.json("voice", pt.work / "truth" / "query_a.wav")
    hits = res[0]["matches"]
    files = sorted(h["path"].rsplit("/", 1)[1] for h in hits)
    assert files == ["conv_ab.wav", "solo_a.wav"]
    ab = next(h for h in hits if h["path"].endswith("conv_ab.wav"))
    assert ab["similarity"] > 0.7
    truth_a = [(a, b) for a, b, v in _truth(pt, "conv_ab.wav") if v == "A"]
    for a, b, _ in ab["ranges"]:  # every matched moment is inside one of A's turns
        assert any(a >= ta - 1.5 and b <= tb + 1.5 for ta, tb in truth_a), (a, b)


def test_like_and_names(world):
    pt, media = world
    bc = pt.json("show", media / "conv_bc.wav")
    b_label = next(t["label"] for t in bc["turns"] if t["t0"] < 2)  # conv_bc opens with B
    like = pt.json("voice", "--like", f"{media / 'conv_bc.wav'}:{b_label}")
    assert [h["path"].rsplit("/", 1)[1] for h in like[0]["matches"]] == ["conv_ab.wav"]
    pt.json("name", "Bilal", f"{media / 'conv_bc.wav'}:{b_label}")
    auto = pt.json("name", "Bilal", "--auto")
    assert [r["path"].rsplit("/", 1)[1] for r in auto["auto"]] == ["conv_ab.wav"]
    named = pt.json("speakers")
    assert sorted(r["path"].rsplit("/", 1)[1] for r in named if r["voice"] == "Bilal") == ["conv_ab.wav", "conv_bc.wav"]
    by_name = pt.json("voice", "--name", "Bilal")
    assert {h["path"].rsplit("/", 1)[1] for h in by_name[0]["matches"]} == {"conv_ab.wav", "conv_bc.wav"}
    dialog = pt.json("show", media / "conv_ab.wav")
    assert any(s["voice"] == "Bilal" for s in dialog["speakers"])


def test_extract_per_speaker(world):
    pt, media = world
    out = pt.json("extract", media / "conv_de.wav", "--out", pt.work / "x")
    assert len(out) == 2
    truth = {}
    for a, b, v in _truth(pt, "conv_de.wav"):
        truth[v] = truth.get(v, 0) + (b - a)
    assert sorted(round(o["seconds"]) // 5 for o in out) == sorted(round(s) // 5 for s in truth.values()) or \
        abs(sum(o["seconds"] for o in out) - sum(truth.values())) < 10


def test_older_transcripts_get_voices_by_default(tmp_path, model_cache):
    """Transcribed by something else (no catalogue entry): the next plain run catalogues the files and
    indexes their voices without re-transcribing; the run after that does nothing."""
    pt = Pytts(tmp_path, model_cache)
    media = media_set("voices", pt.work)
    pt.run(media, "--no-translate", "--no-db")
    n = len(pt.whisper_runs)
    pt.run(media, "--no-translate")
    assert pt.code == 0, pt.err
    assert len(pt.whisper_runs) == n  # nothing re-transcribed
    assert "voices indexed (2 speakers)" in pt.err and "voices indexed for 4 files" in pt.err
    sp = pt.json("speakers")
    assert sum(1 for r in sp if r["path"].endswith("conv_ab.wav")) == 2
    assert (media / "conv_ab.wav.transcription.dialog.txt").is_file()
    seg = pt.json("show", media / "conv_ab.wav")["segments"]
    assert seg and all(s["speaker"] for s in seg if s["t0"] is not None)
    pt.run(media, "--no-translate")
    assert "voices indexed" not in pt.err and len(pt.json("speakers")) == len(sp)


def test_voices_added_to_catalogued_files(tmp_path, model_cache):
    pt = Pytts(tmp_path, model_cache)
    media = media_set("voices", pt.work)
    pt.run(media, "--no-translate", "--no-diarize")
    assert pt.json("speakers") == []
    before = pt.sql("SELECT r.status, r.source, r.timings FROM results r JOIN media m ON m.id = r.media_id "
                    "WHERE m.name = 'conv_bc.wav'")[0]
    n = len(pt.whisper_runs)
    pt.run(media, "--no-translate")
    assert pt.code == 0, pt.err
    assert len(pt.whisper_runs) == n
    assert len([r for r in pt.json("speakers") if r["path"].endswith("conv_bc.wav")]) == 2
    after = pt.sql("SELECT r.status, r.source, r.timings, r.voice_model FROM results r JOIN media m "
                   "ON m.id = r.media_id WHERE m.name = 'conv_bc.wav'")[0]
    assert after["status"] == before["status"] and after["source"] == "run" and after["voice_model"]
    assert all(s["speaker"] for s in pt.json("show", media / "conv_bc.wav")["segments"])
    pt.run(media, "--no-translate", "--no-backfill-voices", "--overwrite", "--no-diarize")  # opt out works


def test_voices_tui_listen_name_rename_forget(world, tmp_path, monkeypatch):
    """The voices UI end to end through Textual's pilot: play, name, rename, forget, similar, bulk-name."""
    pytest.importorskip("textual")
    import asyncio
    import soundfile as sf
    from pytts.voices_tui import VoicesApp
    pt, media = world
    played = tmp_path / "played.wav"
    player = tmp_path / "player.sh"
    player.write_text(f'#!/bin/sh\ncp "$1" "{played}"\n')
    player.chmod(0o755)
    monkeypatch.setenv("PYTTS_PLAYER", str(player))

    def voice_rows():
        return {r["name"]: r["n"] for r in pt.sql("SELECT v.name, COUNT(sp.id) AS n FROM voices v "
                                                 "LEFT JOIN speakers sp ON sp.voice_id = v.id GROUP BY v.id")}

    async def go():
        app = VoicesApp(str(pt.db), seconds=6)
        async with app.run_test(size=(160, 45)) as pilot:
            await pilot.pause()
            app.query_one("#voices").move_cursor(row=0)  # (unnamed)
            await pilot.pause()
            speakers = app.query_one("#speakers")
            assert speakers.row_count >= 3  # unnamed speakers listed first
            speakers.focus()
            await pilot.press("p")
            await app.workers.wait_for_complete()
            await pilot.pause(0.5)
            assert played.is_file() and 2 < sf.info(played).duration <= 6.5
            assert app.sample_i == 0 and len(app.samples) >= 3
            one = played.read_bytes()
            await pilot.press("p")  # again: the next sample of the same speaker
            await app.workers.wait_for_complete()
            await pilot.pause(0.5)
            assert app.sample_i == 1 and played.read_bytes() != one
            await pilot.press("left_square_bracket")  # [ : back to the first
            await app.workers.wait_for_complete()
            await pilot.pause(0.5)
            assert app.sample_i == 0 and played.read_bytes() == one
            first = app.current_speaker()["id"]
            await pilot.press("n")
            await pilot.pause()
            await pilot.press(*"Zed", "enter")
            await app.workers.wait_for_complete()
            await pilot.pause()
            assert voice_rows().get("Zed") == 1
            assert pt.sql("SELECT v.name FROM speakers sp JOIN voices v ON v.id = sp.voice_id WHERE sp.id = ?",
                          first)[0]["name"] == "Zed"
            voices = app.query_one("#voices")
            voices.focus()
            keys = [k.value for k in voices.rows]
            voices.move_cursor(row=keys.index("Zed"))
            await pilot.pause()
            await pilot.press("e")
            await pilot.pause()
            await pilot.press("ctrl+u", *"Zara", "enter")
            await app.workers.wait_for_complete()
            await pilot.pause()
            assert "Zara" in voice_rows() and "Zed" not in voice_rows()
            keys = [k.value for k in voices.rows]
            voices.move_cursor(row=keys.index("Zara"))
            voices.focus()
            await pilot.pause()
            await pilot.press("x")
            await pilot.pause()
            await pilot.press("y")
            await app.workers.wait_for_complete()
            await pilot.pause()
            assert "Zara" not in voice_rows()
            voices.move_cursor(row=0)  # (unnamed)
            await pilot.pause()
            speakers.focus()
            await pilot.press("f")
            await pilot.pause()
            assert app.view == "similar" and speakers.row_count >= 1
            voices.move_cursor(row=0)
            app.view = "__unnamed__"
            await app.show_speakers()
            speakers.focus()
            await pilot.press("space", "space")
            await pilot.pause()
            assert len(app.marked) == 2
            await pilot.press("n")
            await pilot.pause()
            await pilot.press("ctrl+u", *"Pair", "enter")
            await app.workers.wait_for_complete()
            await pilot.pause()
            assert voice_rows().get("Pair") == 2 and not app.marked
    asyncio.run(go())
    # the same edits from the command line
    out = pt.json("name", "Pair", "--rename", "Duo")
    assert out["result"] == "renamed" and "Duo" in voice_rows()
    some = pt.sql("SELECT sp.id FROM speakers sp JOIN voices v ON v.id = sp.voice_id WHERE v.name = 'Duo'")[0]["id"]
    pt.json("name", "--unassign", str(some))
    assert voice_rows().get("Duo") == 1
    pt.json("name", "Duo", "--remove")
    assert "Duo" not in voice_rows()
    lst = pt.json("voices", "--list")
    assert "unnamed_speakers" in lst
    saved = pt.json("listen", f"{media / 'conv_ab.wav'}:S1", "--save", tmp_path / "s.wav", "--seconds", "5")
    assert 2 < saved["seconds"] <= 5.5 and (tmp_path / "s.wav").is_file() and saved["sample"] == 1
    second = pt.json("listen", f"{media / 'conv_ab.wav'}:S1", "-n", "2", "--save", tmp_path / "s2.wav", "--seconds", "5")
    assert second["sample"] == 2 and second["samples"] >= 3
    assert (tmp_path / "s2.wav").read_bytes() != (tmp_path / "s.wav").read_bytes()
    bad = pt.cmd("listen", f"{media / 'conv_ab.wav'}:S1", "-n", "999")
    assert bad.code != 0 and "samples of" in bad.err
    pt.json("name", "Bee", f"{media / 'conv_ab.wav'}:S2", f"{media / 'conv_bc.wav'}:S1")
    files = [pt.json("listen", "Bee", "-n", str(i), "--save", tmp_path / f"b{i}.wav")["speaker"] for i in (1, 2)]
    assert files[0].split(" · ")[-2] != files[1].split(" · ")[-2]  # a voice's next sample is its other recording


def test_same_person_grouped_across_files(tmp_path, model_cache):
    """By default each person becomes one voice across files: "Unknown N" until named; a name sticks
    and new files of that person join it; your unnaming isn't undone."""
    pt = Pytts(tmp_path, model_cache)
    media = media_set("voices", pt.work)
    later = media.parent / "later"
    later.mkdir()
    (media / "solo_a.wav").rename(later / "solo_a.wav")
    pt.run(media, "--no-translate")
    assert pt.code == 0, pt.err
    assert "new Unknown" in pt.err

    def groups():
        rows = pt.sql("SELECT v.name, m.name AS file, sp.label FROM speakers sp JOIN media m ON m.id = sp.media_id "
                      "LEFT JOIN voices v ON v.id = sp.voice_id")
        out = {}
        for r in rows:
            out.setdefault(r["name"], set()).add(f"{r['file']}:{r['label']}")
        return out
    g = groups()
    assert len(g) == 5 and all(k and k.startswith("Unknown ") for k in g)  # A, B, C, D, E
    b = next(k for k, v in g.items() if v == {"conv_ab.wav:S2", "conv_bc.wav:S1"})   # B, in two files
    a = next(k for k, v in g.items() if "conv_ab.wav:S1" in v)
    lst = pt.json("voices", "--list")
    assert all(v["auto"] for v in lst["voices"])
    pt.json("name", a, "--rename", "Alice")       # name A once ...
    pt.run(later, "--no-translate")                # ... and A's next recording joins "Alice" by itself
    assert "solo_a.wav:S1" in groups()["Alice"] and "1 speaker matched" in pt.err
    one = pt.sql("SELECT sp.id FROM speakers sp JOIN voices v ON v.id = sp.voice_id WHERE v.name = ?", b)[0]["id"]
    pt.json("name", "--unassign", str(one))
    pt.json("voices", "--list")                    # grouping runs again: the unassigned speaker stays unnamed
    assert pt.sql("SELECT voice_id FROM speakers WHERE id = ?", one)[0]["voice_id"] is None
    regrouped = pt.cmd("voices", "--regroup", "--list")
    assert regrouped.code == 0
    g = groups()
    assert g["Alice"] == {"conv_ab.wav:S1", "solo_a.wav:S1"}  # your name survives a regroup
    assert any(v == {"conv_ab.wav:S2", "conv_bc.wav:S1"} for k, v in g.items() if k and k.startswith("Unknown"))
