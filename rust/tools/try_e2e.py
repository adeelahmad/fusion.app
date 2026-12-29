"""Try everything and Worth knowing (ADR-153) for real: the session is started from an empty Fusion, the post and the
voice message are read by the real models on this computer, and what the page promises at each step is looked for.

    PARITY_FIXTURES=~/scratch/fixtures python3 rust/tools/try_e2e.py [ask]

- `ask` also asks Fusion's own chat model a question (1.1 GB, downloaded once).
- TRY_CACHE: where the models are kept between runs (~/scratch/cache). TRY_SHOTS: a folder for the screenshots.

Needs the release binary (with the web app built), Playwright, and the network the first time.
"""

import os
import re
import shutil
import signal
import subprocess
import sys
import time
from pathlib import Path
from urllib.parse import quote

sys.path.insert(0, str(Path(__file__).resolve().parent))
import capture_e2e as base  # noqa: E402  (the app, http and fixture helpers)

WORK = Path(os.environ.get("TRY_E2E_WORK") or base.FIXTURES / "try-e2e")
CACHE = Path(os.environ.get("TRY_CACHE") or Path.home() / "scratch/cache")
SHOTS = Path(os.environ.get("TRY_SHOTS") or WORK / "shots")
check = base.check


def until(what, ask, ok, seconds):
    """Waits for it, without failing when it doesn't come: the caller says what was wanted."""
    end = time.time() + seconds
    got = None
    while time.time() < end:
        try:
            got = ask()
            if ok(got):
                return got
        except (OSError, TypeError, KeyError):
            got = None
        time.sleep(1)
    print(f"  (waited {seconds} s for {what})", flush=True)
    return got


def main():
    from playwright.sync_api import sync_playwright
    shutil.rmtree(WORK, ignore_errors=True)
    home = WORK / "home"
    home.mkdir(parents=True)
    SHOTS.mkdir(parents=True, exist_ok=True)
    env = {k: v for k, v in os.environ.items() if not k.startswith(("PYTTS_", "FUSION_"))} | {"FUSION_EASE": "off"}
    env.update(FUSION_HOME=str(home), FUSION_CACHE=str(CACHE), HOME=str(WORK), TZ="UTC", LANG="C.UTF-8", NO_PROXY="127.0.0.1,localhost",
               FUSION_SETTINGS_STORE="file", FUSION_SECRET_STORE="file")
    # (`fusion serve`, as people run it: it starts the app again on another namespace)
    app = base.App(env, home)
    port = base.free_port()
    serve = subprocess.Popen([str(base.RUST), "serve", "--port", str(port), "--api-port", str(app.port), "--watch"], env=env, cwd=str(WORK),
                             stdout=open(WORK / "app.log", "a"), stderr=subprocess.STDOUT)
    site = f"http://127.0.0.1:{port}"
    chrome = next((c for c in ("/usr/bin/google-chrome", "/opt/pw-browsers/chromium",
                               "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome") if Path(c).exists()), None)
    get = lambda path: app.api("GET", path)[1]  # noqa: E731
    try:
        until("the token", lambda: (home / "web.token").is_file(), bool, 60)
        app.token = (home / "web.token").read_text().strip()
        until("the app", lambda: app.api("GET", "/api/info")[0], lambda s: s == 200, 60)
        until("the web app", lambda: base.http("GET", site + "/")[0], lambda s: s == 200, 30)
        with sync_playwright() as p:
            b = p.chromium.launch(executable_path=chrome, args=["--no-sandbox", "--no-proxy-server", "--autoplay-policy=no-user-gesture-required"])
            page = b.new_page(viewport={"width": 1440, "height": 1000}, device_scale_factor=2)
            errors = []
            page.on("pageerror", lambda e: errors.append(str(e)))
            shot = lambda name, **q: page.screenshot(path=str(SHOTS / f"{name}.png"), **q)  # noqa: E731
            page.goto(f"{site}/?token={app.token}", wait_until="networkidle")
            page.get_by_role("button", name="Try everything").first.wait_for(timeout=30000)
            shot("0-first-run")
            page.goto(f"{site}/try", wait_until="networkidle")
            shot("1-start")
            page.get_by_role("button", name="Start", exact=True).click()
            page.get_by_role("button", name="Let it in").first.wait_for(timeout=90000)
            check(get("/api/try")["open"], "one press opens the family in a namespace of its own")
            check(len(get("/api/namespaces")["spaces"]) == 2, "beside the person's own")

            t = time.time()
            page.get_by_role("button", name="Let it in").first.click()
            files = until("the post to be read", lambda: get("/api/try/files?what=post")["files"], lambda f: f and all(x["read"] for x in f), 900)
            left = [x["name"] for x in files or [] if not x["read"]]
            check(files and not left, f"the post is read on this computer in {time.time() - t:.0f} s (not read: {left})")
            app.api("POST", "/api/noticed/read", {"wait": True})
            got = {n["kind"]: n for n in get("/api/noticed")["items"]}
            check(set(got) >= {"clash", "passport", "food", "bill"}, f"what no file says alone is found: {sorted(got)}")
            page.wait_for_timeout(6000)
            shot("2-post-read")
            page.goto(f"{site}/noticed", wait_until="networkidle")
            page.wait_for_timeout(500)
            shot("3-worth-knowing")
            for n in got.values():
                print("  ", n["title"], "|", n["why"], "|", " > ".join(s["label"] for s in n["steps"]))

            unnamed = [v["name"] for v in get("/api/voices")["voices"] if v["auto"]]
            check(len(unnamed) == 1, f"one voice is left to name: {unnamed}")
            st, _ = app.api("POST", f"/api/voices/{unnamed[0].replace(' ', '%20')}/rename", {"to": "Grace Park"})
            check(st == 200, "and is named once")
            t = time.time()
            app.api("POST", "/api/try/live", {"what": "note"})
            files = until("the voice message", lambda: get("/api/try/files?what=note")["files"], lambda f: f and all(x["read"] for x in f), 900)
            check(files and files[0]["read"], f"the voice message is read in {time.time() - t:.0f} s")
            mid = re.sub(r"\D", "", files[0]["ref"]) if files else ""
            heard = until("who speaks", lambda: get(f"/api/files/{mid}"), lambda f: "Grace Park" in str(f), 60)
            check("Grace Park" in str(heard), "Grace's voice is known in it, with nobody saying so")
            app.api("POST", "/api/noticed/read", {"wait": True})
            guess = [n for n in get("/api/noticed")["items"] if not n["sure"]]
            check(guess, f"something new is worth checking, and says it's a guess: {[n['title'] for n in guess]}")
            page.goto(f"{site}/noticed", wait_until="networkidle")
            if guess:
                page.get_by_role("button", name=guess[0]["title"]).click()
            page.wait_for_timeout(500)
            shot("4-a-guess")

            titles = lambda: sorted(n["title"] for n in get("/api/noticed")["items"])  # noqa: E731
            before = titles()
            page.get_by_role("button", name=re.compile("^That.s not right")).first.click()
            fewer = until("the wrong step to go", titles, lambda n: n != before, 10)
            check(fewer != before, f"a wrong step takes back what rested on it: {set(before) - set(fewer)}")
            page.get_by_role("button", name="Undo").click()
            check(until("Undo", titles, lambda n: n == before, 10) == before, "and Undo brings it back")

            for q, want in {"walnuts": ["School gate", "carrot cake"], "passport": ["passport"], "Lisbon": ["Booking confirmed"]}.items():
                r = str(get(f"/api/search/all?q={q}"))
                check(all(w.lower() in r.lower() for w in want), f"search for {q} finds {want}")
            page.goto(f"{site}/find?q=walnuts", wait_until="networkidle")
            shot("5-search")
            page.goto(f"{site}/catch-up/Ruth", wait_until="networkidle")
            page.wait_for_timeout(1500)
            shot("6-catch-up")
            ruth = str(get("/api/catch-up/person/Ruth"))
            check("drive you to the hospital" in ruth and "recipe card" in ruth, "Catch up has what Ruth was promised, and what she promised")
            check("allergy plan" in str(get("/api/catch-up/person/Grace%20Park")), "and what Grace still owes")

            papers = get("/api/papers?state=waiting")
            theo = [x for x in papers["items"] if x["type"] == "passport"]
            check(theo and "Theo" in str(theo), f"the photo of a passport waits to be filed under Theo ({len(theo)})")
            page.goto(f"{site}/papers", wait_until="networkidle")
            shot("7-papers")

            if "ask" in sys.argv:
                for k, (q, want) in enumerate(((r"When is Mum’s operation?", "three weeks|8 january|january 8|8th|2027-01-08"), ("What is Leo allergic to?", "walnut"))):
                    t = time.time()
                    page.goto(f"{site}/ask?q={quote(q)}", wait_until="networkidle")
                    box = page.locator("main").get_by_role("textbox").last
                    box.click()
                    box.press("Enter")
                    page.wait_for_timeout(3000)
                    talk = lambda: page.locator("main").inner_text()  # noqa: E731
                    said = until("an answer", lambda: (page.get_by_role("button", name="Stop").count(), talk()), lambda x: not x[0], 600)
                    page.wait_for_timeout(1500)
                    check(re.search(want, talk().split(q, 1)[-1].lower()), f"Fusion's own chat model answers “{q}” from the files in {time.time() - t:.0f} s")
                    print("  ", " / ".join(talk().split(q, 1)[-1].split("\n"))[:900])
                    shot(f"8-ask-{k + 1}")

            page.goto(f"{site}/try", wait_until="networkidle")
            page.locator("#step-noticed h3 button").click()
            page.locator("#step-noticed").get_by_role("button", name="Works", exact=True).click()
            until("the mark", lambda: get("/api/try")["marks"], lambda m: "noticed" in m, 10)
            check(get("/api/try")["marks"].get("noticed", {}).get("mark") == "works", "a step is marked")
            page.locator("#step-voice").get_by_role("link", name="Open the voices without a name").click()
            page.get_by_role("complementary", name="Try everything").wait_for(timeout=10000)
            shot("9-the-bar")
            page.set_viewport_size({"width": 390, "height": 844})
            page.goto(f"{site}/try", wait_until="networkidle")
            wide = page.evaluate("document.documentElement.scrollWidth")
            check(wide <= 390, f"the page fits a phone ({wide})")
            shot("10-phone")
            page.goto(f"{site}/noticed", wait_until="networkidle")
            shot("11-phone-noticed")
            page.set_viewport_size({"width": 1440, "height": 1000})

            page.goto(f"{site}/try", wait_until="networkidle")
            page.get_by_role("button", name="Go back to my own files").click()
            page.get_by_role("button", name="Delete and go back").click()
            until("the person's own Fusion", lambda: get("/api/namespaces"), lambda n: len(n["spaces"]) == 1, 90)
            check(len(get("/api/namespaces")["spaces"]) == 1 and not get("/api/try")["exists"], "one press deletes it all and goes back")
            check(not errors, f"no page threw an error: {errors[:3]}")
            b.close()
    finally:
        serve.send_signal(signal.SIGINT)
        try:
            serve.wait(timeout=60)
        except subprocess.TimeoutExpired:
            serve.kill()
    print(f"\n{len(base.PASSED)} passed, {len(base.FAILS)} failed; screenshots in {SHOTS}")
    if base.FAILS:
        sys.exit(1)


if __name__ == "__main__":
    main()
