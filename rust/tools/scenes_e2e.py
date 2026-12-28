"""Scene search and the shot workflows end to end (ADR-089), with the real app and the real models (CLIP, Florence-2;
they download once, on first use, into the copy's home; point SCENES_E2E_MODELS at a folder that has them). Invented
video only, made with ffmpeg: three shots, a colourful fractal, a moving test pattern, a page of printed text.

- a folder that takes videos: the `video-scenes` workflow runs by itself on the new video (nobody starts it): shot
  cuts, a frame a second, the middle of each shot, each shot's vector in the scene index;
- scene search by words (GET /api/scenes/search?q=) finds the fractal shot for words about a fractal, the text shot
  for words about a printed page; each hit has its frame, start and end;
- scene search by a picture (POST /api/scenes/search {image}) finds the test-pattern shot for a still of it, and
  "like this frame" (resource + key) finds the same shot first;
- the training-set workflow (`video-dataset`, by hand) scores, filters, clips, describes (Florence-2) and exports:
  the export folder has videos/, videos.txt, prompts.txt and metadata.jsonl, one line a clip.

Run after `cargo build --release` in rust/app:
    TMPDIR=$HOME/scratch/tmp python3 -I rust/tools/scenes_e2e.py
Its work is SCENES_E2E_WORK, else PARITY_FIXTURES/scenes-e2e, removed at the end unless KEEP=1."""
import base64
import os
import shutil
import subprocess
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import capture_e2e as base  # noqa: E402  (the app, http and fixture helpers)
import sources_e2e as sources  # noqa: E402  (resources(), old())

base.WORK = Path(os.environ.get("SCENES_E2E_WORK") or base.FIXTURES / "scenes-e2e")
check, until = base.check, base.until
FONT = ("/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf" if sys.platform != "darwin" else
        "/System/Library/Fonts/Supplemental/Arial Bold.ttf")
SCENE_STEPS = ["cuts", "frames", "pick", "embed"]
DATASET_STEPS = ["cuts", "frames", "pick", "looks", "watermark", "motion", "keep", "clips", "describe", "export"]


def three_shots(out):
    page = (f"drawtext=fontfile={FONT}:text='INVOICE 2026':fontsize=64:fontcolor=black:x=40:y=160,"
            f"drawtext=fontfile={FONT}:text='Total 450 dollars':fontsize=48:fontcolor=black:x=40:y=280")
    subprocess.run(["ffmpeg", "-v", "error", "-y",
                    "-f", "lavfi", "-i", "mandelbrot=size=640x360:rate=10",
                    "-f", "lavfi", "-i", "testsrc2=size=640x360:rate=10",
                    "-f", "lavfi", "-i", "color=c=white:size=640x360:rate=10",
                    "-filter_complex",
                    "[0:v]trim=duration=5,setpts=PTS-STARTPTS[a];[1:v]trim=duration=5,setpts=PTS-STARTPTS[b];"
                    f"[2:v]trim=duration=5,setpts=PTS-STARTPTS,{page}[c];[a][b][c]concat=n=3:v=1:a=0,format=yuv420p[v]",
                    "-map", "[v]", "-c:v", "libx264", str(out)], check=True)


def still_of_pattern(out):
    subprocess.run(["ffmpeg", "-v", "error", "-y", "-f", "lavfi", "-i", "testsrc2=size=640x360:rate=10",
                    "-ss", "2", "-frames:v", "1", str(out)], check=True)


def items_of(app, rid, flow):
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


def finished(steps):
    return lambda states: all(states.get(n) in ("done", "failed", "skipped") for n in steps)


def shots_of(found):
    return [(s.get("shot"), s.get("start"), s.get("end")) for s in (found or {}).get("scenes", [])]


def main():
    if not base.RUST.is_file():
        raise SystemExit(f"build the app first: {base.RUST}")
    if base.WORK.exists():
        shutil.rmtree(base.WORK)
    base.WORK.mkdir(parents=True)
    home, env = base.make_home()
    env["FUSION_MODEL_DOWNLOAD"] = "1"
    models = os.environ.get("SCENES_E2E_MODELS")
    if models and Path(models).is_dir():
        shutil.copytree(models, home / "models", dirs_exist_ok=True)
    films = base.WORK / "films"
    films.mkdir()
    three_shots(films / "three.mp4")
    sources.old(films / "three.mp4")
    still = base.WORK / "pattern.png"
    still_of_pattern(still)
    app = base.App(env, home)
    app.start()
    try:
        st, flows = app.api("GET", "/api/flows")
        by_id = {f["id"]: f for f in (flows or {}).get("flows", [])}
        sf = by_id.get("video-scenes", {})
        check(sf.get("builtin") and "media.added" in sf.get("triggers", []) and not sf.get("problems"),
              f"the scene workflow is built in, starts by itself, and has no problems ({sf})")
        for fid in ("video-by-frames", "video-by-shots", "video-dataset"):
            f = by_id.get(fid, {})
            check(f.get("builtin") and f.get("triggers") == ["manual"] and not f.get("problems"),
                  f"{fid} is built in, by hand, with no problems ({f.get('problems')})")
        st, empty = app.api("GET", "/api/scenes/search")
        check(st == 200 and empty.get("indexed") == {"videos": 0, "shots": 0}, f"nothing indexed yet ({empty})")

        st, _ = app.api("POST", "/api/watch", {"path": str(films), "options": {"kinds": ["video"]}})
        check(st == 200, f"a folder that takes videos ({st})")
        app.api("POST", "/api/watch/scan", {})
        rows = until("the video", lambda: sources.resources(home, str(films)), lambda r: len(r) >= 1, 180)
        video = rows[0][0] if rows else None
        check(video is not None, f"the video is catalogued ({rows})")
        states = until("the video's scenes indexed", lambda: items_of(app, video, "video-scenes"),
                       finished(SCENE_STEPS), 1500, 3)
        check(all(states.get(n) == "done" for n in SCENE_STEPS), f"every scene step ran by itself ({states})")

        for words in ("a colorful fractal", "a test pattern", "a fractal"):
            st, found = app.api("GET", "/api/scenes/search?q=" + words.replace(" ", "+") + "&limit=5")
            print(f"     {words}: {[(s.get('shot'), s.get('similarity')) for s in (found or {}).get('scenes', [])]}")
        st, found = app.api("GET", "/api/scenes/search?q=the+mandelbrot+set+fractal&limit=5")
        check(st == 200 and found.get("indexed") == {"videos": 1, "shots": 3}, f"three shots indexed ({found})")
        top = (found or {}).get("scenes", [{}])[0]
        check(top.get("shot") == 1 and top.get("resource") == f"x{video}" and top.get("image"),
              f"words about a fractal find the first shot, with its frame ({shots_of(found)})")
        if top.get("image"):
            st, body = app.raw(top["image"])
            check(st == 200 and len(body) > 1000, f"the shot's frame is served ({st}, {len(body)} bytes)")
        st, found = app.api("GET", "/api/scenes/search?q=a+page+of+printed+text&limit=5")
        top = (found or {}).get("scenes", [{}])[0]
        check(top.get("shot") == 3 and 9 < (top.get("start") or 0) < 11,
              f"words about a printed page find the third shot at 10 s ({shots_of(found)})")

        data = "data:image/png;base64," + base64.b64encode(still.read_bytes()).decode()
        st, found = app.api("POST", "/api/scenes/search", {"image": data})
        top = (found or {}).get("scenes", [{}])[0]
        check(st == 200 and top.get("shot") == 2, f"a still of the test pattern finds the second shot ({shots_of(found)})")
        key = top.get("key")
        st, found = app.api("GET", f"/api/scenes/search?resource=x{video}&key={key}&limit=3")
        check(st == 200 and (found or {}).get("scenes", [{}])[0].get("shot") == 2,
              f"shots like that frame: the same shot first ({shots_of(found)})")

        st, run = app.api("POST", "/api/flows/video-dataset/runs", {"scope": {"by": "ids", "ids": [video]}})
        check(st == 200 and run.get("run"), f"the training-set workflow starts ({st}: {str(run)[:200]})")
        states = until("the training set", lambda: items_of(app, video, "video-dataset"),
                       finished(DATASET_STEPS), 1800, 3)
        check(all(states.get(n) == "done" for n in DATASET_STEPS), f"every training-set step ran ({states})")
        out = home / "exports" / str(video) / "video-dataset"
        videos = (out / "videos.txt").read_text().splitlines() if (out / "videos.txt").is_file() else []
        prompts = (out / "prompts.txt").read_text().splitlines() if (out / "prompts.txt").is_file() else []
        check(len(videos) >= 1 and len(videos) == len(prompts) and all(p.strip() for p in prompts),
              f"the export: a clip and a caption a line ({videos}, {prompts})")
        check(all((out / v).is_file() and (out / v).stat().st_size > 1000 for v in videos), "and its clips are there")
        check((out / "metadata.jsonl").is_file() and (out / "metadata.csv").is_file(), "and Hugging Face's metadata")
        st, found = app.api("GET", "/api/scenes/search?q=the+mandelbrot+set+fractal&limit=5")
        print("captions:", [s.get("caption") for s in (found or {}).get("scenes", [])])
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
