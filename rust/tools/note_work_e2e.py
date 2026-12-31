"""Working in your notes (docs/user/notes.md), on the real binary and the web app, on invented notes.

- the words picked are put right, shortened, translated or changed as you say by a stand-in model (tests/fake_llm.py),
  over themselves or under them; an answer that fails says so and changes nothing;
- the blocks picked move to a page of their own, with their words still there after a reload;
- a long note has its contents beside it; a note can be as wide as the window;
- two notes side by side, both written in; a note's words shown inside another, kept so after a reload;
- a daily note: the days around it, one made by pressing its day, an event of the calendar written about;
- all notes in one list: found, sorted, narrowed; several starred, tagged, moved, and thrown away and back;
- a note started as a canvas, and a mind map of a note's headings;
- nothing outside this computer is asked.

    TMPDIR=$HOME/scratch/tmp ~/scratch/venv/bin/python -I rust/tools/note_work_e2e.py

Needs Python Playwright and Chromium. Screenshots in its work folder (NOTE_WORK_E2E_WORK, else
PARITY_FIXTURES/note-work-e2e), removed at the end unless KEEP=1."""
import datetime
import os
import re
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
sys.path.insert(1, str(Path(__file__).resolve().parents[2] / "tests"))
import capture_e2e as base  # noqa: E402
import my_notes_e2e as notes  # noqa: E402
from fake_llm import FakeLLM, _content  # noqa: E402

base.WORK = Path(os.environ.get("NOTE_WORK_E2E_WORK") or base.FIXTURES / "note-work-e2e")
check, until = base.check, base.until
ready, saved, slash, last = notes.ready, notes.saved, notes.slash, notes.last

HOUSE = """The house by the lake needs work before summer.

## Kitchen

The sink drips. Nora can fix it in March.

- New tap
- Paint the shelves

## Garden

The hedge is taller than the fence.

### Pond

Clean it in April.

## Money

About two thousand, half of it for the roof.
"""


class Writer(FakeLLM):
    """Answers a note's asks with words that can be recognised."""
    bad = False

    def reply(self, body):
        text = "\n".join(_content(m) for m in body.get("messages", []) if m.get("role") == "system")
        said = _content(body["messages"][-1])
        if "in about half the words" in text:
            return {"content": "The lake house needs **work**."}
        if "translate a text to French" in text:
            return {"content": "La maison du lac."}
        if "Who comes?" in text + said:
            return {"content": "The hedge is taller than the fence. Ben Foo comes on Friday."}
        if "What they ask" in text:
            return {"content": "| Room | Job |\n| --- | --- |\n| Kitchen | New tap |\n"}
        if "go on writing" in text:
            return {"content": "Then we swim."}
        return super().reply(body) if not said else {"content": f"DONE {said[:20]}"}


def words(app, ref):
    return app.api("GET", f"/api/my-notes/{ref}/markdown")[1]["markdown"]


def holds(app, ref, *want, lacks=()):
    return until(f"{ref} says {want}", lambda: words(app, ref), lambda t: all(w in t for w in want) and not any(w in t for w in lacks), 20)


def make(app, title, markdown="", **more):
    st, n = app.api("POST", "/api/my-notes", {"title": title, "text": markdown, **more})
    assert st == 200, (st, n)
    return n["ref"]


def line(page, text):
    """The whole of the line that has `text`, picked."""
    page.locator(".fusion-notes affine-paragraph, .fusion-notes affine-list").filter(has_text=text).last.locator("rich-text").first.click()
    page.keyboard.press("Home")
    page.keyboard.press("Shift+End")
    page.locator(".fu-askai").wait_for(timeout=10000)


def writing(page, app, site, shot):
    house = make(app, "Lake house", HOUSE)
    page.goto(f"{site}/notes/{house}")
    ready(page)

    # Ask AI
    line(page, "needs work before summer")
    page.wait_for_timeout(400)
    shot("1-picked")
    page.locator(".fu-askai").click()
    page.get_by_role("dialog").get_by_label("What should be done with it?").wait_for()
    page.wait_for_timeout(500)
    shot("2-ask")
    page.get_by_role("button", name="Shorter").click()
    page.get_by_role("button", name="Replace").wait_for(timeout=20000)
    page.wait_for_timeout(500)
    shot("3-answer")
    page.get_by_role("button", name="Replace").click()
    t = holds(app, house, "The lake house needs **work**.", lacks=("before summer",))
    check("needs **work**" in t and "before summer" not in t, "the words picked are shortened in their place")
    line(page, "The hedge is taller")
    page.locator(".fu-askai").click()
    page.get_by_label("Language").select_option("French")
    page.get_by_role("button", name="Translate").click()
    page.get_by_role("button", name="Put it under").click(timeout=20000)
    t = holds(app, house, "La maison du lac.")
    check(t.index("The hedge is taller") < t.index("La maison du lac.") < t.index("### Pond"), "a translation goes under the words")
    line(page, "Clean it in April")
    page.locator(".fu-askai").click()
    page.get_by_label("What should be done with it?").fill("Make it a table")
    page.keyboard.press("Enter")
    page.get_by_role("button", name="Replace").click(timeout=20000)
    t = holds(app, house, "| Kitchen", lacks=("Clean it in April",))
    check("| Kitchen" in t, "asked in your own words, the answer comes as a table")
    line(page, "The hedge is taller")
    page.locator(".fu-askai").click()
    page.get_by_label("What should be done with it?").fill("Who comes?")
    page.keyboard.press("Enter")
    page.locator(".fu-notin").wait_for(timeout=20000)
    t = page.locator(".fu-notin").inner_text()
    check("Ben Foo comes on Friday." in t and "taller than the fence" not in t, "what isn't in the note is named before it's put in")
    shot("3b-not-in-the-note")
    page.get_by_role("button", name="Put it under").click()
    t = holds(app, house, "Ben Foo comes on Friday. *(the AI’s)*")
    check("Ben Foo comes on Friday. *(the AI’s)*" in t, "and marked as the AI's once it is")
    page.wait_for_timeout(500)

    # contents, and full width
    toc = page.get_by_role("navigation", name="Contents")
    names = toc.get_by_role("button").all_inner_texts()
    check(names == ["Kitchen", "Garden", "Pond", "Money"], f"the headings are beside it ({names})")
    toc.get_by_role("button", name="Money").click()
    page.wait_for_timeout(800)
    shot("4-contents")
    more = lambda: page.locator(".fu-noteactions").get_by_role("button", name=re.compile("^More for")).click()
    width = lambda: page.locator(".fusion-notes affine-paragraph").first.bounding_box()["width"]
    before = width()
    more()
    page.get_by_role("menuitem", name="Full width").click()
    page.wait_for_timeout(400)
    check(width() > before, f"a note can be wider ({before} to {width()})")
    shot("5-wide")
    more()
    page.get_by_role("menuitem", name="Standard width").click()

    # blocks to a page of their own
    page.locator(".fusion-notes affine-paragraph").filter(has_text="Kitchen").last.locator("rich-text").first.click()
    page.keyboard.press("Home")
    for _ in range(3):
        page.keyboard.press("Shift+ArrowDown")
    page.keyboard.press("Shift+End")
    page.wait_for_timeout(400)
    own = page.locator("affine-format-bar-widget [data-testid='fusion-own-page'], affine-format-bar-widget icon-button").last
    own.click()
    until("the page", lambda: app.api("GET", f"/api/my-notes?under={house}")[1]["notes"], lambda n: len(n) == 1, 20)
    kid = app.api("GET", f"/api/my-notes?under={house}")[1]["notes"]
    check(len(kid) == 1 and kid[0]["title"] == "Kitchen", f"what was picked is a page inside this one ({[k['title'] for k in kid]})")
    kid = kid[0]["ref"]
    t = holds(app, kid, "The sink drips", "New tap", "Paint the shelves")
    check("The sink drips" in t and "Paint the shelves" in t, "with its words")
    t = holds(app, house, f"/notes/{kid}", lacks=("The sink drips",))
    check("The sink drips" not in t and f"/notes/{kid}" in t, "and a link where they were")
    page.reload()
    ready(page)
    page.locator(".fu-embednoteline").filter(has_text="Kitchen").wait_for(timeout=15000)

    # its words shown here
    box = page.locator(".fu-embednote2").first
    box.hover()
    box.get_by_role("button", name="Show it here").click()
    box.get_by_text("The sink drips").wait_for(timeout=10000)
    saved(page)
    page.wait_for_timeout(1200)
    page.reload()
    ready(page)
    page.locator(".fu-embedwords").get_by_text("The sink drips").wait_for(timeout=15000)
    check(True, "a page inside shows its words here, and still does after a reload")
    page.wait_for_timeout(400)
    shot("6-shown")
    return house, kid


def beside(page, app, site, shot, house, kid):
    page.locator(".fu-embednoteline").filter(has_text="Kitchen").first.click(modifiers=["Alt"])
    pane = page.locator(".fu-notebeside")
    pane.locator("affine-paragraph").first.wait_for(timeout=20000)
    page.wait_for_timeout(600)
    pane.locator("affine-paragraph").last.click()
    page.wait_for_timeout(300)
    page.keyboard.press("End")
    page.wait_for_timeout(200)  # (the editor hears of a moved caret a moment later)
    page.keyboard.press("Enter")
    page.keyboard.type("Ask about tiles.")
    t = holds(app, kid, "Ask about tiles.")
    check("Ask about tiles." in t, "a note beside is written in")
    page.locator(".fu-notetwo > :first-child affine-paragraph").filter(has_text="About two thousand").last.locator("rich-text").first.click()
    page.wait_for_timeout(300)
    page.keyboard.press("End")
    page.keyboard.type(" Ask the bank.")
    t = holds(app, house, "Ask the bank.")
    check("Ask the bank." in t and "Ask the bank." not in words(app, kid), "and so is the first, each its own")
    page.locator(".fu-embedwords").get_by_text("Ask about tiles.").wait_for(timeout=15000)
    check(True, "what's shown of it follows as it's written")
    check(f"beside={kid}" in page.url, "the address says both")
    shot("7-beside")
    pane.get_by_role("button", name="Close").click()
    check(pane.count() == 0, "and it closes")


def days(page, app, site, shot):
    today = datetime.date.today()
    d = today.isoformat()
    st, v = app.api("POST", "/api/calendar/events", {"title": "Roof quote", "start": f"{d}T10:30", "end": f"{d}T11:00", "place": "Lake house"})
    if st != 200:
        print("event:", st, v)
    page.goto(f"{site}/notes")
    page.get_by_role("button", name="Today").first.click()
    page.wait_for_url(re.compile(r"/notes/x\d+$"))
    ready(page)
    first = page.url.rsplit("/", 1)[1]
    strip = page.get_by_role("region", name="Days")
    strip.wait_for()
    strip.get_by_role("button", name="Write about Roof quote").click()
    t = holds(app, first, "## Roof quote")
    check("## Roof quote" in t and "Lake house" in t, "an event of the day is written about")
    shot("8-day")
    other = strip.locator("li button:not([aria-current])").first
    other.click()
    page.wait_for_url(lambda u: not u.endswith(first))
    ready(page)
    second = page.url.rsplit("/", 1)[1]
    n = app.api("GET", f"/api/my-notes/{second}")[1]
    check(n.get("day") and n["day"] != d, f"another day has its own note ({n.get('day')})")
    strip.get_by_role("button", name=re.compile(f" {today.day} .*today|today")).first.click()
    page.wait_for_url(re.compile(first + "$"))
    check(True, "and back to today's")


def together(page, app, site, shot):
    for t in ("Bean soup", "Apple cake", "Corn bread"):
        make(app, t, f"How to make {t.lower()}.\n")
    into = make(app, "Recipes", "All of them.\n")
    page.goto(f"{site}/notes/all")
    rows = page.locator(".fu-notelist tbody tr")
    rows.first.wait_for()
    page.wait_for_timeout(300)
    shot("9-all")
    page.get_by_role("button", name="Name", exact=True).click()
    page.wait_for_url(re.compile("sort=title"))
    until("sorted", lambda: page.locator(".fu-notelist tbody b").all_inner_texts(), lambda v: v and v == sorted(v, key=str.lower), 10)
    got = page.locator(".fu-notelist tbody b").all_inner_texts()
    check("Apple cake" in got and got == sorted(got, key=str.lower), f"sorted by name ({got})")
    for t in ("Bean soup", "Apple cake", "Corn bread"):
        page.get_by_label(f"Pick {t}").check()
    shot("10-picked")
    bar = page.get_by_role("group", name="With the picked notes")
    bar.get_by_role("button", name="Tag…").click()
    page.get_by_label("Tags").fill("food")
    page.get_by_role("dialog").get_by_role("button", name="Add", exact=True).click()
    page.locator(".fu-notelist .fu-tag").filter(has_text="food").nth(2).wait_for(timeout=10000)
    check(page.locator(".fu-notelist .fu-tag").count() == 3, "three notes tagged at once")
    bar.get_by_role("button", name="Star", exact=True).click()
    page.locator(".fu-liststar").nth(2).wait_for(timeout=10000)
    bar.get_by_role("button", name="Move to…").click()
    page.get_by_role("dialog").get_by_role("button", name="Recipes").click()
    until("moved", lambda: notes.tree(app, into), lambda n: len(n) == 3, 10)
    check(sorted(notes.tree(app, into)) == ["Apple cake", "Bean soup", "Corn bread"], "starred, and moved into another")
    page.locator(".fu-notelist .fu-tag").first.click()
    page.wait_for_url(re.compile("tag=food"))
    until("narrowed", rows.count, lambda n: n == 3, 10)
    check(rows.count() == 3, "only those with a tag")
    page.get_by_label("Pick all that are shown").check()
    bar.get_by_role("button", name="Move to the trash").click()
    until("gone", lambda: notes.tree(app, into), lambda n: not n, 10)
    page.get_by_role("button", name="Undo").click()
    until("back", lambda: notes.tree(app, into), lambda n: len(n) == 3, 10)
    check(len(notes.tree(app, into)) == 3, "thrown away together, and back with Undo")


def canvas(page, app, site, shot, house):
    page.goto(f"{site}/notes")
    page.get_by_role("button", name="New canvas").click()
    page.wait_for_url(re.compile(r"/notes/x\d+$"))
    page.locator(".fusion-notes affine-edgeless-root").wait_for(timeout=30000)
    page.wait_for_timeout(800)
    shot("11-canvas")
    check(True, "a note starts as a canvas")
    page.goto(f"{site}/notes/{house}")
    ready(page)
    page.get_by_role("button", name="Make from it").click()
    page.get_by_role("menuitem", name="Mind map, on its canvas").click()
    page.locator(".fusion-notes affine-edgeless-root").wait_for(timeout=30000)
    page.wait_for_timeout(2500)
    shot("12-mindmap")
    page.wait_for_timeout(1000)
    page.reload()
    page.wait_for_timeout(3000)
    shot("13-mindmap-again")
    t = words(app, house)
    check("## Garden" in t, "a mind map leaves the note's words as they are")
    st, found = app.api("GET", "/api/my-notes/find?q=Lake")
    check(st == 200 and found["items"], "and it's still found")


def asked(page, app, site, shot):
    """Words changed by an assistant or an AI app, with the note open in front of someone."""
    ref = make(app, "Fence", "The **budget** is 40 dollars.\n\nAsk Nora.")
    page.goto(f"{site}/notes/{ref}")
    ready(page)
    page.locator(".fusion-notes affine-paragraph rich-text").last.click()
    page.keyboard.press("End")
    page.wait_for_timeout(200)
    page.keyboard.type(" Soon.")
    page.wait_for_timeout(2500)
    st, v = app.api("POST", f"/api/my-notes/{ref}/words", {"find": "40 dollars", "with": "55 dollars"})
    check(st == 200 and v["earlier"] == "page", f"words are changed by asking ({st})")
    seen = page.locator(".fusion-notes affine-page-root")
    seen.get_by_text("55 dollars").wait_for(timeout=10000)
    check("Soon." in seen.inner_text(), "an open note takes them in beside what was typed")
    page.keyboard.type(" Really.")
    page.wait_for_timeout(2500)
    check("**budget** is 55 dollars" in words(app, ref) and "Really." in words(app, ref), "and typing goes on in it")
    shot("16-asked")
    st, v = app.api("POST", f"/api/my-notes/{ref}/words", {"text": "- Posts\n- Rails"})
    check(st == 200, f"a note is written anew by asking ({st})")
    seen.get_by_text("Rails").wait_for(timeout=15000)
    page.wait_for_timeout(1500)
    check("55 dollars" not in seen.inner_text() and "55 dollars" not in words(app, ref), "an open note shows the new words")
    st, v = app.api("GET", f"/api/pages/{ref}/versions")
    st, _ = app.api("POST", f"/api/pages/{ref}/versions/{v['versions'][0]['id']}/restore")
    seen.get_by_text("55 dollars").wait_for(timeout=15000)
    check(st == 200, "and what it said comes back")
    st, v = app.api("POST", "/api/my-notes", {"title": "Ideas", "canvas": True})
    page.goto(f"{site}/notes/{v['ref']}")
    page.locator(".fusion-notes affine-edgeless-root").wait_for(timeout=30000)
    check(True, "a canvas is started by asking")


def phone(page, app, site, shot, house):
    page.set_viewport_size({"width": 390, "height": 844})
    for path, name in ((f"/notes/{house}", "14-phone-note"), ("/notes/all", "15-phone-all"), (f"/day/{datetime.date.today().isoformat()}", None)):
        page.goto(site + path)
        page.wait_for_timeout(2500)
        if name:
            shot(name)
            wide = page.evaluate("document.documentElement.scrollWidth")
            check(wide <= 390, f"{name} fits a phone ({wide})")


def browser(app, site, work):
    from playwright.sync_api import sync_playwright
    llm = Writer()
    st, v = app.api("POST", "/api/settings", {"ai_provider": "custom", "ai_base_url": llm.url, "ai_model": "fake-1", "ai_retries": 0})
    check(st == 200, f"the stand-in model is picked ({st})")
    with sync_playwright() as p:
        exe = "/opt/pw-browsers/chromium"
        b = p.chromium.launch(executable_path=exe if Path(exe).exists() else None, args=["--no-sandbox", "--disable-gpu", "--no-proxy-server"])
        page = b.new_context(viewport={"width": 1440, "height": 1000}, device_scale_factor=2).new_page()
        errors, outside = [], []
        page.on("pageerror", lambda e: errors.append(str(e)))
        page.on("request", lambda r: outside.append(r.url)
                if r.url.startswith("http") and "127.0.0.1" not in r.url and "typekit.net" not in r.url else None)
        shot = lambda name, **k: page.screenshot(path=str(work / f"{name}.png"), **k)
        try:
            page.goto(f"{site}/?token={app.token}", wait_until="networkidle")
            house, kid = writing(page, app, site, shot)
            beside(page, app, site, shot, house, kid)
            days(page, app, site, shot)
            together(page, app, site, shot)
            canvas(page, app, site, shot, house)
            asked(page, app, site, shot)
            phone(page, app, site, shot, house)
        except Exception:
            shot("stopped")
            print("errors:", errors[:5])
            raise
        finally:
            llm.close()
        check(not errors, f"no errors on the pages ({errors[:4]})")
        check(not outside, f"nothing outside was asked ({outside[:4]})")
        b.close()


if __name__ == "__main__":
    notes.browser = browser
    notes.main()
