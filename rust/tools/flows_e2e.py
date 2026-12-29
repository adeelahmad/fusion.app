"""Flows on the canvas and their runs (plan P5, 2026-12-02), end to end with the real app (rust/app/target/release/fusion)
on a copy of the fixture's home, its recordings' paths pointed at copies of the fixture's media. In headless Chrome
(python3's Playwright):

- the built-in flow opens read-only (no step list, no Save, steps neither movable nor connectable, the watcher's
  numbers on its steps), and Make a copy gives an editable copy (off, named without "pipeline");
- a new flow is made on the canvas from the step list; a connection of the wrong type (Probe's Facts into Inspect's
  File input) is refused, the hint under the pointer saying why, and no connection is made; the right ones are;
- it's saved (version 1), changed and saved again (version 2), and version 1 is opened from Versions, read-only;
- it's run over everything (a dry run first); the run is paused, an item is approved and one rejected, it's resumed,
  cancelled, and retried until it's done;
- no errors on any page.

The run needs time to be caught: flows.json gives the file-and-network lane one item at a time, and a stand-in ffprobe
first on the app's PATH waits as long as <work>/shim/delay says before running the real one. No built-in step is a
review step yet (route/review/note are "new" in the plan's §12), so while the run is paused the test turns two of its
ready items into waiting ones in flows.db, as a review step would, to drive Approve and Reject.

Run after `npm --prefix web run build` and `cargo build --release` in rust/app:
    python3 rust/tools/flows_e2e.py
Its work is rust/app/target/flows-e2e (or FLOWS_E2E_WORK), removed at the end unless KEEP=1; screenshots go to
FLOWS_E2E_SHOTS (else the work's shots/)."""
import json
import os
import re
import shutil
import signal
import socket
import sqlite3
import subprocess
import sys
import time
import urllib.error
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
CHROME = os.environ.get("CHROME") or ("/usr/bin/google-chrome" if sys.platform != "darwin" else
                                       "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome")


def built(release):
    """The app as built: fusion (ADR-026), else pytts (a build from before the rename)."""
    for name in ("fusion", "pytts"):
        if (release / name).is_file():
            return release / name
    return release / "fusion"


RUST = built(ROOT / "rust/app/target/release")
WORK = Path(os.environ.get("FLOWS_E2E_WORK") or ROOT / "rust/app/target/flows-e2e")
SHOTS = Path(os.environ.get("FLOWS_E2E_SHOTS") or WORK / "shots")
OPEN = urllib.request.build_opener(urllib.request.ProxyHandler({}))
FAILS = []
PASSED = []
FLOW = "probe-everything"


def check(ok, what):
    print(("PASS " if ok else "FAIL ") + what, flush=True)
    (PASSED if ok else FAILS).append(what)
    return ok


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def http(method, url, body=None, headers=None):
    data = None if body is None else json.dumps(body).encode()
    req = urllib.request.Request(url, data=data, method=method, headers=dict(headers or {}))
    if data is not None:
        req.add_header("Content-Type", "application/json")
    try:
        with OPEN.open(req, timeout=60) as r:
            return r.status, r.read().decode()
    except urllib.error.HTTPError as e:
        return e.code, e.read().decode()
    except (urllib.error.URLError, ConnectionError) as e:
        return 0, str(e)


def jload(text):
    try:
        return json.loads(text)
    except ValueError:
        return {}


def until(what, get, ok, seconds=60, every=0.25):
    """The first answer of get() that ok() takes (None: it never came, and a FAIL says so)."""
    end = time.time() + seconds
    v = None
    while time.time() < end:
        v = get()
        if ok(v):
            return v
        time.sleep(every)
    check(False, f"{what} (waited {seconds}s; last: {str(v)[:300]})")
    return None


class App:
    def __init__(self, env):
        self.env, self.port, self.proc, self.token = env, free_port(), None, ""

    def start(self):
        self.proc = subprocess.Popen([str(RUST), "api", "--port", str(self.port)], env=self.env, cwd=str(WORK),
                                     stdout=open(WORK / "app.log", "a"), stderr=subprocess.STDOUT)
        tok = WORK / "home" / "web.token"
        for _ in range(300):
            time.sleep(0.1)
            if tok.is_file():
                self.token = tok.read_text().strip()
                if self.api("GET", "/api/info")[0] == 200:
                    return
        raise SystemExit("the app didn't start: see app.log")

    def api(self, method, path, body=None):
        status, text = http(method, f"http://127.0.0.1:{self.port}{path}", body,
                            {"Authorization": f"Bearer {self.token}", "X-Fusion": "1"})
        return status, jload(text)

    def stop(self):
        self.proc.send_signal(signal.SIGINT)
        try:
            self.proc.wait(timeout=60)
        except subprocess.TimeoutExpired:
            self.proc.kill()
            self.proc.wait()


def setup():
    """The fixture's home and media, copied; flows.json with one file-and-network item at a time; the stand-in ffprobe."""
    shutil.rmtree(WORK, ignore_errors=True)
    WORK.mkdir(parents=True)
    home = WORK / "home"
    shutil.copytree(ROOT / "rust/fixture/home", home, ignore=shutil.ignore_patterns("logs", "web.token"))
    media = WORK / "media"
    media.mkdir()
    for f in (ROOT / "rust/fixture/media").iterdir():
        if f.suffix in (".wav", ".mp3"):
            shutil.copy(f, media / f.name)
    con = sqlite3.connect(home / "pytts.db")
    with con:
        for mid, path in con.execute("SELECT id, path FROM media").fetchall():
            con.execute("UPDATE media SET path = ?, dir = ? WHERE id = ?", (str(media / Path(path).name), str(media), mid))
    con.close()
    (home / "flows.json").write_text(json.dumps({"classes": {"io": 1}}) + "\n")
    real = shutil.which("ffprobe")
    if not real:
        raise SystemExit("ffprobe is needed (it comes with ffmpeg)")
    shim = WORK / "shim"
    shim.mkdir()
    (shim / "delay").write_text("0")
    probe = shim / "ffprobe"
    probe.write_text(f"#!/bin/sh\n# flows_e2e's stand-in: waits as long as delay says, then the real ffprobe\n"
                     f"sleep \"$(cat '{shim}/delay' 2>/dev/null || echo 0)\"\nexec '{real}' \"$@\"\n")
    probe.chmod(0o755)
    env = {k: v for k, v in os.environ.items() if not k.startswith(("PYTTS_", "FUSION_"))} | {"FUSION_EASE": "off"}
    env.update(PYTTS_HOME=str(home), TZ="UTC", LANG="C.UTF-8", NO_PROXY="127.0.0.1,localhost",
               PATH=f"{shim}:{os.environ.get('PATH', '')}")
    return env


def api_part(app):
    status, d = app.api("GET", "/api/flows")
    check(status == 200 and d.get("runner") is True, f"the flow engine runs ({status})")
    builtin = {f["id"]: f for f in d.get("flows", []) if f.get("builtin")}
    # (P8 added the first dataset's flow, dataset-work-tech, beside it)
    check("transcription" in builtin and builtin["transcription"].get("read_only") and builtin["transcription"].get("runs_by") == "watcher",
          "the built-in flow is listed, read-only")
    status, s = app.api("GET", "/api/flows/steps")
    kinds = {x["kind"] for x in s.get("steps", [])}
    check({"meta.probe", "files.inspect", "source.watched_folders"} <= kinds, f"the steps the test uses are there ({len(kinds)})")


def run_of(app, run):
    return app.api("GET", f"/api/flows/runs/{run}")[1].get("run") or {}


def items_of(app, run, state=None):
    q = f"?limit=1000{'&state=' + state if state else ''}"
    return app.api("GET", f"/api/flows/runs/{run}/items{q}")[1].get("items") or []


def to_waiting(run, node, n):
    """While the run is paused: n of its ready items of `node` wait for approval, as a review step's would."""
    con = sqlite3.connect(WORK / "home/flows.db", timeout=10)
    with con:
        ids = [r[0] for r in con.execute("SELECT id FROM items WHERE run_id = ? AND node = ? AND state = 'ready' ORDER BY id LIMIT ?",
                                         (run, node, n))]
        for i in ids:
            con.execute("UPDATE items SET state = 'waiting', updated = updated WHERE id = ? AND state = 'ready'", (i,))
    con.close()
    return ids


def page_part(app, env):
    try:
        from playwright.sync_api import sync_playwright
    except ImportError:
        check(False, "Playwright for this Python (pip install playwright)")
        return
    port = free_port()
    web = subprocess.Popen([str(RUST), "ui", "--port", str(port), "--api", f"http://127.0.0.1:{app.port}"], env=env,
                           cwd=str(WORK), stdout=open(WORK / "ui.log", "a"), stderr=subprocess.STDOUT)
    SHOTS.mkdir(parents=True, exist_ok=True)
    base = f"http://127.0.0.1:{port}"
    try:
        until("the web app answers", lambda: http("GET", base + "/")[0], lambda s: s == 200, 30)
        with sync_playwright() as p:
            b = p.chromium.launch(executable_path=CHROME,
                                  args=["--no-sandbox", "--disable-gpu", "--no-proxy-server"])
            page = b.new_page(viewport={"width": 1500, "height": 1000})
            errors = []
            page.on("pageerror", lambda e: errors.append(str(e)))
            page.on("console", lambda m: m.type == "error" and errors.append("console: " + m.text))
            page.on("dialog", lambda d: d.accept())
            page.goto(f"{base}/?token={app.token}", wait_until="networkidle")
            builtin_part(page, base, app)
            run = editor_part(page, base, app)
            if run:
                run_part(page, base, app, run)
            check(not errors, f"no errors on the pages ({errors[:4]})")
            b.close()
    finally:
        web.send_signal(signal.SIGINT)
        try:
            web.wait(timeout=30)
        except subprocess.TimeoutExpired:
            web.kill()


def shot(page, name, full=False):
    page.screenshot(path=str(SHOTS / f"{name}.png"), full_page=full)


def builtin_part(page, base, app):
    page.goto(f"{base}/flows", wait_until="networkidle")
    row = page.get_by_role("button", name="Transcription", exact=True)
    row.first.wait_for(timeout=20000)
    row.first.click()
    card = page.get_by_text("Built-in workflow", exact=True)
    card.first.wait_for(timeout=20000)
    check(row.count() == 1 and card.count() == 1 and page.get_by_role("link", name="Its page").count() == 1,
          "Workflows lists the built-in one, and its card says it's built in and links to its page")
    check(page.get_by_text("pipeline").count() == 0, "no 'pipeline' on the Workflows page")
    shot(page, "flows-list")
    page.goto(f"{base}/flows/transcription", wait_until="networkidle")
    page.locator(".react-flow__node").first.wait_for(timeout=20000)
    page.wait_for_timeout(600)
    nodes = page.locator(".react-flow__node")
    check(nodes.count() == 7, f"the built-in flow's seven steps are drawn ({nodes.count()})")
    check(page.get_by_text("Built in and read-only.").count() == 1, "it says it's built in and read-only")
    check(page.locator("aside[aria-label='Steps you can add']").count() == 0, "no step list to add from")
    check(page.get_by_role("button", name="Save", exact=True).count() == 0, "no Save")
    check(page.locator(".react-flow__node.draggable").count() == 0, "its steps can't be moved")
    check(page.locator(".react-flow__handle.connectable").count() == 0, "its ports can't be connected")
    check(page.get_by_text("it isn’t running now, so there are no numbers").count() == 1
          and page.locator(".fu-liveline", has_text="Runs by itself after each transcription").count() == 5,
          "the watcher's word: not running (no numbers), and the five steps that run by themselves say so")
    check(page.get_by_text("pipeline").count() == 0, "no 'pipeline' on its page")
    shot(page, "builtin-readonly")
    # dragging a step pans the view, but doesn't move the step within the flow (its own place stays)
    first = page.locator(".react-flow__node[data-id='transcribe']")
    place = lambda: first.evaluate("n => n.style.transform")
    before, box = place(), first.bounding_box()
    page.mouse.move(box["x"] + 60, box["y"] + 20)
    page.mouse.down()
    page.mouse.move(box["x"] + 260, box["y"] + 140, steps=8)
    page.mouse.up()
    check(place() == before, f"a drag leaves its step where it was in the flow ({before})")
    page.get_by_role("button", name="Make a copy").first.click()
    page.wait_for_url(re.compile(r"/(flows|workflows)/transcription-copy(/edit)?$"), timeout=20000)
    page.locator("aside[aria-label='Steps you can add']").wait_for(timeout=20000)
    status, c = app.api("GET", "/api/flows/transcription-copy")
    f = c.get("flow") or {}
    check(status == 200 and f.get("enabled") is False and len(f.get("nodes", [])) == 7 and not c.get("read_only"),
          f"Make a copy: an editable copy, off, with the seven steps ({status})")
    check(f.get("title") == "Transcription (copy)", f"the copy's name has no 'pipeline' ({f.get('title')!r})")
    check(page.locator(".react-flow__node.draggable").count() == 7 and page.get_by_role("button", name="Save", exact=True).count() == 1,
          "the copy opens editable")


def handle(page, node, port, kind):
    return page.locator(f".react-flow__node[data-id='{node}'] .react-flow__handle.{kind}[data-handleid='{port}']")


def center(loc):
    b = loc.bounding_box()
    return b["x"] + b["width"] / 2, b["y"] + b["height"] / 2


def connect(page, a, b, hold=None):
    """Drags from one port to another; hold() runs while the pointer is over the second."""
    x1, y1 = center(a)
    x2, y2 = center(b)
    page.mouse.move(x1, y1)
    page.mouse.down()
    page.mouse.move((x1 + x2) / 2, (y1 + y2) / 2 + 30, steps=6)
    page.mouse.move(x2, y2, steps=10)
    page.wait_for_timeout(250)
    got = hold() if hold else None
    page.mouse.up()
    page.wait_for_timeout(250)
    return got


def editor_part(page, base, app):
    page.goto(f"{base}/flows", wait_until="networkidle")
    page.get_by_role("button", name="New workflow", exact=True).click()
    page.get_by_label("Name", exact=True).fill("Probe everything")
    page.get_by_role("button", name="Open the canvas").click()
    page.wait_for_url(re.compile(rf"/workflows/{FLOW}/edit\?"), timeout=20000)
    page.locator("aside[aria-label='Steps you can add']").wait_for(timeout=20000)
    for name in ("Watched folders", "Probe (ffprobe)", "Inspect the file"):
        page.get_by_role("button", name=f"Add {name}").click()
        page.wait_for_timeout(350)
    page.wait_for_timeout(500)
    ids = page.locator(".react-flow__node").evaluate_all("ns => ns.map(n => n.dataset.id)")
    check(ids == ["watched_folders", "probe", "inspect"], f"three steps added from the list ({ids})")
    # the wrong connection: Probe's facts (Facts) into Inspect's file (File)
    hint = connect(page, handle(page, "probe", "facts", "source"), handle(page, "inspect", "file", "target"),
                   hold=lambda: (shot(page, "refused-edge"), page.locator("[data-testid='connect-hint']").inner_text())[1])
    check(bool(hint) and "Can’t connect" in hint and "takes File, not Facts" in hint, f"the hint says why it's refused ({hint!r})")
    check(page.locator(".react-flow__edge").count() == 0, "the wrong connection isn't made")
    # the right ones: the recording's resource into each step's file
    connect(page, handle(page, "watched_folders", "resource", "source"), handle(page, "probe", "file", "target"))
    connect(page, handle(page, "watched_folders", "resource", "source"), handle(page, "inspect", "file", "target"))
    check(page.locator(".react-flow__edge").count() == 2, f"two connections made ({page.locator('.react-flow__edge').count()})")
    until("the flow checked: no problems", lambda: page.get_by_role("button", name="No problems", exact=True).count(), lambda n: n == 1, 20)
    shot(page, "editor-new")
    page.get_by_role("button", name="Save", exact=True).click()
    page.get_by_text("Saved as version 1").first.wait_for(timeout=20000)
    status, d = app.api("GET", f"/api/flows/{FLOW}")
    f = d.get("flow") or {}
    check(status == 200 and f.get("version") == 1 and len(f.get("nodes", [])) == 3 and len(f.get("edges", [])) == 2
          and set((f.get("layout") or {}).get("nodes", {})) == {"watched_folders", "probe", "inspect"},
          f"saved: version 1, three steps, two connections, their places ({status})")
    # a change, saved again
    page.locator(".react-flow__node[data-id='probe'] .fu-steptitle").click()
    page.get_by_label("Name on the canvas").fill("Read the facts")
    page.wait_for_timeout(300)
    check(page.get_by_text("Not saved", exact=True).count() == 1, "a change shows as not saved")
    page.get_by_role("button", name="Save", exact=True).click()
    page.get_by_text("Saved as version 2").first.wait_for(timeout=20000)
    status, d = app.api("GET", f"/api/flows/{FLOW}")
    check(d.get("flow", {}).get("version") == 2 and [h.get("version") for h in d.get("history", [])] == [1],
          f"saved again: version 2, version 1 kept ({d.get('history')})")
    # the history: version 1, read-only
    page.get_by_role("button", name=re.compile(r"^Versions")).click()
    page.locator(".fu-versions button", has_text="Version 1").click()
    page.wait_for_url(re.compile(r"version=1"), timeout=20000)
    page.get_by_role("button", name="Restore this version").wait_for(timeout=20000)
    page.wait_for_timeout(500)
    titles = page.locator(".fu-steptitle").all_inner_texts()
    check("Probe (ffprobe)" in titles and "Read the facts" not in titles and page.get_by_role("button", name="Save", exact=True).count() == 0,
          f"version 1 opens read-only, as it was ({titles})")
    shot(page, "version-1")
    page.get_by_role("button", name="Back to the current version").click()
    page.locator(".fu-steptitle", has_text="Read the facts").wait_for(timeout=20000)
    check(True, "back to the current version")
    # a dry run, then the run
    page.get_by_role("button", name="Dry run…", exact=True).click()
    page.get_by_role("dialog").get_by_role("button", name="Dry run", exact=True).click()
    page.get_by_role("region", name="Dry run").wait_for(timeout=30000)
    page.wait_for_timeout(700)  # (the dialog's entry, for the picture)
    said = page.get_by_role("region", name="Dry run").inner_text()
    check("Looked at 6 resources" in said and "takes 6" in said, f"the dry run says what it would do ({said[:120]!r})")
    shot(page, "dry-run")
    page.get_by_role("dialog").get_by_role("button", name="Close", exact=True).click()
    (WORK / "shim/delay").write_text("1.5")
    page.get_by_role("button", name="Run…", exact=True).click()
    page.get_by_role("button", name="Start the run").click()
    page.wait_for_url(re.compile(r"/(?:flows|workflows)/runs/[0-9a-f]+$"), timeout=20000)
    return page.url.rsplit("/", 1)[1]


def pill(page):
    return page.locator("h1 .fu-status").inner_text()


def run_part(page, base, app, run):
    until("the run page says running", lambda: pill(page), lambda t: t == "Running", 20)
    check(run_of(app, run).get("state") == "running", "the run is running")
    page.get_by_role("button", name="Pause this run", exact=True).click()
    until("paused", lambda: run_of(app, run).get("state"), lambda s: s == "paused", 20)
    until("its running item finished", lambda: len(items_of(app, run, "running")), lambda n: n == 0, 30)
    until("the page says paused", lambda: pill(page), lambda t: t == "Paused", 20)
    ready = items_of(app, run, "ready")
    check(len([i for i in ready if i["node"] == "probe"]) >= 2, f"items wait while it's paused ({len(ready)} ready)")
    shot(page, "run-paused", full=True)
    # two of them held for review, as a review step would
    held = to_waiting(run, "probe", 2)
    check(len(held) == 2, f"two items wait for approval ({held})")
    page.get_by_role("button", name="Refresh", exact=True).click()
    page.get_by_role("button", name=f"Approve item {held[0]}", exact=True).wait_for(timeout=20000)
    check(page.get_by_text("2 items waiting for you.").count() == 1, "the page says two items wait for you")
    shot(page, "run-waiting", full=True)
    page.get_by_role("button", name=f"Approve item {held[0]}", exact=True).click()
    until("approved: ready again", lambda: {i["id"]: i["state"] for i in items_of(app, run)}.get(held[0]), lambda s: s == "ready", 20)
    page.get_by_role("button", name=f"Reject item {held[1]}", exact=True).click()
    until("rejected: cancelled", lambda: {i["id"]: i["state"] for i in items_of(app, run)}.get(held[1]), lambda s: s == "cancelled", 20)
    until("the page shows the answers", lambda: page.get_by_role("button", name=re.compile(r"^(Approve|Reject) item")).count(),
          lambda n: n == 0, 20)
    page.get_by_role("button", name="Resume this run", exact=True).click()
    until("running again", lambda: run_of(app, run).get("state"), lambda s: s == "running", 20)
    until("the page says running again", lambda: pill(page), lambda t: t == "Running", 20)
    until("some more done", lambda: len(items_of(app, run, "done")), lambda n: n >= 8, 30)
    page.get_by_role("button", name=re.compile(r"^Cancel( this)? run$")).click()
    page.get_by_role("button", name="Cancel the run", exact=True).click()
    until("cancelled", lambda: run_of(app, run).get("state"), lambda s: s == "cancelled", 30)
    until("the page says cancelled", lambda: pill(page), lambda t: t == "Cancelled", 20)
    cancelled = len(items_of(app, run, "cancelled"))
    check(cancelled >= 2, f"what hadn't run is cancelled ({cancelled})")
    shot(page, "run-cancelled", full=True)
    (WORK / "shim/delay").write_text("0")
    page.get_by_role("button", name=re.compile(r"^Retry \(\d+\)$")).click()
    until("retried to the end", lambda: run_of(app, run).get("state"), lambda s: s == "done", 60)
    until("the page says done", lambda: pill(page), lambda t: t == "Done", 30)
    counts = run_of(app, run).get("counts") or {}
    states = {s for row in counts.values() for s in row}
    check(states <= {"done", "cached", "skipped"} and sum(n for row in counts.values() for n in row.values()) == 18,
          f"every item done: 6 resources, 3 steps ({counts})")
    page.wait_for_timeout(1200)
    shot(page, "run-done", full=True)
    page.goto(f"{base}/flows/runs", wait_until="networkidle")
    check(page.get_by_role("link", name="Probe everything", exact=True).count() >= 1, "the run is in the runs list")
    shot(page, "runs-list")


def main():
    if not RUST.is_file():
        raise SystemExit(f"build the app first: {RUST}")
    env = setup()
    app = App(env)
    app.start()
    try:
        api_part(app)
        page_part(app, env)
    finally:
        app.stop()
        log = (WORK / "app.log").read_text(errors="replace") if (WORK / "app.log").is_file() else ""
        check("panicked" not in log, "the app didn't panic")
        if os.environ.get("KEEP") != "1":
            shutil.rmtree(WORK, ignore_errors=True)
    print(f"\n{len(PASSED)} passed, {len(FAILS)} failed" + (": " + "; ".join(FAILS) if FAILS else ""))
    sys.exit(1 if FAILS else 0)


if __name__ == "__main__":
    main()
