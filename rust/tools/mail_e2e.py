"""Email as a main mail app, end to end (ADR-196): the real app (rust/app/target/release/fusion) on a copy of the
fixture's home, against an email account in memory (fake_mail.py) holding John's invented mail (mail_world.py):

- the whole mailbox comes in: every folder, what's read and starred, a conversation joined across folders;
- searching as in Gmail (from:, has:attachment, in:, is:unread);
- read, star, archive, bin, move, snooze and their Undo, here and on the server; what another mail app does shows here;
- a message's page never runs scripts and asks nobody for pictures until told to;
- an attachment becomes a file of its own once, and a document under a person;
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
import time
import urllib.parse
from pathlib import Path

os.environ["DOCUMENTS_E2E_WORK"] = os.environ.get("MAIL_E2E_WORK") or str(
    Path(os.environ.get("PARITY_FIXTURES") or Path.home() / "scratch/fixtures") / "mail-e2e")
sys.path.insert(0, str(Path(__file__).resolve().parent))
import documents_in_e2e as base  # noqa: E402
import mail_world as world  # noqa: E402
from documents_in_e2e import App, check, make_home, until  # noqa: E402
from fake_mail import FakeMail  # noqa: E402

WORK = base.WORK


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
            st, d = app.api("PUT", f"/api/mail/drafts/{did}", {"html": "<p>Signed, <b>thank you</b>.</p>", "bcc": "foo@example.org"})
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

            st, d = app.api("POST", "/api/mail/drafts", {"mode": "new", "account": account, "to": "nobody@example.org", "subject": "Hello", "html": "<p>Hello</p>"})
            app.api("POST", f"/api/mail/drafts/{d['id']}/send", {})
            d = until("the refusal", lambda: app.api("GET", f"/api/mail/drafts/{d['id']}")[1], lambda v: v.get("state") == "failed", 45)
            check(d.get("state") == "failed" and "nobody" in (d.get("error") or "") or "no such person" in (d.get("error") or ""), f"a refused address says so: {d.get('error')}")
            st, said = app.api("POST", "/api/actions/run", {"name": "mail_send", "args": {"id": d["id"]}})
            check(st >= 400, "there's no action that sends mail to people")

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
