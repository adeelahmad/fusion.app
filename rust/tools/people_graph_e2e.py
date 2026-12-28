"""People graph rank and clusters end to end: GET /api/graph/people on the fixture, the People page's Rank and
Cluster columns and the person page's rank line, with screenshots.

    PARITY_FIXTURES=~/scratch/fixtures python3 -I rust/tools/people_graph_e2e.py   # KEEP=1 keeps the screenshots

Needs the release binary (with the web app built) and Playwright.
"""

import os
import shutil
import subprocess
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import capture_e2e as base  # noqa: E402  (the app, http and fixture helpers)

base.WORK = Path(os.environ.get("PEOPLE_GRAPH_E2E_WORK") or base.FIXTURES / "people-graph-e2e")
check, until = base.check, base.until


def browser(app, env, work, top):
    from playwright.sync_api import sync_playwright
    port = base.free_port()
    web = subprocess.Popen([str(base.RUST), "ui", "--port", str(port), "--api", f"http://127.0.0.1:{app.port}"], env=env,
                           cwd=str(work), stdout=open(work / "ui.log", "a"), stderr=subprocess.STDOUT)
    site = f"http://127.0.0.1:{port}"
    chrome = next((c for c in ("/usr/bin/google-chrome", "/opt/pw-browsers/chromium",
                               "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome") if Path(c).exists()), None)
    try:
        def answers():
            try:
                return base.http("GET", site + "/")[0]
            except OSError:
                return None
        until("the web app answers", answers, lambda s: s == 200, 30)
        with sync_playwright() as p:
            b = p.chromium.launch(executable_path=chrome, args=["--no-sandbox", "--disable-gpu", "--no-proxy-server"])
            page = b.new_page(viewport={"width": 1440, "height": 1000}, device_scale_factor=2)
            errors = []
            page.on("pageerror", lambda e: errors.append(str(e)))
            page.goto(f"{site}/?token={app.token}", wait_until="networkidle")
            page.goto(f"{site}/people?view=table", wait_until="networkidle")
            page.get_by_role("columnheader", name="Rank").wait_for(timeout=30000)
            check(page.get_by_role("columnheader", name="Cluster").count() == 1, "People has a Cluster column")
            page.get_by_role("columnheader", name="Rank").click()
            page.wait_for_timeout(800)
            first = page.get_by_role("row").nth(1).inner_text()
            check(top in first and "1 of" in first, f"sorted by rank, {top} comes first ({first!r})")
            page.screenshot(path=str(work / "people-rank.png"))
            page.get_by_role("button", name="Cluster").click()
            page.wait_for_timeout(500)
            page.screenshot(path=str(work / "people-cluster-picker.png"))
            page.keyboard.press("Escape")
            page.goto(f"{site}/people/{top}", wait_until="networkidle")
            line = page.get_by_text("among your people")
            line.wait_for(timeout=30000)
            check("Rank 1 of" in line.inner_text(), f"the person page shows their rank ({line.inner_text()!r})")
            page.screenshot(path=str(work / "person-rank.png"))
            check(not errors, f"no page errors ({errors})")
            b.close()
    finally:
        web.terminate()
        web.wait(timeout=30)


def main():
    if not base.RUST.is_file():
        raise SystemExit(f"build the app first: {base.RUST}")
    if base.WORK.exists():
        shutil.rmtree(base.WORK)
    base.WORK.mkdir(parents=True)
    home, env = base.make_home()
    app = base.App(env, home)
    app.start()
    try:
        st, g = app.api("GET", "/api/graph/people")
        check(st == 200, f"GET /api/graph/people answers ({st})")
        people = g["people"]
        print({p["name"]: (p["place"], p["links"], p["cluster"] and p["cluster"]["name"]) for p in people})
        check(len(people) >= 2 and people[0]["place"] == 1 and people[0]["rank"] == 1.0, "the top person ranks 1")
        check(all(p["cluster"] is None for p in people if not p["links"]), "someone heard with nobody has no cluster")
        check(sum(c["size"] for c in g["clusters"]) == sum(1 for p in people if p["links"]), "every linked person is in one cluster")
        top = people[0]["name"]
        st, one = app.api("GET", f"/api/graph/people?name={top}")
        check(st == 200 and one["place"] == 1 and "cluster_members" in one, f"one person's rank ({st} {one})")
        st, _ = app.api("GET", "/api/graph/people?name=Nobody%20at%20all")
        check(st == 404 or st >= 400, f"an unknown person is an error ({st})")
        ids = {v["name"]: v["id"] for v in app.api("GET", "/api/voices")[1]["voices"]}
        a, z = people[0]["name"], people[-1]["name"]
        st, path = app.api("GET", f"/api/graph/path?from=v{ids[a]}&to=v{ids[z]}")
        check(st == 200 and path.get("found"), f"the map's path search finds {a} to {z} ({st} {path})")
        browser(app, env, base.WORK, top)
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
