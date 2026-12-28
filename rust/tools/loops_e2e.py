"""Loops on the canvas (ADR-086), end to end with the real app (rust/app/target/release/fusion) on a copy of the
fixture's home, in headless Chromium (python3's Playwright):

- the step list, searched for "loop", offers For each, Repeat, Loop input and Loop result under Control;
- a new workflow gets a Repeat from the list; its Body flow is picked from a list of the workflows (not typed); saved,
  it keeps the body's id;
- the built-in Loop example opens with its four steps, and Run… over everything runs it: on each file Repeat ends at
  5 after five rounds and For each gives [2, 3, 4]; the run's page shows it done;
- no errors on any page.

Run after `npm --prefix web run build` and `cargo build --release` in rust/app:
    python3 rust/tools/loops_e2e.py
Its work is rust/app/target/loops-e2e (or LOOPS_E2E_WORK), removed at the end unless KEEP=1; screenshots go to
LOOPS_E2E_SHOTS (else the work's shots/). CHROME names the browser (default: Playwright's Chromium)."""
import os
import re
import shutil
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import flows_e2e as fe  # noqa: E402  (its App, setup, http and checks)

fe.WORK = Path(os.environ.get("LOOPS_E2E_WORK") or fe.ROOT / "rust/app/target/loops-e2e")
SHOTS = Path(os.environ.get("LOOPS_E2E_SHOTS") or fe.WORK / "shots")
CHROME = os.environ.get("CHROME") or next(
    (str(p) for p in Path("/opt/pw-browsers").glob("chromium-*/chrome-linux*/chrome")), "/usr/bin/google-chrome" if sys.platform != "darwin" else
    "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome")
check = fe.check
LOOP_STEPS = ["For each (loop)", "Repeat (while / until loop)", "Loop input", "Loop result"]


def shot(page, name):
    page.screenshot(path=str(SHOTS / f"{name}.png"))


def palette_part(page, base, app):
    page.goto(f"{base}/workflows", wait_until="networkidle")
    page.get_by_role("button", name="New workflow", exact=True).click()
    page.get_by_label("Name", exact=True).fill("My loop")
    page.get_by_role("button", name="Open the canvas").click()
    page.wait_for_url(re.compile(r"/my-loop/edit"), timeout=20000)
    pal = page.locator("aside[aria-label='Steps you can add']")
    pal.wait_for(timeout=20000)
    pal.get_by_label("Find a step").fill("loop")
    page.wait_for_timeout(400)
    offered = [n for n in LOOP_STEPS if pal.get_by_role("button", name=f"Add {n}").count() == 1]
    check(offered == LOOP_STEPS, f"the step list offers the loop steps for 'loop' ({offered})")
    check(pal.get_by_role("region", name="Control").count() == 1 or pal.locator("section[aria-label='Control']").count() == 1,
          "under Control")
    shot(page, "palette-loop")
    pal.get_by_role("button", name="Add Repeat (while / until loop)").click()
    page.wait_for_timeout(600)
    ids = page.locator(".react-flow__node").evaluate_all("ns => ns.map(n => n.dataset.id)")
    check(len(ids) == 1, f"Repeat is on the canvas ({ids})")
    page.locator(".react-flow__node .fu-steptitle").first.click()
    page.wait_for_timeout(800)
    shot(page, "repeat-selected")
    box = page.get_by_role("combobox", name=re.compile(r"Body flow"))
    box.first.wait_for(timeout=20000)
    box.first.scroll_into_view_if_needed()
    box.first.fill("loop body")
    opt = page.get_by_role("option", name=re.compile(r"Loop body example"))
    opt.first.wait_for(timeout=20000)
    check(opt.count() == 1, "Body flow finds the workflows by name: 'loop body' finds the example body")
    shot(page, "body-picker")
    opt.first.click()
    page.wait_for_timeout(400)
    shot(page, "repeat-settings")
    fe.until("the flow checked: no problems",
             lambda: page.get_by_role("button", name="No problems", exact=True).count(), lambda n: n == 1, 20)
    page.get_by_role("button", name="Save", exact=True).click()
    page.get_by_text("Saved as version 1").first.wait_for(timeout=20000)
    status, d = app.api("GET", "/api/flows/my-loop")
    nodes = (d.get("flow") or {}).get("nodes") or []
    check(status == 200 and len(nodes) == 1 and nodes[0].get("step") == "flow.repeat"
          and (nodes[0].get("params") or {}).get("flow") == "loop-body-example",
          f"saved: a Repeat whose body is loop-body-example ({nodes})")


def example_part(page, base, app):
    page.goto(f"{base}/workflows/loop-example/edit", wait_until="networkidle")
    page.locator(".react-flow__node").first.wait_for(timeout=20000)
    page.wait_for_timeout(800)
    check(page.locator(".react-flow__node").count() == 4, f"the loop example's four steps ({page.locator('.react-flow__node').count()})")
    shot(page, "loop-example")
    page.get_by_role("button", name="Run…", exact=True).click()
    page.get_by_role("button", name="Start the run").click()
    page.wait_for_url(re.compile(r"/runs/[0-9a-f]+$"), timeout=20000)
    run = page.url.rsplit("/", 1)[1]
    info = fe.until("the loop example's run done", lambda: fe.run_of(app, run),
                    lambda r: r.get("state") in ("done", "failed", "cancelled"), 300, 1)
    check((info or {}).get("state") == "done", f"the run is done ({(info or {}).get('state')})")
    items = fe.items_of(app, run)
    files = sorted({i["resource"] for i in items})
    good = 0
    for r in files:
        out = {}
        for i in items:
            if i["resource"] == r and i["node"] in ("repeat", "each"):
                v = app.api("GET", f"/api/flows/runs/{run}/items/{i['id']}")[1]
                out[i["node"]] = (v.get("outputs") or {})
        if (out.get("repeat", {}).get("value") == 5 and out.get("repeat", {}).get("rounds") == 5
                and out.get("each", {}).get("results") == [2, 3, 4]):
            good += 1
    check(files and good == len(files), f"on each of {len(files)} files: Repeat → 5 in five rounds, For each → [2, 3, 4] ({good})")
    page.wait_for_timeout(1500)
    page.reload(wait_until="networkidle")
    page.wait_for_timeout(1500)
    shot(page, "loop-run")


def main():
    for f in ("index.html",):
        if not (fe.ROOT / "web/dist" / f).is_file():
            raise SystemExit("build the web app first: npm --prefix web run build")
    env = fe.setup()
    SHOTS.mkdir(parents=True, exist_ok=True)
    app = fe.App(env)
    app.start()
    import signal
    import subprocess
    from playwright.sync_api import sync_playwright
    port = fe.free_port()
    web = subprocess.Popen([str(fe.RUST), "ui", "--port", str(port), "--api", f"http://127.0.0.1:{app.port}"], env=env,
                           cwd=str(fe.WORK), stdout=open(fe.WORK / "ui.log", "a"), stderr=subprocess.STDOUT)
    base = f"http://127.0.0.1:{port}"
    try:
        fe.until("the web app answers", lambda: fe.http("GET", base + "/")[0], lambda s: s == 200, 30)
        with sync_playwright() as p:
            b = p.chromium.launch(executable_path=CHROME, args=["--no-sandbox", "--disable-gpu", "--no-proxy-server"])
            page = b.new_page(viewport={"width": 1500, "height": 950})
            errors = []
            page.on("pageerror", lambda e: errors.append(str(e)))
            page.on("console", lambda m: m.type == "error" and errors.append("console: " + m.text))
            page.goto(f"{base}/?token={app.token}", wait_until="networkidle")
            palette_part(page, base, app)
            example_part(page, base, app)
            check(not errors, f"no errors on the pages ({errors[:4]})")
            b.close()
    finally:
        web.send_signal(signal.SIGINT)
        web.wait(timeout=30)
        app.stop()
    print(f"\n{len(fe.PASSED)} passed, {len(fe.FAILS)} failed; screenshots in {SHOTS}")
    if not os.environ.get("KEEP") and not fe.FAILS:
        shutil.rmtree(fe.WORK / "home", ignore_errors=True)
    sys.exit(1 if fe.FAILS else 0)


if __name__ == "__main__":
    main()
