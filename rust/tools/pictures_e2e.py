"""The built-in `pictures` workflow end to end, with the real app and the real models (they download once, on first
use, into the copy's home; keep them with KEEP=1, or point PICTURES_E2E_MODELS at a folder that has them). Invented
pictures only, made with ffmpeg:

- a folder that takes pictures: each new picture runs through the workflow by itself (nobody starts it): EXIF,
  sidecar, frames, colours, codes, hash, CLIP, objects, a caption, sensitive content and the text on it (OCR);
- what it found is kept: a picture vector, a caption, the text read, words to search by;
- picture search (GET /api/pictures/search) finds the page of text for words about text, and the test card for words
  about colour bars; with boxes=1 (Show where) the closest are looked in with OWLv2 and carry `found`;
- the text read off a picture is indexed by meaning (pictures v2: `text.embed` after OCR);
- a folder with the workflow switched off: its picture is catalogued and left alone, until "Look at my pictures"
  (POST /api/flows/pictures/runs, scope all, in the background) goes over the pictures already there;
- a video (a fractal, then a page of text): `video-frames` (v5) runs every step by itself (OCR, CLIP, hash, scenes,
  objects, captions, faces, face restore, upscaling its small keyframes), picture search finds the video at the
  fractal's keyframe, with its time and the keyframe's picture, and the video has two scenes and a caption per keyframe;
- lookalikes and duplicates (ADR-078): a smaller copy of the test card is its near-copy, Find duplicates groups the
  two copies of the test card's file and the pictures that look alike, and "Not duplicates" takes a group out; a look
  runs as a job and the last look is answered at once (cached=1).

Run after `cargo build --release` in rust/app:
    TMPDIR=$HOME/scratch/tmp python3 -I rust/tools/pictures_e2e.py
Its work is PICTURES_E2E_WORK, else PARITY_FIXTURES/pictures-e2e, removed at the end unless KEEP=1."""
import os
import shutil
import sqlite3
import subprocess
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import capture_e2e as base  # noqa: E402  (the app, http and fixture helpers)
import sources_e2e as sources  # noqa: E402  (resources(), old())

base.WORK = Path(os.environ.get("PICTURES_E2E_WORK") or base.FIXTURES / "pictures-e2e")
check, until = base.check, base.until
FONT = ("/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf" if sys.platform != "darwin" else
        "/System/Library/Fonts/Supplemental/Arial Bold.ttf")
STEPS = ["meta", "place", "sidecar", "decode", "colors", "codes", "phash", "embed", "objects", "caption", "moderate",
         "ocr", "meaning"]


def text_page(out):
    # a white page with two lines of large black text
    draw = (f"drawtext=fontfile={FONT}:text='INVOICE 2026':fontsize=72:fontcolor=black:x=60:y=120,"
            f"drawtext=fontfile={FONT}:text='Total 450 dollars':fontsize=56:fontcolor=black:x=60:y=260")
    subprocess.run(["ffmpeg", "-v", "error", "-y", "-f", "lavfi", "-i", "color=c=white:size=800x480", "-vf", draw,
                    "-frames:v", "1", str(out)], check=True)


def test_card(out):
    subprocess.run(["ffmpeg", "-v", "error", "-y", "-f", "lavfi", "-i", "smptehdbars=size=640x360", "-frames:v", "1",
                    str(out)], check=True)


def fractal_then_text(out):
    draw = f"drawtext=fontfile={FONT}:text='MEETING AGENDA':fontsize=48:fontcolor=black:x=40:y=200"
    subprocess.run(["ffmpeg", "-v", "error", "-y", "-f", "lavfi", "-i", "mandelbrot=size=640x480:rate=5", "-f", "lavfi",
                    "-i", "color=c=white:size=640x480:rate=5", "-filter_complex",
                    f"[0:v]trim=duration=4,setpts=PTS-STARTPTS[a];[1:v]trim=duration=4,setpts=PTS-STARTPTS,{draw}[b];"
                    "[a][b]concat=n=2:v=1:a=0,format=yuv420p[v]", "-map", "[v]", "-c:v", "libx264", str(out)],
                   check=True)


VIDEO_STEPS = ["keyframes", "ocr", "meaning", "embed", "phash", "scenes", "objects", "caption", "faces", "restore",
               "upscale"]


def smaller_copy(src, out):
    subprocess.run(["ffmpeg", "-v", "error", "-y", "-i", str(src), "-vf", "scale=320:-2", "-q:v", "5", str(out)],
                   check=True)


def items_of(app, rid, flow="pictures"):
    """Every item of the workflow for this resource, {node: state}, over every run."""
    st, runs = app.api("GET", "/api/flows/runs?limit=100")
    found = {}
    for r in (runs or {}).get("runs", []) if st == 200 else []:
        if r.get("flow") != flow:
            continue
        st, its = app.api("GET", f"/api/flows/runs/{r['id']}/items?resource=x{rid}&limit=500")
        for i in (its or {}).get("items", []) if st == 200 else []:
            if found.get(i["node"]) != "done":
                found[i["node"]] = i["state"]
    return found


def triggers_for(app, rid):
    st, runs = app.api("GET", "/api/flows/runs?limit=100")
    out = set()
    for r in (runs or {}).get("runs", []) if st == 200 else []:
        if r.get("flow") == "pictures":
            st, its = app.api("GET", f"/api/flows/runs/{r['id']}/items?resource=x{rid}&limit=5")
            if st == 200 and (its or {}).get("items"):
                out.add(r.get("trigger"))
    return out


def all_done(states):
    return all(states.get(n) == "done" for n in STEPS)


def finished(states):
    return all(states.get(n) in ("done", "failed", "skipped") for n in STEPS)


def main():
    if not base.RUST.is_file():
        raise SystemExit(f"build the app first: {base.RUST}")
    if base.WORK.exists():
        shutil.rmtree(base.WORK)
    base.WORK.mkdir(parents=True)
    home, env = base.make_home()
    env["FUSION_MODEL_DOWNLOAD"] = "1"
    models = os.environ.get("PICTURES_E2E_MODELS")
    if models and Path(models).is_dir():
        shutil.copytree(models, home / "models", dirs_exist_ok=True)
    shots, quiet, films = base.WORK / "shots", base.WORK / "quiet", base.WORK / "films"
    for d in (shots, quiet, films):
        d.mkdir()
    fractal_then_text(films / "talk.mp4")
    text_page(shots / "invoice.png")
    test_card(shots / "bars.png")
    test_card(quiet / "later.png")
    smaller_copy(shots / "bars.png", shots / "bars-small.jpg")
    for d in (shots, quiet, films):
        for f in d.iterdir():
            sources.old(f)
    app = base.App(env, home)
    app.start()
    try:
        st, flows = app.api("GET", "/api/flows")
        pf = {f["id"]: f for f in (flows or {}).get("flows", [])}.get("pictures", {})
        check(pf.get("builtin") and "resource.added" in pf.get("triggers", []) and not pf.get("problems"),
              f"the pictures workflow is built in, starts by itself, and has no problems ({pf})")
        # the built-in, free embedding model, so text.embed embeds (a paid provider is skipped unless asked)
        st, _ = app.api("POST", "/api/settings", {"embed_provider": "fastembed"})
        check(st == 200, f"search by meaning uses the built-in model ({st})")
        st, _ = app.api("POST", "/api/watch", {"path": str(shots), "options": {"kinds": ["image"]}})
        check(st == 200, f"a folder that takes pictures ({st})")
        st, _ = app.api("POST", "/api/watch", {"path": str(quiet), "options": {"kinds": ["image"],
                                                                             "flows": {"pictures": False}}})
        check(st == 200, f"a folder that takes pictures, with the workflow off ({st})")
        app.api("POST", "/api/watch/scan", {})

        rows = until("the pictures", lambda: sources.resources(home, str(shots)), lambda r: len(r) >= 3, 120)
        names = {Path(r[1]).name: r[0] for r in rows}
        invoice, bars = names.get("invoice.png"), names.get("bars.png")
        check(invoice and bars, f"both pictures are catalogued ({rows})")
        # first use downloads the models (CLIP, YOLOX, BLIP, the nudity model, ocrs): give it time
        for rid, name in ((invoice, "invoice.png"), (bars, "bars.png")):
            states = until(f"{name} looked at", lambda: items_of(app, rid), finished, 1500, 2)
            check(all_done(states), f"{name}: every step ran by itself ({states})")
            check(triggers_for(app, rid) == {"resource.added"}, f"{name}: started by its arrival, nobody asked")

        st, r = app.api("GET", f"/api/resources/x{invoice}")
        derived = set(((r or {}).get("derivatives") or {}).keys()) if st == 200 else set()
        check({"tags", "caption", "ocr"} <= derived, f"what it found is kept: tags, a caption, the text ({sorted(derived)})")
        st, words = app.api("GET", "/api/resources/results?q=" + "INVOICE".replace(" ", "+") + f"&of=x{invoice}")
        check(st == 200 and "INVOICE" in str(words).upper(), f"the text on it is searchable ({str(words)[:300]})")
        # pictures v2: the text read off it is in the meaning index (text_chunks in the copy's vectors.db)
        def meaning_rows():
            got = []
            for db in home.rglob("vectors.db"):
                con = sqlite3.connect(f"file:{db}?mode=ro", uri=True)
                try:
                    got += con.execute("SELECT kinds, text FROM text_chunks WHERE resource_id = ?", (invoice,)).fetchall()
                except sqlite3.Error:
                    pass
                finally:
                    con.close()
            return got
        rows = until("the photo's text by meaning", meaning_rows, lambda r: bool(r), 600, 3)
        check(any("ocr" in (k or "") and "INVOICE" in (t or "").upper() for k, t in rows),
              f"the text read off the photo is indexed by meaning ({str(rows)[:300]})")

        st, found = app.api("GET", "/api/pictures/search?q=a+page+of+printed+text&limit=5")
        top = [p["resource"] for p in (found or {}).get("pictures", [])] if st == 200 else []
        check(top[:1] == [f"x{invoice}"], f"words about text find the page first ({found})")
        st, found = app.api("GET", "/api/pictures/search?q=colorful+vertical+stripes+test+pattern&limit=5")
        top = [p["resource"] for p in (found or {}).get("pictures", [])] if st == 200 else []
        small = names.get("bars-small.jpg")
        check(top[:1] in ([f"x{bars}"], [f"x{small}"]), f"words about colour bars find the test card first ({found})")
        # Show where: OWLv2 (first use downloads it) looks for the words in the closest pictures; nothing is kept
        def where():
            try:  # the first call may outlast the 60 s request timeout while OWLv2 downloads; the next finds it there
                return app.api("GET", "/api/pictures/search?q=a+page+of+printed+text&limit=5&boxes=1&boxes_top=2")
            except OSError:
                return 0, None
        st, found = until("Show where", where, lambda r: r[0] == 200, 900, 5)
        hits = (found or {}).get("pictures", []) if st == 200 else []
        check(st == 200 and not (found or {}).get("boxes_error") and len(hits) >= 2
              and all(isinstance(h.get("found"), list) for h in hits[:2]) and "found" not in (hits[2:3] or [{}])[0],
              f"Show where looks in the closest pictures, and only those ({str(found)[:400]})")
        boxes = [f["box"] for h in hits[:2] for f in h.get("found", [])]
        print(f"     (Show where on the page of text: {hits[:1] and hits[0].get('found')})")
        check(all(len(b) == 4 and all(0 <= v <= 1 for v in b) for b in boxes), f"boxes are fractions ({boxes})")

        rows = until("the quiet folder's picture", lambda: sources.resources(home, str(quiet)), lambda r: len(r) >= 1, 120)
        later = rows[0][0] if rows else None
        check(later is not None, f"its picture is catalogued ({rows})")
        time.sleep(20)  # longer than the other folder's cheap steps took
        check(items_of(app, later) == {}, "the workflow is kept off that folder's picture")
        st, run = app.api("POST", "/api/flows/pictures/runs", {"scope": {"by": "all"}, "backfill": True})
        check(st == 200 and run.get("run"), f"Look at my pictures starts a run ({st}: {str(run)[:200]})")
        states = until("the older picture looked at", lambda: items_of(app, later), finished, 600, 2)
        check(all_done(states), f"the picture that was already there is looked at now ({states})")

        st, _ = app.api("POST", "/api/watch", {"path": str(films), "options": {"kinds": ["video"]}})
        check(st == 200, f"a folder that takes videos ({st})")
        app.api("POST", "/api/watch/scan", {})
        rows = until("the video", lambda: sources.resources(home, str(films)), lambda r: len(r) >= 1, 180)
        video = rows[0][0] if rows else None
        check(video is not None, f"the video is catalogued ({rows})")

        def video_hit():
            st, found = app.api("GET", "/api/pictures/search?q=a+colorful+fractal&limit=10")
            return next((p for p in (found or {}).get("pictures", []) if p.get("resource") == f"x{video}"), None) \
                if st == 200 else None
        hit = until("the video's keyframes read by CLIP", video_hit, lambda h: h is not None, 900, 3)
        check(bool(hit) and hit.get("kind") == "video" and hit.get("t") is not None and hit.get("t") < 4
              and hit.get("image"), f"words find the video at the fractal's keyframe ({hit})")
        if hit and hit.get("image"):
            st, body = app.raw(hit["image"])
            check(st == 200 and len(body) > 1000, f"the keyframe's picture is served ({st}, {len(body)} bytes)")
        st, found = app.api("GET", "/api/pictures/search?q=a+colorful+fractal&limit=10")
        top = [p["resource"] for p in (found or {}).get("pictures", [])] if st == 200 else []
        check(top[:1] == [f"x{video}"], f"and it comes first among pictures and videos ({found})")

        # v5: every step ran on the video by itself
        vstates = until("the video looked at", lambda: items_of(app, video, "video-frames"),
                        lambda st: all(st.get(n) in ("done", "failed", "skipped") for n in VIDEO_STEPS), 1500, 3)
        check(all(vstates.get(n) == "done" for n in VIDEO_STEPS), f"the video: every step ran by itself ({vstates})")
        st, r = app.api("GET", f"/api/resources/x{video}")
        derived = ((r or {}).get("derivatives") or {}) if st == 200 else {}
        check(derived.get("scene", 0) >= 2, f"the fractal and the page are two scenes ({derived})")
        check(derived.get("caption", 0) >= 2 and derived.get("upscaled", 0) >= 1,
              f"a caption per keyframe, and its small keyframes upscaled ({derived})")

        # lookalikes and duplicates
        states = until("the small copy looked at", lambda: items_of(app, small), finished, 600, 2)
        st, like = app.api("GET", f"/api/pictures/similar?resource=x{bars}&by=copies")
        refs = [p["resource"] for p in (like or {}).get("pictures", [])] if st == 200 else []
        check(f"x{small}" in refs, f"the smaller copy is a near-copy of the test card ({like})")
        st, like = app.api("GET", f"/api/pictures/similar?resource=x{bars}&sort=name")
        check(st == 200 and (like or {}).get("pictures"), f"pictures like it, sorted by name ({str(like)[:300]})")
        st, near = app.api("GET", f"/api/pictures/nearby?resource=x{video}&key={hit.get('key') if hit else ''}")
        check(st == 200 and len((near or {}).get("frames", [])) >= 1, f"the frames around a moment ({str(near)[:300]})")
        st, dups = app.api("GET", "/api/library/duplicates")
        groups = (dups or {}).get("groups", []) if st == 200 else []
        same = [g for g in groups if g["how"] == "same file"
                and {i["resource"] for i in g["items"]} >= {f"x{bars}", f"x{later}"}]
        check(len(same) == 1, f"Find duplicates: the test card's two files are the same file ({groups})")
        alike = [g for g in groups if g["how"] == "looks alike"
                 and f"x{small}" in {i["resource"] for i in g["items"]}]
        check(len(alike) == 1, f"and its smaller copy looks alike ({groups})")
        if alike:
            st, _ = app.api("POST", "/api/library/duplicates/distinct",
                            {"items": [i["resource"] for i in alike[0]["items"]]})
            st2, dups = app.api("GET", "/api/library/duplicates")
            left = [g for g in (dups or {}).get("groups", []) if g["how"] == "looks alike"
                    and f"x{small}" in {i["resource"] for i in g["items"]}]
            check(st == 200 and st2 == 200 and not left, f"Not duplicates takes the group out ({dups})")

        # a look as a job, kept, and the page's cached answer
        st, started = app.api("POST", "/api/library/duplicates/look", {"kind": "image"})
        job = (started or {}).get("job") if st == 202 else None
        check(bool(job), f"Find duplicates starts a job ({st} {started})")
        if job:
            ended = until("the look done", lambda: app.api("GET", f"/api/jobs/{job}")[1] or {},
                          lambda j: j.get("status") in ("done", "failed", "cancelled"), 120, 1)
            check(ended.get("status") == "done" and "groups" in (ended.get("result") or {}),
                  f"the look finished with groups ({str(ended)[:300]})")
            st, last = app.api("GET", "/api/library/duplicates?kind=image&cached=1")
            check(st == 200 and (last or {}).get("at") and not (last or {}).get("never"),
                  f"the last look answers at once ({str(last)[:300]})")

        st, info = app.api("GET", f"/api/flows/runs/{run.get('run')}")
        counts = (info or {}).get("run", info or {}).get("counts", {}) if st == 200 else {}
        embed = counts.get("embed", {})
        check(embed.get("done", 0) >= 1, f"the run over everything did the new work, the rest from memory ({counts})")
    finally:
        app.stop()
    print(f"\n{len(base.PASSED)} passed, {len(base.FAILS)} failed")
    if base.FAILS:
        print(f"see {app.log}")
        sys.exit(1)
    if os.environ.get("KEEP") != "1":
        shutil.rmtree(base.WORK, ignore_errors=True)


if __name__ == "__main__":
    main()
