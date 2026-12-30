"""Email as a main mail app, end to end (ADR-196): the real app (rust/app/target/release/fusion) on a copy of the
fixture's home, against an email account in memory (fake_mail.py) holding John's invented mail (mail_world.py):

- the whole mailbox comes in: every folder, what's read and starred, a conversation joined across folders;
- searching as in Gmail (from:, has:attachment, in:, is:unread);
- read, star, archive, bin, move, snooze and their Undo, here and on the server; what another mail app does shows here;
- a message's page never runs scripts and asks nobody for pictures until told to;
- an attachment becomes a file of its own once, and a document under a person;
- rules on new mail, mute, a code to copy, templates and kept searches, a reminder when nobody answers (ADR-204);
- an answer drafted from the library, each fact with its source and what's missing to confirm (ADR-221);
- rules that ask an AI: tried first, done to new mail and to the inbox, and one whose AI is gone (ADR-225);
- a draft, a reply with a file, sent once: the copy in Sent, the threading headers, no Bcc in it; taken back in time;
  a refused address says so and the draft stays; the assistant and connected apps can't send.

Run after `cargo build --release` in rust/app:
    TMPDIR=$HOME/scratch/tmp python3 rust/tools/mail_e2e.py
`--serve` fills a fuller account, starts the web app and prints its address, for a look by hand or the pictures.
Its work is MAIL_E2E_WORK, else PARITY_FIXTURES/mail-e2e, removed at the end unless KEEP=1."""
import email
import json
import os
import shutil
import signal
import socket
import subprocess
import sys
import threading
import time
import urllib.parse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

os.environ["DOCUMENTS_E2E_WORK"] = os.environ.get("MAIL_E2E_WORK") or str(
    Path(os.environ.get("PARITY_FIXTURES") or Path.home() / "scratch/fixtures") / "mail-e2e")
sys.path.insert(0, str(Path(__file__).resolve().parent))
import documents_in_e2e as base  # noqa: E402
import mail_world as world  # noqa: E402
from documents_in_e2e import App, check, make_home, until  # noqa: E402
from fake_mail import FakeMail  # noqa: E402

WORK = base.WORK


class Model(BaseHTTPRequestHandler):
    """A stand-in for a model on this computer: what it was asked, and what it says."""
    asked = []
    says = ""

    def log_message(self, *a):
        pass

    def do_GET(self):
        self.send_response(200)
        self.end_headers()
        self.wfile.write(b'{"data": [{"id": "stand-in"}]}')

    def do_POST(self):
        Model.asked.append(json.loads(self.rfile.read(int(self.headers.get("content-length") or 0)) or b"{}"))
        self.send_response(200)
        self.send_header("content-type", "text/event-stream")
        self.end_headers()
        said = Model.says
        if "YES or NO" in json.dumps(Model.asked[-1]):
            email = Model.asked[-1]["messages"][-1]["content"].split("<email>")[-1].lower()
            said = "YES" if "pay" in email or "due" in email else "NO"
        for w in said.split(" "):
            self.wfile.write(f"data: {json.dumps({'choices': [{'delta': {'content': w + ' '}}]})}\n\n".encode())
            self.wfile.flush()
            time.sleep(0.02)
        self.wfile.write(b'data: {"choices":[{"delta":{},"finish_reason":"stop"}]}\n\ndata: [DONE]\n\n')


def model(app):
    """The app set to write with the stand-in."""
    srv = ThreadingHTTPServer(("127.0.0.1", 0), Model)
    threading.Thread(target=srv.serve_forever, daemon=True).start()
    st, r = app.api("POST", "/api/settings", {"ai_provider": "custom", "ai_base_url": f"http://127.0.0.1:{srv.server_port}/v1", "ai_model": "stand-in", "ai_retries": 0})
    check(st == 200, f"a model on this computer is set ({st} {'' if st == 200 else r})")


def begin(plenty=False):
    shutil.rmtree(WORK, ignore_errors=True)
    WORK.mkdir(parents=True)
    server = FakeMail("john@example.com", "not-a-real-password", folders=["Garden"])
    world.fill(server, plenty)
    home, env = make_home()
    app = App(env, home)
    app.start()
    st, r = app.api("POST", "/api/mail/accounts", {
        "user": "john@example.com", "title": "Personal", "host": "127.0.0.1", "port": server.imap, "tls": "none", "secret": "not-a-real-password",
        "smtp": f"127.0.0.1:{server.smtp}", "whole": True, "from_name": "John Doe", "signature": "John"})
    check(st == 200 and (r["test"] or {}).get("ok"), f"the account is added and can be read ({st} {r if st != 200 else r['test']})")
    return server, app, r["account"]["id"] if st == 200 else ""


def box(app, **q):
    st, v = app.api("GET", "/api/mail/box?" + urllib.parse.urlencode(q))
    return v if st == 200 else {"total": -1, "items": [], "said": v}


def subjects(app, **q):
    return [r["subject"] for r in box(app, **q)["items"]]


def row(app, words, **q):
    return next((r for r in box(app, **q)["items"] if words in (r["subject"] or "")), None)


def main():
    server, app, account = begin()
    act = lambda what, ids, **more: app.api("POST", "/api/mail/act", {"do": what, "ids": ids, "whole": True, **more})
    with server:
        try:
            until("the inbox", lambda: subjects(app, view="inbox", tab="all"), lambda v: len(v) >= 5)
            until("the archive", lambda: subjects(app, view="archive"), lambda v: any("lake" in x for x in v))
            got = subjects(app, view="inbox", tab="all")
            check(len(got) == 5 and sum("Lease" in x for x in got) == 1, f"the inbox has its five conversations, the lease once: {got}")
            lease = row(app, "Lease", view="inbox", tab="all")
            check(lease and lease["count"] == 3 and lease["unread"], f"the lease has its three messages, the sent one too ({lease and lease['count']})")
            check("Bulbs for the spring" not in subjects(app, view="inbox", tab="primary"), "a mailing is kept apart from people's mail")
            check(until("the spam", lambda: subjects(app, view="spam"), lambda v: v) == ["You have won"], "spam is in Spam")
            check(until("the garden", lambda: subjects(app, view="folder", folder="Garden", account=account), lambda v: v) == ["Raised beds"], "a folder of one's own shows its mail")
            for q, want in (("from:foo", "Saturday dinner?"), ("has:attachment", "Your December bill is ready"), ("lentil", "Saturday dinner?"), ("in:spam won", "You have won"), ("from:foo boat", "Photos from the lake")):
                found = subjects(app, q=q, view="anywhere")
                check(want in found, f"searching {q!r} finds {want!r}: {found}")
            check("Term dates for 2027" not in subjects(app, q="is:unread", view="anywhere"), "is:unread leaves out what's read")

            # doing things, here and on the server
            party = row(app, "Saturday", view="inbox", tab="all")
            act("read", party["ids"])
            check(until("read on the server", lambda: server.flags("INBOX", "party@mail"), lambda f: f and "\\Seen" in f, 20), "read here is read on the server")
            act("star", [party["id"]])
            check("\\Flagged" in (until("the star", lambda: server.flags("INBOX", "party@mail"), lambda f: f and "\\Flagged" in f, 20) or ()), "starred here is starred on the server")
            check(subjects(app, view="starred") == ["Saturday dinner?"], "it's in Starred")
            st, done = act("archive", party["ids"])
            check("Saturday dinner?" not in subjects(app, view="inbox", tab="all"), "archived: out of the inbox")
            check(until("in the archive there", lambda: server.subjects("Archive"), lambda v: "Saturday dinner?" in v, 20) and "Saturday dinner?" not in server.subjects("INBOX"), "and moved on the server")
            app.api("POST", "/api/mail/act", {"undo": done["undo"]})
            check("Saturday dinner?" in subjects(app, view="inbox", tab="all"), "Undo brings it back")
            check("Saturday dinner?" in until("back there", lambda: server.subjects("INBOX"), lambda v: "Saturday dinner?" in v, 20), "on the server too")
            school = row(app, "Term dates", view="inbox", tab="all")
            act("move", school["ids"], to="Garden")
            check("Term dates for 2027" in until("moved there", lambda: server.subjects("Garden"), lambda v: "Term dates for 2027" in v, 20), "moved to a folder, on the server too")
            act("snooze", party["ids"], until=time.time() + 4)
            check("Saturday dinner?" not in subjects(app, view="inbox", tab="all") and subjects(app, view="snoozed") == ["Saturday dinner?"], "snoozed: out of the inbox, in Snoozed")
            check("Saturday dinner?" in until("back from its snooze", lambda: subjects(app, view="inbox", tab="all"), lambda v: "Saturday dinner?" in v, 60), "and back when its time came")
            server.put("INBOX", world.mail("late", world.FOO, world.ME, "One more thing", "Bring a chair.", 0))
            check("One more thing" in until("new mail", lambda: subjects(app, view="inbox", tab="all"), lambda v: "One more thing" in v, 60), "new mail shows as it comes")

            # reading: safe, and private
            shop = row(app, "Bulbs", view="inbox", tab="all")
            st, page = app.send("GET", f"/api/mail/inbox/{shop['id']}/html")
            page = page.decode()
            check(st == 200 and "<script" not in page and "track.example.com" not in page and 'src="https://shop' not in page, "a message's page has no script and asks nobody for a picture")
            check("data:image/png" in page or "cid" not in page, "its own picture shows")
            st, page = app.send("GET", f"/api/mail/inbox/{shop['id']}/html?pictures=1")
            check(b"tulips.jpg" in page and b"<script" not in page, "pictures from the web show when asked for")

            # Add to documents
            st, t = app.api("GET", f"/api/mail/inbox/{lease['id']}/thread")
            last = t["messages"][-1]
            check([a["name"] for a in last["attachments"]] == ["Lease 2027.pdf", "View from the flat.png"], "the conversation shows what's attached")
            st, kept = app.api("POST", f"/api/mail/inbox/{last['id']}/files/1/keep", {})
            st2, again = app.api("POST", f"/api/mail/inbox/{last['id']}/files/1/keep", {})
            check(st == 200 and kept.get("ref") and again.get("ref") == kept["ref"], f"an attachment becomes a file of its own, once ({st} {kept} {again})")
            st, d = app.api("GET", f"/api/papers/{kept.get('ref')}")
            st, saved = app.api("PUT", f"/api/papers/{kept.get('ref')}", {"people": ["Bar Miller"], "type": "lease", "title": "Lease 2027", "note": "", "old": None, "fields": []})
            check(st == 200 and "Bar Miller" in json.dumps(saved), f"and a document with a kind and a person ({st} {str(saved)[:300]})")
            st, whole = app.api("GET", "/api/papers")
            check(st == 200 and kept.get("ref", "?") in json.dumps(whole), "it's in Documents")

            # writing
            st, d = app.api("POST", "/api/mail/drafts", {"mode": "reply", "about": last["id"], "account": account})
            check(st == 200 and "bar@example.org" in d["to"] and d["subject"].startswith("Re: Lease"), f"a reply is addressed ({st} {str(d)[:200]})")
            did = d["id"]
            st, d = app.api("PUT", f"/api/mail/drafts/{did}", {"html": "<p>Signed, <b>thank you</b>.</p>", "bcc": "foo@example.org", "remind": 4})
            check(st == 200, f"the draft is kept ({st})")
            st, _ = app.send("POST", f"/api/mail/drafts/{did}/files?name=Signed.txt", b"signed", "text/plain")
            check(st == 200, f"with a file ({st})")
            st, d = app.api("POST", f"/api/mail/drafts/{did}/send", {})
            check(st == 200 and d["state"] in ("waiting", "sending"), f"sent, with a moment to change one's mind ({st} {str(d)[:120]})")
            st, d = app.api("POST", f"/api/mail/drafts/{did}/unsend", {})
            check(st == 200 and d["state"] == "draft" and not server.sent, "Undo: it's a draft again and nothing went")
            app.api("POST", f"/api/mail/drafts/{did}/send", {})
            until("it to go", lambda: server.sent, lambda v: v, 45)
            time.sleep(3)
            check(len(server.sent) == 1, f"it went once ({len(server.sent)})")
            if server.sent:
                one = server.sent[0]
                m = email.message_from_bytes(one["raw"])
                check(sorted(one["to"]) == ["bar@example.org", "foo@example.org"], f"to both: {one['to']}")
                check(m["In-Reply-To"] == "<lease-3@mail.example.org>" and "lease-1" in (m["References"] or ""), "with the conversation's headers")
                check(m["Bcc"] is None and b"foo@example.org" not in one["raw"].split(b"\r\n\r\n", 1)[0], "Bcc isn't in it")
                check("John Doe" in m["From"], f"from the person's name: {m['From']}")
            check(any(b"thank you" in x for x in until("the copy in Sent", lambda: server.holds("Sent"), lambda v: any(b"thank you" in x for x in v), 30)), "a copy is in Sent")
            until("it here in the conversation", lambda: app.api("GET", f"/api/mail/inbox/{lease['id']}/thread")[1]["total"], lambda n: n == 4, 45)
            check(app.api("GET", f"/api/mail/inbox/{lease['id']}/thread")[1]["total"] == 4, "the conversation has it, once")
            sent = app.api("GET", f"/api/mail/inbox/{lease['id']}/thread")[1]["messages"][-1]
            check(3.9 * 86400 < (sent.get("nudge") or 0) - time.time() < 4.1 * 86400, f"it comes back in four days if nobody answers ({sent.get('nudge')})")

            st, d = app.api("POST", "/api/mail/drafts", {"mode": "new", "account": account, "to": "nobody@example.org", "subject": "Hello", "html": "<p>Hello</p>"})
            app.api("POST", f"/api/mail/drafts/{d['id']}/send", {})
            d = until("the refusal", lambda: app.api("GET", f"/api/mail/drafts/{d['id']}")[1], lambda v: v.get("state") == "failed", 45)
            check(d.get("state") == "failed" and "nobody" in (d.get("error") or "") or "no such person" in (d.get("error") or ""), f"a refused address says so: {d.get('error')}")

            # the person's own way (ADR-204)
            st, v = app.api("POST", "/api/mail/rules", {"q": "from:foo@example.org subject:bulbs", "put": "move", "folder": "Garden", "read": True})
            check(st == 200 and v["rule"]["id"], f"a rule is kept ({st} {v})")
            server.put("INBOX", world.mail("rule-1", world.FOO, world.ME, "More bulbs", "Tulips this time.", 0))
            server.put("INBOX", world.mail("code-1", "Example Bank <no-reply@bank.example>", world.ME, "Your sign-in code", "Your verification code is 482 913. It works for 10 minutes.", 0))
            check("More bulbs" in until("the rule there", lambda: server.subjects("Garden"), lambda v: "More bulbs" in v, 60), "new mail goes where the rule says, on the server too")
            check("\\Seen" in (until("read there", lambda: server.flags("Garden", "rule-1@mail"), lambda f: f and "\\Seen" in f, 20) or ()), "and is marked read")
            check("More bulbs" not in subjects(app, view="inbox", tab="all"), "and isn't in the inbox")
            coded = until("the code", lambda: row(app, "sign-in code", view="inbox", tab="all"), lambda v: v, 60)
            check(coded and coded["code"] == "482913", f"the list has the code to copy ({coded and coded['code']})")
            late = row(app, "One more thing", view="inbox", tab="all")
            act("mute", [late["id"]])
            server.put("INBOX", world.mail("late-2", world.FOO, world.ME, "Re: One more thing", "And a table.", 0, answers=("late",)))
            check("One more thing" in until("the answer archived", lambda: server.subjects("Archive"), lambda v: "Re: One more thing" in v, 60) and "One more thing" not in subjects(app, view="inbox", tab="all"),
                  "a muted conversation's answer skips the inbox")
            st, v = app.api("PUT", "/api/mail/own", {"templates": [{"name": "Thanks", "subject": "Thank you", "html": "<p>Hello {name}</p><script>x()</script>"}], "searches": [{"q": "from:bar OR from:foo"}]})
            check(st == 200 and v["templates"][0]["html"] == "<p>Hello {name}</p>" and len(v["rules"]) == 1, f"a template and a search are kept, and the rule stays ({st} {v})")
            check(app.api("GET", "/api/mail/boxes")[1]["searches"][0]["q"] == "from:bar OR from:foo", "the search is beside the folders")
            check(len(subjects(app, view="archive", q="from:bar OR from:foo")) > len(subjects(app, view="archive", q="from:bar")), "OR finds either")
            check(app.api("DELETE", "/api/mail/rules/1")[0] == 200 and app.api("GET", "/api/mail/own")[1]["rules"] == [], "the rule is deleted")

            # an answer drafted from the library (ADR-221)
            model(app)
            server.put("INBOX", world.mail("ask-1", world.FOO, world.ME, "The electricity", "Hi John,\n\nHow much is the December bill, and when is it due? Who reads the meter?\n\n-- \nFoo\nSecret signature", 0))
            asks = until("the question", lambda: row(app, "The electricity", view="inbox", tab="all"), lambda v: v, 60)
            st, d = app.api("POST", "/api/mail/drafts", {"mode": "reply", "about": asks["id"]})
            check(st == 200, f"a reply is begun ({st} {str(d)[:300]})")
            Model.says = "Subject: Re: bill\n\nHi Foo,\n\nIt is 84.20 [1], due on 14 January [1][9]. See https://made-up.example.com/pay. The meter is read by [to confirm: who reads the meter]."
            st, v = app.api("POST", f"/api/mail/drafts/{d['id']}/answer", {"say": "tell them the amount"})
            check(st == 200 and v["status"] == "done", f"an answer is drafted ({st} {str(v)[:300]})")
            given = json.dumps(Model.asked[-1]) if Model.asked else ""
            check("84.20" in given and "tell them the amount" in given, "the model gets the bill found in the library, and what the person said")
            check("Secret signature" not in given and given.count("Who reads the meter") == 1, "the email's signature is left out, and the email isn't a source for its own answer")
            check(any("bill" in x["title"].lower() for x in v["sources"]) and v["cited"] == [1], f"each fact has its source ({v.get('cited')})")
            check("[9]" not in v["text"] and "made-up" not in v["text"] and not v["text"].startswith("Subject"), f"a source it wasn't given and an address it made up are taken out ({v.get('text')})")
            check("[1]" not in v["plain"] and v["confirm"], "the numbers stay out of the letter")
            app.api("PUT", f"/api/mail/drafts/{d['id']}", {"html": f"<div>{v['plain']}</div>"})
            gone_before = len(server.sent)
            st, r = app.api("POST", f"/api/mail/drafts/{d['id']}/send", {})
            check(st == 400 and "confirm" in r["error"], f"it won't go with something left to confirm ({st} {r})")
            asked = len(Model.asked)
            d2 = app.api("POST", "/api/mail/drafts", {"mode": "reply", "about": coded["id"]})[1]
            st, r = app.api("POST", f"/api/mail/drafts/{d2['id']}/answer", {})
            check(st == 400 and "Nobody reads" in r["error"] and len(Model.asked) == asked, f"no answer to a no-reply address, and no model is asked ({st} {r})")
            check(len(server.sent) == gone_before, "nothing was sent")

            # rules that ask an AI (ADR-225)
            def finished(job):
                return until("the job", lambda: app.api("GET", f"/api/jobs/{job}")[1], lambda v: v.get("status") != "running", 60)
            pays = {"ask": "It asks me to pay something", "by": "main", "put": "move", "folder": "Garden"}
            st, v = app.api("POST", "/api/mail/rules/try", pays)
            said = {e["subject"]: e["yes"] for e in v.get("emails", [])}
            check(st == 200 and said.get("The electricity") is True and False in said.values(), f"a rule is tried on the newest email first ({st} {said or v})")
            check("The electricity" in subjects(app, view="inbox", tab="all"), "and trying it moves nothing")
            before = len(Model.asked)
            st, v = app.api("POST", "/api/mail/rules", {**pays, "q": "from:shop.example"})
            paid = v["rule"]["id"]
            server.put("INBOX", world.mail("pay-1", "Shop <hello@shop.example>", world.ME, "Your order", "Please pay 12.00 by Friday.", 0))
            server.put("INBOX", world.mail("pay-2", "Shop <hello@shop.example>", world.ME, "It is on its way", "Your parcel comes on Monday.", 0))
            server.put("INBOX", world.mail("pay-3", world.FOO, world.ME, "Lunch", "Shall we pay each our own?", 0))
            check("Your order" in until("the order moved", lambda: server.subjects("Garden"), lambda v: "Your order" in v, 60), "new email an AI says yes to goes where the rule says")
            until("the others", lambda: subjects(app, view="inbox", tab="all"), lambda v: "Lunch" in v and "It is on its way" in v, 60)
            until("the second one asked", lambda: len(Model.asked), lambda n: n >= before + 2, 30)
            check({"Lunch", "It is on its way"} <= set(subjects(app, view="inbox", tab="all")), "one it says no to stays, and so does one the search leaves out")
            check(len(Model.asked) == before + 2, f"the AI is only asked about what the search finds ({len(Model.asked) - before})")
            app.api("DELETE", f"/api/mail/rules/{paid}")
            st, v = app.api("POST", "/api/mail/rules", {**pays, "now": True})
            done = finished(v.get("job"))
            check(done.get("status") == "done" and done["result"]["done"] >= 2 and "The electricity" not in subjects(app, view="inbox", tab="all"), f"done to the inbox as a job, with Undo ({v} {done.get('result') or done})")
            app.api("POST", "/api/mail/act", {"undo": done["result"]["undo"]})
            check(until("back", lambda: subjects(app, view="inbox", tab="all"), lambda v: "The electricity" in v, 60) and "The electricity" in subjects(app, view="inbox", tab="all"), "Undo brings them back")
            app.api("DELETE", f"/api/mail/rules/{v['rule']['id']}")
            tools = {a["name"] for a in app.api("GET", "/api/assistant/tools")[1]["actions"]}
            check({"mail_rule_add", "mail_rule_try", "mail_answer"} <= tools and "mail_send" not in tools, "the assistant can add and try such a rule and draft an answer, and can't send")
            st, v = app.api("POST", "/api/mail/rules", {**pays, "by": "nobody-here", "q": "from:shop.example"})
            server.put("INBOX", world.mail("pay-4", "Shop <hello@shop.example>", world.ME, "Second order", "Please pay 3.00.", 0))
            why = until("the trouble", lambda: app.api("GET", "/api/mail/own")[1]["trouble"], lambda v: v, 60)
            check(why and "Second order" in subjects(app, view="inbox", tab="all"), f"a model that isn't there: the email stays, and the rule says why ({why})")
            app.api("DELETE", f"/api/mail/rules/{v['rule']['id']}")

            # another mail app
            with server.lock:
                gone = next(x for x in server.folders["INBOX"].has if b"bill@mail" in x["raw"])
                server.folders["INBOX"].has.remove(gone)
                server.changes += 1
            left = until("the bill gone here", lambda: subjects(app, view="inbox", tab="all"), lambda v: not any("bill" in x for x in v), 90)
            check(not any("bill" in x for x in left), "deleted in another mail app: gone here too")
            log = (WORK / "app.log").read_text(errors="replace")
            check("not-a-real-password" not in log and "panicked" not in log, "no password and no panic in the log")
        finally:
            app.stop()
    print(f"\n{len(base.PASSED)} ok, {len(base.FAILS)} failed")
    for f in base.FAILS:
        print("  FAIL", f)
    if not os.environ.get("KEEP") and not base.FAILS:
        shutil.rmtree(WORK, ignore_errors=True)
    return 1 if base.FAILS else 0


def serve():
    server, app, _ = begin(plenty=True)
    with server:
        server.put("INBOX", world.mail("ask-1", world.FOO, world.ME, "The electricity", "Hi John,\n\nHow much is the December bill, and when is it due? Who reads the meter?\n\nFoo", 0))
        if not os.environ.get("OWN_MODEL"):
            model(app)
            Model.says = ("Hi Foo,\n\nIt's 84.20 [1], due on 14 January [1]. I'll bring it on Saturday.\n\nThe meter is read by [to confirm: who reads it].")
        with socket.socket() as x:
            x.bind(("127.0.0.1", 0))
            port = x.getsockname()[1]
        web = subprocess.Popen([str(base.RUST), "ui", "--port", str(port), "--api", f"http://127.0.0.1:{app.port}"], env=app.env, cwd=str(WORK),
                               stdout=open(WORK / "ui.log", "a"), stderr=subprocess.STDOUT)
        (WORK / "site.json").write_text(json.dumps({"site": f"http://127.0.0.1:{port}", "token": app.token}))
        print("ready: site.json in", WORK, flush=True)
        try:
            signal.pause()
        except KeyboardInterrupt:
            pass
        finally:
            web.send_signal(signal.SIGINT)
            web.wait(timeout=30)
            app.stop()


if __name__ == "__main__":
    sys.exit(serve() if "--serve" in sys.argv else main())
