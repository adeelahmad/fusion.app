"""Documents about people, and family (ADR-148), end to end with the real app and invented people. Real PDFs are
dropped on the page, the built-in `document` workflow reads them, and what Fusion suggests is filed. It counts what a
person has to press for each job, and fails when one takes more than it should:

- one file dropped on a person's page: 1
- a folder of six dropped on Documents: 1 for all of them
- a newer passport, with the old one marked as replaced: 1
- an expiry coming up: 1
- a birthday a document says: 1

It also tries: a section and a kind of the person's own, renamed, moved, taken away and put back (ADR-193); files chosen rather
than dropped, and one that's nobody's; birthdays added, changed, linked and told about; family said once and read both ways, a document of two people, an email's attachment, a hidden number
(not in lists, not to a connected app, not to an AI model elsewhere, not in the log), what's left out staying out, Undo, the document itself on the page
(a PDF, a Word file, a spreadsheet, a text, a picture),
and the pages at a desktop's and a phone's size, with screenshots.

    PARITY_FIXTURES=~/scratch/fixtures python3 rust/tools/papers_e2e.py   # KEEP=1 keeps the screenshots

Needs the release binary (with the web app built) and Playwright. The only AI model is a stand-in (tests/fake_llm.py).
"""

import base64
import datetime
import json
import os
import shutil
import socket
import sqlite3
import struct
import subprocess
import sys
import urllib.parse
import zipfile
import zlib
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import capture_e2e as base  # noqa: E402  (the app, http and fixture helpers)
from catch_up_e2e import print_of  # noqa: E402

sys.path.insert(0, str(base.ROOT / "tests"))
from fake_llm import FakeLLM  # noqa: E402

base.WORK = Path(os.environ.get("PAPERS_E2E_WORK") or base.FIXTURES / "papers-e2e")
check, until = base.check, base.until
NOW = datetime.date.today()
TAPS = {}


def day(days):
    return (NOW + datetime.timedelta(days=days)).strftime("%d %b %Y")


def pdf(path, lines):
    """A one-page PDF with these lines as real text."""
    esc = lambda s: s.replace("\\", r"\\").replace("(", r"\(").replace(")", r"\)")  # noqa: E731
    text = "BT /F1 12 Tf 60 780 Td 18 TL " + " ".join(f"({esc(x)}) Tj T*" for x in lines) + " ET"
    objs = ["<< /Type /Catalog /Pages 2 0 R >>", "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>",
            f"<< /Length {len(text)} >>\nstream\n{text}\nendstream", "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>"]
    out, at = "%PDF-1.4\n", []
    for n, o in enumerate(objs, 1):
        at.append(len(out))
        out += f"{n} 0 obj\n{o}\nendobj\n"
    xref = len(out)
    out += f"xref\n0 {len(objs) + 1}\n0000000000 65535 f \n" + "".join(f"{a:010d} 00000 n \n" for a in at)
    out += f"trailer << /Size {len(objs) + 1} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n"
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(out.encode("latin-1"))
    return path


def passport(path, name, number, issued, expires):
    return pdf(path, ["PASSPORT", "Republic of Examples", f"Passport No: {number}", f"Full name: {name}", "Nationality: Example",
                      "Date of birth: 04 Mar 2015", "Place of birth: Northtown", f"Date of issue: {issued}", f"Date of expiry: {expires}"])


def make_files(work):
    """Everyone and everything here is made up."""
    f = work / "files"
    folder = f / "Family papers"
    made = {
        "passport": passport(f / "scan0001.pdf", "Omar Rivers", "EX1112223", day(-1700), day(100)),
        "newer": passport(f / "scan0099.pdf", "Omar Rivers", "EX9998887", day(-5), day(1800)),
        "form": pdf(f / "consent form.pdf", ["Excursion", "Please bring a hat and water."]),
        "folder": folder,
    }
    pdf(folder / "report term 4.pdf", ["Northtown Primary School", "Semester Report", "Student: Hana Rivers", "Year: 4", "Term: 4", "Attendance: 96%"])
    pdf(folder / "report term 2.pdf", ["Northtown Primary School", "Semester Report", "Student: Omar Rivers", "Year: 6", "Term: 2", "Attendance: 98%"])
    pdf(folder / "house" / "agreement.pdf", ["Residential Tenancy Agreement", "Tenant: Alex Rivers", "Tenant: Sara Rivers", "Landlord: Example Homes",
                                             f"Lease start date: {day(-100)}", f"Lease end date: {day(265)}"])
    pdf(folder / "health" / "shots.pdf", ["Immunisation History Statement", "Name: Hana Rivers", "Date of birth: 09 Sep 2017", "Vaccine: MMR", f"Date given: {day(-400)}"])
    passport(folder / "sara.pdf", "Sara Rivers", "EX5556667", day(-900), day(1500))
    pdf(folder / "car.pdf", ["Car Insurance", "Certificate of Insurance", "Policy holder: Sara Rivers", "Policy number: 7788990011", f"Start date: {day(-30)}", f"Expiry date: {day(335)}"])
    (folder / ".DS_Store").write_bytes(b"x")
    att = pdf(f / "att.pdf", ["Certificate of Achievement", "This is to certify that", "Name: Hana Rivers", "has been awarded first place", f"Date of issue: {day(-20)}"])
    made["email"] = f / "award.eml"
    made["email"].write_text("\r\n".join([
        "From: Northtown Primary <office@school.example>", "To: alex@home.example", "Subject: Hana's award", "Message-ID: <award-1@school.example>",
        f"Date: {(NOW - datetime.timedelta(days=2)).strftime('%a, %d %b %Y')} 09:00:00 +0000", "MIME-Version: 1.0", 'Content-Type: multipart/mixed; boundary="b1"', "",
        "--b1", "Content-Type: text/plain; charset=utf-8", "", "Congratulations! The certificate is attached.", "",
        "--b1", 'Content-Type: application/pdf; name="award.pdf"', 'Content-Disposition: attachment; filename="award.pdf"', "Content-Transfer-Encoding: base64", "",
        base64.b64encode(att.read_bytes()).decode(), "--b1--", ""]))
    att.unlink()
    return made


def zipped(path, parts):
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
        for name, body in parts.items():
            z.writestr(name, '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>' + body)
    return path


def other_kinds(folder):
    """A Word file, a spreadsheet, a plain text and a picture: what's in each, made up."""
    folder.mkdir(parents=True)
    w = 'xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"'
    r = 'xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"'
    x = 'xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"'
    rel = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
    types_of = lambda *t: '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/>' + "".join(f'<Override PartName="{a}" ContentType="application/vnd.openxmlformats-officedocument.{b}+xml"/>' for a, b in t) + "</Types>"  # noqa: E731
    rels = lambda *t: '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">' + "".join(f'<Relationship Id="{i}" Type="{rel}/{k}" Target="{to}"{more}/>' for i, k, to, more in t) + "</Relationships>"  # noqa: E731
    zipped(folder / "camp letter.docx", {
        "[Content_Types].xml": types_of(("/word/document.xml", "wordprocessingml.document.main")),
        "_rels/.rels": rels(("r1", "officeDocument", "word/document.xml", "")),
        "word/_rels/document.xml.rels": rels(("r1", "hyperlink", "javascript:document.title='ran'", ' TargetMode="External"'), ("r2", "hyperlink", "https://camp.example/", ' TargetMode="External"')),
        "word/document.xml": f"""<w:document {w} {r}><w:body><w:p><w:pPr><w:jc w:val="center"/></w:pPr><w:r><w:rPr><w:b/><w:sz w:val="40"/></w:rPr><w:t>Summer camp</w:t></w:r></w:p>
<w:p><w:r><w:t>Hana needs a tent, a torch and a hat.</w:t></w:r></w:p><w:p><w:hyperlink r:id="r1"><w:r><w:t>A bad link</w:t></w:r></w:hyperlink></w:p><w:p><w:hyperlink r:id="r2"><w:r><w:t>The camp's page</w:t></w:r></w:hyperlink></w:p>
<w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr></w:body></w:document>"""})
    cell = lambda at, v: f'<c r="{at}" t="inlineStr"><is><t>{v}</t></is></c>'  # noqa: E731
    sheet = lambda rows: f"<worksheet {x}><sheetData>" + "".join(f'<row r="{i}">' + "".join(cell("ABC"[j] + str(i), v) for j, v in enumerate(row)) + "</row>" for i, row in enumerate(rows, 1)) + "</sheetData></worksheet>"  # noqa: E731
    zipped(folder / "bills.xlsx", {
        "[Content_Types].xml": types_of(("/xl/workbook.xml", "spreadsheetml.sheet.main"), ("/xl/worksheets/sheet1.xml", "spreadsheetml.worksheet"), ("/xl/worksheets/sheet2.xml", "spreadsheetml.worksheet")),
        "_rels/.rels": rels(("r1", "officeDocument", "xl/workbook.xml", "")),
        "xl/_rels/workbook.xml.rels": rels(("r1", "worksheet", "worksheets/sheet1.xml", ""), ("r2", "worksheet", "worksheets/sheet2.xml", "")),
        "xl/workbook.xml": f'<workbook {x} {r}><sheets><sheet name="Power" sheetId="1" r:id="r1"/><sheet name="Water" sheetId="2" r:id="r2"/></sheets></workbook>',
        "xl/worksheets/sheet1.xml": sheet([["Month", "Paid"], ["March", "81.20"], ["June", "96.75"]]),
        "xl/worksheets/sheet2.xml": sheet([["Month", "Paid"], ["April", "40.10"]])})
    (folder / "wifi at home.txt").write_text("How to get on the wifi\n\nPick Rivers House, then ask Sara.\n")
    rows = b"".join(b"\0" + bytes(v for px in range(240) for v in ((40, 120, 200) if (px // 40 + y // 40) % 2 else (250, 240, 220))) for y in range(160))
    chunk = lambda k, d: struct.pack(">I", len(d)) + k + d + struct.pack(">I", zlib.crc32(k + d))  # noqa: E731
    (folder / "drawing.png").write_bytes(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", 240, 160, 8, 2, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(rows)) + chunk(b"IEND", b""))
    return folder


def drawn(img):
    """Whether a picture is on the page with something in it."""
    img.wait_for()
    return img.evaluate("async e => { await e.decode().catch(() => {}); return e.complete && e.naturalWidth > 50; }")


def accessible(page, what):
    """The page as it stands against WCAG 2.2 AA (a11y_check.py opens it with nothing filed)."""
    page.wait_for_function("!document.querySelector('[aria-busy=true]')")  # (what's being read again is dimmed)
    page.wait_for_timeout(500)
    page.evaluate((base.ROOT / "web" / "node_modules" / "axe-core" / "axe.min.js").read_text())
    got = page.evaluate("async () => (await axe.run(document, {runOnly: ['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa', 'wcag22aa']})).violations.map(v => [v.id, v.nodes.slice(0, 3).map(n => n.html.slice(0, 160))])")
    check(not got, f"{what}: nothing against WCAG 2.2 AA ({got})")


def what_is_in_them(app, page, hand, site, shot, work):
    """The documents themselves on the pages: a PDF, a Word file, a spreadsheet, a text and a picture."""
    folder = other_kinds(work / "files" / "Other kinds")
    page.goto(f"{site}/papers", wait_until="networkidle")
    hand.drop(page.locator(".fu-droppage"), folder)
    names = {"camp letter.docx", "bills.xlsx", "wifi at home.txt", "drawing.png"}
    have = lambda: {c["name"]: c["ref"] for c in app.api("GET", "/api/search/all?every=1&per=100&quiet=1")[1]["results"] if c["name"] in names}  # noqa: E731
    refs = until("the four are in the library", have, lambda h: set(h) == names, 90)
    for name, ref in refs.items():
        code, got = app.api("PUT", f"/api/papers/{ref}", {"people": ["Sara Rivers"], "type": "", "section": "other", "title": name.rsplit(".", 1)[0].capitalize(), "fields": []})
        check(code == 200, f"{name} is filed ({got if code != 200 else code})")
    page.goto(f"{site}/papers?person=Sara%20Rivers", wait_until="networkidle")
    inside = page.get_by_role("complementary").get_by_role("region", name="What’s in")
    pick = lambda n: page.locator(".fu-papergrid").get_by_role("button", name=n).click()  # noqa: E731
    pick("Passport")
    check(drawn(inside.get_by_role("img", name="Page 1 of 1")), "a PDF's page is on the page")
    shot(page, "23-pdf-shown")
    pick("Camp letter")
    inside.get_by_text("Hana needs a tent").wait_for()
    check(inside.locator("section.fu-docx").count() == 1, "a Word file is laid out as a page")
    links = inside.locator("a").evaluate_all("l => l.map(a => a.getAttribute('href'))")
    check(links == [None, "https://camp.example/"], f"a link in it that isn't an address leads nowhere ({links})")
    shot(page, "24-word-shown")
    pick("Bills")
    inside.get_by_role("cell", name="96.75").wait_for()
    inside.get_by_role("button", name="Water").click()
    inside.get_by_role("cell", name="40.10").wait_for()
    check(True, "a spreadsheet shows its rows, sheet by sheet")
    shot(page, "25-sheet-shown")
    accessible(page, "documents by their pages, a spreadsheet shown")
    pick("Wifi at home")
    inside.get_by_text("Pick Rivers House, then ask Sara.").wait_for()
    pick("Drawing")
    check(drawn(inside.locator("img.fu-pvpicture")), "a text shows its words, a picture itself")
    small = page.locator(".fu-papergrid .fu-pvthumb")
    page.wait_for_timeout(1500)
    say = small.evaluate_all("l => l.map(e => e.querySelector('img') ? 'page' : e.querySelector('.fu-pvstart') ? 'words' : 'icon')")
    check("icon" not in say and "words" in say and "page" in say, f"every one in the list shows how it starts ({say})")
    page.get_by_role("radio", name="List").or_(page.get_by_role("button", name="List", exact=True)).first.click()
    page.locator(".fu-row .fu-paperthumb").first.wait_for()
    shot(page, "26-documents-list")
    page.get_by_role("radio", name="Pages").or_(page.get_by_role("button", name="Pages", exact=True)).first.click()
    page.goto(f"{site}/resources?tab=all&kind=document", wait_until="networkidle")
    page.locator(".fu-rowpage .fu-pvthumb").first.wait_for()
    page.get_by_role("complementary").get_by_role("region", name="What’s in").wait_for()
    shot(page, "27-library-documents")
    accessible(page, "the library's documents")
    page.goto(f"{site}/resource/{refs['camp letter.docx']}", wait_until="networkidle")
    page.get_by_role("region", name="What’s in").get_by_text("Hana needs a tent").wait_for()
    shot(page, "28-word-page")
    accessible(page, "a Word file's own page")
    check(page.title() != "ran", "nothing in a document runs")
    # one whose file has gone still says so, and shows the words read in it
    (home_file := Path(app.api("GET", f"/api/resources/{refs['wifi at home.txt']}")[1]["path"])).rename(home_file.with_suffix(".away"))
    code, got = app.api("GET", f"/api/resources/{refs['wifi at home.txt']}/shown")
    home_file.with_suffix(".away").rename(home_file)
    check(code in (404, 400) and "isn't on this computer" in json.dumps(got, ensure_ascii=False), f"a file that isn't there says so ({code} {got})")


def papers(app, **q):
    return app.api("GET", "/api/papers" + ("?" + urllib.parse.urlencode(q) if q else ""))[1]


def types(items):
    return sorted(f"{p['type_name']}: {' + '.join(p['people'])}" for p in items)


class Hand:
    """The person's hand: every press is counted; dropping files isn't one."""

    def __init__(self, page):
        self.page, self.n, self.cdp = page, 0, page.context.new_cdp_session(page)

    def press(self, where):
        self.n += 1
        where.click()

    def drop(self, on, *paths):
        self.page.wait_for_timeout(1000)  # (while a message slides in, the page takes no drop; no hand is that quick)
        on.evaluate("e => e.scrollIntoView({block: 'start'})")
        box = on.bounding_box()
        at = {"x": box["x"] + min(box["width"], 600) / 2, "y": box["y"] + 120, "data": {"items": [], "files": [str(p) for p in paths], "dragOperationsMask": 1}}
        for kind in ("dragEnter", "dragOver", "drop"):
            self.cdp.send("Input.dispatchDragEvent", {"type": kind, **at})

    def job(self, what, most):
        TAPS[what] = self.n
        check(self.n <= most, f"{what}: {self.n} press{'' if self.n == 1 else 'es'}")
        self.n = 0


def your_own(app, page, hand, site, shot, work):
    """Sections and kinds of the person's own, a file chosen rather than dropped, and birthdays (ADR-193)."""
    setup = lambda: app.api("GET", "/api/papers/setup")[1]  # noqa: E731
    names = lambda: [s["name"] for s in setup()["sections"] if not s["removed"]]  # noqa: E731
    box = lambda: page.get_by_role("dialog")  # noqa: E731
    page.goto(f"{site}/papers/setup", wait_until="networkidle")
    page.get_by_role("button", name="Add a section").click()
    box().get_by_label("Name").fill("Pets")
    box().get_by_role("button", name="Save").click()
    until("the section is there", names, lambda n: "Pets" in n, 10)
    page.get_by_role("button", name="Add one to Pets").click()
    box().get_by_label("Name", exact=True).fill("Vet record")
    box().get_by_label("Words on it").fill("vet record\nmicrochip")
    box().get_by_role("button", name="Add a field").click()
    box().get_by_role("textbox", name="Name of the field").or_(box().get_by_role("combobox", name="Name of the field")).fill("Animal")
    shot(page, "14-new-kind")
    box().get_by_role("button", name="Add", exact=True).click()
    until("the kind is there", lambda: [k["name"] for k in setup()["types"] if k["own"]], lambda k: k == ["Vet record"], 10)
    page.get_by_role("button", name="Move Pets up").click()
    until("moved up", names, lambda n: n.index("Pets") == len(n) - 2 or n[-1] != "Pets", 10)
    page.get_by_role("button", name="Rename Health").click()
    box().get_by_label("Name").fill("Doctors")
    box().get_by_role("button", name="Save").click()
    until("renamed", names, lambda n: "Doctors" in n and "Health" not in n, 10)
    check(any(p["section_name"] == "Doctors" for p in papers(app, person="Hana Rivers")["items"]), "a renamed section keeps its documents")
    page.get_by_role("button", name="Take away Doctors").click()
    box().get_by_label("Move them to").select_option(label="Other")
    shot(page, "15-take-away")
    box().get_by_role("button", name="Take it away").click()
    until("taken away", names, lambda n: "Doctors" not in n, 10)
    check(any(p["type_name"] == "Vaccination record" and p["section_name"] == "Other" for p in papers(app, person="Hana Rivers")["items"]), "its documents move where the person said; none is lost")
    page.get_by_role("button", name="Put back Doctors").click()
    until("put back", names, lambda n: "Doctors" in n, 10)
    shot(page, "16-setup")

    # chosen, not dropped; recognised by the person's own words, and nobody's
    vet = pdf(work / "files" / "milo.pdf", ["Northtown Vets", "Vet record", "Animal: Milo", "Microchip 900 000 000"])
    page.goto(f"{site}/papers", wait_until="networkidle")
    with page.expect_file_chooser() as fc:
        page.locator(".fu-droparea button").first.click()
    fc.value.set_files(str(vet))
    got = until("the vet record is recognised", lambda: papers(app, state="waiting")["items"], lambda i: [p["type_name"] for p in i] == ["Vet record"], 90)
    check([(p["section_name"], [(f["label"], f["value"]) for f in p["fields"]]) for p in got] == [("Pets", [("Animal", "Milo")])], f"a kind of your own is recognised, read and put in its section ({got})")
    page.get_by_role("button", name="Say whose: Vet record").click()
    box().get_by_role("button", name="File it").click()
    page.get_by_text("Filed in Pets").wait_for()
    until("filed under nobody", lambda: [p["people"] for p in papers(app, q="milo")["items"]], lambda p: p == [[]], 10)

    # birthdays: one a passport says, one written down, a change, a link, the line on Home
    dates = lambda: app.api("GET", "/api/dates")[1]  # noqa: E731
    hand.n = 0
    page.goto(f"{site}/birthdays", wait_until="networkidle")
    shot(page, "17-birthdays-asked")
    hand.press(page.get_by_role("button", name="Yes: Omar Rivers’ birthday is 4 March 2015"))
    until("it's written down", lambda: [(d["person"], d["date"]) for d in dates()["items"]], lambda d: d == [("Omar Rivers", "2015-03-04")], 10)
    hand.job("a birthday a document says", 1)
    soon = NOW + datetime.timedelta(days=3)
    page.get_by_role("button", name="Add a birthday").click()
    box().get_by_label("Who").fill("Noor Rivers")
    box().get_by_role("combobox", name="Day", exact=True).select_option(str(soon.day))
    box().get_by_role("combobox", name="Month").select_option(str(soon.month))
    note = box().get_by_role("textbox", name="Note")
    note.click()
    note.press_sequentially("Likes roses. Ask @Lina", delay=40)
    page.get_by_role("listbox", name="Things to link").get_by_role("option").first.click()
    shot(page, "18-add-birthday")
    box().get_by_role("button", name="Add", exact=True).click()
    until("Noor's is there", lambda: [d["person"] for d in dates()["items"]], lambda d: d[0] == "Noor Rivers", 10)
    noor = dates()["items"][0]
    check(noor["in_days"] == 3 and noor["year"] is None and "[@Lina Rivers](/" in noor["note"], f"in 3 days, no year needed, with a link in the note ({noor})")
    page.goto(f"{site}/birthdays/{noor['id']}", wait_until="networkidle")
    page.get_by_role("complementary").get_by_role("link", name="@Lina Rivers").wait_for()
    shot(page, "19-birthdays")
    page.goto(f"{site}/people/Omar%20Rivers", wait_until="networkidle")
    page.get_by_role("region", name="Omar Rivers’ birthday and other days").get_by_text("4 March 2015").wait_for()
    page.goto(f"{site}/", wait_until="networkidle")
    page.get_by_text("Noor Rivers’ birthday is in 3 days").wait_for()
    shot(page, "20-home")
    page.goto(f"{site}/birthdays/{noor['id']}", wait_until="networkidle")
    page.get_by_role("button", name="Remove", exact=True).click()
    until("removed", lambda: len(dates()["items"]), lambda n: n == 1, 10)
    page.get_by_role("button", name="Undo").first.click()
    until("Undo brings it back, note and all", lambda: dates()["items"], lambda d: len(d) == 2 and d[0]["note"] == noor["note"], 10)


def the_pages(app, env, work, files):
    from playwright.sync_api import sync_playwright
    port = base.free_port()
    web = subprocess.Popen([str(base.RUST), "ui", "--port", str(port), "--api", f"http://127.0.0.1:{app.port}"], env=env,
                           cwd=str(work), stdout=open(work / "ui.log", "a"), stderr=subprocess.STDOUT)
    site = f"http://127.0.0.1:{port}"
    chrome = next((c for c in ("/usr/bin/google-chrome", "/opt/pw-browsers/chromium",
                               "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome") if Path(c).exists()), None)

    def answers():
        try:
            return base.http("GET", site + "/")[0]
        except OSError:
            return None
    try:
        until("the web app answers", answers, lambda s: s == 200, 30)
        with sync_playwright() as p:
            b = p.chromium.launch(executable_path=chrome, args=["--no-sandbox", "--disable-gpu", "--no-proxy-server"])
            page = b.new_page(viewport={"width": 1440, "height": 1000}, device_scale_factor=2)
            page.set_default_timeout(30000)
            errors = []
            page.on("pageerror", lambda e: errors.append(str(e)))
            hand = Hand(page)
            shot = lambda q, n: (q.wait_for_timeout(500), q.screenshot(path=str(work / f"{n}.png")))  # noqa: E731
            page.goto(f"{site}/?token={app.token}", wait_until="networkidle")

            # family: said once, reads both ways; new names become people
            page.goto(f"{site}/family", wait_until="networkidle")
            for word, name in (("wife", "Sara Rivers"), ("son", "Omar Rivers"), ("mother", "Noor Rivers"), ("sister", "Lina Rivers"), ("friend", "Priya")):
                form = page.locator("form.fu-tieform").first
                form.locator("input").nth(0).fill(word)
                form.locator("input").nth(1).fill(name)
                hand.press(form.get_by_role("button", name="Add"))
                until(f"{name} is there", lambda n=name: [x["name"] for x in app.api("GET", "/api/family")[1]["people"]], lambda s, n=name: n in s, 10)
                page.wait_for_timeout(300)
            hand.job("five relationships", 5)
            app.api("POST", "/api/family/ties", {"person": "Omar Rivers", "other": "Hana Rivers", "word": "sister"})
            page.goto(f"{site}/family", wait_until="networkidle")
            page.get_by_role("heading", name="Is Sara Rivers Omar Rivers’s wife?").count()
            shot(page, "1-family-questions")
            for _ in range(8):
                yes = page.get_by_role("region", name="Is this right?").get_by_role("button", name="Yes")
                if not yes.count():
                    break
                before = len(app.api("GET", "/api/family")[1]["ties"])
                yes.first.click()
                until("it's kept", lambda: len(app.api("GET", "/api/family")[1]["ties"]), lambda n, w=before: n > w, 10)
                page.wait_for_timeout(500)
            fam = app.api("GET", "/api/family")[1]
            say = {(t["src_name"], t["src_word"], t["dst_name"]) for t in fam["ties"]} | {(t["dst_name"], t["dst_word"], t["src_name"]) for t in fam["ties"]}
            check(("Omar Rivers", "son", "Alex Rivers") in say and ("Alex Rivers", "parent", "Omar Rivers") in say, "said once, it reads both ways")
            check(any(t[0] == "Sara Rivers" and t[2] == "Hana Rivers" for t in say) and any(t[0] == "Lina Rivers" and t[2] == "Noor Rivers" for t in say), f"a yes to a question adds it ({len(say)})")
            page.keyboard.press("Escape")
            shot(page, "2-family")
            hand.n = 0

            # one file on a person's page
            page.goto(f"{site}/people/Omar%20Rivers", wait_until="networkidle")
            hand.drop(page.locator(".fu-droppage"), files["passport"])  # anywhere on the page: it opens their documents
            tab = page.locator(".fu-papertab")
            hand.press(tab.get_by_role("button", name="File it: Passport"))
            page.get_by_text("Filed under Omar Rivers", exact=True).wait_for()
            hand.job("one file on a person's page", 1)
            until("it's filed", lambda: types(papers(app, person="Omar Rivers")["items"]), lambda t: t == ["Passport: Omar Rivers"], 15)
            shot(page, "3-person-documents")
            aside = page.get_by_role("complementary", name="About scan0001.pdf")
            check("EX1112223" not in page.locator("body").inner_text(), "the number is hidden until it's shown")
            aside.get_by_role("button", name="Show Number").click()
            aside.get_by_text("EX1112223").wait_for()
            check(True, "Show shows it")

            # a folder on Documents, folders in it too
            page.goto(f"{site}/papers", wait_until="networkidle")
            hand.drop(page.locator(".fu-droppage"), files["folder"])
            until("all six are read", lambda: types(papers(app, state="waiting")["items"]), lambda t: len(t) == 6, 120)
            every = page.get_by_role("button", name="File all 6")
            every.wait_for()
            shot(page, "4-folder-waiting")
            hand.press(every)
            page.get_by_text("6 documents filed").wait_for()
            hand.job("a folder of six files", 1)
            got = types(papers(app)["items"])
            check(got == ["Car insurance: Sara Rivers", "Home lease: Alex Rivers + Sara Rivers", "Passport: Omar Rivers", "Passport: Sara Rivers", "School report: Hana Rivers",
                          "School report: Omar Rivers", "Vaccination record: Hana Rivers"], f"each is under whose it is, the lease under both ({got})")

            # a newer passport takes the old one's place
            hand.drop(page.locator(".fu-droppage"), files["newer"])
            page.get_by_text("takes the place of “scan0001.pdf”").first.wait_for(timeout=60000)
            shot(page, "5-newer-passport")
            hand.press(page.get_by_role("button", name="File it: Passport"))
            page.get_by_text("“scan0001.pdf” is marked as replaced").wait_for()
            hand.job("a newer version, the old one marked as replaced", 1)
            both = {x["name"]: x for x in papers(app, person="Omar Rivers")["items"]}
            check(both["scan0001.pdf"]["old"] and both["scan0001.pdf"]["replaced_by"]["title"] == "scan0099.pdf" and not both["scan0099.pdf"]["old"], "the old one says what replaced it")
            page.get_by_role("button", name="Undo").first.click()
            until("Undo", lambda: {x["name"]: x["old"] for x in papers(app, person="Omar Rivers")["items"]}, lambda s: s == {"scan0001.pdf": False}, 15)
            check(papers(app)["waiting"] == 1, "Undo puts both back as they were")

            # what's running out, in To review
            check([x["name"] for x in papers(app, due="1")["items"]] == ["scan0001.pdf"], "a passport with 100 days left comes up by itself")
            page.goto(f"{site}/review?part=papers", wait_until="networkidle")
            page.get_by_role("button", name="Got it").wait_for()
            shot(page, "6-review")
            hand.press(page.get_by_role("button", name="Got it"))
            until("it's known", lambda: papers(app)["due"], lambda n: n == 0, 15)
            hand.job("an expiry coming up", 1)
            page.get_by_role("button", name="File it").first.click()
            until("filed from To review", lambda: papers(app)["waiting"], lambda n: n == 0, 15)
            check(papers(app)["waiting"] == 0, "a suggestion is filed from To review too")

            # an email's attachment
            page.goto(f"{site}/papers", wait_until="networkidle")
            hand.drop(page.locator(".fu-droppage"), files["email"])
            got = until("the attachment is suggested", lambda: types(papers(app, state="waiting")["items"]), lambda t: t == ["Certificate or degree: Hana Rivers"], 90)
            check(got == ["Certificate or degree: Hana Rivers"], f"an email's attachment is suggested, not the email ({got})")
            page.get_by_role("button", name="No: Certificate").click()
            until("left out", lambda: papers(app)["waiting"], lambda n: n == 0, 15)
            app.api("POST", "/api/papers/look", {"wait": True})
            check(papers(app)["waiting"] == 0, "what was left out isn't asked again")

            # what Fusion can't place, dropped on a person's page, isn't lost
            hand.n = 0
            page.goto(f"{site}/people/Omar%20Rivers?tab=papers", wait_until="networkidle")
            hand.drop(page.locator(".fu-droppage"), files["form"])
            hand.press(page.get_by_role("button", name="File it: consent form.pdf"))
            until("it's filed", lambda: papers(app, person="Omar Rivers", q="consent")["items"], lambda i: len(i) == 1, 15)
            hand.job("a file Fusion doesn't recognise, on a person's page", 1)

            # changing one by hand: a field, a second person
            page.goto(f"{site}/papers?person=Hana%20Rivers", wait_until="networkidle")
            page.get_by_role("button", name="Vaccination record").click()
            page.get_by_role("button", name="Change", exact=True).click()
            dialog = page.get_by_role("dialog")
            dialog.get_by_role("button", name="Add a field").click()
            dialog.get_by_role("textbox", name="Name of the field").fill("Clinic")
            dialog.get_by_role("textbox", name="Clinic").last.fill("Northtown Clinic")
            shot(page, "7-change")
            dialog.get_by_role("button", name="Save").click()
            until("the field is kept", lambda: [f["label"] for f in papers(app, person="Hana Rivers", q="Northtown Clinic")["items"][:1] and papers(app, person="Hana Rivers", q="Northtown Clinic")["items"][0]["fields"]], lambda s: "Clinic" in s, 15)
            check(True, "a field of your own is kept")
            page.goto(f"{site}/papers", wait_until="networkidle")
            page.get_by_role("heading", name="Identity").wait_for()
            shot(page, "8-documents")
            page.goto(f"{site}/people/Omar%20Rivers", wait_until="networkidle")
            page.get_by_role("region", name="Omar Rivers’s family").wait_for()
            shot(page, "9-person-page")
            your_own(app, page, hand, site, shot, work)
            what_is_in_them(app, page, hand, site, shot, work)

            phone = b.new_context(viewport={"width": 390, "height": 844}, device_scale_factor=3, is_mobile=True, has_touch=True, storage_state=page.context.storage_state())
            q = phone.new_page()
            q.on("pageerror", lambda e: errors.append(str(e)))
            q.goto(f"{site}/?token={app.token}", wait_until="networkidle")
            for n, where in (("10-phone-family", "/family"), ("11-phone-documents", "/papers"), ("12-phone-person", "/people/Omar%20Rivers?tab=papers"),
                             ("21-phone-setup", "/papers/setup"), ("22-phone-birthdays", "/birthdays")):
                q.goto(site + where, wait_until="networkidle")
                if "tab" in where:
                    q.locator(".fu-papertab").scroll_into_view_if_needed()
                shot(q, n)
                wide = q.evaluate("document.documentElement.scrollWidth - document.documentElement.clientWidth")
                check(wide <= 0, f"nothing runs off the side of a phone on {where} ({wide})")
            q.goto(f"{site}/papers", wait_until="networkidle")
            q.get_by_role("button", name="Passport").first.click()
            q.get_by_role("button", name="Show Number").wait_for()
            check(drawn(q.get_by_role("img", name="Page 1 of 1")), "a phone shows the document too")
            shot(q, "13-phone-passport")
            check(not errors, f"no page errors ({errors})")
            b.close()
    finally:
        web.terminate()
        web.wait(timeout=30)


class Reader(FakeLLM):
    """A model that reads the document it's told to, then answers."""
    file = ""

    def agent(self, msgs, json_mode=False):
        if any(m.get("role") == "tool" for m in msgs):
            return self.final(msgs, json_mode)
        return self.call("read_document", {"file": self.file}, json_mode)


def what_leaves(app):
    """A hidden number in what a model and a connected app get: never elsewhere, as it is on this computer."""
    number = "EX1112223"
    ref = next(p["ref"] for p in papers(app, person="Omar Rivers", q="passport")["items"] if p["name"] == "scan0001.pdf")

    def sent(host):
        llm = Reader()
        llm.file = ref
        try:
            app.api("POST", "/api/settings", {"ai_provider": "custom", "ai_base_url": llm.url.replace("127.0.0.1", host), "ai_model": "fake-1", "ai_retries": 0})
            run = app.api("POST", "/api/ask", {"question": f"Is {number} the number on Omar's passport?"})[1]
            until("the answer", lambda: app.api("GET", f"/api/ask/runs/{run.get('run')}")[1].get("status"), lambda s: s in ("done", "failed", "stopped"), 60)
            return json.dumps([r["body"] for r in llm.requests])
        finally:
            llm.close()

    here = sent("127.0.0.1")
    check(number in here and "Republic of Examples" in here, "a model on this computer reads the document whole")
    name = socket.gethostname()
    try:
        away = socket.gethostbyname(name) == "127.0.0.1" and not name.endswith(".local") and name != "localhost"
    except OSError:
        away = False
    if away:  # this computer by a name Fusion doesn't know as its own: as an AI service elsewhere
        there = sent(name)
        check("Republic of Examples" in there and number not in there, "a model elsewhere reads it without the number, and the question too")
    else:
        print("     (not tried: a model elsewhere; this computer's name doesn't lead to 127.0.0.1)")

    port = base.free_port()
    app.api("PUT", "/api/mcp/settings", {"settings": {"enabled": True, "port": port, "tunnel": "off"}})
    token = app.api("GET", "/api/mcp/token")[1]["token"]
    head = {"Accept": "application/json, text/event-stream", "MCP-Protocol-Version": "2025-06-18", "Authorization": f"Bearer {token}"}

    def tool(name, args):
        return base.http("POST", f"http://127.0.0.1:{port}/mcp", {"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": name, "arguments": args}}, head)[1]
    got = tool("list_documents", {"person": "Omar Rivers"})
    check("Passport" in got and number not in got, "a connected app lists documents without hidden numbers")
    got = tool("read_document", {"resource": ref})
    check("Republic of Examples" in got and number not in got, "and reads one without them")
    got = tool("list_family", {})
    check("Sara Rivers" in got and "mother" in got, "and sees who is related to whom")


def main():
    if not base.RUST.is_file():
        raise SystemExit(f"build the app first: {base.RUST}")
    if base.WORK.exists():
        shutil.rmtree(base.WORK)
    base.WORK.mkdir(parents=True)
    home, env = base.make_home()
    con = sqlite3.connect(home / "pytts.db")
    with con:
        # only the invented people here: the fixture's own are for other tests
        for t in ("media", "speakers", "segments", "kg_evidence", "kg_relations", "kg_aliases", "kg_entities", "voices"):
            con.execute(f"DELETE FROM {t}")
        con.execute("INSERT INTO voices(name, auto, centroid, model) VALUES ('Alex Rivers', 0, ?, 'e2e')", (print_of("Alex"),))
    con.close()
    files = make_files(base.WORK)
    app = base.App(env, home)
    app.start()
    try:
        app.api("POST", "/api/settings", {"graph_owner_names": ["Alex Rivers"]})
        the_pages(app, env, base.WORK, files)
        what_leaves(app)
        whole = json.dumps([papers(app, state="any"), papers(app, q="EX1112223"), app.api("GET", "/api/papers/" + papers(app, person="Sara Rivers", q="passport")["items"][0]["ref"])[1]])
        check(not any(n in whole for n in ("EX1112223", "EX9998887", "EX5556667", "7788990011")), "no answer of the API carries a hidden number, and searching for one doesn't find it")
        check(not any(n in Path(app.log).read_text(errors="replace") for n in ("EX1112223", "EX9998887", "EX5556667")), "nor does the log")
    finally:
        app.stop()
    print("\nPresses: " + "; ".join(f"{k} {v}" for k, v in TAPS.items()))
    print(f"{len(base.PASSED)} passed, {len(base.FAILS)} failed")
    if base.FAILS:
        print(f"see {app.log}")
        sys.exit(1)
    if os.environ.get("KEEP") != "1":
        shutil.rmtree(base.WORK, ignore_errors=True)


if __name__ == "__main__":
    main()
