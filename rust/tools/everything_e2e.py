"""One search over everything, decisions and speech (ADR-136, ADR-137) end to end, with the real app: pictures, a video, a
sound and a text read by EmbeddingGemma 2 and found together; Choose one, Yes or no and Score; a text read aloud and then
transcribed by Parakeet; and the voice chat's own voices.

It needs MediaPipe's own test pictures (GOOGLE_PICTURES, as google_models_e2e.py) and downloads about 2 GB of models, unless
EVERYTHING_CACHE is a folder that has them (its folders are linked into the app's cache), and GOOGLE_MODELS one with Laya.
Run after `cargo build --release` in rust/app:
    TMPDIR=$HOME/scratch/tmp GOOGLE_PICTURES=... python3 -I rust/tools/everything_e2e.py
Its work is EVERYTHING_E2E_WORK, else PARITY_FIXTURES/everything-e2e, removed at the end unless KEEP=1."""
import base64
import json
import os
import shutil
import sqlite3
import subprocess
import sys
import urllib.parse
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import capture_e2e as base  # noqa: E402
import google_models_e2e as google  # noqa: E402
import sources_e2e as sources  # noqa: E402

base.WORK = Path(os.environ.get("EVERYTHING_E2E_WORK") or base.FIXTURES / "everything-e2e")
check, until = base.check, base.until
TEXT = "Hello, I was charged twice for my order last Tuesday. Please refund the second payment."
DECIDE = {
    "format": 1, "id": "e2e-decide", "version": 1, "title": "Decisions", "enabled": True,
    "triggers": ["manual"], "takes": {"op": "kind", "any": ["document"]},
    "nodes": [
        {"id": "read", "step": "doc.text"},
        {"id": "index", "step": "text.embed"},
        {"id": "team", "step": "decide.choice", "params": {
            "ask": "Which team should answer this?",
            "answers": "billing: payments, charges and refunds\ntechnical: something is broken or doesn't work\n"
                       "sales: somebody wants to buy something"}},
        {"id": "refund", "step": "decide.yes_no", "params": {"ask": "The sender asks for a refund"}},
        {"id": "urgent", "step": "decide.score", "params": {
            "ask": "How unhappy is the sender?", "levels": "not at all\na little\nvery"}},
        {"id": "aloud", "step": "text.speak", "params": {"voice": "bf_emma"}},
        {"id": "pocket", "step": "text.speak", "params": {"voice": "alba"}},
    ],
    "edges": [{"from": "read.text", "to": f"{n}.text"} for n in ("team", "refund", "urgent", "aloud", "pocket")]
    + [{"from": "read.text", "to": "index.after"}],
    "layout": {"nodes": {}},
}
HEAR = {
    "format": 1, "id": "e2e-hear", "version": 1, "title": "Parakeet", "enabled": True,
    "triggers": ["manual"], "takes": {"op": "kind", "any": ["audio"]},
    "nodes": [{"id": "sound", "step": "audio.decode"}, {"id": "hear", "step": "asr.parakeet"}],
    "edges": [{"from": "sound.audio", "to": "hear.audio"}], "layout": {"nodes": {}},
}


def link_all(src, dst):
    dst.mkdir(parents=True, exist_ok=True)
    for f in Path(src).iterdir():
        if not (dst / f.name).exists():
            (dst / f.name).symlink_to(f)


def names(found, kind):
    for g in (found or {}).get("groups", []):
        if g["kind"] == kind:
            return [h["name"] for h in g["hits"]]
    return []


def main():
    pictures = Path(os.environ.get("GOOGLE_PICTURES") or "")
    if not (pictures / "burger.jpg").is_file():
        raise SystemExit("GOOGLE_PICTURES: the folder with MediaPipe's test pictures")
    if base.WORK.exists():
        shutil.rmtree(base.WORK)
    base.WORK.mkdir(parents=True)
    home, env = base.make_home()
    env["FUSION_MODEL_DOWNLOAD"] = "1"
    for cache in filter(None, (os.environ.get("EVERYTHING_CACHE") or "").split(":")):
        link_all(cache, base.WORK / "cache")
        link_all(cache, home / "models/fastembed")
    if os.environ.get("GOOGLE_MODELS"):
        (home / "models").mkdir(exist_ok=True)
        for f in Path(os.environ["GOOGLE_MODELS"]).glob("*.task"):
            if not (home / "models" / f.name).exists():
                (home / "models" / f.name).symlink_to(f)
    media = base.WORK / "in"
    media.mkdir()
    for name in ("burger.jpg", "cats_and_dogs.jpg", "portrait.jpg", "speech_16000_hz_mono.wav"):
        shutil.copy(pictures / name, media / name)
    subprocess.run(["ffmpeg", "-v", "error", "-y", "-loop", "1", "-t", "6", "-i", str(media / "cats_and_dogs.jpg"), "-loop", "1",
                    "-t", "6", "-i", str(media / "burger.jpg"), "-filter_complex",
                    "[0]scale=640:360,setsar=1[a];[1]scale=640:360,setsar=1[b];[a][b]concat=n=2,format=yuv420p", "-r", "10",
                    "-c:v", "libx264", str(media / "pets-then-lunch.mp4")], check=True)
    subprocess.run(["ffmpeg", "-v", "error", "-y", "-f", "lavfi", "-i", "sine=frequency=440:duration=6", "-ar", "16000",
                    str(media / "tone.wav")], check=True)
    (media / "complaint.txt").write_text(TEXT)
    for f in media.iterdir():
        sources.old(f)
    app = base.App(env, home)
    app.start()
    try:
        st, flows = app.api("GET", "/api/flows")
        flows = {f["id"]: f for f in (flows or {}).get("flows", [])}
        check(flows.get("meaning", {}).get("builtin") and not flows["meaning"].get("problems"),
              "the workflow that indexes everything is built in, with no problems")
        for f in flows.values():
            if "resource.added" in f.get("triggers", []) and f.get("enabled"):
                app.api("PATCH", f"/api/flows/{f['id']}", {"enabled": False})
        # the built-in model reads the text (the fixture names a paid provider with an invented key)
        st, _ = app.api("POST", "/api/settings", {"embed_provider": "fastembed"})
        check(st == 200, f"search by meaning uses the built-in model ({st})")
        st, r = app.api("POST", "/api/watch", {"path": str(media),
                                              "options": {"kinds": ["image", "video", "audio", "document"]}})
        check(st == 200, f"a folder that takes all of them ({st} {str(r)[:200]})")
        rows = until("the files", lambda: sources.resources(home, str(media)), lambda r: len(r) >= 7, 180) or []
        by = {Path(p).name: rid for rid, p, _, _ in rows}
        for flow in (DECIDE, HEAR):
            st, r = app.api("PUT", f"/api/flows/{flow['id']}", flow)
            if st not in (200, 201):
                print("     ", str(r)[:400])
                st, r = app.api("POST", "/api/flows", flow)
            check(st in (200, 201), f"a workflow is kept: {flow['title']} ({st} {str(r)[:300]})")

        for name in by:
            if name != "complaint.txt":
                google.run(app, "meaning", by[name], 900)
        google.run(app, "e2e-decide", by["complaint.txt"], 900)

        # one search, every kind
        def search(**q):
            st, found = app.api("GET", "/api/search/everything?" + urllib.parse.urlencode(q))
            check(st == 200, f"a search answers: {q} ({st}{'' if st == 200 else ' ' + str(found)[:300]})")
            return found or {}

        found = search(q="a hamburger on a plate")
        check(names(found, "pictures")[:1] == ["burger.jpg"], f"words find the picture ({names(found, 'pictures')})")
        videos = [h for g in found.get("groups", []) if g["kind"] == "videos" for h in g["hits"]]
        check(videos and videos[0]["name"] == "pets-then-lunch.mp4", f"and the video ({videos[:2]})")
        found = search(q="cats and dogs")
        check(names(found, "pictures")[:1] == ["cats_and_dogs.jpg"], f"other words find the other ({names(found, 'pictures')})")
        found = search(q="a customer wants a refund")
        check(names(found, "files")[:1] == ["complaint.txt"], f"what is written is found by what it means ({names(found, 'files')})")
        found = search(q="a steady beep")
        check(names(found, "sounds")[:1] == ["tone.wav"], f"and a sound by what it sounds like ({names(found, 'sounds')})")
        found = search(like=f"x{by['burger.jpg']}")
        check("burger.jpg" not in names(found, "pictures")[:1], f"what is like a picture isn't the picture ({names(found, 'pictures')})")
        found = search(q="cats and dogs", kinds="pictures")
        check([g["kind"] for g in found.get("groups", [])] == ["pictures"], "only the kinds asked for")
        found = search(q="cats and dogs", **{"from": "2099-01-01"})
        check(not names(found, "pictures"), "dates narrow it")
        url = "data:image/jpeg;base64," + base64.b64encode((pictures / "burger_crop.jpg").read_bytes()).decode()
        st, found = app.api("POST", "/api/search/everything", {"image": url})
        check(st == 200 and names(found, "pictures")[:1] == ["burger.jpg"], f"a picture finds its like ({st} {names(found, 'pictures')})")

        # words, a picture and a sound read together (ADR-179)
        st, found = app.api("POST", "/api/search/everything", {"image": url, "text": "no, dogs and cats playing"})
        check(st == 200 and set(names(found, "pictures")[:2]) == {"burger.jpg", "cats_and_dogs.jpg"},
              f"words beside a picture turn it ({st} {names(found, 'pictures')})")
        beep = base64.b64encode((media / "tone.wav").read_bytes()).decode()
        st, found = app.api("POST", "/api/search/everything", {"sound": f"data:audio/wav;base64,{beep}"})
        check(st == 200 and names(found, "sounds")[:1] == ["tone.wav"], f"a sound finds its like ({st} {names(found, 'sounds')})")
        st, r = app.api("POST", "/api/search/everything", {"text": "only words"})
        check(st == 400, f"words alone are asked for the other way ({st})")

        # one look, as the Live page asks (ADR-179)
        def live(step, picture=None, sound=None, **params):
            body = {"step": step, "params": params}
            if picture:
                body["picture"] = "data:image/jpeg;base64," + base64.b64encode((pictures / picture).read_bytes()).decode()
            if sound:
                body["sound"] = sound
            st, r = app.api("POST", "/api/live", body)
            return st, (r or {}).get("items") or []
        st, hands = live("image.hands", "thumb_up.jpg")
        check(st == 200 and [h.get("gesture") for h in hands] == ["thumb up"], f"a hand, live ({st} {str(hands)[:200]})")
        st, things = live("image.detect", "cats_and_dogs.jpg", model="efficientdet", only=["dog"], max=1)
        check(st == 200 and [t["label"] for t in things] == ["dog"], f"one dog, live ({st} {str(things)[:200]})")
        said = (pictures / "speech_16000_hz_mono.wav").read_bytes()[44:64044]
        st, heard = live("sound.classify", sound=base64.b64encode(said).decode())
        check(st == 200 and heard and heard[0]["label"] == "Speech", f"speech, live ({st} {heard})")
        st, _ = live("image.faces", "portrait.jpg")
        check(st == 400, f"no step that knows a person answers live ({st})")

        # a dog followed from one frame to the next, then let go
        both = "data:image/jpeg;base64," + base64.b64encode((pictures / "cats_and_dogs.jpg").read_bytes()).decode()
        def followed(**more):
            st, r = app.api("POST", "/api/live", {"step": "objects.follow", "session": "e2e", "params": {"size": "quick"}, "picture": both, **more})
            return st, [i["id"] for i in (r or {}).get("items") or []], (r or {}).get("lost")
        first = followed(show=[{"id": 1, "label": "Dog", "places": [[0.3, 0.45, True]]}])
        check(first[:2] == (200, [1]), f"a thing shown is cut out ({first})")
        check(followed()[:2] == (200, [1]), "and in the next frame")
        added = followed(show=[{"id": 1, "places": [[0.6, 0.5, True]]}])
        check(added[:2] == (200, [1]), f"a part is added to it ({added})")
        check(followed(drop=[1])[:2] == (200, []), "and gone once let go")
        st, _ = app.api("POST", "/api/live", {"step": "objects.follow", "session": "e2e", "end": True})
        check(st == 200, f"the session ends ({st})")

        # words from live sound, a second at a time
        said, final = (pictures / "speech_16000_hz_mono.wav").read_bytes()[44:], []
        for at in range(0, len(said), 32000):
            st, r = app.api("POST", "/api/live", {"step": "asr.parakeet", "session": "words", "sound": base64.b64encode(said[at:at + 32000]).decode(),
                                                  "end": at + 32000 >= len(said)})
            final += (r or {}).get("final") or []
        text = " ".join(f["text"] for f in final).lower()
        check(st == 200 and "text to mike" in text and "home late" in text, f"what is said is written down live ({st} {text})")

        # a text put right, and what the small model doesn't read
        st, r = app.api("POST", "/api/write", {"job": "proofread", "text": "Their is several typo in this sentense."})
        check(st == 200 and "sentence" in (r or {}).get("text", "") and any(x["kind"] == "in" for x in r["pieces"]), f"a text is put right ({st} {r})")
        st, r = app.api("POST", "/api/write", {"job": "poem", "text": "x"})
        check(st == 400, f"a job there isn't is refused ({st})")

        # what a question learnt is used again without its examples
        asked = {"type": "choice", "criteria": {"money": "", "parcel": ""},
                 "examples": {"money": ["I was billed twice", "my card was charged again"],
                              "parcel": ["the box never came", "where is my delivery"]}}
        st, r = app.api("POST", "/api/decide", {"text": TEXT, "questions": {"about": asked}, "export": True})
        taught = ((r or {}).get("taught") or {}).get("about")
        check(st == 200 and taught, f"what it learnt comes back ({st} {str(r)[:300]})")
        again = {"type": "choice", "criteria": asked["criteria"], "taught": taught}
        st, b = app.api("POST", "/api/decide", {"text": TEXT, "questions": {"about": again}})
        same = [((x or {}).get("answers") or {}).get("about", {}).get("probabilities") for x in (r, b)]
        check(st == 200 and same[0] and same[0] == same[1], f"and decides the same ({st} {same} {str(b)[:200]})")

        # the decisions kept with the file
        con = sqlite3.connect(f"file:{home / 'pytts.db'}?mode=ro", uri=True)
        decided = {k: json.loads(d) for k, d in con.execute("SELECT key, data FROM derivatives WHERE kind = 'decision'")}
        con.close()
        labels = {k: d["items"][0]["label"] for k, d in decided.items()}
        print("   decided:", labels)
        check(labels.get("team") == "billing", "the right team is chosen")
        check(labels.get("refund") == "The sender asks for a refund: yes", "it asks for a refund: yes")
        check(labels.get("urgent") in ("a little", "very"), "and it isn't happy")
        _, _, files = google.found(home, by["complaint.txt"])
        made = [(key, f) for kind, key, f in files if kind == "speech"]
        check({k for k, _ in made} == {"aloud", "pocket"}, f"read aloud by both models ({made})")

        # what was read aloud, heard by Parakeet
        con = sqlite3.connect(f"file:{home / 'pytts.db'}?mode=ro", uri=True)
        spoken = con.execute("SELECT id, key FROM derivatives WHERE kind = 'speech'").fetchall()
        con.close()
        for d in ({"id": i, "key": k} for i, k in spoken):
            st, wav = app.raw(f"/api/resources/x{by['complaint.txt']}/derivatives/{d['id']}/file")
            check(st == 200 and wav[:4] == b"RIFF", f"the recording plays ({st}, {len(wav)} bytes)")
            f = media / f"said-{d.get('key')}.wav"
            f.write_bytes(wav)
            sources.old(f)
        app.api("POST", "/api/watch/scan", {})
        rows = until("the recordings", lambda: sources.resources(home, str(media)), lambda r: len(r) >= 9, 180) or []
        by = {Path(p).name: rid for rid, p, _, _ in rows}
        for name in ("said-aloud.wav", "said-pocket.wav"):
            check(name in by, f"{name} is in the library")
            if name in by:
                google.run(app, "e2e-hear", by[name])
                _, texts, _ = google.found(home, by[name])
                heard = " ".join(str(t) for _, t in texts).lower()
                check("charged twice" in heard and "payment" in heard, f"{name} is heard back ({heard[:200]})")
                google.run(app, "meaning", by[name])
        found = search(q="a customer wants a refund", kinds="sounds")
        check(names(found, "sounds")[:1] in (["said-aloud.wav"], ["said-pocket.wav"]),
              f"what was said is found by what it means, from the sound alone ({names(found, 'sounds')})")

        # voice chat's own voices
        st, r = app.api("GET", "/api/voice/voices?from=kokoro")
        voices = r if isinstance(r, list) else (r or {}).get("voices", [])
        check(st == 200 and len({v["language"].split("-")[0] for v in voices}) == 12, f"voices in twelve languages ({st}, {len(voices)})")
        snap = os.environ.get("GOOGLE_E2E_SNAPSHOT")
        if snap:
            for name, path in (("steps", "/api/flows/steps"), ("flows", "/api/flows")):
                (Path(snap) / f"{name}.json").write_text(json.dumps(app.api("GET", path)[1]))
    finally:
        app.stop()
    print(f"{len(base.PASSED)} passed, {len(base.FAILS)} failed")
    if base.FAILS:
        print(f"see {app.log}")
        sys.exit(1)
    if os.environ.get("KEEP") != "1":
        shutil.rmtree(base.WORK, ignore_errors=True)


if __name__ == "__main__":
    main()
