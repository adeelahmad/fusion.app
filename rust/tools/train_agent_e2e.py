"""Train your own agent in the real app, on an invented Mac (ADR-216): a task is recorded between Record and Stop and
comes out as named steps with the password left out, it's saved and done again, it asks before anything is sent, a
button that moved is shown to it once and remembered, it signs in with a login of a KeePass file, it goes on the canvas and runs there, and what it learned from is
kept, counted and really forgotten.

    python3 -I rust/tools/train_agent_e2e.py [--fusion PROGRAM] [--shots FOLDER] [--teach]

Needs pykeepass for Python. --shots saves pictures of the page (needs Playwright; CHROME names the browser). Under a minute. Its work is
PARITY_FIXTURES/train-agent-e2e, removed at the end unless KEEP=1. Not here: a real Mac's own presses and keys, and the
teaching itself: --teach does that, with Fusion's own model, which takes hours."""
import argparse
import json
import os
import shutil
import subprocess
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import capture_e2e as base  # noqa: E402
import ease_e2e  # noqa: E402  (its App, which keeps the log)

base.WORK = base.FIXTURES / "train-agent-e2e"
check = base.check
LETTER = "The report is ready. Marie"


def on(role, name, window="", app="Mail"):
    return {"app": f"com.apple.{app}", "window": window, "role": role, "name": name}


DOES = [
    {"do": "open", "app": "Mail"},
    {"do": "press", "on": on("button", "New Message", "Inbox")},
    {"do": "type", "on": on("field", "To", "New Message"), "text": "emma@harbour.example"},
    {"do": "type", "on": on("field", "Subject", "New Message"), "text": "Weekly report"},
    {"do": "type", "on": on("field", "Message", "New Message"), "text": LETTER},
    {"do": "press", "on": on("button", "Send", "New Message")},
]


def run(app, want, seconds=30):
    """The run, once it's in one of the states `want`."""
    end = time.time() + seconds
    while time.time() < end:
        v = app.api("GET", "/api/routines/run")[1]
        if v["state"] in want:
            return v
        if v["state"] in ("failed", "stopped"):
            break
        time.sleep(0.1)
    raise SystemExit(f"  FAIL waited for {want}: {json.dumps(v)[:900]}")


def record(app, steps, goal):
    (base.WORK / "does.json").write_text(json.dumps(steps))
    st, r = app.api("POST", "/api/routines/record", {"goal": goal})
    check(st == 200 and r["state"] == "on", f"Record starts it ({st} {r if st != 200 else ''})")
    time.sleep(0.4 * len(steps) + 1.5)
    st, r = app.api("POST", "/api/routines/record/stop")
    check(st == 200 and r["state"] == "check", f"Stop gives the steps to look at ({st})")
    return r


MASTER, WORD = "correct-horse-battery-4417", "s3cret-of-the-bakery-9920"
SITE = "www.bakery.example/login"


def bakery():
    """A task that signs in, as it's recorded: nothing of the password."""
    def there(role, name, window="Bakery"):
        return on(role, name, window, "Safari")
    return [
        {"do": "open", "app": "Safari"},
        {"do": "type", "on": there("field", "Address and search", ""), "text": SITE},
        {"do": "keys", "keys": "return"},
        {"do": "type", "on": there("field", "Password"), "text": "", "secret": True},
        {"do": "press", "on": there("button", "Sign in")},
        # (only there once somebody signed in)
        {"do": "press", "on": there("link", "Receipt")},
    ]


def signs_in(app, home):
    """With a login of the person's own password manager (ADR-217): a KeePass file made here."""
    import pykeepass
    at = base.WORK / "Home.kdbx"
    kp = pykeepass.create_database(str(at), password=MASTER)
    kp.add_entry(kp.root_group, "Bakery", "nadia", WORD, url=f"https://{SITE}")
    kp.add_entry(kp.root_group, "Bank", "nadia", "another-word-1", url="https://bank.example")
    kp.save()
    st, v = app.api("POST", "/api/logins/managers", {"kind": "keepass", "path": str(at)})
    check(st == 200 and v["managers"], f"a KeePass file is connected ({st} {v if st != 200 else ''})")
    m = v["managers"][0]["id"]
    app.api("POST", f"/api/logins/managers/{m}/unlock", {"master": MASTER})
    found = {x["name"]: x["at"] + "#password" for x in app.api("GET", "/api/logins")[1]["logins"]}
    steps = bakery()
    st, t = app.api("POST", "/api/routines", {"title": "Check my order", "steps": steps})
    check(st == 200, f"a task that signs in is saved ({st} {t if st != 200 else ''})")
    app.api("POST", "/api/routines/check-my-order/run", {})
    check(run(app, ["secret"])["at"] == 3, "without a login picked, the person types the password")
    app.api("POST", "/api/routines/run/stop")

    def with_(pointer):
        until_free(app)
        s = json.loads(json.dumps(steps))
        s[3]["from"] = pointer
        return app.api("PATCH", "/api/routines/check-my-order", {"steps": s})[0]

    def asks():
        end = time.time() + 20
        while time.time() < end:
            a = app.api("GET", "/api/logins/asks")[1]["asks"]
            if a or app.api("GET", "/api/routines/run")[1]["state"] in ("failed", "done"):
                return a
            time.sleep(0.1)
        return []
    check(with_("the bakery one") >= 400, "only a real pointer is taken")
    check(with_(found["Bank"]) == 200, "a login is picked")
    app.api("POST", "/api/routines/check-my-order/run", {})
    check(not asks() and app.api("GET", "/api/routines/run")[1]["state"] == "failed", "the bank's login isn't typed at the bakery's site, and nobody is asked")
    with_(found["Bakery"])
    app.api("POST", "/api/logins/lock", {})
    app.api("POST", "/api/routines/check-my-order/run", {})
    a = asks()
    check(a and a[0]["needs"] == "unlock" and app.api("GET", "/api/routines/run")[1]["state"] == "login", "locked, it waits for the person to unlock")
    app.api("POST", f"/api/logins/managers/{m}/unlock", {"master": MASTER})
    end = time.time() + 10
    while time.time() < end and (not (a := asks()) or a[0]["needs"] != "allow"):
        time.sleep(0.1)
    check(a[0]["asker_name"] == "Check my order" and a[0]["place"] == "www.bakery.example", f"then asks, saying which task and where: {a[0]['place']}")
    st, _ = base.http("POST", f"http://127.0.0.1:{app.port}/api/logins/asks/{a[0]['id']}", {"answer": "once"}, {**app.headers(), "X-Fusion-Agent": "assistant"})
    check(st == 403, "an AI can't say yes")
    app.api("POST", f"/api/logins/asks/{a[0]['id']}", {"answer": "always"})
    check(run(app, ["done"])["state"] == "done", "it's signed in, and the task goes on behind the sign-in")
    app.api("POST", "/api/routines/check-my-order/run", {})
    check(run(app, ["done"])["state"] == "done", "after Always it doesn't ask again")
    check(len(app.api("GET", "/api/logins/state")[1]["allowed"]) == 1, "and that's listed, to take back")
    app.api("DELETE", "/api/routines/run")
    app.api("DELETE", "/api/routines/check-my-order")
    check(not app.api("GET", "/api/logins/state")[1]["allowed"], "deleting the task takes it back")
    app.api("POST", "/api/routines", {"title": "Check my order", "steps": steps})
    left = [p.name for p in home.rglob("*") if p.is_file() and (WORD.encode() in p.read_bytes() or MASTER.encode() in p.read_bytes())]
    check(not left, f"no password is in any file {left or ''}")


def until_free(app):
    end = time.time() + 10
    while time.time() < end and app.api("GET", "/api/routines/run")[1]["state"] not in ("off", "done", "unsure", "failed", "stopped"):
        time.sleep(0.1)


def shots(app, folder, scene):
    from playwright.sync_api import sync_playwright
    folder.mkdir(parents=True, exist_ok=True)
    port = base.free_port()
    at = f"http://127.0.0.1:{port}"
    web = subprocess.Popen([str(app.program), "ui", "--port", str(port), "--api", f"http://127.0.0.1:{app.port}"],
                           env=app.env, cwd=str(base.WORK), stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    time.sleep(2)
    try:
        with sync_playwright() as p:
            b = p.chromium.launch(executable_path=os.environ.get("CHROME") or "/opt/pw-browsers/chromium",
                                  args=["--no-sandbox", "--disable-gpu", "--no-proxy-server"])
            page = b.new_context(viewport={"width": 1280, "height": 1000}, device_scale_factor=2).new_page()
            page.goto(f"{at}/?token={app.token}", wait_until="networkidle")
            page.set_default_timeout(15000)

            def shot(name):
                page.screenshot(path=str(folder / f"agent-{name}.png"))
            try:
                scene(page, at, shot)
            except Exception:
                shot("failed")
                print(page.locator("main").aria_snapshot()[:1500])
                print(json.dumps(app.api("GET", "/api/routines/run")[1])[:1500])
                raise
            b.close()
    finally:
        web.terminate()
        web.wait(timeout=30)


SWITCH = [
    {"do": "open", "app": "System Settings"},
    {"do": "press", "on": on("row", "Displays", "", "SystemSettings")},
    {"do": "press", "on": on("switch", "Night Shift", "", "SystemSettings")},
]


def a_switch(app, page, at):
    """A task that turns something on, shown and done twice: it's still on."""
    def turned():
        r = record(app, SWITCH, "Night Shift")
        app.api("DELETE", "/api/routines/record")
        return r["lines"][-1]["turned"]
    page.goto(f"{at}/train-agent")
    (base.WORK / "does.json").write_text(json.dumps(SWITCH))
    page.get_by_label("What are you going to do?").fill("Turn on Night Shift")
    page.get_by_role("button", name="Record", exact=True).click()
    page.get_by_role("heading", name="Recording what you press and type").wait_for()
    page.wait_for_timeout(3000)
    page.get_by_role("button", name="Stop", exact=True).click()
    page.get_by_role("heading", name="Is this what you did?").wait_for()
    page.get_by_role("button", name="Save", exact=True).click()
    for _ in range(2):
        page.get_by_role("button", name="Do it: Turn on Night Shift").click()
        page.get_by_role("heading", name="Done: Turn on Night Shift").wait_for()
        page.get_by_role("button", name="OK", exact=True).click()
    # (somebody pressing the switch now turns it off: so it was on)
    check(turned() is False, "a task that turns something on leaves it on, done once or twice")


def pressed(app, folder):
    """The same from the page, by pressing."""
    def scene(page, at, shot):
        page.goto(f"{at}/train-agent")
        page.get_by_role("heading", name="Show it a task").wait_for()
        shot("start")
        (base.WORK / "does.json").write_text(json.dumps(DOES))
        page.get_by_label("What are you going to do?").fill("Email the weekly report to Emma")
        page.get_by_role("button", name="Record", exact=True).click()
        page.get_by_role("heading", name="Recording what you press and type").wait_for()
        page.wait_for_timeout(4500)
        shot("recording")
        page.get_by_role("button", name="Stop", exact=True).click()
        page.get_by_role("heading", name="Is this what you did?").wait_for()
        shot("check")
        page.get_by_role("button", name="Edit step 3").click()
        page.get_by_label("If it changes each time").fill("to")
        page.get_by_role("button", name="Done", exact=True).click()
        page.get_by_label("Name", exact=True).fill("Report to someone")
        page.get_by_role("button", name="Save", exact=True).click()
        page.get_by_role("button", name="Do it: Report to someone").click()
        to = page.get_by_label("to", exact=True)
        to.wait_for()
        page.wait_for_function("document.activeElement.value === 'emma@harbour.example'")
        check(True, "a blank is filled with what it was the last time")
        to.fill("tom@harbour.example")
        page.keyboard.press("Enter")
        page.get_by_role("button", name="Yes, go on").wait_for()
        shot("asks")
        page.get_by_role("button", name="Yes, go on").click()
        page.get_by_role("heading", name="Done: Report to someone").wait_for()
        shot("done")
        page.get_by_role("button", name="OK", exact=True).click()
        page.get_by_role("button", name="Steps of Report to someone").click()
        page.get_by_role("button", name="Steps of Report to someone").click()
        page.get_by_role("button", name="Steps of Check my order").click()
        page.get_by_role("button", name="Use a saved login for step 4").click()
        page.get_by_role("link", name="Unlock").wait_for()
        m = app.api("GET", "/api/logins/state")[1]["managers"][0]["id"]
        app.api("POST", f"/api/logins/managers/{m}/unlock", {"master": MASTER})
        page.get_by_label("Find a login").fill("bakery")
        page.get_by_text("Bakery", exact=True).first.wait_for()
        shot("login")
        page.get_by_text("Bakery", exact=True).first.click()
        page.get_by_text("Sign in from your password manager").wait_for()
        page.get_by_role("button", name="Do it: Check my order").click()
        page.get_by_role("button", name="This time").wait_for()
        shot("signs-in")
        page.get_by_role("button", name="This time").click()
        page.get_by_role("heading", name="Done: Check my order").wait_for()
        check(True, "a login is picked for a step, and asked about where the task is done")
        page.get_by_role("button", name="OK", exact=True).click()
        page.get_by_role("button", name="Steps of Report to someone").click()
        page.get_by_role("button", name="Open on the canvas").click()
        page.wait_for_url("**/workflows/**/edit")
        page.wait_for_timeout(3000)
        shot("canvas")
        check(True, "from Record to the canvas, all by pressing")
        a_switch(app, page, at)
    shots(app, folder, scene)


def taught(app):
    """The real thing: the model is downloaded, learns on this computer, and is judged before and after."""
    # (a task it finds its own way with downloads the model)
    st, r = app.api("POST", "/api/routines/try", {"goal": "Open Notes"})
    check(st == 200, f"it tries a task by itself ({st} {r if st != 200 else ''})")
    end = time.time() + 1800
    while time.time() < end and app.api("GET", "/api/routines/run")[1].get("state") in ("doing", "asking", "missing", "secret"):
        time.sleep(5)
    print(f"  it said: {json.dumps(app.api('GET', '/api/routines/run')[1])[:600]}", flush=True)
    app.api("DELETE", "/api/routines/run")
    began = time.time()
    st, r = app.api("POST", "/api/learning/agent/run", {})
    check(st == 200, f"teaching starts ({st} {r if st != 200 else ''})")
    while st == 200:
        time.sleep(20)
        v = app.api("GET", "/api/learning/agent")[1]
        last = (v.get("runs") or [{}])[0]
        print(f"  {int(time.time() - began)} s: {json.dumps(last)[:400]}", flush=True)
        if last.get("state") not in (None, "queued", "running", "training", "scoring", "paused"):
            check(last["state"] in ("waiting", "switched", "kept"), f"it learned: {json.dumps(last)[:900]}")
            return


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--fusion", default=str(base.RUST), help="the program to test")
    ap.add_argument("--shots")
    ap.add_argument("--teach", action="store_true", help="teach it for real (hours, and Fusion's own model)")
    a = ap.parse_args()
    shutil.rmtree(base.WORK, ignore_errors=True)
    base.WORK.mkdir(parents=True)
    home, env = base.make_home()
    env["FUSION_INVENTED_DESKTOP"] = str(base.WORK / "does.json")
    app = ease_e2e.App(env, home)
    app.program = Path(a.fusion).resolve()
    app.start()
    try:
        st, v = app.api("GET", "/api/routines")
        check(st == 200 and not v["routines"] and v["recording"]["state"] == "off", f"nothing is recorded at first ({st})")
        r = record(app, DOES, "Email the weekly report to Emma")
        said = [x["said"] for x in r["lines"]]
        check(len(said) >= 5 and any("New Message" in s for s in said) and "Send" in said[-1], f"the steps have names: {said}")
        check(not (home / "routines").exists(), "nothing is on disk before it's saved")
        st, t = app.api("POST", "/api/routines", {"title": "Weekly report", "learn": True})
        check(st == 200 and t["id"] == "weekly-report" and (home / "routines/weekly-report.json").is_file(), f"it's saved as a file ({st})")
        v = app.api("GET", "/api/routines")[1]
        kept = v["agent"]["lessons"]["all"]
        if os.environ.get("STOP") == "1":
            raise SystemExit("stopped to look")
        check(kept >= 5, f"the agent has {kept} steps to learn from")

        st, _ = app.api("POST", "/api/routines/weekly-report/run", {})
        check(st == 200, f"it's done again when asked ({st})")
        v = run(app, ["asking"])
        check(True, f"it asks before it sends: {v['question']}")
        waits = [x for x in app.api("GET", "/api/approvals")[1]["approvals"] if x.get("status") in ("waiting", "pending", None)]
        check(any("Send" in json.dumps(x) for x in waits), "the same question is on Approvals, so a phone gets it too")
        st, _ = app.api("POST", "/api/routines/run/answer", {"answer": "yes"})
        check(st == 200 and run(app, ["done"])["state"] == "done", "after a yes it's done")

        steps = [{"n": x["n"], "step": x["step"]} for x in t["lines"]]
        for x in steps:
            if x["step"]["do"] == "press" and x["step"]["on"]["name"] == "New Message":
                x["step"]["on"]["name"] = "New Mail Message"
                moved = x["n"]
        app.api("PATCH", "/api/routines/weekly-report", {"steps": steps})
        app.api("POST", "/api/routines/weekly-report/run", {})
        v = run(app, ["missing"])
        names = [x["name"] for x in v["there"]]
        check("New Message" in names and v["guess"] == names.index("New Message"), f"a button that isn't there is asked about, with a guess: {names[v['guess'] or 0]}")
        app.api("POST", "/api/routines/run/answer", {"this": names.index("New Message")})
        run(app, ["asking"])
        app.api("POST", "/api/routines/run/answer", {"answer": "no"})
        end = time.time() + 10
        while app.api("GET", "/api/routines/run")[1]["state"] != "stopped" and time.time() < end:
            time.sleep(0.1)
        check(app.api("GET", "/api/routines/run")[1]["state"] == "stopped", "a no stops it, and nothing is sent")
        t = app.api("GET", "/api/routines/weekly-report")[1]
        check(next(x for x in t["lines"] if x["n"] == moved)["step"]["on"]["name"] == "New Message", "what was shown is remembered")
        v = app.api("GET", "/api/routines")[1]
        check(v["agent"]["lessons"]["corrected"] >= 1, "and the agent learns from it")

        st, r = app.api("DELETE", "/api/routines/weekly-report")
        v = app.api("GET", "/api/routines")[1]
        check(st == 200 and not v["routines"] and v["agent"]["lessons"]["all"] == 0, "deleting it deletes what it would learn from it")
        left = [p.name for p in home.rglob("*") if p.is_file() and LETTER.encode() in p.read_bytes()]
        check(not left, f"what was on its screens is in no file any more {left or ''}")

        # (a workflow is the person's own and stays when its task goes, so it's made after that)
        st, _ = app.api("POST", "/api/routines", {"title": "Weekly report", "steps": [x["step"] for x in t["lines"]]})
        check(st == 200, f"a task can be written as steps, too ({st} {_ if st != 200 else ''})")
        st, f = app.api("POST", "/api/routines/weekly-report/workflow", {"each": True})
        check(st == 200 and f.get("flow"), f"it goes on the canvas ({st} {f if st != 200 else ''})")
        flow = app.api("GET", f"/api/flows/{f['flow']}")[1]
        check(json.dumps(flow).count("computer.step") >= 5, "with a block for each step")

        st, r = base.http("POST", f"http://127.0.0.1:{app.port}/api/routines/try", {"goal": "Send Emma a hello"}, {**app.headers(), "x-fusion-via": "test"})
        check(st >= 400 and "at the computer" in r, "it can't be let loose from elsewhere")
        signs_in(app, home)
        if a.teach:
            taught(app)
        if a.shots:
            # (the letter the no left open is closed with it)
            app.stop()
            app.start()
            pressed(app, Path(a.shots))
    finally:
        app.stop()
    log = (base.WORK / "app.log").read_text(errors="replace")
    check("panicked" not in log, "nothing panicked")
    if os.environ.get("KEEP") != "1" and not a.teach:  # (what took hours to teach stays)
        shutil.rmtree(base.WORK, ignore_errors=True)
    if base.FAILS:
        raise SystemExit(f"{len(base.FAILS)} of {len(base.FAILS) + len(base.PASSED)} checks failed")
    print("Train your own agent works.")


if __name__ == "__main__":
    main()
