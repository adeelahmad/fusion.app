"""What records the iPhone's screen (ios/src/cast.rs, reel.rs, ADR-157), tried in Apple's simulator. The simulator can't
record its own screen, so its build records one made there for 12 seconds: a moving picture, black for the middle third
as protected video is, with a low note as the phone's own sound and a high one as the microphone's. No microphone is
used and nothing real is recorded. This looks at what was kept.

    ios/install.sh build
    TMPDIR=$HOME/scratch/tmp python3 -I rust/tools/ios_recordings.py

It makes a simulator called "Fusion recordings" and removes it at the end."""
import array
import json
import math
import subprocess
import sys
import time
from pathlib import Path

APP = Path(__file__).resolve().parents[2] / "ios/build/Build/Products/Debug-iphonesimulator/Fusion.app"
ID = "local.fusion.phone.simulator"
NAME = "Fusion recordings"
LENGTH = 12
wrong = []


def check(ok, what):
    print(("ok    " if ok else "WRONG ") + what)
    if not ok:
        wrong.append(what)


def simctl(*words, **more):
    return subprocess.run(["xcrun", "simctl", *words], capture_output=True, text=True, check=True, **more).stdout


def out(*words):
    return subprocess.run(words, capture_output=True, check=True).stdout


def loud(film, tone, begin, end):
    """How loud a note is between two moments, from 0."""
    pcm = array.array("h", out("ffmpeg", "-v", "error", "-i", str(film), "-ss", str(begin), "-to", str(end), "-vn", "-af",
                               f"bandpass=f={tone}:width_type=h:w=100", "-ac", "1", "-ar", "16000", "-f", "s16le", "-"))
    return math.sqrt(sum(x * x for x in pcm) / max(1, len(pcm))) / 32768


def look(tape):
    film = tape / "0001.mp4"
    about = json.loads((tape / "about.json").read_text())
    d = json.loads(out("ffprobe", "-v", "error", "-count_packets", "-show_entries",
                       "format=duration:stream=codec_name,nb_read_packets,width,height,duration", "-of", "json", str(film)))
    kinds = {s["codec_name"]: s for s in d["streams"]}
    check(set(kinds) == {"h264", "aac"}, f"a picture and a sound ({sorted(kinds)}, {film.stat().st_size / 1e6:.1f} MB)")
    frames = int(kinds.get("h264", {}).get("nb_read_packets", 0))
    check(frames > LENGTH * 30 * 0.9, f"{frames} of {LENGTH * 30} pictures kept, though the sound comes later")
    check(abs(float(d["format"]["duration"]) - LENGTH) < 0.7, f"{float(d['format']['duration']):.1f} seconds long")
    third = LENGTH / 3
    phone = [loud(film, 300, i * third + 0.7, (i + 1) * third - 0.7) for i in range(3)]
    voice = [loud(film, 3000, i * third + 0.7, (i + 1) * third - 0.7) for i in range(3)]
    check(phone[1] < phone[0] / 20 and phone[2] > phone[0] / 2, "the phone's own sound is left out while the screen is black "
          f"({', '.join(f'{x:.4f}' for x in phone)})")
    check(min(voice) > max(voice) / 2, f"the microphone's isn't ({', '.join(f'{x:.4f}' for x in voice)})")
    gaps = about.get("gaps", [])
    check(about["over"] and len(gaps) == 1 and gaps[0]["why"] == "protected" and abs(gaps[0]["at"] - third) < 0.5
          and abs(gaps[0]["lasted"] - third) < 0.7, f"and the recording says so ({gaps})")


def main():
    if not APP.exists():
        sys.exit(f"build it first (ios/install.sh build): {APP}")
    # (Xcode lists phones that the iOS it has no longer runs on)
    systems = [r for r in json.loads(simctl("list", "runtimes", "-j"))["runtimes"]
               if r["isAvailable"] and r["identifier"].split(".")[-1].startswith("iOS")]
    phones = [(r["identifier"], k["identifier"]) for r in systems for k in r["supportedDeviceTypes"]
              if k["name"].startswith("iPhone")]
    if not phones:
        sys.exit("Xcode has no iOS simulator: add one in Xcode > Settings > Components")
    system, kind = phones[-1]
    device = simctl("create", NAME, kind, system).strip()
    try:
        simctl("boot", device)
        simctl("bootstatus", device)
        simctl("install", device, str(APP))
        subprocess.run(["xcrun", "simctl", "launch", device, ID], check=True, capture_output=True,
                       env={"SIMCTL_CHILD_FUSION_REHEARSE": str(LENGTH), "PATH": "/usr/bin:/bin"})
        groups = simctl("get_app_container", device, ID, "groups").split("\t")[-1].strip()
        until = time.time() + LENGTH + 25
        tapes = []
        while time.time() < until:
            tapes = [t.parent for t in Path(groups).rglob(".tape-*/about.json")]
            if tapes and json.loads((tapes[0] / "about.json").read_text())["over"]:
                break
            time.sleep(0.5)
        check(bool(tapes), "the screen is recorded")
        if tapes:
            look(tapes[0])
    finally:
        subprocess.run(["xcrun", "simctl", "shutdown", device], capture_output=True)
        subprocess.run(["xcrun", "simctl", "delete", device], capture_output=True)
    sys.exit(f"{len(wrong)} wrong" if wrong else 0)


if __name__ == "__main__":
    main()
