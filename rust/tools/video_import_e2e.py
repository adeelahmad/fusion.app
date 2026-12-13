"""Existing video files end to end (unit SC.4): recordings that are already on disk, put in a watched folder, go
through the same pipeline as captured video. With the real app (rust/app/target/release/fusion) on a copy of the
fixture's home and videos made with ffmpeg (invented content only):

- a video with no audio stream and one with a silent sound track are each catalogued as a video resource;
- the built-in flow `video-frames` keeps their keyframes (GET /api/resources/x<id>/frames), and, when the OCR models
  are in FUSION_TEST_OCRS_DIR, the text on screen is searchable;
- the watcher needs a transcription model (FUSION_TEST_WHISPER), as on a real install;
- a video already in the archive (from before video-frames existed) is backfilled by running the flow over everything.

Run after `cargo build --release` in rust/app:
    TMPDIR=$HOME/scratch/tmp python3 -I rust/tools/video_import_e2e.py
Its work is VIDEO_IMPORT_E2E_WORK, else PARITY_FIXTURES/video-import-e2e, removed at the end unless KEEP=1."""
import os
import shutil
import sqlite3
import subprocess
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import capture_e2e as base  # noqa: E402  (the app, http and fixture helpers)

base.WORK = Path(os.environ.get("VIDEO_IMPORT_E2E_WORK") or base.FIXTURES / "video-import-e2e")
check, until = base.check, base.until


def make_video(out, text, audio, sound=None):
    vf = f"color=c=white:size=640x360:rate=2:duration=6"
    if base.FONT.is_file():
        vf += f",drawtext=fontfile={base.FONT}:text='{text}':fontsize=40:fontcolor=black:x=40:y=60"
    args = ["ffmpeg", "-v", "error", "-y", "-f", "lavfi", "-i", vf]
    if sound:
        args[args.index(vf)] = vf.replace(":duration=6", "")
        args += ["-i", str(sound), "-shortest", "-c:a", "aac"]
    elif audio:
        args += ["-f", "lavfi", "-i", "anullsrc=r=16000:cl=mono", "-shortest", "-c:a", "aac"]
    args += ["-c:v", "libx264", "-pix_fmt", "yuv420p", str(out)]
    subprocess.run(args, check=True)


def resources(home, folder):
    con = sqlite3.connect(f"file:{home / 'pytts.db'}?mode=ro", uri=True)
    try:
        return con.execute(
            "SELECT r.id, COALESCE(r.path, m.path), r.kind FROM resources r LEFT JOIN media m ON m.id = r.media_id "
            "WHERE COALESCE(r.path, m.path) LIKE ? ORDER BY r.id", (f"{folder}%",)).fetchall()
    except sqlite3.OperationalError:
        return []
    finally:
        con.close()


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
    whisper = os.environ.get("FUSION_TEST_WHISPER")
    # a transcription model (FUSION_TEST_WHISPER: any ggml whisper file, e.g. ggml-tiny.bin) so the watcher runs as on
    # a real install; without one the run stops before any file and nothing is catalogued
    if whisper:
        with open(home / "config.yml", "a") as f:
            f.write(f"model: {whisper}\n")
    folder = base.WORK / "old-recordings"
    folder.mkdir()
    make_video(folder / "standup-no-audio.mp4", "Quarterly budget review", audio=False)
    make_video(folder / "demo-silent-track.mp4", "Invoice 4721 approved", audio=True)
    talk = base.WORK / "media/2023-11-11 Budget review.wav"  # make_home's copy of the fixture's recording
    if whisper:
        make_video(folder / "meeting-with-speech.mp4", "Roadmap planning", audio=True, sound=talk)
    app = base.App(env, home)
    app.start()
    try:
        st, w = app.api("POST", "/api/watch", {"path": str(folder)})
        check(st == 200, f"the folder is watched ({st}: {str(w)[:200]})")
        app.api("POST", "/api/watch/scan", {})
        want = ["standup-no-audio.mp4", "demo-silent-track.mp4"] + (["meeting-with-speech.mp4"] if whisper else [])
        rows = until("the videos catalogued", lambda: resources(home, str(folder)), lambda r: len(r) >= len(want), 300)
        names = {Path(r[1]).name: r for r in rows}
        for name in want:
            r = names.get(name)
            check(r is not None and r[2] == "video", f"{name} is catalogued as a video ({r})")
        for name, r in names.items():
            fr = until(f"keyframes of {name}", lambda: frames_of(app, r[0]), lambda f: len(f) >= 1, 180)
            check(len(fr) >= 1, f"video-frames kept {name}'s keyframes ({len(fr)})")
        if whisper:
            # the sound goes through transcription as any recording's (the fixture's sound is a tone, so "no speech")
            con = sqlite3.connect(f"file:{home / 'pytts.db'}?mode=ro", uri=True)
            got = con.execute("SELECT r.status, m.has_video FROM results r JOIN media m ON m.id = r.media_id "
                              "WHERE m.path LIKE ?", ("%meeting-with-speech.mp4",)).fetchone()
            con.close()
            check(got is not None and got[1] == 1, f"a video with sound went through transcription ({got})")
        else:
            print("skip the video with sound: FUSION_TEST_WHISPER isn't set")
        st, dry = app.api("POST", "/api/flows/video-frames/runs", {"scope": {"by": "all"}, "dry_run": True})
        taken = (dry or {}).get("preview", {}).get("taken", 0) if isinstance(dry, dict) else 0
        check(st == 200 and taken >= len(want), f"a backfill over the whole archive takes in the videos ({st}: {taken})")
        if (home / "models/ocrs").is_dir():
            def found(q):
                st, v = app.api("GET", f"/api/resources/search?q={q}")
                return [h for h in (v.get("hits", v.get("results", [])) if st == 200 else []) if h.get("text_kind") == "ocr"]
            for q in ("budget", "invoice"):
                hits = until(f"'{q}' on screen", lambda: found(q), lambda h: len(h) >= 1, 180)
                check(len(hits) >= 1, f"the text on screen is searchable: '{q}' ({len(hits)})")
        else:
            print("skip OCR: FUSION_TEST_OCRS_DIR or the font isn't here")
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
