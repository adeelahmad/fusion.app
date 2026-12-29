"""Photographs every screen of the iPhone and iPad app in Apple's simulator, light and dark, against a real Fusion on a
copy of the HTTP fixture (invented people; never real data). Nothing is tapped: the simulator's build opens the screen
it's told to (ios/src/sim.rs), which the app a device gets doesn't have.

    ios/install.sh simulator                      (builds the app; it stops there while no simulator is open)
    cargo build --release --example try_phone     (in rust/phone, with rust/app/target as CARGO_TARGET_DIR)
    TMPDIR=$HOME/scratch/tmp python3 -I rust/tools/ios_screens.py OUT [iphone] [ipad] [light] [dark] [large] [first] [name …]

OUT gets <device>-<light or dark>-<screen>.png. Words that are no device or look name the screens to take. The devices
are photographed at the same time, each screen once it stops changing. "large" sets the largest text size (and adds
-large to the names); "first" shows the app as it first starts, paired with nothing. On another computer DRY=1 only checks that Fusion answers for each screen. The simulators it makes are called "Fusion iPhone" and
"Fusion iPad": they're kept for the next time, and `xcrun simctl delete` with that name removes them.

TRY=1 (make iphone-try) takes no pictures: it leaves both simulators open with the app paired and its keyboard on, and
the invented Fusion running behind it, to try by hand; with "iphone" or "ipad" after it, only that one. Run again, it starts afresh; `TRY=stop` stops that Fusion."""
import json
import os
import plistlib
import shutil
import signal
import socket
import struct
import subprocess
import sys
import time
import zlib
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import phone_e2e as e2e  # noqa: E402

base = e2e.base
base.WORK = Path(os.environ.get("PHONE_WORK") or base.FIXTURES / "ios-screens")
APP = base.ROOT / "ios/build/Build/Products/Debug-iphonesimulator/Fusion.app"
ID = "local.fusion.phone.simulator"
DEVICES = {"iphone": ("Fusion iPhone", "iPhone"), "ipad": ("Fusion iPad", "iPad")}


def png(path, w, h, at):
    """A picture made here, a color for each point."""
    rows = b"".join(b"\0" + bytes(c for x in range(w) for c in at(x / w, y / h)) for y in range(h))

    def part(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))
    path.write_bytes(b"\x89PNG\r\n\x1a\n" + part(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0))
                     + part(b"IDAT", zlib.compress(rows)) + part(b"IEND", b""))


def hills(shift):
    def at(x, y):
        edge = 0.55 + 0.12 * abs(((x * 3 + shift) % 2) - 1)
        if y > edge:
            return (40 + int(60 * y), 90 + int(40 * x), 70)
        return (120 + int(110 * y), 150 + int(60 * y), 235 - int(60 * y * shift % 60))
    return at


def pair(app):
    """A phone paired with this Fusion, allowed everything."""
    # (a port of its own: another Fusion on this computer has the usual one)
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as free:
        free.bind(("", 0))
        port = free.getsockname()[1]
    app.api("PUT", "/api/mesh", {"enabled": True, "port": port})
    st, a = base.until("the mesh", lambda: app.api("POST", "/api/phones/pair", {}), lambda r: r[0] == 200, 20)
    if st != 200:
        app.stop()
        raise SystemExit(f"can't pair: {a.get('error')}")
    e2e.phone(app, "pair", a["pairing"]["url"])
    st, a = app.api("GET", "/api/phones")
    app.api("PATCH", f"/api/phones/{a['phones'][0]['id']}", {"clips": True, "library": True, "change": True})


def fill(app):
    """Pair, and put something of every kind in."""
    pair(app)
    for d in ({"text": "Shehnai"}, {"text": "Tabla"}, {"kind": "snippet", "text": "14 Example Street, Lahore", "shortcut": ";addr"}):
        app.api("POST", "/api/dictionary", d)
    app.api("PUT", "/api/clips/settings", {"on": True, "days": 0, "gb": 0, "forbidden": []})
    for t in ("The kettle is on", "Meet at the station at 18:30, platform 4", "https://example.com/recipes/lentil-soup"):
        e2e.copied(app, t)
    made = base.WORK / "device"
    made.mkdir()
    e2e.passport(made / "Passport.txt", "Omar Rivers", "EX1112223", 100)
    e2e.passport(made / "Passport 2.txt", "Hana Rivers", "EX4445556", 900)
    for f in sorted(made.iterdir()):
        e2e.phone(app, "keep", str(f))
    e2e.phone(app, "send")
    # (before the pictures: their models can't be fetched here, and trying again keeps every other step waiting)
    ask = {"ReviewOf": {"part": "papers"}}
    base.until("the passports", lambda: e2e.screen(app, ask), lambda p: e2e.rows(p).count("File this passport?") > 1, 90)
    sent = set(made.iterdir())
    for i, n in enumerate(("Garden in spring", "Hills at noon", "View from the train")):
        png(made / f"{n}.png", 800, 600 if i else 1000, hills(i * 0.7 + 0.2))
    (made / "Lease for the flat.txt").write_text(
        "Lease for the flat at 12 Garden Street\n\nThe rent is 900 pounds a month, paid on the first.\n\n"
        "The tenant may keep one small animal. The landlord repairs the roof, the boiler and the windows.\n")
    (made / "Lentil soup.txt").write_text("Lentil soup\n\nTwo cups of red lentils, one onion, cumin and a lemon. Simmer for 25 minutes.\n")
    for f in sorted(set(made.iterdir()) - sent):
        e2e.phone(app, "keep", str(f))
    e2e.phone(app, "send")
    app.api("PUT", "/api/flows/ask-me", {"title": "Ask me", "triggers": ["manual"], "nodes": [
        {"id": "ok", "step": "flow.approve", "params": {"title": "Send the lease to the tenant?", "telegram": False}}]})
    app.api("POST", "/api/flows/ask-me/runs", {"scope": {"by": "ids", "ids": ["m1"]}})
    base.until("the pictures", lambda: e2e.screen(app, e2e.library("pictures")), lambda p: e2e.of(p, "Pictures"), 60)
    base.until("the documents", lambda: e2e.screen(app, e2e.library("documents")), lambda p: len(e2e.rows(p)) > 1, 60)
    base.until("the approval", lambda: e2e.screen(app, "Review"), lambda p: "Send the lease to the tenant?" in e2e.rows(p), 30)
    e2e.phone(app, "sync")

    # one passport filed, one to file, and a family
    e2e.tell(app, next(r for r in e2e.of(e2e.screen(app, ask), "Row") if "Omar" in r["detail"])["buttons"][0]["act"]["Do"]["tell"])
    p = e2e.screen(app, {"Person": {"name": "Omar Rivers"}})
    kin = next(x["act"]["Menu"]["choices"] for x in e2e.of(p, "Link") if x["label"].startswith("Add "))
    for word, name in (("Mother", "Sara"), ("Sister", "Hina")):
        e2e.tell(app, e2e.picked(next(c["act"]["Pick"] for c in kin if c["label"] == word), name))

    # put in order, and somebody to catch up with
    e2e.tell(app, e2e.of(e2e.screen(app, "Kinds"), "Link")[0]["act"]["Tell"])
    make = e2e.chips(e2e.screen(app, "Homes"))["New home"]["Menu"]["choices"]
    e2e.tell(app, e2e.typed(make[0]["act"]["Write"], "New flat"))
    e2e.tell(app, e2e.typed(make[1]["act"]["Write"], "Family"))
    for text, home, day in (("Measure the front room", "New flat", ""), ("Book the van", "New flat", "Tomorrow"), ("Ring the plumber", "", "")):
        e2e.quick(app, "todo", text=text, home=home)
        if day:
            row = next(r for r in e2e.of(e2e.screen(app, {"Todos": {"done": False}}), "Row") if r["title"] == text)
            e2e.tell(app, e2e.chosen(e2e.chosen(row["menu"], "Give it a day")["Menu"]["choices"], day)["Tell"])
    rec = next(r["act"]["Open"] for r in e2e.of(e2e.screen(app, e2e.library("recordings")), "Row"))
    can = e2e.chips(e2e.screen(app, rec))
    e2e.tell(app, e2e.picked(can["Add to a collection"]["Pick"], "Tea trips", True))
    e2e.tell(app, e2e.picked(can["Add a tag"]["Pick"], "tea house", True))
    homes = {r["title"]: r["act"]["Open"]["InHome"]["id"] for r in e2e.of(e2e.screen(app, "Homes"), "Row") if "InHome" in str(r["act"])}
    e2e.tell(app, e2e.picked(can["Home"]["Pick"], homes["Family"]))
    e2e.tell(app, e2e.typed(e2e.chips(e2e.screen(app, {"CatchUpWith": {"name": "Ali"}}))["I said I would…"]["Write"], "Lend him the tent"))


def wanted(app, word):
    """name: (the screen, what else the app is started with)."""
    def opened(page, kind):
        for b in e2e.of(page, kind):
            for x in b if isinstance(b, list) else [b]:
                if isinstance(x.get("act"), dict) and "Open" in x["act"]:
                    return x["act"]["Open"]
        return None

    tools = e2e.chips(e2e.screen(app, e2e.library()))["Sort and filter"]

    def results(tab):
        return {"Results": {"words": word, "tab": tab, "page": 1}}
    who = e2e.rows(e2e.screen(app, {"People": {"which": "Everyone", "words": ""}}))
    first = opened(e2e.screen(app, e2e.library("recordings")), "Row")
    page = e2e.screen(app, first)
    named = {"id": first["Item"]["id"], "name": first["Item"]["name"]}
    line = next(r for r in e2e.of(page, "Row") if r["said_at"] is not None)
    top = e2e.chips(page)

    def does(act):
        return {"FUSION_DO": json.dumps(act)}

    def inside(at, title):
        return next((r["act"]["Open"] for r in e2e.of(e2e.screen(app, at), "Row") if r["title"] == title), None)
    out = {
        "home": ("Home", {}),
        "home-typing": ("Home", {"FUSION_TYPE": word[:4]}),
        "results": (results("all"), {}),
        "results-end": (results("all"), {"FUSION_SCROLL": "9999"}),
        "library": (e2e.library(), {}),
        "library-end": (e2e.library(), {"FUSION_SCROLL": "9999"}),
        "recordings": (e2e.library("recordings"), {}),
        "library-tools": (e2e.library(), {"FUSION_DO": json.dumps(tools)}),
        "library-choosing": (e2e.library(), {"FUSION_DO": "\"Choose\""}),
        "library-narrowed": ({"Library": {"tab": "all", "page": 1, "day": "", "with": "sort=oldest&person=Hina"}}, {}),
        "pictures": (e2e.library("pictures"), {}),
        "documents": (e2e.library("documents"), {}),
        "recording": (opened(e2e.screen(app, e2e.library("recordings")), "Row"), {}),
        "recording-end": (opened(e2e.screen(app, e2e.library("recordings")), "Row"), {"FUSION_SCROLL": "9999"}),
        "picture": (opened(e2e.screen(app, e2e.library("pictures")), "Pictures"), {}),
        "document": (opened(e2e.screen(app, e2e.library("documents")), "Row"), {}),
        "capture": ("Capture", {}),
        "capture-link": ("Capture", {"FUSION_DO": "\"Link\""}),
        "capture-record": ("Capture", {"FUSION_DO": "\"Record\""}),
        "talk": ("Home", {"FUSION_DO": "\"Talk\""}),
        "talk-asked": ("Home", {"FUSION_DO": "\"Talk\"", "FUSION_TYPE": "What did we say about the tea?"}),
        "people": ({"People": {"which": "Everyone", "words": ""}}, {}),
        "people-to-name": ({"People": {"which": "ToName", "words": ""}}, {}),
        "people-voices": ({"People": {"which": "Voices", "words": ""}}, {}),
        "person": ({"Person": {"name": who[0]}} if who else None, {}),
        "review": ("Review", {}),
        "alerts": ("Alerts", {}),
        "more": ("More", {}),
        "dictionary": ("Dictionary", {}),
        "dictionary-new": ("Dictionary", {"FUSION_DO": "add"}),
        "copy": ("Copy", {}),
        "set-up": ("SetUp", {}),
        "recording-playing": (first, does({"Hear": {**named, "at": line["said_at"] + 1}})),
        "recording-line": (first, does({"Menu": {"title": line["title"], "choices": line["menu"]}})),
        "recording-correct": (first, does(e2e.chosen(line["menu"], "Correct the words"))),
        "recording-tag": (first, does(top["Add a tag"])),
        "recording-written": ({"Written": named}, {}),
        "review-homes": ({"ReviewOf": {"part": "homes"}}, {}),
        "review-names": ({"ReviewOf": {"part": "names"}}, {}),
        "homes": ("Homes", {}),
        "in-home": (inside("Homes", "Family"), {}),
        "todos": ({"Todos": {"done": False}}, {}),
        "in-project": (inside("Homes", "New flat"), {}),
        "collections": ("Collections", {}),
        "collection": (inside("Collections", "Tea trips"), {}),
        "tags": ("Tags", {}),
        "kinds": ("Kinds", {}),
        "topics": ({"Topics": {"of": "", "words": ""}}, {}),
        "topic": (opened(e2e.screen(app, {"Topics": {"of": "Location", "words": ""}}), "Row"), {}),
        "day": ({"Day": {"from": 0, "to": 0}}, {}),
        "catch-up": ("CatchUp", {}),
        "catch-up-with": ({"CatchUpWith": {"name": "Ali"}}, {}),
        "papers": ({"Papers": {"person": "", "section": ""}}, {}),
        "paper": (opened({"blocks": [b for b in e2e.screen(app, {"Papers": {"person": "Omar Rivers", "section": ""}})["blocks"]]}, "Row"), {}),
        "person-family": ({"Person": {"name": "Omar Rivers"}}, {}),
        "family": ("Family", {}),
        "place-teach": ({"Place": {"id": "teach"}}, {}),
        "place-settings": ({"Place": {"id": "settings"}}, {}),
        "ideas": ("Ideas", {}),
        "clipboard": ({"Clips": {"words": ""}}, {}),
    }
    return {k: v for k, v in out.items() if v[0]}


def sim(*words, check=True, limit=240, **kw):
    """One simctl call; one that hangs is tried once more."""
    for last in (False, True):
        try:
            r = subprocess.run(["xcrun", "simctl", *words], capture_output=True, text=True, timeout=limit, **kw)
            break
        except subprocess.TimeoutExpired:
            if last:
                raise SystemExit(f"simctl {words[0]} didn't answer in {limit} s: shut the simulator down and try again")
    if check and r.returncode:
        raise SystemExit(f"simctl {' '.join(words[:2])}: {r.stderr.strip()}")
    return r.stdout


def start(at):
    """Started, with the Simulator app open behind other windows: macOS holds back a simulator that no window shows."""
    subprocess.run(["open", "-g", "-a", "Simulator"], check=False)
    sim("bootstatus", at, "-b", limit=900)


def simulator(name, kind):
    """Its id, made if it isn't there: the newest plain device of its kind on the newest iOS."""
    for all_ in json.loads(sim("list", "devices", "available", "-j"))["devices"].values():
        for d in all_:
            if d["name"] == name:
                return d["udid"]
    systems = [r for r in json.loads(sim("list", "runtimes", "-j"))["runtimes"] if r["isAvailable"] and r["platform"] == "iOS"]
    if not systems:
        raise SystemExit("Xcode has no iOS simulator. Get it with: xcodebuild -downloadPlatform iOS")
    newest = max(systems, key=lambda r: [int(n) for n in r["version"].split(".")])
    types = [t for t in newest["supportedDeviceTypes"] if t["productFamily"] == kind]
    plain = [t for t in types if ("Pro" in t["name"] and "Max" not in t["name"])] or types
    return sim("create", name, plain[0]["identifier"], newest["identifier"]).strip()


def keyboard_on(at):
    """Fusion's keyboard among the simulator's, first; read as the simulator starts."""
    sim("shutdown", at, check=False, limit=180)
    start(at)
    sim("spawn", at, "defaults", "write", "-g", "AppleKeyboards", "-array", *KEYBOARDS)
    sim("shutdown", at, limit=180)


def allow_this_computer():
    """The simulator reaches Fusion at this computer's own address, over plain HTTP: allowed in this copy only."""
    for p in (APP, *(APP / "PlugIns").glob("*.appex")):
        f = p / "Info.plist"
        d = plistlib.loads(f.read_bytes())
        if "NSAppTransportSecurity" not in d:  # (the widgets: they never ask the network)
            continue
        d["NSAppTransportSecurity"]["NSAllowsArbitraryLoads"] = True
        d["NSAppTransportSecurity"].pop("NSExceptionDomains", None)
        f.write_bytes(plistlib.dumps(d, fmt=plistlib.FMT_BINARY))


def settled(at, f, least, most=20):
    """Photograph the screen once three pictures in a row are the same; one that keeps moving (a cursor, a clock), at `most`."""
    start, before, same = time.time(), None, 0
    time.sleep(least)
    while True:
        sim("io", at, "screenshot", str(f))
        now = f.read_bytes()
        same = same + 1 if now == before else 0
        if same == 2 or time.time() - start > most:
            return
        before = now
        time.sleep(0.6)


def forget(at):
    """Empty the folder the app and its keyboard share, so an earlier run's words don't show up twice. Not an
    uninstall: that would turn the keyboard's Full Access off."""
    for line in (sim("get_app_container", at, ID, "groups", check=False) or "").splitlines():
        group, _, folder = line.partition("\t")
        if group == f"group.{ID}" and "CoreSimulator" in folder:
            for f in Path(folder).iterdir():
                if f.is_file() and not f.name.startswith("."):
                    f.unlink()


def account_env(app):
    """What the simulator's build is told, to be paired with this Fusion."""
    account = json.loads((base.WORK / "phone/account.json").read_text())
    account["addresses"] = [f"http://127.0.0.1:{app.port}"]
    return {"SIMCTL_CHILD_FUSION_ACCOUNT": json.dumps(account),
            "SIMCTL_CHILD_FUSION_TOKEN": (base.WORK / "phone/token").read_text()}


def take(app, screens, out, devices, looks, large=False, first=False):
    known = {} if first else account_env(app)
    allow_this_computer()

    def device(d):
        at = simulator(*DEVICES[d])
        sim("status_bar", at, "override", "--time", "9:41", "--batteryState", "charged", "--batteryLevel", "100", "--wifiBars", "3")
        if first:
            sim("uninstall", at, ID, check=False)
        sim("terminate", at, ID, check=False)
        forget(at)
        sim("install", at, str(APP))
        for what in ("microphone", "photos"):
            sim("privacy", at, "grant", what, ID, check=False)
        sim("ui", at, "content_size", "accessibility-extra-extra-extra-large" if large else "large")
        try:
            for look in looks:
                sim("ui", at, "appearance", look)
                for name, (go, more) in screens.items():
                    env = {**os.environ, **known, **{f"SIMCTL_CHILD_{k}": v for k, v in more.items()}}
                    if go:
                        env["SIMCTL_CHILD_FUSION_OPEN"] = json.dumps(go)
                    sim("launch", "--terminate-running-process", at, ID, env=env, limit=180)
                    f = out / f"{d}-{look}-{name}{'-large' if large else ''}.png"
                    # (the hook types, presses and scrolls 3 s after the start)
                    settled(at, f, 6 if more else 4)
                    running = any(ID in x and x.split()[0].isdigit() for x in sim("spawn", at, "launchctl", "list").splitlines())
                    base.check(running and f.is_file(), f"{f.name}{'' if running else ': the app stopped'}")
        finally:
            sim("ui", at, "content_size", "large")
    with ThreadPoolExecutor(len(devices)) as pool:
        list(pool.map(device, devices))


TRY = Path.home() / "scratch/fusion-try"
TRY_PORT = 18790
KEYBOARDS = (f"{ID}.keyboard", "en_US@sw=QWERTY;hw=Automatic", "emoji@sw=Emoji")


def stop_try():
    """Stop the Fusion an earlier try left running: only the one started here, by its number and its command."""
    f = TRY / "pid"
    pid = f.read_text().strip() if f.is_file() else ""
    if not pid.isdigit():
        return
    said = subprocess.run(["ps", "-p", pid, "-o", "command="], capture_output=True, text=True).stdout
    if f"{base.RUST} api --port {TRY_PORT}" in said:
        os.kill(int(pid), signal.SIGINT)
        base.until("the earlier try to stop", lambda: subprocess.run(["ps", "-p", pid], capture_output=True).returncode, bool, 60)
    f.unlink()


class Stays(base.App):
    """Fusion on a port of its own, which goes on after this script (and its terminal) ends."""

    def start(self):
        self.port = TRY_PORT
        run = subprocess.Popen

        def apart(*a, **kw):
            return run(*a, stdin=subprocess.DEVNULL, start_new_session=True, **kw)
        base.subprocess.Popen = apart
        try:
            super().start()
        finally:
            base.subprocess.Popen = run
            if self.proc:
                (TRY / "pid").write_text(str(self.proc.pid))


def set_up_to_try(app, devices):
    known = account_env(app)
    allow_this_computer()
    for d in devices:
        name = DEVICES[d][0]
        at = simulator(*DEVICES[d])
        sim("status_bar", at, "clear")
        sim("ui", at, "appearance", "light")
        sim("ui", at, "content_size", "large")
        sim("terminate", at, ID, check=False)
        forget(at)
        sim("install", at, str(APP))
        for what in ("microphone", "photos"):
            sim("privacy", at, "grant", what, ID, check=False)
        # paired once with what the hook is told, then opened as a person would: the pairing is kept on the device
        sim("launch", "--terminate-running-process", at, ID, env={**os.environ, **known}, limit=180)
        time.sleep(4)
        sim("launch", "--terminate-running-process", at, ID, limit=180)
        print(f"{name} is ready.")


def main():
    dry, by_hand = os.environ.get("DRY") == "1", os.environ.get("TRY")
    if by_hand == "stop":
        return stop_try()
    if len(sys.argv) < 2 and not by_hand:
        raise SystemExit(__doc__)
    out = TRY if by_hand else Path(sys.argv[1]).resolve()
    names = sys.argv[1 if by_hand else 2:]
    for f in (base.RUST, e2e.PHONE, *(() if dry else (APP,))):
        if not f.exists():
            raise SystemExit(f"build it first: {f}")
    devices = [d for d in DEVICES if d in names] or list(DEVICES)
    if not dry:
        # started one by one, and before Fusion: each start is heavy
        for d in devices:
            at = simulator(*DEVICES[d])
            if by_hand:
                keyboard_on(at)
            start(at)
        if by_hand:
            subprocess.run(["open", "-a", "Simulator"], check=True)
            base.WORK = TRY
    stop_try()  # (it's what the simulators are paired with, and they're paired anew)
    shutil.rmtree(base.WORK, ignore_errors=True)
    base.WORK.mkdir(parents=True)
    out.mkdir(parents=True, exist_ok=True)
    home, env = base.make_home()
    con = e2e.sqlite3.connect(home / "pytts.db")
    words = con.execute("SELECT text FROM segments WHERE length(text) > 20 LIMIT 1").fetchone()[0].split()
    con.close()
    # nothing is fetched: the local models would keep the processors from the simulators
    env.update(dict.fromkeys(("HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY"), "http://127.0.0.1:9"))
    app = (Stays if by_hand else base.App)(env, home)
    app.start()
    if by_hand:
        fill(app)
        set_up_to_try(app, devices)
        return print("Try Fusion in the Simulator: everything in it is invented. It goes on until you restart the Mac or run "
                     "this with TRY=stop.")
    try:
        # (as it first starts, the app is paired with nothing and asks for nothing)
        first = "first" in names
        screens = {}
        if not first:
            fill(app)
            screens = wanted(app, max((w.strip(".,?!") for w in words), key=len))
        picked = {k: v for k, v in screens.items() if k in names}
        if first:
            picked = {"first": (None, {}), "first-home": ("Home", {}), "first-library": (e2e.library(), {})}
        if dry:
            for name, (go, _) in screens.items():
                p = e2e.screen(app, go)
                (out / f"{name}.json").write_text(json.dumps(p, indent=1))
                base.check("error" not in p, f"{name}: {p.get('error') or e2e.kinds(p)}")
        else:
            take(app, picked or screens, out, devices,
                 [x for x in ("light", "dark") if x in names] or ["light", "dark"], "large" in names, first)
    finally:
        app.stop()
    print(f"\n{len(base.PASSED)} passed, {len(base.FAILS)} failed: {out}")
    if os.environ.get("KEEP") != "1":
        shutil.rmtree(base.WORK, ignore_errors=True)
    sys.exit(1 if base.FAILS else 0)


if __name__ == "__main__":
    main()
