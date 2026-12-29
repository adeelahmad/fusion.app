"""Sending anything to Fusion (ADR-152) against the real binary: a file, a folder, a link and words sent while Fusion is
closed are in the library once it opens, with their note, people, tags and collection; what was sent stays where it was;
the same file twice is one; `/api/known` says what Fusion has; the right-click menus go on and off in a home of their own.

On a copy of the HTTP fixture (invented people; never real data).

    TMPDIR=$HOME/scratch/tmp python3 -I rust/tools/send_e2e.py

Work folder: SEND_WORK, else PARITY_FIXTURES/send-e2e; removed at the end unless KEEP=1."""
import hashlib
import json
import os
import shutil
import subprocess
import sys
import urllib.parse
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import capture_e2e as base  # noqa: E402  (the app, http and fixture helpers)

base.WORK = Path(os.environ.get("SEND_WORK") or base.FIXTURES / "send-e2e")
check = base.check


def fusion(env, *words, into=None):
    r = subprocess.run([str(base.RUST), *words], env=env, input=into, capture_output=True, text=True, timeout=60)
    return r.returncode, (r.stdout + r.stderr).strip()


def sent(app, by_name):
    _, a = app.api("GET", "/api/sent")
    return next((s for s in a["sent"] if s["name"] == by_name), {})


def taken(app, name, seconds=90):
    return base.until(name, lambda: sent(app, name), lambda s: s.get("state") in ("done", "failed"), seconds)


def digest(p):
    return hashlib.sha256(p.read_bytes()).hexdigest()


def known(app, p):
    st, a = app.api("GET", f"/api/known?path={urllib.parse.quote(str(p))}")
    return a["files"][0]["known"] if st == 200 else {"error": a}


def closed(env, home, mine):
    code, said = fusion(env, "send", str(mine / "lease.txt"), "--note", "Renew it in March", "--person", "Ayesha Khan",
                        "--tag", "house", "--tag", "papers", "--collection", "Moving house")
    check(code == 0 and "when it opens" in said, f"a file sent while Fusion is closed ({said})")
    code, said = fusion(env, "send", str(mine / "recipes"), "--tag=kitchen")
    check(code == 0, f"a folder ({said})")
    code, said = fusion(env, "send", "https://127.0.0.1:9/kitchen", "--title", "Kitchen ideas")
    check(code == 0, f"a link ({said})")
    code, said = fusion(env, "send", "--text", "-", "--title", "Call the plumber", into="Call the plumber on Tuesday\nabout the tap\n")
    check(code == 0, f"words from standard input ({said})")
    code, said = fusion(env, "send", str(mine / "gone.txt"))
    check(code == 1 and "gone.txt" in said, f"a file that isn't there says so ({said})")
    code, said = fusion(env, "send")
    check(code == 2 and "usage" in said, "nothing to send: how to use it")
    there = [p for p in (home / "sent").iterdir() if p.is_dir()]
    check(len(there) == 4 and not [p for p in there if p.name.startswith(".")], f"four things wait, all whole ({len(there)})")
    code, said = fusion(env, "known", str(mine / "lease.txt"))
    check(code == 1 and "closed" in said, f"known says Fusion is closed ({said})")


def opened(app, env, mine, before):
    s = taken(app, "lease.txt")
    check(s.get("state") == "done", f"the file is in the library ({s.get('state')}, {s.get('error')})")
    k = known(app, mine / "lease.txt") or {}
    check(k.get("people") == ["Ayesha Khan"] and sorted(k.get("tags", [])) == ["house", "papers"],
          f"with its person and tags ({k})")
    ref = k.get("ref", "")
    st, _ = app.api("GET", f"/api/resources/{ref}")
    check(st == 200 and k.get("href"), f"it has a page ({k.get('href')})")
    _, note = app.api("GET", f"/api/pages/{ref}")
    check("Renew it in March" in json.dumps(note), f"with the note ({json.dumps(note)[:160]})")
    _, cs = app.api("GET", "/api/collections")
    check("Moving house" in json.dumps(cs), "in a new collection")

    s = taken(app, "recipes")
    check(s.get("state") == "done" and s.get("total") == 2, f"the folder's two files, not the hidden one ({s})")
    for name in ("daal.txt", "sub/chai.txt"):
        k = known(app, mine / "recipes" / name) or {}
        check(k.get("tags") == ["kitchen"], f"{name} has the folder's tag ({k})")

    s = taken(app, "Call the plumber")
    check(s.get("state") == "done" and s.get("items"), f"the words are in the library ({s.get('state')}, {s.get('error')})")

    check({p: digest(p) for p in before} == before, "nothing that was sent moved or changed")
    left = list((app.home / "sent").glob("*/files/*"))
    check(not left, f"no copies stay behind ({left})")

    s = sent(app, "Kitchen ideas")
    check(s.get("state") in ("waiting", "reading", "done"), f"a link that doesn't answer isn't lost ({s.get('state')}, {s.get('error')})")

    # the same bytes again, from elsewhere
    again = mine / "copy of the lease.txt"
    shutil.copy(mine / "lease.txt", again)
    k = known(app, again) or {}
    check(k.get("ref") == ref and k.get("same") is True, f"another copy is known as the same ({k})")
    other = mine / "as long as the lease.txt"
    other.write_bytes(bytes(reversed(again.read_bytes())))
    check(known(app, other) is None, "one that's only as big isn't")
    fusion(env, "send", str(again), "--tag", "again")
    s = taken(app, again.name)
    k = known(app, again) or {}
    check(s.get("items", [{}])[0].get("ref") == ref and "again" in k.get("tags", []), f"sent again it's the same one, tagged ({s})")

    # with a note: it waits for the page
    fusion({**env, "FUSION_NO_OPEN": "1"}, "send", "--ask", str(mine / "later.txt"))
    s = base.until("held", lambda: sent(app, "later.txt"), bool, 10)
    check(s.get("hold") is True and s["state"] == "waiting", f"one to write a note for is held ({s})")
    st, a = app.api("POST", f"/api/sent/{s['id']}", {"note": "Read this first", "people": [], "tags": ["later"], "collection": ""})
    s = taken(app, "later.txt")
    k = known(app, mine / "later.txt") or {}
    _, note = app.api("GET", f"/api/pages/{k.get('ref')}")
    check(s.get("state") == "done" and k.get("tags") == ["later"] and "Read this first" in json.dumps(note), f"then sent from there ({k})")

    st, a = app.api("POST", "/api/sent", {"url": "ftp://example.org"})
    check(st == 400 and "web pages" in a["error"], f"only web links ({st})")
    st, a = app.api("GET", "/api/sent/choices")
    check("Ayesha Khan" in a["people"] and "house" in a["tags"] and "Moving house" in a["collections"], "names to choose from")
    check((app.home / "sent/choices.json").is_file(), "kept for a Share window while Fusion is closed")
    st, a = app.api("GET", "/api/sent/no-such")
    check(st == 404, f"something that isn't there ({st})")


def recording(app, env, mine):
    fusion(env, "send", str(mine / "voice.wav"), "--person", "Bilal", "--tag", "memo")
    k = base.until("a recording", lambda: known(app, mine / "voice.wav") or {}, lambda k: k.get("tags") == ["memo"], 150)
    check(k.get("tags") == ["memo"] and "Bilal" in k.get("people", []), f"a recording has its person and tag before it's listened to ({k})")


def menus(env, mine):
    if sys.platform != "linux":
        return
    bin_ = base.WORK / "bin"
    bin_.mkdir()
    for p in ("nautilus", "dolphin", "nemo", "thunar"):
        (bin_ / p).write_text("#!/bin/sh\n")
        (bin_ / p).chmod(0o755)
    env = {**env, "XDG_DATA_HOME": str(base.WORK / "xdg"), "PATH": f"{bin_}:{env['PATH']}"}
    code, said = fusion(env, "menus")
    check(code == 0 and "off" in said, f"off to begin with ({said})")
    code, said = fusion(env, "menus", "on")
    check(code == 0 and "Dolphin" in said and "Files" in said, f"turned on ({said})")
    x = base.WORK / "xdg"
    script = x / "nautilus/scripts/Send to Fusion"
    check(os.access(script, os.X_OK), "Files has a script to run")
    r = subprocess.run([str(script), str(mine / "from the menu.txt")], env=env, capture_output=True, text=True, timeout=60)
    check(r.returncode == 0, f"which sends ({r.stdout.strip()}{r.stderr.strip()})")
    for f in ("kio/servicemenus/fusion.desktop", "nemo/actions/fusion-send.nemo_action", "Thunar/sendto/fusion.desktop"):
        check((x / f).is_file(), f)
    fusion(env, "menus", "off")
    check(not [p for p in x.rglob("*") if p.is_file()], "turned off, nothing stays")


def main():
    if not base.RUST.is_file():
        raise SystemExit(f"build it first: {base.RUST}")
    if base.WORK.exists():
        shutil.rmtree(base.WORK)
    base.WORK.mkdir(parents=True)
    home, env = base.make_home()
    env["FUSION_NO_OPEN"] = "1"
    mine = base.WORK / "my files"
    (mine / "recipes/sub").mkdir(parents=True)
    (mine / "lease.txt").write_text("Lease for the flat at 12 Garden Street\n\nThe rent is 900 pounds a month.\n")
    (mine / "recipes/daal.txt").write_text("Red lentils, turmeric, a tarka of garlic\n")
    (mine / "recipes/sub/chai.txt").write_text("Milk, tea, cardamom\n")
    (mine / "recipes/.hidden").write_text("not this\n")
    (mine / "later.txt").write_text("Something to read later\n")
    (mine / "from the menu.txt").write_text("Sent with a right-click\n")
    subprocess.run(["ffmpeg", "-v", "error", "-y", "-f", "lavfi", "-i", "sine=frequency=330:duration=3", "-ar", "16000", str(mine / "voice.wav")],
                   check=True)
    before = {p: digest(p) for p in mine.rglob("*") if p.is_file()}
    closed(env, home, mine)
    app = base.App(env, home)
    app.start()
    try:
        opened(app, env, mine, before)
        recording(app, env, mine)
        menus(env, mine)
        if sys.platform == "linux":
            s = taken(app, "from the menu.txt")
            check(s.get("state") == "done" and s.get("by") == "menu", f"and what the menu sent is in ({s.get('by')})")
        use = app.api("GET", "/api/feature-use")[1] or {}
        sent = next((f for f in use.get("features", []) if f.get("id") == "send"), {})
        check(not use.get("on") or sent.get("used", 0) >= 3, f"sending is counted in what you use ({sent.get('used')}, on: {use.get('on')})")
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
