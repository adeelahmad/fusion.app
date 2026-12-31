"""Storage as a list of features (ADR-213), with the real program on a copy of the fixture's home and invented files.

    python3 -I rust/tools/storage_features_e2e.py [FUSION]

Every feature's size adds up to what's in the folder; downloads go and nothing else does; what's yours can't be deleted
there; a feature that's off answers why, also after a restart; and the page does the same by hand, on a desktop and a
phone. Needs python3's Playwright and CHROME for the page's part (left out without). Its work is
rust/app/target/storage-features-e2e, removed at the end unless KEEP=1; FLOWS_E2E_SHOTS keeps the screenshots."""
import json
import os
import shutil
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import flows_e2e as fe  # noqa: E402

args = [a for a in sys.argv[1:] if not a.startswith("-")]
fe.RUST = Path(args[0]).resolve() if args else fe.RUST
fe.WORK = WORK = fe.ROOT / "rust/app/target/storage-features-e2e"
fe.SHOTS = Path(os.environ.get("FLOWS_E2E_SHOTS") or WORK / "shots")
HOME = WORK / "home"
CACHE = WORK / "cache"
check = fe.check
MB = 1 << 20
GB = 1 << 30
# invented files, as large as the real ones and empty (they take no room): where, how large
FILES = {
    "models/music-3b/model.safetensors": 6.1 * GB, "models/docling/layout.onnx": 0.17 * GB, "models/ocr/reader.onnx": 0.031 * GB,
    "models/clip-vit.onnx": 0.6 * GB, "models/fastembed/gemma.onnx": 1.2 * GB, "models/owlv2-base.onnx": 0.62 * GB,
    "models/real_esrgan_x4.onnx": 0.07 * GB, "models/vitpose-b.onnx": 0.34 * GB, "models/clap-htsat.onnx": 0.6 * GB,
    "models/face_detection_yunet.onnx": 0.04 * GB, "models/gliner-large.onnx": 0.9 * GB, "models/sensevoice/model.onnx": 0.9 * GB,
    "mail/john/1.eml": 2.4 * GB, "cache/gallery/1.jpg": 0.35 * GB, "lancedb/vectors.db": 1.9 * GB,
}


def add_files():
    for at, n in FILES.items():
        p = HOME / at
        p.parent.mkdir(parents=True, exist_ok=True)
        with open(p, "wb") as f:
            f.truncate(int(n))


def features(app, q=""):
    status, d = app.api("GET", f"/api/storage/features{q}")
    check(status == 200, f"the list answers ({status})")
    return d, {f["id"]: f for f in d.get("features", [])}


def api_part(app):
    d, f = features(app)
    check(len(f) > 20 and d["used"] == sum(x["bytes"] for x in f.values()), "the features add up to what Fusion takes")
    check(all(x["bytes"] == x["downloads"] + x["made"] + x["kept"] for x in f.values()), "each is its downloads, what it made and what's yours")
    check(f["music"]["downloads"] == int(FILES["models/music-3b/model.safetensors"]), "music's model is music's")
    check(d["disk"]["total"] > d["disk"]["free"] > 0, "the disk is read")

    status, r = app.api("DELETE", "/api/storage/features/music/downloads")
    check(status == 200 and r["gone"]["files"] == 1 and not (HOME / "models/music-3b").exists(), f"music's downloads go ({r.get('gone')})")
    check((HOME / "models/clip-vit.onnx").is_file(), "another feature's stay")
    for what in ("downloads", "made"):
        status, r = app.api("DELETE", f"/api/storage/features/email/{what}")
        check(status >= 400 and "error" in r and (HOME / "mail/john/1.eml").is_file(), f"email can't be deleted here ({status}: {r.get('error')})")
    status, r = app.api("DELETE", "/api/storage/features/photos/made")
    check(status == 200 and not (HOME / "cache/gallery/1.jpg").exists(), "photos' small copies go")

    status, r = app.api("PUT", "/api/storage/features/library", {"on": False})
    check(status == 409, f"the library can't be turned off ({status})")
    status, r = app.api("PUT", "/api/storage/features/nothing", {"on": False})
    check(status == 404, f"what isn't a feature isn't found ({status})")
    for i in ("writing", "email", "faces", "clipboard", "meaning"):
        status, r = app.api("PUT", f"/api/storage/features/{i}", {"on": False})
        on = {x["id"]: x["on"] for x in r.get("features", [])}
        check(status == 200 and on.get(i) is False, f"{i} turns off ({status})")
    status, r = app.api("POST", "/api/write", {"text": "Hello"})
    check(status == 409 and "Settings › Storage" in r.get("error", ""), f"writing help says it's off, and where to turn it on ({status}: {r})")


def asks_part(app):
    """What an AI app asks for over MCP waits for the person."""
    add_files()
    app.api("DELETE", "/api/storage/features/enlarge/downloads")
    status, r = app.api("POST", "/api/storage/asks", {"feature": "email", "what": "downloads", "who": "ChatGPT"})
    check(status == 409, f"an app can't even ask for what's yours ({status}: {r.get('error')})")
    status, r = app.api("POST", "/api/storage/asks", {"feature": "music", "what": "downloads", "who": "ChatGPT"})
    check(status == 200 and r.get("waiting") and (HOME / "models/music-3b").exists(), f"asking removes nothing ({r})")
    again = app.api("POST", "/api/storage/asks", {"feature": "music", "what": "downloads", "who": "ChatGPT"})[1]
    d, _ = features(app)
    check([a["id"] for a in d["asks"]] == [r["id"]] == [again["id"]], "asked twice, it waits once")
    notes = json.dumps(app.api("GET", "/api/notifications")[1])
    check("ChatGPT asks to make room" in notes, "the person is told")
    status, d = app.api("POST", f"/api/storage/asks/{r['id']}", {"yes": False})
    check(status == 200 and not d["asks"] and (HOME / "models/music-3b").exists(), "No removes nothing")
    r = app.api("POST", "/api/storage/asks", {"feature": "music", "what": "downloads", "who": "ChatGPT"})[1]
    status, d = app.api("POST", f"/api/storage/asks/{r['id']}", {"yes": True})
    check(status == 200 and d["gone"]["files"] == 1 and not (HOME / "models/music-3b").exists(), "Yes does")
    check(app.api("POST", f"/api/storage/asks/{r['id']}", {"yes": True})[0] == 404, "and only once")


def off_after_restart(app):
    _, r = app.api("GET", "/api/storage/features?off=1")
    check({x["id"] for x in r["off"]} >= {"writing", "email", "faces", "clipboard", "meaning"}, "they're off after a restart too")
    for i in ("writing", "email", "faces", "clipboard", "meaning"):
        app.api("PUT", f"/api/storage/features/{i}", {"on": True})
    _, r = app.api("GET", "/api/storage/features?off=1")
    check(not {"writing", "email", "meaning"} & {x["id"] for x in r["off"]}, "and on again")
    check((HOME / "mail/john/1.eml").is_file(), "the mail is all there")


def page_part(app, env):
    try:
        from playwright.sync_api import sync_playwright
    except ImportError:
        print("  --  the page: left out (no Playwright for this Python)")
        return
    port = fe.free_port()
    web = fe.subprocess.Popen([str(fe.RUST), "ui", "--port", str(port), "--api", f"http://127.0.0.1:{app.port}"], env=env,
                              cwd=str(WORK), stdout=open(WORK / "ui.log", "a"), stderr=fe.subprocess.STDOUT)
    fe.SHOTS.mkdir(parents=True, exist_ok=True)
    base = f"http://127.0.0.1:{port}"
    try:
        fe.until("the web app answers", lambda: fe.http("GET", base + "/")[0], lambda s: s == 200, 30)
        with sync_playwright() as p:
            b = p.chromium.launch(executable_path=fe.CHROME, args=["--no-sandbox", "--disable-gpu", "--no-proxy-server"])
            for name, size, phone in (("desktop", {"width": 1280, "height": 900}, False), ("phone", {"width": 390, "height": 844}, True)):
                add_files()
                app.api("DELETE", "/api/storage/features/enlarge/downloads")  # (the sizes are kept a minute: removing counts again)
                app.api("POST", "/api/storage/asks", {"feature": "layout", "what": "downloads", "who": "ChatGPT"})
                ctx = b.new_context(viewport=size, device_scale_factor=2, has_touch=phone, is_mobile=phone,
                                    color_scheme="dark" if os.environ.get("DARK") else "light")
                page = ctx.new_page()
                errors = []
                page.on("pageerror", lambda e: errors.append(str(e)))
                page.on("console", lambda m: m.type == "error" and errors.append("console: " + m.text))
                # (the empty files take no room: a disk they'd fit on)
                page.route("**/api/storage/features*", lambda r: disk(r))
                page.goto(f"{base}/storage?token={app.token}", wait_until="networkidle")
                one_page(page, name, app)
                check(not errors, f"{name}: no errors ({errors[:3]})")
                wide = page.evaluate("document.documentElement.scrollWidth - innerWidth")
                check(wide <= 0, f"{name}: nothing is wider than the page ({wide})")
                ctx.close()
            b.close()
    finally:
        web.send_signal(fe.signal.SIGINT)
        web.wait(timeout=30)


def disk(route):
    r = route.fetch()
    try:
        d = r.json()
    except ValueError:
        return route.fulfill(response=r)
    if "disk" in d:
        d["disk"] = {"total": 512 * 10**9, "free": 212 * 10**9}
    return route.fulfill(response=r, body=json.dumps(d))


def one_page(page, name, app):
    page.wait_for_selector(".fu-stbar i")
    names = lambda: page.locator("section[aria-label=Features] b").all_inner_texts()  # noqa: E731
    first = names()[0]
    page.wait_for_timeout(400)
    fe.shot(page, f"{name}-1-storage")
    fe.shot(page, f"{name}-1-storage-all", True)
    page.get_by_role("button", name="Remove: Remove Page layout").click()
    page.get_by_text("Waiting for your answer").wait_for(state="detached")
    check(not (HOME / "models/docling").exists(), f"{name}: what an app asked for goes once you say yes")
    page.get_by_label("Sort by").select_option("name")
    check(names() == sorted(names(), key=str.lower) and first == "Music from words", f"{name}: the largest first, then by name ({first})")
    page.get_by_label("Sort by").select_option("size")
    page.get_by_label("Search features").fill("photo")
    check("Photos" in names() and "Music" not in names(), f"{name}: search finds a feature")
    page.get_by_label("Search features").fill("")
    page.locator("section[aria-label=Features] a", has_text="Music").first.click()
    page.wait_for_url("**/storage/music")
    page.wait_for_selector(".fu-sthead")
    page.wait_for_timeout(400)
    fe.shot(page, f"{name}-2-feature")
    page.get_by_role("switch", name="Music").locator("xpath=ancestor::label").click()
    page.get_by_role("button", name="Turn off and free").wait_for()
    page.wait_for_timeout(500)
    fe.shot(page, f"{name}-3-turn-off")
    page.get_by_role("button", name="Turn off and free").click()
    page.wait_for_selector(".fu-strow small:text-is('Off')")
    page.wait_for_timeout(600)
    fe.shot(page, f"{name}-4-off")
    check(not (HOME / "models/music-3b").exists(), f"{name}: turned off, its downloads went")
    page.get_by_role("switch", name="Music").locator("xpath=ancestor::label").click()
    page.wait_for_selector(".fu-strow small:text-is('On')")
    check("music" not in {x["id"] for x in app.api("GET", "/api/storage/features?off=1")[1]["off"]}, f"{name}: on again")
    page.get_by_role("link", name="Storage", exact=True).first.click()
    page.wait_for_selector(".fu-stbar i")
    # what can be made again goes only after a yes
    page.goto(page.url.split("/storage")[0] + "/storage/photos", wait_until="networkidle")
    page.get_by_role("button", name="Delete small copies").click()
    page.get_by_role("alertdialog", name="Delete small copies").get_by_role("button", name="Cancel").click()
    check((HOME / "cache/gallery/1.jpg").exists(), f"{name}: Cancel deletes nothing")
    page.get_by_role("button", name="Delete small copies").click()
    page.get_by_role("alertdialog", name="Delete small copies").get_by_role("button", name="Delete").click()
    fe.until("the small copies went", lambda: (HOME / "cache/gallery/1.jpg").exists(), lambda x: not x, 20)
    check(not (HOME / "cache/gallery/1.jpg").exists(), f"{name}: Delete does")
    # a feature's page says it's off
    app.api("PUT", "/api/storage/features/email", {"on": False})
    page.goto(page.url.split("/storage")[0] + "/inbox", wait_until="networkidle")
    page.get_by_text("Email is off.").wait_for()
    fe.shot(page, f"{name}-5-email-off")
    page.get_by_role("button", name="Turn on").first.click()
    page.get_by_text("Email is off.").wait_for(state="detached")
    check(True, f"{name}: Email says it's off, and turns on from there")
    for at in ("home", "places"):
        page.goto(page.url.split("/inbox")[0].split("/storage")[0] + f"/storage/{at}", wait_until="networkidle")
        page.wait_for_selector(".fu-stback")
        fe.shot(page, f"{name}-6-{at}")


def main():
    if not fe.RUST.is_file():
        raise SystemExit(f"build the app first: {fe.RUST}")
    env = fe.setup()
    env.update(FUSION_CACHE=str(CACHE), PYTTS_CACHE=str(CACHE))
    add_files()
    app = fe.App(env)
    app.start()
    try:
        api_part(app)
        app.stop()
        app.start()
        off_after_restart(app)
        asks_part(app)
        page_part(app, env)
    finally:
        app.stop()
        log = (WORK / "app.log").read_text(errors="replace")
        check("panicked" not in log, "the app didn't panic")
        if os.environ.get("KEEP") != "1":
            shutil.rmtree(WORK, ignore_errors=True)
    print(f"\n{len(fe.PASSED)} passed, {len(fe.FAILS)} failed" + (": " + "; ".join(fe.FAILS) if fe.FAILS else ""))
    sys.exit(1 if fe.FAILS else 0)


if __name__ == "__main__":
    main()
