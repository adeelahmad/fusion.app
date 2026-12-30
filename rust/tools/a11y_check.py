"""Accessibility gate (docs/ACCESSIBILITY.md): every page of the project site or of the web app, in headless Chromium,
checked by axe-core against WCAG 2.2 A and AA, in the light and the dark theme, plus Fusion's own checks:

- focus is visible: the first tab stops of every page each show an outline or a ring while focused;
- Shift+Tab goes back: tabbing forward then back lands on the same element;
- reflow: at 320 CSS px wide (the same as 400% zoom of a 1280 px window) the page doesn't scroll sideways (site only:
  the app's canvases, graph and wide tables are allowed to, see docs/ACCESSIBILITY.md);
- larger text: with text at 200% (the app: at its Largest size, 150%) the page doesn't scroll sideways at 1280 px;
- Esc closes overlays and focus goes back to what opened them (app only: the dialogs named in DIALOGS).

Run:
    python3 rust/tools/a11y_check.py site _site     the site as .github/workflows/pages.yml puts it together
    python3 rust/tools/a11y_check.py app            the app, like pages_sweep.py (build web and rust/app first)

axe-core comes from web/node_modules (npm --prefix web ci) or AXE=<path to axe.min.js>. CHROME names the browser.
ONLY=<substring>[,<substring>...] checks only matching pages. Exits 1 on any problem and lists each one with the element and the fix."""
import functools
import http.server
import os
import re
import sys
import threading
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
AXE = Path(os.environ.get("AXE") or next(
    (p for p in [ROOT / "web/node_modules/axe-core/axe.min.js", ROOT / "target/docs-npm/node_modules/axe-core/axe.min.js"]
     if p.is_file()), ROOT / "web/node_modules/axe-core/axe.min.js"))
CHROME = os.environ.get("CHROME") or next(
    (str(p) for p in Path("/opt/pw-browsers").glob("chromium-*/chrome-linux*/chrome")), None)
TAGS = ["wcag2a", "wcag2aa", "wcag21a", "wcag21aa", "wcag22a", "wcag22aa", "best-practice"]
# best-practice rules that don't fit (each with why); everything WCAG stays on
OFF = {
    "region": "the app's overlays (toasts, popovers) live outside the landmarks by design of React Spectrum",
    "landmark-unique": "two <nav> on one page are fine when each has its own label, which axe checks separately",
    "heading-order": "MkDocs Material pages start their sidebar with an h2-styled label; real content order is checked by page-has-heading-one",
}
# (url pattern, rule id, why): known, accepted findings. Keep this short and give each a reason.
ACCEPT: list[tuple[str, str, str]] = []
TAB_STOPS = 12


def axe_run(page):
    """axe's violations on the page now, minus the rules switched off above."""
    if not page.evaluate("() => !!window.axe"):
        page.add_script_tag(content=AXE.read_text())
    res = page.evaluate("""async ([tags, off]) => {
        const rules = Object.fromEntries(off.map(id => [id, {enabled: false}]));
        const r = await axe.run(document, {runOnly: {type: 'tag', values: tags}, rules, resultTypes: ['violations']});
        return r.violations.map(v => ({id: v.id, impact: v.impact, help: v.help,
            nodes: v.nodes.slice(0, 4).map(n => ({target: n.target.join(' '), html: n.html.slice(0, 140), why: n.failureSummary.split('\\n').slice(1, 3).join(' ')})),
            count: v.nodes.length}));
    }""", [TAGS, list(OFF)])
    return res


def focus_checks(page):
    """The first tab stops: each shows a visible focus indicator, and Shift+Tab walks back the same way."""
    out, seen = [], []
    page.evaluate("() => { document.activeElement && document.activeElement.blur(); window.scrollTo(0, 0); }")
    page.mouse.click(1, 1)
    for _ in range(TAB_STOPS):
        page.keyboard.press("Tab")
        info = page.evaluate("""() => {
            const el = document.activeElement;
            if (!el || el === document.body) return null;
            const s = getComputedStyle(el);
            const ring = (s.outlineStyle !== 'none' && parseFloat(s.outlineWidth) > 0) || (s.boxShadow && s.boxShadow !== 'none')
                || /focus/.test(el.className && el.className.baseVal === undefined ? el.className : '') ;
            // a ring may sit on a wrapper (React Spectrum draws some on the parent)
            let p = el.parentElement, parentRing = false;
            for (let i = 0; i < 2 && p; i++, p = p.parentElement) {
                const ps = getComputedStyle(p);
                if ((ps.outlineStyle !== 'none' && parseFloat(ps.outlineWidth) > 0) || (ps.boxShadow && ps.boxShadow !== 'none')) parentRing = true;
            }
            const r = el.getBoundingClientRect();
            const name = (el.getAttribute('aria-label') || el.innerText || el.getAttribute('title') || el.tagName).trim().slice(0, 40);
            const id = el.tagName.toLowerCase() + (el.id ? '#' + el.id : '') + ' "' + name.replace(/\\s+/g, ' ') + '"';
            return {id, ring: ring || parentRing, visible: r.width > 0 && r.height > 0};
        }""")
        if info is None or (seen and info["id"] == seen[-1]):
            break  # past the last stop: focus left the page (or stayed put)
        seen.append(info["id"])
        if info["visible"] and not info["ring"]:
            out.append(f"focus not visible on {info['id']}")
    if len(seen) >= 3:
        # from the third stop, Shift+Tab lands on the second (done again from the top: past the last stop, focus may
        # have left the page)
        page.evaluate("() => { document.activeElement && document.activeElement.blur(); window.scrollTo(0, 0); }")
        page.mouse.click(1, 1)
        here = "() => { const el = document.activeElement; const name = (el.getAttribute('aria-label') || el.innerText || el.getAttribute('title') || el.tagName).trim().slice(0, 40); return el.tagName.toLowerCase() + (el.id ? '#' + el.id : '') + ' \"' + name.replace(/\\s+/g, ' ') + '\"'; }"
        seen = []
        for _ in range(3):
            page.keyboard.press("Tab")
            seen.append(page.evaluate(here))
        page.keyboard.press("Shift+Tab")
        back = page.evaluate(here)
        if back != seen[-2]:
            out.append(f"Shift+Tab from {seen[-1]} went to {back}, not back to {seen[-2]}")
    return out


def sideways(page):
    """How far the page scrolls sideways, and the deepest element that sticks out (to say what to fix)."""
    return page.evaluate("""() => {
        const w = document.documentElement.clientWidth, over = document.documentElement.scrollWidth - w;
        if (over <= 4) return [over, ''];
        let worst = null;
        const clipped = el => { for (let p = el.parentElement; p && p !== document.body; p = p.parentElement) if (getComputedStyle(p).overflowX !== 'visible') return true; return false; };
        for (const el of document.body.querySelectorAll('*')) {
            const r = el.getBoundingClientRect();
            if (r.right > w + 4 && r.width > 0 && !el.closest('[aria-hidden=true]') && !clipped(el)) worst = el;
        }
        const d = worst ? worst.tagName.toLowerCase() + (worst.className && typeof worst.className === 'string' ? '.' + worst.className.split(' ').slice(0, 2).join('.') : '') + ' "' + (worst.textContent || '').trim().slice(0, 30) + '"' : '';
        return [over, d];
    }""")


def check_page(page, url, reflow=True, text=200):
    problems = []
    for scheme in ("light", "dark"):
        page.emulate_media(color_scheme=scheme)
        page.goto(url, wait_until="networkidle", timeout=45000)
        page.wait_for_timeout(500)
        for v in axe_run(page):
            if any(re.search(p, url) and v["id"] == r for p, r, _ in ACCEPT):
                continue
            where = "; ".join(f"{n['target']} {n['html']}" + (f" ({n['why']})" if n["why"] else "") for n in v["nodes"])
            problems.append(f"[{scheme}] {v['id']} ({v['impact']}, {v['count']}x): {v['help']}: {where}")
    page.emulate_media(color_scheme="light")
    problems += focus_checks(page)
    vp = page.viewport_size
    # larger text: the root font size scales everything sized in rem/em (the site: 200%; the app: its own largest text
    # size, 150%, beyond which the browser's zoom takes over and reflows the page)
    page.add_style_tag(content=f"html{{font-size:{text}% !important}}")
    page.wait_for_timeout(200)
    if (w := sideways(page))[0] > 4:
        problems.append(f"with text at {text}% the page scrolls sideways by {w[0]}px (first to stick out: {w[1]})")
    if reflow:
        page.set_viewport_size({"width": 320, "height": 800})
        page.goto(url, wait_until="networkidle", timeout=45000)
        page.wait_for_timeout(300)
        if (w := sideways(page))[0] > 4:
            problems.append(f"at 320px wide the page scrolls sideways by {w[0]}px (first to stick out: {w[1]})")
        page.set_viewport_size(vp)
    return problems


def browser(p):
    kw = {"args": ["--no-sandbox", "--disable-gpu", "--no-proxy-server"]}
    if CHROME:
        kw["executable_path"] = CHROME
    return p.chromium.launch(**kw)


def report(results):
    bad = {u: ps for u, ps in results.items() if ps}
    for u, ps in results.items():
        print(("FAIL " if ps else "ok   ") + u)
        for x in ps:
            print("     - " + x)
    print(f"\n{len(results)} pages, {len(bad)} with accessibility problems")
    return 1 if bad else 0


def site(root):
    root = Path(root).resolve()
    pages = sorted(str(p.relative_to(root)) for p in root.rglob("*.html") if "404" not in p.name)
    if only := os.environ.get("ONLY"):
        pages = [p for p in pages if any(o in p for o in only.split(","))]
    class Quiet(http.server.SimpleHTTPRequestHandler):
        def log_message(self, *a):  # noqa: D102 (one line per file is noise here)
            pass
    srv = http.server.ThreadingHTTPServer(("127.0.0.1", 0), functools.partial(Quiet, directory=str(root)))
    threading.Thread(target=srv.serve_forever, daemon=True).start()
    base = f"http://127.0.0.1:{srv.server_address[1]}/"
    from playwright.sync_api import sync_playwright
    results = {}
    with sync_playwright() as p:
        b = browser(p)
        page = b.new_page(viewport={"width": 1280, "height": 900})
        # nothing leaves this computer: the tag manager, fonts or videos elsewhere are cut off (and pages load faster)
        page.route("**/*", lambda r: r.continue_() if r.request.url.startswith(base) else r.abort())
        for rel in pages:
            try:
                results[rel] = check_page(page, base + rel)
            except Exception as e:  # noqa: BLE001 (a page that won't load is a problem to report, not a crash)
                results[rel] = [f"didn't load: {e}"]
        b.close()
    srv.shutdown()
    return report(results)


# the app's dialogs a keyboard user opens: (page, how to open it, accessible name of the opener)
DIALOGS = [
    ("/", "button", "Appearance and account"),
    ("/", "button", "Notifications"),
    ("/settings", "button", "Appearance and account"),
    ("/more", "button", "Change the bar"),
]


def dialog_checks(page, base):
    """Esc closes each overlay in DIALOGS and focus goes back to the button that opened it; focus starts inside."""
    out = []
    for path, role, name in DIALOGS:
        page.goto(base + path, wait_until="networkidle", timeout=45000)
        opener = page.get_by_role(role, name=name).first
        if opener.count() == 0:
            continue
        opener.focus()
        page.keyboard.press("Enter")
        for _ in range(8):  # (a dialog takes the focus once it has faded in: half a second here, longer on a busy computer)
            page.wait_for_timeout(200)
            inside = page.evaluate("() => !!document.activeElement.closest('[role=dialog],[role=alertdialog],[role=menu],[role=listbox]')")
            if inside:
                break
        if not inside:
            out.append(f"{path}: opening {name!r} doesn't move focus into it")
        page.keyboard.press("Escape")
        page.wait_for_timeout(400)
        still = page.locator("[role=dialog]:visible,[role=alertdialog]:visible").count()
        if still:
            out.append(f"{path}: Esc doesn't close what {name!r} opened")
        back = page.evaluate("(n) => { const a = document.activeElement; return !!a && (a.getAttribute('aria-label') || a.innerText || '').trim().startsWith(n); }", name)
        if not back:
            out.append(f"{path}: after Esc, focus isn't back on {name!r}")
    return out


def everything_box(page, base):
    """The box that finds everything: its rows are named and reached by the arrows, Esc closes it and gives focus back."""
    out = []
    page.goto(base + "/more", wait_until="networkidle", timeout=45000)
    for scheme in ("light", "dark"):
        page.emulate_media(color_scheme=scheme)
        page.keyboard.press("ControlOrMeta+k")
        box = page.get_by_role("combobox", name="Find anything")
        box.fill("settings")
        page.get_by_role("option").first.wait_for(timeout=10000)
        page.wait_for_timeout(1500)
        for v in axe_run(page):
            out.append(f"[{scheme}] {v['id']} ({v['impact']}): {v['help']}: " + "; ".join(n["target"] for n in v["nodes"]))
        page.keyboard.press("ArrowDown")
        told = page.evaluate("() => { const o = document.getElementById(document.activeElement.getAttribute('aria-activedescendant')); return !!o && o.getAttribute('aria-selected') === 'true' && o.getAttribute('role') === 'option'; }")
        if not told:
            out.append(f"[{scheme}] the arrows don't tell a screen reader which row is picked")
        page.keyboard.press("Escape")
        page.wait_for_timeout(200)
        if page.locator("dialog[open]").count():
            out.append(f"[{scheme}] Esc doesn't close it")
    page.emulate_media(color_scheme="light")
    opener = page.get_by_role("button", name="Find anything").first
    opener.focus()
    page.keyboard.press("Enter")
    page.wait_for_timeout(300)
    page.keyboard.press("Escape")
    page.wait_for_timeout(200)
    if not page.evaluate("() => (document.activeElement.getAttribute('aria-label') || document.activeElement.textContent).startsWith('Find anything')"):
        out.append("after Esc, focus isn't back on the button that opened it")
    return out


def app():
    sys.path.insert(0, str(Path(__file__).resolve().parent))
    import flows_e2e as fe  # its App, setup and http
    import pages_sweep as ps  # its page list
    import signal
    import subprocess
    fe.WORK = Path(os.environ.get("A11Y_WORK") or fe.ROOT / "rust/app/target/a11y-check")
    if not (fe.ROOT / "web/dist/index.html").is_file():
        raise SystemExit("build the web app first: npm --prefix web run build")
    env = fe.setup()
    a = fe.App(env)
    a.start()
    from playwright.sync_api import sync_playwright
    port = fe.free_port()
    web = subprocess.Popen([str(fe.RUST), "ui", "--port", str(port), "--api", f"http://127.0.0.1:{a.port}"], env=env,
                           cwd=str(fe.WORK), stdout=open(fe.WORK / "ui.log", "a"), stderr=subprocess.STDOUT)
    base = f"http://127.0.0.1:{port}"
    results = {}
    try:
        fe.until("the web app answers", lambda: fe.http("GET", base + "/")[0], lambda s: s == 200, 30)
        pages = list(ps.PAGES) + ps.discovered(a)
        if only := os.environ.get("ONLY"):
            pages = [p for p in pages if any(o in p for o in only.split(","))]
        with sync_playwright() as p:
            b = browser(p)
            page = b.new_page(viewport={"width": 1280, "height": 900})
            page.goto(f"{base}/?token={a.token}", wait_until="networkidle")
            for path in dict.fromkeys(pages):
                try:
                    results[path] = check_page(page, base + path, reflow=False, text=150)
                except Exception as e:  # noqa: BLE001
                    results[path] = [f"didn't load: {e}"]
            results["(dialogs)"] = dialog_checks(page, base)
            results["(Cmd+K)"] = everything_box(page, base)
            b.close()
    finally:
        web.send_signal(signal.SIGINT)
        web.wait(timeout=30)
        a.stop()
    return report(results)


def main():
    if not AXE.is_file():
        raise SystemExit(f"axe-core not found at {AXE}: run npm --prefix web ci, or set AXE")
    if len(sys.argv) >= 3 and sys.argv[1] == "site":
        sys.exit(site(sys.argv[2]))
    if len(sys.argv) == 2 and sys.argv[1] == "app":
        sys.exit(app())
    raise SystemExit(__doc__)


if __name__ == "__main__":
    main()
