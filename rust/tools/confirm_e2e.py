"""What Fusion finds in pictures, videos, recordings and documents, and the questions it asks about it (ADR-222), with
the real app and the real models (downloaded once; keep them with FOUND_MODELS, a folder they're copied from and back to):

- by themselves, new files are looked at: things, what's happening and the kind of place, faces' and voices' gender
  and feelings, dates and times in text;
- the most common is asked first; Yes settles every find at least as sure in every file, Undo puts them back, No leaves
  the find out of results, and the next question is another one;
- gender and feelings switched off: nothing asks about them;
- in a browser: Review › What Fusion found (Yes, Undo, the two switches), a picture's and a recording's What's in it
  (No for this file only, a word added), on a computer and a phone, against WCAG 2.2 AA.

GOOGLE_PICTURES: the folder with MediaPipe's test pictures cats_and_dogs.jpg and portrait.jpg (as google_models_e2e.py).
FOUND_VOICES, optional: a folder with woman.wav and man.wav, saying some lines with feeling, openly
licensed, transcribed as any recording is; without it the voices aren't checked. After `npm --prefix web run build` and
`cargo build --release` in rust/app, with playwright and Pillow:
    GOOGLE_PICTURES=... SHOTS=... python3 -I rust/tools/confirm_e2e.py
Its work is CONFIRM_E2E_WORK, else PARITY_FIXTURES/confirm-e2e, removed at the end unless KEEP=1."""
import os
import shutil
import sqlite3
import sys
from pathlib import Path

from PIL import Image, ImageOps

sys.path.insert(0, str(Path(__file__).resolve().parent))
import capture_e2e as base  # noqa: E402  (the app, http and fixture helpers)
import gallery_e2e as gallery  # noqa: E402  (the web app beside it)
import objects_e2e as objects  # noqa: E402  (film(): a video of a picture)
import sources_e2e as sources  # noqa: E402  (resources(), old())

base.WORK = Path(os.environ.get("CONFIRM_E2E_WORK") or base.FIXTURES / "confirm-e2e")
check, until = base.check, base.until
VOICES = ("Woman", "Man")
MINE = {"pictures", "happening", "video-frames", "heard"}


def items(app, target, topic=None):
    _, a = app.api("GET", f"/api/questions/about/{target}")
    got = {f["topic"]: f["items"] for f in (a or {}).get("found", [])} if isinstance(a, dict) else {}
    return got if topic is None else got.get(topic, [])


def state(app, target, topic, label):
    return next((g["state"] for g in items(app, target, topic) if g["label"].lower() == label), None)


def ask(app, topic=""):
    st, q = app.api("GET", "/api/questions?n=100" + (f"&topic={topic}" if topic else ""))
    check(st == 200, f"the questions{' about ' + topic if topic else ''} are given ({st})") if st != 200 else None
    return (q or {}).get("questions", [])


def main():
    pictures = Path(os.environ.get("GOOGLE_PICTURES") or "")
    for need in ("cats_and_dogs.jpg", "portrait.jpg"):
        if not (pictures / need).is_file():
            raise SystemExit(f"GOOGLE_PICTURES: the folder with MediaPipe's test picture {need}")
    if base.WORK.exists():
        shutil.rmtree(base.WORK)
    base.WORK.mkdir(parents=True)
    home, env = base.make_home()
    env["FUSION_MODEL_DOWNLOAD"] = "1"
    kept = os.environ.get("FOUND_MODELS")
    for name, to in (("models", home / "models"), ("cache", base.WORK / "cache")):
        if kept and (Path(kept) / name).is_dir():
            shutil.copytree(Path(kept) / name, to, dirs_exist_ok=True)
    heard = os.environ.get("FOUND_VOICES")
    media = base.WORK / "in"
    media.mkdir()
    cats = Image.open(pictures / "cats_and_dogs.jpg")
    cats.save(media / "On the sofa.jpg", quality=92)
    ImageOps.mirror(cats).save(media / "The other way round.jpg", quality=92)
    shutil.copy(pictures / "portrait.jpg", media / "Portrait.jpg")
    objects.film(pictures / "cats_and_dogs.jpg", media / "Visit.mp4", sound=False)
    (media / "Trip.txt").write_text("The trip\n\nWe leave on 12 June 2027 at 15:30 from the north station.\nBring a coat.\n")
    if heard:
        for who in VOICES:
            shutil.copy(Path(heard) / f"{who.lower()}.wav", media / f"{who}.wav")
    for f in media.iterdir():
        sources.old(f)
    app = base.App(env, home)
    app.start()
    web = None
    try:
        _, flows = app.api("GET", "/api/flows")
        flows = (flows or {}).get("flows", [])
        by_itself = {f["id"] for f in flows if {"resource.added", "media.added", "media.transcribed"} & set(f.get("triggers", [])) and f.get("enabled", True)}
        check({"pictures", "happening", "video-frames", "sounds", "heard", "recording-place"} <= by_itself,
              f"everything looks by itself on a new home ({sorted(by_itself)})")
        # (only what this test reads runs, to be quick)
        off = {f: False for f in by_itself - MINE}
        app.api("POST", "/api/watch", {"path": str(media), "options": {"kinds": ["image", "video", "document"] + (["audio"] if heard else []), "flows": off}})
        app.api("POST", "/api/watch/scan", {})
        rows = until("the files", lambda: sources.resources(home, str(media)), lambda r: len(r) >= 5 + (len(VOICES) if heard else 0), 900) or []
        by = {Path(r[1]).stem: f"x{r[0]}" for r in rows}
        check(len(by) == 5 + (len(VOICES) if heard else 0), f"the files are in the library ({by})")
        seen(app, by)
        if heard:
            listened(app, by)
        settles(app, by)
        people(app)
        web = gallery.Web(app, env)
        browser(app, web.at, by, heard)
        if kept:
            for name, of in (("models", home / "models"), ("cache", base.WORK / "cache")):
                shutil.copytree(of, Path(kept) / name, dirs_exist_ok=True)
    finally:
        if web:
            web.proc.terminate()
        app.stop()
        if not os.environ.get("KEEP"):
            shutil.rmtree(base.WORK, ignore_errors=True)
    print(f"\n{len(base.PASSED)} passed, {len(base.FAILS)} failed")
    raise SystemExit(1 if base.FAILS else 0)


def seen(app, by):
    for name in ("On the sofa", "The other way round", "Visit"):
        got = until(f"things in {name}", lambda n=name: [g["label"].lower() for g in items(app, by[n], "things")], lambda g: "cat" in g, 420)
        check("cat" in (got or []), f"{name}: a cat is found by itself ({got})")
    got = until("the portrait's face", lambda: items(app, by["Portrait"], "gender"), bool, 300)
    check(bool(got) and got[0]["state"] == "waiting", f"the portrait's face has a guess that waits ({[(g['label'], g['confidence']) for g in got or []]})")
    got = until("the dates", lambda: [g["label"] for g in items(app, by["Trip"], "dates")], lambda g: len(g) >= 2, 240) or []
    check(any("12 June 2027" in g for g in got) and any("15:30" in g for g in got), f"the letter's date and time are read ({got})")
    until("what's happening everywhere", lambda: sum(1 for n in by if n != "Trip" and items(app, by[n])), lambda n: n >= 4, 240)
    print("     all found:", {n: {t: [g["label"] for g in l] for t, l in items(app, r).items()} for n, r in by.items()})


def listened(app, by):
    for who, topic, what in (("Woman", "gender", "woman"), ("Man", "gender", "man")):
        got = until(f"{who}'s voice", lambda w=who, t=topic: [g["label"] for g in items(app, by[w], t)], bool, 600) or []
        check(what in got, f"{who}'s voice: {topic} is guessed ({got})")
    # (the model names a feeling in few lines, and which one isn't promised: that one is found is)
    got = until("a voice's feeling", lambda: [g["label"] for w in VOICES for g in items(app, by[w], "feelings")], bool, 120) or []
    check(bool(got), f"a voice's feeling is guessed ({got})")


def settles(app, by):
    qs = ask(app)
    n = [q["covers"]["finds"] for q in qs]
    check(len(qs) > 2 and n == sorted(n, reverse=True), f"the most common is asked first ({[(q['question'], c) for q, c in zip(qs, n)][:8]})")
    q = next((q for q in ask(app, "things") if q["guess"].lower() == "cat"), None)
    check(bool(q), "it asks about the cat")
    if not q:
        return
    st, done = app.api("POST", f"/api/questions/{q['id']}/answer", {"answer": "yes", "find": q["clip"]["find"]})
    check(st == 200 and done["files"] >= 3, f"one Yes settles pictures and a video ({done})")
    three = ("On the sofa", "The other way round", "Visit")
    states = [state(app, by[t], "things", "cat") for t in three]
    check(states == ["yes"] * 3, f"each says it's confirmed ({states})")
    check(not any(x["id"] == q["id"] for x in ask(app)), "and it isn't asked again")
    _, hits = app.api("GET", "/api/resources/results?q=" + "label:cat%20confirmed:yes")
    check(isinstance(hits, dict) and bool(hits.get("results") or hits.get("hits")), f"search finds what's confirmed ({str(hits)[:160]})")
    st, _ = app.api("POST", "/api/questions/undo", {"undo": done["undo"]})
    states = [state(app, by[t], "things", "cat") for t in three]
    check(st == 200 and states == ["waiting"] * 3, f"Undo puts them back ({states})")
    # said not to be there: left out of results
    d = next((q for q in ask(app, "things") if q["guess"].lower() == "cat"), None)
    st, no = app.api("POST", f"/api/questions/{d['id']}/answer", {"answer": "no", "find": d["clip"]["find"]})
    _, waiting = app.api("GET", "/api/resources/results?q=" + "label:cat")
    _, said_no = app.api("GET", "/api/resources/results?q=" + "label:cat%20confirmed:no")
    where = lambda h: {x["resource_id"] for x in (h or {}).get("hits") or []}  # noqa: E731
    check(st == 200 and where(said_no) and not where(said_no) & where(waiting), f"No is left out of results (cats left in {where(waiting)}, none in {where(said_no)})")
    app.api("POST", "/api/questions/undo", {"undo": no["undo"]})
    # gender and feelings off
    app.api("POST", "/api/questions/settings", {"gender": False, "feelings": False})
    check(not ask(app, "gender") and not items(app, by["Portrait"], "gender"), "switched off, gender isn't asked about or shown")
    app.api("POST", "/api/questions/settings", {"gender": True, "feelings": True})
    check(bool(ask(app, "gender")), "switched on again, it is")


def people(app):
    """Who's who, names and links: the example library's own people, asked about, answered and undone."""
    get = lambda: (app.api("GET", "/api/questions?n=100&ask=person,voice,face,name,link")[1] or {}).get("questions", [])  # noqa: E731
    before = get()
    kinds = {q["ask"] for q in before}
    check("person" in kinds, f"people are asked about ({[(q['question'], q['covers']['finds']) for q in before][:8]})")
    for kind in sorted(kinds):
        q = next(q for q in before if q["ask"] == kind)
        said = {"answer": "other", "value": "Dana Reed"} if kind in ("voice", "face") else {"answer": "yes"}
        st, done = app.api("POST", f"/api/questions/{q['id']}/answer", {**said, "find": q["clip"]["find"]})
        gone = q["id"] not in {x["id"] for x in get()}
        st2, _ = app.api("POST", "/api/questions/undo", {"undo": (done or {}).get("undo")})
        back = q["id"] in {x["id"] for x in get()}
        check(st == 200 and gone and st2 == 200 and back, f"{q['question']} answered, not asked again, and back after Undo ({st}, {done}, {gone}, {st2}, {back})")


def browser(app, at, by, heard):
    from playwright.sync_api import sync_playwright

    import a11y_check
    shots = Path(os.environ["SHOTS"]) if os.environ.get("SHOTS") else None
    if shots:
        shots.mkdir(parents=True, exist_ok=True)

    def shot(page, name):
        if shots:
            page.wait_for_timeout(900)
            page.screenshot(path=shots / f"{name}.png")

    with sync_playwright() as p:
        b = p.chromium.launch(executable_path=gallery.CHROME, args=["--no-sandbox", "--disable-gpu", "--no-proxy-server"])
        c = b.new_context(viewport={"width": 1440, "height": 1000}, device_scale_factor=2)
        page = c.new_page()
        bad = []
        page.on("pageerror", lambda e: bad.append(str(e)))
        page.goto(f"{at}/review?part=found&token={app.token}")
        page.get_by_role("region", name="What Fusion looks for").wait_for(timeout=30000)
        card = page.get_by_text("Is this a cat?").first
        card.wait_for(timeout=30000)
        page.locator(".fu-crop img, .fu-crop canvas, .fu-crop").first.wait_for(timeout=20000)
        shot(page, "review")
        gallery.axe(page, a11y_check, "Review › What Fusion found")
        page.get_by_role("button", name="Yes", exact=False).first.click()
        page.get_by_text("settled").first.wait_for(timeout=15000)
        check(True, "Yes on Review says how much it settled")
        shot(page, "answered")
        page.get_by_role("button", name="Undo").first.click()
        page.wait_for_timeout(1500)
        check(len(ask(app)) > 0 and not any(g["state"] == "yes" for r in by.values() for l in items(app, r).values() for g in l), "Undo on Review puts it back")

        page.goto(f"{at}/review?part=names")
        page.get_by_text("Is this ").first.wait_for(timeout=30000)
        shot(page, "review-names")
        gallery.axe(page, a11y_check, "Review › Names")

        page.goto(f"{at}/resource/{by['On the sofa']}")
        part = page.locator(".fu-whatsin").first
        part.get_by_role("heading", name="Things").wait_for(timeout=30000)
        part.scroll_into_view_if_needed()
        shot(page, "picture")
        gallery.axe(page, a11y_check, "a picture's What's in it")
        part.get_by_role("button", name="No: Cat").click()
        part.get_by_role("button", name="Ask again: Cat").wait_for(timeout=15000)
        check(state(app, by["On the sofa"], "things", "cat") == "no" and state(app, by["The other way round"], "things", "cat") == "waiting",
              "No on a file's own page is for that file only")
        part.get_by_role("textbox", name="What it is").fill("cushion")
        page.keyboard.press("Enter")
        part.get_by_text("Added by you").wait_for(timeout=15000)
        check(state(app, by["On the sofa"], "things", "cushion") == "yes", "a word it missed is added, confirmed")

        if heard:
            con = sqlite3.connect(f"file:{app.home / 'pytts.db'}?mode=ro", uri=True)
            media, = con.execute("SELECT media_id FROM resources WHERE id = ?", (int(by["Woman"][1:]),)).fetchone()
            con.close()
            page.goto(f"{at}/file/{media}?tab=found")
            part = page.locator(".fu-whatsin").first
            part.get_by_role("heading", name="Voices and faces").wait_for(timeout=30000)
            shot(page, "recording")
            gallery.axe(page, a11y_check, "a recording's What's in it")
        check(not bad, f"no errors on the pages ({bad[:3]})")
        c.close()

        phone = b.new_context(viewport={"width": 390, "height": 844}, device_scale_factor=2, is_mobile=True, has_touch=True)
        page = phone.new_page()
        for name, path in (("phone-review", "/review?part=found&"), ("phone-picture", f"/resource/{by['On the sofa']}?")):
            page.goto(f"{at}{path}token={app.token}")
            page.locator(".fu-whatsin, .fu-foundhead").first.wait_for(timeout=30000)
            page.wait_for_timeout(1500)
            wide = page.evaluate("document.documentElement.scrollWidth")
            check(wide <= 390, f"{name} fits ({wide})")
            shot(page, name)
        b.close()


if __name__ == "__main__":
    main()
