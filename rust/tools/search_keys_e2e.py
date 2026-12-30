"""⌘K anywhere, and the keys that open Quick Search from any app, end to end with the real app on a copy of the fixture's
home. Invented data only.

- in a browser: Ctrl+K opens the box that finds everything from a text box, from a dialog and from inside a page shown
  in a frame; closes it again; works with a keyboard that types Urdu; and a plugin's screen can ask for it;
- the desktop app itself (Linux, under xvfb-run, with xdotool, openbox and libwebkit2gtk): Alt+Space over another app
  opens Quick Search, and closes it again; other keys are pressed in its panel, work at once and are kept; keys that
  another app has are refused and the ones before go on; `fusion-desktop --search` opens it too.

Run after `npm --prefix web run build`, `cargo build --release` in rust/app, `make -C desktop ui` and `cargo build
-p fusion-desktop --features tauri/custom-protocol` in desktop (without it a debug build looks for a page server), with a Python that has Playwright and python-xlib:
    TMPDIR=$HOME/scratch/tmp xvfb-run -a -s "-screen 0 1440x900x24" python3 -I rust/tools/search_keys_e2e.py
SHOTS=<folder> keeps pictures of it. ONLY=web or ONLY=app does one half. Its work is PARITY_FIXTURES/search-keys-e2e,
removed at the end unless KEEP=1."""
import json
import os
import shutil
import signal
import subprocess
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import capture_e2e as base  # noqa: E402  (the app, http and fixture helpers)

base.WORK = base.FIXTURES / "search-keys-e2e"
check, until = base.check, base.until
SHOTS = os.environ.get("SHOTS")
DESKTOP = next((p for p in (base.ROOT / "desktop/target/debug/fusion-desktop", base.ROOT / "desktop/target/release/fusion-desktop") if p.is_file()), None)
BOX = "dialog.fu-spot"


def web(app, env):
    from playwright.sync_api import sync_playwright
    port = base.free_port()
    ui = subprocess.Popen([str(base.RUST), "ui", "--port", str(port), "--api", f"http://127.0.0.1:{app.port}"], env=env,
                          cwd=str(base.WORK), stdout=open(base.WORK / "ui.log", "a"), stderr=subprocess.STDOUT)
    site = f"http://127.0.0.1:{port}"

    def up():
        try:
            return base.http("GET", site + "/")[0]
        except OSError:
            return None
    try:
        until("the web app answers", up, lambda s: s == 200, 30)
        with sync_playwright() as p:
            chrome = next(c for c in ("/usr/bin/google-chrome", "/opt/pw-browsers/chromium") if Path(c).exists())
            b = p.chromium.launch(executable_path=chrome, args=["--no-sandbox", "--disable-gpu", "--no-proxy-server"])
            page = b.new_context(viewport={"width": 1280, "height": 800}).new_page()
            page.set_default_timeout(15000)
            box = page.locator(BOX)

            def pressed(what, shut=True):
                page.keyboard.press("Control+k")
                try:
                    box.wait_for(state="visible", timeout=4000)
                    ok = page.evaluate("document.activeElement?.closest('dialog.fu-spot') !== null")
                except Exception:  # noqa: BLE001  (it never came)
                    ok = False
                check(ok, f"Ctrl+K opens the box, ready to type, {what}")
                if ok and shut:
                    page.keyboard.press("Control+k")
                    box.wait_for(state="detached", timeout=4000)

            page.goto(f"{site}/?token={app.token}", wait_until="networkidle")
            pressed("on Home, its search box in use")
            check(box.count() == 0, "and closes it again")
            page.goto(f"{site}/dictionary", wait_until="networkidle")
            page.get_by_role("button", name="New entry").first.click()
            field = page.get_by_role("dialog").locator("textarea, input[type=text]").first
            field.fill("Kind regards")
            field.focus()
            pressed("from a text box in a dialog")
            check(field.input_value() == "Kind regards" and page.evaluate("document.activeElement.value") == "Kind regards",
                  "and the text box has the focus back, its words as they were")
            page.goto(f"{site}/library", wait_until="networkidle")
            page.evaluate("""() => new Promise(done => { const f = document.createElement('iframe'); f.id = 'inside'; f.srcdoc = '<p>An email';
              f.sandbox = 'allow-same-origin'; f.onload = done; document.querySelector('main').prepend(f); })""")
            page.frame_locator("#inside").locator("body").click()
            check(page.evaluate("document.activeElement.id") == "inside", "(the focus is inside a frame)")
            pressed("from inside a page in a frame")
            for what, key in (("a keyboard that types Urdu", "ک"), ("one that types Greek", "κ")):
                page.evaluate("k => document.body.dispatchEvent(new KeyboardEvent('keydown', {key: k, code: 'KeyK', ctrlKey: true, bubbles: true, cancelable: true}))", key)
                box.wait_for(state="visible", timeout=4000)
                page.keyboard.press("Escape")
                box.wait_for(state="detached", timeout=4000)
                check(True, f"it opens with {what}")
            page.evaluate("document.body.dispatchEvent(new KeyboardEvent('keydown', {key: 'e', code: 'KeyK', ctrlKey: true, bubbles: true}))")
            page.wait_for_timeout(300)
            check(box.count() == 0, "but not where the K key types another Latin letter")
            client = (base.ROOT / "rust/plugins/src/screen_client.js").read_text()
            page.evaluate("""js => new Promise(done => { const f = document.createElement('iframe'); f.id = 'plugin'; f.sandbox = 'allow-scripts';
              f.srcdoc = '<script>' + js + '</' + 'script><input id=t>'; f.onload = done; document.querySelector('main').prepend(f); })""", client)
            page.frame_locator("#plugin").locator("#t").click()
            pressed("from a plugin's screen")
            b.close()
    finally:
        ui.terminate()
        ui.wait(timeout=30)


def xdo(*args):
    return subprocess.run(["xdotool", *map(str, args)], capture_output=True, text=True).stdout.split()


def shot(name):
    if SHOTS:
        Path(SHOTS).mkdir(parents=True, exist_ok=True)
        subprocess.run(["import", "-window", "root", str(Path(SHOTS) / f"{name}.png")], check=False)


def desktop(env):
    from Xlib import X, XK, display
    home = Path(env["PYTTS_HOME"])
    env = {k: v for k, v in env.items() if k != "PYTTS_HOME"} | {"FUSION_HOME": str(home), "FUSION_BIN": str(base.RUST), "NO_AT_BRIDGE": "1",
                                                              "XDG_RUNTIME_DIR": str(base.WORK / "run"), "WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS": "1",
                                                              "WEBKIT_DISABLE_DMABUF_RENDERER": "1", "LIBGL_ALWAYS_SOFTWARE": "1"}
    (base.WORK / "run").mkdir(mode=0o700, exist_ok=True)
    log = open(base.WORK / "desktop.log", "a")
    # (openbox has Alt+Space for its own menu, as some desktops do)
    rc = base.WORK / "openbox.xml"
    rc.write_text('<?xml version="1.0"?><openbox_config xmlns="http://openbox.org/3.4/rc"><keyboard/></openbox_config>')
    wm = subprocess.Popen(["openbox", "--config-file", str(rc)], env=env, stdout=log, stderr=log)
    app = subprocess.Popen(["dbus-run-session", "--", str(DESKTOP)], env=env, cwd=str(base.WORK), stdout=log, stderr=log, start_new_session=True)
    other = None

    def seen():
        return xdo("search", "--onlyvisible", "--name", "^Search Fusion$")

    def opens(what, want=True):
        check(bool(until(what, seen, lambda s: bool(s) == want, 12, 0.1)) == want, what)
        time.sleep(0.6)

    def said():
        return (base.WORK / "desktop.log").read_text()

    def saved():
        f = next(base.WORK.glob(".config/*/settings.json"), None)
        return json.loads(f.read_text()).get("config", {}).get("wrapper", {}) if f else {}
    try:
        until("Fusion's window", lambda: xdo("search", "--onlyvisible", "--name", "Fusion"), bool, 90)
        time.sleep(6)
        # another app in front
        other = subprocess.Popen([sys.executable, "-I", "-c", OTHER], env=env)
        until("another app's window", lambda: xdo("search", "--onlyvisible", "--name", "^Another app$"), bool, 15)
        xdo("search", "--name", "^Another app$", "windowactivate", "--sync")
        front = xdo("getactivewindow")
        xdo("key", "alt+space")
        opens("Alt+Space over another app opens Quick Search")
        check(xdo("getactivewindow") == seen(), "ready to type")
        xdo("type", "18% of 240")
        time.sleep(2.5)
        shot("1-quick-search")
        xdo("key", "alt+space")
        opens("and closes it again", False)
        check(xdo("getactivewindow") == front, "with the other app in front as before")
        xdo("key", "alt+space")
        opens("it opens a second time")
        xdo("key", "ctrl+k")
        opens("Ctrl+K closes it, as it does in Fusion", False)

        xdo("key", "alt+space")
        opens("(open for its keys)")
        w = seen()[0]
        xdo("mousemove", "--window", w, 640, 442, "click", 1)
        time.sleep(1)
        shot("2-choose-keys")
        xdo("key", "Right", "Return")  # Other keys
        time.sleep(0.6)
        shot("3-press-the-keys")
        xdo("key", "ctrl+alt+j")
        time.sleep(1.2)
        shot("4-new-keys")
        check(bool(seen()), "the panel stays while new keys are pressed")
        xdo("key", "Escape")
        time.sleep(0.4)
        xdo("key", "Escape")
        opens("Esc goes back, and then closes it", False)
        xdo("key", "alt+space")
        time.sleep(1.5)
        check(not seen(), "the old keys do nothing any more")
        xdo("key", "ctrl+alt+j")
        opens("the new ones open it")
        check("Ctrl+Alt+J" in str(saved()), f"and are kept ({saved().get('overrides', {}).get('quickShortcut')})")

        # keys another app has: refused, and the ones before go on
        d = display.Display()
        code = d.keysym_to_keycode(XK.string_to_keysym("y"))
        # (with Caps Lock only, so the press itself still gets to the panel: Fusion asks for the keys with it and without)
        d.screen().root.grab_key(code, X.ControlMask | X.Mod1Mask | X.LockMask, True, X.GrabModeAsync, X.GrabModeAsync)
        d.sync()
        xdo("mousemove", "--window", seen()[0], 640, 442, "click", 1)
        time.sleep(1)
        xdo("key", "Return")
        time.sleep(0.6)
        xdo("key", "ctrl+alt+y")
        time.sleep(1.5)
        shot("5-taken")
        check(bool(seen()), "(the panel is still there)")
        d.screen().root.ungrab_key(code, X.AnyModifier)
        d.sync()
        d.close()
        check("Ctrl+Alt+Y" not in str(saved()), f"keys another app has aren't kept ({saved().get('overrides', {}).get('quickShortcut')})")
        xdo("search", "--name", "^Another app$", "windowactivate", "--sync")
        opens("(closed when another app is pressed)", False)
        xdo("key", "ctrl+alt+j")
        opens("and the ones before still open it")
        xdo("key", "ctrl+alt+j")
        opens("(closed)", False)

        subprocess.run([str(DESKTOP), "--search"], env=env, stdout=log, stderr=log, timeout=30, check=False)
        opens("fusion-desktop --search opens it in the running app")
        check("panicked" not in said(), "nothing went wrong in the app")
    finally:
        if other:
            other.kill()
        os.killpg(app.pid, signal.SIGTERM)
        try:
            app.wait(timeout=30)
        except subprocess.TimeoutExpired:
            os.killpg(app.pid, signal.SIGKILL)
        wm.terminate()


OTHER = """
from Xlib import X, display
d = display.Display(); s = d.screen()
w = s.root.create_window(80, 80, 500, 300, 0, s.root_depth, background_pixel=s.white_pixel, event_mask=X.KeyPressMask)
w.set_wm_name('Another app'); w.map(); d.sync()
while True: d.next_event()
"""


def main():
    if not base.RUST.is_file():
        raise SystemExit(f"build the app first: {base.RUST}")
    shutil.rmtree(base.WORK, ignore_errors=True)
    base.WORK.mkdir(parents=True)
    home, env = base.make_home()
    only = os.environ.get("ONLY")
    if only != "app":
        app = base.App(env, home)
        app.start()
        try:
            web(app, env)
        finally:
            app.stop()
    if only != "web":
        if DESKTOP and os.environ.get("DISPLAY") and shutil.which("xdotool") and shutil.which("openbox"):
            desktop(env)
        else:
            print("skipped the desktop app: it needs desktop/target/…/fusion-desktop, a display, xdotool and openbox")
    print(f"\n{len(base.PASSED)} passed, {len(base.FAILS)} failed")
    if base.FAILS:
        raise SystemExit(f"see {base.WORK}")
    if os.environ.get("KEEP") != "1":
        shutil.rmtree(base.WORK, ignore_errors=True)


if __name__ == "__main__":
    main()
