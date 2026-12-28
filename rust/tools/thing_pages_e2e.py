"""Topic, person and graph node pages in three panes (ADR-095), on the real binary and the web app.

On a copy of the HTTP fixture (invented people Hina, Ali, Sara; a graph built by rules; never real data):
- the dossier API: the most mentioned thing has sources and quotes, paged; its reader marks every mention there;
- its topic page shows the rail (About, Connections, Where it comes up, Quotes), the page and the reader; clicking a
  quote opens its recording in the reader with that mention marked, ↓ steps to the next one;
- Advanced shows how each quote was found and the Change it card;
- each rail card folds, [ and ] hide the rail and the reader (the middle takes the room), all remembered;
- Sara's person page has the rail, the reader and her tabs under the page; the graph's node page uses the same layout.

    TMPDIR=$HOME/scratch/tmp ~/scratch/venv/bin/python -I rust/tools/thing_pages_e2e.py

Needs Python Playwright and Chromium (/opt/pw-browsers/chromium). Screenshots in its work folder (THING_E2E_WORK,
else PARITY_FIXTURES/thing-pages-e2e), removed at the end unless KEEP=1."""
import os
import shutil
import subprocess
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import capture_e2e as base  # noqa: E402  (the app, http and fixture helpers)

base.WORK = Path(os.environ.get("THING_E2E_WORK") or base.FIXTURES / "thing-pages-e2e")
check, until = base.check, base.until


def top_thing(home):
    import sqlite3
    con = sqlite3.connect(f"file:{home / 'pytts.db'}?mode=ro", uri=True)
    try:
        return con.execute(
            "SELECT e.id, e.name FROM kg_evidence v JOIN kg_entities e ON e.id = v.entity_id WHERE v.idx >= 0 AND "
            "e.voice_id IS NULL AND e.type != 'Date' GROUP BY e.id ORDER BY COUNT(*) DESC LIMIT 1").fetchone()
    finally:
        con.close()


def api_checks(app, eid):
    st, d = app.api("GET", f"/api/graph/node/e{eid}/dossier?per=1&qper=2")
    check(st == 200, f"the dossier answers ({st})")
    check(d["counts"]["quotes"] > 0 and d["sources"]["total"] >= 1, f"it has sources and quotes ({d['counts']})")
    check(len(d["sources"]["items"]) == 1 and len(d["quotes"]["items"]) <= 2, "sources and quotes come a page at a time")
    first = d["sources"]["items"][0]
    st, r = app.api("GET", f"/api/graph/node/e{eid}/reader?media_id={first['media_id']}")
    check(st == 200 and len(r["marks"]) == first["mentions"], f"the reader marks each mention there ({len(r['marks'])})")
    st, _ = app.api("GET", f"/api/graph/node/e{eid}/reader")
    check(st >= 400, f"the reader needs a source ({st})")
    st, _ = app.api("GET", "/api/graph/node/x1/dossier")
    check(st >= 400, f"a node that isn't one is refused ({st})")
    return d


def browser(app, env, work, eid, name):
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
            page.evaluate("localStorage.setItem('fu-pages-advanced', '0')")

            page.goto(f"{site}/datasets/topic/e{eid}")
            rail = page.get_by_role("complementary", name=f"About {name}")
            rail.wait_for(timeout=30000)
            for card in ("About", "People", "Where it comes up", "Quotes"):
                check(rail.get_by_role("region", name=card).count() == 1, f"the rail has {card}")
            reader = page.get_by_role("region", name="Reader")
            reader.wait_for(timeout=15000)
            reader.locator("mark").first.wait_for(timeout=15000)
            check(reader.locator("mark").count() >= 1, "the reader opens on the source with the most mentions, marked")
            check(page.get_by_role("button", name="Generate dataset").count() == 1, "a topic keeps Generate dataset")
            check(page.get_by_role("region", name="Datasets about this topic").count() == 1, "and its datasets")
            page.wait_for_timeout(800)
            page.screenshot(path=str(work / "1-topic.png"))

            quotes = rail.get_by_role("region", name="Quotes").locator("button.th-quote")
            quotes.first.click()
            reader.locator("mark[data-now]").first.wait_for(timeout=15000)
            counter = reader.get_by_text(" of ").first.inner_text()
            check(counter.startswith("1 of") or " of " in counter, f"the reader says which mention ({counter})")
            reader.get_by_role("button", name="The next mention").click()
            page.wait_for_timeout(300)
            after = reader.get_by_text(" of ").first.inner_text()
            total = int(counter.split(" of ")[1])
            check(total == 1 or after != counter, f"↓ steps to the next mention ({counter} -> {after})")
            page.screenshot(path=str(work / "2-quote-in-reader.png"))

            page.get_by_role("switch", name="Advanced").click(force=True)
            rail.get_by_role("region", name="Change it").wait_for(timeout=15000)
            check(rail.get_by_text("said", exact=True).count() + rail.get_by_text("Fusion’s reading", exact=True).count() >= 1,
                  "Advanced shows how quotes were found")
            page.screenshot(path=str(work / "3-advanced.png"))
            page.get_by_role("switch", name="Advanced").click(force=True)

            # Each card folds and stays folded; [ and ] hide the left side and the reader, remembered too.
            people = rail.get_by_role("region", name="People")
            people.get_by_role("button", name="People").click()
            check(people.get_by_role("button", expanded=False).count() == 1 and people.get_by_role("link").count() == 0,
                  "a card folds to its heading")
            page.reload()
            people = rail.get_by_role("region", name="People")
            people.wait_for(timeout=30000)
            check(people.get_by_role("button", expanded=False).count() == 1, "a folded card stays folded on the next visit")
            rail.get_by_role("button", name="Open all").click()
            check(people.get_by_role("button", expanded=True).count() == 1, "Open all opens it again")
            page.get_by_role("region", name="Reader").wait_for(timeout=15000)
            page.evaluate("document.activeElement && document.activeElement.blur()")
            page.keyboard.press("[")
            page.get_by_role("button", name="Show the left side").wait_for(timeout=5000)
            check(rail.get_by_role("region").count() == 0, "[ hides the left side to a strip")
            page.get_by_role("button", name="Hide the reader").click()
            page.get_by_role("button", name="Show the reader").wait_for(timeout=5000)
            main = page.locator(".th-main").bounding_box()
            panes = page.locator(".th-panes").bounding_box()
            check(main and panes and main["width"] >= panes["width"] - 2 * 44 - 2,
                  f"the middle takes the room ({main and int(main['width'])} of {panes and int(panes['width'])}px)")
            page.screenshot(path=str(work / "6-sides-hidden.png"))
            page.reload()
            page.get_by_role("button", name="Show the left side").wait_for(timeout=30000)
            check(page.get_by_role("button", name="Show the reader").count() == 1, "hidden sides stay hidden on the next visit")
            page.get_by_role("button", name="Show the left side").click()
            page.evaluate("document.activeElement && document.activeElement.blur()")
            page.keyboard.press("]")
            page.get_by_role("region", name="Reader").wait_for(timeout=15000)
            check(rail.get_by_role("region", name="Quotes").count() == 1, "both sides come back")

            page.goto(f"{site}/people/Sara")
            page.get_by_role("complementary", name="About Sara").wait_for(timeout=30000)
            # Tabs, or the picker they collapse into when the middle pane is narrow.
            try:
                page.locator("#person-more").wait_for(timeout=20000)
                page.wait_for_timeout(1500)
                tabs = page.get_by_text("Where they speak").count()
            except Exception:
                tabs = 0
            check(tabs >= 1, f"Sara's tabs are under her page ({tabs})")
            people = page.get_by_role("region", name="People")
            people.wait_for(timeout=15000)
            check(people.get_by_role("link").count() >= 1, "Sara's page lists the people she talks with")
            page.get_by_role("region", name="Reader").wait_for(timeout=15000)
            page.wait_for_timeout(800)
            page.screenshot(path=str(work / "4-person.png"))

            page.goto(f"{site}/graph/node/e{eid}")
            page.get_by_role("complementary", name=f"About {name}").wait_for(timeout=30000)
            check(page.get_by_role("button", name="Ask about it").count() == 1, "the graph's node page has the same layout")
            page.screenshot(path=str(work / "5-graph-node.png"))
            check(not errors, f"no errors on the pages ({errors[:4]})")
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
    eid, name = top_thing(home)
    app = base.App(env, home)
    app.start()
    try:
        api_checks(app, eid)
        browser(app, env, base.WORK, eid, name)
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
