"""Per-source kinds and flows end to end (ADR-060). With the real app (rust/app/target/release/fusion) on a copy of the
fixture's home, no speech model set up (as on a fresh install), and files made with ffmpeg (invented content only):

- a folder with no rules: its video is catalogued without a transcript (no speech model: the watcher no longer stops
  before any file) and video-frames keeps its keyframes; a picture beside it isn't taken (as before);
- a folder that takes only pictures: the picture is catalogued as an image, the video is left alone, and "Try a path"
  says why (`kind`);
- a folder that takes only video with video-frames off: the video is catalogued but gets no keyframes, until the flow
  is run on it by hand;
- the options are checked as they're saved (an unknown kind is refused), and `fusion sources` lists and changes them.

Run after `cargo build --release` in rust/app:
    TMPDIR=$HOME/scratch/tmp python3 -I rust/tools/sources_e2e.py
Its work is SOURCES_E2E_WORK, else PARITY_FIXTURES/sources-e2e, removed at the end unless KEEP=1."""
import os
import shutil
import sqlite3
import subprocess
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import capture_e2e as base  # noqa: E402  (the app, http and fixture helpers)

base.WORK = Path(os.environ.get("SOURCES_E2E_WORK") or base.FIXTURES / "sources-e2e")
check, until = base.check, base.until


def make_video(out):
    subprocess.run(["ffmpeg", "-v", "error", "-y", "-f", "lavfi", "-i", "testsrc2=size=320x240:rate=2:duration=4",
                    "-c:v", "libx264", "-pix_fmt", "yuv420p", str(out)], check=True)


def make_picture(out):
    subprocess.run(["ffmpeg", "-v", "error", "-y", "-f", "lavfi", "-i", "testsrc2=size=320x240", "-frames:v", "1",
                    str(out)], check=True)


def old(p):
    # settled already: written long enough ago that the watcher takes it at its first look
    t = time.time() - 3600
    os.utime(p, (t, t))


def resources(home, folder):
    con = sqlite3.connect(f"file:{home / 'pytts.db'}?mode=ro", uri=True)
    try:
        return con.execute(
            "SELECT r.id, COALESCE(r.path, m.path), r.kind, r.watch_path FROM resources r LEFT JOIN media m "
            "ON m.id = r.media_id WHERE COALESCE(r.path, m.path) LIKE ? ORDER BY r.id", (f"{folder}/%",)).fetchall()
    except sqlite3.OperationalError:
        return []
    finally:
        con.close()


def ran_by_itself(home, flow, rid):
    """How many steps of a flow's automatic runs took this resource."""
    c = sqlite3.connect(f"file:{home / 'flows.db'}?mode=ro", uri=True)
    try:
        return c.execute("SELECT COUNT(*) FROM items i JOIN runs r ON r.id = i.run_id WHERE r.flow = ? AND "
                         "r.trigger != 'manual' AND i.resource_id = ?", (flow, rid)).fetchone()[0]
    finally:
        c.close()


def frames_of(app, rid):
    st, v = app.api("GET", f"/api/resources/x{rid}/frames")
    return v.get("frames", []) if st == 200 and isinstance(v, dict) else []


def main():
    if not base.RUST.is_file():
        raise SystemExit(f"build the app first: {base.RUST}")
    if base.WORK.exists():
        shutil.rmtree(base.WORK)
    base.WORK.mkdir(parents=True)
    home, env = base.make_home()
    plain, pictures, quiet = (base.WORK / n for n in ("plain", "pictures", "quiet"))
    for d in (plain, pictures, quiet):
        d.mkdir()
        make_video(d / "screen.mp4")
        make_picture(d / "whiteboard.png")
        for f in d.iterdir():
            old(f)
    app = base.App(env, home)
    app.start()
    try:
        st, _ = app.api("POST", "/api/watch", {"path": str(plain)})
        check(st == 200, f"a folder with no rules is watched ({st})")
        st, _ = app.api("POST", "/api/watch", {"path": str(pictures), "options": {"kinds": ["image"]}})
        check(st == 200, f"a folder that takes only pictures ({st})")
        st, _ = app.api("POST", "/api/watch", {"path": str(quiet), "options": {"kinds": "video",
                                                                             "flows": {"video-frames": "off"}}})
        check(st == 200, f"a folder that takes only video, with video-frames off ({st})")
        st, bad = app.api("POST", "/api/watch", {"path": str(base.WORK), "options": {"kinds": ["films"]}})
        check(st >= 400 and "films" in str(bad), f"an unknown kind is refused ({st}: {str(bad)[:120]})")
        st, w = app.api("GET", "/api/watch")
        folders = {f["path"]: f for f in (w or {}).get("folders", [])} if st == 200 else {}
        q = folders.get(str(quiet), {}).get("options", {})
        check(q.get("kinds") == ["video"] and q.get("flows") == {"video-frames": False},
              f"options are kept as checked ({q})")
        app.api("POST", "/api/watch/scan", {})

        rows = until("the plain folder's video", lambda: resources(home, str(plain)), lambda r: len(r) >= 1, 120)
        names = {Path(r[1]).name: r for r in rows}
        v = names.get("screen.mp4")
        check(v is not None and v[2] == "video" and v[3] == str(plain),
              f"no speech model: the video is catalogued anyway, with its folder ({v})")
        check("whiteboard.png" not in names, "a folder with no rules leaves pictures alone, as before")
        if v:
            fr = until("its keyframes", lambda: frames_of(app, v[0]), lambda f: len(f) >= 1, 180)
            check(len(fr) >= 1, f"video-frames ran on it ({len(fr)})")

        rows = until("the picture", lambda: resources(home, str(pictures)), lambda r: len(r) >= 1, 120)
        names = {Path(r[1]).name: r for r in rows}
        check(names.get("whiteboard.png", (0, 0, ""))[2] == "image", f"the picture is catalogued as an image ({rows})")
        check("screen.mp4" not in names, "the pictures folder leaves its video alone")
        st, why = app.api("POST", "/api/watch/filters/test", {"path": str(pictures / "screen.mp4")})
        check(st == 200 and why.get("reason") == "kind" and "image" in why.get("why", ""),
              f"Try a path says why ({why})")

        rows = until("the quiet folder's video", lambda: resources(home, str(quiet)), lambda r: len(r) >= 1, 120)
        names = {Path(r[1]).name: r for r in rows}
        qv = names.get("screen.mp4")
        check(qv is not None and "whiteboard.png" not in names, f"only its video is catalogued ({rows})")
        if qv:
            time.sleep(15)  # what video-frames would have done by now for the other folder
            # (video-scenes, another flow, keeps frames of its own)
            check(ran_by_itself(home, "video-frames", qv[0]) == 0, "video-frames is kept off its files")
            st, run = app.api("POST", "/api/flows/video-frames/runs", {"scope": {"by": "ids", "ids": [f"x{qv[0]}"]}})
            check(st == 200, f"run by hand on it ({st}: {str(run)[:160]})")
            fr = until("its keyframes, by hand", lambda: frames_of(app, qv[0]), lambda f: len(f) >= 1, 180)
            check(len(fr) >= 1, f"a run by hand isn't held back by the folder ({len(fr)})")

        out = subprocess.run([str(base.RUST), "sources"], env=env, capture_output=True, text=True, timeout=60)
        check(out.returncode == 0 and "video-frames off" in out.stdout and "image" in out.stdout,
              f"fusion sources lists them ({out.stdout.strip()[:300]} {out.stderr.strip()[:200]})")
        out = subprocess.run([str(base.RUST), "sources", str(quiet), "--flow", "video-frames=default", "--kinds",
                              "video,image"], env=env, capture_output=True, text=True, timeout=60)
        check(out.returncode == 0 and "video, image" in out.stdout, f"fusion sources changes them ({out.stdout.strip()})")
        st, w = app.api("GET", "/api/watch")
        q = {f["path"]: f for f in w.get("folders", [])}.get(str(quiet), {}).get("options", {})
        check(q.get("kinds") == ["video", "image"] and "flows" not in q, f"and the app sees it ({q})")
        out = subprocess.run([str(base.RUST), "sources", str(quiet), "--kinds", "films"], env=env,
                             capture_output=True, text=True, timeout=60)
        check(out.returncode != 0 and "films" in out.stderr, f"an unknown kind is refused there too ({out.stderr.strip()})")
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
