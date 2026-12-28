#!/usr/bin/env python3
"""Sharing by label over a running Fusion (ADR-172), on a copy of the invented archive: files labelled private, for
people chosen, and for anyone; a package for each audience, opened and read; what's hidden in a video taken out;
details covered in the words; a label changed after the look; packages listed, opened and removed.

    FUSION_BIN=<fusion> python3 -I rust/tools/share_e2e.py

Its work is $PARITY_FIXTURES/share-e2e (or SHARE_E2E_WORK); KEEP=1 keeps it. Needs ffmpeg."""
import io
import json
import os
import shutil
import subprocess
import sys
import zipfile
from pathlib import Path
from urllib.parse import quote

sys.path.insert(0, str(Path(__file__).resolve().parent))
import documents_in_e2e as d  # noqa: E402
import make_e2e as m  # noqa: E402

d.WORK = Path(os.environ.get("SHARE_E2E_WORK") or d.FIXTURES / "share-e2e")
check, until = d.check, d.until


def main():
    shutil.rmtree(d.WORK, ignore_errors=True)
    d.WORK.mkdir(parents=True)
    home, env = d.make_home()
    app = d.App(env, home)
    app.start()

    def zipped(name):
        st, b = app.send("GET", "/api/share/packages/" + quote(name))
        check(st == 200, f"the package opens ({st})")
        return zipfile.ZipFile(io.BytesIO(b))
    try:
        st, v = app.api("GET", "/api/share")
        check(st == 200 and v["files"] == [] and v["packages"] == [] and len(v["levels"]) == 3, f"nothing labelled yet ({st})")
        st, v = app.api("POST", "/api/share/packages", {"level": "public"})
        check(st == 400 and "label" in str(v), f"no package of nothing ({str(v)[:200]})")

        pic, clip, note = d.WORK / "green.png", d.WORK / "clip.mp4", d.WORK / "Plumber.txt"
        pic.write_bytes(m.png())
        subprocess.run([m.FFMPEG, "-loglevel", "error", "-y", "-f", "lavfi", "-i", "testsrc=s=64x64:r=10:d=1", "-f", "lavfi", "-i", "sine=440:d=1",
                        "-shortest", "-pix_fmt", "yuv420p", "-metadata", "location=+31.5+74.3/", "-metadata", "comment=on my phone",
                        "-movflags", "use_metadata_tags", str(clip)], check=True)
        note.write_text("Call the plumber, Rosa, on +61 412 345 678 or write to rosa@example.org about the kitchen.\n")
        refs = []
        for f in (pic, clip, note):
            refs.append(m.ref_in(app.api("POST", "/api/resources/find", {"path": str(f), "add": True})[1]))
        check(all(refs), f"three files of the person's ({refs})")
        g, c, n = refs
        st, h = app.api("GET", "/api/search/all?q=budget")
        rec = h["results"][0]["ref"]
        for files, level in (([c, n], "public"), ([g], "shareable"), ([rec], "private")):
            st, v = app.api("POST", "/api/share/label", {"files": files, "level": level})
            check(st == 200 and v["changed"] == files, f"{level} set ({st} {str(v)[:200]})")
        st, v = app.api("POST", "/api/share/label", {"files": [g], "level": "secret"})
        check(st == 400, "another word isn't a label")
        st, v = app.api("GET", f"/api/resources/{g}/metadata")
        check(v["own"].get("privacy") == "shareable", "the label is the file's own property")

        until("the note is read", lambda: app.api("POST", "/api/share/look", {"level": "public"})[1],
              lambda v: any(i["ref"] == n and i["words"] for i in v["items"]), 90)
        st, v = app.api("POST", "/api/share/look", {"level": "public"})
        got = {i["ref"]: i for i in v["items"]}
        check(set(got) == {c, n}, f"for anyone: only what's labelled so ({sorted(got)})")
        check(got[n]["shows"] and "1 phone number" in got[n]["found"] and "1 email address" in got[n]["found"], f"told of the details in the note ({got[n]})")
        st, v = app.api("POST", "/api/share/look", {"level": "shareable"})
        check({i["ref"] for i in v["items"]} == {c, n, g}, "for people chosen: those too, and never the private one")
        check(not next(i for i in v["items"] if i["ref"] == g)["words"], "what a model calls a picture isn't its words")
        check(app.api("POST", "/api/share/look", {"level": "private"})[0] == 400, "nobody's package is private")

        st, v = app.api("POST", "/api/share/packages", {"level": "public", "title": "../For the street"})
        check(st == 200 and v["files"] == 2 and "/" not in v["name"], f"the package ({st} {str(v)[:300]})")
        z = zipped(v["name"])
        names = z.namelist()
        check("index.html" in names and any(x.endswith(".mp4") for x in names) and any(x.startswith("words/") for x in names), f"a page, the files and the words ({names})")
        words = "\n".join(z.read(x).decode() for x in names if x.startswith("words/"))
        check("[phone number]" in words and "[email address]" in words and "412" not in words and "kitchen" in words, f"details covered ({words[:200]})")
        film = z.read(next(x for x in names if x.endswith(".mp4")))
        check(b"+31.5" not in film and b"on my phone" not in film and b"+31.5" in clip.read_bytes(), "where it was taken is gone, and stays in the person's own file")

        # the label is what counts when the package is made, not when it was looked at
        app.api("POST", "/api/share/label", {"files": [n], "level": "none"})
        st, v = app.api("POST", "/api/share/packages", {"level": "public", "title": "For the street"})
        z = zipped(v["name"])
        check(v["files"] == 1 and not any("Plumber" in x for x in z.namelist()), f"a label taken off keeps it out ({z.namelist()})")
        st, v = app.api("POST", "/api/share/packages", {"level": "shareable", "title": "For the street", "without": [c], "words": False})
        check(st == 200 and v["files"] == 1 and zipped(v["name"]).namelist()[0].endswith((".png", ".jpg")), f"one taken out by hand ({str(v)[:200]})")

        # a video whose file is gone is said, not silently missing
        clip.unlink()
        st, v = app.api("POST", "/api/share/packages", {"level": "shareable"})
        check(st == 200 and len(v["left_out"]) == 1 and v["left_out"][0]["ref"] == c and v["left_out"][0]["why"], f"a missing file is told ({str(v)[:300]})")

        packs = app.api("GET", "/api/share")[1]["packages"]
        check(len(packs) == 4 and len({p["name"] for p in packs}) == 4, f"four packages, none over another ({[p['name'] for p in packs]})")
        check(sorted(p.name for p in (home / "shared").iterdir()) == sorted(p["name"] for p in packs), "nothing half made is left")
        check(app.api("GET", "/api/share/packages/" + quote("../config.yml", safe=""))[0] == 404, "a name can't reach out of the folder")
        check(app.api("DELETE", "/api/share/packages/" + quote(packs[0]["name"]))[0] == 200 and len(app.api("GET", "/api/share")[1]["packages"]) == 3, "one removed")
        check(pic.is_file() and note.is_file(), "the person's files are as they were")
    finally:
        app.stop()
    if not os.environ.get("KEEP"):
        shutil.rmtree(d.WORK, ignore_errors=True)
    print(json.dumps({"ok": len(d.PASSED), "failed": len(d.FAILS)}))
    sys.exit(1 if d.FAILS else 0)


if __name__ == "__main__":
    main()
