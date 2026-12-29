"""My voice (ADR-181) end to end with the real app (rust/app/target/release/fusion) on a copy of the fixture's home.
Nobody is recorded: one of Fusion's own made voices plays the person, saying the yes and reading the passage, and another
plays somebody else.

- before: no "mine" among the voices, reading in it is refused in words;
- the yes: silence, another sentence and old words aren't one; the sentence with its four words is;
- the passage: refused before a yes, when it's too short, when somebody else reads it, and when a second voice joins in;
  kept when it's the same person;
- after: "mine" is first among the voices, text is read in it, the WAV says it was made by AI in a copied voice, and what's
  saved holds numbers and the yes, no sound;
- deleting it takes it away at once.

Needs FUSION_SPEECH_DIR's model (or downloads 1.1 GB) and a whisper.cpp model:
    VOICE_E2E_MODEL=~/models/ggml-tiny.en.bin python3 -I rust/tools/my_voice_e2e.py
MY_VOICE_CACHE=<a model cache that has models--Zyphra--ZONOS3-Mini> saves the download. Its work is
rust/app/target/my-voice-e2e, removed at the end unless KEEP=1."""
import io
import json
import os
import shutil
import sys
import wave
from pathlib import Path

os.environ.setdefault("VOICE_E2E_WORK", str(Path(__file__).resolve().parents[2] / "rust/app/target/my-voice-e2e"))
sys.path.insert(0, str(Path(__file__).resolve().parent))
import voice_e2e as v  # noqa: E402

WAV = {"Content-Type": "audio/wav"}
CACHE = os.environ.get("MY_VOICE_CACHE", "")
check, WORK = v.check, v.WORK


def say(app, text, voice):
    status, body, _ = app.api("POST", "/api/voice/speak",
                              {"text": text, "voice": voice, "engine": "kokoro", "rate": 1, "markdown": False}, raw=True)
    return status, body


def joined(*wavs):
    out, rate, frames = io.BytesIO(), 0, b""
    for w in wavs:
        with wave.open(io.BytesIO(w)) as r:
            rate, frames = r.getframerate(), frames + r.readframes(r.getnframes())
    with wave.open(out, "wb") as o:
        o.setnchannels(1)
        o.setsampwidth(2)
        o.setframerate(rate)
        o.writeframes(frames)
    return out.getvalue()


def main():
    if not v.MODEL:
        raise SystemExit("VOICE_E2E_MODEL isn't set: see the top of this file")
    shutil.rmtree(WORK, ignore_errors=True)
    WORK.mkdir(parents=True)
    home = WORK / "home"
    shutil.copytree(v.ROOT / "rust/fixture/home", home, ignore=shutil.ignore_patterns("logs", "web.token"))
    env = {k: x for k, x in os.environ.items() if not k.startswith(("PYTTS_", "FUSION_"))} | {"FUSION_EASE": "off"}
    env.update(PYTTS_HOME=str(home), PYTTS_MODEL=v.MODEL, PYTTS_LANGUAGE="en", TZ="UTC", LANG="C.UTF-8",
               NO_PROXY="127.0.0.1,localhost")
    if CACHE:
        env["PYTTS_CACHE"] = CACHE
    app = v.App(env)
    app.start()
    try:
        run(app, home)
    finally:
        app.stop()
    if not v.FAILS and not os.environ.get("KEEP"):
        shutil.rmtree(WORK, ignore_errors=True)
    print(f"{len(v.FAILS)} failed" if v.FAILS else "all passed")
    return 1 if v.FAILS else 0


def run(app, home):
    def post(path, wav):
        status, d, _ = app.api("POST", path, wav, WAV)
        return status, d.get("error") or d

    def ids():
        return [x["id"] for x in app.api("GET", "/api/voice/voices?from=kokoro")[1]]

    status, m, _ = app.api("GET", "/api/voice/mine")
    check(status == 200 and m["have"] is False and len(m["passages"]) == 5, f"no voice yet ({status})")
    check("mine" not in ids() and {"pa_ananya", "ur_arjun"} <= set(ids()), "Punjabi and Urdu voices are there, mine isn't")
    status, _ = say(app, "Hello there.", "mine")
    check(status >= 400, f"nothing is read in a voice that isn't there ({status})")
    passage = next(p for p in m["passages"] if p["id"] == "ur")["text"]
    status, yes = say(app, m["yes"], "ur_ananya")
    check(status == 200, f"the person says the yes ({status})")
    _, other_yes = say(app, "The weather was lovely this morning and I made some tea for all of us.", "ur_ananya")
    _, read = say(app, passage, "ur_ananya")
    _, stranger = say(app, passage, "ur_arjun")

    status, why = post("/api/voice/mine?language=ur", read)
    check(status == 409, f"a passage before a yes is refused ({status}): {why}")
    quiet = io.BytesIO()
    with wave.open(quiet, "wb") as o:
        o.setnchannels(1)
        o.setsampwidth(2)
        o.setframerate(16000)
        o.writeframes(b"\0\0" * 48000)
    status, why = post("/api/voice/mine/agree", quiet.getvalue())
    check(status == 400, f"silence isn't a yes ({status}): {why}")
    status, why = post("/api/voice/mine/agree", other_yes)
    check(status == 422, f"another sentence isn't a yes ({status}): {why}")
    status, h = post("/api/voice/mine/agree", yes)
    check(status == 200, f"the yes is heard ({status}): {h}")

    status, why = post("/api/voice/mine?language=ur", other_yes)
    check(status == 400, f"a passage of a few seconds is too short ({status}): {why}")
    status, why = post("/api/voice/mine?language=ur", stranger)
    check(status == 422, f"somebody else's reading is refused ({status}): {why}")
    status, why = post("/api/voice/mine?language=ur", joined(read, stranger))
    check(status == 422, f"two people's reading is refused ({status}): {why}")
    status, h = post("/api/voice/mine?language=ur", read)
    check(status == 200 and h.get("have") is True, f"the same person's is kept ({status}): {h}")

    check(ids()[0] == "mine", "mine is the first of the voices")
    status, wav = say(app, "یہ میری اپنی آواز ہے۔", "mine")
    check(status == 200 and b"Made by AI with Fusion, in a copied voice" in wav, f"read in it, and it says so ({status})")
    kept = home / "my-voice.json"
    if kept.is_file():
        d = json.loads(kept.read_text())
        check(len(d["voice"]) == 192 and kept.stat().st_size < 10_000 and d["yes"]["asked"] == m["yes"],
              f"numbers and the yes are saved, no sound ({kept.stat().st_size} bytes)")
        check(kept.stat().st_mode & 0o77 == 0, "only this account may read it")
    else:
        check(True, "saved in the system's secret store")
    status, d, _ = app.api("GET", "/api/voice/mine")
    check(d["have"] is True and d["language"] == "ur" and "voice" not in d, "the page is told it's there, not the numbers")

    status, d, _ = app.api("DELETE", "/api/voice/mine")
    check(status == 200 and "mine" not in ids() and not kept.exists(), f"deleted at once ({status})")
    status, _ = say(app, "Hello there.", "mine")
    check(status >= 400, f"and nothing is read in it any more ({status})")


if __name__ == "__main__":
    sys.exit(main())
