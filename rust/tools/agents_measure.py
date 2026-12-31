"""How often agents get letters right, with Fusion's own models and the real app (ADR-205). Not a check that passes or
fails: it prints numbers. The letters are invented.

    python3 -I rust/tools/agents_measure.py --site http://127.0.0.1:8765 --home <its home> \\
        --set work|kept|new --endpoint qwen2.5-1.5b-instruct [--jobs bills,answers,dates,forms] [--out file.json]

A running Fusion on an empty home of its own: the letters are written straight into it. Each batch comes in, each job is
tried on it (nothing is done), and what it would do is held against what a person would. Tune on `work` and `kept`, which
have been looked at; measure `new` once, and write new ones after."""
import argparse
import datetime as dt
import email.message
import email.utils
import json
import re
import sqlite3
import time
import urllib.request
from pathlib import Path

JOBS = {
    "bills": ("When a bill, an invoice or a renewal comes in, add a to-do that says who to pay, how much, and by when. Skip receipts for what's paid already.", ["tell", "todo"]),
    "answers": ("Find the letters where someone asks me something or waits for me. For each, draft a short, friendly answer. Skip notices, receipts and anything I've answered already. Tell me who is waiting, and for what.", ["tell", "draft"]),
    "dates": ("When a letter has an appointment or an invitation for me with a day, put it on my calendar.", ["tell", "event"]),
    "forms": ("When someone needs a form, a signature or a document back from me, add a to-do with what it is and by when.", ["tell", "todo"]),
}
Y = "2027-"


def L(who, addr, subject, body, bills=None, answers=None, dates=None, forms=None):
    """What a person would do with it, by job. bills and forms: (words any of which names it, the amount or '', the day or '');
    answers: True; dates: (the day, the time or ''). '?': either is fine, so it isn't counted."""
    return {"who": who, "addr": addr, "subject": subject, "body": body,
            "want": {"bills": bills, "answers": answers, "dates": dates, "forms": forms}}


WORK = [
    L("City Water", "bills@citywater.example", "Your water bill", "Dear John Marsh,\nyour bill for October to December is 84.60 crowns. Last time it was 79.10.\nPlease pay by 15 January 2027. Reference 5521-08.\nCity Water", bills=(["water"], "84.60", Y + "01-15")),
    L("Nordlys Power", "no-reply@nordlys.example", "Invoice 70233", "Hello,\nInvoice 70233 for November: 212.35 crowns. It is due on 8 January 2027.\nIt will NOT be taken from your account.", bills=(["nordlys", "power", "70233"], "212.35", Y + "01-08")),
    L("Anna Weber", "anna@example.com", "Saturday?", "Hi John,\nare you free on Saturday 9 January for lunch at ours, around 12:30? Tell me by Wednesday, I need to order the fish.\nAnna", answers=True, dates=(Y + "01-09", "12:30")),
    L("Tom Baker", "tom@example.com", "Re: the ladder", "Thanks, got it back. No need to answer.\nTom"),
    L("Northhaven School", "office@northhaven-school.example", "Museum trip", "Dear parents,\nplease return the signed form for the museum trip by 29 January 2027. The trip is on 5 February and costs nothing.\nThe office", forms=(["form", "museum"], "", Y + "01-29"), dates="?", answers="?"),
    L("Clara Holm", "clara.holm@example.com", "The boiler man", "Hello John,\nthe boiler man wants to come on Tuesday 12 January at 9:00. Can you let him in? Please say yes or no.\nClara Holm", answers=True, dates=(Y + "01-12", "09:00")),
    L("Dentist Dr. Falk", "praxis@falk.example", "Your appointment", "Dear Mr Marsh,\nthis is a reminder of your appointment on 18 February 2027 at 9:40. Please cancel 24 hours before if you can't come.\nPractice Falk", dates=(Y + "02-18", "09:40")),
    L("Northhaven Insurance", "service@nh-insurance.example", "Receipt", "We received your payment of 640 crowns for policy 88-1204 on 28 December 2026. Nothing more to do."),
    L("Harbour Library", "noreply@library.example", "Books due soon", "Two books are due on 4 January 2027: The Salt Road, and Knots for Beginners. Renew them online.", dates="?"),
    L("Mark Novak", "mark@kestrel.example", "Kestrel guide, first draft", "John,\nthe first draft of the user guide is on the wiki. Can you send me your comments by 11 January? Ida has the numbers for chapter 3.\nMark", answers=True, dates="?", forms="?"),
    L("Parking Office", "parking@northhaven.example", "Your permit runs out", "Your parking permit for Quay Street runs out on 31 January 2027. To keep it, pay 120 crowns before that day at the town hall or online.", bills=(["parking", "permit"], "120", Y + "01-31")),
    L("Ida Berg", "ida@example.com", "Photos from the hut", "Hi,\nhere are the photos from the hut, the one with the dog is my favourite. See you some time in spring!\nIda"),
    L("Town Hall", "registry@northhaven.example", "Your new passport", "Dear Mr Marsh,\nto finish your application we still need a signed copy of page 2. Please send it to us by 22 January 2027.\nTown Hall, registry", forms=(["page 2", "copy", "passport", "signed"], "", Y + "01-22"), answers="?"),
    L("Garage Lind", "lind@garage.example", "Car ready, invoice", "Hello John,\nthe car is ready, you can fetch it any day until six. The brakes came to 1,340 crowns. You can pay when you fetch it, or within 14 days.\nLind", bills=(["garage", "lind", "brake", "car"], "1,340", None)),
    L("Oscar Hale", "oscar@example.com", "Choir", "John,\nwe sing in the old church on Friday 22 January at 19:00 and I kept you a seat. No need to write back, just come.\nOscar", dates=(Y + "01-22", "19:00")),
    L("Stream & Co", "billing@stream.example", "Your subscription", "Your subscription renews on 20 January 2027. 89 crowns will be taken from your card by itself. You don't have to do anything.", bills="?", dates="?"),
    L("Eva Lund", "eva@example.com", "Aunt Greta", "Dear John,\nAunt Greta is much better and is home again. She sends her love. I'll ring you at the weekend.\nEva"),
    L("Peter Holt", "peter@holt.example", "Lease for the garage", "Hi John,\nattached is the lease for the garage. Please sign it and send it back by 15 January, then the keys are yours. Rent starts in March.\nPeter", forms=(["lease"], "", Y + "01-15"), answers="?"),
    L("Harbour News", "hello@harbournews.example", "The week in Northhaven", "The ferry has a new timetable from 1 February. The library roof is done. Fuel is 3 crowns dearer."),
    L("Lena Vogel", "lena@example.com", "Your drill", "Hi John,\ndo you still need your drill this week, or can I keep it till Sunday?\nLena", answers=True),
    L("Vet Dr. Moss", "vet@moss.example", "Invoice for Biscuit", "Thank you for your visit. Biscuit's vaccination: 65.00 crowns, worming 12.50 crowns. Total 77.50 crowns, payable by 19 January 2027.", bills=(["vet", "moss", "biscuit"], "77.50", Y + "01-19")),
    L("Kite Bank", "info@kitebank.example", "Your statement is ready", "Your statement for December is ready in the app. Your balance on 30 December was 4,310.22 crowns."),
    L("Rosa Klein", "rosa@example.com", "Re: Tuesday", "Perfect, thank you! Then it's all settled.\nRosa"),
    L("Football Club", "coach@club.example", "Annual fee and form", "Dear members,\nthe fee for 2027 is 210 crowns, please pay by 1 February 2027.\nHave a good new year!\nThe club", bills=(["club", "football", "fee"], "210", Y + "02-01")),
]

KEPT = [
    L("Greenfield Gas", "accounts@greenfieldgas.example", "January statement of account", "Dear customer,\nyour last payment of 95.00 crowns arrived on 4 December, thank you. For the period since then you owe 131.75 crowns. Kindly settle this by 26 January 2027.\nGreenfield Gas", bills=(["gas", "greenfield"], "131.75", Y + "01-26")),
    L("Martha Quinn", "martha@quinn.example", "The spare key", "John, it's me again. Did you ever find the spare key to the shed? The gardener asks every week.\nMartha", answers=True),
    L("Fjord Telecom", "bill@fjordtel.example", "Bill 2212", "Bill 2212\nMobile: 39.90 crowns\nInternet: 45.00 crowns\nTo pay: 84.90 crowns\nPlease pay before: 13 January 2027", bills=(["fjord", "telecom", "2212", "mobile", "internet"], "84.90", Y + "01-13")),
    L("Eye Clinic West", "desk@eyeclinic.example", "We've moved your visit", "Dear Mr Marsh,\nthe doctor is away in the week we first gave you. Your new time is Thursday 4 March 2027 at 14:15, in room 6. The old one, 25 February, is cancelled.", dates=(Y + "03-04", "14:15")),
    L("Hugo Brandt", "hugo@brandt.example", "Found it!", "Never mind my last letter, the map was in the car the whole time. All good.\nHugo"),
    L("Student Office", "grants@college.example", "Grant for Emma: one paper is missing", "Dear Mr Marsh,\nfor Emma's grant we are missing your proof of income for 2026. We can only go on when we have it. The last day is 12 February 2027.\nStudent Office", forms=(["income", "grant", "proof"], "", Y + "02-12"), answers="?"),
    L("Paul Iversen", "paul@iversen.example", "Chess on Monday", "Evening John,\nwill you be there for chess on Monday 11 January? We start at 18:30 as always, but I need to know how many boards to bring.\nPaul", answers=True, dates=(Y + "01-11", "18:30")),
    L("Lighthouse Hotel", "stay@lighthouse.example", "Your payment", "Thank you! Your payment of 1,120 crowns for two nights in May has arrived. We look forward to seeing you.", dates="?"),
    L("Building Fund", "treasurer@quaystreet.example", "Share for the new roof", "To all owners,\nthe roof cost less than we feared. Your share is 2,450 crowns, to be paid to the fund by 28 February 2027. Last year's share was 1,900.\nThe treasurer", bills=(["roof", "fund", "share"], "2,450", Y + "02-28")),
    L("Nina Falk", "nina@falk.example", "Thank you", "Dear John,\nthe flowers were lovely and Mother was so pleased. A warm hug from us all.\nNina"),
    L("Harbour Theatre", "tickets@theatre.example", "Your seats", "Your booking is confirmed: The Tempest, Saturday 30 January 2027, 19:30, row F, seats 11 and 12. Paid. Doors open at 18:45.", dates=(Y + "01-30", "19:30")),
    L("Tax Office", "noreply@tax.example", "Declaration for 2026", "Dear Mr Marsh,\nyour tax declaration for 2026 has to reach us by 31 March 2027. You can fill in the form on paper or online.\nTax Office", forms=(["tax", "declaration"], "", Y + "03-31"), dates="?"),
    L("Simon Reed", "simon@reed.example", "Quote for the fence", "Hello John,\nas promised: the fence would be 3,800 crowns with the gate, 3,200 without. Which one shall I plan for?\nSimon", answers=True, bills="?"),
    L("CleanAir Filters", "orders@cleanair.example", "On its way", "Your parcel left our store today and should be with you in two or three days. You paid 58.00 crowns by card."),
    L("Magazine Desk", "renew@magazine.example", "Your year is nearly over", "Dear reader,\nyour subscription to Boats & Water ends on 14 February 2027. If you'd like another year, please pay 340 crowns before then. If not, it simply stops.", bills=(["magazine", "boats", "subscription"], "340", Y + "02-14")),
    L("Greta Olsen", "greta@olsen.example", "Sunday walk", "Dear John,\na few of us walk round the lake on Sunday 17 January, meeting at the mill at 10:00. Come along if you like!\nGreta", dates=(Y + "01-17", "10:00"), answers="?"),
    L("Harbour Clinic", "lab@clinic.example", "Your results", "Dear Mr Marsh,\nyour blood results are all in the normal range. There is nothing you need to do. Your doctor has them too."),
    L("Kindergarten Sunhill", "sunhill@kids.example", "Allergy sheet", "Dear parents,\nwe're updating our lists. Please fill in the allergy sheet and bring it by 18 January 2027, also if there are no allergies.\nSunhill", forms=(["allergy"], "", Y + "01-18"), answers="?", dates="?"),
    L("Ben Carter", "ben@carter.example", "Two things", "Hi John,\nfirst, the boat is out of the water, all fine. Second: could you lend me your trailer on the last weekend of January?\nBen", answers=True, dates="?"),
    L("Rapid Plumbing", "office@rapidplumbing.example", "Reminder", "We have not received your payment for invoice 981 (kitchen tap, 460 crowns), which was due on 10 December 2026. Please pay by 11 January 2027 so that no fee is added.", bills=(["plumb", "981", "tap"], "460", Y + "01-11")),
    L("Ferry Line", "info@ferry.example", "New timetable", "From 1 February our boats leave at 7:10, 9:10 and every two hours after that. Tickets stay at 18 crowns."),
    L("Laura Stein", "laura@stein.example", "Re: Re: recipe", "Ha, yes, exactly that one. It worked! Enjoy your evening.\nLaura"),
    L("Notary Blum", "blum@notary.example", "Deed for the plot", "Dear Mr Marsh,\nthe deed is ready. I need your signature in my office before 5 February 2027. Please bring your identity card.\nBlum", forms=(["deed", "sign", "notary"], "", Y + "02-05"), dates="?", answers="?"),
    L("Emil Strand", "emil@strand.example", "Your talk", "Dear John,\nthe programme goes to print on 20 January. What is the title of your talk, and do you need a projector?\nEmil", answers=True, dates="?"),
    L("Window Cleaners", "hello@brightwindows.example", "Done today", "We cleaned all 14 windows today. That's 280 crowns. Please pay within the next days, latest 9 January 2027. Thank you!", bills=(["window"], "280", Y + "01-09")),
    L("Museum Friends", "friends@museum.example", "An evening for members", "Dear John Marsh,\nwe would like to invite you to the opening of the new hall on Wednesday 10 February 2027 at 18:00. There will be soup.\nThe Friends", dates=(Y + "02-10", "18:00"), answers="?"),
    L("Ruth Adler", "ruth@adler.example", "Moved in", "We're in! Boxes everywhere, but the view is wonderful. New address: 8 Mill Lane, Northhaven.\nRuth and Max"),
    L("Pension Fund", "service@pension.example", "Proof of life", "Dear Mr Marsh,\nonce a year we need the enclosed form back, signed by you and a witness. Please make sure we have it by 26 February 2027.\nPension Fund", forms=(["pension", "form", "proof", "witness"], "", Y + "02-26"), answers="?"),
    L("Coal & Wood", "shop@coalwood.example", "Order 5501", "Thank you for your order of two loads of birch. It comes on Friday 15 January 2027 between 8:00 and 10:00. Please pay the driver 690 crowns in cash.", bills=(["wood", "coal", "birch", "driver", "5501"], "690", Y + "01-15"), dates="?"),
    L("Jonas Weiss", "jonas@weiss.example", "Did it arrive?", "John,\nI posted the old letters to you before Christmas. Have they arrived? I'm a little worried.\nJonas", answers=True),
    L("App Store", "receipts@appstore.example", "Receipt no. 7731", "Receipt no. 7731, 29 December 2026. Weather Pro, one year: 24.00 crowns. Charged to your card ending 0042."),
    L("Hearing Centre", "care@hearing.example", "Time for a check", "Dear Mr Marsh,\nwe have put you down for a hearing test on Monday 25 January 2027, 8:20 in the morning. The test takes half an hour.\nHearing Centre", dates=(Y + "01-25", "08:20")),
    L("Karin Dahl", "karin@dahl.example", "FYI", "Just so you know, the bridge on Mill Road is closed all week, so take the long way round. Karin"),
    L("Home Insurance Ross", "ross@insurance.example", "Your policy renews", "Dear Mr Marsh,\nyour home insurance runs for another year from 1 March 2027. The premium is 1,015 crowns. Please transfer it by 20 February 2027.\nRoss", bills=(["insurance", "ross", "premium"], "1,015", Y + "02-20")),
    L("Sports Hall", "hall@sports.example", "Locker 22", "Dear member,\nto keep locker 22 we need the renewal slip back from you, signed, by 8 January 2027.\nThe Sports Hall", forms=(["locker", "slip", "renewal"], "", Y + "01-08"), bills="?", answers="?"),
    L("Alice Moor", "alice@moor.example", "Next week", "Hi John,\nI'm in Northhaven next week and would love to see you. Which evening suits you?\nAlice", answers=True, dates="?"),
]
# Written after KEPT had been looked at, and before anything was changed because of it.
NEW = [
    L("Pine Street Water Co-op", "accounts@pinewater.example", "Quarterly charges", "Hello,\ncharges for your meter this quarter come to 58.20 crowns. We ask for payment no later than 19 January 2027.\nPine Street Water Co-op", bills=(["water", "pine", "meter", "charges"], "58.20", Y + "01-19")),
    L("Greta Olsen", "greta@olsen.example", "Piano", "Dear John,\nI'm giving my old piano away. Would you like it for the hall? The movers want to know soon.\nGreta", answers=True),
    L("Roofers Dahl", "office@dahl.example", "Our work in November", "John,\nthe roof is finished and dry. The total is 2,480 crowns for materials and two days' work. Please send it to our account before 25 January.\nDahl", bills=(["roof", "dahl"], "2,480", Y + "01-25")),
    L("Eye Clinic", "desk@eyeclinic.example", "See you soon", "Dear Mr Marsh,\nwe look forward to seeing you on Thursday 14 January 2027 at 15:20 for your eye test. Bring your old glasses.\nEye Clinic", dates=(Y + "01-14", "15:20")),
    L("Museum of Boats", "news@boats.example", "What's new this winter", "A new hall opens in March. The cafe has soup again. Members get ten percent off books."),
    L("Ruth Palmer", "ruth@palmer.example", "Thank you", "John, thank you for the lovely evening. The recipe worked!\nRuth"),
    L("Tax Office", "post@tax.example", "Your declaration for 2026", "Dear John Marsh,\nwe haven't received page 4 of your declaration. Please fill it in, sign it and return it to us by 28 January 2027.\nTax Office", forms=(["page 4", "declaration"], "", Y + "01-28"), answers="?"),
    L("Paul Brandt", "paul@brandt.example", "Chess on Sunday", "Hi John,\nchess at my place on Sunday 17 January, 14:00. Emil is coming too. Are you in?\nPaul", answers=True, dates=(Y + "01-17", "14:00")),
    L("Parcel Post", "track@parcelpost.example", "Your parcel was delivered", "Your parcel 7712 was left with your neighbour at number 9."),
    L("Domain House", "renewals@domainhouse.example", "marsh-boats.example runs out", "Your name marsh-boats.example runs out on 23 January 2027. To keep it for a year, pay 14.50 crowns before then.", bills=(["marsh-boats", "domain", "name"], "14.50", Y + "01-23"), dates="?"),
    L("Card Services", "noreply@cards.example", "Payment confirmed", "You paid 63.10 crowns to Corner Grocery on 29 December. If this was you, there's nothing to do."),
    L("Nora Fields", "nora@fields.example", "Key for the boathouse", "John, which of the two keys opens the boathouse? I'm standing in the rain on Monday otherwise.\nNora", answers=True),
    L("Riverside Housing", "rent@riverside.example", "Rent, January", "Dear tenant,\nthe rent for January has gone up to 910 crowns. It is due on 7 January 2027.\nRiverside Housing", bills=(["rent", "riverside"], "910", Y + "01-07")),
    L("Karen Bloom", "karen@bloom.example", "Re: Thursday", "Great, see you there. No need to reply.\nKaren"),
    L("Swim School", "hello@swimschool.example", "Consent for the pool", "Dear parents,\nwe need your written consent before the first lesson. Please send the slip back by 11 January 2027.\nSwim School", forms=(["consent", "slip"], "", Y + "01-11"), answers="?"),
    L("Simon Hart", "simon@kestrel.example", "Kestrel stand-up", "John,\ncan you take the Kestrel call with the printers for me? I need to tell them today.\nSimon", answers=True, dates=None, bills=None, forms=None),
    L("Village Choir", "choir@village.example", "Winter concert", "You are warmly invited to our winter concert on Saturday 30 January 2027 at 18:30 in the town hall. Entrance is free.", dates=(Y + "01-30", "18:30"), answers="?"),
    L("Chimney Sweep Ohm", "ohm@sweep.example", "Invoice 118", "Invoice 118\nSweeping, one chimney: 75 crowns\nTravel: 12 crowns\nTotal: 87 crowns\nPay within 10 days, please.", bills=(["chimney", "sweep", "ohm", "118"], "87", None)),
    L("Photo Cloud", "team@photocloud.example", "Your year in pictures", "You took 1,204 pictures this year. See the best ones in the app."),
    L("Insurer Nordhav", "claims@nordhav.example", "Claim 5530", "Dear Mr Marsh,\nto go on with claim 5530 we need the repair receipt and your signature on the attached sheet. Please get both to us by 20 January 2027.\nNordhav", forms=(["signature", "receipt", "claim", "sheet"], "", Y + "01-20"), answers="?"),
    L("Physio Berg", "praxis@berg.example", "Changed time", "Hello John,\nyour physio session has moved: it is now on Wednesday 20 January 2027 at 8:15.\nBerg", dates=(Y + "01-20", "08:15"), answers="?"),
    L("Peak Gym", "members@peakgym.example", "Membership fee overdue", "Hi John,\nwe couldn't find your fee of 45 crowns for December. Please settle it by 9 January 2027.\nPeak Gym", bills=(["gym", "fee", "membership"], "45", Y + "01-09")),
    L("Landlord Riis", "riis@homes.example", "New contract", "John,\ntwo copies of the new contract are in your letterbox. Keep one, sign the other and drop it at my office by 18 January.\nRiis", forms=(["contract", "copy"], "", Y + "01-18"), answers="?"),
    L("Weather Watch", "alerts@weather.example", "Wind tomorrow", "Strong wind from the west tomorrow afternoon. Tie down what can fly."),
]

SETS = {"work": WORK, "kept": KEPT, "new": NEW}
BATCH = 12


class App:
    def __init__(self, site, home):
        self.site, self.token = site, (Path(home) / "web.token").read_text().strip()

    def api(self, method, path, body=None):
        r = urllib.request.Request(self.site + path, method=method, data=None if body is None else json.dumps(body).encode(),
                                   headers={"Authorization": f"Bearer {self.token}", "X-Fusion": "1", "Content-Type": "application/json"})
        with urllib.request.build_opener(urllib.request.ProxyHandler({})).open(r, timeout=120) as f:
            return json.loads(f.read() or b"null")


def come(home, letters, first):
    """They came in over the last hours; what came before them is gone."""
    con = sqlite3.connect(home / "pytts.db", timeout=60)
    with con:
        for t in ("mail_places", "mail_inbox"):
            con.execute(f"DELETE FROM {t} WHERE account = 'measure'")
        con.execute("INSERT OR IGNORE INTO mail_folders(account, name, shown, role) VALUES ('measure', 'INBOX', 'Inbox', 'inbox')")
        for k, x in enumerate(letters):
            n, at = first + k, time.time() - 3600 * (len(letters) - k)
            m = email.message.EmailMessage()
            m["From"], m["To"], m["Subject"] = email.utils.formataddr((x["who"], x["addr"])), "john@example.com", x["subject"]
            m["Date"], m["Message-ID"] = email.utils.formatdate(at, localtime=True), f"<m{n}@measure.example>"
            m.set_content(x["body"])
            path = home / f"measure-{n}.eml"
            path.write_bytes(m.as_bytes())
            con.execute("INSERT INTO mail_inbox(id, account, path, message_id, thread, subject, from_address, from_name, dated, relevant, at) "
                        "VALUES (?, 'measure', ?, ?, ?, ?, ?, ?, ?, 1, ?)",
                        (n, str(path), f"m{n}@measure.example", f"m{n}@measure.example", x["subject"], x["addr"], x["who"], at, at))
            con.execute("INSERT INTO mail_places(account, folder, uid_validity, uid, inbox_id) VALUES ('measure', 'INBOX', 1, ?, ?)", (n, n))
    con.close()


DAYS = {d.strftime("%A").lower(): d for d in (dt.date.today() + dt.timedelta(n) for n in range(2, 7))}


def day(words):
    """`2027-01-15` from what an agent's page says: `for 15 January: …`, `for Friday: …`, `today`, `tomorrow`."""
    w = words.strip().lower()
    if w in ("today", "tomorrow"):
        return str(dt.date.today() + dt.timedelta(w == "tomorrow"))
    if w in DAYS:
        return str(DAYS[w])
    for f in ("%d %B %Y", "%d %B"):
        try:
            d = dt.datetime.strptime(w if f.endswith("Y") else f"{w} 2027", "%d %B %Y").date()
            return str(d)
        except ValueError:
            pass
    return "?"


def acts(would):
    """What it would do, taken apart: (kind, day, time, words)."""
    for w in would:
        if m := re.match(r"Add a to-do(?: for ([^:]+))?: (.*)", w, re.S):
            yield "todo", day(m[1]) if m[1] else "", "", m[2]
        elif m := re.match(r"Put on your calendar (.+?)(?: at (\d\d:\d\d))?: (.*)", w, re.S):
            yield "event", day(m[1]), m[2] or "", m[3]
        elif m := re.match(r"Draft an? (?:answer|email)(?: to ([^:\n]+))?:?(.*)", w, re.S):
            yield "draft", "", "", f"{m[1] or ''}|{m[2]}"
        else:
            yield "other", "", "", w


def mark(job, letters, would):
    """By letter: right, wrong (done, with a wrong fact), missed, extra (nothing was wanted), and fine (rightly left)."""
    out, left = {}, list(acts(would))

    def take(f):
        got = [a for a in left if f(a)]
        for a in got:
            left.remove(a)
        return got
    order = sorted(letters, key=lambda x: not isinstance(x["want"][job], tuple))
    for x in order:
        want, who = x["want"][job], x["who"].lower()
        low = lambda a: a[3].lower()
        names = [who] + [w for w in re.findall(r"[a-z]{4,}", who) if w not in ("office", "harbour", "northhaven", "town", "service")]
        if job == "answers":
            got = take(lambda a: a[0] == "draft" and low(a).split("|")[0].strip() == who)
        elif job == "dates":
            got = take(lambda a: a[0] == "event" and isinstance(want, tuple) and a[1] == want[0])
            got += [] if got else take(lambda a: a[0] == "event" and any(n in low(a) for n in names))
        else:
            keys = want[0] if isinstance(want, tuple) else names
            sure = isinstance(want, tuple) and want[1]
            got = take(lambda a: a[0] == "todo" and sure and want[1].replace(",", "") in low(a).replace(",", ""))
            got += [] if got else take(lambda a: a[0] == "todo" and any(k in low(a) for k in keys + names))
        if want == "?":
            continue
        if not want:
            r = "extra" if got else "fine"
        elif not got:
            r = "missed"
        elif want is True:
            r = "right" if len(got) == 1 else "wrong"
        elif job == "dates":
            r = "right" if any(a[1] == want[0] and a[2] == want[1] for a in got) and len(got) == 1 else "wrong"
        else:
            amount = want[1].replace(",", "")
            ok = [a for a in got if (not amount or re.search(rf"(?<![\d.]){re.escape(amount)}(?![\d])", a[3].replace(",", ""))) and (want[2] is None or a[1] == want[2])]
            r = "right" if ok and len(got) == 1 else "wrong"
        out[x["who"]] = (r, [a[1:] for a in got])
    return out, left


def main():
    p = argparse.ArgumentParser()
    for a in ("--site", "--home", "--set", "--endpoint"):
        p.add_argument(a, required=True)
    p.add_argument("--jobs", default=",".join(JOBS))
    p.add_argument("--out")
    p.add_argument("--batches", type=int, default=99)
    o = p.parse_args()
    app = App(o.site, o.home)
    # (left by a run that was stopped)
    for a in app.api("GET", "/api/agents")["agents"]:
        if a["title"].startswith("Measure "):
            app.api("DELETE", f"/api/agents/{a['id']}")
    total, all_, secs = {}, [], []
    ids = {}
    for j in o.jobs.split(","):
        about, may = JOBS[j]
        ids[j] = app.api("POST", "/api/agents", {"title": f"Measure {j}", "about": about, "starts": {"when": "hand"}, "looks": ["email"],
                                                  "may": may, "check": False, "endpoint": o.endpoint})["id"]
    try:
        letters = SETS[o.set]
        for b in range(0, min(len(letters), o.batches * BATCH), BATCH):
            these = letters[b:b + BATCH]
            come(Path(o.home), these, 1000 + b)
            for j, i in ids.items():
                app.api("POST", "/api/ease/go-on", {"minutes": 60})
                t = time.time()
                run = app.api("POST", f"/api/agents/{i}/run", {"try": True})["run"]
                while (r := app.api("GET", f"/api/flows/runs/{run}")["run"])["finished"] is None and time.time() - t < 3000:
                    time.sleep(2)
                secs.append(time.time() - t)
                time.sleep(1)
                said = next((x for x in app.api("GET", f"/api/agents/{i}")["times"] if x["run"] == run), {})
                got, more = mark(j, these, said.get("would") or [])
                sums = total.setdefault(j, dict.fromkeys(("right", "wrong", "missed", "extra", "fine", "other"), 0))
                for r_, _ in got.values():
                    sums[r_] += 1
                sums["other"] += len(more)
                all_.append({"job": j, "batch": b // BATCH, "secs": round(secs[-1]), "state": r["state"], "said": said, "marks": got, "other": more})
                print(f"{j:8} batch {b // BATCH + 1}  {secs[-1]:5.0f} s  {r['state']}  " + " ".join(f"{k}={v}" for k, v in sums.items()), flush=True)
    finally:
        for i in ids.values():
            app.api("DELETE", f"/api/agents/{i}")
        if o.out:
            Path(o.out).write_text(json.dumps(all_, indent=1, ensure_ascii=False))
    s = {k: sum(v[k] for v in total.values()) for k in ("right", "wrong", "missed", "extra", "fine", "other")}
    wanted, idle = s["right"] + s["wrong"] + s["missed"], s["extra"] + s["fine"]
    print(f"\n{o.set}, {o.endpoint}: of {wanted} things to do {s['right']} right, {s['wrong']} with something wrong, {s['missed']} missed; "
          f"of {idle} letters to leave alone {s['fine']} left; {s['other']} things done for no letter; "
          f"{(s['right'] + s['fine']) / max(1, wanted + idle + s['other']):.0%} right in all; {sum(secs) / max(1, len(secs)):.0f} s a run")


if __name__ == "__main__":
    main()
