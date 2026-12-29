"""Tries the Apple Watch app in Apple's simulators: a Watch paired with an iPhone, that one paired with a real Fusion on a
copy of the HTTP fixture (invented people; never real data). Each screen is opened, asked something and photographed, and
Fusion is asked whether what the Watch did arrived. Nothing is tapped: the simulator's build does what it's told
(`Tried` in ios/watch/FusionWatch.swift), which the app a Watch gets doesn't have.

    xcodebuild -downloadPlatform watchOS          (once)
    ios/install.sh build
    cargo build --release --example try_phone     (in rust/phone, with rust/app/target as CARGO_TARGET_DIR)
    TMPDIR=$HOME/scratch/tmp python3 -I rust/tools/watch_screens.py OUT [name …]

OUT gets watch-<screen>.png. On another computer DRY=1 only checks what the Watch would be answered. The simulators it
makes are called "Fusion iPhone" (rust/tools/ios_screens.py's) and "Fusion Watch"; both are shut down at the end, and
`xcrun simctl delete` with that name removes one."""
import json
import os
import shutil
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import catch_up_e2e as talks  # noqa: E402  (before ios_screens, which sets the work folder)
import ios_screens as ios  # noqa: E402

base, e2e, sim = ios.base, ios.e2e, ios.sim
base.WORK = Path(os.environ.get("PHONE_WORK") or base.FIXTURES / "watch-screens")
WATCH = ios.APP / "Watch/FusionWatch.app"
ID = f"{ios.ID}.watch"
FLAT, VAN, RING, NOTE = "Measure the front room", "Book the van", "Call John", "The spare key is with Foo"
ASKED = "rent for the flat"
TALKS = [
    (3, "Tea with Foo", [("Foo", "It was good to see everyone on Sunday."),
                         ("John", "It was. I'll send you the photos from Sunday tomorrow."),
                         ("Foo", "Lovely. And I'll bring your drill back next week.")]),
    (6, "Call with Bar", [("Bar", "I have an interview at the library on " + talks.ahead(4) + "."), ("John", "How are you feeling about it?")]),
]


def fill(app):
    ios.pair(app)
    e2e.phone(app, "sync")
    e2e.quick(app, "home", kind="project", name="New flat")
    e2e.quick(app, "note", text="The rent for the flat is due on the first of the month. Pay it to Bar.")
    e2e.phone(app, "send")
    for text, home in ((FLAT, "New flat"), (RING, "")):
        e2e.quick(app, "todo", text=text, home=home)
    e2e.phone(app, "send")
    app.api("PUT", "/api/flows/ask-me", {"title": "Ask me", "triggers": ["manual"], "nodes": [
        {"id": "ok", "step": "flow.approve", "params": {"title": "Send the lease to Bar?", "telegram": False}}]})
    app.api("POST", "/api/flows/ask-me/runs", {"scope": {"by": "ids", "ids": ["m1"]}})
    base.until("the note", lambda: e2e.quick(app, "ask", words=ASKED), lambda a: "due on the first" in json.dumps(a), 60)
    app.api("POST", "/api/catch-up/read", {})
    base.until("the conversations", lambda: e2e.quick(app, "catch_up"), lambda a: a["ok"] and a["things"], 60)
    base.until("the approval", lambda: e2e.quick(app, "waiting"), lambda a: "Send the lease to Bar?" in json.dumps(a), 30)


def todos(app, done=False):
    return e2e.rows(e2e.screen(app, {"Todos": {"done": done}}))


def screens(app):
    """(name, what the Watch app is started with, what must then be so in Fusion)."""
    def waits():
        return "Send the lease to Bar?" in json.dumps(e2e.quick(app, "waiting"))
    return [
        ("home", {}, None),
        ("ask", {"OPEN": "ask", "WORDS": ASKED}, None),
        ("todos", {"OPEN": "todos"}, None),
        ("add", {"OPEN": "add", "WHAT": "To-do", "HOME": "New flat", "WORDS": VAN, "DO": "1"}, lambda: VAN in todos(app)),
        ("add-note", {"OPEN": "add", "WHAT": "Note", "WORDS": NOTE, "DO": "1"},
         lambda: NOTE in json.dumps(e2e.quick(app, "search", words="spare key"))),
        ("add-project", {"OPEN": "add", "WHAT": "Project", "WORDS": "Garden", "DO": "1"},
         lambda: "Garden" in e2e.rows(e2e.screen(app, "Homes"))),
        ("tick", {"OPEN": "todos", "DO": "1"}, lambda: len(todos(app, True)) > 0),
        ("waiting", {"OPEN": "waiting"}, None),
        ("approve", {"OPEN": "waiting", "DO": "approve"}, lambda: not waits()),
        ("catch-up", {"OPEN": "catch-up"}, None),
        ("record", {"OPEN": "record"}, None),
    ]


def watch():
    """The Watch simulator's id, made if it isn't there: the newest plain one on the newest watchOS."""
    for all_ in json.loads(sim("list", "devices", "available", "-j"))["devices"].values():
        for d in all_:
            if d["name"] == "Fusion Watch":
                return d["udid"]
    systems = [r for r in json.loads(sim("list", "runtimes", "-j"))["runtimes"] if r["isAvailable"] and r["platform"] == "watchOS"]
    if not systems:
        raise SystemExit("Xcode has no watchOS simulator. Get it with: xcodebuild -downloadPlatform watchOS")
    newest = max(systems, key=lambda r: [int(n) for n in r["version"].split(".")])
    types = newest["supportedDeviceTypes"]
    plain = [t for t in types if "Series" in t["name"]] or types
    return sim("create", "Fusion Watch", plain[-1]["identifier"], newest["identifier"]).strip()


def paired(w, p):
    """The two simulators as one person's: a pair of them, the one in use."""
    pairs = json.loads(sim("list", "pairs", "-j"))["pairs"]
    has = next((k for k, v in pairs.items() if v["watch"]["udid"] == w and v["phone"]["udid"] == p), None)
    pair = has or sim("pair", w, p).strip()
    sim("pair_activate", pair, check=False)  # (it's an error when it's the one in use)
    return pair


def connected(pair):
    return "connected" in json.loads(sim("list", "pairs", "-j"))["pairs"][pair]["state"].replace("disconnected", "")


def main():
    dry = os.environ.get("DRY") == "1"
    if len(sys.argv) < 2:
        raise SystemExit(__doc__)
    out, names = Path(sys.argv[1]).resolve(), sys.argv[2:]
    for f in (base.RUST, e2e.PHONE, *(() if dry else (WATCH,))):
        if not f.exists():
            raise SystemExit(f"build it first: {f}")
    w = p = pair = None
    if not dry:
        w, p = watch(), ios.simulator(*ios.DEVICES["iphone"])
        pair = paired(w, p)
        for at in (p, w):
            ios.start(at)
    shutil.rmtree(base.WORK, ignore_errors=True)
    base.WORK.mkdir(parents=True)
    out.mkdir(parents=True, exist_ok=True)
    home, env = base.make_home()
    con = e2e.sqlite3.connect(home / "pytts.db")
    with con:
        for n, (days, title, lines) in enumerate(TALKS):
            talks.add_talk(con, base.WORK / "media", 900 + n, days, title, lines)
    con.close()
    with open(home / "config.yml", "a") as f:
        f.write("\ngraph_owner_names: [John]\n")
    env.update(dict.fromkeys(("HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY"), "http://127.0.0.1:9"))
    app = base.App(env, home)
    app.start()
    try:
        fill(app)
        if dry:
            for do, more in (("ask", {"words": ASKED}), ("todos", {}), ("waiting", {}), ("catch_up", {})):
                a = e2e.quick(app, do, **more)
                (out / f"{do}.json").write_text(json.dumps(a, indent=1))
                base.check(a["ok"] and a["say"] and (do not in ("todos", "waiting") or a["things"][0]["decide"]), f"{do}: {a['say'][:100]}")
            return finish(out)
        ios.allow_this_computer()
        sim("terminate", p, ios.ID, check=False)
        sim("install", p, str(ios.APP))
        sim("install", w, str(WATCH))
        sim("launch", "--terminate-running-process", p, ios.ID, env={**os.environ, **ios.account_env(app)}, limit=180)
        base.until("the Watch and the iPhone to meet", lambda: connected(pair), bool, 120)
        for name, told, so in screens(app):
            if names and name not in names:
                continue
            env = {**os.environ, **{f"SIMCTL_CHILD_FUSION_{k}": v for k, v in told.items()}}
            sim("launch", "--terminate-running-process", w, ID, env=env, limit=180)
            f = out / f"watch-{name}.png"
            # (an answer may take the iPhone's 24 s, and more as the simulators start)
            ios.settled(w, f, 5, 45)
            on = any(ID in x and x.split()[0].isdigit() for x in sim("spawn", w, "launchctl", "list").splitlines())
            base.check(on and f.is_file(), f"{f.name}{'' if on else ': the app stopped'}")
            if so:
                base.check(base.until(f"{name} in Fusion", so, bool, 20), f"{name}: Fusion has it")
                # (the first picture may be from before Fusion had it)
                ios.settled(w, f, 5, 30)
    finally:
        app.stop()
        for at in (w, p):
            if at:
                sim("shutdown", at, check=False)
    finish(out)


def finish(out):
    print(f"\n{len(base.PASSED)} passed, {len(base.FAILS)} failed: {out}")
    if os.environ.get("KEEP") != "1":
        shutil.rmtree(base.WORK, ignore_errors=True)
    sys.exit(1 if base.FAILS else 0)


if __name__ == "__main__":
    main()
