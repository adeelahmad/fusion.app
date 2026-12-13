"""Voice rules on real voices (LibriSpeech conversations, CAM++ for real): leave a person's parts out, don't
transcribe recordings they speak in, and transcribe just the parts of a voice a rule names when only recordings
with a known voice are transcribed."""

import asyncio
import json

import pytest

from conftest import HAVE_SPEECH, HAVE_VOICE_MODEL, Pytts, media_set

pytestmark = pytest.mark.skipif(not (HAVE_SPEECH and HAVE_VOICE_MODEL), reason="needs LibriSpeech + CAM++")


def _truth(pt, name):
    return json.loads((pt.work / "truth" / (name + ".json")).read_text())


def _rule(pt, name, policy):
    """A collection with this voice rule (as the web app's Voices tab saves it)."""
    from pytts import voicerules as VR
    from pytts.store import Store

    async def go():
        st = await Store(str(pt.db)).open()
        try:
            await st.db.execute("INSERT INTO collections(name, created) VALUES (?, 0)", (name,))
            await st.db.commit()
            cid = (await st._one("SELECT id FROM collections WHERE name = ?", (name,)))["id"]
            return await VR.put(st, cid, policy)
        finally:
            await st.close()
    return asyncio.run(go())


def _clear_rules(pt):
    pt.sql("UPDATE collections SET voice_policy = NULL")


def _inside(seg, turns, margin=0.3):
    mid = (seg["t0"] + seg["t1"]) / 2
    return any(t0 + margin < mid < t1 - margin for t0, t1 in turns)


def test_voice_rules_on_real_voices(tmp_path, model_cache):
    pt = Pytts(tmp_path, model_cache)
    media = media_set("voices", pt.work)
    pt.run(media, "--no-translate")
    assert pt.code == 0, pt.err
    voice_in = lambda f: pt.sql("SELECT DISTINCT v.id, v.name FROM speakers sp JOIN media m ON m.id = sp.media_id "  # noqa
                                "JOIN voices v ON v.id = sp.voice_id WHERE m.name = ?", f)
    a = voice_in("solo_a.wav")[0]
    pt.json("name", a["name"], "--rename", "Alice")
    b = next(v for v in voice_in("conv_ab.wav") if v["id"] != a["id"])
    before = pt.json("show", media / "conv_ab.wav")
    a_turns = [(t0, t1) for t0, t1, v in _truth(pt, "conv_ab.wav") if v == "A"]
    assert any(_inside(s, a_turns) for s in before["segments"])

    # leave Alice's parts out
    _rule(pt, "Private", {"action": "skip", "scope": "parts", "chosen": [a["id"]]})
    pt.run(media / "conv_ab.wav", "--no-translate", "--existing", "overwrite")
    assert pt.code == 0, pt.err
    assert "voice rules:" in pt.err and "leave their parts out" in pt.err
    after = pt.json("show", media / "conv_ab.wav")
    assert after["segments"] and not any(_inside(s, a_turns) for s in after["segments"])
    b_turns = [(t0, t1) for t0, t1, v in _truth(pt, "conv_ab.wav") if v == "B"]
    assert all(_inside(s, b_turns, margin=-1.0) for s in after["segments"])
    assert "Alice" not in (media / "conv_ab.wav.transcription.dialog.txt").read_text()
    assert not (media / "conv_ab.wav.transcription.partial").exists()

    # don't transcribe a recording Alice speaks in
    _clear_rules(pt)
    _rule(pt, "Never Alice", {"action": "skip", "scope": "file", "chosen": [a["id"]]})
    pt.run(media / "solo_a.wav", "--no-translate", "--existing", "overwrite")
    assert pt.code == 0, pt.err
    row = pt.sql("SELECT r.kind, r.status FROM results r JOIN media m ON m.id = r.media_id WHERE m.name = 'solo_a.wav'")[0]
    assert row["kind"] == "voices" and "Alice speaks in it" in row["status"]

    # only known voices, and no one named in conv_bc: a rule naming B (still "Unknown") gets just B's parts done
    _clear_rules(pt)
    _rule(pt, "B only", {"action": "transcribe", "scope": "parts", "chosen": [b["id"]]})
    pt.run(media / "conv_bc.wav", "--no-translate", "--existing", "overwrite", "--only-known-voices")
    assert pt.code == 0, pt.err
    show = pt.json("show", media / "conv_bc.wav")
    bc_b = [(t0, t1) for t0, t1, v in _truth(pt, "conv_bc.wav") if v == "B"]
    bc_c = [(t0, t1) for t0, t1, v in _truth(pt, "conv_bc.wav") if v == "C"]
    assert show["segments"] and not any(_inside(s, bc_c) for s in show["segments"])
    assert any(_inside(s, bc_b) for s in show["segments"])
    # and with no rule for them, D and E's conversation waits with its voices only
    pt.run(media / "conv_de.wav", "--no-translate", "--existing", "overwrite", "--only-known-voices")
    kind = pt.sql("SELECT r.kind FROM results r JOIN media m ON m.id = r.media_id WHERE m.name = 'conv_de.wav'")[0]["kind"]
    assert kind == "voices"
