"""Google's MediaPipe models (ADR-135, ADR-137) end to end, with the real app: the three ready workflows on pictures,
a video and a sound, the text nodes on a small workflow of their own, and a cut-out under a drawn line.

It needs the models and MediaPipe's own test pictures, which aren't in the repository:
    GOOGLE_MODELS: a folder with the models' files (docs/models.md; else they download, about 900 MB)
    GOOGLE_PICTURES: MediaPipe's test pictures (thumb_up.jpg, pose.jpg, portrait.jpg, cats_and_dogs.jpg) and
                     speech_16000_hz_mono.wav
Run after `cargo build --release` in rust/app:
    TMPDIR=$HOME/scratch/tmp GOOGLE_PICTURES=... python3 -I rust/tools/google_models_e2e.py
Its work is GOOGLE_E2E_WORK, else PARITY_FIXTURES/google-e2e, removed at the end unless KEEP=1."""
import json
import os
import shutil
import sqlite3
import subprocess
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import capture_e2e as base  # noqa: E402
import sources_e2e as sources  # noqa: E402

base.WORK = Path(os.environ.get("GOOGLE_E2E_WORK") or base.FIXTURES / "google-e2e")
check, until = base.check, base.until
TEXT = ("She no went to the market yesterday. The film was wonderful and I loved every minute of it. "
        "We will meets again on Friday to talk about the garden.")
WRITING = {
    "format": 1, "id": "google-writing", "version": 1, "title": "Writing helped", "enabled": True,
    "triggers": ["manual"], "takes": {"op": "kind", "any": ["document"]},
    "nodes": [
        {"id": "read", "step": "doc.text"},
        {"id": "fix", "step": "text.proofread"},
        {"id": "short", "step": "text.summarise"},
        {"id": "tone", "step": "text.sentiment", "params": {"model": "mobilebert"}},
    ],
    "edges": [{"from": "read.text", "to": f"{n}.text"} for n in ("fix", "short", "tone")], "layout": {"nodes": {}},
}


def found(home, rid):
    """Everything kept about a file: facts, texts and made files."""
    con = sqlite3.connect(f"file:{home / 'pytts.db'}?mode=ro", uri=True)
    try:
        facts = [json.loads(d) for (d,) in con.execute("SELECT data FROM resource_facts WHERE resource_id = ?", (rid,)) if d]
        texts = con.execute("SELECT kind, text FROM resource_text WHERE resource_id = ?", (rid,)).fetchall()
        files = con.execute("SELECT kind, key, file FROM derivatives WHERE resource_id = ?", (rid,)).fetchall()
        return facts, texts, files
    finally:
        con.close()


def run(app, flow, rid, seconds=600):
    """Runs a workflow on one file and gives {node: item} once every item has ended."""
    st, r = app.api("POST", f"/api/flows/{flow}/runs", {"scope": {"by": "ids", "ids": [f"x{rid}"]}})
    n = (r or {}).get("run")
    check(st in (200, 201, 202) and n, f"{flow} started on x{rid} ({st}{'' if n else ' ' + str(r)[:200]})")
    if not n:
        return {}

    def items():
        st, its = app.api("GET", f"/api/flows/runs/{n}/items?limit=100")
        return {i["node"]: i for i in (its or {}).get("items", [])} if st == 200 else {}

    ended = ("done", "cached", "failed", "skipped", "blocked", "cancelled")
    got = until(f"{flow} on x{rid} ended", items, lambda i: i and all(v["state"] in ended for v in i.values()), seconds)
    for node, i in sorted((got or {}).items()):
        check(i["state"] in ("done", "cached"), f"{flow}: {node} is {i['state']} {str(i.get('error') or '')[:300]}")
    return got or {}


def main():
    pictures = Path(os.environ.get("GOOGLE_PICTURES") or "")
    if not (pictures / "thumb_up.jpg").is_file():
        raise SystemExit("GOOGLE_PICTURES: the folder with MediaPipe's test pictures")
    if base.WORK.exists():
        shutil.rmtree(base.WORK)
    base.WORK.mkdir(parents=True)
    home, env = base.make_home()
    env["FUSION_MODEL_DOWNLOAD"] = "1"
    models = os.environ.get("GOOGLE_MODELS")
    if models:
        (home / "models").mkdir(exist_ok=True)
        for f in Path(models).iterdir():
            if f.suffix in (".task", ".tflite", ".litertlm") and not (home / "models" / f.name).exists():
                (home / "models" / f.name).symlink_to(f)
    media = base.WORK / "in"
    media.mkdir()
    for name in ("thumb_up.jpg", "pose.jpg", "portrait.jpg", "cats_and_dogs.jpg", "speech_16000_hz_mono.wav"):
        shutil.copy(pictures / name, media / name)
    # a camera moving slowly over the cats and dogs
    subprocess.run(["ffmpeg", "-v", "error", "-y", "-loop", "1", "-i", str(media / "cats_and_dogs.jpg"), "-t", "4", "-vf",
                    "scale=720:-2,crop=560:360:'20*t':0,format=yuv420p", "-r", "10", "-c:v", "libx264", str(media / "walk.mp4")],
                   check=True)
    (media / "note.txt").write_text(TEXT)
    for f in media.iterdir():
        sources.old(f)
    app = base.App(env, home)
    app.start()
    try:
        # (nothing runs by itself here: only what is checked)
        st, flows = app.api("GET", "/api/flows")
        for f in (flows or {}).get("flows", []):
            if "resource.added" in f.get("triggers", []) and f.get("enabled"):
                app.api("PATCH", f"/api/flows/{f['id']}", {"enabled": False})
        st, r = app.api("POST", "/api/watch", {"path": str(media),
                                              "options": {"kinds": ["image", "video", "audio", "document"]}})
        check(st == 200, f"a folder that takes all of them ({st} {str(r)[:200]})")
        rows = until("the files", lambda: sources.resources(home, str(media)), lambda r: len(r) >= 7, 180) or []
        by = {Path(p).name: rid for rid, p, _, _ in rows}
        print("  ", by)

        got = run(app, "picture-detail", by["thumb_up.jpg"])
        said = json.dumps([i.get("outputs") or i.get("output") or {} for i in got.values()]) + json.dumps(found(home, by["thumb_up.jpg"]))
        check("thumb" in said.lower(), "a thumb up is named")
        got = run(app, "picture-detail", by["pose.jpg"])
        facts, texts, files = found(home, by["pose.jpg"])
        check(any("cut" in f"{k} {key}" or "background" in f"{k} {key}" for k, key, _ in files),
              f"the picture with its background cleared is kept ({files})")
        run(app, "picture-detail", by["portrait.jpg"])
        run(app, "video-follow", by["walk.mp4"])
        print("   video:", str(found(home, by["walk.mp4"])[0])[:600])
        run(app, "sound-classes", by["speech_16000_hz_mono.wav"])
        said = json.dumps(found(home, by["speech_16000_hz_mono.wav"]))
        check("speech" in said.lower(), f"speech is heard as speech ({said[:300]})")
        st, r = app.api("PUT", f"/api/flows/{WRITING['id']}", WRITING)
        if st not in (200, 201):
            st, r = app.api("POST", "/api/flows", WRITING)
        check(st in (200, 201), f"a workflow with the text nodes is kept ({st} {str(r)[:300]})")
        run(app, WRITING["id"], by["note.txt"])
        facts, texts, _ = found(home, by["note.txt"])
        print("   note:", str(texts)[:1200], str(facts)[:600])
        said = json.dumps(texts)
        check("did not go" in said or "didn't go" in said or "She went" in said or "will meet again" in said,
              "the mistakes are put right")
        check("mobilebert" in json.dumps(facts) or "positive" in json.dumps(facts), "the text's tone is kept")

        st, r = app.api("POST", "/api/pictures/cutout", {"resource": f"x{by['cats_and_dogs.jpg']}",
                                                         "strokes": [{"on": True, "places": [[0.5, 0.6], [0.52, 0.65]]}]})
        c = (r or {}).get("cutout") if isinstance(r, dict) else None
        check(st == 200 and c and c.get("mask") and c.get("area", 0) > 0.005,
              f"what a drawn line is on is cut out ({st} {str({k: v for k, v in (c or {}).items() if k != 'mask'})[:300] if c else str(r)[:300]})")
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
