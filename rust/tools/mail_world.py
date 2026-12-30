"""John's invented email, for mail_e2e.py and the pictures in the docs. Nobody and nothing in it is real: John, Foo and
Bar, example.com and example.org, and shops that don't exist."""
import base64
import struct
import time
import zlib
from email.message import EmailMessage
from email.utils import format_datetime
from datetime import datetime, timedelta, timezone

ME = "John Doe <john@example.com>"
FOO = "Foo Baker <foo@example.org>"
BAR = "Bar Miller <bar@example.org>"


def png(w=480, h=300, a=(92, 141, 220), b=(240, 198, 116)):
    """A picture: two colours running into each other, with a hill."""
    rows = b""
    for y in range(h):
        row = bytearray(b"\0")
        for x in range(w):
            t = y / h
            hill = y > h * 0.62 + 34 * ((x / w - 0.35) ** 2) * 6 - 20
            c = (66, 122, 84) if hill else tuple(int(p + (q - p) * t) for p, q in zip(a, b))
            row += bytes(c)
        rows += bytes(row)
    chunk = lambda k, d: struct.pack(">I", len(d)) + k + d + struct.pack(">I", zlib.crc32(k + d))
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(rows, 9)) + chunk(b"IEND", b"")


def pdf(lines):
    """A page of words."""
    text = "BT /F1 14 Tf 60 780 Td 20 TL " + " ".join(f"({l.translate(str.maketrans({'(': chr(92) + '(', ')': chr(92) + ')'}))}) Tj T*" for l in lines) + " ET"
    parts = [b"<< /Type /Catalog /Pages 2 0 R >>", b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
             b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>",
             b"<< /Length %d >>\nstream\n%s\nendstream" % (len(text), text.encode("latin-1")), b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>"]
    out, at = b"%PDF-1.4\n", []
    for i, p in enumerate(parts, 1):
        at.append(len(out))
        out += b"%d 0 obj\n%s\nendobj\n" % (i, p)
    start = len(out)
    out += b"xref\n0 6\n0000000000 65535 f \n" + b"".join(b"%010d 00000 n \n" % a for a in at)
    return out + b"trailer\n<< /Size 6 /Root 1 0 R >>\nstartxref\n%d\n%%%%EOF\n" % start


def mail(key, who, to, subject, text, hours, html=None, answers=(), files=(), cc=None, inline=None, **heads):
    m = EmailMessage()
    m["From"], m["To"], m["Subject"] = who, to, subject
    if cc:
        m["Cc"] = cc
    m["Date"] = format_datetime(datetime.now(timezone.utc) - timedelta(hours=hours))
    m["Message-ID"] = f"<{key}@mail.example.org>"
    if answers:
        m["In-Reply-To"] = f"<{answers[-1]}@mail.example.org>"
        m["References"] = " ".join(f"<{a}@mail.example.org>" for a in answers)
    for k, v in heads.items():
        m[k.replace("_", "-")] = v
    m.set_content(text)
    if html:
        m.add_alternative(html, subtype="html")
        if inline:
            m.get_payload()[1].add_related(inline, "image", "png", cid="<pic1>")
    for name, mime, data in files:
        a, b = mime.split("/")
        m.add_attachment(data, maintype=a, subtype=b, filename=name)
    return m.as_bytes()


LEASE = ["TENANCY AGREEMENT", "", "Flat 4, 12 Orchard Street", "Tenant: John Doe", "Landlord: Bar Miller", "From 1 February 2027 to 31 January 2028", "Rent: 1,250 a month, due on the 1st",
         "Deposit: 1,250, held by the deposit scheme"]
QUOTE = "<div>{new}</div><br><div>On Monday, {who} wrote:<blockquote>{old}</blockquote></div>"
SHOP = """<table width="100%" bgcolor="#f4efe6" cellpadding="0" cellspacing="0"><tr><td align="center"><table width="560" cellpadding="24" bgcolor="#ffffff" style="font-family:Georgia,serif;color:#333">
<tr><td align="center"><img src="cid:pic1" width="512" alt="A hill in the evening"><h1 style="color:#8a4b1f">Bulbs for the spring</h1><p>Plant tulips, crocus and daffodils this week and forget them until March.</p>
<p><a href="https://shop.example.com/bulbs" style="background:#8a4b1f;color:#fff;padding:12px 24px;text-decoration:none">See the bulbs</a></p><img src="https://track.example.com/open.gif?who=john" width="1" height="1">
<img src="https://shop.example.com/tulips.jpg" width="200" alt="Tulips"></td></tr></table></td></tr></table><script>document.title='ran'</script>"""


def fill(m, plenty=False):
    """The account's folders filled. `plenty`: more of everything, for a full page."""
    p = m.put
    p("INBOX", mail("lease-1", BAR, ME, "Lease for the flat", "Hi John,\n\nHere's the lease to sign. The front page has the dates. Can you send it back by Friday?\n\nBar", 30,
                    html="<p>Hi John,</p><p>Here’s the lease to sign. The front page has the <b>dates</b>. Can you send it back by Friday?</p><p>Bar</p>"), seen=True)
    p("Sent", mail("lease-2", ME, BAR, "Re: Lease for the flat", "Thanks Bar. Is the deposit held by a scheme?", 28, answers=("lease-1",),
                   html=QUOTE.format(new="Thanks Bar. Is the deposit held by a scheme?", who="Bar Miller", old="Hi John, here’s the lease to sign.")), seen=True)
    p("INBOX", mail("lease-3", BAR, ME, "Re: Lease for the flat", "It is, it says so on the first page. The signed copy and a photo of the view are attached.", 2, answers=("lease-1", "lease-2"),
                    html=QUOTE.format(new="It is, it says so on the first page. The signed copy and a photo of the view are attached.", who="John Doe", old="Thanks Bar. Is the deposit held by a scheme?"),
                    files=[("Lease 2027.pdf", "application/pdf", pdf(LEASE)), ("View from the flat.png", "image/png", png())]))
    p("INBOX", mail("party", FOO, ME, "Saturday dinner?", "Are you two free on Saturday at 19:00? I'm making the lentil thing again.\n\nThe recipe is at https://example.org/lentils\n\nFoo", 1, cc=BAR))
    p("INBOX", mail("bill", "Northside Energy <billing@energy.example.com>", ME, "Your December bill is ready", "Your bill for December is 84.20, due on 14 January.", 9,
                    files=[("Bill December.pdf", "application/pdf", pdf(["NORTHSIDE ENERGY", "Bill for December 2026", "Amount due: 84.20", "Due: 14 January 2027"]))]))
    p("INBOX", mail("shop", "Hill Garden Shop <news@shop.example.com>", ME, "Bulbs for the spring", "Plant tulips this week.", 5, html=SHOP, inline=png(512, 220),
                    List_Unsubscribe="<https://shop.example.com/leave>", Precedence="bulk"))
    p("INBOX", mail("school", "Orchard School <office@school.example.org>", ME, "Term dates for 2027", "Term starts on 27 January. The calendar is attached.", 26,
                    files=[("Term dates.pdf", "application/pdf", pdf(["ORCHARD SCHOOL", "Term dates 2027", "Term 1: 27 January to 1 April"]))]), seen=True)
    p("Junk", mail("won", "Lucky Office <prize@win.example.net>", ME, "You have won", "Send us your bank details.", 12))
    p("Drafts", mail("half", ME, FOO, "Half a thought", "I was going to say", 50), seen=True)
    p("Archive", mail("old", FOO, ME, "Photos from the lake", "The quiet one with the boat is my favourite.", 24 * 60), seen=True)
    if "Garden" in m.folders:
        p("Garden", mail("beds", FOO, ME, "Raised beds", "Two by one metre is the size to go for.", 24 * 20), seen=True)
    if plenty:
        p("INBOX", mail("code", "Example Bank <no-reply@bank.example>", ME, "Your sign-in code", "Your verification code is 482 913. It works for 10 minutes.", 0.1))
        more = [("Foo Baker <foo@example.org>", "Lentils: the recipe", "Brown the onions for longer than you think.", 31, True), ("City Library <library@city.example.org>", "A book you asked for is here", "It is kept for you until 9 January.", 33, False),
                ("Bar Miller <bar@example.org>", "Keys", "I'll leave the keys with the neighbour at number 3.", 35, True), ("Bike Works <hello@bikes.example.com>", "Your bike is ready", "New chain, new brake pads. We are open until 18:00.", 48, True),
                ("Foo Baker <foo@example.org>", "Trains on the 3rd", "There is one at 10:15 and one at 11:45.", 55, True), ("Orchard School <office@school.example.org>", "Uniform shop", "Open on Tuesday from 15:00.", 70, True),
                ("Dr Lee's Rooms <rooms@clinic.example.org>", "Your appointment on 12 January", "At 09:30. Reply to change it.", 74, True), ("Bar Miller <bar@example.org>", "The heating", "Someone comes to look at it on Thursday.", 90, True),
                ("Ferry Line <booking@ferry.example.com>", "Booking 4417 is confirmed", "Two people and a car, 24 January at 08:00.", 100, True), ("Foo Baker <foo@example.org>", "That song", "It was the second one on the album.", 130, True)]
        for i, (who, subject, words, hours, seen) in enumerate(more):
            p("INBOX", mail(f"more-{i}", who, ME, subject, words, hours), seen=seen, starred=i in (3, 6))
