"""A night of learning in the real app, on invented faces and answers (ADR-184): Learn now looks at every model,
teaches the one there is enough to learn from and says for each what it learned or why not. A better model that could be
luck waits for an OK, and one press goes back. A second night doesn't teach the same thing twice.

    python3 -I rust/tools/night_e2e.py [--fusion PROGRAM] [--shots FOLDER]

--shots saves pictures of the page (needs Playwright; CHROME names the browser). About a minute. Its work is
PARITY_FIXTURES/night-e2e, removed at the end unless KEEP=1. Not here: the night starting by itself, which waits for an
hour of the day and an empty chair (rust/tune/src/tests/night.rs has it with an invented clock and computer)."""
import argparse
import os
import shutil
import subprocess
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import capture_e2e as base  # noqa: E402
import ease_e2e  # noqa: E402  (its App, which keeps the log)

base.WORK = base.FIXTURES / "night-e2e"
check = base.check
SAID = {"switched", "waiting", "kept", "failed", "stopped", "training", "needs_setup", "needs_corrections"}


def night(app):
    """Learn now, waited for: the night it made."""
    before = {n["id"] for n in app.api("GET", "/api/learning/night")[1]["nights"]}
    st, r = app.api("POST", "/api/learning/night/run")
    check(st == 200 and r.get("job"), f"Learn now starts a job ({st})")
    end = time.time() + 300
    while time.time() < end:
        v = app.api("GET", "/api/learning/night")[1]
        new = [n for n in v["nights"] if n["id"] not in before and n["state"] != "going"]
        if new and v["doing"] is None:
            return new[0]
        time.sleep(0.5)
    raise SystemExit(f"the night didn't end: {v}")


def shots(app, folder):
    from playwright.sync_api import sync_playwright
    folder.mkdir(parents=True, exist_ok=True)
    port = base.free_port()
    at = f"http://127.0.0.1:{port}"
    web = subprocess.Popen([str(app.program), "ui", "--port", str(port), "--api", f"http://127.0.0.1:{app.port}"],
                           env=app.env, cwd=str(base.WORK), stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    time.sleep(2)
    with sync_playwright() as p:
        b = p.chromium.launch(executable_path=os.environ.get("CHROME") or "/opt/pw-browsers/chromium",
                              args=["--no-sandbox", "--disable-gpu", "--no-proxy-server"])
        c = b.new_context(viewport={"width": 1280, "height": 900}, device_scale_factor=2)
        page = c.new_page()
        page.goto(f"{at}/?token={app.token}", wait_until="networkidle")
        for name, path in (("learning", "/learning"), ("home", "/")):
            page.goto(f"{at}{path}")
            page.wait_for_timeout(4000)
            if name == "learning":
                page.get_by_text("When, and who writes the examples").click()
                page.wait_for_timeout(500)
            page.screenshot(path=str(folder / f"night-{name}.png"))
        b.close()
    web.terminate()
    web.wait(timeout=30)


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--fusion", default=str(base.RUST), help="the program to test")
    ap.add_argument("--shots")
    a = ap.parse_args()
    shutil.rmtree(base.WORK, ignore_errors=True)
    base.WORK.mkdir(parents=True)
    home, env = base.make_home()
    app = ease_e2e.App(env, home)
    app.program = Path(a.fusion).resolve()
    app.start()
    try:
        st, v = app.api("GET", "/api/learning/night")
        check(st == 200 and v["settings"]["on"] is False and v["next"] == "Off" and not v["nights"], "nights are off at first")
        st, r = app.api("PUT", "/api/learning/night", {"writer": "connected"})
        check(st == 400, f"the connected AI can't be chosen when there is none ({st} {r})")
        st, r = app.api("PUT", "/api/learning/night", {"from": "25:00"})
        check(st == 400, f"a time that isn't one is refused ({st})")

        st, r = app.api("POST", "/api/learning/demo", {"kind": "face"})
        check(st == 200, f"invented faces and answers are made ({st} {r})")
        first = night(app)
        kinds = {m["kind"]: m for m in first["models"]}
        print("  " + first["headline"])
        for m in first["models"]:
            print(f"  {m['title']}: {m['state']}: {m['text']}")
        check(len(kinds) >= 7 and all(m["text"] for m in kinds.values()), "every model is looked at, and each has its reason")
        check(kinds["face"]["state"] == "waiting" and "luck" in kinds["face"]["text"],
              "the face model did better, and with 14 examples to judge by it waits for an OK")
        check(not any(m["state"] == "switched" for k, m in kinds.items() if k != "face"), "and no other: there was nothing to learn")
        check(app.api("GET", "/api/learning/face")[1]["runs"][0]["why"] == "night", "its run says it was the night's")

        second = night(app)
        face = next(m for m in second["models"] if m["kind"] == "face")
        check(face["state"] not in SAID, f"a second night teaches nothing twice ({face['state']}: {face['text']})")

        st, v = app.api("PUT", "/api/learning/night", {"on": True})
        check(st == 200 and v["settings"]["on"] and v["next"] != "Off", f"nights turned on: {v['next']}")
        if a.shots:
            shots(app, Path(a.shots))
        run = app.api("GET", "/api/learning/face")[1]["runs"][0]["id"]
        st, r = app.api("POST", f"/api/learning/runs/{run}/switch")
        check(st == 200 and r["state"] == "switched", f"the OK puts it in use ({st})")
        st, r = app.api("POST", "/api/learning/face/rollback")
        check(st == 200, f"one press goes back ({st} {r})")
        app.stop()
        app.start()
        v = app.api("GET", "/api/learning/night")[1]
        check(v["settings"]["on"] and len(v["nights"]) == 2, "the setting and the nights are there after a restart")
    finally:
        app.stop()
    if not os.environ.get("KEEP"):
        shutil.rmtree(base.WORK, ignore_errors=True)
    if base.FAILS:
        raise SystemExit(f"{len(base.FAILS)} of {len(base.FAILS) + len(base.PASSED)} checks failed")
    print("A night of learning works.")


if __name__ == "__main__":
    main()
