"""Recordings from an iPhone, iPad or Apple Watch (ADR-157): the phone's own code (rust/phone) against the real binary.
A recording is sent while it's made, reaches Fusion once in one piece, becomes an ordinary file, says who agreed and
what isn't in it, and leaves the device only then. Also with the app closed in the middle, and Fusion away at the end.

On a copy of the HTTP fixture (invented people; never real data). What's recorded is a tone and a test picture.

    cargo build --release --example try_phone    (in rust/phone, with rust/app/target as CARGO_TARGET_DIR)
    TMPDIR=$HOME/scratch/tmp python3 -I rust/tools/recording_e2e.py

Work folder: PHONE_WORK, else PARITY_FIXTURES/recording-e2e; removed at the end unless KEEP=1."""
import json
import os
import shutil
import subprocess
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import phone_e2e as e2e  # noqa: E402

base, phone, check = e2e.base, e2e.phone, e2e.check
base.WORK = Path(os.environ.get("PHONE_WORK") or base.FIXTURES / "recording-e2e")
BEGAN = 1_797_000_000.0


def ffmpeg(*words):
    subprocess.run(["ffmpeg", "-v", "error", "-y", *map(str, words)], check=True)


def probe(at):
    r = subprocess.run(["ffprobe", "-v", "error", "-show_entries", "format=duration,format_name:format_tags=creation_time:stream=codec_name",
                        "-of", "json", str(at)], capture_output=True, text=True)
    d = json.loads(r.stdout or "{}")
    return float(d.get("format", {}).get("duration", 0)), [s["codec_name"] for s in d.get("streams", [])], d.get("format", {}).get("tags", {})


def here(home):
    return {f.name: f for f in (home / "from-devices").rglob("*") if f.is_file() and ".parts" not in f.parts}


def left():
    return [d.name for d in (base.WORK / "phone").rglob(".tape-*")]


def recorded(app, name):
    """What the catalogue has under the file's name, with what's known of the recording."""
    st, a = app.api("GET", f"/api/resources?q={name.split('.')[0].split()[-1]}&limit=50")
    for r in a.get("resources", []) if st == 200 else []:
        if r.get("name") == name:
            st, m = app.api("GET", f"/api/resources/{r['ref']}/metadata")
            return r, m.get("own", {}).get("recorded", {})
    return None, {}


def run(app, home, made):
    app.api("PUT", "/api/mesh", {"enabled": True})
    st, a = base.until("the mesh", lambda: app.api("POST", "/api/phones/pair", {}), lambda r: r[0] == 200, 20)
    phone(app, "pair", a["pairing"]["url"])
    st, a = app.api("GET", "/api/phones")
    app.api("PATCH", f"/api/phones/{a['phones'][0]['id']}", {"library": True, "change": True})

    gaps = [{"at": 3.0, "lasted": 40.0, "why": "interrupted"}]
    said = {"name": "Recording 2026-12-12 09.05.01.aac", "on": "iPhone", "how": "sound", "began": BEGAN,
            "agreed": ["Sana", "Bilal"], "gaps": gaps}
    phone(app, "tape", json.dumps({"parts": [str(made / "a.aac"), str(made / "b.aac")], "about": said}))
    check(not here(home), "nothing is in the library before the recording is over")
    check(phone(app, "send") == 1 and not left(), "it's sent once it's over, and the device lets it go")
    name = "Recording 2026-12-12 09.05.01.m4a"
    base.until("the recording", lambda: here(home), lambda h: name in h, 30)
    at = here(home).get(name)
    check(bool(at), f"an ordinary sound file ({sorted(here(home))})")
    if at:
        length, codecs, tags = probe(at)
        check(5.8 < length < 6.4 and codecs == ["aac"], f"both parts of it, one after the other ({length:.2f} s, {codecs})")
        check(tags.get("creation_time", "").startswith("2026-12-1"), f"and when it began ({tags})")
    r, m = base.until("it in the catalogue", lambda: recorded(app, name), lambda x: x[1], 30)
    check(m.get("on") == "iPhone" and m.get("agreed") == ["Sana", "Bilal"] and m.get("gaps") == gaps, f"who agreed, and the break ({m})")
    if r:
        p = e2e.screen(app, {"Item": {"id": r["ref"], "name": name}})
        check("Agreed to be recorded: Sana, Bilal" in json.dumps(p), "the device shows it too")

    film = {"name": "Screen 2026-12-12 09.10.00.mp4", "on": "iPad", "how": "screen", "maker": "app", "began": BEGAN + 300,
            "gaps": [{"at": 1.0, "lasted": 2.0, "why": "protected"}]}
    phone(app, "tape", json.dumps({"parts": [str(made / "film.mp4")], "about": film, "left": True}))
    check(left() and len(here(home)) == 1, "the app was closed in the middle: what there is waits on the device")
    app.stop()
    check(phone(app, "recover") == 1, "found when the app opens again")
    phone(app, "send")
    check(left(), "Fusion is away: it stays on the device")
    app.start()
    check(phone(app, "send") == 1 and not left(), "Fusion is back: it's sent")
    base.until("the film", lambda: here(home), lambda h: film["name"] in h, 30)
    r, m = base.until("it in the catalogue", lambda: recorded(app, film["name"]), lambda x: x[1], 30)
    check([g["why"] for g in m.get("gaps", [])] == ["protected", "cut"], f"what isn't in it is told ({m})")
    length, codecs, _ = probe(here(home)[film["name"]])
    check(3.5 < length < 4.6 and sorted(codecs) == ["aac", "h264"], f"its picture and its sound ({length:.2f} s, {codecs})")
    check(len(here(home)) == 2, f"each once ({sorted(here(home))})")


def main():
    for f in (base.RUST, e2e.PHONE):
        if not f.is_file():
            raise SystemExit(f"build it first: {f}")
    shutil.rmtree(base.WORK, ignore_errors=True)
    base.WORK.mkdir(parents=True)
    home, env = base.make_home()
    made = base.WORK / "made"
    made.mkdir()
    for n, tone in (("a", 300), ("b", 500)):
        ffmpeg("-f", "lavfi", "-i", f"sine=frequency={tone}:duration=3", "-c:a", "aac", "-f", "adts", made / f"{n}.aac")
    # (in fragments, as Apple's writer gives them)
    ffmpeg("-f", "lavfi", "-i", "testsrc2=size=320x640:rate=30:duration=4", "-f", "lavfi", "-i", "sine=duration=4", "-c:v", "libx264",
           "-g", "60", "-pix_fmt", "yuv420p", "-c:a", "aac", "-movflags", "frag_keyframe+empty_moov+default_base_moof", made / "film.mp4")
    app = base.App(env, home)
    app.start()
    try:
        run(app, home, made)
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
