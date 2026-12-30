"""Listening and talking in the browser (ADR-186), with the real app (rust/app/target/release/fusion), Fusion's own voices
and a stand-in for Settings › AI:

- Make opens on a spoken summary; from a recording's page, Listen › Hear a summary makes one by itself and shows it;
- a podcast with three hosts, one with a picked voice, played: its words follow the sound, and a press on one jumps there;
- a text read aloud with nothing made first: from the sentence pressed, a sentence on and back, paused, stopped;
- Talk on Home opens Ask with the microphone on; Talk about it asks about that thing; the address alone does neither.

Run after `npm --prefix web run build` and `cargo build --release` in rust/app, with a Python that has Playwright:
    FUSION_VOICES=$HOME/scratch/voices python3 -I rust/tools/listen_e2e.py
FUSION_VOICES is a folder the voices are kept in (151 MB, downloaded the first time). SHOTS=<folder> keeps pictures of the pages.
Its work is PARITY_FIXTURES/listen-e2e; KEEP=1 keeps it."""
import json
import os
import re
import shutil
import subprocess
import sys
import time
import urllib.request
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import make_e2e as m  # noqa: E402  (its stand-in for the AI)

d = m.d
d.WORK = d.FIXTURES / "listen-e2e"
check = d.check
CHROME = os.environ.get("CHROME") or shutil.which("google-chrome") or (
    "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome" if sys.platform == "darwin" else "/opt/pw-browsers/chromium")
SHOTS = os.environ.get("SHOTS")


def pages(app, base, ref):
    from playwright.sync_api import sync_playwright

    def shot(name):
        if SHOTS:
            Path(SHOTS).mkdir(parents=True, exist_ok=True)
            page.screenshot(path=str(Path(SHOTS) / f"{name}.png"))

    def press(name, exact=True, within=None):
        (within or page).get_by_role("button", name=name, exact=exact).first.click()

    def now():
        """The words marked as being said."""
        e = page.locator(".fu-said [aria-current]")
        return e.first.inner_text() if e.count() else ""

    def wait(what, look, seconds=60):
        end = time.time() + seconds
        while time.time() < end:
            if look():
                return check(True, what)
            page.wait_for_timeout(150)
        shot("failed")
        return check(False, what)
    with sync_playwright() as p:
        b = p.chromium.launch(executable_path=CHROME, args=[
            "--no-sandbox", "--disable-gpu", "--no-proxy-server", "--use-fake-ui-for-media-stream", "--use-fake-device-for-media-stream",
            "--autoplay-policy=no-user-gesture-required"])
        ctx = b.new_context(viewport={"width": 1400, "height": 1000}, device_scale_factor=2 if SHOTS else 1)
        ctx.grant_permissions(["microphone"], origin=base)
        page = ctx.new_page()
        page.set_default_timeout(20000)
        errors = []
        page.on("pageerror", lambda e: errors.append(str(e)))
        page.on("console", lambda x: x.type == "error" and "409" not in x.text and errors.append("console: " + x.text))
        # (the fixture has no speech model: when the pretend microphone's beep is taken for speech, 409 says so)
        page.on("response", lambda r: r.status >= 400 and not (r.status == 409 and "/api/voice/hear" in r.url) and errors.append(f"{r.status} {r.url}: {r.text()[:200]}"))
        spoken, asked = [], []
        page.on("request", lambda r: r.method == "POST" and r.url.endswith("/api/voice/speak") and spoken.append(json.loads(r.post_data or "{}")))
        page.on("request", lambda r: r.method == "POST" and r.url.endswith("/api/ask") and asked.append(json.loads(r.post_data or "{}")))
        page.goto(f"{base}/?token={app.token}", wait_until="networkidle")

        # a summary, from a recording's own page
        page.goto(f"{base}/file/{ref[1:]}", wait_until="networkidle")
        press("Listen")
        shot("listen-menu")
        page.get_by_role("menuitem", name="Hear a summary").click()
        page.wait_for_url("**/make")
        check("ref" not in page.url and ref not in page.url, f"what was asked isn't in the address ({page.url})")
        wait("the summary is made and shown by itself", lambda: page.locator(".fu-listen .fu-playhere").count(), 240)
        wait("its words are there", lambda: page.locator(".fu-said button").count() >= 1, 20)
        made = app.api("GET", "/api/made")[1]["made"]
        check(made[0]["how"]["style"] == "spoken" and made[0]["how"]["sources"][0]["ref"] == ref, f"a spoken summary of that recording ({str(made[0])[:300]})")

        # three hosts, one with a voice of the person's choosing
        press("Podcast episode")
        page.get_by_label("What it's about").fill("the budget")
        press("Add a host")
        page.get_by_label("Host 1").fill("Hina")
        names = [page.get_by_label(f"Host {i}").input_value() for i in (1, 2, 3)]
        check(names[0] == "Hina" and len(set(names)) == 3 and all(names), f"three hosts ({names})")
        shot("hosts")
        press("Make it")
        wait("the episode is made and shown", lambda: page.locator(".fu-said b", has_text=names[2]).count(), 240)
        check(list(dict.fromkeys(x.inner_text() for x in page.locator(".fu-said b").all())) == names, "each host's name is before their words")
        said = page.locator(".fu-said button")
        said.last.click()
        wait("a press on the last words plays them", lambda: now() == said.last.inner_text() and page.evaluate(
            "document.querySelector('video.fu-video').currentTime") > 1)
        page.evaluate("document.querySelector('video.fu-video').currentTime = 0")
        wait("the words follow the sound", lambda: now() == said.first.inner_text())
        shot("episode")
        page.evaluate("document.querySelector('video.fu-video').pause()")

        # a text, read at once
        spoken.clear()
        before = len(app.api("GET", "/api/made")[1]["made"])
        press("Read aloud")
        page.get_by_label("The text", exact=False).first.fill("One is the first. Two comes after it. Three is the third one. Four is the last of them.")
        box = page.locator(".fu-makeform .fu-listen")
        press("Listen", within=box)
        wait("the first sentence plays", lambda: now() == "One is the first.")
        box.locator(".fu-said button", has_text="Three is").click()
        wait("a press on the third goes there", lambda: now() == "Three is the third one.")
        press("Back a sentence", within=box)
        wait("a sentence back", lambda: now() == "Two comes after it.")
        press("Pause", within=box)
        page.wait_for_timeout(2500)
        check(now() == "Two comes after it.", "it waits while it's paused")
        shot("read-aloud")
        press("Stop", within=box)
        wait("stopped", lambda: not box.get_by_role("button", name="Pause").count(), 5)
        check(spoken and spoken[0]["engine"] == "kokoro" and all(len(s["text"]) < 60 for s in spoken), f"asked for a sentence at a time ({spoken[:2]})")
        check(len(app.api("GET", "/api/made")[1]["made"]) == before, "nothing was made by listening")

        # talking
        page.goto(f"{base}/ask#talk", wait_until="networkidle")
        page.wait_for_timeout(1500)
        check(not page.get_by_text("Microphone on.").count(), "an address can't turn the microphone on")
        page.goto(f"{base}/", wait_until="networkidle")
        page.get_by_role("link", name="Talk", exact=True).click()
        page.wait_for_url(re.compile("/(ask|chats)"))
        wait("Talk on Home opens Ask, listening", lambda: page.get_by_text("Microphone on.").count(), 20)
        shot("talk")
        page.get_by_role("button", name="Turn off").first.click()
        page.goto(f"{base}/file/{ref[1:]}", wait_until="networkidle")
        press("Listen")
        page.get_by_role("menuitem", name="Talk about it").click()
        wait("Talk about it listens too", lambda: page.get_by_text("Microphone on.").count(), 20)
        shot("talk-about")
        page.get_by_role("button", name="Turn off").first.click()
        page.locator("[contenteditable=true]").first.click()
        page.keyboard.type("What was agreed?")
        page.keyboard.press("Enter")
        wait("the question goes with the recording it's about", lambda: any(f"[#{ref[1:]}]" in str(a.get("question")) for a in asked), 20)
        check(not errors, f"no errors on the pages ({errors[:4]})")
        b.close()


def main():
    shutil.rmtree(d.WORK, ignore_errors=True)
    d.WORK.mkdir(parents=True)
    home, env = d.make_home()
    env["FUSION_MODEL_DOWNLOAD"] = "1"
    if os.environ.get("FUSION_VOICES"):
        env["PYTTS_CACHE"] = os.environ["FUSION_VOICES"]
    llm = m.serve()
    with open(home / "config.yml", "a") as f:
        f.write(f"\nai_provider: ollama\nai_base_url: http://127.0.0.1:{llm}/v1\nai_model: fake-1\nai_timeout: 10\nai_call_timeout: 60\n")
    app = d.App(env, home)
    app.start()
    port = app.port + 1
    web = subprocess.Popen([str(d.RUST), "ui", "--port", str(port), "--api", f"http://127.0.0.1:{app.port}"], env=env, cwd=str(d.WORK),
                           stdout=open(d.WORK / "ui.log", "a"), stderr=subprocess.STDOUT)
    try:
        for _ in range(100):
            try:
                if d.OPEN.open(urllib.request.Request(f"http://127.0.0.1:{port}/"), timeout=2).status == 200:
                    break
            except OSError:
                time.sleep(0.1)
        ref = app.api("GET", "/api/search/all?q=budget")[1]["results"][0]["ref"]
        pages(app, f"http://127.0.0.1:{port}", ref)
    finally:
        web.terminate()
        web.wait(timeout=30)
        app.stop()
    if not os.environ.get("KEEP"):
        shutil.rmtree(d.WORK, ignore_errors=True)
    print(f"{len(d.PASSED)} ok, {len(d.FAILS)} failed")
    sys.exit(1 if d.FAILS else 0)


if __name__ == "__main__":
    main()
