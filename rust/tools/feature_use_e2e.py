"""What you use (ADR-165) end to end with the real app and an invented archive, in a real browser: pages opened and
things done by hand are counted under their names; the assistant's calls and refusals aren't; what earlier use left in
the databases is found; what worked is marked in one press; the saved file holds counts and no address, name or search;
Clear and the switch do what they say; and the page at a desktop's and a phone's size, with screenshots.

    PARITY_FIXTURES=~/scratch/fixtures python3 rust/tools/feature_use_e2e.py   # KEEP=1 keeps the screenshots

Needs the release binary (with the web app built) and Playwright. Takes about a minute."""
import json
import os
import shutil
import sqlite3
import subprocess
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import capture_e2e as base  # noqa: E402  (the app, http and fixture helpers)

base.WORK = Path(os.environ.get("FEATURE_USE_E2E_WORK") or base.FIXTURES / "feature-use-e2e")
check, until = base.check, base.until
USES = json.loads((base.ROOT / "rust/app/uses.json").read_text(encoding="utf-8"))
SECRET = "zanzibar"  # a word searched for, that must never be kept


def seen(app):
    st, v = app.api("GET", "/api/feature-use")
    return {f["id"]: f for f in v["features"]} if st == 200 else {}


def counted(app, what, ok):
    return until(what, lambda: seen(app), ok, 10)


def traces_are_real(home):
    """Every query in uses.json runs on this archive, or its table is one Fusion makes on first use."""
    dbs = {"catalogue": home / "pytts.db", "ask": home / "ask.db", "flows": home / "flows.db",
           "clips": home / "clips/clips.db", "spend": home / "spend.db"}
    wrong, later = [], []
    for f in USES["features"]:
        for left in f.get("left", []):
            db, sql = left.split(": ", 1)
            if not dbs[db].is_file():
                later.append(f"{f['id']} ({db})")
                continue
            con = sqlite3.connect(f"file:{dbs[db]}?mode=ro", uri=True)
            try:
                n, at = con.execute(sql).fetchone()
                if at is not None and not isinstance(at, (int, float)):
                    wrong.append(f"{f['id']}: its time is {at!r}")
            except sqlite3.OperationalError as e:
                (later if "no such table" in str(e) else wrong).append(f"{f['id']}: {e}")
            finally:
                con.close()
    if later:
        print("     (not made yet: " + ", ".join(x.split(":")[0] for x in later) + ")")
    check(not wrong, f"every trace of earlier use can be read ({wrong})")


def the_page(app, env, work):
    from playwright.sync_api import sync_playwright
    port = base.free_port()
    web = subprocess.Popen([str(base.RUST), "ui", "--port", str(port), "--api", f"http://127.0.0.1:{app.port}"], env=env,
                           cwd=str(work), stdout=open(work / "ui.log", "a"), stderr=subprocess.STDOUT)
    site = f"http://127.0.0.1:{port}"
    chrome = next((c for c in ("/opt/pw-browsers/chromium", "/usr/bin/google-chrome",
                               "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome") if Path(c).exists()), None)

    def answers():
        try:
            return base.http("GET", site + "/")[0]
        except OSError:
            return None
    try:
        until("the web app answers", answers, lambda s: s == 200, 30)
        with sync_playwright() as p:
            b = p.chromium.launch(executable_path=chrome, args=["--no-sandbox", "--disable-gpu", "--no-proxy-server"])
            page = b.new_page(viewport={"width": 1440, "height": 1000}, device_scale_factor=2)
            errors = []
            page.on("pageerror", lambda e: errors.append(str(e)))
            page.goto(f"{site}/?token={app.token}", wait_until="load")
            page.wait_for_timeout(1500)
            for at in ("/people/Ali", "/workflows?tab=runs", f"/find?q={SECRET}", "/sandboxes", "/scenes"):
                page.goto(site + at, wait_until="load")
                page.wait_for_timeout(1800)
            s = counted(app, "the pages opened", lambda s: s["scenes"]["opened"] >= 1)
            check(all(s[i]["opened"] >= 1 for i in ("home", "person", "runs", "sandboxes", "scenes")),
                  f"each page opened is counted under its name ({ {i: s[i]['opened'] for i in ('home', 'person', 'runs', 'sandboxes', 'scenes')} })")
            check(s["search"]["used"] >= 1, f"a search typed is a use of Search ({s['search']})")
            check(s["scenes"]["state"] == "opened", f"a page looked at and left is Opened, not used ({s['scenes']['state']})")
            page.keyboard.press("ControlOrMeta+i")
            page.wait_for_timeout(1500)
            check(seen(app)["assistant"]["opened"] >= 1, "opening the assistant is counted")

            page.goto(f"{site}/settings/use", wait_until="load")
            page.get_by_role("heading", name="What you use", level=1).wait_for(timeout=30000)
            page.keyboard.press("ControlOrMeta+i")
            page.wait_for_timeout(800)
            page.screenshot(path=str(work / "1-what-you-use.png"))
            page.get_by_role("button", name="Never opened").click()
            page.wait_for_timeout(300)
            page.screenshot(path=str(work / "2-never-opened.png"))
            with page.expect_download() as d:
                page.get_by_role("button", name="Save the counts as a file").click()
            d.value.save_as(work / "counts.json")
            press = page.get_by_role("button", name="These", exact=False).first
            check(press.is_visible(), "what worked is proposed")
            wanted = [f["id"] for f in seen(app).values() if f["propose"] == "yes" and f["id"] != "use"]  # (this page counts itself after it asked)
            press.click()
            s = counted(app, "it's marked", lambda s: all(s[i]["works"] for i in wanted))
            check(bool(wanted) and all(s[i]["works"] for i in wanted), f"one press marks them ({len(wanted)})")
            phone = b.new_context(viewport={"width": 390, "height": 844}, device_scale_factor=3, is_mobile=True, has_touch=True)
            q = phone.new_page()
            q.on("pageerror", lambda e: errors.append(str(e)))
            q.goto(f"{site}/?token={app.token}", wait_until="load")
            q.wait_for_timeout(1000)
            q.goto(f"{site}/settings/use", wait_until="load")
            q.get_by_role("heading", name="What you use", level=1).wait_for(timeout=30000)
            q.wait_for_timeout(800)
            q.screenshot(path=str(work / "3-phone.png"))
            wide = q.evaluate("document.documentElement.scrollWidth - document.documentElement.clientWidth")
            check(wide <= 0, f"nothing runs off the side of a phone ({wide})")
            page.get_by_role("button", name="Clear", exact=True).click()
            page.get_by_role("alertdialog").get_by_role("button", name="Clear").click()
            s = counted(app, "it's cleared", lambda s: s["scenes"]["opened"] == 0)
            check(s["scenes"]["opened"] == 0 and not any(f["works"] for f in s.values()), "Clear starts again from nothing")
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
    env.pop("DO_NOT_TRACK", None)
    app = base.App(env, home)
    app.start()
    try:
        # use from before counting: a finished step, and an export pressed 40 days ago
        # (the catalogue's newer tables are made when something is first written: a tag, a home, a dataset, a promise)
        for path, body in (("/api/resources/m6/tags", {"add": ["invented"]}), ("/api/homes", {"kind": "area", "name": "Invented"}),
                           ("/api/kinds", {"name": "Boat"}), ("/api/datasets", {"title": "Invented", "slug": "invented", "schema": "chat"}),
                           ("/api/catch-up/read", {"wait": True}), ("/api/tune/pairs", {}), ("/api/facts/rank", {"q": "budget"})):
            app.api("POST", path, body)
        con = sqlite3.connect(home / "pytts.db")
        until("the catalogue is ready", lambda: con.execute("SELECT 1 FROM sqlite_master WHERE name = 'flow_memo'").fetchone(), bool, 30)
        with con:
            con.execute("INSERT INTO flow_memo(key, step, version, inputs, outputs, at) VALUES ('e2e', 'image.ocr', 1, '{}', '{}', ?)", (time.time() - 86400,))
            con.execute("INSERT INTO activity(at, action) VALUES (?, 'export')", (time.time() - 40 * 86400,))
        con.close()
        traces_are_real(home)
        s = seen(app)
        check(len(s) == len(USES["features"]), f"every feature is there ({len(s)})")
        check(s["export"]["used"] >= 1, f"an export from before counting is known ({s['export']})")
        ocr = next(f["id"] for f in USES["features"] if "image.ocr" in f.get("steps", []) or "image.*" in f.get("steps", []))
        check(s[ocr]["ran"] >= 1, f"and a step that ran by itself ({s[ocr]})")

        url = f"http://127.0.0.1:{app.port}/api/notifications/read"
        before = seen(app)["notifications"]
        base.http("POST", url, {}, {**app.headers(), "X-Fusion-Agent": "assistant"})
        base.http("POST", url, {}, {"X-Fusion": "1"})
        check(seen(app)["notifications"]["used"] == before["used"], "the assistant's calls and a refusal aren't your use")

        the_page(app, env, base.WORK)
        kept = (home / "feature-use.json").read_text()
        saved = json.loads((base.WORK / "counts.json").read_text())
        check(saved["kind"] == "fusion-feature-use" and len(saved["features"]) == len(s), "the saved file has every feature")
        text = kept + json.dumps(saved)
        check(SECRET not in text and "Ali" not in text and "/people" not in text, "nothing searched for, no name and no address is kept or saved")

        app.api("PUT", "/api/feature-use", {"on": False})
        app.api("POST", "/api/feature-use/opened", {"at": "/scenes"})
        st, v = app.api("GET", "/api/feature-use")
        check(v["on"] is False and seen(app)["scenes"]["opened"] == 0, "turned off, nothing is counted")
        app.stop()
        app.start()
        check(app.api("GET", "/api/feature-use")[1]["on"] is False, "and it stays off after a restart")
        app.api("PUT", "/api/feature-use", {"on": True})
        app.api("POST", "/api/feature-use/opened", {"at": "/scenes"})
        check(seen(app)["scenes"]["opened"] == 1, "on again, it counts")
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
