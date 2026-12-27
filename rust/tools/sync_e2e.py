"""Sync between devices (ADR-143) on the real binary: two copies of Fusion with a folder between them, as iCloud Drive
would be. The dictionary, the clipboard history and the search index each go only when chosen, locked with a passphrase;
deletes arrive; what's half there waits; a wrong passphrase reads nothing.

One copy is the HTTP fixture (invented people; never real data), the other a new, empty Fusion.

    TMPDIR=$HOME/scratch/tmp python3 -I rust/tools/sync_e2e.py

Work folder: SYNC_WORK, else PARITY_FIXTURES/sync-e2e; removed at the end unless KEEP=1."""
import os
import shutil
import sqlite3
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import capture_e2e as base  # noqa: E402  (the app, http and fixture helpers)
import dictionary_e2e as clips  # noqa: E402  (copying something, a picture)

base.WORK = Path(os.environ.get("SYNC_WORK") or base.FIXTURES / "sync-e2e")
check, until = base.check, base.until
WORDS = "invented words for a test"
OTHER = "some other invented words"


def synced(app):
    """One pass from start to end; what Settings shows after it."""
    before = app.api("GET", "/api/sync")[1]["status"]["last"]
    app.api("POST", "/api/sync/now", {})
    return until("a pass", lambda: app.api("GET", "/api/sync")[1],
                 lambda v: not v["status"]["running"] and (v["status"]["last"] > before or v["status"]["error"]), 90, 0.2)


def turn_on(app, folder, name, **choices):
    st, v = app.api("PUT", "/api/sync", {"on": True, "folder": str(folder), "name": name})
    check(st == 400 and "passphrase" in v["error"], f"{name}: not on without a passphrase ({st} {v})")
    st, v = app.api("PUT", "/api/sync/passphrase", {"passphrase": "short"})
    check(st == 400, f"{name}: a short passphrase isn't taken ({st})")
    st, v = app.api("PUT", "/api/sync/passphrase", {"passphrase": WORDS})
    check(st == 200 and v["passphrase"] is True and WORDS not in str(v), f"{name}: a passphrase kept, not shown ({st})")
    st, v = app.api("PUT", "/api/sync", {"on": True, "folder": str(folder), "name": name, **choices})
    check(st == 200 and v["settings"]["on"], f"{name}: on ({st} {v})")


def texts(app):
    return [c["text"] for c in app.api("GET", "/api/clips?limit=100")[1]["items"]]


def main():
    if not base.RUST.is_file():
        raise SystemExit(f"build the app first: {base.RUST}")
    if base.WORK.exists():
        shutil.rmtree(base.WORK)
    base.WORK.mkdir(parents=True)
    home, env = base.make_home()
    desk = base.App(env, home)
    second = base.WORK / "second"
    (second / "home").mkdir(parents=True)
    lap = base.App({**env, "HOME": str(second), "PYTTS_HOME": str(second / "home"), "PYTTS_CACHE": str(second / "cache")},
                   second / "home")
    folder = base.WORK / "drive"
    folder.mkdir()
    shared = folder / "Fusion Sync"
    desk.start()
    lap.start()
    try:
        st, v = desk.api("GET", "/api/sync")
        s = v["settings"]
        check(st == 200 and not any(s[k] for k in ("on", "dictionary", "clips", "clip_pictures", "files", "meaning")),
              f"everything is off at first ({st} {s})")
        st, v = desk.api("PUT", "/api/sync", {"on": True, "folder": str(base.WORK / "nowhere")})
        check(st == 400 and "no folder" in v["error"], f"a folder that isn't there is said ({st} {v})")

        for app in (desk, lap):
            app.api("PUT", "/api/clips/settings", {"on": True, "days": 0, "gb": 0})
        desk.api("POST", "/api/dictionary", {"kind": "snippet", "text": "14 Example Street, Lahore", "shortcut": ";addr"})
        lap.api("POST", "/api/dictionary", {"text": "Shehnai"})
        editor = {"app": "com.example.editor", "app_name": "Editor"}
        clips.copy(desk, b"The kettle is on", kind="text", **editor)
        _, long = clips.copy(desk, b"a long invented text " * 3000, kind="text", **editor)
        _, pic = clips.copy(desk, clips.png(), kind="picture", mime="image/png", app="com.example.paint", app_name="Paint")
        clips.copy(lap, b"https://example.com/tea", kind="text", **editor)

        # the dictionary alone
        turn_on(desk, folder, "Desk", dictionary=True)
        turn_on(lap, folder, "Lap", dictionary=True)
        synced(desk)
        synced(lap)
        v = synced(desk)
        check([d["name"] for d in v["status"]["devices"]] == ["Lap"] and v["status"]["devices"][0]["state"] == "ready",
              f"each sees the other ({v['status']})")
        for app, who in ((desk, "desk"), (lap, "lap")):
            got = {e["text"] for e in app.api("GET", "/api/dictionary")[1]["items"]}
            check(got == {"14 Example Street, Lahore", "Shehnai"}, f"{who}: both words ({got})")
        check(texts(lap) == ["https://example.com/tea"], f"no clip goes until it's chosen ({len(texts(lap))})")
        kept = b"".join(p.read_bytes() for p in shared.rglob("*") if p.is_file())
        check(not any(w in kept for w in (b"Lahore", b"Shehnai", b"Desk", b"dictionary")), "nothing readable in the folder")

        # the clipboard
        desk.api("PUT", "/api/sync", {"clips": True})
        lap.api("PUT", "/api/sync", {"clips": True, "clip_pictures": True})
        synced(desk)
        synced(lap)
        got = texts(lap)
        check("The kettle is on" in got and len(got) == 3, f"clips arrive, without the picture ({len(got)})")
        whole = lap.raw(f"/api/clips/{long['clip']['id']}/content")
        check(whole[0] == 200 and whole[1] == b"a long invented text " * 3000, f"a long text comes whole ({whole[0]} {len(whole[1])})")
        desk.api("PUT", "/api/sync", {"clip_pictures": True})
        synced(desk)
        synced(lap)
        got = lap.raw(f"/api/clips/{pic['clip']['id']}/content")
        check(got[0] == 200 and got[1] == clips.png(), f"pictures once they're chosen ({got[0]})")
        synced(desk)
        check("https://example.com/tea" in texts(desk), "and the other way")
        n = len(texts(desk))
        synced(lap)
        synced(desk)
        check(len(texts(desk)) == n, "nothing comes back twice")
        gone = next(c["id"] for c in lap.api("GET", "/api/clips")[1]["items"] if c["text"] == "The kettle is on")
        lap.api("DELETE", f"/api/clips/{gone}")
        synced(lap)
        synced(desk)
        synced(lap)
        check("The kettle is on" not in texts(desk) + texts(lap), "one deleted is deleted on both")
        clips.copy(desk, b"The kettle is on", kind="text", **editor)
        synced(desk)
        synced(lap)
        check("The kettle is on" in texts(lap), "copied again, it's back")

        # the search index
        desk.api("PUT", "/api/sync", {"files": True})
        v = synced(desk)
        check(not v["status"]["error"], f"the files' words go ({v['status']['error']} {v['status']['bytes']})")
        con = sqlite3.connect(home / "pytts.db", timeout=30)
        line, name = con.execute("SELECT s.text, m.name FROM segments s JOIN media m ON m.id = s.media_id "
                                 "WHERE length(s.text) > 20 AND m.id IN (SELECT media_id FROM resources_all WHERE state = 'ok') LIMIT 1").fetchone()
        con.close()
        word = max((w.strip(".,?!") for w in line.split()), key=len)
        path = "/api/sync/search?q=" + base.urllib.parse.quote(word)
        check(lap.api("GET", path)[1]["items"] == [], "no file is found before it's chosen")
        lap.api("PUT", "/api/sync", {"files": True})
        v = synced(lap)
        check(v["status"]["devices"][0]["files"] > 0, f"the files counted ({v['status']['devices']})")
        st, r = lap.api("GET", path)
        check(st == 200 and r["items"] and word.lower() in str(r["items"][0]["passages"]).lower() and r["items"][0]["on"] == "Desk",
              f"found on the other device by “{word}” in {name} ({st} {str(r)[:300]})")
        if r["items"]:
            st, f = lap.api("GET", f"/api/sync/files/{r['items'][0]['id']}")
            check(st == 200 and word.lower() in str(f["passages"]).lower() and f["path"], f"its words, and where it is ({st} {str(f)[:200]})")
        check(lap.api("GET", "/api/sync/files/999999")[0] == 404, "a file that isn't there is said")
        check(lap.api("GET", "/api/search/all?q=" + base.urllib.parse.quote(word))[1]["total"] == 0, "the catalogue here holds none of them")
        desk.api("PUT", "/api/sync", {"kinds": ["email"]})
        synced(desk)
        synced(lap)
        check(lap.api("GET", path)[1]["items"] == [], "a kind left out leaves the other devices")
        desk.api("PUT", "/api/sync", {"kinds": ["recording", "video", "document"]})
        synced(desk)

        # half there: iCloud brings the list before the files
        mine = next(d for d in shared.iterdir()
                    if d.name in {x["id"] for x in lap.api("GET", "/api/sync")[1]["status"]["devices"]})
        away = base.WORK / "away"
        shutil.move(str(mine / "parts"), away)
        v = synced(lap)
        check(v["status"]["devices"][0]["waiting"] > 0 and not v["status"]["error"], f"what's missing is waited for ({v['status']['devices']})")
        shutil.move(str(away), mine / "parts")
        v = synced(lap)
        check(v["status"]["devices"][0]["waiting"] == 0 and lap.api("GET", path)[1]["items"], "and taken in once it's there")

        # another passphrase
        lap.api("PUT", "/api/sync/passphrase", {"passphrase": OTHER})
        v = synced(lap)
        check(v["status"]["devices"][0]["state"] == "locked", f"another passphrase reads nothing ({v['status']['devices']})")
        lap.api("PUT", "/api/sync/passphrase", {"passphrase": WORDS})
        v = synced(lap)
        check(v["status"]["devices"][0]["state"] == "ready", "the same one does again")
        ids = {d["id"] for d in synced(desk)["status"]["devices"]}
        lap.api("PUT", "/api/sync", {"name": "Lap two"})
        synced(lap)
        v = synced(desk)
        check([d["name"] for d in v["status"]["devices"]] == ["Lap two"] and {d["id"] for d in v["status"]["devices"]} == ids,
              f"a new name arrives, for the same device ({v['status']['devices']})")

        # a home copied to another computer isn't the same device
        lap.stop()
        third = base.WORK / "third"
        shutil.copytree(second, third)
        copy = base.App({**lap.env, "HOME": str(third), "PYTTS_HOME": str(third / "home"), "PYTTS_CACHE": str(third / "cache")},
                        third / "home")
        lap.start()
        lap.api("POST", "/api/dictionary", {"text": "Rabab"})
        synced(lap)
        copy.start()
        try:
            v = synced(copy)
            check(len(v["status"]["devices"]) == 2, f"it takes a name of its own ({v['status']['devices']})")
            st, v = copy.api("DELETE", "/api/sync")
            check(st == 200 and not v["settings"]["on"], f"off, and its files are taken out ({st})")
        finally:
            copy.stop()
        v = synced(desk)
        check([d["name"] for d in v["status"]["devices"]] == ["Lap two"], f"gone for the others ({v['status']['devices']})")

        other = v["status"]["devices"][0]["id"]
        st, v = desk.api("DELETE", f"/api/sync/devices/{other}")
        check(st == 200 and v["status"]["devices"] == [] and not (shared / other).exists(), f"another device removed ({st})")
        st, _ = desk.api("DELETE", "/api/sync/devices/..%2F..%2Fhome")
        check(st in (400, 404) and home.is_dir(), f"only a device can be removed ({st})")
        log = desk.log.read_text(errors="replace") + lap.log.read_text(errors="replace")
        check(WORDS not in log and OTHER not in log and "Lahore" not in log, "no passphrase or clip in the logs")
    finally:
        desk.stop()
        lap.stop()
    print(f"\n{len(base.PASSED)} passed, {len(base.FAILS)} failed")
    if base.FAILS:
        print(f"see {desk.log} and {lap.log}")
        sys.exit(1)
    if os.environ.get("KEEP") != "1":
        shutil.rmtree(base.WORK, ignore_errors=True)


if __name__ == "__main__":
    main()
