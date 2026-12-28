"""One person per name under the player, and Merge people / Unmerge (ADR-093), on the real binary and the web app.

On a copy of the HTTP fixture (invented people Hina, Ali, Sara, Unknown 1; never real data):
- recording 1's third speaker is named Ali too (the diarizer split Ali in two): the file page shows one Ali row;
- on People, Sara and Hina are picked and merged into Hina with the Merge dialog: Sara is gone, her recordings and her
  graph entity are Hina's, and the merge lists what else it brought (`links`);
- Undo on the message brings Sara back with her graph entity.

    TMPDIR=$HOME/scratch/tmp ~/scratch/venv/bin/python -I rust/tools/people_merge_e2e.py

Needs Python Playwright and Chromium (/opt/pw-browsers/chromium). Screenshots and logs in its work folder
(PEOPLE_E2E_WORK, else PARITY_FIXTURES/people-merge-e2e), removed at the end unless KEEP=1."""
import os
import shutil
import subprocess
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import capture_e2e as base  # noqa: E402  (the app, http and fixture helpers)

base.WORK = Path(os.environ.get("PEOPLE_E2E_WORK") or base.FIXTURES / "people-merge-e2e")
check, until = base.check, base.until


def names(app):
    return {v["name"]: v for v in app.api("GET", "/api/voices")[1]["voices"]}


def browser(app, env, work):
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

            page.goto(f"{site}/file/1")
            slider = page.get_by_role("slider", name="Position in the recording", exact=True)
            slider.wait_for(timeout=30000)
            page.wait_for_timeout(1500)
            legend = slider.locator("xpath=preceding-sibling::div[1]").inner_text().split("\n")
            legend = [x for x in legend if x.strip()]
            check(legend.count("Ali") == 1, f"the two speakers named Ali share one row ({legend})")
            check(len(legend) == 2, f"one row per person: Hina and Ali ({legend})")
            slider.scroll_into_view_if_needed()
            page.screenshot(path=str(work / "one-row-per-person.png"))

            page.goto(f"{site}/people?view=table")
            page.get_by_role("row", name="Sara").wait_for(timeout=30000)
            for who in ("Sara", "Hina"):
                page.get_by_role("row", name=who).get_by_role("checkbox").click(force=True)
            page.get_by_role("button", name="Merge").click()
            dialog = page.get_by_role("dialog")
            dialog.wait_for()
            dialog.get_by_role("radio", name="Hina").check()
            page.screenshot(path=str(work / "merge-dialog.png"))
            dialog.get_by_role("button", name="Merge").click()
            toast = page.get_by_text("Sara is now part of Hina")
            toast.wait_for(timeout=15000)
            check(True, "the message says Sara is now part of Hina")
            now = names(app)
            check("Sara" not in now and "Hina" in now, f"Sara is gone, Hina kept ({sorted(now)})")
            merges = app.api("GET", "/api/voices/Hina/merges")[1]
            check(len(merges) == 1 and merges[0]["name"] == "Sara", f"the merge is listed on Hina ({merges})")
            check(merges[0].get("links", 0) >= 1 and merges[0].get("links_still", 0) >= 1, f"it brought her graph entity too, still to go back ({merges[0]})")
            page.screenshot(path=str(work / "merged.png"))
            page.get_by_role("button", name="Undo").click()
            until("Sara back", lambda: names(app), lambda n: "Sara" in n, 15)
            back = names(app)
            check("Sara" in back and back["Sara"]["speakers"] >= 1, f"Undo brings Sara back with her recordings ({back.get('Sara')})")
            merges = app.api("GET", "/api/voices/Hina/merges")[1]
            check(merges == [], f"nothing is merged into Hina any more ({merges})")
            check(not errors, f"no errors on the pages ({errors[:4]})")
            b.close()
    finally:
        web.terminate()
        web.wait(timeout=30)


def graph_people(home):
    import sqlite3
    con = sqlite3.connect(f"file:{home / 'pytts.db'}?mode=ro", uri=True)
    try:
        return dict(con.execute("SELECT name, voice_id FROM kg_entities WHERE name IN ('Sara', 'Hina')").fetchall())
    finally:
        con.close()


def main():
    if not base.RUST.is_file():
        raise SystemExit(f"build the app first: {base.RUST}")
    if base.WORK.exists():
        shutil.rmtree(base.WORK)
    base.WORK.mkdir(parents=True)
    home, env = base.make_home()
    before = graph_people(home)
    app = base.App(env, home)
    app.start()
    try:
        st, r = app.api("POST", "/api/speakers/name", {"ids": [3], "name": "Ali"})
        check(st == 200, f"recording 1's third speaker named Ali too ({st} {r})")
        st, doc = app.api("GET", "/api/files/1")
        check([s["voice"] for s in doc["speakers"]].count("Ali") == 2, "two speakers of recording 1 are Ali")
        st, r = app.api("POST", "/api/people/merge", {"into": "Ali", "names": []})
        check(st >= 400, f"a merge needs someone else ({st})")
        browser(app, env, base.WORK)
    finally:
        app.stop()
    after = graph_people(home)
    check(set(after) == set(before) and after["Sara"] != after["Hina"],
          f"after Undo, Sara's graph entity is hers again ({before} -> {after})")
    print(f"\n{len(base.PASSED)} passed, {len(base.FAILS)} failed")
    if base.FAILS:
        print(f"see {app.log}")
        sys.exit(1)
    if os.environ.get("KEEP") != "1":
        shutil.rmtree(base.WORK, ignore_errors=True)


if __name__ == "__main__":
    main()
